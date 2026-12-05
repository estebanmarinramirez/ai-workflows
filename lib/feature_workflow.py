#!/usr/bin/env python3
"""Isolated multi-pillar feature slices.

Repository-agnostic. Pillars, seams, build_env, and verify_gates are read from
the repo overlay. Slice worktrees never share a checkout with sibling pillars.
"""

from __future__ import annotations

import argparse
import fcntl
import fnmatch
import hashlib
import json
import os
import re
import shutil
import stat
import subprocess
import sys
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath
from typing import Any, Iterator

SLUG_RE = re.compile(r"^[a-z0-9][a-z0-9-]{1,47}$")
PILLAR_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
BAD_SUFFIXES = ("-retry", "-repair", "-v2")
SHA_RE = re.compile(r"^[0-9a-fA-F]{40}$")


class FeatureError(Exception):
    def __init__(self, message: str, payload: dict[str, Any] | None = None) -> None:
        super().__init__(message)
        self.payload = payload or {"ok": False, "error": message}


def _now() -> str:
    return datetime.now(timezone.utc).astimezone().isoformat(timespec="seconds")


def _aw_root() -> Path:
    return Path(__file__).resolve().parent.parent


def _xdg_home(env_key: str, xdg_key: str, default: Path, leaf: str) -> Path:
    raw = os.environ.get(env_key)
    if raw:
        return Path(raw)
    xdg = os.environ.get(xdg_key)
    return (Path(xdg) if xdg else default) / leaf


def data_home() -> Path:
    return _xdg_home("AW_DATA_HOME", "XDG_DATA_HOME", Path.home() / ".local" / "share", "agent-workspaces")


def config_home() -> Path:
    return _xdg_home("AW_CONFIG_HOME", "XDG_CONFIG_HOME", Path.home() / ".config", "agent-workspaces")


def _git(repo: Path, args: list[str], *, check: bool = False) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(["git", "-C", str(repo), *args], check=False, capture_output=True, text=True)
    if check and proc.returncode != 0:
        raise FeatureError((proc.stderr or proc.stdout).strip() or f"git {' '.join(args)} failed")
    return proc


def _out(repo: Path, args: list[str]) -> str:
    return _git(repo, args, check=True).stdout.strip()


def primary_repository(target: Path) -> Path:
    try:
        top = Path(_out(target, ["rev-parse", "--show-toplevel"]))
    except FeatureError as exc:
        raise FeatureError(f"not a Git repository: {target}") from exc
    common = Path(_out(top, ["rev-parse", "--git-common-dir"]))
    if not common.is_absolute():
        common = top / common
    common = Path(os.path.realpath(common))
    repo = common.parent if common.name == ".git" else top
    return Path(os.path.realpath(repo))


def repo_hash_of(repo: Path) -> str:
    return hashlib.sha256(os.path.realpath(repo).encode()).hexdigest()[:10]


def load_overlay(repo_name: str) -> dict[str, Any]:
    for path in (config_home() / "repos" / f"{repo_name}.json", _aw_root() / "config" / "repos" / f"{repo_name}.json"):
        if path.is_file():
            doc = json.loads(path.read_text())
            if not isinstance(doc, dict):
                raise FeatureError(f"repo overlay must be a JSON object: {path}")
            return doc
    return {}


def _glob_to_regex(pattern: str) -> re.Pattern[str]:
    norm, parts, i = pattern.strip("/"), ["^"], 0
    while i < len(norm):
        if norm.startswith("/**/", i):
            parts.append("(?:/.+)?/")
            i += 4
        elif norm.startswith("**", i):
            parts.append("(?:.+/)?") if i == 0 and norm[2:3] == "/" else parts.append(".*")
            i += 3 if i == 0 and norm[2:3] == "/" else 2
        elif norm[i] == "*":
            parts.append("[^/]*")
            i += 1
        elif norm[i] == "?":
            parts.append("[^/]")
            i += 1
        else:
            parts.append(re.escape(norm[i]))
            i += 1
    return re.compile("".join(parts) + "$")


def path_matches_glob(rel_path: str, pattern: str) -> bool:
    clean = PurePosixPath(rel_path.strip("/")).as_posix()
    if clean in ("", "."):
        return False
    return bool(_glob_to_regex(pattern).match(clean) or fnmatch.fnmatchcase(clean, pattern))


def _matches_any(rel_path: str, patterns: list[str]) -> bool:
    return any(path_matches_glob(rel_path, pat) for pat in patterns)


def validate_slug(slug: str) -> None:
    if not SLUG_RE.match(slug):
        raise FeatureError(f"invalid slug {slug!r}; expected ^[a-z0-9][a-z0-9-]{{1,47}}$")
    if slug.endswith(BAD_SUFFIXES):
        raise FeatureError(f"rejected slug {slug!r}; anti-sprawl rule forbids suffixes -retry, -repair, and -v2")


def _feature_dir(repo: Path, slug: str) -> Path:
    return data_home() / f"{repo.name}-{repo_hash_of(repo)}" / "features" / slug


def _load_doc(path: Path) -> dict[str, Any]:
    doc = json.loads(path.read_text())
    if not isinstance(doc, dict):
        raise FeatureError(f"invalid feature document: {path}")
    return doc


@contextmanager
def _locked(path: Path) -> Iterator[dict[str, Any]]:
    path.parent.mkdir(parents=True, exist_ok=True)
    with (path.parent / "feature.lock").open("a+") as handle:
        fcntl.flock(handle.fileno(), fcntl.LOCK_EX)
        try:
            doc = _load_doc(path) if path.is_file() else {}
            yield doc
            doc["updated_at"] = _now()
            tmp = path.with_suffix(".json.tmp")
            tmp.write_text(json.dumps(doc, indent=2) + "\n")
            os.replace(tmp, path)
        finally:
            fcntl.flock(handle.fileno(), fcntl.LOCK_UN)


def _resolve_base(repo: Path, base: str | None) -> str:
    if base:
        sha = _out(repo, ["rev-parse", "--verify", f"{base}^{{commit}}"])
    else:
        probe = _git(repo, ["rev-parse", "--verify", "--quiet", "refs/remotes/origin/main"])
        sha = probe.stdout.strip() if probe.returncode == 0 and probe.stdout.strip() else _out(repo, ["rev-parse", "HEAD"])
    if not SHA_RE.match(sha):
        raise FeatureError(f"base did not resolve to a commit: {sha}")
    return sha


def _validate_pillars(repo: Path, overlay: dict[str, Any], pillars: list[str]) -> None:
    if not pillars or len(pillars) != len(set(pillars)):
        raise FeatureError("at least one unique pillar is required")
    bad = [name for name in pillars if not PILLAR_RE.fullmatch(name)]
    if bad:
        raise FeatureError(f"invalid pillar name(s): {', '.join(bad)}; expected ^[a-z0-9][a-z0-9_-]*$")
    seams = overlay.get("seams") if isinstance(overlay.get("seams"), dict) else {}
    missing = [name for name in pillars if name not in seams and not (repo.parent / "pillars" / name).is_dir()]
    if missing:
        raise FeatureError("unknown pillar(s) " + ", ".join(missing) + "; expected overlay seams or sibling pillars")


def _ensure_safe_target_dir(target: Path) -> None:
    if target.is_symlink():
        raise FeatureError(f"refusing symlink target directory: {target}")
    try:
        os.mkdir(target, 0o700)
    except FileExistsError:
        if target.is_symlink():
            raise FeatureError(f"refusing symlink target directory: {target}")
    flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0)
    try:
        fd = os.open(target, flags)
    except OSError as exc:
        raise FeatureError(f"refusing unsafe target directory {target}: {exc}") from exc
    try:
        st = os.fstat(fd)
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid():
            raise FeatureError(f"unsafe target directory ownership or type: {target}")
    finally:
        os.close(fd)


def _assert_slice_contained(raw_slice: str, slices_dir: Path) -> Path:
    if not raw_slice.strip():
        raise FeatureError("refusing empty slice_path")
    slice_path = Path(raw_slice)
    if slice_path.is_symlink():
        raise FeatureError(f"refusing symlink slice_path: {slice_path}")
    slices_real = slices_dir.resolve()
    if slice_path.parent.resolve() != slices_real or not PILLAR_RE.fullmatch(slice_path.name):
        raise FeatureError(f"refusing slice_path outside {slices_real}: {slice_path}")
    if slice_path.exists():
        slice_real = slice_path.resolve()
        if slice_real.parent != slices_real or slice_real == slices_real:
            raise FeatureError(f"refusing escaped slice_path: {slice_path}")
    return slice_path


def _lines(repo: Path, args: list[str]) -> list[str]:
    proc = _git(repo, args)
    if proc.returncode != 0:
        return []
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def _porcelain(path: Path) -> list[str]:
    return _lines(path, ["status", "--porcelain"]) if path.is_dir() else []


def _head(path: Path) -> str:
    proc = _git(path, ["rev-parse", "HEAD"]) if path.is_dir() else None
    return proc.stdout.strip() if proc and proc.returncode == 0 else ""


def _live_rows(doc: dict[str, Any]) -> list[dict[str, Any]]:
    repo, base = Path(doc["repository"]), str(doc.get("base_commit") or "")
    pillars = doc.get("pillars") or {}
    items = pillars.items() if isinstance(pillars, dict) else []
    rows = []
    for name, meta in items:
        path = Path(str(meta.get("slice_path") or ""))
        exists = path.is_dir()
        changed = _lines(path, ["diff", "--name-only", f"{base}..HEAD"]) if exists else []
        ahead = _lines(path, ["rev-list", "--count", f"{base}..HEAD"]) if exists else []
        dirty = _porcelain(path) if exists else []
        rows.append({
            **meta, "pillar": name, "slice_exists": exists, "head_commit": _head(path) if exists else "",
            "commit_count": int(ahead[0]) if ahead and ahead[0].isdigit() else 0,
            "dirty_count": len(dirty), "changed_files": changed, "uncommitted": dirty,
        })
    return rows


def _enrich(doc: dict[str, Any]) -> dict[str, Any]:
    out = dict(doc)
    out["pillars_live"] = _live_rows(doc)
    out["dirty_count"] = sum(item["dirty_count"] for item in out["pillars_live"])
    return out


def _open_feature(slug: str, repo_arg: str | None) -> tuple[Path, dict[str, Any]]:
    repo = primary_repository(Path(repo_arg or os.getcwd()))
    path = _feature_dir(repo, slug) / "feature.json"
    if not path.is_file():
        raise FeatureError(f"feature not found: {slug}")
    return path, _load_doc(path)


def _write_brief(path: Path, fields: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    body = ["# Feature slice brief", ""]
    for key in ("slug", "pillar", "branch", "slice_path", "base_commit", "check_alias", "test_alias", "target_dir", "objective"):
        body.append(f"- {key}: {fields[key]}")
    body.append("- allowed_paths:")
    body.extend(f"  - {item}" for item in fields["allowed_paths"])
    path.write_text("\n".join(body) + "\n")


def _rollback(repo: Path, created: list[tuple[str, Path]], root: Path) -> None:
    for branch, path in created:
        _git(repo, ["worktree", "remove", "--force", str(path)])
        if path.exists():
            shutil.rmtree(path, ignore_errors=True)
        _git(repo, ["branch", "-D", branch])
    _git(repo, ["worktree", "prune"])
    shutil.rmtree(root, ignore_errors=True)


def cmd_start(args: argparse.Namespace) -> dict[str, Any]:
    validate_slug(args.slug)
    repo = primary_repository(Path(args.repo or os.getcwd()))
    overlay = load_overlay(repo.name)
    pillars = [part.strip() for part in args.pillars.split(",") if part.strip()]
    _validate_pillars(repo, overlay, pillars)
    base = _resolve_base(repo, args.base)
    root = _feature_dir(repo, args.slug)
    if (root / "feature.json").exists():
        raise FeatureError(f"feature already exists: {args.slug}")
    target = f"/tmp/aw-feat-{repo_hash_of(repo)}-{args.slug}-tgt"
    created: list[tuple[str, Path]] = []
    pillar_docs: dict[str, Any] = {}
    try:
        (root / "slices").mkdir(parents=True, exist_ok=True)
        (root / "briefs").mkdir(exist_ok=True)
        seams = overlay.get("seams") if isinstance(overlay.get("seams"), dict) else {}
        for pillar in pillars:
            seam = seams.get(pillar) if isinstance(seams.get(pillar), dict) else {}
            branch, slice_path = f"slice/{pillar}/{args.slug}", root / "slices" / pillar
            brief, allowed = root / "briefs" / f"{pillar}.md", list(seam.get("paths") or ["**"])
            _git(repo, ["worktree", "add", "-b", branch, str(slice_path), base], check=True)
            created.append((branch, slice_path))
            meta = {
                "branch": branch, "slice_path": str(slice_path), "brief_path": str(brief),
                "allowed_paths": allowed, "base_commit": base,
                "check_alias": seam.get("check_alias") or f"check-{pillar}",
                "test_alias": seam.get("test_alias") or f"test-{pillar}",
                "check_crates": list(seam.get("check_crates") or []),
                "test_crates": list(seam.get("test_crates") or []),
            }
            _write_brief(brief, {"slug": args.slug, "pillar": pillar, "target_dir": target, "objective": args.objective, **meta})
            pillar_docs[pillar] = meta
        _ensure_safe_target_dir(Path(target))
        doc = {
            "schema_version": 1, "slug": args.slug, "repo_name": repo.name, "repository": str(repo),
            "repo_hash": repo_hash_of(repo), "base_commit": base, "objective": args.objective,
            "spec_path": str(Path(args.spec).resolve()) if args.spec else None, "status": "active",
            "target_dir": target, "created_at": _now(), "updated_at": _now(), "pillars": pillar_docs,
            "union_verification": None, "closeout": None,
        }
        with _locked(root / "feature.json") as current:
            current.clear()
            current.update(doc)
        return doc
    except Exception:
        _rollback(repo, created, root)
        raise


def cmd_list(args: argparse.Namespace) -> list[dict[str, Any]]:
    repo = primary_repository(Path(args.repo)) if args.repo and not args.all else None
    folder = _feature_dir(repo, "x").parent if repo is not None else data_home()
    pattern = "*/feature.json" if repo is not None else "*/features/*/feature.json"
    paths = sorted(folder.glob(pattern))
    rows = []
    for path in paths:
        try:
            rows.append(_enrich(_load_doc(path)))
        except (OSError, json.JSONDecodeError, KeyError, FeatureError):
            continue
    return rows


def _conflicts(rows: list[dict[str, Any]]) -> dict[str, Any]:
    violations, owners = [], {}
    for item in rows:
        bad = [rel for rel in item["changed_files"] if not _matches_any(rel, list(item.get("allowed_paths") or []))]
        if bad:
            violations.append({"pillar": item["pillar"], "paths": bad})
        owners[item["pillar"]] = list(item["changed_files"])
    names, collisions = list(owners), []
    for i, left in enumerate(names):
        for right in names[i + 1:]:
            shared = sorted(set(owners[left]) & set(owners[right]))
            if shared:
                collisions.append({"pillars": [left, right], "paths": shared})
    dirty = [{"pillar": item["pillar"], "uncommitted": item["uncommitted"]} for item in rows if item["uncommitted"]]
    return {"seam_violations": violations, "collisions": collisions, "dirty": dirty}


def cmd_status(args: argparse.Namespace) -> dict[str, Any]:
    _path, doc = _open_feature(args.slug, args.repo)
    live = _enrich(doc)
    live.update(_conflicts(live["pillars_live"]))
    live["ok"] = not live["seam_violations"] and not live["collisions"] and not live["dirty"]
    return live


def _build_env(overlay: dict[str, Any], target: str) -> dict[str, str]:
    env = dict(os.environ)
    for key, value in (overlay.get("build_env") or {}).items():
        if key == "RUSTC_WRAPPER":
            usable = value and os.path.isfile(str(value)) and os.access(str(value), os.X_OK)
            if os.environ.get("AW_DISABLE_RUSTC_WRAPPER") or not usable:
                env.pop("RUSTC_WRAPPER", None)
            else:
                env[key] = str(value)
        else:
            env[str(key)] = str(value)
    env["CARGO_TARGET_DIR"] = target
    env["GIT_OPTIONAL_LOCKS"] = "0"
    return env


def _raise_nofile() -> None:
    try:
        import resource
        soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
        cap = 65536 if hard == resource.RLIM_INFINITY else min(hard, 65536)
        if soft < cap:
            resource.setrlimit(resource.RLIMIT_NOFILE, (cap, hard))
    except (ImportError, OSError, ValueError):
        pass


def _run_cmd(argv: list[str], cwd: Path, env: dict[str, str]) -> dict[str, Any]:
    _raise_nofile()
    try:
        proc = subprocess.run(argv, cwd=str(cwd), env=env, capture_output=True, text=True, check=False)
        code, err = proc.returncode, proc.stderr[-4000:]
        out = proc.stdout[-4000:]
    except OSError as exc:
        code, out, err = 127, "", str(exc)
    return {"argv": argv, "exit_code": code, "stdout_tail": out, "stderr_tail": err}


def _record_failure(label: str, report: dict[str, Any]) -> str:
    bits = []
    if report["dirty"]:
        bits.append("uncommitted files")
    if report["seam_violations"]:
        shown = ", ".join(f"{row['pillar']}: {', '.join(row['paths'])}" for row in report["seam_violations"])
        bits.append(f"seam violation: {shown}")
    if report["collisions"]:
        bits.append(f"cross-pillar collisions: {report['collisions']}")
    return "; ".join(bits) or label


def _npm_argv(changed: list[str], cwd: Path) -> list[list[str]]:
    gates = []
    for folder in ("infra/cloudflare-account", "infra/cloudflare-beta"):
        hit = any(path_matches_glob(rel, f"{folder}/**") or rel == folder for rel in changed)
        if hit and (cwd / folder / "package.json").is_file():
            gates.append(["npm", "--prefix", folder, "test"])
    return gates


def _run_union(repo: Path, doc: dict[str, Any], rows: list[dict[str, Any]], overlay: dict[str, Any], env: dict[str, str]) -> dict[str, Any]:
    union = Path(f"/tmp/aw-union-{doc['repo_hash']}-{doc['slug']}-{os.getpid()}")
    if union.is_symlink():
        raise FeatureError(f"refusing symlink union path: {union}")
    shutil.rmtree(union, ignore_errors=True)
    commands: list[dict[str, Any]] = []
    passed = True
    try:
        add = _git(repo, ["worktree", "add", "--detach", str(union), doc["base_commit"]])
        if add.returncode != 0:
            return {"passed": False, "commands": [], "error": add.stderr.strip()}
        for item in rows:
            merge = _git(union, ["merge", "--no-ff", "--no-edit", item["branch"]])
            commands.append({"argv": ["git", "merge", "--no-ff", "--no-edit", item["branch"]], "exit_code": merge.returncode, "stderr_tail": merge.stderr[-2000:]})
            passed = passed and merge.returncode == 0
            if not passed:
                break
        for gate in (overlay.get("verify_gates") or []) if passed else []:
            if isinstance(gate, list) and gate:
                result = _run_cmd([str(part) for part in gate], union, env)
                commands.append(result)
                passed = passed and result["exit_code"] == 0
                if not passed:
                    break
    finally:
        _git(repo, ["worktree", "remove", "--force", str(union)])
        shutil.rmtree(union, ignore_errors=True)
        _git(repo, ["worktree", "prune"])
    return {"passed": passed, "commands": commands}


def cmd_verify(args: argparse.Namespace) -> dict[str, Any]:
    state_path, doc = _open_feature(args.slug, args.repo)
    stage = args.stage or "verify"
    if stage not in ("execute", "verify"):
        raise FeatureError("invalid --stage; expected execute or verify")
    rows = _live_rows(doc)
    report = _conflicts(rows)
    problems = bool(report["dirty"] or report["seam_violations"] or report["collisions"])
    commands_ok, pillar_results, union_result = True, [], None
    if not problems and not args.skip_commands:
        env = _build_env(load_overlay(doc["repo_name"]), str(doc["target_dir"]))
        _ensure_safe_target_dir(Path(str(doc["target_dir"])))
        for item in rows:
            cwd, ran = Path(item["slice_path"]), []
            planned = [["cargo", str(item["check_alias"])], ["cargo", str(item["test_alias"])]] if (cwd / "Cargo.toml").is_file() else []
            planned.extend(_npm_argv(item["changed_files"], cwd))
            for argv in planned:
                result = _run_cmd(argv, cwd, env)
                if result["exit_code"] != 0 and len(argv) == 2 and argv[0] == "cargo" and (
                    "no such command:" in result["stderr_tail"] or "known profiles:" in result["stderr_tail"]
                ):
                    is_check = argv[1] == str(item.get("check_alias"))
                    crates = list(item.get("check_crates" if is_check else "test_crates") or [])
                    if crates:
                        crate_flags = [part for c in crates for part in ("-p", str(c))]
                        if is_check:
                            fb = ["cargo", "check", "--profile", "agent-check", *crate_flags]
                        elif "known profiles:" in result["stderr_tail"] and shutil.which("cargo-nextest"):
                            fb = ["cargo", "nextest", "run", "--cargo-profile", "ci-test", *crate_flags]
                        else:
                            fb = ["cargo", "test", "--profile", "ci-test", *crate_flags]
                        result = _run_cmd(fb, cwd, env)
                ran.append(result)
                commands_ok = commands_ok and result["exit_code"] == 0
                if not commands_ok:
                    break
            pillar_results.append({"pillar": item["pillar"], "commands": ran, "passed": commands_ok})
            if not commands_ok:
                break
        if commands_ok and stage == "verify":
            union_result = _run_union(Path(doc["repository"]), doc, rows, load_overlay(doc["repo_name"]), env)
            commands_ok = bool(union_result.get("passed"))
    elif stage == "verify":
        union_result = {"passed": not problems, "skipped_commands": True, "commands": []}
    verified = (
        stage == "verify"
        and not args.skip_commands
        and not problems
        and commands_ok
        and bool(union_result and union_result.get("passed"))
    )
    verification = {
        "passed": verified, "stage": stage, "skipped_commands": bool(args.skip_commands),
        "slice_heads": {item["pillar"]: item["head_commit"] for item in rows},
        "pillars": pillar_results, "union": union_result, **report, "verified_at": _now(),
    }
    with _locked(state_path) as current:
        current["union_verification"] = verification
        if verified:
            current["status"] = "verified"
        elif current.get("status") == "verified":
            current["status"] = "active"
        stored = dict(current)
    payload = _enrich(stored)
    payload["ok"] = verified if (stage == "verify" and not args.skip_commands) else (not problems and commands_ok)
    payload["union_verification"] = verification
    if not payload["ok"]:
        payload["error"] = _record_failure("verification commands failed", report) if problems else "verification commands failed"
        raise FeatureError(str(payload["error"]), payload)
    return payload


def _ancestor(repo: Path, older: str, newer: str) -> bool:
    return bool(older and newer and _git(repo, ["merge-base", "--is-ancestor", older, newer]).returncode == 0)


def _remove_worktree(repo: Path, path: Path, *, force: bool, slices_dir: Path | None = None) -> None:
    if slices_dir is not None:
        path = _assert_slice_contained(str(path), slices_dir)
    if path.is_symlink():
        raise FeatureError(f"refusing symlink slice_path: {path}")
    if not path.exists():
        return
    args = ["worktree", "remove", str(path)]
    if force:
        args.insert(2, "--force")
    proc = _git(repo, args)
    if proc.returncode != 0:
        if not force:
            raise FeatureError(proc.stderr.strip() or f"failed to remove worktree {path}")
        shutil.rmtree(path, ignore_errors=True)


def _close_slices(repo: Path, doc: dict[str, Any], *, force: bool, slices_dir: Path | None = None) -> None:
    expected_slices = slices_dir if slices_dir is not None else (_feature_dir(repo, str(doc["slug"])) / "slices")
    for meta in (doc.get("pillars") or {}).values():
        raw_slice = str(meta.get("slice_path") or "")
        safe_slice = _assert_slice_contained(raw_slice, expected_slices)
        _remove_worktree(repo, safe_slice, force=force, slices_dir=expected_slices)
        if meta.get("branch"):
            _git(repo, ["branch", "-D", str(meta["branch"])])
    if doc.get("target_dir"):
        target_path = Path(str(doc["target_dir"]))
        expected_target = Path(f"/tmp/aw-feat-{doc['repo_hash']}-{doc['slug']}-tgt")
        if target_path.is_symlink():
            raise FeatureError(f"refusing symlink target directory: {target_path}")
        if target_path.exists():
            if target_path.resolve() != expected_target.resolve():
                raise FeatureError(f"refusing target directory outside expected path: {target_path}")
            shutil.rmtree(target_path, ignore_errors=True)
    _git(repo, ["worktree", "prune"])


def _finish(path: Path, status: str, closeout: dict[str, Any], extra: dict[str, Any] | None = None) -> dict[str, Any]:
    with _locked(path) as current:
        current["status"] = status
        current["closeout"] = closeout
        if extra:
            current.update(extra)
        stored = dict(current)
    stored["ok"] = True
    return stored


def _merge_landed(repo: Path, doc: dict[str, Any], branch: str) -> str:
    land = Path(f"/tmp/aw-land-{doc['repo_hash']}-{doc['slug']}-{os.getpid()}")
    if land.is_symlink():
        raise FeatureError(f"refusing symlink land path: {land}")
    refs = [f"slice/{name}/{doc['slug']}" for name in (doc.get("pillars") or {})]
    try:
        _git(repo, ["worktree", "add", "--detach", str(land), doc["base_commit"]], check=True)
        if len(refs) == 1:
            _git(land, ["merge", "--ff-only", refs[0]], check=True)
        else:
            for ref in refs:
                _git(land, ["merge", "--no-ff", "--no-edit", ref], check=True)
        sha = _out(land, ["rev-parse", "HEAD"])
        _git(repo, ["update-ref", f"refs/heads/{branch}", sha], check=True)
        return sha
    finally:
        _git(repo, ["worktree", "remove", "--force", str(land)])
        shutil.rmtree(land, ignore_errors=True)
        _git(repo, ["worktree", "prune"])


def _sync_pillars(repo: Path, doc: dict[str, Any], heads: dict[str, Any], landed: str) -> dict[str, str]:
    sync: dict[str, str] = {}
    for name in doc.get("pillars") or {}:
        sibling = repo.parent / "pillars" / name
        if not sibling.is_dir():
            sync[name] = "missing"
            continue
        if _porcelain(sibling):
            sync[name] = "skipped_dirty"
            continue
        slice_head = str(heads.get(name) or "")
        head = _head(sibling)
        if not (_ancestor(repo, head, slice_head) or _ancestor(repo, head, landed)):
            sync[name] = "skipped_diverged"
            continue
        proc = _git(sibling, ["merge", "--ff-only", slice_head])
        sync[name] = "fast_forwarded" if proc.returncode == 0 else "skipped_diverged"
    return sync


def _push(repo: Path, ref: str, src: str | None = None) -> None:
    dst = ref if ref.startswith("refs/") else f"refs/heads/{ref}"
    spec = f"{src}:{dst}" if src else f"{dst}:{dst}"
    _git(repo, ["push", "origin", spec], check=True)


def cmd_land(args: argparse.Namespace) -> dict[str, Any]:
    state_path, doc = _open_feature(args.slug, args.repo)
    union = doc.get("union_verification") or {}
    if doc.get("status") != "verified" or not union.get("passed") or union.get("skipped_commands"):
        raise FeatureError("land requires full verify (status verified, union_verification.passed, commands not skipped)")
    rows = _live_rows(doc)
    heads = union.get("slice_heads") or {}
    if any(item["dirty_count"] or item["head_commit"] != heads.get(item["pillar"]) for item in rows):
        raise FeatureError("land requires clean slices whose HEADs still match union_verification.slice_heads")
    branch = args.branch or f"feature/{doc['slug']}"
    if not re.fullmatch(r"[A-Za-z0-9._/-]+", branch) or branch.startswith("-"):
        raise FeatureError(f"invalid integration branch: {branch}")
    repo = Path(doc["repository"])
    landed = _merge_landed(repo, doc, branch)
    sync = _sync_pillars(repo, doc, heads, landed) if args.ff_clean_pillars else {}
    if args.push:
        _push(repo, branch)
        for name, outcome in sync.items():
            if outcome == "fast_forwarded" and _git(repo, ["rev-parse", "--verify", "--quiet", f"refs/heads/pillar/{name}"]).returncode == 0:
                _push(repo, f"pillar/{name}")
    _close_slices(repo, doc, force=True, slices_dir=state_path.parent / "slices")
    stored = _finish(state_path, "landed", {"outcome": "landed", "branch": branch, "commit": landed, "pillar_sync": sync, "closed_at": _now()})
    stored["landed_commit"] = landed
    return stored


def cmd_park(args: argparse.Namespace) -> dict[str, Any]:
    state_path, doc = _open_feature(args.slug, args.repo)
    rows = _live_rows(doc)
    dirty = [item["pillar"] for item in rows if item["dirty_count"] or not item["slice_exists"]]
    if dirty:
        raise FeatureError("commit or discard uncommitted files before leaving slices: " + ", ".join(dirty))
    repo, pushed, tips = Path(doc["repository"]), [], {item["pillar"]: item["head_commit"] for item in rows}
    if not args.no_push:
        for item in rows:
            remote = f"park/{doc['slug']}/{item['pillar']}"
            _push(repo, f"refs/heads/{remote}", item["branch"])
            pushed.append(remote)
    _close_slices(repo, doc, force=False, slices_dir=state_path.parent / "slices")
    return _finish(state_path, "parked", {"outcome": "parked", "note": args.note or "", "pushed_refs": pushed, "recoverable_tips": tips, "closed_at": _now()})


def cmd_drop(args: argparse.Namespace) -> dict[str, Any]:
    state_path, doc = _open_feature(args.slug, args.repo)
    tips = {item["pillar"]: item["head_commit"] for item in _live_rows(doc) if item["head_commit"]}
    _close_slices(Path(doc["repository"]), doc, force=bool(args.force), slices_dir=state_path.parent / "slices")
    return _finish(
        state_path, "dropped",
        {"outcome": "dropped", "reason": args.reason or "", "recoverable_tips": tips, "closed_at": _now()},
        {"recoverable_tips": tips},
    )


def _emit(payload: Any, as_json: bool) -> None:
    if as_json:
        print(json.dumps(payload, indent=2))
        return
    if isinstance(payload, list):
        print("no features" if not payload else f"{'SLUG':<24} {'STATUS':<10} {'DIRTY':<6} PILLARS")
        for row in payload:
            names = ",".join(item["pillar"] for item in row.get("pillars_live") or [])
            print(f"{row.get('slug',''):<24} {row.get('status',''):<10} {row.get('dirty_count',0):<6} {names}")
        return
    if isinstance(payload, dict):
        print(f"{payload.get('slug','')} status={payload.get('status','')}".strip())
        for item in payload.get("pillars_live") or []:
            head = (item.get("head_commit") or "")[:12]
            print(f"  {item['pillar']}: head={head} commits={item['commit_count']} dirty={item['dirty_count']}")
        if payload.get("error"):
            print(payload["error"])
        if payload.get("seam_violations"):
            print(f"seam violation: {payload['seam_violations']}")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="agent-workspaces feature")
    sub = parser.add_subparsers(dest="cmd", required=True)
    start = sub.add_parser("start")
    start.add_argument("repo", nargs="?")
    for flag in ("--slug", "--pillars", "--objective"):
        start.add_argument(flag, required=True)
    start.add_argument("--base")
    start.add_argument("--spec")
    start.add_argument("--json", action="store_true")
    listing = sub.add_parser("list")
    listing.add_argument("repo", nargs="?")
    listing.add_argument("--all", action="store_true")
    listing.add_argument("--json", action="store_true")
    extras = {
        "verify": (("--stage", {"choices": ("execute", "verify"), "default": "verify"}), ("--skip-commands", {"action": "store_true"})),
        "land": (("--branch", {}), ("--ff-clean-pillars", {"action": "store_true"}), ("--push", {"action": "store_true"})),
        "park": (("--note", {"default": ""}), ("--no-push", {"action": "store_true"})),
        "drop": (("--reason", {"default": ""}), ("--force", {"action": "store_true"})),
        "status": (),
    }
    for name, flags in extras.items():
        cmd = sub.add_parser(name)
        cmd.add_argument("slug")
        cmd.add_argument("--repo")
        cmd.add_argument("--json", action="store_true")
        for flag, kwargs in flags:
            cmd.add_argument(flag, **kwargs)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    handler = {"start": cmd_start, "list": cmd_list, "status": cmd_status, "verify": cmd_verify, "land": cmd_land, "park": cmd_park, "drop": cmd_drop}[args.cmd]
    try:
        _emit(handler(args), bool(getattr(args, "json", False)))
    except FeatureError as exc:
        print(exc, file=sys.stderr)
        if getattr(args, "json", False):
            print(json.dumps(exc.payload, indent=2))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
