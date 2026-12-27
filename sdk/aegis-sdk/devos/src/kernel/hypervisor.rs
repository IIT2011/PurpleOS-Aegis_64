//! Native Hypervisor Subsystem (KVM-style VMX/SVM Probe & VM/vCPU Manager)

use crate::arch::x86_64::cpu::{cpuid, rdmsr};
use crate::sync::Spinlock;

pub const MAX_VMS: usize = 4;
pub const MAX_VM_MEM_SLOTS: usize = 8;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum VirtBackend {
    None,
    IntelVmx,
    AmdSvm,
}

#[derive(Copy, Clone)]
pub struct VirtCaps {
    pub backend: VirtBackend,
    pub bios_enabled: bool,
    pub vmx_revision_id: u32,
}

#[derive(Copy, Clone)]
pub struct GuestMemSlot {
    pub active: bool,
    pub guest_phys: u64,
    pub host_phys: u64,
    pub size: u64,
}

impl GuestMemSlot {
    const EMPTY: Self = Self {
        active: false,
        guest_phys: 0,
        host_phys: 0,
        size: 0,
    };
}

#[derive(Copy, Clone)]
pub struct VmInstance {
    pub active: bool,
    pub id: u32,
    pub vcpu_count: u8,
    pub vmxon_phys: usize,
    pub vmcs_phys: usize,
    pub mem_slots: [GuestMemSlot; MAX_VM_MEM_SLOTS],
    pub passthrough_bdf: Option<(u8, u8, u8)>,
}

impl VmInstance {
    const EMPTY: Self = Self {
        active: false,
        id: 0,
        vcpu_count: 0,
        vmxon_phys: 0,
        vmcs_phys: 0,
        mem_slots: [GuestMemSlot::EMPTY; MAX_VM_MEM_SLOTS],
        passthrough_bdf: None,
    };
}

static VMS: Spinlock<[VmInstance; MAX_VMS]> = Spinlock::new([VmInstance::EMPTY; MAX_VMS]);

pub fn probe_capabilities() -> VirtCaps {
    let f1 = cpuid(1, 0);
    if (f1.ecx & (1 << 5)) != 0 {
        let feat_ctrl = rdmsr(0x3A);
        let bios_enabled = (feat_ctrl & 1) == 0 || (feat_ctrl & (1 << 2)) != 0;
        let vmx_basic = rdmsr(0x480);
        return VirtCaps {
            backend: VirtBackend::IntelVmx,
            bios_enabled,
            vmx_revision_id: (vmx_basic & 0x7FFF_FFFF) as u32,
        };
    }
    let ext = cpuid(0x8000_0001, 0);
    if (ext.ecx & (1 << 2)) != 0 {
        return VirtCaps {
            backend: VirtBackend::AmdSvm,
            bios_enabled: true,
            vmx_revision_id: 0,
        };
    }
    VirtCaps {
        backend: VirtBackend::None,
        bios_enabled: false,
        vmx_revision_id: 0,
    }
}

pub fn vm_create() -> Result<usize, &'static str> {
    let caps = probe_capabilities();
    if caps.backend == VirtBackend::None || !caps.bios_enabled {
        return Err("Hardware virtualization (VMX/SVM) unavailable or disabled in firmware");
    }
    let mut vms = VMS.lock();
    let idx = vms
        .iter()
        .position(|v| !v.active)
        .ok_or("Maximum VM count reached")?;
    let vmxon = crate::mm::pmm::alloc_frame().ok_or("Out of memory for VMXON")?;
    let vmcs = match crate::mm::pmm::alloc_frame() {
        Some(f) => f,
        None => {
            let _ = crate::mm::pmm::free_frame(vmxon);
            return Err("Out of memory for VMCS");
        }
    };
    unsafe {
        core::ptr::write_bytes(vmxon as *mut u8, 0, 4096);
        core::ptr::write_bytes(vmcs as *mut u8, 0, 4096);
        *(vmxon as *mut u32) = caps.vmx_revision_id;
        *(vmcs as *mut u32) = caps.vmx_revision_id;
    }
    vms[idx] = VmInstance::EMPTY;
    vms[idx].active = true;
    vms[idx].id = (idx + 1) as u32;
    vms[idx].vmxon_phys = vmxon;
    vms[idx].vmcs_phys = vmcs;
    Ok(idx)
}

pub fn vm_map_memory(vm_id: usize, guest_phys: u64, pages: usize) -> Result<u64, &'static str> {
    if pages == 0 || pages > 1024 {
        return Err("Invalid guest memory page count");
    }
    let mut vms = VMS.lock();
    if vm_id >= MAX_VMS || !vms[vm_id].active {
        return Err("Invalid VM ID");
    }
    let slot = vms[vm_id]
        .mem_slots
        .iter()
        .position(|s| !s.active)
        .ok_or("VM memory slot table full")?;
    let host_phys = crate::mm::pmm::alloc_frames(pages).ok_or("Out of memory for guest RAM")?;
    unsafe {
        core::ptr::write_bytes(host_phys as *mut u8, 0, pages * 4096);
    }
    vms[vm_id].mem_slots[slot] = GuestMemSlot {
        active: true,
        guest_phys,
        host_phys: host_phys as u64,
        size: (pages * 4096) as u64,
    };
    Ok(host_phys as u64)
}

pub fn vm_attach_passthrough(vm_id: usize, bus: u8, slot: u8, func: u8) -> Result<(), &'static str> {
    crate::drivers::iommu::assign_device_domain(bus, slot, func, (vm_id + 1) as u16)?;
    let mut vms = VMS.lock();
    if vm_id >= MAX_VMS || !vms[vm_id].active {
        return Err("Invalid VM ID");
    }
    vms[vm_id].passthrough_bdf = Some((bus, slot, func));
    Ok(())
}

pub fn vm_destroy(vm_id: usize) -> Result<(), &'static str> {
    let mut vms = VMS.lock();
    if vm_id >= MAX_VMS || !vms[vm_id].active {
        return Err("Invalid VM ID");
    }
    let vm = vms[vm_id];
    vms[vm_id] = VmInstance::EMPTY;
    drop(vms);
    for s in vm.mem_slots.iter() {
        if s.active && s.host_phys != 0 {
            let _ = crate::mm::pmm::free_frames(s.host_phys as usize, (s.size / 4096) as usize);
        }
    }
    if vm.vmcs_phys != 0 {
        let _ = crate::mm::pmm::free_frame(vm.vmcs_phys);
    }
    if vm.vmxon_phys != 0 {
        let _ = crate::mm::pmm::free_frame(vm.vmxon_phys);
    }
    Ok(())
}

// ---- Real Intel VT-x (VMX) Hardware Primitives & EPT Root Builder ----

pub const MSR_IA32_VMX_CR0_FIXED0: u32 = 0x486;
pub const MSR_IA32_VMX_CR0_FIXED1: u32 = 0x487;
pub const MSR_IA32_VMX_CR4_FIXED0: u32 = 0x488;
pub const MSR_IA32_VMX_CR4_FIXED1: u32 = 0x489;

/// Apply Intel VT-x mandatory CR0/CR4 fixed bits and set CR4.VMXE (bit 13).
pub unsafe fn vmx_prepare_cpu() {
    use crate::arch::x86_64::cpu::{read_cr0, read_cr4, write_cr0, write_cr4};
    let cr0 = (read_cr0() | rdmsr(MSR_IA32_VMX_CR0_FIXED0)) & rdmsr(MSR_IA32_VMX_CR0_FIXED1);
    write_cr0(cr0);
    let cr4 = ((read_cr4() | (1 << 13)) | rdmsr(MSR_IA32_VMX_CR4_FIXED0)) & rdmsr(MSR_IA32_VMX_CR4_FIXED1);
    write_cr4(cr4);
}

/// Execute hardware `VMXON` on a 4 KiB-aligned, revision-stamped VMXON region.
pub unsafe fn vmxon_hw(vmxon_phys: u64) -> Result<(), &'static str> {
    let mut cf: u8;
    core::arch::asm!(
        "vmxon [{addr}]",
        "setc {cf}",
        addr = in(reg) &vmxon_phys,
        cf = out(reg_byte) cf,
        options(nostack)
    );
    if cf != 0 { Err("VMXON failed (CF=1)") } else { Ok(()) }
}

/// Execute hardware `VMXOFF` to exit VMX root operation.
pub unsafe fn vmxoff_hw() {
    core::arch::asm!("vmxoff", options(nostack));
}

/// Execute hardware `VMCLEAR` on a 4 KiB-aligned VMCS physical address.
pub unsafe fn vmclear_hw(vmcs_phys: u64) -> Result<(), &'static str> {
    let mut err: u8;
    core::arch::asm!(
        "vmclear [{addr}]",
        "setbe {err}",
        addr = in(reg) &vmcs_phys,
        err = out(reg_byte) err,
        options(nostack)
    );
    if err != 0 { Err("VMCLEAR failed") } else { Ok(()) }
}

/// Execute hardware `VMPTRLD` to make a VMCS active on the current CPU.
pub unsafe fn vmptrld_hw(vmcs_phys: u64) -> Result<(), &'static str> {
    let mut err: u8;
    core::arch::asm!(
        "vmptrld [{addr}]",
        "setbe {err}",
        addr = in(reg) &vmcs_phys,
        err = out(reg_byte) err,
        options(nostack)
    );
    if err != 0 { Err("VMPTRLD failed") } else { Ok(()) }
}

/// Execute hardware `VMREAD` for a VMCS field encoding.
pub unsafe fn vmread_hw(field: u64) -> Result<u64, &'static str> {
    let val: u64;
    let err: u8;
    core::arch::asm!(
        "vmread {val}, {field}",
        "setbe {err}",
        val = out(reg) val,
        field = in(reg) field,
        err = out(reg_byte) err,
        options(nostack)
    );
    if err != 0 { Err("VMREAD failed") } else { Ok(val) }
}

/// Execute hardware `VMWRITE` for a VMCS field encoding.
pub unsafe fn vmwrite_hw(field: u64, value: u64) -> Result<(), &'static str> {
    let err: u8;
    core::arch::asm!(
        "vmwrite {field}, {val}",
        "setbe {err}",
        field = in(reg) field,
        val = in(reg) value,
        err = out(reg_byte) err,
        options(nostack)
    );
    if err != 0 { Err("VMWRITE failed") } else { Ok(()) }
}

/// Extended Page Tables (EPT) root context for hardware-isolated guest physical memory.
#[derive(Copy, Clone, Default)]
pub struct EptContext {
    pub pml4_phys: u64,
    /// Formatted EPTP value (WB memory type = 6, 4-level walk = 3 << 3).
    pub eptp: u64,
}

impl EptContext {
    pub fn create() -> Result<Self, &'static str> {
        let frame = crate::mm::pmm::alloc_frame().ok_or("Out of memory for EPT PML4")?;
        unsafe { core::ptr::write_bytes(frame as *mut u8, 0, 4096) };
        let phys = frame as u64;
        // EPTP: bits 2:0 = 6 (Write-Back), bits 5:3 = 3 (4-level EPT walk)
        let eptp = (phys & !0xFFF) | (3 << 3) | 6;
        Ok(Self { pml4_phys: phys, eptp })
    }
}
