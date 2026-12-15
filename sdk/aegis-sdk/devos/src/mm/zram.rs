//! In-RAM Compressed Swap / Page Store (`zram`-style)
//!
//! Compresses 4 KiB pages using fast byte-run RLE/LZ coding in RAM before
//! touching disk, tracking live compression ratio and slot usage.

use crate::sync::Spinlock;
use alloc::vec::Vec;

pub const ZRAM_PAGE_SIZE: usize = 4096;
pub const MAX_ZRAM_SLOTS: usize = 128;
pub const MAX_COMPRESSED_BYTES: usize = 4160; // worst-case RLE bound

#[derive(Clone)]
struct ZramSlot {
    in_use: bool,
    tag: u64,
    comp_len: u16,
    data: [u8; MAX_COMPRESSED_BYTES],
}

impl ZramSlot {
    const EMPTY: Self = Self {
        in_use: false,
        tag: 0,
        comp_len: 0,
        data: [0; MAX_COMPRESSED_BYTES],
    };
}

struct ZramPool {
    slots: Vec<ZramSlot>,
    stored_pages: usize,
    total_orig_bytes: u64,
    total_comp_bytes: u64,
}

impl ZramPool {
    const fn new() -> Self {
        Self {
            slots: Vec::new(),
            stored_pages: 0,
            total_orig_bytes: 0,
            total_comp_bytes: 0,
        }
    }

    fn ensure_init(&mut self) {
        if self.slots.is_empty() {
            let _ = self.slots.try_reserve_exact(MAX_ZRAM_SLOTS);
            for _ in 0..MAX_ZRAM_SLOTS {
                self.slots.push(ZramSlot::EMPTY);
            }
        }
    }
}

static ZRAM: Spinlock<ZramPool> = Spinlock::new(ZramPool::new());

/// Fast PackBits-style RLE compressor for 4 KiB pages.
/// Encoding:
///   - `0x80 | (run_len - 1)` followed by 1 byte (run of 2..=129 identical bytes)
///   - `(lit_len - 1)` followed by `lit_len` bytes (1..=128 literal bytes)
pub fn compress_page(src: &[u8; ZRAM_PAGE_SIZE], dst: &mut [u8; MAX_COMPRESSED_BYTES]) -> usize {
    let mut i = 0usize;
    let mut out = 0usize;
    while i < ZRAM_PAGE_SIZE {
        let mut run = 1usize;
        while i + run < ZRAM_PAGE_SIZE && run < 129 && src[i + run] == src[i] {
            run += 1;
        }
        if run >= 2 {
            if out + 2 > dst.len() {
                break;
            }
            dst[out] = 0x80 | ((run - 2) as u8);
            dst[out + 1] = src[i];
            out += 2;
            i += run;
        } else {
            let lit_start = i;
            let mut lit = 0usize;
            while i + lit < ZRAM_PAGE_SIZE && lit < 128 {
                if i + lit + 1 < ZRAM_PAGE_SIZE && src[i + lit] == src[i + lit + 1] {
                    break;
                }
                lit += 1;
            }
            if lit == 0 {
                lit = 1;
            }
            if out + 1 + lit > dst.len() {
                break;
            }
            dst[out] = (lit - 1) as u8;
            dst[out + 1..out + 1 + lit].copy_from_slice(&src[lit_start..lit_start + lit]);
            out += 1 + lit;
            i += lit;
        }
    }
    out
}

pub fn decompress_page(src: &[u8], dst: &mut [u8; ZRAM_PAGE_SIZE]) -> Result<(), &'static str> {
    let mut i = 0usize;
    let mut out = 0usize;
    while i < src.len() && out < ZRAM_PAGE_SIZE {
        let hdr = src[i];
        i += 1;
        if (hdr & 0x80) != 0 {
            let run = usize::from(hdr & 0x7F) + 2;
            if i >= src.len() || out + run > ZRAM_PAGE_SIZE {
                return Err("Corrupt zram RLE stream");
            }
            let val = src[i];
            i += 1;
            dst[out..out + run].fill(val);
            out += run;
        } else {
            let lit = usize::from(hdr) + 1;
            if i + lit > src.len() || out + lit > ZRAM_PAGE_SIZE {
                return Err("Corrupt zram literal stream");
            }
            dst[out..out + lit].copy_from_slice(&src[i..i + lit]);
            i += lit;
            out += lit;
        }
    }
    if out != ZRAM_PAGE_SIZE {
        return Err("Incomplete zram page");
    }
    Ok(())
}

pub fn store_page(tag: u64, page: &[u8; ZRAM_PAGE_SIZE]) -> Result<usize, &'static str> {
    let mut tmp = [0u8; MAX_COMPRESSED_BYTES];
    let comp_len = compress_page(page, &mut tmp);
    let mut pool = ZRAM.lock();
    pool.ensure_init();
    let idx = pool
        .slots
        .iter()
        .position(|s| s.in_use && s.tag == tag)
        .or_else(|| pool.slots.iter().position(|s| !s.in_use))
        .ok_or("zram pool full")?;
    if !pool.slots[idx].in_use {
        pool.stored_pages += 1;
    } else {
        pool.total_orig_bytes = pool.total_orig_bytes.saturating_sub(ZRAM_PAGE_SIZE as u64);
        pool.total_comp_bytes = pool
            .total_comp_bytes
            .saturating_sub(u64::from(pool.slots[idx].comp_len));
    }
    pool.slots[idx].in_use = true;
    pool.slots[idx].tag = tag;
    pool.slots[idx].comp_len = comp_len as u16;
    pool.slots[idx].data[..comp_len].copy_from_slice(&tmp[..comp_len]);
    pool.total_orig_bytes = pool.total_orig_bytes.saturating_add(ZRAM_PAGE_SIZE as u64);
    pool.total_comp_bytes = pool.total_comp_bytes.saturating_add(comp_len as u64);
    Ok(comp_len)
}

pub fn load_page(tag: u64, out: &mut [u8; ZRAM_PAGE_SIZE]) -> Result<(), &'static str> {
    let pool = ZRAM.lock();
    let slot = pool
        .slots
        .iter()
        .find(|s| s.in_use && s.tag == tag)
        .ok_or("zram page not found")?;
    decompress_page(&slot.data[..slot.comp_len as usize], out)
}

pub fn stats() -> (usize, usize, u64, u64) {
    let pool = ZRAM.lock();
    (
        pool.stored_pages,
        MAX_ZRAM_SLOTS,
        pool.total_orig_bytes,
        pool.total_comp_bytes,
    )
}
