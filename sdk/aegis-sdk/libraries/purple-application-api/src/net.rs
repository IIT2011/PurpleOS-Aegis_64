//! POSIX socket bindings for native (Ring 3) Purple OS applications.
//!
//! The Aegis64 kernel exposes BSD sockets as POSIX syscalls
//! (`socket`/`bind`/`connect`/`listen`/`accept`/`sendto`/`recvfrom`/
//! `getsockname`/`getpeername`/`shutdown`/`setsockopt`/`close`), IPv4 and
//! IPv6, with dual-stack AF_INET6 sockets accepting IPv4 destinations as
//! v4-mapped addresses. This module wraps them with typed sockaddr
//! conversion; it adds no kernel interface of its own.
//!
//! Access is governed by the kernel: a granted NETWORK capability is
//! required for a task to reach the network, and Voidgate still
//! policy-checks every packet. On host targets the wrappers return
//! [`AbiError::UnsupportedHost`] rather than fabricating results.

use crate::{checked, raw_syscall6, AbiError};

pub mod sys {
    pub const READ: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const CLOSE: u64 = 3;
    pub const SOCKET: u64 = 41;
    pub const CONNECT: u64 = 42;
    pub const ACCEPT: u64 = 43;
    pub const SENDTO: u64 = 44;
    pub const RECVFROM: u64 = 45;
    pub const SHUTDOWN: u64 = 48;
    pub const BIND: u64 = 49;
    pub const LISTEN: u64 = 50;
    pub const GETSOCKNAME: u64 = 51;
    pub const GETPEERNAME: u64 = 52;
    pub const SETSOCKOPT: u64 = 54;
    pub const FCNTL: u64 = 72;
}

pub const AF_INET: u16 = 2;
pub const AF_INET6: u16 = 10;
pub const SOCK_STREAM: i32 = 1;
pub const SOCK_DGRAM: i32 = 2;
pub const SOL_SOCKET: i32 = 1;
pub const SO_RCVTIMEO: i32 = 20;
pub const SO_SNDTIMEO: i32 = 21;
pub const F_GETFL: i32 = 3;
pub const F_SETFL: i32 = 4;
pub const O_NONBLOCK: u32 = 0x0800;
pub const SHUT_RD: i32 = 0;
pub const SHUT_WR: i32 = 1;
pub const SHUT_RDWR: i32 = 2;

/// A socket address, IPv4 or IPv6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SockAddr {
    V4 { ip: [u8; 4], port: u16 },
    V6 { ip: [u8; 16], port: u16, scope_id: u32 },
}

impl SockAddr {
    pub fn family(&self) -> u16 {
        match self {
            SockAddr::V4 { .. } => AF_INET,
            SockAddr::V6 { .. } => AF_INET6,
        }
    }

    pub fn port(&self) -> u16 {
        match self {
            SockAddr::V4 { port, .. } | SockAddr::V6 { port, .. } => *port,
        }
    }

    /// `::ffff:a.b.c.d` for a dual-stack IPv6 socket.
    pub fn v4_mapped(ip: [u8; 4], port: u16) -> SockAddr {
        let mut v = [0u8; 16];
        v[10] = 0xff;
        v[11] = 0xff;
        v[12..].copy_from_slice(&ip);
        SockAddr::V6 {
            ip: v,
            port,
            scope_id: 0,
        }
    }

    /// IPv4 address, either native or unmapped from `::ffff:`.
    pub fn as_v4(&self) -> Option<[u8; 4]> {
        match self {
            SockAddr::V4 { ip, .. } => Some(*ip),
            SockAddr::V6 { ip, .. } if ip[..10] == [0; 10] && ip[10] == 0xff && ip[11] == 0xff => {
                Some([ip[12], ip[13], ip[14], ip[15]])
            }
            _ => None,
        }
    }

    /// Wire form plus its length: `sockaddr_in` (16) or `sockaddr_in6` (28).
    pub fn encode(&self) -> ([u8; 28], u32) {
        let mut sa = [0u8; 28];
        match self {
            SockAddr::V4 { ip, port } => {
                sa[0..2].copy_from_slice(&AF_INET.to_le_bytes());
                sa[2..4].copy_from_slice(&port.to_be_bytes());
                sa[4..8].copy_from_slice(ip);
                (sa, 16)
            }
            SockAddr::V6 { ip, port, scope_id } => {
                sa[0..2].copy_from_slice(&AF_INET6.to_le_bytes());
                sa[2..4].copy_from_slice(&port.to_be_bytes());
                sa[8..24].copy_from_slice(ip);
                sa[24..28].copy_from_slice(&scope_id.to_be_bytes());
                (sa, 28)
            }
        }
    }

    pub fn decode(sa: &[u8]) -> Result<SockAddr, AbiError> {
        if sa.len() < 2 {
            return Err(AbiError::InvalidInput);
        }
        match u16::from_le_bytes([sa[0], sa[1]]) {
            AF_INET => {
                if sa.len() < 8 {
                    return Err(AbiError::InvalidInput);
                }
                Ok(SockAddr::V4 {
                    ip: [sa[4], sa[5], sa[6], sa[7]],
                    port: u16::from_be_bytes([sa[2], sa[3]]),
                })
            }
            AF_INET6 => {
                if sa.len() < 24 {
                    return Err(AbiError::InvalidInput);
                }
                let mut ip = [0u8; 16];
                ip.copy_from_slice(&sa[8..24]);
                let scope_id = if sa.len() >= 28 {
                    u32::from_be_bytes([sa[24], sa[25], sa[26], sa[27]])
                } else {
                    0
                };
                Ok(SockAddr::V6 {
                    ip,
                    port: u16::from_be_bytes([sa[2], sa[3]]),
                    scope_id,
                })
            }
            _ => Err(AbiError::InvalidInput),
        }
    }
}

#[cfg(all(target_os = "none", target_arch = "x86_64"))]
fn call6(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> Result<i64, AbiError> {
    checked(Ok(raw_syscall6(nr, a, b, c, d, e, f)))
}

#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
fn call6(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> Result<i64, AbiError> {
    checked(raw_syscall6(nr, a, b, c, d, e, f))
}

/// Open a socket (`AF_INET`/`AF_INET6`, `SOCK_STREAM`/`SOCK_DGRAM`).
pub fn socket(domain: u16, sock_type: i32) -> Result<i32, AbiError> {
    Ok(call6(sys::SOCKET, domain as u64, sock_type as u64, 0, 0, 0, 0)? as i32)
}

pub fn bind(fd: i32, addr: SockAddr) -> Result<(), AbiError> {
    let (sa, len) = addr.encode();
    call6(sys::BIND, fd as u64, sa.as_ptr() as u64, len as u64, 0, 0, 0)?;
    Ok(())
}

pub fn connect(fd: i32, addr: SockAddr) -> Result<(), AbiError> {
    let (sa, len) = addr.encode();
    call6(sys::CONNECT, fd as u64, sa.as_ptr() as u64, len as u64, 0, 0, 0)?;
    Ok(())
}

pub fn listen(fd: i32, backlog: i32) -> Result<(), AbiError> {
    call6(sys::LISTEN, fd as u64, backlog as u64, 0, 0, 0, 0)?;
    Ok(())
}

/// Accept a connection; reports the peer address.
pub fn accept(fd: i32, peer: &mut SockAddr) -> Result<i32, AbiError> {
    let mut sa = [0u8; 28];
    let mut len: u32 = sa.len() as u32;
    let child = call6(
        sys::ACCEPT,
        fd as u64,
        sa.as_mut_ptr() as u64,
        (&mut len as *mut u32) as u64,
        0,
        0,
        0,
    )?;
    *peer = SockAddr::decode(&sa[..(len as usize).min(sa.len())])?;
    Ok(child as i32)
}

pub fn getsockname(fd: i32) -> Result<SockAddr, AbiError> {
    let mut sa = [0u8; 28];
    let mut len: u32 = sa.len() as u32;
    call6(
        sys::GETSOCKNAME,
        fd as u64,
        sa.as_mut_ptr() as u64,
        (&mut len as *mut u32) as u64,
        0,
        0,
        0,
    )?;
    SockAddr::decode(&sa[..(len as usize).min(sa.len())])
}

pub fn getpeername(fd: i32) -> Result<SockAddr, AbiError> {
    let mut sa = [0u8; 28];
    let mut len: u32 = sa.len() as u32;
    call6(
        sys::GETPEERNAME,
        fd as u64,
        sa.as_mut_ptr() as u64,
        (&mut len as *mut u32) as u64,
        0,
        0,
        0,
    )?;
    SockAddr::decode(&sa[..(len as usize).min(sa.len())])
}

/// Send on a connected socket.
pub fn send(fd: i32, data: &[u8]) -> Result<usize, AbiError> {
    Ok(call6(sys::WRITE, fd as u64, data.as_ptr() as u64, data.len() as u64, 0, 0, 0)? as usize)
}

/// Receive from a connected socket (blocks; 0 means peer closed).
pub fn recv(fd: i32, out: &mut [u8]) -> Result<usize, AbiError> {
    Ok(call6(sys::READ, fd as u64, out.as_mut_ptr() as u64, out.len() as u64, 0, 0, 0)? as usize)
}

pub fn send_to(fd: i32, data: &[u8], addr: SockAddr) -> Result<usize, AbiError> {
    let (sa, len) = addr.encode();
    Ok(call6(
        sys::SENDTO,
        fd as u64,
        data.as_ptr() as u64,
        data.len() as u64,
        0,
        sa.as_ptr() as u64,
        len as u64,
    )? as usize)
}

pub fn recv_from(fd: i32, out: &mut [u8], src: &mut SockAddr) -> Result<usize, AbiError> {
    let mut sa = [0u8; 28];
    let mut len: u32 = sa.len() as u32;
    let n = call6(
        sys::RECVFROM,
        fd as u64,
        out.as_mut_ptr() as u64,
        out.len() as u64,
        0,
        sa.as_mut_ptr() as u64,
        (&mut len as *mut u32) as u64,
    )?;
    *src = SockAddr::decode(&sa[..(len as usize).min(sa.len())])?;
    Ok(n as usize)
}

pub fn shutdown(fd: i32, how: i32) -> Result<(), AbiError> {
    call6(sys::SHUTDOWN, fd as u64, how as u64, 0, 0, 0, 0)?;
    Ok(())
}

/// Set a receive/send timeout (`SO_RCVTIMEO`/`SO_SNDTIMEO`) in milliseconds.
pub fn set_socket_timeout(fd: i32, option: i32, ms: u64) -> Result<(), AbiError> {
    // struct timeval: tv_sec (8 bytes LE) + tv_usec (8 bytes LE).
    let sec = ms / 1000;
    let usec = (ms % 1000) * 1000;
    let mut tv = [0u8; 16];
    tv[0..8].copy_from_slice(&sec.to_le_bytes());
    tv[8..16].copy_from_slice(&usec.to_le_bytes());
    call6(
        sys::SETSOCKOPT,
        fd as u64,
        SOL_SOCKET as u64,
        option as u64,
        tv.as_ptr() as u64,
        tv.len() as u64,
        0,
    )?;
    Ok(())
}

/// Toggle `O_NONBLOCK` on a socket (`fcntl(F_SETFL)`), e.g. so `accept`
/// returns an error instead of sleeping in the kernel.
pub fn set_nonblocking(fd: i32, enabled: bool) -> Result<(), AbiError> {
    let flags = call6(sys::FCNTL, fd as u64, F_GETFL as u64, 0, 0, 0, 0)? as u32;
    let flags = if enabled {
        flags | O_NONBLOCK
    } else {
        flags & !O_NONBLOCK
    };
    call6(sys::FCNTL, fd as u64, F_SETFL as u64, flags as u64, 0, 0, 0)?;
    Ok(())
}

pub fn close(fd: i32) -> Result<(), AbiError> {
    call6(sys::CLOSE, fd as u64, 0, 0, 0, 0, 0)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sockaddr_v4_roundtrip() {
        let a = SockAddr::V4 { ip: [10, 0, 2, 15], port: 443 };
        let (sa, len) = a.encode();
        assert_eq!(len, 16);
        assert_eq!(u16::from_le_bytes([sa[0], sa[1]]), AF_INET);
        assert_eq!(SockAddr::decode(&sa[..len as usize]).unwrap(), a);
    }

    #[test]
    fn sockaddr_v6_roundtrip() {
        let a = SockAddr::V6 {
            ip: [0xfe, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x15],
            port: 53,
            scope_id: 0,
        };
        let (sa, len) = a.encode();
        assert_eq!(len, 28);
        assert_eq!(u16::from_le_bytes([sa[0], sa[1]]), AF_INET6);
        assert_eq!(SockAddr::decode(&sa[..len as usize]).unwrap(), a);
    }

    #[test]
    fn v4_mapped_unmaps() {
        let a = SockAddr::v4_mapped([192, 168, 0, 1], 80);
        assert_eq!(a.family(), AF_INET6);
        assert_eq!(a.as_v4(), Some([192, 168, 0, 1]));
        assert_eq!(a.port(), 80);
    }

    #[test]
    fn host_targets_report_unsupported() {
        // No syscall is issued on the host: the wrappers must fail closed.
        assert_eq!(socket(AF_INET, SOCK_STREAM).unwrap_err(), AbiError::UnsupportedHost);
    }
}
