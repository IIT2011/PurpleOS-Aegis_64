//! Compact true-color desktop captures written as 8-bit indexed BMP images.

use crate::compositor::Surface;
use alloc::vec::Vec;

const MAX_EDGE: usize = 200;
const BMP_HEADER: usize = 14 + 40 + 256 * 4;

fn put_u16(output: &mut [u8], offset: usize, value: u16) {
    output[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(output: &mut [u8], offset: usize, value: u32) {
    output[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Save a scaled desktop frame under the active user's Desktop directory.
/// The 3:3:2 palette keeps output bounded below PurpleFS's direct-block limit.
pub fn capture(surface: &Surface, path_output: &mut [u8]) -> Result<usize, &'static str> {
    if !surface.is_valid() || surface.width == 0 || surface.height == 0 {
        return Err("No desktop frame is available");
    }
    let (width, height) = if surface.width >= surface.height {
        (MAX_EDGE, (surface.height * MAX_EDGE / surface.width).max(1))
    } else {
        ((surface.width * MAX_EDGE / surface.height).max(1), MAX_EDGE)
    };
    let row_size = (width + 3) & !3;
    let image_size = row_size
        .checked_mul(height)
        .ok_or("Screenshot size overflow")?;
    let file_size = BMP_HEADER
        .checked_add(image_size)
        .ok_or("Screenshot size overflow")?;
    if file_size > 48 * 1024 {
        return Err("Screenshot exceeds the filesystem file limit");
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(file_size)
        .map_err(|_| "Not enough memory for screenshot")?;
    bytes.resize(file_size, 0);

    bytes[0..2].copy_from_slice(b"BM");
    put_u32(&mut bytes, 2, file_size as u32);
    put_u32(&mut bytes, 10, BMP_HEADER as u32);
    put_u32(&mut bytes, 14, 40);
    put_u32(&mut bytes, 18, width as u32);
    put_u32(&mut bytes, 22, height as u32);
    put_u16(&mut bytes, 26, 1);
    put_u16(&mut bytes, 28, 8);
    put_u32(&mut bytes, 34, image_size as u32);
    put_u32(&mut bytes, 46, 256);

    for index in 0..256usize {
        let red = ((index >> 5) & 7) * 255 / 7;
        let green = ((index >> 2) & 7) * 255 / 7;
        let blue = (index & 3) * 85;
        let offset = 54 + index * 4;
        bytes[offset] = blue as u8;
        bytes[offset + 1] = green as u8;
        bytes[offset + 2] = red as u8;
    }

    for row in 0..height {
        let source_y = surface.height - 1 - row * surface.height / height;
        for col in 0..width {
            let source_x = col * surface.width / width;
            let pixel = surface.get_pixel(source_x, source_y);
            let red = ((pixel >> 16) & 255) as usize;
            let green = ((pixel >> 8) & 255) as usize;
            let blue = (pixel & 255) as usize;
            bytes[BMP_HEADER + row * row_size + col] =
                (((red >> 5) << 5) | ((green >> 5) << 2) | (blue >> 6)) as u8;
        }
    }

    let account = crate::kernel::accounts::local();
    let mut home_buffer = [0; 28];
    let home = account.home(&mut home_buffer).as_bytes();
    let ticks = crate::drivers::pit::get_ticks();
    let mut tick_buf = [0u8; 20];
    let tick_len = crate::fs::vfs::format_u64(ticks, &mut tick_buf);
    let mut path = [0u8; 64];
    let length = if home.len() + b"/Desktop/Screenshot-".len() + tick_len + b".bmp".len() <= 55 {
        format_path(&mut path, home, b"/Desktop/Screenshot-", &tick_buf[..tick_len])
    } else {
        let short_len = crate::fs::vfs::format_u64(ticks % 1_000_000, &mut tick_buf);
        format_path(&mut path, home, b"/Desktop/S-", &tick_buf[..short_len])
    };
    let path_str = core::str::from_utf8(&path[..length]).map_err(|_| "Invalid screenshot path")?;
    crate::fs::vfs::write(path_str, &bytes)?;
    if path_output.len() < length {
        return Err("Screenshot saved, but its path does not fit the response buffer");
    }
    path_output[..length].copy_from_slice(&path[..length]);
    Ok(length)
}

fn format_path(path: &mut [u8; 64], home: &[u8], prefix: &[u8], suffix_num: &[u8]) -> usize {
    let mut length = 0;
    for part in [home, prefix, suffix_num, b".bmp"] {
        let count = part.len().min(path.len() - length);
        path[length..length + count].copy_from_slice(&part[..count]);
        length += count;
    }
    length
}
