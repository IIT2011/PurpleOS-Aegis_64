//! Byte transport abstraction (typically a TCP stream from the Ring-3
//! POSIX socket API, or an in-memory transport in tests).

/// A connected, reliable, ordered byte stream.
///
/// Implementations own their timeout policy: `read` returns `Ok(0)`
/// only on orderly EOF and `Err` on timeout/reset so the protocol layer
/// can fail closed.
pub trait Transport {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, &'static str>;
    fn write_all(&mut self, buf: &[u8]) -> Result<(), &'static str>;
}

/// An unreliable datagram transport (typically a connected UDP socket
/// from the Ring-3 POSIX socket API, or an in-memory queue in tests).
///
/// Datagrams may be lost, reordered, or duplicated; QUIC recovery is
/// built on top of that. Implementations own the timeout policy:
/// `recv` waits at most `timeout_ms` and returns `Err("timeout")` when
/// nothing arrived, so the protocol layer can arm loss-detection
/// timers on its own schedule.
pub trait Datagram {
    fn send(&mut self, datagram: &[u8]) -> Result<(), &'static str>;
    fn recv(&mut self, buf: &mut [u8], timeout_ms: u64) -> Result<usize, &'static str>;
}

/// In-memory datagram transport over two datagram queues.
#[derive(Default)]
pub struct MemoryDatagram {
    pub to_peer: alloc::vec::Vec<alloc::vec::Vec<u8>>,
    pub from_peer: alloc::vec::Vec<alloc::vec::Vec<u8>>,
}

impl MemoryDatagram {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_incoming(&mut self, datagram: &[u8]) {
        self.from_peer.push(datagram.to_vec());
    }

    pub fn written(&self) -> &[alloc::vec::Vec<u8>] {
        &self.to_peer
    }
}

impl Datagram for MemoryDatagram {
    fn send(&mut self, datagram: &[u8]) -> Result<(), &'static str> {
        self.to_peer.push(datagram.to_vec());
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], _timeout_ms: u64) -> Result<usize, &'static str> {
        if self.from_peer.is_empty() {
            return Err("timeout");
        }
        let d = self.from_peer.remove(0);
        let n = d.len().min(buf.len());
        buf[..n].copy_from_slice(&d[..n]);
        Ok(n)
    }
}

/// In-memory transport over two byte queues (scripted tests, mocks).
#[derive(Default)]
pub struct MemoryTransport {
    pub to_peer: alloc::vec::Vec<u8>,
    pub from_peer: alloc::vec::Vec<u8>,
    pub read_cursor: usize,
}

impl MemoryTransport {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue bytes the peer will "send" to us.
    pub fn push_incoming(&mut self, bytes: &[u8]) {
        self.from_peer.extend_from_slice(bytes);
    }

    /// Bytes we have written that the peer would receive.
    pub fn written(&self) -> &[u8] {
        &self.to_peer
    }
}

impl Transport for MemoryTransport {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, &'static str> {
        let available = self.from_peer.len().saturating_sub(self.read_cursor);
        let n = available.min(buf.len());
        buf[..n].copy_from_slice(&self.from_peer[self.read_cursor..self.read_cursor + n]);
        self.read_cursor += n;
        Ok(n) // 0 = no more scripted incoming bytes (EOF-like)
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<(), &'static str> {
        self.to_peer.extend_from_slice(buf);
        Ok(())
    }
}
