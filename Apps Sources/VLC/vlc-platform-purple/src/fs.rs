// SPDX-License-Identifier: LGPL-2.1-or-later
//! PurpleOS POSIX VFS Stream Access for VLC.

use alloc::{format, string::String, vec::Vec};
use vlccore::stream::{StreamError, VlcStream};
use crate::syscall::*;

pub struct PurpleFileStream {
    fd: i64,
    pos: u64,
    total_size: Option<u64>,
}

impl PurpleFileStream {
    pub fn open(path: &str) -> Result<Self, StreamError> {
        let mut cpath = Vec::with_capacity(path.len() + 1);
        cpath.extend_from_slice(path.as_bytes());
        cpath.push(0);

        let fd = unsafe { syscall3(SYS_OPEN, cpath.as_ptr() as u64, O_RDONLY, 0) };
        if fd < 0 {
            return Err(StreamError::IoError(format!("open('{}') failed: {}", path, fd)));
        }

        let end = unsafe { syscall3(SYS_LSEEK, fd as u64, 0, SEEK_END) };
        let total_size = if end >= 0 {
            let _ = unsafe { syscall3(SYS_LSEEK, fd as u64, 0, SEEK_SET) };
            Some(end as u64)
        } else {
            None
        };

        Ok(Self {
            fd,
            pos: 0,
            total_size,
        })
    }
}

impl VlcStream for PurpleFileStream {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, StreamError> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = unsafe { syscall3(SYS_READ, self.fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64) };
        if n < 0 {
            return Err(StreamError::IoError(format!("read failed: {}", n)));
        }
        self.pos += n as u64;
        Ok(n as usize)
    }

    fn seek(&mut self, offset: u64) -> Result<u64, StreamError> {
        let res = unsafe { syscall3(SYS_LSEEK, self.fd as u64, offset, SEEK_SET) };
        if res < 0 {
            return Err(StreamError::SeekError);
        }
        self.pos = res as u64;
        Ok(self.pos)
    }

    fn tell(&self) -> u64 {
        self.pos
    }

    fn size(&self) -> Option<u64> {
        self.total_size
    }
}

impl Drop for PurpleFileStream {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                syscall1(SYS_CLOSE, self.fd as u64);
            }
        }
    }
}

pub fn list_audio_files(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cdir = Vec::with_capacity(dir.len() + 1);
    cdir.extend_from_slice(dir.as_bytes());
    cdir.push(0);

    let fd = unsafe { syscall3(SYS_OPEN, cdir.as_ptr() as u64, O_RDONLY, 0) };
    if fd < 0 {
        return out;
    }

    let mut buf = [0u8; 2048];
    loop {
        let n = unsafe { syscall3(SYS_GETDENTS64, fd as u64, buf.as_mut_ptr() as u64, buf.len() as u64) };
        if n <= 0 {
            break;
        }
        let slice = &buf[..(n as usize).min(buf.len())];
        let mut off = 0usize;
        while off + 19 <= slice.len() {
            let reclen = u16::from_le_bytes([slice[off + 16], slice[off + 17]]) as usize;
            if reclen < 19 || off + reclen > slice.len() {
                break;
            }
            let name_bytes = &slice[off + 19..off + reclen];
            let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(name_bytes.len());
            if let Ok(name) = core::str::from_utf8(&name_bytes[..end]) {
                let lower_ok = name.ends_with(".wav")
                    || name.ends_with(".WAV")
                    || name.ends_with(".mp3")
                    || name.ends_with(".MP3")
                    || name.ends_with(".au")
                    || name.ends_with(".AU")
                    || name.ends_with(".aiff")
                    || name.ends_with(".aif");
                if lower_ok {
                    let prefix = dir.trim_end_matches('/');
                    out.push(format!("{}/{}", prefix, name));
                }
            }
            off += reclen;
        }
    }

    unsafe {
        syscall1(SYS_CLOSE, fd as u64);
    }
    out
}
