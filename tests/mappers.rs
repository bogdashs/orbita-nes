use emdendi::nes::cartridge::Mirroring;
use emdendi::nes::ppu::Ppu;
use emdendi::Cartridge;

fn build_rom(
    mapper: u8,
    prg_banks: u8,
    chr_banks: u8,
    flags6: u8,
    prg: Vec<u8>,
    chr: Vec<u8>,
) -> Vec<u8> {
    let mut data = vec![0u8; 16];
    data[0..4].copy_from_slice(b"NES\x1a");
    data[4] = prg_banks;
    data[5] = chr_banks;
    data[6] = (flags6 & 0x0F) | ((mapper & 0x0F) << 4);
    data[7] = mapper & 0xF0;
    data.extend(prg);
    data.extend(chr);
    data
}

fn mmc1_write(cart: &mut Cartridge, addr: u16, value: u8) {
    for bit in 0..5 {
        cart.cpu_write(addr, (value >> bit) & 1);
    }
}

#[test]
fn nrom_16k_prg_is_mirrored() {
    let mut prg = vec![0u8; 16 * 1024];
    prg.fill(0xAB);
    let rom = build_rom(0, 1, 1, 0, prg, vec![0; 8 * 1024]);
    let mut cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.cpu_read(0x8000), 0xAB);
    assert_eq!(cart.cpu_read(0xC000), 0xAB);
}

#[test]
fn mmc1_32k_prg_mode_uses_32k_banks() {
    let mut prg = Vec::with_capacity(256 * 1024);
    for bank in 0..16u8 {
        prg.extend_from_slice(&vec![bank; 16 * 1024]);
    }
    let rom = build_rom(1, 16, 0, 0, prg, Vec::new());
    let mut cart = Cartridge::from_bytes(&rom).unwrap();

    // Control 0x00: 32 KiB PRG mode. Bank register 6 selects 32 KiB bank 3,
    // which is 16 KiB banks 6 and 7.
    mmc1_write(&mut cart, 0x8000, 0x00);
    mmc1_write(&mut cart, 0xE000, 6);
    assert_eq!(cart.cpu_read(0x8000), 6);
    assert_eq!(cart.cpu_read(0xC000), 7);

    // Mode 3: 16 KiB switchable at $8000, last bank fixed at $C000.
    mmc1_write(&mut cart, 0x8000, 0x0C);
    mmc1_write(&mut cart, 0xE000, 4);
    assert_eq!(cart.cpu_read(0x8000), 4);
    assert_eq!(cart.cpu_read(0xC000), 15);
}

#[test]
fn cnrom_selects_chr_banks() {
    let prg = vec![0u8; 32 * 1024];
    let mut chr = vec![0u8; 16 * 1024];
    chr[8 * 1024..].fill(0xAA);
    let rom = build_rom(3, 2, 2, 0, prg, chr);
    let mut cart = Cartridge::from_bytes(&rom).unwrap();

    assert_eq!(cart.chr_read(0), 0x00);
    cart.cpu_write(0x8000, 1);
    assert_eq!(cart.chr_read(0), 0xAA);
}

#[test]
fn four_screen_mirroring_has_4kb_vram() {
    let prg = vec![0u8; 32 * 1024];
    let chr = vec![0u8; 8 * 1024];
    // flags6 bit 3: four-screen nametable arrangement.
    let rom = build_rom(0, 2, 1, 0x08, prg, chr);
    let mut cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::FourScreen);

    let mut ppu = Ppu::new();
    ppu.write_vram(&mut cart, 0x2800, 0x42);
    assert_eq!(ppu.read_vram(&mut cart, 0x2800), 0x42);
    ppu.write_vram(&mut cart, 0x2C00, 0x43);
    assert_eq!(ppu.read_vram(&mut cart, 0x2C00), 0x43);
    assert_eq!(ppu.read_vram(&mut cart, 0x2800), 0x42);
}
