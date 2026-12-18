//! AMD GPU architecture primitives for the Aegis3D backend.
//!
//! Independent Aegis64 implementation informed by public AMD GPU
//! documentation and the packet layout already used by Purple OS.  No Linux
//! amdgpu/radeon source is copied.  Device presence never implies a working
//! queue or 3D engine.

use crate::capability::{feature, Capabilities, DeviceClass, DeviceIdentity, Vendor};
use crate::driver::{AccelerationLevel, BackendKind, BackendStatus};

pub const AMD_PCI_VENDOR: u16 = 0x1002;
pub const AMD_CLASS_DISPLAY: u8 = 0x03;

/// PM4 type-3 packet: bits 31:30 type, 29:16 payload dwords, 15:8 opcode.
#[inline]
pub const fn pm4_type3(opcode: u8, payload_dwords: u16) -> u32 {
    (3 << 30) | (((payload_dwords as u32) & 0x3fff) << 16) | ((opcode as u32) << 8)
}

/// PM4 type-2 filler packet. The low bits are a NOP pattern.
#[inline]
pub const fn pm4_type2_filler(pattern: u32) -> u32 {
    (2 << 30) | (pattern & 0x3fff_ffff)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AmdGeneration {
    Unknown,
    Gcn1,
    Gcn2,
    Gcn3,
    Gcn4,
    Gcn5,
    Rdna1,
    Rdna2,
    Rdna3,
    Rdna4,
}

impl AmdGeneration {
    pub const fn is_rdna(self) -> bool {
        matches!(self, Self::Rdna1 | Self::Rdna2 | Self::Rdna3 | Self::Rdna4)
    }

    pub const fn uses_soc21_ih(self) -> bool {
        matches!(self, Self::Rdna1 | Self::Rdna2)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AmdDevice {
    pub vendor_id: u16,
    pub device_id: u16,
    pub generation: AmdGeneration,
    pub name: &'static str,
    pub compute_units: u8,
    pub has_display: bool,
}

/// Conservative identity: the generation is learned from AMD IP discovery
/// registers on real hardware, never guessed from a PCI ID alone.
pub const fn discovered_device(device_id: u16) -> AmdDevice {
    AmdDevice {
        vendor_id: AMD_PCI_VENDOR,
        device_id,
        generation: AmdGeneration::Unknown,
        name: "AMD Radeon Graphics (unclassified)",
        compute_units: 0,
        has_display: false,
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AmdIpBlocks {
    pub gfx: bool,
    pub compute: bool,
    pub sdma: bool,
    pub ih: bool,
    pub gmc: bool,
    pub dcn: bool,
    pub smu: bool,
    pub psp: bool,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AmdProbeEvidence {
    pub pci_present: bool,
    pub mmio_mapped: bool,
    pub ip_discovery: bool,
    pub psp_firmware: bool,
    pub smu_running: bool,
    pub gfx_ring_verified: bool,
    pub sdma_verified: bool,
    pub ih_verified: bool,
    pub display_verified: bool,
    pub vram_bytes: u64,
    pub gtt_bytes: u64,
}

/// Convert verified evidence to capabilities.  A PCI match advertises
/// nothing; 3D requires a verified shader/queue path, which no AMD backend has
/// yet.
pub fn capabilities_for(device: AmdDevice, evidence: AmdProbeEvidence) -> Capabilities {
    let identity = DeviceIdentity {
        vendor_id: device.vendor_id,
        device_id: device.device_id,
        vendor: Vendor::Unknown,
        class: DeviceClass::Discrete,
        generation: 0,
        revision: 0,
        reserved: 0,
    };
    let mut caps = Capabilities::unverified(identity);
    if evidence.gfx_ring_verified && evidence.ip_discovery {
        caps.features |= feature::GPU_VIRTUAL_ADDRESS | feature::BUFFER_OBJECTS;
        caps.gpu_va_bits = 48;
        caps.queue_count = 1;
        caps.max_queues = 1;
    }
    if evidence.ih_verified && evidence.gfx_ring_verified {
        caps.features |= feature::FENCES | feature::INTERRUPT_COMPLETION;
    }
    if evidence.display_verified {
        caps.features |= feature::PRESENT_2D;
    }
    if evidence.vram_bytes != 0 || evidence.gtt_bytes != 0 {
        caps.features |= feature::SHARED_MEMORY;
        if evidence.vram_bytes != 0 {
            caps.features |= feature::DEDICATED_MEMORY;
        }
        caps.local_memory_bytes = evidence.vram_bytes;
        caps.shared_memory_bytes = evidence.gtt_bytes;
        caps.max_buffer_bytes = evidence
            .vram_bytes
            .max(evidence.gtt_bytes)
            .saturating_sub(4096);
    }
    caps
}

pub fn backend_status(device: AmdDevice, evidence: AmdProbeEvidence) -> BackendStatus {
    let capabilities = capabilities_for(device, evidence);
    let level = if evidence.display_verified && evidence.gfx_ring_verified {
        AccelerationLevel::Gpu2d
    } else {
        AccelerationLevel::None
    };
    BackendStatus {
        kind: BackendKind::Amd,
        level,
        initialized: evidence.mmio_mapped && evidence.ip_discovery,
        capabilities,
        reason: if level == AccelerationLevel::None {
            "AMD GPU detected; PSP/SMU/GFX queue and shader path not verified"
        } else {
            "AMD display verified; 3D shader path not verified"
        },
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AmdMemoryLayout {
    pub vram_base: u64,
    pub vram_size: u64,
    pub gtt_base: u64,
    pub gtt_size: u64,
    pub visible_vram_base: u64,
    pub visible_vram_size: u64,
    pub doorbell_base: u64,
    pub doorbell_size: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AmdMemoryDomain {
    Vram,
    Gtt,
    VisibleVram,
    Doorbell,
}

impl AmdMemoryLayout {
    pub fn validate(&self) -> Result<(), &'static str> {
        let ranges = [
            (self.vram_base, self.vram_size, "vram"),
            (self.gtt_base, self.gtt_size, "gtt"),
            (self.visible_vram_base, self.visible_vram_size, "visible"),
            (self.doorbell_base, self.doorbell_size, "doorbell"),
        ];
        for (base, size, name) in ranges {
            if size != 0
                && (base == 0
                    || !base.is_multiple_of(4096)
                    || !size.is_multiple_of(4096)
                    || base.checked_add(size).is_none())
            {
                return Err(name);
            }
        }
        for a in 0..ranges.len() {
            for b in (a + 1)..ranges.len() {
                let (ab, asz, _) = ranges[a];
                let (bb, bsz, _) = ranges[b];
                if asz == 0 || bsz == 0 {
                    continue;
                }
                if ab < bb.saturating_add(bsz) && bb < ab.saturating_add(asz) {
                    return Err("overlapping AMD memory apertures");
                }
            }
        }
        Ok(())
    }

    pub fn classify(&self, address: u64, length: u64) -> Option<AmdMemoryDomain> {
        let end = address.checked_add(length)?;
        let within =
            |base: u64, size: u64| size != 0 && address >= base && end <= base.saturating_add(size);
        if within(self.visible_vram_base, self.visible_vram_size) {
            Some(AmdMemoryDomain::VisibleVram)
        } else if within(self.vram_base, self.vram_size) {
            Some(AmdMemoryDomain::Vram)
        } else if within(self.gtt_base, self.gtt_size) {
            Some(AmdMemoryDomain::Gtt)
        } else if within(self.doorbell_base, self.doorbell_size) {
            Some(AmdMemoryDomain::Doorbell)
        } else {
            None
        }
    }
}

pub struct Pm4Builder<const N: usize> {
    words: [u32; N],
    len: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AmdError {
    PacketTooLarge,
    RingOverflow,
    RingMisaligned,
    InvalidRingSize,
    InvalidFence,
    StaleFence,
    Timeout,
    DeviceLost,
}

impl<const N: usize> Pm4Builder<N> {
    pub const fn new() -> Self {
        Self {
            words: [0; N],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn words(&self) -> &[u32] {
        &self.words[..self.len]
    }

    fn reserve(&self, count: usize) -> Result<(), AmdError> {
        if self.len.checked_add(count).is_none_or(|end| end > N) {
            return Err(AmdError::PacketTooLarge);
        }
        Ok(())
    }

    fn push(&mut self, word: u32) {
        self.words[self.len] = word;
        self.len += 1;
    }

    pub fn packet3(&mut self, opcode: u8, payload: &[u32]) -> Result<(), AmdError> {
        if payload.len() > 0x3fff {
            return Err(AmdError::PacketTooLarge);
        }
        self.reserve(payload.len() + 1)?;
        self.push(pm4_type3(opcode, payload.len() as u16));
        for word in payload {
            self.push(*word);
        }
        Ok(())
    }

    /// NOP padding in complete type-2 packets.
    pub fn nop(&mut self, words: usize) -> Result<(), AmdError> {
        if words == 0 {
            return Ok(());
        }
        self.reserve(words)?;
        for index in 0..words {
            self.push(pm4_type2_filler(index as u32));
        }
        Ok(())
    }

    pub fn draw_index_auto(&mut self, vertex_count: u32) -> Result<(), AmdError> {
        // Index type is supplied by the bound context state; 2 is the
        // existing Purple OS 16-bit triangle-list selector.
        self.packet3(0x2d, &[vertex_count, 2])
    }

    pub fn dispatch_direct(&mut self, x: u32, y: u32, z: u32) -> Result<(), AmdError> {
        self.packet3(0x15, &[x, y, z, 1])
    }

    pub fn set_context_reg(&mut self, offset: u32, values: &[u32]) -> Result<(), AmdError> {
        if values.is_empty() {
            return Err(AmdError::PacketTooLarge);
        }
        let count = values
            .len()
            .checked_add(1)
            .ok_or(AmdError::PacketTooLarge)?;
        if count > 0x3fff {
            return Err(AmdError::PacketTooLarge);
        }
        self.reserve(values.len() + 2)?;
        self.push(pm4_type3(0x69, count as u16));
        self.push(offset);
        for value in values {
            self.push(*value);
        }
        Ok(())
    }
}

impl<const N: usize> Default for Pm4Builder<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct AmdRingCursor {
    size_dwords: u32,
    head: u32,
    tail: u32,
    used: u32,
}

impl AmdRingCursor {
    pub fn new(size_dwords: u32) -> Result<Self, AmdError> {
        if size_dwords < 1024 || !size_dwords.is_power_of_two() {
            return Err(AmdError::InvalidRingSize);
        }
        Ok(Self {
            size_dwords,
            head: 0,
            tail: 0,
            used: 0,
        })
    }

    pub const fn size(&self) -> u32 {
        self.size_dwords
    }

    pub const fn head(&self) -> u32 {
        self.head
    }

    pub const fn tail(&self) -> u32 {
        self.tail
    }

    pub const fn free(&self) -> u32 {
        self.size_dwords - self.used
    }

    pub fn commit(&mut self, dwords: u32, alignment: u32) -> Result<u32, AmdError> {
        if !alignment.is_power_of_two() {
            return Err(AmdError::RingMisaligned);
        }
        let aligned = dwords
            .checked_add(alignment - 1)
            .map(|value| value & !(alignment - 1))
            .ok_or(AmdError::RingOverflow)?;
        if aligned > self.free() {
            return Err(AmdError::RingOverflow);
        }
        self.tail = (self.tail + aligned) % self.size_dwords;
        self.used += aligned;
        Ok(self.tail)
    }

    pub fn retire(&mut self, dwords: u32) -> Result<u32, AmdError> {
        if dwords > self.used {
            return Err(AmdError::RingOverflow);
        }
        self.head = (self.head + dwords) % self.size_dwords;
        self.used -= dwords;
        Ok(self.head)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AmdFenceState {
    Pending = 0,
    Signaled = 1,
    TimedOut = 2,
    Faulted = 3,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AmdFence {
    pub sequence: u64,
    pub state: AmdFenceState,
    pub submitted_tick: u64,
    pub timeout_ticks: u64,
}

pub const MAX_AMD_FENCES: usize = 32;

pub struct AmdFenceTimeline {
    next_sequence: u64,
    fences: [Option<AmdFence>; MAX_AMD_FENCES],
    completed_sequence: u64,
    timed_out: u64,
}

impl AmdFenceTimeline {
    pub const fn new() -> Self {
        Self {
            next_sequence: 1,
            fences: [None; MAX_AMD_FENCES],
            completed_sequence: 0,
            timed_out: 0,
        }
    }

    pub const fn completed_sequence(&self) -> u64 {
        self.completed_sequence
    }

    pub const fn timed_out(&self) -> u64 {
        self.timed_out
    }

    pub fn submit(&mut self, tick: u64, timeout_ticks: u64) -> Result<u64, AmdError> {
        if timeout_ticks == 0 {
            return Err(AmdError::InvalidFence);
        }
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_none())
            .ok_or(AmdError::RingOverflow)?;
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.fences[slot] = Some(AmdFence {
            sequence,
            state: AmdFenceState::Pending,
            submitted_tick: tick,
            timeout_ticks,
        });
        Ok(sequence)
    }

    /// Device interrupt/IH path: only a sequence the driver actually
    /// submitted can complete work, and older pending fences complete with it.
    pub fn signal(&mut self, sequence: u64) -> Result<(), AmdError> {
        if sequence <= self.completed_sequence || sequence >= self.next_sequence {
            return Err(AmdError::StaleFence);
        }
        self.completed_sequence = sequence;
        for fence in self.fences.iter_mut().flatten() {
            if fence.state == AmdFenceState::Pending && fence.sequence <= sequence {
                fence.state = AmdFenceState::Signaled;
            }
        }
        Ok(())
    }

    pub fn poll(&mut self, sequence: u64, tick: u64) -> Result<AmdFenceState, AmdError> {
        let fence = self
            .fences
            .iter_mut()
            .flatten()
            .find(|f| f.sequence == sequence)
            .ok_or(AmdError::InvalidFence)?;
        if fence.state == AmdFenceState::Pending
            && tick.saturating_sub(fence.submitted_tick) > fence.timeout_ticks
        {
            fence.state = AmdFenceState::TimedOut;
            self.timed_out = self.timed_out.saturating_add(1);
        }
        Ok(fence.state)
    }

    pub fn release(&mut self, sequence: u64) -> Result<(), AmdError> {
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_some_and(|f| f.sequence == sequence))
            .ok_or(AmdError::InvalidFence)?;
        if self.fences[slot].is_some_and(|f| f.state == AmdFenceState::Pending) {
            return Err(AmdError::InvalidFence);
        }
        self.fences[slot] = None;
        Ok(())
    }

    pub fn fault_all(&mut self) -> u32 {
        let mut count = 0;
        for fence in self.fences.iter_mut().flatten() {
            if fence.state == AmdFenceState::Pending {
                fence.state = AmdFenceState::Faulted;
                count += 1;
            }
        }
        count
    }
}

impl Default for AmdFenceTimeline {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pm4_type3_header_has_type_count_and_opcode() {
        let header = pm4_type3(0x2d, 2);
        assert_eq!(header >> 30, 3);
        assert_eq!((header >> 16) & 0x3fff, 2);
        assert_eq!((header >> 8) & 0xff, 0x2d);
        assert_eq!(pm4_type2_filler(7) >> 30, 2);
    }

    #[test]
    fn pm4_builder_frames_payloads_atomically() {
        let mut b = Pm4Builder::<8>::new();
        b.draw_index_auto(3).unwrap();
        assert_eq!(b.words(), &[pm4_type3(0x2d, 2), 3, 2]);
        b.clear();
        assert_eq!(
            b.packet3(0x10, &[1, 2, 3, 4, 5, 6, 7, 8]),
            Err(AmdError::PacketTooLarge)
        );
        assert!(b.is_empty());
    }

    #[test]
    fn pm4_dispatch_and_context_regs() {
        let mut b = Pm4Builder::<16>::new();
        b.dispatch_direct(2, 3, 4).unwrap();
        assert_eq!(b.words()[0], pm4_type3(0x15, 4));
        b.clear();
        b.set_context_reg(0x100, &[7, 8]).unwrap();
        assert_eq!(b.words(), &[pm4_type3(0x69, 3), 0x100, 7, 8]);
        b.clear();
        assert_eq!(b.set_context_reg(0x100, &[]), Err(AmdError::PacketTooLarge));
    }

    #[test]
    fn ring_accounting_wraps_and_rejects_overflow() {
        let mut r = AmdRingCursor::new(1024).unwrap();
        assert_eq!(r.commit(1020, 8).unwrap(), 0); // rounds to 1024 and wraps
        assert_eq!(r.free(), 0);
        assert_eq!(r.commit(8, 8), Err(AmdError::RingOverflow));
        r.retire(1024).unwrap();
        assert_eq!(r.free(), 1024);
        assert_eq!(r.commit(8, 8).unwrap(), 8);
        assert!(AmdRingCursor::new(100).is_err());
    }

    #[test]
    fn memory_domains_do_not_overlap_or_misclassify() {
        let layout = AmdMemoryLayout {
            vram_base: 0x1_0000_0000,
            vram_size: 0x1000_0000,
            gtt_base: 0x2_0000_0000,
            gtt_size: 0x1000_0000,
            visible_vram_base: 0x1_0800_0000,
            visible_vram_size: 0x0080_0000,
            doorbell_base: 0x3_0000_0000,
            doorbell_size: 0x1000,
        };
        // visible VRAM intentionally overlaps VRAM: classify must prefer the
        // narrower visible window.
        assert_eq!(layout.validate(), Err("overlapping AMD memory apertures"));
        let layout = AmdMemoryLayout {
            visible_vram_base: 0x4_0000_0000,
            ..layout
        };
        assert_eq!(layout.validate(), Ok(()));
        assert_eq!(
            layout.classify(0x1_0000_1000, 0x1000),
            Some(AmdMemoryDomain::Vram)
        );
        assert_eq!(
            layout.classify(0x2_0000_0000, 0x1000),
            Some(AmdMemoryDomain::Gtt)
        );
        assert_eq!(
            layout.classify(0x4_0000_0000, 0x1000),
            Some(AmdMemoryDomain::VisibleVram)
        );
        assert_eq!(
            layout.classify(0x3_0000_0000, 0x1000),
            Some(AmdMemoryDomain::Doorbell)
        );
        assert_eq!(layout.classify(0x9_0000_0000, 0x1000), None);
    }

    #[test]
    fn fence_timeline_signals_in_order_and_times_out() {
        let mut t = AmdFenceTimeline::new();
        let a = t.submit(0, 10).unwrap();
        let b = t.submit(1, 10).unwrap();
        assert_eq!(t.poll(a, 2), Ok(AmdFenceState::Pending));
        t.signal(b).unwrap();
        assert_eq!(t.poll(a, 3), Ok(AmdFenceState::Signaled));
        assert_eq!(t.poll(b, 4), Ok(AmdFenceState::Signaled));
        assert_eq!(t.signal(b), Err(AmdError::StaleFence));
        let c = t.submit(20, 5).unwrap();
        assert_eq!(t.poll(c, 30), Ok(AmdFenceState::TimedOut));
        assert_eq!(t.timed_out(), 1);
    }

    #[test]
    fn pending_fence_cannot_be_released_and_fault_all_covers_recovery() {
        let mut t = AmdFenceTimeline::new();
        let a = t.submit(0, 10).unwrap();
        assert_eq!(t.release(a), Err(AmdError::InvalidFence));
        assert_eq!(t.fault_all(), 1);
        t.release(a).unwrap();
    }

    #[test]
    fn pci_match_is_not_acceleration() {
        let device = discovered_device(0x67df);
        let evidence = AmdProbeEvidence {
            pci_present: true,
            ..AmdProbeEvidence::default()
        };
        let caps = capabilities_for(device, evidence);
        assert_eq!(caps.features, 0);
        let status = backend_status(device, evidence);
        assert!(!status.hardware_accelerated());
        assert_eq!(device.generation, AmdGeneration::Unknown);
    }

    #[test]
    fn verified_ring_and_ih_advertise_sync_but_not_3d() {
        let device = discovered_device(0x7310);
        let evidence = AmdProbeEvidence {
            pci_present: true,
            mmio_mapped: true,
            ip_discovery: true,
            psp_firmware: true,
            smu_running: true,
            gfx_ring_verified: true,
            sdma_verified: true,
            ih_verified: true,
            display_verified: true,
            vram_bytes: 8 << 30,
            gtt_bytes: 256 << 20,
        };
        let caps = capabilities_for(device, evidence);
        assert!(caps.supports(feature::PRESENT_2D));
        assert!(caps.supports(feature::FENCES));
        assert!(!caps.supports(feature::PRESENT_3D));
        assert!(!caps.supports(feature::VERTEX_SHADER));
        let status = backend_status(device, evidence);
        assert_eq!(status.level, AccelerationLevel::Gpu2d);
    }
}
