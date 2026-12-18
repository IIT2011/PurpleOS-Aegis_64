//! Signed firmware loader (ABI v3, `CAP_FIRMWARE`).
//!
//! Firmware blobs live under `/System/Firmware/<name>` on the system
//! volume as `payload || 512 ASCII hex signature` (same RSA-2048
//! Creator scheme as APDRV modules). The kernel verifies the signature
//! before returning a heap copy to the module. Fail-closed: missing,
//! oversized, malformed, or unsigned blobs are rejected.

use alloc::alloc::{alloc, dealloc, Layout};
use core::ptr;

use crate::sync::Spinlock;

const MAX_FIRMWARE_SIZE: usize = 4 * 1024 * 1024;
const SIGNATURE_HEX: usize = crate::security::aegis_detect::APDRV_SIGNATURE_HEX_SIZE;

/// Outstanding firmware buffers handed to drivers. A fixed table (no
/// allocation on the release path) is enough for the firmware ABI; a
/// buffer is only freed when its exact pointer *and* length match.
const MAX_FW_ALLOCS: usize = 64;

#[derive(Copy, Clone)]
struct FwAlloc {
    ptr: usize,
    len: usize,
}

impl FwAlloc {
    const EMPTY: Self = Self { ptr: 0, len: 0 };
}

static FW_ALLOCS: Spinlock<[FwAlloc; MAX_FW_ALLOCS]> = Spinlock::new([FwAlloc::EMPTY; MAX_FW_ALLOCS]);

pub const FW_OK: i32 = 0;
pub const FW_ERR_INVALID: i32 = -22;
pub const FW_ERR_NOTFOUND: i32 = -2;
pub const FW_ERR_NOMEM: i32 = -12;
pub const FW_ERR_VERIFY: i32 = -74; // EBADMSG

fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    let mut last_slash = false;
    for (i, b) in name.bytes().enumerate() {
        let ok = b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-' || b == b'/';
        if !ok {
            return false;
        }
        if b == b'/' {
            if i == 0 || last_slash {
                return false;
            }
            last_slash = true;
        } else {
            last_slash = false;
        }
    }
    !name.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

/// `request_firmware(name_ptr, name_len, out_ptr, out_len) -> i32`.
pub extern "C" fn driver_request_firmware(
    name_ptr: *const u8,
    name_len: usize,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) -> i32 {
    if name_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
        return FW_ERR_INVALID;
    }
    if name_len == 0 || name_len > 64 {
        return FW_ERR_INVALID;
    }
    let name_bytes = unsafe { core::slice::from_raw_parts(name_ptr, name_len) };
    let Ok(name) = core::str::from_utf8(name_bytes) else {
        return FW_ERR_INVALID;
    };
    if !valid_name(name) {
        return FW_ERR_INVALID;
    }
    let path = alloc::format!("System/Firmware/{}", name);
    let Ok(size) = crate::fs::vfs::file_size(&path) else {
        return FW_ERR_NOTFOUND;
    };
    if size <= SIGNATURE_HEX || size > MAX_FIRMWARE_SIZE + SIGNATURE_HEX {
        return FW_ERR_INVALID;
    }
    let mut blob = alloc::vec![0u8; size];
    match crate::fs::vfs::read(&path, &mut blob) {
        Ok(n) if n == size => {}
        _ => return FW_ERR_NOTFOUND,
    }
    if !crate::security::aegis_detect::verify_firmware_blob(&blob) {
        return FW_ERR_VERIFY;
    }
    let payload_len = size - SIGNATURE_HEX;
    let Ok(layout) = Layout::from_size_align(payload_len, 8) else {
        return FW_ERR_INVALID;
    };
    let copy = unsafe { alloc(layout) };
    if copy.is_null() {
        return FW_ERR_NOMEM;
    }
    // Record the allocation before handing the pointer out so release
    // can validate pointer and length. A full table fails closed.
    {
        let mut table = FW_ALLOCS.lock();
        match table.iter_mut().find(|entry| entry.ptr == 0) {
            Some(entry) => {
                entry.ptr = copy as usize;
                entry.len = payload_len;
            }
            None => {
                drop(table);
                unsafe { dealloc(copy, layout) };
                return FW_ERR_NOMEM;
            }
        }
    }
    unsafe {
        ptr::copy_nonoverlapping(blob.as_ptr(), copy, payload_len);
        out_ptr.write(copy as *const u8);
        out_len.write(payload_len);
    }
    FW_OK
}

/// `release_firmware(ptr, len)`: free a buffer returned by
/// `request_firmware`. Only an exact (pointer, length) pair recorded at
/// request time is freed; unknown or mismatched releases are ignored,
/// so a double release or forged length cannot corrupt the heap.
pub extern "C" fn driver_release_firmware(ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let mut found = false;
    {
        let mut table = FW_ALLOCS.lock();
        for entry in table.iter_mut() {
            if entry.ptr == ptr as usize {
                if entry.len == len {
                    entry.ptr = 0;
                    entry.len = 0;
                    found = true;
                }
                // Mismatched length: keep the record so a correct
                // release can still succeed later.
                break;
            }
        }
    }
    if found {
        if let Ok(layout) = Layout::from_size_align(len, 8) {
            unsafe { dealloc(ptr as *mut u8, layout) };
        }
    }
}
