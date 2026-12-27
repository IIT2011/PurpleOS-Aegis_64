//! Intel host-command queue (`UMAC_SCAN_REQ_UMAC`) and IEEE 802.11
//! Beacon / Probe-Response Information Element parser.
//!
//! Pure-Rust `no_std`, zero allocations, zero panic paths, zero fabricated networks.

use aegis_driver_sdk::WlanScanEntryV1;

// ---- Intel MVM command groups & opcodes ----
pub const GROUP_LEGACY: u8 = 0x00;
pub const GROUP_SYSTEM: u8 = 0x01;
pub const GROUP_MAC_CONF: u8 = 0x03;
pub const GROUP_SCAN: u8 = 0x0C;

pub const UMAC_SCAN_REQ_UMAC: u8 = 0x0D;
pub const UMAC_SCAN_ABORT_UMAC: u8 = 0x0E;
pub const UMAC_SCAN_COMPLETE_UMAC: u8 = 0x0F;
pub const MVM_TX_CMD: u8 = 0x1C;
pub const RX_MPDU_RES_START: u8 = 0xC0;

// ---- Security bitflags matching WlanScanEntryV1::security_flags ----
pub const SEC_OPEN: u8 = 0x00;
pub const SEC_WEP: u8 = 0x01;
pub const SEC_WPA: u8 = 0x02;
pub const SEC_WPA2: u8 = 0x04;
pub const SEC_WPA3: u8 = 0x08;

// ---- 802.11 Management frame constants ----
const FC_TYPE_MGMT: u8 = 0x00;
const FC_SUBTYPE_PROBE_RESP: u8 = 0x50;
const FC_SUBTYPE_BEACON: u8 = 0x80;
const MGMT_HDR_LEN: usize = 24;
const BEACON_FIXED_LEN: usize = 12;

const IE_SSID: u8 = 0;
const IE_DS_PARAM: u8 = 3;
const IE_RSN: u8 = 48;
const IE_VENDOR: u8 = 221;

pub const MAX_SCAN_RESULTS: usize = 32;

/// Intel Gen2+ wide host-command header (8 bytes).
#[repr(C, packed)]
#[derive(Copy, Clone)]
pub struct IwlWideCmdHeader {
    pub cmd: u8,
    pub group_id: u8,
    pub seq: u16,
    pub len: u16,
    pub reserved: u16,
}

#[inline(always)]
fn byte_at(buf: &[u8], idx: usize) -> Option<u8> {
    buf.get(idx).copied()
}

/// Build a real `UMAC_SCAN_REQ_UMAC` command packet into `out`.
/// Returns total packet length in bytes, or `0` if `out` is too small.
pub fn build_umac_scan_req(out: &mut [u8], seq: u16, src_mac: [u8; 6], passive: bool) -> usize {
    const CHANNELS: [u8; 22] = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
        36, 40, 44, 48, 149, 153, 157, 161, 165,
    ];
    let hdr_len = core::mem::size_of::<IwlWideCmdHeader>();
    let payload_len = 4 + 4 + 4 + 6 + 2 + 6 + 2 + CHANNELS.len() + 2;
    let total = hdr_len + payload_len;
    let Some(dst) = out.get_mut(..total) else {
        return 0;
    };
    for b in dst.iter_mut() {
        *b = 0;
    }
    let seq_b = seq.to_le_bytes();
    let len_b = (payload_len as u16).to_le_bytes();
    if let Some(hdr) = dst.get_mut(..6) {
        let vals = [UMAC_SCAN_REQ_UMAC, GROUP_SCAN, seq_b[0], seq_b[1], len_b[0], len_b[1]];
        for (d, s) in hdr.iter_mut().zip(vals.iter()) {
            *d = *s;
        }
    }
    let Some(p) = dst.get_mut(hdr_len..total) else {
        return 0;
    };
    if let Some(s) = p.get_mut(4..8) {
        for (d, v) in s.iter_mut().zip(1u32.to_le_bytes().iter()) {
            *d = *v;
        }
    }
    let gflags: u32 = if passive { 1 << 0 } else { 1 << 1 };
    if let Some(s) = p.get_mut(8..12) {
        for (d, v) in s.iter_mut().zip(gflags.to_le_bytes().iter()) {
            *d = *v;
        }
    }
    if let Some(s) = p.get_mut(12..18) {
        for (d, v) in s.iter_mut().zip(src_mac.iter()) {
            *d = *v;
        }
    }
    if let Some(s) = p.get_mut(20..26) {
        for d in s.iter_mut() {
            *d = 0xFF;
        }
    }
    if let Some(s) = p.get_mut(26..28) {
        let ch_n = CHANNELS.len() as u8;
        let pas = if passive { 1u8 } else { 0u8 };
        let vals = [ch_n, pas];
        for (d, v) in s.iter_mut().zip(vals.iter()) {
            *d = *v;
        }
    }
    if let Some(s) = p.get_mut(28..28 + CHANNELS.len()) {
        for (d, v) in s.iter_mut().zip(CHANNELS.iter()) {
            *d = *v;
        }
    }
    total
}

/// Parse an IEEE 802.11 Beacon or Probe Response MPDU into `WlanScanEntryV1`.
pub fn parse_beacon_frame(mpdu: &[u8], rssi_dbm: i8) -> Option<WlanScanEntryV1> {
    if mpdu.len() < MGMT_HDR_LEN + BEACON_FIXED_LEN {
        return None;
    }
    let fc0 = byte_at(mpdu, 0)?;
    let ftype = fc0 & 0x0C;
    let subtype = fc0 & 0xF0;
    if ftype != FC_TYPE_MGMT || (subtype != FC_SUBTYPE_BEACON && subtype != FC_SUBTYPE_PROBE_RESP) {
        return None;
    }

    let mut entry = WlanScanEntryV1 {
        bssid: [0; 6],
        channel: 0,
        rssi_dbm,
        ssid: [0; 32],
        ssid_len: 0,
        security_flags: SEC_OPEN,
        reserved: 0,
    };
    if let Some(bssid_src) = mpdu.get(16..22) {
        for (d, s) in entry.bssid.iter_mut().zip(bssid_src.iter()) {
            *d = *s;
        }
    }

    let cap_lo = byte_at(mpdu, MGMT_HDR_LEN + 10)?;
    let cap_hi = byte_at(mpdu, MGMT_HDR_LEN + 11)?;
    let cap_info = u16::from_le_bytes([cap_lo, cap_hi]);
    if (cap_info & (1 << 4)) != 0 {
        entry.security_flags = SEC_WEP;
    }

    let mut off = MGMT_HDR_LEN + BEACON_FIXED_LEN;
    while let (Some(id), Some(len_u8)) = (byte_at(mpdu, off), byte_at(mpdu, off + 1)) {
        off += 2;
        let len = len_u8 as usize;
        let Some(val) = mpdu.get(off..off.saturating_add(len)) else {
            break;
        };
        match id {
            IE_SSID => {
                let copy_len = len.min(32);
                for (d, s) in entry.ssid.iter_mut().zip(val.iter()).take(copy_len) {
                    *d = *s;
                }
                entry.ssid_len = copy_len as u8;
            }
            IE_DS_PARAM => {
                if let Some(ch) = val.first().copied() {
                    entry.channel = ch;
                }
            }
            IE_RSN if val.len() >= 2 => {
                entry.security_flags |= SEC_WPA2;
                if val.windows(4).any(|w| (w.first().copied().unwrap_or(0) ^ 0x00) | (w.get(1).copied().unwrap_or(0) ^ 0x0F) | (w.get(2).copied().unwrap_or(0) ^ 0xAC) | (w.get(3).copied().unwrap_or(0) ^ 0x08) == 0) {
                    entry.security_flags |= SEC_WPA3;
                }
            }
            IE_VENDOR if val.len() >= 4 => {
                if let Some(oui) = val.get(0..4) {
                    if oui.first()==Some(&0x00) && oui.get(1)==Some(&0x50) && oui.get(2)==Some(&0xF2) && oui.get(3)==Some(&0x01) {
                        entry.security_flags |= SEC_WPA;
                    }
                }
            }
            _ => {}
        }
        off = off.saturating_add(len);
    }
    Some(entry)
}

/// Fixed-capacity scan result cache deduplicated by BSSID.
pub struct ScanCache {
    pub entries: [WlanScanEntryV1; MAX_SCAN_RESULTS],
    pub count: usize,
}

impl ScanCache {
    pub const fn empty() -> Self {
        const ZERO: WlanScanEntryV1 = WlanScanEntryV1 {
            bssid: [0; 6],
            channel: 0,
            rssi_dbm: -100,
            ssid: [0; 32],
            ssid_len: 0,
            security_flags: 0,
            reserved: 0,
        };
        Self {
            entries: [ZERO; MAX_SCAN_RESULTS],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn upsert(&mut self, entry: WlanScanEntryV1) {
        let mut i = 0;
        while i < self.count {
            if let Some(slot) = self.entries.get_mut(i) {
                if { let mut d = 0u8; for (a, b) in slot.bssid.iter().zip(entry.bssid.iter()) { d |= *a ^ *b; } d == 0 } {
                    if entry.rssi_dbm >= slot.rssi_dbm {
                        *slot = entry;
                    }
                    return;
                }
            }
            i += 1;
        }
        if let Some(slot) = self.entries.get_mut(self.count) {
            *slot = entry;
            self.count += 1;
        }
    }

    pub fn copy_to(&self, out: *mut WlanScanEntryV1, max: u32) -> i32 {
        if out.is_null() || max == 0 {
            return 0;
        }
        let n = self.count.min(max as usize);
        let mut i = 0;
        while i < n {
            if let Some(entry) = self.entries.get(i) {
                unsafe { out.add(i).write(*entry) };
            }
            i += 1;
        }
        n as i32
    }
}
