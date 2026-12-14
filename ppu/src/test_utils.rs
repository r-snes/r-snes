//! Helpers shared by the PPU tests.

// Test helpers: left out of the coverage report.
#![cfg(not(tarpaulin_include))]

use crate::constants::FRAMEBUFFER_WIDTH;
use crate::ppu::PPU;
use crate::rendering::renderer::Renderer;

// Writes sprite `i`'s table-1 entry (X low, Y, tile, attributes) through $2102-$2104.
pub fn write_sprite(ppu: &mut PPU, i: u16, x: u8, y: u8, tile: u8, attr: u8) {
    let word = i * 2;
    ppu.write(0x2102, (word & 0xFF) as u8);
    ppu.write(0x2103, ((word >> 8) & 0x01) as u8);
    ppu.write(0x2104, x);
    ppu.write(0x2104, y);
    ppu.write(0x2104, tile);
    ppu.write(0x2104, attr);
}

// Sprite 0 at (0, 0) with priority `prio`, tile 0 full of color 1 (CGRAM 129 = `color`).
// The other sprites are hidden. `objsel` sets the sprite CHR base (bits 0-2, 0x2000-word steps).
pub fn setup_sprite_at_origin(ppu: &mut PPU, objsel: u8, prio: u8, color: u16) {
    ppu.write(0x2101, objsel);
    for i in 0..128 {
        write_sprite(ppu, i, 0, 0xF0, 0, 0);
    }
    write_sprite(ppu, 0, 0, 0, 0, prio << 4);

    let chr = ((objsel & 0x07) as usize) << 13;
    for row in 0..8 {
        ppu.vram.memory[chr + row] = 0x00FF;
    }
    set_color(ppu, 129, color);
}

// Fills the 32x32 tilemap at word `map` with `entry`.
pub fn fill_tilemap(ppu: &mut PPU, map: usize, entry: u16) {
    for word in map..map + 0x400 {
        ppu.vram.memory[word] = entry;
    }
}

// Writes a BGR555 color into CGRAM `entry` through $2121/$2122.
pub fn set_color(ppu: &mut PPU, entry: u8, color: u16) {
    ppu.write(0x2121, entry);
    ppu.write(0x2122, (color & 0xFF) as u8);
    ppu.write(0x2122, (color >> 8) as u8);
}

// RGB of the framebuffer at column `x` (0-511), half-line `row` (0-447).
pub fn fb_dot(r: &Renderer, x: usize, row: usize) -> (u8, u8, u8) {
    let i = (row * FRAMEBUFFER_WIDTH + x) * 3;
    (r.framebuffer[i], r.framebuffer[i + 1], r.framebuffer[i + 2])
}

// RGB of half-pixel `x` (0-511) on screen row `y`. Without interlace, both half-lines
// must be the same.
pub fn fb_half_pixel(r: &Renderer, x: usize, y: usize) -> (u8, u8, u8) {
    let top = fb_dot(r, x, 2 * y);
    assert_eq!(
        top,
        fb_dot(r, x, 2 * y + 1),
        "half-lines of ({x}, {y}) differ"
    );
    top
}

// RGB of pixel `x` on half-line `row` (0-447), for interlace. Outside hires, both
// half-pixels must be the same.
pub fn fb_half_line_pixel(r: &Renderer, x: usize, row: usize) -> (u8, u8, u8) {
    let left = fb_dot(r, 2 * x, row);
    assert_eq!(
        left,
        fb_dot(r, 2 * x + 1, row),
        "half-pixels of ({x}, half-line {row}) differ"
    );
    left
}

// RGB of the screen pixel at (x, y). Outside hires and interlace, both half-pixels and
// both half-lines must be the same.
pub fn fb_pixel(r: &Renderer, x: usize, y: usize) -> (u8, u8, u8) {
    let left = fb_half_pixel(r, 2 * x, y);
    assert_eq!(
        left,
        fb_half_pixel(r, 2 * x + 1, y),
        "half-pixels of ({x}, {y}) differ"
    );
    left
}
