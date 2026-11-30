use crate::action::{Action, DetailTab, Effect, InputMode, VerifierStage};
use crate::state::{
    AppState, TreeNodeKind, DISPATCH_DIFFICULTIES, DISPATCH_TEMPLATES,
};
use crate::theme::THEMES;

/// Pure Elm-Architecture state transition function.
/// Zero filesystem, network, subprocess, or terminal I/O is permitted here.
pub fn update(state: &mut AppState, action: Action) -> Vec<Effect> {
    match action {
        Action::Quit => {
            state.should_quit = true;
            vec![Effect::Quit]
        }
        Action::Tick => {
            state.tick_count = state.tick_count.wrapping_add(1);
            Vec::new()
        }
        Action::Resize(width, height) => {
            state.terminal_size = (width, height);
            Vec::new()
        }
        Action::RefreshState => {
            state.status_banner = "Refreshing repositories, pillars, and coordination state...".to_string();
            vec![Effect::LoadSnapshot {
                explicit_repo: state.explicit_repo.clone(),
                explicit_pillar: state.explicit_pillar.clone(),
            }]
        }
        Action::SnapshotLoaded(snapshot) => {
            let pillar_count = snapshot.pillars.len();
            let repo_count = snapshot.repositories.len();
            let task_count = snapshot.tasks.len();
            state.apply_snapshot(*snapshot);
            state.status_banner = format!(
                "Loaded {repo_count} repo(s), {pillar_count} pillar(s), {task_count} task(s)."
            );
            Vec::new()
        }
        Action::NavigateUp => {
            match state.mode {
                InputMode::ThemePicker => {
                    if !state.filtered_themes.is_empty() {
                        state.theme_selected_pos = state.theme_selected_pos.saturating_sub(1);
                        sync_preview_theme(state);
                    }
                }
                InputMode::Normal | InputMode::Filter => {
                    if !state.filtered_tree.is_empty() {
                        state.selected_pos = state.selected_pos.saturating_sub(1);
                        state.detail_scroll = 0;
                    }
                }
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_sub(1);
                }
                InputMode::Composer => {}
            }
            Vec::new()
        }
        Action::NavigateDown => {
            match state.mode {
                InputMode::ThemePicker => {
                    if !state.filtered_themes.is_empty() {
                        let max_idx = state.filtered_themes.len() - 1;
                        state.theme_selected_pos = (state.theme_selected_pos + 1).min(max_idx);
                        sync_preview_theme(state);
                    }
                }
                InputMode::Normal | InputMode::Filter => {
                    if !state.filtered_tree.is_empty() {
                        let max_idx = state.filtered_tree.len() - 1;
                        state.selected_pos = (state.selected_pos + 1).min(max_idx);
                        state.detail_scroll = 0;
                    }
                }
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_add(1);
                }
                InputMode::Composer => {}
            }
            Vec::new()
        }
        Action::PageUp => {
            match state.mode {
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_sub(10);
                }
                InputMode::ThemePicker => {
                    state.theme_selected_pos = state.theme_selected_pos.saturating_sub(8);
                    sync_preview_theme(state);
                }
                _ => {
                    state.selected_pos = state.selected_pos.saturating_sub(8);
                    state.detail_scroll = 0;
                }
            }
            Vec::new()
        }
        Action::PageDown => {
            match state.mode {
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_add(10);
                }
                InputMode::ThemePicker => {
                    if !state.filtered_themes.is_empty() {
                        let max_idx = state.filtered_themes.len() - 1;
                        state.theme_selected_pos = (state.theme_selected_pos + 8).min(max_idx);
                        sync_preview_theme(state);
                    }
                }
                _ => {
                    if !state.filtered_tree.is_empty() {
                        let max_idx = state.filtered_tree.len() - 1;
                        state.selected_pos = (state.selected_pos + 8).min(max_idx);
                        state.detail_scroll = 0;
                    }
                }
            }
            Vec::new()
        }
        Action::NavigateTop => {
            state.selected_pos = 0;
            state.detail_scroll = 0;
            Vec::new()
        }
        Action::NavigateBottom => {
            if !state.filtered_tree.is_empty() {
                state.selected_pos = state.filtered_tree.len() - 1;
                state.detail_scroll = 0;
            }
            Vec::new()
        }
        Action::SwitchTab(tab) => {
            state.active_tab = tab;
            state.detail_scroll = 0;
            Vec::new()
        }
        Action::NextTab => {
            state.active_tab = state.active_tab.next();
            state.detail_scroll = 0;
            Vec::new()
        }
        Action::PrevTab => {
            state.active_tab = state.active_tab.prev();
            state.detail_scroll = 0;
            Vec::new()
        }
        Action::ScrollDetailUp => {
            if state.mode == InputMode::Help {
                state.help_scroll = state.help_scroll.saturating_sub(1);
            } else {
                state.detail_scroll = state.detail_scroll.saturating_sub(2);
            }
            Vec::new()
        }
        Action::ScrollDetailDown => {
            if state.mode == InputMode::Help {
                state.help_scroll = state.help_scroll.saturating_add(1);
            } else {
                state.detail_scroll = state.detail_scroll.saturating_add(2);
            }
            Vec::new()
        }
        Action::ToggleFilter => {
            if state.mode == InputMode::Filter {
                state.mode = InputMode::Normal;
            } else {
                state.mode = InputMode::Filter;
                state.status_banner =
                    "Filter mode: type fuzzy query (nucleo-matcher), Enter accepts, Esc clears.".to_string();
            }
            Vec::new()
        }
        Action::CloseOverlay => {
            match state.mode {
                InputMode::Filter => {
                    if !state.filter_query.is_empty() {
                        state.filter_query.clear();
                        state.recompute_tree_filter();
                    }
                    state.mode = InputMode::Normal;
                    state.status_banner = "Filter cleared.".to_string();
                }
                InputMode::ThemePicker => {
                    state.theme_index = state.theme_pre_picker_index;
                    state.theme_query.clear();
                    state.recompute_theme_filter();
                    state.mode = InputMode::Normal;
                    state.status_banner = format!("Restored theme '{}'.", state.theme().name);
                }
                InputMode::Composer => {
                    state.mode = InputMode::Normal;
                    state.status_banner = "Closed Task Dispatch Composer (draft retained).".to_string();
                }
                InputMode::Help => {
                    state.mode = state.previous_non_help_mode;
                }
                InputMode::Normal => {}
            }
            Vec::new()
        }
        Action::FilterInputChar(ch) => {
            match state.mode {
                InputMode::Filter => {
                    state.filter_query.push(ch);
                    state.selected_pos = 0;
                    state.recompute_tree_filter();
                }
                InputMode::ThemePicker => {
                    state.theme_query.push(ch);
                    state.theme_selected_pos = 0;
                    state.recompute_theme_filter();
                    sync_preview_theme(state);
                }
                _ => {}
            }
            Vec::new()
        }
        Action::FilterBackspace => {
            match state.mode {
                InputMode::Filter => {
                    state.filter_query.pop();
                    state.selected_pos = 0;
                    state.recompute_tree_filter();
                }
                InputMode::ThemePicker => {
                    state.theme_query.pop();
                    state.theme_selected_pos = 0;
                    state.recompute_theme_filter();
                    sync_preview_theme(state);
                }
                _ => {}
            }
            Vec::new()
        }
        Action::FilterClear => {
            match state.mode {
                InputMode::Filter => {
                    state.filter_query.clear();
                    state.recompute_tree_filter();
                }
                InputMode::ThemePicker => {
                    state.theme_query.clear();
                    state.recompute_theme_filter();
                    sync_preview_theme(state);
                }
                _ => {}
            }
            Vec::new()
        }
        Action::ConfirmSelection => {
            match state.mode {
                InputMode::Filter => {
                    state.mode = InputMode::Normal;
                    let count = state.filtered_tree.len();
                    state.status_banner = format!(
                        "Filter locked ({count} match(es) for '{}').",
                        state.filter_query
                    );
                    Vec::new()
                }
                InputMode::ThemePicker => {
                    if let Some(m) = state.filtered_themes.get(state.theme_selected_pos) {
                        state.theme_index = m.index;
                        state.theme_pre_picker_index = m.index;
                    }
                    state.mode = InputMode::Normal;
                    let theme_name = state.theme().name.to_string();
                    state.status_banner = format!("Applied theme '{theme_name}'.");
                    vec![Effect::SaveTheme { theme_name }]
                }
                _ => Vec::new(),
            }
        }
        Action::OpenThemePicker => {
            state.theme_pre_picker_index = state.theme_index;
            state.theme_query.clear();
            state.recompute_theme_filter();
            state.theme_selected_pos = state
                .filtered_themes
                .iter()
                .position(|m| m.index == state.theme_index)
                .unwrap_or(0);
            state.mode = InputMode::ThemePicker;
            state.status_banner =
                "Theme Picker: type to fuzzy filter 23 palettes, Enter applies, Esc reverts.".to_string();
            Vec::new()
        }
        Action::CycleTheme => {
            state.theme_index = (state.theme_index + 1) % THEMES.len();
            state.theme_pre_picker_index = state.theme_index;
            let theme_name = state.theme().name.to_string();
            state.status_banner = format!("Switched theme to '{theme_name}'.");
            vec![Effect::SaveTheme { theme_name }]
        }
        Action::SelectTheme(idx) => {
            if idx < THEMES.len() {
                state.theme_index = idx;
                state.theme_pre_picker_index = idx;
                let theme_name = state.theme().name.to_string();
                state.status_banner = format!("Selected theme '{theme_name}'.");
                return vec![Effect::SaveTheme { theme_name }];
            }
            Vec::new()
        }
        Action::ToggleHelp => {
            if state.mode == InputMode::Help {
                state.mode = state.previous_non_help_mode;
            } else {
                state.previous_non_help_mode = state.mode;
                state.help_scroll = 0;
                state.mode = InputMode::Help;
            }
            Vec::new()
        }
        Action::OpenComposer => {
            populate_composer_targets(state);
            state.mode = InputMode::Composer;
            state.status_banner =
                "Task Dispatch Composer: Enter newline, Tab template, Shift+Tab difficulty, Ctrl+S submit."
                    .to_string();
            Vec::new()
        }
        Action::ComposerKeyEvent(key) => {
            if state.mode == InputMode::Composer {
                state.composer.textarea.input(key);
            }
            Vec::new()
        }
        Action::ComposerPaste(text) => {
            if state.mode == InputMode::Composer {
                state.composer.textarea.insert_str(&text);
            }
            Vec::new()
        }
        Action::ComposerUndo => {
            if state.mode == InputMode::Composer {
                state.composer.textarea.undo();
            }
            Vec::new()
        }
        Action::ComposerRedo => {
            if state.mode == InputMode::Composer {
                state.composer.textarea.redo();
            }
            Vec::new()
        }
        Action::ComposerCycleTemplate => {
            if state.mode == InputMode::Composer {
                state.composer.template_idx =
                    (state.composer.template_idx + 1) % DISPATCH_TEMPLATES.len();
            }
            Vec::new()
        }
        Action::ComposerCycleDifficulty => {
            if state.mode == InputMode::Composer {
                state.composer.difficulty_idx =
                    (state.composer.difficulty_idx + 1) % DISPATCH_DIFFICULTIES.len();
            }
            Vec::new()
        }
        Action::SubmitDispatch => {
            let objective = state.composer.objective_text();
            if objective.is_empty() {
                state.status_banner = "Cannot dispatch: objective text is empty.".to_string();
                return Vec::new();
            }
            state.composer.dispatching = true;
            state.mode = InputMode::Normal;
            state.active_tab = DetailTab::TasksOrchestrator;
            let template = state.composer.template().to_string();
            let difficulty = state.composer.difficulty().to_string();
            let target_label = state
                .composer
                .target_pillar
                .clone()
                .unwrap_or_else(|| state.composer.target_workspace_id.clone());
            state.status_banner = format!(
                "Dispatching '{template}' ({difficulty}) objective to {target_label}..."
            );
            vec![Effect::DispatchTask {
                repo_path: state.composer.target_repo.clone(),
                pillar: state.composer.target_pillar.clone(),
                workspace_id: state.composer.target_workspace_id.clone(),
                template,
                lead: state.composer.target_lead.clone(),
                seam: state.composer.target_seam.clone(),
                difficulty,
                objective,
            }]
        }
        Action::DispatchCompleted(result) => {
            state.composer.dispatching = false;
            match result {
                Ok(msg) => {
                    let mut fresh = tui_textarea::TextArea::default();
                    fresh.set_placeholder_text(
                        "Enter task objective for lead worker (multi-line supported; Ctrl+S dispatches)...",
                    );
                    state.composer.textarea = fresh;
                    state.status_banner = format!("Task dispatched: {msg}");
                    vec![Effect::LoadSnapshot {
                        explicit_repo: state.explicit_repo.clone(),
                        explicit_pillar: state.explicit_pillar.clone(),
                    }]
                }
                Err(err) => {
                    state.status_banner = format!("Dispatch error: {err}");
                    Vec::new()
                }
            }
        }
        Action::RunPillarCheck => start_verifier_run(state, VerifierStage::Execute),
        Action::RunPillarVerify => start_verifier_run(state, VerifierStage::Verify),
        Action::VerifierLineReceived { run_id, line } => {
            if state.verifier.active_run_id == Some(run_id) {
                state.verifier.log_lines.push(line);
                if state.verifier.log_lines.len() > 500 {
                    let drain_count = state.verifier.log_lines.len() - 500;
                    state.verifier.log_lines.drain(0..drain_count);
                }
            }
            Vec::new()
        }
        Action::VerifierCompleted { run_id, summary } => {
            if state.verifier.active_run_id == Some(run_id) {
                state.verifier.active_run_id = None;
                let outcome = if summary.accepted {
                    "ACCEPTED (exit 0)"
                } else if summary.exit_code == 1 {
                    "REJECTED (gate failure, exit 1)"
                } else {
                    "ERROR (config/infra, exit 2)"
                };
                state.status_banner = format!(
                    "Verifier [{} / {}]: {outcome}",
                    summary.pillar, summary.stage
                );
                state
                    .verifier
                    .log_lines
                    .push(format!("==> Result: {outcome}"));
                state.verifier.last_summary = Some(summary);
            }
            Vec::new()
        }
        Action::LaunchTmuxCockpit { attach } => {
            if let Some(effect) = build_cockpit_effect(state, attach) {
                let mode_str = if attach { "Attaching" } else { "Spawning detached" };
                state.status_banner = format!("{mode_str} workspaces-open tmux cockpit...");
                vec![effect]
            } else {
                state.status_banner = "No repository or pillar selected to open.".to_string();
                Vec::new()
            }
        }
        Action::CockpitLaunched(result) => {
            match result {
                Ok(msg) => {
                    state.status_banner = msg;
                    vec![Effect::LoadSnapshot {
                        explicit_repo: state.explicit_repo.clone(),
                        explicit_pillar: state.explicit_pillar.clone(),
                    }]
                }
                Err(err) => {
                    state.status_banner = format!("workspaces-open error: {err}");
                    Vec::new()
                }
            }
        }
        Action::Paste(text) => {
            match state.mode {
                InputMode::Composer => {
                    state.composer.textarea.insert_str(&text);
                }
                InputMode::Filter => {
                    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        state.filter_query.push_str(&clean);
                        state.selected_pos = 0;
                        state.recompute_tree_filter();
                    }
                }
                InputMode::ThemePicker => {
                    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        state.theme_query.push_str(&clean);
                        state.theme_selected_pos = 0;
                        state.recompute_theme_filter();
                        sync_preview_theme(state);
                    }
                }
                InputMode::Normal | InputMode::Help => {}
            }
            Vec::new()
        }
    }
}

fn sync_preview_theme(state: &mut AppState) {
    if let Some(m) = state.filtered_themes.get(state.theme_selected_pos) {
        if m.index < THEMES.len() {
            state.theme_index = m.index;
        }
    }
}

fn populate_composer_targets(state: &mut AppState) {
    let default_lead = state.default_lead_role.clone();
    if let Some(node) = state.selected_tree_node().cloned() {
        match node.kind {
            TreeNodeKind::Pillar(idx) => {
                if let Some(p) = state.pillars.get(idx) {
                    state.composer.target_repo = if p.checkout_exists {
                        p.checkout_path.clone()
                    } else {
                        p.repo_path.clone()
                    };
                    state.composer.target_pillar = Some(p.name.clone());
                    state.composer.target_workspace_id = p.workspace_id.clone();
                    state.composer.target_lead = if p.lead_role.is_empty() {
                        default_lead
                    } else {
                        p.lead_role.clone()
                    };
                    state.composer.target_seam = p.name.clone();
                }
            }
            TreeNodeKind::WorktreeSet(idx) => {
                if let Some(ws) = state.worktree_sets.get(idx) {
                    state.composer.target_repo = ws.repo_path.clone();
                    state.composer.target_pillar = ws.pillar.clone();
                    state.composer.target_workspace_id = ws.workspace_id.clone();
                    state.composer.target_lead = if ws.lead_role.is_empty() {
                        default_lead
                    } else {
                        ws.lead_role.clone()
                    };
                    state.composer.target_seam =
                        ws.pillar.clone().unwrap_or_else(|| "general".to_string());
                }
            }
            TreeNodeKind::Repository(idx) => {
                if let Some(repo) = state.repositories.get(idx) {
                    state.composer.target_repo = repo.local_path.clone();
                    if let Some(first_p) = state.pillars.iter().find(|p| p.repo_id == repo.id) {
                        state.composer.target_pillar = Some(first_p.name.clone());
                        state.composer.target_workspace_id = first_p.workspace_id.clone();
                        state.composer.target_seam = first_p.name.clone();
                    } else {
                        state.composer.target_pillar = None;
                        state.composer.target_workspace_id = format!("{}:default", repo.name);
                        state.composer.target_seam = "general".to_string();
                    }
                    state.composer.target_lead = default_lead;
                }
            }
        }
    }
}

fn start_verifier_run(state: &mut AppState, stage: VerifierStage) -> Vec<Effect> {
    let Some(pillar) = state.selected_pillar().cloned() else {
        state.status_banner = "Select a Hydrogen pillar to run verifier gates.".to_string();
        return Vec::new();
    };

    let run_id = state.verifier.next_run_id;
    state.verifier.next_run_id = state.verifier.next_run_id.wrapping_add(1);
    state.verifier.active_run_id = Some(run_id);
    state.verifier.pillar = Some(pillar.name.clone());
    state.verifier.stage = Some(stage);
    state.verifier.last_summary = None;

    let worktree = if pillar.checkout_exists {
        pillar.checkout_path.clone()
    } else {
        pillar.repo_path.clone()
    };

    state.verifier.log_lines = vec![
        format!(
            "==> Starting Hydrogen verifier (run #{run_id}): pillar={} stage={} worktree={}",
            pillar.name,
            stage.as_str(),
            worktree.display()
        ),
        "    Enforcing CARGO_INCREMENTAL=0, RUSTC_WRAPPER=/opt/homebrew/bin/sccache, rustfmt=forbidden"
            .to_string(),
    ];

    state.active_tab = DetailTab::VerifierOutput;
    state.detail_scroll = 0;
    state.status_banner = format!(
        "Running hydrogen_pillar_verifier.py --pillar {} --stage {}...",
        pillar.name,
        stage.as_str()
    );

    vec![Effect::RunVerifier {
        run_id,
        pillar: pillar.name,
        stage,
        worktree,
        verifier_script: state.verifier_script.clone(),
        repo_config: state.repo_config_path.clone(),
    }]
}

fn build_cockpit_effect(state: &AppState, attach: bool) -> Option<Effect> {
    let node = state.selected_tree_node()?;
    match node.kind {
        TreeNodeKind::Pillar(idx) => {
            let p = state.pillars.get(idx)?;
            Some(Effect::OpenTmuxCockpit {
                repo_path: p.repo_path.clone(),
                pillar: Some(p.name.clone()),
                set_name: None,
                attach,
            })
        }
        TreeNodeKind::WorktreeSet(idx) => {
            let ws = state.worktree_sets.get(idx)?;
            if ws.layout_mode == "pillar" && ws.pillar.is_some() {
                Some(Effect::OpenTmuxCockpit {
                    repo_path: ws.repo_path.clone(),
                    pillar: ws.pillar.clone(),
                    set_name: None,
                    attach,
                })
            } else {
                Some(Effect::OpenTmuxCockpit {
                    repo_path: ws.repo_path.clone(),
                    pillar: None,
                    set_name: Some(ws.set_name.clone()),
                    attach,
                })
            }
        }
        TreeNodeKind::Repository(idx) => {
            let repo = state.repositories.get(idx)?;
            let first_mounted_pillar = state
                .pillars
                .iter()
                .find(|p| p.repo_id == repo.id && p.checkout_exists)
                .map(|p| p.name.clone());
            if let Some(pillar) = first_mounted_pillar {
                Some(Effect::OpenTmuxCockpit {
                    repo_path: repo.local_path.clone(),
                    pillar: Some(pillar),
                    set_name: None,
                    attach,
                })
            } else {
                Some(Effect::OpenTmuxCockpit {
                    repo_path: repo.local_path.clone(),
                    pillar: None,
                    set_name: Some("default".to_string()),
                    attach,
                })
            }
        }
    }
}
