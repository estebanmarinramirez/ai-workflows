#!/usr/bin/env python3
"""Deterministic Hydrogen 9-pillar Rust verifier for aw-tui and CLI workflows.

Compatible with:
1. `lib/measurement.py` / `lib/dream_capture.py` request-file invocation
   (`python3 verifier.py /path/to/request.json`), where exit code `0` means
   accepted, `1` means quality/gate rejection, and `2` means operational or
   infrastructure error.
2. Standalone CLI invocation (used directly and by `aw-tui` `[v]`):
   `python3 examples/verifiers/hydrogen_pillar_verifier.py --pillar spark --stage verify`

Safety invariants:
- Enforces `CARGO_INCREMENTAL=0` and `RUSTC_WRAPPER=/opt/homebrew/bin/sccache`.
- Never invokes `rustfmt` or `cargo fmt` (full-file rustfmt expands compact Hydrogen
  files past `budgets.toml` line caps).
- Self-contained when copied into an isolated verification directory by `zed_workflow.py`.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import time
from typing import Any

VERIFIER_ID = "hydrogen-pillar-v1"
DEFAULT_RUSTC_WRAPPER = "/opt/homebrew/bin/sccache"
VALID_STAGES = ("execute", "verify", "integrate")
PILLARS = (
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

# Embedded canonical seam and alias table so frozen single-file copies created by
# `zed_workflow.py init` or `measurement.py prepare` remain 100% self-contained.
DEFAULT_SEAMS: dict[str, dict[str, Any]] = {
    "platform": {
        "label": "Trunk, gates, budgets and layering, CI, release ritual, beta distribution, site and account service",
        "branch": "pillar/platform",
        "check_alias": "check-platform",
        "test_alias": "test-platform",
        "check_crates": ["xtask", "trading-platform"],
        "test_crates": ["xtask", "trading-platform"],
        "paths": [
            "xtask/**",
            "crates/platform/**",
            "infra/**",
            "deploy/**",
            "scripts/ops/**",
            "supply-chain/**",
            ".github/**",
            "docs/pillars/platform.md",
            "docs/ops/**",
            "scripts/release/**",
            "scripts/dev/**",
            "desktop/**",
            "start.sh",
        ],
        "mcp_servers": {},
        "python_env": None,
    },
    "research": {
        "label": "Research runner, reports, scenarios, agents, and research desk",
        "branch": "pillar/research",
        "check_alias": "check-research",
        "test_alias": "test-research",
        "check_crates": ["trading-research", "trading-research-bin", "agents-front-desk"],
        "test_crates": ["trading-research", "agents-front-desk"],
        "paths": [
            "crates/research/**",
            "bins/trading-research/**",
            "crates/agents/front-desk/**",
            "crates/agents/analytics/**",
            "crates/experiment-replay/**",
            "crates/pipeline-replay/**",
            "crates/bounded-search/**",
            "docs/pillars/research.md",
            "scripts/research/**",
            "docs/research/**",
        ],
        "mcp_servers": {
            "brain-rag": {"path": "/Users/hyper-dev/Developer/legacy-extract/brain-rag"}
        },
        "python_env": None,
    },
    "ml": {
        "label": "Model projects, training data, and forecast worker",
        "branch": "pillar/ml",
        "check_alias": "check-ml",
        "test_alias": "test-ml",
        "check_crates": [
            "trading-inference",
            "trading-market-history-pages",
            "trading-market-history-dynamic",
        ],
        "test_crates": ["trading-inference", "trading-market-history-pages"],
        "paths": [
            "crates/inference/**",
            "crates/market-history-pages/**",
            "crates/market-history-page-source/**",
            "crates/market-history-dynamic/**",
            "bins/market-history-pages-capture/**",
            "bins/market-history-dynamic/**",
            "crates/research/src/model_projects/**",
            "docs/pillars/ml.md",
            "scripts/ml/**",
            "scripts/research/*ml*",
            "scripts/research/*ml*/**",
        ],
        "mcp_servers": {},
        "python_env": "/Users/hyper-dev/Developer/ml-envs/ml-lab",
    },
    "spark": {
        "label": "Local inference on Spark: local model, recorder, alerts, digests, and market states",
        "branch": "pillar/spark",
        "check_alias": "check-spark",
        "test_alias": "test-spark",
        "check_crates": [
            "trading-spark",
            "trading-baselines",
            "spark-worker",
            "conditions-recorder",
            "trading-spark-contract",
            "trading-spark-link",
        ],
        "test_crates": [
            "trading-spark",
            "trading-baselines",
            "trading-spark-contract",
            "trading-spark-link",
        ],
        "paths": [
            "crates/spark/**",
            "crates/baselines/**",
            "bins/spark-worker/**",
            "bins/conditions-recorder/**",
            "docs/pillars/spark.md",
            "crates/spark-contract/**",
            "crates/spark-link/**",
            "deploy/spark/**",
        ],
        "mcp_servers": {},
        "python_env": "/Users/hyper-dev/Developer/ml-envs/llm-lab",
    },
    "data": {
        "label": "Capture, data lake, market-data storage, Databento, account-data service, and evidence store",
        "branch": "pillar/data",
        "check_alias": "check-data",
        "test_alias": "test-data",
        "check_crates": [
            "trading-market-data",
            "trading-lake",
            "trading-databento",
            "trading-evidence",
            "lake-convert-bin",
        ],
        "test_crates": [
            "trading-market-data",
            "trading-lake",
            "trading-databento",
            "trading-evidence",
        ],
        "paths": [
            "crates/market-data/**",
            "crates/lake/**",
            "crates/databento/**",
            "crates/evidence/**",
            "crates/account-data/**",
            "crates/news/**",
            "crates/summary/**",
            "bins/lake-convert/**",
            "bins/account-data-service/**",
            "docs/pillars/data.md",
        ],
        "mcp_servers": {
            "exchanges-rag": {
                "path": "/Users/hyper-dev/Developer/legacy-extract/exchanges-rag"
            }
        },
        "python_env": None,
    },
    "ledger": {
        "label": "Double-entry ledger, cash ingestion, reconciliation, timeline, and portfolio analytics",
        "branch": "pillar/ledger",
        "check_alias": "check-ledger",
        "test_alias": "test-ledger",
        "check_crates": ["trading-ledger", "ledger-rebuild"],
        "test_crates": ["trading-ledger"],
        "paths": [
            "crates/ledger/**",
            "bins/ledger-rebuild/**",
            "docs/pillars/ledger.md",
        ],
        "mcp_servers": {},
        "python_env": None,
    },
    "execution": {
        "label": "Order path, venue clients, risk, IBKR, brackets, and security fixes",
        "branch": "pillar/execution",
        "check_alias": "check-execution",
        "test_alias": "test-execution",
        "check_crates": [
            "trading-shared",
            "trading-gateway",
            "trading-ibkr",
            "trading-account-data",
            "trading-account-broker",
            "account-data-broker",
        ],
        "test_crates": [
            "trading-shared",
            "trading-account-data",
            "trading-account-broker",
            "account-data-broker",
        ],
        "paths": [
            "crates/gateway/**",
            "crates/ibkr/**",
            "crates/shared/**",
            "crates/account-broker/**",
            "crates/cli/**",
            "bins/account-data-broker/**",
            "bins/ibkr-demo/**",
            "bins/trading-crypto/**",
            "docs/pillars/execution.md",
        ],
        "mcp_servers": {
            "exchanges-rag": {
                "path": "/Users/hyper-dev/Developer/legacy-extract/exchanges-rag"
            }
        },
        "python_env": None,
    },
    "strategies": {
        "label": "Scanner, arbitrage, carry, pair trading, and strategy host",
        "branch": "pillar/strategies",
        "check_alias": "check-strategies",
        "test_alias": "test-strategies",
        "check_crates": ["trading-scanner", "trading-engine"],
        "test_crates": ["trading-scanner", "trading-engine"],
        "paths": [
            "crates/scanner/**",
            "crates/engine/**",
            "bins/indicators-demo/**",
            "docs/pillars/strategies.md",
        ],
        "mcp_servers": {
            "brain-rag": {"path": "/Users/hyper-dev/Developer/legacy-extract/brain-rag"}
        },
        "python_env": None,
    },
    "experience": {
        "label": "Terminal UI, design system, home, mouse and keyboard, and themes",
        "branch": "pillar/experience",
        "check_alias": "check-experience",
        "test_alias": "test-experience",
        "check_crates": ["trading-tui", "chart-demo-bin", "map-demo-bin"],
        "test_crates": ["trading-tui"],
        "paths": [
            "crates/tui/**",
            "bins/chart-demo/**",
            "bins/map-demo/**",
            "bins/trading-tui-client/**",
            "DESIGN.md",
            "docs/pillars/experience.md",
        ],
        "mcp_servers": {},
        "python_env": None,
    },
    "shared": {
        "label": "Workspace manifests, governance budgets, layering baseline, and shared protocol crates",
        "paths": [
            "Cargo.toml",
            "Cargo.lock",
            "budgets.toml",
            "layering-baseline.toml",
            "deny.toml",
            "rust-toolchain.toml",
            "config/instrument_graph/**",
            "crates/proto/**",
            "crates/bus/**",
            "crates/observability/**",
            "crates/resolver/**",
            "bins/graph-lint/**",
            "bins/trading-bus/**",
            "docs/pillars/README.md",
        ],
    },
}


class VerifierConfigError(ValueError):
    """Raised when verifier inputs or infrastructure are invalid (exit code 2)."""


def default_repo_config() -> dict[str, Any]:
    return {
        "schema_version": 1,
        "pillars": list(PILLARS),
        "build_env": {
            "CARGO_INCREMENTAL": "0",
            "RUSTC_WRAPPER": DEFAULT_RUSTC_WRAPPER,
        },
        "verify_gates": [
            ["cargo", "xtask", "layering"],
            ["cargo", "xtask", "budgets"],
            ["git", "diff", "--check"],
        ],
        "seams": json.loads(json.dumps(DEFAULT_SEAMS)),
    }


def load_repo_config(config_path: Path | None = None) -> dict[str, Any]:
    if config_path is not None:
        resolved = Path(config_path).expanduser().resolve()
        if not resolved.is_file():
            raise VerifierConfigError(f"missing repository config: {resolved}")
        return json.loads(resolved.read_text())

    candidates: list[Path] = []
    here = Path(__file__).resolve()
    if len(here.parents) >= 3:
        candidates.append(here.parents[2] / "config" / "repos" / "trading-system.json")
    xdg_config = Path(os.environ.get("XDG_CONFIG_HOME", Path.home() / ".config"))
    candidates.append(xdg_config / "agent-workspaces" / "repos" / "trading-system.json")

    for candidate in candidates:
        if candidate.is_file():
            return json.loads(candidate.read_text())
    return default_repo_config()


def normalize_pillar(raw: str | None, valid_pillars: tuple[str, ...] = PILLARS) -> str | None:
    if not raw or not isinstance(raw, str):
        return None
    token = raw.strip()
    if not token:
        return None
    if ":" in token:
        token = token.rsplit(":", 1)[-1]
    for prefix in ("refs/heads/pillar/", "pillar/", "pillar-"):
        if token.startswith(prefix):
            token = token[len(prefix) :]
            break
    if token in valid_pillars:
        return token
    return None


def _glob_to_regex(pattern: str) -> re.Pattern[str]:
    norm = pattern.strip("/")
    parts: list[str] = ["^"]
    i = 0
    while i < len(norm):
        if norm[i : i + 3] == "/**/":
            parts.append("(?:/.+)?/")
            i += 4
        elif norm[i : i + 2] == "**":
            if i == 0 and norm[2:3] == "/":
                parts.append("(?:.+/)?")
                i += 3
            else:
                parts.append(".*")
                i += 2
        elif norm[i] == "*":
            parts.append("[^/]*")
            i += 1
        elif norm[i] == "?":
            parts.append("[^/]")
            i += 1
        else:
            parts.append(re.escape(norm[i]))
            i += 1
    parts.append("$")
    return re.compile("".join(parts))


def path_matches_glob(rel_path: str, pattern: str) -> bool:
    clean_path = PurePosixPath(rel_path.strip("/")).as_posix()
    if clean_path in ("", "."):
        return False
    if _glob_to_regex(pattern).match(clean_path):
        return True
    return fnmatch.fnmatchcase(clean_path, pattern)


def _literal_prefix_len(pattern: str) -> int:
    for idx, ch in enumerate(pattern):
        if ch in "*?[":
            return idx
    return len(pattern)


def match_pillar_for_path(
    rel_path: str,
    seams: dict[str, dict[str, Any]],
    valid_pillars: tuple[str, ...] = PILLARS,
) -> str | None:
    best_pillar: str | None = None
    best_score = -1
    for pillar in valid_pillars:
        seam = seams.get(pillar, {})
        for pattern in seam.get("paths", []):
            if path_matches_glob(rel_path, pattern):
                score = _literal_prefix_len(pattern)
                if score > best_score:
                    best_score = score
                    best_pillar = pillar
    return best_pillar


def infer_pillars_from_paths(
    changed_paths: list[str],
    seams: dict[str, dict[str, Any]],
    valid_pillars: tuple[str, ...] = PILLARS,
) -> list[str]:
    matched: list[str] = []
    for rel_path in changed_paths:
        pillar = match_pillar_for_path(rel_path, seams, valid_pillars)
        if pillar and pillar not in matched:
            matched.append(pillar)
    return matched


def _detect_worktree_pillar(
    worktree: Path, valid_pillars: tuple[str, ...] = PILLARS
) -> str | None:
    resolved = worktree.resolve()
    if resolved.parent.name == "pillars" and resolved.name in valid_pillars:
        return resolved.name
    try:
        branch = subprocess.check_output(
            ["git", "-C", str(resolved), "symbolic-ref", "--quiet", "--short", "HEAD"],
            text=True,
            stderr=subprocess.DEVNULL,
            timeout=10,
            env={**os.environ, "GIT_OPTIONAL_LOCKS": "0"},
        ).strip()
    except (OSError, subprocess.SubprocessError):
        branch = ""
    return normalize_pillar(branch, valid_pillars)


def _parse_porcelain_paths(status_output: str) -> list[str]:
    paths: list[str] = []
    for raw in status_output.splitlines():
        if len(raw) < 4:
            continue
        code = raw[:2]
        rest = raw[3:].strip()
        if not rest:
            continue
        if ("R" in code or "C" in code) and " -> " in rest:
            old_p, new_p = rest.split(" -> ", 1)
            for candidate in (old_p.strip().strip('"'), new_p.strip().strip('"')):
                if candidate and candidate not in paths:
                    paths.append(candidate)
        else:
            cleaned = rest.strip('"')
            if cleaned and cleaned not in paths:
                paths.append(cleaned)
    return paths


def _changed_files_between(
    worktree: Path,
    baseline_commit: str | None,
    output_commit: str | None,
    trunk_branch: str | None = None,
    strict: bool = False,
) -> list[str]:
    env = {**os.environ, "GIT_OPTIONAL_LOCKS": "0"}
    collected: list[str] = []
    try:
        if baseline_commit and output_commit and baseline_commit != output_commit:
            out = subprocess.check_output(
                [
                    "git",
                    "-C",
                    str(worktree),
                    "diff",
                    "--name-only",
                    "--no-renames",
                    baseline_commit,
                    output_commit,
                ],
                text=True,
                stderr=subprocess.DEVNULL,
                timeout=15,
                env=env,
            )
            for line in out.splitlines():
                p = line.strip()
                if p and p not in collected:
                    collected.append(p)
        else:
            porcelain = subprocess.check_output(
                [
                    "git",
                    "-C",
                    str(worktree),
                    "status",
                    "--porcelain",
                    "--untracked-files=normal",
                ],
                text=True,
                stderr=subprocess.DEVNULL,
                timeout=15,
                env=env,
            )
            for p in _parse_porcelain_paths(porcelain):
                if p not in collected:
                    collected.append(p)

            base_candidates = [
                b for b in (trunk_branch, "main", "origin/main") if b
            ]
            for base_ref in base_candidates:
                mb_proc = subprocess.run(
                    ["git", "-C", str(worktree), "merge-base", base_ref, "HEAD"],
                    capture_output=True,
                    text=True,
                    timeout=10,
                    env=env,
                    check=False,
                )
                if mb_proc.returncode == 0 and mb_proc.stdout.strip():
                    mb = mb_proc.stdout.strip()
                    head_proc = subprocess.run(
                        ["git", "-C", str(worktree), "rev-parse", "HEAD"],
                        capture_output=True,
                        text=True,
                        timeout=10,
                        env=env,
                        check=False,
                    )
                    if head_proc.returncode == 0 and head_proc.stdout.strip() != mb:
                        branch_diff = subprocess.check_output(
                            [
                                "git",
                                "-C",
                                str(worktree),
                                "diff",
                                "--name-only",
                                "--no-renames",
                                mb,
                                "HEAD",
                            ],
                            text=True,
                            stderr=subprocess.DEVNULL,
                            timeout=15,
                            env=env,
                        )
                        for line in branch_diff.splitlines():
                            p = line.strip()
                            if p and p not in collected:
                                collected.append(p)
                    break
    except (OSError, subprocess.SubprocessError) as exc:
        if strict:
            raise VerifierConfigError(f"git inspection failed in {worktree}: {exc}") from exc
        return []
    return collected


def check_seam_boundaries(
    worktree: Path,
    pillars: list[str],
    repo_config: dict[str, Any],
    baseline_commit: str | None = None,
    output_commit: str | None = None,
    allow_experience: bool = False,
) -> dict[str, Any]:
    seams = repo_config.get("seams") or DEFAULT_SEAMS
    valid_pillars = tuple(repo_config.get("pillars") or PILLARS)
    trunk_branch = repo_config.get("trunk_branch")
    changed = _changed_files_between(
        worktree,
        baseline_commit,
        output_commit,
        trunk_branch=trunk_branch,
        strict=True,
    )
    allowed_patterns: list[str] = []
    for p in pillars:
        allowed_patterns.extend(seams.get(p, {}).get("paths", []))

    violations: list[dict[str, str]] = []
    if "experience" in pillars and not allow_experience and sys.platform == "darwin":
        violations.append(
            {
                "kind": "experience_locked_macos",
                "path": "crates/tui/**",
                "detail": "experience pillar (crates/tui/**) is owned by M5 (carbon); pass --allow-experience to override",
            }
        )

    for rel in changed:
        if path_matches_glob(rel, "crates/tui/**") and (
            "experience" not in pillars or (sys.platform == "darwin" and not allow_experience)
        ):
            violations.append(
                {
                    "kind": "forbidden_tui_edit",
                    "path": rel,
                    "detail": "crates/tui/** modifications are off-limits outside experience pillar",
                }
            )
            continue
        if any(path_matches_glob(rel, pat) for pat in allowed_patterns):
            continue
        owner = match_pillar_for_path(rel, seams, valid_pillars)
        if owner is None and any(
            path_matches_glob(rel, pat) for pat in seams.get("shared", {}).get("paths", [])
        ):
            owner = "shared"
        violations.append(
            {
                "kind": "seam_escape",
                "path": rel,
                "owner": owner or "unmapped",
                "detail": f"{rel} belongs to {owner or 'unmapped'}, outside {', '.join(pillars)}",
            }
        )

    return {
        "ok": len(violations) == 0,
        "changed_files": changed,
        "violations": violations,
    }


def resolve_target_pillars(
    request: dict[str, Any],
    repo_config: dict[str, Any],
    explicit_pillar: str | None = None,
) -> list[str]:
    valid_pillars = tuple(repo_config.get("pillars") or PILLARS)
    seams = repo_config.get("seams") or DEFAULT_SEAMS

    if explicit_pillar is not None:
        normalized = normalize_pillar(explicit_pillar, valid_pillars)
        if normalized is None:
            raise VerifierConfigError(
                f"unknown Hydrogen pillar {explicit_pillar!r}; expected one of {', '.join(valid_pillars)}"
            )
        return [normalized]

    for env_key in ("HYDROGEN_PILLAR", "AW_HYDROGEN_PILLAR", "AW_PILLAR"):
        env_val = os.environ.get(env_key)
        if env_val:
            normalized = normalize_pillar(env_val, valid_pillars)
            if normalized is None:
                raise VerifierConfigError(
                    f"invalid pillar in {env_key}={env_val!r}; expected one of {', '.join(valid_pillars)}"
                )
            return [normalized]

    task_obj = request.get("task") if isinstance(request.get("task"), dict) else {}
    candidates = [
        request.get("pillar"),
        request.get("seam"),
        request.get("workspace_id"),
        task_obj.get("pillar"),
        task_obj.get("seam"),
        task_obj.get("workspace_id"),
        task_obj.get("id"),
    ]
    for candidate in candidates:
        normalized = normalize_pillar(candidate, valid_pillars)
        if normalized is not None:
            return [normalized]

    worktree_raw = request.get("worktree")
    if worktree_raw:
        worktree = Path(worktree_raw)
        by_checkout = _detect_worktree_pillar(worktree, valid_pillars)
        if by_checkout is not None:
            return [by_checkout]
        changed = _changed_files_between(
            worktree,
            request.get("baseline_commit"),
            request.get("output_commit"),
        )
        inferred = infer_pillars_from_paths(changed, seams, valid_pillars)
        if inferred:
            return inferred

    raise VerifierConfigError(
        "could not resolve target Hydrogen pillar; pass --pillar <name>, set HYDROGEN_PILLAR, "
        "include pillar/seam in request.json, or modify files inside a configured pillar seam"
    )


def resolve_pillar_aliases(
    pillar: str, repo_config: dict[str, Any]
) -> tuple[str, str]:
    valid_pillars = tuple(repo_config.get("pillars") or PILLARS)
    normalized = normalize_pillar(pillar, valid_pillars)
    if normalized is None:
        raise VerifierConfigError(
            f"unknown Hydrogen pillar {pillar!r}; expected one of {', '.join(valid_pillars)}"
        )
    seam = (repo_config.get("seams") or DEFAULT_SEAMS).get(normalized, {})
    check_alias = seam.get("check_alias") or f"check-{normalized}"
    test_alias = seam.get("test_alias") or f"test-{normalized}"
    return check_alias, test_alias


_LAYERS_DRIFT = "ratchet policy LAYERS changed"
_HARD_LAYERING = (
    "new layering violation",
    "unassigned crate",
    "spark execution/account plane boundary",
    "new/restored layering exemption",
)


def _is_full_sha(value: object) -> bool:
    return isinstance(value, str) and len(value) == 40 and all(c in "0123456789abcdefABCDEF" for c in value)


def _layers_anchor_drift_only(stdout: str | None, stderr: str | None) -> bool:
    blob = f"{stdout or ''}\n{stderr or ''}"
    if _LAYERS_DRIFT not in blob:
        return False
    return not any(token in blob for token in _HARD_LAYERING)


def build_command_plan(
    pillars: list[str],
    stage: str,
    repo_config: dict[str, Any],
    baseline_commit: str | None = None,
    output_commit: str | None = None,
) -> list[dict[str, Any]]:
    if stage not in VALID_STAGES:
        raise VerifierConfigError(
            f"invalid stage {stage!r}; expected one of {', '.join(VALID_STAGES)}"
        )
    if not pillars:
        raise VerifierConfigError("at least one pillar is required")

    plan: list[dict[str, Any]] = []
    for pillar in pillars:
        check_alias, test_alias = resolve_pillar_aliases(pillar, repo_config)
        plan.append(
            {
                "name": f"cargo-{check_alias}",
                "pillar": pillar,
                "argv": ["cargo", check_alias],
            }
        )
        plan.append(
            {
                "name": f"cargo-{test_alias}",
                "pillar": pillar,
                "argv": ["cargo", test_alias],
            }
        )

    if stage in ("verify", "integrate"):
        layering_argv = ["cargo", "xtask", "layering"]
        if _is_full_sha(baseline_commit):
            layering_argv = ["cargo", "xtask", "layering", "--base", baseline_commit]
        plan.append(
            {
                "name": "xtask-layering",
                "pillar": None,
                "argv": layering_argv,
            }
        )
        plan.append(
            {
                "name": "xtask-budgets",
                "pillar": None,
                "argv": ["cargo", "xtask", "budgets"],
            }
        )
        diff_argv = ["git", "diff", "--check"]
        if baseline_commit and output_commit and baseline_commit != output_commit:
            diff_argv = ["git", "diff", "--check", baseline_commit, output_commit]
        plan.append(
            {
                "name": "git-diff-check",
                "pillar": None,
                "argv": diff_argv,
            }
        )

    for item in plan:
        argv = item["argv"]
        if any(tok in ("rustfmt", "fmt") for tok in argv):
            raise VerifierConfigError(f"forbidden formatter invocation in plan: {argv!r}")
    return plan


def build_execution_env(
    repo_config: dict[str, Any], rustc_wrapper: str | None = None
) -> dict[str, str]:
    cfg_env = repo_config.get("build_env") or {}
    wrapper = rustc_wrapper or cfg_env.get("RUSTC_WRAPPER") or DEFAULT_RUSTC_WRAPPER
    env = dict(os.environ)
    env["CARGO_INCREMENTAL"] = "0"
    env["RUSTC_WRAPPER"] = wrapper
    env["GIT_OPTIONAL_LOCKS"] = "0"
    return env


def _tail(text: str | None, limit: int = 4000) -> str:
    if not text:
        return ""
    return text[-limit:]


def verify(
    request: dict[str, Any] | Path | str | None = None,
    *,
    pillar: str | None = None,
    stage: str | None = None,
    worktree: Path | str | None = None,
    config_path: Path | None = None,
    rustc_wrapper: str | None = None,
    step_timeout: int | None = None,
    enforce_seam: bool = False,
    allow_experience: bool = False,
) -> dict[str, Any]:
    """Execute Hydrogen pillar verification gates and return structured result JSON."""
    if isinstance(request, (Path, str)):
        req_path = Path(request)
        if not req_path.is_file():
            raise VerifierConfigError(f"request file not found: {req_path}")
        try:
            payload = json.loads(req_path.read_text())
        except json.JSONDecodeError as exc:
            raise VerifierConfigError(f"invalid JSON in request file: {exc}") from exc
        if not isinstance(payload, dict):
            raise VerifierConfigError("request payload must be a JSON object")
    elif isinstance(request, dict):
        payload = dict(request)
    elif request is None:
        payload = {}
    else:
        raise VerifierConfigError("unsupported request type")

    repo_config = load_repo_config(config_path)
    resolved_worktree = Path(worktree or payload.get("worktree") or os.getcwd()).expanduser().resolve()
    if not resolved_worktree.is_dir():
        raise VerifierConfigError(f"worktree directory does not exist: {resolved_worktree}")

    payload["worktree"] = str(resolved_worktree)
    resolved_stage = (
        stage
        or os.environ.get("HYDROGEN_STAGE")
        or payload.get("stage")
        or (payload.get("task", {}) if isinstance(payload.get("task"), dict) else {}).get("stage")
        or "verify"
    )
    if resolved_stage == "review":
        resolved_stage = "execute"
    if resolved_stage not in VALID_STAGES:
        raise VerifierConfigError(
            f"invalid verification stage {resolved_stage!r}; expected execute or verify"
        )

    pillars = resolve_target_pillars(payload, repo_config, explicit_pillar=pillar)
    plan = build_command_plan(
        pillars=pillars,
        stage=resolved_stage,
        repo_config=repo_config,
        baseline_commit=payload.get("baseline_commit"),
        output_commit=payload.get("output_commit"),
    )
    exec_env = build_execution_env(repo_config, rustc_wrapper=rustc_wrapper)

    steps: list[dict[str, Any]] = []
    failed_step: str | None = None
    infra_error: str | None = None
    seam_report: dict[str, Any] | None = None

    effective_enforce_seam = enforce_seam or bool(payload.get("enforce_seam"))
    effective_allow_exp = allow_experience or bool(payload.get("allow_experience"))
    if effective_enforce_seam:
        seam_report = check_seam_boundaries(
            resolved_worktree,
            pillars,
            repo_config,
            baseline_commit=payload.get("baseline_commit"),
            output_commit=payload.get("output_commit"),
            allow_experience=effective_allow_exp,
        )
        steps.append(
            {
                "name": "seam-boundary-check",
                "pillar": pillars[0],
                "argv": ["seam-boundary-check", *pillars],
                "exit_code": 0 if seam_report["ok"] else 1,
                "wall_seconds": 0.0,
                "stdout_tail": json.dumps(seam_report),
                "stderr_tail": "",
            }
        )
        if not seam_report["ok"]:
            failed_step = "seam-boundary-check"

    for item in ([] if failed_step is not None else plan):
        argv = item["argv"]
        started = time.monotonic()
        try:
            completed = subprocess.run(
                argv,
                cwd=str(resolved_worktree),
                env=exec_env,
                capture_output=True,
                text=True,
                timeout=step_timeout,
                check=False,
            )
            elapsed = round(time.monotonic() - started, 4)
            step_record = {
                "name": item["name"],
                "pillar": item["pillar"],
                "argv": argv,
                "exit_code": completed.returncode,
                "wall_seconds": elapsed,
                "stdout_tail": _tail(completed.stdout),
                "stderr_tail": _tail(completed.stderr),
            }
            steps.append(step_record)
            if completed.returncode != 0:
                if (
                    item["name"] == "xtask-layering"
                    and "--base" in argv
                    and _layers_anchor_drift_only(completed.stdout, completed.stderr)
                ):
                    fallback_argv = ["cargo", "xtask", "layering"]
                    fb_started = time.monotonic()
                    try:
                        fallback = subprocess.run(
                            fallback_argv,
                            cwd=str(resolved_worktree),
                            env=exec_env,
                            capture_output=True,
                            text=True,
                            timeout=step_timeout,
                            check=False,
                        )
                        fb_elapsed = round(time.monotonic() - fb_started, 4)
                        steps.append(
                            {
                                "name": "xtask-layering-anchor-fallback",
                                "pillar": None,
                                "argv": fallback_argv,
                                "exit_code": fallback.returncode,
                                "wall_seconds": fb_elapsed,
                                "stdout_tail": _tail(fallback.stdout),
                                "stderr_tail": _tail(fallback.stderr),
                            }
                        )
                        if fallback.returncode == 0:
                            continue
                        failed_step = "xtask-layering-anchor-fallback"
                        break
                    except subprocess.TimeoutExpired as exc:
                        fb_elapsed = round(time.monotonic() - fb_started, 4)
                        steps.append(
                            {
                                "name": "xtask-layering-anchor-fallback",
                                "pillar": None,
                                "argv": fallback_argv,
                                "exit_code": None,
                                "timed_out": True,
                                "wall_seconds": fb_elapsed,
                                "stdout_tail": _tail(
                                    exc.stdout.decode(errors="replace")
                                    if isinstance(exc.stdout, bytes)
                                    else exc.stdout
                                ),
                                "stderr_tail": _tail(
                                    exc.stderr.decode(errors="replace")
                                    if isinstance(exc.stderr, bytes)
                                    else exc.stderr
                                ),
                            }
                        )
                        failed_step = "xtask-layering-anchor-fallback"
                        infra_error = "step timed out: xtask-layering-anchor-fallback"
                        break
                    except OSError as exc:
                        fb_elapsed = round(time.monotonic() - fb_started, 4)
                        steps.append(
                            {
                                "name": "xtask-layering-anchor-fallback",
                                "pillar": None,
                                "argv": fallback_argv,
                                "exit_code": None,
                                "wall_seconds": fb_elapsed,
                                "error": str(exc),
                            }
                        )
                        failed_step = "xtask-layering-anchor-fallback"
                        infra_error = f"command launch failed for 'cargo': {exc}"
                        break
                failed_step = item["name"]
                break
        except subprocess.TimeoutExpired as exc:
            elapsed = round(time.monotonic() - started, 4)
            steps.append(
                {
                    "name": item["name"],
                    "pillar": item["pillar"],
                    "argv": argv,
                    "exit_code": None,
                    "timed_out": True,
                    "wall_seconds": elapsed,
                    "stdout_tail": _tail(
                        exc.stdout.decode(errors="replace")
                        if isinstance(exc.stdout, bytes)
                        else exc.stdout
                    ),
                    "stderr_tail": _tail(
                        exc.stderr.decode(errors="replace")
                        if isinstance(exc.stderr, bytes)
                        else exc.stderr
                    ),
                }
            )
            failed_step = item["name"]
            infra_error = f"step timed out: {item['name']}"
            break
        except OSError as exc:
            elapsed = round(time.monotonic() - started, 4)
            steps.append(
                {
                    "name": item["name"],
                    "pillar": item["pillar"],
                    "argv": argv,
                    "exit_code": None,
                    "wall_seconds": elapsed,
                    "error": str(exc),
                }
            )
            failed_step = item["name"]
            infra_error = f"command launch failed for {argv[0]!r}: {exc}"
            break

    if infra_error is not None:
        exit_code = 2
        accepted = False
        valid = False
    elif failed_step is not None:
        exit_code = 1
        accepted = False
        valid = True
    else:
        exit_code = 0
        accepted = True
        valid = True

    primary_pillar = pillars[0]
    seam_meta = (repo_config.get("seams") or DEFAULT_SEAMS).get(primary_pillar, {})
    result: dict[str, Any] = {
        "schema_version": 1,
        "verifier": VERIFIER_ID,
        "pillar": primary_pillar,
        "pillars": pillars,
        "stage": resolved_stage,
        "worktree": str(resolved_worktree),
        "attempt_id": payload.get("attempt_id"),
        "baseline_commit": payload.get("baseline_commit"),
        "output_commit": payload.get("output_commit"),
        "accepted": accepted,
        "valid": valid,
        "exit_code": exit_code,
        "env": {
            "CARGO_INCREMENTAL": exec_env["CARGO_INCREMENTAL"],
            "RUSTC_WRAPPER": exec_env["RUSTC_WRAPPER"],
        },
        "mcp_servers": seam_meta.get("mcp_servers", {}),
        "python_env": seam_meta.get("python_env"),
        "rustfmt_invoked": False,
        "failed_step": failed_step,
        "steps": steps,
    }
    if infra_error is not None:
        result["error"] = infra_error
    return result


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Deterministic Hydrogen 9-pillar verifier for aw-tui and CLI workflows."
    )
    parser.add_argument(
        "request_json",
        nargs="?",
        help="Optional path to request.json supplied by measurement.py",
    )
    parser.add_argument(
        "--pillar",
        help=f"Hydrogen pillar name ({', '.join(PILLARS)})",
    )
    parser.add_argument(
        "--stage",
        choices=VALID_STAGES,
        help="Verification depth: execute runs check+test; verify adds xtask layering/budgets and git diff --check",
    )
    parser.add_argument(
        "--worktree",
        type=Path,
        help="Path to target Hydrogen checkout (defaults to request.worktree or cwd)",
    )
    parser.add_argument(
        "--config",
        type=Path,
        dest="config_path",
        help="Optional explicit path to repos/trading-system.json",
    )
    parser.add_argument(
        "--sccache",
        dest="rustc_wrapper",
        help=f"Override RUSTC_WRAPPER path (default: {DEFAULT_RUSTC_WRAPPER})",
    )
    parser.add_argument(
        "--timeout",
        type=int,
        dest="step_timeout",
        default=None,
        help="Optional per-step timeout in seconds",
    )
    parser.add_argument(
        "--enforce-seam",
        action="store_true",
        help="Validate uncommitted, rename-source, and committed branch diffs against pillar seam globs",
    )
    parser.add_argument(
        "--allow-experience",
        action="store_true",
        help="Override macOS lock on experience pillar (crates/tui/**)",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    try:
        args = parser.parse_args(argv)
        report = verify(
            args.request_json,
            pillar=args.pillar,
            stage=args.stage,
            worktree=args.worktree,
            config_path=args.config_path,
            rustc_wrapper=args.rustc_wrapper,
            step_timeout=args.step_timeout,
            enforce_seam=args.enforce_seam,
            allow_experience=args.allow_experience,
        )
        print(json.dumps(report, indent=2, allow_nan=False))
        return int(report["exit_code"])
    except VerifierConfigError as exc:
        error_doc = {
            "schema_version": 1,
            "verifier": VERIFIER_ID,
            "accepted": False,
            "valid": False,
            "exit_code": 2,
            "error": str(exc),
        }
        print(json.dumps(error_doc, indent=2, allow_nan=False))
        print(f"hydrogen_pillar_verifier: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
