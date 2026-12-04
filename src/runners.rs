//! Configurable game runners.
//!
//! Three profiles ship by default: the built-in NES core, ShadPS4, and a
//! generic PC/Proton launcher. Paths and argument templates are editable both
//! in `runners.json` and in Settings → Runners / Platforms.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::config;
use crate::library::{GameInfo, Platform};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Runner {
    pub id: String,
    pub label: String,
    pub platform: Platform,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub description: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunnerConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub runners: Vec<Runner>,
}

fn default_version() -> u32 {
    1
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            version: default_version(),
            runners: defaults(),
        }
    }
}

pub fn defaults() -> Vec<Runner> {
    vec![
        Runner {
            id: "nes".into(),
            label: "Orbita NES Core".into(),
            platform: Platform::Nes,
            path: String::new(),
            args: vec!["{rom}".into()],
            builtin: true,
            enabled: true,
            description: "Встроенное ядро Orbita. Пустой путь использует текущий бинарник; \
                          аргументы добавляются после внутренних флагов."
                .into(),
        },
        Runner {
            id: "ps4".into(),
            label: "ShadPS4".into(),
            platform: Platform::Ps4,
            path: "shadps4".into(),
            args: vec!["-g".into(), "{rom}".into(), "-f".into()],
            builtin: false,
            enabled: true,
            description: "Внешний эмулятор PS4. {rom} — путь к eboot.bin игры.".into(),
        },
        Runner {
            id: "pc".into(),
            label: "PC / Proton".into(),
            platform: Platform::Pc,
            path: String::new(),
            args: Vec::new(),
            builtin: false,
            enabled: true,
            description: "Нативный запуск или обёртка (wine, umu-run, proton). \
                          Пустой путь запускает {rom} напрямую."
                .into(),
        },
    ]
}

pub fn config_path() -> PathBuf {
    config::path("runners.json")
}

pub fn load() -> RunnerConfig {
    let path = config_path();
    let mut runner_config = match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<RunnerConfig>(&text) {
            Ok(config) => config,
            Err(error) => {
                eprintln!("runners: cannot parse {}: {error}", path.display());
                RunnerConfig::default()
            }
        },
        Err(_) => RunnerConfig::default(),
    };
    normalize(&mut runner_config);
    if !path.exists() {
        if let Err(error) = save(&runner_config) {
            eprintln!("runners: cannot create {}: {error:#}", path.display());
        }
    }
    runner_config
}

pub fn save(runner_config: &RunnerConfig) -> Result<()> {
    config::write_json_atomic(&config_path(), runner_config)
}

pub fn normalize(runner_config: &mut RunnerConfig) {
    runner_config.version = default_version();
    let mut ids = HashSet::new();
    for (index, runner) in runner_config.runners.iter_mut().enumerate() {
        runner.id = runner.id.trim().to_string();
        if runner.id.is_empty() {
            runner.id = format!("{}-{}", runner.platform.as_str(), index + 1);
        }
        let mut id = runner.id.clone();
        let mut suffix = 2;
        while !ids.insert(id.clone()) {
            id = format!("{}-{suffix}", runner.id);
            suffix += 1;
        }
        runner.id = id;
        runner.label = runner.label.trim().to_string();
        if runner.label.is_empty() {
            runner.label = format!("{} runner", runner.platform.label());
        }
        runner.path = runner.path.trim().to_string();
        runner.args = runner
            .args
            .iter()
            .map(|argument| argument.trim_end_matches('\r').to_string())
            .collect();
    }
    let defaults = defaults();
    for fallback in defaults {
        if !runner_config
            .runners
            .iter()
            .any(|runner| runner.platform == fallback.platform)
        {
            runner_config.runners.push(fallback);
        }
    }
}

pub fn for_platform(runner_config: &RunnerConfig, platform: Platform) -> Option<Runner> {
    runner_config
        .runners
        .iter()
        .find(|runner| runner.enabled && runner.platform == platform)
        .cloned()
        .or_else(|| {
            RunnerConfig::default()
                .runners
                .into_iter()
                .find(|runner| runner.platform == platform)
        })
}

pub fn is_available(runner: &Runner) -> bool {
    if runner.builtin {
        return true;
    }
    let path = runner.path.trim();
    if path.is_empty() {
        // Empty PC path means "run the game executable directly".
        return runner.platform == Platform::Pc;
    }
    if path.contains("{rom}") {
        return true;
    }
    resolve_command(path).is_some()
}

fn resolve_command(command: &str) -> Option<PathBuf> {
    let raw = Path::new(command);
    if command.contains('/') {
        return raw.is_file().then(|| raw.to_path_buf());
    }
    let path_var = env::var_os("PATH")?;
    env::split_paths(&path_var)
        .map(|dir| dir.join(command))
        .find(|candidate| candidate.is_file())
}

fn expand(template: &str, rom: &str, root: &str, title: &str) -> String {
    template
        .replace("{rom}", rom)
        .replace("{dir}", root)
        .replace("{title}", title)
}

/// Build a command for a game. `{rom}` is always the launch target:
/// an NES file, a PS4 `eboot.bin`, or a PC executable/script.
pub fn build_command(
    runner: &Runner,
    game: &GameInfo,
    scale: u32,
    fullscreen: bool,
    mute: bool,
) -> Result<Command> {
    let rom_path = game
        .path
        .canonicalize()
        .unwrap_or_else(|_| game.path.clone());
    let rom = rom_path.to_string_lossy().to_string();
    let root = if game.root.is_dir() {
        game.root.clone()
    } else {
        game.path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let root = root.canonicalize().unwrap_or(root);
    let root_text = root.to_string_lossy().to_string();
    let mut command;

    if runner.builtin && runner.path.trim().is_empty() {
        let exe = env::current_exe().context("cannot locate emulator binary")?;
        command = Command::new(exe);
        command.arg("--scale").arg(scale.to_string());
        if fullscreen {
            command.arg("--fullscreen");
        }
        if mute {
            command.arg("--mute");
        }
        let args: Vec<String> = runner
            .args
            .iter()
            .map(|argument| expand(argument, &rom, &root_text, &game.title))
            .collect();
        for argument in &args {
            command.arg(argument);
        }
        if !args.iter().any(|argument| argument == &rom) {
            command.arg(&rom_path);
        }
    } else {
        let raw_path = runner.path.trim();
        let binary = if raw_path.is_empty() {
            rom.clone()
        } else {
            expand(raw_path, &rom, &root_text, &game.title)
        };
        let resolved = if binary.contains('/') {
            let path = PathBuf::from(&binary);
            if !path.is_file() {
                bail!(
                    "бинарник раннера «{}» не найден: {}. Укажи путь в Настройках → Раннеры / Платформы",
                    runner.label,
                    path.display()
                );
            }
            path
        } else {
            resolve_command(&binary).with_context(|| {
                format!(
                    "раннер «{}» не найден: {}. Укажи путь в Настройках → Раннеры / Платформы",
                    runner.label, binary
                )
            })?
        };
        command = Command::new(resolved);
        let args: Vec<String> = runner
            .args
            .iter()
            .map(|argument| expand(argument, &rom, &root_text, &game.title))
            .collect();
        for argument in &args {
            command.arg(argument);
        }
        if game.platform == Platform::Nes
            && !runner
                .args
                .iter()
                .any(|argument| argument.contains("{rom}"))
        {
            command.arg(&game.path);
        }
    }

    if let Some(prefix) = game.proton_prefix.as_deref() {
        command.env("ORBITA_PROTON_PREFIX", prefix);
    }
    command.env("ORBITA_GAME_ID", &game.id);
    if game.installer {
        command.env("ORBITA_INSTALLER", "1");
    } else {
        command.env_remove("ORBITA_INSTALLER");
    }
    if root.is_dir() {
        command.current_dir(root);
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_default_runner_per_platform() {
        let config = RunnerConfig::default();
        for platform in [Platform::Nes, Platform::Ps4, Platform::Pc] {
            assert_eq!(
                config
                    .runners
                    .iter()
                    .filter(|runner| runner.platform == platform)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn placeholders_are_expanded() {
        assert_eq!(
            expand(
                "-g {rom} --dir={dir} \"{title}\"",
                "/games/x/eboot.bin",
                "/games/x",
                "Game"
            ),
            "-g /games/x/eboot.bin --dir=/games/x \"Game\""
        );
    }

    #[test]
    fn normalization_restores_missing_platforms() {
        let mut config = RunnerConfig {
            version: 1,
            runners: vec![Runner {
                id: "custom".into(),
                label: "Custom".into(),
                platform: Platform::Pc,
                path: "/usr/bin/umu-run".into(),
                args: vec!["{rom}".into()],
                builtin: false,
                enabled: true,
                description: String::new(),
            }],
        };
        normalize(&mut config);
        assert!(config
            .runners
            .iter()
            .any(|runner| runner.platform == Platform::Nes));
        assert!(config
            .runners
            .iter()
            .any(|runner| runner.platform == Platform::Ps4));
        assert!(config.runners.iter().any(|runner| runner.id == "custom"));
    }
}

#[cfg(test)]
mod command_tests {
    use super::*;
    use std::path::PathBuf;

    fn game(platform: Platform, path: PathBuf) -> GameInfo {
        let root = path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        GameInfo {
            id: "test".into(),
            title: "Test Game".into(),
            platform,
            path,
            root,
            cover: None,
            background: None,
            size_kb: 1,
            unverified: false,
            manual: false,
            runner: None,
            serial: None,
            mapper_id: None,
            mapper_name: None,
            prg_kb: 0,
            chr_kb: 0,
            battery: false,
            installer: false,
            incomplete: false,
            launch_flags: Vec::new(),
            proton_prefix: None,
        }
    }

    fn runner(platform: Platform) -> Runner {
        RunnerConfig::default()
            .runners
            .into_iter()
            .find(|runner| runner.platform == platform)
            .unwrap()
    }

    #[test]
    fn builtin_nes_adds_flags_and_rom() {
        let game = game(Platform::Nes, PathBuf::from("/tmp/orbita-game.nes"));
        let command = build_command(&runner(Platform::Nes), &game, 4, true, true).unwrap();
        let args: Vec<String> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().to_string())
            .collect();
        assert!(args.contains(&"--scale".to_string()));
        assert!(args.contains(&"4".to_string()));
        assert!(args.contains(&"--fullscreen".to_string()));
        assert!(args.contains(&"--mute".to_string()));
        assert!(args
            .iter()
            .any(|argument| argument.ends_with("orbita-game.nes")));
        assert_eq!(
            command.get_program(),
            std::env::current_exe().unwrap().as_os_str()
        );
    }

    #[test]
    fn native_pc_runner_uses_rom_as_program() {
        let path = std::env::temp_dir().join(format!("orbita-pc-{}.sh", std::process::id()));
        std::fs::write(&path, b"#!/bin/sh\n").unwrap();
        let game = game(Platform::Pc, path.clone());
        let command = build_command(&runner(Platform::Pc), &game, 3, false, false).unwrap();
        assert_eq!(command.get_program(), path.as_os_str());
        assert_eq!(command.get_args().count(), 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn builtin_nes_uses_absolute_rom_path() {
        let relative = PathBuf::from("./Cargo.toml");
        let game = game(Platform::Nes, relative.clone());
        let command = build_command(&runner(Platform::Nes), &game, 3, false, false).unwrap();
        let args: Vec<String> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().to_string())
            .collect();
        let absolute = relative.canonicalize().unwrap();
        assert!(args
            .iter()
            .any(|argument| argument == &absolute.to_string_lossy()));
    }

    #[test]
    fn ps4_runner_uses_template_arguments() {
        let game = game(Platform::Ps4, PathBuf::from("/games/ps4/Game/eboot.bin"));
        let mut ps4 = runner(Platform::Ps4);
        ps4.path = "/bin/true".into();
        let command = build_command(&ps4, &game, 3, false, false).unwrap();
        let args: Vec<String> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().to_string())
            .collect();
        assert_eq!(command.get_program(), "/bin/true");
        assert_eq!(args, ["-g", "/games/ps4/Game/eboot.bin", "-f"]);
    }
}
