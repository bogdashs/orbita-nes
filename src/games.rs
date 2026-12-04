use std::collections::HashSet;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Context, Result};
use emdendi::nes::input::{A, START};
use emdendi::Nes;

static COVER_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
pub struct GameInfo {
    pub id: String,
    pub path: PathBuf,
    pub title: String,
    pub mapper_id: u16,
    pub mapper_name: &'static str,
    pub prg_kb: usize,
    pub chr_kb: usize,
    pub battery: bool,
    pub size_kb: u64,
}

pub fn default_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("roms/nes"), PathBuf::from("roms")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in ["roms", "ROMs", "Games/nes", ".local/share/emdendi/roms"] {
            dirs.push(home.join(rel));
        }
    }
    if let Ok(extra) = std::env::var("EMDENDI_ROM_PATH") {
        for part in extra.split(':') {
            if !part.trim().is_empty() {
                dirs.push(PathBuf::from(part));
            }
        }
    }
    let mut seen = HashSet::new();
    dirs.retain(|dir| {
        let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        seen.insert(key)
    });
    dirs
}

#[allow(dead_code)]
pub fn scan(dirs: &[PathBuf]) -> Vec<GameInfo> {
    let mut files = Vec::new();
    for dir in dirs {
        walk_path(dir, 0, &mut files);
    }
    let mut seen = HashSet::new();
    let mut games = Vec::new();
    for path in files {
        let key = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name == "nestest.nes" {
            continue;
        }
        if let Ok(info) = parse_info(&path) {
            if info.mapper_id <= 3 {
                games.push(info);
            }
        }
    }
    games.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    games
}

fn walk_path(path: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    if path.is_file() {
        if is_nes(path) {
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
        if name.starts_with('.')
            || name == "target"
            || name == "screenshots"
            || name.eq_ignore_ascii_case("quarantine")
            || name.eq_ignore_ascii_case("_quarantine")
        {
            continue;
        }
        if path.is_dir() {
            if name.eq_ignore_ascii_case("tests") {
                continue;
            }
            walk_path(&path, depth + 1, files);
        } else if is_nes(&path) {
            files.push(path);
        }
    }
}

fn is_nes(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.eq_ignore_ascii_case("nes"))
        .unwrap_or(false)
}

pub fn parse_info(path: &Path) -> Result<GameInfo> {
    let mut header = [0u8; 16];
    File::open(path)
        .with_context(|| "open")?
        .read_exact(&mut header)
        .with_context(|| "read header")?;
    if &header[0..4] != b"NES\x1a" {
        bail!("not an iNES ROM");
    }
    let prg_kb = header[4] as usize * 16;
    if prg_kb == 0 {
        bail!("no PRG banks");
    }
    let chr_kb = header[5] as usize * 8;
    let mapper = ((header[7] & 0xF0) as u16) | ((header[6] >> 4) as u16);
    let battery = header[6] & 0x02 != 0;
    let trainer = header[6] & 0x04 != 0;
    let expected = 16 + usize::from(trainer) * 512 + prg_kb * 1024 + chr_kb * 1024;
    let actual = fs::metadata(path).with_context(|| "stat ROM")?.len() as usize;
    if actual < expected {
        bail!("truncated ROM: expected at least {expected} bytes, got {actual}");
    }
    let size_kb = actual as u64 / 1024;
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("Unknown");
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut hasher);
    Ok(GameInfo {
        id: format!("{:016x}", hasher.finish()),
        path: path.to_path_buf(),
        title: prettify_title(stem),
        mapper_id: mapper,
        mapper_name: mapper_name(mapper),
        prg_kb,
        chr_kb,
        battery,
        size_kb,
    })
}

pub fn mapper_name(mapper: u16) -> &'static str {
    match mapper {
        0 => "NROM",
        1 => "MMC1",
        2 => "UxROM",
        3 => "CNROM",
        _ => "Mapper",
    }
}

pub fn prettify_title(stem: &str) -> String {
    let known = match stem {
        "Alter_Ego" => "Alter Ego",
        "SolarWars" => "Solar Wars 2001",
        "Altercation" => "Altercation",
        "croom" => "Concentration Room",
        "falling" => "Falling",
        "driar" => "Driar",
        "miedow" => "Miedow",
        "yun" => "Yun",
        "novathesquirrel" => "Nova The Squirrel",
        "cheril-the-goddess" => "Cheril The Goddess",
        "nestest" => "nestest",
        "1_Battle_City" => "Battle City",
        "themadwizard" => "The Mad Wizard",
        "super-tilt-bro" => "Super Tilt Bro.",
        "flappybird" => "Flappy Bird",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let mut spaced = String::new();
    let mut prev_lower = false;
    let chars: Vec<char> = stem.chars().collect();
    for (index, ch) in chars.iter().copied().enumerate() {
        if ch == '_' || ch == '-' {
            spaced.push(' ');
            prev_lower = false;
        } else {
            if ch.is_uppercase() {
                let acronym_boundary = index > 0
                    && chars[index - 1].is_uppercase()
                    && chars
                        .get(index + 1)
                        .map(|next| next.is_lowercase())
                        .unwrap_or(false);
                if (prev_lower || acronym_boundary) && !spaced.ends_with(' ') {
                    spaced.push(' ');
                }
            }
            spaced.push(ch);
            prev_lower = ch.is_lowercase();
        }
    }
    let mut out = String::new();
    for word in spaced.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if word
            .chars()
            .all(|ch| ch.is_lowercase() || ch.is_ascii_digit())
        {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(word);
        }
    }
    if out.is_empty() {
        stem.to_string()
    } else {
        out
    }
}

fn cache_root() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("emdendi").join("covers")
}

pub fn cover_cache_path(info: &GameInfo) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    info.path.hash(&mut hasher);
    info.size_kb.hash(&mut hasher);
    if let Ok(metadata) = fs::metadata(&info.path) {
        if let Ok(modified) = metadata.modified() {
            if let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH) {
                duration.as_nanos().hash(&mut hasher);
            }
        }
    }
    cache_root().join(format!("{:016x}.png", hasher.finish()))
}

pub fn cover_png(info: &GameInfo) -> Result<Vec<u8>> {
    let _guard = COVER_LOCK.lock().unwrap();
    let cache = cover_cache_path(info);
    if let Ok(data) = fs::read(&cache) {
        return Ok(data);
    }
    let rgb = generate_cover(&info.path)?;
    save_cover_rgb(&cache, &rgb)?;
    encode_png(&rgb)
}

fn generate_cover(path: &Path) -> Result<Vec<u8>> {
    let mut nes = Nes::from_rom(path)?;
    let mut audio = Vec::new();
    for _ in 0..240 {
        nes.run_frame(&mut audio);
        audio.clear();
    }
    let mut rgb = nes.framebuffer().to_vec();
    if !interesting(&rgb) {
        let mut nes = Nes::from_rom(path)?;
        for frame in 0..720 {
            let mut buttons = 0;
            if (60..80).contains(&frame)
                || (240..260).contains(&frame)
                || (420..440).contains(&frame)
                || (600..620).contains(&frame)
            {
                buttons |= START | A;
            }
            nes.set_buttons(0, buttons);
            nes.run_frame(&mut audio);
            audio.clear();
        }
        rgb = nes.framebuffer().to_vec();
    }
    if !interesting(&rgb) {
        bail!("no interesting title screen");
    }
    Ok(rgb)
}

fn interesting(rgb: &[u8]) -> bool {
    let mut colors = HashSet::new();
    let mut sum = 0u64;
    let mut count = 0u64;
    for pixel in rgb.chunks_exact(3 * 7) {
        let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
        colors.insert((r >> 5, g >> 5, b >> 5));
        sum += r as u64 + g as u64 + b as u64;
        count += 3;
    }
    let avg = if count == 0 { 0 } else { sum / count };
    colors.len() >= 5 && avg > 12
}

fn save_cover_rgb(path: &Path, rgb: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, encode_png(rgb)?)?;
    Ok(())
}

fn encode_png(rgb: &[u8]) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, 256, 240);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgb)?;
        writer.finish()?;
    }
    Ok(data)
}

#[allow(dead_code)]
pub fn load_cover_rgb(path: &Path) -> Result<Vec<u8>> {
    let decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    let mut reader = decoder.read_info()?;
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .context("PNG output size is unknown")?
    ];
    let frame = reader.next_frame(&mut buffer)?;
    if frame.width != 256 || frame.height != 240 {
        bail!("cover must be 256x240");
    }
    let src = &buffer[..frame.buffer_size()];
    match frame.color_type {
        png::ColorType::Rgb => Ok(src.to_vec()),
        png::ColorType::Rgba => {
            let mut rgb = Vec::with_capacity(256 * 240 * 3);
            for pixel in src.chunks_exact(4) {
                rgb.extend_from_slice(&pixel[..3]);
            }
            Ok(rgb)
        }
        png::ColorType::Grayscale => {
            let mut rgb = Vec::with_capacity(256 * 240 * 3);
            for &gray in src {
                rgb.extend_from_slice(&[gray, gray, gray]);
            }
            Ok(rgb)
        }
        png::ColorType::GrayscaleAlpha => {
            let mut rgb = Vec::with_capacity(256 * 240 * 3);
            for pixel in src.chunks_exact(2) {
                rgb.extend_from_slice(&[pixel[0], pixel[0], pixel[0]]);
            }
            Ok(rgb)
        }
        png::ColorType::Indexed => bail!("indexed covers are not supported"),
    }
}

pub fn human_kb(kb: u64) -> String {
    if kb >= 1024 {
        format!("{:.1} МБ", kb as f32 / 1024.0)
    } else {
        format!("{kb} КБ")
    }
}

#[derive(Default)]
pub struct CleanupReport {
    pub moved: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

/// Move invalid or unsupported ROMs to a quarantine folder.
///
/// Files are never deleted. Quarantine default:
/// `$XDG_DATA_HOME/emdendi/quarantine` or `~/.local/share/emdendi/quarantine`.
pub fn cleanup_roms(dirs: &[PathBuf]) -> CleanupReport {
    let mut files = Vec::new();
    for dir in dirs {
        walk_path(dir, 0, &mut files);
    }
    let mut seen = HashSet::new();
    let mut report = CleanupReport::default();
    for path in files {
        let key = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.insert(key) {
            continue;
        }
        if path
            .file_name()
            .and_then(|value| value.to_str())
            .map(|name| name.eq_ignore_ascii_case("nestest.nes"))
            .unwrap_or(false)
        {
            continue;
        }
        let reason = match parse_info(&path) {
            Ok(info) if info.mapper_id <= 3 => continue,
            Ok(info) => format!("mapper {} не поддерживается", info.mapper_id),
            Err(error) => error.to_string(),
        };
        match move_to_quarantine(&path) {
            Ok(target) => {
                eprintln!(
                    "cleanup: {} -> {} ({reason})",
                    path.display(),
                    target.display()
                );
                report.moved.push(target);
            }
            Err(error) => {
                eprintln!("cleanup: cannot move {}: {error:#}", path.display());
                report.failed.push((path, format!("{error:#}")));
            }
        }
    }
    report
}

fn quarantine_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from(".local/share"));
    base.join("emdendi").join("quarantine")
}

fn move_to_quarantine(path: &Path) -> Result<PathBuf> {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut hasher);
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("rom.nes");
    let target = quarantine_dir().join(format!("{:016x}-{name}", hasher.finish()));
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(path, &target) {
        Ok(()) => Ok(target),
        Err(_) => {
            fs::copy(path, &target)?;
            fs::remove_file(path)?;
            Ok(target)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::prettify_title;

    #[test]
    fn titles_keep_acronyms_readable() {
        assert_eq!(prettify_title("MyPCGame"), "My PC Game");
        assert_eq!(prettify_title("NESGame"), "NES Game");
        assert_eq!(prettify_title("SuperTiltBro"), "Super Tilt Bro");
        assert_eq!(prettify_title("10-Yard_Fight"), "10 Yard Fight");
    }
}
