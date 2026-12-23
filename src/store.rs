//! Project files, settings and autosave.

use crate::export;
use crate::ff;
use crate::model::Project;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const EXT: &str = "fcut";

pub fn save(p: &Project, path: &Path) -> Result<(), String> {
    let json = serde_json::to_string(p).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("fcut-tmp");
    std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| format!("Could not save: {e}"))
}

pub fn load(path: &Path) -> Result<Project, String> {
    let path = &std::path::absolute(path).unwrap_or(path.into());
    let s = std::fs::read_to_string(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    let mut p: Project = serde_json::from_str(&s).map_err(|e| format!("{} is not a FreeCut project: {e}", path.display()))?;
    // A project folder moved to another place or computer still finds files beside it.
    if let Some(dir) = path.parent() {
        for m in p.media.iter_mut().filter(|m| !m.path.is_file()) {
            if let Some(beside) = m.path.file_name().map(|n| dir.join(n)).filter(|b| b.is_file()) {
                m.path = beside;
            }
        }
    }
    for t in &mut p.tracks {
        t.clips.sort_by_key(|c| c.start);
    }
    Ok(p)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub recent: Vec<PathBuf>,
    pub proxies: bool,
    pub hwaccel: bool,
    pub snap: bool,
    pub ripple: bool,
    /// Divide preview size by this.
    pub preview_div: u32,
    pub cache_gb: u32,
    pub export: Option<export::Settings>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            recent: vec![],
            proxies: true,
            hwaccel: false,
            snap: true,
            ripple: false,
            preview_div: 2,
            cache_gb: 4,
            export: None,
        }
    }
}

fn config_path() -> PathBuf {
    ff::data_dir().join("settings.json")
}

impl Config {
    pub fn load() -> Self {
        std::fs::read_to_string(config_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(config_path(), s);
        }
    }
    pub fn used(&mut self, p: &Path) {
        self.recent.retain(|r| r != p);
        self.recent.insert(0, p.to_path_buf());
        self.recent.truncate(8);
        self.save();
    }
}

pub fn autosave_path() -> PathBuf {
    ff::data_dir().join("autosave.fcut")
}
