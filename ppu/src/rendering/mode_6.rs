//! BG Mode 6 renderer: one 4bpp layer (BG1), in BG hires.
//!
//! It is drawn like BG1 in Mode 5: 512 half-pixels per line, tiles always 16 half-pixels
//! wide (8x8 tiles become 16x8, 16x16 stays 16x16), the sub screen on the left half-pixel
//! and the main screen on the right one, HOFS in full pixels, the same mosaic, interlace
//! and color math (fixed color only).
//! BG1 uses 8 palettes of 16 colors. Color 0 is transparent.
//! BG2 is not drawn. BG3 is not drawn either: its tilemap changes the scroll of each
//! column of BG1 (offset-per-tile, two rows like mode 2, see `Renderer::opt_scroll`).
//! A column is 8 pixels, one 16x8 tile of BG1. BG3 tiles are 8 pixels wide too,
//! even with 16x16 tiles: an entry never covers 2 columns.
//! Horizontal values count half-pixels: they replace bits 3-9 of 2 * HOFS, so 8 moves a
//! column by half a tile, and only bits 0-1 of HOFS are kept.

use crate::ppu::PPU;
use crate::rendering::renderer::{BgParams, BitDepth, Layer, Priority, Renderer};
use std::ops::Range;

impl Renderer {
    /// Renders BG1 in Mode 6 on pixels `x_range` of framebuffer row `y`.
    pub fn render_scanline_mode6(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        // Mode 6 order (front to back), between the sprites (OBJ0-OBJ3 = 3, 6, 9, 12):
        //   OBJ3 > BG1.1 > OBJ2 > OBJ1 > BG1.0 > OBJ0 > backdrop
        let bg = 0;
        let to_main = ppu.regs.tm & 0x01 != 0;
        let to_sub = ppu.regs.ts & 0x01 != 0;
        if !to_main && !to_sub {
            return;
        }

        let (w64, h64) = ppu.regs.bg_tilemap_size(bg);
        let (scroll_x, scroll_y) = ppu.regs.bg_scroll(bg);

        self.render_bg_scanline(
            ppu,
            y,
            x_range,
            &BgParams {
                tilemap_base: ppu.regs.bg_tilemap_addr(bg),
                tiledata_base: ppu.regs.bg_tiledata_addr(bg),
                scroll_x,
                scroll_y,
                bpp: BitDepth::Four,
                palette_base: 0,
                w64,
                h64,
                tile16: ppu.regs.bg_tile16(bg),
                mosaic: ppu.regs.bg_mosaic(bg),
                z_low: Priority::new(5),
                z_high: Priority::new(11),
                layer: Layer::Bg1,
                to_main,
                to_sub,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::ppu::PPU;
    use crate::rendering::renderer::Renderer;
    use crate::test_utils::{
        blue, enable, fb_half_line_pixel, fb_half_pixel, fb_pixel, fill_tilemap, green, red,
        render, rgb, set_color, set_tilemap_entry, setup_sprite_at_origin, write_scroll,
    };

    // ============================================================
    // Helpers
    // ============================================================

    // BG1: tilemap 0x0400, CHR 0x2000.
    const BG1_MAP: usize = 0x0400;
    const BG1_CHR: usize = 0x2000;

    // Mode 6 PPU at full brightness, with the BG1 addresses above. No layer enabled.
    fn make_ppu_mode6() -> PPU {
        let mut ppu = PPU::new();
        ppu.write(0x2100, 0x0F);
        ppu.write(0x2105, 0x06);
        ppu.write(0x2107, 0x04); // BG1SC: tilemap 0x0400
        ppu.write(0x210B, 0x02); // BG12NBA: BG1 CHR 0x2000
        ppu
    }

    // BG1 tiles 0 and 1 (4bpp): tile 0 full of color 1 (red), tile 1 full of color 2 (blue).
    // Every BG1 tilemap entry is `entry`.
    fn setup_bg1_tiles(ppu: &mut PPU, entry: u16) {
        fill_tilemap(ppu, BG1_MAP, entry);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00FF; // tile 0: plane 0
            ppu.vram.memory[BG1_CHR + 16 + row] = 0xFF00; // tile 1: plane 1
        }
        set_color(ppu, 1, 0x001F);
        set_color(ppu, 2, 0x7C00);
    }

    // ============================================================
    // Layers
    // ============================================================

    // BG1 is 4bpp: palette 1, color 1 reads CGRAM 1 * 16 + 1 = 17.
    #[test]
    fn test_mode6_bg1_is_4bpp() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        fill_tilemap(&mut ppu, BG1_MAP, 0x0400); // tile 0, palette 1
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00FF;
            ppu.vram.memory[BG1_CHR + 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 17, 0x001F);

        assert_eq!(fb_pixel(&render(&ppu, 0), 0, 0), red());
    }

    // BG2 is not drawn: enabling it draws nothing.
    #[test]
    fn test_mode6_has_no_bg2() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x02);
        ppu.write(0x2108, 0x08); // BG2SC: tilemap 0x0800 (all tile 0)
        ppu.write(0x210B, 0x30); // BG2 CHR 0x3000
        for row in 0..8 {
            ppu.vram.memory[0x3000 + row] = 0x00FF; // tile 0 opaque in 2bpp and 4bpp
        }
        set_color(&mut ppu, 1, 0x001F);

        assert_eq!(fb_pixel(&render(&ppu, 0), 0, 0), (0, 0, 0));
    }

    // BG3 is not drawn: enabling it draws nothing.
    #[test]
    fn test_mode6_has_no_bg3() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x04);
        ppu.write(0x2109, 0x0C); // BG3SC: tilemap 0x0C00 (all tile 0)
        for row in 0..8 {
            ppu.vram.memory[row] = 0x00FF; // BG3 CHR 0x0000: tile 0 opaque
        }
        set_color(&mut ppu, 1, 0x001F);

        assert_eq!(fb_pixel(&render(&ppu, 0), 0, 0), (0, 0, 0));
    }

    // ============================================================
    // Half-pixels
    // ============================================================

    // BG x counts half-pixels: left half-pixel shows BG x = 2x, right one 2x + 1.
    // Row 1 of tile 0 (scanline 1, framebuffer row 0) alternates color 1 and transparent.
    #[test]
    fn test_mode6_bg_half_pixels() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.vram.memory[BG1_CHR + 1] = 0x00AA; // BG x 0, 2, 4, 6 opaque

        let r = render(&ppu, 0);
        assert_eq!(fb_half_pixel(&r, 0, 0), red());
        assert_eq!(fb_half_pixel(&r, 1, 0), (0, 0, 0));
        assert_eq!(fb_half_pixel(&r, 2, 0), red());
        assert_eq!(fb_half_pixel(&r, 3, 0), (0, 0, 0));
    }

    // Each part of a line uses the values at the time it is drawn.
    #[test]
    fn test_mode6_mid_line_write() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);

        let mut r = Renderer::new();
        r.start_line(&ppu, 0);
        r.render_until(&ppu, 0, 100);
        set_color(&mut ppu, 1, 0x7C00);
        r.render_until(&ppu, 0, 200);
        ppu.write(0x2100, 0x80); // force blank
        r.render_until(&ppu, 0, 256);

        assert_eq!(fb_pixel(&r, 99, 0), red());
        assert_eq!(fb_pixel(&r, 100, 0), blue());
        assert_eq!(fb_pixel(&r, 199, 0), blue());
        assert_eq!(fb_pixel(&r, 200, 0), (0, 0, 0));
    }

    // The left half-pixel is the sub screen, the right one the main screen.
    #[test]
    fn test_mode6_sub_left_main_right() {
        let cases = [
            (0x01, 0x00, (0, 0, 0), red()),
            (0x00, 0x01, red(), (0, 0, 0)),
        ];
        for (tm, ts, left, right) in cases {
            let mut ppu = make_ppu_mode6();
            ppu.write(0x212C, tm);
            ppu.write(0x212D, ts);
            setup_bg1_tiles(&mut ppu, 0x0000);

            let r = render(&ppu, 0);
            assert_eq!(fb_half_pixel(&r, 0, 0), left, "TM {tm:#04X} TS {ts:#04X}");
            assert_eq!(fb_half_pixel(&r, 1, 0), right, "TM {tm:#04X} TS {ts:#04X}");
        }
    }

    // In hires, the sub screen backdrop is CGRAM 0, not the fixed color.
    #[test]
    fn test_mode6_sub_backdrop_is_cgram0() {
        let mut ppu = make_ppu_mode6();
        set_color(&mut ppu, 0, 0x03E0);
        ppu.write(0x2132, 0x3F); // COLDATA: red 31 (would be visible if used)

        let r = render(&ppu, 0);
        assert_eq!(fb_half_pixel(&r, 0, 0), green());
        assert_eq!(fb_half_pixel(&r, 1, 0), green());
    }

    // ============================================================
    // Tiles
    // ============================================================

    // 8x8 tiles are 16x8: CHR tile 0 on half-pixels 0-7 (screen x 0-3),
    // CHR tile 1 on half-pixels 8-15 (screen x 4-7), then the next tilemap entry.
    #[test]
    fn test_mode6_tile_16x8() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.vram.memory[BG1_MAP + 1] = 0x0001; // entry 1: CHR 1 then CHR 2 (empty)

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 3, 0), red());
        assert_eq!(fb_pixel(&r, 4, 0), blue());
        assert_eq!(fb_pixel(&r, 8, 0), blue());
        assert_eq!(fb_pixel(&r, 12, 0), (0, 0, 0));
    }

    // 16x8 tiles are 8 rows tall: line 8 reads the second tilemap row.
    #[test]
    fn test_mode6_tile_16x8_height() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0001;
        }

        // Framebuffer row 7 is scanline 8.
        assert_eq!(fb_pixel(&render(&ppu, 6), 0, 6), red());
        assert_eq!(fb_pixel(&render(&ppu, 7), 0, 7), blue());
    }

    // 16x16 tiles keep their size: rows 8-15 read CHR tile + 16.
    #[test]
    fn test_mode6_tile_16x16() {
        let mut ppu = make_ppu_mode6();
        ppu.write(0x2105, 0x16); // mode 6, BG1 16x16
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + 16 * 16 + row] = 0xFF00; // CHR 16: color 2
        }

        // Scanline 8 is row 8 of the tile.
        assert_eq!(fb_pixel(&render(&ppu, 6), 0, 6), red());
        assert_eq!(fb_pixel(&render(&ppu, 7), 0, 7), blue());
    }

    // Horizontal flip mirrors the 16 half-pixels: CHR tile 1 comes first.
    #[test]
    fn test_mode6_flip_x() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x4000); // tile 0, flip X

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), blue());
        assert_eq!(fb_pixel(&r, 4, 0), red());
    }

    // ============================================================
    // Scroll
    // ============================================================

    // HOFS counts full pixels: HOFS 2 scrolls by 4 half-pixels, HOFS 4 by a whole CHR tile.
    #[test]
    fn test_mode6_hofs_full_pixels() {
        for (hofs, x0, x2) in [(2u16, red(), blue()), (4, blue(), blue())] {
            let mut ppu = make_ppu_mode6();
            enable(&mut ppu, 0x01);
            setup_bg1_tiles(&mut ppu, 0x0000);
            write_scroll(&mut ppu, 0x210D, hofs);

            let r = render(&ppu, 0);
            assert_eq!(fb_pixel(&r, 0, 0), x0, "HOFS {hofs}");
            assert_eq!(fb_pixel(&r, 2, 0), x2, "HOFS {hofs}");
        }
    }

    // ============================================================
    // Interlace
    // ============================================================

    // BG y counts half-lines: scanline 4 of field 0 reads BG y 8 (tilemap row 1), not 4.
    #[test]
    fn test_mode6_interlace_doubles_lines() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0001;
        }
        ppu.write(0x2133, 0x01); // SETINI: interlace
        assert_eq!(fb_half_line_pixel(&render(&ppu, 3), 0, 6), blue());

        ppu.write(0x2133, 0x00); // no interlace: BG y 4
        assert_eq!(fb_pixel(&render(&ppu, 3), 0, 3), red());
    }

    // ============================================================
    // Sprites and windows
    // ============================================================

    // A sprite pixel covers both half-pixels when it is on both screens,
    // only the right one when it is only on the main screen.
    #[test]
    fn test_mode6_sprite_full_pixel() {
        for (ts, left) in [(0x10, green()), (0x00, (0, 0, 0))] {
            let mut ppu = make_ppu_mode6();
            ppu.write(0x212C, 0x10);
            ppu.write(0x212D, ts);
            setup_sprite_at_origin(&mut ppu, 0x00, 0, 0x03E0);

            let r = render(&ppu, 0);
            assert_eq!(fb_half_pixel(&r, 0, 0), left, "TS {ts:#04X}");
            assert_eq!(fb_half_pixel(&r, 1, 0), green(), "TS {ts:#04X}");
        }
    }

    // Window positions count full pixels: window 1 on x = 0 hides both half-pixels of x 0.
    #[test]
    fn test_mode6_window_full_pixel() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.write(0x2123, 0x02); // W12SEL: BG1 window 1
        ppu.write(0x2126, 0x00); // WH0: left 0
        ppu.write(0x2127, 0x00); // WH1: right 0
        ppu.write(0x212E, 0x01); // TMW: BG1
        ppu.write(0x212F, 0x01); // TSW: BG1

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), (0, 0, 0));
        assert_eq!(fb_pixel(&r, 1, 0), red());
    }

    // ============================================================
    // Mosaic
    // ============================================================

    // A 1x1 mosaic acts as 2x1 half-pixels: both halves show the left half-pixel.
    #[test]
    fn test_mode6_mosaic_1x1() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00AA; // BG x 0, 2, 4, 6 opaque
        }
        assert_eq!(fb_half_pixel(&render(&ppu, 0), 1, 0), (0, 0, 0));

        ppu.write(0x2106, 0x01); // MOSAIC: size 1, BG1
        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), red());
        assert_eq!(fb_pixel(&r, 1, 0), red());
    }

    // ============================================================
    // Color math
    // ============================================================

    // The fixed color is added to both half-pixels: R 16 + G 31.
    #[test]
    fn test_mode6_fixed_color_on_both_halves() {
        let mut ppu = make_ppu_mode6();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        set_color(&mut ppu, 1, 0x0010);
        ppu.write(0x2132, 0x5F); // COLDATA: green 31
        ppu.write(0x2131, 0x01); // CGADSUB: add, BG1

        assert_eq!(fb_pixel(&render(&ppu, 0), 0, 0), rgb(0x03F0));
    }

    // No main + sub math: with CGWSEL bit 1, the main screen still uses the fixed color (0),
    // not the sub screen pixel.
    #[test]
    fn test_mode6_no_subscreen_math() {
        let mut ppu = make_ppu_mode6();
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.write(0x212D, 0x10); // TS: OBJ
        setup_bg1_tiles(&mut ppu, 0x0000);
        setup_sprite_at_origin(&mut ppu, 0x00, 0, 0x03E0);
        ppu.write(0x2130, 0x02); // CGWSEL: math with the sub screen
        ppu.write(0x2131, 0x01); // CGADSUB: add, BG1

        let r = render(&ppu, 0);
        assert_eq!(fb_half_pixel(&r, 0, 0), green());
        assert_eq!(fb_half_pixel(&r, 1, 0), red());
    }

    // ============================================================
    // Layer order
    // ============================================================

    // OBJ3 > BG1.1 > OBJ2 > OBJ1 > BG1.0 > OBJ0.
    #[test]
    fn test_mode6_bg_vs_sprites() {
        let cases = [
            (0x0000, 0, red()),   // BG1.0 > OBJ0
            (0x0000, 1, green()), // OBJ1 > BG1.0
            (0x2000, 1, red()),   // BG1.1 > OBJ1
            (0x2000, 2, red()),   // BG1.1 > OBJ2
            (0x2000, 3, green()), // OBJ3 > BG1.1
        ];
        for (bg1_entry, prio, expected) in cases {
            let mut ppu = make_ppu_mode6();
            enable(&mut ppu, 0x11);
            setup_bg1_tiles(&mut ppu, bg1_entry);
            setup_sprite_at_origin(&mut ppu, 0x00, prio, 0x03E0);

            assert_eq!(
                fb_pixel(&render(&ppu, 0), 0, 0),
                expected,
                "BG1 {bg1_entry:#06X}, OBJ{prio}"
            );
        }
    }

    // ============================================================
    // Offset-per-tile
    // ============================================================

    const BG3_MAP: usize = 0x0C00;

    // BG1 with `bgmode` ($2105), on both screens: entry 0 (red) everywhere, entry 2 (blue)
    // on the whole tilemap column 4 (screen x 32-39). BG3 tilemap at 0x0C00, empty.
    fn make_ppu_opt(bgmode: u8) -> PPU {
        let mut ppu = make_ppu_mode6();
        ppu.write(0x2105, bgmode);
        enable(&mut ppu, 0x01);
        ppu.write(0x2109, 0x0C); // BG3SC: tilemap 0x0C00
        fill_tilemap(&mut ppu, BG1_MAP, 0x0000);
        for row in 0..32 {
            ppu.vram.memory[BG1_MAP + row * 32 + 4] = 0x0002;
        }
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00FF; // CHR 0 and 1: color 1
            ppu.vram.memory[BG1_CHR + 16 + row] = 0x00FF;
            ppu.vram.memory[BG1_CHR + 32 + row] = 0xFF00; // CHR 2 and 3: color 2
            ppu.vram.memory[BG1_CHR + 48 + row] = 0xFF00;
        }
        set_color(&mut ppu, 1, 0x001F);
        set_color(&mut ppu, 2, 0x7C00);
        ppu
    }

    // BG1 tilemap row 1 is entry 2 (blue).
    fn set_bg1_row1_blue(ppu: &mut PPU) {
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0002;
        }
    }

    // Row 0 holds the horizontal values, in half-pixels: 48 moves screen column 1 (x 8-15)
    // by 24 pixels, to tilemap column 4. Column 2 keeps the normal scroll.
    #[test]
    fn test_mode6_opt_horizontal() {
        let mut ppu = make_ppu_opt(0x06);
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 0, 0x2000 | 48);

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 7, 0), red());
        assert_eq!(fb_pixel(&r, 8, 0), blue());
        assert_eq!(fb_pixel(&r, 15, 0), blue());
        assert_eq!(fb_pixel(&r, 16, 0), red());
    }

    // An entry on every BG3 column still leaves column 0 of the screen alone.
    #[test]
    fn test_mode6_opt_first_column_never_changes() {
        let mut ppu = make_ppu_opt(0x06);
        for col in 0..32 {
            set_tilemap_entry(&mut ppu, BG3_MAP, col, 0, 0x2000 | 48);
        }

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 7, 0), red());
        assert_eq!(fb_pixel(&r, 8, 0), blue());
    }

    // A value of 8 half-pixels moves the column by half a tile: x 8-11 show the right half
    // of tilemap column 1 (red), x 12-15 the left half of column 2 (blue).
    #[test]
    fn test_mode6_opt_horizontal_half_tile() {
        let mut ppu = make_ppu_opt(0x06);
        for row in 0..32 {
            ppu.vram.memory[BG1_MAP + row * 32 + 2] = 0x0002;
        }
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 0, 0x2000 | 8);

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 11, 0), red());
        assert_eq!(fb_pixel(&r, 12, 0), blue());
    }

    // The value replaces bits 3-9 of 2 * HOFS: HOFS 5 keeps only its bits 0-1 (1 pixel).
    // Column 1 starts at x 3: scroll 24 + 1 shows BG x 28 (red) there, BG x 32 (blue) at x 7.
    #[test]
    fn test_mode6_opt_keeps_low_hofs_bits() {
        let mut ppu = make_ppu_opt(0x06);
        write_scroll(&mut ppu, 0x210D, 5);
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 0, 0x2000 | 48);

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 2, 0), red()); // column 0: BG x 7
        assert_eq!(fb_pixel(&r, 3, 0), red());
        assert_eq!(fb_pixel(&r, 6, 0), red());
        assert_eq!(fb_pixel(&r, 7, 0), blue());
    }

    // Row 1 holds the vertical values, they replace BG1VOFS.
    #[test]
    fn test_mode6_opt_vertical() {
        let mut ppu = make_ppu_opt(0x06);
        set_bg1_row1_blue(&mut ppu);
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 1, 0x2000 | 8);

        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), red());
        assert_eq!(fb_pixel(&r, 8, 0), blue());
    }

    // Only bit 13 (BG1) matters: an entry for BG2 (bit 14) does not move BG1.
    #[test]
    fn test_mode6_opt_bg1_bit() {
        let mut ppu = make_ppu_opt(0x06);
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 0, 0x4000 | 24);

        assert_eq!(fb_pixel(&render(&ppu, 0), 8, 0), red());
    }

    // BG3 16x16 tiles are still 8 pixels wide: the entry gives both values to column 1
    // only, column 2 reads the next entry (empty). In mode 2, it would cover both columns.
    #[test]
    fn test_mode6_opt_bg3_16x16_one_column() {
        let mut ppu = make_ppu_opt(0x46); // mode 6, BG3 16x16
        set_bg1_row1_blue(&mut ppu);
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 0, 0x2000 | 8);

        // Column 1: HOFS 8 and VOFS 8 (same entry), tilemap row 1.
        let r = render(&ppu, 0);
        assert_eq!(fb_pixel(&r, 8, 0), blue());
        assert_eq!(fb_pixel(&r, 16, 0), red());
    }

    // With interlace, the vertical value counts half-lines like VOFS:
    // scanline 1 of field 0 is BG y 2, + 6 = BG y 8 (tilemap row 1).
    #[test]
    fn test_mode6_opt_interlace_half_lines() {
        let mut ppu = make_ppu_opt(0x06);
        set_bg1_row1_blue(&mut ppu);
        ppu.write(0x2133, 0x01); // SETINI: interlace
        set_tilemap_entry(&mut ppu, BG3_MAP, 0, 1, 0x2000 | 6);

        let r = render(&ppu, 0);
        assert_eq!(fb_half_line_pixel(&r, 0, 0), red());
        assert_eq!(fb_half_line_pixel(&r, 8, 0), blue());
    }
}
