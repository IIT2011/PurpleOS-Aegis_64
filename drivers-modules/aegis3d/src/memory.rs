//! GPU buffer objects, GPU virtual address allocation, quotas and accounting.
//!
//! The manager is deliberately backend-neutral.  It owns address space and
//! bookkeeping; a backend owns the physical pages and DMA mapping.  Every
//! operation is checked against the calling context, so one application can
//! never name another application's buffer.

use crate::abi::{BufferId, Handle, StatusCode};

pub const PAGE_SIZE: u64 = 4096;
pub const MAX_BUFFERS: usize = 256;
pub const MAX_OWNERS: usize = 32;

pub mod usage {
    pub const VERTEX: u32 = 1 << 0;
    pub const INDEX: u32 = 1 << 1;
    pub const UNIFORM: u32 = 1 << 2;
    pub const TEXTURE: u32 = 1 << 3;
    pub const RENDER_TARGET: u32 = 1 << 4;
    pub const DEPTH_TARGET: u32 = 1 << 5;
    pub const TRANSFER_SRC: u32 = 1 << 6;
    pub const TRANSFER_DST: u32 = 1 << 7;
    pub const SHADER_RESOURCE: u32 = 1 << 8;
    pub const HOST_VISIBLE: u32 = 1 << 9;
    pub const DEVICE_LOCAL: u32 = 1 << 10;
    pub const COHERENT: u32 = 1 << 11;
    pub const SECURE: u32 = 1 << 12;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum MemoryClass {
    #[default]
    System = 0,
    Shared = 1,
    DeviceLocal = 2,
    Stolen = 3,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BufferDesc {
    pub size: u64,
    pub alignment: u64,
    pub usage: u32,
    pub memory: MemoryClass,
    pub format: u32,
}

impl BufferDesc {
    pub const fn new(size: u64, usage: u32, memory: MemoryClass) -> Self {
        Self {
            size,
            alignment: PAGE_SIZE,
            usage,
            memory,
            format: 0,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Backing {
    pub cpu_addr: u64,
    pub dma_addr: u64,
    pub bytes: u64,
}

const fn ranges_overlap(a: u64, a_len: u64, b: u64, b_len: u64) -> bool {
    if a_len == 0 || b_len == 0 {
        return false;
    }
    a < b.saturating_add(b_len) && b < a.saturating_add(a_len)
}

impl Backing {
    /// True when either the CPU or the DMA range of two backings intersect.
    /// Two buffer objects must never reference the same physical pages: the
    /// service would otherwise form aliased `&`/`&mut` views of one allocation.
    pub const fn overlaps(&self, other: &Self) -> bool {
        ranges_overlap(self.cpu_addr, self.bytes, other.cpu_addr, other.bytes)
            || ranges_overlap(self.dma_addr, self.bytes, other.dma_addr, other.bytes)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BufferObject {
    pub id: BufferId,
    pub owner: Handle,
    pub gpu_address: u64,
    pub size: u64,
    pub alignment: u64,
    pub usage: u32,
    pub memory: MemoryClass,
    pub format: u32,
    pub backing: Option<Backing>,
    pub map_count: u32,
    pub sequence: u64,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct OwnerUsage {
    owner: Handle,
    bytes: u64,
    buffers: u32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct MemoryConfig {
    pub va_base: u64,
    pub va_size: u64,
    pub max_total_bytes: u64,
    pub max_owner_bytes: u64,
    pub max_owner_buffers: u32,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            va_base: 0x0000_0001_0000_0000,
            va_size: 4 * 1024 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
            max_owner_bytes: 128 * 1024 * 1024,
            max_owner_buffers: 128,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryStats {
    pub buffers: u32,
    pub bytes_allocated: u64,
    pub peak_bytes: u64,
    pub gpu_va_used: u64,
    pub gpu_va_free: u64,
    pub allocations: u64,
    pub frees: u64,
    pub rejected_quota: u64,
    pub rejected_range: u64,
    pub rejected_owner: u64,
}

pub struct GpuMemoryManager {
    config: MemoryConfig,
    buffers: [Option<BufferObject>; MAX_BUFFERS],
    owners: [OwnerUsage; MAX_OWNERS],
    next_id: u32,
    total_bytes: u64,
    peak_bytes: u64,
    va_used: u64,
    allocations: u64,
    frees: u64,
    rejected_quota: u64,
    rejected_range: u64,
    rejected_owner: u64,
    sequence: u64,
}

impl GpuMemoryManager {
    pub fn new(config: MemoryConfig) -> Result<Self, StatusCode> {
        if config.va_size == 0
            || !config.va_base.is_multiple_of(PAGE_SIZE)
            || !config.va_size.is_multiple_of(PAGE_SIZE)
            || config.va_base.checked_add(config.va_size).is_none()
            || config.max_total_bytes == 0
            || config.max_total_bytes > config.va_size
            || config.max_owner_bytes == 0
            || config.max_owner_bytes > config.max_total_bytes
            || config.max_owner_buffers == 0
            || config.max_owner_buffers as usize > MAX_BUFFERS
        {
            return Err(StatusCode::InvalidArgument);
        }
        Ok(Self {
            config,
            buffers: [None; MAX_BUFFERS],
            owners: [OwnerUsage::default(); MAX_OWNERS],
            next_id: 1,
            total_bytes: 0,
            peak_bytes: 0,
            va_used: 0,
            allocations: 0,
            frees: 0,
            rejected_quota: 0,
            rejected_range: 0,
            rejected_owner: 0,
            sequence: 0,
        })
    }

    pub const fn config(&self) -> MemoryConfig {
        self.config
    }

    fn allocate_id(&mut self) -> Option<BufferId> {
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            if candidate != 0 && self.buffers.iter().flatten().all(|b| b.id.0 != candidate) {
                return Some(Handle(candidate));
            }
            if self.next_id == start {
                return None;
            }
        }
    }

    fn owner_usage(&self, owner: Handle) -> OwnerUsage {
        self.owners
            .iter()
            .find(|o| o.owner == owner && o.buffers != 0)
            .copied()
            .unwrap_or(OwnerUsage {
                owner,
                bytes: 0,
                buffers: 0,
            })
    }

    fn record_owner(&mut self, owner: Handle, bytes: u64, buffers_delta: i32) {
        if buffers_delta > 0 {
            if let Some(slot) = self
                .owners
                .iter_mut()
                .find(|o| o.owner == owner && o.buffers != 0)
            {
                slot.bytes = slot.bytes.saturating_add(bytes);
                slot.buffers = slot.buffers.saturating_add(1);
            } else if let Some(slot) = self.owners.iter_mut().find(|o| o.buffers == 0) {
                *slot = OwnerUsage {
                    owner,
                    bytes,
                    buffers: 1,
                };
            }
        } else if buffers_delta < 0 {
            if let Some(slot) = self
                .owners
                .iter_mut()
                .find(|o| o.owner == owner && o.buffers != 0)
            {
                slot.bytes = slot.bytes.saturating_sub(bytes);
                slot.buffers = slot.buffers.saturating_sub(1);
                if slot.buffers == 0 {
                    *slot = OwnerUsage::default();
                }
            }
        }
    }

    fn find_free_va(&self, size: u64, alignment: u64) -> Option<u64> {
        let end = self.config.va_base.checked_add(self.config.va_size)?;
        let mut candidate = align_up(self.config.va_base, alignment)?;
        loop {
            let candidate_end = candidate.checked_add(size)?;
            if candidate_end > end {
                return None;
            }
            let mut bumped = false;
            for buffer in self.buffers.iter().flatten() {
                let b_end = buffer.gpu_address.saturating_add(buffer.size);
                if candidate < b_end && candidate_end > buffer.gpu_address {
                    candidate = align_up(b_end, alignment)?;
                    bumped = true;
                    break;
                }
            }
            if !bumped {
                return Some(candidate);
            }
        }
    }

    pub fn allocate(&mut self, owner: Handle, desc: BufferDesc) -> Result<BufferId, StatusCode> {
        if !owner.is_valid() || desc.size == 0 || desc.usage == 0 {
            return Err(StatusCode::InvalidArgument);
        }
        if desc.alignment != 0 && (!desc.alignment.is_power_of_two() || desc.alignment < PAGE_SIZE)
        {
            return Err(StatusCode::InvalidArgument);
        }
        let alignment = desc.alignment.max(PAGE_SIZE);
        let size = align_up(desc.size, PAGE_SIZE).ok_or(StatusCode::OutOfRange)?;
        let slot = self
            .buffers
            .iter()
            .position(|b| b.is_none())
            .ok_or(StatusCode::OutOfMemory)?;

        let usage = self.owner_usage(owner);
        if usage
            .bytes
            .checked_add(size)
            .is_none_or(|v| v > self.config.max_owner_bytes)
            || usage
                .buffers
                .checked_add(1)
                .is_none_or(|v| v > self.config.max_owner_buffers)
            || self
                .total_bytes
                .checked_add(size)
                .is_none_or(|v| v > self.config.max_total_bytes)
        {
            self.rejected_quota = self.rejected_quota.saturating_add(1);
            return Err(StatusCode::QuotaExceeded);
        }
        // The owner table is the accounting that enforces the per-owner
        // quota.  Never allocate when the usage cannot be recorded: doing so
        // would let the owner exceed its quota untracked.
        if usage.buffers == 0 && !self.owners.iter().any(|o| o.buffers == 0) {
            self.rejected_owner = self.rejected_owner.saturating_add(1);
            return Err(StatusCode::QuotaExceeded);
        }

        let gpu_address = self.find_free_va(size, alignment).ok_or_else(|| {
            self.rejected_range = self.rejected_range.saturating_add(1);
            StatusCode::OutOfRange
        })?;
        let id = self.allocate_id().ok_or(StatusCode::OutOfMemory)?;
        self.sequence = self.sequence.saturating_add(1);
        self.buffers[slot] = Some(BufferObject {
            id,
            owner,
            gpu_address,
            size,
            alignment,
            usage: desc.usage,
            memory: desc.memory,
            format: desc.format,
            backing: None,
            map_count: 0,
            sequence: self.sequence,
        });
        self.total_bytes = self.total_bytes.saturating_add(size);
        self.va_used = self.va_used.saturating_add(size);
        self.peak_bytes = self.peak_bytes.max(self.total_bytes);
        self.allocations = self.allocations.saturating_add(1);
        self.record_owner(owner, size, 1);
        Ok(id)
    }

    pub fn get(&self, owner: Handle, id: BufferId) -> Result<BufferObject, StatusCode> {
        let buffer = self
            .buffers
            .iter()
            .flatten()
            .find(|b| b.id == id)
            .copied()
            .ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(buffer)
    }

    pub fn free(&mut self, owner: Handle, id: BufferId) -> Result<(), StatusCode> {
        let slot = self
            .buffers
            .iter()
            .position(|b| b.is_some_and(|b| b.id == id))
            .ok_or(StatusCode::InvalidHandle)?;
        let buffer = self.buffers[slot].ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if buffer.map_count != 0 {
            return Err(StatusCode::Busy);
        }
        self.buffers[slot] = None;
        self.total_bytes = self.total_bytes.saturating_sub(buffer.size);
        self.va_used = self.va_used.saturating_sub(buffer.size);
        self.frees = self.frees.saturating_add(1);
        self.record_owner(owner, buffer.size, -1);
        Ok(())
    }

    /// Attach kernel-owned DMA memory.  Only the trusted service may call
    /// this; the addresses must be page aligned and cover the buffer.  The
    /// same physical pages may not be attached to two buffer objects.
    pub fn bind_backing(
        &mut self,
        owner: Handle,
        id: BufferId,
        backing: Backing,
    ) -> Result<(), StatusCode> {
        if backing.bytes < 1
            || !backing.bytes.is_multiple_of(PAGE_SIZE)
            || !backing.cpu_addr.is_multiple_of(PAGE_SIZE)
            || !backing.dma_addr.is_multiple_of(PAGE_SIZE)
            || backing.dma_addr.checked_add(backing.bytes).is_none()
            || backing.cpu_addr.checked_add(backing.bytes).is_none()
        {
            return Err(StatusCode::InvalidArgument);
        }
        let slot = self
            .buffers
            .iter()
            .position(|b| b.is_some_and(|b| b.id == id))
            .ok_or(StatusCode::InvalidHandle)?;
        let buffer = self.buffers[slot].ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if buffer.map_count != 0 {
            return Err(StatusCode::Busy);
        }
        if buffer.backing.is_some() {
            return Err(StatusCode::InvalidState);
        }
        if backing.bytes < buffer.size {
            return Err(StatusCode::OutOfRange);
        }
        if self
            .buffers
            .iter()
            .flatten()
            .any(|b| b.backing.is_some_and(|other| backing.overlaps(&other)))
        {
            return Err(StatusCode::InvalidArgument);
        }
        self.buffers[slot]
            .as_mut()
            .ok_or(StatusCode::InvalidHandle)?
            .backing = Some(backing);
        Ok(())
    }

    pub fn unbind_backing(&mut self, owner: Handle, id: BufferId) -> Result<(), StatusCode> {
        let buffer = self
            .buffers
            .iter_mut()
            .flatten()
            .find(|b| b.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if buffer.map_count != 0 {
            return Err(StatusCode::Busy);
        }
        if buffer.backing.take().is_none() {
            return Err(StatusCode::NotMapped);
        }
        Ok(())
    }

    pub fn map(&mut self, owner: Handle, id: BufferId) -> Result<Backing, StatusCode> {
        let buffer = self
            .buffers
            .iter_mut()
            .flatten()
            .find(|b| b.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        let backing = buffer.backing.ok_or(StatusCode::NotMapped)?;
        buffer.map_count = buffer
            .map_count
            .checked_add(1)
            .ok_or(StatusCode::InvalidState)?;
        Ok(backing)
    }

    pub fn unmap(&mut self, owner: Handle, id: BufferId) -> Result<(), StatusCode> {
        let buffer = self
            .buffers
            .iter_mut()
            .flatten()
            .find(|b| b.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if buffer.map_count == 0 {
            return Err(StatusCode::NotMapped);
        }
        buffer.map_count -= 1;
        Ok(())
    }

    pub fn validate_access(
        &mut self,
        owner: Handle,
        id: BufferId,
        offset: u64,
        length: u64,
        write: bool,
    ) -> Result<(), StatusCode> {
        let buffer = self.get(owner, id)?;
        let end = offset.checked_add(length).ok_or(StatusCode::OutOfRange)?;
        if end > buffer.size {
            self.rejected_range = self.rejected_range.saturating_add(1);
            return Err(StatusCode::OutOfRange);
        }
        if write
            && buffer.usage & (usage::TRANSFER_DST | usage::RENDER_TARGET | usage::DEPTH_TARGET)
                == 0
        {
            return Err(StatusCode::PermissionDenied);
        }
        if !write
            && buffer.usage
                & (usage::VERTEX
                    | usage::INDEX
                    | usage::UNIFORM
                    | usage::TEXTURE
                    | usage::SHADER_RESOURCE
                    | usage::TRANSFER_SRC
                    | usage::RENDER_TARGET)
                == 0
        {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(())
    }

    pub fn validate_gpu_range(
        &self,
        owner: Handle,
        address: u64,
        length: u64,
        write: bool,
    ) -> Result<BufferId, StatusCode> {
        let end = address.checked_add(length).ok_or(StatusCode::OutOfRange)?;
        for buffer in self.buffers.iter().flatten() {
            if buffer.owner == owner
                && address >= buffer.gpu_address
                && end <= buffer.gpu_address.saturating_add(buffer.size)
            {
                if write
                    && buffer.usage
                        & (usage::TRANSFER_DST | usage::RENDER_TARGET | usage::DEPTH_TARGET)
                        == 0
                {
                    return Err(StatusCode::PermissionDenied);
                }
                return Ok(buffer.id);
            }
        }
        Err(StatusCode::OutOfRange)
    }

    pub fn translate(&self, owner: Handle, id: BufferId, offset: u64) -> Result<u64, StatusCode> {
        let buffer = self.get(owner, id)?;
        if offset >= buffer.size {
            return Err(StatusCode::OutOfRange);
        }
        let backing = buffer.backing.ok_or(StatusCode::NotMapped)?;
        backing
            .dma_addr
            .checked_add(offset)
            .ok_or(StatusCode::OutOfRange)
    }

    /// Detach the DMA backing of one buffer without freeing the buffer.
    /// The trusted kernel adapter owns the physical pages and must release
    /// them after this call.
    pub fn take_backing(&mut self, owner: Handle, id: BufferId) -> Result<Backing, StatusCode> {
        let buffer = self
            .buffers
            .iter_mut()
            .flatten()
            .find(|b| b.id == id)
            .ok_or(StatusCode::InvalidHandle)?;
        if buffer.owner != owner {
            return Err(StatusCode::PermissionDenied);
        }
        if buffer.map_count != 0 {
            return Err(StatusCode::Busy);
        }
        buffer.backing.take().ok_or(StatusCode::NotMapped)
    }

    /// Number of DMA backings still attached to buffers of `owner`.
    pub fn owner_backing_count(&self, owner: Handle) -> usize {
        self.buffers
            .iter()
            .flatten()
            .filter(|b| b.owner == owner && b.backing.is_some())
            .count()
    }

    /// Revoke mappings and detach every backing owned by a terminating
    /// context.  The caller must free the returned DMA pages afterwards.
    pub fn collect_owner_backings(
        &mut self,
        owner: Handle,
        out: &mut [Backing],
    ) -> Result<usize, StatusCode> {
        let count = self
            .buffers
            .iter()
            .flatten()
            .filter(|b| b.owner == owner && b.backing.is_some())
            .count();
        if count > out.len() {
            return Err(StatusCode::OutOfMemory);
        }
        let mut written = 0;
        for buffer in self.buffers.iter_mut().flatten() {
            if buffer.owner != owner {
                continue;
            }
            // A terminating context cannot keep user mappings alive.
            buffer.map_count = 0;
            if let Some(backing) = buffer.backing.take() {
                out[written] = backing;
                written += 1;
            }
        }
        Ok(written)
    }

    /// Forcibly release every buffer owned by a terminating context.
    /// Mappings are revoked first; the caller must have already stopped the
    /// context's queues.  Buffers that still carry a DMA backing are kept:
    /// the physical pages belong to the trusted adapter and are only detached
    /// by [`Self::collect_owner_backings`], so they can never be dropped
    /// silently.  Returns the number of released buffers.
    pub fn release_owner(&mut self, owner: Handle) -> u32 {
        let mut released = 0;
        for slot in 0..MAX_BUFFERS {
            let Some(mut buffer) = self.buffers[slot] else {
                continue;
            };
            if buffer.owner != owner {
                continue;
            }
            if buffer.backing.is_some() {
                continue;
            }
            buffer.map_count = 0;
            self.buffers[slot] = None;
            self.total_bytes = self.total_bytes.saturating_sub(buffer.size);
            self.va_used = self.va_used.saturating_sub(buffer.size);
            self.frees = self.frees.saturating_add(1);
            self.record_owner(owner, buffer.size, -1);
            released += 1;
        }
        released
    }

    pub fn stats(&self) -> MemoryStats {
        MemoryStats {
            buffers: self.buffers.iter().flatten().count() as u32,
            bytes_allocated: self.total_bytes,
            peak_bytes: self.peak_bytes,
            gpu_va_used: self.va_used,
            gpu_va_free: self.config.va_size.saturating_sub(self.va_used),
            allocations: self.allocations,
            frees: self.frees,
            rejected_quota: self.rejected_quota,
            rejected_range: self.rejected_range,
            rejected_owner: self.rejected_owner,
        }
    }

    pub fn owner_bytes(&self, owner: Handle) -> u64 {
        self.owner_usage(owner).bytes
    }

    pub fn owner_buffers(&self, owner: Handle) -> u32 {
        self.owner_usage(owner).buffers
    }
}

pub fn align_up(value: u64, alignment: u64) -> Option<u64> {
    if alignment == 0 || !alignment.is_power_of_two() {
        return None;
    }
    let mask = alignment - 1;
    value.checked_add(mask).map(|v| v & !mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Handle = Handle(1);
    const B: Handle = Handle(2);

    fn manager() -> GpuMemoryManager {
        GpuMemoryManager::new(MemoryConfig {
            va_base: 0x1000_0000,
            va_size: 64 * 1024 * 1024,
            max_total_bytes: 16 * 1024 * 1024,
            max_owner_bytes: 8 * 1024 * 1024,
            max_owner_buffers: 8,
        })
        .unwrap()
    }

    fn desc(size: u64, usage: u32) -> BufferDesc {
        BufferDesc::new(size, usage, MemoryClass::Shared)
    }

    #[test]
    fn allocation_is_page_aligned_and_non_overlapping() {
        let mut m = manager();
        let a = m.allocate(A, desc(100, usage::VERTEX)).unwrap();
        let b = m.allocate(A, desc(4096, usage::TEXTURE)).unwrap();
        let ab = m.get(A, a).unwrap();
        let bb = m.get(A, b).unwrap();
        assert_eq!(ab.size, PAGE_SIZE);
        assert_eq!(ab.gpu_address % PAGE_SIZE, 0);
        assert_ne!(ab.gpu_address, bb.gpu_address);
        assert!(
            ab.gpu_address + ab.size <= bb.gpu_address
                || bb.gpu_address + bb.size <= ab.gpu_address
        );
    }

    #[test]
    fn owner_isolation_is_enforced() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        assert_eq!(m.get(B, a), Err(StatusCode::PermissionDenied));
        assert_eq!(m.free(B, a), Err(StatusCode::PermissionDenied));
        assert_eq!(m.map(B, a), Err(StatusCode::PermissionDenied));
    }

    #[test]
    fn quota_is_per_owner_and_global() {
        let mut m = manager();
        for _ in 0..2 {
            m.allocate(A, desc(4 * 1024 * 1024, usage::VERTEX)).unwrap();
        }
        assert_eq!(
            m.allocate(A, desc(4096, usage::VERTEX)),
            Err(StatusCode::QuotaExceeded)
        );
        // B still has its own quota.
        assert!(m.allocate(B, desc(4096, usage::VERTEX)).is_ok());
    }

    #[test]
    fn buffer_slots_are_not_leaked() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        m.free(A, a).unwrap();
        assert_eq!(m.stats().buffers, 0);
        assert_eq!(m.stats().bytes_allocated, 0);
        let b = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn backing_requires_alignment_and_owner() {
        let mut m = manager();
        let a = m.allocate(A, desc(8192, usage::VERTEX)).unwrap();
        let bad = Backing {
            cpu_addr: 0x1001,
            dma_addr: 0x2000,
            bytes: 8192,
        };
        assert_eq!(m.bind_backing(A, a, bad), Err(StatusCode::InvalidArgument));
        let good = Backing {
            cpu_addr: 0x1000,
            dma_addr: 0x2000,
            bytes: 8192,
        };
        assert_eq!(
            m.bind_backing(B, a, good),
            Err(StatusCode::PermissionDenied)
        );
        assert_eq!(m.bind_backing(A, a, good), Ok(()));
        assert_eq!(m.translate(A, a, 0x100), Ok(0x2100));
        assert_eq!(m.map(A, a), Ok(good));
        assert_eq!(m.bind_backing(A, a, good), Err(StatusCode::Busy));
        m.unmap(A, a).unwrap();
        m.unbind_backing(A, a).unwrap();
    }

    #[test]
    fn bounds_checks_do_not_wrap() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::TRANSFER_DST)).unwrap();
        assert_eq!(
            m.validate_access(A, a, u64::MAX, 2, true),
            Err(StatusCode::OutOfRange)
        );
        assert_eq!(m.validate_access(A, a, 0, 4096, true), Ok(()));
        assert_eq!(
            m.validate_access(A, a, 4096, 1, true),
            Err(StatusCode::OutOfRange)
        );
    }

    #[test]
    fn read_only_buffers_reject_writes() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        assert_eq!(
            m.validate_access(A, a, 0, 16, true),
            Err(StatusCode::PermissionDenied)
        );
        assert_eq!(m.validate_access(A, a, 0, 16, false), Ok(()));
    }

    #[test]
    fn gpu_range_lookup_checks_owner_and_bounds() {
        let mut m = manager();
        let a = m.allocate(A, desc(8192, usage::RENDER_TARGET)).unwrap();
        let obj = m.get(A, a).unwrap();
        assert_eq!(
            m.validate_gpu_range(A, obj.gpu_address + 4096, 4096, true),
            Ok(a)
        );
        assert_eq!(
            m.validate_gpu_range(B, obj.gpu_address, 16, false),
            Err(StatusCode::OutOfRange)
        );
        assert_eq!(
            m.validate_gpu_range(A, obj.gpu_address + 8192, 1, true),
            Err(StatusCode::OutOfRange)
        );
    }

    #[test]
    fn bad_configurations_are_rejected() {
        assert!(GpuMemoryManager::new(MemoryConfig {
            va_size: 0,
            ..MemoryConfig::default()
        })
        .is_err());
        assert!(GpuMemoryManager::new(MemoryConfig {
            va_base: 3,
            ..MemoryConfig::default()
        })
        .is_err());
        let max_total_bytes = MemoryConfig::default().max_total_bytes;
        assert!(GpuMemoryManager::new(MemoryConfig {
            max_owner_bytes: max_total_bytes + 1,
            ..MemoryConfig::default()
        })
        .is_err());
    }

    #[test]
    fn one_dma_region_cannot_be_bound_twice() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        let b = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        let wide = Backing {
            cpu_addr: 0x10_0000,
            dma_addr: 0x20_0000,
            bytes: 8192,
        };
        assert_eq!(m.bind_backing(A, a, wide), Ok(()));
        assert_eq!(
            m.bind_backing(
                A,
                b,
                Backing {
                    cpu_addr: 0x10_1000,
                    dma_addr: 0x20_1000,
                    bytes: 4096,
                }
            ),
            Err(StatusCode::InvalidArgument)
        );
        assert_eq!(
            m.bind_backing(
                A,
                b,
                Backing {
                    cpu_addr: 0x10_2000,
                    dma_addr: 0x20_2000,
                    bytes: 4096,
                }
            ),
            Ok(())
        );
    }

    #[test]
    fn exhausted_owner_table_cannot_bypass_quota() {
        let mut m = manager();
        for owner in 1..=MAX_OWNERS as u32 {
            m.allocate(Handle(owner), desc(4096, usage::VERTEX))
                .unwrap();
        }
        let extra = Handle(MAX_OWNERS as u32 + 1);
        assert_eq!(
            m.allocate(extra, desc(4096, usage::VERTEX)),
            Err(StatusCode::QuotaExceeded)
        );
        assert_eq!(m.owner_bytes(extra), 0);
        assert_eq!(m.owner_buffers(extra), 0);
    }

    #[test]
    fn release_owner_keeps_backings_for_collection() {
        let mut m = manager();
        let a = m.allocate(A, desc(4096, usage::VERTEX)).unwrap();
        let backing = Backing {
            cpu_addr: 0x30_0000,
            dma_addr: 0x40_0000,
            bytes: 4096,
        };
        m.bind_backing(A, a, backing).unwrap();
        assert_eq!(m.release_owner(A), 0);
        assert_eq!(m.owner_backing_count(A), 1);
        let mut out = [Backing::default(); 2];
        assert_eq!(m.collect_owner_backings(A, &mut out), Ok(1));
        assert_eq!(out[0], backing);
        assert_eq!(m.release_owner(A), 1);
        assert_eq!(m.stats().buffers, 0);
    }
}
