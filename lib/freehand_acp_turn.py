#!/usr/bin/env python3
"""One Freehand ACP turn: workspace-write bash, or no-shell file tools."""

from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import threading
from typing import Any

import freehand
import freehand_backends as backends

MAX_TURNS = 200
DEFAULT_TIMEOUT_S = 120
MAX_WRITE_BYTES = 1_048_576
_RESERVED_SESSION_FILES = frozenset({"meta.json", "transcript.json"})
FILE_TOOLS = ("read_file", "write_file", "list_dir")
_PATH_SCHEMA = {"type": "string", "description": "Workspace-relative or absolute path."}
_CONTENT_SCHEMA = {"type": "string", "description": "UTF-8 file contents."}
PERMISSION_OPTIONS = [
    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
    {"optionId": "reject", "name": "Reject", "kind": "reject_once"},
]


class TurnCancelled(Exception):
    pass


class PromptFailure(Exception):
    def __init__(self, code: int, message: str, data: dict[str, Any] | None = None) -> None:
        super().__init__(message)
        self.code = code
        self.data = data or {}


def render_noshell_prompt(transcript_path: str, backend: str) -> str:
    text = backends.render_system_prompt(transcript_path, backend)
    return text.replace(
        "Tool: bash.",
        "Tools: read_file(path), write_file(path, content), list_dir(path).",
        1,
    )


def usage_params(session_id: str, used: int, cost: float, context_window: int) -> dict[str, Any]:
    return {
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "usage_update",
            "used": int(used),
            "size": int(context_window),
            "cost": {"amount": round(float(cost), 6), "currency": "USD"},
        },
    }


def map_model_error(exc: BaseException) -> dict[str, Any] | None:
    text = str(exc)
    if re.search(r"missing [A-Z0-9_]*API_KEY", text):
        return {"code": -32000, "message": "Authentication required", "data": {"status": 401}}
    match = re.search(r"HTTP (\d+)", text)
    status = int(match.group(1)) if match else None
    lowered = text.lower()
    if (
        status == 401
        or "unauthorized" in lowered
        or "incorrect api key" in lowered
        or "invalid api key" in lowered
        or "invalid_api_key" in lowered
    ):
        return {"code": -32000, "message": "Authentication required", "data": {"status": 401}}
    if status == 402:
        return {"code": -32003, "message": "Payment required", "data": {"status": 402}}
    if status == 429 or "rate limit" in lowered or "rate-limit" in lowered or "quota" in lowered:
        return {"code": -32003, "message": "Rate limited", "data": {"status": 429}}
    return None


def classify_path(cwd: Path, session_dir: Path, raw: str) -> tuple[Path, str]:
    """Return (resolved path, zone) where zone is session, workspace, or outside."""
    requested = Path(raw)
    if not requested.is_absolute():
        requested = cwd / requested
    resolved = requested.resolve()
    if _within(resolved, session_dir.resolve()):
        return resolved, "session"
    if _within(resolved, cwd.resolve()):
        return resolved, "workspace"
    return resolved, "outside"


def tools_for(backend: str, mode: str) -> list[dict[str, Any]]:
    if mode != "no-shell":
        if backend == "anthropic":
            return backends.anthropic_tools()
        if backend == "gemini":
            return backends.gemini_tools()
        return backends.openai_tools()
    specs = _file_specs()
    if backend == "anthropic":
        return [{"name": name, "description": desc, "input_schema": schema} for name, desc, schema in specs]
    if backend == "gemini":
        return [{
            "functionDeclarations": [
                {"name": name, "description": desc, "parameters": schema} for name, desc, schema in specs
            ],
        }]
    return [{
        "type": "function",
        "function": {"name": name, "description": desc, "parameters": schema},
    } for name, desc, schema in specs]


def execute(
    server: Any,
    session: Any,
    *,
    text: str,
    mode: str,
    model: str,
    backend: str,
    thought: str,
    ask_execute: bool,
    context_window: int,
) -> dict[str, Any]:
    transcript = session.session_dir / "transcript.json"
    system_prompt = (
        render_noshell_prompt(str(transcript), backend)
        if mode == "no-shell"
        else backends.render_system_prompt(str(transcript), backend)
    )
    fresh = not int(session.meta.get("turns") or 0)
    messages = freehand._append_user(list(session.messages), backend, system_prompt, text, fresh=fresh)
    totals = dict(session.totals)
    turn = int(session.turn)
    prompt_in = prompt_out = prompt_cached = 0
    prompt_cost = 0.0
    while True:
        if session.cancel_event.is_set():
            raise TurnCancelled()
        if turn >= MAX_TURNS:
            note = f"[freehand] stopped: max turns ({MAX_TURNS}) reached"
            session.sync(messages, totals, turn, int(session.meta.get("context_tokens") or 0))
            _chunk(server, session.session_id, note)
            return _stop(prompt_in, prompt_out, prompt_cached, prompt_cost, turn, session.last_meter)
        freehand._write_transcript(transcript, messages)
        turn += 1
        try:
            completion = backends.complete(
                backend=backend,
                model=model,
                messages=messages,
                system_prompt=system_prompt,
                reasoning_effort=thought,
                tools=tools_for(backend, mode),
            )
        except RuntimeError as exc:
            mapped = map_model_error(exc)
            if mapped:
                raise PromptFailure(int(mapped["code"]), str(mapped["message"]), mapped.get("data")) from exc
            raise
        delta = backends.price_usd(model, completion.input_tokens, completion.cached_tokens, completion.output_tokens)
        totals["input_tokens"] += completion.input_tokens
        totals["cached_input_tokens"] += completion.cached_tokens
        totals["output_tokens"] += completion.output_tokens
        totals["cost_usd"] += delta
        prompt_in += completion.input_tokens
        prompt_cached += completion.cached_tokens
        prompt_out += completion.output_tokens
        prompt_cost += delta
        meter = freehand._meter_line(turn, completion, totals, str(session.meta.get("created_at") or ""))
        session.last_meter = meter
        server.notify("session/update", usage_params(
            session.session_id, completion.input_tokens, totals["cost_usd"], context_window,
        ))
        if not completion.tool_calls:
            messages = list(messages) + [completion.assistant]
            session.sync(messages, totals, turn, completion.input_tokens)
            if session.cancel_event.is_set():
                raise TurnCancelled()
            _chunk(server, session.session_id, backends.visible_text(backend, completion.assistant))
            return _stop(prompt_in, prompt_out, prompt_cached, prompt_cost, turn, meter)
        try:
            messages = _apply_tools(
                server, session, messages=messages, assistant=completion.assistant,
                calls=completion.tool_calls, backend=backend, mode=mode, meter=meter,
                ask_execute=ask_execute,
            )
        except TurnCancelled:
            session.sync(messages, totals, turn, completion.input_tokens)
            raise
        session.sync(messages, totals, turn, completion.input_tokens)


def _stop(prompt_in: int, prompt_out: int, prompt_cached: int, prompt_cost: float, turns: int, meter: str) -> dict[str, Any]:
    return {
        "stopReason": "end_turn",
        "usage": {
            "inputTokens": prompt_in,
            "outputTokens": prompt_out,
            "cachedReadTokens": prompt_cached,
            "totalTokens": prompt_in + prompt_out,
        },
        "_meta": {
            "usage": {"costUsd": round(float(prompt_cost), 6)},
            "freehand": {"turns": turns, "meter": meter},
        },
    }


def _chunk(server: Any, session_id: str, text: str) -> None:
    server.notify("session/update", {
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text},
        },
    })


def _apply_tools(
    server: Any,
    session: Any,
    *,
    messages: list,
    assistant: dict,
    calls: list[backends.ToolCall],
    backend: str,
    mode: str,
    meter: str,
    ask_execute: bool,
) -> list:
    transcript = session.session_dir / "transcript.json"
    state = list(messages)
    outputs: list[tuple] = []
    for index, call in enumerate(calls):
        if session.cancel_event.is_set():
            raise TurnCancelled()
        backup = copy.deepcopy(state)
        pre_hash = freehand._file_sha256(transcript)
        call_id = call.call_id or f"call_{index + 1}"
        try:
            raw, status = _perform(
                server, session, call, call_id, mode=mode, ask_execute=ask_execute,
            )
        except TurnCancelled:
            _tool_update(server, session.session_id, call_id, "failed")
            raise
        raw = freehand._adopt_edit(transcript, backend, backup, pre_hash, raw)
        if index == len(calls) - 1:
            raw = freehand._append_block(raw, meter)
        _tool_update(server, session.session_id, call_id, status)
        outputs.append((call_id, raw, call.name or "bash"))
        on_disk = json.loads(transcript.read_text(encoding="utf-8"))
        edited = (
            backends.validate_messages(backend, on_disk) is None
            and freehand._file_sha256(transcript) != pre_hash
        )
        base = on_disk if edited else backup
        state = backends.reattach_pending(
            backend, base, assistant, backends.tool_result_messages(backend, outputs),
        )
        freehand._write_transcript(transcript, state)
    return state


def _perform(
    server: Any,
    session: Any,
    call: backends.ToolCall,
    call_id: str,
    *,
    mode: str,
    ask_execute: bool,
) -> tuple[str, str]:
    kind = _kind_for(call.name)
    title = _title(call.name or "tool", "")
    location = str(session.cwd)
    if call.error:
        _tool_call(server, session.session_id, call_id, title, "other", location)
        return f"[harness] {call.error}", "failed"
    if mode == "no-shell":
        return _perform_file(server, session, call, call_id)
    if call.name != "bash":
        _tool_call(server, session.session_id, call_id, _title(call.name or "tool", ""), "other", location)
        return f"[harness] unknown tool {call.name or '(empty)'}", "failed"
    arguments = call.arguments or {}
    command = arguments.get("command")
    if not isinstance(command, str) or not command:
        _tool_call(server, session.session_id, call_id, "bash", kind, location)
        return "[harness] bash requires a command string", "failed"
    try:
        timeout_s = freehand._timeout_value(arguments.get("timeout_s"), DEFAULT_TIMEOUT_S)
    except ValueError as exc:
        _tool_call(server, session.session_id, call_id, _title("bash", command), kind, location)
        return f"[harness] {exc}", "failed"
    title = _title("bash", command)
    if ask_execute:
        decision = _permission(server, session, call_id, title, "execute", location)
        if decision == "cancel":
            raise TurnCancelled()
        if decision != "allow":
            _tool_call(server, session.session_id, call_id, title, "execute", location)
            return "error: permission denied", "failed"
    if session.cancel_event.is_set():
        raise TurnCancelled()
    _tool_call(server, session.session_id, call_id, title, "execute", location)
    try:
        output = _run_bash(session, command, timeout_s)
    except TurnCancelled:
        raise
    except OSError as exc:
        return f"[harness] {freehand._short_reason(exc)}", "failed"
    return output, "completed"


def _perform_file(server: Any, session: Any, call: backends.ToolCall, call_id: str) -> tuple[str, str]:
    name = call.name or ""
    if name not in FILE_TOOLS:
        title = _title(name or "tool", "")
        _tool_call(server, session.session_id, call_id, title, "other", str(session.cwd))
        return "error: tool not available", "failed"
    arguments = call.arguments or {}
    raw_path = arguments.get("path")
    if not isinstance(raw_path, str) or not raw_path.strip():
        _tool_call(server, session.session_id, call_id, name, _kind_for(name), str(session.cwd))
        return "error: path is required", "failed"
    if name == "write_file" and not isinstance(arguments.get("content"), str):
        _tool_call(server, session.session_id, call_id, name, "edit", str(session.cwd))
        return "error: content must be a string", "failed"
    try:
        requested = Path(raw_path)
        if not requested.is_absolute():
            requested = session.cwd / requested
        resolved, zone = classify_path(session.cwd, session.session_dir, raw_path)
    except (OSError, RuntimeError) as exc:
        _tool_call(server, session.session_id, call_id, name, _kind_for(name), str(session.cwd))
        return f"error: {freehand._short_reason(exc)}", "failed"
    display = _display(session.cwd, raw_path, resolved)
    title = _title(name, display)
    kind = _kind_for(name)
    location = str(resolved)
    if zone == "outside":
        _tool_call(server, session.session_id, call_id, title, kind, location)
        return "error: path is outside workspace", "failed"
    if name == "write_file":
        content = arguments.get("content")
        assert isinstance(content, str)
        if len(content.encode("utf-8")) > MAX_WRITE_BYTES:
            _tool_call(server, session.session_id, call_id, title, kind, location)
            return f"error: content exceeds {MAX_WRITE_BYTES} byte write limit", "failed"
        if zone == "session" and _is_reserved_session_path(resolved, session.session_dir):
            _tool_call(server, session.session_id, call_id, title, kind, location)
            return "error: cannot overwrite reserved session file", "failed"
    if zone == "workspace":
        decision = _permission(server, session, call_id, title, kind, location)
        if decision == "cancel":
            raise TurnCancelled()
        if decision != "allow":
            _tool_call(server, session.session_id, call_id, title, kind, location)
            return "error: permission denied", "failed"
    if session.cancel_event.is_set():
        raise TurnCancelled()
    _tool_call(server, session.session_id, call_id, title, kind, location)
    try:
        if name == "read_file":
            return _read_file(resolved), "completed"
        if name == "list_dir":
            return _list_dir(resolved), "completed"
        content = arguments.get("content")
        assert isinstance(content, str)
        return _write_file(requested, content, session.cwd, session.session_dir), "completed"
    except OSError as exc:
        return f"error: {freehand._short_reason(exc)}", "failed"


def _permission(server: Any, session: Any, call_id: str, title: str, kind: str, location: str) -> str:
    if session.cancel_event.is_set():
        return "cancel"
    result = server.request("session/request_permission", {
        "sessionId": session.session_id,
        "toolCall": {
            "toolCallId": call_id,
            "title": title,
            "kind": kind,
            "status": "pending",
            "locations": [{"path": location}],
        },
        "options": PERMISSION_OPTIONS,
    }, session.cancel_event)
    outcome = result.get("outcome") if isinstance(result, dict) else None
    if not isinstance(outcome, dict):
        return "reject"
    if outcome.get("outcome") == "cancelled" or session.cancel_event.is_set():
        return "cancel"
    if outcome.get("outcome") == "selected" and outcome.get("optionId") == "allow":
        return "allow"
    return "reject"


def _run_bash(session: Any, command: str, timeout_s: int) -> str:
    transcript = session.session_dir / "transcript.json"
    env = backends.sanitized_bash_env(session.session_dir, transcript)
    argv = freehand._command_argv(command, "pillar-writer", session.cwd, session.session_dir)
    proc = subprocess.Popen(
        argv,
        cwd=str(session.cwd),
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        start_new_session=True,
    )
    session.attach_proc(proc)
    watcher = threading.Thread(target=_kill_when_cancelled, args=(proc, session.cancel_event), daemon=True)
    watcher.start()
    try:
        if session.cancel_event.is_set():
            freehand._terminate_group(proc)
            raise TurnCancelled()
        output = freehand._capture(proc, timeout_s)
    finally:
        session.attach_proc(None)
    if session.cancel_event.is_set():
        raise TurnCancelled()
    return output


def _kill_when_cancelled(proc: subprocess.Popen[bytes], cancel_event: threading.Event) -> None:
    while proc.poll() is None:
        if cancel_event.wait(0.05):
            if proc.poll() is None:
                freehand._terminate_group(proc)
            return


def _read_file(path: Path) -> str:
    if not path.exists():
        raise FileNotFoundError("file not found")
    if path.is_dir():
        raise IsADirectoryError("is a directory")
    chunks: list[bytes] = []
    total = 0
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags)
    try:
        while total < freehand.MAX_CAPTURE:
            block = os.read(fd, min(65536, freehand.MAX_CAPTURE - total))
            if not block:
                break
            chunks.append(block)
            total += len(block)
        truncated = bool(os.read(fd, 1))
    finally:
        os.close(fd)
    text = b"".join(chunks).decode("utf-8", "replace")
    if truncated:
        text = freehand._append_block(text, "[harness] output truncated at 524288 bytes")
    return text


def _is_reserved_session_path(path: Path, session_dir: Path) -> bool:
    session_root = session_dir.resolve()
    if not _within(path, session_root):
        return False
    rel = path.relative_to(session_root)
    if not rel.parts:
        return True
    if rel.parts[0] in _RESERVED_SESSION_FILES or path.name in _RESERVED_SESSION_FILES:
        return True
    return any(part.startswith(".") for part in rel.parts)


def _reject_symlink_ancestors(root: Path, rel: Path) -> None:
    cur = root
    for part in rel.parts:
        if part in ("", "."):
            continue
        cur = cur / part
        if cur.is_symlink():
            raise OSError("refusing to write symlink")


def _write_file(path: Path, content: str, cwd: Path, session_dir: Path) -> str:
    encoded = content.encode("utf-8")
    if len(encoded) > MAX_WRITE_BYTES:
        raise OSError(f"content exceeds {MAX_WRITE_BYTES} byte write limit")
    cwd_real = cwd.resolve()
    session_real = session_dir.resolve()
    candidate = path if path.is_absolute() else (cwd / path)
    target_real = candidate.resolve()
    in_session = _within(target_real, session_real)
    in_workspace = _within(target_real, cwd_real)
    if not (in_session or in_workspace):
        raise OSError("refusing to write outside workspace")
    if in_session and _is_reserved_session_path(target_real, session_real):
        raise OSError("cannot overwrite reserved session file")
    root = session_real if in_session else cwd_real
    rel = target_real.relative_to(root)
    if not rel.parts:
        raise IsADirectoryError("is a directory")
    for base in (session_dir, session_real, cwd, cwd_real):
        if _within(candidate, base):
            _reject_symlink_ancestors(base, candidate.relative_to(base))
            break
    _reject_symlink_ancestors(root, rel)
    if candidate.is_symlink() or target_real.is_symlink():
        raise OSError("refusing to write symlink")
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    dir_fd = os.open(root, flags)
    try:
        for part in rel.parts[:-1]:
            try:
                os.mkdir(part, 0o755, dir_fd=dir_fd)
            except FileExistsError:
                pass
            next_fd = os.open(part, flags, dir_fd=dir_fd)
            os.close(dir_fd)
            dir_fd = next_fd
        leaf = rel.parts[-1]
        try:
            existing = os.lstat(leaf, dir_fd=dir_fd)
        except FileNotFoundError:
            existing = None
        if existing is not None:
            if stat.S_ISLNK(existing.st_mode):
                raise OSError("refusing to write symlink")
            if stat.S_ISDIR(existing.st_mode):
                raise IsADirectoryError("is a directory")
            if not stat.S_ISREG(existing.st_mode) or existing.st_nlink != 1:
                raise OSError("refusing to overwrite hardlinked or non-regular file")
        open_flags = os.O_WRONLY | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
        mode = 0o600 if in_session else 0o644
        fd = os.open(leaf, open_flags, mode, dir_fd=dir_fd)
        try:
            st = os.fstat(fd)
            if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1:
                raise OSError("refusing to overwrite hardlinked or non-regular file")
            os.ftruncate(fd, 0)
            view = memoryview(encoded)
            while view:
                written = os.write(fd, view)
                if written <= 0:
                    raise OSError("short write")
                view = view[written:]
            if in_session:
                os.fchmod(fd, 0o600)
        finally:
            os.close(fd)
    finally:
        os.close(dir_fd)
    return f"wrote {leaf}"


def _list_dir(path: Path) -> str:
    if not path.exists():
        raise FileNotFoundError("file not found")
    if not path.is_dir():
        raise NotADirectoryError("not a directory")
    names = sorted(entry.name for entry in path.iterdir())
    text = "\n".join(names)
    encoded = text.encode("utf-8")
    if len(encoded) <= freehand.MAX_CAPTURE:
        return text
    clipped = encoded[: freehand.MAX_CAPTURE].decode("utf-8", "ignore")
    return freehand._append_block(clipped, "[harness] output truncated at 524288 bytes")


def _file_specs() -> list[tuple[str, str, dict[str, Any]]]:
    return [
        ("read_file", "Read a UTF-8 text file.", _object_schema({"path": _PATH_SCHEMA}, ["path"])),
        ("write_file", "Write a UTF-8 text file.", _object_schema(
            {"path": _PATH_SCHEMA, "content": _CONTENT_SCHEMA}, ["path", "content"],
        )),
        ("list_dir", "List one directory level.", _object_schema({"path": _PATH_SCHEMA}, ["path"])),
    ]


def _object_schema(properties: dict[str, Any], required: list[str]) -> dict[str, Any]:
    return {
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": False,
    }


def _kind_for(name: str) -> str:
    if name in ("read_file", "list_dir"):
        return "read"
    if name == "write_file":
        return "edit"
    if name == "bash":
        return "execute"
    return "other"


def _title(name: str, detail: str) -> str:
    text = " ".join(f"{name} {detail}".split()) if detail else name
    return text[:180] or "tool"


def _display(cwd: Path, raw: str, resolved: Path) -> str:
    text = raw.strip()
    if text and not Path(text).is_absolute():
        return text
    try:
        return str(resolved.relative_to(cwd.resolve()))
    except ValueError:
        return resolved.name


def _within(path: Path, root: Path) -> bool:
    try:
        path.relative_to(root)
    except ValueError:
        return False
    return True


def _tool_call(server: Any, session_id: str, call_id: str, title: str, kind: str, location: str) -> None:
    server.notify("session/update", {
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": call_id,
            "title": title,
            "kind": kind,
            "status": "in_progress",
            "locations": [{"path": location}],
        },
    })


def _tool_update(server: Any, session_id: str, call_id: str, status: str) -> None:
    server.notify("session/update", {
        "sessionId": session_id,
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": call_id,
            "status": status,
        },
    })
