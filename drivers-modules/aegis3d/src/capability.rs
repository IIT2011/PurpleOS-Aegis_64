//! Device identity and capability advertisement.
//!
//! The rule enforced throughout Aegis3D is that discovery is not capability.
//! A device ID may identify silicon, but a feature bit is only set by a backend
//! after the corresponding operation has been verified.

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u16)]
pub enum Vendor {
    #[default]
    Unknown = 0,
    Intel = 1,
    Qualcomm = 2,
    Virtio = 3,
    Software = 4,
}

impl Vendor {
    pub const fn from_pci_id(vendor_id: u16) -> Self {
        match vendor_id {
            0x8086 => Self::Intel,
            0x5143 => Self::Qualcomm,
            0x1af4 => Self::Virtio,
            _ => Self::Unknown,
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(u16)]
pub enum DeviceClass {
    #[default]
    Unknown = 0,
    Integrated = 1,
    Discrete = 2,
    Virtual = 3,
    Software = 4,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct DeviceIdentity {
    pub vendor_id: u16,
    pub device_id: u16,
    pub vendor: Vendor,
    pub class: DeviceClass,
    pub generation: u16,
    pub revision: u8,
    pub reserved: u8,
}

impl DeviceIdentity {
    pub const fn new(vendor_id: u16, device_id: u16, generation: u16) -> Self {
        Self {
            vendor_id,
            device_id,
            vendor: Vendor::from_pci_id(vendor_id),
            class: DeviceClass::Unknown,
            generation,
            revision: 0,
            reserved: 0,
        }
    }

    pub const fn software() -> Self {
        Self {
            vendor_id: 0,
            device_id: 0,
            vendor: Vendor::Software,
            class: DeviceClass::Software,
            generation: 0,
            revision: 0,
            reserved: 0,
        }
    }

    pub const fn virtio(device_id: u16) -> Self {
        Self {
            vendor_id: 0x1af4,
            device_id,
            vendor: Vendor::Virtio,
            class: DeviceClass::Virtual,
            generation: 1,
            revision: 0,
            reserved: 0,
        }
    }
}

/// Feature bits in a plain `u64`; no dependency on a bitflags crate.
pub mod feature {
    pub const PRESENT_2D: u64 = 1 << 0;
    pub const PRESENT_3D: u64 = 1 << 1;
    pub const BUFFER_OBJECTS: u64 = 1 << 2;
    pub const GPU_VIRTUAL_ADDRESS: u64 = 1 << 3;
    pub const SHARED_MEMORY: u64 = 1 << 4;
    pub const DEDICATED_MEMORY: u64 = 1 << 5;
    pub const TEXTURE_2D: u64 = 1 << 6;
    pub const RENDER_TARGET: u64 = 1 << 7;
    pub const DEPTH_TEST: u64 = 1 << 8;
    pub const ALPHA_BLEND: u64 = 1 << 9;
    pub const VERTEX_SHADER: u64 = 1 << 10;
    pub const FRAGMENT_SHADER: u64 = 1 << 11;
    pub const COMPUTE_SHADER: u64 = 1 << 12;
    pub const TEXTURE_SAMPLING: u64 = 1 << 13;
    pub const UNIFORM_BUFFER: u64 = 1 << 14;
    pub const INSTANCING: u64 = 1 << 15;
    pub const FENCES: u64 = 1 << 16;
    pub const MULTI_QUEUE: u64 = 1 << 17;
    pub const INTERRUPT_COMPLETION: u64 = 1 << 18;
    pub const GPU_RESET: u64 = 1 << 19;
    pub const VIRTIO_VIRGL: u64 = 1 << 20;
    pub const VIRTIO_RESOURCE_BLOB: u64 = 1 << 21;
    pub const DMA_COHERENT: u64 = 1 << 22;
    pub const BLUR_CHAIN: u64 = 1 << 23;
    pub const SDF_ROUNDED_RECT: u64 = 1 << 24;
    pub const REFRACTION: u64 = 1 << 25;
    pub const CHROMATIC_DISPERSION: u64 = 1 << 26;
    pub const SOFTWARE_RASTER: u64 = 1 << 27;
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Capabilities {
    pub identity: DeviceIdentity,
    pub features: u64,
    pub local_memory_bytes: u64,
    pub shared_memory_bytes: u64,
    pub max_buffer_bytes: u64,
    pub max_texture_2d: u32,
    pub max_render_target: u16,
    pub max_queues: u8,
    pub gpu_va_bits: u8,
    pub queue_count: u8,
    pub shader_model: u8,
    pub reserved: u8,
}

impl Capabilities {
    pub const fn unverified(identity: DeviceIdentity) -> Self {
        Self {
            identity,
            features: 0,
            local_memory_bytes: 0,
            shared_memory_bytes: 0,
            max_buffer_bytes: 0,
            max_texture_2d: 0,
            max_render_target: 0,
            max_queues: 0,
            gpu_va_bits: 0,
            queue_count: 0,
            shader_model: 0,
            reserved: 0,
        }
    }

    /// A real CPU-backed backend.  It advertises no hardware acceleration.
    pub const fn software() -> Self {
        Self {
            identity: DeviceIdentity::software(),
            features: feature::PRESENT_2D
                | feature::BUFFER_OBJECTS
                | feature::SHARED_MEMORY
                | feature::TEXTURE_2D
                | feature::RENDER_TARGET
                | feature::DEPTH_TEST
                | feature::ALPHA_BLEND
                | feature::VERTEX_SHADER
                | feature::FRAGMENT_SHADER
                | feature::TEXTURE_SAMPLING
                | feature::FENCES
                | feature::BLUR_CHAIN
                | feature::SDF_ROUNDED_RECT
                | feature::SOFTWARE_RASTER,
            local_memory_bytes: 0,
            shared_memory_bytes: 256 * 1024 * 1024,
            max_buffer_bytes: 256 * 1024 * 1024,
            max_texture_2d: 4096,
            max_render_target: 4096,
            max_queues: 1,
            gpu_va_bits: 32,
            queue_count: 1,
            shader_model: 1,
            reserved: 0,
        }
    }

    /// Virtio-GPU 2D capabilities are only returned when the device feature
    /// bits actually exposed RESOURCE_2D.  Virgl/3D is a separate bit.
    pub const fn virtio_2d(_virtio_features: u64) -> Self {
        // The negotiated feature word is interpreted by `virtio_gpu`; a 2D
        // device never inherits Virgl merely because the PCI ID matches.
        Self {
            identity: DeviceIdentity::virtio(0x1050),
            features: feature::PRESENT_2D
                | feature::SHARED_MEMORY
                | feature::TEXTURE_2D
                | feature::FENCES,
            local_memory_bytes: 0,
            shared_memory_bytes: 0,
            max_buffer_bytes: 64 * 1024 * 1024,
            max_texture_2d: 1920,
            max_render_target: 1920,
            max_queues: 1,
            gpu_va_bits: 0,
            queue_count: 1,
            shader_model: 0,
            reserved: 0,
        }
    }

    #[inline]
    pub const fn supports(self, mask: u64) -> bool {
        self.features & mask == mask
    }

    #[inline]
    pub const fn is_hardware(self) -> bool {
        !matches!(self.identity.vendor, Vendor::Software)
            && self.features
                & (feature::PRESENT_3D | feature::PRESENT_2D | feature::SOFTWARE_RASTER)
                != 0
    }

    /// Reject internally inconsistent advertisements.  This is called before
    /// a capability block is published to a client.
    pub const fn validate(self) -> Result<(), &'static str> {
        if self.supports(feature::PRESENT_3D) && !self.supports(feature::RENDER_TARGET) {
            return Err("3D presentation without render targets");
        }
        if self.supports(feature::FRAGMENT_SHADER) && !self.supports(feature::RENDER_TARGET) {
            return Err("fragment shaders without render targets");
        }
        if self.supports(feature::TEXTURE_SAMPLING) && !self.supports(feature::TEXTURE_2D) {
            return Err("texture sampling without 2D textures");
        }
        if self.supports(feature::GPU_VIRTUAL_ADDRESS) && self.gpu_va_bits == 0 {
            return Err("GPU virtual addresses without an address width");
        }
        if self.supports(feature::MULTI_QUEUE) && self.queue_count < 2 {
            return Err("multi-queue without two queues");
        }
        if self.queue_count > self.max_queues {
            return Err("queue count exceeds maximum");
        }
        if self.supports(feature::VIRTIO_VIRGL) && !matches!(self.identity.vendor, Vendor::Virtio) {
            return Err("Virgl advertised by a non-Virtio device");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unverified_device_advertises_nothing() {
        let caps = Capabilities::unverified(DeviceIdentity::new(0x8086, 0x1912, 9));
        assert_eq!(caps.features, 0);
        assert!(!caps.is_hardware());
        assert_eq!(caps.validate(), Ok(()));
    }

    #[test]
    fn software_is_not_hardware_acceleration() {
        let caps = Capabilities::software();
        assert!(!caps.is_hardware());
        assert!(caps.supports(feature::SOFTWARE_RASTER));
        assert!(!caps.supports(feature::PRESENT_3D));
        assert_eq!(caps.validate(), Ok(()));
    }

    #[test]
    fn inconsistent_capabilities_are_rejected() {
        let mut caps = Capabilities::unverified(DeviceIdentity::new(0x8086, 0x1912, 9));
        caps.features = feature::PRESENT_3D;
        assert!(caps.validate().is_err());

        caps.features = feature::TEXTURE_SAMPLING;
        assert!(caps.validate().is_err());

        caps.features = feature::GPU_VIRTUAL_ADDRESS;
        assert!(caps.validate().is_err());
    }

    #[test]
    fn virtio_never_inherits_hardware_3d_from_2d() {
        let caps = Capabilities::virtio_2d(0);
        assert!(caps.supports(feature::PRESENT_2D));
        assert!(!caps.supports(feature::PRESENT_3D));
        assert_eq!(caps.validate(), Ok(()));
    }

    #[test]
    fn queue_count_is_checked_even_without_a_declared_maximum() {
        let mut caps = Capabilities::unverified(DeviceIdentity::software());
        caps.queue_count = 1;
        assert_eq!(caps.validate(), Err("queue count exceeds maximum"));
        caps.queue_count = 0;
        assert_eq!(caps.validate(), Ok(()));
    }
}
