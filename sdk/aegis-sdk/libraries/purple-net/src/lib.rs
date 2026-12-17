//! Purple OS userspace networking engine (`purple-net`).
//!
//! Ring-3-ready networking logic with no kernel dependencies: the
//! caller supplies a byte transport ([`transport::Transport`]), entropy,
//! wall clock, and trust roots ([`platform::Platform`]). The TLS 1.3
//! client is the existing Aegis64 kernel implementation
//! (`src/net/tls.rs`, `src/net/tls_prim.rs`) ported with only its
//! platform touchpoints replaced, so behaviour and wire format are
//! preserved rather than rewritten.
//!
//! Layering: `transport` (bytes) -> `net::tls` (TLS 1.3 records) ->
//! [`http`] (HTTP/1.1) and [`ws`] (WebSocket / WSS).
#![cfg_attr(not(test), no_std)]

extern crate alloc;
#[cfg(feature = "debug-keylog")]
extern crate std;

pub mod crypto;
pub mod http;
pub mod http2;
pub mod http3;
pub mod net;
pub mod service;
pub mod platform;
pub mod transport;
pub mod ws;
pub mod zyrix;
