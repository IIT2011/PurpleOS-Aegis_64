//! USB Audio Class 1.0 descriptor parsing.
//!
//! Ported from `parse_uac1` in `src/drivers/audio_usb.rs`. The parser walks a
//! cached configuration descriptor and returns the first playback path that
//! can carry 48 kHz 16-bit stereo PCM:
//!
//! * an AudioControl interface (class 1, subclass 1) with a Feature Unit,
//! * an AudioStreaming interface (class 1, subclass 2) whose alternate
//!   setting carries an isochronous OUT endpoint,
//! * a Type I PCM format with two channels, a 16-bit subframe and 48 kHz in
//!   its discrete or continuous sample-rate list.
//!
//! The module is pure `core` code with no MMIO or allocation, so it can be
//! exercised on the host target as well as in the driver.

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

/// Endpoint attribute: sampling frequency control supported.
const UAC_EP_ATTR_SAMPLE_RATE: u8 = 0x01;

/// PCM format the playback path is required to support.
pub const SAMPLE_RATE: u32 = 48_000;
pub const PCM_CHANNELS: u8 = 2;
pub const PCM_SUBFRAME: u8 = 2;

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
pub struct Uac1Info {
    /// AudioControl interface number.
    pub ac_iface: u8,
    /// AudioStreaming interface number and alternate setting carrying the
    /// isochronous OUT endpoint.
    pub as_iface: u8,
    pub as_alt: u8,
    pub ep_addr: u8,
    pub ep_mps: u16,
    pub ep_interval: u8,
    /// The streaming endpoint exposes the sampling-frequency control.
    pub ep_sample_rate: bool,
    pub channels: u8,
    pub subframe: u8,
    /// Discrete sample rates advertised by the format descriptor.
    pub rates: [u32; 8],
    pub rate_count: usize,
    /// The format descriptor advertises a continuous [low, high] range.
    pub continuous: bool,
    pub rate_low: u32,
    pub rate_high: u32,
    /// Feature Unit on the playback path (0 when none was found).
    pub feature_unit: u8,
    pub has_mute: bool,
    pub has_volume: bool,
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
        self.rates.iter().take(self.rate_count).any(|&r| r == rate)
    }
}

/// Store `value` at `count` when the fixed array still has room, then bump
/// `count`. Bounded by construction so the parser never panics.
fn push_bounded<T: Copy>(array: &mut [T], count: &mut usize, value: T) {
    if let Some(slot) = array.get_mut(*count) {
        *slot = value;
        *count += 1;
    }
}

fn le24(bytes: &[u8]) -> u32 {
    match (bytes.first(), bytes.get(1), bytes.get(2)) {
        (Some(a), Some(b), Some(c)) => u32::from(*a) | (u32::from(*b) << 8) | (u32::from(*c) << 16),
        _ => 0,
    }
}

/// Bounds-checked descriptor byte: out-of-range reads yield 0. Callers
/// validate the descriptor length first, so the fallback is unreachable for
/// well-formed descriptors and keeps the parser panic-free.
fn at(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().unwrap_or(0)
}

/// Parse a cached configuration descriptor and return the first UAC1 playback
/// path that can carry 48 kHz 16-bit stereo PCM.
pub fn parse_uac1(config: &[u8]) -> Option<Uac1Info> {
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
        let length = usize::from(at(config, offset));
        if length < 2 || offset + length > config.len() {
            break;
        }
        let kind = at(config, offset + 1);
        match kind {
            DESC_INTERFACE if length >= 9 => {
                cur_iface = at(config, offset + 2);
                cur_alt = at(config, offset + 3);
                cur_class = at(config, offset + 5);
                cur_subclass = at(config, offset + 6);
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
                let subtype = at(config, offset + 2);
                if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOCONTROL {
                    match subtype {
                        UAC_FEATURE_UNIT if length >= 7 => {
                            let control_size = usize::from(at(config, offset + 5));
                            let mut mute = false;
                            let mut volume = false;
                            if control_size >= 1 {
                                let master = at(config, offset + 6);
                                mute = master & 0x01 != 0;
                                volume = master & 0x02 != 0;
                            }
                            push_bounded(
                                &mut feature_units,
                                &mut feature_count,
                                FeatureUnitDesc {
                                    id: at(config, offset + 3),
                                    source: at(config, offset + 4),
                                    mute,
                                    volume,
                                },
                            );
                        }
                        UAC_INPUT_TERMINAL if length >= 12 => {
                            let terminal_type =
                                u16::from_le_bytes([at(config, offset + 4), at(config, offset + 5)]);
                            if terminal_type == UAC_TERMINAL_STREAMING {
                                push_bounded(
                                    &mut streaming_terminals,
                                    &mut streaming_count,
                                    at(config, offset + 3),
                                );
                            }
                        }
                        UAC_OUTPUT_TERMINAL if length >= 9 => {
                            push_bounded(
                                &mut output_sources,
                                &mut output_count,
                                at(config, offset + 7),
                            );
                        }
                        _ => {}
                    }
                } else if cur_class == 0x01 && cur_subclass == SUBCLASS_AUDIOSTREAMING {
                    match subtype {
                        UAC_AS_GENERAL if length >= 7 => {
                            format_tag =
                                u16::from_le_bytes([at(config, offset + 5), at(config, offset + 6)]);
                        }
                        UAC_FORMAT_TYPE if length >= 8 => {
                            if at(config, offset + 3) == UAC_FORMAT_TYPE_I {
                                channels = at(config, offset + 4);
                                subframe = at(config, offset + 5);
                                bit_res = at(config, offset + 6);
                                let kinds = usize::from(at(config, offset + 7));
                                if kinds == 0 && length >= 14 {
                                    continuous = true;
                                    rate_low = config.get(offset + 8..).map(le24).unwrap_or(0);
                                    rate_high = config.get(offset + 11..).map(le24).unwrap_or(0);
                                } else {
                                    for entry in 0..kinds {
                                        let base = offset + 8 + entry * 3;
                                        let Some(bytes) = config.get(base..base + 3) else {
                                            break;
                                        };
                                        let Some(slot) = rates.get_mut(rate_count) else {
                                            break;
                                        };
                                        *slot = le24(bytes);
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
                    let address = at(config, offset + 2);
                    let attributes = at(config, offset + 3) & 0x03;
                    let mps = u16::from_le_bytes([at(config, offset + 4), at(config, offset + 5)]) & 0x07FF;
                    let interval = at(config, offset + 6);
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
                    && at(config, offset + 2) == UAC_EP_GENERAL
                    && at(config, offset + 3) & UAC_EP_ATTR_SAMPLE_RATE != 0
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
    for unit in feature_units.iter().take(feature_count) {
        if streaming_terminals
            .iter()
            .take(streaming_count)
            .any(|&terminal| terminal == unit.source)
        {
            chosen = *unit;
            break;
        }
    }
    if chosen.id == 0 {
        for unit in feature_units.iter().take(feature_count) {
            if output_sources
                .iter()
                .take(output_count)
                .any(|&source| source == unit.id)
            {
                chosen = *unit;
                break;
            }
        }
    }
    if chosen.id == 0 {
        for unit in feature_units.iter().take(feature_count) {
            if unit.volume {
                chosen = *unit;
                break;
            }
        }
    }
    if chosen.id == 0 {
        for unit in feature_units.iter().take(feature_count) {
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
