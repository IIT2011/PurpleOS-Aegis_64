//! ZYRIX kernel coordinator: the privileged Ring-0 adapter around the
//! pure core in this directory.
//!
//! Boundaries (non-negotiable):
//! - AegisDetect decides trust (via `app_runtime` pub(crate) surface).
//! - AegisFS provides storage; ZYRIX never claims atomicity beyond
//!   the generation-commit protocol implemented below.
//! - The Package Center GUI (`app_id == "zyrix"`) reaches this module
//!   only through the gated `0x111F` dispatch; system-scope activation
//!   additionally requires local-console approval (see `approve`).

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use core::sync::atomic::{AtomicBool, Ordering};

use crate::sync::Spinlock;

use super::abi::{self, Request as AbiRequest};
use super::compat::{check as compat_check, KernelFacts};
use super::constraints::VersionConstraint;
use super::dbgen::{
    DbGen, HistoryEvent, InstalledRow, OwnershipRow, RepoHwm, PROVENANCE_IMPORTED,
    PROVENANCE_ONLINE, STATE_INSTALLED, STATE_QUARANTINED,
};
use super::identity::{PackageId, Version};
use super::index::{IndexEntry, RepoIndex};
use super::metadata::Metadata;
use super::resolver::{Action, Candidate, Installed, Plan};
use super::trust::{PackageClass, TrustResult};
use crate::crypto::sha256::Sha256 as KernelSha256;

#[allow(non_upper_case_globals)]
const ZYrix_DIR: &str = "System/Zyrix";
const MAX_BUNDLE: usize = crate::kernel::apapplication::MAX_BUNDLE_BYTES;
const INDEX_MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Initializing,
    TrustPending,
    Operational,
    Restricted,
    Recovery,
    Degraded,
    FreshnessUncertain,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Initializing => "Initializing",
            Mode::TrustPending => "TrustPending",
            Mode::Operational => "Operational",
            Mode::Restricted => "Restricted",
            Mode::Recovery => "Recovery",
            Mode::Degraded => "Degraded",
            Mode::FreshnessUncertain => "FreshnessUncertain",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RepoCfg {
    pub name: String,
    pub base_url: String,
    pub priority: u32,
}

#[allow(dead_code)]
pub struct PendingSystem {
    digest: [u8; 32],
    prepared: DbGen,
    summary: String,
}

pub struct State {
    pub mode: Mode,
    pub active: Option<DbGen>,
    pub prev: Option<DbGen>,
    pub repos: Vec<RepoCfg>,
    pub sources: Vec<RepoCfg>,
    pub cached_index: Option<RepoIndex>,
    pub cached_index_sha256: [u8; 32],
    pub cached_repo_base: String,
    pub cached_repo_name: String,
    pub pending_system: Option<PendingSystem>,
}

static STATE: Spinlock<State> = Spinlock::new(State {
    mode: Mode::Initializing,
    active: None,
    prev: None,
    repos: alloc::vec::Vec::new(),
    sources: alloc::vec::Vec::new(),
    cached_index: None,
    cached_index_sha256: [0u8; 32],
    cached_repo_base: alloc::string::String::new(),
    cached_repo_name: alloc::string::String::new(),
    pending_system: None,
});

static IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static ACTIVE_SYSTEM: Spinlock<Vec<(String, String)>> = Spinlock::new(alloc::vec::Vec::new());

struct FlightGuard;
impl FlightGuard {
    fn acquire() -> Result<Self, &'static str> {
        if IN_FLIGHT.swap(true, Ordering::SeqCst) {
            return Err("ZYRIX operation already in progress");
        }
        Ok(Self)
    }
}
impl Drop for FlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CallerKind {
    Console,
    Gui,
    /// PIN-elevated GUI terminal caller (sudo): may perform mutating
    /// operations for its own uid/home; system-scope activation allowed.
    Elevated,
}

#[derive(Clone)]
pub(crate) struct Caller {
    kind: CallerKind,
    uid: u16,
    gid: u16,
    home: String,
}

#[allow(dead_code)]
impl Caller {
    fn console() -> Self {
        let acc = crate::kernel::accounts::local();
        let mut buf = [0u8; 28];
        Self {
            kind: CallerKind::Console,
            uid: acc.uid,
            gid: acc.gid,
            home: acc.home(&mut buf).to_owned(),
        }
    }
    pub(crate) fn gui_from_current() -> Self {
        let uid = crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
        let gid = crate::kernel::posix::posix_getegid().clamp(0, u16::MAX as i64) as u16;
        let (home_buf, home_len) = crate::kernel::task::current_home();
        let home = core::str::from_utf8(&home_buf[..home_len])
            .unwrap_or("/Users/User")
            .to_owned();
        Self {
            kind: CallerKind::Gui,
            uid,
            gid,
            home,
        }
    }
    pub(crate) fn elevated_from_current() -> Self {
        let mut c = Self::gui_from_current();
        c.kind = CallerKind::Elevated;
        c
    }
    fn is_console(&self) -> bool {
        self.kind == CallerKind::Console
    }
    /// Console and sudo-elevated callers may activate system-scope
    /// transactions and run privileged operations.
    fn is_privileged(&self) -> bool {
        matches!(self.kind, CallerKind::Console | CallerKind::Elevated)
    }
}

/// Records a denied ZYRIX operation in the kernel audit ring (visible via
/// the audit syscall / `secaudit`). Detail strings stay under 32 bytes.
fn audit_zyrix_denial(caller: &Caller, what: &str) {
    crate::crypto::audit::record(
        crate::crypto::audit::AuditKind::UserSepDenied,
        crate::kernel::posix::posix_getpid() as u32,
        caller.uid as u64,
        what,
    );
}

/// Authorization gate for system-mutating package operations: only the
/// local console or a sudo-verified (Elevated) caller may proceed.
fn require_privileged(caller: &Caller, what: &str) -> Result<(), String> {
    if caller.is_privileged() {
        Ok(())
    } else {
        audit_zyrix_denial(caller, what);
        Err(format!("{what} requires local console or sudo"))
    }
}

/// Removal authorization matrix: boot-critical never; system/exception
/// classes need a privileged caller; user-scope packages may only be
/// removed by the user owning every recorded path (no ownership rows =
/// unproven = denied).
fn authorize_remove(
    caller: &Caller,
    class: u8,
    owned_paths: &[&str],
) -> Result<(), String> {
    match class {
        0 => Err("boot-critical package cannot be removed through ZYRIX".to_string()),
        1 => {
            if caller.is_privileged() {
                Ok(())
            } else {
                audit_zyrix_denial(caller, "zyrix:remove-system");
                Err("system-scope removal requires local console".to_string())
            }
        }
        2 => {
            if caller.is_privileged() {
                return Ok(());
            }
            if !owned_paths.is_empty()
                && owned_paths.iter().all(|path| caller_home_child(caller, path))
            {
                Ok(())
            } else {
                audit_zyrix_denial(caller, "zyrix:remove-foreign-user");
                Err("user-scope removal is limited to the owning user".to_string())
            }
        }
        _ => {
            if caller.is_privileged() {
                Ok(())
            } else {
                audit_zyrix_denial(caller, "zyrix:remove-restricted");
                Err("removal of this package class requires local console".to_string())
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeIntent {
    User,
    System,
}

// ---------- path helpers ----------

fn db_path(gen: u64) -> String {
    format!("{ZYrix_DIR}/db{gen:06}")
}
fn blob_path(slot: u32) -> String {
    format!("{ZYrix_DIR}/b{slot:07}")
}
fn quarantine_path(slot: u32) -> String {
    format!("{ZYrix_DIR}/q{slot:07}")
}
fn index_cache_path(n: u32) -> String {
    format!("{ZYrix_DIR}/i{n:06}")
}
fn repos_path() -> String {
    format!("{ZYrix_DIR}/repos")
}
fn sources_path() -> String {
    format!("{ZYrix_DIR}/sources.dtbase")
}

/// True for paths in the ZYRIX-managed store (generations, blobs,
/// quarantine, index caches). Ownership rows also record per-user
/// activation copies outside this tree.
fn is_store_path(path: &str) -> bool {
    path.trim_start_matches('/').starts_with("System/Zyrix/")
}

/// Per-user activation copy: `Users/<account>/A/<slot>.apapplication`.
/// Ownership rows are attacker-writable state, so only this shape may be
/// deleted as a derived file.
fn is_user_activation_path(path: &str) -> bool {
    let mut parts = path.trim_start_matches('/').split('/');
    parts.next() == Some("Users")
        && parts.next().is_some_and(|user| !user.is_empty())
        && parts.next() == Some("A")
        && parts
            .next()
            .is_some_and(|file| file.ends_with(".apapplication"))
        && parts.next().is_none()
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut s = String::new();
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn parse_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn mode() -> Mode {
    STATE.lock().mode
}

fn trust_present() -> bool {
    crate::kernel::app_runtime::trust_snapshot_view().present
}

fn require_trust() -> Result<(), &'static str> {
    if trust_present() {
        Ok(())
    } else {
        Err("trust policy unavailable (TrustPending)")
    }
}

fn require_operational() -> Result<(), &'static str> {
    match mode() {
        Mode::Operational => Ok(()),
        Mode::FreshnessUncertain => Err("freshness uncertain; re-baseline via console"),
        m => Err(match m {
            Mode::TrustPending => "trust policy unavailable",
            _ => "ZYRIX not operational",
        }),
    }
}

// ---------- low-level file helpers (single sessions) ----------

fn read_file_bytes_from(
    fs: &mut crate::fs::aegisfs_v4::AegisFsV4,
    path: &str,
    cap: usize,
) -> Result<Vec<u8>, &'static str> {
    let clean = path.trim_start_matches('/');
    let ino = fs.lookup(clean).ok_or("file not found")?;
    let size = fs.get_file_size(ino).ok_or("bad file size")?;
    if size > cap {
        return Err("file too large");
    }
    let mut buf = alloc::vec![0u8; size];
    let mut off = 0usize;
    while off < size {
        let n = fs.read_file_at(ino, off, &mut buf[off..]);
        if n == 0 {
            return Err("short file read");
        }
        off += n;
    }
    Ok(buf)
}

fn snapshot_path(path: &str, cap: usize) -> Result<Vec<u8>, &'static str> {
    crate::kernel::storage::with_fs(|fs| read_file_bytes_from(fs, path, cap))
        .ok_or("filesystem unavailable")?
}

fn file_digest(path: &str) -> Result<([u8; 32], usize), &'static str> {
    crate::kernel::storage::with_fs(|fs| {
        let clean = path.trim_start_matches('/');
        let ino = fs.lookup(clean)?;
        let size = fs.get_file_size(ino)?;
        let mut h = KernelSha256::new();
        let mut off = 0usize;
        let mut chunk = [0u8; 4096];
        while off < size {
            let take = (size - off).min(chunk.len());
            let n = fs.read_file_at(ino, off, &mut chunk[..take]);
            if n == 0 {
                return None;
            }
            h.update(&chunk[..n]);
            off += n;
        }
        Some((h.finalize(), size))
    })
    .ok_or("filesystem unavailable")?
    .ok_or("file not found")
}

#[allow(dead_code)]
fn write_new_file(
    path: &str,
    bytes: &[u8],
    uid: u16,
    gid: u16,
    mode_bits: u16,
) -> Result<(), &'static str> {
    let clean = path.trim_start_matches('/').to_owned();
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        if fs.lookup(&clean).is_some() {
            return Err("destination exists");
        }
        let written = fs.write_file_at_owned(&clean, 0, bytes, uid, gid)?;
        if written != bytes.len() {
            return Err("incomplete write");
        }
        fs.set_mode(&clean, mode_bits)?;
        fs.sync()
    })
    .ok_or("filesystem unavailable")?
}

fn delete_file_path(path: &str) -> Result<(), &'static str> {
    let clean = path.trim_start_matches('/').to_owned();
    crate::kernel::storage::with_fs_writable(|fs| {
        let r = fs.delete_file(&clean);
        match r {
            Ok(()) => fs.sync(),
            Err(e) => Err(e),
        }
    })
    .ok_or("filesystem unavailable")?
}

fn list_zyrix_names() -> Vec<String> {
    let mut names = Vec::new();
    let _ = crate::kernel::storage::with_fs(|fs| {
        fs.list_files(|_ino, _t, _s, name| {
            if name.starts_with("System/Zyrix/") {
                names.push(name.to_owned());
            }
        });
    });
    names
}

fn scan_gen_numbers() -> Vec<u64> {
    let mut gens = Vec::new();
    for name in list_zyrix_names() {
        if let Some(suffix) = name.strip_prefix("System/Zyrix/db") {
            if let Ok(g) = suffix.parse::<u64>() {
                gens.push(g);
            }
        }
    }
    gens.sort_unstable();
    gens
}

fn load_gen_bytes(fs: &mut crate::fs::aegisfs_v4::AegisFsV4, gen: u64) -> Option<DbGen> {
    let bytes = read_file_bytes_from(fs, &db_path(gen), 1024 * 1024).ok()?;
    DbGen::decode(&bytes).ok()
}

fn validate_gen_blobs(fs: &mut crate::fs::aegisfs_v4::AegisFsV4, db: &DbGen) -> bool {
    for row in &db.rows {
        if row.blob_slot == 0 || row.state == STATE_QUARANTINED && row.blob_slot == 0 {
            continue;
        }
        let path = if row.state == STATE_QUARANTINED {
            quarantine_path(row.blob_slot)
        } else {
            blob_path(row.blob_slot)
        };
        let clean = path.trim_start_matches('/');
        let Some(ino) = fs.lookup(clean) else {
            return false;
        };
        let Some(size) = fs.get_file_size(ino) else {
            return false;
        };
        if size != row.size as usize {
            return false;
        }
        let mut h = KernelSha256::new();
        let mut off = 0usize;
        let mut chunk = [0u8; 4096];
        while off < size {
            let take = (size - off).min(chunk.len());
            let n = fs.read_file_at(ino, off, &mut chunk[..take]);
            if n == 0 {
                return false;
            }
            h.update(&chunk[..n]);
            off += n;
        }
        if h.finalize() != row.sha256 {
            return false;
        }
    }
    true
}

/// Detached-signature domain for a durable generation file
/// (`System/Zyrix/db%06d.sig`, Creator RSA-2048).
const DB_SIGNATURE_DOMAIN: &[u8] = b"PurpleOS/ZYRIX-DB/v1\0";

fn gen_signature_present(gen: u64) -> bool {
    let sig = format!("{}.sig", db_path(gen));
    crate::kernel::storage::with_fs(|fs| fs.lookup(sig.trim_start_matches('/')).is_some())
        .unwrap_or(false)
}

/// Strongest available authenticity checks for a decoded generation.
/// Must be called outside a `with_fs` session (it re-enters storage).
///
/// A ZPYDB1 trailer only proves internal consistency: an attacker who can
/// rewrite `System/Zyrix` can re-seal a forged database and point rows at
/// their own blobs. This re-authenticates the generation against the
/// Creator signature (when a detached `.sig` exists) and against the live
/// AegisDetect policy for every row that would become ACTIVE_SYSTEM.
fn validate_gen_trust(gen: u64, db: &DbGen) -> bool {
    // The file name must match the generation it claims to be, and the
    // back-pointer must never point forward.
    if db.gen != gen || db.prev_gen > db.gen {
        return false;
    }
    // Class placement must agree with recorded ownership: system rows own
    // store paths, user rows own their activation copy. A rewritten DB
    // cannot promote a user-placed bundle to ACTIVE_SYSTEM this way.
    for o in &db.ownership {
        let Some(row) = db.row(&o.owner_id) else {
            return false;
        };
        if row.class == 1 && !is_store_path(&o.path) {
            return false;
        }
        if row.class == 2 && row.activation_slot > 0 && !is_user_activation_path(&o.path) {
            return false;
        }
    }
    // A detached Creator signature, when present, must verify.
    if gen_signature_present(gen) {
        let Ok(payload) = snapshot_path(&db_path(gen), 1024 * 1024) else {
            return false;
        };
        if !crate::security::aegis_detect::verify_control_file(
            &db_path(gen),
            DB_SIGNATURE_DOMAIN,
            &payload,
        ) {
            return false;
        }
    }
    if !trust_present() {
        // No policy snapshot: mode stays TrustPending and ACTIVE_SYSTEM
        // stays empty, so nothing from this DB can be activated (and no
        // policy epoch exists to compare against).
        return true;
    }
    // A generation written under a newer trust policy cannot be trusted
    // under the current one.
    let policy_epoch = crate::kernel::app_runtime::policy_epoch().0;
    if db.policy_epoch > policy_epoch {
        return false;
    }
    // Every system-application row is re-verified through AegisDetect
    // (bundle signature, id, digest, policy ceilings) and its metadata
    // policy floor. This is what closes the "rewritten DB == system apps"
    // hole with the mechanisms that exist today.
    for row in &db.rows {
        if row.state != STATE_INSTALLED || row.class != 1 || row.blob_slot == 0 {
            continue;
        }
        let path = blob_path(row.blob_slot);
        let Ok(bytes) = snapshot_path(&path, MAX_BUNDLE) else {
            return false;
        };
        let limits = compositor_limits();
        let Ok(bundle) = crate::kernel::apapplication::Bundle::parse(
            &bytes,
            crate::kernel::apapplication::MAX_BUNDLE_BYTES,
            limits,
        ) else {
            return false;
        };
        let Ok(meta) = decode_or_synth_metadata(&bundle) else {
            return false;
        };
        if meta.pkg_id != row.id
            || meta.version != row.version
            || meta.key_id != *bundle.key_id
            || row.key_id != *bundle.key_id
            || meta.min_policy_epoch > policy_epoch
        {
            return false;
        }
        match crate::kernel::app_runtime::verify_bundle_for_zyrix(
            &bytes,
            row.id.as_str(),
            &row.sha256,
            limits,
            false,
        ) {
            TrustResult::Verified { .. } => {}
            _ => return false,
        }
    }
    true
}

fn refresh_active_system() {
    let mut v: Vec<(String, String)> = Vec::new();
    // Without a trust policy nothing is authenticated, so nothing may be
    // exposed as an active system application.
    if trust_present() {
        let st = STATE.lock();
        if let Some(db) = &st.active {
            for row in &db.rows {
                if row.state == STATE_INSTALLED && row.class == 1 && row.blob_slot > 0 {
                    v.push((row.id.to_string(), blob_path(row.blob_slot)));
                }
            }
        }
    }
    *ACTIVE_SYSTEM.lock() = v;
}

/// Called by `app_runtime::application_path` for system-store resolution.
pub fn active_system_path(id: &str) -> Option<String> {
    let guard = ACTIVE_SYSTEM.lock();
    guard.iter().find(|(i, _)| i == id).map(|(_, p)| p.clone())
}

// ---------- generation commit ----------

fn next_history_seq(db: &DbGen) -> u64 {
    db.history.last().map(|e| e.seq + 1).unwrap_or(1)
}

fn append_history(db: &mut DbGen, kind: u8, code: u16, pkg: Option<PackageId>, detail: [u8; 32]) {
    let seq = next_history_seq(db);
    db.history.push(HistoryEvent {
        seq,
        kind,
        code,
        pkg_id: pkg,
        detail_hash: detail,
    });
    if db.history.len() > super::dbgen::MAX_HISTORY {
        let drop_n = db.history.len() - super::dbgen::MAX_HISTORY;
        db.history.drain(..drop_n);
    }
}

/// Durable commit point: candidate generation file written, read back
/// and verified, then `fs.sync()` completes inside the same session.
/// Until this returns Ok the transaction is not committed.
fn commit_generation(mut db: DbGen) -> Result<u64, &'static str> {
    let gen = db.gen;
    let encoded = crate::kernel::storage::with_fs_writable(|fs| -> Result<Vec<u8>, &'static str> {
        db.fs_generation = fs.volume_generation();
        if fs.lookup(&db_path(gen).trim_start_matches('/')).is_some() {
            return Err("generation already exists");
        }
        let bytes = db.encode().map_err(|_| "generation encode failed")?;
        let clean = db_path(gen);
        let clean = clean.trim_start_matches('/');
        let written = fs.write_file_at_owned(clean, 0, &bytes, 0, 0)?;
        if written != bytes.len() {
            return Err("incomplete generation write");
        }
        let _ = fs.set_mode(clean, 0o600);
        let back = read_file_bytes_from(fs, clean, 1024 * 1024)?;
        if back != bytes {
            return Err("generation readback mismatch");
        }
        fs.sync()?;
        Ok(bytes)
    })
    .ok_or("filesystem unavailable")??;
    let _ = encoded;
    // Publish in RAM only after the durable commit point above.
    let may_activate = {
        let mut st = STATE.lock();
        let old_prev = st.active.take();
        st.prev = old_prev;
        st.active = Some(db);
        // Never promote a mode here: Recovery/Restricted/Degraded stay
        // sticky until an explicit console action clears them. A commit
        // is not an authorization to leave a degraded trust posture.
        matches!(
            st.mode,
            Mode::Operational | Mode::FreshnessUncertain | Mode::Initializing
        )
    };
    if may_activate {
        refresh_active_system();
    } else {
        ACTIVE_SYSTEM.lock().clear();
    }
    Ok(gen)
}

fn sort_rows(db: &mut DbGen) {
    db.rows.sort_by(|a, b| a.id.cmp(&b.id));
    db.ownership.sort_by(|a, b| a.path.cmp(&b.path));
}

// ---------- derived-state reconciliation ----------

fn reconcile_derived() {
    let caller = Caller::console();
    let home = caller.home.clone();
    // Rebuild <home>/A from active rows; delete slot files not in rows.
    let active = STATE.lock().active.clone();
    let Some(db) = active else { return };
    let _ = crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        let prefix = format!("{}/A/", home.trim_start_matches('/'));
        let mut present_slots: Vec<u32> = Vec::new();
        let mut to_delete: Vec<String> = Vec::new();
        fs.list_files(|_ino, _t, _s, name| {
            if let Some(rest) = name.strip_prefix(&prefix) {
                if let Some(num) = rest.strip_suffix(".apapplication") {
                    if let Ok(slot) = num.parse::<u32>() {
                        present_slots.push(slot);
                        let expected = db.rows.iter().any(|r| {
                            r.activation_slot == slot && r.state == STATE_INSTALLED && r.class == 2
                        });
                        if !expected {
                            to_delete.push(name.to_owned());
                        }
                    }
                }
            }
        });
        for path in &to_delete {
            let _ = fs.delete_file(path);
        }
        fs.sync()
    });
    crate::kernel::app_runtime::refresh_catalog();
}

// ---------- blob staging ----------

/// Removes staging artifacts (new blobs, activation copies) if a
/// transaction unwinds before its generation is durably committed.
/// Blobs still referenced by the active/previous generation or a pending
/// system transaction are shared and are kept.
struct StagedArtifacts {
    activations: Vec<String>,
    blob_slots: Vec<u32>,
    armed: bool,
}

impl StagedArtifacts {
    fn new() -> Self {
        Self {
            activations: Vec::new(),
            blob_slots: Vec::new(),
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagedArtifacts {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        for path in &self.activations {
            let _ = delete_file_path(path);
        }
        let keep: Vec<u32> = {
            let st = STATE.lock();
            let mut keep = Vec::new();
            for db in [&st.active, &st.prev] {
                if let Some(db) = db {
                    keep.extend(db.rows.iter().map(|r| r.blob_slot));
                }
            }
            if let Some(p) = &st.pending_system {
                keep.extend(p.prepared.rows.iter().map(|r| r.blob_slot));
            }
            keep
        };
        for slot in &self.blob_slots {
            if *slot > 0 && !keep.contains(slot) {
                let _ = delete_file_path(&blob_path(*slot));
            }
        }
    }
}

fn find_existing_blob(sha: &[u8; 32]) -> Option<u32> {
    let st = STATE.lock();
    for db in [&st.active, &st.prev] {
        if let Some(db) = db {
            for row in &db.rows {
                if &row.sha256 == sha && row.blob_slot > 0 && row.state == STATE_INSTALLED {
                    return Some(row.blob_slot);
                }
            }
        }
    }
    None
}

fn stage_bytes_to_slot(bytes: &[u8], uid: u16, gid: u16) -> Result<(u32, [u8; 32]), &'static str> {
    let digest = crate::crypto::sha256::hash(bytes);
    if let Some(slot) = find_existing_blob(&digest) {
        let (h, size) = file_digest(&blob_path(slot))?;
        if h == digest && size == bytes.len() {
            return Ok((slot, digest));
        }
    }
    let result =
        crate::kernel::storage::with_fs_writable(|fs| -> Result<(u32, [u8; 32]), &'static str> {
            let mut slot = 1u32;
            loop {
                if slot > 100_000 {
                    return Err("no free blob slot");
                }
                if fs
                    .lookup(&blob_path(slot).trim_start_matches('/'))
                    .is_none()
                {
                    break;
                }
                slot += 1;
            }
            let clean = blob_path(slot);
            let clean = clean.trim_start_matches('/').to_owned();
            crate::kprintln!("[zyrix] staging {} bytes to {clean}...", bytes.len());
            let written = fs.write_file_at_owned(&clean, 0, bytes, uid, gid)?;
            if written != bytes.len() {
                return Err("incomplete blob write");
            }
            crate::kprintln!("[zyrix] staged OK; verifying readback...");
            let _ = fs.set_mode(&clean, 0o644);
            // Read-back hash verification inside the same session.
            let ino = fs.lookup(&clean).ok_or("blob missing after write")?;
            let mut h = KernelSha256::new();
            let mut roff = 0usize;
            let size = fs.get_file_size(ino).unwrap_or(0);
            let mut chunk = alloc::vec![0u8; 8 * 1024 * 1024];
            while roff < size {
                let take = (size - roff).min(chunk.len());
                let n = fs.read_file_at(ino, roff, &mut chunk[..take]);
                if n == 0 {
                    {
                    crate::kprintln!("[zyrix] readback n=0 at roff={roff} size={size} ino={ino}");
                    return Err("blob readback failed");
                }
                }
                h.update(&chunk[..n]);
                roff += n;
            }
            let got = h.finalize();
            if got != digest {
                return Err("blob digest mismatch after write");
            }
            fs.sync()?;
            Ok((slot, digest))
        })
        .ok_or("filesystem unavailable")?;
    result
}

// ---------- bundle inspection ----------

struct Inspected {
    meta: Metadata,
    digest: [u8; 32],
    trust: TrustResult,
    class: PackageClass,
}

fn compositor_limits() -> (u32, u32) {
    let engine = crate::compositor::COMPOSITOR.lock();
    (engine.width as u32, engine.height as u32)
}

fn decode_or_synth_metadata(
    bundle: &crate::kernel::apapplication::Bundle<'_>,
) -> Result<Metadata, crate::zyrix::ZyrixError> {
    if bundle.metadata.is_empty() {
        let pkg_id = PackageId::new(bundle.id)?;
        Ok(Metadata::new(
            pkg_id,
            *bundle.key_id,
            crate::zyrix::Version {
                major: 0,
                minor: 0,
                patch: 0,
                build: 0,
            },
        ))
    } else {
        Metadata::decode(bundle.metadata)
    }
}

fn inspect_bundle(
    bytes: &[u8],
    expected_id: &str,
    user_placement: bool,
) -> Result<Inspected, String> {
    let digest = crate::crypto::sha256::hash(bytes);
    let limits = compositor_limits();
    let bundle = crate::kernel::apapplication::Bundle::parse(
        bytes,
        crate::kernel::apapplication::MAX_BUNDLE_BYTES,
        limits,
    )
    .map_err(|e| format!("malformed bundle: {e:?}"))?;
    if bundle.id != expected_id {
        return Err("bundle id mismatch".to_string());
    }
    let meta = decode_or_synth_metadata(&bundle).map_err(|e| format!("metadata: {e}"))?;
    if meta.pkg_id.as_str() != bundle.id || &meta.key_id != bundle.key_id {
        return Err("metadata identity mismatch".to_string());
    }
    let class =
        crate::kernel::app_runtime::classify_package(expected_id, bundle.key_id, user_placement);
    let trust = if class == PackageClass::UnsignedException {
        TrustResult::UnsignedException
    } else {
        crate::kernel::app_runtime::verify_bundle_for_zyrix(
            bytes,
            expected_id,
            &digest,
            limits,
            user_placement,
        )
    };
    Ok(Inspected {
        meta,
        digest,
        trust,
        class,
    })
}

fn installed_snapshot() -> Result<Vec<Installed>, &'static str> {
    let st = STATE.lock();
    let Some(db) = st.active.clone() else {
        return Err("no active package database");
    };
    drop(st);
    let mut out = Vec::new();
    for row in &db.rows {
        if row.state != STATE_INSTALLED || row.blob_slot == 0 {
            continue;
        }
        let bytes = snapshot_path(&blob_path(row.blob_slot), MAX_BUNDLE)
            .map_err(|_| "installed blob unreadable")?;
        let limits = compositor_limits();
        let bundle = crate::kernel::apapplication::Bundle::parse(
            &bytes,
            crate::kernel::apapplication::MAX_BUNDLE_BYTES,
            limits,
        )
        .map_err(|_| "installed bundle malformed")?;
        let meta = decode_or_synth_metadata(&bundle).map_err(|_| "installed metadata malformed")?;
        out.push(Installed {
            meta,
            sha256: row.sha256,
        });
    }
    Ok(out)
}

fn kernel_facts(caps_ceiling: u32, priority_ceiling: u32) -> KernelFacts {
    KernelFacts {
        arch: super::Arch::X86_64,
        apexec_abi: 2,
        kernel_iface: crate::kernel::app_runtime::SYS_ABI_VERSION as u32,
        fs_format: 4,
        caps_ceiling,
        priority_ceiling,
        policy_epoch: crate::kernel::app_runtime::policy_epoch(),
    }
}

fn trust_ceilings(trust: &TrustResult) -> (u32, u32) {
    match trust {
        TrustResult::Verified {
            caps_ceiling,
            priority_ceiling,
            ..
        } => (*caps_ceiling, *priority_ceiling),
        _ => (0, 0),
    }
}

// ---------- plan execution ----------

#[derive(Clone)]
enum CandSource {
    Imported(Vec<u8>),
    Index(usize),
}

#[allow(dead_code)]
struct ExecContext {
    candidates: Vec<Candidate>,
    sources: Vec<CandSource>,
    imported_bytes: Option<Vec<u8>>,
}

fn download_to_slot(
    repo_base: &str,
    entry: &IndexEntry,
    uid: u16,
    gid: u16,
) -> Result<(u32, [u8; 32]), &'static str> {
    let (host, port, base_path) = parse_https_url(repo_base)?;
    let art_path = format!(
        "{}/pkgs/{}/{}-{}.apapplication",
        base_path.trim_end_matches('/'),
        entry.id(),
        entry.id(),
        entry.version()
    );
    // Stage via an in-session streaming sink.
    let mut slot_out: u32 = 0;
    let result = crate::kernel::storage::with_fs_writable(|fs| -> Result<[u8; 32], &'static str> {
        let mut slot = 1u32;
        loop {
            if slot > 100_000 {
                return Err("no free blob slot");
            }
            if fs
                .lookup(&blob_path(slot).trim_start_matches('/'))
                .is_none()
            {
                break;
            }
            slot += 1;
        }
        slot_out = slot;
        let clean = blob_path(slot).trim_start_matches('/').to_owned();
        let expected_size = entry.size as usize;
        let fs_ref = fs;
        let mut last_err: &'static str = "download failed";
        for attempt in 0..2u8 {
            if attempt > 0 {
                let _ = fs_ref.delete_file(&clean);
            }
            let mut offset = 0usize;
            let mut hasher = KernelSha256::new();
            let mut sink = |chunk: &[u8]| -> bool {
                let mut coff = 0usize;
                while coff < chunk.len() {
                    let take = (chunk.len() - coff).min(4096);
                    match fs_ref.write_file_at_owned(
                        &clean,
                        offset,
                        &chunk[coff..coff + take],
                        uid,
                        gid,
                    ) {
                        Ok(w) if w == take => {}
                        _ => return false,
                    }
                    offset += take;
                    coff += take;
                }
                hasher.update(chunk);
                offset <= expected_size
            };
            match crate::net::tls::https_get(&host, port, &art_path, &mut sink, expected_size, 30_000)
            {
                Ok(total) => {
                    if total != expected_size {
                        let _ = fs_ref.delete_file(&clean);
                        return Err("download size mismatch");
                    }
                    let digest = hasher.finalize();
                    if digest != entry.sha256 {
                        let _ = fs_ref.delete_file(&clean);
                        return Err("download digest mismatch");
                    }
                    let _ = fs_ref.set_mode(&clean, 0o644);
                    fs_ref.sync()?;
                    return Ok(digest);
                }
                Err(e) => {
                    let _ = fs_ref.delete_file(&clean);
                    last_err = e;
                }
            }
        }
        Err(last_err)
    })
    .ok_or("filesystem unavailable")?;
    let digest = result?;
    Ok((slot_out, digest))
}

fn parse_https_url(url: &str) -> Result<(String, u16, String), &'static str> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("repository URL must use https:// (no plaintext)")?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if hostport.is_empty() || hostport.bytes().any(|b| b <= 0x20) {
        return Err("bad repository URL host");
    }
    let (host, port) = match hostport.split_once(':') {
        Some((h, p)) => (
            h.to_owned(),
            p.parse::<u16>().map_err(|_| "bad repository port")?,
        ),
        None => (hostport.to_owned(), 443u16),
    };
    Ok((host, port, path.to_owned()))
}

fn user_activation_slot(home: &str, caller_uid: u16, caller_gid: u16) -> Result<u32, &'static str> {
    let _ = (caller_uid, caller_gid);
    crate::kernel::storage::with_fs(|fs| {
        let prefix = format!("{}/A/", home.trim_start_matches('/'));
        let mut used: Vec<u32> = Vec::new();
        fs.list_files(|_ino, _t, _s, name| {
            if let Some(rest) = name.strip_prefix(&prefix) {
                if let Some(num) = rest.strip_suffix(".apapplication") {
                    if let Ok(s) = num.parse::<u32>() {
                        used.push(s);
                    }
                }
            }
        });
        let mut slot = 1u32;
        while used.contains(&slot) {
            slot += 1;
            if slot > 100_000 {
                break;
            }
        }
        slot
    })
    .ok_or("filesystem unavailable")
}

/// Write an activation copy at an exact, already-canonical path
/// (relative to the filesystem root). Used for new installs and for
/// repairing the recorded ownership path.
fn write_activation_at(
    path: &str,
    bytes: &[u8],
    uid: u16,
    gid: u16,
) -> Result<(), &'static str> {
    let clean = path.trim_start_matches('/').to_owned();
    if clean.is_empty() {
        return Err("empty activation path");
    }
    let dir = clean.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        if !dir.is_empty() && fs.lookup(dir).is_none() {
            fs.mkdir_owned_mode(dir, uid, gid, 0o700)?;
        }
        if fs.lookup(&clean).is_some() {
            return Err("user activation slot occupied");
        }
        let mut off = 0usize;
        while off < bytes.len() {
            let take = (bytes.len() - off).min(4096);
            let w = fs.write_file_at_owned(&clean, off, &bytes[off..off + take], uid, gid)?;
            if w != take {
                return Err("incomplete activation write");
            }
            off += take;
        }
        if bytes.is_empty() {
            let _ = fs.write_file_at_owned(&clean, 0, &[], uid, gid)?;
        }
        fs.set_mode(&clean, 0o600)?;
        fs.sync()
    })
    .ok_or("filesystem unavailable")?
}

fn write_user_activation(
    home: &str,
    slot: u32,
    bytes: &[u8],
    uid: u16,
    gid: u16,
) -> Result<String, &'static str> {
    // Ownership paths are stored canonical/relative (see dbgen).
    let path = format!(
        "{}/A/{slot:08}.apapplication",
        home.trim_matches('/')
    );
    write_activation_at(&path, bytes, uid, gid)?;
    Ok(path)
}

/// Extract any existing `APDATA01` user data vault from an installed user
/// activation bundle. Missing or unreadable files return an empty vault.
fn extract_existing_user_vault(home: &str, slot: u32) -> crate::kernel::apdata::Vault {
    if slot == 0 {
        return crate::kernel::apdata::Vault::new();
    }
    let path = format!("/{}/A/{slot:08}.apapplication", home.trim_matches('/'));
    let Ok(bytes) = snapshot_path(&path, MAX_BUNDLE) else {
        return crate::kernel::apdata::Vault::new();
    };
    let limits = compositor_limits();
    let Ok(bundle) = crate::kernel::apapplication::Bundle::parse(
        &bytes,
        crate::kernel::apapplication::MAX_BUNDLE_BYTES,
        limits,
    ) else {
        return crate::kernel::apdata::Vault::new();
    };
    crate::kernel::apdata::Vault::decode(bundle.vault, bundle.core_end)
        .unwrap_or_else(|_| crate::kernel::apdata::Vault::new())
}

/// Build the activated `.apapplication` bytes by preserving any existing
/// `APDATA01` user data vault across upgrades and seeding ZYRIX configuration
/// keys strictly outside the immutable Ed25519-signed `APAPP200` core.
fn configure_activation_bundle(
    raw_bundle: &[u8],
    pkg_id: PackageId,
    version: Version,
    gen: u64,
    scope_label: &str,
    previous_vault: Option<&crate::kernel::apdata::Vault>,
) -> Result<Vec<u8>, String> {
    let limits = compositor_limits();
    let parsed = crate::kernel::apapplication::Bundle::parse(
        raw_bundle,
        crate::kernel::apapplication::MAX_BUNDLE_BYTES,
        limits,
    )
    .map_err(|e| format!("activation bundle parse failed: {e:?}"))?;
    let mut vault = crate::kernel::apdata::Vault::decode(parsed.vault, parsed.core_end)
        .unwrap_or_else(|_| crate::kernel::apdata::Vault::new());
    if let Some(prev) = previous_vault {
        vault
            .merge_missing_from(prev)
            .map_err(|e| format!("vault merge failed: {e:?}"))?;
    }
    let ver_str = version.to_string();
    let gen_str = gen.to_string();
    vault
        .set("zyrix.pkg_id", pkg_id.as_str().as_bytes())
        .map_err(|e| format!("vault config failed: {e:?}"))?;
    vault
        .set("zyrix.installed_version", ver_str.as_bytes())
        .map_err(|e| format!("vault config failed: {e:?}"))?;
    vault
        .set("zyrix.installed_gen", gen_str.as_bytes())
        .map_err(|e| format!("vault config failed: {e:?}"))?;
    vault
        .set("zyrix.scope", scope_label.as_bytes())
        .map_err(|e| format!("vault config failed: {e:?}"))?;
    vault
        .set("zyrix.configured", b"1")
        .map_err(|e| format!("vault config failed: {e:?}"))?;
    vault
        .apply_to_bundle(raw_bundle, parsed.core_end)
        .map_err(|e| format!("vault attach failed: {e:?}"))
}

/// Overwrite an existing user activation `.apapplication` atomically (replace
/// in place for `zyrix data` mutations).
fn replace_activation_at(
    path: &str,
    bytes: &[u8],
    uid: u16,
    gid: u16,
) -> Result<(), &'static str> {
    let clean = path.trim_start_matches('/').to_owned();
    let dir = clean.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        if !dir.is_empty() && fs.lookup(dir).is_none() {
            fs.mkdir_owned_mode(dir, uid, gid, 0o700)?;
        }
        if fs.lookup(&clean).is_some() {
            fs.delete_file(&clean)?;
        }
        let mut off = 0usize;
        while off < bytes.len() {
            let take = (bytes.len() - off).min(4096);
            let w = fs.write_file_at_owned(&clean, off, &bytes[off..off + take], uid, gid)?;
            if w != take {
                return Err("incomplete activation write");
            }
            off += take;
        }
        fs.set_mode(&clean, 0o600)?;
        fs.sync()
    })
    .ok_or("filesystem unavailable")?
}

/// Synchronize `<home>/A/index` (`id=slot\n`) with the committed ZYRIX
/// generation database so `app_runtime::refresh_catalog()` immediately exposes
/// newly installed or upgraded user apps to the launcher.
fn sync_user_app_index(
    home: &str,
    uid: u16,
    gid: u16,
    db: &DbGen,
) -> Result<(), &'static str> {
    let home_rel = home.trim_matches('/');
    let dir = format!("{home_rel}/A");
    let index_path = format!("{home_rel}/A/index");
    let mut text = String::new();
    for row in &db.rows {
        if row.state == STATE_INSTALLED && row.activation_slot != 0 && row.owner_uid == uid {
            text.push_str(row.id.as_str());
            text.push('=');
            text.push_str(&row.activation_slot.to_string());
            text.push('\n');
        }
    }
    let bytes = text.as_bytes();
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        if fs.lookup(&dir).is_none() {
            fs.mkdir_owned_mode(&dir, uid, gid, 0o700)?;
        }
        if fs.lookup(&index_path).is_some() {
            fs.delete_file(&index_path)?;
        }
        if !bytes.is_empty() {
            let w = fs.write_file_at_owned(&index_path, 0, bytes, uid, gid)?;
            if w != bytes.len() {
                return Err("incomplete user app index write");
            }
        } else {
            let _ = fs.write_file_at_owned(&index_path, 0, &[], uid, gid)?;
        }
        fs.set_mode(&index_path, 0o600)?;
        fs.sync()
    })
    .ok_or("filesystem unavailable")?
}

/// Inspect or mutate the in-bundle `APDATA01` user data vault inside a single
/// installed `.apapplication` file (`zyrix data <pkg-id> [get|set|del ...]`).
fn op_data(args: &[&str], caller: &Caller) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let pkg_str = args
        .first()
        .copied()
        .ok_or_else(|| "usage: zyrix data <pkg-id> [get <key> | set <key> <value> | del <key>]".to_string())?;
    let pkg_id = PackageId::new(pkg_str).map_err(|_| "bad package id".to_string())?;
    let row = {
        let st = STATE.lock();
        let db = st.active.as_ref().ok_or("no active database")?;
        db.rows
            .iter()
            .find(|r| r.id == pkg_id && r.state == STATE_INSTALLED)
            .cloned()
            .ok_or_else(|| format!("package '{pkg_id}' is not installed"))?
    };
    if row.activation_slot == 0 {
        return Err(format!(
            "package '{pkg_id}' is system-scoped (no per-user .apapplication vault)"
        ));
    }
    if row.owner_uid != caller.uid && !caller.is_privileged() {
        return Err("permission denied for another user's app vault".to_string());
    }
    let rel_path = format!(
        "{}/A/{:08}.apapplication",
        caller.home.trim_matches('/'),
        row.activation_slot
    );
    let abs_path = format!("/{rel_path}");
    let bytes = snapshot_path(&abs_path, MAX_BUNDLE)
        .map_err(|e| format!("failed to read {abs_path}: {e}"))?;
    let limits = compositor_limits();
    let bundle = crate::kernel::apapplication::Bundle::parse(
        &bytes,
        crate::kernel::apapplication::MAX_BUNDLE_BYTES,
        limits,
    )
    .map_err(|e| format!("bundle parse failed: {e:?}"))?;
    let mut vault = crate::kernel::apdata::Vault::decode(bundle.vault, bundle.core_end)
        .map_err(|e| format!("vault decode failed: {e:?}"))?;
    let sub = args.get(1).copied().unwrap_or("list");
    match sub {
        "list" => {
            if vault.is_empty() {
                return Ok(format!("{pkg_id}: vault empty ({abs_path})
"));
            }
            let mut out = format!("{pkg_id}: {} key(s) in {abs_path}
", vault.len());
            for (k, n) in vault.keys() {
                out.push_str(&format!("  {k} ({n} B)
"));
            }
            Ok(out)
        }
        "get" => {
            let key = args
                .get(2)
                .copied()
                .ok_or_else(|| "usage: zyrix data <pkg-id> get <key>".to_string())?;
            match vault.get(key) {
                Some(val) => match core::str::from_utf8(val) {
                    Ok(s) => Ok(format!("{s}
")),
                    Err(_) => Ok(format!("<{} binary bytes>
", val.len())),
                },
                None => Err(format!("key '{key}' not found in {pkg_id} vault")),
            }
        }
        "set" => {
            let key = args
                .get(2)
                .copied()
                .ok_or_else(|| "usage: zyrix data <pkg-id> set <key> <value>".to_string())?;
            if args.len() < 4 {
                return Err("usage: zyrix data <pkg-id> set <key> <value>".to_string());
            }
            let val = args[3..].join(" ");
            vault
                .set(key, val.as_bytes())
                .map_err(|e| format!("vault set failed: {e:?}"))?;
            let updated = vault
                .apply_to_bundle(&bytes, bundle.core_end)
                .map_err(|e| format!("vault encode failed: {e:?}"))?;
            replace_activation_at(&rel_path, &updated, row.owner_uid, row.owner_gid)
                .map_err(|e| e.to_string())?;
            Ok(format!("updated '{key}' inside {abs_path}
"))
        }
        "del" | "delete" | "rm" => {
            let key = args
                .get(2)
                .copied()
                .ok_or_else(|| "usage: zyrix data <pkg-id> del <key>".to_string())?;
            if !vault.delete(key) {
                return Err(format!("key '{key}' not found in {pkg_id} vault"));
            }
            let updated = vault
                .apply_to_bundle(&bytes, bundle.core_end)
                .map_err(|e| format!("vault encode failed: {e:?}"))?;
            replace_activation_at(&rel_path, &updated, row.owner_uid, row.owner_gid)
                .map_err(|e| e.to_string())?;
            Ok(format!("deleted '{key}' from {abs_path}
"))
        }
        other => Err(format!("unknown data subcommand: {other}")),
    }
}

fn execute_plan(
    target_id: PackageId,
    target_constraint: VersionConstraint,
    mut ctx: ExecContext,
    scope: ScopeIntent,
    caller: &Caller,
    provenance: u8,
) -> Result<String, String> {
    let installed = installed_snapshot().map_err(|e| e.to_string())?;
    let candidates_snapshot: Vec<Candidate> = ctx.candidates.clone();
    let plan: Plan = super::resolver::plan_install(
        &[(target_id, target_constraint)],
        &installed,
        &candidates_snapshot,
    )
    .map_err(|e| format!("resolution failed: {e:?}"))?;

    // Stage artifacts and verify trust for every install/upgrade step.
    #[allow(dead_code)]
    struct Staged {
        step_index: usize,
        cand_index: usize,
        blob_slot: u32,
        bytes: Vec<u8>,
        inspected: Inspected,
    }
    let mut staged: Vec<Staged> = Vec::new();
    // Any early return below unwinds the blobs/activation copies written
    // by this attempt; only a durable generation commit disarms it.
    let mut artifacts = StagedArtifacts::new();
    for (step_index, step) in plan.steps.iter().enumerate() {
        if step.action == Action::Remove {
            continue;
        }
        let cand_index = step.candidate_index.ok_or("plan step without candidate")?;
        let cand = &candidates_snapshot[cand_index];
        let user_placement = scope == ScopeIntent::User;
        let (blob_slot, bytes) = match &ctx.sources[cand_index] {
            CandSource::Imported(data) => {
                let (slot, _) =
                    stage_bytes_to_slot(data, caller.uid, caller.gid).map_err(|e| e.to_string())?;
                (slot, data.clone())
            }
            CandSource::Index(entry_idx) => {
                let (index, base) = {
                    let st = STATE.lock();
                    let idx = st.cached_index.clone().ok_or("no online index loaded")?;
                    (idx, st.cached_repo_base.clone())
                };
                let _ = index;
                let entry = {
                    let st = STATE.lock();
                    st.cached_index
                        .as_ref()
                        .and_then(|i| i.entries.get(*entry_idx).cloned())
                        .ok_or("index entry missing")?
                };
                let (slot, _digest) = download_to_slot(&base, &entry, caller.uid, caller.gid)
                    .map_err(|e| e.to_string())?;
                let bytes = snapshot_path(&blob_path(slot), MAX_BUNDLE)
                    .map_err(|e| format!("staged blob unreadable: {e}"))?;
                (slot, bytes)
            }
        };
        artifacts.blob_slots.push(blob_slot);
        let inspected =
            inspect_bundle(&bytes, &cand.meta.pkg_id.to_string(), user_placement).map_err(|e| e)?;
        // The inspected package must be exactly the planned candidate:
        // same id, same version and same artifact digest. Any difference
        // is dependency confusion or a swapped artifact.
        if inspected.meta.pkg_id != cand.meta.pkg_id
            || inspected.meta.version != cand.meta.version
            || inspected.digest != cand.sha256
        {
            return Err(format!(
                "candidate mismatch for {}: planned {} {} sha256={}, inspected {} {} sha256={}",
                cand.meta.pkg_id,
                cand.meta.pkg_id,
                cand.meta.version,
                hex_bytes(&cand.sha256),
                inspected.meta.pkg_id,
                inspected.meta.version,
                hex_bytes(&inspected.digest)
            ));
        }
        if !inspected.trust.allows_install() {
            return Err(format!("trust denied: {:?}", inspected.trust));
        }
        let (caps, prio) = trust_ceilings(&inspected.trust);
        compat_check(&inspected.meta, &kernel_facts(caps, prio))
            .map_err(|e| format!("incompatible: {e:?}"))?;
        if inspected.class.is_boot_critical() {
            return Err("boot-critical packages are immutable through ZYRIX".to_string());
        }
        staged.push(Staged {
            step_index,
            cand_index,
            blob_slot,
            bytes,
            inspected,
        });
    }

    // Build the prepared generation.
    let (mut new_db, base_gen) = {
        let st = STATE.lock();
        let active = st.active.clone().ok_or("no active database")?;
        (active.clone(), active.gen)
    };
    let _ = base_gen;
    let next_gen = {
        let gens = scan_gen_numbers();
        gens.iter().max().copied().unwrap_or(0) + 1
    };
    let superseded: Vec<PackageId> = staged.iter().map(|s| s.inspected.meta.pkg_id).collect();
    let prev_user_slots: Vec<(PackageId, u32)> = new_db
        .rows
        .iter()
        .filter(|r| {
            superseded.contains(&r.id)
                && r.activation_slot != 0
                && r.owner_uid == caller.uid
        })
        .map(|r| (r.id, r.activation_slot))
        .collect();
    new_db.rows.retain(|r| !superseded.contains(&r.id));
    new_db
        .ownership
        .retain(|o| !superseded.contains(&o.owner_id));
    let trust_epoch = crate::kernel::app_runtime::policy_epoch().0;
    for s in &staged {
        let step = &plan.steps[s.step_index];
        let class_byte = match s.inspected.class {
            PackageClass::UserApp => 2u8,
            PackageClass::SystemApp => 1u8,
            PackageClass::SystemCore => 0u8,
            PackageClass::UnsignedException => 3u8,
            PackageClass::Unknown => 4u8,
        };
        let mut row = InstalledRow {
            id: s.inspected.meta.pkg_id,
            version: s.inspected.meta.version,
            key_id: s.inspected.meta.key_id,
            sha256: s.inspected.digest,
            size: s.bytes.len() as u32,
            class: class_byte,
            provenance,
            blob_slot: s.blob_slot,
            activation_slot: 0,
            owner_uid: caller.uid,
            owner_gid: caller.gid,
            caps: s.inspected.meta.caps_required,
            priority: s.inspected.meta.priority_req,
            state: STATE_INSTALLED,
        };
        if scope == ScopeIntent::User {
            row.activation_slot = user_activation_slot(&caller.home, caller.uid, caller.gid)
                .map_err(|e| e.to_string())?;
            let prev_vault = prev_user_slots
                .iter()
                .find(|(id, _)| *id == row.id)
                .map(|(_, slot)| extract_existing_user_vault(&caller.home, *slot));
            let configured_bytes = configure_activation_bundle(
                &s.bytes,
                row.id,
                row.version,
                next_gen,
                "user",
                prev_vault.as_ref(),
            )?;
            let path = write_user_activation(
                &caller.home,
                row.activation_slot,
                &configured_bytes,
                caller.uid,
                caller.gid,
            )
            .map_err(|e| e.to_string())?;
            artifacts.activations.push(path.clone());
            new_db.ownership.push(OwnershipRow {
                path,
                owner_id: row.id,
                sha256: row.sha256,
            });
        } else {
            new_db.ownership.push(OwnershipRow {
                path: blob_path(row.blob_slot),
                owner_id: row.id,
                sha256: row.sha256,
            });
        }
        let _ = step;
        new_db.rows.push(row);
    }
    new_db.gen = next_gen;
    new_db.prev_gen = new_db.gen.wrapping_sub(1);
    // prev_gen must name the previously active generation for retention.
    new_db.prev_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
    new_db.policy_epoch = trust_epoch;
    sort_rows(&mut new_db);
    append_history(
        &mut new_db,
        if provenance == PROVENANCE_IMPORTED {
            3
        } else {
            1
        },
        0,
        Some(target_id),
        staged
            .first()
            .map(|s| s.inspected.digest)
            .unwrap_or([0u8; 32]),
    );

    // System-scope activation gate: GUI prepares, console activates.
    if scope == ScopeIntent::System && !caller.is_privileged() {
        let mut canon = new_db.clone();
        canon.fs_generation = 0;
        let digest = match canon.encode() {
            Ok(bytes) => crate::crypto::sha256::hash(&bytes),
            Err(_) => return Err("generation encode failed".to_string()),
        };
        let mut summary = String::from("prepared system transaction:\n");
        for s in &staged {
            summary.push_str(&format!(
                "  {} {} sha256={}\n",
                s.inspected.meta.pkg_id,
                s.inspected.meta.version,
                hex_bytes(&s.inspected.digest)
            ));
        }
        summary.push_str(&format!(
            "approval digest (console: zyrix approve <digest>): {}\n",
            hex_bytes(&digest)
        ));
        let mut st = STATE.lock();
        st.pending_system = Some(PendingSystem {
            digest,
            prepared: new_db,
            summary: summary.clone(),
        });
        drop(st);
        // The prepared generation owns these blobs until approve/drop.
        artifacts.disarm();
        return Ok(summary);
    }

    // On failure the guard removes the staging artifacts; on success the
    // generation is the durable authority and they are kept.
    let committed_db_snapshot = new_db.clone();
    let committed = commit_generation(new_db).map_err(|e| e.to_string())?;
    artifacts.disarm();
    if scope == ScopeIntent::User {
        let _ = sync_user_app_index(&caller.home, caller.uid, caller.gid, &committed_db_snapshot);
        crate::kernel::app_runtime::refresh_catalog();
    }
    let _ = &mut ctx;
    Ok(format!(
        "committed generation {committed}: {} step(s) applied",
        staged.len()
    ))
}

// ---------- repository engine ----------

fn load_sources() -> Vec<RepoCfg> {
    match snapshot_path(&sources_path(), 16 * 1024) {
        Ok(bytes) => parse_repos(&bytes),
        Err(_) => Vec::new(),
    }
}

fn op_source_list() -> Result<String, &'static str> {
    let sources = {
        let st = STATE.lock();
        if st.sources.is_empty() {
            drop(st);
            load_sources()
        } else {
            st.sources.clone()
        }
    };
    if sources.is_empty() {
        return Ok("no source repositories configured (System/Zyrix/sources.dtbase)\n".to_string());
    }
    let mut s = String::from("source repositories:\n");
    for r in &sources {
        s.push_str(&format!("  {} {} priority={}\n", r.name, r.base_url, r.priority));
    }
    Ok(s)
}

fn github_owner_repo(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if host != "github.com" {
        return None;
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return None;
    }
    let repo = segs[segs.len() - 1].strip_suffix(".git")?;
    Some((segs[segs.len() - 2].to_owned(), repo.to_owned()))
}

fn find_applications(json: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < json.len() {
        if json[i] == b'"' {
            if let Some(rel) = json[i + 1..].iter().position(|&b| b == b'"') {
                let candidate = &json[i + 1..i + 1 + rel];
                if candidate.ends_with(b".apapplication") {
                    if let Ok(s) = core::str::from_utf8(candidate) {
                        out.push(s.to_owned());
                    }
                }
                i += 1 + rel;
                continue;
            }
            break;
        }
        i += 1;
    }
    out
}

fn github_api_get(owner: &str, repo: &str, suffix: &str, cap: usize) -> Result<Vec<u8>, &'static str> {
    let path = format!("/repos/{owner}/{repo}{suffix}");
    crate::net::tls::https_get_vec("api.github.com", 443, &path, cap, 20_000)
}

fn op_source_test(filter: &str) -> Result<String, String> {
    if mode() == Mode::Initializing {
        return Err("ZYRIX still initializing".to_string());
    }
    let sources = {
        let st = STATE.lock();
        if st.sources.is_empty() {
            drop(st);
            load_sources()
        } else {
            st.sources.clone()
        }
    };
    if sources.is_empty() {
        return Err("no source repositories configured (System/Zyrix/sources.dtbase)".to_string());
    }
    let mut out = String::new();
    for src in &sources {
        if !filter.is_empty() && src.name != filter {
            continue;
        }
        out.push_str(&format!("source {} {}:\n", src.name, src.base_url));
        let Some((owner, repo)) = github_owner_repo(&src.base_url) else {
            out.push_str("  ERROR: not an https://github.com/<owner>/<repo>.git URL\n");
            continue;
        };
        match github_api_get(&owner, &repo, "", 64 * 1024) {
            Err(e) => {
                out.push_str(&format!("  connectivity: FAIL ({e})\n"));
            }
            Ok(_) => {
                out.push_str("  connectivity: OK (api.github.com reachable, repository exists)\n");
                match github_api_get(&owner, &repo, "/git/trees/HEAD?recursive=1", 16 * 1024 * 1024) {
                    Ok(json) => {
                        let bundles = find_applications(&json);
                        if bundles.is_empty() {
                            out.push_str("  .apapplication bundles: NONE FOUND (source-only; build from source)\n");
                        } else {
                            out.push_str("  .apapplication bundles found:\n");
                            for b in &bundles {
                                out.push_str(&format!("    {b}\n"));
                            }
                        }
                    }
                    Err(e) => out.push_str(&format!("  tree listing: FAIL ({e})\n")),
                }
            }
        }
    }
    if out.is_empty() {
        out.push_str("no matching source\n");
    }
    Ok(out)
}

fn find_quoted_suffix(json: &[u8], suffix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < json.len() {
        if json[i] == b'"' {
            if let Some(rel) = json[i + 1..].iter().position(|&b| b == b'"') {
                let candidate = &json[i + 1..i + 1 + rel];
                if let Ok(s) = core::str::from_utf8(candidate) {
                    if s.ends_with(suffix) {
                        out.push(s.to_owned());
                    }
                }
                i += 1 + rel;
                continue;
            }
            break;
        }
        i += 1;
    }
    out
}

fn toml_top_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        if let Some(rest) = line.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(v) = rest.strip_prefix('=') {
                let v = v.trim().trim_matches('"');
                if !v.is_empty() {
                    return Some(v.to_owned());
                }
            }
        }
    }
    None
}

/// Extract the base64 `content` field from a GitHub contents-API JSON
/// response (newlines inside the string are dropped).
fn extract_json_content_field(json: &[u8]) -> Option<Vec<u8>> {
    let needle = b"\"content\"";
    let start = json.windows(needle.len()).position(|w| w == needle)?;
    let rest = &json[start + needle.len()..];
    let quote = rest.iter().position(|&b| b == b'"')?;
    let mut out: Vec<u8> = Vec::new();
    let mut i = quote + 1;
    while i < rest.len() {
        match rest[i] {
            b'"' => return Some(out),
            b'\\' => i += 1, // skip escaped char (e.g. \n)
            b => out.push(b),
        }
        i += 1;
    }
    None
}

/// Browse buildable applications in each configured git source
/// repository: lists `applications/<dir>/app.toml` manifests from the
/// GitHub tree and fetches each manifest for id/name/version.
fn op_source_apps(filter: &str) -> Result<String, String> {
    if mode() == Mode::Initializing {
        return Err("ZYRIX still initializing".to_string());
    }
    let sources = {
        let st = STATE.lock();
        if st.sources.is_empty() {
            drop(st);
            load_sources()
        } else {
            st.sources.clone()
        }
    };
    if sources.is_empty() {
        return Err("no source repositories configured (System/Zyrix/sources.dtbase)".to_string());
    }
    let mut out = String::new();
    for src in &sources {
        if !filter.is_empty() && src.name != filter {
            continue;
        }
        out.push_str(&format!("source {} {}:\n", src.name, src.base_url));
        let Some((owner, repo)) = github_owner_repo(&src.base_url) else {
            out.push_str("  ERROR: not an https://github.com/<owner>/<repo>.git URL\n");
            continue;
        };
        let tree = match github_api_get(&owner, &repo, "/git/trees/HEAD?recursive=1", 16 * 1024 * 1024) {
            Ok(j) => j,
            Err(e) => {
                out.push_str(&format!("  tree listing: FAIL ({e})\n"));
                continue;
            }
        };
        let bundles = find_applications(&tree);
        let manifests: Vec<String> = find_quoted_suffix(&tree, "/app.toml")
            .into_iter()
            .filter(|p| {
                p.starts_with("applications/")
                    && p.matches('/').count() == 2
            })
            .collect();
        if manifests.is_empty() && bundles.is_empty() {
            out.push_str("  no applications found\n");
            continue;
        }
        for path in &bundles {
            out.push_str(&format!("  bundle: {path}\n"));
        }
        for path in &manifests {
            let dir = path
                .strip_prefix("applications/")
                .and_then(|r| r.strip_suffix("/app.toml"))
                .unwrap_or("");
            let api_suffix = format!("/contents/{path}?ref=HEAD");
            match github_api_get(&owner, &repo, &api_suffix, 64 * 1024) {
                Ok(json) => {
                    // Contents API: JSON with base64 "content" field.
                    let decoded = extract_json_content_field(&json)
                        .and_then(|b64| crate::net::tls_prim::base64_decode(&b64));
                    let text_owned = decoded
                        .as_deref()
                        .map(|b| core::str::from_utf8(b).unwrap_or("").to_owned())
                        .unwrap_or_default();
                    let text = text_owned.as_str();
                    let id = toml_top_value(text, "id").unwrap_or_else(|| "?".to_string());
                    let name = toml_top_value(text, "name").unwrap_or_else(|| "?".to_string());
                    let version =
                        toml_top_value(text, "version").unwrap_or_else(|| "?".to_string());
                    out.push_str(&format!(
                        "  {dir}: id={id} name=\"{name}\" version={version} (source-only; build & import)\n"
                    ));
                }
                Err(e) => {
                    out.push_str(&format!("  {dir}: manifest fetch FAIL ({e})\n"));
                }
            }
        }
    }
    if out.is_empty() {
        out.push_str("no matching source\n");
    }
    Ok(out)
}

fn bundle_id_of(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 0x30 || &bytes[..8] != b"APAPP200" {
        return None;
    }
    let field = &bytes[0x10..0x30];
    let end = field.iter().position(|&b| b == 0)?;
    core::str::from_utf8(&field[..end]).ok().map(|s| s.to_owned())
}

/// Download a published release bundle from a git source repository
/// and install it through the normal trust/resolve/stage/commit
/// pipeline. `app_query` is a package id (e.g. `terminal`) or a
/// source directory name (e.g. `purple-terminal`).
fn op_source_install(
    source_filter: &str,
    app_query: &str,
    scope: ScopeIntent,
    caller: &Caller,
) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let sources = {
        let st = STATE.lock();
        if st.sources.is_empty() {
            drop(st);
            load_sources()
        } else {
            st.sources.clone()
        }
    };
    if sources.is_empty() {
        return Err("no source repositories configured (System/Zyrix/sources.dtbase)".to_string());
    }
    let src = sources
        .iter()
        .find(|s| source_filter.is_empty() || s.name == source_filter)
        .ok_or_else(|| format!("unknown source '{source_filter}'"))?
        .clone();
    let Some((owner, repo)) = github_owner_repo(&src.base_url) else {
        return Err("source is not an https://github.com/<owner>/<repo>.git URL".to_string());
    };
    // Resolve directory-style queries (purple-terminal) to package ids
    // (terminal) via the source tree manifests.
    let target_id: Option<String> = match PackageId::new(app_query) {
        Ok(pid) => Some(pid.to_string()),
        Err(_) => {
            let tree = github_api_get(&owner, &repo, "/git/trees/HEAD?recursive=1", 16 * 1024 * 1024)
                .map_err(|e| format!("tree listing failed: {e}"))?;
            let manifest_path = format!("applications/{app_query}/app.toml");
            if find_quoted_suffix(&tree, "/app.toml").iter().any(|p| p == &manifest_path) {
                let suffix = format!("/contents/{manifest_path}?ref=HEAD");
                let json = github_api_get(&owner, &repo, &suffix, 64 * 1024)
                    .map_err(|e| format!("manifest fetch failed: {e}"))?;
                let decoded = extract_json_content_field(&json)
                    .and_then(|b64| crate::net::tls_prim::base64_decode(&b64));
                let text = decoded
                    .as_deref()
                    .map(|b| core::str::from_utf8(b).unwrap_or("").to_owned())
                    .unwrap_or_default();
                toml_top_value(&text, "id")
            } else {
                None
            }
        }
    };
    // Latest GitHub release + its .apapplication assets.
    let release_json = github_api_get(&owner, &repo, "/releases/latest", 256 * 1024).map_err(|_| {
        format!(
            "no GitHub release published for {owner}/{repo} yet (source-only repository). \
             Build `{app_query}` on a host (see `zyrix source apps`), then install the \
             bundle with `zyrix import <path>` — or publish a release with .apapplication assets."
        )
    })?;
    let mut urls: Vec<String> = find_quoted_suffix(&release_json, ".apapplication")
        .into_iter()
        .filter(|u| u.starts_with("https://"))
        .collect();
    if urls.is_empty() {
        return Err(format!(
            "latest release of {owner}/{repo} has no .apapplication assets. \
             Build from source and `zyrix import` the bundle instead."
        ));
    }
    // Prefer an asset whose filename stem matches the target id.
    if let Some(tid) = &target_id {
        urls.sort_by_key(|u| {
            let stem = u.rsplit('/').next().unwrap_or("");
            let stem = stem.strip_suffix(".apapplication").unwrap_or(stem);
            stem != tid.as_str()
        });
    }
    let mut chosen: Option<(String, Vec<u8>)> = None;
    for url in &urls {
        let (host, port, path) = parse_https_url(url).map_err(|e| e.to_string())?;
        crate::kprintln!("[zyrix] downloading from {host}...");
        let bytes = crate::net::tls::https_get_vec(&host, port, &path, MAX_BUNDLE, 60_000)
            .map_err(|e| format!("asset download failed: {e}"))?;
        let Some(bid) = bundle_id_of(&bytes) else {
            continue;
        };
        if target_id.as_deref().map(|t| t == bid).unwrap_or(true) {
            chosen = Some((bid, bytes));
            break;
        }
    }
    let (bundle_id, bytes) =
        chosen.ok_or_else(|| format!("no release asset provides package '{app_query}'"))?;
    let user_placement = scope == ScopeIntent::User;
    crate::kprintln!("[zyrix] downloaded {} bytes; verifying {bundle_id}...", bytes.len());
    let inspected = inspect_bundle(&bytes, &bundle_id, user_placement)?;
    crate::kprintln!("[zyrix] verified OK; installing into AegisFS...");
    if inspected.class == PackageClass::UnsignedException {
        return Err(format!(
            "refusing unsigned-exception package '{bundle_id}' from source install"
        ));
    }
    if !inspected.trust.allows_install() {
        return Err(format!("trust denied: {:?}", inspected.trust));
    }
    let (caps, prio) = trust_ceilings(&inspected.trust);
    compat_check(&inspected.meta, &kernel_facts(caps, prio))
        .map_err(|e| format!("incompatible: {e:?}"))?;
    let cand = Candidate {
        meta: inspected.meta.clone(),
        sha256: inspected.digest,
        size: bytes.len() as u32,
    };
    execute_plan(
        inspected.meta.pkg_id,
        VersionConstraint::exact(inspected.meta.version),
        ExecContext {
            candidates: alloc::vec![cand],
            sources: alloc::vec![CandSource::Imported(bytes)],
            imported_bytes: None,
        },
        scope,
        caller,
        PROVENANCE_ONLINE,
    )
}

fn load_repos() -> Vec<RepoCfg> {
    match snapshot_path(&repos_path(), 16 * 1024) {
        Ok(bytes) => parse_repos(&bytes),
        Err(_) => Vec::new(),
    }
}

fn parse_repos(bytes: &[u8]) -> Vec<RepoCfg> {
    let mut out = Vec::new();
    let Ok(text) = core::str::from_utf8(bytes) else {
        return out;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(3, '|');
        let (Some(name), Some(url), Some(prio)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let Ok(priority) = prio.trim().parse::<u32>() {
            out.push(RepoCfg {
                name: name.trim().to_owned(),
                base_url: url.trim().to_owned(),
                priority,
            });
        }
    }
    out
}

fn save_repos(repos: &[RepoCfg]) -> Result<(), &'static str> {
    let mut text =
        String::from("# ZYRIX online repositories (https only; configuration grants no trust)\n");
    for r in repos {
        text.push_str(&format!("{}|{}|{}\n", r.name, r.base_url, r.priority));
    }
    let bytes = text.as_bytes();
    let clean = repos_path().trim_start_matches('/').to_owned();
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        let written = fs.write_file_at_owned(&clean, 0, bytes, 0, 0)?;
        if written != bytes.len() {
            return Err("incomplete repo config write");
        }
        let _ = fs.truncate_file(&clean, bytes.len());
        let _ = fs.set_mode(&clean, 0o600);
        fs.sync()
    })
    .ok_or("filesystem unavailable")?
}

fn fetch_index_for_repo(repo: &RepoCfg) -> Result<(RepoIndex, [u8; 32], Vec<u8>), &'static str> {
    let (host, port, base_path) = parse_https_url(&repo.base_url)?;
    let base = base_path.trim_end_matches('/');
    let index_path = format!("{base}/index.zidx");
    let sig_path = format!("{base}/index.zidx.sig");
    let index_bytes =
        crate::net::tls::https_get_vec(&host, port, &index_path, INDEX_MAX_BYTES, 30_000)?;
    let sig_bytes = crate::net::tls::https_get_vec(&host, port, &sig_path, 4096, 30_000)?;
    let sig_text = core::str::from_utf8(&sig_bytes).map_err(|_| "bad index signature encoding")?;
    let sig_hex = sig_text.trim();
    if sig_hex.len() != 512
        || !crate::security::aegis_detect::verify_repo_index(&index_bytes, sig_hex.as_bytes())
    {
        return Err("repository index signature invalid");
    }
    let index = RepoIndex::decode(&index_bytes).map_err(|_| "malformed repository index")?;
    let digest = crate::crypto::sha256::hash(&index_bytes);
    Ok((index, digest, index_bytes))
}

fn cache_index_bytes(bytes: &[u8]) -> Result<u32, &'static str> {
    crate::kernel::storage::with_fs_writable(|fs| -> Result<u32, &'static str> {
        let mut slot = 1u32;
        loop {
            if fs
                .lookup(&index_cache_path(slot).trim_start_matches('/'))
                .is_none()
            {
                break;
            }
            slot += 1;
            if slot > 100_000 {
                return Err("no free index cache slot");
            }
        }
        let clean = index_cache_path(slot).trim_start_matches('/').to_owned();
        let written = fs.write_file_at_owned(&clean, 0, bytes, 0, 0)?;
        if written != bytes.len() {
            return Err("incomplete index cache write");
        }
        // Keep only the newest cache generation.
        let mut old: Vec<String> = Vec::new();
        fs.list_files(|_ino, _t, _s, name| {
            if name.starts_with("System/Zyrix/i") && name != clean {
                old.push(name.to_owned());
            }
        });
        for p in old {
            let _ = fs.delete_file(&p);
        }
        fs.sync()?;
        Ok(slot)
    })
    .ok_or("filesystem unavailable")?
}

fn repo_refresh_internal(repo_name: Option<&str>, establish: bool) -> Result<String, &'static str> {
    let _flight = FlightGuard::acquire()?;
    repo_refresh_locked(repo_name, establish)
}

/// Refresh assuming the caller already holds the flight guard
/// (install/repair arms acquire it for the whole operation).
fn repo_refresh_locked(repo_name: Option<&str>, establish: bool) -> Result<String, &'static str> {
    require_operational_or_establish(establish)?;
    let repos = {
        let st = STATE.lock();
        if st.repos.is_empty() {
            drop(st);
            load_repos()
        } else {
            st.repos.clone()
        }
    };
    let candidates: Vec<RepoCfg> = match repo_name {
        Some(name) => alloc::vec![repos
            .iter()
            .find(|r| r.name == name)
            .cloned()
            .ok_or("unknown repository")?],
        None => {
            if repos.is_empty() {
                return Err(
                    "no repository configured (add one with: zyrix repo add <name> <https-url>)",
                );
            }
            let mut sorted = repos.clone();
            sorted.sort_by_key(|r| r.priority);
            sorted
        }
    };
    let mut fetched: Option<(RepoCfg, RepoIndex, [u8; 32], Vec<u8>)> = None;
    let mut last_fetch_err: &'static str = "repository refresh failed";
    for cand in candidates {
        match fetch_index_for_repo(&cand) {
            Ok((idx, dig, raw)) => {
                fetched = Some((cand, idx, dig, raw));
                break;
            }
            Err(e) => {
                last_fetch_err = e;
            }
        }
    }
    let (repo, index, digest, bytes) = fetched.ok_or(last_fetch_err)?;
    // TUF freeze-attack & clock-skew protection using SNTP/RTC Unix epoch.
    let now_unix = crate::net::sntp::unix_now();
    if now_unix > 1_700_000_000 {
        let now_u = now_unix as u64;
        if index.header.not_after_unix > 0 && now_u > index.header.not_after_unix {
            return Err("repository index expired (not_after_unix exceeded)");
        }
        if index.header.issued_unix > now_u.saturating_add(86_400) {
            return Err("repository index issued_unix is in the future");
        }
    }
    // HWM / freshness gate.
    let (hwm_epoch, hwm_sha) = {
        let st = STATE.lock();
        match st
            .active
            .as_ref()
            .and_then(|db| db.hwm(&index.header.repo_id))
        {
            Some(h) => (h.epoch, Some(h.index_sha256)),
            None => (0u64, None),
        }
    };
    let accepted = index.header.epoch > hwm_epoch
        || (index.header.epoch == hwm_epoch && hwm_sha.map(|h| h == digest).unwrap_or(false));
    if !accepted && !establish {
        return Err("stale index (epoch not above high-water mark)");
    }
    if establish && index.header.epoch < hwm_epoch {
        return Err("fetched index is older than stored high-water mark (rollback evidence); refusing to lower it");
    }
    if establish && index.header.epoch == hwm_epoch {
        if let Some(stored) = hwm_sha {
            if stored != digest {
                return Err("fetched index digest differs from the stored high-water mark at the same epoch; refusing to re-baseline");
            }
        }
    }
    let slot = cache_index_bytes(&bytes)?;
    // policy epoch floor
    let policy_epoch = crate::kernel::app_runtime::policy_epoch().0;
    if index.header.min_policy_epoch > policy_epoch {
        return Err("index requires a newer trust policy epoch");
    }
    {
        let mut st = STATE.lock();
        st.cached_index = Some(index.clone());
        st.cached_index_sha256 = digest;
        st.cached_repo_base = repo.base_url.clone();
        st.cached_repo_name = index.header.repo_id.clone();
        st.repos = repos;
    }
    let clear_freshness = establish && mode() == Mode::FreshnessUncertain;
    if establish || index.header.epoch > hwm_epoch {
        // Advance HWM durably via a new generation.
        let mut new_db = STATE
            .lock()
            .active
            .clone()
            .ok_or("no active database for baseline")?;
        let fs_gen = crate::kernel::storage::with_fs(|fs| fs.volume_generation()).unwrap_or(0);
        new_db.hwms.retain(|h| h.repo_id != index.header.repo_id);
        new_db.hwms.push(RepoHwm {
            repo_id: index.header.repo_id.clone(),
            epoch: index.header.epoch,
            index_sha256: digest,
            fs_generation: fs_gen,
        });
        new_db.gen = scan_gen_numbers().iter().max().copied().unwrap_or(0) + 1;
        new_db.prev_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
        new_db.policy_epoch = policy_epoch;
        sort_rows(&mut new_db);
        append_history(&mut new_db, 9, 0, None, digest);
        commit_generation(new_db)?;
        // `doctor baseline` is the explicit console action that clears a
        // freshness-uncertain posture (the new generation's fs witness is
        // current). It never clears Recovery/Restricted/Degraded.
        if clear_freshness {
            let mut st = STATE.lock();
            if st.mode == Mode::FreshnessUncertain {
                st.mode = Mode::Operational;
            }
        }
    }
    Ok(format!(
        "repository {} epoch {} ({} entries, cache i{:06})",
        index.header.repo_id,
        index.header.epoch,
        index.entries.len(),
        slot
    ))
}

fn require_operational_or_establish(establish: bool) -> Result<(), &'static str> {
    if establish {
        require_trust()?;
        if mode() == Mode::Operational
            || mode() == Mode::FreshnessUncertain
            || mode() == Mode::Restricted
        {
            Ok(())
        } else {
            Err("cannot establish baseline in current mode")
        }
    } else {
        require_operational()
    }
}

fn ensure_index_loaded() -> Result<(), &'static str> {
    if STATE.lock().cached_index.is_some() {
        return Ok(());
    }
    repo_refresh_internal(None, false)?;
    Ok(())
}

// ---------- operations ----------

fn op_status() -> String {
    let st = STATE.lock();
    let trust = crate::kernel::app_runtime::trust_snapshot_view();
    let mut s = format!(
        "ZYRIX mode={} policy_epoch={} signers={}\n",
        st.mode.as_str(),
        trust.epoch.0,
        trust.signer_count
    );
    match &st.active {
        Some(db) => {
            s.push_str(&format!(
                "database generation {} (prev {}), {} package(s), {} ownership row(s)\n",
                db.gen,
                db.prev_gen,
                db.rows.len(),
                db.ownership.len()
            ));
            for h in &db.hwms {
                s.push_str(&format!(
                    "  repo {} high-water epoch {}\n",
                    h.repo_id, h.epoch
                ));
            }
        }
        None => s.push_str("database: none loaded\n"),
    }
    if let Some(idx) = &st.cached_index {
        s.push_str(&format!(
            "cached index: {} epoch {} ({} entries)\n",
            idx.header.repo_id,
            idx.header.epoch,
            idx.entries.len()
        ));
    }
    s
}

fn op_list() -> Result<String, &'static str> {
    let st = STATE.lock();
    let Some(db) = &st.active else {
        return Err("no active package database");
    };
    let mut s = String::from("installed packages:\n");
    if db.rows.is_empty() {
        s.push_str("  (none)\n");
    }
    for r in &db.rows {
        s.push_str(&format!(
            "  {} {} class={} state={} provenance={}\n",
            r.id, r.version, r.class, r.state, r.provenance
        ));
    }
    Ok(s)
}

fn op_info(id: &str) -> Result<String, &'static str> {
    let pid = PackageId::new(id).map_err(|_| "bad package id")?;
    let st = STATE.lock();
    let db = st.active.as_ref().ok_or("no active database")?;
    let Some(row) = db.row(&pid) else {
        return Err("package not installed");
    };
    Ok(format!(
        "{} {} classes={} sha256={} blob_slot={} activation_slot={} uid={} caps={:#x} priority={} state={}\n",
        row.id,
        row.version,
        row.class,
        hex_bytes(&row.sha256),
        row.blob_slot,
        row.activation_slot,
        row.owner_uid,
        row.caps,
        row.priority,
        row.state
    ))
}

fn op_search(query: &str) -> Result<String, &'static str> {
    let q = query.to_ascii_lowercase();
    let mut s = String::new();
    // Installed packages are always searchable, with or without a
    // configured binary repository.
    {
        let st = STATE.lock();
        if let Some(db) = &st.active {
            for r in &db.rows {
                if q.is_empty() || r.id.as_str().contains(&q) {
                    s.push_str(&format!("installed: {} {}\n", r.id, r.version));
                }
            }
        }
    }
    match ensure_index_loaded() {
        Ok(()) => {
            let st = STATE.lock();
            if let Some(idx) = &st.cached_index {
                for e in &idx.entries {
                    if q.is_empty() || e.id().as_str().contains(&q) {
                        s.push_str(&format!(
                            "{} {} sha256={}\n",
                            e.id(),
                            e.version(),
                            hex_bytes(&e.sha256)
                        ));
                    }
                }
            }
        }
        Err(e) => {
            if s.is_empty() {
                s.push_str("no installed matches\n");
            }
            s.push_str(&format!("repository: unavailable ({e})\n"));
            s.push_str(
                "hint: browse sources with `zyrix source test SysApps`; \
                 install a downloaded bundle with `zyrix import <path>`\n",
            );
            return Ok(s);
        }
    }
    if s.is_empty() {
        s.push_str("no matches\n");
    }
    Ok(s)
}

fn index_candidates() -> Result<(Vec<Candidate>, Vec<CandSource>), &'static str> {
    let st = STATE.lock();
    let Some(idx) = &st.cached_index else {
        return Err("no online index loaded");
    };
    let mut cands = Vec::new();
    let mut sources = Vec::new();
    for (i, e) in idx.entries.iter().enumerate() {
        cands.push(Candidate {
            meta: e.meta.clone(),
            sha256: e.sha256,
            size: e.size,
        });
        sources.push(CandSource::Index(i));
    }
    Ok((cands, sources))
}

fn op_install_online(
    id: &str,
    version: Option<Version>,
    scope: ScopeIntent,
    caller: &Caller,
) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let pid = PackageId::new(id).map_err(|_| {
        if id.contains('-') {
            format!(
                "bad package id '{id}' (ids are dot-separated, e.g. 'terminal' — see `zyrix source apps`)"
            )
        } else {
            "bad package id".to_string()
        }
    })?;
    repo_refresh_locked(None, false).map_err(|e| e.to_string())?;
    let (candidates, sources) = index_candidates().map_err(|e| e.to_string())?;
    let constraint = match version {
        Some(v) => VersionConstraint::exact(v),
        None => VersionConstraint::any(),
    };
    execute_plan(
        pid,
        constraint,
        ExecContext {
            candidates,
            sources,
            imported_bytes: None,
        },
        scope,
        caller,
        PROVENANCE_ONLINE,
    )
}

fn op_upgrade_all(scope: ScopeIntent, caller: &Caller) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let refresh_msg = repo_refresh_locked(None, false).map_err(|e| e.to_string())?;
    let (candidates, sources) = index_candidates().map_err(|e| e.to_string())?;
    let pending: Vec<(PackageId, Version, Version)> = {
        let st = STATE.lock();
        let db = st.active.as_ref().ok_or("no active database".to_string())?;
        let idx = st.cached_index.as_ref().ok_or("no online index loaded".to_string())?;
        let mut list = Vec::new();
        for row in &db.rows {
            if row.state != STATE_INSTALLED {
                continue;
            }
            if let Some(best) = idx
                .entries
                .iter()
                .filter(|e| e.id() == row.id && e.version() > row.version)
                .max_by_key(|e| e.version())
            {
                list.push((row.id, row.version, best.version()));
            }
        }
        list
    };
    let mut out = format!("{refresh_msg}
");
    if pending.is_empty() {
        out.push_str("all installed packages are up to date
");
        return Ok(out);
    }
    let mut upgraded = 0usize;
    for (pid, cur, target) in pending {
        match execute_plan(
            pid,
            VersionConstraint::exact(target),
            ExecContext {
                candidates: candidates.clone(),
                sources: sources.clone(),
                imported_bytes: None,
            },
            scope,
            caller,
            PROVENANCE_ONLINE,
        ) {
            Ok(msg) => {
                upgraded += 1;
                out.push_str(&format!("upgraded {pid} {cur} -> {target}: {msg}
"));
            }
            Err(e) => {
                out.push_str(&format!("skipped {pid} {cur} -> {target}: {e}
"));
            }
        }
    }
    out.push_str(&format!("upgrade complete: {upgraded} package(s) updated
"));
    Ok(out)
}

/// True when `path` is a strict descendant of the caller's home directory.
/// The `Caller` identity is authoritative here (it is captured at entry from
/// the calling task); this must not re-read ambient task state, so a request
/// is authorized against exactly the identity it was submitted with.
fn caller_home_child(caller: &Caller, path: &str) -> bool {
    let home = caller.home.trim_matches('/');
    if home.is_empty() {
        return false;
    }
    path.trim_start_matches('/')
        .strip_prefix(home)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != "..")
        })
}

fn op_import(path: &str, caller: &Caller) -> Result<String, String> {
    require_trust().map_err(|e| e.to_string())?;
    if !caller_home_child(caller, path) {
        return Err("import source must be a file inside the caller's home folder".to_string());
    }
    if !path.ends_with(".apapplication") {
        return Err("import source must be a .apapplication bundle".to_string());
    }
    let bytes = snapshot_path(path, MAX_BUNDLE).map_err(|e| e.to_string())?;
    let limits = compositor_limits();
    let bundle = crate::kernel::apapplication::Bundle::parse(
        &bytes,
        crate::kernel::apapplication::MAX_BUNDLE_BYTES,
        limits,
    )
    .map_err(|e| format!("malformed bundle: {e:?}"))?;
    let id = bundle.id.to_owned();
    let inspected = inspect_bundle(&bytes, &id.clone(), true)?;
    if inspected.class == PackageClass::UnsignedException {
        return Ok(format!(
            "import refused: {} is the pinned unsigned exception (never trusted)\n",
            id
        ));
    }
    if !inspected.trust.allows_install() {
        return Err(format!("trust denied: {:?}", inspected.trust));
    }
    let (caps, prio) = trust_ceilings(&inspected.trust);
    compat_check(&inspected.meta, &kernel_facts(caps, prio))
        .map_err(|e| format!("incompatible: {e:?}"))?;
    let cand = Candidate {
        meta: inspected.meta.clone(),
        sha256: inspected.digest,
        size: bytes.len() as u32,
    };
    let constraint = VersionConstraint::exact(inspected.meta.version);
    execute_plan(
        inspected.meta.pkg_id,
        constraint,
        ExecContext {
            candidates: alloc::vec![cand],
            sources: alloc::vec![CandSource::Imported(bytes)],
            imported_bytes: None,
        },
        ScopeIntent::User,
        caller,
        PROVENANCE_IMPORTED,
    )
}

fn op_remove(id: &str, caller: &Caller) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let pid = PackageId::new(id).map_err(|_| "bad package id".to_string())?;
    let installed = installed_snapshot().map_err(|e| e.to_string())?;
    let plan = super::resolver::plan_remove(&[pid], &installed).map_err(|e| match e {
        super::resolver::ResolveError::NotInstalled { id } => format!("package not installed: {id}"),
        other => format!("{other:?}"),
    })?;
    let _ = plan;
    let mut new_db = STATE
        .lock()
        .active
        .clone()
        .ok_or("no active database".to_string())?;
    let row = new_db
        .row(&pid)
        .cloned()
        .ok_or("package not installed".to_string())?;
    let owned_paths: Vec<String> = new_db
        .ownership
        .iter()
        .filter(|o| o.owner_id == pid)
        .map(|o| o.path.clone())
        .collect();
    {
        let owned: alloc::vec::Vec<&str> = owned_paths.iter().map(|p| p.as_str()).collect();
        authorize_remove(caller, row.class, &owned)?;
    }
    new_db.rows.retain(|r| r.id != pid);
    new_db.ownership.retain(|o| o.owner_id != pid);
    new_db.gen = scan_gen_numbers().iter().max().copied().unwrap_or(0) + 1;
    new_db.prev_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
    new_db.policy_epoch = crate::kernel::app_runtime::policy_epoch().0;
    sort_rows(&mut new_db);
    append_history(&mut new_db, 4, 0, Some(pid), row.sha256);
    let gen = commit_generation(new_db).map_err(|e| e.to_string())?;
    // Delete exactly the recorded per-user activation copies. Store
    // blobs are left for GC so a shared blob is never removed under
    // another generation, and a forged ownership path cannot make this
    // delete an arbitrary file.
    let mut removed_derived = false;
    for path in &owned_paths {
        if is_user_activation_path(path) {
            let _ = delete_file_path(path);
            removed_derived = true;
        }
    }
    if removed_derived {
        crate::kernel::app_runtime::refresh_catalog();
    }
    Ok(format!("removed {} (generation {})", pid, gen))
}

fn op_verify(id: &str) -> Result<String, String> {
    let pid = PackageId::new(id).map_err(|_| "bad package id".to_string())?;
    let (row, _db) = {
        let st = STATE.lock();
        let db = st.active.clone().ok_or("no active database".to_string())?;
        let row = db
            .row(&pid)
            .cloned()
            .ok_or("package not installed".to_string())?;
        (row, db)
    };
    if row.blob_slot == 0 {
        return Err("package has no staged blob (seeded)".to_string());
    }
    let path = if row.state == STATE_QUARANTINED {
        quarantine_path(row.blob_slot)
    } else {
        blob_path(row.blob_slot)
    };
    let bytes = snapshot_path(&path, MAX_BUNDLE).map_err(|e| e.to_string())?;
    let inspected = inspect_bundle(&bytes, &id.to_owned(), row.class == 2)?;
    let digest_ok = inspected.digest == row.sha256;
    let mut text = format!(
        "{}: trust={:?} digest_match={}\n",
        pid, inspected.trust, digest_ok
    );
    if !digest_ok && row.state == STATE_INSTALLED {
        text.push_str("WARNING: installed blob digest mismatch — run repair or quarantine\n");
    }
    Ok(text)
}

fn op_verify_all() -> Result<String, String> {
    let ids: Vec<String> = {
        let st = STATE.lock();
        let db = st.active.as_ref().ok_or("no active database".to_string())?;
        db.rows
            .iter()
            .filter(|r| r.blob_slot != 0)
            .map(|r| r.id.to_string())
            .collect()
    };
    if ids.is_empty() {
        return Ok("no staged packages to verify
".to_string());
    }
    let mut out = String::new();
    let mut ok_count = 0usize;
    let total = ids.len();
    for id in &ids {
        match op_verify(id) {
            Ok(line) => {
                if line.contains("digest_match=true") && line.contains("Verified") {
                    ok_count += 1;
                }
                out.push_str(&line);
            }
            Err(e) => {
                out.push_str(&format!("{id}: ERROR ({e})
"));
            }
        }
    }
    out.push_str(&format!("verified {ok_count}/{total} staged package(s)
"));
    Ok(out)
}

fn op_repair(id: &str, caller: &Caller) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let pid = PackageId::new(id).map_err(|_| "bad package id".to_string())?;
    let row = {
        let st = STATE.lock();
        st.active
            .as_ref()
            .and_then(|db| db.row(&pid).cloned())
            .ok_or("package not installed".to_string())?
    };
    if row.blob_slot == 0 {
        return Err("seeded package has no blob to repair from".to_string());
    }
    let owned_activation: Option<String> = {
        let st = STATE.lock();
        st.active.as_ref().and_then(|db| {
            db.ownership
                .iter()
                .find(|o| o.owner_id == pid && is_user_activation_path(&o.path))
                .map(|o| o.path.clone())
        })
    };
    // Authorization: a user-scope repair may only touch the caller's own
    // recorded activation copy; replacing a system blob is a privileged
    // mutation.
    if row.class == 2 {
        let allowed = owned_activation
            .as_deref()
            .map(|p| caller.is_privileged() || caller_home_child(caller, p))
            .unwrap_or(false);
        if !allowed {
            audit_zyrix_denial(caller, "zyrix:repair-foreign-user");
            return Err("repair is limited to the owning user (or sudo)".to_string());
        }
    } else if !caller.is_privileged() {
        audit_zyrix_denial(caller, "zyrix:repair-system");
        return Err("repair of a system package requires local console or sudo".to_string());
    }
    let blob = blob_path(row.blob_slot);
    let (digest, size) = file_digest(&blob).unwrap_or(([0u8; 32], 0));
    if digest == row.sha256 && size == row.size as usize {
        // Blob healthy; repair derived activation copy if needed.
        if row.activation_slot > 0 && row.class == 2 {
            let bytes = snapshot_path(&blob, MAX_BUNDLE).map_err(|e| e.to_string())?;
            let path = owned_activation
                .clone()
                .ok_or("no recorded activation path for repair".to_string())?;
            let cur = file_digest(&path).ok();
            if cur.map(|(h, _)| h != row.sha256).unwrap_or(true) {
                let _ = delete_file_path(&path);
                write_activation_at(&path, &bytes, row.owner_uid, row.owner_gid)
                    .map_err(|e| e.to_string())?;
                crate::kernel::app_runtime::refresh_catalog();
                return Ok(format!("repaired activation copy for {pid}"));
            }
        }
        return Ok(format!("{pid} healthy (digest verified)"));
    }
    // Blob corrupt/missing: re-downloading rewrites the shared store and
    // commits a new generation, so it is privileged even for a user app.
    require_privileged(caller, "zyrix:repair-blob")?;
    repo_refresh_locked(None, false).map_err(|e| e.to_string())?;
    let (base, entry) = {
        let st = STATE.lock();
        let idx = st.cached_index.as_ref().ok_or("no index")?;
        let entry = idx
            .entries
            .iter()
            .find(|e| e.sha256 == row.sha256)
            .cloned()
            .ok_or("exact digest not offered by repository")?;
        (st.cached_repo_base.clone(), entry)
    };
    let (slot, _d) =
        download_to_slot(&base, &entry, caller.uid, caller.gid).map_err(|e| e.to_string())?;
    let bytes = snapshot_path(&blob_path(slot), MAX_BUNDLE).map_err(|e| e.to_string())?;
    let inspected = inspect_bundle(&bytes, &id.to_owned(), row.class == 2)?;
    if !inspected.trust.allows_install() {
        return Err(format!(
            "re-downloaded artifact trust denied: {:?}",
            inspected.trust
        ));
    }
    let mut new_db = STATE
        .lock()
        .active
        .clone()
        .ok_or("no active database".to_string())?;
    if let Some(r) = new_db.rows.iter_mut().find(|r| r.id == pid) {
        r.blob_slot = slot;
    }
    new_db.gen = scan_gen_numbers().iter().max().copied().unwrap_or(0) + 1;
    new_db.prev_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
    sort_rows(&mut new_db);
    append_history(&mut new_db, 5, 0, Some(pid), row.sha256);
    commit_generation(new_db).map_err(|e| e.to_string())?;
    Ok(format!(
        "repaired {pid} from repository (new blob slot {slot})"
    ))
}

fn op_quarantine(id: &str) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let pid = PackageId::new(id).map_err(|_| "bad package id".to_string())?;
    let row = {
        let st = STATE.lock();
        st.active
            .as_ref()
            .and_then(|db| db.row(&pid).cloned())
            .ok_or("package not installed".to_string())?
    };
    if row.state == STATE_QUARANTINED {
        return Ok(format!("{pid} already quarantined"));
    }
    if row.blob_slot == 0 {
        return Err("seeded package cannot be quarantined (no blob)".to_string());
    }
    let bytes = snapshot_path(&blob_path(row.blob_slot), MAX_BUNDLE).map_err(|e| e.to_string())?;
    // Copy into a quarantine slot (immutable, never resolved by launcher).
    let qslot = crate::kernel::storage::with_fs_writable(|fs| -> Result<u32, &'static str> {
        let mut slot = 1u32;
        loop {
            if fs
                .lookup(&quarantine_path(slot).trim_start_matches('/'))
                .is_none()
            {
                break;
            }
            slot += 1;
            if slot > 100_000 {
                return Err("no free quarantine slot");
            }
        }
        let clean = quarantine_path(slot).trim_start_matches('/').to_owned();
        let mut off = 0usize;
        while off < bytes.len() {
            let take = (bytes.len() - off).min(4096);
            let w = fs.write_file_at_owned(&clean, off, &bytes[off..off + take], 0, 0)?;
            if w != take {
                return Err("incomplete quarantine write");
            }
            off += take;
        }
        if bytes.is_empty() {
            let _ = fs.write_file_at_owned(&clean, 0, &[], 0, 0)?;
        }
        let _ = fs.set_mode(&clean, 0o600);
        fs.sync()?;
        Ok(slot)
    })
    .ok_or("filesystem unavailable".to_string())??;
    let mut new_db = STATE
        .lock()
        .active
        .clone()
        .ok_or("no active database".to_string())?;
    if let Some(r) = new_db.rows.iter_mut().find(|r| r.id == pid) {
        r.blob_slot = qslot;
        r.state = STATE_QUARANTINED;
        r.activation_slot = 0;
    }
    new_db.ownership.retain(|o| o.owner_id != pid);
    new_db.gen = scan_gen_numbers().iter().max().copied().unwrap_or(0) + 1;
    new_db.prev_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
    sort_rows(&mut new_db);
    append_history(&mut new_db, 6, 0, Some(pid), row.sha256);
    commit_generation(new_db).map_err(|e| e.to_string())?;
    crate::kernel::app_runtime::refresh_catalog();
    Ok(format!(
        "quarantined {pid} into slot q{qslot:07} (non-launchable)"
    ))
}

fn op_quarantine_list() -> Result<String, &'static str> {
    let st = STATE.lock();
    let Some(db) = &st.active else {
        return Err("no active database");
    };
    let mut s = String::new();
    for r in &db.rows {
        if r.state == STATE_QUARANTINED {
            s.push_str(&format!("{} {} (q{:07})\n", r.id, r.version, r.blob_slot));
        }
    }
    if s.is_empty() {
        s.push_str("no quarantined packages\n");
    }
    Ok(s)
}

fn op_history() -> Result<String, &'static str> {
    let st = STATE.lock();
    let Some(db) = &st.active else {
        return Err("no active database");
    };
    let mut s = String::new();
    for e in &db.history {
        s.push_str(&format!(
            "#{} kind={} code={} pkg={} detail={}\n",
            e.seq,
            e.kind,
            e.code,
            e.pkg_id.map(|p| p.to_string()).unwrap_or_default(),
            hex_bytes(&e.detail_hash[..8])
        ));
    }
    if s.is_empty() {
        s.push_str("no history recorded\n");
    }
    Ok(s)
}

fn op_rollback(gen_text: &str) -> Result<String, String> {
    require_operational().map_err(|e| e.to_string())?;
    let target_gen: u64 = gen_text
        .trim()
        .parse()
        .map_err(|_| "bad generation number".to_string())?;
    let active_gen = STATE.lock().active.as_ref().map(|a| a.gen).unwrap_or(0);
    if target_gen >= active_gen {
        return Err("rollback target must be an older generation".to_string());
    }
    let target = crate::kernel::storage::with_fs(|fs| {
        let db = load_gen_bytes(fs, target_gen)?;
        if validate_gen_blobs(fs, &db) {
            Some(db)
        } else {
            None
        }
    })
    .ok_or("filesystem unavailable".to_string())?
    .ok_or("target generation invalid or blobs missing".to_string())?;
    // A rollback target is a full generation, so it gets the same
    // authenticity/policy checks as boot (never trust an old file just
    // because its blobs still hash).
    if !validate_gen_trust(target_gen, &target) {
        return Err("target generation failed trust/policy validation".to_string());
    }
    // Snapshot witness: the recorded volume generation can only be from
    // this volume's past, never its future.
    let live_gen = crate::kernel::storage::with_fs(|fs| fs.volume_generation()).unwrap_or(0);
    if target.fs_generation > live_gen
        || target.hwms.iter().any(|h| h.fs_generation > live_gen)
    {
        return Err("target generation filesystem witness is newer than the live volume"
            .to_string());
    }
    let mut new_db = target;
    // Retain current HWMs (never lower freshness silently).
    {
        let st = STATE.lock();
        if let Some(cur) = &st.active {
            for h in &cur.hwms {
                match new_db.hwms.iter_mut().find(|x| x.repo_id == h.repo_id) {
                    Some(existing) => {
                        if h.epoch > existing.epoch {
                            *existing = h.clone();
                        }
                    }
                    None => new_db.hwms.push(h.clone()),
                }
            }
        }
    }
    new_db.gen = scan_gen_numbers().iter().max().copied().unwrap_or(0) + 1;
    new_db.prev_gen = active_gen;
    new_db.policy_epoch = crate::kernel::app_runtime::policy_epoch().0;
    sort_rows(&mut new_db);
    append_history(
        &mut new_db,
        7,
        0,
        None,
        crate::crypto::sha256::hash(target_gen.to_string().as_bytes()),
    );
    let gen = commit_generation(new_db).map_err(|e| e.to_string())?;
    reconcile_derived();
    Ok(format!(
        "rolled back to generation {target_gen} content as generation {gen} (HWM retained)"
    ))
}

fn op_gc() -> Result<String, &'static str> {
    require_operational()?;
    let _flight = FlightGuard::acquire()?;
    let (keep_gens, keep_blobs, keep_q) = {
        let st = STATE.lock();
        let mut gens = Vec::new();
        let mut blobs: Vec<u32> = Vec::new();
        let mut qs: Vec<u32> = Vec::new();
        let mut keep_db = |db: &DbGen| {
            gens.push(db.gen);
            for r in &db.rows {
                if r.state == STATE_QUARANTINED {
                    qs.push(r.blob_slot);
                } else if r.blob_slot > 0 {
                    blobs.push(r.blob_slot);
                }
            }
        };
        for db in [&st.active, &st.prev] {
            if let Some(db) = db {
                keep_db(db);
            }
        }
        // A prepared system transaction is staged but not committed: its
        // blobs must survive until the console approves or drops it.
        if let Some(p) = &st.pending_system {
            keep_db(&p.prepared);
        }
        (gens, blobs, qs)
    };
    let mut deleted = 0usize;
    crate::kernel::storage::with_fs_writable(|fs| -> Result<(), &'static str> {
        let mut names: Vec<String> = Vec::new();
        fs.list_files(|_ino, _t, _s, name| {
            if name.starts_with("System/Zyrix/") {
                names.push(name.to_owned());
            }
        });
        for name in &names {
            let rest = &name["System/Zyrix/".len()..];
            let delete = if let Some(s) = rest.strip_prefix('b') {
                s.parse::<u32>()
                    .map(|slot| !keep_blobs.contains(&slot))
                    .unwrap_or(false)
            } else if let Some(s) = rest.strip_prefix('q') {
                s.parse::<u32>()
                    .map(|slot| !keep_q.contains(&slot))
                    .unwrap_or(false)
            } else if let Some(s) = rest.strip_prefix("db") {
                s.parse::<u64>()
                    .map(|g| !keep_gens.contains(&g))
                    .unwrap_or(false)
            } else if rest.starts_with('i') {
                // keep newest cache generation only (max number)
                false
            } else {
                false
            };
            if delete {
                if fs.delete_file(name).is_ok() {
                    deleted += 1;
                }
            }
        }
        // Index caches: keep max slot only.
        let mut cache_slots: Vec<u32> = Vec::new();
        for name in &names {
            if let Some(s) = name.strip_prefix("System/Zyrix/i") {
                if let Ok(n) = s.parse::<u32>() {
                    cache_slots.push(n);
                }
            }
        }
        if let Some(max) = cache_slots.iter().max().copied() {
            for n in cache_slots {
                if n != max {
                    if fs.delete_file(&index_cache_path(n)).is_ok() {
                        deleted += 1;
                    }
                }
            }
        }
        fs.sync()
    })
    .ok_or("filesystem unavailable")??;
    Ok(format!("GC deleted {deleted} unreferenced file(s)"))
}

fn op_approve(digest_text: &str) -> Result<String, String> {
    let want = parse_hex32(digest_text.trim())
        .ok_or("approval digest must be 64 hex chars".to_string())?;
    let prepared = {
        let mut st = STATE.lock();
        let Some(p) = st.pending_system.take() else {
            return Err("no pending system transaction".to_string());
        };
        if p.digest != want {
            st.pending_system = Some(p);
            return Err("approval digest mismatch (pending transaction retained)".to_string());
        }
        p.prepared
    };
    let gen = commit_generation(prepared).map_err(|e| e.to_string())?;
    Ok(format!(
        "system transaction approved and committed as generation {gen}"
    ))
}

fn op_doctor(detail: &str) -> Result<String, String> {
    let mut s = op_status();
    let (free_blocks, free_inodes, free_dirent) =
        crate::kernel::storage::with_fs(|fs| (fs.free_inode_count(), fs.free_dirent_bytes()))
            .map(|(i, d)| (0u64, i, d))
            .unwrap_or((0, 0, 0));
    let _ = free_blocks;
    s.push_str(&format!(
        "storage: free inodes={} free dirent bytes={}\n",
        free_inodes, free_dirent
    ));
    match detail.trim() {
        "gc" => {
            s.push_str(&op_gc().map_err(|e| e.to_string())?);
            s.push('\n');
        }
        "baseline" => {
            // Console-only (enforced by callers). Fetches freshest
            // signed index and establishes/advances the HWM baseline.
            s.push_str(&repo_refresh_internal(None, true).map_err(|e| e.to_string())?);
            s.push('\n');
        }
        _ => {}
    }
    Ok(s)
}

// ---------- dispatch & console entry points ----------

fn run_op(req: &AbiRequest, caller: &Caller) -> Result<String, String> {
    match req.op {
        abi::OP_HELLO => Ok(format!(
            "ZYRIX abi={} mode={}\n",
            abi::ABI_VERSION,
            mode().as_str()
        )),
        abi::OP_STATUS => Ok(op_status()),
        abi::OP_DOCTOR => {
            if req.text.trim() == "baseline" && !caller.is_privileged() {
                return Err("baseline establishment requires local console".to_string());
            }
            op_doctor(&req.text)
        }
        abi::OP_LIST => op_list().map_err(|e| e.to_string()),
        abi::OP_INFO => {
            let id = req.pkg_id.ok_or("pkg id required".to_string())?;
            op_info(&id.to_string()).map_err(|e| e.to_string())
        }
        abi::OP_SEARCH => op_search(&req.text).map_err(|e| e.to_string()),
        abi::OP_UPDATE_CHECK => {
            require_operational().map_err(|e| e.to_string())?;
            let text = repo_refresh_internal(None, false).map_err(|e| e.to_string())?;
            let st = STATE.lock();
            let mut s = String::from(text);
            s.push('\n');
            if let (Some(db), Some(idx)) = (&st.active, &st.cached_index) {
                for e in &idx.entries {
                    match db.row(&e.id()) {
                        Some(r) if e.version() > r.version => {
                            s.push_str(&format!(
                                "update available: {} {} -> {}\n",
                                e.id(),
                                r.version,
                                e.version()
                            ));
                        }
                        None => {
                            s.push_str(&format!("new in repository: {} {}\n", e.id(), e.version()))
                        }
                        _ => {}
                    }
                }
            }
            Ok(s)
        }
        abi::OP_REPO_REFRESH => {
            require_operational().map_err(|e| e.to_string())?;
            // Refresh advances the replay-protection HWM baseline, so it is
            // a system mutation, not a query.
            require_privileged(caller, "zyrix:repo-refresh")?;
            let target = req.text.trim();
            let repo_opt = if target.is_empty() { None } else { Some(target) };
            repo_refresh_internal(repo_opt, false).map_err(|e| e.to_string())
        }
        abi::OP_REPO_LIST => {
            let repos = {
                let st = STATE.lock();
                if st.repos.is_empty() {
                    load_repos()
                } else {
                    st.repos.clone()
                }
            };
            if repos.is_empty() {
                Ok("no repositories configured (console: zyrix repo add <name> <https-url> [priority])\n".to_string())
            } else {
                Ok(repos
                    .iter()
                    .map(|r| format!("{} {} priority={}\n", r.name, r.base_url, r.priority))
                    .collect())
            }
        }
        abi::OP_SOURCE_LIST => op_source_list().map_err(|e| e.to_string()),
        abi::OP_SOURCE_TEST => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            op_source_test(req.text.trim())
        }
        abi::OP_SOURCE_APPS => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            op_source_apps(req.text.trim())
        }
        abi::OP_SOURCE_INSTALL => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            // text forms: "<app> [user|system]" or "<source> <app> [user|system]"
            let toks: Vec<&str> = req.text.split_whitespace().collect();
            let mut scope = ScopeIntent::User;
            let mut toks: Vec<&str> = toks
                .into_iter()
                .filter(|t| {
                    if *t == "system" {
                        scope = ScopeIntent::System;
                        false
                    } else if *t == "user" {
                        scope = ScopeIntent::User;
                        false
                    } else {
                        true
                    }
                })
                .collect();
            let (source_filter, app_query) = match toks.len() {
                0 => ("", ""),
                1 => ("", toks[0]),
                _ => (toks[0], toks[1]),
            };
            let _ = &mut toks;
            if app_query.is_empty() {
                return Err("usage: zyrix source install [source] <app> [user|system]".to_string());
            }
            op_source_install(source_filter, app_query, scope, caller)
        }
        abi::OP_PLAN_INSTALL => {
            require_operational().map_err(|e| e.to_string())?;
            let id = req.pkg_id.ok_or("pkg id required".to_string())?;
            repo_refresh_internal(None, false).map_err(|e| e.to_string())?;
            let (candidates, _sources) = index_candidates().map_err(|e| e.to_string())?;
            let installed = installed_snapshot().map_err(|e| e.to_string())?;
            let constraint = req
                .version
                .map(VersionConstraint::exact)
                .unwrap_or_else(VersionConstraint::any);
            let plan = super::resolver::plan_install(&[(id, constraint)], &installed, &candidates)
                .map_err(|e| format!("{e:?}"))?;
            let mut s = String::from("plan (dry run, nothing installed):\n");
            for step in &plan.steps {
                s.push_str(&format!(
                    "  {:?} {} {}\n",
                    step.action, step.id, step.version
                ));
            }
            if s == "plan (dry run, nothing installed):\n" {
                s.push_str("  (already satisfied)\n");
            }
            Ok(s)
        }
        abi::OP_INSTALL | abi::OP_UPGRADE => {
            let scope = if req.text.trim() == "system" {
                ScopeIntent::System
            } else {
                ScopeIntent::User
            };
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            if req.op == abi::OP_UPGRADE && req.pkg_id.is_none() {
                op_upgrade_all(scope, caller)
            } else {
                let id = req.pkg_id.ok_or("pkg id required".to_string())?.to_string();
                op_install_online(&id, req.version, scope, caller)
            }
        }
        abi::OP_REMOVE => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            let id = req.pkg_id.ok_or("pkg id required".to_string())?;
            op_remove(&id.to_string(), caller)
        }
        abi::OP_IMPORT_BUNDLE => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            op_import(req.text.trim(), caller)
        }
        abi::OP_VERIFY => match req.pkg_id {
            Some(id) => op_verify(&id.to_string()),
            None => op_verify_all(),
        },
        abi::OP_REPAIR => {
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            let id = req.pkg_id.ok_or("pkg id required".to_string())?;
            op_repair(&id.to_string(), caller)
        }
        abi::OP_QUARANTINE_LIST => op_quarantine_list().map_err(|e| e.to_string()),
        abi::OP_ROLLBACK_GEN => {
            // Rolling the database back mutates system state: privileged only.
            require_privileged(caller, "zyrix:rollback")?;
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            op_rollback(&req.text)
        }
        abi::OP_HISTORY => op_history().map_err(|e| e.to_string()),
        abi::OP_APPROVE_SYSTEM => {
            if !caller.is_privileged() {
                return Err("system activation requires local console approval".to_string());
            }
            let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
            op_approve(&req.text)
        }
        _ => Err(format!("unknown ZYRIX op {}", req.op)),
    }
}

/// Entry from `app_runtime::dispatch` (already app_id-gated to "zyrix").
/// a = request ptr, b = request len, c = response ptr (8192-byteewski buffer).
pub fn dispatch(req_ptr: u64, req_len: u64, resp_ptr: u64) -> Result<i64, i64> {
    const EINVAL: i64 = -22;
    const EFAULT: i64 = -14;
    let len = req_len as usize;
    if len == 0 || len > super::abi::MAX_REQUEST_BYTES {
        return Err(EINVAL);
    }
    let mut buf = [0u8; super::abi::MAX_REQUEST_BYTES];
    crate::kernel::uaccess::copy_from_user(req_ptr, &mut buf[..len]).map_err(|_| EFAULT)?;
    let req = match AbiRequest::decode(&buf[..len]) {
        Ok(r) => r,
        Err(_) => return Err(EINVAL),
    };
    let caller = Caller::gui_from_current();
    let text = match run_op(&req, &caller) {
        Ok(t) => t,
        Err(e) => format!("ERR: {e}\n"),
    };
    let out = text.as_bytes();
    let cap = 8192usize;
    let n = out.len().min(cap);
    crate::kernel::uaccess::copy_to_user(&out[..n], resp_ptr).map_err(|_| EFAULT)?;
    Ok(0)
}

/// In-kernel authorization matrix self-test (`zyrix auth-test`).
/// Exercises the caller gates directly; denial entries are counted in the
/// audit ring's denial stats.
pub fn run_auth_tests() -> String {
    let gui_a = Caller {
        kind: CallerKind::Gui,
        uid: 1000,
        gid: 1000,
        home: "/Users/UserA".to_string(),
    };
    let gui_b = Caller {
        kind: CallerKind::Gui,
        uid: 1001,
        gid: 1001,
        home: "/Users/UserB".to_string(),
    };
    let elevated = Caller {
        kind: CallerKind::Elevated,
        uid: 1000,
        gid: 1000,
        home: "/Users/UserA".to_string(),
    };
    let console = Caller {
        kind: CallerKind::Console,
        uid: 1000,
        gid: 1000,
        home: "/Users/UserA".to_string(),
    };

    let (_, denials_before) = crate::crypto::audit::stats();
    let mut out = String::from("\n=== ZYRIX authorization matrix ===\n");
    let mut pass = 0usize;
    let mut total = 0usize;
    let mut check = |name: &str, ok: bool| {
        total += 1;
        if ok {
            pass += 1;
        }
        out.push_str(&format!(
            "[ZYRIX AUTH {total}] {name}... [{}]\n",
            if ok { "PASSED" } else { "FAILED" }
        ));
    };

    check("GUI denied rollback gate", require_privileged(&gui_a, "zyrix:rollback").is_err());
    check("elevated allowed rollback gate", require_privileged(&elevated, "zyrix:rollback").is_ok());
    check("console allowed rollback gate", require_privileged(&console, "zyrix:rollback").is_ok());
    check(
        "GUI denied repo refresh gate",
        require_privileged(&gui_a, "zyrix:repo-refresh").is_err(),
    );
    check("boot-critical never removable", authorize_remove(&elevated, 0, &[]).is_err());
    check(
        "GUI denied system removal",
        authorize_remove(&gui_a, 1, &["System/Applications/x.apapplication"]).is_err(),
    );
    check(
        "elevated allowed system removal",
        authorize_remove(&elevated, 1, &[]).is_ok(),
    );
    check(
        "owner allowed user removal",
        authorize_remove(&gui_a, 2, &["/Users/UserA/A/00000001.apapplication"]).is_ok(),
    );
    check(
        "foreign user denied removal",
        authorize_remove(&gui_a, 2, &["/Users/UserB/A/00000001.apapplication"]).is_err(),
    );
    check(
        "unproven ownership denied removal",
        authorize_remove(&gui_b, 2, &[]).is_err(),
    );

    let (_, denials_after) = crate::crypto::audit::stats();
    check(
        "denials recorded in audit ring",
        denials_after > denials_before,
    );
    out.push_str(&format!(
        "ZYRIX authorization matrix complete ({pass}/{total} passed)\n"
    ));
    out
}

/// Local-console entry point (kernel shell). Never reachable via syscall:
/// the shell task has no `NativeContext`.
pub fn shell_command(args: &str) -> String {
    shell_command_as(args, &Caller::console())
}

/// Shell-command execution with an explicit caller identity. The
/// serial console uses [`shell_command`]; the GUI terminal uses this
/// with a Gui (read-only) or Elevated (sudo-verified) caller.
#[allow(private_interfaces)]
pub fn shell_command_as(args: &str, caller: &Caller) -> String {
    let caller_owned = caller.clone();
    let caller = &caller_owned;
    let mut parts = args.split_whitespace();
    let verb = parts.next().unwrap_or("");
    let rest: alloc::vec::Vec<&str> = parts.collect();
    let mut req = AbiRequest::new(0);
    let result: Result<String, String> = (|| -> Result<String, String> {
        match verb {
            "status" => {
                req.op = abi::OP_STATUS;
                run_op(&req, &caller)
            }
            "auth-test" => Ok(run_auth_tests()),
            "doctor" => {
                req.op = abi::OP_DOCTOR;
                req.text = rest.join(" ");
                run_op(&req, &caller)
            }
            "list" => {
                req.op = abi::OP_LIST;
                run_op(&req, &caller)
            }
            "info" => {
                req.op = abi::OP_INFO;
                req.pkg_id = Some(PackageId::new(rest.first().copied().unwrap_or("")).map_err(|_| "bad package id".to_string())?);
                run_op(&req, &caller)
            }
            "search" => {
                req.op = abi::OP_SEARCH;
                req.text = rest.join(" ");
                run_op(&req, &caller)
            }
            "plan" => {
                req.op = abi::OP_PLAN_INSTALL;
                req.pkg_id = Some(PackageId::new(rest.first().copied().unwrap_or("")).map_err(|_| "bad package id".to_string())?);
                if let Some(v) = rest.get(1) {
                    req.version = Some(Version::parse(v).map_err(|_| "bad version".to_string())?);
                }
                run_op(&req, &caller)
            }
            "install" | "upgrade" => {
                req.op = if verb == "install" { abi::OP_INSTALL } else { abi::OP_UPGRADE };
                let first = rest.first().copied().unwrap_or("");
                if verb == "upgrade" && (first.is_empty() || first == "--all" || first == "system" || first == "user") {
                    req.pkg_id = None;
                    for extra in &rest {
                        if *extra == "system" || *extra == "user" {
                            req.text = extra.to_string();
                        }
                    }
                } else {
                    req.pkg_id = Some(PackageId::new(first).map_err(|_| "bad package id".to_string())?);
                    // Optional trailing args: [version] [user|system]
                    for extra in &rest[1..] {
                        if *extra == "system" || *extra == "user" {
                            req.text = extra.to_string();
                        } else if let Ok(v) = Version::parse(extra) {
                            req.version = Some(v);
                        }
                    }
                }
                run_op(&req, &caller)
            }
            "remove" => {
                req.op = abi::OP_REMOVE;
                req.pkg_id = Some(PackageId::new(rest.first().copied().unwrap_or("")).map_err(|_| "bad package id".to_string())?);
                run_op(&req, &caller)
            }
            "import" => {
                req.op = abi::OP_IMPORT_BUNDLE;
                req.text = rest.join(" ");
                run_op(&req, &caller)
            }
            "verify" => {
                req.op = abi::OP_VERIFY;
                let first = rest.first().copied().unwrap_or("");
                if !first.is_empty() && first != "--all" {
                    req.pkg_id = Some(PackageId::new(first).map_err(|_| "bad package id".to_string())?);
                }
                run_op(&req, &caller)
            }
            "repair" => {
                req.op = abi::OP_REPAIR;
                req.pkg_id = Some(PackageId::new(rest.first().copied().unwrap_or("")).map_err(|_| "bad package id".to_string())?);
                run_op(&req, &caller)
            }
            "quarantine" => {
                let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
                match rest.first().copied() {
                    Some("list") | None => op_quarantine_list().map_err(|e| e.to_string()),
                    Some(id) => op_quarantine(id),
                }
            }
            "update" | "update-check" => {
                req.op = abi::OP_UPDATE_CHECK;
                run_op(&req, &caller)
            }
            "rollback" => {
                req.op = abi::OP_ROLLBACK_GEN;
                req.text = rest.first().copied().unwrap_or("").to_string();
                run_op(&req, &caller)
            }
            "history" => {
                req.op = abi::OP_HISTORY;
                run_op(&req, &caller)
            }
            "data" => op_data(&rest, &caller),
            "policy" => {
                let view = crate::kernel::app_runtime::trust_snapshot_view();
                Ok(format!(
                    "trust policy epoch={} present={} signers={} (AegisDetect is the sole trust authority; view-only)\n",
                    view.epoch.0, view.present, view.signer_count
                ))
            }
            "repo" => match rest.first().copied() {
                Some("list") | None => {
                    req.op = abi::OP_REPO_LIST;
                    run_op(&req, &caller)
                }
                Some("refresh") => {
                    req.op = abi::OP_REPO_REFRESH;
                    if let Some(name) = rest.get(1) {
                        req.text = (*name).to_string();
                    }
                    run_op(&req, &caller)
                }
                Some("add") => {
                    let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
                    let name = rest.get(1).copied().ok_or("usage: zyrix repo add <name> <https-url> [priority]".to_string())?;
                    let url = rest.get(2).copied().ok_or("usage: zyrix repo add <name> <https-url> [priority]".to_string())?;
                    if !url.starts_with("https://") {
                        return Err("repository URL must use https:// (plaintext is refused)".to_string());
                    }
                    let priority: u32 = rest.get(3).and_then(|s| s.parse().ok()).unwrap_or(100);
                    let mut repos = STATE.lock().repos.clone();
                    if repos.is_empty() {
                        repos = load_repos();
                    }
                    repos.retain(|r| r.name != name);
                    repos.push(RepoCfg {
                        name: name.to_string(),
                        base_url: url.to_string(),
                        priority,
                    });
                    save_repos(&repos).map_err(|e| e.to_string())?;
                    STATE.lock().repos = repos;
                    Ok("repository added (https only)\n".to_string())
                }
                Some("remove") => {
                    let _flight = FlightGuard::acquire().map_err(|e| e.to_string())?;
                    let name = rest.get(1).copied().ok_or("usage: zyrix repo remove <name>".to_string())?;
                    let mut repos = STATE.lock().repos.clone();
                    if repos.is_empty() {
                        repos = load_repos();
                    }
                    repos.retain(|r| r.name != name);
                    save_repos(&repos).map_err(|e| e.to_string())?;
                    STATE.lock().repos = repos;
                    Ok("repository removed\n".to_string())
                }
                Some(other) => Err(format!("unknown repo subcommand: {other}")),
            },
            "approve" => {
                req.op = abi::OP_APPROVE_SYSTEM;
                req.text = rest.first().copied().unwrap_or("").to_string();
                run_op(&req, &caller)
            }
            "source" | "sources" => match rest.first().copied() {
                Some("test") => {
                    req.op = abi::OP_SOURCE_TEST;
                    req.text = rest.get(1).copied().unwrap_or("").to_string();
                    run_op(&req, &caller)
                }
                Some("apps") => {
                    req.op = abi::OP_SOURCE_APPS;
                    req.text = rest.get(1).copied().unwrap_or("").to_string();
                    run_op(&req, &caller)
                }
                Some("install") => {
                    req.op = abi::OP_SOURCE_INSTALL;
                    req.text = rest[1..].join(" ");
                    run_op(&req, &caller)
                }
                _ => {
                    req.op = abi::OP_SOURCE_LIST;
                    run_op(&req, &caller)
                }
            },
            "gc" => op_gc().map_err(|e| e.to_string()),
            _ => Err(format!(
                "usage: zyrix <status|doctor|list|info|search|plan|install|upgrade|remove|import|verify|repair|quarantine|update-check|rollback|history|policy|repo|source|approve|gc> ..."
            )),
        }
    })();
    match result {
        Ok(t) => t,
        Err(e) => format!("zyrix: error: {e}\n"),
    }
}

// ---------- init / recovery ----------

pub fn init() {
    let trusted = trust_present();
    // Load repository/source configuration (non-authoritative).
    {
        let repos = load_repos();
        let sources = load_sources();
        let mut st = STATE.lock();
        st.repos = repos;
        st.sources = sources;
    }
    if !crate::kernel::storage::is_mounted() {
        STATE.lock().mode = Mode::Restricted;
        crate::drivers::serial::println("ZYRIX: no filesystem mounted; Restricted mode");
        return;
    }
    // Scan generations newest-first; select newest valid.
    let mut valid: Vec<DbGen> = Vec::new();
    let gens = scan_gen_numbers();
    let mut any_db_file = false;
    for gen in gens.iter().rev().copied() {
        let loaded = crate::kernel::storage::with_fs(|fs| {
            any_db_file = true;
            let db = load_gen_bytes(fs, gen)?;
            if validate_gen_blobs(fs, &db) {
                Some(db)
            } else {
                None
            }
        });
        if let Some(Some(db)) = loaded {
            // Re-authenticate outside the storage session (signature and
            // bundle checks re-enter the filesystem/policy).
            if !validate_gen_trust(gen, &db) {
                crate::drivers::serial::println(&format!(
                    "ZYRIX: generation {gen} failed trust validation"
                ));
                if valid.is_empty() {
                    // The newest decodable generation is not authentic.
                    // Falling back would let an attacker replay an older
                    // unsigned generation, so enter Recovery instead.
                    crate::drivers::serial::println(
                        "ZYRIX: refusing older-generation fallback; Recovery",
                    );
                    break;
                }
                // Keep the already-selected newer generation; this older
                // one just cannot serve as its rollback predecessor.
                continue;
            }
            valid.push(db);
            if valid.len() >= 2 {
                break;
            }
        }
    }
    let mut fresh_genesis = false;
    if valid.is_empty() {
        if any_db_file && crate::kernel::storage::is_read_write() {
            // Could be the zero-length builder seed or corrupt state.
            let seeded_empty = gens.iter().all(|g| {
                crate::kernel::storage::with_fs(|fs| {
                    fs.lookup(&db_path(*g).trim_start_matches('/'))
                        .and_then(|ino| fs.get_file_size(ino))
                        .unwrap_or(1)
                        == 0
                })
                .unwrap_or(false)
            });
            if !seeded_empty {
                STATE.lock().mode = if gens.is_empty() {
                    Mode::Restricted
                } else {
                    Mode::Recovery
                };
                crate::drivers::serial::println(
                    "ZYRIX: no valid package database generation; Recovery/Restricted (console: zyrix doctor)",
                );
                return;
            }
        }
        if !crate::kernel::storage::is_read_write() {
            STATE.lock().mode = Mode::Restricted;
            crate::drivers::serial::println("ZYRIX: read-only volume; Restricted mode");
            return;
        }
        // Genesis: create generation 0 (or next free) empty durable record.
        let gen_no = gens.iter().max().copied().unwrap_or(0);
        let next = if gens.is_empty() { 0 } else { gen_no + 1 };
        let fs_gen = crate::kernel::storage::with_fs(|fs| fs.volume_generation()).unwrap_or(0);
        let genesis = DbGen::new(
            next,
            0,
            crate::kernel::app_runtime::policy_epoch().0,
            fs_gen,
        );
        // Remove zero-length seed placeholder(s) occupying the target name.
        for g in &gens {
            let _ = delete_file_path(&db_path(*g));
        }
        match commit_generation(genesis) {
            Ok(_) => {
                fresh_genesis = true;
                if let Some(db) = STATE.lock().active.clone() {
                    valid.push(db);
                }
            }
            Err(e) => {
                STATE.lock().mode = Mode::Restricted;
                crate::drivers::serial::println("ZYRIX: genesis generation failed");
                crate::drivers::serial::println(e);
                return;
            }
        }
    }
    {
        let mut st = STATE.lock();
        st.active = valid.first().cloned();
        st.prev = valid.get(1).cloned();
    }
    refresh_active_system();
    // Freshness witness check.
    let (witness_mismatch, live_gen) = {
        let st = STATE.lock();
        let live = crate::kernel::storage::with_fs(|fs| fs.volume_generation()).unwrap_or(0);
        let mismatch = !fresh_genesis
            && st
                .active
                .as_ref()
                .map(|db| db.fs_generation != live)
                .unwrap_or(false);
        (mismatch, live)
    };
    let _ = live_gen;
    {
        let mut st = STATE.lock();
        st.mode = if !trusted {
            Mode::TrustPending
        } else if witness_mismatch {
            Mode::FreshnessUncertain
        } else {
            Mode::Operational
        };
    }
    // Derived-state reconciliation mutates user/store files from DB rows:
    // only do that from an authenticated, operational generation.
    if mode() == Mode::Operational {
        reconcile_derived();
    }
    crate::drivers::serial::println(&format!(
        "ZYRIX: initialized mode={} generation={}",
        mode().as_str(),
        STATE.lock().active.as_ref().map(|d| d.gen).unwrap_or(0)
    ));
    if witness_mismatch {
        crate::drivers::serial::println(
            "ZYRIX: volume generation changed since last commit (snapshot event); console: zyrix doctor baseline",
        );
    }
}
