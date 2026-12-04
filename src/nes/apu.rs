use crate::nes::{CPU_HZ, SAMPLE_RATE};

const LENGTH_TABLE: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];

const DUTY_TABLE: [[u8; 8]; 4] = [
    [0, 1, 0, 0, 0, 0, 0, 0],
    [0, 1, 1, 0, 0, 0, 0, 0],
    [0, 1, 1, 1, 1, 0, 0, 0],
    [1, 0, 0, 1, 1, 1, 1, 1],
];

const TRIANGLE_TABLE: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    13, 14, 15,
];

const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];

#[derive(Default, Clone)]
struct Envelope {
    start: bool,
    loop_flag: bool,
    constant: bool,
    volume: u8,
    divider: u8,
    decay: u8,
}

impl Envelope {
    fn clock(&mut self, period: u8) {
        if self.start {
            self.start = false;
            self.decay = 15;
            self.divider = period;
        } else if self.divider == 0 {
            self.divider = period;
            if self.decay > 0 {
                self.decay -= 1;
            } else if self.loop_flag {
                self.decay = 15;
            }
        } else {
            self.divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if self.constant {
            self.volume
        } else {
            self.decay
        }
    }
}

#[derive(Default)]
struct Pulse {
    enabled: bool,
    duty: u8,
    duty_pos: u8,
    timer: u16,
    period: u16,
    length: u8,
    halt: bool,
    envelope: Envelope,
    sweep_enabled: bool,
    sweep_period: u8,
    sweep_negate: bool,
    sweep_shift: u8,
    sweep_divider: u8,
    sweep_reload: bool,
    is_pulse2: bool,
}

impl Pulse {
    fn write_control(&mut self, value: u8) {
        self.duty = value >> 6;
        self.halt = value & 0x20 != 0;
        self.envelope.loop_flag = self.halt;
        self.envelope.constant = value & 0x10 != 0;
        self.envelope.volume = value & 0x0F;
    }

    fn write_sweep(&mut self, value: u8) {
        self.sweep_enabled = value & 0x80 != 0;
        self.sweep_period = (value >> 4) & 7;
        self.sweep_negate = value & 0x08 != 0;
        self.sweep_shift = value & 7;
        self.sweep_reload = true;
    }

    fn write_timer_high(&mut self, value: u8) {
        self.period = (self.period & 0x00FF) | (((value as u16) & 0x07) << 8);
        if self.enabled {
            self.length = LENGTH_TABLE[(value >> 3) as usize];
        }
        self.duty_pos = 0;
        self.envelope.start = true;
    }

    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            self.duty_pos = (self.duty_pos + 1) & 7;
        } else {
            self.timer -= 1;
        }
    }

    fn clock_envelope(&mut self) {
        self.envelope.clock(self.envelope.volume);
    }

    fn clock_length(&mut self) {
        if !self.halt && self.length > 0 {
            self.length -= 1;
        }
    }

    fn clock_sweep(&mut self) {
        if self.sweep_divider == 0 && self.sweep_enabled && self.sweep_shift > 0 && self.length > 0
        {
            let change = self.period >> self.sweep_shift;
            let target = if self.sweep_negate {
                self.period
                    .wrapping_sub(change)
                    .wrapping_sub(if self.is_pulse2 { 0 } else { 1 })
            } else {
                self.period.wrapping_add(change)
            };
            if self.period >= 8 && target <= 0x7FF {
                self.period = target;
            }
        }
        if self.sweep_divider == 0 || self.sweep_reload {
            self.sweep_divider = self.sweep_period;
            self.sweep_reload = false;
        } else {
            self.sweep_divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled
            || self.length == 0
            || self.period < 8
            || DUTY_TABLE[self.duty as usize][self.duty_pos as usize] == 0
        {
            0
        } else {
            self.envelope.output()
        }
    }
}

#[derive(Default)]
struct Triangle {
    enabled: bool,
    control: bool,
    linear_reload_value: u8,
    linear: u8,
    linear_reload: bool,
    timer: u16,
    period: u16,
    length: u8,
    sequence: u8,
}

impl Triangle {
    fn write_linear(&mut self, value: u8) {
        self.control = value & 0x80 != 0;
        self.linear_reload_value = value & 0x7F;
        if self.control {
            self.linear_reload = true;
        }
    }

    fn write_timer_high(&mut self, value: u8) {
        self.period = (self.period & 0x00FF) | (((value as u16) & 0x07) << 8);
        if self.enabled {
            self.length = LENGTH_TABLE[(value >> 3) as usize];
        }
        self.linear_reload = true;
    }

    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            if self.length > 0 && self.linear > 0 && self.period >= 2 {
                self.sequence = (self.sequence + 1) & 31;
            }
        } else {
            self.timer -= 1;
        }
    }

    fn clock_linear(&mut self) {
        if self.linear_reload {
            self.linear = self.linear_reload_value;
        } else if self.linear > 0 {
            self.linear -= 1;
        }
        if !self.control {
            self.linear_reload = false;
        }
    }

    fn clock_length(&mut self) {
        if !self.control && self.length > 0 {
            self.length -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length == 0 || self.linear == 0 || self.period < 2 {
            0
        } else {
            TRIANGLE_TABLE[self.sequence as usize]
        }
    }
}

#[derive(Default)]
struct Noise {
    enabled: bool,
    mode: bool,
    timer: u16,
    period: u16,
    length: u8,
    halt: bool,
    envelope: Envelope,
    shift: u16,
}

impl Noise {
    fn new() -> Self {
        Self {
            shift: 1,
            ..Default::default()
        }
    }

    fn write_control(&mut self, value: u8) {
        self.halt = value & 0x20 != 0;
        self.envelope.loop_flag = self.halt;
        self.envelope.constant = value & 0x10 != 0;
        self.envelope.volume = value & 0x0F;
    }

    fn write_period(&mut self, value: u8) {
        self.mode = value & 0x80 != 0;
        self.period = NOISE_PERIODS[(value & 0x0F) as usize];
    }

    fn write_length(&mut self, value: u8) {
        if self.enabled {
            self.length = LENGTH_TABLE[(value >> 3) as usize];
        }
        self.envelope.start = true;
    }

    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            let bit = if self.mode {
                (self.shift ^ (self.shift >> 6)) & 1
            } else {
                (self.shift ^ (self.shift >> 1)) & 1
            };
            self.shift = (self.shift >> 1) | (bit << 14);
        } else {
            self.timer -= 1;
        }
    }

    fn clock_envelope(&mut self) {
        self.envelope.clock(self.envelope.volume);
    }

    fn clock_length(&mut self) {
        if !self.halt && self.length > 0 {
            self.length -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length == 0 || self.shift & 1 != 0 {
            0
        } else {
            self.envelope.output()
        }
    }
}

pub struct Apu {
    pulse1: Pulse,
    pulse2: Pulse,
    triangle: Triangle,
    noise: Noise,
    frame_mode: bool,
    frame_cycle: u32,
    frame_irq: bool,
    irq_inhibit: bool,
    samples: Vec<f32>,
    sample_accum: f64,
    sample_rate: f64,
    dc_input: f32,
    dc_output: f32,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    pub fn new() -> Self {
        Self {
            pulse1: Pulse::default(),
            pulse2: Pulse {
                is_pulse2: true,
                ..Default::default()
            },
            triangle: Triangle::default(),
            noise: Noise::new(),
            frame_mode: false,
            frame_cycle: 0,
            frame_irq: false,
            irq_inhibit: false,
            samples: Vec::with_capacity(4096),
            sample_accum: 0.0,
            sample_rate: SAMPLE_RATE as f64,
            dc_input: 0.0,
            dc_output: 0.0,
        }
    }

    pub fn reset(&mut self) {
        let sample_rate = self.sample_rate;
        *self = Self::new();
        self.sample_rate = sample_rate;
    }

    pub fn set_sample_rate(&mut self, rate: u32) {
        self.sample_rate = rate.max(8000) as f64;
    }

    pub fn drain_samples(&mut self, out: &mut Vec<f32>) {
        out.append(&mut self.samples);
    }

    pub fn frame_irq(&self) -> bool {
        self.frame_irq
    }

    fn clock_frame_counter(&mut self) {
        // 240 Hz quarter frames / 120 Hz half frames, at the CPU clock.
        self.frame_cycle += 1;
        let quarter = [7457u32, 14913, 22371, 29829];
        let half = [14913u32, 29829];

        if self.frame_mode {
            if [7457u32, 14913, 22371, 37281].contains(&self.frame_cycle) {
                self.clock_quarter();
            }
            if [14913u32, 37281].contains(&self.frame_cycle) {
                self.clock_half();
            }
            if self.frame_cycle >= 37281 {
                self.frame_cycle = 0;
            }
        } else {
            if quarter.contains(&self.frame_cycle) {
                self.clock_quarter();
            }
            if half.contains(&self.frame_cycle) {
                self.clock_half();
            }
            // The frame IRQ flag is held for three consecutive APU clocks.
            // This matters to games/tests that read $4015 on adjacent cycles.
            if (29831..=29833).contains(&self.frame_cycle) && !self.irq_inhibit {
                self.frame_irq = true;
            }
            if self.frame_cycle >= 29834 {
                self.frame_cycle = 0;
            }
        }
    }

    fn clock_quarter(&mut self) {
        self.pulse1.clock_envelope();
        self.pulse2.clock_envelope();
        self.noise.clock_envelope();
        self.triangle.clock_linear();
    }

    fn clock_half(&mut self) {
        self.pulse1.clock_length();
        self.pulse2.clock_length();
        self.triangle.clock_length();
        self.noise.clock_length();
        self.pulse1.clock_sweep();
        self.pulse2.clock_sweep();
    }

    pub fn clock(&mut self) {
        self.pulse1.clock_timer();
        self.pulse2.clock_timer();
        self.triangle.clock_timer();
        self.noise.clock_timer();
        self.clock_frame_counter();

        self.sample_accum += self.sample_rate / CPU_HZ;
        while self.sample_accum >= 1.0 {
            self.sample_accum -= 1.0;
            let p1 = self.pulse1.output() as f32;
            let p2 = self.pulse2.output() as f32;
            let t = self.triangle.output() as f32;
            let n = self.noise.output() as f32;

            let pulse = if p1 + p2 > 0.0 {
                95.88 / (8128.0 / (p1 + p2) + 100.0)
            } else {
                0.0
            };
            let tnd = if t + n > 0.0 {
                159.79 / (1.0 / (t / 8227.0 + n / 12241.0) + 100.0)
            } else {
                0.0
            };
            let sample = pulse + tnd;
            // DC blocker.
            let filtered = sample - self.dc_input + 0.999 * self.dc_output;
            self.dc_input = sample;
            self.dc_output = filtered;
            // The nonlinear mixer peaks near 0.63 even with every channel at
            // full volume, so this leaves headroom for the frontend volume.
            self.samples.push(filtered);
        }
    }

    pub fn cpu_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x4015 => {
                let mut value = 0u8;
                if self.pulse1.length > 0 {
                    value |= 0x01;
                }
                if self.pulse2.length > 0 {
                    value |= 0x02;
                }
                if self.triangle.length > 0 {
                    value |= 0x04;
                }
                if self.noise.length > 0 {
                    value |= 0x08;
                }
                if self.frame_irq {
                    value |= 0x40;
                }
                self.frame_irq = false;
                value
            }
            _ => 0,
        }
    }

    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        match addr {
            0x4000 => self.pulse1.write_control(value),
            0x4001 => self.pulse1.write_sweep(value),
            0x4002 => {
                self.pulse1.period = (self.pulse1.period & 0x0700) | value as u16;
            }
            0x4003 => self.pulse1.write_timer_high(value),
            0x4004 => self.pulse2.write_control(value),
            0x4005 => self.pulse2.write_sweep(value),
            0x4006 => {
                self.pulse2.period = (self.pulse2.period & 0x0700) | value as u16;
            }
            0x4007 => self.pulse2.write_timer_high(value),
            0x4008 => self.triangle.write_linear(value),
            0x400A => {
                self.triangle.period = (self.triangle.period & 0x0700) | value as u16;
            }
            0x400B => self.triangle.write_timer_high(value),
            0x400C => self.noise.write_control(value),
            0x400E => self.noise.write_period(value),
            0x400F => self.noise.write_length(value),
            0x4015 => {
                self.pulse1.enabled = value & 0x01 != 0;
                self.pulse2.enabled = value & 0x02 != 0;
                self.triangle.enabled = value & 0x04 != 0;
                self.noise.enabled = value & 0x08 != 0;
                if value & 0x01 == 0 {
                    self.pulse1.length = 0;
                }
                if value & 0x02 == 0 {
                    self.pulse2.length = 0;
                }
                if value & 0x04 == 0 {
                    self.triangle.length = 0;
                }
                if value & 0x08 == 0 {
                    self.noise.length = 0;
                }
            }
            0x4017 => {
                self.frame_mode = value & 0x80 != 0;
                self.irq_inhibit = value & 0x40 != 0;
                if self.irq_inhibit {
                    self.frame_irq = false;
                }
                self.frame_cycle = 0;
                if self.frame_mode {
                    self.clock_quarter();
                    self.clock_half();
                }
            }
            _ => {}
        }
    }
}
