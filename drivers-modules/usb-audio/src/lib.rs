//! USB Audio Class 1 playback driver (APDRV ABI v3, `CAP_AUDIO`).
//!
//! Port of the kernel-resident USB Audio Class 1 driver in
//! `src/drivers/audio_usb.rs` onto the APDRV module surface. The module owns
//! the UAC1 protocol state (descriptor parsing, alternate-setting and
//! sampling-frequency class requests, Feature Unit mute/volume, the
//! isochronous staging ring and the play position) and registers an
//! [`AudioOpsV1`] PCM sink with the kernel audio facade
//! (`audio_register`, `CAP_AUDIO`).
//!
//! ## Transport dependency
//!
//! Unlike a PCI audio controller, a UAC1 function is not reachable through
//! its own registers: it lives behind the xHCI host controller, whose
//! transfer rings, device slots and isochronous scheduling are owned by the
//! USB host driver (`drivers-modules/usb/`, or `src/drivers/usb.rs` in the
//! boot core). APDRV ABI v3 has no USB host service and no inter-module call
//! surface, so this module cannot take the controller over - doing so would
//! fight the driver that already owns it. Instead the host is injected
//! through [`usb_audio_attach`] as a table of function pointers
//! ([`UsbHostOps`]); without it `probe` declines and the sink is not
//! registered, so the module never shadows a working audio backend. See
//! `REPORT.md` for the full dependency analysis.

#![no_std]
#![no_main]

pub mod uac1;

use aegis_driver_sdk::*;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{fence, AtomicBool, AtomicU32, Ordering};
use uac1::parse_uac1;

const FRAME_RING: usize = 16;
const DEFAULT_VOLUME: u8 = 200;
/// Largest configuration descriptor the parser accepts.
const MAX_DESCRIPTOR_BYTES: usize = 1024;
/// Largest per-service-interval PCM frame the staging path accepts.
const MAX_FRAME_BYTES: u64 = 4096;

// ---- Class requests (Audio Device Class 1.0) ----
const UAC_SET_CUR: u8 = 0x01;
const UAC_GET_MIN: u8 = 0x82;
const UAC_GET_MAX: u8 = 0x83;

const UAC_FU_MUTE: u8 = 0x01;
const UAC_FU_VOLUME: u8 = 0x02;

/// Endpoint sampling-frequency control selector (0x0100).
const UAC_EP_SAMPLING_FREQ: u16 = 0x0100;

const ERR_NODEV: i32 = -19; // ENODEV
const ERR_INVAL: i32 = -22; // EINVAL

// =========================================================================
// USB host transport
// =========================================================================

/// Read-only description of a USB Audio function, mirroring
/// `UsbAudioDeviceInfo` in `src/drivers/usb.rs`.
#[repr(C)]
#[derive(Copy, Clone)]
pub struct UsbAudioDeviceInfo {
    pub slot_id: u8,
    pub port: u8,
    pub speed: u8,
    pub config_value: u8,
    pub ac_interface: u8,
    pub as_interface: u8,
    pub alt_setting: u8,
    pub ep_address: u8,
    pub ep_dci: u8,
    pub ep_max_packet: u16,
    pub ep_interval: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub descriptor_len: usize,
}

impl UsbAudioDeviceInfo {
    /// All-zero description; `device_info` fills it on success.
    pub const fn empty() -> Self {
        Self {
            slot_id: 0,
            port: 0,
            speed: 0,
            config_value: 0,
            ac_interface: 0,
            as_interface: 0,
            alt_setting: 0,
            ep_address: 0,
            ep_dci: 0,
            ep_max_packet: 0,
            ep_interval: 0,
            vendor_id: 0,
            product_id: 0,
            descriptor_len: 0,
        }
    }
}

/// USB host services the xHCI owner must provide for this class driver.
///
/// The signatures mirror the kernel exports in `src/drivers/usb.rs`
/// (`audio_device_count`, `audio_device_info`, `audio_copy_descriptors`,
/// `audio_control`, `isoc_xfer`, `isoc_pending`, `isoc_completed`,
/// `service_interval_uframes`). They are plain C function pointers, so an
/// in-tree caller or a future `CAP_USB` ABI bridge can supply them without
/// this module depending on the host's internals.
#[derive(Copy, Clone)]
pub struct UsbHostOps {
    /// Number of USB Audio functions whose slots are alive.
    pub device_count: unsafe extern "C" fn() -> usize,
    /// Fill `out` for audio function `index`; false when the index is invalid.
    pub device_info: unsafe extern "C" fn(index: usize, out: *mut UsbAudioDeviceInfo) -> bool,
    /// Copy the cached configuration descriptor; returns the bytes written.
    pub copy_descriptors: unsafe extern "C" fn(index: usize, out: *mut u8, len: usize) -> usize,
    /// Issue a control request on the function's EP0. `data` is IN/OUT
    /// according to bit 7 of `bm_request_type`.
    pub control: unsafe extern "C" fn(
        index: usize,
        bm_request_type: u8,
        b_request: u8,
        w_value: u16,
        w_index: u16,
        data: *mut u8,
        len: usize,
    ) -> bool,
    /// Queue one service interval of PCM on the isochronous endpoint.
    pub isoc_xfer: unsafe extern "C" fn(
        slot: u8,
        ep: u8,
        buf_phys: u64,
        len: usize,
        dir_in: bool,
    ) -> bool,
    /// True while at least one isochronous TD is outstanding.
    pub isoc_pending: unsafe extern "C" fn(slot: u8, ep: u8) -> bool,
    /// Number of isochronous TDs completed (success or error).
    pub isoc_completed: unsafe extern "C" fn(slot: u8, ep: u8) -> u32,
    /// Service interval of an endpoint in microframes.
    pub service_interval_uframes: unsafe extern "C" fn(speed: u8, b_interval: u8) -> u32,
}

static HOST: Spinlock<Option<UsbHostOps>> = Spinlock::new(None);

/// Attach the USB host services and try to bring the PCM sink online.
///
/// Called by the USB host owner (or a test harness) once it can service USB
/// Audio functions. Registering the sink runs the ops table's `probe`, which
/// enumerates the functions and opens the first playable UAC1 path.
pub fn usb_audio_attach(ops: UsbHostOps) {
    *HOST.lock() = Some(ops);
    // Retry on every attach: a previous probe may have run before a UAC1
    // function was plugged in. `try_register` is a no-op once registered.
    try_register();
}

/// Detach the host transport and unregister the PCM sink.
pub fn usb_audio_detach() {
    // Unregister first: the sink's `release` still needs the host to stop an
    // in-flight stream before its DMA ring is freed.
    let slot = REGISTERED_SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    }
    *HOST.lock() = None;
}

fn host() -> Option<UsbHostOps> {
    *HOST.lock()
}

// =========================================================================
// Minimal spinlock (callbacks run with interrupts disabled)
// =========================================================================

struct Spinlock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// The lock serializes every access to the inner value.
unsafe impl<T: Send> Sync for Spinlock<T> {}

impl<T> Spinlock<T> {
    const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    fn lock(&self) -> SpinGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinGuard { lock: self }
    }
}

struct SpinGuard<'a, T> {
    lock: &'a Spinlock<T>,
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // The guard guarantees exclusive access while it lives.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // The guard guarantees exclusive access while it lives.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}

// =========================================================================
// Driver state
// =========================================================================

struct UsbAudioState {
    ready: bool,
    streaming: bool,
    volume: u8,
    device: usize,
    slot_id: u8,
    ep_dci: u8,
    ep_addr: u8,
    ac_iface: u8,
    feature_unit: u8,
    has_mute: bool,
    has_volume: bool,
    vol_min: i16,
    vol_max: i16,
    frame_bytes: usize,
    ring: *mut u8,
    ring_phys: u64,
    ring_bytes: usize,
    /// Sequence number of the next frame to fill; frames below the completed
    /// count are free again.
    write_seq: u32,
    /// Bytes already staged in the current (not yet queued) frame.
    write_off: usize,
    /// Value of the isochronous completion counter when the stream started.
    completed_base: u32,
    /// Consecutive submits that found the staging ring full.
    stalled: u32,
}

// The staging ring is fixed DMA memory for the lifetime of the driver and is
// only touched under the AUDIO spinlock.
unsafe impl Send for UsbAudioState {}

impl UsbAudioState {
    const fn new() -> Self {
        Self {
            ready: false,
            streaming: false,
            volume: DEFAULT_VOLUME,
            device: 0,
            slot_id: 0,
            ep_dci: 0,
            ep_addr: 0,
            ac_iface: 0,
            feature_unit: 0,
            has_mute: false,
            has_volume: false,
            vol_min: -0x3F00,
            vol_max: 0,
            frame_bytes: 0,
            ring: core::ptr::null_mut(),
            ring_phys: 0,
            ring_bytes: 0,
            write_seq: 0,
            write_off: 0,
            completed_base: 0,
            stalled: 0,
        }
    }

    /// Drop the hardware binding, keeping the user-visible volume.
    fn reset(&mut self) {
        self.ready = false;
        self.streaming = false;
        self.device = 0;
        self.slot_id = 0;
        self.ep_dci = 0;
        self.ep_addr = 0;
        self.ac_iface = 0;
        self.feature_unit = 0;
        self.has_mute = false;
        self.has_volume = false;
        self.vol_min = -0x3F00;
        self.vol_max = 0;
        self.frame_bytes = 0;
        self.ring = core::ptr::null_mut();
        self.ring_phys = 0;
        self.ring_bytes = 0;
        self.write_seq = 0;
        self.write_off = 0;
        self.completed_base = 0;
        self.stalled = 0;
    }

    fn feature_handle(&self) -> FeatureUnit {
        FeatureUnit {
            device: self.device,
            ac_iface: self.ac_iface,
            id: self.feature_unit,
        }
    }
}

static AUDIO: Spinlock<UsbAudioState> = Spinlock::new(UsbAudioState::new());

// =========================================================================
// Feature Unit requests
// =========================================================================

#[derive(Copy, Clone)]
struct FeatureUnit {
    device: usize,
    ac_iface: u8,
    id: u8,
}

fn feature_set(host: &UsbHostOps, unit: &FeatureUnit, selector: u8, channel: u8, value: &[u8]) -> bool {
    let mut buffer = [0u8; 2];
    let length = value.len().min(buffer.len());
    buffer[..length].copy_from_slice(&value[..length]);
    unsafe {
        (host.control)(
            unit.device,
            0x21, // class, interface, host-to-device
            UAC_SET_CUR,
            (u16::from(selector) << 8) | u16::from(channel),
            (u16::from(unit.id) << 8) | u16::from(unit.ac_iface),
            if length == 0 {
                core::ptr::null_mut()
            } else {
                buffer.as_mut_ptr()
            },
            length,
        )
    }
}

fn feature_get(
    host: &UsbHostOps,
    unit: &FeatureUnit,
    request: u8,
    selector: u8,
    channel: u8,
    out: &mut [u8],
) -> bool {
    let length = out.len().min(2);
    let mut buffer = [0u8; 2];
    let ok = unsafe {
        (host.control)(
            unit.device,
            0xA1, // class, interface, device-to-host
            request,
            (u16::from(selector) << 8) | u16::from(channel),
            (u16::from(unit.id) << 8) | u16::from(unit.ac_iface),
            buffer.as_mut_ptr(),
            length,
        )
    };
    if ok {
        out[..length].copy_from_slice(&buffer[..length]);
    }
    ok
}

fn volume_value(volume: u8, min: i16, max: i16) -> i16 {
    if max <= min {
        return max;
    }
    let range = i32::from(max) - i32::from(min);
    (i32::from(min) + (range * i32::from(volume)) / 255) as i16
}

fn apply_mute(host: &UsbHostOps, state: &UsbAudioState, mute: bool) {
    if !state.has_mute || state.feature_unit == 0 {
        return;
    }
    let unit = state.feature_handle();
    let _ = feature_set(host, &unit, UAC_FU_MUTE, 0, &[u8::from(mute)]);
}

fn apply_volume(host: &UsbHostOps, state: &UsbAudioState, volume: u8) {
    if !state.has_volume || state.feature_unit == 0 {
        return;
    }
    let unit = state.feature_handle();
    let value = volume_value(volume, state.vol_min, state.vol_max).to_le_bytes();
    let _ = feature_set(host, &unit, UAC_FU_VOLUME, 0, &value);
}

// =========================================================================
// Streaming state
// =========================================================================

fn start_locked(state: &mut UsbAudioState, host: &UsbHostOps) -> bool {
    if !state.ready {
        return false;
    }
    if state.streaming {
        return true;
    }
    if !unsafe { (host.isoc_pending)(state.slot_id, state.ep_dci) } {
        state.completed_base = unsafe { (host.isoc_completed)(state.slot_id, state.ep_dci) };
        state.write_seq = 0;
        state.write_off = 0;
        state.stalled = 0;
    }
    state.streaming = true;
    apply_mute(host, state, false);
    true
}

fn stop_locked(state: &mut UsbAudioState, host: &UsbHostOps) {
    state.streaming = false;
    apply_mute(host, state, true);
    if !unsafe { (host.isoc_pending)(state.slot_id, state.ep_dci) } {
        state.write_off = 0;
    }
}

// =========================================================================
// Probe: bring up the first playable UAC1 function
// =========================================================================

fn probe_locked(state: &mut UsbAudioState, host: &UsbHostOps) -> bool {
    let devices = unsafe { (host.device_count)() };
    for index in 0..devices {
        let mut info = UsbAudioDeviceInfo::empty();
        if !unsafe { (host.device_info)(index, &mut info) } {
            continue;
        }
        let mut descriptor = [0u8; MAX_DESCRIPTOR_BYTES];
        let length =
            unsafe { (host.copy_descriptors)(index, descriptor.as_mut_ptr(), descriptor.len()) };
        if length < 9 {
            continue;
        }
        let length = length.min(MAX_DESCRIPTOR_BYTES);
        let Some(uac) = parse_uac1(&descriptor[..length]) else {
            continue;
        };
        if uac.ep_addr != info.ep_address
            || uac.as_iface != info.as_interface
            || uac.as_alt != info.alt_setting
        {
            continue;
        }

        // Bytes of 48 kHz 16-bit stereo PCM in one service interval.
        let uframes = unsafe { (host.service_interval_uframes)(info.speed, uac.ep_interval) };
        let bytes_per_interval = u64::from(uac1::SAMPLE_RATE)
            .saturating_mul(u64::from(uac.channels))
            .saturating_mul(u64::from(uac.subframe))
            .saturating_mul(u64::from(uframes))
            / 8_000;
        if bytes_per_interval == 0
            || bytes_per_interval > u64::from(uac.ep_mps.min(info.ep_max_packet))
            || bytes_per_interval > MAX_FRAME_BYTES
        {
            continue;
        }
        let frame_bytes = bytes_per_interval as usize;

        // Open the streaming alternate setting (alt 0 first, then alt 1).
        let _ = unsafe {
            (host.control)(
                index,
                0x01,
                0x0B,
                0,
                u16::from(uac.as_iface),
                core::ptr::null_mut(),
                0,
            )
        };
        if !unsafe {
            (host.control)(
                index,
                0x01,
                0x0B,
                u16::from(uac.as_alt),
                u16::from(uac.as_iface),
                core::ptr::null_mut(),
                0,
            )
        } {
            continue;
        }

        // Sampling frequency: 48000 Hz, little-endian 24-bit value.
        if uac.ep_sample_rate {
            let mut rate = [
                (uac1::SAMPLE_RATE & 0xFF) as u8,
                ((uac1::SAMPLE_RATE >> 8) & 0xFF) as u8,
                ((uac1::SAMPLE_RATE >> 16) & 0xFF) as u8,
            ];
            if !unsafe {
                (host.control)(
                    index,
                    0x22, // class, endpoint, host-to-device
                    UAC_SET_CUR,
                    UAC_EP_SAMPLING_FREQ,
                    u16::from(uac.ep_addr),
                    rate.as_mut_ptr(),
                    rate.len(),
                )
            } {
                let _ = unsafe {
                    (host.control)(
                        index,
                        0x01,
                        0x0B,
                        0,
                        u16::from(uac.as_iface),
                        core::ptr::null_mut(),
                        0,
                    )
                };
                continue;
            }
        }

        let unit = FeatureUnit {
            device: index,
            ac_iface: uac.ac_iface,
            id: uac.feature_unit,
        };
        let mut vol_min = -0x3F00i16;
        let mut vol_max = 0i16;
        if uac.has_volume && unit.id != 0 {
            let mut raw = [0u8; 2];
            if feature_get(host, &unit, UAC_GET_MIN, UAC_FU_VOLUME, 0, &mut raw) {
                vol_min = i16::from_le_bytes(raw);
            }
            if feature_get(host, &unit, UAC_GET_MAX, UAC_FU_VOLUME, 0, &mut raw) {
                vol_max = i16::from_le_bytes(raw);
            }
            if vol_max < vol_min {
                vol_max = vol_min;
            }
        }

        let ring_bytes = frame_bytes.saturating_mul(FRAME_RING);
        let mut ring_phys = 0u64;
        let ring = dma_alloc(ring_bytes as u64, &mut ring_phys);
        if ring.is_null() {
            log("USB audio: staging ring allocation failed\n");
            continue;
        }

        state.ready = true;
        state.streaming = false;
        state.volume = DEFAULT_VOLUME;
        state.device = index;
        state.slot_id = info.slot_id;
        state.ep_dci = info.ep_dci;
        state.ep_addr = info.ep_address;
        state.ac_iface = uac.ac_iface;
        state.feature_unit = uac.feature_unit;
        state.has_mute = uac.has_mute;
        state.has_volume = uac.has_volume;
        state.vol_min = vol_min;
        state.vol_max = vol_max;
        state.frame_bytes = frame_bytes;
        state.ring = ring;
        state.ring_phys = ring_phys;
        state.ring_bytes = ring_bytes;
        state.write_seq = 0;
        state.write_off = 0;
        state.completed_base = unsafe { (host.isoc_completed)(info.slot_id, info.ep_dci) };
        state.stalled = 0;
        apply_mute(host, state, false);

        log("USB audio: UAC1 playback ready (48 kHz 16-bit stereo)\n");
        return true;
    }
    false
}

// =========================================================================
// AudioOpsV1 callbacks
// =========================================================================

unsafe extern "C" fn usb_audio_probe() -> i32 {
    let Some(host) = host() else {
        // The xHCI owner has not provided USB host services.
        return ERR_NODEV;
    };
    let mut state = AUDIO.lock();
    if state.ready || probe_locked(&mut state, &host) {
        0
    } else {
        ERR_NODEV
    }
}

unsafe extern "C" fn usb_audio_submit_pcm(data: *const u8, len: u32) -> i32 {
    if len == 0 {
        return 0;
    }
    if data.is_null() {
        return ERR_INVAL;
    }
    let Some(host) = host() else {
        return ERR_NODEV;
    };
    let mut state = AUDIO.lock();
    if !state.ready {
        return ERR_NODEV;
    }
    if !state.streaming && !start_locked(&mut state, &host) {
        return ERR_NODEV;
    }

    // SAFETY: the caller passes `len` readable bytes at `data`.
    let data = core::slice::from_raw_parts(data, len as usize);
    let mut copied = 0usize;
    while copied < data.len() {
        let completed = (host.isoc_completed)(state.slot_id, state.ep_dci)
            .wrapping_sub(state.completed_base);
        if state.write_seq.wrapping_sub(completed) as usize >= FRAME_RING {
            // Every staging frame is still owned by the controller.
            state.stalled = state.stalled.saturating_add(1);
            if state.stalled > 1000 {
                state.streaming = false;
            }
            break;
        }
        state.stalled = 0;

        let frame = state.write_seq as usize % FRAME_RING;
        let offset = frame * state.frame_bytes + state.write_off;
        let count = (state.frame_bytes - state.write_off).min(data.len() - copied);
        // SAFETY: offset + count stays inside the FRAME_RING*FRAME_BYTES
        // coherent buffer and the source slice has count valid bytes.
        core::ptr::copy_nonoverlapping(data.as_ptr().add(copied), state.ring.add(offset), count);
        state.write_off += count;
        copied += count;

        if state.write_off == state.frame_bytes {
            // Publish the PCM stores before the TRB references the buffer.
            fence(Ordering::SeqCst);
            let phys = state.ring_phys + (frame * state.frame_bytes) as u64;
            if (host.isoc_xfer)(state.slot_id, state.ep_dci, phys, state.frame_bytes, false) {
                state.write_seq = state.write_seq.wrapping_add(1);
                state.write_off = 0;
            } else {
                // Could not queue: drop the staged frame and let the caller
                // resubmit the bytes it was not told about.
                state.write_off = 0;
                break;
            }
        }
    }
    copied.min(i32::MAX as usize) as i32
}

unsafe extern "C" fn usb_audio_start() -> i32 {
    let Some(host) = host() else {
        return ERR_NODEV;
    };
    let mut state = AUDIO.lock();
    if start_locked(&mut state, &host) {
        0
    } else {
        ERR_NODEV
    }
}

unsafe extern "C" fn usb_audio_stop() -> i32 {
    let Some(host) = host() else {
        return ERR_NODEV;
    };
    let mut state = AUDIO.lock();
    stop_locked(&mut state, &host);
    0
}

unsafe extern "C" fn usb_audio_set_volume(volume: u8) -> i32 {
    let Some(host) = host() else {
        return ERR_NODEV;
    };
    let mut state = AUDIO.lock();
    state.volume = volume;
    if !state.ready {
        return ERR_NODEV;
    }
    apply_volume(&host, &state, volume);
    apply_mute(&host, &state, volume == 0);
    0
}

unsafe extern "C" fn usb_audio_get_volume() -> u8 {
    AUDIO.lock().volume
}

unsafe extern "C" fn usb_audio_is_streaming() -> i32 {
    if AUDIO.lock().streaming {
        1
    } else {
        0
    }
}

unsafe extern "C" fn usb_audio_position() -> u32 {
    let Some(host) = host() else {
        return 0;
    };
    let state = AUDIO.lock();
    if !state.ready || state.frame_bytes == 0 {
        return 0;
    }
    let completed = (host.isoc_completed)(state.slot_id, state.ep_dci)
        .wrapping_sub(state.completed_base);
    completed.wrapping_mul(state.frame_bytes as u32)
}

unsafe extern "C" fn usb_audio_quiesce() -> i32 {
    if let Some(host) = host() {
        let mut state = AUDIO.lock();
        stop_locked(&mut state, &host);
    }
    0
}

unsafe extern "C" fn usb_audio_release() -> i32 {
    // One lock acquisition: stop the stream while the host is still usable,
    // then free the staging ring. A concurrent submit cannot slip in between.
    let host = host();
    let mut state = AUDIO.lock();
    if let Some(host) = host {
        stop_locked(&mut state, &host);
    }
    if !state.ring.is_null() {
        dma_free(state.ring, state.ring_bytes as u64);
    }
    state.reset();
    0
}

const SINK_NAME: &[u8] = b"USB Audio UAC1";

/// PCM sink registered with the kernel audio facade. Immutable driver-owned
/// table: plain C function pointers and a static name.
pub static AUDIO_OPS: AudioOpsV1 = AudioOpsV1 {
    version: 1,
    size: AUDIO_OPS_SIZE,
    name: SINK_NAME.as_ptr(),
    name_len: SINK_NAME.len() as u32,
    caps: 0,
    priority: 85,
    probe: Some(usb_audio_probe),
    submit_pcm: Some(usb_audio_submit_pcm),
    start: Some(usb_audio_start),
    stop: Some(usb_audio_stop),
    set_volume: Some(usb_audio_set_volume),
    get_volume: Some(usb_audio_get_volume),
    is_streaming: Some(usb_audio_is_streaming),
    position: Some(usb_audio_position),
    quiesce: Some(usb_audio_quiesce),
    release: Some(usb_audio_release),
    reserved: [0; 4],
};

// =========================================================================
// Module lifecycle
// =========================================================================

static REGISTERED_SLOT: AtomicU32 = AtomicU32::new(u32::MAX);

/// Register the PCM sink if a USB host transport is attached.
///
/// `audio_pcm_register` runs [`AUDIO_OPS`]'s probe first; with no transport
/// (today's APDRV ABI) the facade refuses the sink and the module stays
/// inert instead of shadowing a working backend. Loading never fails the
/// boot: the module is simply not used.
fn try_register() {
    if REGISTERED_SLOT.load(Ordering::Acquire) != u32::MAX {
        return;
    }
    match audio_pcm_register(&AUDIO_OPS) {
        Some(slot) => {
            REGISTERED_SLOT.store(slot, Ordering::Release);
            log("USB audio: PCM sink registered\n");
        }
        None => {
            log("USB audio: no UAC1 transport; PCM sink not registered\n");
        }
    }
}

#[no_mangle]
pub extern "C" fn driver_init() -> i32 {
    try_register();
    0
}

/// The module has no PCI identity of its own: the USB Audio function sits
/// behind the xHCI controller, which another driver owns. The empty match
/// table means this is never called by the PCI probe walk.
#[no_mangle]
pub extern "C" fn driver_probe(handle: u32) -> i32 {
    let _ = handle;
    PROBE_NOMATCH
}

#[no_mangle]
pub extern "C" fn driver_fini() -> i32 {
    let slot = REGISTERED_SLOT.swap(u32::MAX, Ordering::AcqRel);
    if slot != u32::MAX {
        let _ = audio_pcm_unregister(slot);
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_remove(handle: u32) -> i32 {
    let _ = handle;
    driver_fini()
}

#[no_mangle]
pub extern "C" fn apdrv_suspend(handle: u32, state: u32) -> i32 {
    let _ = (handle, state);
    unsafe {
        let _ = usb_audio_quiesce();
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_resume(handle: u32) -> i32 {
    let _ = handle;
    unsafe {
        let _ = usb_audio_start();
    }
    0
}

#[no_mangle]
pub extern "C" fn apdrv_shutdown(handle: u32) -> i32 {
    let _ = handle;
    driver_fini()
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

aegis_driver_sdk::apdrv_module! {
    caps: CAP_DMA_COHERENT | CAP_AUDIO,
    flags: 0,
    // The UAC1 function lives behind the xHCI controller owned by another
    // driver, so this module has no PCI identity to match; it registers its
    // PCM sink from `driver_init` once a USB host transport is attached.
    matches: [],
}
