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

// ---------------------------------------------------------------------------
// Persistent Gen12 (Xe-LP) Command Ring (BCS0 & RCS0) + 3D Packet Encoder
// ---------------------------------------------------------------------------

#[allow(dead_code)]
/// Render Command Streamer (RCS0) MMIO base on Gen12 / Alder Lake-P.
pub const RCS0_BASE: u64 = 0x02000;
#[allow(dead_code)]
/// Blitter Command Streamer (BCS0) MMIO base on Gen12 / Alder Lake-P.
pub const GEN12_BCS0_BASE: u64 = BCS0_BASE;

/// Gen12 MI / 3D opcodes (Intel PRM Vol 2b / i915 `intel_gpu_commands.h`).
#[allow(dead_code)]
pub mod gen12_cmd {
    pub const MI_NOOP: u32 = 0x0000_0000;
    pub const MI_BATCH_BUFFER_END: u32 = 0x0A << 23;
    /// `MI_BATCH_BUFFER_START` (Gen8+, 3 dwords: cmd, addr_lo, addr_hi).
    pub const MI_BATCH_BUFFER_START_GGTT: u32 = (0x31 << 23) | (1 << 8) | 1;
    pub const MI_BATCH_BUFFER_START_PPGTT: u32 = (0x31 << 23) | 1;
    /// `MI_STORE_DWORD_IMM` to GGTT (4 dwords: cmd, addr_lo, addr_hi, value).
    pub const MI_STORE_DWORD_IMM_GGTT: u32 = (0x20 << 23) | (1 << 22) | 2;
    /// `MI_FLUSH_DW` (4 dwords) for BCS0 completion/invalidation.
    pub const MI_FLUSH_DW_4DW: u32 = (0x26 << 23) | 2;

    /// `PIPE_CONTROL` (6 dwords on Gen8+, opcode 0x7A00) for RCS0.
    pub const PIPE_CONTROL_6DW: u32 = (0x7A00 << 16) | 4;
    pub const PC_CS_STALL: u32 = 1 << 20;
    pub const PC_RENDER_TARGET_CACHE_FLUSH: u32 = 1 << 12;
    pub const PC_DEPTH_CACHE_FLUSH: u32 = 1 << 0;
    pub const PC_DC_FLUSH_ENABLE: u32 = 1 << 5;
    pub const PC_POST_SYNC_WRITE_IMM: u32 = 1 << 14;
    pub const PC_GLOBAL_GTT_IVB: u32 = 1 << 24;
    pub const PC_STATE_CACHE_INV: u32 = 1 << 2;
    pub const PC_CONST_CACHE_INV: u32 = 1 << 3;
    pub const PC_VF_CACHE_INV: u32 = 1 << 4;
    pub const PC_INST_CACHE_INV: u32 = 1 << 11;
    pub const PC_TEX_CACHE_INV: u32 = 1 << 10;

    /// `PIPELINE_SELECT` (1 dword, Gen9+ mask in bits 15:8).
    pub const PIPELINE_SELECT_3D: u32 = (0x6904 << 16) | (0x03 << 8) | 0x00;

    /// `STATE_BASE_ADDRESS` (Gen12, 16 dwords -> len = 14).
    pub const STATE_BASE_ADDRESS_16DW: u32 = (0x6101 << 16) | 14;

    /// `3DSTATE_VERTEX_BUFFERS` header (`len = count * 4 - 1`).
    pub const CMD_3DSTATE_VERTEX_BUFFERS: u32 = 0x7808 << 16;
    /// `3DSTATE_VERTEX_ELEMENTS` header (`len = count * 2 - 1`).
    pub const CMD_3DSTATE_VERTEX_ELEMENTS: u32 = 0x7809 << 16;
    /// `3DSTATE_WM` (2 dwords).
    pub const CMD_3DSTATE_WM: u32 = (0x7814 << 16) | 0;
    /// `3DSTATE_PS` (12 dwords on Gen12).
    pub const CMD_3DSTATE_PS: u32 = (0x7820 << 16) | 10;
    /// `3DSTATE_PS_EXTRA` (2 dwords).
    pub const CMD_3DSTATE_PS_EXTRA: u32 = (0x784F << 16) | 0;
    /// `3DSTATE_VS` (9 dwords on Gen12).
    pub const CMD_3DSTATE_VS: u32 = (0x7810 << 16) | 7;
    /// `3DPRIMITIVE` (7 dwords on Gen12).
    pub const CMD_3DPRIMITIVE_7DW: u32 = (0x7B00 << 16) | 5;

    /// Primitive topologies for `3DPRIMITIVE`.
    pub const TOPO_POINTLIST: u32 = 0x01;
    pub const TOPO_LINELIST: u32 = 0x02;
    pub const TOPO_TRILIST: u32 = 0x04;
    pub const TOPO_TRISTRIP: u32 = 0x05;
    pub const TOPO_TRIFAN: u32 = 0x06;

    /// `XY_FAST_COPY_BLT` (10 dwords on Gen12 BCS0).
    pub const XY_FAST_COPY_BLT_10DW: u32 = (0x02 << 29) | (0x42 << 22) | 8;
}

/// Which Intel command streamer engine a ring targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IntelEngine {
    /// Render Command Streamer (`0x02000`) — executes 3D/compute batches.
    Rcs0,
    /// Blitter Command Streamer (`0x22000`) — executes 2D copies/fills.
    Bcs0,
}

#[allow(dead_code)]
impl IntelEngine {
    pub const fn mmio_base(self) -> u64 {
        match self {
            Self::Rcs0 => RCS0_BASE,
            Self::Bcs0 => BCS0_BASE,
        }
    }
}

/// Persistent Gen12 hardware command ring mapped through GGTT.
///
/// Manages a 4 KiB coherent DMA ring buffer and a 4 KiB Hardware Status Page
/// (HWSP) with monotonic fence `seqno` tracking and wraparound handling.
#[allow(dead_code)]
pub struct IntelCommandRing {
    engine: IntelEngine,
    mmio: u64,
    ring_page: *mut u8,
    ring_phys: u64,
    ring_gpu_va: u32,
    hwsp_page: *mut u8,
    hwsp_phys: u64,
    hwsp_gpu_va: u32,
    ring_bytes: u32,
    tail: u32,
    seqno: u32,
    initialized: bool,
}

// SAFETY: Access to the hardware ring must be externally serialized by the caller.
unsafe impl Send for IntelCommandRing {}

#[allow(dead_code)]
impl IntelCommandRing {
    /// Sequence number offset inside the HWSP (bytes).
    const SEQNO_OFFSET: u32 = 0x40;
    /// Default ring size (one 4 KiB GPU page = 1024 dwords).
    const RING_SIZE_BYTES: u32 = GPU_PAGE_BYTES as u32;

    /// Allocate, GGTT-map, and start a persistent command ring on `engine`.
    pub fn init(
        engine: IntelEngine,
        mmio: u64,
        ggtt_table: u64,
        table_bytes: u64,
    ) -> Result<Self, &'static str> {
        if crate::arch::x86_64::cpu::cpuid(1, 0).edx & (1 << 19) == 0 {
            return Err("CPU does not expose CLFLUSH");
        }
        let offsets = scratch_pte_range(table_bytes).ok_or("GGTT too small for command ring")?;
        crate::mm::vmm::map_mmio_range(ggtt_table + offsets.start, GPU_PAGE_BYTES as usize)?;
        crate::mm::vmm::map_mmio_range(mmio + engine.mmio_base(), 0x3000)?;
        crate::mm::vmm::map_mmio_range(mmio + GGTT_INVALIDATE, 4)?;

        let mut ring_off = None;
        let mut hwsp_off = None;
        for index in 0..GPU_PAGE_BYTES / GGTT_ENTRY_BYTES {
            let offset = offsets.start + index * GGTT_ENTRY_BYTES;
            let entry = unsafe { core::ptr::read_volatile((ggtt_table + offset) as *const u64) };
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
            return Err("insufficient vacant GGTT PTEs for command ring");
        };

        let (ring_page, ring_phys) =
            unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) }
                .ok_or("failed to allocate command ring DMA page")?;
        let Some((hwsp_page, hwsp_phys)) =
            (unsafe { crate::drivers::dma::alloc_coherent(GPU_PAGE_BYTES as usize) })
        else {
            unsafe { crate::drivers::dma::free_coherent(ring_page, GPU_PAGE_BYTES as usize) };
            return Err("failed to allocate HWSP DMA page");
        };

        if ring_phys & !GGTT_ADDRESS_MASK != 0 || hwsp_phys & !GGTT_ADDRESS_MASK != 0 {
            unsafe {
                crate::drivers::dma::free_coherent(ring_page, GPU_PAGE_BYTES as usize);
                crate::drivers::dma::free_coherent(hwsp_page, GPU_PAGE_BYTES as usize);
            }
            return Err("DMA page address out of GGTT range");
        }

        unsafe {
            ring_page.write_bytes(0, GPU_PAGE_BYTES as usize);
            hwsp_page.write_bytes(0, GPU_PAGE_BYTES as usize);
        }
        flush_cache_lines(ring_page as u64, GPU_PAGE_BYTES as usize);
        flush_cache_lines(hwsp_page as u64, GPU_PAGE_BYTES as usize);

        let ring_gpu_va = (ring_off / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES) as u32;
        let hwsp_gpu_va = (hwsp_off / GGTT_ENTRY_BYTES * GPU_PAGE_BYTES) as u32;
        let ring_entry = (ggtt_table + ring_off) as *mut u64;
        let hwsp_entry = (ggtt_table + hwsp_off) as *mut u64;
        unsafe {
            core::ptr::write_volatile(ring_entry, ring_phys | GGTT_PRESENT);
            core::ptr::write_volatile(hwsp_entry, hwsp_phys | GGTT_PRESENT);
        }
        flush_cache_lines(ring_entry as u64, GGTT_ENTRY_BYTES as usize);
        flush_cache_lines(hwsp_entry as u64, GGTT_ENTRY_BYTES as usize);
        ggtt_invalidate(mmio)?;

        let base = mmio + engine.mmio_base();
        unsafe {
            let ctl = (base + RING_CTL_OFF) as *mut u32;
            let head = (base + RING_HEAD_OFF) as *mut u32;
            let tail = (base + RING_TAIL_OFF) as *mut u32;
            let start = (base + RING_START_OFF) as *mut u32;
            let hws = (base + RING_HWS_PGA_GEN6_OFF) as *mut u32;
            core::ptr::write_volatile(ctl, 0);
            core::ptr::write_volatile(hws, hwsp_gpu_va);
            core::ptr::write_volatile(head, 0);
            core::ptr::write_volatile(tail, 0);
            core::ptr::write_volatile(start, ring_gpu_va);
            // Enable ring with 4 KiB length field (0 => 1 page per PRM).
            core::ptr::write_volatile(ctl, 1);
            let _ = core::ptr::read_volatile(ctl);
        }

        Ok(Self {
            engine,
            mmio,
            ring_page,
            ring_phys,
            ring_gpu_va,
            hwsp_page,
            hwsp_phys,
            hwsp_gpu_va,
            ring_bytes: Self::RING_SIZE_BYTES,
            tail: 0,
            seqno: 0,
            initialized: true,
        })
    }

    pub fn engine(&self) -> IntelEngine {
        self.engine
    }

    pub fn current_seqno(&self) -> u32 {
        self.seqno
    }

    pub fn ring_gpu_va(&self) -> u32 {
        self.ring_gpu_va
    }

    pub fn hwsp_gpu_va(&self) -> u32 {
        self.hwsp_gpu_va
    }

    /// Submit raw dwords followed by an engine-appropriate flush and seqno
    /// fence write into the HWSP. Returns the assigned fence `seqno`.
    pub fn submit_dwords(&mut self, words: &[u32]) -> Result<u32, &'static str> {
        if !self.initialized {
            return Err("command ring not initialized");
        }
        // Keep the total emission qword-aligned (even dword count).
        let fence_words: usize = match self.engine {
            IntelEngine::Rcs0 => 6, // PIPE_CONTROL post-sync write imm
            IntelEngine::Bcs0 => 8, // MI_STORE_DWORD_IMM + MI_FLUSH_DW
        };
        let total_words = words.len() + fence_words;
        let pad_word = total_words & 1;
        let emit_bytes = ((total_words + pad_word) * 4) as u32;
        if emit_bytes >= self.ring_bytes {
            return Err("command packet exceeds ring buffer capacity");
        }

        // Wrap to offset 0 with MI_NOOPs if the packet won't fit at the end.
        if self.tail + emit_bytes > self.ring_bytes {
            let rem = self.ring_bytes - self.tail;
            unsafe {
                self.ring_page.add(self.tail as usize).write_bytes(0, rem as usize);
            }
            flush_cache_lines(self.ring_page as u64 + self.tail as u64, rem as usize);
            self.tail = 0;
        }

        let seqno = self.seqno.wrapping_add(1);
        let fence_addr = self.hwsp_gpu_va.wrapping_add(Self::SEQNO_OFFSET);
        let start_tail = self.tail as usize;
        let mut cursor = start_tail;

        unsafe {
            let mut write_dw = |w: u32| {
                core::ptr::write_volatile(self.ring_page.add(cursor) as *mut u32, w);
                cursor += 4;
            };
            for &w in words {
                write_dw(w);
            }
            if pad_word != 0 {
                write_dw(gen12_cmd::MI_NOOP);
            }
            match self.engine {
                IntelEngine::Rcs0 => {
                    write_dw(gen12_cmd::PIPE_CONTROL_6DW);
                    write_dw(
                        gen12_cmd::PC_CS_STALL
                            | gen12_cmd::PC_RENDER_TARGET_CACHE_FLUSH
                            | gen12_cmd::PC_DEPTH_CACHE_FLUSH
                            | gen12_cmd::PC_DC_FLUSH_ENABLE
                            | gen12_cmd::PC_POST_SYNC_WRITE_IMM
                            | gen12_cmd::PC_GLOBAL_GTT_IVB,
                    );
                    write_dw(fence_addr);
                    write_dw(0);
                    write_dw(seqno);
                    write_dw(0);
                }
                IntelEngine::Bcs0 => {
                    write_dw(gen12_cmd::MI_STORE_DWORD_IMM_GGTT);
                    write_dw(fence_addr);
                    write_dw(0);
                    write_dw(seqno);
                    write_dw(gen12_cmd::MI_FLUSH_DW_4DW);
                    write_dw(0);
                    write_dw(0);
                    write_dw(0);
                }
            }
        }

        flush_cache_lines(self.ring_page as u64 + start_tail as u64, emit_bytes as usize);
        self.tail = (self.tail + emit_bytes) % self.ring_bytes;
        self.seqno = seqno;

        // Ring the hardware tail doorbell.
        let tail_reg = (self.mmio + self.engine.mmio_base() + RING_TAIL_OFF) as *mut u32;
        unsafe {
            core::ptr::write_volatile(tail_reg, self.tail);
            let _ = core::ptr::read_volatile(tail_reg);
        }
        Ok(seqno)
    }

    /// Submit a secondary batch buffer at `batch_gpu_va` via `MI_BATCH_BUFFER_START`.
    pub fn submit_batch(&mut self, batch_gpu_va: u64, is_ppgtt: bool) -> Result<u32, &'static str> {
        let cmd = if is_ppgtt {
            gen12_cmd::MI_BATCH_BUFFER_START_PPGTT
        } else {
            gen12_cmd::MI_BATCH_BUFFER_START_GGTT
        };
        let packet = [cmd, batch_gpu_va as u32, (batch_gpu_va >> 32) as u32, gen12_cmd::MI_NOOP];
        self.submit_dwords(&packet)
    }

    /// Poll the HWSP fence until the GPU writes `>= target` (or timeout).
    pub fn wait_seqno(&self, target: u32, max_polls: usize) -> Result<(), &'static str> {
        if !self.initialized {
            return Err("command ring not initialized");
        }
        let slot = unsafe { self.hwsp_page.add(Self::SEQNO_OFFSET as usize) as *const u32 };
        for _ in 0..max_polls {
            flush_cache_lines(slot as u64, 4);
            let completed = unsafe { core::ptr::read_volatile(slot) };
            if completed.wrapping_sub(target) < (1u32 << 31) {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err("Intel GPU command ring fence timeout")
    }

    /// Submit a 2D hardware blitter copy (`XY_FAST_COPY_BLT`) on BCS0.
    pub fn submit_blit_copy(
        &mut self,
        src_gpu_va: u64,
        src_pitch: u32,
        dst_gpu_va: u64,
        dst_pitch: u32,
        width_px: u16,
        height_px: u16,
    ) -> Result<u32, &'static str> {
        if self.engine != IntelEngine::Bcs0 {
            return Err("XY_FAST_COPY_BLT requires BCS0 engine");
        }
        let pkt = [
            gen12_cmd::XY_FAST_COPY_BLT_10DW,
            // 32 bpp linear copy (bits 25:24 = 0b11 for 32bpp, tiling = 0 linear).
            (0b11 << 24) | (dst_pitch & 0xFFFF),
            0, // dst (x1, y1)
            (u32::from(height_px) << 16) | u32::from(width_px),
            dst_gpu_va as u32,
            (dst_gpu_va >> 32) as u32,
            0, // src (x1, y1)
            src_pitch & 0xFFFF,
            src_gpu_va as u32,
            (src_gpu_va >> 32) as u32,
        ];
        self.submit_dwords(&pkt)
    }

    /// Emit a minimal Gen12 3D pipeline state + draw batch into `batch_buf`
    /// (for RCS0 submission via `submit_batch`). Returns dword count written.
    pub fn encode_3d_draw_batch(
        batch_buf: &mut [u32],
        general_state_base: u64,
        surface_state_base: u64,
        dynamic_state_base: u64,
        instruction_state_base: u64,
        topology: u32,
        vertex_count: u32,
        start_vertex: u32,
        instance_count: u32,
    ) -> Result<usize, &'static str> {
        // 1 (PIPELINE_SELECT) + 16 (STATE_BASE_ADDRESS) + 7 (3DPRIMITIVE)
        // + 6 (PIPE_CONTROL full flush) + 1 (MI_BATCH_BUFFER_END) + 1 (NOOP) = 32 dwords.
        const NEEDED: usize = 32;
        if batch_buf.len() < NEEDED {
            return Err("3D batch buffer too small");
        }
        let mut i = 0usize;
        let mut push = |w: u32| {
            batch_buf[i] = w;
            i += 1;
        };

        // Select 3D pipeline.
        push(gen12_cmd::PIPELINE_SELECT_3D);

        // STATE_BASE_ADDRESS (Gen12, 16 dwords) with modify-enable bit (bit 0).
        push(gen12_cmd::STATE_BASE_ADDRESS_16DW);
        push((general_state_base as u32 & !0xFFF) | 1);
        push((general_state_base >> 32) as u32);
        push(0); // stateless data port access control
        push((surface_state_base as u32 & !0xFFF) | 1);
        push((surface_state_base >> 32) as u32);
        push((dynamic_state_base as u32 & !0xFFF) | 1);
        push((dynamic_state_base >> 32) as u32);
        push(0); // indirect object base lo
        push(0); // indirect object base hi
        push((instruction_state_base as u32 & !0xFFF) | 1);
        push((instruction_state_base >> 32) as u32);
        push(1); // general state buffer size (modify enable)
        push(1); // dynamic state buffer size (modify enable)
        push(0); // indirect object buffer size
        push(1); // instruction buffer size (modify enable)

        // 3DPRIMITIVE (7 dwords).
        push(gen12_cmd::CMD_3DPRIMITIVE_7DW);
        push(topology & 0x3F);
        push(vertex_count);
        push(start_vertex);
        push(instance_count.max(1));
        push(0); // start instance location
        push(0); // base vertex location

        // Full render/depth/texture cache flush + CS stall.
        push(gen12_cmd::PIPE_CONTROL_6DW);
        push(
            gen12_cmd::PC_CS_STALL
                | gen12_cmd::PC_RENDER_TARGET_CACHE_FLUSH
                | gen12_cmd::PC_DEPTH_CACHE_FLUSH
                | gen12_cmd::PC_DC_FLUSH_ENABLE
                | gen12_cmd::PC_STATE_CACHE_INV
                | gen12_cmd::PC_CONST_CACHE_INV
                | gen12_cmd::PC_VF_CACHE_INV
                | gen12_cmd::PC_INST_CACHE_INV
                | gen12_cmd::PC_TEX_CACHE_INV,
        );
        push(0);
        push(0);
        push(0);
        push(0);

        // End batch (qword-aligned with NOOP).
        push(gen12_cmd::MI_BATCH_BUFFER_END);
        push(gen12_cmd::MI_NOOP);
        Ok(i)
    }

    /// Physical address of the ring buffer (for diagnostics).
    pub fn ring_phys(&self) -> u64 {
        self.ring_phys
    }

    /// Physical address of the HWSP (for diagnostics).
    pub fn hwsp_phys(&self) -> u64 {
        self.hwsp_phys
    }
}
