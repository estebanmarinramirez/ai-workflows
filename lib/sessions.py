#!/usr/bin/env python3
"""Cross-platform provider session ID discovery and listing across agy, claude, codex, grok, and freehand."""

from __future__ import annotations

import argparse
import datetime as dt
import fcntl
import json
import tempfile
import os
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import quote, unquote

PROVIDERS = ('agy', 'claude', 'codex', 'grok', 'freehand')
_USER_REQUEST_RE = re.compile(r'<USER_REQUEST>\s*(.*?)(?:</USER_REQUEST>|\Z)', re.DOTALL)
_SYSTEM_MSG_RE = re.compile(r'<SYSTEM_MESSAGE>.*?</SYSTEM_MESSAGE>', re.DOTALL)
_AGY_CWD_RE = re.compile(r'Command Working Directory:\s*([^\r\n]+)')
_AGY_WS_RE = re.compile(r'Active Workspaces:\s*(?:\r?\n)-\s*([^\r\n]+)')


def _iso_from_ns(mtime_ns: int) -> str:
    return dt.datetime.fromtimestamp(mtime_ns / 1_000_000_000, tz=dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')


def _parse_epoch(iso_str: str, fallback_ns: int = 0) -> float:
    if iso_str:
        try:
            parsed = dt.datetime.fromisoformat(iso_str.replace('Z', '+00:00'))
            if parsed.tzinfo is None:
                parsed = parsed.replace(tzinfo=dt.timezone.utc)
            return parsed.timestamp()
        except ValueError:
            pass
    return fallback_ns / 1_000_000_000 if fallback_ns else 0.0


def _normalize_timestamp(raw: object, fallback_ns: int) -> str:
    if isinstance(raw, (int, float)) and not isinstance(raw, bool) and raw > 0:
        seconds = raw / 1000.0 if raw > 1e11 else float(raw)
        try:
            return dt.datetime.fromtimestamp(seconds, tz=dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
        except (OSError, OverflowError, ValueError):
            pass
    if isinstance(raw, str) and raw.strip():
        candidate = raw.strip()
        try:
            parsed = dt.datetime.fromisoformat(candidate.replace('Z', '+00:00'))
            if parsed.tzinfo is None:
                parsed = parsed.replace(tzinfo=dt.timezone.utc)
            return parsed.astimezone(dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
        except ValueError:
            pass
    return _iso_from_ns(fallback_ns) if fallback_ns else ''


def _clean_title(text: str, max_len: int = 80) -> str:
    if not text:
        return ''
    for line in text.splitlines():
        cleaned = ''.join(' ' if ord(ch) < 32 else ch for ch in line)
        cleaned = ' '.join(cleaned.split())
        if cleaned:
            return cleaned[:max_len].rstrip()
    return ''


def _canonical_dir(directory: str | Path) -> str:
    text = str(directory).strip()
    if not text:
        return ''
    try:
        return str(Path(os.path.expanduser(text)).resolve())
    except OSError:
        return os.path.abspath(os.path.expanduser(text))


def _path_variants(directory: str | Path) -> set[str]:
    text = str(directory).strip()
    if not text:
        return set()
    expanded = os.path.expanduser(text)
    variants = {os.path.abspath(expanded).rstrip('/') or '/'}
    try:
        variants.add(str(Path(expanded).resolve()).rstrip('/') or '/')
    except OSError:
        pass
    extra = set()
    for item in variants:
        if item.startswith('/private/tmp/') or item == '/private/tmp':
            extra.add(item.removeprefix('/private'))
        elif item.startswith('/tmp/') or item == '/tmp':
            extra.add('/private' + item)
        elif item.startswith('/private/var/') or item == '/private/var':
            extra.add(item.removeprefix('/private'))
        elif item.startswith('/var/') or item == '/var':
            extra.add('/private' + item)
    variants.update(extra)
    return variants


def _paths_match(left: str | Path, right: str | Path) -> bool:
    if not left or not right:
        return False
    return bool(_path_variants(left) & _path_variants(right))


def _compile_dir_boundary_regex(directory: str | Path) -> re.Pattern[str] | None:
    variants = sorted(_path_variants(directory), key=len, reverse=True)
    if not variants:
        return None
    joined = '|'.join(re.escape(v) for v in variants)
    return re.compile(f'(?:{joined})(?=$|[/\\s"\'`,;:)\\]>\\\\])')


def _tail_last_json_line(path: Path) -> dict:
    try:
        size = path.stat().st_size
        if size == 0:
            return {}
        with path.open('rb') as stream:
            offset = max(0, size - 32768)
            stream.seek(offset)
            chunk = stream.read().decode('utf-8', errors='replace')
        for raw_line in reversed(chunk.splitlines()):
            line = raw_line.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
                if isinstance(obj, dict):
                    return obj
            except ValueError:
                continue
    except OSError:
        pass
    return {}


def _agy_brain_root() -> Path:
    base = os.environ.get('AGY_HOME') or os.environ.get('ANTIGRAVITY_CLI_HOME')
    if base:
        return Path(os.path.expanduser(base)) / 'brain'
    return Path.home() / '.gemini' / 'antigravity-cli' / 'brain'


def _extract_agy_title_from_step(obj: dict) -> str:
    content = obj.get('content')
    if not isinstance(content, str) or not content:
        return ''
    match = _USER_REQUEST_RE.search(content)
    if match:
        title = _clean_title(match.group(1))
        if title:
            return title
    if obj.get('type') == 'USER_INPUT' or obj.get('source') == 'USER_EXPLICIT':
        stripped = _SYSTEM_MSG_RE.sub('', content).strip()
        title = _clean_title(stripped)
        if title:
            return title
    return ''


def _scan_agy(target_dir: str = '') -> list[dict]:
    brain = _agy_brain_root()
    if not brain.is_dir():
        return []
    dir_regex = _compile_dir_boundary_regex(target_dir) if target_dir else None
    canonical_target = _canonical_dir(target_dir) if target_dir else ''

    transcript_files: list[tuple[int, Path]] = []
    try:
        for conv_dir in brain.iterdir():
            if not conv_dir.is_dir():
                continue
            transcript = conv_dir / '.system_generated' / 'logs' / 'transcript.jsonl'
            if not transcript.is_file():
                transcript = conv_dir / '.system_generated' / 'logs' / 'transcript_full.jsonl'
                if not transcript.is_file():
                    continue
            try:
                transcript_files.append((transcript.stat().st_mtime_ns, transcript))
            except OSError:
                continue
    except OSError:
        return []

    transcript_files.sort(key=lambda pair: pair[0], reverse=True)
    records: list[dict] = []

    for mtime_ns, path in transcript_files:
        conv_id = path.parents[2].name
        if not conv_id:
            continue
        matched_dir = not bool(target_dir)
        inferred_dir = ''
        title = ''
        last_created = ''
        try:
            with path.open('r', encoding='utf-8', errors='replace') as stream:
                for idx, raw_line in enumerate(stream):
                    if idx >= 40 and (matched_dir or idx >= 20) and title:
                        break
                    if idx >= 60:
                        break
                    line = raw_line.strip()
                    if not line:
                        continue
                    obj = None
                    try:
                        parsed = json.loads(line)
                        if isinstance(parsed, dict):
                            obj = parsed
                    except ValueError:
                        pass

                    if idx < 25:
                        haystacks = [line]
                        if obj is not None:
                            for key in ('content', 'thinking'):
                                val = obj.get(key)
                                if isinstance(val, str):
                                    haystacks.append(val)
                            if obj.get('tool_calls'):
                                haystacks.append(json.dumps(obj['tool_calls']))
                        for text in haystacks:
                            if not inferred_dir:
                                m_cwd = _AGY_CWD_RE.search(text)
                                if m_cwd:
                                    inferred_dir = _canonical_dir(m_cwd.group(1))
                                else:
                                    m_ws = _AGY_WS_RE.search(text)
                                    if m_ws:
                                        inferred_dir = _canonical_dir(m_ws.group(1))
                            if dir_regex is not None and not matched_dir and dir_regex.search(text):
                                matched_dir = True

                    if obj is not None:
                        if isinstance(obj.get('created_at'), str):
                            last_created = obj['created_at']
                        if not title:
                            title = _extract_agy_title_from_step(obj)
        except OSError:
            continue

        if not matched_dir:
            continue

        tail_obj = _tail_last_json_line(path)
        if isinstance(tail_obj.get('created_at'), str) and tail_obj['created_at']:
            last_created = tail_obj['created_at']
        updated_at = _normalize_timestamp(last_created, mtime_ns)
        effective_dir = canonical_target if (canonical_target and matched_dir) else inferred_dir
        records.append({
            'provider': 'agy',
            'session_id': conv_id,
            'directory': effective_dir,
            'updated_at': updated_at,
            'title': title,
            '_mtime_ns': mtime_ns,
            '_sort_ts': _parse_epoch(updated_at, mtime_ns),
        })
    return records


def _extract_codex_title(event: dict) -> str:
    etype = event.get('type')
    payload = event.get('payload')
    if not isinstance(payload, dict):
        return ''
    if etype == 'event_msg' and payload.get('type') == 'user_message':
        msg = payload.get('message')
        if isinstance(msg, str):
            return _clean_title(msg)
    if etype == 'response_item' and payload.get('role') == 'user':
        content = payload.get('content')
        if isinstance(content, str):
            if '<environment_context>' not in content and '# AGENTS.md' not in content:
                return _clean_title(content)
        elif isinstance(content, list):
            for part in content:
                if isinstance(part, dict) and isinstance(part.get('text'), str):
                    text = part['text']
                    if '<environment_context>' in text or '# AGENTS.md' in text:
                        continue
                    title = _clean_title(text)
                    if title:
                        return title
    return ''


def _scan_codex(target_dir: str = '') -> list[dict]:
    root = Path(os.environ.get('CODEX_HOME', str(Path.home() / '.codex'))) / 'sessions'
    if not root.is_dir():
        return []
    by_id: dict[str, dict] = {}
    for path in root.rglob('*.jsonl'):
        try:
            mtime_ns = path.stat().st_mtime_ns
            with path.open('r', encoding='utf-8', errors='replace') as stream:
                first = json.loads(next(stream))
                meta = first.get('payload', {})
                if (
                    first.get('type') != 'session_meta'
                    or meta.get('source', 'cli') != 'cli'
                    or not meta.get('cwd')
                ):
                    continue
                initial_cwd = meta['cwd']
                if target_dir and not _paths_match(initial_cwd, target_dir):
                    continue
                identifier = meta.get('session_id') or meta.get('id')
                if not isinstance(identifier, str) or not identifier:
                    continue
                latest_cwd = initial_cwd
                last_ts = first.get('timestamp') or meta.get('timestamp')
                title = ''
                for line in stream:
                    need_cwd = '"turn_context"' in line or '"session_meta"' in line
                    need_title = not title and ('"user_message"' in line or '"user"' in line)
                    if not need_cwd and not need_title:
                        continue
                    try:
                        event = json.loads(line)
                    except ValueError:
                        continue
                    if not isinstance(event, dict):
                        continue
                    if event.get('timestamp'):
                        last_ts = event['timestamp']
                    if event.get('type') in ('turn_context', 'session_meta'):
                        latest_cwd = event.get('payload', {}).get('cwd', latest_cwd)
                    if not title:
                        title = _extract_codex_title(event)
                if not latest_cwd:
                    continue
                if target_dir and not _paths_match(latest_cwd, target_dir):
                    continue
                updated_at = _normalize_timestamp(last_ts, mtime_ns)
                row = {
                    'provider': 'codex',
                    'session_id': identifier,
                    'directory': _canonical_dir(latest_cwd),
                    'updated_at': updated_at,
                    'title': title,
                    '_mtime_ns': mtime_ns,
                    '_sort_ts': _parse_epoch(updated_at, mtime_ns),
                }
                existing = by_id.get(identifier)
                if existing is None or mtime_ns > existing['_mtime_ns']:
                    by_id[identifier] = row
        except (OSError, ValueError, TypeError, AttributeError, StopIteration):
            continue
    return list(by_id.values())


def _extract_claude_title(row: dict) -> str:
    if row.get('type') == 'summary' and isinstance(row.get('summary'), str):
        return _clean_title(row['summary'])
    msg = row.get('message') if isinstance(row.get('message'), dict) else row
    if row.get('type') == 'user' or msg.get('role') == 'user':
        content = msg.get('content')
        if isinstance(content, str):
            text = re.sub(r'<[^>]+>.*?</[^>]+>', '', content, flags=re.DOTALL).strip() or content
            return _clean_title(text)
        if isinstance(content, list):
            for block in content:
                if isinstance(block, dict) and block.get('type') == 'text' and isinstance(block.get('text'), str):
                    title = _clean_title(block['text'])
                    if title:
                        return title
    return ''


def _claude_dir_matches_encoded(encoded_name: str, target_dir: str) -> bool:
    for variant in _path_variants(target_dir):
        dash_encoded = variant.replace('/', '-')
        slash_stripped = dash_encoded.lstrip('-')
        pct_encoded = quote(variant, safe='')
        if encoded_name in (dash_encoded, slash_stripped, pct_encoded):
            return True
    return False


def _scan_claude(target_dir: str = '') -> list[dict]:
    base = os.environ.get('CLAUDE_CONFIG_DIR') or os.environ.get('CLAUDE_HOME')
    root = (Path(os.path.expanduser(base)) if base else Path.home() / '.claude') / 'projects'
    if not root.is_dir():
        return []
    files: list[tuple[int, bool, Path]] = []
    for path in root.rglob('*.jsonl'):
        try:
            is_subagent = path.name.startswith('agent-') or 'subagents' in path.parts
            files.append((path.stat().st_mtime_ns, is_subagent, path))
        except OSError:
            continue
    # Process primary session logs after or prefer non-subagent logs; sort newest first.
    files.sort(key=lambda item: (not item[1], item[0]), reverse=True)

    by_id: dict[str, dict] = {}
    for mtime_ns, is_subagent, path in files:
        if is_subagent and path.stem.startswith('agent-'):
            continue
        session_id = ''
        saw_cwd = False
        matched_cwd = False
        inferred_cwd = ''
        last_ts: object = None
        title = ''
        try:
            with path.open('r', encoding='utf-8', errors='replace') as stream:
                for line in stream:
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        row = json.loads(line)
                    except ValueError:
                        continue
                    if not isinstance(row, dict):
                        continue
                    if row.get('isSidechain') is True:
                        continue
                    sid = row.get('sessionId') or row.get('session_id')
                    if isinstance(sid, str) and sid and not session_id:
                        session_id = sid
                    cwd = row.get('cwd')
                    if isinstance(cwd, str) and cwd:
                        saw_cwd = True
                        inferred_cwd = cwd
                        if target_dir and _paths_match(cwd, target_dir):
                            matched_cwd = True
                    if row.get('timestamp'):
                        last_ts = row['timestamp']
                    if not title:
                        title = _extract_claude_title(row)
        except OSError:
            continue

        if not session_id and path.stem and path.stem != 'sessions-index':
            session_id = path.stem
        if not session_id:
            continue

        if target_dir:
            if saw_cwd:
                if not matched_cwd:
                    continue
            elif _claude_dir_matches_encoded(path.parent.name, target_dir):
                inferred_cwd = _canonical_dir(target_dir)
            else:
                continue

        updated_at = _normalize_timestamp(last_ts, mtime_ns)
        entry = {
            'provider': 'claude',
            'session_id': session_id,
            'directory': _canonical_dir(inferred_cwd) if inferred_cwd else (_canonical_dir(target_dir) if target_dir else ''),
            'updated_at': updated_at,
            'title': title,
            '_mtime_ns': mtime_ns,
            '_sort_ts': _parse_epoch(updated_at, mtime_ns),
        }
        prev = by_id.get(session_id)
        if prev is None or mtime_ns > prev['_mtime_ns']:
            by_id[session_id] = entry
    return list(by_id.values())


def _inspect_grok_session_entry(entry: Path) -> tuple[int, str, str, object]:
    """Return (mtime_ns, cwd_from_meta, title, timestamp) for a Grok session dir or jsonl."""
    mtime_ns = entry.stat().st_mtime_ns
    meta_cwd = ''
    title = ''
    last_ts: object = None
    if entry.is_file():
        try:
            with entry.open('r', encoding='utf-8', errors='replace') as stream:
                for idx, raw in enumerate(stream):
                    if idx >= 30:
                        break
                    try:
                        obj = json.loads(raw)
                    except ValueError:
                        continue
                    if isinstance(obj, dict):
                        for k in ('cwd', 'workingDirectory', 'directory'):
                            if isinstance(obj.get(k), str) and obj[k]:
                                meta_cwd = obj[k]
                                break
                        if obj.get('timestamp'):
                            last_ts = obj['timestamp']
                        if not title and isinstance(obj.get('title'), str):
                            title = _clean_title(obj['title'])
        except OSError:
            pass
        return mtime_ns, meta_cwd, title, last_ts

    try:
        for child in entry.iterdir():
            try:
                cmtime = child.stat().st_mtime_ns
                if cmtime > mtime_ns:
                    mtime_ns = cmtime
            except OSError:
                continue
            if child.name in ('metadata.json', 'session.json') and child.is_file():
                try:
                    meta = json.loads(child.read_text(encoding='utf-8', errors='replace'))
                    if isinstance(meta, dict):
                        for k in ('cwd', 'workingDirectory', 'directory'):
                            if isinstance(meta.get(k), str) and meta[k]:
                                meta_cwd = meta[k]
                                break
                        for k in ('title', 'name', 'summary'):
                            if isinstance(meta.get(k), str) and meta[k] and not title:
                                title = _clean_title(meta[k])
                        for k in ('updatedAt', 'updated_at', 'createdAt', 'timestamp'):
                            if meta.get(k):
                                last_ts = meta[k]
                                break
                except (OSError, ValueError):
                    pass
            elif child.suffix == '.jsonl' and child.is_file() and (not title or not last_ts):
                try:
                    with child.open('r', encoding='utf-8', errors='replace') as stream:
                        for idx, raw in enumerate(stream):
                            if idx >= 25:
                                break
                            try:
                                obj = json.loads(raw)
                            except ValueError:
                                continue
                            if not isinstance(obj, dict):
                                continue
                            if obj.get('timestamp'):
                                last_ts = obj['timestamp']
                            if not meta_cwd:
                                for k in ('cwd', 'workingDirectory', 'directory'):
                                    if isinstance(obj.get(k), str) and obj[k]:
                                        meta_cwd = obj[k]
                                        break
                            if not title:
                                msg = obj.get('content') or obj.get('prompt') or obj.get('text')
                                if isinstance(msg, str) and obj.get('role') in ('user', None) and 'sessionUpdate' not in str(obj.get('params', '')):
                                    title = _clean_title(msg)
                except OSError:
                    pass
    except OSError:
        pass
    return mtime_ns, meta_cwd, title, last_ts


def _scan_grok(target_dir: str = '') -> list[dict]:
    root = Path(os.environ.get('GROK_HOME', str(Path.home() / '.grok'))) / 'sessions'
    if not root.is_dir():
        return []

    encoded_matches: dict[str, dict] = {}
    fallback_flat: dict[str, dict] = {}

    try:
        top_entries = list(root.iterdir())
    except OSError:
        return []

    for top in top_entries:
        name = top.name
        if name.startswith('.'):
            continue
        is_encoded_bucket = ('%2F' in name or '%2f' in name) and top.is_dir()
        if is_encoded_bucket:
            decoded_dir = unquote(name)
            if target_dir and not _paths_match(decoded_dir, target_dir):
                continue
            try:
                children = list(top.iterdir())
            except OSError:
                continue
            for child in children:
                if child.name.startswith('.'):
                    continue
                if child.is_dir():
                    sid = child.name
                elif child.is_file() and child.suffix == '.jsonl':
                    sid = child.stem
                else:
                    continue
                if not sid:
                    continue
                try:
                    mtime_ns, meta_cwd, title, last_ts = _inspect_grok_session_entry(child)
                except OSError:
                    continue
                effective_dir = _canonical_dir(meta_cwd or decoded_dir)
                updated_at = _normalize_timestamp(last_ts, mtime_ns)
                row = {
                    'provider': 'grok',
                    'session_id': sid,
                    'directory': effective_dir,
                    'updated_at': updated_at,
                    'title': title,
                    '_mtime_ns': mtime_ns,
                    '_sort_ts': _parse_epoch(updated_at, mtime_ns),
                }
                prev = encoded_matches.get(sid)
                if prev is None or mtime_ns > prev['_mtime_ns']:
                    encoded_matches[sid] = row
        elif top.is_dir():
            sid = top.name
            try:
                mtime_ns, meta_cwd, title, last_ts = _inspect_grok_session_entry(top)
            except OSError:
                continue
            if target_dir and meta_cwd and not _paths_match(meta_cwd, target_dir):
                continue
            updated_at = _normalize_timestamp(last_ts, mtime_ns)
            row = {
                'provider': 'grok',
                'session_id': sid,
                'directory': _canonical_dir(meta_cwd) if meta_cwd else '',
                'updated_at': updated_at,
                'title': title,
                '_mtime_ns': mtime_ns,
                '_sort_ts': _parse_epoch(updated_at, mtime_ns),
                '_verified_cwd': bool(meta_cwd and target_dir and _paths_match(meta_cwd, target_dir)),
            }
            fallback_flat[sid] = row

    if target_dir:
        verified_flat = {k: v for k, v in fallback_flat.items() if v.get('_verified_cwd')}
        if encoded_matches or verified_flat:
            merged = dict(verified_flat)
            merged.update(encoded_matches)
            return list(merged.values())
        return list(fallback_flat.values())

    merged = dict(fallback_flat)
    merged.update(encoded_matches)
    return list(merged.values())


def _live_tmux_sessions(target_dir: str = '', provider_filter: str = '') -> list[dict]:
    try:
        output = subprocess.check_output(
            [
                'tmux',
                'list-panes',
                '-a',
                '-F',
                '#{session_name}\t#{@aw_provider}\t#{@aw_provider_session_id}\t#{pane_current_path}\t#{session_activity}',
            ],
            text=True,
            stderr=subprocess.DEVNULL,
            timeout=2,
        )
    except (OSError, subprocess.SubprocessError):
        return []
    rows: list[dict] = []
    seen: set[tuple[str, str]] = set()
    for line in output.splitlines():
        parts = line.split('\t')
        if len(parts) != 5:
            continue
        tmux_session, prov, sid, pane_path, activity = (p.strip() for p in parts)
        if not sid or prov not in PROVIDERS:
            continue
        if provider_filter and prov != provider_filter:
            continue
        if target_dir and (not pane_path or not _paths_match(pane_path, target_dir)):
            continue
        key = (prov, sid)
        if key in seen:
            continue
        seen.add(key)
        act_ns = int(activity) * 1_000_000_000 if activity.isdigit() else 0
        updated_at = _normalize_timestamp(int(activity) if activity.isdigit() else None, act_ns)
        rows.append({
            'provider': prov,
            'session_id': sid,
            'directory': _canonical_dir(pane_path) if pane_path else '',
            'updated_at': updated_at,
            'title': f'live:{tmux_session}' if tmux_session else 'live',
            '_mtime_ns': act_ns,
            '_sort_ts': _parse_epoch(updated_at, act_ns),
        })
    return rows


def _freehand_sessions_root() -> Path:
    base = os.environ.get('XDG_DATA_HOME') or str(Path.home() / '.local' / 'share')
    return Path(base) / 'agent-workspaces' / 'freehand-sessions'


def _scan_freehand(target_dir: str = '') -> list[dict]:
    root = _freehand_sessions_root()
    if not root.is_dir():
        return []
    rows: list[dict] = []
    try:
        entries = list(root.iterdir())
    except OSError:
        return []
    for entry in entries:
        if not entry.is_dir() or entry.name.startswith('.'):
            continue
        meta_path = entry / 'meta.json'
        if not meta_path.is_file():
            continue
        try:
            meta = json.loads(meta_path.read_text(encoding='utf-8'))
            mtime_ns = meta_path.stat().st_mtime_ns
        except (OSError, ValueError):
            continue
        if not isinstance(meta, dict):
            continue
        sid = str(meta.get('session_id') or entry.name).strip()
        if not sid:
            continue
        cwd = str(meta.get('cwd') or '').strip()
        if target_dir and (not cwd or not _paths_match(cwd, target_dir)):
            continue
        updated_at = _normalize_timestamp(meta.get('updated_at'), mtime_ns)
        rows.append({
            'provider': 'freehand',
            'session_id': sid,
            'directory': _canonical_dir(cwd) if cwd else '',
            'updated_at': updated_at,
            'title': _clean_title(str(meta.get('title') or '')),
            '_mtime_ns': mtime_ns,
            '_sort_ts': _parse_epoch(updated_at, mtime_ns),
        })
    return rows


def _scan_provider(provider: str, target_dir: str = '') -> list[dict]:
    if provider == 'agy':
        return _scan_agy(target_dir)
    if provider == 'claude':
        return _scan_claude(target_dir)
    if provider == 'codex':
        return _scan_codex(target_dir)
    if provider == 'grok':
        return _scan_grok(target_dir)
    if provider == 'freehand':
        return _scan_freehand(target_dir)
    raise ValueError(f'unknown provider: {provider}')


# SESSION_LEDGER_PATCH_V1
def _read_ledger_doc(ledger_path: Path | None) -> dict:
    if ledger_path is None or not ledger_path.is_file():
        return {}
    try:
        doc = json.loads(ledger_path.read_text(encoding='utf-8'))
        return doc if isinstance(doc, dict) else {}
    except (OSError, ValueError):
        return {}


def _other_tmux_sids(provider: str, target_dir: str, exclude_tmux: str = '') -> set[str]:
    try:
        out = subprocess.check_output(
            ['tmux', 'list-sessions', '-F', '#{session_name}\t#{@aw_provider}\t#{@aw_provider_session_id}\t#{@aw_workdir}'],
            text=True, stderr=subprocess.DEVNULL, timeout=2,
        )
    except (OSError, subprocess.SubprocessError):
        return set()
    clean_excl, claimed = exclude_tmux.lstrip('='), set()
    for line in out.splitlines():
        parts = [p.strip() for p in line.split('\t')]
        if len(parts) == 4 and parts[2] and parts[1] == provider and (not clean_excl or parts[0] != clean_excl):
            if not target_dir or not parts[3] or _paths_match(parts[3], target_dir):
                claimed.add(parts[2])
    return claimed


def discover(
    provider_or_directory: str | Path, directory: str | Path | None = None, preferred: str = '',
    *, exclude_claimed: bool = False, ledger_path: str | Path = '', role: str = '',
    tmux_session: str = '', claim: bool = False, since_ns: int = 0,
) -> str:
    """Return best matching session_id for directory.

    Supports both:
    - discover(provider, directory, preferred='')
    - backward-compatible Codex signature: discover(directory, preferred='')
    """
    if isinstance(provider_or_directory, str) and provider_or_directory in PROVIDERS and directory is not None:
        provider = provider_or_directory
        target_dir = str(directory)
        pref = preferred
    elif isinstance(provider_or_directory, Path) or directory is None or (
        isinstance(provider_or_directory, str)
        and ('/' in provider_or_directory or os.sep in provider_or_directory or provider_or_directory in ('.', '..') or Path(provider_or_directory).exists())
    ):
        provider = 'codex'
        target_dir = str(provider_or_directory)
        pref = '' if directory is None else str(directory)
    else:
        raise ValueError(f'unknown provider: {provider_or_directory}')

    resolved_ledger = Path(ledger_path).expanduser() if str(ledger_path).strip() else (
        Path(os.environ['AW_COORDINATION_DIR']).expanduser() / 'session-ledger.json'
        if exclude_claimed and os.environ.get('AW_COORDINATION_DIR') else None
    )

    def _select() -> str:
        rows = _scan_provider(provider, target_dir)
        if not rows:
            return ''
        ledger_doc = _read_ledger_doc(resolved_ledger)
        raw_claims = ledger_doc.get('claims')
        claims = dict(raw_claims) if isinstance(raw_claims, dict) else {}
        role_key = role.strip() or tmux_session.lstrip('=').strip()
        if role_key and isinstance(claims.get(role_key), dict) and claims[role_key].get('provider') == provider:
            ex_sid = str(claims[role_key].get('session_id') or '')
            other_sids = {str(v.get('session_id')) for k, v in claims.items() if k != role_key and isinstance(v, dict) and v.get('session_id')}
            if ex_sid and ex_sid not in other_sids and any(r['session_id'] == ex_sid for r in rows):
                return ex_sid
        excluded: set[str] = set()
        if exclude_claimed or claim:
            excluded.update(str(v.get('session_id')) for k, v in claims.items() if (not role_key or k != role_key) and isinstance(v, dict) and v.get('session_id'))
            excluded.update(_other_tmux_sids(provider, target_dir, tmux_session))
        filtered = [r for r in rows if r['session_id'] == pref or r['session_id'] not in excluded]
        if not filtered:
            return ''
        if claim and not pref:
            filtered.sort(
                key=lambda r: (r['_mtime_ns'] >= since_ns if since_ns > 0 else True, r['_mtime_ns'], r['_sort_ts'], r['session_id']),
                reverse=True,
            )
            chosen = filtered[0]['session_id']
        else:
            chosen = max((r['session_id'] == pref, r['_mtime_ns'], r['_sort_ts'], r['session_id']) for r in filtered)[3]
        if claim and resolved_ledger is not None and role_key:
            now_str = dt.datetime.now(dt.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
            prev_role = dict(claims[role_key]) if isinstance(claims.get(role_key), dict) else {}
            clean_tmux = tmux_session.lstrip('=').strip() or str(prev_role.get('tmux_session') or '')
            canon_wt = _canonical_dir(target_dir) or str(prev_role.get('worktree') or '')
            updated_role = dict(prev_role)
            updated_role.update({
                'role': role_key, 'provider': provider, 'session_id': chosen,
                'tmux_session': clean_tmux, 'worktree': canon_wt, 'claimed_at': now_str,
            })
            claims[role_key] = updated_role
            out_doc = dict(ledger_doc)
            out_doc.setdefault('schema_version', 1)
            out_doc['updated_at'] = now_str
            out_doc['claims'] = claims
            resolved_ledger.parent.mkdir(parents=True, exist_ok=True)
            tmp_path = None
            try:
                with tempfile.NamedTemporaryFile(
                    mode='w', encoding='utf-8', dir=resolved_ledger.parent,
                    prefix=f'.{resolved_ledger.name}.', suffix='.tmp', delete=False,
                ) as tf:
                    tmp_path = Path(tf.name)
                    tf.write(json.dumps(out_doc, indent=2, sort_keys=True) + '\n')
                os.replace(tmp_path, resolved_ledger)
            except BaseException:
                if tmp_path is not None:
                    tmp_path.unlink(missing_ok=True)
                raise
        return chosen

    if claim and resolved_ledger is not None:
        lock_file = resolved_ledger.parent / '.session-ledger.lock'
        lock_file.parent.mkdir(parents=True, exist_ok=True)
        flags = os.O_CREAT | os.O_RDWR | getattr(os, 'O_NOFOLLOW', 0)
        fd = os.open(lock_file, flags, 0o600)
        with os.fdopen(fd, 'a+', encoding='utf-8') as lfh:
            fcntl.flock(lfh.fileno(), fcntl.LOCK_EX)
            try:
                return _select()
            finally:
                fcntl.flock(lfh.fileno(), fcntl.LOCK_UN)
    return _select()


def list_sessions(directory: str | Path = '', provider: str = '', limit: int = 30) -> list[dict]:
    """Return discovered sessions across providers sorted newest first."""
    target_dir = str(directory).strip() if directory else ''
    if target_dir == '--all':
        target_dir = ''
    if provider and provider not in PROVIDERS:
        raise ValueError(f'unknown provider: {provider}')
    providers_to_scan = (provider,) if provider else PROVIDERS

    by_key: dict[tuple[str, str], dict] = {}
    for prov in providers_to_scan:
        for row in _scan_provider(prov, target_dir):
            key = (row['provider'], row['session_id'])
            prev = by_key.get(key)
            if prev is None or (row['_sort_ts'], row['_mtime_ns']) > (prev['_sort_ts'], prev['_mtime_ns']):
                by_key[key] = row

    for live in _live_tmux_sessions(target_dir, provider):
        key = (live['provider'], live['session_id'])
        if key in by_key:
            existing = by_key[key]
            if not existing['directory'] and live['directory']:
                existing['directory'] = live['directory']
            if not existing['title'] and live['title']:
                existing['title'] = live['title']
            if live['_sort_ts'] > existing['_sort_ts']:
                existing['updated_at'] = live['updated_at']
                existing['_sort_ts'] = live['_sort_ts']
        else:
            by_key[key] = live

    ordered = sorted(
        by_key.values(),
        key=lambda r: (r['_sort_ts'], r['_mtime_ns'], r['session_id']),
        reverse=True,
    )
    if limit and limit > 0:
        ordered = ordered[:limit]
    return [
        {
            'provider': r['provider'],
            'session_id': r['session_id'],
            'directory': r['directory'],
            'updated_at': r['updated_at'],
            'title': r['title'],
        }
        for r in ordered
    ]


def _cli_main(argv: list[str]) -> int:
    if not argv:
        return 0
    # Backward compatibility: `python3 lib/sessions.py <directory> [preferred]`
    if argv[0] not in ('discover', 'list', '-h', '--help'):
        directory = argv[0]
        preferred = argv[1] if len(argv) > 1 else ''
        print(discover('codex', directory, preferred))
        return 0

    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='subcommand', required=True)

    disc = sub.add_parser('discover')
    disc.add_argument('provider')
    disc.add_argument('directory')
    disc.add_argument('preferred', nargs='?', default='')
    disc.add_argument('--exclude-claimed', action='store_true', dest='exclude_claimed')
    disc.add_argument('--ledger', default='', dest='ledger_path')
    disc.add_argument('--role', default='')
    disc.add_argument('--tmux-session', default='', dest='tmux_session')
    disc.add_argument('--claim', action='store_true')
    disc.add_argument('--since-ns', type=int, default=0, dest='since_ns')

    lst = sub.add_parser('list')
    lst.add_argument('directory', nargs='?', default='')
    lst.add_argument('--provider', default='')
    lst.add_argument('--limit', type=int, default=30)
    lst.add_argument('--all', action='store_true', dest='include_all')
    lst.add_argument('--json', action='store_true', dest='as_json')

    args = parser.parse_args(argv)
    try:
        if args.subcommand == 'discover':
            found = discover(args.provider, args.directory, args.preferred, exclude_claimed=args.exclude_claimed, ledger_path=args.ledger_path, role=args.role, tmux_session=args.tmux_session, claim=args.claim, since_ns=args.since_ns)
            if found:
                print(found)
            return 0
        target_dir = '' if args.include_all else args.directory
        rows = list_sessions(directory=target_dir, provider=args.provider, limit=args.limit)
        if args.as_json:
            print(json.dumps(rows, indent=2))
        else:
            for row in rows:
                print(
                    f"{row['provider']}\t{row['session_id']}\t{row['updated_at']}\t"
                    f"{row['directory']}\t{row['title']}"
                )
        return 0
    except ValueError as error:
        print(f'agent-workspaces: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(_cli_main(sys.argv[1:]))
