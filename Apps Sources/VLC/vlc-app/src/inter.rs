// SPDX-License-Identifier: LGPL-2.1-or-later
//! Shared PurpleOS Inter outline rasterizer for VLC Media Player.

#[path = "../../../../sdk/gui/inter.rs"]
mod rasterizer;

pub use rasterizer::{Glyph, Inter, SUBPIXELS};

static INTER_TTF: &[u8] = include_bytes!("../../../../assets/fonts/Inter/Inter-Regular.ttf");

/// Load the bundled Inter-Regular.ttf font into a heap-allocated `Inter` table.
pub fn load_inter() -> Option<alloc::boxed::Box<Inter>> {
    let mut font = alloc::boxed::Box::new(Inter::EMPTY);
    font.load(INTER_TTF)?;
    Some(font)
}
