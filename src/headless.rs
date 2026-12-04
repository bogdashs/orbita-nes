use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use anyhow::{Context, Result};

use emdendi::nes::input::{A, START};
use emdendi::Nes;

pub struct HeadlessOptions<'a> {
    pub rom: &'a Path,
    pub frames: u32,
    pub screenshot: Option<&'a Path>,
    pub press_start: bool,
    pub wav: Option<&'a Path>,
}

pub fn run(options: HeadlessOptions<'_>) -> Result<()> {
    let mut nes = Nes::from_rom(options.rom)?;
    let mut audio = Vec::new();
    let mut recorded = Vec::new();

    for frame in 0..options.frames {
        let mut buttons = 0;
        if options.press_start && ((60..75).contains(&frame) || (150..165).contains(&frame)) {
            buttons |= START | A;
        }
        nes.set_buttons(0, buttons);
        nes.run_frame(&mut audio);
        if options.wav.is_some() {
            recorded.extend_from_slice(&audio);
        }
        audio.clear();
    }

    if let Some(path) = options.wav {
        write_wav(path, &recorded, emdendi::SAMPLE_RATE)?;
        let (peak, rms, nan) = sample_stats(&recorded);
        eprintln!(
            "wav: {} ({:.2}s, {} samples, peak {:.3}, rms {:.4}, nan {})",
            path.display(),
            recorded.len() as f64 / emdendi::SAMPLE_RATE as f64,
            recorded.len(),
            peak,
            rms,
            nan
        );
    }

    if let Some(path) = options.screenshot {
        write_png(path, nes.framebuffer())?;
        eprintln!("screenshot: {}", path.display());
    }

    if std::env::var_os("EMDENDI_DUMP").is_some() {
        let stem = options
            .rom
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("rom");
        let dir = std::path::Path::new("screenshots");
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(format!("{stem}_vram.bin")), nes.bus.ppu.vram)?;
        std::fs::write(dir.join(format!("{stem}_pal.bin")), nes.bus.ppu.palette)?;
        std::fs::write(dir.join(format!("{stem}_oam.bin")), nes.bus.ppu.oam)?;
        std::fs::write(dir.join(format!("{stem}_chr.bin")), nes.bus.cart.chr_dump())?;
    }

    let cart = &nes.bus.cart;
    eprintln!(
        "headless: {} frames, mapper {} ({}), {}x{}",
        options.frames,
        cart.mapper_id,
        cart.mapper_name(),
        256,
        240
    );
    if std::env::var_os("EMDENDI_DEBUG").is_some() {
        eprintln!("cart: {}", cart.debug_info());
        eprintln!(
            "cpu: pc=${:04X} a=${:02X} x=${:02X} y=${:02X} p=${:02X} sp=${:02X} cyc={}",
            nes.cpu.pc, nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.p, nes.cpu.sp, nes.cpu.cycles
        );
        eprintln!(
            "ppu: scan={} dot={} ctrl=${:02X} mask=${:02X} v=${:04X} t=${:04X} status=${:02X} nmi_edges={}",
            nes.bus.ppu.scanline,
            nes.bus.ppu.dot,
            nes.bus.ppu.ctrl,
            nes.bus.ppu.mask,
            nes.bus.ppu.v,
            nes.bus.ppu.t,
            nes.bus.ppu.status,
            nes.bus.ppu.nmi_edges
        );
    }
    Ok(())
}

fn sample_stats(samples: &[f32]) -> (f32, f32, usize) {
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut nan = 0usize;
    for &s in samples {
        if !s.is_finite() {
            nan += 1;
            continue;
        }
        peak = peak.max(s.abs());
        sum_sq += (s as f64) * (s as f64);
    }
    let rms = if samples.is_empty() {
        0.0
    } else {
        (sum_sq / samples.len() as f64).sqrt() as f32
    };
    (peak, rms, nan)
}

fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
    }
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = if sample.is_finite() {
            (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
        } else {
            0
        };
        out.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, out).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

fn write_png(path: &Path, rgb: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
    }
    let file = File::create(path).with_context(|| format!("cannot create {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), 256, 240);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    writer.finish()?;
    Ok(())
}
