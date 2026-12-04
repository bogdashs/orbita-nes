use crate::nes::cartridge::Cartridge;

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;
pub const FB_SIZE: usize = WIDTH * HEIGHT * 3;

/// NTSC 2C02 RGB palette (same approximation used by the jsnes reference).
const NES_PALETTE: [[u8; 3]; 64] = [
    [82, 82, 82],
    [180, 0, 0],
    [160, 0, 0],
    [177, 0, 61],
    [116, 0, 105],
    [0, 0, 91],
    [0, 0, 95],
    [0, 24, 64],
    [0, 47, 16],
    [8, 74, 8],
    [0, 103, 0],
    [18, 66, 0],
    [109, 40, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [196, 213, 231],
    [255, 64, 0],
    [220, 14, 34],
    [255, 71, 107],
    [215, 0, 159],
    [104, 10, 215],
    [0, 25, 188],
    [0, 84, 177],
    [0, 106, 91],
    [0, 140, 3],
    [0, 171, 0],
    [44, 136, 0],
    [164, 114, 0],
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
    [248, 248, 248],
    [255, 171, 60],
    [255, 121, 129],
    [255, 91, 197],
    [255, 72, 242],
    [223, 73, 255],
    [71, 109, 255],
    [0, 180, 247],
    [0, 224, 255],
    [0, 227, 117],
    [3, 244, 43],
    [120, 184, 46],
    [229, 226, 24],
    [120, 120, 120],
    [0, 0, 0],
    [0, 0, 0],
    [255, 255, 255],
    [255, 242, 190],
    [248, 184, 184],
    [248, 184, 216],
    [255, 182, 255],
    [255, 195, 255],
    [199, 209, 255],
    [154, 218, 255],
    [136, 237, 248],
    [131, 255, 221],
    [184, 248, 184],
    [245, 248, 172],
    [255, 255, 176],
    [248, 216, 248],
    [0, 0, 0],
    [0, 0, 0],
];

pub struct Ppu {
    pub ctrl: u8,
    pub mask: u8,
    pub status: u8,
    pub oam_addr: u8,
    pub v: u16,
    pub t: u16,
    pub fine_x: u8,
    pub w: bool,
    pub read_buffer: u8,
    pub vram: [u8; 4096],
    pub palette: [u8; 32],
    pub oam: [u8; 256],
    pub scanline: u16,
    pub dot: u16,
    pub frame: u64,
    pub frame_ready: bool,
    pub nmi_pending: bool,
    pub nmi_edges: u64,
    sprite0_hit_dot: Option<u16>,
    pub framebuffer: Vec<u8>,
    pub open_bus: u8,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        let mut ppu = Self {
            ctrl: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            v: 0,
            t: 0,
            fine_x: 0,
            w: false,
            read_buffer: 0,
            vram: [0; 4096],
            palette: [0; 32],
            oam: [0xFF; 256],
            scanline: 0,
            dot: 0,
            frame: 0,
            frame_ready: false,
            nmi_pending: false,
            nmi_edges: 0,
            sprite0_hit_dot: None,
            framebuffer: vec![0; FB_SIZE],
            open_bus: 0,
        };
        ppu.clear_frame(0);
        ppu
    }

    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.status = 0;
        self.oam_addr = 0;
        self.v = 0;
        self.t = 0;
        self.fine_x = 0;
        self.w = false;
        self.read_buffer = 0;
        self.scanline = 0;
        self.dot = 0;
        self.frame = 0;
        self.frame_ready = false;
        self.nmi_pending = false;
        self.nmi_edges = 0;
        self.sprite0_hit_dot = None;
        self.open_bus = 0;
        self.clear_frame(0);
    }

    fn clear_frame(&mut self, color: u8) {
        let [r, g, b] = NES_PALETTE[(color & 0x3F) as usize];
        for pixel in self.framebuffer.as_chunks_mut::<3>().0 {
            pixel[0] = r;
            pixel[1] = g;
            pixel[2] = b;
        }
    }

    #[inline]
    pub fn take_nmi(&mut self) -> bool {
        let value = self.nmi_pending;
        self.nmi_pending = false;
        value
    }

    #[inline]
    fn palette_index(&self, addr: u16) -> u8 {
        let mut index = (addr as usize) & 0x1F;
        if index & 0x13 == 0x10 {
            index &= !0x10;
        }
        self.palette[index]
    }

    #[inline]
    fn write_palette(&mut self, addr: u16, value: u8) {
        let mut index = (addr as usize) & 0x1F;
        if index & 0x13 == 0x10 {
            // $3F10/$3F14/$3F18/$3F1C mirror $3F00/$3F04/$3F08/$3F0C.
            index &= !0x10;
            self.palette[index] = value;
            self.palette[index | 0x10] = value;
        } else {
            self.palette[index] = value;
            if index & 0x13 == 0 {
                // Writes to $3F00/$3F04/$3F08/$3F0C are also visible through
                // their sprite-backdrop mirrors.
                self.palette[index | 0x10] = value;
            }
        }
    }

    #[inline]
    fn nametable_addr(&self, cart: &Cartridge, addr: u16) -> usize {
        let offset = (addr as usize) & 0x03FF;
        let index = ((addr >> 10) & 3) as u8;
        let mapped = cart.mirroring().nametable(index) as usize;
        mapped * 1024 + offset
    }

    pub fn read_vram(&mut self, cart: &mut Cartridge, addr: u16) -> u8 {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_read(addr),
            0x2000..=0x3EFF => {
                let index = self.nametable_addr(cart, addr);
                self.vram[index]
            }
            _ => self.palette_index(addr),
        }
    }

    pub fn write_vram(&mut self, cart: &mut Cartridge, addr: u16, value: u8) {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_write(addr, value),
            0x2000..=0x3EFF => {
                let index = self.nametable_addr(cart, addr);
                self.vram[index] = value;
            }
            _ => self.write_palette(addr, value),
        }
    }

    pub fn cpu_read(&mut self, cart: &mut Cartridge, reg: u16) -> u8 {
        match reg & 7 {
            2 => {
                let value = (self.status & 0xE0) | (self.open_bus & 0x1F);
                self.status &= !0x80;
                self.w = false;
                self.open_bus = value;
                value
            }
            4 => {
                let value = self.oam[self.oam_addr as usize];
                self.open_bus = value;
                value
            }
            7 => {
                let addr = self.v & 0x3FFF;
                let value = if addr >= 0x3F00 {
                    let value = self.palette_index(addr);
                    self.read_buffer = self.read_vram(cart, addr & 0x2FFF);
                    value
                } else {
                    let buffered = self.read_buffer;
                    self.read_buffer = self.read_vram(cart, addr);
                    buffered
                };
                self.v = self.v.wrapping_add(self.increment());
                self.open_bus = value;
                value
            }
            _ => self.open_bus,
        }
    }

    pub fn cpu_write(&mut self, cart: &mut Cartridge, reg: u16, value: u8) {
        self.open_bus = value;
        match reg & 7 {
            0 => {
                let was_enabled = self.ctrl & 0x80 != 0;
                self.ctrl = value;
                self.t = (self.t & !0x0C00) | ((value as u16 & 3) << 10);
                // NMI is edge-triggered: writing $2000 while NMI was already
                // enabled and vblank is still active must NOT re-fire it.
                if !was_enabled && value & 0x80 != 0 && self.status & 0x80 != 0 {
                    self.nmi_pending = true;
                    self.nmi_edges += 1;
                }
            }
            1 => self.mask = value,
            3 => self.oam_addr = value,
            4 => {
                // Bits 2-4 of a sprite attribute byte do not exist in OAM.
                self.oam[self.oam_addr as usize] = value & 0xE3;
                self.oam_addr = self.oam_addr.wrapping_add(1);
            }
            5 => {
                if !self.w {
                    self.t = (self.t & !0x001F) | ((value as u16) >> 3);
                    self.fine_x = value & 7;
                    self.w = true;
                } else {
                    self.t = (self.t & !0x73E0)
                        | (((value as u16) & 0x07) << 12)
                        | (((value as u16) & 0xF8) << 2);
                    self.w = false;
                }
            }
            6 => {
                if !self.w {
                    // Preserve t's fine-Y bit 2 (bit 14).
                    self.t = (self.t & 0x40FF) | (((value as u16) & 0x3F) << 8);
                    self.w = true;
                } else {
                    self.t = (self.t & 0x7F00) | value as u16;
                    self.v = self.t;
                    self.w = false;
                }
            }
            7 => {
                self.write_vram(cart, self.v, value);
                self.v = self.v.wrapping_add(self.increment());
            }
            _ => {}
        }
    }

    #[inline]
    fn increment(&self) -> u16 {
        if self.ctrl & 0x04 != 0 {
            32
        } else {
            1
        }
    }

    pub fn oam_dma(&mut self, data: &[u8; 256]) {
        for (i, &value) in data.iter().enumerate() {
            self.oam[i] = if i & 3 == 2 { value & 0xE3 } else { value };
        }
    }

    fn increment_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v = self.v.wrapping_add(0x1000);
        } else {
            self.v &= !0x7000;
            let mut y = (self.v >> 5) & 0x1F;
            match y {
                29 => {
                    y = 0;
                    self.v ^= 0x0800;
                }
                31 => y = 0,
                _ => y += 1,
            }
            self.v = (self.v & !0x03E0) | (y << 5);
        }
    }

    /// Advance the PPU by one dot.
    pub fn tick(&mut self, cart: &mut Cartridge) {
        if self.scanline == 241 && self.dot == 1 {
            self.status |= 0x80;
            if self.ctrl & 0x80 != 0 {
                self.nmi_pending = true;
                self.nmi_edges += 1;
            }
        }

        if self.scanline == 261 && self.dot == 1 {
            self.status &= !0xE0;
            self.sprite0_hit_dot = None;
        }

        if let Some(hit_dot) = self.sprite0_hit_dot {
            if self.scanline < 240 && self.dot == hit_dot {
                self.status |= 0x40;
                self.sprite0_hit_dot = None;
            }
        }

        if self.dot == 0 && self.scanline < 240 {
            self.render_scanline(cart);
        }

        // Horizontal scroll bits are reloaded from t during pre-render.
        // These scroll updates only happen while rendering is enabled, and
        // the vertical increment only on visible/pre-render scanlines. In
        // particular, v must not change during vblank: games point it at a
        // VRAM address ($2006) and upload data ($2007) there.
        let rendering = self.mask & 0x18 != 0;
        let scroll_line = self.scanline < 240 || self.scanline == 261;
        if rendering && scroll_line {
            if self.dot == 257 {
                self.v = (self.v & !0x041F) | (self.t & 0x041F);
            }
            // Vertical scroll bits are reloaded only during pre-render.
            if self.scanline == 261 && self.dot == 280 {
                self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
            }
            if self.dot == 256 {
                self.increment_y();
            }
        }

        self.dot += 1;
        if self.dot >= 341 {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline >= 262 {
                self.scanline = 0;
                self.frame += 1;
                self.frame_ready = true;
            }
        }
    }

    fn render_scanline(&mut self, cart: &mut Cartridge) {
        let line = self.scanline as usize;
        let backdrop = NES_PALETTE[(self.palette[0] & 0x3F) as usize];
        let rendering = self.mask & 0x18 != 0;
        if !rendering {
            for x in 0..WIDTH {
                let off = (line * WIDTH + x) * 3;
                self.framebuffer[off..off + 3].copy_from_slice(&backdrop);
            }
            return;
        }

        let show_bg = self.mask & 0x08 != 0;
        let show_sprites = self.mask & 0x10 != 0;
        let left_bg = self.mask & 0x02 != 0;
        let left_sprites = self.mask & 0x04 != 0;
        let sprite_height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };

        // Sprite evaluation for this scanline.
        let mut sprites: [(usize, u8); 8] = [(0, 0); 8];
        let mut sprite_count = 0usize;
        let mut overflow = false;
        for i in 0..64 {
            let y = self.oam[i * 4] as i32;
            let top = y + 1;
            if line as i32 >= top && (line as i32) < top + sprite_height as i32 {
                if sprite_count < 8 {
                    sprites[sprite_count] = (i, self.oam[i * 4 + 1]);
                    sprite_count += 1;
                } else {
                    overflow = true;
                }
            }
        }
        if overflow {
            self.status |= 0x20;
        }

        let mut bg_pixels = [0u8; WIDTH];
        let mut bg_palettes = [0u8; WIDTH];

        if show_bg {
            let coarse_x = (self.v & 0x1F) as usize;
            let coarse_y = ((self.v >> 5) & 0x1F) as usize;
            let fine_y = ((self.v >> 12) & 7) as usize;
            let base_nt = ((self.v >> 10) & 3) as u8;
            let scroll_x = coarse_x * 8 + self.fine_x as usize;
            let scroll_y = coarse_y * 8 + fine_y;
            let bg_pattern = if self.ctrl & 0x10 != 0 { 0x1000 } else { 0 };

            // v's vertical bits are already advanced once per scanline by
            // increment_y(); do not add `line` here or the background scrolls
            // at double speed.
            let py = scroll_y;
            let v_nt = (py / 240) as u8;
            let row = py % 240;
            let tile_y = row / 8;
            let fine_pixel_y = row & 7;

            for x in 0..WIDTH {
                if x < 8 && !left_bg {
                    continue;
                }
                let px = scroll_x + x;
                let tile_x = (px / 8) & 31;
                let h_nt = ((px / 8) / 32) as u8 & 1;
                let bit = 7 - (px & 7);

                let nt = base_nt ^ h_nt ^ (v_nt << 1);
                let nt_addr = 0x2000 | ((nt as u16) << 10);
                let tile_index =
                    self.read_vram(cart, nt_addr.wrapping_add((tile_y * 32 + tile_x) as u16));

                let attr_addr =
                    nt_addr.wrapping_add(0x03C0 + ((tile_y / 4) * 8 + (tile_x / 4)) as u16);
                let attr = self.read_vram(cart, attr_addr);
                let shift = ((tile_y & 2) << 1) | (tile_x & 2);
                let palette_num = (attr >> shift) & 3;

                let pattern_addr = bg_pattern + tile_index as u16 * 16 + fine_pixel_y as u16;
                let low = cart.chr_read(pattern_addr);
                let high = cart.chr_read(pattern_addr + 8);
                let pixel = ((low >> bit) & 1) | (((high >> bit) & 1) << 1);
                if pixel != 0 {
                    bg_pixels[x] = pixel;
                    bg_palettes[x] = palette_num;
                }
            }
        }

        for x in 0..WIDTH {
            let mut color = if bg_pixels[x] != 0 {
                self.palette[(bg_palettes[x] * 4 + bg_pixels[x]) as usize] & 0x3F
            } else {
                self.palette[0] & 0x3F
            };

            if show_sprites && (x >= 8 || left_sprites) {
                'sprites: for &(index, tile) in &sprites[..sprite_count] {
                    let sprite_x = self.oam[index * 4 + 3] as usize;
                    if x < sprite_x || x >= sprite_x + 8 {
                        continue;
                    }
                    let attr = self.oam[index * 4 + 2];
                    let mut row = line - (self.oam[index * 4] as usize + 1);
                    if attr & 0x80 != 0 {
                        row = (sprite_height - 1) - row;
                    }
                    let (pattern_base, tile_index, row) = if sprite_height == 16 {
                        let base = if tile & 1 != 0 { 0x1000 } else { 0 };
                        if row < 8 {
                            (base, tile & 0xFE, row)
                        } else {
                            (base, tile | 0x01, row - 8)
                        }
                    } else {
                        let base = if self.ctrl & 0x08 != 0 { 0x1000 } else { 0 };
                        (base, tile, row)
                    };
                    let px = x - sprite_x;
                    let bit = if attr & 0x40 != 0 { px } else { 7 - px };
                    let pattern_addr = pattern_base + tile_index as u16 * 16 + row as u16;
                    let low = cart.chr_read(pattern_addr);
                    let high = cart.chr_read(pattern_addr + 8);
                    let pixel = ((low >> bit) & 1) | (((high >> bit) & 1) << 1);
                    if pixel == 0 {
                        continue;
                    }

                    if index == 0
                        && bg_pixels[x] != 0
                        && x != 255
                        && show_bg
                        && self.status & 0x40 == 0
                    {
                        self.sprite0_hit_dot = Some(x as u16 + 1);
                    }

                    if bg_pixels[x] != 0 && attr & 0x20 != 0 {
                        // Background has priority.
                        break 'sprites;
                    }

                    color = self.palette[(0x10 + (attr & 3) * 4 + pixel) as usize] & 0x3F;
                    break;
                }
            }

            let color = if self.mask & 0x01 != 0 {
                color & 0x30
            } else {
                color
            };
            let [r, g, b] = NES_PALETTE[color as usize];
            let off = (line * WIDTH + x) * 3;
            self.framebuffer[off] = r;
            self.framebuffer[off + 1] = g;
            self.framebuffer[off + 2] = b;
        }
    }
}
