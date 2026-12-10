// SPDX-License-Identifier: LGPL-2.1-or-later
//! VLC Audio PCM and Floating Point Converter / Decoder.
//! Port of modules/audio_filter/converter/format.c into Pure Rust.

use alloc::vec::Vec;
use vlccore::block::Block;
use vlccore::es::AudioFormat;
use vlccore::fourcc::{
    VLC_CODEC_ALAW, VLC_CODEC_F32L, VLC_CODEC_MULAW, VLC_CODEC_S16B, VLC_CODEC_S16L,
    VLC_CODEC_S24L, VLC_CODEC_S32B, VLC_CODEC_S32L, VLC_CODEC_S8, VLC_CODEC_U8,
};

#[inline]
fn decode_ulaw(u: u8) -> i16 {
    let u = !u;
    let sign = (u & 0x80) != 0;
    let exponent = ((u >> 4) & 0x07) as u32;
    let mantissa = (u & 0x0F) as i32;
    let mut sample = ((mantissa << 3) + 0x84) << exponent;
    sample -= 0x84;
    if sign { -sample as i16 } else { sample as i16 }
}

#[inline]
fn decode_alaw(a: u8) -> i16 {
    let a = a ^ 0x55;
    let sign = (a & 0x80) == 0;
    let seg = ((a & 0x70) >> 4) as i32;
    let mut t = ((a & 0x0F) as i32) << 4;
    match seg {
        0 => t += 8,
        1 => t += 0x108,
        _ => {
            t += 0x108;
            t <<= seg - 1;
        }
    }
    if sign { t as i16 } else { -t as i16 }
}

pub struct PcmDecoder {
    input_format: AudioFormat,
    output_format: AudioFormat,
}

impl PcmDecoder {
    pub fn new(input_format: AudioFormat) -> Self {
        let output_format = AudioFormat::new(
            VLC_CODEC_S16L,
            input_format.channels,
            input_format.rate,
            16,
        );
        Self {
            input_format,
            output_format,
        }
    }

    pub fn output_format(&self) -> &AudioFormat {
        &self.output_format
    }

    pub fn decode(&mut self, input: &Block) -> Option<Block> {
        if input.is_empty() {
            return None;
        }

        let mut output_data = Vec::new();
        let fcc = self.input_format.fourcc;

        if fcc == VLC_CODEC_S16L {
            output_data = input.data.clone();
        } else if fcc == VLC_CODEC_S16B {
            let chunks = input.data.chunks_exact(2);
            output_data.reserve(chunks.len() * 2);
            for c in chunks {
                let s16 = i16::from_be_bytes([c[0], c[1]]);
                output_data.extend_from_slice(&s16.to_le_bytes());
            }
        } else if fcc == VLC_CODEC_S24L {
            let chunks = input.data.chunks_exact(3);
            output_data.reserve(chunks.len() * 2);
            for c in chunks {
                let s16 = i16::from_le_bytes([c[1], c[2]]);
                output_data.extend_from_slice(&s16.to_le_bytes());
            }
        } else if fcc == VLC_CODEC_S32L {
            let chunks = input.data.chunks_exact(4);
            output_data.reserve(chunks.len() * 2);
            for c in chunks {
                let s32 = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                output_data.extend_from_slice(&((s32 >> 16) as i16).to_le_bytes());
            }
        } else if fcc == VLC_CODEC_S32B {
            let chunks = input.data.chunks_exact(4);
            output_data.reserve(chunks.len() * 2);
            for c in chunks {
                let s32 = i32::from_be_bytes([c[0], c[1], c[2], c[3]]);
                output_data.extend_from_slice(&((s32 >> 16) as i16).to_le_bytes());
            }
        } else if fcc == VLC_CODEC_F32L {
            let chunks = input.data.chunks_exact(4);
            output_data.reserve(chunks.len() * 2);
            for chunk in chunks {
                let f = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let clamped = f.clamp(-1.0, 1.0);
                let sample_i16 = (clamped * 32767.0) as i16;
                output_data.extend_from_slice(&sample_i16.to_le_bytes());
            }
        } else if fcc == VLC_CODEC_MULAW {
            output_data.reserve(input.data.len() * 2);
            for &b in &input.data {
                output_data.extend_from_slice(&decode_ulaw(b).to_le_bytes());
            }
        } else if fcc == VLC_CODEC_ALAW {
            output_data.reserve(input.data.len() * 2);
            for &b in &input.data {
                output_data.extend_from_slice(&decode_alaw(b).to_le_bytes());
            }
        } else if fcc == VLC_CODEC_S8 {
            output_data.reserve(input.data.len() * 2);
            for &s8_val in &input.data {
                let s16 = ((s8_val as i8) as i16) << 8;
                output_data.extend_from_slice(&s16.to_le_bytes());
            }
        } else if fcc == VLC_CODEC_U8 || self.input_format.bits_per_sample == 8 {
            output_data.reserve(input.data.len() * 2);
            for &u8_val in &input.data {
                let s16 = (u8_val as i16 - 128) << 8;
                output_data.extend_from_slice(&s16.to_le_bytes());
            }
        } else {
            output_data = input.data.clone();
        }

        let mut out = Block::from_slice(&output_data);
        out.pts = input.pts;
        out.dts = input.dts;
        out.length = input.length;
        Some(out)
    }
}
