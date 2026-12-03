//! Mapping mode, ROM speed of a cartridge, and detection of
//! the mapping mode from the ROM data

use crate::constants::{
    HEADER_CHECKSUM_COMPLEMENT_OFFSET, HEADER_CHECKSUM_OFFSET, HEADER_SIZE,
    HEADER_SPEED_MAP_OFFSET, HEADER_TITLE_LEN, HIROM_HEADER_OFFSET, LOROM_HEADER_OFFSET,
};
use std::cmp::Ordering;
use strum_macros::Display;

/// Holds the `MappingMode` and `RomSpeed` extracted from the same
/// header byte in a SNES ROM.
///
/// Both values are encoded together (mapping mode in the low 4 bits,
/// speed in bit 4), so this struct groups them and allows a unified
/// `from_byte` function
pub struct SpeedAndMappingMode {
    /// Mapping mode, from the low 4 bits
    pub mapping_mode: MappingMode,
    /// ROM speed, from bit 4
    pub rom_speed: RomSpeed,
}

/// Represents the memory mapping mode of a SNES ROM.
///
/// SNES cartridges can be mapped in different ways depending on how the
/// ROM is organized. This affects how the CPU addresses the ROM contents.
#[derive(Display, Debug, Clone, Copy, PartialEq)]
pub enum MappingMode {
    /// LoROM (Low ROM) mapping mode.
    ///
    /// In LoROM, the CPU accesses the ROM in 32 KiB chunks starting at
    /// $8000 in each bank from $00–$7D and $80–$FF.
    LoRom,

    /// HiROM (High ROM) mapping mode.
    ///
    /// In HiROM, the CPU can access the ROM in 64 KiB banks starting
    /// at $0000 of banks from $4–$7D and $C0–$FF.
    HiRom,
}

/// Represents the speed of a SNES ROM.
///
/// Can be either Slow or Fast
#[derive(Display, Debug, Clone, Copy, PartialEq)]
pub enum RomSpeed {
    /// SlowROM
    Slow,
    /// FastROM
    Fast,
}

impl SpeedAndMappingMode {
    /// Creates `RomSpeed` and `MappingMode` values from a byte extracted from the ROM header.
    ///
    /// Args:
    ///     byte: Byte from the ROM header representing the ROM speed and mapping mode.
    ///
    /// Returns:
    ///     A SpeedAndMappingMode struct which contains the rom speed and the mapping mode,
    ///     or `None` if the mapping mode is unknown
    pub fn from_byte(byte: u8) -> Option<SpeedAndMappingMode> {
        // Coprocessor boards use their own map modes. Until their chip
        // brings its own memory map, they are mapped like the closest
        // standard layout, so the ROM loads and the chip can be detected.
        let mapping_mode = match byte & 0x0F {
            // $x2: S-DD1, $x3: SA-1
            0x0 | 0x2 | 0x3 => MappingMode::LoRom,
            // $xA: SPC7110 ($x5, ExHiROM, is not supported: it needs its own layout)
            0x1 | 0xA => MappingMode::HiRom,
            _ => return None,
        };

        let rom_speed = match (byte >> 4) & 1 {
            0 => RomSpeed::Slow,
            1 => RomSpeed::Fast,
            _ => return None,
        };

        Some(SpeedAndMappingMode {
            mapping_mode,
            rom_speed,
        })
    }
}

impl MappingMode {
    /// Detects the mapping mode of a ROM by scoring LoROM and HiROM headers.
    ///
    /// Args:
    ///     rom_data: Byte slice containing the full ROM data.
    ///
    /// Returns:
    ///     `Some(MappingMode)` if one mapping mode scores higher.
    ///     `None` if the mapping is ambiguous or the ROM is too small.
    pub fn detect_rom_mapping(rom_data: &[u8]) -> Option<MappingMode> {
        // Try LoROM header
        let lorom_score = Self::score_header(rom_data, LOROM_HEADER_OFFSET);
        // Try HiROM header
        let hirom_score = Self::score_header(rom_data, HIROM_HEADER_OFFSET);

        let mode = match lorom_score.cmp(&hirom_score) {
            Ordering::Greater => MappingMode::LoRom,
            Ordering::Less => MappingMode::HiRom,
            Ordering::Equal => return None,
        };

        // The header found must also declare a supported map mode
        // (e.g. ExHiROM is not), otherwise the ROM can't be loaded
        let map_byte = rom_data[mode.get_corresponding_header_offset() + HEADER_SPEED_MAP_OFFSET];
        SpeedAndMappingMode::from_byte(map_byte).map(|_| mode)
    }

    /// Returns the offset in the ROM where the header for this mapping mode is stored.
    ///
    /// Returns:
    ///     The header offset as `usize`.
    pub fn get_corresponding_header_offset(&self) -> usize {
        match self {
            MappingMode::HiRom => HIROM_HEADER_OFFSET,
            MappingMode::LoRom => LOROM_HEADER_OFFSET,
        }
    }

    /// Scores a header at a given offset for validity.
    ///
    /// Args:
    ///     rom_data: Byte slice containing the full ROM data.
    ///     address: Offset in the ROM where the header starts.
    ///
    /// Returns:
    ///     A score (`u32`) indicating how valid the header looks.
    ///     Higher scores indicate a more likely correct mapping.
    pub fn score_header(rom_data: &[u8], address: usize) -> u32 {
        if rom_data.len() < address + HEADER_SIZE {
            return 0;
        }

        let mut score: u32 = 0;

        let map_mode = SpeedAndMappingMode::from_byte(rom_data[address + HEADER_SPEED_MAP_OFFSET])
            .map(|a| a.mapping_mode);
        let complement = u16::from_le_bytes([
            rom_data[address + HEADER_CHECKSUM_COMPLEMENT_OFFSET],
            rom_data[address + HEADER_CHECKSUM_COMPLEMENT_OFFSET + 1],
        ]);
        let checksum = u16::from_le_bytes([
            rom_data[address + HEADER_CHECKSUM_OFFSET],
            rom_data[address + HEADER_CHECKSUM_OFFSET + 1],
        ]);

        let title = &rom_data[address..address + HEADER_TITLE_LEN];
        if title.is_ascii() {
            score += 2;
        }

        if checksum.wrapping_add(complement) == 0xffff {
            score += 8;
        }

        if address == LOROM_HEADER_OFFSET && map_mode == Some(MappingMode::LoRom) {
            score += 4;
        }
        if address == HIROM_HEADER_OFFSET && map_mode == Some(MappingMode::HiRom) {
            score += 4;
        }

        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::test_rom::*;
    use crate::constants::HIROM_BANK_SIZE;

    #[test]
    fn test_detect_lorom() {
        let rom = create_valid_lorom(HIROM_BANK_SIZE);
        let mode = MappingMode::detect_rom_mapping(&rom);

        assert_eq!(mode, Some(MappingMode::LoRom));
    }

    #[test]
    fn test_detect_hirom() {
        let rom = create_valid_hirom(HIROM_BANK_SIZE);
        let mode = MappingMode::detect_rom_mapping(&rom);

        assert_eq!(mode, Some(MappingMode::HiRom));
    }

    #[test]
    fn test_unknown_empty_rom() {
        let mut rom = vec![0; HIROM_BANK_SIZE];
        rom[HIROM_HEADER_OFFSET + HEADER_SPEED_MAP_OFFSET] = 1;
        let mode = MappingMode::detect_rom_mapping(&rom);

        assert_eq!(mode, None);
    }

    #[test]
    fn test_get_corresponding_header_offset() {
        assert_eq!(
            MappingMode::LoRom.get_corresponding_header_offset(),
            LOROM_HEADER_OFFSET
        );
        assert_eq!(
            MappingMode::HiRom.get_corresponding_header_offset(),
            HIROM_HEADER_OFFSET
        );
    }

    #[test]
    #[rustfmt::skip]
    fn test_from_byte_valid() {
        assert_eq!(SpeedAndMappingMode::from_byte(0x00).unwrap().mapping_mode, MappingMode::LoRom);
        assert_eq!(SpeedAndMappingMode::from_byte(0x01).unwrap().mapping_mode, MappingMode::HiRom);
        assert_eq!(SpeedAndMappingMode::from_byte(0x10).unwrap().mapping_mode, MappingMode::LoRom);
        assert_eq!(SpeedAndMappingMode::from_byte(0x11).unwrap().mapping_mode, MappingMode::HiRom);
    }

    #[test]
    fn test_from_byte_coprocessor_mapping_modes() {
        let mappings = [
            (0x32, MappingMode::LoRom), // S-DD1
            (0x23, MappingMode::LoRom), // SA-1
            (0x3A, MappingMode::HiRom), // SPC7110
        ];
        for (byte, expected) in mappings {
            assert_eq!(
                SpeedAndMappingMode::from_byte(byte).unwrap().mapping_mode,
                expected
            );
        }
    }

    #[test]
    fn test_from_byte_invalid_mapping_mode() {
        for byte in [0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0B, 0x0F] {
            assert!(
                SpeedAndMappingMode::from_byte(byte).is_none(),
                "{byte:#04X}"
            );
        }
    }

    #[test]
    fn test_exhirom_is_not_detected() {
        // a HiROM header that declares ExHiROM ($35)
        let mut rom = create_valid_hirom(HIROM_BANK_SIZE);
        rom[HIROM_HEADER_OFFSET + HEADER_SPEED_MAP_OFFSET] = 0x35;
        assert_eq!(MappingMode::detect_rom_mapping(&rom), None);
    }

    #[test]
    fn test_detect_sa1_rom() {
        let mut rom = create_valid_lorom(HIROM_BANK_SIZE);
        rom[LOROM_HEADER_OFFSET + HEADER_SPEED_MAP_OFFSET] = 0x23;
        assert_eq!(
            MappingMode::detect_rom_mapping(&rom),
            Some(MappingMode::LoRom)
        );
    }

    #[test]
    fn test_mapping_mode_display() {
        let mappings = [(MappingMode::LoRom, "LoRom"), (MappingMode::HiRom, "HiRom")];

        for (mapping, expected) in mappings {
            assert_eq!(format!("{}", mapping), expected);
        }
    }

    #[test]
    fn test_rom_speed_from_byte_slow() {
        let bytes = [0x00, 0x01];
        for &b in &bytes {
            assert_eq!(
                SpeedAndMappingMode::from_byte(b).unwrap().rom_speed,
                RomSpeed::Slow
            );
        }
    }

    #[test]
    fn test_rom_speed_from_byte_fast() {
        let bytes = [0x10, 0x11];
        for &b in &bytes {
            assert_eq!(
                SpeedAndMappingMode::from_byte(b).unwrap().rom_speed,
                RomSpeed::Fast
            );
        }
    }
}
