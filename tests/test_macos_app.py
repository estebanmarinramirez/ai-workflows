#!/usr/bin/env python3
"""Unit tests for the macOS Workspaces.app bundle builder."""

from __future__ import annotations

import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "compat" / "macos"))

import build_macos_app as bma  # noqa: E402


class MacosAppBuilderTests(unittest.TestCase):
    def test_build_app_bundle_produces_valid_plist_executable_and_icon(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            app = bma.build_app_bundle(Path(tmp), "1.12.0", register_ls=False)
            self.assertTrue((app / "Contents" / "Info.plist").is_file())
            exe = app / "Contents" / "MacOS" / "Workspaces"
            self.assertTrue(exe.is_file())
            self.assertTrue(exe.stat().st_mode & 0o111)

            with (app / "Contents" / "Info.plist").open("rb") as fp:
                info = plistlib.load(fp)
            self.assertEqual(info["CFBundleIdentifier"], "dev.agent-workspaces.app")
            self.assertEqual(info["CFBundleExecutable"], "Workspaces")
            self.assertTrue(info["LSUIElement"])

            if Path("/usr/bin/iconutil").is_file():
                icns = app / "Contents" / "Resources" / "AppIcon.icns"
                self.assertTrue(icns.is_file())
                self.assertGreater(icns.stat().st_size, 4096)
                self.assertEqual(info.get("CFBundleIconFile"), "AppIcon")

            if Path("/usr/bin/plutil").is_file():
                res = subprocess.run(
                    ["/usr/bin/plutil", "-lint", "-s", str(app / "Contents" / "Info.plist")],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(res.returncode, 0, res.stderr)


if __name__ == "__main__":
    unittest.main()
