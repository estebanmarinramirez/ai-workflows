#!/usr/bin/env python3
"""ACP v1 stdio server for the Freehand harness."""

from __future__ import annotations

import argparse
import json
import logging
import os
from dataclasses import dataclass, field
from pathlib import Path
import queue
import secrets
import subprocess
import sys
import threading
from typing import Any

import freehand
import freehand_acp_turn as turn
import freehand_backends as backends

LOG = logging.getLogger("freehand.acp")
CONTEXT_WINDOW = 200_000
MODES = ("no-shell", "workspace-write")
MODELS = ("grok-4.7", "claude-opus-5-5", "gpt-6-astra", "gemini-4-carbon", "mlx-qwen3.6-27b")
THOUGHTS = ("low", "medium", "high", "xhigh")
AGENT_INFO = {
    "name": "freehand",
    "title": "Freehand (Bitter Lesson)",
    "version": backends.VERSION,
}


@dataclass
class Launch:
    cwd: str | None = None
    mode: str | None = None
    model: str = "grok-4.7"
    reasoning_effort: str | None = None


@dataclass
class Session:
    session_id: str
    cwd: Path
    session_dir: Path
    mode: str
    model: str
    thought_level: str
    backend: str
    messages: list
    meta: dict
    totals: dict
    turn: int
    last_meter: str = ""
    active: bool = False
    closed: bool = False
    cancel_event: threading.Event = field(default_factory=threading.Event)
    state_lock: threading.Lock = field(default_factory=threading.Lock)
    proc: subprocess.Popen[bytes] | None = None
    proc_lock: threading.Lock = field(default_factory=threading.Lock)

    def attach_proc(self, proc: subprocess.Popen[bytes] | None) -> None:
        with self.proc_lock:
            self.proc = proc

    def current_proc(self) -> subprocess.Popen[bytes] | None:
        with self.proc_lock:
            return self.proc

    def sync(self, messages: list, totals: dict, turn_count: int, context_tokens: int) -> None:
        with self.state_lock:
            self.messages = messages
            self.totals = totals
            self.turn = turn_count
            self.meta["context_tokens"] = int(context_tokens)
            self.meta["total_cost_usd"] = round(float(totals["cost_usd"]), 6)
            self._stamp_meta()
            freehand._persist(self.session_dir, self.meta, messages, totals, turn_count)

    def _stamp_meta(self) -> None:
        self.meta["mode"] = self.mode
        self.meta["model"] = self.model
        self.meta["backend"] = self.backend
        self.meta["thought_level"] = self.thought_level
        self.meta["cwd"] = str(self.cwd)
        self.meta["profile"] = "pillar-writer" if self.mode == "workspace-write" else "no-shell"


class Server:
    def __init__(self, launch: Launch) -> None:
        self.launch = launch
        self.initialized = False
        self.sessions: dict[str, Session] = {}
        self._sessions_lock = threading.Lock()
        self._write_lock = threading.Lock()
        self._pending_lock = threading.Lock()
        self._pending: dict[Any, queue.Queue[dict]] = {}
        self._id_lock = threading.Lock()
        self._next_id = 1
        self._workers: list[threading.Thread] = []

    def serve(self) -> int:
        saved = sys.stdout
        sys.stdout = sys.stderr
        try:
            while True:
                line = sys.stdin.buffer.readline()
                if not line:
                    break
                self._handle_line(line)
        finally:
            self._shutdown()
            sys.stdout = saved
        return 0

    def notify(self, method: str, params: dict) -> None:
        self._send({"jsonrpc": "2.0", "method": method, "params": params})

    def request(self, method: str, params: dict, cancel_event: threading.Event) -> dict:
        req_id = self._allocate_id()
        box: queue.Queue[dict] = queue.Queue()
        with self._pending_lock:
            self._pending[req_id] = box
        try:
            self._send({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
            while True:
                if cancel_event.is_set():
                    return {"outcome": {"outcome": "cancelled"}}
                try:
                    message = box.get(timeout=0.05)
                except queue.Empty:
                    continue
                if "error" in message:
                    return {"outcome": {"outcome": "cancelled"}}
                result = message.get("result")
                if not isinstance(result, dict):
                    return {"outcome": {"outcome": "cancelled"}}
                return result
        finally:
            with self._pending_lock:
                self._pending.pop(req_id, None)

    def reply(self, req_id: Any, result: dict) -> None:
        self._send({"jsonrpc": "2.0", "id": req_id, "result": result})

    def reply_error(self, req_id: Any, code: int, message: str, data: dict | None = None) -> None:
        error: dict[str, Any] = {"code": code, "message": message}
        if data:
            error["data"] = data
        self._send({"jsonrpc": "2.0", "id": req_id, "error": error})

    def _shutdown(self) -> None:
        with self._sessions_lock:
            live = list(self.sessions.values())
        for session in live:
            self._cancel_runtime(session)
        for worker in list(self._workers):
            worker.join(timeout=1.5)

    def _handle_line(self, line: bytes) -> None:
        text = line.decode("utf-8", "replace").strip()
        if not text:
            return
        try:
            msg = json.loads(text)
        except json.JSONDecodeError:
            self.reply_error(None, -32700, "Parse error")
            return
        if not isinstance(msg, dict):
            self.reply_error(None, -32600, "Invalid Request")
            return
        try:
            self._handle_message(msg)
        except BrokenPipeError:
            raise
        except Exception:
            LOG.error("request failed (%s)", "handler")
            if msg.get("id") is not None and "method" in msg:
                self.reply_error(msg.get("id"), -32603, "Internal error")

    def _handle_message(self, msg: dict) -> None:
        if "method" not in msg:
            self._deliver_response(msg)
            return
        method = msg.get("method")
        if not isinstance(method, str) or not method:
            if msg.get("id") is not None:
                self.reply_error(msg.get("id"), -32600, "Invalid Request")
            return
        params = msg.get("params", {})
        if params is None:
            params = {}
        if not isinstance(params, dict):
            if msg.get("id") is not None:
                self.reply_error(msg.get("id"), -32602, "Invalid params")
            return
        if msg.get("id") is None:
            if method == "session/cancel" and self.initialized:
                self._cancel(params)
            return
        self._dispatch(msg["id"], method, params)

    def _dispatch(self, req_id: Any, method: str, params: dict) -> None:
        if method.startswith("session/") and not self.initialized:
            self.reply_error(req_id, -32600, "Invalid Request"); return
        if method == "initialize": self._initialize(req_id, params)
        elif method == "session/new": self._session_open(req_id, params, resume=False)
        elif method in ("session/resume", "session/load"): self._session_open(req_id, params, resume=True)
        elif method == "session/fork": self._session_fork(req_id, params)
        elif method == "session/set_config_option": self._set_config(req_id, params)
        elif method == "session/prompt": self._prompt(req_id, params)
        elif method == "session/cancel": self._cancel(params); self.reply(req_id, {})
        elif method == "session/close": self._close(req_id, params)
        else: self.reply_error(req_id, -32601, "Method not found")

    def _initialize(self, req_id: Any, _params: dict) -> None:
        self.initialized = True
        self.reply(req_id, {"protocolVersion": 1, "agentInfo": dict(AGENT_INFO),
                            "agentCapabilities": {"loadSession": True, "sessionCapabilities": {"resume": {}, "fork": {}, "close": {}}}})

    def _session_fork(self, req_id: Any, params: dict) -> None:
        source_id = _text_id(params.get("sessionId"))
        try:
            live = self._live(source_id)
            if live is not None:
                with live.state_lock:
                    if live.active:
                        raise ValueError("session busy")
                    src_meta, src_msgs = json.loads(json.dumps(live.meta)), json.loads(json.dumps(live.messages))
            else:
                sdir = _session_dir(source_id)
                mp, tp = (sdir / "meta.json", sdir / "transcript.json") if sdir else (None, None)
                if not mp or not tp or not mp.is_file() or not tp.is_file() or mp.is_symlink() or tp.is_symlink():
                    self._unknown(req_id, source_id); return
                src_meta, src_msgs = json.loads(mp.read_text(encoding="utf-8")), json.loads(tp.read_text(encoding="utf-8"))
                if not isinstance(src_meta, dict) or not isinstance(src_msgs, list):
                    self._unknown(req_id, source_id); return
            cwd, mode = self._resolve_cwd(params, src_meta), self._initial_mode(params, src_meta)
            model, thought = self._initial_model(src_meta), self._initial_thought(src_meta)
            backend = str(src_meta.get("backend") or backends.detect_backend(model, None))
            root = freehand.sessions_root()
            new_id, now = _mint_id(root), freehand._now()
            new_dir = (root / new_id).resolve()
            meta = {**src_meta, "session_id": new_id, "forked_from": source_id, "cwd": str(cwd), "mode": mode,
                    "model": model, "backend": backend, "thought_level": thought, "created_at": now, "updated_at": now,
                    "profile": "pillar-writer" if mode == "workspace-write" else "no-shell"}
            freehand._ensure_private_dir(new_dir); freehand._write_json(new_dir / "meta.json", meta)
            freehand._write_transcript(new_dir / "transcript.json", src_msgs)
            forked = _make_session(new_id, cwd, new_dir, mode, model, thought, backend, src_msgs, meta, int(meta.get("turns") or 0))
            with self._sessions_lock: self.sessions[new_id] = forked
        except ValueError as exc: self.reply_error(req_id, -32602, str(exc)); return
        except OSError: LOG.error("session fork failed"); self.reply_error(req_id, -32603, "Internal error"); return
        self.reply(req_id, {"sessionId": forked.session_id, "configOptions": _config_options(forked, self.launch.mode)})

    def _session_open(self, req_id: Any, params: dict, *, resume: bool) -> None:
        try:
            if resume:
                session = self._restore(params)
                if session is None:
                    self._unknown(req_id, _text_id(params.get("sessionId")))
                    return
            else:
                session = self._create(params)
        except ValueError as exc:
            self.reply_error(req_id, -32602, str(exc))
            return
        except OSError:
            LOG.error("session open failed")
            self.reply_error(req_id, -32603, "Internal error")
            return
        if resume:
            cost = _restored_cost(session.meta)
            if cost > 0:
                used = int(session.meta.get("context_tokens") or 0)
                self.notify("session/update", turn.usage_params(
                    session.session_id, used, cost, CONTEXT_WINDOW,
                ))
            self.reply(req_id, {"configOptions": _config_options(session, self.launch.mode)})
            return
        self.reply(req_id, {"sessionId": session.session_id, "configOptions": _config_options(session, self.launch.mode)})

    def _set_config(self, req_id: Any, params: dict) -> None:
        session_id = _text_id(params.get("sessionId"))
        session = self._live(session_id)
        if session is None:
            self._unknown(req_id, session_id)
            return
        config_id = params.get("configId")
        if not isinstance(config_id, str):
            self.reply_error(req_id, -32602, "Unknown config option")
            return
        allowed = _allowed(session, config_id, self.launch.mode)
        if allowed is None:
            self.reply_error(req_id, -32602, f"Unknown config option: {config_id}")
            return
        value = coerce_config_value(params.get("value"))
        if config_id == "mode" and self.launch.mode == "no-shell" and value in MODES and value != "no-shell":
            self.reply_error(req_id, -32602, "Invalid params: freehand-acp launched in no-shell mode cannot escalate to workspace-write")
            return
        if value not in allowed:
            self.reply_error(req_id, -32602, f"Invalid value for {config_id}")
            return
        with session.state_lock:
            if config_id == "mode":
                session.mode = value
            elif config_id == "model":
                session.model = value
                session.backend = backends.detect_backend(value, None)
            else:
                session.thought_level = value
            session._stamp_meta()
            freehand._write_json(session.session_dir / "meta.json", session.meta)
        self.reply(req_id, {"configOptions": _config_options(session, self.launch.mode)})

    def _prompt(self, req_id: Any, params: dict) -> None:
        session_id = _text_id(params.get("sessionId"))
        session = self._live(session_id)
        if session is None or session.closed:
            self._unknown(req_id, session_id)
            return
        text = extract_prompt(params.get("prompt"))
        if text is None or not text.strip():
            self.reply_error(req_id, -32602, "prompt is required")
            return
        with session.state_lock:
            if session.active:
                self.reply_error(req_id, -32602, "session busy")
                return
            session.cancel_event.clear()
            session.active = True
            mode = session.mode
            model = session.model
            backend = session.backend
            thought = session.thought_level
        worker = threading.Thread(
            target=self._prompt_worker,
            args=(req_id, session, text, mode, model, backend, thought, _ask_execute(params)),
            name=f"freehand-prompt-{session.session_id}",
            daemon=True,
        )
        self._workers.append(worker)
        worker.start()

    def _prompt_worker(
        self,
        req_id: Any,
        session: Session,
        text: str,
        mode: str,
        model: str,
        backend: str,
        thought: str,
        ask_execute: bool,
    ) -> None:
        try:
            result = turn.execute(
                self, session, text=text, mode=mode, model=model, backend=backend,
                thought=thought, ask_execute=ask_execute, context_window=CONTEXT_WINDOW,
            )
            self.reply(req_id, result)
        except turn.TurnCancelled:
            self.reply(req_id, {"stopReason": "cancelled"})
        except turn.PromptFailure as exc:
            self.reply_error(req_id, exc.code, str(exc), exc.data)
        except BrokenPipeError:
            return
        except Exception:
            LOG.error("prompt failed (%s)", "PromptError")
            self.reply_error(req_id, -32603, "Internal error")
        finally:
            with session.state_lock:
                session.active = False

    def _close(self, req_id: Any, params: dict) -> None:
        session_id = _text_id(params.get("sessionId"))
        with self._sessions_lock:
            session = self.sessions.pop(session_id, None)
        if session is None:
            self._unknown(req_id, session_id)
            return
        session.closed = True
        self._cancel_runtime(session)
        self.reply(req_id, {})

    def _cancel(self, params: dict) -> None:
        session = self._live(_text_id(params.get("sessionId")))
        if session is not None:
            self._cancel_runtime(session)

    def _cancel_runtime(self, session: Session) -> None:
        session.cancel_event.set()
        proc = session.current_proc()
        if proc is not None and proc.poll() is None:
            freehand._terminate_group(proc)
        self._wake_pending()

    def _create(self, params: dict) -> Session:
        cwd = self._resolve_cwd(params, None)
        mode = self._initial_mode(params, None)
        model = self._initial_model(None)
        thought = self._initial_thought(None)
        backend = backends.detect_backend(model, None)
        root = freehand.sessions_root()
        session_id = _mint_id(root)
        session_dir = (root / session_id).resolve()
        now = freehand._now()
        meta = {
            "session_id": session_id,
            "cwd": str(cwd),
            "model": model,
            "backend": backend,
            "profile": "pillar-writer" if mode == "workspace-write" else "no-shell",
            "mode": mode,
            "thought_level": thought,
            "created_at": now,
            "updated_at": now,
            "turns": 0,
            "input_tokens": 0,
            "cached_input_tokens": 0,
            "output_tokens": 0,
            "cost_usd": 0.0,
            "total_cost_usd": 0.0,
            "context_tokens": 0,
            "title": "",
        }
        freehand._ensure_private_dir(session_dir)
        freehand._write_json(session_dir / "meta.json", meta)
        freehand._write_transcript(session_dir / "transcript.json", [])
        session = _make_session(session_id, cwd, session_dir, mode, model, thought, backend, [], meta, 0)
        with self._sessions_lock:
            self.sessions[session_id] = session
        return session

    def _restore(self, params: dict) -> Session | None:
        session_id = _text_id(params.get("sessionId"))
        session_dir = _session_dir(session_id)
        if session_dir is None:
            return None
        meta_path = session_dir / "meta.json"
        transcript = session_dir / "transcript.json"
        if (
            not meta_path.is_file() or not transcript.is_file()
            or meta_path.is_symlink() or transcript.is_symlink()
        ):
            return None
        try:
            meta = json.loads(meta_path.read_text(encoding="utf-8"))
            messages = json.loads(transcript.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return None
        if not isinstance(meta, dict) or not isinstance(messages, list):
            return None
        with self._sessions_lock:
            existing = self.sessions.get(session_id)
        if existing is not None and existing.active:
            raise ValueError("session busy")
        cwd = self._resolve_cwd(params, meta)
        mode = self._initial_mode(params, meta)
        model = self._initial_model(meta)
        thought = self._initial_thought(meta)
        backend = str(meta.get("backend") or backends.detect_backend(model, None))
        if model != meta.get("model"):
            backend = backends.detect_backend(model, None)
        turn_count = int(meta.get("turns") or 0)
        session = _make_session(
            session_id, cwd, session_dir, mode, model, thought, backend, messages, meta, turn_count,
        )
        session._stamp_meta()
        session.last_meter = str(meta.get("last_meter") or "")
        with self._sessions_lock:
            self.sessions[session_id] = session
        return session

    def _live(self, session_id: str) -> Session | None:
        if not session_id:
            return None
        with self._sessions_lock:
            return self.sessions.get(session_id)

    def _resolve_cwd(self, params: dict, meta: dict | None) -> Path:
        raw = params.get("cwd")
        if isinstance(raw, str) and raw.strip():
            chosen = raw
        elif meta is not None and isinstance(meta.get("cwd"), str) and meta["cwd"].strip():
            chosen = str(meta["cwd"])
        elif self.launch.cwd:
            chosen = self.launch.cwd
        else:
            chosen = os.getcwd()
        path = Path(chosen).expanduser().resolve()
        if not path.is_dir():
            raise ValueError(f"cwd is not a directory: {path}")
        return path

    def _initial_mode(self, params: dict, meta: dict | None) -> str:
        if self.launch.mode == "no-shell":
            return "no-shell"
        blob = params.get("_meta")
        if isinstance(blob, dict) and blob.get("mode") in MODES:
            return str(blob["mode"])
        if meta is not None and meta.get("mode") in MODES:
            return str(meta["mode"])
        if self.launch.mode in MODES:
            return str(self.launch.mode)
        env_mode = os.environ.get("INITIAL_AGENT_MODE")
        if env_mode in MODES:
            return env_mode
        return "workspace-write"

    def _initial_model(self, meta: dict | None) -> str:
        if meta is not None and meta.get("model") in MODELS:
            return str(meta["model"])
        if self.launch.model in MODELS:
            return self.launch.model
        return "grok-4.7"

    def _initial_thought(self, meta: dict | None) -> str:
        if meta is not None and meta.get("thought_level") in THOUGHTS:
            return str(meta["thought_level"])
        if self.launch.reasoning_effort in THOUGHTS:
            return str(self.launch.reasoning_effort)
        return "xhigh"

    def _unknown(self, req_id: Any, session_id: str) -> None:
        message = f"Unknown session: {session_id}" if session_id else "Unknown session"
        self.reply_error(req_id, -32602, message)

    def _deliver_response(self, msg: dict) -> None:
        req_id = msg.get("id")
        with self._pending_lock:
            box = self._pending.get(req_id)
        if box is not None:
            box.put(msg)

    def _wake_pending(self) -> None:
        with self._pending_lock:
            boxes = list(self._pending.values())
        for box in boxes:
            box.put({"result": {"outcome": {"outcome": "cancelled"}}})

    def _allocate_id(self) -> int:
        with self._id_lock:
            value = self._next_id
            self._next_id += 1
            return value

    def _send(self, payload: dict) -> None:
        data = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8") + b"\n"
        with self._write_lock:
            view = memoryview(data)
            while view:
                written = os.write(1, view)
                if written <= 0:
                    raise BrokenPipeError
                view = view[written:]


def coerce_config_value(raw: object) -> str | None:
    if isinstance(raw, str):
        text = raw.strip()
        return text or None
    if isinstance(raw, bool) or raw is None:
        return None
    if isinstance(raw, (int, float)):
        return str(raw)
    if not isinstance(raw, dict):
        return None
    for key in ("value", "content", "string", "select", "text"):
        if key in raw:
            nested = coerce_config_value(raw.get(key))
            if nested:
                return nested
    if len(raw) == 1:
        return coerce_config_value(next(iter(raw.values())))
    return None


def extract_prompt(raw: object) -> str | None:
    if isinstance(raw, str):
        return raw
    if isinstance(raw, dict):
        raw = [raw]
    if not isinstance(raw, list):
        return None
    chunks: list[str] = []
    for block in raw:
        if isinstance(block, str):
            chunks.append(block)
            continue
        if not isinstance(block, dict) or block.get("type") not in (None, "text"):
            continue
        text = block.get("text")
        if isinstance(text, str):
            chunks.append(text)
    return "".join(chunks)


def main(argv: list[str] | None = None) -> int:
    raw = list(sys.argv[1:] if argv is None else argv)
    if raw[:1] in (["--version"], ["-V"]):
        print(f"freehand {backends.VERSION}")
        return 0
    if raw[:1] == ["auth"]:
        import freehand_auth
        return freehand_auth.main(raw[1:])
    parser = argparse.ArgumentParser(prog="freehand-acp")
    parser.add_argument("--version", action="store_true")
    parser.add_argument("--cwd")
    parser.add_argument("--mode", choices=MODES)
    parser.add_argument("--model", default="grok-4.7")
    parser.add_argument("--reasoning-effort", dest="reasoning_effort")
    args = parser.parse_args(raw)
    if args.version:
        print(f"freehand {backends.VERSION}")
        return 0
    launch = Launch(
        cwd=args.cwd, mode=args.mode, model=args.model, reasoning_effort=args.reasoning_effort,
    )
    try:
        return Server(launch).serve()
    except BrokenPipeError:
        return 0
    except KeyboardInterrupt:
        print("", file=sys.stderr)
        return 130


def _config_options(session: Session, launch_mode: str | None = None) -> list[dict[str, Any]]:
    modes = ["no-shell"] if launch_mode == "no-shell" else list(MODES)
    return [
        _select("mode", session.mode, modes),
        _select("model", session.model, _with_current(MODELS, session.model)),
        _select("thought_level", session.thought_level, _with_current(THOUGHTS, session.thought_level)),
    ]


def _allowed(session: Session, config_id: str, launch_mode: str | None = None) -> list[str] | None:
    if config_id == "mode":
        return ["no-shell"] if launch_mode == "no-shell" else list(MODES)
    if config_id == "model":
        return _with_current(MODELS, session.model)
    if config_id == "thought_level":
        return _with_current(THOUGHTS, session.thought_level)
    return None


def _with_current(values: tuple[str, ...], current: str) -> list[str]:
    items = list(values)
    if current not in items:
        items.append(current)
    return items


def _select(option_id: str, current: str, values: list[str]) -> dict[str, Any]:
    return {
        "id": option_id,
        "name": option_id,
        "category": option_id,
        "type": "select",
        "currentValue": current,
        "options": [{"value": item, "name": item} for item in values],
    }


def _make_session(
    session_id: str,
    cwd: Path,
    session_dir: Path,
    mode: str,
    model: str,
    thought: str,
    backend: str,
    messages: list,
    meta: dict,
    turn_count: int,
) -> Session:
    totals = {
        "input_tokens": int(meta.get("input_tokens") or 0),
        "cached_input_tokens": int(meta.get("cached_input_tokens") or 0),
        "output_tokens": int(meta.get("output_tokens") or 0),
        "cost_usd": _restored_cost(meta),
    }
    return Session(
        session_id=session_id,
        cwd=cwd,
        session_dir=session_dir,
        mode=mode,
        model=model,
        thought_level=thought,
        backend=backend,
        messages=messages,
        meta=meta,
        totals=totals,
        turn=turn_count,
    )


def _restored_cost(meta: dict) -> float:
    raw = meta.get("total_cost_usd") if "total_cost_usd" in meta else meta.get("cost_usd")
    try:
        return float(raw or 0.0)
    except (TypeError, ValueError):
        return 0.0


def _session_dir(session_id: str) -> Path | None:
    if not session_id or freehand._SESSION_ID_RE.fullmatch(session_id) is None:
        return None
    root = freehand.sessions_root().resolve()
    path = (root / session_id).resolve()
    try:
        path.relative_to(root)
    except ValueError:
        return None
    return path


def _mint_id(root: Path) -> str:
    for _ in range(5):
        session_id = "fh-" + secrets.token_hex(8)
        if freehand._SESSION_ID_RE.fullmatch(session_id) and not (root / session_id).exists():
            return session_id
    raise OSError("could not allocate session id")


def _text_id(raw: object) -> str:
    return raw if isinstance(raw, str) else ""


def _ask_execute(params: dict) -> bool:
    if os.environ.get("FREEHAND_ACP_ASK_EXECUTE") == "1":
        return True
    blob = params.get("_meta")
    if not isinstance(blob, dict):
        return False
    value = blob.get("askExecute")
    if value is True or value == 1:
        return True
    return isinstance(value, str) and value.strip().lower() in {"1", "true", "yes"}
