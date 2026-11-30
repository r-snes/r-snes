//! Main module for the `Bus` struct, which dispatches memory
//! accesses to the right components, and the `AccessSpeed` enum

use crate::cartridge::Cartridge;
use crate::io::Io;
use crate::wram::Wram;
use apu::Apu;
use common::snes_address::SnesAddress;
use ppu::ppu::PPU;
use std::error::Error;
use std::path::Path;

/// Speed of a memory access, which depends on the region being accessed
/// (and on MEMSEL for the cartridge ROM)
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum AccessSpeed {
    /// Fastest access, takes 6 master cycles
    Fast,

    /// Slow access, takes 8 master cycles
    Slow,

    /// Slowest access, takes 12 master cycles
    XSlow,
}

impl AccessSpeed {
    /// Number of master cycles taken by an access at this speed
    pub fn cycles(self) -> u32 {
        match self {
            Self::Fast => 6,
            Self::Slow => 8,
            Self::XSlow => 12,
        }
    }
}

/// The SNES memory bus, as seen by the main CPU
///
/// Owns the memory components living on the bus and routes each access
/// according to the SNES memory map:
pub struct Bus {
    /// Work RAM (128 KiB)
    pub wram: Wram,
    /// Game cartridge
    pub cart: Cartridge,
    /// I/O registers
    pub io: Io,
}

impl Bus {
    /// Creates a bus with the cartridge loaded from the ROM file at `rom_path`
    ///
    /// Returns an error if the ROM file cannot be loaded
    pub fn new<P: AsRef<Path>>(rom_path: P) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            cart: Cartridge::load_from_file(rom_path)?,
            wram: Wram::default(),
            io: Io::default(),
        })
    }

    /// Reads a byte at the given `SnesAddress`, along with the access speed.
    ///
    /// Returns open bus if nothing on the cartridge responds.
    pub fn read(&mut self, addr: SnesAddress, ppu: &mut PPU, apu: &mut Apu) -> (u8, AccessSpeed) {
        match Region::of(addr) {
            Region::Wram => self.wram.read(addr),
            Region::Io => match self.cart.chip_read(addr) {
                Some(result) => result,
                None => self.io.read(addr, &mut self.wram, ppu, apu),
            },
            Region::Cartridge => {
                let (value, speed) = self.cart.read(addr, self.memsel());
                (value.unwrap_or(self.io.open_bus), speed)
            }
        }
    }

    /// Writes a byte at the given `SnesAddress`, and returns the access speed.
    pub fn write(
        &mut self,
        addr: SnesAddress,
        value: u8,
        ppu: &mut PPU,
        apu: &mut Apu,
    ) -> AccessSpeed {
        match Region::of(addr) {
            Region::Wram => self.wram.write(addr, value),
            Region::Io => match self.cart.chip_write(addr, value) {
                Some(speed) => speed,
                None => self.io.write(addr, value, &mut self.wram, ppu, apu),
            },
            Region::Cartridge => self.cart.write(addr, value, self.memsel()),
        }
    }

    /// Whether fast ROM access is enabled (MEMSEL bit 0)
    fn memsel(&self) -> bool {
        self.io.memsel & 1 != 0
    }
}

/// Component an address belongs to, according to the SNES memory map
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    /// Work RAM: banks `$7E-$7F`, mirrored at `$0000-$1FFF` of banks `$00-$3F` / `$80-$BF`
    Wram,
    /// I/O registers: `$2000-$5FFF` of banks `$00-$3F` / `$80-$BF`.
    /// Some coprocessors map their registers in the free parts of this range
    /// (e.g. S-RTC at `$2800`, SA-1 at `$2200`), so the cartridge chip is asked first.
    Io,
    /// Everything else: the cartridge
    Cartridge,
}

impl Region {
    fn of(addr: SnesAddress) -> Self {
        match addr.bank {
            0x00..=0x3F | 0x80..=0xBF => match addr.addr {
                0x0000..0x2000 => Self::Wram,
                0x2000..0x6000 => Self::Io,
                0x6000..=0xFFFF => Self::Cartridge,
            },
            0x7E..=0x7F => Self::Wram,
            0x40..=0x7D | 0xC0..=0xFF => Self::Cartridge,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::test_rom::*;
    use common::snes_address::snes_addr;

    fn init_extern_components() -> (PPU, Apu) {
        let ppu = PPU::new();
        let apu = Apu::new();

        (ppu, apu)
    }

    #[test]
    fn test_wram_read_write_through_bus() {
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        let addr = snes_addr!(0:0x0010);
        bus.write(addr, 0x42, &mut ppu, &mut apu);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x42);

        let addr_mirror = snes_addr!(0x80:0x0010);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x42);
        assert_eq!(bus.read(addr_mirror, &mut ppu, &mut apu).0, 0x42);

        let real_addr = snes_addr!(0x7E:0x0010);
        assert_eq!(bus.read(real_addr, &mut ppu, &mut apu).0, 0x42);

        bus.write(real_addr, 0x21, &mut ppu, &mut apu);
        assert_eq!(bus.read(real_addr, &mut ppu, &mut apu).0, 0x21);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x21);
        assert_eq!(bus.read(addr_mirror, &mut ppu, &mut apu).0, 0x21);
    }

    #[test]
    fn test_io_read_write_through_bus() {
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        bus.io.open_bus = 0x20;
        let addr = snes_addr!(0:0x5000);
        let read_value = bus.read(addr, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0x20);

        bus.write(addr, 0x40, &mut ppu, &mut apu);
        let read_value = bus.read(addr, &mut ppu, &mut apu).0;
        assert_eq!(read_value, 0x40);
    }

    #[test]
    fn test_rom_read_write_through_bus() {
        let (mut ppu, mut apu) = init_extern_components();
        let mut rom_data = create_valid_lorom(0x100000 * 0x40);
        rom_data[0x0001] = 0x42;
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        let addr = snes_addr!(0:0x8001);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x42);
        bus.write(addr, 0x21, &mut ppu, &mut apu);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x42);

        let other_addr = snes_addr!(0x40:0x8001);
        assert_eq!(bus.read(other_addr, &mut ppu, &mut apu).0, 0);
        bus.write(other_addr, 0x21, &mut ppu, &mut apu);
        assert_eq!(bus.read(other_addr, &mut ppu, &mut apu).0, 0);
    }

    #[test]
    fn test_rom_read_out_of_range() {
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        // Create an address mapped to an offset beyond the 128 KiB dummy ROM.
        let addr = snes_addr!(0x7D:0xFFFF);
        bus.io.open_bus = 123;
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 123);
    }

    // ---- APU communication port tests (from the APU link branch) ----
    // The port handling itself now lives in Io ($2140-$2143 within the
    // 0x2000..0x6000 range routed to io.read/io.write with `apu`), but
    // these tests still exercise the full path through the Bus and
    // verify the CPU<->SPC700 port protocol end to end.

    #[test]
    fn test_apu_port_read_returns_spc700_output() {
        // The main CPU reads $2140 — it should see what the SPC700 wrote
        // to its own $F4 (port_out), not anything the main CPU wrote itself.
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        apu.memory.port_out[0] = 0xAB; // simulate SPC700 having written this
        let addr = snes_addr!(0:0x2140);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0xAB);
    }

    #[test]
    fn test_apu_port_write_lands_in_port_in() {
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        let addr = snes_addr!(0:0x2140);
        bus.write(addr, 0xCD, &mut ppu, &mut apu);
        assert_eq!(
            apu.memory.port_in[0], 0xCD,
            "SPC700 reads this via its own $F4"
        );
    }

    #[test]
    fn test_apu_ports_mirrored_across_banks() {
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        let addr = snes_addr!(0x80:0x2143); // port 3, mirrored bank
        bus.write(addr, 0xEF, &mut ppu, &mut apu);
        assert_eq!(apu.memory.port_in[3], 0xEF);
    }

    #[test]
    fn test_apu_ports_do_not_leak_into_io() {
        // $2140-$217F are ALL APU ports (the four CPUIO registers are
        // mirrored every 4 bytes, matching hardware), so a "nearby" address
        // like $2144 is still a port. Probe a genuinely unrelated, readable
        // I/O register instead: DMAP0 at $4300.
        let (mut ppu, mut apu) = init_extern_components();
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();

        let port_addr = snes_addr!(0:0x2140);
        bus.write(port_addr, 0x99, &mut ppu, &mut apu);

        let io_addr = snes_addr!(0:0x4300); // DMAP0 — real register storage
        bus.write(io_addr, 0x55, &mut ppu, &mut apu);

        assert_eq!(bus.read(io_addr, &mut ppu, &mut apu).0, 0x55);
        assert_eq!(
            bus.io.dma_channels[0].dmap, 0x55,
            "write went to the DMA register"
        );
        assert_eq!(apu.memory.port_in[0], 0x99, "port write stayed in the APU");
    }

    // --- coprocessor routing --------------------------------------------------

    use crate::cartridge::coprocessor::test_chip::TestChip;

    fn bus_with_test_chip() -> Bus {
        let rom_data = create_valid_lorom(0x20000);
        let (rom_path, _dir) = create_temp_rom(&rom_data);
        let mut bus = Bus::new(&rom_path).unwrap();
        bus.cart.chip = Some(Box::new(TestChip::new(u64::MAX).0));
        bus
    }

    #[test]
    fn test_chip_register_in_io_range_shadows_io() {
        let (mut ppu, mut apu) = init_extern_components();
        let mut bus = bus_with_test_chip();
        let addr = snes_addr!(0x00:0x2800);

        assert_eq!(bus.write(addr, 0x42, &mut ppu, &mut apu), AccessSpeed::Fast);
        assert_eq!(
            bus.read(addr, &mut ppu, &mut apu),
            (0x42, AccessSpeed::Fast)
        );
        // mirrored in the high banks like the real I/O range
        assert_eq!(
            bus.read(snes_addr!(0xBF:0x2800), &mut ppu, &mut apu).0,
            0x42
        );
    }

    #[test]
    fn test_chip_register_in_cart_range() {
        let (mut ppu, mut apu) = init_extern_components();
        let mut bus = bus_with_test_chip();
        bus.cart.step_chip(7);

        assert_eq!(
            bus.read(snes_addr!(0x00:0x6000), &mut ppu, &mut apu),
            (7, AccessSpeed::Slow)
        );
    }

    #[test]
    fn test_io_unaffected_where_chip_does_not_respond() {
        let (mut ppu, mut apu) = init_extern_components();
        let mut bus = bus_with_test_chip();

        // Same check as `test_io_read_write_through_bus`, with a chip present
        bus.io.open_bus = 0x20;
        let addr = snes_addr!(0:0x5000);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x20);
        bus.write(addr, 0x40, &mut ppu, &mut apu);
        assert_eq!(bus.read(addr, &mut ppu, &mut apu).0, 0x40);
    }

    #[test]
    fn test_memory_map_regions() {
        let cases = [
            (snes_addr!(0x00:0x0000), Region::Wram),
            (snes_addr!(0xBF:0x1FFF), Region::Wram),
            (snes_addr!(0x7E:0x0000), Region::Wram),
            (snes_addr!(0x7F:0xFFFF), Region::Wram),
            (snes_addr!(0x00:0x2000), Region::Io),
            (snes_addr!(0x80:0x4200), Region::Io),
            (snes_addr!(0x3F:0x5FFF), Region::Io),
            (snes_addr!(0x00:0x6000), Region::Cartridge),
            (snes_addr!(0x80:0x8000), Region::Cartridge),
            (snes_addr!(0x40:0x0000), Region::Cartridge),
            (snes_addr!(0x7D:0xFFFF), Region::Cartridge),
            (snes_addr!(0xC0:0x1000), Region::Cartridge),
            (snes_addr!(0xFF:0xFFFF), Region::Cartridge),
        ];
        for (addr, expected) in cases {
            assert_eq!(Region::of(addr), expected, "{addr:?}");
        }
    }
}
