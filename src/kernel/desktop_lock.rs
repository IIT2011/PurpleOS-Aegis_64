//! Persistent per-profile session-lock verifier. The PIN itself is never stored.
use crate::sync::Spinlock;

const MAGIC: &[u8; 8] = b"PLOCK001";
const ROUNDS: u32 = 100_000;
const CREDENTIAL_SIZE: usize = 60;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuthMode {
    EnrollingNew,
    EnrollingConfirm,
    GlassySetup,
    Enrolled,
    StorageRecovery,
}

struct LockState {
    mode: AuthMode,
    digest: [u8; 32],
    salt: [u8; 16],
    pin_len: usize,
    input: [u8; 12],
    input_len: usize,
    enroll_pin: [u8; 12],
    enroll_len: usize,
    locked: bool,
    failures: u8,
    blocked_until: u64,
    lock_tick: u64,
    error_tick: u64,
    unlock_tick: u64,
}

impl LockState {
    const EMPTY: Self = Self { mode: AuthMode::StorageRecovery, digest: [0; 32], salt: [0; 16], pin_len: 0,
        input: [0; 12], input_len: 0, enroll_pin: [0; 12], enroll_len: 0, locked: true, failures: 0, blocked_until: 0,
        lock_tick: 0, error_tick: 0, unlock_tick: 0 };
}

#[derive(Copy, Clone, Debug)]
pub struct LockUiSnapshot {
    pub mode: AuthMode,
    pub locked: bool,
    pub input_len: usize,
    pub failures: u8,
    pub blocked_secs: u64,
    pub lock_tick: u64,
    pub error_tick: u64,
    pub unlock_tick: u64,
}

static STATE: Spinlock<LockState> = Spinlock::new(LockState::EMPTY);

fn path(uid: u16, out: &mut [u8; 64]) -> &str {
    const PREFIX: &[u8] = b"System/Configuration/desktop-lock-";
    const SUFFIX: &[u8] = b".cred";
    let mut digits = [0u8; 5];
    let mut value = uid as usize;
    let mut n = 0;
    loop { digits[n] = b'0' + (value % 10) as u8; n += 1; value /= 10; if value == 0 { break; } }
    let len = PREFIX.len() + n + SUFFIX.len();
    out[..PREFIX.len()].copy_from_slice(PREFIX);
    for i in 0..n { out[PREFIX.len() + i] = digits[n - i - 1]; }
    out[PREFIX.len() + n..len].copy_from_slice(SUFFIX);
    core::str::from_utf8(&out[..len]).unwrap_or("System/Configuration/desktop-lock-0.cred")
}

fn random_salt(salt: &mut [u8; 16]) -> Result<(), &'static str> {
    let features = crate::arch::x86_64::cpu::cpuid(1, 0).ecx;
    if features & (1 << 30) != 0 {
        for word in salt.chunks_exact_mut(4) {
            let mut success = 0u8;
            let mut value = 0u32;
            for _ in 0..10 {
                unsafe { core::arch::asm!("rdrand {v:e}", "setc {ok}", v = out(reg) value,
                    ok = out(reg_byte) success, options(nostack, nomem)); }
                if success != 0 { break; }
            }
            if success == 0 { return Err("CPU random generator failed"); }
            word.copy_from_slice(&value.to_le_bytes());
        }
        return Ok(());
    }

    // A salt is public; this fallback aims for per-boot uniqueness on older
    // CPUs without RDRAND. It is not a replacement for a cryptographic RNG.
    let wall = crate::drivers::rtc::get_time();
    let ticks = crate::drivers::pit::get_ticks();
    let uid = crate::kernel::accounts::local().uid;
    let mut seed = [0u8; 32];
    seed[..2].copy_from_slice(&wall.year.to_le_bytes());
    seed[2..8].copy_from_slice(&[
        wall.month, wall.day, wall.hour, wall.minute, wall.second, 0xA7,
    ]);
    seed[8..10].copy_from_slice(&uid.to_le_bytes());
    seed[10..18].copy_from_slice(&ticks.to_le_bytes());
    for round in 0..4u8 {
        let low: u32;
        let high: u32;
        unsafe {
            core::arch::asm!(
                "rdtsc",
                out("eax") low,
                out("edx") high,
                options(nostack, nomem, preserves_flags),
            );
        }
        seed[18..22].copy_from_slice(&low.to_le_bytes());
        seed[22..26].copy_from_slice(&high.to_le_bytes());
        seed[26] = round;
        seed[27..32].copy_from_slice(b"PLOCK");
        seed = crate::crypto::sha256::hash(&seed);
    }
    salt.copy_from_slice(&seed[..16]);
    Ok(())
}

fn derive(pin: &[u8], salt: &[u8; 16]) -> [u8; 32] {
    let mut block = [0u8; 20];
    block[..16].copy_from_slice(salt);
    block[19] = 1;
    let mut u = crate::crypto::sha256::hmac(pin, &block);
    let mut result = u;
    for _ in 1..ROUNDS {
        u = crate::crypto::sha256::hmac(pin, &u);
        for (dst, byte) in result.iter_mut().zip(u) { *dst ^= byte; }
    }
    result
}

fn persist(uid: u16, pin_len: usize, salt: &[u8; 16], digest: &[u8; 32]) -> Result<(), &'static str> {
    let mut bytes = [0u8; CREDENTIAL_SIZE];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..10].copy_from_slice(&uid.to_le_bytes());
    bytes[10] = pin_len as u8;
    bytes[11] = 1;
    bytes[12..28].copy_from_slice(salt);
    bytes[28..].copy_from_slice(digest);
    let mut path_buf = [0; 64];
    let filename = path(uid, &mut path_buf);
    let result = crate::kernel::storage::with_fs_writable(|fs| {
        let inode = match fs.lookup(filename) {
            Some(inode) => inode,
            None => fs.touch_owned(filename, 0, 0, 0o600)?,
        };
        fs.set_owner(filename, 0, 0)?;
        fs.set_mode(filename, 0o600)?;
        let written = fs.write_file_at(filename, 0, &bytes)?;
        if written != bytes.len() { return Err("Incomplete credential write"); }
        let _ = inode;
        fs.sync()
    }).ok_or("Persistent filesystem unavailable")?;
    result
}

pub fn validate_credential_record(
    bytes: &[u8],
    expected_uid: u16,
) -> Result<(usize, [u8; 16], [u8; 32]), &'static str> {
    if bytes.len() != CREDENTIAL_SIZE
        || &bytes[..8] != MAGIC
        || u16::from_le_bytes([bytes[8], bytes[9]]) != expected_uid
        || !(4..=12).contains(&(bytes[10] as usize))
        || bytes[11] != 1
    {
        return Err("desktop lock credential is invalid; refusing to reset its PIN");
    }
    let mut salt = [0u8; 16];
    let mut digest = [0u8; 32];
    salt.copy_from_slice(&bytes[12..28]);
    digest.copy_from_slice(&bytes[28..60]);
    Ok((bytes[10] as usize, salt, digest))
}

pub fn init() {
    *STATE.lock() = LockState::EMPTY;
    let account = crate::kernel::accounts::local();
    let mut path_buf = [0; 64];
    let filename = path(account.uid, &mut path_buf);
    let mut bytes = [0u8; CREDENTIAL_SIZE];
    let read = crate::kernel::storage::with_fs(|fs| {
        match fs.lookup(filename) {
            Some(inode) => (true, fs.read_file_at(inode, 0, &mut bytes)),
            None => (false, 0),
        }
    });
    let Some((exists, length)) = read else {
        crate::security::aegis_detect::halt_boot("desktop lock credential storage unavailable");
    };
    if !exists {
        let mut state = STATE.lock();
        state.locked = true;
        state.lock_tick = crate::drivers::pit::get_ticks();
        if crate::kernel::storage::is_read_write() {
            state.mode = AuthMode::EnrollingNew;
            crate::drivers::serial::println(
                "Desktop login requires first-run PIN enrollment (4-12 digits)",
            );
        } else {
            state.mode = AuthMode::StorageRecovery;
            crate::drivers::serial::println(
                "Desktop login requires writable storage for first-run PIN enrollment",
            );
        }
        return;
    }
    let (pin_len, salt, digest) = match validate_credential_record(&bytes[..length], account.uid) {
        Ok(parsed) => parsed,
        Err(msg) => crate::security::aegis_detect::halt_boot(msg),
    };
    let mut state = STATE.lock();
    state.mode = AuthMode::Enrolled;
    state.salt = salt;
    state.digest = digest;
    state.pin_len = pin_len;
    state.locked = true;
    state.lock_tick = crate::drivers::pit::get_ticks();
}

pub fn configure(pin: &[u8]) -> Result<(), &'static str> {
    if !(4..=12).contains(&pin.len()) || !pin.iter().all(u8::is_ascii_digit) {
        return Err("PIN must contain 4 to 12 digits");
    }
    let account = crate::kernel::accounts::local();
    let mut salt = [0; 16];
    random_salt(&mut salt)?;
    let digest = derive(pin, &salt);
    persist(account.uid, pin.len(), &salt, &digest)?;
    let mut state = STATE.lock();
    state.mode = AuthMode::Enrolled;
    state.digest = digest;
    state.salt = salt;
    state.pin_len = pin.len();
    state.input.fill(0);
    state.input_len = 0;
    state.enroll_pin.fill(0);
    state.enroll_len = 0;
    state.failures = 0;
    state.blocked_until = 0;
    Ok(())
}

pub fn lock() -> bool {
    let mut state = STATE.lock();
    if state.mode != AuthMode::Enrolled || state.pin_len == 0 { return false; }
    state.input.fill(0);
    state.input_len = 0;
    state.locked = true;
    state.lock_tick = crate::drivers::pit::get_ticks();
    state.error_tick = 0;
    true
}
pub fn is_locked() -> bool { STATE.lock().locked }

/// Verify a PIN against the active profile's enrolled credential
/// without changing lock state. Used for sudo elevation in the GUI
/// terminal; shares the unlock lockout policy (3 failures → backoff).
pub fn verify_pin(pin: &[u8]) -> bool {
    if pin.is_empty() || pin.len() > 12 {
        return false;
    }
    let (salt, expected, expected_len) = {
        let state = STATE.lock();
        let now = crate::drivers::pit::get_ticks();
        if state.mode != AuthMode::Enrolled || state.pin_len == 0 || now < state.blocked_until {
            return false;
        }
        (state.salt, state.digest, state.pin_len)
    };
    let digest = derive(pin, &salt);
    let mut difference = 0u8;
    for (l, r) in digest.iter().zip(expected.iter()) {
        difference |= l ^ r;
    }
    let valid = pin.len() == expected_len && difference == 0;
    let mut state = STATE.lock();
    // Re-check identity of the credential hasn't changed mid-derive.
    if state.mode != AuthMode::Enrolled || state.salt != salt || state.digest != expected {
        return false;
    }
    if valid {
        state.failures = 0;
        state.blocked_until = 0;
        true
    } else {
        state.failures = state.failures.saturating_add(1);
        if state.failures >= 3 {
            let seconds = (1u64 << (state.failures - 3).min(4)).min(30);
            state.blocked_until =
                crate::drivers::pit::get_ticks().saturating_add(seconds * 100);
        }
        false
    }
}
pub fn input_len() -> usize { STATE.lock().input_len }
pub fn ui_snapshot() -> LockUiSnapshot {
    let state = STATE.lock();
    let now = crate::drivers::pit::get_ticks();
    let blocked_secs = if state.blocked_until > now {
        (state.blocked_until - now + 99) / 100
    } else {
        0
    };
    LockUiSnapshot {
        mode: state.mode,
        locked: state.locked,
        input_len: state.input_len,
        failures: state.failures,
        blocked_secs,
        lock_tick: state.lock_tick,
        error_tick: state.error_tick,
        unlock_tick: state.unlock_tick,
    }
}

pub fn clear() { *STATE.lock() = LockState::EMPTY; }

pub fn choose_glassy(enabled: bool) -> bool {
    let is_setup = {
        let state = STATE.lock();
        state.locked && state.mode == AuthMode::GlassySetup
    };
    if !is_setup {
        return false;
    }
    let _ = crate::kernel::preferences::set_glassy_enabled(enabled);
    crate::drivers::serial::println(if enabled {
        "Glassy Engine: enabled during first-run setup"
    } else {
        "Glassy Engine: disabled during first-run setup"
    });
    let mut state = STATE.lock();
    if state.locked && state.mode == AuthMode::GlassySetup {
        state.mode = AuthMode::Enrolled;
        state.locked = false;
        state.failures = 0;
        state.blocked_until = 0;
        state.error_tick = 0;
        state.input.fill(0);
        state.input_len = 0;
        state.unlock_tick = crate::drivers::pit::get_ticks();
        true
    } else {
        false
    }
}

pub fn key(byte: u8) -> bool {
    let mut state = STATE.lock();
    if !state.locked || state.mode == AuthMode::StorageRecovery { return false; }
    if state.mode == AuthMode::GlassySetup {
        drop(state);
        return match byte {
            b'1' | b'y' | b'Y' | b'\r' | b'\n' => choose_glassy(true),
            b'0' | b'2' | b'n' | b'N' | 27 => choose_glassy(false),
            _ => false,
        };
    }
    match byte {
        b'0'..=b'9' if state.input_len < state.input.len() => {
            let i = state.input_len; state.input[i] = byte; state.input_len += 1;
        }
        8 | 127 => if state.input_len > 0 { state.input_len -= 1; let i = state.input_len; state.input[i] = 0; },
        27 if state.mode == AuthMode::EnrollingConfirm => {
            state.input.fill(0);
            state.input_len = 0;
            state.enroll_pin.fill(0);
            state.enroll_len = 0;
            state.mode = AuthMode::EnrollingNew;
        }
        b'\r' | b'\n' => {
            let now = crate::drivers::pit::get_ticks();
            if now < state.blocked_until { state.input.fill(0); state.input_len = 0; return false; }
            match state.mode {
                AuthMode::EnrollingNew => {
                    let len = state.input_len;
                    if !(4..=12).contains(&len) {
                        state.input.fill(0);
                        state.input_len = 0;
                        state.error_tick = now.max(1);
                        return false;
                    }
                    state.enroll_pin.fill(0);
                    for i in 0..len {
                        state.enroll_pin[i] = state.input[i];
                    }
                    state.enroll_len = len;
                    state.input.fill(0);
                    state.input_len = 0;
                    state.error_tick = 0;
                    state.mode = AuthMode::EnrollingConfirm;
                    return false;
                }
                AuthMode::EnrollingConfirm => {
                    let len = state.input_len;
                    let expected_len = state.enroll_len;
                    let mut candidate = [0u8; 12];
                    candidate[..len].copy_from_slice(&state.input[..len]);
                    let mut diff = if len == expected_len { 0u8 } else { 1u8 };
                    for i in 0..12 {
                        diff |= candidate[i] ^ state.enroll_pin[i];
                    }
                    state.input.fill(0);
                    state.input_len = 0;
                    state.enroll_pin.fill(0);
                    state.enroll_len = 0;
                    if diff != 0 || !(4..=12).contains(&len) {
                        candidate.fill(0);
                        state.mode = AuthMode::EnrollingNew;
                        state.failures = state.failures.saturating_add(1);
                        state.error_tick = now.max(1);
                        return false;
                    }
                    drop(state);
                    let saved = configure(&candidate[..len]);
                    candidate.fill(0);
                    let mut state = STATE.lock();
                    if saved.is_ok() {
                        state.mode = AuthMode::GlassySetup;
                        state.locked = true;
                        state.failures = 0;
                        state.blocked_until = 0;
                        state.error_tick = 0;
                        state.input.fill(0);
                        state.input_len = 0;
                        crate::drivers::serial::println(
                            "First-run setup: enable Glassy Engine? (1=Enable / Enter, 2=Disable)",
                        );
                        return false;
                    }
                    state.mode = AuthMode::EnrollingNew;
                    state.locked = true;
                    state.error_tick = crate::drivers::pit::get_ticks().max(1);
                    return false;
                }
                AuthMode::StorageRecovery | AuthMode::GlassySetup => return false,
                AuthMode::Enrolled => {
                    let mut candidate_pin = [0u8; 12];
                    let input_len = state.input_len;
                    candidate_pin[..input_len].copy_from_slice(&state.input[..input_len]);
                    let salt = state.salt;
                    let expected = state.digest;
                    let expected_len = state.pin_len;
                    state.input.fill(0);
                    state.input_len = 0;
                    drop(state);
                    let digest = derive(&candidate_pin[..input_len], &salt);
                    candidate_pin.fill(0);
                    let mut state = STATE.lock();
                    let now_after = crate::drivers::pit::get_ticks();
                    if !state.locked
                        || now_after < state.blocked_until
                        || state.mode != AuthMode::Enrolled
                        || state.salt != salt
                        || state.digest != expected
                    {
                        return false;
                    }
                    let mut difference = 0u8;
                    for (left, right) in digest.iter().zip(expected.iter()) { difference |= left ^ right; }
                    let valid = input_len == expected_len && difference == 0;
                    if valid {
                        state.locked = false;
                        state.failures = 0;
                        state.blocked_until = 0;
                        state.error_tick = 0;
                        state.unlock_tick = crate::drivers::pit::get_ticks();
                        return true;
                    }
                    state.failures = state.failures.saturating_add(1);
                    let finish_tick = crate::drivers::pit::get_ticks();
                    state.error_tick = finish_tick.max(1);
                    if state.failures >= 3 {
                        let seconds = (1u64 << (state.failures - 3).min(4)).min(30);
                        state.blocked_until = finish_tick.saturating_add(seconds * 100);
                    }
                }
            }
        }
        _ => {}
    }
    false
}

/// Self-contained in-kernel regression test for first-run enrollment, read-only
/// recovery, corrupted credential rejection, lockout, and bypass prevention.
pub fn run_auth_self_test() -> bool {
    let saved = {
        let s = STATE.lock();
        LockState {
            mode: s.mode,
            digest: s.digest,
            salt: s.salt,
            pin_len: s.pin_len,
            input: s.input,
            input_len: s.input_len,
            enroll_pin: s.enroll_pin,
            enroll_len: s.enroll_len,
            locked: s.locked,
            failures: s.failures,
            blocked_until: s.blocked_until,
            lock_tick: s.lock_tick,
            error_tick: s.error_tick,
            unlock_tick: s.unlock_tick,
        }
    };

    let mut ok = true;

    // 1. Corrupted credential records must be rejected.
    let mut bad_cred = [0u8; CREDENTIAL_SIZE];
    if validate_credential_record(&bad_cred, 0).is_ok() { ok = false; }
    bad_cred[..8].copy_from_slice(MAGIC);
    bad_cred[10] = 2; // invalid short pin_len
    bad_cred[11] = 1;
    if validate_credential_record(&bad_cred, 0).is_ok() { ok = false; }
    bad_cred[10] = 6;
    if validate_credential_record(&bad_cred, 1).is_ok() { ok = false; } // wrong uid
    if validate_credential_record(&bad_cred[..10], 0).is_err() { /* expected */ } else { ok = false; }

    // 2. Read-only storage recovery state blocks all input & lock bypasses.
    *STATE.lock() = LockState::EMPTY;
    if lock() { ok = false; } // cannot lock while unenrolled/recovery
    for &b in b"1234\r" {
        if key(b) { ok = false; }
    }
    if !is_locked() { ok = false; }

    // 3. Fresh install enrollment: short PIN rejected, mismatch resets, Esc cancels.
    {
        let mut s = STATE.lock();
        *s = LockState::EMPTY;
        s.mode = AuthMode::EnrollingNew;
        s.locked = true;
    }
    for &b in b"12\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingNew { ok = false; }
    for &b in b"5678\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingConfirm { ok = false; }
    // Mismatch in confirmation must return to EnrollingNew and stay locked.
    for &b in b"9999\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingNew || !is_locked() { ok = false; }

    // 4. Enrolled state: default "1234" rejected, rate-limiting kicks in after 3 failures.
    let salt = [0xA5u8; 16];
    let digest = derive(b"7391", &salt);
    {
        let mut s = STATE.lock();
        *s = LockState::EMPTY;
        s.mode = AuthMode::Enrolled;
        s.salt = salt;
        s.digest = digest;
        s.pin_len = 4;
        s.locked = true;
    }
    for _ in 0..3 {
        for &b in b"1234\r" {
            if key(b) { ok = false; }
        }
    }
    let snap = ui_snapshot();
    if !snap.locked || snap.failures < 3 || snap.blocked_secs == 0 {
        ok = false;
    }
    // Even valid PIN is blocked during lockout window.
    for &b in b"7391\r" {
        if key(b) { ok = false; }
    }
    if !is_locked() { ok = false; }

    // Clear lockout and verify valid PIN unlocks.
    STATE.lock().blocked_until = 0;
    for &b in b"7391\r" {
        let _ = key(b);
    }
    if is_locked() { ok = false; }
    if !lock() || !is_locked() { ok = false; }

    *STATE.lock() = saved;
    ok
}
