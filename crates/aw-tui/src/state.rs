use std::collections::BTreeMap;
use std::path::PathBuf;

use nucleo_matcher::{Config as MatcherConfig, Matcher};
use serde::{Deserialize, Serialize};
use tui_textarea::TextArea;

use crate::action::{DetailTab, InputMode, VerifierRunSummary, VerifierStage};
use crate::theme::{
    default_theme_index, rank_candidates, rank_themes, ScoredMatch, ThemePalette, THEMES,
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
            "unmounted".to_string()
        } else if self.dirty_count == 0 {
            "clean".to_string()
        } else {
            format!("{} dirty", self.dirty_count)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeNodeKind {
    Repository(usize),
    Pillar(usize),
    WorktreeSet(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub kind: TreeNodeKind,
    pub depth: u8,
    pub display_label: String,
    pub search_text: String,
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
            target_lead: "codex".to_string(),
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
pub struct WorkspaceSnapshot {
    pub repositories: Vec<RepoEntry>,
    pub pillars: Vec<PillarEntry>,
    pub worktree_sets: Vec<WorktreeSetEntry>,
    pub tasks: Vec<CoordinationTaskEntry>,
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
    pub worktree_sets: Vec<WorktreeSetEntry>,
    pub tree_items: Vec<TreeNode>,
    pub filter_query: String,
    pub filtered_tree: Vec<ScoredMatch>,
    pub selected_pos: usize,
    pub active_tab: DetailTab,
    pub detail_scroll: u16,
    pub mode: InputMode,
    pub previous_non_help_mode: InputMode,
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
        let filtered_themes = rank_themes("", &mut matcher);
        let theme_idx = default_theme_index();

        let mut state = Self {
            explicit_repo,
            explicit_pillar: explicit_pillar.clone(),
            repositories,
            pillars,
            worktree_sets: Vec::new(),
            tree_items: Vec::new(),
            filter_query: String::new(),
            filtered_tree: Vec::new(),
            selected_pos: 0,
            active_tab: DetailTab::OverviewSeams,
            detail_scroll: 0,
            mode: InputMode::Normal,
            previous_non_help_mode: InputMode::Normal,
            tasks: Vec::new(),
            snapshots_by_workspace: BTreeMap::new(),
            verifier: VerifierState::default(),
            verifier_script: PathBuf::from("examples/verifiers/hydrogen_pillar_verifier.py"),
            repo_config_path: None,
            default_lead_role: "codex".to_string(),
            composer: ComposerState::default(),
            theme_index: theme_idx,
            theme_pre_picker_index: theme_idx,
            theme_query: String::new(),
            filtered_themes,
            theme_selected_pos: theme_idx,
            help_scroll: 0,
            terminal_size: (120, 40),
            tick_count: 0,
            status_banner: "Ready. Press F1 or ? for keybindings, / to fuzzy filter.".to_string(),
            should_quit: false,
            matcher,
        };
        state.rebuild_tree();
        if let Some(ref p_name) = explicit_pillar {
            state.select_pillar_by_name(p_name);
        } else if state.tree_items.len() > 1 {
            // Default selection to first pillar under the repository for immediate inspection
            state.selected_pos = 1.min(state.filtered_tree.len().saturating_sub(1));
        }
        state
    }

    pub fn theme(&self) -> &'static ThemePalette {
        &THEMES[self.theme_index % THEMES.len()]
    }

    pub fn rebuild_tree(&mut self) {
        let prev_selection_label = self
            .selected_tree_node()
            .map(|n| n.display_label.clone());

        let mut nodes = Vec::new();
        for (repo_idx, repo) in self.repositories.iter().enumerate() {
            let clean = if repo.dirty_count == 0 {
                "clean".to_string()
            } else {
                format!("{} dirty", repo.dirty_count)
            };
            let display = format!("[repo] {} ({} | {})", repo.name, repo.branch, clean);
            let search = format!(
                "repo {} {} {}",
                repo.name,
                repo.branch,
                repo.local_path.display()
            );
            nodes.push(TreeNode {
                kind: TreeNodeKind::Repository(repo_idx),
                depth: 0,
                display_label: display,
                search_text: search,
            });

            for (p_idx, pillar) in self.pillars.iter().enumerate() {
                if pillar.repo_id == repo.id {
                    let mut tags = vec![pillar.branch.clone(), pillar.cleanliness_badge()];
                    if !pillar.mcp_servers.is_empty() {
                        tags.push(format!("mcp:{}", pillar.mcp_summary()));
                    }
                    if pillar.python_env.is_some() {
                        tags.push("py".to_string());
                    }
                    if pillar.live_sessions > 0 {
                        tags.push(format!("{} live", pillar.live_sessions));
                    }
                    let display = format!("|- {:<11} [{}]", pillar.name, tags.join(" | "));
                    nodes.push(TreeNode {
                        kind: TreeNodeKind::Pillar(p_idx),
                        depth: 1,
                        display_label: display,
                        search_text: pillar.search_blob(),
                    });
                }
            }

            for (s_idx, ws) in self.worktree_sets.iter().enumerate() {
                if ws.repo_id == repo.id {
                    let display = format!(
                        "`- set:{} ({}/{} live)",
                        ws.set_name, ws.live_sessions, ws.total_sessions
                    );
                    let search = format!(
                        "set {} {} {} {}",
                        ws.set_name, ws.workspace_id, ws.layout_mode, ws.repo_name
                    );
                    nodes.push(TreeNode {
                        kind: TreeNodeKind::WorktreeSet(s_idx),
                        depth: 1,
                        display_label: display,
                        search_text: search,
                    });
                }
            }
        }

        self.tree_items = nodes;
        self.recompute_tree_filter();

        if let Some(prev_label) = prev_selection_label {
            if let Some(pos) = self
                .filtered_tree
                .iter()
                .position(|m| self.tree_items[m.index].display_label == prev_label)
            {
                self.selected_pos = pos;
            }
        }
    }

    pub fn recompute_tree_filter(&mut self) {
        let search_strings: Vec<&str> = self
            .tree_items
            .iter()
            .map(|n| n.search_text.as_str())
            .collect();
        self.filtered_tree =
            rank_candidates(&self.filter_query, &search_strings, &mut self.matcher);
        if self.filtered_tree.is_empty() {
            self.selected_pos = 0;
        } else if self.selected_pos >= self.filtered_tree.len() {
            self.selected_pos = self.filtered_tree.len() - 1;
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

    pub fn select_pillar_by_name(&mut self, name: &str) -> bool {
        let normalized = name
            .trim()
            .strip_prefix("pillar/")
            .or_else(|| name.trim().strip_prefix("pillar-"))
            .unwrap_or(name.trim());
        for (pos, m) in self.filtered_tree.iter().enumerate() {
            if let TreeNodeKind::Pillar(p_idx) = self.tree_items[m.index].kind {
                if self.pillars[p_idx].name.eq_ignore_ascii_case(normalized) {
                    self.selected_pos = pos;
                    return true;
                }
            }
        }
        false
    }

    pub fn selected_tree_match(&self) -> Option<&ScoredMatch> {
        self.filtered_tree.get(self.selected_pos)
    }

    pub fn selected_tree_node(&self) -> Option<&TreeNode> {
        let m = self.selected_tree_match()?;
        self.tree_items.get(m.index)
    }

    pub fn selected_pillar(&self) -> Option<&PillarEntry> {
        match self.selected_tree_node()?.kind {
            TreeNodeKind::Pillar(idx) => self.pillars.get(idx),
            TreeNodeKind::WorktreeSet(idx) => {
                let ws = self.worktree_sets.get(idx)?;
                let p_name = ws.pillar.as_deref()?;
                self.pillars
                    .iter()
                    .find(|p| p.repo_id == ws.repo_id && p.name == p_name)
            }
            TreeNodeKind::Repository(repo_idx) => {
                let repo = self.repositories.get(repo_idx)?;
                self.pillars.iter().find(|p| p.repo_id == repo.id)
            }
        }
    }

    pub fn selected_worktree_set(&self) -> Option<&WorktreeSetEntry> {
        match self.selected_tree_node()?.kind {
            TreeNodeKind::WorktreeSet(idx) => self.worktree_sets.get(idx),
            TreeNodeKind::Pillar(idx) => {
                let pillar = self.pillars.get(idx)?;
                self.worktree_sets
                    .iter()
                    .find(|ws| ws.workspace_id == pillar.workspace_id)
            }
            TreeNodeKind::Repository(_) => None,
        }
    }

    pub fn selected_repo(&self) -> Option<&RepoEntry> {
        match self.selected_tree_node()?.kind {
            TreeNodeKind::Repository(idx) => self.repositories.get(idx),
            TreeNodeKind::Pillar(idx) => {
                let p = self.pillars.get(idx)?;
                self.repositories.iter().find(|r| r.id == p.repo_id)
            }
            TreeNodeKind::WorktreeSet(idx) => {
                let ws = self.worktree_sets.get(idx)?;
                self.repositories.iter().find(|r| r.id == ws.repo_id)
            }
        }
    }

    pub fn selected_workspace_id(&self) -> Option<&str> {
        match self.selected_tree_node()?.kind {
            TreeNodeKind::Pillar(idx) => self.pillars.get(idx).map(|p| p.workspace_id.as_str()),
            TreeNodeKind::WorktreeSet(idx) => {
                self.worktree_sets.get(idx).map(|w| w.workspace_id.as_str())
            }
            TreeNodeKind::Repository(_) => self.selected_pillar().map(|p| p.workspace_id.as_str()),
        }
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
        self.snapshots_by_workspace.values().next().map(|s| s.as_str())
    }

    pub fn apply_snapshot(&mut self, snapshot: WorkspaceSnapshot) {
        let first_load = self.repositories.len() == 1
            && self.repositories[0].id == "local:default";

        if !snapshot.repositories.is_empty() {
            self.repositories = snapshot.repositories;
        }
        if !snapshot.pillars.is_empty() {
            self.pillars = snapshot.pillars;
        }
        self.worktree_sets = snapshot.worktree_sets;
        self.tasks = snapshot.tasks;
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

        self.rebuild_tree();
        if first_load {
            if let Some(p_name) = self.explicit_pillar.clone() {
                self.select_pillar_by_name(&p_name);
            } else if self.filtered_tree.len() > 1 {
                self.selected_pos = 1;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make_default_pillar(
    repo_id: &str,
    repo_name: &str,
    repo_path: &std::path::Path,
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
        lead_role: "codex".to_string(),
    }
}

pub fn default_hydrogen_pillars(
    repo_id: &str,
    repo_name: &str,
    repo_path: &std::path::Path,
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
            ],
            &["trading-spark", "trading-baselines"],
            &[
                "crates/spark/**",
                "crates/baselines/**",
                "bins/spark-worker/**",
                "bins/conditions-recorder/**",
                "docs/pillars/spark.md",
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
            "Order path, venue clients, risk, IBKR, brackets, and security fixes",
            &[
                "trading-shared",
                "trading-gateway",
                "trading-ibkr",
                "trading-account-data",
                "trading-account-broker",
                "account-data-broker",
            ],
            &[
                "trading-shared",
                "trading-account-data",
                "trading-account-broker",
                "account-data-broker",
            ],
            &[
                "crates/gateway/**",
                "crates/ibkr/**",
                "crates/shared/**",
                "crates/account-broker/**",
                "crates/cli/**",
                "bins/account-data-broker/**",
                "bins/ibkr-demo/**",
                "bins/trading-crypto/**",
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
            "Scanner, arbitrage, carry, pair trading, and strategy host",
            &["trading-scanner", "trading-engine"],
            &["trading-scanner", "trading-engine"],
            &[
                "crates/scanner/**",
                "crates/engine/**",
                "bins/indicators-demo/**",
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
            "Terminal UI, design system, home, mouse and keyboard, and themes",
            &["trading-tui", "chart-demo-bin", "map-demo-bin"],
            &["trading-tui"],
            &[
                "crates/tui/**",
                "bins/chart-demo/**",
                "bins/map-demo/**",
                "bins/trading-tui-client/**",
                "DESIGN.md",
                "docs/pillars/experience.md",
            ],
            None,
            None,
        ),
    ]
}
