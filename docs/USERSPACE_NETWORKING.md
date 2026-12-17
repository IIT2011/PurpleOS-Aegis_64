# Userspace Networking Engine — implementation status

Status: 2026-12-16. Engine library: `sdk/aegis-sdk/libraries/purple-net/`.
Companion docs: `NETWORKING_AND_TLS.md` (kernel stack), `VOIDGATE_FIREWALL_DESIGN.md`
(policy engine), `AEGIS64_USERSPACE_ABI.md` (app ABI).

## Ring boundary (what runs where)

| Layer | Ring | Location | Status |
|---|---|---|---|
| Ethernet, ARP, IPv4, IPv6/ND, TCP, UDP, sockets, routing | 0 | `src/net/` | existing; IPv6 TCP/UDP delivery and dual-stack sockets added |
| Voidgate packet/connection policy | 0 (dispatch) + signed engine module | `src/kernel/sys_services.rs`, `services-modules/voidgate/` | implemented, signed-boot proven |
| TLS 1.3 client (current callers: shell, ZYRIX) | 0 | `src/net/tls.rs` | existing; **kept** until the Ring-3 service is deployable |
| TLS 1.2/1.3, HTTP/1.1, HTTP/2, HTTP/3, WS, QUIC engine library (Ring-3 ready) | 3 | `sdk/aegis-sdk/libraries/purple-net/` | implemented + host-tested + real interop |
| Service core: framing, caller identity, session ownership, quotas | 3 | `purple-net/src/service/` | implemented + unit-tested |
| Ring-3 socket bindings + NETWORK capability | 3 | `purple-application-api/src/net.rs`, kernel cap plumbing | bindings implemented; app deployment still blocked |

## What is implemented and tested (`purple-net`)

- **TLS 1.3 client** ported from the kernel implementation
  (`src/net/tls.rs`, `src/net/tls_prim.rs`, `src/net/sha512.rs`,
  `src/crypto/sha256.rs`, `src/crypto/rsa.rs`, `src/zyrix/sha256.rs`)
  with only platform touchpoints replaced by traits:
  - `platform::Platform` (secure RNG, wall clock, monotonic ms,
    authenticated CA bundle) and `transport::Transport` (byte stream).
  - Wire behaviour is unchanged: TLS 1.3, `TLS_CHACHA20_POLY1305_SHA256`
    only, RSA/ECDSA chain validation to the supplied roots, SAN
    hostname verification, fail-closed.
- **TLS 1.2** (`net::tls12`): ECDHE (x25519) with
  ChaCha20-Poly1305 (`0xCCA8/0xCCA9`, RFC 7905) and AES-128/256-GCM
  (`0xC02F/0xC030/0xC02B/0xC02C`, RFC 5288/5289), extended master
  secret, ALPN http/1.1. The PRF follows the suite: P_SHA256, or
  P_SHA384 for the `AES_256_GCM_SHA384` suites (SHA-384/HMAC-SHA384 in
  `net/sha512.rs`). CBC suites are not offered and a CBC-only server
  fails closed.
- **AES** (`crypto::aes`): AES-128/256 forward cipher with an
  arithmetic (table-free) S-box, CTR, and GCM seal/open. Validated
  against FIPS-197 vectors, OpenSSL AES-CTR output, and Node
  `aes-128-gcm` (NIST GCM test cases 2 and 4). GHASH is
  constant-structure and the tag compare is constant time.
- **QUIC v1 client** (`net::quic`, RFC 9000/9001):
  - Initial/Handshake/1-RTT packets with AES-128-GCM AEAD and AES-ECB
    header protection (TLS_AES_128_GCM_SHA256);
  - TLS 1.3 handshake over CRYPTO frames (`net::quic_tls`): QUIC
    transport parameters extension, ALPN `h3`, no record layer,
    certificate validation through the same `verify_chain`, Finished
    verification, HelloRetryRequest cookie handling;
  - ACK generation, RTT estimation, PTO loss recovery with retransmit,
    NewReno-style congestion control, flow control (connection and
    stream), transport-parameter validation, Retry integrity checking,
    key discard per RFC 9001 §4.9, v4-mapped dual-stack addresses.
- **HTTP/3** (`http3`, RFC 9114) with **QPACK** (RFC 9204): control
  stream SETTINGS (the client advertises a zero-capacity dynamic table
  and zero blocked streams, which forces the peer's encoder to static
  table + literals), static-table/literal decoding, Huffman strings,
  request and response framing (HEADERS/DATA, trailers, unknown-frame
  skip), GOAWAY tracking.
- **HTTP/1.1** (`http`), **HTTP/2 + HPACK** (`http2`), **WebSocket**
  (`ws`, WS/WSS) as before.
- **Service core** (`service`): `PNET` wire framing with strict bounds,
  kernel-stamped `Caller` identity, session table enforcing
  open-only-by-owner / close-only-by-owner / use-only-by-owner,
  per-caller (8) and global (64) session quotas, reap-on-exit, and the
  documented error-code space.

## Verification (actually executed)

- `cargo test` in `purple-net`: **84 tests, 0 failed**:
  - 56 unit tests (crypto vectors, HPACK/QPACK, framing, ranges,
    reassembly, transport parameters, service ownership/quota).
  - 15 integration tests against real OpenSSL `s_server` processes:
    TLS 1.3 + HTTP GET; TLS 1.2 with all six AEAD suites (RSA and
    ECDSA auth, AES-128/256-GCM and ChaCha20); WebSocket echo;
    negative cases (CBC-only server, untrusted root, wrong CA,
    hostname mismatch) all fail closed.
  - 13 malformed-input tests.
- **QUIC / HTTP/3 interop (real peers, not simulation)**:
  - against a quinn/h3 Rust server on localhost: handshake, 1-RTT,
    stream echo of 200 KB (flow control + recovery), HTTP/3 GET with
    response headers and body;
  - against `cloudflare-quic.com` over the public internet
    (curl/ngtcp2 confirms the server speaks HTTP/3): full HTTPS GET
    over QUIC with system-root certificate validation, 200 response,
    HTML body.
- QEMU (x86_64 UEFI image): `sock6` dual-stack socket self-test
  **6/6 PASS** (UDP6 loopback delivery, source address, datagram
  boundaries, TCP6 connect/accept/echo, dual-stack v4-mapped accept,
  AF_INET rejects IPv6 sockaddr); `ping6` self-ping; the POSIX
  conformance suite 12/12 + 15/15 after the socket-layer refactor.

## Reproduce

```sh
cd sdk/aegis-sdk/libraries/purple-net
cargo test                       # 84 tests: unit + real-handshake integration + malformed

# HTTP/3 against a local quinn/h3 server (test harness in /tmp is not shipped):
cargo run --example h3_get -- <port> <ca.pem> localhost /hello
# HTTP/3 against the public internet:
cargo run --example h3_get -- 443 /etc/ssl/certs/ca-certificates.crt cloudflare-quic.com /

# In the QEMU guest shell:
sock6
```

## Ring-3 network service (`netd`)

`sdk/aegis-sdk/examples/netd` is a native application that runs the
`purple-net` engine in Ring 3:

- `Platform` over kernel ABI services: `getrandom(318)`, `clock_gettime(228)`,
  and the authenticated CA bundle (`0x111E`).
- `Transport` over POSIX sockets (`purple-application-api::net`).
- One threaded (single-threaded, poll-based) service loop on TCP
  127.0.0.1:7777 speaking a one-line request protocol
  (`GET <https-url>\n`), replying with the response and a trailer.
- The bundle requests `NETWORK` (0x08), which the kernel maps to
  `PURPLE_CAP_RAW_NET`; `socket(2)` is refused without it. Voidgate still
  policy-checks every packet.

Deployment (all verified in this tree): publisher key minted, bundle
packaged and signed, `trust.policy` extended and re-signed with the
Creator key, staged into the system image, launched with
`launch netd`, and queried from the shell with
`netget https://netd.local/status` (QEMU round trip confirmed).

## What is NOT done, and exactly why

- **In-guest HTTPS through `netd`**: the QEMU e1000 APDRV module
  receives no packets (RX counter stays 0; ARP/DHCP/DNS all time out),
  so the guest has no network peer. The engine's TLS/QUIC/HTTP paths are
  proven on the host instead (see above). The daemon's TLS path is the
  same code.
- **Migration of shell HTTPS / ZYRIX to the service**: intentionally not
  started; the kernel TLS implementation is only removed after the
  service is deployable and proven (per the migration rule).
- **Residual SMP stall (open)**: while a Ring 3 task sleeps in a
  syscall, an intermittent (≈1 in 4 runs) stall where the task is not
  scheduled again was observed under QEMU with 4 CPUs. A related
  scheduler race (a task resumed on another CPU while still executing)
  was found and fixed in `src/kernel/task.rs` (no kernel panics in 11
  runs afterwards), but the stall itself is not yet fully diagnosed.
  Single-CPU runs never showed it.

## Security notes

- The service never trusts caller-supplied identity: `Caller` is stamped
  by the kernel on IPC delivery; requests cannot carry it.
- Session isolation is enforced on every operation (connect is the only
  op that creates ownership; HTTP/close/info require the owner).
- TLS session keys live inside the engine; the service protocol exposes
  only opaque session ids, never key material.
- All parsers are bounded and fail closed; fuzz-style malformed tests
  are part of the suite.
- Raw socket access remains capability-controlled in the kernel
  (`PURPLE_CAP_RAW_NET`), Voidgate evaluates every raw send/recv, and
  Ring 3 `socket(2)` now requires the same capability.
