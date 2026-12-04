use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use flate2::write::GzEncoder;
use flate2::Compression;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::games;
use crate::library;
use crate::runners;
use crate::sources;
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

#[derive(Clone)]
struct RunningGame {
    title: String,
    platform: library::Platform,
}

#[derive(Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum SourceDownloadStatus {
    Downloading { received: u64, total: u64 },
    Installed { path: String, game_id: String },
    Failed { error: String },
}

struct AppState {
    dirs: Vec<PathBuf>,
    scale: u32,
    fullscreen: Mutex<bool>,
    mute: Mutex<bool>,
    store: Mutex<StoreRuntime>,
    running: Mutex<Option<RunningGame>>,
    games: Mutex<Vec<library::GameInfo>>,
    runners: Mutex<runners::RunnerConfig>,
    sources: Mutex<sources::SourcesRuntime>,
    source_downloads: Mutex<HashMap<String, SourceDownloadStatus>>,
    source_ops: Mutex<()>,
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
    let runner_config = runners::load();
    eprintln!("ui: runners config {}", runners::config_path().display());
    let sources_runtime = sources::load_runtime();
    eprintln!(
        "ui: sources config {} ({} sources, {} remote games)",
        sources::config_path().display(),
        sources_runtime.config.sources.len(),
        sources_runtime.games.len()
    );
    let initial_games = library::scan(dirs);
    eprintln!("ui: {} games in library", initial_games.len());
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
        runners: Mutex::new(runner_config),
        sources: Mutex::new(sources_runtime),
        source_downloads: Mutex::new(HashMap::new()),
        source_ops: Mutex::new(()),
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
            .filter(|game| game.platform == library::Platform::Nes && !game.unverified)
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
    let Some(nes) = info.to_nes_info() else {
        return;
    };
    if games::cover_cache_path(&nes).exists() {
        return;
    }
    let mut queue = state.cover_queue.lock().unwrap();
    if queue.insert(id.to_string()) {
        let _ = state.cover_tx.send(nes);
    }
}

fn rescan_games(state: &Arc<AppState>) {
    let fresh = library::scan(&state.dirs);
    let ids: Vec<String> = {
        let mut games = state.games.lock().unwrap();
        *games = fresh;
        games
            .iter()
            .filter(|game| game.platform == library::Platform::Nes && !game.unverified)
            .take(6)
            .map(|game| game.id.clone())
            .collect()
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
    if method == Method::Get && path.starts_with("/api/background/") {
        let id = path.trim_start_matches("/api/background/");
        return serve_background(request, state, id);
    }

    match (method.clone(), path.as_str()) {
        (Method::Get, "/api/games") => {
            respond_json(request, StatusCode(200), games_payload(state, &url))
        }
        (Method::Get, "/api/catalog/games")
        | (Method::Get, "/api/catalog")
        | (Method::Get, "/api/catalog_games") => {
            respond_json(request, StatusCode(200), catalog_games_payload(state, &url))
        }
        (Method::Get, "/api/sources") => {
            let runtime = state.sources.lock().unwrap();
            respond_json(request, StatusCode(200), sources_payload(&runtime))
        }
        (Method::Post, "/api/sources/add") => {
            #[derive(Deserialize)]
            struct AddSource {
                url: String,
            }
            let values: AddSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            let result = {
                let _operation = state.source_ops.lock().unwrap();
                sources::add_source(&values.url)
            };
            respond_sources_result(request, state, result)
        }
        (Method::Post, "/api/sources/toggle") => {
            #[derive(Deserialize)]
            struct ToggleSource {
                id: String,
                enabled: bool,
            }
            let values: ToggleSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            let result = {
                let _operation = state.source_ops.lock().unwrap();
                sources::toggle_source(&values.id, values.enabled)
            };
            respond_sources_result(request, state, result)
        }
        (Method::Post, "/api/sources/refresh") => {
            #[derive(Deserialize)]
            struct RefreshSource {
                id: String,
            }
            let values: RefreshSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            let result = {
                let _operation = state.source_ops.lock().unwrap();
                sources::refresh_source(&values.id)
            };
            respond_sources_result(request, state, result)
        }
        (Method::Post, "/api/sources/remove") => {
            #[derive(Deserialize)]
            struct RemoveSource {
                id: String,
            }
            let values: RemoveSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            let result = {
                let _operation = state.source_ops.lock().unwrap();
                sources::remove_source(&values.id)
            };
            respond_sources_result(request, state, result)
        }
        (Method::Get, "/api/sources/downloads") => {
            let downloads = state.source_downloads.lock().unwrap().clone();
            respond_json(request, StatusCode(200), json!({"downloads": downloads}))
        }
        (Method::Post, "/api/sources/add-legal") => {
            let result = {
                let _operation = state.source_ops.lock().unwrap();
                sources::add_legal_pc_source()
            };
            respond_sources_result(request, state, result)
        }
        (Method::Post, "/api/sources/download") => {
            #[derive(Deserialize)]
            struct DownloadSource {
                id: String,
            }
            let values: DownloadSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match start_source_download(state, &values.id) {
                Ok(()) => respond_json(request, StatusCode(200), json!({"ok": true})),
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                ),
            }
        }
        (Method::Get, "/api/search") => {
            respond_json(request, StatusCode(200), search_payload(state, &url))
        }
        (Method::Get, "/api/store") => {
            respond_json(request, StatusCode(200), store_payload(state, &url))
        }
        (Method::Get, "/api/state") => {
            let running = state.running.lock().unwrap().clone();
            respond_json(
                request,
                StatusCode(200),
                json!({
                    "running": running.is_some(),
                    "title": running.as_ref().map(|game| game.title.clone()),
                    "platform": running.as_ref().map(|game| game.platform.as_str()),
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
        (Method::Get, "/api/runners") => {
            let config = state.runners.lock().unwrap().clone();
            respond_json(request, StatusCode(200), runners_payload(&config))
        }
        (Method::Post, "/api/runners") => {
            let values: runners::RunnerConfig = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            let mut config = values;
            runners::normalize(&mut config);
            if let Err(error) = runners::save(&config) {
                return respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                );
            }
            *state.runners.lock().unwrap() = config.clone();
            respond_json(
                request,
                StatusCode(200),
                json!({
                    "ok": true,
                    "runners": runners_payload(&config)["runners"].clone(),
                    "path": runners::config_path().display().to_string(),
                }),
            )
        }
        (Method::Post, "/api/library/add") => {
            #[derive(Deserialize)]
            struct AddRequest {
                title: String,
                platform: String,
                path: String,
                #[serde(default)]
                cover: Option<String>,
                #[serde(default)]
                runner: Option<String>,
            }
            let values: AddRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match library::add_manual(
                &values.title,
                &values.platform,
                &values.path,
                values.cover.as_deref(),
                values.runner.as_deref(),
            ) {
                Ok(game) => {
                    rescan_games(state);
                    let game = state
                        .games
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|entry| entry.id == game.id)
                        .cloned()
                        .unwrap_or(game);
                    enqueue_cover(state, &game.id);
                    respond_json(
                        request,
                        StatusCode(200),
                        json!({"ok": true, "game": game_json(&game)}),
                    )
                }
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": format!("{error:#}")}),
                ),
            }
        }
        (Method::Post, "/api/library/remove") => {
            #[derive(Deserialize)]
            struct RemoveRequest {
                id: String,
            }
            let values: RemoveRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match library::remove_manual(&values.id) {
                Ok(removed) => {
                    rescan_games(state);
                    respond_json(
                        request,
                        StatusCode(200),
                        json!({"ok": true, "removed": removed}),
                    )
                }
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                ),
            }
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
                #[serde(default)]
                platform: Option<String>,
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
            let platform = values
                .platform
                .as_deref()
                .and_then(library::Platform::parse);
            match launch_game(
                state,
                values.id.as_deref(),
                values.file.as_deref(),
                platform,
            ) {
                Ok(game) => respond_json(
                    request,
                    StatusCode(200),
                    json!({
                        "ok": true,
                        "title": game.title,
                        "platform": game.platform.as_str(),
                    }),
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
    let filter = query_param(url, "platform")
        .as_deref()
        .and_then(library::Platform::parse);
    let counts = json!({
        "nes": games.iter().filter(|game| game.platform == library::Platform::Nes).count(),
        "ps4": games.iter().filter(|game| game.platform == library::Platform::Ps4).count(),
        "pc": games.iter().filter(|game| game.platform == library::Platform::Pc).count(),
    });
    let filtered: Vec<&library::GameInfo> = games
        .iter()
        .filter(|game| {
            filter
                .map(|platform| game.platform == platform)
                .unwrap_or(true)
        })
        .collect();
    let total = filtered.len();
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(60)
        .clamp(1, 200);
    let offset = query_param(url, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let end = (offset + limit).min(total);
    let items: Vec<Value> = filtered[offset..end]
        .iter()
        .map(|game| game_json(game))
        .collect();
    json!({
        "games": items,
        "total": total,
        "offset": offset,
        "limit": limit,
        "platform": filter.map(|platform| platform.as_str()).unwrap_or("all"),
        "counts": counts,
        "dirs": state.dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
        "library_dirs": {
            "nes": state.dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            "ps4": library::ps4_dirs().iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            "pc": library::pc_dirs().iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
        },
    })
}

fn sources_payload(runtime: &sources::SourcesRuntime) -> Value {
    json!({
        "sources": runtime.config.sources,
        "path": sources::config_path().display().to_string(),
        "enabled_games": runtime.games.len(),
    })
}

fn respond_sources_result(
    request: Request,
    state: &AppState,
    result: Result<sources::SourcesConfig>,
) -> Result<()> {
    match result {
        Ok(config) => {
            let runtime = sources::runtime_from_config(config);
            let payload = sources_payload(&runtime);
            *state.sources.lock().unwrap() = runtime;
            respond_json(
                request,
                StatusCode(200),
                json!({
                    "ok": true,
                    "sources": payload["sources"].clone(),
                    "path": payload["path"].clone(),
                    "enabled_games": payload["enabled_games"].clone(),
                }),
            )
        }
        Err(error) => respond_json(
            request,
            StatusCode(409),
            json!({"ok": false, "error": format!("{error:#}")}),
        ),
    }
}

enum CatalogItem<'a> {
    Local(&'a library::GameInfo),
    Remote(&'a sources::SourceGame),
}

impl CatalogItem<'_> {
    fn title(&self) -> &str {
        match self {
            Self::Local(game) => &game.title,
            Self::Remote(game) => &game.title,
        }
    }

    fn platform(&self) -> library::Platform {
        match self {
            Self::Local(game) => game.platform,
            Self::Remote(game) => game.platform,
        }
    }

    fn unverified(&self) -> bool {
        match self {
            Self::Local(game) => game.unverified,
            Self::Remote(_) => false,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Local(game) => game_json(game),
            Self::Remote(game) => source_game_json(game),
        }
    }
}

fn catalog_title_key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn catalog_games_payload(state: &AppState, url: &str) -> Value {
    let local = state.games.lock().unwrap();
    let remote = state.sources.lock().unwrap();
    let filter = query_param(url, "platform")
        .as_deref()
        .and_then(library::Platform::parse);

    let mut seen_titles: HashSet<String> = local
        .iter()
        .map(|game| catalog_title_key(&game.title))
        .collect();
    let mut items: Vec<CatalogItem> = local.iter().map(CatalogItem::Local).collect();
    for game in &remote.games {
        let key = catalog_title_key(&game.title);
        if !seen_titles.insert(key) {
            continue;
        }
        items.push(CatalogItem::Remote(game));
    }

    let counts = json!({
        "nes": items.iter().filter(|item| item.platform() == library::Platform::Nes).count(),
        "ps4": items.iter().filter(|item| item.platform() == library::Platform::Ps4).count(),
        "pc": items.iter().filter(|item| item.platform() == library::Platform::Pc).count(),
    });

    if let Some(platform) = filter {
        items.retain(|item| item.platform() == platform);
    }
    items.sort_by_cached_key(|item| {
        (
            item.unverified(),
            item.title().to_lowercase(),
            item.platform().as_str(),
        )
    });

    let total = items.len();
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(60)
        .clamp(1, 200);
    let offset = query_param(url, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let end = (offset + limit).min(total);
    let games: Vec<Value> = items[offset..end]
        .iter()
        .map(CatalogItem::to_json)
        .collect();

    json!({
        "games": games,
        "total": total,
        "offset": offset,
        "limit": limit,
        "platform": filter.map(|platform| platform.as_str()).unwrap_or("all"),
        "counts": counts,
        "dirs": state.dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
        "library_dirs": {
            "nes": state.dirs.iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            "ps4": library::ps4_dirs().iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
            "pc": library::pc_dirs().iter().map(|dir| dir.display().to_string()).collect::<Vec<_>>(),
        },
        "sources": remote.config.sources,
    })
}

fn source_game_json(game: &sources::SourceGame) -> Value {
    let size = if game.file_size.trim().is_empty() {
        "—".to_string()
    } else {
        game.file_size.clone()
    };
    json!({
        "id": game.id,
        "title": game.title,
        "platform": game.platform.as_str(),
        "platform_label": game.platform.label(),
        "file": "",
        "folder": game.source_name,
        "mapper": "",
        "prg_kb": 0,
        "chr_kb": 0,
        "battery": false,
        "serial": Value::Null,
        "unverified": false,
        "manual": false,
        "runner": Value::Null,
        "size_kb": 0,
        "size": size,
        "cover": Value::Null,
        "cover_http": Value::Null,
        "background": Value::Null,
        "background_http": Value::Null,
        "remote": true,
        "source_id": game.source_id,
        "source_name": game.source_name,
        "magnet": game.magnet,
        "download_uri": game.download_uri,
        "downloadable": game
            .download_uri
            .as_deref()
            .map(sources::is_allowed_download_url)
            .unwrap_or(false),
        "file_size": game.file_size,
        "upload_date": game.upload_date,
    })
}

fn game_json(game: &library::GameInfo) -> Value {
    let cover_path = cover_source(game);
    let background_path = background_source(game);
    let cover = cover_path
        .as_ref()
        .and_then(|path| file_url(path))
        .map(Value::String)
        .unwrap_or(Value::Null);
    let cover_http = cover_path
        .as_ref()
        .map(|_| Value::String(format!("/api/cover/{}", game.id)))
        .unwrap_or(Value::Null);
    let background = background_path
        .as_ref()
        .and_then(|path| file_url(path))
        .map(Value::String)
        .unwrap_or(Value::Null);
    let background_http = background_path
        .as_ref()
        .map(|_| Value::String(format!("/api/background/{}", game.id)))
        .unwrap_or(Value::Null);
    json!({
        "id": game.id,
        "title": game.title,
        "platform": game.platform.as_str(),
        "platform_label": game.platform.label(),
        "file": game.path.file_name().and_then(|value| value.to_str()).unwrap_or(""),
        "folder": game.root.file_name().and_then(|value| value.to_str()).unwrap_or(""),
        "mapper": game.mapper_name.clone().unwrap_or_default(),
        "prg_kb": game.prg_kb,
        "chr_kb": game.chr_kb,
        "battery": game.battery,
        "serial": game.serial,
        "unverified": game.unverified,
        "manual": game.manual,
        "runner": game.runner,
        "size_kb": game.size_kb,
        "size": games::human_kb(game.size_kb),
        "cover": cover,
        "cover_http": cover_http,
        "background": background,
        "background_http": background_http,
        "remote": false,
    })
}

fn cover_source(game: &library::GameInfo) -> Option<PathBuf> {
    if game.platform == library::Platform::Nes {
        let info = game.to_nes_info()?;
        let path = games::cover_cache_path(&info);
        path.exists().then_some(path)
    } else {
        game.cover.as_ref().filter(|path| path.is_file()).cloned()
    }
}

fn background_source(game: &library::GameInfo) -> Option<PathBuf> {
    game.background
        .as_ref()
        .filter(|path| path.is_file())
        .cloned()
        .or_else(|| cover_source(game))
}

fn search_payload(state: &AppState, url: &str) -> Value {
    let query = query_param(url, "q")
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let filter = query_param(url, "platform")
        .as_deref()
        .and_then(library::Platform::parse);
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(12)
        .clamp(1, 50);
    let games = state.games.lock().unwrap();
    let mut matches = Vec::new();
    let mut total = 0usize;
    if !query.is_empty() {
        for (index, game) in games.iter().enumerate() {
            if filter
                .map(|platform| game.platform != platform)
                .unwrap_or(false)
            {
                continue;
            }
            let haystack = format!(
                "{} {} {} {}",
                game.title,
                game.path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(""),
                game.root
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(""),
                game.serial.as_deref().unwrap_or("")
            )
            .to_lowercase();
            if haystack.contains(&query) {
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

fn store_payload(state: &AppState, url: &str) -> Value {
    let (items, active) = {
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
                    "platform": "nes",
                    "platform_label": "NES",
                    "unverified": false,
                    "manual": false,
                    "remote": false,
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
        (items, runtime.active)
    };

    let local = state.games.lock().unwrap();
    let sources = state.sources.lock().unwrap();
    let downloads = state.source_downloads.lock().unwrap();
    let mut seen_titles: HashSet<String> = local
        .iter()
        .map(|game| catalog_title_key(&game.title))
        .collect();
    for game in store::CATALOG {
        seen_titles.insert(catalog_title_key(game.title));
    }
    let mut remote: Vec<&sources::SourceGame> = sources
        .games
        .iter()
        .filter(|game| {
            downloads.contains_key(&game.id) || seen_titles.insert(catalog_title_key(&game.title))
        })
        .collect();
    remote.sort_by_key(|game| game.title.to_lowercase());

    let builtin_count = items.len();
    let total = builtin_count + remote.len();
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(60)
        .clamp(1, 200);
    let offset = query_param(url, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
        .min(total);
    let end = (offset + limit).min(total);

    let mut page = Vec::new();
    if offset < builtin_count {
        page.extend(items[offset..end.min(builtin_count)].iter().cloned());
    }
    let remote_start = offset.saturating_sub(builtin_count);
    let remote_end = end.saturating_sub(builtin_count).min(remote.len());
    if remote_end > remote_start {
        page.extend(
            remote[remote_start..remote_end]
                .iter()
                .map(|game| source_store_item_json(game, downloads.get(&game.id))),
        );
    }

    json!({
        "items": page,
        "total": total,
        "offset": offset,
        "limit": limit,
        "active": active,
    })
}

fn source_store_item_json(
    game: &sources::SourceGame,
    download: Option<&SourceDownloadStatus>,
) -> Value {
    let size = if game.file_size.trim().is_empty() {
        "—".to_string()
    } else {
        game.file_size.clone()
    };
    let description = format!("Игра из источника «{}».", game.source_name);
    let mut value = json!({
        "id": game.id,
        "title": game.title,
        "platform": game.platform.as_str(),
        "platform_label": game.platform.label(),
        "unverified": false,
        "manual": false,
        "remote": true,
        "author": game.source_name,
        "genre": "Источник",
        "players": "",
        "description": description,
        "file": "",
        "mapper": "",
        "size": size,
        "accent": [105, 145, 225],
        "status": "remote",
        "progress": 0.0,
        "error": Value::Null,
        "installed": false,
        "cover": Value::Null,
        "cover_http": Value::Null,
        "game_id": Value::Null,
        "source_id": game.source_id,
        "source_name": game.source_name,
        "magnet": game.magnet,
        "download_uri": game.download_uri,
        "downloadable": game
            .download_uri
            .as_deref()
            .map(sources::is_allowed_download_url)
            .unwrap_or(false),
        "file_size": game.file_size,
        "upload_date": game.upload_date,
    });
    match download {
        Some(SourceDownloadStatus::Downloading { received, total }) => {
            value["status"] = json!("downloading");
            value["progress"] = json!((*received as f64 / (*total).max(1) as f64).clamp(0.0, 1.0));
        }
        Some(SourceDownloadStatus::Installed { path, game_id }) => {
            value["status"] = json!("installed");
            value["installed"] = json!(true);
            value["progress"] = json!(1.0);
            value["game_id"] = json!(game_id);
            value["file"] = Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| json!(name))
                .unwrap_or(Value::Null);
        }
        Some(SourceDownloadStatus::Failed { error }) => {
            value["status"] = json!("failed");
            value["error"] = json!(error);
        }
        None => {}
    }
    value
}

fn start_source_download(state: &Arc<AppState>, id: &str) -> Result<()> {
    let game = state
        .sources
        .lock()
        .unwrap()
        .games
        .iter()
        .find(|game| game.id == id)
        .cloned()
        .context("игра источника не найдена")?;
    let uri = game
        .download_uri
        .clone()
        .context("у этой игры нет прямой ссылки для скачивания")?;
    if !sources::is_allowed_download_url(&uri) {
        bail!(
            "оффлайн-загрузка разрешена только для открытых HTTPS-источников \
             (GitHub / GitLab / Codeberg); magnet-ссылки не поддерживаются"
        );
    }
    if !matches!(
        game.platform,
        library::Platform::Pc | library::Platform::Ps4
    ) {
        bail!("оффлайн-загрузка поддерживает только PC и PS4");
    }
    {
        let mut downloads = state.source_downloads.lock().unwrap();
        if let Some(status) = downloads.get(id) {
            match status {
                SourceDownloadStatus::Downloading { .. } => bail!("эта игра уже скачивается"),
                SourceDownloadStatus::Installed { .. } => bail!("эта игра уже скачана"),
                SourceDownloadStatus::Failed { .. } => {}
            }
        }
        downloads.insert(
            id.to_string(),
            SourceDownloadStatus::Downloading {
                received: 0,
                total: 0,
            },
        );
    }
    let root = match game.platform {
        library::Platform::Pc => PathBuf::from("games/pc"),
        library::Platform::Ps4 => PathBuf::from("roms/ps4"),
        library::Platform::Nes => bail!("NES-загрузка отключена"),
    };
    let destination = unique_download_dir(&root, &game.title);
    let state = Arc::clone(state);
    let id = id.to_string();
    thread::spawn(
        move || match download_source_game(&state, &id, &game, &uri, &destination) {
            Ok((launch, game_id)) => {
                rescan_games(&state);
                let status = SourceDownloadStatus::Installed {
                    path: launch.display().to_string(),
                    game_id,
                };
                state
                    .source_downloads
                    .lock()
                    .unwrap()
                    .insert(id.clone(), status);
                eprintln!(
                    "ui: source download installed {} -> {}",
                    game.title,
                    launch.display()
                );
            }
            Err(error) => {
                eprintln!("ui: source download failed for {}: {error:#}", game.title);
                let _ = std::fs::remove_dir_all(&destination);
                state.source_downloads.lock().unwrap().insert(
                    id,
                    SourceDownloadStatus::Failed {
                        error: format!("{error:#}"),
                    },
                );
            }
        },
    );
    Ok(())
}

fn download_source_game(
    state: &Arc<AppState>,
    id: &str,
    game: &sources::SourceGame,
    uri: &str,
    destination: &Path,
) -> Result<(PathBuf, String)> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(180))
        .user_agent(concat!("orbita/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent.get(uri).call().map_err(|error| match error {
        ureq::Error::Status(code, _) => anyhow!("сервер вернул HTTP {code}"),
        other => anyhow!("сеть недоступна: {other}"),
    })?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if total > MAX_BYTES {
        bail!("файл слишком большой для встроенного загрузчика");
    }
    let temp = std::env::temp_dir().join(format!(
        "orbita-source-{}-{}.part",
        sanitize_component(id),
        std::process::id()
    ));
    std::fs::create_dir_all(destination)
        .with_context(|| format!("cannot create {}", destination.display()))?;
    let mut output =
        File::create(&temp).with_context(|| format!("cannot create {}", temp.display()))?;
    let mut reader = response.into_reader();
    let mut buffer = [0u8; 64 * 1024];
    let mut received = 0u64;
    let mut last_report = Instant::now();
    loop {
        let read = reader.read(&mut buffer).context("ошибка загрузки файла")?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .context("ошибка записи файла")?;
        received += read as u64;
        if received > MAX_BYTES {
            let _ = std::fs::remove_file(&temp);
            bail!("файл слишком большой для встроенного загрузчика");
        }
        if last_report.elapsed() >= Duration::from_millis(120) {
            state.source_downloads.lock().unwrap().insert(
                id.to_string(),
                SourceDownloadStatus::Downloading { received, total },
            );
            last_report = Instant::now();
        }
    }
    output.flush()?;
    drop(output);
    state.source_downloads.lock().unwrap().insert(
        id.to_string(),
        SourceDownloadStatus::Downloading {
            received,
            total: total.max(received),
        },
    );

    let lower = url::Url::parse(uri)
        .ok()
        .map(|url| url.path().to_lowercase())
        .unwrap_or_default();
    let extract_result = if lower.ends_with(".zip") {
        run_extract("unzip", &["-q", "-o"], &temp, destination)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        run_tar(&["-xzf"], &temp, destination)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        run_tar(&["-xJf"], &temp, destination)
    } else if lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2") {
        run_tar(&["-xjf"], &temp, destination)
    } else if lower.ends_with(".tar") {
        run_tar(&["-xf"], &temp, destination)
    } else if lower.ends_with(".7z") {
        run_7z(&temp, destination)
    } else if lower.ends_with(".rar") {
        run_unrar(&temp, destination)
    } else if lower.ends_with(".pkg") {
        bail!("PS4 .pkg пока не поддерживается — нужен архив с eboot.bin")
    } else {
        let filename = url::Url::parse(uri)
            .ok()
            .and_then(|url| {
                url.path_segments()
                    .and_then(|segments| segments.last())
                    .map(str::to_string)
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("{}.bin", sanitize_component(&game.title)));
        let target = destination.join(sanitize_component(&filename));
        std::fs::copy(&temp, &target)
            .with_context(|| format!("cannot write {}", target.display()))?;
        if target.extension().and_then(|value| value.to_str()) != Some("bin") {
            let _ = make_executable(&target);
        }
        Ok(())
    };
    let _ = std::fs::remove_file(&temp);
    extract_result?;

    match game.platform {
        library::Platform::Pc => {
            let launcher = ensure_pc_launcher(destination)?;
            let game_id = library::id_for(&launcher);
            Ok((launcher, game_id))
        }
        library::Platform::Ps4 => {
            let eboot = find_named_file(destination, "eboot.bin")
                .context("в архиве нет eboot.bin; PS4 .pkg пока не поддерживается")?;
            let game_id = library::id_for(&eboot);
            Ok((eboot, game_id))
        }
        library::Platform::Nes => bail!("NES-загрузка отключена"),
    }
}

fn run_tar(flags: &[&str], archive: &Path, destination: &Path) -> Result<()> {
    let mut command = Command::new("tar");
    command.args(flags).arg(archive).arg("-C").arg(destination);
    run_extract_command(command, "tar")
}

fn run_extract(tool: &str, flags: &[&str], archive: &Path, destination: &Path) -> Result<()> {
    let mut command = Command::new(tool);
    command.args(flags).arg(archive).arg("-d").arg(destination);
    run_extract_command(command, tool)
}

fn run_7z(archive: &Path, destination: &Path) -> Result<()> {
    for tool in ["7z", "7za"] {
        let mut command = Command::new(tool);
        command
            .arg("x")
            .arg("-y")
            .arg(format!("-o{}", destination.display()))
            .arg(archive);
        if command.output().is_ok() {
            return run_extract_command(command, tool);
        }
    }
    bail!("для .7z нужен 7z/7za в PATH")
}

fn run_unrar(archive: &Path, destination: &Path) -> Result<()> {
    let mut command = Command::new("unrar");
    command.arg("x").arg("-o+").arg(archive).arg(destination);
    run_extract_command(command, "unrar")
}

fn run_extract_command(mut command: Command, name: &str) -> Result<()> {
    let output = command
        .output()
        .with_context(|| format!("не найден распаковщик {name}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{name} завершился с ошибкой: {}", stderr.trim());
    }
    Ok(())
}

fn ensure_pc_launcher(destination: &Path) -> Result<PathBuf> {
    let direct = destination.join("start.sh");
    if direct.is_file() {
        let _ = make_executable(&direct);
        return Ok(direct);
    }
    let binary =
        find_pc_binary(destination).context("в архиве не найден исполняемый файл для PC")?;
    let relative = binary.strip_prefix(destination).unwrap_or(&binary);
    let parent = relative.parent().unwrap_or(Path::new(""));
    let name = relative
        .file_name()
        .and_then(|value| value.to_str())
        .context("некорректное имя исполняемого файла")?;
    let mut script = String::from("#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 1\n");
    if !parent.as_os_str().is_empty() {
        script.push_str(&format!("cd {} || exit 1\n", shell_quote(parent)));
    }
    script.push_str(&format!(
        "exec {} \"$@\"\n",
        shell_quote(&Path::new(".").join(name))
    ));
    std::fs::write(&direct, script)
        .with_context(|| format!("cannot write {}", direct.display()))?;
    make_executable(&direct)?;
    Ok(direct)
}

fn find_pc_binary(root: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    collect_files(root, 0, &mut candidates);
    candidates
        .into_iter()
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_lowercase();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_lowercase();
            if matches!(
                extension.as_str(),
                "so" | "dll" | "pak" | "desktop" | "txt" | "cfg"
            ) || name.contains("srv")
                || name.contains("server")
                || name.contains("crash")
                || name.contains("unins")
            {
                return false;
            }
            matches!(extension.as_str(), "sh" | "appimage" | "exe")
                || name == "apprun"
                || is_executable(path)
        })
        .max_by_key(|path| {
            let name = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_lowercase();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_lowercase();
            let mut score = 0;
            if name.len() >= 3 && root.to_string_lossy().to_lowercase().contains(&name) {
                score += 20;
            }
            if matches!(extension.as_str(), "appimage" | "sh" | "exe") {
                score += 15;
            }
            if is_executable(path) {
                score += 5;
            }
            score
        })
}

fn collect_files(root: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "__MACOSX" {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, depth + 1, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

fn find_named_file(root: &Path, name: &str) -> Option<PathBuf> {
    let mut files = Vec::new();
    collect_files(root, 0, &mut files);
    files
        .into_iter()
        .find(|path| path.file_name().and_then(|value| value.to_str()) == Some(name))
}

fn unique_download_dir(root: &Path, title: &str) -> PathBuf {
    let base = sanitize_component(title);
    let _ = std::fs::create_dir_all(root);
    let mut candidate = root.join(&base);
    let mut index = 2;
    while candidate.exists() {
        candidate = root.join(format!("{base}-{index}"));
        index += 1;
    }
    candidate
}

fn sanitize_component(value: &str) -> String {
    let mut output = String::new();
    for character in value.chars() {
        if character.is_alphanumeric() || matches!(character, ' ' | '-' | '_' | '.') {
            output.push(character);
        } else {
            output.push('_');
        }
    }
    let output = output.split_whitespace().collect::<Vec<_>>().join(" ");
    if output.is_empty() {
        "Game".to_string()
    } else {
        output
    }
}

fn shell_quote(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\'', "'\\''");
    format!("'{value}'")
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

fn runners_payload(config: &runners::RunnerConfig) -> Value {
    let items: Vec<Value> = config
        .runners
        .iter()
        .map(|runner| {
            json!({
                "id": runner.id,
                "label": runner.label,
                "platform": runner.platform.as_str(),
                "platform_label": runner.platform.label(),
                "path": runner.path,
                "args": runner.args,
                "builtin": runner.builtin,
                "enabled": runner.enabled,
                "description": runner.description,
                "available": runners::is_available(runner),
            })
        })
        .collect();
    json!({
        "path": runners::config_path().display().to_string(),
        "runners": items,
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
    crate::config::path("settings.json")
}

fn load_settings() -> PersistedSettings {
    for path in [settings_path(), crate::config::legacy_path("settings.json")] {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        if let Ok(settings) = serde_json::from_str(&text) {
            return settings;
        }
    }
    PersistedSettings::default()
}

fn persist_settings(state: &AppState) -> Result<()> {
    let settings = PersistedSettings {
        mute: *state.mute.lock().unwrap(),
        fullscreen: *state.fullscreen.lock().unwrap(),
    };
    crate::config::write_json_atomic(&settings_path(), &settings)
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
                    let game_id = games::parse_info(&path).ok().map(|info| {
                        eprintln!("ui: installed {} ({})", info.title, path.display());
                        info.id
                    });
                    rescan_games(&state);
                    if let Some(game_id) = game_id {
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

fn find_game(
    state: &AppState,
    id: Option<&str>,
    file: Option<&str>,
    platform: Option<library::Platform>,
) -> Option<library::GameInfo> {
    state
        .games
        .lock()
        .unwrap()
        .iter()
        .find(|game| {
            if let Some(id) = id {
                if game.id == id {
                    return true;
                }
            }
            if let Some(file) = file {
                if platform
                    .map(|value| value != game.platform)
                    .unwrap_or(false)
                {
                    return false;
                }
                return game
                    .path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .map(|name| name == file)
                    .unwrap_or(false);
            }
            false
        })
        .cloned()
}

fn launch_game(
    state: &Arc<AppState>,
    id: Option<&str>,
    file: Option<&str>,
    platform: Option<library::Platform>,
) -> Result<library::GameInfo> {
    let mut game = find_game(state, id, file, platform);
    if game.is_none() {
        rescan_games(state);
        game = find_game(state, id, file, platform);
    }
    let game = game.context("игра не найдена — обнови библиотеку")?;
    if game.unverified {
        bail!("игра помечена как unverified: формат файла не поддерживается");
    }
    let runner_config = state.runners.lock().unwrap().clone();
    let runner = runners::for_platform(&runner_config, game.platform)
        .with_context(|| format!("нет включённого раннера для {}", game.platform.label()))?;
    let fullscreen = *state.fullscreen.lock().unwrap();
    let mute = *state.mute.lock().unwrap();
    let mut command = runners::build_command(&runner, &game, state.scale, fullscreen, mute)?;
    {
        let mut running = state.running.lock().unwrap();
        if running.is_some() {
            bail!("игра уже запущена");
        }
        *running = Some(RunningGame {
            title: game.title.clone(),
            platform: game.platform,
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            *state.running.lock().unwrap() = None;
            return Err(error).with_context(|| {
                format!(
                    "не удалось запустить «{}» ({}) для {}. Проверь путь в Настройках → Раннеры / Платформы",
                    runner.label,
                    runner.platform.label(),
                    game.title
                )
            });
        }
    };
    eprintln!(
        "ui: launch {} [{}] via {}",
        game.path.display(),
        game.platform.label(),
        runner.label
    );
    let state = Arc::clone(state);
    thread::spawn(move || {
        match child.wait() {
            Ok(status) => eprintln!("ui: game finished ({status})"),
            Err(error) => eprintln!("ui: cannot wait for game: {error}"),
        }
        *state.running.lock().unwrap() = None;
    });
    Ok(game)
}

fn serve_cover(request: Request, state: &AppState, id: &str) -> Result<()> {
    serve_game_asset(request, state, id, false)
}

fn serve_background(request: Request, state: &AppState, id: &str) -> Result<()> {
    serve_game_asset(request, state, id, true)
}

fn serve_game_asset(request: Request, state: &AppState, id: &str, background: bool) -> Result<()> {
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
    let path = if background {
        background_source(&game)
    } else {
        cover_source(&game)
    };
    let Some(path) = path else {
        return respond_data(
            request,
            StatusCode(404),
            b"no art",
            "text/plain; charset=utf-8",
        );
    };
    match std::fs::read(&path) {
        Ok(data) => respond_data(request, StatusCode(200), &data, mime_for_path(&path)),
        Err(_) => respond_data(
            request,
            StatusCode(404),
            b"no art",
            "text/plain; charset=utf-8",
        ),
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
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
