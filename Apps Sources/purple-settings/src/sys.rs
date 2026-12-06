//! Live Purple OS telemetry & AegisShell (`0x110A` / `0x110B`) system queries.

use crate::abi;

pub struct SysTelemetry {
    pub home_path: [u8; 96],
    pub home_len: usize,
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
        self.tasks_len = query_cmd(b"tasks", &mut self.tasks_out, &mut self.last_shell_err);
        self.devices_len = query_cmd(b"devices", &mut self.devices_out, &mut self.last_shell_err);
        self.comp_len = query_cmd(b"compositor", &mut self.comp_out, &mut self.last_shell_err);
        self.net_len = query_cmd(b"ifconfig", &mut self.net_out, &mut self.last_shell_err);
        self.apps_len = query_cmd(b"ls -la /System/Applications", &mut self.apps_out, &mut self.last_shell_err);
        self.storage_len = query_cmd(b"df", &mut self.storage_out, &mut self.last_shell_err);
        self.mount_len = query_cmd(b"mount", &mut self.mount_out, &mut self.last_shell_err);
        self.cpu_len = query_cmd(b"cpuinfo", &mut self.cpu_out, &mut self.last_shell_err);
        self.mem_len = query_cmd(b"mem", &mut self.mem_out, &mut self.last_shell_err);
    }

    fn query_home(&mut self) {
        let mut pbuf = [0u8; 96];
        let n = abi::shell_prompt(&mut pbuf);
        if n > 0 {
            let slice = &pbuf[..(n as usize).min(96)];
            if let Some(pos) = slice.iter().position(|&b| b == b'/') {
                let mut end = pos;
                while end < slice.len()
                    && !matches!(slice[end], b'>' | b'$' | b' ' | b'\n' | b'\r')
                {
                    end += 1;
                }
                let len = (end - pos).min(96);
                self.home_path[..len].copy_from_slice(&slice[pos..pos + len]);
                self.home_len = len;
                return;
            }
        }
        let def = b"/Users/aegis";
        self.home_path[..def.len()].copy_from_slice(def);
        self.home_len = def.len();
    }

    pub fn home_bytes(&self) -> &[u8] {
        &self.home_path[..self.home_len]
    }
}

fn query_cmd(cmd: &[u8], dst: &mut [u8; 1024], last_err: &mut i64) -> usize {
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
