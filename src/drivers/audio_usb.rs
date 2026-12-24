//! USB Audio Class 1 playback driver on top of the xHCI host driver.
//!
//! A UAC1 playback function is described by an AudioControl interface
//! (class 1, subclass 1) with a Feature Unit and an AudioStreaming interface
//! (class 1, subclass 2) whose alternate setting 1 carries an isochronous OUT
//! endpoint. The driver parses the cached configuration descriptor exported by
//! `usb.rs`, selects 48 kHz 16-bit stereo PCM, opens the streaming alternate
//! setting, programs the endpoint sampling-frequency control and feeds
//! isochronous TDs from the PCM submitted by the audio facade.
//!
//! Descriptor and request layouts follow the USB Audio Class 1.0
//! specification (Audio Device Class Definition 1.0) and the Linux UAPI header
//! `linux/usb/audio.h`.

use crate::drivers::audio_backend::AudioBackend;
use crate::drivers::{dma, purple_detect, serial, usb};
use crate::sync::Spinlock;

// ---- Descriptor constants (UAC1) ----
const DESC_INTERFACE: u8 = 0x04;
const DESC_ENDPOINT: u8 = 0x05;
const DESC_CS_INTERFACE: u8 = 0x24;
const DESC_CS_ENDPOINT: u8 = 0x25;

const SUBCLASS_AUDIOCONTROL: u8 = 0x01;
const SUBCLASS_AUDIOSTREAMING: u8 = 0x02;

const UAC_INPUT_TERMINAL: u8 = 0x02;
const UAC_OUTPUT_TERMINAL: u8 = 0x03;
const UAC_FEATURE_UNIT: u8 = 0x06;
const UAC_AS_GENERAL: u8 = 0x01;
const UAC_FORMAT_TYPE: u8 = 0x02;
const UAC_EP_GENERAL: u8 = 0x01;

const UAC_FORMAT_TYPE_I: u8 = 0x01;
const UAC_FORMAT_TAG_PCM: u16 = 0x0001;
const UAC_TERMINAL_STREAMING: u16 = 0x0101;

const UAC_SET_CUR: u8 = 0x01;
#[allow(dead_code)]
const UAC_GET_CUR: u8 = 0x81;
const UAC_GET_MIN: u8 = 0x82;
const UAC_GET_MAX: u8 = 0x83;
#[allow(dead_code)]
const UAC_GET_RES: u8 = 0x84;

const UAC_FU_MUTE: u8 = 0x01;
const UAC_FU_VOLUME: u8 = 0x02;

/// Endpoint sampling-frequency control selector (0x0100).
const UAC_EP_SAMPLING_FREQ: u16 = 0x0100;
/// Endpoint attribute: sampling frequency control supported.
const UAC_EP_ATTR_SAMPLE_RATE: u8 = 0x01;

const SAMPLE_RATE: u32 = 48_000;
const PCM_CHANNELS: u8 = 2;
const PCM_SUBFRAME: u8 = 2;

/// Frames kept in the isochronous staging ring. One TD is queued per frame.
const FRAME_RING: usize = 16;
const DEFAULT_VOLUME: u8 = 200;

/// Largest configuration descriptor the parser accepts.
const MAX_DESCRIPTOR_BYTES: usize = 1024;

#[derive(Copy, Clone)]
struct FeatureUnitDesc {
    id: u8,
    source: u8,
    mute: bool,
    volume: bool,
}

impl FeatureUnitDesc {
    const fn empty() -> Self {
        Self {
            id: 0,
            source: 0,
            mute: false,
            volume: false,
        }
    }
}

/// Everything the playback driver needs from the UAC1 descriptor set.
#[derive(Copy, Clone)]
struct Uac1Info {
    ac_iface: u8,
    as_iface: u8,
    as_alt: u8,
    ep_addr: u8,
    ep_mps: u16,
    ep_interval: u8,
    ep_sample_rate: bool,
    channels: u8,
    subframe: u8,
    rates: [u32; 8],
    rate_count: usize,
    continuous: bool,
    rate_low: u32,
    rate_high: u32,
    feature_unit: u8,
    has_mute: bool,
    has_volume: bool,
}

impl Uac1Info {
    const fn empty() -> Self {
        Self {
            ac_iface: 0,
            as_iface: 0,
            as_alt: 0,
            ep_addr: 0,
            ep_mps: 0,
            ep_interval: 0,
            ep_sample_rate: false,
            channels: 0,
            subframe: 0,
            rates: [0; 8],
            rate_count: 0,
            continuous: false,
            rate_low: 0,
            rate_high: 0,
            feature_unit: 0,
            has_mute: false,
            has_volume: false,
        }
    }

    fn supports_rate(&self, rate: u32) -> bool {
        if self.continuous {
            return self.rate_low <= rate && rate <= self.rate_high;
        }
        self.rates[..self.rate_count.min(self.rates.len())].contains(&rate)
    }
}

fn le24(bytes: &[u8]) -> u32 {
    match (bytes.first(), bytes.get(1), bytes.get(2)) {
        (Some(a), Some(b), Some(c)) => u32::from(*a) | (u32::from(*b) << 8) | (u32::from(*c) << 16),
        _ => 0,
    }
}

/// Parse the cached configuration descriptor and return the first UAC1
/// playback path that can carry 48 kHz 16-bit stereo PCM.
fn parse_uac1(config: &[u8]) -> Option<Uac1Info> {
    let mut info = Uac1Info::empty();
    let mut ac_iface: Option<u8> = None;
    let mut cur_iface = 0xFFu8;
    let mut cur_alt = 0u8;
    let mut cur_class = 0u8;
    let mut cur_subclass = 0u8;

    // Per-AS-interface candidate state.
    let mut format_tag = 0u16;
    let mut channels = 0u8;
    let mut subframe = 0u8;
    let mut bit_res = 0u8;
    let mut rates = [0u32; 8];
    let mut rate_count = 0usize;
    let mut continuous = false;
    let mut rate_low = 0u32;
    let mut rate_high = 0u32;

    let mut feature_units = [FeatureUnitDesc::empty(); 4];
    let mut feature_count = 0usize;
    let mut streaming_terminals = [0u8; 4];
    let mut streaming_count = 0usize;
    let mut output_sources = [0u8; 8];
    let mut output_count = 0usize;

    let mut offset = 0usize;
    while offset + 2 <= config.len() {
        let length = usize::from(config[offset]);
        if length < 2 || offset + length > config.len() {
            break;
        }
        let kind = config[offset + 1];
        match kind {
            DESC_INTERFACE if length >= 9 => {
                cur_iface = config[offset + 2];
                cur_alt = config[offset + 3];
                cur_class = config[offset + 5];
                cur_subclass = config[offset + 6];
                if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOCONTROL {
                    ac_iface = Some(cur_iface);
                }
                if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOSTREAMING {
                    // New alternate setting: its class-specific descriptors
                    // describe a fresh format.
                    format_tag = 0;
                    channels = 0;
                    subframe = 0;
                    bit_res = 0;
                    rate_count = 0;
                    continuous = false;
                    rate_low = 0;
                    rate_high = 0;
                }
            }
            DESC_CS_INTERFACE if length >= 3 => {
                let subtype = config[offset + 2];
                if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOCONTROL {
                    match subtype {
                        UAC_FEATURE_UNIT if length >= 7 => {
                            if feature_count < feature_units.len() {
                                let control_size = usize::from(config[offset + 5]);
                                let mut mute = false;
                                let mut volume = false;
                                if control_size >= 1 {
                                    let master = config[offset + 6];
                                    mute = master & 0x01 != 0;
                                    volume = master & 0x02 != 0;
                                }
                                feature_units[feature_count] = FeatureUnitDesc {
                                    id: config[offset + 3],
                                    source: config[offset + 4],
                                    mute,
                                    volume,
                                };
                                feature_count += 1;
                            }
                        }
                        UAC_INPUT_TERMINAL if length >= 12 => {
                            let terminal_type =
                                u16::from_le_bytes([config[offset + 4], config[offset + 5]]);
                            if terminal_type == UAC_TERMINAL_STREAMING
                                && streaming_count < streaming_terminals.len()
                            {
                                streaming_terminals[streaming_count] = config[offset + 3];
                                streaming_count += 1;
                            }
                        }
                        UAC_OUTPUT_TERMINAL if length >= 9 => {
                            if output_count < output_sources.len() {
                                output_sources[output_count] = config[offset + 7];
                                output_count += 1;
                            }
                        }
                        _ => {}
                    }
                } else if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOSTREAMING {
                    match subtype {
                        UAC_AS_GENERAL if length >= 7 => {
                            format_tag =
                                u16::from_le_bytes([config[offset + 5], config[offset + 6]]);
                        }
                        UAC_FORMAT_TYPE if length >= 8 => {
                            if config[offset + 3] == UAC_FORMAT_TYPE_I {
                                channels = config[offset + 4];
                                subframe = config[offset + 5];
                                bit_res = config[offset + 6];
                                let kinds = usize::from(config[offset + 7]);
                                if kinds == 0 && length >= 14 {
                                    continuous = true;
                                    rate_low = le24(&config[offset + 8..]);
                                    rate_high = le24(&config[offset + 11..]);
                                } else {
                                    for entry in 0..kinds.min(rates.len()) {
                                        if rate_count >= rates.len() {
                                            break;
                                        }
                                        let base = offset + 8 + entry * 3;
                                        if base + 3 > config.len() {
                                            break;
                                        }
                                        rates[rate_count] = le24(&config[base..]);
                                        rate_count += 1;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            DESC_ENDPOINT if length >= 7 => {
                if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOSTREAMING && cur_alt >= 1 {
                    let address = config[offset + 2];
                    let attributes = config[offset + 3] & 0x03;
                    let mps = u16::from_le_bytes([config[offset + 4], config[offset + 5]]) & 0x07FF;
                    let interval = config[offset + 6];
                    let playable = attributes == 1
                        && (address & 0x80) == 0
                        && channels == PCM_CHANNELS
                        && subframe == PCM_SUBFRAME
                        && bit_res >= 16
                        && (format_tag == 0 || format_tag == UAC_FORMAT_TAG_PCM)
                        && {
                            let candidate = Uac1Info {
                                channels,
                                subframe,
                                continuous,
                                rate_low,
                                rate_high,
                                rates,
                                rate_count,
                                ..Uac1Info::empty()
                            };
                            candidate.supports_rate(SAMPLE_RATE)
                        };
                    if playable && info.ep_addr == 0 {
                        info.as_iface = cur_iface;
                        info.as_alt = cur_alt;
                        info.ep_addr = address;
                        info.ep_mps = mps;
                        info.ep_interval = interval;
                        info.channels = channels;
                        info.subframe = subframe;
                        info.rates = rates;
                        info.rate_count = rate_count;
                        info.continuous = continuous;
                        info.rate_low = rate_low;
                        info.rate_high = rate_high;
                    }
                }
            }
            DESC_CS_ENDPOINT if length >= 4 => {
                if cur_class == 0x01
                    && cur_subclass == SUBCLASS_AUDIOSTREAMING
                    && cur_alt >= 1
                    && config[offset + 2] == UAC_EP_GENERAL
                    && config[offset + 3] & UAC_EP_ATTR_SAMPLE_RATE != 0
                    && info.ep_addr != 0
                    && cur_iface == info.as_iface
                    && cur_alt == info.as_alt
                {
                    info.ep_sample_rate = true;
                }
            }
            _ => {}
        }
        offset += length;
    }

    info.ac_iface = ac_iface?;
    if info.ep_addr == 0 {
        return None;
    }

    // Prefer a Feature Unit on the playback path: fed by the USB streaming
    // terminal first, then one feeding an output terminal.
    let mut chosen = FeatureUnitDesc::empty();
    for unit in &feature_units[..feature_count] {
        if streaming_terminals[..streaming_count].contains(&unit.source) {
            chosen = *unit;
            break;
        }
    }
    if chosen.id == 0 {
        for unit in &feature_units[..feature_count] {
            if output_sources[..output_count].contains(&unit.id) {
                chosen = *unit;
                break;
            }
        }
    }
    if chosen.id == 0 {
        for unit in &feature_units[..feature_count] {
            if unit.volume {
                chosen = *unit;
                break;
            }
        }
    }
    if chosen.id == 0 {
        for unit in &feature_units[..feature_count] {
            if unit.mute {
                chosen = *unit;
                break;
            }
        }
    }
    info.feature_unit = chosen.id;
    info.has_mute = chosen.mute;
    info.has_volume = chosen.volume;
    Some(info)
}

// ---- Class requests ----

#[derive(Copy, Clone)]
#[allow(dead_code)]
struct FeatureUnit {
    device: usize,
    ac_iface: u8,
    id: u8,
    has_mute: bool,
    has_volume: bool,
}

fn feature_set(unit: &FeatureUnit, selector: u8, channel: u8, value: &[u8]) -> bool {
    let mut buffer = [0u8; 2];
    let length = value.len().min(buffer.len());
    buffer[..length].copy_from_slice(&value[..length]);
    usb::audio_control(
        unit.device,
        0x21, // class, interface, host-to-device
        UAC_SET_CUR,
        (u16::from(selector) << 8) | u16::from(channel),
        (u16::from(unit.id) << 8) | u16::from(unit.ac_iface),
        &mut buffer[..length],
    )
}

fn feature_get(unit: &FeatureUnit, request: u8, selector: u8, channel: u8, out: &mut [u8]) -> bool {
    let length = out.len().min(2);
    let mut buffer = [0u8; 2];
    let ok = usb::audio_control(
        unit.device,
        0xA1, // class, interface, device-to-host
        request,
        (u16::from(selector) << 8) | u16::from(channel),
        (u16::from(unit.id) << 8) | u16::from(unit.ac_iface),
        &mut buffer[..length],
    );
    if ok {
        out[..length].copy_from_slice(&buffer[..length]);
    }
    ok
}

// ---- Driver state ----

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
    /// Sequence number of the next frame to fill; frames below the completed
    /// count are free again.
    write_seq: u32,
    /// Bytes already staged in the current (not yet queued) frame.
    write_off: usize,
    /// Value of the xHCI completion counter when the stream started.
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
            write_seq: 0,
            write_off: 0,
            completed_base: 0,
            stalled: 0,
        }
    }

    fn feature_handle(&self) -> FeatureUnit {
        FeatureUnit {
            device: self.device,
            ac_iface: self.ac_iface,
            id: self.feature_unit,
            has_mute: self.has_mute,
            has_volume: self.has_volume,
        }
    }
}

static AUDIO: Spinlock<UsbAudioState> = Spinlock::new(UsbAudioState::new());

fn volume_value(volume: u8, min: i16, max: i16) -> i16 {
    if max <= min {
        return max;
    }
    let range = i32::from(max) - i32::from(min);
    (i32::from(min) + (range * i32::from(volume)) / 255) as i16
}

fn apply_mute(state: &UsbAudioState, mute: bool) {
    if !state.has_mute || state.feature_unit == 0 {
        return;
    }
    let unit = state.feature_handle();
    let _ = feature_set(&unit, UAC_FU_MUTE, 0, &[u8::from(mute)]);
}

fn apply_volume(state: &UsbAudioState, volume: u8) {
    if !state.has_volume || state.feature_unit == 0 {
        return;
    }
    let unit = state.feature_handle();
    let value = volume_value(volume, state.vol_min, state.vol_max).to_le_bytes();
    let _ = feature_set(&unit, UAC_FU_VOLUME, 0, &value);
}

fn start_locked(state: &mut UsbAudioState) -> bool {
    if !state.ready {
        return false;
    }
    if state.streaming {
        return true;
    }
    if !usb::isoc_pending(state.slot_id, state.ep_dci) {
        state.completed_base = usb::isoc_completed(state.slot_id, state.ep_dci);
        state.write_seq = 0;
        state.write_off = 0;
        state.stalled = 0;
    }
    state.streaming = true;
    apply_mute(state, false);
    true
}

fn stop_locked(state: &mut UsbAudioState) {
    state.streaming = false;
    apply_mute(state, true);
    if !usb::isoc_pending(state.slot_id, state.ep_dci) {
        state.write_off = 0;
    }
}

// ---- Backend entry points ----

fn usb_audio_probe() -> bool {
    let mut state = AUDIO.lock();
    if state.ready {
        return true;
    }

    let devices = usb::audio_device_count();
    for index in 0..devices {
        let Some(info) = usb::audio_device_info(index) else {
            continue;
        };
        let mut descriptor = [0u8; MAX_DESCRIPTOR_BYTES];
        let length = usb::audio_copy_descriptors(index, &mut descriptor);
        if length < 9 {
            continue;
        }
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
        let uframes = usb::service_interval_uframes(info.speed, uac.ep_interval);
        let bytes_per_interval = u64::from(SAMPLE_RATE)
            .saturating_mul(u64::from(uac.channels))
            .saturating_mul(u64::from(uac.subframe))
            .saturating_mul(u64::from(uframes))
            / 8_000;
        if bytes_per_interval == 0
            || bytes_per_interval > u64::from(uac.ep_mps.min(info.ep_max_packet))
            || bytes_per_interval > 4096
        {
            continue;
        }
        let frame_bytes = bytes_per_interval as usize;

        // Open the streaming alternate setting (alt 0 first, then alt 1).
        let _ = usb::audio_control(index, 0x01, 0x0B, 0, u16::from(uac.as_iface), &mut []);
        if !usb::audio_control(
            index,
            0x01,
            0x0B,
            u16::from(uac.as_alt),
            u16::from(uac.as_iface),
            &mut [],
        ) {
            continue;
        }

        // Sampling frequency: 48000 Hz, little endian 24-bit value.
        if uac.ep_sample_rate {
            let mut rate = [
                (SAMPLE_RATE & 0xFF) as u8,
                ((SAMPLE_RATE >> 8) & 0xFF) as u8,
                ((SAMPLE_RATE >> 16) & 0xFF) as u8,
            ];
            if !usb::audio_control(
                index,
                0x22, // class, endpoint, host-to-device
                UAC_SET_CUR,
                UAC_EP_SAMPLING_FREQ,
                u16::from(uac.ep_addr),
                &mut rate,
            ) {
                let _ = usb::audio_control(index, 0x01, 0x0B, 0, u16::from(uac.as_iface), &mut []);
                continue;
            }
        }

        let unit = FeatureUnit {
            device: index,
            ac_iface: uac.ac_iface,
            id: uac.feature_unit,
            has_mute: uac.has_mute,
            has_volume: uac.has_volume,
        };
        let mut vol_min = -0x3F00i16;
        let mut vol_max = 0i16;
        if unit.has_volume && unit.id != 0 {
            let mut raw = [0u8; 2];
            if feature_get(&unit, UAC_GET_MIN, UAC_FU_VOLUME, 0, &mut raw) {
                vol_min = i16::from_le_bytes(raw);
            }
            if feature_get(&unit, UAC_GET_MAX, UAC_FU_VOLUME, 0, &mut raw) {
                vol_max = i16::from_le_bytes(raw);
            }
            if vol_max < vol_min {
                vol_max = vol_min;
            }
        }

        let ring_bytes = frame_bytes.saturating_mul(FRAME_RING);
        // SAFETY: coherent DMA allocation, zeroed by the helper.
        let Some((ring, ring_phys)) = (unsafe { dma::alloc_coherent(ring_bytes) }) else {
            continue;
        };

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
        state.write_seq = 0;
        state.write_off = 0;
        state.completed_base = usb::isoc_completed(info.slot_id, info.ep_dci);
        state.stalled = 0;
        apply_mute(&state, false);

        let _ = purple_detect::register(
            purple_detect::DeviceCategory::Audio,
            "USB Audio",
            "USB",
            "UAC1 playback",
            "USB",
            u64::from(info.slot_id),
            0,
            purple_detect::DeviceState::Active,
        );
        serial::print("Audio: USB Audio Class 1 playback ready (Slot ");
        serial::print_u64(u64::from(info.slot_id));
        serial::print(", ");
        serial::print_u64(frame_bytes as u64);
        serial::println(" bytes/frame, 48 kHz 16-bit stereo)");
        return true;
    }
    false
}

fn usb_audio_submit_pcm(data: &[u8]) -> usize {
    if data.is_empty() {
        return 0;
    }
    let mut state = AUDIO.lock();
    if !state.ready {
        return 0;
    }
    if !state.streaming && !start_locked(&mut state) {
        return 0;
    }

    let mut copied = 0usize;
    while copied < data.len() {
        let completed =
            usb::isoc_completed(state.slot_id, state.ep_dci).wrapping_sub(state.completed_base);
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
        unsafe {
            core::ptr::copy_nonoverlapping(
                data.as_ptr().add(copied),
                state.ring.add(offset),
                count,
            );
        }
        state.write_off += count;
        copied += count;

        if state.write_off == state.frame_bytes {
            // Publish the PCM stores before the TRB references the buffer.
            unsafe { core::arch::x86_64::_mm_mfence() };
            let phys = state.ring_phys + (frame * state.frame_bytes) as u64;
            if usb::isoc_xfer(state.slot_id, state.ep_dci, phys, state.frame_bytes, false) {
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
    copied
}

fn usb_audio_start() {
    let mut state = AUDIO.lock();
    let _ = start_locked(&mut state);
}

fn usb_audio_stop() {
    let mut state = AUDIO.lock();
    stop_locked(&mut state);
}

fn usb_audio_set_volume(volume: u8) {
    let mut state = AUDIO.lock();
    state.volume = volume;
    if !state.ready {
        return;
    }
    apply_volume(&state, volume);
    apply_mute(&state, volume == 0);
}

fn usb_audio_get_volume() -> u8 {
    AUDIO.lock().volume
}

fn usb_audio_available() -> bool {
    AUDIO.lock().ready
}

fn usb_audio_streaming() -> bool {
    AUDIO.lock().streaming
}

fn usb_audio_position() -> u32 {
    let state = AUDIO.lock();
    if !state.ready || state.frame_bytes == 0 {
        return 0;
    }
    let completed =
        usb::isoc_completed(state.slot_id, state.ep_dci).wrapping_sub(state.completed_base);
    completed.wrapping_mul(state.frame_bytes as u32)
}

/// Backend descriptor consumed by the audio facade in `audio.rs`.
pub static BACKEND: AudioBackend = AudioBackend {
    name: "USB Audio",
    probe: usb_audio_probe,
    submit_pcm: usb_audio_submit_pcm,
    start: usb_audio_start,
    stop: usb_audio_stop,
    set_volume: usb_audio_set_volume,
    get_volume: usb_audio_get_volume,
    is_available: usb_audio_available,
    is_streaming: usb_audio_streaming,
    position: usb_audio_position,
};
