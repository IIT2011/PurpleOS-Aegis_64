use crate::compositor::COMPOSITOR;
use crate::kernel::{apapplication, apexec, posix, task, uaccess};
use crate::mm::pmm::PageBuffer;
use crate::mm::vmm::{PAGE_NO_EXECUTE, PAGE_WRITABLE};
use crate::security::aegis_detect::{self, AppSigner};
use crate::sync::Spinlock;

const POLICY_PATH: &str = "/System/Applications/trust.policy";
const POLICY_TAG: &[u8] = b"PurpleOS/APP-TRUST/v1\0";
const POLICY_LIMIT: usize = 16 * 1024;
const BUNDLE_LIMIT: usize = apapplication::MAX_BUNDLE_BYTES;
const CONSOLE: u32 = 1;
const SHELL: u32 = 4;
const ALLOWED_CAPABILITIES: u32 = apapplication::GUI | CONSOLE | SHELL | apapplication::NETWORK;
const MAX_PRIORITY: u32 = task::TaskPriority::Normal as u32;
const PAGE: u64 = crate::mm::pmm::PAGE_SIZE as u64;
const STARTUP_ADDRESS: u64 = apexec::RESOURCE_BASE;
const APP_DIR: &str = "System/Applications/";
const APP_EXT: &str = ".apapplication";
const MAX_ID: usize = 55 - APP_DIR.len() - APP_EXT.len();
const MAX_USER_APPS: usize = 128;
const USER_APP_DIR: &str = "/A";
const USER_APP_INDEX: &str = "/A/index";
const USER_APP_EXTENSION: &str = ".apapplication";

pub const ABI_VERSION: u64 = 1;

pub const SYS_ABI_VERSION: u64 = 0x1100;
pub const SYS_STARTUP: u64 = 0x1101;
pub const SYS_WINDOW_CREATE: u64 = 0x1102;
pub const SYS_WINDOW_CLOSE: u64 = 0x1103;
pub const SYS_WINDOW_PRESENT: u64 = 0x1104;
pub const SYS_WINDOW_POLL: u64 = 0x1105;
pub const SYS_WINDOW_SIZE: u64 = 0x1106;
pub const SYS_CONSOLE_WRITE: u64 = 0x1107;
pub const SYS_MEMORY_MAP: u64 = 0x1108;
pub const SYS_MEMORY_UNMAP: u64 = 0x1109;
pub const SYS_SHELL_COMMAND: u64 = 0x110a;
pub const SYS_SHELL_PROMPT: u64 = 0x110b;
#[cfg(feature = "development-sudo")]
const SYS_TEST_SUDO: u64 = 0x110d;

#[cfg(all(
    feature = "development-sudo",
    any(not(debug_assertions), feature = "signed-components")
))]
compile_error!("development-sudo is restricted to unprotected debug kernels");
pub const SYS_WINDOW_GLASS: u64 = 0x110c;
pub const SYS_PREFERENCE_GET: u64 = 0x110e;
pub const SYS_PREFERENCE_SET: u64 = 0x110f;
pub const SYS_NOTIFICATION_SEND: u64 = 0x1110;
pub const SYS_CLIPBOARD_PUSH: u64 = 0x1111;
pub const SYS_CLIPBOARD_GET: u64 = 0x1112;
pub const SYS_INSTALL_APP: u64 = 0x1113;
pub const SYS_REMOVE_APP: u64 = 0x1114;
pub const SYS_DESKTOP_PIN_SET: u64 = 0x1115;
pub const SYS_ACCOUNT_PROFILE_INFO: u64 = 0x1116;
pub const SYS_ACCOUNT_PROFILE_SWITCH: u64 = 0x1117;
pub const SYS_SYSTEM_TICKS: u64 = 0x1118;
pub const SYS_MONITOR_SNAPSHOT: u64 = 0x1119;
pub const SYS_TASK_CONTROL: u64 = 0x111a;
pub const SYS_SLEEP_TICKS: u64 = 0x111b;
pub const SYS_SPAWN_APP: u64 = 0x111c;
pub const SYS_DNS_RESOLVE: u64 = 0x111d;
pub const SYS_HTTPS_ROOTS: u64 = 0x111e;
pub const SYS_ZYRIX_DISPATCH: u64 = 0x111f;
/// Read-only Glassy Engine query: request `{op, arg}`, response words.
pub const SYS_GLASSY_QUERY: u64 = 0x1120;
pub const SYS_APP_MENU_EXPORT: u64 = 0x1121;
pub const SYS_FILE_PICKER: u64 = 0x1122;
pub const SYS_CLIPBOARD_TYPED: u64 = 0x1123;
pub const SYS_AUDIO_PCM: u64 = 0x1124;

static POLICY: Spinlock<Option<PageBuffer>> = Spinlock::new(None);
/// Boot-scoped trust-policy epoch: 0 = no valid snapshot this boot,
/// incremented on every successful (re)load in `init()`.
static POLICY_EPOCH: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
const MAX_LAUNCHERS: usize = 32;
static LAUNCHERS: Spinlock<[Option<AppId>; MAX_LAUNCHERS]> = Spinlock::new([None; MAX_LAUNCHERS]);
static USER_APPLICATIONS: Spinlock<[UserApplication; MAX_USER_APPS]> =
    Spinlock::new([UserApplication::EMPTY; MAX_USER_APPS]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppId {
    bytes: [u8; MAX_ID],
    len: usize,
}

#[derive(Clone, Copy)]
struct UserApplication {
    id: [u8; MAX_ID],
    id_len: usize,
    slot: u32,
}

impl UserApplication {
    const EMPTY: Self = Self {
        id: [0; MAX_ID],
        id_len: 0,
        slot: 0,
    };

    fn matches(&self, id: &str) -> bool {
        self.slot != 0 && self.id_len == id.len() && &self.id[..self.id_len] == id.as_bytes()
    }
}

impl AppId {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

pub fn launcher_for_id(id: &str) -> Option<AppId> {
    LAUNCHERS
        .lock()
        .iter()
        .flatten()
        .copied()
        .find(|entry| entry.as_str() == id)
}

pub fn launchers() -> impl Iterator<Item = AppId> {
    (*LAUNCHERS.lock()).into_iter().flatten()
}

/// Install a publisher-approved bundle into the current account's app store.
/// The system-signed APTRUST1 policy remains the authority for app IDs and keys.
pub fn install_user_application(source_path: &str) -> Result<(), &'static str> {
    if !super::posix::normal_home_child(source_path)
        || !source_path.ends_with(APP_EXT)
        || source_path.len() > 128
    {
        return Err("Choose an .apapplication file inside your home folder");
    }
    if !crate::kernel::storage::is_read_write() {
        return Err("The system volume is read-only; remount it read-write to install apps");
    }
    let size = crate::fs::vfs::file_size(source_path)?;
    if size == 0 || size > BUNDLE_LIMIT {
        return Err("Application bundle exceeds the AegisFS volume capacity");
    }
    let bytes = snapshot(source_path, BUNDLE_LIMIT)?;
    let limits = {
        let engine = COMPOSITOR.lock();
        (engine.width as u32, engine.height as u32)
    };
    let bundle = apapplication::Bundle::parse(&bytes, BUNDLE_LIMIT, limits)
        .map_err(|_| "Malformed application bundle")?;
    if bundle.id.len() > MAX_ID {
        return Err("Application ID exceeds the catalog limit");
    }
    let id = bundle.id;
    // U-01: reserved privileged identities are System-placement only;
    // they can never enter a per-user app store (kernel-enforced, not
    // signer-provisioning discipline).
    if apapplication::is_reserved_system_id(id) {
        return Err("Reserved system applications cannot be installed per-user");
    }
    let (key, mask, priority) =
        signer(id, bundle.key_id).ok_or("Publisher is not authorized by APTRUST1")?;
    let policy = [AppSigner {
        public_key: &key,
        app_id: id,
        scope: apapplication::Scope::User,
        capability_ceiling: mask,
        priority_ceiling: priority,
    }];
    aegis_detect::verify_application(
        &bytes,
        id,
        apapplication::Scope::User,
        &policy,
        (ALLOWED_CAPABILITIES, MAX_PRIORITY),
        BUNDLE_LIMIT,
        limits,
    )
    .map_err(|_| "AegisDetect rejected the application bundle")?;
    if bundle.capabilities & apapplication::GUI == 0 {
        return Err("Only GUI application bundles can be installed here");
    }
    // Hold the catalog lock for the whole reserve/write/persist sequence:
    // the free-slot scan, file-slot selection and index update must not
    // interleave with another install (or removal) or two callers can pick
    // the same entry/file slot and one silently overwrites the other.
    let mut entries = USER_APPLICATIONS.lock();
    let existing = entries.iter().position(|entry| entry.matches(id));
    let old_slot = existing.map(|index| entries[index].slot);
    let already_listed = LAUNCHERS
        .lock()
        .iter()
        .flatten()
        .any(|installed| installed.as_str() == id);
    if !already_listed && LAUNCHERS.lock().iter().all(Option::is_some) {
        return Err("Launcher application catalog is full");
    }
    let entry_index = match existing {
        Some(index) => index,
        None => entries
            .iter()
            .position(|entry| entry.slot == 0)
            .ok_or("User application catalog is full")?,
    };
    let directory = user_application_directory()?;
    if !crate::fs::vfs::is_directory(&directory) {
        let account = super::accounts::local();
        crate::fs::vfs::mkdir_owned_mode(&directory, account.uid, account.gid, 0o700)?;
    }

    let mut slot = None;
    for candidate in 1..=MAX_USER_APPS as u32 + 32 {
        let path = user_application_path(candidate)?;
        if crate::fs::vfs::file_size(&path).is_err() {
            slot = Some(candidate);
            break;
        }
    }
    let slot = slot.ok_or("No free user application storage slot")?;
    let destination = user_application_path(slot)?;
    let clean_destination = destination.trim_start_matches('/');
    let account = super::accounts::local();
    let write_result = crate::kernel::storage::with_fs(|fs| {
        let written =
            fs.write_file_at_owned(clean_destination, 0, &bytes, account.uid, account.gid)?;
        if written != bytes.len() {
            return Err("Incomplete application bundle write");
        }
        fs.set_mode(clean_destination, 0o600)?;
        Ok(())
    })
    .ok_or("System filesystem unavailable")?;
    if let Err(error) = write_result {
        let _ = crate::fs::vfs::delete(&destination);
        return Err(error);
    }

    let mut new_entry = UserApplication::EMPTY;
    new_entry.id[..id.len()].copy_from_slice(id.as_bytes());
    new_entry.id_len = id.len();
    new_entry.slot = slot;
    let old_entry = entries[entry_index];
    entries[entry_index] = new_entry;

    if let Err(error) = persist_user_application_index(&*entries) {
        entries[entry_index] = old_entry;
        let _ = crate::fs::vfs::delete(&destination);
        return Err(error);
    }
    if let Some(old_slot) = old_slot {
        if old_slot != slot {
            if let Ok(old_path) = user_application_path(old_slot) {
                let _ = crate::fs::vfs::delete(&old_path);
            }
        }
    }

    let mut app_id = AppId {
        bytes: [0; MAX_ID],
        len: id.len(),
    };
    app_id.bytes[..id.len()].copy_from_slice(id.as_bytes());
    let mut launchers = LAUNCHERS.lock();
    if !launchers
        .iter()
        .flatten()
        .any(|installed| *installed == app_id)
    {
        if let Some(slot) = launchers.iter_mut().find(|entry| entry.is_none()) {
            *slot = Some(app_id);
        }
    }
    Ok(())
}

fn persist_user_application_index(
    entries: &[UserApplication; MAX_USER_APPS],
) -> Result<(), &'static str> {
    let index_path = user_application_index_path()?;
    if index_path.len() > 55 {
        return Err("User app catalog path exceeds filesystem limits");
    }
    let mut index = [0; 10 * 1024];
    let mut position = 0;
    append_index(&mut index, &mut position, b"USERAPPS1\n")?;
    for entry in entries.iter().filter(|entry| entry.slot != 0) {
        append_index(&mut index, &mut position, &entry.id[..entry.id_len])?;
        append_index(&mut index, &mut position, b"=")?;
        append_slot(&mut index, &mut position, entry.slot)?;
        append_index(&mut index, &mut position, b"\n")?;
    }
    let clean_index = index_path.trim_start_matches('/');
    let account = super::accounts::local();
    let result = crate::kernel::storage::with_fs(|fs| {
        let written =
            fs.write_file_at_owned(clean_index, 0, &index[..position], account.uid, account.gid)?;
        if written != position {
            return Err("Incomplete application catalog write");
        }
        fs.set_mode(clean_index, 0o600)?;
        Ok(())
    })
    .ok_or("System filesystem unavailable")?;
    result?;
    crate::kernel::storage::sync()
}

/// Remove a per-user bundle selected from the user's own app directory.
pub fn remove_user_application(path: &str) -> Result<(), &'static str> {
    if !super::posix::normal_home_child(path) || path.len() > 55 {
        return Err("Choose an app installed in this user's home folder");
    }
    // Same serialization as install: the catalog must not change between
    // the lookup, the persisted removal and the launcher update.
    let mut entries = USER_APPLICATIONS.lock();
    let Some(index) = entries.iter().position(|entry| {
        if entry.slot == 0 {
            return false;
        }
        user_application_path(entry.slot).is_ok_and(|installed| installed == path)
    }) else {
        return Err("This file is not registered as a user-installed app");
    };
    let removed = entries[index];
    let id = core::str::from_utf8(&removed.id[..removed.id_len])
        .map_err(|_| "Invalid user app catalog entry")?;
    let mut running = [task::NativeTaskInfo::EMPTY; 32];
    let count = task::native_snapshot(&mut running);
    if running[..count]
        .iter()
        .any(|entry| entry.app_id.is_some_and(|app_id| app_id.as_str() == id))
    {
        return Err("Close this application before removing it");
    }

    entries[index] = UserApplication::EMPTY;
    if let Err(error) = persist_user_application_index(&*entries) {
        entries[index] = removed;
        return Err(error);
    }
    crate::fs::vfs::delete(path)?;
    crate::kernel::storage::sync()?;

    let mut system_path = alloc::string::String::new();
    system_path
        .try_reserve_exact(APP_DIR.len() + id.len() + APP_EXT.len())
        .map_err(|_| "Out of memory")?;
    system_path.push_str(APP_DIR);
    system_path.push_str(id);
    system_path.push_str(APP_EXT);
    if crate::fs::vfs::file_size(&system_path).is_err() {
        let removed_id = AppId {
            bytes: removed.id,
            len: removed.id_len,
        };
        for entry in LAUNCHERS.lock().iter_mut() {
            if *entry == Some(removed_id) {
                *entry = None;
                break;
            }
        }
    }
    Ok(())
}

fn append_index(output: &mut [u8], position: &mut usize, value: &[u8]) -> Result<(), &'static str> {
    let end = position
        .checked_add(value.len())
        .ok_or("Catalog size overflow")?;
    if end > output.len() {
        return Err("User application catalog is full");
    }
    output[*position..end].copy_from_slice(value);
    *position = end;
    Ok(())
}

fn append_slot(output: &mut [u8], position: &mut usize, slot: u32) -> Result<(), &'static str> {
    let mut digits = [b'0'; 8];
    let mut value = slot;
    for index in (0..digits.len()).rev() {
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    append_index(output, position, &digits)
}

fn snapshot(path: &str, limit: usize) -> Result<PageBuffer, &'static str> {
    crate::kernel::storage::with_fs(|fs| {
        let inode = fs
            .lookup(path.trim_start_matches('/'))
            .ok_or("File not found")?;
        let size = fs.get_file_size(inode).ok_or("Could not read file size")?;
        if size == 0 || size > limit {
            return Err("File exceeds runtime limits");
        }
        let mut bytes = PageBuffer::new(size).ok_or("Out of memory")?;
        if fs.read_file(inode, &mut bytes) != size {
            return Err("Incomplete file read");
        }
        Ok(bytes)
    })
    .unwrap_or(Err("System filesystem unavailable"))
}

fn hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        _ => None,
    }
}

fn policy_entry(line: &str) -> Option<(&str, [u8; 32], u32, u32)> {
    let mut fields = line.split_ascii_whitespace();
    let id = fields
        .next()
        .filter(|id| apapplication::valid_id(id) && id.len() <= MAX_ID)?;
    let key = fields.next()?.as_bytes();
    let capabilities = u32::from_str_radix(fields.next()?, 16).ok()?;
    let priority = fields.next()?.parse().ok()?;
    if key.len() != 64
        || capabilities & !ALLOWED_CAPABILITIES != 0
        || !(1..=MAX_PRIORITY).contains(&priority)
        || fields.next().is_some()
    {
        return None;
    }
    let mut public_key = [0; 32];
    for (slot, pair) in public_key.iter_mut().zip(key.chunks_exact(2)) {
        *slot = (hex(pair[0])? << 4) | hex(pair[1])?;
    }
    Some((id, public_key, capabilities, priority))
}

/// Fail closed: forget any previously authenticated trust snapshot so
/// `signer()`, `classify_package()` and ZYRIX verification stop trusting a
/// stale policy after a failed reload. Resetting the epoch to zero marks
/// the snapshot as unavailable for the rest of this boot.
fn disable_trust() {
    *LAUNCHERS.lock() = [None; MAX_LAUNCHERS];
    *POLICY.lock() = None;
    POLICY_EPOCH.store(0, core::sync::atomic::Ordering::SeqCst);
}

/// Load a boot-scoped trust snapshot. Missing or invalid policy disables
/// launch (no exceptions).
pub fn init() {
    load_user_applications();
    let Ok(bytes) = snapshot(POLICY_PATH, POLICY_LIMIT) else {
        disable_trust();
        return;
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        disable_trust();
        return;
    };
    let mut lines = text.lines();
    if lines.next() != Some("APTRUST1")
        || !lines.all(|line| policy_entry(line).is_some())
        || !aegis_detect::verify_control_file(POLICY_PATH, POLICY_TAG, &bytes)
    {
        crate::drivers::serial::println("AegisDetect: GUI application trust policy rejected");
        disable_trust();
        return;
    }
    let mut catalog = [None; MAX_LAUNCHERS];
    let mut count = 0;
    for (id, _, mask, _) in text.lines().skip(1).filter_map(policy_entry) {
        if count == catalog.len() {
            break;
        }
        if mask & apapplication::GUI == 0
            || catalog[..count]
                .iter()
                .flatten()
                .any(|entry: &AppId| entry.as_str() == id)
        {
            continue;
        }
        let Ok(path) = application_path(id) else {
            continue;
        };
        if crate::fs::vfs::file_size(&path).is_err() {
            continue;
        }
        let mut entry = AppId {
            bytes: [0; MAX_ID],
            len: id.len(),
        };
        entry.bytes[..id.len()].copy_from_slice(id.as_bytes());
        catalog[count] = Some(entry);
        count += 1;
    }
    catalog[..count].sort_unstable_by_key(|entry| match entry.as_ref().map(AppId::as_str) {
        Some("terminal") => 0,
        Some("purple.files") => 1,
        Some("purple.settings") => 2,
        Some("purple.monitor") => 3,
        _ => 4,
    });
    *LAUNCHERS.lock() = catalog;
    *POLICY.lock() = Some(bytes);
    POLICY_EPOCH.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    crate::drivers::serial::println("AegisDetect: GUI application trust policy authenticated");
}

fn signer(id: &str, key_id: &[u8; 32]) -> Option<([u8; 32], u32, u32)> {
    let policy = POLICY.lock();
    let text = core::str::from_utf8(policy.as_deref()?).ok()?;
    let mut matches = text
        .lines()
        .skip(1)
        .filter_map(policy_entry)
        .filter(|record| record.0 == id && crate::crypto::sha256::hash(&record.1) == *key_id);
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some((first.1, first.2, first.3))
}

// ---- ZYRIX trust coordination surface (pub(crate) only) ----
// These accessors expose *decisions* made from the canonical policy
// snapshot. ZYRIX never re-parses policy and never verifies signatures
// itself; `verify_application` remains the only bundle decision point.

pub(crate) fn policy_epoch() -> crate::zyrix::PolicyEpoch {
    crate::zyrix::PolicyEpoch(POLICY_EPOCH.load(core::sync::atomic::Ordering::SeqCst))
}

pub(crate) struct TrustSnapshotView {
    pub epoch: crate::zyrix::PolicyEpoch,
    pub present: bool,
    pub signer_count: usize,
}

pub(crate) fn trust_snapshot_view() -> TrustSnapshotView {
    let policy = POLICY.lock();
    let present = policy.is_some();
    let signer_count = match policy.as_deref() {
        Some(bytes) => core::str::from_utf8(bytes)
            .map(|text| {
                text.lines()
                    .skip(1)
                    .filter(|line| policy_entry(line).is_some())
                    .count()
            })
            .unwrap_or(0),
        None => 0,
    };
    TrustSnapshotView {
        epoch: policy_epoch(),
        present,
        signer_count,
    }
}

/// Classification from policy + placement only. Never from claims
/// inside the bundle.
pub(crate) fn classify_package(
    id: &str,
    key_id: &[u8; 32],
    user_placement: bool,
) -> crate::zyrix::PackageClass {
    use crate::zyrix::PackageClass;
    if signer(id, key_id).is_some() {
        if user_placement {
            PackageClass::UserApp
        } else {
            PackageClass::SystemApp
        }
    } else if id == "vlc" && user_placement {
        // Pinned non-trusted class (see TrustResult::UnsignedException).
        PackageClass::UnsignedException
    } else {
        PackageClass::Unknown
    }
}

fn map_bundle_error(error: apapplication::Error) -> crate::zyrix::TrustResult {
    use crate::zyrix::TrustResult;
    match error {
        apapplication::Error::Trust => TrustResult::UnknownPublisher,
        apapplication::Error::Signature => TrustResult::RejectedSignature,
        apapplication::Error::Policy => TrustResult::PolicyDenied,
        apapplication::Error::Format => TrustResult::Malformed,
        apapplication::Error::Unsupported => TrustResult::Unsupported,
        apapplication::Error::Memory => TrustResult::Unavailable,
        apapplication::Error::Executable(_) => TrustResult::Malformed,
    }
}

/// Digest-bound verification for ZYRIX. `bytes` is the exact snapshot
/// the caller will stage; the digest is recomputed here over those
/// same bytes before any trust decision is delegated.
pub(crate) fn verify_bundle_for_zyrix(
    bytes: &[u8],
    expected_id: &str,
    digest: &[u8; 32],
    limits: (u32, u32),
    user_placement: bool,
) -> crate::zyrix::TrustResult {
    use crate::zyrix::TrustResult;
    if POLICY_EPOCH.load(core::sync::atomic::Ordering::SeqCst) == 0 {
        return TrustResult::Unavailable;
    }
    if crate::crypto::sha256::hash(bytes) != *digest {
        return TrustResult::DigestMismatch;
    }
    let bundle = match apapplication::Bundle::parse(bytes, BUNDLE_LIMIT, limits) {
        Ok(b) => b,
        Err(e) => return map_bundle_error(e),
    };
    if bundle.id != expected_id {
        return TrustResult::PolicyDenied;
    }
    let Some((key, mask, priority)) = signer(expected_id, bundle.key_id) else {
        return TrustResult::UnknownPublisher;
    };
    // U-01: placement is real scope here too — user-placed bundles are
    // verified as User (SYSADMIN rejected), and reserved identities
    // are denied outright at user placement.
    let scope = if user_placement {
        apapplication::Scope::User
    } else {
        apapplication::Scope::System
    };
    if user_placement && apapplication::is_reserved_system_id(expected_id) {
        return TrustResult::PolicyDenied;
    }
    let policy = [AppSigner {
        public_key: &key,
        app_id: expected_id,
        scope,
        capability_ceiling: mask,
        priority_ceiling: priority,
    }];
    match aegis_detect::verify_application(
        bytes,
        expected_id,
        scope,
        &policy,
        (ALLOWED_CAPABILITIES, MAX_PRIORITY),
        BUNDLE_LIMIT,
        limits,
    ) {
        Ok(app) => TrustResult::Verified {
            key_id: *app.bundle.key_id,
            caps_ceiling: mask,
            priority_ceiling: priority,
            policy_epoch: policy_epoch(),
        },
        Err(e) => map_bundle_error(e),
    }
}

/// Rebuild the launcher/user-app catalog from on-disk state. Called by
/// the ZYRIX coordinator after activation changes derived files.
pub(crate) fn refresh_catalog() {
    init();
}

/// Resolution with placement scope (U-01). Reserved privileged IDs
/// never resolve to a per-user slot: scope is proven by where the
/// bundle lives, so a user-store copy of a reserved identity cannot
/// be launched even if a publisher key were delegated for it.
fn application_path_scoped(
    id: &str,
) -> Result<(alloc::string::String, apapplication::Scope), &'static str> {
    if !apapplication::valid_id(id) || id.len() > MAX_ID {
        return Err("Invalid application ID");
    }
    if !apapplication::is_reserved_system_id(id) {
        if let Some(slot) = USER_APPLICATIONS
            .lock()
            .iter()
            .find(|entry| entry.matches(id))
            .map(|entry| entry.slot)
        {
            if let Ok(path) = user_application_path(slot) {
                if crate::fs::vfs::file_size(&path).is_ok() {
                    return Ok((path, apapplication::Scope::User));
                }
            }
        }
    }
    // ZYRIX system store (non-critical system apps): resolution only;
    // launch still re-verifies the bundle through verify_application.
    if let Some(path) = crate::zyrix::kernel::active_system_path(id) {
        if crate::fs::vfs::file_size(&path).is_ok() {
            return Ok((path, apapplication::Scope::System));
        }
    }
    let mut system_path = alloc::string::String::new();
    system_path
        .try_reserve_exact(APP_DIR.len() + id.len() + APP_EXT.len())
        .map_err(|_| "Out of memory")?;
    system_path.push_str(APP_DIR);
    system_path.push_str(id);
    system_path.push_str(APP_EXT);
    if crate::fs::vfs::file_size(&system_path).is_ok() {
        Ok((system_path, apapplication::Scope::System))
    } else {
        Err("Application is not installed")
    }
}

fn application_path(id: &str) -> Result<alloc::string::String, &'static str> {
    application_path_scoped(id).map(|(path, _)| path)
}

fn user_application_directory() -> Result<alloc::string::String, &'static str> {
    let account = super::accounts::local();
    let mut home_buffer = [0; 28];
    let home = account.home(&mut home_buffer);
    let mut path = alloc::string::String::new();
    path.try_reserve_exact(home.len() + USER_APP_DIR.len())
        .map_err(|_| "Out of memory")?;
    path.push_str(home);
    path.push_str(USER_APP_DIR);
    Ok(path)
}

fn user_application_index_path() -> Result<alloc::string::String, &'static str> {
    let account = super::accounts::local();
    let mut home_buffer = [0; 28];
    let home = account.home(&mut home_buffer);
    let mut path = alloc::string::String::new();
    path.try_reserve_exact(home.len() + USER_APP_INDEX.len())
        .map_err(|_| "Out of memory")?;
    path.push_str(home);
    path.push_str(USER_APP_INDEX);
    Ok(path)
}

fn user_application_path(slot: u32) -> Result<alloc::string::String, &'static str> {
    if slot == 0 || slot > 99_999_999 {
        return Err("Invalid user application slot");
    }
    let account = super::accounts::local();
    let mut home_buffer = [0; 28];
    let home = account.home(&mut home_buffer);
    let mut path = alloc::string::String::new();
    path.try_reserve_exact(home.len() + 3 + 8 + USER_APP_EXTENSION.len())
        .map_err(|_| "Out of memory")?;
    path.push_str(home);
    path.push_str("/A/");
    let mut digits = [b'0'; 8];
    let mut value = slot;
    for index in (0..digits.len()).rev() {
        digits[index] = b'0' + (value % 10) as u8;
        value /= 10;
    }
    path.push_str(core::str::from_utf8(&digits).unwrap_or("00000000"));
    path.push_str(USER_APP_EXTENSION);
    if path.len() > 55 {
        return Err("User application path exceeds filesystem limits");
    }
    Ok(path)
}

fn load_user_applications() {
    *USER_APPLICATIONS.lock() = [UserApplication::EMPTY; MAX_USER_APPS];
    let Ok(index_path) = user_application_index_path() else {
        return;
    };
    let Ok(size) = crate::fs::vfs::file_size(&index_path) else {
        return;
    };
    if size > 10 * 1024 {
        return;
    }
    let mut bytes = [0; 10 * 1024];
    let Ok(length) = crate::fs::vfs::read(&index_path, &mut bytes) else {
        return;
    };
    let parsed_len = bytes[..length.min(size)]
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(length.min(size));
    let Ok(text) = core::str::from_utf8(&bytes[..parsed_len]) else {
        return;
    };
    let mut entries = [UserApplication::EMPTY; MAX_USER_APPS];
    let mut count = 0;
    for line in text.lines() {
        let Some((id, slot_text)) = line.split_once('=') else {
            continue;
        };
        let Ok(slot) = slot_text.parse::<u32>() else {
            continue;
        };
        if slot == 0 || id.is_empty() || id.len() > MAX_ID || !apapplication::valid_id(id) {
            continue;
        }
        let Ok(path) = user_application_path(slot) else {
            continue;
        };
        if crate::fs::vfs::file_size(&path).is_err()
            || entries[..count].iter().any(|entry| entry.matches(id))
        {
            continue;
        }
        let mut entry = UserApplication::EMPTY;
        entry.id[..id.len()].copy_from_slice(id.as_bytes());
        entry.id_len = id.len();
        entry.slot = slot;
        entries[count] = entry;
        count += 1;
        if count == MAX_USER_APPS {
            break;
        }
    }
    *USER_APPLICATIONS.lock() = entries;
}

/// Build the Linux x86-64 initial process stack (argc, argv, envp, auxv)
/// for an ABI v2 image at the top of its mapped stack, returning the
/// initial rsp. musl's `_start`/`__libc_start_main` parses this layout;
pub fn launch(id: &str) -> Result<u32, &'static str> {
    launch_with_parent(id, 0, None)
}

pub fn launch_with_parent(
    id: &str,
    parent_pid: u32,
    stdio: Option<[i32; 3]>,
) -> Result<u32, &'static str> {
    let (path, scope) = application_path_scoped(id)?;
    let mut app_id = AppId {
        bytes: [0; MAX_ID],
        len: id.len(),
    };
    app_id.bytes[..id.len()].copy_from_slice(id.as_bytes());
    let bytes = snapshot(&path, BUNDLE_LIMIT)?;
    let limits = {
        let engine = COMPOSITOR.lock();
        (engine.width as u32, engine.height as u32)
    };
    let bundle = apapplication::Bundle::parse(&bytes, BUNDLE_LIMIT, limits)
        .map_err(|_| "Malformed application bundle")?;
    let (bundle, image) = {
        let (key, mask, priority) =
            signer(id, bundle.key_id).ok_or("Application signer is not trusted")?;
        let policy = [AppSigner {
            public_key: &key,
            app_id: id,
            scope,
            capability_ceiling: mask,
            priority_ceiling: priority,
        }];
        let app = aegis_detect::verify_application(
            &bytes,
            id,
            scope,
            &policy,
            (ALLOWED_CAPABILITIES, MAX_PRIORITY),
            BUNDLE_LIMIT,
            limits,
        )
        .map_err(|_| "AegisDetect rejected the application")?;
        (app.bundle, app.image)
    };
    if bundle.capabilities & apapplication::GUI == 0 {
        return Err("A GUI capability is required");
    }

    let space = apexec::AddressSpace::new(&image).ok_or("Unable to map executable")?;
    let stack_base = apexec::STACK_TOP - image.stack_size;
    if image.stack_size > PAGE {
        space
            .map_data(
                stack_base,
                image.stack_size - PAGE,
                &[],
                PAGE_WRITABLE | PAGE_NO_EXECUTE,
            )
            .ok_or("Unable to map user stack")?;
    }
    let mut top_stack_page = [0u8; PAGE as usize];
    let id_bytes = if bundle.id == "org.libreoffice" {
        b"/lo/program/soffice.bin".as_slice()
    } else {
        bundle.id.as_bytes()
    };
    let id_copy_len = id_bytes.len().min(63);
    let str_off = PAGE as usize - 64;
    top_stack_page[str_off..str_off + id_copy_len].copy_from_slice(&id_bytes[..id_copy_len]);
    let argv0_addr = apexec::STACK_TOP - 64;
    let frame_off = PAGE as usize - 192;
    let mut stack_words = [0u64; 14];
    stack_words[0] = 1; // argc
    stack_words[1] = argv0_addr; // argv[0]
    stack_words[2] = 0; // argv[1] = NULL
    stack_words[3] = 0; // envp[0] = NULL
    let mut w = 4usize;
    if let Some(seg0) = image.segments[0].as_ref() {
        if seg0.data.len() >= 64 && &seg0.data[..4] == b"\x7fELF" {
            let e_phoff = u64::from_le_bytes(seg0.data[32..40].try_into().unwrap());
            let e_phentsize = u16::from_le_bytes(seg0.data[54..56].try_into().unwrap()) as u64;
            let e_phnum = u16::from_le_bytes(seg0.data[56..58].try_into().unwrap()) as u64;
            stack_words[w] = 3; // AT_PHDR
            stack_words[w + 1] = seg0.address.saturating_add(e_phoff);
            stack_words[w + 2] = 4; // AT_PHENT
            stack_words[w + 3] = e_phentsize;
            stack_words[w + 4] = 5; // AT_PHNUM
            stack_words[w + 5] = e_phnum;
            w += 6;
        }
    }
    stack_words[w] = 6; // AT_PAGESZ
    stack_words[w + 1] = PAGE;
    stack_words[w + 2] = 0; // AT_NULL
    stack_words[w + 3] = 0;
    for (idx, word) in stack_words.iter().enumerate() {
        let pos = frame_off + idx * 8;
        top_stack_page[pos..pos + 8].copy_from_slice(&word.to_le_bytes());
    }
    space
        .map_data(
            apexec::STACK_TOP - PAGE,
            PAGE,
            &top_stack_page,
            PAGE_WRITABLE | PAGE_NO_EXECUTE,
        )
        .ok_or("Unable to map user stack")?;
    let mut cursor = STARTUP_ADDRESS + PAGE;
    let mut map_section = |bytes: &[u8]| -> Result<(u64, u64), &'static str> {
        if bytes.is_empty() {
            return Ok((0, 0));
        }
        let address = cursor;
        let size = bytes.len() as u64;
        cursor = cursor
            .checked_add(size.next_multiple_of(PAGE))
            .ok_or("Invalid resource range")?;
        if cursor > stack_base - PAGE {
            return Err("Resource section exceeds address space");
        }
        space
            .map_data(address, size, bytes, PAGE_NO_EXECUTE)
            .ok_or("Unable to map application section")?;
        Ok((address, size))
    };
    if bundle.id == "org.libreoffice" && bundle.resources.starts_with(&[0x1f, 0x8b, 0x08]) {
        if let Err(err) = crate::fs::tar_mount::mount_lo_targz(bundle.resources) {
            crate::kprintln!("[app_runtime] warning: failed to mount /lo resources: {}", err);
        }
    }
    let (resources, resources_len) = map_section(bundle.resources)?;
    let (metadata, metadata_len) = map_section(bundle.metadata)?;

    let is_csd = crate::compositor::app_catalog::is_csd(bundle.id);
    let mut compositor = COMPOSITOR.lock();
    let window = compositor
        .create_client_window(
            None,
            bundle.name,
            bundle.width as usize,
            bundle.height as usize,
            is_csd,
        )
        .ok_or("Unable to allocate initial window")?;
    let rsp = apexec::STACK_TOP - 192;
    let committed = (|| {
        let fields = [
            ABI_VERSION,
            window as u64,
            u64::from(bundle.width),
            u64::from(bundle.height),
            resources,
            resources_len,
            metadata,
            metadata_len,
        ];
        let mut record = [0; 64];
        for (field, slot) in fields.into_iter().zip(record.chunks_exact_mut(8)) {
            slot.copy_from_slice(&field.to_le_bytes());
        }
        space.map_data(STARTUP_ADDRESS, PAGE, &record, PAGE_NO_EXECUTE)?;
        space.install_with_parent(
            bundle.name,
            task::TaskPriority::from_u32(bundle.priority),
            (image.entry, rsp),
            task::NativeContext {
                capabilities: bundle.capabilities,
                app_id,
                scope,
            },
            parent_pid,
            stdio,
        )
    })();
    let Some(id) = committed else {
        compositor.close_window(window);
        return Err("Unable to start application task");
    };
    if let Some(win) = compositor.get_window_mut(window) {
        win.owner = Some(id);
        win.app_id = Some(app_id);
        win.client_event([crate::compositor::client::EVENT_FOCUS, 1, 0, 0]);
    }
    compositor.mark_scene_dirty();
    let mut launchers = LAUNCHERS.lock();
    if let Some(index) = launchers.iter().position(|entry| *entry == Some(app_id)) {
        launchers[..=index].rotate_right(1);
    }
    Ok(id)
}

fn switch_account_profile(owner: u32, index: usize) -> Result<i64, i64> {
    if index >= crate::kernel::accounts::profile_count() {
        return Err(-posix::EINVAL);
    }
    if crate::kernel::accounts::active_profile() == index {
        return Ok(0);
    }
    if !crate::kernel::accounts::switch_profile(index) {
        return Err(-posix::EINVAL);
    }

    let mut tasks = [task::NativeTaskInfo::EMPTY; task::MAX_TASKS];
    let count = task::native_snapshot(&mut tasks);
    for info in tasks[..count].iter() {
        if info.id != owner {
            let _ = task::kill_native(info.id);
        }
    }
    {
        let mut compositor = COMPOSITOR.lock();
        let mut windows = [0usize; crate::compositor::MAX_WINDOWS];
        let mut window_count = 0;
        for window in compositor.windows.iter().flatten() {
            if window.owner != Some(owner) {
                windows[window_count] = window.id;
                window_count += 1;
            }
        }
        for id in windows[..window_count].iter().copied() {
            compositor.close_window(id);
        }
        compositor.close_panels();
    }

    crate::kernel::preferences::init();
    crate::kernel::desktop_services::reset_user_session();
    let account = crate::kernel::accounts::local();
    let mut home = [0u8; 28];
    let home = account.home(&mut home);
    task::set_current_account(account.uid, account.gid, home);
    crate::kernel::desktop_lock::init();
    init(); // Rebuild the launcher catalog against the selected home directory.
    Ok(0)
}

pub fn dispatch(
    owner: u32,
    native: task::NativeContext,
    number: u64,
    a: u64,
    b: u64,
    c: u64,
) -> i64 {
    use crate::compositor::client;
    // GUI is required only by the window/desktop service calls; console-only
    // tasks must still be able to exit, yield, get their pid, map memory and
    // write to the console. Each arm below keeps its own capability checks.
    if native.capabilities & apapplication::GUI == 0
        && matches!(
            number,
            SYS_WINDOW_CREATE
                | SYS_WINDOW_CLOSE
                | SYS_WINDOW_PRESENT
                | SYS_WINDOW_POLL
                | SYS_WINDOW_SIZE
                | SYS_WINDOW_GLASS
                | SYS_APP_MENU_EXPORT
                | SYS_FILE_PICKER
                | SYS_CLIPBOARD_TYPED
                | SYS_AUDIO_PCM
                | SYS_PREFERENCE_GET
                | SYS_PREFERENCE_SET
                | SYS_DESKTOP_PIN_SET
                | SYS_ACCOUNT_PROFILE_INFO
                | SYS_ACCOUNT_PROFILE_SWITCH
                | SYS_MONITOR_SNAPSHOT
                | SYS_TASK_CONTROL
                | SYS_SPAWN_APP
                | SYS_NOTIFICATION_SEND
                | SYS_CLIPBOARD_PUSH
                | SYS_CLIPBOARD_GET
                | SYS_INSTALL_APP
                | SYS_REMOVE_APP
        )
    {
        return -posix::EPERM;
    }
    // U-01: privileged identities only exercise their arms from proven
    // System placement; a user-scope task carrying the same app_id
    // (e.g. via a delegated key) gets -EPERM like any other app.
    let system_scope = native.scope == apapplication::Scope::System;
    let result = match number {
        crate::kernel::syscall::SYS_EXIT | crate::kernel::syscall::SYS_EXIT_GROUP => {
            let mut engine = COMPOSITOR.lock();
            let mut to_close = [0; crate::compositor::MAX_WINDOWS];
            let mut count = 0;
            for win in engine.windows.iter().flatten() {
                if win.owner == Some(owner) {
                    to_close[count] = win.id;
                    count += 1;
                }
            }
            for &id in &to_close[..count] {
                engine.close_window(id);
            }
            drop(engine);
            // Reclaim Aegis3D contexts, buffers and DMA backing before the
            // task disappears. The helper is a no-op without a context.
            crate::drivers::aegis3d::release_process(owner);
            task::exit()
        }
        crate::kernel::syscall::SYS_SCHED_YIELD => {
            task::yield_now();
            Ok(0)
        }
        crate::kernel::syscall::SYS_GETPID => Ok(i64::from(owner)),
        SYS_ABI_VERSION => Ok(ABI_VERSION as i64),
        SYS_STARTUP => Ok(STARTUP_ADDRESS as i64),
        SYS_WINDOW_CREATE => client::create(owner, native.app_id, a, b, c),
        SYS_WINDOW_CLOSE => client::close(owner, a),
        SYS_WINDOW_PRESENT => client::present(owner, a, b, c),
        SYS_WINDOW_POLL => client::poll(owner, a, b),
        SYS_WINDOW_SIZE => client::size(owner, a),
        SYS_WINDOW_GLASS => client::set_glass(owner, a, b),
        SYS_PREFERENCE_GET => preference_get(a, b, c),
        SYS_PREFERENCE_SET
            if native.app_id.as_str() == "purple.settings" && system_scope =>
        {
            preference_set(a, b, c)
        }
        SYS_DESKTOP_PIN_SET => {
            if native.app_id.as_str() != "purple.settings"
                || !system_scope
                || crate::kernel::desktop_lock::is_locked()
            {
                Err(-posix::EPERM)
            } else {
                crate::drivers::serial::println("Desktop PIN update requested by Settings");
                let mut pin = [0u8; 12];
                let length = b as usize;
                if !(4..=12).contains(&length) {
                    Err(-posix::EINVAL)
                } else if let Err(error) = uaccess::copy_from_user(a, &mut pin[..length]) {
                    crate::drivers::serial::println(
                        "Desktop PIN update rejected: invalid app memory",
                    );
                    Err(error)
                } else {
                    let res = crate::kernel::desktop_lock::configure(&pin[..length]);
                    pin.fill(0);
                    match res {
                        Ok(()) => {
                            crate::drivers::serial::println("Desktop PIN verifier persisted");
                            Ok(0)
                        }
                        Err(reason) => {
                            crate::drivers::serial::print("Desktop lock PIN update failed: ");
                            crate::drivers::serial::println(reason);
                            Err(-posix::EIO)
                        }
                    }
                }
            }
        }
        SYS_ACCOUNT_PROFILE_INFO
            if native.app_id.as_str() == "purple.settings" && system_scope =>
        {
            Ok(((crate::kernel::accounts::profile_count() as u64) << 32
                | crate::kernel::accounts::active_profile() as u64) as i64)
        }
        SYS_ACCOUNT_PROFILE_SWITCH
            if native.app_id.as_str() == "purple.settings" && system_scope =>
        {
            switch_account_profile(owner, a as usize)
        }
        SYS_SYSTEM_TICKS => Ok(crate::drivers::pit::get_ticks() as i64),
        SYS_GLASSY_QUERY => glassy_query(a, b, c),
        SYS_APP_MENU_EXPORT => client::export_menus(owner, a, b, c),
        SYS_FILE_PICKER => file_picker_resolve(a, b, c),
        SYS_CLIPBOARD_TYPED => clipboard_typed_op(a, b, c),
        SYS_AUDIO_PCM => Ok(audio_pcm_op(a, b, c)),
        // K-03: global RAM/heap/CPU snapshot is for proven System-scope
        // apps (Settings/Monitor), not every GUI-capable user app.
        SYS_MONITOR_SNAPSHOT if system_scope => monitor_snapshot(a, b),
        SYS_TASK_CONTROL
            if native.app_id.as_str() == "purple.monitor" && system_scope =>
        {
            task_control(owner, a, b)
        }
        SYS_SLEEP_TICKS => {
            task::sleep(a.clamp(1, 100));
            Ok(0)
        }
        // Spawn policy: only the app owning the focused window (the one the
        // user is interacting with) or a proven System-scope app may launch
        // another application. Signed-bundle verification still decides
        // what can actually run.
        SYS_SPAWN_APP => {
            if system_scope || crate::compositor::focused_owner_tid() == Some(owner) {
                spawn_app_sys(owner, a, b, c)
            } else {
                Err(-posix::EPERM)
            }
        }
        SYS_DNS_RESOLVE if native.capabilities & apapplication::NETWORK != 0 => {
            dns_resolve_sys(a, b, c)
        }
        SYS_HTTPS_ROOTS => https_roots_sys(a, b),
        SYS_ZYRIX_DISPATCH if native.app_id.as_str() == "zyrix" && system_scope => {
            crate::zyrix::kernel::dispatch(a, b, c)
        }
        SYS_NOTIFICATION_SEND => notification_send(a, b, c),
        SYS_CLIPBOARD_PUSH => clipboard_push(a, b),
        SYS_CLIPBOARD_GET => clipboard_get(owner, a, b, c),
        SYS_INSTALL_APP
            if native.app_id.as_str() == "purple.files" && system_scope =>
        {
            install_app(a)
        }
        SYS_REMOVE_APP
            if native.app_id.as_str() == "purple.files" && system_scope =>
        {
            remove_app(a)
        }
        SYS_CONSOLE_WRITE if native.capabilities & CONSOLE != 0 => write_console(a, b),
        SYS_MEMORY_MAP => map_memory(a),
        SYS_MEMORY_UNMAP => unmap_memory(a),
        SYS_SHELL_COMMAND if native.capabilities & SHELL != 0 => shell_command(owner, a, b, c),
        SYS_SHELL_PROMPT if native.capabilities & SHELL != 0 => shell_prompt(owner, a, b),
        #[cfg(feature = "development-sudo")]
        SYS_TEST_SUDO if native.capabilities & SHELL != 0 => test_sudo(owner, a, b, c),
        _ => Err(-posix::EPERM),
    };
    result.unwrap_or_else(|error| error)
}

fn spawn_app_sys(owner: u32, id_ptr: u64, id_len: u64, stdio_ptr: u64) -> Result<i64, i64> {
    if id_len == 0 || id_len > 128 {
        return Err(-posix::EINVAL);
    }
    let mut raw = [0u8; 128];
    let len = id_len as usize;
    uaccess::copy_from_user(id_ptr, &mut raw[..len])?;
    let mut id_str = core::str::from_utf8(&raw[..len]).map_err(|_| -posix::EINVAL)?;
    if let Some(rest) = id_str.strip_prefix("/system/applications/") {
        id_str = rest;
    } else if let Some(rest) = id_str.strip_prefix("/apps/") {
        id_str = rest;
    }
    if let Some(stripped) = id_str.strip_suffix(".apapplication") {
        id_str = stripped;
    }
    let stdio = if stdio_ptr != 0 {
        let mut buf = [0u8; 12];
        uaccess::copy_from_user(stdio_ptr, &mut buf)?;
        Some([
            i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
            i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            i32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        ])
    } else {
        None
    };
    match launch_with_parent(id_str, owner, stdio) {
        Ok(child_pid) => Ok(child_pid as i64),
        Err("Application signer is not trusted") | Err("Invalid application ID") => {
            Err(-posix::EACCES)
        }
        Err(_) => Err(-posix::ENOENT),
    }
}

fn dns_resolve_sys(host_ptr: u64, host_len: u64, out_ip_ptr: u64) -> Result<i64, i64> {
    if host_len == 0 || host_len > 253 {
        return Err(-posix::EINVAL);
    }
    let mut raw = [0u8; 253];
    let len = host_len as usize;
    uaccess::copy_from_user(host_ptr, &mut raw[..len])?;
    let host = core::str::from_utf8(&raw[..len]).map_err(|_| -posix::EINVAL)?;
    let ip = if host.eq_ignore_ascii_case("localhost") {
        [127, 0, 0, 1]
    } else {
        crate::net::dns::resolve_auto(host).map_err(|_| -posix::ENOENT)?
    };
    uaccess::copy_to_user(&ip, out_ip_ptr)?;
    Ok(0)
}

fn https_roots_sys(buf_ptr: u64, buf_len: u64) -> Result<i64, i64> {
    let total = crate::net::https_roots::bundle_len().ok_or(-posix::ENOENT)?;
    if buf_ptr == 0 && buf_len == 0 {
        return Ok(total as i64);
    }
    let cap = (buf_len as usize).min(total).min(1024 * 1024);
    let mut tmp = alloc::vec![0u8; cap];
    let copied = crate::net::https_roots::copy_bundle(&mut tmp).ok_or(-posix::ENOENT)?;
    uaccess::copy_to_user(&tmp[..copied], buf_ptr)?;
    Ok(copied as i64)
}

fn notification_send(title_ptr: u64, body_ptr: u64, level: u64) -> Result<i64, i64> {
    let mut title = [0; 65];
    let mut body = [0; 129];
    let title_len = uaccess::copy_str_from_user(title_ptr, &mut title)?;
    let body_len = uaccess::copy_str_from_user(body_ptr, &mut body)?;
    let level = match level {
        0 => crate::kernel::desktop_services::NotificationLevel::Info,
        1 => crate::kernel::desktop_services::NotificationLevel::Success,
        2 => crate::kernel::desktop_services::NotificationLevel::Warning,
        3 => crate::kernel::desktop_services::NotificationLevel::Error,
        _ => return Err(-posix::EINVAL),
    };
    let title = core::str::from_utf8(&title[..title_len]).map_err(|_| -posix::EINVAL)?;
    let body = core::str::from_utf8(&body[..body_len]).map_err(|_| -posix::EINVAL)?;
    crate::kernel::desktop_services::notify(title, body, level)
        .map(|id| id as i64)
        .ok_or(-posix::EINVAL)
}

fn clipboard_push(text_ptr: u64, private: u64) -> Result<i64, i64> {
    if private > 1 {
        return Err(-posix::EINVAL);
    }
    let mut text = [0; 257];
    let length = uaccess::copy_str_from_user(text_ptr, &mut text)?;
    let value = core::str::from_utf8(&text[..length]).map_err(|_| -posix::EINVAL)?;
    Ok(crate::kernel::desktop_services::clipboard_push(value, private != 0) as i64)
}

fn clipboard_get(owner: u32, index: u64, output_ptr: u64, capacity: u64) -> Result<i64, i64> {
    let index = usize::try_from(index).map_err(|_| -posix::EINVAL)?;
    let capacity = usize::try_from(capacity).map_err(|_| -posix::EINVAL)?;
    if capacity > 256 {
        return Err(-posix::EINVAL);
    }
    let focused = {
        let compositor = COMPOSITOR.lock();
        compositor.windows.iter().flatten().any(|window| {
            window.owner == Some(owner)
                && window.is_focused
                && window.is_visible
                && !window.is_minimized
        })
    };
    if !focused {
        return Err(-posix::EPERM);
    }
    let item = crate::kernel::desktop_services::clipboard_get(index).ok_or(-posix::ENOENT)?;
    let value = item.as_str().as_bytes();
    if value.len() > capacity {
        return Err(-posix::EINVAL);
    }
    uaccess::copy_to_user(value, output_ptr)?;
    Ok(value.len() as i64)
}

fn install_app(path_ptr: u64) -> Result<i64, i64> {
    let mut path = [0; 129];
    let length = uaccess::copy_str_from_user(path_ptr, &mut path)?;
    let path = core::str::from_utf8(&path[..length]).map_err(|_| -posix::EINVAL)?;
    match install_user_application(path) {
        Ok(()) => Ok(0),
        Err(reason) => {
            crate::drivers::serial::print("User app install rejected: ");
            crate::drivers::serial::println(reason);
            Err(-posix::EPERM)
        }
    }
}

fn remove_app(path_ptr: u64) -> Result<i64, i64> {
    let mut path = [0; 129];
    let length = uaccess::copy_str_from_user(path_ptr, &mut path)?;
    let path = core::str::from_utf8(&path[..length]).map_err(|_| -posix::EINVAL)?;
    match remove_user_application(path) {
        Ok(()) => Ok(0),
        Err(reason) => {
            crate::drivers::serial::print("User app removal rejected: ");
            crate::drivers::serial::println(reason);
            Err(-posix::EPERM)
        }
    }
}

fn preference_get(key_ptr: u64, output_ptr: u64, capacity: u64) -> Result<i64, i64> {
    let mut key = [0; 33];
    let key_len = uaccess::copy_str_from_user(key_ptr, &mut key)?;
    let capacity = usize::try_from(capacity).map_err(|_| -posix::EINVAL)?;
    if capacity > 64 {
        return Err(-posix::EINVAL);
    }
    let mut value = [0; 64];
    let Some(length) =
        crate::kernel::preferences::get(&key[..key_len], &mut value).map_err(|_| -posix::EINVAL)?
    else {
        return Err(-posix::ENOENT);
    };
    if capacity < length {
        return Err(-posix::EINVAL);
    }
    uaccess::copy_to_user(&value[..length], output_ptr)?;
    Ok(length as i64)
}

fn preference_set(key_ptr: u64, value_ptr: u64, length: u64) -> Result<i64, i64> {
    let mut key = [0; 33];
    let key_len = uaccess::copy_str_from_user(key_ptr, &mut key)?;
    let length = usize::try_from(length).map_err(|_| -posix::EINVAL)?;
    if length > 64 {
        return Err(-posix::EINVAL);
    }
    let mut value = [0; 64];
    uaccess::copy_from_user(value_ptr, &mut value[..length])?;
    let persisted = crate::kernel::preferences::set(&key[..key_len], &value[..length])
        .map_err(|_| -posix::EINVAL)?;
    Ok(if persisted { 0 } else { 1 })
}

fn map_memory(length: u64) -> Result<i64, i64> {
    if length == 0 || length > apexec::HEAP_SIZE {
        return Err(-posix::EINVAL);
    }
    let length = length.next_multiple_of(PAGE);
    // Select and reserve the address range under the scheduler lock, then
    // drop it before allocating frames / touching page tables.
    let (target_cr3, address) = {
        let mut scheduler = task::SCHED.lock();
        let cur_idx = scheduler.current[task::get_current_cpu()].ok_or(-posix::ESRCH)?;
        let target_cr3 = scheduler.tasks[cur_idx].cr3;
        // Account and reserve on the calling task: it cannot be reaped while
        // executing this call, whereas the lowest-id thread sharing the CR3
        // could disappear between dropping the lock and mapping.
        if scheduler.tasks[cur_idx].native_heap.len() >= task::NATIVE_MAPPINGS {
            return Err(-posix::ENOSPC);
        }
        // U-02: native heap charges count against the per-uid quota.
        {
            let uid = scheduler.tasks[cur_idx].uid;
            if uid != 0 {
                let used: u64 = scheduler
                    .tasks
                    .iter()
                    .filter(|t| {
                        t.uid == uid
                            && !matches!(
                                t.state,
                                task::TaskState::Unused | task::TaskState::Terminated
                            )
                    })
                    .fold(0u64, |a, t| a.saturating_add(t.user_mem_bytes));
                let projected = used.checked_add(length).ok_or(-posix::ENOMEM)?;
                if projected > task::PER_UID_MEM_LIMIT {
                    return Err(-posix::ENOMEM);
                }
            }
        }
        scheduler.tasks[cur_idx]
            .native_heap
            .try_reserve(1)
            .map_err(|_| -posix::ENOMEM)?;
        let limit = apexec::HEAP_BASE
            .checked_add(apexec::HEAP_SIZE)
            .ok_or(-posix::ENOMEM)?;
        let mut address = apexec::HEAP_BASE;
        loop {
            let end = address.checked_add(length).ok_or(-posix::ENOMEM)?;
            if end > limit {
                return Err(-posix::ENOMEM);
            }
            // Check across all tasks sharing this CR3 (including unreaped threads) so
            // concurrent or exited threads never cause HEAP_BASE address reuse.
            let mut next: Option<u64> = None;
            for t in scheduler
                .tasks
                .iter()
                .filter(|t| t.cr3 == target_cr3 && !matches!(t.state, task::TaskState::Unused))
            {
                for &(base, size) in t.native_heap.iter() {
                    let Some(entry_end) = base.checked_add(size) else {
                        continue;
                    };
                    if address < entry_end && base < end {
                        next = Some(match next {
                            Some(previous) => previous.max(entry_end),
                            None => entry_end,
                        });
                    }
                }
            }
            match next {
                Some(after) => address = after,
                None => break,
            }
        }
        // Reserve the range in the shared heap table before releasing the
        // lock so a concurrent map for the same CR3 cannot pick it too.
        scheduler.tasks[cur_idx].native_heap.push((address, length));
        scheduler.tasks[cur_idx].user_mem_bytes =
            scheduler.tasks[cur_idx].user_mem_bytes.saturating_add(length);
        (target_cr3, address)
    };
    if apexec::map_private(
        target_cr3 as *mut _,
        address,
        length,
        &[],
        PAGE_WRITABLE | PAGE_NO_EXECUTE,
    )
    .is_none()
    {
        // Roll the reservation back; map_private already freed any pages
        // it managed to map before failing.
        let mut scheduler = task::SCHED.lock();
        for t in scheduler.tasks.iter_mut() {
            if t.cr3 != target_cr3 {
                continue;
            }
            if let Some(pos) = t
                .native_heap
                .iter()
                .position(|&mapping| mapping == (address, length))
            {
                t.native_heap.swap_remove(pos);
                t.user_mem_bytes = t.user_mem_bytes.saturating_sub(length);
                break;
            }
        }
        return Err(-posix::ENOMEM);
    }
    Ok(address as i64)
}

fn unmap_memory(address: u64) -> Result<i64, i64> {
    let mut scheduler = task::SCHED.lock();
    let cur_idx = scheduler.current[task::get_current_cpu()].ok_or(-posix::ESRCH)?;
    let target_cr3 = scheduler.tasks[cur_idx].cr3;
    for t in scheduler.tasks.iter_mut() {
        if t.cr3 != target_cr3
            || matches!(
                t.state,
                task::TaskState::Unused | task::TaskState::Terminated
            )
        {
            continue;
        }
        if let Some(pos) = t.native_heap.iter().position(|&(base, _)| base == address) {
            let (_, length) = t.native_heap.swap_remove(pos);
            t.user_mem_bytes = t.user_mem_bytes.saturating_sub(length);
            crate::mm::vmm::free_user_range(target_cr3 as *mut _, address, address + length);
            return Ok(0);
        }
    }
    Err(-posix::EINVAL)
}

fn write_console(source: u64, length: u64) -> Result<i64, i64> {
    let mut bytes = [0; 256];
    let size = usize::try_from(length).map_err(|_| -posix::EINVAL)?;
    let bytes = bytes.get_mut(..size).ok_or(-posix::EINVAL)?;
    uaccess::copy_from_user(source, bytes)?;
    let text = core::str::from_utf8(bytes).map_err(|_| -posix::EINVAL)?;
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(-posix::EINVAL);
    }
    crate::drivers::serial::print(text);
    Ok(size as i64)
}

/// Enforce Ring-3 filesystem isolation on `SYS_SHELL_COMMAND`:
/// unprivileged Ring-3 applications may never read, list, modify, or delete
/// protected OS/system trees (`/System`, `/Boot`, `/Kernel`, `/etc`, `/sbin`,
/// `/proc`, `/dev`) or escape via `..` traversal.
fn ring3_command_touches_protected_path(line: &str) -> bool {
    const PROTECTED_PREFIXES: &[&str] = &[
        "/system", "/boot", "/kernel", "/etc", "/sbin", "/proc", "/dev",
        "system/", "boot/", "kernel/", "etc/", "sbin/", "proc/", "dev/",
    ];
    for raw_tok in line.split_whitespace() {
        let tok = raw_tok.trim_matches(|c| c == '"' || c == '\'' || c == '>');
        if tok.is_empty() {
            continue;
        }
        if tok.contains("..") {
            return true;
        }
        // Normalize repeated leading slashes (e.g. "//System") into a small stack buffer
        let mut lower = [0u8; 64];
        let mut len = 0usize;
        let mut prev_slash = false;
        for &b in tok.as_bytes() {
            let lb = b.to_ascii_lowercase();
            if lb == b'/' {
                if prev_slash {
                    continue;
                }
                prev_slash = true;
            } else {
                prev_slash = false;
            }
            if len < lower.len() {
                lower[len] = lb;
                len += 1;
            }
        }
        let norm = core::str::from_utf8(&lower[..len]).unwrap_or("");
        for &prefix in PROTECTED_PREFIXES {
            if norm == prefix
                || norm.starts_with(prefix)
                && (prefix.ends_with('/')
                    || norm.len() == prefix.len()
                    || norm.as_bytes().get(prefix.len()) == Some(&b'/'))
            {
                return true;
            }
        }
        // Block bare "system", "boot", "kernel" target tokens in fs commands
        if matches!(norm, "system" | "boot" | "kernel") {
            return true;
        }
    }
    false
}

fn shell_command(owner: u32, source: u64, length: u64, destination: u64) -> Result<i64, i64> {
    let mut input = [0; 240];
    let input = input.get_mut(..length as usize).ok_or(-posix::EINVAL)?;
    uaccess::copy_from_user(source, input)?;
    let line = core::str::from_utf8(input)
        .map_err(|_| -posix::EINVAL)?
        .trim();
    if !line
        .bytes()
        .all(|byte| (b' '..=b'~').contains(&byte) && !b"&;<".contains(&byte))
    {
        return Err(-posix::EINVAL);
    }
    if ring3_command_touches_protected_path(line) {
        return Err(-posix::EACCES);
    }
    let capacity = crate::drivers::serial::CAPTURE_LIMIT;
    uaccess::validate_user_range(destination, capacity, true)?;
    let mut output = alloc::vec::Vec::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| -posix::ENOMEM)?;
    output.resize(capacity, 0);
    let length = crate::kernel::shell::gui_command(owner, line, &mut output);
    uaccess::copy_to_user(&output[..length], destination)?;
    Ok(length as i64)
}

#[cfg(feature = "development-sudo")]
fn test_sudo(owner: u32, source: u64, length: u64, destination: u64) -> Result<i64, i64> {
    const PASSWORD: &[u8] = b"12345";
    let mut request = [0u8; 245];
    let request = request.get_mut(..length as usize).ok_or(-posix::EINVAL)?;
    uaccess::copy_from_user(source, request)?;
    let (password, command) = request
        .split_at_checked(PASSWORD.len())
        .ok_or(-posix::EINVAL)?;
    if password != PASSWORD {
        return Err(-posix::EACCES);
    }
    let command = core::str::from_utf8(command).map_err(|_| -posix::EINVAL)?;
    let command = command.trim();
    if command.is_empty()
        || !command
            .bytes()
            .all(|byte| (b' '..=b'~').contains(&byte) && !b"&;<>|".contains(&byte))
    {
        return Err(-posix::EINVAL);
    }
    let capacity = crate::drivers::serial::CAPTURE_LIMIT;
    uaccess::validate_user_range(destination, capacity, true)?;
    let mut output = alloc::vec::Vec::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| -posix::ENOMEM)?;
    output.resize(capacity, 0);
    let size = crate::kernel::shell::gui_sudo_command(owner, command, &mut output);
    uaccess::copy_to_user(&output[..size], destination)?;
    Ok(size as i64)
}

fn shell_prompt(owner: u32, destination: u64, capacity: u64) -> Result<i64, i64> {
    let mut prompt = [0; crate::kernel::shell::GUI_PROMPT_CAPACITY];
    let length = crate::kernel::shell::gui_prompt(owner, &mut prompt);
    if capacity < length as u64 {
        return Err(-posix::ENOSPC);
    }
    uaccess::copy_to_user(&prompt[..length], destination)?;
    Ok(length as i64)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MonitorTaskEntry {
    id: u32,
    ppid: u32,
    state: u8,
    priority: u8,
    is_user: u8,
    is_native: u8,
    cpu_id: u8,
    name_len: u8,
    cgroup_id: u16,
    cpu_ticks: u64,
    mem_kib: u32,
    _pad: u32,
    name: [u8; 32],
}

impl MonitorTaskEntry {
    const EMPTY: Self = Self {
        id: 0,
        ppid: 0,
        state: 0,
        priority: 0,
        is_user: 0,
        is_native: 0,
        cpu_id: 0,
        name_len: 0,
        cgroup_id: 0,
        cpu_ticks: 0,
        mem_kib: 0,
        _pad: 0,
        name: [0; 32],
    };
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MonitorSnapshot {
    ticks: u64,
    online_cpus: u32,
    sched_policy: u8,
    gpu_3d_active: u8,
    disk_mounted: u8,
    cpu_brand_len: u8,
    total_ram_kib: u64,
    free_ram_kib: u64,
    used_ram_kib: u64,
    heap_used_bytes: u64,
    heap_total_bytes: u64,
    zram_saved_kib: u64,
    zram_pages: u32,
    task_count: u16,
    refresh_hz: u16,
    cpu_brand: [u8; 48],
    core_kinds: [u8; 16],
    core_busy_ticks: [u64; 16],
    tasks: [MonitorTaskEntry; 32],
}

/// `0x1120`: read-only Glassy Engine query.
///
/// `request` points to `{ u32 op, u32 arg }`, `response` receives
/// little-endian u32 words and `capacity` is its byte size. Returns the number
/// of bytes written. No engine resource is exposed and nothing is mutated.
fn glassy_query(request: u64, response: u64, capacity: u64) -> Result<i64, i64> {
    let mut raw = [0u8; 8];
    uaccess::copy_from_user(request, &mut raw)?;
    let op = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let arg = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if capacity < 4 {
        return Err(-posix::EINVAL);
    }
    let mut words = [0u32; crate::compositor::glassy_bridge::GLASSY_RESPONSE_WORDS];
    let bytes =
        crate::compositor::glassy_query(op, arg, &mut words).map_err(|_| -posix::EINVAL)?;
    let mut out = [0u8; crate::compositor::glassy_bridge::GLASSY_RESPONSE_WORDS * 4];
    let words_used = (bytes / 4).min(words.len());
    for (index, word) in words[..words_used].iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let length = (capacity as usize).min(bytes).min(out.len());
    uaccess::copy_to_user(&out[..length], response)?;
    Ok(length as i64)
}

fn monitor_snapshot(destination: u64, capacity: u64) -> Result<i64, i64> {
    let needed = core::mem::size_of::<MonitorSnapshot>();
    if (capacity as usize) < needed {
        return Err(-posix::ENOSPC);
    }

    let total_frames = crate::mm::pmm::total_frames_count() as u64;
    let free_frames = crate::mm::pmm::free_frames_count() as u64;
    let used_frames = total_frames.saturating_sub(free_frames);
    let (heap_used, heap_total) = crate::mm::heap::get_status();
    let (zram_slots, _zram_cap, zram_orig, zram_comp) = crate::mm::zram::stats();
    let (topo, policy) = crate::kernel::topology_sched::snapshot();
    let cpu_info = crate::arch::x86_64::cpu::get_bsp_info();
    let brand_bytes = cpu_info.brand_str().as_bytes();

    let mut snap = MonitorSnapshot {
        ticks: crate::drivers::pit::get_ticks(),
        online_cpus: crate::kernel::smp::get_online_count(),
        sched_policy: policy as u8,
        gpu_3d_active: u8::from(crate::drivers::gpu_accel::is_available()),
        disk_mounted: u8::from(crate::kernel::storage::is_mounted()),
        cpu_brand_len: brand_bytes.len().min(48) as u8,
        total_ram_kib: total_frames * 4,
        free_ram_kib: free_frames * 4,
        used_ram_kib: used_frames * 4,
        heap_used_bytes: heap_used as u64,
        heap_total_bytes: heap_total as u64,
        zram_saved_kib: zram_orig.saturating_sub(zram_comp) / 1024,
        zram_pages: zram_slots as u32,
        task_count: 0,
        refresh_hz: crate::compositor::desktop::ANIMATION_HZ as u16,
        cpu_brand: [0; 48],
        core_kinds: [0; 16],
        core_busy_ticks: [0; 16],
        tasks: [MonitorTaskEntry::EMPTY; 32],
    };

    let blen = snap.cpu_brand_len as usize;
    snap.cpu_brand[..blen].copy_from_slice(&brand_bytes[..blen]);
    for (i, node) in topo.iter().enumerate().take(16) {
        snap.core_kinds[i] = node.core_kind as u8;
    }

    {
        // Read caller uid BEFORE acquiring task::SCHED.lock() — posix_geteuid()
        // locks SCHED internally, which would self-deadlock on the same CPU.
        let caller_uid = crate::kernel::posix::posix_geteuid();
        let sched = task::SCHED.lock();
        // User separation: non-root callers only see their own tasks
        // (matches /proc/tasks filtering in VFS).
        let mut count = 0usize;
        for t in sched.tasks.iter() {
            if matches!(
                t.state,
                task::TaskState::Unused | task::TaskState::Terminated
            ) {
                continue;
            }
            if caller_uid != 0 && t.uid != caller_uid as u16 {
                continue;
            }
            let cpu_idx = (t.last_cpu as usize).min(15);
            if t.priority != task::TaskPriority::Idle {
                snap.core_busy_ticks[cpu_idx] =
                    snap.core_busy_ticks[cpu_idx].saturating_add(t.cpu_ticks);
            }

            if count < snap.tasks.len() {
                let mut entry = MonitorTaskEntry::EMPTY;
                entry.id = t.id;
                entry.ppid = t.ppid;
                entry.state = match t.state {
                    task::TaskState::Running => 1,
                    task::TaskState::Ready => 2,
                    task::TaskState::Sleeping => 3,
                    task::TaskState::Blocked => 4,
                    task::TaskState::Stopped => 5,
                    _ => 0,
                };
                entry.priority = t.priority as u8;
                entry.is_user = u8::from(t.is_user);
                entry.is_native = u8::from(t.native.is_some());
                entry.cpu_id = t.last_cpu as u8;
                entry.cgroup_id = t.cgroup_id;
                entry.cpu_ticks = t.cpu_ticks;

                let mut pages = if t.stack_pages > 0 {
                    t.stack_pages as u64
                } else if !t.is_user {
                    task::TASK_STACK_PAGES as u64
                } else {
                    0
                };
                for vma in t.vmas.iter() {
                    if vma.in_use && vma.end > vma.start {
                        pages = pages.saturating_add((vma.end - vma.start) / 4096);
                    }
                }
                for &(_, len) in t.native_heap.iter() {
                    pages = pages.saturating_add((len + 4095) / 4096);
                }
                entry.mem_kib = (pages * 4).min(u32::MAX as u64) as u32;

                let raw_name = if let Some(ref nat) = t.native {
                    nat.app_id.as_str().as_bytes()
                } else {
                    let nlen = t.name.iter().position(|&b| b == 0).unwrap_or(t.name.len());
                    &t.name[..nlen]
                };
                let nlen = raw_name.len().min(32);
                entry.name_len = nlen as u8;
                entry.name[..nlen].copy_from_slice(&raw_name[..nlen]);

                snap.tasks[count] = entry;
                count += 1;
            }
        }
        snap.task_count = count as u16;
    }

    let bytes = unsafe {
        core::slice::from_raw_parts((&snap as *const MonitorSnapshot) as *const u8, needed)
    };
    uaccess::copy_to_user(bytes, destination)?;
    Ok(needed as i64)
}

fn task_control(owner: u32, op: u64, target: u64) -> Result<i64, i64> {
    let target_id = u32::try_from(target).map_err(|_| -posix::EINVAL)?;
    // User separation: ops 1-3 (kill/suspend/resume) may only act on tasks
    // owned by the caller's user (op 4 is the global scheduler policy and
    // remains gated by the purple.monitor app identity at dispatch).
    if op <= 3 {
        // Fail closed: an unknown caller task is never treated as root.
        let caller_uid = match task::task_uid_by_id(owner) {
            Some(u) => u,
            None => return Err(-posix::ESRCH),
        };
        if caller_uid != 0 {
            match task::task_uid_by_id(target_id) {
                Some(tuid) if tuid == caller_uid => {}
                Some(_) => {
                    crate::crypto::audit::record(
                        crate::crypto::audit::AuditKind::UserSepDenied,
                        owner,
                        op,
                        "task_control cross-user denied",
                    );
                    return Err(-posix::EPERM);
                }
                None => return Err(-posix::ESRCH),
            }
        }
    }
    match op {
        1 => {
            if target_id == owner {
                return Err(-posix::EPERM);
            }
            task::kill_native(target_id)
                .map(|()| 0)
                .map_err(|_| -posix::ESRCH)
        }
        2 => {
            if target_id == owner || target_id <= 1 {
                return Err(-posix::EPERM);
            }
            task::suspend_task(target_id)
                .map(|()| 0)
                .map_err(|_| -posix::ESRCH)
        }
        3 => task::resume_task(target_id)
            .map(|()| 0)
            .map_err(|_| -posix::ESRCH),
        4 => {
            let policy = crate::kernel::topology_sched::SchedPolicy::from_u8(target_id as u8);
            crate::kernel::topology_sched::set_policy(policy);
            Ok(0)
        }
        _ => Err(-posix::EINVAL),
    }
}

/// `0x1122`: System-wide Open/Save file picker path resolver (`mode`: 0=open, 1=save).
fn file_picker_resolve(mode: u64, ptr: u64, cap_or_len: u64) -> Result<i64, i64> {
    match mode {
        2 => {
            // Double-click handoff: store target path and queue launch of Purple Viewer
            if cap_or_len == 0 || cap_or_len > 256 {
                return Err(-posix::EINVAL);
            }
            let mut buf = alloc::vec![0u8; cap_or_len as usize];
            uaccess::copy_from_user(ptr, &mut buf)?;
            let path = core::str::from_utf8(&buf).map_err(|_| -posix::EINVAL)?;
            crate::kernel::desktop_services::set_viewer_open_path(path);
            let _ = launch("purple.viewer");
            Ok(0)
        }
        3 => {
            // Purple Viewer startup: retrieve pending double-clicked file path
            let pending = crate::kernel::desktop_services::take_viewer_open_path();
            let n = (cap_or_len as usize).min(pending.len());
            if n > 0 {
                uaccess::copy_to_user(&pending.as_bytes()[..n], ptr)?;
            }
            Ok(n as i64)
        }
        _ => {
            crate::fs::vfs::ensure_user_home_dirs("default");
            let default_path = b"/Users/default/Documents/untitled.txt";
            let cap = (cap_or_len as usize).min(default_path.len());
            if cap == 0 {
                return Err(-posix::EINVAL);
            }
            uaccess::copy_to_user(&default_path[..cap], ptr)?;
            Ok(cap as i64)
        }
    }
}

/// `0x1123`: Typed clipboard separating Text (0), File (1), Document (2), and Image (3).
/// `a` = `(kind_u8 << 32) | op` where `op`: 0=push, 1=get, 2=query_mask; `kind_u8 == 0xFF` means auto/latest.
fn clipboard_typed_op(a: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    use crate::kernel::desktop_services::{
        clipboard_get_typed, clipboard_kinds_mask, clipboard_push_typed, ClipboardKind,
    };
    let op = (a & 0xFFFF_FFFF) as u32;
    let kind_raw = ((a >> 32) & 0xFF) as u8;
    let kind = if kind_raw == 0xFF {
        None
    } else {
        Some(ClipboardKind::from_u8(kind_raw).ok_or(-posix::EINVAL)?)
    };
    match op {
        0 => {
            if len == 0 || len > 65536 {
                return Err(-posix::EINVAL);
            }
            let mut buf = alloc::vec![0u8; len as usize];
            uaccess::copy_from_user(ptr, &mut buf)?;
            let stored = clipboard_push_typed(kind, &buf);
            Ok(stored as i64)
        }
        1 => {
            let (actual_kind, data) = clipboard_get_typed(kind);
            let n = (len as usize).min(data.len());
            if n > 0 {
                uaccess::copy_to_user(&data[..n], ptr)?;
            }
            Ok((((actual_kind as u64) << 32) | (n as u64)) as i64)
        }
        2 => {
            let (mask, latest) = clipboard_kinds_mask();
            Ok((((latest as u64) << 8) | (mask as u64)) as i64)
        }
        _ => Err(-posix::EINVAL),
    }
}

/// Ring-3 audio PCM streaming syscall (`SYS_AUDIO_PCM = 0x1124`).
/// `op == 0`: start stream; `op == 1`: stop stream;
/// `op == 2`: submit PCM chunk `(ptr=b, len=c)`; `op == 3`: status bitfield.
fn audio_pcm_op(op: u64, ptr: u64, len: u64) -> i64 {
    match op {
        0 => {
            crate::drivers::audio::start_stream();
            crate::drivers::audio::is_available() as i64
        }
        1 => {
            crate::drivers::audio::stop_stream();
            0
        }
        2 => {
            let n = (len as usize).min(16384);
            if n == 0 || ptr == 0 {
                return 0;
            }
            if crate::kernel::uaccess::validate_user_range(ptr, n, false).is_err() {
                return -14;
            }
            let slice = unsafe { core::slice::from_raw_parts(ptr as *const u8, n) };
            crate::drivers::audio::submit_pcm(slice) as i64
        }
        3 => {
            let vol = crate::drivers::audio::get_volume() as i64;
            let avail = (crate::drivers::audio::is_available() as i64) << 8;
            let streaming = (crate::drivers::audio::is_streaming() as i64) << 16;
            vol | avail | streaming
        }
        _ => -22,
    }
}
