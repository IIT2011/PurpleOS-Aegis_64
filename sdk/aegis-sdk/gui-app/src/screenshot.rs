//! Offscreen screenshot of the Studio UI (no display server needed).
//! Runs the real egui app for a few frames using `egui::Context`
//! directly, tessellates, CPU-rasterizes triangles with texture
//! sampling, and writes a PNG. Used for visual verification in
//! headless environments; normal GUI mode is unaffected.

use egui::epaint::Mesh;
use std::collections::HashMap;

struct CpuTexture {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}

fn image_to_rgba(image: &egui::epaint::ImageData) -> Vec<u8> {
    match image {
        egui::epaint::ImageData::Color(c) => c.pixels.iter().flat_map(|px| px.to_array()).collect(),
        egui::epaint::ImageData::Font(f) => f
            .pixels
            .iter()
            .flat_map(|&a| [255u8, 255, 255, (a.clamp(0.0, 1.0) * 255.0) as u8])
            .collect(),
    }
}

fn apply_delta(tex: &mut HashMap<egui::TextureId, CpuTexture>, delta: &egui::TexturesDelta) {
    for id in &delta.free {
        tex.remove(id);
    }
    for (id, image_delta) in &delta.set {
        let image = &image_delta.image;
        let (w, h) = (image.width(), image.height());
        let rgba = image_to_rgba(image);
        match image_delta.pos {
            None => {
                tex.insert(*id, CpuTexture { w, h, rgba });
            }
            Some([ox, oy]) => {
                if let Some(t) = tex.get_mut(id) {
                    for row in 0..h {
                        let src = row * w * 4;
                        let dst = ((oy + row) * t.w + ox) * 4;
                        let n = (w * 4).min(t.rgba.len().saturating_sub(dst));
                        if src + n <= rgba.len() && dst + n <= t.rgba.len() {
                            t.rgba[dst..dst + n].copy_from_slice(&rgba[src..src + n]);
                        }
                    }
                } else {
                    tex.insert(*id, CpuTexture { w, h, rgba });
                }
            }
        }
    }
}

fn sample(tex: &HashMap<egui::TextureId, CpuTexture>, id: egui::TextureId, uv: egui::Pos2) -> [u8; 4] {
    let Some(t) = tex.get(&id) else { return [0, 0, 0, 255] };
    let x = (uv.x * t.w as f32).floor().clamp(0.0, (t.w - 1) as f32) as usize;
    let y = (uv.y * t.h as f32).floor().clamp(0.0, (t.h - 1) as f32) as usize;
    let i = (y * t.w + x) * 4;
    [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2], t.rgba[i + 3]]
}

fn rasterize(
    framebuffer: &mut [u8],
    fb_w: usize,
    fb_h: usize,
    clipped: &[egui::epaint::ClippedPrimitive],
    textures: &HashMap<egui::TextureId, CpuTexture>,
    offset: egui::Vec2,
) {
    for clip_mesh in clipped {
        let mesh: &Mesh = match &clip_mesh.primitive {
            egui::epaint::Primitive::Mesh(m) => m,
            egui::epaint::Primitive::Callback(_) => continue,
        };
        let clip = clip_mesh.clip_rect;
        let min_x = clip.min.x.max(0.0).floor() as i32;
        let min_y = clip.min.y.max(0.0).floor() as i32;
        let max_x = clip.max.x.ceil() as i32;
        let max_y = clip.max.y.ceil() as i32;
        for tri in mesh.indices.chunks_exact(3) {
            let (v0, v1, v2) = (&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]);
            let (x0, y0) = (v0.pos.x + offset.x, v0.pos.y + offset.y);
            let (x1, y1) = (v1.pos.x + offset.x, v1.pos.y + offset.y);
            let (x2, y2) = (v2.pos.x + offset.x, v2.pos.y + offset.y);
            let bx0 = (x0.min(x1).min(x2).floor() as i32).max(min_x).max(0);
            let bx1 = (x0.max(x1).max(x2).ceil() as i32).min(max_x).min(fb_w as i32);
            let by0 = (y0.min(y1).min(y2).floor() as i32).max(min_y).max(0);
            let by1 = (y0.max(y1).max(y2).ceil() as i32).min(max_y).min(fb_h as i32);
            let denom = (y1 - y2) * (x0 - x2) + (x2 - x1) * (y0 - y2);
            if denom.abs() < f32::EPSILON {
                continue;
            }
            for py in by0..by1 {
                for px in bx0..bx1 {
                    let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = ((y1 - y2) * (cx - x2) + (x2 - x1) * (cy - y2)) / denom;
                    let w1 = ((y2 - y0) * (cx - x2) + (x0 - x2) * (cy - y2)) / denom;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let uv = egui::pos2(v0.uv.x * w0 + v1.uv.x * w1 + v2.uv.x * w2, v0.uv.y * w0 + v1.uv.y * w1 + v2.uv.y * w2);
                    let texel = sample(textures, mesh.texture_id, uv);
                    let color = [
                        (v0.color.r() as f32 * w0 + v1.color.r() as f32 * w1 + v2.color.r() as f32 * w2) / 255.0,
                        (v0.color.g() as f32 * w0 + v1.color.g() as f32 * w1 + v2.color.g() as f32 * w2) / 255.0,
                        (v0.color.b() as f32 * w0 + v1.color.b() as f32 * w1 + v2.color.b() as f32 * w2) / 255.0,
                        (v0.color.a() as f32 * w0 + v1.color.a() as f32 * w1 + v2.color.a() as f32 * w2) / 255.0,
                    ];
                    // Texel alpha is part of coverage (font glyphs especially);
                    // effective alpha = texel_alpha × vertex_alpha.
                    let srgb = [
                        (texel[0] as f32 / 255.0) * color[0],
                        (texel[1] as f32 / 255.0) * color[1],
                        (texel[2] as f32 / 255.0) * color[2],
                    ];
                    let a = (texel[3] as f32 / 255.0) * color[3];
                    let idx = ((py as usize) * fb_w + px as usize) * 4;
                    for c in 0..3 {
                        let dst = framebuffer[idx + c] as f32 / 255.0;
                        framebuffer[idx + c] = ((srgb[c] * a + dst * (1.0 - a)) * 255.0) as u8;
                    }
                    framebuffer[idx + 3] = 255;
                }
            }
        }
    }
}

/// Run the app offscreen for `frames` frames and write PNG.
/// Size: `$PURPLE_STUDIO_SCREENSHOT_SIZE=WxH`, else the configured
/// window size (no more fixed 1500×950).
pub fn capture(app: &mut crate::StudioApp, out_path: &str, frames: u32) -> Result<(), String> {
    let fallback = (
        app.settings.window_width.max(320.0) as usize,
        app.settings.window_height.max(240.0) as usize,
    );
    let (w, h) = std::env::var("PURPLE_STUDIO_SCREENSHOT_SIZE")
        .ok()
        .and_then(|v| {
            let mut it = v.split('x');
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .unwrap_or(fallback);
    let (w, h) = (w.max(16), h.max(16));
    let ctx = egui::Context::default();
    let mut textures: HashMap<egui::TextureId, CpuTexture> = HashMap::new();
    let mut framebuffer = vec![36u8; w * h * 4];
    // init framebuffer to dark clear with alpha 255
    for px in framebuffer.as_chunks_mut::<4>().0 {
        px[0] = 27; px[1] = 27; px[2] = 27; px[3] = 255;
    }
    let mut full_output = None;
    for _i in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32))),
            max_texture_side: Some(4096),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            app.ui(ctx);
        });
        std::thread::sleep(std::time::Duration::from_millis(250));
        apply_delta(&mut textures, &out.textures_delta);
        full_output = Some(out);
    }
    let Some(out) = full_output else { return Err("no frames rendered".into()) };
    if std::env::var("PURPLE_STUDIO_DEBUG_ATLAS").is_ok() {
        let atlas_dir = std::env::var("PURPLE_STUDIO_DEBUG_ATLAS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("purple-studio-atlas"));
        let _ = std::fs::create_dir_all(&atlas_dir);
        for (id, tex) in &textures {
            let inverted: Vec<u8> = tex.rgba.as_chunks::<4>().0.iter().flat_map(|px| { let a = px[3]; [255 - a, 255 - a, 255 - a, 255] }).collect();
            if let Some(img) = image::RgbaImage::from_raw(tex.w as u32, tex.h as u32, inverted) {
                let _ = img.save(atlas_dir.join(format!("atlas-{id:?}.png")));
                eprintln!("atlas saved {id:?}");
            }
        }
    }
    let clipped = ctx.tessellate(out.shapes, 1.0);
    rasterize(&mut framebuffer, w, h, &clipped, &textures, egui::Vec2::ZERO);
    let img = image::RgbaImage::from_raw(w as u32, h as u32, framebuffer).ok_or("image creation failed")?;
    img.save(out_path).map_err(|e| format!("save png: {e}"))?;
    Ok(())
}
