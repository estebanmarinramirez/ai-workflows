use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::state::{PillarEntry, RepoEntry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionLiveness {
    Live,
    Saved,
}

impl SessionLiveness {
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Live => "LIVE",
            Self::Saved => "SAVED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub state: SessionLiveness,
    pub provider: String,
    pub session_id: String,
    pub has_provider_sid: bool,
    pub directory: PathBuf,
    pub target_label: String,
    pub workspace_id: Option<String>,
    pub branch: Option<String>,
    pub updated_at: String,
    pub sort_epoch_secs: u64,
    pub title: String,
    pub transcript_path: Option<PathBuf>,
    pub tmux_session: Option<String>,
    pub tmux_panel_session: Option<String>,
    pub role: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub profile: Option<String>,
}

impl SessionRecord {
    pub fn short_sid(&self) -> String {
        let chars: Vec<char> = self.session_id.chars().collect();
        if chars.len() <= 14 {
            self.session_id.clone()
        } else {
            let prefix: String = chars.into_iter().take(13).collect();
            format!("{prefix}...")
        }
    }

    pub fn search_blob(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {}",
            self.state.badge(),
            self.provider,
            self.session_id,
            self.target_label,
            self.directory.display(),
            self.title,
            self.role.as_deref().unwrap_or(""),
            self.branch.as_deref().unwrap_or("")
        )
    }

    pub fn matches_workspace_scope(
        &self,
        repos: &[RepoEntry],
        pillars: &[PillarEntry],
    ) -> bool {
        if self.state == SessionLiveness::Live && self.workspace_id.is_some() {
            let wid = self.workspace_id.as_deref().unwrap_or("");
            if pillars.iter().any(|p| p.workspace_id == wid) {
                return true;
            }
        }
        let dir = &self.directory;
        if dir.as_os_str().is_empty() {
            return false;
        }
        for p in pillars {
            if paths_match_or_nested(dir, &p.checkout_path) {
                return true;
            }
        }
        for r in repos {
            if paths_match_or_nested(dir, &r.local_path) {
                return true;
            }
        }
        false
    }

    pub fn matches_target_directory(&self, target_dir: &Path, alt_dir: Option<&Path>) -> bool {
        if paths_equal_normalized(&self.directory, target_dir) {
            return true;
        }
        if let Some(alt) = alt_dir {
            if paths_equal_normalized(&self.directory, alt) {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone)]
pub struct SessionScanRoots {
    pub agy_brain_dir: PathBuf,
    pub claude_projects_dir: PathBuf,
    pub codex_sessions_dir: PathBuf,
    pub grok_sessions_dir: PathBuf,
    pub freehand_sessions_dir: PathBuf,
}

impl SessionScanRoots {
    pub fn from_home(home: &Path) -> Self {
        let codex_home = env::var("CODEX_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"));

        Self {
            agy_brain_dir: home.join(".gemini/antigravity-cli/brain"),
            claude_projects_dir: home.join(".claude/projects"),
            codex_sessions_dir: codex_home.join("sessions"),
            grok_sessions_dir: home.join(".grok/sessions"),
            freehand_sessions_dir: freehand_sessions_dir(home),
        }
    }
}

fn freehand_sessions_dir(home: &Path) -> PathBuf {
    match env::var("XDG_DATA_HOME") {
        Ok(value) if !value.trim().is_empty() => {
            PathBuf::from(value).join("agent-workspaces/freehand-sessions")
        }
        _ => home.join(".local/share/agent-workspaces/freehand-sessions"),
    }
}

#[derive(Debug, Clone, Default)]
pub struct LiveTmuxPane {
    pub tmux_session: String,
    pub workspace_id: String,
    pub role: String,
    pub provider: String,
    pub provider_session_id: String,
    pub profile: String,
    pub repository: PathBuf,
    pub pillar: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub assignment_role: Option<String>,
    pub branch: Option<String>,
    pub session_path: PathBuf,
    pub activity_epoch: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TmuxLiveState {
    pub panel_sessions_by_wid: HashMap<String, String>,
    pub live_counts_by_wid: HashMap<String, usize>,
    pub live_panes: Vec<LiveTmuxPane>,
}

pub fn query_tmux_live_state() -> TmuxLiveState {
    let mut state = TmuxLiveState::default();
    let fmt = "#{session_name}\t#{@aw_workspace_id}\t#{@aw_role}\t#{@aw_provider}\t#{@aw_provider_session_id}\t#{@aw_profile}\t#{@aw_repository}\t#{@aw_pillar}\t#{@aw_model}\t#{@aw_effort}\t#{@aw_assignment_role}\t#{@aw_branch}\t#{@aw_workdir}\t#{session_path}\t#{session_activity}";
    let Ok(out) = Command::new("tmux")
        .args(["list-sessions", "-F", fmt])
        .output()
    else {
        return state;
    };
    if !out.status.success() {
        return state;
    }

    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let session_name = parts.first().copied().unwrap_or("").trim();
        let wid = parts.get(1).copied().unwrap_or("").trim();
        let role = parts.get(2).copied().unwrap_or("").trim();
        if session_name.is_empty() || wid.is_empty() {
            continue;
        }

        if role == "panel" {
            state
                .panel_sessions_by_wid
                .insert(wid.to_string(), session_name.to_string());
            continue;
        }

        *state.live_counts_by_wid.entry(wid.to_string()).or_insert(0) += 1;

        let provider_raw = parts.get(3).copied().unwrap_or("").trim();
        let provider = if !provider_raw.is_empty() {
            provider_raw.to_string()
        } else {
            infer_provider_from_role(role)
        };
        let provider_sid = parts.get(4).copied().unwrap_or("").trim().to_string();
        let profile = parts.get(5).copied().unwrap_or("").trim().to_string();
        let repo_str = parts.get(6).copied().unwrap_or("").trim();
        let pillar_str = parts.get(7).copied().unwrap_or("").trim();
        let model_str = parts.get(8).copied().unwrap_or("").trim();
        let effort_str = parts.get(9).copied().unwrap_or("").trim();
        let assign_str = parts.get(10).copied().unwrap_or("").trim();
        let branch_str = parts.get(11).copied().unwrap_or("").trim();
        let workdir_str = parts.get(12).copied().unwrap_or("").trim();
        let sess_path_str = parts.get(13).copied().unwrap_or("").trim();
        let path_str = if !workdir_str.is_empty() {
            workdir_str
        } else {
            sess_path_str
        };
        let activity_epoch = parts
            .get(14)
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);

        state.live_panes.push(LiveTmuxPane {
            tmux_session: session_name.to_string(),
            workspace_id: wid.to_string(),
            role: if role.is_empty() {
                "worker".to_string()
            } else {
                role.to_string()
            },
            provider,
            provider_session_id: provider_sid,
            profile: if profile.is_empty() {
                "trusted".to_string()
            } else {
                profile
            },
            repository: PathBuf::from(repo_str),
            pillar: (!pillar_str.is_empty()).then(|| pillar_str.to_string()),
            model: (!model_str.is_empty()).then(|| model_str.to_string()),
            effort: (!effort_str.is_empty()).then(|| effort_str.to_string()),
            assignment_role: (!assign_str.is_empty()).then(|| assign_str.to_string()),
            branch: (!branch_str.is_empty()).then(|| branch_str.to_string()),
            session_path: PathBuf::from(path_str),
            activity_epoch,
        });
    }

    state
}

fn infer_provider_from_role(role: &str) -> String {
    for p in ["agy", "claude", "codex", "grok", "freehand"] {
        if role == p || role.starts_with(&format!("{p}-")) {
            return p.to_string();
        }
    }
    role.to_string()
}

pub fn is_emoji_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1F300..=0x1F5FF
            | 0x1F600..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F700..=0x1F77F
            | 0x1F900..=0x1F9FF
            | 0x1FA70..=0x1FAFF
            | 0x2600..=0x26FF
            | 0x2700..=0x27BF
            | 0xFE0E..=0xFE0F
            | 0x200D
    )
}

pub fn sanitize_no_emoji(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = false;
    for ch in input.chars() {
        if is_emoji_char(ch) {
            continue;
        }
        if ch.is_control() {
            if matches!(ch, '\n' | '\r' | '\t') && !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

pub fn truncate_clean(input: &str, max_chars: usize) -> String {
    let clean = sanitize_no_emoji(input);
    let count = clean.chars().count();
    if count <= max_chars {
        return clean;
    }
    if max_chars <= 3 {
        return clean.chars().take(max_chars).collect();
    }
    let prefix: String = clean.chars().take(max_chars - 3).collect();
    format!("{prefix}...")
}

pub fn scan_saved_sessions(
    roots: &SessionScanRoots,
    known_dirs: &[PathBuf],
    limit_per_provider: usize,
) -> Vec<SessionRecord> {
    let mut out = Vec::new();
    out.extend(scan_agy_sessions(
        &roots.agy_brain_dir,
        known_dirs,
        limit_per_provider,
    ));
    out.extend(scan_claude_sessions(
        &roots.claude_projects_dir,
        limit_per_provider,
    ));
    out.extend(scan_codex_sessions(
        &roots.codex_sessions_dir,
        limit_per_provider,
    ));
    out.extend(scan_grok_sessions(
        &roots.grok_sessions_dir,
        known_dirs,
        limit_per_provider,
    ));
    out.extend(scan_freehand_sessions(
        &roots.freehand_sessions_dir,
        limit_per_provider,
    ));
    out.sort_by(|a, b| {
        b.sort_epoch_secs
            .cmp(&a.sort_epoch_secs)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    out
}

#[derive(Debug, Deserialize)]
struct CliSessionItem {
    provider: String,
    session_id: String,
    #[serde(default)]
    directory: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    title: String,
}

pub fn parse_sessions_list_json(raw: &str) -> Vec<SessionRecord> {
    let Ok(items) = serde_json::from_str::<Vec<CliSessionItem>>(raw) else {
        return Vec::new();
    };
    items
        .into_iter()
        .filter(|i| !i.session_id.trim().is_empty() && !i.provider.trim().is_empty())
        .map(|item| {
            let dir = PathBuf::from(item.directory.trim());
            let target_label = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("-")
                .to_string();
            let clean_updated = sanitize_no_emoji(&item.updated_at);
            SessionRecord {
                state: SessionLiveness::Saved,
                provider: item.provider.trim().to_ascii_lowercase(),
                session_id: item.session_id.trim().to_string(),
                has_provider_sid: true,
                directory: dir,
                target_label,
                workspace_id: None,
                branch: None,
                sort_epoch_secs: parse_iso_approx_epoch(&clean_updated),
                updated_at: format_compact_timestamp(&clean_updated, 0),
                title: truncate_clean(&item.title, 84),
                transcript_path: None,
                tmux_session: None,
                tmux_panel_session: None,
                role: None,
                model: None,
                effort: None,
                profile: None,
            }
        })
        .collect()
}

pub fn build_unified_sessions(
    tmux_live: &TmuxLiveState,
    native_saved: Vec<SessionRecord>,
    cli_saved: Vec<SessionRecord>,
    repos: &[RepoEntry],
    pillars: &[PillarEntry],
) -> Vec<SessionRecord> {
    let mut saved_map: HashMap<(String, String), SessionRecord> = HashMap::new();

    for mut rec in native_saved {
        enrich_session_target(&mut rec, repos, pillars);
        saved_map.insert((rec.provider.clone(), rec.session_id.clone()), rec);
    }
    for mut rec in cli_saved {
        enrich_session_target(&mut rec, repos, pillars);
        let key = (rec.provider.clone(), rec.session_id.clone());
        saved_map
            .entry(key)
            .and_modify(|existing| {
                if existing.title.is_empty() && !rec.title.is_empty() {
                    existing.title = rec.title.clone();
                }
                if existing.directory.as_os_str().is_empty()
                    && !rec.directory.as_os_str().is_empty()
                {
                    existing.directory = rec.directory.clone();
                    existing.target_label = rec.target_label.clone();
                }
            })
            .or_insert(rec);
    }

    let mut consumed_keys: HashSet<(String, String)> = HashSet::new();
    let mut unified = Vec::new();

    for pane in &tmux_live.live_panes {
        let dir = if !pane.session_path.as_os_str().is_empty() {
            pane.session_path.clone()
        } else if let Some(ref p_name) = pane.pillar {
            pillars
                .iter()
                .find(|p| p.name == *p_name)
                .map(|p| p.checkout_path.clone())
                .unwrap_or_else(|| pane.repository.clone())
        } else {
            pane.repository.clone()
        };

        // Match saved session either by explicit @aw_provider_session_id or newest matching dir
        let matched_saved = if !pane.provider_session_id.is_empty() {
            let key = (pane.provider.clone(), pane.provider_session_id.clone());
            consumed_keys.insert(key.clone());
            saved_map.get(&key).cloned()
        } else {
            saved_map
                .values()
                .filter(|s| {
                    s.provider == pane.provider && paths_equal_normalized(&s.directory, &dir)
                })
                .max_by_key(|s| s.sort_epoch_secs)
                .cloned()
                .inspect(|s| {
                    consumed_keys.insert((s.provider.clone(), s.session_id.clone()));
                })
        };

        let (sid, has_sid) = if !pane.provider_session_id.is_empty() {
            (pane.provider_session_id.clone(), true)
        } else if let Some(ref saved) = matched_saved {
            (saved.session_id.clone(), true)
        } else {
            (format!("tmux:{}", pane.role), false)
        };

        let panel_session = tmux_live
            .panel_sessions_by_wid
            .get(&pane.workspace_id)
            .cloned();

        let role_display = pane
            .assignment_role
            .clone()
            .unwrap_or_else(|| pane.role.clone());

        let title = matched_saved
            .as_ref()
            .map(|s| s.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "Active {} pane ({})",
                    role_display.to_ascii_uppercase(),
                    pane.profile
                )
            });

        let sort_epoch = pane
            .activity_epoch
            .max(matched_saved.as_ref().map(|s| s.sort_epoch_secs).unwrap_or(0));

        let updated_at = if sort_epoch > 0 {
            format_epoch_utc(sort_epoch)
        } else {
            matched_saved
                .as_ref()
                .map(|s| s.updated_at.clone())
                .unwrap_or_else(|| "active".to_string())
        };

        let mut record = SessionRecord {
            state: SessionLiveness::Live,
            provider: pane.provider.clone(),
            session_id: sid,
            has_provider_sid: has_sid,
            directory: dir,
            target_label: String::new(),
            workspace_id: Some(pane.workspace_id.clone()),
            branch: pane
                .branch
                .clone()
                .or_else(|| matched_saved.as_ref().and_then(|s| s.branch.clone())),
            updated_at,
            sort_epoch_secs: sort_epoch,
            title,
            transcript_path: matched_saved.and_then(|s| s.transcript_path),
            tmux_session: Some(pane.tmux_session.clone()),
            tmux_panel_session: panel_session,
            role: Some(role_display),
            model: pane.model.clone(),
            effort: pane.effort.clone(),
            profile: Some(pane.profile.clone()),
        };
        enrich_session_target(&mut record, repos, pillars);
        unified.push(record);
    }

    for (key, rec) in saved_map {
        if !consumed_keys.contains(&key) {
            unified.push(rec);
        }
    }

    unified.sort_by(|a, b| {
        let a_live = a.state == SessionLiveness::Live;
        let b_live = b.state == SessionLiveness::Live;
        b_live
            .cmp(&a_live)
            .then_with(|| b.sort_epoch_secs.cmp(&a.sort_epoch_secs))
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    unified
}

fn enrich_session_target(
    rec: &mut SessionRecord,
    repos: &[RepoEntry],
    pillars: &[PillarEntry],
) {
    for p in pillars {
        if paths_match_or_nested(&rec.directory, &p.checkout_path) {
            rec.target_label = format!("pillar/{}", p.name);
            if rec.workspace_id.is_none() {
                rec.workspace_id = Some(p.workspace_id.clone());
            }
            if rec.branch.is_none() {
                rec.branch = Some(p.branch.clone());
            }
            return;
        }
    }
    if let Some(ref wid) = rec.workspace_id {
        if let Some(p) = pillars.iter().find(|p| &p.workspace_id == wid) {
            rec.target_label = format!("pillar/{}", p.name);
            if rec.branch.is_none() {
                rec.branch = Some(p.branch.clone());
            }
            return;
        }
    }
    for r in repos {
        if paths_match_or_nested(&rec.directory, &r.local_path) {
            rec.target_label = r.name.clone();
            if rec.branch.is_none() {
                rec.branch = Some(r.branch.clone());
            }
            return;
        }
    }
    if rec.target_label.is_empty() || rec.target_label == "-" {
        rec.target_label = rec
            .directory
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("external")
            .to_string();
    }
}

fn scan_agy_sessions(
    brain_dir: &Path,
    known_dirs: &[PathBuf],
    limit: usize,
) -> Vec<SessionRecord> {
    let Ok(entries) = fs::read_dir(brain_dir) else {
        return Vec::new();
    };
    let mut candidates: Vec<(u64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir_path = entry.path();
        let Some(uuid) = dir_path
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToString::to_string)
        else {
            continue;
        };
        let transcript = dir_path.join(".system_generated/logs/transcript.jsonl");
        if let Ok(meta) = fs::metadata(&transcript) {
            if meta.is_file() {
                let mtime = mtime_secs(&meta);
                candidates.push((mtime, uuid, transcript));
            }
        }
    }
    candidates.sort_by_key(|b| std::cmp::Reverse(b.0));
    candidates.truncate(limit);

    let mut records = Vec::with_capacity(candidates.len());
    for (mtime, uuid, transcript_path) in candidates {
        if let Some(rec) = parse_agy_transcript(&uuid, &transcript_path, mtime, known_dirs) {
            records.push(rec);
        }
    }
    records
}

fn parse_agy_transcript(
    uuid: &str,
    transcript_path: &Path,
    mtime: u64,
    known_dirs: &[PathBuf],
) -> Option<SessionRecord> {
    let file = File::open(transcript_path).ok()?;
    let reader = BufReader::new(file);

    let mut directory = PathBuf::new();
    let mut title = String::new();
    let mut last_created_at = String::new();

    for line_res in reader.lines().take(25) {
        let Ok(line) = line_res else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if let Some(ts) = val.get("created_at").and_then(|v| v.as_str()) {
            if !ts.is_empty() {
                last_created_at = ts.to_string();
            }
        }
        let step_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let content = val.get("content").and_then(|v| v.as_str()).unwrap_or("");

        if directory.as_os_str().is_empty() && !content.is_empty() {
            if let Some(dir) = extract_agy_workspace_dir(content, known_dirs) {
                directory = dir;
            }
        }

        if title.is_empty() && !content.is_empty() {
            if let Some(req) = extract_tag_inner(content, "<USER_REQUEST>", "</USER_REQUEST>") {
                let candidate = first_meaningful_line(req);
                if !candidate.is_empty() {
                    title = candidate;
                }
            } else if step_type == "USER_INPUT" {
                let stripped = strip_system_blocks(content);
                let candidate = first_meaningful_line(&stripped);
                if !candidate.is_empty() {
                    title = candidate;
                }
            } else if content.contains("Your assignment") {
                if let Some(idx) = content.find("Your assignment") {
                    let after = &content[idx..];
                    let candidate = after
                        .lines()
                        .skip(1)
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.starts_with('<'))
                        .unwrap_or("Antigravity session");
                    title = candidate.to_string();
                }
            }
        }
    }

    if title.is_empty() {
        title = "Antigravity conversation".to_string();
    }

    let sort_epoch = if mtime > 0 {
        mtime
    } else {
        parse_iso_approx_epoch(&last_created_at)
    };
    let updated_at = format_compact_timestamp(&last_created_at, sort_epoch);
    let target_label = directory
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("agy")
        .to_string();

    Some(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "agy".to_string(),
        session_id: uuid.to_string(),
        has_provider_sid: true,
        directory,
        target_label,
        workspace_id: None,
        branch: None,
        updated_at,
        sort_epoch_secs: sort_epoch,
        title: truncate_clean(&title, 84),
        transcript_path: Some(transcript_path.to_path_buf()),
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model: None,
        effort: None,
        profile: None,
    })
}

fn extract_agy_workspace_dir(content: &str, known_dirs: &[PathBuf]) -> Option<PathBuf> {
    // Check explicit markers first
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Command Working Directory:") {
            let p = rest.trim();
            if p.starts_with('/') {
                return Some(PathBuf::from(p));
            }
        }
    }
    if let Some(idx) = content.find("Active Workspaces:") {
        for line in content[idx..].lines().skip(1).take(5) {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("- ") {
                let p = rest.trim();
                if p.starts_with('/') {
                    return Some(PathBuf::from(p));
                }
            } else if !trimmed.is_empty() {
                break;
            }
        }
    }
    // Check if any known pillar/repo path is directly referenced in the brief/prompt
    for kd in known_dirs {
        let s = kd.to_string_lossy();
        if s.len() > 4 && content.contains(s.as_ref()) {
            return Some(kd.clone());
        }
    }
    // Check backticked absolute path after "in `"
    if let Some(idx) = content.find("in `/") {
        let start = idx + 4;
        if let Some(end_rel) = content[start..].find('`') {
            let candidate = &content[start..start + end_rel];
            if candidate.starts_with('/') {
                return Some(PathBuf::from(candidate));
            }
        }
    }
    None
}

fn extract_tag_inner<'a>(text: &'a str, open_tag: &str, close_tag: &str) -> Option<&'a str> {
    let start = text.find(open_tag)? + open_tag.len();
    let rest = &text[start..];
    let end = rest.find(close_tag).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

fn strip_system_blocks(text: &str) -> String {
    let mut remaining = text;
    let mut out = String::new();
    while let Some(start) = remaining.find("<SYSTEM_MESSAGE>") {
        out.push_str(&remaining[..start]);
        if let Some(end) = remaining[start..].find("</SYSTEM_MESSAGE>") {
            remaining = &remaining[start + end + "</SYSTEM_MESSAGE>".len()..];
        } else {
            remaining = "";
            break;
        }
    }
    out.push_str(remaining);
    out
}

fn first_meaningful_line(text: &str) -> String {
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("The following is a <SYSTEM_MESSAGE>")
            || t.starts_with("<SYSTEM_MESSAGE>")
            || t.starts_with("</SYSTEM_MESSAGE>")
        {
            continue;
        }
        return t.to_string();
    }
    String::new()
}

fn scan_claude_sessions(projects_dir: &Path, limit: usize) -> Vec<SessionRecord> {
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    collect_jsonl_files(projects_dir, 0, 2, &mut files);
    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    files.truncate(limit);

    let mut out = Vec::with_capacity(files.len());
    for (mtime, path) in files {
        if let Some(rec) = parse_claude_jsonl(&path, mtime) {
            out.push(rec);
        }
    }
    out
}

fn parse_claude_jsonl(path: &Path, mtime: u64) -> Option<SessionRecord> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut session_id = String::new();
    let mut directory = PathBuf::new();
    let mut timestamp = String::new();
    let mut title = String::new();

    for line_res in reader.lines().take(35) {
        let Ok(line) = line_res else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if session_id.is_empty() {
            if let Some(sid) = val.get("sessionId").and_then(|v| v.as_str()) {
                if !sid.trim().is_empty() {
                    session_id = sid.trim().to_string();
                }
            }
        }
        if directory.as_os_str().is_empty() {
            if let Some(cwd) = val.get("cwd").and_then(|v| v.as_str()) {
                if !cwd.trim().is_empty() {
                    directory = PathBuf::from(cwd.trim());
                }
            } else if let Some(wd) = val
                .pointer("/attachment/snapshot/workingDirectory")
                .and_then(|v| v.as_str())
            {
                if !wd.trim().is_empty() {
                    directory = PathBuf::from(wd.trim());
                }
            }
        }
        if let Some(ts) = val.get("timestamp").and_then(|v| v.as_str()) {
            if !ts.is_empty() {
                timestamp = ts.to_string();
            }
        }
        if title.is_empty() && val.get("type").and_then(|v| v.as_str()) == Some("user") {
            if let Some(msg) = val.get("message") {
                title = extract_message_text(msg);
            }
        }
        if !session_id.is_empty() && !directory.as_os_str().is_empty() && !title.is_empty() {
            break;
        }
    }

    if session_id.is_empty() {
        session_id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
    }
    if session_id.is_empty() {
        return None;
    }
    if title.is_empty() {
        title = "Claude Code session".to_string();
    }
    let sort_epoch = if mtime > 0 {
        mtime
    } else {
        parse_iso_approx_epoch(&timestamp)
    };

    Some(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "claude".to_string(),
        session_id,
        has_provider_sid: true,
        target_label: directory
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("claude")
            .to_string(),
        directory,
        workspace_id: None,
        branch: None,
        updated_at: format_compact_timestamp(&timestamp, sort_epoch),
        sort_epoch_secs: sort_epoch,
        title: truncate_clean(&title, 84),
        transcript_path: Some(path.to_path_buf()),
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model: None,
        effort: None,
        profile: None,
    })
}

fn extract_message_text(msg: &serde_json::Value) -> String {
    if let Some(s) = msg.get("content").and_then(|v| v.as_str()) {
        return first_meaningful_line(s);
    }
    if let Some(arr) = msg.get("content").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                let line = first_meaningful_line(txt);
                if !line.is_empty() {
                    return line;
                }
            }
        }
    }
    String::new()
}

fn scan_codex_sessions(sessions_dir: &Path, limit: usize) -> Vec<SessionRecord> {
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    collect_jsonl_files(sessions_dir, 0, 4, &mut files);
    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    files.truncate(limit);

    let mut out = Vec::with_capacity(files.len());
    for (mtime, path) in files {
        if let Some(rec) = parse_codex_jsonl(&path, mtime) {
            out.push(rec);
        }
    }
    out
}

fn parse_codex_jsonl(path: &Path, mtime: u64) -> Option<SessionRecord> {
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut session_id = String::new();
    let mut directory = PathBuf::new();
    let mut timestamp = String::new();
    let mut title = String::new();
    let mut branch = None;

    for (idx, line_res) in reader.lines().take(35).enumerate() {
        let Ok(line) = line_res else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let ev_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if idx == 0 && ev_type == "session_meta" {
            if let Some(payload) = val.get("payload") {
                if let Some(sid) = payload
                    .get("session_id")
                    .or_else(|| payload.get("id"))
                    .and_then(|v| v.as_str())
                {
                    session_id = sid.trim().to_string();
                }
                if let Some(cwd) = payload.get("cwd").and_then(|v| v.as_str()) {
                    if !cwd.trim().is_empty() {
                        directory = PathBuf::from(cwd.trim());
                    }
                }
                if let Some(ts) = payload
                    .get("timestamp")
                    .and_then(|v| v.as_str())
                    .or_else(|| val.get("timestamp").and_then(|v| v.as_str()))
                {
                    timestamp = ts.to_string();
                }
                if let Some(br) = payload.pointer("/git/branch").and_then(|v| v.as_str()) {
                    if !br.is_empty() {
                        branch = Some(br.to_string());
                    }
                }
            }
        } else if ev_type == "turn_context" {
            if let Some(cwd) = val.pointer("/payload/cwd").and_then(|v| v.as_str()) {
                if !cwd.trim().is_empty() {
                    directory = PathBuf::from(cwd.trim());
                }
            }
        } else if title.is_empty() {
            if ev_type == "event_msg"
                && val.pointer("/payload/type").and_then(|v| v.as_str()) == Some("user_message")
            {
                if let Some(msg) = val.pointer("/payload/message").and_then(|v| v.as_str()) {
                    title = first_meaningful_line(msg);
                }
            } else if ev_type == "response_item"
                && val.pointer("/payload/role").and_then(|v| v.as_str()) == Some("user")
            {
                if let Some(arr) = val.pointer("/payload/content").and_then(|v| v.as_array()) {
                    for item in arr {
                        if let Some(txt) = item
                            .get("text")
                            .or_else(|| item.get("input_text"))
                            .and_then(|v| v.as_str())
                        {
                            if !txt.contains("<environment_context>") && !txt.starts_with("# AGENTS")
                            {
                                let line = first_meaningful_line(txt);
                                if !line.is_empty() {
                                    title = line;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if session_id.is_empty() || directory.as_os_str().is_empty() {
        return None;
    }
    if title.is_empty() {
        title = "Codex interactive session".to_string();
    }
    let sort_epoch = if mtime > 0 {
        mtime
    } else {
        parse_iso_approx_epoch(&timestamp)
    };

    Some(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "codex".to_string(),
        session_id,
        has_provider_sid: true,
        target_label: directory
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("codex")
            .to_string(),
        directory,
        workspace_id: None,
        branch,
        updated_at: format_compact_timestamp(&timestamp, sort_epoch),
        sort_epoch_secs: sort_epoch,
        title: truncate_clean(&title, 84),
        transcript_path: Some(path.to_path_buf()),
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model: None,
        effort: None,
        profile: None,
    })
}

fn scan_freehand_sessions(root: &Path, limit: usize) -> Vec<SessionRecord> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut session_dirs: Vec<(u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() || !path.join("meta.json").is_file() {
            continue;
        }
        session_dirs.push((mtime_secs(&meta), path));
    }
    session_dirs.sort_by_key(|item| std::cmp::Reverse(item.0));
    session_dirs.truncate(limit);
    session_dirs
        .into_iter()
        .filter_map(|(mtime, dir)| parse_freehand_session_dir(&dir, mtime))
        .collect()
}

fn parse_freehand_session_dir(session_dir: &Path, mtime: u64) -> Option<SessionRecord> {
    let dir_sid = session_dir.file_name().and_then(|s| s.to_str())?.to_string();
    let meta_path = session_dir.join("meta.json");
    let raw = fs::read_to_string(&meta_path).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if !val.is_object() {
        return None;
    }
    let session_id = val
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(dir_sid.as_str())
        .to_string();
    let cwd = val.get("cwd").and_then(|v| v.as_str()).unwrap_or("").trim();
    let directory = if cwd.is_empty() {
        PathBuf::new()
    } else {
        PathBuf::from(cwd)
    };
    let mut title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    if title.is_empty() {
        title = "Freehand session".to_string();
    }
    let updated_iso = val
        .get("updated_at")
        .or_else(|| val.get("created_at"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let iso_epoch = parse_iso_approx_epoch(&updated_iso);
    let sort_epoch = if iso_epoch > 0 { iso_epoch } else { mtime };
    let model = val
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let profile = val
        .get("profile")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let transcript = session_dir.join("transcript.json");
    let transcript_path = if transcript.is_file() {
        Some(transcript)
    } else {
        Some(meta_path)
    };
    Some(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "freehand".to_string(),
        session_id,
        has_provider_sid: true,
        target_label: directory
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("freehand")
            .to_string(),
        directory,
        workspace_id: None,
        branch: None,
        updated_at: format_compact_timestamp(&updated_iso, sort_epoch),
        sort_epoch_secs: sort_epoch,
        title: truncate_clean(&title, 84),
        transcript_path,
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model,
        effort: None,
        profile,
    })
}

fn scan_grok_sessions(
    grok_dir: &Path,
    known_dirs: &[PathBuf],
    limit: usize,
) -> Vec<SessionRecord> {
    let Ok(entries) = fs::read_dir(grok_dir) else {
        return Vec::new();
    };

    let mut matching_project_dirs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut other_project_dirs: Vec<(PathBuf, PathBuf)> = Vec::new();

    for entry in entries.flatten() {
        let encoded_path = entry.path();
        let Some(encoded_name) = encoded_path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let decoded = PathBuf::from(percent_decode(encoded_name));
        let is_known = known_dirs
            .iter()
            .any(|kd| paths_match_or_nested(&decoded, kd));
        if is_known {
            matching_project_dirs.push((encoded_path, decoded));
        } else if other_project_dirs.len() < limit * 2 {
            other_project_dirs.push((encoded_path, decoded));
        }
    }

    let mut session_dirs: Vec<(u64, PathBuf, PathBuf)> = Vec::new();
    for (proj_dir, decoded_cwd) in matching_project_dirs
        .into_iter()
        .chain(other_project_dirs.into_iter().take(36))
    {
        let Ok(sub_entries) = fs::read_dir(&proj_dir) else {
            continue;
        };
        for sub in sub_entries.flatten() {
            let sid_dir = sub.path();
            if let Ok(meta) = sub.metadata() {
                if meta.is_dir() {
                    session_dirs.push((mtime_secs(&meta), sid_dir, decoded_cwd.clone()));
                }
            }
        }
    }

    session_dirs.sort_by_key(|b| std::cmp::Reverse(b.0));
    session_dirs.truncate(limit);

    let mut out = Vec::with_capacity(session_dirs.len());
    for (mtime, sid_dir, fallback_cwd) in session_dirs {
        if let Some(rec) = parse_grok_session_dir(&sid_dir, &fallback_cwd, mtime) {
            out.push(rec);
        }
    }
    out
}

fn parse_grok_session_dir(
    sid_dir: &Path,
    fallback_cwd: &Path,
    mtime: u64,
) -> Option<SessionRecord> {
    let dir_sid = sid_dir.file_name().and_then(|s| s.to_str())?.to_string();
    if dir_sid.starts_with('.') {
        return None;
    }

    let summary_path = sid_dir.join("summary.json");
    let mut session_id = dir_sid;
    let mut directory = fallback_cwd.to_path_buf();
    let mut title = String::new();
    let mut updated_iso = String::new();
    let mut model = None;
    let mut effort = None;

    if let Ok(raw) = fs::read_to_string(&summary_path) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(id) = val.pointer("/info/id").and_then(|v| v.as_str()) {
                if !id.trim().is_empty() {
                    session_id = id.trim().to_string();
                }
            }
            if let Some(cwd) = val.pointer("/info/cwd").and_then(|v| v.as_str()) {
                if !cwd.trim().is_empty() {
                    directory = PathBuf::from(cwd.trim());
                }
            }
            if let Some(t) = val
                .get("generated_title")
                .or_else(|| val.get("session_summary"))
                .and_then(|v| v.as_str())
            {
                title = first_meaningful_line(t);
            }
            if let Some(ts) = val
                .get("updated_at")
                .or_else(|| val.get("last_active_at"))
                .or_else(|| val.get("created_at"))
                .and_then(|v| v.as_str())
            {
                updated_iso = ts.to_string();
            }
            model = val
                .get("current_model_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            effort = val
                .get("reasoning_effort")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
        }
    }

    if title.is_empty() {
        title = "Grok Build session".to_string();
    }
    let sort_epoch = if mtime > 0 {
        mtime
    } else {
        parse_iso_approx_epoch(&updated_iso)
    };
    let chat_hist = sid_dir.join("chat_history.jsonl");
    let transcript = if chat_hist.is_file() {
        Some(chat_hist)
    } else if summary_path.is_file() {
        Some(summary_path)
    } else {
        Some(sid_dir.to_path_buf())
    };

    Some(SessionRecord {
        state: SessionLiveness::Saved,
        provider: "grok".to_string(),
        session_id,
        has_provider_sid: true,
        target_label: directory
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("grok")
            .to_string(),
        directory,
        workspace_id: None,
        branch: None,
        updated_at: format_compact_timestamp(&updated_iso, sort_epoch),
        sort_epoch_secs: sort_epoch,
        title: truncate_clean(&title, 84),
        transcript_path: transcript,
        tmux_session: None,
        tmux_panel_session: None,
        role: None,
        model,
        effort,
        profile: None,
    })
}

fn collect_jsonl_files(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<(u64, PathBuf)>) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_jsonl_files(&path, depth + 1, max_depth, out);
        } else if meta.is_file() && path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            out.push((mtime_secs(&meta), path));
        }
    }
}

fn mtime_secs(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn paths_equal_normalized(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let na = normalize_macos_private_tmp(a);
    let nb = normalize_macos_private_tmp(b);
    na == nb
}

pub fn paths_match_or_nested(candidate: &Path, root: &Path) -> bool {
    if root.as_os_str().is_empty() || candidate.as_os_str().is_empty() {
        return false;
    }
    let nc = normalize_macos_private_tmp(candidate);
    let nr = normalize_macos_private_tmp(root);
    nc == nr || nc.starts_with(&nr)
}

fn normalize_macos_private_tmp(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    let trimmed = s.trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("/private/tmp") {
        if rest.is_empty() {
            return PathBuf::from("/tmp");
        } else if rest.starts_with('/') {
            return PathBuf::from(format!("/tmp{rest}"));
        }
    }
    if let Some(rest) = trimmed.strip_prefix("/private/var") {
        if rest.starts_with('/') {
            return PathBuf::from(format!("/var{rest}"));
        }
    }
    PathBuf::from(trimmed)
}

fn format_compact_timestamp(iso: &str, epoch_secs: u64) -> String {
    let trimmed = iso.trim();
    if trimmed.len() >= 16 && trimmed.as_bytes().get(4) == Some(&b'-') {
        // YYYY-MM-DDTHH:MM... -> YYYY-MM-DD HH:MM
        let date_part = &trimmed[..10];
        let time_part = &trimmed[11..16];
        return format!("{date_part} {time_part}");
    }
    if epoch_secs > 0 {
        return format_epoch_utc(epoch_secs);
    }
    if trimmed.is_empty() {
        "-".to_string()
    } else {
        truncate_clean(trimmed, 16)
    }
}

pub fn format_epoch_utc(epoch_secs: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(epoch_secs);
    if now >= epoch_secs {
        let delta = now - epoch_secs;
        if delta < 60 {
            return format!("{delta}s ago");
        } else if delta < 3600 {
            return format!("{}m ago", delta / 60);
        } else if delta < 86_400 {
            return format!("{}h ago", delta / 3600);
        } else if delta < 86_400 * 14 {
            return format!("{}d ago", delta / 86_400);
        }
    }
    // Howard Hinnant civil-from-days algorithm for exact UTC YYYY-MM-DD HH:MM
    let days = (epoch_secs / 86_400) as i64;
    let rem = epoch_secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}")
}

fn parse_iso_approx_epoch(iso: &str) -> u64 {
    // Parse YYYY-MM-DDTHH:MM:SS for fallback sorting when file mtime is unavailable
    let b = iso.trim().as_bytes();
    if b.len() < 16 || b[4] != b'-' || b[7] != b'-' {
        return 0;
    }
    let year = std::str::from_utf8(&b[0..4]).ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let month = std::str::from_utf8(&b[5..7]).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1);
    let day = std::str::from_utf8(&b[8..10]).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1);
    let hour = std::str::from_utf8(&b[11..13]).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let min = std::str::from_utf8(&b[14..16]).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let sec = if b.len() >= 19 && b[16] == b':' {
        std::str::from_utf8(&b[17..19]).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)
    } else {
        0
    };
    if year < 1970 {
        return 0;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 {
        0
    } else {
        (days as u64) * 86_400 + hour * 3600 + min * 60 + sec
    }
}
