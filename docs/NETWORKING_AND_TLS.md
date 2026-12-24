# Purple OS Networking and TLS — complete reference

Status: current as of 2026-12-24. Code: `src/net/` (pure Rust, no_std),
`src/crypto/` (RSA/SHA-256/SHA-512 primitives), `src/drivers/rtl8139.rs`
(compiled-in NIC fallback), the genuine APDRV NIC modules
(`drivers-modules/e1000/`, `drivers-modules/rtl8139/`,
`drivers-modules/virtio-net/`), and the Voidgate service dispatch
(`src/kernel/sys_services.rs`). Companion docs:
`docs/USERSPACE_NETWORKING.md`, `docs/DRIVER_ABI.md`,
`docs/VOIDGATE_FIREWALL_DESIGN.md`, `docs/SYSTEM_OVERVIEW.md` §7.

## 1. Stack layout

| Layer | File(s) | Role |
|---|---|---|
| NIC selection / dispatch | `src/net/mod.rs` | `poll()`, `process_packet()`, `send_raw()`, stats, static config (`configure`/`set_config`), loopback accounting |
| Ethernet II | `src/net/eth.rs` | framing, EtherType demux (`0x0800` IPv4, `0x0806` ARP), MTU 1500 |
| ARP | `src/net/arp.rs` | cache, request generation, reply handling |
| IPv4 | `src/net/ipv4.rs` | header parse/build, checksum, routing decision |
| ICMP | `src/net/icmp.rs` | echo request/reply; backs the shell `ping` (`net::ping`) |
| UDP | `src/net/udp.rs` | datagrams; backs DNS/DHCP and the socket syscall path |
| TCP | `src/net/tcp.rs` | datagram-style send/recv **plus** session streams (below) |
| Sockets | `src/net/socket.rs` | in-kernel socket table behind POSIX socket syscalls; AF_INET and dual-stack AF_INET6 (v4-mapped), loopback IPC, `SCM_RIGHTS` |
| DHCP | `src/net/dhcp.rs` | client: `discover_and_acquire() -> DhcpLease`, `last_lease()` |
| IPv6 | `src/net/ipv6.rs`, `icmpv6.rs`, `ndp.rs`, `src/net/addr.rs` | header/extension parsing, ICMPv6 echo, ND (NS/NA), RA + SLAAC, `ping6`, DNS AAAA, UDP/TCP over IPv6, dual-stack sockets (`sock6` self-test) |
| DNS | `src/net/dns.rs` | `resolve(host, server)`, `resolve_auto(host)` |
| HTTP | `src/net/http.rs` | plaintext `http_get()` — kernel-internal tooling only (see §5) |
| TLS 1.3 client | `src/net/tls.rs`, `src/net/tls_prim.rs`, `src/net/sha512.rs` | HTTPS client (§3) |
| HTTPS roots | `src/net/https_roots.rs` | AegisDetect-authenticated root bundle accessor |
| Internet time (SNTP) | `src/net/sntp.rs` | NTP client disciplining the wall clock (TLS validity); RTC fallback before first sync |
| Voidgate dispatch | `src/kernel/sys_services.rs` | Hook dispatch into the signed engine module; emergency posture until READY (engine: `services-modules/voidgate/`). All IPv4 hooks (`mod.rs`, `dhcp.rs`, `dns.rs`, `sntp.rs`, `socket.rs`, `tcp.rs`) set `ctx.family = 4` consistently so conntrack pairs inbound replies with outbound flows. |
| Firewall | signed `voidgate.core` service (`/System/Services/Voidgate/`) via `sys_services` dispatch | VOIDGATE engine (design: `docs/VOIDGATE_FIREWALL_DESIGN.md`); legacy compiled-in `firewall.rs` deleted 2026-12-16 |

Configuration is static IPv4 plus optional DHCP lease (`set_config` /
`configure`); the shell `ip`/`network` commands (registered only in
`/System/CLI/cmd.dtbase`, per `AGENTS.md`) display and change it at runtime.

## 2. NIC selection order

1. A **bound APDRV network module** exporting all four net operations
   (`net_send/net_recv/net_mac/net_ready`, ABI v2+) — returned by
   `apdrv::net_ops()`. Requires `bound_devices > 0`, i.e. the module's
   `probe` returned 0 for a real PCI device. Intel e1000 (8086:100E/
   100F/10D3), RTL8139 and virtio-net are genuine modules today; they
   are preferred over compiled-in code when bound.
2. The **compiled-in NIC** drivers (`src/drivers/{rtl8139,e1000e,ne2k,pcnet}.rs`) as
   fallback.
3. No NIC: loopback-only internal tests still run; off-host traffic fails.

GUI apps reach the network only through the Purple raw-net ABI
(`src/kernel/purple_abi.rs`), which dispatches through the same
module-first helpers (`module_net()`, `nic_is_module()`, `nic_ready()` in
`src/net/mod.rs`); there is no socket syscall shortcut for GUI bundles.

## 3. TCP streams API

`src/net/tcp.rs` exposes connection-oriented sessions on top of the
existing TCP packet machinery:

- `MAX_TCP_SESSIONS = 4` concurrent sessions; `TcpStream` is an opaque
  handle into the session table.
- `stream_connect(...)` — active open (SYN/SYN-ACK/ACK, ACK-number and
  sequence tracking, retransmit of unacked data on the packet path).
- `stream_send(h, data) -> Result<usize, &'static str>`
- `stream_recv(h, out, timeout_ms) -> Result<usize, &'static str>` —
  0 with `is_eof` means orderly FIN shutdown.
- `stream_is_eof(h)`, `stream_close(h)` — FIN/teardown, session slot freed.

The datagram-style `tcp_send`/`tcp_recv` path used by the raw-net ABI is
unchanged; streams are layered beside it, not a replacement.

## 4. TLS 1.3 client (V1 profile, fail-closed)

Implemented in `src/net/tls.rs` (kernel/certificate-signature side) and
`src/net/tls_prim.rs` (pure, host-testable primitives: X.509 parsing,
hostname matching, HKDF-SHA-256, ChaCha20-Poly1305 record layer,
X25519). Public entry points: `https_get`, `https_get_accept`,
`https_get_vec` (vectored response assembly).

**V1 profile — deliberately narrow, every failure aborts (fail-closed):**

- Key exchange: **X25519 only**. No legacy RSA key transport, no DHE groups.
- Record cipher: **`TLS_CHACHA20_POLY1305_SHA256` only** (HKDF-SHA-256,
  SHA-256 transcript). No AES-GCM, no TLS 1.2 fallback.
- Certificates: RSA-2048/4096 chains signed with SHA-256 (PKCS#1 v1.5
  chain signatures; `CertificateVerify` PKCS#1 v1.5 or PSS-SHA-256), and
  ECDSA chains are supported. Other key sizes/algorithms are rejected —
  never downgraded.
- Chain validation terminates at the **AegisDetect-authenticated roots
  bundle** (`/System/Network/https-roots.pem` + `.sig`, staged only with
  `--https-roots`; accessor in `https_roots.rs`). There is no built-in
  public-CA fallback and no unauthenticated mode.
- SAN hostname verification against the requested host, SNI sent,
  validity window checked against the kernel wall clock disciplined by
  SNTP internet time (`src/net/sntp.rs`; servers time.google.com /
  pool.ntp.org / time.cloudflare.com, hourly resync; offset sanity-capped
  at 5 years; raw RTC until first reply — logged once).
- The pinned public CA bundle is `assets/tls/mozilla-ca.pem`
  (113 Mozilla roots via curl.se, SHA-256 in `assets/tls/SHA256SUMS`,
  validated + staged to `build/https-roots.pem` by
  `scripts/stage_https_roots.py`). The signed pipeline Creator-signs it
  (domain `PurpleOS/HTTPS-ROOTS/v1\0`) and stages it with
  `mkaegisfs_disk --https-roots` automatically.
- Record I/O bounded (`MAX_RECORD = 18432 + 2048`, 500 ms I/O timeout);
  oversized or malformed records abort the connection.
- **No plaintext HTTP path exists in the TLS module.** Any handshake,
  chain, hostname, or validity failure aborts; callers cannot retry over HTTP.

TLS authenticates the *endpoint only*. Package trust is a separate axis:
ZYRIX/repository trust still flows through AegisDetect
(`verify_application`, `verify_repo_index`) — a valid TLS connection
never grants package trust by itself.

`src/net/sha512.rs` provides SHA-512 for the crypto surface that needs
it (ECDSA P-384 signature hashing paths and general kernel use);
SHA-256 remains in `src/crypto/sha256.rs` / `src/zyrix/sha256.rs`.

## 5. Plaintext HTTP

`src/net/http.rs::http_get` exists for kernel-internal diagnostics and
offline tooling against explicitly addressed hosts. It is **not** used
by ZYRIX repository fetches (https-only, enforced in the coordinator)
and must not be treated as a secure transport: it provides no peer
authentication and no confidentiality. New code that moves package or
user data must use the TLS client above.

## 6. Userspace networking engine (`purple-net`)

Ring-3 apps get the full engine in
`sdk/aegis-sdk/libraries/purple-net/`: TLS 1.2/1.3, HTTP/1.1, HTTP/2 +
HPACK, HTTP/3 + QPACK, QUIC v1, WebSocket, and a `PNET` service core
with framing, caller identity, session ownership and quotas. The
`netd` example daemon (`sdk/aegis-sdk/examples/netd/`) runs on it over
POSIX sockets and listens on `127.0.0.1:7777`; the shell
`netget <https-url>` is its client. Ring-3 callers need the bundle
`NETWORK` capability (0x08 → `PURPLE_CAP_RAW_NET`). Status, tests and
remaining blockers: `docs/USERSPACE_NETWORKING.md`.

## 7. Known limitations

- Static IPv4 by default; DHCP is a client acquisition path, not a
  managed lease lifecycle (no renewal daemon).
- IPv6: static/Router-Advertisement configuration, ICMPv6 and UDP/TCP
  over v6 are implemented; neighbor discovery against QEMU slirp is
  unverified (this slirp build answers neither NS nor RS), so runtime v6
  proof is limited to configuration, self-ping and loopback sockets.
  There is no IPv6 DHCP client.
- TCP is a bounded in-kernel implementation (4 stream sessions);
  congestion control is intentionally minimal for the LAN/test profile.
- The socket layer is dual-stack: an AF_INET6 socket accepts IPv4
  destinations as v4-mapped addresses (`::ffff:a.b.c.d`); AF_INET
  sockets reject IPv6 sockaddrs. `sock6` runs the in-guest self-test.
- TLS V1 profile is single-cipher/single-KEX by design (see §4);
  interoperability with servers requiring other suites will fail closed.
- Genuine NIC module RX/TX end-to-end proof (Creator-signed QEMU run)
  is still pending for e1000/RTL8139/virtio-net. The QEMU e1000 module
  path has historically received zero packets (RX=0), so in-guest HTTPS
  from `netd` to a real peer is not yet demonstrated; host-side
  `purple-net` TLS/QUIC tests cover the engine itself. `virtio-net`
  probes, reads its MAC and takes an MSI-X vector in QEMU
  (`scripts/test_qemu_virtio_drivers.py`) but its RX/TX data path is
  unverified. See `docs/DRIVER_ABI.md` and `STATUS.md`.
- **Wi-Fi & Bluetooth skeletons (2026-12-25):** `src/drivers/wlan.rs`
  provides the `wlan` facade (`wlan_register`/`wlan_unregister`,
  `PurpleDetect` PCI scan, `show_network()` listing, and fail-closed
  VoidGate `POSTROUTE` TX gating). `build/drivers_apdrv/WiFi.apdrvb`
  holds 90 unsigned modules (39 Intel + 17 Killer + 34 Realtek), and
  `drivers-modules/{btintel,btrtl}/` hold 32 unsigned USB Bluetooth
  skeletons (19 Intel `0x8087` + 13 Realtek `0x0BDA`) wired into
  `PurpleDetect` and `AegisDetect`. QEMU 7.2.22 has no emulated Wi-Fi
  hardware, so neither wireless nor Bluetooth data paths are
  runtime-verified yet.
