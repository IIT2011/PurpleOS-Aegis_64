//! Systemwide vector and anti-aliased UI icon resources for PurpleOS
//! Automatically generated from Lucide Icon standards and stylized brand geometry.
//! 100% pure Rust `#![no_std]` compatible with subpixel fractional coverage.

use crate::compositor::surface::Surface;

pub const PURPLE_MARK_SIZE: usize = 22;
pub const PURPLE_MARK: &[u8; PURPLE_MARK_SIZE * PURPLE_MARK_SIZE * 4] =
    include_bytes!("../../assets/icons/purple-mark.rgba");

/// Draw the Purple mark at its native resolution.
pub fn render_purple_mark(dst: &mut Surface, x: i32, y: i32) {
    if !dst.is_valid() {
        return;
    }
    for (index, pixel) in PURPLE_MARK.chunks_exact(4).enumerate() {
        let px = x + (index % PURPLE_MARK_SIZE) as i32;
        let py = y + (index / PURPLE_MARK_SIZE) as i32;
        if px >= 0
            && py >= 0
            && (px as usize) < dst.width
            && (py as usize) < dst.height
            && pixel[3] != 0
        {
            dst.blend_pixel_coverage(
                px as usize,
                py as usize,
                u32::from_be_bytes([pixel[3], pixel[0], pixel[1], pixel[2]]),
            );
        }
    }
}

#[repr(usize)]
#[derive(Clone, Copy)]
pub enum ShellIcon {
    Terminal,
    Files,
    Resources,
    Code,
    Settings,
    Wifi,
    Bluetooth,
    Power,
    Chevron,
    Restart,
}

pub fn shell_icon(dst: &mut Surface, icon: ShellIcon, x: i32, y: i32, size: usize, color: u32) {
    const EDGE: usize = 24;
    const MASK_SIZE: usize = EDGE * EDGE;
    const MASKS: &[u8; 10 * MASK_SIZE] = include_bytes!("../../assets/icons/shell-icons.alpha");
    if size == 0 || !dst.is_valid() {
        return;
    }
    let start = icon as usize * MASK_SIZE;
    for row in 0..size {
        let py = y + row as i32;
        if py < 0 || py as usize >= dst.height {
            continue;
        }
        let mask_row = start + (row * EDGE / size) * EDGE;
        for col in 0..size {
            let px = x + col as i32;
            if px >= 0 && (px as usize) < dst.width {
                let mask = MASKS[mask_row + col * EDGE / size];
                if mask != 0 {
                    dst.blend_pixel_coverage(
                        px as usize,
                        py as usize,
                        super::blend::scale_alpha(color, mask),
                    );
                }
            }
        }
    }
}

#[repr(usize)]
#[derive(Clone, Copy)]
pub enum TablerAppIcon {
    Terminal,
    Files,
    Monitor,
    Code,
    Settings,
}

pub fn tabler_app_icon(
    dst: &mut Surface,
    icon: TablerAppIcon,
    x: i32,
    y: i32,
    size: usize,
    color: u32,
) {
    const EDGE: usize = 24;
    const MASK_SIZE: usize = EDGE * EDGE;
    const MASKS: &[u8; 5 * MASK_SIZE] = include_bytes!("../../assets/icons/tabler-apps.alpha");
    if size == 0 || !dst.is_valid() {
        return;
    }
    let start = icon as usize * MASK_SIZE;
    for row in 0..size {
        let py = y + row as i32;
        if py < 0 || py as usize >= dst.height {
            continue;
        }
        for col in 0..size {
            let px = x + col as i32;
            if px >= 0 && (px as usize) < dst.width {
                let alpha = MASKS[start + (row * EDGE / size) * EDGE + col * EDGE / size];
                if alpha != 0 {
                    dst.blend_pixel_coverage(
                        px as usize,
                        py as usize,
                        super::blend::scale_alpha(color, alpha),
                    );
                }
            }
        }
    }
}

#[repr(usize)]
#[derive(Clone, Copy)]
pub enum ToastIcon {
    Warning,
    Error,
    Success,
    Info,
}

/// Draw a 24x24 Lucide (ISC license) notification icon tinted with `color`.
pub fn toast_icon(dst: &mut Surface, icon: ToastIcon, x: i32, y: i32, size: usize, color: u32) {
    const EDGE: usize = 24;
    const MASK_SIZE: usize = EDGE * EDGE;
    const MASKS: &[u8; 4 * MASK_SIZE] = include_bytes!("../../assets/icons/toast-icons.alpha");
    if size == 0 || !dst.is_valid() {
        return;
    }
    let start = icon as usize * MASK_SIZE;
    for row in 0..size {
        let py = y + row as i32;
        if py < 0 || py as usize >= dst.height {
            continue;
        }
        let mask_row = start + (row * EDGE / size) * EDGE;
        for col in 0..size {
            let px = x + col as i32;
            if px >= 0 && (px as usize) < dst.width {
                let alpha = MASKS[mask_row + col * EDGE / size];
                if alpha != 0 {
                    dst.blend_pixel_coverage(
                        px as usize,
                        py as usize,
                        super::blend::scale_alpha(color, alpha),
                    );
                }
            }
        }
    }
}
