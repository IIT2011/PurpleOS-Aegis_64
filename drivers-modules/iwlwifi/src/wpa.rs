//! Pure-Rust `no_std` IEEE 802.11i WPA2-PSK crypto & 4-way EAPOL-Key handshake.
//!
//! Zero allocations, zero panic paths (strict APDRV ABI v3 compliant).

#[inline(always)]
fn slice_le(a: &[u8], b: &[u8]) -> bool {
    for (x, y) in a.iter().zip(b.iter()) {
        if *x < *y { return true; }
        if *x > *y { return false; }
    }
    true
}


#[inline(always)]
fn copy_bytes(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        *d = *s;
    }
}

// ---- SHA-1 (FIPS 180-4) ----
fn sha1_compress(state: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0u32; 80];
    let mut i = 0;
    while i < 16 {
        let base = i * 4;
        if let (Some(b0), Some(b1), Some(b2), Some(b3), Some(slot)) = (
            block.get(base).copied(),
            block.get(base + 1).copied(),
            block.get(base + 2).copied(),
            block.get(base + 3).copied(),
            w.get_mut(i),
        ) {
            *slot = u32::from_be_bytes([b0, b1, b2, b3]);
        }
        i += 1;
    }
    while i < 80 {
        let v = w.get(i - 3).copied().unwrap_or(0)
            ^ w.get(i - 8).copied().unwrap_or(0)
            ^ w.get(i - 14).copied().unwrap_or(0)
            ^ w.get(i - 16).copied().unwrap_or(0);
        if let Some(slot) = w.get_mut(i) {
            *slot = v.rotate_left(1);
        }
        i += 1;
    }

    let (mut a, mut b, mut c, mut d, mut e) = (state[0], state[1], state[2], state[3], state[4]);
    let mut r = 0;
    while r < 80 {
        let (f, k) = match r {
            0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
            _ => (b ^ c ^ d, 0xCA62_C1D6u32),
        };
        let wr = w.get(r).copied().unwrap_or(0);
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(wr);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
        r += 1;
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}

#[derive(Copy, Clone)]
pub struct Sha1 {
    state: [u32; 5],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha1 {
    pub const fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        let mut idx = 0;
        while idx < data.len() {
            let avail = 64usize.saturating_sub(self.buf_len);
            let rem = data.len().saturating_sub(idx);
            let take = avail.min(rem);
            if let (Some(dst), Some(src)) = (
                self.buf.get_mut(self.buf_len..self.buf_len + take),
                data.get(idx..idx + take),
            ) {
                copy_bytes(dst, src);
            }
            self.buf_len += take;
            idx += take;
            if self.buf_len == 64 {
                let blk = self.buf;
                sha1_compress(&mut self.state, &blk);
                self.buf_len = 0;
            }
        }
    }

    pub fn finish(mut self) -> [u8; 20] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0x00]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = [0u8; 20];
        let mut i = 0;
        while i < 5 {
            if let (Some(dst), Some(st)) = (out.get_mut(i * 4..i * 4 + 4), self.state.get(i)) {
                copy_bytes(dst, &st.to_be_bytes());
            }
            i += 1;
        }
        out
    }
}

pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        let mut h = Sha1::new();
        h.update(key);
        let d = h.finish();
        copy_bytes(&mut k_pad, &d);
    } else {
        copy_bytes(&mut k_pad, key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5Cu8; 64];
    for ((ip, op), kp) in ipad.iter_mut().zip(opad.iter_mut()).zip(k_pad.iter()) {
        *ip ^= *kp;
        *op ^= *kp;
    }
    let mut inner = Sha1::new();
    inner.update(&ipad);
    inner.update(data);
    let inner_digest = inner.finish();

    let mut outer = Sha1::new();
    outer.update(&opad);
    outer.update(&inner_digest);
    outer.finish()
}

/// Derive the 32-byte WPA2 Pairwise Master Key (PMK) via PBKDF2-HMAC-SHA1 (4096 rounds).
pub fn pbkdf2_sha1_pmk(passphrase: &[u8], ssid: &[u8]) -> [u8; 32] {
    let mut pmk = [0u8; 32];
    let mut salt_blk = [0u8; 36];
    let slen = ssid.len().min(32);
    copy_bytes(&mut salt_blk, ssid);

    for block_idx in 1u32..=2u32 {
        if let Some(dst) = salt_blk.get_mut(slen..slen + 4) {
            copy_bytes(dst, &block_idx.to_be_bytes());
        }
        let Some(salt_slice) = salt_blk.get(..slen + 4) else {
            break;
        };
        let mut u = hmac_sha1(passphrase, salt_slice);
        let mut t = u;
        let mut iter = 1usize;
        while iter < 4096 {
            u = hmac_sha1(passphrase, &u);
            for (tj, uj) in t.iter_mut().zip(u.iter()) {
                *tj ^= *uj;
            }
            iter += 1;
        }
        if block_idx == 1 {
            if let Some(dst) = pmk.get_mut(0..20) {
                copy_bytes(dst, &t);
            }
        } else if let Some(dst) = pmk.get_mut(20..32) {
            copy_bytes(dst, &t);
        }
    }
    pmk
}

/// Pairwise Transient Key (PTK) for WPA2-CCMP (384 bits = 48 bytes).
#[derive(Copy, Clone, Default)]
pub struct Ptk {
    pub kck: [u8; 16],
    pub kek: [u8; 16],
    pub tk: [u8; 16],
}

/// IEEE 802.11i PRF-384 `"Pairwise key expansion"` key derivation.
pub fn derive_ptk_384(
    pmk: &[u8; 32],
    aa: &[u8; 6],
    spa: &[u8; 6],
    anonce: &[u8; 32],
    snonce: &[u8; 32],
) -> Ptk {
    let (min_mac, max_mac) = if slice_le(aa, spa) { (aa, spa) } else { (spa, aa) };
    let (min_nonce, max_nonce) = if slice_le(anonce, snonce) { (anonce, snonce) } else { (snonce, anonce) };

    const LABEL: &[u8] = b"Pairwise key expansion\0";
    let mut msg = [0u8; 100];
    if let Some(s) = msg.get_mut(0..23) { copy_bytes(s, LABEL); }
    if let Some(s) = msg.get_mut(23..29) { copy_bytes(s, min_mac); }
    if let Some(s) = msg.get_mut(29..35) { copy_bytes(s, max_mac); }
    if let Some(s) = msg.get_mut(35..67) { copy_bytes(s, min_nonce); }
    if let Some(s) = msg.get_mut(67..99) { copy_bytes(s, max_nonce); }

    let mut out = [0u8; 60];
    for i in 0u8..3u8 {
        if let Some(c) = msg.get_mut(99) { *c = i; }
        let d = hmac_sha1(pmk, &msg);
        let start = (i as usize) * 20;
        if let Some(s) = out.get_mut(start..start + 20) {
            copy_bytes(s, &d);
        }
    }

    let mut ptk = Ptk::default();
    if let Some(s) = out.get(0..16) { copy_bytes(&mut ptk.kck, s); }
    if let Some(s) = out.get(16..32) { copy_bytes(&mut ptk.kek, s); }
    if let Some(s) = out.get(32..48) { copy_bytes(&mut ptk.tk, s); }
    ptk
}

/// Compute EAPOL-Key MIC (HMAC-SHA1-128) with the 16-byte MIC field (offset 81..97) zeroed.
pub fn compute_eapol_mic(kck: &[u8; 16], eapol_frame: &[u8]) -> [u8; 16] {
    let mut tmp = [0u8; 256];
    let n = eapol_frame.len().min(tmp.len());
    copy_bytes(&mut tmp, eapol_frame);
    if let Some(mic_field) = tmp.get_mut(81..97) {
        for b in mic_field.iter_mut() {
            *b = 0;
        }
    }
    let slice = tmp.get(..n).unwrap_or(&[]);
    let full = hmac_sha1(kck, slice);
    let mut mic = [0u8; 16];
    copy_bytes(&mut mic, &full);
    mic
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum WpaState {
    Idle,
    WaitM1,
    WaitM3,
    Established,
    Failed,
}

/// WPA2-PSK 4-way handshake engine.
pub struct WpaHandshake {
    pub state: WpaState,
    pub pmk: [u8; 32],
    pub ptk: Ptk,
    pub anonce: [u8; 32],
    pub snonce: [u8; 32],
    pub replay_counter: u64,
}

impl WpaHandshake {
    pub const fn new() -> Self {
        Self {
            state: WpaState::Idle,
            pmk: [0; 32],
            ptk: Ptk {
                kck: [0; 16],
                kek: [0; 16],
                tk: [0; 16],
            },
            anonce: [0; 32],
            snonce: [0; 32],
            replay_counter: 0,
        }
    }

    pub fn begin(&mut self, ssid: &[u8], passphrase: &[u8], snonce: [u8; 32]) {
        self.pmk = pbkdf2_sha1_pmk(passphrase, ssid);
        self.snonce = snonce;
        self.state = WpaState::WaitM1;
    }

    /// Process incoming EAPOL-Key frame (M1 or M3) and build outgoing reply (M2 or M4).
    pub fn process_eapol(
        &mut self,
        rx_frame: &[u8],
        aa: &[u8; 6],
        spa: &[u8; 6],
        tx_out: &mut [u8],
    ) -> usize {
        if rx_frame.len() < 99 || tx_out.len() < 121 {
            return 0;
        }
        let (Some(ki0), Some(ki1)) = (rx_frame.get(5).copied(), rx_frame.get(6).copied()) else {
            return 0;
        };
        let key_info = u16::from_be_bytes([ki0, ki1]);
        let pairwise = (key_info & (1 << 3)) != 0;
        let has_mic = (key_info & (1 << 8)) != 0;
        let is_ack = (key_info & (1 << 7)) != 0;
        if !pairwise || !is_ack {
            return 0;
        }
        let mut rbytes = [0u8; 8];
        if let Some(s) = rx_frame.get(9..17) {
            copy_bytes(&mut rbytes, s);
        }
        let replay = u64::from_be_bytes(rbytes);

        if !has_mic && self.state == WpaState::WaitM1 {
            if let Some(an) = rx_frame.get(17..49) {
                copy_bytes(&mut self.anonce, an);
            }
            self.replay_counter = replay;
            self.ptk = derive_ptk_384(&self.pmk, aa, spa, &self.anonce, &self.snonce);

            const RSN_IE: [u8; 22] = [
                0x30, 0x14, 0x01, 0x00,
                0x00, 0x0F, 0xAC, 0x04,
                0x01, 0x00, 0x00, 0x0F, 0xAC, 0x04,
                0x01, 0x00, 0x00, 0x0F, 0xAC, 0x02,
                0x00, 0x00,
            ];
            let total = 99 + RSN_IE.len();
            let Some(pkt) = tx_out.get_mut(..total) else { return 0; };
            for b in pkt.iter_mut() { *b = 0; }
            if let Some(h) = pkt.get_mut(0..9) {
                let bl = ((total - 4) as u16).to_be_bytes();
                let vals = [0x02u8, 0x03, bl[0], bl[1], 0x02, 0x01, 0x0A, 0x00, 0x10];
                copy_bytes(h, &vals);
            }
            if let Some(s) = pkt.get_mut(9..17) { copy_bytes(s, &replay.to_be_bytes()); }
            if let Some(s) = pkt.get_mut(17..49) { copy_bytes(s, &self.snonce); }
            if let Some(s) = pkt.get_mut(97..99) { copy_bytes(s, &(RSN_IE.len() as u16).to_be_bytes()); }
            if let Some(s) = pkt.get_mut(99..total) { copy_bytes(s, &RSN_IE); }
            let mic = compute_eapol_mic(&self.ptk.kck, pkt);
            if let Some(s) = pkt.get_mut(81..97) { copy_bytes(s, &mic); }
            self.state = WpaState::WaitM3;
            return total;
        }

        if has_mic && self.state == WpaState::WaitM3 {
            let expected_mic = compute_eapol_mic(&self.ptk.kck, rx_frame);
            if !rx_frame.get(81..97).map_or(false, |m| { let mut d = 0u8; for (a, b) in m.iter().zip(expected_mic.iter()) { d |= *a ^ *b; } d == 0 }) {
                self.state = WpaState::Failed;
                return 0;
            }
            let total = 99;
            let Some(pkt) = tx_out.get_mut(..total) else { return 0; };
            for b in pkt.iter_mut() { *b = 0; }
            if let Some(h) = pkt.get_mut(0..9) {
                let vals = [0x02u8, 0x03, 0x00, 95, 0x02, 0x03, 0x0A, 0x00, 0x10];
                copy_bytes(h, &vals);
            }
            if let Some(s) = pkt.get_mut(9..17) { copy_bytes(s, &replay.to_be_bytes()); }
            let mic = compute_eapol_mic(&self.ptk.kck, pkt);
            if let Some(s) = pkt.get_mut(81..97) { copy_bytes(s, &mic); }
            self.state = WpaState::Established;
            return total;
        }
        0
    }
}
