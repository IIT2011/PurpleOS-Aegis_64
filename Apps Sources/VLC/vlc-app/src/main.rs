// SPDX-License-Identifier: LGPL-2.1-or-later
//! Authentic VideoLAN VLC Media Player - Pure Rust Application for PurpleOS with Hardware Acceleration.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

extern crate alloc;

use alloc::{boxed::Box, vec::Vec};

#[cfg(target_os = "none")]
mod runtime;
mod inter;
mod logo;
mod ui;

use logo::OfficialLogos;
use ui::{UiAction, UiState, VlcUi};
use vlc_platform_purple::accel::{PurpleHardwareAccelerator, RenderSceneParams};
use vlc_platform_purple::fs::{list_audio_files, PurpleFileStream};
use vlc_platform_purple::video::{GUI_CLOSE, GUI_KEY, GUI_OVERFLOW, GUI_POINTER, GUI_RESIZE};
use vlc_platform_purple::syscall::{syscall2, SYS_NANOSLEEP};
use vlccore::aout::AudioOutput;
use vlccore::block::Block;
use vlccore::es::AudioFormat;
use vlccore::fourcc::VLC_CODEC_S16L;
use vlccore::player::VlcPlayer;
use vlccore::playlist::{Playlist, PlaylistItem};
use vlccore::tick::VlcTick;
use vlc_codec::PcmDecoder;
use vlc_demux::{AiffDemuxer, AuDemuxer, RawAudDemuxer, WavDemuxer};
use vlc_platform_purple::{PurpleAudioOutput, PurpleVideoOutput, PurpleWindow};

enum ActiveMedia {
    SynthTone,
    WavFile(PurpleFileStream, WavDemuxer, PcmDecoder, alloc::string::String),
    AuFile(PurpleFileStream, AuDemuxer, PcmDecoder, alloc::string::String),
    AiffFile(PurpleFileStream, AiffDemuxer, PcmDecoder, alloc::string::String),
}

fn open_file_media(path: &str) -> Option<ActiveMedia> {
    if let Ok(mut st) = PurpleFileStream::open(path) {
        if let Ok(d) = WavDemuxer::probe(&mut st) {
            let rate = d.format().audio.as_ref().map(|a| a.rate).unwrap_or(44100);
            let fmt = AudioFormat::new(
                if d.bits_per_sample() == 8 { vlccore::fourcc::VLC_CODEC_U8 } else { VLC_CODEC_S16L },
                d.channels(),
                rate,
                d.bits_per_sample(),
            );
            return Some(ActiveMedia::WavFile(st, d, PcmDecoder::new(fmt), alloc::string::String::from(path)));
        }
        if let Ok(d) = AuDemuxer::probe(&mut st) {
            let dec = PcmDecoder::new(d.format().clone());
            return Some(ActiveMedia::AuFile(st, d, dec, alloc::string::String::from(path)));
        }
        if let Ok(d) = AiffDemuxer::probe(&mut st) {
            let dec = PcmDecoder::new(d.format().clone());
            return Some(ActiveMedia::AiffFile(st, d, dec, alloc::string::String::from(path)));
        }
    }
    None
}

fn populate_playlist(playlist: &mut Playlist) {
    playlist.items.clear();
    playlist.add_item(PlaylistItem {
        title: alloc::string::String::from("1. VLC Reference Stream"),
        uri: alloc::string::String::from("synth://440hz"),
        duration_label: alloc::string::String::from("44.1 kHz Stereo  03:34"),
        duration_ms: 214_000,
        is_builtin_stream: true,
    });
    for (i, path) in list_audio_files("/tmp").into_iter().enumerate() {
        let name = path.rsplit('/').next().unwrap_or(path.as_str());
        playlist.add_item(PlaylistItem {
            title: alloc::format!("{}. {}", i + 2, name),
            uri: path,
            duration_label: alloc::string::String::from("Local Media (/tmp)"),
            duration_ms: 214_000,
            is_builtin_stream: false,
        });
    }
    if playlist.current_index >= playlist.items.len() {
        playlist.current_index = 0;
    }
}

fn open_playlist_selection(playlist: &Playlist) -> ActiveMedia {
    if let Some(item) = playlist.current() {
        if !item.is_builtin_stream {
            if let Some(m) = open_file_media(&item.uri) {
                return m;
            }
        }
    }
    ActiveMedia::SynthTone
}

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
    let logos = OfficialLogos::load();

    let accel = PurpleHardwareAccelerator::probe();
    let (is_hw, hw_desc) = accel.badge_info();
    let stage_w = 320u32;
    let stage_h = 220u32;
    let mut stage_buf = alloc::vec![0xFF14141Eu32; (stage_w * stage_h) as usize];
    let mut angle_deg: i32 = 0;
    let mut mesh_idx: usize = 0;
    let mut show_official_logo = true;
    let meshes: [(u8, u8, u8, u32, &str); 4] = [
        (1, 3, 2, 0xFFF07000, "3D: CONE PHONG"),
        (3, 3, 2, 0xFFA855F7, "3D: TORUS AURORA"),
        (2, 3, 1, 0xFF38BDF8, "3D: SPHERE LIT"),
        (0, 5, 1, 0xFFF59E0B, "3D: CUBE TEX"),
    ];

    let mut media = ActiveMedia::SynthTone;
    let mut playlist = Playlist::new();
    populate_playlist(&mut playlist);
    let mut show_about = false;

    let mut player = VlcPlayer::new(Box::new(aout), Box::new(vout));
    player.set_length(VlcTick::from_sec(214)); // 3:34 length track
    let _ = player.play();

    let mut phase = 0.0f32;
    let mut muted = false;
    let mut saved_vol = 1.0f32;

    let mut previous_buttons = 0;
    'app: loop {
        while let Some(event) = window.poll_event() {
            match event.kind {
                GUI_CLOSE => break 'app,
                GUI_RESIZE | GUI_OVERFLOW => {
                    if window.sync_size() == Ok(true) {
                        ui.set_size(window.width(), window.height());
                    }
                    previous_buttons = 0;
                }
                GUI_KEY => {
                    let ch = (event.x & 0xFF) as u8;
                    match ch {
                        b' ' => {
                            let _ = player.toggle_pause();
                        }
                        b'm' | b'M' => {
                            if muted {
                                let _ = player.set_volume(saved_vol);
                                muted = false;
                            } else {
                                saved_vol = player.volume();
                                let _ = player.set_volume(0.0);
                                muted = true;
                            }
                        }
                        b'l' | b'L' => {
                            show_official_logo = !show_official_logo;
                        }
                        b'p' | b'P' => {
                            playlist.visible = !playlist.visible;
                        }
                        b'o' | b'O' => {
                            populate_playlist(&mut playlist);
                            if playlist.items.len() > 1 {
                                let next_idx = (playlist.current_index + 1) % playlist.items.len();
                                playlist.select(next_idx);
                            }
                            media = open_playlist_selection(&playlist);
                            player.set_time(VlcTick::ZERO);
                        }
                        b'n' | b'N' | b'v' | b'V' => {
                            mesh_idx = (mesh_idx + 1) % meshes.len();
                        }
                        b'+' | b'=' => {
                            let v = (player.volume() + 0.1).min(1.5);
                            let _ = player.set_volume(v);
                        }
                        b'-' | b'_' => {
                            let v = (player.volume() - 0.1).max(0.0);
                            let _ = player.set_volume(v);
                        }
                        _ => {}
                    }
                }
                GUI_POINTER => {
                    let pressed = event.detail & 1 != 0 && previous_buttons & 1 == 0;
                    previous_buttons = event.detail;
                    if !pressed || event.x < 0 || event.y < 0 {
                        continue;
                    }
                    let px = event.x as u32;
                    let py = event.y as u32;
                    let hit_state = UiState {
                        is_playing: player.is_playing(),
                        position: player.position(),
                        volume: player.volume(),
                        muted,
                        time_ms: player.time().to_ms(),
                        duration_ms: 214_000,
                        stage_3d: None,
                        logos: &logos,
                        show_official_logo,
                        playlist: &playlist,
                        show_about,
                        status_text: "",
                    };
                    let action = ui.hit_test(px, py, &hit_state);
                    match action {
                        UiAction::None => {}
                        UiAction::TogglePause => {
                            let _ = player.toggle_pause();
                        }
                        UiAction::Stop => {
                            let _ = player.stop();
                            player.set_time(VlcTick::ZERO);
                        }
                        UiAction::Prev => {
                            playlist.prev();
                            media = open_playlist_selection(&playlist);
                            player.set_time(VlcTick::ZERO);
                        }
                        UiAction::Next => {
                            playlist.next(angle_deg as u64);
                            media = open_playlist_selection(&playlist);
                            player.set_time(VlcTick::ZERO);
                        }
                        UiAction::ToggleRepeat => {
                            playlist.cycle_repeat();
                        }
                        UiAction::ToggleRandom => {
                            playlist.toggle_random();
                        }
                        UiAction::TogglePlaylist => {
                            playlist.visible = !playlist.visible;
                        }
                        UiAction::ToggleStage3D => {
                            show_official_logo = !show_official_logo;
                        }
                        UiAction::CycleMesh => {
                            mesh_idx = (mesh_idx + 1) % meshes.len();
                        }
                        UiAction::ToggleMute => {
                            if muted {
                                let _ = player.set_volume(saved_vol);
                                muted = false;
                            } else {
                                saved_vol = player.volume();
                                let _ = player.set_volume(0.0);
                                muted = true;
                            }
                        }
                        UiAction::SetVolume(v) => {
                            muted = v <= 0.001;
                            let _ = player.set_volume(v);
                        }
                        UiAction::Seek(pos) => {
                            let _ = player.seek(pos);
                        }
                        UiAction::SelectPlaylistItem(idx) => {
                            if playlist.select(idx) {
                                media = open_playlist_selection(&playlist);
                                player.set_time(VlcTick::ZERO);
                                let _ = player.play();
                            }
                        }
                        UiAction::ScanMedia => {
                            populate_playlist(&mut playlist);
                        }
                        UiAction::ToggleAbout => {
                            show_about = !show_about;
                        }
                    }
                }
                _ => {}
            }
        }

        let mut pcm_vis = Vec::new();

        // Stream audio if playing
        if player.is_playing() {
            match &mut media {
                ActiveMedia::SynthTone => {
                    let (raw_bytes, pcm_samples) = generate_synthetic_audio(1024, &mut phase);
                    let mut block = Block::from_slice(&raw_bytes);
                    block.pts = player.time();
                    if let Some(decoded) = decoder.decode(&block) {
                        let _ = player.aout_mut().play(&decoded);
                    }
                    pcm_vis = pcm_samples;
                }
                ActiveMedia::WavFile(st, demux, fdec, _) => {
                    if let Ok(Some(blk)) = demux.demux_block(st, 1024) {
                        if let Some(decoded) = fdec.decode(&blk) {
                            for c in decoded.data.chunks_exact(2) {
                                pcm_vis.push(i16::from_le_bytes([c[0], c[1]]));
                            }
                            let _ = player.aout_mut().play(&decoded);
                        }
                    } else {
                        media = ActiveMedia::SynthTone;
                    }
                }
                ActiveMedia::AuFile(st, demux, fdec, _) => {
                    if let Ok(Some(blk)) = demux.demux_block(st, 1024) {
                        if let Some(decoded) = fdec.decode(&blk) {
                            for c in decoded.data.chunks_exact(2) {
                                pcm_vis.push(i16::from_le_bytes([c[0], c[1]]));
                            }
                            let _ = player.aout_mut().play(&decoded);
                        }
                    } else {
                        media = ActiveMedia::SynthTone;
                    }
                }
                ActiveMedia::AiffFile(st, demux, fdec, _) => {
                    if let Ok(Some(blk)) = demux.demux_block(st, 1024) {
                        if let Some(decoded) = fdec.decode(&blk) {
                            for c in decoded.data.chunks_exact(2) {
                                pcm_vis.push(i16::from_le_bytes([c[0], c[1]]));
                            }
                            let _ = player.aout_mut().play(&decoded);
                        }
                    } else {
                        media = ActiveMedia::SynthTone;
                    }
                }
            }
            angle_deg = (angle_deg + 3) % 360;

            // Advance playback position
            let next_time = player.time() + VlcTick::from_ms(23);
            player.set_time(next_time);
            if player.time().to_nanos() >= player.length().to_nanos() {
                player.set_time(VlcTick::ZERO);
            }
        }

        let (prim, shade, tex, base_col, mesh_name) = meshes[mesh_idx];
        let mut params = RenderSceneParams {
            target_ptr: stage_buf.as_mut_ptr() as u64,
            width: stage_w,
            height: stage_h,
            primitive: prim,
            shade_mode: shade,
            texture_mode: tex,
            flags: 1,
            rot_x_deg: 22,
            rot_y_deg: angle_deg,
            rot_z_deg: (angle_deg / 3) % 360,
            cam_dist_q16: 3 * 65536 + 16384,
            base_color: base_col,
            clear_color: 0xFF14141E,
        };
        let stage_3d = if !show_official_logo && accel.render_3d_scene(&mut params) {
            Some((stage_buf.as_slice(), stage_w, stage_h))
        } else {
            None
        };

        let track_label = match &media {
            ActiveMedia::SynthTone => "VLC media player",
            ActiveMedia::WavFile(_, _, _, p)
            | ActiveMedia::AuFile(_, _, _, p)
            | ActiveMedia::AiffFile(_, _, _, p) => p.as_str(),
        };

        let ui_state = UiState {
            is_playing: player.is_playing(),
            position: player.position(),
            volume: player.volume(),
            muted,
            time_ms: player.time().to_ms(),
            duration_ms: 214_000,
            stage_3d,
            logos: &logos,
            show_official_logo,
            playlist: &playlist,
            show_about,
            status_text: track_label,
        };

        // Render UI frame with official VideoLAN logos, Qt dark palette, Inter font & Aegis3D
        window.with_buffer_mut(|buf| {
            ui.render_frame(buf, &ui_state);
        });

        let _ = window.present();

        // One 1024-sample interval at 44.1 kHz.
        let delay = [0i64, 23_219_955];
        unsafe { syscall2(SYS_NANOSLEEP, delay.as_ptr() as u64, 0) };
    }

    let _ = player.stop();
    window.close();
}
