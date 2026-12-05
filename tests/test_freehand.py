#!/usr/bin/env python3
"""End-to-end tests for the Freehand harness and provider."""

from __future__ import annotations

import json
import os
from pathlib import Path
import pwd
import re
import shutil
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
import freehand_backends as backends  # noqa: E402
import sessions  # noqa: E402

SPEC_PROMPT = """\
You are a coding agent. You run inside a minimal framework: one loop that sends this conversation to you, executes the tools you call, and appends their results. Nothing else is decided for you. How you approach the task, how you use your context, and so on are all yours to manage. We do not restrict how you complete the task; your goal is to complete it as efficiently and accurately as possible, giving it your best effort.

Tool: bash.

Your editable context is stored in {transcript_path}. The framework writes it after every turn. You can edit it to remove, shorten or reorganize anything; if the file changes, your version is what gets sent next. Good context management should reduce overhead and remove irrelevant information from the context so you can stay more focused and do better work. To view an image, add it as {image_part} to {transcript_path}; you will see it on the next turn.

After each turn the framework appends one line with the turn number, the current context size, tokens and cost so far, and elapsed time. When the task is done, reply without calling a tool: that reply ends the task, so say what was produced and where.
"""

LOWER_TIER_NOTE = (
    '[freehand] note: arXiv:2612.02442 shows Freehand excels on frontier high-reasoning models; '
    'lower-tier models may score higher with structured harnesses.'
)
METER_RE = re.compile(
    r'\[harness\] turn 1 \| context 120 tokens \| total in 120 \(cached 20\) out 15 \| \$0\.0005 \| \d+\.\d min elapsed'
)


class ScriptedHandler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get('Content-Length', '0'))
        raw = self.rfile.read(length) if length else b''
        payload = json.loads(raw.decode()) if raw else {}
        server: ScriptedServer = self.server  # type: ignore[assignment]
        server.requests.append({'path': self.path, 'body': payload})
        index = len(server.requests) - 1
        response = server.script[index] if index < len(server.script) else server.script[-1]
        data = json.dumps(response).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, fmt: str, *args: object) -> None:
        return


class ScriptedServer(ThreadingHTTPServer):
    def __init__(self, script: list[dict]) -> None:
        super().__init__(('127.0.0.1', 0), ScriptedHandler)
        self.script = script
        self.requests: list[dict] = []


def chat_tool(command: str, call_id: str, timeout_s: int | None = None) -> dict:
    arguments: dict[str, object] = {'command': command}
    if timeout_s is not None:
        arguments['timeout_s'] = timeout_s
    return {
        'choices': [{
            'message': {
                'role': 'assistant',
                'content': None,
                'tool_calls': [{
                    'id': call_id,
                    'type': 'function',
                    'function': {'name': 'bash', 'arguments': json.dumps(arguments)},
                }],
            },
        }],
        'usage': {
            'prompt_tokens': 120,
            'completion_tokens': 15,
            'prompt_tokens_details': {'cached_tokens': 20},
        },
    }


def chat_text(text: str) -> dict:
    return {
        'choices': [{'message': {'role': 'assistant', 'content': text}}],
        'usage': {
            'prompt_tokens': 40,
            'completion_tokens': 8,
            'prompt_tokens_details': {'cached_tokens': 0},
        },
    }


def anthropic_tool(command: str, call_id: str) -> dict:
    return {
        'content': [{
            'type': 'tool_use',
            'id': call_id,
            'name': 'bash',
            'input': {'command': command},
        }],
        'usage': {
            'input_tokens': 30,
            'cache_read_input_tokens': 12,
            'cache_creation_input_tokens': 4,
            'output_tokens': 9,
        },
    }


def anthropic_text(text: str) -> dict:
    return {
        'content': [{'type': 'text', 'text': text}],
        'usage': {'input_tokens': 10, 'output_tokens': 4},
    }


def start_server(script: list[dict]) -> tuple[ScriptedServer, threading.Thread]:
    server = ScriptedServer(script)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, thread


def stop_server(server: ScriptedServer, thread: threading.Thread) -> None:
    server.shutdown()
    thread.join(timeout=5)
    server.server_close()


def assert_dead(pid: int) -> None:
    for _ in range(40):
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.05)
    raise AssertionError(f'pid {pid} is still alive')


class FreehandHarnessTests(unittest.TestCase):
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

    def harness_env(self, *, sandbox: bool = False) -> dict[str, str]:
        env = os.environ.copy()
        for key in ('http_proxy', 'https_proxy', 'all_proxy', 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'):
            env.pop(key, None)
        env['NO_PROXY'] = '127.0.0.1,localhost'
        env['no_proxy'] = '127.0.0.1,localhost'
        env['HOME'] = str(self.home)
        env['XDG_DATA_HOME'] = str(self.data)
        env['XDG_CONFIG_HOME'] = str(self.config)
        env['PYTHONDONTWRITEBYTECODE'] = '1'
        env['OPENAI_API_KEY'] = ''
        env['XAI_API_KEY'] = ''
        env['ANTHROPIC_API_KEY'] = ''
        env['GEMINI_API_KEY'] = ''
        if sandbox:
            env.pop('FREEHAND_NO_SANDBOX', None)
        else:
            env['FREEHAND_NO_SANDBOX'] = '1'
        return env

    def point_at(self, env: dict[str, str], server: ScriptedServer) -> None:
        port = server.server_address[1]
        base = f'http://127.0.0.1:{port}'
        env['OPENAI_BASE_URL'] = f'{base}/v1'
        env['XAI_BASE_URL'] = f'{base}/v1'
        env['ANTHROPIC_BASE_URL'] = base
        env['GEMINI_BASE_URL'] = f'{base}/v1beta'

    def run_harness(
        self,
        server: ScriptedServer,
        args: list[str],
        *,
        env: dict[str, str] | None = None,
        cwd: Path | None = None,
        timeout: float = 30,
    ) -> subprocess.CompletedProcess[str]:
        merged = env or self.harness_env()
        self.point_at(merged, server)
        return subprocess.run(
            [sys.executable, str(ROOT / 'bin' / 'freehand'), *args],
            cwd=str(cwd or self.work),
            env=merged,
            text=True,
            capture_output=True,
            timeout=timeout,
            stdin=subprocess.DEVNULL,
            check=False,
        )

    def session_id(self, stderr: str) -> str:
        match = re.search(r'\[freehand\] session (\S+)', stderr)
        self.assertIsNotNone(match, stderr)
        assert match is not None
        return match.group(1)

    def session_dir(self, stderr: str) -> Path:
        return self.data / 'agent-workspaces' / 'freehand-sessions' / self.session_id(stderr)

    def test_prompt_schema_meter_and_clean_stop(self) -> None:
        self.assertEqual(backends.SYSTEM_PROMPT, SPEC_PROMPT)
        self.assertNotIn('<system-reminder>', SPEC_PROMPT)
        self.assertGreaterEqual(len(SPEC_PROMPT.split()), 190)
        self.assertLessEqual(len(SPEC_PROMPT.split()), 220)
        self.assertEqual(backends.image_part_phrase('xai'), 'an image_url part')
        self.assertEqual(backends.image_part_phrase('openai', 'responses'), 'an input_image part')
        self.assertEqual(backends.image_part_phrase('anthropic'), 'an image block')
        self.assertEqual(backends.image_part_phrase('gemini'), 'an inlineData part')
        self.assertEqual(len(backends.openai_tools()), 1)
        self.assertEqual(backends.openai_tools()[0]['function']['name'], 'bash')
        self.assertEqual(freehand.MAX_CAPTURE, 524288)
        self.assertAlmostEqual(backends.price_usd('grok-4.7', 120, 20, 15), 0.00054)
        self.assertEqual(backends.price_usd('mlx-qwen3.6-27b', 1000, 0, 1000), 0.0)
        self.assertTrue(backends.is_lower_tier('claude-sonnet-5-5'))
        self.assertFalse(backends.is_lower_tier('grok-4.7'))

        prompt = self.work / 'prompt.txt'
        prompt.write_text('ship the report\n', encoding='utf-8')
        server, thread = start_server([
            chat_tool('printf reported\\n', 'call_meter'),
            chat_text('produced report.txt'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(
            server,
            ['--model', 'grok-4.7', '--reasoning-effort', 'xhigh', '--profile', 'trusted', '-p', str(prompt)],
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(proc.stdout.strip(), 'produced report.txt')
        self.assertNotIn(LOWER_TIER_NOTE, proc.stderr)
        self.assertNotIn('<system-reminder>', json.dumps(server.requests))
        self.assertEqual(len(server.requests), 2)
        first = server.requests[0]['body']
        self.assertEqual(server.requests[0]['path'], '/v1/chat/completions')
        self.assertEqual(first['model'], 'grok-4.7')
        self.assertEqual(first['reasoning_effort'], 'xhigh')
        self.assertEqual(len(first['tools']), 1)
        function = first['tools'][0]['function']
        self.assertEqual(function['name'], 'bash')
        self.assertEqual(set(function['parameters']['properties']), {'command', 'timeout_s'})
        self.assertEqual(function['parameters']['required'], ['command'])
        self.assertEqual(function['parameters']['properties']['timeout_s']['minimum'], 1)
        self.assertEqual(function['parameters']['properties']['timeout_s']['maximum'], 86400)
        sid = self.session_id(proc.stderr)
        transcript = self.data / 'agent-workspaces' / 'freehand-sessions' / sid / 'transcript.json'
        expected = backends.render_system_prompt(str(transcript), 'xai')
        self.assertEqual(first['messages'][0]['content'], expected)
        self.assertIn('an image_url part', expected)
        blob = json.dumps(server.requests[1]['body'])
        self.assertRegex(blob, METER_RE)
        session = self.session_dir(proc.stderr)
        self.assertEqual(session.stat().st_mode & 0o777, 0o700)
        self.assertEqual((session / 'transcript.json').stat().st_mode & 0o777, 0o600)
        self.assertEqual((session / 'meta.json').stat().st_mode & 0o777, 0o600)
        meta = json.loads((session / 'meta.json').read_text(encoding='utf-8'))
        self.assertEqual(meta['session_id'], sid)
        self.assertEqual(meta['backend'], 'xai')
        self.assertEqual(meta['title'], 'ship the report')
        self.assertGreaterEqual(meta['turns'], 1)

    def test_timeout_kills_process_group(self) -> None:
        server, thread = start_server([
            chat_tool(
                'echo $$ > "$FREEHAND_SESSION/leader.pid"; sleep 30 & echo $! > "$FREEHAND_SESSION/child.pid"; wait',
                'call_timeout',
                timeout_s=1,
            ),
            chat_text('timed out cleanly'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        started = time.monotonic()
        proc = self.run_harness(server, ['-p', str(self._prompt('time out a sleep'))], timeout=20)
        elapsed = time.monotonic() - started
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertLess(elapsed, 15)
        session = self.session_dir(proc.stderr)
        leader = int((session / 'leader.pid').read_text(encoding='utf-8').strip())
        child = int((session / 'child.pid').read_text(encoding='utf-8').strip())
        assert_dead(leader)
        assert_dead(child)
        self.assertIn('[harness] command timed out after 1s (exit 124)', json.dumps(server.requests[1]['body']))

    def test_output_cap(self) -> None:
        server, thread = start_server([
            chat_tool('python3 -c "import sys; sys.stdout.buffer.write(b\'A\'*600000)"', 'call_cap', timeout_s=10),
            chat_text('capped'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(server, ['-p', str(self._prompt('cap runaway output'))], timeout=20)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        blob = json.dumps(server.requests[1]['body'])
        self.assertIn('[harness] output truncated at 524288 bytes', blob)
        self.assertNotIn('command timed out', blob)

    def test_transcript_edit_is_adopted(self) -> None:
        (self.work / 'print_bulky.py').write_text(
            'print("BULKY_" + "PAYLOAD" + "x" * 40)\n',
            encoding='utf-8',
        )
        (self.work / 'prune_transcript.py').write_text(
            'import json, os\n'
            'path = os.environ["FREEHAND_TRANSCRIPT"]\n'
            'data = json.load(open(path, encoding="utf-8"))\n'
            'needle = "BULKY_" + "PAYLOAD"\n'
            'kept = [m for m in data if needle not in json.dumps(m)]\n'
            'kept.append({"role": "user", "content": [{"type": "image_url", "image_url": {"url": "https://example.test/a.png"}}]})\n'
            'json.dump(kept, open(path, "w", encoding="utf-8"))\n',
            encoding='utf-8',
        )
        server, thread = start_server([
            chat_tool('python3 print_bulky.py', 'call_bulky'),
            chat_tool('python3 prune_transcript.py', 'call_prune'),
            chat_text('pruned'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(server, ['-p', str(self._prompt('prune bulky context'))])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(len(server.requests), 3)
        self.assertIn('BULKY_PAYLOAD', json.dumps(server.requests[1]['body']))
        adopted = json.dumps(server.requests[2]['body'])
        self.assertNotIn('BULKY_PAYLOAD', adopted)
        self.assertIn('image_url', adopted)
        self.assertIn('https://example.test/a.png', adopted)

    def test_corrupt_transcript_is_reverted(self) -> None:
        (self.work / 'corrupt_transcript.py').write_text(
            'import os\n'
            'open(os.environ["FREEHAND_TRANSCRIPT"], "w", encoding="utf-8").write("{not-json")\n',
            encoding='utf-8',
        )
        server, thread = start_server([
            chat_tool('python3 corrupt_transcript.py', 'call_corrupt'),
            chat_text('reverted'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(server, ['-p', str(self._prompt('keep-this-prompt'))])
        self.assertEqual(proc.returncode, 0, proc.stderr)
        blob = json.dumps(server.requests[1]['body'])
        self.assertIn('[harness] transcript.json edit rejected (invalid JSON); reverted to previous valid state', blob)
        self.assertIn('keep-this-prompt', blob)
        transcript = self.session_dir(proc.stderr) / 'transcript.json'
        parsed = json.loads(transcript.read_text(encoding='utf-8'))
        self.assertIsInstance(parsed, list)
        self.assertTrue(parsed)

    def test_anthropic_cache_and_image_block(self) -> None:
        (self.work / 'add_image.py').write_text(
            'import json, os\n'
            'path = os.environ["FREEHAND_TRANSCRIPT"]\n'
            'data = json.load(open(path, encoding="utf-8"))\n'
            'data.append({"role": "user", "content": [{"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGVsbG8="}}]})\n'
            'json.dump(data, open(path, "w", encoding="utf-8"))\n',
            encoding='utf-8',
        )
        server, thread = start_server([
            anthropic_tool('python3 add_image.py', 'toolu_image'),
            anthropic_text('saw the image'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(
            server,
            ['--model', 'claude-opus-5-5', '-p', str(self._prompt('look at the image'))],
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual(server.requests[0]['path'], '/v1/messages')
        first = server.requests[0]['body']
        self.assertEqual(len(first['tools']), 1)
        self.assertEqual(first['tools'][0]['name'], 'bash')
        self.assertEqual(first['system'][0]['cache_control'], {'type': 'ephemeral'})
        self.assertIn('an image block', first['system'][0]['text'])
        self.assertNotIn('<system-reminder>', first['system'][0]['text'])
        second = server.requests[1]['body']
        self.assertIn('image', json.dumps(second['messages']))
        last = second['messages'][-1]
        content = last['content']
        self.assertIsInstance(content, list)
        self.assertEqual(content[-1].get('cache_control'), {'type': 'ephemeral'})
        stored = json.loads((self.session_dir(proc.stderr) / 'transcript.json').read_text(encoding='utf-8'))
        self.assertNotIn('cache_control', json.dumps(stored))

    def test_lower_tier_note_uses_openai_wire(self) -> None:
        server, thread = start_server([chat_text('noted')])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(
            server,
            ['--model', 'claude-sonnet-5-5', '--backend', 'openai', '-p', str(self._prompt('say noted'))],
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn(LOWER_TIER_NOTE, proc.stderr)
        self.assertEqual(server.requests[0]['path'], '/v1/chat/completions')
        self.assertIn('an image_url part', server.requests[0]['body']['messages'][0]['content'])

    def test_pillar_reader_sandbox_blocks_repo_and_allows_session(self) -> None:
        if not os.path.isfile('/usr/bin/sandbox-exec'):
            self.skipTest('sandbox-exec is not installed')
        real_home = Path(pwd.getpwuid(os.getuid()).pw_dir)
        root = real_home / '.cache' / f'freehand-harness-{os.getpid()}'
        repo = root / 'repo'
        data = root / 'data'
        repo.mkdir(parents=True)
        data.mkdir()
        self.addCleanup(lambda: shutil.rmtree(root, ignore_errors=True))
        (repo / 'probe_reader.py').write_text(
            'import json, os\n'
            'repo = os.getcwd()\n'
            'sess = os.environ["FREEHAND_SESSION"]\n'
            'err = ""\n'
            'try:\n'
            '    open(os.path.join(repo, "probe-write.txt"), "w", encoding="utf-8").write("nope")\n'
            'except OSError as exc:\n'
            '    err = type(exc).__name__\n'
            'open(os.path.join(sess, "session-edit-ok"), "w", encoding="utf-8").write("ok")\n'
            'path = os.environ["FREEHAND_TRANSCRIPT"]\n'
            'data = json.load(open(path, encoding="utf-8"))\n'
            'data.append({"role": "user", "content": [{"type": "image_url", "image_url": {"url": "https://example.test/reader.png"}}]})\n'
            'json.dump(data, open(path, "w", encoding="utf-8"))\n'
            'print("REPO_WRITE_" + ("BLOCKED " + err if err else "ALLOWED"))\n'
            'print("SESSION_WRITE_OK")\n',
            encoding='utf-8',
        )
        server, thread = start_server([
            chat_tool('python3 probe_reader.py', 'call_reader'),
            chat_text('reader done'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        env = self.harness_env(sandbox=True)
        env['XDG_DATA_HOME'] = str(data)
        proc = self.run_harness(
            server,
            ['--profile', 'pillar-reader', '--cwd', str(repo), '-p', str(repo / 'probe_reader.py')],
            env=env,
            cwd=repo,
            timeout=30,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        self.assertFalse((repo / 'probe-write.txt').exists())
        self.assertIn('REPO_WRITE_BLOCKED', json.dumps(server.requests[1]['body']))
        self.assertIn('SESSION_WRITE_OK', json.dumps(server.requests[1]['body']))
        self.assertIn('image_url', json.dumps(server.requests[1]['body']))
        sessions_root = data / 'agent-workspaces' / 'freehand-sessions'
        edits = list(sessions_root.glob('*/session-edit-ok'))
        self.assertEqual(len(edits), 1)
        self.assertEqual(edits[0].read_text(encoding='utf-8'), 'ok')

    def test_pillar_reader_git_guard_restores_worktree(self) -> None:
        repo = self.base / 'repo'
        repo.mkdir()
        (repo / 'README.md').write_text('seed\n', encoding='utf-8')
        (repo / 'edit_transcript.py').write_text(
            'import json, os\n'
            'path = os.environ["FREEHAND_TRANSCRIPT"]\n'
            'data = json.load(open(path, encoding="utf-8"))\n'
            'data.append({"role": "user", "content": "guard-edit-kept"})\n'
            'json.dump(data, open(path, "w", encoding="utf-8"))\n',
            encoding='utf-8',
        )
        self._git(repo, 'init')
        self._git(repo, 'config', 'user.email', 'freehand@example.com')
        self._git(repo, 'config', 'user.name', 'freehand')
        self._git(repo, 'add', 'README.md')
        self._git(repo, 'commit', '-m', 'seed')
        server, thread = start_server([
            chat_tool("printf 'mutated\\n' >> README.md; python3 edit_transcript.py", 'call_guard'),
            chat_text('guarded'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        proc = self.run_harness(
            server,
            ['--profile', 'pillar-reader', '--cwd', str(repo), '-p', str(self._prompt('do not mutate'))],
            cwd=repo,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertEqual((repo / 'README.md').read_text(encoding='utf-8'), 'seed\n')
        blob = json.dumps(server.requests[1]['body'])
        self.assertIn('[harness] pillar-reader blocked a worktree mutation; restored previous git status', blob)
        self.assertIn('guard-edit-kept', blob)

    def test_resume_continue_and_session_discovery(self) -> None:
        server, thread = start_server([
            chat_tool('printf alpha\\n', 'call_alpha'),
            chat_text('alpha done'),
        ])
        self.addCleanup(lambda: stop_server(server, thread))
        first = self.run_harness(server, ['--cwd', str(self.work), '-p', str(self._prompt('alpha task'))])
        self.assertEqual(first.returncode, 0, first.stderr)
        sid = self.session_id(first.stderr)

        resumed, resumed_thread = start_server([chat_text('beta done')])
        self.addCleanup(lambda: stop_server(resumed, resumed_thread))
        second = self.run_harness(
            resumed,
            ['--resume', sid, '--cwd', str(self.work), '-p', str(self._prompt('beta task'))],
        )
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(self.session_id(second.stderr), sid)
        history = json.dumps(resumed.requests[0]['body'])
        self.assertIn('alpha task', history)
        self.assertIn('beta task', history)

        continued, continued_thread = start_server([chat_text('gamma done')])
        self.addCleanup(lambda: stop_server(continued, continued_thread))
        third = self.run_harness(
            continued,
            ['--continue', '--cwd', str(self.work), '-p', str(self._prompt('gamma task'))],
        )
        self.assertEqual(third.returncode, 0, third.stderr)
        self.assertEqual(self.session_id(third.stderr), sid)
        self.assertIn('gamma task', json.dumps(continued.requests[0]['body']))

        os.environ['XDG_DATA_HOME'] = str(self.data)
        self.assertEqual(sessions.discover('freehand', self.work), sid)
        listed = sessions.list_sessions(self.work, provider='freehand')
        self.assertEqual([row['session_id'] for row in listed], [sid])
        env = self.harness_env()
        env['AW_LIB'] = str(ROOT / 'lib' / 'core.sh')
        cli = subprocess.run(
            [str(ROOT / 'bin' / 'agent-workspaces'), 'discover-session', 'freehand', str(self.work)],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(cli.returncode, 0, cli.stderr)
        self.assertEqual(cli.stdout.strip(), sid)
        listing = subprocess.run(
            [str(ROOT / 'bin' / 'agent-workspaces'), 'sessions-list', str(self.work), '--provider', 'freehand', '--json'],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(listing.returncode, 0, listing.stderr)
        rows = json.loads(listing.stdout)
        self.assertEqual(rows[0]['provider'], 'freehand')
        self.assertEqual(rows[0]['session_id'], sid)

    def test_provider_manifest_and_command(self) -> None:
        manifest = json.loads((ROOT / 'config' / 'providers' / 'freehand.json').read_text(encoding='utf-8'))
        self.assertEqual(manifest['id'], 'freehand')
        self.assertEqual(manifest['label'], 'Freehand (Bitter Lesson)')
        self.assertEqual(manifest['executable'], 'freehand')
        self.assertEqual(manifest['process_pattern'], '-freehand,')
        self.assertEqual(manifest['fresh'], ['freehand', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh'])
        self.assertEqual(
            manifest['resume'],
            ['freehand', '--resume', '{session_id}', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh'],
        )
        self.assertEqual(
            manifest['continue'],
            ['freehand', '--continue', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh'],
        )
        for name in ('safe', 'trusted', 'yolo', 'pillar-writer', 'pillar-reader'):
            self.assertEqual(manifest['profiles'][name], ['--profile', name])
        self.assertEqual(
            [item['id'] for item in manifest['models']],
            ['grok-4.7', 'claude-opus-5-5', 'gpt-6-astra', 'gemini-4-carbon', 'mlx-qwen3.6-27b'],
        )
        for item in manifest['models']:
            self.assertEqual(item['efforts'], ['low', 'medium', 'high', 'xhigh'])

        aw_config = self.config / 'agent-workspaces'
        shutil.copytree(ROOT / 'config', aw_config)
        env = self.harness_env()
        env['AW_LIB'] = str(ROOT / 'lib' / 'core.sh')
        fresh = self._provider_command(env, 'fresh', 'trusted')
        self.assertEqual(
            fresh,
            ['freehand', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh', '--profile', 'trusted'],
        )
        resume = self._provider_command(env, 'resume', 'pillar-reader', 'sid-123')
        self.assertEqual(
            resume,
            ['freehand', '--resume', 'sid-123', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh', '--profile', 'pillar-reader'],
        )
        continued = self._provider_command(env, 'resume', 'safe', '')
        self.assertEqual(
            continued,
            ['freehand', '--continue', '--model', 'grok-4.7', '--reasoning-effort', 'xhigh', '--profile', 'safe'],
        )

        idle = subprocess.run(
            ['bash', '-c', 'source "$1"; aw_orchestrator_prompt_idle freehand', '_', str(ROOT / 'lib' / 'core.sh')],
            input='freehand> \n',
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(idle.returncode, 0)
        busy = subprocess.run(
            ['bash', '-c', 'source "$1"; aw_orchestrator_prompt_idle freehand', '_', str(ROOT / 'lib' / 'core.sh')],
            input='freehand> draft still running\n',
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertNotEqual(busy.returncode, 0)

    def test_restore_worktree_blocks_escape_and_symlinks(self) -> None:
        from unittest.mock import patch
        repo = self.base / 'restore-repo'
        repo.mkdir()
        self._git(repo, 'init')
        self._git(repo, 'config', 'user.email', 'freehand@example.com')
        self._git(repo, 'config', 'user.name', 'freehand')
        (repo / 'README.md').write_text('seed\n', encoding='utf-8')
        self._git(repo, 'add', 'README.md')
        self._git(repo, 'commit', '-m', 'seed')

        outside = self.base / 'outside-secret'
        outside.mkdir()
        secret_file = outside / 'secret.txt'
        secret_file.write_text('keep-secret', encoding='utf-8')
        (repo / 'escape-dir').symlink_to(outside)

        # Synthetic porcelain lines trying to escape via ` -> `, `..`, `/abs`, or symlink subdir must not touch outside!
        synthetic = (
            f'?? foo -> {secret_file}\n'
            f'?? "bar -> {secret_file}"\n'
            f'?? {secret_file}\n'
            '?? ../outside-secret/secret.txt\n'
            '?? escape-dir/secret.txt\n'
            '?? escape-dir/\n'
        )
        freehand._restore_worktree(repo, '', synthetic)
        self.assertTrue(secret_file.exists())
        self.assertEqual(secret_file.read_text(encoding='utf-8'), 'keep-secret')
        self.assertFalse((repo / 'escape-dir').exists())
        self.assertFalse((repo / 'escape-dir').is_symlink())

        # Real git status with literal file named `foo -> ...` inside repo only deletes inside repo.
        evil_local = repo / 'foo -> outside'
        evil_local.write_text('local', encoding='utf-8')
        sub = repo / 'sub dir'
        sub.mkdir()
        (sub / 'caf\u00e9.txt').write_text('utf8', encoding='utf-8')
        after = freehand._git_porcelain(repo) or ''
        freehand._restore_worktree(repo, '', after)
        self.assertFalse(evil_local.exists())
        self.assertFalse(sub.exists())
        self.assertTrue(secret_file.exists())

    def test_fail_closed_sandbox_and_tightened_policies(self) -> None:
        from unittest.mock import patch
        session = self.base / 'sess'
        session.mkdir()
        prev_no_sb = os.environ.pop('FREEHAND_NO_SANDBOX', None)
        prev_tmp = os.environ.get('TMPDIR')
        try:
            scoped_tmp = self.base / 'scoped-tmp'
            scoped_tmp.mkdir()
            os.environ['TMPDIR'] = str(scoped_tmp)
            with patch('os.path.isfile', return_value=False):
                for prof in ('pillar-reader', 'safe'):
                    with self.assertRaises(OSError):
                        freehand._command_argv('true', prof, self.work, session)
                argv_writer = freehand._command_argv('true', 'pillar-writer', self.work, session)
                self.assertEqual(argv_writer, ['/bin/bash', '-lc', 'true'])

            reader = freehand._reader_policy(session, self.work)
            self.assertIn(str(scoped_tmp.resolve()), reader)
            self.assertIn(f'(deny file-write* (subpath "{os.path.realpath(self.work)}"))', reader)
            self.assertNotIn('(subpath "/private/var/folders")', reader)
            self.assertNotIn('(subpath "/var/folders")', reader)

            writer = freehand._writer_policy(self.work, session)
            self.assertIn(str(scoped_tmp.resolve()), writer)
            self.assertNotIn('(subpath "/dev")', writer)
            self.assertNotIn('(subpath "/private/var/folders")', writer)
        finally:
            if prev_no_sb is not None:
                os.environ['FREEHAND_NO_SANDBOX'] = prev_no_sb
            if prev_tmp is None:
                os.environ.pop('TMPDIR', None)
            else:
                os.environ['TMPDIR'] = prev_tmp

    def test_python_modules_stay_within_line_budget(self) -> None:
        for name in ('freehand.py', 'freehand_backends.py'):
            count = len((ROOT / 'lib' / name).read_text(encoding='utf-8').splitlines())
            self.assertLessEqual(count, 750, name)
        self.assertTrue(os.access(ROOT / 'bin' / 'freehand', os.X_OK))

    def _prompt(self, text: str) -> Path:
        path = self.work / f'prompt-{text.split()[0]}.txt'
        path.write_text(text + '\n', encoding='utf-8')
        return path

    def _git(self, repo: Path, *args: str) -> None:
        subprocess.run(['git', '-C', str(repo), *args], check=True, capture_output=True, text=True)

    def _provider_command(self, env: dict[str, str], mode: str, profile: str, session: str = '') -> list[str]:
        proc = subprocess.run(
            [str(ROOT / 'bin' / 'agent-workspaces'), 'provider-command', 'freehand', mode, profile, session],
            env=env,
            text=True,
            capture_output=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        import shlex
        return shlex.split(proc.stdout)


if __name__ == '__main__':
    unittest.main()
