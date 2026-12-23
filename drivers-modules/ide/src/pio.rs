//! x86 port I/O and 8254 PIT delays for the IDE driver module.
//!
//! The compiled-in driver used `arch::x86_64::io::{inb,inw,outb,outw}` and
//! `drivers::pit::delay_ms`.  A driver module reaches the same hardware
//! through the APDRV `port_*` imports; the PIT delay is reproduced locally
//! with the channel-2 one-shot sequence from `src/drivers/pit.rs` (port I/O
//! only, so no timer import is needed and the kernel PIT state is left as
//! the kernel configured it).

use core::hint::spin_loop;

extern "C" {
    fn port_read_u8(port: u16) -> u8;
    fn port_read_u16(port: u16) -> u16;
    fn port_write_u8(port: u16, value: u8);
    fn port_write_u16(port: u16, value: u16);
}

#[inline(always)]
pub unsafe fn inb(port: u16) -> u8 {
    port_read_u8(port)
}

#[inline(always)]
pub unsafe fn inw(port: u16) -> u16 {
    port_read_u16(port)
}

#[inline(always)]
pub unsafe fn outb(port: u16, value: u8) {
    port_write_u8(port, value)
}

#[inline(always)]
pub unsafe fn outw(port: u16, value: u16) {
    port_write_u16(port, value)
}

const PIT_BASE_FREQ_HZ: u64 = 1_193_182;
const PIT_CHANNEL2: u16 = 0x42;
const PIT_COMMAND: u16 = 0x43;
const SPEAKER_PORT: u16 = 0x61;

/// Microsecond delay on PIT channel 2, mirroring `src/drivers/pit.rs`.
///
/// The gate is raised, channel 2 is armed as a mode-0 one-shot, and the
/// counter-out bit on port 0x61 is polled with a bounded timeout.
pub unsafe fn delay_us(us: u32) {
    if us == 0 {
        return;
    }
    let count = ((PIT_BASE_FREQ_HZ * us as u64) / 1_000_000).clamp(1, u16::MAX as u64) as u16;

    outb(SPEAKER_PORT, (inb(SPEAKER_PORT) & !0x02) | 0x01); // Gate high, speaker low
    outb(PIT_COMMAND, 0xB0); // Channel 2, lobyte/hibyte, mode 0
    outb(PIT_CHANNEL2, (count & 0xFF) as u8);
    outb(PIT_CHANNEL2, (count >> 8) as u8);

    let value = inb(SPEAKER_PORT) & 0xFE;
    outb(SPEAKER_PORT, value);
    outb(SPEAKER_PORT, value | 0x01);

    let mut timeout = 500_000u32;
    while (inb(SPEAKER_PORT) & 0x20) == 0 && timeout > 0 {
        timeout -= 1;
        spin_loop();
    }
}

/// Millisecond delay built from [`delay_us`], as in the kernel helper.
pub unsafe fn delay_ms(ms: u64) {
    for _ in 0..ms {
        delay_us(1000);
    }
}
