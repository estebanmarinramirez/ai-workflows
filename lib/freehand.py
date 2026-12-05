#!/usr/bin/env python3
"""Freehand: one loop, one bash tool, and an editable native transcript."""

from __future__ import annotations

import argparse
import copy
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import subprocess
import sys
import time
import uuid

import freehand_backends as backends

MAX_CAPTURE = 524288
_SESSION_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$")
_PROFILES = ("pillar-writer", "pillar-reader", "trusted", "safe", "yolo")
_LOWER_TIER_NOTE = (
    "[freehand] note: arXiv:2612.02442 shows Freehand excels on frontier high-reasoning models; "
    "lower-tier models may score higher with structured harnesses."
)


def _route_early(raw: list[str]) -> int | None:
    if not raw:
        return None
    if raw[0] in ("--version", "-V"):
        print(f"freehand {backends.VERSION}")
        return 0
    if raw[0] == "auth":
        import freehand_auth
        return freehand_auth.main(raw[1:])
    if raw[0] == "acp":
        import freehand_acp
        return freehand_acp.main(raw[1:])
    if "--acp" in raw:
        import freehand_acp
        return freehand_acp.main([item for item in raw if item != "--acp"])
    return None


def main(argv: list[str] | None = None) -> int:
    raw = list(sys.argv[1:] if argv is None else argv)
    routed = _route_early(raw)
    if routed is not None:
        return routed
    parser = _parser()
    args = parser.parse_args(raw)
    try:
        return run(args)
    except KeyboardInterrupt:
        print("", file=sys.stderr)
        return 130
    except (OSError, RuntimeError, ValueError) as exc:
        print(f"[freehand] {exc}", file=sys.stderr)
        return 1


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="freehand", description="Freehand coding agent harness")
    parser.add_argument("--version", action="version", version=f"freehand {backends.VERSION}")
    parser.add_argument("--model", default="grok-4.7")
    parser.add_argument("--backend", choices=("openai", "xai", "anthropic", "gemini"))
    parser.add_argument("--reasoning-effort", dest="reasoning_effort")
    parser.add_argument("--profile", choices=_PROFILES, default="trusted")
    parser.add_argument("--resume", dest="resume_id")
    parser.add_argument("--continue", dest="continue_latest", action="store_true")
    parser.add_argument("-p", dest="p_arg")
    parser.add_argument("--prompt", dest="inline_prompt")
    parser.add_argument("--prompt-file", dest="prompt_file")
    parser.add_argument("--output-format", choices=("text", "json"), default="text")
    parser.add_argument("--doctor", action="store_true")
    parser.add_argument("--max-turns", type=int, default=200)
    parser.add_argument("--max-cost-usd", type=float)
    parser.add_argument("--default-timeout-s", type=int, default=120)
    parser.add_argument("--cwd")
    parser.add_argument("prompt", nargs="*")
    return parser


def run(args: argparse.Namespace) -> int:
    if args.doctor:
        info = {
            "ok": True,
            "default_model": args.model,
            "sandbox_exec": os.path.isfile("/usr/bin/sandbox-exec"),
            "sessions_root": str(sessions_root()),
        }
        print(json.dumps(info, indent=2) if args.output_format == "json" else f"ok freehand ({info['sessions_root']})")
        return 0
    if args.resume_id and args.continue_latest:
        raise ValueError("pass --resume or --continue, not both")
    if args.max_turns < 1:
        raise ValueError("--max-turns must be at least 1")
    if args.max_cost_usd is not None and args.max_cost_usd < 0:
        raise ValueError("--max-cost-usd must be >= 0")
    if not 1 <= args.default_timeout_s <= 86400:
        raise ValueError("--default-timeout-s must be between 1 and 86400")
    supplied = sum(bool(x) for x in (args.p_arg, args.inline_prompt, args.prompt_file, args.prompt))
    if supplied > 1:
        raise ValueError("pass only one prompt source (--prompt, --prompt-file, -p, or positional prompt)")
    backend = backends.detect_backend(args.model, args.backend)
    if backends.is_lower_tier(args.model):
        print(_LOWER_TIER_NOTE, file=sys.stderr)
    root = sessions_root()
    session_dir, meta, messages = _open_session(args, root, backend)
    transcript = session_dir / "transcript.json"
    system_prompt = backends.render_system_prompt(str(transcript), backend)
    interactive = not any((args.p_arg, args.inline_prompt, args.prompt_file, args.prompt)) and sys.stdin.isatty()
    initial = _initial_prompt(args)
    if initial:
        messages = _append_user(messages, backend, system_prompt, initial, fresh=not meta.get("turns"))
    elif not messages and interactive:
        initial = _prompt_user()
        if initial is None:
            return 0
        messages = _append_user(messages, backend, system_prompt, initial, fresh=True)
    elif not messages:
        raise ValueError("a prompt is required in non-interactive mode")
    print(
        f"[freehand] session {meta['session_id']} model={args.model} backend={backend} profile={args.profile}",
        file=sys.stderr,
    )
    totals = {
        "input_tokens": int(meta.get("input_tokens") or 0),
        "cached_input_tokens": int(meta.get("cached_input_tokens") or 0),
        "output_tokens": int(meta.get("output_tokens") or 0),
        "cost_usd": float(meta.get("cost_usd") or 0.0),
    }
    turn = int(meta.get("turns") or 0)
    while True:
        if turn >= args.max_turns:
            print(f"[freehand] stopped: max turns ({args.max_turns}) reached", file=sys.stderr)
            _persist(session_dir, meta, messages, totals, turn)
            return 0
        if args.max_cost_usd is not None and totals["cost_usd"] >= args.max_cost_usd:
            print(
                f"[freehand] stopped: cost ceiling ${args.max_cost_usd:.4f} reached (${totals['cost_usd']:.4f})",
                file=sys.stderr,
            )
            _persist(session_dir, meta, messages, totals, turn)
            return 0
        _write_transcript(transcript, messages)
        turn += 1
        completion = backends.complete(
            backend=backend, model=args.model, messages=messages,
            system_prompt=system_prompt, reasoning_effort=args.reasoning_effort,
        )
        totals["input_tokens"] += completion.input_tokens
        totals["cached_input_tokens"] += completion.cached_tokens
        totals["output_tokens"] += completion.output_tokens
        totals["cost_usd"] += backends.price_usd(
            args.model, completion.input_tokens, completion.cached_tokens, completion.output_tokens,
        )
        if not completion.tool_calls:
            messages = list(messages) + [completion.assistant]
            _persist(session_dir, meta, messages, totals, turn)
            text = backends.visible_text(backend, completion.assistant)
            if args.output_format == "json" and not interactive:
                print(json.dumps({
                    "session_id": meta["session_id"], "model": args.model,
                    "backend": backend, "turns": turn, "result": text, **totals,
                }, indent=2))
            elif text:
                print(text)
            if not interactive:
                return 0
            follow = _prompt_user()
            if follow is None:
                return 0
            messages = list(messages) + [backends.user_message(backend, follow)]
            continue
        meter = _meter_line(turn, completion, totals, str(meta["created_at"]))
        messages = _run_tool_calls(
            calls=completion.tool_calls, assistant=completion.assistant, messages=messages,
            backend=backend, transcript=transcript, cwd=Path(meta["cwd"]),
            session_dir=session_dir, profile=args.profile, default_timeout=args.default_timeout_s, meter=meter,
        )
        _persist(session_dir, meta, messages, totals, turn)


def _open_session(
    args: argparse.Namespace, root: Path, backend: str,
) -> tuple[Path, dict, list]:
    now = _now()
    if args.continue_latest:
        session_id = _latest_session_id(root)
        if not session_id:
            raise ValueError("no freehand session to continue")
    else:
        session_id = args.resume_id
    if session_id:
        if not _SESSION_ID_RE.fullmatch(session_id):
            raise ValueError(f"invalid session id: {session_id!r}")
        session_dir = root / session_id
        meta_path = session_dir / "meta.json"
        transcript = session_dir / "transcript.json"
        if not meta_path.is_file() or not transcript.is_file():
            raise ValueError(f"session not found: {session_id}")
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        messages = json.loads(transcript.read_text(encoding="utf-8"))
        if not isinstance(meta, dict) or not isinstance(messages, list):
            raise ValueError(f"session {session_id} is unreadable")
        if args.cwd:
            meta["cwd"] = str(Path(args.cwd).expanduser().resolve())
        meta["model"] = args.model
        meta["backend"] = backend
        meta["profile"] = args.profile
        meta["updated_at"] = now
        return session_dir, meta, messages
    cwd = Path(args.cwd).expanduser().resolve() if args.cwd else Path.cwd().resolve()
    if not cwd.is_dir():
        raise ValueError(f"cwd is not a directory: {cwd}")
    session_id = uuid.uuid4().hex
    session_dir = root / session_id
    _ensure_private_dir(session_dir)
    meta = {
        "session_id": session_id, "cwd": str(cwd), "model": args.model, "backend": backend,
        "profile": args.profile, "created_at": now, "updated_at": now, "turns": 0,
        "input_tokens": 0, "cached_input_tokens": 0, "output_tokens": 0, "cost_usd": 0.0, "title": "",
    }
    return session_dir, meta, []


def _append_user(messages: list, backend: str, system_prompt: str, text: str, fresh: bool) -> list:
    if fresh or not messages:
        return backends.initial_messages(backend, system_prompt, text)
    return list(messages) + [backends.user_message(backend, text)]


def _initial_prompt(args: argparse.Namespace) -> str | None:
    if args.prompt_file:
        return Path(args.prompt_file).expanduser().read_text(encoding="utf-8")
    if args.inline_prompt:
        return args.inline_prompt
    if args.p_arg:
        candidate = Path(args.p_arg).expanduser()
        return candidate.read_text(encoding="utf-8") if candidate.is_file() else args.p_arg
    if args.prompt:
        return " ".join(args.prompt)
    if not sys.stdin.isatty():
        data = sys.stdin.read()
        return data if data.strip() else None
    return None


def _prompt_user() -> str | None:
    try:
        line = input("freehand> ")
    except EOFError:
        print("", file=sys.stderr)
        return None
    text = line.strip()
    return text or None


def _run_tool_calls(
    *, calls: list[backends.ToolCall], assistant: dict, messages: list, backend: str,
    transcript: Path, cwd: Path, session_dir: Path, profile: str, default_timeout: int, meter: str,
) -> list:
    state = list(messages)
    outputs: list[tuple[str, str]] = []
    for index, call in enumerate(calls):
        backup = copy.deepcopy(state)
        pre_hash = _file_sha256(transcript)
        raw = _execute_call(call, cwd, session_dir, transcript, profile, default_timeout)
        raw = _adopt_edit(transcript, backend, backup, pre_hash, raw)
        if index == len(calls) - 1:
            raw = _append_block(raw, meter)
        outputs.append((call.call_id or f"call_{index + 1}", raw))
        # A rejected edit is restored before we get here. A changed hash is a valid edit.
        on_disk = json.loads(transcript.read_text(encoding="utf-8"))
        edited = backends.validate_messages(backend, on_disk) is None and _file_sha256(transcript) != pre_hash
        base = on_disk if edited else backup
        state = backends.reattach_pending(
            backend, base, assistant, backends.tool_result_messages(backend, outputs),
        )
        _write_transcript(transcript, state)
    return state


def _adopt_edit(transcript: Path, backend: str, backup: list, pre_hash: str | None, raw: str) -> str:
    post_hash = _file_sha256(transcript)
    if post_hash == pre_hash:
        return raw
    reason = "transcript.json is missing"
    try:
        edited = json.loads(transcript.read_text(encoding="utf-8"))
    except json.JSONDecodeError:
        reason = "invalid JSON"
    except OSError as exc:
        reason = _short_reason(exc)
    else:
        reason = backends.validate_messages(backend, edited) or ""
        if not reason:
            return raw
    _write_transcript(transcript, backup)
    return f"[harness] transcript.json edit rejected ({reason}); reverted to previous valid state\n{raw}"


def _execute_call(
    call: backends.ToolCall, cwd: Path, session_dir: Path, transcript: Path, profile: str, default_timeout: int,
) -> str:
    if call.error:
        return f"[harness] {call.error}"
    if call.name != "bash":
        return f"[harness] unknown tool {call.name or '(empty)'}"
    arguments = call.arguments or {}
    command = arguments.get("command")
    if not isinstance(command, str) or not command:
        return "[harness] bash requires a command string"
    try:
        timeout_s = _timeout_value(arguments.get("timeout_s"), default_timeout)
    except ValueError as exc:
        return f"[harness] {exc}"
    before = _git_porcelain(cwd) if profile == "pillar-reader" else None
    output = _run_bash(command, timeout_s, cwd, session_dir, transcript, profile)
    if profile == "pillar-reader" and before is not None:
        after = _git_porcelain(cwd)
        if after is not None and after != before:
            _restore_worktree(cwd, before, after)
            output = "[harness] pillar-reader blocked a worktree mutation; restored previous git status\n" + output
    return output


def _timeout_value(raw: object, default_timeout: int) -> int:
    if raw is None:
        return default_timeout
    if isinstance(raw, bool) or not isinstance(raw, int):
        raise ValueError("timeout_s must be an integer")
    if not 1 <= raw <= 86400:
        raise ValueError("timeout_s must be between 1 and 86400")
    return raw


def _run_bash(command: str, timeout_s: int, cwd: Path, session_dir: Path, transcript: Path, profile: str) -> str:
    env = backends.sanitized_bash_env(session_dir, transcript)
    argv = _command_argv(command, profile, cwd, session_dir)
    proc = subprocess.Popen(
        argv, cwd=str(cwd), env=env, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True,
    )
    return _capture(proc, timeout_s)


def _command_argv(command: str, profile: str, cwd: Path, session_dir: Path) -> list[str]:
    bash = ["/bin/bash", "-lc", command]
    sandbox = "/usr/bin/sandbox-exec"
    if os.environ.get("FREEHAND_NO_SANDBOX") == "1":
        return bash
    if not os.path.isfile(sandbox):
        if profile in ("pillar-reader", "safe"):
            raise OSError(f"sandbox-exec unavailable for {profile} profile; set FREEHAND_NO_SANDBOX=1 to override")
        return bash
    if profile in ("pillar-reader", "safe"):
        policy = _reader_policy(session_dir, cwd)
    elif profile in ("pillar-writer", "trusted"):
        policy = _writer_policy(cwd, session_dir)
    else:
        return bash
    return [sandbox, "-p", policy, *bash]


def _sbpl_path(path: Path) -> str:
    text = os.path.realpath(path)
    if '"' in text or "\\" in text or "\n" in text:
        raise ValueError(f"refusing to interpolate unsafe sandbox path: {text}")
    return text


def _sbpl_tmpdir() -> str | None:
    raw = os.environ.get("TMPDIR", "").strip()
    if not raw or Path(raw).resolve() == Path("/"):
        return None
    return _sbpl_path(Path(raw))


def _reader_policy(session_dir: Path, cwd: Path | None = None) -> str:
    lines = ["(version 1)", "(allow default)", "(deny file-write*)", '(allow file-write* (literal "/dev/null"))']
    tmpdir = _sbpl_tmpdir()
    if tmpdir:
        lines.append(f'(allow file-write* (subpath "{tmpdir}"))')
    if cwd is not None:
        lines.append(f'(deny file-write* (subpath "{_sbpl_path(cwd)}"))')
    lines.append(f'(allow file-write* (subpath "{_sbpl_path(session_dir)}"))')
    lines.append("")
    return "\n".join(lines)


def _writer_policy(cwd: Path, session_dir: Path) -> str:
    lines = ["(version 1)", "(allow default)", "(deny file-write*)"]
    for path in (cwd, session_dir):
        lines.append(f'(allow file-write* (subpath "{_sbpl_path(path)}"))')
    lines.append('(allow file-write* (literal "/dev/null"))')
    tmpdir = _sbpl_tmpdir()
    if tmpdir:
        lines.append(f'(allow file-write* (subpath "{tmpdir}"))')
    lines.append("")
    return "\n".join(lines)


def _capture(proc: subprocess.Popen[bytes], timeout_s: int) -> str:
    assert proc.stdout is not None
    fd = proc.stdout.fileno()
    os.set_blocking(fd, False)
    chunks: list[bytes] = []
    total = 0
    truncated = False
    timed_out = False
    deadline = time.monotonic() + timeout_s
    while not truncated:
        if proc.poll() is not None:
            total, truncated = _drain(fd, chunks, total)
            break
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            timed_out = True
            break
        ready, _, _ = select.select([fd], [], [], min(remaining, 0.2))
        if not ready:
            continue
        try:
            data = os.read(fd, 65536)
        except BlockingIOError:
            continue
        if not data:
            if proc.poll() is not None:
                break
            continue
        total, hit = _absorb(chunks, total, data)
        if hit:
            truncated = True
            break
    if timed_out or truncated:
        _terminate_group(proc)
        _drain(fd, chunks, total)
    else:
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            _terminate_group(proc)
    proc.stdout.close()
    text = b"".join(chunks).decode("utf-8", "replace")
    if truncated:
        text = _append_block(text, "[harness] output truncated at 524288 bytes")
    if timed_out:
        text = _append_block(text, f"[harness] command timed out after {timeout_s}s (exit 124)")
    return text


def _absorb(chunks: list[bytes], total: int, data: bytes) -> tuple[int, bool]:
    if total >= MAX_CAPTURE:
        return total, True
    room = MAX_CAPTURE - total
    if len(data) <= room:
        chunks.append(data)
        return total + len(data), False
    chunks.append(data[:room])
    return MAX_CAPTURE, True


def _drain(fd: int, chunks: list[bytes], total: int) -> tuple[int, bool]:
    truncated = total >= MAX_CAPTURE
    while total < MAX_CAPTURE:
        try:
            data = os.read(fd, 65536)
        except (BlockingIOError, OSError):
            break
        if not data:
            break
        total, truncated = _absorb(chunks, total, data)
        if truncated:
            break
    return total, truncated


def _terminate_group(proc: subprocess.Popen[bytes]) -> None:
    _signal_group(proc.pid, signal.SIGTERM)
    time.sleep(0.2)
    _signal_group(proc.pid, signal.SIGKILL)
    try:
        proc.wait(timeout=2)
    except subprocess.TimeoutExpired:
        _signal_group(proc.pid, signal.SIGKILL)
        proc.wait(timeout=2)


def _signal_group(pid: int, sig: int) -> None:
    try:
        os.killpg(pid, sig)
    except ProcessLookupError:
        return
    except PermissionError:
        try:
            os.kill(pid, sig)
        except ProcessLookupError:
            return


def _git_porcelain(cwd: Path) -> str | None:
    try:
        proc = subprocess.run(["git", "status", "--porcelain"], cwd=str(cwd), capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return proc.stdout if proc.returncode == 0 else None


def _restore_worktree(cwd: Path, before: str, after: str) -> None:
    subprocess.run(["git", "restore", "--worktree", "--staged", "."], cwd=str(cwd), capture_output=True, text=True, timeout=20)
    cwd_real, current = cwd.resolve(), _git_porcelain(cwd) or after
    for rel in _untracked(current) - _untracked(before):
        target = _safe_untracked_target(cwd_real, rel)
        if target is None:
            continue
        try:
            if target.is_symlink():
                target.unlink()
            elif target.is_dir():
                fd = os.open(target, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0))
                os.close(fd)
                shutil.rmtree(target)
            elif target.exists():
                target.unlink()
        except OSError:
            continue


def _safe_untracked_target(cwd_real: Path, rel: str) -> Path | None:
    clean = rel.rstrip("/")
    if not clean or "\x00" in clean or clean.startswith("/"):
        return None
    parts = Path(clean).parts
    if Path(clean).is_absolute() or any(part in ("", ".", "..") for part in parts):
        return None
    cur = cwd_real
    for part in parts[:-1]:
        cur = cur / part
        if cur.is_symlink() or not cur.is_dir():
            return None
    target = cur / parts[-1]
    if target.is_symlink():
        return target
    try:
        target_real = target.resolve()
        target_real.relative_to(cwd_real)
    except (OSError, ValueError):
        return None
    return None if target_real == cwd_real else target


_GIT_ESCAPES = {"a": 7, "b": 8, "t": 9, "n": 10, "v": 11, "f": 12, "r": 13, '"': 34, "\\": 92}


def _unquote_git_path(raw: str) -> str | None:
    if not raw:
        return None
    if not (len(raw) >= 2 and raw[0] == '"' and raw[-1] == '"'):
        return raw
    inner, out, pos = raw[1:-1], bytearray(), 0
    for match in re.finditer(r'\\([abtnvfr"\\]|[0-7]{3}|.)', inner):
        out.extend(inner[pos:match.start()].encode("utf-8"))
        tok = match.group(1)
        if tok in _GIT_ESCAPES:
            out.append(_GIT_ESCAPES[tok])
        elif len(tok) == 3 and all("0" <= c <= "7" for c in tok):
            out.append(int(tok, 8))
        else:
            return None
        pos = match.end()
    if inner[pos:].endswith("\\"):
        return None
    out.extend(inner[pos:].encode("utf-8"))
    return out.decode("utf-8", "strict")


def _untracked(text: str) -> set[str]:
    return {p for line in text.splitlines() if line.startswith("?? ") and (p := _unquote_git_path(line[3:]))}


def _meter_line(turn: int, completion: backends.Completion, totals: dict, created_at: str) -> str:
    elapsed = _elapsed_minutes(created_at)
    return (
        f"[harness] turn {turn} | context {completion.input_tokens} tokens | "
        f"total in {totals['input_tokens']} (cached {totals['cached_input_tokens']}) "
        f"out {totals['output_tokens']} | ${totals['cost_usd']:.4f} | {elapsed:.1f} min elapsed"
    )


def _elapsed_minutes(created_at: str) -> float:
    try:
        created = dt.datetime.fromisoformat(created_at.replace("Z", "+00:00"))
    except ValueError:
        return 0.0
    return max(0.0, (dt.datetime.now(dt.timezone.utc) - created).total_seconds() / 60.0)


def _append_block(text: str, block: str) -> str:
    if text and not text.endswith("\n"):
        return text + "\n" + block
    return text + block


def _persist(session_dir: Path, meta: dict, messages: list, totals: dict, turns: int) -> None:
    meta["turns"] = turns
    meta["input_tokens"] = totals["input_tokens"]
    meta["cached_input_tokens"] = totals["cached_input_tokens"]
    meta["output_tokens"] = totals["output_tokens"]
    meta["cost_usd"] = round(float(totals["cost_usd"]), 6)
    meta["updated_at"] = _now()
    if not meta.get("title"):
        meta["title"] = _title_from(messages)
    _write_transcript(session_dir / "transcript.json", messages)
    _write_json(session_dir / "meta.json", meta)


def _title_from(messages: list) -> str:
    for message in messages:
        if not isinstance(message, dict):
            continue
        if message.get("role") != "user":
            continue
        content = message.get("content")
        if isinstance(content, str) and content.strip():
            return " ".join(content.split())[:80]
        parts = message.get("parts")
        if isinstance(parts, list):
            for part in parts:
                if isinstance(part, dict) and isinstance(part.get("text"), str) and part["text"].strip():
                    return " ".join(part["text"].split())[:80]
    return ""


def _write_transcript(path: Path, messages: list) -> None:
    _write_json(path, messages)


def _write_json(path: Path, payload: object) -> None:
    if path.is_symlink():
        raise ValueError(f"refusing to write symlink: {path}")
    _ensure_private_dir(path.parent)
    text = json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
    temporary = path.with_name(f".{path.name}.{os.getpid()}.tmp")
    if temporary.is_symlink():
        raise ValueError(f"refusing to write symlink temp file: {temporary}")
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(temporary, flags, 0o600)
    try:
        os.write(fd, text.encode("utf-8"))
        os.fsync(fd)
    finally:
        os.close(fd)
    os.chmod(temporary, 0o600)
    os.replace(temporary, path)
    os.chmod(path, 0o600)


def _ensure_private_dir(path: Path) -> None:
    path.mkdir(parents=True, exist_ok=True)
    os.chmod(path, 0o700)
    if path.name != "freehand-sessions" and path.parent.name == "freehand-sessions":
        try:
            os.chmod(path.parent, 0o700)
        except OSError:
            return


def _file_sha256(path: Path) -> str | None:
    if not path.is_file():
        return None
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def sessions_root() -> Path:
    base = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local" / "share")
    return Path(base) / "agent-workspaces" / "freehand-sessions"


def _latest_session_id(root: Path) -> str:
    best_key = ""
    best_id = ""
    if not root.is_dir():
        return ""
    for entry in root.iterdir():
        meta_path = entry / "meta.json"
        if not entry.is_dir() or not meta_path.is_file():
            continue
        try:
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if not isinstance(meta, dict):
            continue
        session_id = str(meta.get("session_id") or entry.name)
        key = str(meta.get("updated_at") or "") + "\0" + session_id
        if key >= best_key:
            best_key = key
            best_id = session_id
    return best_id


def _now() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _short_reason(exc: BaseException) -> str:
    text = " ".join(str(exc).split())
    return (text or exc.__class__.__name__)[:180]


if __name__ == "__main__":
    raise SystemExit(main())
