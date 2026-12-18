//! Hard resource bounds shared by the engine and its subengines.
//!
//! These are compile-time limits, not configuration: configuration may lower
//! them but never raise them. They exist so a misbehaving application cannot
//! make the compositor allocate unbounded state.

/// Maximum dock entries tracked by the dock subengine.
pub const MAX_DOCK_ITEMS: usize = 24;
/// Maximum glass surfaces alive at once.
pub const MAX_SURFACES: usize = 1024;
/// Maximum simulated light sources.
pub const MAX_LIGHTS: usize = 8;
/// Maximum particles alive at once.
pub const MAX_PARTICLES: usize = 2048;
/// Maximum concurrently tracked animations.
pub const MAX_ANIMATIONS: usize = 4096;
/// Maximum windows tracked by the window physics engine.
pub const MAX_TRACKED_WINDOWS: usize = 16;
/// Maximum concurrent morph pairs.
pub const MAX_MORPHS: usize = 64;
/// Maximum concurrent transitions.
pub const MAX_TRANSITIONS: usize = 128;
/// Maximum concurrently registered springs.
pub const MAX_SPRINGS: usize = 512;
/// Maximum nested glass depth (a toolbar inside a panel inside a window...).
pub const MAX_SURFACE_DEPTH: usize = 8;
/// Maximum render commands produced per frame.
pub const MAX_RENDER_COMMANDS: usize = 4096;
/// Maximum events retained per frame.
pub const MAX_FRAME_EVENTS: usize = 256;
/// Maximum diagnostic entries retained.
pub const MAX_DIAGNOSTICS: usize = 128;
/// Largest accepted surface dimension in pixels.
pub const MAX_SURFACE_DIMENSION: f32 = 16_384.0;
/// Largest accepted coordinate magnitude.
pub const MAX_COORDINATE: f32 = 1_000_000.0;
