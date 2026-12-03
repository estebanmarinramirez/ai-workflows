use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::action::{DetailTab, InputMode};
use crate::keymap::generate_help_rows;
use crate::providers::PERMISSION_PROFILES;
use crate::sessions::{sanitize_no_emoji, SessionLiveness};
use crate::state::{
    AppState, ContinuityChoice, LaunchField, RepoNodeKind, DISPATCH_DIFFICULTIES,
    DISPATCH_TEMPLATES,
};
use crate::theme::{Theme, ThemePalette, THEMES};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameGeometry {
    pub viewport: Rect,
    pub header: Rect,
    pub left_rail: Rect,
    pub center_pane: Rect,
    pub center_tabs: Rect,
    pub center_body: Rect,
    pub status_bar: Rect,
    pub modal: Option<Rect>,
}

/// Strictly read-only TEA view renderer.
/// Never mutates `AppState` and never panics regardless of terminal geometry.
pub fn draw(frame: &mut Frame, state: &AppState, geom: &mut FrameGeometry) {
    let area = frame.area();
    *geom = FrameGeometry {
        viewport: area,
        ..FrameGeometry::default()
    };

    if area.width == 0 || area.height == 0 {
        return;
    }

    let palette = state.theme();
    let theme = palette.semantic();
    frame.render_widget(Block::default().style(theme.surface_style()), area);

    // Compact layout fallback for ultra-tiny viewports (e.g. 10x4 torture test)
    if area.height <= 6 || area.width < 28 {
        draw_compact_cockpit(frame, state, geom, &theme, area);
        if is_modal_mode(state.mode) {
            draw_active_modal(frame, state, geom, palette, &theme, area);
        }
        return;
    }

    let footer_h = if area.height >= 16 { 2 } else { 1 };
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(footer_h),
        ])
        .split(area);

    geom.header = vertical[0];
    let body = vertical[1];
    geom.status_bar = vertical[2];

    // Responsive master/detail reflow:
    // >= 100 columns -> two-column horizontal split
    // < 100 columns  -> vertical stacked split
    if area.width >= 100 {
        let master_pct = match state.active_tab {
            DetailTab::Sessions => 56,
            DetailTab::Pillars => 42,
            DetailTab::Repos => 42,
            DetailTab::Tasks => 40,
            DetailTab::Features => 42,
        };
        let horiz = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(master_pct),
                Constraint::Min(28),
            ])
            .split(body);
        geom.left_rail = horiz[0];
        geom.center_pane = horiz[1];
    } else {
        let vert_split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage(46),
                Constraint::Min(4),
            ])
            .split(body);
        geom.left_rail = vert_split[0];
        geom.center_pane = vert_split[1];
    }

    draw_header_bar(frame, state, &theme, geom.header);
    draw_master_pane(frame, state, &theme, geom.left_rail);
    draw_inspector_pane(frame, state, geom, &theme, geom.center_pane);
    draw_footer_bars(frame, state, &theme, geom.status_bar);

    if is_modal_mode(state.mode) {
        draw_active_modal(frame, state, geom, palette, &theme, area);
    }
}

const fn is_modal_mode(mode: InputMode) -> bool {
    matches!(
        mode,
        InputMode::LaunchModal
            | InputMode::ConfirmKillSession
            | InputMode::Composer
            | InputMode::ThemePicker
            | InputMode::Help
            | InputMode::FeatureModal
    )
}

fn draw_compact_cockpit(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    area: Rect,
) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1.min(area.height.saturating_sub(2))),
        ])
        .split(area);

    geom.header = rows[0];
    geom.center_pane = rows[1];
    geom.center_body = rows[1];
    geom.status_bar = rows[2];

    let title = truncate_chars(
        &format!(
            "AW COCKPIT [{}] {}",
            state.mode.label(),
            state
                .selected_pillar()
                .map(|p| p.name.as_str())
                .unwrap_or("workspace")
        ),
        area.width as usize,
    );
    frame.render_widget(Paragraph::new(title).style(theme.tab_active_style()), rows[0]);

    let summary = match state.active_tab {
        DetailTab::Pillars => state
            .selected_pillar()
            .map(|p| format!("{} [{}]", p.branch, p.cleanliness_badge()))
            .unwrap_or_else(|| "Pillars".to_string()),
        DetailTab::Repos => format!("Repos: {}", state.repositories.len()),
        DetailTab::Sessions => format!("Sessions: {}", state.filtered_sessions.len()),
        DetailTab::Tasks => format!("Tasks: {}", state.tasks.len()),
        DetailTab::Features => format!("Features: {}", state.features.len()),
    };
    frame.render_widget(
        Paragraph::new(truncate_chars(&summary, rows[1].width as usize))
            .style(theme.surface_style()),
        rows[1],
    );

    if rows[2].height > 0 {
        let clean_status = sanitize_no_emoji(&state.status_banner);
        frame.render_widget(
            Paragraph::new(truncate_chars(&clean_status, rows[2].width as usize))
                .style(theme.elevated_style()),
            rows[2],
        );
    }
}

fn draw_header_bar(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(Block::default().style(theme.elevated_style()), area);

    let repo_name = state
        .selected_repo()
        .map(|r| r.name.as_str())
        .unwrap_or("workspace");
    let live_count = state.total_live_sessions();
    let sess_count = state.scoped_session_indices.len();

    let mut spans: Vec<Span> = vec![
        Span::styled(" AW COCKPIT ", theme.tab_active_style()),
        Span::styled(" | ", theme.muted_style()),
        Span::styled(
            truncate_chars(repo_name, 18),
            theme.primary_accent_style(),
        ),
        Span::styled(" | ", theme.muted_style()),
    ];

    let tab_labels = [
        (
            DetailTab::Pillars,
            format!("[1] Pillars ({})", state.pillars.len()),
        ),
        (DetailTab::Repos, "[2] Repos".to_string()),
        (
            DetailTab::Sessions,
            format!("[3] Sessions ({sess_count})"),
        ),
        (DetailTab::Tasks, "[4] Tasks".to_string()),
        (
            DetailTab::Features,
            format!("[5] Features ({})", state.features.len()),
        ),
    ];

    for (idx, (tab, label)) in tab_labels.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw(" "));
        }
        if *tab == state.active_tab {
            spans.push(Span::styled(format!(" {label} "), theme.tab_active_style()));
        } else {
            spans.push(Span::styled(format!(" {label} "), theme.elevated_style()));
        }
    }

    if area.width >= 72 {
        spans.push(Span::raw(" "));
        let help_style = if state.mode == InputMode::Help {
            theme.tab_active_style()
        } else {
            theme.key_cap_style()
        };
        spans.push(Span::styled(" [?] Hotkeys ", help_style));
    }

    if area.width >= 96 {
        spans.push(Span::styled(" | ", theme.muted_style()));
        let live_style = if live_count > 0 {
            theme.live_style()
        } else {
            theme.muted_style()
        };
        spans.push(Span::styled(format!("LIVE: {live_count}"), live_style));
    }

    if area.width >= 122 {
        spans.push(Span::styled("  PROVIDERS: ", theme.muted_style()));
        let any_installed = state.providers.iter().any(|p| p.installed);
        for (i, prov) in state.providers.iter().take(4).enumerate() {
            if i > 0 {
                spans.push(Span::styled(", ", theme.muted_style()));
            }
            let st = if !any_installed || prov.installed {
                theme.provider_style(&prov.id)
            } else {
                theme.muted_style()
            };
            spans.push(Span::styled(prov.id.clone(), st));
        }
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme.elevated_style()),
        area,
    );
}

fn draw_master_pane(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let is_filter = state.mode == InputMode::Filter;
    let border_style = if state.mode == InputMode::Normal || is_filter {
        theme.border_focus_style()
    } else {
        theme.border_muted_style()
    };

    let base_title = match state.active_tab {
        DetailTab::Pillars => format!(
            " Hydrogen Pillars ({}/{}) ",
            state.filtered_pillars.len(),
            state.pillars.len()
        ),
        DetailTab::Repos => format!(
            " Repositories & Sets ({}/{}) ",
            state.filtered_repos.len(),
            state.repo_nodes.len()
        ),
        DetailTab::Sessions => {
            let scope = if state.sessions_global_scope {
                "Global"
            } else {
                "Workspace"
            };
            format!(
                " Sessions [{scope} · {}/{}] (g: toggle scope) ",
                state.filtered_sessions.len(),
                state.scoped_session_indices.len()
            )
        }
        DetailTab::Tasks => format!(
            " Coordination Tasks ({}/{}) ",
            state.filtered_tasks.len(),
            state.tasks.len()
        ),
        DetailTab::Features => format!(
            " Feature Slices ({}/{}) ",
            state.filtered_features.len(),
            state.features.len()
        ),
    };

    let block = Block::default()
        .title(truncate_chars(
            &base_title,
            area.width.saturating_sub(2) as usize,
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .style(theme.surface_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let content_area = if (is_filter || !state.filter_query.is_empty()) && inner.height >= 3 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(inner);
        let cursor = if is_filter { "_" } else { "" };
        let filter_line = format!(" / {}{cursor}", sanitize_no_emoji(&state.filter_query));
        frame.render_widget(
            Paragraph::new(truncate_chars(&filter_line, chunks[0].width as usize))
                .style(theme.primary_accent_style()),
            chunks[0],
        );
        chunks[1]
    } else {
        inner
    };

    match state.active_tab {
        DetailTab::Pillars => draw_pillars_list(frame, state, theme, content_area),
        DetailTab::Repos => draw_repos_list(frame, state, theme, content_area),
        DetailTab::Sessions => draw_sessions_table(frame, state, theme, content_area),
        DetailTab::Tasks => draw_tasks_list(frame, state, theme, content_area),
        DetailTab::Features => draw_features_list(frame, state, theme, content_area),
    }
}

fn draw_pillars_list(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if state.filtered_pillars.is_empty() {
        frame.render_widget(
            Paragraph::new(" No pillars match active filter.").style(theme.muted_style()),
            area,
        );
        return;
    }

    let visible_rows = area.height as usize;
    let offset = scroll_window_offset(state.pillar_selected_pos, visible_rows);
    let mut items = Vec::with_capacity(visible_rows);

    for (vis_idx, scored) in state
        .filtered_pillars
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let p = &state.pillars[scored.index];
        let selected = vis_idx == state.pillar_selected_pos;
        let row_base = if selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };
        let marker = if selected { "> " } else { "  " };
        let badge = p.cleanliness_badge();
        let badge_style = if selected {
            row_base
        } else if !p.checkout_exists {
            theme.muted_style()
        } else if p.dirty_count == 0 {
            theme.ok_style()
        } else {
            theme.warn_style()
        };

        let mut spans = vec![
            Span::styled(format!("{marker}{:<11} ", p.name), row_base),
            Span::styled(
                format!("{:<17} ", truncate_chars(&p.branch, 17)),
                if selected { row_base } else { theme.muted_style() },
            ),
            Span::styled(format!("[{badge}]"), badge_style),
        ];

        if p.live_sessions > 0 {
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format!("[LIVE:{}]", p.live_sessions),
                if selected { row_base } else { theme.live_style() },
            ));
        }
        if !p.mcp_servers.is_empty() && area.width >= 52 {
            spans.push(Span::styled(
                format!(" · mcp:{}", p.mcp_summary()),
                if selected { row_base } else { theme.muted_style() },
            ));
        }

        items.push(ListItem::new(Line::from(spans)).style(row_base));
    }

    frame.render_widget(List::new(items), area);
}

fn draw_repos_list(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if state.filtered_repos.is_empty() {
        frame.render_widget(
            Paragraph::new(" No repositories match active filter.").style(theme.muted_style()),
            area,
        );
        return;
    }

    let visible_rows = area.height as usize;
    let offset = scroll_window_offset(state.repo_selected_pos, visible_rows);
    let mut items = Vec::with_capacity(visible_rows);

    for (vis_idx, scored) in state
        .filtered_repos
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let node = &state.repo_nodes[scored.index];
        let selected = vis_idx == state.repo_selected_pos;
        let marker = if selected { "> " } else { "  " };
        let style = if selected {
            theme.selected_style()
        } else {
            match node.kind {
                RepoNodeKind::Repository(_) => theme.surface_style().add_modifier(Modifier::BOLD),
                RepoNodeKind::WorktreeSet(_) => theme.muted_style(),
            }
        };
        let line = truncate_chars(&format!("{marker}{}", node.display_label), area.width as usize);
        items.push(ListItem::new(Line::from(Span::styled(line, style))));
    }

    frame.render_widget(List::new(items), area);
}

fn draw_sessions_table(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if area.height == 0 || area.width == 0 {
        return;
    }

    let show_header = area.height >= 3;
    let list_area = if show_header {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(area);
        let hdr = if area.width >= 76 {
            format!(
                "  {:<7} {:<7} {:<15} {:<15} {:<12} TITLE / LAST PROMPT",
                "STATE", "PROV", "SESSION ID", "TARGET", "UPDATED"
            )
        } else {
            format!("  {:<6} {:<6} {:<12} TARGET", "STATE", "PROV", "SESSION ID")
        };
        frame.render_widget(
            Paragraph::new(truncate_chars(&hdr, chunks[0].width as usize))
                .style(theme.muted_style().add_modifier(Modifier::BOLD)),
            chunks[0],
        );
        chunks[1]
    } else {
        area
    };

    if state.filtered_sessions.is_empty() {
        let hint = if state.sessions_global_scope {
            " No live or saved sessions matched. Launch an agent or press r to refresh."
        } else {
            " No sessions in current workspace. Press [g] for global sessions or [Enter] on a Pillar."
        };
        frame.render_widget(
            Paragraph::new(truncate_chars(hint, list_area.width as usize))
                .style(theme.muted_style()),
            list_area,
        );
        return;
    }

    let visible_rows = list_area.height as usize;
    let offset = scroll_window_offset(state.session_selected_pos, visible_rows);
    let mut items = Vec::with_capacity(visible_rows);

    for (vis_idx, scored) in state
        .filtered_sessions
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let raw_idx = state.scoped_session_indices[scored.index];
        let sess = &state.sessions[raw_idx];
        let selected = vis_idx == state.session_selected_pos;
        let row_style = if selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };
        let marker = if selected { "> " } else { "  " };
        let state_str = format!("[{}]", sess.state.badge());
        let state_style = if selected {
            row_style
        } else if sess.state == SessionLiveness::Live {
            theme.live_style()
        } else {
            theme.muted_style()
        };
        let prov_upper = sess.provider.to_ascii_uppercase();
        let prov_style = if selected {
            row_style
        } else {
            theme.provider_style(&sess.provider)
        };

        let spans = if list_area.width >= 76 {
            let fixed_used = 2 + 8 + 8 + 16 + 16 + 13;
            let title_budget = (list_area.width as usize).saturating_sub(fixed_used).max(6);
            vec![
                Span::styled(marker, row_style),
                Span::styled(format!("{state_str:<7} "), state_style),
                Span::styled(format!("{prov_upper:<7} "), prov_style),
                Span::styled(
                    format!("{:<15} ", truncate_chars(&sess.short_sid(), 15)),
                    row_style,
                ),
                Span::styled(
                    format!("{:<15} ", truncate_chars(&sess.target_label, 15)),
                    if selected {
                        row_style
                    } else {
                        theme.primary_accent_style()
                    },
                ),
                Span::styled(
                    format!("{:<12} ", truncate_chars(&sess.updated_at, 12)),
                    if selected { row_style } else { theme.muted_style() },
                ),
                Span::styled(
                    truncate_chars(&sanitize_no_emoji(&sess.title), title_budget),
                    row_style,
                ),
            ]
        } else {
            let target_budget = (list_area.width as usize).saturating_sub(28).max(4);
            vec![
                Span::styled(marker, row_style),
                Span::styled(format!("{:<6} ", sess.state.badge()), state_style),
                Span::styled(format!("{prov_upper:<6} "), prov_style),
                Span::styled(
                    format!("{:<12} ", truncate_chars(&sess.short_sid(), 12)),
                    row_style,
                ),
                Span::styled(truncate_chars(&sess.target_label, target_budget), row_style),
            ]
        };

        items.push(ListItem::new(Line::from(spans)).style(row_style));
    }

    frame.render_widget(List::new(items), list_area);
}

fn draw_tasks_list(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if state.filtered_tasks.is_empty() {
        let lines = vec![
            Line::from(Span::styled(
                " No coordination tasks recorded yet.",
                theme.muted_style(),
            )),
            Line::from(" Press [d] to compose & dispatch a task, or [c]/[v] to run verifier gates."),
        ];
        frame.render_widget(Paragraph::new(lines).style(theme.surface_style()), area);
        return;
    }

    let visible_rows = area.height as usize;
    let offset = scroll_window_offset(state.task_selected_pos, visible_rows);
    let mut items = Vec::with_capacity(visible_rows);

    for (vis_idx, scored) in state
        .filtered_tasks
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let t = &state.tasks[scored.index];
        let selected = vis_idx == state.task_selected_pos;
        let row_style = if selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };
        let marker = if selected { "> " } else { "  " };
        let status_style = if selected {
            row_style
        } else {
            match t.status.as_str() {
                "completed" | "integration_ready" | "ready_for_pr" => theme.ok_style(),
                "blocked" => theme.err_style(),
                _ => theme.warn_style(),
            }
        };
        let spans = vec![
            Span::styled(marker, row_style),
            Span::styled(format!("{:<18} ", truncate_chars(&t.task_id, 18)), row_style),
            Span::styled(format!("[{}] ", t.status), status_style),
            Span::styled(
                format!("seam={} lead={}", t.seam, t.lead),
                if selected { row_style } else { theme.muted_style() },
            ),
        ];
        items.push(ListItem::new(Line::from(spans)).style(row_style));
    }

    frame.render_widget(List::new(items), area);
}

fn draw_inspector_pane(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    area: Rect,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let title = match state.active_tab {
        DetailTab::Pillars => " Pillar & Active Sessions Inspector ",
        DetailTab::Repos => " Repository & Worktree Set Inspector ",
        DetailTab::Sessions => " Session ID & Continuity Inspector ",
        DetailTab::Tasks => " Task Ledger, Orchestrator & Gate Output ",
        DetailTab::Features => " Feature Slice, Seam, and Closeout Inspector ",
    };

    let block = Block::default()
        .title(truncate_chars(title, area.width.saturating_sub(2) as usize))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_muted_style())
        .style(theme.surface_style());

    let inner = block.inner(area);
    geom.center_body = inner;
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let lines = match state.active_tab {
        DetailTab::Pillars => build_pillar_inspector_lines(state, theme),
        DetailTab::Repos => build_repo_inspector_lines(state, theme),
        DetailTab::Sessions => build_session_inspector_lines(state, theme),
        DetailTab::Tasks => build_tasks_and_verifier_lines(state, theme),
        DetailTab::Features => build_feature_inspector_lines(state, theme),
    };

    let paragraph = Paragraph::new(lines)
        .style(theme.surface_style())
        .wrap(Wrap { trim: false })
        .scroll((state.detail_scroll, 0));
    frame.render_widget(paragraph, inner);
}

fn build_pillar_inspector_lines<'a>(state: &'a AppState, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let Some(pillar) = state.selected_pillar() else {
        lines.push(Line::from("Select a Hydrogen pillar in the master list."));
        return lines;
    };

    let state_style = if !pillar.checkout_exists {
        theme.muted_style()
    } else if pillar.dirty_count == 0 {
        theme.ok_style()
    } else {
        theme.warn_style()
    };

    lines.push(Line::from(vec![
        Span::styled("Pillar:       ", theme.muted_style()),
        Span::styled(format!("pillar/{}", pillar.name), theme.primary_accent_style()),
        Span::raw("  ["),
        Span::styled(pillar.cleanliness_badge(), state_style),
        Span::raw("]"),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Scope:        ", theme.muted_style()),
        Span::raw(sanitize_no_emoji(&pillar.label)),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Branch:       ", theme.muted_style()),
        Span::raw(format!("{}  (workspace_id: {})", pillar.branch, pillar.workspace_id)),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Worktree:     ", theme.muted_style()),
        Span::raw(format!(
            "{} ({})",
            pillar.checkout_path.display(),
            if pillar.checkout_exists {
                "mounted"
            } else {
                "unmounted"
            }
        )),
    ]));
    lines.push(Line::from(""));

    // Active Sessions & Live @aw_provider_session_id section
    let pillar_sessions = state.sessions_for_pillar(pillar);
    let live_list: Vec<_> = pillar_sessions
        .iter()
        .copied()
        .filter(|s| s.state == SessionLiveness::Live)
        .collect();
    let saved_count = pillar_sessions
        .iter()
        .filter(|s| s.state == SessionLiveness::Saved)
        .count();

    lines.push(Line::from(Span::styled(
        format!(
            "── Active Sessions ({} live · {} saved) ──",
            live_list.len(),
            saved_count
        ),
        theme.primary_accent_style(),
    )));
    if live_list.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No live tmux agent sessions on this pillar. Press [Enter] to configure Solo / Pair / Grid.",
            theme.muted_style(),
        )));
    } else {
        for ls in live_list {
            let role = ls.role.as_deref().unwrap_or("worker").to_ascii_uppercase();
            let prof = ls.profile.as_deref().unwrap_or("pillar-writer");
            lines.push(Line::from(vec![
                Span::styled("  [LIVE] ", theme.live_style()),
                Span::styled(
                    format!("{:<7} ", ls.provider.to_ascii_uppercase()),
                    theme.provider_style(&ls.provider),
                ),
                Span::raw(format!("{role:<12} [{prof}]  ")),
                Span::styled(
                    format!("sid:{}", ls.session_id),
                    theme.primary_accent_style(),
                ),
            ]));
        }
    }
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "── Cargo Aliases & Scoped Environment ──",
        theme.primary_accent_style(),
    )));
    lines.push(Line::from(format!(
        "  Check:      cargo {:<16} -> [{}]",
        pillar.check_alias,
        pillar.check_crates.join(", ")
    )));
    lines.push(Line::from(format!(
        "  Test:       cargo {:<16} -> [{}]",
        pillar.test_alias,
        pillar.test_crates.join(", ")
    )));
    lines.push(Line::from(format!(
        "  Scoped MCP: {}  |  Python: {}",
        pillar.mcp_summary(),
        pillar.python_env.as_deref().unwrap_or("none")
    )));
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "── Seam Path Ownership ──",
        theme.primary_accent_style(),
    )));
    for glob in &pillar.seam_paths {
        lines.push(Line::from(format!("  · {glob}")));
    }
    lines
}

fn build_repo_inspector_lines<'a>(state: &'a AppState, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    if let Some(ws) = state.selected_worktree_set() {
        lines.push(Line::from(vec![
            Span::styled("Worktree Set: ", theme.muted_style()),
            Span::styled(ws.set_name.clone(), theme.primary_accent_style()),
            Span::raw(format!("  (mode: {})", ws.layout_mode)),
        ]));
        lines.push(Line::from(format!(
            "Workspace ID: {}  |  Live: {}/{}",
            ws.workspace_id, ws.live_sessions, ws.total_sessions
        )));
        lines.push(Line::from(format!("Root Path:    {}", ws.root_path.display())));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "── Configured Agent Slots ──",
            theme.primary_accent_style(),
        )));
        for slot in &ws.agents {
            lines.push(Line::from(vec![
                Span::raw(format!("  · {:<10} ", slot.role)),
                Span::styled(
                    format!("{:<8} ", slot.provider.to_ascii_uppercase()),
                    theme.provider_style(&slot.provider),
                ),
                Span::raw(format!(
                    "role={:<10} profile={:<14} branch={}",
                    slot.assignment_role, slot.profile, slot.branch
                )),
            ]));
        }
        return lines;
    }

    if let Some(repo) = state.selected_repo() {
        let mounted = state
            .pillars
            .iter()
            .filter(|p| p.repo_id == repo.id && p.checkout_exists)
            .count();
        lines.push(Line::from(vec![
            Span::styled("Repository:   ", theme.muted_style()),
            Span::styled(repo.name.clone(), theme.primary_accent_style()),
            Span::raw("  ["),
            Span::styled(
                repo.cleanliness_badge(),
                if repo.dirty_count == 0 {
                    theme.ok_style()
                } else {
                    theme.warn_style()
                },
            ),
            Span::raw("]"),
        ]));
        lines.push(Line::from(format!(
            "Local Path:   {}",
            repo.local_path.display()
        )));
        lines.push(Line::from(format!(
            "Branch:       {}  (trunk: {})",
            repo.branch,
            repo.trunk_branch.as_deref().unwrap_or("main")
        )));
        lines.push(Line::from(format!(
            "Worktrees:    {} total  |  {}/{} Hydrogen pillars mounted  |  {} saved sets",
            repo.worktree_count,
            mounted,
            state.pillars.iter().filter(|p| p.repo_id == repo.id).count(),
            repo.agent_set_count
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Press [Enter] or [o] to open the Launch Configurator for this repository.",
            theme.muted_style(),
        )));
    } else {
        lines.push(Line::from("No repository discovered."));
    }
    lines
}

fn build_session_inspector_lines<'a>(state: &'a AppState, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let Some(sess) = state.selected_session() else {
        lines.push(Line::from(Span::styled(
            "Select a live or saved session in the Sessions table.",
            theme.muted_style(),
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(
            "Tip: Press [g] to toggle between current workspace sessions and global sessions across all directories.",
        ));
        return lines;
    };

    let liveness_style = if sess.state == SessionLiveness::Live {
        theme.live_style()
    } else {
        theme.muted_style()
    };

    lines.push(Line::from(vec![
        Span::styled("Session ID:   ", theme.muted_style()),
        Span::styled(sess.session_id.clone(), theme.primary_accent_style()),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Status:       ", theme.muted_style()),
        Span::styled(format!("[{}]", sess.state.badge()), liveness_style),
        Span::raw("  Provider: "),
        Span::styled(
            sess.provider.to_ascii_uppercase(),
            theme.provider_style(&sess.provider),
        ),
        Span::raw(format!("  Updated: {}", sess.updated_at)),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Target:       ", theme.muted_style()),
        Span::raw(format!(
            "{}  (branch: {})",
            sess.target_label,
            sess.branch.as_deref().unwrap_or("-")
        )),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Directory:    ", theme.muted_style()),
        Span::raw(sess.directory.display().to_string()),
    ]));

    if sess.state == SessionLiveness::Live {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "── Live Tmux Runtime ──",
            theme.live_style(),
        )));
        lines.push(Line::from(format!(
            "  Tmux Pane:  {}",
            sess.tmux_session.as_deref().unwrap_or("-")
        )));
        if let Some(ref panel) = sess.tmux_panel_session {
            lines.push(Line::from(format!("  Panel:      {panel}")));
        }
        lines.push(Line::from(format!(
            "  Role:       {}  |  Profile: {}  |  Model: {} ({})",
            sess.role.as_deref().unwrap_or("worker"),
            sess.profile.as_deref().unwrap_or("trusted"),
            sess.model.as_deref().unwrap_or("default"),
            sess.effort.as_deref().unwrap_or("default")
        )));
    }

    if let Some(ref tp) = sess.transcript_path {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled("Transcript:   ", theme.muted_style()),
            Span::raw(tp.display().to_string()),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "── Prompt / Summary ──",
        theme.primary_accent_style(),
    )));
    lines.push(Line::from(format!("  {}", sanitize_no_emoji(&sess.title))));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "── Session Actions ──",
        theme.primary_accent_style(),
    )));
    lines.push(Line::from(
        "  [Enter] Resume Session ID in tmux (or Attach if LIVE)",
    ));
    lines.push(Line::from(
        "  [o]     Open Launch Configurator pre-filled with this Session ID",
    ));
    lines.push(Line::from(
        "  [y]     Copy full Session ID to system clipboard",
    ));
    lines.push(Line::from(
        "  [x]     End live tmux session (confirmation modal; never deletes history)",
    ));
    lines.push(Line::from(
        "  [g]     Toggle Workspace vs Global session scope",
    ));
    lines
}

fn build_tasks_and_verifier_lines<'a>(state: &'a AppState, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = Vec::new();

    // Section 1: Verifier Gate Status & Stream (surfaced prominently when active or completed)
    let selected_pillar = state
        .selected_pillar()
        .map(|p| p.name.as_str())
        .unwrap_or("none");
    lines.push(Line::from(vec![
        Span::styled(
            "── Deterministic Verifier Gate ",
            theme.primary_accent_style(),
        ),
        Span::styled(
            format!("(pillar: {selected_pillar} · [c] Check · [v] Full Verify) ──"),
            theme.muted_style(),
        ),
    ]));

    if let Some(run_id) = state.verifier.active_run_id {
        let spinner = ["|", "/", "-", "\\"][(state.tick_count as usize) % 4];
        lines.push(Line::from(Span::styled(
            format!(
                "  [{spinner}] Running verifier #{run_id}: pillar={} stage={}",
                state.verifier.pillar.as_deref().unwrap_or("?"),
                state
                    .verifier
                    .stage
                    .map(|s| s.as_str())
                    .unwrap_or("verify")
            ),
            theme.warn_style(),
        )));
    } else if let Some(ref summary) = state.verifier.last_summary {
        let (word, st) = if summary.accepted {
            ("ACCEPTED (EXIT 0)", theme.ok_style())
        } else if summary.exit_code == 1 {
            ("GATE REJECTED (EXIT 1)", theme.err_style())
        } else {
            ("INFRA/CONFIG ERROR (EXIT 2)", theme.err_style())
        };
        lines.push(Line::from(vec![
            Span::raw("  Verdict: "),
            Span::styled(word, st),
            Span::raw(format!("  pillar={} stage={}", summary.pillar, summary.stage)),
        ]));
        for step in &summary.steps {
            let passed = step.exit_code == Some(0);
            lines.push(Line::from(vec![
                Span::styled(
                    if passed { "    [PASS] " } else { "    [FAIL] " },
                    if passed {
                        theme.ok_style()
                    } else {
                        theme.err_style()
                    },
                ),
                Span::raw(format!(
                    "{:<22} ({:.2}s) :: {}",
                    step.name,
                    step.wall_seconds,
                    step.argv.join(" ")
                )),
            ]));
            if !passed {
                for err_line in step
                    .stderr_tail
                    .lines()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                {
                    lines.push(Line::from(Span::styled(
                        format!("           {}", sanitize_no_emoji(err_line)),
                        theme.muted_style(),
                    )));
                }
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "  Gate idle. Press [c] for execute stage or [v] for full verify stage.",
            theme.muted_style(),
        )));
    }

    for log_line in state.verifier.log_lines.iter().rev().take(8).rev() {
        lines.push(Line::from(format!("  {}", sanitize_no_emoji(log_line))));
    }
    lines.push(Line::from(""));

    // Section 2: Selected Task Details
    if let Some(task) = state.selected_task() {
        lines.push(Line::from(Span::styled(
            format!("── Task Detail: {} ──", task.task_id),
            theme.primary_accent_style(),
        )));
        lines.push(Line::from(format!(
            "  Status: {}  |  Stage: {}  |  Seam: {}  |  Lead: {}",
            task.status, task.stage, task.seam, task.lead
        )));
        if !task.objective.is_empty() {
            lines.push(Line::from(format!(
                "  Objective: {}",
                sanitize_no_emoji(&task.objective)
            )));
        }
        for r in &task.roles {
            lines.push(Line::from(vec![
                Span::raw(format!("    · {:<11} ", r.role)),
                Span::styled(
                    format!("{:<7} ", r.provider.to_ascii_uppercase()),
                    theme.provider_style(&r.provider),
                ),
                Span::raw(format!("state={} commits={}", r.state, r.commits.len())),
            ]));
            if !r.summary.is_empty() {
                lines.push(Line::from(format!(
                    "      {}",
                    sanitize_no_emoji(&r.summary)
                )));
            }
            for b in &r.blockers {
                lines.push(Line::from(Span::styled(
                    format!("      blocker: {}", sanitize_no_emoji(b)),
                    theme.err_style(),
                )));
            }
        }
        lines.push(Line::from(""));
    }

    // Section 3: Orchestrator Snapshot
    lines.push(Line::from(Span::styled(
        "── Orchestrator Snapshot (.orchestrator/snapshot.md) ──",
        theme.primary_accent_style(),
    )));
    if let Some(snap) = state.orchestrator_snapshot_for_selection() {
        for raw_line in snap.lines().take(36) {
            lines.push(Line::from(sanitize_no_emoji(raw_line)));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "  No .orchestrator/snapshot.md recorded for this workspace yet.",
            theme.muted_style(),
        )));
    }
    lines
}

fn draw_footer_bars(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let clean_banner = sanitize_no_emoji(&state.status_banner);

    if area.height == 1 {
        let line = Line::from(vec![
            Span::styled(format!(" {} ", state.mode.label()), theme.tab_active_style()),
            Span::styled(
                format!(
                    " {}",
                    pad_or_truncate(
                        &clean_banner,
                        area.width.saturating_sub(10) as usize
                    )
                ),
                theme.elevated_style(),
            ),
        ]);
        frame.render_widget(Paragraph::new(line).style(theme.elevated_style()), area);
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    // Row 0: Status / Toast bar
    let status_line = Line::from(vec![
        Span::styled(format!(" {} ", state.mode.label()), theme.tab_active_style()),
        Span::styled(
            format!(
                " {}",
                pad_or_truncate(&clean_banner, rows[0].width.saturating_sub(10) as usize)
            ),
            theme.elevated_style(),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(status_line).style(theme.elevated_style()),
        rows[0],
    );

    // Row 1: Context-sensitive highlighted key-caps bar (`? Hotkeys` pinned first so it never clips)
    let bindings: &[(&str, &str)] = match state.active_tab {
        DetailTab::Pillars | DetailTab::Repos => &[
            ("?", "Hotkeys"),
            ("Enter", "Launch"),
            ("a", "Attach"),
            ("x", "End Live"),
            ("/", "Filter"),
            ("y", "Copy SID"),
            ("c/v", "Gate"),
            ("d", "Dispatch"),
            ("t", "Theme"),
            ("q", "Quit"),
        ],
        DetailTab::Sessions => &[
            ("?", "Hotkeys"),
            ("Enter", "Resume/Attach"),
            ("x", "End Live"),
            ("y", "Copy SID"),
            ("g", "Scope"),
            ("o", "Launch"),
            ("/", "Filter"),
            ("r", "Refresh"),
            ("q", "Quit"),
        ],
        DetailTab::Tasks => &[
            ("?", "Hotkeys"),
            ("d", "Dispatch"),
            ("c", "Check"),
            ("v", "Verify"),
            ("Enter", "Launch"),
            ("/", "Filter"),
            ("[/]", "Scroll"),
            ("r", "Refresh"),
            ("q", "Quit"),
        ],
        DetailTab::Features => &[
            ("?", "Hotkeys"),
            ("n", "Jumpstart"),
            ("Enter", "Open Slice"),
            ("v", "Verify"),
            ("L", "Land"),
            ("/", "Filter"),
            ("[/]", "Scroll"),
            ("r", "Refresh"),
            ("q", "Quit"),
        ],
    };

    let mut key_spans: Vec<Span> = vec![Span::raw(" ")];
    let mut used = 1usize;
    for &(key, desc) in bindings {
        let needed = key.len() + desc.len() + 5;
        if used + needed > rows[1].width as usize {
            break;
        }
        key_spans.push(Span::styled(format!(" {key} "), theme.key_cap_style()));
        key_spans.push(Span::styled(format!(" {desc}  "), theme.surface_style()));
        used += needed;
    }

    frame.render_widget(
        Paragraph::new(Line::from(key_spans)).style(theme.surface_style()),
        rows[1],
    );
}

fn draw_active_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
    theme: &Theme,
    viewport: Rect,
) {
    match state.mode {
        InputMode::LaunchModal => draw_launch_modal(frame, state, geom, theme, viewport),
        InputMode::ConfirmKillSession => {
            draw_confirm_kill_modal(frame, state, geom, theme, viewport)
        }
        InputMode::Composer => draw_composer_modal(frame, state, geom, theme, viewport),
        InputMode::ThemePicker => draw_theme_modal(frame, state, geom, palette, theme, viewport),
        InputMode::Help => draw_help_modal(frame, state, geom, theme, viewport),
        InputMode::FeatureModal => draw_feature_modal(frame, state, geom, theme, viewport),
        InputMode::Normal | InputMode::Filter => {}
    }
}

fn centered_modal_rect(viewport: Rect, pct_w: u16, pct_h: u16, min_w: u16, min_h: u16) -> Rect {
    let target_w = ((viewport.width as u32 * pct_w as u32) / 100) as u16;
    let target_h = ((viewport.height as u32 * pct_h as u32) / 100) as u16;
    let w = target_w.max(min_w).min(viewport.width);
    let h = target_h.max(min_h).min(viewport.height);
    let x = viewport.x + viewport.width.saturating_sub(w) / 2;
    let y = viewport.y + viewport.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h).intersection(viewport)
}

fn feature_status_badge(status: &str) -> &'static str {
    match status {
        "verified" => "[VERIFIED]",
        "active" => "[ACTIVE]",
        "landed" => "[LANDED]",
        "parked" => "[PARKED]",
        "dropped" => "[DROPPED]",
        _ => "[FEATURE]",
    }
}

fn draw_features_list(frame: &mut Frame, state: &AppState, theme: &Theme, area: Rect) {
    if state.filtered_features.is_empty() {
        frame.render_widget(
            Paragraph::new(" No feature slices. Press n to jumpstart one.")
                .style(theme.muted_style()),
            area,
        );
        return;
    }
    let visible_rows = area.height as usize;
    let offset = scroll_window_offset(state.feature_selected_pos, visible_rows);
    let mut items = Vec::new();
    for (vis_idx, scored) in state.filtered_features.iter().enumerate().skip(offset) {
        if vis_idx >= offset + visible_rows {
            break;
        }
        let Some(feature) = state.features.get(scored.index) else {
            continue;
        };
        let selected = vis_idx == state.feature_selected_pos;
        let row_style = if selected {
            theme.selected_style()
        } else {
            theme.surface_style()
        };
        let names = feature
            .pillars
            .iter()
            .map(|pillar| pillar.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let line = format!(
            "{} {}  {}",
            feature_status_badge(&feature.status),
            feature.slug,
            names
        );
        items.push(ListItem::new(truncate_chars(&line, area.width as usize)).style(row_style));
    }
    frame.render_widget(List::new(items), area);
}

fn build_feature_inspector_lines<'a>(state: &'a AppState, theme: &Theme) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let Some(feature) = state.selected_feature() else {
        lines.push(Line::from("Select a feature or press n to jumpstart one."));
        return lines;
    };
    lines.push(Line::from(Span::styled(
        format!(
            "{} {}",
            feature_status_badge(&feature.status),
            feature.slug
        ),
        theme.primary_accent_style(),
    )));
    lines.push(Line::from(format!("repo: {}", feature.repo_name)));
    lines.push(Line::from(format!("path: {}", feature.repo_path.display())));
    lines.push(Line::from(format!("base: {}", feature.base_commit)));
    lines.push(Line::from(format!("objective: {}", feature.objective)));
    if let Some(passed) = feature.union_passed {
        lines.push(Line::from(format!(
            "verification: {}",
            if passed { "passed" } else { "failed" }
        )));
    } else {
        lines.push(Line::from("verification: not recorded"));
    }
    if let (Some(branch), Some(commit)) = (&feature.landed_branch, &feature.landed_commit) {
        lines.push(Line::from(format!("landed: {branch} {commit}")));
    }
    lines.push(Line::from(""));
    for pillar in &feature.pillars {
        lines.push(Line::from(Span::styled(
            format!(
                "{}  head={} commits={} dirty={} exists={} verified={}",
                pillar.name,
                short_sha(&pillar.head_commit),
                pillar.commit_count,
                pillar.dirty_count,
                if pillar.slice_exists { "yes" } else { "no" },
                if pillar.verified { "yes" } else { "no" }
            ),
            theme.primary_accent_style(),
        )));
        if !pillar.branch.is_empty() {
            lines.push(Line::from(format!("  branch: {}", pillar.branch)));
        }
        if !pillar.slice_path.is_empty() {
            lines.push(Line::from(format!("  slice: {}", pillar.slice_path)));
        }
        if !pillar.brief_path.is_empty() {
            lines.push(Line::from(format!("  brief: {}", pillar.brief_path)));
        }
        if pillar.allowed_paths.is_empty() {
            lines.push(Line::from("  seams: (none recorded)"));
        } else {
            lines.push(Line::from(format!(
                "  seams: {}",
                pillar.allowed_paths.join(", ")
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(
        "Enter/o open slice   v verify   L land verified   n jumpstart",
    ));
    lines
}

fn short_sha(sha: &str) -> &str {
    if sha.len() > 12 {
        &sha[..12]
    } else if sha.is_empty() {
        "-"
    } else {
        sha
    }
}

fn draw_feature_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 70, 74, 48, 14);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);
    if modal.width < 20 || modal.height < 6 {
        frame.render_widget(
            Paragraph::new(truncate_chars("Jumpstart Feature (Enter/Esc)", modal.width as usize))
                .style(theme.selected_style()),
            modal,
        );
        return;
    }
    let block = Block::default()
        .title(" Jumpstart Feature ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.border_focus_style())
        .style(theme.surface_style());
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let form = &state.feature_modal;
    let mut lines = vec![
        Line::from(format!("repo: {}", form.repo_path.display())),
        focused_field_line("slug", &form.slug, form.focus == 0, theme),
        focused_field_line("objective", &form.objective, form.focus == 1, theme),
        Line::from("pillars (Space toggles, comma list edits):"),
    ];
    if form.available.is_empty() {
        lines.push(Line::from("  (no pillars discovered)"));
    } else {
        for (idx, name) in form.available.iter().enumerate() {
            let mark = if form.selected.get(idx).copied().unwrap_or(false) {
                "[x]"
            } else {
                "[ ]"
            };
            let cursor = if form.focus == 2 && idx == form.pillar_cursor {
                ">"
            } else {
                " "
            };
            let style = if form.focus == 2 && idx == form.pillar_cursor {
                theme.selected_style()
            } else {
                theme.surface_style()
            };
            lines.push(Line::from(Span::styled(
                format!("{cursor} {mark} {name}"),
                style,
            )));
        }
    }
    if !form.pillar_csv.is_empty() {
        lines.push(Line::from(format!("csv: {}", form.pillar_csv)));
    }
    if !form.error.is_empty() {
        lines.push(Line::from(Span::styled(
            form.error.clone(),
            theme.err_style(),
        )));
    }
    lines.push(Line::from(
        "Tab/Up/Down move   Space toggle   Enter start   Esc cancel",
    ));
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.surface_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn focused_field_line(label: &str, value: &str, focused: bool, theme: &Theme) -> Line<'static> {
    let cursor = if focused { "_" } else { "" };
    let text = format!("{label}: {value}{cursor}");
    if focused {
        Line::from(Span::styled(text, theme.selected_style()))
    } else {
        Line::from(text)
    }
}

fn draw_launch_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 82, 82, 56, 16);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 20 || modal.height < 6 {
        frame.render_widget(
            Paragraph::new(truncate_chars(
                "Launch Modal (Enter/Esc)",
                modal.width as usize,
            ))
            .style(theme.selected_style()),
            modal,
        );
        return;
    }

    let lm = &state.launch_modal;
    let target_title = if let Some(ref p) = lm.pillar {
        format!(" Launch & Session Configurator :: {}/pillar/{p} ", lm.repo_name)
    } else {
        format!(" Launch & Session Configurator :: {} ", lm.repo_name)
    };

    let block = Block::default()
        .title(truncate_chars(
            &target_title,
            modal.width.saturating_sub(2) as usize,
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.modal_border_style())
        .style(theme.elevated_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width < 4 || inner.height < 4 {
        return;
    }

    let preview_h = if inner.height >= 14 { 3 } else { 2 };
    let banner_h = if inner.height >= 13 { 2 } else { 1 };
    let footer_h = 1u16;

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(banner_h),
            Constraint::Min(2),
            Constraint::Length(preview_h.min(inner.height.saturating_sub(3))),
            Constraint::Length(footer_h),
        ])
        .split(inner);

    // 1. Target Summary Banner
    let status_style = if lm.dirty_count == 0 {
        theme.ok_style()
    } else {
        theme.warn_style()
    };
    let mut banner_lines = vec![Line::from(vec![
        Span::styled(" Target: ", theme.muted_style()),
        Span::styled(
            if let Some(ref p) = lm.pillar {
                format!("{}/pillar/{p}", lm.repo_name)
            } else {
                lm.repo_name.clone()
            },
            theme.primary_accent_style(),
        ),
        Span::styled("  Branch: ", theme.muted_style()),
        Span::raw(lm.branch.clone()),
        Span::styled("  Seam: ", theme.muted_style()),
        Span::raw(lm.seam.clone()),
        Span::raw("  ["),
        Span::styled(lm.cleanliness_badge.clone(), status_style),
        Span::raw("]"),
    ])];
    if banner_h >= 2 {
        banner_lines.push(Line::from(vec![
            Span::styled(" Path:   ", theme.muted_style()),
            Span::raw(truncate_chars(
                &lm.worktree_path.display().to_string(),
                inner.width.saturating_sub(10) as usize,
            )),
        ]));
    }
    frame.render_widget(
        Paragraph::new(banner_lines).style(theme.elevated_style()),
        sections[0],
    );

    // 2. Interactive Form Fields
    let visible_fields = lm.visible_fields();
    let focused_field = lm.focused_field();
    let mut form_lines: Vec<Line> = Vec::new();

    for field in &visible_fields {
        let is_focused = *field == focused_field;
        let prefix = if is_focused { " > " } else { "   " };
        let label_style = if is_focused {
            theme.selected_style()
        } else {
            theme.muted_style()
        };
        let val_style = if is_focused {
            theme.selected_style()
        } else {
            theme.elevated_style()
        };

        match field {
            LaunchField::Mode => {
                let mut row = vec![Span::styled(
                    format!("{prefix}{:<22}", field.label()),
                    label_style,
                )];
                for (i, opt) in lm.mode_options.iter().enumerate() {
                    if i > 0 {
                        row.push(Span::styled(" · ", theme.muted_style()));
                    }
                    if i == lm.mode_idx {
                        row.push(Span::styled(
                            format!("< {} >", opt.short_label()),
                            theme.tab_active_style(),
                        ));
                    } else {
                        row.push(Span::styled(opt.short_label(), theme.muted_style()));
                    }
                }
                form_lines.push(Line::from(row));
            }
            LaunchField::LeadProvider
            | LaunchField::ReviewerProvider
            | LaunchField::VerifierProvider
            | LaunchField::OrchestratorProvider => {
                let idx = match field {
                    LaunchField::LeadProvider => lm.lead_provider_idx,
                    LaunchField::ReviewerProvider => lm.reviewer_provider_idx,
                    LaunchField::VerifierProvider => lm.verifier_provider_idx,
                    LaunchField::OrchestratorProvider => lm.orchestrator_provider_idx,
                    _ => 0,
                };
                let mut row = vec![Span::styled(
                    format!("{prefix}{:<22}", field.label()),
                    label_style,
                )];
                for (i, prov) in state.providers.iter().enumerate() {
                    if i > 0 {
                        row.push(Span::styled(" · ", theme.muted_style()));
                    }
                    let selected = i == (idx % state.providers.len().max(1));
                    if selected {
                        row.push(Span::styled(
                            format!("< {} ({}) >", prov.id, prov.label),
                            theme.provider_style(&prov.id).bg(theme.selection_bg),
                        ));
                    } else {
                        row.push(Span::styled(prov.id.clone(), theme.muted_style()));
                    }
                }
                form_lines.push(Line::from(row));
            }
            LaunchField::Model => {
                let cur_model = lm.selected_model(&state.providers);
                let choices = lm.model_choices(&state.providers);
                form_lines.push(Line::from(vec![
                    Span::styled(format!("{prefix}{:<22}", field.label()), label_style),
                    Span::styled(format!("< {cur_model} >"), val_style),
                    Span::styled(
                        format!("  ({}/{} models)", (lm.model_idx % choices.len().max(1)) + 1, choices.len()),
                        theme.muted_style(),
                    ),
                ]));
            }
            LaunchField::Effort => {
                let choices = lm.effort_choices(&state.providers);
                let mut row = vec![Span::styled(
                    format!("{prefix}{:<22}", field.label()),
                    label_style,
                )];
                for (i, eff) in choices.iter().enumerate() {
                    if i > 0 {
                        row.push(Span::styled(" · ", theme.muted_style()));
                    }
                    if i == (lm.effort_idx % choices.len().max(1)) {
                        row.push(Span::styled(format!("< {eff} >"), val_style));
                    } else {
                        row.push(Span::styled(eff.clone(), theme.muted_style()));
                    }
                }
                form_lines.push(Line::from(row));
            }
            LaunchField::Profile => {
                let cur_prof = lm.selected_profile();
                let mut row = vec![Span::styled(
                    format!("{prefix}{:<22}", field.label()),
                    label_style,
                )];
                for (i, &prof) in PERMISSION_PROFILES.iter().enumerate() {
                    if i > 0 {
                        row.push(Span::styled(" · ", theme.muted_style()));
                    }
                    if i == (lm.profile_idx % PERMISSION_PROFILES.len()) {
                        row.push(Span::styled(format!("< {prof} >"), val_style));
                    } else {
                        row.push(Span::styled(prof, theme.muted_style()));
                    }
                }
                form_lines.push(Line::from(row));

                if let Some(prov) = lm.lead_provider(&state.providers) {
                    let explain = prov.profile_explanation(cur_prof);
                    form_lines.push(Line::from(Span::styled(
                        format!(
                            "                         {}",
                            truncate_chars(&explain, inner.width.saturating_sub(26) as usize)
                        ),
                        theme.muted_style(),
                    )));
                }
            }
            LaunchField::Continuity => {
                let cur = lm.selected_continuity().display_label();
                let total_saved = lm.continuity_options.len().saturating_sub(2);
                form_lines.push(Line::from(vec![
                    Span::styled(format!("{prefix}{:<22}", field.label()), label_style),
                    Span::styled(
                        format!(
                            "< {} >",
                            truncate_chars(&cur, inner.width.saturating_sub(30) as usize)
                        ),
                        val_style,
                    ),
                ]));
                if total_saved > 0 && inner.height >= 17 {
                    for choice in lm.continuity_options.iter().skip(2).take(3) {
                        if let ContinuityChoice::SavedSession(rec) = choice {
                            let is_picked = matches!(
                                lm.selected_continuity(),
                                ContinuityChoice::SavedSession(sel) if sel.session_id == rec.session_id
                            );
                            let marker = if is_picked { "   * " } else { "     " };
                            form_lines.push(Line::from(vec![
                                Span::styled(marker, theme.primary_accent_style()),
                                Span::styled(
                                    format!("[{}] ", rec.provider.to_ascii_uppercase()),
                                    theme.provider_style(&rec.provider),
                                ),
                                Span::styled(
                                    format!("sid:{}  ", rec.short_sid()),
                                    theme.elevated_style(),
                                ),
                                Span::styled(
                                    truncate_chars(
                                        &format!("{}  {}", rec.updated_at, sanitize_no_emoji(&rec.title)),
                                        inner.width.saturating_sub(34) as usize,
                                    ),
                                    theme.muted_style(),
                                ),
                            ]));
                        }
                    }
                }
            }
        }
    }

    // Scroll form lines if terminal height is compact (e.g. 60x18)
    let form_h = sections[1].height as usize;
    let form_scroll = if lm.focused_field_pos >= form_h && form_lines.len() > form_h {
        (lm.focused_field_pos + 1 - form_h).min(form_lines.len().saturating_sub(form_h)) as u16
    } else {
        0
    };
    frame.render_widget(
        Paragraph::new(form_lines)
            .style(theme.elevated_style())
            .scroll((form_scroll, 0)),
        sections[1],
    );

    // 3. Live Command Preview Box
    let cmd_preview = lm.build_command_preview(&state.providers);
    if sections[2].height >= 3 {
        let preview_block = Block::default()
            .title(if lm.detached {
                " Live Command Preview (Detached: --no-attach) "
            } else {
                " Live Command Preview (Foreground Attach) "
            })
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border_muted_style())
            .style(theme.surface_style());
        let p_inner = preview_block.inner(sections[2]);
        frame.render_widget(preview_block, sections[2]);
        frame.render_widget(
            Paragraph::new(truncate_chars(&cmd_preview, p_inner.width as usize))
                .style(theme.primary_accent_style()),
            p_inner,
        );
    } else if sections[2].height > 0 {
        frame.render_widget(
            Paragraph::new(truncate_chars(
                &format!(" CMD > {cmd_preview}"),
                sections[2].width as usize,
            ))
            .style(theme.primary_accent_style()),
            sections[2],
        );
    }

    // 4. Modal Footer Hints
    if sections[3].height > 0 {
        let hint =
            " Up/Down/Tab: Field  ·  Left/Right/h/l: Change  ·  d: Detached  ·  Enter: Launch  ·  Esc: Cancel ";
        frame.render_widget(
            Paragraph::new(truncate_chars(hint, sections[3].width as usize))
                .style(theme.selected_style()),
            sections[3],
        );
    }
}

fn draw_confirm_kill_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 60, 36, 44, 8);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 16 || modal.height < 5 {
        frame.render_widget(
            Paragraph::new(truncate_chars("End tmux? (y/n)", modal.width as usize))
                .style(theme.warn_style()),
            modal,
        );
        return;
    }

    let block = Block::default()
        .title(" Confirm End Live Tmux Session ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.warn_style())
        .style(theme.elevated_style());
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    let ck = &state.confirm_kill;
    let lines = vec![
        Line::from(format!(" End live tmux session '{}'?", ck.tmux_session)),
        Line::from(format!(
            " Provider: {}  |  Target: {}",
            ck.provider.to_ascii_uppercase(),
            ck.target_label
        )),
        Line::from(Span::styled(
            format!(
                " Saved transcript history for Session ID '{}' will NOT be deleted.",
                ck.session_id
            ),
            theme.ok_style(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            " [Enter / y] End Live Session    [Esc / n] Keep Running ",
            theme.selected_style(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme.elevated_style())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_composer_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 76, 68, 24, 8);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 8 || modal.height < 5 {
        frame.render_widget(
            Paragraph::new(truncate_chars("Composer (Ctrl+S/Esc)", modal.width as usize))
                .style(theme.selected_style()),
            modal,
        );
        return;
    }

    let block = Block::default()
        .title(" Task Dispatch Composer (agent-workspaces dispatch) ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.modal_border_style())
        .style(theme.elevated_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width < 2 || inner.height < 2 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2.min(inner.height.saturating_sub(1))),
            Constraint::Min(1),
            Constraint::Length(1.min(inner.height.saturating_sub(2))),
        ])
        .split(inner);

    let target = state
        .composer
        .target_pillar
        .as_deref()
        .unwrap_or(state.composer.target_workspace_id.as_str());
    let tpl_list: Vec<String> = DISPATCH_TEMPLATES
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i == state.composer.template_idx {
                format!("[*{t}]")
            } else {
                (*t).to_string()
            }
        })
        .collect();
    let diff_list: Vec<String> = DISPATCH_DIFFICULTIES
        .iter()
        .enumerate()
        .map(|(i, d)| {
            if i == state.composer.difficulty_idx {
                format!("[*{d}]")
            } else {
                (*d).to_string()
            }
        })
        .collect();

    let meta_lines = vec![
        Line::from(format!(
            "Target: {}  |  Lead: {}  |  Seam: {}",
            target, state.composer.target_lead, state.composer.target_seam
        )),
        Line::from(format!(
            "Template (Tab): {}  |  Difficulty (Shift+Tab): {}",
            tpl_list.join(" "),
            diff_list.join(" ")
        )),
    ];
    frame.render_widget(
        Paragraph::new(meta_lines).style(theme.muted_style()),
        chunks[0],
    );

    if chunks[1].width >= 2 && chunks[1].height >= 1 {
        frame.render_widget(&state.composer.textarea, chunks[1]);
    }

    if chunks[2].height > 0 {
        let footer = "Ctrl+S: Dispatch  |  Ctrl+Z/Ctrl+U: Undo  |  Ctrl+R: Redo  |  Esc: Cancel";
        frame.render_widget(
            Paragraph::new(truncate_chars(footer, chunks[2].width as usize))
                .style(theme.selected_style()),
            chunks[2],
        );
    }
}

fn draw_theme_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 62, 72, 22, 7);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 8 || modal.height < 4 {
        frame.render_widget(
            Paragraph::new(truncate_chars(
                &format!("Theme: {}", palette.name),
                modal.width as usize,
            ))
            .style(theme.selected_style()),
            modal,
        );
        return;
    }

    let block = Block::default()
        .title(format!(
            " Theme Picker ({}/{}) ",
            state.filtered_themes.len(),
            THEMES.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.modal_border_style())
        .style(theme.elevated_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);

    let query_line = format!("Filter: {}_", sanitize_no_emoji(&state.theme_query));
    frame.render_widget(
        Paragraph::new(truncate_chars(&query_line, chunks[0].width as usize))
            .style(theme.primary_accent_style()),
        chunks[0],
    );

    if chunks[1].height == 0 {
        return;
    }

    let visible_rows = chunks[1].height as usize;
    let offset = scroll_window_offset(state.theme_selected_pos, visible_rows);

    let mut items = Vec::with_capacity(visible_rows);
    for (vis_idx, m) in state
        .filtered_themes
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let t = &THEMES[m.index];
        let selected = vis_idx == state.theme_selected_pos;
        let marker = if selected { "> " } else { "  " };
        let row_style = if selected {
            theme.selected_style()
        } else {
            theme.elevated_style()
        };
        let label = format!("{marker}{:<18} ({:<5}) ", t.name, t.mode.as_str());
        let spans = vec![
            Span::styled(
                truncate_chars(&label, chunks[1].width.saturating_sub(10) as usize),
                row_style,
            ),
            Span::styled(" BG ", Style::default().bg(t.bg).fg(t.fg)),
            Span::styled(" AC ", Style::default().bg(t.accent).fg(t.bg)),
        ];
        items.push(ListItem::new(Line::from(spans)));
    }
    frame.render_widget(List::new(items), chunks[1]);
}

fn draw_help_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    theme: &Theme,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 86, 86, 24, 6);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 8 || modal.height < 4 {
        frame.render_widget(
            Paragraph::new(truncate_chars("Hotkeys (Esc/?)", modal.width as usize))
                .style(theme.selected_style()),
            modal,
        );
        return;
    }

    let rows = generate_help_rows();
    let block = Block::default()
        .title(format!(
            " [?] Hotkeys & Command Reference ({} cockpit bindings + Tmux Panel shortcuts) ",
            rows.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(theme.modal_border_style())
        .style(theme.elevated_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = if inner.height >= 5 {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(0)])
            .split(inner)
    };

    let mut lines = Vec::with_capacity(rows.len() + 36);
    lines.push(Line::from(vec![
        Span::styled(" QUICK CHEAT SHEET  ", theme.tab_active_style()),
        Span::raw(" "),
        Span::styled(" Enter/o ", theme.key_cap_style()),
        Span::raw(" Launch  "),
        Span::styled(" a ", theme.key_cap_style()),
        Span::raw(" Attach  "),
        Span::styled(" x ", theme.key_cap_style()),
        Span::raw(" End Live  "),
        Span::styled(" y ", theme.key_cap_style()),
        Span::raw(" Copy SID  "),
        Span::styled(" / ", theme.key_cap_style()),
        Span::raw(" Filter  "),
        Span::styled(" q ", theme.key_cap_style()),
        Span::raw(" Quit"),
    ]));
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "── INSIDE ACTIVE TMUX AGENT PANEL (Press Ctrl+A, release, then key) ──",
        theme.primary_accent_style(),
    )));
    let tmux_shortcuts: &[(&str, &str)] = &[
        ("Ctrl+A  ?", "Open Tmux Hotkey Reference & interactive command popup"),
        ("Ctrl+A  w", "Switch directly between live pillar panels or launch a sibling pillar"),
        ("Ctrl+A  d", "Detach panel (keeps agents running in background; returns to aw-tui)"),
        ("Ctrl+A  x", "End / close all live sessions in this workspace (preserves history)"),
        ("Ctrl+A  s", "Open Session ID inspector, copy ID to clipboard, or resume session"),
        ("Ctrl+A  a", "Switch active slot provider, model, or reasoning effort"),
        ("Ctrl+A  t", "Switch panel color theme (23 palettes)"),
        ("Ctrl+A  z", "Zoom / unzoom focused agent pane full-screen"),
        ("Ctrl+A  Arrows", "Move focus between agent panes (or click with mouse)"),
    ];
    for &(k, desc) in tmux_shortcuts {
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(format!(" {k:<15} "), theme.key_cap_style()),
            Span::raw("  "),
            Span::raw(desc),
        ]));
    }
    lines.push(Line::from(""));

    let mut last_group = String::new();
    for r in rows {
        let group = format!("{} :: {}", r.mode, r.category);
        if group != last_group {
            if !last_group.is_empty() {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(Span::styled(
                format!("── {group} ──"),
                theme.primary_accent_style(),
            )));
            last_group = group;
        }
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(format!(" {:<15} ", r.key), theme.key_cap_style()),
            Span::raw("  "),
            Span::raw(r.description),
        ]));
    }

    let body_area = chunks[0];
    let max_scroll = (lines.len() as u16).saturating_sub(body_area.height);
    let clamped_scroll = state.help_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .style(theme.elevated_style())
        .scroll((clamped_scroll, 0));
    frame.render_widget(paragraph, body_area);

    if chunks[1].height > 0 {
        let footer = format!(
            " Scroll: Up/Down or j/k · PgUp/PgDn ({}/{})   |   Close Hotkeys: [?] / [Esc] / [F1] / [q] ",
            clamped_scroll,
            max_scroll
        );
        frame.render_widget(
            Paragraph::new(truncate_chars(&footer, chunks[1].width as usize))
                .style(theme.selected_style()),
            chunks[1],
        );
    }
}

fn scroll_window_offset(selected_pos: usize, visible_rows: usize) -> usize {
    if visible_rows == 0 {
        0
    } else if selected_pos >= visible_rows {
        selected_pos + 1 - visible_rows
    } else {
        0
    }
}

pub fn truncate_chars(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    if max_chars <= 3 {
        return input.chars().take(max_chars).collect();
    }
    let mut out: String = input.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn pad_or_truncate(input: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let truncated = truncate_chars(input, width);
    let len = truncated.chars().count();
    if len < width {
        let mut s = truncated;
        s.extend(std::iter::repeat_n(' ', width - len));
        s
    } else {
        truncated
    }
}
