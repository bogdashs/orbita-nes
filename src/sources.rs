//! External Hydra Launcher-compatible game sources.
//!
//! Sources are configured in `~/.config/orbita/sources.json`, downloaded
//! manifests are cached in `~/.cache/orbita/sources/<id>.json`, and only
//! enabled sources contribute games to the combined catalog.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config;
use crate::library::Platform;

const MAX_MANIFEST_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceEntry {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub games_count: usize,
    #[serde(default)]
    pub last_updated: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SourcesConfig {
    #[serde(default)]
    pub sources: Vec<SourceEntry>,
}

#[derive(Clone)]
pub struct SourcesRuntime {
    pub config: SourcesConfig,
    pub games: Vec<SourceGame>,
}

#[derive(Clone, Debug)]
pub struct SourceGame {
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    pub title: String,
    pub platform: Platform,
    pub magnet: Option<String>,
    pub download_uri: Option<String>,
    pub file_size: String,
    pub upload_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HydraManifest {
    #[serde(default)]
    name: String,
    downloads: Vec<HydraDownload>,
}

#[derive(Debug, Deserialize)]
struct HydraDownload {
    title: String,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    uris: Vec<Value>,
    #[serde(default)]
    links: Vec<Value>,
    #[serde(default)]
    url: Option<Value>,
    #[serde(default)]
    magnet: Option<Value>,
    #[serde(default, rename = "fileSize")]
    file_size: Option<Value>,
    #[serde(default, rename = "uploadDate")]
    upload_date: Option<Value>,
}

struct FetchedManifest {
    raw: Vec<u8>,
    manifest: HydraManifest,
}

const LEGAL_PC_MANIFEST: &str = include_str!("../sources/orbita-freeware-pc.json");

/// A verified freeware source shipped with Orbita. It contains direct HTTPS
/// downloads for open-source PC games.
pub fn add_legal_pc_source() -> Result<SourcesConfig> {
    add_source(LEGAL_PC_MANIFEST)
}

/// Only allow direct HTTPS downloads from known open-source hosting hosts.
/// This keeps the HTTP downloader useful for legal freeware; arbitrary
/// mirrors stay link-only. Magnet links are handled by the embedded torrent
/// engine instead.
pub fn is_allowed_download_url(uri: &str) -> bool {
    let Ok(parsed) = url::Url::parse(uri) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    matches!(
        parsed.host_str(),
        Some(
            "github.com"
                | "raw.githubusercontent.com"
                | "objects.githubusercontent.com"
                | "codeload.github.com"
                | "gitlab.com"
                | "codeberg.org"
        )
    )
}

pub fn is_magnet_uri(uri: &str) -> bool {
    let uri = uri.trim_start();
    uri.get(..7)
        .map(|prefix| prefix.eq_ignore_ascii_case("magnet:"))
        .unwrap_or(false)
}

/// Links the built-in downloader can fetch without an external client.
pub fn is_supported_download_uri(uri: &str) -> bool {
    is_magnet_uri(uri) || is_allowed_download_url(uri)
}

pub fn config_path() -> PathBuf {
    config::path("sources.json")
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("orbita").join("sources")
}

fn cache_path(id: &str) -> PathBuf {
    let safe = Path::new(id)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("source");
    cache_dir().join(format!("{safe}.json"))
}

pub fn load_config() -> SourcesConfig {
    let path = config_path();
    match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("sources: cannot parse {}: {error}", path.display());
                SourcesConfig::default()
            }
        },
        Err(_) => {
            let config = SourcesConfig::default();
            if let Err(error) = save_config(&config) {
                eprintln!("sources: cannot create {}: {error:#}", path.display());
            }
            config
        }
    }
}

pub fn save_config(config: &SourcesConfig) -> Result<()> {
    config::write_json_atomic(&config_path(), config)
}

pub fn load_runtime() -> SourcesRuntime {
    runtime_from_config(load_config())
}

pub fn runtime_from_config(config: SourcesConfig) -> SourcesRuntime {
    let games = enabled_games(&config);
    SourcesRuntime { config, games }
}

pub fn add_source(input: &str) -> Result<SourcesConfig> {
    let input = input.trim().trim_start_matches('\u{feff}');
    if input.starts_with('{') || input.starts_with('[') {
        let raw = input.as_bytes().to_vec();
        let manifest = parse_manifest(&raw)?;
        let hash = manifest_hash(&raw);
        return add_fetched_source(
            format!("inline://{hash}"),
            FetchedManifest { raw, manifest },
        );
    }
    let url = validate_url(input)?;
    let fetched = fetch_manifest(&url)?;
    add_fetched_source(url, fetched)
}

fn add_fetched_source(url: String, fetched: FetchedManifest) -> Result<SourcesConfig> {
    let mut config = load_config();
    if config.sources.iter().any(|source| source.url == url) {
        bail!("этот источник уже добавлен");
    }
    let id = uuid_v4();
    write_cache(&id, &fetched.raw)?;
    let entry = SourceEntry {
        id,
        name: manifest_name(&url, &fetched.manifest),
        url,
        enabled: true,
        games_count: fetched.manifest.downloads.len(),
        last_updated: now_iso(),
    };
    config.sources.push(entry);
    save_config(&config)?;
    Ok(config)
}

pub fn refresh_source(id: &str) -> Result<SourcesConfig> {
    let mut config = load_config();
    let index = config
        .sources
        .iter()
        .position(|source| source.id == id)
        .context("источник не найден")?;
    let url = config.sources[index].url.clone();
    let fetched = if url.starts_with("inline://") {
        let raw = fs::read(cache_path(id))
            .with_context(|| "кэш JSON-источника не найден — добавь JSON заново")?;
        let manifest = parse_manifest(&raw)?;
        FetchedManifest { raw, manifest }
    } else {
        fetch_manifest(&url)?
    };
    write_cache(id, &fetched.raw)?;
    let source = &mut config.sources[index];
    source.name = manifest_name(&url, &fetched.manifest);
    source.games_count = fetched.manifest.downloads.len();
    source.last_updated = now_iso();
    save_config(&config)?;
    Ok(config)
}

pub fn toggle_source(id: &str, enabled: bool) -> Result<SourcesConfig> {
    let mut config = load_config();
    let source = config
        .sources
        .iter_mut()
        .find(|source| source.id == id)
        .context("источник не найден")?;
    source.enabled = enabled;
    save_config(&config)?;
    Ok(config)
}

pub fn remove_source(id: &str) -> Result<SourcesConfig> {
    let mut config = load_config();
    let before = config.sources.len();
    config.sources.retain(|source| source.id != id);
    if config.sources.len() == before {
        bail!("источник не найден");
    }
    save_config(&config)?;
    if let Err(error) = fs::remove_file(cache_path(id)) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("sources: cannot remove cache for {id}: {error}");
        }
    }
    Ok(config)
}

pub fn enabled_games(config: &SourcesConfig) -> Vec<SourceGame> {
    let mut games = Vec::new();
    for source in config.sources.iter().filter(|source| source.enabled) {
        let path = cache_path(&source.id);
        let raw = match fs::read(&path) {
            Ok(raw) => raw,
            Err(error) => {
                eprintln!("sources: cache missing for {}: {error}", source.name);
                continue;
            }
        };
        let manifest = match serde_json::from_slice::<HydraManifest>(&raw) {
            Ok(manifest) => manifest,
            Err(error) => {
                eprintln!("sources: invalid cache for {}: {error}", source.name);
                continue;
            }
        };
        games.extend(games_from_manifest(source, &manifest));
    }
    games
}

fn games_from_manifest(source: &SourceEntry, manifest: &HydraManifest) -> Vec<SourceGame> {
    manifest
        .downloads
        .iter()
        .filter_map(|download| {
            let title = download.title.trim();
            if title.is_empty() {
                return None;
            }
            let platform = infer_platform(download.platform.as_deref(), title);
            let uris = collect_uris(download);
            let magnet = uris
                .iter()
                .find(|uri| uri.to_ascii_lowercase().starts_with("magnet:"))
                .cloned();
            let download_uri = magnet.clone().or_else(|| uris.first().cloned());
            let id_key = download_uri.as_deref().unwrap_or(title);
            let display_title = clean_source_title(title);
            Some(SourceGame {
                id: source_game_id(&source.id, title, id_key),
                source_id: source.id.clone(),
                source_name: source.name.clone(),
                title: if display_title.is_empty() {
                    title.to_string()
                } else {
                    display_title
                },
                platform,
                magnet,
                download_uri,
                file_size: value_string(download.file_size.as_ref()).unwrap_or_default(),
                upload_date: value_string(download.upload_date.as_ref()),
            })
        })
        .collect()
}

fn collect_uris(download: &HydraDownload) -> Vec<String> {
    let mut uris = Vec::new();
    for value in download.uris.iter().chain(download.links.iter()) {
        if let Some(uri) = uri_string(value) {
            uris.push(uri);
        }
    }
    if let Some(value) = download.url.as_ref() {
        if let Some(uri) = uri_string(value) {
            uris.push(uri);
        }
    }
    if let Some(value) = download.magnet.as_ref() {
        if let Some(uri) = uri_string(value) {
            if uri.starts_with("magnet:") || uri.contains("://") {
                uris.push(uri);
            } else {
                uris.push(format!("magnet:?xt=urn:btih:{uri}"));
            }
        }
    }
    let mut seen = HashSet::new();
    uris.retain(|uri| seen.insert(uri.clone()));
    uris
}

fn uri_string(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(value) => value.clone(),
        Value::Object(map) => map
            .get("uri")
            .or_else(|| map.get("url"))
            .and_then(Value::as_str)?
            .to_string(),
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

pub fn infer_platform(explicit: Option<&str>, title: &str) -> Platform {
    if let Some(value) = explicit {
        if let Some(platform) = Platform::parse(value) {
            return platform;
        }
    }
    let lower = title.to_lowercase();
    if has_word(&lower, "ps4")
        || has_word(&lower, "ps5")
        || lower.contains("playstation 4")
        || lower.contains("playstation 5")
    {
        return Platform::Ps4;
    }
    if has_word(&lower, "nes")
        || has_word(&lower, "dendy")
        || has_word(&lower, "famicom")
        || lower.contains("nintendo entertainment system")
    {
        return Platform::Nes;
    }
    Platform::Pc
}

fn has_word(text: &str, word: &str) -> bool {
    text.contains(&format!("[{word}]"))
        || text.contains(&format!("({word})"))
        || text
            .split(|character: char| !character.is_alphanumeric())
            .any(|part| part == word)
}

/// Platform tags are useful for detection but noisy on cards and break
/// local/source deduplication. Strip only explicit tags or leading
/// `PS4:` / `PS4 -` markers.
fn clean_source_title(title: &str) -> String {
    let mut value = title.trim();
    loop {
        let lower = value.to_lowercase();
        let mut changed = false;
        for tag in ["ps4", "ps5", "nes", "dendy", "pc", "famicom"] {
            let bracketed = [format!("[{tag}]"), format!("({tag})"), format!("【{tag}】")];
            for prefix in &bracketed {
                if lower.starts_with(prefix) {
                    value = value[prefix.len()..].trim_start();
                    changed = true;
                }
            }
            for suffix in &bracketed {
                if lower.ends_with(suffix) {
                    value = value[..value.len() - suffix.len()].trim_end();
                    changed = true;
                }
            }
            for separator in [":", "-", "—"] {
                let prefix = format!("{tag}{separator}");
                if lower.starts_with(&prefix) {
                    value = value[prefix.len()..].trim_start();
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    value
        .trim_matches(|character: char| {
            character.is_whitespace() || matches!(character, '-' | ':' | '—')
        })
        .to_string()
}

fn value_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

fn source_game_id(source_id: &str, title: &str, key: &str) -> String {
    let mut hasher = DefaultHasher::new();
    source_id.hash(&mut hasher);
    title.hash(&mut hasher);
    key.hash(&mut hasher);
    format!("src-{:016x}", hasher.finish())
}

fn manifest_name(url: &str, manifest: &HydraManifest) -> String {
    let name = manifest.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    if url.starts_with("inline://") {
        return "Импортированный JSON".to_string();
    }
    url::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "Источник".to_string())
}

fn manifest_hash(raw: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    raw.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn parse_manifest(raw: &[u8]) -> Result<HydraManifest> {
    serde_json::from_slice(raw).context("невалидный JSON в формате Hydra Launcher")
}

fn validate_url(url: &str) -> Result<String> {
    let url = url.trim();
    if url.is_empty() {
        bail!("укажи ссылку на JSON-источник");
    }
    let parsed = url::Url::parse(url).context("некорректная ссылка")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("поддерживаются только http/https ссылки");
    }
    Ok(parsed.to_string())
}

fn fetch_manifest(url: &str) -> Result<FetchedManifest> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(45))
        .user_agent(concat!("orbita/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent.get(url).call().map_err(|error| match error {
        ureq::Error::Status(code, _) => anyhow::anyhow!("сервер вернул HTTP {code}"),
        other => anyhow::anyhow!("сеть недоступна: {other}"),
    })?;
    let mut reader = response.into_reader().take((MAX_MANIFEST_BYTES + 1) as u64);
    let mut raw = Vec::new();
    reader
        .read_to_end(&mut raw)
        .context("не удалось прочитать ответ источника")?;
    if raw.len() > MAX_MANIFEST_BYTES {
        bail!("манифест источника слишком большой");
    }
    let manifest = parse_manifest(&raw)?;
    Ok(FetchedManifest { raw, manifest })
}

fn write_cache(id: &str, raw: &[u8]) -> Result<()> {
    let directory = cache_dir();
    fs::create_dir_all(&directory)
        .with_context(|| format!("cannot create {}", directory.display()))?;
    let path = cache_path(id);
    let safe = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("source");
    let temporary = directory.join(format!(".{safe}.json.tmp"));
    let mut file = File::create(&temporary)
        .with_context(|| format!("cannot create {}", temporary.display()))?;
    file.write_all(raw)?;
    file.flush()?;
    fs::rename(&temporary, &path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

fn now_iso() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        remainder / 3_600,
        (remainder % 3_600) / 60,
        remainder % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if month <= 2 { year + 1 } else { year },
        month as u32,
        day as u32,
    )
}

fn uuid_v4() -> String {
    let mut bytes = [0u8; 16];
    let random = File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !random {
        let mut hasher = DefaultHasher::new();
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
            .hash(&mut hasher);
        std::process::id().hash(&mut hasher);
        let hash = hasher.finish().to_le_bytes();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = hash[index % hash.len()];
        }
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_inference_handles_tags_and_plain_words() {
        assert_eq!(infer_platform(None, "[PS4] Bloodborne"), Platform::Ps4);
        assert_eq!(infer_platform(None, "Game (PS5) Deluxe"), Platform::Ps4);
        assert_eq!(infer_platform(None, "[NES] Contra"), Platform::Nes);
        assert_eq!(infer_platform(None, "Dendy: Battletoads"), Platform::Nes);
        assert_eq!(infer_platform(None, "Sonic Genesis"), Platform::Pc);
        assert_eq!(infer_platform(None, "PC: Factorio"), Platform::Pc);
        assert_eq!(
            infer_platform(Some("nes"), "Platform in JSON wins"),
            Platform::Nes
        );
    }

    #[test]
    fn timestamp_conversion_is_iso() {
        let stamp = now_iso();
        assert_eq!(stamp.len(), 20);
        assert!(stamp.ends_with('Z'));
        assert_eq!(&stamp[4..5], "-");
    }

    #[test]
    fn platform_tags_are_cleaned_from_display_titles() {
        assert_eq!(clean_source_title("[PS4] Bloodborne"), "Bloodborne");
        assert_eq!(clean_source_title("(PS5) Demon's Souls"), "Demon's Souls");
        assert_eq!(clean_source_title("NES: Contra"), "Contra");
        assert_eq!(clean_source_title("Contra [NES]"), "Contra");
        assert_eq!(clean_source_title("Factorio"), "Factorio");
        assert_eq!(clean_source_title("Dendy Battletoads"), "Dendy Battletoads");
    }

    #[test]
    fn uuid_has_expected_shape() {
        let id = uuid_v4();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[8], b'-');
        assert_eq!(id.as_bytes()[13], b'-');
        assert_eq!(id.as_bytes()[18], b'-');
        assert_eq!(id.as_bytes()[23], b'-');
    }

    #[test]
    fn download_support_includes_magnets_and_known_https() {
        assert!(is_supported_download_uri("magnet:?xt=urn:btih:abc"));
        assert!(is_supported_download_uri(
            "https://github.com/user/game/releases/download/v1/game.zip"
        ));
        assert!(!is_supported_download_uri("https://example.com/game.zip"));
        assert!(!is_supported_download_uri("http://github.com/game.zip"));
        assert!(!is_supported_download_uri("ftp://example.com/game.zip"));
    }
}

#[cfg(test)]
mod manifest_tests {
    use super::*;

    fn source() -> SourceEntry {
        SourceEntry {
            id: "source-1".into(),
            name: "Test".into(),
            url: "https://example.com/manifest.json".into(),
            enabled: true,
            games_count: 0,
            last_updated: String::new(),
        }
    }

    #[test]
    fn hydra_manifest_accepts_http_and_object_links() {
        let manifest: HydraManifest = serde_json::from_str(
            r#"{
              "name": "Links",
              "downloads": [
                {"title":"HTTP Game","uris":["https://example.com/game.zip"],"fileSize":"1 GB"},
                {"title":"Object Game","uris":[{"uri":"magnet:?xt=urn:btih:object"}],"fileSize":"2 GB"},
                {"title":"Links Field","links":["https://example.com/links.zip"],"fileSize":"3 GB"}
              ]
            }"#,
        )
        .unwrap();
        let games = games_from_manifest(&source(), &manifest);
        assert_eq!(games.len(), 3);
        assert_eq!(
            games[0].download_uri.as_deref(),
            Some("https://example.com/game.zip")
        );
        assert!(games[0].magnet.is_none());
        assert!(games[1].magnet.is_some());
        assert_eq!(
            games[2].download_uri.as_deref(),
            Some("https://example.com/links.zip")
        );
    }

    #[test]
    fn hydra_manifest_maps_tags_magnets_and_sizes() {
        let manifest: HydraManifest = serde_json::from_str(
            r#"{
              "name": "Test",
              "downloads": [
                {"title":"[PS4] Bloodborne","uris":["magnet:?xt=urn:btih:aaa"],"fileSize":"30 GB"},
                {"title":"Dendy Battletoads","uris":["magnet:?xt=urn:btih:bbb"],"fileSize":"512 KB"},
                {"title":"Factorio","platform":"pc","uris":["magnet:?xt=urn:btih:ccc"],"fileSize":"1.5 GB"},
                {"title":"No Link","platform":"nes","uris":[]}
              ]
            }"#,
        )
        .unwrap();
        let games = games_from_manifest(&source(), &manifest);
        assert_eq!(games.len(), 4);
        assert_eq!(games[0].platform, Platform::Ps4);
        assert_eq!(games[1].platform, Platform::Nes);
        assert_eq!(games[2].platform, Platform::Pc);
        assert_eq!(games[0].file_size, "30 GB");
        assert!(games[0].magnet.is_some());
        assert!(games[3].magnet.is_none());
        assert_ne!(games[0].id, games[1].id);
    }
}
