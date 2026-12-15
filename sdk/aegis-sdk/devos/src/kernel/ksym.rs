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

/// Driver ABI v2: release a coherent DMA allocation.
pub extern "C" fn driver_dma_free_coherent(ptr: *mut u8, size: u64) {
    unsafe { crate::drivers::dma::free_coherent(ptr, size as usize) }
}

/// Driver ABI v2: x86 port I/O (for PIO NICs such as RTL8139).
pub extern "C" fn driver_port_read_u8(port: u16) -> u8 {
    unsafe { crate::arch::x86_64::io::inb(port) }
}

pub extern "C" fn driver_port_read_u16(port: u16) -> u16 {
    unsafe { crate::arch::x86_64::io::inw(port) }
}

pub extern "C" fn driver_port_read_u32(port: u16) -> u32 {
    unsafe { crate::arch::x86_64::io::inl(port) }
}

pub extern "C" fn driver_port_write_u8(port: u16, value: u8) {
    unsafe { crate::arch::x86_64::io::outb(port, value) }
}

pub extern "C" fn driver_port_write_u16(port: u16, value: u16) {
    unsafe { crate::arch::x86_64::io::outw(port, value) }
}

pub extern "C" fn driver_port_write_u32(port: u16, value: u32) {
    unsafe { crate::arch::x86_64::io::outl(port, value) }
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

static SYMBOLS: Spinlock<[Symbol; 24]> = Spinlock::new([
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
        name: "purplefs_sync",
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
        syms[8].addr = crate::drivers::pci::enable_bus_mastering as *const () as usize as u64;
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
