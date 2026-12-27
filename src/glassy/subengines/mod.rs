//! Built-in Glassy subengines.
//!
//! Each file owns one subengine and its private state. They communicate only
//! through [`crate::glassy::context::EngineContext`] and the immutable
//! [`crate::glassy::frame::FrameContext`]; none of them imports another.

pub mod accessibility;
pub mod action_fluid;
pub mod dock;
pub mod focus;
pub mod idle;
pub mod lighting;
pub mod magnification;
pub mod material_engine;
pub mod morphing;
pub mod motion;
pub mod particle;
pub mod pointer;
pub mod reflection;
pub mod refraction;
pub mod spring;
pub mod surface_glass;
pub mod transition;
pub mod snap_fluid;
pub mod tray_fluid;
pub mod window_physics;

pub use accessibility::AccessibilityEngine;
pub use dock::DockEngine;
pub use focus::FocusEngine;
pub use idle::IdleEngine;
pub use lighting::LightingEngine;
pub use magnification::MagnificationEngine;
pub use material_engine::MaterialEngine;
pub use morphing::MorphingEngine;
pub use motion::MotionEngine;
pub use particle::ParticleEngine;
pub use pointer::PointerEngine;
pub use reflection::ReflectionEngine;
pub use refraction::RefractionEngine;
pub use spring::SpringEngine;
pub use transition::TransitionEngine;
pub use snap_fluid::SnapFluidEngine;
pub use tray_fluid::TrayFluidEngine;
pub use window_physics::WindowPhysicsEngine;
