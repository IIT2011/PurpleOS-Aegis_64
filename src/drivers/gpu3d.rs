//! Clean-Room Pure Rust 3D Acceleration Pipeline (Aegis3D).
//!
//! Uses Q16.16 fixed-point integer arithmetic so Ring 0 execution never alters
//! userspace x87/SSE/AVX register state and requires zero external float libs.
//!
//! Features:
//! - Q16.16 3D math (`Vec2`, `Vec3`, `Vec4`, `Mat4`, perspective/ortho/look_at)
//! - Homogeneous 6-plane Sutherland-Hodgman frustum clipping
//! - Edge-function triangle rasterizer with perspective-correct interpolation
//! - 32-bit Z-buffer with configurable depth test/write and backface culling
//! - Shading modes: Wireframe, Flat, Gouraud, Blinn-Phong, Textured, TexturedLit, Toon, Normals
//! - Multi-light (ambient + directional + point) and linear distance fog
//! - Procedural 3D meshes (Cube, Cone, Sphere, Torus, Pyramid, Cylinder, Plane)
//! - Procedural 2D textures with Nearest/Bilinear filtering and Repeat/Clamp wrap
//! - Command batch executor, telemetry counters, and LFB/VBE presentation

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use crate::sync::Spinlock;

pub const ONE: i32 = 1 << 16; // 65536 (1.0 in Q16.16)
pub const HALF: i32 = 1 << 15;
pub const PI_FX: i32 = 205_887; // pi * 65536
pub const TWO_PI_FX: i32 = 411_775;

#[inline(always)]
pub const fn fx(int: i32) -> i32 {
    int << 16
}

#[inline(always)]
pub const fn fx_frac(num: i32, den: i32) -> i32 {
    if den == 0 {
        0
    } else {
        (((num as i64) << 16) / (den as i64)) as i32
    }
}

#[inline(always)]
pub const fn fx_mul(a: i32, b: i32) -> i32 {
    (((a as i64) * (b as i64)) >> 16) as i32
}

#[inline(always)]
pub const fn fx_div(a: i32, b: i32) -> i32 {
    if b == 0 {
        if a >= 0 { i32::MAX / 2 } else { i32::MIN / 2 }
    } else {
        (((a as i64) << 16) / (b as i64)) as i32
    }
}

/// Integer square root of a non-negative u64.
pub fn isqrt64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = 1u64 << ((64 - n.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + n / x) >> 1;
        if next >= x {
            return x;
        }
        x = next;
    }
}

#[inline(always)]
pub fn fx_sqrt(v: i32) -> i32 {
    if v <= 0 {
        0
    } else {
        isqrt64((v as u64) << 16) as i32
    }
}

/// Sine in Q16.16 where `angle` is in Q16.16 radians (using Bhaskara I approximation).
pub fn fx_sin(angle: i32) -> i32 {
    let mut a = angle % TWO_PI_FX;
    if a < 0 {
        a += TWO_PI_FX;
    }
    let neg = if a > PI_FX {
        a -= PI_FX;
        true
    } else {
        false
    };
    // Bhaskara I: sin(x) ~= 16x(pi - x) / (5*pi^2 - 4x(pi - x))
    let x_pi_x = fx_mul(a, PI_FX - a);
    let pi_sq = fx_mul(PI_FX, PI_FX);
    let num = 16i64 * (x_pi_x as i64);
    let den = (5i64 * (pi_sq as i64) - 4i64 * (x_pi_x as i64)).max(1);
    let val = ((num << 16) / den) as i32;
    if neg { -val } else { val }
}

#[inline]
pub fn fx_cos(angle: i32) -> i32 {
    fx_sin(angle + PI_FX / 2)
}

#[inline]
pub fn fx_deg(deg: i32) -> i32 {
    (((deg as i64) * (PI_FX as i64)) / 180) as i32
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vec2 {
    pub x: i32,
    pub y: i32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vec3 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl Vec3 {
    pub const ZERO: Self = Self { x: 0, y: 0, z: 0 };

    #[inline(always)]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    #[inline(always)]
    pub const fn add(self, o: Self) -> Self {
        Self::new(self.x.saturating_add(o.x), self.y.saturating_add(o.y), self.z.saturating_add(o.z))
    }

    #[inline(always)]
    pub const fn sub(self, o: Self) -> Self {
        Self::new(self.x.saturating_sub(o.x), self.y.saturating_sub(o.y), self.z.saturating_sub(o.z))
    }

    #[inline(always)]
    pub const fn scale(self, s: i32) -> Self {
        Self::new(fx_mul(self.x, s), fx_mul(self.y, s), fx_mul(self.z, s))
    }

    #[inline(always)]
    pub const fn dot(self, o: Self) -> i32 {
        (((self.x as i64) * (o.x as i64)
            + (self.y as i64) * (o.y as i64)
            + (self.z as i64) * (o.z as i64))
            >> 16) as i32
    }

    #[inline(always)]
    pub const fn cross(self, o: Self) -> Self {
        Self::new(
            (((self.y as i64) * (o.z as i64) - (self.z as i64) * (o.y as i64)) >> 16) as i32,
            (((self.z as i64) * (o.x as i64) - (self.x as i64) * (o.z as i64)) >> 16) as i32,
            (((self.x as i64) * (o.y as i64) - (self.y as i64) * (o.x as i64)) >> 16) as i32,
        )
    }

    pub fn normalize(self) -> Self {
        let len_sq = ((self.x as i64) * (self.x as i64)
            + (self.y as i64) * (self.y as i64)
            + (self.z as i64) * (self.z as i64)) as u64;
        if len_sq == 0 {
            return Self::new(0, ONE, 0);
        }
        let len = isqrt64(len_sq) as i64;
        if len == 0 {
            return Self::new(0, ONE, 0);
        }
        Self::new(
            (((self.x as i64) << 16) / len) as i32,
            (((self.y as i64) << 16) / len) as i32,
            (((self.z as i64) << 16) / len) as i32,
        )
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Vec4 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub w: i32,
}

impl Vec4 {
    #[inline(always)]
    pub const fn new(x: i32, y: i32, z: i32, w: i32) -> Self {
        Self { x, y, z, w }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Mat4 {
    pub m: [[i32; 4]; 4], // row-major Q16.16
}

impl Mat4 {
    pub const IDENTITY: Self = Self {
        m: [
            [ONE, 0, 0, 0],
            [0, ONE, 0, 0],
            [0, 0, ONE, 0],
            [0, 0, 0, ONE],
        ],
    };

    pub const ZERO: Self = Self { m: [[0; 4]; 4] };

    pub fn mul(&self, rhs: &Self) -> Self {
        let mut out = Self::ZERO;
        for r in 0..4 {
            for c in 0..4 {
                let mut acc = 0i64;
                for k in 0..4 {
                    acc += (self.m[r][k] as i64) * (rhs.m[k][c] as i64);
                }
                out.m[r][c] = (acc >> 16) as i32;
            }
        }
        out
    }

    #[inline]
    pub fn mul_vec4(&self, v: Vec4) -> Vec4 {
        let row = |r: usize| -> i32 {
            (((self.m[r][0] as i64) * (v.x as i64)
                + (self.m[r][1] as i64) * (v.y as i64)
                + (self.m[r][2] as i64) * (v.z as i64)
                + (self.m[r][3] as i64) * (v.w as i64))
                >> 16) as i32
        };
        Vec4::new(row(0), row(1), row(2), row(3))
    }

    #[inline]
    pub fn mul_dir3(&self, v: Vec3) -> Vec3 {
        let row = |r: usize| -> i32 {
            (((self.m[r][0] as i64) * (v.x as i64)
                + (self.m[r][1] as i64) * (v.y as i64)
                + (self.m[r][2] as i64) * (v.z as i64))
                >> 16) as i32
        };
        Vec3::new(row(0), row(1), row(2))
    }

    pub fn translate(x: i32, y: i32, z: i32) -> Self {
        let mut mat = Self::IDENTITY;
        mat.m[0][3] = x;
        mat.m[1][3] = y;
        mat.m[2][3] = z;
        mat
    }

    pub fn scale(sx: i32, sy: i32, sz: i32) -> Self {
        let mut mat = Self::ZERO;
        mat.m[0][0] = sx;
        mat.m[1][1] = sy;
        mat.m[2][2] = sz;
        mat.m[3][3] = ONE;
        mat
    }

    pub fn rotate_x(angle: i32) -> Self {
        let s = fx_sin(angle);
        let c = fx_cos(angle);
        let mut mat = Self::IDENTITY;
        mat.m[1][1] = c;
        mat.m[1][2] = -s;
        mat.m[2][1] = s;
        mat.m[2][2] = c;
        mat
    }

    pub fn rotate_y(angle: i32) -> Self {
        let s = fx_sin(angle);
        let c = fx_cos(angle);
        let mut mat = Self::IDENTITY;
        mat.m[0][0] = c;
        mat.m[0][2] = s;
        mat.m[2][0] = -s;
        mat.m[2][2] = c;
        mat
    }

    pub fn rotate_z(angle: i32) -> Self {
        let s = fx_sin(angle);
        let c = fx_cos(angle);
        let mut mat = Self::IDENTITY;
        mat.m[0][0] = c;
        mat.m[0][1] = -s;
        mat.m[1][0] = s;
        mat.m[1][1] = c;
        mat
    }

    pub fn perspective(fov_deg: i32, aspect_q16: i32, near_q16: i32, far_q16: i32) -> Self {
        let half_fov = fx_deg(fov_deg.clamp(15, 140)) / 2;
        let s = fx_sin(half_fov);
        let c = fx_cos(half_fov).max(1);
        let tan_half = fx_div(s, c).max(1);
        let f = fx_div(ONE, tan_half);
        let near = near_q16.max(ONE / 16);
        let far = far_q16.max(near + ONE);
        let nf = fx_div(ONE, near - far);

        let mut mat = Self::ZERO;
        mat.m[0][0] = fx_div(f, aspect_q16.max(ONE / 8));
        mat.m[1][1] = f;
        mat.m[2][2] = fx_mul(far + near, nf);
        mat.m[2][3] = fx_mul(2 * fx_mul(far, near), nf);
        mat.m[3][2] = -ONE;
        mat
    }

    pub fn ortho(left: i32, right: i32, bottom: i32, top: i32, near: i32, far: i32) -> Self {
        let mut mat = Self::IDENTITY;
        let rl = (right - left).max(1);
        let tb = (top - bottom).max(1);
        let fn_ = (far - near).max(1);
        mat.m[0][0] = fx_div(2 * ONE, rl);
        mat.m[1][1] = fx_div(2 * ONE, tb);
        mat.m[2][2] = fx_div(-2 * ONE, fn_);
        mat.m[0][3] = -fx_div(right + left, rl);
        mat.m[1][3] = -fx_div(top + bottom, tb);
        mat.m[2][3] = -fx_div(far + near, fn_);
        mat
    }

    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Self {
        let f = target.sub(eye).normalize();
        let s = f.cross(up).normalize();
        let u = s.cross(f);
        Self {
            m: [
                [s.x, s.y, s.z, -s.dot(eye)],
                [u.x, u.y, u.z, -u.dot(eye)],
                [-f.x, -f.y, -f.z, f.dot(eye)],
                [0, 0, 0, ONE],
            ],
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Vertex3D {
    pub pos: Vec3,
    pub normal: Vec3,
    pub u: i32, // Q16.16
    pub v: i32, // Q16.16
    pub color: u32,
}

impl Vertex3D {
    pub const fn new(pos: Vec3, normal: Vec3, u: i32, v: i32, color: u32) -> Self {
        Self {
            pos,
            normal,
            u,
            v,
            color,
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CullMode {
    None = 0,
    Back = 1,
    Front = 2,
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DepthFunc {
    Always = 0,
    Less = 1,
    LessEqual = 2,
    Greater = 3,
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Opaque = 0,
    Alpha = 1,
    Additive = 2,
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ShadeMode {
    Wireframe = 0,
    Flat = 1,
    Gouraud = 2,
    Phong = 3,
    Textured = 4,
    TexturedLit = 5,
    Toon = 6,
    Normals = 7,
}

impl ShadeMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Wireframe,
            1 => Self::Flat,
            2 => Self::Gouraud,
            3 => Self::Phong,
            4 => Self::Textured,
            5 => Self::TexturedLit,
            6 => Self::Toon,
            7 => Self::Normals,
            _ => Self::Phong,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SamplerFilter {
    Nearest,
    Bilinear,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WrapMode {
    Repeat,
    Clamp,
}

#[derive(Clone)]
pub struct Texture2D {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
    pub filter: SamplerFilter,
    pub wrap: WrapMode,
}

impl Texture2D {
    pub fn new(width: usize, height: usize, pixels: Vec<u32>) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            pixels,
            filter: SamplerFilter::Bilinear,
            wrap: WrapMode::Repeat,
        }
    }

    pub fn checkerboard(size: usize, c1: u32, c2: u32) -> Self {
        let size = size.clamp(8, 256);
        let mut pixels = vec![c1; size * size];
        let tile = (size / 8).max(1);
        for y in 0..size {
            for x in 0..size {
                if ((x / tile) + (y / tile)) % 2 == 1 {
                    pixels[y * size + x] = c2;
                }
            }
        }
        Self::new(size, size, pixels)
    }

    pub fn aurora_grid(size: usize) -> Self {
        let size = size.clamp(8, 256);
        let mut pixels = vec![0xFF140B24; size * size];
        for y in 0..size {
            for x in 0..size {
                let border = x % 16 == 0 || y % 16 == 0;
                if border {
                    pixels[y * size + x] = 0xFF9333EA;
                } else {
                    let r = (24 + (x * 120) / size) as u32;
                    let g = (14 + (y * 80) / size) as u32;
                    let b = (48 + ((x ^ y) * 140) / size) as u32;
                    pixels[y * size + x] = 0xFF00_0000 | (r << 16) | (g << 8) | b;
                }
            }
        }
        Self::new(size, size, pixels)
    }

    fn wrap_coord(&self, mut c: i32, limit: usize) -> usize {
        let lim = limit as i32;
        match self.wrap {
            WrapMode::Clamp => c.clamp(0, lim - 1) as usize,
            WrapMode::Repeat => {
                c %= lim;
                if c < 0 {
                    c += lim;
                }
                c as usize
            }
        }
    }

    pub fn sample(&self, u_fx: i32, v_fx: i32) -> u32 {
        if self.pixels.is_empty() {
            return 0xFFFF_FFFF;
        }
        let u_scaled = (u_fx as i64) * (self.width as i64);
        let v_scaled = (v_fx as i64) * (self.height as i64);
        let ix = (u_scaled >> 16) as i32;
        let iy = (v_scaled >> 16) as i32;
        if self.filter == SamplerFilter::Nearest {
            let x = self.wrap_coord(ix, self.width);
            let y = self.wrap_coord(iy, self.height);
            return self.pixels.get(y * self.width + x).copied().unwrap_or(0xFFFF_FFFF);
        }
        let fx_u = ((u_scaled & 0xFFFF) >> 8) as u32;
        let fx_v = ((v_scaled & 0xFFFF) >> 8) as u32;
        let x0 = self.wrap_coord(ix, self.width);
        let y0 = self.wrap_coord(iy, self.height);
        let x1 = self.wrap_coord(ix + 1, self.width);
        let y1 = self.wrap_coord(iy + 1, self.height);
        let c00 = self.pixels.get(y0 * self.width + x0).copied().unwrap_or(0xFFFF_FFFF);
        let c10 = self.pixels.get(y0 * self.width + x1).copied().unwrap_or(0xFFFF_FFFF);
        let c01 = self.pixels.get(y1 * self.width + x0).copied().unwrap_or(0xFFFF_FFFF);
        let c11 = self.pixels.get(y1 * self.width + x1).copied().unwrap_or(0xFFFF_FFFF);
        bilerp_argb(c00, c10, c01, c11, fx_u, fx_v)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Light {
    pub enabled: bool,
    pub directional: bool,
    pub pos_or_dir: Vec3,
    pub color: u32,
    pub intensity: i32, // Q16.16
}

impl Light {
    pub const OFF: Self = Self {
        enabled: false,
        directional: true,
        pos_or_dir: Vec3::new(0, ONE, 0),
        color: 0xFFFF_FFFF,
        intensity: ONE,
    };
}

#[derive(Clone, Debug)]
pub struct PipelineState {
    pub cull: CullMode,
    pub depth_func: DepthFunc,
    pub depth_write: bool,
    pub blend: BlendMode,
    pub shade: ShadeMode,
    pub ambient_color: u32,
    pub ambient_strength: i32, // Q16.16
    pub specular_strength: i32,
    pub shininess: u8,
    pub fog_enabled: bool,
    pub fog_color: u32,
    pub fog_start: i32,
    pub fog_end: i32,
    pub lights: [Light; 4],
}

impl Default for PipelineState {
    fn default() -> Self {
        let mut lights = [Light::OFF; 4];
        lights[0] = Light {
            enabled: true,
            directional: true,
            pos_or_dir: Vec3::new(HALF, ONE, ONE).normalize(),
            color: 0xFFFF_FAF0,
            intensity: ONE,
        };
        lights[1] = Light {
            enabled: true,
            directional: true,
            pos_or_dir: Vec3::new(-ONE, -HALF, HALF).normalize(),
            color: 0xFF93_33EA,
            intensity: HALF,
        };
        Self {
            cull: CullMode::Back,
            depth_func: DepthFunc::Less,
            depth_write: true,
            blend: BlendMode::Opaque,
            shade: ShadeMode::Phong,
            ambient_color: 0xFF38_2C58,
            ambient_strength: ONE / 4,
            specular_strength: ONE / 2,
            shininess: 16,
            fog_enabled: false,
            fog_color: 0xFF14_0B24,
            fog_start: fx(4),
            fog_end: fx(18),
            lights,
        }
    }
}

#[derive(Copy, Clone, Debug, Default)]
pub struct Gpu3dTelemetry {
    pub frames_rendered: u64,
    pub draw_calls: u64,
    pub tris_submitted: u64,
    pub tris_culled: u64,
    pub tris_clipped: u64,
    pub tris_rasterized: u64,
    pub pixels_shaded: u64,
    pub z_passed: u64,
    pub last_frame_ticks: u64,
}

#[derive(Copy, Clone)]
struct ClipVertex {
    clip: Vec4,
    world: Vec3,
    normal: Vec3,
    u: i32,
    v: i32,
    r: i32,
    g: i32,
    b: i32,
    a: i32,
}

impl ClipVertex {
    fn lerp(a: &Self, b: &Self, t: i32) -> Self {
        let mix = |x: i32, y: i32| -> i32 { x + fx_mul(y - x, t) };
        Self {
            clip: Vec4::new(
                mix(a.clip.x, b.clip.x),
                mix(a.clip.y, b.clip.y),
                mix(a.clip.z, b.clip.z),
                mix(a.clip.w, b.clip.w),
            ),
            world: Vec3::new(
                mix(a.world.x, b.world.x),
                mix(a.world.y, b.world.y),
                mix(a.world.z, b.world.z),
            ),
            normal: Vec3::new(
                mix(a.normal.x, b.normal.x),
                mix(a.normal.y, b.normal.y),
                mix(a.normal.z, b.normal.z),
            ),
            u: mix(a.u, b.u),
            v: mix(a.v, b.v),
            r: mix(a.r, b.r),
            g: mix(a.g, b.g),
            b: mix(a.b, b.b),
            a: mix(a.a, b.a),
        }
    }
}

#[derive(Copy, Clone)]
struct ScreenVertex {
    sx: i32, // Q16.16 screen pixels
    sy: i32,
    sz: i32, // 0..ONE depth
    inv_w: i32, // Q16.16 of 1/w
    world: Vec3,
    normal: Vec3,
    u: i32,
    v: i32,
    r: i32,
    g: i32,
    b: i32,
    a: i32,
}

pub struct Gpu3dContext {
    pub width: usize,
    pub height: usize,
    pub color: Vec<u32>,
    pub depth: Vec<i32>,
    pub telemetry: Gpu3dTelemetry,
}

impl Gpu3dContext {
    pub fn new(width: usize, height: usize) -> Self {
        let w = width.clamp(16, 1920);
        let h = height.clamp(16, 1080);
        let len = w * h;
        Self {
            width: w,
            height: h,
            color: vec![0xFF14_0B24; len],
            depth: vec![i32::MAX; len],
            telemetry: Gpu3dTelemetry::default(),
        }
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        let w = width.clamp(16, 1920);
        let h = height.clamp(16, 1080);
        if (w, h) != (self.width, self.height) {
            self.width = w;
            self.height = h;
            let len = w * h;
            self.color.resize(len, 0xFF14_0B24);
            self.depth.resize(len, i32::MAX);
        }
    }

    pub fn clear(&mut self, clear_color: u32) {
        self.color.fill(clear_color);
        self.depth.fill(i32::MAX);
    }

    pub fn present_to_lfb(&self, dst_x: usize, dst_y: usize) -> usize {
        crate::drivers::video::blit_rect(
            &self.color,
            dst_x,
            dst_y,
            self.width,
            self.height,
            self.width,
        )
    }

    pub fn draw_mesh(
        &mut self,
        vertices: &[Vertex3D],
        indices: &[u16],
        model: &Mat4,
        view: &Mat4,
        proj: &Mat4,
        cam_pos: Vec3,
        pipe: &PipelineState,
        tex: Option<&Texture2D>,
    ) {
        if vertices.is_empty() || indices.len() < 3 {
            return;
        }
        let mvp = proj.mul(&view.mul(model));
        self.telemetry.draw_calls = self.telemetry.draw_calls.saturating_add(1);

        for tri in indices.chunks_exact(3) {
            let (Some(v0), Some(v1), Some(v2)) = (
                vertices.get(tri[0] as usize),
                vertices.get(tri[1] as usize),
                vertices.get(tri[2] as usize),
            ) else {
                continue;
            };
            self.telemetry.tris_submitted = self.telemetry.tris_submitted.saturating_add(1);
            let cv = [
                self.transform_vertex(v0, model, &mvp),
                self.transform_vertex(v1, model, &mvp),
                self.transform_vertex(v2, model, &mvp),
            ];
            self.clip_and_rasterize(&cv, cam_pos, pipe, tex);
        }
    }

    fn transform_vertex(&self, v: &Vertex3D, model: &Mat4, mvp: &Mat4) -> ClipVertex {
        let p4 = Vec4::new(v.pos.x, v.pos.y, v.pos.z, ONE);
        let clip = mvp.mul_vec4(p4);
        let w4 = model.mul_vec4(p4);
        let world = Vec3::new(w4.x, w4.y, w4.z);
        let normal = model.mul_dir3(v.normal).normalize();
        ClipVertex {
            clip,
            world,
            normal,
            u: v.u,
            v: v.v,
            r: (((v.color >> 16) & 0xFF) as i32) << 8,
            g: (((v.color >> 8) & 0xFF) as i32) << 8,
            b: ((v.color & 0xFF) as i32) << 8,
            a: (((v.color >> 24) & 0xFF) as i32) << 8,
        }
    }

    fn clip_and_rasterize(
        &mut self,
        tri: &[ClipVertex; 3],
        cam_pos: Vec3,
        pipe: &PipelineState,
        tex: Option<&Texture2D>,
    ) {
        // Near plane clip: w >= eps and z + w >= 0
        let mut poly_a = [tri[0]; 12];
        poly_a[1] = tri[1];
        poly_a[2] = tri[2];
        let mut poly_b = [tri[0]; 12];
        let mut count = 3usize;

        for plane in 0..6 {
            let mut out = 0usize;
            for i in 0..count {
                let curr = poly_a[i];
                let prev = poly_a[(i + count - 1) % count];
                let dc = plane_dist(&curr.clip, plane);
                let dp = plane_dist(&prev.clip, plane);
                let c_in = dc >= 0;
                let p_in = dp >= 0;
                if c_in != p_in {
                    let denom = dp - dc;
                    let t = if denom == 0 { HALF } else { fx_div(dp, denom).clamp(0, ONE) };
                    if out < poly_b.len() {
                        poly_b[out] = ClipVertex::lerp(&prev, &curr, t);
                        out += 1;
                    }
                }
                if c_in && out < poly_b.len() {
                    poly_b[out] = curr;
                    out += 1;
                }
            }
            if out < 3 {
                self.telemetry.tris_culled = self.telemetry.tris_culled.saturating_add(1);
                return;
            }
            poly_a[..out].copy_from_slice(&poly_b[..out]);
            count = out;
        }
        if count > 3 {
            self.telemetry.tris_clipped = self.telemetry.tris_clipped.saturating_add(1);
        }

        let sv0 = self.project_vertex(&poly_a[0]);
        for i in 1..(count - 1) {
            let sv1 = self.project_vertex(&poly_a[i]);
            let sv2 = self.project_vertex(&poly_a[i + 1]);
            self.rasterize_triangle(&sv0, &sv1, &sv2, cam_pos, pipe, tex);
        }
    }

    fn project_vertex(&self, cv: &ClipVertex) -> ScreenVertex {
        let w = cv.clip.w.max(64);
        let inv_w = (((1i64) << 32) / (w as i64)).clamp(1, i32::MAX as i64) as i32;
        let ndc_x = fx_mul(cv.clip.x, inv_w);
        let ndc_y = fx_mul(cv.clip.y, inv_w);
        let ndc_z = fx_mul(cv.clip.z, inv_w);
        let half_w = (self.width as i32) << 15;
        let half_h = (self.height as i32) << 15;
        let sx = half_w + fx_mul(ndc_x, half_w);
        let sy = half_h - fx_mul(ndc_y, half_h);
        let sz = ((ndc_z + ONE) >> 1).clamp(0, ONE);
        ScreenVertex {
            sx,
            sy,
            sz,
            inv_w,
            world: cv.world,
            normal: cv.normal,
            u: cv.u,
            v: cv.v,
            r: cv.r,
            g: cv.g,
            b: cv.b,
            a: cv.a,
        }
    }

    fn rasterize_triangle(
        &mut self,
        v0: &ScreenVertex,
        v1: &ScreenVertex,
        v2: &ScreenVertex,
        cam_pos: Vec3,
        pipe: &PipelineState,
        tex: Option<&Texture2D>,
    ) {
        // Signed area in integer screen pixels (Q16.16 >> 16)
        let x0 = v0.sx >> 16;
        let y0 = v0.sy >> 16;
        let x1 = v1.sx >> 16;
        let y1 = v1.sy >> 16;
        let x2 = v2.sx >> 16;
        let y2 = v2.sy >> 16;

        let area = (x1 - x0) as i64 * (y2 - y0) as i64 - (y1 - y0) as i64 * (x2 - x0) as i64;
        if area == 0 {
            self.telemetry.tris_culled = self.telemetry.tris_culled.saturating_add(1);
            return;
        }
        // Note: screen Y goes down, so positive area = CW on screen = CCW in NDC (front face).
        let (a_v, b_v, c_v, pos_area) = match pipe.cull {
            CullMode::Back if area < 0 => {
                self.telemetry.tris_culled = self.telemetry.tris_culled.saturating_add(1);
                return;
            }
            CullMode::Front if area > 0 => {
                self.telemetry.tris_culled = self.telemetry.tris_culled.saturating_add(1);
                return;
            }
            _ if area < 0 => (v0, v2, v1, -area),
            _ => (v0, v1, v2, area),
        };

        if pipe.shade == ShadeMode::Wireframe {
            self.telemetry.tris_rasterized = self.telemetry.tris_rasterized.saturating_add(1);
            let col = pack_argb(
                (a_v.a >> 8).clamp(0, 255) as u32,
                (a_v.r >> 8).clamp(0, 255) as u32,
                (a_v.g >> 8).clamp(0, 255) as u32,
                (a_v.b >> 8).clamp(0, 255) as u32,
            );
            self.draw_screen_line(x0, y0, x1, y1, col);
            self.draw_screen_line(x1, y1, x2, y2, col);
            self.draw_screen_line(x2, y2, x0, y0, col);
            return;
        }

        let ax = a_v.sx >> 16;
        let ay = a_v.sy >> 16;
        let bx = b_v.sx >> 16;
        let by = b_v.sy >> 16;
        let cx = c_v.sx >> 16;
        let cy = c_v.sy >> 16;

        let min_x = ax.min(bx).min(cx).max(0);
        let max_x = ax.max(bx).max(cx).min(self.width as i32 - 1);
        let min_y = ay.min(by).min(cy).max(0);
        let max_y = ay.max(by).max(cy).min(self.height as i32 - 1);
        if min_x > max_x || min_y > max_y {
            return;
        }
        self.telemetry.tris_rasterized = self.telemetry.tris_rasterized.saturating_add(1);

        // Precompute flat or Gouraud lighting if selected
        let face_normal = b_v.world.sub(a_v.world).cross(c_v.world.sub(a_v.world)).normalize();
        let face_center = Vec3::new(
            (a_v.world.x + b_v.world.x + c_v.world.x) / 3,
            (a_v.world.y + b_v.world.y + c_v.world.y) / 3,
            (a_v.world.z + b_v.world.z + c_v.world.z) / 3,
        );
        let flat_lit = if pipe.shade == ShadeMode::Flat {
            shade_lighting(
                face_center,
                face_normal,
                cam_pos,
                (a_v.r + b_v.r + c_v.r) / 3,
                (a_v.g + b_v.g + c_v.g) / 3,
                (a_v.b + b_v.b + c_v.b) / 3,
                pipe,
            )
        } else {
            (0, 0, 0)
        };
        let gouraud_lit = if pipe.shade == ShadeMode::Gouraud {
            [
                shade_lighting(a_v.world, a_v.normal, cam_pos, a_v.r, a_v.g, a_v.b, pipe),
                shade_lighting(b_v.world, b_v.normal, cam_pos, b_v.r, b_v.g, b_v.b, pipe),
                shade_lighting(c_v.world, c_v.normal, cam_pos, c_v.r, c_v.g, c_v.b, pipe),
            ]
        } else {
            [(0, 0, 0); 3]
        };

        for py in min_y..=max_y {
            let row = (py as usize) * self.width;
            for px in min_x..=max_x {
                let w0 = edge_fn(bx, by, cx, cy, px, py);
                let w1 = edge_fn(cx, cy, ax, ay, px, py);
                let w2 = edge_fn(ax, ay, bx, by, px, py);
                if w0 < 0 || w1 < 0 || w2 < 0 {
                    continue;
                }

                // Z interpolation (linear in screen space)
                let z = ((w0 * (a_v.sz as i64) + w1 * (b_v.sz as i64) + w2 * (c_v.sz as i64))
                    / pos_area) as i32;
                let idx = row + px as usize;
                let z_ok = match pipe.depth_func {
                    DepthFunc::Always => true,
                    DepthFunc::Less => z < self.depth[idx],
                    DepthFunc::LessEqual => z <= self.depth[idx],
                    DepthFunc::Greater => z > self.depth[idx],
                };
                if !z_ok {
                    continue;
                }
                self.telemetry.z_passed = self.telemetry.z_passed.saturating_add(1);
                if pipe.depth_write {
                    self.depth[idx] = z;
                }

                // Perspective-correct weights
                let pw0 = w0 * (a_v.inv_w as i64);
                let pw1 = w1 * (b_v.inv_w as i64);
                let pw2 = w2 * (c_v.inv_w as i64);
                let psum = (pw0 + pw1 + pw2).max(1);

                let interp = |x: i32, y: i32, z: i32| -> i32 {
                    ((pw0 * (x as i64) + pw1 * (y as i64) + pw2 * (z as i64)) / psum) as i32
                };

                let mut alpha = (interp(a_v.a, b_v.a, c_v.a) >> 8).clamp(0, 255) as u32;
                let (mut rr, mut gg, mut bb) = match pipe.shade {
                    ShadeMode::Wireframe => (0, 0, 0),
                    ShadeMode::Flat => flat_lit,
                    ShadeMode::Gouraud => (
                        interp(gouraud_lit[0].0, gouraud_lit[1].0, gouraud_lit[2].0),
                        interp(gouraud_lit[0].1, gouraud_lit[1].1, gouraud_lit[2].1),
                        interp(gouraud_lit[0].2, gouraud_lit[1].2, gouraud_lit[2].2),
                    ),
                    ShadeMode::Normals => {
                        let n = Vec3::new(
                            interp(a_v.normal.x, b_v.normal.x, c_v.normal.x),
                            interp(a_v.normal.y, b_v.normal.y, c_v.normal.y),
                            interp(a_v.normal.z, b_v.normal.z, c_v.normal.z),
                        )
                        .normalize();
                        (
                            ((n.x + ONE) >> 1) >> 8,
                            ((n.y + ONE) >> 1) >> 8,
                            ((n.z + ONE) >> 1) >> 8,
                        )
                    }
                    ShadeMode::Textured => {
                        let u = interp(a_v.u, b_v.u, c_v.u);
                        let v = interp(a_v.v, b_v.v, c_v.v);
                        if let Some(t) = tex {
                            let tc = t.sample(u, v);
                            alpha = (alpha * ((tc >> 24) & 0xFF)) / 255;
                            (
                                ((tc >> 16) & 0xFF) as i32,
                                ((tc >> 8) & 0xFF) as i32,
                                (tc & 0xFF) as i32,
                            )
                        } else {
                            (
                                (interp(a_v.r, b_v.r, c_v.r) >> 8),
                                (interp(a_v.g, b_v.g, c_v.g) >> 8),
                                (interp(a_v.b, b_v.b, c_v.b) >> 8),
                            )
                        }
                    }
                    ShadeMode::Phong | ShadeMode::TexturedLit | ShadeMode::Toon => {
                        let wp = Vec3::new(
                            interp(a_v.world.x, b_v.world.x, c_v.world.x),
                            interp(a_v.world.y, b_v.world.y, c_v.world.y),
                            interp(a_v.world.z, b_v.world.z, c_v.world.z),
                        );
                        let n = Vec3::new(
                            interp(a_v.normal.x, b_v.normal.x, c_v.normal.x),
                            interp(a_v.normal.y, b_v.normal.y, c_v.normal.y),
                            interp(a_v.normal.z, b_v.normal.z, c_v.normal.z),
                        )
                        .normalize();
                        let (mut base_r, mut base_g, mut base_b) = (
                            interp(a_v.r, b_v.r, c_v.r),
                            interp(a_v.g, b_v.g, c_v.g),
                            interp(a_v.b, b_v.b, c_v.b),
                        );
                        if pipe.shade == ShadeMode::TexturedLit {
                            if let Some(t) = tex {
                                let tc = t.sample(interp(a_v.u, b_v.u, c_v.u), interp(a_v.v, b_v.v, c_v.v));
                                alpha = (alpha * ((tc >> 24) & 0xFF)) / 255;
                                base_r = (base_r * (((tc >> 16) & 0xFF) as i32)) / 255;
                                base_g = (base_g * (((tc >> 8) & 0xFF) as i32)) / 255;
                                base_b = (base_b * ((tc & 0xFF) as i32)) / 255;
                            }
                        }
                        let (lr, lg, lb) = shade_lighting(wp, n, cam_pos, base_r, base_g, base_b, pipe);
                        if pipe.shade == ShadeMode::Toon {
                            ((lr / 64) * 64 + 32, (lg / 64) * 64 + 32, (lb / 64) * 64 + 32)
                        } else {
                            (lr, lg, lb)
                        }
                    }
                };

                if pipe.fog_enabled && pipe.fog_end > pipe.fog_start {
                    let wp_z = (interp(a_v.world.z, b_v.world.z, c_v.world.z) - cam_pos.z).abs();
                    if wp_z > pipe.fog_start {
                        let f = fx_div(wp_z - pipe.fog_start, pipe.fog_end - pipe.fog_start).clamp(0, ONE);
                        let f_u = (f >> 8).clamp(0, 255);
                        let fr = ((pipe.fog_color >> 16) & 0xFF) as i32;
                        let fg = ((pipe.fog_color >> 8) & 0xFF) as i32;
                        let fb = (pipe.fog_color & 0xFF) as i32;
                        rr = rr + ((fr - rr) * f_u) / 255;
                        gg = gg + ((fg - gg) * f_u) / 255;
                        bb = bb + ((fb - bb) * f_u) / 255;
                    }
                }

                let src = pack_argb(
                    alpha,
                    rr.clamp(0, 255) as u32,
                    gg.clamp(0, 255) as u32,
                    bb.clamp(0, 255) as u32,
                );
                self.color[idx] = match pipe.blend {
                    BlendMode::Opaque => src | 0xFF00_0000,
                    BlendMode::Alpha => crate::compositor::blend::blend_pixels_coverage(src, self.color[idx]),
                    BlendMode::Additive => add_argb(src, self.color[idx]),
                };
                self.telemetry.pixels_shaded = self.telemetry.pixels_shaded.saturating_add(1);
            }
        }
    }

    pub fn draw_screen_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: u32) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        for _ in 0..4096 {
            if x0 >= 0 && y0 >= 0 && (x0 as usize) < self.width && (y0 as usize) < self.height {
                self.color[(y0 as usize) * self.width + (x0 as usize)] = color;
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }
}

#[inline(always)]
fn plane_dist(v: &Vec4, plane: usize) -> i32 {
    match plane {
        0 => v.w.saturating_add(v.x), // x >= -w
        1 => v.w.saturating_sub(v.x), // x <= w
        2 => v.w.saturating_add(v.y), // y >= -w
        3 => v.w.saturating_sub(v.y), // y <= w
        4 => v.w.saturating_add(v.z), // z >= -w
        _ => v.w.saturating_sub(v.z), // z <= w
    }
}

#[inline(always)]
const fn edge_fn(ax: i32, ay: i32, bx: i32, by: i32, cx: i32, cy: i32) -> i64 {
    (bx as i64 - ax as i64) * (cy as i64 - ay as i64)
        - (by as i64 - ay as i64) * (cx as i64 - ax as i64)
}

fn shade_lighting(
    world: Vec3,
    normal: Vec3,
    cam_pos: Vec3,
    base_r: i32, // 0..65536 (channel << 8)
    base_g: i32,
    base_b: i32,
    pipe: &PipelineState,
) -> (i32, i32, i32) {
    let br = base_r >> 8;
    let bg = base_g >> 8;
    let bb = base_b >> 8;

    let ar = (((pipe.ambient_color >> 16) & 0xFF) as i32 * (pipe.ambient_strength >> 8)) / 255;
    let ag = (((pipe.ambient_color >> 8) & 0xFF) as i32 * (pipe.ambient_strength >> 8)) / 255;
    let ab = ((pipe.ambient_color & 0xFF) as i32 * (pipe.ambient_strength >> 8)) / 255;

    let mut lit_r = (br * ar) / 255;
    let mut lit_g = (bg * ag) / 255;
    let mut lit_b = (bb * ab) / 255;
    let view_dir = cam_pos.sub(world).normalize();

    for light in &pipe.lights {
        if !light.enabled {
            continue;
        }
        let ldir = if light.directional {
            light.pos_or_dir
        } else {
            light.pos_or_dir.sub(world).normalize()
        };
        let ndotl = normal.dot(ldir).max(0);
        if ndotl == 0 {
            continue;
        }
        let factor = fx_mul(ndotl, light.intensity) >> 8;
        let lr = ((light.color >> 16) & 0xFF) as i32;
        let lg = ((light.color >> 8) & 0xFF) as i32;
        let lb = (light.color & 0xFF) as i32;
        lit_r += (br * lr * factor) / (255 * 255);
        lit_g += (bg * lg * factor) / (255 * 255);
        lit_b += (bb * lb * factor) / (255 * 255);

        if pipe.specular_strength > 0 {
            let half_vec = ldir.add(view_dir).normalize();
            let ndoth = normal.dot(half_vec).max(0);
            if ndoth > 0 {
                let mut spec = ndoth;
                let mut p = pipe.shininess.max(1);
                while p > 1 {
                    spec = fx_mul(spec, spec);
                    p >>= 1;
                }
                let s_amt = fx_mul(fx_mul(spec, pipe.specular_strength), light.intensity) >> 8;
                lit_r += (lr * s_amt) / 255;
                lit_g += (lg * s_amt) / 255;
                lit_b += (lb * s_amt) / 255;
            }
        }
    }
    (lit_r.clamp(0, 255), lit_g.clamp(0, 255), lit_b.clamp(0, 255))
}

#[inline(always)]
const fn pack_argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
    ((a & 0xFF) << 24) | ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

#[inline(always)]
fn add_argb(src: u32, dst: u32) -> u32 {
    let r = (((src >> 16) & 0xFF) + ((dst >> 16) & 0xFF)).min(255);
    let g = (((src >> 8) & 0xFF) + ((dst >> 8) & 0xFF)).min(255);
    let b = ((src & 0xFF) + (dst & 0xFF)).min(255);
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

#[inline]
fn bilerp_argb(c00: u32, c10: u32, c01: u32, c11: u32, tx: u32, ty: u32) -> u32 {
    let inv_x = 256 - tx;
    let inv_y = 256 - ty;
    let chan = |shift: u32| -> u32 {
        let a00 = (c00 >> shift) & 0xFF;
        let a10 = (c10 >> shift) & 0xFF;
        let a01 = (c01 >> shift) & 0xFF;
        let a11 = (c11 >> shift) & 0xFF;
        let top = a00 * inv_x + a10 * tx;
        let bot = a01 * inv_x + a11 * tx;
        ((top * inv_y + bot * ty) >> 16).min(255)
    };
    pack_argb(chan(24), chan(16), chan(8), chan(0))
}

/* =========================================================================
 * PROCEDURAL 3D MESH PRIMITIVES
 * ========================================================================= */

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MeshPrimitive {
    Cube = 0,
    Cone = 1,
    Sphere = 2,
    Torus = 3,
    Pyramid = 4,
    Cylinder = 5,
    Plane = 6,
}

impl MeshPrimitive {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Cube,
            1 => Self::Cone,
            2 => Self::Sphere,
            3 => Self::Torus,
            4 => Self::Pyramid,
            5 => Self::Cylinder,
            6 => Self::Plane,
            _ => Self::Cube,
        }
    }
}

pub fn build_primitive(kind: MeshPrimitive, base_color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    match kind {
        MeshPrimitive::Cube => build_cube(ONE, base_color),
        MeshPrimitive::Cone => build_cone(ONE, fx(2), 20, base_color),
        MeshPrimitive::Sphere => build_sphere(ONE, 12, 18, base_color),
        MeshPrimitive::Torus => build_torus(ONE, ONE / 3, 18, 12, base_color),
        MeshPrimitive::Pyramid => build_pyramid(ONE, base_color),
        MeshPrimitive::Cylinder => build_cylinder(ONE * 3 / 4, fx(2), 20, base_color),
        MeshPrimitive::Plane => build_plane(fx(4), 6, base_color),
    }
}

pub fn build_cube(half: i32, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let faces = [
        (Vec3::new(0, 0, ONE), [(-half, -half, half), (half, -half, half), (half, half, half), (-half, half, half)], color),
        (Vec3::new(0, 0, -ONE), [(half, -half, -half), (-half, -half, -half), (-half, half, -half), (half, half, -half)], 0xFF93_33EA),
        (Vec3::new(ONE, 0, 0), [(half, -half, half), (half, -half, -half), (half, half, -half), (half, half, half)], 0xFF38_BDF8),
        (Vec3::new(-ONE, 0, 0), [(-half, -half, -half), (-half, -half, half), (-half, half, half), (-half, half, -half)], 0xFF34_D399),
        (Vec3::new(0, ONE, 0), [(-half, half, half), (half, half, half), (half, half, -half), (-half, half, -half)], 0xFFF4_72B6),
        (Vec3::new(0, -ONE, 0), [(-half, -half, -half), (half, -half, -half), (half, -half, half), (-half, -half, half)], 0xFFFB_BF24),
    ];
    let mut verts = Vec::with_capacity(24);
    let mut idx = Vec::with_capacity(36);
    let uvs = [(0, 0), (ONE, 0), (ONE, ONE), (0, ONE)];
    for (fi, (n, corners, col)) in faces.into_iter().enumerate() {
        let base = (fi * 4) as u16;
        for (ci, (x, y, z)) in corners.into_iter().enumerate() {
            verts.push(Vertex3D::new(Vec3::new(x, y, z), n, uvs[ci].0, uvs[ci].1, col));
        }
        idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, idx)
}

pub fn build_pyramid(half: i32, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let apex = Vec3::new(0, half, 0);
    let bl = Vec3::new(-half, -half, half);
    let br = Vec3::new(half, -half, half);
    let tr = Vec3::new(half, -half, -half);
    let tl = Vec3::new(-half, -half, -half);
    let mut verts = Vec::with_capacity(16);
    let mut idx = Vec::with_capacity(18);
    let sides = [(bl, br, color), (br, tr, 0xFF38_BDF8), (tr, tl, 0xFF34_D399), (tl, bl, 0xFFF4_72B6)];
    for (p0, p1, col) in sides {
        let n = p1.sub(p0).cross(apex.sub(p0)).normalize();
        let b = verts.len() as u16;
        verts.push(Vertex3D::new(p0, n, 0, ONE, col));
        verts.push(Vertex3D::new(p1, n, ONE, ONE, col));
        verts.push(Vertex3D::new(apex, n, HALF, 0, 0xFFFF_FFFF));
        idx.extend_from_slice(&[b, b + 1, b + 2]);
    }
    let b = verts.len() as u16;
    let dn = Vec3::new(0, -ONE, 0);
    for (p, (u, v)) in [(tl, (0, 0)), (tr, (ONE, 0)), (br, (ONE, ONE)), (bl, (0, ONE))] {
        verts.push(Vertex3D::new(p, dn, u, v, color));
    }
    idx.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    (verts, idx)
}

pub fn build_cone(radius: i32, height: i32, segs: usize, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let segs = segs.clamp(6, 48);
    let half_h = height / 2;
    let mut verts = Vec::with_capacity(segs * 6);
    let mut idx = Vec::with_capacity(segs * 12);
    let bands = [(0, ONE, ONE / 3, 0xFFF0_7000), (ONE / 3, ONE * 2 / 3, ONE / 2, 0xFFF8_F8F8), (ONE * 2 / 3, ONE, ONE, color)];
    for (b_i, &(t0, t1, _w, band_col)) in bands.iter().enumerate() {
        let _ = b_i;
        let y0 = -half_h + fx_mul(height, t0);
        let y1 = -half_h + fx_mul(height, t1);
        let r0 = fx_mul(radius, ONE - t0);
        let r1 = fx_mul(radius, ONE - t1);
        for i in 0..segs {
            let a0 = ((i as i64) * (TWO_PI_FX as i64) / (segs as i64)) as i32;
            let a1 = (((i + 1) as i64) * (TWO_PI_FX as i64) / (segs as i64)) as i32;
            let (s0, c0) = (fx_sin(a0), fx_cos(a0));
            let (s1, c1) = (fx_sin(a1), fx_cos(a1));
            let p00 = Vec3::new(fx_mul(r0, c0), y0, fx_mul(r0, s0));
            let p10 = Vec3::new(fx_mul(r0, c1), y0, fx_mul(r0, s1));
            let p01 = Vec3::new(fx_mul(r1, c0), y1, fx_mul(r1, s0));
            let p11 = Vec3::new(fx_mul(r1, c1), y1, fx_mul(r1, s1));
            let n0 = Vec3::new(c0, HALF, s0).normalize();
            let n1 = Vec3::new(c1, HALF, s1).normalize();
            let base = verts.len() as u16;
            let u0 = fx_frac(i as i32, segs as i32);
            let u1 = fx_frac((i + 1) as i32, segs as i32);
            verts.push(Vertex3D::new(p00, n0, u0, t0, band_col));
            verts.push(Vertex3D::new(p10, n1, u1, t0, band_col));
            verts.push(Vertex3D::new(p11, n1, u1, t1, band_col));
            verts.push(Vertex3D::new(p01, n0, u0, t1, band_col));
            idx.extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
        }
    }
    (verts, idx)
}

pub fn build_cylinder(radius: i32, height: i32, segs: usize, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let segs = segs.clamp(6, 48);
    let half_h = height / 2;
    let mut verts = Vec::with_capacity((segs + 1) * 4);
    let mut idx = Vec::with_capacity(segs * 12);
    for i in 0..=segs {
        let a = ((i as i64) * (TWO_PI_FX as i64) / (segs as i64)) as i32;
        let (s, c) = (fx_sin(a), fx_cos(a));
        let n = Vec3::new(c, 0, s);
        let u = fx_frac(i as i32, segs as i32);
        verts.push(Vertex3D::new(Vec3::new(fx_mul(radius, c), -half_h, fx_mul(radius, s)), n, u, ONE, color));
        verts.push(Vertex3D::new(Vec3::new(fx_mul(radius, c), half_h, fx_mul(radius, s)), n, u, 0, color));
    }
    for i in 0..segs {
        let b = (i * 2) as u16;
        idx.extend_from_slice(&[b, b + 3, b + 2, b, b + 1, b + 3]);
    }
    (verts, idx)
}

pub fn build_sphere(radius: i32, rings: usize, sectors: usize, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let rings = rings.clamp(4, 24);
    let sectors = sectors.clamp(6, 36);
    let mut verts = Vec::with_capacity((rings + 1) * (sectors + 1));
    let mut idx = Vec::with_capacity(rings * sectors * 6);
    for r in 0..=rings {
        let phi = ((r as i64) * (PI_FX as i64) / (rings as i64)) as i32;
        let sp = fx_sin(phi);
        let cp = fx_cos(phi);
        let v = fx_frac(r as i32, rings as i32);
        for s in 0..=sectors {
            let theta = ((s as i64) * (TWO_PI_FX as i64) / (sectors as i64)) as i32;
            let st = fx_sin(theta);
            let ct = fx_cos(theta);
            let n = Vec3::new(fx_mul(sp, ct), cp, fx_mul(sp, st));
            let u = fx_frac(s as i32, sectors as i32);
            verts.push(Vertex3D::new(n.scale(radius), n, u, v, color));
        }
    }
    let stride = sectors + 1;
    for r in 0..rings {
        for s in 0..sectors {
            let a = (r * stride + s) as u16;
            let b = (a as usize + stride) as u16;
            idx.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (verts, idx)
}

pub fn build_torus(major: i32, minor: i32, rings: usize, sides: usize, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let rings = rings.clamp(6, 32);
    let sides = sides.clamp(6, 24);
    let mut verts = Vec::with_capacity((rings + 1) * (sides + 1));
    let mut idx = Vec::with_capacity(rings * sides * 6);
    for i in 0..=rings {
        let u = ((i as i64) * (TWO_PI_FX as i64) / (rings as i64)) as i32;
        let (su, cu) = (fx_sin(u), fx_cos(u));
        for j in 0..=sides {
            let v = ((j as i64) * (TWO_PI_FX as i64) / (sides as i64)) as i32;
            let (sv, cv) = (fx_sin(v), fx_cos(v));
            let ring_r = major + fx_mul(minor, cv);
            let pos = Vec3::new(fx_mul(ring_r, cu), fx_mul(minor, sv), fx_mul(ring_r, su));
            let n = Vec3::new(fx_mul(cv, cu), sv, fx_mul(cv, su)).normalize();
            verts.push(Vertex3D::new(
                pos,
                n,
                fx_frac(i as i32, rings as i32),
                fx_frac(j as i32, sides as i32),
                color,
            ));
        }
    }
    let stride = sides + 1;
    for i in 0..rings {
        for j in 0..sides {
            let a = (i * stride + j) as u16;
            let b = (a as usize + stride) as u16;
            idx.extend_from_slice(&[a, a + 1, b, a + 1, b + 1, b]);
        }
    }
    (verts, idx)
}

pub fn build_plane(size: i32, subdivs: usize, color: u32) -> (Vec<Vertex3D>, Vec<u16>) {
    let subdivs = subdivs.clamp(1, 16);
    let mut verts = Vec::with_capacity((subdivs + 1) * (subdivs + 1));
    let mut idx = Vec::with_capacity(subdivs * subdivs * 6);
    let half = size / 2;
    let n = Vec3::new(0, ONE, 0);
    for z in 0..=subdivs {
        let tz = fx_frac(z as i32, subdivs as i32);
        let pz = -half + fx_mul(size, tz);
        for x in 0..=subdivs {
            let tx = fx_frac(x as i32, subdivs as i32);
            let px = -half + fx_mul(size, tx);
            verts.push(Vertex3D::new(Vec3::new(px, 0, pz), n, tx, tz, color));
        }
    }
    let stride = subdivs + 1;
    for z in 0..subdivs {
        for x in 0..subdivs {
            let a = (z * stride + x) as u16;
            let b = (a as usize + stride) as u16;
            idx.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (verts, idx)
}

/* =========================================================================
 * GLOBAL 3D ENGINE STATE & SCENE RENDER DISPATCH
 * ========================================================================= */

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct RenderSceneParams {
    pub target_ptr: u64,
    pub width: u32,
    pub height: u32,
    pub primitive: u8,
    pub shade_mode: u8,
    pub texture_mode: u8, // 0=none, 1=checker, 2=aurora_grid
    pub flags: u8,        // bit 0: fog
    pub rot_x_deg: i32,
    pub rot_y_deg: i32,
    pub rot_z_deg: i32,
    pub cam_dist_q16: i32,
    pub base_color: u32,
    pub clear_color: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct Purple3dStats {
    pub frames_rendered: u64,
    pub draw_calls: u64,
    pub tris_submitted: u64,
    pub tris_culled: u64,
    pub tris_clipped: u64,
    pub tris_rasterized: u64,
    pub pixels_shaded: u64,
    pub z_passed: u64,
    pub last_frame_ticks: u64,
    pub backend_kind: u32,
    pub _reserved: u32,
}

pub struct Global3dRuntime {
    pub ctx: Gpu3dContext,
    pub checker_tex: Texture2D,
    pub aurora_tex: Texture2D,
}

impl Global3dRuntime {
    fn new() -> Self {
        Self {
            ctx: Gpu3dContext::new(320, 240),
            checker_tex: Texture2D::checkerboard(64, 0xFFE2_E8F0, 0xFF6D_28D9),
            aurora_tex: Texture2D::aurora_grid(64),
        }
    }

    fn render_with_mesh(
        &mut self,
        p: &RenderSceneParams,
        verts: &[Vertex3D],
        indices: &[u16],
    ) -> &[u32] {
        let start = crate::drivers::pit::get_ticks();
        let w = (p.width as usize).clamp(32, 800);
        let h = (p.height as usize).clamp(32, 600);
        self.ctx.resize(w, h);
        self.ctx.clear(p.clear_color);

        let cam_dist = if p.cam_dist_q16 > ONE / 2 { p.cam_dist_q16 } else { fx(4) };
        let cam_pos = Vec3::new(0, ONE / 2, cam_dist);
        let view = Mat4::look_at(cam_pos, Vec3::ZERO, Vec3::new(0, ONE, 0));
        let aspect = fx_frac(w as i32, h as i32);
        let proj = Mat4::perspective(60, aspect, ONE / 4, fx(64));
        let model = Mat4::rotate_y(fx_deg(p.rot_y_deg))
            .mul(&Mat4::rotate_x(fx_deg(p.rot_x_deg)))
            .mul(&Mat4::rotate_z(fx_deg(p.rot_z_deg)));

        let mut pipe = PipelineState::default();
        pipe.shade = ShadeMode::from_u8(p.shade_mode);
        pipe.fog_enabled = (p.flags & 1) != 0;
        pipe.fog_color = p.clear_color;

        let tex = match p.texture_mode {
            1 => Some(&self.checker_tex),
            2 => Some(&self.aurora_tex),
            _ => None,
        };
        self.ctx.draw_mesh(verts, indices, &model, &view, &proj, cam_pos, &pipe, tex);

        self.ctx.telemetry.frames_rendered = self.ctx.telemetry.frames_rendered.saturating_add(1);
        self.ctx.telemetry.last_frame_ticks = crate::drivers::pit::get_ticks().saturating_sub(start);
        &self.ctx.color
    }

    pub fn render_params(&mut self, p: &RenderSceneParams) -> &[u32] {
        let base_col = if p.base_color == 0 { 0xFFC0_84FC } else { p.base_color };
        let (verts, idx) = build_primitive(MeshPrimitive::from_u8(p.primitive), base_col);
        self.render_with_mesh(p, &verts, &idx)
    }

    pub fn render_custom(
        &mut self,
        p: &RenderSceneParams,
        verts: &[Vertex3D],
        indices: &[u16],
    ) -> &[u32] {
        self.render_with_mesh(p, verts, indices)
    }
}

pub static GPU3D_RUNTIME: Spinlock<Option<Global3dRuntime>> = Spinlock::new(None);

pub fn init() {
    // Bring up the hardware-independent Aegis3D service after the low-level
    // GPU probes have run.  It reports software fallback unless a backend has
    // genuinely verified acceleration.
    crate::drivers::aegis3d::init();
    let mut guard = GPU3D_RUNTIME.lock();
    if guard.is_none() {
        *guard = Some(Global3dRuntime::new());
    }
}

pub fn with_rendered_scene<R>(
    params: &RenderSceneParams,
    f: impl FnOnce(&[u32]) -> R,
) -> R {
    let mut guard = GPU3D_RUNTIME.lock();
    let rt = guard.get_or_insert_with(Global3dRuntime::new);
    let pixels = rt.render_params(params);
    f(pixels)
}

pub fn with_rendered_custom<R>(
    params: &RenderSceneParams,
    verts: &[Vertex3D],
    indices: &[u16],
    f: impl FnOnce(&[u32]) -> R,
) -> R {
    let mut guard = GPU3D_RUNTIME.lock();
    let rt = guard.get_or_insert_with(Global3dRuntime::new);
    let pixels = rt.render_custom(params, verts, indices);
    f(pixels)
}

pub fn render_to_framebuffer(params: &RenderSceneParams, dst_x: usize, dst_y: usize) -> usize {
    let mut guard = GPU3D_RUNTIME.lock();
    let rt = guard.get_or_insert_with(Global3dRuntime::new);
    let _ = rt.render_params(params);
    rt.ctx.present_to_lfb(dst_x, dst_y)
}

pub fn get_stats() -> Purple3dStats {
    let guard = GPU3D_RUNTIME.lock();
    let t = guard.as_ref().map(|r| r.ctx.telemetry).unwrap_or_default();
    Purple3dStats {
        frames_rendered: t.frames_rendered,
        draw_calls: t.draw_calls,
        tris_submitted: t.tris_submitted,
        tris_culled: t.tris_culled,
        tris_clipped: t.tris_clipped,
        tris_rasterized: t.tris_rasterized,
        pixels_shaded: t.pixels_shaded,
        z_passed: t.z_passed,
        last_frame_ticks: t.last_frame_ticks,
        backend_kind: if crate::drivers::gpu_accel::is_available() { 1 } else { 0 },
        _reserved: 0,
    }
}

pub fn run_benchmark() -> Purple3dStats {
    let mut guard = GPU3D_RUNTIME.lock();
    let rt = guard.get_or_insert_with(Global3dRuntime::new);
    for i in 0..8 {
        let params = RenderSceneParams {
            target_ptr: 0,
            width: 320,
            height: 240,
            primitive: (i % 6) as u8,
            shade_mode: ShadeMode::Phong as u8,
            texture_mode: if i % 2 == 0 { 2 } else { 1 },
            flags: 1,
            rot_x_deg: i * 18,
            rot_y_deg: i * 33,
            rot_z_deg: i * 9,
            cam_dist_q16: fx(4),
            base_color: 0xFFC0_84FC,
            clear_color: 0xFF14_0B24,
        };
        let _ = rt.render_params(&params);
    }
    drop(guard);
    get_stats()
}
