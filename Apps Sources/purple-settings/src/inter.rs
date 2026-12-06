#[path = "../../../sdk/gui/inter.rs"]
mod rasterizer;

pub use rasterizer::{Glyph, Inter, SUBPIXELS};

static mut FONT: Inter = Inter::EMPTY;

/// Initialize the Inter outline rasterizer once from bundled TTF bytes.
pub unsafe fn initialize(bytes: &[u8]) -> Option<&'static Inter> {
    let font = &mut *(&raw mut FONT);
    font.load(bytes)?;
    Some(font)
}
