//! Shared bounded user preferences for the desktop and trusted GUI apps.
//!
//! The store is deliberately separate from signed system components. Values are
//! plain display preferences, never credentials or executable policy.

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const MAGIC: &[u8] = b"PURPLEPREFS1\n";
const MAX_ENTRIES: usize = 40;
const MAX_KEY: usize = 32;
const MAX_VALUE: usize = 64;
const FILE_CAPACITY: usize = 4096;

#[derive(Clone, Copy)]
struct Entry {
    key: [u8; MAX_KEY],
    key_len: usize,
    value: [u8; MAX_VALUE],
    value_len: usize,
}

impl Entry {
    const EMPTY: Self = Self {
        key: [0; MAX_KEY],
        key_len: 0,
        value: [0; MAX_VALUE],
        value_len: 0,
    };
}

#[derive(Clone, Copy)]
struct Store {
    entries: [Entry; MAX_ENTRIES],
    len: usize,
}

impl Store {
    const EMPTY: Self = Self {
        entries: [Entry::EMPTY; MAX_ENTRIES],
        len: 0,
    };

    fn find(&self, key: &[u8]) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| &entry.key[..entry.key_len] == key)
    }

    fn set(&mut self, key: &[u8], value: &[u8]) -> Result<(), &'static str> {
        let index = match self.find(key) {
            Some(index) => index,
            None if self.len < MAX_ENTRIES => {
                let index = self.len;
                self.len += 1;
                index
            }
            None => return Err("Preference store is full"),
        };
        let entry = &mut self.entries[index];
        entry.key.fill(0);
        entry.key[..key.len()].copy_from_slice(key);
        entry.key_len = key.len();
        entry.value.fill(0);
        entry.value[..value.len()].copy_from_slice(value);
        entry.value_len = value.len();
        Ok(())
    }

    fn encode(&self, output: &mut [u8; FILE_CAPACITY]) -> Result<usize, &'static str> {
        let mut cursor = 0;
        append(output, &mut cursor, MAGIC)?;
        for entry in &self.entries[..self.len] {
            append(output, &mut cursor, &entry.key[..entry.key_len])?;
            append(output, &mut cursor, b"=")?;
            append(output, &mut cursor, &entry.value[..entry.value_len])?;
            append(output, &mut cursor, b"\n")?;
        }
        Ok(cursor)
    }
}

static STORE: Spinlock<Store> = Spinlock::new(Store::EMPTY);
// A writer never waits here: Spinlock disables interrupts, which must not span
// synchronous storage I/O. A concurrent update stays in memory and reports
// session-only; a later update persists the complete current snapshot.
static PERSISTING: AtomicBool = AtomicBool::new(false);

struct PersistGuard;
impl Drop for PersistGuard {
    fn drop(&mut self) {
        PERSISTING.store(false, Ordering::Release);
    }
}
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 { GENERATION.load(Ordering::Acquire) }

fn preference_path(buffer: &mut [u8; 64]) -> &str {
    let account = crate::kernel::accounts::local();
    let mut home_buffer = [0; 28];
    let home = account.home(&mut home_buffer).as_bytes();
    const SUFFIX: &[u8] = b"/desktop.prefs";
    let length = home.len() + SUFFIX.len();
    buffer[..home.len()].copy_from_slice(home);
    buffer[home.len()..length].copy_from_slice(SUFFIX);
    core::str::from_utf8(&buffer[..length]).unwrap_or("/Users/User/desktop.prefs")
}

fn append(output: &mut [u8], cursor: &mut usize, value: &[u8]) -> Result<(), &'static str> {
    let end = (*cursor)
        .checked_add(value.len())
        .ok_or("Preference data is too large")?;
    if end > output.len() {
        return Err("Preference data is too large");
    }
    output[*cursor..end].copy_from_slice(value);
    *cursor = end;
    Ok(())
}

fn valid_key(key: &[u8]) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY
        && key
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'.' | b'_' | b'-'))
}

fn valid_value(value: &[u8]) -> bool {
    value.len() <= MAX_VALUE
        && value
            .iter()
            .all(|byte| (b' '..=b'~').contains(byte) && *byte != b'=')
}

fn parse(bytes: &[u8]) -> Option<Store> {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    let text = core::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = text.lines();
    if lines.next()?.as_bytes() != &MAGIC[..MAGIC.len() - 1] {
        return None;
    }
    let mut store = Store::EMPTY;
    for line in lines {
        let (key, value) = line.split_once('=')?;
        if !valid_key(key.as_bytes()) || !valid_value(value.as_bytes()) {
            return None;
        }
        store.set(key.as_bytes(), value.as_bytes()).ok()?;
    }
    Some(store)
}

/// Load settings at boot. Missing or malformed settings use compiled defaults.
pub fn init() {
    *STORE.lock() = Store::EMPTY;
    let mut bytes = [0; FILE_CAPACITY];
    let mut path_buffer = [0; 64];
    let path = preference_path(&mut path_buffer);
    let Ok(length) = crate::fs::vfs::read(path, &mut bytes) else {
        return;
    };
    if let Some(store) = parse(&bytes[..length]) {
        *STORE.lock() = store;
    } else {
        crate::drivers::serial::println("Desktop preferences ignored (invalid format)");
    }
}

/// Copy a preference into a caller-owned buffer; returns `None` when absent.
pub fn get(key: &[u8], output: &mut [u8]) -> Result<Option<usize>, &'static str> {
    if !valid_key(key) {
        return Err("Invalid preference key");
    }
    let store = STORE.lock();
    let Some(index) = store.find(key) else {
        return Ok(None);
    };
    let entry = &store.entries[index];
    if output.len() < entry.value_len {
        return Err("Preference output buffer is too small");
    }
    output[..entry.value_len].copy_from_slice(&entry.value[..entry.value_len]);
    Ok(Some(entry.value_len))
}

/// Accent selected in Purple Settings, with a safe built-in default.
pub fn desktop_accent() -> u32 {
    const COLORS: [u32; 5] = [0xFF9333EA, 0xFF38BDF8, 0xFF34D399, 0xFFF472B6, 0xFFFB_BF24];
    let mut value = [0; MAX_VALUE];
    let Ok(Some(length)) = get(b"desktop.appearance", &mut value) else {
        return COLORS[0];
    };
    let mut field = 0;
    let mut number = 0usize;
    let mut found = false;
    for byte in value[..length]
        .iter()
        .copied()
        .chain(core::iter::once(b','))
    {
        if byte.is_ascii_digit() {
            number = number
                .saturating_mul(10)
                .saturating_add((byte - b'0') as usize);
        } else if byte == b',' {
            if field == 1 {
                found = true;
                break;
            }
            field += 1;
            number = 0;
        } else {
            return COLORS[0];
        }
    }
    if found {
        COLORS[number.min(COLORS.len() - 1)]
    } else {
        COLORS[0]
    }
}

pub fn desktop_glass_color() -> u32 {
    const COLORS: [u32; 4] = [0xF40D0D12, 0xDC190D2C, 0xDC09152A, 0xDC10091F];
    let mut value = [0; MAX_VALUE];
    let Ok(Some(length)) = get(b"desktop.appearance", &mut value) else {
        return COLORS[0];
    };
    let mut index = 0usize;
    let mut number = 0usize;
    for byte in value[..length]
        .iter()
        .copied()
        .chain(core::iter::once(b','))
    {
        if byte.is_ascii_digit() {
            number = number
                .saturating_mul(10)
                .saturating_add((byte - b'0') as usize);
        } else if byte == b',' {
            return COLORS[number.min(COLORS.len() - 1)];
        } else {
            return COLORS[0];
        }
        index += 1;
        if index > 10 {
            return COLORS[0];
        }
    }
    COLORS[0]
}

pub fn desktop_light_theme() -> bool {
    let mut value = [0; 1];
    matches!(get(b"desktop.visual", &mut value), Ok(Some(1))) && value[0] == b'1'
}

pub fn desktop_minimal_theme() -> bool {
    let mut value = [0; MAX_VALUE];
    let Ok(Some(length)) = get(b"desktop.appearance", &mut value) else {
        return true;
    };
    value[..length].split(|byte| *byte == b',').next() == Some(b"0")
}

pub fn desktop_widgets_enabled() -> bool {
    let mut value = [0; 1];
    match get(b"desktop.widgets", &mut value) {
        Ok(Some(1)) => value[0] != b'0',
        _ => true,
    }
}

/// Whether the native Glassy Engine (dock springs, chrome materials, drag physics)
/// is enabled. Defaults to `true` when unset.
pub fn glassy_enabled() -> bool {
    let mut value = [0; 1];
    match get(b"desktop.glassy", &mut value) {
        Ok(Some(1)) => value[0] != b'0',
        _ => true,
    }
}

/// Persist the Glassy Engine toggle (`desktop.glassy` = `"1"` or `"0"`).
pub fn set_glassy_enabled(enabled: bool) -> Result<bool, &'static str> {
    let value: &[u8] = if enabled { b"1" } else { b"0" };
    set(b"desktop.glassy", value)
}

/// Cursor preset: 0 white, 1 lavender, 2 high contrast, 3 large white, 4 large lavender.
pub fn desktop_cursor_style() -> u8 {
    let mut value = [0; 1];
    if matches!(get(b"desktop.cursor", &mut value), Ok(Some(1)))
        && (b'0'..=b'4').contains(&value[0])
    {
        value[0] - b'0'
    } else {
        0
    }
}

pub fn accessibility_flags() -> (bool, bool) {
    let mut value = [0; 8];
    let (reduce_motion, high_contrast) =
        if matches!(get(b"desktop.accessibility", &mut value), Ok(Some(3)))
            && value[1] == b','
        {
            (value[0] == b'1', value[2] == b'1')
        } else {
            (false, false)
        };
    (reduce_motion || power_profile() == 0, high_contrast)
}

/// 0=Saver, 1=Balanced, 2=Performance. Unknown values fall back to Balanced.
pub fn power_profile() -> u8 {
    let mut value = [0; 1];
    if matches!(get(b"desktop.power.profile", &mut value), Ok(Some(1)))
        && (b'0'..=b'2').contains(&value[0])
    {
        value[0] - b'0'
    } else {
        1
    }
}

/// Update a preference in memory and persist it when the system volume is writable.
/// Returns `true` when the update reached disk, `false` when it is session-only.
/// Apply several key/value updates as one transaction and persist the result
/// once. Returns `Ok(true)` when the snapshot reached disk and `Ok(false)`
/// when it stayed session-only because another writer is persisting.
pub fn set_batch(entries: &[(&[u8], &[u8])]) -> Result<bool, &'static str> {
    for &(key, value) in entries {
        if !valid_key(key) || !valid_value(value) {
            return Err("Invalid preference key or value");
        }
    }
    {
        let mut store = STORE.lock();
        let mut next = *store;
        for &(key, value) in entries {
            next.set(key, value)?;
        }
        *store = next;
    }
    GENERATION.fetch_add(1, Ordering::Release);
    if PERSISTING
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Ok(false);
    }
    let _persist = PersistGuard;
    let snapshot = *STORE.lock();
    let mut encoded = [0; FILE_CAPACITY];
    snapshot.encode(&mut encoded)?;
    let mut path_buffer = [0; 64];
    let path = preference_path(&mut path_buffer);
    let written = matches!(
        crate::fs::vfs::write(path, &encoded),
        Ok(length) if length == encoded.len()
    ) && crate::kernel::storage::sync().is_ok();
    Ok(written)
}

pub fn set(key: &[u8], value: &[u8]) -> Result<bool, &'static str> {
    set_batch(&[(key, value)])
}

/// Local timezone offset from UTC in minutes (e.g. +330 for IST UTC+5:30).
/// Configurable via preference key `time.tz_offset_min`.
pub fn timezone_offset_minutes() -> i32 {
    let mut value = [0u8; 8];
    if let Ok(Some(len)) = get(b"time.tz_offset_min", &mut value) {
        if let Ok(text) = core::str::from_utf8(&value[..len]) {
            if let Ok(mins) = text.trim().parse::<i32>() {
                return mins.clamp(-720, 840);
            }
        }
    }
    330 // Default: IST (UTC+5:30)
}

/// Whether the desktop clock displays 12-hour time with AM/PM.
/// Configurable via preference key `time.clock_12h` (defaults to true).
pub fn clock_12h_enabled() -> bool {
    let mut value = [0u8; 1];
    match get(b"time.clock_12h", &mut value) {
        Ok(Some(1)) => value[0] != b'0',
        _ => true,
    }
}
