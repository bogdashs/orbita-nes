mod audio;
mod config;
mod games;
mod headless;
mod library;
mod runners;
mod saves;
mod sources;
mod storage;
mod store;
mod torrent;
mod ui_server;

use std::env;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use sdl2::controller::{Axis, Button, GameController};
use sdl2::event::Event;
use sdl2::keyboard::{KeyboardState, Scancode};
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::Rect;
use sdl2::render::ScaleMode;

use emdendi::nes::input::{A, B, DOWN, LEFT, RIGHT, SELECT, START, UP};
use emdendi::Nes;

const FPS: f64 = 60.0988;
const FRAME_TIME: Duration = Duration::from_nanos((1_000_000_000.0 / FPS) as u64);
const WIDTH: u32 = 256;
const HEIGHT: u32 = 240;
const PITCH: usize = (WIDTH * 3) as usize;

struct Args {
    rom: Option<PathBuf>,
    scale: u32,
    fullscreen: bool,
    mute: bool,
    headless: bool,
    frames: u32,
    screenshot: Option<PathBuf>,
    wav: Option<PathBuf>,
    press_start: bool,
    cleanup_roms: bool,
    library: bool,
    library_dirs: Vec<PathBuf>,
}

fn print_help() {
    println!(
        "Orbita — NES/Dendy emulator and universal game library\n\
         \n\
         Usage: cargo run --release -- [OPTIONS] [ROM.nes]\n\
         Without a ROM, or with --ui / --library, the React library opens.\n\
         NES, PS4 and PC games live in one library; launch profiles are in\n\
         ~/.config/orbita/runners.json and Settings → Runners / Platforms.\n\
         \n\
         Options:\n\
           --ui                   open the game library and store\n\
           --library              alias for --ui\n\
           --library-dir DIR      add an NES directory (repeatable)\n\
           --headless             run without window/audio\n\
           --frames N             frames to run in headless mode (default 300)\n\
           --screenshot PATH      save the last frame as PNG (headless)\n\
           --wav PATH             record APU output to a WAV file (headless)\n\
           --start                pulse Start in headless mode (reach title/gameplay)\n\
           --cleanup-roms         move invalid/unsupported ROMs to quarantine\n\
           --scale N              initial window scale (default 3)\n\
           --fullscreen           start in fullscreen\n\
           --mute                 start muted\n\
           -h, --help             show this help\n\
         \n\
         Library controls:\n\
           Left/Right   choose game (also gamepad stick/D-pad)\n\
           Enter        launch or download (also gamepad Cross)\n\
           Tab          switch library / store / settings\n\
           F11          fullscreen\n\
           Esc          back / quit (also gamepad Circle)\n\
         \n\
         In-game controls:\n\
           Arrows/WASD  D-pad\n\
           Z            A\n\
           X            B\n\
           Enter        Start\n\
           Shift        Select\n\
           Space        Pause\n\
           F2           Reset\n\
           F11          Fullscreen\n\
           M            Mute\n\
           Esc          Quit\n\
           Gamepad      stick/D-pad, Cross/Square=A, Circle/Triangle=B, Options=Start, Share=Select\n"
    );
}

fn parse_args() -> Result<Option<Args>> {
    let mut args = env::args().skip(1).peekable();
    let mut rom = None;
    let mut scale = 3u32;
    let mut fullscreen = false;
    let mut mute = false;
    let mut headless = false;
    let mut frames = 300u32;
    let mut screenshot = None;
    let mut wav = None;
    let mut press_start = false;
    let mut cleanup_roms = false;
    let mut library = false;
    let mut library_dirs = Vec::new();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "--headless" => headless = true,
            "--frames" => {
                frames = args
                    .next()
                    .ok_or_else(|| anyhow!("--frames needs a number"))?
                    .parse()
                    .context("--frames must be a number")?;
            }
            "--screenshot" => {
                screenshot = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| anyhow!("--screenshot needs a path"))?,
                ));
            }
            "--wav" => {
                wav = Some(PathBuf::from(
                    args.next().ok_or_else(|| anyhow!("--wav needs a path"))?,
                ));
            }
            "--start" => press_start = true,
            "--cleanup-roms" => cleanup_roms = true,
            "--ui" | "--library" => library = true,
            "--library-dir" => {
                library_dirs.push(PathBuf::from(
                    args.next()
                        .ok_or_else(|| anyhow!("--library-dir needs a path"))?,
                ));
            }
            "--scale" => {
                scale = args
                    .next()
                    .ok_or_else(|| anyhow!("--scale needs a number"))?
                    .parse()
                    .context("--scale must be a number")?;
                if !(1..=16).contains(&scale) {
                    bail!("--scale must be between 1 and 16");
                }
            }
            "--fullscreen" => fullscreen = true,
            "--mute" => mute = true,
            other if other.starts_with('-') => bail!("unknown option: {other}"),
            other => {
                if rom.is_some() {
                    bail!("only one ROM can be specified");
                }
                rom = Some(PathBuf::from(other));
            }
        }
    }

    if headless && rom.is_none() {
        bail!("ROM path is required with --headless");
    }
    let need_library = library || rom.is_none();

    Ok(Some(Args {
        rom,
        scale,
        fullscreen,
        mute,
        headless,
        frames,
        screenshot,
        wav,
        press_start,
        cleanup_roms,
        library: need_library,
        library_dirs,
    }))
}

fn read_buttons(keys: &KeyboardState) -> u8 {
    let mut buttons = 0;
    if keys.is_scancode_pressed(Scancode::Up) {
        buttons |= UP;
    }
    if keys.is_scancode_pressed(Scancode::Down) {
        buttons |= DOWN;
    }
    if keys.is_scancode_pressed(Scancode::Left) {
        buttons |= LEFT;
    }
    if keys.is_scancode_pressed(Scancode::Right) {
        buttons |= RIGHT;
    }
    // WASD as an alternative D-pad.
    if keys.is_scancode_pressed(Scancode::W) {
        buttons |= UP;
    }
    if keys.is_scancode_pressed(Scancode::S) {
        buttons |= DOWN;
    }
    if keys.is_scancode_pressed(Scancode::A) {
        buttons |= LEFT;
    }
    if keys.is_scancode_pressed(Scancode::D) {
        buttons |= RIGHT;
    }
    if keys.is_scancode_pressed(Scancode::Z) {
        buttons |= A;
    }
    if keys.is_scancode_pressed(Scancode::X) {
        buttons |= B;
    }
    if keys.is_scancode_pressed(Scancode::Return) {
        buttons |= START;
    }
    if keys.is_scancode_pressed(Scancode::LShift) || keys.is_scancode_pressed(Scancode::RShift) {
        buttons |= SELECT;
    }
    buttons
}

fn sdl<T>(result: Result<T, String>) -> Result<T> {
    result.map_err(|e| anyhow!("SDL: {e}"))
}

fn open_first_controller(subsystem: &sdl2::GameControllerSubsystem) -> Option<GameController> {
    let count = subsystem.num_joysticks().unwrap_or(0);
    for index in 0..count {
        if subsystem.is_game_controller(index) {
            if let Ok(controller) = subsystem.open(index) {
                return Some(controller);
            }
        }
    }
    None
}

fn controller_bit(button: Button) -> u8 {
    match button {
        Button::DPadUp => UP,
        Button::DPadDown => DOWN,
        Button::DPadLeft => LEFT,
        Button::DPadRight => RIGHT,
        Button::A | Button::X | Button::RightShoulder => A,
        Button::B | Button::Y | Button::LeftShoulder => B,
        Button::Start => START,
        Button::Back => SELECT,
        _ => 0,
    }
}

fn controller_buttons(controller: Option<&GameController>) -> u8 {
    let Some(controller) = controller else {
        return 0;
    };
    let mut buttons = 0;
    let left_x = controller.axis(Axis::LeftX);
    let left_y = controller.axis(Axis::LeftY);
    if controller.button(Button::DPadUp) || left_y < -12_000 {
        buttons |= UP;
    }
    if controller.button(Button::DPadDown) || left_y > 12_000 {
        buttons |= DOWN;
    }
    if controller.button(Button::DPadLeft) || left_x < -12_000 {
        buttons |= LEFT;
    }
    if controller.button(Button::DPadRight) || left_x > 12_000 {
        buttons |= RIGHT;
    }
    if controller.button(Button::A)
        || controller.button(Button::X)
        || controller.button(Button::RightShoulder)
    {
        buttons |= A;
    }
    if controller.button(Button::B)
        || controller.button(Button::Y)
        || controller.button(Button::LeftShoulder)
    {
        buttons |= B;
    }
    if controller.button(Button::Start) {
        buttons |= START;
    }
    if controller.button(Button::Back) {
        buttons |= SELECT;
    }
    buttons
}

fn main() -> Result<()> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };

    if args.cleanup_roms {
        let dirs = if args.library_dirs.is_empty() {
            games::default_dirs()
        } else {
            args.library_dirs.clone()
        };
        let report = games::cleanup_roms(&dirs);
        println!("Перемещено в карантин: {}", report.moved.len());
        if !report.failed.is_empty() {
            eprintln!("Не удалось переместить: {}", report.failed.len());
        }
        return Ok(());
    }

    if args.headless {
        let rom = args
            .rom
            .as_ref()
            .context("ROM path is required with --headless")?;
        return headless::run(headless::HeadlessOptions {
            rom,
            frames: args.frames,
            screenshot: args.screenshot.as_deref(),
            wav: args.wav.as_deref(),
            press_start: args.press_start,
        });
    }

    if args.library || args.rom.is_none() {
        let dirs = if args.library_dirs.is_empty() {
            games::default_dirs()
        } else {
            args.library_dirs.clone()
        };
        return ui_server::run(&dirs, args.scale, args.fullscreen, args.mute);
    }

    run_emulator(
        args.rom.as_ref().unwrap(),
        args.scale,
        args.fullscreen,
        args.mute,
    )
}

fn run_emulator(rom: &Path, scale: u32, fullscreen_start: bool, mute: bool) -> Result<()> {
    let mut nes = Nes::from_rom(rom)?;
    eprintln!(
        "loaded {} (mapper {} / {})",
        rom.display(),
        nes.bus.cart.mapper_id,
        nes.bus.cart.mapper_name()
    );
    let save_path = if nes.has_battery() {
        saves::battery_path(rom)
    } else {
        None
    };
    if let Some(path) = save_path.as_ref() {
        eprintln!("save: {}", path.display());
        if let Err(error) = nes.load_battery(path) {
            eprintln!("warning: cannot load save: {error:#}");
        }
    }

    let sdl_context = sdl2::init().map_err(|e| anyhow!("SDL init: {e}"))?;
    let _ = sdl2::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
    let video = sdl_context
        .video()
        .map_err(|e| anyhow!("SDL video init: {e}"))?;
    let mut window = video
        .window("Orbita", WIDTH * scale.max(1), HEIGHT * scale.max(1))
        .position_centered()
        .resizable()
        .build()?;
    window.raise();
    let mut canvas = window.into_canvas().build()?;
    let texture_creator = canvas.texture_creator();
    let mut texture =
        texture_creator.create_texture_streaming(PixelFormatEnum::RGB24, WIDTH, HEIGHT)?;
    texture.set_scale_mode(ScaleMode::Nearest);

    if fullscreen_start {
        sdl(canvas
            .window_mut()
            .set_fullscreen(sdl2::video::FullscreenType::Desktop))?;
    }

    let mut events = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("SDL event pump: {e}"))?;
    let controller_subsystem = sdl_context.game_controller().ok();
    let mut controller: Option<GameController> = controller_subsystem
        .as_ref()
        .and_then(open_first_controller);
    if let Some(controller) = controller.as_ref() {
        eprintln!("gamepad: connected ({})", controller.name());
    }

    let mut audio = match audio::Audio::new(emdendi::SAMPLE_RATE) {
        Ok(audio) => Some(audio),
        Err(error) => {
            eprintln!("warning: {error}; continuing without sound");
            None
        }
    };
    if mute {
        if let Some(audio) = audio.as_mut() {
            audio.set_muted(true);
        }
    }

    let mut pause = false;
    let mut fullscreen = fullscreen_start;
    let mut fps_counter = 0u32;
    let mut fps_timer = Instant::now();
    let mut last_save = Instant::now();
    let mut next_frame = Instant::now();
    let mut audio_buffer = Vec::with_capacity(1024);
    let mut running = true;
    let log_fps = env::var_os("EMDENDI_FPS_LOG").is_some();
    let log_input = env::var_os("EMDENDI_INPUT_LOG").is_some();
    let mut last_pad = 0u8;
    let mut pad_state = 0u8;

    while running {
        for event in events.poll_iter() {
            match event {
                Event::Quit { .. } => running = false,
                Event::ControllerDeviceAdded { which, .. } => {
                    if controller.is_none() {
                        controller = controller_subsystem
                            .as_ref()
                            .and_then(|subsystem| subsystem.open(which).ok());
                        if let Some(controller) = controller.as_ref() {
                            eprintln!("gamepad: connected ({})", controller.name());
                        }
                    }
                }
                Event::ControllerButtonDown { button, .. } => {
                    pad_state |= controller_bit(button);
                }
                Event::ControllerButtonUp { button, .. } => {
                    pad_state &= !controller_bit(button);
                }
                Event::ControllerDeviceRemoved { .. } => {
                    controller = None;
                    pad_state = 0;
                    eprintln!("gamepad: disconnected");
                }
                Event::KeyDown {
                    keycode: Some(keycode),
                    repeat,
                    ..
                } => match keycode {
                    sdl2::keyboard::Keycode::Escape => running = false,
                    sdl2::keyboard::Keycode::Space if !repeat => pause = !pause,
                    sdl2::keyboard::Keycode::F2 if !repeat => {
                        nes.reset();
                        eprintln!("reset");
                    }
                    sdl2::keyboard::Keycode::F11 if !repeat => {
                        fullscreen = !fullscreen;
                        let mode = if fullscreen {
                            sdl2::video::FullscreenType::Desktop
                        } else {
                            sdl2::video::FullscreenType::Off
                        };
                        sdl(canvas.window_mut().set_fullscreen(mode))?;
                    }
                    sdl2::keyboard::Keycode::M if !repeat => {
                        if let Some(audio) = audio.as_mut() {
                            audio.toggle_mute();
                            eprintln!("sound: {}", if audio.is_muted() { "muted" } else { "on" });
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        let keys = events.keyboard_state();
        if controller.is_none() {
            if let Some(subsystem) = controller_subsystem.as_ref() {
                controller = open_first_controller(subsystem);
                if let Some(controller) = controller.as_ref() {
                    eprintln!("gamepad: connected ({})", controller.name());
                }
            }
        }
        let pad = pad_state | controller_buttons(controller.as_ref());
        if log_input && pad != last_pad {
            eprintln!("gamepad: state ${pad:02X}");
            last_pad = pad;
        }
        nes.set_buttons(0, if pause { 0 } else { read_buttons(&keys) | pad });

        if !pause {
            audio_buffer.clear();
            nes.run_frame(&mut audio_buffer);
            if let Some(audio) = audio.as_ref() {
                audio.push(&audio_buffer);
                audio::wait_for_audio(audio);
            }
            fps_counter += 1;
        }

        if let Some(path) = save_path.as_ref() {
            if last_save.elapsed() >= Duration::from_secs(30) {
                if let Err(error) = nes.save_battery(path) {
                    eprintln!("warning: cannot save battery: {error:#}");
                }
                last_save = Instant::now();
            }
        }

        texture.update(None, nes.framebuffer(), PITCH)?;
        let (out_w, out_h) = sdl(canvas.output_size())?;
        let scale = (out_w / WIDTH).min(out_h / HEIGHT).max(1);
        let (draw_w, draw_h) = (WIDTH * scale, HEIGHT * scale);
        let dst = Rect::new(
            (out_w as i32 - draw_w as i32) / 2,
            (out_h as i32 - draw_h as i32) / 2,
            draw_w,
            draw_h,
        );
        canvas.set_draw_color(Color::BLACK);
        canvas.clear();
        sdl(canvas.copy(&texture, None, Some(dst)))?;
        canvas.present();

        if fps_timer.elapsed() >= Duration::from_secs(1) {
            let displayed_fps = fps_counter as f32 / fps_timer.elapsed().as_secs_f32();
            fps_counter = 0;
            fps_timer = Instant::now();
            if log_fps {
                eprintln!(
                    "fps {:.2}, audio queue {} samples ({:.0} ms)",
                    displayed_fps,
                    audio.as_ref().map(|a| a.queued()).unwrap_or(0),
                    audio
                        .as_ref()
                        .map(|a| a.queued() as f64 * 1000.0 / a.sample_rate() as f64)
                        .unwrap_or(0.0)
                );
            }
            let title = format!(
                "Orbita — {} — {:.1} FPS{}",
                rom.file_name().and_then(|s| s.to_str()).unwrap_or("ROM"),
                displayed_fps,
                if pause { " — PAUSED" } else { "" }
            );
            canvas.window_mut().set_title(&title)?;
        }

        next_frame += FRAME_TIME;
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else if now.duration_since(next_frame) > Duration::from_millis(200) {
            next_frame = now;
        }
    }

    if let Some(path) = save_path.as_ref() {
        if let Err(error) = nes.save_battery(path) {
            eprintln!("warning: cannot save battery: {error:#}");
        }
    }
    Ok(())
}
