use std::fs;
use std::path::Path;

use emdendi::Nes;

fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let pos = line.find(name)?;
    let rest = &line[pos + name.len()..];
    Some(rest.trim_start())
}

fn dec_field(line: &str, name: &str) -> u64 {
    let digits: String = field(line, name)
        .unwrap_or_else(|| panic!("missing {name} in line: {line}"))
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits
        .parse::<u64>()
        .unwrap_or_else(|_| panic!("bad {name} in line: {line}"))
}

fn hex_field(line: &str, name: &str) -> u32 {
    let digits: String = field(line, name)
        .unwrap_or_else(|| panic!("missing {name} in line: {line}"))
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect();
    u32::from_str_radix(&digits, 16).unwrap_or_else(|_| panic!("bad {name} in line: {line}"))
}

#[test]
fn nestest_cpu_log() {
    let rom_path = Path::new("roms/nestest.nes");
    let log_path = Path::new("roms/nestest.log");
    if !rom_path.exists() || !log_path.exists() {
        eprintln!("skipping nestest: roms/nestest.nes or nestest.log is missing");
        return;
    }

    let mut nes = Nes::from_rom(rom_path).expect("load nestest.nes");
    nes.cpu.pc = 0xC000;
    nes.cpu.sp = 0xFD;
    nes.cpu.p = 0x24;
    nes.cpu.cycles = 7;
    nes.cpu.a = 0;
    nes.cpu.x = 0;
    nes.cpu.y = 0;

    let log = fs::read_to_string(log_path).expect("read nestest.log");
    let lines: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!lines.is_empty(), "nestest.log is empty");

    for (index, line) in lines.iter().enumerate() {
        let expected_pc = u16::from_str_radix(&line[0..4], 16)
            .unwrap_or_else(|_| panic!("bad PC at line {}: {line}", index + 1));
        let expected_a = hex_field(line, "A:") as u8;
        let expected_x = hex_field(line, "X:") as u8;
        let expected_y = hex_field(line, "Y:") as u8;
        let expected_p = hex_field(line, "P:") as u8;
        let expected_sp = hex_field(line, "SP:") as u8;
        let expected_cyc = dec_field(line, "CYC:");

        assert_eq!(
            nes.cpu.pc,
            expected_pc,
            "PC mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.a,
            expected_a,
            "A mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.x,
            expected_x,
            "X mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.y,
            expected_y,
            "Y mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.p,
            expected_p,
            "P mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.sp,
            expected_sp,
            "SP mismatch at log line {} ({line})",
            index + 1
        );
        assert_eq!(
            nes.cpu.cycles,
            expected_cyc,
            "cycle mismatch at log line {} ({line})",
            index + 1
        );

        if index + 1 < lines.len() {
            nes.step();
        }
    }
}
