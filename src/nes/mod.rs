pub mod apu;
pub mod bus;
pub mod cartridge;
pub mod cpu;
pub mod input;
pub mod ppu;

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

use crate::nes::bus::Bus;
use crate::nes::cartridge::Cartridge;
use crate::nes::cpu::Cpu;

/// NTSC CPU clock.
pub const CPU_HZ: f64 = 1_789_773.0;
/// APU output sample rate.
pub const SAMPLE_RATE: u32 = 44_100;

pub struct Nes {
    pub cpu: Cpu,
    pub bus: Bus,
}

impl Nes {
    pub fn new(cart: Cartridge) -> Self {
        let mut bus = Bus::new(cart);
        let mut cpu = Cpu::new();
        cpu.reset(&mut bus);
        Self { cpu, bus }
    }

    pub fn from_rom(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::new(Cartridge::from_rom(path)?))
    }

    pub fn has_battery(&self) -> bool {
        self.bus.cart.battery
    }

    /// Load battery-backed PRG RAM (`.sav`) if the cartridge has a battery.
    pub fn load_battery(&mut self, path: &Path) -> Result<()> {
        if !self.has_battery() {
            return Ok(());
        }
        let data = match fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("read save {}", path.display()))
            }
        };
        let ram = self.bus.cart.prg_ram_mut();
        let length = ram.len().min(data.len());
        ram[..length].copy_from_slice(&data[..length]);
        Ok(())
    }

    /// Persist battery-backed PRG RAM (`.sav`).
    pub fn save_battery(&self, path: &Path) -> Result<()> {
        if !self.has_battery() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create save directory {}", parent.display()))?;
        }
        fs::write(path, self.bus.cart.prg_ram())
            .with_context(|| format!("write save {}", path.display()))
    }

    pub fn reset(&mut self) {
        self.bus.reset();
        self.cpu.reset(&mut self.bus);
    }

    /// Run exactly one CPU instruction (plus DMA stall cycles).
    pub fn step(&mut self) {
        let cycles = self.cpu.step(&mut self.bus);
        let stall = self.bus.take_dma_stall();
        for _ in 0..(cycles as u32 + stall) {
            self.bus.tick();
        }
    }

    /// Emulate one video frame. Generated audio is appended to `audio`.
    pub fn run_frame(&mut self, audio: &mut Vec<f32>) {
        self.bus.ppu.frame_ready = false;
        let mut guard = 0u32;
        while !self.bus.ppu.frame_ready && guard < 120_000 {
            self.step();
            guard += 1;
        }
        self.bus.apu.drain_samples(audio);
    }

    /// Run a fixed number of frames (used by headless tests).
    pub fn run_frames(&mut self, frames: u32, audio: &mut Vec<f32>) {
        for _ in 0..frames {
            self.run_frame(audio);
            audio.clear(); // headless: do not accumulate unbounded audio
        }
    }

    pub fn framebuffer(&self) -> &[u8] {
        &self.bus.ppu.framebuffer
    }

    pub fn set_buttons(&mut self, player: usize, buttons: u8) {
        self.bus.set_buttons(player, buttons);
    }
}
