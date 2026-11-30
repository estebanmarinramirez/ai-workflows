#!/usr/bin/env python3
"""Build and install the native macOS /Applications/Workspaces.app bundle.

Creates:
- Contents/Info.plist (CFBundleIdentifier dev.agent-workspaces.app)
- Contents/MacOS/Workspaces (compiled native Mach-O launcher invoking ~/.local/bin/workspaces-app-launch)
- Contents/Resources/AppIcon.icns (Retina 16..1024px 2x2 cockpit squircle icon via iconutil)
- Ad-hoc codesign + LaunchServices registration for Spotlight / Raycast / Launchpad / Dock.
"""

from __future__ import annotations

import argparse
import math
import os
import plistlib
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import zlib

BUNDLE_ID = "dev.agent-workspaces.app"
APP_NAME = "Workspaces"

LAUNCHER_C_SOURCE = r"""
#include <pwd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char *argv[]) {
    const char *home = getenv("HOME");
    if (!home || !home[0]) {
        struct passwd *pw = getpwuid(getuid());
        if (pw && pw->pw_dir) {
            home = pw->pw_dir;
            setenv("HOME", home, 1);
        }
    }
    if (!home || !home[0]) {
        fprintf(stderr, "Workspaces: cannot resolve HOME directory\n");
        return 1;
    }

    char launcher[1024];
    int written = snprintf(launcher, sizeof(launcher), "%s/.local/bin/workspaces-app-launch", home);
    if (written <= 0 || (size_t)written >= sizeof(launcher)) {
        fprintf(stderr, "Workspaces: launcher path overflow\n");
        return 1;
    }

    char *exec_argv[16];
    exec_argv[0] = launcher;
    int out_idx = 1;
    for (int i = 1; i < argc && out_idx < 15; ++i) {
        if (strncmp(argv[i], "-psn_", 5) == 0) {
            continue;
        }
        exec_argv[out_idx++] = argv[i];
    }
    exec_argv[out_idx] = NULL;
    execv(launcher, exec_argv);
    perror("Workspaces: failed to exec workspaces-app-launch");
    return 1;
}
"""


def _write_png(path: Path, width: int, height: int, rgba_rows: list[bytes]) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = b"".join(b"\x00" + row for row in rgba_rows)
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, level=6))
        + chunk(b"IEND", b"")
    )
    path.write_bytes(png)


def _sd_rounded_box(px: float, py: float, cx: float, cy: float, hw: float, hh: float, r: float) -> float:
    dx = abs(px - cx) - (hw - r)
    dy = abs(py - cy) - (hh - r)
    out_d = math.hypot(max(dx, 0.0), max(dy, 0.0))
    in_d = min(max(dx, dy), 0.0)
    return out_d + in_d - r


def _blend(dst: tuple[int, int, int, int], src: tuple[int, int, int], alpha: float) -> tuple[int, int, int, int]:
    if alpha <= 0.0:
        return dst
    if alpha >= 1.0:
        return (src[0], src[1], src[2], 255)
    inv = 1.0 - alpha
    out_a = alpha + (dst[3] / 255.0) * inv
    if out_a <= 1e-6:
        return (0, 0, 0, 0)
    r = int((src[0] * alpha + dst[0] * (dst[3] / 255.0) * inv) / out_a + 0.5)
    g = int((src[1] * alpha + dst[1] * (dst[3] / 255.0) * inv) / out_a + 0.5)
    b = int((src[2] * alpha + dst[2] * (dst[3] / 255.0) * inv) / out_a + 0.5)
    return (min(255, r), min(255, g), min(255, b), min(255, int(out_a * 255.0 + 0.5)))


def render_icon_master(size: int = 512) -> list[bytes]:
    """Render a crisp 2x2 terminal cockpit macOS squircle icon in RGBA."""
    half = size * 0.5
    pad = size * 0.095
    outer_hw = half - pad
    outer_r = size * 0.185

    # Provider quadrant accent colors: AGY cyan, Claude amber, Codex emerald, Grok violet
    quads = [
        (size * 0.335, size * 0.375, (92, 207, 230), (26, 45, 62)),
        (size * 0.665, size * 0.375, (255, 180, 84), (54, 41, 30)),
        (size * 0.335, size * 0.685, (127, 217, 98), (28, 49, 38)),
        (size * 0.665, size * 0.685, (195, 154, 201), (46, 35, 58)),
    ]
    q_hw = size * 0.142
    q_hh = size * 0.128
    q_r = size * 0.036

    rows: list[bytes] = []
    aa = 1.25
    for y in range(size):
        py = y + 0.5
        row = bytearray(size * 4)
        for x in range(size):
            px = x + 0.5
            d_outer = _sd_rounded_box(px, py, half, half, outer_hw, outer_hw, outer_r)
            if d_outer > aa:
                continue

            cov_outer = max(0.0, min(1.0, 0.5 - d_outer / (2.0 * aa)))
            # Vertical gradient slate background (#181c2e -> #0f121d)
            t_y = y / max(size - 1, 1)
            bg_r = int(24 * (1.0 - t_y) + 14 * t_y)
            bg_g = int(29 * (1.0 - t_y) + 17 * t_y)
            bg_b = int(46 * (1.0 - t_y) + 29 * t_y)
            pix: tuple[int, int, int, int] = (bg_r, bg_g, bg_b, int(cov_outer * 255.0 + 0.5))

            # Subtle inner border rim
            ring = abs(d_outer + size * 0.008) - size * 0.004
            if ring < aa:
                rim_a = max(0.0, min(1.0, 0.5 - ring / (2.0 * aa))) * 0.55 * cov_outer
                pix = _blend(pix, (112, 138, 196), rim_a)

            # Top cockpit status header pill
            d_hdr = _sd_rounded_box(px, py, half, size * 0.185, size * 0.307, size * 0.026, size * 0.013)
            if d_hdr < aa:
                hdr_a = max(0.0, min(1.0, 0.5 - d_hdr / (2.0 * aa))) * cov_outer
                pix = _blend(pix, (42, 52, 82), hdr_a)
                # Active cyan indicator bar on left of header
                d_dot = _sd_rounded_box(px, py, size * 0.245, size * 0.185, size * 0.036, size * 0.010, size * 0.005)
                if d_dot < aa:
                    dot_a = max(0.0, min(1.0, 0.5 - d_dot / (2.0 * aa))) * cov_outer
                    pix = _blend(pix, (92, 207, 230), dot_a)

            # Four 2x2 agent cockpit panes
            for qx, qy, accent, fill in quads:
                d_q = _sd_rounded_box(px, py, qx, qy, q_hw, q_hh, q_r)
                if d_q < aa:
                    qa = max(0.0, min(1.0, 0.5 - d_q / (2.0 * aa))) * cov_outer
                    pix = _blend(pix, fill, qa)
                    # Border stroke
                    q_ring = abs(d_q + size * 0.005) - size * 0.0035
                    if q_ring < aa:
                        ba = max(0.0, min(1.0, 0.5 - q_ring / (2.0 * aa))) * 0.85 * cov_outer
                        pix = _blend(pix, accent, ba)
                    # Top accent bar inside each pane
                    d_bar = _sd_rounded_box(
                        px,
                        py,
                        qx - q_hw * 0.32,
                        qy - q_hh * 0.56,
                        q_hw * 0.46,
                        size * 0.009,
                        size * 0.0045,
                    )
                    if d_bar < aa:
                        bar_a = max(0.0, min(1.0, 0.5 - d_bar / (2.0 * aa))) * cov_outer
                        pix = _blend(pix, accent, bar_a)
                    # Second muted code line inside pane
                    d_line = _sd_rounded_box(
                        px,
                        py,
                        qx - q_hw * 0.15,
                        qy + q_hh * 0.05,
                        q_hw * 0.62,
                        size * 0.007,
                        size * 0.0035,
                    )
                    if d_line < aa:
                        la = max(0.0, min(1.0, 0.5 - d_line / (2.0 * aa))) * 0.55 * cov_outer
                        pix = _blend(pix, (186, 198, 226), la)

            off = x * 4
            row[off : off + 4] = bytes(pix)
        rows.append(bytes(row))
    return rows


def _downsample_box(master: list[bytes], src_size: int, dst_size: int) -> list[bytes]:
    if dst_size == src_size:
        return master
    if dst_size > src_size:
        # Nearest/bilinear upscale for 1024 from 512
        scale = src_size / dst_size
        out: list[bytes] = []
        for dy in range(dst_size):
            sy = min(src_size - 1, int(dy * scale))
            srow = master[sy]
            drow = bytearray(dst_size * 4)
            for dx in range(dst_size):
                sx = min(src_size - 1, int(dx * scale))
                drow[dx * 4 : dx * 4 + 4] = srow[sx * 4 : sx * 4 + 4]
            out.append(bytes(drow))
        return out

    factor = src_size // dst_size
    area = factor * factor
    out = []
    for dy in range(dst_size):
        drow = bytearray(dst_size * 4)
        y0 = dy * factor
        for dx in range(dst_size):
            x0 = dx * factor
            r = g = b = a = 0
            for yy in range(y0, y0 + factor):
                srow = master[yy]
                for xx in range(x0, x0 + factor):
                    off = xx * 4
                    r += srow[off]
                    g += srow[off + 1]
                    b += srow[off + 2]
                    a += srow[off + 3]
            off_d = dx * 4
            drow[off_d] = r // area
            drow[off_d + 1] = g // area
            drow[off_d + 2] = b // area
            drow[off_d + 3] = a // area
        out.append(bytes(drow))
    return out


def build_icns(dest_icns: Path) -> bool:
    iconutil = shutil.which("iconutil") or "/usr/bin/iconutil"
    if not Path(iconutil).is_file():
        return False
    master = render_icon_master(512)
    specs = [
        ("icon_16x16.png", 16),
        ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32),
        ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128),
        ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256),
        ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512),
        ("icon_512x512@2x.png", 1024),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        iconset = Path(tmp) / "AppIcon.iconset"
        iconset.mkdir()
        cached: dict[int, list[bytes]] = {}
        for filename, px in specs:
            if px not in cached:
                cached[px] = _downsample_box(master, 512, px)
            _write_png(iconset / filename, px, px, cached[px])
        dest_icns.parent.mkdir(parents=True, exist_ok=True)
        res = subprocess.run(
            [iconutil, "-c", "icns", "-o", str(dest_icns), str(iconset)],
            capture_output=True,
            text=True,
        )
        return res.returncode == 0 and dest_icns.is_file()


def compile_launcher(dest_exec: Path) -> None:
    dest_exec.parent.mkdir(parents=True, exist_ok=True)
    clang = shutil.which("clang") or "/usr/bin/clang"
    if Path(clang).is_file():
        with tempfile.TemporaryDirectory() as tmp:
            c_path = Path(tmp) / "launcher.c"
            c_path.write_text(LAUNCHER_C_SOURCE)
            res = subprocess.run(
                [clang, "-O2", "-Wall", "-Wextra", "-o", str(dest_exec), str(c_path)],
                capture_output=True,
                text=True,
            )
            if res.returncode == 0:
                dest_exec.chmod(0o755)
                return

    # Fallback shell wrapper if clang is unavailable
    dest_exec.write_text(
        "#!/bin/bash\n"
        'exec "$HOME/.local/bin/workspaces-app-launch" "$@"\n'
    )
    dest_exec.chmod(0o755)


def build_app_bundle(output_dir: Path, version: str, register_ls: bool = True) -> Path:
    app_path = output_dir / f"{APP_NAME}.app"
    contents = app_path / "Contents"
    macos_dir = contents / "MacOS"
    resources_dir = contents / "Resources"

    if app_path.exists():
        shutil.rmtree(app_path)
    macos_dir.mkdir(parents=True)
    resources_dir.mkdir(parents=True)

    has_icon = build_icns(resources_dir / "AppIcon.icns")
    compile_launcher(macos_dir / APP_NAME)

    info: dict[str, object] = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": APP_NAME,
        "CFBundleExecutable": APP_NAME,
        "CFBundleIdentifier": BUNDLE_ID,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": APP_NAME,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "LSMinimumSystemVersion": "13.0",
        "LSUIElement": True,
        "NSHighResolutionCapable": True,
    }
    if has_icon:
        info["CFBundleIconFile"] = "AppIcon"

    with (contents / "Info.plist").open("wb") as fp:
        plistlib.dump(info, fp)

    codesign = shutil.which("codesign") or "/usr/bin/codesign"
    if Path(codesign).is_file():
        subprocess.run(
            [codesign, "--force", "--deep", "--sign", "-", str(app_path)],
            capture_output=True,
            text=True,
        )

    lsregister = Path(
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
    )
    if register_ls and lsregister.is_file():
        subprocess.run([str(lsregister), "-f", str(app_path)], capture_output=True, text=True)

    return app_path


def resolve_default_apps_dir() -> Path:
    sys_apps = Path("/Applications")
    if sys_apps.is_dir() and os.access(sys_apps, os.W_OK):
        return sys_apps
    user_apps = Path.home() / "Applications"
    user_apps.mkdir(parents=True, exist_ok=True)
    return user_apps


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output-dir",
        help="Target directory for Workspaces.app (defaults to /Applications if writable, else ~/Applications)",
    )
    parser.add_argument("--version", default="1.12.0")
    parser.add_argument("--no-register", action="store_true")
    args = parser.parse_args(argv)

    out_dir = Path(args.output_dir).expanduser() if args.output_dir else resolve_default_apps_dir()
    out_dir.mkdir(parents=True, exist_ok=True)
    app_path = build_app_bundle(out_dir, args.version, register_ls=not args.no_register)
    print(str(app_path))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
