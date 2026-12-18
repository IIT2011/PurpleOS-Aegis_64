# Audio drivers

Native audio driver inventory for Purple OS / Aegis64. The kernel audio
facade (`src/drivers/audio.rs`) exposes one PCM API; Intel HDA is handled
inline and additional controllers plug in through the backend contract in
`src/drivers/audio_backend.rs`. Each backend registers its hardware with
**PurpleDetect** (`DeviceCategory::Audio`) when it probes successfully.

Driver modules loaded as APDRV packages are authenticated by **AegisDetect**
before execution. The APDRV ABI currently exports network and block
operation tables only; shipping audio drivers as signed modules requires an
audio operation table in the driver ABI (tracked below).

## Implemented

| Driver | Hardware | Source | Status |
|---|---|---|---|
| Intel High Definition Audio | Intel ICH HD controllers, HDMI/DP codecs | `src/drivers/audio.rs` | Implemented; QEMU HDA playback journal-verified (non-silent WAV) |
| AC'97 | Intel ICH family, SiS 7012, NVIDIA nForce/MCP, AMD8111/768, Ali 5455, VIA VT82C686/VT823x | `src/drivers/audio_ac97.rs` | Implemented (bus-master PCM out, 48 kHz 16-bit stereo, volume); compiles; runtime proof pending a signed image |
| Virtio-Sound | QEMU `virtio-snd` (1AF4:1059) | `src/drivers/audio_virtio_snd.rs` | Implemented (modern virtio transport, S16 48 kHz stereo PCM via TX queue); compiles; runtime proof pending |
| Ensoniq AudioPCI | ES1370 (1274:5000), Sound Blaster PCI 64/128 | `src/drivers/audio_es1370.rs` | Implemented (DAC2 engine, AK4531 codec, coherent ring); compiles; runtime proof pending |
| Sound Blaster 16 | ISA SB16 at 0x220, 8237 DMA ch 5 | `src/drivers/audio_sb16.rs` | Implemented (DSP 0xB0 16-bit single-cycle, polled refill); compiles; runtime proof pending |
| Crystal CS4231A | WSS codec at 0x534, DMA 3 | `src/drivers/audio_cs4231a.rs` | Implemented (mode 2, 16-bit stereo, 8237 ch3); compiles; runtime proof pending |
| Gravis Ultrasound | GF1 at 0x220, DMA 3 | `src/drivers/audio_gus.rs` | Implemented (GF1 voices, DRAM upload, mixer); compiles; runtime proof pending |
| Adlib / OPL2 | YM3812 at 0x388 | `src/drivers/audio_adlib.rs` | Implemented FM synthesizer (9 channels, operator registers); not a PCM sink by design; compiles |
| PC speaker | 8254 ch2 + port 0x61 | `src/drivers/audio_pcspk.rs` | Implemented (tone/beep, gate-only volume); compiles |
| USB Audio Class 1 | UAC1 over xHCI isochronous | `src/drivers/audio_usb.rs` | Implemented with xHCI isochronous support; compiles; runtime proof pending |

## Planned, by dependency

| Driver class | Examples | Blocker |
|---|---|---|
| USB Audio Class 1/2 | USB headsets, DACs, interfaces | xHCI driver has no isochronous transfer support yet |
| ISA legacy remainder | AWE32, GUS, CS4231A, Adlib/OPL2 | SB16/8237 groundwork now exists in `audio_sb16.rs`; each chip still needs its own engine |
| ES1371/5880 | Sound Blaster PCI 128/Audigy-era AudioPCI | Different codec window (0x14) + sample-rate converter at 0x10 |
| HDMI / DisplayPort audio | GPU HDA codec | Extension of the HDA driver once GPU display bring-up is complete |
| SoC audio (I2S / ASoC) | ARM platforms | Depends on the AArch64 port (groundwork only, not bootable) |
| S/PDIF | AC'97 and HDA SPDIF outputs | Register-level work on top of the existing engines |
| FireWire / AoIP audio | Pro interfaces | Requires FireWire and network-audio stacks |
| Vendor PCI DSP cards | EMU10K1/2, X-Fi, C-Media, ESS, Yamaha | Each needs its own DSP bring-up; long-term |

## Verification status

Audio code is only proven by a measured, non-silent output. In this
checkout runtime verification is blocked: `keys/` is empty, so no
Creator-signed image can be built and booted. All drivers above are
compile-verified (`cargo check`, both kernel configurations) until a
signed QEMU run exists.
