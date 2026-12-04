[Русский](README.md) · [English](README.en.md)

# Orbita

Нативный эмулятор NES / Dendy для Linux: **Rust + SDL2 + rodio** и отдельный
React-интерфейс в стиле консольной библиотеки. Название проекта в меню —
**Orbita**; имя папки и бинарника осталось `emdendi`.

## Возможности

- CPU MOS 6502 (Ricoh 2A03): официальные и неофициальные опкоды, NMI/IRQ,
  корректные циклы, OAM DMA.
- PPU 2C02: фон, палитра, спрайты, скроллинг, sprite 0 hit, overflow,
  VBlank NMI, кадр 256×240.
- APU: два pulse-канала, triangle, noise, frame counter, микшер, вывод через
  rodio.
- Мапперы: NROM (0), MMC1 (1), UxROM (2), CNROM (3).
- Headless-режим для тестов, PNG-скриншотов и записи WAV.
- **Orbita UI**: полноэкранная библиотека с обложками, живым фоном,
  кроссфейдами и каруселью; каталог бесплатных homebrew-игр с загрузкой.
- Поиск по библиотеке и каталогу, ленивые обложки и пагинация больших
  коллекций ROM-ов.
- Батарейные сохранения `.sav` с автосейвом.
- Управление клавиатурой, мышью и геймпадом (DualShock 4 и другие
  GameController-совместимые устройства).

## Сборка

Нужны Rust, SDL2 (dev), ALSA/PulseAudio и Chromium-совместимый браузер
(Brave/Chromium) для окна интерфейса.

```bash
# интерфейс: собирается в один inline HTML
cd ui
npm ci
npm run build
cd ..

cargo build --release
cargo run --release
```

Без ROM-аргумента открывается Orbita. Конкретную игру можно запустить сразу:

```bash
cargo run --release -- roms/falling.nes
```

Готовый `ui/dist/index.html` уже лежит в репозитории, поэтому для запуска
без пересборки интерфейса Node не обязателен. Rust-сервер умеет извлекать
встроенную копию UI из бинарника, если папка `ui/dist` отсутствует.

Дополнительные папки для библиотеки:

```bash
cargo run --release -- --library --library-dir ~/Games/nes
```

По умолчанию сканируются `roms/`, `~/roms`, `~/ROMs`, `~/Games/nes` и
`~/.local/share/emdendi/roms`; ещё можно задать `EMDENDI_ROM_PATH` через `:`.
Если браузер не находится, запусти `EMDENDI_UI_NO_BROWSER=1 cargo run --release`
и открой напечатанный локальный URL вручную.

## Управление

### Библиотека и каталог

| Клавиша / кнопка | Действие |
|---|---|
| ← / → | выбрать игру |
| Enter / Cross | запустить, скачать или играть |
| Tab / L1 / R1 | переключить «Игры» / «Каталог» / «Настройки» |
| Esc / Circle | назад / выход |
| / или Ctrl+K | поиск по активной вкладке |
| Share / Select | поиск |
| мышь | выбрать карточку, вкладку или кнопку |

### В игре

| Клавиша | Действие |
|---|---|
| Стрелки / WASD | D-pad |
| Z | A |
| X | B |
| Enter | Start |
| Shift | Select |
| Space | Пауза |
| F2 | Reset |
| F11 | Фуллскрин |
| M | Mute |
| Esc | Выход |

Геймпад в игре: стик/D-pad — крестовина, Cross/Square — A, Circle/Triangle —
B, Options — Start, Share — Select.

Пейринг PS4 (Linux):

```bash
sudo systemctl enable --now bluetooth
bluetoothctl
power on
agent on
default-agent
scan on
# зажми PS + Share, пока полоска не замигает
pair XX:XX:XX:XX:XX:XX
trust XX:XX:XX:XX:XX:XX
connect XX:XX:XX:XX:XX:XX
```

Если геймпад не виден, добавь пользователя в группу `input` и перелогинься:

```bash
sudo usermod -aG input "$USER"
```

## Каталог homebrew

Вкладка «Каталог» — это магазин только свободно распространяемых
homebrew/freeware ROM-ов. Каталог берёт файлы из публичного
[retrobrews/nes-games](https://github.com/retrobrews/nes-games), проверяет
iNES-заголовок и поддерживаемый маппер, показывает автора и лицензионный
статус. Коммерческие игры не скачиваются и не распространяются.

Загрузки идут в фоне в `roms/` (или `~/.local/share/emdendi/roms`, если
папки нет), после установки игра сразу появляется в библиотеке.
Обложки кэшируются в `~/.cache/emdendi/covers/`.

## Сохранения, настройки и чистка

- Батарейные сохранения работают для картриджей с батареей. Файлы лежат в
  `~/.local/share/emdendi/saves/<rom>-<hash>.sav`; путь можно переопределить
  через `EMDENDI_SAVE_DIR`.
- Автосохранение — каждые 30 секунд и при выходе из игры.
- Настройки «Звук» и «Полный экран» сохраняются в
  `~/.config/emdendi/settings.json` (`XDG_CONFIG_HOME` / `EMDENDI_CONFIG_DIR`
  учитываются) и применяются при следующем запуске.
- Save states (снимки состояния в любой момент) пока не поддерживаются.

Нерабочие, битые и неподдерживаемые mapper-ы автоматически не попадают в
библиотеку. Переместить их в карантин без удаления:

```bash
cargo run --release -- --cleanup-roms
```

Карантин: `~/.local/share/emdendi/quarantine`. Для отдельных папок:

```bash
cargo run --release -- --cleanup-roms --library-dir /path/to/roms
```

## Headless-режим

```bash
# 300 кадров, PNG последнего кадра
./target/release/emdendi --headless --frames 300 --screenshot out.png roms/croom.nes

# записать звук APU в WAV
./target/release/emdendi --headless --frames 600 --wav out.wav roms/falling.nes

# нажать Start на 60–75 и 150–165 кадрах
./target/release/emdendi --headless --frames 300 --start --screenshot out.png roms/falling.nes
```

## Тесты

```bash
cargo test
```

`tests/nestest.rs` прогоняет `nestest.nes` и сверяет
PC/A/X/Y/P/SP/циклы с эталонным логом на всех 8991 инструкциях, включая
неофициальные опкоды.

## Архитектура

```
src/
  main.rs              SDL2-окно игры, ввод, цикл кадров
  ui_server.rs         локальный HTTP API и запуск React-окна
  games.rs             сканирование ROM, обложки, чистка
  saves.rs             пути и каталог battery-сохранений
  store.rs             каталог freeware и загрузки
  audio.rs             rodio-поток и кольцевой буфер
  headless.rs          прогон кадров + PNG/WAV
  nes/
    cpu.rs             6502
    ppu.rs             2C02
    apu.rs             2A03
    bus.rs             карта памяти, контроллеры, DMA
    cartridge.rs       iNES/NES 2.0, мапперы
ui/
  src/App.jsx          React-интерфейс Orbita
  src/styles.css       визуальная система
  inline.mjs           сборка UI в один HTML для file://
tests/
```

Интерфейс работает в отдельном процессе Chromium (Brave/Chromium) в режиме
`--app --kiosk`; Rust-сервер отдаёт небольшой локальный API, а тяжёлый UI
загружается из локального inline HTML. Это позволяет использовать React/CSS
без WebKitGTK и не смешивать окно библиотеки с SDL-окном игры.

## Ограничения

- Только NTSC 60 Гц; режим Dendy/PAL 50 Гц пока не реализован.
- Нет DMC-канала, MMC3 и других мапперов.
- Нет save states; батарейные `.sav` сохранения поддерживаются.
- Точные mid-scanline эффекты и некоторые blargg PPU/APU тайминги могут
  отличаться.

## ROM-ы

В репозитории **нет ROM-файлов**. Локальные `.nes` исключены через
`.gitignore`; тестовые и homebrew-файлы нужно скачивать самостоятельно из
источников, указанных в `roms/README.md`. Коммерческие игры не входят в
проект и не раздаются.

## Лицензия

Код — **GPL-3.0-only**, полный текст в [LICENSE](LICENSE).

Шрифты Noto Sans в `assets/fonts/` распространяются по SIL Open Font
License 1.1 (см. `assets/fonts/LICENSE`). Зависимости Rust и npm имеют
собственные совместимые лицензии.
