use std::path::PathBuf;

use crossterm::event::KeyEvent;
use serde::{Deserialize, Serialize};

use crate::providers::TuiPrefs;
use crate::state::WorkspaceSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InputMode {
    Normal,
    Filter,
    LaunchModal,
    ConfirmKillSession,
    Composer,
    ThemePicker,
    Help,
    FeatureModal,
}

impl InputMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Filter => "FILTER",
            Self::LaunchModal => "LAUNCH",
            Self::ConfirmKillSession => "CONFIRM",
            Self::Composer => "COMPOSER",
            Self::ThemePicker => "THEME",
            Self::Help => "HELP",
            Self::FeatureModal => "FEATURE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetailTab {
    Pillars,
    Repos,
    Sessions,
    Tasks,
    Features,
}

impl DetailTab {
    pub const ALL: [DetailTab; 5] = [
        Self::Pillars,
        Self::Repos,
        Self::Sessions,
        Self::Tasks,
        Self::Features,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Pillars => 0,
            Self::Repos => 1,
            Self::Sessions => 2,
            Self::Tasks => 3,
            Self::Features => 4,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Pillars => "[1] Pillars",
            Self::Repos => "[2] Repos",
            Self::Sessions => "[3] Sessions",
            Self::Tasks => "[4] Tasks",
            Self::Features => "[5] Features",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Pillars => Self::Repos,
            Self::Repos => Self::Sessions,
            Self::Sessions => Self::Tasks,
            Self::Tasks => Self::Features,
            Self::Features => Self::Pillars,
        }
    }

    pub const fn prev(self) -> Self {
        match self {
            Self::Pillars => Self::Features,
            Self::Repos => Self::Pillars,
            Self::Sessions => Self::Repos,
            Self::Tasks => Self::Sessions,
            Self::Features => Self::Tasks,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchModeOption {
    AttachLive,
    Solo,
    Pair,
    Grid,
    ResumeSession,
}

impl LaunchModeOption {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AttachLive => "Attach Live Session",
            Self::Solo => "Solo (1 Agent)",
            Self::Pair => "Pair (Lead + Reviewer)",
            Self::Grid => "Swarm Grid (4 Panes: 3 Workers + Orchestrator)",
            Self::ResumeSession => "Resume Saved Session",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::AttachLive => "Attach Live",
            Self::Solo => "Solo (1)",
            Self::Pair => "Pair (2)",
            Self::Grid => "Grid (4)",
            Self::ResumeSession => "Resume ID",
        }
    }

    pub const fn cli_mode(self) -> &'static str {
        match self {
            Self::AttachLive | Self::Solo | Self::ResumeSession => "solo",
            Self::Pair => "pair",
            Self::Grid => "grid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceLaunchSpec {
    pub repo_path: PathBuf,
    pub pillar: Option<String>,
    #[serde(default)]
    pub slice: Option<String>,
    pub set_name: Option<String>,
    pub attach_live_only: bool,
    pub mode: String,
    pub providers: Vec<String>,
    pub orchestrator_provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub profile: Option<String>,
    pub resume_session: Option<String>,
    pub continue_latest: bool,
    pub attach: bool,
    pub direct_tmux_session: Option<String>,
}

impl WorkspaceLaunchSpec {
    pub fn to_args(&self) -> Vec<String> {
        let mut args = vec![self.repo_path.display().to_string()];
        if let Some(ref p) = self.pillar {
            args.push("--pillar".to_string());
            args.push(p.clone());
            if let Some(ref slug) = self.slice {
                if !slug.is_empty() {
                    args.push("--slice".to_string());
                    args.push(slug.clone());
                }
            }
        } else if let Some(ref s) = self.set_name {
            args.push(s.clone());
        }
        args.push("--yes".to_string());

        if !self.attach_live_only {
            args.push("--mode".to_string());
            args.push(self.mode.clone());

            if !self.providers.is_empty() {
                args.push("--providers".to_string());
                args.push(self.providers.join(","));
            }
            if let Some(ref orch) = self.orchestrator_provider {
                if !orch.is_empty() {
                    args.push("--orchestrator-provider".to_string());
                    args.push(orch.clone());
                }
            }
            if let Some(ref m) = self.model {
                if !m.is_empty() && m != "default" {
                    args.push("--model".to_string());
                    args.push(m.clone());
                }
            }
            if let Some(ref e) = self.effort {
                if !e.is_empty() && e != "default" {
                    args.push("--effort".to_string());
                    args.push(e.clone());
                }
            }
            if let Some(ref prof) = self.profile {
                if !prof.is_empty() {
                    args.push("--profile".to_string());
                    args.push(prof.clone());
                }
            }
            if let Some(ref sid) = self.resume_session {
                if !sid.is_empty() {
                    args.push("--resume-session".to_string());
                    args.push(sid.clone());
                }
            } else if self.continue_latest {
                args.push("--continue".to_string());
            }
        }

        if !self.attach {
            args.push("--no-attach".to_string());
        }
        args
    }

    pub fn command_preview(&self) -> String {
        if let Some(ref tmux_sess) = self.direct_tmux_session {
            if self.attach_live_only {
                return format!("tmux attach-session -t {}", shell_quote(tmux_sess));
            }
        }
        let mut parts = vec!["workspaces-open".to_string()];
        for arg in self.to_args() {
            parts.push(shell_quote(&arg));
        }
        parts.join(" ")
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | ':' | ','))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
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
    // Launch Configurator & Quick Attach
    PrimaryEnter,
    OpenLaunchModal {
        detached: bool,
    },
    QuickAttachOrConfigure,
    LaunchPrevField,
    LaunchNextField,
    LaunchPrevOption,
    LaunchNextOption,
    LaunchToggleDetached,
    ConfirmLaunch,
    // Sessions Tab & Session ID Continuity
    ToggleGlobalSessions,
    CopySessionId,
    ClipboardCopied(Result<String, String>),
    PromptKillSession,
    ConfirmKillSession,
    SessionKilled(Result<String, String>),
    // Composer
    OpenComposer,
    ComposerKeyEvent(KeyEvent),
    ComposerPaste(String),
    ComposerUndo,
    ComposerRedo,
    ComposerCycleTemplate,
    ComposerCycleDifficulty,
    SubmitDispatch,
    DispatchCompleted(Result<String, String>),
    // Verifier
    RunPillarCheck,
    RunPillarVerify,
    OpenFeatureModal {
        global: bool,
    },
    FeatureInputChar(char),
    FeatureBackspace,
    FeatureFocusNext,
    FeatureFocusPrev,
    FeatureTogglePillar,
    FeatureSubmit,
    FeatureCommandCompleted(Result<String, String>),
    RunFeatureLand,
    VerifierLineReceived {
        run_id: u64,
        line: String,
    },
    VerifierCompleted {
        run_id: u64,
        summary: VerifierRunSummary,
    },
    CockpitLaunched(Result<String, String>),
    // Theme & System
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
    SaveTuiPrefs {
        prefs: TuiPrefs,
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
    LaunchWorkspace {
        spec: WorkspaceLaunchSpec,
    },
    CopySessionId {
        session_id: String,
    },
    KillTmuxSession {
        tmux_session: String,
        session_id: String,
    },
    StartFeature {
        repo_path: PathBuf,
        slug: String,
        pillars: Vec<String>,
        objective: String,
    },
    RunFeatureVerify {
        repo_path: PathBuf,
        slug: String,
    },
    RunFeatureLand {
        repo_path: PathBuf,
        slug: String,
    },
    Quit,
}
