//! Ukládání na disk: nastavení aplikace, automatické ukládání, atomický zápis souborů.

use crate::model::{Machine, Project};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub last_dir: Option<PathBuf>,
    /// výchozí nastavení stroje pro nové projekty
    pub machine: Machine,
    pub lock_ratio: bool,
    /// oblíbená písma (názvy rodin)
    pub fav_fonts: Vec<String>,
    /// ve výběru písma ukazovat jen oblíbená
    pub fav_only: bool,
    /// ukázkový text v okně oblíbených písem
    pub preview_text: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            last_dir: None,
            machine: Machine::default(),
            lock_ratio: true,
            fav_fonts: vec![],
            fav_only: false,
            preview_text: "Příliš žluťoučký kůň 123".into(),
        }
    }
}

fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("laseredit")
}

fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("laseredit")
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(config_dir().join("settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(s: &Settings) {
    if let Ok(j) = serde_json::to_string_pretty(s) {
        let _ = write_atomic(&config_dir().join("settings.json"), j.as_bytes());
    }
}

/// Zapíše soubor přes dočasný soubor a přejmenování – při pádu nezůstane rozpracovaný.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default()
    ));
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

#[derive(Serialize, Deserialize)]
struct AutosaveMeta {
    path: Option<PathBuf>,
}

pub fn save_autosave(p: &Project, path: Option<&Path>) {
    let dir = data_dir();
    let _ = write_atomic(&dir.join("autosave.lep"), p.to_json().as_bytes());
    if let Ok(j) = serde_json::to_string(&AutosaveMeta { path: path.map(Path::to_path_buf) }) {
        let _ = write_atomic(&dir.join("autosave.json"), j.as_bytes());
    }
}

pub fn load_autosave() -> Option<(Project, Option<PathBuf>)> {
    let dir = data_dir();
    let s = std::fs::read_to_string(dir.join("autosave.lep")).ok()?;
    let p = Project::from_json(&s).ok()?;
    if p.objects.is_empty() {
        return None;
    }
    let meta: Option<AutosaveMeta> = std::fs::read_to_string(dir.join("autosave.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
    Some((p, meta.and_then(|m| m.path)))
}

pub fn clear_autosave() {
    let dir = data_dir();
    let _ = std::fs::remove_file(dir.join("autosave.lep"));
    let _ = std::fs::remove_file(dir.join("autosave.json"));
}
