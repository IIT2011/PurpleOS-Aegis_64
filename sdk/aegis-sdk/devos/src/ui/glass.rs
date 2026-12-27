//! UI Glass Chrome Bridge for Purple OS.
//!
//! All liquid-glass rasterization, SDF anti-aliasing, specular sheen, rim
//! caustics, and action-fluid press ripples live inside the Glassy Engine
//! (`crate::glassy::subengines::surface_glass`). This module provides a thin
//! UI-layer forwarding bridge.

use crate::compositor::surface::Surface;

/// Draws a rounded translucent liquid glass rectangle at `(x, y)`, delegated
/// to `crate::glassy::subengines::surface_glass::rounded_glass`.
#[inline]
pub(crate) fn rounded_glass(
    target: &mut Surface,
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    radius: usize,
    fill_color: u32,
    border_color: u32,
) {
    crate::glassy::subengines::surface_glass::rounded_glass(
        target,
        x,
        y,
        w,
        h,
        radius,
        fill_color,
        border_color,
    );
}
