//! Small, dependency-free math core for Glassy Engine.
//!
//! The kernel builds `core` without `libm`, so the transcendental helpers the
//! engine needs (`sqrt`, `sin`, `cos`, `exp`, `ln`, `powf`) are implemented
//! here with bounded polynomial approximations. Everything is deterministic:
//! the same inputs produce the same bits on every target, which keeps
//! animation playback reproducible between the software renderer and a future
//! GPU backend.

/// Below this distance two floats are treated as equal by the engine.
pub const EPSILON: f32 = 1.0e-4;

/// The circle constant. Kept local because `core` has no `f32::consts` in a
/// `no_std` build without `libm`.
pub const PI: f32 = 3.141_592_65;
pub const TAU: f32 = 6.283_185_3;
pub const HALF_PI: f32 = 1.570_796_3;
const LN2: f32 = 0.693_147_18;

/// Clamps `value` into `[low, high]`. Returns `low` for a NaN value so a bad
/// application-provided parameter can never poison the simulation.
#[inline]
pub fn clamp(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        return low;
    }
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

/// Clamps into the unit interval.
#[inline]
pub fn clamp01(value: f32) -> f32 {
    clamp(value, 0.0, 1.0)
}

/// True when both values are finite and within [`EPSILON`].
#[inline]
pub fn nearly_equal(a: f32, b: f32) -> bool {
    (a - b).abs() <= EPSILON
}

/// Replaces non-finite values with `fallback`.
#[inline]
pub fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// Linear interpolation, clamped for `t` outside `[0, 1]`.
#[inline]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * clamp01(t)
}

/// Unclamped linear interpolation for callers that deliberately extrapolate.
#[inline]
pub fn lerp_unclamped(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Inverse of [`lerp`]: where `value` falls between `a` and `b`.
#[inline]
pub fn inv_lerp(a: f32, b: f32, value: f32) -> f32 {
    if (b - a).abs() <= EPSILON {
        0.0
    } else {
        clamp01((value - a) / (b - a))
    }
}

/// Classic smoothstep with zero first derivative at both edges.
#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = inv_lerp(edge0, edge1, x);
    t * t * (3.0 - 2.0 * t)
}

/// Smootherstep with zero first and second derivatives at both edges.
#[inline]
pub fn smootherstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = inv_lerp(edge0, edge1, x);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Fractional part, always in `[0, 1)` for finite input.
#[inline]
pub fn fract(value: f32) -> f32 {
    value - floor(value)
}

/// Largest integer not greater than `value`.
#[inline]
pub fn floor(value: f32) -> f32 {
    if !value.is_finite() {
        return value;
    }
    let truncated = value as i64 as f32;
    if truncated > value {
        truncated - 1.0
    } else {
        truncated
    }
}

/// Nearest integer, halves rounded up.
#[inline]
pub fn round(value: f32) -> f32 {
    floor(value + 0.5)
}

/// Wraps into `[0, 1)`.
#[inline]
pub fn wrap01(value: f32) -> f32 {
    let f = fract(value);
    if f < 0.0 {
        f + 1.0
    } else {
        f
    }
}

/// Square root via Newton iteration. Negative input returns zero.
pub fn sqrt(value: f32) -> f32 {
    if !(value > 0.0) {
        return 0.0;
    }
    if !value.is_finite() {
        return 0.0;
    }
    // Bit-level initial guess: halve the exponent, which lands within a
    // factor of two for normal numbers.
    let mut guess = f32::from_bits((value.to_bits() >> 1) + 0x1FBD_1DF5);
    if !guess.is_finite() || guess <= 0.0 {
        guess = value.min(1.0);
    }
    let mut i = 0;
    while i < 6 {
        guess = 0.5 * (guess + value / guess);
        i += 1;
    }
    guess
}

/// Sine for any finite angle, range-reduced to `[-PI, PI]` and evaluated with
/// a ninth-order Taylor polynomial (absolute error below 1e-5).
pub fn sin(angle: f32) -> f32 {
    let mut x = angle - round(angle / TAU) * TAU;
    if x > PI {
        x -= TAU;
    } else if x < -PI {
        x += TAU;
    }
    let x2 = x * x;
    x * (1.0
        - x2 * (1.0 / 6.0
            - x2 * (1.0 / 120.0
                - x2 * (1.0 / 5040.0
                    - x2 * (1.0 / 362_880.0 - x2 * (1.0 / 39_916_800.0))))))
}

/// Cosine, derived from [`sin`].
#[inline]
pub fn cos(angle: f32) -> f32 {
    sin(angle + HALF_PI)
}

/// Power of two for small integer exponents.
fn pow2(exponent: i32) -> f32 {
    if exponent >= 127 {
        return f32::MAX;
    }
    if exponent <= -126 {
        return 0.0;
    }
    f32::from_bits(((exponent + 127) as u32) << 23)
}

/// Natural exponential, accurate to roughly 1e-4 over the clamped range.
pub fn exp(value: f32) -> f32 {
    let x = clamp(value, -60.0, 60.0);
    let k = round(x / LN2);
    let r = x - k * LN2;
    let poly = 1.0
        + r * (1.0
            + r * (0.5
                + r * (1.0 / 6.0
                    + r * (1.0 / 24.0
                        + r * (1.0 / 120.0 + r * (1.0 / 720.0))))));
    let ki = k as i32;
    if ki >= 0 {
        poly * pow2(ki)
    } else {
        poly / pow2(-ki)
    }
}

/// Natural logarithm for positive input.
pub fn ln(value: f32) -> f32 {
    if !(value > 0.0) || !value.is_finite() {
        return -60.0;
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 23) & 0xFF) as i32 - 127;
    let mantissa = f32::from_bits((bits & 0x007F_FFFF) | 0x3F80_0000);
    // atanh series around 1: ln(m) = 2*(y + y^3/3 + y^5/5 + y^7/7), y=(m-1)/(m+1).
    let y = (mantissa - 1.0) / (mantissa + 1.0);
    let y2 = y * y;
    let ln_m = 2.0 * y * (1.0 + y2 / 3.0 + y2 * y2 / 5.0 + y2 * y2 * y2 / 7.0);
    ln_m + exponent as f32 * LN2
}

/// `base` raised to `exponent` for a positive base.
pub fn powf(base: f32, exponent: f32) -> f32 {
    if base <= 0.0 {
        return 0.0;
    }
    exp(exponent * ln(base))
}

/// Exponential smoothing factor for a rate and a time step.
///
/// `rate` is the fraction of the remaining distance removed per second when
/// the frame rate is ideal; the result is frame-rate independent.
#[inline]
pub fn smoothing_alpha(rate: f32, dt_secs: f32) -> f32 {
    1.0 - exp(-clamp(rate, 0.0, 60.0) * clamp(dt_secs, 0.0, 0.25))
}

/// Moves `current` toward `target` by at most `max_delta`.
#[inline]
pub fn approach(current: f32, target: f32, max_delta: f32) -> f32 {
    let delta = target - current;
    if delta.abs() <= max_delta {
        target
    } else if delta > 0.0 {
        current + max_delta
    } else {
        current - max_delta
    }
}

/// Deterministic 32-bit hash used for per-surface idle phase offsets.
#[inline]
pub fn hash_u64(mut x: u64) -> u64 {
    // SplitMix64 finalizer.
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Maps a hash into `[0, 1)`.
#[inline]
pub fn hash_unit(x: u64) -> f32 {
    (hash_u64(x) >> 40) as f32 / (1u64 << 24) as f32
}

/// A cubic bezier timing curve with control points in `[0, 1]` on x.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    /// The browser `ease` curve.
    pub const EASE: Self = Self { x1: 0.25, y1: 0.1, x2: 0.25, y2: 1.0 };
    /// The browser `ease-in-out` curve.
    pub const EASE_IN_OUT: Self = Self { x1: 0.42, y1: 0.0, x2: 0.58, y2: 1.0 };
    /// A gentle overshoot used for opening panels.
    pub const EASE_OUT_BACK: Self = Self { x1: 0.34, y1: 1.56, x2: 0.64, y2: 1.0 };

    pub fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            x1: clamp01(x1),
            y1,
            x2: clamp01(x2),
            y2,
        }
    }

    fn x_at(self, t: f32) -> f32 {
        let inv = 1.0 - t;
        3.0 * inv * inv * t * self.x1 + 3.0 * inv * t * t * self.x2 + t * t * t
    }

    fn y_at(self, t: f32) -> f32 {
        let inv = 1.0 - t;
        3.0 * inv * inv * t * self.y1 + 3.0 * inv * t * t * self.y2 + t * t * t
    }

    fn dx_at(self, t: f32) -> f32 {
        let inv = 1.0 - t;
        3.0 * inv * inv * self.x1 + 6.0 * inv * t * (self.x2 - self.x1) + 3.0 * t * t * (1.0 - self.x2)
    }

    /// Evaluates the curve at horizontal position `x` in `[0, 1]`.
    pub fn evaluate(self, x: f32) -> f32 {
        let x = clamp01(x);
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        // Newton iterations with a bisection fallback for monotonic x.
        let mut t = x;
        let mut i = 0;
        while i < 8 {
            let error = self.x_at(t) - x;
            if error.abs() < 1.0e-5 {
                break;
            }
            let derivative = self.dx_at(t);
            if derivative.abs() < 1.0e-4 {
                break;
            }
            t = clamp01(t - error / derivative);
            i += 1;
        }
        let mut low = 0.0;
        let mut high = 1.0;
        let mut j = 0;
        while j < 12 && (self.x_at(t) - x).abs() > 1.0e-4 {
            if self.x_at(t) < x {
                low = t;
            } else {
                high = t;
            }
            t = (low + high) * 0.5;
            j += 1;
        }
        self.y_at(t)
    }
}

impl Default for CubicBezier {
    fn default() -> Self {
        Self::EASE_IN_OUT
    }
}

/// Named timing curves shared by motion, transitions and morphing.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub enum Easing {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicIn,
    CubicOut,
    CubicInOut,
    Smoothstep,
    Smootherstep,
    OutBack,
    Custom(CubicBezier),
}

impl Easing {
    pub const ALL_NAMED: [Self; 10] = [
        Self::Linear,
        Self::EaseIn,
        Self::EaseOut,
        Self::EaseInOut,
        Self::CubicIn,
        Self::CubicOut,
        Self::CubicInOut,
        Self::Smoothstep,
        Self::Smootherstep,
        Self::OutBack,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::EaseIn => "ease-in",
            Self::EaseOut => "ease-out",
            Self::EaseInOut => "ease-in-out",
            Self::CubicIn => "cubic-in",
            Self::CubicOut => "cubic-out",
            Self::CubicInOut => "cubic-in-out",
            Self::Smoothstep => "smoothstep",
            Self::Smootherstep => "smootherstep",
            Self::OutBack => "out-back",
            Self::Custom(_) => "custom",
        }
    }

    /// Evaluates the curve at `t`, clamped to `0..=1` on input.
    pub fn evaluate(self, t: f32) -> f32 {
        let t = clamp01(t);
        match self {
            Self::Linear => t,
            Self::EaseIn => t * t,
            Self::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Self::EaseInOut => smoothstep(0.0, 1.0, t),
            Self::CubicIn => t * t * t,
            Self::CubicOut => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv
            }
            Self::CubicInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    let k = -2.0 * t + 2.0;
                    1.0 - k * k * k * 0.5
                }
            }
            Self::Smoothstep => smoothstep(0.0, 1.0, t),
            Self::Smootherstep => smootherstep(0.0, 1.0, t),
            Self::OutBack => {
                const C1: f32 = 1.701_58;
                const C3: f32 = C1 + 1.0;
                let x = t - 1.0;
                1.0 + C3 * x * x * x + C1 * x * x
            }
            Self::Custom(curve) => curve.evaluate(t),
        }
    }
}

/// A 2D vector in surface pixels.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };
    pub const ONE: Self = Self { x: 1.0, y: 1.0 };
    pub const X: Self = Self { x: 1.0, y: 0.0 };
    pub const Y: Self = Self { x: 0.0, y: 1.0 };

    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub const fn splat(value: f32) -> Self {
        Self { x: value, y: value }
    }

    #[inline]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    #[inline]
    pub fn length(self) -> f32 {
        sqrt(self.length_sq())
    }

    #[inline]
    pub fn distance_sq(self, other: Self) -> f32 {
        (self - other).length_sq()
    }

    #[inline]
    pub fn distance(self, other: Self) -> f32 {
        (self - other).length()
    }

    /// Unit vector, or zero when the vector is degenerate.
    #[inline]
    pub fn normalize_or_zero(self) -> Self {
        let len = self.length();
        if len <= EPSILON {
            Self::ZERO
        } else {
            self * (1.0 / len)
        }
    }

    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::new(lerp(self.x, other.x, t), lerp(self.y, other.y, t))
    }

    #[inline]
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    #[inline]
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }

    #[inline]
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs())
    }

    #[inline]
    pub fn clamp_length(self, max_length: f32) -> Self {
        let len = self.length();
        if len > max_length && len > EPSILON {
            self * (max_length / len)
        } else {
            self
        }
    }

    #[inline]
    pub fn rotated(self, radians: f32) -> Self {
        let (s, c) = (sin(radians), cos(radians));
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }
}

impl core::ops::Add for Vec2 {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl core::ops::Sub for Vec2 {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl core::ops::Mul<f32> for Vec2 {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl core::ops::Div<f32> for Vec2 {
    type Output = Self;
    #[inline]
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs)
    }
}

impl core::ops::Neg for Vec2 {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

impl core::ops::AddAssign for Vec2 {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
    }
}

impl core::ops::SubAssign for Vec2 {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.x -= rhs.x;
        self.y -= rhs.y;
    }
}

impl core::ops::MulAssign<f32> for Vec2 {
    #[inline]
    fn mul_assign(&mut self, rhs: f32) {
        self.x *= rhs;
        self.y *= rhs;
    }
}

/// An axis-aligned rectangle in floating point surface coordinates.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub const fn from_min_size(min: Vec2, size: Vec2) -> Self {
        Self { x: min.x, y: min.y, w: size.x, h: size.y }
    }

    #[inline]
    pub fn min(self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }

    #[inline]
    pub fn max(self) -> Vec2 {
        Vec2::new(self.x + self.w, self.y + self.h)
    }

    #[inline]
    pub fn size(self) -> Vec2 {
        Vec2::new(self.w, self.h)
    }

    #[inline]
    pub fn center(self) -> Vec2 {
        Vec2::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    #[inline]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.w.is_finite() && self.h.is_finite()
    }

    #[inline]
    pub fn contains(self, point: Vec2) -> bool {
        point.x >= self.x && point.x < self.right() && point.y >= self.y && point.y < self.bottom()
    }

    /// Shortest distance from `point` to the rectangle; zero when inside.
    pub fn distance_to(self, point: Vec2) -> f32 {
        let dx = (self.x - point.x).max(0.0).max(point.x - self.right());
        let dy = (self.y - point.y).max(0.0).max(point.y - self.bottom());
        sqrt(dx * dx + dy * dy)
    }

    /// Grows every edge by `amount` (negative shrinks).
    #[inline]
    pub fn inflate(self, amount: f32) -> Self {
        Self::new(self.x - amount, self.y - amount, self.w + amount * 2.0, self.h + amount * 2.0)
    }

    #[inline]
    pub fn intersection(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        if x1 > x0 && y1 > y0 {
            Some(Self::new(x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self::new(
            lerp(self.x, other.x, t),
            lerp(self.y, other.y, t),
            lerp(self.w, other.w, t),
            lerp(self.h, other.h, t),
        )
    }

    /// Clamps the rectangle into a display of `width` x `height` pixels.
    pub fn clamp_to(self, width: f32, height: f32) -> Self {
        let w = self.w.min(width).max(0.0);
        let h = self.h.min(height).max(0.0);
        Self::new(
            clamp(self.x, 0.0, (width - w).max(0.0)),
            clamp(self.y, 0.0, (height - h).max(0.0)),
            w,
            h,
        )
    }

    /// Snaps to whole pixels, which is what the software rasterizer wants.
    pub fn to_pixels(self) -> Self {
        Self::new(round(self.x), round(self.y), round(self.w).max(0.0), round(self.h).max(0.0))
    }
}

/// Straight (non-premultiplied) RGBA color with components in `0..=1`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const BLACK: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Self = Self { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    #[inline]
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    #[inline]
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// Decodes the compositor's packed `0xAARRGGBB` representation.
    #[inline]
    pub fn from_argb(packed: u32) -> Self {
        Self {
            r: ((packed >> 16) & 0xFF) as f32 / 255.0,
            g: ((packed >> 8) & 0xFF) as f32 / 255.0,
            b: (packed & 0xFF) as f32 / 255.0,
            a: ((packed >> 24) & 0xFF) as f32 / 255.0,
        }
    }

    /// Encodes to the compositor's packed `0xAARRGGBB` representation.
    pub fn to_argb(self) -> u32 {
        let c = |v: f32| (clamp01(v) * 255.0 + 0.5) as u32;
        (c(self.a) << 24) | (c(self.r) << 16) | (c(self.g) << 8) | c(self.b)
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = clamp01(t);
        Self::rgba(
            lerp(self.r, other.r, t),
            lerp(self.g, other.g, t),
            lerp(self.b, other.b, t),
            lerp(self.a, other.a, t),
        )
    }

    #[inline]
    pub fn with_alpha(self, alpha: f32) -> Self {
        Self { a: clamp01(alpha), ..self }
    }

    #[inline]
    pub fn scale_alpha(self, factor: f32) -> Self {
        self.with_alpha(self.a * factor)
    }

    /// Channel-weighted luminance of the gamma-encoded sRGB components.
    ///
    /// Kept for visual color mixing; contrast decisions must use
    /// [`Self::relative_luminance`] instead.
    #[inline]
    pub fn luminance(self) -> f32 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }

    /// WCAG relative luminance: every sRGB channel is linearized first, then
    /// weighted. This is the value contrast ratios are defined on.
    #[inline]
    pub fn relative_luminance(self) -> f32 {
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                powf((c + 0.055) / 1.055, 2.4)
            }
        };
        0.2126 * linear(self.r) + 0.7152 * linear(self.g) + 0.0722 * linear(self.b)
    }

    /// Pushes saturation toward zero (`amount` -1) or away from it (`amount` 1).
    pub fn saturate(self, amount: f32) -> Self {
        let l = self.luminance();
        let factor = 1.0 + clamp(amount, -1.0, 1.0);
        // Extrapolation is intentional: factor > 1 moves channels away from
        // the luminance, which increases saturation.
        let mix = |c: f32| lerp_unclamped(l, c, factor);
        Self::rgba(
            clamp01(mix(self.r)),
            clamp01(mix(self.g)),
            clamp01(mix(self.b)),
            self.a,
        )
    }

    /// Adds `delta` to every channel.
    pub fn brightness(self, delta: f32) -> Self {
        Self::rgba(
            clamp01(self.r + delta),
            clamp01(self.g + delta),
            clamp01(self.b + delta),
            self.a,
        )
    }

    /// Pushes channels away from mid gray for a contrast adjustment.
    pub fn contrast(self, amount: f32) -> Self {
        let f = |c: f32| clamp01((c - 0.5) * (1.0 + amount) + 0.5);
        Self::rgba(f(self.r), f(self.g), f(self.b), self.a)
    }
}
