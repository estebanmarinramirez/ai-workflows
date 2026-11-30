use std::path::PathBuf;

use crossterm::event::KeyEvent;
use serde::{Deserialize, Serialize};

use crate::state::WorkspaceSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InputMode {
    Normal,
    Filter,
    Composer,
    ThemePicker,
    Help,
}

impl InputMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Filter => "FILTER",
            Self::Composer => "COMPOSER",
            Self::ThemePicker => "THEME",
            Self::Help => "HELP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetailTab {
    OverviewSeams,
    TasksOrchestrator,
    VerifierOutput,
}

impl DetailTab {
    pub const ALL: [DetailTab; 3] = [
        Self::OverviewSeams,
        Self::TasksOrchestrator,
        Self::VerifierOutput,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::OverviewSeams => "[1] Overview & Seams",
            Self::TasksOrchestrator => "[2] Tasks & Orchestrator",
            Self::VerifierOutput => "[3] Verifier & Gate Output",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::OverviewSeams => Self::TasksOrchestrator,
            Self::TasksOrchestrator => Self::VerifierOutput,
            Self::VerifierOutput => Self::OverviewSeams,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::OverviewSeams => Self::VerifierOutput,
            Self::TasksOrchestrator => Self::OverviewSeams,
            Self::VerifierOutput => Self::TasksOrchestrator,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifierStage {
    Execute,
    Verify,
}

impl VerifierStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Verify => "verify",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifierStepResult {
    pub name: String,
    #[serde(default)]
    pub pillar: Option<String>,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub wall_seconds: f64,
    #[serde(default)]
    pub stdout_tail: String,
    #[serde(default)]
    pub stderr_tail: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifierRunSummary {
    pub pillar: String,
    pub stage: String,
    pub worktree: String,
    pub accepted: bool,
    pub valid: bool,
    pub exit_code: i32,
    #[serde(default)]
    pub failed_step: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub steps: Vec<VerifierStepResult>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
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
    FilterInputChar(char),
    FilterBackspace,
    FilterClear,
    ConfirmSelection,
    OpenComposer,
    ComposerKeyEvent(KeyEvent),
    ComposerPaste(String),
    ComposerUndo,
    ComposerRedo,
    ComposerCycleTemplate,
    ComposerCycleDifficulty,
    SubmitDispatch,
    DispatchCompleted(Result<String, String>),
    RunPillarCheck,
    RunPillarVerify,
    VerifierLineReceived {
        run_id: u64,
        line: String,
    },
    VerifierCompleted {
        run_id: u64,
        summary: VerifierRunSummary,
    },
    LaunchTmuxCockpit {
        attach: bool,
    },
    CockpitLaunched(Result<String, String>),
    OpenThemePicker,
    CycleTheme,
    SelectTheme(usize),
    ToggleHelp,
    RefreshState,
    SnapshotLoaded(Box<WorkspaceSnapshot>),
    Tick,
    Resize(u16, u16),
    Paste(String),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    LoadSnapshot {
        explicit_repo: Option<PathBuf>,
        explicit_pillar: Option<String>,
    },
    SaveTheme {
        theme_name: String,
    },
    RunVerifier {
        run_id: u64,
        pillar: String,
        stage: VerifierStage,
        worktree: PathBuf,
        verifier_script: PathBuf,
        repo_config: Option<PathBuf>,
    },
    DispatchTask {
        repo_path: PathBuf,
        pillar: Option<String>,
        workspace_id: String,
        template: String,
        lead: String,
        seam: String,
        difficulty: String,
        objective: String,
    },
    OpenTmuxCockpit {
        repo_path: PathBuf,
        pillar: Option<String>,
        set_name: Option<String>,
        attach: bool,
    },
    Quit,
}
