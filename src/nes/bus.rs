use crate::nes::apu::Apu;
use crate::nes::cartridge::Cartridge;
use crate::nes::ppu::Ppu;

pub struct Controller {
    buttons: u8,
    shift: u16,
    strobe: bool,
}

impl Controller {
    fn new() -> Self {
        Self {
            buttons: 0,
            shift: 0,
            strobe: false,
        }
    }

    pub fn set_buttons(&mut self, buttons: u8) {
        self.buttons = buttons;
        if self.strobe {
            self.shift = 0x100 | buttons as u16;
        }
    }

    fn write_strobe(&mut self, value: u8) {
        self.strobe = value & 1 != 0;
        if self.strobe {
            self.shift = 0x100 | self.buttons as u16;
        }
    }

    fn read(&mut self) -> u8 {
        if self.strobe {
            self.buttons & 1
        } else if self.shift == 0 {
            1
        } else {
            let value = (self.shift & 1) as u8;
            self.shift >>= 1;
            value
        }
    }
}

pub struct Bus {
    pub ram: [u8; 0x800],
    pub ppu: Ppu,
    pub apu: Apu,
    pub cart: Cartridge,
    pub controllers: [Controller; 2],
    pub open_bus: u8,
    dma_stall: u32,
}

impl Bus {
    pub fn new(cart: Cartridge) -> Self {
        Self {
            ram: [0; 0x800],
            ppu: Ppu::new(),
            apu: Apu::new(),
            cart,
            controllers: [Controller::new(), Controller::new()],
            open_bus: 0,
            dma_stall: 0,
        }
    }

    pub fn reset(&mut self) {
        self.ram = [0; 0x800];
        self.ppu.reset();
        self.apu.reset();
        self.controllers = [Controller::new(), Controller::new()];
        self.open_bus = 0;
        self.dma_stall = 0;
    }

    pub fn set_buttons(&mut self, player: usize, buttons: u8) {
        if player < 2 {
            self.controllers[player].set_buttons(buttons);
        }
    }

    pub fn take_nmi(&mut self) -> bool {
        self.ppu.take_nmi()
    }

    pub fn irq_pending(&self) -> bool {
        self.apu.frame_irq()
    }

    pub fn take_dma_stall(&mut self) -> u32 {
        let value = self.dma_stall;
        self.dma_stall = 0;
        value
    }

    /// One CPU cycle: three PPU dots and one APU clock.
    pub fn tick(&mut self) {
        for _ in 0..3 {
            self.ppu.tick(&mut self.cart);
        }
        self.apu.clock();
    }

    pub fn read(&mut self, addr: u16) -> u8 {
        let value = match addr {
            0x0000..=0x1FFF => self.ram[(addr as usize) & 0x7FF],
            0x2000..=0x3FFF => self.ppu.cpu_read(&mut self.cart, addr),
            0x4015 => self.apu.cpu_read(0x4015),
            0x4016 => self.controllers[0].read(),
            0x4017 => self.controllers[1].read(),
            0x4018..=0x401F => 0,
            0x4020..=0x5FFF => 0,
            0x6000..=0xFFFF => self.cart.cpu_read(addr),
            _ => 0,
        };
        self.open_bus = value;
        value
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        self.open_bus = value;
        match addr {
            0x0000..=0x1FFF => self.ram[(addr as usize) & 0x7FF] = value,
            0x2000..=0x3FFF => self.ppu.cpu_write(&mut self.cart, addr, value),
            0x4000..=0x4013 | 0x4015 | 0x4017 => self.apu.cpu_write(addr, value),
            0x4014 => {
                let base = (value as u16) << 8;
                let mut data = [0u8; 256];
                for (i, byte) in data.iter_mut().enumerate() {
                    *byte = self.read(base.wrapping_add(i as u16));
                }
                self.ppu.oam_dma(&data);
                self.dma_stall = 513;
            }
            0x4016 => {
                self.controllers[0].write_strobe(value);
                self.controllers[1].write_strobe(value);
            }
            0x4018..=0x401F => {}
            0x4020..=0xFFFF => self.cart.cpu_write(addr, value),
        }
    }
}
