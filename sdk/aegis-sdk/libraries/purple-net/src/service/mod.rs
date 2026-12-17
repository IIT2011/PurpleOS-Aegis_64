//! Networking-service engine core: request framing, caller identity,
//! session ownership, and quotas.
//!
//! Deployment model (Aegis64): a Ring-3 networking service owns all TLS
//! session state. Applications send length-prefixed requests over an
//! authenticated IPC channel. The kernel stamps the caller identity
//! (`Caller`) on delivery; applications can never set or spoof it, and
//! a session is usable only by the caller that opened it.
//!
//! This module is the pure, testable core: wire format, ownership and
//! quota enforcement. The IPC transport and syscall bindings live in the
//! host integration, not here.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

pub const MAGIC: &[u8; 4] = b"PNET";
pub const PROTO_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 16;
pub const MAX_REQUEST: usize = 64 * 1024;
pub const MAX_SESSIONS_PER_CALLER: usize = 8;
pub const MAX_SESSIONS: usize = 64;

// Opcodes.
pub const OP_TLS_CONNECT: u16 = 1;
pub const OP_HTTP_REQUEST: u16 = 2;
pub const OP_WS_CONNECT: u16 = 3;
pub const OP_SESSION_CLOSE: u16 = 4;
pub const OP_SESSION_INFO: u16 = 5;

// Error codes (negative, service-local space; 0 = success).
pub const E_OK: i32 = 0;
pub const E_MALFORMED: i32 = -1000;
pub const E_VERSION: i32 = -1001;
pub const E_OP_UNKNOWN: i32 = -1002;
pub const E_NO_SESSION: i32 = -1003;
pub const E_NOT_OWNER: i32 = -1004;
pub const E_QUOTA: i32 = -1005;
pub const E_TOO_LARGE: i32 = -1006;
pub const E_UNSUPPORTED: i32 = -1007;

/// Caller identity stamped by the kernel on IPC delivery. Applications
/// cannot construct this in a request: it is provided out-of-band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub pid: u32,
    pub uid: u16,
    pub app_hash1: u64,
    pub app_hash2: u64,
    pub has_app: bool,
}

impl Caller {
    fn same_principal(&self, other: &Caller) -> bool {
        self.uid == other.uid
            && self.has_app == other.has_app
            && self.app_hash1 == other.app_hash1
            && self.app_hash2 == other.app_hash2
    }
}

/// Parsed request. `payload` is a borrow into the original buffer.
#[derive(Debug)]
pub struct Request<'a> {
    pub opcode: u16,
    pub request_id: u32,
    pub payload: &'a [u8],
}

/// Encode a request header + payload.
pub fn encode_request(opcode: u16, request_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&PROTO_VERSION.to_le_bytes());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&request_id.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Decode a request with strict bounds. Rejects wrong magic, wrong
/// version, oversized payloads, and trailing garbage.
pub fn decode_request(buf: &[u8]) -> Result<Request<'_>, i32> {
    if buf.len() < HEADER_LEN {
        return Err(E_MALFORMED);
    }
    if &buf[0..4] != MAGIC {
        return Err(E_MALFORMED);
    }
    let version = u16::from_le_bytes([buf[4], buf[5]]);
    if version != PROTO_VERSION {
        return Err(E_VERSION);
    }
    let opcode = u16::from_le_bytes([buf[6], buf[7]]);
    let request_id = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    let len = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as usize;
    if len > MAX_REQUEST {
        return Err(E_TOO_LARGE);
    }
    if buf.len() != HEADER_LEN + len {
        return Err(E_MALFORMED);
    }
    Ok(Request { opcode, request_id, payload: &buf[HEADER_LEN..] })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub id: u32,
    pub owner: Caller,
    pub host_hash: u64,
    pub port: u16,
    pub kind: u16,
}

/// Engine-side session table with ownership and quota enforcement.
pub struct SessionTable {
    sessions: BTreeMap<u32, Session>,
    next_id: u32,
}

impl SessionTable {
    pub fn new() -> Self {
        Self { sessions: BTreeMap::new(), next_id: 1 }
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Open a session for `caller`. Enforces global and per-caller caps.
    /// The returned id belongs to `caller` only.
    pub fn open(
        &mut self,
        caller: Caller,
        kind: u16,
        host_hash: u64,
        port: u16,
    ) -> Result<u32, i32> {
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(E_QUOTA);
        }
        let owned = self
            .sessions
            .values()
            .filter(|s| s.owner.same_principal(&caller))
            .count();
        if owned >= MAX_SESSIONS_PER_CALLER {
            return Err(E_QUOTA);
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or(E_QUOTA)?;
        self.sessions.insert(
            id,
            Session { id, owner: caller, host_hash, port, kind },
        );
        Ok(id)
    }

    /// Session lookup enforcing ownership: a different principal gets
    /// `E_NOT_OWNER` even if the id exists (no existence leak beyond the
    /// error code distinction documented below).
    pub fn get(&self, caller: &Caller, id: u32) -> Result<&Session, i32> {
        let s = self.sessions.get(&id).ok_or(E_NO_SESSION)?;
        if !s.owner.same_principal(caller) {
            return Err(E_NOT_OWNER);
        }
        Ok(s)
    }

    /// Close a session; only the owner may close it.
    pub fn close(&mut self, caller: &Caller, id: u32) -> Result<(), i32> {
        let s = self.sessions.get(&id).ok_or(E_NO_SESSION)?;
        if !s.owner.same_principal(caller) {
            return Err(E_NOT_OWNER);
        }
        self.sessions.remove(&id);
        Ok(())
    }

    /// Drop every session of a caller (process exit / crash cleanup).
    /// Called by the service when the kernel reports the task exited.
    pub fn reap_caller(&mut self, caller_pid: u32) -> usize {
        let before = self.sessions.len();
        self.sessions.retain(|_, s| s.owner.pid != caller_pid);
        before - self.sessions.len()
    }
}

impl Default for SessionTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Dispatch a decoded request against the session table.
/// Returns (opcode, request_id, result-code, optional session id).
pub fn dispatch(
    table: &mut SessionTable,
    caller: Caller,
    req: &Request<'_>,
) -> (u16, u32, i32, Option<u32>) {
    match req.opcode {
        OP_TLS_CONNECT | OP_WS_CONNECT => {
            // payload: host_hash u64 | port u16
            if req.payload.len() < 10 {
                return (req.opcode, req.request_id, E_MALFORMED, None);
            }
            let host_hash = u64::from_le_bytes(req.payload[0..8].try_into().unwrap());
            let port = u16::from_le_bytes([req.payload[8], req.payload[9]]);
            match table.open(caller, req.opcode, host_hash, port) {
                Ok(id) => (req.opcode, req.request_id, E_OK, Some(id)),
                Err(e) => (req.opcode, req.request_id, e, None),
            }
        }
        OP_SESSION_CLOSE => {
            if req.payload.len() < 4 {
                return (req.opcode, req.request_id, E_MALFORMED, None);
            }
            let id = u32::from_le_bytes(req.payload[0..4].try_into().unwrap());
            match table.close(&caller, id) {
                Ok(()) => (req.opcode, req.request_id, E_OK, Some(id)),
                Err(e) => (req.opcode, req.request_id, e, None),
            }
        }
        OP_SESSION_INFO => {
            if req.payload.len() < 4 {
                return (req.opcode, req.request_id, E_MALFORMED, None);
            }
            let id = u32::from_le_bytes(req.payload[0..4].try_into().unwrap());
            match table.get(&caller, id) {
                Ok(_) => (req.opcode, req.request_id, E_OK, Some(id)),
                Err(e) => (req.opcode, req.request_id, e, None),
            }
        }
        OP_HTTP_REQUEST => {
            // Requires a live session owned by the caller.
            if req.payload.len() < 4 {
                return (req.opcode, req.request_id, E_MALFORMED, None);
            }
            let id = u32::from_le_bytes(req.payload[0..4].try_into().unwrap());
            match table.get(&caller, id) {
                Ok(_) => (req.opcode, req.request_id, E_OK, Some(id)),
                Err(e) => (req.opcode, req.request_id, e, None),
            }
        }
        _ => (req.opcode, req.request_id, E_OP_UNKNOWN, None),
    }
}

/// Encode a response: opcode, request id, result code, optional session.
pub fn encode_response(opcode: u16, request_id: u32, code: i32, session: Option<u32>) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&request_id.to_le_bytes());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&session.unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(pid: u32, app: u64) -> Caller {
        Caller { pid, uid: 1000, app_hash1: app, app_hash2: app ^ 0x55, has_app: true }
    }

    fn connect_payload(host_hash: u64, port: u16) -> Vec<u8> {
        let mut p = host_hash.to_le_bytes().to_vec();
        p.extend_from_slice(&port.to_le_bytes());
        p
    }

    #[test]
    fn request_roundtrip_and_strict_decode() {
        let bytes = encode_request(OP_TLS_CONNECT, 7, &connect_payload(0xABCD, 443));
        let req = decode_request(&bytes).unwrap();
        assert_eq!(req.opcode, OP_TLS_CONNECT);
        assert_eq!(req.request_id, 7);
        assert_eq!(req.payload.len(), 10);
        // Trailing garbage rejected.
        let mut bad = bytes.clone();
        bad.push(0);
        assert_eq!(decode_request(&bad).unwrap_err(), E_MALFORMED);
        // Wrong magic.
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert_eq!(decode_request(&bad).unwrap_err(), E_MALFORMED);
        // Version.
        let mut bad = bytes.clone();
        bad[4] = 9;
        assert_eq!(decode_request(&bad).unwrap_err(), E_VERSION);
        // Truncated.
        assert_eq!(decode_request(&bytes[..10]).unwrap_err(), E_MALFORMED);
        // Oversized length field.
        let mut bad = bytes;
        bad[12..16].copy_from_slice(&(MAX_REQUEST as u32 + 1).to_le_bytes());
        assert_eq!(decode_request(&bad).unwrap_err(), E_TOO_LARGE);
    }

    #[test]
    fn session_owned_by_opener_only() {
        let mut table = SessionTable::new();
        let alice = caller(10, 0xAA);
        let bob = caller(20, 0xBB);
        let id = table.open(alice, OP_TLS_CONNECT, 0x1234, 443).unwrap();
        assert!(table.get(&alice, id).is_ok());
        assert_eq!(table.get(&bob, id).unwrap_err(), E_NOT_OWNER);
        assert_eq!(table.close(&bob, id).unwrap_err(), E_NOT_OWNER);
        table.close(&alice, id).unwrap();
        assert_eq!(table.get(&alice, id).unwrap_err(), E_NO_SESSION);
    }

    #[test]
    fn per_caller_quota_enforced() {
        let mut table = SessionTable::new();
        let alice = caller(10, 0xAA);
        for _ in 0..MAX_SESSIONS_PER_CALLER {
            table.open(alice, OP_TLS_CONNECT, 1, 443).unwrap();
        }
        assert_eq!(table.open(alice, OP_TLS_CONNECT, 1, 443).unwrap_err(), E_QUOTA);
        // Another principal still gets its own quota.
        let bob = caller(20, 0xBB);
        assert!(table.open(bob, OP_TLS_CONNECT, 1, 443).is_ok());
    }

    #[test]
    fn global_quota_enforced() {
        let mut table = SessionTable::new();
        let mut opened = 0;
        'outer: for pid in 0..(MAX_SESSIONS as u32) {
            for _ in 0..MAX_SESSIONS_PER_CALLER {
                if table.open(caller(pid, pid as u64), OP_TLS_CONNECT, 1, 443).is_err() {
                    break 'outer;
                }
                opened += 1;
                if opened == MAX_SESSIONS {
                    break 'outer;
                }
            }
        }
        assert_eq!(opened, MAX_SESSIONS);
        assert_eq!(table.open(caller(999, 999), OP_TLS_CONNECT, 1, 443).unwrap_err(), E_QUOTA);
    }

    #[test]
    fn reaping_releases_only_that_pid() {
        let mut table = SessionTable::new();
        let a = caller(10, 0xAA);
        let b = caller(20, 0xBB);
        let a1 = table.open(a, OP_TLS_CONNECT, 1, 443).unwrap();
        let b1 = table.open(b, OP_TLS_CONNECT, 2, 443).unwrap();
        assert_eq!(table.reap_caller(10), 1);
        assert!(table.get(&a, a1).is_err());
        assert!(table.get(&b, b1).is_ok());
    }

    #[test]
    fn dispatch_enforces_ownership_for_http() {
        let mut table = SessionTable::new();
        let alice = caller(10, 0xAA);
        let bob = caller(20, 0xBB);
        let open = encode_request(OP_TLS_CONNECT, 1, &connect_payload(9, 443));
        let req = decode_request(&open).unwrap();
        let (_, _, code, sid) = dispatch(&mut table, alice, &req);
        assert_eq!(code, E_OK);
        let sid = sid.unwrap();
        // Bob cannot issue HTTP over Alice's session.
        let mut http_payload = sid.to_le_bytes().to_vec();
        http_payload.extend_from_slice(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n");
        let http = encode_request(OP_HTTP_REQUEST, 2, &http_payload);
        let req = decode_request(&http).unwrap();
        let (_, _, code, _) = dispatch(&mut table, bob, &req);
        assert_eq!(code, E_NOT_OWNER);
        let (_, _, code, _) = dispatch(&mut table, alice, &req);
        assert_eq!(code, E_OK);
    }
}
