# Hydrogen 9-Pillar macOS Operator Guide

This guide documents how to run Hydrogen's nine persistent pillar worktrees natively on Apple Silicon macOS using `aw-tui`, `workspaces`, `workspaces-open`, `agent-workspaces-zed`, deterministic Rust verifiers, and scoped per-pillar MCP/Python environments.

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

Launch the standalone Rust terminal cockpit (`crates/aw-tui`, installed to `~/.local/bin/aw-tui` by `make install-macos`):

```sh
aw-tui --repo /Users/hyper-dev/Developer/in-review/trading-system
aw-tui --repo /Users/hyper-dev/Developer/in-review/trading-system --pillar spark
aw-tui --dump-keymap
aw-tui --dump-state
```

Top-level navigation and responsive design:
- `1` / `2` / `3` / `4` (`Tab` / `Shift+Tab`): switch across `[1] Pillars`, `[2] Repos`, `[3] Sessions`, and `[4] Tasks`.
- Wide terminals (`>= 100` columns) render a side-by-side Master/Inspector cockpit; narrow terminals (`< 100` columns) automatically reflow into a stacked vertical layout.
- `/` or `Ctrl+P`: zero-allocation `nucleo-matcher` fuzzy filter on the active tab (pillars, repositories, live/saved sessions, or coordination tasks).
- `t` / `T`: open the 23-palette `panel-theme` picker with live preview or cycle themes directly.
- `F1` / `?`: inspect the keymap reference auto-generated from `KEYMAP`.

#### Interactive Launch & Session Configurator Modal (`Enter` / `o`, Quick Attach `a`)

Pressing `Enter` or `o` on any Pillar or Repository opens the **Launch & Session Configurator Modal** rather than immediately spawning a 4-pane grid:
- **Launch Mode**:
  - `Attach Live Session` (automatically offered first when a live `panel` tmux session already exists for the target; pressing `a` from the list attaches immediately without opening the modal).
  - `Solo (1 Agent)` **[Default]** (`--mode solo`): launches a single focused agent pane in the pillar or repository.
  - `Pair (Lead + Reviewer)` (`--mode pair`): launches 2 side-by-side panes (`pillar-writer` lead + `pillar-reader` reviewer).
  - `Swarm Grid (4 Panes: 3 Workers + Orchestrator)` (`--mode grid`): launches the full 2x2 multi-agent cockpit.
  - `Resume Saved Session` (`--mode solo --resume-session <id>`): resumes a discovered historical Session ID in the target directory.
- **First-Class Providers (`agy`, `claude`, `codex`, `grok`)**: dynamically reads `~/.config/agent-workspaces/providers/*.json` and checks executable availability across `~/.local/bin`, `/opt/homebrew/bin`, `~/.local/share/mise/shims`, `~/.cargo/bin`, and `PATH`. User selections persist in `~/.config/agent-workspaces/tui-prefs.json`.
- **Model, Reasoning Effort, and Permission Profile**: cycle provider-specific models (including verified Antigravity `agy` models such as `claude-sonnet-5-5-high`, `claude-opus-5-5-high`, `gemini-4-hydrogen-high`, `gemini-4-neon-high`, `gemini-4-carbon-high`, `gemini-3.8-flash-high`, and `gpt-oss-120b-medium`), reasoning effort (`default`, `low`, `medium`, `high`, `xhigh`, `max`), and permission profile (`pillar-writer`, `trusted`, `safe`, `pillar-reader`, `yolo`) with a live flag explanation.
- **Session Continuity & Live Command Preview**: choose `Fresh session`, `Continue latest` (`--continue`), or any discovered historical Session ID (`--resume-session <id>`), and inspect the exact `workspaces-open` command before pressing `Enter` (`d` toggles `--no-attach`).

#### Dedicated `[3] Sessions` Tab & Omarchy-Style Session IDs

`aw-tui` natively scans provider transcripts and session stores in `<10ms` across `agy` (`~/.gemini/antigravity-cli/brain/<uuid>/.system_generated/logs/transcript.jsonl`), `claude` (`~/.claude/projects/**/*.jsonl`), `codex` (`~/.codex/sessions/**/*.jsonl`), and `grok` (`~/.grok/sessions/*/*`), enriched with live tmux `@aw_provider_session_id` metadata (and compatible with `agent-workspaces sessions-list --json`):
- `/` fuzzy-filters sessions by Session ID, provider, pillar target, directory, or prompt summary.
- `g` toggles between current workspace/pillar sessions and global sessions across all repositories.
- `Enter` attaches to a `LIVE` tmux session or resumes a `SAVED` Session ID in tmux; `o` opens the Launch Configurator pre-populated with that Session ID.
- `y` copies the full `session_id` to the system clipboard (`pbcopy` on macOS, `wl-copy`/`xclip` on Linux).
- `x` opens a confirmation modal to end a live tmux session while preserving all conversation history on disk.

#### Tasks & Asynchronous Deterministic Verification (`[4] Tasks`, `d`, `c`, `v`)

- `d`: open the multi-line `tui-textarea` Task Dispatch Composer (`Ctrl+S` dispatches via `agent-workspaces dispatch`, `Ctrl+Z` / `Ctrl+R` undo/redo).
- `c` / `v`: run `hydrogen_pillar_verifier.py` asynchronously for `--stage execute` (`c`) or `--stage verify` (`v`) with live step verdicts and streaming logs.

### Interactive FZF Browser (`workspaces`)

Run `workspaces` (or `workspaces sessions`) from Ghostty or any macOS terminal:

```sh
workspaces
workspaces sessions
```

### Direct Tmux Cockpit (`workspaces-open`)

Open a pillar in `solo`, `pair`, or `grid` mode, or resume an exact Session ID (`Ctrl-a` prefix inside tmux: `Ctrl-a s` session ID inspector, `Ctrl-a t` theme selector, `Ctrl-a z` pane zoom, `Ctrl-a d` detach):

```sh
# Interactive wizard when invoked in a TTY without --yes/--mode:
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar spark

# Non-interactive Solo, Pair, Grid, or Resume by Session ID:
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar spark --yes --mode solo --providers agy --profile pillar-writer
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar execution --yes --mode pair --providers agy,claude
workspaces-open /Users/hyper-dev/Developer/in-review/trading-system --pillar ml --yes --mode solo --providers agy --resume-session 0d4c5ef4-bab5-419a-959e-c2b7b10c103a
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
- **Antigravity (`agy`) / Claude Code**: pass scoped workspace directories or `--mcp-config <pillar-mcp.json> --strict-mcp-config` when running scoped sessions on `data`, `execution`, `research`, or `strategies`.
- **Codex CLI / Grok CLI**: register `exchanges-rag` or `brain-rag` via `codex mcp` or `grok mcp` scoped to the corresponding `pillars/<name>` working directory.
- **ML and Spark Python Workers**: activate `/Users/hyper-dev/Developer/ml-envs/ml-lab/bin/python` for `pillar/ml` (PyTorch MPS) and `/Users/hyper-dev/Developer/ml-envs/llm-lab/bin/python` for `pillar/spark` (MLX local inference).

## 4. Provider Permission Profiles and macOS Seatbelt Sandboxing

`config/providers/{agy,claude,codex,grok}.json` define `pillar-writer` and `pillar-reader` alongside `safe`, `trusted`, and `yolo`:

| Provider | `pillar-writer` Flags | `pillar-reader` Flags |
|---|---|---|
| `agy` | `--mode accept-edits` | `--mode plan --sandbox` |
| `claude` | `--permission-mode acceptEdits` | `--permission-mode plan --disallowedTools Edit,Write` |
| `codex` | `--sandbox workspace-write --ask-for-approval on-request` | `--sandbox read-only` |
| `grok` | `--permission-mode acceptEdits` | `--permission-mode plan` |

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
