# Blargg / NES test ROMs

Downloaded for local validation from
<https://github.com/christopherpow/nes-test-roms> (freely distributed test
ROMs; not commercial games).

| File | Tests |
|---|---|
| `all_instrs.nes` | All 6502 instructions (official + unofficial), 16 groups |
| `official_only.nes` | Official 6502 instruction set, 16 groups |
| `apu_test.nes` | Length counters, frame IRQ, jitter, DMC |
| `ppu_vbl_nmi.nes` | VBlank/NMI timing |
| `sprite_hit_*.nes` | Sprite 0 hit behavior (basics, alignment, corners, flip, clipping, timing) |
| `sprite_overflow_*.nes` | Sprite overflow behavior |

Run them headlessly and inspect the result screen:

```sh
./target/release/emdendi --headless --frames 3600 \
  --screenshot screenshots/test_all_instrs.png roms/tests/all_instrs.nes
```

Current results:

- `official_only.nes` — **All 16 tests passed**.
- `all_instrs.nes` — **All 16 tests passed** (after fixing unstable SHY/SHX/SHA/TAS stores).
- `apu_test.nes` — passes length-counter and frame-IRQ flag tests; stops at the
  odd/even jitter test (APU clock phase is not modelled at that level).
- `ppu_vbl_nmi.nes` — exact VBlank/NMI timing tests still differ because the PPU
  renders per scanline rather than fully dot-level.
