use std::collections::{BTreeMap, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::providers::{discover_providers, load_tui_prefs, save_tui_prefs, TuiPrefs};
use crate::sessions::{
    build_unified_sessions, parse_sessions_list_json, query_tmux_live_state, scan_saved_sessions,
    SessionRecord, SessionScanRoots,
};
use crate::state::{
    default_hydrogen_pillars, AgentSlotSummary, CoordinationTaskEntry, FeaturePillarSliceSummary,
    FeatureWorkflowEntry, McpServerSpec, PillarEntry, RepoEntry, RoleStatusSummary,
    WorkspaceSnapshot, WorktreeSetEntry, HYDROGEN_PILLAR_NAMES,
};

pub fn compute_repo_hash(canonical_repo_path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical_repo_path.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.chars().take(10).collect()
}

pub fn config_home() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("agent-workspaces");
        }
    }
    home_dir().join(".config").join("agent-workspaces")
}

pub fn data_home() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("agent-workspaces");
        }
    }
    home_dir()
        .join(".local")
        .join("share")
        .join("agent-workspaces")
}

pub fn home_dir() -> PathBuf {
    env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

pub fn locate_ai_workflows_root() -> Option<PathBuf> {
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        let candidate = PathBuf::from(manifest_dir);
        if let Some(root) = candidate.parent().and_then(Path::parent) {
            if root
                .join("examples/verifiers/hydrogen_pillar_verifier.py")
                .is_file()
            {
                return Some(root.to_path_buf());
            }
        }
    }
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor
                .join("examples/verifiers/hydrogen_pillar_verifier.py")
                .is_file()
            {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    let installed_share = home_dir().join(".local/share/workspaces");
    if let Ok(entries) = fs::read_dir(installed_share) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.join("examples/verifiers/hydrogen_pillar_verifier.py")
                    .is_file()
            })
            .collect();
        dirs.sort();
        if let Some(last) = dirs.pop() {
            return Some(last);
        }
    }
    None
}

fn run_git_readonly(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        None
    }
}

pub fn resolve_primary_repo(path: &Path) -> Option<PathBuf> {
    let top = run_git_readonly(path, &["rev-parse", "--show-toplevel"])?;
    let top_path = fs::canonicalize(&top).unwrap_or_else(|_| PathBuf::from(&top));
    let common_raw = run_git_readonly(&top_path, &["rev-parse", "--git-common-dir"])?;
    let common_path = if Path::new(&common_raw).is_absolute() {
        PathBuf::from(&common_raw)
    } else {
        top_path.join(&common_raw)
    };
    let canonical_common = fs::canonicalize(&common_path).unwrap_or(common_path);
    if canonical_common.file_name().and_then(|s| s.to_str()) == Some(".git") {
        canonical_common.parent().map(Path::to_path_buf)
    } else {
        Some(top_path)
    }
}

fn git_dirty_count(path: &Path) -> usize {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["status", "--porcelain"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count(),
        _ => 0,
    }
}

fn git_worktree_count(path: &Path) -> usize {
    run_git_readonly(path, &["worktree", "list", "--porcelain"])
        .map(|s| s.lines().filter(|l| l.starts_with("worktree ")).count())
        .unwrap_or(1)
        .max(1)
}

#[derive(Debug, Deserialize, Default)]
struct RawRepoOverlay {
    #[serde(default)]
    trunk_branch: Option<String>,
    #[serde(default)]
    pillars: Vec<String>,
    #[serde(default)]
    python_envs: BTreeMap<String, String>,
    #[serde(default)]
    seams: BTreeMap<String, RawSeamSpec>,
}

#[derive(Debug, Deserialize, Default)]
struct RawSeamSpec {
    #[serde(default)]
    label: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    check_alias: Option<String>,
    #[serde(default)]
    test_alias: Option<String>,
    #[serde(default)]
    check_crates: Vec<String>,
    #[serde(default)]
    test_crates: Vec<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    mcp_servers: BTreeMap<String, RawMcpEntry>,
    #[serde(default)]
    python_env: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawMcpEntry {
    #[serde(default)]
    path: String,
}

fn load_repo_overlay_for(
    repo_name: &str,
    cfg_home: &Path,
    aw_root: Option<&Path>,
) -> (Option<RawRepoOverlay>, Option<PathBuf>) {
    let mut candidates = vec![cfg_home.join("repos").join(format!("{repo_name}.json"))];
    if let Some(root) = aw_root {
        candidates.push(root.join("config/repos").join(format!("{repo_name}.json")));
        if let Ok(entries) = fs::read_dir(root.join("config/repos")) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("json")
                    && !candidates.contains(&p)
                {
                    candidates.push(p);
                }
            }
        }
    }
    for path in candidates {
        if path.is_file() {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<RawRepoOverlay>(&raw) {
                    return (Some(parsed), Some(path));
                }
            }
        }
    }
    (None, None)
}

fn json_string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn json_paths(value: &Value) -> Vec<String> {
    value
        .get("allowed_paths")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn pillar_pairs(value: &Value) -> Vec<(String, Value)> {
    match value.get("pillars") {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, meta)| (name.clone(), meta.clone()))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let name = item
                    .get("pillar")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("name").and_then(Value::as_str))?;
                Some((name.to_string(), item.clone()))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn enrich_slice(summary: &mut FeaturePillarSliceSummary, base: &str) {
    let path = Path::new(&summary.slice_path);
    summary.slice_exists = path.is_dir();
    if !summary.slice_exists {
        return;
    }
    if let Some(head) = run_git_readonly(path, &["rev-parse", "HEAD"]) {
        summary.head_commit = head;
    }
    if !base.is_empty() {
        let range = format!("{base}..HEAD");
        if let Some(count) = run_git_readonly(path, &["rev-list", "--count", &range]) {
            summary.commit_count = count.parse().unwrap_or(0);
        }
    }
    if let Some(porcelain) = run_git_readonly(path, &["status", "--porcelain"]) {
        summary.dirty_count = porcelain.lines().filter(|line| !line.trim().is_empty()).count();
    }
}

/// Parse a feature.json document into a cockpit entry and enrich live slice git state.
pub fn parse_feature_document(text: &str) -> Option<FeatureWorkflowEntry> {
    let value: Value = serde_json::from_str(text).ok()?;
    if !value.is_object() {
        return None;
    }
    let union = value.get("union_verification").cloned().unwrap_or(Value::Null);
    let union_passed = union.get("passed").and_then(Value::as_bool);
    let slice_heads = union.get("slice_heads").cloned().unwrap_or(Value::Null);
    let closeout = value.get("closeout").cloned().unwrap_or(Value::Null);
    let base = json_string(&value, "base_commit");
    let mut pillars = Vec::new();
    for (name, meta) in pillar_pairs(&value) {
        let mut summary = FeaturePillarSliceSummary {
            name: name.clone(),
            branch: json_string(&meta, "branch"),
            slice_path: json_string(&meta, "slice_path"),
            brief_path: json_string(&meta, "brief_path"),
            allowed_paths: json_paths(&meta),
            head_commit: String::new(),
            commit_count: 0,
            dirty_count: 0,
            slice_exists: false,
            verified: false,
        };
        enrich_slice(&mut summary, &base);
        let recorded = slice_heads
            .get(&name)
            .and_then(Value::as_str)
            .unwrap_or("");
        summary.verified = union_passed == Some(true)
            && !recorded.is_empty()
            && (summary.head_commit.is_empty() || summary.head_commit == recorded);
        pillars.push(summary);
    }
    let outcome = json_string(&closeout, "outcome");
    let landed = outcome == "landed";
    Some(FeatureWorkflowEntry {
        slug: json_string(&value, "slug"),
        repo_name: json_string(&value, "repo_name"),
        repo_path: PathBuf::from(json_string(&value, "repository")),
        status: json_string(&value, "status"),
        base_commit: base,
        objective: json_string(&value, "objective"),
        pillars,
        landed_commit: landed.then(|| json_string(&closeout, "commit")).filter(|s| !s.is_empty()),
        landed_branch: landed.then(|| json_string(&closeout, "branch")).filter(|s| !s.is_empty()),
        union_passed,
        feature_dir: PathBuf::new(),
    })
}

pub fn load_feature_workflow(path: &Path) -> Option<FeatureWorkflowEntry> {
    let text = fs::read_to_string(path).ok()?;
    let mut entry = parse_feature_document(&text)?;
    if let Some(dir) = path.parent() {
        entry.feature_dir = dir.to_path_buf();
        for pillar in &mut entry.pillars {
            if pillar.brief_path.is_empty() {
                pillar.brief_path = dir.join("briefs").join(format!("{}.md", pillar.name)).display().to_string();
            }
        }
    }
    Some(entry)
}

fn discover_features(repositories: &[RepoEntry]) -> Vec<FeatureWorkflowEntry> {
    let home = data_home();
    let mut found = Vec::new();
    for repo in repositories {
        let hash = compute_repo_hash(&repo.local_path);
        let dir = home.join(format!("{}-{hash}", repo.name)).join("features");
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path().join("feature.json");
            if let Some(mut feature) = load_feature_workflow(&path) {
                feature.repo_path = repo.local_path.clone();
                if feature.repo_name.is_empty() {
                    feature.repo_name = repo.name.clone();
                }
                found.push(feature);
            }
        }
    }
    found.sort_by(|left, right| left.slug.cmp(&right.slug));
    found
}

pub fn discover_workspace_snapshot(
    explicit_repo: Option<PathBuf>,
    _explicit_pillar: Option<String>,
) -> WorkspaceSnapshot {
    let home = home_dir();
    let cfg_home = config_home();
    let d_home = data_home();
    let aw_root = locate_ai_workflows_root();

    let verifier_script = aw_root
        .as_deref()
        .map(|r| r.join("examples/verifiers/hydrogen_pillar_verifier.py"))
        .unwrap_or_else(|| PathBuf::from("examples/verifiers/hydrogen_pillar_verifier.py"));

    let saved_theme = fs::read_to_string(cfg_home.join("panel-theme"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let providers = discover_providers(&cfg_home, aw_root.as_deref(), &home);
    let tui_prefs = load_tui_prefs(&cfg_home);
    let default_lead_role = tui_prefs
        .last_provider
        .clone()
        .or_else(|| providers.first().map(|p| p.id.clone()))
        .unwrap_or_else(|| read_default_lead_role(&cfg_home, aw_root.as_deref()));

    let tmux_live = query_tmux_live_state();

    let mut repo_paths: Vec<PathBuf> = Vec::new();
    if let Some(ref exp) = explicit_repo {
        if let Some(primary) = resolve_primary_repo(exp) {
            repo_paths.push(primary);
        } else if exp.is_dir() {
            let canon = fs::canonicalize(exp).unwrap_or_else(|_| exp.clone());
            repo_paths.push(canon);
        }
    } else {
        if let Ok(cwd) = env::current_dir() {
            if let Some(primary) = resolve_primary_repo(&cwd) {
                repo_paths.push(primary);
            }
        }
        for cat_repo in read_catalog_local_repos(&d_home) {
            if let Some(primary) = resolve_primary_repo(&cat_repo) {
                if !repo_paths.contains(&primary) {
                    repo_paths.push(primary);
                }
            }
        }
    }

    if repo_paths.is_empty() {
        let fallback = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        repo_paths.push(fallback);
    }

    let (worktree_sets_raw, tasks, snapshots_by_workspace) =
        load_data_home_state(&d_home, &tmux_live.live_counts_by_wid);

    let mut active_tasks_by_wid: HashMap<String, usize> = HashMap::new();
    for t in &tasks {
        if !matches!(
            t.status.as_str(),
            "completed" | "ready_for_pr" | "draft_pr"
        ) {
            *active_tasks_by_wid
                .entry(t.workspace_id.clone())
                .or_insert(0) += 1;
        }
    }

    let mut repositories = Vec::new();
    let mut pillars = Vec::new();
    let mut worktree_sets = Vec::new();
    let mut resolved_config_path = None;

    for repo_path in repo_paths {
        let repo_name = repo_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repository")
            .to_string();
        let repo_hash = compute_repo_hash(&repo_path);
        let repo_id = format!("local:{repo_hash}");
        let branch = run_git_readonly(&repo_path, &["branch", "--show-current"])
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "HEAD".to_string());
        let dirty_count = git_dirty_count(&repo_path);
        let worktree_count = git_worktree_count(&repo_path);

        let (overlay_opt, overlay_path) =
            load_repo_overlay_for(&repo_name, &cfg_home, aw_root.as_deref());
        if resolved_config_path.is_none() {
            resolved_config_path = overlay_path;
        }

        let mut matching_sets: Vec<WorktreeSetEntry> = worktree_sets_raw
            .iter()
            .filter(|ws| ws.repo_path == repo_path)
            .cloned()
            .map(|mut ws| {
                ws.repo_id = repo_id.clone();
                ws
            })
            .collect();
        let agent_set_count = matching_sets.len();

        repositories.push(RepoEntry {
            id: repo_id.clone(),
            name: repo_name.clone(),
            local_path: repo_path.clone(),
            branch,
            dirty_count,
            worktree_count,
            agent_set_count,
            trunk_branch: overlay_opt.as_ref().and_then(|o| o.trunk_branch.clone()),
        });

        let repo_pillars = build_pillars_for_repo(
            &repo_id,
            &repo_name,
            &repo_path,
            &repo_hash,
            overlay_opt.as_ref(),
            &tmux_live.live_counts_by_wid,
            &active_tasks_by_wid,
            &default_lead_role,
        );
        pillars.extend(repo_pillars);
        worktree_sets.append(&mut matching_sets);
    }

    // Native Rust <10ms Session ID scanner across agy, claude, codex, grok, freehand + optional CLI enrichment
    let mut known_dirs: Vec<PathBuf> = repositories.iter().map(|r| r.local_path.clone()).collect();
    for p in &pillars {
        if !known_dirs.contains(&p.checkout_path) {
            known_dirs.push(p.checkout_path.clone());
        }
    }
    let scan_roots = SessionScanRoots::from_home(&home);
    let native_saved = scan_saved_sessions(&scan_roots, &known_dirs, 40);
    let cli_saved = maybe_query_cli_sessions(aw_root.as_deref(), &home, &scan_roots);
    let sessions = build_unified_sessions(
        &tmux_live,
        native_saved,
        cli_saved,
        &repositories,
        &pillars,
    );

    let features = discover_features(&repositories);

    WorkspaceSnapshot {
        repositories,
        pillars,
        features,
        worktree_sets,
        tasks,
        sessions,
        providers,
        tui_prefs,
        live_panel_by_wid: tmux_live.panel_sessions_by_wid,
        snapshots_by_workspace,
        verifier_script,
        repo_config_path: resolved_config_path,
        saved_theme,
        default_lead_role,
    }
}

fn maybe_query_cli_sessions(
    aw_root: Option<&Path>,
    home: &Path,
    roots: &SessionScanRoots,
) -> Vec<SessionRecord> {
    let force_cli = env::var("AW_TUI_CLI_SESSIONS").ok().as_deref() == Some("1");
    let agy_unreadable = roots.agy_brain_dir.exists() && fs::read_dir(&roots.agy_brain_dir).is_err();
    if !force_cli && !agy_unreadable {
        return Vec::new();
    }

    let aw_bin = aw_root
        .map(|r| r.join("bin/agent-workspaces"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| home.join(".local/bin/agent-workspaces"));
    if !aw_bin.is_file() {
        return Vec::new();
    }

    let mut cmd = Command::new(&aw_bin);
    cmd.args(["sessions-list", "--all", "--json"]);
    if let Some(root) = aw_root {
        cmd.env("AW_LIB", root.join("lib/core.sh"));
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_sessions_list_json(&String::from_utf8_lossy(&out.stdout))
}

#[allow(clippy::too_many_arguments)]
fn build_pillars_for_repo(
    repo_id: &str,
    repo_name: &str,
    repo_path: &Path,
    repo_hash: &str,
    overlay: Option<&RawRepoOverlay>,
    live_counts: &HashMap<String, usize>,
    active_tasks_by_wid: &HashMap<String, usize>,
    default_lead_role: &str,
) -> Vec<PillarEntry> {
    let pillars_parent = repo_path.parent().unwrap_or(repo_path).join("pillars");

    let mut base_pillars = if let Some(ov) = overlay {
        let names: Vec<String> = if ov.pillars.is_empty() {
            HYDROGEN_PILLAR_NAMES
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        } else {
            ov.pillars.clone()
        };
        names
            .into_iter()
            .map(|p_name| {
                let seam = ov.seams.get(&p_name);
                let checkout_path = pillars_parent.join(&p_name);
                let mcp_servers = seam
                    .map(|s| {
                        s.mcp_servers
                            .iter()
                            .map(|(k, v)| McpServerSpec {
                                name: k.clone(),
                                path: v.path.clone(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let python_env = seam
                    .and_then(|s| s.python_env.clone())
                    .or_else(|| ov.python_envs.get(&p_name).cloned());
                PillarEntry {
                    repo_id: repo_id.to_string(),
                    repo_name: repo_name.to_string(),
                    repo_path: repo_path.to_path_buf(),
                    name: p_name.clone(),
                    label: seam
                        .map(|s| s.label.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("Pillar {p_name}")),
                    branch: seam
                        .and_then(|s| s.branch.clone())
                        .unwrap_or_else(|| format!("pillar/{p_name}")),
                    checkout_path,
                    checkout_exists: false,
                    workspace_id: format!("{repo_hash}:pillar-{p_name}"),
                    check_alias: seam
                        .and_then(|s| s.check_alias.clone())
                        .unwrap_or_else(|| format!("check-{p_name}")),
                    test_alias: seam
                        .and_then(|s| s.test_alias.clone())
                        .unwrap_or_else(|| format!("test-{p_name}")),
                    check_crates: seam.map(|s| s.check_crates.clone()).unwrap_or_default(),
                    test_crates: seam.map(|s| s.test_crates.clone()).unwrap_or_default(),
                    seam_paths: seam.map(|s| s.paths.clone()).unwrap_or_default(),
                    mcp_servers,
                    python_env,
                    dirty_count: 0,
                    live_sessions: 0,
                    active_tasks: 0,
                    lead_role: default_lead_role.to_string(),
                }
            })
            .collect()
    } else {
        default_hydrogen_pillars(repo_id, repo_name, repo_path)
    };

    for p in &mut base_pillars {
        p.workspace_id = format!("{repo_hash}:pillar-{}", p.name);
        p.lead_role = default_lead_role.to_string();
        if p.checkout_path.is_dir() {
            let canon =
                fs::canonicalize(&p.checkout_path).unwrap_or_else(|_| p.checkout_path.clone());
            p.checkout_path = canon;
            p.checkout_exists = true;
            if let Some(br) = run_git_readonly(&p.checkout_path, &["branch", "--show-current"]) {
                if !br.is_empty() {
                    p.branch = br;
                }
            }
            p.dirty_count = git_dirty_count(&p.checkout_path);
        }
        p.live_sessions = live_counts.get(&p.workspace_id).copied().unwrap_or(0);
        p.active_tasks = active_tasks_by_wid
            .get(&p.workspace_id)
            .copied()
            .unwrap_or(0);
    }

    base_pillars
}

fn read_default_lead_role(cfg_home: &Path, aw_root: Option<&Path>) -> String {
    let mut candidates = vec![cfg_home.join("config.json")];
    if let Some(r) = aw_root {
        candidates.push(r.join("config/config.json"));
    }
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(arr) = val
                    .get("worker_providers")
                    .or_else(|| val.get("providers"))
                    .and_then(|v| v.as_array())
                {
                    if let Some(first) = arr.first().and_then(|v| v.as_str()) {
                        return first.to_string();
                    }
                }
            }
        }
    }
    "agy".to_string()
}

fn read_catalog_local_repos(d_home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(raw) = fs::read_to_string(d_home.join("catalog.json")) else {
        return out;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return out;
    };
    let Some(repos) = val.get("repositories").and_then(|v| v.as_array()) else {
        return out;
    };
    for r in repos {
        if r.get("local").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(lp) = r.get("local_path").and_then(|v| v.as_str()) {
                let pb = PathBuf::from(lp);
                if pb.is_dir() {
                    out.push(pb);
                }
            }
        }
    }
    out
}

fn load_data_home_state(
    d_home: &Path,
    live_counts: &HashMap<String, usize>,
) -> (
    Vec<WorktreeSetEntry>,
    Vec<CoordinationTaskEntry>,
    BTreeMap<String, String>,
) {
    let mut sets = Vec::new();
    let mut tasks = Vec::new();
    let mut snapshots = BTreeMap::new();

    let Ok(repo_dirs) = fs::read_dir(d_home) else {
        return (sets, tasks, snapshots);
    };

    for repo_dir_entry in repo_dirs.flatten() {
        let repo_dir = repo_dir_entry.path();
        if !repo_dir.is_dir() {
            continue;
        }
        let Ok(set_dirs) = fs::read_dir(&repo_dir) else {
            continue;
        };
        for set_entry in set_dirs.flatten() {
            let set_root = set_entry.path();
            if !set_root.is_dir() {
                continue;
            }
            let manifest_path = set_root.join("workspace.json");
            let mut wid_for_set = String::new();
            if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(ws) = parse_workspace_manifest(&set_root, &val, live_counts) {
                        wid_for_set = ws.workspace_id.clone();
                        sets.push(ws);
                    }
                }
            }

            let snap_path = set_root.join(".orchestrator/snapshot.md");
            if !wid_for_set.is_empty() && snap_path.is_file() {
                if let Ok(snap_text) = fs::read_to_string(&snap_path) {
                    snapshots.insert(wid_for_set.clone(), snap_text);
                }
            }

            let coord_dir = set_root.join(".coordination");
            if let Ok(task_dirs) = fs::read_dir(&coord_dir) {
                for t_entry in task_dirs.flatten() {
                    let t_dir = t_entry.path();
                    let state_file = t_dir.join("state.json");
                    if state_file.is_file() {
                        if let Some(task) = parse_coordination_task(&t_dir, &state_file) {
                            tasks.push(task);
                        }
                    }
                }
            }
        }
    }

    tasks.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.task_id.cmp(&a.task_id))
    });
    (sets, tasks, snapshots)
}

fn parse_workspace_manifest(
    set_root: &Path,
    val: &serde_json::Value,
    live_counts: &HashMap<String, usize>,
) -> Option<WorktreeSetEntry> {
    let repo_raw = val.get("repository")?.as_str()?;
    let repo_pb = PathBuf::from(repo_raw);
    let repo_canon = fs::canonicalize(&repo_pb).unwrap_or(repo_pb);
    let repo_name = repo_canon
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_string();
    let workspace_id = val
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let set_name = val
        .get("set")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            set_root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("default")
                .to_string()
        });
    let layout_mode = val
        .get("layout_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("standard")
        .to_string();
    let pillar = val
        .get("pillar")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let lead_role = val
        .get("lead")
        .and_then(|v| v.as_str())
        .unwrap_or("agy")
        .to_string();

    let mut agents = Vec::new();
    if let Some(arr) = val.get("agents").and_then(|v| v.as_array()) {
        for item in arr {
            let role = item
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("worker")
                .to_string();
            let provider = item
                .get("provider")
                .and_then(|v| v.as_str())
                .unwrap_or(&role)
                .to_string();
            let assignment_role = item
                .get("assignment_role")
                .and_then(|v| v.as_str())
                .unwrap_or("worker")
                .to_string();
            let profile = item
                .get("profile")
                .and_then(|v| v.as_str())
                .unwrap_or("trusted")
                .to_string();
            let branch = item
                .get("branch")
                .and_then(|v| v.as_str())
                .unwrap_or("HEAD")
                .to_string();
            agents.push(AgentSlotSummary {
                role,
                provider,
                assignment_role,
                profile,
                branch,
                dirty_count: 0,
            });
        }
    }

    let total_sessions = agents.len() + 1;
    let live_sessions = live_counts.get(&workspace_id).copied().unwrap_or(0);

    Some(WorktreeSetEntry {
        repo_id: String::new(),
        repo_name,
        repo_path: repo_canon,
        workspace_id,
        set_name,
        layout_mode,
        pillar,
        root_path: set_root.to_path_buf(),
        live_sessions,
        total_sessions,
        lead_role,
        agents,
    })
}

fn parse_coordination_task(task_dir: &Path, state_file: &Path) -> Option<CoordinationTaskEntry> {
    let raw = fs::read_to_string(state_file).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let task_id = val
        .get("id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            task_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("task")
                .to_string()
        });
    let workspace_id = val
        .get("workspace_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let stage = val
        .get("stage")
        .and_then(|v| v.as_str())
        .unwrap_or("execute")
        .to_string();
    let status = val
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("prepared")
        .to_string();
    let seam = val
        .get("seam")
        .and_then(|v| v.as_str())
        .unwrap_or("general")
        .to_string();
    let lead = val
        .get("lead")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let objective = val
        .get("objective")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let updated_at = val
        .get("updated_at")
        .or_else(|| val.get("created_at"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut roles = Vec::new();
    if let Some(roles_obj) = val.get("roles").and_then(|v| v.as_object()) {
        for (role_name, role_val) in roles_obj {
            let provider = role_val
                .get("provider")
                .and_then(|v| v.as_str())
                .unwrap_or(role_name)
                .to_string();
            let mut state_str = role_val
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("dispatched")
                .to_string();
            let mut summary = String::new();
            let mut commits = Vec::new();
            let mut blockers = Vec::new();

            let status_file = role_val
                .get("status_json")
                .and_then(|v| v.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| task_dir.join(format!("{role_name}.status.json")));
            if let Ok(s_raw) = fs::read_to_string(&status_file) {
                if let Ok(s_val) = serde_json::from_str::<serde_json::Value>(&s_raw) {
                    if let Some(st) = s_val.get("state").and_then(|v| v.as_str()) {
                        state_str = st.to_string();
                    }
                    if let Some(sum) = s_val.get("summary").and_then(|v| v.as_str()) {
                        summary = sum.to_string();
                    }
                    if let Some(c_arr) = s_val.get("commits").and_then(|v| v.as_array()) {
                        commits = c_arr
                            .iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect();
                    }
                    if let Some(b_arr) = s_val.get("blockers").and_then(|v| v.as_array()) {
                        blockers = b_arr
                            .iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect();
                    }
                }
            }

            roles.push(RoleStatusSummary {
                role: role_name.clone(),
                provider,
                state: state_str,
                summary,
                commits,
                blockers,
            });
        }
    }

    Some(CoordinationTaskEntry {
        task_id,
        workspace_id,
        stage,
        status,
        seam,
        lead,
        objective,
        updated_at,
        roles,
    })
}

pub fn persist_saved_theme(theme_name: &str) -> std::io::Result<()> {
    let dir = config_home();
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("panel-theme"), format!("{theme_name}\n"))
}

pub fn persist_tui_prefs(prefs: &TuiPrefs) -> std::io::Result<()> {
    let dir = config_home();
    save_tui_prefs(&dir, prefs)
}
