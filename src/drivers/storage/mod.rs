//! Storage drivers.
//!
//! x86-64 drives ATA/AHCI/NVMe/USB/SCSI over port I/O and PCI; ARM64 uses
//! the virtio-mmio aperture on the QEMU `virt` platform.

#[cfg(target_arch = "x86_64")]
pub mod ahci;
#[cfg(target_arch = "x86_64")]
pub mod ata_pio;
#[cfg(target_arch = "x86_64")]
pub mod boot_reader;
#[cfg(target_arch = "x86_64")]
pub mod nvme;
#[cfg(target_arch = "x86_64")]
pub mod sd;
#[cfg(target_arch = "x86_64")]
pub mod usb;
#[cfg(target_arch = "x86_64")]
pub mod virtio_scsi;
#[cfg(target_arch = "aarch64")]
pub mod virtio_mmio;

#[cfg(target_arch = "x86_64")]
use crate::drivers::block_dev::BLOCK_DEV_ERR_BOUNDS;
use core::hint::spin_loop;

#[cfg(target_arch = "x86_64")]
const DMA_PAGE: usize = crate::mm::pmm::PAGE_SIZE;
// The local APIC counter keeps running with interrupts masked during I/O.
#[cfg(target_arch = "x86_64")]
const APIC_TIMER_PERIOD_MS: u64 = 10;
#[cfg(target_arch = "x86_64")]
const TIMER_SAMPLE_INTERVAL: usize = 64;
#[cfg(target_arch = "x86_64")]
const STOPPED_TIMER_LIMIT: usize = 4_000_000;
#[cfg(target_arch = "x86_64")]
const IO_TIMEOUT_MS: u64 = 30_000;

#[cfg(target_arch = "x86_64")]
fn wait_for(ready: impl FnMut() -> bool) -> bool {
    wait_for_ms(IO_TIMEOUT_MS, ready)
}

#[cfg(target_arch = "aarch64")]
#[allow(dead_code)]
fn wait_for(ready: impl FnMut() -> bool) -> bool {
    wait_for_ms(30_000, ready)
}

fn wait_for_ms(timeout_ms: u64, mut ready: impl FnMut() -> bool) -> bool {
    if ready() {
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    {
        use crate::drivers::apic::{read_reg, LAPIC_TIMER_CURR, LAPIC_TIMER_INIT};
        let period = u64::from(unsafe { read_reg(LAPIC_TIMER_INIT) });
        let budget = timeout_ms
            .saturating_mul(period)
            .div_ceil(APIC_TIMER_PERIOD_MS);
        let mut previous = u64::from(unsafe { read_reg(LAPIC_TIMER_CURR) });
        let mut elapsed = 0u64;
        let mut stalled = 0;
        while stalled < STOPPED_TIMER_LIMIT {
            for _ in 0..TIMER_SAMPLE_INTERVAL {
                if ready() {
                    return true;
                }
                spin_loop();
            }

            let current = u64::from(unsafe { read_reg(LAPIC_TIMER_CURR) });
            if current == previous || current > period || previous > period {
                stalled += TIMER_SAMPLE_INTERVAL;
            } else {
                let delta = if current < previous {
                    previous - current
                } else {
                    period - current + previous
                };
                elapsed = elapsed.saturating_add(delta);
                if elapsed >= budget {
                    return false;
                }
                stalled = 0;
            }
            previous = current;
        }
        false
    }
    #[cfg(target_arch = "aarch64")]
    {
        let deadline =
            crate::drivers::pit::monotonic_nanos().saturating_add(timeout_ms.saturating_mul(1_000_000));
        loop {
            if ready() {
                return true;
            }
            if crate::drivers::pit::monotonic_nanos() > deadline {
                return false;
            }
            spin_loop();
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn transfer_len(
    lba: u64,
    count: u32,
    blocks: u64,
    block_size: usize,
    buffer_len: usize,
) -> Result<usize, i32> {
    if count == 0 {
        return Ok(0);
    }
    let len = (count as usize)
        .checked_mul(block_size)
        .ok_or(BLOCK_DEV_ERR_BOUNDS)?;
    if lba
        .checked_add(u64::from(count))
        .is_none_or(|end| end > blocks)
        || len > buffer_len
    {
        return Err(BLOCK_DEV_ERR_BOUNDS);
    }
    Ok(len)
}

#[cfg(target_arch = "x86_64")]
fn read_reg(base: usize, offset: usize) -> u32 {
    unsafe { core::ptr::read_volatile((base + offset) as *const u32) }
}

#[cfg(target_arch = "x86_64")]
fn write_reg(base: usize, offset: usize, value: u32) {
    unsafe { core::ptr::write_volatile((base + offset) as *mut u32, value) }
}

#[cfg(target_arch = "x86_64")]
fn write_addr(base: usize, offset: usize, addr: usize) {
    write_reg(base, offset, addr as u32);
    write_reg(base, offset + 4, (addr as u64 >> 32) as u32);
}

#[cfg(target_arch = "x86_64")]
fn map_bar(low: u32, high: u32, bytes: usize) -> Result<usize, &'static str> {
    // Only assigned PCI memory BARs in the canonical identity-mapped range.
    let addr = match low & 7 {
        0 => u64::from(low & !15),
        4 => (u64::from(high) << 32) | u64::from(low & !15),
        _ => return Err("Unsupported storage PCI BAR"),
    };
    if addr == 0
        || addr
            .checked_add(bytes as u64)
            .is_none_or(|end| end >= (1 << 47))
    {
        return Err("Invalid storage PCI BAR address");
    }
    crate::mm::vmm::map_mmio_range(addr, bytes)?;
    Ok(addr as usize)
}
#[cfg(target_arch = "x86_64")]
pub mod atapi;
#[cfg(target_arch = "x86_64")]
pub mod floppy;
#[cfg(target_arch = "x86_64")]
pub mod sdhci;
