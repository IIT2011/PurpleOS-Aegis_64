//! Interrupt allocation and dispatch for ABI v3 driver modules.
//!
//! Vectors 0x60..=0x7F are reserved for module MSI/MSI-X interrupts.
//! Each vector dispatches to the handler registered by the owning module;
//! the interrupt entry/exit path in `idt::interrupt_dispatch` sends the
//! APIC EOI after `irq_dispatch` returns.
//!
//! MSI is supported; MSI-X supports the first table entry (single vector).
//! Both program the local APIC physical destination of the boot CPU.

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

#[cfg(target_arch = "x86_64")]
use crate::arch::x86_64::idt::{self, InterruptFrame};
use crate::sync::Spinlock;

pub const IRQ_OK: i32 = 0;
pub const IRQ_ERR_INVALID: i32 = -22;
pub const IRQ_ERR_NOSPACE: i32 = -28;
pub const IRQ_ERR_NODEV: i32 = -19;
pub const IRQ_ERR_NOTSUP: i32 = -95;

const VECTOR_BASE: u32 = 0x60;
const VECTOR_COUNT: usize = 32;

#[derive(Copy, Clone)]
struct IrqSlot {
    used: bool,
    handler: Option<extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
    /// Handlers currently executing for this slot (possibly on other CPUs).
    inflight: usize,
    /// release_vector() was called while a handler was still running; the
    /// last handler to exit finalizes the slot.
    release_pending: bool,
}

const IRQ_MAX_CPUS: usize = 8;

/// Vector currently being serviced by each CPU, used to detect a release
/// issued from inside its own handler (where waiting would deadlock).
static CURRENT_VECTOR: [AtomicU32; IRQ_MAX_CPUS] =
    [const { AtomicU32::new(u32::MAX) }; IRQ_MAX_CPUS];

// Context pointers are owned by the owning module and serialized by the
// IRQ table lock; the handler runs with interrupts disabled.
unsafe impl Send for IrqSlot {}

impl IrqSlot {
    const fn empty() -> Self {
        Self {
            used: false,
            handler: None,
            ctx: ptr::null_mut(),
            inflight: 0,
            release_pending: false,
        }
    }
}

struct IrqTable {
    slots: [IrqSlot; VECTOR_COUNT],
}

static IRQ_TABLE: Spinlock<IrqTable> = Spinlock::new(IrqTable {
    slots: [IrqSlot::empty(); VECTOR_COUNT],
});

fn vector_to_index(vector: u32) -> Option<usize> {
    if vector < VECTOR_BASE || vector >= VECTOR_BASE + VECTOR_COUNT as u32 {
        None
    } else {
        Some((vector - VECTOR_BASE) as usize)
    }
}

fn alloc_slot() -> Option<u32> {
    let mut table = IRQ_TABLE.lock();
    for (i, slot) in table.slots.iter_mut().enumerate() {
        if !slot.used {
            *slot = IrqSlot {
                used: true,
                ..IrqSlot::empty()
            };
            return Some(VECTOR_BASE + i as u32);
        }
    }
    None
}

fn free_slot(vector: u32) {
    if let Some(idx) = vector_to_index(vector) {
        let mut table = IRQ_TABLE.lock();
        let slot = &mut table.slots[idx];
        slot.handler = None;
        slot.ctx = ptr::null_mut();
        if slot.inflight == 0 {
            *slot = IrqSlot::empty();
        } else {
            slot.release_pending = true;
        }
    }
}

/// Entry point registered in the IDT for module vectors.
#[cfg(target_arch = "x86_64")]
fn irq_dispatch(frame: &mut InterruptFrame) {
    let vector = frame.int_no as u32;
    let Some(idx) = vector_to_index(vector) else {
        return;
    };
    let cpu = crate::kernel::smp::get_cpu_id().min(IRQ_MAX_CPUS - 1);
    let (handler, ctx) = {
        let mut table = IRQ_TABLE.lock();
        let slot = &mut table.slots[idx];
        match slot.handler {
            Some(handler) => {
                slot.inflight += 1;
                (handler, slot.ctx)
            }
            None => return,
        }
    };
    CURRENT_VECTOR[cpu].store(vector, Ordering::Relaxed);
    handler(ctx);
    CURRENT_VECTOR[cpu].store(u32::MAX, Ordering::Relaxed);
    let mut table = IRQ_TABLE.lock();
    let slot = &mut table.slots[idx];
    slot.inflight = slot.inflight.saturating_sub(1);
    if slot.inflight == 0 && slot.release_pending {
        *slot = IrqSlot::empty();
    }
}

/// `irq_register(vector, handler, ctx) -> i32`: attach a module handler to
/// a vector previously returned by `irq_alloc_msi`/`irq_alloc_msix`.
pub extern "C" fn driver_irq_register(
    vector: u32,
    handler: Option<extern "C" fn(*mut c_void)>,
    ctx: *mut c_void,
) -> i32 {
    let Some(idx) = vector_to_index(vector) else {
        return IRQ_ERR_INVALID;
    };
    let Some(handler) = handler else {
        return IRQ_ERR_INVALID;
    };
    {
        let mut table = IRQ_TABLE.lock();
        let slot = &mut table.slots[idx];
        if !slot.used || slot.inflight != 0 {
            return IRQ_ERR_INVALID;
        }
        slot.handler = Some(handler);
        slot.ctx = ctx;
    }
    #[cfg(target_arch = "x86_64")]
    idt::register_handler(vector as usize, irq_dispatch);
    #[cfg(target_arch = "aarch64")]
    crate::drivers::serial::println(
        "IRQ/ARM64: handler registered; GIC interrupt routing for module vectors is not wired yet",
    );
    IRQ_OK
}

/// `irq_unregister(vector) -> i32`: detach the handler. The vector slot is
/// released when its owner is unloaded through `irq_release_vector`.
pub extern "C" fn driver_irq_unregister(vector: u32) -> i32 {
    let Some(idx) = vector_to_index(vector) else {
        return IRQ_ERR_INVALID;
    };
    let mut table = IRQ_TABLE.lock();
    if !table.slots[idx].used {
        return IRQ_ERR_INVALID;
    }
    table.slots[idx].handler = None;
    table.slots[idx].ctx = ptr::null_mut();
    IRQ_OK
}

/// No-op for edge-triggered MSI/MSI-X; the APIC EOI is issued by the
/// interrupt exit path after the handler returns.
pub extern "C" fn driver_irq_ack(_vector: u32) -> i32 {
    IRQ_OK
}

// ---- PCI config helpers ------------------------------------------------

#[cfg(target_arch = "x86_64")]
fn cfg_read_byte(bus: u8, slot: u8, func: u8, offset: u8) -> u8 {
    let word = crate::drivers::pci::read_config_u32(bus, slot, func, offset & !3);
    ((word >> ((offset & 3) * 8)) & 0xFF) as u8
}

#[cfg(target_arch = "x86_64")]
fn cfg_read_word(bus: u8, slot: u8, func: u8, offset: u8) -> u16 {
    let word = crate::drivers::pci::read_config_u32(bus, slot, func, offset & !3);
    ((word >> ((offset & 3) * 8)) & 0xFFFF) as u16
}

#[cfg(target_arch = "x86_64")]
fn cfg_write_word(bus: u8, slot: u8, func: u8, offset: u8, value: u16) {
    let aligned = offset & !3;
    let shift = (offset & 3) * 8;
    let mut dword = crate::drivers::pci::read_config_u32(bus, slot, func, aligned);
    dword &= !(0xFFFFu32 << shift);
    dword |= (value as u32) << shift;
    crate::drivers::pci::write_config_u32(bus, slot, func, aligned, dword);
}

/// Probe a memory BAR's size by writing all-ones and restoring the original
/// value. Returns 0 when the BAR is absent/I/O or the size is not decodable.
#[cfg(target_arch = "x86_64")]
fn pci_bar_size(bus: u8, slot: u8, func: u8, bir: u32) -> u64 {
    if bir > 5 {
        return 0;
    }
    let offset = (0x10 + bir * 4) as u8;
    let orig_low = crate::drivers::pci::read_config_u32(bus, slot, func, offset);
    if orig_low == 0 || orig_low == 0xFFFF_FFFF || (orig_low & 1) != 0 {
        return 0;
    }
    let is_64bit = ((orig_low >> 1) & 3) == 2 && bir < 5;
    let orig_high = if is_64bit {
        crate::drivers::pci::read_config_u32(bus, slot, func, offset + 4)
    } else {
        0
    };
    crate::drivers::pci::write_config_u32(bus, slot, func, offset, 0xFFFF_FFFF);
    if is_64bit {
        crate::drivers::pci::write_config_u32(bus, slot, func, offset + 4, 0xFFFF_FFFF);
    }
    let mask_low = crate::drivers::pci::read_config_u32(bus, slot, func, offset);
    let mask_high = if is_64bit {
        crate::drivers::pci::read_config_u32(bus, slot, func, offset + 4)
    } else {
        0
    };
    crate::drivers::pci::write_config_u32(bus, slot, func, offset, orig_low);
    if is_64bit {
        crate::drivers::pci::write_config_u32(bus, slot, func, offset + 4, orig_high);
    }
    let mask = if is_64bit {
        ((mask_high as u64) << 32) | (mask_low & !0xF) as u64
    } else {
        (mask_low & !0xF) as u64
    };
    if mask == 0 {
        return 0;
    }
    (!mask).wrapping_add(1)
}

#[cfg(target_arch = "x86_64")]
fn capability_pointer(bus: u8, slot: u8, func: u8) -> Option<u8> {
    let status = crate::drivers::pci::read_config_u32(bus, slot, func, 0x04) >> 16;
    if (status & 0x10) == 0 {
        return None;
    }
    let ptr = (crate::drivers::pci::read_config_u32(bus, slot, func, 0x34) & 0xFC) as u8;
    if ptr >= 0x40 && ptr <= 0xFC {
        Some(ptr)
    } else {
        None
    }
}

#[cfg(target_arch = "x86_64")]
fn next_capability(bus: u8, slot: u8, func: u8, cap: u8) -> u8 {
    (cfg_read_byte(bus, slot, func, cap + 1) & 0xFC) as u8
}

#[cfg(target_arch = "x86_64")]
fn msi_address() -> u32 {
    let apic_id = crate::drivers::apic::get_id() & 0xFF;
    0xFEE0_0000 | (apic_id << 12)
}

#[cfg(target_arch = "x86_64")]
fn alloc_msi_vector(handle: u32, count: u32) -> Result<u32, i32> {
    if count != 1 {
        return Err(IRQ_ERR_NOTSUP);
    }
    let Some((bus, slot, func)) = crate::kernel::driver_model::pci_loc(handle) else {
        return Err(IRQ_ERR_NODEV);
    };
    let vector = alloc_slot().ok_or(IRQ_ERR_NOSPACE)?;
    let Some(mut cap) = capability_pointer(bus, slot, func) else {
        free_slot(vector);
        return Err(IRQ_ERR_NOTSUP);
    };
    let mut found = false;
    for _ in 0..48 {
        let id = cfg_read_byte(bus, slot, func, cap);
        if id == 0x05 {
            found = true;
            break;
        }
        if id == 0x11 {
            // MSI-X capability found before MSI; report MSI-X path instead
            break;
        }
        let next = next_capability(bus, slot, func, cap);
        if next == 0 || next == cap {
            break;
        }
        cap = next;
    }
    if !found {
        free_slot(vector);
        return Err(IRQ_ERR_NOTSUP);
    }
    let control = cfg_read_word(bus, slot, func, cap + 2);
    let is_64bit = (control & (1 << 7)) != 0;
    let addr_low = cap + 4;
    let data_offset = if is_64bit { cap + 12 } else { cap + 8 };
    crate::drivers::pci::enable_bus_mastering(bus, slot, func);
    crate::drivers::pci::write_config_u32(bus, slot, func, addr_low, msi_address());
    if is_64bit {
        crate::drivers::pci::write_config_u32(bus, slot, func, cap + 8, 0);
    }
    // Message Data: vector in bits 7:0, edge-triggered, fixed delivery.
    crate::drivers::pci::write_config_u32(bus, slot, func, data_offset & !3, vector);
    // Enable MSI, MME = 0 (one vector), clear per-vector mask if present.
    let new_control = (control & !(0x7 << 4)) | 0x0001;
    cfg_write_word(bus, slot, func, cap + 2, new_control);
    Ok(vector)
}

#[cfg(target_arch = "x86_64")]
fn find_capability(bus: u8, slot: u8, func: u8, id: u8) -> Option<u8> {
    let mut cap = capability_pointer(bus, slot, func)?;
    for _ in 0..48 {
        let cid = cfg_read_byte(bus, slot, func, cap);
        if cid == id {
            return Some(cap);
        }
        let next = next_capability(bus, slot, func, cap);
        if next == 0 || next == cap {
            break;
        }
        cap = next;
    }
    None
}

#[cfg(target_arch = "x86_64")]
fn alloc_msix_vector(handle: u32, count: u32) -> Result<u32, i32> {
    if count != 1 {
        return Err(IRQ_ERR_NOTSUP);
    }
    let Some((bus, slot, func)) = crate::kernel::driver_model::pci_loc(handle) else {
        return Err(IRQ_ERR_NODEV);
    };
    let Some(cap) = find_capability(bus, slot, func, 0x11) else {
        return Err(IRQ_ERR_NOTSUP);
    };
    let control = cfg_read_word(bus, slot, func, cap + 2);
    if (control & 0x7FF) == 0 {
        return Err(IRQ_ERR_NOTSUP);
    }
    let table = crate::drivers::pci::read_config_u32(bus, slot, func, cap + 4);
    let bir = (table & 0x7) as u32;
    if bir > 5 {
        return Err(IRQ_ERR_NODEV);
    }
    let table_offset = u64::from(table & !0x7);
    let mut bar = 0u64;
    let kind = crate::kernel::driver_model::driver_dev_get_bar(handle, bir, &mut bar);
    if kind != 0 || bar == 0 {
        return Err(IRQ_ERR_NODEV);
    }
    // The table entry must lie inside the BAR's actual decode window.
    let bar_size = pci_bar_size(bus, slot, func, bir);
    if bar_size == 0
        || table_offset
            .checked_add(16)
            .is_none_or(|end| end > bar_size)
    {
        return Err(IRQ_ERR_NODEV);
    }
    let Some(phys) = bar.checked_add(table_offset) else {
        return Err(IRQ_ERR_NODEV);
    };
    // Map the page containing the MSI-X table entry.
    if crate::mm::vmm::map_mmio_range(phys, 16).is_err() {
        return Err(IRQ_ERR_NODEV);
    }
    let vector = alloc_slot().ok_or(IRQ_ERR_NOSPACE)?;
    crate::drivers::pci::enable_bus_mastering(bus, slot, func);
    // Disable MSI-X while programming entry 0.
    cfg_write_word(bus, slot, func, cap + 2, control & !0x8000);
    let base = phys as *mut u8;
    if (base as usize) == 0 {
        free_slot(vector);
        return Err(IRQ_ERR_NODEV);
    }
    unsafe {
        // Table entry 0: addr low, addr high, data, vector control.
        ptr::write_volatile(base as *mut u32, msi_address());
        ptr::write_volatile((base.add(4)) as *mut u32, 0);
        ptr::write_volatile((base.add(8)) as *mut u32, vector);
        ptr::write_volatile((base.add(12)) as *mut u32, 0);
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    // Enable MSI-X, clear mask-all.
    cfg_write_word(bus, slot, func, cap + 2, (control | 0x8000) & !0x4000);
    Ok(vector)
}

/// `irq_alloc_msi(handle, count, out_vec: *mut u16) -> i32`.
/// Programs MSI for the device and returns the allocated vector.
pub extern "C" fn driver_irq_alloc_msi(handle: u32, count: u32, out_vec: *mut u16) -> i32 {
    if out_vec.is_null() {
        return IRQ_ERR_INVALID;
    }
    #[cfg(target_arch = "x86_64")]
    {
        match alloc_msi_vector(handle, count) {
            Ok(vector) => {
                unsafe { out_vec.write(vector as u16) };
                IRQ_OK
            }
            Err(e) => e,
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // GICv2 has no MSI support (that requires a GICv3 ITS).
        let _ = (handle, count);
        IRQ_ERR_NOTSUP
    }
}

/// `irq_alloc_msix(handle, count, out_vec: *mut u16) -> i32`.
pub extern "C" fn driver_irq_alloc_msix(handle: u32, count: u32, out_vec: *mut u16) -> i32 {
    if out_vec.is_null() {
        return IRQ_ERR_INVALID;
    }
    #[cfg(target_arch = "x86_64")]
    {
        match alloc_msix_vector(handle, count) {
            Ok(vector) => {
                unsafe { out_vec.write(vector as u16) };
                IRQ_OK
            }
            Err(e) => e,
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // GICv2 has no MSI-X support (that requires a GICv3 ITS).
        let _ = (handle, count);
        IRQ_ERR_NOTSUP
    }
}

/// Release a vector's slot (used on module unload/cleanup).
///
/// The slot is never recycled while its handler is still executing. When
/// called from outside that handler we wait for in-flight execution to
/// drain before returning, so the owner may safely free its context.
pub fn release_vector(vector: u32) {
    let Some(idx) = vector_to_index(vector) else {
        return;
    };
    let cpu = crate::kernel::smp::get_cpu_id().min(IRQ_MAX_CPUS - 1);
    let in_own_handler = CURRENT_VECTOR[cpu].load(Ordering::Relaxed) == vector;
    {
        let mut table = IRQ_TABLE.lock();
        let slot = &mut table.slots[idx];
        if !slot.used {
            return;
        }
        slot.handler = None;
        slot.ctx = ptr::null_mut();
        if slot.inflight == 0 {
            *slot = IrqSlot::empty();
            return;
        }
        slot.release_pending = true;
    }
    if in_own_handler {
        // The dispatch exit path finalizes the slot after this handler.
        return;
    }
    // Bounded wait for handlers running on other CPUs. On timeout the last
    // exiting handler finalizes the slot (no reuse happens either way).
    for _ in 0..10_000_000u32 {
        {
            let mut table = IRQ_TABLE.lock();
            let slot = &mut table.slots[idx];
            if slot.inflight == 0 {
                *slot = IrqSlot::empty();
                return;
            }
        }
        core::hint::spin_loop();
    }
}
