use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StudioSettings {
    pub ghidra_dir: String,
    pub projects_dir: String,
    pub max_decompile_functions: u32,
    pub decompile_timeout_sec: u32,
    pub java_max_memory: String,
    pub switch_base_address: String,
    pub export_disassembly: bool,
    pub export_recomp_scaffold: bool,
    pub recent_projects: Vec<String>,
    /// prod.keys (the user's own, dumped from their console); empty = look in the usual places
    pub keys_path: String,
    /// where your .xci / .nsp dumps are; empty = /mnt/6TB/Nintendo Switch or ~/Games/Switch
    pub games_dir: String,
}

impl Default for StudioSettings {
    fn default() -> Self {
        let projects_dir = dirs_next::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("SwitchDecompProjects")
            .to_string_lossy()
            .into_owned();
        Self {
            ghidra_dir: String::new(),
            projects_dir,
            max_decompile_functions: 500,
            decompile_timeout_sec: 30,
            java_max_memory: "4G".to_string(),
            switch_base_address: "0x7100000000".to_string(),
            export_disassembly: true,
            export_recomp_scaffold: true,
            recent_projects: Vec::new(),
            keys_path: String::new(),
            games_dir: String::new(),
        }
    }
}

pub fn config_file_path() -> PathBuf {
    dirs_next::config_dir()
        .unwrap_or_else(|| {
            dirs_next::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        })
        .join("switch-decomp-studio")
        .join("settings.json")
}

pub fn detect_ghidra_installations() -> Vec<String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(env_dir) = env::var("GHIDRA_INSTALL_DIR") {
        if !env_dir.is_empty() {
            candidates.push(PathBuf::from(env_dir));
        }
    }

    candidates.extend(crate::plat::ghidra_dirs());
    candidates.push(PathBuf::from("/opt/ghidra"));
    candidates.push(PathBuf::from("/usr/share/ghidra"));
    candidates.push(PathBuf::from("/usr/local/ghidra"));
    if let Some(home) = dirs_next::home_dir() {
        candidates.push(home.join("ghidra"));
        if let Ok(entries) = fs::read_dir(&home) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|s| s.to_lowercase().starts_with("ghidra"))
                            .unwrap_or(false)
                })
                .collect();
            dirs.sort();
            dirs.reverse();
            candidates.extend(dirs);
        }
    }

    if let Ok(entries) = fs::read_dir("/opt") {
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.to_lowercase().starts_with("ghidra"))
                        .unwrap_or(false)
            })
            .collect();
        dirs.sort();
        dirs.reverse();
        candidates.extend(dirs);
    }

    // Check PATH for analyzeHeadless / ghidraRun
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            for tool in [crate::plat::HEADLESS, crate::plat::GHIDRA_RUN] {
                let p = dir.join(tool);
                if p.is_file() {
                    if let Ok(resolved) = crate::plat::real(&p) {
                        if let Some(parent) = resolved.parent() {
                            if parent.file_name().and_then(|n| n.to_str()) == Some("support") {
                                if let Some(grand) = parent.parent() {
                                    candidates.push(grand.to_path_buf());
                                }
                            } else {
                                candidates.push(parent.to_path_buf());
                            }
                        }
                    }
                }
            }
        }
    }

    let mut valid = Vec::new();
    let mut seen = HashSet::new();
    for c in candidates {
        let resolved = crate::plat::real(&c).unwrap_or(c);
        let s = resolved.to_string_lossy().into_owned();
        if seen.contains(&s) {
            continue;
        }
        if resolved.join("support").join(crate::plat::HEADLESS).is_file() {
            seen.insert(s.clone());
            valid.push(s);
        }
    }
    valid
}

pub fn get_analyze_headless_path(ghidra_dir: &str) -> Option<PathBuf> {
    if ghidra_dir.is_empty() {
        return None;
    }
    let p = Path::new(ghidra_dir).join("support").join(crate::plat::HEADLESS);
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

pub fn get_ghidra_run_path(ghidra_dir: &str) -> Option<PathBuf> {
    if ghidra_dir.is_empty() {
        return None;
    }
    let p = Path::new(ghidra_dir).join("ghidraRun");
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

impl StudioSettings {
    pub fn games_folder(&self) -> PathBuf {
        if !self.games_dir.trim().is_empty() {
            return PathBuf::from(self.games_dir.trim());
        }
        for p in ["/mnt/6TB/Nintendo Switch"] {
            if Path::new(p).is_dir() {
                return PathBuf::from(p);
            }
        }
        dirs_next::home_dir().unwrap_or_default().join("Games").join("Switch")
    }

    pub fn ensure_ghidra_detected(&mut self) {
        if self.ghidra_dir.is_empty() || get_analyze_headless_path(&self.ghidra_dir).is_none() {
            let found = detect_ghidra_installations();
            if let Some(first) = found.into_iter().next() {
                self.ghidra_dir = first;
            }
        }
    }

    pub fn add_recent_project(&mut self, project_path: &Path) {
        let norm = crate::plat::real(project_path)
            .unwrap_or_else(|_| project_path.to_path_buf())
            .to_string_lossy()
            .into_owned();
        self.recent_projects.retain(|p| p != &norm);
        self.recent_projects.insert(0, norm);
        self.recent_projects.truncate(10);
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn load() -> Self {
        let path = config_file_path();
        let mut settings = if path.is_file() {
            fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<StudioSettings>(&s).ok())
                .unwrap_or_default()
        } else {
            StudioSettings::default()
        };
        settings.ensure_ghidra_detected();
        settings
    }
}
