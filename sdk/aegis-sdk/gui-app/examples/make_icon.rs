fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = &args[1];
    let size = 256u32;
    let mut img = image::RgbaImage::new(size, size);
    // Purple rounded square background with subtle vertical gradient.
    for y in 0..size {
        for x in 0..size {
            let corner = 48.0f32;
            let dx = (x as f32 - corner).max((size as f32 - corner) - x as f32).max(0.0);
            let dy = (y as f32 - corner).max((size as f32 - corner) - y as f32).max(0.0);
            let d = (dx * dx + dy * dy).sqrt();
            let inside = (x as f32) >= corner - d || (y as f32) >= corner - d || ((x as f32 - corner).abs() < corner && (y as f32 - corner).abs() < corner) || ((x as f32 - (size as f32 - corner)).abs() < corner && (y as f32 - corner).abs() < corner) || ((x as f32 - corner).abs() < corner && (y as f32 - (size as f32 - corner)).abs() < corner) || ((x as f32 - (size as f32 - corner)).abs() < corner && (y as f32 - (size as f32 - corner)).abs() < corner) || (x >= 48 && x < size - 48) || (y >= 48 && y < size - 48);
            if inside {
                let t = y as f32 / size as f32;
                let r = (139.0 + (109.0 - 139.0) * t) as u8;
                let g = (92.0 + (72.0 - 92.0) * t) as u8;
                let b = (246.0 + (201.0 - 246.0) * t) as u8;
                img.put_pixel(x, y, image::Rgba([r, g, b, 255]));
            }
        }
    }
    // White "P" from a 5x7 bitmap, scaled x12, centered.
    let glyph = [
        "11110",
        "10001",
        "10001",
        "11110",
        "10000",
        "10000",
        "10000",
    ];
    let scale = 18u32;
    let gw = 5 * scale;
    let gh = 7 * scale;
    let ox = (size - gw) / 2;
    let oy = (size - gh) / 2;
    for (row, line) in glyph.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            if ch == '1' {
                for dy in 0..scale {
                    for dx in 0..scale {
                        img.put_pixel(ox + col as u32 * scale + dx, oy + row as u32 * scale + dy, image::Rgba([255, 255, 255, 255]));
                    }
                }
            }
        }
    }
    img.save(out).expect("save icon");
    println!("icon written: {out}");
}
