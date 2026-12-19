//! Provides `Wram`, the 128 KiB Work RAM of the SNES

use crate::bus::AccessSpeed;
use crate::constants::WRAM_SIZE;

use common::snes_address::SnesAddress;
use std::ops::Range;

/// WRAM (Work RAM) - 128 KiB (2 full banks)
///
/// - Located in banks 0x7E and 0x7F (64 KiB each).  
/// - A portion of bank 0x7E (`0x0000–0x1FFF`) is mirrored across all banks  
///   0x00–0x3F and 0x80–0xBF.
///
/// For example, the addresses `0x001000`, `0x7E1000`, and `0x9E1000` all refer to
/// the same memory location.
///
/// Warning: bank 0x7F is not mirrored, so `0x7F1000` is independent.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Wram {
    /// Raw WRAM contents: bank 0x7E followed by bank 0x7F
    #[serde(with = "common::serde_arrays::boxed_array")]
    pub data: Box<[u8; WRAM_SIZE]>,
    /// Offsets written by [`Wram::write`] since this field was last reset,
    /// so a tool watching memory checks only those bytes instead of
    /// comparing the whole WRAM every cycle. Not part of a save state.
    #[serde(skip)]
    pub written: Range<usize>,
}

impl Default for Wram {
    fn default() -> Self {
        Self {
            data: Box::new([0; WRAM_SIZE]),
            written: 0..0,
        }
    }
}

impl Wram {
    fn panic_invalid_addr(addr: SnesAddress) -> ! {
        panic!(
            "Incorrect access to the WRAM at address: {:06X}",
            usize::from(addr)
        );
    }

    /// Converts a `SnesAddress` into an internal WRAM offset.
    ///
    /// Handles the mirroring of the lower 0x2000 bytes across banks 0x00–0x3F and 0x80–0xBF,
    /// and maps banks 0x7E and 0x7F to the actual 128 KiB WRAM.
    ///
    /// # Panics
    /// Panics if the given address does not correspond to a valid WRAM location.
    fn to_offset(addr: SnesAddress) -> usize {
        match addr.bank {
            0x00..=0x3F | 0x80..=0xBF if addr.addr < 0x2000 => addr.addr as usize,
            0x7E => addr.addr as usize,
            0x7F => addr.addr as usize + 0x10000,
            _ => Self::panic_invalid_addr(addr),
        }
    }
}

impl Wram {
    /// Reads a byte from WRAM at the given `SnesAddress`.
    ///
    /// The address is first translated to an internal WRAM offset using `to_offset`.
    ///
    /// # Panics
    /// Panics if the address is invalid or out of bounds.
    pub fn read(&self, addr: SnesAddress) -> (u8, AccessSpeed) {
        let offset = Self::to_offset(addr);
        let byte = *self.data.get(offset).unwrap_or_else(|| {
            panic!(
                "ERROR: Couldn't extract value from RAM at address: {:06X}",
                usize::from(addr)
            )
        });
        (byte, AccessSpeed::Slow)
    }

    /// Writes a byte to WRAM at the given `SnesAddress`.
    ///
    /// The address is first translated to an internal WRAM offset using `to_offset`.
    ///
    /// # Panics
    /// Panics if the address is invalid or out of bounds.
    pub fn write(&mut self, addr: SnesAddress, value: u8) -> AccessSpeed {
        let offset = Self::to_offset(addr);
        if offset < self.data.len() {
            self.data[offset] = value;
            self.written = if self.written.is_empty() {
                offset..offset + 1
            } else {
                self.written.start.min(offset)..self.written.end.max(offset + 1)
            };
        } else {
            // Shouldn't come here, panics just in case
            Self::panic_invalid_addr(addr);
        }

        AccessSpeed::Slow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::snes_address::snes_addr;

    #[test]
    fn test_good_map_addr() {
        for bank in (0x00..=0x3F).chain(0x80..=0xBF) {
            for addr in 0..0x2000 {
                let address: SnesAddress = snes_addr!(bank:addr);
                assert_eq!(Wram::to_offset(address), addr as usize);
            }
        }
    }

    #[test]
    #[should_panic]
    fn test_bad_map_addr_panics() {
        Wram::to_offset(snes_addr!(0:0x2000));
    }

    #[test]
    #[should_panic]
    fn test_bad_map_addr_panics2() {
        Wram::to_offset(snes_addr!(0x0F:0x2000));
    }

    #[test]
    #[should_panic(expected = "Incorrect access to the WRAM at address: E32345")]
    fn test_bad_map_addr_panic_message_read() {
        let wram = Wram::default();

        wram.read(snes_addr!(0xE3:0x2345));
    }

    #[test]
    #[should_panic(expected = "Incorrect access to the WRAM at address: E32345")]
    fn test_bad_map_addr_panic_message_write() {
        let mut wram = Wram::default();

        wram.write(snes_addr!(0xE3:0x2345), 0x43);
    }

    #[test]
    fn test_simple_read_write() {
        let mut wram = Wram::default();
        let mirrored_addr = snes_addr!(0x20:0x1456);
        let first_full_bank_addr = snes_addr!(0x7E:0x4444);
        let second_full_bank_addr = snes_addr!(0x7F:0x3E58);

        wram.write(mirrored_addr, 0x43);
        assert_eq!(wram.read(mirrored_addr).0, 0x43);

        wram.write(first_full_bank_addr, 0xF3);
        assert_eq!(wram.read(first_full_bank_addr).0, 0xF3);

        wram.write(second_full_bank_addr, 0x2E);
        assert_eq!(wram.read(second_full_bank_addr).0, 0x2E);
    }

    #[test]
    fn test_full_bank_edges() {
        let mut wram = Wram::default();
        let first_bank_end = snes_addr!(0x7E:0xFFFF);
        let second_bank_start = snes_addr!(0x7F:0x0000);
        let second_bank_end = snes_addr!(0x7F:0x0000);

        wram.write(first_bank_end, 0xF3);
        assert_eq!(wram.read(first_bank_end).0, 0xF3);

        assert_eq!(wram.read(second_bank_start).0, 0x00); // To check if first bank don't override

        wram.write(second_bank_start, 0x2E);
        assert_eq!(wram.read(second_bank_start).0, 0x2E);

        assert_eq!(wram.read(first_bank_end).0, 0xF3); // To check if second bank don't override first bank

        wram.write(second_bank_end, 0x45);
        assert_eq!(wram.read(second_bank_end).0, 0x45);
    }

    #[test]
    fn test_written_spans_every_write() {
        let mut wram = Wram::default();
        assert!(wram.written.is_empty());

        wram.write(snes_addr!(0x7E:0x0010), 0x01);
        assert_eq!(wram.written, 0x10..0x11);

        // A mirror of bank 7E and bank 7F both widen the range.
        wram.write(snes_addr!(0x00:0x0004), 0x01);
        wram.write(snes_addr!(0x7F:0x0000), 0x01);
        assert_eq!(wram.written, 0x04..0x10001);
    }
}
