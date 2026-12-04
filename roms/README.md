# Test / Homebrew NES ROMs

These ROMs were downloaded for local NES emulator testing and development
(cpu/ppu/apu/mapper coverage). All are freely distributed homebrew or
test ROMs — no commercial games are included. They are kept locally only
and are **not redistributed** with this project.

## Sources

- nestest ROM + reference log:
  <https://github.com/christopherpow/nes-test-roms>
  - <https://raw.githubusercontent.com/christopherpow/nes-test-roms/master/other/nestest.nes>
  - <https://raw.githubusercontent.com/christopherpow/nes-test-roms/master/other/nestest.log>
- Homebrew games: <https://github.com/retrobrews/nes-games>
  - `https://raw.githubusercontent.com/retrobrews/nes-games/master/<filename>`
- Alter Ego by Shiru:
  <https://shiru.untergrund.net/files/nes/alter_ego.zip>
- Solar Wars 2001 by Chris Covell (freeware tank game):
  <https://www.zophar.net/pdroms/nes/solar-wars.html>
- Altercation by The Doc (name-your-own-price tank game):
  <https://scottthephd.itch.io/altercation>

Note: the retrobrews repository states its ROMs are approved for free
distribution on that site/project only; obtain them from the source above
rather than copying them from here.

## Mapper table

| File | Title | Author | Mapper | Board | PRG | CHR |
|------|-------|--------|--------|-------|-----|-----|
| `nestest.nes` | nestest (CPU test) | kevtris / christopherpow | 0 | NROM | 16 KiB | 8 KiB |
| `falling.nes` | Falling | Tragicmuffin (Jesse Williams) | 0 | NROM | 32 KiB | 8 KiB |
| `croom.nes` | Concentration Room | Damian Yerrick (pinobatch) | 0 | NROM | 16 KiB | 8 KiB |
| `driar.nes` | Driar | Adolfsson, Eriksson | 1 | MMC1 | 128 KiB | 0 (CHR RAM) |
| `miedow.nes` | Miedow (Cheril's Nightmares) | Mojon Twins | 3 | CNROM | 32 KiB | 32 KiB |
| `yun.nes` | Yun | Mojon Twins | 3 | CNROM | 32 KiB | 32 KiB |
| `novathesquirrel.nes` | Nova The Squirrel | NovaSquirrel | 1 | MMC1 | 256 KiB | 0 (CHR RAM) |
| `cheril-the-goddess.nes` | Cheril The Goddess | Mojon Twins | 2 | UxROM | 64 KiB | 0 (CHR RAM) |
| `Alter_Ego.nes` | Alter Ego | Shiru (Denis Grachev) | 0 | NROM | 32 KiB | 8 KiB |
| `SolarWars.nes` | Solar Wars 2001 | Chris Covell / CMC Games | 3 | CNROM | 32 KiB | 32 KiB |
| `Altercation.nes` | Altercation | The Doc | 0 | NROM | 32 KiB | 8 KiB |

Mapper number is computed from the iNES header as
`(byte7 & 0xF0) | (byte6 >> 4)`.

Additional CPU/PPU/APU test ROMs (Blargg) live in `roms/tests/`; see
`roms/tests/README.md` for the list and current results.

## Verification

Every `.nes` file starts with the iNES magic `4E 45 53 1A`
(`NES\x1a`). `nestest.log` is non-empty and its first line begins at
`C000`:

```
C000  4C F5 C5  JMP $C5F5                       A:00 X:00 Y:00 P:24 SP:FD PPU:  0, 21 CYC:7
```

Sizes and headers can be re-checked with:

```sh
python3 - <<'EOF'
import glob
for p in sorted(glob.glob("*.nes")):
    d = open(p, "rb").read()
    m = (d[7] & 0xF0) | (d[6] >> 4)
    print(p, len(d), d[:4].hex(" ").upper(), "mapper", m)
EOF
```
