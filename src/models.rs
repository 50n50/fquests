use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectableApp {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub executables: Option<Vec<RawExecutable>>,
    #[serde(default)]
    pub hook: bool,
    #[serde(default)]
    pub overlay: bool,
    #[serde(default)]
    pub overlay_compatibility_hook: bool,
    #[serde(default)]
    pub themes: Vec<String>,
    #[serde(default)]
    pub third_party_skus: Option<Vec<ThirdPartySku>>,
    #[serde(default)]
    pub icon_hash: Option<String>,
    #[serde(default)]
    pub cover_image_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawExecutable {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub is_launcher: bool,
    #[serde(default)]
    pub arguments: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThirdPartySku {
    #[serde(default)]
    pub distributor: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedExecutable {
    /// Original raw name from Discord's detectable database (e.g. `>hl2.exe`, `_retail_/wow.exe`)
    pub raw_name: String,
    /// Sanitized Windows relative path safe to create on NTFS (e.g. `hl2.exe`, `_retail_\wow.exe`)
    pub clean_rel_path: String,
    /// Whether Discord had the `>` exact filename boundary prefix
    pub exact_boundary: bool,
    /// True if Discord marks this binary as a launcher (`is_launcher: true` - will NOT trigger gameplay heartbeats)
    pub is_launcher: bool,
    /// Optional command-line arguments Discord checks on the process (e.g. `-game garrysmod`)
    pub arguments: Option<String>,
    /// Target OS string (normalized, e.g. `win32`)
    pub os: String,
}

impl NormalizedExecutable {
    pub fn display_label(&self) -> String {
        let mut label = self.clean_rel_path.replace('\\', "/");
        if let Some(args) = &self.arguments {
            if !args.is_empty() {
                label.push_str(&format!("  [args: {}]", args));
            }
        }
        if self.is_launcher {
            label.push_str("  ⚠ [Launcher]");
        }
        label
    }
}

impl DetectableApp {
    /// Extracts and ranks Windows-compatible executables for this application.
    /// Non-launcher executables (`is_launcher == false`) with explicit `.exe` extensions
    /// and required arguments are prioritized over launchers so Discord registers real gameplay.
    pub fn windows_executables(&self) -> Vec<NormalizedExecutable> {
        let Some(execs) = &self.executables else {
            return Vec::new();
        };

        let mut list: Vec<NormalizedExecutable> = execs
            .iter()
            .filter_map(|ex| {
                let os_str = ex.os.as_deref().unwrap_or("").trim().to_ascii_lowercase();
                if !matches!(os_str.as_str(), "win32" | "win64" | "windows" | "") {
                    return None;
                }

                let trimmed = ex.name.trim();
                if trimmed.is_empty() {
                    return None;
                }

                let exact_boundary = trimmed.starts_with('>');
                let without_prefix = trimmed.trim_start_matches('>');

                // Sanitize any illegal Windows NTFS path characters (e.g. stray quotes in Discord's DB)
                let sanitized = sanitize_rel_win_path(without_prefix);
                if sanitized.is_empty() {
                    return None;
                }

                let args = ex
                    .arguments
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                Some(NormalizedExecutable {
                    raw_name: trimmed.to_string(),
                    clean_rel_path: sanitized,
                    exact_boundary,
                    is_launcher: ex.is_launcher,
                    arguments: args,
                    os: if os_str.is_empty() {
                        "win32".to_string()
                    } else {
                        os_str
                    },
                })
            })
            .collect();

        // Sort: non-launchers ALWAYS come before launchers!
        // Secondary preference: entries without deep ambiguous prefixes, ending in .exe
        list.sort_by_key(|e| {
            (
                e.is_launcher, // false < true
                !e.clean_rel_path.to_ascii_lowercase().ends_with(".exe"),
                e.exact_boundary,
            )
        });

        list
    }

    pub fn has_non_launcher_windows_exe(&self) -> bool {
        self.windows_executables().iter().any(|e| !e.is_launcher)
    }

    pub fn distributors(&self) -> Vec<String> {
        let Some(skus) = &self.third_party_skus else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for sku in skus {
            if let Some(d) = &sku.distributor {
                let pretty = match d.as_str() {
                    "steam" => "Steam",
                    "epic" => "Epic Games",
                    "battlenet" => "Battle.net",
                    "xbox" => "Xbox",
                    "uplay" => "Ubisoft",
                    "origin" | "ea" => "EA",
                    "gog" => "GOG",
                    "roblox" => "Roblox",
                    "google_play" => "Google Play",
                    other => other,
                };
                if !out.iter().any(|existing: &String| existing == pretty) {
                    out.push(pretty.to_string());
                }
            }
        }
        out
    }
}

/// Cleans a Discord relative path string into a safe relative Windows path without `..` traversal
/// or invalid NTFS filename characters (`< > : " | ? *`).
pub fn sanitize_rel_win_path(raw: &str) -> String {
    let normalized = raw.replace('/', "\\");
    let mut parts = Vec::new();

    for segment in normalized.split('\\') {
        let cleaned: String = segment
            .chars()
            .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') && !c.is_control())
            .collect();
        let trimmed = cleaned.trim().trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            continue;
        }
        parts.push(trimmed.to_string());
    }

    let Some(last) = parts.last_mut() else {
        return String::new();
    };
    if !last.to_ascii_lowercase().ends_with(".exe") {
        last.push_str(".exe");
    }

    parts.join("\\")
}

/// Split a command-line argument string (e.g. `-game garrysmod`) respecting simple quotes.
pub fn split_cli_args(arg_str: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in arg_str.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ' ' | '\t' if !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritizes_non_launcher_executables() {
        let app: DetectableApp = serde_json::from_str(
            r#"{
                "id": "357607133254254632",
                "name": "Dead by Daylight",
                "executables": [
                    {"is_launcher": true, "name": "deadbydaylight.exe", "os": "win32"},
                    {"is_launcher": false, "name": "deadbydaylight-win64-shipping.exe", "os": "win32"}
                ]
            }"#,
        )
        .unwrap();

        let win = app.windows_executables();
        assert_eq!(win.len(), 2);
        assert_eq!(win[0].clean_rel_path, "deadbydaylight-win64-shipping.exe");
        assert!(!win[0].is_launcher);
        assert!(win[1].is_launcher);
    }

    #[test]
    fn strips_exact_boundary_prefix_and_sanitizes_quotes() {
        let app: DetectableApp = serde_json::from_str(
            r#"{
                "id": "356879032584896512",
                "name": "Garry's Mod",
                "executables": [
                    {"arguments": "-game garrysmod", "is_launcher": false, "name": ">hl2.exe", "os": "win32"},
                    {"is_launcher": false, "name": "va-11 hall-a/runner\"", "os": "win32"},
                    {"is_launcher": false, "name": "osx64/gmod.app", "os": "darwin"}
                ]
            }"#,
        )
        .unwrap();

        let win = app.windows_executables();
        assert_eq!(win.len(), 2);
        let hl2 = win.iter().find(|e| e.exact_boundary).unwrap();
        assert_eq!(hl2.clean_rel_path, "hl2.exe");
        assert_eq!(hl2.arguments.as_deref(), Some("-game garrysmod"));

        let va11 = win.iter().find(|e| !e.exact_boundary).unwrap();
        assert_eq!(va11.clean_rel_path, "va-11 hall-a\\runner.exe");
    }

    #[test]
    fn splits_cli_arguments_properly() {
        assert_eq!(
            split_cli_args("-game \"garrysmod beta\" +connect 127.0.0.1"),
            vec!["-game", "garrysmod beta", "+connect", "127.0.0.1"]
        );
    }
}

