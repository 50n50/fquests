use crate::models::{DetectableApp, NormalizedExecutable};
use chrono::{DateTime, Local};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DISCORD_DETECTABLE_URLS: &[&str] = &[
    "https://discord.com/api/v9/applications/detectable",
    "https://discord.com/api/v10/applications/detectable",
];

pub const DEFAULT_CACHE_FILENAME: &str = "detectable_apps.json";

#[derive(Debug, Clone)]
pub struct DatabaseMeta {
    pub path: PathBuf,
    pub total_apps: usize,
    pub windows_apps: usize,
    pub file_size_bytes: u64,
    pub last_modified_display: String,
    pub updated_from_network: bool,
}

#[derive(Debug, Clone)]
pub struct IndexedApp {
    pub app: DetectableApp,
    pub name_lower: String,
    pub id_lower: String,
    pub aliases_lower: Vec<String>,
    pub win_execs: Vec<NormalizedExecutable>,
    pub exec_names_lower: Vec<String>,
}

impl IndexedApp {
    pub fn from_app(app: DetectableApp) -> Self {
        let name_lower = app.name.to_lowercase();
        let id_lower = app.id.to_lowercase();
        let aliases_lower = app.aliases.iter().map(|a| a.to_lowercase()).collect();
        let win_execs = app.windows_executables();
        let exec_names_lower = win_execs
            .iter()
            .map(|e| e.clean_rel_path.to_lowercase().replace('\\', "/"))
            .collect();

        Self {
            app,
            name_lower,
            id_lower,
            aliases_lower,
            win_execs,
            exec_names_lower,
        }
    }

    pub fn has_win_exe(&self) -> bool {
        !self.win_execs.is_empty()
    }
}

/// Resolves the best location for `detectable_apps.json`.
pub fn resolve_default_cache_path() -> PathBuf {
    let cwd_file = PathBuf::from(DEFAULT_CACHE_FILENAME);
    if cwd_file.exists() {
        return cwd_file;
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let beside_exe = exe_dir.join(DEFAULT_CACHE_FILENAME);
            if beside_exe.exists() {
                return beside_exe;
            }
        }
    }

    cwd_file
}

fn format_file_modified(path: &Path) -> (u64, String) {
    if let Ok(meta) = fs::metadata(path) {
        let len = meta.len();
        if let Ok(modified) = meta.modified() {
            let dt: DateTime<Local> = modified.into();
            return (len, dt.format("%Y-%m-%d %H:%M:%S").to_string());
        }
        return (len, "Unknown".to_string());
    }
    (0, "Not cached".to_string())
}

/// Loads detectable apps from cache if available (unless `force_refresh` is true),
/// otherwise fetches fresh data from Discord's detectable applications API and saves it.
pub fn load_or_fetch_apps(
    custom_path: Option<&Path>,
    force_refresh: bool,
) -> Result<(Vec<IndexedApp>, DatabaseMeta), String> {
    let target_path = custom_path
        .map(|p| p.to_path_buf())
        .unwrap_or_else(resolve_default_cache_path);

    if !force_refresh && target_path.exists() {
        if let Ok((indexed, meta)) = load_apps_from_file(&target_path, false) {
            if !indexed.is_empty() {
                return Ok((indexed, meta));
            }
        }
    }

    match fetch_and_save_apps(&target_path) {
        Ok(res) => Ok(res),
        Err(net_err) => {
            if target_path.exists() {
                load_apps_from_file(&target_path, false).map_err(|file_err| {
                    format!(
                        "Network update failed ({}) and local JSON failed ({})",
                        net_err, file_err
                    )
                })
            } else {
                Err(net_err)
            }
        }
    }
}

/// Explicitly downloads the latest detectable catalog from Discord API and atomically updates `target_path`.
pub fn fetch_and_save_apps(target_path: &Path) -> Result<(Vec<IndexedApp>, DatabaseMeta), String> {
    let mut last_err = String::new();
    let mut raw_body: Option<String> = None;

    let tls = native_tls::TlsConnector::new()
        .map_err(|e| format!("Failed to initialize Windows native TLS: {}", e))?;

    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build();

    for &url in DISCORD_DETECTABLE_URLS {
        match agent
            .get(url)
            .set(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .set("Accept", "application/json")
            .call()
        {
            Ok(resp) => {
                let mut body = String::with_capacity(14 * 1024 * 1024);
                if let Err(e) = resp.into_reader().read_to_string(&mut body) {
                    last_err = format!("Failed reading response from {}: {}", url, e);
                    continue;
                }
                raw_body = Some(body);
                break;
            }
            Err(e) => {
                last_err = format!("{} -> {}", url, e);
            }
        }
    }

    let raw_json = raw_body.ok_or_else(|| format!("Failed to fetch Discord catalog: {}", last_err))?;

    // Validate JSON parses into Vec<DetectableApp> before overwriting disk file!
    let parsed: Vec<DetectableApp> = serde_json::from_str(&raw_json)
        .map_err(|e| format!("Discord API returned invalid JSON: {}", e))?;

    if parsed.is_empty() {
        return Err("Discord API returned an empty application list.".to_string());
    }

    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }

    // Atomic write via temporary file
    let tmp_path = target_path.with_extension("json.tmp");
    fs::write(&tmp_path, raw_json.as_bytes())
        .map_err(|e| format!("Failed writing temporary JSON {:?}: {}", tmp_path, e))?;
    if let Err(_rename_err) = fs::rename(&tmp_path, target_path) {
        // Fallback direct write if cross-volume or locked
        fs::write(target_path, raw_json.as_bytes())
            .map_err(|e| format!("Failed saving JSON to {:?}: {}", target_path, e))?;
        let _ = fs::remove_file(&tmp_path);
    }

    Ok(build_indexed_response(parsed, target_path, true))
}

/// Loads and indexes detectable applications from an existing JSON file on disk.
pub fn load_apps_from_file(
    path: &Path,
    updated_from_network: bool,
) -> Result<(Vec<IndexedApp>, DatabaseMeta), String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Could not read {:?}: {}", path, e))?;
    let parsed: Vec<DetectableApp> = serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid JSON in {:?}: {}", path, e))?;

    Ok(build_indexed_response(parsed, path, updated_from_network))
}

fn build_indexed_response(
    parsed: Vec<DetectableApp>,
    path: &Path,
    updated_from_network: bool,
) -> (Vec<IndexedApp>, DatabaseMeta) {
    let indexed: Vec<IndexedApp> = parsed.into_iter().map(IndexedApp::from_app).collect();
    let total_apps = indexed.len();
    let windows_apps = indexed.iter().filter(|a| a.has_win_exe()).count();
    let (file_size_bytes, last_modified_display) = format_file_modified(path);

    let meta = DatabaseMeta {
        path: path.to_path_buf(),
        total_apps,
        windows_apps,
        file_size_bytes,
        last_modified_display,
        updated_from_network,
    };

    (indexed, meta)
}

/// Fast scored search across indexed applications. Returns indices into `apps`.
pub fn search_indexed_apps(
    apps: &[IndexedApp],
    query: &str,
    windows_only: bool,
    limit: usize,
) -> Vec<usize> {
    let q = query.trim().to_lowercase();

    if q.is_empty() {
        return apps
            .iter()
            .enumerate()
            .filter(|(_, item)| !windows_only || item.has_win_exe())
            .take(limit)
            .map(|(idx, _)| idx)
            .collect();
    }

    let mut scored: Vec<(i32, usize)> = Vec::new();

    for (idx, item) in apps.iter().enumerate() {
        if windows_only && !item.has_win_exe() {
            continue;
        }

        let mut score = 0;

        if item.name_lower == q {
            score = 120;
        } else if item.id_lower == q {
            score = 115;
        } else if item
            .exec_names_lower
            .iter()
            .any(|ex| ex == &q || ex.rsplit('/').next() == Some(q.as_str()))
        {
            score = 105;
        } else if item.aliases_lower.iter().any(|a| a == &q) {
            score = 95;
        } else if item.name_lower.starts_with(&q) {
            score = 80;
        } else if item
            .exec_names_lower
            .iter()
            .any(|ex| ex.starts_with(&q) || ex.rsplit('/').next().is_some_and(|f| f.starts_with(&q)))
        {
            score = 72;
        } else if item.aliases_lower.iter().any(|a| a.starts_with(&q)) {
            score = 65;
        } else if item.name_lower.contains(&q) {
            score = 55;
        } else if item.exec_names_lower.iter().any(|ex| ex.contains(&q)) {
            score = 48;
        } else if item.aliases_lower.iter().any(|a| a.contains(&q)) {
            score = 35;
        } else if item.id_lower.contains(&q) {
            score = 25;
        }

        if score > 0 {
            // Slight boost for apps with non-launcher Windows executables
            if item.app.has_non_launcher_windows_exe() {
                score += 5;
            }
            scored.push((score, idx));
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| apps[a.1].app.name.len().cmp(&apps[b.1].app.name.len()))
    });

    scored.into_iter().take(limit).map(|(_, idx)| idx).collect()
}
