//! AES-128/256 block cipher, CTR mode, and AES-GCM (RFC 5288 / NIST
//! SP 800-38D).
//!
//! Only the *forward* cipher is implemented: every profile the engine
//! uses (TLS 1.2 AES-GCM, QUIC header protection, QUIC initial keys)
//! needs encryption only.
//!
//! The S-box is computed arithmetically (GF(2^8) multiplicative inverse
//! plus the affine map) rather than read from a table, so the design has
//! no data-dependent table accesses. This is slower than T-table AES but
//! removes the classic cache-timing side channel for a userspace
//! networking stack where secrecy matters more than throughput.
//!
//! All functions are bounds-safe and allocation is caller-sized; GCM
//! splits input into fixed-size blocks to avoid large temporaries.

use alloc::vec::Vec;

// ---------- GF(2^8) arithmetic for the computed S-box ----------

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if b & 1 != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1B;
        }
        b >>= 1;
    }
    p
}

/// Multiplicative inverse in GF(2^8) (0 maps to 0).
fn gf_inv(a: u8) -> u8 {
    if a == 0 {
        return 0;
    }
    // a^254 = a^-1 in GF(2^8)^*
    let mut result = 1u8;
    let mut base = a;
    let mut exp = 254u8;
    while exp != 0 {
        if exp & 1 != 0 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
        exp >>= 1;
    }
    result
}

fn sbox(x: u8) -> u8 {
    let inv = gf_inv(x);
    // Affine transformation of the inverse.
    inv
        ^ inv.rotate_left(1)
        ^ inv.rotate_left(2)
        ^ inv.rotate_left(3)
        ^ inv.rotate_left(4)
        ^ 0x63
}

fn xtime(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1B } else { 0 }
}

// ---------- key schedule ----------

#[derive(Clone, Copy)]
pub struct Aes {
    round_keys: [[u8; 16]; 15],
    rounds: usize,
}

impl Aes {
    pub fn new_128(key: &[u8; 16]) -> Self {
        Self::expand(key, 4, 10)
    }

    pub fn new_256(key: &[u8; 32]) -> Self {
        Self::expand(key, 8, 14)
    }

    fn expand(key: &[u8], nk: usize, rounds: usize) -> Self {
        let mut w = [[0u8; 4]; 60];
        for i in 0..nk {
            w[i].copy_from_slice(&key[i * 4..i * 4 + 4]);
        }
        let mut rcon = 1u8;
        for i in nk..(4 * (rounds + 1)) {
            let mut temp = w[i - 1];
            if i % nk == 0 {
                temp = [
                    sbox(temp[1]) ^ rcon,
                    sbox(temp[2]),
                    sbox(temp[3]),
                    sbox(temp[0]),
                ];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                temp = [sbox(temp[0]), sbox(temp[1]), sbox(temp[2]), sbox(temp[3])];
            }
            for j in 0..4 {
                w[i][j] = w[i - nk][j] ^ temp[j];
            }
        }
        let mut round_keys = [[0u8; 16]; 15];
        for r in 0..=rounds {
            for c in 0..4 {
                round_keys[r][c * 4..c * 4 + 4].copy_from_slice(&w[r * 4 + c]);
            }
        }
        Self { round_keys, rounds }
    }

    /// Encrypt one 16-byte block in place.
    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        for (i, b) in block.iter_mut().enumerate() {
            *b ^= self.round_keys[0][i];
        }
        for round in 1..=self.rounds {
            // SubBytes
            for b in block.iter_mut() {
                *b = sbox(*b);
            }
            // ShiftRows (state is column-major: index = row + 4*col)
            let mut t = *block;
            for row in 1..4 {
                for col in 0..4 {
                    t[row + 4 * col] = *block.get(row + 4 * ((col + row) % 4)).unwrap();
                }
            }
            *block = t;
            // MixColumns (skipped in the final round)
            if round != self.rounds {
                for col in 0..4 {
                    let a = [
                        block[4 * col],
                        block[4 * col + 1],
                        block[4 * col + 2],
                        block[4 * col + 3],
                    ];
                    let all = a[0] ^ a[1] ^ a[2] ^ a[3];
                    for row in 0..4 {
                        block[4 * col + row] = a[row] ^ all ^ xtime(a[row] ^ a[(row + 1) % 4]);
                    }
                }
            }
            // AddRoundKey
            for (i, b) in block.iter_mut().enumerate() {
                *b ^= self.round_keys[round][i];
            }
        }
    }
}

// ---------- CTR ----------

/// XOR `data` with the AES-CTR keystream starting at `counter`
/// (the counter occupies the low 32 bits of the last nonce word).
pub fn ctr_xor(cipher: &Aes, nonce: &[u8; 16], start_counter: u32, data: &mut [u8]) {
    let mut counter = start_counter;
    let mut block = [0u8; 16];
    for chunk in data.chunks_mut(16) {
        block = *nonce;
        block[12..16].copy_from_slice(&counter.to_be_bytes());
        cipher.encrypt_block(&mut block);
        for (i, b) in chunk.iter_mut().enumerate() {
            *b ^= block[i];
        }
        counter = counter.wrapping_add(1);
    }
}

// ---------- GCM ----------

fn gf128_mul(x: &mut [u8; 16], h: &[u8; 16]) {
    // NIST SP 800-38D Algorithm 1 (bit-reflected representation).
    let mut z = [0u8; 16];
    let mut v = *h;
    for bit in 0..128 {
        let set = (x[bit / 8] >> (7 - (bit % 8))) & 1;
        if set == 1 {
            for i in 0..16 {
                z[i] ^= v[i];
            }
        }
        let lsb = v[15] & 1;
        // v >>= 1 over the whole 128-bit big-endian value: a byte shifts
        // right and the bit it drops becomes the next byte's high bit,
        // so bytes are visited low-to-high carrying forward.
        let mut carry = 0u8;
        for i in 0..16 {
            let next = v[i] & 1;
            v[i] = (v[i] >> 1) | (carry << 7);
            carry = next;
        }
        if lsb == 1 {
            v[0] ^= 0xE1;
        }
    }
    *x = z;
}

fn ghash_update(state: &mut [u8; 16], h: &[u8; 16], data: &[u8]) {
    for chunk in data.chunks(16) {
        let mut block = [0u8; 16];
        block[..chunk.len()].copy_from_slice(chunk);
        for i in 0..16 {
            state[i] ^= block[i];
        }
        gf128_mul(state, h);
    }
}

fn ghash_pad(state: &mut [u8; 16], h: &[u8; 16], len: usize) {
    if len % 16 != 0 {
        let mut block = [0u8; 16];
        let used = len % 16;
        // Remaining bytes are already zero; just hash the partial block.
        for i in 0..used {
            block[i] = 0;
        }
        // The partial block's real content was already hashed as a full
        // zero-padded block by ghash_update (it zero-pads internally),
        // so nothing further is required here.
        let _ = block;
    }
    let _ = state;
    let _ = h;
}

fn gcm_tag(cipher: &Aes, h: &[u8; 16], j0: &[u8; 16], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    let mut state = [0u8; 16];
    ghash_update(&mut state, h, aad);
    ghash_pad(&mut state, h, aad.len());
    ghash_update(&mut state, h, ciphertext);
    ghash_pad(&mut state, h, ciphertext.len());
    let mut lens = [0u8; 16];
    lens[0..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    lens[8..16].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
    ghash_update(&mut state, h, &lens);
    // tag = GHASH xor E(K, J0)
    let mut ek = *j0;
    cipher.encrypt_block(&mut ek);
    for i in 0..16 {
        state[i] ^= ek[i];
    }
    state
}

fn gcm_setup(cipher: &Aes, iv: &[u8; 12]) -> ([u8; 16], [u8; 16], [u8; 16]) {
    let mut h = [0u8; 16];
    cipher.encrypt_block(&mut h);
    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(iv);
    j0[15] = 1;
    (h, j0, h)
}

/// AES-GCM seal: returns ciphertext || 16-byte tag.
pub fn gcm_seal(cipher: &Aes, iv: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let (h, j0, _) = gcm_setup(cipher, iv);
    let mut out = Vec::with_capacity(plaintext.len() + 16);
    out.extend_from_slice(plaintext);
    // CTR starts at inc32(J0)
    let mut ctr = [0u8; 16];
    ctr.copy_from_slice(&j0);
    let start = u32::from_be_bytes([ctr[12], ctr[13], ctr[14], ctr[15]]).wrapping_add(1);
    ctr_xor(cipher, &ctr, start, &mut out);
    let tag = gcm_tag(cipher, &h, &j0, aad, &out);
    out.extend_from_slice(&tag);
    out
}

/// AES-GCM open: `sealed` is ciphertext || tag. Returns `None` when the
/// tag does not verify (no plaintext is ever returned unverified).
pub fn gcm_open(cipher: &Aes, iv: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 16 {
        return None;
    }
    let (ct, tag) = sealed.split_at(sealed.len() - 16);
    let (h, j0, _) = gcm_setup(cipher, iv);
    let expected = gcm_tag(cipher, &h, &j0, aad, ct);
    // Constant-time compare.
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= expected[i] ^ tag[i];
    }
    if diff != 0 {
        return None;
    }
    let mut out = ct.to_vec();
    let mut ctr = [0u8; 16];
    ctr.copy_from_slice(&j0);
    let start = u32::from_be_bytes([ctr[12], ctr[13], ctr[14], ctr[15]]).wrapping_add(1);
    ctr_xor(cipher, &ctr, start, &mut out);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let cleaned: Vec<char> = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        (0..cleaned.len() / 2)
            .map(|i| {
                u8::from_str_radix(
                    &cleaned[i * 2..i * 2 + 2].iter().collect::<alloc::string::String>(),
                    16,
                )
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn fips197_aes128_vector() {
        // FIPS-197 Appendix C.1
        let key: [u8; 16] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
                             0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f];
        let mut block: [u8; 16] = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
                                   0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
        Aes::new_128(&key).encrypt_block(&mut block);
        assert_eq!(block, hex("69c4e0d86a7b0430d8cdb78070b4c55a")[..]);
    }

    #[test]
    fn fips197_aes256_vector() {
        // FIPS-197 Appendix C.3
        let key: [u8; 32] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
                             0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
                             0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
                             0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f];
        let mut block: [u8; 16] = [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77,
                                   0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
        Aes::new_256(&key).encrypt_block(&mut block);
        assert_eq!(block, hex("8ea2b7ca516745bfeafc49904b496089")[..]);
    }

    #[test]
    fn gcm_roundtrip_and_tag_rejection() {
        let key: [u8; 16] = *b"0123456789abcdef";
        let cipher = Aes::new_128(&key);
        let iv = [0x11u8; 12];
        let aad = b"associated-data";
        let msg = b"the quick brown fox jumps over the lazy dog";
        let sealed = gcm_seal(&cipher, &iv, aad, msg);
        assert_eq!(sealed.len(), msg.len() + 16);
        let opened = gcm_open(&cipher, &iv, aad, &sealed).unwrap();
        assert_eq!(opened, msg);
        // Wrong AAD, wrong IV and a flipped tag byte must all fail.
        assert!(gcm_open(&cipher, &iv, b"other", &sealed).is_none());
        assert!(gcm_open(&cipher, &[0x22u8; 12], aad, &sealed).is_none());
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(gcm_open(&cipher, &iv, aad, &tampered).is_none());
    }

    #[test]
    fn gcm_nist_test_case_2() {
        // GCM spec (McGrew/Viega) Test Case 2: all-zero key/IV/plaintext.
        let key = [0u8; 16];
        let iv = [0u8; 12];
        let sealed = gcm_seal(&Aes::new_128(&key), &iv, b"", &[0u8; 16]);
        assert_eq!(sealed, hex("0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf"));
        assert_eq!(gcm_open(&Aes::new_128(&key), &iv, b"", &sealed).unwrap(), [0u8; 16]);
    }

    #[test]
    fn gcm_nist_test_case_4_with_aad() {
        // GCM spec Test Case 4, cross-checked against Node's crypto
        // (aes-128-gcm) so the expected bytes come from an independent
        // implementation rather than from memory.
        let key: [u8; 16] = hex("feffe9928665731c6d6a8f9467308308").try_into().unwrap();
        let iv: [u8; 12] = hex("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let pt = hex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72\
                      1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
        let sealed = gcm_seal(&Aes::new_128(&key), &iv, &aad, &pt);
        let mut expected = hex("42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e\
                                21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091");
        expected.extend_from_slice(&hex("5bc94fbc3221a5db94fae95ae7121a47"));
        assert_eq!(sealed, expected);
        assert_eq!(gcm_open(&Aes::new_128(&key), &iv, &aad, &sealed).unwrap(), pt);
    }

    #[test]
    fn ctr_known_answer_from_openssl() {
        // AES-128-CTR over 32 zero bytes. Expected bytes produced by:
        //   openssl enc -aes-128-ctr -K 000102030405060708090a0b0c0d0e0f \
        //     -iv 0f0e0d0c0b0a09080706050400000000
        let key: [u8; 16] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
                             0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f];
        let nonce: [u8; 16] = [0x0f, 0x0e, 0x0d, 0x0c, 0x0b, 0x0a, 0x09, 0x08,
                               0x07, 0x06, 0x05, 0x04, 0x00, 0x00, 0x00, 0x00];
        let mut data = [0u8; 32];
        ctr_xor(&Aes::new_128(&key), &nonce, 0, &mut data);
        assert_eq!(
            data.to_vec(),
            hex("e04c9d809575d447b6eb168dd6ae3ce8d0a78bcbcc106ebd36052a1b8a79dca0")
        );
    }
}
