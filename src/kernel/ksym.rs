use crate::sync::Spinlock;

#[derive(Copy, Clone)]
pub struct Symbol {
    pub name: &'static str,
    pub addr: u64,
}

extern "C" {
    fn memcpy(dest: *mut u8, src: *const u8, n: usize) -> *mut u8;
    fn memset(dst: *mut u8, val: i32, n: usize) -> *mut u8;
    fn memmove(dest: *mut u8, src: *const u8, n: usize) -> *mut u8;
}

/// Driver ABI v2: locate a PCI device; on success returns its raw BAR0
/// and writes the packed location (bus<<16 | slot<<8 | func) to `loc_out`.
pub extern "C" fn driver_pci_find_bar0(vendor: u16, device: u16, loc_out: *mut u32) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        match crate::drivers::pci::find_device(vendor, device) {
            Some(dev) => {
                if !loc_out.is_null() {
                    unsafe {
                        loc_out.write(
                            ((dev.bus as u32) << 16) | ((dev.slot as u32) << 8) | dev.func as u32,
                        );
                    }
                }
                dev.bar0 as u64
            }
            None => 0,
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // No PCI host bridge driver is bound on ARM64 yet.
        let _ = (vendor, device, loc_out);
        0
    }
}

/// Driver ABI v2: identity-map an MMIO aperture; returns the phys
/// address as the virtual base on success, 0 on failure.
pub extern "C" fn driver_mmio_map_range(phys: u64, size: u64) -> u64 {
    if crate::mm::vmm::map_mmio_range(phys, size as usize).is_ok() {
        phys
    } else {
        0
    }
}

/// Driver ABI v2: coherent DMA allocation; returns the kernel
/// virtual pointer (null on failure) and the bus address via out-param.
pub extern "C" fn driver_dma_alloc_coherent(size: u64, phys_out: *mut u64) -> *mut u8 {
    #[cfg(target_arch = "x86_64")]
    {
        match unsafe { crate::drivers::dma::alloc_coherent(size as usize) } {
            Some((ptr, phys)) => {
                if !phys_out.is_null() {
                    unsafe { phys_out.write(phys) };
                }
                ptr
            }
            None => core::ptr::null_mut(),
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // Identity-mapped coherent allocation from the frame allocator.
        let pages = (size as usize).div_ceil(crate::mm::pmm::PAGE_SIZE).max(1);
        match crate::mm::pmm::alloc_frames(pages) {
            Some(phys) => {
                if !phys_out.is_null() {
                    unsafe { phys_out.write(phys as u64) };
                }
                phys as *mut u8
            }
            None => core::ptr::null_mut(),
        }
    }
}

/// Driver ABI v2: release a coherent DMA allocation.
pub extern "C" fn driver_dma_free_coherent(ptr: *mut u8, size: u64) {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::drivers::dma::free_coherent(ptr, size as usize) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let pages = (size as usize).div_ceil(crate::mm::pmm::PAGE_SIZE).max(1);
        let _ = crate::mm::pmm::free_frames(ptr as usize, pages);
    }
}

/// Driver ABI v3: PCI config-space access by packed location
/// (bus<<16 | slot<<8 | func). Offset is dword-aligned by the driver.
pub extern "C" fn driver_pci_read_config(loc: u32, offset: u32) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        let bus = ((loc >> 16) & 0xFF) as u8;
        let slot = ((loc >> 8) & 0xFF) as u8;
        let func = (loc & 0x07) as u8;
        crate::drivers::pci::read_config_u32(bus, slot, func, (offset & 0xFC) as u8)
    }
    #[cfg(target_arch = "aarch64")]
    {
        // No PCIe ECAM backend is bound on ARM64 yet.
        let _ = (loc, offset);
        u32::MAX
    }
}

pub extern "C" fn driver_pci_write_config(loc: u32, offset: u32, value: u32) {
    #[cfg(target_arch = "x86_64")]
    {
        let bus = ((loc >> 16) & 0xFF) as u8;
        let slot = ((loc >> 8) & 0xFF) as u8;
        let func = (loc & 0x07) as u8;
        crate::drivers::pci::write_config_u32(bus, slot, func, (offset & 0xFC) as u8, value)
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = (loc, offset, value);
    }
}

/// Driver ABI v3: map a physical DMA buffer for device access. Without an
/// IOMMU this is an identity mapping validated for range; with an IOMMU it
/// will return the domain IOVA. Returns 0 on invalid arguments.
pub extern "C" fn driver_dma_map(phys: u64, len: u64, _direction: u32) -> u64 {
    if len == 0 || phys < 0x1000 {
        return 0;
    }
    if phys.checked_add(len).is_none_or(|end| end >= (1u64 << 47)) {
        return 0;
    }
    phys
}

pub extern "C" fn driver_dma_unmap(dma_addr: u64, len: u64, _direction: u32) -> i32 {
    if dma_addr == 0 || len == 0 {
        return -22;
    }
    0
}

/// Driver ABI v2: x86 port I/O (for PIO NICs such as RTL8139).
pub extern "C" fn driver_port_read_u8(port: u16) -> u8 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::inb(port) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = port;
        0
    }
}

pub extern "C" fn driver_port_read_u16(port: u16) -> u16 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::inw(port) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = port;
        0
    }
}

pub extern "C" fn driver_port_read_u32(port: u16) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::inl(port) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = port;
        0
    }
}

pub extern "C" fn driver_port_write_u8(port: u16, value: u8) {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::outb(port, value) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = (port, value);
    }
}

pub extern "C" fn driver_port_write_u16(port: u16, value: u16) {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::outw(port, value) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = (port, value);
    }
}

pub extern "C" fn driver_port_write_u32(port: u16, value: u32) {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe { crate::arch::x86_64::io::outl(port, value) }
    }
    #[cfg(target_arch = "aarch64")]
    {
        let _ = (port, value);
    }
}

/// Driver ABI v2: write a UTF-8 log string to the serial console.
pub extern "C" fn driver_log_str(ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    let text = core::str::from_utf8(bytes).unwrap_or("?");
    crate::drivers::serial::print(text);
}

static SYMBOLS: Spinlock<[Symbol; 66]> = Spinlock::new([
    Symbol {
        name: "kprintf",
        addr: 0,
    },
    Symbol {
        name: "serial_write",
        addr: 0,
    },
    Symbol {
        name: "pmm_alloc_frame",
        addr: 0,
    },
    Symbol {
        name: "pmm_free_frame",
        addr: 0,
    },
    Symbol {
        name: "vmm_map_page",
        addr: 0,
    },
    Symbol {
        name: "task_create",
        addr: 0,
    },
    Symbol {
        name: "task_yield",
        addr: 0,
    },
    Symbol {
        name: "pit_get_ticks",
        addr: 0,
    },
    Symbol {
        name: "pci_enable_bus_mastering",
        addr: 0,
    },
    Symbol {
        name: "aegisfs_sync",
        addr: 0,
    },
    Symbol {
        name: "pci_find_bar0",
        addr: 0,
    },
    Symbol {
        name: "mmio_map_range",
        addr: 0,
    },
    Symbol {
        name: "dma_alloc_coherent",
        addr: 0,
    },
    Symbol {
        name: "dma_free_coherent",
        addr: 0,
    },
    Symbol {
        name: "log_str",
        addr: 0,
    },
    Symbol {
        name: "memcpy",
        addr: 0,
    },
    Symbol {
        name: "memset",
        addr: 0,
    },
    Symbol {
        name: "memmove",
        addr: 0,
    },
    Symbol {
        name: "port_read_u8",
        addr: 0,
    },
    Symbol {
        name: "port_read_u16",
        addr: 0,
    },
    Symbol {
        name: "port_read_u32",
        addr: 0,
    },
    Symbol {
        name: "port_write_u8",
        addr: 0,
    },
    Symbol {
        name: "port_write_u16",
        addr: 0,
    },
    Symbol {
        name: "port_write_u32",
        addr: 0,
    },
    // Voidgate system-service surface (design §10.5): generic registry +
    // thin wrappers only — no policy logic. Slots 24..41.
    Symbol { name: "svc_register", addr: 0 },
    Symbol { name: "svc_lookup", addr: 0 },
    Symbol { name: "svc_unregister", addr: 0 },
    Symbol { name: "svc_set_voidgate_ready", addr: 0 },
    Symbol { name: "svc_lock_acquire", addr: 0 },
    Symbol { name: "svc_lock_release", addr: 0 },
    Symbol { name: "vg_vfs_read", addr: 0 },
    Symbol { name: "vg_vfs_write", addr: 0 },
    Symbol { name: "vg_vfs_file_size", addr: 0 },
    Symbol { name: "vg_audit_record", addr: 0 },
    Symbol { name: "vg_event_emit", addr: 0 },
    Symbol { name: "vg_current_identity", addr: 0 },
    Symbol { name: "vg_sha256", addr: 0 },
    Symbol { name: "vg_crc32", addr: 0 },
    Symbol { name: "vg_verify_control_file", addr: 0 },
    Symbol { name: "vg_ebpf_load", addr: 0 },
    Symbol { name: "vg_ebpf_run", addr: 0 },
    Symbol { name: "vg_ebpf_unload", addr: 0 },
    Symbol { name: "vg_alloc", addr: 0 },
    Symbol { name: "vg_alloc_zeroed", addr: 0 },
    Symbol { name: "vg_dealloc", addr: 0 },
    // ABI v3 driver surface (slots 45..60).
    Symbol { name: "pci_read_config", addr: 0 },
    Symbol { name: "pci_write_config", addr: 0 },
    Symbol { name: "dev_get_loc", addr: 0 },
    Symbol { name: "dev_get_id", addr: 0 },
    Symbol { name: "dev_get_bar", addr: 0 },
    Symbol { name: "irq_alloc_msi", addr: 0 },
    Symbol { name: "irq_alloc_msix", addr: 0 },
    Symbol { name: "irq_register", addr: 0 },
    Symbol { name: "irq_unregister", addr: 0 },
    Symbol { name: "irq_ack", addr: 0 },
    Symbol { name: "dma_map", addr: 0 },
    Symbol { name: "dma_unmap", addr: 0 },
    Symbol { name: "blk_register", addr: 0 },
    Symbol { name: "blk_unregister", addr: 0 },
    Symbol { name: "request_firmware", addr: 0 },
    Symbol { name: "release_firmware", addr: 0 },
    Symbol { name: "audio_register", addr: 0 },
    Symbol { name: "audio_unregister", addr: 0 },
    Symbol { name: "", addr: 0 },
    Symbol { name: "", addr: 0 },
    Symbol { name: "", addr: 0 },
]);

pub fn init() {
    {
        let mut syms = SYMBOLS.lock();
        syms[0].addr = crate::drivers::serial::print as *const () as usize as u64;
        syms[1].addr = crate::drivers::serial::putchar as *const () as usize as u64;
        syms[2].addr = crate::mm::pmm::alloc_frame as *const () as usize as u64;
        syms[3].addr = crate::mm::pmm::free_frame as *const () as usize as u64;
        syms[4].addr = crate::mm::vmm::map_page as *const () as usize as u64;
        syms[5].addr = crate::kernel::task::spawn as *const () as usize as u64;
        syms[6].addr = crate::kernel::task::yield_now as *const () as usize as u64;
        syms[7].addr = crate::drivers::pit::get_ticks as *const () as usize as u64;
        #[cfg(target_arch = "x86_64")]
        {
            syms[8].addr = crate::drivers::pci::enable_bus_mastering as *const () as usize as u64;
        }
        syms[9].addr = crate::kernel::storage::sync as *const () as usize as u64;
        syms[10].addr = driver_pci_find_bar0 as *const () as usize as u64;
        syms[11].addr = driver_mmio_map_range as *const () as usize as u64;
        syms[12].addr = driver_dma_alloc_coherent as *const () as usize as u64;
        syms[13].addr = driver_dma_free_coherent as *const () as usize as u64;
        syms[14].addr = driver_log_str as *const () as usize as u64;
        syms[15].addr = memcpy as *const () as usize as u64;
        syms[16].addr = memset as *const () as usize as u64;
        syms[17].addr = memmove as *const () as usize as u64;
        syms[18].addr = driver_port_read_u8 as *const () as usize as u64;
        syms[19].addr = driver_port_read_u16 as *const () as usize as u64;
        syms[20].addr = driver_port_read_u32 as *const () as usize as u64;
        syms[21].addr = driver_port_write_u8 as *const () as usize as u64;
        syms[22].addr = driver_port_write_u16 as *const () as usize as u64;
        syms[23].addr = driver_port_write_u32 as *const () as usize as u64;
        #[cfg(target_arch = "x86_64")]
        {
            syms[24].addr = crate::kernel::sys_services::svc_register as *const () as usize as u64;
            syms[25].addr = crate::kernel::sys_services::svc_lookup as *const () as usize as u64;
            syms[26].addr = crate::kernel::sys_services::svc_unregister as *const () as usize as u64;
            syms[27].addr = crate::kernel::sys_services::svc_set_voidgate_ready as *const () as usize as u64;
            syms[28].addr = crate::kernel::sys_services::svc_lock_acquire as *const () as usize as u64;
            syms[29].addr = crate::kernel::sys_services::svc_lock_release as *const () as usize as u64;
            syms[30].addr = crate::kernel::sys_services::vg_vfs_read as *const () as usize as u64;
            syms[31].addr = crate::kernel::sys_services::vg_vfs_write as *const () as usize as u64;
            syms[32].addr = crate::kernel::sys_services::vg_vfs_file_size as *const () as usize as u64;
            syms[33].addr = crate::kernel::sys_services::vg_audit_record as *const () as usize as u64;
            syms[34].addr = crate::kernel::sys_services::vg_event_emit as *const () as usize as u64;
            syms[35].addr = crate::kernel::sys_services::vg_current_identity as *const () as usize as u64;
            syms[36].addr = crate::kernel::sys_services::vg_sha256 as *const () as usize as u64;
            syms[37].addr = crate::kernel::sys_services::vg_crc32 as *const () as usize as u64;
            syms[38].addr = crate::kernel::sys_services::vg_verify_control_file as *const () as usize as u64;
            syms[39].addr = crate::kernel::sys_services::vg_ebpf_load as *const () as usize as u64;
            syms[40].addr = crate::kernel::sys_services::vg_ebpf_run as *const () as usize as u64;
            syms[41].addr = crate::kernel::sys_services::vg_ebpf_unload as *const () as usize as u64;
            syms[42].addr = crate::kernel::sys_services::vg_alloc as *const () as usize as u64;
            syms[43].addr = crate::kernel::sys_services::vg_alloc_zeroed as *const () as usize as u64;
            syms[44].addr = crate::kernel::sys_services::vg_dealloc as *const () as usize as u64;
        }
        syms[45].addr = driver_pci_read_config as *const () as usize as u64;
        syms[46].addr = driver_pci_write_config as *const () as usize as u64;
        syms[47].addr = crate::kernel::driver_model::driver_dev_get_loc as *const () as usize as u64;
        syms[48].addr = crate::kernel::driver_model::driver_dev_get_id as *const () as usize as u64;
        syms[49].addr = crate::kernel::driver_model::driver_dev_get_bar as *const () as usize as u64;
        syms[50].addr = crate::kernel::irq::driver_irq_alloc_msi as *const () as usize as u64;
        syms[51].addr = crate::kernel::irq::driver_irq_alloc_msix as *const () as usize as u64;
        syms[52].addr = crate::kernel::irq::driver_irq_register as *const () as usize as u64;
        syms[53].addr = crate::kernel::irq::driver_irq_unregister as *const () as usize as u64;
        syms[54].addr = crate::kernel::irq::driver_irq_ack as *const () as usize as u64;
        syms[55].addr = driver_dma_map as *const () as usize as u64;
        syms[56].addr = driver_dma_unmap as *const () as usize as u64;
        syms[57].addr = crate::drivers::block_dev::driver_blk_register as *const () as usize as u64;
        syms[58].addr = crate::drivers::block_dev::driver_blk_unregister as *const () as usize as u64;
        #[cfg(target_arch = "x86_64")]
        {
            syms[59].addr = crate::kernel::firmware::driver_request_firmware as *const () as usize as u64;
            syms[60].addr = crate::kernel::firmware::driver_release_firmware as *const () as usize as u64;
            syms[61].addr = crate::drivers::audio::driver_audio_register as *const () as usize as u64;
            syms[62].addr = crate::drivers::audio::driver_audio_unregister as *const () as usize as u64;
        }
    }

    crate::drivers::serial::print("KSYM: Kernel Symbol Table Initialized (");
    crate::drivers::serial::print_u64(SYMBOLS.lock().len() as u64);
    crate::drivers::serial::println(" core symbols registered)");
}

pub fn lookup(name: &str) -> Option<u64> {
    let syms = SYMBOLS.lock();
    for sym in syms.iter() {
        if sym.name == name {
            return Some(sym.addr);
        }
    }
    None
}

pub fn list_symbols() {
    crate::drivers::serial::println("Aegis64 Kernel Symbol Table:");
    let syms = SYMBOLS.lock();
    for sym in syms.iter() {
        crate::drivers::serial::print("  0x");
        crate::drivers::serial::print_hex(sym.addr);
        crate::drivers::serial::print("  ");
        crate::drivers::serial::println(sym.name);
    }
}
