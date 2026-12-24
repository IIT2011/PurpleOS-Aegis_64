//! ZYRIX — PurpleOS native software lifecycle platform.
//!
//! Pure-core types and logic live here (no kernel calls, no trust
//! decisions): canonical identity/versioning, bounded metadata codec,
//! version constraints, typed trust outcomes, resolver, schema
//! codecs, transaction FSM, and the Package Center dispatch ABI.
//! Kernel adapters (coordinator, store, dispatch) live in
//! [`kernel`] and are the only part that touches storage/network.
//!
//! AegisDetect remains the sole trust authority. Nothing in the pure
//! modules verifies signatures or grants capabilities.

pub mod abi;
pub mod compat;
pub mod constraints;
pub mod dbgen;
pub mod error;
pub mod identity;
pub mod index;
#[cfg(feature = "zyrix-kernel")]
pub mod kernel;
pub mod metadata;
pub mod resolver;
pub mod sha256;
pub mod trust;
pub mod txn;

pub use abi::Request as AbiRequest;
pub use constraints::{ConstraintOp, VersionConstraint};
pub use error::ZyrixError;
pub use identity::{valid_package_id, PackageId, Version, MAX_PACKAGE_ID};
pub use metadata::{Arch, Channel, Dependency, IdConstraint, Metadata, PackageType, ScopeHint};
pub use trust::{PackageClass, PolicyEpoch, TrustResult};
