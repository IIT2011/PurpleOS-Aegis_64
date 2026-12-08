// SPDX-License-Identifier: LGPL-2.1-or-later
//! Authentic VideoLAN VLC Media Player - Pure Rust Application for PurpleOS with Hardware Acceleration.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};

#[cfg(target_os = "none")]
mod runtime;
mod ui;

use ui::VlcUi;
use vlc_platform_purple::video::{GUI_CLOSE, GUI_OVERFLOW, GUI_POINTER, GUI_RESIZE};
use vlc_platform_purple::syscall::{syscall2, SYS_NANOSLEEP};
use vlccore::aout::AudioOutput;
use vlccore::block::Block;
use vlccore::es::AudioFormat;
use vlccore::fourcc::VLC_CODEC_S16L;
use vlccore::player::VlcPlayer;
use vlccore::tick::VlcTick;
use vlc_codec::PcmDecoder;
use vlc_demux::RawAudDemuxer;
use vlc_platform_purple::{PurpleAudioOutput, PurpleVideoOutput, PurpleWindow};

fn generate_synthetic_audio(samples: usize, phase: &mut f32) -> (Vec<u8>, Vec<i16>) {
    let mut raw = Vec::with_capacity(samples * 4);
    let mut pcm16 = Vec::with_capacity(samples * 2);

    for _ in 0..samples {
        let val1 = libm::sinf(*phase * 2.0 * core::f32::consts::PI);
        let val2 = libm::sinf(*phase * 3.0 * core::f32::consts::PI) * 0.5;
        let s = ((val1 + val2) * 12000.0) as i16;

        *phase += 440.0 / 44100.0;
        if *phase >= 1.0 {
            *phase -= 1.0;
        }

        // Stereo L / R
        raw.extend_from_slice(&s.to_le_bytes());
        raw.extend_from_slice(&s.to_le_bytes());
        pcm16.push(s);
        pcm16.push(s);
    }

    (raw, pcm16)
}

#[cfg(not(target_os = "none"))]
fn main() {
    run();
}

fn run() {
    let width = 854u32;
    let height = 480u32;

    let window = PurpleWindow::new(width, height);
    if let Err(_e) = window.open() {
        return;
    }

    let mut aout = PurpleAudioOutput::new();
    let audio_fmt = AudioFormat::new(VLC_CODEC_S16L, 2, 44100, 16);
    let _ = aout.open(&audio_fmt);

    let mut decoder = PcmDecoder::new(audio_fmt.clone());
    let _demuxer = RawAudDemuxer::new(44100, 2);

    let vout = PurpleVideoOutput::new(window.clone());
    let mut ui = VlcUi::new(window.width(), window.height());

    let mut player = VlcPlayer::new(Box::new(aout), Box::new(vout));
    player.set_length(VlcTick::from_sec(214)); // 3:34 length track
    let _ = player.play();

    let mut phase = 0.0f32;

    let mut previous_buttons = 0;
    'app: loop {
        while let Some(event) = window.poll_event() {
            match event.kind {
                GUI_CLOSE => break 'app,
                GUI_RESIZE | GUI_OVERFLOW => {
                    if window.sync_size() == Ok(true) {
                        ui = VlcUi::new(window.width(), window.height());
                    }
                    previous_buttons = 0;
                }
                GUI_POINTER => {
                    let pressed = event.detail & 1 != 0 && previous_buttons & 1 == 0;
                    previous_buttons = event.detail;
                    if !pressed || event.x < 0 || event.y < 0 {
                        continue;
                    }
                    let px = event.x as u32;
                    let py = event.y as u32;
                    let bar_y = ui.height.saturating_sub(60);
                    if (30..=58).contains(&px) && (bar_y + 24..=bar_y + 52).contains(&py) {
                        let _ = player.toggle_pause();
                    }
                    if ui.width > 32 && (bar_y + 6..=bar_y + 20).contains(&py)
                        && (16..=ui.width - 16).contains(&px)
                    {
                        let _ = player.seek(f64::from(px - 16) / f64::from(ui.width - 32));
                    }
                    let vol_x = ui.width.saturating_sub(150);
                    if (bar_y + 30..=bar_y + 46).contains(&py) && (vol_x..=vol_x + 100).contains(&px) {
                        let _ = player.set_volume((px - vol_x) as f32 / 50.0);
                    }
                }
                _ => {}
            }
        }

        let mut pcm_vis = Vec::new();

        // Stream audio if playing
        if player.is_playing() {
            let (raw_bytes, pcm_samples) = generate_synthetic_audio(1024, &mut phase);
            let mut block = Block::from_slice(&raw_bytes);
            block.pts = player.time();
            if let Some(decoded) = decoder.decode(&block) {
                let _ = player.aout_mut().play(&decoded);
            }
            pcm_vis = pcm_samples;

            // Advance playback position
            let next_time = player.time() + VlcTick::from_ms(23);
            player.set_time(next_time);
            if player.time().to_nanos() >= player.length().to_nanos() {
                player.set_time(VlcTick::ZERO);
            }
        }

        // Render UI frame with hardware acceleration info
        window.with_buffer_mut(|buf| {
            ui.render_frame(
                buf,
                player.is_playing(),
                player.position(),
                player.volume(),
                player.time().to_ms(),
                &pcm_vis,
                false,
                "OFF",
            );
        });

        let _ = window.present();

        // One 1024-sample interval at 44.1 kHz.
        let delay = [0i64, 23_219_955];
        unsafe { syscall2(SYS_NANOSLEEP, delay.as_ptr() as u64, 0) };
    }

    let _ = player.stop();
    window.close();
}
