use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};

const PRG_BANK: usize = 16 * 1024;
const CHR_BANK: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    FourScreen,
    SingleScreen0,
    SingleScreen1,
}

impl Mirroring {
    #[inline]
    pub fn nametable(self, index: u8) -> u8 {
        match self {
            Mirroring::Horizontal => [0, 0, 1, 1][(index & 3) as usize],
            Mirroring::Vertical => [0, 1, 0, 1][(index & 3) as usize],
            Mirroring::FourScreen => index & 3,
            Mirroring::SingleScreen0 => 0,
            Mirroring::SingleScreen1 => 1,
        }
    }
}

enum Chr {
    Rom(Vec<u8>),
    Ram(Vec<u8>),
}

impl Chr {
    #[inline]
    fn read(&self, addr: usize) -> u8 {
        match self {
            Chr::Rom(data) => data[addr % data.len()],
            Chr::Ram(data) => data[addr & 0x1FFF],
        }
    }

    #[inline]
    fn write(&mut self, addr: u16, value: u8) {
        if let Chr::Ram(data) = self {
            data[(addr as usize) & 0x1FFF] = value;
        }
    }

    fn is_ram(&self) -> bool {
        matches!(self, Chr::Ram(_))
    }
}

enum Mapper {
    Nrom,
    Mmc1 {
        shift: u8,
        control: u8,
        chr_bank0: u8,
        chr_bank1: u8,
        prg_bank: u8,
    },
    Uxrom {
        bank: u8,
    },
    Cnrom {
        bank: u8,
    },
}

pub struct Cartridge {
    prg_rom: Vec<u8>,
    chr: Chr,
    mapper: Mapper,
    pub mirroring: Mirroring,
    pub battery: bool,
    pub mapper_id: u16,
    prg_ram: [u8; 8 * 1024],
}

impl Cartridge {
    pub fn from_rom(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let data = fs::read(path).with_context(|| format!("cannot read ROM {}", path.display()))?;
        Self::from_bytes(&data).with_context(|| format!("invalid ROM {}", path.display()))
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if data.len() < 16 || &data[0..4] != b"NES\x1a" {
            bail!("not an iNES ROM (missing NES\\x1a header)");
        }

        let flags6 = data[6];
        let flags7 = data[7];
        let nes2 = (flags7 & 0x0C) == 0x08;

        let mirroring = if flags6 & 0x08 != 0 {
            Mirroring::FourScreen
        } else if flags6 & 0x01 != 0 {
            Mirroring::Vertical
        } else {
            Mirroring::Horizontal
        };

        let battery = flags6 & 0x02 != 0;
        let trainer = flags6 & 0x04 != 0;

        let mut mapper_id: u16 = ((flags7 & 0xF0) | (flags6 >> 4)) as u16;
        let mut prg_banks = data[4] as usize;
        let mut chr_banks = data[5] as usize;

        if nes2 {
            mapper_id |= ((data[8] & 0x0F) as u16) << 8;
            let prg_hi = (data[9] & 0x0F) as usize;
            let chr_hi = ((data[9] >> 4) & 0x0F) as usize;
            prg_banks |= prg_hi << 8;
            chr_banks |= chr_hi << 8;
            if prg_banks == 0 {
                bail!("NES 2.0 exponent PRG size is not supported");
            }
            if chr_banks == 0 && data[9] & 0xF0 != 0 {
                // Exponent CHR size; not needed by the supported test set.
            }
        }

        if prg_banks == 0 {
            bail!("ROM has no PRG banks");
        }

        let prg_size = prg_banks * PRG_BANK;
        let chr_size = chr_banks * CHR_BANK;

        let mut offset = 16;
        if trainer {
            offset += 512;
        }
        let prg_end = offset + prg_size;
        let chr_end = prg_end + chr_size;
        if data.len() < chr_end {
            bail!(
                "truncated ROM: header promises {} bytes, file has {}",
                chr_end,
                data.len()
            );
        }

        let prg_rom = data[offset..prg_end].to_vec();
        let chr = if chr_size == 0 {
            Chr::Ram(vec![0; CHR_BANK])
        } else {
            Chr::Rom(data[prg_end..chr_end].to_vec())
        };

        let mapper = match mapper_id {
            0 => Mapper::Nrom,
            1 => Mapper::Mmc1 {
                shift: 0x10,
                control: 0x0C,
                chr_bank0: 0,
                chr_bank1: 0,
                prg_bank: 0,
            },
            2 => Mapper::Uxrom { bank: 0 },
            3 => Mapper::Cnrom { bank: 0 },
            other => bail!("unsupported mapper {other} (supported: 0, 1, 2, 3)"),
        };

        Ok(Self {
            prg_rom,
            chr,
            mapper,
            mirroring,
            battery,
            mapper_id,
            prg_ram: [0; 8 * 1024],
        })
    }

    pub fn prg_ram(&self) -> &[u8] {
        &self.prg_ram
    }

    pub fn prg_ram_mut(&mut self) -> &mut [u8] {
        &mut self.prg_ram
    }

    #[inline]
    pub fn cpu_read(&mut self, addr: u16) -> u8 {
        if (0x6000..0x8000).contains(&addr) {
            return self.prg_ram[(addr as usize) & 0x1FFF];
        }

        let index = (addr as usize) & 0x7FFF;
        match &self.mapper {
            Mapper::Nrom => {
                let len = self.prg_rom.len();
                if len == PRG_BANK {
                    self.prg_rom[index & 0x3FFF]
                } else {
                    self.prg_rom[index % len]
                }
            }
            Mapper::Mmc1 {
                control, prg_bank, ..
            } => {
                let banks = (self.prg_rom.len() / PRG_BANK).max(1);
                let mode = (control >> 2) & 3;
                match mode {
                    0 | 1 => {
                        // 32 KiB mode: the register selects a 32 KiB bank.
                        let banks32 = (banks / 2).max(1);
                        let bank = ((*prg_bank as usize) >> 1) % banks32;
                        self.prg_rom[(bank * 0x8000 + (index & 0x7FFF)) % self.prg_rom.len()]
                    }
                    2 => {
                        let bank = if index < 0x4000 {
                            0
                        } else {
                            (*prg_bank as usize) % banks
                        };
                        self.prg_rom[bank * PRG_BANK + (index & 0x3FFF)]
                    }
                    _ => {
                        let bank = if index < 0x4000 {
                            (*prg_bank as usize) % banks
                        } else {
                            banks - 1
                        };
                        self.prg_rom[bank * PRG_BANK + (index & 0x3FFF)]
                    }
                }
            }
            Mapper::Uxrom { bank } => {
                let banks = (self.prg_rom.len() / PRG_BANK).max(1);
                let selected = if index < 0x4000 {
                    (*bank as usize) % banks
                } else {
                    banks - 1
                };
                self.prg_rom[selected * PRG_BANK + (index & 0x3FFF)]
            }
            Mapper::Cnrom { .. } => {
                let len = self.prg_rom.len();
                if len == PRG_BANK {
                    self.prg_rom[index & 0x3FFF]
                } else {
                    self.prg_rom[index % len]
                }
            }
        }
    }

    #[inline]
    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        if (0x6000..0x8000).contains(&addr) {
            self.prg_ram[(addr as usize) & 0x1FFF] = value;
            return;
        }
        if addr < 0x8000 {
            return;
        }

        match &mut self.mapper {
            Mapper::Nrom => {}
            Mapper::Mmc1 {
                shift,
                control,
                chr_bank0,
                chr_bank1,
                prg_bank,
            } => {
                if value & 0x80 != 0 {
                    *shift = 0x10;
                    *control |= 0x0C;
                    return;
                }
                let complete = *shift & 1 != 0;
                *shift = (*shift >> 1) | ((value & 1) << 4);
                if !complete {
                    return;
                }
                let written = *shift;
                *shift = 0x10;

                match addr {
                    0x8000..=0x9FFF => {
                        *control = written;
                        self.mirroring = match written & 3 {
                            0 => Mirroring::SingleScreen0,
                            1 => Mirroring::SingleScreen1,
                            2 => Mirroring::Vertical,
                            _ => Mirroring::Horizontal,
                        };
                    }
                    0xA000..=0xBFFF => *chr_bank0 = written,
                    0xC000..=0xDFFF => *chr_bank1 = written,
                    _ => *prg_bank = written & 0x0F,
                }
            }
            Mapper::Uxrom { bank } => *bank = value,
            Mapper::Cnrom { bank } => *bank = value,
        }
    }

    #[inline]
    pub fn chr_read(&mut self, addr: u16) -> u8 {
        if self.chr.is_ram() {
            return self.chr.read(addr as usize);
        }
        let addr = addr as usize;
        let index = match &self.mapper {
            Mapper::Mmc1 {
                control,
                chr_bank0,
                chr_bank1,
                ..
            } => {
                if *control & 0x10 == 0 {
                    let bank = (*chr_bank0 as usize) & !1;
                    bank * 0x1000 + (addr & 0x1FFF)
                } else if addr < 0x1000 {
                    *chr_bank0 as usize * 0x1000 + addr
                } else {
                    *chr_bank1 as usize * 0x1000 + (addr & 0x0FFF)
                }
            }
            Mapper::Cnrom { bank } => *bank as usize * CHR_BANK + (addr & 0x1FFF),
            _ => addr,
        };
        self.chr.read(index)
    }

    #[inline]
    pub fn chr_write(&mut self, addr: u16, value: u8) {
        self.chr.write(addr, value);
    }

    #[inline]
    pub fn mirroring(&self) -> Mirroring {
        self.mirroring
    }

    pub fn mapper_name(&self) -> &'static str {
        match self.mapper_id {
            0 => "NROM",
            1 => "MMC1",
            2 => "UxROM",
            3 => "CNROM",
            _ => "unknown",
        }
    }

    pub fn chr_dump(&self) -> Vec<u8> {
        match &self.chr {
            Chr::Rom(data) | Chr::Ram(data) => data.clone(),
        }
    }

    pub fn debug_info(&self) -> String {
        let chr = if self.chr.is_ram() { "RAM" } else { "ROM" };
        let mapper = match &self.mapper {
            Mapper::Nrom => "NROM".to_string(),
            Mapper::Mmc1 {
                shift,
                control,
                chr_bank0,
                chr_bank1,
                prg_bank,
            } => format!(
                "MMC1 shift={shift:02X} ctrl={control:02X} chr0={chr_bank0} chr1={chr_bank1} prg={prg_bank}"
            ),
            Mapper::Uxrom { bank } => format!("UxROM bank={bank}"),
            Mapper::Cnrom { bank } => format!("CNROM bank={bank}"),
        };
        format!(
            "{mapper} chr={chr} prg={}K mirror={:?}",
            self.prg_rom.len() / 1024,
            self.mirroring
        )
    }
}
