//! Small identifier and orientation types shared across Glassy Engine.
//!
//! Keeping them in one place stops subengines from inventing incompatible
//! representations of the same concept (a surface handle, a dock edge, an
//! animation slot) and keeps the data contracts importable without pulling in
//! an implementation module.

use super::math::Vec2;

/// Stable handle to a glass surface. Zero is never a valid surface.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId(pub u64);

impl SurfaceId {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }

    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Handle to a registered material.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MaterialId(pub u16);

impl MaterialId {
    pub const NONE: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Handle to a motion animation.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnimationId(pub u32);

impl AnimationId {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Handle to a spring.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SpringId(pub u32);

impl SpringId {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Handle to a running transition.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TransitionId(pub u32);

impl TransitionId {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Stable identity for a morphing element across its states.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MorphIdentity(pub u64);

impl MorphIdentity {
    #[inline]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// Handle to an active morph pair.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MorphId(pub u32);

impl MorphId {
    pub const INVALID: Self = Self(0);

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Which way a strip (typically the dock) is laid out.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    #[default]
    Horizontal,
    Vertical,
}

impl Orientation {
    /// Returns `(along, across)` components for this orientation.
    #[inline]
    pub fn axes(self, vector: Vec2) -> (f32, f32) {
        match self {
            Self::Horizontal => (vector.x, vector.y),
            Self::Vertical => (vector.y, vector.x),
        }
    }

    /// Builds a vector from along/across components.
    #[inline]
    pub fn vector(self, along: f32, across: f32) -> Vec2 {
        match self {
            Self::Horizontal => Vec2::new(along, across),
            Self::Vertical => Vec2::new(across, along),
        }
    }
}

/// Where a dock sits on the display.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum DockPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl DockPosition {
    pub const fn orientation(self) -> Orientation {
        match self {
            Self::Bottom | Self::Top => Orientation::Horizontal,
            Self::Left | Self::Right => Orientation::Vertical,
        }
    }

    /// Direction pointing away from the screen edge, i.e. into the desktop.
    pub const fn inward(self) -> Vec2 {
        match self {
            Self::Bottom => Vec2::new(0.0, -1.0),
            Self::Top => Vec2::new(0.0, 1.0),
            Self::Left => Vec2::new(1.0, 0.0),
            Self::Right => Vec2::new(-1.0, 0.0),
        }
    }
}

/// A display edge, used for window snapping and dock placement.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub const ALL: [Self; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];
}

/// Resize direction for a window gesture.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ResizeEdges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl ResizeEdges {
    pub const NONE: Self = Self { left: false, right: false, top: false, bottom: false };

    #[inline]
    pub const fn any(self) -> bool {
        self.left || self.right || self.top || self.bottom
    }
}

/// Visibility policy for a glass shell element.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Visibility {
    Hidden,
    AutoHide,
    #[default]
    Visible,
}
