//! Scanline renderer: composes the PPU layers into an RGB888 framebuffer.
//!
//! Each scanline starts with the backdrop color (CGRAM entry 0), then the BG mode
//! renderer and the sprites draw on top through a per-column z-buffer.
//! Force blank outputs black and INIDISP brightness is applied to every pixel.
//! The framebuffer is 512 half-pixels wide: outside hires, both halves of a pixel are the same.
//! In hires, the left half-pixel shows the sub screen and the right one the main screen.
//! It is 448 half-lines tall: without interlace, both half-lines of a line are the same.
//! With interlace, field 0 draws the even half-lines and field 1 the odd ones, the other half-lines keep the previous field.
//! It is double-buffered: the PPU writes to the back buffer,
//! the GUI reads the front one.

use crate::constants::*;
use crate::ppu::PPU;
use crate::vram::RawVRAM;
use std::ops::Range;

/// Raw byte array of the framebuffer in RGB888
pub type RawFramebuffer = [u8; FRAMEBUFFER_WIDTH * FRAMEBUFFER_HEIGHT * 3];

// ============================================================
// Z-order (priority) scale. Higher = closer to the front.
// A pixel is only overwritten when the incoming z is >= the z stored
// for that column. Every (layer, priority) pair gets a unique value, so
// draw order between layers is irrelevant.
//
// Sprites use the same values in every BG mode (OBJ0-OBJ3 = 3, 6, 9, 12).
// Each BG mode places its layers in the gaps between them.
// ============================================================

/// Z-order of a pixel, from back to front: a higher value is drawn in front.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Priority(u8);

impl Priority {
    /// Backdrop, always behind everything.
    pub const BACKDROP: Priority = Priority(0);

    /// Creates a z-order value. BG modes use it to place their layers between the sprites.
    pub const fn new(z: u8) -> Priority {
        Priority(z)
    }

    /// Returns the z-order of sprites with priority `prio` (0-3): 3, 6, 9 or 12 in every BG mode.
    pub const fn obj(prio: u8) -> Priority {
        Priority(3 + 3 * (prio & 0x03))
    }
}

/// Bit depth of a BG layer's tiles. Drives tile size in VRAM and palette shift.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BitDepth {
    /// 2 bits per pixel (4 colors per palette).
    Two,
    /// 4 bits per pixel (16 colors per palette).
    Four,
    /// 8 bits per pixel (256 colors, no palette).
    Eight,
}

impl BitDepth {
    // Pairs of bitplanes in a tile: 2bpp = 1, 4bpp = 2, 8bpp = 4.
    fn plane_pairs(self) -> usize {
        match self {
            BitDepth::Two => 1,
            BitDepth::Four => 2,
            BitDepth::Eight => 4,
        }
    }

    // Words per tile in VRAM: 8 words per pair of bitplanes (2bpp = 8, 4bpp = 16, 8bpp = 32).
    fn tile_words(self) -> usize {
        self.plane_pairs() * 8
    }

    // CGRAM offset of tilemap palette `palette_num`: 2bpp = 4 colors per palette, 4bpp = 16.
    // 8bpp tiles use all 256 colors: the palette bits are ignored.
    fn palette_offset(self, palette_num: u8) -> u8 {
        match self {
            BitDepth::Two => palette_num << 2,
            BitDepth::Four => palette_num << 4,
            BitDepth::Eight => 0,
        }
    }
}

/// Identity of the layer that produced a pixel. Needed by color math, which
/// enables/disables per layer (CGADSUB) and treats OBJ specially.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Layer {
    /// Backdrop color.
    Backdrop,
    /// Background layer 1.
    Bg1,
    /// Background layer 2.
    Bg2,
    /// Background layer 3.
    Bg3,
    /// Background layer 4.
    Bg4,
    /// Sprites.
    Obj,
}

impl Layer {
    /// Returns the layer of BG index `bg` (0 = BG1 .. 3 = BG4).
    pub fn from_bg(bg: usize) -> Layer {
        match bg {
            0 => Layer::Bg1,
            1 => Layer::Bg2,
            2 => Layer::Bg3,
            _ => Layer::Bg4,
        }
    }

    // BG index of a BG layer (BG1=0..BG4=3).
    fn bg_index(self) -> usize {
        match self {
            Layer::Bg1 => 0,
            Layer::Bg2 => 1,
            Layer::Bg3 => 2,
            Layer::Bg4 => 3,
            Layer::Obj | Layer::Backdrop => unreachable!("not a BG layer"),
        }
    }

    // CGADSUB layer-enable bit index (BG1=0..BG4=3, OBJ=4, backdrop=5)
    fn math_bit(self) -> u8 {
        match self {
            Layer::Bg1 => 0,
            Layer::Bg2 => 1,
            Layer::Bg3 => 2,
            Layer::Bg4 => 3,
            Layer::Obj => 4,
            Layer::Backdrop => 5,
        }
    }
}

/// One composited pixel of a screen (main or sub), before color math.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct LinePixel {
    /// BGR555 color.
    pub color: u16,
    /// Z-order of the pixel.
    pub z: Priority,
    /// Layer that produced the pixel.
    pub layer: Layer,
    /// True if color math applies to this OBJ pixel (sprite palettes 4-7 only).
    pub obj_math: bool,
}

impl LinePixel {
    const BACKDROP: LinePixel = LinePixel {
        color: 0,
        z: Priority::BACKDROP,
        layer: Layer::Backdrop,
        obj_math: false,
    };
}

/// Parameters for rendering one BG layer on one scanline.
pub struct BgParams {
    /// Tilemap word address in VRAM.
    pub tilemap_base: u16,
    /// CHR data word address in VRAM.
    pub tiledata_base: u16,
    /// Horizontal scroll.
    pub scroll_x: usize,
    /// Vertical scroll.
    pub scroll_y: usize,
    /// Tile bit depth.
    pub bpp: BitDepth,
    /// CGRAM color offset (mode 0 per-layer block); 0 otherwise.
    pub palette_base: u8,
    /// Tilemap is 64 tiles wide.
    pub w64: bool,
    /// Tilemap is 64 tiles tall.
    pub h64: bool,
    /// Tiles are 16x16 (2x2 CHR tiles) instead of 8x8.
    pub tile16: bool,
    /// Mosaic is enabled for this BG (MOSAIC bits 0-3).
    pub mosaic: bool,
    /// Z-order of low priority tiles.
    pub z_low: Priority,
    /// Z-order of high priority tiles.
    pub z_high: Priority,
    /// Layer identity, for color math.
    pub layer: Layer,
    /// Enabled on the main screen (TM).
    pub to_main: bool,
    /// Enabled on the sub screen (TS).
    pub to_sub: bool,
}

/// Double-buffered framebuffer and per-scanline rendering state.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Renderer {
    /// Back buffer, the PPU writes here.
    #[serde(with = "common::serde_arrays::boxed_array")]
    pub framebuffer: Box<RawFramebuffer>,
    /// Front buffer, the GUI reads here.
    #[serde(with = "common::serde_arrays::boxed_array")]
    pub presented: Box<RawFramebuffer>,

    // Per-column top pixel of each screen for the scanline being rendered.
    #[serde(skip, default = "Renderer::blank_line")]
    main_line: Box<[LinePixel; SCREEN_WIDTH]>,
    #[serde(skip, default = "Renderer::blank_line")]
    sub_line: Box<[LinePixel; SCREEN_WIDTH]>,

    // Sprite pixel of each column for the scanline being rendered.
    // Saved, like the 2 fields below: a state saved mid-line finishes its line correctly.
    #[serde(with = "common::serde_arrays::boxed_array")]
    pub(crate) obj_line: Box<[Option<LinePixel>; SCREEN_WIDTH]>,

    // Pixels 0..rendered_x of the current line are already drawn.
    rendered_x: usize,

    // Fine scroll (low 3 bits of HOFS) of BG1-BG4, read at the start of the line.
    fine_hofs: [usize; 4],
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    /// Creates a renderer with black buffers.
    pub fn new() -> Self {
        Self {
            framebuffer: Self::black_framebuffer(),
            presented: Self::black_framebuffer(),
            main_line: Self::blank_line(),
            sub_line: Self::blank_line(),
            obj_line: Box::new([None; SCREEN_WIDTH]),
            rendered_x: 0,
            fine_hofs: [0; 4],
        }
    }

    // Allocated on the heap through a Vec: on the stack, the arrays are too big for some systems.
    fn black_framebuffer() -> Box<RawFramebuffer> {
        vec![0; size_of::<RawFramebuffer>()]
            .into_boxed_slice()
            .try_into()
            .expect("the vec has the size of a framebuffer")
    }

    /// A scanline buffer filled with backdrop pixels.
    fn blank_line() -> Box<[LinePixel; SCREEN_WIDTH]> {
        Box::new([LinePixel::BACKDROP; SCREEN_WIDTH])
    }

    /// Swaps the back and front buffers, making the last rendered frame visible.
    pub fn swap_buffers(&mut self) {
        std::mem::swap(&mut self.framebuffer, &mut self.presented);
        self.framebuffer.copy_from_slice(&self.presented[..]);
    }

    /// Returns the front buffer (last complete frame).
    pub fn presented(&self) -> &RawFramebuffer {
        &self.presented
    }

    /// Renders the whole framebuffer row `y`.
    pub fn render_scanline(&mut self, ppu: &PPU, y: usize) {
        self.start_line(ppu, y);
        self.render_until(ppu, y, SCREEN_WIDTH);
    }

    /// Starts framebuffer row `y`: builds the OBJ line and reads the fine scroll of each BG.
    pub fn start_line(&mut self, ppu: &PPU, y: usize) {
        self.build_obj_line(ppu, y);
        self.fine_hofs = std::array::from_fn(|bg| ppu.regs.bg_scroll(bg).0 & 7);
        self.rendered_x = 0;
    }

    /// Draws row `y` up to pixel `x_end` (not included), with the current registers.
    pub fn render_until(&mut self, ppu: &PPU, y: usize, x_end: usize) {
        let x_end = x_end.min(SCREEN_WIDTH);
        if x_end > self.rendered_x {
            self.render_pixels(ppu, y, self.rendered_x..x_end);
            self.rendered_x = x_end;
        }
    }

    /// Renders pixels `x_range` of framebuffer row `y`: backdrop, BG layers, then sprites.
    pub fn render_pixels(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        // Force blank: output black
        if ppu.force_blank() {
            self.render_full_black(ppu, y, x_range);
            return;
        }

        // Main backdrop = CGRAM[0]; sub backdrop = fixed colour (COLDATA).
        let main_bd = LinePixel {
            color: ppu.cgram.read(0),
            ..LinePixel::BACKDROP
        };
        let sub_bd = LinePixel {
            color: if ppu.regs.bg_hires() {
                main_bd.color
            } else {
                ppu.regs.coldata
            },
            ..LinePixel::BACKDROP
        };
        self.main_line[x_range.clone()].fill(main_bd);
        self.sub_line[x_range.clone()].fill(sub_bd);

        // Background layers -> deposit into main_line / sub_line
        match ppu.regs.bg_mode() {
            0 => self.render_scanline_mode0(ppu, y, x_range.clone()),
            1 => self.render_scanline_mode1(ppu, y, x_range.clone()),
            2 => self.render_scanline_mode2(ppu, y, x_range.clone()),
            3 => self.render_scanline_mode3(ppu, y, x_range.clone()),
            4 => self.render_scanline_mode4(ppu, y, x_range.clone()),
            5 => self.render_scanline_mode5(ppu, y, x_range.clone()),
            7 => self.render_scanline_mode7(ppu, y, x_range.clone()),
            _ => self.render_scanline_mode1(ppu, y, x_range.clone()),
        }

        // Sprites deposit into main_line / sub_line too (gated on TM/TS bit 4).
        self.render_sprites(ppu, x_range.clone());

        // Final pass: main + sub -> color math -> brightness -> framebuffer.
        self.composite_line(ppu, y, x_range);
    }

    /// Render one BG layer on pixels `x_range` of one scanline into the main and/or sub screen.
    pub fn render_bg_scanline(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>, p: &BgParams) {
        // In BG hires, BG x is counted in half-pixels and tiles are always 16 half-pixels
        // wide: 8x8 tiles become 16x8 (2 CHR tiles side by side).
        let hires = ppu.regs.bg_hires();
        let tile_w = if p.tile16 || hires { 16 } else { 8 };
        let tile_h = if p.tile16 { 16 } else { 8 };
        let map_w = (if p.w64 { 64 } else { 32 }) * tile_w;
        let map_h = (if p.h64 { 64 } else { 32 }) * tile_h;

        // y is the framebuffer row (scanline - 1); BG rows are fetched with the scanline number.
        // Vertical mosaic: every line of a block reads the first line of the block.
        let mut line = y as isize + 1;
        if p.mosaic {
            line -= ppu.mosaic_voffset() as isize;
        }

        // Interlace in BG hires: BG y is counted in half-lines, field 0 shows the even ones
        // and field 1 the odd ones. VOFS counts half-lines too, so it is not doubled.
        if hires && ppu.interlace() {
            line = line * 2 + ppu.field() as isize;
        }

        // Horizontal mosaic: blocks start at screen x = 0, whatever the scroll.
        let block = if p.mosaic {
            ppu.regs.mosaic_size() as usize
        } else {
            1
        };

        let bg = p.layer.bg_index();

        // The fine scroll comes from the start of the line.
        let hofs = (p.scroll_x & !7) | self.fine_hofs[bg];

        // Offset-per-tile: in modes 2 and 4, BG3 changes the scroll of BG1 and BG2 for each column.
        let opt = matches!(ppu.regs.bg_mode(), 2 | 4) && bg < 2;

        for x in x_range {
            // Every pixel of a block shows the first pixel of the block.
            let src_x = x - x % block;
            let (scroll_x, scroll_y) = if opt {
                Self::opt_scroll(ppu, bg, (hofs, p.scroll_y), src_x)
            } else {
                (hofs, p.scroll_y)
            };
            let py = (line + scroll_y as isize).rem_euclid(map_h as isize) as usize;

            if hires {
                // The left half-pixel goes to the sub screen, the right one to the main screen.
                // HOFS counts full pixels: each step scrolls by 2 half-pixels.
                // Mosaic counts full pixels: both half-pixels show the first half-pixel of the block.
                for (half, screens) in [(0, (false, p.to_sub)), (1, (p.to_main, false))] {
                    if !(screens.0 || screens.1) {
                        continue;
                    }
                    let half = if p.mosaic { 0 } else { half };
                    let px = (2 * (src_x + scroll_x) + half) & (map_w - 1);
                    if let Some(pixel) = Self::bg_pixel(ppu, p, (tile_w, tile_h), px, py) {
                        self.deposit_bg(ppu, bg, x, pixel, screens);
                    }
                }
            } else {
                let px = (src_x + scroll_x) & (map_w - 1);
                if let Some(pixel) = Self::bg_pixel(ppu, p, (tile_w, tile_h), px, py) {
                    self.deposit_bg(ppu, bg, x, pixel, (p.to_main, p.to_sub));
                }
            }
        }
    }

    // Pixel of the BG at map pixel (px, py), or None if it is transparent.
    // Tiles are `tile_w` x `tile_h` pixels: 8 or 16 wide (16 = 2 CHR tiles), 8 or 16 tall.
    fn bg_pixel(
        ppu: &PPU,
        p: &BgParams,
        (tile_w, tile_h): (usize, usize),
        px: usize,
        py: usize,
    ) -> Option<LinePixel> {
        let entry = Self::tilemap_entry(
            ppu,
            p.tilemap_base,
            (p.w64, p.h64),
            (tile_w, tile_h),
            px,
            py,
        );
        let tile_index = entry & 0x03FF; // bits 9:0
        let palette_num = ((entry >> 10) & 0x07) as u8; // bits 12:10
        let priority = (entry & 0x2000) != 0; // bit 13
        let flip_x = (entry & 0x4000) != 0; // bit 14
        let flip_y = (entry & 0x8000) != 0; // bit 15

        // Flips mirror the whole tile (8x8, 16x8 or 16x16).
        let fine_x = px % tile_w;
        let fine_y = py % tile_h;
        let fx = if flip_x { tile_w - 1 - fine_x } else { fine_x };
        let fy = if flip_y { tile_h - 1 - fine_y } else { fine_y };

        // Big tiles are made of CHR tiles: +1 for the right half, +16 for the bottom half.
        let chr_tile = (tile_index as usize + (fx >> 3) + ((fy >> 3) << 4)) & 0x03FF;
        let tile_word_base = p.tiledata_base as usize + chr_tile * p.bpp.tile_words();
        let color_index =
            Self::decode_tile_pixel(&ppu.vram.memory, tile_word_base, p.bpp, fx & 7, fy & 7);

        // Transparent pixel -> do nothing
        if color_index == 0 {
            return None;
        }

        // Direct color (CGWSEL bit 0): 8bpp layers skip CGRAM, the index is the color.
        let color = if p.bpp == BitDepth::Eight && ppu.regs.direct_color() {
            Self::direct_color(color_index, palette_num)
        } else {
            let palette_entry = p.palette_base + p.bpp.palette_offset(palette_num) + color_index;
            ppu.cgram.read(palette_entry)
        };

        Some(LinePixel {
            color,
            z: if priority { p.z_high } else { p.z_low },
            layer: p.layer,
            obj_math: false,
        })
    }

    // Tilemap entry at map pixel (px, py). Maps bigger than 32x32 tiles are made of
    // 0x400-word screens. The address wraps within VRAM (32K words).
    fn tilemap_entry(
        ppu: &PPU,
        tilemap_base: u16,
        (w64, h64): (bool, bool),
        (tile_w, tile_h): (usize, usize),
        px: usize,
        py: usize,
    ) -> u16 {
        let tile_col = (px / tile_w) % if w64 { 64 } else { 32 };
        let tile_row = (py / tile_h) % if h64 { 64 } else { 32 };
        let screens_wide = if w64 { 2 } else { 1 };
        let screen = (tile_row >> 5) * screens_wide + (tile_col >> 5);
        let addr =
            (tilemap_base as usize + screen * 0x400 + (tile_row & 0x1F) * 32 + (tile_col & 0x1F))
                & 0x7FFF;
        ppu.vram.memory[addr]
    }

    // Offset-per-tile: the (horizontal, vertical) scroll of BG `bg` at screen x `x`.
    // Columns follow the fine scroll of the BG. Column 0 keeps the normal scroll,
    // column n reads the BG3 entries of column n - 1: one row for the horizontal value,
    // the next row for the vertical one. Bit 13 enables an entry for BG1, bit 14 for BG2.
    // Mode 4 reads only one row: bit 15 says if the entry is vertical (1) or horizontal (0).
    fn opt_scroll(ppu: &PPU, bg: usize, (hofs, vofs): (usize, usize), x: usize) -> (usize, usize) {
        let col = (x + (hofs & 7)) >> 3;
        if col == 0 {
            return (hofs, vofs);
        }

        // BG3 scroll picks the column and row of the entries; its low 3 bits are ignored.
        let (bg3_hofs, bg3_vofs) = ppu.regs.bg_scroll(2);
        let bx = (bg3_hofs & !7) + (col - 1) * 8;
        let by = bg3_vofs & !7;

        let base = ppu.regs.bg_tilemap_addr(2);
        let size = ppu.regs.bg_tilemap_size(2);
        let tile_px = if ppu.regs.bg_tile16(2) { 16 } else { 8 };
        let first = Self::tilemap_entry(ppu, base, size, (tile_px, tile_px), bx, by) as usize;
        let (h_entry, v_entry) = if ppu.regs.bg_mode() == 4 {
            if first & 0x8000 != 0 {
                (0, first)
            } else {
                (first, 0)
            }
        } else {
            let second =
                Self::tilemap_entry(ppu, base, size, (tile_px, tile_px), bx, by + 8) as usize;
            (first, second)
        };

        let enable = 0x2000 << bg;
        // The horizontal value keeps the fine scroll (low 3 bits) of the BG.
        let h = if h_entry & enable != 0 {
            (h_entry & 0x03F8) | (hofs & 7)
        } else {
            hofs
        };
        let v = if v_entry & enable != 0 {
            v_entry & 0x03FF
        } else {
            vofs
        };
        (h, v)
    }

    /// Returns the color index of pixel (`x`, `y`) in the tile at `tile_word_base`.
    /// Every 8 words hold 2 bitplanes: 1 pair in 2bpp, 2 in 4bpp, 4 in 8bpp.
    pub(crate) fn decode_tile_pixel(
        vram: &RawVRAM,
        tile_word_base: usize,
        bpp: BitDepth,
        x: usize,
        y: usize,
    ) -> u8 {
        let bit = 7 - x;
        let mut index = 0;
        for pair in 0..bpp.plane_pairs() {
            let [lo, hi] = vram[(tile_word_base + y + pair * 8) & 0x7FFF].to_le_bytes();
            index |= ((lo >> bit) & 1) << (pair * 2);
            index |= ((hi >> bit) & 1) << (pair * 2 + 1);
        }
        index
    }

    /// Deposits a pixel of BG `bg` on the screens it is enabled on (`to_main`, `to_sub`).
    /// Windows hide it on the screens selected by TMW (main) and TSW (sub).
    pub(super) fn deposit_bg(
        &mut self,
        ppu: &PPU,
        bg: usize,
        x: usize,
        pixel: LinePixel,
        (to_main, to_sub): (bool, bool),
    ) {
        let win_main = ppu.regs.tmw & (1 << bg) != 0;
        let win_sub = ppu.regs.tsw & (1 << bg) != 0;
        let masked = (win_main || win_sub) && ppu.regs.bg_window_masked(bg, x);
        if to_main && !(win_main && masked) {
            Self::deposit(&mut self.main_line, x, pixel);
        }
        if to_sub && !(win_sub && masked) {
            Self::deposit(&mut self.sub_line, x, pixel);
        }
    }

    /// Deposit an OBJ pixel. Called by the sprite renderer.
    /// `obj_math` must be true if the sprite uses palette 4-7.
    pub fn deposit_main(
        &mut self,
        x: usize,
        color: u16,
        prio: Priority,
        layer: Layer,
        obj_math: bool,
    ) {
        Self::deposit(
            &mut self.main_line,
            x,
            LinePixel {
                color,
                z: prio,
                layer,
                obj_math,
            },
        );
    }

    /// Deposits an OBJ pixel on the sub screen. `obj_math` must be true if the sprite uses palette 4-7.
    pub fn deposit_sub(
        &mut self,
        x: usize,
        color: u16,
        prio: Priority,
        layer: Layer,
        obj_math: bool,
    ) {
        Self::deposit(
            &mut self.sub_line,
            x,
            LinePixel {
                color,
                z: prio,
                layer,
                obj_math,
            },
        );
    }

    fn deposit(line: &mut [LinePixel; SCREEN_WIDTH], x: usize, px: LinePixel) {
        if px.z >= line[x].z {
            line[x] = px;
        }
    }

    /// Combine main + sub on pixels `x_range`, apply color math and brightness.
    fn composite_line(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        let cgwsel = ppu.regs.cgwsel;
        let cgadsub = ppu.regs.cgadsub;

        let subtract = cgadsub & 0x80 != 0;
        let half = cgadsub & 0x40 != 0;
        let use_subscreen = cgwsel & 0x02 != 0; // CGWSEL bit1 (A)
        let fixed = ppu.regs.coldata;
        let brightness = ppu.brightness() as u16;

        let clip_mode = (cgwsel >> 6) & 0x03; // 0=never 1=outside 2=inside 3=always
        let math_region = (cgwsel >> 4) & 0x03; // 0=always 1=inside 2=outside 3=never

        // Same table for both settings: true = keep the color / allow math.
        let region = |mode: u8, inside: bool| match mode {
            0 => true,
            1 => inside,
            2 => !inside,
            _ => false,
        };

        let hires = ppu.regs.bg_hires();
        let row = Self::half_line(ppu, y);

        for x in x_range.clone() {
            let main = self.main_line[x];
            let inside = ppu.regs.in_color_window(x);

            // Clip the main screen to black, before color math.
            let keep_main = region(clip_mode, inside);
            let main_color = if keep_main { main.color } else { 0 };

            // Is color math active on this pixel?
            let region_ok = region(math_region, inside);

            // Hires: the sub screen on the left half-pixel, the main screen on the right one.
            // No main + sub math here: only the fixed color, on both half-pixels.
            // The color window only clips the main screen to black.
            if hires {
                let sub = self.sub_line[x];
                let left = if region_ok && Self::math_enabled(cgadsub, sub) {
                    Self::color_math(sub.color, fixed, subtract, half)
                } else {
                    sub.color
                };
                let right = if region_ok && Self::math_enabled(cgadsub, main) {
                    Self::color_math(main_color, fixed, subtract, half && keep_main)
                } else {
                    main_color
                };

                let (r, g, b) = Self::apply_brightness(left, brightness);
                self.set_pixel(2 * x, row, r, g, b);
                let (r, g, b) = Self::apply_brightness(right, brightness);
                self.set_pixel(2 * x + 1, row, r, g, b);
                continue;
            }

            let out = if region_ok && Self::math_enabled(cgadsub, main) {
                let sub_transparent = use_subscreen && self.sub_line[x].layer == Layer::Backdrop;
                let sub = if use_subscreen && !sub_transparent {
                    self.sub_line[x].color
                } else {
                    fixed
                };
                let half = half && keep_main && !sub_transparent;
                Self::color_math(main_color, sub, subtract, half)
            } else {
                main_color
            };

            let (r, g, b) = Self::apply_brightness(out, brightness);
            self.set_pixel(2 * x, row, r, g, b);
            self.set_pixel(2 * x + 1, row, r, g, b);
        }

        self.finish_line(ppu, y, x_range);
    }

    // Half-line where framebuffer row `y` is drawn. With interlace, field 0 draws the even half-lines and field 1 the odd ones, which puts field 1 half a line lower.
    fn half_line(ppu: &PPU, y: usize) -> usize {
        2 * y + (ppu.interlace() && ppu.field()) as usize
    }

    // Without interlace, copies pixels `x_range` of the first half-line of row `y` to the second one.
    // With interlace, the other half-line keeps the previous field.
    fn finish_line(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        if !ppu.interlace() {
            let len = FRAMEBUFFER_WIDTH * 3;
            let row = 2 * y * len;
            // A pixel is 2 half-pixels of 3 bytes.
            let (start, end) = (row + x_range.start * 6, row + x_range.end * 6);
            self.framebuffer.copy_within(start..end, start + len);
        }
    }

    // True if CGADSUB enables color math on the layer of `px`.
    // Sprites also need palettes 4-7.
    fn math_enabled(cgadsub: u8, px: LinePixel) -> bool {
        match px.layer {
            Layer::Obj => (cgadsub & 0x10 != 0) && px.obj_math,
            l => cgadsub & (1 << l.math_bit()) != 0,
        }
    }

    /// Converts an 8bpp color index to BGR555 in direct color mode.
    /// Index BBGGGRRR and tilemap palette bits bgr give R = RRRr0, G = GGGg0, B = BBb00.
    pub fn direct_color(index: u8, palette_num: u8) -> u16 {
        let index = index as u16;
        let pal = palette_num as u16;
        let r = ((index & 0x07) << 2) | ((pal & 0x01) << 1);
        let g = (((index >> 3) & 0x07) << 2) | (pal & 0x02);
        let b = (((index >> 6) & 0x03) << 3) | (pal & 0x04);
        r | (g << 5) | (b << 10)
    }

    /// Per-channel BGR555 add/subtract with optional halving.
    fn color_math(main: u16, sub: u16, subtract: bool, half: bool) -> u16 {
        let (mr, mg, mb) = (main & 0x1F, (main >> 5) & 0x1F, (main >> 10) & 0x1F);
        let (sr, sg, sb) = (sub & 0x1F, (sub >> 5) & 0x1F, (sub >> 10) & 0x1F);

        let (mut r, mut g, mut b) = if subtract {
            (
                mr.saturating_sub(sr),
                mg.saturating_sub(sg),
                mb.saturating_sub(sb),
            )
        } else {
            ((mr + sr).min(31), (mg + sg).min(31), (mb + sb).min(31))
        };

        if half {
            r >>= 1;
            g >>= 1;
            b >>= 1;
        }

        r | (g << 5) | (b << 10)
    }

    /// Converts a BGR555 color to RGB888, scaled by `brightness` (0-15).
    /// Brightness 0 outputs black; otherwise each channel is scaled by (brightness + 1) / 16.
    pub fn apply_brightness(color: u16, brightness: u16) -> (u8, u8, u8) {
        if brightness == 0 {
            return (0, 0, 0);
        }

        let mut r = color & 0x1F;
        let mut g = (color >> 5) & 0x1F;
        let mut b = (color >> 10) & 0x1F;

        r = (r * (brightness + 1)) >> 4;
        g = (g * (brightness + 1)) >> 4;
        b = (b * (brightness + 1)) >> 4;

        let r8 = ((r << 3) | (r >> 2)) as u8;
        let g8 = ((g << 3) | (g >> 2)) as u8;
        let b8 = ((b << 3) | (b >> 2)) as u8;

        (r8, g8, b8)
    }

    /// Writes an RGB half-pixel to the back buffer at column `x` (0-511) and half-line `y`
    /// (0-447), ignoring the z-buffer.
    pub fn set_pixel(&mut self, x: usize, y: usize, r: u8, g: u8, b: u8) {
        let index = (y * FRAMEBUFFER_WIDTH + x) * 3;
        self.framebuffer[index] = r;
        self.framebuffer[index + 1] = g;
        self.framebuffer[index + 2] = b;
    }

    fn render_full_black(&mut self, ppu: &PPU, y: usize, x_range: Range<usize>) {
        let row = Self::half_line(ppu, y);
        for x in 2 * x_range.start..2 * x_range.end {
            self.set_pixel(x, row, 0, 0, 0);
        }
        self.finish_line(ppu, y, x_range);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ppu::PPU;
    use crate::test_utils::{fb_dot, fb_half_pixel, fb_pixel, fill_tilemap, set_color};

    // Mode 1 z-order of low priority BG1 and BG2 tiles.
    const BG1_LOW: Priority = Priority::new(8);
    const BG2_LOW: Priority = Priority::new(7);

    // ============================================================
    // Helpers
    // ============================================================

    fn make_ppu_with_mode(mode: u8, force_blank: bool, brightness: u8) -> PPU {
        let mut ppu = PPU::new();
        // INIDISP: bit7 = force blank, bits[3:0] = brightness
        let inidisp = if force_blank {
            0x80 | (brightness & 0x0F)
        } else {
            brightness & 0x0F
        };
        ppu.write(0x2100, inidisp);
        ppu.write(0x2105, mode & 0x07);
        ppu
    }

    fn make_renderer() -> Renderer {
        Renderer::new()
    }

    // Mode 1 PPU, full brightness, no force blank.
    fn make_ppu() -> PPU {
        let mut ppu = PPU::new();
        ppu.write(0x2100, 0x0F);
        ppu.write(0x2105, 0x01);
        ppu
    }

    // BG1 (mode 1, 4bpp): tilemap word 0x0000, CHR word 0x1000, palette 0
    // entry 1 = `color`. Renders `color` on every pixel of the layer.
    fn setup_bg1_uniform(ppu: &mut PPU, color: u16) {
        ppu.write(0x2107, 0x00); // BG1SC tilemap 0x0000, 32x32
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba); // BG1 CHR nibble 1 -> word 0x1000
        for row in 0..8 {
            ppu.vram.memory[0x1000 + row] = 0x00FF; // plane 0 -> color index 1
        }
        set_color(ppu, 0x01, color);
    }

    // BG2 (mode 1, 4bpp): tilemap word 0x0800, CHR word 0x2000, palette 1
    // entry 1 = `color`.
    fn setup_bg2_uniform(ppu: &mut PPU, color: u16) {
        ppu.write(0x2108, 0x08); // BG2SC tilemap word 0x0800
        let nba = (ppu.regs.bg12nba & 0x0F) | (0x02 << 4);
        ppu.write(0x210B, nba); // BG2 CHR nibble 2 -> word 0x2000
        fill_tilemap(ppu, 0x0800, 0x0400); // tile 0, palette 1
        for row in 0..8 {
            ppu.vram.memory[0x2000 + row] = 0x00FF;
        }
        set_color(ppu, 0x11, color); // palette 1 entry 1
    }

    // BG3 (mode 1, 2bpp): tilemap word 0x0C00, CHR word 0x3000, palette 2,
    // priority bit set on every tile. entry = `color`.
    fn setup_bg3_high_prio(ppu: &mut PPU, color: u16) {
        ppu.write(0x2109, 0x0C); // BG3SC tilemap word 0x0C00
        ppu.write(0x210C, 0x03); // BG34NBA: BG3 CHR nibble 3 -> word 0x3000
        fill_tilemap(ppu, 0x0C00, 0x2800); // tile 0, palette 2, priority bit
        for row in 0..8 {
            ppu.vram.memory[0x3000 + row] = 0x00FF; // 2bpp plane 0 -> index 1
        }
        set_color(ppu, 9, color); // palette 2 entry 1 (2*4 + 1)
    }

    // ============================================================
    // Renderer::new
    // ============================================================

    /// A freshly created Renderer must have a zeroed framebuffer.
    #[test]
    fn test_new_initial_state() {
        let renderer = Renderer::new();
        assert!(renderer.framebuffer.iter().all(|&b| b == 0));
    }

    // Works on a 64 KB stack: the framebuffers are not built on the stack.
    #[test]
    fn test_new_does_not_use_the_stack() {
        let renderer = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(Renderer::new)
            .unwrap()
            .join()
            .unwrap();
        assert!(renderer.presented.iter().all(|&b| b == 0));
    }

    // ============================================================
    // set_pixel
    // ============================================================

    /// set_pixel must write R, G, B at the correct framebuffer offset.
    #[test]
    fn test_set_pixel_writes_correct_offset() {
        let mut renderer = Renderer::new();
        renderer.set_pixel(0, 0, 0xFF, 0x80, 0x00);
        assert_eq!(renderer.framebuffer[0], 0xFF);
        assert_eq!(renderer.framebuffer[1], 0x80);
        assert_eq!(renderer.framebuffer[2], 0x00);
    }

    /// set_pixel at (1, 0) must write at byte offset 3.
    #[test]
    fn test_set_pixel_x1_y0_offset() {
        let mut renderer = Renderer::new();
        renderer.set_pixel(1, 0, 0x11, 0x22, 0x33);
        assert_eq!(renderer.framebuffer[3], 0x11);
        assert_eq!(renderer.framebuffer[4], 0x22);
        assert_eq!(renderer.framebuffer[5], 0x33);
    }

    /// set_pixel at (0, 1) must write at byte offset FRAMEBUFFER_WIDTH * 3.
    #[test]
    fn test_set_pixel_x0_y1_offset() {
        let mut renderer = Renderer::new();
        renderer.set_pixel(0, 1, 0xAA, 0xBB, 0xCC);
        let idx = FRAMEBUFFER_WIDTH * 3;
        assert_eq!(renderer.framebuffer[idx], 0xAA);
        assert_eq!(renderer.framebuffer[idx + 1], 0xBB);
        assert_eq!(renderer.framebuffer[idx + 2], 0xCC);
    }

    /// set_pixel must not corrupt adjacent pixels.
    #[test]
    fn test_set_pixel_does_not_corrupt_neighbours() {
        let mut renderer = Renderer::new();
        renderer.set_pixel(5, 3, 0xFF, 0xFF, 0xFF);
        // pixel at (4, 3) and (6, 3) must stay black
        let left = (3 * FRAMEBUFFER_WIDTH + 4) * 3;
        let right = (3 * FRAMEBUFFER_WIDTH + 6) * 3;
        assert_eq!(renderer.framebuffer[left], 0);
        assert_eq!(renderer.framebuffer[right], 0);
    }

    // ============================================================
    // decode_tile_pixel
    // ============================================================

    fn empty_vram() -> Box<RawVRAM> {
        Box::new([0; _])
    }

    // Each plane gives one bit of the index: plane p is in word (p / 2) * 8,
    // low byte for even planes, high byte for odd planes.
    #[test]
    fn test_decode_tile_planes() {
        for (bpp, planes) in [
            (BitDepth::Two, 2),
            (BitDepth::Four, 4),
            (BitDepth::Eight, 8),
        ] {
            for plane in 0..planes {
                let mut vram = empty_vram();
                vram[(plane / 2) * 8] = if plane % 2 == 0 { 0x0080 } else { 0x8000 };
                assert_eq!(
                    Renderer::decode_tile_pixel(&vram, 0, bpp, 0, 0),
                    1 << plane,
                    "{planes} planes, plane {plane}"
                );
                assert_eq!(Renderer::decode_tile_pixel(&vram, 0, bpp, 1, 0), 0);
            }
        }
    }

    // All planes set on row 3 gives the last color: 3, 15 or 255. Row 2 stays empty.
    #[test]
    fn test_decode_tile_full_index_and_row() {
        let mut vram = empty_vram();
        for pair in 0..4 {
            vram[3 + pair * 8] = 0xFFFF;
        }
        for (bpp, max) in [
            (BitDepth::Two, 3),
            (BitDepth::Four, 15),
            (BitDepth::Eight, 255),
        ] {
            assert_eq!(Renderer::decode_tile_pixel(&vram, 0, bpp, 5, 3), max);
            assert_eq!(Renderer::decode_tile_pixel(&vram, 0, bpp, 5, 2), 0);
        }
    }

    // Bit 7 is x = 0, bit 0 is x = 7.
    #[test]
    fn test_decode_tile_bit_order() {
        let mut vram = empty_vram();
        vram[0] = 0x0001;
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 0, BitDepth::Four, 7, 0),
            1
        );
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 0, BitDepth::Four, 6, 0),
            0
        );
    }

    // A tile only reads its own planes: 2bpp ignores words 8-15, 4bpp reads them.
    #[test]
    fn test_decode_tile_reads_only_its_planes() {
        let mut vram = empty_vram();
        vram[8] = 0xFFFF;
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 0, BitDepth::Two, 0, 0),
            0
        );
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 0, BitDepth::Four, 0, 0),
            12
        );
    }

    // tile_word_base moves the whole tile in VRAM.
    #[test]
    fn test_decode_tile_base() {
        let mut vram = empty_vram();
        vram[64] = 0x00FF;
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 64, BitDepth::Four, 0, 0),
            1
        );
        assert_eq!(
            Renderer::decode_tile_pixel(&vram, 0, BitDepth::Four, 0, 0),
            0
        );
    }

    // ============================================================
    // apply_brightness
    // ============================================================

    /// At brightness 0, every colour must map to black.
    #[test]
    fn test_apply_brightness_zero_is_black() {
        assert_eq!(Renderer::apply_brightness(0x7FFF, 0), (0, 0, 0));
        assert_eq!(Renderer::apply_brightness(0x001F, 0), (0, 0, 0));
    }

    /// At full brightness (15), white must map to (255, 255, 255).
    #[test]
    fn test_apply_brightness_full_white() {
        let (r, g, b) = Renderer::apply_brightness(0x7FFF, 15);
        // 31 * 16 >> 4 = 31; expanded: (31<<3)|(31>>2) = 248|7 = 255
        assert_eq!(r, 255);
        assert_eq!(g, 255);
        assert_eq!(b, 255);
    }

    /// At full brightness, black (0x0000) must map to (0, 0, 0).
    #[test]
    fn test_apply_brightness_full_black_color() {
        let (r, g, b) = Renderer::apply_brightness(0x0000, 15);
        assert_eq!(r, 0);
        assert_eq!(g, 0);
        assert_eq!(b, 0);
    }

    /// apply_brightness must extract R from bits[4:0], G from bits[9:5], B from bits[14:10].
    #[test]
    fn test_apply_brightness_channel_extraction() {
        // Pure red in BGR555: bits[4:0]=31, rest=0 -> 0x001F
        let (r, g, b) = Renderer::apply_brightness(0x001F, 15);
        assert_eq!(r, 255);
        assert_eq!(g, 0);
        assert_eq!(b, 0);

        // Pure green: bits[9:5]=31 -> 0x03E0
        let (r, g, b) = Renderer::apply_brightness(0x03E0, 15);
        assert_eq!(r, 0);
        assert_eq!(g, 255);
        assert_eq!(b, 0);

        // Pure blue: bits[14:10]=31 -> 0x7C00
        let (r, g, b) = Renderer::apply_brightness(0x7C00, 15);
        assert_eq!(r, 0);
        assert_eq!(g, 0);
        assert_eq!(b, 255);
    }

    /// apply_brightness must produce monotonically brighter output on all channels as brightness increases.
    #[test]
    fn test_apply_brightness_mid_brightness_monotone() {
        let mut prev_r = 0u8;
        let mut prev_g = 0u8;
        let mut prev_b = 0u8;
        for brightness in 0u16..=15 {
            let (r, g, b) = Renderer::apply_brightness(0x7FFF, brightness);
            assert!(r >= prev_r, "R not monotone at brightness {}", brightness);
            assert!(g >= prev_g, "G not monotone at brightness {}", brightness);
            assert!(b >= prev_b, "B not monotone at brightness {}", brightness);
            prev_r = r;
            prev_g = g;
            prev_b = b;
        }
    }

    // ============================================================
    // render_scanline - force blank
    // ============================================================

    /// When force blank is active, render_scanline must output a fully black scanline.
    #[test]
    fn test_render_scanline_force_blank_outputs_black() {
        let mut renderer = Renderer::new();
        // Pre-fill with non-black to detect overwrite
        for b in renderer.framebuffer.iter_mut() {
            *b = 0xFF;
        }
        let ppu = make_ppu_with_mode(1, true, 15);
        renderer.render_scanline(&ppu, 0);
        for x in 0..FRAMEBUFFER_WIDTH {
            let idx = x * 3;
            assert_eq!(renderer.framebuffer[idx], 0, "R not black at x={}", x);
            assert_eq!(renderer.framebuffer[idx + 1], 0, "G not black at x={}", x);
            assert_eq!(renderer.framebuffer[idx + 2], 0, "B not black at x={}", x);
        }
    }

    /// Force blank must only black out the requested scanline, not the entire framebuffer.
    #[test]
    fn test_render_scanline_force_blank_only_affects_target_scanline() {
        let mut renderer = Renderer::new();
        for b in renderer.framebuffer.iter_mut() {
            *b = 0xFF;
        }
        let ppu = make_ppu_with_mode(1, true, 15);
        renderer.render_scanline(&ppu, 1); // blank scanline 1, scanline 0 must be untouched
        assert_eq!(renderer.framebuffer[0], 0xFF);
    }

    // ============================================================
    // Half-pixels
    // ============================================================

    // Outside hires, a pixel fills its 2 half-pixels: columns 2x and 2x + 1.
    #[test]
    fn test_pixel_fills_both_halves() {
        let mut r = Renderer::new();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x001F);
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.vram.memory[0x1001] = 0x0080; // row 1 (scanline 1): only x = 0 is opaque
        r.render_scanline(&ppu, 0);

        let red = Renderer::apply_brightness(0x001F, 15);
        assert_eq!(fb_half_pixel(&r, 0, 0), red);
        assert_eq!(fb_half_pixel(&r, 1, 0), red);
        assert_eq!(fb_half_pixel(&r, 2, 0), (0, 0, 0));
        assert_eq!(fb_half_pixel(&r, 3, 0), (0, 0, 0));
    }

    // ============================================================
    // Half-lines and interlace
    // ============================================================

    // Without interlace, a line fills its 2 half-lines: 2y and 2y + 1.
    #[test]
    fn test_line_fills_both_half_lines() {
        let mut r = Renderer::new();
        let mut ppu = make_ppu();
        set_color(&mut ppu, 0, 0x001F); // red backdrop
        r.render_scanline(&ppu, 3);

        let red = Renderer::apply_brightness(0x001F, 15);
        assert_eq!(fb_dot(&r, 0, 6), red);
        assert_eq!(fb_dot(&r, 0, 7), red);
        assert_eq!(fb_dot(&r, 0, 8), (0, 0, 0));
    }

    // With interlace, field 0 draws only the even half-line and field 1 only the odd one.
    // The other half-line is left as it was.
    #[test]
    fn test_interlace_draws_one_half_line() {
        let red = Renderer::apply_brightness(0x001F, 15);
        for (field, drawn, kept) in [(false, 6, 7), (true, 7, 6)] {
            let mut r = Renderer::new();
            r.framebuffer.fill(0xFF);
            let mut ppu = make_ppu();
            set_color(&mut ppu, 0, 0x001F);
            ppu.write(0x2133, 0x01); // SETINI: interlace
            ppu.frame = field as u64;
            r.render_scanline(&ppu, 3);

            assert_eq!(fb_dot(&r, 0, drawn), red, "field {field}");
            assert_eq!(fb_dot(&r, 0, kept), (0xFF, 0xFF, 0xFF), "field {field}");
        }
    }

    // Force blank with interlace only blanks the half-line of the current field.
    #[test]
    fn test_interlace_force_blank_one_half_line() {
        let mut r = Renderer::new();
        r.framebuffer.fill(0xFF);
        let mut ppu = make_ppu_with_mode(1, true, 15);
        ppu.write(0x2133, 0x01); // SETINI: interlace
        ppu.frame = 1;
        r.render_scanline(&ppu, 0);

        assert_eq!(fb_dot(&r, 0, 0), (0xFF, 0xFF, 0xFF));
        assert_eq!(fb_dot(&r, 0, 1), (0, 0, 0));
    }

    // After a swap, the back buffer starts as a copy of the presented frame.
    #[test]
    fn test_swap_copies_presented_frame() {
        let mut r = Renderer::new();
        r.framebuffer.fill(0x42);
        r.swap_buffers();

        assert!(r.presented.iter().all(|&b| b == 0x42));
        assert!(r.framebuffer.iter().all(|&b| b == 0x42));
    }

    // Two interlaced frames are woven: field 0 on the even half-lines, field 1 on the odd ones.
    #[test]
    fn test_interlace_fields_weave() {
        let mut r = Renderer::new();
        let mut ppu = make_ppu();
        ppu.write(0x2133, 0x01); // SETINI: interlace

        set_color(&mut ppu, 0, 0x001F); // field 0: red
        r.render_scanline(&ppu, 0);
        r.swap_buffers();

        ppu.frame = 1;
        set_color(&mut ppu, 0, 0x7C00); // field 1: blue
        r.render_scanline(&ppu, 0);
        r.swap_buffers();

        let at = |row: usize| {
            let i = row * FRAMEBUFFER_WIDTH * 3;
            (r.presented[i], r.presented[i + 1], r.presented[i + 2])
        };
        assert_eq!(at(0), Renderer::apply_brightness(0x001F, 15));
        assert_eq!(at(1), Renderer::apply_brightness(0x7C00, 15));
    }

    // ============================================================
    // INIDISP brightness
    // ============================================================

    /// INIDISP brightness must apply on the very first scanline, with no fade.
    #[test]
    fn test_brightness_applies_immediately() {
        let mut r = Renderer::new();
        let mut ppu = make_ppu_with_mode(1, false, 7);
        set_color(&mut ppu, 0, 0x7FFF); // white backdrop
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x7FFF, 7));
    }

    /// INIDISP brightness 0 (without force blank) must render black.
    #[test]
    fn test_brightness_zero_renders_black() {
        let mut r = Renderer::new();
        let mut ppu = make_ppu_with_mode(1, false, 0);
        set_color(&mut ppu, 0, 0x7FFF); // white backdrop
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), (0, 0, 0));
    }

    // ============================================================
    // color_math (pure)
    // ============================================================

    #[test]
    fn test_color_math_add() {
        assert_eq!(Renderer::color_math(0x0001, 0x0002, false, false), 0x0003);
    }

    #[test]
    fn test_color_math_add_saturates() {
        // 31 + 31 clamps to 31
        assert_eq!(Renderer::color_math(0x001F, 0x001F, false, false), 0x001F);
    }

    #[test]
    fn test_color_math_subtract() {
        assert_eq!(Renderer::color_math(0x0005, 0x0002, true, false), 0x0003);
    }

    #[test]
    fn test_color_math_subtract_clamps_to_zero() {
        assert_eq!(Renderer::color_math(0x0002, 0x0005, true, false), 0x0000);
    }

    #[test]
    fn test_color_math_half_add() {
        // (8 + 4) / 2 = 6
        assert_eq!(Renderer::color_math(0x0008, 0x0004, false, true), 0x0006);
    }

    #[test]
    fn test_color_math_half_subtract() {
        // (12 - 4) / 2 = 4
        assert_eq!(Renderer::color_math(0x000C, 0x0004, true, true), 0x0004);
    }

    #[test]
    fn test_color_math_channels_independent() {
        let main = 1 | (2 << 5) | (3 << 10);
        let sub = 4 | (5 << 5) | (6 << 10);
        let expected = 5 | (7 << 5) | (9 << 10);
        assert_eq!(Renderer::color_math(main, sub, false, false), expected);
    }

    // ============================================================
    // direct_color (pure)
    // ============================================================

    // RRR, GGG and BB fill the top bits of each channel.
    #[test]
    fn test_direct_color_index_bits() {
        assert_eq!(Renderer::direct_color(0x07, 0), 28); // R = 11100
        assert_eq!(Renderer::direct_color(0x38, 0), 28 << 5); // G = 11100
        assert_eq!(Renderer::direct_color(0xC0, 0), 24 << 10); // B = 11000
    }

    // Palette bits 0, 1, 2 give the next bit of R, G and B.
    #[test]
    fn test_direct_color_palette_bits() {
        assert_eq!(Renderer::direct_color(0, 0x01), 2); // R = 00010
        assert_eq!(Renderer::direct_color(0, 0x02), 2 << 5); // G = 00010
        assert_eq!(Renderer::direct_color(0, 0x04), 4 << 10); // B = 00100
    }

    // The lowest bit of each channel is always 0: the brightest color is R = G = 30, B = 28.
    #[test]
    fn test_direct_color_max() {
        assert_eq!(
            Renderer::direct_color(0xFF, 0x07),
            30 | (30 << 5) | (28 << 10)
        );
    }

    // ============================================================
    // deposit / z-order
    // ============================================================

    #[test]
    fn test_deposit_higher_z_wins() {
        let mut r = Renderer::new();
        r.deposit_main(0, 0x0001, BG2_LOW, Layer::Bg2, false);
        r.deposit_main(0, 0x0002, BG1_LOW, Layer::Bg1, false); // higher z
        assert_eq!(r.main_line[0].color, 0x0002);
        assert!(r.main_line[0].layer == Layer::Bg1);
    }

    #[test]
    fn test_deposit_lower_z_ignored() {
        let mut r = Renderer::new();
        r.deposit_main(0, 0x0002, BG1_LOW, Layer::Bg1, false);
        r.deposit_main(0, 0x0001, BG2_LOW, Layer::Bg2, false); // lower z
        assert_eq!(r.main_line[0].color, 0x0002);
        assert!(r.main_line[0].layer == Layer::Bg1);
    }

    // ============================================================
    // Compositing / color math integration (via composite_line)
    // ============================================================

    // Deposit one BG1 main pixel, run color math against the fixed colour, and
    // return the framebuffer pixel at x=0.
    fn composite_bg1_with_fixed(main: u16, coldata_write: u8, cgadsub: u8) -> (u8, u8, u8) {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2132, coldata_write); // fixed colour
        ppu.write(0x2130, 0x00); // CGWSEL bit1=0 -> fixed colour operand
        ppu.write(0x2131, cgadsub);
        r.deposit_main(0, main, BG1_LOW, Layer::Bg1, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        fb_pixel(&r, 0, 0)
    }

    #[test]
    fn test_composite_add() {
        // main R=8, fixed R=4, BG1 math + add -> R=12
        let got = composite_bg1_with_fixed(0x0008, 0x24, 0x01);
        assert_eq!(got, Renderer::apply_brightness(0x000C, 15));
    }

    #[test]
    fn test_composite_subtract() {
        // main R=12, fixed R=4, BG1 math + subtract -> R=8
        let got = composite_bg1_with_fixed(0x000C, 0x24, 0x81);
        assert_eq!(got, Renderer::apply_brightness(0x0008, 15));
    }

    #[test]
    fn test_composite_half() {
        // main R=8, fixed R=4, BG1 math + half add -> (8 + 4) / 2 = 6, also against the fixed color
        let got = composite_bg1_with_fixed(0x0008, 0x24, 0x41);
        assert_eq!(got, Renderer::apply_brightness(0x0006, 15));
    }

    #[test]
    fn test_composite_math_disabled_when_layer_bit_clear() {
        // CGADSUB=0 -> BG1 not enabled for math -> main colour passes through
        let got = composite_bg1_with_fixed(0x0008, 0x24, 0x00);
        assert_eq!(got, Renderer::apply_brightness(0x0008, 15));
    }

    #[test]
    fn test_composite_add_saturates() {
        // main R=31, fixed R=31, add -> clamps to 31
        let got = composite_bg1_with_fixed(0x001F, 0x3F, 0x01);
        assert_eq!(got, Renderer::apply_brightness(0x001F, 15));
    }

    #[test]
    fn test_composite_clip_to_black() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2130, 0xC0); // CGWSEL bits7-6 = 11 -> clip main to black always
        ppu.write(0x2131, 0x00); // no math
        r.deposit_main(0, 0x7FFF, BG1_LOW, Layer::Bg1, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), (0, 0, 0));
    }

    #[test]
    fn test_composite_obj_math_requires_high_palette() {
        let mut ppu = make_ppu();
        ppu.write(0x2132, 0x24); // fixed R=4
        ppu.write(0x2130, 0x00); // fixed operand
        ppu.write(0x2131, 0x10); // CGADSUB: OBJ math enable, add

        // Palette 0-3 sprite (obj_math=false): no math, main passes through.
        let mut r = make_renderer();
        r.deposit_main(0, 0x0008, Priority::obj(2), Layer::Obj, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x0008, 15));

        // Palette 4-7 sprite (obj_math=true): math applies -> R=12.
        let mut r = make_renderer();
        r.deposit_main(0, 0x0008, Priority::obj(2), Layer::Obj, true);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x000C, 15));
    }

    #[test]
    fn test_composite_fixed_vs_subscreen_operand() {
        // main R=8 (BG1), sub pixel R=2 (BG2), fixed colour R=4.
        // CGWSEL bit1=1 -> operand is sub (R=2) -> R=10.
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2132, 0x24); // fixed R=4
        ppu.write(0x2130, 0x02); // use subscreen
        ppu.write(0x2131, 0x01); // BG1 math, add
        r.deposit_main(0, 0x0008, BG1_LOW, Layer::Bg1, false);
        r.deposit_sub(0, 0x0002, BG2_LOW, Layer::Bg2, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x000A, 15));

        // CGWSEL bit1=0 -> operand is fixed colour (R=4) -> R=12.
        let mut r = make_renderer();
        ppu.write(0x2130, 0x00);
        r.deposit_main(0, 0x0008, BG1_LOW, Layer::Bg1, false);
        r.deposit_sub(0, 0x0002, BG2_LOW, Layer::Bg2, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x000C, 15));
    }

    #[test]
    fn test_sub_backdrop_is_fixed_colour() {
        // No layers. main backdrop = CGRAM[0] (R=8), sub backdrop = COLDATA (R=4).
        // Backdrop math enabled, use subscreen -> operand = sub backdrop = COLDATA.
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        set_color(&mut ppu, 0, 0x0008); // main backdrop R=8
        ppu.write(0x2132, 0x24); // COLDATA R=4
        ppu.write(0x2130, 0x02); // use subscreen
        ppu.write(0x2131, 0x20); // CGADSUB backdrop math enable, add
        ppu.write(0x212C, 0x00);
        ppu.write(0x212D, 0x00);
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x000C, 15));
    }

    // Subscreen operand + half: divided by 2 against a sub layer, not against a transparent sub.
    #[test]
    fn test_composite_half_skipped_on_transparent_sub() {
        let mut ppu = make_ppu();
        ppu.write(0x2132, 0x24); // fixed R=4
        ppu.write(0x2130, 0x02); // use subscreen
        ppu.write(0x2131, 0x41); // BG1 math, half add

        // Sub layer R=4 -> (8 + 4) / 2 = 6
        let mut r = make_renderer();
        r.deposit_main(0, 0x0008, BG1_LOW, Layer::Bg1, false);
        r.deposit_sub(0, 0x0004, BG2_LOW, Layer::Bg2, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x0006, 15));

        // Transparent sub -> fixed R=4, not divided -> 8 + 4 = 12
        let mut r = make_renderer();
        r.deposit_main(0, 0x0008, BG1_LOW, Layer::Bg1, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x000C, 15));
    }

    // Main pixel clipped to black: math still runs (0 + fixed), not divided by 2.
    #[test]
    fn test_composite_half_skipped_when_clipped() {
        // fixed R=8, half add, always clip -> 0 + 8 = 8 (not 4)
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2132, 0x28); // fixed R=8
        ppu.write(0x2130, 0xC0); // clip main to black always
        ppu.write(0x2131, 0x41); // BG1 math, half add
        r.deposit_main(0, 0x001F, BG1_LOW, Layer::Bg1, false);
        r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x0008, 15));
    }

    // ============================================================
    // Layer routing (TM / TS) and gating
    // ============================================================

    #[test]
    fn test_layer_routing_main_only() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x1234);
        ppu.write(0x212C, 0x01); // TM: BG1 on main
        ppu.write(0x212D, 0x00);
        r.render_scanline_mode1(&ppu, 0, 0..SCREEN_WIDTH);
        assert!(r.main_line[0].layer == Layer::Bg1);
        assert_eq!(r.main_line[0].color, 0x1234);
        assert!(r.sub_line[0].layer == Layer::Backdrop);
    }

    #[test]
    fn test_layer_routing_sub_only() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x1234);
        ppu.write(0x212C, 0x00);
        ppu.write(0x212D, 0x01); // TS: BG1 on sub
        r.render_scanline_mode1(&ppu, 0, 0..SCREEN_WIDTH);
        assert!(r.main_line[0].layer == Layer::Backdrop);
        assert!(r.sub_line[0].layer == Layer::Bg1);
        assert_eq!(r.sub_line[0].color, 0x1234);
    }

    #[test]
    fn test_layer_routing_both() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x1234);
        ppu.write(0x212C, 0x01);
        ppu.write(0x212D, 0x01);
        r.render_scanline_mode1(&ppu, 0, 0..SCREEN_WIDTH);
        assert!(r.main_line[0].layer == Layer::Bg1);
        assert!(r.sub_line[0].layer == Layer::Bg1);
    }

    #[test]
    fn test_tm_gating_disabled_layer_not_on_main() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x1234);
        ppu.write(0x212C, 0x00); // BG1 disabled on main
        ppu.write(0x212D, 0x00);
        r.render_scanline_mode1(&ppu, 0, 0..SCREEN_WIDTH);
        assert!(r.main_line[0].layer == Layer::Backdrop);
    }

    // ============================================================
    // Priority ordering (full pipeline)
    // ============================================================

    #[test]
    fn test_priority_bg1_over_bg2() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x001F); // red
        setup_bg2_uniform(&mut ppu, 0x7C00); // blue
        ppu.write(0x212C, 0x03); // BG1 + BG2 on main
        r.render_scanline(&ppu, 0);
        // BG1 (Z=8) beats BG2 (Z=7)
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));
    }

    #[test]
    fn test_bg3_priority_bit_lifts_above_bg1() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x001F); // red, BG1 low prio
        setup_bg3_high_prio(&mut ppu, 0x7C00); // blue, BG3 high prio
        ppu.write(0x212C, 0x05); // BG1 + BG3 on main

        // Without BGMODE bit3: BG1 (Z=8) beats BG3 high (Z=5).
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));

        // With BGMODE bit3: BG3 high (Z=13) beats everything.
        let mut r = make_renderer();
        ppu.write(0x2105, 0x01 | 0x08);
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x7C00, 15));
    }

    // ============================================================
    // Tilemap sizes (sub-screen selection)
    // ============================================================

    #[test]
    fn test_tilemap_64x32_second_screen() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2107, 0x01); // BG1SC: tilemap 0x0000, w64
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);

        // Screen 1 (cols 32-63) at tilemap 0x0400: tile 1 opaque.
        ppu.vram.memory[0x0400] = 0x0001;
        for row in 0..8 {
            ppu.vram.memory[0x1000 + 16 + row] = 0x00FF; // tile 1 CHR (4bpp)
        }
        set_color(&mut ppu, 0x01, 0x001F);

        // Scroll x=256 -> screen x=0 maps to tile column 32 (screen 1).
        ppu.write(0x210D, 0x00);
        ppu.write(0x210D, 0x01);

        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));
    }

    #[test]
    fn test_tilemap_32x64_second_screen() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2107, 0x02); // BG1SC: tilemap 0x0000, h64
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);

        // Lower screen (rows 32-63) at tilemap 0x0400: tile 1 opaque.
        ppu.vram.memory[0x0400] = 0x0001;
        for row in 0..8 {
            ppu.vram.memory[0x1000 + 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 0x01, 0x001F);

        // Scroll y=256 -> screen y=0 maps to tile row 32 (lower screen).
        ppu.write(0x210E, 0x00);
        ppu.write(0x210E, 0x01);

        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));
    }

    #[test]
    fn test_tilemap_64x64_bottom_right_screen() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2107, 0x03); // BG1SC: w64 + h64
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);

        // Bottom-right screen (SC3) at offset 0xC00: tile 1 opaque.
        ppu.vram.memory[0x0C00] = 0x0001;
        for row in 0..8 {
            ppu.vram.memory[0x1000 + 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 0x01, 0x001F);

        // Scroll x=256, y=256 -> screen (0,0) maps to tile (row 32, col 32) = SC3.
        ppu.write(0x210D, 0x00);
        ppu.write(0x210D, 0x01);
        ppu.write(0x210E, 0x00);
        ppu.write(0x210E, 0x01);

        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));
    }

    #[test]
    fn test_tilemap_address_wraps_within_vram() {
        let mut r = make_renderer();
        let mut ppu = make_ppu();
        ppu.write(0x2107, 0x7F); // BG1SC: tilemap 0x7C00, w64 + h64
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba); // BG1 CHR at 0x1000
        ppu.write(0x212C, 0x01);

        // SC3 sits at 0x7C00 + 0xC00 = 0x8800, which wraps to 0x0800.
        ppu.vram.memory[0x0800] = 0x0001;
        for row in 0..8 {
            ppu.vram.memory[0x1000 + 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 0x01, 0x001F);

        // Scroll x=256, y=256 -> screen (0,0) maps to SC3.
        ppu.write(0x210D, 0x00);
        ppu.write(0x210D, 0x01);
        ppu.write(0x210E, 0x00);
        ppu.write(0x210E, 0x01);

        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));
    }

    // ============================================================
    // BG vertical positioning
    // ============================================================

    /// The first visible scanline is scanline 1, so with VOFS = 0 framebuffer
    /// row 0 shows BG row 1 (games use VOFS = -1 to show row 0).
    #[test]
    fn test_bg_first_row_is_scanline_1() {
        let mut ppu = make_ppu();
        ppu.write(0x2107, 0x00);
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);
        ppu.vram.memory[0x1000 + 1] = 0x00FF; // tile 0, row 1 only
        set_color(&mut ppu, 0x01, 0x001F);

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), Renderer::apply_brightness(0x001F, 15));

        // VOFS = -1 -> row 0 (empty) is shown instead: backdrop.
        ppu.write(0x210E, 0xFF);
        ppu.write(0x210E, 0x03);
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), (0, 0, 0));
    }

    // ============================================================
    // 16x16 tiles
    // ============================================================

    /// 16x16 tiles (BGMODE bit 4 for BG1) are 2x2 CHR tiles: +1 right, +16 below,
    /// and flips mirror the whole 16x16 tile.
    #[test]
    fn test_bg_16x16_tiles() {
        let mut ppu = make_ppu();
        ppu.write(0x2105, 0x01 | 0x10); // mode 1, BG1 16x16
        ppu.write(0x2107, 0x00);
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);
        // VOFS = -1 so framebuffer row 0 shows BG row 0.
        ppu.write(0x210E, 0xFF);
        ppu.write(0x210E, 0x03);

        // Only CHR tiles 1 (top-right) and 17 (bottom-right) are opaque.
        for row in 0..8 {
            ppu.vram.memory[0x1000 + 16 + row] = 0x00FF;
            ppu.vram.memory[0x1000 + 17 * 16 + row] = 0x00FF;
        }
        set_color(&mut ppu, 0x01, 0x001F);
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);

        // No flip: left half transparent, right half opaque, on both rows of CHR tiles.
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        r.render_scanline(&ppu, 8);
        assert_eq!(fb_pixel(&r, 0, 0), black);
        assert_eq!(fb_pixel(&r, 8, 0), red);
        assert_eq!(fb_pixel(&r, 15, 0), red);
        assert_eq!(fb_pixel(&r, 0, 8), black);
        assert_eq!(fb_pixel(&r, 8, 8), red);

        // Horizontal flip mirrors the whole 16x16 tile.
        ppu.vram.memory[0x0000] = 0x4000; // tile 0, flip_x
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), red);
        assert_eq!(fb_pixel(&r, 8, 0), black);
    }

    // ============================================================
    // Mosaic
    // ============================================================

    // BG1 in mode 1: tilemap 0x0000 (all tile 0), CHR 0x1000, color 1 = red.
    // Tile 0 uses `row_data` on each of its 8 rows (plane 0).
    fn setup_bg1_mosaic(ppu: &mut PPU, rows: [u16; 8]) {
        ppu.write(0x2107, 0x00);
        let nba = (ppu.regs.bg12nba & 0xF0) | 0x01;
        ppu.write(0x210B, nba);
        ppu.write(0x212C, 0x01);
        for (row, &data) in rows.iter().enumerate() {
            ppu.vram.memory[0x1000 + row] = data;
        }
        set_color(ppu, 0x01, 0x001F);
    }

    // Each block shows its first pixel: with size 4, x 0-3 copy x 0 and x 4-7 copy x 4.
    #[test]
    fn test_mosaic_horizontal_blocks() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu();
        setup_bg1_mosaic(&mut ppu, [0x0080; 8]); // only x = 0 of each tile is opaque

        // No mosaic: only x = 0 and x = 8.
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 0, 0), red);
        assert_eq!(fb_pixel(&r, 1, 0), black);

        // Size 4 on BG1: x 0-3 and 8-11 are red, x 4-7 is transparent.
        ppu.write(0x2106, 0x31);
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 1, 0), red);
        assert_eq!(fb_pixel(&r, 3, 0), red);
        assert_eq!(fb_pixel(&r, 4, 0), black);
        assert_eq!(fb_pixel(&r, 9, 0), red);

        // Size 4 on BG2 only: BG1 is not affected.
        ppu.write(0x2106, 0x32);
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 1, 0), black);
    }

    // Blocks start at screen x = 0, not at BG x = 0: the scroll moves the content, not the blocks.
    #[test]
    fn test_mosaic_blocks_follow_the_screen() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu();
        setup_bg1_mosaic(&mut ppu, [0x0080; 8]);
        ppu.write(0x210D, 0x07); // HOFS = 7: BG x 8 (opaque) is on screen x 1
        ppu.write(0x210D, 0x00);

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 1, 0), red);

        // Block 0-3 copies screen x 0 (BG x 7, transparent).
        ppu.write(0x2106, 0x31);
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 1, 0), black);
    }

    // Each line of a block reads the first line of the block (line - voffset).
    #[test]
    fn test_mosaic_vertical_uses_block_first_line() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu();
        let mut rows = [0u16; 8];
        rows[1] = 0x00FF; // only BG row 1 is opaque
        setup_bg1_mosaic(&mut ppu, rows);

        // Row 1 (scanline 2) shows BG row 2 without mosaic.
        let mut r = make_renderer();
        r.render_scanline(&ppu, 1);
        assert_eq!(fb_pixel(&r, 0, 1), black);

        // Size 4, counter 3: 1 line into the block, so scanline 2 reads BG row 1.
        ppu.write(0x2106, 0x31);
        ppu.mosaic_vcounter = 3;
        let mut r = make_renderer();
        r.render_scanline(&ppu, 1);
        assert_eq!(fb_pixel(&r, 0, 1), red);
    }

    // ============================================================
    // Windows
    // ============================================================

    // BG1 red on the main screen, window 1 from x = 10 to 20, applied on main (TMW).
    fn make_ppu_window1(w12sel: u8) -> PPU {
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x001F);
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.write(0x2126, 10); // WH0
        ppu.write(0x2127, 20); // WH1
        ppu.write(0x2123, w12sel);
        ppu.write(0x212E, 0x01); // TMW: BG1
        ppu
    }

    // Window 1 enabled on BG1 hides x 10-20, edges included.
    #[test]
    fn test_window1_hides_inside() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let ppu = make_ppu_window1(0x02); // BG1: window 1 enable

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 9, 0), red);
        assert_eq!(fb_pixel(&r, 10, 0), black);
        assert_eq!(fb_pixel(&r, 20, 0), black);
        assert_eq!(fb_pixel(&r, 21, 0), red);
    }

    // Inverted, window 1 hides everything outside x 10-20.
    #[test]
    fn test_window1_inverted_hides_outside() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let ppu = make_ppu_window1(0x03); // BG1: window 1 enable + invert

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 9, 0), black);
        assert_eq!(fb_pixel(&r, 15, 0), red);
        assert_eq!(fb_pixel(&r, 21, 0), black);
    }

    // Without TMW, or without the enable bit, nothing is hidden.
    #[test]
    fn test_window1_needs_tmw_and_enable() {
        let red = Renderer::apply_brightness(0x001F, 15);

        let mut ppu = make_ppu_window1(0x02);
        ppu.write(0x212E, 0x00); // TMW off
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), red);

        let ppu = make_ppu_window1(0x01); // invert only, window disabled
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), red);
    }

    // With left > right the window is empty: nothing inside, everything outside.
    #[test]
    fn test_window1_empty_when_left_after_right() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);

        let mut ppu = make_ppu_window1(0x02);
        ppu.write(0x2126, 20); // WH0
        ppu.write(0x2127, 10); // WH1
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), red);

        ppu.write(0x2123, 0x03); // inverted: everything hidden
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), black);
    }

    // TSW applies the window on the sub screen only; the main screen is untouched.
    #[test]
    fn test_window1_on_sub_screen() {
        let mut ppu = make_ppu_window1(0x02);
        ppu.write(0x212D, 0x01); // TS: BG1
        ppu.write(0x212E, 0x00); // TMW off
        ppu.write(0x212F, 0x01); // TSW: BG1

        let mut r = make_renderer();
        r.render_scanline_mode1(&ppu, 0, 0..SCREEN_WIDTH);
        assert!(r.main_line[15].layer == Layer::Bg1);
        assert!(r.sub_line[15].layer == Layer::Backdrop);
        assert!(r.sub_line[9].layer == Layer::Bg1);
    }

    // Each BG has its own nibble: W12SEL bits 4-7 are BG2, W34SEL holds BG3 and BG4.
    #[test]
    fn test_window_sel_per_bg() {
        let mut ppu = make_ppu();
        ppu.write(0x2126, 10);
        ppu.write(0x2127, 20);

        ppu.write(0x2123, 0x20); // BG2: window 1 enable
        assert!(!ppu.regs.bg_window_masked(0, 15));
        assert!(ppu.regs.bg_window_masked(1, 15));

        ppu.write(0x2124, 0x32); // BG3: enable, BG4: enable + invert
        assert!(ppu.regs.bg_window_masked(2, 15));
        assert!(!ppu.regs.bg_window_masked(3, 15));
        assert!(ppu.regs.bg_window_masked(3, 25));
    }

    // Window 2 alone (W12SEL bit 3) hides x 30-40.
    #[test]
    fn test_window2_hides_inside() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu_window1(0x08); // BG1: window 2 enable only
        ppu.write(0x2128, 30); // WH2
        ppu.write(0x2129, 40); // WH3

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), red); // window 1 is not enabled
        assert_eq!(fb_pixel(&r, 29, 0), red);
        assert_eq!(fb_pixel(&r, 30, 0), black);
        assert_eq!(fb_pixel(&r, 40, 0), black);
        assert_eq!(fb_pixel(&r, 41, 0), red);
    }

    // With both windows enabled, WBGLOG combines them: window 1 is 10-20, window 2 is 15-30.
    #[test]
    fn test_window_logic() {
        let mut ppu = make_ppu();
        ppu.write(0x2126, 10);
        ppu.write(0x2127, 20);
        ppu.write(0x2128, 15);
        ppu.write(0x2129, 30);
        ppu.write(0x2123, 0x0A); // BG1: window 1 + window 2 enable

        // (WBGLOG, hidden at x = 5 / 12 / 17 / 25)
        let cases = [
            (0x00, [false, true, true, true]),   // OR
            (0x01, [false, false, true, false]), // AND
            (0x02, [false, true, false, true]),  // XOR
            (0x03, [true, false, true, false]),  // XNOR
        ];
        for (wbglog, expected) in cases {
            ppu.write(0x212A, wbglog);
            for (x, hidden) in [5, 12, 17, 25].into_iter().zip(expected) {
                assert_eq!(
                    ppu.regs.bg_window_masked(0, x),
                    hidden,
                    "WBGLOG {wbglog:#04X}, x={x}"
                );
            }
        }
    }

    // Each BG has its own 2 bits in WBGLOG: BG2 uses bits 2-3.
    #[test]
    fn test_window_logic_per_bg() {
        let mut ppu = make_ppu();
        ppu.write(0x2126, 10);
        ppu.write(0x2127, 20);
        ppu.write(0x2128, 15);
        ppu.write(0x2129, 30);
        ppu.write(0x2123, 0xAA); // BG1 and BG2: window 1 + window 2 enable
        ppu.write(0x212A, 0x04); // BG1: OR, BG2: AND

        assert!(ppu.regs.bg_window_masked(0, 12)); // OR: in window 1
        assert!(!ppu.regs.bg_window_masked(1, 12)); // AND: not in window 2
        assert!(ppu.regs.bg_window_masked(1, 17)); // AND: in both
    }

    // ============================================================
    // Color window
    // ============================================================

    // BG1 red on the main screen, color window = window 1 from x = 10 to 20.
    fn make_ppu_color_window(cgwsel: u8) -> PPU {
        let mut ppu = make_ppu();
        setup_bg1_uniform(&mut ppu, 0x001F);
        ppu.write(0x212C, 0x01); // TM: BG1
        ppu.write(0x2126, 10); // WH0
        ppu.write(0x2127, 20); // WH1
        ppu.write(0x2125, 0x20); // WOBJSEL: color window uses window 1
        ppu.write(0x2130, cgwsel);
        ppu
    }

    // CGWSEL bits 6-7 = 1: black outside the color window.
    #[test]
    fn test_color_window_clip_outside() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let ppu = make_ppu_color_window(0x40);

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 9, 0), black);
        assert_eq!(fb_pixel(&r, 10, 0), red);
        assert_eq!(fb_pixel(&r, 20, 0), red);
        assert_eq!(fb_pixel(&r, 21, 0), black);
    }

    // CGWSEL bits 6-7 = 2: black inside the color window.
    #[test]
    fn test_color_window_clip_inside() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let ppu = make_ppu_color_window(0x80);

        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 9, 0), red);
        assert_eq!(fb_pixel(&r, 15, 0), black);
        assert_eq!(fb_pixel(&r, 21, 0), red);
    }

    // With no window enabled, the color window is empty: "outside" is the whole line.
    #[test]
    fn test_color_window_clip_without_window() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);

        let mut ppu = make_ppu_color_window(0x40);
        ppu.write(0x2125, 0x00); // WOBJSEL: no window
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), black);

        ppu.write(0x2130, 0x80);
        let mut r = make_renderer();
        r.render_scanline(&ppu, 0);
        assert_eq!(fb_pixel(&r, 15, 0), red);
    }

    // CGWSEL bits 4-5 limit color math to inside (1) or outside (2) the color window, or turn it off (3).
    #[test]
    fn test_color_window_math_region() {
        let plain = Renderer::apply_brightness(0x0008, 15); // R=8
        let added = Renderer::apply_brightness(0x000C, 15); // R=8 + fixed R=4

        let mut ppu = make_ppu();
        ppu.write(0x2126, 10); // WH0
        ppu.write(0x2127, 20); // WH1
        ppu.write(0x2125, 0x20); // WOBJSEL: color window uses window 1
        ppu.write(0x2132, 0x24); // fixed R=4
        ppu.write(0x2131, 0x01); // BG1 math, add

        // (CGWSEL, expected at x = 5 / 15)
        let cases = [
            (0x10, [plain, added]), // inside
            (0x20, [added, plain]), // outside
            (0x30, [plain, plain]), // never
        ];
        for (cgwsel, expected) in cases {
            ppu.write(0x2130, cgwsel);
            let mut r = make_renderer();
            for x in [5, 15] {
                r.deposit_main(x, 0x0008, BG1_LOW, Layer::Bg1, false);
            }
            r.composite_line(&ppu, 0, 0..SCREEN_WIDTH);
            for (x, want) in [5, 15].into_iter().zip(expected) {
                assert_eq!(fb_pixel(&r, x, 0), want, "CGWSEL {cgwsel:#04X}, x={x}");
            }
        }
    }

    // The color window reads WOBJSEL bits 4-7 and WOBJLOG bits 2-3, not the OBJ bits.
    #[test]
    fn test_color_window_uses_its_own_bits() {
        let mut ppu = make_ppu();
        ppu.write(0x2126, 10); // WH0
        ppu.write(0x2127, 20); // WH1
        ppu.write(0x2128, 15); // WH2
        ppu.write(0x2129, 30); // WH3

        ppu.write(0x2125, 0xA0); // color: window 1 + window 2 enable
        ppu.write(0x212B, 0x04); // OBJ: OR, color: AND
        assert!(!ppu.regs.in_color_window(12)); // only in window 1
        assert!(ppu.regs.in_color_window(17)); // in both

        ppu.write(0x212B, 0x01); // OBJ: AND, color: OR
        assert!(ppu.regs.in_color_window(12));

        ppu.write(0x2125, 0x30); // color: window 1 enable + invert
        assert!(ppu.regs.in_color_window(5));
        assert!(!ppu.regs.in_color_window(15));
    }

    // ============================================================
    // Pixel ranges
    // ============================================================

    // render_pixels only writes the pixels of its range.
    #[test]
    fn test_render_pixels_only_writes_its_range() {
        let white = Renderer::apply_brightness(0x7FFF, 15);
        let mut ppu = make_ppu();
        set_color(&mut ppu, 0, 0x7FFF); // white backdrop

        let mut r = make_renderer();
        r.render_pixels(&ppu, 0, 10..20);
        assert_eq!(fb_pixel(&r, 9, 0), (0, 0, 0));
        assert_eq!(fb_pixel(&r, 10, 0), white);
        assert_eq!(fb_pixel(&r, 19, 0), white);
        assert_eq!(fb_pixel(&r, 20, 0), (0, 0, 0));
    }

    // A line drawn in two parts is the same as a line drawn in one go.
    // The cut is in the middle of a tile and of a mosaic block.
    #[test]
    fn test_render_pixels_in_two_parts() {
        let mut ppu = make_ppu();
        setup_bg1_mosaic(&mut ppu, [0x00F0; 8]); // x 0-3 of each tile are opaque
        ppu.write(0x210D, 0x03); // HOFS = 3
        ppu.write(0x210D, 0x00);
        ppu.write(0x2106, 0x11); // mosaic size 2 on BG1

        let mut whole = make_renderer();
        whole.render_scanline(&ppu, 0);

        let mut parts = make_renderer();
        parts.start_line(&ppu, 0);
        parts.render_pixels(&ppu, 0, 0..103);
        parts.render_pixels(&ppu, 0, 103..SCREEN_WIDTH);

        assert!(whole.framebuffer == parts.framebuffer);
    }

    // Each part uses the registers of the moment it is drawn.
    #[test]
    fn test_render_pixels_uses_current_registers() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let blue = Renderer::apply_brightness(0x7C00, 15);
        let mut ppu = make_ppu();

        let mut r = make_renderer();
        set_color(&mut ppu, 0, 0x001F); // red backdrop
        r.render_pixels(&ppu, 0, 0..128);
        set_color(&mut ppu, 0, 0x7C00); // blue backdrop
        r.render_pixels(&ppu, 0, 128..SCREEN_WIDTH);

        assert_eq!(fb_pixel(&r, 127, 0), red);
        assert_eq!(fb_pixel(&r, 128, 0), blue);
    }

    // render_until only draws the pixels not drawn yet, and never goes back.
    #[test]
    fn test_render_until_draws_each_pixel_once() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let blue = Renderer::apply_brightness(0x7C00, 15);
        let mut ppu = make_ppu();

        let mut r = make_renderer();
        set_color(&mut ppu, 0, 0x001F); // red backdrop
        r.start_line(&ppu, 0);
        r.render_until(&ppu, 0, 100);
        set_color(&mut ppu, 0, 0x7C00); // blue backdrop
        r.render_until(&ppu, 0, 50); // already drawn: nothing to do
        r.render_until(&ppu, 0, SCREEN_WIDTH);

        assert_eq!(fb_pixel(&r, 49, 0), red);
        assert_eq!(fb_pixel(&r, 99, 0), red);
        assert_eq!(fb_pixel(&r, 100, 0), blue);
    }

    // start_line starts a new line from pixel 0.
    #[test]
    fn test_start_line_restarts_at_pixel_0() {
        let white = Renderer::apply_brightness(0x7FFF, 15);
        let mut ppu = make_ppu();
        set_color(&mut ppu, 0, 0x7FFF); // white backdrop

        let mut r = make_renderer();
        r.start_line(&ppu, 0);
        r.render_until(&ppu, 0, SCREEN_WIDTH);
        r.start_line(&ppu, 1);
        r.render_until(&ppu, 1, 10);

        assert_eq!(fb_pixel(&r, 0, 1), white);
        assert_eq!(fb_pixel(&r, 9, 1), white);
        assert_eq!(fb_pixel(&r, 10, 1), (0, 0, 0));
    }

    // ============================================================
    // Fine scroll
    // ============================================================

    // The fine scroll (HOFS bits 0-2) is read by start_line: a write in the middle
    // of the line only changes the coarse scroll (bits 3-9).
    #[test]
    fn test_fine_hofs_read_at_line_start() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu();
        setup_bg1_mosaic(&mut ppu, [0x0080; 8]); // only x = 0 of each tile is opaque

        let mut r = make_renderer();
        r.start_line(&ppu, 0); // HOFS = 0: fine scroll 0
        ppu.write(0x210D, 0x0B); // HOFS = 11: coarse 8, fine 3
        ppu.write(0x210D, 0x00);
        r.render_until(&ppu, 0, SCREEN_WIDTH);

        // Scroll 8 (coarse 8, fine 0): BG x 8 is on screen x 0.
        // With the new fine scroll (11), BG x 16 would be on screen x 5.
        assert_eq!(fb_pixel(&r, 0, 0), red);
        assert_eq!(fb_pixel(&r, 8, 0), red);
        assert_eq!(fb_pixel(&r, 5, 0), black);
    }

    // The next line reads the new fine scroll.
    #[test]
    fn test_fine_hofs_used_on_next_line() {
        let red = Renderer::apply_brightness(0x001F, 15);
        let black = (0, 0, 0);
        let mut ppu = make_ppu();
        setup_bg1_mosaic(&mut ppu, [0x0080; 8]);

        let mut r = make_renderer();
        r.start_line(&ppu, 0);
        ppu.write(0x210D, 0x0B); // HOFS = 11
        ppu.write(0x210D, 0x00);
        r.render_until(&ppu, 0, SCREEN_WIDTH);
        r.start_line(&ppu, 1);
        r.render_until(&ppu, 1, SCREEN_WIDTH);

        // Scroll 11: BG x 16 is on screen x 5.
        assert_eq!(fb_pixel(&r, 0, 1), black);
        assert_eq!(fb_pixel(&r, 5, 1), red);
    }
}
