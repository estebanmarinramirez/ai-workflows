use std::env;
use std::fs::{self, OpenOptions};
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
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::mpsc;

use crate::action::{Action, Effect, VerifierRunSummary, VerifierStage, WorkspaceLaunchSpec};
use crate::discovery::{
    discover_workspace_snapshot, home_dir, locate_ai_workflows_root, persist_saved_theme,
    persist_tui_prefs,
};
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
            "    --dump-state        Print discovered repository, pillar, and session state (JSON) and exit\n",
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
                fs::create_dir_all(parent).wrap_err_with(|| {
                    format!("failed to create log directory {}", parent.display())
                })?;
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

fn write_stdout_graceful(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
        Err(e) => return Err(e).wrap_err("failed writing to stdout"),
    }
    match out.flush() {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e).wrap_err("failed flushing stdout"),
    }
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
        return write_stdout_graceful(CliArgs::usage_text());
    }
    if cli.show_version {
        return write_stdout_graceful(&format!("aw-tui {}\n", env!("CARGO_PKG_VERSION")));
    }

    let interactive = !cli.dump_keymap && !cli.dump_state;
    init_logging(&cli, interactive)?;

    if cli.dump_keymap {
        return write_stdout_graceful(&format_keymap_dump());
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
            "sessions": snap.sessions,
            "providers": snap.providers,
            "tasks": snap.tasks,
        });
        let formatted = format!("{}\n", serde_json::to_string_pretty(&payload)?);
        return write_stdout_graceful(&formatted);
    }

    tracing::info!(
        repo = ?cli.repo,
        pillar = ?cli.pillar,
        "starting interactive aw-tui cockpit"
    );

    loop {
        let handoff = run_tui_loop(cli.repo.clone(), cli.pillar.clone()).await?;
        match handoff {
            Some(spec) => {
                let inside_tmux = env::var_os("TMUX").is_some();
                execute_foreground_workspaces_open(spec)?;
                if inside_tmux {
                    break;
                }
            }
            None => break,
        }
    }
    Ok(())
}

async fn run_tui_loop(
    explicit_repo: Option<PathBuf>,
    explicit_pillar: Option<String>,
) -> Result<Option<WorkspaceLaunchSpec>> {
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

    let mut pending_handoff: Option<WorkspaceLaunchSpec> = None;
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
                    state.tick_count = state.tick_count.wrapping_add(1);
                    if state.verifier.active_run_id.is_some() {
                        Some(Action::Tick)
                    } else {
                        if state.mode == crate::action::InputMode::Normal
                            && state.tick_count.is_multiple_of(12)
                        {
                            spawn_effect(
                                Effect::LoadSnapshot {
                                    explicit_repo: state.explicit_repo.clone(),
                                    explicit_pillar: state.explicit_pillar.clone(),
                                },
                                action_tx.clone(),
                            );
                        }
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
                        Effect::SaveTuiPrefs { prefs } => {
                            if let Err(err) = persist_tui_prefs(&prefs) {
                                tracing::warn!(error = %err, "failed to persist tui-prefs.json");
                            }
                        }
                        Effect::LaunchWorkspace { spec } if spec.attach => {
                            pending_handoff = Some(spec);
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
    let draw_res = terminal
        .draw(|frame| ui::draw(frame, state, geom))
        .map(|_| ());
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
                let res =
                    tokio::task::spawn_blocking(move || persist_saved_theme(&theme_name)).await;
                if let Ok(Err(err)) = res {
                    tracing::warn!(error = %err, "failed to persist theme preference");
                }
            });
        }
        Effect::SaveTuiPrefs { prefs } => {
            tokio::spawn(async move {
                let res = tokio::task::spawn_blocking(move || persist_tui_prefs(&prefs)).await;
                if let Ok(Err(err)) = res {
                    tracing::warn!(error = %err, "failed to persist tui-prefs.json");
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
        Effect::LaunchWorkspace { spec } if !spec.attach => {
            tokio::spawn(async move {
                let res = run_workspaces_open_detached(&spec).await;
                let _ = tx.send(Action::CockpitLaunched(res));
            });
        }
        Effect::CopySessionId { session_id } => {
            tokio::spawn(async move {
                let res = copy_to_system_clipboard(&session_id).await;
                let _ = tx.send(Action::ClipboardCopied(res));
            });
        }
        Effect::KillTmuxSession {
            tmux_session,
            session_id,
        } => {
            tokio::spawn(async move {
                let res = kill_tmux_session_async(&tmux_session, &session_id).await;
                let _ = tx.send(Action::SessionKilled(res));
            });
        }
        Effect::StartFeature {
            repo_path,
            slug,
            pillars,
            objective,
        } => {
            tokio::spawn(async move {
                let res = run_feature_command(vec![
                    "feature".to_string(),
                    "start".to_string(),
                    repo_path.display().to_string(),
                    "--slug".to_string(),
                    slug,
                    "--pillars".to_string(),
                    pillars.join(","),
                    "--objective".to_string(),
                    objective,
                    "--json".to_string(),
                ])
                .await;
                let _ = tx.send(Action::FeatureCommandCompleted(res));
            });
        }
        Effect::RunFeatureVerify { repo_path, slug } => {
            tokio::spawn(async move {
                let res = run_feature_command(vec![
                    "feature".to_string(),
                    "verify".to_string(),
                    slug,
                    "--repo".to_string(),
                    repo_path.display().to_string(),
                    "--json".to_string(),
                ])
                .await;
                let _ = tx.send(Action::FeatureCommandCompleted(res));
            });
        }
        Effect::RunFeatureLand { repo_path, slug } => {
            tokio::spawn(async move {
                let res = run_feature_command(vec![
                    "feature".to_string(),
                    "land".to_string(),
                    slug,
                    "--repo".to_string(),
                    repo_path.display().to_string(),
                    "--ff-clean-pillars".to_string(),
                    "--json".to_string(),
                ])
                .await;
                let _ = tx.send(Action::FeatureCommandCompleted(res));
            });
        }
        Effect::LaunchWorkspace { .. } | Effect::Quit => {}
    }
}

fn feature_agent_binary() -> (PathBuf, Option<PathBuf>) {
    if let Some(root) = locate_ai_workflows_root() {
        let bin = root.join("bin/agent-workspaces");
        let lib = root.join("lib/core.sh");
        if bin.is_file() {
            let aw_lib = if lib.is_file() { Some(lib) } else { None };
            return (bin, aw_lib);
        }
    }
    (resolve_aw_binary("agent-workspaces", false), None)
}

async fn run_feature_command(args: Vec<String>) -> std::result::Result<String, String> {
    let (bin, aw_lib) = feature_agent_binary();
    let mut cmd = TokioCommand::new(&bin);
    cmd.args(&args);
    if let Some(lib) = aw_lib {
        cmd.env("AW_LIB", lib);
    }
    let output = cmd.output().await.map_err(|err| format!("{}: {err}", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if output.status.success() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&stdout) {
            let slug = value.get("slug").and_then(|item| item.as_str()).unwrap_or("feature");
            let status = value
                .get("status")
                .and_then(|item| item.as_str())
                .unwrap_or("ok");
            return Ok(format!("{slug} {status}"));
        }
        Ok("feature command completed".to_string())
    } else {
        let line = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("feature command failed");
        Err(line.to_string())
    }
}

async fn copy_to_system_clipboard(session_id: &str) -> std::result::Result<String, String> {
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("pbcopy", &[]),
        ]
    };

    let mut last_err = "no clipboard utility found (pbcopy/wl-copy/xclip)".to_string();
    for &(bin, args) in candidates {
        let mut child = match TokioCommand::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("{bin}: {e}");
                continue;
            }
        };

        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(session_id.as_bytes()).await {
                last_err = format!("{bin} write: {e}");
                continue;
            }
        }

        match child.wait().await {
            Ok(status) if status.success() => return Ok(session_id.to_string()),
            Ok(status) => {
                last_err = format!("{bin} exited with {status}");
            }
            Err(e) => {
                last_err = format!("{bin} wait: {e}");
            }
        }
    }
    Err(last_err)
}

async fn kill_tmux_session_async(
    tmux_session: &str,
    session_id: &str,
) -> std::result::Result<String, String> {
    if let Some(workspace_id) = tmux_session.strip_prefix("workspace:") {
        let list_out = TokioCommand::new("tmux")
            .args(["list-sessions", "-F", "#{session_name}\t#{@aw_workspace_id}"])
            .output()
            .await
            .map_err(|e| format!("failed to list tmux sessions: {e}"))?;

        let mut matched: Vec<String> = Vec::new();
        if list_out.status.success() {
            for line in String::from_utf8_lossy(&list_out.stdout).lines() {
                let mut parts = line.split('\t');
                let s_name = parts.next().unwrap_or("").trim();
                let s_wid = parts.next().unwrap_or("").trim();
                if !s_name.is_empty() && s_wid == workspace_id {
                    matched.push(s_name.to_string());
                }
            }
        }

        for s in &matched {
            let exact = format!("={s}");
            let _ = TokioCommand::new("tmux")
                .args(["send-keys", "-t", &exact, "C-c"])
                .output()
                .await;
        }
        if !matched.is_empty() {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        let mut killed = 0usize;
        for s in &matched {
            let exact = format!("={s}");
            if let Ok(out) = TokioCommand::new("tmux")
                .args(["kill-session", "-t", &exact])
                .output()
                .await
            {
                if out.status.success() {
                    killed += 1;
                }
            }
        }

        let aw_bin = resolve_aw_binary("agent-workspaces", false);
        let _ = TokioCommand::new(&aw_bin)
            .args(["monitor-stop", workspace_id])
            .stdin(Stdio::null())
            .env("PATH", enriched_path_env())
            .output()
            .await;

        return Ok(format!(
            "Ended {killed} live tmux session(s) for '{workspace_id}' (worktree and saved Session IDs preserved)."
        ));
    }

    // Record workspace_id before killing so we can clean up an empty wrapper panel if needed.
    let exact_target = format!("={tmux_session}");
    let wid_out = TokioCommand::new("tmux")
        .args(["show-option", "-qv", "-t", &exact_target, "@aw_workspace_id"])
        .output()
        .await
        .ok();
    let parent_wid = wid_out
        .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()))
        .filter(|s| !s.is_empty());

    let _ = TokioCommand::new("tmux")
        .args(["send-keys", "-t", &exact_target, "C-c"])
        .output()
        .await;
    let out = TokioCommand::new("tmux")
        .args(["kill-session", "-t", &exact_target])
        .output()
        .await
        .map_err(|e| format!("failed to run tmux kill-session: {e}"))?;

    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }

    // If no worker/orchestrator sessions remain for parent_wid, close its empty panel wrapper too.
    if let Some(ref wid) = parent_wid {
        if let Ok(rem_out) = TokioCommand::new("tmux")
            .args([
                "list-sessions",
                "-F",
                "#{session_name}\t#{@aw_workspace_id}\t#{@aw_role}",
            ])
            .output()
            .await
        {
            if rem_out.status.success() {
                let mut workers_left = 0usize;
                let mut orphan_panels: Vec<String> = Vec::new();
                for line in String::from_utf8_lossy(&rem_out.stdout).lines() {
                    let parts: Vec<&str> = line.split('\t').collect();
                    let s_name = parts.first().copied().unwrap_or("").trim();
                    let s_wid = parts.get(1).copied().unwrap_or("").trim();
                    let s_role = parts.get(2).copied().unwrap_or("").trim();
                    if s_wid == wid && !s_name.is_empty() {
                        if s_role == "panel" {
                            orphan_panels.push(s_name.to_string());
                        } else {
                            workers_left += 1;
                        }
                    }
                }
                if workers_left == 0 {
                    for p in orphan_panels {
                        let exact_p = format!("={p}");
                        let _ = TokioCommand::new("tmux")
                            .args(["kill-session", "-t", &exact_p])
                            .output()
                            .await;
                    }
                    let aw_bin = resolve_aw_binary("agent-workspaces", false);
                    let _ = TokioCommand::new(&aw_bin)
                        .args(["monitor-stop", wid])
                        .stdin(Stdio::null())
                        .env("PATH", enriched_path_env())
                        .output()
                        .await;
                }
            }
        }
    }

    Ok(format!(
        "Ended live tmux session '{tmux_session}' (saved history for '{session_id}' preserved)."
    ))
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
        .arg("--enforce-seam")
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
    let home_bin = home_dir().join(".local/bin").join(bin_name);
    if home_bin.is_file() {
        return home_bin;
    }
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
    PathBuf::from(bin_name)
}

fn enriched_path_env() -> String {
    let dirs = crate::providers::candidate_bin_dirs(&home_dir());
    env::join_paths(dirs)
        .ok()
        .and_then(|os| os.into_string().ok())
        .unwrap_or_else(|| env::var("PATH").unwrap_or_default())
}

fn workspaces_open_supports_modes(open_bin: &Path) -> bool {
    if let Ok(content) = fs::read_to_string(open_bin) {
        content.contains("--mode")
    } else {
        true
    }
}

fn resolve_compatible_args(open_bin: &Path, spec: &WorkspaceLaunchSpec) -> Vec<String> {
    if workspaces_open_supports_modes(open_bin) {
        return spec.to_args();
    }
    // Pre-install compatibility fallback if workspaces-open has not been upgraded yet
    let mut fallback = vec![spec.repo_path.display().to_string()];
    if let Some(ref p) = spec.pillar {
        fallback.push("--pillar".to_string());
        fallback.push(p.clone());
    } else if let Some(ref s) = spec.set_name {
        fallback.push(s.clone());
    }
    if !spec.attach {
        fallback.push("--no-attach".to_string());
    }
    fallback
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

    let prompt_dispatcher = env::var("AW_PROMPT_DISPATCHER")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir().join(".local/bin/agent-workspaces-prompt"));

    let mut args = base_args.clone();
    let staged_mode = !prompt_dispatcher.is_file();
    if staged_mode {
        args.push("--prepare-only".to_string());
    }

    let mut cmd = TokioCommand::new(&aw_bin);
    cmd.args(&args)
        .current_dir(repo_path)
        .env("PATH", enriched_path_env());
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
        let mut prep_args = base_args;
        prep_args.push("--prepare-only".to_string());
        let mut fallback_cmd = TokioCommand::new(&aw_bin);
        fallback_cmd
            .args(&prep_args)
            .current_dir(repo_path)
            .env("PATH", enriched_path_env());
        if let Some(root) = locate_ai_workflows_root() {
            fallback_cmd.env("AW_LIB", root.join("lib/core.sh"));
        }
        let prep_out = fallback_cmd
            .output()
            .await
            .map_err(|e| format!("fallback --prepare-only failed: {e}"))?;
        if prep_out.status.success() {
            Ok("staged via --prepare-only (press Enter to configure and launch workers)".to_string())
        } else {
            Err(String::from_utf8_lossy(&prep_out.stderr).trim().to_string())
        }
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

async fn run_workspaces_open_detached(
    spec: &WorkspaceLaunchSpec,
) -> std::result::Result<String, String> {
    let open_bin = resolve_aw_binary("workspaces-open", true);
    let args = resolve_compatible_args(&open_bin, spec);
    let mut cmd = TokioCommand::new(&open_bin);
    cmd.args(&args).env("PATH", enriched_path_env());
    if let Some(root) = locate_ai_workflows_root() {
        cmd.env("AW_LIB", root.join("lib/core.sh"));
    }

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("failed to run {}: {e}", open_bin.display()))?;
    if output.status.success() {
        let target = spec
            .pillar
            .as_deref()
            .or(spec.set_name.as_deref())
            .unwrap_or("default");
        Ok(format!(
            "Prepared detached tmux workspace for '{target}' ({} mode).",
            spec.mode
        ))
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn execute_foreground_workspaces_open(spec: WorkspaceLaunchSpec) -> Result<()> {
    if spec.attach_live_only {
        if let Some(ref tmux_sess) = spec.direct_tmux_session {
            let exact_sess = format!("={tmux_sess}");
            let check = std::process::Command::new("tmux")
                .args(["has-session", "-t", &exact_sess])
                .status();
            if matches!(check, Ok(st) if st.success()) {
                let status = if env::var_os("TMUX").is_some() {
                    std::process::Command::new("tmux")
                        .args(["switch-client", "-t", &exact_sess])
                        .status()
                } else {
                    std::process::Command::new("tmux")
                        .args(["attach-session", "-t", &exact_sess])
                        .status()
                }
                .wrap_err_with(|| format!("failed to attach tmux session {tmux_sess}"))?;
                if status.success() {
                    return Ok(());
                }
            }
        }
    }

    let open_bin = resolve_aw_binary("workspaces-open", true);
    let args = resolve_compatible_args(&open_bin, &spec);
    let mut cmd = std::process::Command::new(&open_bin);
    cmd.args(&args).env("PATH", enriched_path_env());
    if let Some(root) = locate_ai_workflows_root() {
        cmd.env("AW_LIB", root.join("lib/core.sh"));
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
