use std::env;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use color_eyre::eyre::{eyre, Result, WrapErr};
use crossterm::cursor;
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, Event as CrosstermEvent, EventStream,
    KeyEventKind,
};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate,
    EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use futures_util::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::mpsc;

use crate::action::{Action, Effect, VerifierRunSummary, VerifierStage};
use crate::discovery::{discover_workspace_snapshot, locate_ai_workflows_root, persist_saved_theme};
use crate::keymap::{format_keymap_dump, resolve_key};
use crate::state::AppState;
use crate::ui::{self, FrameGeometry};
use crate::update::update;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    pub repo: Option<PathBuf>,
    pub pillar: Option<String>,
    pub dump_keymap: bool,
    pub dump_state: bool,
    pub log_file: Option<PathBuf>,
    pub show_help: bool,
    pub show_version: bool,
}

impl CliArgs {
    pub fn parse_from<I, S>(args: I) -> std::result::Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Self::default();
        let mut iter = args.into_iter();
        // Skip argv[0]
        let _ = iter.next();

        while let Some(raw) = iter.next() {
            let arg = raw.as_ref();
            match arg {
                "-h" | "--help" => out.show_help = true,
                "-V" | "--version" => out.show_version = true,
                "--dump-keymap" => out.dump_keymap = true,
                "--dump-state" => out.dump_state = true,
                "--repo" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--repo requires a PATH argument".to_string())?;
                    out.repo = Some(PathBuf::from(val.as_ref()));
                }
                "--pillar" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--pillar requires a NAME argument".to_string())?;
                    out.pillar = Some(val.as_ref().to_string());
                }
                "--log-file" => {
                    let val = iter
                        .next()
                        .ok_or_else(|| "--log-file requires a PATH argument".to_string())?;
                    out.log_file = Some(PathBuf::from(val.as_ref()));
                }
                _ if arg.starts_with("--repo=") => {
                    out.repo = Some(PathBuf::from(&arg["--repo=".len()..]));
                }
                _ if arg.starts_with("--pillar=") => {
                    out.pillar = Some(arg["--pillar=".len()..].to_string());
                }
                _ if arg.starts_with("--log-file=") => {
                    out.log_file = Some(PathBuf::from(&arg["--log-file=".len()..]));
                }
                other => {
                    return Err(format!("unknown option: {other}"));
                }
            }
        }
        Ok(out)
    }

    pub fn usage_text() -> &'static str {
        concat!(
            "aw-tui ",
            env!("CARGO_PKG_VERSION"),
            "\n",
            "Terminal cockpit for Agent Workspaces and Hydrogen 9-pillar checkouts\n\n",
            "USAGE:\n",
            "    aw-tui [OPTIONS]\n\n",
            "OPTIONS:\n",
            "    --repo <PATH>       Target repository checkout path\n",
            "    --pillar <NAME>     Pre-select Hydrogen pillar (platform, research, ml, spark,\n",
            "                        data, ledger, execution, strategies, experience)\n",
            "    --dump-keymap       Print declarative keybinding table (TSV) and exit\n",
            "    --dump-state        Print discovered repository and pillar state (JSON) and exit\n",
            "    --log-file <PATH>   Write structured tracing diagnostics to file\n",
            "    -h, --help          Print help information\n",
            "    -V, --version       Print version\n"
        )
    }
}

pub fn restore_terminal_raw() {
    let _ = disable_raw_mode();
    let mut stderr = io::stderr();
    let _ = execute!(
        stderr,
        EndSynchronizedUpdate,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        cursor::Show
    );
    let _ = stderr.flush();
}

pub fn install_error_hooks() -> Result<()> {
    let (panic_hook, eyre_hook) = color_eyre::config::HookBuilder::default()
        .panic_section(concat!("aw-tui version ", env!("CARGO_PKG_VERSION")))
        .into_hooks();
    eyre_hook.install()?;
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal_raw();
        eprintln!("{}", panic_hook.panic_report(panic_info));
    }));
    Ok(())
}

fn init_logging(cli: &CliArgs, interactive_tui: bool) -> Result<()> {
    let log_path = cli
        .log_file
        .clone()
        .or_else(|| env::var("AW_TUI_LOG_FILE").ok().map(PathBuf::from));

    if let Some(path) = log_path {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .wrap_err_with(|| format!("failed to create log directory {}", parent.display()))?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .wrap_err_with(|| format!("failed to open log file {}", path.display()))?;
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .try_init();
    } else if !interactive_tui && env::var("RUST_LOG").is_ok() {
        let filter = tracing_subscriber::EnvFilter::from_default_env();
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(io::stderr)
            .try_init();
    }
    Ok(())
}

struct PendingForegroundHandoff {
    repo_path: PathBuf,
    pillar: Option<String>,
    set_name: Option<String>,
}

pub async fn run_cli() -> Result<()> {
    install_error_hooks()?;

    let cli = match CliArgs::parse_from(env::args()) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{}", CliArgs::usage_text());
            std::process::exit(2);
        }
    };

    if cli.show_help {
        print!("{}", CliArgs::usage_text());
        return Ok(());
    }
    if cli.show_version {
        println!("aw-tui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let interactive = !cli.dump_keymap && !cli.dump_state;
    init_logging(&cli, interactive)?;

    if cli.dump_keymap {
        print!("{}", format_keymap_dump());
        return Ok(());
    }

    if cli.dump_state {
        let snap = tokio::task::spawn_blocking({
            let repo = cli.repo.clone();
            let pillar = cli.pillar.clone();
            move || discover_workspace_snapshot(repo, pillar)
        })
        .await?;
        let payload = serde_json::json!({
            "repositories": snap.repositories,
            "pillars": snap.pillars,
            "worktree_sets": snap.worktree_sets,
            "tasks": snap.tasks,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    tracing::info!(
        repo = ?cli.repo,
        pillar = ?cli.pillar,
        "starting interactive aw-tui cockpit"
    );

    let handoff = run_tui_loop(cli.repo, cli.pillar).await?;
    if let Some(target) = handoff {
        execute_foreground_workspaces_open(target)?;
    }
    Ok(())
}

async fn run_tui_loop(
    explicit_repo: Option<PathBuf>,
    explicit_pillar: Option<String>,
) -> Result<Option<PendingForegroundHandoff>> {
    enable_raw_mode().wrap_err("failed to enable terminal raw mode")?;
    let mut stdout = io::stdout();
    if let Err(err) = execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        cursor::Hide
    ) {
        restore_terminal_raw();
        return Err(err).wrap_err("failed to initialize alternate screen");
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(err) => {
            restore_terminal_raw();
            return Err(err).wrap_err("failed to create ratatui Terminal");
        }
    };

    let mut state = AppState::new(explicit_repo.clone(), explicit_pillar.clone());
    if let Ok(sz) = terminal.size() {
        state.terminal_size = (sz.width, sz.height);
    }
    let mut geom = FrameGeometry::default();

    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<Action>();

    // Trigger initial asynchronous workspace & pillar discovery without blocking first frame
    spawn_effect(
        Effect::LoadSnapshot {
            explicit_repo,
            explicit_pillar,
        },
        action_tx.clone(),
    );

    let mut event_stream = EventStream::new();
    let mut tick_interval = tokio::time::interval(Duration::from_millis(250));
    tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut pending_handoff: Option<PendingForegroundHandoff> = None;
    let mut dirty_frame = true;

    let loop_result: Result<()> = async {
        loop {
            if dirty_frame {
                render_synchronized(&mut terminal, &state, &mut geom)?;
                dirty_frame = false;
            }

            let next_action = tokio::select! {
                biased;
                Some(async_action) = action_rx.recv() => Some(async_action),
                maybe_ev = event_stream.next() => {
                    match maybe_ev {
                        Some(Ok(CrosstermEvent::Key(key))) if key.kind == KeyEventKind::Press => {
                            resolve_key(state.mode, key)
                        }
                        Some(Ok(CrosstermEvent::Paste(text))) => Some(Action::Paste(text)),
                        Some(Ok(CrosstermEvent::Resize(w, h))) => Some(Action::Resize(w, h)),
                        Some(Ok(_)) => None,
                        Some(Err(err)) => {
                            tracing::warn!(error = %err, "crossterm event stream error");
                            None
                        }
                        None => Some(Action::Quit),
                    }
                }
                _ = tick_interval.tick() => {
                    if state.verifier.active_run_id.is_some() {
                        Some(Action::Tick)
                    } else {
                        state.tick_count = state.tick_count.wrapping_add(1);
                        None
                    }
                }
            };

            if let Some(action) = next_action {
                dirty_frame = true;
                let effects = update(&mut state, action);
                for effect in effects {
                    match effect {
                        Effect::Quit => {
                            return Ok(());
                        }
                        Effect::OpenTmuxCockpit {
                            repo_path,
                            pillar,
                            set_name,
                            attach: true,
                        } => {
                            pending_handoff = Some(PendingForegroundHandoff {
                                repo_path,
                                pillar,
                                set_name,
                            });
                            return Ok(());
                        }
                        other => spawn_effect(other, action_tx.clone()),
                    }
                }
                if state.should_quit {
                    return Ok(());
                }
            }
        }
    }
    .await;

    let _ = execute!(
        terminal.backend_mut(),
        EndSynchronizedUpdate,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        cursor::Show
    );
    let _ = disable_raw_mode();
    let _ = terminal.show_cursor();

    loop_result?;
    Ok(pending_handoff)
}

fn render_synchronized(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &AppState,
    geom: &mut FrameGeometry,
) -> Result<()> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate)
        .wrap_err("failed to begin DEC ?2026 synchronized update")?;
    let draw_res = terminal.draw(|frame| ui::draw(frame, state, geom)).map(|_| ());
    let end_res = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
    draw_res.wrap_err("ratatui frame draw failed")?;
    end_res.wrap_err("failed to end DEC ?2026 synchronized update")?;
    Ok(())
}

fn spawn_effect(effect: Effect, tx: mpsc::UnboundedSender<Action>) {
    match effect {
        Effect::LoadSnapshot {
            explicit_repo,
            explicit_pillar,
        } => {
            tokio::spawn(async move {
                if let Ok(snap) = tokio::task::spawn_blocking(move || {
                    discover_workspace_snapshot(explicit_repo, explicit_pillar)
                })
                .await
                {
                    let _ = tx.send(Action::SnapshotLoaded(Box::new(snap)));
                }
            });
        }
        Effect::SaveTheme { theme_name } => {
            tokio::spawn(async move {
                let res = tokio::task::spawn_blocking(move || persist_saved_theme(&theme_name)).await;
                if let Ok(Err(err)) = res {
                    tracing::warn!(error = %err, "failed to persist theme preference");
                }
            });
        }
        Effect::RunVerifier {
            run_id,
            pillar,
            stage,
            worktree,
            verifier_script,
            repo_config,
        } => {
            tokio::spawn(async move {
                run_verifier_async(
                    run_id,
                    pillar,
                    stage,
                    worktree,
                    verifier_script,
                    repo_config,
                    tx,
                )
                .await;
            });
        }
        Effect::DispatchTask {
            repo_path,
            pillar,
            workspace_id,
            template,
            lead,
            seam,
            difficulty,
            objective,
        } => {
            tokio::spawn(async move {
                let res = run_dispatch_async(
                    &repo_path,
                    pillar.as_deref(),
                    &workspace_id,
                    &template,
                    &lead,
                    &seam,
                    &difficulty,
                    &objective,
                )
                .await;
                let _ = tx.send(Action::DispatchCompleted(res));
            });
        }
        Effect::OpenTmuxCockpit {
            repo_path,
            pillar,
            set_name,
            attach: false,
        } => {
            tokio::spawn(async move {
                let res =
                    run_workspaces_open_detached(&repo_path, pillar.as_deref(), set_name.as_deref())
                        .await;
                let _ = tx.send(Action::CockpitLaunched(res));
            });
        }
        Effect::OpenTmuxCockpit { attach: true, .. } | Effect::Quit => {}
    }
}

async fn run_verifier_async(
    run_id: u64,
    pillar: String,
    stage: VerifierStage,
    worktree: PathBuf,
    verifier_script: PathBuf,
    repo_config: Option<PathBuf>,
    tx: mpsc::UnboundedSender<Action>,
) {
    let mut cmd = TokioCommand::new("python3");
    cmd.arg(&verifier_script)
        .arg("--pillar")
        .arg(&pillar)
        .arg("--stage")
        .arg(stage.as_str())
        .arg("--worktree")
        .arg(&worktree)
        .env("CARGO_INCREMENTAL", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(cfg) = repo_config {
        if cfg.is_file() {
            cmd.arg("--config").arg(cfg);
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            let summary = VerifierRunSummary {
                pillar,
                stage: stage.as_str().to_string(),
                worktree: worktree.display().to_string(),
                accepted: false,
                valid: false,
                exit_code: 2,
                failed_step: None,
                error: Some(format!(
                    "failed to spawn python3 {}: {err}",
                    verifier_script.display()
                )),
                steps: Vec::new(),
            };
            let _ = tx.send(Action::VerifierCompleted { run_id, summary });
            return;
        }
    };

    let stderr_handle = child.stderr.take().map(|stderr| {
        let tx_stderr = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx_stderr.send(Action::VerifierLineReceived { run_id, line });
            }
        })
    });

    let stdout_handle = child.stdout.take().map(|stdout| {
        tokio::spawn(async move {
            let mut buf = String::new();
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                buf.push_str(&line);
                buf.push('\n');
            }
            buf
        })
    });

    let status_res = child.wait().await;
    if let Some(h) = stderr_handle {
        let _ = h.await;
    }
    let stdout_text = if let Some(h) = stdout_handle {
        h.await.unwrap_or_default()
    } else {
        String::new()
    };

    let raw_code = status_res.ok().and_then(|s| s.code()).unwrap_or(2);
    let summary = match serde_json::from_str::<VerifierRunSummary>(stdout_text.trim()) {
        Ok(parsed) => {
            for step in &parsed.steps {
                let tag = if step.exit_code == Some(0) {
                    "PASS"
                } else {
                    "FAIL"
                };
                let _ = tx.send(Action::VerifierLineReceived {
                    run_id,
                    line: format!(
                        "    [{tag}] {} ({:.2}s) :: {}",
                        step.name,
                        step.wall_seconds,
                        step.argv.join(" ")
                    ),
                });
            }
            parsed
        }
        Err(_) => {
            for l in stdout_text.lines() {
                let _ = tx.send(Action::VerifierLineReceived {
                    run_id,
                    line: l.to_string(),
                });
            }
            VerifierRunSummary {
                pillar,
                stage: stage.as_str().to_string(),
                worktree: worktree.display().to_string(),
                accepted: raw_code == 0,
                valid: raw_code != 2,
                exit_code: raw_code,
                failed_step: None,
                error: if raw_code == 0 {
                    None
                } else {
                    Some("verifier exited without structured JSON report".to_string())
                },
                steps: Vec::new(),
            }
        }
    };

    let _ = tx.send(Action::VerifierCompleted { run_id, summary });
}

fn resolve_aw_binary(bin_name: &str, portable: bool) -> PathBuf {
    if let Some(root) = locate_ai_workflows_root() {
        let candidate = if portable {
            root.join("compat/portable").join(bin_name)
        } else {
            root.join("bin").join(bin_name)
        };
        if candidate.is_file() {
            return candidate;
        }
    }
    let home_bin = crate::discovery::home_dir()
        .join(".local/bin")
        .join(bin_name);
    if home_bin.is_file() {
        return home_bin;
    }
    PathBuf::from(bin_name)
}

#[allow(clippy::too_many_arguments)]
async fn run_dispatch_async(
    repo_path: &Path,
    pillar: Option<&str>,
    workspace_id: &str,
    template: &str,
    lead: &str,
    seam: &str,
    difficulty: &str,
    objective: &str,
) -> std::result::Result<String, String> {
    let aw_bin = resolve_aw_binary("agent-workspaces", false);
    let mut base_args: Vec<String> = vec!["dispatch".to_string()];
    if let Some(p) = pillar {
        base_args.push("--pillar".to_string());
        base_args.push(p.to_string());
    } else if !workspace_id.is_empty() {
        base_args.push("--workspace".to_string());
        base_args.push(workspace_id.to_string());
    }
    base_args.extend([
        "--template".to_string(),
        template.to_string(),
        "--lead".to_string(),
        lead.to_string(),
        "--seam".to_string(),
        seam.to_string(),
        "--difficulty".to_string(),
        difficulty.to_string(),
        "--objective".to_string(),
        objective.to_string(),
    ]);

    // Check whether prompt dispatcher exists; otherwise stage deterministically with --prepare-only
    let prompt_dispatcher = env::var("AW_PROMPT_DISPATCHER")
        .map(PathBuf::from)
        .unwrap_or_else(|_| crate::discovery::home_dir().join(".local/bin/agent-workspaces-prompt"));

    let mut args = base_args.clone();
    let staged_mode = !prompt_dispatcher.is_file();
    if staged_mode {
        args.push("--prepare-only".to_string());
    }

    let mut cmd = TokioCommand::new(&aw_bin);
    cmd.args(&args).current_dir(repo_path);
    if let Some(root) = locate_ai_workflows_root() {
        cmd.env("AW_LIB", root.join("lib/core.sh"));
    }

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("failed to execute {}: {e}", aw_bin.display()))?;

    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if staged_mode {
            Ok(format!("staged (--prepare-only): {stdout}"))
        } else {
            Ok(if stdout.is_empty() {
                "dispatched".to_string()
            } else {
                stdout
            })
        }
    } else if !staged_mode {
        // Fallback to --prepare-only if live tmux session is not yet open
        let mut prep_args = base_args;
        prep_args.push("--prepare-only".to_string());
        let mut fallback_cmd = TokioCommand::new(&aw_bin);
        fallback_cmd.args(&prep_args).current_dir(repo_path);
        if let Some(root) = locate_ai_workflows_root() {
            fallback_cmd.env("AW_LIB", root.join("lib/core.sh"));
        }
        let prep_out = fallback_cmd
            .output()
            .await
            .map_err(|e| format!("fallback --prepare-only failed: {e}"))?;
        if prep_out.status.success() {
            Ok("staged via --prepare-only (open cockpit with Enter/o to launch workers)".to_string())
        } else {
            Err(String::from_utf8_lossy(&prep_out.stderr).trim().to_string())
        }
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

async fn run_workspaces_open_detached(
    repo_path: &Path,
    pillar: Option<&str>,
    set_name: Option<&str>,
) -> std::result::Result<String, String> {
    let open_bin = resolve_aw_binary("workspaces-open", true);
    let mut cmd = TokioCommand::new(&open_bin);
    cmd.arg(repo_path);
    if let Some(p) = pillar {
        cmd.arg("--pillar").arg(p);
    } else if let Some(s) = set_name {
        cmd.arg(s);
    }
    cmd.arg("--no-attach");

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("failed to run {}: {e}", open_bin.display()))?;
    if output.status.success() {
        let target = pillar.or(set_name).unwrap_or("default");
        Ok(format!("Prepared detached tmux cockpit for '{target}'."))
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn execute_foreground_workspaces_open(target: PendingForegroundHandoff) -> Result<()> {
    let open_bin = resolve_aw_binary("workspaces-open", true);
    let mut cmd = std::process::Command::new(&open_bin);
    cmd.arg(&target.repo_path);
    if let Some(ref p) = target.pillar {
        cmd.arg("--pillar").arg(p);
    } else if let Some(ref s) = target.set_name {
        cmd.arg(s);
    }
    let status = cmd
        .status()
        .wrap_err_with(|| format!("failed to launch {}", open_bin.display()))?;
    if !status.success() {
        return Err(eyre!(
            "workspaces-open exited with non-zero status: {}",
            status
        ));
    }
    Ok(())
}
