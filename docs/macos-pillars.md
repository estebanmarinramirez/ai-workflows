# Hydrogen 9-Pillar macOS Operator Guide

This guide documents how to run Hydrogen's nine persistent pillar worktrees natively on Apple Silicon macOS using `workspaces`, `workspaces-open`, `agent-workspaces-zed`, deterministic Rust verifiers, and scoped per-pillar MCP/Python environments.

## 1. Architecture and Anti-Sprawl Invariants

1. **Native macOS Execution (No Linux VM)**: Apple Silicon Metal/MPS (`pillar/ml`) and MLX local inference (`pillar/spark`) share unified memory directly and reuse the host's 25 GiB `sccache` (`/Users/hyper-dev/.cargo/config.toml`) across all nine pillar worktrees with `CARGO_INCREMENTAL=0`.
2. **One Persistent Checkout Per Pillar**: Hydrogen enforces the anti-sprawl contract (`docs/pillars/README.md`). Persistent checkouts live at:
   - Integration checkout: `/Users/hyper-dev/Developer/in-review/trading-system`
   - Pillar checkouts: `/Users/hyper-dev/Developer/in-review/pillars/{platform,research,ml,spark,data,ledger,execution,strategies,experience}` on branches `pillar/<name>`
3. **Zero Duplicate Agent Worktrees in Pillar Mode**: Opening a pillar workspace attaches the lead slot directly to `/Users/hyper-dev/Developer/in-review/pillars/<name>` under `pillar-writer` and attaches reviewer/verifier slots to the same checkout under read-only `pillar-reader`. No extra persistent git worktrees are created under `~/.local/share/agent-workspaces/`.
4. **Live Execution and Budget Guards**:
   - Live trading execution remains gated behind `ExecCommand` and explicit human confirmation.
   - Never run full-file `rustfmt` or `cargo fmt` on compact Hydrogen files (it expands compact files past `budgets.toml` line caps).

## 2. Launching Pillar Workspaces (`aw-tui`, `workspaces`, and `workspaces-open`)

### Rust Terminal Cockpit (`aw-tui`)

Launch the standalone Rust three-pane cockpit (`crates/aw-tui`, installed to `~/.local/bin/aw-tui` by `make install-macos`):

```sh
aw-tui --repo /Users/hyper-dev/Developer/in-review/trading-system
aw-tui --repo /Users/hyper-dev/Developer/in-review/trading-system --pillar spark
aw-tui --dump-keymap
```

Key capabilities inside `aw-tui`:
- `/` or `Ctrl+P`: zero-allocation `nucleo-matcher` fuzzy filter across repositories, all nine Hydrogen pillars, crate seams, scoped MCP servers, Python environments, and saved sets.
- `1` / `2` / `3` (`Tab` / `Shift+Tab`): switch center inspector between `[1] Overview & Seams`, `[2] Tasks & Orchestrator` (`.coordination/*/state.json` and `.orchestrator/snapshot.md`), and `[3] Verifier & Gate Output`.
- `c` / `v`: run `hydrogen_pillar_verifier.py` asynchronously for `--stage execute` (`c`) or `--stage verify` (`v`) without blocking UI rendering.
- `d`: open the multi-line `tui-textarea` Task Dispatch Composer (`Ctrl+S` dispatches via `agent-workspaces dispatch`, `Ctrl+Z` / `Ctrl+R` undo/redo).
- `t` / `T`: open the 23-palette `panel-theme` picker with live preview or cycle themes.
- `Enter` / `o` / `O`: restore terminal cleanly and attach (`Enter`/`o`) or prepare detached (`O`) the 2x2 `tmux` cockpit via `workspaces-open --pillar <name>`.
- `F1` / `?`: inspect the keymap reference auto-generated from `KEYMAP`.

### Interactive FZF Tree (`workspaces`)

Run `workspaces` from Ghostty or any macOS terminal:

```sh
workspaces
```

When `pillars/*` exists beside `/Users/hyper-dev/Developer/in-review/trading-system`, `workspaces` surfaces each pillar checkout with its branch (`pillar/<name>`), dirty file count, and active agent sessions.

### Direct 2x2 Tmux Cockpit (`workspaces-open --pillar <name>`)

Open or reattach to a pillar's 2x2 `tmux` cockpit (`Ctrl-a` prefix, `Ctrl-a t` theme selector):

```sh
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar spark
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar execution
```

Pillar mode records:
- `workspace_id`: `<repo_hash>:pillar-<name>` (for example `9746dd5f91:pillar-execution`)
- `layout_mode`: `"pillar"` in `workspace.json`
- Lead role: `pillar-writer` profile on `/Users/hyper-dev/Developer/in-review/pillars/<name>`
- Reviewer and verifier roles: `pillar-reader` profile (read-only inspection of committed SHAs)

## 3. Hydrogen 9-Pillar Seams, Scoped MCPs, and Python Environments

Per-repository seam definitions live in `config/repos/trading-system.json` (installed to `~/.config/agent-workspaces/repos/trading-system.json`):

| Pillar | Branch | Check / Test Aliases | Scoped MCP Server | Python Environment |
|---|---|---|---|---|
| `platform` | `pillar/platform` | `cargo check-platform` / `cargo test-platform` | None | None |
| `research` | `pillar/research` | `cargo check-research` / `cargo test-research` | `brain-rag` (`/Users/hyper-dev/Developer/legacy-extract/brain-rag`) | None |
| `ml` | `pillar/ml` | `cargo check-ml` / `cargo test-ml` | None | `/Users/hyper-dev/Developer/ml-envs/ml-lab` |
| `spark` | `pillar/spark` | `cargo check-spark` / `cargo test-spark` | None | `/Users/hyper-dev/Developer/ml-envs/llm-lab` |
| `data` | `pillar/data` | `cargo check-data` / `cargo test-data` | `exchanges-rag` (`/Users/hyper-dev/Developer/legacy-extract/exchanges-rag`) | None |
| `ledger` | `pillar/ledger` | `cargo check-ledger` / `cargo test-ledger` | None | None |
| `execution` | `pillar/execution` | `cargo check-execution` / `cargo test-execution` | `exchanges-rag` (`/Users/hyper-dev/Developer/legacy-extract/exchanges-rag`) | None |
| `strategies` | `pillar/strategies` | `cargo check-strategies` / `cargo test-strategies` | `brain-rag` (`/Users/hyper-dev/Developer/legacy-extract/brain-rag`) | None |
| `experience` | `pillar/experience` | `cargo check-experience` / `cargo test-experience` | None | None |

`shared` covers `Cargo.toml`, `Cargo.lock`, `budgets.toml`, `layering-baseline.toml`, `config/instrument_graph/**`, and shared protocol/bus crates.

### Mounting Scoped MCPs

Only mount RAG servers for pillars that require them so context windows remain lean:
- **Claude Code**: pass `--mcp-config <pillar-mcp.json> --strict-mcp-config` when running scoped sessions on `data`, `execution`, `research`, or `strategies`.
- **Codex CLI / Grok CLI**: register `exchanges-rag` or `brain-rag` via `codex mcp` or `grok mcp` scoped to the corresponding `pillars/<name>` working directory.
- **ML and Spark Python Workers**: activate `/Users/hyper-dev/Developer/ml-envs/ml-lab/bin/python` for `pillar/ml` (PyTorch MPS) and `/Users/hyper-dev/Developer/ml-envs/llm-lab/bin/python` for `pillar/spark` (MLX local inference).

## 4. Provider Permission Profiles and macOS Seatbelt Sandboxing

`config/providers/{grok,codex,claude}.json` define `pillar-writer` and `pillar-reader` alongside `safe`, `trusted`, and `yolo`:

| Provider | `pillar-writer` Flags | `pillar-reader` Flags |
|---|---|---|
| `grok` | `--permission-mode acceptEdits` | `--permission-mode plan --disallowed-tools Edit,Write` |
| `codex` | `--sandbox workspace-write --ask-for-approval on-request` | `--sandbox read-only` |
| `claude` | `--permission-mode acceptEdits` | `--permission-mode plan --disallowedTools Edit,Write` |

### Optional Grok macOS Seatbelt Profile (`--sandbox hydrogen-writer`)

`grok.json` keeps `pillar-writer` portable across macOS and Linux by omitting custom sandbox profile names from the tracked manifest. On macOS hosts where `/Users/hyper-dev/.grok/sandbox.toml` defines `[profiles.hydrogen-writer]`, enable Seatbelt confinement via `GROK_SANDBOX` or explicit CLI flag:

```sh
export GROK_SANDBOX=hydrogen-writer
# or per session:
grok --permission-mode acceptEdits --sandbox hydrogen-writer
```

Verify discovered settings for a pillar directory at any time with `grok inspect`.

## 5. Deterministic Rust Verification and Zed ACP (`agent-workspaces-zed`)

### Standalone Pillar Verification

Run `examples/verifiers/hydrogen_pillar_verifier.py` directly against any clean or in-progress pillar checkout:

```sh
# Fast iteration check (cargo check-<pillar> + cargo test-<pillar>)
python3 /Users/hyper-dev/Developer/ai-workflows/examples/verifiers/hydrogen_pillar_verifier.py \
  --pillar spark --stage execute \
  --worktree /Users/hyper-dev/Developer/in-review/pillars/spark

# Full pre-integration gate (+ cargo xtask layering, cargo xtask budgets, git diff --check)
python3 /Users/hyper-dev/Developer/ai-workflows/examples/verifiers/hydrogen_pillar_verifier.py \
  --pillar spark --stage verify \
  --worktree /Users/hyper-dev/Developer/in-review/pillars/spark
```

The verifier enforces `CARGO_INCREMENTAL=0` and `RUSTC_WRAPPER=/opt/homebrew/bin/sccache`, emits structured JSON on stdout, and exits `0` (accepted), `1` (gate rejection), or `2` (configuration/infrastructure error).

### Zed-Native Candidate Workflow (`agent-workspaces-zed`)

Drive isolated candidate attempts from Zed's agent panel against a clean `pillar/<name>` checkout without mutating your branch HEAD until verified:

```sh
# 1. Initialize frozen task contract outside the Hydrogen checkout
python3 /Users/hyper-dev/Developer/ai-workflows/bin/agent-workspaces-zed init \
  /Users/hyper-dev/Developer/in-review/pillars/spark \
  /tmp/aw-zed-spark-task \
  --brief /tmp/spark-brief.txt \
  --verifier /Users/hyper-dev/Developer/ai-workflows/examples/verifiers/hydrogen_pillar_verifier.py \
  --max-attempts 3 --max-active 1 --timeout 600

# 2. Prepare an attempt and dispatch the returned prompt to a Zed subagent
python3 /Users/hyper-dev/Developer/ai-workflows/bin/agent-workspaces-zed prepare \
  /tmp/aw-zed-spark-task --model claude-sonnet-5-5

# 3. Record the returned Zed session ID and run the frozen Hydrogen verifier
HYDROGEN_PILLAR=spark python3 /Users/hyper-dev/Developer/ai-workflows/bin/agent-workspaces-zed finish \
  /tmp/aw-zed-spark-task 000001 \
  --session-id ZED_SESSION_ID --report /tmp/spark-worker-report.txt

# 4. Inspect verification status and artifact integrity hashes
python3 /Users/hyper-dev/Developer/ai-workflows/bin/agent-workspaces-zed status /tmp/aw-zed-spark-task
```

If `HYDROGEN_PILLAR` is not set in the environment, `hydrogen_pillar_verifier.py` automatically infers the target pillar(s) from the files changed between `baseline_commit` and `output_commit` using the seam rules in `config/repos/trading-system.json`.
