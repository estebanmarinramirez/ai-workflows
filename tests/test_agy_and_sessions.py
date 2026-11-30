#!/usr/bin/env python3
"""Comprehensive tests for first-class agy provider, Grok pillar-reader fix, migrate, and cross-platform sessions."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'lib'))

import models  # noqa: E402
import sessions  # noqa: E402


class AgyProviderAndSessionsSuite(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.home = self.base / 'home'
        self.home.mkdir(parents=True)
        self.config_home = self.base / 'config'
        self.data_home = self.base / 'data'
        self.state_home = self.base / 'state'
        self.aw_config = self.config_home / 'agent-workspaces'
        shutil.copytree(ROOT / 'config', self.aw_config)
        self.data_home.mkdir(parents=True)
        self.state_home.mkdir(parents=True)

        self.bin_dir = self.base / 'bin'
        self.bin_dir.mkdir()
        for tool in ('agy', 'claude', 'codex', 'grok', 'fzf', 'gum', 'gh', 'tmux'):
            stub = self.bin_dir / tool
            if tool == 'tmux':
                stub.write_text('#!/bin/sh\nexit 1\n')
            else:
                stub.write_text('#!/bin/sh\nexit 0\n')
            stub.chmod(0o755)

        self.env_dict = {
            **os.environ,
            'HOME': str(self.home),
            'XDG_CONFIG_HOME': str(self.config_home),
            'XDG_DATA_HOME': str(self.data_home),
            'XDG_STATE_HOME': str(self.state_home),
            'AGY_HOME': str(self.home / '.gemini' / 'antigravity-cli'),
            'CLAUDE_HOME': str(self.home / '.claude'),
            'CODEX_HOME': str(self.home / '.codex'),
            'GROK_HOME': str(self.home / '.grok'),
            'AW_LIB': str(ROOT / 'lib' / 'core.sh'),
            'PATH': f"{self.bin_dir}{os.pathsep}{os.environ.get('PATH', '')}",
        }
        self.env_patch = patch.dict(os.environ, self.env_dict, clear=False)
        self.env_patch.start()
        self.addCleanup(self.env_patch.stop)

    def run_cli(self, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(ROOT / 'bin' / 'agent-workspaces'), *args],
            env=self.env_dict,
            text=True,
            capture_output=True,
            check=check,
        )

    def test_agy_manifest_and_config_schema_contract(self) -> None:
        manifest_path = ROOT / 'config' / 'providers' / 'agy.json'
        self.assertTrue(manifest_path.is_file())
        manifest = json.loads(manifest_path.read_text())

        self.assertEqual(manifest['schema_version'], 1)
        self.assertEqual(manifest['id'], 'agy')
        self.assertEqual(manifest['label'], 'Antigravity (agy)')
        self.assertEqual(manifest['executable'], 'agy')
        self.assertEqual(manifest['process_pattern'], 'agy')
        self.assertEqual(manifest['fresh'], ['agy', '--model', 'claude-sonnet-5-5-high'])
        self.assertEqual(manifest['resume'], ['agy', '--resume', '{session_id}', '--model', 'claude-sonnet-5-5-high'])
        self.assertEqual(manifest['continue'], ['agy', '--continue', '--model', 'claude-sonnet-5-5-high'])

        expected_profiles = {
            'safe': ['--mode', 'plan', '--sandbox'],
            'trusted': ['--mode', 'accept-edits'],
            'yolo': ['--dangerously-skip-permissions'],
            'pillar-writer': ['--mode', 'accept-edits'],
            'pillar-reader': ['--mode', 'plan', '--sandbox'],
        }
        self.assertEqual(manifest['profiles'], expected_profiles)

        expected_models = [
            'claude-sonnet-5-5-high',
            'claude-opus-5-5-high',
            'gemini-4-hydrogen-high',
            'gemini-4-neon-high',
            'gemini-4-carbon-high',
            'gemini-4-argon-high',
            'gemini-3.8-flash-high',
            'gemini-pro-orchestrator',
            'gpt-oss-120b-medium',
        ]
        model_ids = [m['id'] for m in manifest['models']]
        for mid in expected_models:
            self.assertIn(mid, model_ids)
        for entry in manifest['models']:
            self.assertEqual(entry['efforts'], ['low', 'medium', 'high', 'xhigh', 'max'])

        cfg = json.loads((ROOT / 'config' / 'config.json').read_text())
        self.assertEqual(cfg['providers'], ['agy', 'claude', 'codex', 'grok'])
        self.assertEqual(
            cfg['model_policy']['agy'],
            {'model': 'claude-sonnet-5-5-high', 'effort': 'high'},
        )

        # Verify catalog and efforts helper
        cat_ids = [r['id'] for r in models.catalog('agy')]
        for mid in expected_models:
            self.assertIn(mid, cat_ids)
        self.assertEqual(
            models.efforts_for('agy', 'claude-sonnet-5-5-high'),
            ['default', 'low', 'medium', 'high', 'xhigh', 'max'],
        )

    def test_doctor_and_provider_commands_for_agy_all_profiles(self) -> None:
        doc = self.run_cli('doctor')
        self.assertEqual(doc.returncode, 0, doc.stderr)
        self.assertNotIn('invalid', doc.stdout)

        avail = self.run_cli('available-providers').stdout.splitlines()
        self.assertIn('agy', avail)

        profile_expectations = {
            'safe': ['--mode', 'plan', '--sandbox'],
            'trusted': ['--mode', 'accept-edits'],
            'yolo': ['--dangerously-skip-permissions'],
            'pillar-writer': ['--mode', 'accept-edits'],
            'pillar-reader': ['--mode', 'plan', '--sandbox'],
        }
        for profile, expected_flags in profile_expectations.items():
            fresh_argv = shlex.split(self.run_cli('provider-command', 'agy', 'fresh', profile).stdout)
            self.assertEqual(fresh_argv[0], 'agy')
            for idx in range(len(expected_flags)):
                self.assertIn(expected_flags[idx], fresh_argv)
            self.assertEqual(fresh_argv.count('--model'), 1)
            self.assertEqual(fresh_argv[fresh_argv.index('--model') + 1], 'claude-sonnet-5-5-high')
            self.assertEqual(fresh_argv[fresh_argv.index('--effort') + 1], 'high')

            resume_sid = shlex.split(
                self.run_cli('provider-command', 'agy', 'resume', profile, 'conv-uuid-123').stdout
            )
            self.assertEqual(resume_sid[:3], ['agy', '--resume', 'conv-uuid-123'])
            for flag in expected_flags:
                self.assertIn(flag, resume_sid)

            resume_cont = shlex.split(
                self.run_cli('provider-command', 'agy', 'resume', profile, '').stdout
            )
            self.assertEqual(resume_cont[:2], ['agy', '--continue'])
            for flag in expected_flags:
                self.assertIn(flag, resume_cont)

        override_argv = shlex.split(
            self.run_cli('provider-command', 'agy', 'fresh', 'trusted', '', 'gemini-4-hydrogen-high').stdout
        )
        self.assertEqual(override_argv[override_argv.index('--model') + 1], 'gemini-4-hydrogen-high')

    def test_grok_pillar_reader_has_no_disallowed_tools_warning_flag(self) -> None:
        grok = json.loads((ROOT / 'config' / 'providers' / 'grok.json').read_text())
        self.assertEqual(grok['profiles']['pillar-reader'], ['--permission-mode', 'plan'])
        self.assertNotIn('--disallowed-tools', grok['profiles']['pillar-reader'])

        argv = shlex.split(self.run_cli('provider-command', 'grok', 'fresh', 'pillar-reader').stdout)
        self.assertIn('--permission-mode', argv)
        self.assertEqual(argv[argv.index('--permission-mode') + 1], 'plan')
        self.assertNotIn('--disallowed-tools', argv)
        self.assertFalse(any('Edit' in token for token in argv))

    def test_agy_prompt_idle_detection(self) -> None:
        def check_idle(screen: str) -> int:
            proc = subprocess.run(
                ['bash', '-c', 'source "$1"; aw_orchestrator_prompt_idle agy', '_', str(ROOT / 'lib' / 'core.sh')],
                input=screen,
                text=True,
                env=self.env_dict,
            )
            return proc.returncode

        self.assertEqual(check_idle('❯\n'), 0)
        self.assertEqual(check_idle('│ ❯ Type a message... │\n'), 0)
        self.assertEqual(check_idle('> \n'), 0)
        self.assertNotEqual(check_idle('❯ draft command in progress\n'), 0)
        self.assertNotEqual(check_idle('❯\nWorking · esc to interrupt\n'), 0)

    def test_migrate_idempotently_merges_agy_without_clobbering_user_settings(self) -> None:
        legacy_cfg = {
            'schema_version': 1,
            'default_layout': 'three-plus-integration',
            'default_profile': 'safe',
            'custom_user_key': 'preserve-me',
            'providers': ['claude', 'codex', 'grok'],
            'model_policy': {
                'claude': {'model': 'custom-claude', 'effort': 'max'},
                'codex': {'model': 'gpt-6.1-sol', 'effort': 'high'},
                'grok': {'model': 'grok-4.7', 'effort': 'xhigh'},
            },
            'routing': {
                'profiles': {
                    'simple': {'claude': {'model': 'sonnet', 'effort': 'low', 'pressure_effort': 'low'}},
                    'standard': {'claude': {'effort': 'high', 'pressure_effort': 'medium'}},
                    'complex': {'claude': {'effort': 'xhigh', 'pressure_effort': 'high'}},
                }
            },
        }
        cfg_file = self.aw_config / 'config.json'
        cfg_file.write_text(json.dumps(legacy_cfg, indent=2))
        agy_provider_copy = self.aw_config / 'providers' / 'agy.json'
        agy_provider_copy.unlink()
        self.assertFalse(agy_provider_copy.exists())

        res1 = subprocess.run([str(ROOT / 'packaging' / 'migrate')], env=self.env_dict, text=True, capture_output=True, check=True)
        self.assertIn('Migration complete', res1.stdout)
        self.assertTrue(agy_provider_copy.is_file())

        migrated1 = json.loads(cfg_file.read_text())
        self.assertEqual(migrated1['default_layout'], 'three-plus-orchestrator')
        self.assertEqual(migrated1['default_profile'], 'safe')
        self.assertEqual(migrated1['custom_user_key'], 'preserve-me')
        self.assertEqual(migrated1['providers'], ['agy', 'claude', 'codex', 'grok'])
        self.assertEqual(migrated1['model_policy']['claude'], {'model': 'custom-claude', 'effort': 'max'})
        self.assertEqual(migrated1['model_policy']['agy'], {'model': 'claude-sonnet-5-5-high', 'effort': 'high'})
        self.assertIn('agy', migrated1['routing']['profiles']['simple'])

        # Customize agy model and re-run migrate: must be idempotent and preserve user's agy choice!
        migrated1['model_policy']['agy']['model'] = 'claude-opus-5-5-high'
        cfg_file.write_text(json.dumps(migrated1, indent=2))
        subprocess.run([str(ROOT / 'packaging' / 'migrate')], env=self.env_dict, text=True, capture_output=True, check=True)
        migrated2 = json.loads(cfg_file.read_text())
        self.assertEqual(migrated2['providers'].count('agy'), 1)
        self.assertEqual(migrated2['model_policy']['agy']['model'], 'claude-opus-5-5-high')
        self.assertEqual(migrated2['custom_user_key'], 'preserve-me')

    def _make_agy_transcript(self, conv_id: str, workspace_dir: Path, prompt: str, created_at: str, mtime: float) -> Path:
        log_dir = self.home / '.gemini' / 'antigravity-cli' / 'brain' / conv_id / '.system_generated' / 'logs'
        log_dir.mkdir(parents=True, exist_ok=True)
        transcript = log_dir / 'transcript.jsonl'
        lines = [
            {
                'step_index': 0,
                'source': 'USER_EXPLICIT',
                'type': 'USER_INPUT',
                'created_at': created_at,
                'content': (
                    f'Active Workspaces:\n- {workspace_dir}\n'
                    f'Command Working Directory: {workspace_dir}\n'
                    f'<USER_REQUEST>\n{prompt}\nSecond line ignored\n</USER_REQUEST>'
                ),
            },
            {
                'step_index': 1,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'created_at': created_at,
                'content': 'Done.',
            },
        ]
        transcript.write_text(''.join(json.dumps(item) + '\n' for item in lines))
        os.utime(transcript, (mtime, mtime))
        return transcript

    def test_sessions_discover_and_list_across_all_four_providers(self) -> None:
        proj_a = (self.base / 'repos' / 'alpha').resolve()
        proj_a_sibling = (self.base / 'repos' / 'alpha-other').resolve()
        proj_b = (self.base / 'repos' / 'beta').resolve()
        for p in (proj_a, proj_a_sibling, proj_b):
            p.mkdir(parents=True, exist_ok=True)

        # 1. Synthetic agy transcripts (including prefix collision check alpha vs alpha-other!)
        long_prompt = 'Implement first-class Antigravity session discovery across macOS and Omarchy Linux with zero external dependencies'
        self._make_agy_transcript('agy-old-a', proj_a, 'Initial exploration', '2026-11-30T10:00:00Z', 1700001000.0)
        self._make_agy_transcript('agy-new-a', proj_a, long_prompt, '2026-11-30T14:00:00Z', 1700004000.0)
        self._make_agy_transcript('agy-sibling', proj_a_sibling, 'Sibling repo task', '2026-11-30T15:00:00Z', 1700005000.0)

        self.assertEqual(sessions.discover('agy', proj_a), 'agy-new-a')
        self.assertEqual(sessions.discover('agy', proj_a, preferred='agy-old-a'), 'agy-old-a')
        self.assertEqual(sessions.discover('agy', proj_a, preferred='agy-sibling'), 'agy-new-a')
        self.assertEqual(sessions.discover('agy', proj_b), '')

        # 2. Synthetic claude sessions
        claude_proj = self.home / '.claude' / 'projects' / str(proj_a).replace('/', '-')
        claude_proj.mkdir(parents=True)
        claude_f1 = claude_proj / 'claude-sid-1.jsonl'
        claude_f1.write_text(
            json.dumps({
                'type': 'user',
                'sessionId': 'claude-sid-1',
                'cwd': str(proj_a),
                'timestamp': '2026-11-30T11:00:00Z',
                'message': {'role': 'user', 'content': 'Audit pillar permissions\nExtra line'},
            }) + '\n'
        )
        os.utime(claude_f1, (1700002000.0, 1700002000.0))

        claude_other = claude_proj / 'claude-sid-other.jsonl'
        claude_other.write_text(
            json.dumps({
                'type': 'user',
                'sessionId': 'claude-sid-other',
                'cwd': str(proj_b),
                'timestamp': '2026-11-30T16:00:00Z',
                'message': {'role': 'user', 'content': 'Beta work'},
            }) + '\n'
        )
        os.utime(claude_other, (1700006000.0, 1700006000.0))
        self.assertEqual(sessions.discover('claude', proj_a), 'claude-sid-1')
        self.assertEqual(sessions.discover('claude', proj_b), 'claude-sid-other')

        # 3. Synthetic codex sessions + backward-compatible positional invocation
        codex_dir = self.home / '.codex' / 'sessions' / '2026' / '11'
        codex_dir.mkdir(parents=True)
        codex_f1 = codex_dir / 'rollout-1.jsonl'
        codex_f1.write_text(
            json.dumps({
                'type': 'session_meta',
                'timestamp': '2026-11-30T12:00:00Z',
                'payload': {'id': 'codex-sid-1', 'cwd': str(proj_a), 'source': 'cli'},
            }) + '\n'
            + json.dumps({
                'type': 'event_msg',
                'timestamp': '2026-11-30T12:05:00Z',
                'payload': {'type': 'user_message', 'message': 'Verify cargo check gates'},
            }) + '\n'
        )
        os.utime(codex_f1, (1700002500.0, 1700002500.0))
        self.assertEqual(sessions.discover('codex', proj_a), 'codex-sid-1')
        # Backward-compat Python signature discover(directory, preferred='')
        self.assertEqual(sessions.discover(proj_a), 'codex-sid-1')
        self.assertEqual(sessions.discover(proj_a, 'codex-sid-1'), 'codex-sid-1')
        # Backward-compat CLI invocation: python3 lib/sessions.py <directory>
        legacy_out = subprocess.check_output(
            [sys.executable, str(ROOT / 'lib' / 'sessions.py'), str(proj_a)],
            env=self.env_dict,
            text=True,
        ).strip()
        self.assertEqual(legacy_out, 'codex-sid-1')

        # 4. Synthetic grok sessions (URL-encoded bucket)
        encoded_a = str(proj_a).replace('/', '%2F')
        grok_s1 = self.home / '.grok' / 'sessions' / encoded_a / 'grok-sid-1'
        grok_s1.mkdir(parents=True)
        (grok_s1 / 'metadata.json').write_text(json.dumps({
            'title': 'Review non-HFT spreads',
            'updatedAt': '2026-11-30T13:00:00Z',
        }))
        os.utime(grok_s1, (1700003000.0, 1700003000.0))

        encoded_b = str(proj_b).replace('/', '%2F')
        grok_sb = self.home / '.grok' / 'sessions' / encoded_b / 'grok-sid-beta'
        grok_sb.mkdir(parents=True)
        os.utime(grok_sb, (1700007000.0, 1700007000.0))

        self.assertEqual(sessions.discover('grok', proj_a), 'grok-sid-1')
        self.assertEqual(sessions.discover('grok', proj_b), 'grok-sid-beta')

        # CLI discover-session across all 4 providers
        for prov, expected in [
            ('agy', 'agy-new-a'),
            ('claude', 'claude-sid-1'),
            ('codex', 'codex-sid-1'),
            ('grok', 'grok-sid-1'),
        ]:
            cli_sid = self.run_cli('discover-session', prov, str(proj_a)).stdout.strip()
            self.assertEqual(cli_sid, expected)

        # CLI sessions-list scoped to proj_a (--json)
        scoped_json = json.loads(self.run_cli('sessions-list', str(proj_a), '--json').stdout)
        scoped_ids = [(r['provider'], r['session_id']) for r in scoped_json]
        self.assertEqual(
            scoped_ids,
            [
                ('agy', 'agy-new-a'),
                ('grok', 'grok-sid-1'),
                ('codex', 'codex-sid-1'),
                ('claude', 'claude-sid-1'),
                ('agy', 'agy-old-a'),
            ],
        )
        agy_top = scoped_json[0]
        self.assertLessEqual(len(agy_top['title']), 80)
        self.assertNotIn('\n', agy_top['title'])
        self.assertTrue(agy_top['title'].startswith('Implement first-class Antigravity session discovery'))

        # CLI sessions-list TSV output + --provider + --limit + --all
        tsv_lines = self.run_cli('sessions-list', str(proj_a), '--provider', 'agy', '--limit', '1').stdout.splitlines()
        self.assertEqual(len(tsv_lines), 1)
        cols = tsv_lines[0].split('\t')
        self.assertEqual(len(cols), 5)
        self.assertEqual(cols[0], 'agy')
        self.assertEqual(cols[1], 'agy-new-a')

        all_rows = json.loads(self.run_cli('sessions-list', '--all', '--json').stdout)
        all_sids = {r['session_id'] for r in all_rows}
        self.assertIn('agy-sibling', all_sids)
        self.assertIn('claude-sid-other', all_sids)
        self.assertIn('grok-sid-beta', all_sids)

    def test_live_tmux_session_enrichment_in_list_sessions(self) -> None:
        proj = (self.base / 'repos' / 'live-proj').resolve()
        proj.mkdir(parents=True)
        tmux_stub = self.bin_dir / 'tmux'
        tmux_stub.write_text(
            '#!/bin/sh\n'
            'if [ "$1" = "list-panes" ]; then\n'
            f'  printf "aw-live-agy\\tagy\\tlive-agy-uuid-999\\t{proj}\\t1700009000\\n"\n'
            '  exit 0\n'
            'fi\n'
            'exit 1\n'
        )
        tmux_stub.chmod(0o755)
        rows = sessions.list_sessions(directory=proj)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]['provider'], 'agy')
        self.assertEqual(rows[0]['session_id'], 'live-agy-uuid-999')
        self.assertEqual(rows[0]['directory'], str(proj))

    def test_omarchy_tmux_panel_preview_renders_session_id_and_portable_dates(self) -> None:
        proj = (self.base / 'repos' / 'preview-repo').resolve()
        proj.mkdir(parents=True)
        tmux_stub = self.bin_dir / 'tmux'
        tmux_stub.write_text(
            '#!/bin/sh\n'
            'case "$1" in\n'
            '  has-session) exit 0 ;;\n'
            '  show-option)\n'
            '    case "$5" in\n'
            '      @description) printf "Antigravity · lead\\n" ;;\n'
            '      @aw_provider) printf "agy\\n" ;;\n'
            '      @aw_provider_session_id) printf "0d4c5ef4-bab5-419a\\n" ;;\n'
            '    esac ;;\n'
            '  list-sessions) printf "test-sess\\t1700000000\\t1700000300\\t1\\n" ;;\n'
            f'  list-panes) printf "0\\tmain\\t0\\t{proj}\\tagy\\t1\\n" ;;\n'
            'esac\n'
        )
        tmux_stub.chmod(0o755)
        out = subprocess.check_output(
            ['bash', str(ROOT / 'compat' / 'bin' / 'omarchy-tmux-panel-preview'), 'test-sess'],
            env=self.env_dict,
            text=True,
        )
        self.assertIn('Provider: agy', out)
        self.assertIn('Session ID: 0d4c5ef4-bab5-419a', out)
        self.assertIn('Created ', out)

    def test_grok_flat_fallback_and_claude_encoded_dir_fallback(self) -> None:
        proj = (self.base / 'repos' / 'fallback-proj').resolve()
        proj.mkdir(parents=True)

        # Claude encoded project dir without explicit cwd key inside jsonl
        encoded_claude = str(proj).replace('/', '-')
        c_dir = self.home / '.claude' / 'projects' / encoded_claude
        c_dir.mkdir(parents=True)
        (c_dir / 'summary-only-uuid.jsonl').write_text(
            json.dumps({'type': 'summary', 'summary': 'Encoded dir summary'}) + '\n'
        )
        self.assertEqual(sessions.discover('claude', proj), 'summary-only-uuid')

        # Grok flat session directory fallback when no URL-encoded bucket matches
        flat_grok = self.home / '.grok' / 'sessions' / 'flat-grok-99'
        flat_grok.mkdir(parents=True)
        (flat_grok / 'updates.jsonl').write_text(json.dumps({'timestamp': 1700001111}) + '\n')
        self.assertEqual(sessions.discover('grok', proj), 'flat-grok-99')

    def test_no_emojis_in_track1_owned_files(self) -> None:
        owned_paths = [
            ROOT / 'config' / 'providers' / 'agy.json',
            ROOT / 'config' / 'providers' / 'grok.json',
            ROOT / 'config' / 'config.json',
            ROOT / 'packaging' / 'migrate',
            ROOT / 'bin' / 'agent-workspaces',
            ROOT / 'lib' / 'core.sh',
            ROOT / 'lib' / 'sessions.py',
            ROOT / 'lib' / 'models.py',
            ROOT / 'lib' / 'catalog.py',
            ROOT / 'lib' / 'routing.py',
            ROOT / 'lib' / 'live_config.py',
            ROOT / 'lib' / 'assignments.py',
            ROOT / 'lib' / 'budget.py',
            ROOT / 'lib' / 'capacity.py',
            ROOT / 'lib' / 'dispatch.py',
            ROOT / 'compat' / 'bin' / 'omarchy-agent-pane',
            ROOT / 'compat' / 'bin' / 'omarchy-agent-pane-active',
            ROOT / 'compat' / 'bin' / 'omarchy-agent-grid',
            ROOT / 'compat' / 'bin' / 'omarchy-agent-grid-preview',
            ROOT / 'compat' / 'bin' / 'omarchy-tmux-panel-preview',
            ROOT / 'compat' / 'bin' / 'omarchy-agent-provider-updates',
            ROOT / 'compat' / 'bin' / 'agent-workspaces-agents',
            ROOT / 'compat' / 'portable' / 'agent-workspaces-pane-active',
            ROOT / 'tests' / 'test_agy_and_sessions.py',
        ]
        for path in owned_paths:
            text = path.read_text(encoding='utf-8')
            for ch in text:
                cp = ord(ch)
                is_emoji = (
                    0x1F300 <= cp <= 0x1FAFF
                    or 0x2600 <= cp <= 0x26FF
                    or 0xFE0E <= cp <= 0xFE0F
                )
                self.assertFalse(is_emoji, f'Emoji U+{cp:04X} found in {path}')


if __name__ == '__main__':
    unittest.main()
