#!/usr/bin/env python3
"""End-to-end isolated pillar feature workflow."""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import stat
import subprocess
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
AW = ROOT / "bin" / "agent-workspaces"
OPEN = ROOT / "compat" / "portable" / "workspaces-open"


def git(repo: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(repo), *args],
        check=check,
        capture_output=True,
        text=True,
    )


class FeatureWorkflowTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="aw-feature-"))
        self.repo = self.root / "sample-repo"
        self.repo.mkdir()
        self.xdg_data = self.root / "xdg-data"
        self.xdg_config = self.root / "xdg-config"
        overlay_dir = self.xdg_config / "agent-workspaces" / "repos"
        overlay_dir.mkdir(parents=True)
        (overlay_dir / "sample-repo.json").write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "pillars": ["platform", "execution"],
                    "build_env": {"CARGO_INCREMENTAL": "0"},
                    "verify_gates": [["git", "diff", "--check"]],
                    "seams": {
                        "platform": {
                            "paths": ["crates/platform/**"],
                            "check_alias": "check-platform",
                            "test_alias": "test-platform",
                        },
                        "execution": {
                            "paths": ["crates/gateway/**"],
                            "check_alias": "check-execution",
                            "test_alias": "test-execution",
                        },
                    },
                }
            )
        )
        hooks = self.root / "no-hooks"
        hooks.mkdir()
        fake_bin = self.root / "fake-bin"
        fake_bin.mkdir()
        agy = fake_bin / "agy"
        agy.write_text("#!/bin/sh\nexit 0\n")
        agy.chmod(agy.stat().st_mode | stat.S_IEXEC)
        self.env = os.environ.copy()
        self.env["XDG_DATA_HOME"] = str(self.xdg_data)
        self.env["XDG_CONFIG_HOME"] = str(self.xdg_config)
        self.env.pop("AW_DATA_HOME", None)
        self.env.pop("AW_CONFIG_HOME", None)
        self.env["AW_LIB"] = str(ROOT / "lib" / "core.sh")
        self.env["PATH"] = f"{fake_bin}{os.pathsep}{ROOT / 'bin'}{os.pathsep}{self.env.get('PATH', '')}"
        self.env["GIT_CONFIG_COUNT"] = "0"
        git_init = ["init", "--quiet", "-b", "main"]
        subprocess.run(["git", "-C", str(self.repo), *git_init], check=True, capture_output=True, text=True)
        git(self.repo, "config", "user.name", "Feature Test")
        git(self.repo, "config", "user.email", "feature-test@example.com")
        git(self.repo, "config", "commit.gpgsign", "false")
        git(self.repo, "config", "core.hooksPath", str(hooks))
        platform_file = self.repo / "crates" / "platform" / "src" / "lib.rs"
        gateway_file = self.repo / "crates" / "gateway" / "src" / "lib.rs"
        platform_file.parent.mkdir(parents=True)
        gateway_file.parent.mkdir(parents=True)
        platform_file.write_text("pub fn platform() -> u32 { 1 }\n")
        gateway_file.write_text("pub fn gateway() -> u32 { 1 }\n")
        git(self.repo, "add", "crates")
        git(self.repo, "commit", "--quiet", "-m", "base")
        self.base = git(self.repo, "rev-parse", "HEAD").stdout.strip()
        pillars = self.root / "pillars"
        git(self.repo, "worktree", "add", "-b", "pillar/platform", str(pillars / "platform"), "HEAD")
        git(self.repo, "worktree", "add", "-b", "pillar/execution", str(pillars / "execution"), "HEAD")
        dirty = pillars / "execution" / "UNTRACKED_KEEP.txt"
        dirty.write_text("do-not-touch\n")
        self.dirty_path = dirty
        self.dirty_bytes = dirty.read_bytes()
        self.execution_head = git(pillars / "execution", "rev-parse", "HEAD").stdout.strip()
        self.repo_hash = hashlib.sha256(os.path.realpath(self.repo).encode()).hexdigest()[:10]

    def tearDown(self) -> None:
        if self.repo.exists():
            listed = git(self.repo, "worktree", "list", "--porcelain", check=False).stdout
            for line in listed.splitlines():
                if line.startswith("worktree "):
                    path = Path(line.split(" ", 1)[1])
                    if path != self.repo:
                        git(self.repo, "worktree", "remove", "--force", str(path), check=False)
            git(self.repo, "worktree", "prune", check=False)
        shutil.rmtree(self.root, ignore_errors=True)
        for prefix in ("aw-feat", "aw-union", "aw-land"):
            for path in Path("/tmp").glob(f"{prefix}-{self.repo_hash}-*"):
                if path.is_dir():
                    shutil.rmtree(path, ignore_errors=True)
                elif path.exists():
                    path.unlink()

    def run_aw(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run([str(AW), *args], capture_output=True, text=True, env=self.env)

    def feature_dir(self, slug: str) -> Path:
        return (
            self.xdg_data
            / "agent-workspaces"
            / f"sample-repo-{self.repo_hash}"
            / "features"
            / slug
        )

    def assert_sibling_untouched(self) -> None:
        self.assertEqual(self.dirty_path.read_bytes(), self.dirty_bytes)
        self.assertEqual(
            git(self.dirty_path.parent, "rev-parse", "HEAD").stdout.strip(),
            self.execution_head,
        )
        porcelain = git(self.dirty_path.parent, "status", "--porcelain").stdout
        self.assertIn("UNTRACKED_KEEP.txt", porcelain)

    def commit_in_slice(self, slug: str, pillar: str, relative: str, text: str) -> str:
        slice_path = self.feature_dir(slug) / "slices" / pillar
        target = slice_path / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)
        git(slice_path, "add", relative)
        git(slice_path, "commit", "--quiet", "-m", f"{pillar} slice")
        return git(slice_path, "rev-parse", "HEAD").stdout.strip()

    def test_slug_guard_rejects_fix_chains_before_creating_worktrees(self) -> None:
        before = git(self.repo, "worktree", "list").stdout
        for slug in ("my-feat-retry", "my-feat-v2", "my-feat-repair"):
            result = self.run_aw(
                "feature",
                "start",
                str(self.repo),
                "--slug",
                slug,
                "--pillars",
                "platform",
                "--objective",
                "should not start",
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn("anti-sprawl", result.stderr)
            self.assertFalse((self.feature_dir(slug) / "feature.json").exists())
        self.assertEqual(git(self.repo, "worktree", "list").stdout, before)

    def test_isolated_slices_land_without_touching_dirty_sibling(self) -> None:
        slug = "gate-pass"
        started = self.run_aw(
            "feature",
            "start",
            str(self.repo),
            "--slug",
            slug,
            "--pillars",
            "platform,execution",
            "--objective",
            "ship both pillars",
            "--json",
        )
        self.assertEqual(started.returncode, 0, started.stderr)
        doc = json.loads(started.stdout)
        self.assertEqual(doc["status"], "active")
        self.assertEqual(doc["base_commit"], self.base)
        feature_root = self.feature_dir(slug)
        for pillar in ("platform", "execution"):
            slice_path = feature_root / "slices" / pillar
            self.assertEqual(git(slice_path, "status", "--porcelain").stdout, "")
            self.assertTrue((feature_root / "briefs" / f"{pillar}.md").is_file())
            self.assertFalse((slice_path / "briefs").exists())
        self.assert_sibling_untouched()

        opened = subprocess.run(
            [
                str(OPEN),
                str(self.repo),
                "--pillar",
                "execution",
                "--slice",
                slug,
                "--prepare-only",
                "--yes",
                "--mode",
                "solo",
                "--providers",
                "agy",
            ],
            capture_output=True,
            text=True,
            env=self.env,
        )
        self.assertEqual(opened.returncode, 0, opened.stderr)
        slice_path = str((feature_root / "slices" / "execution").resolve())
        self.assertIn(slice_path, opened.stdout)
        self.assertNotIn(str(self.dirty_path.parent.resolve()), opened.stdout.split("Worktrees:", 1)[-1])
        self.assertEqual(git(feature_root / "slices" / "execution", "status", "--porcelain").stdout, "")
        self.assert_sibling_untouched()

        platform_head = self.commit_in_slice(slug, "platform", "crates/platform/src/lib.rs", "pub fn platform() -> u32 { 2 }\n")
        execution_head = self.commit_in_slice(slug, "execution", "crates/gateway/src/lib.rs", "pub fn gateway() -> u32 { 2 }\n")
        skipped = self.run_aw(
            "feature",
            "verify",
            slug,
            "--repo",
            str(self.repo),
            "--skip-commands",
            "--json",
        )
        self.assertEqual(skipped.returncode, 0, skipped.stderr)
        skipped_doc = json.loads(skipped.stdout)
        self.assertEqual(skipped_doc["status"], "active")
        premature_land = self.run_aw("feature", "land", slug, "--repo", str(self.repo), "--json")
        self.assertNotEqual(premature_land.returncode, 0)

        verified = self.run_aw(
            "feature",
            "verify",
            slug,
            "--repo",
            str(self.repo),
            "--json",
        )
        self.assertEqual(verified.returncode, 0, verified.stderr)
        verified_doc = json.loads(verified.stdout)
        self.assertEqual(verified_doc["status"], "verified")
        self.assertTrue(verified_doc["union_verification"]["passed"])
        self.assert_sibling_untouched()

        target_dir = Path(doc["target_dir"])
        self.assertTrue(target_dir.is_dir())
        landed = self.run_aw(
            "feature",
            "land",
            slug,
            "--repo",
            str(self.repo),
            "--ff-clean-pillars",
            "--json",
        )
        self.assertEqual(landed.returncode, 0, landed.stderr)
        landed_doc = json.loads(landed.stdout)
        self.assertEqual(landed_doc["status"], "landed")
        sync = landed_doc["closeout"]["pillar_sync"]
        self.assertEqual(sync["platform"], "fast_forwarded")
        self.assertEqual(sync["execution"], "skipped_dirty")
        self.assertEqual(git(self.root / "pillars" / "platform", "rev-parse", "HEAD").stdout.strip(), platform_head)
        self.assert_sibling_untouched()
        integration = f"feature/{slug}"
        self.assertEqual(git(self.repo, "merge-base", "--is-ancestor", platform_head, integration).returncode, 0)
        self.assertEqual(git(self.repo, "merge-base", "--is-ancestor", execution_head, integration).returncode, 0)
        self.assertFalse((feature_root / "slices" / "platform").exists())
        self.assertFalse((feature_root / "slices" / "execution").exists())
        self.assertEqual(git(self.repo, "branch", "--list", "slice/*").stdout.strip(), "")
        self.assertFalse(target_dir.exists())
        stored = json.loads((feature_root / "feature.json").read_text())
        self.assertEqual(stored["status"], "landed")
        self.assertEqual(stored["closeout"]["commit"], landed_doc["landed_commit"])

    def test_seam_escape_fails_verify(self) -> None:
        slug = "seam-escape"
        started = self.run_aw(
            "feature",
            "start",
            str(self.repo),
            "--slug",
            slug,
            "--pillars",
            "platform",
            "--objective",
            "stay inside the seam",
        )
        self.assertEqual(started.returncode, 0, started.stderr)
        self.commit_in_slice(slug, "platform", "crates/tui/foo.rs", "pub fn leaked() {}\n")
        verified = self.run_aw("feature", "verify", slug, "--repo", str(self.repo), "--skip-commands", "--json")
        self.assertEqual(verified.returncode, 1)
        combined = f"{verified.stdout}\n{verified.stderr}"
        self.assertIn("seam violation", combined)
        self.assertIn("crates/tui/foo.rs", combined)
        stored = json.loads((self.feature_dir(slug) / "feature.json").read_text())
        self.assertNotEqual(stored["status"], "verified")

    def test_park_and_drop_remove_slices_and_keep_recoverable_tips(self) -> None:
        parked = "park-me"
        self.assertEqual(
            self.run_aw(
                "feature",
                "start",
                str(self.repo),
                "--slug",
                parked,
                "--pillars",
                "platform",
                "--objective",
                "park cleanly",
            ).returncode,
            0,
        )
        park = self.run_aw("feature", "park", parked, "--repo", str(self.repo), "--no-push", "--json")
        self.assertEqual(park.returncode, 0, park.stderr)
        park_doc = json.loads(park.stdout)
        self.assertEqual(park_doc["status"], "parked")
        self.assertFalse((self.feature_dir(parked) / "slices" / "platform").exists())
        self.assertEqual(git(self.repo, "branch", "--list", f"slice/platform/{parked}").stdout.strip(), "")

        dropped = "drop-me"
        self.assertEqual(
            self.run_aw(
                "feature",
                "start",
                str(self.repo),
                "--slug",
                dropped,
                "--pillars",
                "execution",
                "--objective",
                "drop with a tip",
            ).returncode,
            0,
        )
        tip = self.commit_in_slice(dropped, "execution", "crates/gateway/src/lib.rs", "pub fn gateway() -> u32 { 9 }\n")
        drop = self.run_aw("feature", "drop", dropped, "--repo", str(self.repo), "--reason", "abandoned", "--json")
        self.assertEqual(drop.returncode, 0, drop.stderr)
        drop_doc = json.loads(drop.stdout)
        self.assertEqual(drop_doc["status"], "dropped")
        self.assertEqual(drop_doc["recoverable_tips"]["execution"], tip)
        self.assertEqual(drop_doc["closeout"]["recoverable_tips"]["execution"], tip)
        self.assertFalse((self.feature_dir(dropped) / "slices" / "execution").exists())
        self.assertEqual(git(self.repo, "branch", "--list", f"slice/execution/{dropped}").stdout.strip(), "")
        self.assert_sibling_untouched()

    def test_pillar_validation_symlink_target_and_drop_containment(self) -> None:
        bad_pillar = self.run_aw(
            "feature", "start", str(self.repo),
            "--slug", "bad-pil", "--pillars", "../escape", "--objective", "reject bad pillar",
        )
        self.assertNotEqual(bad_pillar.returncode, 0)
        self.assertIn("invalid pillar", bad_pillar.stderr)

        slug = "sym-tgt"
        victim = self.root / "victim-target"
        victim.mkdir()
        (victim / "keep.txt").write_text("safe\n")
        tgt_link = Path(f"/tmp/aw-feat-{self.repo_hash}-{slug}-tgt")
        if tgt_link.exists() or tgt_link.is_symlink():
            tgt_link.unlink()
        tgt_link.symlink_to(victim)
        self.addCleanup(lambda: tgt_link.unlink(missing_ok=True))

        blocked = self.run_aw(
            "feature", "start", str(self.repo),
            "--slug", slug, "--pillars", "platform", "--objective", "reject symlink target",
        )
        self.assertNotEqual(blocked.returncode, 0)
        self.assertIn("symlink", blocked.stderr)
        self.assertEqual((victim / "keep.txt").read_text(), "safe\n")

        # Tampering slice_path in feature.json must be rejected by drop --force without touching victim.
        drop_slug = "tamper-drop"
        started = self.run_aw(
            "feature", "start", str(self.repo),
            "--slug", drop_slug, "--pillars", "platform", "--objective", "check drop guard",
        )
        self.assertEqual(started.returncode, 0, started.stderr)
        feat_file = self.feature_dir(drop_slug) / "feature.json"
        doc = json.loads(feat_file.read_text())
        doc["pillars"]["platform"]["slice_path"] = str(victim)
        feat_file.write_text(json.dumps(doc))

        tampered = self.run_aw("feature", "drop", drop_slug, "--repo", str(self.repo), "--force")
        self.assertNotEqual(tampered.returncode, 0)
        self.assertIn("refusing slice_path", tampered.stderr)
        self.assertEqual((victim / "keep.txt").read_text(), "safe\n")


if __name__ == "__main__":
    unittest.main()
