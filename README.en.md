[English](README.en.md) · [Русский](README.md)

# Orbita

A universal game library and launcher for Linux with a built-in NES / Dendy
emulator: **Rust + SDL2 + rodio** with a separate React interface styled like a
console library. NES, PS4 (via ShadPS4) and PC games (native, Wine, Proton or
umu-run) live in one library. The project name in the menu is **Orbita**; the
folder and binary name remain `emdendi`.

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
- Embedded BitTorrent client: magnet links from Hydra sources download with
  progress and require no external program.
- A Storage tab with disk usage and deletion for games, repacks and unfinished
  downloads.
- One NES / PS4 / PC library with platform badges and a platform filter.
- Launch runners: the built-in NES core, ShadPS4 and a generic PC/Proton
  profile. Paths and arguments are editable in Settings.
- Add games manually with a title, platform, launch path and cover.
- Search across the library and catalog, lazy cover generation and pagination
  for large ROM collections; NES metadata is cached by `mtime` + size.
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

Additional NES library folders:

```bash
cargo run --release -- --library --library-dir ~/Games/nes
```

By default NES files are scanned from `roms/nes`, `roms/`, `~/roms`, `~/ROMs`,
`~/Games/nes` and `~/.local/share/emdendi/roms`; you can also set
`EMDENDI_ROM_PATH` with `:` as the separator. If the browser cannot be found,
run `EMDENDI_UI_NO_BROWSER=1 cargo run --release` and open the printed local
URL manually.

## Library and platforms

Orbita scans three platforms and merges them into one carousel:

| Platform | Scan roots | Launch target |
|---|---|---|
| NES | `roms/nes`, `roms/`, `~/Games/nes`, `--library-dir` | built-in Orbita core |
| PS4 | `roms/ps4`, `games/ps4`, `~/Games/ps4` | `eboot.bin` via ShadPS4 |
| PC | `games/pc`, `~/Games/pc` | executable, AppImage or `.sh` |

For PS4, folders containing `eboot.bin` are discovered; `TITLE` and `TITLE_ID`
are read from `sce_sys/param.sfo`, while `sce_sys/icon0.png` / `pic1.png` are
used as the cover and background. For PC, Orbita scans `.sh`, `.exe`,
`.AppImage`, `AppRun` and similar launchers; a `cover.png` / `icon.png` next to
the game is used as art.

Extra roots can be set with `ORBITA_PS4_PATH` and `ORBITA_PC_PATH` (`:`
separator). NES files with an unusual or unsupported header are not dropped:
they appear under their filename with an `unverified` badge and are not
launched until the format is supported.

Add a game manually from Settings → Add Game or the `•••` menu → Add Game.
Provide a title, platform, launch path and an optional cover. Entries are stored
in `~/.config/orbita/library.json`.

### Runners

The runner config is created automatically:

```
~/.config/orbita/runners.json
```

Three profiles ship by default:

- `nes` — built-in core; an empty path uses the current Orbita binary.
- `ps4` — `shadps4 -g {rom} -f`.
- `pc` — an empty path executes `{rom}` directly; for Windows games set
  `umu-run`, `wine` or `proton` and pass `{rom}`.

`{rom}` expands to the `.nes` file, `eboot.bin` or PC executable. `{dir}` and
`{title}` are also supported. Edit the path and arguments in Settings →
Runners / Platforms. See [`runners.example.json`](runners.example.json).

### Installing repacks

For Windows repacks Orbita uses GE-Proton and `umu-launcher`
(`scripts/orbita-pc-runner.sh`, installed as
`~/.local/share/orbita/orbita-pc.sh`). The installer runs in a **disposable
prefix** at `~/.cache/orbita/tmp_prefix_<game_id>` and cannot damage the game
environment. After installation the runner force-stops wineserver, moves the
installed folder from `drive_c` into `games/pc` (paths on `Z:` stay in place)
and removes the temporary prefix. The game then starts in a fresh clean main
prefix.

- `PROTON_NO_ESYNC=1` and `PROTON_NO_FSYNC=1`, so XTool/ISDone and other
  multithreaded unpackers do not corrupt files;
- `WINEDLLOVERRIDES="dxgi,d3d11,d3d10core,d3d9=b"` keeps the installer window
  on GDI instead of DXVK;
- `GAMEID=0`, `PROTON_LOG=0` for umu-run;
- after the installer exits the runner waits for the whole prefix
  (`wineserver -w`), runs `wineserver -k`, moves the game and deletes the
  temporary prefix; Orbita scans `games/pc`, and for `Z:` installs uses the
  saved install-result paths.

The runner is not tied to specific install folders such as `C:\Games` or
`C:\GOG Games`. The installer gets `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART
/SP-` and `/DIR=C:\OrbitaTarget`; a snapshot of `drive_c` is taken before the
install and diffed afterwards. Every new folder containing a main `.exe` is
moved into `games/pc`, while containers such as `Games` or `Program Files` are
expanded down to the actual game folder. If `innoextract` is installed and
`setup.exe` is a regular Inno Setup (including GOG), the game is extracted
without Wine. If nothing is found, the temporary prefix is kept so installed
files are not lost.

The installed game then launches in the normal game profile with DXVK/VKD3D
and esync/fsync. If `umu-run` is absent, the runner falls back to plain
`proton run`. Put it at `~/.local/share/orbita/umu/umu-run` (the GitHub
zipapp from Open-Wine-Components).

If `/proc/sys/vm/max_map_count` is below `1048576`, launching an installer
shows a warning that heavy repacks may fail while unpacking.

When scanning `games/pc` Orbita picks the main `.exe`: service files
(`crashpad_handler*.exe`, `setup*.exe`, `unins*.exe`, redistributables) are
skipped, and suspicious ones (`*launcher*`, `*updater*`, `*server*`, tiny
files) get a red `exe !` badge.

While an external game is running, Orbita pauses gamepad polling and hotkeys so
input is not duplicated; controls resume automatically when the game exits.

### Game sources

Settings → Sources accepts Hydra Launcher JSON sources:

```json
{
  "name": "My source",
  "downloads": [
    {
      "title": "[PS4] Bloodborne",
      "platform": "ps4",
      "uris": ["magnet:?xt=urn:btih:..."],
      "fileSize": "30 GB",
      "uploadDate": "2025-01-01"
    }
  ]
}
```

`platform` is optional: without it Orbita infers the platform from `PS4` / `PS5`,
`NES` / `Dendy` / `Famicom` tags in the title, otherwise treating the game as
PC. Sources are stored in `~/.config/orbita/sources.json`; downloaded manifests
are cached in `~/.cache/orbita/sources/<id>.json`. Games from enabled sources
appear in the Catalog; the Games tab shows only downloaded and locally added
games. Titles that already exist locally are not duplicated in the catalog.
In the catalog and on the Games tab, a source game has a Download button:
`magnet:` links are fetched by the embedded BitTorrent client (DHT and
trackers, no external program needed), while direct HTTPS links use the
built-in HTTP downloader. Files are saved to `games/pc`, `roms/ps4` or
`roms/nes`; archives are unpacked automatically and the game is added to the
local library after validation. While downloading, Cancel pauses the transfer
and keeps the partial files; Continue resumes from the same point within the
current Orbita session.

FitGirl-style repacks with `setup.exe` appear in Games with a "Репак" badge and
an Install button. When the installer exits, Orbita rescans Wine/Proton prefixes
and adds the installed game automatically; the normal Play button then launches
it. Portable builds (archives or folders without an installer) are unpacked and
launched immediately.

If the source host has a bot check, download the manifest manually and paste its
contents into the source field, or use the "From JSON file" button. Local JSON
needs no network access.

The **"Free PC source"** button adds a bundled Hydra manifest with the
open-source game Teeworlds. The downloader fetches the archive, extracts it to
`games/pc` (PC) or `roms/ps4` (PS4), validates a launcher / `eboot.bin`, and adds
the game to the local library. Offline downloads are limited to magnet links and
direct HTTPS links from GitHub / GitLab / Codeberg; arbitrary HTTP mirrors remain
external links. Seeding stops as soon as a torrent finishes.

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
  `~/.config/orbita/settings.json` (the old `emdendi/settings.json` is read as
  a fallback; `XDG_CONFIG_HOME` / `ORBITA_CONFIG_DIR` are honored) and restored
  on the next launch.
- Save states (instant snapshots) are not implemented yet.

Invalid, truncated and unsupported NES files remain in the library with an
`unverified` badge. They can be moved to quarantine without deleting:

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
  ui_server.rs         local HTTP API, React window and runner dispatch
  config.rs            ~/.config/orbita paths and atomic JSON writes
  library.rs           NES/PS4/PC scanner, cache, manual library
  runners.rs           runners.json, {rom} templates and process launch
  sources.rs           Hydra sources, HTTP, cache and merging
  torrent.rs           embedded BitTorrent downloader for magnet links
  games.rs             NES covers and cleanup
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
- PS4 games require an installed
  [ShadPS4](https://github.com/shadps4-emu/shadPS4) and are added by their
  `eboot.bin`; game images are not part of the project.
- Windows games need `wine`, `proton` or `umu-run`, configured in the PC runner.
- Exact mid-scanline effects and some blargg PPU/APU timings may differ.

## ROMs and game images

The repository contains **no ROM files, PS4 game images or game
executables**. Local `.nes` files are excluded via `.gitignore`; test and
homebrew files must be downloaded separately from the sources listed in
`roms/README.md`. Commercial games are not part of the project and are not
distributed.

## License

The code is **GPL-3.0-only**, full text in [LICENSE](LICENSE).

Noto Sans fonts in `assets/fonts/` are distributed under the SIL Open Font
License 1.1 (see `assets/fonts/LICENSE`). Rust and npm dependencies have their
own compatible licenses.
