//! Shared config locations and small persistence helpers.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

/// Orbita config directory.
///
/// `ORBITA_CONFIG_DIR` (or the legacy `EMDENDI_CONFIG_DIR`) wins, then
/// `$XDG_CONFIG_HOME/orbita`, then `~/.config/orbita`.
pub fn dir() -> PathBuf {
    for key in ["ORBITA_CONFIG_DIR", "EMDENDI_CONFIG_DIR"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    base_dir().join("orbita")
}

/// Pre-multi-platform Orbita settings lived here.
pub fn legacy_dir() -> PathBuf {
    base_dir().join("emdendi")
}

pub fn path(name: &str) -> PathBuf {
    dir().join(name)
}

pub fn legacy_path(name: &str) -> PathBuf {
    legacy_dir().join(name)
}

fn base_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
}

/// Write JSON through a temporary file so a crash never leaves a half file.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .context("config path has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("config.json");
    let temporary = parent.join(format!(".{name}.tmp"));
    let data = serde_json::to_vec_pretty(value)?;
    fs::write(&temporary, data).with_context(|| format!("cannot write {}", temporary.display()))?;
    fs::rename(&temporary, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}
