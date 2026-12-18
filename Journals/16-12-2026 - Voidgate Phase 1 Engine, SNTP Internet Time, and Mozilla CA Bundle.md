# Voidgate Phase 1 — engine built, SNTP internet time, Mozilla CA bundle

Date: 2026-12-16. Design: `docs/VOIDGATE_FIREWALL_DESIGN.md` (frozen).
No commits were made for this work (owner rule: commit/push only on
explicit instruction).

## What was built

- **Kernel plumbing only** (`src/kernel/sys_services.rs`): generic
  `.apsvc` loader (bounds/overlap/CRC/W^X/relocations mirroring the
  APDRV loader), named service registry, hook dispatch
  (LOCAL_IN/OUT, POSTROUTE, BOOTSTRAP/DHCP, ARP) at every bypass site
  (sockets, TCP segment send, DNS exchange, `send_raw`, raw-net recv),
  fixed emergency posture until READY, Category-12 syscall stubs
  `0x10C0..0x10CD` gated by new `PURPLE_CAP_NET_ADMIN` (1<<7), shell
  `ring0:voidgate` binding via cmd.dtbase target (per `AGENTS.md`;
  `voidgate` + `firewall` records added to the generator, signed
  dtbase regenerated at signed-build time). Legacy compiled-in
  `src/net/firewall.rs` deleted. AegisDetect gained the
  domain-separated `verify_service_module` (`PurpleOS/VOIDGATE-SERVICE/v1`).
- **Engine** (`services-modules/voidgate/`): logic crates
  (`vg-policy`, `vg-conntrack`, `vg-ratelimit`, `vg-logging`,
  `vg-persist`, `vg-core`, plus Phase-4/5 logic crates) composed into
  ONE loadable module `vg-engine` (`voidgate.core`) — recorded
  deviation from the 13-service split: the kernel registry passes
  untyped ops pointers with no inter-module symbol binding.
  The module runs the D.1 self-test battery, loads A/B hash-chained
  VOIDGATE1 policy (desktop seed on first boot), implements all
  Category-12 control ops + shell text, persists via kernel-heap
  allocator imports (`vg_alloc/vg_dealloc`), and flips READY only
  after self-test + registration succeed.
- **Packaging** (`scripts/build_voidgate_services.py --all`):
  rustc-linked staticlib → `ld.lld -r --gc-sections` merge → `.apsvc`
  container (verified against the kernel loader contract: magic,
  CRC32, regions, entries, imports = the 9 kernel service symbols).
  Unsigned staging tree at `build/services_voidgate/` (module +
  5 profiles + schemas + license + signed-ready manifest).
- **Image pipeline**: `mkaegisfs_disk --voidgate-services` stages
  `/System/Services/Voidgate/`; mutable `policy-a/b` slots are
  excluded from `components.manifest` (self-verifying). The signed
  pipeline (`scripts/purpleos-aegis64`) builds+signs Voidgate and
  passes the tree automatically. AegisFS v4 path limit (55 chars)
  respected by staged filenames.
- **Internet time**: `src/net/sntp.rs` SNTP client (3 servers, hourly
  resync, sanity cap) disciplining the clock used by TLS validity
  checks; RTC fallback until first sync, logged once.
- **CA bundle**: `assets/tls/mozilla-ca.pem` (113 Mozilla roots,
  pinned SHA-256), staged via `scripts/stage_https_roots.py` to
  `build/https-roots.pem`; signed pipeline Creator-signs it
  (domain `PurpleOS/HTTPS-ROOTS/v1`) — no unauthenticated fallback.

## Verification (actually run)

- Workspace unit tests: **39 passed, 0 failed**
  (`cargo test` in `services-modules/voidgate/`).
- Kernel `cargo check --target x86_64-unknown-none`: pass, both
  default and `--features signed-components`.
- `.apsvc` container re-parsed independently: header/CRC/regions/
  reloc bounds all satisfy the loader contract; size 143,400 bytes.
- `mkaegisfs_disk` smoke build with `--voidgate-services` +
  `--https-roots`: image builds; Voidgate tree, manifest, and CA
  bundle paths present in the image.

## Trust-root rotation + signed QEMU proof (2026-12-16, later)

- The original Creator private key was **lost by the owner**. With
  owner approval the trust root was rotated: `CREATOR_RSA_MODULUS`
  in `src/crypto/creator.rs` now holds the owner-supplied replacement
  key (`keys/dev-key.pem`, gitignored, passphrase via env only). The
  UEFI loader compiles the same constant, so one edit rotates both.
  All components were re-signed with the new key: kernel + EFI loader,
  APDRV bundles (9 loaded / 0 failed at boot), `cmd.dtbase` (179
  commands, incl. `voidgate`/`firewall`), `trust.policy`, Voidgate
  module + manifest + profiles, HTTPS roots, components manifest.
  Every signature was independently verified (PKCS#1 v1.5/SHA-256
  reconstruction under the new modulus) before packaging.
- **Signed UEFI/QEMU boot proven** (OVMF, e1000 + slirp user-net):
  `Voidgate: 1 loaded / 0 skipped / 0 failed`, HTTPS CA bundle
  authenticated, `voidgate: READY` (desktop), DHCP lease
  10.0.2.15/24 via the BOOTSTRAP path, ping reply (ICMP conntrack
  identifier pairing), DNS resolution, **SNTP synchronized**
  (offset +2s vs QEMU RTC), `httpget http://example.com/` → 200
  through the engine, `voidgate profile lockdown` → httpget
  `blocked by voidgate`, back to desktop + `voidgate save` persisted.
- Bugs found by the boot test and fixed: manifest parser rejected
  the packager's `phase` field; SNTP `receive` parsed NTP at the IP
  payload offset instead of stripping the UDP header; ping TX now
  dispatches LOCAL_OUT (creates the ICMP conntrack flow) and the
  inbound gate sets the ICMP identifier as pseudo-port; shell
  `ring0:dhcp/httpget/netstat/route/date/time` targets bound to their
  existing handlers (were dtbase records with no dispatch arm).
- Phase-4 (`vg-dnsfilter`, `vg-appolicy`) and Phase-5 (`vg-ebpf`)
  crates are host-tested logic only: not composed into the shipped
  module, `OP_PROMPT_OP` returns `-ENOSYS`.
- HTTPS *fetch* from the shell has no command yet (`httpget` is
  plaintext-only by design); TLS chain validation is proven at the
  trust layer (bundle authenticated at boot) but no shell HTTPS
  command exercises a live TLS handshake.
- No browsers were added; this is the network stack only.

## HTTPS shell command + trust-root conflict resolution (2026-12-16, later)

- **Why HTTPS "didn't work" from the shell:** there was no HTTPS
  command. `httpget`/`curl` route to `net/http.rs`, whose URL parser
  rejects `https://` ("Only plain http:// URLs supported natively").
  The kernel TLS 1.3 client existed all along but was only reachable
  via ZYRIX downloads. Fixed by adding the `httpsget` dtbase record
  (`ring0:httpsget`) + shell handler over `tls::https_get_vec`
  (Mozilla-bundle chain validation, SNTP-disciplined validity,
  fail-closed). Live QEMU results: `api.github.com` ✓ (2396 B),
  `www.google.com` ✓ (92,566 B), `example.com` ✓ (577 B; one earlier
  Cloudflare reset was transient — succeeded on retry and with
  OpenSSL using identical parameters from the host).
  `cloudflare.com` homepage: handshake/cert verify ✓ but body
  exceeds the original 256 KiB shell cap (raised to 1 MiB); full
  ~1 MiB transfer over the emulated link did not finish inside the
  90 s test window — large-transfer completion unverified.
- **Concurrent-session trust conflict:** at 07:08 a concurrent
  session rotated the modulus to an unknown key (9d224ba6…, private
  half not on disk) and re-signed only `cmd.dtbase`, leaving the
  tree inconsistent/unbootable. Owner ruled 2026-12-16: **dev-key
  (c2a44fce…) is authoritative**. Modulus reverted, dtbase/kernel
  re-signed, signed boot + HTTPS re-verified.

## Modern-protocol matrix (2026-12-16, signed QEMU boot, slirp)

Live-proven through the engine: DHCPv4 lease, ARP, ICMP echo to LAN
gateway and to internet 1.1.1.1 (40 ms), DNS A resolution, SNTP sync,
HTTP/1.1 (`http://example.com/` 932 B), HTTPS/TLS 1.3 to
`api.github.com` (2,396 B), `www.google.com` (92,566 B),
`example.com` (577 B), `www.mozilla.org` (48,533 B), DoH JSON API
`dns.google/resolve` (full Answer section), and
`en.wikipedia.org/wiki/Main_Page` (266,987 B) after raising the TLS
client header cap 8 KiB -> 64 KiB (Wikimedia sends >8 KiB headers).

Not implemented (by design/profile): HTTP/2 (ALPN advertises
http/1.1 only; tested servers all fall back), HTTP/3/QUIC, WebSocket,
IPv6 (stack is IPv4-only), TLS 1.2 / AES-GCM suites (TLS 1.3
CHACHA20-POLY1305 only). Shell `httpsget` caps bodies at 1 MiB;
`cloudflare.com` homepage handshake verifies but the full ~1 MiB
transfer did not finish inside the emulated test window.
