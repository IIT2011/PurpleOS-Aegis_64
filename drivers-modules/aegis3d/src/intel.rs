//! Intel GPU architecture primitives.
//!
//! This is an independent Aegis64 implementation.  It encodes only mechanisms
//! that are documented/observed: PCI identity, GGTT page-table entries, ring
//! command words, ring cursor arithmetic and the forcewake handshake.  Device
//! presence never implies a working render engine.

use crate::capability::{feature, Capabilities, DeviceIdentity};
use crate::driver::{AccelerationLevel, BackendKind, BackendStatus};

pub const INTEL_PCI_VENDOR: u16 = 0x8086;
pub const INTEL_CLASS_DISPLAY: u8 = 0x03;

pub const GGTT_ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
pub const GGTT_PRESENT: u64 = 1;

pub const MI_NOOP: u32 = 0;
pub const MI_USER_INTERRUPT: u32 = 0x02 << 23;
pub const MI_FLUSH_DW: u32 = (0x26 << 23) | 2;
pub const MI_STORE_DWORD_IMM_GGTT: u32 = (0x20 << 23) | (1 << 22) | 2;

pub const FORCEWAKE_ACK_RENDER_GEN9: u64 = 0x0d84;
pub const FORCEWAKE_RENDER_GEN9: u64 = 0xa278;
pub const FORCEWAKE_ACK_BLITTER_GEN9: u64 = 0x0d88;
pub const FORCEWAKE_BLITTER_GEN9: u64 = 0xa188;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum IntelGeneration {
    Unknown = 0,
    Gen9 = 9,
    Gen11 = 11,
    Gen12 = 12,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct IntelDevice {
    pub vendor_id: u16,
    pub device_id: u16,
    pub generation: IntelGeneration,
    pub name: &'static str,
    pub gt: u8,
}

const INTEL_DEVICES: &[IntelDevice] = &[
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x1912,
        generation: IntelGeneration::Gen9,
        name: "HD Graphics 530 (Skylake GT2)",
        gt: 2,
    },
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x1916,
        generation: IntelGeneration::Gen9,
        name: "HD Graphics 520 (Skylake GT2)",
        gt: 2,
    },
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x5912,
        generation: IntelGeneration::Gen9,
        name: "HD Graphics 630 (Kaby Lake GT2)",
        gt: 2,
    },
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x3ea0,
        generation: IntelGeneration::Gen9,
        name: "UHD Graphics 620 (Coffee Lake GT2)",
        gt: 2,
    },
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x9a49,
        generation: IntelGeneration::Gen12,
        name: "Iris Xe (Tiger Lake GT2)",
        gt: 2,
    },
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id: 0x46a6,
        generation: IntelGeneration::Gen12,
        name: "Iris Xe (Alder Lake-P GT2)",
        gt: 2,
    },
];

pub fn lookup_device(device_id: u16) -> Option<IntelDevice> {
    INTEL_DEVICES
        .iter()
        .copied()
        .find(|d| d.device_id == device_id)
}

/// Identity for an Intel display-class device whose exact generation has not
/// been established.  The generation stays `Unknown`; no register layout is
/// assumed from it.
pub const fn discovered_device(device_id: u16) -> IntelDevice {
    IntelDevice {
        vendor_id: INTEL_PCI_VENDOR,
        device_id,
        generation: IntelGeneration::Unknown,
        name: "Intel Graphics (unclassified)",
        gt: 0,
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GgttPte(pub u64);

impl GgttPte {
    pub fn encode(physical: u64, present: bool) -> Result<Self, IntelError> {
        if !physical.is_multiple_of(4096) || physical & !GGTT_ADDRESS_MASK != 0 {
            return Err(IntelError::InvalidAddress);
        }
        Ok(Self(
            (physical & GGTT_ADDRESS_MASK) | if present { GGTT_PRESENT } else { 0 },
        ))
    }

    pub const fn address(self) -> u64 {
        self.0 & GGTT_ADDRESS_MASK
    }

    pub const fn present(self) -> bool {
        self.0 & GGTT_PRESENT != 0
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum IntelError {
    InvalidAddress,
    ForcewakeTimeout,
    RingOverflow,
    RingMisaligned,
    InvalidRingSize,
}

pub struct RingCursor {
    size: u32,
    head: u32,
    tail: u32,
    used: u32,
}

impl RingCursor {
    pub fn new(size_bytes: u32) -> Result<Self, IntelError> {
        if size_bytes < 4096 || !size_bytes.is_power_of_two() {
            return Err(IntelError::InvalidRingSize);
        }
        Ok(Self {
            size: size_bytes,
            head: 0,
            tail: 0,
            used: 0,
        })
    }

    pub const fn size(&self) -> u32 {
        self.size
    }

    pub const fn head(&self) -> u32 {
        self.head
    }

    pub const fn tail(&self) -> u32 {
        self.tail
    }

    /// Free space in bytes.  Tracked explicitly so a full ring (head == tail)
    /// is not mistaken for an empty one.
    pub const fn free_bytes(&self) -> u32 {
        self.size - self.used
    }

    pub const fn used_bytes(&self) -> u32 {
        self.used
    }

    /// Advance the producer tail; the low bits must stay 4-byte aligned.
    pub fn advance_tail(&mut self, bytes: u32) -> Result<u32, IntelError> {
        if !bytes.is_multiple_of(4) {
            return Err(IntelError::RingMisaligned);
        }
        if bytes > self.free_bytes() {
            return Err(IntelError::RingOverflow);
        }
        self.tail = (self.tail + bytes) % self.size;
        self.used += bytes;
        Ok(self.tail)
    }

    /// Consume completed commands from the consumer head.
    pub fn advance_head(&mut self, bytes: u32) -> Result<u32, IntelError> {
        if !bytes.is_multiple_of(4) {
            return Err(IntelError::RingMisaligned);
        }
        if bytes > self.used {
            return Err(IntelError::RingOverflow);
        }
        self.head = (self.head + bytes) % self.size;
        self.used -= bytes;
        Ok(self.head)
    }
}

pub struct IntelRingBuilder<const N: usize> {
    words: [u32; N],
    len: usize,
}

impl<const N: usize> IntelRingBuilder<N> {
    pub const fn new() -> Self {
        Self {
            words: [0; N],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn reserve(&self, words: usize) -> Result<(), IntelError> {
        if self.len.checked_add(words).is_none_or(|end| end > N) {
            return Err(IntelError::RingOverflow);
        }
        Ok(())
    }

    pub fn push(&mut self, word: u32) -> Result<(), IntelError> {
        self.reserve(1)?;
        self.words[self.len] = word;
        self.len += 1;
        Ok(())
    }

    pub fn emit_noop(&mut self) -> Result<(), IntelError> {
        self.push(MI_NOOP)
    }

    pub fn emit_store_dword(&mut self, gpu_va: u64, value: u32) -> Result<(), IntelError> {
        self.reserve(4)?;
        for word in [
            MI_STORE_DWORD_IMM_GGTT,
            gpu_va as u32,
            (gpu_va >> 32) as u32,
            value,
        ] {
            self.push(word)?;
        }
        Ok(())
    }

    pub fn emit_flush(&mut self) -> Result<(), IntelError> {
        self.reserve(4)?;
        for word in [MI_FLUSH_DW, 0, 0, 0] {
            self.push(word)?;
        }
        Ok(())
    }

    pub fn emit_user_interrupt(&mut self) -> Result<(), IntelError> {
        self.push(MI_USER_INTERRUPT)
    }

    /// Ring commands must end on a qword boundary.
    pub fn finish(&mut self) -> Result<&[u32], IntelError> {
        if !self.len.is_multiple_of(2) {
            self.push(MI_NOOP)?;
        }
        Ok(&self.words[..self.len])
    }
}

impl<const N: usize> Default for IntelRingBuilder<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub trait Mmio {
    fn read32(&mut self, offset: u64) -> u32;
    fn write32(&mut self, offset: u64, value: u32);
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ForcewakeDomain {
    pub control: u64,
    pub acknowledge: u64,
    pub bit: u32,
}

pub struct ForcewakeGuard<'a, M: Mmio> {
    mmio: &'a mut M,
    domain: ForcewakeDomain,
    held: bool,
}

impl ForcewakeDomain {
    pub const RENDER_GEN9: Self = Self {
        control: FORCEWAKE_RENDER_GEN9,
        acknowledge: FORCEWAKE_ACK_RENDER_GEN9,
        bit: 1,
    };

    pub const BLITTER_GEN9: Self = Self {
        control: FORCEWAKE_BLITTER_GEN9,
        acknowledge: FORCEWAKE_ACK_BLITTER_GEN9,
        bit: 1,
    };

    /// Request the power domain and wait for its acknowledgement.  MMIO polls
    /// are bounded: no interrupt-driven timer is assumed.
    pub fn acquire<'a, M: Mmio>(
        &self,
        mmio: &'a mut M,
        poll_limit: u32,
    ) -> Result<ForcewakeGuard<'a, M>, IntelError> {
        let request = (self.bit << 16) | self.bit;
        mmio.write32(self.control, request);
        for _ in 0..poll_limit {
            if mmio.read32(self.acknowledge) & self.bit != 0 {
                return Ok(ForcewakeGuard {
                    mmio,
                    domain: *self,
                    held: true,
                });
            }
            core::hint::spin_loop();
        }
        mmio.write32(self.control, 0);
        Err(IntelError::ForcewakeTimeout)
    }
}

impl<M: Mmio> ForcewakeGuard<'_, M> {
    pub fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if self.held {
            self.mmio.write32(self.domain.control, 0);
            self.held = false;
        }
    }
}

impl<M: Mmio> Drop for ForcewakeGuard<'_, M> {
    fn drop(&mut self) {
        self.release_inner();
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct IntelProbeEvidence {
    pub pci_present: bool,
    pub mmio_mapped: bool,
    pub forcewake_acked: bool,
    pub ggtt_verified: bool,
    pub ggtt_bytes: u64,
    pub ring_verified: bool,
    /// A queue that remains owned by a context.  A one-shot probe is not a
    /// usable queue and must not advertise fences.
    pub persistent_queue: bool,
    pub display_configured: bool,
}

/// Translate verified evidence into advertised capabilities.  A PCI match
/// alone yields nothing.
pub fn capabilities_for(device: IntelDevice, evidence: IntelProbeEvidence) -> Capabilities {
    let identity = DeviceIdentity {
        vendor_id: device.vendor_id,
        device_id: device.device_id,
        vendor: crate::capability::Vendor::Intel,
        class: crate::capability::DeviceClass::Integrated,
        generation: device.generation as u16,
        revision: 0,
        reserved: 0,
    };
    let mut caps = Capabilities::unverified(identity);
    if evidence.ggtt_verified {
        caps.features |=
            feature::GPU_VIRTUAL_ADDRESS | feature::BUFFER_OBJECTS | feature::SHARED_MEMORY;
        caps.gpu_va_bits = 32;
        caps.max_buffer_bytes = evidence.ggtt_bytes.saturating_sub(4096);
        caps.shared_memory_bytes = evidence.ggtt_bytes;
    }
    if evidence.ring_verified && evidence.persistent_queue {
        caps.features |= feature::FENCES;
        caps.queue_count = 1;
        caps.max_queues = 1;
    }
    if evidence.display_configured {
        caps.features |= feature::PRESENT_2D;
    }
    caps
}

/// Conservative backend status.  Blitter ring execution is not pixel
/// acceleration, and shader execution requires a verified render queue.
pub fn backend_status(device: IntelDevice, evidence: IntelProbeEvidence) -> BackendStatus {
    let capabilities = capabilities_for(device, evidence);
    let level = if evidence.mmio_mapped
        && evidence.forcewake_acked
        && evidence.display_configured
        && evidence.ring_verified
        && evidence.persistent_queue
    {
        AccelerationLevel::Gpu2d
    } else {
        AccelerationLevel::None
    };
    BackendStatus {
        kind: BackendKind::Intel,
        level,
        initialized: evidence.mmio_mapped && evidence.forcewake_acked,
        capabilities,
        reason: if level == AccelerationLevel::None {
            "Intel device present; 3D and shader queue not verified"
        } else {
            "Intel display plus blitter verified; 3D not verified"
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockMmio {
        ack_after: u32,
        reads: u32,
        writes: [(u64, u32); 8],
        write_count: usize,
    }

    impl MockMmio {
        fn new(ack_after: u32) -> Self {
            Self {
                ack_after,
                reads: 0,
                writes: [(0, 0); 8],
                write_count: 0,
            }
        }
    }

    impl Mmio for MockMmio {
        fn read32(&mut self, _offset: u64) -> u32 {
            self.reads += 1;
            if self.reads >= self.ack_after {
                1
            } else {
                0
            }
        }

        fn write32(&mut self, offset: u64, value: u32) {
            if self.write_count < self.writes.len() {
                self.writes[self.write_count] = (offset, value);
                self.write_count += 1;
            }
        }
    }

    #[test]
    fn ggtt_pte_round_trips_and_masks() {
        let pte = GgttPte::encode(0x1_2345_6000, true).unwrap();
        assert_eq!(pte.address(), 0x1_2345_6000);
        assert!(pte.present());
        assert!(!GgttPte(0).present());
        assert_eq!(
            GgttPte::encode(0x1234, true),
            Err(IntelError::InvalidAddress)
        );
        assert_eq!(
            GgttPte::encode(0x0010_0000_0000_0000, true),
            Err(IntelError::InvalidAddress)
        );
    }

    #[test]
    fn ring_builder_emits_known_packet_shapes() {
        let mut b = IntelRingBuilder::<16>::new();
        b.emit_store_dword(0x1000, 0xdead_beef).unwrap();
        b.emit_flush().unwrap();
        b.emit_user_interrupt().unwrap();
        let words = b.finish().unwrap();
        assert_eq!(words.len(), 10); // 8 aligned after interrupt + one NOOP
        assert_eq!(words[0], MI_STORE_DWORD_IMM_GGTT);
        assert_eq!(words[1], 0x1000);
        assert_eq!(words[3], 0xdead_beef);
        assert_eq!(words[4], MI_FLUSH_DW);
        assert_eq!(words[8], MI_USER_INTERRUPT);
        assert_eq!(words[9], MI_NOOP);
    }

    #[test]
    fn ring_builder_rejects_overflow() {
        let mut b = IntelRingBuilder::<2>::new();
        b.emit_store_dword(0, 0).unwrap_err();
        assert_eq!(b.len(), 0);
    }

    #[test]
    fn store_dword_keeps_the_high_ggtt_address_word() {
        let mut b = IntelRingBuilder::<4>::new();
        b.emit_store_dword(0x1_2345_6789, 0xaa).unwrap();
        assert_eq!(
            b.finish().unwrap(),
            [MI_STORE_DWORD_IMM_GGTT, 0x2345_6789, 0x1, 0xaa]
        );
    }

    #[test]
    fn ring_cursor_wraps_and_checks_space() {
        let mut r = RingCursor::new(4096).unwrap();
        assert_eq!(r.advance_tail(4092).unwrap(), 4092);
        assert_eq!(r.free_bytes(), 4);
        assert_eq!(r.advance_tail(8), Err(IntelError::RingOverflow));
        r.advance_head(4092).unwrap();
        assert_eq!(r.advance_tail(4).unwrap(), 0);
        assert_eq!(r.tail(), 0);
        assert!(RingCursor::new(1024).is_err());
    }

    #[test]
    fn forcewake_acquires_and_releases() {
        let mut mmio = MockMmio::new(3);
        let domain = ForcewakeDomain::RENDER_GEN9;
        {
            let guard = domain.acquire(&mut mmio, 8).unwrap();
            assert!(guard.held);
        }
        assert_eq!(mmio.writes[0], (domain.control, (1 << 16) | 1));
        assert_eq!(mmio.writes[1], (domain.control, 0));
    }

    #[test]
    fn forcewake_timeout_releases_the_request() {
        let mut mmio = MockMmio::new(u32::MAX);
        let domain = ForcewakeDomain::RENDER_GEN9;
        {
            let result = domain.acquire(&mut mmio, 4);
            assert!(matches!(result, Err(IntelError::ForcewakeTimeout)));
        }
        assert_eq!(mmio.writes[0], (domain.control, (1 << 16) | 1));
        assert_eq!(mmio.writes[1], (domain.control, 0));
    }

    #[test]
    fn device_id_is_not_acceleration() {
        let device = lookup_device(0x1912).unwrap();
        assert_eq!(device.generation, IntelGeneration::Gen9);
        let caps = capabilities_for(
            device,
            IntelProbeEvidence {
                pci_present: true,
                ..IntelProbeEvidence::default()
            },
        );
        assert_eq!(caps.features, 0);
        let status = backend_status(
            device,
            IntelProbeEvidence {
                pci_present: true,
                ..Default::default()
            },
        );
        assert!(!status.hardware_accelerated());
    }

    #[test]
    fn verified_ggtt_does_not_imply_3d() {
        let device = lookup_device(0x46a6).unwrap();
        let caps = capabilities_for(
            device,
            IntelProbeEvidence {
                pci_present: true,
                mmio_mapped: true,
                forcewake_acked: true,
                ggtt_verified: true,
                ggtt_bytes: 8 * 1024 * 1024,
                ring_verified: true,
                persistent_queue: false,
                display_configured: false,
            },
        );
        assert!(caps.supports(feature::GPU_VIRTUAL_ADDRESS));
        assert!(!caps.supports(feature::FENCES));
        assert!(!caps.supports(feature::PRESENT_3D));
        assert!(!caps.supports(feature::VERTEX_SHADER));
        assert_eq!(caps.gpu_va_bits, 32);
        let status = backend_status(
            device,
            IntelProbeEvidence {
                pci_present: true,
                mmio_mapped: true,
                forcewake_acked: true,
                ggtt_verified: true,
                ggtt_bytes: 8 * 1024 * 1024,
                ring_verified: true,
                persistent_queue: false,
                display_configured: false,
            },
        );
        assert!(!status.hardware_accelerated());
    }

    #[test]
    fn display_and_ring_can_report_2d_only() {
        let device = lookup_device(0x1912).unwrap();
        let evidence = IntelProbeEvidence {
            pci_present: true,
            mmio_mapped: true,
            forcewake_acked: true,
            ggtt_verified: true,
            ggtt_bytes: 128 * 1024 * 1024,
            ring_verified: true,
            persistent_queue: true,
            display_configured: true,
        };
        let status = backend_status(device, evidence);
        assert!(status.hardware_accelerated());
        assert_eq!(status.level, AccelerationLevel::Gpu2d);
        assert!(!status.capabilities.supports(feature::PRESENT_3D));
    }
}

/* =========================================================================
 * GGTT address allocation
 * ========================================================================= */

pub const GGTT_PAGE_BYTES: u64 = 4096;
pub const MAX_GGTT_RANGES: usize = 128;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GgttRange {
    pub start_page: u32,
    pub pages: u32,
    pub owner: crate::abi::Handle,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GgttStats {
    pub ranges: u32,
    pub used_pages: u64,
    pub total_pages: u64,
    pub peak_pages: u64,
    pub allocations: u64,
    pub frees: u64,
    pub rejected: u64,
}

pub struct GgttAllocator {
    ranges: [Option<GgttRange>; MAX_GGTT_RANGES],
    total_pages: u32,
    used_pages: u32,
    peak_pages: u32,
    allocations: u64,
    frees: u64,
    rejected: u64,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GgttError {
    InvalidSize,
    NoSpace,
    PermissionDenied,
    NotFound,
    TableFull,
}

impl GgttAllocator {
    pub fn new(total_pages: u32) -> Result<Self, GgttError> {
        if total_pages == 0 {
            return Err(GgttError::InvalidSize);
        }
        Ok(Self {
            ranges: [None; MAX_GGTT_RANGES],
            total_pages,
            used_pages: 0,
            peak_pages: 0,
            allocations: 0,
            frees: 0,
            rejected: 0,
        })
    }

    fn overlaps(&self, start: u32, pages: u32) -> bool {
        let end = start.saturating_add(pages);
        self.ranges.iter().flatten().any(|range| {
            let range_end = range.start_page.saturating_add(range.pages);
            start < range_end && range.start_page < end
        })
    }

    /// Allocate `pages` at `alignment_pages` (power of two) for one context.
    pub fn allocate(
        &mut self,
        owner: crate::abi::Handle,
        pages: u32,
        alignment_pages: u32,
    ) -> Result<u32, GgttError> {
        if !owner.is_valid()
            || pages == 0
            || alignment_pages == 0
            || !alignment_pages.is_power_of_two()
        {
            return Err(GgttError::InvalidSize);
        }
        let slot = self
            .ranges
            .iter()
            .position(|range| range.is_none())
            .ok_or(GgttError::TableFull)?;
        let mut candidate = 0u32;
        while candidate < self.total_pages {
            let aligned = candidate
                .checked_add(alignment_pages - 1)
                .map(|value| value & !(alignment_pages - 1))
                .ok_or(GgttError::NoSpace)?;
            let end = aligned.checked_add(pages).ok_or(GgttError::NoSpace)?;
            if end > self.total_pages {
                self.rejected += 1;
                return Err(GgttError::NoSpace);
            }
            if !self.overlaps(aligned, pages) {
                self.ranges[slot] = Some(GgttRange {
                    start_page: aligned,
                    pages,
                    owner,
                });
                self.used_pages += pages;
                self.peak_pages = self.peak_pages.max(self.used_pages);
                self.allocations += 1;
                return Ok(aligned);
            }
            // Jump past the first overlapping range instead of scanning page
            // by page.
            let next = self
                .ranges
                .iter()
                .flatten()
                .filter(|range| {
                    range.start_page < aligned.saturating_add(pages)
                        && aligned < range.start_page.saturating_add(range.pages)
                })
                .map(|range| range.start_page.saturating_add(range.pages))
                .min()
                .unwrap_or(self.total_pages);
            candidate = next.max(aligned.saturating_add(1));
        }
        self.rejected += 1;
        Err(GgttError::NoSpace)
    }

    pub fn free(
        &mut self,
        owner: crate::abi::Handle,
        start_page: u32,
    ) -> Result<GgttRange, GgttError> {
        let slot = self
            .ranges
            .iter()
            .position(|range| range.is_some_and(|r| r.start_page == start_page))
            .ok_or(GgttError::NotFound)?;
        let range = self.ranges[slot].ok_or(GgttError::NotFound)?;
        if range.owner != owner {
            return Err(GgttError::PermissionDenied);
        }
        self.ranges[slot] = None;
        self.used_pages = self.used_pages.saturating_sub(range.pages);
        self.frees += 1;
        Ok(range)
    }

    pub fn range(&self, start_page: u32) -> Option<GgttRange> {
        self.ranges
            .iter()
            .flatten()
            .find(|range| range.start_page == start_page)
            .copied()
    }

    pub fn owner_pages(&self, owner: crate::abi::Handle) -> u64 {
        self.ranges
            .iter()
            .flatten()
            .filter(|range| range.owner == owner)
            .map(|range| range.pages as u64)
            .sum()
    }

    pub fn stats(&self) -> GgttStats {
        GgttStats {
            ranges: self.live_ranges(),
            used_pages: self.used_pages as u64,
            total_pages: self.total_pages as u64,
            peak_pages: self.peak_pages as u64,
            allocations: self.allocations,
            frees: self.frees,
            rejected: self.rejected,
        }
    }

    pub fn live_ranges(&self) -> u32 {
        self.ranges.iter().flatten().count() as u32
    }

    pub fn gpu_address(&self, start_page: u32) -> Option<u64> {
        self.range(start_page)
            .map(|range| (range.start_page as u64) * GGTT_PAGE_BYTES)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum IntelEngine {
    Render,
    Blitter,
}

impl IntelEngine {
    /// Command-streamer MMIO base for the engines whose offsets are already
    /// established by the Purple OS probe.
    pub const fn mmio_base(self) -> u64 {
        match self {
            Self::Render => 0x02000,
            Self::Blitter => 0x22000,
        }
    }

    pub const fn ring_tail(self) -> u64 {
        self.mmio_base() + 0x30
    }

    pub const fn ring_head(self) -> u64 {
        self.mmio_base() + 0x34
    }

    pub const fn ring_start(self) -> u64 {
        self.mmio_base() + 0x38
    }

    pub const fn ring_control(self) -> u64 {
        self.mmio_base() + 0x3c
    }

    pub const fn is_render(self) -> bool {
        matches!(self, Self::Render)
    }
}

#[cfg(test)]
mod ggtt_tests {
    use super::*;
    use crate::abi::Handle;

    #[test]
    fn allocation_is_aligned_isolated_and_freed() {
        let mut a = GgttAllocator::new(1024).unwrap();
        let first = a.allocate(Handle(1), 4, 1).unwrap();
        let second = a.allocate(Handle(2), 4, 8).unwrap();
        assert_eq!(first, 0);
        assert_eq!(second, 8);
        assert_eq!(a.owner_pages(Handle(1)), 4);
        assert_eq!(a.owner_pages(Handle(2)), 4);
        assert_eq!(a.gpu_address(second), Some(8 * GGTT_PAGE_BYTES));
        assert_eq!(a.free(Handle(1), second), Err(GgttError::PermissionDenied));
        a.free(Handle(2), second).unwrap();
        a.free(Handle(1), first).unwrap();
        assert_eq!(a.owner_pages(Handle(1)), 0);
        assert_eq!(a.gpu_address(second), None);
    }

    #[test]
    fn allocator_fills_gaps_and_wraps_the_search() {
        let mut a = GgttAllocator::new(64).unwrap();
        let x = a.allocate(Handle(1), 8, 1).unwrap();
        let y = a.allocate(Handle(2), 8, 1).unwrap();
        a.free(Handle(1), x).unwrap();
        let z = a.allocate(Handle(3), 4, 4).unwrap();
        assert_eq!(z, 0);
        assert!(z + 4 <= y);
    }

    #[test]
    fn exhaustion_and_table_limits_fail_closed() {
        let mut a = GgttAllocator::new(16).unwrap();
        assert_eq!(a.allocate(Handle(1), 16, 1).unwrap(), 0);
        assert_eq!(a.allocate(Handle(2), 1, 1), Err(GgttError::NoSpace));
        assert_eq!(a.stats().rejected, 1);
        let mut b = GgttAllocator::new(MAX_GGTT_RANGES as u32 * 2).unwrap();
        for index in 0..MAX_GGTT_RANGES {
            b.allocate(Handle(index as u32 + 1), 1, 1).unwrap();
        }
        assert_eq!(b.allocate(Handle(999), 1, 1), Err(GgttError::TableFull));
    }

    #[test]
    fn invalid_requests_are_rejected() {
        let mut a = GgttAllocator::new(16).unwrap();
        assert_eq!(a.allocate(Handle(0), 1, 1), Err(GgttError::InvalidSize));
        assert_eq!(a.allocate(Handle(1), 0, 1), Err(GgttError::InvalidSize));
        assert_eq!(a.allocate(Handle(1), 1, 3), Err(GgttError::InvalidSize));
        assert_eq!(a.free(Handle(1), 99), Err(GgttError::NotFound));
        assert!(GgttAllocator::new(0).is_err());
    }

    #[test]
    fn engine_register_offsets_are_explicit() {
        assert_eq!(IntelEngine::Render.ring_tail(), 0x2030);
        assert_eq!(IntelEngine::Blitter.ring_tail(), 0x22030);
        assert!(IntelEngine::Render.is_render());
        assert!(!IntelEngine::Blitter.is_render());
    }
}
