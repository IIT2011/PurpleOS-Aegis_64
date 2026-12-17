# purple-net

Purple OS userspace networking engine: TLS 1.3, HTTP/1.1, and WebSocket
over a caller-supplied transport, plus the service-session core for a
Ring-3 networking daemon.

No kernel dependencies: the host provides a `Transport` (bytes) and a
`Platform` (entropy, clock, authenticated CA bundle).

```rust
use purple_net::{net::tls, platform::Platform, transport::Transport};

// transport: your TCP stream (Ring 3 POSIX socket or a test double)
// platform:  RNG + SNTP-disciplined clock + AegisDetect-verified roots
let body = tls::https_get_vec(
    "example.com", 443, "/", 1 << 20, 30_000,
    &mut platform, &mut connector,
)?;
```

## Layering

| Module | Contents |
|---|---|
| `transport` | `Transport` trait, `MemoryTransport` for tests |
| `platform` | `Platform` trait (RNG, unix time, monotonic ms, roots) |
| `net::tls` | TLS 1.3 client (ported from the Aegis64 kernel), HTTPS GET |
| `http` | HTTP/1.1 request building + bounded response parsing |
| `ws` | WebSocket handshake, frame codec, text roundtrip (WS/WSS) |
| `service` | `PNET` request framing, caller identity, session ownership, quotas |
| `crypto`, `zyrix`, `net::sha512` | crypto primitives used by TLS |

## Tests

```sh
cargo test
```

40 tests: crypto vectors, real TLS 1.3 handshakes against a local
OpenSSL server with a generated CA, negative certificate cases,
WebSocket echo, HTTP parsing, malformed/hostile inputs, and service
ownership/quota enforcement.
