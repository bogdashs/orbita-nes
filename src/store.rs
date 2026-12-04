//! Built-in store for freely distributable NES homebrew.
//!
//! The catalog is intentionally limited to homebrew/freeware titles whose
//! authors allow free distribution. Commercial ROMs are never downloaded.

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};

#[derive(Clone, Copy)]
pub struct StoreGame {
    pub id: &'static str,
    pub title: &'static str,
    pub author: &'static str,
    pub genre: &'static str,
    pub players: &'static str,
    pub description: &'static str,
    pub file: &'static str,
    pub mapper: &'static str,
    pub size: u32,
    pub accent: (u8, u8, u8),
}

pub static CATALOG: &[StoreGame] = &[
    StoreGame {
        id: "nova",
        title: "Nova The Squirrel",
        author: "NovaSquirrel",
        genre: "Платформер",
        players: "1 игрок",
        description:
            "Большое приключение белки Новы: яркие миры, способности, боссы и множество секретов.",
        file: "novathesquirrel.nes",
        mapper: "MMC1",
        size: 262_160,
        accent: (98, 220, 255),
    },
    StoreGame {
        id: "tilt",
        title: "Super Tilt Bro.",
        author: "Sylvain Gadrat",
        genre: "Файтинг",
        players: "1–2 игрока",
        description:
            "Платформенный файтинг в духе Smash Bros.: сбивай соперника с арены и не падай сам.",
        file: "super-tilt-bro.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (255, 154, 84),
    },
    StoreGame {
        id: "owlia",
        title: "The Legends of Owlia",
        author: "Gradual Games",
        genre: "Приключение",
        players: "1 игрок",
        description:
            "Приключение в духе классических Zelda: подземелья, предметы, тайны и сражения.",
        file: "owlia.nes",
        mapper: "UxROM",
        size: 524_304,
        accent: (185, 137, 255),
    },
    StoreGame {
        id: "nomolos",
        title: "Nomolos: Storming The Catsle",
        author: "Gradual Games",
        genre: "Платформер",
        players: "1 игрок",
        description:
            "Атмосферный платформер с опасными уровнями, боссами и классическим NES-характером.",
        file: "nomolos.nes",
        mapper: "UxROM",
        size: 524_304,
        accent: (112, 235, 165),
    },
    StoreGame {
        id: "cheril",
        title: "Cheril The Goddess",
        author: "Mojon Twins",
        genre: "Платформер",
        players: "1 игрок",
        description: "Платформер-головоломка о богине Шерил и её путешествии по странным мирам.",
        file: "cheril-the-goddess.nes",
        mapper: "UxROM",
        size: 65_552,
        accent: (255, 120, 180),
    },
    StoreGame {
        id: "miedow",
        title: "Miedow",
        author: "Mojon Twins",
        genre: "Головоломка",
        players: "1 игрок",
        description: "Платформер с мрачной атмосферой, головоломками и аккуратным пиксель-артом.",
        file: "miedow.nes",
        mapper: "CNROM",
        size: 65_552,
        accent: (255, 210, 104),
    },
    StoreGame {
        id: "yun",
        title: "Yun",
        author: "Mojon Twins",
        genre: "Платформер",
        players: "1 игрок",
        description: "Аркадный платформер про девушку Юн: прыжки, враги и поиск выхода.",
        file: "yun.nes",
        mapper: "CNROM",
        size: 65_552,
        accent: (110, 160, 255),
    },
    StoreGame {
        id: "driar",
        title: "Driar",
        author: "Adolfsson, Eriksson",
        genre: "Платформер",
        players: "1 игрок",
        description: "Классический платформер с точным управлением и уровнями, собранными вручную.",
        file: "driar.nes",
        mapper: "MMC1",
        size: 131_088,
        accent: (255, 110, 120),
    },
    StoreGame {
        id: "falling",
        title: "Falling",
        author: "Tragicmuffin",
        genre: "Аркада",
        players: "1 игрок",
        description: "Аркадная головоломка с падающими блоками и простым, но затягивающим ритмом.",
        file: "falling.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (92, 240, 220),
    },
    StoreGame {
        id: "croom",
        title: "Concentration Room",
        author: "Damian Yerrick",
        genre: "Головоломка",
        players: "1 игрок",
        description: "Игра на память: открывай карточки, находи пары и очищай поле.",
        file: "croom.nes",
        mapper: "NROM",
        size: 24_592,
        accent: (255, 170, 110),
    },
    StoreGame {
        id: "thwaite",
        title: "Thwaite",
        author: "Damian Yerrick",
        genre: "Экшен",
        players: "1–2 игрока",
        description: "Аркадная оборона города: сбивай ракеты и не дай разрушить дома.",
        file: "thwaite.nes",
        mapper: "NROM",
        size: 24_592,
        accent: (255, 96, 96),
    },
    StoreGame {
        id: "roboninja",
        title: "Robo-Ninja Climb",
        author: "Nathan Tolbert",
        genre: "Экшен",
        players: "1 игрок",
        description: "Восхождение для робота-ниндзя: цепляйся, прыгай и не сорвись вниз.",
        file: "roboninjaclimb.nes",
        mapper: "CNROM",
        size: 49_168,
        accent: (150, 210, 255),
    },
    StoreGame {
        id: "mega",
        title: "Mega Mountain",
        author: "AdrianMakesGames, pinobatch",
        genre: "Платформер",
        players: "1 игрок",
        description:
            "Восхождение на Мега-гору: платформинг с видом сверху и приятной NES-графикой.",
        file: "megamountain.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (120, 220, 140),
    },
    StoreGame {
        id: "twin",
        title: "Twin Dragons",
        author: "Antoine Gohin",
        genre: "Экшен",
        players: "1 игрок",
        description: "Экшен-платформер с двумя героями, драконами и большими уровнями.",
        file: "twindragons.nes",
        mapper: "UxROM",
        size: 262_160,
        accent: (255, 140, 90),
    },
    StoreGame {
        id: "uwol",
        title: "Super Uwol",
        author: "Mojon Twins",
        genre: "Платформер",
        players: "1 игрок",
        description: "Продолжение приключений Увола: платформинг, монеты и Mojon-юмор.",
        file: "superuwol.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (140, 200, 255),
    },
    StoreGame {
        id: "lunar",
        title: "Lunar Limit",
        author: "Pubby",
        genre: "Шутер",
        players: "1 игрок",
        description: "Вертикальный космический шутер с волнами врагов и напряжённым ритмом.",
        file: "lunarlimit.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (170, 150, 255),
    },
    StoreGame {
        id: "madwizard",
        title: "The Mad Wizard",
        author: "SlyDog Studios",
        genre: "Платформер",
        players: "1 игрок",
        description: "Платформер о безумном волшебнике: башни, ловушки и магические сюрпризы.",
        file: "themadwizard.nes",
        mapper: "UxROM",
        size: 131_088,
        accent: (200, 120, 255),
    },
    StoreGame {
        id: "flappy",
        title: "Flappy Bird",
        author: "Nioreh",
        genre: "Аркада",
        players: "1 игрок",
        description: "Хардкорная NES-версия Flappy Bird: пролетай между трубами и не теряй ритм.",
        file: "flappybird.nes",
        mapper: "NROM",
        size: 24_592,
        accent: (255, 215, 90),
    },
    StoreGame {
        id: "invaders",
        title: "Invaders Must Die",
        author: "Sebastian Mihai",
        genre: "Шутер",
        players: "1 игрок",
        description: "Космический шутер в духе Space Invaders с быстрыми волнами врагов.",
        file: "invaders.nes",
        mapper: "NROM",
        size: 32_784,
        accent: (100, 240, 190),
    },
    StoreGame {
        id: "mguard2",
        title: "Meteor Guard 2",
        author: "SlyDog Studios",
        genre: "Шутер",
        players: "1 игрок",
        description: "Защищай планету от метеоров: короткие сессии и простая аркадная механика.",
        file: "mguard2.nes",
        mapper: "NROM",
        size: 16_400,
        accent: (255, 130, 100),
    },
    StoreGame {
        id: "jogger",
        title: "Midnight Jogger",
        author: "SlyDog Studios",
        genre: "Аркада",
        players: "1 игрок",
        description: "Ночной раннер: беги, уворачивайся от препятствий и держи темп.",
        file: "midnightjogger.nes",
        mapper: "NROM",
        size: 16_400,
        accent: (130, 160, 255),
    },
    StoreGame {
        id: "spacey",
        title: "Spacey McRacey",
        author: "Nathan Tolbert",
        genre: "Гонки",
        players: "1 игрок",
        description: "Весёлые космические гонки с трассами, поворотами и NES-скоростью.",
        file: "spaceymcracey.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (100, 220, 255),
    },
    StoreGame {
        id: "ababol",
        title: "Sir Ababol Remastered",
        author: "Mojon Twins",
        genre: "Платформер",
        players: "1 игрок",
        description: "Платформер о рыцаре Абаболе: переиздание с улучшенной графикой и уровнями.",
        file: "sir-ababol-remastered.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (255, 190, 90),
    },
    StoreGame {
        id: "bootee",
        title: "Bootèe",
        author: "Mojon Twins",
        genre: "Головоломка",
        players: "1 игрок",
        description: "Платформер-головоломка с необычным героем и аккуратными уровнями.",
        file: "bootee.nes",
        mapper: "NROM",
        size: 40_976,
        accent: (190, 255, 140),
    },
    StoreGame {
        id: "ambushed",
        title: "Ambushed",
        author: "SlyDog Studios",
        genre: "Экшен",
        players: "1 игрок",
        description: "Короткий аркадный экшен с перестрелками и волнами противников.",
        file: "ambushed.nes",
        mapper: "NROM",
        size: 16_400,
        accent: (255, 110, 150),
    },
];

pub fn install_dir() -> PathBuf {
    let local = PathBuf::from("roms");
    if local.is_dir() {
        return local;
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        let dir = home.join(".local/share/emdendi/roms");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    let _ = fs::create_dir_all(&local);
    local
}

pub fn path_for(game: &StoreGame) -> PathBuf {
    install_dir().join(game.file)
}

pub fn rom_mapper(path: &Path) -> Option<u16> {
    let mut header = [0u8; 16];
    let mut file = File::open(path).ok()?;
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"NES\x1a" {
        return None;
    }
    let mapper = ((header[7] & 0xF0) as u16) | ((header[6] >> 4) as u16);
    Some(mapper)
}

pub fn valid_rom(path: &Path) -> bool {
    matches!(rom_mapper(path), Some(0..=3))
}

pub fn size_label(bytes: u32) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} МБ", bytes as f32 / (1024.0 * 1024.0))
    } else {
        format!("{} КБ", (bytes + 1023) / 1024)
    }
}

pub enum DownloadMsg {
    Progress {
        index: usize,
        received: u64,
        total: u64,
    },
    Done {
        index: usize,
        path: PathBuf,
    },
    Failed {
        index: usize,
        error: String,
    },
}

pub fn spawn_download(index: usize, game: &'static StoreGame, tx: Sender<DownloadMsg>) {
    thread::spawn(move || {
        let path = path_for(game);
        if valid_rom(&path) {
            let _ = tx.send(DownloadMsg::Done { index, path });
            return;
        }
        let result = download(index, game, &path, &tx);
        match result {
            Ok(()) => {
                let _ = tx.send(DownloadMsg::Done { index, path });
            }
            Err(error) => {
                let _ = tx.send(DownloadMsg::Failed {
                    index,
                    error: format!("{error:#}"),
                });
            }
        }
    });
}

fn download(index: usize, game: &StoreGame, path: &Path, tx: &Sender<DownloadMsg>) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(45))
        .user_agent(concat!("emdendi/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent
        .get(&format!(
            "https://raw.githubusercontent.com/retrobrews/nes-games/master/{0}",
            game.file
        ))
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(code, _) => anyhow!("сервер вернул HTTP {code}"),
            other => anyhow!("сеть недоступна: {other}"),
        })?;

    let total = game.size as u64;
    let part = path.with_extension("nes.part");
    let mut output = File::create(&part).with_context(|| "не удалось создать файл")?;
    let mut reader = response.into_reader();
    let mut buffer = [0u8; 16 * 1024];
    let mut received = 0u64;
    let mut last_report = Instant::now();

    loop {
        let read = reader
            .read(&mut buffer)
            .with_context(|| "ошибка загрузки")?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .with_context(|| "ошибка записи")?;
        received += read as u64;
        if last_report.elapsed() >= Duration::from_millis(70) {
            let _ = tx.send(DownloadMsg::Progress {
                index,
                received,
                total: total.max(received),
            });
            last_report = Instant::now();
        }
    }
    output.flush()?;
    drop(output);

    if received < 16 {
        let _ = fs::remove_file(&part);
        bail!("сервер вернул пустой файл");
    }
    let mut header = [0u8; 16];
    File::open(&part)
        .and_then(|mut file| file.read_exact(&mut header))
        .with_context(|| "не удалось проверить ROM")?;
    if &header[0..4] != b"NES\x1a" {
        let _ = fs::remove_file(&part);
        bail!("сервер вернул не iNES ROM");
    }
    let mapper = ((header[7] & 0xF0) as u16) | ((header[6] >> 4) as u16);
    if mapper > 3 {
        let _ = fs::remove_file(&part);
        bail!("mapper {mapper} пока не поддерживается");
    }

    fs::rename(&part, path).with_context(|| "не удалось сохранить ROM")?;
    let _ = tx.send(DownloadMsg::Progress {
        index,
        received,
        total: received.max(total),
    });
    Ok(())
}
