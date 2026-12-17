//! Stable compositor integration contract for Aegis3D.
//!
//! This module is intentionally independent of any particular desktop
//! framework.  It describes surfaces, presentation, damage, frame scheduling,
//! blur chains and backend truthfulness.  A compositor consumes it; Aegis3D
//! never imports the compositor.

use crate::abi::{FenceId, PixelFormat, StatusCode, SurfaceId};
use crate::capability::feature;
use crate::driver::{AccelerationLevel, BackendStatus};

pub const COMPOSITOR_CONTRACT_VERSION: u32 = 1;
pub const MAX_FRAMES: usize = 3;
pub const MAX_BLUR_LEVELS: u8 = 6;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum AlphaMode {
    #[default]
    Opaque = 0,
    Premultiplied = 1,
    Straight = 2,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum ColorSpace {
    #[default]
    Srgb = 0,
    Linear = 1,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct SurfaceDesc {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    pub alpha: AlphaMode,
    pub color_space: ColorSpace,
    pub usage: u32,
}

impl SurfaceDesc {
    pub fn validate(&self) -> Result<(), StatusCode> {
        if self.width == 0
            || self.height == 0
            || self.format == PixelFormat::Invalid
            || self.format.is_depth()
        {
            return Err(StatusCode::InvalidArgument);
        }
        let min_stride = self
            .width
            .checked_mul(self.format.bytes_per_pixel())
            .ok_or(StatusCode::OutOfRange)?;
        if self.stride < min_stride {
            return Err(StatusCode::OutOfRange);
        }
        self.height
            .checked_mul(self.stride)
            .ok_or(StatusCode::OutOfRange)?;
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    pub const FULL: Self = Self {
        x: 0,
        y: 0,
        width: u32::MAX,
        height: u32::MAX,
    };

    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn empty() -> Self {
        Self::new(0, 0, 0, 0)
    }

    pub fn intersect(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self
            .x
            .saturating_add(self.width)
            .min(other.x.saturating_add(other.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .min(other.y.saturating_add(other.height));
        if right <= x || bottom <= y {
            Self::empty()
        } else {
            Self::new(x, y, right - x, bottom - y)
        }
    }

    pub fn clamp(self, width: u32, height: u32) -> Self {
        self.intersect(Self::new(0, 0, width, height))
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let bottom = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self::new(x, y, right - x, bottom - y)
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub sequence: u64,
    pub surface: SurfaceId,
    pub fence: FenceId,
    pub damage: DamageRect,
    pub alpha: AlphaMode,
    pub queued_tick: u64,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub queued: u32,
    pub in_flight: u32,
    pub presented: u64,
    pub dropped: u64,
    pub rejected: u64,
}

/// Bounded producer/consumer queue with double- or triple-buffer depth.
/// Presentation is asynchronous; no path busy-waits for a fence.
pub struct FrameScheduler {
    capacity: u8,
    queued: [Option<Frame>; MAX_FRAMES],
    in_flight: [Option<Frame>; MAX_FRAMES],
    queued_count: u8,
    in_flight_count: u8,
    next_sequence: u64,
    presented: u64,
    dropped: u64,
    rejected: u64,
}

impl FrameScheduler {
    pub fn new(buffers: u8) -> Result<Self, StatusCode> {
        if !(2..=3).contains(&buffers) {
            return Err(StatusCode::InvalidArgument);
        }
        Ok(Self {
            capacity: buffers,
            queued: [None; MAX_FRAMES],
            in_flight: [None; MAX_FRAMES],
            queued_count: 0,
            in_flight_count: 0,
            next_sequence: 1,
            presented: 0,
            dropped: 0,
            rejected: 0,
        })
    }

    pub const fn capacity(&self) -> u8 {
        self.capacity
    }

    pub fn enqueue(
        &mut self,
        surface: SurfaceId,
        fence: FenceId,
        damage: DamageRect,
        tick: u64,
    ) -> Result<u64, StatusCode> {
        if !surface.is_valid() {
            self.rejected = self.rejected.saturating_add(1);
            return Err(StatusCode::InvalidArgument);
        }
        if self.queued_count.saturating_add(self.in_flight_count) >= self.capacity {
            self.rejected = self.rejected.saturating_add(1);
            return Err(StatusCode::Busy);
        }
        let slot = self
            .queued
            .iter()
            .position(|f| f.is_none())
            .ok_or(StatusCode::OutOfMemory)?;
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.queued[slot] = Some(Frame {
            sequence,
            surface,
            fence,
            damage,
            alpha: AlphaMode::Opaque,
            queued_tick: tick,
        });
        self.queued_count += 1;
        Ok(sequence)
    }

    /// Move the oldest queued frame to the display engine.  At least one
    /// buffer must remain free for the producer unless the queue is draining.
    pub fn dequeue_for_present(&mut self) -> Option<Frame> {
        if self.in_flight_count as u16 >= self.capacity.saturating_sub(1) as u16 {
            return None;
        }
        let slot = self.queued.iter().position(|f| f.is_some())?;
        let frame = self.queued[slot].take()?;
        self.queued_count -= 1;
        let flight = self.in_flight.iter().position(|f| f.is_none())?;
        self.in_flight[flight] = Some(frame);
        self.in_flight_count += 1;
        Some(frame)
    }

    pub fn complete(&mut self, fence: FenceId) -> Result<u64, StatusCode> {
        let slot = self
            .in_flight
            .iter()
            .position(|f| f.is_some_and(|f| f.fence == fence))
            .ok_or(StatusCode::InvalidHandle)?;
        let frame = self.in_flight[slot]
            .take()
            .ok_or(StatusCode::InvalidHandle)?;
        self.in_flight_count -= 1;
        self.presented = self.presented.saturating_add(1);
        Ok(frame.sequence)
    }

    pub fn drop_oldest(&mut self) -> bool {
        if let Some(slot) = self.queued.iter().position(|f| f.is_some()) {
            self.queued[slot] = None;
            self.queued_count -= 1;
            self.dropped = self.dropped.saturating_add(1);
            true
        } else {
            false
        }
    }

    pub const fn stats(&self) -> FrameStats {
        FrameStats {
            queued: self.queued_count as u32,
            in_flight: self.in_flight_count as u32,
            presented: self.presented,
            dropped: self.dropped,
            rejected: self.rejected,
        }
    }
}

/// Coarse 100 Hz frame pacer.  It never sleeps or spins; the caller decides
/// how to wait.
#[derive(Copy, Clone, Debug)]
pub struct FramePacer {
    refresh_hz: u16,
    period_q16: u32,
    next_q16: u64,
}

impl FramePacer {
    pub fn new(refresh_hz: u16, now_tick: u64) -> Result<Self, StatusCode> {
        if !(24..=480).contains(&refresh_hz) {
            return Err(StatusCode::InvalidArgument);
        }
        let period_q16 = ((100u32) << 16) / refresh_hz as u32;
        Ok(Self {
            refresh_hz,
            period_q16,
            next_q16: (now_tick << 16).saturating_add(period_q16 as u64),
        })
    }

    pub const fn refresh_hz(&self) -> u16 {
        self.refresh_hz
    }

    pub const fn period_q16(&self) -> u32 {
        self.period_q16
    }

    pub fn should_present(&self, tick: u64) -> bool {
        (tick << 16) >= self.next_q16
    }

    /// Advance to the next refresh boundary, skipping missed intervals so a
    /// late frame does not cause a burst of catch-up presentations.
    pub fn on_presented(&mut self, tick: u64) {
        let now = tick << 16;
        self.next_q16 = self.next_q16.saturating_add(self.period_q16 as u64);
        while self.next_q16 <= now {
            self.next_q16 = self.next_q16.saturating_add(self.period_q16 as u64);
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct BackendCapabilities {
    pub contract_version: u32,
    pub backend: u32,
    pub accelerated: u32,
    pub render_to_texture: u32,
    pub texture_sampling: u32,
    pub alpha_blend: u32,
    pub blur_chain: u32,
    pub sdf_rounded_rect: u32,
    pub refraction: u32,
    pub chromatic_dispersion: u32,
    pub gpu_virtual_address: u32,
    pub dedicated_memory: u32,
    pub max_texture_2d: u32,
    pub max_render_target: u32,
}

impl BackendCapabilities {
    pub fn from_status(status: BackendStatus) -> Self {
        let c = status.capabilities;
        let accelerated = status.hardware_accelerated();
        Self {
            contract_version: COMPOSITOR_CONTRACT_VERSION,
            backend: status.kind as u32,
            accelerated: u32::from(accelerated),
            render_to_texture: u32::from(c.supports(feature::RENDER_TARGET)),
            texture_sampling: u32::from(c.supports(feature::TEXTURE_SAMPLING)),
            alpha_blend: u32::from(c.supports(feature::ALPHA_BLEND)),
            blur_chain: u32::from(c.supports(feature::BLUR_CHAIN)),
            sdf_rounded_rect: u32::from(c.supports(feature::SDF_ROUNDED_RECT)),
            refraction: u32::from(c.supports(feature::REFRACTION)),
            chromatic_dispersion: u32::from(c.supports(feature::CHROMATIC_DISPERSION)),
            gpu_virtual_address: u32::from(c.supports(feature::GPU_VIRTUAL_ADDRESS)),
            dedicated_memory: u32::from(c.supports(feature::DEDICATED_MEMORY)),
            max_texture_2d: c.max_texture_2d,
            max_render_target: c.max_render_target as u32,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CompositorBackend {
    Software,
    VirtioGpu2d,
    Intel,
    Adreno,
    Amd,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BackendChoice {
    pub backend: CompositorBackend,
    pub accelerated: bool,
    pub reason: &'static str,
}

/// Choose the strongest *verified* backend, but always keep a software path.
/// A detected Intel/Adreno device that never executed a command is not chosen.
pub fn select_backend(available: &[BackendStatus]) -> BackendChoice {
    let mut best: Option<BackendStatus> = None;
    for status in available {
        if !status.initialized {
            continue;
        }
        if best.is_none_or(|b| status.level as u8 > b.level as u8) {
            best = Some(*status);
        }
    }
    match best {
        Some(status) if status.level == AccelerationLevel::Gpu3d => BackendChoice {
            backend: match status.kind {
                crate::driver::BackendKind::Intel => CompositorBackend::Intel,
                crate::driver::BackendKind::Adreno => CompositorBackend::Adreno,
                crate::driver::BackendKind::Amd => CompositorBackend::Amd,
                crate::driver::BackendKind::VirtioGpu2d
                | crate::driver::BackendKind::VirtioGpuVirgl => CompositorBackend::VirtioGpu2d,
                _ => CompositorBackend::Software,
            },
            accelerated: true,
            reason: "verified 3D backend",
        },
        Some(status) if status.level == AccelerationLevel::Gpu2d => BackendChoice {
            backend: match status.kind {
                crate::driver::BackendKind::Intel => CompositorBackend::Intel,
                crate::driver::BackendKind::Adreno => CompositorBackend::Adreno,
                crate::driver::BackendKind::Amd => CompositorBackend::Amd,
                crate::driver::BackendKind::VirtioGpu2d
                | crate::driver::BackendKind::VirtioGpuVirgl => CompositorBackend::VirtioGpu2d,
                _ => CompositorBackend::Software,
            },
            accelerated: true,
            reason: "verified 2D GPU backend",
        },
        _ => BackendChoice {
            backend: CompositorBackend::Software,
            accelerated: false,
            reason: "no verified GPU backend; software compositor",
        },
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct BlurChainDesc {
    pub levels: u8,
    pub downsample: u8,
    pub radius_q16: u32,
    pub sigma_q16: u32,
    pub passes_per_level: u8,
    pub reserved: u8,
}

impl BlurChainDesc {
    pub fn validate(&self) -> Result<(), StatusCode> {
        if self.levels == 0
            || self.levels > MAX_BLUR_LEVELS
            || !(1..=4).contains(&self.downsample)
            || self.radius_q16 == 0
            || self.sigma_q16 == 0
            || self.passes_per_level == 0
            || self.passes_per_level > 4
        {
            return Err(StatusCode::InvalidArgument);
        }
        if self.downsample != 1 && !self.downsample.is_power_of_two() {
            return Err(StatusCode::InvalidArgument);
        }
        Ok(())
    }

    pub fn level_size(&self, base: u32, level: u8) -> Option<u32> {
        if level >= self.levels {
            return None;
        }
        base.checked_shr((self.downsample.trailing_zeros()).saturating_mul(level as u32))
    }
}

/// The interface the compositor implements/consumes.  It is copy-based in the
/// current ABI; shared textures can be added without changing the contract
/// version because handles and fences carry the ownership.
pub trait CompositorOps {
    fn capabilities(&self) -> BackendCapabilities;
    fn create_surface(&mut self, desc: SurfaceDesc) -> Result<SurfaceId, StatusCode>;
    fn destroy_surface(&mut self, surface: SurfaceId) -> Result<(), StatusCode>;
    fn sample_backdrop(&mut self, source: SurfaceId, region: DamageRect) -> Result<(), StatusCode>;
    fn blur(
        &mut self,
        source: SurfaceId,
        destination: SurfaceId,
        chain: BlurChainDesc,
    ) -> Result<(), StatusCode>;
    fn present(&mut self, frame: Frame) -> Result<FenceId, StatusCode>;
}

/// A present request is only valid when all handles and damage are coherent.
pub fn validate_frame(frame: Frame, width: u32, height: u32) -> Result<Frame, StatusCode> {
    if !frame.surface.is_valid() || frame.sequence == 0 {
        return Err(StatusCode::InvalidArgument);
    }
    let damage = frame.damage.clamp(width, height);
    if damage.is_empty() {
        return Err(StatusCode::InvalidArgument);
    }
    Ok(Frame { damage, ..frame })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::Handle;
    use crate::capability::{Capabilities, DeviceIdentity};
    use crate::driver::{BackendKind, BackendStatus};

    fn status(kind: BackendKind, level: AccelerationLevel, initialized: bool) -> BackendStatus {
        BackendStatus {
            kind,
            level,
            initialized,
            capabilities: Capabilities::unverified(DeviceIdentity::new(
                if kind == BackendKind::Intel {
                    0x8086
                } else {
                    0x1af4
                },
                if kind == BackendKind::Intel {
                    0x1912
                } else {
                    0x1050
                },
                9,
            )),
            reason: "test",
        }
    }

    #[test]
    fn damage_intersection_and_clamping() {
        let a = DamageRect::new(10, 10, 100, 100);
        let b = DamageRect::new(50, 50, 100, 100);
        assert_eq!(a.intersect(b), DamageRect::new(50, 50, 60, 60));
        assert_eq!(a.clamp(50, 50), DamageRect::new(10, 10, 40, 40));
        assert!(a.intersect(DamageRect::new(200, 200, 10, 10)).is_empty());
        assert_eq!(a.union(b), DamageRect::new(10, 10, 140, 140));
    }

    #[test]
    fn surface_validation_rejects_depth_and_short_stride() {
        let mut d = SurfaceDesc {
            width: 10,
            height: 10,
            stride: 40,
            format: PixelFormat::Rgba8Unorm,
            ..SurfaceDesc::default()
        };
        assert_eq!(d.validate(), Ok(()));
        d.stride = 39;
        assert_eq!(d.validate(), Err(StatusCode::OutOfRange));
        d.stride = 40;
        d.format = PixelFormat::Depth32Float;
        assert_eq!(d.validate(), Err(StatusCode::InvalidArgument));
    }

    #[test]
    fn double_buffer_scheduler_bounds_in_flight_frames() {
        let mut s = FrameScheduler::new(2).unwrap();
        assert_eq!(
            s.enqueue(Handle(10), Handle(100), DamageRect::FULL, 0),
            Ok(1)
        );
        assert_eq!(
            s.enqueue(Handle(10), Handle(101), DamageRect::FULL, 1),
            Ok(2)
        );
        assert_eq!(
            s.enqueue(Handle(10), Handle(102), DamageRect::FULL, 2),
            Err(StatusCode::Busy)
        );
        let f = s.dequeue_for_present().unwrap();
        assert_eq!(f.sequence, 1);
        assert!(s.dequeue_for_present().is_none()); // one in flight max
        assert_eq!(s.complete(Handle(100)), Ok(1));
        assert_eq!(s.stats().presented, 1);
    }

    #[test]
    fn triple_buffer_scheduler_allows_two_in_flight() {
        let mut s = FrameScheduler::new(3).unwrap();
        for i in 0..3 {
            s.enqueue(Handle(10), Handle(100 + i), DamageRect::FULL, i as u64)
                .unwrap();
        }
        assert!(s.dequeue_for_present().is_some());
        assert!(s.dequeue_for_present().is_some());
        assert!(s.dequeue_for_present().is_none());
    }

    #[test]
    fn completed_fence_is_required() {
        let mut s = FrameScheduler::new(2).unwrap();
        s.enqueue(Handle(10), Handle(100), DamageRect::FULL, 0)
            .unwrap();
        s.dequeue_for_present().unwrap();
        assert_eq!(s.complete(Handle(99)), Err(StatusCode::InvalidHandle));
        assert_eq!(s.complete(Handle(100)), Ok(1));
    }

    #[test]
    fn pacer_does_not_busy_loop_and_skips_missed_frames() {
        let mut p = FramePacer::new(60, 0).unwrap();
        assert_eq!(p.period_q16(), 109_226); // floor((100<<16)/60)
        assert!(!p.should_present(0));
        assert!(p.should_present(2));
        p.on_presented(100);
        assert!(!p.should_present(101));
        assert!(p.should_present(102));
    }

    #[test]
    fn invalid_refresh_is_rejected() {
        assert!(FramePacer::new(0, 0).is_err());
        assert!(FramePacer::new(1000, 0).is_err());
    }

    #[test]
    fn backend_selection_prefers_verified_acceleration_and_falls_back() {
        let software = BackendStatus::software(Capabilities::software());
        let intel_none = status(BackendKind::Intel, AccelerationLevel::None, true);
        let virtio_2d = status(BackendKind::VirtioGpu2d, AccelerationLevel::Gpu2d, true);
        let choice = select_backend(&[software, intel_none, virtio_2d]);
        assert_eq!(choice.backend, CompositorBackend::VirtioGpu2d);
        assert!(choice.accelerated);

        let choice = select_backend(&[software, intel_none]);
        assert_eq!(choice.backend, CompositorBackend::Software);
        assert!(!choice.accelerated);
    }

    #[test]
    fn uninitialized_backend_is_not_selected() {
        let software = BackendStatus::software(Capabilities::software());
        let intel = status(BackendKind::Intel, AccelerationLevel::Gpu2d, false);
        assert_eq!(
            select_backend(&[software, intel]).backend,
            CompositorBackend::Software
        );
    }

    #[test]
    fn capability_report_never_upgrades_software() {
        let caps =
            BackendCapabilities::from_status(BackendStatus::software(Capabilities::software()));
        assert_eq!(caps.accelerated, 0);
        assert_eq!(caps.blur_chain, 1);
        assert_eq!(caps.refraction, 0);
        assert_eq!(caps.chromatic_dispersion, 0);
    }

    #[test]
    fn blur_chain_validation_and_sizes() {
        let chain = BlurChainDesc {
            levels: 3,
            downsample: 2,
            radius_q16: 8 << 16,
            sigma_q16: 3 << 16,
            passes_per_level: 2,
            reserved: 0,
        };
        assert_eq!(chain.validate(), Ok(()));
        assert_eq!(chain.level_size(1920, 0), Some(1920));
        assert_eq!(chain.level_size(1920, 1), Some(960));
        assert_eq!(chain.level_size(1920, 2), Some(480));
        assert_eq!(chain.level_size(1920, 3), None);
        let bad = BlurChainDesc { levels: 0, ..chain };
        assert_eq!(bad.validate(), Err(StatusCode::InvalidArgument));
    }

    #[test]
    fn frame_validation_clamps_damage() {
        let frame = Frame {
            sequence: 1,
            surface: Handle(5),
            fence: Handle(6),
            damage: DamageRect::new(10, 10, 100, 100),
            alpha: AlphaMode::Premultiplied,
            queued_tick: 0,
        };
        let valid = validate_frame(frame, 50, 50).unwrap();
        assert_eq!(valid.damage, DamageRect::new(10, 10, 40, 40));
        assert_eq!(
            validate_frame(
                Frame {
                    surface: Handle::INVALID,
                    ..frame
                },
                50,
                50
            ),
            Err(StatusCode::InvalidArgument)
        );
    }
}
