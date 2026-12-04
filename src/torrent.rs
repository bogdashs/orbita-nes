//! Embedded BitTorrent downloads for magnet links.
//!
//! Orbita uses librqbit so a magnet from a Hydra source can be downloaded
//! without an external torrent client. The downloader joins DHT, asks the
//! trackers from the magnet (plus a few public ones) for peers, waits for the
//! metadata exchange and then downloads every file into the destination
//! folder. Seeding is stopped as soon as the payload is complete.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use librqbit::{
    AddTorrent, AddTorrentOptions, DhtSessionConfig, Session, SessionOptions, TorrentStatsState,
};

/// How long to wait for magnet metadata before giving up.
const METADATA_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// A healthy torrent may be slow, but it should not be completely idle for
/// half an hour. This catches dead magnets without limiting large downloads.
const STALL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Extra public trackers improve discovery when a Hydra manifest only ships a
/// bare `xt=urn:btih:` hash. Duplicates are harmless.
const EXTRA_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://explodie.org:6969/announce",
    "udp://exodus.desync.com:6969/announce",
];

pub fn is_magnet(uri: &str) -> bool {
    uri.trim_start()
        .get(..7)
        .map(|prefix| prefix.eq_ignore_ascii_case("magnet:"))
        .unwrap_or(false)
}

/// Commands accepted by the torrent download loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadControl {
    Pause,
    Resume,
}

/// Download a magnet link into `destination`.
///
/// `progress` is called with `(received, total)` bytes while the torrent is
/// running; `total` is 0 until the metadata is known. The function is
/// synchronous and is expected to run on a background thread. `control`
/// allows the caller to pause and resume the running torrent without dropping
/// the session, so already downloaded pieces stay available.
pub fn download<F>(
    magnet: &str,
    destination: &Path,
    control: &mut Receiver<DownloadControl>,
    mut progress: F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    if !is_magnet(magnet) {
        bail!("это не magnet-ссылка");
    }
    std::fs::create_dir_all(destination)
        .with_context(|| format!("cannot create {}", destination.display()))?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("orbita-torrent")
        .enable_all()
        .build()
        .context("не удалось запустить торрент-движок")?;

    runtime.block_on(download_async(magnet, destination, control, &mut progress))
}

async fn download_async<F>(
    magnet: &str,
    destination: &Path,
    control: &mut Receiver<DownloadControl>,
    progress: &mut F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    let session = Session::new_with_opts(
        destination.to_path_buf(),
        SessionOptions {
            // Do not share a persisted DHT port/routing table between
            // concurrent magnet downloads: every job is independent and a
            // stored port could already be taken by another Orbita download.
            dht: Some(DhtSessionConfig {
                persistence: None,
                ..Default::default()
            }),
            ..Default::default()
        },
    )
    .await
    .context("не удалось создать торрент-сессию")?;
    let result = download_torrent(&session, magnet, destination, control, progress).await;
    session.stop().await;
    result
}

async fn download_torrent<F>(
    session: &std::sync::Arc<Session>,
    magnet: &str,
    destination: &Path,
    control: &mut Receiver<DownloadControl>,
    progress: &mut F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    let magnet = with_extra_trackers(magnet);
    let options = AddTorrentOptions {
        output_folder: Some(destination.to_string_lossy().to_string()),
        overwrite: true,
        ..Default::default()
    };
    let response = session
        .add_torrent(AddTorrent::from_url(&magnet), Some(options))
        .await
        .context("не удалось добавить magnet-ссылку")?;
    let handle = response
        .into_handle()
        .context("торрент-клиент не принял magnet-ссылку")?;

    eprintln!(
        "torrent: {} ({:?}) -> {}",
        handle.name().unwrap_or_else(|| "magnet".to_string()),
        handle.info_hash(),
        destination.display()
    );

    let started = Instant::now();
    let mut metadata_seen = false;
    let mut last_change = Instant::now();
    let mut last_bytes = 0u64;
    let mut last_report = Instant::now() - Duration::from_secs(1);
    let mut paused = false;
    let mut paused_for = Duration::ZERO;
    let mut pause_started: Option<Instant> = None;

    loop {
        // Drain control messages without blocking the polling loop. Keeping
        // the session and the torrent handle alive is what preserves both the
        // in-memory state and the files in destination.
        loop {
            match control.try_recv() {
                Ok(DownloadControl::Pause) if !paused => {
                    if let Err(error) = session.pause(&handle).await {
                        eprintln!("torrent: cannot pause: {error:#}");
                        continue;
                    }
                    paused = true;
                    pause_started = Some(Instant::now());
                    let stats = handle.stats();
                    progress(stats.progress_bytes, stats.total_bytes);
                    eprintln!(
                        "torrent: paused at {}/{} bytes",
                        stats.progress_bytes, stats.total_bytes
                    );
                }
                Ok(DownloadControl::Resume) if paused => {
                    session
                        .unpause(&handle)
                        .await
                        .context("не удалось возобновить торрент")?;
                    paused = false;
                    if let Some(started_pause) = pause_started.take() {
                        paused_for += started_pause.elapsed();
                    }
                    last_change = Instant::now();
                    last_report = Instant::now() - POLL_INTERVAL;
                    eprintln!("torrent: resumed");
                }
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }

        let stats = handle.stats();
        if let Some(error) = stats.error.as_deref() {
            bail!("торрент не скачался: {error}");
        }
        if matches!(stats.state, TorrentStatsState::Error) {
            bail!("торрент-клиент перешёл в состояние ошибки");
        }
        if stats.total_bytes > 0 || stats.progress_bytes > 0 {
            metadata_seen = true;
        }
        if !paused {
            if last_report.elapsed() >= POLL_INTERVAL {
                progress(stats.progress_bytes, stats.total_bytes);
                last_report = Instant::now();
            }
            if stats.progress_bytes > last_bytes {
                last_bytes = stats.progress_bytes;
                last_change = Instant::now();
            }
        }
        if stats.finished {
            progress(
                stats.progress_bytes.max(stats.total_bytes),
                stats.total_bytes,
            );
            eprintln!(
                "torrent: finished {}/{} bytes in {:.1}s",
                stats.progress_bytes,
                stats.total_bytes,
                started.elapsed().as_secs_f32()
            );
            return Ok(());
        }
        if !paused {
            let active_elapsed = started.elapsed().saturating_sub(paused_for);
            if !metadata_seen && active_elapsed > METADATA_TIMEOUT {
                bail!(
                    "magnet-ссылка не ответила за 10 минут: не удалось получить \
                     метаданные торрента"
                );
            }
            if metadata_seen && last_change.elapsed() > STALL_TIMEOUT {
                bail!("загрузка торрента остановилась: 30 минут без прогресса");
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

fn with_extra_trackers(magnet: &str) -> String {
    let mut value = magnet.trim().to_string();
    let mut extra = url::form_urlencoded::Serializer::new(String::new());
    for tracker in EXTRA_TRACKERS {
        extra.append_pair("tr", tracker);
    }
    let extra = extra.finish();
    if !extra.is_empty() {
        if value.contains('?') {
            if !value.ends_with('&') && !value.ends_with('?') {
                value.push('&');
            }
        } else {
            value.push('?');
        }
        value.push_str(&extra);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_magnet_links() {
        assert!(is_magnet("magnet:?xt=urn:btih:abc"));
        assert!(is_magnet("  MAGNET:?xt=urn:btih:abc"));
        assert!(!is_magnet("https://example.com/game.zip"));
        assert!(!is_magnet(""));
    }

    #[test]
    fn adds_trackers_without_breaking_query() {
        let value = with_extra_trackers("magnet:?xt=urn:btih:abc");
        assert!(value.starts_with("magnet:?xt=urn:btih:abc&tr="));
        assert!(value.contains("tracker.opentrackr.org"));
        assert!(value.contains("%3A%2F%2F"));
    }

    #[test]
    fn existing_query_gets_an_ampersand() {
        let value = with_extra_trackers("magnet:?xt=urn:btih:abc&dn=Test");
        assert!(value.contains("&dn=Test&tr="));
    }
}
