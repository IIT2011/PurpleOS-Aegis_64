//! Backend contract for native audio drivers.
//!
//! Each audio driver module exposes a `BACKEND` describing its entry points.
//! The facade in `audio.rs` probes backends in priority order and routes the
//! public API to the first one that comes up. Intel HDA is handled inline by
//! the facade itself and takes priority when it initializes successfully.
//!
//! A backend must be safe to call from the kernel with interrupts disabled:
//! all entry points may take the driver's own spinlock but must never sleep.

/// Entry points implemented by a native audio driver.
pub struct AudioBackend {
    /// Human-readable controller name, e.g. "AC'97".
    pub name: &'static str,
    /// Detect the hardware, initialize it and register it with PurpleDetect.
    /// Returns true when the backend is ready to accept PCM.
    pub probe: fn() -> bool,
    /// Queue interleaved 16-bit stereo PCM. Returns bytes accepted.
    pub submit_pcm: fn(&[u8]) -> usize,
    /// Start DMA playback.
    pub start: fn(),
    /// Stop DMA playback.
    pub stop: fn(),
    /// Set the output volume (0-255, 255 = maximum).
    pub set_volume: fn(u8),
    /// Current output volume (0-255).
    pub get_volume: fn() -> u8,
    /// True once `probe` succeeded.
    pub is_available: fn() -> bool,
    /// True while DMA playback is active.
    pub is_streaming: fn() -> bool,
    /// Current DMA play position in bytes.
    pub position: fn() -> u32,
}
