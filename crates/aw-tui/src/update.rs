use std::path::PathBuf;

use crate::action::{
    Action, DetailTab, Effect, InputMode, LaunchModeOption, VerifierStage, WorkspaceLaunchSpec,
};
use crate::providers::PERMISSION_PROFILES;
use crate::sessions::{paths_match_or_nested, sanitize_no_emoji, SessionLiveness, SessionRecord};
use crate::state::{
    AppState, ConfirmKillState, ContinuityChoice, LaunchField, RepoNodeKind, DISPATCH_DIFFICULTIES,
    DISPATCH_TEMPLATES,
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
            state.status_banner =
                "Refreshing pillars, sessions, repositories, and coordination state...".to_string();
            vec![Effect::LoadSnapshot {
                explicit_repo: state.explicit_repo.clone(),
                explicit_pillar: state.explicit_pillar.clone(),
            }]
        }
        Action::SnapshotLoaded(snapshot) => {
            let pillar_count = snapshot.pillars.len();
            let repo_count = snapshot.repositories.len();
            let sess_count = snapshot.sessions.len();
            let task_count = snapshot.tasks.len();
            state.apply_snapshot(*snapshot);
            state.status_banner = format!(
                "Loaded {repo_count} repo(s), {pillar_count} pillar(s), {sess_count} session(s), {task_count} task(s)."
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
                    let cur = state.active_selected_pos();
                    state.set_active_selected_pos(cur.saturating_sub(1));
                    state.detail_scroll = 0;
                }
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_sub(1);
                }
                InputMode::LaunchModal => {
                    step_launch_field(state, -1);
                }
                InputMode::FeatureModal => {
                    step_feature_focus(state, -1);
                }
                InputMode::Composer | InputMode::ConfirmKillSession => {}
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
                    let cur = state.active_selected_pos();
                    state.set_active_selected_pos(cur + 1);
                    state.detail_scroll = 0;
                }
                InputMode::Help => {
                    state.help_scroll = state.help_scroll.saturating_add(1);
                }
                InputMode::LaunchModal => {
                    step_launch_field(state, 1);
                }
                InputMode::FeatureModal => {
                    step_feature_focus(state, 1);
                }
                InputMode::Composer | InputMode::ConfirmKillSession => {}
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
                    let cur = state.active_selected_pos();
                    state.set_active_selected_pos(cur.saturating_sub(8));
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
                    let cur = state.active_selected_pos();
                    state.set_active_selected_pos(cur + 8);
                    state.detail_scroll = 0;
                }
            }
            Vec::new()
        }
        Action::NavigateTop => {
            state.set_active_selected_pos(0);
            state.detail_scroll = 0;
            Vec::new()
        }
        Action::NavigateBottom => {
            let len = state.active_list_len();
            if len > 0 {
                state.set_active_selected_pos(len - 1);
                state.detail_scroll = 0;
            }
            Vec::new()
        }
        Action::SwitchTab(tab) => {
            state.switch_tab(tab);
            Vec::new()
        }
        Action::NextTab => {
            let next = state.active_tab.next();
            state.switch_tab(next);
            Vec::new()
        }
        Action::PrevTab => {
            let prev = state.active_tab.prev();
            state.switch_tab(prev);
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
                state.status_banner = format!(
                    "Filter {}: type fuzzy query (nucleo-matcher), Enter locks, Esc clears.",
                    state.active_tab.title()
                );
            }
            Vec::new()
        }
        Action::CloseOverlay => {
            match state.mode {
                InputMode::Filter => {
                    if !state.filter_query.is_empty() {
                        state.filter_query.clear();
                        state.recompute_active_tab_filter();
                    }
                    state.mode = InputMode::Normal;
                    state.status_banner = "Filter cleared.".to_string();
                }
                InputMode::LaunchModal => {
                    state.mode = InputMode::Normal;
                    state.status_banner = "Cancelled Launch Configurator.".to_string();
                }
                InputMode::ConfirmKillSession => {
                    state.mode = InputMode::Normal;
                    state.status_banner =
                        "Cancelled; live tmux session remains active.".to_string();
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
                    state.status_banner =
                        "Closed Task Dispatch Composer (draft retained).".to_string();
                }
                InputMode::Help => {
                    state.mode = state.previous_non_help_mode;
                }
                InputMode::FeatureModal => {
                    state.mode = InputMode::Normal;
                    state.status_banner = "Cancelled feature jumpstart.".to_string();
                }
                InputMode::Normal => {}
            }
            Vec::new()
        }
        Action::FilterInputChar(ch) => {
            let clean_ch = if crate::sessions::is_emoji_char(ch) {
                return Vec::new();
            } else {
                ch
            };
            match state.mode {
                InputMode::Filter => {
                    state.filter_query.push(clean_ch);
                    state.set_active_selected_pos(0);
                    state.recompute_active_tab_filter();
                }
                InputMode::ThemePicker => {
                    state.theme_query.push(clean_ch);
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
                    state.set_active_selected_pos(0);
                    state.recompute_active_tab_filter();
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
                    state.recompute_active_tab_filter();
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
        Action::ConfirmSelection => match state.mode {
            InputMode::Filter => {
                state.mode = InputMode::Normal;
                let count = state.active_list_len();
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
        },
        Action::PrimaryEnter => {
            if state.active_tab == DetailTab::Sessions {
                if let Some(sess) = state.selected_session().cloned() {
                    return launch_or_attach_session_record(state, &sess);
                }
            }
            open_launch_configurator(state, false)
        }
        Action::OpenLaunchModal { detached } => open_launch_configurator(state, detached),
        Action::QuickAttachOrConfigure => {
            if state.active_tab == DetailTab::Sessions {
                if let Some(sess) = state.selected_session().cloned() {
                    if sess.state == SessionLiveness::Live {
                        return launch_or_attach_session_record(state, &sess);
                    }
                    state.populate_launch_modal(false, Some(sess));
                    state.mode = InputMode::LaunchModal;
                    state.status_banner =
                        "Session is saved (not live); configure launch to resume.".to_string();
                    return Vec::new();
                }
            }
            if let Some(spec) = build_quick_attach_spec_if_live(state) {
                state.status_banner = "Attaching directly to live tmux workspace...".to_string();
                vec![Effect::LaunchWorkspace { spec }]
            } else {
                open_launch_configurator(state, false)
            }
        }
        Action::LaunchPrevField => {
            if state.mode == InputMode::LaunchModal {
                step_launch_field(state, -1);
            }
            Vec::new()
        }
        Action::LaunchNextField => {
            if state.mode == InputMode::LaunchModal {
                step_launch_field(state, 1);
            }
            Vec::new()
        }
        Action::LaunchPrevOption => {
            if state.mode == InputMode::LaunchModal {
                cycle_launch_option(state, -1);
            }
            Vec::new()
        }
        Action::LaunchNextOption => {
            if state.mode == InputMode::LaunchModal {
                cycle_launch_option(state, 1);
            }
            Vec::new()
        }
        Action::LaunchToggleDetached => {
            if state.mode == InputMode::LaunchModal {
                state.launch_modal.detached = !state.launch_modal.detached;
            }
            Vec::new()
        }
        Action::ConfirmLaunch => {
            if state.mode != InputMode::LaunchModal {
                return Vec::new();
            }
            let spec = state.launch_modal.build_launch_spec(&state.providers);
            // Persist user preferences for next launch
            if let Some(lead) = spec.providers.first() {
                state.tui_prefs.last_provider = Some(lead.clone());
                if let Some(ref m) = spec.model {
                    state
                        .tui_prefs
                        .model_by_provider
                        .insert(lead.clone(), m.clone());
                }
                if let Some(ref e) = spec.effort {
                    state
                        .tui_prefs
                        .effort_by_provider
                        .insert(lead.clone(), e.clone());
                }
            }
            state.tui_prefs.last_mode = Some(spec.mode.clone());
            if let Some(ref prof) = spec.profile {
                state.tui_prefs.last_profile = Some(prof.clone());
            }
            state.mode = InputMode::Normal;
            let action_word = if spec.attach {
                "Launching"
            } else {
                "Spawning detached"
            };
            state.status_banner = format!("{action_word}: {}", spec.command_preview());
            vec![
                Effect::SaveTuiPrefs {
                    prefs: state.tui_prefs.clone(),
                },
                Effect::LaunchWorkspace { spec },
            ]
        }
        Action::ToggleGlobalSessions => {
            state.sessions_global_scope = !state.sessions_global_scope;
            state.recompute_sessions_filter();
            let scope_label = if state.sessions_global_scope {
                "GLOBAL (all repositories)"
            } else {
                "WORKSPACE (active repository & pillars)"
            };
            state.status_banner = format!(
                "Sessions scope: {scope_label} ({} visible).",
                state.filtered_sessions.len()
            );
            Vec::new()
        }
        Action::CopySessionId => {
            if let Some(sess) = state.selected_session() {
                if sess.has_provider_sid && !sess.session_id.is_empty() {
                    let sid = sess.session_id.clone();
                    state.status_banner = format!("Copying Session ID '{sid}' to clipboard...");
                    return vec![Effect::CopySessionId { session_id: sid }];
                }
            }
            state.status_banner =
                "No recorded provider Session ID on the current selection.".to_string();
            Vec::new()
        }
        Action::ClipboardCopied(res) => {
            match res {
                Ok(sid) => {
                    state.status_banner = format!("Copied Session ID '{sid}' to system clipboard.");
                }
                Err(err) => {
                    state.status_banner = format!("Clipboard copy failed: {err}");
                }
            }
            Vec::new()
        }
        Action::PromptKillSession => {
            if state.active_tab == DetailTab::Sessions {
                if let Some(sess) = state.selected_session().cloned() {
                    if sess.state == SessionLiveness::Live {
                        if let Some(tmux_session) = sess.tmux_session {
                            state.confirm_kill = ConfirmKillState {
                                tmux_session,
                                provider: sess.provider,
                                session_id: sess.session_id,
                                target_label: sess.target_label,
                            };
                            state.mode = InputMode::ConfirmKillSession;
                            state.status_banner =
                                "Confirm ending live tmux session (Enter/y confirm, Esc/n cancel)."
                                    .to_string();
                            return Vec::new();
                        }
                    }
                }
            } else if state.active_tab == DetailTab::Pillars {
                if let Some(pillar) = state.selected_pillar().cloned() {
                    if pillar.live_sessions > 0 {
                        state.confirm_kill = ConfirmKillState {
                            tmux_session: format!("workspace:{}", pillar.workspace_id),
                            provider: format!("{} live pane(s)", pillar.live_sessions),
                            session_id: pillar.workspace_id.clone(),
                            target_label: format!("pillar/{}", pillar.name),
                        };
                        state.mode = InputMode::ConfirmKillSession;
                        state.status_banner = format!(
                            "Confirm ending {} live session(s) for pillar/{} (Enter/y confirm, Esc/n cancel).",
                            pillar.live_sessions, pillar.name
                        );
                        return Vec::new();
                    }
                }
            } else if state.active_tab == DetailTab::Repos {
                if let Some(ws) = state.selected_worktree_set().cloned() {
                    if ws.live_sessions > 0 {
                        state.confirm_kill = ConfirmKillState {
                            tmux_session: format!("workspace:{}", ws.workspace_id),
                            provider: format!("{} live pane(s)", ws.live_sessions),
                            session_id: ws.workspace_id.clone(),
                            target_label: ws.set_name,
                        };
                        state.mode = InputMode::ConfirmKillSession;
                        state.status_banner =
                            "Confirm ending live workspace sessions (Enter/y confirm, Esc/n cancel)."
                                .to_string();
                        return Vec::new();
                    }
                }
            }
            state.status_banner =
                "Selected target has no live tmux session running (saved history on disk is preserved)."
                    .to_string();
            Vec::new()
        }
        Action::ConfirmKillSession => {
            if state.mode != InputMode::ConfirmKillSession {
                return Vec::new();
            }
            let tmux_session = state.confirm_kill.tmux_session.clone();
            let session_id = state.confirm_kill.session_id.clone();
            state.mode = InputMode::Normal;
            if tmux_session.is_empty() {
                return Vec::new();
            }
            state.status_banner =
                format!("Ending live tmux session '{tmux_session}' (history preserved)...");
            vec![Effect::KillTmuxSession {
                tmux_session,
                session_id,
            }]
        }
        Action::SessionKilled(res) => match res {
            Ok(msg) => {
                state.status_banner = msg;
                vec![Effect::LoadSnapshot {
                    explicit_repo: state.explicit_repo.clone(),
                    explicit_pillar: state.explicit_pillar.clone(),
                }]
            }
            Err(err) => {
                state.status_banner = format!("Failed to end tmux session: {err}");
                Vec::new()
            }
        },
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
                "Theme Picker: type to fuzzy filter 23 palettes, Enter applies, Esc reverts."
                    .to_string();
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
                state.composer.textarea.insert_str(sanitize_multiline(&text));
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
            state.switch_tab(DetailTab::Tasks);
            let template = state.composer.template().to_string();
            let difficulty = state.composer.difficulty().to_string();
            let target_label = state
                .composer
                .target_pillar
                .clone()
                .unwrap_or_else(|| state.composer.target_workspace_id.clone());
            state.status_banner =
                format!("Dispatching '{template}' ({difficulty}) objective to {target_label}...");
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
                    state.status_banner = format!("Task dispatched: {}", sanitize_no_emoji(&msg));
                    vec![Effect::LoadSnapshot {
                        explicit_repo: state.explicit_repo.clone(),
                        explicit_pillar: state.explicit_pillar.clone(),
                    }]
                }
                Err(err) => {
                    state.status_banner = format!("Dispatch error: {}", sanitize_no_emoji(&err));
                    Vec::new()
                }
            }
        }
        Action::RunPillarCheck => start_verifier_run(state, VerifierStage::Execute),
        Action::RunPillarVerify => {
            if state.active_tab == DetailTab::Features {
                start_feature_verify(state)
            } else {
                start_verifier_run(state, VerifierStage::Verify)
            }
        }
        Action::OpenFeatureModal { global } => open_feature_modal(state, global),
        Action::FeatureInputChar(ch) => {
            apply_feature_char(state, ch);
            Vec::new()
        }
        Action::FeatureBackspace => {
            apply_feature_backspace(state);
            Vec::new()
        }
        Action::FeatureFocusNext => {
            step_feature_focus(state, 1);
            Vec::new()
        }
        Action::FeatureFocusPrev => {
            step_feature_focus(state, -1);
            Vec::new()
        }
        Action::FeatureTogglePillar => {
            toggle_feature_pillar(state);
            Vec::new()
        }
        Action::FeatureSubmit => submit_feature(state),
        Action::FeatureCommandCompleted(result) => match result {
            Ok(msg) => {
                state.status_banner = sanitize_no_emoji(&msg);
                vec![Effect::LoadSnapshot {
                    explicit_repo: state.explicit_repo.clone(),
                    explicit_pillar: state.explicit_pillar.clone(),
                }]
            }
            Err(err) => {
                state.status_banner = format!("Feature command failed: {}", sanitize_no_emoji(&err));
                vec![Effect::LoadSnapshot {
                    explicit_repo: state.explicit_repo.clone(),
                    explicit_pillar: state.explicit_pillar.clone(),
                }]
            }
        },
        Action::RunFeatureLand => start_feature_land(state),
        Action::VerifierLineReceived { run_id, line } => {
            if state.verifier.active_run_id == Some(run_id) {
                state.verifier.log_lines.push(sanitize_no_emoji(&line));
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
        Action::CockpitLaunched(result) => match result {
            Ok(msg) => {
                state.status_banner = sanitize_no_emoji(&msg);
                vec![Effect::LoadSnapshot {
                    explicit_repo: state.explicit_repo.clone(),
                    explicit_pillar: state.explicit_pillar.clone(),
                }]
            }
            Err(err) => {
                state.status_banner = format!("workspaces-open error: {}", sanitize_no_emoji(&err));
                Vec::new()
            }
        },
        Action::Paste(text) => {
            match state.mode {
                InputMode::Composer => {
                    state
                        .composer
                        .textarea
                        .insert_str(sanitize_multiline(&text));
                }
                InputMode::Filter => {
                    let clean = sanitize_no_emoji(&text);
                    if !clean.is_empty() {
                        state.filter_query.push_str(&clean);
                        state.set_active_selected_pos(0);
                        state.recompute_active_tab_filter();
                    }
                }
                InputMode::ThemePicker => {
                    let clean = sanitize_no_emoji(&text);
                    if !clean.is_empty() {
                        state.theme_query.push_str(&clean);
                        state.theme_selected_pos = 0;
                        state.recompute_theme_filter();
                        sync_preview_theme(state);
                    }
                }
                _ => {}
            }
            Vec::new()
        }
    }
}

fn sanitize_multiline(input: &str) -> String {
    input
        .chars()
        .filter(|&c| !crate::sessions::is_emoji_char(c))
        .collect()
}

fn sync_preview_theme(state: &mut AppState) {
    if let Some(m) = state.filtered_themes.get(state.theme_selected_pos) {
        if m.index < THEMES.len() {
            state.theme_index = m.index;
        }
    }
}

fn open_launch_configurator(state: &mut AppState, detached: bool) -> Vec<Effect> {
    let preselected_session = if state.active_tab == DetailTab::Sessions {
        state.selected_session().cloned()
    } else {
        None
    };
    state.populate_launch_modal(detached, preselected_session);
    state.mode = InputMode::LaunchModal;
    state.status_banner =
        "Configure Launch: Up/Down field, Left/Right change option, Enter launch, Esc cancel."
            .to_string();
    Vec::new()
}

fn build_quick_attach_spec_if_live(state: &AppState) -> Option<WorkspaceLaunchSpec> {
    if state.active_tab == DetailTab::Features {
        return None;
    }
    if state.active_tab == DetailTab::Repos {
        let node = state.selected_repo_node()?;
        match node.kind {
            RepoNodeKind::WorktreeSet(ws_idx) => {
                let ws = state.worktree_sets.get(ws_idx)?;
                let is_live = state.live_panel_by_wid.contains_key(&ws.workspace_id)
                    || ws.live_sessions > 0;
                if !is_live {
                    return None;
                }
                return Some(WorkspaceLaunchSpec {
                    repo_path: ws.repo_path.clone(),
                    pillar: ws.pillar.clone(),
                    slice: None,
                    set_name: ws.pillar.is_none().then(|| ws.set_name.clone()),
                    attach_live_only: true,
                    mode: "solo".to_string(),
                    providers: Vec::new(),
                    orchestrator_provider: None,
                    model: None,
                    effort: None,
                    profile: None,
                    resume_session: None,
                    continue_latest: false,
                    attach: true,
                    direct_tmux_session: state.live_panel_by_wid.get(&ws.workspace_id).cloned(),
                });
            }
            RepoNodeKind::Repository(idx) => {
                let repo = state.repositories.get(idx)?;
                let wid = format!("{}:default", repo.id.trim_start_matches("local:"));
                if !state.live_panel_by_wid.contains_key(&wid) {
                    return None;
                }
                return Some(WorkspaceLaunchSpec {
                    repo_path: repo.local_path.clone(),
                    pillar: None,
                    slice: None,
                    set_name: Some("default".to_string()),
                    attach_live_only: true,
                    mode: "solo".to_string(),
                    providers: Vec::new(),
                    orchestrator_provider: None,
                    model: None,
                    effort: None,
                    profile: None,
                    resume_session: None,
                    continue_latest: false,
                    attach: true,
                    direct_tmux_session: state.live_panel_by_wid.get(&wid).cloned(),
                });
            }
        }
    }

    let pillar = state.selected_pillar()?;
    let is_live =
        state.live_panel_by_wid.contains_key(&pillar.workspace_id) || pillar.live_sessions > 0;
    if !is_live {
        return None;
    }
    Some(WorkspaceLaunchSpec {
        repo_path: pillar.repo_path.clone(),
        pillar: Some(pillar.name.clone()),
        slice: None,
        set_name: None,
        attach_live_only: true,
        mode: "solo".to_string(),
        providers: Vec::new(),
        orchestrator_provider: None,
        model: None,
        effort: None,
        profile: None,
        resume_session: None,
        continue_latest: false,
        attach: true,
        direct_tmux_session: state.live_panel_by_wid.get(&pillar.workspace_id).cloned(),
    })
}

fn launch_or_attach_session_record(state: &mut AppState, sess: &SessionRecord) -> Vec<Effect> {
    let mut repo_path = sess.directory.clone();
    let mut pillar = None;
    let mut set_name = Some("default".to_string());
    let mut profile = "trusted".to_string();

    if let Some(p) = state
        .pillars
        .iter()
        .find(|p| paths_match_or_nested(&sess.directory, &p.checkout_path))
    {
        repo_path = p.repo_path.clone();
        pillar = Some(p.name.clone());
        set_name = None;
        profile = "pillar-writer".to_string();
    } else if let Some(r) = state
        .repositories
        .iter()
        .find(|r| paths_match_or_nested(&sess.directory, &r.local_path))
    {
        repo_path = r.local_path.clone();
    }

    if sess.state == SessionLiveness::Live {
        let direct = sess
            .tmux_panel_session
            .clone()
            .or_else(|| sess.tmux_session.clone());
        let spec = WorkspaceLaunchSpec {
            repo_path,
            pillar,
            slice: None,
            set_name,
            attach_live_only: true,
            mode: "solo".to_string(),
            providers: Vec::new(),
            orchestrator_provider: None,
            model: None,
            effort: None,
            profile: None,
            resume_session: None,
            continue_latest: false,
            attach: true,
            direct_tmux_session: direct,
        };
        state.status_banner = format!("Attaching to live session '{}'...", sess.session_id);
        return vec![Effect::LaunchWorkspace { spec }];
    }

    let spec = WorkspaceLaunchSpec {
        repo_path,
        pillar,
        slice: None,
        set_name,
        attach_live_only: false,
        mode: "solo".to_string(),
        providers: vec![sess.provider.clone()],
        orchestrator_provider: None,
        model: sess.model.clone(),
        effort: sess.effort.clone(),
        profile: Some(profile),
        resume_session: Some(sess.session_id.clone()),
        continue_latest: false,
        attach: true,
        direct_tmux_session: None,
    };
    state.status_banner = format!(
        "Resuming {} Session ID '{}' in tmux...",
        sess.provider, sess.session_id
    );
    vec![Effect::LaunchWorkspace { spec }]
}

fn step_launch_field(state: &mut AppState, delta: isize) {
    let len = state.launch_modal.visible_fields().len();
    if len == 0 {
        return;
    }
    let cur = state.launch_modal.focused_field_pos.min(len - 1) as isize;
    let next = (cur + delta).rem_euclid(len as isize) as usize;
    state.launch_modal.focused_field_pos = next;
}

fn wrap_index(cur: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        0
    } else {
        ((cur as isize) + delta).rem_euclid(len as isize) as usize
    }
}

fn cycle_launch_option(state: &mut AppState, delta: isize) {
    let field = state.launch_modal.focused_field();
    let prov_len = state.providers.len().max(1);

    match field {
        LaunchField::Mode => {
            let prev_mode = state.launch_modal.selected_mode();
            let m_len = state.launch_modal.mode_options.len();
            state.launch_modal.mode_idx = wrap_index(state.launch_modal.mode_idx, m_len, delta);
            let next_mode = state.launch_modal.selected_mode();

            if next_mode == LaunchModeOption::ResumeSession
                && matches!(state.launch_modal.selected_continuity(), ContinuityChoice::Fresh)
            {
                if state.launch_modal.continuity_options.len() > 2 {
                    state.launch_modal.continuity_idx = 2;
                    if let ContinuityChoice::SavedSession(rec) =
                        state.launch_modal.selected_continuity().clone()
                    {
                        if let Some(p_idx) =
                            state.providers.iter().position(|p| p.id == rec.provider)
                        {
                            state.launch_modal.lead_provider_idx = p_idx;
                            state
                                .launch_modal
                                .sync_model_effort_for_provider(&state.providers, &state.tui_prefs);
                        }
                    }
                } else if state.launch_modal.continuity_options.len() > 1 {
                    state.launch_modal.continuity_idx = 1;
                }
            } else if prev_mode == LaunchModeOption::ResumeSession
                && next_mode != LaunchModeOption::ResumeSession
            {
                state.launch_modal.continuity_idx = 0;
            }
            state.launch_modal.clamp_focus();
        }
        LaunchField::LeadProvider => {
            state.launch_modal.lead_provider_idx =
                wrap_index(state.launch_modal.lead_provider_idx, prov_len, delta);
            state
                .launch_modal
                .sync_model_effort_for_provider(&state.providers, &state.tui_prefs);
            if let ContinuityChoice::SavedSession(rec) = state.launch_modal.selected_continuity() {
                let cur_prov = state
                    .launch_modal
                    .lead_provider(&state.providers)
                    .map(|p| p.id.as_str())
                    .unwrap_or("");
                if rec.provider != cur_prov {
                    state.launch_modal.continuity_idx = 0;
                }
            }
        }
        LaunchField::ReviewerProvider => {
            state.launch_modal.reviewer_provider_idx =
                wrap_index(state.launch_modal.reviewer_provider_idx, prov_len, delta);
        }
        LaunchField::VerifierProvider => {
            state.launch_modal.verifier_provider_idx =
                wrap_index(state.launch_modal.verifier_provider_idx, prov_len, delta);
        }
        LaunchField::OrchestratorProvider => {
            state.launch_modal.orchestrator_provider_idx =
                wrap_index(state.launch_modal.orchestrator_provider_idx, prov_len, delta);
        }
        LaunchField::Model => {
            let m_len = state.launch_modal.model_choices(&state.providers).len();
            state.launch_modal.model_idx = wrap_index(state.launch_modal.model_idx, m_len, delta);
            let eff_len = state.launch_modal.effort_choices(&state.providers).len();
            if state.launch_modal.effort_idx >= eff_len {
                state.launch_modal.effort_idx = 0;
            }
        }
        LaunchField::Effort => {
            let e_len = state.launch_modal.effort_choices(&state.providers).len();
            state.launch_modal.effort_idx =
                wrap_index(state.launch_modal.effort_idx, e_len, delta);
        }
        LaunchField::Profile => {
            state.launch_modal.profile_idx = wrap_index(
                state.launch_modal.profile_idx,
                PERMISSION_PROFILES.len(),
                delta,
            );
        }
        LaunchField::Continuity => {
            let c_len = state.launch_modal.continuity_options.len();
            state.launch_modal.continuity_idx =
                wrap_index(state.launch_modal.continuity_idx, c_len, delta);
            if let ContinuityChoice::SavedSession(rec) =
                state.launch_modal.selected_continuity().clone()
            {
                if let Some(p_idx) = state.providers.iter().position(|p| p.id == rec.provider) {
                    state.launch_modal.lead_provider_idx = p_idx;
                    state
                        .launch_modal
                        .sync_model_effort_for_provider(&state.providers, &state.tui_prefs);
                }
            }
        }
    }
}

fn populate_composer_targets(state: &mut AppState) {
    let default_lead = state
        .tui_prefs
        .last_provider
        .clone()
        .unwrap_or_else(|| state.default_lead_role.clone());

    if let Some(p) = state.selected_pillar().cloned() {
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
    } else if let Some(repo) = state.selected_repo().cloned() {
        state.composer.target_repo = repo.local_path.clone();
        state.composer.target_pillar = None;
        state.composer.target_workspace_id = format!("{}:default", repo.name);
        state.composer.target_lead = default_lead;
        state.composer.target_seam = "general".to_string();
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

    state.switch_tab(DetailTab::Tasks);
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

fn feature_slug_error(slug: &str) -> Option<String> {
    let shape_ok = (2..=48).contains(&slug.len())
        && slug.chars().enumerate().all(|(idx, ch)| {
            if idx == 0 {
                ch.is_ascii_lowercase() || ch.is_ascii_digit()
            } else {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'
            }
        });
    if !shape_ok {
        return Some(format!(
            "invalid slug '{slug}'; expected ^[a-z0-9][a-z0-9-]{{1,47}}$"
        ));
    }
    if slug.ends_with("-retry") || slug.ends_with("-repair") || slug.ends_with("-v2") {
        return Some(format!(
            "rejected slug '{slug}'; anti-sprawl rule forbids suffixes -retry, -repair, and -v2"
        ));
    }
    None
}

fn open_feature_modal(state: &mut AppState, global: bool) -> Vec<Effect> {
    if !matches!(state.mode, InputMode::Normal | InputMode::Filter) {
        return Vec::new();
    }
    if !global && !matches!(state.active_tab, DetailTab::Pillars | DetailTab::Features) {
        state.status_banner =
            "Jumpstart Feature is available from Pillars, Features, or N.".to_string();
        return Vec::new();
    }
    let repo = state.selected_repo().cloned();
    let repo_path = repo
        .as_ref()
        .map(|item| item.local_path.clone())
        .unwrap_or_else(|| PathBuf::from("."));
    let mut available: Vec<String> = state
        .pillars
        .iter()
        .filter(|pillar| repo.as_ref().map(|item| pillar.repo_id == item.id).unwrap_or(true))
        .map(|pillar| pillar.name.clone())
        .collect();
    if available.is_empty() {
        available = crate::state::HYDROGEN_PILLAR_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect();
    }
    let mut unique = Vec::new();
    for name in available {
        if !unique.iter().any(|existing: &String| existing == &name) {
            unique.push(name);
        }
    }
    let mut selected = vec![false; unique.len()];
    if state.active_tab == DetailTab::Pillars {
        if let Some(pillar) = state.selected_pillar() {
            if let Some(idx) = unique.iter().position(|name| name == &pillar.name) {
                selected[idx] = true;
            }
        }
    }
    let mut modal = crate::state::FeatureModalState {
        repo_path,
        slug: String::new(),
        objective: String::new(),
        available: unique,
        selected,
        pillar_cursor: 0,
        pillar_csv: String::new(),
        focus: 0,
        error: String::new(),
    };
    modal.pillar_cursor = modal
        .selected
        .iter()
        .position(|on| *on)
        .unwrap_or(0);
    modal.rewrite_csv();
    state.feature_modal = modal;
    state.mode = InputMode::FeatureModal;
    state.status_banner =
        "Jumpstart Feature: type slug and objective, Space toggles pillars, Enter starts."
            .to_string();
    Vec::new()
}

fn step_feature_focus(state: &mut AppState, delta: isize) {
    if state.mode != InputMode::FeatureModal {
        return;
    }
    let modal = &mut state.feature_modal;
    if modal.focus == 2 && !modal.available.is_empty() {
        if delta < 0 {
            if modal.pillar_cursor > 0 {
                modal.pillar_cursor -= 1;
                return;
            }
            modal.focus = 1;
            return;
        }
        if modal.pillar_cursor + 1 < modal.available.len() {
            modal.pillar_cursor += 1;
            return;
        }
        return;
    }
    if delta < 0 {
        modal.focus = modal.focus.saturating_sub(1);
    } else if modal.focus < 2 {
        modal.focus += 1;
    } else {
        modal.focus = 0;
    }
}

fn toggle_feature_pillar(state: &mut AppState) {
    if state.mode != InputMode::FeatureModal || state.feature_modal.available.is_empty() {
        return;
    }
    let modal = &mut state.feature_modal;
    let idx = modal.pillar_cursor.min(modal.available.len() - 1);
    if idx < modal.selected.len() {
        modal.selected[idx] = !modal.selected[idx];
    }
    modal.focus = 2;
    modal.rewrite_csv();
}

fn apply_feature_char(state: &mut AppState, ch: char) {
    if state.mode != InputMode::FeatureModal || crate::sessions::is_emoji_char(ch) || ch.is_control() {
        return;
    }
    if state.feature_modal.focus == 2 && ch == ' ' {
        toggle_feature_pillar(state);
        return;
    }
    let modal = &mut state.feature_modal;
    modal.error.clear();
    match modal.focus {
        0 => {
            if (ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-') && modal.slug.len() < 48 {
                modal.slug.push(ch);
            }
        }
        1 => modal.objective.push(ch),
        _ => {
            if ch == ',' || ch.is_ascii_alphanumeric() || ch == '-' {
                modal.pillar_csv.push(ch);
                modal.apply_csv();
                modal.focus = 2;
            }
        }
    }
}

fn apply_feature_backspace(state: &mut AppState) {
    if state.mode != InputMode::FeatureModal {
        return;
    }
    let modal = &mut state.feature_modal;
    match modal.focus {
        0 => {
            modal.slug.pop();
        }
        1 => {
            modal.objective.pop();
        }
        _ => {
            modal.pillar_csv.pop();
            modal.apply_csv();
        }
    }
}

fn submit_feature(state: &mut AppState) -> Vec<Effect> {
    if state.mode != InputMode::FeatureModal {
        return Vec::new();
    }
    let slug = state.feature_modal.slug.trim().to_string();
    let objective = state.feature_modal.objective.trim().to_string();
    let pillars = state.feature_modal.selected_pillars();
    if let Some(err) = feature_slug_error(&slug) {
        state.feature_modal.error = err.clone();
        state.status_banner = err;
        return Vec::new();
    }
    if pillars.is_empty() {
        let err = "select at least one pillar".to_string();
        state.feature_modal.error = err.clone();
        state.status_banner = err;
        return Vec::new();
    }
    if objective.is_empty() {
        let err = "objective is required".to_string();
        state.feature_modal.error = err.clone();
        state.status_banner = err;
        return Vec::new();
    }
    let repo_path = state.feature_modal.repo_path.clone();
    state.mode = InputMode::Normal;
    state.switch_tab(DetailTab::Features);
    state.status_banner = format!("Starting feature {slug}...");
    vec![Effect::StartFeature {
        repo_path,
        slug,
        pillars,
        objective,
    }]
}

fn start_feature_verify(state: &mut AppState) -> Vec<Effect> {
    let Some(feature) = state.selected_feature() else {
        state.status_banner = "No feature selected.".to_string();
        return Vec::new();
    };
    let repo_path = feature.repo_path.clone();
    let slug = feature.slug.clone();
    state.status_banner = format!("Verifying feature {slug}...");
    vec![Effect::RunFeatureVerify { repo_path, slug }]
}

fn start_feature_land(state: &mut AppState) -> Vec<Effect> {
    if state.active_tab != DetailTab::Features {
        state.status_banner = "Land is available on [5] Features.".to_string();
        return Vec::new();
    }
    let Some(feature) = state.selected_feature() else {
        state.status_banner = "No feature selected.".to_string();
        return Vec::new();
    };
    if feature.status != "verified" {
        state.status_banner = format!(
            "Land requires verified status (current: {}).",
            feature.status
        );
        return Vec::new();
    }
    let repo_path = feature.repo_path.clone();
    let slug = feature.slug.clone();
    state.status_banner = format!("Landing feature {slug}...");
    vec![Effect::RunFeatureLand { repo_path, slug }]
}
