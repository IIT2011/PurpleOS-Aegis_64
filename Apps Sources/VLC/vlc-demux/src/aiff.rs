// SPDX-License-Identifier: LGPL-2.1-or-later
//! Apple IFF/AIFF Audio Demuxer (`aiff.c` port into Pure Rust).

use vlccore::block::Block;
use vlccore::es::AudioFormat;
use vlccore::fourcc::{VLC_CODEC_S16B, VLC_CODEC_S32B, VLC_CODEC_S8};
use vlccore::stream::{StreamError, VlcStream};
use vlccore::tick::VlcTick;

pub struct AiffDemuxer {
    format: AudioFormat,
    data_offset: u64,
    data_size: u64,
    frame_size: usize,
    total_samples_read: u64,
}

fn parse_ieee80_sample_rate(b: &[u8; 10]) -> u32 {
    let exp = (((b[0] as i32 & 0x7F) << 8) | (b[1] as i32)) - 16383;
    let mant = u64::from_be_bytes([b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9]]);
    if exp < 0 || exp > 31 {
        return 44100;
    }
    let shift = 63 - exp;
    (mant >> shift) as u32
}

impl AiffDemuxer {
    pub fn probe<S: VlcStream>(stream: &mut S) -> Result<Self, StreamError> {
        stream.seek(0)?;
        let mut hdr = [0u8; 12];
        stream.read_exact(&mut hdr)?;
        if &hdr[0..4] != b"FORM" || (&hdr[8..12] != b"AIFF" && &hdr[8..12] != b"AIFC") {
            return Err(StreamError::Unsupported);
        }

        let mut channels = 2u16;
        let mut bits = 16u16;
        let mut rate = 44100u32;
        let mut found_comm = false;
        let mut data_offset = 0u64;
        let mut data_size = 0u64;

        loop {
            let mut ch = [0u8; 8];
            if stream.read_exact(&mut ch).is_err() {
                break;
            }
            let csize = u32::from_be_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
            let pos = stream.tell();
            if &ch[0..4] == b"COMM" && csize >= 18 {
                let mut comm = [0u8; 18];
                stream.read_exact(&mut comm)?;
                channels = u16::from_be_bytes([comm[0], comm[1]]).max(1);
                bits = u16::from_be_bytes([comm[6], comm[7]]).max(8);
                let mut f80 = [0u8; 10];
                f80.copy_from_slice(&comm[8..18]);
                rate = parse_ieee80_sample_rate(&f80).max(1);
                found_comm = true;
            } else if &ch[0..4] == b"SSND" && csize >= 8 {
                let mut ssnd = [0u8; 8];
                stream.read_exact(&mut ssnd)?;
                let ssnd_off = u32::from_be_bytes([ssnd[0], ssnd[1], ssnd[2], ssnd[3]]) as u64;
                data_offset = pos + 8 + ssnd_off;
                data_size = csize.saturating_sub(8 + ssnd_off);
                break;
            }
            let padded = csize + (csize & 1);
            stream.seek(pos + padded)?;
        }

        if !found_comm || data_offset == 0 {
            return Err(StreamError::Unsupported);
        }

        let fourcc = match bits {
            8 => VLC_CODEC_S8,
            16 => VLC_CODEC_S16B,
            32 => VLC_CODEC_S32B,
            _ => VLC_CODEC_S16B,
        };
        let frame_size = ((bits as usize + 7) / 8) * (channels as usize);
        stream.seek(data_offset)?;

        Ok(Self {
            format: AudioFormat::new(fourcc, channels, rate, bits),
            data_offset,
            data_size,
            frame_size,
            total_samples_read: 0,
        })
    }

    pub fn format(&self) -> &AudioFormat {
        &self.format
    }

    pub fn demux_block<S: VlcStream>(
        &mut self,
        stream: &mut S,
        samples_per_frame: usize,
    ) -> Result<Option<Block>, StreamError> {
        let pos = stream.tell();
        let end = self.data_offset.saturating_add(self.data_size);
        if pos >= end {
            return Ok(None);
        }
        let want = samples_per_frame * self.frame_size;
        let avail = (end - pos) as usize;
        let to_read = want.min(avail);
        if to_read == 0 {
            return Ok(None);
        }
        let mut buf = alloc::vec![0u8; to_read];
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);

        let frames = (n / self.frame_size.max(1)) as u64;
        let rate = self.format.rate.max(1) as i64;
        let pts = VlcTick::from_nanos(((self.total_samples_read as i64) * 1_000_000_000) / rate);
        self.total_samples_read += frames;

        let mut blk = Block::from_slice(&buf);
        blk.pts = pts;
        blk.dts = pts;
        blk.length = VlcTick::from_nanos(((frames as i64) * 1_000_000_000) / rate);
        Ok(Some(blk))
    }
}
