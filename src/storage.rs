//! Storage accounting for the "Хранилище" tab.
//!
//! The module walks the same roots as the library scanner and reports every
//! game, loose ROM, repack folder and unfinished download together with its
//! recursive size. Deleting is intentionally conservative: only items that a
//! fresh scan returned can be removed, library roots are never touched and
//! symbolic links are skipped everywhere.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::{games, library};

const MAX_SCAN_DEPTH: usize = 5;
const MAX_MARKER_DEPTH: usize = 3;
const MAX_SIZE_DEPTH: usize = 48;
const COVER_NAMES: &[&str] = &["cover", "boxart", "folder", "icon", "art"];
const COVER_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    Game,
    Folder,
    Repack,
    Download,
}

impl StorageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::Folder => "folder",
            Self::Repack => "repack",
            Self::Download => "download",
        }
    }
}

/// One row of the storage tab.
#[derive(Clone, Debug, Serialize)]
pub struct StorageItem {
    /// Stable id: `library::id_for` of the launch file or folder.
    pub id: String,
    pub title: String,
    /// `nes`, `ps4` or `pc`.
    pub platform: String,
    pub kind: StorageKind,
    /// Launch file for games, the folder itself otherwise.
    pub path: String,
    /// Folder (or file) that will be removed.
    pub root: String,
    pub size_bytes: u64,
    pub manual: bool,
    pub installed: bool,
    pub incomplete: bool,
    pub file_count: u64,
    /// `manual` for `~/.config/orbita/library.json`, otherwise `library`.
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// Relative `/api/cover/{id}` URL; the UI prefixes the API base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_http: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StorageReport {
    pub items: Vec<StorageItem>,
    pub total_bytes: u64,
    pub roots: Vec<String>,
    /// Capacity of the disk that stores the main PC library.
    pub disk_total_bytes: u64,
    /// Free space on that disk.
    pub disk_free_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DeleteResult {
    /// Always true after a successful request.
    pub deleted: bool,
    /// Whether files were removed from disk (false for record-only removal).
    pub files_deleted: bool,
    pub removed_record: bool,
    pub freed_bytes: u64,
}

#[derive(Clone, Debug)]
struct RootEntry {
    path: PathBuf,
    platform: &'static str,
}

#[derive(Clone, Copy, Debug, Default)]
struct Markers {
    setup: bool,
    fg_bin: bool,
    part: bool,
    complete: bool,
}

/// Canonical directories the storage tab may show and delete inside.
pub fn known_roots(nes_dirs: &[PathBuf]) -> Vec<PathBuf> {
    root_entries(nes_dirs)
        .into_iter()
        .map(|entry| entry.path)
        .collect()
}

/// Scan every platform root plus manual entries from `library.json`.
pub fn scan(nes_dirs: &[PathBuf]) -> StorageReport {
    let roots = root_entries(nes_dirs);
    let known: HashSet<PathBuf> = roots.iter().map(|entry| entry.path.clone()).collect();
    let mut items = Vec::new();

    for root in &roots {
        scan_root(root, &known, &mut items);
    }

    // Only manual entries are taken from the library scan. Regular games are
    // rebuilt above so that installer-only folders stay visible.
    for game in library::scan(nes_dirs) {
        if !game.manual {
            continue;
        }
        if let Some(item) = manual_item(&game, &known) {
            items.push(item);
        }
    }

    let mut items = dedupe_items(items);
    items.sort_by(|left, right| {
        right
            .size_bytes
            .cmp(&left.size_bytes)
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then_with(|| left.id.cmp(&right.id))
    });
    let total_bytes = items.iter().map(|item| item.size_bytes).sum();
    let disk_root = roots.iter().max_by_key(|entry| {
        items
            .iter()
            .filter(|item| Path::new(&item.root).starts_with(&entry.path))
            .map(|item| item.size_bytes)
            .sum::<u64>()
    });
    let (disk_total_bytes, disk_free_bytes) = disk_root
        .map(|entry| disk_space(&entry.path))
        .unwrap_or((0, 0));

    StorageReport {
        items,
        total_bytes,
        roots: roots
            .iter()
            .map(|entry| entry.path.display().to_string())
            .collect(),
        disk_total_bytes,
        disk_free_bytes,
    }
}

#[cfg(unix)]
fn disk_space(path: &Path) -> (u64, u64) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return (0, 0);
    };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return (0, 0);
    }
    let total = (stat.f_blocks as u64).saturating_mul(stat.f_frsize as u64);
    let free = (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64);
    (total, free)
}

#[cfg(not(unix))]
fn disk_space(_path: &Path) -> (u64, u64) {
    (0, 0)
}

/// Recursive size in bytes and number of regular files. Symlinks are skipped.
pub fn dir_size(root: &Path) -> (u64, u64) {
    dir_size_excluding(root, &HashSet::new())
}

/// Remove a filesystem root after safety checks. Returns freed bytes.
///
/// `allow_outside_roots` is meant for manual library entries only.
pub fn remove_root(root: &Path, known_roots: &[PathBuf], allow_outside_roots: bool) -> Result<u64> {
    let canonical = validate_target(root, known_roots, allow_outside_roots)?;
    let (size, _) = dir_size(&canonical);
    remove_path(&canonical)?;
    Ok(size)
}

/// Delete a storage item by id. The id is looked up in a fresh scan, so the
/// caller never gets to submit an arbitrary path.
pub fn delete(id: &str, delete_files: bool, nes_dirs: &[PathBuf]) -> Result<DeleteResult> {
    let report = scan(nes_dirs);
    let item = report
        .items
        .iter()
        .find(|item| item.id == id)
        .cloned()
        .context("элемент хранилища не найден — обнови список")?;

    if !delete_files {
        if !item.manual {
            bail!("этот элемент можно удалить только с диска");
        }
        let removed = library::remove_manual(id)?;
        if !removed {
            bail!("ручная запись не найдена в library.json");
        }
        return Ok(DeleteResult {
            deleted: true,
            files_deleted: false,
            removed_record: true,
            freed_bytes: 0,
        });
    }

    let roots = known_roots(nes_dirs);
    let canonical = validate_target(Path::new(&item.root), &roots, item.manual)?;
    if item.manual {
        ensure_no_nested_items(&canonical, &report.items, &item.id)?;
    }
    let (size, _) = dir_size(&canonical);

    // Remove the manual record first: after the files are gone `id_for` can
    // no longer canonicalize the stored relative path and would miss the entry.
    let removed_record = if item.manual {
        let removed = library::remove_manual(id)?;
        if !removed {
            bail!("ручная запись не найдена в library.json");
        }
        true
    } else {
        false
    };

    remove_path(&canonical)?;
    Ok(DeleteResult {
        deleted: true,
        files_deleted: true,
        removed_record,
        freed_bytes: size,
    })
}

fn root_entries(nes_dirs: &[PathBuf]) -> Vec<RootEntry> {
    let pc_dirs = library::pc_dirs();
    let ps4_dirs = library::ps4_dirs();
    let mut seen = HashSet::new();
    let mut roots = Vec::new();

    for (dirs, platform) in [
        (nes_dirs, "nes"),
        (pc_dirs.as_slice(), "pc"),
        (ps4_dirs.as_slice(), "ps4"),
    ] {
        for dir in dirs {
            let Ok(canonical) = dir.canonicalize() else {
                continue;
            };
            if !canonical.is_dir() || !seen.insert(canonical.clone()) {
                continue;
            }
            roots.push(RootEntry {
                path: canonical,
                platform,
            });
        }
    }

    roots.sort_by(|left, right| {
        left.path
            .components()
            .count()
            .cmp(&right.path.components().count())
            .then_with(|| left.path.cmp(&right.path))
    });
    roots
}

fn scan_root(root: &RootEntry, known: &HashSet<PathBuf>, items: &mut Vec<StorageItem>) {
    let Ok(read) = fs::read_dir(&root.path) else {
        return;
    };
    let mut children: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    children.sort();

    for path in children {
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if skip_name(name) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if is_known_root(&path, known) {
                continue;
            }
            scan_top_folder(&path, root.platform, known, items);
        } else if metadata.is_file() {
            scan_loose_file(&path, root.platform, items);
        }
    }
}

fn scan_top_folder(
    dir: &Path,
    platform: &'static str,
    known: &HashSet<PathBuf>,
    items: &mut Vec<StorageItem>,
) {
    match platform {
        "nes" => scan_nes_folder(dir, known, items),
        "pc" => scan_pc_folder(dir, known, items),
        "ps4" => scan_ps4_folder(dir, known, items),
        _ => items.push(folder_item(dir, platform, known)),
    }
}

fn scan_nes_folder(dir: &Path, known: &HashSet<PathBuf>, items: &mut Vec<StorageItem>) {
    let mut files = Vec::new();
    collect_nes_files(dir, 0, known, &mut files);
    if files.is_empty() {
        items.push(folder_item(dir, "nes", known));
        return;
    }
    for file in files {
        items.push(nes_item(&file));
    }
}

fn scan_pc_folder(dir: &Path, known: &HashSet<PathBuf>, items: &mut Vec<StorageItem>) {
    let mut found = Vec::new();
    if let Some(launch) = library::pc_launch_path(dir) {
        found.push((dir.to_path_buf(), launch));
    } else {
        find_pc_games(dir, 1, known, &mut found);
    }

    match found.len() {
        0 => items.push(folder_item(dir, "pc", known)),
        1 => {
            let (_, launch) = &found[0];
            items.push(pc_item(dir, launch));
        }
        _ => {
            for (root, launch) in found {
                items.push(pc_item(&root, &launch));
            }
        }
    }
}

fn scan_ps4_folder(dir: &Path, known: &HashSet<PathBuf>, items: &mut Vec<StorageItem>) {
    let mut found = Vec::new();
    if dir.join("eboot.bin").is_file() {
        found.push((dir.to_path_buf(), dir.join("eboot.bin")));
    } else {
        find_ps4_games(dir, 1, known, &mut found);
    }

    match found.len() {
        0 => items.push(folder_item(dir, "ps4", known)),
        1 => {
            let (_, launch) = &found[0];
            items.push(ps4_item(dir, launch));
        }
        _ => {
            for (root, launch) in found {
                items.push(ps4_item(&root, &launch));
            }
        }
    }
}

fn find_pc_games(
    dir: &Path,
    depth: usize,
    known: &HashSet<PathBuf>,
    found: &mut Vec<(PathBuf, PathBuf)>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    if let Some(launch) = library::pc_launch_path(dir) {
        found.push((dir.to_path_buf(), launch));
        return;
    }
    for path in child_dirs(dir, known) {
        find_pc_games(&path, depth + 1, known, found);
    }
}

fn find_ps4_games(
    dir: &Path,
    depth: usize,
    known: &HashSet<PathBuf>,
    found: &mut Vec<(PathBuf, PathBuf)>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let eboot = dir.join("eboot.bin");
    if eboot.is_file() {
        found.push((dir.to_path_buf(), eboot));
        return;
    }
    for path in child_dirs(dir, known) {
        find_ps4_games(&path, depth + 1, known, found);
    }
}

fn collect_nes_files(dir: &Path, depth: usize, known: &HashSet<PathBuf>, files: &mut Vec<PathBuf>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if skip_name(name) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if !is_known_root(&path, known) {
                collect_nes_files(&path, depth + 1, known, files);
            }
        } else if metadata.is_file() && is_nes(&path) {
            files.push(path);
        }
    }
}

fn scan_loose_file(path: &Path, platform: &'static str, items: &mut Vec<StorageItem>) {
    if is_nes(path) {
        items.push(nes_item(path));
    } else if platform == "pc" && is_pc_launch_file(path) {
        items.push(pc_item(path, path));
    }
}

fn nes_item(path: &Path) -> StorageItem {
    let (size, file_count) = dir_size(path);
    let title = games::parse_info(path)
        .map(|info| info.title)
        .unwrap_or_else(|_| title_from_path(path));
    StorageItem {
        id: library::id_for(path),
        title,
        platform: "nes".to_string(),
        kind: StorageKind::Game,
        path: path.display().to_string(),
        root: path.display().to_string(),
        size_bytes: size,
        manual: false,
        installed: true,
        incomplete: false,
        file_count,
        source: "library".to_string(),
        cover: None,
        cover_http: None,
    }
}

fn pc_item(root: &Path, launch: &Path) -> StorageItem {
    let (size, file_count) = dir_size(root);
    let cover = root.is_dir().then(|| find_cover(root)).flatten();
    let id = library::id_for(launch);
    StorageItem {
        id: id.clone(),
        title: pc_title(root, launch),
        platform: "pc".to_string(),
        kind: StorageKind::Game,
        path: launch.display().to_string(),
        root: root.display().to_string(),
        size_bytes: size,
        manual: false,
        installed: true,
        incomplete: false,
        file_count,
        source: "library".to_string(),
        cover: cover.as_ref().map(|path| path.display().to_string()),
        cover_http: cover.map(|_| format!("/api/cover/{id}")),
    }
}

fn ps4_item(root: &Path, launch: &Path) -> StorageItem {
    let (size, file_count) = dir_size(root);
    let cover = root.is_dir().then(|| find_cover(root)).flatten();
    let id = library::id_for(launch);
    StorageItem {
        id: id.clone(),
        title: title_from_path(root),
        platform: "ps4".to_string(),
        kind: StorageKind::Game,
        path: launch.display().to_string(),
        root: root.display().to_string(),
        size_bytes: size,
        manual: false,
        installed: true,
        incomplete: false,
        file_count,
        source: "library".to_string(),
        cover: cover.as_ref().map(|path| path.display().to_string()),
        cover_http: cover.map(|_| format!("/api/cover/{id}")),
    }
}

fn manual_item(game: &library::GameInfo, known: &HashSet<PathBuf>) -> Option<StorageItem> {
    let root = if game.platform == library::Platform::Nes {
        game.path.clone()
    } else {
        game.root.clone()
    };
    if root.as_os_str().is_empty() {
        return None;
    }
    let (size, file_count) = dir_size_excluding(&root, known);
    let installed = game.path.exists();
    let cover = game
        .cover
        .clone()
        .or_else(|| root.is_dir().then(|| find_cover(&game.root)).flatten());
    let id = library::id_for(&game.path);
    Some(StorageItem {
        id: id.clone(),
        title: game.title.clone(),
        platform: game.platform.as_str().to_string(),
        kind: StorageKind::Game,
        path: game.path.display().to_string(),
        root: root.display().to_string(),
        size_bytes: size,
        manual: true,
        installed,
        incomplete: !installed,
        file_count,
        source: "manual".to_string(),
        cover: cover.as_ref().map(|path| path.display().to_string()),
        cover_http: cover.map(|_| format!("/api/cover/{id}")),
    })
}

fn folder_item(dir: &Path, platform: &'static str, known: &HashSet<PathBuf>) -> StorageItem {
    let markers = inspect_markers(dir, known);
    let kind = if markers.setup || markers.fg_bin {
        StorageKind::Repack
    } else if markers.part || markers.complete {
        StorageKind::Download
    } else {
        StorageKind::Folder
    };
    let installed = kind == StorageKind::Download && markers.complete && !markers.part;
    let incomplete = kind == StorageKind::Download && !installed;
    let (size, file_count) = dir_size_excluding(dir, known);

    StorageItem {
        id: library::id_for(dir),
        title: title_from_path(dir),
        platform: platform.to_string(),
        kind,
        path: dir.display().to_string(),
        root: dir.display().to_string(),
        size_bytes: size,
        manual: false,
        installed,
        incomplete,
        file_count,
        source: "library".to_string(),
        cover: None,
        cover_http: None,
    }
}

fn dedupe_items(items: Vec<StorageItem>) -> Vec<StorageItem> {
    let mut by_id: HashMap<String, StorageItem> = HashMap::new();
    for item in items {
        match by_id.get_mut(&item.id) {
            Some(existing) => {
                // A manual record knows how to remove itself from
                // library.json, so it wins over an automatically scanned row.
                if item.manual && !existing.manual {
                    *existing = item;
                } else if !item.manual && existing.manual {
                    existing.size_bytes = existing.size_bytes.max(item.size_bytes);
                    existing.file_count = existing.file_count.max(item.file_count);
                } else if item.size_bytes > existing.size_bytes {
                    *existing = item;
                }
            }
            None => {
                by_id.insert(item.id.clone(), item);
            }
        }
    }
    by_id.into_values().collect()
}

fn child_dirs(dir: &Path, known: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    children.sort();
    children
        .into_iter()
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                return false;
            };
            if skip_name(name) || is_known_root(path, known) {
                return false;
            }
            fs::symlink_metadata(path)
                .map(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
                .unwrap_or(false)
        })
        .collect()
}

fn is_known_root(path: &Path, known: &HashSet<PathBuf>) -> bool {
    if known.contains(path) {
        return true;
    }
    path.canonicalize()
        .map(|canonical| known.contains(&canonical))
        .unwrap_or(false)
}

fn skip_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || matches!(
            lower.as_str(),
            "target"
                | "screenshots"
                | "node_modules"
                | "quarantine"
                | "_quarantine"
                | "__macosx"
                | "$recycle.bin"
                | "system volume information"
        )
}

fn is_nes(path: &Path) -> bool {
    path.extension()
        .map(|value| value.eq_ignore_ascii_case("nes"))
        .unwrap_or(false)
}

fn is_pc_launch_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if is_installer_name(&name) {
        return false;
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(extension.as_str(), "sh" | "appimage" | "exe") || name == "apprun"
}

fn is_installer_name(name: &str) -> bool {
    library::is_installer_name(name)
}

fn title_from_path(path: &Path) -> String {
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .and_then(|value| value.to_str())
        .unwrap_or("Unknown");
    games::prettify_title(name)
}

fn pc_title(root: &Path, launch: &Path) -> String {
    let stem = launch
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let generic = matches!(
        stem.to_ascii_lowercase().as_str(),
        "apprun" | "start" | "run" | "game" | "launch" | "play"
    );
    if generic && root.is_dir() {
        title_from_path(root)
    } else if stem.is_empty() {
        title_from_path(launch)
    } else {
        games::prettify_title(stem)
    }
}

fn find_cover(root: &Path) -> Option<PathBuf> {
    if !root.is_dir() {
        return None;
    }
    let icon = root.join("sce_sys").join("icon0.png");
    if icon.is_file() {
        return Some(icon);
    }
    for subdir in ["", "data", "assets", "media"] {
        let base = if subdir.is_empty() {
            root.to_path_buf()
        } else {
            root.join(subdir)
        };
        for name in COVER_NAMES {
            for extension in COVER_EXTENSIONS {
                let candidate = base.join(format!("{name}.{extension}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn inspect_markers(root: &Path, known: &HashSet<PathBuf>) -> Markers {
    let mut markers = Markers::default();
    walk_markers(root, 0, known, &mut markers);
    markers
}

fn walk_markers(dir: &Path, depth: usize, known: &HashSet<PathBuf>, markers: &mut Markers) {
    if depth > MAX_MARKER_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_file() {
            // Dotfiles are checked before the generic hidden-name skip:
            // Orbita's own completion marker is hidden.
            if lower == ".orbita-torrent-complete" {
                markers.complete = true;
            } else if lower.ends_with(".part") {
                markers.part = true;
            } else if lower == "setup.exe"
                || (lower.starts_with("setup-") && lower.ends_with(".exe"))
                || (lower.starts_with("setup_") && lower.ends_with(".exe"))
            {
                markers.setup = true;
            } else if lower.starts_with("fg-") && lower.ends_with(".bin") {
                markers.fg_bin = true;
            }
        } else if metadata.is_dir()
            && !skip_name(name)
            && !skip_marker_dir(&lower)
            && !is_known_root(&path, known)
        {
            walk_markers(&path, depth + 1, known, markers);
        }
    }
}

fn skip_marker_dir(lower: &str) -> bool {
    matches!(
        lower,
        "redist"
            | "_redist"
            | "commonredist"
            | "_commonredist"
            | "redistributables"
            | "support"
            | "_support"
    )
}

fn dir_size_excluding(root: &Path, excluded: &HashSet<PathBuf>) -> (u64, u64) {
    let Ok(metadata) = fs::symlink_metadata(root) else {
        return (0, 0);
    };
    if metadata.file_type().is_symlink() {
        return (0, 0);
    }
    if metadata.is_file() {
        return (metadata.len(), 1);
    }
    if !metadata.is_dir() {
        return (0, 0);
    }
    let mut total = 0;
    let mut files = 0;
    size_walk(root, 0, excluded, &mut total, &mut files);
    (total, files)
}

fn size_walk(
    dir: &Path,
    depth: usize,
    excluded: &HashSet<PathBuf>,
    total: &mut u64,
    files: &mut u64,
) {
    if depth > MAX_SIZE_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if excluded.contains(&path) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            size_walk(&path, depth + 1, excluded, total, files);
        } else if metadata.is_file() {
            *total = total.saturating_add(metadata.len());
            *files += 1;
        }
    }
}

fn validate_target(
    root: &Path,
    known_roots: &[PathBuf],
    allow_outside_roots: bool,
) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(root)
        .with_context(|| format!("путь не найден: {}", root.display()))?;
    if metadata.file_type().is_symlink() {
        bail!("нельзя удалять символическую ссылку: {}", root.display());
    }
    let canonical = root
        .canonicalize()
        .with_context(|| format!("не удалось определить путь: {}", root.display()))?;

    if canonical == Path::new("/") {
        bail!("нельзя удалить корень файловой системы");
    }
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|path| path.canonicalize().ok())
    {
        if canonical == home {
            bail!("нельзя удалить домашнюю папку");
        }
    }
    if let Ok(project) = std::env::current_dir() {
        if let Ok(project) = project.canonicalize() {
            if is_same_or_ancestor(&canonical, &project) {
                bail!("нельзя удалить папку проекта");
            }
        }
    }
    if let Ok(config_dir) = crate::config::dir().canonicalize() {
        if is_same_or_ancestor(&canonical, &config_dir) {
            bail!("нельзя удалить папку настроек Orbita");
        }
    }

    for known in known_roots {
        let known = known.canonicalize().unwrap_or_else(|_| known.to_path_buf());
        if is_same_or_ancestor(&canonical, &known) {
            bail!("нельзя удалить корень библиотеки: {}", known.display());
        }
    }

    if !allow_outside_roots {
        let inside = known_roots.iter().any(|known| {
            let known = known.canonicalize().unwrap_or_else(|_| known.to_path_buf());
            canonical != known && canonical.starts_with(&known)
        });
        if !inside {
            bail!("путь вне папок библиотеки: {}", canonical.display());
        }
    }

    Ok(canonical)
}

fn is_same_or_ancestor(ancestor: &Path, path: &Path) -> bool {
    path == ancestor || path.starts_with(ancestor)
}

fn ensure_no_nested_items(target: &Path, items: &[StorageItem], own_id: &str) -> Result<()> {
    for other in items {
        if other.id == own_id {
            continue;
        }
        let other_root = Path::new(&other.root)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(&other.root));
        if other_root != target && other_root.starts_with(target) {
            bail!(
                "в этой папке есть другие игры — удали их по отдельности: {}",
                other.title
            );
        }
    }
    Ok(())
}

fn remove_path(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("путь не найден: {}", path.display()))?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)
            .with_context(|| format!("не удалось удалить папку {}", path.display()))?;
    } else if metadata.is_file() {
        fs::remove_file(path)
            .with_context(|| format!("не удалось удалить файл {}", path.display()))?;
    } else {
        bail!("неподдерживаемый тип файла: {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "orbita-storage-{}-{label}-{stamp}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn folder_size_counts_files_recursively() {
        let base = temp_root("size");
        fs::write(base.join("one.bin"), vec![0u8; 100]).unwrap();
        fs::create_dir_all(base.join("nested")).unwrap();
        fs::write(base.join("nested").join("two.bin"), vec![0u8; 250]).unwrap();
        fs::write(base.join("nested").join("three.bin"), vec![0u8; 50]).unwrap();

        let (bytes, files) = dir_size(&base);
        assert_eq!(bytes, 400);
        assert_eq!(files, 3);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn folder_size_does_not_follow_symlinks() {
        let base = temp_root("symlink-size");
        let outside = temp_root("symlink-outside");
        fs::write(outside.join("big.bin"), vec![0u8; 4096]).unwrap();
        fs::write(base.join("inside.bin"), vec![0u8; 10]).unwrap();
        std::os::unix::fs::symlink(&outside, base.join("linked")).unwrap();

        let (bytes, files) = dir_size(&base);
        assert_eq!(bytes, 10);
        assert_eq!(files, 1);

        let _ = fs::remove_dir_all(&base);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn deleting_outside_known_roots_is_rejected() {
        let known = temp_root("known");
        let outside = temp_root("outside");
        fs::write(outside.join("keep.bin"), b"keep").unwrap();

        let error = remove_root(&outside, &[known.clone()], false).unwrap_err();
        assert!(error.to_string().contains("вне папок библиотеки"));
        assert!(outside.exists());

        let _ = fs::remove_dir_all(&known);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn deleting_nested_folder_inside_known_root_is_allowed() {
        let known = temp_root("known-nested");
        let game = known.join("Game");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("game.bin"), b"data").unwrap();

        let freed = remove_root(&game, &[known.clone()], false).unwrap();
        assert_eq!(freed, 4);
        assert!(!game.exists());
        assert!(known.exists());

        let _ = fs::remove_dir_all(&known);
    }

    #[test]
    fn deleting_library_root_is_rejected() {
        let known = temp_root("known-root");
        fs::write(known.join("game.bin"), b"data").unwrap();

        let error = remove_root(&known, &[known.clone()], false).unwrap_err();
        assert!(error.to_string().contains("корень библиотеки"));
        assert!(known.exists());

        let _ = fs::remove_dir_all(&known);
    }

    #[cfg(unix)]
    #[test]
    fn deleting_a_symlink_is_rejected() {
        let known = temp_root("known-link");
        let outside = temp_root("outside-link");
        fs::write(outside.join("keep.bin"), b"keep").unwrap();
        let link = known.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let error = remove_root(&link, &[known.clone()], false).unwrap_err();
        assert!(error.to_string().contains("символическую ссылку"));
        assert!(outside.exists());

        let _ = fs::remove_dir_all(&known);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn repack_markers_are_detected() {
        let base = temp_root("markers");
        fs::write(base.join("setup.exe"), b"stub").unwrap();
        fs::write(base.join("fg-01.bin"), b"part").unwrap();
        fs::write(base.join(".orbita-torrent-complete"), b"done").unwrap();

        let markers = inspect_markers(&base, &HashSet::new());
        assert!(markers.setup);
        assert!(markers.fg_bin);
        assert!(markers.complete);
        assert!(!markers.part);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn deletion_of_a_loose_file_inside_a_root_is_allowed() {
        let known = temp_root("known-file");
        let rom = known.join("game.nes");
        fs::write(&rom, b"NES\x1a").unwrap();

        let freed = remove_root(&rom, &[known.clone()], false).unwrap();
        assert_eq!(freed, 4);
        assert!(!rom.exists());
        assert!(known.exists());

        let _ = fs::remove_dir_all(&known);
    }
}
