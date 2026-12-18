use crate::drivers::{pci, serial};

const ALDER_LAKE_P_IRIS_XE: u16 = 0x46a6;
const PCI_COMMAND: u8 = 0x04;
const GRAPHICS_CONTROL: u8 = 0x50;
const GGTT_BAR_OFFSET: u64 = 8 * 1024 * 1024;
const PCI_COMMAND_MEMORY: u16 = 1 << 1;
const RENDER_WAKE_REQUEST: u64 = 0xa278;
const RENDER_WAKE_ACK: u64 = 0x0d84;
const KERNEL_WAKE_BIT: u32 = 1;
const WAKE_WRITE_MASK: u32 = KERNEL_WAKE_BIT << 16;
// Boot runs with interrupts disabled, so an interrupt-driven timer cannot
// bound this wait. Limit MMIO reads directly.
const WAKE_POLL_LIMIT: usize = 16_384;
const GPU_PAGE_BYTES: u64 = 4096;
const GGTT_ENTRY_BYTES: u64 = 8;
const GGTT_PRESENT: u64 = 1;
const GGTT_ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const GGTT_INVALIDATE: u64 = 0x101008;
const MIN_APERTURE_BYTES: u64 = 128 * 1024 * 1024;
const APERTURE_TEST_WORD: u32 = 0x5047_5454;
// Start near the end of the first GiB of GPU address space.
const SCRATCH_WINDOW_END: u64 = 1024 * 1024 * 1024;
// Gen12 Blitter Command Streamer (BCS0) offsets (i915 intel_engine_regs.h / intel_gpu_commands.h)
const BCS0_BASE: u64 = 0x22000;
const RING_TAIL_OFF: u64 = 0x30;
const RING_HEAD_OFF: u64 = 0x34;
const RING_START_OFF: u64 = 0x38;
const RING_CTL_OFF: u64 = 0x3C;
const RING_HWS_PGA_GEN6_OFF: u64 = 0x2080;
const MI_STORE_DWORD_IMM_GGTT: u32 = (0x20 << 23) | (1 << 22) | 2;
const MI_FLUSH_DW_4DW: u32 = (0x26 << 23) | 2;
const RING_COMPLETION_MARKER: u32 = 0xAE64_3D01;

fn ggtt_table_bytes(graphics_control: u16) -> u64 {
    match (graphics_control >> 6) & 3 {
        0 => 0,
        size => (1024 * 1024u64) << size,
    }
}

/// Probe the render power domain, GGTT, and BCS0 ring execution on Intel Iris Xe.
pub(super) fn init(device: &pci::PciDevice) -> (bool, bool) {
    if device.device_id != ALDER_LAKE_P_IRIS_XE {
        return (false, false);
    }

    let command = pci::read_config_u32(device.bus, device.slot, device.func, PCI_COMMAND) as u16;
    let graphics_control =
        pci::read_config_u32(device.bus, device.slot, device.func, GRAPHICS_CONTROL) as u16;
    let bar0 = (device.bar0 & 7 == 4)
        .then(|| device.bar_addr_64(0))
        .filter(|&address| address != 0);
    let bar2 = (device.bar2 & 7 == 4)
        .then(|| device.bar_addr_64(2))
        .filter(|&address| address != 0);

    serial::print("IGD ADL-P: guest PCI ");
    serial::print_hex(device.bus.into());
    serial::print(":");
    serial::print_hex(device.slot.into());
    serial::print(".");
    serial::print_hex(device.func.into());
    serial::print(" command=0x");
    serial::print_hex(command.into());
    serial::print(" GGC=0x");
    serial::print_hex(graphics_control.into());
    serial::println("");

    serial::print("IGD ADL-P: GTTMMADR=0x");
    serial::print_hex(bar0.unwrap_or(0));
    serial::print(" aperture=0x");
    serial::print_hex(bar2.unwrap_or(0));
    serial::println("");

    let table_bytes = ggtt_table_bytes(graphics_control);
    if let Some(base) = bar0.and_then(|address| address.checked_add(GGTT_BAR_OFFSET)) {
        if graphics_control != u16::MAX && table_bytes != 0 {
            serial::print("IGD ADL-P: GGTT at 0x");
            serial::print_hex(base);
            serial::print(", table bytes=");
            serial::print_u64(table_bytes);
            serial::println("");
            let result = probe_render_wake(base - GGTT_BAR_OFFSET, command);
            let mut ring_ok = false;
            match result {
                Ok(()) => {
                    serial::println("IGD ADL-P: render forcewake acknowledged and released");
                    match probe_ggtt_scratch(base, table_bytes) {
                        Ok(address) => {
                            serial::print("IGD ADL-P: scratch PTE written, read back and restored at GPU VA 0x");
                            serial::print_hex(address);
                            serial::println("");
                        }
                        Err(reason) => {
                            serial::print("IGD ADL-P: scratch PTE test unavailable: ");
                            serial::println(reason);
                        }
                    }
                    match bar2.ok_or("PCI BAR2 is unavailable").and_then(|aperture| {
                        probe_aperture(base - GGTT_BAR_OFFSET, base, table_bytes, aperture)
                    }) {
                        Ok(()) => serial::println(
                            "IGD ADL-P: GGTT aperture read matched scratch memory",
                        ),
                        Err(reason) => {
                            serial::print("IGD ADL-P: GGTT aperture test unavailable: ");
                            serial::println(reason);
                        }
                    }
                    match probe_bcs0_ring(base - GGTT_BAR_OFFSET, base, table_bytes) {
                        Ok(()) => {
                            ring_ok = true;
                            serial::println(
                                "IGD ADL-P: BCS0 ring execution verified (completion marker confirmed)",
                            );
                        }
                        Err(reason) => {
                            serial::print("IGD ADL-P: BCS0 ring submission unverified: ");
                            serial::println(reason);
                        }
                    }
                }
                Err(reason) => {
                    serial::print("IGD ADL-P: render forcewake unavailable: ");
                    serial::println(reason);
                }
            }
            return (result.is_ok(), ring_ok);
        }
    }
    serial::println("IGD ADL-P: PCI configuration does not describe a usable GGTT");
    (false, false)
}

fn bcs_store_dword_packet(gpu_va: u32, marker: u32) -> [u32; 8] {
    [
        MI_STORE_DWORD_IMM_GGTT,
        gpu_va,
        0,
        marker,
        MI_FLUSH_DW_4DW,
        0,
        0,
        0,
    ]
}

/// Write back/invalidate the cache lines covering `[address, address+len)`.
/// The ring, HWSP and GGTT pages are normal write-back memory, so the GPU must
/// not be allowed to read stale CPU-written data and the CPU must not poll a
/// stale cached HWSP value.
fn flush_cache_lines(address: u64, len: usize) {
    let mut offset = 0usize;
    while offset < len {
        // SAFETY: callers only pass mapped kernel memory.
        unsafe { core::arch::x86_64::_mm_clflush((address as *const u8).add(offset)) };
        offset += 64;
    }
    // SAFETY: MFENCE has no memory operands; it only orders memory accesses.
    unsafe { core::arch::x86_64::_mm_mfence() };
}

/// Trigger a GGTT invalidation and order it before later PTE accesses.
///
/// The invalidation write is posted, so a read-back is the documented
/// completion mechanism (i915 relies on exactly that).  Where the hardware
/// also clears the enable bit when the walk finishes we wait for it, but a
/// stuck bit is not treated as failure; only an unreadable register is.
fn ggtt_invalidate(mmio: u64) -> Result<(), &'static str> {
    let register = (mmio + GGTT_INVALIDATE) as *mut u32;
    // SAFETY: the caller mapped the invalidation register as MMIO.
    let mut value = unsafe {
        core::ptr::write_volatile(register, 1);
        core::ptr::read_volatile(register)
    };
    if value == u32::MAX {
        return Err("GGTT invalidation register is unreadable");
    }
    for _ in 0..WAKE_POLL_LIMIT {
        if value & 1 == 0 {
            return Ok(());
        }
        value = unsafe { core::ptr::read_volatile(register) };
        if value == u32::MAX {
            return Err("GGTT invalidation register is unreadable");
        }
        core::hint::spin_loop();
    }
    Ok(())
}

fn probe_bcs0_ring(mmio: u64, table: u64, table_bytes: u64) -> Result<(), &'static str> {
    if crate::arch::x86_64::cpu::cpuid(1, 0).edx & (1 << 19) == 0 {
        return Err("guest CPU does not expose CLFLUSH");
    }
    let offsets = scratch_pte_range(table_bytes).ok_or("GGTT too small for BCS0 ring probe")?;
    crate::mm::vmm::map_mmio_range(table + offsets.start, GPU_PAGE_BYTES as usize)?;
    crate::mm::vmm::map_mmio_range(mmio + BCS0_BASE, 0x3000)?;
    crate::mm::vmm::map_mmio_range(mmio + GGTT_INVALIDATE, 4)?;

    let mut ring_off = None;
    let mut hwsp_off = None;
    for index in 0..GPU_PAGE_BYTES / GGTT_ENTRY_BYTES {
        let offset = offsets.start + index * GGTT_ENTRY_BYTES;
        let entry = unsafe { core::ptr::read_volatile((table + offset) as *const u64) };
        if entry == u64::MAX || (entry & GGTT_PRESENT) != 0 {
            continue;
        }
        if ring_off.is_none() {
            ring_off = Some(offset);
        } else {
            hwsp_off = Some(offset);
            break;
        }
    }
    let (Some(ring_off), Some(hwsp_off)) = (ring_off, hwsp_off) else {
        return Err("insufficient vacant GGTT PTEs for BCS0 ring");
    };

    let (ring_page, ring_phys) = unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) }
        .ok_or("could not allocate BCS0 ring page")?;
    let Some((hwsp_page, hwsp_phys)) =
        (unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) })
    else {
        unsafe { crate::drivers::dma::free_coherent(ring_page, GPU_PAGE_BYTES as usize) };
        return Err("could not allocate BCS0 HWSP page");
    };

    if ring_phys & !GGTT_ADDRESS_MASK != 0 || hwsp_phys & !GGTT_ADDRESS_MASK != 0 {
        unsafe {
            crate::drivers::dma::free_coherent(ring_page, GPU_PAGE_BYTES as usize);
            crate::drivers::dma::free_coherent(hwsp_page, GPU_PAGE_BYTES as usize);
        }
        return Err("DMA page address out of GGTT range");
    }

    let ring_gpu_va = (ring_off / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES) as u32;
    let hwsp_gpu_va = (hwsp_off / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES) as u32;
    let ring_entry = (table + ring_off) as *mut u64;
    let hwsp_entry = (table + hwsp_off) as *mut u64;
    let orig_ring_pte = unsafe { core::ptr::read_volatile(ring_entry) };
    let orig_hwsp_pte = unsafe { core::ptr::read_volatile(hwsp_entry) };

    let packet = bcs_store_dword_packet(hwsp_gpu_va, RING_COMPLETION_MARKER);
    let packet_bytes = (packet.len() * 4) as u32;
    unsafe {
        ring_page.write_bytes(0, GPU_PAGE_BYTES as usize);
        hwsp_page.write_bytes(0, GPU_PAGE_BYTES as usize);
        let ring_words = core::slice::from_raw_parts_mut(ring_page as *mut u32, packet.len());
        ring_words.copy_from_slice(&packet);
    }
    // Publish the ring contents and the zeroed HWSP before the PTEs point at
    // them; mfence alone does not write back dirty cache lines.
    flush_cache_lines(ring_page as u64, GPU_PAGE_BYTES as usize);
    flush_cache_lines(hwsp_page as u64, GPU_PAGE_BYTES as usize);

    unsafe {
        core::ptr::write_volatile(ring_entry, ring_phys | GGTT_PRESENT);
        core::ptr::write_volatile(hwsp_entry, hwsp_phys | GGTT_PRESENT);
    }
    flush_cache_lines(ring_entry as u64, GGTT_ENTRY_BYTES as usize);
    flush_cache_lines(hwsp_entry as u64, GGTT_ENTRY_BYTES as usize);
    if ggtt_invalidate(mmio).is_err() {
        // The PTEs may or may not be visible.  Put the originals back but keep
        // the scratch pages reserved: the GPU could still hold the new ones.
        unsafe {
            core::ptr::write_volatile(ring_entry, orig_ring_pte);
            core::ptr::write_volatile(hwsp_entry, orig_hwsp_pte);
        }
        flush_cache_lines(ring_entry as u64, GGTT_ENTRY_BYTES as usize);
        flush_cache_lines(hwsp_entry as u64, GGTT_ENTRY_BYTES as usize);
        let _ = ggtt_invalidate(mmio);
        return Err("GGTT invalidation failed after ring PTE install; pages kept reserved");
    }

    unsafe {
        let ctl = (mmio + BCS0_BASE + RING_CTL_OFF) as *mut u32;
        let head = (mmio + BCS0_BASE + RING_HEAD_OFF) as *mut u32;
        let tail = (mmio + BCS0_BASE + RING_TAIL_OFF) as *mut u32;
        let start = (mmio + BCS0_BASE + RING_START_OFF) as *mut u32;
        let hws = (mmio + BCS0_BASE + RING_HWS_PGA_GEN6_OFF) as *mut u32;

        core::ptr::write_volatile(ctl, 0);
        core::ptr::write_volatile(hws, hwsp_gpu_va);
        core::ptr::write_volatile(head, 0);
        core::ptr::write_volatile(tail, 0);
        core::ptr::write_volatile(start, ring_gpu_va);
        core::ptr::write_volatile(ctl, 1); // 4 KiB ring + valid bit
        core::arch::x86_64::_mm_mfence();
        core::ptr::write_volatile(tail, packet_bytes);
    }

    let mut completed = false;
    for _ in 0..WAKE_POLL_LIMIT {
        // The GPU writes the marker through the GGTT; drop our clean cached
        // line so the read observes device memory.
        flush_cache_lines(hwsp_page as u64, 4);
        if unsafe { core::ptr::read_volatile(hwsp_page as *const u32) } == RING_COMPLETION_MARKER {
            completed = true;
            break;
        }
        core::hint::spin_loop();
    }

    unsafe { core::ptr::write_volatile((mmio + BCS0_BASE + RING_CTL_OFF) as *mut u32, 0) };
    let mut stopped = false;
    for _ in 0..WAKE_POLL_LIMIT {
        let head = unsafe { core::ptr::read_volatile((mmio + BCS0_BASE + RING_HEAD_OFF) as *const u32) }
            & 0x1F_FFFC;
        let tail = unsafe { core::ptr::read_volatile((mmio + BCS0_BASE + RING_TAIL_OFF) as *const u32) }
            & 0x1F_FFFC;
        let ctl = unsafe { core::ptr::read_volatile((mmio + BCS0_BASE + RING_CTL_OFF) as *const u32) };
        if head == tail && (ctl & 1) == 0 {
            stopped = true;
            break;
        }
        core::hint::spin_loop();
    }

    // Only detach and free the scratch pages once the ring is provably idle:
    // RING_START/HWS_PGA must not keep pointing at freed memory.
    if stopped {
        unsafe {
            core::ptr::write_volatile((mmio + BCS0_BASE + RING_START_OFF) as *mut u32, 0);
            core::ptr::write_volatile((mmio + BCS0_BASE + RING_HWS_PGA_GEN6_OFF) as *mut u32, 0);
            core::ptr::write_volatile(ring_entry, orig_ring_pte);
            core::ptr::write_volatile(hwsp_entry, orig_hwsp_pte);
        }
        flush_cache_lines(ring_entry as u64, GGTT_ENTRY_BYTES as usize);
        flush_cache_lines(hwsp_entry as u64, GGTT_ENTRY_BYTES as usize);
        let invalidated = ggtt_invalidate(mmio).is_ok();
        let restored = invalidated
            && unsafe {
                core::ptr::read_volatile(ring_entry) == orig_ring_pte
                    && core::ptr::read_volatile(hwsp_entry) == orig_hwsp_pte
            };
        if restored {
            unsafe {
                crate::drivers::dma::free_coherent(ring_page, GPU_PAGE_BYTES as usize);
                crate::drivers::dma::free_coherent(hwsp_page, GPU_PAGE_BYTES as usize);
            }
        }
    }

    if !stopped {
        return Err("BCS0 ring did not stop; scratch pages left mapped");
    }
    if completed {
        Ok(())
    } else {
        Err("BCS0 completion marker timed out")
    }
}

fn scratch_pte_range(table_bytes: u64) -> Option<core::ops::Range<u64>> {
    let end = SCRATCH_WINDOW_END / GPU_PAGE_BYTES * GGTT_ENTRY_BYTES;
    (table_bytes >= end).then_some(end - GPU_PAGE_BYTES..end)
}

fn probe_aperture(
    mmio: u64,
    table: u64,
    table_bytes: u64,
    aperture: u64,
) -> Result<(), &'static str> {
    if crate::arch::x86_64::cpu::cpuid(1, 0).edx & (1 << 19) == 0 {
        return Err("guest CPU does not expose CLFLUSH");
    }
    // Every legal Alder Lake GMADR size is at least 128 MiB. Stay within
    // that range without reprogramming or size-probing PCI BAR2.
    if aperture % MIN_APERTURE_BYTES != 0 || aperture >= (1 << 47) {
        return Err("invalid graphics aperture base");
    }
    let end = MIN_APERTURE_BYTES / GPU_PAGE_BYTES * GGTT_ENTRY_BYTES;
    if table_bytes < end {
        return Err("GGTT does not cover the aperture test window");
    }
    let start = end - GPU_PAGE_BYTES;
    crate::mm::vmm::map_mmio_range(mmio + GGTT_INVALIDATE, 4)?;
    crate::mm::vmm::map_mmio_range(table + start, GPU_PAGE_BYTES as usize)?;
    let entry_offset = (start / GGTT_ENTRY_BYTES..end / GGTT_ENTRY_BYTES)
        .rev()
        .map(|index| index * GGTT_ENTRY_BYTES)
        .find(|offset| unsafe {
            core::ptr::read_volatile((table + offset) as *const u64) & GGTT_PRESENT == 0
        })
        .ok_or("no nonpresent PTE in the aperture test window")?;
    let aperture_word = (aperture + entry_offset / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES) as *const u32;
    crate::mm::vmm::map_mmio_range(aperture_word as u64, 4)?;

    let (page, address) = unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) }
        .ok_or("could not allocate aperture scratch memory")?;
    unsafe {
        page.cast::<u32>().write_volatile(APERTURE_TEST_WORD);
        // The CPU allocation is write-back. Push the test word to memory
        // before accessing it through the graphics aperture.
        core::arch::x86_64::_mm_clflush(page);
        core::arch::x86_64::_mm_mfence();
    }
    let entry = (table + entry_offset) as *mut u64;
    let mut restored = true;
    let result = with_scratch_pte(
        address,
        || unsafe { core::ptr::read_volatile(entry) },
        |value| {
            unsafe { core::ptr::write_volatile(entry, value) };
            // Posted invalidation followed by the completion/read-back poll.
            let _ = ggtt_invalidate(mmio);
        },
        || unsafe { aperture_word.read_volatile() == APERTURE_TEST_WORD },
        &mut restored,
    );
    if restored {
        unsafe { crate::drivers::dma::free_coherent(page, GPU_PAGE_BYTES as usize) };
    }
    result
}

fn probe_ggtt_scratch(table: u64, table_bytes: u64) -> Result<u64, &'static str> {
    let offsets = scratch_pte_range(table_bytes).ok_or("GGTT is too small for the probe window")?;
    let upper_window = (table_bytes / 4 * 3) & !(GPU_PAGE_BYTES - 1);
    let mut candidate = None;
    for start in [offsets.start, offsets.start / 2 & !(GPU_PAGE_BYTES - 1), upper_window] {
        crate::mm::vmm::map_mmio_range(table + start, GPU_PAGE_BYTES as usize)?;
        let mut absent = 0;
        let mut present = 0;
        let mut unreadable = 0;
        for index in 0..GPU_PAGE_BYTES / GGTT_ENTRY_BYTES {
            let offset = start + index * GGTT_ENTRY_BYTES;
            let entry = unsafe { core::ptr::read_volatile((table + offset) as *const u64) };
            if entry == u64::MAX {
                unreadable += 1;
            } else if entry & GGTT_PRESENT != 0 {
                present += 1;
            } else {
                absent += 1;
                if candidate.is_none() || entry == 0 {
                    candidate = Some(offset);
                }
            }
        }
        serial::print("IGD ADL-P: GGTT window GPU VA 0x");
        serial::print_hex(start / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES);
        serial::print(" nonpresent=");
        serial::print_u64(absent);
        serial::print(" present=");
        serial::print_u64(present);
        serial::print(" all-ones=");
        serial::print_u64(unreadable);
        serial::println("");
        if candidate.is_some() {
            break;
        }
    }
    let offset = candidate.ok_or("no readable nonpresent PTE in the probe windows")?;

    let (page, address) = unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) }
        .ok_or("could not allocate a scratch page")?;
    let entry = (table + offset) as *mut u64;
    let mut restored = true;
    let result = check_scratch_pte(
        address,
        || unsafe { core::ptr::read_volatile(entry) },
        |value| unsafe { core::ptr::write_volatile(entry, value) },
        &mut restored,
    );
    // Keep the backing page reserved if the device did not confirm removal.
    if restored {
        unsafe { crate::drivers::dma::free_coherent(page, GPU_PAGE_BYTES as usize) };
    }
    result.map(|()| offset / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES)
}

fn check_scratch_pte(
    address: u64,
    read_pte: impl FnMut() -> u64,
    write_pte: impl FnMut(u64),
    restored: &mut bool,
) -> Result<(), &'static str> {
    with_scratch_pte(address, read_pte, write_pte, || true, restored)
}

fn with_scratch_pte(
    address: u64,
    mut read_pte: impl FnMut() -> u64,
    mut write_pte: impl FnMut(u64),
    check_mapping: impl FnOnce() -> bool,
    restored: &mut bool,
) -> Result<(), &'static str> {
    if address == 0 || address & !GGTT_ADDRESS_MASK != 0 {
        return Err("scratch page address cannot be encoded");
    }
    let original = read_pte();
    if original & GGTT_PRESENT != 0 {
        return Err("scratch PTE is already in use");
    }
    let pte = address | GGTT_PRESENT;
    write_pte(pte);
    let matched = read_pte() == pte;
    let mapping_ok = matched && check_mapping();
    write_pte(original);
    *restored = read_pte() == original;
    if !*restored {
        return Err("scratch PTE removal could not be confirmed; page remains reserved");
    }
    if !matched {
        return Err("scratch PTE readback did not match");
    }
    if !mapping_ok {
        return Err("aperture read did not match scratch memory");
    }
    Ok(())
}

fn probe_render_wake(mmio: u64, command: u16) -> Result<(), &'static str> {
    if command == u16::MAX || command & PCI_COMMAND_MEMORY == 0 {
        return Err("PCI memory decoding is disabled or unreadable");
    }
    if mmio % (2 * GGTT_BAR_OFFSET) != 0 || mmio >= (1 << 47) {
        return Err("invalid GTTMMADR base");
    }

    let ack = mmio + RENDER_WAKE_ACK;
    let request = mmio + RENDER_WAKE_REQUEST;
    crate::mm::vmm::map_mmio_range(ack, 4)?;
    crate::mm::vmm::map_mmio_range(request, 4)?;
    render_wake_cycle(
        || unsafe { core::ptr::read_volatile(ack as *const u32) },
        |value| unsafe { core::ptr::write_volatile(request as *mut u32, value) },
    )
}

fn render_wake_cycle(
    mut read_ack: impl FnMut() -> u32,
    mut write_request: impl FnMut(u32),
) -> Result<(), &'static str> {
    let wait_for = |read_ack: &mut dyn FnMut() -> u32, requested: bool| {
        for _ in 0..WAKE_POLL_LIMIT {
            let ack = read_ack();
            if ack == u32::MAX {
                return Err("MMIO acknowledgement register returned all ones");
            }
            if (ack & KERNEL_WAKE_BIT != 0) == requested {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(if requested { "wake acknowledgement timed out" } else { "wake bit did not clear" })
    };

    // Do not adopt or release a request that another driver already owns.
    wait_for(&mut read_ack, false)?;
    write_request(WAKE_WRITE_MASK | KERNEL_WAKE_BIT);
    let acquired = wait_for(&mut read_ack, true);
    write_request(WAKE_WRITE_MASK);
    let released = wait_for(&mut read_ack, false);
    acquired.and(released)
}

#[cfg(test)]
mod tests {
    use super::{
        check_scratch_pte, ggtt_table_bytes, render_wake_cycle, scratch_pte_range, with_scratch_pte,
    };

    #[test]
    fn decodes_ggms_independently_of_adjacent_fields() {
        assert_eq!(ggtt_table_bytes(0x1201), 0);
        assert_eq!(ggtt_table_bytes(0x1241), 2 * 1024 * 1024);
        assert_eq!(ggtt_table_bytes(0x1281), 4 * 1024 * 1024);
        assert_eq!(ggtt_table_bytes(0x12c1), 8 * 1024 * 1024);
    }

    #[test]
    fn acknowledges_and_releases_our_request() {
        let ack = core::cell::Cell::new(0);
        let mut writes = Vec::new();
        assert_eq!(render_wake_cycle(|| ack.get(), |value| {
            writes.push(value);
            ack.set(value & 1);
        }), Ok(()));
        assert_eq!(writes, [0x10001, 0x10000]);
    }

    #[test]
    fn clears_a_request_even_if_the_device_never_acknowledges() {
        let mut writes = Vec::new();
        assert_eq!(render_wake_cycle(|| 0, |value| writes.push(value)),
            Err("wake acknowledgement timed out"));
        assert_eq!(writes, [0x10001, 0x10000]);
    }

    #[test]
    fn leaves_unreadable_or_already_held_domains_untouched() {
        for ack in [1, u32::MAX] {
            assert!(render_wake_cycle(|| ack, |_| panic!("unexpected MMIO write")).is_err());
        }
    }

    #[test]
    fn scratch_scan_stays_inside_one_page_of_the_ggtt() {
        assert_eq!(scratch_pte_range(0x1ff000), None);
        assert_eq!(scratch_pte_range(0x800000), Some(0x1ff000..0x200000));
    }

    #[test]
    fn scratch_pte_round_trip_restores_the_vacant_entry() {
        let entry = core::cell::Cell::new(0);
        let mut restored = true;
        let mut writes = Vec::new();
        let result = check_scratch_pte(0x1_0000_1000, || entry.get(), |value| {
            writes.push(value);
            entry.set(value);
        }, &mut restored);
        assert_eq!(result, Ok(()));
        assert_eq!(writes, [0x1_0000_1001, 0]);
        assert!(restored);
    }

    #[test]
    fn scratch_probe_restores_nonzero_nonpresent_entry_verbatim() {
        let entry = core::cell::Cell::new(0x8040);
        let mut restored = true;
        assert_eq!(check_scratch_pte(0x1000, || entry.get(), |value| entry.set(value),
            &mut restored), Ok(()));
        assert_eq!(entry.get(), 0x8040);
        assert!(restored);
    }

    #[test]
    fn aperture_mismatch_leaves_the_original_pte_in_place() {
        let entry = core::cell::Cell::new(0x8040);
        let mut restored = true;
        let result = with_scratch_pte(0x1000, || entry.get(), |value| entry.set(value), || {
            assert_eq!(entry.get(), 0x1001);
            false
        }, &mut restored);
        assert_eq!(result, Err("aperture read did not match scratch memory"));
        assert_eq!(entry.get(), 0x8040);
        assert!(restored);
    }

    #[test]
    fn scratch_probe_preserves_existing_entries_and_reserves_page_on_failed_removal() {
        let entry = core::cell::Cell::new(0x2001);
        let mut restored = true;
        assert!(check_scratch_pte(0x1000, || entry.get(),
            |_| panic!("occupied PTE overwritten"), &mut restored).is_err());
        entry.set(0);
        assert!(check_scratch_pte(0x1000, || entry.get(), |value| {
            if value != 0 {
                entry.set(value);
            }
        }, &mut restored).is_err());
        assert!(!restored);
    }
}
