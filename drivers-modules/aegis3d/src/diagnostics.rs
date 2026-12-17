//! Human- and machine-readable diagnostics with truthful acceleration state.

use core::fmt::{self, Write};

use crate::abi::{Aegis3dDeviceInfo, Aegis3dFault, Aegis3dStats};
use crate::capability::{feature, Capabilities};
use crate::driver::{AccelerationLevel, BackendStatus};
use crate::memory::MemoryStats;
use crate::service::GraphicsService;

pub const DIAGNOSTICS_VERSION: u32 = 1;

pub struct LineBuffer<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> LineBuffer<N> {
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }
}

impl<const N: usize> Default for LineBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Write for LineBuffer<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len.checked_add(s.len()).ok_or(fmt::Error)?;
        if end > N {
            return Err(fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticReport {
    pub diagnostics_version: u32,
    pub abi_version: u32,
    pub driver_version: &'static str,
    pub device: Aegis3dDeviceInfo,
    pub capabilities: Capabilities,
    pub backend: BackendStatus,
    pub memory: MemoryStats,
    pub stats: Aegis3dStats,
    pub last_fault: Option<Aegis3dFault>,
    pub init_result: &'static str,
}

impl DiagnosticReport {
    pub fn from_service(service: &GraphicsService) -> Self {
        let stats = service.stats();
        let last_fault = service
            .faults()
            .iter()
            .rev()
            .copied()
            .find(|f| f.code != 0 || f.context != 0 || f.sequence != 0);
        let backend = service.backend();
        Self {
            diagnostics_version: DIAGNOSTICS_VERSION,
            abi_version: crate::abi::ABI_VERSION,
            driver_version: "aegis3d-0.1.0",
            device: service.device_info(),
            capabilities: service.capabilities(),
            backend,
            memory: service.memory_stats(),
            stats,
            last_fault,
            init_result: if backend.initialized {
                "initialized"
            } else {
                "unavailable"
            },
        }
    }

    pub const fn hardware_accelerated(&self) -> bool {
        self.backend.hardware_accelerated()
    }

    pub fn render(&self, out: &mut impl Write) -> fmt::Result {
        writeln!(
            out,
            "Aegis3D diagnostics v{} (ABI {})",
            self.diagnostics_version, self.abi_version
        )?;
        writeln!(out, "driver: {}", self.driver_version)?;
        writeln!(
            out,
            "device: vendor={:04x} device={:04x} generation={}",
            self.device.vendor_id, self.device.device_id, self.device.generation
        )?;
        writeln!(out, "backend: {}", self.backend.kind.name())?;
        writeln!(
            out,
            "backend init: {} ({})",
            self.init_result, self.backend.reason
        )?;
        writeln!(out, "acceleration level: {}", self.backend.level_name())?;
        if self.hardware_accelerated() {
            writeln!(
                out,
                "hardware acceleration: yes ({})",
                self.backend.level_name()
            )?;
        } else {
            writeln!(out, "hardware acceleration: no")?;
        }
        writeln!(out, "renderer: {}", active_renderer(self.backend))?;
        write!(out, "features:")?;
        write_feature_list(self.capabilities.features, out)?;
        writeln!(out)?;
        writeln!(
            out,
            "memory: buffers={} bytes={} peak={} gpu-va={}",
            self.memory.buffers,
            self.memory.bytes_allocated,
            self.memory.peak_bytes,
            self.memory.gpu_va_used
        )?;
        writeln!(
            out,
            "submissions: total={} completed={} timed-out={} rejected={}",
            self.stats.submissions, self.stats.completed, self.stats.timed_out, self.stats.rejected
        )?;
        writeln!(out, "contexts: {}", self.stats.contexts)?;
        match self.last_fault {
            Some(fault) => writeln!(
                out,
                "last fault: code={} context={} resource={} address=0x{:x} sequence={}",
                fault.code, fault.context, fault.resource, fault.address, fault.sequence
            ),
            None => writeln!(out, "last fault: none"),
        }
    }

    pub fn render_to_buffer<const N: usize>(&self) -> LineBuffer<N> {
        let mut buffer = LineBuffer::<N>::new();
        let _ = self.render(&mut buffer);
        buffer
    }
}

pub const fn active_renderer(status: BackendStatus) -> &'static str {
    match status.level {
        AccelerationLevel::Gpu3d => "aegis3d-gpu3d",
        AccelerationLevel::Gpu2d => "aegis3d-gpu2d",
        AccelerationLevel::SoftwareRaster => "aegis3d-software",
        AccelerationLevel::None => "aegis3d-software-fallback",
    }
}

pub fn write_feature_list(features: u64, out: &mut impl Write) -> fmt::Result {
    let names: &[(u64, &str)] = &[
        (feature::PRESENT_2D, "present2d"),
        (feature::PRESENT_3D, "present3d"),
        (feature::BUFFER_OBJECTS, "buffers"),
        (feature::GPU_VIRTUAL_ADDRESS, "gpu-va"),
        (feature::SHARED_MEMORY, "shared-mem"),
        (feature::DEDICATED_MEMORY, "dedicated-mem"),
        (feature::TEXTURE_2D, "texture2d"),
        (feature::RENDER_TARGET, "render-target"),
        (feature::DEPTH_TEST, "depth"),
        (feature::ALPHA_BLEND, "blend"),
        (feature::VERTEX_SHADER, "vertex-shader"),
        (feature::FRAGMENT_SHADER, "fragment-shader"),
        (feature::COMPUTE_SHADER, "compute-shader"),
        (feature::TEXTURE_SAMPLING, "texture-sampling"),
        (feature::UNIFORM_BUFFER, "uniforms"),
        (feature::INSTANCING, "instancing"),
        (feature::FENCES, "fences"),
        (feature::MULTI_QUEUE, "multi-queue"),
        (feature::INTERRUPT_COMPLETION, "irq-completion"),
        (feature::GPU_RESET, "gpu-reset"),
        (feature::VIRTIO_VIRGL, "virtio-virgl"),
        (feature::VIRTIO_RESOURCE_BLOB, "virtio-blob"),
        (feature::DMA_COHERENT, "dma-coherent"),
        (feature::BLUR_CHAIN, "blur-chain"),
        (feature::SDF_ROUNDED_RECT, "sdf-rounded-rect"),
        (feature::REFRACTION, "refraction"),
        (feature::CHROMATIC_DISPERSION, "chromatic"),
        (feature::SOFTWARE_RASTER, "software-raster"),
    ];
    let mut first = true;
    for (bit, name) in names {
        if features & bit != 0 {
            if !first {
                write!(out, ",")?;
            }
            first = false;
            write!(out, " {name}")?;
        }
    }
    if first {
        write!(out, " none")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capability::DeviceIdentity;
    use crate::driver::BackendKind;
    use crate::memory::MemoryConfig;

    fn service() -> GraphicsService {
        GraphicsService::software(MemoryConfig::default()).unwrap()
    }

    #[test]
    fn software_report_never_claims_acceleration() {
        let report = DiagnosticReport::from_service(&service());
        assert!(!report.hardware_accelerated());
        let text = report.render_to_buffer::<2048>();
        let s = text.as_str();
        assert!(s.contains("hardware acceleration: no"));
        assert!(s.contains("renderer: aegis3d-software"));
        assert!(s.contains("backend: software"));
        assert!(!s.contains("hardware acceleration: yes"));
        assert!(s.contains("software-raster"));
        assert!(s.contains("blur-chain"));
        assert!(!s.contains("refraction"));
    }

    #[test]
    fn detected_intel_without_queue_is_not_acceleration() {
        let status = BackendStatus {
            kind: BackendKind::Intel,
            level: AccelerationLevel::None,
            initialized: true,
            capabilities: Capabilities::unverified(DeviceIdentity::new(0x8086, 0x1912, 9)),
            reason: "device present; no verified queue",
        };
        assert_eq!(active_renderer(status), "aegis3d-software-fallback");
        assert!(!status.hardware_accelerated());
        assert_eq!(status.level_name(), "none");
    }

    #[test]
    fn gpu2d_is_reported_as_2d_not_3d() {
        let status = BackendStatus {
            kind: BackendKind::VirtioGpu2d,
            level: AccelerationLevel::Gpu2d,
            initialized: true,
            capabilities: Capabilities::virtio_2d(0),
            reason: "2D resource path verified",
        };
        assert!(status.hardware_accelerated());
        assert_eq!(active_renderer(status), "aegis3d-gpu2d");
        assert_eq!(status.level_name(), "gpu-2d");
    }

    #[test]
    fn feature_list_is_empty_for_unverified_device() {
        let mut b = LineBuffer::<128>::new();
        write_feature_list(0, &mut b).unwrap();
        assert_eq!(b.as_str(), " none");
    }

    #[test]
    fn line_buffer_fails_closed_on_overflow() {
        let mut b = LineBuffer::<4>::new();
        assert!(b.write_str("abc").is_ok());
        assert!(b.write_str("de").is_err());
        assert_eq!(b.as_str(), "abc");
    }

    #[test]
    fn report_includes_allocations_and_quotas() {
        let mut service = service();
        let features = service.capabilities().features;
        let context = service
            .create_context(1, 1, features, 1024 * 1024, 0)
            .unwrap();
        service
            .allocate_buffer(
                context,
                crate::memory::BufferDesc::new(
                    4096,
                    crate::memory::usage::VERTEX,
                    crate::memory::MemoryClass::Shared,
                ),
            )
            .unwrap();
        let report = DiagnosticReport::from_service(&service);
        assert_eq!(report.memory.buffers, 1);
        assert_eq!(report.memory.bytes_allocated, 4096);
        assert_eq!(report.stats.contexts, 1);
    }
}
