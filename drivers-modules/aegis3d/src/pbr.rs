//! Aegis3D Physically-Based Rendering (PBR) Material & Lighting Engine.
//!
//! Pure `no_std` Cook-Torrance microfacet BRDF implementation:
//! - Trowbridge-Reitz GGX Normal Distribution Function (NDF)
//! - Smith-Schlick-GGX Geometry Shadowing/Masking
//! - Schlick Fresnel with metallic/dielectric F0 interpolation
//! - Clearcoat & Emissive energy terms
//! - ACES Filmic Tone Mapping & sRGB gamma encoding

pub const PI: f32 = core::f32::consts::PI;

#[derive(Copy, Clone, Debug, Default)]
pub struct Vec3f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3f {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, z: 0.0 };
    pub const ONE: Self = Self { x: 1.0, y: 1.0, z: 1.0 };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }

    #[inline]
    pub fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }

    #[inline]
    pub fn mul(self, o: Self) -> Self {
        Self::new(self.x * o.x, self.y * o.y, self.z * o.z)
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    #[inline]
    pub fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f32 {
        sqrtf_approx(self.length_sq())
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let len = self.length();
        if len > 1e-6 {
            self.scale(1.0 / len)
        } else {
            Self::new(0.0, 1.0, 0.0)
        }
    }

    #[inline]
    pub fn lerp(self, o: Self, t: f32) -> Self {
        let s = t.clamp(0.0, 1.0);
        Self::new(
            self.x + (o.x - self.x) * s,
            self.y + (o.y - self.y) * s,
            self.z + (o.z - self.z) * s,
        )
    }
}

/// Fast, deterministic `no_std` IEEE-754 square root (Newton-Raphson seeded via bit hack).
#[inline]
pub fn sqrtf_approx(x: f32) -> f32 {
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    let mut y = f32::from_bits(0x1fbd_1df5 + (x.to_bits() >> 1));
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y
}

#[derive(Copy, Clone, Debug)]
pub struct PbrMaterial {
    pub base_color: Vec3f,
    pub metallic: f32,
    pub roughness: f32,
    pub ao: f32,
    pub clearcoat: f32,
    pub emissive: Vec3f,
}

impl Default for PbrMaterial {
    fn default() -> Self {
        Self {
            base_color: Vec3f::new(0.58, 0.36, 0.92),
            metallic: 0.15,
            roughness: 0.35,
            ao: 1.0,
            clearcoat: 0.25,
            emissive: Vec3f::ZERO,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LightKind {
    Directional,
    Point,
    Spot,
}

#[derive(Copy, Clone, Debug)]
pub struct Light3D {
    pub kind: LightKind,
    pub position: Vec3f,
    pub direction: Vec3f,
    pub color: Vec3f,
    pub intensity: f32,
    pub range: f32,
    pub inner_cos: f32,
    pub outer_cos: f32,
}

/// Trowbridge-Reitz GGX normal distribution function.
#[inline]
pub fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let ndh2 = n_dot_h * n_dot_h;
    let denom = ndh2 * (a2 - 1.0) + 1.0;
    a2 / (PI * denom * denom).max(1e-6)
}

#[inline]
fn geometry_schlick_ggx(n_dot_v: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) * 0.125;
    n_dot_v / (n_dot_v * (1.0 - k) + k).max(1e-6)
}

/// Smith geometry shadowing-masking function.
#[inline]
pub fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    geometry_schlick_ggx(n_dot_v, roughness) * geometry_schlick_ggx(n_dot_l, roughness)
}

/// Schlick Fresnel reflectance approximation.
#[inline]
pub fn fresnel_schlick(cos_theta: f32, f0: Vec3f) -> Vec3f {
    let m = (1.0 - cos_theta).clamp(0.0, 1.0);
    let m2 = m * m;
    let m5 = m2 * m2 * m;
    Vec3f::new(
        f0.x + (1.0 - f0.x) * m5,
        f0.y + (1.0 - f0.y) * m5,
        f0.z + (1.0 - f0.z) * m5,
    )
}

/// Evaluates direct Cook-Torrance PBR radiance for a surface point and a slice of lights.
pub fn evaluate_pbr_direct(
    world_pos: Vec3f,
    normal: Vec3f,
    view_dir: Vec3f,
    mat: &PbrMaterial,
    lights: &[Light3D],
    ambient_radiance: Vec3f,
) -> Vec3f {
    let n = normal.normalize();
    let v = view_dir.normalize();
    let n_dot_v = n.dot(v).max(1e-4);
    let roughness = mat.roughness.clamp(0.04, 1.0);
    let metallic = mat.metallic.clamp(0.0, 1.0);
    let f0 = Vec3f::new(0.04, 0.04, 0.04).lerp(mat.base_color, metallic);

    let mut lo = Vec3f::ZERO;
    for light in lights {
        let (l_dir, attenuation) = match light.kind {
            LightKind::Directional => (light.direction.scale(-1.0).normalize(), 1.0),
            LightKind::Point => {
                let delta = light.position.sub(world_pos);
                let dist_sq = delta.length_sq().max(1e-4);
                let dist = sqrtf_approx(dist_sq);
                if light.range > 0.0 && dist > light.range {
                    continue;
                }
                let falloff = if light.range > 0.0 {
                    let ratio = (dist / light.range).clamp(0.0, 1.0);
                    let r2 = ratio * ratio;
                    let win = (1.0 - r2 * r2).max(0.0);
                    (win * win) / (dist_sq + 1.0)
                } else {
                    1.0 / (dist_sq + 1.0)
                };
                (delta.scale(1.0 / dist), falloff)
            }
            LightKind::Spot => {
                let delta = light.position.sub(world_pos);
                let dist_sq = delta.length_sq().max(1e-4);
                let dist = sqrtf_approx(dist_sq);
                if light.range > 0.0 && dist > light.range {
                    continue;
                }
                let l = delta.scale(1.0 / dist);
                let theta = l.dot(light.direction.scale(-1.0).normalize());
                let eps = (light.inner_cos - light.outer_cos).max(1e-4);
                let spot = ((theta - light.outer_cos) / eps).clamp(0.0, 1.0);
                (l, (spot * spot) / (dist_sq + 1.0))
            }
        };

        let n_dot_l = n.dot(l_dir).max(0.0);
        if n_dot_l <= 0.0 {
            continue;
        }
        let h = v.add(l_dir).normalize();
        let n_dot_h = n.dot(h).max(0.0);
        let h_dot_v = h.dot(v).max(0.0);

        let d = distribution_ggx(n_dot_h, roughness);
        let g = geometry_smith(n_dot_v, n_dot_l, roughness);
        let f = fresnel_schlick(h_dot_v, f0);

        let denom = (4.0 * n_dot_v * n_dot_l).max(1e-4);
        let specular = f.scale((d * g) / denom);

        let kd = Vec3f::new(1.0 - f.x, 1.0 - f.y, 1.0 - f.z).scale(1.0 - metallic);
        let diffuse = kd.mul(mat.base_color).scale(1.0 / PI);

        // Optional clearcoat specular lobe (glossy glass/lacquer layer)
        let clearcoat_term = if mat.clearcoat > 0.0 {
            let dc = distribution_ggx(n_dot_h, 0.08);
            let fc = 0.04 + 0.96 * {
                let m = (1.0 - h_dot_v).clamp(0.0, 1.0);
                m * m * m * m * m
            };
            mat.clearcoat * 0.25 * dc * fc
        } else {
            0.0
        };

        let radiance = light.color.scale(light.intensity * attenuation * n_dot_l);
        let brdf = diffuse
            .add(specular)
            .add(Vec3f::new(clearcoat_term, clearcoat_term, clearcoat_term));
        lo = lo.add(brdf.mul(radiance));
    }

    let ambient = ambient_radiance.mul(mat.base_color).scale(mat.ao);
    ambient.add(lo).add(mat.emissive)
}

/// Narkowicz ACES Filmic tone mapping curve (HDR linear -> [0, 1]).
#[inline]
pub fn aces_filmic_tonemap(c: Vec3f) -> Vec3f {
    #[inline]
    fn curve(x: f32) -> f32 {
        let a = 2.51;
        let b = 0.03;
        let c = 2.43;
        let d = 0.59;
        let e = 0.14;
        ((x * (a * x + b)) / (x * (c * x + d) + e)).clamp(0.0, 1.0)
    }
    Vec3f::new(curve(c.x), curve(c.y), curve(c.z))
}

/// Fast sRGB encoding (gamma ~2.2 via sqrt approximation) to 8-bit channel.
#[inline]
pub fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    // Approximate c^(1/2.2) closely using sqrt(c) blended with c
    let s = sqrtf_approx(c);
    let encoded = (s * 0.92 + c * 0.08).clamp(0.0, 1.0);
    (encoded * 255.0 + 0.5) as u8
}

/// Tone-maps linear HDR color and packs to XRGB8888 / ARGB8888.
#[inline]
pub fn pack_hdr_argb(hdr: Vec3f) -> u32 {
    let mapped = aces_filmic_tonemap(hdr);
    let r = linear_to_srgb_u8(mapped.x) as u32;
    let g = linear_to_srgb_u8(mapped.y) as u32;
    let b = linear_to_srgb_u8(mapped.z) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}
