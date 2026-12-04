use std::fs;
use std::path::PathBuf;

use emdendi::{Cartridge, Nes};

fn battery_rom() -> Vec<u8> {
    let mut rom = vec![0u8; 16 + 16 * 1024];
    rom[0..4].copy_from_slice(b"NES\x1a");
    rom[4] = 1; // one 16 KiB PRG bank
    rom[5] = 0; // CHR RAM
    rom[6] = 0x02; // battery-backed PRG RAM
    rom
}

#[test]
fn battery_ram_round_trips() {
    let rom = battery_rom();
    let path = PathBuf::from(format!(
        "{}/orbita-battery-test-{}.sav",
        std::env::temp_dir().display(),
        std::process::id()
    ));
    let _ = fs::remove_file(&path);

    let mut nes = Nes::new(Cartridge::from_bytes(&rom).expect("cartridge"));
    nes.bus.cart.prg_ram_mut()[0..6].copy_from_slice(b"ORBITA");
    nes.save_battery(&path).expect("save battery");
    assert!(path.is_file());

    let mut loaded = Nes::new(Cartridge::from_bytes(&rom).expect("cartridge"));
    loaded.load_battery(&path).expect("load battery");
    assert_eq!(&loaded.bus.cart.prg_ram()[0..6], b"ORBITA");

    let _ = fs::remove_file(path);
}
