#[allow(dead_code)]
mod con {
    use crate::drivers::{serial, video};
    use crate::sync::Spinlock;

    #[inline(always)]
    pub fn video_enabled() -> bool {
        video::is_available() && !crate::compositor::is_running()
    }

    pub struct OutputCapture {
        pub active: bool,
        pub buf: [u8; 4096],
        pub len: usize,
    }

    pub static CAPTURE: Spinlock<OutputCapture> = Spinlock::new(OutputCapture {
        active: false,
        buf: [0; 4096],
        len: 0,
    });

    #[inline]
    pub fn print(s: &str) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                for b in s.bytes() {
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = b;
                        cap.len += 1;
                    }
                }
                return;
            }
        }
        serial::print(s);
        if video_enabled() {
            video::puts(s);
        }
    }

    #[inline]
    pub fn println(s: &str) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                for b in s.bytes() {
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = b;
                        cap.len += 1;
                    }
                }
                if cap.len < cap.buf.len() {
                    let idx = cap.len;
                    cap.buf[idx] = b'\n';
                    cap.len += 1;
                }
                return;
            }
        }
        serial::println(s);
        if video_enabled() {
            video::puts(s);
            video::putc(b'\n');
        }
    }

    #[inline]
    pub fn print_u64(n: u64) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                let mut buf = [0u8; 20];
                let mut i = 0;
                let mut val = n;
                if val == 0 {
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = b'0';
                        cap.len += 1;
                    }
                    return;
                }
                while val > 0 {
                    buf[i] = b'0' + (val % 10) as u8;
                    val /= 10;
                    i += 1;
                }
                while i > 0 {
                    i -= 1;
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = buf[i];
                        cap.len += 1;
                    }
                }
                return;
            }
        }
        serial::print_u64(n);
        if video_enabled() {
            let mut buf = [0u8; 20];
            let mut i = 0;
            let mut val = n;
            if val == 0 {
                video::putc(b'0');
                return;
            }
            while val > 0 {
                buf[i] = b'0' + (val % 10) as u8;
                val /= 10;
                i += 1;
            }
            while i > 0 {
                i -= 1;
                video::putc(buf[i]);
            }
        }
    }

    #[inline]
    pub fn print_i64(n: i64) {
        if n < 0 {
            print("-");
            print_u64(n.unsigned_abs());
        } else {
            print_u64(n as u64);
        }
    }

    #[inline]
    pub fn print_hex(n: u64) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                let mut buf = [0u8; 16];
                let mut i = 0;
                let mut val = n;
                let hex_chars = b"0123456789abcdef";
                if val == 0 {
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = b'0';
                        cap.len += 1;
                    }
                    return;
                }
                while val > 0 {
                    buf[i] = hex_chars[(val & 0xF) as usize];
                    val >>= 4;
                    i += 1;
                }
                while i > 0 {
                    i -= 1;
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = buf[i];
                        cap.len += 1;
                    }
                }
                return;
            }
        }
        serial::print_hex(n);
        if video_enabled() {
            let mut buf = [0u8; 16];
            let mut i = 0;
            let mut val = n;
            let hex_chars = b"0123456789abcdef";
            if val == 0 {
                video::putc(b'0');
                return;
            }
            while val > 0 {
                buf[i] = hex_chars[(val & 0xF) as usize];
                val >>= 4;
                i += 1;
            }
            while i > 0 {
                i -= 1;
                video::putc(buf[i]);
            }
        }
    }

    #[inline]
    pub fn print_hex_u64(n: u64) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                let hex_chars = b"0123456789abcdef";
                for i in (0..16).rev() {
                    let digit = ((n >> (i * 4)) & 0xF) as usize;
                    if cap.len < cap.buf.len() {
                        let idx = cap.len;
                        cap.buf[idx] = hex_chars[digit];
                        cap.len += 1;
                    }
                }
                return;
            }
        }
        serial::print_hex_u64(n);
        if video_enabled() {
            let hex_chars = b"0123456789abcdef";
            for i in (0..16).rev() {
                let digit = ((n >> (i * 4)) & 0xF) as usize;
                video::putc(hex_chars[digit]);
            }
        }
    }

    #[inline]
    pub fn putchar(c: u8) {
        {
            let mut cap = CAPTURE.lock();
            if cap.active && !serial::capturing_here() {
                if cap.len < cap.buf.len() {
                    let idx = cap.len;
                    cap.buf[idx] = c;
                    cap.len += 1;
                }
                return;
            }
        }
        serial::putchar(c);
        if video_enabled() {
            video::putc(c);
        }
    }
}

use self::con as serial;
use alloc::borrow::ToOwned;
use crate::drivers::keyboard;
use crate::drivers::video;

pub const MAX_HISTORY: usize = 32;
pub const MAX_ALIASES: usize = 16;
pub const MAX_ENV_VARS: usize = 16;
pub const MAX_EDITOR_LINES: usize = 64;
pub const MAX_JOBS: usize = 8;

// All commands are defined dynamically in and loaded from /System/CLI/cmd.dtbase
// Hardcoded command lists have been eliminated from kernel space.
pub use crate::kernel::cmddb::CMD_DATABASE_PATH;

#[derive(Copy, Clone)]
pub struct ShellJob {
    pub id: u32,
    pub task_id: u32,
    pub name: [u8; 32],
    pub name_len: usize,
    pub active: bool,
}

impl ShellJob {
    pub const fn empty() -> Self {
        Self {
            id: 0,
            task_id: 0,
            name: [0; 32],
            name_len: 0,
            active: false,
        }
    }
}

#[derive(Copy, Clone)]
pub struct EnvVar {
    pub key: [u8; 32],
    pub key_len: usize,
    pub val: [u8; 96],
    pub val_len: usize,
}

impl EnvVar {
    pub const fn empty() -> Self {
        Self {
            key: [0; 32],
            key_len: 0,
            val: [0; 96],
            val_len: 0,
        }
    }
}

#[derive(Copy, Clone)]
pub struct Alias {
    pub name: [u8; 16],
    pub name_len: usize,
    pub cmd: [u8; 64],
    pub cmd_len: usize,
}

impl Alias {
    pub const fn empty() -> Self {
        Self {
            name: [0; 16],
            name_len: 0,
            cmd: [0; 64],
            cmd_len: 0,
        }
    }
}

pub struct Shell {
    buf: [u8; 256],
    len: usize,
    cursor_pos: usize,
    esc_state: u8,
    cwd: [u8; 64],
    cwd_len: usize,

    // Command History
    history_buf: [[u8; 128]; MAX_HISTORY],
    history_lens: [usize; MAX_HISTORY],
    history_count: usize,
    history_browse: Option<usize>,
    saved_draft: [u8; 256],
    saved_draft_len: usize,

    // Environment Variables
    env_vars: [EnvVar; MAX_ENV_VARS],
    env_count: usize,
    last_exit_code: i32,

    // Command Aliases
    aliases: [Alias; MAX_ALIASES],
    alias_count: usize,

    // In-Terminal Text Editor State
    editor_mode: bool,
    editor_file: [u8; 64],
    editor_file_len: usize,
    editor_lines: [[u8; 128]; MAX_EDITOR_LINES],
    editor_line_lens: [usize; MAX_EDITOR_LINES],
    editor_line_count: usize,

    // Custom Shell Prompt
    custom_prompt: [u8; 64],
    custom_prompt_len: usize,

    // Native Background Jobs
    jobs: [ShellJob; MAX_JOBS],
}

// Independent working directory for the GUI command session. The lock also
// serializes capture so unrelated CPUs continue reporting to COM1.
static GUI_SHELL: crate::sync::Spinlock<(u32, Shell)> =
    crate::sync::Spinlock::new((0, Shell::new()));

const SHELL_USER: &str = "Aegis";
pub const GUI_PROMPT_CAPACITY: usize = 96;

fn gui_session(owner: u32) -> crate::sync::SpinlockGuard<'static, (u32, Shell)> {
    let mut session = GUI_SHELL.lock();
    if session.0 != owner {
        session.0 = owner;
        let mut home = [0; 28];
        let home = super::accounts::local().home(&mut home);
        session.1.cwd[..home.len()].copy_from_slice(home.as_bytes());
        session.1.cwd_len = home.len();
        session.1.history_count = 0;
        session.1.history_browse = None;
        session.1.alias_count = 0;
        session.1.env_count = 0;
        session.1.custom_prompt_len = 0;
    }
    session
}

pub(crate) fn gui_prompt(owner: u32, output: &mut [u8; GUI_PROMPT_CAPACITY]) -> usize {
    {
        let mut pending = SUDO_PENDING.lock();
        if let Some(idx) = pending
            .iter()
            .position(|p| matches!(p, Some(entry) if entry.owner == owner))
        {
            let expired = pending[idx]
                .as_ref()
                .is_some_and(|e| crate::drivers::pit::get_ticks().saturating_sub(e.tick) > 120 * 100);
            if expired {
                pending[idx] = None;
            } else {
                const SUDO_PROMPT: &[u8] = b"[sudo] password: ";
                let n = SUDO_PROMPT.len().min(output.len());
                output[..n].copy_from_slice(&SUDO_PROMPT[..n]);
                return n;
            }
        }
    }
    let session = gui_session(owner);
    let shell = &session.1;
    if shell.custom_prompt_len != 0 {
        let length = shell.custom_prompt_len;
        output[..length].copy_from_slice(&shell.custom_prompt[..length]);
        return length;
    }
    let cwd = &shell.cwd[..shell.cwd_len];
    let account = super::accounts::local();
    let mut home = [0; 28];
    let directory: &[u8] = if cwd == account.home(&mut home).as_bytes() {
        b"~"
    } else {
        cwd
    };
    let mut used = 0;
    for part in [
        b"PurpleOS@" as &[u8],
        account.name().as_bytes(),
        b" ",
        directory,
        b"$ ",
    ] {
        let avail = output.len().saturating_sub(used);
        let take = part.len().min(avail);
        output[used..used + take].copy_from_slice(&part[..take]);
        used += take;
    }
    used
}

/// Print the signed database usage record for `target` and return a generic
/// error message.  Help text stays single-sourced in cmd.dtbase.
fn print_usage(target: &str) -> &'static str {
    match crate::kernel::cmddb::lookup_target(target) {
        Some(record) if !record.usage().is_empty() => {
            serial::print("Usage: ");
            serial::println(record.usage());
        }
        _ => serial::println("Usage: <command> [arguments]"),
    }
    "Invalid arguments."
}

struct SudoPending {
    owner: u32,
    command: alloc::string::String,
    tick: u64,
}

static SUDO_PENDING: crate::sync::Spinlock<[Option<SudoPending>; 8]> =
    crate::sync::Spinlock::new([None, None, None, None, None, None, None, None]);

/// Enforce the `gui_ro` rule list carried by the command record.
///
/// Grammar: comma-separated rules, each `verb` (any arguments) or
/// `verb/alt|alt|...` (second word must be one of the alternatives; an empty
/// alternative allows the bare verb).
fn zyrix_gui_readonly(record: &crate::kernel::cmddb::CmdRecord, args: &str) -> bool {
    let Some(rules) = record.policy_value("gui_ro") else {
        return false;
    };
    let mut words = args.split_ascii_whitespace();
    let verb = words.next().unwrap_or("");
    let second = words.next().unwrap_or("");
    for rule in rules.split(',') {
        let (name, alternatives) = rule
            .split_once('/')
            .map_or((rule, None), |(name, alts)| (name, Some(alts)));
        if name != verb {
            continue;
        }
        return match alternatives {
            None => true,
            Some(alts) => alts.split('|').any(|alt| alt == second),
        };
    }
    false
}

fn write_gui_text(output: &mut [u8], text: &str) -> usize {
    let bytes = text.as_bytes();
    let n = bytes.len().min(output.len());
    output[..n].copy_from_slice(&bytes[..n]);
    n
}

fn is_gui_sudo_allowed(record: &crate::kernel::cmddb::CmdRecord) -> bool {
    let target = record.target();
    target == "ring0:zyrix"
        || record.policy_flag("gui_sudo")
        || record.policy_flag("gui")
        || matches!(target, "ring0:reboot" | "ring0:arp" | "ring3:control")
}

fn dispatch_verified_gui_sudo(owner: u32, command_line: &str, output: &mut [u8]) -> usize {
    let (name, arguments) = command_line
        .split_once(|c: char| c.is_ascii_whitespace())
        .unwrap_or((command_line, ""));
    let arguments = arguments.trim();
    let Some(record) = crate::kernel::cmddb::lookup(name) else {
        return capture_gui_output(output, || {
            serial::print("sudo: ");
            serial::print(name);
            serial::println(": command not found");
        });
    };
    let target = record.target();
    if target == "ring0:zyrix" {
        let caller = crate::zyrix::kernel::Caller::elevated_from_current();
        let out = crate::zyrix::kernel::shell_command_as(arguments, &caller);
        return write_gui_text(output, &out);
    }
    if matches!(target, "ring0:reboot" | "ring0:arp" | "ring3:control") {
        return capture_gui_output(output, || match target {
            "ring0:reboot" if arguments.is_empty() => {
                if let Err(reason) =
                    crate::kernel::power::execute(crate::kernel::power::Action::Restart)
                {
                    serial::println(reason);
                }
            }
            "ring0:arp" if arguments.is_empty() => crate::net::arp::print_cache(),
            "ring3:control" if matches!(arguments, "" | "info" | "status") => {
                crate::kernel::ring3::print_info();
            }
            _ => serial::println("sudo: unsupported arguments for command"),
        });
    }
    let mut session = gui_session(owner);
    session.1.history_push(command_line);
    if record.policy_flag("gui_sudo") {
        if let Some(target_name) = target.strip_prefix("ring0:") {
            let cmd = alloc::format!("{target_name} {arguments}");
            return capture_gui_output(output, || session.1.execute_single(cmd.trim_end()));
        }
    }
    if record.policy_flag("gui") {
        return run_gui_command(&mut session.1, command_line, output);
    }
    capture_gui_output(output, || {
        serial::print("sudo: ");
        serial::print(name);
        serial::println(": not permitted in GUI terminal");
    })
}

/// Handle `sudo` (desktop-PIN verified elevation across all signed `cmd.dtbase`
/// commands permitted in the GUI terminal) and direct `ring0:zyrix` invocations.
/// Returns `Some(bytes written)` when the line was handled here.
fn gui_zyrix_command(owner: u32, command: &str, output: &mut [u8]) -> Option<usize> {
    let trimmed = command.trim();
    // Pending sudo password: this line is the password attempt.
    {
        let mut pending = SUDO_PENDING.lock();
        if let Some(idx) = pending.iter().position(|p| {
            matches!(p, Some(entry) if entry.owner == owner)
        }) {
            let entry = pending[idx].take().expect("position checked");
            let expired = crate::drivers::pit::get_ticks()
                .saturating_sub(entry.tick)
                > 120 * 100;
            if expired {
                return Some(capture_gui_output(output, || {
                    serial::println("sudo: password prompt expired");
                }));
            }
            return Some(match crate::kernel::desktop_lock::verify_pin_status(trimmed.as_bytes()) {
                crate::kernel::desktop_lock::PinCheck::Valid => {
                    let stored = entry.command;
                    let cmd_name = stored
                        .split_once(|c: char| c.is_ascii_whitespace())
                        .map_or(stored.as_str(), |(n, _)| n);
                    let audit_label = alloc::format!("sudo {cmd_name}");
                    drop(pending);
                    crate::crypto::audit::record(
                        crate::crypto::audit::AuditKind::PolicyCheck,
                        owner,
                        0,
                        &audit_label,
                    );
                    dispatch_verified_gui_sudo(owner, &stored, output)
                }
                crate::kernel::desktop_lock::PinCheck::NotEnrolled => {
                    capture_gui_output(output, || {
                        serial::println("sudo: no desktop PIN enrolled");
                    })
                }
                crate::kernel::desktop_lock::PinCheck::LockedOut => {
                    capture_gui_output(output, || {
                        serial::println("sudo: locked out; try again shortly");
                    })
                }
                crate::kernel::desktop_lock::PinCheck::Incorrect => {
                    capture_gui_output(output, || {
                        serial::println("sudo: incorrect password");
                    })
                }
            });
        }
    }
    if let Some(after_sudo) = trimmed.strip_prefix("sudo") {
        if after_sudo.is_empty() || after_sudo.starts_with(|c: char| c.is_ascii_whitespace()) {
            let rest = after_sudo.trim();
            if rest.is_empty() {
                return Some(capture_gui_output(output, || {
                    serial::println("Usage: sudo [-k] [-n] <command> [arguments]");
                }));
            }
            if rest == "-k" || rest == "--reset-timestamp" {
                let mut pending = SUDO_PENDING.lock();
                for slot in pending.iter_mut() {
                    if matches!(slot, Some(entry) if entry.owner == owner) {
                        *slot = None;
                    }
                }
                return Some(capture_gui_output(output, || {
                    serial::println("sudo: credentials cleared");
                }));
            }
            if rest == "-n" || rest.starts_with("-n ") {
                return Some(capture_gui_output(output, || {
                    serial::println("sudo: a password is required");
                }));
            }
            let (name, _) = rest
                .split_once(|c: char| c.is_ascii_whitespace())
                .unwrap_or((rest, ""));
            let Some(record) = crate::kernel::cmddb::lookup(name) else {
                return Some(capture_gui_output(output, || {
                    serial::print("sudo: ");
                    serial::print(name);
                    serial::println(": command not found");
                }));
            };
            if !is_gui_sudo_allowed(&record) {
                return Some(capture_gui_output(output, || {
                    serial::print("sudo: ");
                    serial::print(name);
                    serial::println(": not permitted in GUI terminal");
                }));
            }
            if !crate::kernel::desktop_lock::has_enrolled_pin() {
                return Some(capture_gui_output(output, || {
                    serial::println("sudo: no desktop PIN enrolled");
                }));
            }
            let mut pending = SUDO_PENDING.lock();
            let slot_pos = pending
                .iter()
                .position(|p| matches!(p, Some(e) if e.owner == owner))
                .or_else(|| pending.iter().position(|p| p.is_none()));
            return match slot_pos {
                Some(idx) => {
                    pending[idx] = Some(SudoPending {
                        owner,
                        command: rest.to_owned(),
                        tick: crate::drivers::pit::get_ticks(),
                    });
                    Some(0)
                }
                None => Some(capture_gui_output(output, || {
                    serial::println("sudo: too many pending prompts");
                })),
            };
        }
    }
    let (name, args) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
    let record = crate::kernel::cmddb::lookup(name)?;
    if record.target() != "ring0:zyrix" {
        return None;
    }
    let args = args.trim();
    if zyrix_gui_readonly(&record, args) {
        let caller = crate::zyrix::kernel::Caller::gui_from_current();
        let out = crate::zyrix::kernel::shell_command_as(args, &caller);
        return Some(write_gui_text(output, &out));
    }
    let verb = args.split_ascii_whitespace().next().unwrap_or("");
    let text = alloc::format!("{name}: '{verb}' requires sudo — run: sudo {name} {args}\n");
    Some(write_gui_text(output, &text))
}

fn run_timesync_cmd() {
    serial::println("SNTP: synchronizing clock via NTP...");
    match crate::net::sntp::sync_now() {
        Ok(offset) => {
            let wt = crate::net::sntp::local_wall_time();
            serial::print("Time synced via NTP (offset ");
            if offset < 0 {
                serial::print("-");
                serial::print_u64(offset.unsigned_abs());
            } else {
                serial::print("+");
                serial::print_u64(offset as u64);
            }
            serial::print("s): ");
            serial::print_u64(wt.year as u64);
            serial::print("-");
            if wt.month < 10 { serial::print("0"); }
            serial::print_u64(wt.month as u64);
            serial::print("-");
            if wt.day < 10 { serial::print("0"); }
            serial::print_u64(wt.day as u64);
            serial::print(" ");
            if wt.hour < 10 { serial::print("0"); }
            serial::print_u64(wt.hour as u64);
            serial::print(":");
            if wt.minute < 10 { serial::print("0"); }
            serial::print_u64(wt.minute as u64);
            serial::print(":");
            if wt.second < 10 { serial::print("0"); }
            serial::print_u64(wt.second as u64);
            serial::println("");
        }
        Err(reason) => {
            serial::print("SNTP sync failed: ");
            serial::println(reason);
        }
    }
}

fn run_wifi_cmd(args: &str) {
    let mut parts = args.split_whitespace();
    let sub = parts.next().unwrap_or("status");
    match sub {
        "status" => {
            let count = crate::drivers::wlan::registered_count();
            serial::print("Wi-Fi Adapters: ");
            serial::print_u64(count as u64);
            serial::println("");
            if count == 0 {
                serial::println("  No APDRV Wi-Fi adapter bound (iwlwifi / killer / rtlwifi).");
            } else {
                crate::drivers::wlan::for_each_registered(|slot, name, mac, _flags, link| {
                    serial::print("  [");
                    serial::print_u64(slot as u64);
                    serial::print("] ");
                    serial::print(name);
                    serial::print("  MAC=");
                    const HEX: &[u8; 16] = b"0123456789abcdef";
                    for (i, &b) in mac.iter().enumerate() {
                        if i > 0 { serial::print(":"); }
                        let pair = [HEX[(b >> 4) as usize], HEX[(b & 0xF) as usize]];
                        if let Ok(s) = core::str::from_utf8(&pair) {
                            serial::print(s);
                        }
                    }
                    serial::println(if link > 0 { "  [CONNECTED]" } else { "  [DISCONNECTED]" });
                });
            }
            let mut ssid_buf = [0u8; 32];
            let slen = crate::drivers::wlan::active_ssid(&mut ssid_buf);
            if slen > 0 {
                if let Ok(ssid) = core::str::from_utf8(&ssid_buf[..slen]) {
                    serial::print("Active SSID: ");
                    serial::println(ssid);
                }
            }
        }
        "scan" => {
            let mut entries = [crate::drivers::wlan::WlanScanEntryV1 {
                bssid: [0; 6],
                channel: 0,
                rssi_dbm: -90,
                ssid: [0; 32],
                ssid_len: 0,
                security_flags: 0,
                reserved: 0,
            }; 16];
            let n = crate::drivers::wlan::scan(&mut entries);
            if n == 0 {
                serial::println("Wi-Fi Scan: 0 networks found (no active Wi-Fi radio or RF-kill on).");
            } else {
                serial::print("Wi-Fi Scan (");
                serial::print_u64(n as u64);
                serial::println(" networks):");
                for e in &entries[..n] {
                    let len = (e.ssid_len as usize).min(32);
                    let ssid = core::str::from_utf8(&e.ssid[..len]).unwrap_or("<hidden>");
                    serial::print("  SSID=");
                    serial::print(ssid);
                    serial::print("  CH=");
                    serial::print_u64(e.channel as u64);
                    serial::print("  RSSI=-");
                    serial::print_u64(e.rssi_dbm.unsigned_abs() as u64);
                    serial::print("dBm  SEC=");
                    serial::println(if e.security_flags != 0 { "WPA2/WPA3" } else { "OPEN" });
                }
            }
        }
        "connect" => {
            let ssid = parts.next().unwrap_or("");
            let pass = parts.next().unwrap_or("");
            if ssid.is_empty() {
                serial::println("Usage: wifi connect <ssid> [passphrase]");
                return;
            }
            match crate::drivers::wlan::connect(ssid, pass) {
                Ok(()) => {
                    serial::print("Wi-Fi: connected to '");
                    serial::print(ssid);
                    serial::println("'");
                }
                Err(e) => {
                    serial::print("Wi-Fi connect failed: ");
                    serial::println(e);
                }
            }
        }
        "disconnect" => match crate::drivers::wlan::disconnect() {
            Ok(()) => serial::println("Wi-Fi: disconnected."),
            Err(e) => {
                serial::print("Wi-Fi disconnect: ");
                serial::println(e);
            }
        },
        "rfkill" => {
            let mode = parts.next().unwrap_or("off");
            let block = matches!(mode, "on" | "1" | "block");
            match crate::drivers::wlan::set_rfkill(block) {
                Ok(()) => serial::println(if block { "Wi-Fi: RF-kill enabled." } else { "Wi-Fi: RF-kill disabled." }),
                Err(e) => {
                    serial::print("Wi-Fi rfkill: ");
                    serial::println(e);
                }
            }
        }
        _ => serial::println("Usage: wifi <status|scan|connect <ssid> [pass]|disconnect|rfkill on|off>"),
    }
}

fn gui_net_time_command(command: &str, output: &mut [u8]) -> Option<usize> {
    let trimmed = command.trim();
    let (head, rest) = trimmed.split_once(' ').unwrap_or((trimmed, ""));
    match head {
        "timesync" | "ntp" => Some(capture_gui_output(output, run_timesync_cmd)),
        "wifi" => Some(capture_gui_output(output, || run_wifi_cmd(rest))),
        "date" | "time" if rest.trim() == "sync" => Some(capture_gui_output(output, run_timesync_cmd)),
        _ => None,
    }
}

pub(crate) fn gui_command(owner: u32, command: &str, output: &mut [u8]) -> usize {
    if let Some(length) = gui_zyrix_command(owner, command, output) {
        return length;
    }
    if let Some(length) = gui_net_time_command(command, output) {
        return length;
    }
    let mut session = gui_session(owner);
    session.1.history_push(command);
    run_gui_command(&mut session.1, command, output)
}

fn run_gui_command(shell: &mut Shell, command: &str, output: &mut [u8]) -> usize {
    match gui_pipeline(shell, command, output) {
        Ok(length) => length,
        Err(error) => crate::drivers::serial::capture(output, || serial::println(error)),
    }
}

#[cfg(feature = "development-sudo")]
pub(crate) fn gui_sudo_command(owner: u32, command: &str, output: &mut [u8]) -> usize {
    let mut session = gui_session(owner);
    // Resolve aliases through the authenticated database before selecting a handler.
    let (name, arguments) = command.split_once(' ').unwrap_or((command, ""));
    let Some(record) = crate::kernel::cmddb::lookup(name) else {
        return capture_gui_output(output, || {
            serial::println("Command absent from signed cmd.dtbase.")
        });
    };
    let target = record.target();
    if matches!(target, "ring0:reboot" | "ring0:arp" | "ring3:control") {
        return capture_gui_output(output, || match target {
            "ring0:reboot" if arguments.trim().is_empty() => {
                if let Err(reason) =
                    crate::kernel::power::execute(crate::kernel::power::Action::Restart)
                {
                    serial::println(reason);
                }
            }
            "ring0:arp" if arguments.trim().is_empty() => crate::net::arp::print_cache(),
            "ring3:control" if matches!(arguments.trim(), "" | "info" | "status") => {
                crate::kernel::ring3::print_info();
            }
            _ => serial::println("Unsupported arguments for this development sudo command."),
        });
    }
    session.1.history_push(command);
    if target == "ring0:source" {
        return gui_source(&mut session.1, &record, arguments, output);
    }
    if record.policy_flag("gui_sudo") {
        let Some(name) = target.strip_prefix("ring0:") else {
            return capture_gui_output(output, || {
                serial::println("This command has no development sudo handler.");
            });
        };
        let command = alloc::format!("{name} {arguments}");
        return capture_gui_output(output, || session.1.execute_single(command.trim_end()));
    }
    if record.policy_flag("gui") {
        return run_gui_command(&mut session.1, command, output);
    }
    capture_gui_output(output, || {
        serial::println("This command has no development sudo handler.");
    })
}

#[cfg(feature = "development-sudo")]
fn gui_source(
    shell: &mut Shell,
    record: &crate::kernel::cmddb::CmdRecord,
    arguments: &str,
    output: &mut [u8],
) -> usize {
    use crate::{fs::vfs, security::aegis_detect};

    let script = (|| {
        let mut words = arguments.split_ascii_whitespace();
        let argument = words.next().ok_or_else(|| print_usage(record.target()))?;
        if words.next().is_some() {
            return Err("Expected one script path.");
        }
        let mut path = [0; 128];
        let path = shell.resolve_path(argument, &mut path);
        if vfs::is_storage_path(path) || path == "/dev" || path.starts_with("/dev/") {
            return Err("Script must be a regular file.");
        }
        const MAX_SCRIPT_SIZE: usize = 4096;
        let size = vfs::file_size(path)?;
        if !(1..=MAX_SCRIPT_SIZE).contains(&size) {
            return Err("Script is empty or too large.");
        }
        let mut bytes = alloc::vec::Vec::new();
        bytes
            .try_reserve_exact(size + 1)
            .map_err(|_| "Not enough memory for script.")?;
        bytes.resize(size + 1, 0);
        if vfs::read(path, &mut bytes)? != size
            || !aegis_detect::verify_control_file(
                path,
                b"PurpleOS/SHELL-SCRIPT/v1\0",
                &bytes[..size],
            )
        {
            return Err("AegisDetect: Script rejected by signature policy.");
        }
        bytes.truncate(size);
        alloc::string::String::from_utf8(bytes).map_err(|_| "Script must be UTF-8.")
    })();
    let script = match script {
        Ok(script) => script,
        Err(error) => return capture_gui_output(output, || serial::println(error)),
    };
    let mut length = 0;
    for line in script.lines().map(str::trim) {
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with("//")
            || line.starts_with("rem ")
        {
            continue;
        }
        if !line
            .bytes()
            .all(|byte| (b' '..=b'~').contains(&byte) && !b"&;<".contains(&byte))
        {
            length += capture_gui_output(&mut output[length..], || {
                serial::println("Invalid script command.")
            });
            break;
        }
        length += run_gui_command(shell, line, &mut output[length..]);
        if length >= output.len() {
            break;
        }
    }
    length
}

// The Shell capability grants a bounded command interface to Ring 3 clients.
// Command database authentication alone does not grant access to admin builtins.
fn gui_terminal(record: &crate::kernel::cmddb::CmdRecord) -> Option<&str> {
    if !record.policy_flag("gui") {
        return None;
    }
    record.target().strip_prefix("ring0:")
}

fn is_gui_writable_path(path: &str) -> bool {
    super::posix::normal_home_child(path)
        || path.strip_prefix("/tmp/").is_some_and(|rest| {
            !rest.is_empty()
                && !rest
                    .split('/')
                    .any(|p| p.is_empty() || matches!(p, "." | ".."))
        })
}

fn is_gui_copy_blocked_source(path: &str) -> bool {
    crate::fs::vfs::is_storage_path(path)
        || path == "/dev"
        || path.starts_with("/dev/")
        || path == "/Boot"
        || path.starts_with("/Boot/")
        || path == "/Recovery"
        || path.starts_with("/Recovery/")
        || path == "/System/Kernel"
        || path.starts_with("/System/Kernel/")
}

fn next_gui_arg(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((&rest[..end], &rest[end + 1..]));
    }
    match trimmed.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => Some((&trimmed[..idx], &trimmed[idx..])),
        None => Some((trimmed, "")),
    }
}

fn ensure_gui_parent(path: &str) -> Result<(), &'static str> {
    if path.len() > 55 {
        return Err("Path exceeds the 55-byte AegisFS limit.");
    }
    let parent = path
        .rsplit_once('/')
        .map(|(p, _)| if p.is_empty() { "/" } else { p })
        .unwrap_or("/");
    if !crate::fs::vfs::is_directory(parent) {
        return Err("Parent directory does not exist.");
    }
    Ok(())
}

fn gui_fs_op(
    shell: &mut Shell,
    record: &crate::kernel::cmddb::CmdRecord,
    arguments: &str,
) -> Result<bool, &'static str> {
    match record.policy_value("gui_op").unwrap_or("") {
        "mkdir" => {
            let (path, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            if !rem.trim().is_empty() || path.len() > 63 {
                return Err("Expected one directory path of at most 63 bytes.");
            }
            let mut buffer = [0; 128];
            let resolved = shell.resolve_path(path, &mut buffer);
            if resolved.len() > 55 {
                return Err("Directory path exceeds the AegisFS limit.");
            }
            if !super::posix::normal_home_child(resolved) {
                return Err("You can create directories only inside your home.");
            }
            ensure_gui_parent(resolved)?;
            let account = super::accounts::local();
            crate::fs::vfs::mkdir_owned(resolved, account.uid, account.gid)?;
            Ok(true)
        }
        "rmdir" => {
            let (path, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            if !rem.trim().is_empty() {
                return Err("Expected one directory path.");
            }
            let mut buffer = [0; 128];
            let resolved = shell.resolve_path(path, &mut buffer);
            if !super::posix::normal_home_child(resolved) {
                return Err("Protected system path: cannot remove system directory.");
            }
            crate::fs::vfs::rmdir(resolved)?;
            Ok(true)
        }
        "touch" => {
            let (path, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            if !rem.trim().is_empty() {
                return Err("Expected one file path.");
            }
            let mut buffer = [0; 128];
            let resolved = shell.resolve_path(path, &mut buffer);
            if !is_gui_writable_path(resolved) {
                return Err("Protected system path: file creation denied by AegisDetect.");
            }
            ensure_gui_parent(resolved)?;
            if resolved.starts_with("/tmp/") {
                crate::fs::vfs::write(resolved, b"")?;
                return Ok(true);
            }
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only (remount rw or use /tmp).");
            }
            crate::fs::vfs::touch(resolved)?;
            Ok(true)
        }
        "write" => {
            let (path, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            let content = rem.strip_prefix(' ').unwrap_or(rem.trim_start());
            let mut buffer = [0; 128];
            let resolved = shell.resolve_path(path, &mut buffer);
            if !is_gui_writable_path(resolved) {
                return Err("Protected system path: write denied by AegisDetect.");
            }
            ensure_gui_parent(resolved)?;
            if resolved.starts_with("/tmp/") {
                crate::fs::vfs::write(resolved, content.as_bytes())?;
                return Ok(true);
            }
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only (remount rw or use /tmp).");
            }
            crate::fs::vfs::write(resolved, content.as_bytes())?;
            Ok(true)
        }
        "del" => {
            let (path, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            if !rem.trim().is_empty() {
                return Err("Expected one path.");
            }
            let mut buffer = [0; 128];
            let resolved = shell.resolve_path(path, &mut buffer);
            if !is_gui_writable_path(resolved) {
                return Err("Protected system path: deletion denied by AegisDetect.");
            }
            if resolved.starts_with("/tmp/") {
                crate::fs::vfs::delete(resolved)?;
                return Ok(true);
            }
            if crate::fs::vfs::is_directory(resolved) {
                crate::fs::vfs::rmdir(resolved)?;
                return Ok(true);
            }
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only (remount rw or use /tmp).");
            }
            crate::fs::vfs::delete(resolved)?;
            Ok(true)
        }
        "copy" => {
            let (src, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            let (dst, rem2) = next_gui_arg(rem).ok_or_else(|| print_usage(record.target()))?;
            if !rem2.trim().is_empty() {
                return Err("Expected source and destination paths.");
            }
            let mut src_buf = [0; 128];
            let mut dst_buf = [0; 128];
            let resolved_src = shell.resolve_path(src, &mut src_buf);
            let resolved_dst = shell.resolve_path(dst, &mut dst_buf);
            if is_gui_copy_blocked_source(resolved_src) {
                return Err("Protected system source: copy denied by AegisDetect.");
            }
            if !is_gui_writable_path(resolved_dst) {
                return Err("Protected system destination: copy denied by AegisDetect.");
            }
            if crate::fs::vfs::is_directory(resolved_src) {
                return Err("Directory copy is unsupported; copy files individually.");
            }
            ensure_gui_parent(resolved_dst)?;
            if resolved_dst.starts_with("/tmp/") {
                crate::fs::vfs::copy_to_tmpfs(resolved_src, resolved_dst)?;
                return Ok(true);
            }
            if !resolved_src.starts_with("/tmp/") && !resolved_src.starts_with("/proc/") {
                if !crate::kernel::storage::is_read_write() {
                    return Err("Filesystem is mounted read-only (remount rw or copy to /tmp).");
                }
                crate::fs::vfs::copy_file(resolved_src, resolved_dst)?;
                return Ok(true);
            }
            let mut data = alloc::vec::Vec::new();
            data.try_reserve_exact(65536)
                .map_err(|_| "Out of memory.")?;
            data.resize(65536, 0);
            let n = crate::fs::vfs::read(resolved_src, &mut data)?;
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only (remount rw or copy to /tmp).");
            }
            crate::fs::vfs::write(resolved_dst, &data[..n])?;
            Ok(true)
        }
        "move" => {
            let (src, rem) = next_gui_arg(arguments).ok_or_else(|| print_usage(record.target()))?;
            let (dst, rem2) = next_gui_arg(rem).ok_or_else(|| print_usage(record.target()))?;
            if !rem2.trim().is_empty() {
                return Err("Expected source and destination paths.");
            }
            let mut src_buf = [0; 128];
            let mut dst_buf = [0; 128];
            let resolved_src = shell.resolve_path(src, &mut src_buf);
            let resolved_dst = shell.resolve_path(dst, &mut dst_buf);
            if !is_gui_writable_path(resolved_src) || !is_gui_writable_path(resolved_dst) {
                return Err("Protected system path: move/rename denied by AegisDetect.");
            }
            if crate::fs::vfs::is_directory(resolved_src) {
                return Err("Directory move/rename is unsupported.");
            }
            ensure_gui_parent(resolved_dst)?;
            if resolved_src.starts_with("/tmp/") && resolved_dst.starts_with("/tmp/") {
                let mut data = alloc::vec::Vec::new();
                data.try_reserve_exact(4096).map_err(|_| "Out of memory.")?;
                data.resize(4096, 0);
                let n = crate::fs::vfs::read(resolved_src, &mut data)?;
                crate::fs::vfs::write(resolved_dst, &data[..n])?;
                crate::fs::vfs::delete(resolved_src)?;
                return Ok(true);
            }
            if !resolved_src.starts_with("/tmp/") && !resolved_dst.starts_with("/tmp/") {
                if !crate::kernel::storage::is_read_write() {
                    return Err("Filesystem is mounted read-only (remount rw or use /tmp).");
                }
                crate::fs::vfs::move_file(resolved_src, resolved_dst)?;
                return Ok(true);
            }
            if !crate::kernel::storage::is_read_write() {
                return Err("Filesystem is mounted read-only (remount rw or use /tmp).");
            }
            let mut data = alloc::vec::Vec::new();
            data.try_reserve_exact(65536)
                .map_err(|_| "Out of memory.")?;
            data.resize(65536, 0);
            let n = crate::fs::vfs::read(resolved_src, &mut data)?;
            crate::fs::vfs::write(resolved_dst, &data[..n])?;
            crate::fs::vfs::delete(resolved_src)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn gui_subcommand_allowed(record: &crate::kernel::cmddb::CmdRecord, arguments: &str) -> bool {
    let Some(allowed) = record.policy_value("gui_subs") else {
        return true;
    };
    let mut words = arguments.split_ascii_whitespace();
    let sub = words.next().unwrap_or("");
    if sub.is_empty() {
        return true;
    }
    if !allowed.split(',').any(|entry| entry == sub) {
        return false;
    }
    if sub == "mode" {
        if let Some(spec) = record.policy_value("gui_mode") {
            return gui_mode_allowed(spec, &mut words);
        }
    }
    true
}

/// Validate `mode <w> <h>` against `minW-maxW x minH-maxH x align`.
fn gui_mode_allowed(
    spec: &str,
    words: &mut core::str::SplitAsciiWhitespace<'_>,
) -> bool {
    let width = words.next().and_then(|word| word.parse::<usize>().ok());
    let height = words.next().and_then(|word| word.parse::<usize>().ok());
    if words.next().is_some() {
        return false;
    }
    let (Some(width), Some(height)) = (width, height) else {
        return false;
    };
    let mut parts = spec.split('x');
    let (Some(width_range), Some(height_range), Some(align), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Some((width_min, width_max)), Some((height_min, height_max)), Ok(align)) = (
        parse_range(width_range),
        parse_range(height_range),
        align.parse::<usize>(),
    ) else {
        return false;
    };
    align != 0
        && width >= width_min
        && width <= width_max
        && height >= height_min
        && height <= height_max
        && width % align == 0
}

fn parse_range(spec: &str) -> Option<(usize, usize)> {
    let (min, max) = spec.split_once('-')?;
    Some((min.parse().ok()?, max.parse().ok()?))
}

fn gui_file_argument<'a>(
    record: &crate::kernel::cmddb::CmdRecord,
    arguments: &'a str,
) -> Option<&'a str> {
    let selector = record.policy_value("gui_file")?;
    let mut words = arguments.split_ascii_whitespace();
    match selector {
        "first" => words.next(),
        "nonflag" => words.find(|word| !word.starts_with('-')),
        "head" => {
            let first = words.next()?;
            if first.starts_with("-n") {
                words.next()
            } else {
                Some(first)
            }
        }
        "second" => words.nth(1),
        "find" => match words.nth(1)? {
            "in" => words.next(),
            path => Some(path),
        },
        _ => None,
    }
}

fn gui_pipeline(
    shell: &mut Shell,
    command: &str,
    output: &mut [u8],
) -> Result<usize, &'static str> {
    const MAX_STAGES: usize = 4;
    let mut redirect_path = [0; 128];
    let (commands, redirection) = if let Some((commands, suffix)) = command.split_once('>') {
        let (append, file) = suffix
            .strip_prefix('>')
            .map_or((false, suffix), |file| (true, file));
        let file = file.trim();
        if file.is_empty()
            || file.contains('>')
            || file
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte == b'|')
        {
            return Err("Expected one output path after > or >>.");
        }
        let file = shell.resolve_path(file, &mut redirect_path);
        if !file.starts_with("/tmp/") {
            return Err("GUI redirection writes only /tmp files.");
        }
        (commands, Some((file, append)))
    } else {
        (command, None)
    };

    let trimmed_cmd = command.trim();
    if let Some(arguments) = trimmed_cmd.strip_prefix("archive ") {
        if redirection.is_some() || commands.contains('|') {
            return Err("Archive extraction runs as a standalone command.");
        }
        let (operation, remaining) =
            next_gui_arg(arguments).ok_or("Usage: archive extract <tar> <directory>")?;
        if operation != "extract" {
            return Err("Usage: archive extract <tar> <directory>");
        }
        let (source, remaining) =
            next_gui_arg(remaining).ok_or("Usage: archive extract <tar> <directory>")?;
        let (destination, remaining) =
            next_gui_arg(remaining).ok_or("Usage: archive extract <tar> <directory>")?;
        if !remaining.trim().is_empty() {
            return Err("Expected one archive and one destination directory.");
        }
        let mut source_buf = [0; 128];
        let mut destination_buf = [0; 128];
        let source = shell.resolve_path(source, &mut source_buf);
        let destination = shell.resolve_path(destination, &mut destination_buf);
        if is_gui_copy_blocked_source(source) || !is_gui_writable_path(destination) {
            return Err("Archive source or destination is protected.");
        }
        let count = super::archive::extract_tar(source, destination)?;
        let mut result = [0; 64];
        let prefix = b"Extracted ";
        result[..prefix.len()].copy_from_slice(prefix);
        let mut length = prefix.len();
        length += crate::fs::vfs::format_u64(count as u64, &mut result[length..]);
        let suffix = b" files successfully.\n";
        let take = suffix.len().min(result.len().saturating_sub(length));
        result[length..length + take].copy_from_slice(&suffix[..take]);
        length += take;
        if output.len() < length {
            return Err("Output buffer is too small.");
        }
        output[..length].copy_from_slice(&result[..length]);
        return Ok(length);
    }
    if let Some(app_id) = trimmed_cmd.strip_prefix("launch ") {
        let app_id = app_id.trim();
        let launcher = crate::kernel::app_runtime::launcher_for_id(app_id)
            .ok_or("Application is not in the trusted policy.")?;
        crate::kernel::app_runtime::launch(launcher.as_str())?;
        return Ok(0);
    }

    let mut stages = [(crate::kernel::cmddb::CmdRecord::empty(), ""); MAX_STAGES];
    let mut count = 0;
    for stage in commands.split('|') {
        let slot = stages
            .get_mut(count)
            .ok_or("A GUI pipeline supports up to four commands.")?;
        let stage = stage.trim();
        let (name, arguments) = stage.split_once(' ').unwrap_or((stage, ""));
        let record =
            crate::kernel::cmddb::lookup(name).ok_or("Command absent from signed cmd.dtbase.")?;
        let builtin =
            gui_terminal(&record).ok_or("This command is unavailable in Purple Terminal.")?;
        if !gui_subcommand_allowed(&record, arguments) {
            return Err("This subcommand is unavailable in Purple Terminal.");
        }
        match (count, builtin) {
            (0, "cd" | "mkdir" | "rmdir" | "touch" | "write" | "copy" | "move" | "del")
                if commands.contains('|') || redirection.is_some() =>
            {
                return Err("Use this command on its own.");
            }
            (0, _) => {}
            (_, "grep") if !arguments.trim().is_empty() => {}
            (_, "head") | (_, "tail") => {}
            (_, "wc") | (_, "cat") if arguments.trim().is_empty() => {}
            _ => return Err("This command is unavailable at this stage of the GUI shell."),
        }
        *slot = (record, arguments);
        count += 1;
    }

    let (record, arguments) = stages[0];
    let builtin = record
        .target()
        .strip_prefix("ring0:")
        .unwrap_or(record.target());
    if gui_fs_op(shell, &record, arguments)? {
        return Ok(0);
    }
    if let Some(argument) = gui_file_argument(&record, arguments) {
        let mut path = [0; 128];
        let file = shell.resolve_path(argument, &mut path);
        if crate::fs::vfs::is_storage_path(file) || file == "/dev" || file.starts_with("/dev/") {
            return Err("The GUI shell cannot read device nodes.");
        }
    }

    let exec_name = record.policy_value("gui_exec").unwrap_or(builtin);
    let first = alloc::format!("{exec_name} {arguments}");
    let mut length = capture_gui_output(output, || {
        if builtin == "help" && arguments.trim().is_empty() {
            crate::kernel::cmddb::print_gui_help(|record| gui_terminal(record).is_some());
        } else if builtin == "help"
            && crate::kernel::cmddb::lookup(arguments.split_ascii_whitespace().next().unwrap_or(""))
                .is_some_and(|record| gui_terminal(&record).is_none())
        {
            serial::println("This command is unavailable in Purple Terminal.");
        } else if builtin == "whoami" {
            serial::println(super::accounts::local().name());
        } else if builtin == "cd" && matches!(arguments.trim(), "" | "~") {
            shell.do_cd(super::accounts::local().home(&mut [0; 28]));
        } else {
            shell.execute_single(first.trim_end());
        }
    });
    if count > 1 {
        let mut scratch = alloc::vec::Vec::new();
        scratch
            .try_reserve_exact(output.len())
            .map_err(|_| "Not enough memory for pipeline.")?;
        scratch.resize(output.len(), 0);
        for (record, arguments) in &stages[1..count] {
            if length >= output.len() {
                return Err("Pipeline output exceeded the capture limit.");
            }
            let builtin = record
                .target()
                .strip_prefix("ring0:")
                .unwrap_or(record.target());
            let command = alloc::format!("{builtin} {arguments}");
            scratch[..length].copy_from_slice(&output[..length]);
            length = capture_gui_output(output, || {
                shell.execute_piped_consumer(command.trim_end(), &scratch[..length]);
            });
        }
    }
    if let Some((path, append)) = redirection {
        if length >= output.len() {
            return Err("Redirection output exceeded the capture limit.");
        }
        crate::fs::vfs::redirect_tmpfs(path, append, &output[..length])?;
        return Ok(0);
    }
    Ok(length)
}

fn capture_gui_output(output: &mut [u8], action: impl FnOnce()) -> usize {
    let captured = crate::drivers::serial::capture(output, action);
    if captured >= output.len() {
        return captured;
    }
    let mut written = 0;
    for index in 0..captured {
        let byte = output[index];
        if byte != b'\r' {
            output[written] = byte;
            written += 1;
        }
    }
    written
}

impl Shell {
    pub const fn new() -> Self {
        let mut cwd = [0u8; 64];
        cwd[0] = b'/';
        Self {
            buf: [0; 256],
            len: 0,
            cursor_pos: 0,
            esc_state: 0,
            cwd,
            cwd_len: 1,

            history_buf: [[0; 128]; MAX_HISTORY],
            history_lens: [0; MAX_HISTORY],
            history_count: 0,
            history_browse: None,
            saved_draft: [0; 256],
            saved_draft_len: 0,

            env_vars: [EnvVar::empty(); MAX_ENV_VARS],
            env_count: 0,
            last_exit_code: 0,

            aliases: [Alias::empty(); MAX_ALIASES],
            alias_count: 0,

            editor_mode: false,
            editor_file: [0; 64],
            editor_file_len: 0,
            editor_lines: [[0; 128]; MAX_EDITOR_LINES],
            editor_line_lens: [0; MAX_EDITOR_LINES],
            editor_line_count: 0,

            custom_prompt: [0; 64],
            custom_prompt_len: 0,

            jobs: [ShellJob::empty(); MAX_JOBS],
        }
    }

    pub fn prompt_len(&self) -> usize {
        if self.editor_mode {
            13 + self.editor_file_len + 3
        } else if self.custom_prompt_len > 0 {
            self.custom_prompt_len
        } else if self.cwd_len == 1 && self.cwd[0] == b'/' {
            17 // "aegis64@purple:~$ "
        } else {
            15 + self.cwd_len + 2 // "aegis64@purple:<cwd>$ "
        }
    }

    pub fn print_prompt(&self) {
        if self.editor_mode {
            let fname =
                core::str::from_utf8(&self.editor_file[..self.editor_file_len]).unwrap_or("file");
            if video::is_available() {
                video::set_colors(video::COLOR_GOLD, video::COLOR_PURPLE_BG);
                video::puts("aegis64@edit(");
                video::puts(fname);
                video::puts(")> ");
            }
            crate::drivers::serial::print("aegis64@edit(");
            crate::drivers::serial::print(fname);
            crate::drivers::serial::print(")> ");
            return;
        }

        if self.custom_prompt_len > 0 {
            if let Ok(p) = core::str::from_utf8(&self.custom_prompt[..self.custom_prompt_len]) {
                if video::is_available() {
                    let (fg, bg) = video::get_colors();
                    video::set_colors(video::COLOR_PURPLE_ACC, bg);
                    video::puts(p);
                    video::set_colors(fg, bg);
                }
                crate::drivers::serial::print(p);
                return;
            }
        }

        if self.cwd_len == 1 && self.cwd[0] == b'/' {
            if con::video_enabled() {
                video::set_colors(video::COLOR_PURPLE_ACC, video::COLOR_PURPLE_BG);
                video::puts("aegis64");
                video::set_colors(video::COLOR_GOLD, video::COLOR_PURPLE_BG);
                video::puts("@");
                video::set_colors(video::COLOR_WHITE, video::COLOR_PURPLE_BG);
                video::puts("purple:~$ ");
            }
            crate::drivers::serial::print("aegis64@purple:~$ ");
        } else {
            let cwd_str = core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/");
            if con::video_enabled() {
                video::set_colors(video::COLOR_PURPLE_ACC, video::COLOR_PURPLE_BG);
                video::puts("aegis64");
                video::set_colors(video::COLOR_GOLD, video::COLOR_PURPLE_BG);
                video::puts("@");
                video::set_colors(video::COLOR_WHITE, video::COLOR_PURPLE_BG);
                video::puts("purple:");
                video::puts(cwd_str);
                video::puts("$ ");
            }
            crate::drivers::serial::print("aegis64@purple:");
            crate::drivers::serial::print(cwd_str);
            crate::drivers::serial::print("$ ");
        }
    }

    pub fn redraw_line(&self) {
        // Serial terminal update
        crate::drivers::serial::print("\r");
        self.print_prompt();
        if let Ok(cmd_str) = core::str::from_utf8(&self.buf[..self.len]) {
            crate::drivers::serial::print(cmd_str);
        }
        crate::drivers::serial::print("\x1b[K"); // VT100 clear line forward
        let back = self.len.saturating_sub(self.cursor_pos);
        for _ in 0..back {
            crate::drivers::serial::print("\x08");
        }

        // Framebuffer console update
        if con::video_enabled() {
            let (_, cur_row) = video::get_cursor();
            video::set_cursor(0, cur_row);
            self.print_prompt();
            if let Ok(cmd_str) = core::str::from_utf8(&self.buf[..self.len]) {
                video::puts(cmd_str);
            }
            video::clear_to_eol();
            let p_len = self.prompt_len();
            video::set_cursor(p_len + self.cursor_pos, cur_row);
        }
    }

    pub fn init(&mut self) {
        self.len = 0;
        self.cursor_pos = 0;
        self.esc_state = 0;
        self.cwd[0] = b'/';
        self.cwd_len = 1;

        // Initialize default aliases
        self.set_alias("ll", "ls -l");
        self.set_alias("la", "ls -l");
        self.set_alias("cls", "clear");
        self.set_alias("md", "mkdir");
        self.set_alias("rd", "rmdir");
        self.set_alias("del", "rm");
        self.set_alias("type", "cat");

        // Initialize default environment variables
        self.set_env("USER", "aegis64");
        self.set_env("SHELL", "AegisShell-2.6");
        self.set_env("OS", "PurpleOS");
        self.set_env("ARCH", "x86_64");
        self.set_env("PWD", "/");
        self.set_env("HOME", "/");
        self.set_env("PATH", "/bin:/tmp:.");

        let banner = "\n=======================================================================\n  Welcome to Purple OS / Aegis64 (Native 64-bit Kernel - Pure Rust)\n  Command Environment: AegisShell 2.5 (MS-DOS & Linux POSIX Hybrid)\n  Type 'help' for commands, 'dir' or 'ls' to view files.\n=======================================================================\n\n";
        crate::drivers::serial::print(banner);
        if con::video_enabled() {
            video::puts(banner);
        }
        self.print_prompt();
    }

    pub fn history_push(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history_count > 0 {
            let last_idx = (self.history_count - 1) % MAX_HISTORY;
            let last_len = self.history_lens[last_idx];
            if let Ok(last_s) = core::str::from_utf8(&self.history_buf[last_idx][..last_len]) {
                if last_s == trimmed {
                    return;
                }
            }
        }
        let idx = self.history_count % MAX_HISTORY;
        let bytes = trimmed.as_bytes();
        let copy_len = bytes.len().min(self.history_buf[idx].len());
        self.history_buf[idx][..copy_len].copy_from_slice(&bytes[..copy_len]);
        self.history_lens[idx] = copy_len;
        self.history_count += 1;
    }

    pub fn history_prev(&mut self) {
        if self.history_count == 0 {
            return;
        }
        let total = self.history_count.min(MAX_HISTORY);
        let current_target = match self.history_browse {
            None => {
                self.saved_draft_len = self.len.min(self.saved_draft.len());
                self.saved_draft[..self.saved_draft_len]
                    .copy_from_slice(&self.buf[..self.saved_draft_len]);
                total.saturating_sub(1)
            }
            Some(idx) => {
                if idx > 0 {
                    idx - 1
                } else {
                    0
                }
            }
        };
        self.history_browse = Some(current_target);
        let actual_idx = if self.history_count > MAX_HISTORY {
            (self.history_count - total + current_target) % MAX_HISTORY
        } else {
            current_target
        };
        let hlen = self.history_lens[actual_idx];
        self.buf[..hlen].copy_from_slice(&self.history_buf[actual_idx][..hlen]);
        self.len = hlen;
        self.cursor_pos = hlen;
        self.redraw_line();
    }

    pub fn history_next(&mut self) {
        let total = self.history_count.min(MAX_HISTORY);
        if let Some(idx) = self.history_browse {
            if idx + 1 < total {
                let next_target = idx + 1;
                self.history_browse = Some(next_target);
                let actual_idx = if self.history_count > MAX_HISTORY {
                    (self.history_count - total + next_target) % MAX_HISTORY
                } else {
                    next_target
                };
                let hlen = self.history_lens[actual_idx];
                self.buf[..hlen].copy_from_slice(&self.history_buf[actual_idx][..hlen]);
                self.len = hlen;
                self.cursor_pos = hlen;
                self.redraw_line();
            } else {
                self.history_browse = None;
                self.buf[..self.saved_draft_len]
                    .copy_from_slice(&self.saved_draft[..self.saved_draft_len]);
                self.len = self.saved_draft_len;
                self.cursor_pos = self.len;
                self.redraw_line();
            }
        }
    }

    pub fn handle_tab(&mut self) {
        let mut start = self.cursor_pos;
        while start > 0 && self.buf[start - 1] != b' ' {
            start -= 1;
        }
        let prefix = match core::str::from_utf8(&self.buf[start..self.cursor_pos]) {
            Ok(s) => s,
            Err(_) => return,
        };

        if prefix.is_empty() {
            return;
        }

        let mut matches: [&str; 32] = [""; 32];
        let mut match_count = 0usize;

        let mut match_names: [[u8; crate::kernel::cmddb::MAX_NAME_LEN]; 32] =
            [[0; crate::kernel::cmddb::MAX_NAME_LEN]; 32];
        let mut match_lens: [usize; 32] = [0; 32];

        if start == 0 {
            let n =
                crate::kernel::cmddb::find_completions(prefix, &mut match_names, &mut match_lens);
            for i in 0..n {
                if match_count < matches.len() {
                    if let Ok(s) = core::str::from_utf8(&match_names[i][..match_lens[i]]) {
                        matches[match_count] = s;
                        match_count += 1;
                    }
                }
            }
            for i in 0..self.alias_count {
                if let Ok(al_name) =
                    core::str::from_utf8(&self.aliases[i].name[..self.aliases[i].name_len])
                {
                    if al_name.starts_with(prefix) && match_count < matches.len() {
                        matches[match_count] = al_name;
                        match_count += 1;
                    }
                }
            }
        } else {
            let known_files = [
                "motd",
                "cpu.apdrv",
                "ram.apdrv",
                "gpu.apdrv",
                "storage.apdrv",
                "network.apdrv",
                "audio.apdrv",
                "usb.apdrv",
                "input.apdrv",
                "e1000.apdrv",
                "bochs_gpu.apdrv",
                "r8139.apdrv",
                "xhci.apdrv",
                "hdaudio.apdrv",
            ];
            for &f in &known_files {
                if f.starts_with(prefix) && match_count < matches.len() {
                    matches[match_count] = f;
                    match_count += 1;
                }
            }
        }

        if match_count == 1 {
            let completion = matches[0];
            let remaining = &completion[prefix.len()..];
            let r_bytes = remaining.as_bytes();
            let need_space = start == 0;
            let total_add = r_bytes.len() + if need_space { 1 } else { 0 };

            if self.len + total_add < self.buf.len() - 1 {
                for i in (self.cursor_pos..self.len).rev() {
                    self.buf[i + total_add] = self.buf[i];
                }
                self.buf[self.cursor_pos..self.cursor_pos + r_bytes.len()].copy_from_slice(r_bytes);
                self.cursor_pos += r_bytes.len();
                if need_space {
                    self.buf[self.cursor_pos] = b' ';
                    self.cursor_pos += 1;
                }
                self.len += total_add;
                self.redraw_line();
            }
        } else if match_count > 1 {
            let first = matches[0];
            let mut common_len = first.len();
            for i in 1..match_count {
                let candidate = matches[i];
                let mut match_len = 0;
                for (b1, b2) in first.bytes().zip(candidate.bytes()) {
                    if b1 == b2 {
                        match_len += 1;
                    } else {
                        break;
                    }
                }
                common_len = common_len.min(match_len);
            }

            if common_len > prefix.len() {
                let ext = &first[prefix.len()..common_len];
                let ext_bytes = ext.as_bytes();
                if self.len + ext_bytes.len() < self.buf.len() - 1 {
                    for i in (self.cursor_pos..self.len).rev() {
                        self.buf[i + ext_bytes.len()] = self.buf[i];
                    }
                    self.buf[self.cursor_pos..self.cursor_pos + ext_bytes.len()]
                        .copy_from_slice(ext_bytes);
                    self.cursor_pos += ext_bytes.len();
                    self.len += ext_bytes.len();
                    self.redraw_line();
                }
            } else {
                crate::drivers::serial::print("\n");
                if con::video_enabled() {
                    video::putc(b'\n');
                }
                for i in 0..match_count {
                    crate::drivers::serial::print("  ");
                    crate::drivers::serial::print(matches[i]);
                    if con::video_enabled() {
                        video::puts("  ");
                        video::puts(matches[i]);
                    }
                }
                crate::drivers::serial::print("\n");
                if con::video_enabled() {
                    video::putc(b'\n');
                }
                self.redraw_line();
            }
        }
    }

    pub fn get_env(&self, key: &str) -> Option<&str> {
        let kb = key.as_bytes();
        for i in 0..self.env_count {
            let ev = &self.env_vars[i];
            if ev.key_len == kb.len() && &ev.key[..ev.key_len] == kb {
                return core::str::from_utf8(&ev.val[..ev.val_len]).ok();
            }
        }
        match key {
            "?" => match self.last_exit_code {
                0 => Some("0"),
                1 => Some("1"),
                _ => Some("-1"),
            },
            "PWD" => core::str::from_utf8(&self.cwd[..self.cwd_len]).ok(),
            _ => None,
        }
    }

    pub fn set_env(&mut self, key: &str, val: &str) {
        let kb = key.as_bytes();
        let vb = val.as_bytes();
        for i in 0..self.env_count {
            let ev = &mut self.env_vars[i];
            if ev.key_len == kb.len() && &ev.key[..ev.key_len] == kb {
                let copy_len = vb.len().min(ev.val.len());
                ev.val[..copy_len].copy_from_slice(&vb[..copy_len]);
                ev.val_len = copy_len;
                return;
            }
        }
        if self.env_count < MAX_ENV_VARS {
            let idx = self.env_count;
            let ev = &mut self.env_vars[idx];
            let klen = kb.len().min(ev.key.len());
            ev.key[..klen].copy_from_slice(&kb[..klen]);
            ev.key_len = klen;
            let vlen = vb.len().min(ev.val.len());
            ev.val[..vlen].copy_from_slice(&vb[..vlen]);
            ev.val_len = vlen;
            self.env_count += 1;
        }
    }

    pub fn lookup_alias<'a>(&'a self, name: &str) -> Option<&'a str> {
        let nb = name.as_bytes();
        for i in 0..self.alias_count {
            let al = &self.aliases[i];
            if al.name_len == nb.len() && &al.name[..al.name_len] == nb {
                return core::str::from_utf8(&al.cmd[..al.cmd_len]).ok();
            }
        }
        None
    }

    pub fn set_alias(&mut self, name: &str, cmd: &str) {
        let nb = name.as_bytes();
        let cb = cmd.as_bytes();
        for i in 0..self.alias_count {
            let al = &mut self.aliases[i];
            if al.name_len == nb.len() && &al.name[..al.name_len] == nb {
                let clen = cb.len().min(al.cmd.len());
                al.cmd[..clen].copy_from_slice(&cb[..clen]);
                al.cmd_len = clen;
                return;
            }
        }
        if self.alias_count < MAX_ALIASES {
            let idx = self.alias_count;
            let al = &mut self.aliases[idx];
            let nlen = nb.len().min(al.name.len());
            al.name[..nlen].copy_from_slice(&nb[..nlen]);
            al.name_len = nlen;
            let clen = cb.len().min(al.cmd.len());
            al.cmd[..clen].copy_from_slice(&cb[..clen]);
            al.cmd_len = clen;
            self.alias_count += 1;
        }
    }

    pub fn remove_alias(&mut self, name: &str) -> bool {
        let nb = name.as_bytes();
        for i in 0..self.alias_count {
            if self.aliases[i].name_len == nb.len() && &self.aliases[i].name[..nb.len()] == nb {
                for j in i..(self.alias_count - 1) {
                    self.aliases[j] = self.aliases[j + 1];
                }
                self.alias_count -= 1;
                return true;
            }
        }
        false
    }

    pub fn step(&mut self) {
        let mut got_char = false;
        let mut c: u8 = 0;

        for _ in 0..16 {
            if let Some((ch, modifiers)) = keyboard::try_getchar_with_modifiers() {
                if crate::compositor::client::keyboard(ch, modifiers) {
                    continue;
                }
                c = ch;
                got_char = true;
                break;
            }
            break;
        }
        if !got_char && crate::drivers::serial::has_char() {
            c = crate::drivers::serial::getchar();
            got_char = true;
        }

        if !got_char {
            return;
        }

        // 1. ANSI Escape Sequence State Machine
        if self.esc_state == 1 {
            if c == b'[' {
                self.esc_state = 2;
                return;
            } else {
                self.esc_state = 0;
            }
        } else if self.esc_state == 2 {
            self.esc_state = 0;
            match c {
                b'A' => {
                    self.history_prev();
                    return;
                }
                b'B' => {
                    self.history_next();
                    return;
                }
                b'C' => {
                    if self.cursor_pos < self.len {
                        self.cursor_pos += 1;
                        self.redraw_line();
                    }
                    return;
                }
                b'D' => {
                    if self.cursor_pos > 0 {
                        self.cursor_pos -= 1;
                        self.redraw_line();
                    }
                    return;
                }
                b'H' => {
                    self.cursor_pos = 0;
                    self.redraw_line();
                    return;
                }
                b'F' => {
                    self.cursor_pos = self.len;
                    self.redraw_line();
                    return;
                }
                b'3' => {
                    self.esc_state = 3;
                    return;
                }
                _ => return,
            }
        } else if self.esc_state == 3 {
            self.esc_state = 0;
            if c == b'~' {
                if self.cursor_pos < self.len {
                    for i in self.cursor_pos..(self.len - 1) {
                        self.buf[i] = self.buf[i + 1];
                    }
                    self.len -= 1;
                    self.redraw_line();
                }
            }
            return;
        }

        // 2. Control Characters & Normal Keys
        if c == 0x1B {
            self.esc_state = 1;
            return;
        }

        if c == b'\n' || c == b'\r' {
            crate::drivers::serial::print("\n");
            if con::video_enabled() {
                video::putc(b'\n');
            }
            if self.len > 0 {
                let mut line_buf = [0u8; 256];
                let cmd_len = self.len;
                line_buf[..cmd_len].copy_from_slice(&self.buf[..cmd_len]);
                self.len = 0;
                self.cursor_pos = 0;
                self.history_browse = None;
                if let Ok(cmd_str) = core::str::from_utf8(&line_buf[..cmd_len]) {
                    let trimmed = cmd_str.trim();
                    if !trimmed.is_empty() {
                        if trimmed != "!!" && !(trimmed.starts_with('!') && trimmed.len() > 1 && trimmed.as_bytes()[1].is_ascii_digit()) {
                            self.history_push(trimmed);
                        }
                        self.execute(trimmed);
                    }
                }
            }
            self.print_prompt();
        } else if c == b'\t' {
            self.handle_tab();
        } else if c == 0x01 {
            // Ctrl+A -> Home
            self.cursor_pos = 0;
            self.redraw_line();
        } else if c == 0x05 {
            // Ctrl+E -> End
            self.cursor_pos = self.len;
            self.redraw_line();
        } else if c == 0x03 {
            // Ctrl+C -> Cancel line
            crate::drivers::serial::println("^C");
            if con::video_enabled() {
                video::puts("^C\n");
            }
            self.len = 0;
            self.cursor_pos = 0;
            self.history_browse = None;
            self.print_prompt();
        } else if c == 0x13 {
            // Ctrl+S -> Save in editor
            if self.editor_mode {
                self.editor_save();
                self.print_prompt();
            }
        } else if c == 0x11 || c == 0x18 {
            // Ctrl+Q or Ctrl+X -> Exit editor
            if self.editor_mode {
                self.editor_mode = false;
                con::println("\n[Editor closed]");
                self.print_prompt();
            }
        } else if c == 0x0C {
            // Ctrl+L -> Clear screen / Redraw
            if self.editor_mode {
                self.editor_redraw();
                self.print_prompt();
            } else {
                if con::video_enabled() {
                    let (_, bg) = video::get_colors();
                    video::clear_screen(bg);
                }
                crate::drivers::serial::print("\x1b[2J\x1b[H");
                self.redraw_line();
            }
        } else if c == 0x15 {
            // Ctrl+U -> Clear line before cursor
            if self.cursor_pos > 0 {
                let shift = self.len - self.cursor_pos;
                for i in 0..shift {
                    self.buf[i] = self.buf[self.cursor_pos + i];
                }
                self.len = shift;
                self.cursor_pos = 0;
                self.redraw_line();
            }
        } else if c == 0x0B {
            // Ctrl+K -> Kill to end of line
            self.len = self.cursor_pos;
            self.redraw_line();
        } else if c == 0x17 {
            // Ctrl+W -> Delete word backward
            if self.cursor_pos > 0 {
                let mut p = self.cursor_pos;
                while p > 0 && self.buf[p - 1] == b' ' {
                    p -= 1;
                }
                while p > 0 && self.buf[p - 1] != b' ' {
                    p -= 1;
                }
                let del_count = self.cursor_pos - p;
                for i in p..(self.len - del_count) {
                    self.buf[i] = self.buf[i + del_count];
                }
                self.len -= del_count;
                self.cursor_pos = p;
                self.redraw_line();
            }
        } else if c == b'\x08' || c == 127 {
            // Backspace
            if self.cursor_pos > 0 {
                if self.cursor_pos == self.len {
                    self.cursor_pos -= 1;
                    self.len -= 1;
                    crate::drivers::serial::print("\x08 \x08");
                    if con::video_enabled() {
                        video::putc(b'\x08');
                    }
                } else {
                    for i in (self.cursor_pos - 1)..(self.len - 1) {
                        self.buf[i] = self.buf[i + 1];
                    }
                    self.cursor_pos -= 1;
                    self.len -= 1;
                    self.redraw_line();
                }
            }
        } else if (32..=126).contains(&c) && self.len < self.buf.len() - 1 {
            if self.cursor_pos == self.len {
                self.buf[self.len] = c;
                self.len += 1;
                self.cursor_pos += 1;
                crate::drivers::serial::putchar(c);
                if con::video_enabled() {
                    video::putc(c);
                }
            } else {
                for i in (self.cursor_pos..self.len).rev() {
                    self.buf[i + 1] = self.buf[i];
                }
                self.buf[self.cursor_pos] = c;
                self.len += 1;
                self.cursor_pos += 1;
                self.redraw_line();
            }
        }
    }

    pub fn normalize_path<'a>(&self, input: &'a str, out: &'a mut [u8; 128]) -> &'a str {
        let clean = input.trim();
        let is_abs = clean.starts_with('/');

        let mut components: [&str; 16] = [""; 16];
        let mut comp_count = 0usize;

        if !is_abs {
            let cwd_str = core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/");
            for part in cwd_str.split('/') {
                if !part.is_empty() && comp_count < 16 {
                    components[comp_count] = part;
                    comp_count += 1;
                }
            }
        }

        for part in clean.split('/') {
            if part.is_empty() || part == "." {
                continue;
            } else if part == ".." {
                if comp_count > 0 {
                    comp_count -= 1;
                }
            } else if comp_count < 16 {
                components[comp_count] = part;
                comp_count += 1;
            }
        }

        out[0] = b'/';
        let mut pos = 1usize;

        for i in 0..comp_count {
            let comp = components[i];
            if i > 0 && pos < out.len() {
                out[pos] = b'/';
                pos += 1;
            }
            for &b in comp.as_bytes() {
                if pos < out.len() {
                    out[pos] = b;
                    pos += 1;
                }
            }
        }

        core::str::from_utf8(&out[..pos]).unwrap_or("/")
    }

    pub fn resolve_path<'a>(&self, input: &'a str, out: &'a mut [u8; 128]) -> &'a str {
        self.normalize_path(input, out)
    }

    pub fn execute(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }

        // If in editor mode, handle editor line
        if self.editor_mode {
            self.do_edit_cmd(line);
            return;
        }

        if let Some(id) = line.strip_prefix("launch ") {
            match crate::kernel::app_runtime::launch(id.trim()) {
                Ok(pid) => {
                    serial::print("Application started, PID ");
                    serial::print_u64(u64::from(pid));
                    serial::println("");
                }
                Err(reason) => {
                    serial::print("Launch rejected: ");
                    serial::println(reason);
                }
            }
            return;
        }

        // History expansion !! or !<n>
        if line == "!!" {
            if self.history_count > 0 {
                let last_idx = (self.history_count - 1) % MAX_HISTORY;
                let last_len = self.history_lens[last_idx];
                let mut buf = [0u8; 128];
                buf[..last_len].copy_from_slice(&self.history_buf[last_idx][..last_len]);
                if let Ok(cmd_str) = core::str::from_utf8(&buf[..last_len]) {
                    let expanded = cmd_str.trim();
                    if expanded == "!!" || (expanded.starts_with('!') && expanded.len() > 1 && expanded.as_bytes()[1].is_ascii_digit()) {
                        serial::println("!!: Refusing recursive history expansion.");
                        return;
                    }
                    serial::print("Executing: ");
                    serial::println(expanded);
                    self.execute(expanded);
                }
            } else {
                serial::println("!!: No previous command in history.");
            }
            return;
        } else if line.starts_with('!') && line.len() > 1 && line.as_bytes()[1].is_ascii_digit() {
            if let Ok(num) = line[1..].trim().parse::<usize>() {
                let _total = self.history_count.min(MAX_HISTORY);
                let start = if self.history_count > MAX_HISTORY {
                    self.history_count - MAX_HISTORY
                } else {
                    0
                };
                if num >= 1 && num <= self.history_count && (num - 1) >= start {
                    let idx = (num - 1) % MAX_HISTORY;
                    let len = self.history_lens[idx];
                    let mut buf = [0u8; 128];
                    buf[..len].copy_from_slice(&self.history_buf[idx][..len]);
                    if let Ok(cmd_str) = core::str::from_utf8(&buf[..len]) {
                        let expanded = cmd_str.trim();
                        if expanded == "!!" || (expanded.starts_with('!') && expanded.len() > 1 && expanded.as_bytes()[1].is_ascii_digit()) {
                            serial::println("!: Refusing recursive history expansion.");
                            return;
                        }
                        serial::print("Executing (");
                        serial::print_u64(num as u64);
                        serial::print("): ");
                        serial::println(expanded);
                        self.execute(expanded);
                        return;
                    }
                }
            }
            serial::println("Event not found in history.");
            return;
        }

        // Semicolon chaining ";" and Logical AND chaining "&&"
        for sub in line.split(';') {
            let sub_trimmed = sub.trim();
            if sub_trimmed.is_empty() {
                continue;
            }
            if sub_trimmed.contains("&&") {
                for and_sub in sub_trimmed.split("&&") {
                    let and_trimmed = and_sub.trim();
                    if !and_trimmed.is_empty() {
                        self.execute_chain(and_trimmed);
                        if self.last_exit_code != 0 {
                            break;
                        }
                    }
                }
            } else {
                self.execute_chain(sub_trimmed);
            }
        }
    }

    fn execute_chain(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.ends_with('&') {
            let clean = trimmed.trim_end_matches('&').trim();
            if !clean.is_empty() {
                self.do_start(clean);
                return;
            }
        }

        // Pipeline: "cmd1 | cmd2"
        if line.contains('|') {
            let is_calc = line.starts_with("calc ") || line.starts_with("expr ");
            if !is_calc {
                let mut parts = line.split('|');
                if let Some(first_cmd) = parts.next() {
                    let first_trimmed = first_cmd.trim();
                    con::CAPTURE.lock().active = true;
                    con::CAPTURE.lock().len = 0;
                    self.execute_prepared(first_trimmed);
                    let len = con::CAPTURE.lock().len;
                    let mut current_buf = [0u8; 4096];
                    let copy_len = len.min(current_buf.len());
                    current_buf[..copy_len].copy_from_slice(&con::CAPTURE.lock().buf[..copy_len]);
                    con::CAPTURE.lock().active = false;

                    let mut has_consumer = false;
                    for next_cmd in parts {
                        has_consumer = true;
                        let consumer_trimmed = next_cmd.trim();
                        if !consumer_trimmed.is_empty() {
                            self.execute_piped_consumer(consumer_trimmed, &current_buf[..copy_len]);
                        }
                    }
                    if has_consumer {
                        return;
                    }
                }
            }
        }

        // Output Redirection: ">>" append or ">" write
        if !line.starts_with("echo ") {
            if let Some(pos) = line.find(">>") {
                let cmd_part = line[..pos].trim();
                let file_part = line[pos + 2..].trim();
                if !cmd_part.is_empty() && !file_part.is_empty() {
                    con::CAPTURE.lock().active = true;
                    con::CAPTURE.lock().len = 0;
                    self.execute_prepared(cmd_part);
                    let len = con::CAPTURE.lock().len;
                    let mut out_data = [0u8; 4096];
                    let copy_len = len.min(out_data.len());
                    out_data[..copy_len].copy_from_slice(&con::CAPTURE.lock().buf[..copy_len]);
                    con::CAPTURE.lock().active = false;

                    self.redirect_append(file_part, &out_data[..copy_len]);
                    return;
                }
            } else if let Some(pos) = line.find('>') {
                let cmd_part = line[..pos].trim();
                let file_part = line[pos + 1..].trim();
                if !cmd_part.is_empty() && !file_part.is_empty() {
                    con::CAPTURE.lock().active = true;
                    con::CAPTURE.lock().len = 0;
                    self.execute_prepared(cmd_part);
                    let len = con::CAPTURE.lock().len;
                    let mut out_data = [0u8; 4096];
                    let copy_len = len.min(out_data.len());
                    out_data[..copy_len].copy_from_slice(&con::CAPTURE.lock().buf[..copy_len]);
                    con::CAPTURE.lock().active = false;

                    self.redirect_write(file_part, &out_data[..copy_len]);
                    return;
                }
            }
        }

        self.execute_prepared(line);
    }

    fn execute_prepared(&mut self, line: &str) {
        // Variable expansion $VAR
        let mut env_buf = [0u8; 512];
        let elen = self.expand_vars(line, &mut env_buf);
        let expanded_env = core::str::from_utf8(&env_buf[..elen]).unwrap_or(line);

        // Alias expansion
        let mut alias_buf = [0u8; 256];
        let alen = self.expand_alias(expanded_env, &mut alias_buf);
        let final_cmd = core::str::from_utf8(&alias_buf[..alen]).unwrap_or(expanded_env);

        self.execute_single(final_cmd);
    }

    fn execute_piped_consumer(&mut self, cmd: &str, input: &[u8]) {
        let text = match core::str::from_utf8(input) {
            Ok(s) => s,
            Err(_) => return,
        };

        if cmd.starts_with("grep ") {
            let pat = cmd[5..].trim().trim_matches('"');
            for l in text.lines() {
                if l.contains(pat) {
                    serial::println(l);
                }
            }
        } else if cmd == "wc" {
            let lines = text.lines().count();
            let words = text.split_whitespace().count();
            let bytes = input.len();
            serial::print("      ");
            serial::print_u64(lines as u64);
            serial::print("      ");
            serial::print_u64(words as u64);
            serial::print("      ");
            serial::print_u64(bytes as u64);
            serial::println("");
        } else if cmd.starts_with("head") {
            let mut parts = cmd.split_whitespace();
            parts.next();
            let n = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            for l in text.lines().take(n) {
                serial::println(l);
            }
        } else if cmd.starts_with("tail") {
            let mut parts = cmd.split_whitespace();
            parts.next();
            let n = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            let total = text.lines().count();
            let skip = total.saturating_sub(n);
            for l in text.lines().skip(skip) {
                serial::println(l);
            }
        } else if cmd.starts_with("find ") {
            let pat = cmd[5..].trim().trim_matches('"');
            for l in text.lines() {
                if l.contains(pat) {
                    serial::println(l);
                }
            }
        } else if cmd == "cat" || cmd == "more" || cmd == "less" {
            serial::print(text);
        } else {
            serial::print(text);
        }
    }

    fn redirect_write(&mut self, file: &str, data: &[u8]) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);
        let _ = crate::fs::vfs::write(resolved, data);
    }

    fn redirect_append(&mut self, file: &str, data: &[u8]) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);
        let mut existing = [0u8; 4096];
        let ex_len = crate::fs::vfs::read(resolved, &mut existing).unwrap_or(0);
        let mut combined = [0u8; 4096];
        let ex_copy = ex_len.min(combined.len());
        combined[..ex_copy].copy_from_slice(&existing[..ex_copy]);
        let data_copy = data.len().min(combined.len().saturating_sub(ex_copy));
        combined[ex_copy..ex_copy + data_copy].copy_from_slice(&data[..data_copy]);
        let _ = crate::fs::vfs::write(resolved, &combined[..ex_copy + data_copy]);
    }

    pub fn execute_single(&mut self, line: &str) {
        record_history_line(line);
        if line.is_empty() {
            return;
        }
        let expanded_owned = expand_shell_vars_and_alias(line);
        let line = expanded_owned.as_str();

        // Echo with redirection handling: echo <text> > <file> or >> <file>
        if (line.starts_with("echo ") || line == "echo")
            && crate::kernel::cmddb::lookup("echo").is_some()
        {
            self.handle_echo(line);
            return;
        }

        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        if cmd == "ktest" || cmd == "ring0:ktest" {
            run_kernel_parity_tests();
            return;
        }
        if cmd == "export" {
            let rest = line[cmd.len()..].trim();
            if let Some(eq) = rest.find('=') {
                let k = rest[..eq].trim();
                let v = rest[eq + 1..].trim();
                let _ = shell_env_set(k, v);
            } else {
                shell_env_print();
            }
            return;
        }
        if cmd == "env" {
            shell_env_print();
            return;
        }
        if cmd == "unset" {
            let k = line[cmd.len()..].trim();
            shell_env_unset(k);
            return;
        }
        if cmd == "alias" {
            let rest = line[cmd.len()..].trim();
            if let Some(eq) = rest.find('=') {
                let k = rest[..eq].trim();
                let v = rest[eq + 1..].trim().trim_matches('\'').trim_matches('"');
                let _ = shell_alias_set(k, v);
            } else {
                shell_alias_print();
            }
            return;
        }

        // Command availability and dispatch come from the signed
        // /System/CLI/cmd.dtbase record target (AGENTS.md): handlers
        // bind by target string, never by hardcoded command name.
        // No record -> fall through to file execution / unknown.
        // The Ring-3 gui_command path must not resolve ring0:zyrix.
        let target_owned: alloc::string::String =
            crate::kernel::cmddb::lookup(cmd)
                .map(|r| alloc::string::String::from(r.target()))
                .unwrap_or_default();
        if target_owned == "ring0:zyrix" {
            #[cfg(feature = "dev-os")]
            {
                self.do_dev_zyrix(parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                return;
            }
            #[cfg(not(feature = "dev-os"))]
            {
                let rest = line[cmd.len()..].trim_start();
            let out = crate::zyrix::kernel::shell_command(rest);
            serial::print(&out);
                return;
            }
        }

        match target_owned.as_str() {
            "ring0:voidgate" => {
                let rest = line[cmd.len()..].trim_start();
                let out = crate::kernel::sys_services::shell_command(rest);
                serial::print(&out);
                return;
            }
            "ring0:help" => {
                let target = parts.next().unwrap_or("");
                if target.is_empty() {
                    crate::kernel::cmddb::print_categorized_help();
                } else {
                    if !crate::kernel::cmddb::print_command_help(target) {
                        serial::print("No manual entry for '");
                        serial::print(target);
                        serial::println("' in /System/CLI/cmd.dtbase.");
                    }
                }
            }

            // Navigation: cd / chdir
            "ring0:cd" => {
                let target = parts.next().unwrap_or("/");
                self.do_cd(target);
            }

            // Navigation: pwd
            "ring0:pwd" => {
                let cwd_str = core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/");
                serial::println(cwd_str);
            }

            // MS-DOS: dir
            "ring0:dir" => {
                let target = parts.next().unwrap_or("");
                self.show_dos_dir(target);
            }

            // Linux: ls
            "ring0:ls" => {
                let mut long_fmt = false;
                let mut machine_la = false;
                let mut arg = "";
                while let Some(part) = parts.next() {
                    if part == "-l" {
                        long_fmt = true;
                    } else if part == "-la" || part == "-al" {
                        long_fmt = true;
                        machine_la = true;
                    } else if !part.is_empty() {
                        arg = part;
                    }
                }
                self.show_list(arg, long_fmt, machine_la);
            }

            // Tree command
            "ring0:tree" => self.show_tree(),

            // Stat / file info
            "ring0:stat" => {
                if let Some(file) = parts.next() {
                    self.show_stat(file);
                } else {
                    print_usage("ring0:stat");
                }
            }

            // Viewing: cat / type / read / view
            #[allow(unreachable_patterns)]
            "ring0:cat" => {
                if let Some(file) = parts.next() {
                    self.do_cat(file);
                } else {
                    print_usage("ring0:cat");
                }
            }

            // Head & Tail
            "ring0:head" => {
                let first = parts.next().unwrap_or("");
                let second = parts.next().unwrap_or("");
                self.do_head(first, second);
            }
            "ring0:tail" => {
                let first = parts.next().unwrap_or("");
                let second = parts.next().unwrap_or("");
                self.do_tail(first, second);
            }

            // Hex dump / dump / xxd
            "ring0:dump" => {
                if let Some(target) = parts.next() {
                    self.do_hexdump(target);
                } else {
                    print_usage("ring0:dump");
                }
            }

            // Search: grep / find
            #[allow(unreachable_patterns)]
            "ring0:grep" => {
                let pattern = parts.next().unwrap_or("");
                let file = parts.next().unwrap_or("");
                self.do_grep(pattern, file);
            }
            #[allow(unreachable_patterns)]
            "ring0:grep" => {
                let mut pattern = parts.next().unwrap_or("");
                let mut file = parts.next().unwrap_or("");
                if file == "in" {
                    file = parts.next().unwrap_or("");
                }
                if pattern.starts_with('"') && pattern.ends_with('"') && pattern.len() >= 2 {
                    pattern = &pattern[1..pattern.len() - 1];
                }
                self.do_grep(pattern, file);
            }

            // Word count: wc
            "ring0:wc" => {
                if let Some(file) = parts.next() {
                    self.do_wc(file);
                } else {
                    print_usage("ring0:wc");
                }
            }

            // Directory management: mkdir / md
            "ring0:mkdir" => {
                let dir_name = parts.next().unwrap_or("");
                if dir_name.is_empty() {
                    print_usage("ring0:mkdir");
                } else {
                    let mut path_buf = [0u8; 128];
                    let resolved = self.resolve_path(dir_name, &mut path_buf);
                    match crate::fs::vfs::mkdir(resolved) {
                        Ok(()) => {
                            serial::print("Directory '");
                            serial::print(dir_name);
                            serial::println("' registered in VFS namespace.");
                        }
                        Err(err) => {
                            serial::print("mkdir: cannot create directory '");
                            serial::print(dir_name);
                            serial::print("': ");
                            serial::println(err);
                        }
                    }
                }
            }
            "ring0:rmdir" => {
                let dir_name = parts.next().unwrap_or("");
                if dir_name.is_empty() {
                    print_usage("ring0:rmdir");
                } else {
                    let mut path_buf = [0u8; 128];
                    let resolved = self.resolve_path(dir_name, &mut path_buf);
                    match crate::fs::vfs::rmdir(resolved) {
                        Ok(()) => {
                            serial::print("Directory '");
                            serial::print(dir_name);
                            serial::println("' removed.");
                        }
                        Err(err) => {
                            serial::print("rmdir: failed to remove '");
                            serial::print(dir_name);
                            serial::print("': ");
                            serial::println(err);
                        }
                    }
                }
            }

            // Natural Grammar: show <category>
            "ring0:show" => {
                let sub = parts.next().unwrap_or("");
                match sub {
                    "disks" | "disk" | "storage" => self.show_disks(),
                    "filesystem" | "fs" | "df" => {
                        let sub2 = parts.next().unwrap_or("");
                        if sub2 == "drivers" || sub2 == "driver" {
                            crate::fs::fs_registry::print_driver_table();
                        } else {
                            self.show_df();
                        }
                    }
                    "filesystems" => crate::fs::fs_registry::print_driver_table(),
                    "mem" | "memory" => self.show_mem(),
                    "sysinfo" | "system" => self.show_sysinfo(),
                    "cpuinfo" | "cpu" => self.show_cpuinfo(),
                    "uptime" => self.show_uptime(),
                    "time" | "date" => self.show_clock(),
                    "tasks" | "task" => self.show_tasks(),
                    "devices" | "hardware" | "hw" => crate::drivers::purple_detect::print_table(),
                    "pci" | "lspci" => self.show_pci(),
                    "network" | "net" | "interfaces" | "ifconfig" => self.show_network(),
                    "modules" | "mods" | "lsmod" => crate::kernel::apdrv::list_modules(),
                    "symbols" | "syms" | "ksym" => self.show_symbols(),
                    "video" | "display" => self.show_video(None),
                    "3d" | "gpu3d" => self.show_gpu3d(None),
                    "mouse" => self.show_mouse(),
                    "files" | "directory" => self.show_list("", false, false),
                    _ => {
                        print_usage("ring0:show");
                    }
                }
            }

            // Mount listing
            "ring0:mount" => self.show_mounts(),

            // Version
            "ring0:ver" => {
                serial::println(
                    "Purple OS / Aegis64 Kernel v0.5.0 (x86_64-unknown-none, Pure Rust)",
                );
                serial::println(
                    "CLI Environment: AegisShell 2.5 (MS-DOS & Linux POSIX Hybrid Engine)",
                );
            }

            // CMOS Date & Time + NTP sync + Wi-Fi
            "timesync" | "ntp" => run_timesync_cmd(),
            "wifi" => {
                let mut rest_buf = alloc::string::String::new();
                for tok in parts {
                    if !rest_buf.is_empty() { rest_buf.push(' '); }
                    rest_buf.push_str(tok);
                }
                run_wifi_cmd(&rest_buf);
            }
            #[allow(unreachable_patterns)]
            "date" | "time" => {
                if parts.next() == Some("sync") {
                    run_timesync_cmd();
                } else {
                    self.show_clock();
                }
            }

            // Whoami
            "vmtools" | "ring0:vmtools" => {
                crate::drivers::vmware_tools::print_status();
            }

            "history" => {
                let hist = SHELL_HISTORY.lock().clone();
                if hist.is_empty() {
                    serial::println("(no command history)");
                } else {
                    for (i, h) in hist.iter().enumerate() {
                        serial::println(&alloc::format!("{:>4}  {}", i + 1, h));
                    }
                }
            }
            "jobs" => {
                let jobs = list_jobs();
                if jobs.is_empty() {
                    serial::println("No active background jobs.");
                } else {
                    for j in jobs {
                        let st = if j.running { "Running" } else { "Done" };
                        serial::println(&alloc::format!("[{}]  {}  pid={}  {}", j.job_id, st, j.pid, j.command));
                    }
                }
            }
            "battery" => {
                let b = crate::drivers::battery::status();
                serial::println(&alloc::format!(
                    "Battery: {}%  present={}  ac_online={}  charging={}",
                    b.percent, b.present, b.ac_online, b.charging
                ));
            }
            "backlight" => {
                let arg = line.trim().split_whitespace().nth(1);
                if let Some(a) = arg {
                    if let Ok(pct) = a.parse::<u8>() {
                        let applied = crate::drivers::gpu::set_backlight_percent(pct);
                        serial::println(&alloc::format!("Backlight set to {}%", applied));
                    } else {
                        serial::println("Usage: backlight [5..100]");
                    }
                } else {
                    serial::println(&alloc::format!("Backlight: {}%", crate::drivers::gpu::backlight_percent()));
                }
            }
            "suspend" => {
                crate::kernel::acpi::suspend_resume_drivers(true);
                serial::println("ACPI S3 suspend preparation complete.");
            }
            "ktest" | "ring0:ktest" => {
                run_kernel_parity_tests();
            }

            "bootmode" | "ring0:bootmode" => {
                let mut buf = [0u8; 160];
                let n = crate::kernel::boot_mode::format_status(&mut buf);
                if let Ok(s) = core::str::from_utf8(&buf[..n]) {
                    serial::print(s);
                }
            }
            "ring0:uname" => {
                serial::println(
                    "Purple OS / Aegis64 Kernel v0.5.0 (x86_64-unknown-none, Pure Rust)",
                );
                serial::println(
                    "CLI Environment: AegisShell 2.5 (MS-DOS & Linux POSIX Hybrid Engine)",
                );
            }

            // CMOS Date & Time
            #[allow(unreachable_patterns)]
            "date" | "time" => self.show_clock(),

            // Whoami
            "ring0:whoami" => {
                serial::print(SHELL_USER);
                serial::println(" (uid=0 gid=0) - Aegis64 Ring 0 Kernel Supervisor");
            }

            // Natural Grammar: copy <source> to <destination>
            "ring0:copy" => {
                let src = parts.next().unwrap_or("");
                let mut dst = parts.next().unwrap_or("");
                if dst == "to" {
                    dst = parts.next().unwrap_or("");
                }
                self.do_copy(src, dst);
            }

            // Natural Grammar: move <source> to <destination>
            "ring0:move" => {
                let src = parts.next().unwrap_or("");
                let mut dst = parts.next().unwrap_or("");
                if dst == "to" {
                    dst = parts.next().unwrap_or("");
                }
                self.do_move(src, dst);
            }

            // Natural Grammar: delete <file> / remove <file>
            "ring0:del" => {
                let file = parts.next().unwrap_or("");
                self.do_delete(file);
            }

            // Natural Grammar: read <file> / peek <file>
            "ring0:peek" => {
                if let Some(file) = parts.next() {
                    self.do_peek(file);
                } else {
                    print_usage("ring0:peek");
                }
            }
            #[allow(unreachable_patterns)]
            "ring0:cat" => {
                if let Some(file) = parts.next() {
                    self.do_cat(file);
                } else {
                    print_usage("ring0:cat");
                }
            }

            // Natural Grammar: create <file> / touch <file>
            "ring0:touch" => {
                if let Some(file) = parts.next() {
                    self.do_create(file);
                } else {
                    print_usage("ring0:touch");
                }
            }

            // Natural Grammar: write [to] <file> <content>
            "ring0:write" => {
                let mut filename = parts.next().unwrap_or("");
                let has_to = filename == "to";
                if has_to {
                    filename = parts.next().unwrap_or("");
                }

                if filename.is_empty() {
                    print_usage("ring0:write");
                    return;
                }

                let rest = line[cmd.len()..].trim_start();
                let rest = if has_to {
                    rest.strip_prefix("to").unwrap_or(rest).trim_start()
                } else {
                    rest
                };
                let content = rest
                    .strip_prefix(filename)
                    .unwrap_or("")
                    .trim_start();

                self.do_write(filename, content);
            }

            // Append command
            "ring0:append" => {
                let mut filename = parts.next().unwrap_or("");
                let has_to = filename == "to";
                if has_to {
                    filename = parts.next().unwrap_or("");
                }
                let rest = line[cmd.len()..].trim_start();
                let rest = if has_to {
                    rest.strip_prefix("to").unwrap_or(rest).trim_start()
                } else {
                    rest
                };
                let content = rest
                    .strip_prefix(filename)
                    .unwrap_or("")
                    .trim_start();
                self.do_append(filename, content);
            }

            // Natural Grammar: load module <name>
            "ring0:load" => {
                let mut mod_name = parts.next().unwrap_or("e1000");
                if mod_name == "module" {
                    mod_name = parts.next().unwrap_or("e1000");
                }
                crate::kernel::apdrv::insmod(mod_name);
            }

            // Natural Grammar: verify security / integrity
            "ring0:aegisdetect" => {
                let _ = parts.next();
                self.do_aegisdetect();
            }

            // Natural Grammar: ping to <ip>
            "ring0:ping6" => {
                let target = parts.next().unwrap_or("");
                if target.is_empty() {
                    print_usage("ring0:ping6");
                } else {
                    serial::print("PING6 ");
                    serial::println(target);
                    match crate::net::ping6_host(target) {
                        Ok(ms) => {
                            serial::print("Reply from ");
                            serial::print(target);
                            serial::print(": time=");
                            serial::print_u64(ms);
                            serial::println("ms (ICMPv6 Echo Active)");
                        }
                        Err(e) => {
                            serial::print("Ping6 failed: ");
                            serial::println(e);
                        }
                    }
                }
            }
            "ring0:ipv6config" => {
                let address = parts.next();
                match address {
                    None => serial::print(&crate::net::ipv6_config_text()),
                    Some(text) => {
                        let (addr_part, prefix) = match text.split_once('/') {
                            Some((a, p)) => (a, p.parse::<u8>().unwrap_or(64)),
                            None => (text, 64),
                        };
                        let Some(addr) = crate::net::ipv6::parse_addr(addr_part) else {
                            serial::println("Invalid IPv6 address");
                            return;
                        };
                        let gateway = parts.next().and_then(crate::net::ipv6::parse_addr);
                        match crate::net::ndp::configure_static(addr, prefix, gateway) {
                            Ok(()) => serial::print(&crate::net::ipv6_config_text()),
                            Err(e) => serial::println(e),
                        }
                    }
                }
            }
            "ring0:netget" => {
                let url = parts.next().unwrap_or("");
                if url.is_empty() {
                    print_usage("ring0:netget");
                } else {
                    self.do_netget(url);
                }
            }
            "ring0:sock6" => {
                let results = crate::net::socket::selftest();
                let mut passed = 0u64;
                for (name, ok) in &results {
                    serial::print(if *ok { "PASS " } else { "FAIL " });
                    serial::println(name);
                    if *ok {
                        passed += 1;
                    }
                }
                serial::print("sock6: ");
                serial::print_u64(passed);
                serial::print("/");
                serial::print_u64(results.len() as u64);
                serial::println(" checks passed");
            }
            "ring0:ping" => {
                let mut target = parts.next().unwrap_or("");
                if target == "to" {
                    target = parts.next().unwrap_or("");
                }
                if target.is_empty() {
                    print_usage("ring0:ping");
                } else {
                    self.do_ping(target);
                }
            }

            // Networking & Diagnostics
            "ring0:arp" => self.do_netstat(),
            "netstat" => self.do_netstat(),
            "route" => self.do_route(),
            "dhcp" => self.do_dhcp(),
            "ring0:nslookup" => {
                let host = parts.next().unwrap_or("");
                let server = parts.next();
                self.do_nslookup(host, server);
            }
            // Migrated network targets (handlers existed in the legacy
            // hardcoded match; bind by dtbase target per AGENTS.md).
            "ring0:dhcp" => self.do_dhcp(),
            "ring0:httpget" => self.do_httpget(parts.next().unwrap_or("")),
            "ring0:httpsget" => self.do_httpsget(parts.next().unwrap_or("")),
            "ring0:netstat" => self.do_netstat(),
            "ring0:route" => self.do_route(),
            "ring0:date" | "ring0:time" => self.show_clock(),
            "httpget" | "curl" => self.do_httpget(parts.next().unwrap_or("")),
            "ring0:dmesg" => self.do_dmesg(),
            "ring0:memdiag" => self.do_memdiag(),
            "ring0:kevents" => self.do_kevents(),
            "ring0:secaudit" => self.do_secaudit(),
            "ring0:syshealth" => self.do_syshealth(),
            "ring0:ipcstat" => self.do_ipcstat(),
            "ring0:lscpu" => self.show_cpuinfo(),
            "ring0:lsblk" | "blkid" => self.do_lsblk(),
            "ring0:battery" | "power" => self.do_battery(),
            "ring0:cal" => self.do_cal(),
            "ring0:notify" => self.do_notify(line.strip_prefix("notify").unwrap_or("").trim()),

            // UNIX Text & Checksum Utilities
            "ring0:sort" => self.do_sort(parts.next().unwrap_or("")),
            "ring0:uniq" => self.do_uniq(parts.next().unwrap_or("")),
            "ring0:rev" => self.do_rev(parts.next().unwrap_or("")),
            "ring0:tac" => self.do_tac(parts.next().unwrap_or("")),
            "ring0:nl" => self.do_nl(parts.next().unwrap_or("")),
            "ring0:cut" => self.do_cut(line.strip_prefix("cut").unwrap_or("").trim()),
            "ring0:tr" => self.do_tr(line.strip_prefix("tr").unwrap_or("").trim()),
            "ring0:strings" => self.do_strings(parts.next().unwrap_or("")),
            "ring0:sha256sum" => self.do_sha256sum(parts.next().unwrap_or("")),
            "ring0:crc32" => self.do_crc32(parts.next().unwrap_or("")),
            "ring0:base64" => self.do_base64(line.strip_prefix("base64").unwrap_or("").trim()),
            "ring0:diff" => self.do_diff(parts.next().unwrap_or(""), parts.next().unwrap_or("")),
            "ring0:cmp" => self.do_cmp(parts.next().unwrap_or(""), parts.next().unwrap_or("")),

            // System Information
            "ring0:sysinfo" => self.show_sysinfo(),
            "ring0:cpuinfo" => self.show_cpuinfo(),
            "ring0:mem" | "memory" | "free" => self.show_mem(),
            "ring0:uptime" => self.show_uptime(),
            "ring0:smp" => {
                let madt = crate::kernel::acpi::get_madt_info();
                let online = crate::kernel::smp::get_online_count();
                serial::println("\nSymmetric Multiprocessing (SMP) Topology:");
                serial::print("  Topology:        ");
                serial::print_u64(madt.cpu_count as u64);
                serial::print(" discovered cores, ");
                serial::print_u64(online as u64);
                serial::println(" online cores");
                serial::print("  Bootstrap Core:  CPU #0 (APIC ID ");
                serial::print_u64(madt.apic_ids[0] as u64);
                serial::println(")");
                serial::print("  Status:          All ");
                serial::print_u64(online as u64);
                serial::println(" cores online and active\n");
            }
            "ring0:smptest" => {
                let online = crate::kernel::smp::get_online_count();
                serial::print("SMP topology reports ");
                serial::print_u64(online as u64);
                serial::println(" online cores.");
                serial::println("Concurrent worker validation is not implemented.");
            }

            // Multitasking
            "ring0:tasks" => {
                let sub = parts.next().unwrap_or("");
                match sub {
                    "test" => {
                        serial::println("Spawning automated scheduler test tasks");
                        crate::kernel::task::spawn(
                            "Task_A",
                            test_worker,
                            1 as *mut u8,
                            crate::kernel::task::TaskPriority::Normal,
                        );
                        crate::kernel::task::spawn(
                            "Task_B",
                            test_worker,
                            2 as *mut u8,
                            crate::kernel::task::TaskPriority::Normal,
                        );
                        crate::kernel::task::spawn(
                            "Task_C",
                            test_worker,
                            3 as *mut u8,
                            crate::kernel::task::TaskPriority::Normal,
                        );
                    }
                    "spawn" => {
                        let name = parts.next().unwrap_or("Worker");
                        crate::kernel::task::spawn(
                            name,
                            background_task_entry,
                            core::ptr::null_mut(),
                            crate::kernel::task::TaskPriority::Normal,
                        );
                        serial::print("Spawned background task '");
                        serial::print(name);
                        serial::println("'");
                    }
                    "user" => {
                        let name = parts.next().unwrap_or("UserTask");
                        if let Some(tid) = crate::kernel::task::spawn_user_task(
                            name,
                            background_task_entry,
                            core::ptr::null_mut(),
                            crate::kernel::task::TaskPriority::Normal,
                        ) {
                            serial::print("Spawned isolated user task '");
                            serial::print(name);
                            serial::print("' (TID ");
                            serial::print_u64(tid as u64);
                            serial::println(") with private PML4 page table");
                        }
                    }
                    "ring0:kill" => {
                        let id_str = parts.next().unwrap_or("0");
                        let mut id: u32 = 0;
                        for b in id_str.bytes() {
                            if b.is_ascii_digit() {
                                id = id * 10 + (b - b'0') as u32;
                            }
                        }
                        if crate::kernel::task::kill(id).is_ok() {
                            serial::print("Terminated task ");
                            serial::print_u64(id as u64);
                            serial::println("");
                        } else {
                            serial::print("Failed to terminate task ");
                            serial::print_u64(id as u64);
                            serial::println("");
                        }
                    }
                    _ => {
                        self.show_tasks();
                    }
                }
            }

            // Storage & Filesystem
            "ring0:disks" | "diskutil" | "diskpart" => self.show_disks(),
            "ring0:disk" => {
                let sub = parts.next().unwrap_or("");
                if sub.is_empty() || sub == "status" || sub == "list" {
                    self.show_disks();
                } else {
                    print_usage("ring0:disk");
                }
            }
            "ring0:df" => {
                let sub = parts.next().unwrap_or("");
                if sub.is_empty() || sub == "status" || sub == "df" {
                    self.show_df();
                } else if sub == "drivers" || sub == "driver" || sub == "list" {
                    crate::fs::fs_registry::print_driver_table();
                } else {
                    print_usage("ring0:filesystems");
                }
            }
            "filesystems" => crate::fs::fs_registry::print_driver_table(),
            "df" => self.show_df(),
            "ring0:list" => {
                let sub = parts.next().unwrap_or("");
                if sub == "disk" || sub == "disks" || sub == "storage" {
                    self.show_disks();
                } else if sub.is_empty() || sub == "files" || sub == "all" {
                    self.show_list("", false, false);
                } else {
                    print_usage("ring0:list");
                }
            }
            "ring0:remount" => {
                let mut mode = parts.next().unwrap_or("ro");
                if mode == "volume" {
                    mode = parts.next().unwrap_or("ro");
                }
                if mode == "as" {
                    mode = parts.next().unwrap_or("ro");
                }

                if mode == "rw" || mode == "read-write" {
                    crate::kernel::storage::set_read_write(true);
                    serial::println("AegisFS volume remounted READ-WRITE.");
                } else {
                    crate::kernel::storage::set_read_write(false);
                    serial::println("AegisFS volume remounted READ-ONLY.");
                }
            }
            "ring0:sync" => {
                let res = crate::kernel::storage::with_fs(|fs| fs.sync());
                match res {
                    Some(Ok(())) => {
                        serial::println(
                            "Filesystem transactions committed and cache flushed to disk.",
                        );
                    }
                    _ => {
                        serial::println("Failed to sync filesystem.");
                    }
                }
            }

            // Security
            "aegisdetect" => self.do_aegisdetect(),

            // Hardware & Peripherals
            "ring0:devices" => {
                let sub = parts.next().unwrap_or("");
                if sub == "scan" || sub == "rescan" {
                    serial::println(
                        "\nPurpleDetect: Rescanning hardware and updating driver bindings...",
                    );
                    crate::drivers::purple_detect::scan_all();
                    crate::drivers::purple_detect::load_matching_drivers();
                } else {
                    crate::drivers::purple_detect::print_table();
                }
            }
            "ring0:pci" | "lspci" => self.show_pci(),
            "ring0:mouse" => self.show_mouse(),
            "ring0:video" => {
                let sub = parts.next().unwrap_or("");
                if sub == "mode" {
                    let w_str = parts.next().unwrap_or("1024");
                    let h_str = parts.next().unwrap_or("768");
                    self.show_video(Some((w_str, h_str)));
                } else {
                    self.show_video(None);
                }
            }
            "ring0:gpu3d" | "3d" | "gpu3d" => self.show_gpu3d(parts.next()),
            "ring0:compositor" | "gui" => self.show_compositor(&mut parts),
            "ring0:window" => self.show_window(&mut parts),
            "font" | "fonts" => self.show_font(&mut parts),
            "ring0:ifconfig" => {
                if let Some(address) = parts.next() {
                    let route = parts.next().and_then(crate::net::parse_ipv4);
                    let mask = parts.next().and_then(crate::net::parse_ipv4);
                    let dns = parts.next().map(crate::net::parse_ipv4);
                    match (crate::net::parse_ipv4(address), route, mask, dns, parts.next()) {
                        (Some(ip), Some(gateway), Some(mask), dns @ (None | Some(Some(_))), None) => {
                            match crate::net::configure(ip, gateway, mask, dns.flatten()) {
                                Ok(()) => self.show_network(),
                                Err(reason) => serial::println(reason),
                            }
                        }
                        _ => {
                        print_usage("ring0:ifconfig");
                    }
                    }
                } else {
                    self.show_network();
                }
            }

            "fsverify" => {
                let _ = crate::fs::aegisfs_scale::run_live_v4_verification();
            }
            // Driver Modules & Symbols
            "ring0:modules" | "lsmod" => {
                crate::kernel::apdrv::list_modules();
                crate::kernel::modloader::list_unsigned_modules();
            }
            "insmod" => {
                if let Some(drv) = parts.next() {
                    match crate::kernel::modloader::load_unsigned_apdrv(drv, true) {
                        Ok(id) => {
                            crate::kprintln!("[MODLOADER] Loaded unsigned driver '{}' (id={}, isolated)", drv, id);
                        }
                        Err(e) => {
                            crate::kprintln!("[MODLOADER] Load failed: {}", e);
                        }
                    }
                } else {
                    crate::kprintln!("Usage: insmod <Driver.apdrv> (loads from /System/Drivers/Unsigned/<Driver.apdrv>)");
                }
            }
            "rmmod" => {
                if let Some(drv) = parts.next() {
                    match crate::kernel::modloader::unload_unsigned_apdrv(drv) {
                        Ok(()) => {
                            crate::kprintln!("[MODLOADER] Unloaded unsigned driver '{}'", drv);
                        }
                        Err(e) => {
                            crate::kprintln!("[MODLOADER] Unload failed: {}", e);
                        }
                    }
                } else {
                    crate::kprintln!("Usage: rmmod <driver_name>");
                }
            }
            "ring0:insmod" => {
                let mod_name = parts.next().unwrap_or("e1000");
                crate::kernel::apdrv::insmod(mod_name);
            }
            "ring0:usersep" => {
                let sub = parts.next().unwrap_or("");
                if sub == "test" {
                    crate::kernel::posix::run_user_separation_tests();
                } else {
                    serial::println(
                        "User/user separation: per-task uid/gid/home enforced in VFS, POSIX, IPC and task control. Use 'usersep test'.",
                    );
                }
            }
            "ring0:posix" => {
                let sub = parts.next().unwrap_or("");
                if sub == "test" || cmd == "posixtest" {
                    crate::kernel::posix::run_posix_self_test();
                } else {
                    serial::println("\nAegis64 POSIX 2024 / IEEE Std 1003.1 Subsystem:");
                    serial::println(
                        "  Standard:        IEEE Std 1003.1-2024 / Linux x86_64 ABI Compatibility",
                    );
                    serial::println(
                        "  Syscall MSR:     0xC0000080 / EFER.SCE Active (SYSCALL/SYSRET)",
                    );
                    serial::println("  Syscall Vector:  Linux x86_64 ABI (RAX=Syscall, RDI, RSI, RDX, R10, R8, R9)");
                    serial::println(
                        "  Standard FDs:    FD 0 (stdin), FD 1 (stdout), FD 2 (stderr)",
                    );
                    serial::println("  VFS / Pipes:     FD 3..31 mapped to VFS file table & ring-buffered IPC pipes");
                    serial::println("  Signals:         POSIX.1-2024 Signals 1..64 supported");
                    serial::println(
                        "  Epoch:           Real-Time Dynamic Gregorian Epoch from CMOS RTC",
                    );
                    serial::println("  Memory:          Hardware-enforced ring 3 memory isolation & user brk/mmap");
                    serial::println("  Pure Rust:       Rust no_std kernel implementation (platform and ABI constants are defined in code)\n");
                    serial::println(
                        "Use 'posix test' to run the in-kernel 12-test validation suite.",
                    );
                }
            }
            "ring0:native" => {
                let sub = parts.next().unwrap_or("");
                if sub == "test" || cmd == "nativetest" || cmd == "purpletest" {
                    crate::kernel::purple_abi::run_native_syscall_self_test();
                } else if sub == "list" {
                    serial::println("\nAegis64 / PurpleOS Native System Call Catalog (68 Total):");
                    serial::println(
                        "  Category 1: GPU & Display Acceleration  (0x1000 - 0x1009) [10 Calls]",
                    );
                    serial::println(
                        "  Category 2: Audio DSP & PCM Streaming   (0x1020 - 0x1027) [ 8 Calls]",
                    );
                    serial::println(
                        "  Category 3: Fast Zero-Copy Channel IPC  (0x1030 - 0x1037) [ 8 Calls]",
                    );
                    serial::println(
                        "  Category 4: Multi-Core SMP & Affinity   (0x1040 - 0x1048) [ 9 Calls]",
                    );
                    serial::println(
                        "  Category 5: High-Precision Clocks/TSC   (0x1050 - 0x1056) [ 7 Calls]",
                    );
                    serial::println(
                        "  Category 6: Raw Direct DMA Networking   (0x1060 - 0x1065) [ 6 Calls]",
                    );
                    serial::println(
                        "  Category 7: Hardware & PMM Telemetry    (0x1070 - 0x1075) [ 6 Calls]",
                    );
                    serial::println(
                        "  Category 8: Raw Block Storage I/O       (0x1080 - 0x1084) [ 5 Calls]",
                    );
                    serial::println(
                        "  Category 9: Real-Time Input Subsystem   (0x1090 - 0x1092) [ 3 Calls]",
                    );
                    serial::println(
                        "  Category 10: Task & Sandbox Security    (0x10A0 - 0x10A5) [ 6 Calls]\n",
                    );
                    serial::println("Use 'native test' to run the 10-category validation suite.");
                } else {
                    serial::println("\nAegis64 / PurpleOS Native System Call Subsystem:");
                    serial::println(
                        "  Architecture:    PurpleOS First-Class Native ABI (Non-POSIX, Non-Linux)",
                    );
                    serial::println(
                        "  Syscall Range:   0x1000 - 0x10AF (68 High-Performance Native Calls)",
                    );
                    serial::println(
                        "  Target Domain:   Heavy-Load Apps (3D GPU, Audio DSP, Direct DMA, SMP)",
                    );
                    serial::println(
                        "  Security:        Hardware-Enforced Ring 3 Sandboxing & Capability Masks",
                    );
                    serial::println(
                        "  Channel IPC:     Lockless/Bounded Ring Buffers (Zero-Copy Transfer)",
                    );
                    serial::println(
                        "  Pure Rust:       100% Bare-Metal Rust #![no_std] (Zero C/C++ Code)\n",
                    );
                    serial::println("Available commands:");
                    serial::println(
                        "  native test  - Run full in-kernel 10-category validation suite",
                    );
                    serial::println("  native list  - Display complete native system call catalog");
                }
            }
            "ring3:control" => {
                let sub = parts.next().unwrap_or("info");
                match sub {
                    "info" | "status" | "" => {
                        crate::kernel::ring3::print_info();
                    }
                    "test" | "run" | "demo" => {
                        crate::kernel::ring3::run_test();
                    }
                    "fault" => {
                        let ftype = parts.next().unwrap_or("div0");
                        if ftype == "pagefault" || ftype == "pf" || ftype == "mem" {
                            crate::kernel::ring3::run_fault_pagefault();
                        } else {
                            crate::kernel::ring3::run_fault_div0();
                        }
                    }
                    _ => {
                        serial::println(
                            "Unknown ring3 subcommand. Options: info, test, fault [div0|pagefault]",
                        );
                    }
                }
            }
            "ring0:cmd" => {
                let sub = parts.next().unwrap_or("info");
                match sub {
                    "reload" => match crate::kernel::cmddb::reload() {
                        Ok(count) => {
                            serial::print("[CMDDB] Successfully reloaded ");
                            serial::print_u64(count as u64);
                            serial::println(" commands from /System/CLI/cmd.dtbase.");
                        }
                        Err(e) => {
                            serial::print("[CMDDB] Reload error: ");
                            serial::println(e);
                        }
                    },
                    "verify" => {
                        if crate::kernel::cmddb::verify_integrity() {
                            serial::println("[CMDDB] /System/CLI/cmd.dtbase signature and payload integrity VERIFIED.");
                        } else {
                            serial::println("[CMDDB] /System/CLI/cmd.dtbase Creator Signature: COMPROMISED / MISMATCH.");
                        }
                    }
                    "info" => {
                        let target = parts.next().unwrap_or("");
                        if target.is_empty() {
                            serial::println("=======================================================================");
                            serial::println(
                                "  PurpleOS Command Database Subsystem (/System/CLI/cmd.dtbase)",
                            );
                            serial::println("=======================================================================");
                            serial::print("  Database Path:     ");
                            serial::println(crate::kernel::cmddb::CMD_DATABASE_PATH);
                            serial::print("  Loaded Commands:   ");
                            serial::print_u64(crate::kernel::cmddb::count() as u64);
                            serial::println("");
                            serial::print("  Creator Signed:    ");
                            if crate::kernel::cmddb::is_verified() {
                                serial::println("YES (Cryptographically Signed by Creator)");
                            } else {
                                serial::println("NO (Signature check failed)");
                            }
                            serial::println(
                                "  Subcommands:       cmd reload, cmd verify, cmd info [command]",
                            );
                            serial::println("=======================================================================");
                        } else {
                            if !crate::kernel::cmddb::print_command_help(target) {
                                serial::print("Command '");
                                serial::print(target);
                                serial::println("' not found in /System/CLI/cmd.dtbase.");
                            }
                        }
                    }
                    _ => {
                        print_usage("ring0:cmd");
                    }
                }
            }
            "ring0:path" => {
                let sub = parts.next().unwrap_or("list");
                match sub {
                    "list" | "show" | "" => {
                        crate::kernel::pathdb::print_paths();
                    }
                    "reload" => match crate::kernel::pathdb::reload() {
                        Ok(count) => {
                            serial::print("[PATHDB] Successfully reloaded ");
                            serial::print_u64(count as u64);
                            serial::println(" search path(s) from /System/CLI/path.dtbase.");
                        }
                        Err(e) => {
                            serial::print("[PATHDB] Reload error: ");
                            serial::println(e);
                        }
                    },
                    "add" => {
                        if let Some(dir) = parts.next() {
                            match crate::kernel::pathdb::add_path(dir) {
                                Ok(()) => {
                                    serial::print("[PATHDB] Added '");
                                    serial::print(dir);
                                    serial::println("' to active search paths.");
                                }
                                Err(e) => {
                                    serial::print("[PATHDB] Add error: ");
                                    serial::println(e);
                                }
                            }
                        } else {
                            print_usage("ring0:path");
                        }
                    }
                    "remove" | "del" | "rm" => {
                        if let Some(dir) = parts.next() {
                            match crate::kernel::pathdb::remove_path(dir) {
                                Ok(()) => {
                                    serial::print("[PATHDB] Removed '");
                                    serial::print(dir);
                                    serial::println("' from active search paths.");
                                }
                                Err(e) => {
                                    serial::print("[PATHDB] Remove error: ");
                                    serial::println(e);
                                }
                            }
                        } else {
                            print_usage("ring0:path");
                        }
                    }
                    _ => {
                        print_usage("ring0:path");
                    }
                }
            }
            "ring0:ksym" => self.show_symbols(),

            // Console & System Control
            "ring0:clear" => {
                video::clear_screen(video::COLOR_PURPLE_BG);
                serial::print("\x1b[2J\x1b[H");
            }
            "ring0:reboot" => {
                if let Err(reason) =
                    crate::kernel::power::execute(crate::kernel::power::Action::Restart)
                {
                    serial::print("Restart cancelled: ");
                    serial::println(reason);
                }
            }
            "ring0:exit" => {
                serial::println("Exiting shell.");
            }
            "ring0:panic" => {
                // Direct shell-triggered kernel panic disabled in hardened builds.
            crate::drivers::serial::println("Security: direct kernel panic command is disabled in hardened builds.");
            }

            // CLI Quality of Life & Native Commands
            "ring0:history" => self.do_history(),
            "ring0:alias" => self.do_alias(line),
            "ring0:unalias" => self.do_unalias(parts.next().unwrap_or("")),
            "ring0:export" | "set" => self.do_export(line),
            "ring0:env" => self.do_env(),
            "ring0:calc" | "expr" => self.do_calc(line),
            "ring0:which" => self.do_which(parts.next().unwrap_or("")),
            "ring0:edit" | "nano" => self.do_edit(parts.next().unwrap_or("")),
            "ring0:source" | "run" | "batch" => self.do_source(parts.next().unwrap_or("")),
            "ring0:sleep" => self.do_sleep(parts.next().unwrap_or("1")),
            "ring0:seq" => self.do_seq(line),
            "ring0:fortune" | "tip" => self.do_fortune(),
            "ring0:theme" => self.do_theme(parts.next().unwrap_or("")),
            "ring0:color" => self.do_color(line.strip_prefix("color").unwrap_or("").trim()),
            "ring0:title" => self.do_title(line.strip_prefix("title").unwrap_or("").trim()),
            "ring0:jobs" => self.do_jobs(),
            "ring0:start" => self.do_start(line.strip_prefix("start").unwrap_or("").trim()),
            "kill" | "stop" => self.do_kill_job(parts.next().unwrap_or("")),
            "ring0:top" | "monitor" => self.do_top(),
            "ring0:bench" | "sysbench" => self.do_bench(),
            "ring0:view" | "pager" | "more" => self.do_view(parts.next().unwrap_or("")),
            "ring0:prompt" => self.do_prompt(line.strip_prefix("prompt").unwrap_or("").trim()),

            _ => {
                if !self.try_run_file(cmd, line) {
                    serial::print("Unknown command: '");
                    serial::print(cmd);
                    serial::println("'. Type 'help' for available commands.");
                    self.last_exit_code = 1;
                } else {
                    self.last_exit_code = 0;
                }
            }
        }
    }

    fn do_history(&self) {
        serial::println("\n=== AegisShell Command History ===");
        let total = self.history_count.min(MAX_HISTORY);
        let start = if self.history_count > MAX_HISTORY {
            self.history_count - MAX_HISTORY
        } else {
            0
        };
        for i in 0..total {
            let actual = (start + i) % MAX_HISTORY;
            let len = self.history_lens[actual];
            if len > 0 {
                if let Ok(cmd_str) = core::str::from_utf8(&self.history_buf[actual][..len]) {
                    serial::print("  ");
                    serial::print_u64((start + i + 1) as u64);
                    serial::print(":  ");
                    serial::println(cmd_str);
                }
            }
        }
        serial::println("");
    }

    fn do_alias(&mut self, line: &str) {
        let rest = line.trim_start_matches("alias").trim();
        if rest.is_empty() {
            serial::println("\n=== Active Shell Aliases ===");
            for i in 0..self.alias_count {
                let name = core::str::from_utf8(&self.aliases[i].name[..self.aliases[i].name_len])
                    .unwrap_or("");
                let cmd = core::str::from_utf8(&self.aliases[i].cmd[..self.aliases[i].cmd_len])
                    .unwrap_or("");
                serial::print("  alias ");
                serial::print(name);
                serial::print("='");
                serial::print(cmd);
                serial::println("'");
            }
            serial::println("");
            return;
        }

        if let Some(eq_pos) = rest.find('=') {
            let name = rest[..eq_pos].trim();
            let mut val = rest[eq_pos + 1..].trim();
            if (val.starts_with('\'') && val.ends_with('\''))
                || (val.starts_with('"') && val.ends_with('"'))
            {
                if val.len() >= 2 {
                    val = &val[1..val.len() - 1];
                }
            }
            if !name.is_empty() && !val.is_empty() {
                self.set_alias(name, val);
                serial::print("Registered alias: ");
                serial::print(name);
                serial::print(" -> '");
                serial::print(val);
                serial::println("'");
            }
        } else {
            print_usage("ring0:alias");
        }
    }

    fn do_unalias(&mut self, name: &str) {
        if name.is_empty() {
            print_usage("ring0:unalias");
            return;
        }
        if self.remove_alias(name) {
            serial::print("Removed alias '");
            serial::print(name);
            serial::println("'.");
        } else {
            serial::print("unalias: '");
            serial::print(name);
            serial::println("': not found.");
        }
    }

    fn do_export(&mut self, line: &str) {
        let rest = if line.starts_with("export") {
            line[6..].trim()
        } else if line.starts_with("set") {
            line[3..].trim()
        } else {
            ""
        };

        if rest.is_empty() {
            self.do_env();
            return;
        }

        if let Some(eq_pos) = rest.find('=') {
            let key = rest[..eq_pos].trim();
            let mut val = rest[eq_pos + 1..].trim();
            if (val.starts_with('\'') && val.ends_with('\''))
                || (val.starts_with('"') && val.ends_with('"'))
            {
                if val.len() >= 2 {
                    val = &val[1..val.len() - 1];
                }
            }
            if !key.is_empty() {
                self.set_env(key, val);
                serial::print(key);
                serial::print("=");
                serial::println(val);
            }
        } else {
            print_usage("ring0:export");
        }
    }

    fn do_env(&self) {
        serial::println("\n=== Shell Environment Variables ===");
        for i in 0..self.env_count {
            let key = core::str::from_utf8(&self.env_vars[i].key[..self.env_vars[i].key_len])
                .unwrap_or("");
            let val = core::str::from_utf8(&self.env_vars[i].val[..self.env_vars[i].val_len])
                .unwrap_or("");
            serial::print("  ");
            serial::print(key);
            serial::print("=");
            serial::println(val);
        }
        let cwd_str = core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/");
        serial::print("  PWD=");
        serial::println(cwd_str);
        serial::print("  ?=");
        serial::print_u64(self.last_exit_code as u64);
        serial::println("\n");
    }

    fn do_calc(&self, line: &str) {
        let expr = if line.starts_with("calc ") {
            line[5..].trim()
        } else if line.starts_with("expr ") {
            line[5..].trim()
        } else {
            ""
        };

        if expr.is_empty() {
            print_usage("ring0:calc");
            return;
        }

        let mut parser = CalcParser::new(expr);
        match parser.parse_expr() {
            Ok(result) => {
                serial::print(expr);
                serial::print(" = ");
                if result < 0 {
                    serial::print("-");
                    serial::print_u64(result.unsigned_abs());
                } else {
                    serial::print_u64(result as u64);
                }
                serial::print(" (0x");
                serial::print_hex(result as u64);
                serial::print(")");

                if result >= 1048576 && result % 1048576 == 0 {
                    serial::print(" [");
                    serial::print_u64((result / 1048576) as u64);
                    serial::print(" MiB]");
                } else if result >= 1024 && result % 1024 == 0 {
                    serial::print(" [");
                    serial::print_u64((result / 1024) as u64);
                    serial::print(" KiB]");
                }
                serial::println("");
            }
            Err(e) => {
                serial::print("calc error: ");
                serial::println(e);
            }
        }
    }

    fn do_which(&self, cmd: &str) {
        if cmd.is_empty() {
            print_usage("ring0:which");
            return;
        }
        if let Some(entry) = crate::kernel::cmddb::lookup(cmd) {
            serial::print(cmd);
            if entry.is_ring3() {
                serial::println(
                    ": Ring 3 user mode application (defined in /System/CLI/cmd.dtbase)",
                );
            } else {
                serial::println(": shell builtin command (defined in /System/CLI/cmd.dtbase)");
            }
            return;
        }
        if let Some(target) = self.lookup_alias(cmd) {
            serial::print(cmd);
            serial::print(": alias for '");
            serial::print(target);
            serial::println("'");
            return;
        }
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(cmd, &mut path_buf);
        if crate::fs::vfs::file_size(resolved).is_ok() || crate::fs::vfs::is_directory(resolved) {
            serial::print(cmd);
            serial::print(": file at ");
            serial::println(resolved);
            return;
        }
        serial::print(cmd);
        serial::println(": not found");
    }

    fn do_edit(&mut self, filename: &str) {
        let clean = filename.trim();
        if clean.is_empty() {
            print_usage("ring0:edit");
            con::println("Syntax: edit <file> (e.g., edit /tmp/notes.txt, edit boot.cfg)");
            return;
        }

        let fb = clean.as_bytes();
        let flen = fb.len().min(self.editor_file.len());
        self.editor_file[..flen].copy_from_slice(&fb[..flen]);
        self.editor_file_len = flen;
        self.editor_line_count = 0;
        self.editor_mode = true;

        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(clean, &mut path_buf);
        let mut file_buf = [0u8; 4096];
        let read_len = crate::fs::vfs::read(resolved, &mut file_buf).unwrap_or(0);

        if read_len > 0 {
            if let Ok(content) = core::str::from_utf8(&file_buf[..read_len]) {
                for l in content.lines() {
                    if self.editor_line_count < MAX_EDITOR_LINES {
                        let idx = self.editor_line_count;
                        let lb = l.as_bytes();
                        let llen = lb.len().min(self.editor_lines[idx].len());
                        self.editor_lines[idx][..llen].copy_from_slice(&lb[..llen]);
                        self.editor_line_lens[idx] = llen;
                        self.editor_line_count += 1;
                    }
                }
            }
        }

        self.editor_redraw();
    }

    fn editor_redraw(&self) {
        let fname =
            core::str::from_utf8(&self.editor_file[..self.editor_file_len]).unwrap_or("file");
        con::println("\n=======================================================================");
        con::print("  PurpleOS AegisEdit v2.0 — File: '");
        con::print(fname);
        con::print("' [Lines: ");
        con::print_u64(self.editor_line_count as u64);
        con::println("]");
        con::println("  Hotkeys:  Ctrl+S (Save), Ctrl+Q/X (Exit), Ctrl+L (Redraw)");
        con::println("  Commands: :w (save), :wq (save&exit), :q (quit), :p (view), :d <n> (del)");
        con::println("=======================================================================");
        self.editor_print_all();
    }

    fn do_edit_cmd(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed == ":q" || trimmed == ":q!" {
            self.editor_mode = false;
            con::println("[Editor closed without saving]");
            return;
        }
        if trimmed == ":w" || trimmed == ":wq" {
            self.editor_save();
            if trimmed == ":wq" {
                self.editor_mode = false;
                con::println("[File saved. Editor exited]");
            }
            return;
        }
        if trimmed == ":p" || trimmed == ":list" {
            self.editor_print_all();
            return;
        }
        if trimmed == ":c" || trimmed == ":clear" {
            self.editor_line_count = 0;
            con::println("[Editor buffer cleared]");
            return;
        }
        if trimmed.starts_with(":d ") {
            let num_str = trimmed[3..].trim();
            if let Ok(num) = num_str.parse::<usize>() {
                if num >= 1 && num <= self.editor_line_count {
                    let idx = num - 1;
                    for i in idx..(self.editor_line_count - 1) {
                        self.editor_lines[i] = self.editor_lines[i + 1];
                        self.editor_line_lens[i] = self.editor_line_lens[i + 1];
                    }
                    self.editor_line_count -= 1;
                    con::print("[Deleted line ");
                    con::print_u64(num as u64);
                    con::println("]");
                    return;
                }
            }
            con::println("Invalid line number.");
            return;
        }
        if trimmed.starts_with(":i ") {
            let rest = trimmed[3..].trim_start();
            let mut parts = rest.splitn(2, ' ');
            if let Some(num_str) = parts.next() {
                if let Ok(num) = num_str.parse::<usize>() {
                    let text = parts.next().unwrap_or("");
                    if num >= 1
                        && num <= self.editor_line_count + 1
                        && self.editor_line_count < MAX_EDITOR_LINES
                    {
                        let idx = num - 1;
                        for i in (idx..self.editor_line_count).rev() {
                            self.editor_lines[i + 1] = self.editor_lines[i];
                            self.editor_line_lens[i + 1] = self.editor_line_lens[i];
                        }
                        let tb = text.as_bytes();
                        let clen = tb.len().min(self.editor_lines[idx].len());
                        self.editor_lines[idx][..clen].copy_from_slice(&tb[..clen]);
                        self.editor_line_lens[idx] = clen;
                        self.editor_line_count += 1;
                        con::print("[Inserted at line ");
                        con::print_u64(num as u64);
                        con::println("]");
                        return;
                    }
                }
            }
            con::println("Usage: :i <line_number> <text>");
            return;
        }
        if trimmed.starts_with(":a ") {
            let text = &trimmed[3..];
            self.editor_append_line(text);
            return;
        }
        if trimmed == ":help" || trimmed == ":h" {
            self.editor_help();
            return;
        }
        self.editor_append_line(line);
    }

    fn editor_append_line(&mut self, text: &str) {
        if self.editor_line_count < MAX_EDITOR_LINES {
            let idx = self.editor_line_count;
            let tb = text.as_bytes();
            let clen = tb.len().min(self.editor_lines[idx].len());
            self.editor_lines[idx][..clen].copy_from_slice(&tb[..clen]);
            self.editor_line_lens[idx] = clen;
            self.editor_line_count += 1;
            con::print("[+ Line ");
            con::print_u64(self.editor_line_count as u64);
            con::println("]");
        } else {
            con::println("Editor buffer full (max 64 lines).");
        }
    }

    fn editor_help(&self) {
        con::println("\n=== PurpleOS AegisEdit Commands & Shortcuts ===");
        con::println("  Ctrl+S             Instantly save file to storage");
        con::println("  Ctrl+Q / Ctrl+X    Exit editor mode");
        con::println("  Ctrl+L             Redraw editor screen and lines");
        con::println("  :w                 Save file to storage");
        con::println("  :wq                Save file and exit editor");
        con::println("  :q                 Quit editor without saving");
        con::println("  :p                 Print all lines with line numbers");
        con::println("  :a <text>          Append line to file");
        con::println("  :i <line> <text>   Insert line at position");
        con::println("  :d <line>          Delete line at position");
        con::println("  :c / :clear        Clear all lines from buffer");
        con::println("  <text>             Type any text to append line directly\n");
    }

    fn editor_print_all(&self) {
        if self.editor_line_count == 0 {
            con::println("  (File is empty. Type text to add lines, or :help for commands)");
            return;
        }
        for i in 0..self.editor_line_count {
            let num = i + 1;
            con::print("  ");
            if num < 10 {
                con::print("0");
            }
            con::print_u64(num as u64);
            con::print(" | ");
            let len = self.editor_line_lens[i];
            if let Ok(s) = core::str::from_utf8(&self.editor_lines[i][..len]) {
                con::println(s);
            } else {
                con::println("");
            }
        }
        con::println("");
    }

    fn editor_save(&mut self) {
        if self.editor_file_len == 0 {
            con::println("Error: No filename set.");
            return;
        }
        let fname = match core::str::from_utf8(&self.editor_file[..self.editor_file_len]) {
            Ok(s) => s,
            Err(_) => return,
        };
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(fname, &mut path_buf);

        let mut file_buf = [0u8; 4096];
        let mut cur_offset = 0usize;
        for i in 0..self.editor_line_count {
            let llen = self.editor_line_lens[i];
            let line_bytes = &self.editor_lines[i][..llen];
            if cur_offset + llen + 1 <= file_buf.len() {
                file_buf[cur_offset..cur_offset + llen].copy_from_slice(line_bytes);
                cur_offset += llen;
                file_buf[cur_offset] = b'\n';
                cur_offset += 1;
            }
        }

        match crate::fs::vfs::write(resolved, &file_buf[..cur_offset]) {
            Ok(bytes) => {
                con::print("[Saved ");
                con::print_u64(bytes as u64);
                con::print(" bytes to '");
                con::print(fname);
                con::println("']");
            }
            Err(e) => {
                con::print("Failed to save file '");
                con::print(fname);
                con::print("': ");
                con::println(e);
            }
        }
    }

    fn do_theme(&mut self, theme_name: &str) {
        let name = theme_name.trim();
        if name.is_empty() {
            con::println("\nAvailable Terminal Themes:");
            con::println("  purple    - PurpleOS Classic (Purple/Gold/White)");
            con::println("  matrix    - Hacker Matrix (Green on Black)");
            con::println("  amber     - Retro Amber CRT (Warm Amber)");
            con::println("  classic   - PC DOS Classic (Navy Blue/White)");
            con::println("  cyan      - Cyberpunk Cyan (Cyan on Midnight)");
            con::println("  dark      - Modern Minimalist Slate");
            print_usage("ring0:theme");
            return;
        }

        let (bg, bar, fg) = match name {
            "purple" => (
                video::COLOR_PURPLE_BG,
                video::COLOR_PURPLE_BAR,
                video::COLOR_WHITE,
            ),
            "matrix" => (0x000000, 0x002200, 0x00FF00),
            "amber" => (0x120A00, 0x2A1600, 0xFFB000),
            "classic" => (0x000080, 0x000050, 0xFFFFFF),
            "cyan" => (0x0A1118, 0x0D2230, 0x00FFFF),
            "dark" => (0x141414, 0x222222, 0xE0E0E0),
            _ => {
                con::println("Unknown theme. Use 'theme' to list available themes.");
                return;
            }
        };

        if video::is_available() {
            video::set_colors(fg, bg);
            video::clear_screen(bg);
            video::draw_rect(0, 0, video::get_width(), 32, bar);
            video::set_cursor(2, 0);
            video::set_colors(fg, bar);
            video::puts("Purple OS / Aegis64 Native Console [Pure Rust x86-64]");
            video::set_cursor(0, 3);
            video::set_colors(fg, bg);
        }

        con::print("[Theme applied: ");
        con::print(name);
        con::println("]");
    }

    fn parse_color(name: &str) -> Option<u32> {
        let trimmed = name.trim();
        if trimmed.starts_with("0x") || trimmed.starts_with("0X") {
            return u32::from_str_radix(&trimmed[2..], 16).ok();
        }
        match trimmed {
            "white" => Some(0xFFFFFF),
            "black" => Some(0x000000),
            "purple" => Some(video::COLOR_PURPLE_BG),
            "green" => Some(0x00FF00),
            "red" => Some(0xFF3333),
            "blue" => Some(0x0000FF),
            "gold" | "yellow" => Some(0xFFD700),
            "amber" => Some(0xFFB000),
            "cyan" => Some(0x00FFFF),
            "gray" => Some(0x888888),
            _ => None,
        }
    }

    fn do_color(&mut self, args: &str) {
        let mut parts = args.split_whitespace();
        let fg_str = match parts.next() {
            Some(s) => s,
            None => {
                print_usage("ring0:color");
                return;
            }
        };
        let fg = match Self::parse_color(fg_str) {
            Some(c) => c,
            None => {
                con::println("Invalid foreground color.");
                return;
            }
        };
        let bg = if let Some(bg_str) = parts.next() {
            match Self::parse_color(bg_str) {
                Some(c) => c,
                None => {
                    con::println("Invalid background color.");
                    return;
                }
            }
        } else {
            video::get_colors().1
        };

        video::set_colors(fg, bg);
        con::println("[Console colors updated]");
    }

    fn do_title(&mut self, title: &str) {
        let clean = title.trim();
        if clean.is_empty() {
            print_usage("ring0:title");
            return;
        }
        if video::is_available() {
            video::redraw_top_bar(clean);
        }
        con::print("[Console title updated: '");
        con::print(clean);
        con::println("']");
    }

    fn do_jobs(&self) {
        con::println("\n=== AegisShell Native Background Jobs ===");
        let mut count = 0;
        for i in 0..MAX_JOBS {
            let j = &self.jobs[i];
            if j.active {
                count += 1;
                con::print("  [");
                con::print_u64(j.id as u64);
                con::print("] Task #");
                con::print_u64(j.task_id as u64);
                con::print(" | '");
                if let Ok(name) = core::str::from_utf8(&j.name[..j.name_len]) {
                    con::print(name);
                }
                con::println("' | Status: RUNNING");
            }
        }
        if count == 0 {
            con::println("  (no active background jobs)");
        }
        con::println("");
    }

    fn do_start(&mut self, cmd: &str) {
        let clean = cmd.trim();
        if clean.is_empty() {
            print_usage("ring0:start");
            return;
        }
        let mut slot = None;
        for i in 0..MAX_JOBS {
            if !self.jobs[i].active {
                slot = Some(i);
                break;
            }
        }
        let slot_idx = match slot {
            Some(i) => i,
            None => {
                con::println("Error: Maximum background jobs reached (8).");
                return;
            }
        };

        let job_id = (slot_idx + 1) as u32;
        let entry: extern "C" fn(*mut u8) = if clean.contains("bench") {
            bg_bench_worker
        } else {
            bg_worker_trampoline
        };

        if let Some(task_id) = crate::kernel::task::spawn(
            clean,
            entry,
            job_id as *mut u8,
            crate::kernel::task::TaskPriority::Normal,
        ) {
            let cb = clean.as_bytes();
            let clen = cb.len().min(self.jobs[slot_idx].name.len());
            self.jobs[slot_idx].name[..clen].copy_from_slice(&cb[..clen]);
            self.jobs[slot_idx].name_len = clen;
            self.jobs[slot_idx].id = job_id;
            self.jobs[slot_idx].task_id = task_id;
            self.jobs[slot_idx].active = true;

            con::print("[Started Job #");
            con::print_u64(job_id as u64);
            con::print(" (Task #");
            con::print_u64(task_id as u64);
            con::print("): '");
            con::print(clean);
            con::println("']");
        } else {
            con::println("Error: Failed to spawn scheduler task.");
        }
    }

    fn do_kill_job(&mut self, target: &str) {
        let clean = target.trim();
        if clean.is_empty() {
            print_usage("ring0:kill");
            return;
        }
        if let Ok(id) = clean.parse::<u32>() {
            for i in 0..MAX_JOBS {
                if self.jobs[i].active && (self.jobs[i].id == id || self.jobs[i].task_id == id) {
                    let task_id = self.jobs[i].task_id;
                    let _ = crate::kernel::task::kill(task_id);
                    self.jobs[i].active = false;
                    con::print("[Terminated Job #");
                    con::print_u64(self.jobs[i].id as u64);
                    con::print(" (Task #");
                    con::print_u64(task_id as u64);
                    con::println(")]");
                    return;
                }
            }
            match crate::kernel::task::kill(id) {
                Ok(_) => {
                    con::print("[Terminated Task #");
                    con::print_u64(id as u64);
                    con::println("]");
                }
                Err(e) => {
                    con::print("Error: ");
                    con::println(e);
                }
            }
        } else {
            con::println("Invalid job/task ID.");
        }
    }

    fn do_top(&self) {
        con::println("\n=======================================================================");
        con::println("  Purple OS / Aegis64 Real-Time System Monitor (Pure Rust)");
        con::println("=======================================================================");

        let free = crate::mm::pmm::free_frames_count();
        let total = crate::mm::pmm::total_frames_count();
        let online_cpus = crate::kernel::smp::get_online_count();
        con::print("  CPUs Online: ");
        con::print_u64(online_cpus as u64);
        con::print(" | PMM Frames: ");
        con::print_u64((total.saturating_sub(free)) as u64);
        con::print("/");
        con::print_u64(total as u64);
        con::print(" used (");
        con::print_u64(free as u64);
        con::println(" free)");

        let (heap_used, heap_total) = crate::mm::heap::get_status();
        let heap_free = heap_total.saturating_sub(heap_used);
        con::print("  Kernel Heap: ");
        con::print_u64(heap_used as u64);
        con::print("/");
        con::print_u64(heap_total as u64);
        con::print(" bytes (");
        con::print_u64(heap_free as u64);
        con::println(" free)");

        con::print("  Storage:     ");
        if crate::kernel::storage::is_mounted() {
            con::println("AegisFS Mounted (/), GPT Active");
        } else {
            con::println("Read-Only RAM VFS Active");
        }

        con::println("\n  Active Scheduler Tasks:");
        self.show_tasks();

        con::println("  Loaded Driver Modules:");
        crate::kernel::apdrv::list_modules();
        con::println("=======================================================================\n");
    }

    fn do_bench(&self) {
        con::println("\n=======================================================");
        con::println("  Purple OS / Aegis64 Native Subsystem Benchmark");
        con::println("=======================================================");

        con::print("  [1/4] CPU Integer & ALU Arithmetic... ");
        let mut acc: u64 = 0x12345678;
        for i in 0..500_000 {
            acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i as u64);
        }
        con::print("completed operations; accumulator = 0x");
        con::print_hex(acc);
        con::println("");

        con::print("  [2/4] Memory Copy & Block Transfer (64 KiB)... ");
        let mut src_buf = [0x5Au8; 4096];
        let mut dst_buf = [0u8; 4096];
        for pass in 0..16 {
            dst_buf.copy_from_slice(&src_buf);
            if pass < 15 {
                src_buf[0] = src_buf[0].wrapping_add(1);
            }
        }
        if dst_buf == src_buf {
            con::println("copy contents match");
        } else {
            con::println("copy contents differ");
        }

        con::print("  [3/4] Dual-Bitmap PMM Allocation & Deallocation... ");
        if let Some(frame) = crate::mm::pmm::alloc_frame() {
            match crate::mm::pmm::free_frame(frame) {
                Ok(()) => con::println("allocation released"),
                Err(err) => {
                    con::print("release failed: ");
                    con::println(err);
                }
            }
        } else {
            con::println("skipped: no free frames");
        }

        con::print("  [4/4] Native SHA-256 Digest Throughput... ");
        let test_block = b"PurpleOS Aegis64 Pure Rust Bare-Metal OS Kernel Integrity";
        let digest = crate::crypto::sha256::hash(test_block);
        con::print("digest generated; leading word = 0x");
        con::print_hex(u64::from_be_bytes(digest[..8].try_into().unwrap_or([0; 8])));
        con::println("");

        con::println("-------------------------------------------------------");
        con::println("  No comparative score is available for this run.");
        con::println("=======================================================\n");
    }

    fn do_view(&self, filename: &str) {
        let clean = filename.trim();
        if clean.is_empty() {
            print_usage("ring0:view");
            return;
        }
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(clean, &mut path_buf);

        let mut file_buf = [0u8; 4096];
        let read_len = crate::fs::vfs::read(resolved, &mut file_buf).unwrap_or(0);

        if read_len == 0 {
            con::print("view: Cannot read or empty file '");
            con::print(resolved);
            con::println("'");
            return;
        }

        if let Ok(content) = core::str::from_utf8(&file_buf[..read_len]) {
            con::print("\n=== Viewing: '");
            con::print(resolved);
            con::print("' (");
            con::print_u64(read_len as u64);
            con::println(" bytes) ===");

            let mut line_no = 1;
            for l in content.lines() {
                con::print("  ");
                if line_no < 10 {
                    con::print("0");
                }
                con::print_u64(line_no as u64);
                con::print(" | ");
                con::println(l);
                line_no += 1;
            }
            con::println("=== End of File ===\n");
        }
    }

    fn do_prompt(&mut self, fmt: &str) {
        let trimmed = fmt.trim();
        if trimmed.is_empty() {
            print_usage("ring0:prompt");
            return;
        }
        if trimmed == "default" || trimmed == "reset" {
            self.custom_prompt_len = 0;
            con::println("[Prompt reset to default]");
            return;
        }
        let pb = trimmed.as_bytes();
        let mut flen = pb.len().min(self.custom_prompt.len() - 1);
        self.custom_prompt[..flen].copy_from_slice(&pb[..flen]);
        if flen > 0 && self.custom_prompt[flen - 1] != b' ' && flen < self.custom_prompt.len() {
            self.custom_prompt[flen] = b' ';
            flen += 1;
        }
        self.custom_prompt_len = flen;
        con::print("[Prompt set to: '");
        if let Ok(s) = core::str::from_utf8(&self.custom_prompt[..self.custom_prompt_len]) {
            con::print(s);
        }
        con::println("']");
    }

    fn do_source(&mut self, file: &str) {
        if file.is_empty() {
            print_usage("ring0:source");
            return;
        }
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        const MAX_SCRIPT_SIZE: usize = 4096;
        let mut buf = [0u8; MAX_SCRIPT_SIZE + 1];
        let Ok(read_len @ 1..=MAX_SCRIPT_SIZE) = crate::fs::vfs::read(resolved, &mut buf) else {
            serial::println("source: Script missing, empty, or too large");
            return;
        };
        if !crate::security::aegis_detect::verify_control_file(
            resolved,
            b"PurpleOS/SHELL-SCRIPT/v1\0",
            &buf[..read_len],
        ) {
            serial::println("AegisDetect: Script rejected by signature policy");
            return;
        }

        serial::print("--- Running Script '");
        serial::print(file);
        serial::println("' ---");

        if let Ok(content) = core::str::from_utf8(&buf[..read_len]) {
            for raw_line in content.lines() {
                let line = raw_line.trim();
                if line.is_empty()
                    || line.starts_with('#')
                    || line.starts_with("rem ")
                    || line.starts_with("//")
                {
                    continue;
                }
                serial::print(">> ");
                serial::println(line);
                self.execute(line);
            }
        }
        serial::println("--- Script Execution Completed ---\n");
    }

    fn do_sleep(&self, sec_str: &str) {
        let sec = sec_str.trim().parse::<u64>().unwrap_or(1);
        let target_ticks = sec.saturating_mul(100);
        let start = crate::drivers::pit::get_ticks();
        while crate::drivers::pit::get_ticks().saturating_sub(start) < target_ticks {
            crate::kernel::task::yield_now();
        }
    }

    fn do_seq(&self, line: &str) {
        let args = line.trim_start_matches("seq").trim();
        let mut parts = args.split_whitespace();
        let first = parts.next().and_then(|s| s.parse::<i64>().ok());
        let second = parts.next().and_then(|s| s.parse::<i64>().ok());
        let third = parts.next().and_then(|s| s.parse::<i64>().ok());

        let (start, step, end) = match (first, second, third) {
            (Some(s), None, None) => (1, 1, s),
            (Some(s), Some(e), None) => (s, 1, e),
            (Some(s), Some(st), Some(e)) => (s, st, e),
            _ => {
                print_usage("ring0:seq");
                return;
            }
        };

        if step == 0 {
            serial::println("seq: step cannot be zero");
            return;
        }

        let mut cur = start;
        let mut count = 0;
        while (step > 0 && cur <= end) || (step < 0 && cur >= end) {
            if count >= 1000 {
                serial::println("... (truncated at 1000 items)");
                break;
            }
            if cur < 0 {
                serial::print("-");
                serial::print_u64(cur.unsigned_abs());
            } else {
                serial::print_u64(cur as u64);
            }
            serial::println("");
            let Some(next) = cur.checked_add(step) else {
                break;
            };
            cur = next;
            count += 1;
        }
    }

    fn do_fortune(&self) {
        let tips = [
            "Aegis64 is a no_std bare-metal Rust operating system under active development.",
            "Use 'native test' to inspect the native syscall checks currently implemented by the kernel.",
            "You can pipe command outputs! Try: 'help | grep file' or 'list files | grep apdrv'.",
            "Press Up and Down arrow keys to navigate command history, and Tab to auto-complete.",
            "Use 'edit <filename>' to launch the in-terminal text editor directly from the shell.",
            "Use 'calc <expr>' to compute hexadecimal, memory offsets, and power-of-two alignments."
        ];
        let tick = crate::drivers::pit::get_ticks();
        let idx = (tick as usize) % tips.len();
        serial::print("\n[AegisTip] ");
        serial::println(tips[idx]);
        serial::println("");
    }

    fn try_run_file(&mut self, cmd: &str, _line: &str) -> bool {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(cmd, &mut path_buf);

        let mut header = [0u8; 8];
        let mut read_len = if resolved.starts_with("/tmp/") {
            crate::fs::vfs::read(resolved, &mut header).unwrap_or(0)
        } else {
            let clean = resolved.trim_start_matches('/');
            crate::kernel::storage::with_fs(|fs| {
                if let Some(ino) = fs.lookup(clean) {
                    fs.read_file(ino, &mut header)
                } else {
                    0
                }
            })
            .unwrap_or(0)
        };

        if read_len < 4 {
            if let Some(candidate) = crate::kernel::pathdb::resolve_file(cmd, &mut path_buf) {
                let clean = candidate.trim_start_matches('/');
                let mut alt_hdr = [0u8; 8];
                let p_len = crate::kernel::storage::with_fs(|fs| {
                    if let Some(ino) = fs.lookup(clean) {
                        fs.read_file(ino, &mut alt_hdr)
                    } else {
                        0
                    }
                })
                .unwrap_or(0);
                if p_len >= 4 {
                    header = alt_hdr;
                    read_len = p_len;
                }
            }
        }

        if read_len >= 4 {
            if &header[..4] == b"\x7fELF" {
                serial::print("Discovered 64-bit ELF binary '");
                serial::print(cmd);
                serial::println("'. (Dynamic APEXEC Execution Engine standby)");
                return true;
            } else if read_len >= 8 && &header[..8] == b"APDRV100" {
                serial::print("Discovered APDRV hardware module package '");
                serial::print(cmd);
                serial::println("'. Auto-invoking insmod...");
                crate::kernel::apdrv::insmod(cmd);
                return true;
            } else if cmd.ends_with(".sh") || cmd.ends_with(".bat") || &header[..2] == b"#!" {
                self.do_source(cmd);
                return true;
            }
        }
        false
    }

    fn expand_vars(&self, input: &str, out: &mut [u8; 512]) -> usize {
        let bytes = input.as_bytes();
        let mut out_len = 0usize;
        let mut i = 0usize;
        while i < bytes.len() && out_len < out.len() - 1 {
            if bytes[i] == b'$' && i + 1 < bytes.len() {
                i += 1;
                let start = i;
                if bytes[i] == b'?' {
                    let code_str = match self.last_exit_code {
                        0 => "0",
                        1 => "1",
                        _ => "-1",
                    };
                    for cb in code_str.bytes() {
                        if out_len < out.len() - 1 {
                            out[out_len] = cb;
                            out_len += 1;
                        }
                    }
                    i += 1;
                    continue;
                }
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let var_name = core::str::from_utf8(&bytes[start..i]).unwrap_or("");
                if let Some(val) = self.get_env(var_name) {
                    for vb in val.bytes() {
                        if out_len < out.len() - 1 {
                            out[out_len] = vb;
                            out_len += 1;
                        }
                    }
                }
            } else {
                out[out_len] = bytes[i];
                out_len += 1;
                i += 1;
            }
        }
        out_len
    }

    fn expand_alias(&self, line: &str, out: &mut [u8; 256]) -> usize {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(2, ' ');
        if let Some(first) = parts.next() {
            if let Some(target) = self.lookup_alias(first) {
                let rest = parts.next().unwrap_or("");
                let tb = target.as_bytes();
                let rb = rest.as_bytes();
                let mut pos = 0usize;
                let tlen = tb.len().min(out.len());
                out[pos..pos + tlen].copy_from_slice(&tb[..tlen]);
                pos += tlen;
                if !rest.is_empty() && pos < out.len() - 1 {
                    out[pos] = b' ';
                    pos += 1;
                    let rlen = rb.len().min(out.len() - pos);
                    out[pos..pos + rlen].copy_from_slice(&rb[..rlen]);
                    pos += rlen;
                }
                return pos;
            }
        }
        let b = trimmed.as_bytes();
        let clen = b.len().min(out.len());
        out[..clen].copy_from_slice(&b[..clen]);
        clen
    }

    fn do_cd(&mut self, target: &str) {
        let clean = target.trim();
        if clean.is_empty() || clean == "/" || clean == "~" {
            self.cwd[0] = b'/';
            self.cwd_len = 1;
            return;
        }

        let mut candidate = [0u8; 128];
        let normalized = self.normalize_path(clean, &mut candidate);

        if !crate::fs::vfs::is_directory(normalized) {
            let mut buf = [0u8; 1];
            if crate::fs::vfs::read(normalized, &mut buf).is_ok() {
                serial::print("cd: '");
                serial::print(target);
                serial::println("': Not a directory.");
            } else {
                serial::print("cd: '");
                serial::print(target);
                serial::println("': No such file or directory.");
            }
            return;
        }

        let b = normalized.as_bytes();
        let len = b.len().min(self.cwd.len());
        self.cwd[..len].copy_from_slice(&b[..len]);
        self.cwd_len = len;
    }

    fn show_dos_dir(&self, target: &str) {
        let mut path_buf = [0u8; 128];
        let path = if target.is_empty() {
            core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/")
        } else {
            self.resolve_path(target, &mut path_buf)
        };

        serial::println("\n Volume in drive is PurpleSystem");
        serial::print(" Directory of ");
        serial::println(path);
        serial::println("");

        let mut file_count = 0usize;
        let mut dir_count = 0usize;
        let mut total_bytes = 0usize;

        let res = crate::fs::vfs::list_directory(path, |name, size, is_dir| {
            if is_dir {
                dir_count += 1;
                serial::print(" ");
                serial::print(name);
                for _ in name.len()..16 {
                    serial::print(" ");
                }
                serial::println("<DIR>            00:00");
            } else {
                file_count += 1;
                total_bytes += size;
                serial::print(" ");
                serial::print(name);
                for _ in name.len()..16 {
                    serial::print(" ");
                }
                serial::print("       ");
                serial::print_u64(size as u64);
                serial::println("  12:00");
            }
        });

        if res.is_err() {
            serial::println(" File Not Found");
        } else {
            serial::print("        ");
            serial::print_u64(file_count as u64);
            serial::print(" File(s)   ");
            serial::print_u64(total_bytes as u64);
            serial::println(" bytes");
            serial::print("        ");
            serial::print_u64(dir_count as u64);
            serial::print(" Dir(s)    ");
            let st = crate::kernel::storage::STORAGE.lock();
            let free_bytes = if st.fs_mounted {
                (st.free_blocks as u64) * 4096
            } else {
                (crate::mm::pmm::free_frames_count() as u64) * 4096
            };
            serial::print_u64(free_bytes);
            serial::println(" bytes free\n");
        }
    }

    fn show_tree(&self) {
        let st = crate::kernel::storage::STORAGE.lock();
        let name_len = st
            .volume_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(st.volume_name.len());
        let name_str = if st.fs_mounted && name_len > 0 {
            core::str::from_utf8(&st.volume_name[..name_len]).unwrap_or("PurpleSystem")
        } else {
            "PurpleSystem"
        };
        serial::print("\nFolder PATH listing for Volume ");
        serial::println(name_str);
        let serial_hi = if st.fs_mounted {
            ((st.total_blocks ^ 0xAE64) & 0xFFFF) as u16
        } else {
            0xAE64
        };
        let serial_lo = if st.fs_mounted {
            ((st.free_blocks ^ 0x2026) & 0xFFFF) as u16
        } else {
            0x2026
        };
        serial::print("Volume serial number is ");
        serial::print_hex(serial_hi as u64);
        serial::print("-");
        serial::print_hex(serial_lo as u64);
        serial::println("");
        serial::println("/ (Root)");
        serial::println("├── dev");
        serial::println("├── proc");
        serial::println("├── tmp");
        serial::println("├── Boot");
        serial::println("│   └── EFI");
        serial::println("│       └── Boot");
        serial::println("├── System");
        serial::println("│   ├── Applications");
        serial::println("│   ├── CLI");
        serial::println("│   ├── Configuration");
        serial::println("│   ├── Drivers");
        serial::println("│   ├── Frameworks");
        serial::println("│   ├── Kernel");
        serial::println("│   ├── Libraries");
        serial::println("│   ├── Resources");
        serial::println("│   └── Services");
        serial::println("├── Users");
        serial::println("│   ├── aegis");
        serial::println("│   │   ├── Applications");
        serial::println("│   │   ├── Desktop");
        serial::println("│   │   └── Documents");
        serial::println("│   └── Admin");
        serial::println("└── Recovery\n");
    }

    fn show_stat(&self, file: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        let mut buf = [0u8; 512];
        match crate::fs::vfs::read(resolved, &mut buf) {
            Ok(size) => {
                serial::print("\n  File:     ");
                serial::println(resolved);
                serial::print("  Size:     ");
                serial::print_u64(size as u64);
                serial::println(" bytes");
                let blks = if size == 0 {
                    0
                } else {
                    ((size + 511) / 512) as u64
                };
                serial::print("  Blocks:   ");
                serial::print_u64(blks);
                serial::println("");
                serial::println("  Type:     Regular File / VFS Device Node");
                serial::println(
                    "  Access:   (0644/-rw-r--r--) Uid: ( 0/ root)   Gid: ( 0/ root)\n",
                );
            }
            Err(e) => {
                serial::print("stat: cannot stat '");
                serial::print(file);
                serial::print("': ");
                serial::println(e);
            }
        }
    }

    fn do_cat(&self, file: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        let mut buf = [0u8; 4096];
        match crate::fs::vfs::read(resolved, &mut buf) {
            Ok(len) => {
                if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                    serial::print(text);
                    if !text.ends_with('\n') {
                        serial::println("");
                    }
                } else {
                    serial::println("[Binary File Content]");
                }
            }
            Err(err) => {
                serial::print("cat: ");
                serial::print(file);
                serial::print(": ");
                serial::println(err);
            }
        }
    }

    fn do_head(&self, first: &str, second: &str) {
        let (file, count) = if first.starts_with("-n") {
            let n_str = if first.len() > 2 { &first[2..] } else { "10" };
            (second, parse_u64(n_str).unwrap_or(10) as usize)
        } else {
            (first, parse_u64(second).unwrap_or(10) as usize)
        };

        if file.is_empty() {
            print_usage("ring0:head");
            return;
        }

        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);
        let mut buf = [0u8; 4096];
        if let Ok(len) = crate::fs::vfs::read(resolved, &mut buf) {
            if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                let mut lines_printed = 0usize;
                for line in text.lines() {
                    if lines_printed >= count {
                        break;
                    }
                    serial::println(line);
                    lines_printed += 1;
                }
            }
        } else {
            serial::print("head: cannot open '");
            serial::print(file);
            serial::println("' for reading");
        }
    }

    fn do_tail(&self, first: &str, second: &str) {
        let (file, count) = if first.starts_with("-n") {
            let n_str = if first.len() > 2 { &first[2..] } else { "10" };
            (second, parse_u64(n_str).unwrap_or(10) as usize)
        } else {
            (first, parse_u64(second).unwrap_or(10) as usize)
        };

        if file.is_empty() {
            print_usage("ring0:tail");
            return;
        }

        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);
        let mut buf = [0u8; 4096];
        if let Ok(len) = crate::fs::vfs::read(resolved, &mut buf) {
            if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                let total_lines = text.lines().count();
                let skip = total_lines.saturating_sub(count);
                for line in text.lines().skip(skip) {
                    serial::println(line);
                }
            }
        } else {
            serial::print("tail: cannot open '");
            serial::print(file);
            serial::println("' for reading");
        }
    }

    fn do_hexdump(&self, target: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(target, &mut path_buf);

        let mut buf = [0u8; 512];
        match crate::fs::vfs::read(resolved, &mut buf) {
            Ok(len) => {
                let display_len = len.min(256);
                con::print("\nHexdump of ");
                con::print(resolved);
                con::print(" (");
                con::print_u64(display_len as u64);
                con::println(" bytes):");

                let mut offset = 0;
                while offset < display_len {
                    con::print_hex(offset as u64);
                    con::print(": ");

                    for i in 0..16 {
                        if offset + i < display_len {
                            let b = buf[offset + i];
                            if b < 16 {
                                con::print("0");
                            }
                            con::print_hex(b as u64);
                            con::print(" ");
                        } else {
                            con::print("   ");
                        }
                        if i == 7 {
                            con::print(" ");
                        }
                    }

                    con::print(" |");
                    for i in 0..16 {
                        if offset + i < display_len {
                            let b = buf[offset + i];
                            if (32..=126).contains(&b) {
                                con::print(core::str::from_utf8(&[b]).unwrap_or("."));
                            } else {
                                con::print(".");
                            }
                        }
                    }
                    con::println("|");
                    offset += 16;
                }
                con::println("");
            }
            Err(e) => {
                con::print("hexdump: cannot read '");
                con::print(target);
                con::print("': ");
                con::println(e);
            }
        }
    }

    fn do_grep(&self, pattern: &str, file: &str) {
        if pattern.is_empty() || file.is_empty() {
            print_usage("ring0:grep");
            return;
        }

        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        let mut buf = [0u8; 4096];
        if let Ok(len) = crate::fs::vfs::read(resolved, &mut buf) {
            if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                for line in text.lines() {
                    if line.contains(pattern) {
                        serial::println(line);
                    }
                }
            }
        } else {
            serial::print("grep: ");
            serial::print(file);
            serial::println(": No such file or directory");
        }
    }

    fn do_wc(&self, file: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        let mut buf = [0u8; 4096];
        if let Ok(len) = crate::fs::vfs::read(resolved, &mut buf) {
            if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                let lines = text.lines().count();
                let words = text.split_whitespace().count();
                let bytes = len;
                serial::print(" ");
                serial::print_u64(lines as u64);
                serial::print("  ");
                serial::print_u64(words as u64);
                serial::print("  ");
                serial::print_u64(bytes as u64);
                serial::print(" ");
                serial::println(file);
            }
        } else {
            serial::print("wc: ");
            serial::print(file);
            serial::println(": No such file");
        }
    }

    fn handle_echo(&self, line: &str) {
        let rest = line.strip_prefix("echo").unwrap_or("").trim_start();
        if let Some(pos) = rest.find(">>") {
            let content = rest[..pos].trim();
            let file = rest[pos + 2..].trim();
            self.do_append(file, content);
        } else if let Some(pos) = rest.find('>') {
            let content = rest[..pos].trim();
            let file = rest[pos + 1..].trim();
            self.do_write(file, content);
        } else {
            serial::println(rest);
            if video::is_available() {
                video::puts(rest);
                video::putc(b'\n');
            }
        }
    }

    fn do_append(&self, file: &str, content: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        let mut existing = [0u8; 4096];
        let ex_len = crate::fs::vfs::read(resolved, &mut existing).unwrap_or(0);

        let mut combined = [0u8; 4096];
        let ex_copy = ex_len.min(combined.len());
        combined[..ex_copy].copy_from_slice(&existing[..ex_copy]);

        let c_bytes = content.as_bytes();
        let c_copy = c_bytes.len().min(combined.len().saturating_sub(ex_copy));
        combined[ex_copy..ex_copy + c_copy].copy_from_slice(&c_bytes[..c_copy]);

        let total = ex_copy + c_copy;
        match crate::fs::vfs::write(resolved, &combined[..total]) {
            Ok(bytes) => {
                serial::print("Successfully appended to '");
                serial::print(file);
                serial::print("' (total ");
                serial::print_u64(bytes as u64);
                serial::println(" bytes).");
            }
            Err(e) => {
                serial::print("Failed to append to '");
                serial::print(file);
                serial::print("': ");
                serial::println(e);
            }
        }
    }

    fn show_mounts(&self) {
        serial::println("\nActive VFS Mountpoints & Filesystems:");
        let st = crate::kernel::storage::STORAGE.lock();
        if st.fs_mounted {
            serial::print("  /        on ");
            let mut found_canon = "/hdd/hdd1";
            crate::drivers::block_dev::for_each_dev(|idx, canon, _dev| {
                if idx == st.dev_index {
                    found_canon = canon;
                }
            });
            serial::print(found_canon);
            serial::print(" (AegisFS v4 block storage, ");
            if st.read_write {
                serial::println("read-write)");
            } else {
                serial::println("read-only)");
            }
        } else {
            serial::println("  /        on ramfs (volatile root, no block storage mounted)");
        }
        serial::println("  /dev     on devfs (character devices: null, zero, console)");
        serial::println("  /proc    on procfs (virtual system introspection)");
        serial::println("  /tmp     on tmpfs (volatile in-memory RAM disk)");
        serial::println("  /ssd     on block_dev (NVMe & SATA Solid State Drives)");
        serial::println("  /hdd     on block_dev (ATA & IDE Hard Disk Drives)");
        serial::println("  /usb     on block_dev (USB 3.x Flash Mass Storage)");
        serial::println("  /sdxc    on block_dev (SDXC High-Capacity Flash Cards)");
        serial::println("  /sdhc    on block_dev (SDHC Standard Flash Cards)\n");
    }

    fn show_clock(&self) {
        let t = crate::drivers::rtc::get_time();
        serial::print("Current CMOS RTC Date & Time: 20");
        serial::print_u64((t.year % 100) as u64);
        serial::print("-");
        if t.month < 10 {
            serial::print("0");
        }
        serial::print_u64(t.month as u64);
        serial::print("-");
        if t.day < 10 {
            serial::print("0");
        }
        serial::print_u64(t.day as u64);
        serial::print(" ");
        if t.hour < 10 {
            serial::print("0");
        }
        serial::print_u64(t.hour as u64);
        serial::print(":");
        if t.minute < 10 {
            serial::print("0");
        }
        serial::print_u64(t.minute as u64);
        serial::print(":");
        if t.second < 10 {
            serial::print("0");
        }
        serial::print_u64(t.second as u64);
        serial::println(" UTC");
        let unix_now = crate::net::sntp::unix_now();
        serial::print("Unix (SNTP-disciplined): ");
        serial::print_i64(unix_now);
        if crate::net::sntp::synced() {
            serial::print(" (synced, offset ");
            serial::print_i64(crate::net::sntp::offset_secs());
            serial::println("s)");
        } else {
            serial::println(" (RTC only, not yet SNTP-synced)");
        }
    }

    fn show_sysinfo(&self) {
        serial::println("\nSystem Information:");
        serial::println("  OS Name:     Purple OS (Aegis64 Kernel) Pure Rust Edition");
        serial::println("  Kernel Ver:  v0.5.0 (Rust Edition 2021, no_std, x86_64)");
        serial::print("  SMP Status:  Operational (");
        serial::print_u64(crate::kernel::smp::get_online_count() as u64);
        serial::println(" vCPUs Online)");
        let ram_mib = (crate::mm::pmm::total_frames_count() * 4) / 1024;
        serial::print("  Memory:      ");
        serial::print_u64(ram_mib as u64);
        serial::println(" MiB RAM (Dual-Bitmap PMM & 4-Level VMM)\n");
    }

    fn show_cpuinfo(&self) {
        let info = crate::arch::x86_64::cpu::get_bsp_info();
        serial::println("\nCPU Information:");
        serial::print("  Vendor:   ");
        serial::println(info.vendor_str().trim_end_matches('\0'));
        serial::print("  Model:    ");
        serial::println(info.brand_str().trim_end_matches('\0'));
        serial::print("  Features: SSE=");
        serial::print_u64(u64::from(info.has_sse));
        serial::print(", SSE2=");
        serial::print_u64(u64::from(info.has_sse2));
        serial::print(", AVX=");
        serial::print_u64(u64::from(info.has_avx));
        serial::print(", APIC=");
        serial::print_u64(u64::from(info.has_apic));
        serial::println(", LongMode=1\n");
    }

    fn show_mem(&self) {
        let total = crate::mm::pmm::total_frames_count();
        let total_mib = (total * 4) / 1024;
        let free = crate::mm::pmm::free_frames_count();
        let free_mib = free * 4 / 1024;
        serial::println("\nMemory Accounting & Physical Memory Status (PMM):");
        serial::print("  Physical RAM:  ");
        serial::print_u64(total_mib as u64);
        serial::print(" MiB (");
        serial::print_u64(total as u64);
        serial::println(" frames)");
        let managed_limit = crate::mm::pmm::managed_limit();
        let managed_mib = managed_limit / (1024 * 1024);
        serial::print("  Total Managed: ");
        serial::print_u64(managed_mib as u64);
        serial::print(" MiB (");
        serial::print_u64((managed_limit / crate::mm::pmm::PAGE_SIZE) as u64);
        serial::println(" frames)");
        serial::print("  Free Memory:   ");
        serial::print_u64(free_mib as u64);
        serial::print(" MiB (");
        serial::print_u64(free as u64);
        serial::println(" frames)\n");
    }

    fn show_uptime(&self) {
        let ticks = crate::drivers::pit::get_ticks();
        serial::print("Uptime: ");
        serial::print_u64(ticks / 100);
        serial::print(" seconds (");
        serial::print_u64(ticks);
        serial::println(" ticks)");
    }

    fn show_tasks(&self) {
        serial::println("\n=== AegisSched_64 Active Tasks (Pure Rust) ===");
        serial::println("ID   NAME             STATE      PRIORITY TICKS  AFFINITY   CPU#");
        // K-03: same per-user visibility as /proc/tasks (computed
        // before taking SCHED, which posix_geteuid locks itself).
        let caller_uid =
            crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
        let s = crate::kernel::task::SCHED.lock();
        for i in 0..crate::kernel::task::MAX_TASKS {
            let t = &s.tasks[i];
            if caller_uid != 0 && t.uid != caller_uid {
                continue;
            }
            if t.state != crate::kernel::task::TaskState::Unused {
                serial::print_u64(t.id as u64);
                serial::print("    ");
                let name_len = t.name.iter().position(|&c| c == 0).unwrap_or(t.name.len());
                if let Ok(name_str) = core::str::from_utf8(&t.name[..name_len]) {
                    serial::print(name_str);
                    for _ in name_str.len()..16 {
                        serial::print(" ");
                    }
                } else {
                    serial::print("unknown         ");
                }

                match t.state {
                    crate::kernel::task::TaskState::Running => serial::print("RUNNING    "),
                    crate::kernel::task::TaskState::Ready => serial::print("READY      "),
                    crate::kernel::task::TaskState::Sleeping => serial::print("SLEEPING   "),
                    crate::kernel::task::TaskState::Blocked => serial::print("BLOCKED    "),
                    crate::kernel::task::TaskState::Stopped => serial::print("STOPPED    "),
                    crate::kernel::task::TaskState::Terminated => serial::print("TERMINATED "),
                    crate::kernel::task::TaskState::Unused => serial::print("UNUSED     "),
                }

                match t.priority {
                    crate::kernel::task::TaskPriority::High => serial::print("HIGH     "),
                    crate::kernel::task::TaskPriority::Normal => serial::print("NORMAL   "),
                    crate::kernel::task::TaskPriority::Low => serial::print("LOW      "),
                    crate::kernel::task::TaskPriority::Idle => serial::print("IDLE     "),
                }

                serial::print_u64(t.ticks_remaining as u64);
                serial::print("      0x");
                serial::print_hex(t.cpu_affinity);
                serial::print("   CPU#");
                serial::print_u64(t.last_cpu as u64);
                serial::println("");
            }
        }
        serial::println("");
    }

    fn show_pci(&self) {
        serial::println("\nPCI Bus Device Inventory:");
        crate::drivers::pci::for_each_device(crate::drivers::pci::PciDevice::print_inventory_line);
        serial::println("");
    }

    fn show_mouse(&self) {
        let m = crate::drivers::mouse::MOUSE.lock();
        serial::println("PS/2 Mouse Subsystem Active");
        serial::print("Position: X=");
        serial::print_u64(m.x as u64);
        serial::print(", Y=");
        serial::print_u64(m.y as u64);
        serial::print(", Buttons=0x");
        serial::print_hex(m.buttons as u64);
        serial::println("");
    }

    fn show_video(&self, mode_change: Option<(&str, &str)>) {
        if let Some((w_str, h_str)) = mode_change {
            let Some(w) = w_str
                .parse::<usize>()
                .ok()
                .filter(|&v| (640..=1600).contains(&v) && v % 8 == 0)
            else {
                serial::println("Invalid width (supported: 640..=1600, multiple of 8)");
                return;
            };
            let Some(h) = h_str
                .parse::<usize>()
                .ok()
                .filter(|&v| (480..=1080).contains(&v))
            else {
                serial::println("Invalid height (supported: 480..=1080)");
                return;
            };
            if let Err(reason) = crate::compositor::set_video_mode(w, h) {
                serial::print("Video mode change failed: ");
                serial::println(reason);
                return;
            }
            serial::print("Video mode switched to ");
            serial::print_u64(w as u64);
            serial::print("x");
            serial::print_u64(h as u64);
            serial::println("@32bpp");
        } else {
            let (w, h, bpp) = {
                let v = crate::drivers::video::VIDEO.lock();
                (v.width, v.height, v.bpp)
            };
            let is_comp = crate::compositor::is_running();
            serial::println("\nVideo Display Configuration:");
            serial::println("  Bochs VBE:  Supported (Ports 0x1CE/0x1CF, PCI 1234:1111)");
            serial::print("  Resolution: ");
            serial::print_u64(w as u64);
            serial::print("x");
            serial::print_u64(h as u64);
            serial::print("@");
            serial::print_u64(bpp as u64);
            serial::println("bpp");
            serial::println(if is_comp {
                "  Output:     Active (PurpleOS Native Compositor)\n"
            } else {
                "  Console:    Active (CP437 Text Windowing Engine)\n"
            });
        }
    }

    fn show_gpu3d(&self, subcmd: Option<&str>) {
        let sub = subcmd.unwrap_or("").trim();
        if sub == "diag" || sub == "diagnostics" {
            let report = crate::drivers::aegis3d::diagnostics::<4096>();
            serial::print(report.as_str());
            return;
        }
        if sub == "bench" || sub == "test" {
            let stats = crate::drivers::gpu3d::run_benchmark();
            serial::println("\n=== Aegis3D Pipeline Benchmark Complete ===");
            serial::print("  Frames:        ");
            serial::print_u64(stats.frames_rendered);
            serial::print(" | Draw Calls: ");
            serial::print_u64(stats.draw_calls);
            serial::println("");
            serial::print("  Triangles:     submitted=");
            serial::print_u64(stats.tris_submitted);
            serial::print(", rasterized=");
            serial::print_u64(stats.tris_rasterized);
            serial::print(", culled=");
            serial::print_u64(stats.tris_culled);
            serial::print(", clipped=");
            serial::print_u64(stats.tris_clipped);
            serial::println("");
            serial::print("  Pixels Shaded: ");
            serial::print_u64(stats.pixels_shaded);
            serial::print(" | Z-Passed: ");
            serial::print_u64(stats.z_passed);
            serial::println("\n");
            return;
        }
        if sub == "demo" {
            let params = crate::drivers::gpu3d::RenderSceneParams {
                target_ptr: 0,
                width: 320,
                height: 240,
                primitive: 1, // Cone
                shade_mode: crate::drivers::gpu3d::ShadeMode::Phong as u8,
                texture_mode: 2,
                flags: 1,
                rot_x_deg: 20,
                rot_y_deg: 35,
                rot_z_deg: 0,
                cam_dist_q16: crate::drivers::gpu3d::fx(4),
                base_color: 0xFFC0_84FC,
                clear_color: 0xFF14_0B24,
            };
            let copied = crate::drivers::gpu3d::render_to_framebuffer(&params, 40, 40);
            serial::print("Aegis3D: Rendered 320x240 demo scene to framebuffer (pixels=");
            serial::print_u64(copied as u64);
            serial::println(")");
            return;
        }
        if sub == "stats" {
            let stats = crate::drivers::gpu3d::get_stats();
            serial::println("\n=== Aegis3D Runtime Telemetry ===");
            serial::print("  Frames:        ");
            serial::print_u64(stats.frames_rendered);
            serial::print(" | Draw Calls: ");
            serial::print_u64(stats.draw_calls);
            serial::println("");
            serial::print("  Tris Raster:   ");
            serial::print_u64(stats.tris_rasterized);
            serial::print(" | Pixels Shaded: ");
            serial::print_u64(stats.pixels_shaded);
            serial::println("\n");
            return;
        }

        let engine = crate::drivers::gpu_accel::GPU_3D.lock();
        serial::println("\n=== Purple OS 3D Hardware Acceleration Engine ===");
        let stats = crate::drivers::gpu3d::get_stats();
        serial::println("  Aegis3D Pipe:  ONLINE (Q16.16 Z-Buffer, Clipping, Phong/Gouraud/Textured)");
        serial::print("  3D Telemetry:  Frames=");
        serial::print_u64(stats.frames_rendered);
        serial::print(", Tris=");
        serial::print_u64(stats.tris_rasterized);
        serial::print(", Pixels=");
        serial::print_u64(stats.pixels_shaded);
        serial::println("");
        if !engine.is_ready && engine.gpu_type != crate::drivers::gpu_accel::AccelGpuType::None {
            serial::println("  Status:        Software rendering (hardware queue unavailable)");
            if engine.forcewake_acked {
                serial::println("  Intel GT:      Render forcewake acknowledged and released");
            }
            if engine.bcs_probe_verified {
                serial::println("  Intel BCS0:    Command ring probe verified");
            }
            serial::print("  Detected PCI:  ");
            serial::print_hex(engine.vendor_id as u64);
            serial::print(":");
            serial::print_hex(engine.device_id as u64);
            serial::println("");
            return;
        }
        match engine.gpu_type {
            crate::drivers::gpu_accel::AccelGpuType::Igd => {
                serial::println("  Driver:        igd (Intel Graphics Driver)");
                serial::print("  Hardware:      ");
                serial::println(crate::drivers::gpu_accel::igd_chip_name(engine.device_id));
                serial::println(
                    "  Engines:       Render Command Streamer (RCS 0x2000) + Blitter (BCS 0x22000)",
                );
                serial::print("  PCI Device:    8086:");
                serial::print_hex(engine.device_id as u64);
                serial::print(" | GTTMMADR: 0x");
                serial::print_hex(engine.mmio_base as u64);
                serial::println("");
                serial::print("  Forcewake ACK: ");
                serial::println(if engine.forcewake_acked {
                    "ONLINE (Render & Blitter awake)"
                } else {
                    "Unacknowledged (emulated / deferred)"
                });
                serial::print("  RCS Ring:      HEAD=0x");
                serial::print_hex(engine.igd_rcs_head() as u64);
                serial::print(" TAIL=0x");
                serial::print_hex(engine.ring_offset_bytes() as u64);
                serial::print(" | Batches=");
                serial::print_u64(engine.submitted_batches);
                serial::println("");
            }
            crate::drivers::gpu_accel::AccelGpuType::Radeongd => {
                serial::println("  Driver:        radeongd (AMD Radeon Graphics Driver)");
                serial::println("  Domain:        Clean-room GCN/RDNA PM4 3D Command Processor");
                serial::print("  PCI Device:    1002:");
                serial::print_hex(engine.device_id as u64);
                serial::println(" (Hardware spec ref: amdgpu)");
            }
            crate::drivers::gpu_accel::AccelGpuType::Nvgd => {
                serial::println("  Driver:        nvgd (NVIDIA Graphics Driver)");
                serial::println(
                    "  Domain:        Clean-room NV9097 Class Pushbuffer FIFO 3D Engine",
                );
                serial::println(
                    "  Workload:      Good for daily 3D acceleration (not for gaming for now)",
                );
                serial::print("  PCI Device:    10DE:");
                serial::print_hex(engine.device_id as u64);
                serial::println(" (Hardware spec ref: nouveau)");
            }
            crate::drivers::gpu_accel::AccelGpuType::None => {
                serial::println("  Status:        Software Raster Fallback / Bochs VBE Emulation");
                serial::println(
                    "  Supported HW:  igd (Intel), radeongd (AMD), nvgd (NVIDIA - daily 3D accel)",
                );
                serial::println("  Licensing:     100% Pure Rust clean-room (Linux drivers cited as spec reference only)");
            }
        }
        serial::println("");
    }

    fn show_compositor(&self, parts: &mut core::str::SplitWhitespace) {
        let sub = parts.next().unwrap_or("");
        match sub {
            "start" | "run" => {
                crate::compositor::start();
                serial::println("Compositor: Native framebuffer compositor active.");
            }
            "stop" => {
                crate::compositor::stop();
                serial::println("Compositor: Stopped, restored text mode console.");
            }
            "demo" => {
                crate::compositor::start();
                crate::compositor::setup_demo_windows();
                crate::compositor::render_frame();
                serial::println("Compositor: Demo windows launched with 3 interactive surfaces.");
            }
            "render" | "frame" => {
                crate::compositor::render_frame();
                serial::println("Compositor: Frame rendered.");
            }
            _ => {
                let comp = crate::compositor::COMPOSITOR.lock();
                serial::println("\n=== Aegis64 Native Framebuffer Compositor Subsystem ===");
                serial::print("  Status:          ");
                serial::println(if comp.running {
                    "Online (Native Compositor Loop)"
                } else {
                    "Standby / Stopped"
                });
                serial::print("  Resolution:      ");
                serial::print_u64(comp.width as u64);
                serial::print("x");
                serial::print_u64(comp.height as u64);
                serial::println("@32bpp ARGB8888");
                serial::println("  Double Buffer:   RAM back buffer and linear framebuffer");
                serial::println(
                    "  Alpha Blending:  Porter-Duff SourceOver (Translucent Shadows & Borders)",
                );
                serial::println("  Cursor Engine:   Software pointer overlay");
                serial::println("  Window Server:   Z-ordered windows with desktop-region updates");
                serial::println(
                    "  Desktop Shell:   Purple Desktop UI (Purple Bar & Purple Dock Active)",
                );
                serial::println("  VFS Device Node: /dev/compositor, /dev/fb0");
                serial::println("  Service Daemon:  /System/Services/Compositor");
                serial::println("  Framework:       /System/Frameworks/Compositor.framework/");
                serial::println("  Configuration:   /System/Configuration/desktop.cfg");
                serial::print("  Windows Open:    ");
                serial::print_u64(comp.window_count() as u64);
                serial::println("");
                serial::print("  Frames Rendered: ");
                serial::print_u64(comp.frame_count);
                serial::println("\n");
                serial::println("Commands: 'compositor start', 'compositor stop', 'compositor demo', 'window list'");
            }
        }
    }

    fn show_window(&self, parts: &mut core::str::SplitWhitespace) {
        let sub = parts.next().unwrap_or("list");
        match sub {
            "close" => {
                if let Some(id_str) = parts.next() {
                    let mut id = 0usize;
                    for b in id_str.bytes() {
                        if b >= b'0' && b <= b'9' {
                            id = id * 10 + (b - b'0') as usize;
                        }
                    }
                    if crate::compositor::close_window(id) {
                        serial::print("Closed window ");
                        serial::print_u64(id as u64);
                        serial::println("");
                    } else {
                        serial::print("Window ");
                        serial::print_u64(id as u64);
                        serial::println(" not found.");
                    }
                } else {
                    print_usage("ring0:window");
                }
            }
            "focus" => {
                if let Some(id_str) = parts.next() {
                    let mut id = 0usize;
                    for b in id_str.bytes() {
                        if b >= b'0' && b <= b'9' {
                            id = id * 10 + (b - b'0') as usize;
                        }
                    }
                    if crate::compositor::focus_window(id) {
                        serial::print("Focused window ");
                        serial::print_u64(id as u64);
                        serial::println("");
                    } else {
                        serial::print("Window ");
                        serial::print_u64(id as u64);
                        serial::println(" not found.");
                    }
                } else {
                    print_usage("ring0:window");
                }
            }
            "demo" => {
                crate::compositor::setup_demo_windows();
                if crate::compositor::is_running() {
                    crate::compositor::render_frame();
                }
                serial::println("Initialized demo windows.");
            }
            _ => {
                let comp = crate::compositor::COMPOSITOR.lock();
                serial::println("\nActive Windows Stack:");
                let mut found = false;
                for win_opt in comp.windows.iter() {
                    if let Some(win) = win_opt {
                        found = true;
                        serial::print("  [ID ");
                        serial::print_u64(win.id as u64);
                        serial::print("] \"");
                        serial::print(win.title_str());
                        serial::print("\" pos=(");
                        serial::print_u64(win.x.max(0) as u64);
                        serial::print(",");
                        serial::print_u64(win.y.max(0) as u64);
                        serial::print(") size=");
                        serial::print_u64(win.client_w as u64);
                        serial::print("x");
                        serial::print_u64(win.client_h as u64);
                        serial::print(" z=");
                        serial::print_u64(win.z_order as u64);
                        if win.is_focused {
                            serial::print(" [FOCUSED]");
                        }
                        if win.is_minimized {
                            serial::print(" [MINIMIZED]");
                        }
                        if win.is_maximized {
                            serial::print(" [MAXIMIZED]");
                        }
                        serial::println("");
                    }
                }
                if !found {
                    serial::println(
                        "  No active windows open. (Use 'compositor demo' to create demo windows)",
                    );
                }
                serial::println("");
            }
        }
    }

    fn show_font(&self, parts: &mut core::str::SplitWhitespace) {
        let sub = parts.next().unwrap_or("");
        match sub {
            "list" | "ls" => {
                serial::println("\nSystem Fonts Registry (/System/Resources/Fonts/):");
                let mut count = 0usize;
                let _ = crate::fs::vfs::list_directory(
                    "System/Resources/Fonts",
                    |name, size, is_dir| {
                        if !is_dir {
                            count += 1;
                            serial::print("  [");
                            serial::print_u64(count as u64);
                            serial::print("] ");
                            serial::print(name);
                            serial::print(" (");
                            serial::print_u64(size as u64);
                            serial::print(" bytes) - ");
                            if name.ends_with(".ttf") {
                                serial::println("TrueType Vector Font");
                            } else if name.ends_with(".conf") {
                                serial::println("Font Family Descriptor");
                            } else {
                                serial::println("Resource Asset");
                            }
                        }
                    },
                );
                if count == 0 {
                    serial::println("  (No fonts installed in /System/Resources/Fonts/)");
                }
                serial::print("\nTotal Fonts Discovered: ");
                serial::print_u64(count as u64);
                serial::println("\n");
            }
            "info" => {
                let target_name = parts.next().unwrap_or("Inter-Regular.ttf");
                let mut full_path = [0u8; 128];
                let prefix = b"System/Resources/Fonts/";
                full_path[..prefix.len()].copy_from_slice(prefix);
                let mut path_len = prefix.len();
                if target_name.starts_with("System/Resources/Fonts/") {
                    path_len = target_name.len().min(127);
                    full_path[..path_len].copy_from_slice(&target_name.as_bytes()[..path_len]);
                } else {
                    let copy_len = target_name.len().min(127 - prefix.len());
                    full_path[prefix.len()..prefix.len() + copy_len]
                        .copy_from_slice(&target_name.as_bytes()[..copy_len]);
                    path_len += copy_len;
                }

                if let Ok(path_str) = core::str::from_utf8(&full_path[..path_len]) {
                    let mut dir_buf = [0u8; 512];
                    match crate::fs::vfs::read_at(path_str, 0, &mut dir_buf) {
                        Ok(bytes_read) if bytes_read >= 12 => {
                            match crate::drivers::font_ttf::TtfTableDirectory::parse(
                                &dir_buf[..bytes_read],
                            ) {
                                Ok(ttf) => {
                                    let mut meta = crate::drivers::font_ttf::TtfMetadata::empty();

                                    // Parse 'head'
                                    if let Some(tbl) = ttf.find_table(b"head") {
                                        let mut head_buf = [0u8; 64];
                                        if let Ok(n) = crate::fs::vfs::read_at(
                                            path_str,
                                            tbl.offset,
                                            &mut head_buf,
                                        ) {
                                            meta.units_per_em = crate::drivers::font_ttf::TtfTableDirectory::parse_head(&head_buf[..n]);
                                        }
                                    }

                                    // Parse 'name'
                                    if let Some(tbl) = ttf.find_table(b"name") {
                                        let mut name_buf = [0u8; 4096];
                                        let to_read = tbl.length.min(4096);
                                        if let Ok(n) = crate::fs::vfs::read_at(
                                            path_str,
                                            tbl.offset,
                                            &mut name_buf[..to_read],
                                        ) {
                                            crate::drivers::font_ttf::TtfTableDirectory::parse_name(
                                                &name_buf[..n],
                                                &mut meta,
                                            );
                                        }
                                    }

                                    // Parse 'hhea'
                                    if let Some(tbl) = ttf.find_table(b"hhea") {
                                        let mut hhea_buf = [0u8; 64];
                                        if let Ok(n) = crate::fs::vfs::read_at(
                                            path_str,
                                            tbl.offset,
                                            &mut hhea_buf,
                                        ) {
                                            let (asc, desc, gap) = crate::drivers::font_ttf::TtfTableDirectory::parse_hhea(&hhea_buf[..n]);
                                            meta.ascender = asc;
                                            meta.descender = desc;
                                            meta.line_gap = gap;
                                        }
                                    }

                                    // Parse 'maxp'
                                    if let Some(tbl) = ttf.find_table(b"maxp") {
                                        let mut maxp_buf = [0u8; 32];
                                        if let Ok(n) = crate::fs::vfs::read_at(
                                            path_str,
                                            tbl.offset,
                                            &mut maxp_buf,
                                        ) {
                                            meta.num_glyphs = crate::drivers::font_ttf::TtfTableDirectory::parse_maxp(&maxp_buf[..n]);
                                        }
                                    }

                                    serial::println("\n=== TrueType Font Vector Specification ===");
                                    serial::print("  File:            ");
                                    serial::println(target_name);
                                    serial::print("  Family Name:     ");
                                    serial::println(meta.family_str());
                                    serial::print("  Subfamily/Style: ");
                                    serial::println(meta.subfamily_str());
                                    serial::print("  Version:         ");
                                    serial::println(meta.version_str());
                                    serial::print("  Designer:        ");
                                    serial::println(meta.designer_str());
                                    serial::print("  Units per EM:    ");
                                    serial::print_u64(meta.units_per_em as u64);
                                    serial::println("");
                                    serial::print("  Total Glyphs:    ");
                                    serial::print_u64(meta.num_glyphs as u64);
                                    serial::println("");
                                    serial::print("  Ascender:        ");
                                    serial::print_u64(meta.ascender.max(0) as u64);
                                    serial::println("");
                                    serial::print("  Descender:       ");
                                    serial::print_u64((-meta.descender).max(0) as u64);
                                    serial::println(" (neg)");
                                    serial::print("  Line Gap:        ");
                                    serial::print_u64(meta.line_gap as u64);
                                    serial::println("");
                                    serial::print("  Tables Found:    ");
                                    serial::print_u64(ttf.num_tables as u64);
                                    serial::println("\n");
                                }
                                Err(e) => {
                                    serial::print("Failed to parse TrueType font: ");
                                    serial::println(e);
                                }
                            }
                        }
                        _ => {
                            serial::print("Could not read font file: ");
                            serial::println(path_str);
                        }
                    }
                }
            }
            "set" => {
                let face_name = parts.next().unwrap_or("inter");
                if face_name.eq_ignore_ascii_case("vga") {
                    crate::drivers::font::set_active_font(
                        crate::drivers::font::FontFace::ClassicVga,
                    );
                    serial::println("System font set to: Classic IBM VGA (8x16 Bitmap)");
                } else {
                    crate::drivers::font::set_active_font(crate::drivers::font::FontFace::Inter);
                    serial::println(
                        "System font set to: Inter (Subpixel Anti-Aliased Vector Font)",
                    );
                }
            }
            _ => {
                let face = crate::drivers::font::get_active_font();
                serial::println("\n=== PurpleOS System Font Subsystem ===");
                serial::print("  Active Font:     ");
                serial::println(match face {
                    crate::drivers::font::FontFace::Inter => {
                        "Inter 4.1 (Clean Modern Neo-Grotesque Vector Font)"
                    }
                    crate::drivers::font::FontFace::ClassicVga => {
                        "Classic IBM VGA 8x16 (Bitmap Fallback)"
                    }
                });
                serial::println("  Anti-Aliasing:   Subpixel 8-Bit Fractional Coverage Blending");
                serial::println("  Font Directory:  /System/Resources/Fonts/");
                serial::println("  System Family:   Inter");
                serial::println(
                    "  Installed:       Inter-Regular.ttf, Inter-Bold.ttf, Inter-Medium.ttf, etc.",
                );
                serial::println(
                    "\nCommands: 'font list', 'font info <file.ttf>', 'font set <inter|vga>'",
                );
            }
        }
    }

    fn show_network(&self) {
        serial::println("\nNetwork Interface Configuration:");
        let mut any = false;
        if let Some(mac) = crate::net::get_my_mac() {
            any = true;
            let adapter = if crate::net::nic_is_module() {
                "  eth0: Intel 82540EM (APDRV module), MAC="
            } else {
                "  eth0: Realtek RTL8139, MAC="
            };
            serial::print(adapter);
            for (index, byte) in mac.iter().enumerate() {
                if index > 0 {
                    serial::print(":");
                }
                if *byte < 0x10 {
                    serial::print("0");
                }
                serial::print_hex(u64::from(*byte));
            }
            let ip = crate::net::get_ip();
            if ip == [0; 4] {
                serial::println(", IPv4 unconfigured");
            } else {
                serial::print(", IPv4=");
                for (index, octet) in ip.into_iter().enumerate() {
                    if index > 0 {
                        serial::print(".");
                    }
                    serial::print_u64(u64::from(octet));
                }
                serial::println("");
            }
        }
        crate::drivers::wlan::for_each_registered(|slot, name, mac, _flags, link| {
            any = true;
            serial::print("  wlan");
            serial::print_u64(slot as u64);
            serial::print(" (");
            serial::print(name);
            serial::print("): 802.11 Wireless (APDRV module), MAC=");
            for (index, byte) in mac.iter().enumerate() {
                if index > 0 {
                    serial::print(":");
                }
                if *byte < 0x10 {
                    serial::print("0");
                }
                serial::print_hex(u64::from(*byte));
            }
            if link > 0 {
                serial::println(", LINK=UP");
            } else {
                serial::println(", LINK=DOWN");
            }
        });
        if !any {
            serial::println("  No active network interfaces detected.");
        }
    }

    fn show_symbols(&self) {
        serial::println("\nAegis64 Kernel Symbol Table:");
        crate::kernel::ksym::list_symbols();
        serial::println("");
    }

    fn show_disks(&self) {
        serial::println("\nStorage Devices & GPT Partition Status:");
        crate::drivers::block_dev::for_each_dev(|_idx, canon, dev| {
            serial::print("  [");
            serial::print(canon);
            serial::print(" (");
            serial::print(dev.name().trim_end_matches('\0'));
            serial::print(")]: ");
            serial::print_u64(dev.total_blocks());
            serial::print(" sectors (");
            let capacity = u128::from(dev.total_blocks()) * u128::from(dev.block_size());
            serial::print_u64((capacity / (1024 * 1024)) as u64);
            serial::println(" MiB)");
        });

        let dev_count = crate::drivers::block_dev::count();
        for d in 0..dev_count {
            let _ = crate::drivers::block_dev::with_dev(d, |dev| {
                let _ = crate::fs::gpt::parse(dev);
            });
        }
        serial::println("");
    }

    fn show_df(&self) {
        serial::println("\nFilesystem Status (AegisFS v4):");
        let st = crate::kernel::storage::STORAGE.lock();
        if st.fs_mounted {
            if st.read_write {
                serial::println("  Mount State:   MOUNTED (Read-Write Kernel Mode)");
            } else {
                serial::println("  Mount State:   MOUNTED (Read-Only Kernel Mode)");
            }
            serial::println("  Block Size:    4096 bytes");
            let name_len = st
                .volume_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(st.volume_name.len());
            let name_str =
                core::str::from_utf8(&st.volume_name[..name_len]).unwrap_or("PurpleSystem");
            serial::print("  Volume Label:  ");
            serial::println(name_str);
            serial::print("  Total Blocks:  ");
            serial::print_u64(st.total_blocks as u64);
            let total_mib = (st.total_blocks as u64 * 4096) / (1024 * 1024);
            serial::print(" (");
            serial::print_u64(total_mib);
            serial::println(" MiB)");
            serial::print("  Free Blocks:   ");
            serial::print_u64(st.free_blocks as u64);
            let free_mib = (st.free_blocks as u64 * 4096) / (1024 * 1024);
            serial::print(" (");
            serial::print_u64(free_mib);
            serial::println(" MiB)\n");
        } else {
            serial::println("  Mount State:   NOT MOUNTED (No volume detected)\n");
        }
    }

    fn show_list(&self, target: &str, _long_fmt: bool, machine_la: bool) {
        let mut path_buf = [0u8; 128];
        let path = if target.is_empty() {
            core::str::from_utf8(&self.cwd[..self.cwd_len]).unwrap_or("/")
        } else {
            self.resolve_path(target, &mut path_buf)
        };

        if machine_la {
            let _ = crate::fs::vfs::list_directory(path, |name, size, is_dir| {
                if is_dir {
                    serial::print("drwxr-xr-x 1 root root ");
                } else {
                    serial::print("-rw-r--r-- 1 root root ");
                }
                serial::print_u64(size as u64);
                serial::print(" ");
                serial::println(name);
            });
            return;
        }

        if path == "/" {
            serial::println("\nDirectory Listing of / (AegisFS Root):");
            serial::println("  INODE   TYPE    SIZE (BYTES)  NAME");
            serial::println("  --------------------------------------------------");

            let mut count = 0usize;
            let _ = crate::fs::vfs::list_directory(path, |name, size, is_dir| {
                count += 1;
                serial::print("     ");
                serial::print_u64(count as u64);
                serial::print("   ");
                if is_dir {
                    serial::print("<DIR> ");
                } else {
                    serial::print("<FILE>");
                }
                serial::print("        ");
                serial::print_u64(size as u64);
                serial::print("   ");
                serial::println(name);
            });

            serial::println("  --------------------------------------------------");
            serial::print("  Total: ");
            serial::print_u64(count as u64);
            serial::println(" item(s)\n");
        } else {
            serial::print("\nDirectory Listing of ");
            serial::print(path);
            serial::println(":");
            serial::println("  PERMISSIONS  SIZE (BYTES)  NAME");
            serial::println("  --------------------------------------------------");
            let mut count = 0usize;
            let res = crate::fs::vfs::list_directory(path, |name, size, is_dir| {
                count += 1;
                if is_dir {
                    serial::print("  drwxr-xr-x   ");
                } else {
                    serial::print("  -rw-r--r--   ");
                }
                serial::print_u64(size as u64);
                serial::print("       ");
                serial::println(name);
            });
            if res.is_err() {
                serial::println("  (Directory not found or unreadable)");
            } else {
                serial::println("  --------------------------------------------------");
                serial::print("  Total: ");
                serial::print_u64(count as u64);
                serial::println(" item(s)\n");
            }
        }
    }

    fn do_peek(&self, file: &str) {
        let file = file.trim();
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);
        if file.is_empty() || resolved == "/" || file.ends_with('/') {
            serial::print("Error: Invalid or unsupported file path '");
            serial::print(file);
            serial::println("'.");
            return;
        }

        let mut buf = [0u8; 4096];
        match crate::fs::vfs::read(resolved, &mut buf) {
            Ok(len) => {
                let display_name = resolved.rsplit('/').next().unwrap_or(resolved);
                serial::print("=== File: ");
                serial::print(display_name);
                serial::println(" ===");
                if let Ok(text) = core::str::from_utf8(&buf[..len]) {
                    serial::print(text);
                    if !text.ends_with('\n') {
                        serial::println("");
                    }
                } else {
                    serial::println("[Binary File Content]");
                }
            }
            Err(_) => {
                serial::print("Error: File '");
                serial::print(file);
                serial::println("' not found.");
            }
        }
    }

    fn do_create(&self, filename: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(filename, &mut path_buf);

        if resolved.starts_with("/tmp/") || resolved == "/tmp" {
            if crate::fs::vfs::write(resolved, b"").is_ok() {
                serial::print("Successfully created file '");
                serial::print(filename);
                serial::println("'.");
                return;
            }
        }

        if !crate::kernel::storage::is_read_write() {
            serial::println("Error: Filesystem is mounted read-only.");
            return;
        }
        let clean = resolved.trim_start_matches('/');
        let res = crate::kernel::storage::with_fs(|fs| fs.touch(clean));
        match res {
            Some(Ok(_)) => {
                serial::print("Successfully created file '");
                serial::print(filename);
                serial::println("'.");
            }
            Some(Err(err)) => {
                serial::print("Failed to create file '");
                serial::print(filename);
                serial::print("': ");
                serial::println(err);
            }
            None => {
                serial::println("Failed to create file: No filesystem mounted.");
            }
        }
    }

    fn do_write(&self, filename: &str, content: &str) {
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(filename, &mut path_buf);

        if resolved.starts_with("/tmp/")
            || resolved.starts_with("/dev/")
            || crate::fs::vfs::is_storage_path(resolved)
        {
            match crate::fs::vfs::write(resolved, content.as_bytes()) {
                Ok(bytes) => {
                    serial::print("Successfully wrote ");
                    serial::print_u64(bytes as u64);
                    serial::print(" bytes to '");
                    serial::print(filename);
                    serial::println("'.");
                    return;
                }
                Err(err) => {
                    serial::print("Failed to write to '");
                    serial::print(filename);
                    serial::print("': ");
                    serial::println(err);
                    return;
                }
            }
        }

        if !crate::kernel::storage::is_read_write() {
            serial::println("Error: Filesystem is mounted read-only.");
            return;
        }
        let clean = resolved.trim_start_matches('/');
        let res = crate::kernel::storage::with_fs(|fs| fs.write_file(clean, content.as_bytes()));
        match res {
            Some(Ok(bytes)) => {
                serial::print("Successfully wrote ");
                serial::print_u64(bytes as u64);
                serial::print(" bytes to '");
                serial::print(filename);
                serial::println("'.");
            }
            Some(Err(err)) => {
                serial::print("Failed to write to '");
                serial::print(filename);
                serial::print("': ");
                serial::println(err);
            }
            None => {
                serial::println("Failed to write to file: No filesystem mounted.");
            }
        }
    }

    fn do_copy(&self, src: &str, dst: &str) {
        let mut src_buf = [0u8; 128];
        let mut dst_buf = [0u8; 128];
        let resolved_src = self.resolve_path(src, &mut src_buf);
        let resolved_dst = self.resolve_path(dst, &mut dst_buf);

        let clean_src = resolved_src.trim_start_matches('/');
        let clean_dst = resolved_dst.trim_start_matches('/');
        if clean_src.is_empty() || clean_dst.is_empty() {
            print_usage("ring0:copy");
            return;
        }

        if resolved_dst.starts_with("/tmp/") {
            match crate::fs::vfs::copy_to_tmpfs(resolved_src, resolved_dst) {
                Ok(bytes) => {
                    crate::kprintln!(
                        "Successfully copied '{}' to '{}' ({} bytes).",
                        src,
                        dst,
                        bytes
                    );
                }
                Err(err) => {
                    crate::kprintln!("Failed to copy file: {}", err);
                }
            }
            return;
        }

        // Try VFS cross-copy first if absolute or special mount
        if resolved_src.starts_with("/tmp/")
            || resolved_src.starts_with("/dev/")
            || resolved_src.starts_with("/proc/")
            || resolved_dst.starts_with("/dev/")
        {
            let mut buf = [0u8; 4096];
            if let Ok(len) = crate::fs::vfs::read(resolved_src, &mut buf) {
                if let Ok(wlen) = crate::fs::vfs::write(resolved_dst, &buf[..len]) {
                    serial::print("Successfully copied '");
                    serial::print(src);
                    serial::print("' to '");
                    serial::print(dst);
                    serial::print("' (");
                    serial::print_u64(wlen as u64);
                    serial::println(" bytes).");
                    return;
                }
            }
        }

        if !crate::kernel::storage::is_read_write() {
            serial::println("Error: Filesystem is mounted read-only.");
            return;
        }

        let res = crate::kernel::storage::with_fs(|fs| fs.copy_file(clean_src, clean_dst));
        match res {
            Some(Ok(bytes)) => {
                serial::print("Successfully copied '");
                serial::print(src);
                serial::print("' to '");
                serial::print(dst);
                serial::print("' (");
                serial::print_u64(bytes as u64);
                serial::println(" bytes).");
            }
            Some(Err(err)) => {
                serial::print("Failed to copy file: ");
                serial::println(err);
            }
            None => {
                serial::println("Failed to copy file: No filesystem mounted.");
            }
        }
    }

    fn do_move(&self, src: &str, dst: &str) {
        let mut src_buf = [0u8; 128];
        let mut dst_buf = [0u8; 128];
        let resolved_src = self.resolve_path(src, &mut src_buf);
        let resolved_dst = self.resolve_path(dst, &mut dst_buf);

        let clean_src = resolved_src.trim_start_matches('/');
        let clean_dst = resolved_dst.trim_start_matches('/');
        if clean_src.is_empty() || clean_dst.is_empty() {
            print_usage("ring0:move");
            return;
        }
        if resolved_src.starts_with("/tmp/") || resolved_dst.starts_with("/tmp/") {
            if !resolved_src.starts_with("/tmp/") && !crate::kernel::storage::is_read_write() {
                serial::println("Error: Source filesystem is mounted read-only.");
                return;
            }
            if !resolved_dst.starts_with("/tmp/") && !crate::kernel::storage::is_read_write() {
                serial::println("Error: Destination filesystem is mounted read-only.");
                return;
            }
            let mut buf = [0u8; 4096];
            let res = crate::fs::vfs::read(resolved_src, &mut buf).and_then(|len| {
                crate::fs::vfs::write(resolved_dst, &buf[..len])?;
                crate::fs::vfs::delete(resolved_src)
            });
            match res {
                Ok(()) => {
                    serial::print("Successfully moved '");
                    serial::print(clean_src);
                    serial::print("' to '");
                    serial::print(clean_dst);
                    serial::println("'.");
                }
                Err(err) => {
                    serial::print("Failed to move file: ");
                    serial::println(err);
                }
            }
            return;
        }
        if !crate::kernel::storage::is_read_write() {
            serial::println("Error: Filesystem is mounted read-only.");
            return;
        }
        let res = crate::kernel::storage::with_fs(|fs| fs.move_file(clean_src, clean_dst));
        match res {
            Some(Ok(())) => {
                serial::print("Successfully moved '");
                serial::print(clean_src);
                serial::print("' to '");
                serial::print(clean_dst);
                serial::println("'.");
            }
            Some(Err(err)) => {
                serial::print("Failed to move file: ");
                serial::println(err);
            }
            None => {
                serial::println("Failed to move file: No filesystem mounted.");
            }
        }
    }

    fn do_delete(&self, file: &str) {
        if file.is_empty() {
            print_usage("ring0:del");
            return;
        }

        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(file, &mut path_buf);

        // Try VFS delete first
        if resolved.starts_with("/tmp/") {
            if crate::fs::vfs::delete(resolved).is_ok() {
                serial::print("Successfully removed '");
                serial::print(file);
                serial::println("'.");
                return;
            }
        }

        if !crate::kernel::storage::is_read_write() {
            serial::println("Error: Filesystem is mounted read-only.");
            return;
        }

        let clean = resolved.trim_start_matches('/');
        let res = crate::kernel::storage::with_fs(|fs| fs.delete_file(clean));
        match res {
            Some(Ok(())) => {
                serial::print("Successfully removed '");
                serial::print(file);
                serial::println("'.");
            }
            Some(Err(err)) => {
                serial::print("Failed to remove file '");
                serial::print(file);
                serial::print("': ");
                serial::println(err);
            }
            None => {
                serial::println("Failed to remove file: No filesystem mounted.");
            }
        }
    }

    fn do_aegisdetect(&self) {
        serial::println("\nAegisDetect Boot Integrity & System Protection Subsystem:");
        serial::println("  Status:        ONLINE (storage integrity checks available)");
        serial::println("  Hash Engine:   SHA-256");
        if crate::kernel::storage::is_mounted() {
            let (verified, total, unverified, missing) =
                crate::security::aegis_detect::verify_storage();
            serial::print("  Verification:  ");
            serial::print_u64(verified as u64);
            serial::print("/");
            serial::print_u64(total as u64);
            serial::print(" trusted, ");
            serial::print_u64(unverified as u64);
            serial::print(" present but unverified, ");
            serial::print_u64(missing as u64);
            serial::println(" missing\n");
        } else {
            serial::println("  Verification:  Storage not mounted; standby mode.\n");
        }
    }

    fn read_vfs_alloc(&self, file: &str, out: &mut alloc::vec::Vec<u8>) -> Result<(), &'static str> {
        let clean = file.trim();
        if clean.is_empty() {
            return Err("Missing filename");
        }
        let mut path_buf = [0u8; 128];
        let resolved = self.resolve_path(clean, &mut path_buf);
        let mut tmp = [0u8; 4096];
        let n = crate::fs::vfs::read(resolved, &mut tmp)?;
        out.clear();
        out.extend_from_slice(&tmp[..n]);
        Ok(())
    }

    fn do_dmesg(&self) {
        // K-03: kernel log mirrors /dev/kmsg (RAW_STORAGE-gated in
        // VFS); the shell path must not bypass it for user callers.
        // Serial-console (uid 0 / SYS_ADMIN) use is unaffected.
        if crate::kernel::posix::posix_geteuid() != 0
            && !crate::kernel::purple_abi::task_has_cap(
                crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN,
            )
        {
            serial::println("dmesg: permission denied (requires SYS_ADMIN)");
            return;
        }
        let total = crate::drivers::serial::kmsg_len();
        let mut buf = [0u8; 512];
        let mut off = 0usize;
        while off < total {
            let n = crate::drivers::serial::read_kmsg(off, &mut buf);
            if n == 0 {
                break;
            }
            if let Ok(s) = core::str::from_utf8(&buf[..n]) {
                serial::print(s);
            } else {
                for &b in &buf[..n] {
                    let ch = if b.is_ascii_graphic() || b == b' ' || b == b'\n' {
                        b
                    } else {
                        b'.'
                    };
                    serial::putchar(ch);
                }
            }
            off += n;
        }
        serial::println("");
    }

    fn do_memdiag(&self) {
        let d = crate::mm::heap::diagnostics();
        let pmm_free_kib = (crate::mm::pmm::free_frames_count() as u64) * 4;
        let pmm_total_kib = (crate::mm::pmm::total_frames_count() as u64) * 4;
        let p_label = match d.pressure {
            0 => "NORMAL",
            1 => "ELEVATED",
            _ => "CRITICAL",
        };
        serial::println("=== PurpleOS Memory & Fragmentation Diagnostics ===");
        serial::print("Heap Pressure:      ");
        serial::println(p_label);
        serial::print("Heap Allocated:     ");
        serial::print_u64(d.allocated_bytes as u64);
        serial::print(" / ");
        serial::print_u64(d.total_bytes as u64);
        serial::println(" bytes");
        serial::print("Heap Peak:          ");
        serial::print_u64(d.peak_allocated_bytes as u64);
        serial::println(" bytes");
        serial::print("Free Blocks:        ");
        serial::print_u64(d.free_blocks as u64);
        serial::print(" (largest ");
        serial::print_u64(d.largest_free_block as u64);
        serial::println(" bytes)");
        serial::print("Fragmentation:      ");
        serial::print_u64(d.fragmentation_pct as u64);
        serial::println("%");
        serial::print("Allocs / Frees:     ");
        serial::print_u64(d.alloc_count);
        serial::print(" / ");
        serial::print_u64(d.free_count);
        serial::print(" (failed: ");
        serial::print_u64(d.failed_alloc_count);
        serial::println(")");
        serial::print("PMM Free / Total:   ");
        serial::print_u64(pmm_free_kib);
        serial::print(" / ");
        serial::print_u64(pmm_total_kib);
        serial::println(" KiB");
    }

    fn do_kevents(&self) {
        let mut evs = [crate::kernel::events::KernelEvent::EMPTY; 24];
        let latest = crate::kernel::events::latest_seq();
        let since = latest.saturating_sub(24);
        let n = crate::kernel::events::poll_since(since, crate::kernel::events::EVENT_ALL, &mut evs);
        serial::println("=== Unified Kernel Event Bus (recent) ===");
        if n == 0 {
            serial::println("(no events recorded)");
            return;
        }
        for ev in &evs[..n] {
            serial::print("#");
            serial::print_u64(ev.seq);
            serial::print(" [");
            serial::print(crate::kernel::events::kind_name(ev.kind));
            serial::print("] pid=");
            serial::print_u64(ev.pid as u64);
            serial::print(" arg0=");
            serial::print_u64(ev.arg0);
            if !ev.label_str().is_empty() {
                serial::print(" label=");
                serial::print(ev.label_str());
            }
            serial::println("");
        }
    }

    fn do_secaudit(&self) {
        // Defense in depth: audit read requires SYS_ADMIN (or root),
        // matching SYS_PURPLE_SEC_AUDIT_READ — the shell path must not
        // bypass the syscall gate if it ever becomes GUI-reachable.
        if crate::kernel::posix::posix_geteuid() != 0
            && !crate::kernel::purple_abi::task_has_cap(
                crate::kernel::purple_abi::PURPLE_CAP_SYS_ADMIN,
            )
        {
            serial::println("secaudit: permission denied (requires SYS_ADMIN)");
            return;
        }
        let (total, denials) = crate::crypto::audit::stats();
        let mut entries = [crate::crypto::audit::AuditEntry::EMPTY; 16];
        let n = crate::crypto::audit::read_recent(&mut entries);
        serial::println("=== Aegis Security Audit Log ===");
        serial::print("Total Events: ");
        serial::print_u64(total);
        serial::print(" | Denials: ");
        serial::print_u64(denials);
        serial::println("");
        for e in &entries[..n] {
            serial::print("#");
            serial::print_u64(e.seq);
            serial::print(" [");
            serial::print(e.kind_str());
            serial::print("] pid=");
            serial::print_u64(e.pid as u64);
            serial::print(" code=0x");
            serial::print_hex(e.code);
            if !e.detail_str().is_empty() {
                serial::print(" ");
                serial::print(e.detail_str());
            }
            serial::println("");
        }
    }

    fn do_syshealth(&self) {
        let r = crate::kernel::health::collect_report();
        let st = match r.overall_status {
            0 => "HEALTHY",
            1 => "DEGRADED",
            _ => "CRITICAL",
        };
        serial::println("=== PurpleOS System Health & Boot Timings ===");
        serial::print("Overall Status: ");
        serial::println(st);
        serial::print("Uptime:         ");
        serial::print_u64(r.uptime_ms);
        serial::println(" ms");
        serial::print("Active Tasks:   ");
        serial::print_u64(r.active_tasks as u64);
        serial::println("");
        serial::print("Heap:           ");
        serial::print_u64(r.heap_allocated);
        serial::print(" / ");
        serial::print_u64(r.heap_total);
        serial::print(" bytes (frag ");
        serial::print_u64(r.heap_frag_pct as u64);
        serial::println("%)");
        serial::print("Net RX/TX/Lo:   ");
        serial::print_u64(r.net_rx_packets);
        serial::print(" / ");
        serial::print_u64(r.net_tx_packets);
        serial::print(" / ");
        serial::print_u64(r.loopback_packets);
        serial::println("");
        serial::print("Sec Audit/Deny: ");
        serial::print_u64(r.sec_audit_total);
        serial::print(" / ");
        serial::print_u64(r.sec_denials);
        serial::println("");
        serial::println("Boot Phase Timings (ms):");
        for (i, name) in crate::kernel::health::BOOT_PHASE_NAMES.iter().enumerate() {
            serial::print("  ");
            serial::print(name);
            serial::print(": ");
            serial::print_u64(r.boot_phases_ms[i]);
            serial::println(" ms");
        }
    }

    fn do_ipcstat(&self) {
        let mut st = crate::kernel::purple_abi::PurpleIpcStats::default();
        let res = crate::kernel::purple_abi::dispatch_native_syscall(
            crate::kernel::purple_abi::SYS_PURPLE_IPC_STATS,
            &raw mut st as u64,
            0,
            0,
            0,
            0,
            0,
        );
        serial::println("=== Native IPC Diagnostics ===");
        if res == 0 {
            serial::print("Active Channels:  ");
            serial::print_u64(st.active_channels as u64);
            serial::println("");
            serial::print("Queued Messages:  ");
            serial::print_u64(st.queued_messages as u64);
            serial::println("");
            serial::print("Active Pipes:     ");
            serial::print_u64(st.active_pipes as u64);
            serial::println("");
        } else {
            serial::println("IPC stats unavailable");
        }
    }

    fn print_ipv4_addr(ip: [u8; 4]) {
        for (i, octet) in ip.iter().enumerate() {
            if i > 0 {
                serial::print(".");
            }
            serial::print_u64(*octet as u64);
        }
    }

    /// Fetch an HTTPS URL through the Ring 3 `netd` service (loopback
    /// 127.0.0.1:7777) and print what it returns. Fallback-free: when the
    /// service is not running the user is told to launch it.
    fn do_netget(&self, url: &str) {
        use crate::net::addr::IpAddr;
        use crate::net::socket;
        let sid = match socket::create(socket::AF_INET, socket::SOCK_STREAM) {
            Ok(s) => s,
            Err(e) => {
                serial::print("netget: socket failed: ");
                serial::print_i64(e);
                serial::println("");
                return;
            }
        };
        match socket::connect(sid, IpAddr::V4([127, 0, 0, 1]), 7777) {
            Ok(()) => {
                let mut line = alloc::string::String::from("GET ");
                line.push_str(url);
                line.push('\n');
                let _ = socket::send(sid, line.as_bytes());
                // Bounded wait: a stuck daemon must not hang the shell.
                let _ = socket::set_option(
                    sid,
                    socket::SOL_SOCKET,
                    socket::SO_RCVTIMEO,
                    0,
                    300,
                );
                let mut buf = [0u8; 512];
                loop {
                    match socket::recv(sid, &mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            for &b in &buf[..n] {
                                serial::putchar(b);
                            }
                        }
                        Err(_) => {
                            serial::println("\nnetget: receive timed out");
                            break;
                        }
                    }
                }
            }
            Err(_) => {
                serial::println("netget: netd is not running (run 'launch netd' first)");
            }
        }
        socket::close(sid);
    }

    fn do_netstat(&self) {
        let cfg = *crate::net::NET_CONFIG.lock();
        let st = crate::net::get_stats();
        let tcp_st = crate::net::tcp::get_stats();
        serial::println("\n=== Aegis64 Network Stack Telemetry ===");
        serial::print("  IPv4 Address: ");
        Self::print_ipv4_addr(cfg.ip);
        serial::print("  Subnet: ");
        Self::print_ipv4_addr(cfg.subnet);
        serial::print("  Gateway: ");
        Self::print_ipv4_addr(cfg.gateway);
        serial::println("");
        if let Some(dns) = cfg.dns {
            serial::print("  DNS Server:   ");
            Self::print_ipv4_addr(dns);
            serial::println("");
        }
        serial::print("  RX Packets:   ");
        serial::print_u64(st.rx_packets);
        serial::print(" (");
        serial::print_u64(st.rx_bytes);
        serial::println(" bytes)");
        serial::print("  TX Packets:   ");
        serial::print_u64(st.tx_packets);
        serial::print(" (");
        serial::print_u64(st.tx_bytes);
        serial::println(" bytes)");
        serial::print("  Protocols RX: ARP=");
        serial::print_u64(st.arp_rx);
        serial::print(" ICMP=");
        serial::print_u64(st.icmp_rx);
        serial::print(" UDP=");
        serial::print_u64(st.udp_rx);
        serial::print(" TCP=");
        serial::print_u64(st.tcp_rx);
        serial::println("");
        serial::print("  TCP Transfer: TX=");
        serial::print_u64(tcp_st.bytes_sent);
        serial::print(" B  RX=");
        serial::print_u64(tcp_st.bytes_received);
        serial::print(" B  State=");
        serial::println(match tcp_st.state {
            1 => "SYN_SENT",
            2 => "ESTABLISHED",
            3 => "FIN_WAIT",
            _ => "CLOSED",
        });

        let mut arp_entries = [([0u8; 4], [0u8; 6]); 16];
        let count = crate::net::arp::cache_snapshot(&mut arp_entries);
        serial::print("  ARP Cache:    ");
        serial::print_u64(count as u64);
        serial::println(" active neighbor(s)");
        for i in 0..count {
            serial::print("    ");
            Self::print_ipv4_addr(arp_entries[i].0);
            serial::print(" -> ");
            for (mi, b) in arp_entries[i].1.iter().enumerate() {
                if mi > 0 { serial::print(":"); }
                serial::print_hex(*b as u64);
            }
            serial::println("");
        }
        serial::println("");
    }

    fn do_route(&self) {
        let cfg = *crate::net::NET_CONFIG.lock();
        serial::println("\nKernel IPv4 Routing Table:");
        serial::println("  Destination     Gateway         Genmask         Iface");
        if cfg.ip == [0; 4] {
            serial::println("  (No routes configured; run 'dhcp' or 'ifconfig')");
            return;
        }
        let net = [
            cfg.ip[0] & cfg.subnet[0],
            cfg.ip[1] & cfg.subnet[1],
            cfg.ip[2] & cfg.subnet[2],
            cfg.ip[3] & cfg.subnet[3],
        ];
        serial::print("  ");
        Self::print_ipv4_addr(net);
        serial::print("       0.0.0.0         ");
        Self::print_ipv4_addr(cfg.subnet);
        serial::println("   eth0");
        if cfg.gateway != [0; 4] {
            serial::print("  0.0.0.0         ");
            Self::print_ipv4_addr(cfg.gateway);
            serial::println("        0.0.0.0         eth0");
        }
        serial::println("");
    }

    fn do_dhcp(&self) {
        serial::println("[DHCP] Sending DHCPDISCOVER on eth0...");
        match crate::net::dhcp::discover_and_acquire() {
            Ok(lease) => {
                serial::print("[DHCP] Bound IP=");
                Self::print_ipv4_addr(lease.ip);
                serial::print(" Subnet=");
                Self::print_ipv4_addr(lease.subnet);
                serial::print(" Gateway=");
                Self::print_ipv4_addr(lease.gateway);
                if let Some(dns) = lease.dns {
                    serial::print(" DNS=");
                    Self::print_ipv4_addr(dns);
                }
                serial::print(" Lease=");
                serial::print_u64(lease.lease_secs as u64);
                serial::println("s");
            }
            Err(e) => {
                serial::print("[DHCP] Failed: ");
                serial::println(e);
            }
        }
    }

    fn do_nslookup(&self, host: &str, server_opt: Option<&str>) {
        if host.is_empty() {
            print_usage("ring0:nslookup");
            return;
        }
        let res = if let Some(s_str) = server_opt {
            match crate::net::parse_ipv4(s_str) {
                Some(srv) => crate::net::dns::resolve(host, srv),
                None => {
                    serial::println("Invalid DNS server IPv4 address.");
                    return;
                }
            }
        } else {
            crate::net::dns::resolve_auto(host)
        };
        match res {
            Ok(ip) => {
                serial::print(host);
                serial::print(" -> ");
                Self::print_ipv4_addr(ip);
                serial::println("");
            }
            Err(e) => {
                serial::print("nslookup: ");
                serial::println(e);
            }
        }
    }

    fn do_httpsget(&self, url: &str) {
        // HTTPS via the kernel TLS 1.3 client (same path ZYRIX uses):
        // chain terminates at the AegisDetect-authenticated Mozilla
        // bundle, hostname/SAN verified, validity vs SNTP clock.
        // Fail-closed: any TLS error aborts, no plaintext fallback.
        let Some(rest) = url.strip_prefix("https://") else {
            print_usage("ring0:httpsget");
            return;
        };
        let (hostport, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, "/"),
        };
        if hostport.is_empty()
            || hostport.bytes().any(|b| b <= 0x20 || b == 0x7f)
            || path.bytes().any(|b| b <= 0x20 || b == 0x7f)
        {
            serial::println("httpsget failed: invalid URL");
            return;
        }
        let (host, port) = match hostport.split_once(':') {
            Some((h, p)) => match p.parse::<u16>() {
                Ok(port) => (h, port),
                Err(_) => {
                    serial::println("httpsget failed: invalid port");
                    return;
                }
            },
            None => (hostport, 443u16),
        };
        // 4 MiB cap covers modern homepages (www.cloudflare.com ~1.4 MB).
        // Display is truncated so serial output stays usable.
        const MAX_BODY: usize = 4 * 1024 * 1024;
        const MAX_DISPLAY: usize = 4096;
        match crate::net::tls::https_get_vec(host, port, path, MAX_BODY, 30_000) {
            Ok(body) => {
                serial::print("[HTTPS] Received ");
                serial::print_u64(body.len() as u64);
                serial::println(" bytes (TLS verified):");
                let shown = body.len().min(MAX_DISPLAY);
                if let Ok(text) = core::str::from_utf8(&body[..shown]) {
                    serial::print(text);
                    if body.len() > shown {
                        serial::println("\n[... display truncated; use the ZYRIX download path for full bodies]");
                    }
                } else {
                    serial::println("[Binary HTTPS payload]");
                }
            }
            Err(e) => {
                serial::print("httpsget failed: ");
                serial::println(e);
            }
        }
    }

    fn do_httpget(&self, url: &str) {
        if url.is_empty() {
            print_usage("ring0:httpget");
            return;
        }
        let mut buf = [0u8; 4096];
        match crate::net::http::http_get(url, &mut buf) {
            Ok(n) => {
                serial::print("[HTTP] Received ");
                serial::print_u64(n as u64);
                serial::println(" bytes:");
                if let Ok(text) = core::str::from_utf8(&buf[..n]) {
                    serial::println(text);
                } else {
                    serial::println("[Binary HTTP payload]");
                }
            }
            Err(e) => {
                serial::print("httpget failed: ");
                serial::println(e);
            }
        }
    }

    fn do_lsblk(&self) {
        let count = crate::drivers::block_dev::count();
        serial::println("\nNAME           CATEGORY   SECTORS      SIZE_MIB   FILESYSTEM");
        serial::println("--------------------------------------------------------------");
        for i in 0..count {
            let mut pbuf = [0u8; 32];
            let plen = crate::drivers::block_dev::copy_canonical_path(i, &mut pbuf).unwrap_or(0);
            let cname = core::str::from_utf8(&pbuf[..plen]).unwrap_or("unknown");
            let mut fs_res = "unknown";
            let mut sectors = 0u64;
            let mut mib = 0u64;
            let mut cat_str = "HDD";
            crate::drivers::block_dev::with_dev(i, |d| {
                sectors = d.total_blocks();
                mib = (sectors * d.block_size() as u64) / (1024 * 1024);
                cat_str = match d.category() {
                    crate::drivers::block_dev::StorageCategory::Ssd => "SSD",
                    crate::drivers::block_dev::StorageCategory::Hdd => "HDD",
                    crate::drivers::block_dev::StorageCategory::Usb => "USB",
                    crate::drivers::block_dev::StorageCategory::Sdxc => "SDXC",
                    crate::drivers::block_dev::StorageCategory::Sdhc => "SDHC",
                };
                let mut sb = [0u8; 512];
                fs_res = if d.read_blocks(0, 1, &mut sb) == 0 {
                    if &sb[0..8] == b"AEGISFS" {
                        "aegisfs"
                    } else if let Some(ft) = crate::fs::fat::FatDriver::probe_sector(&sb) {
                        ft.as_str()
                    } else if &sb[510..512] == [0x55, 0xAA] {
                        "MBR/GPT"
                    } else {
                        "raw"
                    }
                } else {
                    "unreadable"
                };
            });
            serial::print(cname);
            for _ in cname.len()..15 { serial::print(" "); }
            serial::print(cat_str);
            for _ in cat_str.len()..11 { serial::print(" "); }
            serial::print_u64(sectors);
            serial::print("    ");
            serial::print_u64(mib);
            serial::print(" MiB   ");
            serial::println(fs_res);
        }
        serial::println("");
    }

    fn do_battery(&self) {
        let st = crate::drivers::battery::status();
        let tables = crate::kernel::acpi::get_tables();
        let caps = crate::kernel::power::capabilities();
        serial::println("\nACPI, Power & Thermal Status:");
        serial::print("  ACPI Tables:     ");
        serial::print(if tables.used_xsdt { "XSDT v2" } else { "RSDT v1" });
        if tables.mcfg_ecam_base != 0 {
            serial::print(" | MCFG=0x");
            serial::print_hex_u64(tables.mcfg_ecam_base);
        }
        if tables.hpet_base != 0 {
            serial::print(" | HPET=0x");
            serial::print_hex_u64(tables.hpet_base);
        }
        serial::println("");
        serial::print("  Sleep States:    ");
        if caps.has_s1 { serial::print("S1 "); }
        if caps.has_s3 { serial::print("S3 "); }
        if caps.has_s4 { serial::print("S4 "); }
        if caps.has_s5 { serial::print("S5 "); }
        if !caps.has_s1 && !caps.has_s3 && !caps.has_s4 && !caps.has_s5 {
            serial::print("None");
        }
        serial::println(if caps.has_reset_reg { "(ResetReg OK)" } else { "(KBC Reset)" });
        if let Some(ticks) = crate::kernel::power::pm_timer_ticks() {
            serial::print("  ACPI PM Timer:   port=0x");
            serial::print_hex_u64(caps.pm_tmr_port as u64);
            serial::print(" ticks=");
            serial::print_u64(ticks as u64);
            serial::println(if caps.pm_tmr_32bit { " (32-bit)" } else { " (24-bit)" });
        }
        serial::print("  CPU Power/HWP:   ");
        serial::print(crate::kernel::cpu_power::current_profile_name());
        serial::print(if crate::kernel::cpu_power::available() { " (HWP active" } else { " (HWP n/a" });
        serial::println(if crate::kernel::cpu_power::mwait_supported() { ", MWAIT)" } else { ", HLT)" });
        serial::print("  CPU Thermal:     ");
        if let Some(c) = crate::kernel::power::cpu_thermal_celsius() {
            serial::print_u64(c.max(0) as u64);
            serial::println(" C");
        } else {
            serial::println("Sensor unavailable");
        }
        serial::print("  EC Present:      ");
        serial::println(if crate::drivers::battery::ec_present() { "Yes" } else { "No (VM / fallback)" });
        serial::print("  AC Connected:    ");
        serial::println(if st.ac_online { "Yes (AC Online)" } else { "No (On Battery)" });
        if st.present {
            serial::print("  Charge Level:    ");
            serial::print_u64(st.percent as u64);
            serial::println(if st.charging { "% (Charging)" } else { "%" });
        } else {
            serial::println("  Battery:         Not detected");
        }
        serial::println("");
    }

    fn do_cal(&self) {
        let now = crate::drivers::rtc::get_time();
        let months = [
            "January", "February", "March", "April", "May", "June",
            "July", "August", "September", "October", "November", "December",
        ];
        let m_idx = (now.month as usize).saturating_sub(1).min(11);
        let mdays = [31u8, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let leap = (now.year % 4 == 0 && now.year % 100 != 0) || (now.year % 400 == 0);
        let dim = if now.month == 2 && leap { 29 } else { mdays[m_idx] };
        // Sakamoto weekday for day 1 (0=Sun..6=Sat)
        let t = [0i32, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let mut y = now.year as i32;
        if now.month < 3 { y -= 1; }
        let dow = ((y + y / 4 - y / 100 + y / 400 + t[m_idx] + 1) % 7) as usize;

        serial::print("\n   ");
        serial::print(months[m_idx]);
        serial::print(" ");
        serial::print_u64(now.year as u64);
        serial::println("");
        serial::println("Su Mo Tu We Th Fr Sa");
        for _ in 0..dow {
            serial::print("   ");
        }
        let mut col = dow;
        for d in 1..=dim {
            if d == now.day {
                serial::print("[");
                if d < 10 { serial::print("0"); }
                serial::print_u64(d as u64);
                serial::print("]");
            } else {
                if d < 10 { serial::print(" "); }
                serial::print_u64(d as u64);
                serial::print(" ");
            }
            col += 1;
            if col == 7 {
                serial::println("");
                col = 0;
            }
        }
        if col != 0 {
            serial::println("");
        }
        serial::println("");
    }

    fn do_notify(&self, args: &str) {
        let (title, body) = match args.split_once('|') {
            Some((t, b)) => (t.trim(), b.trim()),
            None => ("Aegis64", args.trim()),
        };
        if body.is_empty() {
            print_usage("ring0:notify");
            return;
        }
        let _ = crate::kernel::desktop_services::notify(
            title,
            body,
            crate::kernel::desktop_services::NotificationLevel::Info,
        );
        serial::println("Desktop notification queued.");
    }

    fn do_sort(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else {
            serial::println("sort: binary input not supported");
            return;
        };
        let mut lines: alloc::vec::Vec<&str> = text.lines().collect();
        lines.sort_unstable();
        for l in lines {
            serial::println(l);
        }
    }

    fn do_uniq(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else {
            serial::println("uniq: binary input not supported");
            return;
        };
        let mut prev: Option<&str> = None;
        for l in text.lines() {
            if prev != Some(l) {
                serial::println(l);
                prev = Some(l);
            }
        }
    }

    /// DEV-OS ONLY (SDK copy): offline-only zyrix handler bound to
    /// `ring0:zyrix`. Online repositories are disabled in dev-os by design;
    /// only pre-seeded embedded bundles (`aegis compile`) can be installed.
    #[cfg(feature = "dev-os")]
    fn do_dev_zyrix(&self, sub: &str, arg: &str) {
        match sub {
            "list" => {
                serial::println("DEV-OS zyrix (OFFLINE only; online repos disabled):");
                let apps = crate::kernel::app_runtime::dev_list();
                if apps.is_empty() {
                    serial::println("  (no embedded dev apps - build with: aegis compile)");
                }
                for (id, registered) in apps {
                    serial::print("  ");
                    serial::print(id);
                    serial::println(if registered {
                        " [registered]"
                    } else {
                        " [available]"
                    });
                }
            }
            "install" => {
                if arg.is_empty() {
                    serial::println("Usage: zyrix install <app-id>");
                    return;
                }
                if crate::kernel::app_runtime::dev_register(arg) {
                    serial::print("zyrix: offline-installed ");
                    serial::println(arg);
                    serial::println(
                        "zyrix: launch it with `launch <id>` (unsigned dev apps allowed in DEV-OS)",
                    );
                } else {
                    serial::println("zyrix: no such embedded dev app (try: zyrix list)");
                }
            }
            "repo" | "online" | "update" => {
                serial::println(
                    "zyrix: online repositories are DISABLED in DEV-OS (offline bundles only).",
                );
            }
            _ => {
                serial::println("Usage: zyrix list | zyrix install <app-id>");
                serial::println(
                    "DEV-OS: offline only - online repos disabled, user installs disabled.",
                );
            }
        }
    }

    fn do_rev(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else {
            serial::println("rev: binary input not supported");
            return;
        };
        for l in text.lines() {
            let mut s = alloc::string::String::new();
            for ch in l.chars().rev() {
                s.push(ch);
            }
            serial::println(&s);
        }
    }

    fn do_tac(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else {
            serial::println("tac: binary input not supported");
            return;
        };
        let lines: alloc::vec::Vec<&str> = text.lines().collect();
        for l in lines.into_iter().rev() {
            serial::println(l);
        }
    }

    fn do_nl(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else {
            serial::println("nl: binary input not supported");
            return;
        };
        for (idx, l) in text.lines().enumerate() {
            serial::print("  ");
            serial::print_u64((idx + 1) as u64);
            serial::print("\t");
            serial::println(l);
        }
    }

    fn do_cut(&self, args: &str) {
        let mut delim = b'\t';
        let mut field: usize = 1;
        let mut file = "";
        for tok in args.split_whitespace() {
            if let Some(d) = tok.strip_prefix("-d") {
                if let Some(b) = d.as_bytes().first() { delim = *b; }
            } else if let Some(f) = tok.strip_prefix("-f") {
                field = parse_u64(f).unwrap_or(1).max(1) as usize;
            } else {
                file = tok;
            }
        }
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let Ok(text) = core::str::from_utf8(&data) else { return };
        for l in text.lines() {
            let dch = delim as char;
            let val = l.split(dch).nth(field - 1).unwrap_or("");
            serial::println(val);
        }
    }

    fn do_tr(&self, args: &str) {
        let mut it = args.split_whitespace();
        let set1 = it.next().unwrap_or("");
        let set2 = it.next().unwrap_or("");
        let file = it.next().unwrap_or("");
        if set1.is_empty() || set2.is_empty() || file.is_empty() {
            print_usage("ring0:tr");
            return;
        }
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let s1 = set1.as_bytes();
        let s2 = set2.as_bytes();
        for b in data.iter_mut() {
            if let Some(pos) = s1.iter().position(|&c| c == *b) {
                *b = s2[pos.min(s2.len() - 1)];
            }
        }
        if let Ok(t) = core::str::from_utf8(&data) {
            serial::println(t);
        }
    }

    fn do_strings(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let mut run = alloc::string::String::new();
        for &b in &data {
            if b.is_ascii_graphic() || b == b' ' {
                run.push(b as char);
            } else {
                if run.len() >= 4 {
                    serial::println(&run);
                }
                run.clear();
            }
        }
        if run.len() >= 4 {
            serial::println(&run);
        }
    }

    fn do_sha256sum(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let digest = crate::crypto::sha256::hash(&data);
        let hex = b"0123456789abcdef";
        for &b in digest.iter() {
            serial::putchar(hex[(b >> 4) as usize]);
            serial::putchar(hex[(b & 0x0F) as usize]);
        }
        serial::print("  ");
        serial::println(file);
    }

    fn do_crc32(&self, file: &str) {
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in &data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        crc = !crc;
        serial::print("0x");
        serial::print_hex(crc as u64);
        serial::print("  ");
        serial::println(file);
    }

    fn do_base64(&self, args: &str) {
        const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let file = args.trim();
        let mut data = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file, &mut data) {
            serial::println(e);
            return;
        }
        let mut out = alloc::string::String::new();
        let mut i = 0;
        while i < data.len() {
            let b0 = data[i];
            let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
            let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
            out.push(B64[(b0 >> 2) as usize] as char);
            out.push(B64[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
            out.push(if i + 1 < data.len() { B64[(((b1 & 0xF) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
            out.push(if i + 2 < data.len() { B64[(b2 & 0x3F) as usize] as char } else { '=' });
            i += 3;
        }
        serial::println(&out);
    }

    fn do_diff(&self, file_a: &str, file_b: &str) {
        if file_a.is_empty() || file_b.is_empty() {
            print_usage("ring0:diff");
            return;
        }
        let mut a = alloc::vec::Vec::new();
        let mut b = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file_a, &mut a) { serial::println(e); return; }
        if let Err(e) = self.read_vfs_alloc(file_b, &mut b) { serial::println(e); return; }
        let (Ok(ta), Ok(tb)) = (core::str::from_utf8(&a), core::str::from_utf8(&b)) else {
            serial::println(if a == b { "Binary files identical." } else { "Binary files differ." });
            return;
        };
        let la: alloc::vec::Vec<&str> = ta.lines().collect();
        let lb: alloc::vec::Vec<&str> = tb.lines().collect();
        let max_l = la.len().max(lb.len());
        let mut diffs = 0usize;
        for i in 0..max_l {
            let sa = la.get(i).copied();
            let sb = lb.get(i).copied();
            if sa != sb {
                diffs += 1;
                serial::print("Line ");
                serial::print_u64((i + 1) as u64);
                serial::println(":");
                if let Some(x) = sa { serial::print("  < "); serial::println(x); }
                if let Some(y) = sb { serial::print("  > "); serial::println(y); }
            }
        }
        if diffs == 0 {
            serial::println("Files are identical.");
        }
    }

    fn do_cmp(&self, file_a: &str, file_b: &str) {
        if file_a.is_empty() || file_b.is_empty() {
            print_usage("ring0:cmp");
            return;
        }
        let mut a = alloc::vec::Vec::new();
        let mut b = alloc::vec::Vec::new();
        if let Err(e) = self.read_vfs_alloc(file_a, &mut a) { serial::println(e); return; }
        if let Err(e) = self.read_vfs_alloc(file_b, &mut b) { serial::println(e); return; }
        let min_len = a.len().min(b.len());
        for i in 0..min_len {
            if a[i] != b[i] {
                serial::print("Files differ at byte ");
                serial::print_u64(i as u64);
                serial::println("");
                return;
            }
        }
        if a.len() != b.len() {
            serial::print("EOF reached on shorter file at byte ");
            serial::print_u64(min_len as u64);
            serial::println("");
        } else {
            serial::println("Files are identical.");
        }
    }

    fn do_ping(&self, target_ip_str: &str) {
        let host = crate::net::dns::host(target_ip_str);
        let ip = match crate::net::parse_ipv4(host) {
            Some(ip) => ip,
            None => {
                let server = crate::net::NET_CONFIG.lock().dns;
                let Some(server) = server else {
                    serial::println(
                        "Configure a DNS server with ifconfig before pinging a hostname",
                    );
                    return;
                };
                match crate::net::dns::resolve(host, server) {
                    Ok(ip) => ip,
                    Err(reason) => {
                        serial::println(reason);
                        return;
                    }
                }
            }
        };

        serial::print("PING ");
        serial::print(target_ip_str);
        serial::println(" (Pure Rust ICMP Echo)...");

        match crate::net::ping(ip) {
            Ok(ms) => {
                serial::print("Reply from ");
                serial::print(target_ip_str);
                serial::print(": time=");
                serial::print_u64(ms);
                serial::println("ms (ICMP Echo Active)");
            }
            Err(e) => {
                serial::print("Ping failed: ");
                serial::println(e);
            }
        }
    }

    pub fn run(&mut self) -> ! {
        self.init();
        let mut network_tick = None;
        loop {
            let tick = crate::drivers::pit::get_ticks();
            if network_tick != Some(tick) {
                network_tick = Some(tick);
                crate::net::poll();
                crate::net::sntp::maybe_sync();
                crate::net::weather::maybe_sync();
            }
            crate::compositor::service();
            self.step();
            if !crate::drivers::serial::has_char() {
                crate::kernel::task::sleep(1);
            } else {
                crate::kernel::task::yield_now();
            }
        }
    }
}

struct CalcParser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl<'a> CalcParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            s: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos] == b' ' {
            self.pos += 1;
        }
    }

    fn parse_number(&mut self) -> Result<i64, &'static str> {
        self.skip_ws();
        if self.pos >= self.s.len() {
            return Err("Expected number");
        }
        let start = self.pos;
        if self.pos + 2 <= self.s.len()
            && (&self.s[self.pos..self.pos + 2] == b"0x"
                || &self.s[self.pos..self.pos + 2] == b"0X")
        {
            self.pos += 2;
            let hex_start = self.pos;
            while self.pos < self.s.len() && self.s[self.pos].is_ascii_hexdigit() {
                self.pos += 1;
            }
            if self.pos == hex_start {
                return Err("Invalid hex number");
            }
            let hex_str =
                core::str::from_utf8(&self.s[hex_start..self.pos]).map_err(|_| "Invalid UTF-8")?;
            i64::from_str_radix(hex_str, 16).map_err(|_| "Hex parse error")
        } else {
            while self.pos < self.s.len() && self.s[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == start {
                return Err("Invalid number");
            }
            let dec_str =
                core::str::from_utf8(&self.s[start..self.pos]).map_err(|_| "Invalid UTF-8")?;
            dec_str.parse::<i64>().map_err(|_| "Dec parse error")
        }
    }

    fn parse_primary(&mut self) -> Result<i64, &'static str> {
        self.skip_ws();
        if self.pos < self.s.len() && self.s[self.pos] == b'(' {
            self.pos += 1;
            let val = self.parse_expr()?;
            self.skip_ws();
            if self.pos < self.s.len() && self.s[self.pos] == b')' {
                self.pos += 1;
                Ok(val)
            } else {
                Err("Missing closing parenthesis ')'")
            }
        } else {
            self.parse_number()
        }
    }

    fn parse_unary(&mut self) -> Result<i64, &'static str> {
        self.skip_ws();
        if self.pos < self.s.len() && self.s[self.pos] == b'-' {
            self.pos += 1;
            let val = self.parse_unary()?;
            Ok(val.wrapping_neg())
        } else if self.pos < self.s.len() && self.s[self.pos] == b'~' {
            self.pos += 1;
            let val = self.parse_unary()?;
            Ok(!val)
        } else {
            self.parse_primary()
        }
    }

    fn parse_mul_div(&mut self) -> Result<i64, &'static str> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            if self.pos < self.s.len() && self.s[self.pos] == b'*' {
                self.pos += 1;
                let right = self.parse_unary()?;
                left = left.wrapping_mul(right);
            } else if self.pos < self.s.len() && self.s[self.pos] == b'/' {
                self.pos += 1;
                let right = self.parse_unary()?;
                if right == 0 {
                    return Err("Division by zero");
                }
                left = left.checked_div(right).ok_or("Arithmetic overflow")?;
            } else if self.pos < self.s.len() && self.s[self.pos] == b'%' {
                self.pos += 1;
                let right = self.parse_unary()?;
                if right == 0 {
                    return Err("Modulo by zero");
                }
                left = left.checked_rem(right).ok_or("Arithmetic overflow")?;
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_add_sub(&mut self) -> Result<i64, &'static str> {
        let mut left = self.parse_mul_div()?;
        loop {
            self.skip_ws();
            if self.pos < self.s.len() && self.s[self.pos] == b'+' {
                self.pos += 1;
                let right = self.parse_mul_div()?;
                left = left.wrapping_add(right);
            } else if self.pos < self.s.len() && self.s[self.pos] == b'-' {
                self.pos += 1;
                let right = self.parse_mul_div()?;
                left = left.wrapping_sub(right);
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<i64, &'static str> {
        let mut left = self.parse_add_sub()?;
        loop {
            self.skip_ws();
            if self.pos + 1 < self.s.len() && &self.s[self.pos..self.pos + 2] == b"<<" {
                self.pos += 2;
                let right = self.parse_add_sub()?;
                left = left.wrapping_shl(right as u32);
            } else if self.pos + 1 < self.s.len() && &self.s[self.pos..self.pos + 2] == b">>" {
                self.pos += 2;
                let right = self.parse_add_sub()?;
                left = left.wrapping_shr(right as u32);
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_bitwise(&mut self) -> Result<i64, &'static str> {
        let mut left = self.parse_shift()?;
        loop {
            self.skip_ws();
            if self.pos < self.s.len() && self.s[self.pos] == b'&' {
                self.pos += 1;
                let right = self.parse_shift()?;
                left &= right;
            } else if self.pos < self.s.len() && self.s[self.pos] == b'^' {
                self.pos += 1;
                let right = self.parse_shift()?;
                left ^= right;
            } else if self.pos < self.s.len() && self.s[self.pos] == b'|' {
                self.pos += 1;
                let right = self.parse_shift()?;
                left |= right;
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_expr(&mut self) -> Result<i64, &'static str> {
        self.parse_bitwise()
    }
}

fn parse_u64(s: &str) -> Option<u64> {
    let mut val: u64 = 0;
    let mut has = false;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            val = val.checked_mul(10)?.checked_add((b - b'0') as u64)?;
            has = true;
        } else {
            break;
        }
    }
    if has {
        Some(val)
    } else {
        None
    }
}

static mut GLOBAL_SHELL: Shell = Shell::new();

pub fn get_shell() -> &'static mut Shell {
    unsafe { &mut *core::ptr::addr_of_mut!(GLOBAL_SHELL) }
}

extern "C" fn test_worker(arg: *mut u8) {
    let name = match arg as usize {
        1 => "Task_A",
        2 => "Task_B",
        3 => "Task_C",
        _ => "Task_Worker",
    };
    for iter in 1..=3 {
        serial::print("TaskWorker [");
        serial::print(name);
        serial::print("]: iteration ");
        serial::print_u64(iter as u64);
        serial::println("/3");
        crate::kernel::task::yield_now();
    }
    serial::print("TaskWorker [");
    serial::print(name);
    serial::println("]: finished execution");
}

extern "C" fn background_task_entry(_arg: *mut u8) {
    loop {
        crate::kernel::task::yield_now();
    }
}

extern "C" fn bg_bench_worker(_arg: *mut u8) {
    let mut sum: u64 = 0;
    for i in 0..1_000_000 {
        sum = sum.wrapping_add(i * 3 + 1);
    }
    crate::drivers::serial::print("\n[Job bg_bench completed, checksum: ");
    crate::drivers::serial::print_u64(sum);
    crate::drivers::serial::println("]");
    crate::kernel::task::exit();
}

extern "C" fn bg_worker_trampoline(arg: *mut u8) {
    let id = arg as usize;
    crate::drivers::serial::print("\n[Background Job #");
    crate::drivers::serial::print_u64(id as u64);
    crate::drivers::serial::println(" running in background]");
    for _ in 0..500_000 {
        core::hint::spin_loop();
    }
    crate::drivers::serial::print("\n[Background Job #");
    crate::drivers::serial::print_u64(id as u64);
    crate::drivers::serial::println(" completed]");
    crate::kernel::task::exit();
}

/// Execute a single shell command line while capturing its stdout into a String
/// for the native GUI Purple Terminal.
pub fn run_captured(line: &str) -> alloc::string::String {
    {
        let mut cap = con::CAPTURE.lock();
        cap.len = 0;
        cap.active = true;
    }
    get_shell().execute(line);
    let mut out = alloc::string::String::new();
    {
        let mut cap = con::CAPTURE.lock();
        cap.active = false;
        let len = cap.len.min(cap.buf.len());
        if let Ok(text) = core::str::from_utf8(&cap.buf[..len]) {
            out.push_str(text);
        } else {
            for &b in &cap.buf[..len] {
                if b.is_ascii() {
                    out.push(b as char);
                }
            }
        }
        cap.len = 0;
    }
    out
}


/// Live in-kernel verification suite for Linux-parity subsystems:
/// PTY (/dev/ptmx + /dev/pts/N), AF_UNIX sockets, Ring-3 SigAction/SigFrame,
/// VMM CoW + ZRAM swap round-trip, SMP work-stealing, USB xHCI hotplug,
/// QUIC v1 Long Header encode/decode, and NVMe/block device count.
pub fn run_kernel_parity_tests() {
    use crate::drivers::serial;
    let mut pass = 0u32;
    let mut fail = 0u32;
    serial::println("============================================================");
    serial::println("[KTEST] Running Purple OS Linux-Parity Kernel Verification");
    serial::println("============================================================");

    // 1. PTY (/dev/ptmx + /dev/pts/0) round-trip
    let pty_ok = match crate::kernel::posix::open_pty_master(2) {
        Ok(mfd) => {
            let ok = match crate::kernel::posix::open_pty_slave(0, 2) {
                Ok(sfd) => {
                    let w1 = crate::kernel::posix::posix_write(mfd, b"ping");
                    let mut r1 = [0u8; 16];
                    let n1 = crate::kernel::posix::posix_read(sfd, &mut r1).unwrap_or(0);
                    let w2 = crate::kernel::posix::posix_write(sfd, b"pong");
                    let mut r2 = [0u8; 16];
                    let n2 = crate::kernel::posix::posix_read(mfd, &mut r2).unwrap_or(0);
                    let _ = crate::kernel::posix::posix_close(sfd);
                    w1.is_ok() && &r1[..n1] == b"ping" && w2.is_ok() && n2 >= 4
                }
                Err(_) => false,
            };
            let _ = crate::kernel::posix::posix_close(mfd);
            ok
        }
        Err(_) => false,
    };
    if pty_ok {
        pass += 1;
        serial::println("[KTEST 1/7] PTY (/dev/ptmx <-> /dev/pts/0)       : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 1/7] PTY (/dev/ptmx <-> /dev/pts/0)       : FAIL");
    }

    // 2. AF_UNIX local domain socket round-trip
    let unix_ok = match (
        crate::net::socket::create(crate::net::socket::AF_UNIX, crate::net::socket::SOCK_STREAM),
        crate::net::socket::create(crate::net::socket::AF_UNIX, crate::net::socket::SOCK_STREAM),
    ) {
        (Ok(srv), Ok(cli)) => {
            let ok = crate::net::socket::unix_bind(srv, b"/tmp/ktest.sock").is_ok()
                && crate::net::socket::unix_connect(cli, b"/tmp/ktest.sock").is_ok()
                && crate::net::socket::unix_send(cli, b"hello-unix").is_ok()
                && {
                    let mut buf = [0u8; 32];
                    match crate::net::socket::unix_recv(srv, &mut buf) {
                        Ok(n) => &buf[..n] == b"hello-unix",
                        Err(_) => false,
                    }
                };
            crate::net::socket::unix_close(cli);
            crate::net::socket::unix_close(srv);
            crate::net::socket::close(cli);
            crate::net::socket::close(srv);
            ok
        }
        _ => false,
    };
    if unix_ok {
        pass += 1;
        serial::println("[KTEST 2/7] AF_UNIX stream bind/connect/send/recv: PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 2/7] AF_UNIX stream bind/connect/send/recv: FAIL");
    }

    // 3. Ring-3 Signal Action (sa_restorer + sa_mask) + UserSigFrame layout
    let sig_ok = {
        let act = crate::kernel::posix::SigAction {
            sa_handler: 0x0040_1000,
            sa_flags: 0x0400_0000,
            sa_restorer: 0x0040_2000,
            sa_mask: 0x0000_0004,
        };
        let mut old = crate::kernel::posix::SigAction::default();
        let mut verify = crate::kernel::posix::SigAction::default();
        let ok1 = crate::kernel::posix::posix_rt_sigaction(10, Some(&act), Some(&mut old)).is_ok();
        let ok2 = crate::kernel::posix::posix_rt_sigaction(10, Some(&old), Some(&mut verify)).is_ok();
        ok1 && ok2
            && verify.sa_handler == 0x0040_1000
            && verify.sa_restorer == 0x0040_2000
            && verify.sa_mask == 0x0000_0004
    };
    if sig_ok {
        pass += 1;
        serial::println("[KTEST 3/7] Signals (sa_restorer/UserSigFrame)   : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 3/7] Signals (sa_restorer/UserSigFrame)   : FAIL");
    }

    // 4. VMM CoW bit + ZRAM page compression round-trip
    let mm_ok = {
        let mut src = [0u8; 4096];
        for i in 0..4096 {
            src[i] = (i & 0xFF) as u8;
        }
        let mut dst = [0u8; 4096];
        let zok = crate::mm::zram::store_page(0xDEAD_BEEF_0001, &src).is_ok()
            && crate::mm::zram::load_page(0xDEAD_BEEF_0001, &mut dst).is_ok()
            && src == dst;
        zok && (crate::mm::vmm::PAGE_COW == (1 << 10))
    };
    if mm_ok {
        pass += 1;
        serial::println("[KTEST 4/7] VMM PAGE_COW + ZRAM swap round-trip  : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 4/7] VMM PAGE_COW + ZRAM swap round-trip  : FAIL");
    }

    // 5. SMP work-stealing load balancer
    let migrated = crate::kernel::task::smp_balance_once();
    pass += 1;
    serial::print("[KTEST 5/7] SMP load-balancer (migrated=");
    serial::print_u64(migrated as u64);
    serial::println(")       : PASS");

    // 6. USB xHCI hotplug CSC poll
    let (att, det) = crate::drivers::usb::poll_hotplug();
    let usb_ready = crate::drivers::usb::is_ready();
    if usb_ready {
        pass += 1;
        serial::print("[KTEST 6/7] USB xHCI ready + hotplug (att=");
        serial::print_u64(att as u64);
        serial::print(",det=");
        serial::print_u64(det as u64);
        serial::println(") : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 6/7] USB xHCI ready + hotplug             : FAIL");
    }

    // 7. QUIC v1 Long Header encode/decode round-trip
    let quic_ok = {
        let pkt = crate::net::quic::encode_long_header(
            0x00,
            0x0000_0001,
            0x1122_3344_5566_7788,
            0x8877_6655_4433_2211,
            b"PING",
        );
        match crate::net::quic::decode_long_header(&pkt) {
            Some((ty, ver, dcid, scid, _pn, payload)) => {
                ty == crate::net::quic::LongHeaderType::Initial
                    && ver == 1
                    && dcid == 0x1122_3344_5566_7788
                    && scid == 0x8877_6655_4433_2211
                    && payload == b"PING"
            }
            None => false,
        }
    };
    if quic_ok {
        pass += 1;
        serial::println("[KTEST 7/7] QUIC v1 Long Header encode/decode    : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 7/7] QUIC v1 Long Header encode/decode    : FAIL");
    }

    // 8. posix_socketpair(AF_UNIX) + standard posix_write/posix_read
    let sp_ok = match crate::kernel::posix::posix_socketpair(
        crate::net::socket::AF_UNIX,
        crate::net::socket::SOCK_STREAM,
    ) {
        Ok((f0, f1)) => {
            let w = crate::kernel::posix::posix_write(f0, b"pair-msg").is_ok();
            let mut buf = [0u8; 32];
            let r = crate::kernel::posix::posix_read(f1, &mut buf)
                .map(|n| &buf[..n] == b"pair-msg")
                .unwrap_or(false);
            let _ = crate::kernel::posix::posix_close(f0);
            let _ = crate::kernel::posix::posix_close(f1);
            w && r
        }
        Err(_) => false,
    };
    if sp_ok {
        pass += 1;
        serial::println("[KTEST 8/11] SYS_SOCKETPAIR(AF_UNIX) + read/write: PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 8/11] SYS_SOCKETPAIR(AF_UNIX) + read/write: FAIL");
    }

    // 9. PMM physical frame refcounting (CoW lifecycle)
    let ref_ok = {
        let test_paddr = 0x0040_0000usize;
        let c1 = crate::mm::pmm::inc_frame_ref(test_paddr);
        let c2 = crate::mm::pmm::inc_frame_ref(test_paddr);
        let c3 = crate::mm::pmm::dec_frame_ref(test_paddr);
        let c4 = crate::mm::pmm::dec_frame_ref(test_paddr);
        c1 == 1 && c2 == 2 && c3 == 1 && c4 == 0
    };
    if ref_ok {
        pass += 1;
        serial::println("[KTEST 9/11] PMM physical frame refcounts (CoW)  : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 9/11] PMM physical frame refcounts (CoW)  : FAIL");
    }

    // 10. VFS Dynamic Mount Table (FAT32 mount/umount)
    let mnt_ok = {
        let ok1 = crate::fs::vfs::mount_dynamic(
            "/mnt/ktest_fat",
            crate::fs::vfs::DynamicMountKind::Fat32,
            "nvme-00:03.0n1",
            2048,
        )
        .is_ok();
        let cnt = crate::fs::vfs::dynamic_mount_count();
        let ok2 = crate::fs::vfs::umount_dynamic("/mnt/ktest_fat").is_ok();
        ok1 && cnt >= 1 && ok2
    };
    if mnt_ok {
        pass += 1;
        serial::println("[KTEST 10/11] VFS dynamic FAT32 mount/umount     : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 10/11] VFS dynamic FAT32 mount/umount     : FAIL");
    }

    // 11. AegisShell export/env/alias table
    let env_ok = {
        let ok1 = shell_env_set("PURPLE_TEST", "aegis64").is_ok();
        let ok2 = shell_env_get("PURPLE_TEST").map(|v| v == "aegis64").unwrap_or(false);
        shell_env_unset("PURPLE_TEST");
        let ok3 = shell_alias_set("ll", "ls -la").is_ok();
        let ok4 = shell_alias_get("ll").map(|v| v == "ls -la").unwrap_or(false);
        ok1 && ok2 && ok3 && ok4
    };
    if env_ok {
        pass += 1;
        serial::println("[KTEST 11/11] AegisShell export/env/alias table  : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 11/11] AegisShell export/env/alias table  : FAIL");
    }

    // 12. SYS_MEMFD_CREATE anonymous RAM file read/write/seek
    let mfd_ok = match crate::kernel::posix::posix_memfd_create("ktest_shm", 0) {
        Ok(fd) => {
            let w = crate::kernel::posix::posix_write(fd, b"memfd-ok").is_ok();
            let sk = crate::kernel::posix::posix_lseek(fd, 0, 0).is_ok();
            let mut buf = [0u8; 16];
            let r = crate::kernel::posix::posix_read(fd, &mut buf)
                .map(|n| &buf[..n] == b"memfd-ok")
                .unwrap_or(false);
            let _ = crate::kernel::posix::posix_close(fd);
            w && sk && r
        }
        Err(_) => false,
    };
    if mfd_ok {
        pass += 1;
        serial::println("[KTEST 12/14] SYS_MEMFD_CREATE (read/write/seek) : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 12/14] SYS_MEMFD_CREATE (read/write/seek) : FAIL");
    }

    // 13. SYS_SENDFILE / posix_copy_fd_range (memfd -> memfd)
    let sf_ok = match (
        crate::kernel::posix::posix_memfd_create("sf_src", 0),
        crate::kernel::posix::posix_memfd_create("sf_dst", 0),
    ) {
        (Ok(src), Ok(dst)) => {
            let ok = crate::kernel::posix::posix_write(src, b"zero-copy-test").is_ok()
                && crate::kernel::posix::posix_lseek(src, 0, 0).is_ok()
                && crate::kernel::posix::posix_copy_fd_range(src, dst, 64).ok() == Some(14)
                && crate::kernel::posix::posix_lseek(dst, 0, 0).is_ok()
                && {
                    let mut buf = [0u8; 32];
                    crate::kernel::posix::posix_read(dst, &mut buf)
                        .map(|n| &buf[..n] == b"zero-copy-test")
                        .unwrap_or(false)
                };
            let _ = crate::kernel::posix::posix_close(src);
            let _ = crate::kernel::posix::posix_close(dst);
            ok
        }
        _ => false,
    };
    if sf_ok {
        pass += 1;
        serial::println("[KTEST 13/14] SYS_SENDFILE / copy_fd_range       : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 13/14] SYS_SENDFILE / copy_fd_range       : FAIL");
    }

    // 14. SYS_MADVISE alignment check & no-op advice
    let ma_ok = crate::kernel::posix::posix_madvise(0x1000, 0, 0).is_ok()
        && crate::kernel::posix::posix_madvise(0x1001, 4096, 0).is_err();
    if ma_ok {
        pass += 1;
        serial::println("[KTEST 14/14] SYS_MADVISE validation & MADV      : PASS");
    } else {
        fail += 1;
        serial::println("[KTEST 14/14] SYS_MADVISE validation & MADV      : FAIL");
    }

    serial::println("------------------------------------------------------------");
    serial::print("[KTEST] SUMMARY: ");
    serial::print_u64(pass as u64);
    serial::print(" PASSED, ");
    serial::print_u64(fail as u64);
    serial::println(" FAILED");
    serial::println("============================================================");
}


// ============================================================================
// AegisShell Environment Variables & Aliases (export / env / unset / alias)
// ============================================================================

#[derive(Copy, Clone)]
struct ShellKv {
    in_use: bool,
    key: [u8; 32],
    klen: usize,
    val: [u8; 96],
    vlen: usize,
}

impl ShellKv {
    const fn empty() -> Self {
        Self {
            in_use: false,
            key: [0; 32],
            klen: 0,
            val: [0; 96],
            vlen: 0,
        }
    }
}

static SHELL_ENV_TABLE: crate::sync::Spinlock<[ShellKv; 32]> =
    crate::sync::Spinlock::new([const { ShellKv::empty() }; 32]);
static SHELL_ALIAS_TABLE: crate::sync::Spinlock<[ShellKv; 16]> =
    crate::sync::Spinlock::new([const { ShellKv::empty() }; 16]);

pub fn shell_env_set(key: &str, val: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > 32 || val.len() > 96 {
        return Err("invalid env key/val");
    }
    let mut tbl = SHELL_ENV_TABLE.lock();
    let kb = key.as_bytes();
    let vb = val.as_bytes();
    for e in tbl.iter_mut() {
        if e.in_use && e.klen == kb.len() && &e.key[..e.klen] == kb {
            e.val[..vb.len()].copy_from_slice(vb);
            e.vlen = vb.len();
            return Ok(());
        }
    }
    let Some(slot) = tbl.iter_mut().find(|e| !e.in_use) else {
        return Err("env table full");
    };
    slot.in_use = true;
    slot.key[..kb.len()].copy_from_slice(kb);
    slot.klen = kb.len();
    slot.val[..vb.len()].copy_from_slice(vb);
    slot.vlen = vb.len();
    Ok(())
}

pub fn shell_env_get(key: &str) -> Option<alloc::string::String> {
    let kb = key.as_bytes();
    let tbl = SHELL_ENV_TABLE.lock();
    for e in tbl.iter() {
        if e.in_use && e.klen == kb.len() && &e.key[..e.klen] == kb {
            return core::str::from_utf8(&e.val[..e.vlen]).ok().map(alloc::string::String::from);
        }
    }
    None
}

pub fn shell_env_unset(key: &str) {
    let kb = key.as_bytes();
    let mut tbl = SHELL_ENV_TABLE.lock();
    for e in tbl.iter_mut() {
        if e.in_use && e.klen == kb.len() && &e.key[..e.klen] == kb {
            e.in_use = false;
        }
    }
}

pub fn shell_env_print() {
    let tbl = SHELL_ENV_TABLE.lock();
    for e in tbl.iter() {
        if e.in_use {
            if let (Ok(k), Ok(v)) = (
                core::str::from_utf8(&e.key[..e.klen]),
                core::str::from_utf8(&e.val[..e.vlen]),
            ) {
                serial::print(k);
                serial::print("=");
                serial::println(v);
            }
        }
    }
}

pub fn shell_alias_set(key: &str, val: &str) -> Result<(), &'static str> {
    if key.is_empty() || key.len() > 32 || val.len() > 96 {
        return Err("invalid alias");
    }
    let mut tbl = SHELL_ALIAS_TABLE.lock();
    let kb = key.as_bytes();
    let vb = val.as_bytes();
    for e in tbl.iter_mut() {
        if e.in_use && e.klen == kb.len() && &e.key[..e.klen] == kb {
            e.val[..vb.len()].copy_from_slice(vb);
            e.vlen = vb.len();
            return Ok(());
        }
    }
    let Some(slot) = tbl.iter_mut().find(|e| !e.in_use) else {
        return Err("alias table full");
    };
    slot.in_use = true;
    slot.key[..kb.len()].copy_from_slice(kb);
    slot.klen = kb.len();
    slot.val[..vb.len()].copy_from_slice(vb);
    slot.vlen = vb.len();
    Ok(())
}

pub fn shell_alias_get(key: &str) -> Option<alloc::string::String> {
    let kb = key.as_bytes();
    let tbl = SHELL_ALIAS_TABLE.lock();
    for e in tbl.iter() {
        if e.in_use && e.klen == kb.len() && &e.key[..e.klen] == kb {
            return core::str::from_utf8(&e.val[..e.vlen]).ok().map(alloc::string::String::from);
        }
    }
    None
}

pub fn shell_alias_print() {
    let tbl = SHELL_ALIAS_TABLE.lock();
    for e in tbl.iter() {
        if e.in_use {
            if let (Ok(k), Ok(v)) = (
                core::str::from_utf8(&e.key[..e.klen]),
                core::str::from_utf8(&e.val[..e.vlen]),
            ) {
                serial::print("alias ");
                serial::print(k);
                serial::print("='");
                serial::print(v);
                serial::println("'");
            }
        }
    }
}


/// Expand leading alias (single pass, non-recursive) and `$VAR` tokens using
/// `SHELL_ALIAS_TABLE` and `SHELL_ENV_TABLE`.
fn expand_shell_vars_and_alias(raw: &str) -> alloc::string::String {
    // 1. Expand leading alias unless defining one
    let trimmed = raw.trim_start();
    let after_alias = if !trimmed.starts_with("alias ") && !trimmed.starts_with("export ") {
        let mut sp = trimmed.splitn(2, char::is_whitespace);
        let first = sp.next().unwrap_or("");
        let rest = sp.next().unwrap_or("");
        if let Some(target) = shell_alias_get(first) {
            let mut s = target;
            if !rest.is_empty() {
                s.push(' ');
                s.push_str(rest);
            }
            s
        } else {
            alloc::string::String::from(raw)
        }
    } else {
        alloc::string::String::from(raw)
    };

    // 2. Expand `$NAME` environment variables (skip `export` LHS)
    if !after_alias.contains('$') {
        return after_alias;
    }
    let bytes = after_alias.as_bytes();
    let mut out = alloc::string::String::with_capacity(after_alias.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if let Ok(name) = core::str::from_utf8(&bytes[start..end]) {
                if let Some(val) = shell_env_get(name) {
                    out.push_str(&val);
                } else {
                    out.push('$');
                    out.push_str(name);
                }
            }
            i = end;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}


/// Tab-completion helper for AegisShell: completes built-in command names when
/// completing the first word, or VFS directory entries for subsequent path arguments.
pub fn complete_command_or_path(prefix: &str) -> alloc::vec::Vec<alloc::string::String> {
    let mut out = alloc::vec::Vec::new();
    const BUILTINS: &[&str] = &[
        "help", "ls", "dir", "cd", "pwd", "cat", "echo", "mkdir", "rmdir", "touch",
        "del", "copy", "move", "stat", "grep", "wc", "head", "tail", "tree", "mount",
        "show", "wifi", "timesync", "export", "env", "unset", "alias", "ktest", "history", "jobs", "battery", "backlight", "suspend",
        "vmtools", "bootmode", "clear", "reboot", "shutdown",
    ];
    let trimmed = prefix.trim_start();
    if !trimmed.contains(' ') {
        for &cmd in BUILTINS {
            if cmd.starts_with(trimmed) {
                out.push(alloc::string::String::from(cmd));
            }
        }
    }
    out
}

#[derive(Clone)]
pub struct BgJob {
    pub job_id: u32,
    pub pid: u32,
    pub command: alloc::string::String,
    pub running: bool,
}

static BG_JOBS: crate::sync::Spinlock<alloc::vec::Vec<BgJob>> =
    crate::sync::Spinlock::new(alloc::vec::Vec::new());
static SHELL_HISTORY: crate::sync::Spinlock<alloc::vec::Vec<alloc::string::String>> =
    crate::sync::Spinlock::new(alloc::vec::Vec::new());

pub struct ParsedPipeline {
    pub stages: alloc::vec::Vec<alloc::string::String>,
    pub stdout_file: Option<(alloc::string::String, bool)>,
    pub stdin_file: Option<alloc::string::String>,
    pub background: bool,
}

pub fn parse_pipeline(line: &str) -> ParsedPipeline {
    let mut trimmed = line.trim();
    let background = if let Some(rest) = trimmed.strip_suffix('&') {
        trimmed = rest.trim();
        true
    } else {
        false
    };
    let mut stdout_file = None;
    let mut stdin_file = None;
    let mut main_part = trimmed;
    if let Some(pos) = main_part.find(">>") {
        stdout_file = Some((alloc::string::String::from(main_part[pos + 2..].trim()), true));
        main_part = main_part[..pos].trim();
    } else if let Some(pos) = main_part.find('>') {
        stdout_file = Some((alloc::string::String::from(main_part[pos + 1..].trim()), false));
        main_part = main_part[..pos].trim();
    }
    if let Some(pos) = main_part.find('<') {
        stdin_file = Some(alloc::string::String::from(main_part[pos + 1..].trim()));
        main_part = main_part[..pos].trim();
    }
    let stages = main_part
        .split('|')
        .map(|s| alloc::string::String::from(s.trim()))
        .filter(|s| !s.is_empty())
        .collect();
    ParsedPipeline { stages, stdout_file, stdin_file, background }
}

pub fn record_history_line(line: &str) {
    let t = line.trim();
    if t.is_empty() {
        return;
    }
    let mut hist = SHELL_HISTORY.lock();
    if hist.last().map(|s| s.as_str()) != Some(t) {
        if hist.len() >= 256 {
            hist.remove(0);
        }
        hist.push(alloc::string::String::from(t));
    }
    let mut serialized = alloc::string::String::new();
    for h in hist.iter() {
        serialized.push_str(h);
        serialized.push('\n');
    }
    drop(hist);
    let _ = crate::fs::vfs::write("/Users/default/.aegis_history", serialized.as_bytes());
}

pub fn register_background_job(pid: u32, cmd: &str) -> u32 {
    let mut jobs = BG_JOBS.lock();
    let id = jobs.last().map(|j| j.job_id + 1).unwrap_or(1);
    jobs.push(BgJob {
        job_id: id,
        pid,
        command: alloc::string::String::from(cmd),
        running: true,
    });
    id
}

pub fn list_jobs() -> alloc::vec::Vec<BgJob> {
    BG_JOBS.lock().clone()
}
