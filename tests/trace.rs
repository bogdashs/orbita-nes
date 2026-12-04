use std::collections::VecDeque;

use emdendi::Nes;

#[test]
#[ignore]
fn trace_crash() {
    let path = std::env::var("TRACE_ROM").unwrap_or_else(|_| "roms/Alter_Ego.nes".to_string());
    let mut nes = Nes::from_rom(&path).expect("rom");
    let mut history: VecDeque<String> = VecDeque::new();
    let mut last_pc = 0u16;

    for step in 0..4_000_000u64 {
        let pc = nes.cpu.pc;
        let op = nes.bus.read(pc);
        let b1 = nes.bus.read(pc.wrapping_add(1));
        let b2 = nes.bus.read(pc.wrapping_add(2));
        history.push_back(format!(
            "step={step:7} pc=${pc:04X} op=${op:02X} {b1:02X} {b2:02X} a={:02X} x={:02X} y={:02X} p={:02X} sp={:02X} cyc={}",
            nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.p, nes.cpu.sp, nes.cpu.cycles
        ));
        if history.len() > 200 {
            history.pop_front();
        }

        if nes.cpu.is_jammed() {
            eprintln!("JAMMED at step {step}");
            for line in &history {
                eprintln!("{line}");
            }
            panic!("jammed");
        }
        if (0x8180..=0x81b0).contains(&pc) {
            eprintln!(
                "HANDLER step={step} pc=${pc:04X} op=${op:02X} a={:02X} x={:02X} y={:02X} p={:02X} sp={:02X}",
                nes.cpu.a, nes.cpu.x, nes.cpu.y, nes.cpu.p, nes.cpu.sp
            );
        }
        if pc < 0x0800 {
            eprintln!("PC entered zero page at step {step}, pc=${pc:04X}");
            for line in &history {
                eprintln!("{line}");
            }
            panic!("left ROM");
        }
        if step > 1_000_000 && nes.cpu.pc == last_pc {
            eprintln!("stuck at ${last_pc:04X}");
            break;
        }
        last_pc = nes.cpu.pc;
        let before = nes.bus.ram[0xE0..0x100].to_vec();
        nes.step();
        if before != nes.bus.ram[0xE0..0x100] {
            eprintln!(
                "ZP write at step {step} pc=${:04X}: {:02X?} -> {:02X?}",
                last_pc,
                before,
                &nes.bus.ram[0xE0..0x100]
            );
        }
    }
    eprintln!(
        "done: pc=${:04X} cyc={} jammed={}",
        nes.cpu.pc,
        nes.cpu.cycles,
        nes.cpu.is_jammed()
    );
}
