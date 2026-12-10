// SPDX-License-Identifier: LGPL-2.1-or-later
//! Sun/NeXT AU Audio Demuxer (`au.c` port into Pure Rust).

use vlccore::block::Block;
use vlccore::es::AudioFormat;
use vlccore::fourcc::{
    FourCC, VLC_CODEC_ALAW, VLC_CODEC_F32B, VLC_CODEC_MULAW, VLC_CODEC_S16B, VLC_CODEC_S32B,
    VLC_CODEC_S8,
};
use vlccore::stream::{StreamError, VlcStream};
use vlccore::tick::VlcTick;

pub struct AuDemuxer {
    format: AudioFormat,
    data_offset: u64,
    data_size: u64,
    frame_size: usize,
    total_samples_read: u64,
}

impl AuDemuxer {
    pub fn probe<S: VlcStream>(stream: &mut S) -> Result<Self, StreamError> {
        stream.seek(0)?;
        let mut hdr = [0u8; 24];
        stream.read_exact(&mut hdr)?;
        if &hdr[0..4] != b".snd" {
            return Err(StreamError::Unsupported);
        }

        let data_offset = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        let raw_size = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
        let encoding = u32::from_be_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        let rate = u32::from_be_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]).max(1);
        let channels_u32 = u32::from_be_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]).max(1);
        let channels = u16::try_from(channels_u32).unwrap_or(u16::MAX);

        let (fourcc, bits): (FourCC, u16) = match encoding {
            1 => (VLC_CODEC_MULAW, 8),
            2 => (VLC_CODEC_S8, 8),
            3 => (VLC_CODEC_S16B, 16),
            5 => (VLC_CODEC_S32B, 32),
            6 => (VLC_CODEC_F32B, 32),
            27 => (VLC_CODEC_ALAW, 8),
            _ => return Err(StreamError::Unsupported),
        };

        let data_size = if raw_size == 0xFFFF_FFFF {
            stream.size().unwrap_or(0).saturating_sub(data_offset)
        } else {
            raw_size as u64
        };
        let frame_size = ((bits as usize / 8).max(1)) * (channels as usize);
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
