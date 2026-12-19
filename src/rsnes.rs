#[cfg(feature = "plugins")]
mod rsnes_plugin;

use crate::dma::*;
use crate::gui::SnesButton;
use apu::Apu;
use bus::Bus;
use bus::cartridge::header::RomHeader;
use bus::io::IrqMode;
use common::snes_address::SnesAddress;
use cpu::cpu::CPU;
use cpu::cpu::CycleResult;
#[cfg(feature = "plugins")]
use plugins::plugin::Plugin;
use ppu::constants::*;
use ppu::ppu::PPU;
use ppu::ppu::PpuEvent;
use ppu::ppu::ScanlineKind;
use std::error::Error;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::path::PathBuf;
#[cfg(feature = "plugins")]
use std::time::{Duration, Instant};
#[cfg(feature = "plugins")]
use std::{cell::RefCell, rc::Rc};

/// Live state of a host-side controller, driven by user input.
///
/// This is not emulated hardware: it's what the player is holding right now.
/// The emulated pad (`bus::joypad::ControllerPort`) only takes a snapshot of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JoypadState(u16);

impl JoypadState {
    pub fn set(&mut self, button: SnesButton, pressed: bool) {
        if pressed {
            self.0 |= button.mask();
        } else {
            self.0 &= !button.mask();
        }
    }

    /// Raw bits in a JOY1 layout.
    pub fn bits(self) -> u16 {
        self.0
    }
}

/// R-SNES core: struct containing all the emulated hardware components,
/// without anything else: no GUI handles, no additional resources for
/// plugin execution; just the hardware components.
pub struct RSnesCore {
    pub rom_path: PathBuf,
    pub bus: Bus,
    pub cpu: CPU,
    pub ppu: PPU,
    pub ppu_renderer: ppu::Renderer,
    pub apu: Apu,
    pub master_cycles: u64,
    pub cpu_master_cycles_to_wait: u32,
    pub apu_cycle_debt: u64,
    pub dma: Dma,
    pub nmi_line: bool,
    pub joypads: [JoypadState; 2],
    /// CRC32 of the ROM (without copier header), computed once at load.
    /// Identifies the game: a save state is only loaded into the same ROM.
    pub rom_checksum: u32,
}

/// Snapshot of the loaded ROM's metadata for display in the GUI.
///
/// Clones the header rather than borrowing so the GUI can hold it across
/// frames without keeping the core borrowed.
#[derive(Clone)]
pub struct RomInfo {
    pub path: PathBuf,
    /// Actual size of the ROM file on disk, in KiB - not the header's
    /// `rom_size` exponent, which is what the cartridge *claims*.
    pub file_size_kb: usize,
    pub header: RomHeader,
}

impl RSnesCore {
    /// Builds a display snapshot of the loaded ROM's metadata.
    pub fn rom_info(&self) -> RomInfo {
        RomInfo {
            path: self.rom_path.clone(),
            file_size_kb: self.bus.cart.rom.len() / 1024,
            header: self.bus.cart.header.clone(),
        }
    }
}
/// R-SNES core + optionally lua runtime for plugin execution (in
/// case the feature is enabled)
pub struct RSnesEmu {
    #[cfg(not(feature = "plugins"))]
    core: RSnesCore,

    #[cfg(feature = "plugins")]
    core: Rc<RefCell<RSnesCore>>,

    #[cfg(feature = "plugins")]
    plugin: Option<Plugin>,
}

impl RSnesCore {
    pub const MASTER_CLOCK_HZ: u64 = 21_477_300;

    pub fn load_rom<P: AsRef<Path>>(rom_path: &P) -> Result<Self, Box<dyn Error>> {
        let bus = Bus::new(rom_path)?;
        if let Some(warning) = bus.cart.chip_warning() {
            log::warn!("warning: {warning}");
        }
        if let Some(note) = bus.cart.chip_note() {
            log::info!("note: {note}");
        }
        let rom_checksum = crc32fast::hash(&bus.cart.rom);
        let cpu = CPU::poweron();
        let ppu = PPU::new();
        let ppu_renderer = ppu::Renderer::new();
        let apu = Apu::new();

        Ok(Self {
            rom_path: rom_path.as_ref().to_path_buf().clone(),
            bus,
            cpu,
            ppu,
            ppu_renderer,
            apu,
            master_cycles: 0,
            cpu_master_cycles_to_wait: 0,
            apu_cycle_debt: 0,
            dma: Dma::default(),
            nmi_line: false,
            joypads: Default::default(),
            rom_checksum,
        })
    }

    /// Reset the emulated CPU and APU and start their boot sequences immediately.
    pub fn reset(&mut self) {
        self.cpu.reset();
        self.cpu_master_cycles_to_wait = 0;

        self.apu.reset();
        self.apu_cycle_debt = 0;

        self.bus.cart.reset_chip();
    }

    /// This function will be called every master cycle, it will update the
    /// CPU, PPU, APU and DMA state accordingly.
    pub fn update(&mut self) {
        self.sync_controllers();
        self.update_ppu_cycles();
        self.update_apu_cycles();
        self.bus.cart.step_chip(1);

        self.bus.io.step_auto_joypad();
        self.poll_hdma_start();
        self.poll_nmi();
        self.check_hv_irq();

        // DMA holds the bus while it is active, so the CPU does not run during that time.
        if !self.update_dma_cycles() {
            self.update_cpu_cycles();
        }

        self.master_cycles += 1;
    }

    /// Hand the host controller state to the emulated joypads.
    ///
    /// The joypads only act on it when their latch falls (auto-read strobe or a
    /// JOYOUT write), so pushing it every master cycle behaves like a real pad
    /// whose button contacts are always live.
    fn sync_controllers(&mut self) {
        for (port, state) in self.bus.io.controllers.iter_mut().zip(self.joypads) {
            port.set_buttons(state.bits());
        }
    }

    /// This function will be called every master cycle, it will either decrease the
    /// number of master cycles to wait or execute a cpu cycle
    pub fn update_cpu_cycles(&mut self) {
        if self.cpu_master_cycles_to_wait > 0 {
            self.cpu_master_cycles_to_wait -= 1;
            return;
        }

        // IRQB is active low: the H/V timer and the cartridge chip share the line
        let irq = self.bus.io.timeup_flag() || self.bus.cart.chip_irq();
        match self.cpu.cycle_with_irqb(!irq) {
            CycleResult::Internal => {
                self.cpu_master_cycles_to_wait = 6; // TODO : Confirm internal cpu cycle is 6 master cycles
            }
            CycleResult::Read => {
                let addr = *self.cpu.addr_bus();
                let (byte, speed) = self.bus.read(addr, &mut self.ppu, &mut self.apu);

                self.cpu.data_bus = byte;

                // Default to 6 cycles for now
                self.cpu_master_cycles_to_wait = speed.cycles();
            }
            CycleResult::Write => {
                let addr = *self.cpu.addr_bus();
                let byte = self.cpu.data_bus;

                self.cpu_master_cycles_to_wait = self.bus_write(addr, byte);
            }
        }
    }

    /// Writes `value` on the bus and returns the access time in master cycles.
    /// Before a PPU register write, the current line is drawn up to the current pixel with the old register values.
    pub fn bus_write(&mut self, addr: SnesAddress, value: u8) -> u32 {
        let ppu_register =
            matches!(addr.bank, 0x00..=0x3F | 0x80..=0xBF) && (0x2100..0x2140).contains(&addr.addr);
        if ppu_register && let Some(y) = self.ppu.visible_line() {
            self.ppu_renderer.render_until(&self.ppu, y, self.ppu.output_x());
        }
        self.bus.write(addr, value, &mut self.ppu, &mut self.apu).cycles()
    }

    /// Advance the APU by however many of its own 1.024 MHz cycles are
    /// owed, given one more master clock cycle has just elapsed.
    /// ~1 APU cycle per 20.97 master cycles
    pub fn update_apu_cycles(&mut self) {
        self.apu_cycle_debt += Apu::CLOCK_HZ;
        while self.apu_cycle_debt >= Self::MASTER_CLOCK_HZ {
            self.apu_cycle_debt -= Self::MASTER_CLOCK_HZ;
            self.apu.step(1);
        }
    }

    pub fn update_ppu_cycles(&mut self) {
        match self.ppu.tick() {
            None => {}
            Some(PpuEvent::DotStart) => {}
            Some(PpuEvent::HBlankStart) => self.on_hblank_start(),
            Some(PpuEvent::ScanlineStart(kind)) => {
                self.bus.io.set_hblank(false); // H-Blank ends
                match kind {
                    ScanlineKind::Normal => {}
                    ScanlineKind::VBlankStart => self.on_vblank_start(),
                    ScanlineKind::FrameStart => self.on_frame_start(),
                }

                if let Some(y) = self.ppu.visible_line() {
                    self.ppu_renderer.start_line(&self.ppu, y);
                }
            }
        }
    }

    /// Start of H-Blank (dot 274) on the current scanline.
    /// H-DMA starts later at dot 278, see [`poll_hdma_start`](Self::poll_hdma_start).
    fn on_hblank_start(&mut self) {
        self.bus.io.set_hblank(true);

        if let Some(y) = self.ppu.visible_line() {
            self.ppu_renderer.render_until(&self.ppu, y, SCREEN_WIDTH);
        }
    }

    /// First scanline of V-Blank (225, or 240 when SETINI's overscan bit is set).
    fn on_vblank_start(&mut self) {
        self.bus.io.set_vblank(true);
        self.bus.io.set_nmi_flag(true);

        // Hardware reloads the internal OAM address from OAMADD here,
        // but only when the screen isn't being force-blanked.
        if !self.ppu.force_blank() {
            // TODO : Reload OAM address
        }

        // Auto-joypad read: schedules the strobe ~74.5 dots into V-Blank if NMITIMEN enables it.
        self.bus.io.start_auto_joypad();
    }

    /// Scanline 0: V-Blank ends and a new frame begins. Scanline 0 is the
    /// pre-render line, nothing is drawn on it, the first visible line is 1.
    fn on_frame_start(&mut self) {
        self.bus.io.set_vblank(false);
        self.bus.io.set_nmi_flag(false);

        // The last visible scanline was rendered back at line 224's
        // H-Blank, so the back buffer is complete and safe to publish.
        self.ppu_renderer.swap_buffers();

        // Every channel starts the frame unfinished, enabled or not: a channel
        // enabled later in the frame runs from its A2A and NLTR registers.
        self.dma.channels = [HdmaChannelState::default(); 8];

        // HDMA init for the new frame.
        if self.bus.io.hdmaen != 0 {
            self.dma.hdma_pending = true;
            self.dma.hdma_init = true;
        }
    }

    /// Check if an NMI should be triggered.
    pub fn poll_nmi(&mut self) {
        let line = self.bus.io.nmi_enabled() && self.bus.io.nmi_flag();
        if line && !self.nmi_line {
            self.cpu.nmi();
        }
        self.nmi_line = line;
    }

    /// Check for the start of an HDMA pass
    pub fn poll_hdma_start(&mut self) {
        // HDMA transfers begin at dot 278 of every non-V-Blank scanline.
        if self.ppu.h_cycles == HDMA_START_DOT as u32 * 4
            && self.ppu.scanline < self.ppu.vblank_start_line()
            && self.bus.io.hdmaen != 0
        {
            self.dma.hdma_pending = true;
        }
    }

    /// NMITIMEN bits 5-4 select the H/V timer mode.
    pub fn check_hv_irq(&mut self) {
        let v = self.ppu.scanline;
        let h = self.bus.io.htime;
        let h_target = IRQ_TRIGGER_OFFSET + self.ppu.dot_start_cycle(h);

        let target = match self.bus.io.irq_mode() {
            IrqMode::Disabled => return,
            IrqMode::H => h_target,
            IrqMode::V => {
                if v != self.bus.io.vtime {
                    return;
                }
                V_IRQ_TRIGGER_CYCLES
            }
            IrqMode::HV => {
                if v != self.bus.io.vtime {
                    return;
                }
                if h == 0 {
                    V_IRQ_TRIGGER_CYCLES
                } else {
                    h_target
                }
            }
        };

        if self.ppu.h_cycles == target {
            self.bus.io.set_timeup_flag(true);
        }
    }

    /// Checks if the CPU is about to execute the first cycle of an instruction,
    /// and if so, also return the opcode that is about to be read by the CPU
    #[cfg(feature = "plugins")]
    pub fn is_cpu_instr_start(&mut self) -> Option<u8> {
        if self.cpu_master_cycles_to_wait != 0 || !self.cpu.is_instr_start() {
            None
        } else {
            let (opcode, _speed) =
                self.bus.read(*self.cpu.addr_bus(), &mut self.ppu, &mut self.apu);
            Some(opcode)
        }
    }
}

impl RSnesEmu {
    /// `update()` runs once per master cycle (~21.4M times/sec at
    /// native speed), and sampling the wall clock
    #[cfg(feature = "plugins")]
    const REAL_TIME_CHECK_PERIOD_CYCLES: u64 = 16384;

    #[cfg_attr(
        all(feature = "plugins", not(test)),
        expect(unused, reason = "unused for now, but makes sense to have")
    )]
    pub fn new(core: RSnesCore) -> Self {
        cfg_select! {
            feature = "plugins" => Self {
                core: Rc::new(RefCell::new(core)),
                plugin: None,
            },
            _ => Self { core },
        }
    }

    #[cfg(feature = "plugins")]
    pub fn new_with_plugin(
        core: RSnesCore,
        mut plugin: Option<Plugin>,
    ) -> Result<Self, piccolo::ExternError> {
        let rc = Rc::new(RefCell::new(core));

        if let Some(plugin) = &mut plugin {
            RSnesCore::inject_into_lua(&rc, plugin);
            plugin.run_init()?;
        }
        Ok(Self { core: rc, plugin })
    }

    /// The console, to read it.
    pub fn core(&self) -> impl Deref<Target = RSnesCore> {
        #[cfg(feature = "plugins")]
        return self.core.borrow();

        #[cfg(not(feature = "plugins"))]
        return &self.core;
    }

    /// The console, to change it.
    pub fn core_mut(&mut self) -> impl DerefMut<Target = RSnesCore> {
        #[cfg(feature = "plugins")]
        return self.core.borrow_mut();

        #[cfg(not(feature = "plugins"))]
        return &mut self.core;
    }

    #[cfg(feature = "plugins")]
    pub fn plugin_mut(&mut self) -> Option<&mut Plugin> {
        self.plugin.as_mut()
    }

    #[cfg(not(feature = "plugins"))]
    pub fn update(&mut self) {
        self.core.update();
    }

    #[cfg(feature = "plugins")]
    pub fn update(&mut self) -> Result<(), piccolo::ExternError> {
        // Advance the core exactly one master cycle, and grab everything
        // we need from it
        let (instr_start, master_cycles) = {
            let mut rsnes_mut = self.core.borrow_mut();
            rsnes_mut.update();

            let instr_start = rsnes_mut
                .is_cpu_instr_start()
                .map(|opcode| (opcode, *rsnes_mut.cpu.addr_bus()));

            (instr_start, rsnes_mut.master_cycles)
        };

        let Some(plugin) = self.plugin.as_mut() else {
            return Ok(());
        };

        if let Some((opcode, addr)) = instr_start {
            plugin.run_on_instr(opcode, addr)?;
        }

        if let Some(interval_action) = plugin.table.autoactions.on_interval.as_ref() {
            let interval_cycles = (interval_action.interval_seconds
                * RSnesCore::MASTER_CLOCK_HZ as f64)
                .round() as u64;

            let next = *plugin
                .next_interval_master_cycle
                .get_or_insert(master_cycles + interval_cycles);

            if master_cycles >= next {
                plugin.next_interval_master_cycle = Some(next + interval_cycles);

                let elapsed_seconds = master_cycles as f64 / RSnesCore::MASTER_CLOCK_HZ as f64;
                plugin.run_on_interval(elapsed_seconds)?;
            }
        }

        if plugin.table.autoactions.on_real_interval.is_some()
            && master_cycles & (Self::REAL_TIME_CHECK_PERIOD_CYCLES - 1) == 0
        {
            let now = Instant::now();
            let origin = *plugin.real_interval_origin.get_or_insert(now);
            let interval = Duration::from_secs_f64(
                plugin
                    .table
                    .autoactions
                    .on_real_interval
                    .as_ref()
                    .expect("checked is_some above")
                    .interval_seconds,
            );
            let next = *plugin.next_real_interval_instant.get_or_insert(now + interval);

            if now >= next {
                plugin.next_real_interval_instant = Some(next + interval);

                let elapsed_seconds = now.duration_since(origin).as_secs_f64();
                plugin.run_on_real_interval(elapsed_seconds)?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::snes_addr;
    use ppu::constants::{MASTER_CYCLES_PER_SCANLINE, SCANLINES_PER_FRAME};

    use crate::test_utils::*;

    #[test]
    fn test_cpu_update_function() {
        let mut rsnes = TestRsnesCore::new();

        let reset_addr = bus::cartridge::Cartridge::get_lorom_offset(snes_addr!(0:0xFFFC)).unwrap();
        rsnes.bus.cart.rom[reset_addr] = 0x00;
        rsnes.bus.cart.rom[reset_addr + 1] = 0x80;

        rsnes.bus.cart.rom[0] = 0xEA;
        rsnes.bus.cart.rom[1] = 0xA9;
        rsnes.bus.cart.rom[2] = 0x42;
        rsnes.bus.cart.rom[3] = 0x8D;
        rsnes.bus.cart.rom[4] = 0x34;
        rsnes.bus.cart.rom[5] = 0x12;

        rsnes.update();
        assert_eq!(rsnes.cpu_master_cycles_to_wait, 8);
        rsnes.cpu_master_cycles_to_wait = 0;
        rsnes.update();
        assert_eq!(rsnes.cpu.regs().PC, 0);
        rsnes.cpu_master_cycles_to_wait = 0;

        // NO-OP
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;
        assert_eq!(rsnes.cpu.regs().PC, 0x8000);
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;

        // LDA
        assert_ne!(rsnes.cpu.regs().A, 0x42);
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;

        // STA
        assert_ne!(rsnes.cpu.data_bus, 0x8D);
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;
        assert_eq!(rsnes.cpu.data_bus, 0x8D);
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;
        rsnes.update();
        rsnes.cpu_master_cycles_to_wait = 0;

        assert_eq!(rsnes.bus.wram.read(snes_addr!(0:0x1234)).0, 0x42);
    }

    #[test]
    fn update_steps_the_coprocessor_once_per_master_cycle() {
        let mut rsnes = TestRsnesCore::new();
        let (chip, cycles) = bus::cartridge::coprocessor::test_chip::TestChip::new(u64::MAX);
        rsnes.bus.cart.chip = Some(Box::new(chip));

        for _ in 0..100 {
            rsnes.update();
        }
        assert_eq!(cycles.get(), 100);

        rsnes.reset();
        assert_eq!(cycles.get(), 0);
    }

    #[test]
    fn reset_starts_cpu_and_apu_boot_sequences_immediately() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.cpu_master_cycles_to_wait = 42;
        rsnes.apu.skip_ipl_boot();
        rsnes.apu_cycle_debt = 42;

        rsnes.reset();

        assert_eq!(rsnes.cpu_master_cycles_to_wait, 0);
        assert!(rsnes.apu.ipl_active());
        assert_eq!(rsnes.apu_cycle_debt, 0);
        rsnes.update();
        assert_ne!(rsnes.cpu_master_cycles_to_wait, 42);
    }

    // ============================================================
    // update() - clock distribution
    // ============================================================

    /// The PPU advances from the same clock as everything else: one
    /// tick per master cycle, regardless of what the CPU is doing.
    #[test]
    fn test_ppu_advances_with_master_clock() {
        let mut rsnes = TestRsnesCore::new();

        tick_core(&mut rsnes, 100);

        assert_eq!(rsnes.master_cycles, 100);
        assert_eq!(rsnes.ppu.h_cycles, 100);
        assert_eq!(rsnes.ppu.dot(), 25, "4 master cycles per dot");
    }

    /// The APU is driven by the same clock at its own 1.024 MHz rate.
    #[test]
    fn test_apu_cycle_debt_tracks_clock_ratio() {
        let mut rsnes = TestRsnesCore::new();
        let cycles = 1_000u64;

        tick_core(&mut rsnes, cycles);

        let expected = (cycles * Apu::CLOCK_HZ) % RSnesCore::MASTER_CLOCK_HZ;
        assert_eq!(rsnes.apu_cycle_debt, expected);
    }

    #[test]
    fn test_interrupt_flags_clear_at_poweron() {
        let mut rsnes = TestRsnesCore::new();
        assert!(!rsnes.has_nmi_occured());
        assert!(!rsnes.has_irq_occured());
    }

    // ============================================================
    // $4212 HVBJOY - H-Blank
    // ============================================================

    /// Bit 6 is purely positional: set on entry to dot 274, cleared when
    /// the next scanline begins.
    #[test]
    fn test_hblank_flag_tracks_dot_position() {
        let mut rsnes = TestRsnesCore::new();

        tick_core(&mut rsnes, HBLANK_START_DOT as u64 * 4 - 1);
        assert!(!rsnes.bus.io.in_hblank());

        tick_core(&mut rsnes, 1);
        assert!(rsnes.bus.io.in_hblank());

        advance_core_to_scanline(&mut rsnes, 1);
        assert!(!rsnes.bus.io.in_hblank());
    }

    // ============================================================
    // $4212 HVBJOY / $4210 RDNMI - V-Blank
    // ============================================================

    /// Both flags go up on scanline 225 and come back down on scanline 0.
    #[test]
    fn test_vblank_flags_set_and_cleared() {
        let mut rsnes = TestRsnesCore::new();
        assert!(!rsnes.bus.io.in_vblank());
        assert!(!rsnes.bus.io.nmi_flag());

        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);
        assert!(rsnes.bus.io.in_vblank());
        assert!(rsnes.bus.io.nmi_flag());

        advance_core_to_scanline(&mut rsnes, 0);
        assert!(!rsnes.bus.io.in_vblank());
        assert!(!rsnes.bus.io.nmi_flag());
    }

    /// The V-Blank flag stays up for every scanline in the interval, not
    /// just the first one — ROMs poll it in a loop.
    #[test]
    fn test_vblank_flag_held_for_whole_interval() {
        let mut rsnes = TestRsnesCore::new();

        for line in VBLANK_START_LINE..SCANLINES_PER_FRAME {
            advance_core_to_scanline(&mut rsnes, line);
            assert!(
                rsnes.bus.io.in_vblank(),
                "should still be in V-Blank at line {line}"
            );
        }
    }

    /// The last visible line is still outside V-Blank.
    #[test]
    fn test_last_visible_scanline_is_not_vblank() {
        let mut rsnes = TestRsnesCore::new();
        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE - 1);
        assert!(!rsnes.bus.io.in_vblank());
    }

    /// Reading $4210 acknowledges the NMI. HVBJOY is positional and must
    /// not be disturbed by it.
    #[test]
    fn test_reading_rdnmi_acknowledges_without_clearing_vblank() {
        let mut rsnes = TestRsnesCore::new().0;
        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);

        let (value, _speed) = rsnes.bus.read(snes_addr!(0:0x4210), &mut rsnes.ppu, &mut rsnes.apu);

        assert_eq!(value & 0x80, 0x80, "read returns the flag that was set");
        assert!(!rsnes.bus.io.nmi_flag(), "read acknowledges");
        assert!(rsnes.bus.io.in_vblank(), "HVBJOY is unaffected");
    }

    /// SETINI bit 2 moves V-Blank to line 240, and the core follows it.
    #[test]
    fn test_overscan_moves_vblank_start() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.ppu.write(0x2133, 0x04);

        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);
        assert!(
            !rsnes.bus.io.in_vblank(),
            "line 225 is visible with overscan"
        );

        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE_OVERSCAN);
        assert!(rsnes.bus.io.in_vblank());
    }

    // ============================================================
    // V-Blank NMI
    // ============================================================

    /// With NMITIMEN bit 7 set, entering V-Blank must request an NMI.
    #[test]
    fn test_vblank_nmi_requested_when_enabled() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0x80;
        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);
        assert!(rsnes.has_nmi_occured());
    }

    /// With NMI disabled, no request — but the RDNMI flag still goes up.
    /// That asymmetry is real hardware: the flag is positional, the
    /// interrupt is opt-in.
    #[test]
    fn test_vblank_flag_set_even_when_nmi_disabled() {
        let mut rsnes = TestRsnesCore::new();
        assert!(!rsnes.bus.io.nmi_enabled());

        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);

        assert!(rsnes.bus.io.nmi_flag());
        assert!(!rsnes.has_nmi_occured());
    }

    // ============================================================
    // check_hv_irq - NMITIMEN bits 5-4
    // ============================================================

    #[test]
    fn test_irq_mode_decoding() {
        let mut rsnes = TestRsnesCore::new();
        for (bits, expected) in [
            (0b0000_0000, IrqMode::Disabled),
            (0b0001_0000, IrqMode::H),
            (0b0010_0000, IrqMode::V),
            (0b0011_0000, IrqMode::HV),
        ] {
            rsnes.bus.io.nmitimen = bits;
            assert_eq!(rsnes.bus.io.irq_mode(), expected);
        }
    }

    /// Mode 1 fires wherever H reaches HTIME, on any scanline.
    #[test]
    fn test_h_irq_fires_at_htime() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0b0001_0000;
        rsnes.bus.io.htime = 100;

        tick_core(&mut rsnes, 100 * 4 + IRQ_TRIGGER_OFFSET as u64);
        assert!(rsnes.has_irq_occured());
    }

    /// Past the long dots 323 and 327, dot 330 starts 4 cycles after 330 * 4,
    /// so the H-IRQ fires 4 cycles later too.
    #[test]
    fn test_h_irq_after_long_dots() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0b0001_0000;
        rsnes.bus.io.htime = 330;

        tick_core(&mut rsnes, 330 * 4 + IRQ_TRIGGER_OFFSET as u64);
        assert!(!rsnes.has_irq_occured());

        tick_core(&mut rsnes, 4);
        assert!(rsnes.has_irq_occured());
    }

    /// Mode 2 fires once per frame, at H = 0 of VTIME.
    #[test]
    fn test_v_irq_fires_on_target_scanline() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0b0010_0000;
        rsnes.bus.io.vtime = 42;

        advance_core_to_scanline(&mut rsnes, 100);
        assert!(rsnes.has_irq_occured());
    }

    /// Mode 2 must ignore every other scanline.
    #[test]
    fn test_v_irq_silent_on_other_scanlines() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0b0010_0000;
        rsnes.bus.io.vtime = 200;

        advance_core_to_scanline(&mut rsnes, 100);
        assert!(!rsnes.has_irq_occured());
    }

    /// Mode 3 needs both coordinates: an HTIME match on the wrong scanline
    /// must not fire.
    #[test]
    fn test_hv_irq_ignores_htime_match_on_wrong_scanline() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.nmitimen = 0b0011_0000;
        rsnes.bus.io.htime = 100;
        rsnes.bus.io.vtime = 200;

        advance_core_to_scanline(&mut rsnes, 150);
        assert!(!rsnes.has_irq_occured());
    }

    /// Mode 0 must never fire, even when both counters match.
    #[test]
    fn test_irq_disabled_never_fires() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.bus.io.htime = 100;
        rsnes.bus.io.vtime = 100;

        advance_core_to_scanline(&mut rsnes, 150);
        assert!(!rsnes.has_irq_occured());
        assert!(!rsnes.bus.io.timeup_flag());
    }

    // ============================================================
    // Scanline rendering
    // ============================================================

    // White backdrop at full brightness, then wait for dot `dot` of scanline 1.
    fn setup_white_line_until_dot(rsnes: &mut RSnesCore, dot: u64) {
        rsnes.ppu.write(0x2100, 0x0F);
        rsnes.ppu.write(0x2121, 0x00);
        rsnes.ppu.write(0x2122, 0xFF);
        rsnes.ppu.write(0x2122, 0x7F);
        advance_core_to_scanline(rsnes, 1);
        tick_core(rsnes, dot * 4);
    }

    fn fb_rgb(rsnes: &RSnesCore, x: usize, y: usize) -> [u8; 3] {
        let i = (2 * y * FRAMEBUFFER_WIDTH + 2 * x) * 3;
        let fb = &rsnes.ppu_renderer.framebuffer;
        [fb[i], fb[i + 1], fb[i + 2]]
    }

    /// Scanline N is drawn at its H-Blank, into framebuffer row N-1.
    /// Force blank makes the renderer emit black, which is easy to detect
    /// against a pre-filled buffer.
    #[test]
    fn test_scanline_rendered_at_hblank_of_visible_line() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.ppu.write(0x2100, 0x80);
        rsnes.ppu_renderer.framebuffer.fill(0xFF);

        advance_core_to_scanline(&mut rsnes, 1);
        assert_eq!(rsnes.ppu_renderer.framebuffer[0], 0xFF, "not drawn yet");

        tick_core(&mut rsnes, HBLANK_START_DOT as u64 * 4);

        // A row is 2 half-lines.
        let row_len = FRAMEBUFFER_WIDTH * 3 * 2;
        let row0 = &rsnes.ppu_renderer.framebuffer[..row_len];
        assert!(row0.iter().all(|&b| b == 0), "scanline 1 drew row 0");

        let row1 = &rsnes.ppu_renderer.framebuffer[row_len..row_len * 2];
        assert!(row1.iter().all(|&b| b == 0xFF), "row 1 untouched");
    }

    /// Scanline 0 is the pre-render line and draws nothing.
    #[test]
    fn test_prerender_scanline_draws_nothing() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.ppu.write(0x2100, 0x80);
        rsnes.ppu_renderer.framebuffer.fill(0xFF);

        tick_core(&mut rsnes, HBLANK_START_DOT as u64 * 4);

        assert!(rsnes.ppu_renderer.framebuffer.iter().all(|&b| b == 0xFF));
    }

    /// V-Blank scanlines draw nothing either.
    #[test]
    fn test_vblank_scanlines_draw_nothing() {
        let mut rsnes = TestRsnesCore::new();
        rsnes.ppu.write(0x2100, 0x80);

        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);
        rsnes.ppu_renderer.framebuffer.fill(0xFF);

        tick_core(&mut rsnes, MASTER_CYCLES_PER_SCANLINE as u64);

        assert!(rsnes.ppu_renderer.framebuffer.iter().all(|&b| b == 0xFF));
    }

    /// The back buffer becomes visible only when the frame completes.
    #[test]
    fn test_framebuffer_published_at_frame_start() {
        let mut rsnes = TestRsnesCore::new();

        // Park in V-Blank first so no further rendering overwrites the mark.
        advance_core_to_scanline(&mut rsnes, VBLANK_START_LINE);
        rsnes.ppu_renderer.framebuffer[0] = 0xAB;
        assert_ne!(rsnes.ppu_renderer.presented()[0], 0xAB, "not published yet");

        advance_core_to_scanline(&mut rsnes, 0);
        assert_eq!(rsnes.ppu_renderer.presented()[0], 0xAB);
    }

    /// Pixel x is output at dot 22 + x: a write at dot 122 only changes pixels 100 and after.
    #[test]
    fn test_mid_line_ppu_write_changes_the_rest_of_the_line() {
        let mut rsnes = TestRsnesCore::new();
        setup_white_line_until_dot(&mut rsnes, 122);
        rsnes.bus_write(snes_addr!(0:0x2100), 0x80); // force blank

        tick_core(&mut rsnes, (HBLANK_START_DOT as u64 - 122) * 4);
        assert_eq!(fb_rgb(&rsnes, 99, 0), [255, 255, 255]);
        assert_eq!(fb_rgb(&rsnes, 100, 0), [0, 0, 0]);
    }

    /// A write before dot 22 changes the whole line.
    #[test]
    fn test_ppu_write_before_first_pixel_changes_the_whole_line() {
        let mut rsnes = TestRsnesCore::new();
        setup_white_line_until_dot(&mut rsnes, 10);
        rsnes.bus_write(snes_addr!(0:0x2100), 0x80);

        tick_core(&mut rsnes, (HBLANK_START_DOT as u64 - 10) * 4);
        assert_eq!(fb_rgb(&rsnes, 0, 0), [0, 0, 0]);
    }

    /// A write during H-Blank does not change the line already drawn, only the next one.
    #[test]
    fn test_ppu_write_in_hblank_changes_the_next_line() {
        let mut rsnes = TestRsnesCore::new();
        setup_white_line_until_dot(&mut rsnes, 300);
        rsnes.bus_write(snes_addr!(0:0x2100), 0x80);

        advance_core_to_scanline(&mut rsnes, 2);
        tick_core(&mut rsnes, HBLANK_START_DOT as u64 * 4);
        assert_eq!(fb_rgb(&rsnes, 255, 0), [255, 255, 255]);
        assert_eq!(fb_rgb(&rsnes, 0, 1), [0, 0, 0]);
    }
}
