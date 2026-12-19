//! BG Mode 5 renderer: one 4bpp layer (BG1) and one 2bpp layer (BG2), in BG hires.
//!
//! The screen is 512 half-pixels wide: BG x is counted in half-pixels, so tiles are
//! always 16 half-pixels wide (8x8 tiles become 16x8, 16x16 stays 16x16).
//! The left half-pixel of each pixel shows the sub screen, the right one the main screen.
//! HOFS still counts full pixels: each step scrolls by 2 half-pixels.
//! Sprites, windows and mosaic are counted in full pixels: a 1x1 mosaic makes both half-pixels of a pixel show the left one.
//! With interlace, BG y is counted in half-lines: field 0 shows the even ones, field 1 the odd ones, and VOFS counts half-lines.
//! There is no main + sub color math: only the fixed color, added to both half-pixels.
//! BG1 uses 8 palettes of 16 colors, BG2 8 palettes of 4 colors. Color 0 is transparent.
//! BG3 is not drawn and there is no offset-per-tile in this mode.

use crate::ppu::PPU;
use crate::rendering::renderer::{BgParams, BitDepth, Layer, Priority, Renderer};
use std::ops::Range;

impl Renderer {
    /// Renders BG1-BG2 in Mode 5 on pixels `x_range` of framebuffer row `y`.
    pub fn render_scanline_mode5(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        // Mode 5 order (front to back), between the sprites (OBJ0-OBJ3 = 3, 6, 9, 12):
        //   OBJ3 > BG1.1 > OBJ2 > BG2.1 > OBJ1 > BG1.0 > OBJ0 > BG2.0 > backdrop

        // (bg_index, bpp, z_low, z_high)
        let layers = [
            (0usize, BitDepth::Four, Priority::new(5), Priority::new(11)),
            (1, BitDepth::Two, Priority::new(2), Priority::new(8)),
        ];

        for (bg, bpp, z_low, z_high) in layers {
            let to_main = ppu.regs.tm & (1 << bg) != 0;
            let to_sub = ppu.regs.ts & (1 << bg) != 0;
            if !to_main && !to_sub {
                continue;
            }

            let (w64, h64) = ppu.regs.bg_tilemap_size(bg);
            let (scroll_x, scroll_y) = ppu.regs.bg_scroll(bg);

            self.render_bg_scanline(
                ppu,
                y,
                x_range.clone(),
                &BgParams {
                    tilemap_base: ppu.regs.bg_tilemap_addr(bg),
                    tiledata_base: ppu.regs.bg_tiledata_addr(bg),
                    scroll_x,
                    scroll_y,
                    bpp,
                    palette_base: 0,
                    w64,
                    h64,
                    tile16: ppu.regs.bg_tile16(bg),
                    mosaic: ppu.regs.bg_mosaic(bg),
                    z_low,
                    z_high,
                    layer: Layer::from_bg(bg),
                    to_main,
                    to_sub,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ppu::PPU;
    use crate::rendering::renderer::Renderer;
    use crate::test_utils::{
        fb_half_line_pixel, fb_half_pixel, fb_pixel, fill_tilemap, set_color,
        setup_sprite_at_origin,
    };

    // ============================================================
    // Helpers
    // ============================================================

    // BG1: tilemap 0x0400, CHR 0x2000. BG2: tilemap 0x0800, CHR 0x3000.
    const BG1_MAP: usize = 0x0400;
    const BG1_CHR: usize = 0x2000;
    const BG2_MAP: usize = 0x0800;
    const BG2_CHR: usize = 0x3000;

    // Mode 5 PPU at full brightness, with the BG1/BG2 addresses above. No layer enabled.
    fn make_ppu_mode5() -> PPU {
        let mut ppu = PPU::new();
        ppu.write(0x2100, 0x0F);
        ppu.write(0x2105, 0x05);
        ppu.write(0x2107, 0x04); // BG1SC: tilemap 0x0400
        ppu.write(0x2108, 0x08); // BG2SC: tilemap 0x0800
        ppu.write(0x210B, 0x32); // BG12NBA: BG1 CHR 0x2000, BG2 CHR 0x3000
        ppu
    }

    // Enables the layers `mask` on both the main (TM) and sub (TS) screens.
    fn enable(ppu: &mut PPU, mask: u8) {
        ppu.write(0x212C, mask);
        ppu.write(0x212D, mask);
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

    // BG1 and BG2 with tile 0 full of color 1. BG1 palette 0 color 1 = red,
    // BG2 palette 1 color 1 (CGRAM 5) = blue.
    fn setup_bg1_bg2(ppu: &mut PPU, bg1_entry: u16, bg2_entry: u16) {
        fill_tilemap(ppu, BG1_MAP, bg1_entry);
        fill_tilemap(ppu, BG2_MAP, bg2_entry);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00FF;
            ppu.vram.memory[BG1_CHR + 16 + row] = 0x00FF; // right half of 16x8 tiles
            ppu.vram.memory[BG2_CHR + row] = 0x00FF;
            ppu.vram.memory[BG2_CHR + 8 + row] = 0x00FF;
        }
        set_color(ppu, 1, 0x001F);
        set_color(ppu, 5, 0x7C00);
    }

    fn red() -> (u8, u8, u8) {
        Renderer::apply_brightness(0x001F, 15)
    }

    fn blue() -> (u8, u8, u8) {
        Renderer::apply_brightness(0x7C00, 15)
    }

    fn green() -> (u8, u8, u8) {
        Renderer::apply_brightness(0x03E0, 15)
    }

    fn render(ppu: &PPU) -> Renderer {
        render_row(ppu, 0)
    }

    fn render_row(ppu: &PPU, y: usize) -> Renderer {
        let mut r = Renderer::new();
        r.render_scanline(ppu, y);
        r
    }

    // ============================================================
    // Layers
    // ============================================================

    // BG1 is 4bpp: palette 1, color 1 reads CGRAM 1 * 16 + 1 = 17.
    #[test]
    fn test_mode5_bg1_is_4bpp() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        fill_tilemap(&mut ppu, BG1_MAP, 0x0400); // tile 0, palette 1
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = 0x00FF;
            ppu.vram.memory[BG1_CHR + 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 17, 0x001F);

        assert_eq!(fb_pixel(&render(&ppu), 0, 0), red());
    }

    // BG2 is 2bpp: palette 1, color 1 reads CGRAM 1 * 4 + 1 = 5.
    #[test]
    fn test_mode5_bg2_is_2bpp() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x02);
        setup_bg1_bg2(&mut ppu, 0x0000, 0x0400);

        assert_eq!(fb_pixel(&render(&ppu), 0, 0), blue());
    }

    // BG3 is not drawn: enabling it draws nothing.
    #[test]
    fn test_mode5_has_no_bg3() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x04);
        ppu.write(0x2109, 0x0C); // BG3SC: tilemap 0x0C00 (all tile 0)
        for row in 0..8 {
            ppu.vram.memory[row] = 0x00FF; // BG3 CHR 0x0000: tile 0 opaque
        }
        set_color(&mut ppu, 1, 0x001F);

        assert_eq!(fb_pixel(&render(&ppu), 0, 0), (0, 0, 0));
    }

    // No offset-per-tile: BG3 entries do not move BG1.
    #[test]
    fn test_mode5_no_offset_per_tile() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.write(0x2109, 0x0C); // BG3SC: tilemap 0x0C00
        fill_tilemap(&mut ppu, 0x0C00, 0x2000 | 8); // horizontal value 8 for BG1

        assert_eq!(fb_pixel(&render(&ppu), 8, 0), red());
    }

    // ============================================================
    // Half-pixels
    // ============================================================

    // BG x counts half-pixels: the left half-pixel shows BG x = 2x, the right one 2x + 1.
    // Row 1 of tile 0 (scanline 1, framebuffer row 0) alternates color 1 and transparent.
    #[test]
    fn test_mode5_bg_half_pixels() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.vram.memory[BG1_CHR + 1] = 0x00AA; // BG x 0, 2, 4, 6 opaque

        let r = render(&ppu);
        assert_eq!(fb_half_pixel(&r, 0, 0), red());
        assert_eq!(fb_half_pixel(&r, 1, 0), (0, 0, 0));
        assert_eq!(fb_half_pixel(&r, 2, 0), red());
        assert_eq!(fb_half_pixel(&r, 3, 0), (0, 0, 0));
    }

    // A write in the middle of a line only changes the pixels after it, on both half-pixels
    // and both half-lines.
    #[test]
    fn test_mode5_mid_line_write() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_bg2(&mut ppu, 0x0000, 0x0000);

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
    fn test_mode5_sub_left_main_right() {
        let cases = [
            (0x01, 0x00, (0, 0, 0), red()),
            (0x00, 0x01, red(), (0, 0, 0)),
        ];
        for (tm, ts, left, right) in cases {
            let mut ppu = make_ppu_mode5();
            ppu.write(0x212C, tm);
            ppu.write(0x212D, ts);
            setup_bg1_tiles(&mut ppu, 0x0000);

            let r = render(&ppu);
            assert_eq!(fb_half_pixel(&r, 0, 0), left, "TM {tm:#04X} TS {ts:#04X}");
            assert_eq!(fb_half_pixel(&r, 1, 0), right, "TM {tm:#04X} TS {ts:#04X}");
        }
    }

    // In hires, the sub screen backdrop is CGRAM 0, not the fixed color.
    #[test]
    fn test_mode5_sub_backdrop_is_cgram0() {
        let mut ppu = make_ppu_mode5();
        set_color(&mut ppu, 0, 0x03E0);
        ppu.write(0x2132, 0x3F); // COLDATA: red 31 (would be visible if used)

        let r = render(&ppu);
        assert_eq!(fb_half_pixel(&r, 0, 0), green());
        assert_eq!(fb_half_pixel(&r, 1, 0), green());
    }

    // ============================================================
    // Tiles
    // ============================================================

    // 8x8 tiles are 16x8: CHR tile 0 on half-pixels 0-7 (screen x 0-3),
    // CHR tile 1 on half-pixels 8-15 (screen x 4-7), then the next tilemap entry.
    #[test]
    fn test_mode5_tile_16x8() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.vram.memory[BG1_MAP + 1] = 0x0001; // entry 1: CHR 1 then CHR 2 (empty)

        let r = render(&ppu);
        assert_eq!(fb_pixel(&r, 3, 0), red());
        assert_eq!(fb_pixel(&r, 4, 0), blue());
        assert_eq!(fb_pixel(&r, 8, 0), blue());
        assert_eq!(fb_pixel(&r, 12, 0), (0, 0, 0));
    }

    // 16x8 tiles are 8 rows tall: line 8 reads the second tilemap row.
    #[test]
    fn test_mode5_tile_16x8_height() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0001;
        }

        // Framebuffer row 7 is scanline 8.
        assert_eq!(fb_pixel(&render_row(&ppu, 6), 0, 6), red());
        assert_eq!(fb_pixel(&render_row(&ppu, 7), 0, 7), blue());
    }

    // 16x16 tiles keep their size: rows 8-15 read CHR tile + 16.
    #[test]
    fn test_mode5_tile_16x16() {
        let mut ppu = make_ppu_mode5();
        ppu.write(0x2105, 0x15); // mode 5, BG1 16x16
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + 16 * 16 + row] = 0xFF00; // CHR 16: color 2
        }

        // Scanline 8 is row 8 of the tile.
        assert_eq!(fb_pixel(&render_row(&ppu, 6), 0, 6), red());
        assert_eq!(fb_pixel(&render_row(&ppu, 7), 0, 7), blue());
    }

    // Horizontal flip mirrors the 16 half-pixels: CHR tile 1 comes first.
    #[test]
    fn test_mode5_flip_x() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x4000); // tile 0, flip X

        let r = render(&ppu);
        assert_eq!(fb_pixel(&r, 0, 0), blue());
        assert_eq!(fb_pixel(&r, 4, 0), red());
    }

    // ============================================================
    // Scroll
    // ============================================================

    // HOFS counts full pixels: HOFS 2 scrolls by 4 half-pixels, HOFS 4 by a whole CHR tile.
    #[test]
    fn test_mode5_hofs_full_pixels() {
        for (hofs, x0, x2) in [(2u8, red(), blue()), (4, blue(), blue())] {
            let mut ppu = make_ppu_mode5();
            enable(&mut ppu, 0x01);
            setup_bg1_tiles(&mut ppu, 0x0000);
            ppu.write(0x210D, hofs);
            ppu.write(0x210D, 0x00);

            let r = render(&ppu);
            assert_eq!(fb_pixel(&r, 0, 0), x0, "HOFS {hofs}");
            assert_eq!(fb_pixel(&r, 2, 0), x2, "HOFS {hofs}");
        }
    }

    // A 32-tile map is 512 half-pixels wide: HOFS 256 wraps back to tile 0.
    #[test]
    fn test_mode5_hofs_wraps_map() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.vram.memory[BG1_MAP + 16] = 0x0001; // tile column 16: screen x 128
        ppu.write(0x210D, 0x00);
        ppu.write(0x210D, 0x01); // HOFS 256

        let r = render(&ppu);
        assert_eq!(fb_pixel(&r, 0, 0), red());
        assert_eq!(fb_pixel(&r, 128, 0), blue());
    }

    // ============================================================
    // Interlace
    // ============================================================

    // BG1 with 16x8 tiles: tilemap row 0 is tile 0 (red), row 1 is tile 1 (blue).
    // Interlace (SETINI bit 0) on, field `field`: framebuffer row y is drawn on half-line
    // 2y in field 0, 2y + 1 in field 1.
    fn make_ppu_interlace(field: bool) -> PPU {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0001;
        }
        ppu.write(0x2133, 0x01); // SETINI: interlace
        ppu.frame = field as u64;
        ppu
    }

    // BG y counts half-lines: scanline 4 reads BG y 8 (tilemap row 1), not 4.
    #[test]
    fn test_mode5_interlace_doubles_lines() {
        let mut ppu = make_ppu_interlace(false);
        assert_eq!(fb_half_line_pixel(&render_row(&ppu, 3), 0, 6), blue());

        ppu.write(0x2133, 0x00); // no interlace: BG y 4
        assert_eq!(fb_pixel(&render_row(&ppu, 3), 0, 3), red());
    }

    // Field 0 shows the even half-lines, field 1 the odd ones: scanline 1 reads BG y 2 or 3.
    #[test]
    fn test_mode5_interlace_field() {
        for field in [false, true] {
            let mut ppu = make_ppu_interlace(field);
            ppu.vram.memory[BG1_CHR + 2] = 0x0000; // BG y 2 transparent

            let expected = if field { red() } else { (0, 0, 0) };
            let r = render(&ppu);
            assert_eq!(
                fb_half_line_pixel(&r, 0, field as usize),
                expected,
                "field {field}"
            );
        }
    }

    // VOFS counts half-lines: VOFS 6 moves scanline 1 (BG y 2) to BG y 8, tilemap row 1.
    #[test]
    fn test_mode5_interlace_vofs_half_lines() {
        let mut ppu = make_ppu_interlace(false);
        ppu.write(0x210E, 0x06);
        ppu.write(0x210E, 0x00);

        assert_eq!(fb_half_line_pixel(&render(&ppu), 0, 0), blue());
    }

    // A 32x32 map of 16x8 tiles is 256 half-lines tall: scanline 128 (BG y 256) wraps to row 0.
    #[test]
    fn test_mode5_interlace_map_wraps() {
        let mut ppu = make_ppu_interlace(false);
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 31 * 32 + col] = 0x0001; // last row: blue
        }

        // Scanline 127 reads BG y 254 (last row), scanline 128 reads BG y 0.
        assert_eq!(fb_half_line_pixel(&render_row(&ppu, 126), 0, 252), blue());
        assert_eq!(fb_half_line_pixel(&render_row(&ppu, 127), 0, 254), red());
    }

    // Interlace does not change BG y outside BG hires.
    #[test]
    fn test_interlace_no_effect_outside_hires() {
        let mut ppu = make_ppu_interlace(false);
        ppu.write(0x2105, 0x01); // mode 1: BG1 4bpp, 8x8 tiles
        for col in 0..32 {
            ppu.vram.memory[BG1_MAP + 32 + col] = 0x0000; // row 1: tile 0 too
        }

        // Scanline 4: BG y 4, still tile 0 row 4.
        ppu.vram.memory[BG1_CHR + 4] = 0x0000;
        assert_eq!(fb_half_line_pixel(&render_row(&ppu, 3), 0, 6), (0, 0, 0));
    }

    // ============================================================
    // Sprites and windows
    // ============================================================

    // A sprite pixel covers both half-pixels when it is on both screens,
    // only the right one when it is only on the main screen.
    #[test]
    fn test_mode5_sprite_full_pixel() {
        for (ts, left) in [(0x10, green()), (0x00, (0, 0, 0))] {
            let mut ppu = make_ppu_mode5();
            ppu.write(0x212C, 0x10);
            ppu.write(0x212D, ts);
            setup_sprite_at_origin(&mut ppu, 0x00, 0, 0x03E0);

            let r = render(&ppu);
            assert_eq!(fb_half_pixel(&r, 0, 0), left, "TS {ts:#04X}");
            assert_eq!(fb_half_pixel(&r, 1, 0), green(), "TS {ts:#04X}");
        }
    }

    // Window positions count full pixels: window 1 on x = 0 hides both half-pixels of x 0.
    #[test]
    fn test_mode5_window_full_pixel() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.write(0x2123, 0x02); // W12SEL: BG1 window 1
        ppu.write(0x2126, 0x00); // WH0: left 0
        ppu.write(0x2127, 0x00); // WH1: right 0
        ppu.write(0x212E, 0x01); // TMW: BG1
        ppu.write(0x212F, 0x01); // TSW: BG1

        let r = render(&ppu);
        assert_eq!(fb_pixel(&r, 0, 0), (0, 0, 0));
        assert_eq!(fb_pixel(&r, 1, 0), red());
    }

    // ============================================================
    // Mosaic
    // ============================================================

    // BG1 with every row of tile 0 set to `pattern` (plane 0), mosaic `mosaic` ($2106).
    fn make_ppu_mosaic(pattern: u16, mosaic: u8) -> PPU {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        for row in 0..8 {
            ppu.vram.memory[BG1_CHR + row] = pattern;
        }
        ppu.write(0x2106, mosaic);
        ppu
    }

    // A 1x1 mosaic acts as 2x1 half-pixels: both halves show the left half-pixel.
    #[test]
    fn test_mode5_mosaic_1x1() {
        // BG x 0, 2, 4, 6 opaque: without mosaic the right half-pixels are transparent.
        let r = render(&make_ppu_mosaic(0x00AA, 0x00));
        assert_eq!(fb_half_pixel(&r, 1, 0), (0, 0, 0));

        let r = render(&make_ppu_mosaic(0x00AA, 0x01));
        assert_eq!(fb_pixel(&r, 0, 0), red());
        assert_eq!(fb_pixel(&r, 1, 0), red());
    }

    // Mosaic blocks count full pixels: a 2x2 block is 4 half-pixels wide,
    // all showing BG x 0 (2 half-pixels per BG step).
    #[test]
    fn test_mode5_mosaic_block_full_pixels() {
        // Only BG x 0 and 1 opaque.
        let r = render(&make_ppu_mosaic(0x00C0, 0x11));
        assert_eq!(fb_pixel(&r, 0, 0), red());
        assert_eq!(fb_pixel(&r, 1, 0), red());
        assert_eq!(fb_pixel(&r, 2, 0), (0, 0, 0));
    }

    // ============================================================
    // Color math
    // ============================================================

    fn rgb(color: u16) -> (u8, u8, u8) {
        Renderer::apply_brightness(color, 15)
    }

    // The fixed color is added to both half-pixels: R 16 + G 31.
    #[test]
    fn test_mode5_fixed_color_on_both_halves() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        set_color(&mut ppu, 1, 0x0010);
        ppu.write(0x2132, 0x5F); // COLDATA: green 31
        ppu.write(0x2131, 0x01); // CGADSUB: add, BG1

        assert_eq!(fb_pixel(&render(&ppu), 0, 0), rgb(0x03F0));
    }

    // Half math applies with the fixed color: (16 + 14) / 2 = 15.
    #[test]
    fn test_mode5_fixed_color_half() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        set_color(&mut ppu, 1, 0x0010);
        ppu.write(0x2132, 0x2E); // COLDATA: red 14
        ppu.write(0x2131, 0x41); // CGADSUB: add, half, BG1

        assert_eq!(fb_pixel(&render(&ppu), 0, 0), rgb(0x000F));
    }

    // No main + sub math: with CGWSEL bit 1, the main screen still uses the fixed color (0), not the sub screen pixel.
    #[test]
    fn test_mode5_no_subscreen_math() {
        let mut ppu = make_ppu_mode5();
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.write(0x212D, 0x02); // TS: BG2
        setup_bg1_bg2(&mut ppu, 0x0000, 0x0400);
        ppu.write(0x2130, 0x02); // CGWSEL: math with the sub screen
        ppu.write(0x2131, 0x03); // CGADSUB: add, BG1 and BG2

        let r = render(&ppu);
        assert_eq!(fb_half_pixel(&r, 0, 0), blue());
        assert_eq!(fb_half_pixel(&r, 1, 0), red());
    }

    // Each half-pixel follows the CGADSUB bit of its own layer.
    #[test]
    fn test_mode5_math_per_half_layer() {
        let mut ppu = make_ppu_mode5();
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.write(0x212D, 0x02); // TS: BG2
        setup_bg1_bg2(&mut ppu, 0x0000, 0x0400);
        ppu.write(0x2132, 0x5F); // COLDATA: green 31
        ppu.write(0x2131, 0x02); // CGADSUB: add, BG2 only

        let r = render(&ppu);
        assert_eq!(fb_half_pixel(&r, 0, 0), rgb(0x7FE0));
        assert_eq!(fb_half_pixel(&r, 1, 0), red());
    }

    // The color window clips the main screen to black, not the sub screen.
    #[test]
    fn test_mode5_clip_main_only() {
        let mut ppu = make_ppu_mode5();
        enable(&mut ppu, 0x01);
        setup_bg1_tiles(&mut ppu, 0x0000);
        ppu.write(0x2130, 0xC0); // CGWSEL: clip main to black everywhere

        let r = render(&ppu);
        assert_eq!(fb_half_pixel(&r, 0, 0), red());
        assert_eq!(fb_half_pixel(&r, 1, 0), (0, 0, 0));
    }

    // ============================================================
    // Layer order
    // ============================================================

    // OBJ3 > BG1.1 > OBJ2 > BG2.1 > OBJ1 > BG1.0 > OBJ0 > BG2.0.
    #[test]
    fn test_mode5_bg_vs_sprites() {
        let cases = [
            (0x11, 0x0000, 0x0000, 0, red()),   // BG1.0 > OBJ0
            (0x11, 0x0000, 0x0000, 1, green()), // OBJ1 > BG1.0
            (0x11, 0x2000, 0x0000, 2, red()),   // BG1.1 > OBJ2
            (0x11, 0x2000, 0x0000, 3, green()), // OBJ3 > BG1.1
            (0x12, 0x0000, 0x0400, 0, green()), // OBJ0 > BG2.0
            (0x12, 0x0000, 0x2400, 1, blue()),  // BG2.1 > OBJ1
            (0x12, 0x0000, 0x2400, 2, green()), // OBJ2 > BG2.1
        ];
        for (layers, bg1_entry, bg2_entry, prio, expected) in cases {
            let mut ppu = make_ppu_mode5();
            enable(&mut ppu, layers);
            setup_bg1_bg2(&mut ppu, bg1_entry, bg2_entry);
            setup_sprite_at_origin(&mut ppu, 0x00, prio, 0x03E0);

            assert_eq!(
                fb_pixel(&render(&ppu), 0, 0),
                expected,
                "layers {layers:#04X}, BG1 {bg1_entry:#06X}, BG2 {bg2_entry:#06X}, OBJ{prio}"
            );
        }
    }

    // A high priority BG2 tile is in front of a low priority BG1 tile (BG2.1 > BG1.0).
    #[test]
    fn test_mode5_bg2_high_over_bg1_low() {
        for (bg2_entry, expected) in [(0x0400, red()), (0x2400, blue())] {
            let mut ppu = make_ppu_mode5();
            enable(&mut ppu, 0x03);
            setup_bg1_bg2(&mut ppu, 0x0000, bg2_entry);

            assert_eq!(
                fb_pixel(&render(&ppu), 0, 0),
                expected,
                "BG2 {bg2_entry:#06X}"
            );
        }
    }
}
