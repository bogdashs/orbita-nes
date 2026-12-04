//! Unified game library: NES, PS4 and PC.
//!
//! NES files are kept even when their header is unusual; such entries are
//! marked `unverified` instead of silently disappearing. Parsed NES metadata
//! is cached by path + mtime + size so large libraries open quickly.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{config, games};

const CACHE_VERSION: u32 = 1;
const MAX_DEPTH_NES: usize = 5;
const MAX_DEPTH_PS4: usize = 5;
const MAX_DEPTH_PC: usize = 4;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Nes,
    Ps4,
    Pc,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nes => "nes",
            Self::Ps4 => "ps4",
            Self::Pc => "pc",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Nes => "NES",
            Self::Ps4 => "PS4",
            Self::Pc => "PC",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "nes" => Some(Self::Nes),
            "ps4" | "ps5" => Some(Self::Ps4),
            "pc" | "linux" | "windows" | "wine" => Some(Self::Pc),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GameInfo {
    pub id: String,
    pub title: String,
    pub platform: Platform,
    /// File used as `{rom}` by a runner (ROM, eboot.bin or executable).
    pub path: PathBuf,
    /// Folder used as the working directory and for metadata lookup.
    pub root: PathBuf,
    pub cover: Option<PathBuf>,
    pub background: Option<PathBuf>,
    pub size_kb: u64,
    pub unverified: bool,
    pub manual: bool,
    pub runner: Option<String>,
    pub serial: Option<String>,
    pub mapper_id: Option<u16>,
    pub mapper_name: Option<String>,
    pub prg_kb: u64,
    pub chr_kb: u64,
    pub battery: bool,
}

impl GameInfo {
    /// Rebuild the NES-only structure used by the cover generator.
    pub fn to_nes_info(&self) -> Option<games::GameInfo> {
        if self.platform != Platform::Nes || self.unverified {
            return None;
        }
        let mapper_id = self.mapper_id?;
        Some(games::GameInfo {
            id: self.id.clone(),
            path: self.path.clone(),
            title: self.title.clone(),
            mapper_id,
            mapper_name: games::mapper_name(mapper_id),
            prg_kb: self.prg_kb as usize,
            chr_kb: self.chr_kb as usize,
            battery: self.battery,
            size_kb: self.size_kb,
        })
    }
}

pub fn id_for(path: &Path) -> String {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn ps4_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("roms/ps4"), PathBuf::from("games/ps4")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [
            "Games/ps4",
            "Games/PS4",
            ".local/share/orbita/ps4",
            ".local/share/emdendi/ps4",
        ] {
            dirs.push(home.join(rel));
        }
    }
    push_env_dirs(&mut dirs, "ORBITA_PS4_PATH");
    dedupe_dirs(dirs)
}

pub fn pc_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("games/pc")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [
            "Games/pc",
            "Games/PC",
            ".local/share/orbita/pc",
            ".local/share/emdendi/pc",
        ] {
            dirs.push(home.join(rel));
        }
    }
    push_env_dirs(&mut dirs, "ORBITA_PC_PATH");
    dedupe_dirs(dirs)
}

fn push_env_dirs(dirs: &mut Vec<PathBuf>, key: &str) {
    if let Ok(extra) = std::env::var(key) {
        for part in extra.split(':') {
            if !part.trim().is_empty() {
                dirs.push(PathBuf::from(part));
            }
        }
    }
}

fn dedupe_dirs(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    dirs.into_iter()
        .filter(|dir| {
            let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            seen.insert(key)
        })
        .collect()
}

/// Scan every platform plus manually added entries.
pub fn scan(nes_dirs: &[PathBuf]) -> Vec<GameInfo> {
    let mut cache = ScanCache::load();
    let mut cache_dirty = false;
    let mut entries: HashMap<(Platform, String), GameInfo> = HashMap::new();

    let mut nes_files = Vec::new();
    for dir in nes_dirs {
        walk_nes(dir, 0, &mut nes_files);
    }
    let mut seen = HashSet::new();
    for path in nes_files {
        if path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|name| name.eq_ignore_ascii_case("nestest.nes"))
            .unwrap_or(false)
        {
            continue;
        }
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let key = canonical.to_string_lossy().to_string();
        let metadata = fs::metadata(&path).ok();
        let (size, mtime) = metadata.as_ref().map(file_stamp).unwrap_or((0, 0));
        let cached = cache
            .nes
            .get(&key)
            .filter(|entry| entry.size == size && entry.mtime == mtime)
            .cloned();
        let entry = match cached {
            Some(entry) => entry,
            None => {
                cache_dirty = true;
                let entry = parse_nes_entry(&path, size, mtime);
                cache.nes.insert(key.clone(), entry.clone());
                entry
            }
        };
        let game = GameInfo {
            id: id_for(&path),
            title: entry.title,
            platform: Platform::Nes,
            path: path.clone(),
            root: path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
            cover: None,
            background: None,
            size_kb: size / 1024,
            unverified: !entry.verified,
            manual: false,
            runner: None,
            serial: None,
            mapper_id: entry.header_valid.then_some(entry.mapper_id),
            mapper_name: entry
                .header_valid
                .then(|| games::mapper_name(entry.mapper_id).to_string()),
            prg_kb: entry.prg_kb,
            chr_kb: entry.chr_kb,
            battery: entry.battery,
        };
        entries.insert((Platform::Nes, key), game);
    }

    for dir in ps4_dirs() {
        walk_ps4(&dir, 0, &mut entries);
    }
    for dir in pc_dirs() {
        walk_pc(&dir, 0, true, &mut entries);
    }

    for entry in load_manual().games {
        let game = build_manual_game(entry);
        let key = canonical_string(&game.path);
        entries.insert((game.platform, key), game);
    }

    if cache_dirty {
        if let Err(error) = cache.save() {
            eprintln!("library: cannot save scan cache: {error:#}");
        }
    }

    let mut games: Vec<GameInfo> = entries.into_values().collect();
    games.sort_by(|a, b| {
        a.unverified
            .cmp(&b.unverified)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.platform.as_str().cmp(b.platform.as_str()))
    });
    games
}

fn file_stamp(metadata: &fs::Metadata) -> (u64, u64) {
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0);
    (metadata.len(), mtime)
}

fn canonical_string(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn parse_nes_entry(path: &Path, size: u64, mtime: u64) -> NesCacheEntry {
    match games::parse_info(path) {
        Ok(info) => NesCacheEntry {
            size,
            mtime,
            title: info.title,
            header_valid: true,
            mapper_id: info.mapper_id,
            prg_kb: info.prg_kb as u64,
            chr_kb: info.chr_kb as u64,
            battery: info.battery,
            verified: info.mapper_id <= 3,
        },
        Err(_) => NesCacheEntry {
            size,
            mtime,
            title: title_from_path(path),
            header_valid: false,
            mapper_id: 0,
            prg_kb: 0,
            chr_kb: 0,
            battery: false,
            verified: false,
        },
    }
}

fn walk_nes(path: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH_NES {
        return;
    }
    if path.is_file() {
        if is_extension(path, "nes") {
            files.push(path.to_path_buf());
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_entry(&name) || name.eq_ignore_ascii_case("tests") {
            continue;
        }
        if path.is_dir() {
            walk_nes(&path, depth + 1, files);
        } else if is_extension(&path, "nes") {
            files.push(path);
        }
    }
}

fn walk_ps4(dir: &Path, depth: usize, entries: &mut HashMap<(Platform, String), GameInfo>) {
    if depth > MAX_DEPTH_PS4 {
        return;
    }
    if dir.is_file() {
        if dir
            .file_name()
            .and_then(|value| value.to_str())
            .map(|name| name.eq_ignore_ascii_case("eboot.bin"))
            .unwrap_or(false)
        {
            if let Some(parent) = dir.parent() {
                insert_ps4(parent, entries);
            }
        }
        return;
    }
    if !dir.is_dir() {
        return;
    }
    let eboot = dir.join("eboot.bin");
    if eboot.is_file() {
        insert_ps4(dir, entries);
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_entry(&name) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_ps4(&path, depth + 1, entries);
        }
    }
}

fn insert_ps4(dir: &Path, entries: &mut HashMap<(Platform, String), GameInfo>) {
    let eboot = dir.join("eboot.bin");
    if !eboot.is_file() {
        return;
    }
    let sfo_path = dir.join("sce_sys").join("param.sfo");
    let sfo = read_sfo(&sfo_path).unwrap_or_default();
    let title = sfo
        .get("TITLE")
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .or_else(|| {
            sfo.iter()
                .find(|(key, value)| key.starts_with("TITLE_") && !value.trim().is_empty())
                .map(|(_, value)| value.clone())
        })
        .unwrap_or_else(|| title_from_path(dir));
    let serial = sfo
        .get("TITLE_ID")
        .filter(|value| !value.trim().is_empty())
        .cloned();
    let size_kb = fs::metadata(&eboot)
        .map(|metadata| metadata.len() / 1024)
        .unwrap_or(0);
    let icon = dir.join("sce_sys").join("icon0.png");
    let background = dir.join("sce_sys").join("pic1.png");
    let game = GameInfo {
        id: id_for(&eboot),
        title,
        platform: Platform::Ps4,
        path: eboot,
        root: dir.to_path_buf(),
        cover: icon.is_file().then_some(icon),
        background: background.is_file().then_some(background),
        size_kb,
        unverified: false,
        manual: false,
        runner: None,
        serial,
        mapper_id: None,
        mapper_name: None,
        prg_kb: 0,
        chr_kb: 0,
        battery: false,
    };
    entries.insert((Platform::Ps4, canonical_string(&game.path)), game);
}

fn walk_pc(
    dir: &Path,
    depth: usize,
    is_root: bool,
    entries: &mut HashMap<(Platform, String), GameInfo>,
) {
    if depth > MAX_DEPTH_PC || !dir.is_dir() {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut candidates = Vec::new();
    let mut subdirs = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_entry(&name) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if is_pc_candidate(&path) {
            candidates.push(path);
        }
    }
    candidates.sort_by_key(|path| pc_priority(path));

    if !candidates.is_empty() {
        if is_root {
            for launch in candidates {
                insert_pc(dir, &launch, entries);
            }
        } else {
            if let Some(launch) = candidates.first() {
                insert_pc(dir, launch, entries);
            }
            return;
        }
    }
    for path in subdirs {
        walk_pc(&path, depth + 1, false, entries);
    }
}

fn insert_pc(dir: &Path, launch: &Path, entries: &mut HashMap<(Platform, String), GameInfo>) {
    let file_name = launch
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("game");
    let stem = launch
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(file_name);
    let generic = matches!(
        stem.to_ascii_lowercase().as_str(),
        "apprun" | "start" | "run" | "game" | "launch" | "play"
    );
    let title = if generic {
        title_from_path(dir)
    } else {
        games::prettify_title(stem)
    };
    let cover = discover_cover(dir);
    let size_kb = fs::metadata(launch)
        .map(|metadata| metadata.len() / 1024)
        .unwrap_or(0);
    let game = GameInfo {
        id: id_for(launch),
        title,
        platform: Platform::Pc,
        path: launch.to_path_buf(),
        root: dir.to_path_buf(),
        cover,
        background: None,
        size_kb,
        unverified: false,
        manual: false,
        runner: None,
        serial: None,
        mapper_id: None,
        mapper_name: None,
        prg_kb: 0,
        chr_kb: 0,
        battery: false,
    };
    entries.insert((Platform::Pc, canonical_string(&game.path)), game);
}

fn pc_priority(path: &Path) -> u8 {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "appimage" => 0,
        "sh" => 1,
        "exe" => 2,
        _ if path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|name| name.eq_ignore_ascii_case("AppRun"))
            .unwrap_or(false) =>
        {
            3
        }
        _ => 4,
    }
}

fn is_pc_candidate(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(extension.as_str(), "sh" | "appimage" | "exe") {
        return true;
    }
    if name == "apprun" {
        return true;
    }
    if matches!(
        name.as_str(),
        "start" | "run" | "game" | "launch" | "play" | "start.sh" | "run.sh"
    ) {
        return is_executable(path);
    }
    false
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    false
}

fn discover_cover(dir: &Path) -> Option<PathBuf> {
    let names = ["cover", "boxart", "folder", "icon", "art"];
    let subdirs = ["", "data", "assets", "media"];
    for subdir in subdirs {
        let base = if subdir.is_empty() {
            dir.to_path_buf()
        } else {
            dir.join(subdir)
        };
        for name in names {
            for extension in IMAGE_EXTENSIONS {
                let candidate = base.join(format!("{name}.{extension}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn title_from_path(path: &Path) -> String {
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .and_then(|value| value.to_str())
        .unwrap_or("Unknown");
    games::prettify_title(name)
}

fn skip_entry(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "target" | "screenshots" | "node_modules" | "quarantine" | "_quarantine"
        )
}

fn is_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .map(|value| value.eq_ignore_ascii_case(extension))
        .unwrap_or(false)
}

fn read_sfo(path: &Path) -> Option<HashMap<String, String>> {
    let data = fs::read(path).ok()?;
    if data.len() < 20 || &data[0..4] != b"\0PSF" {
        return None;
    }
    let key_table = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
    let data_table = u32::from_le_bytes(data[12..16].try_into().ok()?) as usize;
    let count = u32::from_le_bytes(data[16..20].try_into().ok()?) as usize;
    let mut values = HashMap::new();
    for index in 0..count.min(1024) {
        let offset = 20 + index * 16;
        if offset + 16 > data.len() {
            break;
        }
        let key_offset = u16::from_le_bytes(data[offset..offset + 2].try_into().ok()?) as usize;
        let length = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().ok()?) as usize;
        let value_offset =
            u32::from_le_bytes(data[offset + 12..offset + 16].try_into().ok()?) as usize;
        let key_start = key_table.checked_add(key_offset)?;
        if key_start >= data.len() {
            continue;
        }
        let key_end = data[key_start..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|position| key_start + position)?;
        let key = String::from_utf8_lossy(&data[key_start..key_end]).to_string();
        let value_start = data_table.checked_add(value_offset)?;
        let value_end = value_start.checked_add(length)?;
        if value_end > data.len() {
            continue;
        }
        let value = String::from_utf8_lossy(&data[value_start..value_end])
            .trim_end_matches('\0')
            .to_string();
        values.insert(key, value);
    }
    Some(values)
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct NesCacheEntry {
    #[serde(default)]
    size: u64,
    #[serde(default)]
    mtime: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    header_valid: bool,
    #[serde(default)]
    mapper_id: u16,
    #[serde(default)]
    prg_kb: u64,
    #[serde(default)]
    chr_kb: u64,
    #[serde(default)]
    battery: bool,
    #[serde(default)]
    verified: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct ScanCache {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    nes: HashMap<String, NesCacheEntry>,
}

impl ScanCache {
    fn path() -> PathBuf {
        let base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .unwrap_or_else(|| PathBuf::from(".cache"));
        base.join("orbita").join("nes-scan.json")
    }

    fn load() -> Self {
        let path = Self::path();
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(cache) if cache.version == CACHE_VERSION => cache,
            _ => Self::default(),
        }
    }

    fn save(&self) -> Result<()> {
        let copy = ScanCache {
            version: CACHE_VERSION,
            nes: self.nes.clone(),
        };
        config::write_json_atomic(&Self::path(), &copy)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct ManualEntry {
    #[serde(default)]
    title: String,
    platform: Platform,
    path: String,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    runner: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ManualConfig {
    #[serde(default = "manual_version")]
    version: u32,
    #[serde(default)]
    games: Vec<ManualEntry>,
}

fn manual_version() -> u32 {
    1
}

impl Default for ManualConfig {
    fn default() -> Self {
        Self {
            version: manual_version(),
            games: Vec::new(),
        }
    }
}

fn manual_path() -> PathBuf {
    config::path("library.json")
}

fn load_manual() -> ManualConfig {
    let Ok(text) = fs::read_to_string(manual_path()) else {
        return ManualConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn save_manual(config: &ManualConfig) -> Result<()> {
    config::write_json_atomic(&manual_path(), config)
}

/// Add an arbitrary game from the UI. The launch path is normalized first:
/// PS4 folders become `eboot.bin`, PC folders get a discovered executable.
pub fn add_manual(
    title: &str,
    platform: &str,
    path: &str,
    cover: Option<&str>,
    runner: Option<&str>,
) -> Result<GameInfo> {
    let platform = Platform::parse(platform).context("неизвестная платформа")?;
    let raw = PathBuf::from(path.trim());
    if raw.as_os_str().is_empty() {
        bail!("укажи путь к файлу или папке игры");
    }
    if !raw.exists() {
        bail!("путь не найден: {}", raw.display());
    }
    let launch = normalize_launch_path(platform, &raw)
        .with_context(|| "не удалось найти файл запуска в указанной папке")?;
    let cover = match cover.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(value);
            if !path.is_file() {
                bail!("обложка не найдена: {}", path.display());
            }
            Some(path.canonicalize().unwrap_or(path))
        }
        None => None,
    };
    let title = title.trim();
    let fallback_title = title_from_path(&launch);
    let entry = ManualEntry {
        title: if title.is_empty() {
            fallback_title
        } else {
            title.to_string()
        },
        platform,
        path: launch.to_string_lossy().to_string(),
        cover: cover.map(|path| path.to_string_lossy().to_string()),
        runner: runner
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
    };
    let game = build_manual_game(entry.clone());
    let mut config = load_manual();
    config.version = manual_version();
    config.games.retain(|existing| {
        let existing_game = build_manual_game(existing.clone());
        existing_game.id != game.id
    });
    config.games.push(entry);
    save_manual(&config)?;
    Ok(game)
}

/// Remove a manually added entry. Scanned entries are never touched.
pub fn remove_manual(id: &str) -> Result<bool> {
    let mut config = load_manual();
    let before = config.games.len();
    config.games.retain(|entry| {
        let entry_id = entry
            .path
            .trim()
            .is_empty()
            .then(String::new)
            .unwrap_or_else(|| {
                let launch = normalize_launch_path(entry.platform, Path::new(&entry.path))
                    .unwrap_or_else(|_| PathBuf::from(&entry.path));
                id_for(&launch)
            });
        entry_id != id
    });
    let removed = config.games.len() != before;
    if removed {
        save_manual(&config)?;
    }
    Ok(removed)
}

fn normalize_launch_path(platform: Platform, raw: &Path) -> Result<PathBuf> {
    match platform {
        Platform::Nes => {
            if raw.is_file() {
                Ok(raw.to_path_buf())
            } else {
                bail!("нужен файл .nes")
            }
        }
        Platform::Ps4 => {
            if raw.is_file() {
                if raw
                    .file_name()
                    .and_then(|value| value.to_str())
                    .map(|name| name.eq_ignore_ascii_case("eboot.bin"))
                    .unwrap_or(false)
                {
                    Ok(raw.to_path_buf())
                } else {
                    bail!("для PS4 нужен eboot.bin или папка игры")
                }
            } else {
                let eboot = raw.join("eboot.bin");
                if eboot.is_file() {
                    Ok(eboot)
                } else {
                    bail!("в папке нет eboot.bin")
                }
            }
        }
        Platform::Pc => {
            if raw.is_file() {
                Ok(raw.to_path_buf())
            } else {
                let mut candidates = Vec::new();
                if let Ok(read) = fs::read_dir(raw) {
                    for entry in read.flatten() {
                        let path = entry.path();
                        if path.is_file() && is_pc_candidate(&path) {
                            candidates.push(path);
                        }
                    }
                }
                candidates.sort_by_key(|path| pc_priority(path));
                candidates
                    .into_iter()
                    .next()
                    .with_context(|| "в папке нет исполняемого файла или .sh")
            }
        }
    }
}

fn build_manual_game(mut entry: ManualEntry) -> GameInfo {
    let raw = PathBuf::from(&entry.path);
    let launch = normalize_launch_path(entry.platform, &raw).unwrap_or_else(|_| raw.clone());
    let root = match entry.platform {
        Platform::Ps4 => launch
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
        _ => launch
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    if entry.title.trim().is_empty() {
        entry.title = title_from_path(&launch);
    }
    let explicit_cover = entry
        .cover
        .as_ref()
        .map(PathBuf::from)
        .filter(|path| path.is_file());
    let (cover, background, serial, mapper) = match entry.platform {
        Platform::Ps4 => {
            let icon = root.join("sce_sys").join("icon0.png");
            let pic = root.join("sce_sys").join("pic1.png");
            let sfo = read_sfo(&root.join("sce_sys").join("param.sfo")).unwrap_or_default();
            let serial = sfo
                .get("TITLE_ID")
                .filter(|value| !value.trim().is_empty())
                .cloned();
            (
                explicit_cover.or_else(|| icon.is_file().then_some(icon)),
                pic.is_file().then_some(pic),
                serial,
                None,
            )
        }
        Platform::Pc => (
            explicit_cover.or_else(|| discover_cover(&root)),
            None,
            None,
            None,
        ),
        Platform::Nes => (explicit_cover, None, None, games::parse_info(&launch).ok()),
    };
    let size_kb = fs::metadata(&launch)
        .map(|metadata| metadata.len() / 1024)
        .unwrap_or(0);
    let (mapper_id, mapper_name, prg_kb, chr_kb, battery, unverified) = match mapper {
        Some(info) => (
            Some(info.mapper_id),
            Some(info.mapper_name.to_string()),
            info.prg_kb as u64,
            info.chr_kb as u64,
            info.battery,
            info.mapper_id > 3,
        ),
        None => (
            None,
            None,
            0,
            0,
            false,
            entry.platform == Platform::Nes || !launch.exists(),
        ),
    };
    GameInfo {
        id: id_for(&launch),
        title: entry.title,
        platform: entry.platform,
        path: launch,
        root,
        cover,
        background,
        size_kb,
        unverified,
        manual: true,
        runner: entry.runner,
        serial,
        mapper_id,
        mapper_name,
        prg_kb,
        chr_kb,
        battery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_aliases() {
        assert_eq!(Platform::parse("NES"), Some(Platform::Nes));
        assert_eq!(Platform::parse("ps4"), Some(Platform::Ps4));
        assert_eq!(Platform::parse("PS5"), Some(Platform::Ps4));
        assert_eq!(Platform::parse("wine"), Some(Platform::Pc));
        assert_eq!(Platform::parse("nope"), None);
    }

    #[test]
    fn sfo_parser_reads_utf8_values() {
        // Minimal SFO with one key/value pair.
        let mut data = Vec::new();
        data.extend_from_slice(b"\0PSF");
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&36u32.to_le_bytes()); // key table
        data.extend_from_slice(&42u32.to_le_bytes()); // data table
        data.extend_from_slice(&1u32.to_le_bytes()); // count
        data.extend_from_slice(&0u16.to_le_bytes()); // key offset
        data.extend_from_slice(&0x0204u16.to_le_bytes()); // format
        data.extend_from_slice(&4u32.to_le_bytes()); // length
        data.extend_from_slice(&8u32.to_le_bytes()); // max length
        data.extend_from_slice(&0u32.to_le_bytes()); // value offset
        data.extend_from_slice(b"TITLE\0");
        data.extend_from_slice(b"Test\0\0\0");
        let path = std::env::temp_dir().join(format!("orbita-sfo-{}.bin", std::process::id()));
        fs::write(&path, &data).unwrap();
        let values = read_sfo(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(values.get("TITLE").map(String::as_str), Some("Test"));
    }

    #[test]
    fn empty_manual_config_is_valid() {
        let config = ManualConfig::default();
        assert_eq!(config.version, 1);
        assert!(config.games.is_empty());
    }
}
