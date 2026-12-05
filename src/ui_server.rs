use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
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
use crate::storage;
use crate::store::{self, DownloadMsg};
use crate::torrent::{self, DownloadControl};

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
    Downloading {
        received: u64,
        total: u64,
    },
    Paused {
        received: u64,
        total: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Installed {
        path: String,
        game_id: String,
    },
    Failed {
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

/// A live torrent download that can be paused and resumed without restarting
/// the session. The destination travels with the channel so the same folder is
/// reused when the download is resumed.
struct SourceControl {
    commands: Sender<DownloadControl>,
    path: PathBuf,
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
    source_controls: Mutex<HashMap<String, SourceControl>>,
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
    let mut initial_games = library::scan(dirs);
    mark_incomplete_from_sources(&mut initial_games, &sources_runtime);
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
        source_controls: Mutex::new(HashMap::new()),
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
    let mut fresh = library::scan(&state.dirs);
    {
        let sources = state.sources.lock().unwrap();
        mark_incomplete_from_sources(&mut fresh, &sources);
    }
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
        (Method::Get, "/api/catalog/search") => respond_json(
            request,
            StatusCode(200),
            catalog_search_payload(state, &url),
        ),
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
        (Method::Post, "/api/sources/cancel") => {
            #[derive(Deserialize)]
            struct CancelSource {
                id: String,
            }
            let values: CancelSource = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match pause_source_download(state, &values.id) {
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
                        "warning": if game.installer {
                            max_map_count_warning()
                        } else {
                            None
                        },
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
        (Method::Get, "/api/storage") => {
            let storage::StorageReport {
                items,
                total_bytes,
                roots,
                disk_total_bytes,
                disk_free_bytes,
            } = storage::scan(&state.dirs);
            respond_json(
                request,
                StatusCode(200),
                json!({
                    "ok": true,
                    "items": items,
                    "total_bytes": total_bytes,
                    "roots": roots,
                    "disk_total_bytes": disk_total_bytes,
                    "disk_free_bytes": disk_free_bytes,
                }),
            )
        }
        (Method::Post, "/api/storage/delete") => {
            #[derive(Deserialize)]
            struct DeleteRequest {
                id: String,
                #[serde(default)]
                delete_files: bool,
            }
            let values: DeleteRequest = match serde_json::from_str(&body) {
                Ok(values) => values,
                Err(error) => {
                    return respond_json(
                        request,
                        StatusCode(400),
                        json!({"ok": false, "error": format!("bad request: {error}")}),
                    )
                }
            };
            match storage::delete(&values.id, values.delete_files, &state.dirs) {
                Ok(result) => {
                    rescan_games(state);
                    respond_json(
                        request,
                        StatusCode(200),
                        json!({
                            "ok": true,
                            "deleted": result.deleted,
                            "files_deleted": result.files_deleted,
                            "removed_record": result.removed_record,
                            "freed_bytes": result.freed_bytes,
                        }),
                    )
                }
                Err(error) => respond_json(
                    request,
                    StatusCode(409),
                    json!({"ok": false, "error": error.to_string()}),
                ),
            }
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

/// Normalize a source/local title for matching, dropping release tags such as
/// `[Portable]`, `[RePack]` and punctuation.
fn normalized_title(value: &str) -> String {
    let mut text = value.to_lowercase().replace('ё', "е");
    while let (Some(start), Some(end)) = (text.find('['), text.find(']')) {
        if end < start {
            break;
        }
        text.replace_range(start..=end, " ");
    }
    for tag in [
        "portable",
        "re pack",
        "repack",
        "архив",
        "drm free",
        "fitgirl",
        "gog",
    ] {
        text = text.replace(tag, " ");
    }
    text.chars()
        .map(|character| {
            if character.is_alphanumeric() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_size_label(value: &str) -> Option<u64> {
    let value = value.trim().replace(',', ".");
    let split = value.find(|character: char| character.is_alphabetic())?;
    let (number, unit) = value.split_at(split);
    let number = number.trim().parse::<f64>().ok()?;
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    let unit = unit.trim().to_ascii_lowercase();
    let multiplier = match unit.as_str() {
        "tb" | "тб" => 1024u64.pow(4),
        "gb" | "гб" => 1024u64.pow(3),
        "mb" | "мб" => 1024u64.pow(2),
        "kb" | "кб" => 1024u64,
        "b" | "б" => 1,
        _ => return None,
    };
    Some((number * multiplier as f64) as u64)
}

/// Source downloads often unpack portable games directly into `games/pc`.
/// Compare those folders with the manifest size so a paused/incomplete torrent
/// is not offered as a playable game.

fn expected_for_title(expected: &HashMap<String, u64>, title: &str) -> Option<u64> {
    let key = normalized_title(title);
    if key.is_empty() {
        return None;
    }
    if let Some(bytes) = expected.get(&key) {
        return Some(*bytes);
    }
    let local_tokens: HashSet<&str> = key.split_whitespace().collect();
    let mut best: Option<u64> = None;
    for (candidate, bytes) in expected {
        let candidate_tokens: HashSet<&str> = candidate.split_whitespace().collect();
        let same_tokens = local_tokens == candidate_tokens;
        let contained =
            key.len() >= 4 && (candidate.contains(&key) || key.contains(candidate.as_str()));
        if same_tokens || contained {
            best = Some(best.map_or(*bytes, |current| current.min(*bytes)));
        }
    }
    best
}

fn mark_incomplete_from_sources(
    games: &mut [library::GameInfo],
    runtime: &sources::SourcesRuntime,
) {
    let mut expected: HashMap<String, u64> = HashMap::new();
    for source in &runtime.games {
        let Some(bytes) = parse_size_label(&source.file_size) else {
            continue;
        };
        let key = normalized_title(&source.title);
        if key.is_empty() {
            continue;
        }
        expected
            .entry(key)
            .and_modify(|current| *current = (*current).min(bytes))
            .or_insert(bytes);
    }
    if expected.is_empty() {
        return;
    }
    for game in games.iter_mut() {
        if game.platform != library::Platform::Pc || game.manual {
            continue;
        }
        let Some(_expected) = expected_for_title(&expected, &game.title) else {
            continue;
        };
        if download_marker_state(&game.root) != Some(true) {
            game.incomplete = true;
        }
    }
}

/// A game extracted from a download lives one or two levels below the folder
/// where Orbita writes `.orbita-torrent-complete` / `.orbita-source-complete`.
/// Walk up a few ancestors so nested games are not marked incomplete.
fn download_marker_state(root: &Path) -> Option<bool> {
    for dir in root.ancestors().take(4) {
        if dir.join(".orbita-incomplete").exists() {
            return Some(false);
        }
        if dir.join(".orbita-torrent-complete").exists()
            || dir.join(".orbita-source-complete").exists()
        {
            return Some(true);
        }
    }
    None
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

/// Normalize free-form search input: lower case, `ё` to `е`, and collapsed
/// whitespace. Latin and Cyrillic layouts are deliberately not transliterated.
fn search_normalize(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn search_tokens(query: &str) -> Vec<String> {
    search_normalize(query)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// A catalog entry considered by the server-side search. Store entries are
/// addressed by index, local and source games are borrowed while the request
/// holds the corresponding state locks.
#[derive(Clone, Copy)]
enum CatalogSearchItem<'a> {
    Store(usize),
    Local(&'a library::GameInfo),
    Remote(&'a sources::SourceGame),
}

impl CatalogSearchItem<'_> {
    fn title(&self) -> &str {
        match *self {
            Self::Store(index) => store::CATALOG[index].title,
            Self::Local(game) => &game.title,
            Self::Remote(game) => &game.title,
        }
    }

    fn platform(self) -> library::Platform {
        match self {
            Self::Store(_) => library::Platform::Nes,
            Self::Local(game) => game.platform,
            Self::Remote(game) => game.platform,
        }
    }

    fn unverified(self) -> bool {
        match self {
            Self::Store(_) => false,
            Self::Local(game) => game.unverified,
            Self::Remote(_) => false,
        }
    }

    fn haystack(self) -> String {
        match self {
            Self::Store(index) => {
                let game = &store::CATALOG[index];
                format!(
                    "{} {} {} {}",
                    game.title, game.author, game.genre, game.file
                )
            }
            Self::Local(game) => format!(
                "{} {} {} {} {}",
                game.title,
                game.path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(""),
                game.root
                    .file_name()
                    .and_then(|value| value.to_str())
                    .unwrap_or(""),
                game.serial.as_deref().unwrap_or(""),
                games::human_kb(game.size_kb)
            ),
            Self::Remote(game) => format!(
                "{} {} {} {}",
                game.title,
                game.source_name,
                game.file_size,
                game.upload_date.as_deref().unwrap_or("")
            ),
        }
    }

    fn search_rank(self, needle: &str, tokens: &[String]) -> Option<u8> {
        let title = search_normalize(self.title());
        let haystack = search_normalize(&self.haystack());
        if !tokens.iter().all(|token| haystack.contains(token.as_str())) {
            return None;
        }
        Some(if title == needle {
            0
        } else if title.starts_with(needle) {
            1
        } else if title.contains(needle) {
            2
        } else {
            3
        })
    }

    fn to_catalog_json(
        self,
        store_status: &[ItemStatus],
        downloads: &HashMap<String, SourceDownloadStatus>,
    ) -> Value {
        match self {
            Self::Store(index) => store_item_json(index, store_status.get(index)),
            Self::Local(game) => local_catalog_item_json(game),
            Self::Remote(game) => source_store_item_json(game, downloads.get(&game.id)),
        }
    }
}

/// Merge local, built-in store and source games for search. Deduplication by
/// title follows the catalog: local games win, then built-in store entries,
/// then source games. A source game with an active download always stays so
/// its progress is never hidden.
fn merged_catalog_search_items<'a>(
    local: &'a [library::GameInfo],
    remote: &'a [sources::SourceGame],
    downloads: &HashMap<String, SourceDownloadStatus>,
) -> Vec<CatalogSearchItem<'a>> {
    let mut seen_titles: HashSet<String> = HashSet::new();
    let mut items = Vec::with_capacity(local.len() + store::CATALOG.len() + remote.len());
    for game in local {
        seen_titles.insert(catalog_title_key(&game.title));
        items.push(CatalogSearchItem::Local(game));
    }
    for (index, game) in store::CATALOG.iter().enumerate() {
        if seen_titles.insert(catalog_title_key(game.title)) {
            items.push(CatalogSearchItem::Store(index));
        }
    }
    for game in remote {
        let key = catalog_title_key(&game.title);
        if downloads.contains_key(&game.id) || seen_titles.insert(key) {
            items.push(CatalogSearchItem::Remote(game));
        }
    }
    items
}

/// Filter, rank and page the merged search list. All query words must occur in
/// any order; title matches rank above matches in other fields.
fn search_catalog_items<'a>(
    items: &[CatalogSearchItem<'a>],
    query: &str,
    platform: Option<library::Platform>,
    offset: usize,
    limit: usize,
) -> (Vec<CatalogSearchItem<'a>>, usize) {
    let tokens = search_tokens(query);
    if tokens.is_empty() {
        return (Vec::new(), 0);
    }
    let needle = tokens.join(" ");
    let mut matches: Vec<(u8, CatalogSearchItem<'a>)> = items
        .iter()
        .copied()
        .filter(|item| {
            platform
                .map(|platform| item.platform() == platform)
                .unwrap_or(true)
        })
        .filter_map(|item| item.search_rank(&needle, &tokens).map(|rank| (rank, item)))
        .collect();
    let total = matches.len();
    matches.sort_by_cached_key(|(rank, item)| {
        (
            *rank,
            item.unverified(),
            item.title().to_lowercase(),
            item.platform().as_str(),
        )
    });
    let page = matches
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(_, item)| item)
        .collect();
    (page, total)
}

fn local_catalog_item_json(game: &library::GameInfo) -> Value {
    let mut value = game_json(game);
    value["author"] = json!("");
    value["genre"] = json!("Библиотека");
    value["description"] = json!("Локальная игра из библиотеки Orbita.");
    value["status"] = json!("installed");
    value["progress"] = json!(1.0);
    value["error"] = Value::Null;
    value["installed"] = json!(true);
    value["game_id"] = json!(game.id);
    value["source_name"] = Value::Null;
    value["library"] = json!(true);
    value
}

/// Server-side search across local, built-in store and enabled source games.
/// Returns catalog-shaped items so the UI can select a game without loading
/// every page.
fn catalog_search_payload(state: &AppState, url: &str) -> Value {
    let query = query_param(url, "q").unwrap_or_default();
    let query = query.trim();
    let filter = query_param(url, "platform")
        .as_deref()
        .and_then(library::Platform::parse);
    let limit = query_param(url, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(30)
        .clamp(1, 100);
    let offset = query_param(url, "offset")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);

    if query.is_empty() {
        return json!({
            "results": [],
            "total": 0,
            "query": "",
            "platform": filter.map(|platform| platform.as_str()).unwrap_or("all"),
            "limit": limit,
            "offset": 0,
        });
    }

    // Snapshot store statuses before taking the game/source locks: a download
    // worker may hold the store lock while it rescans the library.
    let store_status = state.store.lock().unwrap().status.clone();
    let local = state.games.lock().unwrap();
    let remote = state.sources.lock().unwrap();
    let downloads = state.source_downloads.lock().unwrap();
    let items = merged_catalog_search_items(&local, &remote.games, &downloads);
    let (page, total) = search_catalog_items(&items, query, filter, offset, limit);
    let results: Vec<Value> = page
        .iter()
        .map(|item| item.to_catalog_json(&store_status, &downloads))
        .collect();

    json!({
        "results": results,
        "total": total,
        "query": query,
        "platform": filter.map(|platform| platform.as_str()).unwrap_or("all"),
        "limit": limit,
        "offset": offset.min(total),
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
            .map(sources::is_supported_download_uri)
            .unwrap_or(false),
        "torrent": game
            .download_uri
            .as_deref()
            .map(sources::is_magnet_uri)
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
        "installer": game.installer,
        "incomplete": game.incomplete,
        "launch_flags": game.launch_flags,
        "proton_prefix": game.proton_prefix,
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
            .map(|(index, _)| store_item_json(index, runtime.status.get(index)))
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

fn store_item_json(index: usize, status: Option<&ItemStatus>) -> Value {
    let game = &store::CATALOG[index];
    let (status, progress, error, installed, cover, cover_http, game_id) = match status {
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
            .map(sources::is_supported_download_uri)
            .unwrap_or(false),
        "torrent": game
            .download_uri
            .as_deref()
            .map(sources::is_magnet_uri)
            .unwrap_or(false),
        "file_size": game.file_size,
        "upload_date": game.upload_date,
    });
    match download {
        Some(SourceDownloadStatus::Downloading { received, total }) => {
            value["status"] = json!("downloading");
            value["progress"] = json!((*received as f64 / (*total).max(1) as f64).clamp(0.0, 1.0));
        }
        Some(SourceDownloadStatus::Paused {
            received, total, ..
        }) => {
            value["status"] = json!("paused");
            value["progress"] = json!((*received as f64 / (*total).max(1) as f64).clamp(0.0, 1.0));
        }
        Some(SourceDownloadStatus::Installed { path, game_id }) => {
            let file_name = Path::new(path).file_name().and_then(|name| name.to_str());
            let installer = file_name
                .map(|name| name.to_ascii_lowercase().starts_with("setup"))
                .unwrap_or(false);
            value["status"] = json!("installed");
            value["installed"] = json!(true);
            value["progress"] = json!(1.0);
            value["game_id"] = json!(game_id);
            value["installer"] = json!(installer);
            value["file"] = file_name.map(|name| json!(name)).unwrap_or(Value::Null);
        }
        Some(SourceDownloadStatus::Failed { error, .. }) => {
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
        .context("у этой игры нет ссылки для скачивания")?;
    if !sources::is_supported_download_uri(&uri) {
        bail!(
            "встроенный загрузчик поддерживает magnet-ссылки и открытые \
             HTTPS-источники (GitHub / GitLab / Codeberg); эта ссылка пока \
             не поддерживается"
        );
    }
    let root = match game.platform {
        library::Platform::Pc => PathBuf::from("games/pc"),
        library::Platform::Ps4 => PathBuf::from("roms/ps4"),
        library::Platform::Nes => PathBuf::from("roms/nes"),
    };
    let mut resumed_destination = None;
    let mut initial_received = 0;
    let mut initial_total = 0;
    {
        // Lock order is always controls -> downloads to keep pause/resume and
        // start from racing each other.
        let mut controls = state.source_controls.lock().unwrap();
        let mut downloads = state.source_downloads.lock().unwrap();
        let existing = downloads.get(id).cloned();
        if let Some(status) = existing {
            match status {
                SourceDownloadStatus::Downloading { .. } => bail!("эта игра уже скачивается"),
                SourceDownloadStatus::Installed { .. } => bail!("эта игра уже скачана"),
                SourceDownloadStatus::Paused {
                    received,
                    total,
                    path,
                } => {
                    initial_received = received;
                    initial_total = total;
                    if let Some(control) = controls.get(id) {
                        if control.commands.send(DownloadControl::Resume).is_ok() {
                            downloads.insert(
                                id.to_string(),
                                SourceDownloadStatus::Downloading { received, total },
                            );
                            eprintln!("ui: source download resumed {id}");
                            return Ok(());
                        }
                    }
                    // No live session (for example after an app restart):
                    // start again, but reuse the old folder when possible.
                    resumed_destination = path
                        .map(PathBuf::from)
                        .filter(|candidate| candidate.is_dir());
                }
                SourceDownloadStatus::Failed { path, .. } => {
                    resumed_destination = path
                        .map(PathBuf::from)
                        .filter(|candidate| candidate.is_dir());
                }
            }
        }
        controls.remove(id);
        downloads.insert(
            id.to_string(),
            SourceDownloadStatus::Downloading {
                received: initial_received,
                total: initial_total,
            },
        );
    }
    let destination =
        resumed_destination.unwrap_or_else(|| unique_download_dir(&root, &game.title));
    let _ = std::fs::create_dir_all(&destination);
    let _ = std::fs::write(destination.join(".orbita-incomplete"), b"");
    let (commands, mut control_rx) = mpsc::channel();
    if sources::is_magnet_uri(&uri) {
        state.source_controls.lock().unwrap().insert(
            id.to_string(),
            SourceControl {
                commands,
                path: destination.clone(),
            },
        );
    }
    let state = Arc::clone(state);
    let id = id.to_string();
    thread::spawn(move || {
        let result = download_source_game(&state, &id, &game, &uri, &destination, &mut control_rx);
        state.source_controls.lock().unwrap().remove(&id);
        match result {
            Ok((launch, game_id)) => {
                let _ = std::fs::remove_file(destination.join(".orbita-incomplete"));
                let _ = std::fs::write(destination.join(".orbita-source-complete"), b"");
                rescan_games(&state);
                if game.platform == library::Platform::Nes {
                    enqueue_cover(&state, &game_id);
                }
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
                state.source_downloads.lock().unwrap().insert(
                    id,
                    SourceDownloadStatus::Failed {
                        error: format!("{error:#}"),
                        path: Some(destination.display().to_string()),
                    },
                );
            }
        }
    });
    Ok(())
}

/// Pause a running source download. The background thread keeps the librqbit
/// session and the partial files alive, so `start_source_download` can resume
/// it from the exact byte position.
fn pause_source_download(state: &Arc<AppState>, id: &str) -> Result<()> {
    let controls = state.source_controls.lock().unwrap();
    let mut downloads = state.source_downloads.lock().unwrap();
    let status = downloads.get(id).cloned().context("загрузка не найдена")?;
    let (received, total) = match status {
        SourceDownloadStatus::Downloading { received, total } => (received, total),
        SourceDownloadStatus::Paused { .. } => bail!("загрузка уже приостановлена"),
        SourceDownloadStatus::Installed { .. } => bail!("игра уже скачана"),
        SourceDownloadStatus::Failed { .. } => bail!("загрузка уже завершилась с ошибкой"),
    };
    let control = controls
        .get(id)
        .context("эта загрузка не поддерживает паузу")?;
    control
        .commands
        .send(DownloadControl::Pause)
        .context("торрент-загрузка уже завершилась")?;
    downloads.insert(
        id.to_string(),
        SourceDownloadStatus::Paused {
            received,
            total,
            path: Some(control.path.display().to_string()),
        },
    );
    eprintln!("ui: source download paused {id} at {received}/{total} bytes");
    Ok(())
}

fn download_source_game(
    state: &Arc<AppState>,
    id: &str,
    game: &sources::SourceGame,
    uri: &str,
    destination: &Path,
    control: &mut Receiver<DownloadControl>,
) -> Result<(PathBuf, String)> {
    if sources::is_magnet_uri(uri) {
        let marker = destination.join(".orbita-torrent-complete");
        let mut files = Vec::new();
        collect_files(destination, 0, &mut files);
        if marker.is_file() && !files.is_empty() {
            eprintln!(
                "ui: torrent already downloaded, retrying import from {}",
                destination.display()
            );
        } else {
            download_torrent_source(state, id, uri, destination, control)?;
            let _ = std::fs::write(&marker, uri.as_bytes());
        }
    } else {
        download_http_source(state, id, game, uri, destination)?;
    }
    finalize_source_download(game, destination)
}

fn download_http_source(
    state: &Arc<AppState>,
    id: &str,
    game: &sources::SourceGame,
    uri: &str,
    destination: &Path,
) -> Result<()> {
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
    std::fs::create_dir_all(destination)
        .with_context(|| format!("cannot create {}", destination.display()))?;
    let filename = url::Url::parse(uri)
        .ok()
        .and_then(|url| {
            url.path_segments()
                .and_then(|segments| segments.last())
                .map(str::to_string)
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("{}.bin", sanitize_component(&game.title)));
    let target = destination.join(sanitize_component(&filename));
    let temp = destination.join(".orbita-download.part");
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
    if received == 0 {
        let _ = std::fs::remove_file(&temp);
        bail!("сервер вернул пустой файл");
    }
    std::fs::rename(&temp, &target)
        .with_context(|| format!("cannot write {}", target.display()))?;
    state.source_downloads.lock().unwrap().insert(
        id.to_string(),
        SourceDownloadStatus::Downloading {
            received,
            total: total.max(received),
        },
    );
    eprintln!("ui: downloaded {} bytes to {}", received, target.display());
    Ok(())
}

fn download_torrent_source(
    state: &Arc<AppState>,
    id: &str,
    uri: &str,
    destination: &Path,
    control: &mut Receiver<DownloadControl>,
) -> Result<()> {
    torrent::download(uri, destination, control, |received, total| {
        let mut downloads = state.source_downloads.lock().unwrap();
        let paused_path = match downloads.get(id) {
            Some(SourceDownloadStatus::Installed { .. }) => return,
            // The pause command was accepted but the torrent loop is still
            // reporting the final byte count; keep the paused status.
            Some(SourceDownloadStatus::Paused { path, .. }) => Some(path.clone()),
            _ => None,
        };
        if let Some(path) = paused_path {
            downloads.insert(
                id.to_string(),
                SourceDownloadStatus::Paused {
                    received,
                    total,
                    path,
                },
            );
        } else {
            downloads.insert(
                id.to_string(),
                SourceDownloadStatus::Downloading { received, total },
            );
        }
    })
}

fn finalize_source_download(
    game: &sources::SourceGame,
    destination: &Path,
) -> Result<(PathBuf, String)> {
    match game.platform {
        library::Platform::Pc => {
            for _ in 0..3 {
                prepare_pc_download(destination);
                if let Some(exe) = find_portable_game_exe(destination) {
                    let launch = library::pc_launch_path(destination).unwrap_or(exe);
                    let game_id = library::id_for(&launch);
                    return Ok((launch, game_id));
                }
                // A setup.exe means this is an installer, not a portable
                // folder. Do not hide it behind a generated start.sh.
                if library::find_repack_setup(destination).is_none() {
                    if let Ok(launcher) = ensure_pc_launcher(destination) {
                        let launch = library::pc_launch_path(destination).unwrap_or(launcher);
                        let game_id = library::id_for(&launch);
                        return Ok((launch, game_id));
                    }
                }
                if !extract_one_archive(destination)? {
                    break;
                }
            }
            prepare_pc_download(destination);
            if find_file_with_extension(destination, "iso").is_some() {
                bail!(
                    "в загрузке лежит ISO-образ; встроенный запуск образов пока \
                     не поддерживается — нужна папка с исполняемым файлом"
                );
            }
            if let Some(setup) = library::find_repack_setup(destination) {
                if try_extract_inno_setup(&setup, destination) {
                    prepare_pc_download(destination);
                    if let Ok(launcher) = ensure_pc_launcher(destination) {
                        let launch = library::pc_launch_path(destination).unwrap_or(launcher);
                        let _ = std::fs::remove_file(&setup);
                        let game_id = library::id_for(&launch);
                        return Ok((launch, game_id));
                    }
                }
                eprintln!(
                    "ui: downloaded repack installer {}; it can be installed from the library",
                    setup.display()
                );
                let game_id = library::id_for(&setup);
                return Ok((setup, game_id));
            }
            let launcher = ensure_pc_launcher(destination).context(
                "в загрузке не найден исполняемый файл игры. Если это репак или \
                 установщик (setup.exe), установи игру и добавь установленный \
                 .exe через «Настройки → Добавить игру»; если это архив — \
                 проверь, что установлены unzip / 7z / unrar",
            )?;
            let launch = library::pc_launch_path(destination).unwrap_or(launcher);
            let game_id = library::id_for(&launch);
            Ok((launch, game_id))
        }
        library::Platform::Ps4 => {
            for _ in 0..3 {
                if let Some(eboot) = find_named_file(destination, "eboot.bin") {
                    let game_id = library::id_for(&eboot);
                    return Ok((eboot, game_id));
                }
                if !extract_one_archive(destination)? {
                    break;
                }
            }
            if find_file_with_extension(destination, "pkg").is_some() {
                bail!(
                    "PS4 .pkg пока не поддерживается — нужен архив или папка \
                     с eboot.bin"
                );
            }
            bail!("в загрузке не найден eboot.bin")
        }
        library::Platform::Nes => {
            for _ in 0..3 {
                if let Some(rom) = find_file_with_extension(destination, "nes") {
                    let mapper =
                        store::rom_mapper(&rom).context("скачанный .nes не является iNES ROM")?;
                    if mapper > 3 {
                        eprintln!(
                            "ui: warning: {} uses mapper {mapper}, it will be marked unverified",
                            rom.display()
                        );
                    }
                    let game_id = library::id_for(&rom);
                    return Ok((rom, game_id));
                }
                if !extract_one_archive(destination)? {
                    break;
                }
            }
            bail!("в загрузке не найден .nes ROM")
        }
    }
}

#[derive(Clone, Copy)]
enum ArchiveKind {
    Zip,
    SevenZip,
    Rar,
    SelfExtracting,
    Tar(&'static [&'static str]),
}

fn archive_kind(path: &Path) -> Option<ArchiveKind> {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.ends_with(".zip") {
        Some(ArchiveKind::Zip)
    } else if name.ends_with(".7z") {
        Some(ArchiveKind::SevenZip)
    } else if name.ends_with(".rar") {
        Some(ArchiveKind::Rar)
    } else if name.ends_with(".exe") && library::is_self_extracting_exe(path) {
        Some(ArchiveKind::SelfExtracting)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(ArchiveKind::Tar(&["-xzf"]))
    } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        Some(ArchiveKind::Tar(&["-xJf"]))
    } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
        Some(ArchiveKind::Tar(&["-xjf"]))
    } else if name.ends_with(".tar") {
        Some(ArchiveKind::Tar(&["-xf"]))
    } else {
        None
    }
}

/// Extract the largest archive that is still present in the download folder.
/// Returns `false` when there is nothing left to unpack.
fn extract_one_archive(destination: &Path) -> Result<bool> {
    let mut files = Vec::new();
    collect_files(destination, 0, &mut files);
    let mut archives: Vec<(u64, PathBuf)> = files
        .into_iter()
        .filter(|path| archive_kind(path).is_some())
        .map(|path| {
            let size = std::fs::metadata(&path)
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            (size, path)
        })
        .collect();
    archives.sort_by(|left, right| right.0.cmp(&left.0));
    for (_, archive) in archives {
        let Some(kind) = archive_kind(&archive) else {
            continue;
        };
        let result = match kind {
            ArchiveKind::Zip => run_extract("unzip", &["-q", "-o"], &archive, destination),
            ArchiveKind::SevenZip => run_7z(&archive, destination),
            ArchiveKind::Rar => run_unrar(&archive, destination),
            ArchiveKind::SelfExtracting => run_sfx(&archive, destination),
            ArchiveKind::Tar(flags) => run_tar(flags, &archive, destination),
        };
        match result {
            Ok(()) => {
                eprintln!("ui: extracted {}", archive.display());
                let _ = std::fs::remove_file(&archive);
                return Ok(true);
            }
            Err(error) => {
                eprintln!("ui: cannot extract {}: {error:#}", archive.display());
            }
        }
    }
    Ok(false)
}

fn find_file_with_extension(root: &Path, extension: &str) -> Option<PathBuf> {
    let mut files = Vec::new();
    collect_files(root, 0, &mut files);
    files
        .into_iter()
        .filter(|path| {
            path.extension()
                .map(|value| value.eq_ignore_ascii_case(extension))
                .unwrap_or(false)
        })
        .max_by_key(|path| {
            std::fs::metadata(path)
                .map(|metadata| metadata.len())
                .unwrap_or(0)
        })
}

/// Torrents do not preserve the Unix executable bit. Make native binaries and
/// launch scripts runnable before `ensure_pc_launcher` looks for them.
fn prepare_pc_download(root: &Path) {
    let mut files = Vec::new();
    collect_files(root, 0, &mut files);
    for path in files {
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.ends_with(".so") || name.ends_with(".dll") {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let launchable = matches!(extension.as_str(), "sh" | "appimage" | "exe")
            || name == "apprun"
            || is_elf_binary(&path);
        if launchable {
            let _ = make_executable(&path);
        }
    }
}

fn is_elf_binary(path: &Path) -> bool {
    let mut header = [0u8; 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map(|_| &header == b"\x7fELF")
        .unwrap_or(false)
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

/// WinRAR/7-Zip SFX files are archives with a PE stub. bsdtar (libarchive)
/// reads both formats and is available on most Linux systems; unrar and 7z
/// are kept as fallbacks.
fn run_sfx(archive: &Path, destination: &Path) -> Result<()> {
    let mut errors = Vec::new();

    let mut bsdtar = Command::new("bsdtar");
    bsdtar.arg("-xf").arg(archive).arg("-C").arg(destination);
    match run_extract_command(bsdtar, "bsdtar") {
        Ok(()) => return Ok(()),
        Err(error) => errors.push(format!("{error:#}")),
    }

    let mut unrar = Command::new("unrar");
    unrar.arg("x").arg("-o+").arg(archive).arg(destination);
    match run_extract_command(unrar, "unrar") {
        Ok(()) => return Ok(()),
        Err(error) => errors.push(format!("{error:#}")),
    }

    for tool in ["7z", "7za"] {
        let mut command = Command::new(tool);
        command
            .arg("x")
            .arg("-y")
            .arg(format!("-o{}", destination.display()))
            .arg(archive);
        match run_extract_command(command, tool) {
            Ok(()) => return Ok(()),
            Err(error) => errors.push(format!("{error:#}")),
        }
    }

    bail!(
        "не удалось распаковать SFX {}: {}",
        archive.display(),
        errors.join("; ")
    )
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

fn find_portable_game_exe(root: &Path) -> Option<PathBuf> {
    let binary = find_pc_binary(root)?;
    let is_exe = binary
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("exe"))
        .unwrap_or(false);
    let size = std::fs::metadata(&binary)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    (is_exe && size > 15 * 1024 * 1024).then_some(binary)
}

/// GOG/Inno offline installers are plain Inno Setup archives. When
/// `innoextract` is installed we can unpack them without Wine; if the archive
/// uses FreeArc external volumes or an unknown format, `--list`/extract fails
/// and the caller falls back to the Wine installer path.
fn try_extract_inno_setup(setup: &Path, destination: &Path) -> bool {
    let available = Command::new("innoextract")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !available {
        return false;
    }
    let list = Command::new("innoextract")
        .arg("--list")
        .arg(setup)
        .output();
    let Ok(list) = list else {
        return false;
    };
    if !list.status.success() {
        return false;
    }
    let extract = Command::new("innoextract")
        .arg("-e")
        .arg("-d")
        .arg(destination)
        .arg(setup)
        .output();
    match extract {
        Ok(output) if output.status.success() => {
            eprintln!("ui: extracted native Inno Setup {}", setup.display());
            true
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!(
                "ui: innoextract failed for {}: {}",
                setup.display(),
                stderr.trim()
            );
            false
        }
        Err(error) => {
            eprintln!("ui: cannot run innoextract: {error}");
            false
        }
    }
}

fn ensure_pc_launcher(destination: &Path) -> Result<PathBuf> {
    let direct = destination.join("start.sh");
    if direct.is_file() && !library::is_installer_script(&direct) {
        let _ = make_executable(&direct);
        return Ok(direct);
    }
    let binary =
        find_pc_binary(destination).context("в архиве не найден исполняемый файл для PC")?;
    let _ = make_executable(&binary);
    // Windows executables are passed straight to the Proton/umu runner. A
    // generated start.sh would hide the real .exe from the library scanner and
    // the runner would try to execute the shell script as a Windows binary.
    if binary
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("exe"))
        .unwrap_or(false)
    {
        return Ok(binary);
    }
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
                || library::is_installer_name(&name)
                || library::is_installer_script(path)
                || library::is_self_extracting_exe(path)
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
            match extension.as_str() {
                "appimage" => score += 30,
                "exe" => score += 25,
                "sh" => score += 10,
                _ => {}
            }
            if name == "apprun" {
                score += 20;
            }
            if is_executable(path) {
                score += 5;
            }
            let path_lower = path.to_string_lossy().to_lowercase();
            if path_lower.contains("/binaries/win64/") || path_lower.contains("\\binaries\\win64\\")
            {
                score += 40;
            }
            if name.ends_with("win64-shipping") {
                score += 40;
            }
            let size = std::fs::metadata(path)
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            score + (size / (16 * 1024 * 1024)).min(20) as i32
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

fn max_map_count_warning() -> Option<String> {
    let value = std::fs::read_to_string("/proc/sys/vm/max_map_count").ok()?;
    let count = value.trim().parse::<u64>().ok()?;
    if count >= 1_048_576 {
        return None;
    }
    Some(format!(
        "vm.max_map_count = {count}, меньше 1048576: тяжёлые репаки могут          упасть при распаковке. Увеличь лимит: sudo sysctl -w          vm.max_map_count=1048576"
    ))
}

fn find_game(
    state: &AppState,
    id: Option<&str>,
    file: Option<&str>,
    platform: Option<library::Platform>,
) -> Option<library::GameInfo> {
    let games = state.games.lock().unwrap();
    if let Some(id) = id {
        if let Some(game) = games.iter().find(|game| game.id == id) {
            return Some(game.clone());
        }
    }
    let Some(file) = file else {
        return None;
    };
    let matches: Vec<&library::GameInfo> = games
        .iter()
        .filter(|game| {
            !platform
                .map(|value| value != game.platform)
                .unwrap_or(false)
                && game
                    .path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .map(|name| name == file)
                    .unwrap_or(false)
        })
        .collect();
    // Multiple repacks/installers share the file name `setup.exe`. Falling
    // back to the first one would launch the wrong game.
    (matches.len() == 1).then(|| matches[0].clone())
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
    if game.incomplete {
        bail!(
            "загрузка не завершена: дождись окончания скачивания или продолжи её \
             в каталоге"
        );
    }
    let runner_config = state.runners.lock().unwrap().clone();
    let runner = runners::for_platform(&runner_config, game.platform)
        .with_context(|| format!("нет включённого раннера для {}", game.platform.label()))?;
    let fullscreen = *state.fullscreen.lock().unwrap();
    let mute = *state.mute.lock().unwrap();
    let mut command = runners::build_command(&runner, &game, state.scale, fullscreen, mute)?;
    if game.installer {
        let games_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("games/pc");
        command.env("ORBITA_GAMES_DIR", games_dir);
    }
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

#[cfg(test)]
mod catalog_search_tests {
    use super::*;
    use std::collections::HashMap;

    fn local_game(
        id: &str,
        title: &str,
        platform: library::Platform,
        file: &str,
    ) -> library::GameInfo {
        library::GameInfo {
            id: id.into(),
            title: title.into(),
            platform,
            path: PathBuf::from(format!("/tmp/{file}")),
            root: PathBuf::from("/tmp/games"),
            cover: None,
            background: None,
            size_kb: 1024,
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
            incomplete: false,
            launch_flags: Vec::new(),
            proton_prefix: None,
        }
    }

    fn remote_game(
        id: &str,
        title: &str,
        platform: library::Platform,
        uri: Option<&str>,
    ) -> sources::SourceGame {
        sources::SourceGame {
            id: id.into(),
            source_id: "source-test".into(),
            source_name: "Test Source".into(),
            title: title.into(),
            platform,
            magnet: uri
                .filter(|uri| uri.starts_with("magnet:"))
                .map(str::to_string),
            download_uri: uri.map(str::to_string),
            file_size: "1 GB".into(),
            upload_date: None,
        }
    }

    #[test]
    fn normalization_handles_case_yo_and_spaces() {
        assert_eq!(search_normalize("  ЁЛКА   На  Луне "), "елка на луне");
        assert_eq!(
            search_tokens("  ЁЛКА   на луне "),
            vec!["елка", "на", "луне"]
        );

        let local = vec![local_game(
            "yo",
            "Ёлка: Зимняя Сказка",
            library::Platform::Nes,
            "elka.nes",
        )];
        let items = merged_catalog_search_items(&local, &[], &HashMap::new());
        let (page, total) = search_catalog_items(&items, "  ёЛКА   сказка ", None, 0, 20);
        assert_eq!(total, 1);
        assert_eq!(page[0].title(), "Ёлка: Зимняя Сказка");
    }

    #[test]
    fn matcher_requires_all_words_in_any_order() {
        let local = vec![local_game(
            "contra",
            "Battletoads & Contra",
            library::Platform::Nes,
            "contra.nes",
        )];
        let items = merged_catalog_search_items(&local, &[], &HashMap::new());
        let (page, total) = search_catalog_items(&items, "contra BATTLEtoads", None, 0, 20);
        assert_eq!(total, 1);
        assert_eq!(page[0].title(), "Battletoads & Contra");
        let (_, total) = search_catalog_items(&items, "contra missing", None, 0, 20);
        assert_eq!(total, 0);
    }

    #[test]
    fn finds_game_from_the_middle_of_a_large_manifest() {
        let mut remote: Vec<sources::SourceGame> = (0..2000)
            .map(|index| {
                remote_game(
                    &format!("bulk-{index}"),
                    &format!("Bulk Game {index:04}"),
                    library::Platform::Pc,
                    None,
                )
            })
            .collect();
        remote[1234] = remote_game(
            "needle",
            "Needle in a Haystack",
            library::Platform::Pc,
            Some("magnet:?xt=urn:btih:needle"),
        );
        let items = merged_catalog_search_items(&[], &remote, &HashMap::new());
        let (page, total) = search_catalog_items(&items, "haystack needle", None, 0, 30);
        assert_eq!(total, 1);
        assert_eq!(page[0].title(), "Needle in a Haystack");
    }

    #[test]
    fn local_and_source_titles_are_deduplicated() {
        let local = vec![local_game(
            "local-factorio",
            "Factorio",
            library::Platform::Pc,
            "Factorio/start.sh",
        )];
        let remote = vec![
            remote_game(
                "src-factorio",
                "factorio",
                library::Platform::Pc,
                Some("magnet:?xt=urn:btih:factorio"),
            ),
            remote_game(
                "src-satisfactory",
                "Satisfactory",
                library::Platform::Pc,
                Some("magnet:?xt=urn:btih:satisfactory"),
            ),
        ];
        let items = merged_catalog_search_items(&local, &remote, &HashMap::new());
        assert_eq!(
            items
                .iter()
                .filter(|item| search_normalize(item.title()) == "factorio")
                .count(),
            1
        );
        let (page, total) = search_catalog_items(&items, "factorio", None, 0, 20);
        assert_eq!(total, 1);
        let json = page[0].to_catalog_json(&[], &HashMap::new());
        assert_eq!(json["id"], "local-factorio");
        assert_eq!(json["remote"], false);
        assert_eq!(json["status"], "installed");
        assert_eq!(json["game_id"], "local-factorio");
    }

    #[test]
    fn builtin_store_wins_over_a_source_with_the_same_title() {
        let remote = vec![remote_game(
            "src-nova",
            "Nova The Squirrel",
            library::Platform::Nes,
            Some("magnet:?xt=urn:btih:nova"),
        )];
        let items = merged_catalog_search_items(&[], &remote, &HashMap::new());
        let (page, total) = search_catalog_items(&items, "nova squirrel", None, 0, 20);
        assert_eq!(total, 1);
        let json = page[0].to_catalog_json(&[], &HashMap::new());
        assert_eq!(json["id"], "nova");
        assert_eq!(json["remote"], false);
    }

    #[test]
    fn platform_filter_and_pagination_work() {
        let remote: Vec<sources::SourceGame> = (0..10)
            .map(|index| {
                remote_game(
                    &format!("match-{index}"),
                    &format!("Match Game {index:02}"),
                    if index < 6 {
                        library::Platform::Nes
                    } else {
                        library::Platform::Ps4
                    },
                    None,
                )
            })
            .collect();
        let items = merged_catalog_search_items(&[], &remote, &HashMap::new());
        let (all, total) = search_catalog_items(&items, "match game", None, 0, 100);
        assert_eq!(total, 10);
        assert_eq!(all.len(), 10);

        let (page, total) =
            search_catalog_items(&items, "match game", Some(library::Platform::Nes), 4, 2);
        assert_eq!(total, 6);
        assert_eq!(page.len(), 2);
        assert_eq!(page[0].title(), "Match Game 04");
        assert_eq!(page[1].title(), "Match Game 05");

        let (ps4, total) =
            search_catalog_items(&items, "match game", Some(library::Platform::Ps4), 0, 10);
        assert_eq!(total, 4);
        assert!(ps4
            .iter()
            .all(|item| item.platform() == library::Platform::Ps4));
    }

    #[test]
    fn result_json_keeps_source_fields() {
        let remote = vec![remote_game(
            "src-1",
            "Torrent Game",
            library::Platform::Pc,
            Some("magnet:?xt=urn:btih:abc"),
        )];
        let items = merged_catalog_search_items(&[], &remote, &HashMap::new());
        let (page, total) = search_catalog_items(&items, "torrent", None, 0, 20);
        assert_eq!(total, 1);
        let json = page[0].to_catalog_json(&[], &HashMap::new());
        assert_eq!(json["id"], "src-1");
        assert_eq!(json["remote"], true);
        assert_eq!(json["source_name"], "Test Source");
        assert_eq!(json["downloadable"], true);
        assert_eq!(json["torrent"], true);
        assert_eq!(json["status"], "remote");
    }

    #[test]
    fn local_search_uses_file_and_serial() {
        let mut game = local_game(
            "mystery",
            "Mystery Title",
            library::Platform::Nes,
            "secret-file.nes",
        );
        game.serial = Some("ABC-123".into());
        let local = vec![game];
        let items = merged_catalog_search_items(&local, &[], &HashMap::new());
        let (_, by_file) = search_catalog_items(&items, "secret-file", None, 0, 20);
        assert_eq!(by_file, 1);
        let (_, by_serial) = search_catalog_items(&items, "abc-123", None, 0, 20);
        assert_eq!(by_serial, 1);
    }
}

#[cfg(test)]
mod download_finalize_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_source(platform: library::Platform) -> sources::SourceGame {
        sources::SourceGame {
            id: "src-test".into(),
            source_id: "source-test".into(),
            source_name: "Test".into(),
            title: "Test Game".into(),
            platform,
            magnet: None,
            download_uri: None,
            file_size: String::new(),
            upload_date: None,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("orbita-ui-{name}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn paused_download_status_serializes() {
        let value = serde_json::to_value(SourceDownloadStatus::Paused {
            received: 512,
            total: 2048,
            path: Some("/tmp/game".into()),
        })
        .unwrap();
        assert_eq!(value["status"], "paused");
        assert_eq!(value["received"], 512);
        assert_eq!(value["total"], 2048);
        assert_eq!(value["path"], "/tmp/game");
    }

    #[test]
    fn paused_source_item_keeps_progress() {
        let game = test_source(library::Platform::Pc);
        let status = SourceDownloadStatus::Paused {
            received: 512,
            total: 2048,
            path: Some("/tmp/game".into()),
        };
        let value = source_store_item_json(&game, Some(&status));
        assert_eq!(value["status"], "paused");
        let progress = value["progress"].as_f64().unwrap();
        assert!((progress - 0.25).abs() < f64::EPSILON);
        assert_eq!(value["installed"], false);
    }

    #[test]
    fn pc_download_is_detected() {
        let dir = temp_dir("pc");
        std::fs::write(dir.join("start.sh"), "#!/bin/sh\n").unwrap();
        let (launch, _) =
            finalize_source_download(&test_source(library::Platform::Pc), &dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "start.sh");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pc_download_uses_the_scanned_launcher() {
        let dir = temp_dir("pc-appimage");
        std::fs::write(dir.join("start.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(dir.join("game.AppImage"), b"\x7fELF").unwrap();
        let (launch, _) =
            finalize_source_download(&test_source(library::Platform::Pc), &dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "game.AppImage");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pc_repack_is_detected_as_an_installer() {
        let dir = temp_dir("pc-repack");
        std::fs::write(dir.join("setup.exe"), b"MZ").unwrap();
        std::fs::write(dir.join("fg-01.bin"), b"data").unwrap();
        let (launch, game_id) =
            finalize_source_download(&test_source(library::Platform::Pc), &dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "setup.exe");
        assert_eq!(game_id, library::id_for(&launch));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ps4_download_is_detected() {
        let dir = temp_dir("ps4");
        std::fs::write(dir.join("eboot.bin"), b"fake").unwrap();
        let (launch, _) =
            finalize_source_download(&test_source(library::Platform::Ps4), &dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "eboot.bin");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nes_download_is_detected() {
        let dir = temp_dir("nes");
        let mut rom = vec![0u8; 16 + 16384];
        rom[0..4].copy_from_slice(b"NES\x1a");
        rom[4] = 1;
        std::fs::write(dir.join("game.nes"), rom).unwrap();
        let (launch, _) =
            finalize_source_download(&test_source(library::Platform::Nes), &dir).unwrap();
        assert_eq!(launch.file_name().unwrap(), "game.nes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn torrent_binaries_get_the_executable_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("exec");
        let binary = dir.join("game");
        std::fs::write(&binary, b"\x7fELF\x02\x01\x01\x00").unwrap();
        prepare_pc_download(&dir);
        let mode = std::fs::metadata(&binary).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_labels_are_parsed() {
        assert_eq!(parse_size_label("405 MB"), Some(405 * 1024 * 1024));
        assert_eq!(
            parse_size_label("1.5 GB"),
            Some((1.5 * 1024.0 * 1024.0 * 1024.0) as u64)
        );
        assert_eq!(parse_size_label("512KB"), Some(512 * 1024));
        assert_eq!(parse_size_label("—"), None);
    }

    #[test]
    fn release_tags_are_normalized() {
        assert_eq!(
            normalized_title("Anomaly Agent [Portable]"),
            "anomaly agent"
        );
        assert_eq!(
            normalized_title("Adorable Adventures [RePack]"),
            "adorable adventures"
        );
        assert_eq!(normalized_title("ANIMAL WELL"), "animal well");
        assert_eq!(normalized_title("Ёлка [Архив]"), "елка");
    }

    #[test]
    fn source_titles_match_short_folder_titles() {
        let mut expected = std::collections::HashMap::new();
        expected.insert("adorable adventures".to_string(), 4u64);
        expected.insert("112 operator".to_string(), 3u64);
        expected.insert("animal well".to_string(), 2u64);
        assert_eq!(expected_for_title(&expected, "Adorable"), Some(4));
        assert_eq!(expected_for_title(&expected, "Operator 112"), Some(3));
        assert_eq!(expected_for_title(&expected, "Animal Well"), Some(2));
    }

    #[test]
    fn incomplete_portable_folder_is_detected() {
        let dir = temp_dir("incomplete");
        let launch = dir.join("start.sh");
        std::fs::write(&launch, b"x").unwrap();
        let mut games = vec![library::GameInfo {
            id: "test".into(),
            title: "Thing".into(),
            platform: library::Platform::Pc,
            path: launch,
            root: dir.clone(),
            cover: None,
            background: None,
            size_kb: 1,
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
            incomplete: false,
            launch_flags: Vec::new(),
            proton_prefix: None,
        }];
        let runtime = sources::SourcesRuntime {
            config: sources::SourcesConfig::default(),
            games: vec![sources::SourceGame {
                id: "src".into(),
                source_id: "source".into(),
                source_name: "Source".into(),
                title: "Thing [Portable]".into(),
                platform: library::Platform::Pc,
                magnet: None,
                download_uri: None,
                file_size: "1 MB".into(),
                upload_date: None,
            }],
        };
        mark_incomplete_from_sources(&mut games, &runtime);
        assert!(games[0].incomplete);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_game_inherits_parent_download_markers() {
        let dir = temp_dir("nested-marker");
        let nested = dir.join("Game_v1");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("Game.exe"), b"x").unwrap();
        std::fs::write(dir.join(".orbita-torrent-complete"), b"done").unwrap();
        assert_eq!(download_marker_state(&nested), Some(true));
        std::fs::write(dir.join(".orbita-incomplete"), b"").unwrap();
        assert_eq!(download_marker_state(&nested), Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
