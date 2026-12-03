use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use nucleo_matcher::{Config as MatcherConfig, Matcher};
use serde::{Deserialize, Serialize};
use tui_textarea::TextArea;

use crate::action::{
    DetailTab, InputMode, LaunchModeOption, VerifierRunSummary, VerifierStage, WorkspaceLaunchSpec,
};
use crate::providers::{
    builtin_provider_catalog, ProviderSpec, TuiPrefs, PERMISSION_PROFILES,
};
use crate::sessions::{SessionLiveness, SessionRecord};
use crate::theme::{
    default_theme_index, rank_candidates, rank_themes, ScoredMatch, Theme, ThemePalette, THEMES,
};

pub const HYDROGEN_PILLAR_NAMES: [&str; 9] = [
    "platform",
    "research",
    "ml",
    "spark",
    "data",
    "ledger",
    "execution",
    "strategies",
    "experience",
];

pub const DISPATCH_TEMPLATES: [&str; 5] = [
    "feature",
    "bugfix",
    "refactor",
    "review",
    "documentation",
];

pub const DISPATCH_DIFFICULTIES: [&str; 3] = ["simple", "standard", "complex"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PillarEntry {
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub name: String,
    pub label: String,
    pub branch: String,
    pub checkout_path: PathBuf,
    pub checkout_exists: bool,
    pub workspace_id: String,
    pub check_alias: String,
    pub test_alias: String,
    pub check_crates: Vec<String>,
    pub test_crates: Vec<String>,
    pub seam_paths: Vec<String>,
    pub mcp_servers: Vec<McpServerSpec>,
    pub python_env: Option<String>,
    pub dirty_count: usize,
    pub live_sessions: usize,
    pub active_tasks: usize,
    pub lead_role: String,
}

impl PillarEntry {
    pub fn cleanliness_badge(&self) -> String {
        if !self.checkout_exists {
            "UNMOUNTED".to_string()
        } else if self.dirty_count == 0 {
            "CLEAN".to_string()
        } else {
            format!("{} DIRTY", self.dirty_count)
        }
    }

    pub fn mcp_summary(&self) -> String {
        if self.mcp_servers.is_empty() {
            "none".to_string()
        } else {
            self.mcp_servers
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    }

    pub fn search_blob(&self) -> String {
        let crates = self.check_crates.join(" ");
        let mcps = self.mcp_summary();
        let py = self.python_env.as_deref().unwrap_or("");
        format!(
            "{} {} {} {} {} {} {} {}",
            self.name, self.branch, self.repo_name, self.label, crates, mcps, py, self.check_alias
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub id: String,
    pub name: String,
    pub local_path: PathBuf,
    pub branch: String,
    pub dirty_count: usize,
    pub worktree_count: usize,
    pub agent_set_count: usize,
    pub trunk_branch: Option<String>,
}

impl RepoEntry {
    pub fn cleanliness_badge(&self) -> String {
        if self.dirty_count == 0 {
            "CLEAN".to_string()
        } else {
            format!("{} DIRTY", self.dirty_count)
        }
    }

    pub fn search_blob(&self) -> String {
        format!(
            "{} {} {} {}",
            self.name,
            self.branch,
            self.local_path.display(),
            self.trunk_branch.as_deref().unwrap_or("")
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSlotSummary {
    pub role: String,
    pub provider: String,
    pub assignment_role: String,
    pub profile: String,
    pub branch: String,
    pub dirty_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSetEntry {
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub workspace_id: String,
    pub set_name: String,
    pub layout_mode: String,
    pub pillar: Option<String>,
    pub root_path: PathBuf,
    pub live_sessions: usize,
    pub total_sessions: usize,
    pub lead_role: String,
    pub agents: Vec<AgentSlotSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleStatusSummary {
    pub role: String,
    pub provider: String,
    pub state: String,
    pub summary: String,
    pub commits: Vec<String>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinationTaskEntry {
    pub task_id: String,
    pub workspace_id: String,
    pub stage: String,
    pub status: String,
    pub seam: String,
    pub lead: String,
    pub objective: String,
    pub updated_at: String,
    pub roles: Vec<RoleStatusSummary>,
}

impl CoordinationTaskEntry {
    pub fn search_blob(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.task_id, self.status, self.stage, self.seam, self.lead, self.objective
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoNodeKind {
    Repository(usize),
    WorktreeSet(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoListNode {
    pub kind: RepoNodeKind,
    pub display_label: String,
    pub search_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchField {
    Mode,
    LeadProvider,
    ReviewerProvider,
    VerifierProvider,
    OrchestratorProvider,
    Model,
    Effort,
    Profile,
    Continuity,
}

impl LaunchField {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mode => "1. Launch Mode",
            Self::LeadProvider => "2. Lead Provider",
            Self::ReviewerProvider => "   Reviewer Slot",
            Self::VerifierProvider => "   Verifier Slot",
            Self::OrchestratorProvider => "   Orchestrator",
            Self::Model => "3. Model",
            Self::Effort => "   Reasoning Effort",
            Self::Profile => "4. Permission Profile",
            Self::Continuity => "5. Session Continuity",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuityChoice {
    Fresh,
    ContinueLatest,
    SavedSession(Box<SessionRecord>),
}

impl ContinuityChoice {
    pub fn display_label(&self) -> String {
        match self {
            Self::Fresh => "Fresh session (clean start)".to_string(),
            Self::ContinueLatest => "Continue latest (--continue)".to_string(),
            Self::SavedSession(rec) => {
                let prov = rec.provider.to_ascii_uppercase();
                let short = rec.short_sid();
                format!(
                    "[{prov}] sid:{short}  {}  \"{}\"",
                    rec.updated_at, rec.title
                )
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct LaunchModalState {
    pub repo_path: PathBuf,
    pub repo_name: String,
    pub pillar: Option<String>,
    pub slice: Option<String>,
    pub set_name: Option<String>,
    pub workspace_id: String,
    pub branch: String,
    pub worktree_path: PathBuf,
    pub seam: String,
    pub cleanliness_badge: String,
    pub dirty_count: usize,
    pub has_live_panel: bool,
    pub live_session_count: usize,
    pub mode_options: Vec<LaunchModeOption>,
    pub mode_idx: usize,
    pub lead_provider_idx: usize,
    pub reviewer_provider_idx: usize,
    pub verifier_provider_idx: usize,
    pub orchestrator_provider_idx: usize,
    pub model_idx: usize,
    pub effort_idx: usize,
    pub profile_idx: usize,
    pub continuity_options: Vec<ContinuityChoice>,
    pub continuity_idx: usize,
    pub focused_field_pos: usize,
    pub detached: bool,
}

impl Default for LaunchModalState {
    fn default() -> Self {
        Self {
            repo_path: PathBuf::from("."),
            repo_name: "workspace".to_string(),
            pillar: None,
            slice: None,
            set_name: Some("default".to_string()),
            workspace_id: "default:default".to_string(),
            branch: "HEAD".to_string(),
            worktree_path: PathBuf::from("."),
            seam: "general".to_string(),
            cleanliness_badge: "CLEAN".to_string(),
            dirty_count: 0,
            has_live_panel: false,
            live_session_count: 0,
            mode_options: vec![
                LaunchModeOption::Solo,
                LaunchModeOption::Pair,
                LaunchModeOption::Grid,
                LaunchModeOption::ResumeSession,
            ],
            mode_idx: 0,
            lead_provider_idx: 0,
            reviewer_provider_idx: 1,
            verifier_provider_idx: 2,
            orchestrator_provider_idx: 0,
            model_idx: 0,
            effort_idx: 3,
            profile_idx: 0,
            continuity_options: vec![ContinuityChoice::Fresh, ContinuityChoice::ContinueLatest],
            continuity_idx: 0,
            focused_field_pos: 0,
            detached: false,
        }
    }
}

impl LaunchModalState {
    pub fn selected_mode(&self) -> LaunchModeOption {
        self.mode_options
            .get(self.mode_idx)
            .copied()
            .unwrap_or(LaunchModeOption::Solo)
    }

    pub fn visible_fields(&self) -> Vec<LaunchField> {
        match self.selected_mode() {
            LaunchModeOption::AttachLive => vec![LaunchField::Mode],
            LaunchModeOption::Solo | LaunchModeOption::ResumeSession => vec![
                LaunchField::Mode,
                LaunchField::LeadProvider,
                LaunchField::Model,
                LaunchField::Effort,
                LaunchField::Profile,
                LaunchField::Continuity,
            ],
            LaunchModeOption::Pair => vec![
                LaunchField::Mode,
                LaunchField::LeadProvider,
                LaunchField::ReviewerProvider,
                LaunchField::Model,
                LaunchField::Effort,
                LaunchField::Profile,
                LaunchField::Continuity,
            ],
            LaunchModeOption::Grid => vec![
                LaunchField::Mode,
                LaunchField::LeadProvider,
                LaunchField::ReviewerProvider,
                LaunchField::VerifierProvider,
                LaunchField::OrchestratorProvider,
                LaunchField::Model,
                LaunchField::Effort,
                LaunchField::Profile,
                LaunchField::Continuity,
            ],
        }
    }

    pub fn focused_field(&self) -> LaunchField {
        let fields = self.visible_fields();
        fields
            .get(self.focused_field_pos.min(fields.len().saturating_sub(1)))
            .copied()
            .unwrap_or(LaunchField::Mode)
    }

    pub fn clamp_focus(&mut self) {
        let len = self.visible_fields().len();
        if len == 0 {
            self.focused_field_pos = 0;
        } else if self.focused_field_pos >= len {
            self.focused_field_pos = len - 1;
        }
    }

    pub fn lead_provider<'a>(&self, providers: &'a [ProviderSpec]) -> Option<&'a ProviderSpec> {
        if providers.is_empty() {
            None
        } else {
            providers.get(self.lead_provider_idx % providers.len())
        }
    }

    pub fn model_choices(&self, providers: &[ProviderSpec]) -> Vec<String> {
        let Some(prov) = self.lead_provider(providers) else {
            return vec!["default".to_string()];
        };
        let mut out: Vec<String> = prov.models.iter().map(|m| m.id.clone()).collect();
        if !prov.default_model.is_empty() && !out.contains(&prov.default_model) {
            out.insert(0, prov.default_model.clone());
        }
        if out.is_empty() {
            out.push("default".to_string());
        }
        out
    }

    pub fn selected_model(&self, providers: &[ProviderSpec]) -> String {
        let choices = self.model_choices(providers);
        choices
            .get(self.model_idx % choices.len())
            .cloned()
            .unwrap_or_else(|| "default".to_string())
    }

    pub fn effort_choices(&self, providers: &[ProviderSpec]) -> Vec<String> {
        let model = self.selected_model(providers);
        if let Some(prov) = self.lead_provider(providers) {
            prov.efforts_for_model(&model)
        } else {
            vec!["default".to_string()]
        }
    }

    pub fn selected_effort(&self, providers: &[ProviderSpec]) -> String {
        let choices = self.effort_choices(providers);
        choices
            .get(self.effort_idx % choices.len())
            .cloned()
            .unwrap_or_else(|| "default".to_string())
    }

    pub fn selected_profile(&self) -> &'static str {
        PERMISSION_PROFILES[self.profile_idx % PERMISSION_PROFILES.len()]
    }

    pub fn selected_continuity(&self) -> &ContinuityChoice {
        self.continuity_options
            .get(self.continuity_idx % self.continuity_options.len().max(1))
            .unwrap_or(&ContinuityChoice::Fresh)
    }

    pub fn sync_model_effort_for_provider(
        &mut self,
        providers: &[ProviderSpec],
        prefs: &TuiPrefs,
    ) {
        let Some(prov) = self.lead_provider(providers).cloned() else {
            self.model_idx = 0;
            self.effort_idx = 0;
            return;
        };
        let desired_model = prefs
            .model_by_provider
            .get(&prov.id)
            .cloned()
            .unwrap_or_else(|| prov.default_model.clone());
        let models = self.model_choices(providers);
        self.model_idx = models
            .iter()
            .position(|m| *m == desired_model)
            .unwrap_or(0);

        let desired_effort = prefs
            .effort_by_provider
            .get(&prov.id)
            .cloned()
            .unwrap_or_else(|| prov.default_effort.clone());
        let efforts = self.effort_choices(providers);
        self.effort_idx = efforts
            .iter()
            .position(|e| *e == desired_effort)
            .unwrap_or(0);
    }

    pub fn build_launch_spec(&self, providers: &[ProviderSpec]) -> WorkspaceLaunchSpec {
        let mode = self.selected_mode();
        if mode == LaunchModeOption::AttachLive {
            return WorkspaceLaunchSpec {
                repo_path: self.repo_path.clone(),
                pillar: self.pillar.clone(),
                slice: self.slice.clone(),
                set_name: if self.pillar.is_none() {
                    self.set_name.clone()
                } else {
                    None
                },
                attach_live_only: true,
                mode: "solo".to_string(),
                providers: Vec::new(),
                orchestrator_provider: None,
                model: None,
                effort: None,
                profile: None,
                resume_session: None,
                continue_latest: false,
                attach: !self.detached,
                direct_tmux_session: None,
            };
        }

        let prov_at = |idx: usize| -> String {
            if providers.is_empty() {
                "agy".to_string()
            } else {
                providers[idx % providers.len()].id.clone()
            }
        };

        let mut lead_prov = prov_at(self.lead_provider_idx);
        let mut resume_session = None;
        let mut continue_latest = false;

        match self.selected_continuity() {
            ContinuityChoice::Fresh => {
                if mode == LaunchModeOption::ResumeSession {
                    // Fallback to --continue if ResumeSession mode has no specific saved session
                    continue_latest = true;
                }
            }
            ContinuityChoice::ContinueLatest => {
                continue_latest = true;
            }
            ContinuityChoice::SavedSession(rec) => {
                lead_prov = rec.provider.clone();
                resume_session = Some(rec.session_id.clone());
            }
        }

        let slot_providers = match mode {
            LaunchModeOption::Solo | LaunchModeOption::ResumeSession | LaunchModeOption::AttachLive => {
                vec![lead_prov]
            }
            LaunchModeOption::Pair => {
                vec![lead_prov, prov_at(self.reviewer_provider_idx)]
            }
            LaunchModeOption::Grid => {
                vec![
                    lead_prov,
                    prov_at(self.reviewer_provider_idx),
                    prov_at(self.verifier_provider_idx),
                ]
            }
        };

        let orchestrator_provider = if mode == LaunchModeOption::Grid {
            Some(prov_at(self.orchestrator_provider_idx))
        } else {
            None
        };

        let selected_model = self.selected_model(providers);
        let selected_effort = self.selected_effort(providers);

        WorkspaceLaunchSpec {
            repo_path: self.repo_path.clone(),
            pillar: self.pillar.clone(),
            slice: self.slice.clone(),
            set_name: if self.pillar.is_none() {
                self.set_name.clone()
            } else {
                None
            },
            attach_live_only: false,
            mode: mode.cli_mode().to_string(),
            providers: slot_providers,
            orchestrator_provider,
            model: (selected_model != "default").then_some(selected_model),
            effort: (selected_effort != "default").then_some(selected_effort),
            profile: Some(self.selected_profile().to_string()),
            resume_session,
            continue_latest,
            attach: !self.detached,
            direct_tmux_session: None,
        }
    }

    pub fn build_command_preview(&self, providers: &[ProviderSpec]) -> String {
        self.build_launch_spec(providers).command_preview()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConfirmKillState {
    pub tmux_session: String,
    pub provider: String,
    pub session_id: String,
    pub target_label: String,
}

#[derive(Debug, Clone)]
pub struct VerifierState {
    pub active_run_id: Option<u64>,
    pub next_run_id: u64,
    pub pillar: Option<String>,
    pub stage: Option<VerifierStage>,
    pub log_lines: Vec<String>,
    pub last_summary: Option<VerifierRunSummary>,
}

impl Default for VerifierState {
    fn default() -> Self {
        Self {
            active_run_id: None,
            next_run_id: 1,
            pillar: None,
            stage: None,
            log_lines: Vec::new(),
            last_summary: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ComposerState {
    pub textarea: TextArea<'static>,
    pub template_idx: usize,
    pub difficulty_idx: usize,
    pub target_repo: PathBuf,
    pub target_pillar: Option<String>,
    pub target_workspace_id: String,
    pub target_lead: String,
    pub target_seam: String,
    pub dispatching: bool,
}

impl Default for ComposerState {
    fn default() -> Self {
        let mut textarea = TextArea::default();
        textarea.set_placeholder_text(
            "Enter task objective for lead worker (multi-line supported; Ctrl+S dispatches)...",
        );
        Self {
            textarea,
            template_idx: 0,
            difficulty_idx: 1,
            target_repo: PathBuf::from("."),
            target_pillar: None,
            target_workspace_id: String::new(),
            target_lead: "agy".to_string(),
            target_seam: "general".to_string(),
            dispatching: false,
        }
    }
}

impl ComposerState {
    pub fn template(&self) -> &'static str {
        DISPATCH_TEMPLATES[self.template_idx % DISPATCH_TEMPLATES.len()]
    }

    pub fn difficulty(&self) -> &'static str {
        DISPATCH_DIFFICULTIES[self.difficulty_idx % DISPATCH_DIFFICULTIES.len()]
    }

    pub fn objective_text(&self) -> String {
        self.textarea.lines().join("\n").trim().to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FeaturePillarSliceSummary {
    pub name: String,
    pub branch: String,
    pub slice_path: String,
    pub brief_path: String,
    pub allowed_paths: Vec<String>,
    pub head_commit: String,
    pub commit_count: usize,
    pub dirty_count: usize,
    pub slice_exists: bool,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FeatureWorkflowEntry {
    pub slug: String,
    pub repo_name: String,
    pub repo_path: PathBuf,
    pub status: String,
    pub base_commit: String,
    pub objective: String,
    pub pillars: Vec<FeaturePillarSliceSummary>,
    pub landed_commit: Option<String>,
    pub landed_branch: Option<String>,
    pub union_passed: Option<bool>,
    pub feature_dir: PathBuf,
}

impl FeatureWorkflowEntry {
    pub fn search_blob(&self) -> String {
        let names = self
            .pillars
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "{} {} {} {} {}",
            self.slug, self.status, self.repo_name, self.objective, names
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureModalState {
    pub repo_path: PathBuf,
    pub slug: String,
    pub objective: String,
    pub available: Vec<String>,
    pub selected: Vec<bool>,
    pub pillar_cursor: usize,
    pub pillar_csv: String,
    pub focus: usize,
    pub error: String,
}

impl Default for FeatureModalState {
    fn default() -> Self {
        Self {
            repo_path: PathBuf::from("."),
            slug: String::new(),
            objective: String::new(),
            available: Vec::new(),
            selected: Vec::new(),
            pillar_cursor: 0,
            pillar_csv: String::new(),
            focus: 0,
            error: String::new(),
        }
    }
}

impl FeatureModalState {
    pub fn selected_pillars(&self) -> Vec<String> {
        self.available
            .iter()
            .zip(self.selected.iter())
            .filter(|(_, on)| **on)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn rewrite_csv(&mut self) {
        self.pillar_csv = self.selected_pillars().join(",");
    }

    pub fn apply_csv(&mut self) {
        let wanted: Vec<String> = self
            .pillar_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        for (idx, name) in self.available.iter().enumerate() {
            if idx < self.selected.len() {
                self.selected[idx] = wanted.iter().any(|w| w == &name.to_ascii_lowercase());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceSnapshot {
    pub repositories: Vec<RepoEntry>,
    pub pillars: Vec<PillarEntry>,
    pub features: Vec<FeatureWorkflowEntry>,
    pub worktree_sets: Vec<WorktreeSetEntry>,
    pub tasks: Vec<CoordinationTaskEntry>,
    pub sessions: Vec<SessionRecord>,
    pub providers: Vec<ProviderSpec>,
    pub tui_prefs: TuiPrefs,
    pub live_panel_by_wid: HashMap<String, String>,
    pub snapshots_by_workspace: BTreeMap<String, String>,
    pub verifier_script: PathBuf,
    pub repo_config_path: Option<PathBuf>,
    pub saved_theme: Option<String>,
    pub default_lead_role: String,
}

pub struct AppState {
    pub explicit_repo: Option<PathBuf>,
    pub explicit_pillar: Option<String>,
    pub repositories: Vec<RepoEntry>,
    pub pillars: Vec<PillarEntry>,
    pub features: Vec<FeatureWorkflowEntry>,
    pub worktree_sets: Vec<WorktreeSetEntry>,
    pub sessions: Vec<SessionRecord>,
    pub providers: Vec<ProviderSpec>,
    pub tui_prefs: TuiPrefs,
    pub live_panel_by_wid: HashMap<String, String>,
    pub repo_nodes: Vec<RepoListNode>,
    pub sessions_global_scope: bool,
    pub tab_queries: [String; 5],
    pub filter_query: String,
    pub filtered_pillars: Vec<ScoredMatch>,
    pub pillar_selected_pos: usize,
    pub filtered_repos: Vec<ScoredMatch>,
    pub repo_selected_pos: usize,
    pub scoped_session_indices: Vec<usize>,
    pub filtered_sessions: Vec<ScoredMatch>,
    pub session_selected_pos: usize,
    pub filtered_tasks: Vec<ScoredMatch>,
    pub task_selected_pos: usize,
    pub filtered_features: Vec<ScoredMatch>,
    pub feature_selected_pos: usize,
    pub feature_modal: FeatureModalState,
    pub active_tab: DetailTab,
    pub detail_scroll: u16,
    pub mode: InputMode,
    pub previous_non_help_mode: InputMode,
    pub launch_modal: LaunchModalState,
    pub confirm_kill: ConfirmKillState,
    pub tasks: Vec<CoordinationTaskEntry>,
    pub snapshots_by_workspace: BTreeMap<String, String>,
    pub verifier: VerifierState,
    pub verifier_script: PathBuf,
    pub repo_config_path: Option<PathBuf>,
    pub default_lead_role: String,
    pub composer: ComposerState,
    pub theme_index: usize,
    pub theme_pre_picker_index: usize,
    pub theme_query: String,
    pub filtered_themes: Vec<ScoredMatch>,
    pub theme_selected_pos: usize,
    pub help_scroll: u16,
    pub terminal_size: (u16, u16),
    pub tick_count: u64,
    pub status_banner: String,
    pub should_quit: bool,
    pub matcher: Matcher,
}

impl AppState {
    pub fn new(explicit_repo: Option<PathBuf>, explicit_pillar: Option<String>) -> Self {
        let mut matcher = Matcher::new(MatcherConfig::DEFAULT);
        let default_repo_path = explicit_repo
            .clone()
            .unwrap_or_else(|| PathBuf::from("."));
        let repo_name = default_repo_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("workspace")
            .to_string();
        let repo_id = "local:default".to_string();

        let repositories = vec![RepoEntry {
            id: repo_id.clone(),
            name: repo_name.clone(),
            local_path: default_repo_path.clone(),
            branch: "HEAD".to_string(),
            dirty_count: 0,
            worktree_count: 1,
            agent_set_count: 0,
            trunk_branch: None,
        }];
        let pillars = default_hydrogen_pillars(&repo_id, &repo_name, &default_repo_path);
        let providers = builtin_provider_catalog();
        let filtered_themes = rank_themes("", &mut matcher);
        let theme_idx = default_theme_index();

        let mut state = Self {
            explicit_repo,
            explicit_pillar: explicit_pillar.clone(),
            repositories,
            pillars,
            features: Vec::new(),
            worktree_sets: Vec::new(),
            sessions: Vec::new(),
            providers,
            tui_prefs: TuiPrefs::default(),
            live_panel_by_wid: HashMap::new(),
            repo_nodes: Vec::new(),
            sessions_global_scope: false,
            tab_queries: [
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ],
            filter_query: String::new(),
            filtered_pillars: Vec::new(),
            pillar_selected_pos: 0,
            filtered_repos: Vec::new(),
            repo_selected_pos: 0,
            scoped_session_indices: Vec::new(),
            filtered_sessions: Vec::new(),
            session_selected_pos: 0,
            filtered_tasks: Vec::new(),
            task_selected_pos: 0,
            filtered_features: Vec::new(),
            feature_selected_pos: 0,
            feature_modal: FeatureModalState::default(),
            active_tab: DetailTab::Pillars,
            detail_scroll: 0,
            mode: InputMode::Normal,
            previous_non_help_mode: InputMode::Normal,
            launch_modal: LaunchModalState::default(),
            confirm_kill: ConfirmKillState::default(),
            tasks: Vec::new(),
            snapshots_by_workspace: BTreeMap::new(),
            verifier: VerifierState::default(),
            verifier_script: PathBuf::from("examples/verifiers/hydrogen_pillar_verifier.py"),
            repo_config_path: None,
            default_lead_role: "agy".to_string(),
            composer: ComposerState::default(),
            theme_index: theme_idx,
            theme_pre_picker_index: theme_idx,
            theme_query: String::new(),
            filtered_themes,
            theme_selected_pos: theme_idx,
            help_scroll: 0,
            terminal_size: (120, 40),
            tick_count: 0,
            status_banner:
                "Ready. Press Enter to configure launch, / to filter, ? for keymap help."
                    .to_string(),
            should_quit: false,
            matcher,
        };
        state.rebuild_all_views();
        if let Some(ref p_name) = explicit_pillar {
            state.select_pillar_by_name(p_name);
        }
        state
    }

    pub fn theme(&self) -> &'static ThemePalette {
        &THEMES[self.theme_index % THEMES.len()]
    }

    pub fn semantic_theme(&self) -> Theme {
        self.theme().semantic()
    }

    pub fn total_live_sessions(&self) -> usize {
        let from_records = self
            .sessions
            .iter()
            .filter(|s| s.state == SessionLiveness::Live)
            .count();
        let from_pillars: usize = self.pillars.iter().map(|p| p.live_sessions).sum();
        from_records.max(from_pillars)
    }

    pub fn rebuild_all_views(&mut self) {
        self.rebuild_repo_nodes();
        self.recompute_pillars_filter();
        self.recompute_repos_filter();
        self.recompute_sessions_filter();
        self.recompute_tasks_filter();
        self.recompute_features_filter();
    }

    pub fn switch_tab(&mut self, next_tab: DetailTab) {
        self.tab_queries[self.active_tab.index()] = self.filter_query.clone();
        self.active_tab = next_tab;
        self.filter_query = self.tab_queries[next_tab.index()].clone();
        self.detail_scroll = 0;
        self.recompute_active_tab_filter();
    }

    pub fn recompute_active_tab_filter(&mut self) {
        self.tab_queries[self.active_tab.index()] = self.filter_query.clone();
        match self.active_tab {
            DetailTab::Pillars => self.recompute_pillars_filter(),
            DetailTab::Repos => self.recompute_repos_filter(),
            DetailTab::Sessions => self.recompute_sessions_filter(),
            DetailTab::Tasks => self.recompute_tasks_filter(),
            DetailTab::Features => self.recompute_features_filter(),
        }
    }

    pub fn recompute_pillars_filter(&mut self) {
        let q = &self.tab_queries[DetailTab::Pillars.index()];
        let blobs: Vec<String> = self.pillars.iter().map(PillarEntry::search_blob).collect();
        self.filtered_pillars = rank_candidates(q, &blobs, &mut self.matcher);
        if self.filtered_pillars.is_empty() {
            self.pillar_selected_pos = 0;
        } else if self.pillar_selected_pos >= self.filtered_pillars.len() {
            self.pillar_selected_pos = self.filtered_pillars.len() - 1;
        }
    }

    fn rebuild_repo_nodes(&mut self) {
        let mut nodes = Vec::new();
        for (r_idx, repo) in self.repositories.iter().enumerate() {
            let label = format!(
                "{}  [{} | {}]",
                repo.name,
                repo.branch,
                repo.cleanliness_badge()
            );
            nodes.push(RepoListNode {
                kind: RepoNodeKind::Repository(r_idx),
                display_label: label,
                search_text: repo.search_blob(),
            });
            for (ws_idx, ws) in self.worktree_sets.iter().enumerate() {
                if ws.repo_id == repo.id {
                    let label = format!(
                        "  `- set:{}  [{}/{} live · {}]",
                        ws.set_name, ws.live_sessions, ws.total_sessions, ws.layout_mode
                    );
                    let search = format!(
                        "set {} {} {} {}",
                        ws.set_name, ws.workspace_id, ws.layout_mode, ws.repo_name
                    );
                    nodes.push(RepoListNode {
                        kind: RepoNodeKind::WorktreeSet(ws_idx),
                        display_label: label,
                        search_text: search,
                    });
                }
            }
        }
        self.repo_nodes = nodes;
    }

    pub fn recompute_repos_filter(&mut self) {
        let q = &self.tab_queries[DetailTab::Repos.index()];
        let blobs: Vec<&str> = self
            .repo_nodes
            .iter()
            .map(|n| n.search_text.as_str())
            .collect();
        self.filtered_repos = rank_candidates(q, &blobs, &mut self.matcher);
        if self.filtered_repos.is_empty() {
            self.repo_selected_pos = 0;
        } else if self.repo_selected_pos >= self.filtered_repos.len() {
            self.repo_selected_pos = self.filtered_repos.len() - 1;
        }
    }

    pub fn recompute_sessions_filter(&mut self) {
        let q = &self.tab_queries[DetailTab::Sessions.index()];
        self.scoped_session_indices = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                self.sessions_global_scope
                    || s.matches_workspace_scope(&self.repositories, &self.pillars)
            })
            .map(|(i, _)| i)
            .collect();

        let blobs: Vec<String> = self
            .scoped_session_indices
            .iter()
            .map(|&idx| self.sessions[idx].search_blob())
            .collect();
        self.filtered_sessions = rank_candidates(q, &blobs, &mut self.matcher);
        if self.filtered_sessions.is_empty() {
            self.session_selected_pos = 0;
        } else if self.session_selected_pos >= self.filtered_sessions.len() {
            self.session_selected_pos = self.filtered_sessions.len() - 1;
        }
    }

    pub fn recompute_tasks_filter(&mut self) {
        let q = &self.tab_queries[DetailTab::Tasks.index()];
        let blobs: Vec<String> = self
            .tasks
            .iter()
            .map(CoordinationTaskEntry::search_blob)
            .collect();
        self.filtered_tasks = rank_candidates(q, &blobs, &mut self.matcher);
        if self.filtered_tasks.is_empty() {
            self.task_selected_pos = 0;
        } else if self.task_selected_pos >= self.filtered_tasks.len() {
            self.task_selected_pos = self.filtered_tasks.len() - 1;
        }
    }

    pub fn recompute_features_filter(&mut self) {
        let q = &self.tab_queries[DetailTab::Features.index()];
        let blobs: Vec<String> = self.features.iter().map(FeatureWorkflowEntry::search_blob).collect();
        self.filtered_features = rank_candidates(q, &blobs, &mut self.matcher);
        if self.filtered_features.is_empty() {
            self.feature_selected_pos = 0;
        } else if self.feature_selected_pos >= self.filtered_features.len() {
            self.feature_selected_pos = self.filtered_features.len() - 1;
        }
    }

    pub fn recompute_theme_filter(&mut self) {
        self.filtered_themes = rank_themes(&self.theme_query, &mut self.matcher);
        if self.filtered_themes.is_empty() {
            self.theme_selected_pos = 0;
        } else if self.theme_selected_pos >= self.filtered_themes.len() {
            self.theme_selected_pos = self.filtered_themes.len() - 1;
        }
    }

    pub fn active_list_len(&self) -> usize {
        match self.active_tab {
            DetailTab::Pillars => self.filtered_pillars.len(),
            DetailTab::Repos => self.filtered_repos.len(),
            DetailTab::Sessions => self.filtered_sessions.len(),
            DetailTab::Tasks => self.filtered_tasks.len(),
            DetailTab::Features => self.filtered_features.len(),
        }
    }

    pub fn active_selected_pos(&self) -> usize {
        match self.active_tab {
            DetailTab::Pillars => self.pillar_selected_pos,
            DetailTab::Repos => self.repo_selected_pos,
            DetailTab::Sessions => self.session_selected_pos,
            DetailTab::Tasks => self.task_selected_pos,
            DetailTab::Features => self.feature_selected_pos,
        }
    }

    pub fn set_active_selected_pos(&mut self, pos: usize) {
        let len = self.active_list_len();
        let clamped = if len == 0 { 0 } else { pos.min(len - 1) };
        match self.active_tab {
            DetailTab::Pillars => self.pillar_selected_pos = clamped,
            DetailTab::Repos => self.repo_selected_pos = clamped,
            DetailTab::Sessions => self.session_selected_pos = clamped,
            DetailTab::Tasks => self.task_selected_pos = clamped,
            DetailTab::Features => self.feature_selected_pos = clamped,
        }
    }

    pub fn select_pillar_by_name(&mut self, name: &str) -> bool {
        let normalized = name
            .trim()
            .strip_prefix("pillar/")
            .or_else(|| name.trim().strip_prefix("pillar-"))
            .unwrap_or(name.trim());
        for (pos, m) in self.filtered_pillars.iter().enumerate() {
            if self.pillars[m.index].name.eq_ignore_ascii_case(normalized) {
                self.pillar_selected_pos = pos;
                return true;
            }
        }
        false
    }

    pub fn selected_feature(&self) -> Option<&FeatureWorkflowEntry> {
        let matched = self.filtered_features.get(self.feature_selected_pos)?;
        self.features.get(matched.index)
    }

    pub fn select_feature_by_slug(&mut self, slug: &str) -> bool {
        for (pos, matched) in self.filtered_features.iter().enumerate() {
            if self.features.get(matched.index).is_some_and(|f| f.slug == slug) {
                self.feature_selected_pos = pos;
                return true;
            }
        }
        false
    }

    pub fn selected_pillar(&self) -> Option<&PillarEntry> {
        let m = self.filtered_pillars.get(self.pillar_selected_pos)?;
        self.pillars.get(m.index)
    }

    pub fn selected_repo_node(&self) -> Option<&RepoListNode> {
        let m = self.filtered_repos.get(self.repo_selected_pos)?;
        self.repo_nodes.get(m.index)
    }

    pub fn selected_repo(&self) -> Option<&RepoEntry> {
        if self.active_tab == DetailTab::Repos {
            if let Some(node) = self.selected_repo_node() {
                match node.kind {
                    RepoNodeKind::Repository(idx) => return self.repositories.get(idx),
                    RepoNodeKind::WorktreeSet(ws_idx) => {
                        if let Some(ws) = self.worktree_sets.get(ws_idx) {
                            return self.repositories.iter().find(|r| r.id == ws.repo_id);
                        }
                    }
                }
            }
        }
        if let Some(p) = self.selected_pillar() {
            if let Some(r) = self.repositories.iter().find(|r| r.id == p.repo_id) {
                return Some(r);
            }
        }
        self.repositories.first()
    }

    pub fn selected_worktree_set(&self) -> Option<&WorktreeSetEntry> {
        if self.active_tab == DetailTab::Repos {
            if let Some(RepoListNode {
                kind: RepoNodeKind::WorktreeSet(idx),
                ..
            }) = self.selected_repo_node()
            {
                return self.worktree_sets.get(*idx);
            }
        }
        if let Some(pillar) = self.selected_pillar() {
            return self
                .worktree_sets
                .iter()
                .find(|ws| ws.workspace_id == pillar.workspace_id);
        }
        None
    }

    pub fn selected_session(&self) -> Option<&SessionRecord> {
        if self.active_tab == DetailTab::Sessions {
            let m = self.filtered_sessions.get(self.session_selected_pos)?;
            let &raw_idx = self.scoped_session_indices.get(m.index)?;
            return self.sessions.get(raw_idx);
        }
        if let Some(pillar) = self.selected_pillar() {
            return self.sessions_for_pillar(pillar).into_iter().next();
        }
        None
    }

    pub fn selected_task(&self) -> Option<&CoordinationTaskEntry> {
        let m = self.filtered_tasks.get(self.task_selected_pos)?;
        self.tasks.get(m.index)
    }

    pub fn sessions_for_pillar<'a>(&'a self, pillar: &PillarEntry) -> Vec<&'a SessionRecord> {
        self.sessions
            .iter()
            .filter(|s| {
                s.workspace_id.as_deref() == Some(pillar.workspace_id.as_str())
                    || crate::sessions::paths_equal_normalized(&s.directory, &pillar.checkout_path)
            })
            .collect()
    }

    pub fn sessions_for_directory(&self, dir: &Path, alt: Option<&Path>) -> Vec<SessionRecord> {
        self.sessions
            .iter()
            .filter(|s| s.has_provider_sid && s.matches_target_directory(dir, alt))
            .cloned()
            .collect()
    }

    pub fn selected_workspace_id(&self) -> Option<&str> {
        if let Some(ws) = self.selected_worktree_set() {
            return Some(ws.workspace_id.as_str());
        }
        if let Some(p) = self.selected_pillar() {
            return Some(p.workspace_id.as_str());
        }
        None
    }

    pub fn tasks_for_selection(&self) -> Vec<&CoordinationTaskEntry> {
        if let Some(wid) = self.selected_workspace_id() {
            let scoped: Vec<&CoordinationTaskEntry> = self
                .tasks
                .iter()
                .filter(|t| t.workspace_id == wid)
                .collect();
            if !scoped.is_empty() {
                return scoped;
            }
        }
        self.tasks.iter().collect()
    }

    pub fn orchestrator_snapshot_for_selection(&self) -> Option<&str> {
        if let Some(wid) = self.selected_workspace_id() {
            if let Some(text) = self.snapshots_by_workspace.get(wid) {
                return Some(text.as_str());
            }
        }
        self.snapshots_by_workspace
            .values()
            .next()
            .map(|s| s.as_str())
    }

    pub fn populate_launch_modal(&mut self, detached: bool, preselect_session: Option<SessionRecord>) {
        // Determine target based on active_tab & selection
        let mut repo_path = PathBuf::from(".");
        let mut repo_name = "workspace".to_string();
        let mut pillar: Option<String> = None;
        let mut set_name: Option<String> = None;
        let mut workspace_id = "default:default".to_string();
        let mut branch = "HEAD".to_string();
        let mut worktree_path = PathBuf::from(".");
        let mut seam = "general".to_string();
        let mut cleanliness_badge = "CLEAN".to_string();
        let mut dirty_count = 0usize;
        let mut live_session_count = 0usize;
        let mut slice: Option<String> = None;

        if self.active_tab == DetailTab::Repos {
            if let Some(node) = self.selected_repo_node().cloned() {
                match node.kind {
                    RepoNodeKind::Repository(idx) => {
                        if let Some(r) = self.repositories.get(idx) {
                            repo_path = r.local_path.clone();
                            repo_name = r.name.clone();
                            set_name = Some("default".to_string());
                            workspace_id = format!("{}:default", r.id.trim_start_matches("local:"));
                            branch = r.branch.clone();
                            worktree_path = r.local_path.clone();
                            seam = "repository".to_string();
                            cleanliness_badge = r.cleanliness_badge();
                            dirty_count = r.dirty_count;
                        }
                    }
                    RepoNodeKind::WorktreeSet(ws_idx) => {
                        if let Some(ws) = self.worktree_sets.get(ws_idx) {
                            repo_path = ws.repo_path.clone();
                            repo_name = ws.repo_name.clone();
                            pillar = ws.pillar.clone();
                            if pillar.is_none() {
                                set_name = Some(ws.set_name.clone());
                            }
                            workspace_id = ws.workspace_id.clone();
                            branch = ws
                                .agents
                                .first()
                                .map(|a| a.branch.clone())
                                .unwrap_or_else(|| "HEAD".to_string());
                            worktree_path = ws.root_path.clone();
                            seam = ws.pillar.clone().unwrap_or_else(|| ws.set_name.clone());
                            cleanliness_badge = "SET".to_string();
                            live_session_count = ws.live_sessions;
                        }
                    }
                }
            }
        } else if self.active_tab == DetailTab::Features {
            if let Some(feature) = self.selected_feature() {
                repo_path = feature.repo_path.clone();
                repo_name = feature.repo_name.clone();
                slice = Some(feature.slug.clone());
                let meta = feature
                    .pillars
                    .iter()
                    .find(|p| p.slice_exists)
                    .or_else(|| feature.pillars.first());
                if let Some(meta) = meta {
                    pillar = Some(meta.name.clone());
                    set_name = None;
                    branch = if meta.branch.is_empty() {
                        format!("slice/{}/{}", meta.name, feature.slug)
                    } else {
                        meta.branch.clone()
                    };
                    worktree_path = if meta.slice_path.is_empty() {
                        repo_path.clone()
                    } else {
                        PathBuf::from(&meta.slice_path)
                    };
                    seam = meta.name.clone();
                    dirty_count = meta.dirty_count;
                    cleanliness_badge = if meta.dirty_count == 0 {
                        "CLEAN".to_string()
                    } else {
                        "DIRTY".to_string()
                    };
                }
            }
        } else if let Some(ref sess) = preselect_session {
            // Pre-populate from a session record (e.g. pressing `o` on Sessions tab)
            if let Some(p) = self
                .pillars
                .iter()
                .find(|p| crate::sessions::paths_match_or_nested(&sess.directory, &p.checkout_path))
            {
                repo_path = p.repo_path.clone();
                repo_name = p.repo_name.clone();
                pillar = Some(p.name.clone());
                workspace_id = p.workspace_id.clone();
                branch = p.branch.clone();
                worktree_path = p.checkout_path.clone();
                seam = p.name.clone();
                cleanliness_badge = p.cleanliness_badge();
                dirty_count = p.dirty_count;
                live_session_count = p.live_sessions;
            } else if let Some(r) = self
                .repositories
                .iter()
                .find(|r| crate::sessions::paths_match_or_nested(&sess.directory, &r.local_path))
            {
                repo_path = r.local_path.clone();
                repo_name = r.name.clone();
                set_name = Some("default".to_string());
                workspace_id = format!("{}:default", r.id.trim_start_matches("local:"));
                branch = r.branch.clone();
                worktree_path = r.local_path.clone();
                seam = "repository".to_string();
                cleanliness_badge = r.cleanliness_badge();
                dirty_count = r.dirty_count;
            } else {
                repo_path = sess.directory.clone();
                repo_name = sess.target_label.clone();
                set_name = Some("default".to_string());
                worktree_path = sess.directory.clone();
                branch = sess.branch.clone().unwrap_or_else(|| "HEAD".to_string());
            }
        } else if let Some(p) = self.selected_pillar().cloned() {
            repo_path = p.repo_path.clone();
            repo_name = p.repo_name.clone();
            pillar = Some(p.name.clone());
            workspace_id = p.workspace_id.clone();
            branch = p.branch.clone();
            worktree_path = p.checkout_path.clone();
            seam = p.name.clone();
            cleanliness_badge = p.cleanliness_badge();
            dirty_count = p.dirty_count;
            live_session_count = p.live_sessions;
        } else if let Some(r) = self.selected_repo().cloned() {
            repo_path = r.local_path.clone();
            repo_name = r.name.clone();
            set_name = Some("default".to_string());
            workspace_id = format!("{}:default", r.id.trim_start_matches("local:"));
            branch = r.branch.clone();
            worktree_path = r.local_path.clone();
            seam = "repository".to_string();
            cleanliness_badge = r.cleanliness_badge();
            dirty_count = r.dirty_count;
        }

        let has_live_panel = self.live_panel_by_wid.contains_key(&workspace_id)
            || live_session_count > 0;

        let mut mode_options = Vec::new();
        if has_live_panel && preselect_session.is_none() {
            mode_options.push(LaunchModeOption::AttachLive);
        }
        mode_options.extend([
            LaunchModeOption::Solo,
            LaunchModeOption::Pair,
            LaunchModeOption::Grid,
            LaunchModeOption::ResumeSession,
        ]);

        let default_lead_id = self
            .tui_prefs
            .last_provider
            .as_deref()
            .or_else(|| self.providers.first().map(|p| p.id.as_str()))
            .unwrap_or("agy");
        let lead_provider_idx = self
            .providers
            .iter()
            .position(|p| p.id == default_lead_id)
            .unwrap_or(0);
        let reviewer_provider_idx = if self.providers.len() > 1 {
            (lead_provider_idx + 1) % self.providers.len()
        } else {
            0
        };
        let verifier_provider_idx = if self.providers.len() > 2 {
            (lead_provider_idx + 2) % self.providers.len()
        } else {
            lead_provider_idx
        };

        let default_profile = if pillar.is_some() {
            "pillar-writer"
        } else {
            self.tui_prefs
                .last_profile
                .as_deref()
                .unwrap_or("trusted")
        };
        let profile_idx = PERMISSION_PROFILES
            .iter()
            .position(|&p| p == default_profile)
            .unwrap_or(0);

        let alt_dir = (worktree_path != repo_path).then_some(repo_path.as_path());
        let historical = self.sessions_for_directory(&worktree_path, alt_dir);
        let mut continuity_options = vec![ContinuityChoice::Fresh, ContinuityChoice::ContinueLatest];
        for rec in historical {
            continuity_options.push(ContinuityChoice::SavedSession(Box::new(rec)));
        }

        let mut modal = LaunchModalState {
            repo_path,
            repo_name,
            pillar,
            slice,
            set_name,
            workspace_id,
            branch,
            worktree_path,
            seam,
            cleanliness_badge,
            dirty_count,
            has_live_panel,
            live_session_count,
            mode_options,
            mode_idx: 0,
            lead_provider_idx,
            reviewer_provider_idx,
            verifier_provider_idx,
            orchestrator_provider_idx: lead_provider_idx,
            model_idx: 0,
            effort_idx: 0,
            profile_idx,
            continuity_options,
            continuity_idx: 0,
            focused_field_pos: 0,
            detached,
        };

        if let Some(sess) = preselect_session {
            if let Some(pos) = modal
                .mode_options
                .iter()
                .position(|&m| m == LaunchModeOption::ResumeSession)
            {
                modal.mode_idx = pos;
            }
            if let Some(p_idx) = self.providers.iter().position(|p| p.id == sess.provider) {
                modal.lead_provider_idx = p_idx;
            }
            if let Some(c_idx) = modal.continuity_options.iter().position(|c| match c {
                ContinuityChoice::SavedSession(r) => r.session_id == sess.session_id,
                _ => false,
            }) {
                modal.continuity_idx = c_idx;
            } else {
                modal
                    .continuity_options
                    .push(ContinuityChoice::SavedSession(Box::new(sess)));
                modal.continuity_idx = modal.continuity_options.len() - 1;
            }
        }

        modal.sync_model_effort_for_provider(&self.providers, &self.tui_prefs);
        self.launch_modal = modal;
    }

    pub fn apply_snapshot(&mut self, snapshot: WorkspaceSnapshot) {
        let first_load =
            self.repositories.len() == 1 && self.repositories[0].id == "local:default";
        let prev_pillar_name = self.selected_pillar().map(|p| p.name.clone());
        let prev_feature_slug = self.selected_feature().map(|f| f.slug.clone());

        if !snapshot.repositories.is_empty() {
            self.repositories = snapshot.repositories;
        }
        if !snapshot.pillars.is_empty() {
            self.pillars = snapshot.pillars;
        }
        self.features = snapshot.features;
        if !snapshot.providers.is_empty() {
            self.providers = snapshot.providers;
        }
        self.tui_prefs = snapshot.tui_prefs;
        self.live_panel_by_wid = snapshot.live_panel_by_wid;
        self.worktree_sets = snapshot.worktree_sets;
        self.tasks = snapshot.tasks;
        self.sessions = snapshot.sessions;
        self.snapshots_by_workspace = snapshot.snapshots_by_workspace;
        if !snapshot.verifier_script.as_os_str().is_empty() {
            self.verifier_script = snapshot.verifier_script;
        }
        self.repo_config_path = snapshot.repo_config_path;
        if !snapshot.default_lead_role.is_empty() {
            self.default_lead_role = snapshot.default_lead_role;
        }
        if let Some(saved_theme) = snapshot.saved_theme {
            if let Some(idx) = crate::theme::find_theme_index(&saved_theme) {
                self.theme_index = idx;
                self.theme_pre_picker_index = idx;
            }
        }

        self.rebuild_all_views();
        if first_load {
            if let Some(p_name) = self.explicit_pillar.clone() {
                self.select_pillar_by_name(&p_name);
            }
        } else if let Some(prev) = prev_pillar_name {
            self.select_pillar_by_name(&prev);
        }
        if let Some(slug) = prev_feature_slug {
            self.select_feature_by_slug(&slug);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make_default_pillar(
    repo_id: &str,
    repo_name: &str,
    repo_path: &Path,
    name: &str,
    label: &str,
    check_crates: &[&str],
    test_crates: &[&str],
    seam_paths: &[&str],
    mcp: Option<(&str, &str)>,
    python_env: Option<&str>,
) -> PillarEntry {
    let parent = repo_path.parent().unwrap_or(repo_path);
    let checkout_path = parent.join("pillars").join(name);
    let mcp_servers = mcp
        .map(|(m_name, m_path)| {
            vec![McpServerSpec {
                name: m_name.to_string(),
                path: m_path.to_string(),
            }]
        })
        .unwrap_or_default();

    PillarEntry {
        repo_id: repo_id.to_string(),
        repo_name: repo_name.to_string(),
        repo_path: repo_path.to_path_buf(),
        name: name.to_string(),
        label: label.to_string(),
        branch: format!("pillar/{name}"),
        checkout_path,
        checkout_exists: false,
        workspace_id: format!("default:pillar-{name}"),
        check_alias: format!("check-{name}"),
        test_alias: format!("test-{name}"),
        check_crates: check_crates.iter().map(|s| (*s).to_string()).collect(),
        test_crates: test_crates.iter().map(|s| (*s).to_string()).collect(),
        seam_paths: seam_paths.iter().map(|s| (*s).to_string()).collect(),
        mcp_servers,
        python_env: python_env.map(ToString::to_string),
        dirty_count: 0,
        live_sessions: 0,
        active_tasks: 0,
        lead_role: "agy".to_string(),
    }
}

pub fn default_hydrogen_pillars(
    repo_id: &str,
    repo_name: &str,
    repo_path: &Path,
) -> Vec<PillarEntry> {
    vec![
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "platform",
            "Trunk, gates, budgets and layering, CI, release ritual, beta distribution, site and account service",
            &["xtask", "trading-platform"],
            &["xtask", "trading-platform"],
            &[
                "xtask/**",
                "crates/platform/**",
                "infra/**",
                "deploy/**",
                "scripts/ops/**",
                "supply-chain/**",
                ".github/**",
                "docs/pillars/platform.md",
                "scripts/release/**",
                "scripts/dev/**",
                "desktop/**",
                "start.sh",
            ],
            None,
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "research",
            "Research runner, reports, scenarios, agents, and research desk",
            &["trading-research", "trading-research-bin", "agents-front-desk"],
            &["trading-research", "agents-front-desk"],
            &[
                "crates/research/**",
                "bins/trading-research/**",
                "crates/agents/front-desk/**",
                "crates/agents/analytics/**",
                "crates/experiment-replay/**",
                "crates/pipeline-replay/**",
                "crates/bounded-search/**",
                "docs/pillars/research.md",
            ],
            Some(("brain-rag", "~/Developer/legacy-extract/brain-rag")),
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "ml",
            "Model projects, training data, and forecast worker",
            &[
                "trading-inference",
                "trading-market-history-pages",
                "trading-market-history-dynamic",
            ],
            &["trading-inference", "trading-market-history-pages"],
            &[
                "crates/inference/**",
                "crates/market-history-pages/**",
                "crates/market-history-page-source/**",
                "crates/market-history-dynamic/**",
                "bins/market-history-pages-capture/**",
                "bins/market-history-dynamic/**",
                "crates/research/src/model_projects/**",
                "docs/pillars/ml.md",
                "scripts/ml/**",
                "scripts/research/*ml*",
                "scripts/research/*ml*/**",
            ],
            None,
            Some("~/Developer/ml-envs/ml-lab"),
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "spark",
            "Local inference on Spark: local model, recorder, alerts, digests, and market states",
            &[
                "trading-spark",
                "trading-baselines",
                "spark-worker",
                "conditions-recorder",
                "trading-spark-contract",
                "trading-spark-link",
            ],
            &[
                "trading-spark",
                "trading-baselines",
                "trading-spark-contract",
                "trading-spark-link",
            ],
            &[
                "crates/spark/**",
                "crates/baselines/**",
                "bins/spark-worker/**",
                "bins/conditions-recorder/**",
                "docs/pillars/spark.md",
                "crates/spark-contract/**",
                "crates/spark-link/**",
                "deploy/spark/**",
            ],
            None,
            Some("~/Developer/ml-envs/llm-lab"),
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "data",
            "Capture, data lake, market-data storage, Databento, account-data service, and evidence store",
            &[
                "trading-market-data",
                "trading-lake",
                "trading-databento",
                "trading-evidence",
                "lake-convert-bin",
            ],
            &[
                "trading-market-data",
                "trading-lake",
                "trading-databento",
                "trading-evidence",
            ],
            &[
                "crates/market-data/**",
                "crates/lake/**",
                "crates/databento/**",
                "crates/evidence/**",
                "crates/account-data/**",
                "crates/news/**",
                "crates/summary/**",
                "bins/lake-convert/**",
                "bins/account-data-service/**",
                "docs/pillars/data.md",
            ],
            Some(("exchanges-rag", "~/Developer/legacy-extract/exchanges-rag")),
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "ledger",
            "Double-entry ledger, cash ingestion, reconciliation, timeline, and portfolio analytics",
            &["trading-ledger", "ledger-rebuild"],
            &["trading-ledger"],
            &[
                "crates/ledger/**",
                "bins/ledger-rebuild/**",
                "docs/pillars/ledger.md",
            ],
            None,
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "execution",
            "Venues, order lifecycle, risk checks, routing, halt sweeps, and signer integration",
            &["trading-gateway", "trading-execution"],
            &["trading-gateway", "trading-execution"],
            &[
                "crates/gateway/**",
                "crates/execution/**",
                "docs/pillars/execution.md",
            ],
            Some(("exchanges-rag", "~/Developer/legacy-extract/exchanges-rag")),
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "strategies",
            "Live strategies, signals, arbitrage, sizing, and execution policies",
            &["trading-strategies", "trading-arbitrage"],
            &["trading-strategies", "trading-arbitrage"],
            &[
                "crates/strategies/**",
                "crates/arbitrage/**",
                "docs/pillars/strategies.md",
            ],
            Some(("brain-rag", "~/Developer/legacy-extract/brain-rag")),
            None,
        ),
        make_default_pillar(
            repo_id,
            repo_name,
            repo_path,
            "experience",
            "Desktop, TUI, CLI, web operator consoles, and visual telemetry",
            &["trading-cli", "trading-tui"],
            &["trading-cli", "trading-tui"],
            &[
                "bins/trading-cli/**",
                "bins/trading-tui/**",
                "crates/ui/**",
                "docs/pillars/experience.md",
            ],
            None,
            None,
        ),
    ]
}
