//! Unified game library: NES, PS4 and PC.
//!
//! NES files are kept even when their header is unusual; such entries are
//! marked `unverified` instead of silently disappearing. Parsed NES metadata
//! is cached by path + mtime + size so large libraries open quickly.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{config, games};

const CACHE_VERSION: u32 = 1;
const MAX_DEPTH_NES: usize = 5;
const MAX_DEPTH_PS4: usize = 5;
const MAX_DEPTH_PC: usize = 4;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[cfg_attr(test, allow(dead_code))]
static WINE_IMPORT_LOCK: Mutex<()> = Mutex::new(());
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
    /// A downloaded repack/installer: launching it runs the installer, not
    /// the game itself. After installation the game is imported separately.
    pub installer: bool,
    /// Missing or partially downloaded files: do not launch this entry.
    pub incomplete: bool,
    /// Suspicious things about the selected executable (crash handler,
    /// installer, tiny helper). Shown as red flags in the UI.
    pub launch_flags: Vec<String>,
    /// Proton compat-data directory (`.../pfx` parent) for games installed
    /// inside a Proton prefix. The launcher reuses it instead of creating a
    /// fresh prefix.
    pub proton_prefix: Option<String>,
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
    #[cfg(not(test))]
    import_wine_games();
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
            installer: false,
            incomplete: false,
            launch_flags: Vec::new(),
            proton_prefix: None,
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
        installer: false,
        incomplete: false,
        launch_flags: Vec::new(),
        proton_prefix: None,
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
    sort_pc_candidates(dir, &mut candidates);

    if !is_root && candidates.is_empty() {
        if let Some(setup) = find_repack_setup(dir) {
            if has_repack_marker(dir) || !has_pc_candidate(dir, 0) {
                insert_pc_installer(dir, &setup, entries);
                return;
            }
        }
    }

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

/// The launch file the library scanner would pick for one downloaded game
/// folder. Mirrors `walk_pc` so download status ids match scanned ids.
pub fn pc_launch_path(dir: &Path) -> Option<PathBuf> {
    let read = fs::read_dir(dir).ok()?;
    let mut candidates = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_entry(&name) {
            continue;
        }
        let path = entry.path();
        if path.is_file() && is_pc_candidate(&path) {
            candidates.push(path);
        }
    }
    sort_pc_candidates(dir, &mut candidates);
    candidates.into_iter().next()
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
        pc_launch_title(dir, stem)
    };
    let cover = discover_cover(dir);
    let size_kb = fs::metadata(launch)
        .map(|metadata| metadata.len() / 1024)
        .unwrap_or(0);
    let incomplete = is_incomplete_launch(dir, launch);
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
        installer: false,
        incomplete,
        launch_flags: pc_launch_flags(launch),
        proton_prefix: None,
    };
    entries.insert((Platform::Pc, canonical_string(&game.path)), game);
}

/// A downloaded repack/installer is not a game, but it must still be visible
/// and launchable: clicking it should run `setup.exe` once. After the
/// installer exits, `import_wine_games` imports the installed game.
fn insert_pc_installer(
    dir: &Path,
    setup: &Path,
    entries: &mut HashMap<(Platform, String), GameInfo>,
) {
    if dir.join(".orbita-installed").exists() {
        return;
    }
    let incomplete = is_incomplete_launch(dir, setup);
    let game = GameInfo {
        id: id_for(setup),
        title: title_from_path(dir),
        platform: Platform::Pc,
        path: setup.to_path_buf(),
        root: dir.to_path_buf(),
        cover: discover_cover(dir),
        background: None,
        size_kb: top_level_size_kb(dir),
        unverified: false,
        manual: false,
        runner: None,
        serial: None,
        mapper_id: None,
        mapper_name: None,
        prg_kb: 0,
        chr_kb: 0,
        battery: false,
        installer: true,
        incomplete,
        launch_flags: Vec::new(),
        proton_prefix: None,
    };
    entries.insert((Platform::Pc, canonical_string(&game.path)), game);
}

pub(crate) fn find_repack_setup(dir: &Path) -> Option<PathBuf> {
    let read = fs::read_dir(dir).ok()?;
    let mut candidates: Vec<PathBuf> = read
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let is_setup = name == "setup.exe"
                || (name.starts_with("setup") && name.ends_with(".exe"))
                || name.contains("setup-fitgirl");
            (entry.path().is_file() && is_setup).then(|| entry.path())
        })
        .collect();
    candidates.sort_by_key(|path| {
        (
            path.file_name()
                .map(|name| name.to_string_lossy().len())
                .unwrap_or(0),
            path.clone(),
        )
    });
    candidates.into_iter().next()
}

fn has_repack_marker(dir: &Path) -> bool {
    let Ok(read) = fs::read_dir(dir) else {
        return false;
    };
    read.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        (name.starts_with("fg-") && name.ends_with(".bin"))
            || name.contains("setup-fitgirl")
            || (name.ends_with(".bin") && name.contains("setup"))
    })
}

fn has_pc_candidate(dir: &Path, depth: usize) -> bool {
    if depth > 3 {
        return false;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return false;
    };
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if skip_entry(&name) {
            continue;
        }
        let path = entry.path();
        if path.is_file() && is_pc_candidate(&path) {
            return true;
        }
        if path.is_dir() && has_pc_candidate(&path, depth + 1) {
            return true;
        }
    }
    false
}

fn top_level_size_kb(dir: &Path) -> u64 {
    let Ok(read) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in read.flatten() {
        if let Ok(metadata) = entry.metadata() {
            if metadata.is_file() {
                total = total.saturating_add(metadata.len());
            }
        }
    }
    total / 1024
}

fn pc_priority(path: &Path) -> u8 {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "appimage" => 0,
        "exe" => 1,
        "sh" => 2,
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

/// Pick the launch file inside one game folder. Extension preference stays
/// first (AppImage before exe before shell script), then the executable whose
/// name matches the folder wins over helpers, launchers and crash handlers.
fn sort_pc_candidates(dir: &Path, candidates: &mut [PathBuf]) {
    candidates.sort_by(|a, b| {
        pc_priority(a)
            .cmp(&pc_priority(b))
            .then_with(|| pc_candidate_rank(dir, b).cmp(&pc_candidate_rank(dir, a)))
            .then_with(|| a.cmp(b))
    });
}

fn pc_candidate_rank(dir: &Path, path: &Path) -> u64 {
    let stem = normalize_name(
        path.file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default(),
    );
    let folder = dir
        .file_name()
        .and_then(|value| value.to_str())
        .map(normalize_name)
        .unwrap_or_default();
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let mut score: u64 = if !stem.is_empty() && !folder.is_empty() {
        if stem == folder {
            100
        } else if stem.starts_with(&folder) || folder.starts_with(&stem) {
            60
        } else if common_prefix_len(&stem, &folder) >= 4 {
            20
        } else {
            0
        }
    } else {
        0
    };
    if matches!(
        pc_exe_risk(name, 0),
        PcExeRisk::Blocking | PcExeRisk::Suspicious
    ) {
        score = score.saturating_sub(80);
    }
    let path_lower = path.to_string_lossy().to_ascii_lowercase();
    if path_lower.contains("/binaries/win64/") || path_lower.contains("\\binaries\\win64\\") {
        score += 60;
    }
    if name.to_ascii_lowercase().ends_with("win64-shipping.exe") {
        score += 80;
    }
    // A main game binary is usually much larger than helper tools. Keep this
    // below the name match so `Game.exe` still wins over a huge launcher.
    let size = fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    score + (size / (8 * 1024 * 1024)).min(20) as u64
}

fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars()
        .zip(b.chars())
        .take_while(|(left, right)| left == right)
        .count()
}

fn normalize_name(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `Prison Architect64.exe` should be shown as `Prison Architect`, not
/// `Prison Architect64`.
fn pc_launch_title(dir: &Path, stem: &str) -> String {
    let stem_key = normalize_name(stem);
    let folder_key = dir
        .file_name()
        .and_then(|value| value.to_str())
        .map(normalize_name)
        .unwrap_or_default();
    if !stem_key.is_empty() && !folder_key.is_empty() {
        if let Some(suffix) = stem_key.strip_prefix(&folder_key) {
            if matches!(
                suffix,
                "" | "32" | "64" | "x86" | "x64" | "win32" | "win64" | "original"
            ) {
                return title_from_path(dir);
            }
        }
    }
    games::prettify_title(stem)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PcExeRisk {
    None,
    Suspicious,
    Blocking,
}

/// Red flags for an executable name. Blocking files are never auto-selected;
/// suspicious files are only used when a folder has no better candidate.
fn pc_exe_risk(name: &str, size: u64) -> PcExeRisk {
    let name = name.to_ascii_lowercase();
    if name.contains("setup")
        || name.contains("unins")
        || name.contains("crashpad")
        || name.contains("crashhandler")
        || name.contains("crashreport")
        || name.contains("crashsender")
        || name.contains("quicksfv")
        || name.contains("redist")
        || name.contains("ue4prereq")
        || name.contains("prereq")
        || name.starts_with("dxsetup")
        || name.starts_with("dxwebsetup")
        || name.starts_with("oalinst")
        || name.starts_with("dotnetfx")
        || name == "install.exe"
        || name == "installer.exe"
    {
        return PcExeRisk::Blocking;
    }
    if name.contains("crash")
        || name.contains("launcher")
        || name.contains("helper")
        || name.contains("service")
        || name.contains("reporter")
        || name.contains("updat")
        || name.contains("config")
        || name.contains("settings")
        || name.contains("server")
        || name.contains("benchmark")
        || name.contains("diagnostic")
        || (size > 0 && size < 32 * 1024)
    {
        return PcExeRisk::Suspicious;
    }
    PcExeRisk::None
}

/// Human-readable red flags shown next to a PC game / in the game menu.
fn pc_launch_flags(path: &Path) -> Vec<String> {
    if !is_extension(path, "exe") {
        return Vec::new();
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let size = fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let mut flags = Vec::new();
    match pc_exe_risk(name, size) {
        PcExeRisk::Blocking => flags.push("служебный или установочный файл"),
        PcExeRisk::Suspicious => flags.push("подозрительный exe"),
        PcExeRisk::None => {}
    }
    if lower.contains("crash") {
        flags.push("crash-обработчик");
    }
    if lower.contains("setup")
        || lower.contains("unins")
        || lower == "install.exe"
        || lower == "installer.exe"
    {
        flags.push("установщик или деинсталлятор");
    }
    if lower.contains("launcher") {
        flags.push("лаунчер");
    }
    if lower.contains("helper") || lower.contains("service") || lower.contains("reporter") {
        flags.push("служебный процесс");
    }
    if lower.contains("updat") {
        flags.push("обновлятор");
    }
    if lower.contains("config") || lower.contains("settings") {
        flags.push("конфигуратор");
    }
    if lower.contains("server") {
        flags.push("сервер");
    }
    if size > 0 && size < 32 * 1024 {
        flags.push("очень маленький exe");
    }
    flags.sort_unstable();
    flags.dedup();
    flags.into_iter().map(str::to_string).collect()
}

/// A source download writes `.orbita-incomplete` into its destination until
/// finalization succeeds. Zero-byte launchers are also treated as unfinished.
fn is_incomplete_launch(root: &Path, launch: &Path) -> bool {
    if root.join(".orbita-incomplete").exists() {
        return true;
    }
    launch
        .metadata()
        .map(|metadata| metadata.len() == 0)
        .unwrap_or(true)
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
    if is_installer_name(&name) || is_installer_script(path) || is_self_extracting_exe(path) {
        return false;
    }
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

/// WinRAR/7-Zip self-extracting archives end up in `games/pc` with a `.exe`
/// name. They are installers, not games: running them under Proton either
/// extracts files or fails with 255. Detect them by the archive signature in
/// the SFX stub.
pub(crate) fn is_self_extracting_exe(path: &Path) -> bool {
    if !is_extension(path, "exe") {
        return false;
    }
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if metadata.len() < 8 * 1024 * 1024 {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = vec![0u8; 1024 * 1024];
    let Ok(read) = file.read(&mut header) else {
        return false;
    };
    let header = &header[..read];
    header.windows(6).any(|window| window == b"Rar!\x1a\x07")
        || header
            .windows(6)
            .any(|window| window == b"7z\xbc\xaf\x27\x1c")
        || header.windows(10).any(|window| window == b"WinRAR SFX")
}

/// Installer/uninstaller helpers are not games. This catches FitGirl/GOG/Inno
/// Setup payloads such as `setup.exe`, `setup-fitgirl-01.exe`, `unins000.exe`,
/// `UnityCrashHandler64.exe`, `crashpad_handler32.exe` and `QuickSFV.EXE`.
pub(crate) fn is_installer_name(name: &str) -> bool {
    matches!(pc_exe_risk(name, 0), PcExeRisk::Blocking)
}

/// Orbita used to create `start.sh` wrappers for the first executable it
/// found, including `setup.exe`. Ignore those stale wrappers and any similar
/// installer scripts.
pub(crate) fn is_installer_script(path: &Path) -> bool {
    let is_script = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("sh"))
        .unwrap_or(false)
        || path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|value| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "start" | "run" | "start.sh" | "run.sh"
                )
            })
            .unwrap_or(false);
    if !is_script {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    if !lower.contains("exec ") {
        return false;
    }
    for target in script_exe_targets(path, &text) {
        if !target.is_file() || is_self_extracting_exe(&target) {
            return true;
        }
    }
    lower.contains("setup.exe")
        || lower.contains("setup-fitgirl")
        || lower.contains("unins")
        || lower.contains("dxwebsetup")
        || lower.contains("vcredist")
        || lower.contains("quicksfv")
}

fn script_exe_targets(script: &Path, text: &str) -> Vec<PathBuf> {
    let base = script.parent().unwrap_or_else(|| Path::new("."));
    text.split(|ch: char| ch.is_whitespace() || matches!(ch, '\'' | '"' | ';' | '(' | ')'))
        .filter_map(|token| {
            let token = token.trim_start_matches("./");
            token
                .to_ascii_lowercase()
                .ends_with(".exe")
                .then(|| base.join(token))
        })
        .collect()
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
    #[serde(default)]
    proton_prefix: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ManualConfig {
    #[serde(default = "manual_version")]
    version: u32,
    #[serde(default)]
    games: Vec<ManualEntry>,
    /// Canonical paths the user removed from the library. Wine auto-import
    /// must not resurrect them on the next scan.
    #[serde(default)]
    ignored_wine: Vec<String>,
}

fn manual_version() -> u32 {
    1
}

impl Default for ManualConfig {
    fn default() -> Self {
        Self {
            version: manual_version(),
            games: Vec::new(),
            ignored_wine: Vec::new(),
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

#[derive(Default)]
struct WineUninstallEntry {
    display_name: String,
    install_location: String,
    display_icon: Option<String>,
}

#[derive(Clone)]
struct WinePrefix {
    root: PathBuf,
    drive_c: PathBuf,
    /// Directory that contains `pfx` (Proton compat data root). `None` for
    /// the classic `~/.wine` prefix.
    compat: Option<PathBuf>,
}

fn wine_prefixes() -> Vec<WinePrefix> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut prefixes = Vec::new();
    let mut seen = HashSet::new();
    let wine = home.join(".wine");
    if wine.is_dir() && seen.insert(wine.clone()) {
        prefixes.push(WinePrefix {
            root: wine.clone(),
            drive_c: wine.join("drive_c"),
            compat: None,
        });
    }
    let base = home.join(".local/share/orbita/proton");
    if let Ok(games) = fs::read_dir(&base) {
        for game in games.flatten() {
            let game_dir = game.path();
            let direct = game_dir.join("pfx");
            if direct.is_dir() && seen.insert(direct.clone()) {
                prefixes.push(WinePrefix {
                    root: direct.clone(),
                    drive_c: direct.join("drive_c"),
                    compat: Some(game_dir.clone()),
                });
            }
            let Ok(versions) = fs::read_dir(&game_dir) else {
                continue;
            };
            for version in versions.flatten() {
                let pfx = version.path().join("pfx");
                if pfx.is_dir() && seen.insert(pfx.clone()) {
                    prefixes.push(WinePrefix {
                        root: pfx.clone(),
                        drive_c: pfx.join("drive_c"),
                        compat: Some(version.path()),
                    });
                }
            }
        }
    }
    prefixes
}

/// Inno Setup (FitGirl, GOG, many repacks) writes an uninstall entry into the
/// Wine/Proton registry. Import those installed games so they appear in Orbita
/// even when the installer put them outside `games/pc`.
#[cfg_attr(test, allow(dead_code))]
fn import_wine_games() {
    let _guard = WINE_IMPORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let prefixes = wine_prefixes();
    if prefixes.is_empty() {
        return;
    }
    let library_roots = pc_dirs();
    let mut manual = load_manual();
    let games_before = manual.games.len();
    manual.games.retain(|entry| !is_system_client_entry(entry));
    let mut changed = manual.games.len() != games_before;
    let ignored_before = manual.ignored_wine.len();
    manual.ignored_wine.retain(|path| Path::new(path).exists());
    changed |= manual.ignored_wine.len() != ignored_before;
    let mut seen_paths: HashSet<String> = manual
        .games
        .iter()
        .filter_map(|entry| {
            Path::new(&entry.path)
                .canonicalize()
                .ok()
                .map(|path| path.to_string_lossy().to_string())
        })
        .collect();

    for prefix in prefixes {
        for file in [prefix.root.join("system.reg"), prefix.root.join("user.reg")] {
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            for entry in parse_wine_uninstall_entries(&text) {
                let title = entry.display_name.trim();
                if title.is_empty() {
                    continue;
                }
                let lower_title = title.to_ascii_lowercase();
                if lower_title == "wine"
                    || lower_title == "steam"
                    || lower_title.contains("wine mono")
                    || lower_title.contains("wine gecko")
                    || lower_title.contains("vcredist")
                    || lower_title.contains("directx")
                    || lower_title.contains("microsoft visual c++")
                {
                    continue;
                }
                let Some(install_dir) =
                    wine_path_to_linux_with_prefix(&entry.install_location, &prefix)
                else {
                    continue;
                };
                if !install_dir.is_dir() {
                    continue;
                }
                let lower_dir = install_dir.to_string_lossy().to_ascii_lowercase();
                if lower_dir.contains("/windows")
                    || lower_dir.contains("/programdata")
                    || lower_dir.contains("/appdata")
                {
                    continue;
                }
                if prefix.compat.is_none() && lower_dir.contains("/program files") {
                    continue;
                }
                let Some(launch) = find_wine_game_exe(
                    &install_dir,
                    entry.display_icon.as_deref(),
                    title,
                    Some(&prefix),
                ) else {
                    continue;
                };
                let canonical_launch = launch.canonicalize().unwrap_or_else(|_| launch.clone());
                let canonical_key = canonical_launch.to_string_lossy().to_string();
                if manual
                    .ignored_wine
                    .iter()
                    .any(|ignored| ignored == &canonical_key)
                {
                    continue;
                }
                if seen_paths.contains(&canonical_key) {
                    continue;
                }
                if library_roots.iter().any(|root| {
                    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
                    canonical_launch.starts_with(canonical_root)
                }) {
                    continue;
                }
                manual.games.push(ManualEntry {
                    title: title.to_string(),
                    platform: Platform::Pc,
                    path: launch.to_string_lossy().to_string(),
                    cover: None,
                    runner: None,
                    proton_prefix: prefix
                        .compat
                        .as_ref()
                        .map(|path| path.to_string_lossy().to_string()),
                });
                seen_paths.insert(canonical_key);
                changed = true;
            }
        }
        import_prefix_folder_games(
            &prefix,
            &mut manual,
            &mut seen_paths,
            &library_roots,
            &mut changed,
        );
    }
    import_install_results(&mut manual, &mut seen_paths, &library_roots, &mut changed);
    if changed {
        if let Err(error) = save_manual(&manual) {
            eprintln!("library: cannot save imported Wine games: {error:#}");
        }
    }
}

/// Some installers create files without an uninstall registry entry. Look in
/// the standard Windows install folders inside the same prefix as a fallback.
fn import_prefix_folder_games(
    prefix: &WinePrefix,
    manual: &mut ManualConfig,
    seen_paths: &mut HashSet<String>,
    library_roots: &[PathBuf],
    changed: &mut bool,
) {
    let mut roots = vec![prefix.drive_c.join("Games")];
    roots.push(prefix.drive_c.join("Program Files"));
    roots.push(prefix.drive_c.join("Program Files (x86)"));
    for root in roots {
        let Ok(read) = fs::read_dir(&root) else {
            continue;
        };
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if name.starts_with('.')
                || matches!(
                    lower.as_str(),
                    "common files"
                        | "windows"
                        | "windows nt"
                        | "internet explorer"
                        | "windows media player"
                        | "windows mail"
                        | "wine"
                        | "wine mono"
                        | "wine gecko"
                        | "mono"
                        | "gecko"
                        | "dotnet"
                        | "microsoft"
                        | "microsoft.net"
                        | "microsoft sdks"
                        | "microsoft visual studio"
                        | "msbuild"
                        | "reference assemblies"
                        | "uninstall"
                        | "temp"
                        | "steam"
                        | "steamworks"
                        | "steamvr"
                        | "steamcmd"
                        | "epic games"
                        | "gog galaxy"
                        | "battle.net"
                        | "ubisoft"
                        | "ea games"
                )
            {
                continue;
            }
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(launch) = find_wine_game_exe(&path, None, &name, Some(prefix)) else {
                continue;
            };
            let canonical_launch = launch.canonicalize().unwrap_or_else(|_| launch.clone());
            let canonical_key = canonical_launch.to_string_lossy().to_string();
            if manual
                .ignored_wine
                .iter()
                .any(|ignored| ignored == &canonical_key)
                || seen_paths.contains(&canonical_key)
            {
                continue;
            }
            if library_roots.iter().any(|root| {
                let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
                canonical_launch.starts_with(canonical_root)
            }) {
                continue;
            }
            manual.games.push(ManualEntry {
                title: title_from_path(&path),
                platform: Platform::Pc,
                path: launch.to_string_lossy().to_string(),
                cover: None,
                runner: None,
                proton_prefix: prefix
                    .compat
                    .as_ref()
                    .map(|value| value.to_string_lossy().to_string()),
            });
            seen_paths.insert(canonical_key);
            *changed = true;
        }
    }
}

fn is_system_client_entry(entry: &ManualEntry) -> bool {
    let title = entry.title.trim().to_ascii_lowercase();
    let path = entry.path.replace('\\', "/").to_ascii_lowercase();
    title == "steam"
        || path.ends_with("/steam/steam.exe")
        || path.contains("/steam/steamwebhelper")
        || path.contains("/epic games/launcher")
        || path.contains("/gog galaxy/")
}

fn install_results_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("orbita").join("install-results")
}

/// Temporary installer prefixes are deleted after setup. If the game was
/// installed to a Z: path, the launcher leaves its executable in a small result
/// file so it can still be imported into the library.
fn import_install_results(
    manual: &mut ManualConfig,
    seen_paths: &mut HashSet<String>,
    library_roots: &[PathBuf],
    changed: &mut bool,
) {
    let dir = install_results_dir();
    let Ok(read) = fs::read_dir(&dir) else {
        return;
    };
    for entry in read.flatten() {
        let result_path = entry.path();
        if result_path.extension().and_then(|value| value.to_str()) != Some("txt") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&result_path) else {
            continue;
        };
        for line in text.lines() {
            let raw = line.trim();
            if raw.is_empty() {
                continue;
            }
            let launch = PathBuf::from(raw);
            if !launch.is_file() {
                continue;
            }
            let canonical_launch = launch.canonicalize().unwrap_or_else(|_| launch.clone());
            let canonical_key = canonical_launch.to_string_lossy().to_string();
            if manual
                .ignored_wine
                .iter()
                .any(|ignored| ignored == &canonical_key)
                || seen_paths.contains(&canonical_key)
            {
                continue;
            }
            if library_roots.iter().any(|root| {
                let canonical_root = root.canonicalize().unwrap_or_else(|_| root.clone());
                canonical_launch.starts_with(canonical_root)
            }) {
                continue;
            }
            let title = launch
                .parent()
                .map(title_from_path)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "Installed game".to_string());
            manual.games.push(ManualEntry {
                title,
                platform: Platform::Pc,
                path: launch.to_string_lossy().to_string(),
                cover: None,
                runner: None,
                proton_prefix: None,
            });
            seen_paths.insert(canonical_key);
            *changed = true;
        }
        let _ = fs::remove_file(&result_path);
    }
}

fn parse_wine_uninstall_entries(text: &str) -> Vec<WineUninstallEntry> {
    let mut result = Vec::new();
    let mut current: Option<WineUninstallEntry> = None;
    let mut in_uninstall = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            if let Some(end) = line.find(']') {
                if let Some(entry) = current.take() {
                    if in_uninstall && !entry.display_name.is_empty() {
                        result.push(entry);
                    }
                }
                let key = line[1..end].replace("\\\\", "\\").to_ascii_lowercase();
                in_uninstall = key.contains("\\microsoft\\windows\\currentversion\\uninstall\\");
                if in_uninstall {
                    current = Some(WineUninstallEntry::default());
                }
                continue;
            }
        }
        if !in_uninstall {
            continue;
        }
        let Some((key, value)) = registry_pair(line) else {
            continue;
        };
        let Some(entry) = current.as_mut() else {
            continue;
        };
        if key.eq_ignore_ascii_case("DisplayName") {
            entry.display_name = value;
        } else if key.eq_ignore_ascii_case("InstallLocation") {
            entry.install_location = value;
        } else if key.eq_ignore_ascii_case("DisplayIcon") && !value.trim().is_empty() {
            entry.display_icon = Some(value);
        }
    }
    if let Some(entry) = current {
        if !entry.display_name.is_empty() {
            result.push(entry);
        }
    }
    result
}

fn registry_pair(line: &str) -> Option<(&str, String)> {
    let line = line.strip_prefix('"')?;
    let (key, value) = line.split_once("\"=\"")?;
    let value = value.strip_suffix('"')?;
    Some((key, unescape_registry(value)))
}

fn unescape_registry(value: &str) -> String {
    let mut output = String::new();
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match characters.next() {
            Some('\\') => output.push('\\'),
            Some('"') => output.push('"'),
            Some('n') => output.push('\n'),
            Some('r') => output.push('\r'),
            Some('t') => output.push('\t'),
            Some(other) => {
                output.push('\\');
                output.push(other);
            }
            None => output.push('\\'),
        }
    }
    output
}

fn clean_wine_path(value: &str) -> &str {
    let value = value.trim().trim_matches('"');
    value.split(',').next().unwrap_or(value).trim()
}

fn wine_path_to_linux(value: &str) -> Option<PathBuf> {
    let value = clean_wine_path(value);
    if value.is_empty() {
        return None;
    }
    if value.starts_with('/') {
        return Some(PathBuf::from(value));
    }
    if !value.get(..2)?.eq_ignore_ascii_case("z:") {
        return None;
    }
    let rest = value[2..].trim_start_matches(|character| character == '\\' || character == '/');
    if rest.is_empty() {
        return None;
    }
    Some(PathBuf::from(format!("/{}", rest.replace('\\', "/"))))
}

fn wine_path_to_linux_with_prefix(value: &str, prefix: &WinePrefix) -> Option<PathBuf> {
    let value = clean_wine_path(value);
    if value.is_empty() {
        return None;
    }
    if value.starts_with('/') {
        return Some(PathBuf::from(value));
    }
    if value.get(..2)?.eq_ignore_ascii_case("z:") {
        return wine_path_to_linux(value);
    }
    if !value.get(..2)?.eq_ignore_ascii_case("c:") {
        return None;
    }
    let rest = value[2..].trim_start_matches(|character| character == '\\' || character == '/');
    if rest.is_empty() {
        return None;
    }
    let candidate = prefix.drive_c.join(rest.replace('\\', "/"));
    let canonical = candidate.canonicalize().ok()?;
    let drive_c = prefix.drive_c.canonicalize().ok()?;
    canonical.starts_with(drive_c).then_some(canonical)
}

fn find_wine_game_exe(
    install_dir: &Path,
    display_icon: Option<&str>,
    title: &str,
    prefix: Option<&WinePrefix>,
) -> Option<PathBuf> {
    if let Some(icon) = display_icon {
        let icon_path = match prefix {
            Some(prefix) => wine_path_to_linux_with_prefix(icon, prefix),
            None => wine_path_to_linux(icon),
        };
        if let Some(path) = icon_path {
            if path.is_file() && is_pc_candidate(&path) {
                return Some(path);
            }
        }
    }
    let mut files = Vec::new();
    collect_wine_exe_candidates(install_dir, 0, &mut files);
    files
        .into_iter()
        .max_by_key(|path| wine_exe_score(path, install_dir, title))
}

fn collect_wine_exe_candidates(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > 2 {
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
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "_redist" | "redist" | "redistributables" | "support"
        ) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            collect_wine_exe_candidates(&path, depth + 1, files);
            continue;
        }
        if path
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
            && !is_installer_name(&name)
        {
            files.push(path);
        }
    }
}

fn wine_exe_score(path: &Path, root: &Path, title: &str) -> u64 {
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let title = title.to_ascii_lowercase();
    let size = fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let mut score = size.min(50_000_000);
    if !stem.is_empty() {
        if title == stem || title.contains(&stem) || stem.contains(&title) {
            score += 200_000_000;
        }
        if root.to_string_lossy().to_ascii_lowercase().contains(&stem) {
            score += 100_000_000;
        }
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    if matches!(pc_exe_risk(name, size), PcExeRisk::Suspicious) {
        score = score.saturating_sub(300_000_000);
    }
    score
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
        proton_prefix: None,
    };
    let game = build_manual_game(entry.clone());
    let mut config = load_manual();
    config.version = manual_version();
    config.games.retain(|existing| {
        let existing_game = build_manual_game(existing.clone());
        existing_game.id != game.id
    });
    let launch_key = game
        .path
        .canonicalize()
        .unwrap_or_else(|_| game.path.clone())
        .to_string_lossy()
        .to_string();
    config.ignored_wine.retain(|ignored| ignored != &launch_key);
    config.games.push(entry);
    save_manual(&config)?;
    Ok(game)
}

/// Remove a manually added entry. Scanned entries are never touched.
pub fn remove_manual(id: &str) -> Result<bool> {
    let mut config = load_manual();
    let before = config.games.len();
    let mut removed_paths = Vec::new();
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
        if entry_id == id {
            if !entry.path.trim().is_empty() {
                let path = Path::new(&entry.path);
                removed_paths.push(
                    path.canonicalize()
                        .unwrap_or_else(|_| path.to_path_buf())
                        .to_string_lossy()
                        .to_string(),
                );
            }
            false
        } else {
            true
        }
    });
    let removed = config.games.len() != before;
    if removed {
        config.ignored_wine.extend(removed_paths);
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
                sort_pc_candidates(raw, &mut candidates);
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
    let incomplete = !launch.exists();
    let launch_flags = if entry.platform == Platform::Pc {
        pc_launch_flags(&launch)
    } else {
        Vec::new()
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
        installer: false,
        incomplete,
        launch_flags,
        proton_prefix: entry.proton_prefix.clone(),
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

    #[test]
    fn pc_launch_path_matches_scanner_priority() {
        let dir = std::env::temp_dir().join(format!("orbita-pc-launch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("start.sh"), "#!/bin/sh\n").unwrap();
        fs::write(dir.join("game.AppImage"), b"fake").unwrap();
        let launch = pc_launch_path(&dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "game.AppImage");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pc_launch_prefers_the_game_over_crashpad() {
        let root = std::env::temp_dir().join(format!("orbita-pc-crashpad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("Prison Architect");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("crashpad_handler32.exe"), vec![0u8; 1000]).unwrap();
        fs::write(dir.join("crashpad_handler64.exe"), vec![0u8; 2000]).unwrap();
        fs::write(dir.join("unins000.exe"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("Prison Architect64.exe"), vec![0u8; 64 * 1024]).unwrap();
        let launch = pc_launch_path(&dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "Prison Architect64.exe");

        let mut entries = HashMap::new();
        insert_pc(&dir, &launch, &mut entries);
        let game = entries.values().next().unwrap();
        assert_eq!(game.title, "Prison Architect");
        assert!(game.launch_flags.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pc_launch_prefers_hotline_game_over_launcher() {
        let root = std::env::temp_dir().join(format!("orbita-pc-hotline-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("Hotline Miami");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("HotlineMiami_Original.exe"), vec![0u8; 64 * 1024]).unwrap();
        fs::write(dir.join("HotlineGL.exe"), vec![0u8; 32 * 1024]).unwrap();
        fs::write(dir.join("HotlineLauncher.exe"), vec![0u8; 16 * 1024]).unwrap();
        fs::write(dir.join("unins000.exe"), vec![0u8; 10]).unwrap();
        let launch = pc_launch_path(&dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "HotlineMiami_Original.exe");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn suspicious_exe_is_chosen_only_as_a_fallback_and_flagged() {
        let dir = std::env::temp_dir().join(format!("orbita-pc-helper-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let helper = dir.join("Crashpad Handler32.exe");
        fs::write(&helper, vec![0u8; 100]).unwrap();
        assert!(!is_pc_candidate(&helper));

        let updater = dir.join("GameUpdater.exe");
        fs::write(&updater, vec![0u8; 100]).unwrap();
        let launch = pc_launch_path(&dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "GameUpdater.exe");
        let flags = pc_launch_flags(&launch);
        assert!(flags.iter().any(|flag| flag.contains("обновлятор")));
        assert!(flags.iter().any(|flag| flag.contains("маленький")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_extracting_exe_is_not_a_game() {
        use std::io::Write as _;

        let root = std::env::temp_dir().join(format!("orbita-pc-sfx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("60 Seconds _60 Секунд_");
        fs::create_dir_all(&dir).unwrap();

        let sfx = dir.join("60_Seconds_v1.406.exe");
        let mut file = fs::File::create(&sfx).unwrap();
        file.write_all(b"MZ").unwrap();
        file.write_all(b"Rar!\x1a\x07").unwrap();
        file.set_len(9 * 1024 * 1024).unwrap();
        fs::write(
            dir.join("start.sh"),
            "#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 1\nexec './60_Seconds_v1.406.exe' \"$@\"\n",
        )
        .unwrap();

        let nested = dir.join("60_Seconds_v1.406");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("60Seconds.exe"), vec![0u8; 64 * 1024]).unwrap();

        assert!(is_self_extracting_exe(&sfx));
        assert!(!is_pc_candidate(&sfx));
        assert!(is_installer_script(&dir.join("start.sh")));
        assert!(pc_launch_path(&dir).is_none());

        let mut entries = HashMap::new();
        walk_pc(&root, 0, true, &mut entries);
        let game = entries.values().next().unwrap();
        assert!(game.path.ends_with("60_Seconds_v1.406/60Seconds.exe"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installer_files_are_not_games() {
        let dir = std::env::temp_dir().join(format!("orbita-installer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("setup.exe"), b"setup").unwrap();
        fs::write(
            dir.join("start.sh"),
            "#!/bin/sh\nexec './setup.exe' \"$@\"\n",
        )
        .unwrap();
        fs::write(dir.join("6days.exe"), b"game").unwrap();
        assert!(!is_pc_candidate(&dir.join("setup.exe")));
        assert!(!is_pc_candidate(&dir.join("start.sh")));
        assert!(is_pc_candidate(&dir.join("6days.exe")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wine_registry_finds_the_installed_game() {
        let text = r#"
[Software\\Wow6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\6days_is1] 1796408297
"DisplayName"="6days"
"InstallLocation"="Z:\\home\\bogdashss\\sss\\6days\\"
"DisplayIcon"="Z:\\home\\bogdashss\\sss\\6days\\6days.exe,0"
"#;
        let entries = parse_wine_uninstall_entries(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].display_name, "6days");
        assert_eq!(
            entries[0].install_location,
            "Z:\\home\\bogdashss\\sss\\6days\\"
        );
        assert_eq!(
            wine_path_to_linux(&entries[0].install_location).unwrap(),
            PathBuf::from("/home/bogdashss/sss/6days")
        );
    }

    #[test]
    fn wine_game_exe_prefers_the_actual_game() {
        let dir = std::env::temp_dir().join(format!("orbita-wine-game-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("setup.exe"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("unins000.exe"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("UnityCrashHandler64.exe"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("crashpad_handler32.exe"), vec![0u8; 1000]).unwrap();
        fs::write(dir.join("6days.exe"), vec![0u8; 100]).unwrap();
        let launch = find_wine_game_exe(&dir, None, "6days", None).unwrap();
        assert_eq!(launch.file_name().unwrap(), "6days.exe");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wine_c_path_resolves_inside_proton_prefix() {
        let dir = std::env::temp_dir().join(format!("orbita-proton-prefix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pfx = dir.join("pfx");
        let game_dir = pfx.join("drive_c/Games/Test");
        fs::create_dir_all(&game_dir).unwrap();
        let prefix = WinePrefix {
            root: pfx.clone(),
            drive_c: pfx.join("drive_c"),
            compat: Some(dir.clone()),
        };
        let resolved = wine_path_to_linux_with_prefix("C:\\Games\\Test", &prefix).unwrap();
        assert_eq!(resolved, game_dir.canonicalize().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefix_folder_fallback_finds_installed_game() {
        let dir = std::env::temp_dir().join(format!("orbita-prefix-games-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pfx = dir.join("pfx");
        let games = pfx.join("drive_c/Games/Test Game");
        fs::create_dir_all(&games).unwrap();
        fs::write(games.join("TestGame.exe"), vec![0u8; 100]).unwrap();
        fs::write(games.join("unins000.exe"), b"uninstaller").unwrap();
        fs::write(games.join("vcredist_x64.exe"), b"redist").unwrap();
        let prefix = WinePrefix {
            root: pfx.clone(),
            drive_c: pfx.join("drive_c"),
            compat: Some(dir.clone()),
        };
        let mut manual = ManualConfig::default();
        let mut seen = HashSet::new();
        let mut changed = false;
        import_prefix_folder_games(&prefix, &mut manual, &mut seen, &[], &mut changed);
        assert!(changed);
        assert_eq!(manual.games.len(), 1);
        assert!(manual.games[0].path.ends_with("TestGame.exe"));
        assert_eq!(
            manual.games[0].proton_prefix.as_deref(),
            Some(dir.to_string_lossy().as_ref())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repack_installer_is_detected() {
        let dir = std::env::temp_dir().join(format!("orbita-repack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("setup.exe"), b"MZ").unwrap();
        fs::write(dir.join("fg-01.bin"), b"data").unwrap();
        let setup = find_repack_setup(&dir).unwrap();
        assert_eq!(setup.file_name().unwrap(), "setup.exe");
        assert!(has_repack_marker(&dir));
        let _ = fs::remove_dir_all(&dir);
    }
}
