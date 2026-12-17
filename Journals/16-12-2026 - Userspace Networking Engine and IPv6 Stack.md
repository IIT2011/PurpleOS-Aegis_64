# Userspace networking engine + IPv6 stack

Date: 2026-12-16. No commits (owner rule).

## Built

- **`purple-net`** (`sdk/aegis-sdk/libraries/purple-net/`): userspace
  networking engine with no kernel dependencies (caller supplies
  `Transport` bytes and a `Platform`: RNG, clock, authenticated roots).
  The existing kernel TLS 1.3 client (tls.rs/tls_prim.rs/sha512/
  sha256/rsa/zyrix-sha256, ~4k lines) was ported with only platform
  touchpoints replaced; HTTP/1.1, WebSocket (WS/WSS), HPACK and an
  HTTP/2 client were added; `service/` provides PNET request framing,
  kernel-stamped caller identity, session ownership, and quotas.
- **TLS 1.2** (`net::tls12`): ECDHE_RSA/ECDSA with
  CHACHA20_POLY1305_SHA256 (RFC 7905), x25519, extended master
  secret, reusing the same certificate parser/chain validator.
  Debugging the handshake found a real transcript bug
  (ServerHelloDone was dropped from the transcript because the read
  loop broke before appending) via an independent Python server
  oracle (pure-Python x25519/ChaCha20-Poly1305 validated against RFC
  7748/8439 vectors).
- **IPv6 kernel core**: `ipv6.rs` (parse/build, bounded extension
  walk, fragment/ESP fail-closed, pseudo-header checksum), `icmpv6.rs`
  (echo, NS/NA, RA), `ndp.rs` (bounded neighbor cache, SLAAC,
  link-local EUI-64), dispatch in `net/mod.rs`, `ping6` +
  `ipv6config` shell commands (cmd.dtbase records), DNS AAAA
  (`resolve_aaaa_auto`), Voidgate POSTROUTE/POSTROUTE IPv6 funnel
  (family=6; first 4 address bytes due to the frozen PacketCtx ABI).

## Verified (actually run)

- `purple-net`: 58 tests pass (crypto vectors, real TLS 1.3 + TLS 1.2
  handshakes against OpenSSL with a generated CA, hostname/CA negative
  cases, WebSocket echo, HPACK RFC 7541 Appendix C vectors, HTTP/2
  scripted-server flows, malformed inputs, service ownership/quotas).
- Kernel: `cargo check` clean (default features). QEMU signed boot:
  `ipv6config fec0::15/64 fec0::2` applied; `ping6 fec0::15` reply;
  `ping6 fec0::2` / `fec0::3` fail with "neighbor unreachable" because
  this QEMU slirp build did not answer NS/RS (documented, not a
  false success).

## Not implemented

QUIC/HTTP/3, AES-GCM TLS 1.2 suites (no AES in tree), IPv6 UDP/TCP
delivery and dual-stack sockets, a deployable Ring-3 networking daemon
(GUI-ABI apps have no socket/channel access; app publisher keys are
absent), and migration of shell/ZYRIX off kernel TLS (kernel TLS stays
until the service is deployable).
