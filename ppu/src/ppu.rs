//! Top-level PPU: owns the registers and the video memories, and drives the timing.
//!
//! `write` and `read` dispatch the CPU accesses to $2100-$213F toward the right
//! register or memory (VRAM, CGRAM, OAM), including the BG and Mode 7 scroll latches.
//! `tick` advances the PPU by one master cycle and reports dot, H-Blank,
//! scanline, V-Blank and frame boundaries through `PpuEvent`.

use crate::cgram::CGRAM;
use crate::constants::*;
use crate::oam::OAM;
use crate::registers::PPURegisters;
use crate::vram::VRAM;
use common::snes_address::SnesAddress;
use common::u16_split::U16Split;

/// Timing event raised by `PPU::tick`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PpuEvent {
    /// A new dot began mid-scanline.
    DotStart,
    /// A new dot began, and it is the first dot of H-Blank.
    HBlankStart,
    /// A new scanline began. Implies a new dot and the end of H-Blank.
    ScanlineStart(ScanlineKind),
}

/// Kind of scanline reported by `PpuEvent::ScanlineStart`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanlineKind {
    /// Any line that isn't a V-Blank boundary, visible or not.
    Normal,
    /// First line of V-Blank (225, or 240 with overscan).
    VBlankStart,
    /// Line 0: V-Blank ends and a new frame begins.
    FrameStart,
}

/// The PPU: registers, video memories and timing counters.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PPU {
    /// PPU registers and internal latches.
    pub regs: PPURegisters,
    /// Video memory.
    pub vram: VRAM,
    /// Palette memory.
    pub cgram: CGRAM,
    /// Sprite attribute memory.
    pub oam: OAM,

    // Timing
    /// Current scanline (0..262, or 0..263 in interlace on field 0).
    pub scanline: u16,
    /// Master cycles elapsed inside the current scanline (0..1364).
    pub h_cycles: u32,
    /// Number of frames elapsed since power-on.
    pub frame: u64,
    /// Vertical mosaic counter: lines left in the current mosaic block (0 = stopped).
    pub mosaic_vcounter: u8,

    /// PPU1 (5C77) open bus (MDR): last value read from a PPU1 register.
    pub ppu1_open_bus: u8,
    /// PPU2 (5C78) open bus (MDR): last value read from a PPU2 register.
    pub ppu2_open_bus: u8,
}

impl Default for PPU {
    fn default() -> Self {
        Self::new()
    }
}

impl PPU {
    /// First PPU register ($2100), in banks $00-$3F and $80-$BF.
    pub const FIRST_REGISTER: u16 = 0x2100;
    /// Last PPU register ($213F), in banks $00-$3F and $80-$BF.
    pub const LAST_REGISTER: u16 = 0x213F;

    /// True if `addr` is a PPU register: $2100-$213F of banks $00-$3F and $80-$BF.
    pub fn is_register(addr: SnesAddress) -> bool {
        matches!(addr.bank, 0x00..=0x3F | 0x80..=0xBF)
            && (Self::FIRST_REGISTER..=Self::LAST_REGISTER).contains(&addr.addr)
    }

    /// Creates a PPU at the start of scanline 0 of frame 0.
    pub fn new() -> Self {
        Self {
            regs: PPURegisters::new(),
            vram: VRAM::new(),
            cgram: CGRAM::new(),
            oam: OAM::new(),
            scanline: 0,
            h_cycles: 0,
            frame: 0,
            mosaic_vcounter: 0,
            ppu1_open_bus: 0,
            ppu2_open_bus: 0,
        }
    }

    /// Interlace field (STAT78 bit 7). Toggles at the start of every frame.
    pub fn field(&self) -> bool {
        !self.frame.is_multiple_of(2)
    }

    /// Handles a CPU write to a PPU register ($2100-$2133).
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            // ==========================
            // DISPLAY
            // ==========================
            0x2100 => self.regs.inidisp = value,
            0x2133 => self.regs.setini = value, // TODO

            // ==========================
            // OAM
            // ==========================
            0x2101 => self.regs.objsel = value,
            0x2102 => {
                *self.regs.oamadd.lo_mut() = value;
                self.oam.write_addr(self.regs.oamadd);
            }
            0x2103 => {
                *self.regs.oamadd.hi_mut() = value & 0x81;
                self.oam.write_addr(self.regs.oamadd);
            }
            0x2104 => self.oam.write_data(value),

            // ==========================
            // BACKGROUNDS
            // ==========================
            0x2105 => self.regs.bgmode = value,
            0x2106 => self.regs.mosaic = value,
            0x2107 => self.regs.bgsc[0] = value,
            0x2108 => self.regs.bgsc[1] = value,
            0x2109 => self.regs.bgsc[2] = value,
            0x210A => self.regs.bgsc[3] = value,
            0x210B => self.regs.bg12nba = value,
            0x210C => self.regs.bg34nba = value,

            // BG1HOFS / M7HOFS - same address ($210D)
            0x210D => {
                // BG1HOFS (W8x2): result = (value << 8) | (bgofs_latch & ~7) | (bghofs_latch & 7)
                let lo = (self.regs.bgofs_latch & !0x07) | (self.regs.bghofs_latch & 0x07);
                let hi = value & 0x03;
                *self.regs.bg1hofs.lo_mut() = lo;
                *self.regs.bg1hofs.hi_mut() = hi;
                // M7HOFS (W8x2): result = (value << 8) | mode7_latch
                let m7lo = self.regs.mode7_latch;
                *self.regs.m7hofs.lo_mut() = m7lo;
                *self.regs.m7hofs.hi_mut() = value;
                // Update latches
                self.regs.bgofs_latch = value;
                self.regs.bghofs_latch = value;
                self.regs.mode7_latch = value;
            }

            // BG1VOFS / M7VOFS - same address ($210E)
            0x210E => {
                // BG1VOFS (W8x2): result = (value << 8) | bgofs_latch
                let lo = self.regs.bgofs_latch;
                let hi = value & 0x03;
                *self.regs.bg1vofs.lo_mut() = lo;
                *self.regs.bg1vofs.hi_mut() = hi;
                // M7VOFS (W8x2): result = (value << 8) | mode7_latch
                let m7lo = self.regs.mode7_latch;
                *self.regs.m7vofs.lo_mut() = m7lo;
                *self.regs.m7vofs.hi_mut() = value;
                // Update latches
                self.regs.bgofs_latch = value;
                self.regs.mode7_latch = value;
            }

            // BG2HOFS ($210F)
            0x210F => {
                let lo = (self.regs.bgofs_latch & !0x07) | (self.regs.bghofs_latch & 0x07);
                let hi = value & 0x03;
                *self.regs.bghofs[0].lo_mut() = lo;
                *self.regs.bghofs[0].hi_mut() = hi;
                self.regs.bgofs_latch = value;
                self.regs.bghofs_latch = value;
            }

            // BG2VOFS ($2110)
            0x2110 => {
                let lo = self.regs.bgofs_latch;
                let hi = value & 0x03;
                *self.regs.bgvofs[0].lo_mut() = lo;
                *self.regs.bgvofs[0].hi_mut() = hi;
                self.regs.bgofs_latch = value;
            }

            // BG3HOFS ($2111)
            0x2111 => {
                let lo = (self.regs.bgofs_latch & !0x07) | (self.regs.bghofs_latch & 0x07);
                let hi = value & 0x03;
                *self.regs.bghofs[1].lo_mut() = lo;
                *self.regs.bghofs[1].hi_mut() = hi;
                self.regs.bgofs_latch = value;
                self.regs.bghofs_latch = value;
            }

            // BG3VOFS ($2112)
            0x2112 => {
                let lo = self.regs.bgofs_latch;
                let hi = value & 0x03;
                *self.regs.bgvofs[1].lo_mut() = lo;
                *self.regs.bgvofs[1].hi_mut() = hi;
                self.regs.bgofs_latch = value;
            }

            // BG4HOFS ($2113)
            0x2113 => {
                let lo = (self.regs.bgofs_latch & !0x07) | (self.regs.bghofs_latch & 0x07);
                let hi = value & 0x03;
                *self.regs.bghofs[2].lo_mut() = lo;
                *self.regs.bghofs[2].hi_mut() = hi;
                self.regs.bgofs_latch = value;
                self.regs.bghofs_latch = value;
            }

            // BG4VOFS ($2114)
            0x2114 => {
                let lo = self.regs.bgofs_latch;
                let hi = value & 0x03;
                *self.regs.bgvofs[2].lo_mut() = lo;
                *self.regs.bgvofs[2].hi_mut() = hi;
                self.regs.bgofs_latch = value;
            }

            // ==========================
            // VRAM
            // ==========================
            0x2115 => self.regs.vmain = value,
            0x2116 => self.vram.write_vmadd_low(&mut self.regs, value),
            0x2117 => self.vram.write_vmadd_high(&mut self.regs, value),
            0x2118 => self.vram.write_vmdatal(&mut self.regs, value),
            0x2119 => self.vram.write_vmdatah(&mut self.regs, value),

            // ==========================
            // Mode 7
            // ==========================
            0x211A => self.regs.m7sel = value, // TODO
            0x211B => {
                // M7A (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7a.lo_mut() = lo;
                *self.regs.m7a.hi_mut() = value;
                self.regs.mode7_latch = value;
                self.update_mode7_multiply();
            }
            0x211C => {
                // M7B (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7b.lo_mut() = lo;
                *self.regs.m7b.hi_mut() = value;
                self.regs.mode7_latch = value;
                self.update_mode7_multiply();
            }
            0x211D => {
                // M7C (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7c.lo_mut() = lo;
                *self.regs.m7c.hi_mut() = value;
                self.regs.mode7_latch = value;
            }
            0x211E => {
                // M7D (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7d.lo_mut() = lo;
                *self.regs.m7d.hi_mut() = value;
                self.regs.mode7_latch = value;
            }
            0x211F => {
                // M7X (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7x.lo_mut() = lo;
                *self.regs.m7x.hi_mut() = value;
                self.regs.mode7_latch = value;
            }
            0x2120 => {
                // M7Y (W8x2)
                let lo = self.regs.mode7_latch;
                *self.regs.m7y.lo_mut() = lo;
                *self.regs.m7y.hi_mut() = value;
                self.regs.mode7_latch = value;
            }

            // ==========================
            // CGRAM
            // ==========================
            0x2121 => self.cgram.write_addr(&mut self.regs, value),
            0x2122 => self.cgram.write_data(&mut self.regs, value),

            // ==========================
            // Window
            // ==========================
            0x2123 => self.regs.w12sel = value,  // TODO
            0x2124 => self.regs.w34sel = value,  // TODO
            0x2125 => self.regs.wobjsel = value, // TODO
            0x2126 => self.regs.wh0 = value,     // TODO
            0x2127 => self.regs.wh1 = value,     // TODO
            0x2128 => self.regs.wh2 = value,     // TODO
            0x2129 => self.regs.wh3 = value,     // TODO
            0x212A => self.regs.wbglog = value,  // TODO
            0x212B => self.regs.wobjlog = value, // TODO

            // ==========================
            // COLOR MATH / LAYER ENABLE
            // ==========================
            0x212C => self.regs.tm = value,
            0x212D => self.regs.ts = value,
            0x212E => self.regs.tmw = value, // TODO
            0x212F => self.regs.tsw = value, // TODO
            0x2130 => self.regs.cgwsel = value,
            0x2131 => self.regs.cgadsub = value,
            0x2132 => {
                // COLDATA: bits 7-5 select B/G/R channels, bits 4-0 = intensity.
                let intensity = (value & 0x1F) as u16;
                if value & 0x20 != 0 {
                    self.regs.coldata = (self.regs.coldata & !0x001F) | intensity;
                }
                if value & 0x40 != 0 {
                    self.regs.coldata = (self.regs.coldata & !0x03E0) | (intensity << 5);
                }
                if value & 0x80 != 0 {
                    self.regs.coldata = (self.regs.coldata & !0x7C00) | (intensity << 10);
                }
            }

            _ => {
                println!(
                    "PPU WRITE IGNORED: ${:04X} = {:02X} (register not handled by PPU)",
                    addr, value
                );
            }
        }
    }

    /// Handles a CPU read from a PPU register ($2134-$213F); `cpu_open_bus` is returned for undriven registers.
    pub fn read(&mut self, addr: u16, cpu_open_bus: u8) -> u8 {
        match addr {
            // Multiply result (PPU1)
            0x2134 => self.ppu1_read(self.regs.mpy as u8, 0xFF),
            0x2135 => self.ppu1_read((self.regs.mpy >> 8) as u8, 0xFF),
            0x2136 => self.ppu1_read((self.regs.mpy >> 16) as u8, 0xFF),

            // SLHV (PPU1) - drives no lines: strobes the H/V latch, returns CPU
            // open bus, leaves both PPU MDRs untouched.
            0x2137 => {
                self.latch_hv_counters();
                cpu_open_bus
            }

            // OAM (PPU1)
            0x2138 => {
                let v = self.oam.read_data();
                self.ppu1_read(v, 0xFF)
            }

            // VRAM (PPU1)
            0x2139 => {
                let v = self.vram.read_vmdatal(&mut self.regs);
                self.ppu1_read(v, 0xFF)
            }
            0x213A => {
                let v = self.vram.read_vmdatah(&mut self.regs);
                self.ppu1_read(v, 0xFF)
            }

            // CGRAM (PPU2) - high byte drives only bits 0-6, bit 7 open bus
            0x213B => {
                let (v, mask) = self.cgram.read_data(&mut self.regs);
                self.ppu2_read(v, mask)
            }

            // H/V counters (PPU2). 9-bit values, read low-then-high. The high
            // read drives only bit 0 (counter bit 8); bits 1-7 are open bus.
            0x213C => {
                let (v, mask) = if self.regs.ophct_latch.phase.is_high() {
                    (((self.regs.ophct >> 8) & 0x01) as u8, 0x01)
                } else {
                    (*self.regs.ophct.lo(), 0xFF)
                };
                self.regs.ophct_latch.phase.flip();
                self.ppu2_read(v, mask)
            }
            0x213D => {
                let (v, mask) = if self.regs.opvct_latch.phase.is_high() {
                    (((self.regs.opvct >> 8) & 0x01) as u8, 0x01)
                } else {
                    (*self.regs.opvct.lo(), 0xFF)
                };
                self.regs.opvct_latch.phase.flip();
                self.ppu2_read(v, mask)
            }

            // STAT77 (PPU1) - TRMx VVVV, bit 4 = PPU1 open bus
            0x213E => {
                let mut val: u8 = 0x01; // bits 3-0: PPU1 version
                // bit 5: master/slave (PPU1 pin 25) = 0
                if self.oam.range_over {
                    val |= 0x40; // bit 6: range over (>32 sprites on the line)
                }
                if self.oam.time_over {
                    val |= 0x80; // bit 7: time over (>34 sprite tiles on the line)
                }
                self.ppu1_read(val, 0xEF) // bit 4 undriven -> PPU1 open bus
            }

            // STAT78 (PPU2) - FLxM VVVV, bit 5 = PPU2 open bus
            0x213F => {
                let mut val: u8 = 0x01; // bits 3-0: PPU2 version
                // bit 4: 0 = 60Hz/NTSC
                if self.regs.counter_latch {
                    val |= 0x40; // bit 6: H/V counter latch flag
                }
                if self.field() {
                    val |= 0x80; // bit 7: interlace field (toggles each frame)
                }
                let result = self.ppu2_read(val, 0xDF); // bit 5 undriven
                self.regs.read_stat78_side_effects();
                result
            }

            // Write-only registers ($2100-$2133) and everything else read back
            // as CPU open bus; the PPU drives nothing here.
            _ => cpu_open_bus,
        }
    }

    // Driven bits from `value`, the rest from the PPU1 latch; then latch the
    // whole byte. `driven_mask` = 1 for every bit the register actually drives.
    fn ppu1_read(&mut self, value: u8, driven_mask: u8) -> u8 {
        let result = (value & driven_mask) | (self.ppu1_open_bus & !driven_mask);
        self.ppu1_open_bus = result;
        result
    }

    fn ppu2_read(&mut self, value: u8, driven_mask: u8) -> u8 {
        let result = (value & driven_mask) | (self.ppu2_open_bus & !driven_mask);
        self.ppu2_open_bus = result;
        result
    }

    /// Latch the current beam position into OPHCT/OPVCT and raise the STAT78
    /// counter-latch flag. Triggered by an SLHV ($2137) read.
    fn latch_hv_counters(&mut self) {
        self.regs.ophct = self.dot() & 0x01FF; // 9-bit H counter (dot 0..339)
        self.regs.opvct = self.scanline & 0x01FF; // 9-bit V counter
        self.regs.counter_latch = true;
    }

    /// Signed 16-bit M7A * signed 8-bit (high byte of M7B) -> signed 24-bit,
    /// exposed through MPYL/M/H ($2134-$2136). Recomputed on every M7A/M7B write.
    fn update_mode7_multiply(&mut self) {
        let a = self.regs.m7a as i16 as i32;
        let b = (self.regs.m7b >> 8) as u8 as i8 as i32;
        self.regs.mpy = ((a * b) as u32) & 0x00FF_FFFF;
    }

    /// First master cycle of `dot` on the current scanline. Dots after 323 start
    /// 2 cycles later, and dots after 327 start 4 cycles later, except on the short scanline.
    pub fn dot_start_cycle(&self, dot: u16) -> u32 {
        let mut cycle = dot as u32 * 4;
        if self.scanline_length() == MASTER_CYCLES_SHORT_SCANLINE {
            return cycle;
        }
        if dot > 323 {
            cycle += 2;
        }
        if dot > 327 {
            cycle += 2;
        }
        cycle
    }

    /// Current dot (0..339). Dots 323 and 327 last 6 master cycles instead of 4,
    /// except on the short scanline where every dot lasts 4.
    pub fn dot(&self) -> u16 {
        let h = self.h_cycles;
        if self.scanline_length() == MASTER_CYCLES_SHORT_SCANLINE {
            return (h / 4) as u16;
        }
        let dot = match h {
            0..1292 => h / 4,
            1292..1298 => 323,
            1298..1310 => 324 + (h - 1298) / 4,
            1310..1316 => 327,
            _ => 328 + (h - 1316) / 4,
        };
        dot as u16
    }

    /// Number of pixels of the current line already output (0-256).
    pub fn output_x(&self) -> usize {
        (self.dot().saturating_sub(FIRST_PIXEL_DOT) as usize).min(SCREEN_WIDTH)
    }

    /// Returns true if screen interlace is on (SETINI bit 0).
    pub fn interlace(&self) -> bool {
        self.regs.setini & 0x01 != 0
    }

    /// Returns true if OBJ interlace is on (SETINI bit 1).
    pub fn obj_interlace(&self) -> bool {
        self.regs.setini & 0x02 != 0
    }

    /// Field 1 shortens scanline 240 to 1360 cycles instead of 1364, only without interlace.
    fn scanline_length(&self) -> u32 {
        if !self.interlace() && self.field() && self.scanline == SHORT_SCANLINE {
            MASTER_CYCLES_SHORT_SCANLINE
        } else {
            MASTER_CYCLES_PER_SCANLINE
        }
    }

    /// Lines in the current frame: 262, or 263 in interlace on field 0.
    pub fn scanlines_per_frame(&self) -> u16 {
        if self.interlace() && !self.field() {
            SCANLINES_PER_FRAME + 1
        } else {
            SCANLINES_PER_FRAME
        }
    }

    /// Returns the first V-Blank line: 225, or 240 with overscan (SETINI bit 2).
    pub fn vblank_start_line(&self) -> u16 {
        if self.regs.setini & 0x04 != 0 {
            VBLANK_START_LINE_OVERSCAN
        } else {
            VBLANK_START_LINE
        }
    }

    /// Framebuffer row this scanline draws into, if it's a visible one.
    /// Scanline 0 is the dummy/pre-render line; 1..=224 are visible.
    pub fn visible_line(&self) -> Option<usize> {
        (1..=SCREEN_HEIGHT as u16)
            .contains(&self.scanline)
            .then(|| self.scanline as usize - 1)
    }

    /// Row the PPU evaluates sprites for, if this scanline is active.
    /// Lines 1..=224 are active, or 1..=239 with overscan (SETINI bit 2).
    /// Unlike `visible_line`, not limited to the 224 framebuffer rows.
    pub fn active_line(&self) -> Option<usize> {
        (1..self.vblank_start_line())
            .contains(&self.scanline)
            .then(|| self.scanline as usize - 1)
    }

    /// Lines since the top of the current vertical mosaic block (MOSAIC size - counter).
    /// Negative if the size was lowered in the middle of a block.
    pub fn mosaic_voffset(&self) -> i16 {
        self.regs.mosaic_size() as i16 - self.mosaic_vcounter as i16
    }

    // Vertical mosaic counter, updated at the start of each scanline.
    // Reloaded at line 1 if a BG uses mosaic, then counts down and restarts at the end of each block.
    fn update_mosaic_vcounter(&mut self) {
        let size = self.regs.mosaic_size();
        let reload = if self.regs.any_mosaic() { size } else { 0 };
        if self.scanline == 1 {
            self.mosaic_vcounter = if reload != 0 { size + 1 } else { 0 };
        }
        if self.mosaic_vcounter != 0 {
            self.mosaic_vcounter -= 1;
            if self.mosaic_vcounter == 0 {
                self.mosaic_vcounter = reload;
            }
        }
    }

    /// Advance one master cycle.
    pub fn tick(&mut self) -> Option<PpuEvent> {
        let prev_dot = self.dot();
        self.h_cycles += 1;

        if self.h_cycles >= self.scanline_length() {
            self.h_cycles = 0;
            self.scanline += 1;

            let kind = if self.scanline >= self.scanlines_per_frame() {
                self.scanline = 0;
                self.frame += 1;
                ScanlineKind::FrameStart
            } else if self.scanline == self.vblank_start_line() {
                ScanlineKind::VBlankStart
            } else {
                ScanlineKind::Normal
            };

            self.update_mosaic_vcounter();

            // At the start of V-Blank, the internal OAM address goes back to OAMADD
            if kind == ScanlineKind::VBlankStart && !self.force_blank() {
                self.oam.write_addr(self.regs.oamadd);
            }

            // STAT77 overflow flags: cleared at the end of V-Blank, then accumulated
            // over the visible lines. Force blank disables sprite evaluation: no update, no clear.
            if !self.force_blank() {
                if kind == ScanlineKind::FrameStart {
                    self.oam.clear_flags();
                }
                // Same row numbering as the renderer (framebuffer row = scanline - 1).
                if let Some(row) = self.active_line() {
                    let objsel = self.regs.objsel;
                    let oamadd = self.regs.oamadd;
                    let obj_interlace = self.obj_interlace();
                    let (_, time_over, range_over) =
                        self.oam.eval_sprites_for_scanline(row, objsel, oamadd, obj_interlace);
                    self.oam.latch_flags(time_over, range_over);
                }
            }

            Some(PpuEvent::ScanlineStart(kind))
        } else if self.dot() != prev_dot {
            if self.dot() == HBLANK_START_DOT {
                Some(PpuEvent::HBlankStart)
            } else {
                Some(PpuEvent::DotStart)
            }
        } else {
            None
        }
    }

    /// Returns true if forced blanking is on (INIDISP bit 7).
    pub fn force_blank(&self) -> bool {
        (self.regs.inidisp & 0x80) != 0
    }

    /// Returns the screen brightness (INIDISP bits 0-3, 0-15).
    pub fn brightness(&self) -> u8 {
        self.regs.inidisp & 0x0F
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::snes_address::snes_addr;

    // (register address, getter into PPURegisters)
    type RegCase = (u16, fn(&PPURegisters) -> u8);

    // ============================================================
    // PPU::new
    // ============================================================

    /// A freshly created PPU sits at the very start of scanline 0 of frame 0.
    #[test]
    fn test_new_initial_state() {
        let ppu = PPU::new();
        assert_eq!(ppu.scanline, 0);
        assert_eq!(ppu.h_cycles, 0);
        assert_eq!(ppu.dot(), 0);
        assert_eq!(ppu.frame, 0);
        assert!(!ppu.field());
    }

    // ============================================================
    // $2100 - INIDISP: force_blank / brightness
    // ============================================================

    /// force_blank must return true when bit 7 of INIDISP is set, false otherwise.
    /// brightness must return only the lower 4 bits of INIDISP.
    #[test]
    fn test_inidisp() {
        let mut ppu = PPU::new();

        ppu.write(0x2100, 0x80);
        assert!(ppu.force_blank());
        assert_eq!(ppu.brightness(), 0);

        ppu.write(0x2100, 0x0F);
        assert!(!ppu.force_blank());

        ppu.write(0x2100, 0xFF);
        assert_eq!(ppu.brightness(), 0x0F);
    }

    // ============================================================
    // $2101–$2104 - OAM
    // ============================================================

    // Writing $2101 must update objsel.
    // Writing $2102/$2103 must update oamadd (only bit 0 of the high byte is valid).
    // Writing $2104 twice must commit a table-1 word, readable back via $2138.
    #[test]
    fn test_write_oam_registers() {
        let mut ppu = PPU::new();

        ppu.write(0x2101, 0xA5);
        assert_eq!(ppu.regs.objsel, 0xA5);

        ppu.write(0x2102, 0x7F);
        assert_eq!(*ppu.regs.oamadd.lo(), 0x7F);

        ppu.write(0x2103, 0x01);
        assert_eq!(*ppu.regs.oamadd.hi(), 0x01);

        // Point at OAM address 0 and write a full table-1 word (write-twice:
        // low byte latched, high byte commits both). Then read it back.
        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        ppu.write(0x2104, 0xBE); // low byte -> latched
        ppu.write(0x2104, 0xEF); // high byte -> commits (0xBE, 0xEF)

        // Reset the read address to 0 and read the two bytes back.
        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        assert_eq!(ppu.read(0x2138, 0), 0xBE);
        assert_eq!(ppu.read(0x2138, 0), 0xEF);
    }

    // ============================================================
    // $2105 - BGMODE / bg_mode()
    // ============================================================

    /// Writing $2105 must update bgmode.
    /// bg_mode must return only bits[2:0] of BGMODE.
    #[test]
    fn test_bgmode() {
        let mut ppu = PPU::new();

        ppu.write(0x2105, 0b11110111);
        assert_eq!(ppu.regs.bg_mode(), 7);

        ppu.write(0x2105, 0b11111000);
        assert_eq!(ppu.regs.bg_mode(), 0);
    }

    // ============================================================
    // $2106 - MOSAIC
    // ============================================================

    /// Writing $2106 must update mosaic.
    #[test]
    fn test_write_mosaic() {
        let mut ppu = PPU::new();
        ppu.write(0x2106, 0xF1);
        assert_eq!(ppu.regs.mosaic, 0xF1);
    }

    // ============================================================
    // $2107–$210A - BGxSC
    // ============================================================

    /// Writing $2107–$210A must update bgsc[0]–bgsc[3].
    #[test]
    fn test_write_bgsc() {
        let mut ppu = PPU::new();

        ppu.write(0x2107, 0xFC);
        assert_eq!(ppu.regs.bgsc[0], 0xFC);

        ppu.write(0x2108, 0x10);
        assert_eq!(ppu.regs.bgsc[1], 0x10);

        ppu.write(0x2109, 0x20);
        assert_eq!(ppu.regs.bgsc[2], 0x20);

        ppu.write(0x210A, 0x30);
        assert_eq!(ppu.regs.bgsc[3], 0x30);
    }

    // ============================================================
    // $210B–$210C - BG12NBA / BG34NBA / tiledata helpers
    // ============================================================

    /// Writing $210B/$210C must update bg12nba/bg34nba.
    /// Tiledata address helpers must derive correctly from the nibbles.
    #[test]
    fn test_bgnba_and_tiledata_addrs() {
        let mut ppu = PPU::new();

        ppu.write(0x210B, 0x01);
        assert_eq!(ppu.regs.bg12nba, 0x01);
        assert_eq!(ppu.regs.bg_tiledata_addr(0), 0x1000);

        ppu.write(0x210B, 0x00);
        assert_eq!(ppu.regs.bg_tiledata_addr(0), 0x0000);

        ppu.write(0x210B, 0x07);
        assert_eq!(ppu.regs.bg_tiledata_addr(0), 0x7000);

        // Bit 3 ignored: 0x0F -> 0x7000, 0x08 -> 0x0000
        ppu.write(0x210B, 0x0F);
        assert_eq!(ppu.regs.bg_tiledata_addr(0), 0x7000);
        ppu.write(0x210B, 0x08);
        assert_eq!(ppu.regs.bg_tiledata_addr(0), 0x0000);

        ppu.write(0x210C, 0x23);
        assert_eq!(ppu.regs.bg34nba, 0x23);
    }

    // ============================================================
    // $210D - BG1HOFS / M7HOFS (W8x2, shared address)
    // ============================================================

    /// BG1HOFS uses a write-twice mechanism via bgofs_latch/bghofs_latch.
    /// The result is: lo = (bgofs_latch & ~7) | (bghofs_latch & 7), hi = value & 0x03.
    /// M7HOFS uses mode7_latch: lo = mode7_latch, hi = value.
    #[test]
    fn test_write_bg1hofs_and_m7hofs() {
        let mut ppu = PPU::new();

        // First write: only updates latches, no commit yet
        ppu.write(0x210D, 0xAB);
        assert_eq!(ppu.regs.bgofs_latch, 0xAB);
        assert_eq!(ppu.regs.bghofs_latch, 0xAB);
        assert_eq!(ppu.regs.mode7_latch, 0xAB);

        // Second write commits both BG1HOFS and M7HOFS
        ppu.write(0x210D, 0x03);
        // BG1HOFS: lo = (0xAB & ~7) | (0xAB & 7) = 0xAB, hi = 0x03 & 0x03 = 0x03
        assert_eq!(ppu.regs.bg1hofs, 0x03AB);
        // M7HOFS: lo = 0xAB (first write's mode7_latch), hi = 0x03
        assert_eq!(ppu.regs.m7hofs, 0x03AB);

        // High byte of BG1HOFS masked to bits[1:0] (10-bit scroll)
        let mut ppu = PPU::new();
        ppu.write(0x210D, 0xFF);
        ppu.write(0x210D, 0xFF);
        assert_eq!(*ppu.regs.bg1hofs.hi(), 0x03);
    }

    // ============================================================
    // $210E - BG1VOFS / M7VOFS (W8x2, shared address)
    // ============================================================

    /// BG1VOFS: lo = bgofs_latch, hi = value & 0x03.
    /// M7VOFS: lo = mode7_latch, hi = value.
    #[test]
    fn test_write_bg1vofs_and_m7vofs() {
        let mut ppu = PPU::new();

        ppu.write(0x210E, 0x78);
        ppu.write(0x210E, 0x02);
        // BG1VOFS: lo = 0x78 (bgofs_latch from first write), hi = 0x02 & 0x03
        assert_eq!(ppu.regs.bg1vofs, 0x0278);
        // M7VOFS: lo = 0x78 (mode7_latch from first write), hi = 0x02
        assert_eq!(ppu.regs.m7vofs, 0x0278);

        // High byte of BG1VOFS masked to bits[1:0]
        let mut ppu = PPU::new();
        ppu.write(0x210E, 0x00);
        ppu.write(0x210E, 0xFF);
        assert_eq!(*ppu.regs.bg1vofs.hi(), 0x03);
    }

    // ============================================================
    // $210F–$2114 - BG2–BG4 scroll (W8x2 via bgofs_latch/bghofs_latch)
    // ============================================================

    /// BG2HOFS–BG4VOFS use the shared bgofs_latch/bghofs_latch.
    /// Each write pair commits the correct entry in bghofs[]/bgvofs[].
    #[test]
    fn test_write_bg2_to_bg4_scroll() {
        let mut ppu = PPU::new();

        // BG2HOFS ($210F): write lo latch, then commit
        ppu.write(0x210F, 0x10);
        ppu.write(0x210F, 0x01);
        assert_eq!(ppu.regs.bghofs[0], 0x0110);

        // BG2VOFS ($2110)
        ppu.write(0x2110, 0x20);
        ppu.write(0x2110, 0x02);
        assert_eq!(ppu.regs.bgvofs[0], 0x0220);

        // BG3HOFS ($2111)
        ppu.write(0x2111, 0x30);
        ppu.write(0x2111, 0x03);
        assert_eq!(ppu.regs.bghofs[1], 0x0330);

        // BG3VOFS ($2112): hi masked to bits[1:0]; use a value that survives the mask
        let mut ppu2 = PPU::new();
        ppu2.write(0x2112, 0x40);
        ppu2.write(0x2112, 0x01);
        assert_eq!(ppu2.regs.bgvofs[1], 0x0140);

        // BG4HOFS ($2113)
        let mut ppu3 = PPU::new();
        ppu3.write(0x2113, 0x50);
        ppu3.write(0x2113, 0x01);
        assert_eq!(ppu3.regs.bghofs[2], 0x0150);

        // BG4VOFS ($2114)
        let mut ppu4 = PPU::new();
        ppu4.write(0x2114, 0x60);
        ppu4.write(0x2114, 0x02);
        assert_eq!(ppu4.regs.bgvofs[2], 0x0260);
    }

    // ============================================================
    // $2115–$2119 / $2139–$213A - VRAM
    // ============================================================

    /// Writing $2115 must update vmain.
    /// Setting VRAM address and writing a word must store the correct data.
    /// Reading back $2139/$213A must return the written bytes.
    /// Address must increment after each complete word write.
    #[test]
    fn test_vram_via_ppu() {
        let mut ppu = PPU::new();

        ppu.write(0x2115, 0x80);
        assert_eq!(ppu.regs.vmain, 0x80);

        // Write word 0xABCD at address 0x0010
        ppu.write(0x2116, 0x10);
        ppu.write(0x2117, 0x00);
        ppu.write(0x2118, 0xCD);
        ppu.write(0x2119, 0xAB);
        assert_eq!(ppu.vram.memory[0x0010], 0xABCD);

        // Read back
        ppu.vram.memory[0x0005] = 0x1234;
        ppu.write(0x2116, 0x05);
        ppu.write(0x2117, 0x00);
        assert_eq!(ppu.read(0x2139, 0), 0x34);
        assert_eq!(ppu.read(0x213A, 0), 0x12);

        // Sequential writes increment address
        ppu.write(0x2116, 0x00);
        ppu.write(0x2117, 0x00);
        ppu.write(0x2118, 0x11);
        ppu.write(0x2119, 0x22); // addr -> 0x0001
        ppu.write(0x2118, 0x33);
        ppu.write(0x2119, 0x44);
        assert_eq!(ppu.vram.memory[0x0000], 0x2211);
        assert_eq!(ppu.vram.memory[0x0001], 0x4433);
    }

    // ============================================================
    // $211A–$2120 - Mode 7 (W8x2 via mode7_latch)
    // ============================================================

    /// Writing $211A must update m7sel.
    /// Mode 7 matrix registers ($211B–$2120) are W8x2 via mode7_latch:
    /// first write stores latch, second write commits (hi=second, lo=first).
    #[test]
    fn test_mode7_registers() {
        let mut ppu = PPU::new();

        ppu.write(0x211A, 0x03);
        assert_eq!(ppu.regs.m7sel, 0x03);

        // M7A: two writes -> full 16-bit value
        ppu.write(0x211B, 0x34);
        ppu.write(0x211B, 0x12);
        assert_eq!(ppu.regs.m7a, 0x1234);

        ppu.write(0x211C, 0x56);
        ppu.write(0x211C, 0x78);
        assert_eq!(ppu.regs.m7b, 0x7856);

        ppu.write(0x211D, 0xAB);
        ppu.write(0x211D, 0xCD);
        assert_eq!(ppu.regs.m7c, 0xCDAB);

        ppu.write(0x211E, 0x11);
        ppu.write(0x211E, 0x22);
        assert_eq!(ppu.regs.m7d, 0x2211);

        ppu.write(0x211F, 0x80);
        ppu.write(0x211F, 0x00);
        assert_eq!(ppu.regs.m7x, 0x0080);

        ppu.write(0x2120, 0x40);
        ppu.write(0x2120, 0x01);
        assert_eq!(ppu.regs.m7y, 0x0140);
    }

    // ============================================================
    // $2134–$2136 - MPY (Mode 7 multiply result)
    // ============================================================

    /// M7A (signed 16) * high byte of M7B (signed 8) -> signed 24-bit result,
    /// recomputed on each M7A/M7B write and read back through MPYL/M/H.
    #[test]
    fn test_mode7_multiply() {
        let mut ppu = PPU::new();

        // M7A = 0x0002, M7B high byte = 0x03 -> 2 * 3 = 6
        ppu.write(0x211B, 0x02);
        ppu.write(0x211B, 0x00);
        ppu.write(0x211C, 0x00);
        ppu.write(0x211C, 0x03);

        assert_eq!(ppu.read(0x2134, 0), 0x06);
        assert_eq!(ppu.read(0x2135, 0), 0x00);
        assert_eq!(ppu.read(0x2136, 0), 0x00);

        // Signed: M7A = -1 (0xFFFF), M7B high = 0x02 -> -2 = 0xFFFFFE
        ppu.write(0x211B, 0xFF);
        ppu.write(0x211B, 0xFF);
        ppu.write(0x211C, 0x00);
        ppu.write(0x211C, 0x02);

        assert_eq!(ppu.read(0x2134, 0), 0xFE);
        assert_eq!(ppu.read(0x2135, 0), 0xFF);
        assert_eq!(ppu.read(0x2136, 0), 0xFF);
    }

    // ============================================================
    // $2121/$2122/$213B - CGRAM
    // ============================================================

    /// Writing a colour via $2121/$2122 and reading it back via $213B must round-trip.
    #[test]
    fn test_cgram_write_read_via_ppu() {
        let mut ppu = PPU::new();
        ppu.write(0x2121, 0x00);
        ppu.write(0x2122, 0xEF); // lo
        ppu.write(0x2122, 0x3A); // hi
        ppu.write(0x2121, 0x00);
        let lo = ppu.read(0x213B, 0);
        let hi = ppu.read(0x213B, 0);
        assert_eq!(lo, 0xEF);
        assert_eq!(hi & 0x7F, 0x3A);
    }

    /// The high-byte read of CGDATA drives only bits 0-6; bit 7 comes from the
    /// PPU2 open bus, filled by PPU::read from the shared PPU2 latch.
    #[test]
    fn test_cgram_high_byte_open_bus_bit7() {
        let mut ppu = PPU::new();
        // Store a colour whose high byte is 0 so any bit 7 seen must be open bus.
        ppu.write(0x2121, 0x00);
        ppu.write(0x2122, 0x00);
        ppu.write(0x2122, 0x00);

        ppu.write(0x2121, 0x00);
        let _lo = ppu.read(0x213B, 0); // Low phase: refreshes PPU2 latch to 0x00

        // Force the PPU2 latch bit 7 *after* the low read, right before the
        // high read that must expose it as open bus.
        ppu.ppu2_open_bus = 0x80;
        let hi = ppu.read(0x213B, 0);
        assert_eq!(hi & 0x80, 0x80);
    }

    // ============================================================
    // $2123–$212B - Window registers
    // ============================================================

    /// Writing window registers must store the value verbatim.
    #[test]
    fn test_write_window_registers() {
        let cases: &[RegCase] = &[
            (0x2123, |r| r.w12sel),
            (0x2124, |r| r.w34sel),
            (0x2125, |r| r.wobjsel),
            (0x2126, |r| r.wh0),
            (0x2127, |r| r.wh1),
            (0x2128, |r| r.wh2),
            (0x2129, |r| r.wh3),
            (0x212A, |r| r.wbglog),
            (0x212B, |r| r.wobjlog),
        ];
        for &(addr, getter) in cases {
            let mut ppu = PPU::new();
            ppu.write(addr, 0xA5);
            assert_eq!(
                getter(&ppu.regs),
                0xA5,
                "register at ${:04X} did not store value",
                addr
            );
        }
    }

    // ============================================================
    // $212C–$2133 - Color math / layer enable / SETINI
    // ============================================================

    /// Writing $212C must update tm.
    /// Writing $212D–$2133 must store verbatim (COLDATA handled separately).
    #[test]
    fn test_write_color_math_and_layer_registers() {
        let mut ppu = PPU::new();

        ppu.write(0x212C, 0x1F);
        assert_eq!(ppu.regs.tm, 0x1F);

        let cases: &[RegCase] = &[
            (0x212D, |r| r.ts),
            (0x212E, |r| r.tmw),
            (0x212F, |r| r.tsw),
            (0x2130, |r| r.cgwsel),
            (0x2131, |r| r.cgadsub),
            (0x2133, |r| r.setini),
        ];
        for &(addr, getter) in cases {
            let mut ppu = PPU::new();
            ppu.write(addr, 0xA5);
            assert_eq!(
                getter(&ppu.regs),
                0xA5,
                "register at ${:04X} did not store value",
                addr
            );
        }
    }

    // ============================================================
    // $2132 - COLDATA (channel-selective, accumulates into BGR555)
    // ============================================================

    /// COLDATA bits 7-5 select B/G/R; bits 4-0 set the intensity of the
    /// selected channels, accumulating into a 15-bit fixed colour.
    #[test]
    fn test_write_coldata() {
        let mut ppu = PPU::new();

        ppu.write(0x2132, 0x3F); // R (bit5) = 0x1F
        assert_eq!(ppu.regs.coldata, 0x001F);

        ppu.write(0x2132, 0x50); // G (bit6) = 0x10
        assert_eq!(ppu.regs.coldata, 0x001F | (0x10 << 5));

        ppu.write(0x2132, 0x9F); // B (bit7) = 0x1F
        assert_eq!(ppu.regs.coldata, 0x001F | (0x10 << 5) | (0x1F << 10));
    }

    // ============================================================
    // $212C - TM / bg1_enabled()
    // ============================================================

    /// bg1_enabled must reflect bit 0 of TM only.
    #[test]
    fn test_bg1_enabled() {
        let mut ppu = PPU::new();

        ppu.write(0x212C, 0x01);
        assert!(ppu.regs.bg1_enabled());

        ppu.write(0x212C, 0xFE);
        assert!(!ppu.regs.bg1_enabled());

        ppu.write(0x212C, 0x1E);
        assert!(!ppu.regs.bg1_enabled());
    }

    // ============================================================
    // $2107 - BG1SC / bg_tilemap_addr()
    // ============================================================

    /// bg_tilemap_addr must derive the VRAM address from bits[7:2] of bgsc[0].
    #[test]
    fn test_bg1_tilemap_addr() {
        let mut ppu = PPU::new();

        ppu.write(0x2107, 0b00000100);
        assert_eq!(ppu.regs.bg_tilemap_addr(0), 0x0400);

        ppu.write(0x2107, 0x00);
        assert_eq!(ppu.regs.bg_tilemap_addr(0), 0x0000);

        ppu.write(0x2107, 0xFF);
        assert_eq!(ppu.regs.bg_tilemap_addr(0), 0x7C00);

        // Bit 7 ignored: 0x80 -> 0x0000
        ppu.write(0x2107, 0x80);
        assert_eq!(ppu.regs.bg_tilemap_addr(0), 0x0000);
    }

    // ============================================================
    // Timing helpers
    // ============================================================

    /// Ticks until the PPU sits at the very start of `target`, and returns
    /// the event raised on arrival. Panics rather than spinning forever if
    /// the scanline is never reached.
    ///
    /// Always ticks at least once, so calling it with the PPU already at
    /// `target` advances a full frame.
    fn advance_to_scanline_start(ppu: &mut PPU, target: u16) -> Option<PpuEvent> {
        let cap = (SCANLINES_PER_FRAME as u32 + 1) * MASTER_CYCLES_PER_SCANLINE;
        for _ in 0..cap {
            let ev = ppu.tick();
            if ppu.scanline == target && ppu.h_cycles == 0 {
                return ev;
            }
        }
        panic!("never reached the start of scanline {target}");
    }

    /// Writes sprite `i`'s X and Y through $2102-$2104 (tile and attributes untouched).
    fn set_sprite_xy(ppu: &mut PPU, i: u16, x: u8, y: u8) {
        let word = i * 2;
        ppu.write(0x2102, (word & 0xFF) as u8);
        ppu.write(0x2103, ((word >> 8) & 0x01) as u8);
        ppu.write(0x2104, x);
        ppu.write(0x2104, y);
    }

    /// Moves all 128 sprites below the active area (Y = 0xF0) so they are not drawn,
    /// even with overscan.
    fn hide_all_sprites(ppu: &mut PPU) {
        for i in 0..128 {
            set_sprite_xy(ppu, i, 0, 0xF0);
        }
    }

    /// Ticks through one whole frame and returns how many master cycles it took.
    fn count_frame_cycles(ppu: &mut PPU) -> u32 {
        let mut cycles = 0;
        loop {
            cycles += 1;
            if ppu.tick() == Some(PpuEvent::ScanlineStart(ScanlineKind::FrameStart)) {
                return cycles;
            }
        }
    }

    /// Ticks through the current scanline and returns how many master cycles
    /// each dot lasted. Panics if a dot above 339 shows up.
    fn dot_lengths(ppu: &mut PPU) -> Vec<u32> {
        let line_length = ppu.scanline_length();
        let mut lengths = vec![0; 340];
        for _ in 0..line_length {
            lengths[ppu.dot() as usize] += 1;
            ppu.tick();
        }
        lengths
    }

    // ============================================================
    // tick() - dot progression
    // ============================================================

    /// A dot is 4 master cycles, so only every fourth tick advances it.
    #[test]
    fn test_tick_dot_progression() {
        let mut ppu = PPU::new();

        for _ in 0..3 {
            assert_eq!(ppu.tick(), None);
            assert_eq!(ppu.dot(), 0);
        }

        assert_eq!(ppu.tick(), Some(PpuEvent::DotStart));
        assert_eq!(ppu.dot(), 1);
        assert_eq!(ppu.h_cycles, 4);
    }

    /// H-Blank is announced exactly once, on the first cycle of dot 274.
    #[test]
    fn test_tick_hblank_start() {
        let mut ppu = PPU::new();

        // Dot N begins at master cycle 4*N.
        for _ in 0..(HBLANK_START_DOT as u32 * 4 - 1) {
            assert_ne!(ppu.tick(), Some(PpuEvent::HBlankStart));
        }

        assert_eq!(ppu.tick(), Some(PpuEvent::HBlankStart));
        assert_eq!(ppu.dot(), HBLANK_START_DOT);
    }

    /// Over one full scanline: one ScanlineStart, one HBlankStart, and a
    /// DotStart on every other dot boundary.
    #[test]
    fn test_event_counts_over_one_scanline() {
        let mut ppu = PPU::new();
        let (mut none, mut dots, mut hblanks, mut scanlines) = (0, 0, 0, 0);

        for _ in 0..MASTER_CYCLES_PER_SCANLINE {
            match ppu.tick() {
                None => none += 1,
                Some(PpuEvent::DotStart) => dots += 1,
                Some(PpuEvent::HBlankStart) => hblanks += 1,
                Some(PpuEvent::ScanlineStart(_)) => scanlines += 1,
            }
        }

        // 339 dot changes: 338 DotStart + 1 HBlankStart (dot 274)
        assert_eq!(scanlines, 1);
        assert_eq!(hblanks, 1);
        assert_eq!(dots, 338);
        assert_eq!(none, MASTER_CYCLES_PER_SCANLINE - 340);
    }

    /// Dots 323 and 327 last 6 master cycles, every other dot lasts 4.
    #[test]
    fn test_dots_323_and_327_are_long() {
        let mut ppu = PPU::new();
        let lengths = dot_lengths(&mut ppu);
        for (dot, &len) in lengths.iter().enumerate() {
            let expected = if dot == 323 || dot == 327 { 6 } else { 4 };
            assert_eq!(len, expected, "dot {dot}");
        }
    }

    /// The short scanline (1360 cycles) has no long dots: 340 dots of 4 cycles.
    #[test]
    fn test_short_scanline_has_no_long_dots() {
        let mut ppu = PPU::new();
        ppu.frame = 1;
        ppu.scanline = SHORT_SCANLINE;
        assert!(dot_lengths(&mut ppu).iter().all(|&len| len == 4));
    }

    /// A latch on the last master cycle of a scanline gives dot 339.
    #[test]
    fn test_latch_at_end_of_scanline() {
        let mut ppu = PPU::new();
        ppu.h_cycles = MASTER_CYCLES_PER_SCANLINE - 1;
        ppu.latch_hv_counters();
        assert_eq!(ppu.regs.ophct, 339);
    }

    /// dot_start_cycle gives the first cycle of each dot, on a normal and on the short scanline.
    #[test]
    fn test_dot_start_cycle_matches_dot() {
        let normal = PPU::new();
        let mut short = PPU::new();
        short.frame = 1;
        short.scanline = SHORT_SCANLINE;

        for mut ppu in [normal, short] {
            for dot in 0..340 {
                ppu.h_cycles = ppu.dot_start_cycle(dot);
                assert_eq!(ppu.dot(), dot);
                if dot > 0 {
                    ppu.h_cycles -= 1;
                    assert_eq!(ppu.dot(), dot - 1);
                }
            }
        }
    }

    // Pixel x is output at dot 22 + x: nothing before dot 23, the whole line from dot 278.
    #[test]
    fn test_output_x() {
        let mut ppu = PPU::new();
        for (dot, x) in [
            (0, 0),
            (22, 0),
            (23, 1),
            (122, 100),
            (277, 255),
            (278, 256),
            (339, 256),
        ] {
            ppu.h_cycles = ppu.dot_start_cycle(dot);
            assert_eq!(ppu.output_x(), x, "dot {dot}");
        }
    }

    // $2100-$213F of banks $00-$3F and $80-$BF only.
    #[test]
    fn test_is_register() {
        for (addr, expected) in [
            (snes_addr!(0x00:0x2100), true),
            (snes_addr!(0x00:0x213F), true),
            (snes_addr!(0x3F:0x2118), true),
            (snes_addr!(0x80:0x2100), true),
            (snes_addr!(0xBF:0x213F), true),
            (snes_addr!(0x00:0x20FF), false),
            (snes_addr!(0x00:0x2140), false),
            (snes_addr!(0x40:0x2100), false),
            (snes_addr!(0x7E:0x2100), false),
            (snes_addr!(0xC0:0x2100), false),
        ] {
            assert_eq!(PPU::is_register(addr), expected, "{addr:?}");
        }
    }

    // ============================================================
    // tick() - scanline and frame wrap
    // ============================================================

    /// Crossing a scanline boundary resets h_cycles and bumps the counter.
    #[test]
    fn test_tick_scanline_wrap() {
        let mut ppu = PPU::new();

        for _ in 0..MASTER_CYCLES_PER_SCANLINE - 1 {
            ppu.tick();
        }
        assert_eq!(ppu.scanline, 0);

        assert_eq!(
            ppu.tick(),
            Some(PpuEvent::ScanlineStart(ScanlineKind::Normal))
        );
        assert_eq!(ppu.scanline, 1);
        assert_eq!(ppu.h_cycles, 0);
        assert_eq!(ppu.dot(), 0);
    }

    /// Scanline 225 raises VBlankStart; line 0 raises FrameStart and flips
    /// the field.
    #[test]
    fn test_tick_vblank_and_frame_events() {
        let mut ppu = PPU::new();

        assert_eq!(
            advance_to_scanline_start(&mut ppu, VBLANK_START_LINE),
            Some(PpuEvent::ScanlineStart(ScanlineKind::VBlankStart))
        );

        assert_eq!(
            advance_to_scanline_start(&mut ppu, 0),
            Some(PpuEvent::ScanlineStart(ScanlineKind::FrameStart))
        );
        assert_eq!(ppu.scanline, 0);
        assert_eq!(ppu.frame, 1);
        assert!(ppu.field());

        advance_to_scanline_start(&mut ppu, 0);
        assert_eq!(ppu.frame, 2);
        assert!(!ppu.field());
    }

    /// STAT78 bit 7 reports the field, which flips at every frame start.
    #[test]
    fn test_stat78_field_bit() {
        let mut ppu = PPU::new();
        assert_eq!(ppu.read(0x213F, 0) & 0x80, 0x00);

        advance_to_scanline_start(&mut ppu, 0);
        assert_eq!(ppu.read(0x213F, 0) & 0x80, 0x80);

        advance_to_scanline_start(&mut ppu, 0);
        assert_eq!(ppu.read(0x213F, 0) & 0x80, 0x00);
    }

    /// Ordinary scanlines raise ScanlineKind::Normal, not a boundary kind.
    #[test]
    fn test_tick_normal_scanline_kind() {
        let mut ppu = PPU::new();
        assert_eq!(
            advance_to_scanline_start(&mut ppu, 100),
            Some(PpuEvent::ScanlineStart(ScanlineKind::Normal))
        );
    }

    /// Without interlace, field 1 shortens scanline 240 by one dot.
    #[test]
    fn test_short_scanline_on_field_1() {
        let mut ppu = PPU::new();
        let full = SCANLINES_PER_FRAME as u32 * MASTER_CYCLES_PER_SCANLINE;

        assert_eq!(count_frame_cycles(&mut ppu), full);
        assert!(ppu.field());

        assert_eq!(count_frame_cycles(&mut ppu), full - 4);
        assert!(!ppu.field());

        assert_eq!(count_frame_cycles(&mut ppu), full);
    }

    /// With interlace (SETINI bit 0), scanline 240 keeps 1364 cycles in field 1.
    #[test]
    fn test_no_short_scanline_in_interlace() {
        let mut ppu = PPU::new();
        ppu.write(0x2133, 0x01);
        ppu.frame = 1;
        ppu.scanline = SHORT_SCANLINE;
        assert_eq!(ppu.scanline_length(), MASTER_CYCLES_PER_SCANLINE);

        let lengths = dot_lengths(&mut ppu);
        assert_eq!(lengths[323], 6);
        assert_eq!(lengths[327], 6);
    }

    /// With interlace, field 0 frames have 263 lines and field 1 frames have 262.
    #[test]
    fn test_interlace_frame_lengths() {
        let mut ppu = PPU::new();
        ppu.write(0x2133, 0x01);
        let line = MASTER_CYCLES_PER_SCANLINE;
        let lines = SCANLINES_PER_FRAME as u32;

        assert_eq!(count_frame_cycles(&mut ppu), (lines + 1) * line); // field 0
        assert_eq!(count_frame_cycles(&mut ppu), lines * line); // field 1
        assert_eq!(count_frame_cycles(&mut ppu), (lines + 1) * line); // field 0
    }

    /// With interlace on field 0, scanline 262 exists before the frame wraps.
    #[test]
    fn test_interlace_extra_scanline() {
        let mut ppu = PPU::new();
        ppu.write(0x2133, 0x01);
        assert_eq!(
            advance_to_scanline_start(&mut ppu, SCANLINES_PER_FRAME),
            Some(PpuEvent::ScanlineStart(ScanlineKind::Normal))
        );
        assert_eq!(ppu.frame, 0);
    }

    // ============================================================
    // vblank_start_line - $2133 SETINI overscan
    // ============================================================

    /// SETINI bit 2 moves the start of V-Blank from line 225 to line 240.
    #[test]
    fn test_vblank_start_line_overscan() {
        let mut ppu = PPU::new();
        assert_eq!(ppu.vblank_start_line(), VBLANK_START_LINE);

        ppu.write(0x2133, 0x04);
        assert_eq!(ppu.vblank_start_line(), VBLANK_START_LINE_OVERSCAN);

        // Line 225 is now an ordinary line...
        assert_eq!(
            advance_to_scanline_start(&mut ppu, VBLANK_START_LINE),
            Some(PpuEvent::ScanlineStart(ScanlineKind::Normal))
        );
        // ...and V-Blank starts 15 lines later.
        assert_eq!(
            advance_to_scanline_start(&mut ppu, VBLANK_START_LINE_OVERSCAN),
            Some(PpuEvent::ScanlineStart(ScanlineKind::VBlankStart))
        );
    }

    // ============================================================
    // visible_line
    // ============================================================

    /// Scanline 0 is the pre-render line; 1..=224 map to framebuffer rows
    /// 0..=223; everything from V-Blank on maps to nothing.
    #[test]
    fn test_visible_line() {
        let mut ppu = PPU::new();
        assert_eq!(ppu.visible_line(), None);

        for expected_y in 0..SCREEN_HEIGHT {
            advance_to_scanline_start(&mut ppu, expected_y as u16 + 1);
            assert_eq!(ppu.visible_line(), Some(expected_y));
        }

        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        assert_eq!(ppu.visible_line(), None);
    }

    // ============================================================
    // active_line
    // ============================================================

    /// Active lines are 1..=224, or 1..=239 with overscan.
    #[test]
    fn test_active_line() {
        let mut ppu = PPU::new();
        assert_eq!(ppu.active_line(), None);

        ppu.scanline = 224;
        assert_eq!(ppu.active_line(), Some(223));
        ppu.scanline = 225;
        assert_eq!(ppu.active_line(), None);

        ppu.write(0x2133, 0x04);
        ppu.scanline = 239;
        assert_eq!(ppu.active_line(), Some(238));
        ppu.scanline = 240;
        assert_eq!(ppu.active_line(), None);
    }

    /// With overscan, sprites on lines 225-239 are evaluated and set STAT77.
    #[test]
    fn test_overscan_sprites_set_stat77() {
        let mut ppu = PPU::new();
        hide_all_sprites(&mut ppu);
        for i in 0..33 {
            set_sprite_xy(&mut ppu, i, 0, 228); // rows 228-235
        }

        // Without overscan these rows are not evaluated.
        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        assert!(!ppu.oam.range_over);

        // With overscan they are.
        ppu.write(0x2133, 0x04);
        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE_OVERSCAN);
        assert!(ppu.oam.range_over);
    }

    // ============================================================
    // MPYL, MPYM, MPYH
    // ============================================================

    /// The multiply result is recomputed when M7A is written, not only M7B.
    #[test]
    fn test_mode7_multiply_recomputed_on_m7a() {
        let mut ppu = PPU::new();
        ppu.write(0x211C, 0x00);
        ppu.write(0x211C, 0x04); // M7B high = 4
        ppu.write(0x211B, 0x03);
        ppu.write(0x211B, 0x00); // M7A = 3 -> recompute 3*4 = 12
        assert_eq!(ppu.read(0x2134, 0), 0x0C);
        assert_eq!(ppu.read(0x2135, 0), 0x00);
    }

    /// Only the high byte of M7B feeds the multiplier; the low byte is ignored.
    #[test]
    fn test_mode7_multiply_uses_m7b_high_byte_only() {
        let mut ppu = PPU::new();
        ppu.write(0x211B, 0x05);
        ppu.write(0x211B, 0x00); // M7A = 5
        ppu.write(0x211C, 0xAB); // becomes M7B low, irrelevant to the result
        ppu.write(0x211C, 0x02); // M7B high = 2 -> 5*2 = 10
        assert_eq!(ppu.read(0x2134, 0), 0x0A);
    }

    // ============================================================
    // STAT77 overflow flags
    // ============================================================

    /// The overflow flags stay set after the overflowing lines.
    #[test]
    fn test_stat77_flags_stay_set() {
        let mut ppu = PPU::new();
        hide_all_sprites(&mut ppu);
        for i in 0..33 {
            set_sprite_xy(&mut ppu, i, 0, 10); // rows 10-17
        }

        advance_to_scanline_start(&mut ppu, 100);
        assert!(ppu.oam.range_over);
        assert_eq!(ppu.read(0x213E, 0) & 0x40, 0x40);
    }

    /// The overflow flags are cleared at the end of V-Blank (frame start).
    #[test]
    fn test_stat77_flags_cleared_at_frame_start() {
        let mut ppu = PPU::new();
        hide_all_sprites(&mut ppu);
        for i in 0..33 {
            set_sprite_xy(&mut ppu, i, 0, 10);
        }

        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        assert!(ppu.oam.range_over);

        hide_all_sprites(&mut ppu);
        advance_to_scanline_start(&mut ppu, 0);
        assert!(!ppu.oam.range_over);
    }

    /// Force blank freezes the flags: no evaluation, no clear at frame start.
    #[test]
    fn test_stat77_flags_frozen_in_force_blank() {
        let mut ppu = PPU::new();
        hide_all_sprites(&mut ppu);
        for i in 0..33 {
            set_sprite_xy(&mut ppu, i, 0, 10);
        }

        // Force blank over the visible lines: nothing is evaluated.
        ppu.write(0x2100, 0x80);
        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        assert!(!ppu.oam.range_over);

        // Display on: the flag gets set.
        ppu.write(0x2100, 0x0F);
        advance_to_scanline_start(&mut ppu, 100);
        assert!(ppu.oam.range_over);

        // Force blank across frame start: the flag is not cleared.
        ppu.write(0x2100, 0x80);
        hide_all_sprites(&mut ppu);
        advance_to_scanline_start(&mut ppu, 0);
        assert!(ppu.oam.range_over);
    }

    // ============================================================
    // OAM address reload
    // ============================================================

    // At the start of V-Blank, the internal OAM address goes back to OAMADD (word 0 here).
    #[test]
    fn test_oam_address_reloaded_at_vblank() {
        let mut ppu = PPU::new();
        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        ppu.write(0x2104, 0x11);
        ppu.write(0x2104, 0x22); // internal address is now word 1

        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        ppu.write(0x2104, 0x33);
        ppu.write(0x2104, 0x44); // written at word 0 again

        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        assert_eq!(ppu.read(0x2138, 0), 0x33);
    }

    // No reload during force blank: the next write goes on at word 1.
    #[test]
    fn test_oam_address_not_reloaded_in_force_blank() {
        let mut ppu = PPU::new();
        ppu.write(0x2100, 0x80); // force blank
        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        ppu.write(0x2104, 0x11);
        ppu.write(0x2104, 0x22);

        advance_to_scanline_start(&mut ppu, VBLANK_START_LINE);
        ppu.write(0x2104, 0x33);
        ppu.write(0x2104, 0x44);

        ppu.write(0x2102, 0x00);
        ppu.write(0x2103, 0x00);
        assert_eq!(ppu.read(0x2138, 0), 0x11);
    }

    // ============================================================
    // Vertical mosaic counter
    // ============================================================

    // Blocks start at line 1: with a size of 4, lines 1-4, 5-8, 9-12... are blocks,
    // and the offset counts the lines since the top of the block.
    #[test]
    fn test_mosaic_voffset_blocks() {
        let mut ppu = PPU::new();
        ppu.write(0x2106, 0x31); // size 4, BG1

        for (line, voffset) in [(1, 0), (2, 1), (4, 3), (5, 0), (8, 3), (9, 0)] {
            advance_to_scanline_start(&mut ppu, line);
            assert_eq!(ppu.mosaic_voffset(), voffset, "line {line}");
        }
    }

    // Without any BG using mosaic, the counter stays stopped.
    #[test]
    fn test_mosaic_vcounter_stopped_without_bg() {
        let mut ppu = PPU::new();
        ppu.write(0x2106, 0x30); // size 4, no BG

        advance_to_scanline_start(&mut ppu, 10);
        assert_eq!(ppu.mosaic_vcounter, 0);
    }

    // The counter is only reloaded at line 1: enabling mosaic mid-frame keeps it
    // stopped until the next frame.
    #[test]
    fn test_mosaic_enabled_mid_frame_waits_for_line_1() {
        let mut ppu = PPU::new();
        advance_to_scanline_start(&mut ppu, 50);
        ppu.write(0x2106, 0x31);

        advance_to_scanline_start(&mut ppu, 60);
        assert_eq!(ppu.mosaic_vcounter, 0);

        advance_to_scanline_start(&mut ppu, 1);
        assert_eq!(ppu.mosaic_vcounter, 4);
    }
}
