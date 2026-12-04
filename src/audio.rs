use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use rodio::source::Source;
use rodio::{ChannelCount, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate};

const MAX_QUEUED_SAMPLES: usize = 48_000;

struct QueueSource {
    queue: Arc<Mutex<VecDeque<f32>>>,
    rate: SampleRate,
}

impl Iterator for QueueSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let mut queue = self.queue.lock().unwrap();
        // Never return None: this is an infinite stream. Silence on underrun.
        Some(queue.pop_front().unwrap_or(0.0))
    }
}

impl Source for QueueSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        NonZero::new(1).unwrap()
    }

    fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

pub struct Audio {
    _sink: MixerDeviceSink,
    player: Player,
    queue: Arc<Mutex<VecDeque<f32>>>,
    sample_rate: u32,
    muted: bool,
    volume: f32,
}

impl Audio {
    pub fn new(sample_rate: u32) -> Result<Self> {
        let mut sink = DeviceSinkBuilder::open_default_sink()
            .map_err(|e| anyhow!("cannot open default audio output: {e}"))?;
        sink.log_on_drop(false);

        let cfg = sink.config();
        let device_rate = cfg.sample_rate().get();
        let device_channels = cfg.channel_count().get();
        eprintln!(
            "audio: device {} Hz, {} ch; APU {} Hz",
            device_rate, device_channels, sample_rate
        );

        let player = Player::connect_new(sink.mixer());
        let queue = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(16_384)));
        let source = QueueSource {
            queue: Arc::clone(&queue),
            rate: NonZero::new(sample_rate.max(8_000)).unwrap(),
        };
        player.append(source);
        player.set_volume(0.5);

        Ok(Self {
            _sink: sink,
            player,
            queue,
            sample_rate,
            muted: false,
            volume: 0.5,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of samples waiting to be played (mono, at APU rate).
    pub fn queued(&self) -> usize {
        self.queue.lock().map(|q| q.len()).unwrap_or(0)
    }

    pub fn push(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        if let Ok(mut queue) = self.queue.lock() {
            let overflow = (queue.len() + samples.len()).saturating_sub(MAX_QUEUED_SAMPLES);
            if overflow > 0 {
                // Drop the oldest audio instead of a whole new frame, so a
                // transient stall cannot make the queue grow forever.
                queue.drain(0..overflow);
            }
            queue.extend(samples.iter().copied());
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.player
            .set_volume(if muted { 0.0 } else { self.volume });
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_mute(&mut self) {
        self.set_muted(!self.muted);
    }
}

/// Wait until the audio queue has drained below the target, if it got too far ahead.
pub fn wait_for_audio(audio: &Audio) {
    let target = (audio.sample_rate() / 20) as usize; // 50 ms
    for _ in 0..50 {
        if audio.queued() <= target {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}
