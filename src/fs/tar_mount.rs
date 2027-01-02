//! Read-only in-memory `.tar.gz` VFS mount for `/lo` (LibreOffice resources).

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use crate::sync::Spinlock;

struct TarMount {
    tar_data: Vec<u8>,
    files: BTreeMap<String, (usize, usize)>,
    rw_files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    dir_entries: BTreeMap<String, Vec<(String, usize, bool)>>,
}

static LO_MOUNT: Spinlock<Option<TarMount>> = Spinlock::new(None);

pub fn is_mounted() -> bool {
    LO_MOUNT.lock().is_some()
}

pub fn strip_lo_prefix(path: &str) -> Option<&str> {
    let p = path.trim_end_matches('/');
    if p == "/lo" {
        Some("")
    } else if let Some(rest) = p.strip_prefix("/lo/") {
        Some(rest)
    } else {
        None
    }
}

fn gunzip(gz: &[u8]) -> Result<Vec<u8>, &'static str> {
    if gz.len() < 18 || gz[0] != 0x1f || gz[1] != 0x8b || gz[2] != 8 {
        return Err("invalid gzip header");
    }
    let flg = gz[3];
    let mut pos = 10usize;
    if flg & 0x04 != 0 {
        if pos + 2 > gz.len() {
            return Err("truncated gzip FEXTRA");
        }
        let xlen = u16::from_le_bytes([gz[pos], gz[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    if flg & 0x08 != 0 {
        while pos < gz.len() && gz[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if flg & 0x10 != 0 {
        while pos < gz.len() && gz[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    if flg & 0x02 != 0 {
        pos += 2;
    }
    if pos + 8 > gz.len() {
        return Err("truncated gzip stream");
    }
    let deflate_slice = &gz[pos..gz.len() - 8];
    miniz_oxide::inflate::decompress_to_vec(deflate_slice).map_err(|_| "gzip inflate failed")
}

fn parse_octal(field: &[u8]) -> usize {
    let mut val = 0usize;
    for &b in field {
        if b == 0 || b == b' ' {
            if val > 0 {
                break;
            }
            continue;
        }
        if (b'0'..=b'7').contains(&b) {
            val = val.saturating_mul(8).saturating_add((b - b'0') as usize);
        }
    }
    val
}

fn cstr(field: &[u8]) -> &str {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    core::str::from_utf8(&field[..end]).unwrap_or("")
}

fn normalize_tar_path(raw: &str) -> String {
    let mut s = raw.trim_start_matches("./").trim_start_matches('/');
    s = s.trim_end_matches('/');
    if s == "." {
        String::new()
    } else {
        s.to_string()
    }
}

pub fn mount_lo_targz(gz: &[u8]) -> Result<(), &'static str> {
    if is_mounted() {
        return Ok(());
    }
    let tar_data = gunzip(gz)?;
    let mut files = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    let mut dir_entries: BTreeMap<String, Vec<(String, usize, bool)>> = BTreeMap::new();
    dirs.insert(String::new());

    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    while pos + 512 <= tar_data.len() {
        let hdr = &tar_data[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let size = parse_octal(&hdr[124..136]);
        let typeflag = hdr[156];
        pos += 512;
        let data_start = pos;
        let blocks = size.div_ceil(512);
        let next_pos = pos.saturating_add(blocks * 512);
        if next_pos > tar_data.len() {
            break;
        }
        pos = next_pos;

        if typeflag == b'L' {
            let name_bytes = &tar_data[data_start..data_start + size];
            long_name = Some(cstr(name_bytes).to_string());
            continue;
        }

        let rel = if let Some(ln) = long_name.take() {
            normalize_tar_path(&ln)
        } else {
            let name = cstr(&hdr[0..100]);
            let prefix = cstr(&hdr[345..500]);
            if prefix.is_empty() {
                normalize_tar_path(name)
            } else {
                let mut full = String::with_capacity(prefix.len() + 1 + name.len());
                full.push_str(prefix);
                full.push('/');
                full.push_str(name);
                normalize_tar_path(&full)
            }
        };

        if rel.is_empty() {
            continue;
        }

        // Ensure parent directories exist
        let mut cur = rel.as_str();
        while let Some(slash) = cur.rfind('/') {
            let parent = &cur[..slash];
            dirs.insert(parent.to_string());
            cur = parent;
        }

        if typeflag == b'5' {
            dirs.insert(rel.clone());
        } else if typeflag == 0 || typeflag == b'0' {
            files.insert(rel.clone(), (data_start, size));
        }

        let (parent, leaf) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel.as_str()),
        };
        let is_dir = typeflag == b'5';
        let entry_size = if is_dir { 0 } else { size };
        dir_entries
            .entry(parent.to_string())
            .or_default()
            .push((leaf.to_string(), entry_size, is_dir));
    }

    let mut guard = LO_MOUNT.lock();
    if guard.is_none() {
        *guard = Some(TarMount {
            tar_data,
            files,
            rw_files: BTreeMap::new(),
            dirs,
            dir_entries,
        });
    }
    Ok(())
}

pub fn is_directory(rel: &str) -> bool {
    let guard = LO_MOUNT.lock();
    guard
        .as_ref()
        .map_or(false, |m| rel.is_empty() || m.dirs.contains(rel))
}

pub fn file_size(rel: &str) -> Result<usize, &'static str> {
    let guard = LO_MOUNT.lock();
    let m = guard.as_ref().ok_or("not mounted")?;
    if let Some(v) = m.rw_files.get(rel) {
        Ok(v.len())
    } else if let Some(&(_, sz)) = m.files.get(rel) {
        Ok(sz)
    } else if rel == "program/soffice.bin" {
        Ok(0)
    } else {
        Err("File not found")
    }
}

pub fn read_at(rel: &str, offset: usize, buf: &mut [u8]) -> Result<usize, &'static str> {
    let guard = LO_MOUNT.lock();
    let m = guard.as_ref().ok_or("not mounted")?;
    if let Some(v) = m.rw_files.get(rel) {
        if offset >= v.len() {
            return Ok(0);
        }
        let avail = (v.len() - offset).min(buf.len());
        buf[..avail].copy_from_slice(&v[offset..offset + avail]);
        return Ok(avail);
    }
    let &(start, size) = m.files.get(rel).ok_or("File not found")?;
    if offset >= size {
        return Ok(0);
    }
    let avail = (size - offset).min(buf.len());
    buf[..avail].copy_from_slice(&m.tar_data[start + offset..start + offset + avail]);
    Ok(avail)
}

fn ensure_parent_dirs(m: &mut TarMount, rel: &str) {
    let mut cur = rel;
    while let Some(slash) = cur.rfind('/') {
        let parent = &cur[..slash];
        if m.dirs.insert(parent.to_string()) {
            let (gp, leaf) = match parent.rfind('/') {
                Some(i) => (&parent[..i], &parent[i + 1..]),
                None => ("", parent),
            };
            m.dir_entries
                .entry(gp.to_string())
                .or_default()
                .push((leaf.to_string(), 0, true));
        }
        cur = parent;
    }
}

pub fn mkdir(rel: &str) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    if rel.is_empty() || m.dirs.contains(rel) {
        return Ok(());
    }
    ensure_parent_dirs(m, rel);
    if m.dirs.insert(rel.to_string()) {
        let (parent, leaf) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel),
        };
        m.dir_entries
            .entry(parent.to_string())
            .or_default()
            .push((leaf.to_string(), 0, true));
    }
    Ok(())
}

pub fn write(rel: &str, data: &[u8]) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    ensure_parent_dirs(m, rel);
    let is_new = !m.rw_files.contains_key(rel) && !m.files.contains_key(rel);
    m.rw_files.insert(rel.to_string(), data.to_vec());
    if is_new {
        let (parent, leaf) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel),
        };
        m.dir_entries
            .entry(parent.to_string())
            .or_default()
            .push((leaf.to_string(), data.len(), false));
    }
    Ok(())
}

pub fn write_at(rel: &str, offset: usize, data: &[u8]) -> Result<usize, &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    ensure_parent_dirs(m, rel);
    if !m.rw_files.contains_key(rel) {
        let init = if let Some(&(start, size)) = m.files.get(rel) {
            m.tar_data[start..start + size].to_vec()
        } else {
            Vec::new()
        };
        let is_new = !m.files.contains_key(rel);
        m.rw_files.insert(rel.to_string(), init);
        if is_new {
            let (parent, leaf) = match rel.rfind('/') {
                Some(i) => (&rel[..i], &rel[i + 1..]),
                None => ("", rel),
            };
            m.dir_entries
                .entry(parent.to_string())
                .or_default()
                .push((leaf.to_string(), 0, false));
        }
    }
    let vec = m.rw_files.get_mut(rel).unwrap();
    let end = offset.saturating_add(data.len());
    if vec.len() < end {
        vec.resize(end, 0);
    }
    vec[offset..end].copy_from_slice(data);
    Ok(data.len())
}

pub fn list_directory<F: FnMut(&str, usize, bool)>(rel: &str, cb: &mut F) {
    let guard = LO_MOUNT.lock();
    if let Some(m) = guard.as_ref() {
        if let Some(entries) = m.dir_entries.get(rel) {
            for (name, sz, is_dir) in entries {
                cb(name, *sz, *is_dir);
            }
        }
    }
}

fn remove_dir_entry(m: &mut TarMount, rel: &str) {
    let (parent, leaf) = match rel.rfind('/') {
        Some(i) => (&rel[..i], &rel[i + 1..]),
        None => ("", rel),
    };
    if let Some(entries) = m.dir_entries.get_mut(parent) {
        entries.retain(|(name, _, _)| name != leaf);
    }
}

pub fn delete(rel: &str) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    let removed_rw = m.rw_files.remove(rel).is_some();
    let removed_ro = m.files.remove(rel).is_some();
    if !removed_rw && !removed_ro {
        return Err("File not found");
    }
    remove_dir_entry(m, rel);
    Ok(())
}

pub fn rmdir(rel: &str) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    if !m.dirs.remove(rel) {
        return Err("Directory not found");
    }
    m.dir_entries.remove(rel);
    remove_dir_entry(m, rel);
    Ok(())
}

pub fn truncate(rel: &str, new_len: usize) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    if !m.rw_files.contains_key(rel) {
        let init = if let Some(&(start, size)) = m.files.get(rel) {
            m.tar_data[start..start + size].to_vec()
        } else {
            return Err("File not found");
        };
        m.rw_files.insert(rel.to_string(), init);
    }
    let vec = m.rw_files.get_mut(rel).unwrap();
    vec.resize(new_len, 0);
    Ok(())
}

pub fn rename_node(src: &str, dst: &str) -> Result<(), &'static str> {
    let mut guard = LO_MOUNT.lock();
    let m = guard.as_mut().ok_or("not mounted")?;
    if src == dst {
        return Ok(());
    }
    let data = if let Some(v) = m.rw_files.remove(src) {
        m.files.remove(src);
        v
    } else if let Some(&(start, size)) = m.files.get(src) {
        m.files.remove(src);
        m.tar_data[start..start + size].to_vec()
    } else {
        return Err("File not found");
    };
    remove_dir_entry(m, src);
    ensure_parent_dirs(m, dst);
    let is_new = !m.rw_files.contains_key(dst) && !m.files.contains_key(dst);
    let len = data.len();
    m.rw_files.insert(dst.to_string(), data);
    m.files.remove(dst);
    if is_new {
        let (parent, leaf) = match dst.rfind('/') {
            Some(i) => (&dst[..i], &dst[i + 1..]),
            None => ("", dst),
        };
        m.dir_entries
            .entry(parent.to_string())
            .or_default()
            .push((leaf.to_string(), len, false));
    }
    Ok(())
}
