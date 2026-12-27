//! Aegis3D core: the hardware-independent graphics substrate for Purple OS.
//!
//! This crate deliberately contains no vendor register programming that can
//! run without evidence.  Memory accounting, command validation, fencing,
//! shader IR validation/execution, Virtio-GPU protocol layout, compositor
//! scheduling and diagnostics are real implementations and are unit-tested on
//! the host.  Vendor backends are conservative: they only advertise a feature
//! after the kernel has verified it.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_op_in_unsafe_fn)]

extern crate alloc;

pub mod abi;
pub mod adreno;
pub mod amd;
pub mod api;
pub mod capability;
pub mod command;
pub mod compositor;
pub mod context;
pub mod deferred;
pub mod diagnostics;
pub mod driver;
pub mod intel;
pub mod memory;
pub mod pbr;
pub mod pipeline3d;
pub mod raster;
pub mod render_graph;
pub mod scene;
pub mod service;
pub mod shader;
pub mod tgsi;
pub mod virgl;
pub mod virtio_2d;
pub mod virtio_3d;
pub mod virtio_gpu;

pub const VERSION_MAJOR: u16 = 0;
pub const VERSION_MINOR: u16 = 2;
