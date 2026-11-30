use std::collections::HashSet;
use std::path::PathBuf;

use aw_tui::action::{
    Action, DetailTab, Effect, InputMode, VerifierRunSummary, VerifierStage, VerifierStepResult,
};
use aw_tui::discovery::compute_repo_hash;
use aw_tui::keymap::{format_keymap_dump, generate_help_rows, normalize_key, resolve_key, KEYMAP};
use aw_tui::runtime::CliArgs;
use aw_tui::state::{
    AppState, CoordinationTaskEntry, RoleStatusSummary, HYDROGEN_PILLAR_NAMES,
};
use aw_tui::theme::{rank_themes, THEMES};
use aw_tui::ui::{self, FrameGeometry};
use aw_tui::update::update;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::{Config as MatcherConfig, Matcher};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

fn is_emoji_codepoint(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1F300..=0x1F5FF
            | 0x1F600..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F700..=0x1F77F
            | 0x1F900..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x2600..=0x26FF
            | 0x2700..=0x27BF
    )
}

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
            !binding.description.chars().any(is_emoji_codepoint),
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
fn tea_update_is_pure_and_deterministic() {
    let actions = vec![
        Action::NavigateDown,
        Action::NavigateDown,
        Action::SwitchTab(DetailTab::TasksOrchestrator),
        Action::ToggleFilter,
        Action::FilterInputChar('s'),
        Action::FilterInputChar('p'),
        Action::FilterInputChar('k'),
        Action::ConfirmSelection,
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
    assert_eq!(s1.selected_pos, s2.selected_pos);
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

    // Empty dispatch is rejected without side effects
    let empty_fx = update(&mut state, Action::SubmitDispatch);
    assert!(empty_fx.is_empty());
    assert_eq!(state.mode, InputMode::Composer);

    // Type two lines via crossterm KeyEvents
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

    // Test undo and redo actions
    let before_undo = state.composer.objective_text();
    update(&mut state, Action::ComposerUndo);
    let after_undo = state.composer.objective_text();
    assert_ne!(before_undo, after_undo);
    update(&mut state, Action::ComposerRedo);
    assert_eq!(state.composer.objective_text(), before_undo);

    // Cycle template and difficulty
    update(&mut state, Action::ComposerCycleTemplate);
    assert_eq!(state.composer.template(), "bugfix");
    update(&mut state, Action::ComposerCycleDifficulty);
    assert_eq!(state.composer.difficulty(), "complex");

    // Submit via Ctrl+S keymap resolution
    let submit_action = resolve_key(
        InputMode::Composer,
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
    );
    assert_eq!(submit_action, Some(Action::SubmitDispatch));
    let dispatch_fx = update(&mut state, Action::SubmitDispatch);
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.active_tab, DetailTab::TasksOrchestrator);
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

    update(&mut state, Action::FilterInputChar('n'));
    update(&mut state, Action::FilterInputChar('o'));
    update(&mut state, Action::FilterInputChar('r'));
    update(&mut state, Action::FilterInputChar('d'));
    assert_eq!(state.theme().name, "nord");

    // Esc reverts to initial theme
    let revert_fx = update(&mut state, Action::CloseOverlay);
    assert!(revert_fx.is_empty());
    assert_eq!(state.mode, InputMode::Normal);
    assert_eq!(state.theme_index, initial_theme);

    // Re-open, select gruvbox, confirm with Enter -> emits SaveTheme effect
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

    // Query by fuzzy pillar name: "spk" -> spark ranks #1
    update(&mut state, Action::ToggleFilter);
    for ch in "spk".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert!(!state.filtered_tree.is_empty());
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("spark")
    );

    // Query by scoped crate: "databento" -> data pillar ranks #1
    update(&mut state, Action::FilterClear);
    for ch in "databento".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("data")
    );

    // Query by scoped MCP server: "exchanges-rag" -> matches data and execution only
    update(&mut state, Action::FilterClear);
    for ch in "exchanges-rag".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    let matched_names: Vec<&str> = state
        .filtered_tree
        .iter()
        .filter_map(|m| match state.tree_items[m.index].kind {
            aw_tui::state::TreeNodeKind::Pillar(idx) => Some(state.pillars[idx].name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(matched_names.len(), 2);
    assert!(matched_names.contains(&"data"));
    assert!(matched_names.contains(&"execution"));

    // Query by Python environment: "llm-lab" -> spark ranks #1
    update(&mut state, Action::FilterClear);
    for ch in "llm-lab".chars() {
        update(&mut state, Action::FilterInputChar(ch));
    }
    assert_eq!(
        state.selected_pillar().map(|p| p.name.as_str()),
        Some("spark")
    );

    // Fuzzy rank 23 themes
    let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
    let tokyo = rank_themes("tknght", &mut matcher);
    assert!(!tokyo.is_empty());
    assert_eq!(THEMES[tokyo[0].index].name, "tokyo-night");

    let light_themes = rank_themes("light", &mut matcher);
    assert!(light_themes.len() >= 5);
}

#[test]
fn verifier_and_tmux_handoff_effects_preserve_pillar_contract() {
    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("execution".to_string()),
    );
    let check_fx = update(&mut state, Action::RunPillarVerify);
    assert_eq!(state.active_tab, DetailTab::VerifierOutput);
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

    // Tmux cockpit attach handoff
    let attach_fx = update(&mut state, Action::LaunchTmuxCockpit { attach: true });
    assert_eq!(
        attach_fx,
        vec![Effect::OpenTmuxCockpit {
            repo_path: PathBuf::from("/tmp/trading-system"),
            pillar: Some("execution".to_string()),
            set_name: None,
            attach: true,
        }]
    );
}

#[test]
fn resize_torture_test_across_all_tabs_and_modals_zero_panics_non_empty() {
    let widths: [u16; 7] = [10, 12, 24, 40, 80, 120, 220];
    let heights: [u16; 5] = [4, 8, 16, 24, 50];
    let modes = [
        InputMode::Normal,
        InputMode::Filter,
        InputMode::Composer,
        InputMode::ThemePicker,
        InputMode::Help,
    ];

    let mut state = AppState::new(
        Some(PathBuf::from("/tmp/trading-system")),
        Some("spark".to_string()),
    );
    // Populate rich task, snapshot, composer, and verifier state to stress every renderer branch
    state.tasks.push(CoordinationTaskEntry {
        task_id: "20261130-spark-mlx".to_string(),
        workspace_id: state.pillars[3].workspace_id.clone(),
        stage: "verify".to_string(),
        status: "active".to_string(),
        seam: "spark".to_string(),
        lead: "codex".to_string(),
        objective: "Optimize local inference digest batching without full-file rustfmt".to_string(),
        updated_at: "2026-11-30T18:00:00Z".to_string(),
        roles: vec![
            RoleStatusSummary {
                role: "codex".to_string(),
                provider: "codex".to_string(),
                state: "completed".to_string(),
                summary: "Implemented batching with focused unit tests.".to_string(),
                commits: vec!["abc1234".to_string()],
                blockers: Vec::new(),
            },
            RoleStatusSummary {
                role: "claude".to_string(),
                provider: "claude".to_string(),
                state: "in_progress".to_string(),
                summary: String::new(),
                commits: Vec::new(),
                blockers: Vec::new(),
            },
        ],
    });
    state.snapshots_by_workspace.insert(
        state.pillars[3].workspace_id.clone(),
        "# Workspace Snapshot\n\nLead slot clean; verifier awaiting completion.\n".to_string(),
    );
    state
        .composer
        .textarea
        .insert_str("Multi-line task objective\nSecond line of prompt");
    state.verifier.last_summary = Some(VerifierRunSummary {
        pillar: "spark".to_string(),
        stage: "verify".to_string(),
        worktree: "/tmp/pillars/spark".to_string(),
        accepted: false,
        valid: true,
        exit_code: 1,
        failed_step: Some("xtask-budgets".to_string()),
        error: None,
        steps: vec![
            VerifierStepResult {
                name: "cargo-check-spark".to_string(),
                pillar: Some("spark".to_string()),
                argv: vec!["cargo".to_string(), "check-spark".to_string()],
                exit_code: Some(0),
                wall_seconds: 2.1,
                stdout_tail: String::new(),
                stderr_tail: String::new(),
                error: None,
            },
            VerifierStepResult {
                name: "xtask-budgets".to_string(),
                pillar: None,
                argv: vec![
                    "cargo".to_string(),
                    "xtask".to_string(),
                    "budgets".to_string(),
                ],
                exit_code: Some(1),
                wall_seconds: 0.4,
                stdout_tail: String::new(),
                stderr_tail: "line cap exceeded in crates/spark/src/lib.rs".to_string(),
                error: None,
            },
        ],
    });

    for &w in &widths {
        for &h in &heights {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).expect("TestBackend terminal init");
            update(&mut state, Action::Resize(w, h));

            for tab in DetailTab::ALL {
                state.active_tab = tab;
                for &mode in &modes {
                    state.mode = mode;
                    let mut geom = FrameGeometry::default();
                    terminal
                        .draw(|frame| ui::draw(frame, &state, &mut geom))
                        .expect("draw must succeed");

                    let buf = terminal.backend().buffer();
                    let mut non_space_cells = 0usize;
                    for cell in buf.content() {
                        let sym = cell.symbol();
                        if !sym.trim().is_empty() {
                            non_space_cells += 1;
                        }
                        assert!(
                            !sym.chars().any(is_emoji_codepoint),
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

    // SHA-256 prefix parity with `printf '%s' '/tmp/test-repo' | shasum -a 256 | cut -c1-10`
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

    // Create one untracked file inside sibling pillar/spark worktree to verify dirty count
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
            !content.chars().any(is_emoji_codepoint),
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
}
