//! Bounded, defensive extraction of uncompressed POSIX TAR archives.

use alloc::vec::Vec;

const BLOCK: usize = 512;
const MAX_ARCHIVE_BYTES: usize = 64 * 1024;
const MAX_FILE_BYTES: usize = 48 * 1024;

fn octal(bytes: &[u8]) -> Result<usize, &'static str> {
    let mut value = 0usize;
    let mut digits = 0;
    for byte in bytes.iter().copied() {
        if byte == 0 || byte == b' ' {
            continue;
        }
        if !(b'0'..=b'7').contains(&byte) {
            return Err("Unsupported TAR numeric field");
        }
        value = value
            .checked_mul(8)
            .and_then(|v| v.checked_add((byte - b'0') as usize))
            .ok_or("TAR size overflow")?;
        digits += 1;
    }
    if digits == 0 {
        Ok(0)
    } else {
        Ok(value)
    }
}

fn field(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    &bytes[..end]
}

fn safe_relative(path: &[u8]) -> bool {
    !path.is_empty()
        && path.len() <= 55
        && path[0] != b'/'
        && path
            .iter()
            .all(|byte| (0x20..=0x7e).contains(byte) && *byte != b'\\')
        && path
            .split(|byte| *byte == b'/')
            .all(|part| !part.is_empty() && part != b"." && part != b"..")
}

fn ensure_directories(path: &str) -> Result<(), &'static str> {
    let account = crate::kernel::accounts::local();
    let mut current = alloc::string::String::new();
    current
        .try_reserve_exact(path.len())
        .map_err(|_| "Out of memory")?;
    if path.starts_with('/') {
        current.push('/');
    }
    for component in path.trim_end_matches('/').split('/') {
        if component.is_empty() {
            continue;
        }
        if !current.is_empty() && !current.ends_with('/') {
            current.push('/');
        }
        current.push_str(component);
        if !crate::fs::vfs::is_directory(&current) {
            crate::fs::vfs::mkdir_owned(&current, account.uid, account.gid)?;
        }
    }
    Ok(())
}

/// Extract regular files and directories into an existing user-writable folder.
pub fn extract_tar(source: &str, destination: &str) -> Result<usize, &'static str> {
    if !super::posix::normal_home_child(destination)
        || crate::fs::vfs::is_storage_path(destination)
        || !crate::kernel::storage::is_read_write()
        || !crate::fs::vfs::is_directory(destination)
    {
        return Err("Choose an existing writable folder in your home");
    }
    if !super::posix::normal_home_child(source)
        || !crate::kernel::storage::is_read_write()
        || crate::fs::vfs::is_directory(source)
    {
        return Err("Archive source must be a file in your home folder");
    }
    // Bound the file before reading: a fixed-size read would silently
    // truncate a larger archive and extract a partial tree.
    let size = crate::fs::vfs::file_size(source)?;
    if size == 0 || size > MAX_ARCHIVE_BYTES {
        return Err("Archive exceeds the TAR extraction limit");
    }
    let mut archive = Vec::new();
    archive
        .try_reserve_exact(size)
        .map_err(|_| "Out of memory")?;
    archive.resize(size, 0);
    let length = crate::fs::vfs::read(source, &mut archive)?;
    if length != size {
        return Err("Incomplete archive read");
    }
    if length < BLOCK {
        return Err("Archive is not a TAR file");
    }

    let mut offset = 0usize;
    let mut extracted = 0usize;
    let mut saw_end_marker = false;
    while offset
        .checked_add(BLOCK)
        .is_some_and(|end| end <= archive.len())
    {
        let header = &archive[offset..offset + BLOCK];
        if header.iter().all(|byte| *byte == 0) {
            saw_end_marker = true;
            break;
        }
        let expected = octal(&header[148..156])?;
        let checksum: usize = header
            .iter()
            .enumerate()
            .map(|(i, byte)| {
                if (148..156).contains(&i) {
                    b' ' as usize
                } else {
                    *byte as usize
                }
            })
            .sum();
        if expected != checksum {
            return Err("TAR header checksum failed");
        }

        let name = field(&header[..100]);
        let prefix = field(&header[345..500]);
        let mut relative = [0u8; 256];
        let mut relative_len = 0;
        if !prefix.is_empty() {
            relative[..prefix.len()].copy_from_slice(prefix);
            relative_len += prefix.len();
            relative[relative_len] = b'/';
            relative_len += 1;
        }
        if relative_len + name.len() > relative.len() {
            return Err("TAR path is too long");
        }
        relative[relative_len..relative_len + name.len()].copy_from_slice(name);
        relative_len += name.len();
        if relative_len > 0 && relative[relative_len - 1] == b'/' {
            relative_len -= 1;
        }
        let path_bytes = &relative[..relative_len];
        if !safe_relative(path_bytes) {
            return Err("TAR contains an unsafe path");
        }
        let relative = core::str::from_utf8(path_bytes).map_err(|_| "TAR paths must be ASCII")?;
        let full = alloc::format!("{}/{}", destination.trim_end_matches('/'), relative);
        if full.len() > 55 {
            return Err("Extracted path exceeds filesystem limit");
        }

        let size = octal(&header[124..136])?;
        let kind = header[156];
        match kind {
            b'5' => {
                if size != 0 {
                    return Err("TAR directory entry has data");
                }
                ensure_directories(&full)?;
            }
            0 | b'0' => {
                if size > MAX_FILE_BYTES {
                    return Err("TAR file exceeds filesystem limit");
                }
                let data_start = offset + BLOCK;
                let data_end = data_start.checked_add(size).ok_or("TAR size overflow")?;
                if data_end > archive.len() {
                    return Err("TAR file data is truncated");
                }
                if let Some((parent, _)) = full.rsplit_once('/') {
                    ensure_directories(parent)?;
                }
                if size == 0 {
                    crate::fs::vfs::touch(&full)?;
                } else {
                    crate::fs::vfs::write(&full, &archive[data_start..data_end])?;
                }
                extracted += 1;
            }
            _ => return Err("TAR links and special entries are not supported"),
        }
        let padded = size.checked_add(BLOCK - 1).ok_or("TAR size overflow")? / BLOCK * BLOCK;
        offset = offset
            .checked_add(BLOCK + padded)
            .ok_or("TAR size overflow")?;
    }
    if extracted == 0 {
        return Err("Archive contains no regular files");
    }
    if !saw_end_marker {
        return Err("TAR archive is truncated (missing end-of-archive marker)");
    }
    Ok(extracted)
}
