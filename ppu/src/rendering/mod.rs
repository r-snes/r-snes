//! Rendering of the PPU output into an RGB888 framebuffer.

/// BG Mode 0 renderer.
pub mod mode_0;
/// BG Mode 1 renderer.
pub mod mode_1;
/// BG Mode 2 renderer.
pub mod mode_2;
/// BG Mode 3 renderer.
pub mod mode_3;
/// BG Mode 4 renderer.
pub mod mode_4;
/// BG Mode 5 renderer.
pub mod mode_5;
/// BG Mode 6 renderer.
pub mod mode_6;
/// BG Mode 7 renderer.
pub mod mode_7;
/// Scanline composition and framebuffer.
pub mod renderer;

// re-export most things so that client code doesn't have to
// use `ppu::rendering::renderer::Renderer`
pub use renderer::{RawFramebuffer, Renderer};
