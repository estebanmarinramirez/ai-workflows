use std::collections::HashSet;
use std::path::PathBuf;

use aw_tui::action::{
    Action, DetailTab, Effect, InputMode, LaunchModeOption, VerifierRunSummary, VerifierStage,
    VerifierStepResult,
};
use aw_tui::discovery::compute_repo_hash;
use aw_tui::keymap::{format_keymap_dump, generate_help_rows, normalize_key, resolve_key, KEYMAP};
use aw_tui::providers::{load_tui_prefs, save_tui_prefs, TuiPrefs};
use aw_tui::runtime::CliArgs;
use aw_tui::sessions::{
    build_unified_sessions, is_emoji_char, parse_sessions_list_json, scan_saved_sessions,
    LiveTmuxPane, SessionLiveness, SessionRecord, SessionScanRoots, TmuxLiveState,
};
use aw_tui::state::{
    AppState, CoordinationTaskEntry, LaunchField, RoleStatusSummary, HYDROGEN_PILLAR_NAMES,
};
use aw_tui::theme::{rank_themes, THEMES};
use aw_tui::ui::{self, FrameGeometry};
use aw_tui::update::update;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::{Config as MatcherConfig, Matcher};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

#[test]
fn keymap_has_zero_duplicate_mode_key_bindings() {
    let mut seen = HashSet::new();
    for binding in KEYMAP {
        let (norm_code, norm_mods) = normalize_key(binding.code, binding.modifiers);
        let key = (binding.mode, norm_code, norm_mods);
        assert!(
            seen.insert(key),
            "duplicate keybinding detected in KEYMAP for mode={:?} key={} ({:?}, {:?})",
            binding.mode,
            binding.key_label,
            norm_code,
            norm_mods
        );
        assert!(
            !binding.key_label.trim().is_empty(),
            "empty key_label in KEYMAP"
        );
        assert!(
            !binding.description.trim().is_empty(),
            "empty description in KEYMAP"
        );
        assert!(
            !binding.description.chars().any(is_emoji_char),
            "emoji forbidden in KEYMAP description: {}",
            binding.description
        );
    }
}

#[test]
fn auto_generated_help_table_matches_keymap_one_to_one() {
    let rows = generate_help_rows();
    assert_eq!(
        rows.len(),
        KEYMAP.len(),
        "help table must contain every binding in KEYMAP"
    );

    for (row, binding) in rows.iter().zip(KEYMAP.iter()) {
        assert_eq!(row.mode, binding.mode.label());
        assert_eq!(row.category, binding.category);
        assert_eq!(row.key, binding.key_label);
        assert_eq!(row.description, binding.description);
    }

    let dump = format_keymap_dump();
    let lines: Vec<&str> = dump.lines().collect();
    assert_eq!(lines.len(), KEYMAP.len() + 1);
    assert_eq!(lines[0], "MODE\tCATEGORY\tKEY\tDESCRIPTION");
    for binding in KEYMAP {
        assert!(
            dump.contains(binding.description),
            "keymap dump missing description: {}",
            binding.description
        );
    }
}

#[test]
fn pressing_enter_opens_launch_configurator_modal_not_immediate_exec() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("ml".to_string()),
    );
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.selected_pillar().map(|p| p.name.as_str()), Some("ml"));

    // Resolve Enter key in Normal mode -> PrimaryEnter -> opens LaunchModal with ZERO effects
    let enter_action = resolve_key(
        InputMode::Normal,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    )
    .expect("Enter bound in Normal mode");
    let fx = update(&mut state, enter_action);
    assert!(
        fx.is_empty(),
        "Enter on Pillar must NOT immediately spawn workspaces-open; got {fx:?}"
    );
    assert_eq!(state.mode, InputMode::LaunchModal);
    assert_eq!(state.launch_modal.selected_mode(), LaunchModeOption::Solo);
    assert_eq!(state.launch_modal.pillar.as_deref(), Some("ml"));

    // Cancel with Esc
    update(&mut state, Action::CloseOverlay);
    assert_eq!(state.mode, InputMode::Normal);

    // Quick attach (`a`) when NO live session exists also opens LaunchModal safely
    let quick_action = resolve_key(
        InputMode::Normal,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
    )
    .expect("'a' bound in Normal mode");
    let quick_fx_idle = update(&mut state, quick_action);
    assert!(quick_fx_idle.is_empty());
    assert_eq!(state.mode, InputMode::LaunchModal);
    update(&mut state, Action::CloseOverlay);

    // When a live panel session DOES exist for pillar/ml, `a` attaches immediately!
    let ml_wid = state.selected_pillar().unwrap().workspace_id.clone();
    state
        .live_panel_by_wid
        .insert(ml_wid, "aw-demo-pillar-ml-panel".to_string());
    let quick_fx_live = update(&mut state, Action::QuickAttachOrConfigure);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(quick_fx_live.len(), 1);
    match &quick_fx_live[0] {
        Effect::LaunchWorkspace { spec } => {
            assert!(spec.attach_live_only);
            assert!(spec.attach);
            assert_eq!(spec.pillar.as_deref(), Some("ml"));
        }
        other => panic!("expected Effect::LaunchWorkspace for quick attach, got {other:?}"),
    }
}

#[test]
fn launch_configurator_modes_providers_and_resume_session_build_exact_commands() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/in-review/trading-system")),
        Some("ml".to_string()),
    );

    // Inject synthetic saved sessions for pillar/ml across agy and claude
    let ml_checkout = state.selected_pillar().unwrap().checkout_path.clone();
    state.sessions.push(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "claude".to_string(),
        session_id: "claude-sid-99887766".to_string(),
        has_provider_sid: true,
        directory: ml_checkout.clone(),
        target_label: "pillar/ml".to_string(),
        workspace_id: None,
        branch: Some("pillar/ml".to_string()),
        updated_at: "2026-11-30 18:10".to_string(),
        sort_epoch_secs: 1_764_526_200,
        title: "Audit forecast worker batching".to_string(),
        transcript_path: None,
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model: None,
        effort: None,
        profile: None,
    });
    state.rebuild_all_views();

    // 1. Open modal -> defaults to Solo + agy + claude-sonnet-5-5-high + high + pillar-writer
    update(&mut state, Action::PrimaryEnter);
    assert_eq!(state.mode, InputMode::LaunchModal);
    assert_eq!(state.launch_modal.selected_mode(), LaunchModeOption::Solo);

    let solo_preview = state.launch_modal.build_command_preview(&state.providers);
    assert_eq!(
        solo_preview,
        "workspaces-open /tmp/in-review/trading-system --pillar ml --yes --mode solo --providers agy --model claude-sonnet-5-5-high --effort high --profile pillar-writer"
    );

    // 2. Cycle Mode -> Pair (Lead=agy, Reviewer=claude)
    assert_eq!(state.launch_modal.focused_field(), LaunchField::Mode);
    update(&mut state, Action::LaunchNextOption);
    assert_eq!(state.launch_modal.selected_mode(), LaunchModeOption::Pair);
    let pair_spec = state.launch_modal.build_launch_spec(&state.providers);
    assert_eq!(pair_spec.mode, "pair");
    assert_eq!(pair_spec.providers, vec!["agy", "claude"]);

    // 3. Cycle Mode -> Swarm Grid (4 panes: agy, claude, codex + orchestrator agy)
    update(&mut state, Action::LaunchNextOption);
    assert_eq!(state.launch_modal.selected_mode(), LaunchModeOption::Grid);
    let grid_spec = state.launch_modal.build_launch_spec(&state.providers);
    assert_eq!(grid_spec.mode, "grid");
    assert_eq!(grid_spec.providers, vec!["agy", "claude", "codex"]);
    assert_eq!(grid_spec.orchestrator_provider.as_deref(), Some("agy"));
    assert!(
        state
            .launch_modal
            .build_command_preview(&state.providers)
            .contains("--mode grid --providers agy,claude,codex --orchestrator-provider agy")
    );

    // 4. Switch Lead Provider across agy -> claude -> codex -> grok -> agy
    update(&mut state, Action::LaunchNextField);
    assert_eq!(
        state.launch_modal.focused_field(),
        LaunchField::LeadProvider
    );
    let mut visited_providers = Vec::new();
    for _ in 0..4 {
        visited_providers.push(
            state
                .launch_modal
                .lead_provider(&state.providers)
                .unwrap()
                .id
                .clone(),
        );
        update(&mut state, Action::LaunchNextOption);
    }
    assert_eq!(visited_providers, vec!["agy", "claude", "codex", "grok"]);

    // 5. Switch Mode -> Resume Saved Session -> auto-picks saved claude session & syncs provider!
    state.launch_modal.focused_field_pos = 0;
    assert_eq!(state.launch_modal.focused_field(), LaunchField::Mode);
    update(&mut state, Action::LaunchNextOption);
    assert_eq!(
        state.launch_modal.selected_mode(),
        LaunchModeOption::ResumeSession
    );
    let resume_preview = state.launch_modal.build_command_preview(&state.providers);
    assert!(
        resume_preview.contains("--mode solo --providers claude"),
        "unexpected preview: {resume_preview}"
    );
    assert!(
        resume_preview.contains("--resume-session claude-sid-99887766"),
        "unexpected preview: {resume_preview}"
    );

    // 6. Toggle detached (`d`) and confirm (`Enter`) -> emits SaveTuiPrefs + LaunchWorkspace
    update(&mut state, Action::LaunchToggleDetached);
    let confirm_fx = update(&mut state, Action::ConfirmLaunch);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(confirm_fx.len(), 2);
    assert!(matches!(&confirm_fx[0], Effect::SaveTuiPrefs { .. }));
    match &confirm_fx[1] {
        Effect::LaunchWorkspace { spec } => {
            assert!(!spec.attach);
            let args = spec.to_args();
            assert!(args.contains(&"--yes".to_string()));
            assert!(args.contains(&"--no-attach".to_string()));
            assert!(args.contains(&"--resume-session".to_string()));
            assert!(args.contains(&"claude-sid-99887766".to_string()));
        }
        other => panic!("expected Effect::LaunchWorkspace, got {other:?}"),
    }
}

#[test]
fn native_session_scanner_parses_agy_claude_codex_grok_and_freehand_fixtures() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let repo_dir = root.join("in-review/trading-system");
    let ml_dir = root.join("in-review/pillars/ml");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&ml_dir).unwrap();

    let scan_roots = SessionScanRoots {
        agy_brain_dir: root.join("agy-brain"),
        claude_projects_dir: root.join("claude-projects"),
        codex_sessions_dir: root.join("codex-sessions"),
        grok_sessions_dir: root.join("grok-sessions"),
        freehand_sessions_dir: root.join("freehand-sessions"),
    };

    // 1. Synthetic `agy` brain/<uuid>/.system_generated/logs/transcript.jsonl (with emoji in prompt to verify sanitization)
    let agy_sid = "0d4c5ef4-bab5-419a-959e-c2b7b10c103a";
    let agy_logs = scan_roots
        .agy_brain_dir
        .join(agy_sid)
        .join(".system_generated/logs");
    std::fs::create_dir_all(&agy_logs).unwrap();
    let agy_line_1 = serde_json::json!({
        "step_index": 0,
        "type": "USER_INPUT",
        "created_at": "2026-11-30T19:15:00Z",
        "content": format!(
            "Active Workspaces:\n- {}\nCommand Working Directory: {}\n<USER_REQUEST>\nImplement Metal MPS batching 🚀 for ml forecast worker\n</USER_REQUEST>",
            ml_dir.display(),
            ml_dir.display()
        )
    });
    std::fs::write(
        agy_logs.join("transcript.jsonl"),
        format!("{agy_line_1}\n"),
    )
    .unwrap();

    // 2. Synthetic `claude` projects/**/*.jsonl
    let claude_proj = scan_roots.claude_projects_dir.join("-tmp-pillars-ml");
    std::fs::create_dir_all(&claude_proj).unwrap();
    let claude_sid = "a231ab46-b03f-4906-b75a-0d17bdd3d3fd";
    let claude_lines = format!(
        "{}\n{}\n",
        serde_json::json!({
            "type": "session-owner",
            "sessionId": claude_sid
        }),
        serde_json::json!({
            "type": "user",
            "sessionId": claude_sid,
            "cwd": ml_dir.display().to_string(),
            "timestamp": "2026-11-30T18:45:00Z",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": "Review inference memory layout"}]
            }
        })
    );
    std::fs::write(claude_proj.join(format!("{claude_sid}.jsonl")), claude_lines).unwrap();

    // 3. Synthetic `codex` sessions/YYYY/MM/DD/*.jsonl
    let codex_day = scan_roots.codex_sessions_dir.join("2026/11/30");
    std::fs::create_dir_all(&codex_day).unwrap();
    let codex_sid = "01a1fced-32cf-7b00-aaf4-0446274850e6";
    let codex_lines = format!(
        "{}\n{}\n",
        serde_json::json!({
            "timestamp": "2026-11-30T18:30:00Z",
            "type": "session_meta",
            "payload": {
                "session_id": codex_sid,
                "cwd": repo_dir.display().to_string(),
                "git": {"branch": "main"}
            }
        }),
        serde_json::json!({
            "type": "event_msg",
            "payload": {
                "type": "user_message",
                "message": "Check workspace Cargo aliases"
            }
        })
    );
    std::fs::write(codex_day.join("rollout-1.jsonl"), codex_lines).unwrap();

    // 4. Synthetic `grok` sessions/<url-encoded-dir>/<sid>/summary.json
    let encoded_ml = ml_dir.display().to_string().replace('/', "%2F");
    let grok_sid = "01a18e7b-a24e-7b63-851d-99e3393a8179";
    let grok_dir = scan_roots.grok_sessions_dir.join(encoded_ml).join(grok_sid);
    std::fs::create_dir_all(&grok_dir).unwrap();
    std::fs::write(
        grok_dir.join("summary.json"),
        serde_json::json!({
            "info": {"id": grok_sid, "cwd": ml_dir.display().to_string()},
            "generated_title": "Verify sccache wrapper flags",
            "updated_at": "2026-11-30T18:00:00Z",
            "current_model_id": "grok-4.7"
        })
        .to_string(),
    )
    .unwrap();

    // 5. Synthetic freehand sessions/<sid>/meta.json
    let freehand_sid = "freehandsid0123456789abcdef01234567";
    let freehand_dir = scan_roots.freehand_sessions_dir.join(freehand_sid);
    std::fs::create_dir_all(&freehand_dir).unwrap();
    std::fs::write(
        freehand_dir.join("meta.json"),
        serde_json::json!({
            "session_id": freehand_sid,
            "cwd": ml_dir.display().to_string(),
            "model": "grok-4.7",
            "backend": "xai",
            "profile": "pillar-writer",
            "title": "Freehand metal batching",
            "updated_at": "2026-11-30T17:30:00Z"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(freehand_dir.join("transcript.json"), "[]\n").unwrap();

    let known_dirs = vec![repo_dir.clone(), ml_dir.clone()];
    let discovered = scan_saved_sessions(&scan_roots, &known_dirs, 30);
    assert_eq!(discovered.len(), 5);

    let providers_found: HashSet<&str> = discovered.iter().map(|s| s.provider.as_str()).collect();
    assert_eq!(
        providers_found,
        HashSet::from(["agy", "claude", "codex", "grok", "freehand"])
    );

    let freehand_rec = discovered.iter().find(|s| s.provider == "freehand").unwrap();
    assert_eq!(freehand_rec.session_id, freehand_sid);
    assert_eq!(freehand_rec.directory, ml_dir);
    assert!(freehand_rec.title.contains("Freehand metal batching"));
    assert_eq!(freehand_rec.model.as_deref(), Some("grok-4.7"));
    assert_eq!(freehand_rec.profile.as_deref(), Some("pillar-writer"));

    let agy_rec = discovered.iter().find(|s| s.provider == "agy").unwrap();
    assert_eq!(agy_rec.session_id, agy_sid);
    assert_eq!(agy_rec.directory, ml_dir);
    assert!(agy_rec.title.contains("Implement Metal MPS batching"));
    assert!(
        !agy_rec.title.chars().any(is_emoji_char),
        "scanner must strip emojis from titles: {}",
        agy_rec.title
    );

    // Also verify `sessions-list --json` peer contract parser + live tmux merge
    let cli_json = serde_json::json!([
        {
            "provider": "agy",
            "session_id": "extra-cli-sid-1234",
            "directory": ml_dir.display().to_string(),
            "updated_at": "2026-11-30T19:20:00Z",
            "title": "Extra session from CLI json"
        }
    ])
    .to_string();
    let cli_parsed = parse_sessions_list_json(&cli_json);
    assert_eq!(cli_parsed.len(), 1);

    let state_template = AppState::new(Some(repo_dir.clone()), Some("ml".to_string()));
    let mut tmux_live = TmuxLiveState::default();
    tmux_live.live_panes.push(LiveTmuxPane {
        tmux_session: "aw-hash-trading-system-pillar-ml-agy".to_string(),
        workspace_id: state_template.pillars[2].workspace_id.clone(),
        role: "agy".to_string(),
        provider: "agy".to_string(),
        provider_session_id: agy_sid.to_string(),
        profile: "pillar-writer".to_string(),
        repository: repo_dir.clone(),
        pillar: Some("ml".to_string()),
        model: Some("claude-sonnet-5-5-high".to_string()),
        effort: Some("high".to_string()),
        assignment_role: Some("LEAD".to_string()),
        branch: Some("pillar/ml".to_string()),
        session_path: ml_dir,
        activity_epoch: 1_764_530_000,
    });

    let unified = build_unified_sessions(
        &tmux_live,
        discovered,
        cli_parsed,
        &state_template.repositories,
        &state_template.pillars,
    );
    assert_eq!(unified.len(), 6);
    assert_eq!(unified[0].state, SessionLiveness::Live);
    assert_eq!(unified[0].session_id, agy_sid);
    assert_eq!(unified[0].target_label, "pillar/ml");
}

#[test]
fn sessions_tab_nucleo_filter_clipboard_copy_and_live_kill_confirmation() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/in-review/trading-system")),
        Some("spark".to_string()),
    );
    let spark_dir = state.selected_pillar().unwrap().checkout_path.clone();
    let external_dir = PathBuf::from("/Users/hyper-dev/other-project");

    state.sessions = vec![
        SessionRecord {
            state: SessionLiveness::Live,
            provider: "agy".to_string(),
            session_id: "0d4c5ef4-live-spark-sid".to_string(),
            has_provider_sid: true,
            directory: spark_dir.clone(),
            target_label: "pillar/spark".to_string(),
            workspace_id: Some(state.pillars[3].workspace_id.clone()),
            branch: Some("pillar/spark".to_string()),
            updated_at: "1m ago".to_string(),
            sort_epoch_secs: 200,
            title: "Optimize MLX kv-cache quantization".to_string(),
            transcript_path: None,
            tmux_session: Some("aw-demo-pillar-spark-agy".to_string()),
            tmux_panel_session: Some("aw-demo-pillar-spark-panel".to_string()),
            role: Some("LEAD".to_string()),
            model: Some("claude-sonnet-5-5-high".to_string()),
            effort: Some("high".to_string()),
            profile: Some("pillar-writer".to_string()),
        },
        SessionRecord {
            state: SessionLiveness::Saved,
            provider: "codex".to_string(),
            session_id: "codex-saved-spark-999".to_string(),
            has_provider_sid: true,
            directory: spark_dir,
            target_label: "pillar/spark".to_string(),
            workspace_id: None,
            branch: Some("pillar/spark".to_string()),
            updated_at: "2h ago".to_string(),
            sort_epoch_secs: 100,
            title: "Baseline conditions recorder".to_string(),
            transcript_path: None,
            tmux_session: None,
            tmux_panel_session: None,
            role: None,
            model: None,
            effort: None,
            profile: None,
        },
        SessionRecord {
            state: SessionLiveness::Saved,
            provider: "grok".to_string(),
            session_id: "grok-external-777".to_string(),
            has_provider_sid: true,
            directory: external_dir,
            target_label: "other-project".to_string(),
            workspace_id: None,
            branch: Some("main".to_string()),
            updated_at: "1d ago".to_string(),
            sort_epoch_secs: 50,
            title: "External repository session".to_string(),
            transcript_path: None,
            tmux_session: None,
            tmux_panel_session: None,
            role: None,
            model: None,
            effort: None,
            profile: None,
        },
    ];
    state.rebuild_all_views();

    // Switch to [3] Sessions tab: workspace scope shows 2 spark sessions, hides external
    update(&mut state, Action::SwitchTab(DetailTab::Sessions));
    assert_eq!(state.filtered_sessions.len(), 2);

    // Toggle `g` -> Global scope reveals all 3 sessions
    update(&mut state, Action::ToggleGlobalSessions);
    assert!(state.sessions_global_scope);
    assert_eq!(state.filtered_sessions.len(), 3);

    // Fuzzy filter `/` for "codex" -> narrows to codex-saved-spark-999
    update(&mut state, Action::ToggleFilter);
    for ch in "codex".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    update(&mut state, Action::ConfirmSelection);
    assert_eq!(state.filtered_sessions.len(), 1);
    assert_eq!(
        state.selected_session().map(|s| s.session_id.as_str()),
        Some("codex-saved-spark-999")
    );

    // Press `y` -> emits CopySessionId effect and updates banner on completion
    let copy_fx = update(&mut state, Action::CopySessionId);
    assert_eq!(
        copy_fx,
        vec![Effect::CopySessionId {
            session_id: "codex-saved-spark-999".to_string()
        }]
    );
    update(
        &mut state,
        Action::ClipboardCopied(Ok("codex-saved-spark-999".to_string())),
    );
    assert!(state.status_banner.contains("Copied Session ID 'codex-saved-spark-999'"));

    // Press `x` on a SAVED session -> does NOT open kill modal and never deletes history
    let saved_kill_fx = update(&mut state, Action::PromptKillSession);
    assert!(saved_kill_fx.is_empty());
    assert_eq!(state.mode, InputMode::Normal);

    // Press `Enter` on SAVED session -> resumes exact Session ID via workspaces-open --resume-session
    let resume_fx = update(&mut state, Action::PrimaryEnter);
    assert_eq!(resume_fx.len(), 1);
    match &resume_fx[0] {
        Effect::LaunchWorkspace { spec } => {
            assert_eq!(spec.mode, "solo");
            assert_eq!(spec.providers, vec!["codex"]);
            assert_eq!(spec.resume_session.as_deref(), Some("codex-saved-spark-999"));
        }
        other => panic!("expected LaunchWorkspace resume, got {other:?}"),
    }

    // Clear filter (`/` -> Esc) and press `x` on LIVE session -> opens ConfirmKillSession modal
    update(&mut state, Action::ToggleFilter);
    update(&mut state, Action::CloseOverlay);
    assert_eq!(
        state.selected_session().map(|s| s.state),
        Some(SessionLiveness::Live)
    );
    update(&mut state, Action::PromptKillSession);
    assert_eq!(state.mode, InputMode::ConfirmKillSession);
    let kill_fx = update(&mut state, Action::ConfirmKillSession);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(
        kill_fx,
        vec![Effect::KillTmuxSession {
            tmux_session: "aw-demo-pillar-spark-agy".to_string(),
            session_id: "0d4c5ef4-live-spark-sid".to_string(),
        }]
    );
}

#[test]
fn tui_prefs_persistence_roundtrips_cleanly() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut prefs = TuiPrefs {
        last_provider: Some("agy".to_string()),
        last_mode: Some("solo".to_string()),
        last_profile: Some("pillar-writer".to_string()),
        ..TuiPrefs::default()
    };
    prefs.model_by_provider.insert(
        "agy".to_string(),
        "gemini-4-hydrogen-high".to_string(),
    );
    prefs
        .effort_by_provider
        .insert("agy".to_string(), "xhigh".to_string());

    save_tui_prefs(tmp.path(), &prefs).expect("save tui-prefs.json");
    let loaded = load_tui_prefs(tmp.path());
    assert_eq!(loaded, prefs);
}

#[test]
fn tea_update_is_pure_and_deterministic() {
    let actions = vec![
        Action::NavigateDown,
        Action::NavigateDown,
        Action::SwitchTab(DetailTab::Tasks),
        Action::SwitchTab(DetailTab::Pillars),
        Action::ToggleFilter,
        Action::FilterInputChar('s'),
        Action::FilterInputChar('p'),
        Action::FilterInputChar('k'),
        Action::ConfirmSelection,
        Action::OpenLaunchModal { detached: false },
        Action::LaunchNextField,
        Action::LaunchNextOption,
        Action::CloseOverlay,
        Action::OpenThemePicker,
        Action::FilterInputChar('g'),
        Action::FilterInputChar('r'),
        Action::ConfirmSelection,
        Action::RunPillarCheck,
        Action::ToggleHelp,
        Action::CloseOverlay,
    ];

    let mut s1 = AppState::new(Some(PathBuf::from("/tmp/demo-repo")), None);
    let mut s2 = AppState::new(Some(PathBuf::from("/tmp/demo-repo")), None);

    let mut effects1 = Vec::new();
    let mut effects2 = Vec::new();
    for act in actions {
        effects1.push(update(&mut s1, act.clone()));
        effects2.push(update(&mut s2, act));
    }

    assert_eq!(effects1, effects2);
    assert_eq!(s1.pillar_selected_pos, s2.pillar_selected_pos);
    assert_eq!(s1.filter_query, s2.filter_query);
    assert_eq!(s1.theme_index, s2.theme_index);
    assert_eq!(s1.active_tab, s2.active_tab);
    assert_eq!(s1.mode, s2.mode);
    assert_eq!(s1.status_banner, s2.status_banner);
}

#[test]
fn composer_supports_multiline_undo_redo_and_dispatch_effects() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("spark".to_string()),
    );
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("spark")
    );

    let fx = update(&mut state, Action::OpenComposer);
    assert!(fx.is_empty());
    assert_eq!(state.mode, InputMode::Composer);
    assert_eq!(state.composer.target_pillar.as_deref(), Some("spark"));

    let empty_fx = update(&mut state, Action::SubmitDispatch);
    assert!(empty_fx.is_empty());
    assert_eq!(state.mode, InputMode::Composer);

    for ch in "Harden sparkalert digest".chars() {
        update(
            &mut state,
            Action::ComposerKeyEvent(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE)),
        );
    }
    update(
        &mut state,
        Action::ComposerKeyEvent(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
    );
    update(
        &mut state,
        Action::ComposerPaste("Verify cargo test-spark passes.".to_string()),
    );
    assert_eq!(state.composer.textarea.lines().len(), 2);

    let before_undo = state.composer.objective_text();
    update(&mut state, Action::ComposerUndo);
    let after_undo = state.composer.objective_text();
    assert_ne!(before_undo, after_undo);
    update(&mut state, Action::ComposerRedo);
    assert_eq!(state.composer.objective_text(), before_undo);

    update(&mut state, Action::ComposerCycleTemplate);
    assert_eq!(state.composer.template(), "bugfix");
    update(&mut state, Action::ComposerCycleDifficulty);
    assert_eq!(state.composer.difficulty(), "complex");

    let submit_action = resolve_key(
        InputMode::Composer,
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
    );
    assert_eq!(submit_action, Some(Action::SubmitDispatch));
    let dispatch_fx = update(&mut state, Action::SubmitDispatch);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.active_tab, DetailTab::Tasks);
    assert_eq!(dispatch_fx.len(), 1);
    match &dispatch_fx[0] {
        Effect::DispatchTask {
            pillar,
            template,
            difficulty,
            seam,
            objective,
            ..
        } => {
            assert_eq!(pillar.as_deref(), Some("spark"));
            assert_eq!(template, "bugfix");
            assert_eq!(difficulty, "complex");
            assert_eq!(seam, "spark");
            assert!(objective.contains("Harden sparkalert digest"));
            assert!(objective.contains("Verify cargo test-spark passes."));
        }
        other => panic!("expected Effect::DispatchTask, got {other:?}"),
    }
}

#[test]
fn theme_picker_live_previews_reverts_on_esc_and_saves_on_enter() {
    let mut state = AppState::new(None, None);
    let initial_theme = state.theme_index;

    update(&mut state, Action::OpenThemePicker);
    assert_eq!(state.mode, InputMode::ThemePicker);

    for ch in "nord".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(state.theme().name, "nord");

    let revert_fx = update(&mut state, Action::CloseOverlay);
    assert!(revert_fx.is_empty());
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.theme_index, initial_theme);

    update(&mut state, Action::OpenThemePicker);
    for ch in "gruvbox".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(state.theme().name, "gruvbox");
    let save_fx = update(&mut state, Action::ConfirmSelection);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(
        save_fx,
        vec![Effect::SaveTheme {
            theme_name: "gruvbox".to_string()
        }]
    );
}

#[test]
fn nucleo_fuzzy_matcher_ranks_nine_hydrogen_pillars_and_23_themes() {
    assert_eq!(HYDROGEN_PILLAR_NAMES.len(), 9);
    assert_eq!(THEMES.len(), 23);

    let mut state = AppState::new(Some(PathBuf::from("/tmp/trading-system")), None);
    assert_eq!(state.pillars.len(), 9);

    update(&mut state, Action::ToggleFilter);
    for ch in "spk".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("spark")
    );

    update(&mut state, Action::FilterClear);
    for ch in "databento".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("data")
    );

    update(&mut state, Action::FilterClear);
    for ch in "exchanges-rag".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    let matched_names: Vec<&str> = state
        .filtered_pillars
        .iter()
        .map(|m| state.pillars[m.index].name.as_str())
        .collect();
    assert_eq!(matched_names.len(), 2);
    assert!(matched_names.contains(&"data"));
    assert!(matched_names.contains(&"execution"));

    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let tokyo = rank_themes("tknght", &mut matcher);
    assert!(!tokyo.is_empty());
    assert_eq!(THEMES[tokyo[0].index].name, "tokyo-night");
}

#[test]
fn verifier_run_streams_and_records_verdict_cleanly() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("execution".to_string()),
    );
    let check_fx = update(&mut state, Action::RunPillarVerify);
    assert_eq!(state.active_tab, DetailTab::Tasks);
    assert_eq!(check_fx.len(), 1);
    let run_id = match &check_fx[0] {
        Effect::RunVerifier {
            run_id,
            pillar,
            stage,
            ..
        } => {
            assert_eq!(pillar, "execution");
            assert_eq!(*stage, VerifierStage::Verify);
            *run_id
        }
        other => panic!("expected Effect::RunVerifier, got {other:?}"),
    };

    update(
        &mut state,
        Action::VerifierLineReceived {
            run_id,
            line: "running cargo check-execution".to_string(),
        },
    );
    update(
        &mut state,
        Action::VerifierCompleted {
            run_id,
            summary: VerifierRunSummary {
                pillar: "execution".to_string(),
                stage: "verify".to_string(),
                worktree: "/tmp/pillars/execution".to_string(),
                accepted: true,
                valid: true,
                exit_code: 0,
                failed_step: None,
                error: None,
                steps: vec![VerifierStepResult {
                    name: "cargo-check-execution".to_string(),
                    pillar: Some("execution".to_string()),
                    argv: vec!["cargo".to_string(), "check-execution".to_string()],
                    exit_code: Some(0),
                    wall_seconds: 1.25,
                    stdout_tail: String::new(),
                    stderr_tail: String::new(),
                    error: None,
                }],
            },
        },
    );
    assert!(state.verifier.active_run_id.is_none());
    assert!(state.verifier.last_summary.as_ref().unwrap().accepted);
}

#[test]
fn responsive_reflow_140x42_90x28_60x18_and_resize_torture_zero_panics_zero_emojis() {
    // Explicit viewport checks requested: 140x42 (wide 2-column), 90x28 (narrow stacked), 60x18 (compact)
    // plus tiny 10x4..220x50 torture dimensions.
    let viewports: &[(u16, u16)] = &[
        (140, 42),
        (90, 28),
        (60, 18),
        (10, 4),
        (24, 8),
        (80, 24),
        (220, 50),
    ];
    let modes = [
        InputMode::Normal,
        InputMode::Filter,
        InputMode::LaunchModal,
        InputMode::ConfirmKillSession,
        InputMode::Composer,
        InputMode::ThemePicker,
        InputMode::Help,
        InputMode::FeatureModal,
    ];

    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("spark".to_string()),
    );
    state.sessions.push(SessionRecord {
        state: SessionLiveness::Live,
        provider: "agy".to_string(),
        session_id: "0d4c5ef4-bab5-419a-959e-c2b7b10c103a".to_string(),
        has_provider_sid: true,
        directory: state.pillars[3].checkout_path.clone(),
        target_label: "pillar/spark".to_string(),
        workspace_id: Some(state.pillars[3].workspace_id.clone()),
        branch: Some("pillar/spark".to_string()),
        updated_at: "2m ago".to_string(),
        sort_epoch_secs: 500,
        title: "Implement local digest stream".to_string(),
        transcript_path: Some(PathBuf::from("/tmp/transcript.jsonl")),
        tmux_session: Some("aw-spark-agy".to_string()),
        tmux_panel_session: Some("aw-spark-panel".to_string()),
        role: Some("LEAD".to_string()),
        model: Some("claude-sonnet-5-5-high".to_string()),
        effort: Some("high".to_string()),
        profile: Some("pillar-writer".to_string()),
    });
    state.tasks.push(CoordinationTaskEntry {
        task_id: "20261130-spark-mlx".to_string(),
        workspace_id: state.pillars[3].workspace_id.clone(),
        stage: "verify".to_string(),
        status: "active".to_string(),
        seam: "spark".to_string(),
        lead: "agy".to_string(),
        objective: "Optimize local inference digest batching without full-file rustfmt".to_string(),
        updated_at: "2026-11-30T18:00:00Z".to_string(),
        roles: vec![RoleStatusSummary {
            role: "agy".to_string(),
            provider: "agy".to_string(),
            state: "completed".to_string(),
            summary: "Implemented batching with focused unit tests.".to_string(),
            commits: vec!["abc1234".to_string()],
            blockers: Vec::new(),
        }],
    });
    state.rebuild_all_views();
    state.populate_launch_modal(false, None);

    for &(w, h) in viewports {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("TestBackend init");
        update(&mut state, Action::Resize(w, h));

        for tab in DetailTab::ALL {
            state.switch_tab(tab);
            for &mode in &modes {
                state.mode = mode;
                let mut geom = FrameGeometry::default();
                terminal
                    .draw(|frame| ui::draw(frame, &state, &mut geom))
                    .expect("draw must succeed");

                if w >= 100 && h > 6 && mode == InputMode::Normal {
                    assert_eq!(
                        geom.left_rail.y, geom.center_pane.y,
                        "expected side-by-side master/detail layout at {w}x{h}"
                    );
                    assert!(geom.center_pane.x > geom.left_rail.x);
                } else if (28..100).contains(&w) && h > 6 && mode == InputMode::Normal {
                    assert_eq!(
                        geom.left_rail.x, geom.center_pane.x,
                        "expected vertical stacked reflow at {w}x{h}"
                    );
                    assert!(geom.center_pane.y > geom.left_rail.y);
                }

                let buf = terminal.backend().buffer();
                let mut non_space_cells = 0usize;
                for cell in buf.content() {
                    let sym = cell.symbol();
                    if !sym.trim().is_empty() {
                        non_space_cells += 1;
                    }
                    assert!(
                        !sym.chars().any(is_emoji_char),
                        "emoji detected in rendered frame ({w}x{h}, {tab:?}, {mode:?}): {sym:?}"
                    );
                }
                assert!(
                    non_space_cells > 0,
                    "rendered frame was blank at {w}x{h} for tab={tab:?} mode={mode:?}"
                );
            }
        }
    }
}

#[test]
fn cli_args_and_repo_hash_contract() {
    let parsed = CliArgs::parse_from([
        "aw-tui",
        "--repo",
        "/tmp/repo",
        "--pillar",
        "spark",
        "--dump-keymap",
    ])
    .expect("valid CLI flags");
    assert_eq!(parsed.repo, Some(PathBuf::from("/tmp/repo")));
    assert_eq!(parsed.pillar.as_deref(), Some("spark"));
    assert!(parsed.dump_keymap);

    assert!(CliArgs::parse_from(["aw-tui", "--unknown-flag"]).is_err());

    let h = compute_repo_hash(std::path::Path::new("/tmp/test-repo"));
    assert_eq!(h.len(), 10);
    assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn discovery_finds_sibling_pillar_worktree_and_dirty_count_in_tempdir() {
    use std::process::Command;

    let tmp = tempfile::tempdir().expect("tempdir");
    let parent = tmp.path().join("in-review");
    let repo = parent.join("sample-repo");
    let pillars_dir = parent.join("pillars");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&pillars_dir).unwrap();

    let ok = Command::new("git")
        .args(["init", "-q", "--initial-branch=main"])
        .arg(&repo)
        .status()
        .unwrap();
    assert!(ok.success());
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["config", "user.name", "TUI Test"])
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["config", "user.email", "tui@example.invalid"])
        .status()
        .unwrap();
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["add", "Cargo.toml"])
        .status()
        .unwrap();
    Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["commit", "-qm", "initial"])
        .status()
        .unwrap();

    let spark_wt = pillars_dir.join("spark");
    let wt_ok = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["worktree", "add", "-q", "-b", "pillar/spark"])
        .arg(&spark_wt)
        .arg("HEAD")
        .status()
        .unwrap();
    assert!(wt_ok.success());

    std::fs::write(spark_wt.join("scratch.txt"), "dirty check\n").unwrap();

    let snap = aw_tui::discovery::discover_workspace_snapshot(
        Some(repo.clone()),
        Some("spark".to_string()),
    );
    assert_eq!(snap.repositories.len(), 1);
    assert_eq!(snap.pillars.len(), 9);
    let spark = snap
        .pillars
        .iter()
        .find(|p| p.name == "spark")
        .expect("spark pillar present");
    assert!(spark.checkout_exists);
    assert_eq!(spark.branch, "pillar/spark");
    assert_eq!(spark.dirty_count, 1);
}

#[test]
fn source_tree_enforces_zero_emojis_and_tea_io_isolation() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");

    for entry in std::fs::read_dir(&src_dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read source file");
        assert!(
            !content.chars().any(is_emoji_char),
            "forbidden emoji character found in {}",
            path.display()
        );
    }

    let update_src =
        std::fs::read_to_string(src_dir.join("update.rs")).expect("read src/update.rs");
    for forbidden in [
        "std::fs",
        "tokio::fs",
        "std::process",
        "tokio::process",
        "Command::new",
    ] {
        assert!(
            !update_src.contains(forbidden),
            "TEA violation: src/update.rs must remain pure, found {forbidden}"
        );
    }

    let ui_src = std::fs::read_to_string(src_dir.join("ui.rs")).expect("read src/ui.rs");
    assert!(
        !ui_src.contains("&mut AppState"),
        "TEA violation: src/ui.rs must never take &mut AppState"
    );
    assert!(
        ui_src.contains("pub fn draw(frame: &mut Frame, state: &AppState, geom: &mut FrameGeometry)"),
        "src/ui.rs must expose the read-only draw signature"
    );

    // Verify owned documentation files contain zero emojis as well
    if let Some(repo_root) = manifest_dir.parent().and_then(|p| p.parent()) {
        for doc_rel in ["docs/macos-pillars.md", "README.md"] {
            let doc_path = repo_root.join(doc_rel);
            if let Ok(doc_text) = std::fs::read_to_string(&doc_path) {
                assert!(
                    !doc_text.chars().any(is_emoji_char),
                    "forbidden emoji character found in {}",
                    doc_path.display()
                );
            }
        }
    }
}
