use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::{Action, DetailTab, InputMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundAction {
    NavigateUp,
    NavigateDown,
    PageUp,
    PageDown,
    NavigateTop,
    NavigateBottom,
    SwitchTab(DetailTab),
    NextTab,
    PrevTab,
    ScrollDetailUp,
    ScrollDetailDown,
    ToggleFilter,
    CloseOverlay,
    FilterBackspace,
    FilterClear,
    ConfirmSelection,
    OpenComposer,
    ComposerUndo,
    ComposerRedo,
    ComposerCycleTemplate,
    ComposerCycleDifficulty,
    SubmitDispatch,
    RunPillarCheck,
    RunPillarVerify,
    LaunchTmuxCockpitAttach,
    LaunchTmuxCockpitDetached,
    OpenThemePicker,
    CycleTheme,
    ToggleHelp,
    RefreshState,
    Quit,
}

impl BoundAction {
    pub const fn into_action(self) -> Action {
        match self {
            Self::NavigateUp => Action::NavigateUp,
            Self::NavigateDown => Action::NavigateDown,
            Self::PageUp => Action::PageUp,
            Self::PageDown => Action::PageDown,
            Self::NavigateTop => Action::NavigateTop,
            Self::NavigateBottom => Action::NavigateBottom,
            Self::SwitchTab(tab) => Action::SwitchTab(tab),
            Self::NextTab => Action::NextTab,
            Self::PrevTab => Action::PrevTab,
            Self::ScrollDetailUp => Action::ScrollDetailUp,
            Self::ScrollDetailDown => Action::ScrollDetailDown,
            Self::ToggleFilter => Action::ToggleFilter,
            Self::CloseOverlay => Action::CloseOverlay,
            Self::FilterBackspace => Action::FilterBackspace,
            Self::FilterClear => Action::FilterClear,
            Self::ConfirmSelection => Action::ConfirmSelection,
            Self::OpenComposer => Action::OpenComposer,
            Self::ComposerUndo => Action::ComposerUndo,
            Self::ComposerRedo => Action::ComposerRedo,
            Self::ComposerCycleTemplate => Action::ComposerCycleTemplate,
            Self::ComposerCycleDifficulty => Action::ComposerCycleDifficulty,
            Self::SubmitDispatch => Action::SubmitDispatch,
            Self::RunPillarCheck => Action::RunPillarCheck,
            Self::RunPillarVerify => Action::RunPillarVerify,
            Self::LaunchTmuxCockpitAttach => Action::LaunchTmuxCockpit { attach: true },
            Self::LaunchTmuxCockpitDetached => Action::LaunchTmuxCockpit { attach: false },
            Self::OpenThemePicker => Action::OpenThemePicker,
            Self::CycleTheme => Action::CycleTheme,
            Self::ToggleHelp => Action::ToggleHelp,
            Self::RefreshState => Action::RefreshState,
            Self::Quit => Action::Quit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyBinding {
    pub mode: InputMode,
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
    pub key_label: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub action: BoundAction,
}

/// Canonical single source of truth for every declarative keybinding in `aw-tui`.
/// Both `resolve_key` and the `F1` / `?` Help overlay read directly from this slice.
pub const KEYMAP: &[KeyBinding] = &[
    // --- Normal Mode: Navigation ---
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Up,
        modifiers: KeyModifiers::NONE,
        key_label: "Up",
        category: "Navigation",
        description: "Move tree selection up",
        action: BoundAction::NavigateUp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('k'),
        modifiers: KeyModifiers::NONE,
        key_label: "k",
        category: "Navigation",
        description: "Move tree selection up (Vim)",
        action: BoundAction::NavigateUp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Down,
        modifiers: KeyModifiers::NONE,
        key_label: "Down",
        category: "Navigation",
        description: "Move tree selection down",
        action: BoundAction::NavigateDown,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('j'),
        modifiers: KeyModifiers::NONE,
        key_label: "j",
        category: "Navigation",
        description: "Move tree selection down (Vim)",
        action: BoundAction::NavigateDown,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::PageUp,
        modifiers: KeyModifiers::NONE,
        key_label: "PgUp",
        category: "Navigation",
        description: "Jump selection up one page",
        action: BoundAction::PageUp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::PageDown,
        modifiers: KeyModifiers::NONE,
        key_label: "PgDn",
        category: "Navigation",
        description: "Jump selection down one page",
        action: BoundAction::PageDown,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Home,
        modifiers: KeyModifiers::NONE,
        key_label: "Home",
        category: "Navigation",
        description: "Jump to first tree entry",
        action: BoundAction::NavigateTop,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('g'),
        modifiers: KeyModifiers::NONE,
        key_label: "g",
        category: "Navigation",
        description: "Jump to first tree entry (Vim)",
        action: BoundAction::NavigateTop,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::End,
        modifiers: KeyModifiers::NONE,
        key_label: "End",
        category: "Navigation",
        description: "Jump to last tree entry",
        action: BoundAction::NavigateBottom,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('G'),
        modifiers: KeyModifiers::NONE,
        key_label: "G",
        category: "Navigation",
        description: "Jump to last tree entry (Vim)",
        action: BoundAction::NavigateBottom,
    },
    // --- Normal Mode: Center Detail Tabs & Scroll ---
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('1'),
        modifiers: KeyModifiers::NONE,
        key_label: "1",
        category: "Tabs",
        description: "Switch to [1] Overview & Seams tab",
        action: BoundAction::SwitchTab(DetailTab::OverviewSeams),
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('2'),
        modifiers: KeyModifiers::NONE,
        key_label: "2",
        category: "Tabs",
        description: "Switch to [2] Tasks & Orchestrator tab",
        action: BoundAction::SwitchTab(DetailTab::TasksOrchestrator),
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('3'),
        modifiers: KeyModifiers::NONE,
        key_label: "3",
        category: "Tabs",
        description: "Switch to [3] Verifier & Gate Output tab",
        action: BoundAction::SwitchTab(DetailTab::VerifierOutput),
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Tab,
        modifiers: KeyModifiers::NONE,
        key_label: "Tab",
        category: "Tabs",
        description: "Cycle to next detail tab",
        action: BoundAction::NextTab,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::BackTab,
        modifiers: KeyModifiers::NONE,
        key_label: "Shift+Tab",
        category: "Tabs",
        description: "Cycle to previous detail tab",
        action: BoundAction::PrevTab,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('['),
        modifiers: KeyModifiers::NONE,
        key_label: "[",
        category: "Tabs",
        description: "Scroll center detail pane up",
        action: BoundAction::ScrollDetailUp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char(']'),
        modifiers: KeyModifiers::NONE,
        key_label: "]",
        category: "Tabs",
        description: "Scroll center detail pane down",
        action: BoundAction::ScrollDetailDown,
    },
    // --- Normal Mode: Cockpit Actions ---
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('/'),
        modifiers: KeyModifiers::NONE,
        key_label: "/",
        category: "Cockpit",
        description: "Fuzzy filter repositories, pillars, and sets",
        action: BoundAction::ToggleFilter,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('p'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+P",
        category: "Cockpit",
        description: "Fuzzy filter repositories, pillars, and sets",
        action: BoundAction::ToggleFilter,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('d'),
        modifiers: KeyModifiers::NONE,
        key_label: "d",
        category: "Cockpit",
        description: "Open multi-line Task Dispatch Composer",
        action: BoundAction::OpenComposer,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::NONE,
        key_label: "c",
        category: "Verifier",
        description: "Run Hydrogen pillar check (execute stage)",
        action: BoundAction::RunPillarCheck,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('v'),
        modifiers: KeyModifiers::NONE,
        key_label: "v",
        category: "Verifier",
        description: "Run full Hydrogen pillar verifier (verify stage)",
        action: BoundAction::RunPillarVerify,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        key_label: "Enter",
        category: "Tmux",
        description: "Open and attach 2x2 tmux cockpit via workspaces-open",
        action: BoundAction::LaunchTmuxCockpitAttach,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('o'),
        modifiers: KeyModifiers::NONE,
        key_label: "o",
        category: "Tmux",
        description: "Open and attach 2x2 tmux cockpit via workspaces-open",
        action: BoundAction::LaunchTmuxCockpitAttach,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('O'),
        modifiers: KeyModifiers::NONE,
        key_label: "O",
        category: "Tmux",
        description: "Spawn detached tmux cockpit (--no-attach)",
        action: BoundAction::LaunchTmuxCockpitDetached,
    },
    // --- Normal Mode: Theme, Refresh, Help, Quit ---
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('t'),
        modifiers: KeyModifiers::NONE,
        key_label: "t",
        category: "System",
        description: "Open fuzzy Theme Picker (23 stock palettes)",
        action: BoundAction::OpenThemePicker,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('T'),
        modifiers: KeyModifiers::NONE,
        key_label: "T",
        category: "System",
        description: "Cycle directly to next theme",
        action: BoundAction::CycleTheme,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('r'),
        modifiers: KeyModifiers::NONE,
        key_label: "r",
        category: "System",
        description: "Refresh repository, pillar, and task state",
        action: BoundAction::RefreshState,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::F(1),
        modifiers: KeyModifiers::NONE,
        key_label: "F1",
        category: "System",
        description: "Toggle auto-generated Keymap Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('?'),
        modifiers: KeyModifiers::NONE,
        key_label: "?",
        category: "System",
        description: "Toggle auto-generated Keymap Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('q'),
        modifiers: KeyModifiers::NONE,
        key_label: "q",
        category: "System",
        description: "Quit aw-tui",
        action: BoundAction::Quit,
    },
    KeyBinding {
        mode: InputMode::Normal,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+C",
        category: "System",
        description: "Quit aw-tui immediately",
        action: BoundAction::Quit,
    },
    // --- Filter Mode ---
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Esc,
        modifiers: KeyModifiers::NONE,
        key_label: "Esc",
        category: "Filter",
        description: "Exit filter input (clears active query)",
        action: BoundAction::CloseOverlay,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        key_label: "Enter",
        category: "Filter",
        description: "Accept current filtered selection",
        action: BoundAction::ConfirmSelection,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Up,
        modifiers: KeyModifiers::NONE,
        key_label: "Up",
        category: "Filter",
        description: "Move filtered selection up",
        action: BoundAction::NavigateUp,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Down,
        modifiers: KeyModifiers::NONE,
        key_label: "Down",
        category: "Filter",
        description: "Move filtered selection down",
        action: BoundAction::NavigateDown,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Backspace,
        modifiers: KeyModifiers::NONE,
        key_label: "Backspace",
        category: "Filter",
        description: "Delete last filter character",
        action: BoundAction::FilterBackspace,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Char('u'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+U",
        category: "Filter",
        description: "Clear entire filter query",
        action: BoundAction::FilterClear,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::F(1),
        modifiers: KeyModifiers::NONE,
        key_label: "F1",
        category: "Filter",
        description: "Open Keymap Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Filter,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+C",
        category: "Filter",
        description: "Quit aw-tui immediately",
        action: BoundAction::Quit,
    },
    // --- Theme Picker Mode ---
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Esc,
        modifiers: KeyModifiers::NONE,
        key_label: "Esc",
        category: "Theme Picker",
        description: "Close Theme Picker without changing",
        action: BoundAction::CloseOverlay,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        key_label: "Enter",
        category: "Theme Picker",
        description: "Apply highlighted theme palette",
        action: BoundAction::ConfirmSelection,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Up,
        modifiers: KeyModifiers::NONE,
        key_label: "Up",
        category: "Theme Picker",
        description: "Highlight previous theme",
        action: BoundAction::NavigateUp,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Down,
        modifiers: KeyModifiers::NONE,
        key_label: "Down",
        category: "Theme Picker",
        description: "Highlight next theme",
        action: BoundAction::NavigateDown,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Backspace,
        modifiers: KeyModifiers::NONE,
        key_label: "Backspace",
        category: "Theme Picker",
        description: "Delete last theme filter character",
        action: BoundAction::FilterBackspace,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Char('u'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+U",
        category: "Theme Picker",
        description: "Clear theme filter query",
        action: BoundAction::FilterClear,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::F(1),
        modifiers: KeyModifiers::NONE,
        key_label: "F1",
        category: "Theme Picker",
        description: "Open Keymap Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::ThemePicker,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+C",
        category: "Theme Picker",
        description: "Quit aw-tui immediately",
        action: BoundAction::Quit,
    },
    // --- Task Dispatch Composer Mode ---
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Esc,
        modifiers: KeyModifiers::NONE,
        key_label: "Esc",
        category: "Composer",
        description: "Close Task Dispatch Composer",
        action: BoundAction::CloseOverlay,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Char('s'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+S",
        category: "Composer",
        description: "Submit and dispatch task via agent-workspaces",
        action: BoundAction::SubmitDispatch,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Tab,
        modifiers: KeyModifiers::NONE,
        key_label: "Tab",
        category: "Composer",
        description: "Cycle workflow template",
        action: BoundAction::ComposerCycleTemplate,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::BackTab,
        modifiers: KeyModifiers::NONE,
        key_label: "Shift+Tab",
        category: "Composer",
        description: "Cycle task difficulty",
        action: BoundAction::ComposerCycleDifficulty,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Char('z'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+Z",
        category: "Composer",
        description: "Undo edit in task composer",
        action: BoundAction::ComposerUndo,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Char('u'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+U",
        category: "Composer",
        description: "Undo edit in task composer (Emacs)",
        action: BoundAction::ComposerUndo,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Char('r'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+R",
        category: "Composer",
        description: "Redo edit in task composer",
        action: BoundAction::ComposerRedo,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::F(1),
        modifiers: KeyModifiers::NONE,
        key_label: "F1",
        category: "Composer",
        description: "Open Keymap Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Composer,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+C",
        category: "Composer",
        description: "Quit aw-tui immediately",
        action: BoundAction::Quit,
    },
    // --- Help Mode ---
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Esc,
        modifiers: KeyModifiers::NONE,
        key_label: "Esc",
        category: "Help",
        description: "Close Help overlay",
        action: BoundAction::CloseOverlay,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::F(1),
        modifiers: KeyModifiers::NONE,
        key_label: "F1",
        category: "Help",
        description: "Close Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Char('?'),
        modifiers: KeyModifiers::NONE,
        key_label: "?",
        category: "Help",
        description: "Close Help overlay",
        action: BoundAction::ToggleHelp,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Char('q'),
        modifiers: KeyModifiers::NONE,
        key_label: "q",
        category: "Help",
        description: "Close Help overlay",
        action: BoundAction::CloseOverlay,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Up,
        modifiers: KeyModifiers::NONE,
        key_label: "Up",
        category: "Help",
        description: "Scroll help table up",
        action: BoundAction::ScrollDetailUp,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Char('k'),
        modifiers: KeyModifiers::NONE,
        key_label: "k",
        category: "Help",
        description: "Scroll help table up (Vim)",
        action: BoundAction::ScrollDetailUp,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Down,
        modifiers: KeyModifiers::NONE,
        key_label: "Down",
        category: "Help",
        description: "Scroll help table down",
        action: BoundAction::ScrollDetailDown,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Char('j'),
        modifiers: KeyModifiers::NONE,
        key_label: "j",
        category: "Help",
        description: "Scroll help table down (Vim)",
        action: BoundAction::ScrollDetailDown,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::PageUp,
        modifiers: KeyModifiers::NONE,
        key_label: "PgUp",
        category: "Help",
        description: "Scroll help table page up",
        action: BoundAction::PageUp,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::PageDown,
        modifiers: KeyModifiers::NONE,
        key_label: "PgDn",
        category: "Help",
        description: "Scroll help table page down",
        action: BoundAction::PageDown,
    },
    KeyBinding {
        mode: InputMode::Help,
        code: KeyCode::Char('c'),
        modifiers: KeyModifiers::CONTROL,
        key_label: "Ctrl+C",
        category: "Help",
        description: "Quit aw-tui immediately",
        action: BoundAction::Quit,
    },
];

pub fn normalize_key(code: KeyCode, mut modifiers: KeyModifiers) -> (KeyCode, KeyModifiers) {
    match code {
        KeyCode::BackTab => {
            modifiers.remove(KeyModifiers::SHIFT);
            (KeyCode::BackTab, modifiers)
        }
        KeyCode::Char(ch) => {
            if modifiers == KeyModifiers::SHIFT {
                (KeyCode::Char(ch), KeyModifiers::NONE)
            } else if modifiers.contains(KeyModifiers::CONTROL) && ch.is_ascii_uppercase() {
                modifiers.remove(KeyModifiers::SHIFT);
                (KeyCode::Char(ch.to_ascii_lowercase()), modifiers)
            } else {
                (KeyCode::Char(ch), modifiers)
            }
        }
        other => (other, modifiers),
    }
}

pub fn resolve_key(mode: InputMode, event: KeyEvent) -> Option<Action> {
    let (code, modifiers) = normalize_key(event.code, event.modifiers);

    for binding in KEYMAP {
        if binding.mode == mode && binding.code == code && binding.modifiers == modifiers {
            return Some(binding.action.into_action());
        }
    }

    match mode {
        InputMode::Filter | InputMode::ThemePicker => match (code, modifiers) {
            (KeyCode::Char(ch), KeyModifiers::NONE) if !ch.is_control() => {
                Some(Action::FilterInputChar(ch))
            }
            _ => None,
        },
        InputMode::Composer => Some(Action::ComposerKeyEvent(event)),
        InputMode::Normal | InputMode::Help => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    pub mode: &'static str,
    pub category: &'static str,
    pub key: &'static str,
    pub description: &'static str,
}

/// Auto-generates the `F1` / `?` Help table directly from `KEYMAP` so help
/// documentation and active keybindings can never drift or conflict.
pub fn generate_help_rows() -> Vec<HelpRow> {
    KEYMAP
        .iter()
        .map(|b| HelpRow {
            mode: b.mode.label(),
            category: b.category,
            key: b.key_label,
            description: b.description,
        })
        .collect()
}

pub fn format_keymap_dump() -> String {
    let mut out = String::from("MODE\tCATEGORY\tKEY\tDESCRIPTION\n");
    for row in generate_help_rows() {
        out.push_str(row.mode);
        out.push('\t');
        out.push_str(row.category);
        out.push('\t');
        out.push_str(row.key);
        out.push('\t');
        out.push_str(row.description);
        out.push('\n');
    }
    out
}
