#!/usr/bin/env python3
"""Unit and contract tests for Hydrogen 9-pillar seams, verifier, and provider profiles."""

from __future__ import annotations

import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "lib"))
sys.path.insert(0, str(ROOT / "examples" / "verifiers"))

import hydrogen_pillar_verifier as hv


EXPECTED_PILLARS = (
    "platform",
    "research",
    "ml",
    "spark",
    "data",
    "ledger",
    "execution",
    "strategies",
    "experience",
)


class HydrogenVerifierTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.repo_config_path = ROOT / "config" / "repos" / "trading-system.json"
        self.repo_config = json.loads(self.repo_config_path.read_text())

    def test_repo_config_matches_embedded_seams_and_metadata(self) -> None:
        self.assertEqual(self.repo_config["schema_version"], 1)
        self.assertEqual(tuple(self.repo_config["pillars"]), EXPECTED_PILLARS)
        seams = self.repo_config["seams"]
        self.assertEqual(set(seams.keys()), {*EXPECTED_PILLARS, "shared"})
        self.assertEqual(seams, hv.DEFAULT_SEAMS)

        for pillar in EXPECTED_PILLARS:
            entry = seams[pillar]
            self.assertEqual(entry["branch"], f"pillar/{pillar}")
            self.assertEqual(entry["check_alias"], f"check-{pillar}")
            self.assertEqual(entry["test_alias"], f"test-{pillar}")
            self.assertTrue(entry["paths"], f"missing paths for {pillar}")
            self.assertTrue(entry["check_crates"], f"missing check_crates for {pillar}")
            self.assertTrue(entry["test_crates"], f"missing test_crates for {pillar}")

        for pillar in ("data", "execution"):
            self.assertEqual(
                seams[pillar]["mcp_servers"],
                {
                    "exchanges-rag": {
                        "path": "/Users/hyper-dev/Developer/legacy-extract/exchanges-rag"
                    }
                },
            )
        for pillar in ("research", "strategies"):
            self.assertEqual(
                seams[pillar]["mcp_servers"],
                {
                    "brain-rag": {
                        "path": "/Users/hyper-dev/Developer/legacy-extract/brain-rag"
                    }
                },
            )
        self.assertEqual(
            seams["ml"]["python_env"], "/Users/hyper-dev/Developer/ml-envs/ml-lab"
        )
        self.assertEqual(
            seams["spark"]["python_env"], "/Users/hyper-dev/Developer/ml-envs/llm-lab"
        )

    def test_seam_path_resolution_across_all_nine_pillars(self) -> None:
        seams = self.repo_config["seams"]
        cases = {
            "xtask/src/main.rs": "platform",
            "crates/platform/src/lib.rs": "platform",
            "crates/research/src/lib.rs": "research",
            "bins/trading-research/src/main.rs": "research",
            "crates/agents/front-desk/src/lib.rs": "research",
            "crates/research/src/model_projects/history_input.rs": "ml",
            "crates/inference/src/lib.rs": "ml",
            "crates/market-history-pages/src/lib.rs": "ml",
            "crates/spark/src/lib.rs": "spark",
            "bins/spark-worker/src/main.rs": "spark",
            "bins/conditions-recorder/src/main.rs": "spark",
            "crates/market-data/src/lib.rs": "data",
            "crates/databento/src/lib.rs": "data",
            "bins/lake-convert/src/main.rs": "data",
            "crates/ledger/src/lib.rs": "ledger",
            "bins/ledger-rebuild/src/main.rs": "ledger",
            "crates/gateway/src/lib.rs": "execution",
            "crates/ibkr/src/lib.rs": "execution",
            "bins/account-data-broker/src/main.rs": "execution",
            "crates/scanner/src/lib.rs": "strategies",
            "crates/engine/src/lib.rs": "strategies",
            "crates/tui/src/lib.rs": "experience",
            "bins/chart-demo/src/main.rs": "experience",
        }
        for rel_path, expected in cases.items():
            resolved = hv.match_pillar_for_path(rel_path, seams)
            self.assertEqual(resolved, expected, f"unexpected pillar for {rel_path}")

    def test_pillar_identifier_normalization(self) -> None:
        self.assertEqual(hv.normalize_pillar("spark"), "spark")
        self.assertEqual(hv.normalize_pillar("pillar/execution"), "execution")
        self.assertEqual(hv.normalize_pillar("pillar-research"), "research")
        self.assertEqual(
            hv.normalize_pillar("9746dd5f91:pillar-strategies"), "strategies"
        )
        self.assertEqual(
            hv.normalize_pillar("refs/heads/pillar/experience"), "experience"
        )
        self.assertIsNone(hv.normalize_pillar("unknown-pillar"))
        self.assertIsNone(hv.normalize_pillar(""))

    def test_execute_stage_runs_check_and_test_only_with_sccache_env(self) -> None:
        worktree = self.base / "pillars" / "spark"
        worktree.mkdir(parents=True)
        calls: list[tuple[list[str], str, dict[str, str]]] = []

        def fake_run(argv, cwd, env, capture_output, text, timeout, check):
            calls.append((list(argv), cwd, dict(env)))
            return subprocess.CompletedProcess(argv, 0, stdout="ok\n", stderr="")

        with patch.object(hv.subprocess, "run", side_effect=fake_run):
            report = hv.verify(pillar="spark", stage="execute", worktree=worktree)

        self.assertTrue(report["accepted"])
        self.assertTrue(report["valid"])
        self.assertEqual(report["exit_code"], 0)
        self.assertFalse(report["rustfmt_invoked"])
        self.assertEqual(
            [c[0] for c in calls],
            [
                ["cargo", "check-spark"],
                ["cargo", "test-spark"],
            ],
        )
        for argv, cwd, env in calls:
            self.assertEqual(cwd, str(worktree.resolve()))
            self.assertEqual(env["CARGO_INCREMENTAL"], "0")
            self.assertEqual(env["RUSTC_WRAPPER"], "/opt/homebrew/bin/sccache")
            self.assertNotIn("rustfmt", argv)
            self.assertNotIn("fmt", argv)

    def test_verify_stage_runs_xtask_and_diff_gates_and_maps_gate_failure_to_exit_1(
        self,
    ) -> None:
        worktree = self.base / "pillars" / "execution"
        worktree.mkdir(parents=True)
        recorded_argv: list[list[str]] = []

        def fake_run(argv, cwd, env, capture_output, text, timeout, check):
            recorded_argv.append(list(argv))
            return subprocess.CompletedProcess(argv, 0, stdout="clean\n", stderr="")

        with patch.object(hv.subprocess, "run", side_effect=fake_run):
            buf = io.StringIO()
            with patch("sys.stdout", buf):
                rc = hv.main(
                    [
                        "--pillar",
                        "execution",
                        "--stage",
                        "verify",
                        "--worktree",
                        str(worktree),
                    ]
                )
        self.assertEqual(rc, 0)
        payload = json.loads(buf.getvalue())
        self.assertTrue(payload["accepted"])
        self.assertTrue(payload["valid"])
        self.assertEqual(
            recorded_argv,
            [
                ["cargo", "check-execution"],
                ["cargo", "test-execution"],
                ["cargo", "xtask", "layering"],
                ["cargo", "xtask", "budgets"],
                ["git", "diff", "--check"],
            ],
        )

        # `git diff --check` exits 2 on whitespace defects; verifier must map gate
        # rejection to exit code 1 (valid=True, accepted=False) rather than infra 2.
        def failing_diff_run(argv, cwd, env, capture_output, text, timeout, check):
            if argv[:2] == ["git", "diff"]:
                return subprocess.CompletedProcess(
                    argv, 2, stdout="", stderr="trailing whitespace"
                )
            return subprocess.CompletedProcess(argv, 0, stdout="ok", stderr="")

        with patch.object(hv.subprocess, "run", side_effect=failing_diff_run):
            rejected = hv.verify(pillar="execution", stage="verify", worktree=worktree)
        self.assertFalse(rejected["accepted"])
        self.assertTrue(rejected["valid"])
        self.assertEqual(rejected["exit_code"], 1)
        self.assertEqual(rejected["failed_step"], "git-diff-check")

    def test_infrastructure_and_invalid_pillar_errors_return_exit_2(self) -> None:
        worktree = self.base / "checkout"
        worktree.mkdir()
        buf = io.StringIO()
        err = io.StringIO()
        with patch("sys.stdout", buf), patch("sys.stderr", err):
            rc = hv.main(["--pillar", "nonexistent", "--worktree", str(worktree)])
        self.assertEqual(rc, 2)
        parsed = json.loads(buf.getvalue())
        self.assertFalse(parsed["accepted"])
        self.assertFalse(parsed["valid"])
        self.assertEqual(parsed["exit_code"], 2)

        with patch.object(
            hv.subprocess, "run", side_effect=FileNotFoundError("cargo missing")
        ):
            infra = hv.verify(pillar="ledger", stage="execute", worktree=worktree)
        self.assertFalse(infra["accepted"])
        self.assertFalse(infra["valid"])
        self.assertEqual(infra["exit_code"], 2)

    def test_request_json_end_to_end_contract_with_verifier_cli(self) -> None:
        source = self.base / "hydrogen-source"
        (source / "crates" / "spark" / "src").mkdir(parents=True)
        subprocess.run(["git", "-C", str(source), "init", "--quiet"], check=True)
        subprocess.run(["git", "-C", str(source), "config", "user.name", "Test"], check=True)
        subprocess.run(["git", "-C", str(source), "config", "user.email", "t@example.com"], check=True)
        (source / "crates" / "spark" / "src" / "lib.rs").write_text(
            "pub fn state() -> u32 { 1 }\n"
        )
        subprocess.run(["git", "-C", str(source), "add", "crates/spark/src/lib.rs"], check=True)
        subprocess.run(["git", "-C", str(source), "commit", "--quiet", "-m", "baseline"], check=True)
        baseline = subprocess.check_output(
            ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
        ).strip()

        (source / "crates" / "spark" / "src" / "lib.rs").write_text(
            "pub fn state() -> u32 { 42 }\n"
        )
        subprocess.run(["git", "-C", str(source), "add", "crates/spark/src/lib.rs"], check=True)
        subprocess.run(["git", "-C", str(source), "commit", "--quiet", "-m", "candidate"], check=True)
        candidate_sha = subprocess.check_output(
            ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
        ).strip()

        fake_bin = self.base / "fake-bin"
        fake_bin.mkdir()
        cargo_log = self.base / "cargo-invocations.jsonl"
        cargo_shim = fake_bin / "cargo"
        cargo_shim.write_text(
            "#!/usr/bin/env python3\n"
            "import json, os, pathlib, sys\n"
            f"log = pathlib.Path({str(cargo_log)!r})\n"
            "entry = {\n"
            "    'argv': sys.argv[1:],\n"
            "    'incremental': os.environ.get('CARGO_INCREMENTAL'),\n"
            "    'wrapper': os.environ.get('RUSTC_WRAPPER'),\n"
            "}\n"
            "with log.open('a') as f:\n"
            "    f.write(json.dumps(entry) + '\\n')\n"
            "lib = pathlib.Path('crates/spark/src/lib.rs').read_text()\n"
            "sys.exit(0 if '42' in lib else 1)\n"
        )
        cargo_shim.chmod(0o755)

        req_file = self.base / "request.json"
        req_file.write_text(
            json.dumps(
                {
                    "worktree": str(source),
                    "baseline_commit": baseline,
                    "output_commit": candidate_sha,
                    "stage": "verify",
                }
            )
        )
        verifier_src = ROOT / "examples" / "verifiers" / "hydrogen_pillar_verifier.py"
        patched_path = f"{fake_bin}{os.pathsep}{os.environ.get('PATH', '')}"
        env = dict(os.environ, PATH=patched_path, HYDROGEN_PILLAR="spark")
        proc = subprocess.run(
            [sys.executable, str(verifier_src), str(req_file)],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)
        stdout_json = json.loads(proc.stdout)
        self.assertTrue(stdout_json["accepted"])
        self.assertTrue(stdout_json["valid"])
        self.assertEqual(stdout_json["pillar"], "spark")
        self.assertEqual(stdout_json["stage"], "verify")
        self.assertFalse(stdout_json["rustfmt_invoked"])

        invocations = [
            json.loads(line)
            for line in cargo_log.read_text().splitlines()
            if line.strip()
        ]
        self.assertEqual(
            [row["argv"] for row in invocations],
            [
                ["check-spark"],
                ["test-spark"],
                ["xtask", "layering", "--base", baseline],
                ["xtask", "budgets"],
            ],
        )
        for row in invocations:
            self.assertEqual(row["incremental"], "0")
            self.assertEqual(row["wrapper"], "/opt/homebrew/bin/sccache")

    def test_layering_anchor_drift_falls_back_to_unanchored_gate(self) -> None:
        worktree = self.base / "layering-drift"
        worktree.mkdir()
        baseline = "a" * 40
        calls: list[list[str]] = []

        def fake_run(argv, cwd, env, capture_output, text, timeout, check):
            calls.append(list(argv))
            if argv[:4] == ["cargo", "xtask", "layering", "--base"]:
                return subprocess.CompletedProcess(
                    argv,
                    1,
                    stdout="",
                    stderr="ratchet policy LAYERS changed from approved anchor\n",
                )
            return subprocess.CompletedProcess(argv, 0, stdout="ok", stderr="")

        with patch.object(hv.subprocess, "run", side_effect=fake_run):
            result = hv.verify(
                {"baseline_commit": baseline, "pillar": "platform"},
                pillar="platform",
                stage="verify",
                worktree=worktree,
            )
        self.assertTrue(result["accepted"], result)
        self.assertIn(["cargo", "xtask", "layering"], calls)
        self.assertIn(
            "xtask-layering-anchor-fallback",
            [step["name"] for step in result["steps"]],
        )

    def test_layering_anchor_drift_does_not_hide_real_violations(self) -> None:
        worktree = self.base / "layering-violation"
        worktree.mkdir()
        calls: list[list[str]] = []

        def fake_run(argv, cwd, env, capture_output, text, timeout, check):
            calls.append(list(argv))
            if argv[:3] == ["cargo", "xtask", "layering"]:
                return subprocess.CompletedProcess(
                    argv,
                    1,
                    stdout="",
                    stderr=(
                        "ratchet policy LAYERS changed from approved anchor\n"
                        "new layering violation in foo\n"
                    ),
                )
            return subprocess.CompletedProcess(argv, 0, stdout="ok", stderr="")

        with patch.object(hv.subprocess, "run", side_effect=fake_run):
            result = hv.verify(
                {"baseline_commit": "b" * 40, "pillar": "platform"},
                pillar="platform",
                stage="verify",
                worktree=worktree,
            )
        self.assertFalse(result["accepted"])
        self.assertEqual(result["failed_step"], "xtask-layering")
        self.assertNotIn(["cargo", "xtask", "layering"], calls)

    def test_provider_profiles_and_schema_contract(self) -> None:
        schema = json.loads((ROOT / "schemas" / "provider.schema.json").read_text())
        self.assertEqual(schema["properties"]["schema_version"]["const"], 1)
        profile_props = schema["properties"]["profiles"]["properties"]
        for profile_name in (
            "safe",
            "trusted",
            "yolo",
            "pillar-writer",
            "pillar-reader",
        ):
            self.assertIn(profile_name, profile_props)

        for provider_name in ("agy", "grok", "codex", "claude"):
            doc = json.loads(
                (ROOT / "config" / "providers" / f"{provider_name}.json").read_text()
            )
            self.assertEqual(doc["schema_version"], 1)
            self.assertEqual(doc["id"], provider_name)
            for req_profile in (
                "safe",
                "trusted",
                "yolo",
                "pillar-writer",
                "pillar-reader",
            ):
                self.assertIn(req_profile, doc["profiles"])
                self.assertIsInstance(doc["profiles"][req_profile], list)
                self.assertTrue(doc["profiles"][req_profile])

    def test_enforce_seam_catches_committed_diff_and_git_mv_rename_source(self) -> None:
        repo = self.base / "seam-repo"
        (repo / "crates" / "tui" / "src").mkdir(parents=True)
        (repo / "crates" / "scanner" / "src").mkdir(parents=True)
        subprocess.run(["git", "-C", str(repo), "init", "-b", "main", "--quiet"], check=True)
        subprocess.run(["git", "-C", str(repo), "config", "user.name", "Test"], check=True)
        subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@example.com"], check=True)
        (repo / "crates" / "tui" / "src" / "app.rs").write_text("pub fn ui() {}\n")
        (repo / "crates" / "scanner" / "src" / "lib.rs").write_text("pub fn scan() {}\n")
        subprocess.run(["git", "-C", str(repo), "add", "--", "crates/tui/src/app.rs", "crates/scanner/src/lib.rs"], check=True)
        subprocess.run(["git", "-C", str(repo), "commit", "--quiet", "-m", "init"], check=True)

        subprocess.run(["git", "-C", str(repo), "checkout", "-b", "pillar/strategies", "--quiet"], check=True)
        # Committed edit inside allowed strategies seam passes seam check
        (repo / "crates" / "scanner" / "src" / "lib.rs").write_text("pub fn scan() -> u8 { 1 }\n")
        subprocess.run(["git", "-C", str(repo), "add", "--", "crates/scanner/src/lib.rs"], check=True)
        subprocess.run(["git", "-C", str(repo), "commit", "--quiet", "-m", "feat(scanner): ok"], check=True)

        ok_seam = hv.check_seam_boundaries(repo, ["strategies"], self.repo_config)
        self.assertTrue(ok_seam["ok"], ok_seam)
        self.assertEqual(ok_seam["changed_files"], ["crates/scanner/src/lib.rs"])

        # Staged git mv from crates/tui/src/app.rs -> crates/scanner/src/moved.rs must catch source path
        subprocess.run(
            ["git", "-C", str(repo), "mv", "crates/tui/src/app.rs", "crates/scanner/src/moved.rs"],
            check=True,
        )
        rejected = hv.verify(
            pillar="strategies", stage="execute", worktree=repo, enforce_seam=True
        )
        self.assertFalse(rejected["accepted"])
        self.assertEqual(rejected["exit_code"], 1)
        self.assertEqual(rejected["failed_step"], "seam-boundary-check")


if __name__ == "__main__":
    unittest.main()
