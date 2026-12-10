//! Live Purple OS telemetry & AegisShell (`0x110A` / `0x110B`) system queries.

use crate::abi;

pub struct SysTelemetry {
    pub home_path: [u8; 96],
    pub home_len: usize,
    pub ver_out: [u8; 512],
    pub ver_len: usize,
    pub gpu_out: [u8; 1024],
    pub gpu_len: usize,
    pub video_out: [u8; 1024],
    pub video_len: usize,
    pub disks_out: [u8; 1024],
    pub disks_len: usize,
    pub trust_out: [u8; 1024],
    pub trust_len: usize,
    pub cmd_out: [u8; 512],
    pub cmd_len: usize,
    pub mouse_out: [u8; 512],
    pub mouse_len: usize,
    pub uptime_out: [u8; 256],
    pub uptime_len: usize,
    pub ping_out: [u8; 512],
    pub ping_len: usize,
    pub res_w: u32,
    pub res_h: u32,
    pub res_bpp: u32,
    pub tasks_out: [u8; 1024],
    pub tasks_len: usize,
    pub devices_out: [u8; 1024],
    pub devices_len: usize,
    pub comp_out: [u8; 1024],
    pub comp_len: usize,
    pub net_out: [u8; 1024],
    pub net_len: usize,
    pub apps_out: [u8; 1024],
    pub apps_len: usize,
    pub storage_out: [u8; 1024],
    pub storage_len: usize,
    pub storage_total_blocks: u64,
    pub storage_free_blocks: u64,
    pub mount_out: [u8; 1024],
    pub mount_len: usize,
    pub cpu_out: [u8; 1024],
    pub cpu_len: usize,
    pub mem_out: [u8; 1024],
    pub mem_len: usize,
    pub last_shell_err: i64,
    pub pid: i64,
}

impl SysTelemetry {
    pub const fn new() -> Self {
        Self {
            home_path: [0; 96],
            home_len: 0,
            ver_out: [0; 512],
            ver_len: 0,
            gpu_out: [0; 1024],
            gpu_len: 0,
            video_out: [0; 1024],
            video_len: 0,
            disks_out: [0; 1024],
            disks_len: 0,
            trust_out: [0; 1024],
            trust_len: 0,
            cmd_out: [0; 512],
            cmd_len: 0,
            mouse_out: [0; 512],
            mouse_len: 0,
            uptime_out: [0; 256],
            uptime_len: 0,
            ping_out: [0; 512],
            ping_len: 0,
            res_w: 1024,
            res_h: 768,
            res_bpp: 32,
            tasks_out: [0; 1024],
            tasks_len: 0,
            devices_out: [0; 1024],
            devices_len: 0,
            comp_out: [0; 1024],
            comp_len: 0,
            net_out: [0; 1024],
            net_len: 0,
            apps_out: [0; 1024],
            apps_len: 0,
            storage_out: [0; 1024],
            storage_len: 0,
            storage_total_blocks: 0,
            storage_free_blocks: 0,
            mount_out: [0; 1024],
            mount_len: 0,
            cpu_out: [0; 1024],
            cpu_len: 0,
            mem_out: [0; 1024],
            mem_len: 0,
            last_shell_err: 0,
            pid: 0,
        }
    }

    pub fn refresh_all(&mut self) {
        self.pid = abi::getpid();
        self.query_home();
        self.ver_len = query_cmd_buf(b"ver", &mut self.ver_out, &mut self.last_shell_err);
        self.gpu_len = query_cmd(b"gpu3d", &mut self.gpu_out, &mut self.last_shell_err);
        self.video_len = query_cmd(b"video", &mut self.video_out, &mut self.last_shell_err);
        self.disks_len = query_cmd(b"disks", &mut self.disks_out, &mut self.last_shell_err);
        self.trust_len = query_cmd(b"aegisdetect", &mut self.trust_out, &mut self.last_shell_err);
        self.cmd_len = query_cmd_buf(b"cmd verify", &mut self.cmd_out, &mut self.last_shell_err);
        self.mouse_len = query_cmd_buf(b"mouse", &mut self.mouse_out, &mut self.last_shell_err);
        self.uptime_len = query_cmd_buf(b"uptime", &mut self.uptime_out, &mut self.last_shell_err);
        self.tasks_len = query_cmd(b"tasks", &mut self.tasks_out, &mut self.last_shell_err);
        self.devices_len = query_cmd(b"devices", &mut self.devices_out, &mut self.last_shell_err);
        self.comp_len = query_cmd(b"compositor", &mut self.comp_out, &mut self.last_shell_err);
        self.net_len = query_cmd(b"ifconfig", &mut self.net_out, &mut self.last_shell_err);
        self.apps_len = query_cmd(b"ls /System/Applications", &mut self.apps_out, &mut self.last_shell_err);
        self.storage_len = query_cmd(b"df", &mut self.storage_out, &mut self.last_shell_err);
        self.storage_total_blocks =
            parse_labeled_u64(&self.storage_out[..self.storage_len], b"Total Blocks:");
        self.storage_free_blocks =
            parse_labeled_u64(&self.storage_out[..self.storage_len], b"Free Blocks:");
        self.mount_len = query_cmd(b"mount", &mut self.mount_out, &mut self.last_shell_err);
        self.cpu_len = query_cmd(b"cpuinfo", &mut self.cpu_out, &mut self.last_shell_err);
        self.mem_len = query_cmd(b"mem", &mut self.mem_out, &mut self.last_shell_err);
        self.parse_video_resolution();
    }

    pub fn set_resolution(&mut self, w: u32, h: u32) -> bool {
        let cmd: &[u8] = match (w, h) {
            (800, 600) => b"video mode 800 600",
            (1024, 768) => b"video mode 1024 768",
            (1280, 720) => b"video mode 1280 720",
            (1280, 800) => b"video mode 1280 800",
            _ => return false,
        };
        let mut resp = [0u8; 4096];
        let n = abi::shell_exec(cmd, &mut resp);
        if n < 0 {
            self.last_shell_err = n;
            return false;
        }
        if !resp[..(n as usize).min(resp.len())].starts_with(b"Video mode switched to ") {
            return false;
        }
        self.video_len = query_cmd(b"video", &mut self.video_out, &mut self.last_shell_err);
        self.comp_len = query_cmd(b"compositor", &mut self.comp_out, &mut self.last_shell_err);
        self.parse_video_resolution();
        true
    }

    pub fn run_ping_test(&mut self) {
        self.ping_len = query_cmd_buf(b"ping 127.0.0.1", &mut self.ping_out, &mut self.last_shell_err);
    }

    fn parse_video_resolution(&mut self) {
        let slice = &self.video_out[..self.video_len];
        let tag = b"Resolution:";
        let Some(pos) = slice.windows(tag.len()).position(|w| w == tag) else {
            return;
        };
        let mut rest = &slice[pos + tag.len()..];
        while !rest.is_empty() && rest[0] == b' ' {
            rest = &rest[1..];
        }
        if let Some((w, after_w)) = parse_u32_prefix(rest) {
            if let Some(after_x) = after_w.strip_prefix(b"x") {
                if let Some((h, after_h)) = parse_u32_prefix(after_x) {
                    self.res_w = w;
                    self.res_h = h;
                    if let Some(after_at) = after_h.strip_prefix(b"@") {
                        if let Some((bpp, _)) = parse_u32_prefix(after_at) {
                            self.res_bpp = bpp;
                        }
                    }
                }
            }
        }
    }

    fn query_home(&mut self) {
        let mut who = [0u8; 4096];
        let wn = abi::shell_exec(b"whoami", &mut who);
        if wn > 0 {
            let raw = &who[..(wn as usize).min(48)];
            let mut trimmed = raw;
            if let Some(nl) = trimmed.iter().position(|&b| b == b'\n' || b == b'\r') {
                trimmed = &trimmed[..nl];
            }
            while !trimmed.is_empty() && trimmed[0] == b' ' {
                trimmed = &trimmed[1..];
            }
            while !trimmed.is_empty() && trimmed[trimmed.len() - 1] == b' ' {
                trimmed = &trimmed[..trimmed.len() - 1];
            }
            if !trimmed.is_empty()
                && trimmed
                    .iter()
                    .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                let prefix = b"/Users/";
                let total = (prefix.len() + trimmed.len()).min(self.home_path.len());
                self.home_path[..prefix.len()].copy_from_slice(prefix);
                let name_len = total - prefix.len();
                self.home_path[prefix.len()..total].copy_from_slice(&trimmed[..name_len]);
                self.home_len = total;
                return;
            }
        }
        let def = b"/Users/User";
        self.home_path[..def.len()].copy_from_slice(def);
        self.home_len = def.len();
    }

    pub fn home_bytes(&self) -> &[u8] {
        &self.home_path[..self.home_len]
    }
}

fn query_cmd(cmd: &[u8], dst: &mut [u8; 1024], last_err: &mut i64) -> usize {
    query_cmd_buf(cmd, dst, last_err)
}

fn query_cmd_buf(cmd: &[u8], dst: &mut [u8], last_err: &mut i64) -> usize {
    let mut tmp = [0u8; 4096];
    let res = abi::shell_exec(cmd, &mut tmp);
    if res < 0 {
        *last_err = res;
        let msg = if res == abi::EPERM {
            b"Shell capability (0x04) not granted" as &[u8]
        } else {
            b"Command unavailable"
        };
        let n = msg.len().min(dst.len());
        dst[..n].copy_from_slice(&msg[..n]);
        return n;
    }
    let n = (res as usize).min(dst.len());
    dst[..n].copy_from_slice(&tmp[..n]);
    n
}

fn parse_u32_prefix(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let mut val = 0u32;
    let mut idx = 0;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        val = val.saturating_mul(10).saturating_add(u32::from(bytes[idx] - b'0'));
        idx += 1;
    }
    if idx == 0 {
        None
    } else {
        Some((val, &bytes[idx..]))
    }
}

fn parse_labeled_u64(text: &[u8], label: &[u8]) -> u64 {
    let Some(position) = text.windows(label.len()).position(|window| window == label) else {
        return 0;
    };
    let mut rest = &text[position + label.len()..];
    while rest.first().is_some_and(u8::is_ascii_whitespace) {
        rest = &rest[1..];
    }
    let mut value = 0u64;
    let mut digits = 0;
    for byte in rest {
        if !byte.is_ascii_digit() {
            break;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(*byte - b'0'));
        digits += 1;
    }
    if digits == 0 { 0 } else { value }
}
