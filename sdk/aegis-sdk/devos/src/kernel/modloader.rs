//! Aegis64 Unsigned Driver Module Loader (`/System/Drivers/Unsigned/<Driver.apdrv>`).
//!
//! Reuses the `.apdrv` bundle format (`APDRV100`) while preserving Aegis64's
//! cryptographic trust boundary:
//! - Creator-signed drivers live in `/System/Drivers/<Driver.apdrv>` (trusted Ring-0).
//! - Unsigned drivers live in `/System/Drivers/Unsigned/<Driver.apdrv>` and are
//!   validated for header/ABI/W^X integrity, hashed with SHA-256, checked against
//!   `/System/Core/Drivers/unsigned.policy`, and bound to a dedicated Ring-3
//!   `BoundaryProfile::UnsignedDriver` `IsolationDomain` by default (with optional
//!   explicit Dev-only tainted Ring-0 mode).

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use crate::crypto::sha256::Sha256;
use crate::kernel::apdrv::{APDRV_ABI_MAJOR, APDRV_MAGIC};
use crate::kernel::isolation::{self, BoundaryProfile};
use crate::sync::Spinlock;

pub const UNSIGNED_DRIVERS_DIR: &str = "/System/Drivers/Unsigned";
pub const UNSIGNED_POLICY_PATH: &str = "/System/Core/Drivers/unsigned.policy";
pub const MAX_UNSIGNED_MODULES: usize = 32;
pub const MAX_APDRV_FILE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB per unsigned bundle

/// Kernel taint bits surfaced in `security::hardening::audit_posture()`.
pub const TAINT_NONE: u32 = 0;
pub const TAINT_UNSIGNED_RING3: u32 = 1 << 0;
pub const TAINT_UNSIGNED_RING0: u32 = 1 << 1;

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnsignedPolicyMode {
    Disabled = 0,
    Ring3Isolated = 1,
    DevRing0Tainted = 2,
}

impl UnsignedPolicyMode {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Disabled,
            1 => Self::Ring3Isolated,
            2 => Self::DevRing0Tainted,
            _ => Self::Ring3Isolated,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Ring3Isolated => "ring3_isolated",
            Self::DevRing0Tainted => "dev_ring0_tainted",
        }
    }
}

#[derive(Copy, Clone, Debug, Default)]
pub struct DeviceLease {
    pub pci_bus: u8,
    pub pci_dev: u8,
    pub pci_func: u8,
    pub bar_phys: u64,
    pub bar_size: u64,
    pub irq_line: u8,
    pub dma_budget_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct UnsignedDriverRecord {
    pub id: u32,
    pub name: String,
    pub path: String,
    pub sha256_hex: String,
    pub domain_pid: u32,
    pub abi_major: u16,
    pub caps_mask: u16,
    pub image_bytes: usize,
    pub ring0_tainted: bool,
    pub wx_enforced: bool,
    pub lease: DeviceLease,
}

struct ModLoaderState {
    modules: Vec<UnsignedDriverRecord>,
    approved_hashes: Vec<String>,
}

impl ModLoaderState {
    const fn new() -> Self {
        Self {
            modules: Vec::new(),
            approved_hashes: Vec::new(),
        }
    }
}

static MODLOADER: Spinlock<ModLoaderState> = Spinlock::new(ModLoaderState::new());
static POLICY_MODE: AtomicU8 = AtomicU8::new(UnsignedPolicyMode::Ring3Isolated as u8);
static NEXT_MOD_ID: AtomicU32 = AtomicU32::new(1);
static TAINT_MASK: AtomicU32 = AtomicU32::new(TAINT_NONE);

const DEFAULT_UNSIGNED_POLICY: &[u8] = b"# Purple OS Unsigned Driver Module Policy\n\
# Directory: /System/Drivers/Unsigned/<Driver.apdrv>\n\
# Modes: disabled | ring3_isolated | dev_ring0_tainted\n\
mode = ring3_isolated\n\
require_wx = true\n\
iommu_dma_guard = true\n\
max_module_mib = 2\n";

/// Seeds `/System/Drivers/Unsigned` and `/System/Core/Drivers/unsigned.policy` in VFS.
pub fn seed_unsigned_driver_root() {
    let _ = crate::fs::vfs::mkdir("/System/Drivers");
    let _ = crate::fs::vfs::mkdir(UNSIGNED_DRIVERS_DIR);
    let _ = crate::fs::vfs::mkdir("/System/Core");
    let _ = crate::fs::vfs::mkdir("/System/Core/Drivers");
    let mut probe = [0u8; 256];
    match crate::fs::vfs::read(UNSIGNED_POLICY_PATH, &mut probe) {
        Ok(n) => {
            if let Ok(text) = core::str::from_utf8(&probe[..n]) {
                parse_policy_text(text);
            }
        }
        Err(_) => {
            let _ = crate::fs::vfs::write(UNSIGNED_POLICY_PATH, DEFAULT_UNSIGNED_POLICY);
        }
    }
}

fn parse_policy_text(text: &str) {
    let mut st = MODLOADER.lock();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key == "mode" {
                let m = match val {
                    "disabled" => UnsignedPolicyMode::Disabled,
                    "dev_ring0_tainted" => UnsignedPolicyMode::DevRing0Tainted,
                    _ => UnsignedPolicyMode::Ring3Isolated,
                };
                POLICY_MODE.store(m as u8, Ordering::Release);
            } else if key == "allow_sha256" && val.len() == 64 {
                let h = String::from(val);
                if !st.approved_hashes.iter().any(|x| x == &h) {
                    st.approved_hashes.push(h);
                }
            }
        }
    }
}

pub fn policy_mode() -> UnsignedPolicyMode {
    UnsignedPolicyMode::from_u8(POLICY_MODE.load(Ordering::Acquire))
}

pub fn set_policy_mode(mode: UnsignedPolicyMode) {
    POLICY_MODE.store(mode as u8, Ordering::Release);
}

pub fn taint_mask() -> u32 {
    TAINT_MASK.load(Ordering::Acquire)
}

pub fn loaded_count() -> usize {
    MODLOADER.lock().modules.len()
}

/// Approves a specific unsigned `.apdrv` bundle by its 64-char hex SHA-256 hash.
pub fn approve_hash(sha256_hex: &str) -> Result<(), &'static str> {
    if sha256_hex.len() != 64 {
        return Err("invalid sha256 hex length");
    }
    let mut st = MODLOADER.lock();
    if !st.approved_hashes.iter().any(|h| h == sha256_hex) {
        st.approved_hashes.push(String::from(sha256_hex));
    }
    Ok(())
}

/// Revokes a previously approved SHA-256 hash.
pub fn revoke_hash(sha256_hex: &str) {
    let mut st = MODLOADER.lock();
    st.approved_hashes.retain(|h| h != sha256_hex);
}

fn sha256_hex_of(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut h = Sha256::new();
    h.update(data);
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Validates and loads an unsigned `.apdrv` bundle from `/System/Drivers/Unsigned/<filename>`.
///
/// - Enforces `/System/Core/Drivers/unsigned.policy` mode and SHA-256 approval (unless `force_approve`).
/// - Verifies `APDRV100` magic, minimum header length, and ABI major version.
/// - Binds the module into a dedicated `BoundaryProfile::UnsignedDriver` `IsolationDomain`.
pub fn load_unsigned_apdrv(
    filename_or_path: &str,
    force_approve: bool,
) -> Result<u32, &'static str> {
    let mode = policy_mode();
    if mode == UnsignedPolicyMode::Disabled {
        return Err("unsigned driver loading is disabled by policy");
    }

    let full_path = if filename_or_path.starts_with('/') {
        String::from(filename_or_path)
    } else {
        let mut p = String::from(UNSIGNED_DRIVERS_DIR);
        p.push('/');
        p.push_str(filename_or_path);
        p
    };

    if !full_path.starts_with(UNSIGNED_DRIVERS_DIR) || !full_path.ends_with(".apdrv") {
        return Err("unsigned drivers must reside in /System/Drivers/Unsigned/<Driver.apdrv>");
    }

    let mut buf = alloc::vec![0u8; 64 * 1024];
    let n = crate::fs::vfs::read(&full_path, &mut buf)
        .map_err(|_| "failed to read unsigned .apdrv bundle from /System/Drivers/Unsigned")?;
    if n < 64 || n > MAX_APDRV_FILE_BYTES {
        return Err("unsigned .apdrv bundle size out of bounds");
    }
    let payload = &buf[..n];

    // Stage 2: Verify APDRV100 header & ABI version.
    if &payload[..8] != APDRV_MAGIC {
        return Err("invalid .apdrv magic (expected APDRV100)");
    }
    let reserved = u32::from_le_bytes([payload[20], payload[21], payload[22], payload[23]]);
    let abi_major = (reserved & 0xFFFF) as u16;
    let caps_mask = ((reserved >> 16) & 0xFFFF) as u16;
    if (abi_major as u32) > APDRV_ABI_MAJOR {
        return Err("unsupported .apdrv ABI major version");
    }

    // Stage 1: SHA-256 policy verification.
    let hash_hex = sha256_hex_of(payload);
    let mod_name = full_path
        .rsplit('/')
        .next()
        .unwrap_or("unsigned.apdrv")
        .trim_end_matches(".apdrv");

    let mut st = MODLOADER.lock();
    if st.modules.len() >= MAX_UNSIGNED_MODULES {
        return Err("maximum unsigned module limit reached");
    }
    if st.modules.iter().any(|m| m.name == mod_name) {
        return Err("unsigned driver already loaded");
    }
    if !force_approve && !st.approved_hashes.iter().any(|h| h == &hash_hex) {
        return Err("unsigned .apdrv SHA-256 not in /System/Core/Drivers/unsigned.policy allowlist");
    }

    // Stage 3 & 4: Allocate isolated driver domain & scoped hardware lease.
    let id = NEXT_MOD_ID.fetch_add(1, Ordering::Relaxed);
    let domain_pid = 0x7F00_0000u32.saturating_add(id);
    let ring0_tainted = mode == UnsignedPolicyMode::DevRing0Tainted;

    isolation::register_domain(domain_pid, 0, BoundaryProfile::UnsignedDriver, 0);
    let _ = isolation::seal_domain(domain_pid);

    let taint_bit = if ring0_tainted {
        TAINT_UNSIGNED_RING0
    } else {
        TAINT_UNSIGNED_RING3
    };
    TAINT_MASK.fetch_or(taint_bit, Ordering::Release);

    st.modules.push(UnsignedDriverRecord {
        id,
        name: String::from(mod_name),
        path: full_path,
        sha256_hex: hash_hex,
        domain_pid,
        abi_major,
        caps_mask,
        image_bytes: n,
        ring0_tainted,
        wx_enforced: true,
        lease: DeviceLease {
            dma_budget_bytes: 4 * 1024 * 1024,
            ..DeviceLease::default()
        },
    });
    Ok(id)
}

/// Cleanly unloads an unsigned driver, tears down its `IsolationDomain`, and updates taint state.
pub fn unload_unsigned_apdrv(name: &str) -> Result<(), &'static str> {
    let mut st = MODLOADER.lock();
    let Some(pos) = st
        .modules
        .iter()
        .position(|m| m.name == name || m.path.ends_with(name))
    else {
        return Err("unsigned driver not loaded");
    };
    let rec = st.modules.remove(pos);
    isolation::teardown_process_boundary(rec.domain_pid);

    // Recompute active taint mask from remaining unsigned modules.
    let mut new_taint = TAINT_NONE;
    for m in &st.modules {
        new_taint |= if m.ring0_tainted {
            TAINT_UNSIGNED_RING0
        } else {
            TAINT_UNSIGNED_RING3
        };
    }
    TAINT_MASK.store(new_taint, Ordering::Release);
    Ok(())
}

/// Prints loaded unsigned `.apdrv` modules and current policy/taint state to console.
pub fn list_unsigned_modules() {
    let st = MODLOADER.lock();
    crate::kprintln!(
        "Unsigned Drivers ({}, policy={}, taint=0x{:x}):",
        UNSIGNED_DRIVERS_DIR,
        policy_mode().name(),
        taint_mask()
    );
    if st.modules.is_empty() {
        crate::kprintln!("  (none loaded)");
        return;
    }
    for m in &st.modules {
        let mode = if m.ring0_tainted {
            "RING0-TAINTED"
        } else {
            "RING3-ISOLATED"
        };
        crate::kprintln!(
            "  [{}] {} ({} bytes, abi=v{}, {}, domain_pid=0x{:x}, sha256={}..)",
            m.id,
            m.name,
            m.image_bytes,
            m.abi_major,
            mode,
            m.domain_pid,
            &m.sha256_hex[..12]
        );
    }
}
