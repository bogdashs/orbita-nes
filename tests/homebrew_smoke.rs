use std::path::Path;

use emdendi::Nes;

/// Smoke-test all downloaded homebrew ROMs: 300 frames each, no panic,
/// and a non-uniform framebuffer at the end (unless the game is known to
/// start on a blank screen).
#[test]
fn homebrew_roms_run() {
    let roms = [
        "falling.nes",
        "croom.nes",
        "Alter_Ego.nes",
        "driar.nes",
        "miedow.nes",
        "yun.nes",
        "novathesquirrel.nes",
        "cheril-the-goddess.nes",
        "SolarWars.nes",
        "Altercation.nes",
    ];

    let mut tested = 0;
    for name in roms {
        let path = Path::new("roms").join(name);
        if !path.exists() {
            eprintln!("skip {name}: missing");
            continue;
        }
        let mut nes = Nes::from_rom(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut audio = Vec::new();
        for _ in 0..300 {
            nes.run_frame(&mut audio);
            audio.clear();
        }

        let fb = nes.framebuffer();
        let first = &fb[0..3];
        let distinct = fb
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|pixel| *pixel != first)
            .count();
        // Altercation's title is just a tiny logo on black until Start.
        let min_pixels = if name == "Altercation.nes" { 20 } else { 100 };
        assert!(
            distinct > min_pixels,
            "{name}: framebuffer looks blank ({distinct} distinct pixels)"
        );
        tested += 1;
        eprintln!(
            "{name}: ok, mapper {} ({}), {distinct} non-backdrop pixels",
            nes.bus.cart.mapper_id,
            nes.bus.cart.mapper_name()
        );
    }

    if tested == 0 {
        eprintln!("skipping homebrew smoke test: no ROMs found in roms/");
    }
}
