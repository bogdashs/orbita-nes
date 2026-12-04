use std::path::{Path, PathBuf};

/// Directory for battery-backed `.sav` files.
///
/// Default: `$XDG_DATA_HOME/emdendi/saves` or `~/.local/share/emdendi/saves`.
/// Override with `EMDENDI_SAVE_DIR`.
pub fn save_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("EMDENDI_SAVE_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from(".local/share"));
    base.join("emdendi").join("saves")
}

/// Stable, filesystem-safe save path for a ROM.
pub fn battery_path(rom: &Path) -> Option<PathBuf> {
    let canonical = rom.canonicalize().unwrap_or_else(|_| rom.to_path_buf());
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in canonical.to_string_lossy().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    let stem = rom.file_stem()?.to_string_lossy();
    let mut safe = String::with_capacity(stem.len());
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ' ' {
            safe.push(ch);
        } else if !ch.is_control() {
            safe.push('_');
        }
    }
    let safe = safe.trim();
    let safe = if safe.is_empty() { "game" } else { safe };
    Some(save_dir().join(format!("{safe}-{hash:016x}.sav")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_path_is_stable_and_safe() {
        let path = battery_path(Path::new("roms/Alter Ego.nes")).expect("path");
        let file = path.file_name().unwrap().to_string_lossy();
        assert!(file.starts_with("Alter Ego-"));
        assert!(file.ends_with(".sav"));
        assert_eq!(
            path,
            battery_path(Path::new("roms/Alter Ego.nes")).expect("path")
        );
    }
}
