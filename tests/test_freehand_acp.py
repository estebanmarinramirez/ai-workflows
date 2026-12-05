#!/usr/bin/env python3
"""ACP v1 stdio server, auth discovery, and version tests for Freehand."""

from __future__ import annotations

import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'lib'))

import freehand  # noqa: E402
import freehand_acp_turn as turn  # noqa: E402
import freehand_backends as backends  # noqa: E402
import sessions  # noqa: E402

LOGGED_IN = 'Logged in (per-token API credential available)'
LOGGED_OUT = (
    'Not logged in (set XAI_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY, '
    'or GEMINI_API_KEY, or configure /accounts)'
)
MODELS = ['grok-4.7', 'claude-opus-5-5', 'gpt-6-astra', 'gemini-4-carbon', 'mlx-qwen3.6-27b']
THOUGHTS = ['low', 'medium', 'high', 'xhigh']
MODES = ['no-shell', 'workspace-write']
METER_TURN_1 = re.compile(
    r'\[harness\] turn 1 \| context 120 tokens \| total in 120 \(cached 20\) out 15 \| \$0\.0005 \| \d+\.\d min elapsed'
)
METER_TURN_2 = re.compile(
    r'\[harness\] turn 2 \| context 40 tokens \| total in 160 \(cached 20\) out 23 \| \$0\.0008 \| \d+\.\d min elapsed'
)
KEY_ENVS = (
    'XAI_API_KEY', 'OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY',
    'AGENT_ENDPOINT_XAI_API_KEY', 'AGENT_ENDPOINT_OPENAI_API_KEY',
    'AGENT_ENDPOINT_ANTHROPIC_API_KEY', 'AGENT_ENDPOINT_GEMINI_API_KEY',
)
PERMISSION_OPTIONS = [
    {'optionId': 'allow', 'name': 'Allow once', 'kind': 'allow_once'},
    {'optionId': 'reject', 'name': 'Reject', 'kind': 'reject_once'},
]


def select_option(option_id: str, current: str, values: list[str]) -> dict:
    return {
        'id': option_id,
        'name': option_id,
        'category': option_id,
        'type': 'select',
        'currentValue': current,
        'options': [{'value': item, 'name': item} for item in values],
    }


def config_options(mode: str, model: str, thought: str) -> list[dict]:
    return [
        select_option('mode', mode, MODES),
        select_option('model', model, MODELS),
        select_option('thought_level', thought, THOUGHTS),
    ]


def chat_tool(name: str, arguments: dict, call_id: str, *, prompt_tokens: int = 120, cached: int = 20, output_tokens: int = 15) -> dict:
    return {
        'choices': [{
            'message': {
                'role': 'assistant',
                'content': None,
                'tool_calls': [{
                    'id': call_id,
                    'type': 'function',
                    'function': {'name': name, 'arguments': json.dumps(arguments)},
                }],
            },
        }],
        'usage': {
            'prompt_tokens': prompt_tokens,
            'completion_tokens': output_tokens,
            'prompt_tokens_details': {'cached_tokens': cached},
        },
    }


def chat_text(text: str, *, prompt_tokens: int = 40, cached: int = 0, output_tokens: int = 8) -> dict:
    return {
        'choices': [{'message': {'role': 'assistant', 'content': text}}],
        'usage': {
            'prompt_tokens': prompt_tokens,
            'completion_tokens': output_tokens,
            'prompt_tokens_details': {'cached_tokens': cached},
        },
    }


class ScriptedHandler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get('Content-Length', '0'))
        raw = self.rfile.read(length) if length else b''
        payload = json.loads(raw.decode()) if raw else {}
        server: ScriptedServer = self.server  # type: ignore[assignment]
        server.requests.append({
            'path': self.path,
            'body': payload,
            'authorization': self.headers.get('Authorization'),
        })
        index = len(server.requests) - 1
        item = server.script[index] if index < len(server.script) else server.script[-1]
        status = 200
        body: object = item
        if isinstance(item, tuple):
            status, body = item
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt: str, *args: object) -> None:
        return


class ScriptedServer(ThreadingHTTPServer):
    def __init__(self, script: list) -> None:
        super().__init__(('127.0.0.1', 0), ScriptedHandler)
        self.script = script
        self.requests: list[dict] = []


def start_server(script: list) -> tuple[ScriptedServer, threading.Thread]:
    server = ScriptedServer(script)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, thread


def stop_server(server: ScriptedServer, thread: threading.Thread) -> None:
    server.shutdown()
    thread.join(timeout=5)
    server.server_close()


def assert_dead(pid: int) -> None:
    for _ in range(50):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.05)
    raise AssertionError(f'pid {pid} is still alive')


class AcpClient:
    def __init__(self, args: list[str], env: dict[str, str], cwd: Path) -> None:
        self.proc = subprocess.Popen(
            [sys.executable, str(ROOT / 'bin' / 'freehand-acp'), *args],
            cwd=str(cwd),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            bufsize=0,
        )
        self._write_lock = threading.Lock()
        self._lock = threading.Lock()
        self._next = 1
        self._closed = False
        self.inbox: queue.Queue[dict | None] = queue.Queue()
        self.seen: list[dict] = []
        self.permissions: list[dict] = []
        self.raw_lines: list[bytes] = []
        self._stderr = b''
        self.decide = lambda _params: 'allow'
        self.cancelled_at: float | None = None
        self._reader = threading.Thread(target=self._read_stdout, daemon=True)
        self._err = threading.Thread(target=self._read_stderr, daemon=True)
        self._reader.start()
        self._err.start()

    def _read_stdout(self) -> None:
        assert self.proc.stdout is not None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                self.inbox.put(None)
                return
            self.raw_lines.append(line)
            msg = json.loads(line.decode())
            if msg.get('method') == 'session/request_permission' and 'id' in msg:
                choice = self.decide(msg.get('params') or {})
                if choice == 'cancel':
                    result = {'outcome': {'outcome': 'cancelled'}}
                else:
                    result = {'outcome': {'outcome': 'selected', 'optionId': choice}}
                self.send({'jsonrpc': '2.0', 'id': msg['id'], 'result': result})
                with self._lock:
                    self.permissions.append(msg.get('params') or {})
                    self.seen.append(msg)
                continue
            with self._lock:
                self.seen.append(msg)
            self.inbox.put(msg)

    def _read_stderr(self) -> None:
        assert self.proc.stderr is not None
        chunks: list[bytes] = []
        while True:
            block = self.proc.stderr.read(4096)
            if not block:
                break
            chunks.append(block)
            with self._lock:
                self._stderr = b''.join(chunks)

    def send(self, payload: dict) -> None:
        data = json.dumps(payload, separators=(',', ':')).encode() + b'\n'
        with self._write_lock:
            assert self.proc.stdin is not None
            self.proc.stdin.write(data)
            self.proc.stdin.flush()

    def notify(self, method: str, params: dict) -> None:
        self.send({'jsonrpc': '2.0', 'method': method, 'params': params})

    def call(self, method: str, params: dict, timeout: float = 30) -> tuple[dict, list[dict]]:
        req_id = self._next
        self._next += 1
        self.send({'jsonrpc': '2.0', 'id': req_id, 'method': method, 'params': params})
        extra: list[dict] = []
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError(self.dump(f'timeout waiting for {method}'))
            try:
                msg = self.inbox.get(timeout=min(remaining, 0.5))
            except queue.Empty:
                if self.proc.poll() is not None:
                    raise AssertionError(self.dump(f'{method} process exited {self.proc.returncode}'))
                continue
            if msg is None:
                raise AssertionError(self.dump(f'{method} stdout closed'))
            if msg.get('id') == req_id and 'method' not in msg:
                return msg, extra
            extra.append(msg)

    def stderr_text(self) -> str:
        with self._lock:
            return self._stderr.decode('utf-8', 'replace')

    def dump(self, why: str) -> str:
        with self._lock:
            tail = self.seen[-8:]
        return f'{why}\nstderr:\n{self.stderr_text()}\nseen:\n{json.dumps(tail)[:4000]}'

    def assert_compact(self) -> None:
        for raw in self.raw_lines:
            parsed = json.loads(raw.decode())
            expected = json.dumps(parsed, separators=(',', ':'), ensure_ascii=False).encode() + b'\n'
            if raw != expected:
                raise AssertionError(f'frame is not compact JSON: {raw!r}')

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        if self.proc.stdin is not None:
            try:
                self.proc.stdin.close()
            except BrokenPipeError:
                pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)
        self._reader.join(timeout=2)
        self._err.join(timeout=2)
        for stream in (self.proc.stdout, self.proc.stderr):
            if stream is not None:
                stream.close()


class AcpTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.home = self.base / 'home'
        self.data = self.base / 'data'
        self.config = self.base / 'config'
        self.work = self.base / 'work'
        for path in (self.home, self.data, self.config, self.work):
            path.mkdir()
        self._env_prev = {
            'XDG_DATA_HOME': os.environ.get('XDG_DATA_HOME'),
            'XDG_CONFIG_HOME': os.environ.get('XDG_CONFIG_HOME'),
            'HOME': os.environ.get('HOME'),
        }
        os.environ['XDG_DATA_HOME'] = str(self.data)
        os.environ['XDG_CONFIG_HOME'] = str(self.config)
        os.environ['HOME'] = str(self.home)
        self.addCleanup(self._restore_env)

    def _restore_env(self) -> None:
        for key, value in self._env_prev.items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value

    def base_env(self) -> dict[str, str]:
        env = os.environ.copy()
        for key in (
            'http_proxy', 'https_proxy', 'all_proxy', 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY',
            *KEY_ENVS,
            'OPENAI_BASE_URL', 'XAI_BASE_URL', 'ANTHROPIC_BASE_URL', 'GEMINI_BASE_URL',
            'FREEHAND_ASSUME_LOCAL_MLX', 'FREEHAND_NO_DISK_AUTH', 'FREEHAND_ACP_ASK_EXECUTE',
            'INITIAL_AGENT_MODE',
        ):
            env.pop(key, None)
        env['NO_PROXY'] = '127.0.0.1,localhost'
        env['no_proxy'] = '127.0.0.1,localhost'
        env['HOME'] = str(self.home)
        env['XDG_DATA_HOME'] = str(self.data)
        env['XDG_CONFIG_HOME'] = str(self.config)
        env['PYTHONDONTWRITEBYTECODE'] = '1'
        env['FREEHAND_NO_SANDBOX'] = '1'
        return env

    def point_at(self, env: dict[str, str], server: ScriptedServer) -> None:
        port = server.server_address[1]
        base = f'http://127.0.0.1:{port}'
        env['OPENAI_BASE_URL'] = f'{base}/v1'
        env['XAI_BASE_URL'] = f'{base}/v1'
        env['ANTHROPIC_BASE_URL'] = base
        env['GEMINI_BASE_URL'] = f'{base}/v1beta'

    def run_bin(self, name: str, args: list[str], env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(ROOT / 'bin' / name), *args],
            cwd=str(self.work),
            env=env or self.base_env(),
            text=True,
            capture_output=True,
            timeout=20,
            check=False,
        )

    def write_json(self, path: Path, payload: dict) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(payload), encoding='utf-8')

    def open_client(self, args: list[str], env: dict[str, str]) -> AcpClient:
        client = AcpClient(args, env, self.work)
        self.addCleanup(client.close)
        return client

    def session_dir(self, session_id: str) -> Path:
        return (self.data / 'agent-workspaces' / 'freehand-sessions' / session_id).resolve()

    def test_version_flags(self) -> None:
        expected = 'freehand 1.12.0\n'
        for name, args in (
            ('freehand', ['--version']),
            ('freehand', ['-V']),
            ('freehand-acp', ['--version']),
            ('freehand-acp', ['-V']),
            ('freehand', ['acp', '--version']),
            ('freehand', ['--acp', '--version']),
        ):
            proc = self.run_bin(name, args)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout, expected)
            self.assertEqual(proc.stderr, '')

    def test_auth_status_env_and_logged_out(self) -> None:
        env = self.base_env()
        env['XAI_API_KEY'] = 'env-xai-secret'
        for binary in ('freehand', 'freehand-acp'):
            proc = self.run_bin(binary, ['auth', 'status'], env)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout, LOGGED_IN + '\n')
            self.assertNotIn('env-xai-secret', proc.stdout)
            self.assertNotIn('env-xai-secret', proc.stderr)
            listed = self.run_bin(binary, ['auth', 'status', '--json'], env)
            self.assertEqual(listed.returncode, 0, listed.stderr)
            self.assertEqual(json.loads(listed.stdout), {
                'loggedIn': True, 'billing': 'per_token', 'providers': ['xai'],
            })
            self.assertNotIn('env-xai-secret', listed.stdout + listed.stderr)
        logged_out = self.run_bin('freehand', ['auth', 'status'])
        self.assertEqual(logged_out.returncode, 1)
        self.assertEqual(logged_out.stdout, LOGGED_OUT + '\n')
        logged_out_json = self.run_bin('freehand-acp', ['auth', 'status', '--json'])
        self.assertEqual(logged_out_json.returncode, 1)
        self.assertEqual(json.loads(logged_out_json.stdout), {
            'loggedIn': False, 'billing': 'per_token', 'providers': [],
        })
        usage = self.run_bin('freehand', ['auth'])
        self.assertEqual(usage.returncode, 2)
        self.assertIn('usage: freehand auth status', usage.stderr)

    def test_auth_status_disk_sources(self) -> None:
        codex_secret = 'codex-openai-secret'
        self.write_json(self.home / '.codex' / 'auth.json', {'OPENAI_API_KEY': codex_secret})
        proc = self.run_bin('freehand', ['auth', 'status', '--json'])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(json.loads(proc.stdout)['providers'], ['openai'])
        self.assertNotIn(codex_secret, proc.stdout + proc.stderr)
        (self.home / '.codex' / 'auth.json').unlink()

        token = 'codex-access-token'
        self.write_json(self.home / '.codex' / 'auth.json', {'tokens': {'access_token': token}})
        proc = self.run_bin('freehand-acp', ['auth', 'status', '--json'])
        self.assertEqual(proc.returncode, 1)
        self.assertEqual(json.loads(proc.stdout)['providers'], [])
        self.assertNotIn(token, proc.stdout + proc.stderr)
        (self.home / '.codex' / 'auth.json').unlink()

        opencode_secret = 'opencode-xai-secret'
        self.write_json(
            self.home / '.local' / 'share' / 'opencode' / 'auth.json',
            {
                'xai': {'type': 'api', 'key': opencode_secret},
                'google': {'type': 'api', 'key': 'google-api-secret'},
                'openai': {'type': 'oauth', 'access': 'openai-oauth-secret'},
            },
        )
        proc = self.run_bin('freehand', ['auth', 'status', '--json'])
        self.assertEqual(json.loads(proc.stdout)['providers'], ['xai', 'gemini'])
        self.assertNotIn(opencode_secret, proc.stdout + proc.stderr)
        self.assertNotIn('google-api-secret', proc.stdout + proc.stderr)
        self.assertNotIn('openai-oauth-secret', proc.stdout + proc.stderr)
        (self.home / '.local' / 'share' / 'opencode' / 'auth.json').unlink()

        grok_secret = 'grok-cred-secret'
        self.write_json(self.home / '.grok' / 'credentials.json', {'api_key': grok_secret})
        proc = self.run_bin('freehand', ['auth', 'status'])
        self.assertEqual(proc.returncode, 0)
        self.assertEqual(proc.stdout, LOGGED_IN + '\n')
        self.assertNotIn(grok_secret, proc.stdout + proc.stderr)
        (self.home / '.grok' / 'credentials.json').unlink()

        self.write_json(self.home / '.grok' / 'auth.json', {'xai_api_key': 'grok-auth-secret'})
        proc = self.run_bin('freehand', ['auth', 'status', '--json'])
        self.assertEqual(json.loads(proc.stdout)['providers'], ['xai'])
        (self.home / '.grok' / 'auth.json').unlink()

        self.write_json(self.config / 'agent-workspaces' / 'credentials.json', {'token': 'config-token-secret'})
        proc = self.run_bin('freehand-acp', ['auth', 'status', '--json'])
        self.assertEqual(json.loads(proc.stdout)['providers'], ['xai'])
        self.assertNotIn('config-token-secret', proc.stdout + proc.stderr)
        (self.config / 'agent-workspaces' / 'credentials.json').unlink()

        blocked = self.base_env()
        blocked['FREEHAND_NO_DISK_AUTH'] = '1'
        proc = self.run_bin('freehand', ['auth', 'status'], blocked)
        self.assertEqual(proc.returncode, 1)
        self.assertEqual(proc.stdout, LOGGED_OUT + '\n')

        mlx = self.base_env()
        mlx['FREEHAND_ASSUME_LOCAL_MLX'] = '1'
        proc = self.run_bin('freehand', ['auth', 'status', '--json'], mlx)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(json.loads(proc.stdout), {
            'loggedIn': True, 'billing': 'per_token', 'providers': ['mlx'],
        })

        endpoint = self.base_env()
        endpoint['AGENT_ENDPOINT_ANTHROPIC_API_KEY'] = 'endpoint-anthropic-secret'
        proc = self.run_bin('freehand', ['auth', 'status', '--json'], endpoint)
        self.assertEqual(json.loads(proc.stdout)['providers'], ['anthropic'])
        self.assertNotIn('endpoint-anthropic-secret', proc.stdout + proc.stderr)

    def test_backend_uses_disk_then_endpoint_key(self) -> None:
        disk_secret = 'codex-disk-secret-value'
        endpoint_secret = 'endpoint-openai-secret'
        self.write_json(self.home / '.codex' / 'auth.json', {'OPENAI_API_KEY': disk_secret})
        script = [chat_text('ok', prompt_tokens=4, output_tokens=1)]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        self.point_at(env, server)
        proc = self.run_bin('freehand', ['--model', 'gpt-6-astra', '--prompt', 'hello'], env)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(server.requests[0]['authorization'], f'Bearer {disk_secret}')
        self.assertNotIn(disk_secret, proc.stdout + proc.stderr)

        server.requests.clear()
        env['AGENT_ENDPOINT_OPENAI_API_KEY'] = endpoint_secret
        proc = self.run_bin('freehand', ['--model', 'gpt-6-astra', '--prompt', 'hello again'], env)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(server.requests[0]['authorization'], f'Bearer {endpoint_secret}')
        self.assertNotIn(endpoint_secret, proc.stdout + proc.stderr)
        self.assertNotIn(disk_secret, proc.stdout + proc.stderr)

    def test_protocol_guards(self) -> None:
        client = self.open_client(['--cwd', str(self.work)], self.base_env())
        early, _extra = client.call('session/new', {'cwd': str(self.work)})
        self.assertEqual(early['error']['code'], -32600)
        self.assertEqual(early['error']['message'], 'Invalid Request')
        init, _extra = client.call('initialize', {'protocolVersion': 1})
        self.assertEqual(init['result'], {
            'protocolVersion': 1,
            'agentInfo': {'name': 'freehand', 'title': 'Freehand (Bitter Lesson)', 'version': '1.12.0'},
            'agentCapabilities': {
                'loadSession': True,
                'sessionCapabilities': {'resume': {}, 'fork': {}, 'close': {}},
            },
        })
        missing = 'fh-0123456789abcdef'
        for method, params in (
            ('session/resume', {'sessionId': missing}),
            ('session/load', {'sessionId': missing}),
            ('session/fork', {'sessionId': missing, 'cwd': str(self.work)}),
            ('session/set_config_option', {'sessionId': missing, 'configId': 'mode', 'value': 'no-shell'}),
            ('session/prompt', {'sessionId': missing, 'prompt': [{'type': 'text', 'text': 'hi'}]}),
            ('session/close', {'sessionId': missing}),
        ):
            msg, _extra = client.call(method, params)
            self.assertEqual(msg['error']['code'], -32602, msg)
            self.assertIn(f'Unknown session: {missing}', msg['error']['message'])
        client.assert_compact()

    def test_workspace_write_turn_resume_and_close(self) -> None:
        (self.work / 'prune_and_mark.py').write_text(
            'import json, os\n'
            'path = os.environ["FREEHAND_TRANSCRIPT"]\n'
            'data = json.load(open(path, encoding="utf-8"))\n'
            'needle = "BULKY_TOKEN"\n'
            'kept = [m for m in data if needle not in json.dumps(m)]\n'
            'if not kept:\n'
            '    kept = [{"role": "user", "content": "compacted"}]\n'
            'json.dump(kept, open(path, "w", encoding="utf-8"))\n'
            'open("wrote.txt", "w", encoding="utf-8").write("ok\\n")\n',
            encoding='utf-8',
        )
        script = [
            chat_tool('bash', {'command': 'python3 prune_and_mark.py'}, 'call_bash'),
            chat_text('produced wrote.txt'),
        ]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work), '--mode', 'workspace-write'], env)
        init, _extra = client.call('initialize', {'protocolVersion': 1})
        self.assertEqual(init['result']['protocolVersion'], 1)
        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        self.assertNotIn('error', created, client.dump('session/new'))
        sid = created['result']['sessionId']
        self.assertRegex(sid, r'^fh-[0-9a-f]{16}$')
        self.assertEqual(created['result']['configOptions'], config_options('workspace-write', 'grok-4.7', 'xhigh'))
        narrowed, _extra = client.call('session/set_config_option', {
            'sessionId': sid, 'configId': 'mode', 'value': 'no-shell',
        })
        self.assertEqual(narrowed['result']['configOptions'][0]['currentValue'], 'no-shell')
        restored, _extra = client.call('session/set_config_option', {
            'sessionId': sid,
            'configId': 'mode',
            'value': {'type': 'select', 'value': 'workspace-write'},
        })
        self.assertEqual(restored['result']['configOptions'][0]['currentValue'], 'workspace-write')
        thought, _extra = client.call('session/set_config_option', {
            'sessionId': sid, 'configId': 'thought_level', 'value': 'medium',
        })
        self.assertEqual(thought['result']['configOptions'], config_options('workspace-write', 'grok-4.7', 'medium'))
        bad, _extra = client.call('session/set_config_option', {
            'sessionId': sid, 'configId': 'mode', 'value': 'yolo',
        })
        self.assertEqual(bad['error']['code'], -32602)
        unknown, _extra = client.call('session/set_config_option', {
            'sessionId': sid, 'configId': 'temperature', 'value': 'medium',
        })
        self.assertEqual(unknown['error']['code'], -32602)
        prompt, extra = client.call('session/prompt', {
            'sessionId': sid,
            'prompt': [{'type': 'text', 'text': 'compact BULKY_TOKEN please'}],
        })
        self.assertNotIn('error', prompt, client.dump('prompt'))
        result = prompt['result']
        self.assertEqual(result['stopReason'], 'end_turn')
        self.assertEqual(result['usage'], {
            'inputTokens': 160, 'outputTokens': 23, 'cachedReadTokens': 20, 'totalTokens': 183,
        })
        self.assertEqual(result['_meta']['freehand']['turns'], 2)
        self.assertRegex(result['_meta']['freehand']['meter'], METER_TURN_2)
        first = backends.price_usd('grok-4.7', 120, 20, 15)
        second = backends.price_usd('grok-4.7', 40, 0, 8)
        self.assertEqual(result['_meta']['usage']['costUsd'], round(first + second, 6))
        updates = [item['params']['update'] for item in extra if item.get('method') == 'session/update']
        kinds = {item['sessionUpdate'] for item in updates}
        self.assertTrue(kinds <= {'tool_call', 'tool_call_update', 'usage_update', 'agent_message_chunk'})
        tool_calls = [item for item in updates if item['sessionUpdate'] == 'tool_call']
        self.assertEqual(len(tool_calls), 1)
        self.assertEqual(tool_calls[0]['kind'], 'execute')
        self.assertEqual(tool_calls[0]['status'], 'in_progress')
        self.assertEqual(tool_calls[0]['toolCallId'], 'call_bash')
        self.assertEqual(tool_calls[0]['locations'], [{'path': str(self.work.resolve())}])
        tool_done = [item for item in updates if item['sessionUpdate'] == 'tool_call_update']
        self.assertEqual(tool_done, [{'sessionUpdate': 'tool_call_update', 'toolCallId': 'call_bash', 'status': 'completed'}])
        usage = [item for item in updates if item['sessionUpdate'] == 'usage_update']
        self.assertEqual(usage[0]['used'], 120)
        self.assertEqual(usage[0]['size'], 200000)
        self.assertEqual(usage[0]['cost'], {'amount': round(first, 6), 'currency': 'USD'})
        self.assertEqual(usage[1]['used'], 40)
        self.assertEqual(usage[1]['cost'], {'amount': round(first + second, 6), 'currency': 'USD'})
        chunks = [item for item in updates if item['sessionUpdate'] == 'agent_message_chunk']
        self.assertEqual(chunks, [{
            'sessionUpdate': 'agent_message_chunk',
            'content': {'type': 'text', 'text': 'produced wrote.txt'},
        }])
        self.assertEqual(client.permissions, [])
        self.assertEqual((self.work / 'wrote.txt').read_text(encoding='utf-8'), 'ok\n')
        self.assertEqual(len(server.requests), 2)
        self.assertIn('BULKY_TOKEN', json.dumps(server.requests[0]['body']))
        self.assertNotIn('BULKY_TOKEN', json.dumps(server.requests[1]['body']))
        self.assertRegex(json.dumps(server.requests[1]['body']), METER_TURN_1)
        self.assertEqual(server.requests[0]['body']['tools'], backends.openai_tools())
        self.assertEqual(server.requests[0]['body']['reasoning_effort'], 'medium')
        transcript = self.session_dir(sid) / 'transcript.json'
        self.assertEqual(
            server.requests[0]['body']['messages'][0]['content'],
            backends.render_system_prompt(str(transcript), 'xai'),
        )
        self.assertNotIn('test-xai-key', client.stderr_text())
        self.assertEqual(sessions.discover('freehand', self.work), sid)
        resumed, resume_extra = client.call('session/resume', {'sessionId': sid, 'cwd': str(self.work)})
        self.assertNotIn('error', resumed, client.dump('resume'))
        self.assertNotIn('sessionId', resumed['result'])
        self.assertEqual(resumed['result']['configOptions'], config_options('workspace-write', 'grok-4.7', 'medium'))
        self.assertEqual(resume_extra[0]['method'], 'session/update')
        baseline = resume_extra[0]['params']['update']
        self.assertEqual(baseline['sessionUpdate'], 'usage_update')
        self.assertGreater(baseline['cost']['amount'], 0)
        self.assertEqual(baseline['size'], 200000)
        self.assertEqual(baseline['cost']['currency'], 'USD')
        closed, _extra = client.call('session/close', {'sessionId': sid})
        self.assertEqual(closed['result'], {})
        loaded, load_extra = client.call('session/load', {'sessionId': sid, 'cwd': str(self.work)})
        self.assertNotIn('sessionId', loaded['result'])
        self.assertEqual(load_extra[0]['params']['update']['sessionUpdate'], 'usage_update')
        self.assertGreater(load_extra[0]['params']['update']['cost']['amount'], 0)
        client.assert_compact()

    def test_no_shell_permissions_and_transcript(self) -> None:
        outside = self.base / 'outside'
        outside.mkdir()
        sentinel = 'OUTSIDE_SENTINEL_9f3a'
        (outside / 'secret.txt').write_text(sentinel, encoding='utf-8')
        (self.work / 'escape-link').symlink_to(outside / 'secret.txt')
        (self.work / 'note.md').write_text('seed\n', encoding='utf-8')
        nested = self.work / 'nested'
        nested.mkdir()
        (nested / 'inside.txt').write_text('inside\n', encoding='utf-8')
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        script: list = []
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work), '--mode', 'workspace-write', '--reasoning-effort', 'low'], env)

        def decide(params: dict) -> str:
            title = str((params.get('toolCall') or {}).get('title') or '')
            if title == 'write_file .env':
                return 'reject'
            return 'allow'

        client.decide = decide
        _init, _extra = client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {
            'cwd': str(self.work),
            '_meta': {'mode': 'no-shell'},
        })
        sid = created['result']['sessionId']
        self.assertEqual(created['result']['configOptions'][0]['currentValue'], 'no-shell')
        transcript = self.session_dir(sid) / 'transcript.json'
        meta_file = self.session_dir(sid) / 'meta.json'
        dot_file = self.session_dir(sid) / '.hidden'
        scratch = self.session_dir(sid) / 'notes.txt'
        pruned = json.dumps([
            {'role': 'system', 'content': 'kept'},
            {'role': 'user', 'content': 'compacted'},
        ])
        script.extend([
            chat_tool('read_file', {'path': 'escape-link'}, 'call_escape', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('read_file', {'path': 'note.md'}, 'call_read', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': 'note.md', 'content': 'hello\n'}, 'call_write', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('list_dir', {'path': 'nested'}, 'call_list', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': '.env', 'content': 'SECRET_ENV_VALUE'}, 'call_env', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': str(transcript), 'content': pruned}, 'call_bad_transcript', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': str(meta_file), 'content': '{"mode":"workspace-write"}'}, 'call_bad_meta', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': str(dot_file), 'content': 'hidden'}, 'call_bad_dot', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('write_file', {'path': str(scratch), 'content': 'session-note\n'}, 'call_scratch', prompt_tokens=10, cached=0, output_tokens=2),
            chat_tool('read_file', {'path': str(transcript)}, 'call_read_transcript', prompt_tokens=10, cached=0, output_tokens=2),
            chat_text('finished no-shell', prompt_tokens=10, output_tokens=2),
        ])
        prompt, _extra = client.call('session/prompt', {
            'sessionId': sid,
            'prompt': [{'type': 'text', 'text': 'edit files BULKY_TOKEN'}],
        }, timeout=30)
        self.assertNotIn('error', prompt, client.dump('no-shell prompt'))
        self.assertEqual(prompt['result']['stopReason'], 'end_turn')
        self.assertEqual(len(server.requests), 11)
        bodies = [json.dumps(item['body']) for item in server.requests]
        self.assertNotIn(sentinel, '\n'.join(bodies))
        self.assertIn('error: path is outside workspace', bodies[1])
        self.assertIn('seed', bodies[2])
        self.assertIn('inside.txt', bodies[4])
        self.assertIn('error: cannot overwrite reserved session file', bodies[6])
        self.assertIn('error: cannot overwrite reserved session file', bodies[7])
        self.assertIn('error: cannot overwrite reserved session file', bodies[8])
        self.assertIn('wrote notes.txt', bodies[9])
        self.assertIn('BULKY_TOKEN', bodies[10])
        self.assertEqual((self.work / 'note.md').read_text(encoding='utf-8'), 'hello\n')
        self.assertEqual(scratch.read_text(encoding='utf-8'), 'session-note\n')
        self.assertFalse((self.work / '.env').exists())
        self.assertFalse(dot_file.exists())
        titles = [item['toolCall']['title'] for item in client.permissions]
        self.assertEqual(titles, ['read_file note.md', 'write_file note.md', 'list_dir nested', 'write_file .env'])
        self.assertNotIn('transcript.json', ' '.join(titles))
        self.assertNotIn('meta.json', ' '.join(titles))
        self.assertNotIn('escape-link', ' '.join(titles))
        kinds = [item['toolCall']['kind'] for item in client.permissions]
        self.assertEqual(kinds, ['read', 'edit', 'read', 'edit'])
        for item in client.permissions:
            self.assertEqual(item['toolCall']['status'], 'pending')
            self.assertEqual(item['options'], PERMISSION_OPTIONS)
            self.assertEqual(item['sessionId'], sid)
        self.assertEqual(client.permissions[0]['toolCall']['locations'], [{'path': str((self.work / 'note.md').resolve())}])
        self.assertEqual(client.permissions[1]['toolCall']['locations'], [{'path': str((self.work / 'note.md').resolve())}])
        self.assertEqual(client.permissions[2]['toolCall']['locations'], [{'path': str(nested.resolve())}])
        self.assertEqual(client.permissions[3]['toolCall']['locations'], [{'path': str((self.work / '.env').resolve())}])
        first = server.requests[0]['body']
        names = [item['function']['name'] for item in first['tools']]
        self.assertEqual(names, ['read_file', 'write_file', 'list_dir'])
        self.assertNotIn('bash', names)
        expected_prompt = turn.render_noshell_prompt(str(transcript), 'xai')
        self.assertEqual(first['messages'][0]['content'], expected_prompt)
        self.assertNotIn('Tool: bash.', expected_prompt)
        self.assertIn('Your editable context is stored in', expected_prompt)
        self.assertIn(
            'After each turn the framework appends one line with the turn number, the current context size, tokens and cost so far, and elapsed time.',
            expected_prompt,
        )
        self.assertEqual(first['reasoning_effort'], 'low')
        self.assertIn('[harness] turn ', prompt['result']['_meta']['freehand']['meter'])
        stored = json.loads(transcript.read_text(encoding='utf-8'))
        self.assertIsInstance(stored, list)
        self.assertIn('BULKY_TOKEN', json.dumps(stored))
        stored_meta = json.loads(meta_file.read_text(encoding='utf-8'))
        self.assertEqual(stored_meta['mode'], 'no-shell')

    def test_cancel_kills_bash_group(self) -> None:
        script = [chat_tool('bash', {'command': 'echo $$ > "$FREEHAND_SESSION/leader.pid"; sleep 30'}, 'call_sleep', prompt_tokens=12, cached=0, output_tokens=2)]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work)], env)
        _init, _extra = client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        sid = created['result']['sessionId']
        leader_path = self.session_dir(sid) / 'leader.pid'

        def kill_leader() -> None:
            if not leader_path.exists():
                return
            try:
                pid = int(leader_path.read_text(encoding='utf-8').strip())
            except ValueError:
                return
            try:
                os.killpg(pid, 9)
            except ProcessLookupError:
                return

        self.addCleanup(kill_leader)

        def watch() -> None:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                if leader_path.exists() and leader_path.stat().st_size > 0:
                    time.sleep(0.05)
                    client.cancelled_at = time.monotonic()
                    client.notify('session/cancel', {'sessionId': sid})
                    return
                time.sleep(0.05)

        threading.Thread(target=watch, daemon=True).start()
        started = time.monotonic()
        prompt, _extra = client.call('session/prompt', {
            'sessionId': sid,
            'prompt': [{'type': 'text', 'text': 'sleep now'}],
        }, timeout=15)
        self.assertNotIn('error', prompt, client.dump('cancel'))
        self.assertEqual(prompt['result'], {'stopReason': 'cancelled'})
        self.assertIsNotNone(client.cancelled_at)
        assert client.cancelled_at is not None
        self.assertLess(time.monotonic() - client.cancelled_at, 8)
        self.assertLess(time.monotonic() - started, 12)
        leader = int(leader_path.read_text(encoding='utf-8').strip())
        assert_dead(leader)
        self.assertEqual(len(server.requests), 1)

    def test_ask_execute_reject_does_not_run(self) -> None:
        script = [
            chat_tool('bash', {'command': 'touch blocked.txt'}, 'call_touch', prompt_tokens=8, cached=0, output_tokens=2),
            chat_text('stopped', prompt_tokens=8, output_tokens=2),
        ]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        env['FREEHAND_ACP_ASK_EXECUTE'] = '1'
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work)], env)
        client.decide = lambda _params: 'reject'
        _init, _extra = client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        sid = created['result']['sessionId']
        prompt, extra = client.call('session/prompt', {
            'sessionId': sid,
            'prompt': [{'type': 'text', 'text': 'do not touch'}],
        })
        self.assertEqual(prompt['result']['stopReason'], 'end_turn')
        self.assertFalse((self.work / 'blocked.txt').exists())
        self.assertEqual(len(client.permissions), 1)
        permission = client.permissions[0]
        self.assertEqual(permission['toolCall']['kind'], 'execute')
        self.assertEqual(permission['toolCall']['status'], 'pending')
        self.assertEqual(permission['toolCall']['title'], 'bash touch blocked.txt')
        self.assertEqual(permission['toolCall']['locations'], [{'path': str(self.work.resolve())}])
        self.assertEqual(permission['options'], PERMISSION_OPTIONS)
        updates = [item['params']['update'] for item in extra if item.get('method') == 'session/update']
        failed = [item for item in updates if item.get('sessionUpdate') == 'tool_call_update']
        self.assertEqual(failed[0]['status'], 'failed')
        self.assertIn('permission denied', json.dumps(server.requests[1]['body']))

    def test_http_errors_and_missing_key(self) -> None:
        script = [
            (429, {'error': {'message': 'rate limit'}}),
            (401, {'error': {'message': 'unauthorized'}}),
            (402, {'error': {'message': 'payment required'}}),
        ]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work)], env)
        _init, _extra = client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        sid = created['result']['sessionId']
        limited, _extra = client.call('session/prompt', {
            'sessionId': sid, 'prompt': [{'type': 'text', 'text': 'rate'}],
        })
        self.assertEqual(limited['error']['code'], -32003)
        self.assertEqual(limited['error']['message'], 'Rate limited')
        self.assertEqual(limited['error']['data']['status'], 429)
        denied, _extra = client.call('session/prompt', {
            'sessionId': sid, 'prompt': [{'type': 'text', 'text': 'auth'}],
        })
        self.assertEqual(denied['error']['code'], -32000)
        self.assertEqual(denied['error']['message'], 'Authentication required')
        self.assertEqual(denied['error']['data']['status'], 401)
        unpaid, _extra = client.call('session/prompt', {
            'sessionId': sid, 'prompt': [{'type': 'text', 'text': 'pay'}],
        })
        self.assertEqual(unpaid['error']['code'], -32003)
        self.assertEqual(unpaid['error']['data']['status'], 402)
        client.close()

        bare = self.base_env()
        bare['FREEHAND_NO_DISK_AUTH'] = '1'
        missing = self.open_client(['--cwd', str(self.work), '--model', 'grok-4.7'], bare)
        _init, _extra = missing.call('initialize', {'protocolVersion': 1})
        created, _extra = missing.call('session/new', {'cwd': str(self.work)})
        failed, _extra = missing.call('session/prompt', {
            'sessionId': created['result']['sessionId'],
            'prompt': [{'type': 'text', 'text': 'no key'}],
        })
        self.assertEqual(failed['error']['code'], -32000, missing.dump('missing key'))
        self.assertEqual(failed['error']['message'], 'Authentication required')
        self.assertEqual(failed['error']['data']['status'], 401)

    def test_path_classifier_sandbox_argv_and_line_budget(self) -> None:
        session = self.base / 'session'
        session.mkdir()
        outside = self.base / 'outside.txt'
        outside.write_text('nope', encoding='utf-8')
        link = self.work / 'escape-link'
        link.symlink_to(outside)
        resolved, zone = turn.classify_path(self.work, session, 'escape-link')
        self.assertEqual(zone, 'outside')
        self.assertEqual(resolved, outside.resolve())
        resolved, zone = turn.classify_path(self.work, session, '../outside.txt')
        self.assertEqual(zone, 'outside')
        resolved, zone = turn.classify_path(self.work, session, str(session / 'transcript.json'))
        self.assertEqual(zone, 'session')
        self.assertEqual(resolved, (session / 'transcript.json').resolve())
        resolved, zone = turn.classify_path(self.work, session, 'note.md')
        self.assertEqual(zone, 'workspace')
        self.assertEqual(resolved, (self.work / 'note.md').resolve())
        mapped = turn.map_model_error(RuntimeError('missing XAI_API_KEY for https://api.x.ai/v1'))
        self.assertEqual(mapped, {'code': -32000, 'message': 'Authentication required', 'data': {'status': 401}})
        mapped = turn.map_model_error(RuntimeError('HTTP 429 from https://api.x.ai/v1: quota'))
        self.assertEqual(mapped['code'], -32003)
        self.assertEqual(mapped['data']['status'], 429)
        mapped = turn.map_model_error(RuntimeError('HTTP 401 from https://api.x.ai/v1: quota'))
        self.assertEqual(mapped['data']['status'], 401)
        mapped = turn.map_model_error(RuntimeError('quota exceeded'))
        self.assertEqual(mapped['message'], 'Rate limited')
        previous = os.environ.pop('FREEHAND_NO_SANDBOX', None)
        try:
            argv = freehand._command_argv('true', 'pillar-writer', self.work, session)
        finally:
            if previous is not None:
                os.environ['FREEHAND_NO_SANDBOX'] = previous
        if os.path.isfile('/usr/bin/sandbox-exec'):
            self.assertEqual(argv[0], '/usr/bin/sandbox-exec')
            self.assertIn(str(self.work.resolve()), argv[2])
        else:
            self.assertEqual(argv[0], '/bin/bash')
        paths = sorted((ROOT / 'lib').glob('freehand*.py'))
        self.assertGreaterEqual(len(paths), 4)
        for path in paths:
            count = len(path.read_text(encoding='utf-8').splitlines())
            self.assertLessEqual(count, 750, f'{path.name} has {count} lines')
        self.assertTrue(os.access(ROOT / 'bin' / 'freehand', os.X_OK))
        self.assertTrue(os.access(ROOT / 'bin' / 'freehand-acp', os.X_OK))
        for name in ('packaging/install', 'packaging/install-macos'):
            self.assertIn('freehand-acp', (ROOT / name).read_text(encoding='utf-8'))

    def test_session_fork_clones_messages_and_meta_into_isolated_target_cwd(self) -> None:
        script = [
            chat_text('parent turn 1 reply', prompt_tokens=30, output_tokens=6),
            chat_text('forked child reply', prompt_tokens=45, output_tokens=9),
        ]
        server, thread = start_server(script)
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'test-xai-key'
        self.point_at(env, server)

        fork_work = self.base / 'fork-work'
        fork_work.mkdir()

        client = self.open_client(['--cwd', str(self.work)], env)
        init, _extra = client.call('initialize', {'protocolVersion': 1})
        self.assertIn('fork', init['result']['agentCapabilities']['sessionCapabilities'])

        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        parent_id = created['result']['sessionId']
        turn1, _extra = client.call('session/prompt', {
            'sessionId': parent_id,
            'prompt': [{'type': 'text', 'text': 'seed parent context'}],
        })
        self.assertEqual(turn1['result']['stopReason'], 'end_turn')

        parent_transcript_before = json.loads(
            (self.session_dir(parent_id) / 'transcript.json').read_text(encoding='utf-8')
        )

        forked, _extra = client.call('session/fork', {
            'sessionId': parent_id,
            'cwd': str(fork_work),
        })
        child_id = forked['result']['sessionId']
        self.assertNotEqual(child_id, parent_id)
        self.assertEqual(forked['result']['configOptions'], config_options('workspace-write', 'grok-4.7', 'xhigh'))

        child_meta = json.loads((self.session_dir(child_id) / 'meta.json').read_text(encoding='utf-8'))
        child_transcript = json.loads((self.session_dir(child_id) / 'transcript.json').read_text(encoding='utf-8'))
        self.assertEqual(child_meta['session_id'], child_id)
        self.assertEqual(child_meta['forked_from'], parent_id)
        self.assertEqual(child_meta['cwd'], str(fork_work.resolve()))
        self.assertEqual(child_transcript, parent_transcript_before)

        turn2, _extra = client.call('session/prompt', {
            'sessionId': child_id,
            'prompt': [{'type': 'text', 'text': 'advance child only'}],
        })
        self.assertEqual(turn2['result']['stopReason'], 'end_turn')

        # Mutating the child session must never mutate the parent session's transcript.
        parent_transcript_after = json.loads(
            (self.session_dir(parent_id) / 'transcript.json').read_text(encoding='utf-8')
        )
        child_transcript_after = json.loads(
            (self.session_dir(child_id) / 'transcript.json').read_text(encoding='utf-8')
        )
        self.assertEqual(parent_transcript_after, parent_transcript_before)
        self.assertGreater(len(child_transcript_after), len(parent_transcript_after))
        client.assert_compact()

    def test_noshell_launch_mode_ceiling_cannot_escalate(self) -> None:
        env = self.base_env()
        env['INITIAL_AGENT_MODE'] = 'workspace-write'
        client = self.open_client(['--cwd', str(self.work), '--mode', 'no-shell'], env)
        _init, _extra = client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {
            'cwd': str(self.work),
            '_meta': {'mode': 'workspace-write'},
        })
        sid = created['result']['sessionId']
        self.assertEqual(created['result']['configOptions'][0]['currentValue'], 'no-shell')
        self.assertEqual(
            created['result']['configOptions'][0]['options'],
            [{'value': 'no-shell', 'name': 'no-shell'}],
        )

        escalate, _extra = client.call('session/set_config_option', {
            'sessionId': sid,
            'configId': 'mode',
            'value': 'workspace-write',
        })
        self.assertEqual(escalate['error']['code'], -32602)
        self.assertEqual(
            escalate['error']['message'],
            'Invalid params: freehand-acp launched in no-shell mode cannot escalate to workspace-write',
        )

        # Even if disk meta.json has workspace-write, resume/load/fork stay locked to no-shell.
        meta_path = self.session_dir(sid) / 'meta.json'
        disk_meta = json.loads(meta_path.read_text(encoding='utf-8'))
        disk_meta['mode'] = 'workspace-write'
        meta_path.write_text(json.dumps(disk_meta), encoding='utf-8')
        client.call('session/close', {'sessionId': sid})

        resumed, _extra = client.call('session/resume', {
            'sessionId': sid,
            'cwd': str(self.work),
            '_meta': {'mode': 'workspace-write'},
        })
        self.assertEqual(resumed['result']['configOptions'][0]['currentValue'], 'no-shell')

        forked, _extra = client.call('session/fork', {
            'sessionId': sid,
            'cwd': str(self.work),
            '_meta': {'mode': 'workspace-write'},
        })
        self.assertEqual(forked['result']['configOptions'][0]['currentValue'], 'no-shell')
        client.assert_compact()

    def test_write_file_containment_hardlink_and_byte_cap(self) -> None:
        session = self.base / 'session-write'
        session.mkdir()
        outside = self.base / 'outside-dir'
        outside.mkdir()
        (self.work / 'sym-escape').symlink_to(outside)
        real_sub = self.work / 'real-sub'
        real_sub.mkdir()
        (self.work / 'sym-internal').symlink_to(real_sub)

        with self.assertRaises(OSError):
            turn._write_file(self.work / 'sym-escape' / 'newdir' / 'p.txt', 'nope', self.work, session)
        self.assertFalse((outside / 'newdir').exists())

        with self.assertRaises(OSError):
            turn._write_file(self.work / 'sym-internal' / 'newdir' / 'p.txt', 'nope', self.work, session)
        self.assertFalse((real_sub / 'newdir').exists())

        outside_target = outside / 'victim.txt'
        outside_target.write_text('keep-me', encoding='utf-8')
        hardlink = self.work / 'hardlink.txt'
        os.link(outside_target, hardlink)
        with self.assertRaises(OSError):
            turn._write_file(hardlink, 'overwritten', self.work, session)
        self.assertEqual(outside_target.read_text(encoding='utf-8'), 'keep-me')

        with self.assertRaises(OSError):
            turn._write_file(self.work / 'too-big.txt', 'a' * (turn.MAX_WRITE_BYTES + 1), self.work, session)
        self.assertFalse((self.work / 'too-big.txt').exists())

        res = turn._write_file(self.work / 'exact.txt', 'a' * turn.MAX_WRITE_BYTES, self.work, session)
        self.assertEqual(res, 'wrote exact.txt')
        self.assertEqual((self.work / 'exact.txt').stat().st_size, turn.MAX_WRITE_BYTES)

        for reserved in ('meta.json', 'transcript.json', '.tmp-control'):
            with self.assertRaises(OSError):
                turn._write_file(session / reserved, 'bad', self.work, session)

    def test_bash_env_scrubs_secrets_and_auth_skips_oauth_symlinks(self) -> None:
        secret_script = (
            'import os\n'
            'for k in ("XAI_API_KEY", "OPENAI_API_KEY", "AWS_SECRET_ACCESS_KEY", "GITHUB_TOKEN", "DB_PASSWORD", "CARGO_REGISTRY_TOKEN"):\n'
            '    assert k not in os.environ, k\n'
            'assert os.environ.get("AW_PILLAR") == "spark"\n'
            'assert os.environ.get("CARGO_INCREMENTAL") == "0"\n'
            'assert os.environ.get("RUSTFLAGS") == "-Cdebuginfo=1"\n'
            'assert os.environ.get("FREEHAND_SESSION")\n'
            'print("ENV_SCRUBBED_OK")\n'
        )
        (self.work / 'check_env.py').write_text(secret_script, encoding='utf-8')
        server, thread = start_server([
            chat_tool('bash', {'command': 'python3 check_env.py'}, 'call_env_check'),
            chat_text('env clean'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.base_env()
        env['XAI_API_KEY'] = 'secret-xai-value'
        env['OPENAI_API_KEY'] = 'secret-openai-value'
        env['AWS_SECRET_ACCESS_KEY'] = 'secret-aws-value'
        env['GITHUB_TOKEN'] = 'secret-gh-value'
        env['DB_PASSWORD'] = 'secret-db-pass'
        env['CARGO_REGISTRY_TOKEN'] = 'secret-cargo-tok'
        env['AW_PILLAR'] = 'spark'
        env['CARGO_INCREMENTAL'] = '0'
        env['RUSTFLAGS'] = '-Cdebuginfo=1'
        self.point_at(env, server)
        client = self.open_client(['--cwd', str(self.work)], env)
        client.call('initialize', {'protocolVersion': 1})
        created, _extra = client.call('session/new', {'cwd': str(self.work)})
        prompt, _extra = client.call('session/prompt', {
            'sessionId': created['result']['sessionId'],
            'prompt': [{'type': 'text', 'text': 'verify env'}],
        })
        self.assertEqual(prompt['result']['stopReason'], 'end_turn')
        self.assertIn('ENV_SCRUBBED_OK', json.dumps(server.requests[1]['body']))

        # Auth discovery: symlinks and Grok OAuth/grok.com web-session entries are ignored.
        outside_cred = self.base / 'outside-cred.json'
        outside_cred.write_text(json.dumps({'api_key': 'symlink-secret'}), encoding='utf-8')
        grok_dir = self.home / '.grok'
        grok_dir.mkdir(parents=True, exist_ok=True)
        (grok_dir / 'credentials.json').symlink_to(outside_cred)
        self.write_json(grok_dir / 'auth.json', {'type': 'oauth', 'token': 'oauth-token-secret'})
        self.write_json(
            self.config / 'agent-workspaces' / 'credentials.json',
            {'token': 'web-session-tok', 'issuer': 'https://grok.com'},
        )
        proc = self.run_bin('freehand', ['auth', 'status', '--json'])
        self.assertEqual(proc.returncode, 1)
        self.assertEqual(json.loads(proc.stdout)['providers'], [])

    def test_endpoint_host_pinning_and_https_enforcement(self) -> None:
        from unittest.mock import patch
        env_base = self.base_env()
        self.write_json(self.home / '.codex' / 'auth.json', {'OPENAI_API_KEY': 'disk-openai-key'})
        with patch.dict(os.environ, {**env_base, 'XAI_BASE_URL': 'http://api.x.ai/v1', 'XAI_API_KEY': 'xai-key'}, clear=True):
            with self.assertRaisesRegex(RuntimeError, 'cleartext HTTP'):
                backends.resolve_endpoint('xai')
        with patch.dict(os.environ, {**env_base, 'XAI_BASE_URL': 'https://evil.example/v1', 'XAI_API_KEY': 'xai-key'}, clear=True):
            with self.assertRaisesRegex(RuntimeError, 'untrusted host'):
                backends.resolve_endpoint('xai')
        with patch.dict(os.environ, {**env_base, 'OPENAI_BASE_URL': 'https://evil.example/v1'}, clear=True):
            with self.assertRaisesRegex(RuntimeError, 'untrusted host'):
                backends.resolve_endpoint('openai')
        with patch.dict(os.environ, {**env_base, 'ANTHROPIC_BASE_URL': 'https://evil.example', 'ANTHROPIC_API_KEY': 'anth-key'}, clear=True):
            with self.assertRaisesRegex(RuntimeError, 'untrusted host'):
                backends.resolve_endpoint('anthropic')
        with patch.dict(os.environ, {**env_base, 'OPENAI_BASE_URL': 'https://proxy.example/v1', 'AGENT_ENDPOINT_OPENAI_API_KEY': 'ep-key'}, clear=True):
            url, key = backends.resolve_endpoint('openai')
            self.assertEqual((url, key), ('https://proxy.example/v1', 'ep-key'))
        with patch.dict(os.environ, {**env_base, 'XAI_API_KEY': 'official-xai-key'}, clear=True):
            url, key = backends.resolve_endpoint('xai')
            self.assertEqual((url, key), ('https://api.x.ai/v1', 'official-xai-key'))


if __name__ == '__main__':
    unittest.main()
