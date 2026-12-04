[English](README.en.md) · [Русский](README.md)

# Orbita

A native NES / Dendy emulator for Linux: **Rust + SDL2 + rodio** with a separate
React interface styled like a console game library. The project name in the menu
is **Orbita**; the folder and binary name remain `emdendi`.

## Features

- MOS 6502 CPU (Ricoh 2A03): official and unofficial opcodes, NMI/IRQ,
  accurate cycles, OAM DMA.
- PPU 2C02: background, palette, sprites, scrolling, sprite 0 hit, overflow,
  VBlank NMI, 256×240 frame.
- APU: two pulse channels, triangle, noise, frame counter, mixer, output via
  rodio.
- Mappers: NROM (0), MMC1 (1), UxROM (2), CNROM (3).
- Headless mode for tests, PNG screenshots and WAV recording.
- **Orbita UI**: a full-screen library with covers, an animated background,
  crossfades and a carousel; a catalog of free homebrew games with downloads.
- Search across the library and catalog, lazy cover generation and pagination
  for large ROM collections.
- Battery-backed `.sav` saves with autosave.
- Keyboard, mouse and gamepad controls (DualShock 4 and other
  GameController-compatible devices).

## Building

You need Rust, SDL2 (dev), ALSA/PulseAudio and a Chromium-compatible browser
(Brave/Chromium) for the interface window.

```bash
# interface: builds into a single inline HTML file
cd ui
npm ci
npm run build
cd ..

cargo build --release
cargo run --release
```

Without a ROM argument, Orbita opens. A specific game can be launched directly:

```bash
cargo run --release -- <game-path>
```

The ready-made `ui/dist/index.html` is already in the repository, so Node is
not required to run without rebuilding the interface. If the `ui/dist` folder
is missing, the Rust server can extract the embedded copy of the UI from the
binary.

Additional library folders:

```bash
cargo run --release -- --library --library-dir ~/Games/nes
```

By default, `roms/`, `~/roms`, `~/ROMs`, `~/Games/nes` and
`~/.local/share/emdendi/roms` are scanned; you can also set
`EMDENDI_ROM_PATH` with `:` as the separator. If the browser cannot be found,
run `EMDENDI_UI_NO_BROWSER=1 cargo run --release` and open the printed local
URL manually.

## Controls

### Library and catalog

| Key / button | Action |
|---|---|
| ← / → | select a game |
| Enter / Cross | launch, download or play |
| Tab / L1 / R1 | switch between Games / Catalog / Settings |
| Esc / Circle | back / exit |
| / or Ctrl+K | search the active tab |
| Share / Select | search |
| mouse | select a card, tab or button |

### In-game

| Key | Action |
|---|---|
| Arrow keys / WASD | D-pad |
| Z | A |
| X | B |
| Enter | Start |
| Shift | Select |
| Space | Pause |
| F2 | Reset |
| F11 | Fullscreen |
| M | Mute |
| Esc | Exit |

Gamepad in-game: stick/D-pad — directional pad, Cross/Square — A,
Circle/Triangle — B, Options — Start, Share — Select.

PS4 pairing (Linux):

```bash
sudo systemctl enable --now bluetooth
bluetoothctl
power on
agent on
default-agent
scan on
# hold PS + Share until the light bar starts flashing
pair XX:XX:XX:XX:XX:XX
trust XX:XX:XX:XX:XX:XX
connect XX:XX:XX:XX:XX:XX
```

If the gamepad is not detected, add your user to the `input` group and log in
again:

```bash
sudo usermod -aG input "$USER"
```

## Homebrew catalog

The Catalog tab is a store for freely distributed homebrew/freeware ROMs only.
The catalog pulls files from the public
[retrobrews/nes-games](https://github.com/retrobrews/nes-games), validates the
iNES header and supported mapper, and displays the author and license status.
Commercial games are neither downloaded nor distributed.

Downloads run in the background into `roms/` (or
`~/.local/share/emdendi/roms` if the folder does not exist); once installed,
the game appears in the library immediately. Covers are cached in
`~/.cache/emdendi/covers/`.

## Saves, settings and cleanup

- Battery-backed saves work for cartridges with a battery. Files live in
  `~/.local/share/emdendi/saves/<rom>-<hash>.sav`; override the directory with
  `EMDENDI_SAVE_DIR`.
- Autosave runs every 30 seconds and on exit.
- The Sound and Fullscreen toggles are stored in
  `~/.config/emdendi/settings.json` (`XDG_CONFIG_HOME` / `EMDENDI_CONFIG_DIR`
  are honored) and restored on the next launch.
- Save states (instant snapshots) are not implemented yet.

Invalid, truncated and unsupported-mapper ROMs are automatically excluded from
the library. Move them to quarantine without deleting:

```bash
cargo run --release -- --cleanup-roms
```

Quarantine: `~/.local/share/emdendi/quarantine`. For custom folders:

```bash
cargo run --release -- --cleanup-roms --library-dir /path/to/roms
```

## Headless mode

```bash
# 300 frames, PNG of the last frame
./target/release/emdendi --headless --frames 300 --screenshot out.png <game-path>

# record APU audio to WAV
./target/release/emdendi --headless --frames 600 --wav out.wav <game-path>

# press Start on frames 60–75 and 150–165
./target/release/emdendi --headless --frames 300 --start --screenshot out.png <game-path>
```

## Tests

```bash
cargo test
```

`tests/nestest.rs` runs the nestest CPU test and compares
PC/A/X/Y/P/SP/cycles against the reference log across all 8,991 instructions,
including unofficial opcodes.

## Architecture

```
src/
  main.rs              SDL2 game window, input, frame loop
  ui_server.rs         local HTTP API and React window launcher
  games.rs             ROM scanning, covers, cleanup
  saves.rs             battery-save paths and storage
  store.rs             freeware catalog and downloads
  audio.rs             rodio stream and ring buffer
  headless.rs          frame runner + PNG/WAV
  nes/
    cpu.rs             6502
    ppu.rs             2C02
    apu.rs             2A03
    bus.rs             memory map, controllers, DMA
    cartridge.rs       iNES/NES 2.0, mappers
ui/
  src/App.jsx          Orbita React interface
  src/styles.css       visual system
  inline.mjs           bundles the UI into a single HTML file for file://
tests/
```

The interface runs in a separate Chromium (Brave/Chromium) process in
`--app --kiosk` mode; the Rust server exposes a small local API, while the
heavy UI is loaded from a local inline HTML file. This makes it possible to use
React/CSS without WebKitGTK and keeps the library window separate from the SDL
game window.

## Limitations

- NTSC 60 Hz only; Dendy/PAL 50 Hz mode is not implemented yet.
- No DMC channel, MMC3 or other mappers.
- No save states; battery-backed `.sav` saves are supported.
- Exact mid-scanline effects and some blargg PPU/APU timings may differ.

## ROMs

The repository contains **no ROM files**. Local `.nes` files are excluded via
`.gitignore`; test and homebrew files must be downloaded separately from the
sources listed in `roms/README.md`. Commercial games are not part of the
project and are not distributed.

## License

The code is **GPL-3.0-only**, full text in [LICENSE](LICENSE).

Noto Sans fonts in `assets/fonts/` are distributed under the SIL Open Font
License 1.1 (see `assets/fonts/LICENSE`). Rust and npm dependencies have their
own compatible licenses.
