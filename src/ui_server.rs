use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::games;
use crate::store::{self, DownloadMsg};

#[derive(RustEmbed)]
#[folder = "ui/dist/"]
struct Assets;

#[derive(Clone)]
enum ItemStatus {
    Ready,
    Downloading { received: u64, total: u64 },
    Installed(PathBuf),
    Failed(String),
}

struct StoreRuntime {
    status: Vec<ItemStatus>,
    active: Option<usize>,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct PersistedSettings {
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    fullscreen: bool,
}

struct AppState {
    dirs: Vec<PathBuf>,
    scale: u32,
    fullscreen: Mutex<bool>,
    mute: Mutex<bool>,
    store: Mutex<StoreRuntime>,
    running: Mutex<Option<String>>,
    games: Mutex<Vec<games::GameInfo>>,
    cover_queue: Mutex<HashSet<String>>,
    cover_tx: Sender<games::GameInfo>,
    quit: AtomicBool,
}

pub fn run(dirs: &[PathBuf], scale: u32, fullscreen: bool, mute: bool) -> Result<()> {
    let saved = load_settings();
    let fullscreen = fullscreen || saved.fullscreen;
    let mute = mute || saved.mute;
    let status = store::CATALOG
        .iter()
        .map(|game| {
            let path = store::path_for(game);
            if store::valid_rom(&path) {
                ItemStatus::Installed(path)
            } else {
                ItemStatus::Ready
            }
        })
        .collect();
    let initial_games = games::scan(dirs);
    eprintln!("ui: {} supported games", initial_games.len());
    let (cover_tx, cover_rx) = mpsc::channel::<games::GameInfo>();
    let state = Arc::new(AppState {
        dirs: dirs.to_vec(),
        scale,
        fullscreen: Mutex::new(fullscreen),
        mute: Mutex::new(mute),
        store: Mutex::new(StoreRuntime {
            status,
            active: None,
        }),
        running: Mutex::new(None),
        games: Mutex::new(initial_games),
        cover_queue: Mutex::new(HashSet::new()),
        cover_tx,
        quit: AtomicBool::new(false),
    });

    {
        let state = Arc::clone(&state);
        thread::spawn(move || {
            while let Ok(info) = cover_rx.recv() {
                if !games::cover_cache_path(&info).exists() {
                    if let Err(error) = games::cover_png(&info) {
                        eprintln!("ui: cover {}: {error}", info.title);
                    }
                }
                state.cover_queue.lock().unwrap().remove(&info.id);
            }
        });
    }
    {
        let ids: Vec<String> = state
            .games
            .lock()
            .unwrap()
            .iter()
            .take(4)
            .map(|game| game.id.clone())
            .collect();
        for id in ids {
            enqueue_cover(&state, &id);
        }
    }

    let server =
        Arc::new(Server::http(("127.0.0.1", 0)).map_err(|error| anyhow!("UI server: {error}"))?);
    let addr = server
        .server_addr()
        .to_ip()
        .context("UI server has no TCP address")?;
    let url = format!("http://{addr}/");
    let app_url = prepare_ui_index()
        .and_then(|index| file_url(&index))
        .and_then(|file| {
            let mut parsed = url::Url::parse(&file).ok()?;
            parsed
                .query_pairs_mut()
                .append_pair("api", &format!("http://{addr}"));
            if std::env::var_os("EMDENDI_NO_GAMEPAD").is_some() {
                parsed.query_pairs_mut().append_pair("nopad", "1");
            }
            Some(parsed.to_string())
        })
        .unwrap_or_else(|| url.clone());
    eprintln!("ui: {url}");
    eprintln!("ui app: {app_url}");

    let workers = std::env::var("EMDENDI_UI_WORKERS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(6)
        .clamp(1, 32);
    for _ in 0..workers {
        let server = Arc::clone(&server);
        let state = Arc::clone(&state);
        thread::spawn(move || loop {
            match server.recv() {
                Ok(request) => {
                    if let Err(error) = handle(request, &state) {
                        eprintln!("ui: request error: {error:#}");
                    }
                }
                Err(error) => {
                    eprintln!("ui: server stopped: {error}");
                    break;
                }
            }
        });
    }

    let mut browser = launch_browser(&app_url);
    if browser.is_none() {
        eprintln!("ui: browser not found; open {app_url}");
    }
    while !state.quit.load(Ordering::Relaxed) {
        if let Some(child) = browser.as_mut() {
            if let Ok(Some(_)) = child.try_wait() {
                eprintln!("ui: browser process exited; server stays on {url}");
                browser = None;
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    if let Some(mut child) = browser {
        let _ = child.kill();
    }
    Ok(())
}

fn enqueue_cover(state: &Arc<AppState>, id: &str) {
    let info = {
        state
            .games
            .lock()
            .unwrap()
            .iter()
            .find(|game| game.id == id)
            .cloned()
    };
    let Some(info) = info else {
        return;
    };
    if games::cover_cache_path(&info).exists() {
        return;
    }
    let mut queue = state.cover_queue.lock().unwrap();
    if queue.insert(id.to_string()) {
        let _ = state.cover_tx.send(info);
    }
}

fn rescan_games(state: &Arc<AppState>) {
    let fresh = games::scan(&state.dirs);
    let ids: Vec<String> = {
        let mut games = state.games.lock().unwrap();
        *games = fresh;
        games.iter().take(4).map(|game| game.id.clone()).collect()
    };
    for id in ids {
        enqueue_cover(state, &id);
    }
}

fn handle(mut request: Request, state: &Arc<AppState>) -> Result<()> {
    let method = request.method().clone();
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let mut body = String::new();
    if method == Method::Post {
        request
            .as_reader()
            .read_to_string(&mut body)
            .context("read request body")?;
    }

    if method == Method::Options {
        return respond_data(request, StatusCode(204), b"", "text/plain; charset=utf-8");
    }
    if method == Method::Get && (path == "/" || path == "/index.html") {
        return serve_asset(request, "index.html");
    }
    if method == Method::Get && path.starts_with("/assets/") {
        return serve_asset(request, path.trim_start_matches('/'));
    }
    if method == Method::Get && path.starts_with("/api/cover/") {
        let id = path.trim_start_matches("/api/cover/");
        return serve_cover(request, state, id);
    }

    match (method.clone(), path.as_str()) {
        (Method::Get, "/api/games") => {
            respond_json(request, StatusCode(200), games_payload(state, &url))
        }
        (Method::Get, "/api/search") => {
            respond_json(request, StatusCode(200), search_payload(state, &url))
        }
        (Method::Get, "/api/store") => respond_json(request, StatusCode(200), store_payload(state)),
        (Method::Get, "/api/state") => {
            let running = state.running.lock().unwrap().clone();
            respond_json(
                request,
                StatusCode(200),
                json!({
                    "running": running.is_some(),
                    "title": running,
                }),
            )
        }
        (Method::Get, "/api/settings") => {
            respond_json(request, StatusCode(200), settings_payload(state))
        }
        (Method::Post, "/api/settings") => {
            #[derive(Deserialize)]
            struct Settings {
                mute: Option<bool>,
                fullscreen: Option<bool>,
            }
            let values: Settings = serde_json::from_str(&body).unwrap_or(Settings {
                mute: None,
                fullscreen: None,
            });
            if let Some(mute) = values.mute {
                *state.mute.lock().unwrap() = mute;
            }
            if let Some(fullscreen) = values.fullscreen {
                *state.fullscreen.lock().unwrap() = fullscreen;
            }
            if let Err(error) = persist_settings(state) {
                eprintln!("ui: cannot save settings: {error:#}");
            }
            respond_json(request, StatusCode(200), settings_payload(state))
        }
        (Method::Post, "/api/store/download") => {
            #[derive(Deserialize)]
            struct DownloadRequest {
                id: String,
            }
            let values: DownloadRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match start_download(state, &values.id) {
                Ok(()) => respond_json(request, StatusCode(200), json!({"ok": true})),
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                ),
            }
        }
        (Method::Post, "/api/launch") => {
            #[derive(Deserialize)]
            struct LaunchRequest {
                #[serde(default)]
                id: Option<String>,
                #[serde(default)]
                file: Option<String>,
            }
            let values: LaunchRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match launch_game(state, values.id.as_deref(), values.file.as_deref()) {
                Ok(title) => respond_json(
                    request,
                    StatusCode(200),
                    json!({"ok": true, "title": title}),
                ),
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                ),
            }
        }
        (Method::Post, "/api/quit") => {
            state.quit.store(true, Ordering::Relaxed);
            respond_json(request, StatusCode(200), json!({"ok": true}))
        }
        (Method::Post, "/api/cover/request") => {
            #[derive(Deserialize)]
            struct CoverRequest {
                id: String,
            }
            let values: CoverRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            enqueue_cover(state, &values.id);
            respond_json(request, StatusCode(200), json!({"ok": true}))
        }
        (Method::Post, "/api/refresh") => {
            rescan_games(state);
            respond_json(request, StatusCode(200), json!({"ok": true}))
        }
        _ => {
            if method == Method::Get {
                if let Some(asset) = path.strip_prefix('/') {
                    if Assets::get(asset).is_some() {
                        return serve_asset(request, asset);
                    }
                }
                return serve_asset(request, "index.html");
            }
            respond_json(
                request,
                StatusCode(404),
                json!({"ok": false, "error": "not found"}),
            )
        }
    }
}

fn games_payload(state: &AppState, url: &str) -> Value {
    let games = state.games.lock().unwrap();
    let total = games.len();
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(80)
        .clamp(1, 200);
    let offset = query_param(url, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let end = (offset + limit).min(total);
    let items: Vec<Value> = games[offset..end]
        .iter()
        .map(|game| game_json(game))
        .collect();
    json!({
        "games": items,
        "total": total,
        "offset": offset,
        "limit": limit,
        "dirs": state.dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
    })
}

fn game_json(game: &games::GameInfo) -> Value {
    let cache = games::cover_cache_path(game);
    let cover = if cache.exists() {
        file_url(&cache).map(Value::String).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let cover_http = if cache.exists() {
        Value::String(format!("/api/cover/{}", game.id))
    } else {
        Value::Null
    };
    json!({
        "id": game.id,
        "title": game.title,
        "file": game.path.file_name().and_then(|value| value.to_str()).unwrap_or(""),
        "mapper": game.mapper_name,
        "prg_kb": game.prg_kb,
        "chr_kb": game.chr_kb,
        "battery": game.battery,
        "size_kb": game.size_kb,
        "size": games::human_kb(game.size_kb),
        "cover": cover,
        "cover_http": cover_http,
    })
}

fn search_payload(state: &AppState, url: &str) -> Value {
    let query = query_param(url, "q")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(12)
        .clamp(1, 50);
    let games = state.games.lock().unwrap();
    let mut matches = Vec::new();
    let mut total = 0usize;
    if !query.is_empty() {
        for (index, game) in games.iter().enumerate() {
            if game.title.to_lowercase().contains(&query)
                || game
                    .path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
            {
                total += 1;
                if matches.len() < limit {
                    let mut value = game_json(game);
                    value["index"] = json!(index);
                    matches.push(value);
                }
            }
        }
    }
    json!({"results": matches, "total": total, "query": query})
}

fn query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn store_payload(state: &AppState) -> Value {
    let runtime = state.store.lock().unwrap();
    let items: Vec<Value> = store::CATALOG
        .iter()
        .enumerate()
        .map(|(index, game)| {
            let (status, progress, error, installed, cover, cover_http, game_id) =
                match runtime.status.get(index) {
                    Some(ItemStatus::Installed(path)) => {
                        let info = games::parse_info(path).ok();
                        let cache = info.as_ref().map(games::cover_cache_path);
                        let cover = cache
                            .as_ref()
                            .filter(|cache| cache.exists())
                            .and_then(|cache| file_url(cache))
                            .map(Value::String)
                            .unwrap_or(Value::Null);
                        let cover_http = info
                            .as_ref()
                            .filter(|info| games::cover_cache_path(info).exists())
                            .map(|info| Value::String(format!("/api/cover/{}", info.id)))
                            .unwrap_or(Value::Null);
                        let game_id = info.as_ref().map(|info| info.id.clone());
                        (
                            "installed",
                            1.0f32,
                            Value::Null,
                            true,
                            cover,
                            cover_http,
                            game_id,
                        )
                    }
                    Some(ItemStatus::Downloading { received, total }) => {
                        let total = (*total).max(1);
                        (
                            "downloading",
                            (*received as f32 / total as f32).clamp(0.0, 1.0),
                            Value::Null,
                            false,
                            Value::Null,
                            Value::Null,
                            None,
                        )
                    }
                    Some(ItemStatus::Failed(message)) => (
                        "failed",
                        0.0,
                        Value::String(message.clone()),
                        false,
                        Value::Null,
                        Value::Null,
                        None,
                    ),
                    _ => (
                        "ready",
                        0.0,
                        Value::Null,
                        false,
                        Value::Null,
                        Value::Null,
                        None,
                    ),
                };
            json!({
                "id": game.id,
                "title": game.title,
                "author": game.author,
                "genre": game.genre,
                "players": game.players,
                "description": game.description,
                "file": game.file,
                "mapper": game.mapper,
                "size": store::size_label(game.size),
                "accent": [game.accent.0, game.accent.1, game.accent.2],
                "status": status,
                "progress": progress,
                "error": error,
                "installed": installed,
                "cover": cover,
                "cover_http": cover_http,
                "game_id": game_id,
            })
        })
        .collect();
    json!({
        "items": items,
        "active": runtime.active,
    })
}

fn settings_payload(state: &AppState) -> Value {
    json!({
        "mute": *state.mute.lock().unwrap(),
        "fullscreen": *state.fullscreen.lock().unwrap(),
        "scale": state.scale,
    })
}

fn settings_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("EMDENDI_CONFIG_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("settings.json");
        }
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("emdendi").join("settings.json")
}

fn load_settings() -> PersistedSettings {
    let Ok(text) = std::fs::read_to_string(settings_path()) else {
        return PersistedSettings::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn persist_settings(state: &AppState) -> Result<()> {
    let settings = PersistedSettings {
        mute: *state.mute.lock().unwrap(),
        fullscreen: *state.fullscreen.lock().unwrap(),
    };
    let path = settings_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec_pretty(&settings)?)?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

fn start_download(state: &Arc<AppState>, id: &str) -> Result<()> {
    let index = store::CATALOG
        .iter()
        .position(|game| game.id == id)
        .context("unknown game")?;
    {
        let mut runtime = state.store.lock().unwrap();
        if matches!(
            runtime.status.get(index),
            Some(ItemStatus::Installed(_)) | Some(ItemStatus::Downloading { .. })
        ) {
            return Ok(());
        }
        if runtime.active.is_some() {
            bail!("уже идёт загрузка");
        }
        let game = &store::CATALOG[index];
        runtime.status[index] = ItemStatus::Downloading {
            received: 0,
            total: game.size as u64,
        };
        runtime.active = Some(index);
    }

    let game = &store::CATALOG[index];
    let (tx, rx) = std::sync::mpsc::channel();
    store::spawn_download(index, game, tx);
    let state = Arc::clone(state);
    thread::spawn(move || {
        for message in rx {
            let mut runtime = state.store.lock().unwrap();
            match message {
                DownloadMsg::Progress {
                    index,
                    received,
                    total,
                } => {
                    runtime.status[index] = ItemStatus::Downloading { received, total };
                }
                DownloadMsg::Done { index, path } => {
                    if let Ok(info) = games::parse_info(&path) {
                        eprintln!("ui: installed {} ({})", info.title, path.display());
                        let game_id = info.id.clone();
                        {
                            let mut games = state.games.lock().unwrap();
                            games.retain(|game| game.id != info.id);
                            games.push(info);
                            games.sort_by(|a, b| {
                                a.title.to_lowercase().cmp(&b.title.to_lowercase())
                            });
                        }
                        enqueue_cover(&state, &game_id);
                    }
                    runtime.status[index] = ItemStatus::Installed(path);
                    runtime.active = None;
                }
                DownloadMsg::Failed { index, error } => {
                    eprintln!("ui: download failed: {error}");
                    runtime.status[index] = ItemStatus::Failed(error);
                    runtime.active = None;
                }
            }
        }
        let mut runtime = state.store.lock().unwrap();
        if runtime.active == Some(index) {
            runtime.active = None;
        }
    });
    Ok(())
}

fn find_game(state: &AppState, id: Option<&str>, file: Option<&str>) -> Option<games::GameInfo> {
    state
        .games
        .lock()
        .unwrap()
        .iter()
        .find(|game| {
            id.map(|id| game.id == id).unwrap_or(false)
                || file
                    .map(|file| {
                        game.path
                            .file_name()
                            .and_then(|value| value.to_str())
                            .map(|name| name == file)
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
        })
        .cloned()
}

fn launch_game(state: &Arc<AppState>, id: Option<&str>, file: Option<&str>) -> Result<String> {
    let mut game = find_game(state, id, file);
    if game.is_none() {
        rescan_games(state);
        game = find_game(state, id, file);
    }
    let game = game.context("ROM не найден — обнови библиотеку или скачай игру заново")?;
    {
        if state.running.lock().unwrap().is_some() {
            bail!("игра уже запущена");
        }
    }
    let exe = std::env::current_exe().context("cannot locate emulator binary")?;
    let mut command = Command::new(exe);
    command.arg("--scale").arg(state.scale.to_string());
    if *state.fullscreen.lock().unwrap() {
        command.arg("--fullscreen");
    }
    if *state.mute.lock().unwrap() {
        command.arg("--mute");
    }
    command.arg(&game.path);
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot launch {}", game.path.display()))?;
    let title = game.title.clone();
    *state.running.lock().unwrap() = Some(title.clone());
    eprintln!("ui: launch {}", game.path.display());
    let state = Arc::clone(state);
    thread::spawn(move || {
        let _ = child.wait();
        *state.running.lock().unwrap() = None;
    });
    Ok(title)
}

fn serve_cover(request: Request, state: &AppState, id: &str) -> Result<()> {
    let game = state
        .games
        .lock()
        .unwrap()
        .iter()
        .find(|game| game.id == id)
        .cloned();
    let Some(game) = game else {
        return respond_data(
            request,
            StatusCode(404),
            b"not found",
            "text/plain; charset=utf-8",
        );
    };
    match std::fs::read(games::cover_cache_path(&game)) {
        Ok(png) => respond_data(request, StatusCode(200), &png, "image/png"),
        Err(_) => respond_data(
            request,
            StatusCode(404),
            b"no cover",
            "text/plain; charset=utf-8",
        ),
    }
}

fn serve_asset(request: Request, path: &str) -> Result<()> {
    let mime = match Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    };

    // During development and when the binary sits next to the UI bundle,
    // serve the real files. The embedded copy remains as a fallback for a
    // self-contained install.
    if let Some(data) = read_asset_from_disk(path) {
        return respond_data(request, StatusCode(200), &data, mime);
    }
    let Some(asset) = Assets::get(path) else {
        return respond_data(
            request,
            StatusCode(404),
            b"not found",
            "text/plain; charset=utf-8",
        );
    };
    respond_data(request, StatusCode(200), &asset.data, mime)
}

fn read_asset_from_disk(path: &str) -> Option<Vec<u8>> {
    let mut roots = vec![PathBuf::from("ui/dist")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            roots.push(parent.join("ui/dist"));
            roots.push(parent.join("../../ui/dist"));
        }
    }
    for root in roots {
        let candidate = root.join(path);
        if let Ok(data) = std::fs::read(candidate) {
            return Some(data);
        }
    }
    None
}

fn respond_json(request: Request, status: StatusCode, value: Value) -> Result<()> {
    let body = serde_json::to_vec(&value)?;
    if body.len() > 2048 {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&body)?;
        let compressed = encoder.finish()?;
        return respond_data_encoded(
            request,
            status,
            &compressed,
            "application/json; charset=utf-8",
            Some("gzip"),
        );
    }
    respond_data(request, status, &body, "application/json; charset=utf-8")
}

fn respond_data(request: Request, status: StatusCode, body: &[u8], mime: &str) -> Result<()> {
    respond_data_encoded(request, status, body, mime, None)
}

fn respond_data_encoded(
    request: Request,
    status: StatusCode,
    body: &[u8],
    mime: &str,
    encoding: Option<&str>,
) -> Result<()> {
    let content_type = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes())
        .map_err(|_| anyhow!("invalid content type"))?;
    let cache = Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..])
        .map_err(|_| anyhow!("invalid cache header"))?;
    let allow_origin = Header::from_bytes(&b"Access-Control-Allow-Origin"[..], &b"*"[..])
        .map_err(|_| anyhow!("invalid CORS header"))?;
    let allow_headers =
        Header::from_bytes(&b"Access-Control-Allow-Headers"[..], &b"Content-Type"[..])
            .map_err(|_| anyhow!("invalid CORS header"))?;
    let allow_methods = Header::from_bytes(
        &b"Access-Control-Allow-Methods"[..],
        &b"GET, POST, OPTIONS"[..],
    )
    .map_err(|_| anyhow!("invalid CORS header"))?;
    let allow_private =
        Header::from_bytes(&b"Access-Control-Allow-Private-Network"[..], &b"true"[..])
            .map_err(|_| anyhow!("invalid CORS header"))?;
    let mut response = Response::from_data(body.to_vec())
        .with_status_code(status)
        .with_header(content_type)
        .with_header(cache)
        .with_header(allow_origin)
        .with_header(allow_headers)
        .with_header(allow_methods)
        .with_header(allow_private);
    if let Some(encoding) = encoding {
        let header = Header::from_bytes(&b"Content-Encoding"[..], encoding.as_bytes())
            .map_err(|_| anyhow!("invalid encoding header"))?;
        response = response.with_header(header);
    }
    let response = response.with_chunked_threshold(usize::MAX);
    request.respond(response)?;
    Ok(())
}

fn file_url(path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    url::Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

fn prepare_ui_index() -> Option<PathBuf> {
    let mut roots = vec![PathBuf::from("ui/dist")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            roots.push(parent.join("ui/dist"));
            roots.push(parent.join("../../ui/dist"));
        }
    }
    for root in roots {
        let index = root.join("index.html");
        if index.is_file() {
            return Some(index);
        }
    }

    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("emdendi")
        .join("ui-dist");
    let index = dir.join("index.html");
    if index.is_file() {
        return Some(index);
    }
    for name in Assets::iter() {
        let name = name.as_ref();
        let Some(asset) = Assets::get(name) else {
            continue;
        };
        let target = dir.join(name);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(target, asset.data.as_ref());
    }
    index.is_file().then_some(index)
}

fn launch_browser(url: &str) -> Option<Child> {
    if std::env::var_os("EMDENDI_UI_NO_BROWSER").is_some() {
        return None;
    }
    let profile = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| std::env::temp_dir())
        .join("emdendi")
        .join("ui-profile");
    let _ = std::fs::create_dir_all(profile.join("Default"));
    let preferences = profile.join("Default").join("Preferences");
    if !preferences.exists() {
        let _ = std::fs::write(
            &preferences,
            r#"{
  "brave": {
    "p3a": { "enabled": false },
    "stats": { "reporting_enabled": false }
  },
  "profile": { "exit_type": "Normal" }
}"#,
        );
    }

    for binary in [
        "brave",
        "brave-browser",
        "chromium",
        "google-chrome",
        "google-chrome-stable",
        "microsoft-edge",
    ] {
        let command = Command::new(binary)
            .arg(format!("--app={url}"))
            .arg("--kiosk")
            .arg("--start-fullscreen")
            .arg("--window-size=1600,900")
            .arg("--window-position=80,60")
            .arg("--class=emdendi-ui")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--allow-file-access-from-files")
            .arg("--password-store=basic")
            .arg("--disable-session-crashed-bubble")
            .arg("--hide-crash-restore-bubble")
            .arg("--disable-features=Translate,MediaRouter")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(child) = command {
            return Some(child);
        }
    }
    None
}
