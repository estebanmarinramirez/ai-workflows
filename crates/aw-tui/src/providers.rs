use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const PREFERRED_PROVIDER_ORDER: [&str; 5] = ["agy", "claude", "codex", "grok", "freehand"];

pub const PERMISSION_PROFILES: [&str; 5] = [
    "pillar-writer",
    "trusted",
    "safe",
    "pillar-reader",
    "yolo",
];

pub const STANDARD_EFFORTS: [&str; 6] = ["default", "low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModelSpec {
    pub id: String,
    #[serde(default)]
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSpec {
    pub id: String,
    pub label: String,
    pub executable: String,
    pub installed: bool,
    pub default_model: String,
    pub default_effort: String,
    pub models: Vec<ProviderModelSpec>,
    pub profiles: BTreeMap<String, Vec<String>>,
}

impl ProviderSpec {
    pub fn short_badge(&self) -> String {
        self.id.to_ascii_uppercase()
    }

    pub fn profile_flags_summary(&self, profile: &str) -> String {
        if let Some(flags) = self.profiles.get(profile) {
            if !flags.is_empty() {
                return flags.join(" ");
            }
        }
        "(provider default flags)".to_string()
    }

    pub fn profile_explanation(&self, profile: &str) -> String {
        let flags = self.profile_flags_summary(profile);
        let desc = match profile {
            "pillar-writer" => "Scoped write access inside persistent pillar checkout",
            "trusted" => "Accept edits inside isolated workspace checkout",
            "safe" => "Plan/sandboxed mode with interactive approval prompts",
            "pillar-reader" => "Read-only inspection mode (edits disallowed)",
            "yolo" => "Full permission bypass for autonomous execution",
            _ => "Custom provider profile",
        };
        format!("{desc} :: {flags}")
    }

    pub fn efforts_for_model(&self, model_id: &str) -> Vec<String> {
        let mut out = vec!["default".to_string()];
        if let Some(m) = self.models.iter().find(|m| m.id == model_id) {
            for eff in &m.efforts {
                if !out.iter().any(|x| x == eff) {
                    out.push(eff.clone());
                }
            }
        } else {
            for eff in STANDARD_EFFORTS {
                if !out.iter().any(|x| x == eff) {
                    out.push(eff.to_string());
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TuiPrefs {
    #[serde(default)]
    pub last_provider: Option<String>,
    #[serde(default)]
    pub last_mode: Option<String>,
    #[serde(default)]
    pub last_profile: Option<String>,
    #[serde(default)]
    pub model_by_provider: BTreeMap<String, String>,
    #[serde(default)]
    pub effort_by_provider: BTreeMap<String, String>,
}

pub fn load_tui_prefs(cfg_home: &Path) -> TuiPrefs {
    let path = cfg_home.join("tui-prefs.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return TuiPrefs::default();
    };
    serde_json::from_str::<TuiPrefs>(&raw).unwrap_or_default()
}

pub fn save_tui_prefs(cfg_home: &Path, prefs: &TuiPrefs) -> std::io::Result<()> {
    fs::create_dir_all(cfg_home)?;
    let path = cfg_home.join("tui-prefs.json");
    let payload = serde_json::to_string_pretty(prefs).map_err(std::io::Error::other)?;
    fs::write(path, format!("{payload}\n"))
}

#[derive(Debug, Deserialize)]
struct RawProviderManifest {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    executable: String,
    #[serde(default)]
    fresh: Vec<String>,
    #[serde(default)]
    profiles: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    models: Vec<ProviderModelSpec>,
}

pub fn candidate_bin_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let priority = [
        home.join(".local/bin"),
        home.join(".local/share/mise/shims"),
        home.join(".cargo/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    for p in priority {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if let Ok(path_var) = env::var("PATH") {
        for entry in env::split_paths(&path_var) {
            if !entry.as_os_str().is_empty() && !dirs.contains(&entry) {
                dirs.push(entry);
            }
        }
    }
    dirs
}

pub fn is_executable_available(executable: &str, search_dirs: &[PathBuf]) -> bool {
    if executable.trim().is_empty() {
        return false;
    }
    let exe_path = Path::new(executable);
    if exe_path.is_absolute() {
        return is_executable_file(exe_path);
    }
    for dir in search_dirs {
        let candidate = dir.join(executable);
        if is_executable_file(&candidate) {
            return true;
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn builtin_provider_catalog() -> Vec<ProviderSpec> {
    let std_efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();

    let agy_models = [
        "claude-sonnet-5-5-high",
        "claude-opus-5-5-high",
        "gemini-4-hydrogen-high",
        "gemini-4-neon-high",
        "gemini-4-carbon-high",
        "gemini-3.8-flash-high",
        "gpt-oss-120b-medium",
    ]
    .into_iter()
    .map(|id| ProviderModelSpec {
        id: id.to_string(),
        efforts: std_efforts.clone(),
    })
    .collect();

    let mut agy_profiles = BTreeMap::new();
    agy_profiles.insert(
        "pillar-writer".to_string(),
        vec!["--mode".to_string(), "accept-edits".to_string()],
    );
    agy_profiles.insert(
        "trusted".to_string(),
        vec!["--mode".to_string(), "accept-edits".to_string()],
    );
    agy_profiles.insert(
        "safe".to_string(),
        vec![
            "--mode".to_string(),
            "plan".to_string(),
            "--sandbox".to_string(),
        ],
    );
    agy_profiles.insert(
        "pillar-reader".to_string(),
        vec![
            "--mode".to_string(),
            "plan".to_string(),
            "--sandbox".to_string(),
        ],
    );
    agy_profiles.insert(
        "yolo".to_string(),
        vec!["--dangerously-skip-permissions".to_string()],
    );

    let claude_models = [
        "opus",
        "sonnet",
        "fable",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "haiku",
    ]
    .into_iter()
    .map(|id| ProviderModelSpec {
        id: id.to_string(),
        efforts: if id == "haiku" {
            vec!["default".to_string()]
        } else {
            std_efforts.clone()
        },
    })
    .collect();

    let mut claude_profiles = BTreeMap::new();
    claude_profiles.insert(
        "pillar-writer".to_string(),
        vec!["--permission-mode".to_string(), "acceptEdits".to_string()],
    );
    claude_profiles.insert(
        "trusted".to_string(),
        vec!["--permission-mode".to_string(), "acceptEdits".to_string()],
    );
    claude_profiles.insert(
        "safe".to_string(),
        vec!["--permission-mode".to_string(), "manual".to_string()],
    );
    claude_profiles.insert(
        "pillar-reader".to_string(),
        vec![
            "--permission-mode".to_string(),
            "plan".to_string(),
            "--disallowedTools".to_string(),
            "Bash,Edit,Write".to_string(),
        ],
    );
    claude_profiles.insert(
        "yolo".to_string(),
        vec![
            "--permission-mode".to_string(),
            "bypassPermissions".to_string(),
        ],
    );

    let codex_models = [
        "gpt-6.1-sol",
        "gpt-6-astra",
        "gpt-6-sol",
        "gpt-6-luna",
        "gpt-5.6-sol",
    ]
    .into_iter()
    .map(|id| ProviderModelSpec {
        id: id.to_string(),
        efforts: std_efforts.clone(),
    })
    .collect();

    let mut codex_profiles = BTreeMap::new();
    codex_profiles.insert(
        "pillar-writer".to_string(),
        vec![
            "--sandbox".to_string(),
            "workspace-write".to_string(),
            "--ask-for-approval".to_string(),
            "on-request".to_string(),
        ],
    );
    codex_profiles.insert("trusted".to_string(), vec!["--approve-for-me".to_string()]);
    codex_profiles.insert(
        "safe".to_string(),
        vec![
            "--sandbox".to_string(),
            "workspace-write".to_string(),
            "--ask-for-approval".to_string(),
            "on-request".to_string(),
        ],
    );
    codex_profiles.insert(
        "pillar-reader".to_string(),
        vec!["--sandbox".to_string(), "read-only".to_string()],
    );
    codex_profiles.insert(
        "yolo".to_string(),
        vec!["--dangerously-bypass-approvals-and-sandbox".to_string()],
    );

    let grok_efforts: Vec<String> = ["low", "medium", "high", "xhigh"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let grok_models = ["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"]
        .into_iter()
        .map(|id| ProviderModelSpec {
            id: id.to_string(),
            efforts: grok_efforts.clone(),
        })
        .collect();

    let mut grok_profiles = BTreeMap::new();
    grok_profiles.insert(
        "pillar-writer".to_string(),
        vec!["--permission-mode".to_string(), "acceptEdits".to_string()],
    );
    grok_profiles.insert(
        "trusted".to_string(),
        vec!["--permission-mode".to_string(), "acceptEdits".to_string()],
    );
    grok_profiles.insert(
        "safe".to_string(),
        vec!["--permission-mode".to_string(), "default".to_string()],
    );
    grok_profiles.insert(
        "pillar-reader".to_string(),
        vec!["--permission-mode".to_string(), "plan".to_string()],
    );
    grok_profiles.insert(
        "yolo".to_string(),
        vec![
            "--permission-mode".to_string(),
            "bypassPermissions".to_string(),
        ],
    );

    vec![
        ProviderSpec {
            id: "agy".to_string(),
            label: "Antigravity".to_string(),
            executable: "agy".to_string(),
            installed: false,
            default_model: "claude-sonnet-5-5-high".to_string(),
            default_effort: "high".to_string(),
            models: agy_models,
            profiles: agy_profiles,
        },
        ProviderSpec {
            id: "claude".to_string(),
            label: "Claude Code".to_string(),
            executable: "claude".to_string(),
            installed: false,
            default_model: "opus".to_string(),
            default_effort: "high".to_string(),
            models: claude_models,
            profiles: claude_profiles,
        },
        ProviderSpec {
            id: "codex".to_string(),
            label: "Codex".to_string(),
            executable: "codex".to_string(),
            installed: false,
            default_model: "gpt-6.1-sol".to_string(),
            default_effort: "high".to_string(),
            models: codex_models,
            profiles: codex_profiles,
        },
        ProviderSpec {
            id: "grok".to_string(),
            label: "Grok Build".to_string(),
            executable: "grok".to_string(),
            installed: false,
            default_model: "grok-4.7".to_string(),
            default_effort: "high".to_string(),
            models: grok_models,
            profiles: grok_profiles,
        },
        freehand_provider_spec(),
    ]
}

fn freehand_provider_spec() -> ProviderSpec {
    let efforts: Vec<String> = ["low", "medium", "high", "xhigh"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let models = [
        "grok-4.7",
        "claude-opus-5-5",
        "gpt-6-astra",
        "gemini-4-carbon",
        "mlx-qwen3.6-27b",
    ]
    .into_iter()
    .map(|id| ProviderModelSpec {
        id: id.to_string(),
        efforts: efforts.clone(),
    })
    .collect();
    let mut profiles = BTreeMap::new();
    for profile in ["safe", "trusted", "yolo", "pillar-writer", "pillar-reader"] {
        profiles.insert(
            profile.to_string(),
            vec!["--profile".to_string(), profile.to_string()],
        );
    }
    ProviderSpec {
        id: "freehand".to_string(),
        label: "Freehand (Bitter Lesson)".to_string(),
        executable: "freehand".to_string(),
        installed: false,
        default_model: "grok-4.7".to_string(),
        default_effort: "xhigh".to_string(),
        models,
        profiles,
    }
}

pub fn discover_providers(
    cfg_home: &Path,
    aw_root: Option<&Path>,
    home: &Path,
) -> Vec<ProviderSpec> {
    let search_dirs = candidate_bin_dirs(home);
    let mut by_id: BTreeMap<String, ProviderSpec> = builtin_provider_catalog()
        .into_iter()
        .map(|p| (p.id.clone(), p))
        .collect();

    let mut manifest_dirs = Vec::new();
    if let Some(root) = aw_root {
        manifest_dirs.push(root.join("config/providers"));
    }
    manifest_dirs.push(cfg_home.join("providers"));

    for dir in manifest_dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw_str) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<RawProviderManifest>(&raw_str) else {
                continue;
            };
            let id = manifest.id.trim().to_string();
            if id.is_empty() {
                continue;
            }
            let fallback = by_id.get(&id).cloned();
            let executable = if !manifest.executable.trim().is_empty() {
                manifest.executable.trim().to_string()
            } else {
                fallback
                    .as_ref()
                    .map(|f| f.executable.clone())
                    .unwrap_or_else(|| id.clone())
            };
            let label = if !manifest.label.trim().is_empty() {
                manifest.label.trim().to_string()
            } else {
                fallback
                    .as_ref()
                    .map(|f| f.label.clone())
                    .unwrap_or_else(|| id.clone())
            };
            let (fresh_model, fresh_effort) = extract_fresh_defaults(&manifest.fresh);
            let models = if !manifest.models.is_empty() {
                manifest.models
            } else {
                fallback
                    .as_ref()
                    .map(|f| f.models.clone())
                    .unwrap_or_default()
            };
            let default_model = fresh_model
                .or_else(|| models.first().map(|m| m.id.clone()))
                .or_else(|| fallback.as_ref().map(|f| f.default_model.clone()))
                .unwrap_or_else(|| "default".to_string());
            let default_effort = fresh_effort
                .or_else(|| fallback.as_ref().map(|f| f.default_effort.clone()))
                .unwrap_or_else(|| "default".to_string());
            let profiles = if !manifest.profiles.is_empty() {
                manifest.profiles
            } else {
                fallback
                    .as_ref()
                    .map(|f| f.profiles.clone())
                    .unwrap_or_default()
            };

            by_id.insert(
                id.clone(),
                ProviderSpec {
                    id,
                    label,
                    executable,
                    installed: false,
                    default_model,
                    default_effort,
                    models,
                    profiles,
                },
            );
        }
    }

    // Apply model_policy overrides from config.json when present
    apply_model_policy(&mut by_id, cfg_home, aw_root);

    // Check executable availability
    for spec in by_id.values_mut() {
        spec.installed = is_executable_available(&spec.executable, &search_dirs);
    }

    // Order strictly: preferred order (agy, claude, codex, grok, freehand), installed first if any installed,
    // followed by any custom provider manifests alphabetically.
    let mut ordered = Vec::with_capacity(by_id.len());
    let mut visited = HashSet::new();

    for pref in PREFERRED_PROVIDER_ORDER {
        if let Some(spec) = by_id.get(pref) {
            ordered.push(spec.clone());
            visited.insert(pref.to_string());
        }
    }
    for (id, spec) in &by_id {
        if !visited.contains(id) {
            ordered.push(spec.clone());
        }
    }

    if ordered.iter().any(|p| p.installed) {
        ordered.sort_by_key(|p| !p.installed);
    }

    ordered
}

fn extract_fresh_defaults(fresh: &[String]) -> (Option<String>, Option<String>) {
    let mut model = None;
    let mut effort = None;
    let mut idx = 0;
    while idx < fresh.len() {
        match fresh[idx].as_str() {
            "--model" | "-m" if idx + 1 < fresh.len() => {
                model = Some(fresh[idx + 1].clone());
                idx += 2;
                continue;
            }
            "--effort" | "--reasoning-effort" if idx + 1 < fresh.len() => {
                effort = Some(fresh[idx + 1].clone());
                idx += 2;
                continue;
            }
            _ => {}
        }
        idx += 1;
    }
    (model, effort)
}

fn apply_model_policy(
    by_id: &mut BTreeMap<String, ProviderSpec>,
    cfg_home: &Path,
    aw_root: Option<&Path>,
) {
    let mut candidates = Vec::new();
    if let Some(r) = aw_root {
        candidates.push(r.join("config/config.json"));
    }
    candidates.push(cfg_home.join("config.json"));

    for path in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(policy) = val.get("model_policy").and_then(|v| v.as_object()) else {
            continue;
        };
        for (prov_id, pol_val) in policy {
            if let Some(spec) = by_id.get_mut(prov_id) {
                if let Some(m) = pol_val.get("model").and_then(|v| v.as_str()) {
                    if !m.trim().is_empty() {
                        spec.default_model = m.trim().to_string();
                    }
                }
                if let Some(e) = pol_val.get("effort").and_then(|v| v.as_str()) {
                    if !e.trim().is_empty() {
                        spec.default_effort = e.trim().to_string();
                    }
                }
            }
        }
    }
}
