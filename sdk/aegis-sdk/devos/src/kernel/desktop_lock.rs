//! Persistent per-profile session-lock verifier. The PIN or password itself is never stored.
use crate::sync::Spinlock;

const MAGIC: &[u8; 8] = b"PLOCK001";
const ROUNDS: u32 = if cfg!(feature = "dev-os") { 100 } else { 100_000 };
const CREDENTIAL_SIZE: usize = 60;
pub const MAX_PIN_LEN: usize = 12;
pub const MAX_PASSWORD_LEN: usize = 32;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SecretKind {
    Pin = 1,
    Password = 2,
}

impl SecretKind {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Pin),
            2 => Some(Self::Password),
            _ => None,
        }
    }

    pub fn max_len(self) -> usize {
        match self {
            Self::Pin => MAX_PIN_LEN,
            Self::Password => MAX_PASSWORD_LEN,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuthMode {
    ChooseType,
    EnrollingNew,
    EnrollingConfirm,
    GlassySetup,
    Enrolled,
    StorageRecovery,
}

struct LockState {
    mode: AuthMode,
    secret_kind: SecretKind,
    digest: [u8; 32],
    salt: [u8; 16],
    pin_len: usize,
    input: [u8; MAX_PASSWORD_LEN],
    input_len: usize,
    enroll_pin: [u8; MAX_PASSWORD_LEN],
    enroll_len: usize,
    locked: bool,
    failures: u8,
    blocked_until: u64,
    lock_tick: u64,
    error_tick: u64,
    unlock_tick: u64,
}

impl LockState {
    const EMPTY: Self = Self {
        mode: AuthMode::StorageRecovery,
        secret_kind: SecretKind::Pin,
        digest: [0; 32],
        salt: [0; 16],
        pin_len: 0,
        input: [0; MAX_PASSWORD_LEN],
        input_len: 0,
        enroll_pin: [0; MAX_PASSWORD_LEN],
        enroll_len: 0,
        locked: true,
        failures: 0,
        blocked_until: 0,
        lock_tick: 0,
        error_tick: 0,
        unlock_tick: 0,
    };
}

#[derive(Copy, Clone, Debug)]
pub struct LockUiSnapshot {
    pub mode: AuthMode,
    pub secret_kind: SecretKind,
    pub locked: bool,
    pub input_len: usize,
    pub failures: u8,
    pub blocked_secs: u64,
    pub lock_tick: u64,
    pub error_tick: u64,
    pub unlock_tick: u64,
}

static STATE: Spinlock<LockState> = Spinlock::new(LockState::EMPTY);

fn is_valid_secret(secret: &[u8], kind: SecretKind) -> bool {
    let max = kind.max_len();
    if !(4..=max).contains(&secret.len()) {
        return false;
    }
    match kind {
        SecretKind::Pin => secret.iter().all(u8::is_ascii_digit),
        SecretKind::Password => secret.iter().all(|&b| (0x20..=0x7E).contains(&b)),
    }
}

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

fn derive(secret: &[u8], salt: &[u8; 16]) -> [u8; 32] {
    let mut block = [0u8; 20];
    block[..16].copy_from_slice(salt);
    block[19] = 1;
    let mut u = crate::crypto::sha256::hmac(secret, &block);
    let mut result = u;
    for _ in 1..ROUNDS {
        u = crate::crypto::sha256::hmac(secret, &u);
        for (dst, byte) in result.iter_mut().zip(u) { *dst ^= byte; }
    }
    result
}

fn persist(
    uid: u16,
    secret_len: usize,
    kind: SecretKind,
    salt: &[u8; 16],
    digest: &[u8; 32],
) -> Result<(), &'static str> {
    let mut bytes = [0u8; CREDENTIAL_SIZE];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..10].copy_from_slice(&uid.to_le_bytes());
    bytes[10] = secret_len as u8;
    bytes[11] = kind as u8;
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
) -> Result<(usize, SecretKind, [u8; 16], [u8; 32]), &'static str> {
    if bytes.len() != CREDENTIAL_SIZE
        || &bytes[..8] != MAGIC
        || u16::from_le_bytes([bytes[8], bytes[9]]) != expected_uid
    {
        return Err("desktop lock credential is invalid; refusing to reset its credential");
    }
    let Some(kind) = SecretKind::from_byte(bytes[11]) else {
        return Err("desktop lock credential is invalid; refusing to reset its credential");
    };
    let len = bytes[10] as usize;
    if !(4..=kind.max_len()).contains(&len) {
        return Err("desktop lock credential is invalid; refusing to reset its credential");
    }
    let mut salt = [0u8; 16];
    let mut digest = [0u8; 32];
    salt.copy_from_slice(&bytes[12..28]);
    digest.copy_from_slice(&bytes[28..60]);
    Ok((len, kind, salt, digest))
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
            state.mode = AuthMode::ChooseType;
            state.secret_kind = SecretKind::Pin;
            crate::drivers::serial::println(
                "Desktop login requires first-run setup: choose PIN (1) or Text password (2)",
            );
        } else {
            state.mode = AuthMode::StorageRecovery;
            crate::drivers::serial::println(
                "Desktop login requires writable storage for first-run credential enrollment",
            );
        }
        return;
    }
    let (pin_len, kind, salt, digest) = match validate_credential_record(&bytes[..length], account.uid) {
        Ok(parsed) => parsed,
        Err(msg) => crate::security::aegis_detect::halt_boot(msg),
    };
    let mut state = STATE.lock();
    state.mode = AuthMode::Enrolled;
    state.secret_kind = kind;
    state.salt = salt;
    state.digest = digest;
    state.pin_len = pin_len;
    state.locked = true;
    state.lock_tick = crate::drivers::pit::get_ticks();
}

pub fn configure_with_kind(secret: &[u8], kind: SecretKind) -> Result<(), &'static str> {
    if !is_valid_secret(secret, kind) {
        return Err(match kind {
            SecretKind::Pin => "PIN must contain 4 to 12 digits",
            SecretKind::Password => "Password must contain 4 to 32 printable ASCII characters",
        });
    }
    let account = crate::kernel::accounts::local();
    let mut salt = [0; 16];
    random_salt(&mut salt)?;
    let digest = derive(secret, &salt);
    persist(account.uid, secret.len(), kind, &salt, &digest)?;
    let mut state = STATE.lock();
    state.mode = AuthMode::Enrolled;
    state.secret_kind = kind;
    state.digest = digest;
    state.salt = salt;
    state.pin_len = secret.len();
    state.input.fill(0);
    state.input_len = 0;
    state.enroll_pin.fill(0);
    state.enroll_len = 0;
    state.failures = 0;
    state.blocked_until = 0;
    Ok(())
}

pub fn configure(pin: &[u8]) -> Result<(), &'static str> {
    configure_with_kind(pin, SecretKind::Pin)
}

pub fn choose_secret_kind(kind: SecretKind) -> bool {
    let mut state = STATE.lock();
    if !state.locked || state.mode != AuthMode::ChooseType {
        return false;
    }
    state.secret_kind = kind;
    state.input.fill(0);
    state.input_len = 0;
    state.enroll_pin.fill(0);
    state.enroll_len = 0;
    state.error_tick = 0;
    state.mode = AuthMode::EnrollingNew;
    crate::drivers::serial::println(match kind {
        SecretKind::Pin => "First-run setup: selected numeric PIN (4-12 digits)",
        SecretKind::Password => "First-run setup: selected text password (4-32 characters)",
    });
    true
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

/// Result of verifying a desktop credential without changing lock state.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PinCheck {
    Valid,
    Incorrect,
    LockedOut,
    NotEnrolled,
}

/// Returns whether the active profile has an enrolled desktop PIN or password.
pub fn has_enrolled_pin() -> bool {
    let state = STATE.lock();
    state.mode == AuthMode::Enrolled && state.pin_len > 0
}

/// Verify a PIN or text password against the active profile's enrolled credential
/// without changing lock state, distinguishing not-enrolled and lockout
/// states from a wrong credential. Shares the unlock lockout policy (3 failures → backoff).
pub fn verify_pin_status(pin: &[u8]) -> PinCheck {
    let (salt, expected, expected_len, kind) = {
        let state = STATE.lock();
        if state.mode != AuthMode::Enrolled || state.pin_len == 0 {
            return PinCheck::NotEnrolled;
        }
        let now = crate::drivers::pit::get_ticks();
        if now < state.blocked_until {
            return PinCheck::LockedOut;
        }
        (state.salt, state.digest, state.pin_len, state.secret_kind)
    };
    if pin.is_empty() || pin.len() > kind.max_len() {
        return PinCheck::Incorrect;
    }
    let digest = derive(pin, &salt);
    let mut difference = 0u8;
    for (l, r) in digest.iter().zip(expected.iter()) {
        difference |= l ^ r;
    }
    let valid = pin.len() == expected_len && difference == 0;
    let mut state = STATE.lock();
    // Re-check identity of the credential hasn't changed mid-derive.
    if state.mode != AuthMode::Enrolled || state.salt != salt || state.digest != expected {
        return PinCheck::NotEnrolled;
    }
    if valid {
        state.failures = 0;
        state.blocked_until = 0;
        PinCheck::Valid
    } else {
        state.failures = state.failures.saturating_add(1);
        if state.failures >= 3 {
            let seconds = (1u64 << (state.failures - 3).min(4)).min(30);
            state.blocked_until =
                crate::drivers::pit::get_ticks().saturating_add(seconds * 100);
        }
        PinCheck::Incorrect
    }
}

/// Verify a PIN or password against the active profile's enrolled credential
/// without changing lock state.
#[allow(dead_code)]
pub fn verify_pin(pin: &[u8]) -> bool {
    matches!(verify_pin_status(pin), PinCheck::Valid)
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
        secret_kind: state.secret_kind,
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
    if state.mode == AuthMode::ChooseType {
        drop(state);
        return match byte {
            b'1' | b'p' | b'P' | b'\r' | b'\n' => choose_secret_kind(SecretKind::Pin),
            b'2' | b't' | b'T' => choose_secret_kind(SecretKind::Password),
            _ => false,
        };
    }
    if state.mode == AuthMode::GlassySetup {
        drop(state);
        return match byte {
            b'1' | b'y' | b'Y' | b'\r' | b'\n' => choose_glassy(true),
            b'0' | b'2' | b'n' | b'N' | 27 => choose_glassy(false),
            _ => false,
        };
    }
    let active_kind = state.secret_kind;
    let max_len = active_kind.max_len();
    let accepts_char = match active_kind {
        SecretKind::Pin => byte.is_ascii_digit(),
        SecretKind::Password => (0x20..=0x7E).contains(&byte),
    };
    match byte {
        _ if accepts_char && state.input_len < max_len => {
            let i = state.input_len;
            state.input[i] = byte;
            state.input_len += 1;
        }
        8 | 127 => {
            if state.input_len > 0 {
                state.input_len -= 1;
                let i = state.input_len;
                state.input[i] = 0;
            }
        }
        27 if state.mode == AuthMode::EnrollingConfirm => {
            state.input.fill(0);
            state.input_len = 0;
            state.enroll_pin.fill(0);
            state.enroll_len = 0;
            state.mode = AuthMode::EnrollingNew;
        }
        27 if state.mode == AuthMode::EnrollingNew => {
            state.input.fill(0);
            state.input_len = 0;
            state.enroll_pin.fill(0);
            state.enroll_len = 0;
            state.error_tick = 0;
            state.mode = AuthMode::ChooseType;
        }
        b'\r' | b'\n' => {
            let now = crate::drivers::pit::get_ticks();
            if now < state.blocked_until {
                state.input.fill(0);
                state.input_len = 0;
                return false;
            }
            match state.mode {
                AuthMode::EnrollingNew => {
                    let len = state.input_len;
                    if !is_valid_secret(&state.input[..len], active_kind) {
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
                    let mut candidate = [0u8; MAX_PASSWORD_LEN];
                    candidate[..len].copy_from_slice(&state.input[..len]);
                    let mut diff = if len == expected_len { 0u8 } else { 1u8 };
                    for i in 0..MAX_PASSWORD_LEN {
                        diff |= candidate[i] ^ state.enroll_pin[i];
                    }
                    state.input.fill(0);
                    state.input_len = 0;
                    state.enroll_pin.fill(0);
                    state.enroll_len = 0;
                    if diff != 0 || !is_valid_secret(&candidate[..len], active_kind) {
                        candidate.fill(0);
                        state.mode = AuthMode::EnrollingNew;
                        state.failures = state.failures.saturating_add(1);
                        state.error_tick = now.max(1);
                        return false;
                    }
                    drop(state);
                    let saved = configure_with_kind(&candidate[..len], active_kind);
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
                AuthMode::StorageRecovery | AuthMode::ChooseType | AuthMode::GlassySetup => {
                    return false;
                }
                AuthMode::Enrolled => {
                    let mut candidate = [0u8; MAX_PASSWORD_LEN];
                    let input_len = state.input_len;
                    candidate[..input_len].copy_from_slice(&state.input[..input_len]);
                    let salt = state.salt;
                    let expected = state.digest;
                    let expected_len = state.pin_len;
                    state.input.fill(0);
                    state.input_len = 0;
                    drop(state);
                    let digest = derive(&candidate[..input_len], &salt);
                    candidate.fill(0);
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
            secret_kind: s.secret_kind,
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
    bad_cred[10] = 2; // invalid short len
    bad_cred[11] = 1;
    if validate_credential_record(&bad_cred, 0).is_ok() { ok = false; }
    bad_cred[10] = 6;
    if validate_credential_record(&bad_cred, 1).is_ok() { ok = false; } // wrong uid
    bad_cred[11] = 9; // unknown secret kind
    if validate_credential_record(&bad_cred, 0).is_ok() { ok = false; }
    bad_cred[11] = 2; // password kind allows up to 32
    bad_cred[10] = 20;
    if validate_credential_record(&bad_cred, 0).is_err() { ok = false; }
    bad_cred[10] = 33; // > 32 rejected
    if validate_credential_record(&bad_cred, 0).is_ok() { ok = false; }
    if validate_credential_record(&bad_cred[..10], 0).is_err() { /* expected */ } else { ok = false; }

    // 2. Read-only storage recovery state blocks all input & lock bypasses.
    *STATE.lock() = LockState::EMPTY;
    if lock() { ok = false; }
    for &b in b"1234\r" {
        if key(b) { ok = false; }
    }
    if !is_locked() { ok = false; }

    // 3. ChooseType -> PIN enrollment: short PIN rejected, mismatch resets, Esc returns.
    {
        let mut s = STATE.lock();
        *s = LockState::EMPTY;
        s.mode = AuthMode::ChooseType;
        s.locked = true;
    }
    let _ = key(b'1');
    if ui_snapshot().mode != AuthMode::EnrollingNew || ui_snapshot().secret_kind != SecretKind::Pin {
        ok = false;
    }
    for &b in b"12\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingNew { ok = false; }
    for &b in b"5678\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingConfirm { ok = false; }
    for &b in b"9999\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingNew || !is_locked() { ok = false; }
    // Esc from EnrollingNew goes back to ChooseType.
    let _ = key(27);
    if ui_snapshot().mode != AuthMode::ChooseType { ok = false; }

    // 4. ChooseType -> Text password enrollment accepts letters & symbols.
    let _ = key(b'2');
    if ui_snapshot().mode != AuthMode::EnrollingNew
        || ui_snapshot().secret_kind != SecretKind::Password
    {
        ok = false;
    }
    for &b in b"Ab1!\r" {
        if key(b) { ok = false; }
    }
    if ui_snapshot().mode != AuthMode::EnrollingConfirm { ok = false; }

    // 5. Enrolled state: default "1234" rejected, rate-limiting kicks in after 3 failures.
    let salt = [0xA5u8; 16];
    let digest = derive(b"7391", &salt);
    {
        let mut s = STATE.lock();
        *s = LockState::EMPTY;
        s.mode = AuthMode::Enrolled;
        s.secret_kind = SecretKind::Pin;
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
    for &b in b"7391\r" {
        if key(b) { ok = false; }
    }
    if !is_locked() { ok = false; }

    STATE.lock().blocked_until = 0;
    for &b in b"7391\r" {
        let _ = key(b);
    }
    if is_locked() { ok = false; }
    if !lock() || !is_locked() { ok = false; }

    *STATE.lock() = saved;
    ok
}
