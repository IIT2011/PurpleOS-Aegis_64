//! Virtio-GPU protocol definitions and queue mechanics.
//!
//! This module implements the device-independent parts of the Virtio-GPU
//! specification: control command layouts, split-virtqueue descriptor
//! management, PCI capability parsing and feature negotiation.  It does not
//! pretend that a 2D scanout device is a 3D engine; Virgl is a separate
//! negotiated feature and is only reported when the device exposes it.

pub const PCI_VENDOR_VIRTIO: u16 = 0x1af4;
pub const PCI_DEVICE_VIRTIO_GPU: u16 = 0x1050;
pub const PCI_DEVICE_VIRTIO_GPU_LEGACY: u16 = 0x1010;

/// Feature bit 0.  Additional bits are version-dependent and must be checked
/// against the negotiated device feature word rather than assumed.
pub const VIRTIO_GPU_F_VIRGL: u32 = 0;
/// `VIRTIO_GPU_F_CONTEXT_INIT` (feature bit 4): `CTX_CREATE.context_init`
/// carries a capset id.
pub const VIRTIO_GPU_F_CONTEXT_INIT: u32 = 4;
pub const VIRTIO_F_VERSION_1: u32 = 32;

pub const CONTROL_QUEUE: u16 = 0;
pub const CURSOR_QUEUE: u16 = 1;
pub const QUEUE_SIZE_MAX: u16 = 256;

pub mod cmd {
    pub const GET_DISPLAY_INFO: u32 = 0x0100;
    pub const RESOURCE_CREATE_2D: u32 = 0x0101;
    pub const RESOURCE_UNREF: u32 = 0x0102;
    pub const SET_SCANOUT: u32 = 0x0103;
    pub const RESOURCE_FLUSH: u32 = 0x0104;
    pub const TRANSFER_TO_HOST_2D: u32 = 0x0105;
    pub const RESOURCE_ATTACH_BACKING: u32 = 0x0106;
    pub const RESOURCE_DETACH_BACKING: u32 = 0x0107;
    pub const GET_CAPSET_INFO: u32 = 0x0108;
    pub const GET_CAPSET: u32 = 0x0109;
    pub const GET_EDID: u32 = 0x010a;
    // 3D commands (Linux UAPI `enum virtio_gpu_ctrl_type`).
    pub const CTX_CREATE: u32 = 0x0200;
    pub const CTX_DESTROY: u32 = 0x0201;
    pub const CTX_ATTACH_RESOURCE: u32 = 0x0202;
    pub const CTX_DETACH_RESOURCE: u32 = 0x0203;
    pub const RESOURCE_CREATE_3D: u32 = 0x0204;
    pub const TRANSFER_TO_HOST_3D: u32 = 0x0205;
    pub const TRANSFER_FROM_HOST_3D: u32 = 0x0206;
    pub const SUBMIT_3D: u32 = 0x0207;
}

pub mod resp {
    pub const OK_NODATA: u32 = 0x1100;
    pub const OK_DISPLAY_INFO: u32 = 0x1101;
    pub const OK_CAPSET_INFO: u32 = 0x1102;
    pub const OK_CAPSET: u32 = 0x1103;
    pub const OK_EDID: u32 = 0x1104;
    pub const OK_RESOURCE_UUID: u32 = 0x1105;
    pub const OK_MAP_INFO: u32 = 0x1106;
    pub const ERR_UNSPEC: u32 = 0x1200;
    pub const ERR_OUT_OF_MEMORY: u32 = 0x1201;
    pub const ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
    pub const ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
    pub const ERR_INVALID_CONTEXT_ID: u32 = 0x1204;
    pub const ERR_INVALID_PARAMETER: u32 = 0x1205;
}

/// 3D context capsets (`VIRTIO_GPU_CAPSET_*`).
pub mod capset {
    pub const VIRGL: u32 = 1;
    pub const VIRGL2: u32 = 2;
    pub const GFXSTREAM_VULKAN: u32 = 3;
    pub const VENUS: u32 = 4;
    pub const CROSS_DOMAIN: u32 = 5;
    pub const DRM: u32 = 6;
}

pub mod format {
    /// 32-bit BGRA with alpha, as defined for RESOURCE_CREATE_2D.
    pub const B8G8R8A8_UNORM: u32 = 1;
    /// 32-bit BGRX without meaningful alpha.
    pub const B8G8R8X8_UNORM: u32 = 2;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ControlHeader {
    pub type_: u32,
    pub flags: u32,
    pub fence: u64,
    pub ctx_id: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct MemEntry {
    pub addr: u64,
    pub length: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ResourceCreate2d {
    pub hdr: ControlHeader,
    pub resource_id: u32,
    pub format: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ResourceAttachBacking {
    pub hdr: ControlHeader,
    pub resource_id: u32,
    pub nr_entries: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct SetScanout {
    pub hdr: ControlHeader,
    pub r: Rect,
    pub scanout_id: u32,
    pub resource_id: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct TransferToHost2d {
    pub hdr: ControlHeader,
    pub r: Rect,
    pub offset: u64,
    pub resource_id: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ResourceFlush {
    pub hdr: ControlHeader,
    pub r: Rect,
    pub resource_id: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct DisplayMode {
    pub r: Rect,
    pub enabled: u32,
    pub flags: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RespDisplayInfo {
    pub hdr: ControlHeader,
    pub pmodes: [DisplayMode; 16],
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct GetCapsetInfo {
    pub hdr: ControlHeader,
    pub capset_index: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RespCapsetInfo {
    pub hdr: ControlHeader,
    pub capset_id: u32,
    pub capset_max_version: u32,
    pub capset_max_size: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct GetCapset {
    pub hdr: ControlHeader,
    pub capset_id: u32,
    pub capset_version: u32,
}

/// 3D box used by transfers: origin plus extent.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Box3d {
    pub x: u32,
    pub y: u32,
    pub z: u32,
    pub w: u32,
    pub h: u32,
    pub d: u32,
}

/// `VIRTIO_GPU_CMD_TRANSFER_TO_HOST_3D` / `..._FROM_HOST_3D`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Transfer3d {
    pub hdr: ControlHeader,
    pub box_: Box3d,
    pub offset: u64,
    pub resource_id: u32,
    pub level: u32,
    pub stride: u32,
    pub layer_stride: u32,
}

/// `VIRTIO_GPU_CMD_RESOURCE_CREATE_3D`: a Gallium-style resource.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ResourceCreate3d {
    pub hdr: ControlHeader,
    pub resource_id: u32,
    pub target: u32,
    pub format: u32,
    pub bind: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub array_size: u32,
    pub last_level: u32,
    pub nr_samples: u32,
    pub flags: u32,
    pub padding: u32,
}

/// `VIRTIO_GPU_CMD_CTX_CREATE`.  `context_init` carries the capset id in its
/// low byte when the device negotiated `VIRTIO_GPU_F_CONTEXT_INIT`.
#[derive(Copy, Clone)]
#[repr(C)]
pub struct CtxCreate {
    pub hdr: ControlHeader,
    pub nlen: u32,
    pub context_init: u32,
    pub debug_name: [u8; 64],
}

impl Default for CtxCreate {
    fn default() -> Self {
        Self {
            hdr: ControlHeader::default(),
            nlen: 0,
            context_init: 0,
            debug_name: [0; 64],
        }
    }
}

impl core::fmt::Debug for CtxCreate {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CtxCreate")
            .field("hdr", &self.hdr)
            .field("nlen", &self.nlen)
            .field("context_init", &self.context_init)
            .field("debug_name", &self.nlen)
            .finish()
    }
}

/// `VIRTIO_GPU_CMD_CTX_ATTACH_RESOURCE` / `..._DETACH_RESOURCE`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct CtxResource {
    pub hdr: ControlHeader,
    pub resource_id: u32,
    pub padding: u32,
}

/// `VIRTIO_GPU_CMD_SUBMIT_3D` header.  `size` is the byte length of the
/// Virgl command stream that follows this structure in the request buffer.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Submit3d {
    pub hdr: ControlHeader,
    pub size: u32,
    pub padding: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GpuFeatures(pub u64);

impl GpuFeatures {
    pub const fn virgl(self) -> bool {
        self.0 & (1u64 << VIRTIO_GPU_F_VIRGL) != 0
    }

    /// 3D is only meaningful with Virgl and a 3D context.  A display-only
    /// resource is never classified as 3D acceleration.
    pub const fn supports_3d(self) -> bool {
        self.virgl()
    }

    pub const fn supports_2d(self) -> bool {
        true
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NegotiationError {
    MissingVersion1,
    LegacyTransport,
    NoControlQueue,
    UnknownFeature(u32),
}

/// Intersect wanted features with what the device offered and require the
/// modern Virtio version bit.  Callers must still attempt a 3D context before
/// advertising 3D.
pub fn negotiate(
    device_features: u64,
    wanted: u64,
    control_queue_available: bool,
) -> Result<GpuFeatures, NegotiationError> {
    if device_features & (1u64 << VIRTIO_F_VERSION_1) == 0 {
        return Err(NegotiationError::MissingVersion1);
    }
    if !control_queue_available {
        return Err(NegotiationError::NoControlQueue);
    }
    if wanted & !device_features != 0 {
        return Err(NegotiationError::UnknownFeature(
            (wanted & !device_features).trailing_zeros(),
        ));
    }
    Ok(GpuFeatures(
        (device_features & wanted) | (1u64 << VIRTIO_F_VERSION_1),
    ))
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Descriptor {
    pub addr: u64,
    pub len: u32,
    pub flags: u16,
    pub next: u16,
}

pub const DESC_F_NEXT: u16 = 1;
pub const DESC_F_WRITE: u16 = 2;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct UsedElem {
    pub id: u32,
    pub len: u32,
}

#[derive(Copy, Clone, Debug)]
pub struct SplitQueue {
    desc: [Descriptor; QUEUE_SIZE_MAX as usize],
    avail: [u16; QUEUE_SIZE_MAX as usize],
    used: [UsedElem; QUEUE_SIZE_MAX as usize],
    in_use: [bool; QUEUE_SIZE_MAX as usize],
    chain_head: [bool; QUEUE_SIZE_MAX as usize],
    avail_idx: u16,
    used_idx: u16,
    consumed_idx: u16,
    free_head: u16,
    num_free: u16,
    size: u16,
}

impl SplitQueue {
    /// Build a queue with its descriptor free list already linked.  An
    /// invalid size yields an empty queue that `init` can still configure.
    pub const fn new(size: u16) -> Self {
        let valid = size != 0 && size <= QUEUE_SIZE_MAX && (size & (size - 1)) == 0;
        let mut desc = [Descriptor {
            addr: 0,
            len: 0,
            flags: 0,
            next: 0,
        }; QUEUE_SIZE_MAX as usize];
        let mut index = 0;
        while index < QUEUE_SIZE_MAX as usize {
            desc[index].next = if valid && index < size as usize {
                (index as u16 + 1) % size
            } else {
                0
            };
            index += 1;
        }
        Self {
            desc,
            avail: [0; QUEUE_SIZE_MAX as usize],
            used: [UsedElem { id: 0, len: 0 }; QUEUE_SIZE_MAX as usize],
            in_use: [false; QUEUE_SIZE_MAX as usize],
            chain_head: [false; QUEUE_SIZE_MAX as usize],
            avail_idx: 0,
            used_idx: 0,
            consumed_idx: 0,
            free_head: 0,
            num_free: if valid { size } else { 0 },
            size: if valid { size } else { 0 },
        }
    }

    pub fn init(&mut self, size: u16) -> Result<(), QueueError> {
        if size == 0 || size > QUEUE_SIZE_MAX || !size.is_power_of_two() {
            return Err(QueueError::InvalidSize);
        }
        self.size = size;
        self.num_free = size;
        self.free_head = 0;
        self.avail_idx = 0;
        self.used_idx = 0;
        self.consumed_idx = 0;
        self.in_use = [false; QUEUE_SIZE_MAX as usize];
        self.chain_head = [false; QUEUE_SIZE_MAX as usize];
        for (index, descriptor) in self.desc[..size as usize].iter_mut().enumerate() {
            descriptor.next = (index as u16 + 1) % size;
            descriptor.flags = 0;
            descriptor.addr = 0;
            descriptor.len = 0;
        }
        Ok(())
    }

    pub const fn size(&self) -> u16 {
        self.size
    }

    pub const fn num_free(&self) -> u16 {
        self.num_free
    }

    pub const fn avail_idx(&self) -> u16 {
        self.avail_idx
    }

    pub const fn used_idx(&self) -> u16 {
        self.used_idx
    }

    pub const fn consumed_idx(&self) -> u16 {
        self.consumed_idx
    }

    pub fn descriptor(&self, index: u16) -> Result<Descriptor, QueueError> {
        if index >= self.size {
            return Err(QueueError::InvalidDescriptor);
        }
        Ok(self.desc[index as usize])
    }

    /// Allocate a descriptor chain.  All slices are device-visible addresses
    /// supplied by the caller's DMA mapping; the queue validates lengths and
    /// chain capacity.
    pub fn add_chain(&mut self, buffers: &[(u64, u32, bool)]) -> Result<u16, QueueError> {
        let needed = buffers.len() as u16;
        if needed == 0 {
            return Err(QueueError::EmptyChain);
        }
        if needed > self.num_free {
            return Err(QueueError::Exhausted);
        }
        if buffers.len() > self.size as usize {
            return Err(QueueError::ChainTooLong);
        }
        if buffers.iter().any(|(_, len, _)| *len == 0) {
            return Err(QueueError::ZeroLength);
        }
        let head = self.free_head;
        let mut index = head;
        for (position, (addr, len, writable)) in buffers.iter().enumerate() {
            let descriptor = &mut self.desc[index as usize];
            descriptor.addr = *addr;
            descriptor.len = *len;
            descriptor.flags = if position + 1 == buffers.len() {
                if *writable {
                    DESC_F_WRITE
                } else {
                    0
                }
            } else {
                DESC_F_NEXT
            };
            self.in_use[index as usize] = true;
            if position == 0 {
                self.chain_head[index as usize] = true;
            }
            let next = descriptor.next;
            if position + 1 == buffers.len() {
                self.free_head = next;
            } else {
                index = next;
            }
            self.num_free -= 1;
        }
        let avail_slot = (self.avail_idx % self.size) as usize;
        self.avail[avail_slot] = head;
        self.avail_idx = self.avail_idx.wrapping_add(1);
        Ok(head)
    }

    /// Consume one device-used element.  The descriptor chain is returned to
    /// the free list only after the device has published it, and only if the
    /// reported id still names an allocated chain head.
    pub fn pop_used(&mut self) -> Result<(u32, u32), QueueError> {
        if self.size == 0 || self.consumed_idx == self.used_idx {
            return Err(QueueError::NotReady);
        }
        let slot = (self.consumed_idx % self.size) as usize;
        let element = self.used[slot];
        if element.id >= self.size as u32 {
            return Err(QueueError::InvalidDescriptor);
        }
        let head = element.id as u16;
        if !self.in_use[head as usize] || !self.chain_head[head as usize] {
            return Err(QueueError::InvalidDescriptor);
        }
        // Validate the whole chain before mutating anything, so a corrupt
        // device report cannot partially free a chain.
        let mut index = head;
        let mut steps = 0u16;
        loop {
            if !self.in_use[index as usize] || steps >= self.size {
                return Err(QueueError::InvalidDescriptor);
            }
            steps += 1;
            if self.desc[index as usize].flags & DESC_F_NEXT == 0 {
                break;
            }
            index = self.desc[index as usize].next;
            if index >= self.size {
                return Err(QueueError::InvalidDescriptor);
            }
        }
        self.consumed_idx = self.consumed_idx.wrapping_add(1);
        // Reclaim the whole chain.
        let mut index = head;
        loop {
            let next = self.desc[index as usize].next;
            let has_next = self.desc[index as usize].flags & DESC_F_NEXT != 0;
            self.in_use[index as usize] = false;
            self.desc[index as usize].flags = 0;
            self.desc[index as usize].addr = 0;
            self.desc[index as usize].len = 0;
            self.desc[index as usize].next = self.free_head;
            self.free_head = index;
            self.num_free += 1;
            if !has_next {
                break;
            }
            index = next;
        }
        self.chain_head[head as usize] = false;
        Ok((element.id, element.len))
    }

    /// Device-side completion hook used by the transport when the used ring
    /// was updated in DMA memory.  It records the element in this model, but
    /// only for a chain head that is allocated and not already completed.
    pub fn complete_used(&mut self, id: u32, len: u32) -> Result<(), QueueError> {
        if id >= self.size as u32 || self.size == 0 {
            return Err(QueueError::InvalidDescriptor);
        }
        if !self.in_use[id as usize] || !self.chain_head[id as usize] {
            return Err(QueueError::InvalidDescriptor);
        }
        if self.used_idx.wrapping_sub(self.consumed_idx) >= self.size {
            return Err(QueueError::NotReady);
        }
        let outstanding = self.used_idx.wrapping_sub(self.consumed_idx);
        for step in 0..outstanding {
            let slot = (self.consumed_idx.wrapping_add(step) % self.size) as usize;
            if self.used[slot].id == id {
                return Err(QueueError::InvalidDescriptor);
            }
        }
        let slot = (self.used_idx % self.size) as usize;
        self.used[slot] = UsedElem { id, len };
        self.used_idx = self.used_idx.wrapping_add(1);
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QueueError {
    InvalidSize,
    InvalidDescriptor,
    EmptyChain,
    Exhausted,
    ChainTooLong,
    ZeroLength,
    NotReady,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct VirtioPciCap {
    pub cap_vndr: u8,
    pub cap_next: u8,
    pub cap_len: u8,
    pub cfg_type: u8,
    pub bar: u8,
    pub id: u8,
    pub padding: [u8; 2],
    pub offset: u32,
    pub length: u32,
}

impl VirtioPciCap {
    pub const SIZE: usize = 16;

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < Self::SIZE || bytes[0] != 0x09 {
            return None;
        }
        Some(Self {
            cap_vndr: bytes[0],
            cap_next: bytes[1],
            cap_len: bytes[2],
            cfg_type: bytes[3],
            bar: bytes[4],
            id: bytes[5],
            padding: [bytes[6], bytes[7]],
            offset: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            length: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
        })
    }

    pub const fn is_valid(&self) -> bool {
        self.cap_vndr == 0x09 && self.cap_len >= 16 && self.cfg_type >= 1 && self.cfg_type <= 5
    }
}

pub mod pci_cfg_type {
    pub const COMMON: u8 = 1;
    pub const NOTIFY: u8 = 2;
    pub const ISR: u8 = 3;
    pub const DEVICE: u8 = 4;
    pub const PCI: u8 = 5;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct VirtioPciLayout {
    pub common: Option<VirtioPciCap>,
    pub notify: Option<VirtioPciCap>,
    pub isr: Option<VirtioPciCap>,
    pub device: Option<VirtioPciCap>,
    pub notify_off_multiplier: u32,
}

impl VirtioPciLayout {
    pub fn complete(&self) -> bool {
        self.common.is_some() && self.notify.is_some() && self.device.is_some()
    }
}

/// Walk the vendor-specific capability list from an already-read PCI config
/// space image (at least 256 bytes).
pub fn parse_pci_capabilities(config: &[u8]) -> VirtioPciLayout {
    let mut layout = VirtioPciLayout::default();
    if config.len() < 64 {
        return layout;
    }
    let mut pointer = config[0x34] as usize;
    let mut visited = [false; 256];
    let mut guard = 0;
    while pointer != 0 && pointer + 2 < config.len() && !visited[pointer] && guard < 48 {
        visited[pointer] = true;
        guard += 1;
        let cap_id = config[pointer];
        let next = config[pointer + 1] as usize;
        if cap_id == 0x09 {
            if let Some(cap) = VirtioPciCap::parse(&config[pointer..]) {
                match cap.cfg_type {
                    pci_cfg_type::COMMON => layout.common = Some(cap),
                    pci_cfg_type::NOTIFY => {
                        layout.notify = Some(cap);
                        if pointer + 20 <= config.len() {
                            layout.notify_off_multiplier = u32::from_le_bytes([
                                config[pointer + 16],
                                config[pointer + 17],
                                config[pointer + 18],
                                config[pointer + 19],
                            ]);
                        }
                    }
                    pci_cfg_type::ISR => layout.isr = Some(cap),
                    pci_cfg_type::DEVICE => layout.device = Some(cap),
                    _ => {}
                }
            }
        }
        if next == 0 {
            break;
        }
        pointer = next;
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::size_of;

    #[test]
    fn control_structures_match_the_specification() {
        assert_eq!(size_of::<ControlHeader>(), 24);
        assert_eq!(size_of::<Rect>(), 16);
        assert_eq!(size_of::<MemEntry>(), 16);
        assert_eq!(size_of::<ResourceCreate2d>(), 40);
        assert_eq!(size_of::<ResourceAttachBacking>(), 32);
        assert_eq!(size_of::<SetScanout>(), 48);
        assert_eq!(size_of::<TransferToHost2d>(), 56);
        assert_eq!(size_of::<ResourceFlush>(), 48);
        assert_eq!(size_of::<RespDisplayInfo>(), 24 + 16 * 24);
        assert_eq!(size_of::<GetCapsetInfo>(), 32);
        assert_eq!(size_of::<RespCapsetInfo>(), 40);
        assert_eq!(size_of::<GetCapset>(), 32);
        assert_eq!(size_of::<Box3d>(), 24);
        assert_eq!(size_of::<Transfer3d>(), 72);
        assert_eq!(size_of::<ResourceCreate3d>(), 72);
        assert_eq!(size_of::<CtxCreate>(), 96);
        assert_eq!(size_of::<CtxResource>(), 32);
        assert_eq!(size_of::<Submit3d>(), 32);
    }

    #[test]
    fn three_d_command_numbers_follow_the_linux_uapi() {
        // These were once mis-numbered; the UAPI order is authoritative.
        assert_eq!(cmd::CTX_CREATE, 0x0200);
        assert_eq!(cmd::CTX_DESTROY, 0x0201);
        assert_eq!(cmd::CTX_ATTACH_RESOURCE, 0x0202);
        assert_eq!(cmd::CTX_DETACH_RESOURCE, 0x0203);
        assert_eq!(cmd::RESOURCE_CREATE_3D, 0x0204);
        assert_eq!(cmd::TRANSFER_TO_HOST_3D, 0x0205);
        assert_eq!(cmd::TRANSFER_FROM_HOST_3D, 0x0206);
        assert_eq!(cmd::SUBMIT_3D, 0x0207);
    }

    #[test]
    fn response_types_are_distinct_from_commands() {
        assert_ne!(cmd::GET_DISPLAY_INFO, resp::OK_DISPLAY_INFO);
    }

    #[test]
    fn feature_negotiation_requires_version_1() {
        assert_eq!(
            negotiate(0, 0, true),
            Err(NegotiationError::MissingVersion1)
        );
        let features = negotiate(1u64 << VIRTIO_F_VERSION_1, 0, true).unwrap();
        assert!(!features.virgl());
        assert!(!features.supports_3d());
        assert!(features.supports_2d());
    }

    #[test]
    fn virgl_is_never_inferred_from_2d() {
        let device = (1u64 << VIRTIO_F_VERSION_1) | (1u64 << VIRTIO_GPU_F_VIRGL);
        let without = negotiate(device, 0, true).unwrap();
        assert!(!without.supports_3d());
        let with = negotiate(device, 1u64 << VIRTIO_GPU_F_VIRGL, true).unwrap();
        assert!(with.supports_3d());
    }

    #[test]
    fn unrequested_features_are_not_negotiated() {
        assert_eq!(
            negotiate(1u64 << VIRTIO_F_VERSION_1, 1, true),
            Err(NegotiationError::UnknownFeature(0))
        );
        assert_eq!(
            negotiate(1u64 << VIRTIO_F_VERSION_1, 0, false),
            Err(NegotiationError::NoControlQueue)
        );
    }

    #[test]
    fn virtqueue_chain_allocation_and_reclaim() {
        let mut q = SplitQueue::new(0);
        q.init(8).unwrap();
        let head = q
            .add_chain(&[(0x1000, 32, false), (0x2000, 64, true)])
            .unwrap();
        assert_eq!(head, 0);
        assert_eq!(q.num_free(), 6);
        assert_eq!(q.avail_idx(), 1);
        let d0 = q.descriptor(0).unwrap();
        assert_eq!(d0.flags, DESC_F_NEXT);
        let d1 = q.descriptor(1).unwrap();
        assert_eq!(d1.flags, DESC_F_WRITE);
        assert_eq!(d1.len, 64);
        q.complete_used(head as u32, 64).unwrap();
        let (id, len) = q.pop_used().unwrap();
        assert_eq!((id, len), (0, 64));
        assert_eq!(q.num_free(), 8);
    }

    #[test]
    fn virtqueue_wraps_and_rejects_overcommit() {
        let mut q = SplitQueue::new(0);
        q.init(4).unwrap();
        for _ in 0..16 {
            let h = q.add_chain(&[(0x1000, 8, false)]).unwrap();
            q.complete_used(h as u32, 8).unwrap();
            q.pop_used().unwrap();
        }
        assert!(q.avail_idx() > 4);
        assert_eq!(q.add_chain(&[]), Err(QueueError::EmptyChain));
        assert_eq!(q.add_chain(&[(0, 0, false)]), Err(QueueError::ZeroLength));
        let mut q2 = SplitQueue::new(0);
        q2.init(2).unwrap();
        q2.add_chain(&[(0x1000, 8, false), (0x2000, 8, false)])
            .unwrap();
        assert_eq!(
            q2.add_chain(&[(0x3000, 8, false)]),
            Err(QueueError::Exhausted)
        );
    }

    #[test]
    fn invalid_queue_size_is_rejected() {
        let mut q = SplitQueue::new(0);
        assert_eq!(q.init(0), Err(QueueError::InvalidSize));
        assert_eq!(q.init(3), Err(QueueError::InvalidSize));
        assert_eq!(q.init(512), Err(QueueError::InvalidSize));
    }

    #[test]
    fn pci_capabilities_are_parsed_without_guessing_bars() {
        let mut config = [0u8; 256];
        config[0x34] = 0x40;
        // Common capability at 0x40.
        config[0x40] = 0x09;
        config[0x41] = 0x50;
        config[0x42] = 16;
        config[0x43] = pci_cfg_type::COMMON;
        config[0x44] = 4;
        config[0x45] = 0;
        config[0x48..0x4c].copy_from_slice(&0x1000u32.to_le_bytes());
        config[0x4c..0x50].copy_from_slice(&0x1000u32.to_le_bytes());
        // Notify capability at 0x50.
        config[0x50] = 0x09;
        config[0x51] = 0x64;
        config[0x52] = 20;
        config[0x53] = pci_cfg_type::NOTIFY;
        config[0x54] = 4;
        config[0x58..0x5c].copy_from_slice(&0x2000u32.to_le_bytes());
        config[0x5c..0x60].copy_from_slice(&0x1000u32.to_le_bytes());
        config[0x60..0x64].copy_from_slice(&4u32.to_le_bytes());
        // Device capability at 0x64.
        config[0x64] = 0x09;
        config[0x65] = 0;
        config[0x66] = 16;
        config[0x67] = pci_cfg_type::DEVICE;
        let layout = parse_pci_capabilities(&config);
        assert!(layout.complete());
        assert_eq!(layout.common.unwrap().bar, 4);
        assert_eq!(layout.notify.unwrap().offset, 0x2000);
        assert_eq!(layout.notify_off_multiplier, 4);
    }

    #[test]
    fn capability_chain_may_point_backwards() {
        let mut config = [0u8; 256];
        config[0x34] = 0x60;
        // First capability (MSI-X-like) points backwards to a Virtio cap.
        config[0x60] = 0x11;
        config[0x61] = 0x40;
        config[0x40] = 0x09;
        config[0x41] = 0;
        config[0x42] = 16;
        config[0x43] = pci_cfg_type::COMMON;
        config[0x44] = 4;
        config[0x48..0x4c].copy_from_slice(&0x1000u32.to_le_bytes());
        config[0x4c..0x50].copy_from_slice(&0x1000u32.to_le_bytes());
        let layout = parse_pci_capabilities(&config);
        assert_eq!(layout.common.unwrap().offset, 0x1000);
        assert!(layout.notify.is_none());
    }

    #[test]
    fn malformed_capability_chain_terminates() {
        let mut config = [0u8; 256];
        config[0x34] = 0x40;
        config[0x40] = 0x09;
        config[0x41] = 0x40; // self-loop
        let layout = parse_pci_capabilities(&config);
        assert!(!layout.complete());
    }
}

/* =========================================================================
 * Modern Virtio-PCI transport
 * ========================================================================= */

pub const VIRTIO_PCI_STATUS_ACKNOWLEDGE: u8 = 1;
pub const VIRTIO_PCI_STATUS_DRIVER: u8 = 2;
pub const VIRTIO_PCI_STATUS_DRIVER_OK: u8 = 4;
pub const VIRTIO_PCI_STATUS_FEATURES_OK: u8 = 8;
pub const VIRTIO_PCI_STATUS_NEEDS_RESET: u8 = 64;
pub const VIRTIO_PCI_STATUS_FAILED: u8 = 128;

pub const COMMON_DEVICE_FEATURE_SELECT: u64 = 0x00;
pub const COMMON_DEVICE_FEATURE: u64 = 0x04;
pub const COMMON_DRIVER_FEATURE_SELECT: u64 = 0x08;
pub const COMMON_DRIVER_FEATURE: u64 = 0x0c;
pub const COMMON_MSIX_CONFIG: u64 = 0x10;
pub const COMMON_NUM_QUEUES: u64 = 0x12;
pub const COMMON_DEVICE_STATUS: u64 = 0x14;
pub const COMMON_CONFIG_GENERATION: u64 = 0x15;
pub const COMMON_QUEUE_SELECT: u64 = 0x16;
pub const COMMON_QUEUE_SIZE: u64 = 0x18;
pub const COMMON_QUEUE_MSIX_VECTOR: u64 = 0x1a;
pub const COMMON_QUEUE_ENABLE: u64 = 0x1c;
pub const COMMON_QUEUE_NOTIFY_OFF: u64 = 0x1e;
pub const COMMON_QUEUE_DESC: u64 = 0x20;
pub const COMMON_QUEUE_DRIVER: u64 = 0x28;
pub const COMMON_QUEUE_DEVICE: u64 = 0x30;
pub const COMMON_QUEUE_NOTIFY_DATA: u64 = 0x38;
pub const COMMON_QUEUE_RESET: u64 = 0x3a;

/// Byte/word access to a PCI BAR.  The transport owns offsets; the platform
/// owns the volatile MMIO implementation.
pub trait VirtioMmio {
    fn read8(&mut self, bar: u8, offset: u64) -> u8;
    fn read16(&mut self, bar: u8, offset: u64) -> u16;
    fn read32(&mut self, bar: u8, offset: u64) -> u32;
    fn write8(&mut self, bar: u8, offset: u64, value: u8);
    fn write16(&mut self, bar: u8, offset: u64, value: u16);
    fn write32(&mut self, bar: u8, offset: u64, value: u32);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    MissingCapability,
    DeviceResetTimeout,
    DeviceFailed,
    FeatureNegotiation,
    QueueUnavailable,
    QueueTooLarge,
    QueueInvalid,
    NotReady,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueConfig {
    pub index: u16,
    pub size: u16,
    pub notify_offset: u16,
    pub enabled: bool,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueRequest {
    pub index: u16,
    pub size: u16,
    pub desc_addr: u64,
    pub avail_addr: u64,
    pub used_addr: u64,
}

pub struct VirtioPciModern<M: VirtioMmio> {
    mmio: M,
    layout: VirtioPciLayout,
    device_features: u64,
    negotiated: GpuFeatures,
    queues: [QueueConfig; 2],
    ready: bool,
}

impl<M: VirtioMmio> VirtioPciModern<M> {
    pub fn new(mmio: M, layout: VirtioPciLayout) -> Result<Self, TransportError> {
        if !layout.complete() {
            return Err(TransportError::MissingCapability);
        }
        Ok(Self {
            mmio,
            layout,
            device_features: 0,
            negotiated: GpuFeatures(0),
            queues: [QueueConfig::default(); 2],
            ready: false,
        })
    }

    fn common(&self) -> Result<VirtioPciCap, TransportError> {
        self.layout.common.ok_or(TransportError::MissingCapability)
    }

    fn read8_common(&mut self, offset: u64) -> Result<u8, TransportError> {
        let cap = self.common()?;
        Ok(self.mmio.read8(cap.bar, cap.offset as u64 + offset))
    }

    fn read16_common(&mut self, offset: u64) -> Result<u16, TransportError> {
        let cap = self.common()?;
        Ok(self.mmio.read16(cap.bar, cap.offset as u64 + offset))
    }

    fn read32_common(&mut self, offset: u64) -> Result<u32, TransportError> {
        let cap = self.common()?;
        Ok(self.mmio.read32(cap.bar, cap.offset as u64 + offset))
    }

    fn write8_common(&mut self, offset: u64, value: u8) -> Result<(), TransportError> {
        let cap = self.common()?;
        self.mmio.write8(cap.bar, cap.offset as u64 + offset, value);
        Ok(())
    }

    fn write16_common(&mut self, offset: u64, value: u16) -> Result<(), TransportError> {
        let cap = self.common()?;
        self.mmio
            .write16(cap.bar, cap.offset as u64 + offset, value);
        Ok(())
    }

    fn write32_common(&mut self, offset: u64, value: u32) -> Result<(), TransportError> {
        let cap = self.common()?;
        self.mmio
            .write32(cap.bar, cap.offset as u64 + offset, value);
        Ok(())
    }

    fn write64_common(&mut self, offset: u64, value: u64) -> Result<(), TransportError> {
        self.write32_common(offset, value as u32)?;
        self.write32_common(offset + 4, (value >> 32) as u32)
    }

    pub fn status(&mut self) -> Result<u8, TransportError> {
        self.read8_common(COMMON_DEVICE_STATUS)
    }

    fn write_status(&mut self, status: u8) -> Result<(), TransportError> {
        self.write8_common(COMMON_DEVICE_STATUS, status)
    }

    /// Reset the device and wait, with a bounded poll, for status zero.
    /// Queues and negotiated features are invalidated: the device forgets
    /// them on reset, so the driver must too.
    pub fn reset(&mut self, poll_limit: u32) -> Result<(), TransportError> {
        self.ready = false;
        self.queues = [QueueConfig::default(); 2];
        self.negotiated = GpuFeatures(0);
        self.write_status(0)?;
        for _ in 0..poll_limit {
            if self.status()? == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(TransportError::DeviceResetTimeout)
    }

    pub fn device_features(&mut self) -> Result<u64, TransportError> {
        self.write32_common(COMMON_DEVICE_FEATURE_SELECT, 0)?;
        let low = self.read32_common(COMMON_DEVICE_FEATURE)? as u64;
        self.write32_common(COMMON_DEVICE_FEATURE_SELECT, 1)?;
        let high = self.read32_common(COMMON_DEVICE_FEATURE)? as u64;
        let features = low | (high << 32);
        self.device_features = features;
        Ok(features)
    }

    pub fn num_queues(&mut self) -> Result<u16, TransportError> {
        self.read16_common(COMMON_NUM_QUEUES)
    }

    /// Put the device into the FAILED state while preserving the status bits
    /// already acknowledged, and drop all local state derived from it.
    fn fail(&mut self) {
        let status = self.status().unwrap_or(0) | VIRTIO_PCI_STATUS_FAILED;
        let _ = self.write_status(status);
        self.ready = false;
        self.queues = [QueueConfig::default(); 2];
        self.negotiated = GpuFeatures(0);
    }

    /// Full modern initialization.  The caller supplies DMA-visible queue
    /// addresses; this method never allocates or guesses addresses.
    pub fn initialize(
        &mut self,
        wanted: u64,
        queues: &[QueueRequest],
        poll_limit: u32,
    ) -> Result<GpuFeatures, TransportError> {
        self.reset(poll_limit)?;
        self.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE)?;
        self.write_status(VIRTIO_PCI_STATUS_ACKNOWLEDGE | VIRTIO_PCI_STATUS_DRIVER)?;

        let device_features = self.device_features()?;
        let negotiated = match negotiate(device_features, wanted, true) {
            Ok(features) => features,
            Err(_) => {
                self.fail();
                return Err(TransportError::FeatureNegotiation);
            }
        };
        self.write32_common(COMMON_DRIVER_FEATURE_SELECT, 0)?;
        self.write32_common(COMMON_DRIVER_FEATURE, negotiated.0 as u32)?;
        self.write32_common(COMMON_DRIVER_FEATURE_SELECT, 1)?;
        self.write32_common(COMMON_DRIVER_FEATURE, (negotiated.0 >> 32) as u32)?;

        let status = self.status()? | VIRTIO_PCI_STATUS_FEATURES_OK;
        self.write_status(status)?;
        if self.status()? & VIRTIO_PCI_STATUS_FEATURES_OK == 0 {
            self.fail();
            return Err(TransportError::FeatureNegotiation);
        }

        let available = self.num_queues()?;
        for request in queues {
            if request.index >= available || request.index as usize >= self.queues.len() {
                self.fail();
                return Err(TransportError::QueueUnavailable);
            }
            if let Err(error) = self.configure_queue(*request) {
                self.fail();
                return Err(error);
            }
        }

        let ready_status = self.status()? | VIRTIO_PCI_STATUS_DRIVER_OK;
        self.write_status(ready_status)?;
        let final_status = self.status()?;
        if final_status & (VIRTIO_PCI_STATUS_FAILED | VIRTIO_PCI_STATUS_NEEDS_RESET) != 0 {
            self.ready = false;
            self.queues = [QueueConfig::default(); 2];
            self.negotiated = GpuFeatures(0);
            return Err(TransportError::DeviceFailed);
        }
        self.negotiated = negotiated;
        self.ready = true;
        Ok(negotiated)
    }

    fn configure_queue(&mut self, request: QueueRequest) -> Result<(), TransportError> {
        if request.size == 0 || !request.size.is_power_of_two() {
            return Err(TransportError::QueueInvalid);
        }
        if request.desc_addr == 0 || request.avail_addr == 0 || request.used_addr == 0 {
            return Err(TransportError::QueueInvalid);
        }
        if !request.desc_addr.is_multiple_of(16)
            || !request.avail_addr.is_multiple_of(2)
            || !request.used_addr.is_multiple_of(4)
        {
            return Err(TransportError::QueueInvalid);
        }
        self.write16_common(COMMON_QUEUE_SELECT, request.index)?;
        let maximum = self.read16_common(COMMON_QUEUE_SIZE)?;
        if maximum == 0 {
            return Err(TransportError::QueueUnavailable);
        }
        if request.size > maximum {
            return Err(TransportError::QueueTooLarge);
        }
        self.write16_common(COMMON_QUEUE_SIZE, request.size)?;
        self.write64_common(COMMON_QUEUE_DESC, request.desc_addr)?;
        self.write64_common(COMMON_QUEUE_DRIVER, request.avail_addr)?;
        self.write64_common(COMMON_QUEUE_DEVICE, request.used_addr)?;
        self.write16_common(COMMON_QUEUE_ENABLE, 1)?;
        if self.read16_common(COMMON_QUEUE_ENABLE)? != 1 {
            return Err(TransportError::QueueUnavailable);
        }
        let notify_offset = self.read16_common(COMMON_QUEUE_NOTIFY_OFF)?;
        self.queues[request.index as usize] = QueueConfig {
            index: request.index,
            size: request.size,
            notify_offset,
            enabled: true,
        };
        Ok(())
    }

    pub fn queue(&self, index: u16) -> Option<QueueConfig> {
        self.queues
            .get(index as usize)
            .copied()
            .filter(|q| q.enabled)
    }

    /// Ring the doorbell for a queue.  The value written is the queue index,
    /// and the address is `notify_base + queue_notify_off * multiplier`.
    pub fn notify_queue(&mut self, index: u16) -> Result<(), TransportError> {
        let queue = self.queue(index).ok_or(TransportError::QueueUnavailable)?;
        let notify = self
            .layout
            .notify
            .ok_or(TransportError::MissingCapability)?;
        let offset = notify.offset as u64
            + (queue.notify_offset as u64)
                .checked_mul(self.layout.notify_off_multiplier as u64)
                .ok_or(TransportError::QueueInvalid)?;
        let end = (notify.offset as u64)
            .checked_add(notify.length as u64)
            .ok_or(TransportError::QueueInvalid)?;
        if offset < notify.offset as u64
            || offset
                .checked_add(2)
                .is_none_or(|write_end| write_end > end)
        {
            return Err(TransportError::QueueInvalid);
        }
        self.mmio.write16(notify.bar, offset, index);
        Ok(())
    }

    pub fn read_isr(&mut self) -> Result<u8, TransportError> {
        let isr = self.layout.isr.ok_or(TransportError::MissingCapability)?;
        Ok(self.mmio.read8(isr.bar, isr.offset as u64))
    }

    pub fn read_device_config8(&mut self, offset: u64) -> Result<u8, TransportError> {
        let device = self
            .layout
            .device
            .ok_or(TransportError::MissingCapability)?;
        Ok(self.mmio.read8(device.bar, device.offset as u64 + offset))
    }

    pub fn write_device_config8(&mut self, offset: u64, value: u8) -> Result<(), TransportError> {
        let device = self
            .layout
            .device
            .ok_or(TransportError::MissingCapability)?;
        self.mmio
            .write8(device.bar, device.offset as u64 + offset, value);
        Ok(())
    }

    pub const fn negotiated(&self) -> GpuFeatures {
        self.negotiated
    }

    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn mmio_mut(&mut self) -> &mut M {
        &mut self.mmio
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;

    struct MockMmio {
        bars: [[u8; 4096]; 6],
        device_features: u64,
        queue_max: u16,
    }

    impl MockMmio {
        fn new() -> Self {
            Self {
                bars: [[0; 4096]; 6],
                device_features: (1u64 << VIRTIO_F_VERSION_1) | (1u64 << VIRTIO_GPU_F_VIRGL),
                queue_max: 256,
            }
        }

        fn read_at(&self, bar: u8, offset: u64, len: usize) -> u64 {
            let base = offset as usize;
            let mut value = 0u64;
            for index in 0..len {
                value |= (self.bars[bar as usize][base + index] as u64) << (index * 8);
            }
            value
        }

        fn write_at(&mut self, bar: u8, offset: u64, len: usize, value: u64) {
            let base = offset as usize;
            for index in 0..len {
                self.bars[bar as usize][base + index] = ((value >> (index * 8)) & 0xff) as u8;
            }
        }
    }

    impl VirtioMmio for MockMmio {
        fn read8(&mut self, bar: u8, offset: u64) -> u8 {
            self.read_at(bar, offset, 1) as u8
        }
        fn read16(&mut self, bar: u8, offset: u64) -> u16 {
            if offset == 0x100 + COMMON_QUEUE_SIZE {
                return self.queue_max;
            }
            if offset == 0x100 + COMMON_NUM_QUEUES {
                return 2;
            }
            self.read_at(bar, offset, 2) as u16
        }
        fn read32(&mut self, bar: u8, offset: u64) -> u32 {
            if offset == 0x100 + COMMON_DEVICE_FEATURE {
                let select = self.read_at(bar, 0x100 + COMMON_DEVICE_FEATURE_SELECT, 4);
                return if select == 0 {
                    self.device_features as u32
                } else {
                    (self.device_features >> 32) as u32
                };
            }
            self.read_at(bar, offset, 4) as u32
        }
        fn write8(&mut self, bar: u8, offset: u64, value: u8) {
            self.write_at(bar, offset, 1, value as u64);
        }
        fn write16(&mut self, bar: u8, offset: u64, value: u16) {
            self.write_at(bar, offset, 2, value as u64);
        }
        fn write32(&mut self, bar: u8, offset: u64, value: u32) {
            self.write_at(bar, offset, 4, value as u64);
        }
    }

    fn layout() -> VirtioPciLayout {
        VirtioPciLayout {
            common: Some(VirtioPciCap {
                cap_vndr: 0x09,
                cap_next: 0,
                cap_len: 16,
                cfg_type: pci_cfg_type::COMMON,
                bar: 1,
                id: 0,
                padding: [0; 2],
                offset: 0x100,
                length: 0x40,
            }),
            notify: Some(VirtioPciCap {
                cap_vndr: 0x09,
                cap_next: 0,
                cap_len: 20,
                cfg_type: pci_cfg_type::NOTIFY,
                bar: 1,
                id: 0,
                padding: [0; 2],
                offset: 0x200,
                length: 0x100,
            }),
            isr: Some(VirtioPciCap {
                cap_vndr: 0x09,
                cap_next: 0,
                cap_len: 16,
                cfg_type: pci_cfg_type::ISR,
                bar: 1,
                id: 0,
                padding: [0; 2],
                offset: 0x300,
                length: 1,
            }),
            device: Some(VirtioPciCap {
                cap_vndr: 0x09,
                cap_next: 0,
                cap_len: 16,
                cfg_type: pci_cfg_type::DEVICE,
                bar: 2,
                id: 0,
                padding: [0; 2],
                offset: 0x400,
                length: 0x100,
            }),
            notify_off_multiplier: 4,
        }
    }

    fn transport() -> VirtioPciModern<MockMmio> {
        let mut t = VirtioPciModern::new(MockMmio::new(), layout()).unwrap();
        // Pretend reset already completed in the mock.
        t.reset(4).unwrap();
        t
    }

    #[test]
    fn initialization_performs_the_status_handshake() {
        let mut t = transport();
        let features = t
            .initialize(
                1u64 << VIRTIO_GPU_F_VIRGL,
                &[QueueRequest {
                    index: 0,
                    size: 64,
                    desc_addr: 0x1000,
                    avail_addr: 0x2000,
                    used_addr: 0x3000,
                }],
                4,
            )
            .unwrap();
        assert!(features.virgl());
        assert!(t.is_ready());
        assert_eq!(t.queue(0).unwrap().size, 64);
    }

    #[test]
    fn unsupported_feature_sets_failed_status() {
        let mut t = transport();
        assert_eq!(
            t.initialize(1 << 7, &[], 4),
            Err(TransportError::FeatureNegotiation)
        );
        // FAILED is added to the acknowledged bits, never written alone.
        assert_eq!(
            t.status().unwrap(),
            VIRTIO_PCI_STATUS_ACKNOWLEDGE | VIRTIO_PCI_STATUS_DRIVER | VIRTIO_PCI_STATUS_FAILED
        );
    }

    #[test]
    fn queue_addresses_must_be_aligned_and_nonzero() {
        let mut t = transport();
        assert_eq!(
            t.initialize(
                0,
                &[QueueRequest {
                    index: 0,
                    size: 64,
                    desc_addr: 0x1001,
                    avail_addr: 0x2000,
                    used_addr: 0x3000,
                }],
                4
            ),
            Err(TransportError::QueueInvalid)
        );
        assert_eq!(
            t.initialize(
                0,
                &[QueueRequest {
                    index: 0,
                    size: 512,
                    desc_addr: 0x1000,
                    avail_addr: 0x2000,
                    used_addr: 0x3000,
                }],
                4
            ),
            Err(TransportError::QueueTooLarge)
        );
    }

    #[test]
    fn notify_uses_queue_offset_and_multiplier() {
        let mut t = transport();
        t.mmio_mut().write_at(1, COMMON_QUEUE_NOTIFY_OFF, 2, 3);
        t.initialize(
            0,
            &[QueueRequest {
                index: 0,
                size: 8,
                desc_addr: 0x1000,
                avail_addr: 0x2000,
                used_addr: 0x3000,
            }],
            4,
        )
        .unwrap();
        assert_eq!(t.notify_queue(0), Ok(()));
        assert_eq!(t.mmio_mut().read_at(1, 0x200 + 3 * 4, 2), 0);
    }

    #[test]
    fn missing_capability_is_rejected() {
        let mut layout = layout();
        layout.common = None;
        assert_eq!(
            VirtioPciModern::new(MockMmio::new(), layout).err(),
            Some(TransportError::MissingCapability)
        );
    }

    #[test]
    fn isr_and_device_config_use_their_own_bars() {
        let mut t = transport();
        t.mmio_mut().write_at(1, 0x300, 1, 0xaa);
        t.mmio_mut().write_at(2, 0x410, 1, 0x55);
        assert_eq!(t.read_isr(), Ok(0xaa));
        assert_eq!(t.read_device_config8(0x10), Ok(0x55));
    }
}
