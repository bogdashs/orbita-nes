[Русский](README.md) · [English](README.en.md)

# Orbita

Универсальная игровая библиотека и лаунчер для Linux со встроенным
NES / Dendy-эмулятором: **Rust + SDL2 + rodio** и отдельный React-интерфейс
в стиле консольной библиотеки. Поддерживаются NES, PS4 (через ShadPS4) и
PC-игры (нативно, через Wine/Proton/umu-run). Название проекта в меню —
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
- Единая библиотека NES / PS4 / PC, бейджи платформ и фильтр по ним.
- Раннеры запуска: встроенное NES-ядро, ShadPS4 и универсальный
  PC/Proton-профиль. Пути и аргументы редактируются в настройках.
- Ручное добавление игр с названием, платформой, путём запуска и обложкой.
- Поиск по библиотеке и каталогу, ленивые обложки и пагинация больших
  коллекций ROM-ов; кэш NES-метаданных по `mtime` + размеру.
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

Дополнительные папки для NES-библиотеки:

```bash
cargo run --release -- --library --library-dir ~/Games/nes
```

По умолчанию NES сканируется из `roms/nes`, `roms/`, `~/roms`, `~/ROMs`,
`~/Games/nes` и `~/.local/share/emdendi/roms`; дополнительно можно задать
`EMDENDI_ROM_PATH` через `:`.

Если браузер не находится, запусти `EMDENDI_UI_NO_BROWSER=1 cargo run --release`
и открой напечатанный локальный URL вручную.

## Библиотека и платформы

Orbita сканирует три платформы и объединяет всё в одной карусели:

| Платформа | Где ищет | Что запускает |
|---|---|---|
| NES | `roms/nes`, `roms/`, `~/Games/nes`, `--library-dir` | встроенное ядро Orbita |
| PS4 | `roms/ps4`, `games/ps4`, `~/Games/ps4` | `eboot.bin` через ShadPS4 |
| PC | `games/pc`, `~/Games/pc` | исполняемый файл, AppImage или `.sh` |

Для PS4 находятся подпапки с `eboot.bin`; из `sce_sys/param.sfo` читаются
`TITLE` и `TITLE_ID`, а `sce_sys/icon0.png` / `pic1.png` используются как
обложка и фон. Для PC сканируются `.sh`, `.exe`, `.AppImage`, `AppRun` и
похожие файлы запуска; рядом можно положить `cover.png` / `icon.png`.

Дополнительные корни задаются через `ORBITA_PS4_PATH` и `ORBITA_PC_PATH`
(разделитель `:`). NES-файлы с нестандартным или неподдерживаемым заголовком
не исчезают из библиотеки: они показываются по имени файла с бейджем
`unverified` и не запускаются, пока формат не станет поддерживаемым.

Игру можно добавить вручную: «Настройки» → «Добавить игру» или меню «•••» →
«Добавить игру вручную». Укажи название, платформу, путь и (необязательно)
обложку. Записи хранятся в `~/.config/orbita/library.json`.

### Раннеры

Конфиг раннеров создаётся автоматически:

```
~/.config/orbita/runners.json
```

Три профиля по умолчанию:

- `nes` — встроенное ядро; пустой путь использует текущий бинарник Orbita.
- `ps4` — `shadps4 -g {rom} -f`.
- `pc` — пустой путь запускает `{rom}` напрямую; для Windows-игр укажи
  `umu-run`, `wine` или `proton` и аргумент `{rom}`.

`{rom}` заменяется на путь к `.nes`, `eboot.bin` или PC-исполняемому файлу;
также поддерживаются `{dir}` и `{title}`. Путь и аргументы редактируются в
«Настройки» → «Раннеры / Платформы». Пример лежит в
[`runners.example.json`](runners.example.json).

Пока внешняя игра запущена, Orbita приостанавливает опрос геймпада и горячие
клавиши, чтобы ввод не дублировался; после закрытия игры управление
возвращается автоматически.

### Источники игр

В «Настройки» → «Источники» можно добавить JSON-источник в формате
Hydra Launcher:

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

`platform` необязателен: если его нет, Orbita определяет платформу по тегам
`PS4` / `PS5`, `NES` / `Dendy` / `Famicom` в названии, иначе считает игру
PC. Список источников хранится в `~/.config/orbita/sources.json`, скачанные
манифесты — в `~/.cache/orbita/sources/<id>.json`. Игры включённых источников
сразу попадают в «Каталог»; вкладка «Игры» показывает только уже скачанные и
локально добавленные игры. Дубли по названию с локальными играми в каталоге
не показываются. В каталоге у игры из источника есть кнопка «Скачать»: она
копирует первую ссылку из `uris` — поддерживаются и `magnet:`, и обычные
`http(s)://`.

Если сайт источника закрыт проверкой бота, скачай манифест вручную и вставь
его содержимое прямо в поле ссылки или нажми «Из JSON-файла». Локальный JSON
добавляется без сетевых запросов.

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
  `~/.config/orbita/settings.json` (старый `emdendi/settings.json` читается
  как fallback; `XDG_CONFIG_HOME` / `ORBITA_CONFIG_DIR` учитываются) и
  применяются при следующем запуске.
- Save states (снимки состояния в любой момент) пока не поддерживаются.

Битые, обрезанные и неподдерживаемые NES-файлы теперь остаются в библиотеке
с пометкой `unverified`. При желании их можно переместить в карантин без
удаления:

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
  ui_server.rs         локальный HTTP API, запуск React-окна и раннеров
  config.rs            пути ~/.config/orbita и атомарная запись JSON
  library.rs           NES/PS4/PC-сканер, кэш, ручная библиотека
  runners.rs           runners.json, шаблоны {rom} и запуск процессов
  sources.rs           Hydra-источники, HTTP, кэш и объединение
  games.rs             NES-обложки и чистка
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
- PS4-игры требуют установленный [ShadPS4](https://github.com/shadps4-emu/shadPS4)
  и указываются путём к `eboot.bin`; образы игр в проект не входят.
- Для Windows-игр нужен `wine`, `proton` или `umu-run`, прописанный в
  PC-раннере.
- Точные mid-scanline эффекты и некоторые blargg PPU/APU тайминги могут
  отличаться.

## ROM-ы и образы игр

В репозитории **нет ROM-файлов, PS4-образов и исполняемых файлов игр**.
Локальные `.nes` исключены через `.gitignore`; тестовые и homebrew-файлы
нужно скачивать самостоятельно из источников, указанных в `roms/README.md`.
Коммерческие игры не входят в проект и не раздаются.

## Лицензия

Код — **GPL-3.0-only**, полный текст в [LICENSE](LICENSE).

Шрифты Noto Sans в `assets/fonts/` распространяются по SIL Open Font
License 1.1 (см. `assets/fonts/LICENSE`). Зависимости Rust и npm имеют
собственные совместимые лицензии.
