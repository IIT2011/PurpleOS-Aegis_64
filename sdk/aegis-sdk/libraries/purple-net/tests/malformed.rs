//! Malformed / hostile input tests for the bounded parsers.
//! Every parser must reject with an error, never panic or over-allocate.

use purple_net::transport::MemoryTransport;

// ---------- WebSocket ----------

#[test]
fn ws_rejects_masked_server_frame() {
    let mut t = MemoryTransport::new();
    // FIN|text, MASK|len=1, mask, payload
    t.push_incoming(&[0x81, 0x81, 1, 2, 3, 4, b'x']);
    assert!(purple_net::ws::decode_frame(&mut t, 4096).is_err());
}

#[test]
fn ws_rejects_oversized_frame() {
    let mut t = MemoryTransport::new();
    // FIN|binary, len=126 + 16-bit length 10000
    t.push_incoming(&[0x82, 126, 0x27, 0x10]);
    assert!(purple_net::ws::decode_frame(&mut t, 4096).is_err());
}

#[test]
fn ws_rejects_fragmented_control() {
    let mut t = MemoryTransport::new();
    // FIN=0, opcode=ping, len=0
    t.push_incoming(&[0x09, 0x00]);
    assert!(purple_net::ws::decode_frame(&mut t, 4096).is_err());
}

#[test]
fn ws_rejects_rsv_bits() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&[0xC1, 0x00]); // RSV1 set
    assert!(purple_net::ws::decode_frame(&mut t, 4096).is_err());
}

#[test]
fn ws_64bit_length_overflow_rejected() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&[0x82, 127, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(purple_net::ws::decode_frame(&mut t, 4096).is_err());
}

#[test]
fn ws_handshake_validation_rejects_wrong_accept() {
    let headers = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: WRONG\r\n\r\n";
    assert!(purple_net::ws::validate_handshake_response(headers, "expected").is_err());
    let good = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: expected\r\n\r\n";
    assert!(purple_net::ws::validate_handshake_response(good, "expected").is_ok());
    let not_101 = "HTTP/1.1 200 OK\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: expected\r\n\r\n";
    assert!(purple_net::ws::validate_handshake_response(not_101, "expected").is_err());
}

// ---------- HTTP ----------

fn response_bytes(head: &str, body: &[u8]) -> Vec<u8> {
    let mut v = head.as_bytes().to_vec();
    v.extend_from_slice(body);
    v
}

#[test]
fn http_content_length_body_and_eof() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n", b"hello"));
    let r = purple_net::http::read_response(&mut t, 1024).unwrap();
    assert_eq!(r.status, 200);
    assert_eq!(r.body, b"hello");
    assert_eq!(r.header("content-length"), Some("5"));
}

#[test]
fn http_truncated_body_rejected() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n", b"short"));
    assert!(purple_net::http::read_response(&mut t, 1024).is_err());
}

#[test]
fn http_body_limit_enforced() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&response_bytes("HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n", b""));
    assert!(purple_net::http::read_response(&mut t, 1024).is_err());
}

#[test]
fn http_chunked_decoded_and_trailers_skipped() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&response_bytes(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"5\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: 1\r\n\r\n",
    ));
    let r = purple_net::http::read_response(&mut t, 1024).unwrap();
    assert_eq!(r.body, b"hello world");
}

#[test]
fn http_bad_chunk_size_rejected() {
    let mut t = MemoryTransport::new();
    t.push_incoming(&response_bytes(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        b"zz\r\nhello\r\n0\r\n\r\n",
    ));
    assert!(purple_net::http::read_response(&mut t, 1024).is_err());
}

#[test]
fn http_header_cap_enforced() {
    let mut t = MemoryTransport::new();
    let mut head = String::from("HTTP/1.1 200 OK\r\n");
    for i in 0..5000 {
        head.push_str(&format!("X-Pad-{i}: aaaaaaaaaaaaaaaaaaaa\r\n"));
    }
    t.push_incoming(head.as_bytes());
    assert!(purple_net::http::read_response(&mut t, 1024).is_err());
}

#[test]
fn http_malformed_header_rejected() {
    let mut t = MemoryTransport::new();
    t.push_incoming(b"HTTP/1.1 200 OK\r\nnot-a-header-line\r\n\r\n");
    assert!(purple_net::http::read_response(&mut t, 1024).is_err());
}
