#!/usr/bin/env python3
"""Non-interactive credential discovery for Freehand. Never prints secrets."""

from __future__ import annotations

import json
import os
from pathlib import Path
import stat
import sys

_PROVIDERS = ("xai", "openai", "anthropic", "gemini")

_ENV = {
    "xai": ("XAI_API_KEY", "AGENT_ENDPOINT_XAI_API_KEY"),
    "openai": ("OPENAI_API_KEY", "AGENT_ENDPOINT_OPENAI_API_KEY"),
    "anthropic": ("ANTHROPIC_API_KEY", "AGENT_ENDPOINT_ANTHROPIC_API_KEY"),
    "gemini": ("GEMINI_API_KEY", "AGENT_ENDPOINT_GEMINI_API_KEY"),
}

_OPENCODE = {
    "xai": "xai",
    "openai": "openai",
    "anthropic": "anthropic",
    "google": "gemini",
    "gemini": "gemini",
}

_MAX_AUTH_BYTES = 1_000_000

LOGGED_IN = "Logged in (per-token API credential available)"
LOGGED_OUT = (
    "Not logged in (set XAI_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY, "
    "or GEMINI_API_KEY, or configure /accounts)"
)


def resolve_api_key(backend: str) -> str:
    """Return a credential for one backend, or an empty string. Do not log the result."""
    for name in _ENV.get(backend, ()):
        value = os.environ.get(name, "").strip()
        if value:
            return value
    if os.environ.get("FREEHAND_NO_DISK_AUTH") == "1":
        return ""
    return _disk_keys().get(backend, "")


def available_providers() -> list[str]:
    found = [name for name in _PROVIDERS if resolve_api_key(name)]
    if os.environ.get("FREEHAND_ASSUME_LOCAL_MLX") == "1":
        found.append("mlx")
    return found


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if not args or args[0] != "status" or any(item != "--json" for item in args[1:]):
        print("usage: freehand auth status [--json]", file=sys.stderr)
        return 2
    return print_status("--json" in args[1:])


def print_status(as_json: bool) -> int:
    providers = available_providers()
    logged = bool(providers)
    if as_json:
        print(json.dumps({"loggedIn": logged, "billing": "per_token", "providers": providers}))
        return 0 if logged else 1
    print(LOGGED_IN if logged else LOGGED_OUT)
    return 0 if logged else 1


def _disk_keys() -> dict[str, str]:
    found: dict[str, str] = {}

    def put(provider: str, secret: str) -> None:
        if secret and provider not in found:
            found[provider] = secret

    put("openai", _codex_openai())
    for provider, secret in _opencode_pairs():
        put(provider, secret)
    put("xai", _grok_secret())
    return found


def _codex_openai() -> str:
    data = _read_json(Path.home() / ".codex" / "auth.json")
    if not isinstance(data, dict):
        return ""
    key = data.get("OPENAI_API_KEY")
    if isinstance(key, str) and key.strip():
        return key.strip()
    return ""


def _opencode_pairs() -> list[tuple[str, str]]:
    path = Path.home() / ".local" / "share" / "opencode" / "auth.json"
    data = _read_json(path)
    if not isinstance(data, dict):
        return []
    pairs: list[tuple[str, str]] = []
    for raw_name, provider in _OPENCODE.items():
        secret = _entry_secret(data.get(raw_name))
        if secret:
            pairs.append((provider, secret))
    return pairs


def _is_grok_oauth_record(data: dict) -> bool:
    for key in ("type", "auth_type", "authMode", "mode"):
        if str(data.get(key) or "").strip().lower() == "oauth":
            return True
    if any(k in data for k in ("refresh_token", "refreshToken", "oauth", "id_token", "idToken", "grok.com")):
        return True
    for key in ("provider", "source", "host", "domain", "origin", "issuer", "url", "auth_url", "login_url", "base_url", "endpoint", "audience"):
        val = data.get(key)
        if isinstance(val, str) and "grok.com" in val.lower():
            return True
    return False


def _grok_secret() -> str:
    paths = [
        Path.home() / ".grok" / "credentials.json",
        Path.home() / ".grok" / "auth.json",
        *_config_paths(),
    ]
    for path in paths:
        data = _read_json(path)
        if not isinstance(data, dict) or _is_grok_oauth_record(data):
            continue
        for field in ("api_key", "xai_api_key", "token"):
            value = data.get(field)
            if isinstance(value, str) and value.strip():
                return value.strip()
    return ""


def _config_paths() -> list[Path]:
    paths: list[Path] = []
    xdg = os.environ.get("XDG_CONFIG_HOME")
    if xdg:
        paths.append(Path(xdg) / "agent-workspaces" / "credentials.json")
    home_path = Path.home() / ".config" / "agent-workspaces" / "credentials.json"
    if home_path not in paths:
        paths.append(home_path)
    return paths


def _entry_secret(entry: object) -> str:
    if isinstance(entry, str) and entry.strip():
        return entry.strip()
    if not isinstance(entry, dict):
        return ""
    if entry.get("type") == "oauth":
        return ""
    value = entry.get("key")
    if isinstance(value, str) and value.strip():
        return value.strip()
    return ""


def _read_json(path: Path) -> object | None:
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_CLOEXEC", 0)
    try:
        fd = os.open(path, flags)
    except OSError:
        return None
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_size > _MAX_AUTH_BYTES:
            return None
        chunks: list[bytes] = []
        total = 0
        while total <= _MAX_AUTH_BYTES:
            block = os.read(fd, min(65536, _MAX_AUTH_BYTES + 1 - total))
            if not block:
                break
            chunks.append(block)
            total += len(block)
        if total > _MAX_AUTH_BYTES:
            return None
        return json.loads(b"".join(chunks).decode("utf-8-sig"))
    except (OSError, ValueError):
        return None
    finally:
        os.close(fd)
