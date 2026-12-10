//! Persistent per-profile session-lock verifier. The PIN itself is never stored.
use crate::sync::Spinlock;

const MAGIC: &[u8; 8] = b"PLOCK001";
const ROUNDS: u32 = 100_000;
const CREDENTIAL_SIZE: usize = 60;
const INITIAL_PIN: &[u8] = b"1234";

struct LockState {
    digest: [u8; 32],
    salt: [u8; 16],
    pin_len: usize,
    input: [u8; 12],
    input_len: usize,
    locked: bool,
    failures: u8,
    blocked_until: u64,
    lock_tick: u64,
    error_tick: u64,
    unlock_tick: u64,
}

impl LockState {
    const EMPTY: Self = Self { digest: [0; 32], salt: [0; 16], pin_len: 0,
        input: [0; 12], input_len: 0, locked: false, failures: 0, blocked_until: 0,
        lock_tick: 0, error_tick: 0, unlock_tick: 0 };
}

#[derive(Copy, Clone, Debug)]
pub struct LockUiSnapshot {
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
        if crate::kernel::storage::is_read_write() {
            match configure(INITIAL_PIN) {
                Ok(()) => {
                    STATE.lock().locked = true;
                    crate::drivers::serial::println(
                        "Desktop login initialized with temporary PIN 1234; change it in Settings",
                    );
                }
                Err(error) => crate::security::aegis_detect::halt_boot(error),
            }
        } else {
            match init_session_only(INITIAL_PIN) {
                Ok(()) => {
                    crate::drivers::serial::println(
                        "Desktop login initialized with session-only temporary PIN 1234 (storage is read-only)",
                    );
                }
                Err(error) => crate::security::aegis_detect::halt_boot(error),
            }
        }
        return;
    }
    if length != CREDENTIAL_SIZE || &bytes[..8] != MAGIC
        || u16::from_le_bytes([bytes[8], bytes[9]]) != account.uid
        || !(4..=12).contains(&(bytes[10] as usize)) || bytes[11] != 1 {
        crate::security::aegis_detect::halt_boot(
            "desktop lock credential is invalid; refusing to reset its PIN",
        );
    }
    let mut state = STATE.lock();
    state.salt.copy_from_slice(&bytes[12..28]);
    state.digest.copy_from_slice(&bytes[28..]);
    state.pin_len = bytes[10] as usize;
    state.locked = true;
}

fn set_state(pin: &[u8], persist_to_disk: bool) -> Result<(), &'static str> {
    if !(4..=12).contains(&pin.len()) || !pin.iter().all(u8::is_ascii_digit) {
        return Err("PIN must contain 4 to 12 digits");
    }
    let account = crate::kernel::accounts::local();
    let mut salt = [0; 16];
    random_salt(&mut salt)?;
    let digest = derive(pin, &salt);
    if persist_to_disk {
        persist(account.uid, pin.len(), &salt, &digest)?;
    }
    let mut state = STATE.lock();
    state.digest = digest;
    state.salt = salt;
    state.pin_len = pin.len();
    state.input.fill(0);
    state.input_len = 0;
    state.failures = 0;
    state.blocked_until = 0;
    if !persist_to_disk {
        state.locked = true;
    }
    Ok(())
}

fn init_session_only(pin: &[u8]) -> Result<(), &'static str> {
    set_state(pin, false)
}

pub fn configure(pin: &[u8]) -> Result<(), &'static str> {
    set_state(pin, true)
}

pub fn lock() -> bool {
    let mut state = STATE.lock();
    if state.pin_len == 0 { return false; }
    state.input.fill(0);
    state.input_len = 0;
    state.locked = true;
    state.lock_tick = crate::drivers::pit::get_ticks();
    state.error_tick = 0;
    true
}
pub fn is_locked() -> bool { STATE.lock().locked }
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

pub fn key(byte: u8) -> bool {
    let mut state = STATE.lock();
    if !state.locked { return false; }
    match byte {
        b'0'..=b'9' if state.input_len < state.input.len() => {
            let i = state.input_len; state.input[i] = byte; state.input_len += 1;
        }
        8 | 127 => if state.input_len > 0 { state.input_len -= 1; let i = state.input_len; state.input[i] = 0; },
        b'\r' | b'\n' => {
            let now = crate::drivers::pit::get_ticks();
            if now < state.blocked_until { state.input.fill(0); state.input_len = 0; return false; }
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
            if !state.locked || state.salt != salt || state.digest != expected { return false; }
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
            state.error_tick = crate::drivers::pit::get_ticks();
            if state.failures >= 3 { let seconds = (1u64 << (state.failures - 3).min(4)).min(30); state.blocked_until = now.saturating_add(seconds * 100); }
        }
        _ => {}
    }
    false
}
