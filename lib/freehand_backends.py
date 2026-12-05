#!/usr/bin/env python3
"""Wire backends, pricing, and native transcript rules for the Freehand harness."""

from __future__ import annotations

import ipaddress
import json
import os
import re
from dataclasses import dataclass
import urllib.error
import urllib.parse
import urllib.request

import freehand_auth

VERSION = "1.12.0"

SYSTEM_PROMPT = """\
You are a coding agent. You run inside a minimal framework: one loop that sends this conversation to you, executes the tools you call, and appends their results. Nothing else is decided for you. How you approach the task, how you use your context, and so on are all yours to manage. We do not restrict how you complete the task; your goal is to complete it as efficiently and accurately as possible, giving it your best effort.

Tool: bash.

Your editable context is stored in {transcript_path}. The framework writes it after every turn. You can edit it to remove, shorten or reorganize anything; if the file changes, your version is what gets sent next. Good context management should reduce overhead and remove irrelevant information from the context so you can stay more focused and do better work. To view an image, add it as {image_part} to {transcript_path}; you will see it on the next turn.

After each turn the framework appends one line with the turn number, the current context size, tokens and cost so far, and elapsed time. When the task is done, reply without calling a tool: that reply ends the task, so say what was produced and where.
"""

LOWER_TIER_HINTS = ("sol", "sonnet", "haiku", "flash", "mini", "nano")

# USD per 1M tokens: (input, cached input, output). Local runtimes are free.
PRICES: dict[str, tuple[float, float, float]] = {
    "gpt-6-astra": (5.00, 0.50, 30.00),
    "claude-opus-5-5": (15.00, 1.50, 75.00),
    "claude-sonnet-5-5": (3.00, 0.30, 15.00),
    "gemini-4-carbon": (2.50, 0.25, 15.00),
    "grok-4.7": (3.00, 0.75, 15.00),
    "grok-4.6": (2.00, 0.50, 10.00),
}

_GEMINI_TOOL_NAMES = {"bash", "read_file", "write_file", "list_dir"}

_BASH_PARAMETERS = {
    "type": "object",
    "properties": {
        "command": {"type": "string", "description": "Shell command to run."},
        "timeout_s": {
            "type": "integer",
            "minimum": 1,
            "maximum": 86400,
            "description": "Kill the command after this many seconds.",
        },
    },
    "required": ["command"],
    "additionalProperties": False,
}


@dataclass
class ToolCall:
    call_id: str
    name: str
    arguments: dict | None
    error: str = ""


@dataclass
class Completion:
    assistant: dict
    tool_calls: list[ToolCall]
    input_tokens: int
    cached_tokens: int
    output_tokens: int


def image_part_phrase(backend: str, wire: str = "chat") -> str:
    if backend == "anthropic":
        return "an image block"
    if backend == "gemini":
        return "an inlineData part"
    if wire == "responses":
        return "an input_image part"
    return "an image_url part"


def render_system_prompt(transcript_path: str, backend: str, wire: str = "chat") -> str:
    return SYSTEM_PROMPT.format(
        transcript_path=transcript_path,
        image_part=image_part_phrase(backend, wire),
    )


def detect_backend(model: str, explicit: str | None) -> str:
    if explicit:
        return explicit
    name = model.strip().lower()
    if name.startswith("grok-"):
        return "xai"
    if name.startswith("claude-"):
        return "anthropic"
    if name.startswith("gemini-"):
        return "gemini"
    if name.startswith(("gpt-", "o", "mlx-", "local-")):
        return "openai"
    return "openai"


def is_lower_tier(model: str) -> bool:
    folded = model.lower()
    return any(hint in folded for hint in LOWER_TIER_HINTS)


def rates_for(model: str) -> tuple[float, float, float]:
    name = model.strip()
    if name.startswith(("mlx-", "local-")):
        return (0.0, 0.0, 0.0)
    if name in PRICES:
        return PRICES[name]
    for key, value in PRICES.items():
        if name.startswith(key + "-") or name.startswith(key + "."):
            return value
    return (0.0, 0.0, 0.0)


def price_usd(model: str, input_tokens: int, cached_tokens: int, output_tokens: int) -> float:
    input_rate, cached_rate, output_rate = rates_for(model)
    cached = max(0, min(int(cached_tokens), int(input_tokens)))
    uncached = int(input_tokens) - cached
    return (uncached * input_rate + cached * cached_rate + int(output_tokens) * output_rate) / 1_000_000


def user_message(backend: str, text: str) -> dict:
    if backend == "gemini":
        return {"role": "user", "parts": [{"text": text}]}
    return {"role": "user", "content": text}


def initial_messages(backend: str, system_prompt: str, user_text: str) -> list[dict]:
    if backend in ("anthropic", "gemini"):
        return [user_message(backend, user_text)]
    return [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_text},
    ]


def openai_tools() -> list[dict]:
    return [{
        "type": "function",
        "function": {
            "name": "bash",
            "description": "Run a bash command.",
            "parameters": _BASH_PARAMETERS,
        },
    }]


def anthropic_tools() -> list[dict]:
    return [{
        "name": "bash",
        "description": "Run a bash command.",
        "input_schema": _BASH_PARAMETERS,
    }]


def gemini_tools() -> list[dict]:
    return [{
        "functionDeclarations": [{
            "name": "bash",
            "description": "Run a bash command.",
            "parameters": _BASH_PARAMETERS,
        }],
    }]


def validate_messages(backend: str, data: object) -> str | None:
    if not isinstance(data, list) or not data:
        return "transcript must be a non-empty list"
    for index, message in enumerate(data):
        if not isinstance(message, dict):
            return f"message {index} is not an object"
        reason = _validate_message(backend, message, index)
        if reason:
            return reason
    return None


def _validate_message(backend: str, message: dict, index: int) -> str | None:
    role = message.get("role")
    if not isinstance(role, str) or not role:
        return f"message {index} is missing a role"
    if backend in ("openai", "xai"):
        return _validate_openai(message, index, role)
    if backend == "anthropic":
        return _validate_anthropic(message, index, role)
    if backend == "gemini":
        return _validate_gemini(message, index, role)
    return f"unknown backend {backend}"


def _content_ok(content: object, index: int) -> str | None:
    if content is None or isinstance(content, str):
        return None
    if isinstance(content, list) and all(isinstance(item, dict) for item in content):
        return None
    return f"message {index} has invalid content"


def _validate_openai(message: dict, index: int, role: str) -> str | None:
    if role not in ("system", "user", "assistant", "tool", "developer"):
        return f"message {index} has invalid role {role}"
    reason = _content_ok(message.get("content"), index)
    if reason:
        return reason
    if role == "tool" and not isinstance(message.get("tool_call_id"), str):
        return f"message {index} tool result is missing tool_call_id"
    tool_calls = message.get("tool_calls")
    if tool_calls is None:
        return None
    if not isinstance(tool_calls, list):
        return f"message {index} tool_calls is not a list"
    for call in tool_calls:
        if not isinstance(call, dict) or not isinstance(call.get("id"), str):
            return f"message {index} has a malformed tool call"
        function = call.get("function")
        if not isinstance(function, dict) or not isinstance(function.get("name"), str):
            return f"message {index} has a malformed tool call"
    return None


def _validate_anthropic(message: dict, index: int, role: str) -> str | None:
    if role not in ("user", "assistant"):
        return f"message {index} has invalid role {role}"
    content = message.get("content")
    if isinstance(content, str):
        return None
    if not isinstance(content, list):
        return f"message {index} has invalid content"
    for block in content:
        if not isinstance(block, dict) or not isinstance(block.get("type"), str):
            return f"message {index} has a malformed content block"
        if block.get("type") == "tool_use" and not isinstance(block.get("id"), str):
            return f"message {index} tool_use is missing id"
        if block.get("type") == "tool_result" and not isinstance(block.get("tool_use_id"), str):
            return f"message {index} tool_result is missing tool_use_id"
    return None


def _validate_gemini(message: dict, index: int, role: str) -> str | None:
    if role not in ("user", "model"):
        return f"message {index} has invalid role {role}"
    parts = message.get("parts")
    if not isinstance(parts, list) or not parts or not all(isinstance(part, dict) for part in parts):
        return f"message {index} is missing parts"
    return None


def _output_parts(item: tuple) -> tuple[str, str, str]:
    call_id = str(item[0])
    text = str(item[1])
    name = str(item[2]) if len(item) > 2 and item[2] else "bash"
    return call_id, text, name


def tool_result_messages(backend: str, outputs: list[tuple]) -> list[dict]:
    rows = [_output_parts(item) for item in outputs]
    if backend in ("openai", "xai"):
        return [
            {"role": "tool", "tool_call_id": call_id, "content": text}
            for call_id, text, _name in rows
        ]
    if backend == "anthropic":
        return [{
            "role": "user",
            "content": [
                {"type": "tool_result", "tool_use_id": call_id, "content": text}
                for call_id, text, _name in rows
            ],
        }]
    return [{
        "role": "user",
        "parts": [
            {"functionResponse": {"name": name, "response": {"id": call_id, "output": text}}}
            for call_id, text, name in rows
        ],
    }]


def reattach_pending(backend: str, messages: list, assistant: dict, tool_messages: list[dict]) -> list:
    if backend in ("openai", "xai"):
        return _reattach_openai(messages, assistant, tool_messages)
    if backend == "anthropic":
        return _reattach_anthropic(messages, assistant, tool_messages)
    return _reattach_gemini(messages, assistant, tool_messages)


def _call_ids_openai(assistant: dict) -> set[str]:
    found = set()
    for call in assistant.get("tool_calls") or []:
        if isinstance(call, dict) and isinstance(call.get("id"), str):
            found.add(call["id"])
    return found


def _reattach_openai(messages: list, assistant: dict, tool_messages: list[dict]) -> list:
    ids = _call_ids_openai(assistant)
    cleaned = [
        message for message in messages
        if not (
            isinstance(message, dict)
            and message.get("role") == "tool"
            and message.get("tool_call_id") in ids
        )
    ]
    index = _find_openai_assistant(cleaned, ids)
    if index is None:
        cleaned.append(assistant)
        index = len(cleaned) - 1
    return cleaned[: index + 1] + tool_messages + cleaned[index + 1 :]


def _find_openai_assistant(messages: list, ids: set[str]) -> int | None:
    found = None
    for index, message in enumerate(messages):
        if not isinstance(message, dict) or message.get("role") != "assistant":
            continue
        have = {
            call.get("id")
            for call in (message.get("tool_calls") or [])
            if isinstance(call, dict)
        }
        if ids and ids.issubset(have):
            found = index
    return found


def _anthropic_ids(message: dict) -> set[str]:
    found = set()
    content = message.get("content")
    if not isinstance(content, list):
        return found
    for block in content:
        if isinstance(block, dict) and block.get("type") == "tool_use" and isinstance(block.get("id"), str):
            found.add(block["id"])
    return found


def _reattach_anthropic(messages: list, assistant: dict, tool_messages: list[dict]) -> list:
    ids = _anthropic_ids(assistant)
    cleaned: list = []
    for message in messages:
        stripped = _strip_anthropic_results(message, ids)
        if stripped is not None:
            cleaned.append(stripped)
    index = None
    for position, message in enumerate(cleaned):
        if isinstance(message, dict) and message.get("role") == "assistant" and ids.issubset(_anthropic_ids(message)):
            index = position
    if index is None:
        cleaned.append(assistant)
        index = len(cleaned) - 1
    return cleaned[: index + 1] + tool_messages + cleaned[index + 1 :]


def _strip_anthropic_results(message: object, ids: set[str]) -> dict | None:
    if not isinstance(message, dict) or message.get("role") != "user" or not isinstance(message.get("content"), list):
        return message if isinstance(message, dict) else None
    kept = []
    removed = False
    for block in message["content"]:
        if isinstance(block, dict) and block.get("type") == "tool_result" and block.get("tool_use_id") in ids:
            removed = True
            continue
        kept.append(block)
    if removed and not kept:
        return None
    if removed:
        updated = dict(message)
        updated["content"] = kept
        return updated
    return message


def _reattach_gemini(messages: list, assistant: dict, tool_messages: list[dict]) -> list:
    index = None
    for position, message in enumerate(messages):
        parts = message.get("parts") if isinstance(message, dict) else None
        if message.get("role") == "model" and isinstance(parts, list):
            if any(isinstance(part, dict) and "functionCall" in part for part in parts):
                index = position
    cleaned = list(messages)
    if index is None:
        cleaned.append(assistant)
        index = len(cleaned) - 1
    tail = []
    for message in cleaned[index + 1 :]:
        parts = message.get("parts") if isinstance(message, dict) else None
        if not isinstance(parts, list):
            tail.append(message)
            continue
        kept = [
            part for part in parts
            if not (
                isinstance(part, dict)
                and isinstance(part.get("functionResponse"), dict)
                and part["functionResponse"].get("name") in _GEMINI_TOOL_NAMES
            )
        ]
        if kept:
            updated = dict(message)
            updated["parts"] = kept
            tail.append(updated)
    return cleaned[: index + 1] + tool_messages + tail


def visible_text(backend: str, assistant: dict) -> str:
    if backend == "gemini":
        parts = assistant.get("parts") if isinstance(assistant.get("parts"), list) else []
        return "\n".join(
            part["text"] for part in parts
            if isinstance(part, dict) and isinstance(part.get("text"), str)
        ).strip()
    content = assistant.get("content")
    if isinstance(content, str):
        return content.strip()
    if isinstance(content, list):
        chunks = []
        for block in content:
            if isinstance(block, dict) and isinstance(block.get("text"), str) and block.get("type", "text") == "text":
                chunks.append(block["text"])
        return "\n".join(chunks).strip()
    return ""


_OFFICIAL_HOSTS = {
    "xai": ("api.x.ai",),
    "openai": ("api.openai.com",),
    "anthropic": ("api.anthropic.com",),
    "gemini": ("generativelanguage.googleapis.com",),
}
_KEEP_ENV_EXACT = frozenset({
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "TERM",
    "COLORTERM", "TZ", "VIRTUAL_ENV", "CONDA_PREFIX",
    "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
    "NO_PROXY", "no_proxy", "SSL_CERT_FILE", "SSL_CERT_DIR", "DEVELOPER_DIR", "SDKROOT",
})
_KEEP_ENV_PREFIXES = ("LC_", "AW_", "CARGO_", "RUST", "PYTHON", "SCCACHE_")
_SECRET_ENV_RE = re.compile(r"(?:_API_KEY|_SECRET|_TOKEN|_PASSWORD|_PASSWD|_CREDENTIAL|PRIVATE_KEY)", re.IGNORECASE)


def sanitized_bash_env(session_dir: object, transcript: object) -> dict[str, str]:
    env: dict[str, str] = {}
    for key, value in os.environ.items():
        if not _SECRET_ENV_RE.search(key) and (key in _KEEP_ENV_EXACT or key.startswith(_KEEP_ENV_PREFIXES)):
            env[key] = value
    env["FREEHAND_SESSION"] = str(session_dir)
    env["FREEHAND_TRANSCRIPT"] = str(transcript)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return env


def _is_loopback_host(host: str) -> bool:
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


def _validate_base_url(backend: str, base_url: str) -> tuple[str, str, bool]:
    parsed = urllib.parse.urlparse(base_url)
    scheme, host = parsed.scheme.lower(), (parsed.hostname or "").lower()
    if scheme not in ("https", "http") or not host or parsed.username or parsed.password:
        raise RuntimeError(f"unsafe {backend} base URL: {base_url}")
    loopback = _is_loopback_host(host)
    if scheme != "https" and not loopback:
        raise RuntimeError(f"refusing cleartext HTTP for non-loopback {backend} endpoint: {base_url}")
    return scheme, host, loopback


def resolve_endpoint(backend: str) -> tuple[str, str]:
    if backend == "xai":
        base = (os.environ.get("XAI_BASE_URL") or "").strip() or "https://api.x.ai/v1"
        return base.rstrip("/"), _api_key("XAI_API_KEY", base, "xai")
    if backend == "anthropic":
        base = (os.environ.get("ANTHROPIC_BASE_URL") or "").strip() or "https://api.anthropic.com"
        return base.rstrip("/"), _api_key("ANTHROPIC_API_KEY", base, "anthropic")
    if backend == "gemini":
        base = (os.environ.get("GEMINI_BASE_URL") or "").strip() or "https://generativelanguage.googleapis.com/v1beta"
        return base.rstrip("/"), _api_key("GEMINI_API_KEY", base, "gemini")
    base = (os.environ.get("OPENAI_BASE_URL") or "").strip() or "https://api.openai.com/v1"
    return base.rstrip("/"), _api_key("OPENAI_API_KEY", base, "openai")


_ENV_BACKEND = {
    "XAI_API_KEY": "xai",
    "OPENAI_API_KEY": "openai",
    "ANTHROPIC_API_KEY": "anthropic",
    "GEMINI_API_KEY": "gemini",
}


def _api_key(env_name: str, base_url: str, backend: str = "") -> str:
    resolved_backend = backend or _ENV_BACKEND.get(env_name, "")
    _scheme, host, loopback = _validate_base_url(resolved_backend or "openai", base_url)
    trusted_official = loopback or host in _OFFICIAL_HOSTS.get(resolved_backend, ())
    official_key = os.environ.get(env_name, "").strip()
    endpoint_key = os.environ.get(f"AGENT_ENDPOINT_{env_name}", "").strip()
    disk_key = (
        freehand_auth.resolve_api_key(resolved_backend).strip()
        if (not official_key and not endpoint_key and resolved_backend)
        else ""
    )
    if endpoint_key and (not official_key or not trusted_official):
        return endpoint_key
    if official_key:
        if not trusted_official:
            raise RuntimeError(f"refusing to send {env_name} to untrusted host {host}")
        return official_key
    if disk_key:
        if not trusted_official:
            raise RuntimeError(f"refusing to send stored {resolved_backend} credential to untrusted host {host}")
        return disk_key
    if loopback:
        return "local"
    raise RuntimeError(f"missing {env_name} for {base_url}")


def complete(
    *,
    backend: str,
    model: str,
    messages: list,
    system_prompt: str,
    reasoning_effort: str | None,
    wire: str = "chat",
    tools: list | None = None,
) -> Completion:
    base_url, api_key = resolve_endpoint(backend)
    if backend == "anthropic":
        return _complete_anthropic(base_url, api_key, model, messages, system_prompt, tools)
    if backend == "gemini":
        return _complete_gemini(base_url, api_key, model, messages, system_prompt, tools)
    return _complete_chat(base_url, api_key, model, messages, reasoning_effort, wire, tools)


class _NoRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[override]
        raise urllib.error.HTTPError(req.full_url, code, f"refusing HTTP redirect ({code})", headers, fp)


def _post_json(url: str, headers: dict[str, str], payload: dict) -> dict:
    data = json.dumps(payload).encode("utf-8")
    request = urllib.request.Request(url, data=data, headers=headers, method="POST")
    opener = urllib.request.build_opener(_NoRedirectHandler)
    try:
        with opener.open(request, timeout=600) as response:
            body = response.read()
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", "replace")[:2000]
        raise RuntimeError(f"HTTP {exc.code} from {url}: {detail}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"request to {url} failed: {exc.reason}") from exc
    parsed = json.loads(body.decode("utf-8"))
    if not isinstance(parsed, dict):
        raise RuntimeError(f"response from {url} was not an object")
    return parsed


def _complete_chat(
    base_url: str,
    api_key: str,
    model: str,
    messages: list,
    reasoning_effort: str | None,
    wire: str,
    tools: list | None = None,
) -> Completion:
    if wire == "responses":
        raise RuntimeError("OpenAI Responses wire is not enabled; use chat completions")
    payload: dict = {
        "model": model,
        "messages": messages,
        "tools": tools if tools is not None else openai_tools(),
        "tool_choice": "auto",
    }
    if reasoning_effort and reasoning_effort != "default":
        payload["reasoning_effort"] = reasoning_effort
    data = _post_json(
        f"{base_url}/chat/completions",
        {"Authorization": f"Bearer {api_key}", "Content-Type": "application/json"},
        payload,
    )
    message = data["choices"][0]["message"]
    assistant: dict = {"role": "assistant", "content": message.get("content")}
    if message.get("tool_calls"):
        assistant["tool_calls"] = message["tool_calls"]
    calls = []
    for call in message.get("tool_calls") or []:
        function = call.get("function") or {}
        arguments, error = _parse_arguments(function.get("arguments"))
        calls.append(ToolCall(str(call.get("id") or ""), str(function.get("name") or ""), arguments, error))
    usage = data.get("usage") or {}
    details = usage.get("prompt_tokens_details") or {}
    return Completion(
        assistant=assistant,
        tool_calls=calls,
        input_tokens=int(usage.get("prompt_tokens") or 0),
        cached_tokens=int(details.get("cached_tokens") or 0),
        output_tokens=int(usage.get("completion_tokens") or 0),
    )


def _complete_anthropic(
    base_url: str,
    api_key: str,
    model: str,
    messages: list,
    system_prompt: str,
    tools: list | None = None,
) -> Completion:
    outbound = _with_cache_breakpoint(messages)
    payload = {
        "model": model,
        "max_tokens": 8192,
        "system": [{
            "type": "text",
            "text": system_prompt,
            "cache_control": {"type": "ephemeral"},
        }],
        "messages": outbound,
        "tools": tools if tools is not None else anthropic_tools(),
        "tool_choice": {"type": "auto"},
    }
    suffix = "messages" if base_url.endswith("/v1") else "v1/messages"
    data = _post_json(
        f"{base_url}/{suffix}",
        {
            "x-api-key": api_key,
            "anthropic-version": "2023-06-01",
            "content-type": "application/json",
        },
        payload,
    )
    content = data.get("content") or []
    assistant = {"role": "assistant", "content": content}
    calls = []
    for block in content:
        if not isinstance(block, dict) or block.get("type") != "tool_use":
            continue
        raw_input = block.get("input")
        if isinstance(raw_input, dict):
            calls.append(ToolCall(str(block.get("id") or ""), str(block.get("name") or ""), raw_input))
        else:
            calls.append(ToolCall(str(block.get("id") or ""), str(block.get("name") or ""), None, "tool input must be an object"))
    usage = data.get("usage") or {}
    cache_read = int(usage.get("cache_read_input_tokens") or 0)
    cache_create = int(usage.get("cache_creation_input_tokens") or 0)
    return Completion(
        assistant=assistant,
        tool_calls=calls,
        input_tokens=int(usage.get("input_tokens") or 0) + cache_read + cache_create,
        cached_tokens=cache_read,
        output_tokens=int(usage.get("output_tokens") or 0),
    )


def _with_cache_breakpoint(messages: list) -> list:
    if not messages:
        return []
    outbound = json.loads(json.dumps(messages))
    last = outbound[-1]
    content = last.get("content")
    if isinstance(content, str):
        last["content"] = [{
            "type": "text",
            "text": content,
            "cache_control": {"type": "ephemeral"},
        }]
    elif isinstance(content, list) and content and isinstance(content[-1], dict):
        content[-1] = dict(content[-1])
        content[-1]["cache_control"] = {"type": "ephemeral"}
    return outbound


def _complete_gemini(
    base_url: str,
    api_key: str,
    model: str,
    messages: list,
    system_prompt: str,
    tools: list | None = None,
) -> Completion:
    quoted = urllib.parse.quote(model, safe="")
    payload = {
        "systemInstruction": {"parts": [{"text": system_prompt}]},
        "contents": messages,
        "tools": tools if tools is not None else gemini_tools(),
    }
    data = _post_json(
        f"{base_url}/models/{quoted}:generateContent",
        {"x-goog-api-key": api_key, "Content-Type": "application/json"},
        payload,
    )
    content = (data.get("candidates") or [{}])[0].get("content") or {}
    parts = content.get("parts") or []
    assistant = {"role": "model", "parts": parts}
    calls = []
    for part in parts:
        function_call = part.get("functionCall") if isinstance(part, dict) else None
        if not isinstance(function_call, dict):
            continue
        args = function_call.get("args") if isinstance(function_call.get("args"), dict) else {}
        call_id = str(args.get("id") or f"call_{len(calls) + 1}")
        calls.append(ToolCall(call_id, str(function_call.get("name") or ""), args))
    usage = data.get("usageMetadata") or {}
    return Completion(
        assistant=assistant,
        tool_calls=calls,
        input_tokens=int(usage.get("promptTokenCount") or 0),
        cached_tokens=int(usage.get("cachedContentTokenCount") or 0),
        output_tokens=int(usage.get("candidatesTokenCount") or 0),
    )


def _parse_arguments(raw: object) -> tuple[dict | None, str]:
    if raw is None or raw == "":
        return {}, ""
    if isinstance(raw, dict):
        return raw, ""
    if not isinstance(raw, str):
        return None, "tool arguments must be a JSON object"
    try:
        parsed = json.loads(raw)
    except json.JSONDecodeError:
        return None, "tool arguments are not valid JSON"
    if not isinstance(parsed, dict):
        return None, "tool arguments must be a JSON object"
    return parsed, ""
