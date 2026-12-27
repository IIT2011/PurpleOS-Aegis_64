//! Aegis3D Tile-Based Deferred / Forward+ Clusterer & Post-Processing Pipeline.
//!
//! Supports up to 8K (`8192x4320`) G-Buffer layouts, `16x16` screen-space tile
//! light culling, SSAO, Dual-Kawase Bloom, and a `Glassy3dCompositePass` that
//! hands off HDR/depth buffers cleanly to the Purple OS Glassy Engine.

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

pub const TILE_SIZE: u32 = 16;
pub const MAX_LIGHTS_PER_TILE: usize = 64;

#[derive(Copy, Clone, Debug)]
pub struct GBufferLayout {
    pub width: u32,
    pub height: u32,
    pub albedo_metallic_bytes: usize,
    pub normal_roughness_bytes: usize,
    pub depth_stencil_bytes: usize,
    pub emissive_hdr_bytes: usize,
}

impl GBufferLayout {
    /// Computes exact G-Buffer memory footprint for any resolution up to 8K+.
    pub fn for_resolution(width: u32, height: u32) -> Self {
        let px = (width as usize).saturating_mul(height as usize);
        Self {
            width,
            height,
            albedo_metallic_bytes: px.saturating_mul(4),   // RGBA8
            normal_roughness_bytes: px.saturating_mul(8),  // RGBA16F
            depth_stencil_bytes: px.saturating_mul(4),     // D24S8
            emissive_hdr_bytes: px.saturating_mul(8),      // RGBA16F
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.albedo_metallic_bytes
            .saturating_add(self.normal_roughness_bytes)
            .saturating_add(self.depth_stencil_bytes)
            .saturating_add(self.emissive_hdr_bytes)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct ScreenLightSphere {
    pub light_id: u32,
    pub center_x: f32,
    pub center_y: f32,
    pub radius_px: f32,
}

#[derive(Clone, Debug, Default)]
pub struct TileLightList {
    pub light_ids: Vec<u32>,
}

/// Screen-space `16x16` tile grid for Forward+ / Deferred tiled light culling.
pub struct TileGrid {
    pub tiles_x: u32,
    pub tiles_y: u32,
    pub tiles: Vec<TileLightList>,
}

impl TileGrid {
    pub fn new(width: u32, height: u32) -> Self {
        let tiles_x = width.div_ceil(TILE_SIZE).max(1);
        let tiles_y = height.div_ceil(TILE_SIZE).max(1);
        let total = (tiles_x as usize).saturating_mul(tiles_y as usize);
        Self {
            tiles_x,
            tiles_y,
            tiles: vec![TileLightList::default(); total],
        }
    }

    /// Assigns screen-space light bounding spheres to overlapping `16x16` tiles.
    pub fn cull_lights(&mut self, lights: &[ScreenLightSphere]) {
        for t in &mut self.tiles {
            t.light_ids.clear();
        }
        for l in lights {
            if l.radius_px <= 0.0 {
                continue;
            }
            let min_tx = (((l.center_x - l.radius_px).max(0.0)) as u32 / TILE_SIZE)
                .min(self.tiles_x - 1);
            let max_tx = (((l.center_x + l.radius_px).max(0.0)) as u32 / TILE_SIZE)
                .min(self.tiles_x - 1);
            let min_ty = (((l.center_y - l.radius_px).max(0.0)) as u32 / TILE_SIZE)
                .min(self.tiles_y - 1);
            let max_ty = (((l.center_y + l.radius_px).max(0.0)) as u32 / TILE_SIZE)
                .min(self.tiles_y - 1);

            for ty in min_ty..=max_ty {
                for tx in min_tx..=max_tx {
                    let idx = (ty * self.tiles_x + tx) as usize;
                    let list = &mut self.tiles[idx].light_ids;
                    if list.len() < MAX_LIGHTS_PER_TILE {
                        list.push(l.light_id);
                    }
                }
            }
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct SsaoConfig {
    pub sample_count: u8,
    pub radius_world: f32,
    pub bias: f32,
    pub intensity: f32,
}

impl Default for SsaoConfig {
    fn default() -> Self {
        Self {
            sample_count: 16,
            radius_world: 0.5,
            bias: 0.025,
            intensity: 1.15,
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct BloomChainConfig {
    pub mip_levels: u8,
    pub threshold_hdr: f32,
    pub knee: f32,
    pub intensity: f32,
}

impl Default for BloomChainConfig {
    fn default() -> Self {
        Self {
            mip_levels: 5,
            threshold_hdr: 1.0,
            knee: 0.5,
            intensity: 0.35,
        }
    }
}

/// Bridge descriptor connecting Aegis3D's HDR scene buffer into Purple OS Glassy Engine.
#[derive(Copy, Clone, Debug)]
pub struct Glassy3dCompositePass {
    pub scene_width: u32,
    pub scene_height: u32,
    pub gbuffer: GBufferLayout,
    pub ssao: SsaoConfig,
    pub bloom: BloomChainConfig,
    pub glassy_refraction_enabled: bool,
}

impl Glassy3dCompositePass {
    pub fn for_display(width: u32, height: u32, glassy_refraction_enabled: bool) -> Self {
        Self {
            scene_width: width,
            scene_height: height,
            gbuffer: GBufferLayout::for_resolution(width, height),
            ssao: SsaoConfig::default(),
            bloom: BloomChainConfig::default(),
            glassy_refraction_enabled,
        }
    }
}
