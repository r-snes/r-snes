//! Provides `Io`, the I/O registers of the SNES CPU side, along with
//! the types used to describe their state

use crate::bus::AccessSpeed;
use crate::constants::{AUTO_JOYPAD_BIT_CYCLES, AUTO_JOYPAD_START_DELAY, JOYOUT_LATCH};
use crate::joypad::ControllerPort;
use crate::wram::Wram;
use apu::Apu;
use common::{snes_addr, snes_address::SnesAddress, u16_split::U16Split};
use ppu::ppu::PPU;

/// I/O register file of the SNES, mapped to `0x2000–0x5FFF` in banks
/// `0x00–0x3F` and `0x80–0xBF` (fully mirrored).
///
/// Write-only registers store the last written value; read-only registers are
/// updated internally by the emulator. Fields spanning two bytes are stored as
/// `u16` and split on access via [`U16Split`].
///
/// # Reference
/// [SNESdev Wiki - MMIO registers](https://snes.nesdev.org/wiki/MMIO_registers)
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Io {
    /// **WMADDL/M/H** (`0x2181–0x2183`, W) - 17-bit WRAM address used by
    /// **WMDATA** (`0x2180`, R/W) when reading/writing WRAM through it.
    /// We use SnesAddress to represent the 17-bit address, but the bank is always 0 or 1.
    ///
    /// # Reference
    /// [SNESdev Wiki - WMADD](https://snes.nesdev.org/wiki/MMIO_registers#WMADD)
    pub wmadd: WmAddress,

    /// **JOYOUT** (`0x4016`, W) - Bit 0 drives the latch line of both
    /// controller ports. Bits 1–2 (OUT1/OUT2) are not connected on a standard setup.
    ///
    /// # Reference
    /// [SNESdev Wiki - JOYOUT](https://snes.nesdev.org/wiki/MMIO_registers#JOYOUT)
    pub joyout: u8,

    /// Controller ports 1 and 2, shared by manual reads (`$4016`/`$4017`)
    /// and the auto-joypad read.
    pub controllers: [ControllerPort; 2],

    /// Progress of the once-per-frame auto-joypad read.
    auto_joypad: AutoJoypad,

    /// **NMITIMEN** (`0x4200`, W) - Enables NMI on V-Blank, H/V IRQ, and
    /// joypad auto-read. Bit 7 = NMI, bits 5–4 = IRQ mode, bit 0 = auto-read.
    ///
    /// # Reference
    /// [SNESdev Wiki - NMITIMEN](https://snes.nesdev.org/wiki/MMIO_registers#NMITIMEN)
    pub nmitimen: u8,

    /// **WRIO** (`0x4201`, W) - Programmable I/O port output. Bit 7 latches
    /// H/V counters on a 1->0 transition.
    ///
    /// # Reference
    /// [SNESdev Wiki - WRIO](https://snes.nesdev.org/wiki/MMIO_registers#WRIO)
    pub wrio: u8,

    /// **WRMPYA** (`0x4202`, W) - Multiplicand for the 8×8 unsigned
    /// multiplier. Result appears in [`rdmpy`](Self::rdmpy) after writing
    /// [`wrmpyb`](Self::wrmpyb).
    ///
    /// # Reference
    /// [SNESdev Wiki - WRMPYA](https://snes.nesdev.org/wiki/MMIO_registers#WRMPYA)
    pub wrmpya: u8,

    /// **WRMPYB** (`0x4203`, W) - Multiplier for the 8×8 unsigned multiplier.
    /// Writing triggers `wrmpya * wrmpyb -> rdmpy`.
    ///
    /// # Reference
    /// [SNESdev Wiki - WRMPYB](https://snes.nesdev.org/wiki/MMIO_registers#WRMPYB)
    pub wrmpyb: u8,

    /// **WRDIVL/H** (`0x4204–0x4205`, W) - 16-bit dividend for the 16/8
    /// unsigned divider (lo/hi). Division is triggered by [`wrdivb`](Self::wrdivb).
    ///
    /// # Reference
    /// [SNESdev Wiki - WRDIV](https://snes.nesdev.org/wiki/MMIO_registers#WRDIV)
    pub wrdiv: u16,

    /// **WRDIVB** (`0x4206`, W) - 8-bit divisor. Writing triggers
    /// `wrdiv / wrdivb -> rddiv`, remainder `-> rdmpy`.
    /// Division by zero yields `rddiv = 0xFFFF`, `rdmpy = wrdiv`.
    ///
    /// # Reference
    /// [SNESdev Wiki - WRDIVB](https://snes.nesdev.org/wiki/MMIO_registers#WRDIVB)
    pub wrdivb: u8,

    /// **HTIMEL/H** (`0x4207–0x4208`, W) - Horizontal dot position (0–339)
    /// at which the H/V IRQ fires (low 9 bits).
    ///
    /// # Reference
    /// [SNESdev Wiki - HTIME](https://snes.nesdev.org/wiki/MMIO_registers#HTIME)
    pub htime: u16,

    /// **VTIMEL/H** (`0x4209–0x420A`, W) - Vertical scanline (0–261) at
    /// which the H/V IRQ fires (low 9 bits).
    ///
    /// # Reference
    /// [SNESdev Wiki - VTIME](https://snes.nesdev.org/wiki/MMIO_registers#VTIME)
    pub vtime: u16,

    /// **MDMAEN** (`0x420B`, W) - General-purpose DMA enable bitmask.
    /// Each bit enables the corresponding channel (0–7) for an immediate
    /// transfer, executed lowest-to-highest.
    ///
    /// # Reference
    /// [SNESdev Wiki - MDMAEN](https://snes.nesdev.org/wiki/DMA_registers#MDMAEN)
    pub mdmaen: u8,

    /// **HDMAEN** (`0x420C`, W) - HDMA enable bitmask. Each bit enables the
    /// corresponding channel for per-scanline H-Blank DMA.
    ///
    /// # Reference
    /// [SNESdev Wiki - HDMAEN](https://snes.nesdev.org/wiki/DMA_registers#HDMAEN)
    pub hdmaen: u8,

    /// **MEMSEL** (`0x420D`, W) - ROM access speed. Bit 0: `1` = FastROM
    /// (3.58 MHz), `0` = SlowROM (2.68 MHz) for banks `0x80–0xFF`.
    ///
    /// # Reference
    /// [SNESdev Wiki - MEMSEL](https://snes.nesdev.org/wiki/MMIO_registers#MEMSEL)
    pub memsel: u8,

    /// **RDDIVL/H** (`0x4214–0x4215`, R) - Quotient of the last 16/8
    /// division. Updated when [`wrdivb`](Self::wrdivb) is written.
    ///
    /// # Reference
    /// [SNESdev Wiki - RDDIV](https://snes.nesdev.org/wiki/MMIO_registers#RDDIV)
    pub rddiv: u16,

    /// **RDMPYL/H** (`0x4216–0x4217`, R) - After multiplication: 16-bit
    /// product. After division: 16-bit remainder.
    ///
    /// # Reference
    /// [SNESdev Wiki - RDMPY](https://snes.nesdev.org/wiki/MMIO_registers#RDMPY)
    pub rdmpy: u16,

    /// **RDNMI** (`0x4210`, R) - V-Blank NMI flag (bit 7) and CPU version
    /// (bits 3–0). Bit 7 is set at V-Blank start and cleared on read and/or V-Blank end.
    ///
    /// # Reference
    /// [SNESdev Wiki - RDNMI](https://snes.nesdev.org/wiki/MMIO_registers#RDNMI)
    pub rdnmi: u8,

    /// **TIMEUP** (`0x4211`, R) - H/V timer IRQ flag (bit 7). Set when the
    /// IRQ condition is met, cleared on read.
    ///
    /// # Reference
    /// [SNESdev Wiki - TIMEUP](https://snes.nesdev.org/wiki/MMIO_registers#TIMEUP)
    pub timeup: u8,

    /// **HVBJOY** (`0x4212`, R) - Screen/joypad status. Bit 7 = V-Blank,
    /// bit 6 = H-Blank, bit 0 = joypad auto-read in progress.
    ///
    /// # Reference
    /// [SNESdev Wiki - HVBJOY](https://snes.nesdev.org/wiki/MMIO_registers#HVBJOY)
    pub hvbjoy: u8,

    /// **JOY1L/H** (`0x4218–0x4219`, R) - Auto-read result for controller
    /// port 1. Updated once per frame when auto-read is enabled.
    ///
    /// # Reference
    /// [SNESdev Wiki - JOY1](https://snes.nesdev.org/wiki/MMIO_registers#JOY1)
    pub joy1: u16,

    /// **JOY2L/H** (`0x421A–0x421B`, R) - Auto-read result for controller
    /// port 2. See [`joy1`](Self::joy1).
    ///
    /// # Reference
    /// [SNESdev Wiki - JOY2](https://snes.nesdev.org/wiki/MMIO_registers#JOY2)
    pub joy2: u16,

    /// **JOY3L/H** (`0x421C–0x421D`, R) - Auto-read result for controller
    /// port 3 (multitap). See [`joy1`](Self::joy1).
    ///
    /// # Reference
    /// [SNESdev Wiki - JOY3](https://snes.nesdev.org/wiki/MMIO_registers#JOY3)
    pub joy3: u16,

    /// **JOY4L/H** (`0x421E–0x421F`, R) - Auto-read result for controller
    /// port 4 (multitap). See [`joy1`](Self::joy1).
    ///
    /// # Reference
    /// [SNESdev Wiki - JOY4](https://snes.nesdev.org/wiki/MMIO_registers#JOY4)
    pub joy4: u16,

    /// DMA/HDMA register banks for all 8 channels (`0x4300–0x437F`).
    /// Channel `n` occupies `0x43n0–0x43nF`.
    pub dma_channels: [DMAChannel; 8],

    /// Internal open bus value, updated on every read and write to the I/O zone.
    ///
    /// > On real hardware, reads and writes maintain separate internal buses,
    /// > and undriven bits decay independently. This is a simplified approximation.
    ///
    /// # Reference
    /// [SNESdev Wiki — Open bus](https://snes.nesdev.org/wiki/Open_bus)
    pub open_bus: u8,
}

/// WRAM bank selected by bit 0 of WMADDH (`0x2183`)
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum WmAddBank {
    /// First WRAM bank (bit 0 cleared)
    #[default]
    Bank7E = 0x7E,
    /// Second WRAM bank (bit 0 set)
    Bank7F = 0x7F,
}

/// 17-bit WRAM address held by WMADDL/M/H, used by WMDATA
#[derive(Copy, Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct WmAddress {
    /// WRAM bank (the 17th bit of the address)
    pub bank: WmAddBank,
    /// Address within the bank
    pub addr: u16,
}

/// Once-per-frame auto-joypad read, clocked by master cycles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum AutoJoypad {
    /// Not reading (disabled, or this frame's read has finished).
    #[default]
    Idle,
    /// V-Blank started; master cycles left before the pads are strobed.
    Pending(u32),
    /// Strobed; `bits_left` serial bits remain, next one in `countdown` cycles.
    Reading { bits_left: u8, countdown: u32 },
}

/// Register state for a single SNES DMA/HDMA channel.
///
/// Each of the 8 channels occupies a 16-byte window at `0x43n0–0x43nF`.
/// Channels support two modes: **DMA** (immediate bulk transfer, enabled via
/// [`Io::mdmaen`]) and **HDMA** (one transfer per scanline, enabled via
/// [`Io::hdmaen`]). Some registers have different roles depending on the
/// active mode. All registers default to `0xFF` at power-on.
///
/// # Reference
/// [SNESdev Wiki - DMA registers](https://snes.nesdev.org/wiki/DMA_registers)
#[derive(serde::Serialize, serde::Deserialize)]
pub struct DMAChannel {
    /// **DMAPn** (`0x43n0`) - Channel parameters.
    /// Bit 7 = direction (0: CPU->PPU, 1: PPU->CPU), bit 6 = HDMA indirect
    /// mode, bits 4–3 = A-bus step (inc/dec/fixed), bits 2–0 = transfer unit
    /// pattern (1/2/4 bytes).
    ///
    /// # Reference
    /// [SNESdev Wiki - DMAPn](https://snes.nesdev.org/wiki/DMA_registers#DMAPn)
    pub dmap: u8,

    /// **BBADn** (`0x43n1`) - B-bus (PPU) target register offset.
    /// Effective address: `0x2100 + bbad`.
    ///
    /// # Reference
    /// [SNESdev Wiki - BBADn](https://snes.nesdev.org/wiki/DMA_registers#BBADn)
    pub bbad: u8,

    /// **A1TLn/A1THn/A1Bn** (`0x43n2–0x43n4`) - Full 24-bit A-bus source
    /// address (DMA) or HDMA table start address. Advanced per-byte according
    /// to the step mode in [`dmap`](Self::dmap).
    ///
    /// # Reference
    /// [SNESdev Wiki - A1Tn](https://snes.nesdev.org/wiki/DMA_registers#A1Tn)
    pub a1t: SnesAddress,

    /// **DASLn/DASHn** (`0x43n5–0x43n6`) - DMA: byte count to transfer
    /// (`0x0000` = 65 536 bytes). HDMA: low 16 bits of the indirect table
    /// address when [`dmap`](Self::dmap) bit 6 is set.
    ///
    /// # Reference
    /// [SNESdev Wiki - DASn](https://snes.nesdev.org/wiki/DMA_registers#DASn)
    pub das: u16,

    /// **DASBn** (`0x43n7`) - HDMA indirect table bank byte. Forms the upper
    /// byte of the 24-bit indirect address with [`das`](Self::das).
    /// Unused in DMA mode.
    ///
    /// # Reference
    /// [SNESdev Wiki - DASBn](https://snes.nesdev.org/wiki/DMA_registers#DASBn)
    pub dasb: u8,

    /// **A2ALn/A2AHn** (`0x43n8–0x43n9`) - HDMA current table pointer
    /// (16-bit offset; bank from [`a1t`](Self::a1t)). Initialized to
    /// `a1t` each frame and advanced as the table is consumed.
    /// Unused in DMA mode.
    ///
    /// # Reference
    /// [SNESdev Wiki - A2An](https://snes.nesdev.org/wiki/DMA_registers#A2An)
    pub a2a: u16,

    /// **NLTRn** (`0x43nA`) - HDMA line counter. Bits 6–0: remaining
    /// scanlines for the current entry; bit 7: write-once (`1`) vs.
    /// every-line (`0`). Unused in DMA mode.
    ///
    /// # Reference
    /// [SNESdev Wiki - NLTRn](https://snes.nesdev.org/wiki/DMA_registers#NLTRn)
    pub nltr: u8,

    /// **Unused** (`0x43nB` / `0x43nF`) - No hardware function. Both offsets
    /// alias this byte; reads return the last written value.
    ///
    /// # Reference
    /// [SNESdev Wiki - UNUSEDn](https://snes.nesdev.org/wiki/DMA_registers#UNUSEDn)
    pub unused: u8,
}

/// H/V timer mode selected by NMITIMEN bits 5-4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IrqMode {
    /// No timer IRQ.
    Disabled,
    /// Every scanline, at H = HTIME.
    H,
    /// Once per frame, at V = VTIME, H = 0.
    V,
    /// Once per frame, at V = VTIME and H = HTIME.
    HV,
}

impl Default for DMAChannel {
    fn default() -> Self {
        Self {
            dmap: 0xFF,

            bbad: 0xFF,

            a1t: snes_addr!(0xFF:0xFFFF),
            das: 0xFF,
            dasb: 0xFF,

            a2a: 0xFFFF,

            nltr: 0xFF,

            unused: 0xFF,
        }
    }
}

impl From<u8> for WmAddBank {
    fn from(value: u8) -> Self {
        if value.is_multiple_of(2) {
            Self::Bank7E
        } else {
            Self::Bank7F
        }
    }
}

impl WmAddBank {
    /// Returns the other WRAM bank
    pub fn flipped(self) -> Self {
        match self {
            Self::Bank7E => Self::Bank7F,
            Self::Bank7F => Self::Bank7E,
        }
    }
    /// Switches to the other WRAM bank
    pub fn flip(&mut self) {
        *self = self.flipped();
    }
}

impl WmAddress {
    /// Converts to the corresponding address in the global SNES address space
    pub fn to_snes_addr(self) -> SnesAddress {
        snes_addr!((self.bank as u8):self.addr)
    }

    /// Advances to the next byte, carrying into the bank (wraps from `0x7FFFFF` to `0x7E0000`)
    pub fn inc(&mut self) {
        let (addr, v) = self.addr.overflowing_add(1);

        self.addr = addr;
        if v {
            self.bank.flip();
        }
    }
}

impl Default for Io {
    fn default() -> Self {
        Self {
            wmadd: Default::default(),

            joyout: 0,
            controllers: [ControllerPort::default(); 2],
            auto_joypad: AutoJoypad::Idle,

            nmitimen: 0,
            wrio: 0xFF,

            wrmpya: 0xFF,
            wrmpyb: 0xFF,

            wrdiv: 0xFFFF,
            wrdivb: 0xFF,

            htime: 0x01FF,
            vtime: 0x01FF,

            mdmaen: 0,
            hdmaen: 0,
            memsel: 0,

            rddiv: 0,
            rdmpy: 0,

            rdnmi: Io::RDNMI_CPU_VERSION,
            timeup: 0,
            hvbjoy: 0,

            joy1: 0,
            joy2: 0,
            joy3: 0,
            joy4: 0,

            dma_channels: Default::default(),

            open_bus: 0,
        }
    }
}

/// Named accessors for the different I/O registers.
impl Io {
    // ================================================================
    // Bit positions masks
    // ================================================================

    const NMITIMEN_NMI: u8 = 1 << 7;
    const NMITIMEN_IRQ_MODE: u8 = 0b0011_0000;
    const NMITIMEN_AUTO_JOYPAD: u8 = 1 << 0;

    const RDNMI_FLAG: u8 = 1 << 7;
    const RDNMI_CPU_VERSION: u8 = 2;

    const TIMEUP_FLAG: u8 = 1 << 7;

    const HVBJOY_VBLANK: u8 = 1 << 7;
    const HVBJOY_HBLANK: u8 = 1 << 6;
    const HVBJOY_AUTO_JOYPAD: u8 = 1 << 0;

    /// Set or clear `mask` in `reg` depending on `on`.
    fn set_bit(reg: &mut u8, mask: u8, on: bool) {
        if on {
            *reg |= mask;
        } else {
            *reg &= !mask;
        }
    }

    // ================================================================
    // NMITIMEN ($4200) - NMI/IRQ/Auto-Joypad
    // ================================================================

    /// Should an NMI be triggered at the start of V-Blank.
    pub fn nmi_enabled(&self) -> bool {
        self.nmitimen & Self::NMITIMEN_NMI != 0
    }

    /// Should the joypads be read automatically each frame.
    pub fn auto_joypad_enabled(&self) -> bool {
        self.nmitimen & Self::NMITIMEN_AUTO_JOYPAD != 0
    }

    /// Which H/V timer condition, if any, should raise an IRQ.
    pub fn irq_mode(&self) -> IrqMode {
        match (self.nmitimen & Self::NMITIMEN_IRQ_MODE) >> 4 {
            0 => IrqMode::Disabled,
            1 => IrqMode::H,
            2 => IrqMode::V,
            _ => IrqMode::HV,
        }
    }

    // ================================================================
    // RDNMI ($4210) - V-Blank NMI flag
    // ================================================================

    /// Raise or lower the V-Blank NMI flag.
    ///
    /// Set at V-Blank start, cleared at V-Blank end - and also cleared by
    /// the CPU reading `$4210`, which [`read_rdnmi`](Self::read_rdnmi)
    /// handles.
    pub fn set_nmi_flag(&mut self, on: bool) {
        Self::set_bit(&mut self.rdnmi, Self::RDNMI_FLAG, on);
    }

    /// Check whether the V-Blank NMI flag is set.
    pub fn nmi_flag(&self) -> bool {
        self.rdnmi & Self::RDNMI_FLAG != 0
    }

    /// Read `$4210`: returns the current value and acknowledges the NMI
    /// by clearing bit 7. The CPU version bits survive.
    pub fn read_rdnmi(&mut self) -> u8 {
        let value = self.rdnmi;
        self.rdnmi &= !Self::RDNMI_FLAG;
        value
    }

    // ================================================================
    // TIMEUP ($4211) - H/V timer IRQ flag
    // ================================================================

    /// Raise or lower the Timer TIMEUP flag.
    pub fn set_timeup_flag(&mut self, on: bool) {
        Self::set_bit(&mut self.timeup, Self::TIMEUP_FLAG, on);
    }

    /// Check whether the TIMEUP IRQ flag is set.
    pub fn timeup_flag(&self) -> bool {
        self.timeup & Self::TIMEUP_FLAG != 0
    }

    /// Read `$4211`: returns the current value.
    /// This read clears the Timer flag.
    pub fn read_timeup(&mut self) -> u8 {
        let value = self.timeup;
        self.timeup &= !Self::TIMEUP_FLAG;
        value
    }

    // ================================================================
    // HVBJOY ($4212) - screen and joypad status
    // ================================================================

    /// Bit 7: set while the PPU is in V-Blank.
    pub fn set_vblank(&mut self, on: bool) {
        Self::set_bit(&mut self.hvbjoy, Self::HVBJOY_VBLANK, on);
    }

    /// Check whether the V-Blank flag is set.
    pub fn in_vblank(&self) -> bool {
        self.hvbjoy & Self::HVBJOY_VBLANK != 0
    }

    /// Bit 6: set while the PPU is in H-Blank.
    pub fn set_hblank(&mut self, on: bool) {
        Self::set_bit(&mut self.hvbjoy, Self::HVBJOY_HBLANK, on);
    }

    /// Check whether the H-Blank flag is set.
    pub fn in_hblank(&self) -> bool {
        self.hvbjoy & Self::HVBJOY_HBLANK != 0
    }

    /// Bit 0: set while the auto-joypad read is in progress (~4224 master
    /// cycles from V-Blank start). ROMs poll this before reading JOY1-4.
    pub fn set_auto_joypad_busy(&mut self, on: bool) {
        Self::set_bit(&mut self.hvbjoy, Self::HVBJOY_AUTO_JOYPAD, on);
    }

    /// Check whether the auto-joypad read is in progress.
    pub fn auto_joypad_busy(&self) -> bool {
        self.hvbjoy & Self::HVBJOY_AUTO_JOYPAD != 0
    }

    // ================================================================
    // Controller input - JOYOUT latch + auto-joypad read
    // ================================================================

    fn set_controllers_latch(&mut self, on: bool) {
        for port in &mut self.controllers {
            port.set_latch(on);
        }
    }

    /// Called at V-Blank start: schedule this frame's auto-read if NMITIMEN enables it.
    pub fn start_auto_joypad(&mut self) {
        if self.auto_joypad_enabled() {
            self.auto_joypad = AutoJoypad::Pending(AUTO_JOYPAD_START_DELAY - 1); // `- 1` because we count until 0 in `step_auto_joypad`
        }
    }

    /// Advance the auto-read by one master cycle.
    ///
    /// The auto-read uses the same latch/clock lines as a manual read, so a
    /// game reading JOY1-4 mid-read sees a partially shifted value
    pub fn step_auto_joypad(&mut self) {
        self.auto_joypad = match self.auto_joypad {
            AutoJoypad::Idle => AutoJoypad::Idle,
            AutoJoypad::Pending(n @ 1..) => AutoJoypad::Pending(n - 1),
            AutoJoypad::Pending(0) => {
                // Pulse the latch, then release it back to what JOYOUT holds.
                self.set_controllers_latch(true);
                self.set_controllers_latch(self.joyout & JOYOUT_LATCH != 0);
                self.set_auto_joypad_busy(true);
                AutoJoypad::Reading {
                    bits_left: 16,
                    countdown: AUTO_JOYPAD_BIT_CYCLES - 1, // `- 1` because we count until 0
                }
            }
            AutoJoypad::Reading {
                bits_left,
                countdown: countdown @ 1..,
            } => AutoJoypad::Reading {
                bits_left,
                countdown: countdown - 1,
            },
            AutoJoypad::Reading { bits_left, .. } => {
                self.auto_joypad_shift_bit();
                if bits_left > 1 {
                    AutoJoypad::Reading {
                        bits_left: bits_left - 1,
                        countdown: AUTO_JOYPAD_BIT_CYCLES - 1, // `- 1` because we count until 0
                    }
                } else {
                    self.set_auto_joypad_busy(false);
                    AutoJoypad::Idle
                }
            }
        };
    }

    /// Shift one serial bit from each port into JOY1-4, then clock the pads.
    fn auto_joypad_shift_bit(&mut self) {
        let [port1, port2] = &mut self.controllers;

        self.joy1 = (self.joy1 << 1) | port1.data1() as u16;
        self.joy2 = (self.joy2 << 1) | port2.data1() as u16;
        // JOY3/JOY4 come from the data2 lines (multitap), which aren't
        // emulated and therefore read 0.
        self.joy3 <<= 1;
        self.joy4 <<= 1;

        port1.clock();
        port2.clock();
    }
}

impl Io {
    fn panic_invalid_addr(addr: SnesAddress) -> ! {
        panic!(
            "Incorrect access to the IO at address: {:06X}",
            usize::from(addr)
        );
    }

    fn read_cpu(&mut self, addr: SnesAddress, wram: &mut Wram, apu: &mut Apu) -> u8 {
        match addr.addr {
            // $2140-$2143 — APU communication ports (CPUIO0-3), mirrored
            // every 4 bytes up to $217F. The main CPU reads what the
            // SPC700 most recently wrote to its own $F4-$F7 (port_out).
            0x2140..0x2180 => {
                let port = (addr.addr % 4) as usize;
                apu.memory.cpu_port_read(port)
            }

            // WMDATA - WRAM access port. Reads the byte at WMADD, then advances it.
            0x2180 => {
                let value = wram.read(self.wmadd.to_snes_addr()).0;
                self.wmadd.inc();
                value
            }

            // JOYSER0 - Manual controller reading. port 1 serial data (bit 0), data2/multitap (bit 1, TODO).
            // Reading clocks the pad. Bits 7-2 are open bus.
            0x4016 => {
                let port = &mut self.controllers[0];
                let data = port.data1();
                port.clock();
                (self.open_bus & 0xFC) | data
            }
            // JOYSER1 - Manual controller reading. port 2 serial data.
            // Bits 4-2 always read 1, bits 7-5 are open bus.
            0x4017 => {
                let port = &mut self.controllers[1];
                let data = port.data1();
                port.clock();
                (self.open_bus & 0xE0) | 0x1C | data
            }

            // RDNMI - Vblank flag and CPU version register. bits 6-4 are open bus
            0x4210 => (self.read_rdnmi() & 0x8F) | (self.open_bus & 0x70),

            // TIMEUP - Timer flag register. bits 6-0 are open bus
            0x4211 => (self.read_timeup() & 0x80) | (self.open_bus & 0x7F),

            // HVBJOY - Screen and Joypad status register. bits 5-1 are open bus
            0x4212 => (self.hvbjoy & 0xC1) | (self.open_bus & 0x3E),

            // RDIO - reads the programmable I/O pins. With nothing pulling them
            // low, they read back what WRIO drives.
            0x4213 => self.wrio,

            // Division result register
            0x4214 => *self.rddiv.lo(),
            0x4215 => *self.rddiv.hi(),

            // Multiplication result / Division remainder register
            0x4216 => *self.rdmpy.lo(),
            0x4217 => *self.rdmpy.hi(),

            // Joypad data registers
            0x4218 => *self.joy1.lo(),
            0x4219 => *self.joy1.hi(),
            0x421A => *self.joy2.lo(),
            0x421B => *self.joy2.hi(),
            0x421C => *self.joy3.lo(),
            0x421D => *self.joy3.hi(),
            0x421E => *self.joy4.lo(),
            0x421F => *self.joy4.hi(),

            // DMA and HDMA channel registers
            0x4300..0x4380 => {
                let channel_nb = (addr.addr - 0x4300) / 0x10;
                let reg_nb = (addr.addr - 0x4300) % 0x10;

                let channel = &mut self.dma_channels[channel_nb as usize];
                match reg_nb {
                    0x0 => channel.dmap,
                    0x1 => channel.bbad,
                    0x2 => *channel.a1t.addr.lo(),
                    0x3 => *channel.a1t.addr.hi(),
                    0x4 => channel.a1t.bank,
                    0x5 => *channel.das.lo(),
                    0x6 => *channel.das.hi(),
                    0x7 => channel.dasb,
                    0x8 => *channel.a2a.lo(),
                    0x9 => *channel.a2a.hi(),
                    0xA => channel.nltr,
                    0xB | 0xF => channel.unused,

                    _ => self.open_bus, // Open bus I believe, but not sure if this is the correct behavior
                }
            }

            // Open Bus
            _ => self.open_bus,
        }
    }

    fn write_cpu(&mut self, value: u8, addr: SnesAddress, wram: &mut Wram, apu: &mut Apu) {
        match addr.addr {
            // $2140-$2143 — APU communication ports (CPUIO0-3), mirrored
            // every 4 bytes up to $217F. Main CPU writes land in port_in,
            // which the SPC700 reads back at its own $F4-$F7.
            0x2140..0x2180 => {
                let port = (addr.addr % 4) as usize;
                apu.memory.cpu_port_write(port, value);
            }

            // WMDATA - WRAM access port. Writes at WMADD, then advances it.
            0x2180 => {
                wram.write(self.wmadd.to_snes_addr(), value);
                self.wmadd.inc();
            }

            // WMADDL/M/H - 17-bit WRAM pointer. Only bit 0 of WMADDH is wired.
            0x2181 => *self.wmadd.addr.lo_mut() = value,
            0x2182 => *self.wmadd.addr.hi_mut() = value,
            0x2183 => self.wmadd.bank = value.into(),

            // JOYOUT - bit 0 drives both port's latch
            0x4016 => {
                self.joyout = value;
                self.set_controllers_latch(value & JOYOUT_LATCH != 0);
            }

            // NMITIMEN - Register for enabling NMI, H/V-Blank, and joypad auto-read.
            0x4200 => {
                self.nmitimen = value;
                if self.irq_mode() == IrqMode::Disabled {
                    self.set_timeup_flag(false);
                }
            }

            // WRIO - programmable I/O output.
            // TODO : a 1->0 transition on bit 7 must latch the PPU H/V counters, This is meant for specific peripherals so okay for now
            0x4201 => self.wrio = value,

            // Multiplication registers
            // TODO : Make the actual multiplication take 8 CPU cycles
            0x4202 => self.wrmpya = value,
            0x4203 => {
                self.wrmpyb = value;
                self.rdmpy = (self.wrmpya as u16) * (self.wrmpyb as u16);
            }

            // Division registers
            // TODO : Make the actual division take 16 CPU cycles
            0x4204 => *self.wrdiv.lo_mut() = value,
            0x4205 => *self.wrdiv.hi_mut() = value,
            0x4206 => {
                self.wrdivb = value;

                let dividend = self.wrdiv;

                if value != 0 {
                    self.rddiv = dividend / value as u16;
                    self.rdmpy = dividend % value as u16;
                } else {
                    self.rddiv = 0xFFFF;
                    self.rdmpy = dividend;
                }
            }

            // Screen timer Horizontal target values
            0x4207 => *self.htime.lo_mut() = value,
            0x4208 => *self.htime.hi_mut() = value,
            // Screen timer Vertical target values
            0x4209 => *self.vtime.lo_mut() = value,
            0x420A => *self.vtime.hi_mut() = value,

            // DMA and HDMA enable registers
            // TODO : Implement real DMA and HDMA behaviors
            0x420B => self.mdmaen = value,
            0x420C => self.hdmaen = value,

            // ROM access speed register
            0x420D => self.memsel = value,

            // DMA and HDMA channel registers
            0x4300..0x4380 => {
                let channel_nb = (addr.addr - 0x4300) / 0x10;
                let reg_nb = (addr.addr - 0x4300) % 0x10;

                let channel = &mut self.dma_channels[channel_nb as usize];
                match reg_nb {
                    0x0 => channel.dmap = value,
                    0x1 => channel.bbad = value,
                    0x2 => *channel.a1t.addr.lo_mut() = value,
                    0x3 => *channel.a1t.addr.hi_mut() = value,
                    0x4 => channel.a1t.bank = value,
                    0x5 => *channel.das.lo_mut() = value,
                    0x6 => *channel.das.hi_mut() = value,
                    0x7 => channel.dasb = value,
                    0x8 => *channel.a2a.lo_mut() = value,
                    0x9 => *channel.a2a.hi_mut() = value,
                    0xA => channel.nltr = value,
                    0xB | 0xF => channel.unused = value,
                    _ => {}
                }
            }

            _ => {}
        }
    }
}

impl Io {
    /// Access speed of the I/O register at the given `SnesAddress`.
    ///
    /// `0x4000–0x41FF` (manual joypad registers) is extra slow, every
    /// other I/O address is fast.
    ///
    /// # Panics
    /// Panics if the address is outside of the I/O zone.
    pub fn speed(addr: SnesAddress) -> AccessSpeed {
        match addr.addr {
            0x2000..=0x20FF => AccessSpeed::Fast,
            0x2100..=0x21FF => AccessSpeed::Fast,
            0x2200..=0x3FFF => AccessSpeed::Fast,
            0x4000..=0x41FF => AccessSpeed::XSlow,
            0x4200..=0x43FF => AccessSpeed::Fast,
            0x4400..=0x5FFF => AccessSpeed::Fast,
            _ => Self::panic_invalid_addr(addr),
        }
    }
    /// Reads a byte from the I/O memory zone at the given `SnesAddress`.
    ///
    /// The address is translated to an internal I/O offset using `to_offset`.
    ///
    /// # Panics
    /// Panics if the address does not map to a valid I/O memory location.
    pub fn read(
        &mut self,
        addr: SnesAddress,
        wram: &mut Wram,
        ppu: &mut PPU,
        apu: &mut Apu,
    ) -> (u8, AccessSpeed) {
        self.open_bus = match addr.bank {
            0x00..=0x3F | 0x80..=0xBF => match addr.addr {
                0x2000..0x2100 => self.open_bus,
                PPU::FIRST_REGISTER..=PPU::LAST_REGISTER => ppu.read(addr.addr, self.open_bus),
                0x2140..0x4380 => self.read_cpu(addr, wram, apu),
                0x4380..0x6000 => self.open_bus,

                _ => Self::panic_invalid_addr(addr),
            },
            _ => Self::panic_invalid_addr(addr),
        };
        (self.open_bus, Self::speed(addr))
    }

    /// Writes a byte to the I/O memory zone at the given `SnesAddress`.
    ///
    /// The address is translated to an internal I/O offset using `to_offset`.
    ///
    /// # Panics
    /// Panics if the address does not map to a valid I/O memory location.
    pub fn write(
        &mut self,
        addr: SnesAddress,
        value: u8,
        wram: &mut Wram,
        ppu: &mut PPU,
        apu: &mut Apu,
    ) -> AccessSpeed {
        self.open_bus = value;
        match addr.bank {
            0x00..=0x3F | 0x80..=0xBF => match addr.addr {
                0x2000..0x2100 => {}
                PPU::FIRST_REGISTER..=PPU::LAST_REGISTER => ppu.write(addr.addr, value),
                0x2140..0x4380 => self.write_cpu(value, addr, wram, apu),
                0x4380..0x6000 => {}

                _ => Self::panic_invalid_addr(addr),
            },
            _ => Self::panic_invalid_addr(addr),
        };

        Self::speed(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::AUTO_JOYPAD_READ_CYCLES;
    use common::snes_address::snes_addr;

    fn init_all() -> (Io, Wram, PPU, Apu) {
        let io = Io::default();
        let wram = Wram::default();
        let ppu = PPU::new();
        let apu = Apu::new();

        (io, wram, ppu, apu)
    }

    /// Point WMADD at `bank:addr` through the registers, as a ROM would.
    fn set_wmadd(io: &mut Io, wram: &mut Wram, ppu: &mut PPU, apu: &mut Apu, addr: SnesAddress) {
        io.write(snes_addr!(0:0x2181), *addr.addr.lo(), wram, ppu, apu);
        io.write(snes_addr!(0:0x2182), *addr.addr.hi(), wram, ppu, apu);
        io.write(snes_addr!(0:0x2183), addr.bank, wram, ppu, apu);
    }

    #[test]
    fn test_wmadd_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x01:0x1234),
        );

        assert_eq!(io.wmadd.addr, 0x1234);
        assert_eq!(io.wmadd.bank, WmAddBank::Bank7F);
    }

    #[test]
    fn test_wmadd_high_byte_only_uses_bit_0() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        io.write(snes_addr!(0:0x2183), 0xFE, &mut wram, &mut ppu, &mut apu);
        assert_eq!(io.wmadd.bank, WmAddBank::Bank7E);

        io.write(snes_addr!(0:0x2183), 0xFF, &mut wram, &mut ppu, &mut apu);
        assert_eq!(io.wmadd.bank, WmAddBank::Bank7F);
    }

    #[test]
    fn test_wmadd_registers_read_as_open_bus() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        io.open_bus = 0x5A;

        assert_eq!(
            io.read(snes_addr!(0:0x2181), &mut wram, &mut ppu, &mut apu).0,
            0x5A
        );
        assert_eq!(
            io.read(snes_addr!(0:0x2182), &mut wram, &mut ppu, &mut apu).0,
            0x5A
        );
        assert_eq!(
            io.read(snes_addr!(0:0x2183), &mut wram, &mut ppu, &mut apu).0,
            0x5A
        );
    }

    #[test]
    fn test_wmdata_write_lands_in_wram() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x00:0x0100),
        );
        io.write(snes_addr!(0:0x2180), 0xAB, &mut wram, &mut ppu, &mut apu);

        assert_eq!(wram.read(snes_addr!(0x7E:0x0100)).0, 0xAB);
    }

    #[test]
    fn test_wmdata_write_bank_1_targets_7f() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x01:0x0100),
        );
        io.write(snes_addr!(0:0x2180), 0xCD, &mut wram, &mut ppu, &mut apu);

        assert_eq!(wram.read(snes_addr!(0x7F:0x0100)).0, 0xCD);
        assert_eq!(wram.read(snes_addr!(0x7E:0x0100)).0, 0x00);
    }

    #[test]
    fn test_wmdata_read_returns_wram_content() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        wram.write(snes_addr!(0x7E:0x0200), 0x42);
        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x00:0x0200),
        );

        assert_eq!(
            io.read(snes_addr!(0:0x2180), &mut wram, &mut ppu, &mut apu).0,
            0x42
        );
    }

    #[test]
    fn test_wmdata_write_auto_increments() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x00:0x0300),
        );
        for value in [0x11, 0x22, 0x33] {
            io.write(snes_addr!(0:0x2180), value, &mut wram, &mut ppu, &mut apu);
        }

        assert_eq!(wram.read(snes_addr!(0x7E:0x0300)).0, 0x11);
        assert_eq!(wram.read(snes_addr!(0x7E:0x0301)).0, 0x22);
        assert_eq!(wram.read(snes_addr!(0x7E:0x0302)).0, 0x33);
        assert_eq!(io.wmadd.addr, 0x0303);
    }

    #[test]
    fn test_wmdata_read_auto_increments() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        wram.write(snes_addr!(0x7E:0x0400), 0x11);
        wram.write(snes_addr!(0x7E:0x0401), 0x22);
        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x00:0x0400),
        );

        // The pointer advances on reads as well as writes.
        assert_eq!(
            io.read(snes_addr!(0:0x2180), &mut wram, &mut ppu, &mut apu).0,
            0x11
        );
        assert_eq!(
            io.read(snes_addr!(0:0x2180), &mut wram, &mut ppu, &mut apu).0,
            0x22
        );
        assert_eq!(io.wmadd.addr, 0x0402);
    }

    #[test]
    fn test_wmadd_crosses_into_second_bank() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x00:0xFFFF),
        );
        io.write(snes_addr!(0:0x2180), 0x11, &mut wram, &mut ppu, &mut apu);
        io.write(snes_addr!(0:0x2180), 0x22, &mut wram, &mut ppu, &mut apu);

        assert_eq!(wram.read(snes_addr!(0x7E:0xFFFF)).0, 0x11);
        assert_eq!(wram.read(snes_addr!(0x7F:0x0000)).0, 0x22);
        assert_eq!(io.wmadd.bank, WmAddBank::Bank7F);
        assert_eq!(io.wmadd.addr, 0x0001);
    }

    #[test]
    fn test_wmadd_wraps_past_end_of_wram() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        set_wmadd(
            &mut io,
            &mut wram,
            &mut ppu,
            &mut apu,
            snes_addr!(0x01:0xFFFF),
        );
        io.write(snes_addr!(0:0x2180), 0x11, &mut wram, &mut ppu, &mut apu);
        io.write(snes_addr!(0:0x2180), 0x22, &mut wram, &mut ppu, &mut apu);

        assert_eq!(wram.read(snes_addr!(0x7F:0xFFFF)).0, 0x11);
        assert_eq!(wram.read(snes_addr!(0x7E:0x0000)).0, 0x22);
        assert_eq!(io.wmadd.bank, WmAddBank::Bank7E);
        assert_eq!(io.wmadd.addr, 0x0001);
    }

    #[test]
    fn test_apu_port_read_returns_spc700_output() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        apu.memory.port_out[0] = 0xAB; // simulate SPC700 having written this
        let addr = snes_addr!(0:0x2140);
        assert_eq!(io.read(addr, &mut wram, &mut ppu, &mut apu).0, 0xAB);
    }

    #[test]
    fn test_apu_port_write_lands_in_port_in() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let addr = snes_addr!(0:0x2143);
        io.write(addr, 0xCD, &mut wram, &mut ppu, &mut apu);
        assert_eq!(
            apu.memory.port_in[3], 0xCD,
            "SPC700 reads this via its own $F7"
        );
    }

    #[test]
    fn test_apu_ports_mirrored_every_4_bytes() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        // $2144 aliases port 0, $2179 aliases port 1 (0x2179 % 4 == 1)
        io.write(snes_addr!(0:0x2144), 0x11, &mut wram, &mut ppu, &mut apu);
        assert_eq!(apu.memory.port_in[0], 0x11);

        apu.memory.port_out[1] = 0x22;
        assert_eq!(
            io.read(snes_addr!(0:0x2179), &mut wram, &mut ppu, &mut apu).0,
            0x22
        );
    }

    #[test]
    #[should_panic(expected = "Incorrect access to the IO at address: 00A000")]
    fn test_out_of_bounds_read() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let addr = snes_addr!(0:0xA000);
        io.read(addr, &mut wram, &mut ppu, &mut apu);
    }

    #[test]
    #[should_panic(expected = "Incorrect access to the IO at address: 00A000")]
    fn test_out_of_bounds_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let addr = snes_addr!(0:0xA000);
        io.write(addr, 0xAB, &mut wram, &mut ppu, &mut apu);
    }

    #[test]
    fn test_write_to_open_bus() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let open_bus_addr = snes_addr!(0:0x5000);
        io.write(open_bus_addr, 0xAB, &mut wram, &mut ppu, &mut apu);
        let open_bus_addr = snes_addr!(0:0x4250);
        io.write(open_bus_addr, 0xAB, &mut wram, &mut ppu, &mut apu);
    }

    #[test]
    fn test_read_from_open_bus() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        io.open_bus = 0x20;
        let open_bus_addr = snes_addr!(0:0x5000);
        let read_value = io.read(open_bus_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0x20);

        io.open_bus = 0x40;
        let open_bus_addr = snes_addr!(0:0x4250);
        let read_value = io.read(open_bus_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0x40);
    }

    #[test]
    fn test_nmiten_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let nmiten_addr = snes_addr!(0:0x4200);
        let writen_value = 0x11;
        io.write(nmiten_addr, writen_value, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.nmitimen, writen_value);
    }

    #[test]
    fn test_wrio_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let wrio_addr = snes_addr!(0:0x4201);
        let writen_value = 0x11;
        io.write(wrio_addr, writen_value, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.wrio, writen_value);
    }

    #[test]
    fn test_wrmpya_wrmpyb_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let wrmpya_addr = snes_addr!(0:0x4202);
        let wrmpyb_addr = snes_addr!(0:0x4203);
        let rdmpyl_addr = snes_addr!(0:0x4216);
        let rdmpyh_addr = snes_addr!(0:0x4217);
        let value_wrmpya = 0x10;
        let value_wrmpyb = 0x25;
        io.write(wrmpya_addr, value_wrmpya, &mut wram, &mut ppu, &mut apu);
        io.write(wrmpyb_addr, value_wrmpyb, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.wrmpya, value_wrmpya);
        assert_eq!(io.wrmpyb, value_wrmpyb);
        assert_eq!(io.rdmpy, (io.wrmpya as u16) * (io.wrmpyb as u16));

        assert_eq!(
            io.read(rdmpyl_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rdmpy.lo()
        );
        assert_eq!(
            io.read(rdmpyh_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rdmpy.hi()
        );
    }

    #[test]
    fn test_wrdiv_wrdivb_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let wrdivl_addr = snes_addr!(0:0x4204);
        let wrdivh_addr = snes_addr!(0:0x4205);
        let wrdivb_addr = snes_addr!(0:0x4206);
        let rddivl_addr = snes_addr!(0:0x4214);
        let rddivh_addr = snes_addr!(0:0x4215);
        let rdmpyl_addr = snes_addr!(0:0x4216);
        let rdmpyh_addr = snes_addr!(0:0x4217);
        let value_wrdivl = 0x10;
        let value_wrdivh = 0x25;
        let value_wrdiv: u16 = 0x2510;
        let value_wrdivb = 0x30;
        io.write(wrdivl_addr, value_wrdivl, &mut wram, &mut ppu, &mut apu);
        io.write(wrdivh_addr, value_wrdivh, &mut wram, &mut ppu, &mut apu);
        io.write(wrdivb_addr, value_wrdivb, &mut wram, &mut ppu, &mut apu);

        assert_eq!(*io.wrdiv.lo(), value_wrdivl);
        assert_eq!(*io.wrdiv.hi(), value_wrdivh);
        assert_eq!(io.wrdivb, value_wrdivb);
        assert_eq!(io.rddiv, value_wrdiv / value_wrdivb as u16);
        assert_eq!(io.rdmpy, value_wrdiv % value_wrdivb as u16);

        assert_eq!(
            io.read(rdmpyl_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rdmpy.lo()
        );
        assert_eq!(
            io.read(rdmpyh_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rdmpy.hi()
        );

        assert_eq!(
            io.read(rddivl_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rddiv.lo()
        );
        assert_eq!(
            io.read(rddivh_addr, &mut wram, &mut ppu, &mut apu).0,
            *io.rddiv.hi()
        );
    }

    #[test]
    fn test_htimel_vtimel_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let htimel_addr = snes_addr!(0:0x4207);
        let htimeh_addr = snes_addr!(0:0x4208);
        let vtimel_addr = snes_addr!(0:0x4209);
        let vtimeh_addr = snes_addr!(0:0x420A);
        let value_htimel = 0x10;
        let value_htimeh = 0x25;
        let value_vtimel = 0x30;
        let value_vtimeh = 0x45;
        io.write(htimel_addr, value_htimel, &mut wram, &mut ppu, &mut apu);
        io.write(htimeh_addr, value_htimeh, &mut wram, &mut ppu, &mut apu);
        io.write(vtimel_addr, value_vtimel, &mut wram, &mut ppu, &mut apu);
        io.write(vtimeh_addr, value_vtimeh, &mut wram, &mut ppu, &mut apu);

        assert_eq!(*io.htime.lo(), value_htimel);
        assert_eq!(*io.htime.hi(), value_htimeh);
        assert_eq!(*io.vtime.lo(), value_vtimel);
        assert_eq!(*io.vtime.hi(), value_vtimeh);
    }

    #[test]
    fn test_mdmaen_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let mdmaen_addr = snes_addr!(0:0x420B);
        let value_mdmaen = 0x10;
        io.write(mdmaen_addr, value_mdmaen, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.mdmaen, value_mdmaen);
    }

    #[test]
    fn test_hdmaen_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let hdmaen_addr = snes_addr!(0:0x420C);
        let value_hdmaen = 0x10;
        io.write(hdmaen_addr, value_hdmaen, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.hdmaen, value_hdmaen);
    }

    #[test]
    fn test_memsel_register_write() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let memsel_addr = snes_addr!(0:0x420D);
        let value_memsel = 0x10;
        io.write(memsel_addr, value_memsel, &mut wram, &mut ppu, &mut apu);

        assert_eq!(io.memsel, value_memsel);
    }

    #[test]
    fn test_rdnmi_register_read() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let rdnmi_addr = snes_addr!(0:0x4210);
        io.rdnmi = 0xFF;

        io.open_bus = 0b0101_1010;
        let read_value = io.read(rdnmi_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0b1101_1111);
        assert!(!io.nmi_flag());

        io.open_bus = 0b1010_0101;
        let second_read_value = io.read(rdnmi_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(second_read_value, 0b0010_1111);
    }

    #[test]
    fn test_timeup_register_read() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let timeup_addr = snes_addr!(0:0x4211);
        io.timeup = 0xFF;

        io.open_bus = 0b0101_1010;
        let read_value = io.read(timeup_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0b1101_1010);
        assert!(!io.timeup_flag());

        io.open_bus = 0b1010_0101;
        let second_read_value = io.read(timeup_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(second_read_value, 0b0010_0101);
    }

    #[test]
    fn test_hvbjoy_register_read() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let hvbjoy_addr = snes_addr!(0:0x4212);
        io.hvbjoy = 0xFF;

        io.open_bus = 0b0101_1010;
        let read_value = io.read(hvbjoy_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0b1101_1011);

        io.open_bus = 0b1010_0101;
        let second_read_value = io.read(hvbjoy_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(second_read_value, 0b1110_0101);

        io.hvbjoy = 0;
        io.open_bus = 0xFF;
        let third_read_value = io.read(hvbjoy_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(third_read_value, 0b0011_1110);
    }

    #[test]
    fn test_joy_autoread_result_register_read() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let joy1l_addr = snes_addr!(0:0x4218);
        let joy1h_addr = snes_addr!(0:0x4219);
        let joy2l_addr = snes_addr!(0:0x421A);
        let joy2h_addr = snes_addr!(0:0x421B);
        let joy3l_addr = snes_addr!(0:0x421C);
        let joy3h_addr = snes_addr!(0:0x421D);
        let joy4l_addr = snes_addr!(0:0x421E);
        let joy4h_addr = snes_addr!(0:0x421F);
        let value_joy1: u16 = 0xF00F;
        let value_joy2: u16 = 0xE00E;
        let value_joy3: u16 = 0xD00D;
        let value_joy4: u16 = 0xC00C;
        io.joy1 = value_joy1;
        io.joy2 = value_joy2;
        io.joy3 = value_joy3;
        io.joy4 = value_joy4;

        assert_eq!(
            io.read(joy1l_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy1.lo()
        );
        assert_eq!(
            io.read(joy1h_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy1.hi()
        );

        assert_eq!(
            io.read(joy2l_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy2.lo()
        );
        assert_eq!(
            io.read(joy2h_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy2.hi()
        );

        assert_eq!(
            io.read(joy3l_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy3.lo()
        );
        assert_eq!(
            io.read(joy3h_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy3.hi()
        );

        assert_eq!(
            io.read(joy4l_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy4.lo()
        );
        assert_eq!(
            io.read(joy4h_addr, &mut wram, &mut ppu, &mut apu).0,
            *value_joy4.hi()
        );
    }

    #[test]
    fn test_register_division_by_zero() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();

        let wrdivl_addr = snes_addr!(0:0x4204);
        let wrdivh_addr = snes_addr!(0:0x4205);
        let wrdivb_addr = snes_addr!(0:0x4206);
        let rddivl_addr = snes_addr!(0:0x4214);
        let rddivh_addr = snes_addr!(0:0x4215);
        let rdmpyl_addr = snes_addr!(0:0x4216);
        let rdmpyh_addr = snes_addr!(0:0x4217);
        let value_wrdivl = 0x10;
        let value_wrdivh = 0x25;
        let value_wrdiv: u16 = 0x2510;
        let value_wrdivb = 0x00;
        io.write(wrdivl_addr, value_wrdivl, &mut wram, &mut ppu, &mut apu);
        io.write(wrdivh_addr, value_wrdivh, &mut wram, &mut ppu, &mut apu);
        io.write(wrdivb_addr, value_wrdivb, &mut wram, &mut ppu, &mut apu);

        assert_eq!(*io.wrdiv.lo(), value_wrdivl);
        assert_eq!(*io.wrdiv.hi(), value_wrdivh);
        assert_eq!(io.wrdivb, value_wrdivb);
        assert_eq!(io.rddiv, 0xFFFF);
        assert_eq!(io.rdmpy, value_wrdiv);

        let rdmpyl_value = io.read(rdmpyl_addr, &mut wram, &mut ppu, &mut apu).0;
        let rdmpyh_value = io.read(rdmpyh_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(rdmpyl_value, value_wrdivl);
        assert_eq!(rdmpyh_value, value_wrdivh);
        let rddivl_value = io.read(rddivl_addr, &mut wram, &mut ppu, &mut apu).0;
        let rddivh_value = io.read(rddivh_addr, &mut wram, &mut ppu, &mut apu).0;
        assert_eq!(rddivl_value, 0xFF);
        assert_eq!(rddivh_value, 0xFF);
    }

    #[test]
    fn test_dma_registers() {
        let (mut io, mut wram, mut ppu, mut apu) = init_all();
        let cpu_open_bus_value = 0xE4;
        io.open_bus = cpu_open_bus_value;

        let mut value_inc = 0;
        for channel_nb in 0..8 {
            let channel_addr = snes_addr!(0:0x4300 + 0x10 * channel_nb);

            for dma_reg in 0x0..=0xF {
                let reg_addr = snes_addr!(0:channel_addr.addr + dma_reg);

                io.write(reg_addr, value_inc, &mut wram, &mut ppu, &mut apu);
                let read_value = io.read(reg_addr, &mut wram, &mut ppu, &mut apu).0;
                match dma_reg {
                    0x0 => {
                        assert_eq!(io.dma_channels[channel_nb as usize].dmap, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x1 => {
                        assert_eq!(io.dma_channels[channel_nb as usize].bbad, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x2 => {
                        assert_eq!(
                            *io.dma_channels[channel_nb as usize].a1t.addr.lo(),
                            value_inc
                        );
                        assert_eq!(read_value, value_inc);
                    }
                    0x3 => {
                        assert_eq!(
                            *io.dma_channels[channel_nb as usize].a1t.addr.hi(),
                            value_inc
                        );
                        assert_eq!(read_value, value_inc);
                    }
                    0x4 => {
                        assert_eq!(io.dma_channels[channel_nb as usize].a1t.bank, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x5 => {
                        assert_eq!(*io.dma_channels[channel_nb as usize].das.lo(), value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x6 => {
                        assert_eq!(*io.dma_channels[channel_nb as usize].das.hi(), value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x7 => {
                        assert_eq!(io.dma_channels[channel_nb as usize].dasb, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x8 => {
                        assert_eq!(*io.dma_channels[channel_nb as usize].a2a.lo(), value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0x9 => {
                        assert_eq!(*io.dma_channels[channel_nb as usize].a2a.hi(), value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0xA => {
                        assert_eq!(io.dma_channels[channel_nb as usize].nltr, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    0xB | 0xF => {
                        assert_eq!(io.dma_channels[channel_nb as usize].unused, value_inc);
                        assert_eq!(read_value, value_inc);
                    }
                    _ => assert_eq!(read_value, value_inc),
                }

                value_inc += 1;
            }
        }
    }

    fn run_auto_read(io: &mut Io) {
        io.start_auto_joypad();
        for _ in 0..10_000 {
            io.step_auto_joypad();
        }
    }

    #[test]
    fn auto_read_does_nothing_when_disabled() {
        let mut io = Io::default();
        io.controllers[0].set_buttons(0x8080);
        run_auto_read(&mut io);
        assert_eq!(io.joy1, 0);
    }

    #[test]
    fn auto_read_fills_joy1_and_joy2() {
        let mut io = Io {
            nmitimen: Io::NMITIMEN_AUTO_JOYPAD,
            ..Io::default()
        };
        io.controllers[0].set_buttons(0x8080); // B + A
        io.controllers[1].set_buttons(0x1000); // Start
        run_auto_read(&mut io);
        assert_eq!(io.joy1, 0x8080);
        assert_eq!(io.joy2, 0x1000);
        assert!(!io.auto_joypad_busy());
    }

    #[test]
    fn busy_flag_covers_the_read_window() {
        let mut io = Io {
            nmitimen: Io::NMITIMEN_AUTO_JOYPAD,
            ..Io::default()
        };
        io.start_auto_joypad();
        for _ in 0..AUTO_JOYPAD_START_DELAY {
            io.step_auto_joypad();
        }
        assert!(io.auto_joypad_busy());
        for _ in 0..AUTO_JOYPAD_READ_CYCLES {
            io.step_auto_joypad();
        }
        assert!(!io.auto_joypad_busy());
    }
}
