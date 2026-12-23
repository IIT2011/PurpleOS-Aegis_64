//! Qualcomm Adreno architecture model.
//!
//! Public information establishes that Adreno 620 is an A6xx-generation GPU
//! in the Snapdragon 765 family and that A6xx bring-up depends on the GPU
//! Management Unit (GMU) firmware, SMMU translation, clocks and power
//! resources.  Register sequences, firmware loading and shader instruction
//! encoding are *not* guessed here.  This module provides the independent
//! command framing, ring discipline, lifecycle gating and honest capability
//! reporting that do not require those missing pieces.

use crate::capability::{Capabilities, DeviceClass, DeviceIdentity, Vendor};
use crate::driver::{AccelerationLevel, BackendKind, BackendStatus};

pub const QUALCOMM_VENDOR_ID: u16 = 0x5143;
pub const ADRENO_620_NAME: &str = "Adreno 620";
pub const SNAPDRAGON_765: &str = "Snapdragon 765";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum AdrenoGeneration {
    A5xx = 5,
    A6xx = 6,
    A7xx = 7,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdrenoDevice {
    pub name: &'static str,
    pub soc: &'static str,
    pub generation: AdrenoGeneration,
    /// GPU identity is read from the GPU ID register on real hardware.  Zero
    /// means "not yet read", never a guessed chip ID.
    pub gpu_id: u32,
    pub has_gmu: bool,
    pub has_smmu: bool,
}

pub const ADRENO_620: AdrenoDevice = AdrenoDevice {
    name: ADRENO_620_NAME,
    soc: SNAPDRAGON_765,
    generation: AdrenoGeneration::A6xx,
    gpu_id: 0,
    has_gmu: true,
    has_smmu: true,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AdrenoBlockReason {
    NoPlatformDevice,
    NoRegisters,
    NoClockControl,
    NoPowerControl,
    NoSmmu,
    NoGmuFirmware,
    FirmwareAuthenticationFailed,
    UnsupportedPlatform,
}

impl AdrenoBlockReason {
    pub const fn text(self) -> &'static str {
        match self {
            Self::NoPlatformDevice => "Adreno platform device not discovered",
            Self::NoRegisters => "GPU register aperture unavailable",
            Self::NoClockControl => "GPU clock controller unavailable",
            Self::NoPowerControl => "GPU power domain unavailable",
            Self::NoSmmu => "SMMU not configured for the GPU",
            Self::NoGmuFirmware => "GMU firmware not available",
            Self::FirmwareAuthenticationFailed => "GMU firmware failed authentication",
            Self::UnsupportedPlatform => "platform is not a supported Aegis64 target",
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AdrenoBringupEvidence {
    pub platform_device: bool,
    pub registers_mapped: bool,
    pub clocks_enabled: bool,
    pub power_enabled: bool,
    pub smmu_configured: bool,
    pub gmu_firmware_loaded: bool,
    pub gmu_firmware_authenticated: bool,
    pub gpu_id_verified: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AdrenoBringup {
    Blocked(AdrenoBlockReason),
    RingBringupPermitted,
}

/// Decide whether the minimum prerequisites for touching the command ring
/// are present.  This never claims shader execution.
pub fn evaluate_bringup(evidence: AdrenoBringupEvidence) -> AdrenoBringup {
    if !evidence.platform_device {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoPlatformDevice);
    }
    if !evidence.registers_mapped {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoRegisters);
    }
    if !evidence.power_enabled {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoPowerControl);
    }
    if !evidence.clocks_enabled {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoClockControl);
    }
    if !evidence.smmu_configured {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoSmmu);
    }
    if !evidence.gmu_firmware_loaded {
        return AdrenoBringup::Blocked(AdrenoBlockReason::NoGmuFirmware);
    }
    if !evidence.gmu_firmware_authenticated {
        return AdrenoBringup::Blocked(AdrenoBlockReason::FirmwareAuthenticationFailed);
    }
    if !evidence.gpu_id_verified {
        return AdrenoBringup::Blocked(AdrenoBlockReason::UnsupportedPlatform);
    }
    AdrenoBringup::RingBringupPermitted
}

/// No Adreno feature is advertised until a real command stream executes and
/// its output is verified on the device.
pub fn capabilities(device: AdrenoDevice, gpu_id_verified: bool) -> Capabilities {
    let identity = DeviceIdentity {
        vendor_id: 0,
        device_id: 0,
        vendor: Vendor::Qualcomm,
        class: DeviceClass::Integrated,
        generation: device.generation as u16,
        revision: 0,
        reserved: 0,
    };
    if !gpu_id_verified {
        return Capabilities::unverified(identity);
    }
    Capabilities::unverified(identity)
}

pub fn backend_status(device: AdrenoDevice, evidence: AdrenoBringupEvidence) -> BackendStatus {
    let capabilities = capabilities(device, evidence.gpu_id_verified);
    match evaluate_bringup(evidence) {
        AdrenoBringup::Blocked(reason) => BackendStatus {
            kind: BackendKind::Adreno,
            level: AccelerationLevel::None,
            initialized: false,
            capabilities,
            reason: reason.text(),
        },
        AdrenoBringup::RingBringupPermitted => BackendStatus {
            kind: BackendKind::Adreno,
            level: AccelerationLevel::None,
            initialized: true,
            capabilities,
            reason: "Adreno ring prerequisites present; shader/3D path not verified",
        },
    }
}

/// A discovered Adreno platform device.
///
/// The register aperture and interrupt are provided by platform firmware
/// (device tree or equivalent); this type only validates them.  Register
/// offsets *inside* the aperture are not invented here.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdrenoPlatformDevice {
    pub reg_base: usize,
    pub reg_size: usize,
    pub irq: u32,
}

impl AdrenoPlatformDevice {
    /// Reject an aperture that cannot be a real MMIO mapping.
    pub const fn new(reg_base: usize, reg_size: usize, irq: u32) -> Option<Self> {
        if reg_base == 0 || reg_base % 4096 != 0 || reg_size < 4096 {
            return None;
        }
        Some(Self {
            reg_base,
            reg_size,
            irq,
        })
    }
}

/// Probe evidence collected by the platform owner.
///
/// Every field defaults to "not established": a discovered platform device is
/// necessary but never sufficient for acceleration.  The kernel adapter owns
/// an instance of this and only board/firmware code may populate it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AdrenoProbe {
    pub platform: Option<AdrenoPlatformDevice>,
    pub registers_mapped: bool,
    pub clocks_enabled: bool,
    pub power_enabled: bool,
    pub smmu_configured: bool,
    pub gmu_firmware_loaded: bool,
    pub gmu_firmware_authenticated: bool,
    pub gpu_id_verified: bool,
}

impl AdrenoProbe {
    /// No Adreno platform device has been discovered.
    pub const ABSENT: Self = Self {
        platform: None,
        registers_mapped: false,
        clocks_enabled: false,
        power_enabled: false,
        smmu_configured: false,
        gmu_firmware_loaded: false,
        gmu_firmware_authenticated: false,
        gpu_id_verified: false,
    };

    /// A device must have been discovered before Adreno is a candidate at all.
    pub const fn is_candidate(&self) -> bool {
        self.platform.is_some()
    }

    pub const fn evidence(&self) -> AdrenoBringupEvidence {
        AdrenoBringupEvidence {
            platform_device: self.platform.is_some(),
            registers_mapped: self.registers_mapped,
            clocks_enabled: self.clocks_enabled,
            power_enabled: self.power_enabled,
            smmu_configured: self.smmu_configured,
            gmu_firmware_loaded: self.gmu_firmware_loaded,
            gmu_firmware_authenticated: self.gmu_firmware_authenticated,
            gpu_id_verified: self.gpu_id_verified,
        }
    }

    /// Honest backend status.  This never reports hardware acceleration: the
    /// best outcome is a permitted ring with zero advertised features.
    pub fn status(&self) -> BackendStatus {
        backend_status(ADRENO_620, self.evidence())
    }
}

pub const PM4_TYPE4: u32 = 4;
pub const PM4_TYPE7: u32 = 7;
pub const PM4_HEADER_SHIFT: u32 = 28;
pub const PM4_COUNT_SHIFT: u32 = 16;
pub const PM4_MAX_PAYLOAD: u16 = 0x0fff;

/// Adreno PM4 type-7 packet header.  Opcode numbers come from the target's
/// public command-stream documentation; this helper only frames them.
pub const fn pm4_type7_header(opcode: u16, payload_dwords: u16) -> Option<u32> {
    if payload_dwords > PM4_MAX_PAYLOAD || opcode > 0xff {
        return None;
    }
    Some(
        (PM4_TYPE7 << PM4_HEADER_SHIFT)
            | ((payload_dwords as u32) << PM4_COUNT_SHIFT)
            | opcode as u32,
    )
}

/// Adreno PM4 type-4 packet header (register write form).
pub const fn pm4_type4_header(opcode: u16, payload_dwords: u16) -> Option<u32> {
    if payload_dwords > PM4_MAX_PAYLOAD || opcode > 0xff {
        return None;
    }
    Some(
        (PM4_TYPE4 << PM4_HEADER_SHIFT)
            | ((payload_dwords as u32) << PM4_COUNT_SHIFT)
            | opcode as u32,
    )
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AdrenoError {
    PacketTooLarge,
    RingOverflow,
    RingMisaligned,
    InvalidRingSize,
    InvalidTransition,
    PayloadMismatch,
}

pub struct Pm4Builder<const N: usize> {
    words: [u32; N],
    len: usize,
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

    fn push(&mut self, word: u32) -> Result<(), AdrenoError> {
        if self.len >= N {
            return Err(AdrenoError::RingOverflow);
        }
        self.words[self.len] = word;
        self.len += 1;
        Ok(())
    }

    pub fn type7(&mut self, opcode: u16, payload: &[u32]) -> Result<(), AdrenoError> {
        if payload.len() > PM4_MAX_PAYLOAD as usize {
            return Err(AdrenoError::PacketTooLarge);
        }
        let header =
            pm4_type7_header(opcode, payload.len() as u16).ok_or(AdrenoError::PacketTooLarge)?;
        let needed = self
            .len
            .checked_add(1)
            .and_then(|value| value.checked_add(payload.len()))
            .ok_or(AdrenoError::RingOverflow)?;
        if needed > N {
            return Err(AdrenoError::RingOverflow);
        }
        self.push(header)?;
        for word in payload {
            self.push(*word)?;
        }
        Ok(())
    }

    pub fn type4(&mut self, opcode: u16, payload: &[u32]) -> Result<(), AdrenoError> {
        if payload.len() > PM4_MAX_PAYLOAD as usize {
            return Err(AdrenoError::PacketTooLarge);
        }
        let header =
            pm4_type4_header(opcode, payload.len() as u16).ok_or(AdrenoError::PacketTooLarge)?;
        let needed = self
            .len
            .checked_add(1)
            .and_then(|value| value.checked_add(payload.len()))
            .ok_or(AdrenoError::RingOverflow)?;
        if needed > N {
            return Err(AdrenoError::RingOverflow);
        }
        self.push(header)?;
        for word in payload {
            self.push(*word)?;
        }
        Ok(())
    }

    pub fn words(&self) -> &[u32] {
        &self.words[..self.len]
    }
}

impl<const N: usize> Default for Pm4Builder<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct AdrenoRingCursor {
    size: u32,
    head: u32,
    tail: u32,
    used: u32,
}

impl AdrenoRingCursor {
    pub fn new(size: u32) -> Result<Self, AdrenoError> {
        if size < 4096 || !size.is_power_of_two() {
            return Err(AdrenoError::InvalidRingSize);
        }
        Ok(Self {
            size,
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

    /// Free space in bytes, tracked explicitly so a full ring is not
    /// mistaken for an empty one when head == tail.
    pub const fn free(&self) -> u32 {
        self.size - self.used
    }

    pub fn commit(&mut self, bytes: u32) -> Result<u32, AdrenoError> {
        if !bytes.is_multiple_of(4) {
            return Err(AdrenoError::RingMisaligned);
        }
        if bytes > self.free() {
            return Err(AdrenoError::RingOverflow);
        }
        self.tail = (self.tail + bytes) % self.size;
        self.used += bytes;
        Ok(self.tail)
    }

    pub fn retire(&mut self, bytes: u32) -> Result<u32, AdrenoError> {
        if !bytes.is_multiple_of(4) {
            return Err(AdrenoError::RingMisaligned);
        }
        if bytes > self.used {
            return Err(AdrenoError::RingOverflow);
        }
        self.head = (self.head + bytes) % self.size;
        self.used -= bytes;
        Ok(self.head)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AdrenoPowerState {
    Off = 0,
    PowerOn = 1,
    ClocksOn = 2,
    GmuBooted = 3,
    RingReady = 4,
    Hung = 5,
}

impl AdrenoPowerState {
    pub const fn can_transition(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Off, Self::PowerOn)
                | (Self::PowerOn, Self::ClocksOn)
                | (Self::ClocksOn, Self::GmuBooted)
                | (Self::GmuBooted, Self::RingReady)
                | (Self::RingReady, Self::Hung)
                | (Self::Hung, Self::Off)
                | (_, Self::Off)
        )
    }

    pub fn transition(&mut self, next: Self) -> Result<(), AdrenoError> {
        if !self.can_transition(next) {
            return Err(AdrenoError::InvalidTransition);
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pm4_headers_have_the_right_type_and_count() {
        let h = pm4_type7_header(0x2d, 3).unwrap();
        assert_eq!(h >> 28, PM4_TYPE7);
        assert_eq!((h >> 16) & 0x0fff, 3);
        assert_eq!(h & 0xff, 0x2d);
        let h4 = pm4_type4_header(0x10, 2).unwrap();
        assert_eq!(h4 >> 28, PM4_TYPE4);
        assert_eq!(pm4_type7_header(0x10, PM4_MAX_PAYLOAD + 1), None);
        assert_eq!(pm4_type7_header(0x100, 0), None);
    }

    #[test]
    fn pm4_builder_frames_payload_without_inventing_opcodes() {
        let mut b = Pm4Builder::<8>::new();
        b.type7(0x2d, &[1, 2, 3]).unwrap();
        b.type4(0x10, &[0xdead]).unwrap();
        let words = b.words();
        assert_eq!(words.len(), 6);
        assert_eq!(words[0], pm4_type7_header(0x2d, 3).unwrap());
        assert_eq!(&words[1..4], &[1, 2, 3]);
        assert_eq!(words[4], pm4_type4_header(0x10, 1).unwrap());
        assert_eq!(words[5], 0xdead);
    }

    #[test]
    fn pm4_builder_rejects_overflow() {
        let mut b = Pm4Builder::<2>::new();
        assert_eq!(b.type7(0x2d, &[1, 2]), Err(AdrenoError::RingOverflow));
        assert_eq!(b.len(), 0); // packet writes are atomic
    }

    #[test]
    fn ring_wraps_and_refuses_oversubscription() {
        let mut r = AdrenoRingCursor::new(4096).unwrap();
        assert_eq!(r.commit(4092).unwrap(), 4092);
        assert_eq!(r.commit(8), Err(AdrenoError::RingOverflow));
        r.retire(4092).unwrap();
        assert_eq!(r.commit(4).unwrap(), 0);
        assert!(AdrenoRingCursor::new(100).is_err());
    }

    #[test]
    fn bringup_is_blocked_without_firmware_and_smmu() {
        let evidence = AdrenoBringupEvidence {
            platform_device: true,
            registers_mapped: true,
            clocks_enabled: true,
            power_enabled: true,
            ..AdrenoBringupEvidence::default()
        };
        assert_eq!(
            evaluate_bringup(evidence),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoSmmu)
        );
        let evidence = AdrenoBringupEvidence {
            smmu_configured: true,
            ..evidence
        };
        assert_eq!(
            evaluate_bringup(evidence),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoGmuFirmware)
        );
        let evidence = AdrenoBringupEvidence {
            gmu_firmware_loaded: true,
            ..evidence
        };
        assert_eq!(
            evaluate_bringup(evidence),
            AdrenoBringup::Blocked(AdrenoBlockReason::FirmwareAuthenticationFailed)
        );
    }

    #[test]
    fn ring_prerequisites_do_not_advertise_3d() {
        let evidence = AdrenoBringupEvidence {
            platform_device: true,
            registers_mapped: true,
            clocks_enabled: true,
            power_enabled: true,
            smmu_configured: true,
            gmu_firmware_loaded: true,
            gmu_firmware_authenticated: true,
            gpu_id_verified: true,
        };
        assert_eq!(
            evaluate_bringup(evidence),
            AdrenoBringup::RingBringupPermitted
        );
        let status = backend_status(ADRENO_620, evidence);
        assert_eq!(status.level, AccelerationLevel::None);
        assert!(!status.hardware_accelerated());
        assert_eq!(status.capabilities.features, 0);
    }

    #[test]
    fn missing_platform_is_the_first_blocker() {
        assert_eq!(
            evaluate_bringup(AdrenoBringupEvidence::default()),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoPlatformDevice)
        );
        assert_eq!(ADRENO_620.generation, AdrenoGeneration::A6xx);
        assert_eq!(ADRENO_620.gpu_id, 0); // never guessed
    }

    #[test]
    fn platform_aperture_is_validated() {
        assert!(AdrenoPlatformDevice::new(0, 0x10000, 0).is_none());
        assert!(AdrenoPlatformDevice::new(0x1000, 0x800, 0).is_none());
        assert!(AdrenoPlatformDevice::new(0x1234, 0x10000, 0).is_none());
        let dev = AdrenoPlatformDevice::new(0x0a00_0000, 0x10000, 43).unwrap();
        assert_eq!(dev.reg_base, 0x0a00_0000);
        assert_eq!(dev.irq, 43);
    }

    #[test]
    fn absent_platform_is_not_a_candidate() {
        let probe = AdrenoProbe::ABSENT;
        assert!(!probe.is_candidate());
        let status = probe.status();
        assert_eq!(status.kind, BackendKind::Adreno);
        assert_eq!(status.level, AccelerationLevel::None);
        assert!(!status.initialized);
        assert!(!status.hardware_accelerated());
        assert_eq!(status.reason, AdrenoBlockReason::NoPlatformDevice.text());
    }

    #[test]
    fn discovered_platform_reports_the_next_blocker_in_order() {
        let dev = AdrenoPlatformDevice::new(0x0a00_0000, 0x10000, 43).unwrap();
        let probe = AdrenoProbe {
            platform: Some(dev),
            ..AdrenoProbe::ABSENT
        };
        assert!(probe.is_candidate());
        assert_eq!(
            evaluate_bringup(probe.evidence()),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoRegisters)
        );
        let mapped = AdrenoProbe {
            registers_mapped: true,
            ..probe
        };
        assert_eq!(
            evaluate_bringup(mapped.evidence()),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoPowerControl)
        );
        let powered = AdrenoProbe {
            power_enabled: true,
            ..mapped
        };
        assert_eq!(
            evaluate_bringup(powered.evidence()),
            AdrenoBringup::Blocked(AdrenoBlockReason::NoClockControl)
        );
    }

    #[test]
    fn full_probe_evidence_still_advertises_no_acceleration() {
        let probe = AdrenoProbe {
            platform: AdrenoPlatformDevice::new(0x0a00_0000, 0x10000, 43),
            registers_mapped: true,
            clocks_enabled: true,
            power_enabled: true,
            smmu_configured: true,
            gmu_firmware_loaded: true,
            gmu_firmware_authenticated: true,
            gpu_id_verified: true,
        };
        assert_eq!(
            evaluate_bringup(probe.evidence()),
            AdrenoBringup::RingBringupPermitted
        );
        let status = probe.status();
        assert_eq!(status.kind, BackendKind::Adreno);
        assert_eq!(status.level, AccelerationLevel::None);
        assert!(!status.hardware_accelerated());
        assert_eq!(status.capabilities.features, 0);
        assert_eq!(status.capabilities.identity.vendor, Vendor::Qualcomm);
    }

    #[test]
    fn power_state_machine_rejects_shortcuts() {
        let mut p = AdrenoPowerState::Off;
        assert_eq!(
            p.transition(AdrenoPowerState::RingReady),
            Err(AdrenoError::InvalidTransition)
        );
        p.transition(AdrenoPowerState::PowerOn).unwrap();
        p.transition(AdrenoPowerState::ClocksOn).unwrap();
        p.transition(AdrenoPowerState::GmuBooted).unwrap();
        p.transition(AdrenoPowerState::RingReady).unwrap();
        p.transition(AdrenoPowerState::Off).unwrap();
    }
}

/* =========================================================================
 * Command queue
 * ========================================================================= */

pub const ADRENO_RING_WORDS: usize = 1024;
pub const ADRENO_MAX_FENCES: usize = 16;

/// Hardware-facing operations of a command processor.  A real backend maps
/// these to the GPU's ring registers and hardware fence; the queue logic below
/// is independent of undocumented register offsets.
pub trait AdrenoCommandDevice {
    fn write_ring(&mut self, offset_words: u32, words: &[u32]);
    fn kick(&mut self, tail_words: u32);
    fn completed_batches(&mut self) -> u32;
    fn reset(&mut self) -> bool;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AdrenoQueueState {
    Ready = 0,
    Hung = 1,
    Lost = 2,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AdrenoFenceState {
    Pending = 0,
    Completed = 1,
    TimedOut = 2,
    Faulted = 3,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AdrenoFence {
    pub id: u32,
    pub sequence: u32,
    pub state: AdrenoFenceState,
    pub submitted_tick: u64,
    pub timeout_ticks: u64,
    /// Ring tail produced by this batch; the head advances here on
    /// completion.
    pub ring_tail: u32,
}

/// Wrap-aware "`completed` is at or after `sequence`" comparison for the
/// 32-bit GPU sequence counter.  A plain `>=` would either complete fresh
/// fences immediately after a wrap or leave old ones pending forever.
fn sequence_reached(completed: u32, sequence: u32) -> bool {
    completed.wrapping_sub(sequence) < (1 << 31)
}

pub struct AdrenoQueue<D: AdrenoCommandDevice> {
    device: D,
    ring: [u32; ADRENO_RING_WORDS],
    head: u32,
    tail: u32,
    used_words: u32,
    fences: [Option<AdrenoFence>; ADRENO_MAX_FENCES],
    next_fence: u32,
    next_sequence: u32,
    state: AdrenoQueueState,
    submitted: u64,
    completed: u64,
    timed_out: u64,
}

impl<D: AdrenoCommandDevice> AdrenoQueue<D> {
    pub fn new(device: D) -> Self {
        Self {
            device,
            ring: [0; ADRENO_RING_WORDS],
            head: 0,
            tail: 0,
            used_words: 0,
            fences: [None; ADRENO_MAX_FENCES],
            next_fence: 1,
            next_sequence: 1,
            state: AdrenoQueueState::Ready,
            submitted: 0,
            completed: 0,
            timed_out: 0,
        }
    }

    pub const fn state(&self) -> AdrenoQueueState {
        self.state
    }

    pub const fn head(&self) -> u32 {
        self.head
    }

    pub const fn tail(&self) -> u32 {
        self.tail
    }

    pub const fn submitted(&self) -> u64 {
        self.submitted
    }

    pub const fn completed(&self) -> u64 {
        self.completed
    }

    pub const fn timed_out(&self) -> u64 {
        self.timed_out
    }

    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    fn used(&self) -> u32 {
        self.used_words
    }

    fn free(&self) -> u32 {
        ADRENO_RING_WORDS as u32 - self.used()
    }

    pub fn fence(&self, id: u32) -> Option<AdrenoFence> {
        self.fences.iter().flatten().find(|f| f.id == id).copied()
    }

    /// Submit a fully framed PM4 packet.  A wrap inserts type-0 NOP padding.
    pub fn submit(
        &mut self,
        packet: &[u32],
        tick: u64,
        timeout_ticks: u64,
    ) -> Result<u32, AdrenoError> {
        if self.state != AdrenoQueueState::Ready {
            return Err(AdrenoError::InvalidTransition);
        }
        if packet.is_empty() || timeout_ticks == 0 {
            return Err(AdrenoError::PacketTooLarge);
        }
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_none())
            .ok_or(AdrenoError::RingOverflow)?;
        if packet.len() > ADRENO_RING_WORDS {
            return Err(AdrenoError::PacketTooLarge);
        }
        let tail = self.tail as usize;
        let to_end = ADRENO_RING_WORDS - tail;
        let padding = if packet.len() > to_end { to_end } else { 0 };
        let needed = padding + packet.len();
        if needed as u32 > self.free() {
            return Err(AdrenoError::RingOverflow);
        }
        if padding != 0 {
            for word in &mut self.ring[tail..] {
                *word = 0; // PM4 type-0 NOP
            }
            self.device.write_ring(tail as u32, &self.ring[tail..]);
            self.tail = 0;
        }
        let start = self.tail as usize;
        self.ring[start..start + packet.len()].copy_from_slice(packet);
        self.device.write_ring(start as u32, packet);
        self.tail = ((start + packet.len()) % ADRENO_RING_WORDS) as u32;
        self.used_words = self
            .used_words
            .saturating_add(padding as u32)
            .saturating_add(packet.len() as u32);
        self.device.kick(self.tail);

        let id = self.next_fence;
        self.next_fence = self.next_fence.wrapping_add(1).max(1);
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1).max(1);
        self.fences[slot] = Some(AdrenoFence {
            id,
            sequence,
            state: AdrenoFenceState::Pending,
            submitted_tick: tick,
            timeout_ticks,
            ring_tail: self.tail,
        });
        self.submitted = self.submitted.saturating_add(1);
        Ok(id)
    }

    /// Poll without busy-waiting.  The caller decides when to check again.
    pub fn poll(&mut self, id: u32, tick: u64) -> Result<AdrenoFenceState, AdrenoError> {
        let completed = self.device.completed_batches();
        let mut newest_completed: Option<(u32, u32)> = None;
        for slot in self.fences.iter_mut().flatten() {
            if slot.state == AdrenoFenceState::Pending && sequence_reached(completed, slot.sequence)
            {
                slot.state = AdrenoFenceState::Completed;
                self.completed = self.completed.saturating_add(1);
                if newest_completed.is_none_or(|(sequence, _)| {
                    slot.sequence != sequence && sequence_reached(slot.sequence, sequence)
                }) {
                    newest_completed = Some((slot.sequence, slot.ring_tail));
                }
            }
        }
        if let Some((_, tail)) = newest_completed {
            let advance = if tail >= self.head {
                tail - self.head
            } else {
                ADRENO_RING_WORDS as u32 - (self.head - tail)
            };
            self.used_words = self.used_words.saturating_sub(advance);
            self.head = tail;
        }
        let target = self.fences.iter_mut().flatten().find(|f| f.id == id);
        let Some(fence) = target else {
            return Err(AdrenoError::RingOverflow);
        };
        let mut just_timed_out = false;
        if fence.state == AdrenoFenceState::Pending
            && tick.saturating_sub(fence.submitted_tick) > fence.timeout_ticks
        {
            fence.state = AdrenoFenceState::TimedOut;
            just_timed_out = true;
        }
        let state = fence.state;
        if just_timed_out {
            self.timed_out = self.timed_out.saturating_add(1);
            self.state = AdrenoQueueState::Hung;
        }
        Ok(state)
    }

    pub fn release(&mut self, id: u32) -> Result<(), AdrenoError> {
        let slot = self
            .fences
            .iter()
            .position(|f| f.is_some_and(|f| f.id == id))
            .ok_or(AdrenoError::RingOverflow)?;
        if self.fences[slot].is_some_and(|f| f.state == AdrenoFenceState::Pending) {
            return Err(AdrenoError::InvalidTransition);
        }
        self.fences[slot] = None;
        Ok(())
    }

    /// Reset after a hung queue.  Pending fences are faulted; the ring is
    /// restarted only if the device reset succeeds.
    pub fn recover(&mut self) -> Result<u32, AdrenoError> {
        if !self.device.reset() {
            self.state = AdrenoQueueState::Lost;
            return Err(AdrenoError::InvalidTransition);
        }
        let mut faulted = 0;
        for fence in self.fences.iter_mut().flatten() {
            if fence.state == AdrenoFenceState::Pending {
                fence.state = AdrenoFenceState::Faulted;
                faulted += 1;
            }
        }
        self.head = 0;
        self.tail = 0;
        self.used_words = 0;
        self.state = AdrenoQueueState::Ready;
        Ok(faulted)
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    struct MockDevice {
        ring: [u32; ADRENO_RING_WORDS],
        kicks: u32,
        polls: u32,
        complete_after: u32,
        fail_reset: bool,
    }

    impl MockDevice {
        fn new(complete_after: u32) -> Self {
            Self {
                ring: [0; ADRENO_RING_WORDS],
                kicks: 0,
                polls: 0,
                complete_after,
                fail_reset: false,
            }
        }
    }

    impl AdrenoCommandDevice for MockDevice {
        fn write_ring(&mut self, offset_words: u32, words: &[u32]) {
            let start = offset_words as usize;
            self.ring[start..start + words.len()].copy_from_slice(words);
        }

        fn kick(&mut self, _tail_words: u32) {
            self.kicks += 1;
        }

        fn completed_batches(&mut self) -> u32 {
            self.polls = self.polls.saturating_add(1);
            self.polls.saturating_sub(self.complete_after)
        }

        fn reset(&mut self) -> bool {
            if self.fail_reset {
                return false;
            }
            self.kicks = 0;
            self.polls = 0;
            true
        }
    }

    fn packet(words: u32) -> [u32; 4] {
        let payload = (words - 1) as u16;
        [
            pm4_type7_header(0x2d, payload).unwrap(),
            words.wrapping_sub(1),
            2,
            3,
        ]
    }

    #[test]
    fn submit_records_a_pending_fence_until_the_device_completes() {
        let mut q = AdrenoQueue::new(MockDevice::new(1));
        let id = q.submit(&packet(4), 0, 10).unwrap();
        assert_eq!(q.poll(id, 1), Ok(AdrenoFenceState::Pending));
        assert_eq!(q.poll(id, 2), Ok(AdrenoFenceState::Completed));
        assert_eq!(q.completed(), 1);
        q.release(id).unwrap();
    }

    #[test]
    fn wrap_inserts_padding_and_stays_bounded() {
        let mut q = AdrenoQueue::new(MockDevice::new(0));
        let big = [0x7000_0000u32; 700];
        let first = q.submit(&big, 0, 100).unwrap();
        assert_eq!(q.poll(first, 1), Ok(AdrenoFenceState::Completed));
        assert_eq!(q.head(), 700);
        let wrapped = [0x7000_0000u32; 350];
        let second = q.submit(&wrapped, 0, 100).unwrap();
        // 324 NOP words pad to the end, then the packet starts at zero.
        assert_eq!(q.tail(), wrapped.len() as u32);
        assert_eq!(q.device_mut().ring[0], wrapped[0]);
        assert_eq!(q.poll(second, 1), Ok(AdrenoFenceState::Completed));
    }

    #[test]
    fn full_ring_is_rejected_without_corruption() {
        let mut q = AdrenoQueue::new(MockDevice::new(0));
        let big = [0x7000_0000u32; ADRENO_RING_WORDS];
        q.submit(&big, 0, 100).unwrap();
        assert_eq!(q.submit(&packet(4), 0, 100), Err(AdrenoError::RingOverflow));
        assert_eq!(q.tail(), 0);
    }

    #[test]
    fn timeout_marks_hung_and_recovery_faults_pending_work() {
        let mut q = AdrenoQueue::new(MockDevice::new(u32::MAX));
        let id = q.submit(&packet(4), 10, 5).unwrap();
        assert_eq!(q.poll(id, 16), Ok(AdrenoFenceState::TimedOut));
        assert_eq!(q.state(), AdrenoQueueState::Hung);
        assert_eq!(q.recover(), Ok(0));
        assert_eq!(q.state(), AdrenoQueueState::Ready);
        assert_eq!(q.tail(), 0);
        assert_eq!(q.head(), 0);
    }

    #[test]
    fn failed_reset_marks_the_queue_lost() {
        let mut q = AdrenoQueue::new(MockDevice::new(u32::MAX));
        q.device_mut().fail_reset = true;
        let _ = q.submit(&packet(4), 0, 1).unwrap();
        let _ = q.poll(1, 2);
        assert_eq!(q.recover(), Err(AdrenoError::InvalidTransition));
        assert_eq!(q.state(), AdrenoQueueState::Lost);
    }

    #[test]
    fn pending_fence_cannot_be_released() {
        let mut q = AdrenoQueue::new(MockDevice::new(u32::MAX));
        let id = q.submit(&packet(4), 0, 100).unwrap();
        assert_eq!(q.release(id), Err(AdrenoError::InvalidTransition));
    }
}

/* =========================================================================
 * Bring-up controller
 * ========================================================================= */

/// Hardware-facing prerequisites.  A real A6xx backend implements this with
/// clock/power regulators, SMMU programming, authenticated GMU firmware and
/// ring registers.  The controller below enforces order and fail-closed
/// cleanup; it never claims the GPU is usable without a verified ring.
pub trait AdrenoPlatform {
    fn set_power(&mut self, on: bool) -> bool;
    fn set_clocks(&mut self, on: bool) -> bool;
    fn program_smmu(&mut self) -> bool;
    fn load_gmu_firmware(&mut self) -> Result<(), AdrenoBlockReason>;
    fn start_gmu(&mut self) -> bool;
    fn program_ring(&mut self) -> bool;
}

pub struct AdrenoController<P: AdrenoPlatform> {
    platform: P,
    state: AdrenoPowerState,
    firmware_authenticated: bool,
    ring_ready: bool,
}

impl<P: AdrenoPlatform> AdrenoController<P> {
    pub const fn new(platform: P) -> Self {
        Self {
            platform,
            state: AdrenoPowerState::Off,
            firmware_authenticated: false,
            ring_ready: false,
        }
    }

    pub const fn state(&self) -> AdrenoPowerState {
        self.state
    }

    pub const fn ring_ready(&self) -> bool {
        self.ring_ready
    }

    pub fn platform_mut(&mut self) -> &mut P {
        &mut self.platform
    }

    /// Ordered bring-up.  On failure, power/clocks are unwound and the ring
    /// is never marked ready.
    pub fn bring_up(&mut self) -> Result<(), AdrenoBlockReason> {
        if self.ring_ready {
            return Ok(());
        }
        if !self.platform.set_power(true) {
            return Err(AdrenoBlockReason::NoPowerControl);
        }
        self.state = AdrenoPowerState::PowerOn;
        if !self.platform.set_clocks(true) {
            self.shut_down();
            return Err(AdrenoBlockReason::NoClockControl);
        }
        self.state = AdrenoPowerState::ClocksOn;
        if !self.platform.program_smmu() {
            self.shut_down();
            return Err(AdrenoBlockReason::NoSmmu);
        }
        if let Err(reason) = self.platform.load_gmu_firmware() {
            self.shut_down();
            return Err(reason);
        }
        self.firmware_authenticated = true;
        if !self.platform.start_gmu() {
            self.shut_down();
            return Err(AdrenoBlockReason::FirmwareAuthenticationFailed);
        }
        self.state = AdrenoPowerState::GmuBooted;
        if !self.platform.program_ring() {
            self.shut_down();
            return Err(AdrenoBlockReason::UnsupportedPlatform);
        }
        self.state = AdrenoPowerState::RingReady;
        self.ring_ready = true;
        Ok(())
    }

    pub fn shut_down(&mut self) {
        self.ring_ready = false;
        self.firmware_authenticated = false;
        let _ = self.platform.set_clocks(false);
        let _ = self.platform.set_power(false);
        self.state = AdrenoPowerState::Off;
    }

    /// Even a ready ring advertises no capability: a hardware probe must
    /// execute and verify a known command before feature bits are published.
    pub fn capabilities(&self) -> Capabilities {
        capabilities(ADRENO_620, false)
    }
}

#[cfg(test)]
mod controller_tests {
    use super::*;

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    struct MockPlatform {
        power: bool,
        clocks: bool,
        smmu: bool,
        firmware: Result<(), AdrenoBlockReason>,
        gmu: bool,
        ring: bool,
        power_calls: u32,
    }

    impl MockPlatform {
        fn working() -> Self {
            Self {
                power: true,
                clocks: true,
                smmu: true,
                firmware: Ok(()),
                gmu: true,
                ring: true,
                power_calls: 0,
            }
        }
    }

    impl AdrenoPlatform for MockPlatform {
        fn set_power(&mut self, _on: bool) -> bool {
            self.power_calls += 1;
            self.power
        }
        fn set_clocks(&mut self, _on: bool) -> bool {
            self.clocks
        }
        fn program_smmu(&mut self) -> bool {
            self.smmu
        }
        fn load_gmu_firmware(&mut self) -> Result<(), AdrenoBlockReason> {
            self.firmware
        }
        fn start_gmu(&mut self) -> bool {
            self.gmu
        }
        fn program_ring(&mut self) -> bool {
            self.ring
        }
    }

    #[test]
    fn successful_sequence_reaches_ring_but_advertises_nothing() {
        let mut c = AdrenoController::new(MockPlatform::working());
        assert_eq!(c.bring_up(), Ok(()));
        assert_eq!(c.state(), AdrenoPowerState::RingReady);
        assert!(c.ring_ready());
        assert_eq!(c.capabilities().features, 0);
        c.shut_down();
        assert_eq!(c.state(), AdrenoPowerState::Off);
        assert!(!c.ring_ready());
    }

    #[test]
    fn smmu_failure_unwinds_power_and_clocks() {
        let mut platform = MockPlatform::working();
        platform.smmu = false;
        let mut c = AdrenoController::new(platform);
        assert_eq!(c.bring_up(), Err(AdrenoBlockReason::NoSmmu));
        assert_eq!(c.state(), AdrenoPowerState::Off);
        assert!(!c.ring_ready());
        assert!(c.platform_mut().power_calls >= 2);
    }

    #[test]
    fn firmware_failure_is_reported_verbatim_and_unwinds() {
        let mut platform = MockPlatform::working();
        platform.firmware = Err(AdrenoBlockReason::FirmwareAuthenticationFailed);
        let mut c = AdrenoController::new(platform);
        assert_eq!(
            c.bring_up(),
            Err(AdrenoBlockReason::FirmwareAuthenticationFailed)
        );
        assert_eq!(c.state(), AdrenoPowerState::Off);
    }

    #[test]
    fn gmu_or_ring_failure_never_marks_ready() {
        let mut platform = MockPlatform::working();
        platform.gmu = false;
        let mut c = AdrenoController::new(platform);
        assert_eq!(
            c.bring_up(),
            Err(AdrenoBlockReason::FirmwareAuthenticationFailed)
        );
        assert!(!c.ring_ready());

        let mut platform = MockPlatform::working();
        platform.ring = false;
        let mut c = AdrenoController::new(platform);
        assert_eq!(c.bring_up(), Err(AdrenoBlockReason::UnsupportedPlatform));
        assert!(!c.ring_ready());
    }
}
