//! Boot-scoped local account assigned to newly started user tasks.

use crate::sync::Spinlock;

const PROFILE: &str = "/System/Configuration/account.conf";
const DOMAIN: &[u8] = b"PurpleOS/LOCAL-ACCOUNT/v1\0";
const HOME_PREFIX: &str = "/Users/";
const MAX_ACCOUNTS: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct Account {
    pub uid: u16,
    pub gid: u16,
    name: [u8; 21],
    len: usize,
}

impl Account {
    const EMPTY: Self = Self {
        uid: 0,
        gid: 0,
        name: [0; 21],
        len: 0,
    };
}

#[derive(Clone, Copy)]
struct AccountSet {
    entries: [Account; MAX_ACCOUNTS],
    len: usize,
    active: usize,
}

static LOCAL: Spinlock<AccountSet> = Spinlock::new(AccountSet {
    entries: [Account {
    uid: 1000,
    gid: 1000,
    name: *b"User\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
    len: 4,
    }, Account::EMPTY, Account::EMPTY, Account::EMPTY],
    len: 1,
    active: 0,
});

impl Account {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.len]).unwrap_or("")
    }

    pub fn home<'a>(&self, buffer: &'a mut [u8; 28]) -> &'a str {
        let prefix = HOME_PREFIX.as_bytes();
        let length = prefix.len() + self.len;
        buffer[..prefix.len()].copy_from_slice(prefix);
        buffer[prefix.len()..length].copy_from_slice(&self.name[..self.len]);
        core::str::from_utf8(&buffer[..length]).unwrap_or("")
    }
}

pub(crate) fn local() -> Account {
    let set = LOCAL.lock();
    set.entries[set.active]
}

/// Looks up a registered profile by UID (registry bounded to MAX_ACCOUNTS).
#[allow(dead_code)]
pub(crate) fn account_by_uid(uid: u16) -> Option<Account> {
    let set = LOCAL.lock();
    set.entries[..set.len]
        .iter()
        .copied()
        .find(|entry| entry.uid == uid)
}

pub(crate) fn profile_count() -> usize {
    LOCAL.lock().len
}

pub(crate) fn active_profile() -> usize {
    LOCAL.lock().active
}

pub(crate) fn profile(index: usize) -> Option<Account> {
    let set = LOCAL.lock();
    (index < set.len).then_some(set.entries[index])
}

pub(crate) fn switch_profile(index: usize) -> bool {
    let mut set = LOCAL.lock();
    if index >= set.len { return false; }
    set.active = index;
    true
}

pub(crate) fn init() -> Result<(), &'static str> {
    let Ok(size) = crate::fs::vfs::file_size(PROFILE) else {
        return provision_profiles(); // Compatibility with images predating account profiles.
    };
    let mut bytes = [0; 128];
    if size == 0 || size >= bytes.len() || crate::fs::vfs::read(PROFILE, &mut bytes)? != size {
        return Err("invalid local account profile size");
    }
    let payload = &bytes[..size];
    if !crate::security::aegis_detect::verify_control_file(PROFILE, DOMAIN, payload) {
        return Err("invalid local account profile signature");
    }
    let text = core::str::from_utf8(payload).map_err(|_| "invalid local account encoding")?;
    let mut fields = text.split_ascii_whitespace();
    if fields.next() != Some("APACCOUNT1") {
        return Err("invalid local account profile version");
    }
    let mut entries = [Account::EMPTY; MAX_ACCOUNTS];
    let mut count = 0;
    while let Some(name) = fields.next() {
        let uid = fields.next().and_then(|value| value.parse::<u16>().ok());
        let gid = fields.next().and_then(|value| value.parse::<u16>().ok());
        let (Some(uid @ 1..), Some(gid @ 1..)) = (uid, gid) else {
            return Err("local accounts require nonzero UID and GID");
        };
        if count == MAX_ACCOUNTS
            || !(1..=21).contains(&name.len())
            || matches_ignore_case_reserved(name)
            || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            || entries[..count].iter().any(|entry| entry.name() == name || entry.uid == uid || entry.gid == gid)
        {
            return Err("invalid or duplicate local account profile");
        }
        let mut account = Account { uid, gid, name: [0; 21], len: name.len() };
        account.name[..name.len()].copy_from_slice(name.as_bytes());
        entries[count] = account;
        count += 1;
    }
    if count == 0 { return Err("missing local account name"); }
    *LOCAL.lock() = AccountSet { entries, len: count, active: 0 };
    provision_profiles()
}

fn provision_profiles() -> Result<(), &'static str> {
    if !crate::kernel::storage::is_read_write() { return Ok(()); }
    let set = *LOCAL.lock();
    for account in set.entries[..set.len].iter().copied() {
        let mut home_bytes = [0u8; 28];
        let home = account.home(&mut home_bytes);
        let result = crate::kernel::storage::with_fs(|fs| {
            match fs.lookup(home.trim_start_matches('/')) {
                Some(_) => {
                    fs.set_owner(home.trim_start_matches('/'), account.uid, account.gid)?;
                    fs.set_mode(home.trim_start_matches('/'), 0o700)?;
                }
                None => { fs.mkdir_owned_mode(home, account.uid, account.gid, 0o700)?; }
            }
            fs.chown_prefix(home.trim_start_matches('/'), account.uid, account.gid)?;
            for child in ["Applications", "Desktop", "Documents"] {
                let mut path = [0u8; 64];
                let prefix = home.as_bytes();
                let length = prefix.len() + 1 + child.len();
                path[..prefix.len()].copy_from_slice(prefix);
                path[prefix.len()] = b'/';
                path[prefix.len() + 1..length].copy_from_slice(child.as_bytes());
                let path = core::str::from_utf8(&path[..length]).unwrap_or("");
                match fs.lookup(path.trim_start_matches('/')) {
                    Some(_) => {
                        fs.set_owner(path.trim_start_matches('/'), account.uid, account.gid)?;
                        fs.set_mode(path.trim_start_matches('/'), 0o700)?;
                    }
                    None => { fs.mkdir_owned_mode(path, account.uid, account.gid, 0o700)?; }
                }
            }
            Ok(())
        });
        match result {
            Some(Ok(())) => {},
            Some(Err(error)) => return Err(error),
            None => return Ok(()),
        }
    }
    Ok(())
}

fn matches_ignore_case_reserved(name: &str) -> bool {
    ["aegis", "admin", "root"]
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}
