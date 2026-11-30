use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Tabs, Wrap};
use ratatui::Frame;

use crate::action::{DetailTab, InputMode};
use crate::keymap::generate_help_rows;
use crate::state::{
    AppState, PillarEntry, TreeNodeKind, DISPATCH_DIFFICULTIES, DISPATCH_TEMPLATES,
};
use crate::theme::{ThemePalette, THEMES};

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

/// Strictly read-only Borland Turbo Vision + TEA view renderer.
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
    frame.render_widget(Block::default().style(palette.base_style()), area);

    // Compact layout fallback for ultra-short viewports (e.g. height <= 5)
    if area.height <= 5 || area.width < 28 {
        draw_compact_cockpit(frame, state, geom, palette, area);
        if state.mode != InputMode::Normal && state.mode != InputMode::Filter {
            draw_active_modal(frame, state, geom, palette, area);
        }
        return;
    }

    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(2),
            Constraint::Length(1),
        ])
        .split(area);

    geom.header = vertical[0];
    let body = vertical[1];
    geom.status_bar = vertical[2];

    let rail_pct = if area.width < 60 { 42 } else { 36 };
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(rail_pct),
            Constraint::Min(10),
        ])
        .split(body);

    geom.left_rail = horizontal[0];
    geom.center_pane = horizontal[1];

    draw_header_bar(frame, state, palette, geom.header);
    draw_left_rail(frame, state, palette, geom.left_rail);
    draw_center_pane(frame, state, geom, palette, geom.center_pane);
    draw_status_bar(frame, state, palette, geom.status_bar);

    if matches!(
        state.mode,
        InputMode::Composer | InputMode::ThemePicker | InputMode::Help
    ) {
        draw_active_modal(frame, state, geom, palette, area);
    }
}

fn draw_compact_cockpit(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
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
            "AW-TUI [{}] {}",
            state.mode.label(),
            state
                .selected_pillar()
                .map(|p| p.name.as_str())
                .unwrap_or("workspace")
        ),
        area.width as usize,
    );
    frame.render_widget(Paragraph::new(title).style(palette.header_style()), rows[0]);

    let summary = match state.active_tab {
        DetailTab::OverviewSeams => state
            .selected_pillar()
            .map(|p| format!("{} ({})", p.branch, p.cleanliness_badge()))
            .unwrap_or_else(|| "Overview".to_string()),
        DetailTab::TasksOrchestrator => format!("Tasks: {}", state.tasks.len()),
        DetailTab::VerifierOutput => {
            if state.verifier.active_run_id.is_some() {
                "Verifier: RUNNING".to_string()
            } else if let Some(ref s) = state.verifier.last_summary {
                if s.accepted {
                    "Verifier: PASS".to_string()
                } else {
                    "Verifier: FAIL".to_string()
                }
            } else {
                "Verifier: IDLE".to_string()
            }
        }
    };
    frame.render_widget(
        Paragraph::new(truncate_chars(&summary, rows[1].width as usize)).style(palette.base_style()),
        rows[1],
    );

    if rows[2].height > 0 {
        frame.render_widget(
            Paragraph::new(truncate_chars(&state.status_banner, rows[2].width as usize))
                .style(palette.status_bar_style()),
            rows[2],
        );
    }
}

fn draw_header_bar(frame: &mut Frame, state: &AppState, palette: &ThemePalette, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let repo_label = state
        .selected_repo()
        .map(|r| r.name.as_str())
        .unwrap_or("workspace");
    let pillar_label = state
        .selected_pillar()
        .map(|p| p.name.as_str())
        .unwrap_or("-");
    let verifier_badge = if state.verifier.active_run_id.is_some() {
        let spinner = ["|", "/", "-", "\\"][(state.tick_count as usize) % 4];
        format!("GATE:{spinner}")
    } else if let Some(ref sum) = state.verifier.last_summary {
        if sum.accepted {
            "GATE:PASS".to_string()
        } else {
            "GATE:FAIL".to_string()
        }
    } else {
        "GATE:IDLE".to_string()
    };

    let full = format!(
        " AW-TUI COCKPIT :: repo={repo_label} :: pillar={pillar_label} :: {verifier_badge} :: theme={} :: [F1/?] Help ",
        palette.name
    );
    let text = pad_or_truncate(&full, area.width as usize);
    frame.render_widget(Paragraph::new(text).style(palette.header_style()), area);
}

fn draw_left_rail(frame: &mut Frame, state: &AppState, palette: &ThemePalette, area: Rect) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let is_filter_focused = state.mode == InputMode::Filter;
    let border_style = if is_filter_focused || state.mode == InputMode::Normal {
        palette.active_border_style()
    } else {
        palette.inactive_border_style()
    };

    let title = if !state.filter_query.is_empty() || is_filter_focused {
        format!(
            " Tree [{}/{}] ",
            state.filtered_tree.len(),
            state.tree_items.len()
        )
    } else {
        format!(" Workspaces & 9 Pillars ({}) ", state.pillars.len())
    };

    let block = Block::default()
        .title(truncate_chars(&title, area.width.saturating_sub(2) as usize))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(border_style)
        .style(palette.base_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let tree_area = if is_filter_focused || !state.filter_query.is_empty() {
        if inner.height >= 3 {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(1), Constraint::Min(1)])
                .split(inner);
            let cursor = if is_filter_focused { "_" } else { "" };
            let filter_line = format!("/ {}{cursor}", state.filter_query);
            frame.render_widget(
                Paragraph::new(truncate_chars(&filter_line, chunks[0].width as usize))
                    .style(palette.accent_style()),
                chunks[0],
            );
            chunks[1]
        } else {
            inner
        }
    } else {
        inner
    };

    if state.filtered_tree.is_empty() {
        frame.render_widget(
            Paragraph::new("No matching entries.").style(palette.muted_style()),
            tree_area,
        );
        return;
    }

    let visible_rows = tree_area.height as usize;
    let scroll_offset = if state.selected_pos >= visible_rows {
        state.selected_pos + 1 - visible_rows
    } else {
        0
    };

    let mut items = Vec::with_capacity(visible_rows);
    for (vis_idx, scored) in state
        .filtered_tree
        .iter()
        .enumerate()
        .skip(scroll_offset)
        .take(visible_rows)
    {
        let node = &state.tree_items[scored.index];
        let is_selected = vis_idx == state.selected_pos;
        let prefix = if is_selected { "> " } else { "  " };
        let indent = if node.depth > 0 { "  " } else { "" };
        let raw = format!("{prefix}{indent}{}", node.display_label);
        let clipped = truncate_chars(&raw, tree_area.width as usize);

        let base = if is_selected {
            palette.selected_row_style()
        } else {
            match node.kind {
                TreeNodeKind::Repository(_) => palette.base_style().add_modifier(Modifier::BOLD),
                TreeNodeKind::Pillar(_) => palette.base_style(),
                TreeNodeKind::WorktreeSet(_) => palette.muted_style(),
            }
        };

        let spans = if !state.filter_query.is_empty() && !is_selected {
            vec![
                Span::styled(clipped, base),
                Span::styled(
                    format!(" ({})", scored.score),
                    palette.accent_style(),
                ),
            ]
        } else {
            vec![Span::styled(clipped, base)]
        };
        items.push(ListItem::new(Line::from(spans)));
    }

    frame.render_widget(List::new(items), tree_area);
}

fn draw_center_pane(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
    area: Rect,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let block = Block::default()
        .title(" Pillar & Workspace Inspector ")
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(palette.inactive_border_style())
        .style(palette.base_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if inner.height < 3 {
        geom.center_body = inner;
        draw_center_tab_body(frame, state, palette, inner);
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);

    geom.center_tabs = chunks[0];
    geom.center_body = chunks[1];

    let tab_titles: Vec<Line> = DetailTab::ALL
        .iter()
        .map(|t| Line::from(t.title()))
        .collect();
    let selected_tab_idx = DetailTab::ALL
        .iter()
        .position(|t| *t == state.active_tab)
        .unwrap_or(0);

    let tabs = Tabs::new(tab_titles)
        .select(selected_tab_idx)
        .style(palette.muted_style())
        .highlight_style(palette.selected_row_style())
        .divider(" | ")
        .block(Block::default().borders(Borders::BOTTOM).border_style(palette.inactive_border_style()));

    frame.render_widget(tabs, geom.center_tabs);
    draw_center_tab_body(frame, state, palette, geom.center_body);
}

fn draw_center_tab_body(
    frame: &mut Frame,
    state: &AppState,
    palette: &ThemePalette,
    area: Rect,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let lines = match state.active_tab {
        DetailTab::OverviewSeams => build_overview_lines(state, palette),
        DetailTab::TasksOrchestrator => build_tasks_lines(state, palette),
        DetailTab::VerifierOutput => build_verifier_lines(state, palette),
    };

    let paragraph = Paragraph::new(lines)
        .style(palette.base_style())
        .wrap(Wrap { trim: false })
        .scroll((state.detail_scroll, 0));
    frame.render_widget(paragraph, area);
}

fn build_overview_lines<'a>(state: &'a AppState, palette: &ThemePalette) -> Vec<Line<'a>> {
    let mut lines = Vec::new();

    if let Some(pillar) = state.selected_pillar() {
        append_pillar_overview(&mut lines, pillar, palette);
    } else if let Some(repo) = state.selected_repo() {
        lines.push(Line::from(vec![
            Span::styled("Repository: ", palette.muted_style()),
            Span::styled(repo.name.clone(), palette.accent_style()),
        ]));
        lines.push(Line::from(format!(
            "Path:       {}",
            repo.local_path.display()
        )));
        lines.push(Line::from(format!("Branch:     {}", repo.branch)));
        lines.push(Line::from(format!("Worktrees:  {}", repo.worktree_count)));
    } else {
        lines.push(Line::from("Select a repository or Hydrogen pillar in the left rail."));
    }

    if let Some(ws) = state.selected_worktree_set() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "-- Active Workspace Manifest --",
            palette.accent_style(),
        )));
        lines.push(Line::from(format!(
            "Set: {}  |  Mode: {}  |  Live Sessions: {}/{}",
            ws.set_name, ws.layout_mode, ws.live_sessions, ws.total_sessions
        )));
        for slot in &ws.agents {
            lines.push(Line::from(format!(
                "  - {:<10} provider={:<8} role={:<9} profile={:<13} branch={}",
                slot.role, slot.provider, slot.assignment_role, slot.profile, slot.branch
            )));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Actions: [c] Run Check  [v] Run Full Verify  [d] Dispatch Task  [Enter/o] Open 2x2 Tmux Cockpit",
        palette.muted_style(),
    )));
    lines
}

fn append_pillar_overview<'a>(
    lines: &mut Vec<Line<'a>>,
    pillar: &'a PillarEntry,
    palette: &ThemePalette,
) {
    let state_style = if !pillar.checkout_exists {
        palette.muted_style()
    } else if pillar.dirty_count == 0 {
        palette.ok_style()
    } else {
        palette.warn_style()
    };

    lines.push(Line::from(vec![
        Span::styled("Pillar:       ", palette.muted_style()),
        Span::styled(format!("pillar/{}", pillar.name), palette.accent_style()),
        Span::raw("  ["),
        Span::styled(pillar.cleanliness_badge(), state_style),
        Span::raw("]"),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Scope:        ", palette.muted_style()),
        Span::raw(pillar.label.clone()),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Workspace ID: ", palette.muted_style()),
        Span::raw(pillar.workspace_id.clone()),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Checkout:     ", palette.muted_style()),
        Span::raw(format!(
            "{} ({})",
            pillar.checkout_path.display(),
            if pillar.checkout_exists {
                "mounted"
            } else {
                "not created yet"
            }
        )),
    ]));
    lines.push(Line::from(vec![
        Span::styled("Telemetry:    ", palette.muted_style()),
        Span::raw(format!(
            "{} live tmux session(s)  |  {} active task(s)  |  lead={}",
            pillar.live_sessions, pillar.active_tasks, pillar.lead_role
        )),
    ]));
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "-- Cargo Aliases & Target Crates --",
        palette.accent_style(),
    )));
    lines.push(Line::from(format!(
        "Check Alias:  cargo {}   -> [{}]",
        pillar.check_alias,
        pillar.check_crates.join(", ")
    )));
    lines.push(Line::from(format!(
        "Test Alias:   cargo {}    -> [{}]",
        pillar.test_alias,
        pillar.test_crates.join(", ")
    )));
    lines.push(Line::from(
        "Build Env:    CARGO_INCREMENTAL=0  RUSTC_WRAPPER=/opt/homebrew/bin/sccache",
    ));
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "-- Scoped MCP Servers & Python Environment --",
        palette.accent_style(),
    )));
    if pillar.mcp_servers.is_empty() {
        lines.push(Line::from("Scoped MCPs:  none (lean context window enforced)"));
    } else {
        for mcp in &pillar.mcp_servers {
            lines.push(Line::from(format!("Scoped MCP:   {} ({})", mcp.name, mcp.path)));
        }
    }
    lines.push(Line::from(format!(
        "Python Env:   {}",
        pillar.python_env.as_deref().unwrap_or("none")
    )));
    lines.push(Line::from(""));

    lines.push(Line::from(Span::styled(
        "-- Seam Path Ownership Globs --",
        palette.accent_style(),
    )));
    for glob in &pillar.seam_paths {
        lines.push(Line::from(format!("  * {glob}")));
    }
}

fn build_tasks_lines<'a>(state: &'a AppState, palette: &ThemePalette) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let wid = state.selected_workspace_id().unwrap_or("-");
    lines.push(Line::from(vec![
        Span::styled("Coordination Ledger for ", palette.muted_style()),
        Span::styled(wid.to_string(), palette.accent_style()),
    ]));
    lines.push(Line::from(""));

    let scoped_tasks = state.tasks_for_selection();
    if scoped_tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "No .coordination/*/state.json tasks recorded for this workspace yet.",
            palette.muted_style(),
        )));
        lines.push(Line::from(
            "Press [d] to open the Task Dispatch Composer and stage/dispatch a new task.",
        ));
    } else {
        lines.push(Line::from(Span::styled(
            format!("-- Active & Recent Tasks ({}) --", scoped_tasks.len()),
            palette.accent_style(),
        )));
        for task in scoped_tasks {
            let status_style = match task.status.as_str() {
                "completed" | "integration_ready" | "ready_for_pr" => palette.ok_style(),
                "blocked" => palette.err_style(),
                _ => palette.warn_style(),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("[{}] ", task.task_id), palette.accent_style()),
                Span::styled(task.status.clone(), status_style),
                Span::raw(format!(
                    "  stage={}  seam={}  lead={}",
                    task.stage, task.seam, task.lead
                )),
            ]));
            if !task.objective.is_empty() {
                lines.push(Line::from(format!(
                    "  Objective: {}",
                    truncate_chars(&task.objective, 110)
                )));
            }
            for r in &task.roles {
                let role_badge = match r.state.as_str() {
                    "completed" => palette.ok_style(),
                    "blocked" => palette.err_style(),
                    "in_progress" | "dispatched" => palette.warn_style(),
                    _ => palette.muted_style(),
                };
                lines.push(Line::from(vec![
                    Span::raw(format!("    role {:<11} ({:<7}) -> ", r.role, r.provider)),
                    Span::styled(r.state.clone(), role_badge),
                    Span::raw(if r.commits.is_empty() {
                        String::new()
                    } else {
                        format!("  commits={}", r.commits.len())
                    }),
                ]));
                if !r.summary.is_empty() {
                    lines.push(Line::from(format!(
                        "      summary: {}",
                        truncate_chars(&r.summary, 96)
                    )));
                }
                for b in &r.blockers {
                    lines.push(Line::from(Span::styled(
                        format!("      blocker: {}", truncate_chars(b, 92)),
                        palette.err_style(),
                    )));
                }
            }
            lines.push(Line::from(""));
        }
    }

    lines.push(Line::from(Span::styled(
        "-- Orchestrator Snapshot (.orchestrator/snapshot.md) --",
        palette.accent_style(),
    )));
    if let Some(snap) = state.orchestrator_snapshot_for_selection() {
        for raw_line in snap.lines().take(60) {
            lines.push(Line::from(raw_line.to_string()));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No .orchestrator/snapshot.md written yet for this workspace.",
            palette.muted_style(),
        )));
    }

    lines
}

fn build_verifier_lines<'a>(state: &'a AppState, palette: &ThemePalette) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    let selected_pillar = state
        .selected_pillar()
        .map(|p| p.name.as_str())
        .unwrap_or("none");

    lines.push(Line::from(vec![
        Span::styled("Hydrogen Deterministic Verifier ", palette.accent_style()),
        Span::styled(
            format!("(selected pillar: {selected_pillar})"),
            palette.muted_style(),
        ),
    ]));
    lines.push(Line::from(
        "Controls: [c] Execute Stage (cargo check-<pillar> + test-<pillar>)  |  [v] Full Verify (+ layering, budgets, git diff --check)",
    ));
    lines.push(Line::from(""));

    if let Some(run_id) = state.verifier.active_run_id {
        let spinner = ["|", "/", "-", "\\"][(state.tick_count as usize) % 4];
        lines.push(Line::from(Span::styled(
            format!(
                "[{spinner}] Verifier run #{run_id} in progress: pillar={} stage={}",
                state.verifier.pillar.as_deref().unwrap_or("?"),
                state
                    .verifier
                    .stage
                    .map(|s| s.as_str())
                    .unwrap_or("verify")
            ),
            palette.warn_style(),
        )));
        lines.push(Line::from(""));
    }

    if let Some(ref summary) = state.verifier.last_summary {
        let badge_style = if summary.accepted {
            palette.ok_style()
        } else {
            palette.err_style()
        };
        let status_word = if summary.accepted {
            "ACCEPTED (EXIT 0)"
        } else if summary.exit_code == 1 {
            "GATE REJECTED (EXIT 1)"
        } else {
            "INFRA/CONFIG ERROR (EXIT 2)"
        };
        lines.push(Line::from(vec![
            Span::styled("Last Gate Verdict: ", palette.muted_style()),
            Span::styled(status_word, badge_style),
            Span::raw(format!(
                "  pillar={}  stage={}  worktree={}",
                summary.pillar, summary.stage, summary.worktree
            )),
        ]));
        if let Some(ref err) = summary.error {
            lines.push(Line::from(Span::styled(
                format!("Error: {err}"),
                palette.err_style(),
            )));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "-- Gate Step Breakdown --",
            palette.accent_style(),
        )));
        for step in &summary.steps {
            let passed = step.exit_code == Some(0);
            let step_style = if passed {
                palette.ok_style()
            } else {
                palette.err_style()
            };
            let code_label = step
                .exit_code
                .map(|c| format!("exit={c}"))
                .unwrap_or_else(|| "exit=err".to_string());
            lines.push(Line::from(vec![
                Span::styled(
                    if passed { "  [PASS] " } else { "  [FAIL] " },
                    step_style,
                ),
                Span::raw(format!(
                    "{:<24} ({}, {:.2}s)  cmd: {}",
                    step.name,
                    code_label,
                    step.wall_seconds,
                    step.argv.join(" ")
                )),
            ]));
            if !passed {
                for err_line in step.stderr_tail.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev() {
                    lines.push(Line::from(Span::styled(
                        format!("         {err_line}"),
                        palette.muted_style(),
                    )));
                }
            }
        }
        lines.push(Line::from(""));
    }

    lines.push(Line::from(Span::styled(
        "-- Live Verifier Stream --",
        palette.accent_style(),
    )));
    if state.verifier.log_lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "No verifier runs triggered in this session yet. Press [c] or [v] to execute.",
            palette.muted_style(),
        )));
    } else {
        for l in &state.verifier.log_lines {
            lines.push(Line::from(l.clone()));
        }
    }

    lines
}

fn draw_status_bar(frame: &mut Frame, state: &AppState, palette: &ThemePalette, area: Rect) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mode_tag = format!(" {} ", state.mode.label());
    let hints = " /:Filter  1-3:Tabs  c:Check  v:Verify  d:Dispatch  t:Theme  Enter/o:Tmux  F1/?:Help  q:Quit ";
    let avail_for_msg = (area.width as usize)
        .saturating_sub(mode_tag.chars().count())
        .saturating_sub(4);

    let msg_and_hints = if avail_for_msg > hints.chars().count() + 20 {
        let msg_budget = avail_for_msg - hints.chars().count();
        format!(
            " {} {}",
            pad_or_truncate(&state.status_banner, msg_budget),
            hints
        )
    } else {
        format!(" {}", pad_or_truncate(&state.status_banner, avail_for_msg))
    };

    let line = Line::from(vec![
        Span::styled(mode_tag, palette.header_style()),
        Span::styled(msg_and_hints, palette.status_bar_style()),
    ]);
    frame.render_widget(Paragraph::new(line).style(palette.status_bar_style()), area);
}

fn draw_active_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
    viewport: Rect,
) {
    match state.mode {
        InputMode::Composer => draw_composer_modal(frame, state, geom, palette, viewport),
        InputMode::ThemePicker => draw_theme_modal(frame, state, geom, palette, viewport),
        InputMode::Help => draw_help_modal(frame, state, geom, palette, viewport),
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

fn draw_composer_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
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
                .style(palette.selected_row_style()),
            modal,
        );
        return;
    }

    let block = Block::default()
        .title(" Task Dispatch Composer (agent-workspaces dispatch) ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(palette.active_border_style())
        .style(palette.base_style());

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
        Paragraph::new(meta_lines).style(palette.muted_style()),
        chunks[0],
    );

    if chunks[1].width >= 2 && chunks[1].height >= 1 {
        frame.render_widget(&state.composer.textarea, chunks[1]);
    }

    if chunks[2].height > 0 {
        let footer =
            "Ctrl+S: Dispatch  |  Ctrl+Z/Ctrl+U: Undo  |  Ctrl+R: Redo  |  Esc: Cancel";
        frame.render_widget(
            Paragraph::new(truncate_chars(footer, chunks[2].width as usize))
                .style(palette.status_bar_style()),
            chunks[2],
        );
    }
}

fn draw_theme_modal(
    frame: &mut Frame,
    state: &AppState,
    geom: &mut FrameGeometry,
    palette: &ThemePalette,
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
            .style(palette.selected_row_style()),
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
        .border_style(palette.active_border_style())
        .style(palette.base_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);

    let query_line = format!("Filter: {}_", state.theme_query);
    frame.render_widget(
        Paragraph::new(truncate_chars(&query_line, chunks[0].width as usize))
            .style(palette.accent_style()),
        chunks[0],
    );

    if chunks[1].height == 0 {
        return;
    }

    let visible_rows = chunks[1].height as usize;
    let offset = if state.theme_selected_pos >= visible_rows {
        state.theme_selected_pos + 1 - visible_rows
    } else {
        0
    };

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
            palette.selected_row_style()
        } else {
            palette.base_style()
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
    palette: &ThemePalette,
    viewport: Rect,
) {
    let modal = centered_modal_rect(viewport, 82, 80, 24, 6);
    geom.modal = Some(modal);
    if modal.width == 0 || modal.height == 0 {
        return;
    }
    frame.render_widget(Clear, modal);

    if modal.width < 8 || modal.height < 4 {
        frame.render_widget(
            Paragraph::new(truncate_chars("Help (Esc/F1)", modal.width as usize))
                .style(palette.selected_row_style()),
            modal,
        );
        return;
    }

    let rows = generate_help_rows();
    let block = Block::default()
        .title(format!(
            " Keymap Reference ({} bindings auto-generated from KEYMAP) ",
            rows.len()
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(palette.active_border_style())
        .style(palette.base_style());

    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let mut lines = Vec::with_capacity(rows.len() + 2);
    lines.push(Line::from(Span::styled(
        format!(
            "{:<10} {:<14} {:<12} DESCRIPTION",
            "MODE", "CATEGORY", "KEY"
        ),
        palette.accent_style(),
    )));
    lines.push(Line::from(Span::styled(
        "-".repeat(inner.width as usize),
        palette.muted_style(),
    )));

    for r in rows {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<10} ", r.mode), palette.muted_style()),
            Span::raw(format!("{:<14} ", r.category)),
            Span::styled(format!("{:<12} ", r.key), palette.accent_style()),
            Span::raw(r.description),
        ]));
    }

    let max_scroll = (lines.len() as u16).saturating_sub(inner.height);
    let clamped_scroll = state.help_scroll.min(max_scroll);

    let paragraph = Paragraph::new(lines)
        .style(palette.base_style())
        .scroll((clamped_scroll, 0));
    frame.render_widget(paragraph, inner);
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
