//! SNTP internet time sync (Voidgate network-manager clock discipline).
//!
//! Platform plumbing alongside DHCP/DNS: a small SNTP client that
//! disciplines the kernel wall clock from NTP servers so TLS certificate
//! validity checks (`tls.rs::wall_unix`) run against accurate time.
//! Failure is non-fatal: without a sync, `unix_now()` falls back to the
//! RTC with zero offset (previous behaviour, loudly logged once).

use crate::sync::Spinlock;
use core::sync::atomic::{AtomicBool, AtomicI64, Ordering};

pub const NTP_PORT: u16 = 123;
const NTP_EPOCH_DIFF: i64 = 2_208_988_800; // 1900 -> 1970
const SYNC_INTERVAL_TICKS: u64 = 3600 * 100; // 100 Hz PIT
const ATTEMPT_TIMEOUT_MS: u64 = 3000;

const SERVERS: [&str; 3] = ["time.google.com", "pool.ntp.org", "time.cloudflare.com"];

static OFFSET_SECS: AtomicI64 = AtomicI64::new(0);
static LAST_SYNC_TICK: AtomicI64 = AtomicI64::new(-1);
static SYNC_WARNED: AtomicBool = AtomicBool::new(false);
static LAST_ATTEMPT_TICK: AtomicI64 = AtomicI64::new(-1);
const RETRY_INTERVAL_TICKS: i64 = 60 * 100; // 60 s between failed attempts

#[derive(Clone, Copy)]
struct Pending {
    server: [u8; 4],
    port: u16,
    transmit_ntp: u64,
    sent_unix_q32: i128, // local send time, NTP-epoch Q32.32 seconds
}

static PENDING: Spinlock<Option<Pending>> = Spinlock::new(None);
static RESULT: Spinlock<Option<i64>> = Spinlock::new(None);

/// RTC wall-clock unix seconds (no NTP correction).
pub fn rtc_unix_now() -> i64 {
    let t = crate::drivers::rtc::get_time();
    let year = if (t.year as i64) < 100 { t.year as i64 + 2000 } else { t.year as i64 };
    crate::net::tls_prim::days_from_civil(year, t.month as u32, t.day as u32) * 86400
        + t.hour as i64 * 3600
        + t.minute as i64 * 60
        + t.second as i64
}

/// Accurate unix time: RTC + applied SNTP offset (0 until first sync).
pub fn unix_now() -> i64 {
    rtc_unix_now().saturating_add(OFFSET_SECS.load(Ordering::Relaxed))
}

pub fn offset_secs() -> i64 {
    OFFSET_SECS.load(Ordering::Relaxed)
}

pub fn synced() -> bool {
    LAST_SYNC_TICK.load(Ordering::Relaxed) >= 0
}

#[allow(dead_code)]
fn ntp_ts_to_q32(secs: u64, frac: u32) -> i128 {
    ((secs as i128) << 32) | frac as i128
}

fn unix_q32_now_ntp_epoch() -> i128 {
    ((unix_now() + NTP_EPOCH_DIFF) as i128) << 32
}

fn parse_ts(bytes: &[u8]) -> u64 {
    // 64-bit NTP timestamp (sec<<32 | frac) from 8 bytes.
    let mut v: u64 = 0;
    for &b in bytes {
        v = (v << 8) | b as u64;
    }
    v
}

/// Called from `net::poll` receive path for every UDP packet whose
/// destination port matches our pending SNTP port.
pub fn receive(src_ip: [u8; 4], src_port: u16, payload: &[u8]) {
    let Some(pending) = *PENDING.lock() else { return };
    // Diagnostics while an exchange is pending (one line per candidate
    // packet; exchanges are rare and bounded by the retry throttle).
    crate::drivers::serial::print("SNTP rx: from ");
    crate::drivers::serial::print_u64(src_ip[0] as u64);
    crate::drivers::serial::print(".");
    crate::drivers::serial::print_u64(src_ip[1] as u64);
    crate::drivers::serial::print(".");
    crate::drivers::serial::print_u64(src_ip[2] as u64);
    crate::drivers::serial::print(".");
    crate::drivers::serial::print_u64(src_ip[3] as u64);
    crate::drivers::serial::print(" port=");
    crate::drivers::serial::print_u64(src_port as u64);
    crate::drivers::serial::print(" len=");
    crate::drivers::serial::print_u64(payload.len() as u64);
    crate::drivers::serial::println("");
    if src_ip != pending.server || src_port != NTP_PORT || payload.len() < 48 {
        return;
    }
    // `payload` is the IP payload (UDP header still attached, same
    // convention as dns::receive) — strip it before NTP parsing.
    let Some((udp_hdr, ntp)) = super::udp::UdpHeader::parse(payload) else {
        return;
    };
    if udp_hdr.dst_port != pending.port || ntp.len() < 48 {
        return;
    }
    let payload = ntp;
    let first = payload[0];
    let li = first >> 6;
    let mode = first & 0x7;
    let stratum = payload[1];
    if li == 3 || (mode != 4 && mode != 5) || stratum == 0 || stratum > 15 {
        return;
    }
    let originate = parse_ts(&payload[24..32]);
    if originate != pending.transmit_ntp {
        return;
    }
    let t2 = parse_ts(&payload[32..40]) as i128;
    let t3 = parse_ts(&payload[40..48]) as i128;
    let t4 = unix_q32_now_ntp_epoch();
    // offset = ((t2 - t1) + (t3 - t4)) / 2  (all Q32.32 NTP-epoch seconds)
    let offset_q32 = ((t2 - pending.sent_unix_q32) + (t3 - t4)) / 2;
    let offset_secs_i = (offset_q32 >> 32) as i64;
    const MAX_SANE_OFFSET: i64 = 5 * 366 * 86400;
    if offset_secs_i.abs() > MAX_SANE_OFFSET {
        return;
    }
    *RESULT.lock() = Some(offset_secs_i);
    *PENDING.lock() = None;
}

/// Attempt a sync when due (called from the shell/network poll loop).
/// Non-blocking across calls: starts one exchange, subsequent calls
/// reap the result or time out. Blocking itself happens only inside
/// the short poll waits of the exchange (same pattern as DNS).

/// Perform an immediate on-demand SNTP clock synchronization (for terminal `timesync`
/// and Ring-3 Settings). Returns the applied offset in seconds on success.
pub fn sync_now() -> Result<i64, &'static str> {
    let cfg_ip = super::get_ip();
    if cfg_ip == [0; 4] {
        return Err("No IPv4 address configured (run dhcp or connect to a network first)");
    }
    *PENDING.lock() = None;
    let _ = RESULT.lock().take();
    let mut last_err = "NTP exchange failed";
    for host in SERVERS {
        let server = match super::dns::resolve_auto(host) {
            Ok(ip) => ip,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        match exchange(cfg_ip, server) {
            Ok(()) => {
                if let Some(offset) = RESULT.lock().take() {
                    OFFSET_SECS.fetch_add(offset, Ordering::Relaxed);
                    let now_tick = crate::drivers::pit::get_ticks() as i64;
                    LAST_SYNC_TICK.store(now_tick, Ordering::Relaxed);
                    LAST_ATTEMPT_TICK.store(now_tick, Ordering::Relaxed);
                    return Ok(offset);
                }
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    Err(last_err)
}

pub fn maybe_sync() {
    if PENDING.lock().is_some() {
        return;
    }
    let now_tick = crate::drivers::pit::get_ticks() as i64;
    let last = LAST_SYNC_TICK.load(Ordering::Relaxed);
    if last >= 0 && now_tick - last < SYNC_INTERVAL_TICKS as i64 {
        return;
    }
    if let Some(offset) = RESULT.lock().take() {
        // `offset` is measured against the already corrected clock, so it
        // accumulates on top of the previous correction instead of
        // replacing it.
        OFFSET_SECS.fetch_add(offset, Ordering::Relaxed);
        LAST_SYNC_TICK.store(now_tick, Ordering::Relaxed);
        crate::drivers::serial::println("SNTP: clock synchronized via NTP");
        return;
    }
    let last_attempt = LAST_ATTEMPT_TICK.load(Ordering::Relaxed);
    if last_attempt >= 0 && now_tick - last_attempt < RETRY_INTERVAL_TICKS {
        return;
    }
    let cfg_ip = super::get_ip();
    if cfg_ip == [0; 4] {
        return;
    }
    LAST_ATTEMPT_TICK.store(now_tick, Ordering::Relaxed);
    // Rotate servers by last-sync index to spread load.
    let idx = ((now_tick.max(0) as usize) / 3600) % SERVERS.len();
    let host = SERVERS[idx];
    let server = match super::dns::resolve_auto(host) {
        Ok(ip) => ip,
        Err(reason) => {
            if !SYNC_WARNED.swap(true, Ordering::Relaxed) {
                crate::drivers::serial::print("SNTP: DNS resolve failed: ");
                crate::drivers::serial::println(reason);
            }
            return;
        }
    };
    if let Err(reason) = exchange(cfg_ip, server) {
        crate::drivers::serial::print("SNTP: exchange failed: ");
        crate::drivers::serial::println(reason);
    }
}

fn exchange(_cfg_ip: [u8; 4], server: [u8; 4]) -> Result<(), &'static str> {
    let config = *super::NET_CONFIG.lock();
    let mac = super::get_my_mac().ok_or("No active Ethernet interface")?;
    let mask = u32::from_be_bytes(config.subnet);
    let hop = if (u32::from_be_bytes(config.ip) ^ u32::from_be_bytes(server)) & mask == 0 {
        server
    } else {
        config.gateway
    };
    if hop == [0; 4] {
        return Err("No IPv4 route to NTP server");
    }
    if crate::net::arp::lookup_mac(hop).is_none() {
        crate::net::arp::send_arp_request(hop)?;
    }
    let start = crate::drivers::pit::get_ticks();
    let destination = loop {
        super::poll();
        if let Some(mac) = crate::net::arp::lookup_mac(hop) {
            break mac;
        }
        if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(start)) >= ATTEMPT_TIMEOUT_MS {
            return Err("NTP next-hop ARP timed out");
        }
        crate::drivers::pit::delay_ms(2);
    };
    // Ephemeral source port in the same range DNS uses.
    let seed = crate::drivers::pit::get_ticks() as u32 ^ u32::from_be_bytes(config.ip);
    let port = 49152 + ((seed >> 8) as u16 & 0x3fff);
    let sent_unix_q32 = unix_q32_now_ntp_epoch();
    let transmit = sent_unix_q32 as u64;
    let mut req = [0u8; 48];
    req[0] = 0x23; // LI=0, VN=4, Mode=3 (client)
    req[1] = 15; // max poll hint (advisory)
    req[40..48].copy_from_slice(&transmit.to_be_bytes());
    *PENDING.lock() = Some(Pending { server, port, transmit_ntp: transmit, sent_unix_q32 });
    let mut frame = [0u8; 512];
    let eth_len = super::eth::EthHeader { dst_mac: destination, src_mac: mac, ether_type: super::eth::ETHERTYPE_IPV4 }.write_to(&mut frame);
    let ip_len = super::ipv4::IPV4_HEADER_MIN_LEN;
    let udp_len = super::udp::UdpHeader { src_port: port, dst_port: NTP_PORT, length: 0, checksum: 0 }
        .write_ipv4(&req, config.ip, server, &mut frame[eth_len + ip_len..]);
    super::ipv4::Ipv4Header {
        version_ihl: super::ipv4::IPV4_VERSION_IHL_MIN,
        dscp_ecn: 0,
        total_len: (ip_len + udp_len) as u16,
        id: (seed >> 16) as u16,
        flags_frag: 0x4000,
        ttl: 64,
        protocol: super::ipv4::IP_PROTO_UDP,
        checksum: 0,
        src_ip: config.ip,
        dst_ip: server,
    }
    .write_to(&mut frame[eth_len..eth_len + ip_len]);
    // Voidgate LOCAL_OUT for the NTP request itself (service=Dhcp-like
    // system traffic; tagged System so lockdown DNS-style rules can pin it).
    {
        let mut ctx = crate::kernel::sys_services::PacketCtx::new(crate::kernel::sys_services::HOOK_LOCAL_OUT);
        ctx.family = 4;
        ctx.proto = super::ipv4::IP_PROTO_UDP;
        ctx.src_ip = config.ip;
        ctx.dst_ip = server;
        ctx.src_port = port;
        ctx.dst_port = NTP_PORT;
        ctx.service = crate::kernel::sys_services::SVC_SYSTEM;
        ctx.pkt_len = (ip_len + udp_len) as u32;
        if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
            *PENDING.lock() = None;
            return Err("SNTP blocked by voidgate");
        }
    }
    if let Err(e) = super::send_raw(&frame[..eth_len + ip_len + udp_len]) {
        // Never leave PENDING set on a failed send: maybe_sync() would
        // then return forever and SNTP would stay disabled.
        *PENDING.lock() = None;
        return Err(e);
    }
    let start = crate::drivers::pit::get_ticks();
    loop {
        super::poll();
        if RESULT.lock().is_some() {
            return Ok(());
        }
        if crate::drivers::pit::ticks_to_millis(crate::drivers::pit::get_ticks().saturating_sub(start)) >= ATTEMPT_TIMEOUT_MS {
            *PENDING.lock() = None;
            if !SYNC_WARNED.swap(true, Ordering::Relaxed) {
                crate::drivers::serial::println("SNTP: no reply (clock stays on RTC; TLS validity uses RTC until synced)");
            }
            return Err("SNTP reply timed out");
        }
        crate::drivers::pit::delay_ms(2);
    }
}

pub fn unix_to_wall_time(unix_secs: i64) -> crate::drivers::rtc::WallTime {
    let secs = unix_secs.max(0);
    let mut days = secs / 86_400;
    let rem = secs % 86_400;
    let hour = (rem / 3600) as u8;
    let minute = ((rem % 3600) / 60) as u8;
    let second = (rem % 60) as u8;
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm)
    days += 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let doe = (days - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    crate::drivers::rtc::WallTime {
        year: y as u16,
        month: m as u8,
        day: d as u8,
        hour,
        minute,
        second,
    }
}

pub fn local_wall_time() -> crate::drivers::rtc::WallTime {
    let tz_mins = crate::kernel::preferences::timezone_offset_minutes() as i64;
    unix_to_wall_time(unix_now() + tz_mins * 60)
}
