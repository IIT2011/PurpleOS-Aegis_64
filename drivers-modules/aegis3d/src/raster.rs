//! Deterministic software rasterizer used as the Aegis3D reference backend
//! and compositor fallback.  It consumes the same validated command/resource
//! model as hardware backends and executes portable shader IR.

use crate::shader::{
    execute, Fixed, InputKind, ShaderEnvironment, ShaderError, ShaderProgram, Vec4,
    MAX_SHADER_INPUTS, ONE,
};

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RasterVertex {
    pub position: Vec4,
    pub color: Vec4,
    pub uv: Vec4,
}

impl RasterVertex {
    pub const fn new(position: Vec4, color: Vec4, uv: Vec4) -> Self {
        Self {
            position,
            color,
            uv,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Opaque,
    Alpha,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RasterError {
    InvalidTarget,
    DegenerateTriangle,
    BehindCamera,
    Shader(ShaderError),
}

pub struct SoftwareTarget<'a> {
    pub color: &'a mut [u32],
    pub depth: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub viewport: Viewport,
}

impl<'a> SoftwareTarget<'a> {
    pub fn new(
        color: &'a mut [u32],
        depth: &'a mut [u32],
        width: u32,
        height: u32,
        stride: u32,
    ) -> Result<Self, RasterError> {
        if width == 0 || height == 0 || stride < width {
            return Err(RasterError::InvalidTarget);
        }
        let pixels = (stride as usize)
            .checked_mul(height as usize)
            .ok_or(RasterError::InvalidTarget)?;
        let depth_pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(RasterError::InvalidTarget)?;
        if color.len() < pixels || depth.len() < depth_pixels {
            return Err(RasterError::InvalidTarget);
        }
        Ok(Self {
            color,
            depth,
            width,
            height,
            stride,
            viewport: Viewport {
                x: 0,
                y: 0,
                width,
                height,
            },
        })
    }

    pub fn clear(&mut self, color: u32, depth: u32) {
        for row in 0..self.height as usize {
            let start = row * self.stride as usize;
            self.color[start..start + self.width as usize].fill(color);
        }
        self.depth[..(self.width as usize) * (self.height as usize)].fill(depth);
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    pub triangles: u64,
    pub rasterized: u64,
    pub pixels: u64,
    pub shaded: u64,
    pub depth_rejected: u64,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Texture<'a> {
    pub pixels: &'a [u32],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

impl<'a> Texture<'a> {
    pub fn new(pixels: &'a [u32], width: u32, height: u32, stride: u32) -> Option<Self> {
        if width == 0
            || height == 0
            || stride < width
            || pixels.len() < (stride as usize).checked_mul(height as usize)?
        {
            None
        } else {
            Some(Self {
                pixels,
                width,
                height,
                stride,
            })
        }
    }

    /// Bilinear sample with clamped coordinates.  `uv` is Q16.16 in [0, 1].
    pub fn sample_bilinear(&self, uv: Vec4) -> Vec4 {
        let u = uv.x.clamp(Fixed::ZERO, Fixed::ONE);
        let v = uv.y.clamp(Fixed::ZERO, Fixed::ONE);
        // Q16.16 multiply in i64 so large dimensions cannot overflow.
        let fx = (u.0 as i64) * self.width.saturating_sub(1) as i64;
        let fy = (v.0 as i64) * self.height.saturating_sub(1) as i64;
        let x0 = ((fx >> 16) as u32).min(self.width - 1);
        let y0 = ((fy >> 16) as u32).min(self.height - 1);
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = Fixed((fx & 0xffff) as i32);
        let ty = Fixed((fy & 0xffff) as i32);
        let p00 = texel_to_vec(self.texel(x0, y0));
        let p10 = texel_to_vec(self.texel(x1, y0));
        let p01 = texel_to_vec(self.texel(x0, y1));
        let p11 = texel_to_vec(self.texel(x1, y1));
        p00.mix(p10, tx).mix(p01.mix(p11, tx), ty)
    }

    fn texel(&self, x: u32, y: u32) -> u32 {
        // `Texture::new` guarantees stride * height fits a usize.
        self.pixels[y as usize * self.stride as usize + x as usize]
    }
}

fn texel_to_vec(pixel: u32) -> Vec4 {
    fn expand(v: u32) -> i32 {
        ((v as i32) << 8) | v as i32
    }
    Vec4::new(
        expand((pixel >> 16) & 0xff),
        expand((pixel >> 8) & 0xff),
        expand(pixel & 0xff),
        expand((pixel >> 24) & 0xff),
    )
}

fn vec_to_pixel(value: Vec4) -> u32 {
    fn channel(v: Fixed) -> u32 {
        let clamped = v.clamp(Fixed::ZERO, Fixed::ONE);
        (((clamped.0 as i64) * 255) / ONE as i64) as u32
    }
    (channel(value.w) << 24) | (channel(value.x) << 16) | (channel(value.y) << 8) | channel(value.z)
}

struct FragmentEnvironment<'a> {
    inputs: [Vec4; MAX_SHADER_INPUTS],
    texture: Option<Texture<'a>>,
}

impl ShaderEnvironment for FragmentEnvironment<'_> {
    fn input(&self, index: u8) -> Vec4 {
        self.inputs
            .get(index as usize)
            .copied()
            .unwrap_or(Vec4::ZERO)
    }

    fn sample_2d(&self, slot: u8, uv: Vec4) -> Option<Vec4> {
        if slot == 0 {
            self.texture.map(|texture| texture.sample_bilinear(uv))
        } else {
            None
        }
    }
}

#[inline]
fn edge(a: (i64, i64), b: (i64, i64), p: (i64, i64)) -> i64 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn project(vertex: RasterVertex, viewport: Viewport) -> Option<((i64, i64), Fixed, Fixed)> {
    if vertex.position.w.0 <= 0 {
        return None;
    }
    let inv_w = Fixed::ONE.div(vertex.position.w);
    let ndc_x = vertex.position.x.mul(inv_w);
    let ndc_y = vertex.position.y.mul(inv_w);
    let half_w = Fixed::from_int((viewport.width / 2) as i32);
    let half_h = Fixed::from_int((viewport.height / 2) as i32);
    let x = Fixed::from_int(viewport.x as i32).add(ndc_x.add(Fixed::ONE).mul(half_w));
    let y = Fixed::from_int(viewport.y as i32).add(Fixed::ONE.sub(ndc_y).mul(half_h));
    // Sub-pixel precision: keep Q16 coordinates for edge functions.
    Some((
        (x.0 as i64, y.0 as i64),
        inv_w,
        vertex.position.z.mul(inv_w),
    ))
}

/// Rasterize one triangle.  Vertices are in clip space; the fragment shader
/// receives interpolated color/uv/local-coordinate inputs according to its
/// declared input list.
#[allow(clippy::too_many_arguments)]
pub fn draw_triangle(
    target: &mut SoftwareTarget<'_>,
    v0: RasterVertex,
    v1: RasterVertex,
    v2: RasterVertex,
    shader: Option<&ShaderProgram>,
    texture: Option<Texture<'_>>,
    blend: BlendMode,
    stats: &mut DrawStats,
) -> Result<(), RasterError> {
    stats.triangles += 1;
    // `viewport` is public and may exceed the target; clamp it so pixel
    // indices stay inside the color/depth slices.
    let mut viewport = target.viewport;
    if viewport.x >= target.width || viewport.y >= target.height {
        return Err(RasterError::InvalidTarget);
    }
    viewport.width = viewport.width.min(target.width - viewport.x);
    viewport.height = viewport.height.min(target.height - viewport.y);
    if viewport.width == 0 || viewport.height == 0 {
        return Err(RasterError::InvalidTarget);
    }
    let (p0, iw0, z0) = project(v0, viewport).ok_or(RasterError::BehindCamera)?;
    let (p1, iw1, z1) = project(v1, viewport).ok_or(RasterError::BehindCamera)?;
    let (p2, iw2, z2) = project(v2, viewport).ok_or(RasterError::BehindCamera)?;

    let a = p0;
    let mut b = p1;
    let mut c = p2;
    let av = v0;
    let mut bv = v1;
    let mut cv = v2;
    let aiw = iw0;
    let mut biw = iw1;
    let mut ciw = iw2;
    let az = z0;
    let mut bz = z1;
    let mut cz = z2;
    let mut area = edge(a, b, c);
    if area < 0 {
        core::mem::swap(&mut b, &mut c);
        core::mem::swap(&mut bv, &mut cv);
        core::mem::swap(&mut biw, &mut ciw);
        core::mem::swap(&mut bz, &mut cz);
        area = -area;
    }
    if area == 0 {
        return Err(RasterError::DegenerateTriangle);
    }

    let min_x = (a.0.min(b.0).min(c.0) >> 16).max(0) as u32;
    let max_x = ((a.0.max(b.0).max(c.0) >> 16) as u32).min(viewport.width.saturating_sub(1));
    let min_y = (a.1.min(b.1).min(c.1) >> 16).max(0) as u32;
    let max_y = ((a.1.max(b.1).max(c.1) >> 16) as u32).min(viewport.height.saturating_sub(1));
    if min_x > max_x || min_y > max_y {
        return Ok(());
    }
    stats.rasterized += 1;

    for y in min_y..=max_y {
        let py = ((y as i64) << 16) + 0x8000;
        for x in min_x..=max_x {
            let px = ((x as i64) << 16) + 0x8000;
            let w0 = edge(b, c, (px, py));
            let w1 = edge(c, a, (px, py));
            let w2 = edge(a, b, (px, py));
            if w0 < 0 || w1 < 0 || w2 < 0 {
                continue;
            }
            let b0 = barycentric(w0, area);
            let b1 = barycentric(w1, area);
            let b2 = barycentric(w2, area);
            let perspective = b0.mul(aiw).add(b1.mul(biw)).add(b2.mul(ciw));
            if perspective.0 <= 0 {
                continue;
            }
            let inv_perspective = Fixed::ONE.div(perspective);
            let attrs = |v0: Vec4, v1: Vec4, v2: Vec4| -> Vec4 {
                let weighted = v0
                    .mul(Vec4::splat(b0.mul(aiw)))
                    .add(v1.mul(Vec4::splat(b1.mul(biw))))
                    .add(v2.mul(Vec4::splat(b2.mul(ciw))));
                weighted.mul(Vec4::splat(inv_perspective))
            };
            let color = attrs(av.color, bv.color, cv.color);
            let uv = attrs(av.uv, bv.uv, cv.uv);
            let z_ndc = b0
                .mul(az)
                .mul(aiw)
                .add(b1.mul(bz).mul(biw))
                .add(b2.mul(cz).mul(ciw))
                .mul(inv_perspective);
            let depth01 = z_ndc.add(Fixed::ONE).mul(Fixed::HALF);
            let depth = if depth01.0 <= 0 {
                0
            } else if depth01.0 >= ONE {
                u32::MAX
            } else {
                (((depth01.0 as u64) * u32::MAX as u64) / ONE as u64) as u32
            };
            let depth_index = (y as usize) * (target.width as usize) + x as usize;
            if depth >= target.depth[depth_index] {
                stats.depth_rejected += 1;
                continue;
            }

            let mut pixel_value = color;
            if let Some(program) = shader {
                let mut env = FragmentEnvironment {
                    inputs: [Vec4::ZERO; MAX_SHADER_INPUTS],
                    texture,
                };
                // `execute` validates input_count, but this loop runs first.
                for index in 0..(program.input_count as usize).min(MAX_SHADER_INPUTS) {
                    env.inputs[index] = match program.inputs[index].kind {
                        InputKind::Color | InputKind::Backdrop => color,
                        InputKind::Uv => uv,
                        InputKind::LocalCoord => Vec4::new(px as i32, py as i32, 0, ONE),
                        InputKind::Position => Vec4::new(px as i32, py as i32, z_ndc.0, ONE),
                        InputKind::Normal | InputKind::Instance | InputKind::WorkgroupId => {
                            Vec4::ZERO
                        }
                    };
                }
                pixel_value = execute(program, &env).map_err(RasterError::Shader)?;
            }

            let color_index = (y as usize) * (target.stride as usize) + x as usize;
            target.depth[depth_index] = depth;
            target.color[color_index] = match blend {
                BlendMode::Opaque => vec_to_pixel(pixel_value),
                BlendMode::Alpha => blend_over(target.color[color_index], pixel_value),
            };
            stats.pixels += 1;
            if shader.is_some() {
                stats.shaded += 1;
            }
        }
    }
    Ok(())
}

fn barycentric(edge_value: i64, area: i64) -> Fixed {
    Fixed((((edge_value as i128) << 16) / area as i128) as i32)
}

fn blend_over(destination: u32, source: Vec4) -> u32 {
    fn channel(v: Fixed) -> u32 {
        ((v.clamp(Fixed::ZERO, Fixed::ONE).0 as i64 * 255) / ONE as i64) as u32
    }
    let sa = channel(source.w);
    let inv = 255 - sa;
    let mix = |src: u32, dst: u32| -> u32 { (src * sa + dst * inv) / 255 };
    let sr = channel(source.x);
    let sg = channel(source.y);
    let sb = channel(source.z);
    let da = (destination >> 24) & 0xff;
    let dr = (destination >> 16) & 0xff;
    let dg = (destination >> 8) & 0xff;
    let db = destination & 0xff;
    let a = mix(sa, da);
    let r = mix(sr, dr);
    let g = mix(sg, dg);
    let b = mix(sb, db);
    (a << 24) | (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::{library, Instruction, ShaderOp, ShaderStage, Source, HALF};

    fn vertex(x: i32, y: i32, z: i32) -> RasterVertex {
        RasterVertex::new(
            Vec4::new(x, y, z, ONE),
            Vec4::new(ONE, 0, 0, ONE),
            Vec4::new(0, 0, 0, ONE),
        )
    }

    fn target<'a>(color: &'a mut [u32], depth: &'a mut [u32]) -> SoftwareTarget<'a> {
        SoftwareTarget::new(color, depth, 32, 32, 32).unwrap()
    }

    #[test]
    fn target_validation_rejects_short_buffers() {
        let mut color = [0u32; 4];
        let mut depth = [0u32; 4];
        assert_eq!(
            SoftwareTarget::new(&mut color, &mut depth, 32, 32, 32).err(),
            Some(RasterError::InvalidTarget)
        );
    }

    #[test]
    fn full_screen_triangle_writes_pixels() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let mut stats = DrawStats::default();
        draw_triangle(
            &mut t,
            vertex(-ONE, -ONE, 0),
            vertex(3 * ONE, -ONE, 0),
            vertex(-ONE, 3 * ONE, 0),
            None,
            None,
            BlendMode::Opaque,
            &mut stats,
        )
        .unwrap();
        assert!(stats.pixels > 900);
        assert_eq!(color[16 * 32 + 16], 0xffff_0000);
    }

    #[test]
    fn depth_test_rejects_far_triangle() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let mut stats = DrawStats::default();
        // NDC z = -1/2 -> nearer.
        let near = vertex(-ONE, -ONE, -ONE);
        draw_triangle(
            &mut t,
            RasterVertex {
                position: Vec4::new(-ONE, -ONE, -ONE, ONE),
                ..near
            },
            RasterVertex {
                position: Vec4::new(3 * ONE, -ONE, -ONE, ONE),
                ..near
            },
            RasterVertex {
                position: Vec4::new(-ONE, 3 * ONE, -ONE, ONE),
                ..near
            },
            None,
            None,
            BlendMode::Opaque,
            &mut stats,
        )
        .unwrap();
        let first = t.color[16 * 32 + 16];
        draw_triangle(
            &mut t,
            vertex(-ONE, -ONE, ONE),
            vertex(3 * ONE, -ONE, ONE),
            vertex(-ONE, 3 * ONE, ONE),
            None,
            None,
            BlendMode::Opaque,
            &mut stats,
        )
        .unwrap();
        assert_eq!(color[16 * 32 + 16], first);
        assert!(stats.depth_rejected > 0);
    }

    #[test]
    fn fragment_shader_executes_per_pixel() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let shader = library::solid_color(ShaderStage::Fragment);
        let mut stats = DrawStats::default();
        draw_triangle(
            &mut t,
            RasterVertex {
                color: Vec4::new(0, ONE, 0, ONE),
                ..vertex(-ONE, -ONE, 0)
            },
            RasterVertex {
                color: Vec4::new(0, ONE, 0, ONE),
                ..vertex(3 * ONE, -ONE, 0)
            },
            RasterVertex {
                color: Vec4::new(0, ONE, 0, ONE),
                ..vertex(-ONE, 3 * ONE, 0)
            },
            Some(&shader),
            None,
            BlendMode::Opaque,
            &mut stats,
        )
        .unwrap();
        assert!(stats.shaded > 900);
        assert_eq!(color[10 * 32 + 10], 0xff00_ff00);
    }

    #[test]
    fn invalid_shader_is_not_silently_ignored() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let mut shader = ShaderProgram::new(ShaderStage::Fragment);
        shader
            .push(Instruction::new(
                ShaderOp::Mov,
                1,
                Source::Register(2),
                Source::Constant(Vec4::ZERO),
                Source::Constant(Vec4::ZERO),
            ))
            .unwrap();
        shader.set_output(1);
        let mut stats = DrawStats::default();
        let result = draw_triangle(
            &mut t,
            vertex(-ONE, -ONE, 0),
            vertex(3 * ONE, -ONE, 0),
            vertex(-ONE, 3 * ONE, 0),
            Some(&shader),
            None,
            BlendMode::Opaque,
            &mut stats,
        );
        assert!(matches!(result, Err(RasterError::Shader(_))));
    }

    #[test]
    fn oversized_viewport_is_clamped_to_the_target() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        t.viewport = Viewport {
            x: 0,
            y: 0,
            width: 1 << 20,
            height: 1 << 20,
        };
        let mut stats = DrawStats::default();
        draw_triangle(
            &mut t,
            vertex(-ONE, -ONE, 0),
            vertex(3 * ONE, -ONE, 0),
            vertex(-ONE, 3 * ONE, 0),
            None,
            None,
            BlendMode::Opaque,
            &mut stats,
        )
        .unwrap();
        assert!(stats.pixels > 900);
    }

    #[test]
    fn oversized_input_count_is_an_error_not_a_panic() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let mut shader = library::solid_color(ShaderStage::Fragment);
        shader.input_count = MAX_SHADER_INPUTS as u8 + 4;
        let mut stats = DrawStats::default();
        let result = draw_triangle(
            &mut t,
            vertex(-ONE, -ONE, 0),
            vertex(3 * ONE, -ONE, 0),
            vertex(-ONE, 3 * ONE, 0),
            Some(&shader),
            None,
            BlendMode::Opaque,
            &mut stats,
        );
        assert!(matches!(
            result,
            Err(RasterError::Shader(ShaderError::InvalidInput))
        ));
    }

    #[test]
    fn degenerate_triangle_is_rejected() {
        let mut color = [0u32; 32 * 32];
        let mut depth = [u32::MAX; 32 * 32];
        let mut t = target(&mut color, &mut depth);
        let mut stats = DrawStats::default();
        assert_eq!(
            draw_triangle(
                &mut t,
                vertex(0, 0, 0),
                vertex(0, 0, 0),
                vertex(0, 0, 0),
                None,
                None,
                BlendMode::Opaque,
                &mut stats
            ),
            Err(RasterError::DegenerateTriangle)
        );
    }

    #[test]
    fn texture_sampling_is_bilinear_and_clamped() {
        let pixels = [0xffff_0000, 0xff00_ff00, 0xff00_00ff, 0xffff_ffff];
        let tex = Texture::new(&pixels, 2, 2, 2).unwrap();
        let center = tex.sample_bilinear(Vec4::new(HALF, HALF, 0, 0));
        assert!(center.x.0 > 0 && center.x.0 < ONE);
        let outside = tex.sample_bilinear(Vec4::new(-ONE, -ONE, 0, 0));
        assert_eq!(outside, texel_to_vec(pixels[0]));
    }

    #[test]
    fn alpha_blend_combines_source_and_destination() {
        let blended = blend_over(0xff00_0000, Vec4::new(0, 0, ONE, HALF));
        assert!(blended & 0xff > 0);
        assert!(blended >> 24 > 0);
    }
}
