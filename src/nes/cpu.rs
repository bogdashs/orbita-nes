use crate::nes::bus::Bus;

pub const FLAG_C: u8 = 0x01;
pub const FLAG_Z: u8 = 0x02;
pub const FLAG_I: u8 = 0x04;
pub const FLAG_D: u8 = 0x08;
pub const FLAG_B: u8 = 0x10;
pub const FLAG_U: u8 = 0x20;
pub const FLAG_V: u8 = 0x40;
pub const FLAG_N: u8 = 0x80;

#[derive(Default)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    pub p: u8,
    /// Total CPU cycles; nestest expects this to start at 7.
    pub cycles: u64,
    irq_delay: bool,
    jammed: bool,
}

impl Cpu {
    pub fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            p: 0x24,
            cycles: 7,
            irq_delay: false,
            jammed: false,
        }
    }

    pub fn is_jammed(&self) -> bool {
        self.jammed
    }

    pub fn reset(&mut self, bus: &mut Bus) {
        self.a = 0;
        self.x = 0;
        self.y = 0;
        self.sp = 0xFD;
        self.p = 0x24;
        self.cycles = 7;
        self.irq_delay = false;
        self.jammed = false;
        self.pc = self.read16(bus, 0xFFFC);
    }

    #[inline]
    fn flag(&self, flag: u8) -> bool {
        self.p & flag != 0
    }

    #[inline]
    fn set_flag(&mut self, flag: u8, value: bool) {
        if value {
            self.p |= flag;
        } else {
            self.p &= !flag;
        }
    }

    #[inline]
    fn nz(&mut self, value: u8) -> u8 {
        self.set_flag(FLAG_Z, value == 0);
        self.set_flag(FLAG_N, value & 0x80 != 0);
        value
    }

    #[inline]
    fn read16(&mut self, bus: &mut Bus, addr: u16) -> u16 {
        let lo = bus.read(addr) as u16;
        let hi = bus.read(addr.wrapping_add(1)) as u16;
        (hi << 8) | lo
    }

    #[inline]
    fn read16_zp(&mut self, bus: &mut Bus, addr: u8) -> u16 {
        let lo = bus.read(addr as u16) as u16;
        let hi = bus.read(addr.wrapping_add(1) as u16) as u16;
        (hi << 8) | lo
    }

    #[inline]
    fn fetch(&mut self, bus: &mut Bus) -> u8 {
        let value = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    #[inline]
    fn imm(&mut self, bus: &mut Bus) -> u8 {
        self.fetch(bus)
    }

    #[inline]
    fn zp(&mut self, bus: &mut Bus) -> u16 {
        self.fetch(bus) as u16
    }

    #[inline]
    fn zpx(&mut self, bus: &mut Bus) -> u16 {
        self.fetch(bus).wrapping_add(self.x) as u16
    }

    #[inline]
    fn zpy(&mut self, bus: &mut Bus) -> u16 {
        self.fetch(bus).wrapping_add(self.y) as u16
    }

    #[inline]
    fn abs(&mut self, bus: &mut Bus) -> u16 {
        let lo = self.fetch(bus) as u16;
        let hi = self.fetch(bus) as u16;
        (hi << 8) | lo
    }

    #[inline]
    fn absx(&mut self, bus: &mut Bus) -> (u16, bool) {
        let base = self.abs(bus);
        let addr = base.wrapping_add(self.x as u16);
        (addr, (base & 0xFF00) != (addr & 0xFF00))
    }

    #[inline]
    fn absy(&mut self, bus: &mut Bus) -> (u16, bool) {
        let base = self.abs(bus);
        let addr = base.wrapping_add(self.y as u16);
        (addr, (base & 0xFF00) != (addr & 0xFF00))
    }

    #[inline]
    fn izx(&mut self, bus: &mut Bus) -> u16 {
        let ptr = self.fetch(bus).wrapping_add(self.x);
        self.read16_zp(bus, ptr)
    }

    #[inline]
    fn izy(&mut self, bus: &mut Bus) -> (u16, bool) {
        let ptr = self.fetch(bus);
        let base = self.read16_zp(bus, ptr);
        let addr = base.wrapping_add(self.y as u16);
        (addr, (base & 0xFF00) != (addr & 0xFF00))
    }

    fn push(&mut self, bus: &mut Bus, value: u8) {
        bus.write(0x0100 | self.sp as u16, value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pop(&mut self, bus: &mut Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | self.sp as u16)
    }

    fn interrupt(&mut self, bus: &mut Bus, vector: u16, brk: bool) {
        let trace = std::env::var_os("EMDENDI_TRACE_CPU").is_some();
        if trace {
            eprintln!(
                "INT vec=${vector:04X} brk={brk} pc=${:04X} sp=${:02X} p=${:02X}",
                self.pc, self.sp, self.p
            );
        }
        let pc = self.pc;
        self.push(bus, (pc >> 8) as u8);
        self.push(bus, pc as u8);
        let mut flags = self.p | FLAG_U;
        if brk {
            flags |= FLAG_B;
        } else {
            flags &= !FLAG_B;
        }
        self.push(bus, flags);
        self.set_flag(FLAG_I, true);
        self.pc = self.read16(bus, vector);
        if trace {
            eprintln!("INT done sp=${:02X} newpc=${:04X}", self.sp, self.pc);
        }
    }

    fn branch(&mut self, bus: &mut Bus, condition: bool) -> u8 {
        let offset = self.fetch(bus) as i8;
        if !condition {
            return 2;
        }
        let old = self.pc;
        self.pc = self.pc.wrapping_add(offset as u16);
        if (old & 0xFF00) != (self.pc & 0xFF00) {
            4
        } else {
            3
        }
    }

    fn adc(&mut self, value: u8) {
        let carry = self.flag(FLAG_C) as u16;
        let a = self.a as u16;
        let sum = a + value as u16 + carry;
        let result = sum as u8;
        self.set_flag(FLAG_C, sum > 0xFF);
        self.set_flag(FLAG_V, (!(self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.a = result;
        self.nz(result);
    }

    fn sbc(&mut self, value: u8) {
        let carry = self.flag(FLAG_C) as u16;
        let a = self.a as u16;
        let rhs = (value as u16) ^ 0x00FF;
        let sum = a + rhs + carry;
        let result = sum as u8;
        self.set_flag(FLAG_C, sum > 0xFF);
        self.set_flag(
            FLAG_V,
            (!(self.a ^ rhs as u8) & (self.a ^ result) & 0x80) != 0,
        );
        self.a = result;
        self.nz(result);
    }

    fn compare(&mut self, reg: u8, value: u8) {
        let result = reg.wrapping_sub(value);
        self.set_flag(FLAG_C, reg >= value);
        self.nz(result);
    }

    #[inline]
    fn ora(&mut self, value: u8) {
        self.a |= value;
        self.nz(self.a);
    }

    #[inline]
    fn and(&mut self, value: u8) {
        self.a &= value;
        self.nz(self.a);
    }

    #[inline]
    fn eor(&mut self, value: u8) {
        self.a ^= value;
        self.nz(self.a);
    }

    #[inline]
    fn asl(&mut self, value: u8) -> u8 {
        self.set_flag(FLAG_C, value & 0x80 != 0);
        self.nz(value << 1)
    }

    #[inline]
    fn lsr(&mut self, value: u8) -> u8 {
        self.set_flag(FLAG_C, value & 1 != 0);
        self.nz(value >> 1)
    }

    #[inline]
    fn rol(&mut self, value: u8) -> u8 {
        let carry = self.flag(FLAG_C) as u8;
        self.set_flag(FLAG_C, value & 0x80 != 0);
        self.nz((value << 1) | carry)
    }

    #[inline]
    fn ror(&mut self, value: u8) -> u8 {
        let carry = self.flag(FLAG_C) as u8;
        self.set_flag(FLAG_C, value & 1 != 0);
        self.nz((value >> 1) | (carry << 7))
    }

    fn asl_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.asl(value);
        bus.write(addr, result);
    }

    fn lsr_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.lsr(value);
        bus.write(addr, result);
    }

    fn rol_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.rol(value);
        bus.write(addr, result);
    }

    fn ror_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.ror(value);
        bus.write(addr, result);
    }

    fn inc_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr).wrapping_add(1);
        bus.write(addr, self.nz(value));
    }

    fn dec_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr).wrapping_sub(1);
        bus.write(addr, self.nz(value));
    }

    fn slo_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.asl(value);
        bus.write(addr, result);
        self.ora(result);
    }

    fn rla_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.rol(value);
        bus.write(addr, result);
        self.and(result);
    }

    fn sre_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.lsr(value);
        bus.write(addr, result);
        self.eor(result);
    }

    fn rra_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr);
        let result = self.ror(value);
        bus.write(addr, result);
        self.adc(result);
    }

    fn dcp_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr).wrapping_sub(1);
        bus.write(addr, self.nz(value));
        self.compare(self.a, value);
    }

    fn isc_mem(&mut self, bus: &mut Bus, addr: u16) {
        let value = bus.read(addr).wrapping_add(1);
        bus.write(addr, self.nz(value));
        self.sbc(value);
    }

    /// Unstable unofficial stores (SHY/SHX/SHA/TAS). On a page crossing the
    /// high byte of the target address is corrupted by the stored value.
    fn unstable_store(&mut self, bus: &mut Bus, base: u16, index: u8, reg: u8) {
        let addr = base.wrapping_add(index as u16);
        let high = (addr >> 8) as u8;
        let value = reg & high.wrapping_add(1);
        let target = if (base & 0xFF00) != (addr & 0xFF00) {
            (addr & 0x00FF) | ((value as u16) << 8)
        } else {
            addr
        };
        bus.write(target, value);
    }

    /// Execute one instruction. Returns the number of CPU cycles it consumed.
    pub fn step(&mut self, bus: &mut Bus) -> u8 {
        if self.jammed {
            return 0;
        }

        if bus.take_nmi() {
            self.interrupt(bus, 0xFFFA, false);
            self.cycles += 7;
            return 7;
        }

        let suppress_irq = self.irq_delay;
        self.irq_delay = false;
        if !suppress_irq && bus.irq_pending() && !self.flag(FLAG_I) {
            self.interrupt(bus, 0xFFFE, false);
            self.cycles += 7;
            return 7;
        }

        let opcode = self.fetch(bus);

        let cycles: u8 = match opcode {
            // ---------- 0x00 ----------
            0x00 => {
                self.pc = self.pc.wrapping_add(1);
                self.interrupt(bus, 0xFFFE, true);
                7
            }
            0x01 => {
                let a = self.izx(bus);
                self.ora(bus.read(a));
                6
            }
            0x05 => {
                let a = self.zp(bus);
                self.ora(bus.read(a));
                3
            }
            0x06 => {
                let a = self.zp(bus);
                self.asl_mem(bus, a);
                5
            }
            0x08 => {
                self.push(bus, self.p | FLAG_B | FLAG_U);
                3
            }
            0x09 => {
                let v = self.imm(bus);
                self.ora(v);
                2
            }
            0x0A => {
                self.a = self.asl(self.a);
                2
            }
            0x0D => {
                let a = self.abs(bus);
                self.ora(bus.read(a));
                4
            }
            0x0E => {
                let a = self.abs(bus);
                self.asl_mem(bus, a);
                6
            }
            0x10 => self.branch(bus, !self.flag(FLAG_N)),
            0x11 => {
                let (a, cross) = self.izy(bus);
                self.ora(bus.read(a));
                5 + cross as u8
            }
            0x15 => {
                let a = self.zpx(bus);
                self.ora(bus.read(a));
                4
            }
            0x16 => {
                let a = self.zpx(bus);
                self.asl_mem(bus, a);
                6
            }
            0x18 => {
                self.set_flag(FLAG_C, false);
                2
            }
            0x19 => {
                let (a, cross) = self.absy(bus);
                self.ora(bus.read(a));
                4 + cross as u8
            }
            0x1D => {
                let (a, cross) = self.absx(bus);
                self.ora(bus.read(a));
                4 + cross as u8
            }
            0x1E => {
                let (a, _) = self.absx(bus);
                self.asl_mem(bus, a);
                7
            }
            // ---------- 0x20 ----------
            0x20 => {
                let target = self.abs(bus);
                let pc = self.pc.wrapping_sub(1);
                self.push(bus, (pc >> 8) as u8);
                self.push(bus, pc as u8);
                self.pc = target;
                6
            }
            0x21 => {
                let a = self.izx(bus);
                self.and(bus.read(a));
                6
            }
            0x24 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.set_flag(FLAG_Z, self.a & v == 0);
                self.set_flag(FLAG_N, v & 0x80 != 0);
                self.set_flag(FLAG_V, v & 0x40 != 0);
                3
            }
            0x25 => {
                let a = self.zp(bus);
                self.and(bus.read(a));
                3
            }
            0x26 => {
                let a = self.zp(bus);
                self.rol_mem(bus, a);
                5
            }
            0x28 => {
                self.p = (self.pop(bus) & !FLAG_B) | FLAG_U;
                self.irq_delay = true;
                4
            }
            0x29 => {
                let v = self.imm(bus);
                self.and(v);
                2
            }
            0x2A => {
                self.a = self.rol(self.a);
                2
            }
            0x2C => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.set_flag(FLAG_Z, self.a & v == 0);
                self.set_flag(FLAG_N, v & 0x80 != 0);
                self.set_flag(FLAG_V, v & 0x40 != 0);
                4
            }
            0x2D => {
                let a = self.abs(bus);
                self.and(bus.read(a));
                4
            }
            0x2E => {
                let a = self.abs(bus);
                self.rol_mem(bus, a);
                6
            }
            0x30 => self.branch(bus, self.flag(FLAG_N)),
            0x31 => {
                let (a, cross) = self.izy(bus);
                self.and(bus.read(a));
                5 + cross as u8
            }
            0x35 => {
                let a = self.zpx(bus);
                self.and(bus.read(a));
                4
            }
            0x36 => {
                let a = self.zpx(bus);
                self.rol_mem(bus, a);
                6
            }
            0x38 => {
                self.set_flag(FLAG_C, true);
                2
            }
            0x39 => {
                let (a, cross) = self.absy(bus);
                self.and(bus.read(a));
                4 + cross as u8
            }
            0x3D => {
                let (a, cross) = self.absx(bus);
                self.and(bus.read(a));
                4 + cross as u8
            }
            0x3E => {
                let (a, _) = self.absx(bus);
                self.rol_mem(bus, a);
                7
            }
            // ---------- 0x40 ----------
            0x40 => {
                self.p = (self.pop(bus) & !FLAG_B) | FLAG_U;
                let lo = self.pop(bus) as u16;
                let hi = self.pop(bus) as u16;
                self.pc = (hi << 8) | lo;
                6
            }
            0x41 => {
                let a = self.izx(bus);
                self.eor(bus.read(a));
                6
            }
            0x45 => {
                let a = self.zp(bus);
                self.eor(bus.read(a));
                3
            }
            0x46 => {
                let a = self.zp(bus);
                self.lsr_mem(bus, a);
                5
            }
            0x48 => {
                self.push(bus, self.a);
                3
            }
            0x49 => {
                let v = self.imm(bus);
                self.eor(v);
                2
            }
            0x4A => {
                self.a = self.lsr(self.a);
                2
            }
            0x4C => {
                self.pc = self.abs(bus);
                3
            }
            0x4D => {
                let a = self.abs(bus);
                self.eor(bus.read(a));
                4
            }
            0x4E => {
                let a = self.abs(bus);
                self.lsr_mem(bus, a);
                6
            }
            0x50 => self.branch(bus, !self.flag(FLAG_V)),
            0x51 => {
                let (a, cross) = self.izy(bus);
                self.eor(bus.read(a));
                5 + cross as u8
            }
            0x55 => {
                let a = self.zpx(bus);
                self.eor(bus.read(a));
                4
            }
            0x56 => {
                let a = self.zpx(bus);
                self.lsr_mem(bus, a);
                6
            }
            0x58 => {
                self.set_flag(FLAG_I, false);
                self.irq_delay = true;
                2
            }
            0x59 => {
                let (a, cross) = self.absy(bus);
                self.eor(bus.read(a));
                4 + cross as u8
            }
            0x5D => {
                let (a, cross) = self.absx(bus);
                self.eor(bus.read(a));
                4 + cross as u8
            }
            0x5E => {
                let (a, _) = self.absx(bus);
                self.lsr_mem(bus, a);
                7
            }
            // ---------- 0x60 ----------
            0x60 => {
                let lo = self.pop(bus) as u16;
                let hi = self.pop(bus) as u16;
                self.pc = ((hi << 8) | lo).wrapping_add(1);
                6
            }
            0x61 => {
                let a = self.izx(bus);
                let v = bus.read(a);
                self.adc(v);
                6
            }
            0x65 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.adc(v);
                3
            }
            0x66 => {
                let a = self.zp(bus);
                self.ror_mem(bus, a);
                5
            }
            0x68 => {
                self.a = self.pop(bus);
                self.nz(self.a);
                4
            }
            0x69 => {
                let v = self.imm(bus);
                self.adc(v);
                2
            }
            0x6A => {
                self.a = self.ror(self.a);
                2
            }
            0x6C => {
                let ptr = self.abs(bus);
                let lo = bus.read(ptr) as u16;
                let hi = bus.read((ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF)) as u16;
                self.pc = (hi << 8) | lo;
                5
            }
            0x6D => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.adc(v);
                4
            }
            0x6E => {
                let a = self.abs(bus);
                self.ror_mem(bus, a);
                6
            }
            0x70 => self.branch(bus, self.flag(FLAG_V)),
            0x71 => {
                let (a, cross) = self.izy(bus);
                let v = bus.read(a);
                self.adc(v);
                5 + cross as u8
            }
            0x75 => {
                let a = self.zpx(bus);
                let v = bus.read(a);
                self.adc(v);
                4
            }
            0x76 => {
                let a = self.zpx(bus);
                self.ror_mem(bus, a);
                6
            }
            0x78 => {
                self.set_flag(FLAG_I, true);
                self.irq_delay = true;
                2
            }
            0x79 => {
                let (a, cross) = self.absy(bus);
                let v = bus.read(a);
                self.adc(v);
                4 + cross as u8
            }
            0x7D => {
                let (a, cross) = self.absx(bus);
                let v = bus.read(a);
                self.adc(v);
                4 + cross as u8
            }
            0x7E => {
                let (a, _) = self.absx(bus);
                self.ror_mem(bus, a);
                7
            }
            // ---------- 0x80 ----------
            0x81 => {
                let a = self.izx(bus);
                bus.write(a, self.a);
                6
            }
            0x84 => {
                let a = self.zp(bus);
                bus.write(a, self.y);
                3
            }
            0x85 => {
                let a = self.zp(bus);
                bus.write(a, self.a);
                3
            }
            0x86 => {
                let a = self.zp(bus);
                bus.write(a, self.x);
                3
            }
            0x88 => {
                self.y = self.y.wrapping_sub(1);
                self.nz(self.y);
                2
            }
            0x8A => {
                self.a = self.x;
                self.nz(self.a);
                2
            }
            0x8C => {
                let a = self.abs(bus);
                bus.write(a, self.y);
                4
            }
            0x8D => {
                let a = self.abs(bus);
                bus.write(a, self.a);
                4
            }
            0x8E => {
                let a = self.abs(bus);
                bus.write(a, self.x);
                4
            }
            0x90 => self.branch(bus, !self.flag(FLAG_C)),
            0x91 => {
                let (a, _) = self.izy(bus);
                bus.write(a, self.a);
                6
            }
            0x94 => {
                let a = self.zpx(bus);
                bus.write(a, self.y);
                4
            }
            0x95 => {
                let a = self.zpx(bus);
                bus.write(a, self.a);
                4
            }
            0x96 => {
                let a = self.zpy(bus);
                bus.write(a, self.x);
                4
            }
            0x98 => {
                self.a = self.y;
                self.nz(self.a);
                2
            }
            0x99 => {
                let (a, _) = self.absy(bus);
                bus.write(a, self.a);
                5
            }
            0x9A => {
                self.sp = self.x;
                2
            }
            0x9D => {
                let (a, _) = self.absx(bus);
                bus.write(a, self.a);
                5
            }
            // ---------- 0xA0 ----------
            0xA0 => {
                let v = self.imm(bus);
                self.y = self.nz(v);
                2
            }
            0xA1 => {
                let a = self.izx(bus);
                self.a = self.nz(bus.read(a));
                6
            }
            0xA2 => {
                let v = self.imm(bus);
                self.x = self.nz(v);
                2
            }
            0xA4 => {
                let a = self.zp(bus);
                self.y = self.nz(bus.read(a));
                3
            }
            0xA5 => {
                let a = self.zp(bus);
                self.a = self.nz(bus.read(a));
                3
            }
            0xA6 => {
                let a = self.zp(bus);
                self.x = self.nz(bus.read(a));
                3
            }
            0xA8 => {
                self.y = self.a;
                self.nz(self.y);
                2
            }
            0xA9 => {
                let v = self.imm(bus);
                self.a = self.nz(v);
                2
            }
            0xAA => {
                self.x = self.a;
                self.nz(self.x);
                2
            }
            0xAC => {
                let a = self.abs(bus);
                self.y = self.nz(bus.read(a));
                4
            }
            0xAD => {
                let a = self.abs(bus);
                self.a = self.nz(bus.read(a));
                4
            }
            0xAE => {
                let a = self.abs(bus);
                self.x = self.nz(bus.read(a));
                4
            }
            0xB0 => self.branch(bus, self.flag(FLAG_C)),
            0xB1 => {
                let (a, cross) = self.izy(bus);
                self.a = self.nz(bus.read(a));
                5 + cross as u8
            }
            0xB4 => {
                let a = self.zpx(bus);
                self.y = self.nz(bus.read(a));
                4
            }
            0xB5 => {
                let a = self.zpx(bus);
                self.a = self.nz(bus.read(a));
                4
            }
            0xB6 => {
                let a = self.zpy(bus);
                self.x = self.nz(bus.read(a));
                4
            }
            0xB8 => {
                self.set_flag(FLAG_V, false);
                2
            }
            0xB9 => {
                let (a, cross) = self.absy(bus);
                self.a = self.nz(bus.read(a));
                4 + cross as u8
            }
            0xBA => {
                self.x = self.sp;
                self.nz(self.x);
                2
            }
            0xBC => {
                let (a, cross) = self.absx(bus);
                self.y = self.nz(bus.read(a));
                4 + cross as u8
            }
            0xBD => {
                let (a, cross) = self.absx(bus);
                self.a = self.nz(bus.read(a));
                4 + cross as u8
            }
            0xBE => {
                let (a, cross) = self.absy(bus);
                self.x = self.nz(bus.read(a));
                4 + cross as u8
            }
            // ---------- 0xC0 ----------
            0xC0 => {
                let v = self.imm(bus);
                self.compare(self.y, v);
                2
            }
            0xC1 => {
                let a = self.izx(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                6
            }
            0xC4 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.compare(self.y, v);
                3
            }
            0xC5 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                3
            }
            0xC6 => {
                let a = self.zp(bus);
                self.dec_mem(bus, a);
                5
            }
            0xC8 => {
                self.y = self.y.wrapping_add(1);
                self.nz(self.y);
                2
            }
            0xC9 => {
                let v = self.imm(bus);
                self.compare(self.a, v);
                2
            }
            0xCA => {
                self.x = self.x.wrapping_sub(1);
                self.nz(self.x);
                2
            }
            0xCC => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.compare(self.y, v);
                4
            }
            0xCD => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                4
            }
            0xCE => {
                let a = self.abs(bus);
                self.dec_mem(bus, a);
                6
            }
            0xD0 => self.branch(bus, !self.flag(FLAG_Z)),
            0xD1 => {
                let (a, cross) = self.izy(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                5 + cross as u8
            }
            0xD5 => {
                let a = self.zpx(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                4
            }
            0xD6 => {
                let a = self.zpx(bus);
                self.dec_mem(bus, a);
                6
            }
            0xD8 => {
                self.set_flag(FLAG_D, false);
                2
            }
            0xD9 => {
                let (a, cross) = self.absy(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                4 + cross as u8
            }
            0xDD => {
                let (a, cross) = self.absx(bus);
                let v = bus.read(a);
                self.compare(self.a, v);
                4 + cross as u8
            }
            0xDE => {
                let (a, _) = self.absx(bus);
                self.dec_mem(bus, a);
                7
            }
            // ---------- 0xE0 ----------
            0xE0 => {
                let v = self.imm(bus);
                self.compare(self.x, v);
                2
            }
            0xE1 => {
                let a = self.izx(bus);
                let v = bus.read(a);
                self.sbc(v);
                6
            }
            0xE4 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.compare(self.x, v);
                3
            }
            0xE5 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.sbc(v);
                3
            }
            0xE6 => {
                let a = self.zp(bus);
                self.inc_mem(bus, a);
                5
            }
            0xE8 => {
                self.x = self.x.wrapping_add(1);
                self.nz(self.x);
                2
            }
            0xE9 => {
                let v = self.imm(bus);
                self.sbc(v);
                2
            }
            0xEA => 2,
            0xEC => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.compare(self.x, v);
                4
            }
            0xED => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.sbc(v);
                4
            }
            0xEE => {
                let a = self.abs(bus);
                self.inc_mem(bus, a);
                6
            }
            0xF0 => self.branch(bus, self.flag(FLAG_Z)),
            0xF1 => {
                let (a, cross) = self.izy(bus);
                let v = bus.read(a);
                self.sbc(v);
                5 + cross as u8
            }
            0xF5 => {
                let a = self.zpx(bus);
                let v = bus.read(a);
                self.sbc(v);
                4
            }
            0xF6 => {
                let a = self.zpx(bus);
                self.inc_mem(bus, a);
                6
            }
            0xF8 => {
                self.set_flag(FLAG_D, true);
                2
            }
            0xF9 => {
                let (a, cross) = self.absy(bus);
                let v = bus.read(a);
                self.sbc(v);
                4 + cross as u8
            }
            0xFD => {
                let (a, cross) = self.absx(bus);
                let v = bus.read(a);
                self.sbc(v);
                4 + cross as u8
            }
            0xFE => {
                let (a, _) = self.absx(bus);
                self.inc_mem(bus, a);
                7
            }
            // ---------- unofficial ----------
            0x02 => {
                self.jammed = true;
                2
            }
            0x03 => {
                let a = self.izx(bus);
                self.slo_mem(bus, a);
                8
            }
            0x04 => {
                let a = self.zp(bus);
                let _ = bus.read(a);
                3
            }
            0x07 => {
                let a = self.zp(bus);
                self.slo_mem(bus, a);
                5
            }
            0x0B => {
                let v = self.imm(bus);
                self.and(v);
                self.set_flag(FLAG_C, self.flag(FLAG_N));
                2
            }
            0x0C => {
                let a = self.abs(bus);
                let _ = bus.read(a);
                4
            }
            0x0F => {
                let a = self.abs(bus);
                self.slo_mem(bus, a);
                6
            }
            0x13 => {
                let (a, _) = self.izy(bus);
                self.slo_mem(bus, a);
                8
            }
            0x14 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0x17 => {
                let a = self.zpx(bus);
                self.slo_mem(bus, a);
                6
            }
            0x1A => 2,
            0x1B => {
                let (a, _) = self.absy(bus);
                self.slo_mem(bus, a);
                7
            }
            0x1C => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0x1F => {
                let (a, _) = self.absx(bus);
                self.slo_mem(bus, a);
                7
            }
            0x23 => {
                let a = self.izx(bus);
                self.rla_mem(bus, a);
                8
            }
            0x27 => {
                let a = self.zp(bus);
                self.rla_mem(bus, a);
                5
            }
            0x2B => {
                let v = self.imm(bus);
                self.and(v);
                self.set_flag(FLAG_C, self.flag(FLAG_N));
                2
            }
            0x2F => {
                let a = self.abs(bus);
                self.rla_mem(bus, a);
                6
            }
            0x33 => {
                let (a, _) = self.izy(bus);
                self.rla_mem(bus, a);
                8
            }
            0x34 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0x37 => {
                let a = self.zpx(bus);
                self.rla_mem(bus, a);
                6
            }
            0x3A => 2,
            0x3B => {
                let (a, _) = self.absy(bus);
                self.rla_mem(bus, a);
                7
            }
            0x3C => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0x3F => {
                let (a, _) = self.absx(bus);
                self.rla_mem(bus, a);
                7
            }
            0x43 => {
                let a = self.izx(bus);
                self.sre_mem(bus, a);
                8
            }
            0x44 => {
                let a = self.zp(bus);
                let _ = bus.read(a);
                3
            }
            0x47 => {
                let a = self.zp(bus);
                self.sre_mem(bus, a);
                5
            }
            0x4B => {
                let v = self.imm(bus);
                self.and(v);
                self.a = self.lsr(self.a);
                2
            }
            0x4F => {
                let a = self.abs(bus);
                self.sre_mem(bus, a);
                6
            }
            0x53 => {
                let (a, _) = self.izy(bus);
                self.sre_mem(bus, a);
                8
            }
            0x54 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0x57 => {
                let a = self.zpx(bus);
                self.sre_mem(bus, a);
                6
            }
            0x5A => 2,
            0x5B => {
                let (a, _) = self.absy(bus);
                self.sre_mem(bus, a);
                7
            }
            0x5C => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0x5F => {
                let (a, _) = self.absx(bus);
                self.sre_mem(bus, a);
                7
            }
            0x63 => {
                let a = self.izx(bus);
                self.rra_mem(bus, a);
                8
            }
            0x64 => {
                let a = self.zp(bus);
                let _ = bus.read(a);
                3
            }
            0x67 => {
                let a = self.zp(bus);
                self.rra_mem(bus, a);
                5
            }
            0x6B => {
                let v = self.imm(bus);
                self.and(v);
                self.a = self.ror(self.a);
                let bit6 = self.a & 0x40 != 0;
                let bit5 = self.a & 0x20 != 0;
                self.set_flag(FLAG_C, bit6);
                self.set_flag(FLAG_V, bit6 ^ bit5);
                2
            }
            0x6F => {
                let a = self.abs(bus);
                self.rra_mem(bus, a);
                6
            }
            0x73 => {
                let (a, _) = self.izy(bus);
                self.rra_mem(bus, a);
                8
            }
            0x74 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0x77 => {
                let a = self.zpx(bus);
                self.rra_mem(bus, a);
                6
            }
            0x7A => 2,
            0x7B => {
                let (a, _) = self.absy(bus);
                self.rra_mem(bus, a);
                7
            }
            0x7C => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0x7F => {
                let (a, _) = self.absx(bus);
                self.rra_mem(bus, a);
                7
            }
            0x80 => {
                let _ = self.imm(bus);
                2
            }
            0x82 => {
                let _ = self.imm(bus);
                2
            }
            0x83 => {
                let a = self.izx(bus);
                bus.write(a, self.a & self.x);
                6
            }
            0x87 => {
                let a = self.zp(bus);
                bus.write(a, self.a & self.x);
                3
            }
            0x89 => {
                let _ = self.imm(bus);
                2
            }
            0x8B => {
                let v = self.imm(bus);
                self.a = (self.a | 0xEE) & self.x & v;
                self.nz(self.a);
                2
            }
            0x8F => {
                let a = self.abs(bus);
                bus.write(a, self.a & self.x);
                4
            }
            0x93 => {
                let (addr, _) = self.izy(bus);
                let base = addr.wrapping_sub(self.y as u16);
                let value = self.a & self.x;
                self.unstable_store(bus, base, self.y, value);
                6
            }
            0x97 => {
                let a = self.zpy(bus);
                bus.write(a, self.a & self.x);
                4
            }
            0x9B => {
                self.sp = self.a & self.x;
                let base = self.abs(bus);
                self.unstable_store(bus, base, self.y, self.sp);
                5
            }
            0x9C => {
                let base = self.abs(bus);
                self.unstable_store(bus, base, self.x, self.y);
                5
            }
            0x9E => {
                let base = self.abs(bus);
                self.unstable_store(bus, base, self.y, self.x);
                5
            }
            0x9F => {
                let base = self.abs(bus);
                let value = self.a & self.x;
                self.unstable_store(bus, base, self.y, value);
                5
            }
            0xA3 => {
                let a = self.izx(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                6
            }
            0xA7 => {
                let a = self.zp(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                3
            }
            0xAB => {
                let v = self.imm(bus);
                self.a = self.nz(v);
                self.x = self.nz(v);
                2
            }
            0xAF => {
                let a = self.abs(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                4
            }
            0xB3 => {
                let (a, cross) = self.izy(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                5 + cross as u8
            }
            0xB7 => {
                let a = self.zpy(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                4
            }
            0xBB => {
                let (a, cross) = self.absy(bus);
                let v = bus.read(a);
                let value = v & self.sp;
                self.a = self.nz(value);
                self.x = self.nz(value);
                self.sp = value;
                4 + cross as u8
            }
            0xBF => {
                let (a, cross) = self.absy(bus);
                let v = bus.read(a);
                self.a = self.nz(v);
                self.x = self.nz(v);
                4 + cross as u8
            }
            0xC2 => {
                let _ = self.imm(bus);
                2
            }
            0xC3 => {
                let a = self.izx(bus);
                self.dcp_mem(bus, a);
                8
            }
            0xC7 => {
                let a = self.zp(bus);
                self.dcp_mem(bus, a);
                5
            }
            0xCB => {
                let v = self.imm(bus);
                let base = self.a & self.x;
                let result = base.wrapping_sub(v);
                self.set_flag(FLAG_C, base >= v);
                self.x = result;
                self.nz(result);
                2
            }
            0xCF => {
                let a = self.abs(bus);
                self.dcp_mem(bus, a);
                6
            }
            0xD3 => {
                let (a, _) = self.izy(bus);
                self.dcp_mem(bus, a);
                8
            }
            0xD4 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0xD7 => {
                let a = self.zpx(bus);
                self.dcp_mem(bus, a);
                6
            }
            0xDA => 2,
            0xDB => {
                let (a, _) = self.absy(bus);
                self.dcp_mem(bus, a);
                7
            }
            0xDC => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0xDF => {
                let (a, _) = self.absx(bus);
                self.dcp_mem(bus, a);
                7
            }
            0xE2 => {
                let _ = self.imm(bus);
                2
            }
            0xE3 => {
                let a = self.izx(bus);
                self.isc_mem(bus, a);
                8
            }
            0xE7 => {
                let a = self.zp(bus);
                self.isc_mem(bus, a);
                5
            }
            0xEB => {
                let v = self.imm(bus);
                self.sbc(v);
                2
            }
            0xEF => {
                let a = self.abs(bus);
                self.isc_mem(bus, a);
                6
            }
            0xF3 => {
                let (a, _) = self.izy(bus);
                self.isc_mem(bus, a);
                8
            }
            0xF4 => {
                let a = self.zpx(bus);
                let _ = bus.read(a);
                4
            }
            0xF7 => {
                let a = self.zpx(bus);
                self.isc_mem(bus, a);
                6
            }
            0xFA => 2,
            0xFB => {
                let (a, _) = self.absy(bus);
                self.isc_mem(bus, a);
                7
            }
            0xFC => {
                let (a, cross) = self.absx(bus);
                let _ = bus.read(a);
                4 + cross as u8
            }
            0xFF => {
                let (a, _) = self.absx(bus);
                self.isc_mem(bus, a);
                7
            }
            _ => {
                self.jammed = true;
                2
            }
        };

        self.cycles += cycles as u64;
        cycles
    }
}
