# VOIDGATE — Firewall Architecture & Structure

> **2026-12-16 (hardening revision):** Architecture is **complete and
> frozen** — see Appendix D for this revision's hardening amendments
> and Appendix E for the frozen-constant checklist.
>
> **Implementation update (2026-12-16, Phase 1 built):** the legacy
> compiled-in filter `src/net/firewall.rs` is **deleted**. Kernel
> plumbing (`src/kernel/sys_services.rs`: `.apsvc` loader, registry,
> hook dispatch at every §32 site, emergency posture, Category-12
> stubs `0x10C0..0x10CD` gated by `PURPLE_CAP_NET_ADMIN`, shell
> `ring0:voidgate` binding) and the engine (`services-modules/voidgate/`,
> packaged by `scripts/build_voidgate_services.py --all`, staged by
> `build/mkaegisfs_disk --voidgate-services` in the signed pipeline) are
> implemented and host-tested (39 unit tests). **Recorded deviation:**
> the Phase-1 logic crates are composed into ONE loadable module
> (`vg-engine`, registry name `voidgate.core`) instead of 13 separate
> `.apsvc` files — the kernel registry passes untyped ops pointers with
> no inter-module symbol binding, so typed cross-service calls are
> impossible without a shared ABI redesign (see `vg-engine` module
> docs). The separate crates remain the unit-tested logic source.
> > Phase-4/5 crates (`vg-dnsfilter`, `vg-appolicy`, `vg-ebpf`) are
> logic-tested but not yet composed/staged. **Signed boot proven
> 2026-12-16:** the original Creator key was lost and the trust root
> rotated to the owner's replacement key (modulus in
> `src/crypto/creator.rs`); full re-sign + UEFI/QEMU connectivity
> test passed (see journal).
> The `voidgate`/`firewall` cmd.dtbase records exist in the generator;
> the signed `cmd.dtbase` is regenerated at signed-build time.
>
> **Audit patch (2026-12-17):** an adversarial review of the shipped
> Phase-1 tree was fixed in code (architecture unchanged): strict
> `VOIDGATE1` decoding (duplicate keys, incomplete rule blocks, short
> CIDRs and bad value grammars are rejected); the A/B hash chain is now
> enforced (an unchained pair is rejected and falls back to the signed
> desktop profile); profiles are actually read from `profiles/*.rules`
> and AegisDetect-verified with the `VOIDGATE-PROFILE` domain (a file
> that fails verification is poisoned by name, never replaced by the
> built-in copy); policy slots live at the documented
> `policy/voidgate.rules.{a,b}` paths; log drain is consume-after-copy
> (D.7) with a ring-generation race guard; the ICMP-error limiter and
> outbound martian check are applied; conntrack pre-allocates its table
> and evicts expired/Closing flows first; the loader hash-checks every
> manifest entry, rejects unlisted modules, validates manifest roles/
> duplicates/load order, enforces the service ABI at registration and
> halts when required services do not reach READY; raw
> `SYS_PURPLE_NET_SEND_RAW` frames are evaluated at LOCAL_OUT (ARP via
> the ARP hook); ICMP auto-replies and DHCP client sends pass LOCAL_OUT
> (the emergency posture allows pre-bind DHCP only); non-IP ethertypes
> are counted; the service ops table is canonicalized in
> `voidgate-abi` with kernel-side size asserts; and IPv6 neighbour-cache
> inserts require a pending solicitation with hop limit 255. **Still
> open (recorded):** the single combined `voidgate.core` module (above),
> per-rule log rates and hit counters, the RX raw-tap redesign
> (§20/§32#11), and the Phase 4/5 services. Host tests: 42 passing;
> kernel check and the bare-metal service build are green.

| Field | Value |
|---|---|
| Name | **voidgate** (display name "Voidgate") |
| Document | `docs/VOIDGATE_FIREWALL_DESIGN.md` |
| Status | **Phase 1 implemented (2026-12-16): kernel plumbing + combined `voidgate.core` engine module built, host-tested (39 tests), Creator-signed, image-staged, and QEMU-boot-proven 2026-12-16 after rotating the lost Creator key to the owner's replacement key.** Architecture remains frozen; the one recorded deviation (combined module vs 13 services) is documented above and in `vg-engine`. Deviations require updating this document in the same change. |
| System | Purple OS / Aegis64 (`x86_64-unknown-none`, pure `no_std` Rust, monolithic kernel) |
| **Placement (hard requirement)** | **The whole firewall must not be compiled/embedded in the kernel.** No voidgate rules, profiles, conntrack, policy, persistence, logging, or evaluator code is built into the kernel image. Voidgate is a **massive engine made of numerous independent system services**, stored on disk under **`/System/Services/Voidgate/`**, verified by the kernel trust handler **AegisDetect**, and loaded at boot like signed driver modules. The kernel keeps only generic platform plumbing (service loader, hook registry/dispatch, syscall/shell delegation stubs, fail-safe emergency posture) — the same way it already keeps no NIC logic when an APDRV network module is bound |
| Replaces | `src/net/firewall.rs` (224-line compiled-in filter) — deleted from the kernel in implementation Phase 1, with no replacement filter code compiled in |
| Trust authority | **AegisDetect** (`src/security/aegis_detect.rs`) — sole trust root for every voidgate file (§21). Voidgate adds no parallel PKI |
| Companion | `docs/DRIVER_ABI.md` + `docs/APDRV_FORMAT_SPECIFICATION.md` + `docs/APDRVB_FORMAT_SPECIFICATION.md` (module container/loader precedent), `docs/APAPPLICATION_SPECIFICATION.md` (Ring-3 manager service), `docs/AEGIS64_USERSPACE_ABI.md` (syscall surface, to be updated), `docs/APP_REPOSITORY_SEPARATION.md` (GUI app home) |

> **Revision note (supersedes the first draft of this document):** the first draft placed a `src/net/voidgate/` module tree *inside* the kernel with compiled-in profiles. That is revoked. Everything below describes the out-of-kernel service engine. Where the old text said "compiled desktop profile", read "signed profile/policy files in `/System/Services/Voidgate/` loaded by the engine, with an emergency deny-inbound posture in the kernel hook dispatch before the engine is READY" (§6.3, §18, §21).

---

## Table of contents

1. Purpose, name, and one-paragraph definition
2. Scope and explicit non-scope
3. Current state audit (what exists, with file references)
4. Design principles
5. Threat model and trust boundaries
6. High-level architecture — kernel plumbing vs. voidgate engine
7. Hook model — where packets are judged
8. Packet context (`PacketCtx`) — the single evaluation input
9. **Service engine structure — `/System/Services/Voidgate/` (exact file tree)**
10. **`voidgate-*.apsvc` container format and kernel service ABI**
11. Core data model, field by field (and which service file owns each)
12. Rule matching semantics (exact order)
13. Actions and verdicts (exact semantics)
14. Chains, implicit chain, and default policy
15. Connection tracking (conntrack) — state machines and timeouts
16. Packet validation and martian rules
17. Rate limiting
18. Profiles — signed preset **files**, not compiled code
19. Per-user and per-app attribution
20. Raw-network handling
21. **AegisDetect coordination — verification of every voidgate file**
22. eBPF integration contract (Phase 5)
23. Persistence format (`VOIDGATE1`), file layout, boot loading, rollback
24. Syscall ABI (Purple native, Category 12 — kernel delegation stubs)
25. Capability model
26. AegisShell CLI grammar (exact)
27. Desktop GUI and the Ring-3 manager service
28. Logging, audit, events, and health integration
29. Concurrency, SMP, and lock ordering
30. Memory and performance budget (kernel image vs. engine modules)
31. Failure modes — fail-closed matrix (incl. engine missing/corrupt)
32. Bypass-closure checklist (every send/receive path)
33. Extensibility: IPv6, forwarding, NAT (designed-for, not claimed)
34. Migration from `firewall.rs`
35. File-by-file change inventory (kernel / services / build / docs)
36. Testing architecture
37. Phased implementation plan with exit gates
38. Decisions taken in this design (and open questions)
39. Glossary
40. Appendix A — packet walks (worked examples)
41. Appendix B — limits and constants summary
42. Appendix C — naming conventions
43. Appendix D — Hardening amendments (2026-12-16)
44. Appendix E — Frozen constants checklist

---

## 1. Purpose, name, and one-paragraph definition

**Voidgate is the firewall of Purple OS / Aegis64, implemented as a signed system-service engine stored in `/System/Services/Voidgate/` — not as code compiled into the kernel.** It is a stateful IPv4 packet filter with connection tracking, per-user/per-app outbound policy, rate-limited drop logging, signed preset profiles and persistent policy files, a Purple-native syscall control plane, an AegisShell `voidgate` command, and (in a later phase) a desktop settings UI plus a small Ring-3 manager service for app prompts.

The engine is **numerous files**, not one file: a dozen independently-built, independently-signed kernel service modules (`.apsvc`), signed profile/policy/schema data files, a signed load manifest, and (Phase 4) one system-scope application bundle. Each module does one job (§9.3) and registers its operations with the kernel service registry at boot; the core module composes them into the evaluator. Removing, replacing, or updating any single service file restages the disk image — **no kernel rebuild** — exactly like swapping a driver in `/System/Drivers/` today. **Phase-1 recorded deviation:** the logic crates currently ship composed into one loadable module, `vg-engine` (registry name `voidgate.core`), because the kernel registry passes untyped ops pointers with no inter-module symbol binding; the multi-module layout below remains the design target and the separate crates remain the unit-tested logic source.

The kernel's share is deliberately minimal and generic: the system-service loader (sibling of the APDRV loader), AegisDetect verification, a hook-operation registry, packet-path call sites that dispatch through registered operations, and syscall/shell delegation stubs. If no voidgate engine is present, those call sites fall back to a fixed emergency posture (§6.3) — deny inbound, essentially everything else denied except DHCP bootstrap — which contains **no policy, no rules, and no voidgate logic**; it is the loader's fail-safe, comparable to the network stack running without a bound NIC module.

The name encodes the default denial behaviour: traffic that matches no ALLOW rule (or matches a DROP rule) is dropped silently into the void — **stealth DROP is the default verdict**, with explicit REJECT available per rule. "Gate" marks the single evaluator every packet passes.

Voidgate is a **host firewall for locally-originated and locally-destined traffic**. It is not a router firewall, not a NAT engine, and not a deep-packet-inspection product (see §2).

## 2. Scope and explicit non-scope

### 2.1 In scope

- Stateful IPv4 filtering of TCP, UDP, ICMP traffic on the local host, enforced by the voidgate engine modules loaded from `/System/Services/Voidgate/`.
- Hooks at link-layer ingress, local-in, local-out, boot-time DHCP, ARP, and a final egress sanity check (details §7), dispatched by the kernel to engine operations.
- First-match ordered rule lists per chain, with counters per rule.
- Connection tracking: NEW / ESTABLISHED / RELATED / INVALID state classification for TCP, UDP, ICMP echo.
- Implicit (non-removable) chain: martian drop, established/related allow, DHCP bootstrap, ICMP rate limit.
- Profiles as **signed files**: `desktop`, `server`, `lockdown`, `developer`, `off` (exact definitions §18).
- Per-owner outbound rules: uid, native `AppId`, system-service identity (§19).
- Rate limiting: per-rule log sampling, global log cap, ICMP-to-us limit, SYN-new-flow pressure handling (§17).
- Sampled drop logging (engine-owned ring), security-audit records for policy changes, kernel events for desktop notification (§28).
- Persistence: bounded `VOIDGATE1` policy files (A/B generations) under `/System/Services/Voidgate/policy/`, loaded at boot by the persist service, integrity-chained (§23); immutable engine/profile files Creator-signed and verified by AegisDetect (§21).
- Control plane: Purple syscalls Category 12 `0x10C0..0x10CF` (§24) implemented as thin kernel delegation stubs into engine operations; AegisShell `voidgate` command (§26) likewise delegating; desktop GUI in the sibling applications repository speaking only syscalls (§27).
- Optional Phase-5 eBPF NetFilter attachment (engine service `vg-ebpf.apsvc` driving the existing kernel verifier in `src/kernel/ebpf.rs`, §22).
- Optional Phase-4 DNS-name blocklist service (`vg-dnsfilter.apsvc`), explicitly labelled *L7-lite*, not DPI (§33.4).

### 2.2 Explicitly out of scope (not claimed anywhere in UI or docs)

- **Any voidgate code compiled into the kernel image.** This is a hard architectural constraint, not a preference (§4.1). Kernel changes are limited to the generic loader/registry/dispatch/delegation plumbing listed in §35.1. A reviewer must be able to grep `src/` for rule/profile/conntrack/policy logic and find none.
- **IPv6 firewall policy.** IPv6 code now exists in `src/net/` (`ipv6.rs`, `icmpv6.rs`, `ndp.rs`, dual-stack addressing), but Voidgate v1 is IPv4-only: kernel dispatch treats IPv6 ethertype `0x86DD` as non-IP and drops it, and the matcher design reserves an IPv6 variant (§33.1) that v1 rejects at validation. IPv6 firewall support arrives only with the §33.1 stack project.
- **Forwarding / routing.** The stack has no IP forwarding; `resolve_next_hop` (`src/net/mod.rs:74`) only distinguishes local-subnet vs default gateway. `FORWARD` hook is reserved, never evaluated in v1.
- **NAT / SNAT / DNAT / REDIRECT / port-forwarding.** No NAT exists in the stack. Hooks reserved for a future routing project (§33.2).
- **Deep packet inspection.** No payload inspection beyond TCP flags, ICMP type/code, packet length, ports, addresses, owner, state. TLS is encrypted; voidgate does not promise SNI/Host filtering.
- **Inbound TCP servers beyond what the stack supports.** `tcp::receive` matches only already-created client sessions; `socket.rs` `listen/accept` is loopback-peer only. Inbound server-port rules are correct/future-proof, but delivery depends on the TCP listener project. Tests mark this expected-pending (§36).
- **GeoIP databases.** Manual IP-sets/blocklists only in v1.
- **Runtime hot-replacement of engine modules.** Like APDRV today (no safe runtime unload, `docs/DRIVER_ABI.md`), voidgate modules load at boot only; updating a service = restage + reboot (§21.5). Policy *data* reloads at runtime; engine *code* does not.

## 3. Current state audit

Everything below was verified in the checkout at design time. These are the facts the design must fix, preserve, or route around.

### 3.1 The existing filter: `src/net/firewall.rs` (to be deleted from the kernel)

| Property | Actual behaviour | Location |
|---|---|---|
| Rule capacity | `MAX_FW_RULES = 32` | `firewall.rs:6` |
| Rule fields | `direction`, `proto`, `action`, one `ip`+`prefix_len`, one `port`, `hits` | `firewall.rs:30-39` |
| Protocols | Any / ICMP(1) / TCP(6) / UDP(17) | `firewall.rs:16-21` |
| Actions | Allow / Deny only | `firewall.rs:24-27` |
| IP matching | Inbound checks **source** IP, outbound checks **destination** IP; the other address is never matched | `firewall.rs:77-94` |
| Port matching | A non-zero rule port matches if it equals **either** source **or** destination port | `firewall.rs:95` |
| ICMP / TCP flags / state | Never examined; stateless | — |
| Order | Array order, first match wins, counters under lock | `firewall.rs:189-195` |
| Defaults | Inbound **Allow**, outbound **Allow** (fail-open) | `firewall.rs:113-114` |
| Rule APIs | `add_rule`, `remove_rule`, `set_enabled`, `set_default_policy` | `firewall.rs:124-174` |
| Rule API callers | **None.** No shell, syscall, or GUI can add a rule | grep-verified |
| Persistence / logging | None / counters only | — |

Defined defects to eliminate: (a) either-port matching, (b) single-address matching, (c) fail-open defaults, (d) unreachable rule API, (e) statelessness, (f) the filter being compiled into the kernel at all (new requirement, §2.2).

### 3.2 Current enforcement points

| Direction | Site | Notes |
|---|---|---|
| Inbound | `src/net/mod.rs:361-370` | After Ethernet dst-MAC, dst-IP, unicast-src checks; before L4 dispatch |
| Outbound | `src/net/socket.rs:262-271` (`send`), `:453-462` (`send_to`) | Returns `-EPERM` on deny |
| Stats only | `src/kernel/health.rs:126` | `ExtendedDiagnostics` placeholder `fw_*` fields |

### 3.3 Paths that bypass the current filter entirely

| Path | Location | Why it matters |
|---|---|---|
| TCP client exchange | `src/net/tcp.rs` (`tcp_exchange`, `stream_*`) | All real TCP (HTTP/TLS clients) bypasses `socket.rs` |
| Segment sender | `tcp.rs` `send_tcp_segment` | Single internal TCP TX funnel — ideal dispatch site |
| DNS exchange | `src/net/dns.rs` `exchange` | Bypasses socket layer; reply needs conntrack |
| DHCP send/receive | `src/net/dhcp.rs:67,155` | Receive dispatched **before** any filter and before IP is configured (`mod.rs:281-288`) |
| Ping | `src/net/mod.rs:461` + `SYS_PURPLE_NET_PING` | Builds frames directly |
| ICMP echo auto-reply | `src/net/mod.rs:411` | Direct `send_raw`, no outbound check |
| ARP replies | `src/net/mod.rs:311-336` | Direct `send_raw`; acceptance already pending-gated (`arp.rs:145`) |
| Raw syscalls | `purple_abi.rs:1862,1892` | Gated only by `PURPLE_CAP_RAW_NET`; RX reads NIC directly |
| Loopback peer sockets | `socket.rs` `peer_sid` paths | In-kernel copy, never a packet (§7.3 exempt by design) |
| APDRV NIC modules | `apdrv::net_ops()` (`apdrv.rs:1006`) | Reachable only via `net::send_raw`; no send export in `ksym.rs` today |

### 3.4 Stack and platform facts the design relies on

- **Parsers fail closed already:** IPv4 rejects fragments/bad version/bad checksum (`ipv4.rs:44-49`); TCP verifies transport checksum (`tcp.rs:24-29`); UDP verifies non-zero checksum (`udp.rs:14-27`); ICMP verifies checksum (`icmp.rs:18`). The engine counts these; it does not re-validate.
- **ARP is pending-gated:** replies cached only for outstanding requests (`arp.rs:145-163`). Preserve.
- **TCP client discipline:** SYN/RST seq validation (`tcp.rs:300-340`). Conntrack complements it; the engine is a classifier, not a second TCP.
- **One NIC in practice:** APDRV e1000 preferred, RTL8139 compiled fallback (`mod.rs:225-249`). Interface matcher has only `Any`/`Lo` meanings in v1 (§11).
- **Polling stack:** RX happens inside `poll()` loops from many contexts. Evaluation therefore runs in arbitrary task context; current-task identity is meaningless inbound (§19.3). **No engine lock may be held across `poll()`, `send_raw()`, VFS I/O, or sleeps** (§29).
- **Loadable-module platform already exists (the precedent voidgate follows):** APDRV v3 modules (240-byte header, W^X section mapping, relocations against `ksym`, `entry_init/fini/probe/ioctl`, ABI v2 `reserved` = ABI-major | capability-bits, RSA-2048 tail signature via `verify_driver`) staged as signed bundles in `/System/Drivers/*.apdrvb`, loaded at boot by `apdrv::load_matching_drivers()` (`apdrv.rs:232`), with named-export function tables consumed by the kernel (`net_ops()`, `apdrv.rs:966-1013`). Voidgate services reuse this container/loader machinery with a service type instead of a driver type (§10). Modules execute in Ring 0 with W^X; signing-key custody = kernel-code custody (existing warning, applies unchanged).
- **KSYM today:** fixed table of **24** symbols (`ksym.rs:97`): `kprintf, serial_write, pmm_alloc/free_frame, vmm_map_page, task_create/yield, pit_get_ticks, pci_enable_bus_mastering, aegisfs_sync, pci_find_bar0, mmio_map_range, dma_alloc/free_coherent, log_str, memcpy/memset/memmove, port_read/write_u8/16/32`. Several voidgate services need more (§10.5) — growing the table is a kernel change, listed in §35.1.
- **AegisDetect today** (`aegis_detect.rs`): Creator RSA-2048 anchor (`CREATOR_RSA_MODULUS`); `verify_driver` (512-hex-char RSA tail over all preceding bytes, `:220`); `verify_bundle_signature` for APDRVB (`:194`); `verify_control_file(path, purpose, payload)` with `<path>.sig` sidecar, domain-separated by a purpose tag (`:167`); `verify_repo_index` domain `PurpleOS/ZYRIX-REPO/v1\0` (`:207`); component manifest `/System/components.manifest` (≤16 KiB, lines `<sha256hex>␣␣<path>`, strictly sorted paths, verified in full by `verify_component_manifest`, `:49-112`); boot policy `enforce_boot_policy()` halts boot on manifest failure when a manifest exists or `signed-components` is set (`:28-47`); Ed25519 `verify_application` for `.apapplication` bundles against `trust.policy` (`:334-378`), with `SYSADMIN` capability only for `Scope::System` (`:371`). §21 builds every voidgate check on these primitives — voidgate adds **no** new cryptographic authority.
- **Identity available:** `Task { uid, gid, cap_mask, native: Option<NativeContext{capabilities, app_id}>, name[16], id, ppid }` (`task.rs:87-143`); `AppId` bounded string (`app_runtime.rs:20,78`). The engine stores only a 64-bit hash of `AppId` (§11.6) — the string itself never enters service modules.
- **Audit/events:** `crypto/audit.rs` ring of 128, kinds `1..=6` today; `kernel/events.rs` ring of 64, kinds as bits `1<<0..1<<7`. Voidgate appends values (§28); it does not redesign either.
- **Capability bits in use:** `0..=6` (`purple_abi.rs:155-161`); bit 7 free for `PURPLE_CAP_NET_ADMIN` (§25). Free syscall range `0x10C0..0x10CF` verified unused in `src/` (§24).
- **Boot order today:** storage + `enforce_boot_policy` + accounts/preferences (`main.rs:144-158`), `ksym::init()` (`:165`), `netdev`/`net::init()` (`:166-167`), APDRV (`:178`), interrupts enabled last (`:196`). §23.4 places service loading in this sequence.
- **Path database:** `/System/Services` is already a registered search path (`scripts/generate_path_dtbase.py:15`, `shell.rs:5161` shows `/System/Services/Compositor` as the service-daemon location precedent). `/System/Services/Voidgate/` fits existing conventions; no pathdb change needed beyond disk staging.
- **Duplicate SDK tree:** `sdk/aegis-sdk/devos/src/net/` mirrors kernel net files. It loses its `firewall.rs` copy in migration (§34); service sources live in the new top-level `services-modules/` tree (§9.4), not in the SDK mirror.

## 4. Design principles

1. **Zero voidgate code in the kernel image (hard constraint).** The kernel contains no voidgate rules, profiles, matcher, conntrack, policy store, persistence, log ring, or evaluator. Grep of `src/` at each phase gate must find only: the generic system-service loader/registry, hook dispatch call sites, delegation stubs, and the emergency fail-safe. Updating the firewall never requires a kernel rebuild — restage `/System/Services/Voidgate/`, reboot.
2. **AegisDetect is the sole trust authority.** Every engine file is verified before load (§21). No voidgate-specific trust root, no self-signed anything, no "skip verification" flag in release builds.
3. **Numerous small services, one composition.** Each `.apsvc` does one job (§9.3), registers operations in the kernel service registry, and is loaded in manifest order. The core evaluator is a composition of registered operations, not a monolith — a broken optional service degrades a feature; a broken required service stops READY (§31).
4. **Fail-closed at every layer.** Kernel emergency posture before READY (§6.3); engine deny-inbound defaults; load failures halt-or-degrade per §31 (never silently open); corrupt policy falls back A/B → signed desktop profile → bootstrap seed, never to allow-all.
5. **Single evaluator, many call sites.** One engine entry (`evaluate(hook, ctx)`) decides. Kernel call sites only build `PacketCtx` (§8) and translate verdicts. No policy logic in call sites, stubs, or the shell.
6. **Registry-mediated composition.** Services find each other only through the kernel registry (`svc_lookup`), never by hard-linked addresses. Registration carries an ABI version; mismatch fails that service's init (§10.4).
7. **Bounded everything.** Statically-sized tables inside service-module memory (§30); no allocation in the packet path; saturating counters; capped files everywhere, mirroring APDRV limits (module ≤1 MiB, manifest ≤16 KiB class limits).
8. **Policy changes auditable; packet drops sampled.** Mutations always audit-logged; drops enter a rate-limited engine log ring (§16, §28). A log flood must not become the DoS.
9. **Honest labelling.** UI/docs say "IPv4 host firewall, external service engine". No IPv6/NAT/forwarding/DPI claims until those stacks exist (§33).
10. **Testability by construction.** Pure matcher/conntrack logic lives in service crates testable host-side and via the engine's own `voidgate test` (§36.2), following the `posix test` precedent — plus disk-level tests that restage services without touching the kernel (§36.3).

## 5. Threat model and trust boundaries

### 5.1 Assets

- Host availability (boot, shell, desktop survive hostile LAN traffic and a broken engine).
- Confidentiality/integrity of outbound flows initiated by apps.
- Integrity of (a) engine code on disk, (b) live policy in engine memory, (c) policy files on disk.
- Boot integrity: a tampered engine must not load silently.
- Auditability: "why was this dropped?" answerable after the fact.

### 5.2 Adversaries

| Adversary | Capabilities | Countermeasure |
|---|---|---|
| Malicious/compromised LAN host | Arbitrary frames at any rate | Fail-closed parsers (existing), martian/fragment drops, deny-inbound default, ICMP/NEW-flow rate limits, bounded conntrack, no alloc in RX path, emergency posture covers pre-READY window |
| Malicious Ring-3 app | Crafted socket/raw syscalls, exfiltration attempts, outbound floods | Syscall stubs validate + copy into kernel-owned structs before delegating; engine owner checks; raw frames parsed and re-evaluated (§20); per-app rules + prompts (Phase 4) |
| Unprivileged local process | Read traffic metadata, flip policy, replace engine files | Metadata syscalls gated by `NET_ADMIN` (§25); engine files under `/System/…` writable only by privileged principals, and **any** replacement fails AegisDetect verification at next boot (RSA) or load (signature/manifest/hash); mutations audit-logged |
| Attacker who can write `/System/Services/Voidgate/policy/` between boots | Swaps mutable policy files | CRC32 + SHA-256 hash-chain across generations (§23.2) detects casual tampering and torn writes; residual risk (privileged writer can recompute the chain) is documented §21.4 — same trust level as any root-writable config on this OS; immutable files are *not* exposed to this because they are Creator-signed |
| Supply-chain / build compromise | Malicious service module signed with wrong/stolen key | Key custody is kernel-code custody (existing APDRV rule). Domain separation (§21.2) prevents a driver signature being replayed as a service signature and vice versa |
| Fault/bug in a service module | Panic in Ring 0, deadlock, corrupt snapshot | W^X contains code/data confusion, not logic bugs; READY requires all required services' `entry_init` success; failed optional services unregister cleanly; snapshot swap is validate-then-publish (§29.1). A signed-but-buggy module can still crash the kernel — accepted, documented, identical to APDRV drivers |

### 5.3 Trust boundaries

- **Disk → kernel (boot):** every byte under `/System/Services/Voidgate/` is untrusted until AegisDetect says otherwise (§21). The loader verifies *before* mapping executable pages, in the APDRV order: magic/version → ABI → signature → CRC → bounds → W^X map → relocations → `entry_init`.
- **Ring 3 → kernel stubs → engine:** stubs copy and validate user buffers, check capabilities, snapshot caller identity, then call engine operations with kernel-owned structs. Engine code never dereferences a user pointer.
- **Kernel → engine (packet path):** contexts are kernel-built values (§8). Engine verdicts are advisory to call sites when READY; the emergency posture applies otherwise. A *buggy* engine returning ALLOW for everything is indistinguishable from `off` profile — mitigated by signing (code provenance) and by the inspector/watchdog counters (§28.3), not by kernel-side second-guessing of verdicts (that would reintroduce a compiled-in policy shadow — expressly forbidden by §4.1).
- **Engine → kernel services:** engine modules reach the kernel only through the ksym import table (§10.5). New imports are kernel changes and widen the TCB by exactly those functions — each addition is reviewed like a syscall.

### 5.4 Non-goals

Voidgate does not defend against a compromised kernel/APDRV module, physical access, a malicious `NET_ADMIN` principal, or a Creator signing key breach. It provides no traffic encryption (TLS stack's job), endpoint malware detection, or router/NAT functions.

## 6. High-level architecture

### 6.1 The split

```text
 DISK (AegisFS system volume)                KERNEL IMAGE (this repo, src/)
 ─────────────────────────────                ───────────────────────────────
 /System/Services/Voidgate/                   AegisDetect (existing trust root)
 ├── manifest.voidgate (+.sig)  ──verify──►    system-service loader (generic)
 ├── VERSION                                  service registry (generic slots)
 ├── modules/*.apsvc          ──verify──►    hook dispatch: svc_hooks::*
 │     (one combined voidgate.core today;  core · conntrack · policy · … in the design)           syscall stubs Category 12
 ├── profiles/*.rules (+.sig)                shell voidgate cmd (delegates)
 ├── policy/voidgate.rules.{a,b}             ks​ym imports for services (§10.5)
 ├── schemas/* · licenses/*                  emergency fail-safe (§6.3)
 └── bin/voidgate-manager.apapplication (P4)
                                                      ▲ delegates
 RING 3                     SYSCALLS          RING 0 ENGINE (loaded modules, W^X)
 apps / GUI / shell tools ───────────────►  stubs ──► vg-core ops ──► vg-policy
                                            packets ─► dispatch ─► vg-core ops ──► vg-conntrack
                                                                      ├─► vg-ratelimit
                                                                      ├─► vg-logging ─► audit/events imports
                                                                      ├─► vg-egress / vg-arp / vg-bootstrap
                                                                      └─► vg-persist ─► VFS + AegisDetect imports
```

Kernel-resident (generic platform, **not** voidgate): AegisDetect (pre-existing), the system-service loader + registry (new generic code, §10/§35.1 — sibling of the APDRV loader, sharing its container primitives), net-stack hook call sites, Purple ABI Category-12 dispatch stubs, shell command stub, ksym import surface, health/audit/events rings (pre-existing), and the emergency fail-safe (§6.3).

Engine-resident (all in `/System/Services/Voidgate/`, loaded modules + Ring-3 manager): evaluator, implicit chain, matcher, rule/sets store, conntrack, rate limiters, log ring, profiles application, persistence encode/decode + A/B management, inspector/test-packet, DNS filter, app-policy prompts cache, eBPF adapter, GUI-prompt broker (manager app).

### 6.2 Boot-time data flow (summary; exact sequence §23.4)

1. Kernel mounts system volume; `enforce_boot_policy()` runs (component manifest now includes immutable voidgate files, §21.3).
2. Generic service loader finds `/System/Services/Voidgate/manifest.voidgate`, verifies it via AegisDetect, then loads each listed `.apsvc` in order: verify → W^X map → relocate → `entry_init` (registers ops in registry).
3. `vg-persist.apsvc` (informed by manifest order) loads signed profile or A/B policy through AegisDetect-checked reads and hands a validated snapshot to `vg-policy.apsvc`.
4. `vg-core.apsvc` confirms required registrations, flips the engine to READY in the registry.
5. From READY on, every packet hook dispatches to engine ops. Before READY, §6.3 emergency posture applies.
6. After app runtime is up (Phase 4), `voidgate-manager.apapplication` launches as a System-scope task for prompts/UI brokerage. It is never in the packet path.

### 6.3 Emergency fail-safe (kernel hook dispatch, pre-READY / engine-absent)

This is **loader plumbing, not a firewall**: a fixed, tiny, policy-free posture hard-coded in the generic dispatch — listed here in full so its size is auditable:

| Hook | Emergency behaviour |
|---|---|
| `LOCAL_IN` | DROP everything (count `engine_absent_drop_in`) |
| `BOOTSTRAP` | ALLOW only if the existing DHCP pending-transaction validation passes (xid/MAC/ports, `dhcp.rs:159-173` — pre-existing kernel net code, unchanged) |
| `LOCAL_OUT` | DROP (`-EPERM` at socket layer), except packets tagged `service=Dhcp` pre-bind |
| `POSTROUTE` | DROP all frames except well-formed DHCP-client broadcasts (dst 255.255.255.255, UDP 68→67, src 0.0.0.0) |
| `ARP` | Ignore requests; accept replies only via the existing pending-request cache (`arp.rs:145`) — which emergency posture never populates, so effectively ignore all |

Presence rule (§31): if `/System/Services/Voidgate/` **exists** but verification/loading of a **required** service fails → `halt_boot` (AegisDetect-style, §21.5). If the directory is **absent entirely** (development images without the engine staged) → boot continues under emergency posture with loud serial/audit warnings. With feature `signed-components` enabled, absent also halts (a signed system image must contain its firewall).

### 6.4 Runtime data flow (READY)

```text
RX: NIC → eth/ip parse → kernel dispatch(LOCAL_IN, ctx)
      → registry: voidgate.evaluate ─► vg-core
          implicit checks → vg-conntrack classify → vg-policy chains → verdict
      → DROP: discard (+vg-logging sample) · ALLOW: L4 dispatch (+conntrack feed)
TX: app/kernel sender → kernel dispatch(LOCAL_OUT, ctx incl. owner)
      → same evaluator → ALLOW: transmit (POSTROUTE dispatch → vg-egress sanity)
                         DROP: -EPERM / caller error · REJECT: refusal generated (§13)
CTL: syscall/shell → kernel stub (cap check, copy+validate) → registered ops
      → vg-policy/vg-persist/vg-inspector/vg-logging …
```

## 7. Hook model — where packets are judged

### 7.1 Hook enumeration

| Hook | Value | Fires | Evaluated by | Deny behaviour |
|---|---|---|---|---|
| `BOOTSTRAP` | 0 | DHCPv4 client traffic before any IPv4 address is bound | `vg-bootstrap.apsvc` callback (when READY); kernel pending-txn check (emergency) | Silently ignore frame |
| `LOCAL_IN` | 1 | IPv4 packet to this host, after parse, before L4 dispatch | `vg-core` evaluate | Drop, count, sampled log |
| `LOCAL_OUT` | 2 | Locally-generated IP packet at creation site | `vg-core` evaluate | Socket: `-EPERM`; kernel clients: error string |
| `POSTROUTE` | 3 | Final sanity immediately before `send_raw` → NIC ops | `vg-egress.apsvc` callback; emergency table §6.3 | Refuse transmit, count |
| `ARP` | 4 | ARP request/reply handling | `vg-arp.apsvc` callback | Ignore (no reply / not cached) |
| `FORWARD` | 5 | *Reserved* — no forwarding exists | — | — |
| `PREROUTING`, `POSTROUTING_NAT` | 6, 7 | *Reserved* for future routing project | — | — |

POSTROUTE is sanitation, not policy: full policy ran at LOCAL_OUT where owner context exists. It catches kernel bugs (wrong src IP, broadcast dst on unicast, oversized frames) at the last moment.

**Non-IP ethertypes (hardening D.4):** ethertypes other than IPv4 (`0x0800`) and ARP (`0x0806`) — including IPv6 `0x86DD` in v1 — are dropped at LOCAL_IN dispatch before hook evaluation, counted as `non_ip_drop`. This is a kernel dispatch rule (no policy), recorded here so no future service can accidentally widen it: IPv6 handling arrives only with the §33.1 stack project.

### 7.2 Hook placement in existing code (exact dispatch sites)

Kernel changes here are dispatch-only (build ctx, call registry, act on verdict):

| Hook | Site | Preserved behaviour |
|---|---|---|
| `BOOTSTRAP` | `mod.rs:281-288` DHCP pre-dispatch | `dhcp::receive` inner validation (`dhcp.rs:159-173`) unchanged; when engine absent, emergency rule §6.3 |
| `LOCAL_IN` | `mod.rs:361-370` (replaces `firewall::check_packet`) | After dst-IP/unicast/MAC checks (`:341-348`); drops before DNS/TCP/ICMP dispatch. Ctx gains TCP flags + ICMP type/code |
| `LOCAL_OUT` | `socket.rs:262,453`; `tcp.rs` `send_tcp_segment`; `dns.rs` `exchange`; `dhcp.rs` `send_dhcp_packet`; `mod.rs` `ping`/`send_icmp_reply`; raw-send syscall (§20) | Kernel clients map DROP to existing errors; socket keeps `-EPERM` |
| `POSTROUTE` | Inside `net::send_raw` (`mod.rs:641`) before NIC ops | Header-only parse; failure ⇒ `Err`, counter++ |
| `ARP` | `mod.rs:295-337` | Requests for our IP answered subject to engine rate limit; replies pending-gated as today |
| Conntrack feed | `tcp::receive` (`tcp.rs:282`), `dns::receive` (`dns.rs:268`), ICMP echo handling (`mod.rs:378-403`) | Feed observed tuples/flags to engine after LOCAL_IN allows |

### 7.3 Loopback policy

- **Wire loopback (127.0.0.0/8):** implicit allow between local owners (counted separately). Loopback addresses arriving *from the wire* are martians (§16).
- **In-kernel peer sockets** (`peer_sid` copies) never become packets and are **exempt** in Phases 1–3 (they are IPC). Phase 4 may apply owner rules at `connect()`; GUI copy must then say so. Until then: "loopback peer sockets are local IPC, not network traffic."

## 8. Packet context (`PacketCtx`) — the single evaluation input

Defined by the **kernel service ABI** (§10.3 — the frozen struct layout shared between kernel dispatch and engine crates, verified by build-time size/offset assertions, §36.1). Every `evaluate` call receives one context built by the kernel call site:

| Field | Meaning / source |
|---|---|
| `hook` | §7.1 |
| `proto` | IP protocol (1/6/17, 0=other) |
| `src_ip`, `dst_ip` | Header (inbound) or intended packet (outbound) |
| `src_port`, `dst_port` | TCP/UDP fields; 0 for ICMP |
| `tcp_flags` | FIN/SYN/RST/PSH/ACK/URG bits (`tcp.rs:4-9`); TCP only |
| `icmp_type`, `icmp_code` | ICMP only (v1 stack: types 0/8; fields carried generically) |
| `pkt_len` | IP total length |
| `iface` | `Any`/`Lo`/`Wire` (v1 NIC is always `Wire`) |
| `family` | Reserved `V4` (§33.1) — present from day one so the ABI never shifts |
| `owner_uid`, `has_owner` | Calling task uid (outbound); conntrack initiator (inbound reply); absent inbound-new |
| `owner_app_hash`, `has_app` | 64-bit hash of `AppId` (§11.6); never the string |
| `owner_pid` | Diagnostic only; rules never match on pid |
| `service` | `None|Dns|Dhcp|Http|Https|IcmpReply|Arp|System` (§19.2) |
| `socket_id` | Diagnostic `-1` if none |
| `tick` | `pit_get_ticks()` at build (fake-clock injectable in tests via inspector, §36.2). **u64 monotonic; all engine time comparisons use signed-difference arithmetic** (`(i64)(a - b)`) so the counter is wrap-safe at any rate (hardening D.6) |

`TEST_PACKET` (§24) builds a context from validated user fields through the same path, in dry-run mode (no flow creation, no rule counters).

## 9. Service engine structure — `/System/Services/Voidgate/`

### 9.1 Staged on-disk tree (design target; Phase-1 shipped subset noted)

> **Phase-1 implementation note (2026-12-16):** the current `build_voidgate_services.py --all`
> stages **one** module, `modules/00-vg-engine.apsvc` (registry `voidgate.core`),
> plus `VERSION`, the five `profiles/*.rules`, the two schemas and the licence
> (10 files, plus the signed manifest when a signing key is supplied). The other
> twelve `vg-*.apsvc` modules shown below are the design target and are **not staged
> today** (splitting them out needs the shared-ABI redesign described above); the
> `bin/voidgate-manager.apapplication` is Phase 4, and dnsfilter/appolicy/ebpf are
> Phase 4/5. `policy/` is runtime data, not a build artifact.

```text
/System/Services/Voidgate/
├── manifest.voidgate                 Signed load manifest: engine version, service ABI
│                                     requirement, load order, per-file SHA-256 + role (§21.2)
├── manifest.voidgate.sig             RSA-2048 Creator signature over manifest (AegisDetect)
├── VERSION                           Engine version, format versions, build id
│                                     (also listed by hash in manifest + components.manifest)
├── modules/
│   ├── 00-vg-bootstrap.apsvc         First loaded. Registers skeleton ops + embeds the
│   │                                 last-resort seed policy (desktop-equivalent) in
│   │                                 .rodata; owns BOOTSTRAP-hook callback (§18.1)
│   ├── 01-vg-conntrack.apsvc         Flow table, TCP/UDP/ICMP state machines (§15)
│   ├── 02-vg-ratelimit.apsvc         Token buckets: log sampling, ICMP, REJECT (§17)
│   ├── 03-vg-logging.apsvc           Sampled drop/allow ring (64), formatting (§28.4)
│   ├── 04-vg-policy.apsvc            Rule/sets store, double-buffered snapshot,
│   │                                 matcher, profile application (§11–§14, §18)
│   ├── 05-vg-core.apsvc              Evaluator composition: implicit chain → conntrack
│   │                                 classify → policy chains → verdict; READY flip (§12)
│   ├── 06-vg-egress.apsvc            POSTROUTE sanitation callback (§7.1)
│   ├── 07-vg-arp.apsvc               ARP hook callback: rate limit + pending discipline
│   ├── 08-vg-persist.apsvc           VOIDGATE1 encode/decode, A/B files, profile loading
│   │                                 via AegisDetect-checked reads (§23)
│   ├── 09-vg-inspector.apsvc         TEST_PACKET, stats aggregation, bypass checklist (§32)
│   ├── 10-vg-dnsfilter.apsvc         Phase 4: DNS suffix blocklist (§33.4).
│   │                                 Ships earlier as a registered PASS-through no-op so
│   │                                 the manifest/load order never changes shape.
│   ├── 11-vg-appolicy.apsvc          Phase 4: per-app prompt cache + session allows (§19.4).
│   │                                 Same no-op-until-enabled contract as dnsfilter.
│   └── 12-vg-ebpf.apsvc              Phase 5: NetFilter adapter over kernel eBPF VM (§22).
│                                     Ships as registered PASS-through from Phase 1.
├── bin/
│   └── voidgate-manager.apapplication  Phase 4 Ring-3 System-scope service: app-prompt
│                                     broker, log export, policy backup/restore UI aid.
│                                     Verified by verify_application (§21.3); never in
│                                     the packet path. Absent before Phase 4 (manifest
│                                     gate: loader skips if file listed as optional+P4).
├── profiles/
│   ├── desktop.rules (+ .sig)        Signed preset files (§18) — VOIDGATE1 grammar,
│   │                                 Creator-signed, loaded by vg-persist at boot/apply
│   ├── server.rules (+ .sig)
│   ├── lockdown.rules (+ .sig)
│   ├── developer.rules (+ .sig)
│   └── off.rules (+ .sig)            Mode file: enabled=0, defaults recorded for audit
├── policy/
│   ├── voidgate.rules.a              Mutable A/B policy (generation-parity slots, §23)
│   └── voidgate.rules.b              Mutable policy. Integrity: CRC32 + SHA-256 chain
│                                     (§21.4) — NOT in components.manifest, NOT Creator-signed
├── schemas/
│   ├── policy.schema        Human-readable VOIDGATE1 grammar (tooling/GUI aid)
│   └── manifest.schema      Manifest grammar (§9.5)
└── licenses/
    └── LICENSE.txt          Engine licence/notices (hashed in manifest)
```

That is the **design total**: 13 module files + manager bundle + manifest(+sig) + VERSION + 5 profiles(+sigs) + 2 policy slots + 2 schemas + licence = **27 staged files**. **Shipped Phase 1** is the subset in the note above (one combined module + data files). There is deliberately **no single "voidgate.apdrv" monolith** in the design: the point of the layout is that conntrack, policy, persistence, logging, etc. are separate signed services that compose through the registry (§10.4) and can be restaged independently. The current single `voidgate.core` module is the recorded Phase-1 deviation, not a change to that goal.

### 9.2 What is *not* in the folder

- No private keys, ever (signing is external/build-time, §21.6).
- No logs/state databases: the log ring is RAM-only in `vg-logging`; a persistent log file is a Phase-4 manager feature (export), not engine storage.
- No kernel headers or sources: sources live in the repo (§9.4); the disk carries binaries + data only.
- No per-user policy directories (§23.1: one system-wide policy; per-user expression via owner rules).

### 9.3 Service responsibilities and dependencies (exact)

| # | File | Registers (registry name) | Depends on (must init first) | Required for READY? |
|---|---|---|---|---|
| 00 | `vg-bootstrap.apsvc` | `voidgate.bootstrap` (BOOTSTRAP callback, seed snapshot provider) | — | Yes |
| 01 | `vg-conntrack.apsvc` | `voidgate.conntrack` (create/observe/classify/flush/list) | bootstrap | Yes |
| 02 | `vg-ratelimit.apsvc` | `voidgate.ratelimit` (bucket ops) | bootstrap | Yes |
| 03 | `vg-logging.apsvc` | `voidgate.logging` (enqueue sampled, drain, count) | ratelimit | Yes |
| 04 | `vg-policy.apsvc` | `voidgate.policy` (snapshot build/swap, rule ops, sets) | bootstrap | Yes |
| 05 | `vg-core.apsvc` | `voidgate.core` (**evaluate**, control dispatch §24) | conntrack, policy, ratelimit, logging | Yes |
| 06 | `vg-egress.apsvc` | `voidgate.egress` (POSTROUTE callback) | core | Yes |
| 07 | `vg-arp.apsvc` | `voidgate.arp` (ARP callback) | core | Yes |
| 08 | `vg-persist.apsvc` | `voidgate.persist` (load/save/reload/rollback, profile apply glue) | policy, logging | Yes |
| 09 | `vg-inspector.apsvc` | `voidgate.inspector` (TEST_PACKET, stats, bypass) | core, policy, conntrack, logging | No — control plane degrades, packet path unaffected |
| 10 | `vg-dnsfilter.apsvc` | `voidgate.dnsfilter` (resolver hook) | policy, logging | No (no-op stub until Phase 4) |
| 11 | `vg-appolicy.apsvc` | `voidgate.appolicy` (prompt cache ops) | policy, logging | No (no-op stub until Phase 4) |
| 12 | `vg-ebpf.apsvc` | `voidgate.ebpf` (NetFilter step) | core, kernel eBPF imports | No (PASS-through until Phase 5) |
| — | `voidgate-manager.apapplication` | (Ring-3; talks syscalls/events only) | app runtime | No (Phase 4) |

"Required for READY" = core refuses the READY flip if the registration is absent at its init (§29.1). Optional services failing init unregister and the engine runs without that feature (counted + audited) — except that a *present-but-unverifiable* file of any kind fails at the AegisDetect stage before init is even attempted (§21.5), which is the halt path.

### 9.4 Source tree in this repository (build inputs, never staged as source)

```text
services-modules/voidgate/                 (new top-level tree; independent crates,
│                                            like drivers-modules/ for APDRV)
├── voidgate-abi/                          Shared library ONLY (linked into every
│                                          service crate + mirrored layout-checked
│                                          against the kernel ABI §10.3). Not deployed.
├── vg-bootstrap/  vg-conntrack/  vg-ratelimit/  vg-logging/
├── vg-policy/     vg-core/       vg-egress/     vg-arp/
├── vg-persist/    vg-inspector/  vg-dnsfilter/  vg-appolicy/  vg-ebpf/
├── profiles/                              desktop/server/lockdown/developer/off .rules
│                                          sources (signed at package time)
├── schemas/ licenses/                     staged verbatim (§9.1)
└── Cargo.toml                             workspace member list (build convenience only;
                                           each crate also builds standalone, APDRV-style)
build/services_voidgate/                   Build outputs: *.apsvc, *.sig, manifest,
                                           staging mirror of §9.1 before disk packaging
scripts/build_voidgate_services.py         Builds crates → packs .apsvc → signs (external
                                           Creator key) → emits manifest + hashes → stages
scripts/verify_voidgate_services.py        Host-side AegisDetect mirror: RSA verify,
                                           manifest/hash/grammar checks (CI gate)
scripts/test_qemu_voidgate.py              QEMU integration tests (§36.3)
```

### 9.5 Manifest format (`manifest.voidgate`, exact)

Bounded text, ≤16 KiB (same class cap as components.manifest), `key=value` lines, Creator-signed via `verify_control_file` domain `PurpleOS/VOIDGATE/v1\0` (§21.2):

```text
VOIDGATE-MANIFEST 1
engine=<semver>  abi=<service-abi-major.minor>  format=<persistence-format-ver>
file.<n>.path=<relative path under /System/Services/Voidgate/>
file.<n>.sha256=<64 hex>  file.<n>.role=<module|profile|schema|data|manager>
file.<n>.required=<0|1>   file.<n>.load_order=<int, modules only>
file.<n>.phase=<1..5>     (minimum engine phase that understands the file)
… (entries sorted by path; the text above the signature is the signed payload)
```

Loader rules: unknown keys rejected; duplicate paths rejected; every `modules/*.apsvc` on disk must be listed (unlisted executable = load failure, §31); every listed required file must exist; `load_order` strictly increasing per module entries; paths must be relative, no `..`, no absolute paths (same discipline as `verify_component_manifest`, `aegis_detect.rs:74-78`).

## 10. `.apsvc` container format and kernel service ABI

### 10.1 Container (reuse of APDRV v3 layout, service type)

Each `vg-*.apsvc` is a relocatable Ring-0 module using the APDRV v3 section layout (240-byte packed header, import/reloc/export tables, `.text/.rodata/.data/.bss`, section-page W^X mapping, trailer signature) with service-specific identity fields:

| Field | Value for voidgate services |
|---|---|
| `magic` | `APSVC100` (8 bytes) |
| `version` | 1 |
| `mod_type` | `AEGISVC1` (8 bytes) — distinct from driver `AEGISMOD` so a driver signature/package can never be loaded as a service and vice versa |
| `name` | Registry name, e.g. `voidgate.core` (≤31 chars) |
| `reserved` (low 16) | Service ABI major (v1 = 1); unknown major ⇒ reject (APDRV v2 precedent, `DRIVER_ABI.md:37-47`) |
| `reserved` (high 16) | Capability requirements mask (§10.2) |
| `target_vendor/device` | Must be `0xFFFF/0xFFFF` (no PCI probe semantics; loader rejects non-wildcard in service files) |
| `flags` | `ENFORCE_WX` required; `AUTO_PROBE` must be clear |
| Entries | `entry_init` (register ops; 0=ok), `entry_fini` (unregister; boot-only lifecycle §2.2), `entry_ioctl` (service-local control, see §10.4), `entry_probe` absent (`0xFFFFFFFF`) |
| Trailer | 512 ASCII hex chars, RSA-2048 PKCS#1 v1.5 + SHA-256, **domain-separated**: signature over `PurpleOS/VOIDGATE-SERVICE/v1\0 ‖ all preceding bytes` (§21.2 — deliberately *not* raw `verify_driver` compatibility) |
| Limits | File ≤1 MiB (APDRV member limit); `.text` entry offsets bounds-checked; CRC-32 header field as in APDRV (corruption detection only, never a trust decision) |

Packaging reuses the APDRV packager machinery (`scripts/build_apdrv.py` / `build_driver_apdrv.py` GOT synthesis + relocations) generalised with `--service` mode in `build_voidgate_services.py` (§35.3). Unsigned output is for inspection only and cannot load.

### 10.2 Service capability bits (declared in `reserved` high half; kernel rejects unknown bits)

| Bit | Name | Meaning |
|---|---|---|
| 0 | `SVC_CAP_HOOK_EVALUATE` | Registers packet-hook callbacks (core/bootstrap/egress/arp) |
| 1 | `SVC_CAP_VFS` | May import `vg_vfs_*` (§10.5) |
| 2 | `SVC_CAP_AUDIT_EVENT` | May import `vg_audit_record` / `vg_event_emit` |
| 3 | `SVC_CAP_EBPF` | May import `vg_ebpf_*` (Phase 5) |
| 4 | `SVC_CAP_TASK_IDENTITY` | May import `vg_current_identity` (control paths only, §19.1) |

### 10.3 Kernel↔engine ABI (the frozen contract)

Defined once in kernel code (in the generic service-loader file, next to the existing `NetOps` precedent `apdrv.rs:966`) as plain function-pointer tables + `#[repr(C)]` structs. Service crates compile against a mirrored copy in `voidgate-abi/`; the build gate asserts identical sizes/offsets (§36.1). Tables:

| Table | Contents (conceptual) |
|---|---|
| `VoidgateOps` (core, registered by `vg-core`) | `abi_major/minor`, `evaluate(hook, *const PacketCtx) -> Verdict`, `control(op:u32, arg:*mut u8) -> i64` (Category-12 delegation, §24), `get_stats(*mut u8) -> i64`, `ready() -> bool` |
| Component ops (each service) | One small table per §9.3 row (e.g. conntrack: `create/observe/classify/flush/list`), registered under its registry name |
| `PacketCtx`, `Verdict`, `VoidgateRuleV1`, `VoidgateStats`, `VoidgateFlow`, `VoidgateLogEntry` | §8, §11, §28 layouts; `version/struct_len` first words on control-plane structs (§24.2) |

Kernel dispatch never caches raw pointers across a possible unregister: it loads the table pointer atomically per call and checks `ready()`-equivalent generation (same discipline as `net_ops().is_ready()`, `mod.rs:225-227`).

### 10.4 Registration protocol

1. Loader maps module W^X, resolves imports, registers it `Running`, calls `entry_init`.
2. `entry_init` calls ksym `svc_register(name, ops_ptr, abi_major) → handle` for each table it provides, and `svc_lookup(dep_name) → ops_ptr` for each dependency (§9.3), failing init (nonzero) if a required dep is absent. Lookups are cached in the module's `.data` thereafter.
3. `vg-core` additionally calls `svc_set_voidgate_ready()` only after: its deps resolved, a snapshot is active in `vg-policy`, persist has completed initial load-or-seed (§23.4), **and the READY self-test battery passes** (hardening amendment D.1): a fixed in-module vector set run through `evaluate` in dry-run — established-flow allow, inbound-new drop under desktop defaults, martian drops (each §16 row), lockdown DNS-tag allow vs app-UDP:53 drop, REJECT rate-limit downgrade — must match expected verdicts exactly. Any mismatch ⇒ init failure (required-service path, §31: halt with `voidgate self-test failed: <vector>`). This closes the "signed-but-wrong evaluator returns ALLOW-all" hole (§5.3) without any kernel-side policy: the test vectors live in the signed engine, the *requirement to run them* is the kernel-side gate. Until that call, kernel dispatch uses §6.3 emergency posture even though some callbacks exist.
4. `entry_ioctl(cmd, buf)` is the service-local backdoor for inspector/persist cross-calls that don't justify registry tables; cmd namespaces are per-service (`VGCORE_*`, `VGPERSIST_*`…) and documented in each crate's README. Cross-service calls at packet rate always go through cached registry tables, never ioctl-by-name.
5. Boot-only lifecycle: `entry_fini` unregisters; runtime unload is refused while any registration is live or any dependent holds a cached pointer (APDRV bound-module precedent, `apdrv.rs:1203`). Engine replacement = restage + reboot.

### 10.5 Kernel service imports (ksym additions required)

Existing imports available today (§3.4): `pit_get_ticks` (time), `log_str`/`serial_write`/`kprintf` (diagnostics), `pmm_alloc_frame`/`pmm_free_frame`, `vmm_map_page`, `memcpy/memset/memmove`, `aegisfs_sync`. Voidgate additionally requires these **new generic imports** (kernel change, §35.1; each is a thin wrapper over existing kernel facilities so no voidgate logic enters the kernel):

| Import | Wraps | Used by |
|---|---|---|
| `svc_register` / `svc_lookup` / `svc_unregister` | service registry (§10.4) | all |
| `svc_set_voidgate_ready` | registry READY flag for the `voidgate.core` slot | vg-core |
| `svc_lock_acquire(*mut u8)` / `svc_lock_release(*mut u8)` | pushfq/cli spinlock byte (module-owned lock storage in its `.data`) | conntrack, policy, logging, ratelimit |
| `vg_vfs_read(path,len,out,cap) -> isize` / `vg_vfs_write(path,len,data,len) -> isize` / `vg_vfs_file_size(path,len) -> isize` | `fs::vfs::read/write/file_size` with resolved paths | vg-persist (fixed paths only, §9.1 — no directory listing import needed) |
| `vg_vfs_sync() -> i32` | `aegisfs_sync` (already exported; listed for completeness) | vg-persist |
| `vg_audit_record(kind:u8, pid:u32, code:u64, detail:*const u8, len:usize)` | `crypto/audit.rs::record` (§28.1 kinds) | policy, persist, logging(mirror) |
| `vg_event_emit(kind:u32, pid:u32, a0:u64, a1:u64, label, len)` | `kernel/events.rs::emit` | logging, appolicy, core |
| `vg_current_identity(uid_out:*mut u16, app_hash_out:*mut u64, pid_out:*mut u32)` | current-task snapshot (uid + AppId hash computed kernel-side) | control paths only (§19.1) |
| `vg_sha256(data,len,out32)` / `vg_crc32(data,len) -> u32` | kernel crypto primitives | persist, (loader-side hashing stays in kernel/AegisDetect) |
| `vg_verify_control_file(path,len,purpose,len,data,len) -> i32` | `aegis_detect::verify_control_file` | persist (profile reads; module/manifest verification happens loader-side before persist exists — chicken-egg resolved: loader↔AegisDetect direct, persist only re-verifies data files at runtime) |
| `vg_ebpf_load(hook, insns, len) -> i32` / `vg_ebpf_run(id, ctx16) -> u64` / `vg_ebpf_unload(id) -> i32` | `kernel/ebpf.rs` | vg-ebpf (Phase 5) |

Symbol table grows 24 → 64 entries (`ksym.rs:97`); `list_symbols` output documents the surface. **No import may expose pointers to unstable kernel structs** (Driver ABI rule, applies verbatim): signatures above pass scalars/buffers only.

## 11. Core data model, field by field

Ownership column = the service file whose `.data/.bss` holds the live copy. Layouts are as specified in §10.3's frozen ABI where they cross the kernel boundary; purely internal layouts (flow record internals) are service-private but documented here exactly.

### 11.1 Verdict and Action — `vg-core`

`Allow` (proceed) · `Drop` (silent discard; socket callers get `-EPERM`) · `Reject` (discard + generated refusal, rate-limited §17; TCP RST outbound-local, ICMP 3/3 inbound). Rule `Action` ∈ {Allow, Drop, Reject}; `Log` is a separate flag (§13).

### 11.2 Chains — `vg-policy`

`Input` (LOCAL_IN) and `Output` (LOCAL_OUT) user chains; `Forward` reserved (§7.1). Exactly two user chains in v1; no jump/goto custom chains, no per-interface chains.

### 11.3 Rule record — `vg-policy` (stored ≤128 B/slot in snapshot)

| Field | Semantics / validation |
|---|---|
| `id:u64` | Monotonic, never reused in a boot; persisted in policy files (§23.3) |
| `enabled:bool` | Disabled rules keep id/order/counters, match nothing |
| `chain` | Input/Output (§11.2) |
| `label` | ≤24 chars `[A-Za-z0-9 _.-]` |
| `proto` | `Any=0, Icmp=1, Tcp=6, Udp=17` |
| `src_addr` / `dst_addr` | §11.4 each. Input: src=remote, dst=local. Output: src=local, dst=remote — **both always present** (fixes §3.1 single-address defect) |
| `src_port` / `dst_port` | §11.5 each, **independent** (fixes either-port defect) |
| `tcp_flags{require,mask}` | Match iff `(flags & mask) == require` over FIN/SYN/RST/PSH/ACK/URG; TCP rules only |
| `icmp_type/code` | ICMP rules only; type 255 = any |
| `state` bitmask | `New|Established|Related|Invalid|Any` (§15.7) |
| `owner` | `Any|Uid(u16)|App(hash:u64)|System(service)` (§11.6, §19) |
| `iface` | `Any|Wire|Lo` |
| `pkt_len{min,max}` | IP total-length range, 0=unbounded, min≤max |
| `action`, `log`, `rate_slot` | §11.1, §17 |
| counters | Per-slot atomics **outside** the snapshot record (§29.2), in `vg-policy` |

Validation (failure rejects the whole add/apply): prefix ≤32; `lo≤hi≤65535`, port ≠0 when configured; CIDR host bits masked-normalised at compile; ICMP rules ⇒ port matches must be `Any`; non-TCP ⇒ tcp_flags zero; Forward chain rejected; set-id ∈1..=8 and set exists.

### 11.4 Address match — `vg-policy`

`Any` | `Cidr{addr,prefix}` | `Set{id}` (§11.7). IPv6 variant reserved in enum space, rejected in v1 (§33.1).

### 11.5 Port match — `vg-policy`

`Any` | `Single(u16)` | `Range{lo,hi}` inclusive, per-direction independent fields.

### 11.6 Owner match and app hashing — kernel computes, `vg-policy` matches

Native apps: **two** 64-bit hashes (hardening D.3) — FNV-1a-64 with seed `0xcbf29ce484222325` (`owner_app_hash`) and with seed `0x9e3779b97f4a7c15` (`owner_app_hash2`, kernel-computed alongside, carried in `PacketCtx`/`VoidgateFlow`/rule owner fields). An `app:` owner rule matches only when **both** hashes equal. Single-hash collision no longer suffices to inherit another app's allow rules; double collision (~2^-128 accident) is out of threat model. Hashes are matching tokens, never identity proof (kernel binds the real `AppId` to the task). POSIX tasks: `Uid` (+ task-name hash, Phase 4; name is spoofable — organisational only, uid is the security boundary).

### 11.7 Sets — `vg-policy`

8 sets (id 1..=8) × ≤32 CIDRs, inside the snapshot (§11.9). Mutations validate like rules and bump generation.

### 11.8 Conntrack flow record — `vg-conntrack`

Canonical initiator-first key `(proto, ip_a, port_a|icmp_id, ip_b, port_b)`; per-protocol state (§15); `initiator_owner{uid, app_hash, service}`; `first/last_tick`; saturating `pkts/bytes` fwd/rev; TCP `fin_fwd/fin_rev/rst_seen`; ICMP pending `id/seq`; `slot_generation` (anti-aliasing, `TcpStream{id}` precedent).

### 11.9 Snapshot — `vg-policy` (double-buffered in module `.data`)

Immutable after publication: rules `[256]`, sets, per-chain defaults, `mode` (profile id or custom), `generation:u64`, `enabled`. Two buffers ping-pong; publication is *generation-counter + buffer-index flip under policy lock*, readers pin the generation (§29.1). The old buffer is reused only after reader drain. Counters live outside (§29.2).

### 11.10 Seed snapshot — `vg-bootstrap` `.rodata`

Embedded desktop-equivalent seed rules (identical content to `profiles/desktop.rules`, generated from the same source at build time). Used **only** when both policy slots and the desktop profile are unavailable/corrupt at engine start (§23.4 step 2) — i.e. mutable-data loss, never signature failure. It is engine data inside a signed service file, **not** kernel-compiled code in any sense the constraint cares about: delete `vg-bootstrap.apsvc` and the kernel neither knows nor cares.

## 12. Rule matching semantics (exact order) — `vg-core` evaluate

1. Load active snapshot generation (pin reader, §29.1). Whole evaluation uses that one generation.
2. **Implicit chain** (§14.1): CLI parsing guarantees already checked by kernel call sites; engine re-asserts cheap sanity, applies martians (§16), BOOTSTRAP conditions, conntrack classification (§15).
   - `Established`/`Related` ⇒ **ALLOW** immediately (counted, conntrack-fed). User DROP rules cannot override established flows — kill via conntrack flush or expiry. Deliberate; documented in GUI copy.
   - `Invalid` is *not* hard-dropped here: it is attached as the packet's `state` for user-chain matching (§15.7). Martians (§16) are the only unconditional implicit drops besides I6 ICMP limiting.
3. **eBPF step** (Phase 5, `vg-ebpf`): DROP ⇒ DROP; PASS ⇒ continue. Never ALLOW-skip.
4. **User chain** (`Input`/`Output`): slot order, skip disabled/chain-mismatch, AND-test all configured fields (§12.1). First full match decides; slot atomics++; `log` ⇒ sampled enqueue via `vg-logging` (§17).
5. **Default policy** for the hook (§14.3) if no rule matched.
6. **Feed conntrack** on ALLOW (§15); on DROP/REJECT no creation (teardown refresh on existing flows only).
7. Return verdict to kernel dispatch.

### 12.1 Field-test conjunction

All configured fields must pass. Unconfigured fields always pass. Port config on an `Any`-proto rule matches only TCP/UDP packets (ICMP fails it; shell warns, §26).

### 12.2 Insertion order

Append-only in v1 (§11.3 ids); reorder = delete + re-add. No insert-at position — recorded so nobody improvises it.

## 13. Actions and verdicts (exact semantics) — `vg-core`

| | ALLOW | DROP | REJECT |
|---|---|---|---|
| Inbound | Continue L4 dispatch | Silent discard; `dropped_in++`; sampled log per rule/implicit policy | Discard + ICMP 3/3 if limiter permits (§17) — never RST inbound (spoofable), never for broadcast/multicast |
| Outbound (socket) | Proceed | `-EPERM`, no bytes leave, `dropped_out++` | `-EPERM`, plus flow marked so TCP clients surface refused-fast where the call site supports it (§7.2) |
| Outbound (kernel client) | Proceed | Immediate error path (voidgate-specific error string where the caller owns the message, Phase 2) | Fail-fast refused-style error |
| Logging | Only if rule.log | If rule.log, else counters | Always sampled-log |
| Conntrack | Create/refresh | No create | No create; existing flow → Closing on outbound RST |

Master `enabled=false` (`off` profile): evaluator returns ALLOW for all, `bypassed++` counted, transitions audit-logged. Off ≠ developer-Allow-defaults (§18) — stats distinguish `mode=off` from permissive rules.

## 14. Chains, implicit chain, and default policy — `vg-core` + `vg-policy`

### 14.1 Implicit chain (exact order, not user-editable; implemented in `vg-core`, BOOTSTRAP callback in `vg-bootstrap`)

| # | Check | Hooks | Result |
|---|---|---|---|
| I1 | Cheap re-assert: proto known, lengths sane (parsers already validated) | LOCAL_IN, POSTROUTE | fail ⇒ DROP |
| I2 | Martian src/dst (§16) | LOCAL_IN, LOCAL_OUT, POSTROUTE(via vg-egress) | DROP |
| I3 | Wire-arriving loopback/own-IP-as-src | LOCAL_IN | DROP |
| I4 | Bootstrap conditions: pending DHCP txn, UDP 67→68, xid/MAC (kernel-side pre-check + engine confirm) | BOOTSTRAP | pass ⇒ ALLOW (`bootstrap_allow`) |
| I5 | Conntrack Established/Related (§15.7) | LOCAL_IN, LOCAL_OUT | ALLOW (`implicit_allow`) |
| I6 | ICMP-to-us token bucket (§17) | LOCAL_IN echo-request | empty ⇒ DROP |
| I7 | ARP pending-only + rate limit (`vg-arp`) | ARP | per §7.1 |

### 14.2 User chains — `vg-policy`

`Input`/`Output` per §11.2. Display numbering `1..n` per chain for humans; ids are the stable deletion handles.

### 14.3 Default policy — snapshot fields in `vg-policy`

Per-hook defaults; only Allow/Drop legal in v1 (default-REJECT forbidden — reflection amplifier). `developer` profile sets in=Allow (§18); all others in=Drop.

## 15. Connection tracking — `vg-conntrack.apsvc`

### 15.1 Keys and direction

Stored initiator-first `(proto, ip_a, port_a|icmp_id, ip_b, port_b)`. Forward = tuple equals key; reverse = exact swap. ICMP echo uses identifier as pseudo-port, type 8→0 as direction proof.

### 15.2 TCP

`None → SynSent → Established → Closing → expire`. Outbound SYN+ALLOW ⇒ `SynSent` (30 s). Inbound SYN-ACK matching `tcp.rs` ack discipline ⇒ `Established` (300 s, refreshed on valid packets). FIN either way ⇒ `Closing` (both FINs ⇒ 10 s). Valid RST (seq discipline as `tcp.rs:301-312`) ⇒ `Closing` 10 s. Inbound SYN without flow ⇒ `New` (no half-open synthesis in v1 — no listener exists). Impossible flags for state ⇒ classify `Invalid`, still deliverable if policy allows (classifier, not second TCP). Sequence windows stay in `tcp.rs`.

### 15.3 UDP

First ALLOWed packet creates flow; first reverse-match ⇒ Established; 30 s from last-seen. Admits DNS replies, QUIC-like flows without inbound port rules.

### 15.4 Kernel-service flows

DNS/HTTP/TLS/ping flows are created identically with `initiator_owner.service` set (§19.2); replies classify Established/Related even though no socket `send()` ran for the reply direction.

### 15.5 ICMP

Echo-request ALLOW ⇒ flow `(1, us, id, them, 0)`, expect echo-reply (id+seq), 5 s (generalises `PendingPing`, `mod.rs:127`). Inbound echo-request ⇒ `New` → rules + I6; if allowed and auto-replied, reverse flow created. Other types: `Related` iff embedded original header matches a live flow, else `Invalid`. Errors never create flows.

### 15.6 Timeouts, expiry, eviction

TCP SynSent 30 s · Established 300 s · Closing 10 s · UDP 30 s · ICMP 5 s. Lazy expiry on lookup/create against `tick` (§8) — no sweeper task in v1. Table (128) full: evict earliest `last_tick` among Closing/expired, else earliest overall; **inbound-new never evicts** (classifies `New`, falls to rules/default); outbound creation may evict stalest. Counters `evictions`, `table_full_events`. Slot reuse bumps `slot_generation`.

### 15.7 Classification values

`New` · `Established` · `Related` (ICMP error quoting a flow; echo-reply) · `Invalid` (reply-shaped without flow: SYN-ACK/ACK/RST/echo-reply) · `Any` (rule-side wildcard). The New-vs-Invalid distinction is what lets one Input default separate initiations from scan noise.

## 16. Packet validation and martian rules — `vg-core` (I2/I3) + `vg-egress` (POSTROUTE)

| Condition | Inbound | Outbound / POSTROUTE |
|---|---|---|
| src 0.0.0.0 | DROP (DHCP-offer context handled by bootstrap validation, not IP-layer allow) | DROP except DHCP-client send |
| src multicast/broadcast | DROP | DROP |
| src = own IP from wire | DROP (spoof) | — |
| src ∈ 127/8 from wire | DROP | Lo path only |
| src == dst unicast from wire | DROP | DROP unless Lo-to-self |
| dst 255.255.255.255 from wire | DROP except BOOTSTRAP | DROP except DHCP send |
| dst multicast / 0.0.0.0 | DROP (no consumers in v1) | DROP |
| TTL 0 | DROP (`ttl_drop`) | — |
| Fragments | DROP (parser already rejects; `frag_drop`) | never emitted |
| Bad IP/TCP/UDP/ICMP checksums, bad lengths | Parser DROP (existing) | — |
| Eth src zero/multicast-bit from wire | DROP (`bad_eth_src`; today only ARP checks, `arp.rs:50`) | — |
| Eth dst wrong unicast | Existing drop (`mod.rs:278,342`) pre-dispatch | — |

Each row has its own counter (§28.3) so `voidgate stats` shows *why*, not just totals.

## 17. Rate limiting — `vg-ratelimit.apsvc`

Token buckets over ticks, integer math, burst = rate unless stated. Buckets: global-log, ICMP-to-us, per-rule-log (slot per rule with `rate≠0`), REJECT-generation.

| Limiter | Rate | Burst | Empty ⇒ |
|---|---|---|---|
| Global sampled-log | 10/s | 60 | Verdict unchanged; skip entry, `log_suppressed++` |
| Per-rule log (if set) | 1..1000/s per rule | = rate | Same, per-rule |
| ICMP echo-request to us | 1/s | 4 | DROP (`icmp_ratelimited++`) |
| REJECT generation | 10/s | 20 | Downgrade to silent DROP |
| ARP requests for our IP | 10/s | 20 | Ignore request |
| NEW **inbound** flow creation (hardening D.5) | 50/s | 100 | DROP silently (`inbound_new_ratelimited++`) |
| NEW outbound creation (Phase 2 option) | off default | — | DROP new (`newflow_ratelimited++`) |
| ICMP errors (all types to us) | 10/s | 20 | DROP (`icmp_err_ratelimited++`) |

## 18. Profiles — signed preset **files** (`/System/Services/Voidgate/profiles/*.rules`)

Profiles are **data files in VOIDGATE1 grammar** (§23), Creator-signed (`.sig` sidecars, domain `PurpleOS/VOIDGATE-PROFILE/v1\0`), hashed in manifest + components.manifest (§21). `vg-persist` loads them; `vg-policy` applies them. Nothing profile-shaped is compiled anywhere — not in the kernel, and not even in engine code (the `vg-bootstrap` seed, §11.10, is generated from `desktop.rules` at build time, so the file remains the single source).

File-header common to all: `profile=<name>`, `enabled`, `default_in/out`, then seed rules per §11 syntax. Effective behaviour:

### 18.1 `desktop.rules` (factory default live policy when `policy/` absent/corrupt)

`default_in=drop`, `default_out=allow`, `enabled=1`. Seeds: one stored rule `allow input icmp type=8 state=new label="ping-in"` (deletable for stealth). DHCP bootstrap is implicit I4, not a stored rule. Established/Related (I5) + default-drop gives "outbound works, inbound invisible".

### 18.2 `server.rules`

As desktop, minus assumptions: no service ports seeded (admin adds e.g. ssh rule; stack has no listener yet, §2.2).

### 18.3 `lockdown.rules`

`default_in=drop`, `default_out=drop`. Output seeds in order: (1) `allow output udp dport=68 owner=system:dhcp`, (2) `allow output udp dport=53 owner=system:dns`, (3) `allow output udp dport=123` (NTP-shaped), (4) ping-in rule as desktop. Apps get `-EPERM` until owner rules/prompts allow them (Phase 4).

### 18.4 `developer.rules`

`default_in=allow` + snapshot `log-implicit` flag (sampled inbound logging), `default_out=allow`, no seeds. Shell/GUI warn on activation.

### 18.5 `off.rules`

`enabled=0` with defaults recorded; applying it is the master-off transition (§13), always confirm-prompted and audit-logged.

Applying any profile replaces live chains; previous snapshot retained as rollback generation (§23.5). `GET_POLICY.profile_name` reports last-applied preset or `custom` once rules diverge (dirty tracking in snapshot metadata, persisted in policy header).

## 19. Per-user and per-app attribution — kernel snapshots identity, engine matches

### 19.1 Outbound

At `LOCAL_OUT`, the **kernel call site** snapshots current-task identity into `PacketCtx` (§8) — uid + AppId hash (kernel computes hash via `vg_current_identity` helper logic internally; engine never sees the `AppId` string or `Task` struct). `vg-core` invoked from arbitrary poll contexts for *kernel-generated* segments uses the owner captured at session creation (§32 row 3), never "whoever is polling now". Control paths (syscalls) may use `vg_current_identity` import; packet paths must not.

### 19.2 Kernel-service tagging

| Tag | Set by (kernel call site) |
|---|---|
| `Dns` | `dns::exchange` |
| `Dhcp` | `dhcp::send_dhcp_packet` |
| `IcmpReply` | `mod.rs` `send_icmp_reply` |
| `Arp` | ARP path (hook-internal, not chain-matched) |
| `Http`/`Https` | HTTP/TLS entry points via `tcp::stream_*` — Phase 2 tagging; until then calling-task owner (documented interim) |
| `System` | `ping()` from kernel self-test contexts |

Service tag beats task owner for Output matching (lockdown DNS works, §18.3) while the flow records both (§11.8).

### 19.3 Inbound

New ⇒ no owner. Reply ⇒ flow initiator's owner (§15.7). An Input rule with non-`Any` owner therefore matches only flow-attributed packets — never inbound-new. Shell help and GUI copy state this explicitly.

### 19.4 Prompt flow (Phase 4; `vg-appolicy` + manager)

First NEW outbound from an unknown owner under prompt-enabled policy: evaluator returns internal-only `Prompt` verdict (never a wire action) → socket call fails `-EAGAIN`-style *without blocking* → `vg-appolicy` caches owner 5 min (16 entries, default-deny) + raises event → manager/GUI prompts Allow-once (RAM session set, logout-cleared) / Always (owner rule via §24) / Block (nothing). App retry then succeeds/fails naturally. **No syscall blocks on human input.**

## 20. Raw-network handling — kernel stub parses, engine decides

- `SYS_PURPLE_NET_SEND_RAW`: existing cap/length checks (`purple_abi.rs:1862`) → kernel stub parses Eth→IPv4 (fail ⇒ `-EINVAL`) → LOCAL_OUT dispatch with caller owner. DROP ⇒ `-EPERM`. Non-IP ethertypes: ARP goes to ARP hook; others match only `Any`-proto owner rules under Output defaults (documented limitation; lockdown default covers it).
- `SYS_PURPLE_NET_RECV_RAW`: **structural fix required.** Today it pulls frames straight from NIC ops (`purple_abi.rs:1901`), competing with the stack. Target: single RX path (`process_packet` first), raw-receive = tap consumer of copies (bounded tap queue = Phase-3 design note). Interim Phases 1–2: frames read directly are LOCAL_IN-evaluated with owner=caller before delivery; DROP returns `-EAGAIN` (leaks nothing). Either way `PURPLE_CAP_RAW_NET` is necessary, never sufficient.

## 21. AegisDetect coordination — verification of every voidgate file

**Principle: AegisDetect (`src/security/aegis_detect.rs`) remains the sole trust authority for the whole system.** Voidgate files are verified exclusively through its primitives (Creator RSA-2048 anchor, `verify_control_file`, component-manifest SHA-256, `verify_application` for the manager). Voidgate introduces no new keys, no second verifier, and no bypass flag. Engine-side semantic validation (grammar, ranges, dependencies) is *in addition to*, never *instead of*, AegisDetect checks.

### 21.1 Verification matrix (exact)

| Artifact (under `/System/Services/Voidgate/`) | AegisDetect entry point | Algorithm / key | Failure action |
|---|---|---|---|
| `manifest.voidgate` | `verify_control_file(path, b"PurpleOS/VOIDGATE/v1\0", bytes)` (`aegis_detect.rs:167`) | RSA-2048 PKCS#1 v1.5 + SHA-256, Creator key, `<path>.sig` 512-hex sidecar | **Halt boot** (engine present-but-broken, §21.5) |
| `modules/*.apsvc` (each) | New `verify_service_module(name, bytes)`: RSA-2048 over `PurpleOS/VOIDGATE-SERVICE/v1\0 ‖ bytes`, 512-hex trailer (same scheme as `verify_driver`, domain-separated, `:220`) — plus manifest SHA-256 cross-check, CRC-32, ABI-major/caps, W^X, bounds (loader order §21.5) | Creator key | Required service ⇒ halt; optional (phase-gated no-op) service ⇒ refuse that file, continue degraded, audit — **only** if manifest marks it `required=0` |
| `profiles/*.rules` (+`.sig`) | `verify_control_file(path, b"PurpleOS/VOIDGATE-PROFILE/v1\0", bytes)` | Creator key, sidecar | That profile cannot be applied (`-EIO`/shell error); boot falls back per §23.4 (policy → desktop profile → bootstrap seed). If `desktop.rules` itself fails *and* no valid policy exists ⇒ bootstrap seed path, audit loudly |
| `VERSION`, `schemas/*`, `licenses/*` | Component-manifest SHA-256 (`verify_component_manifest`, `:49`) + manifest-listed hashes | SHA-256 vs `/System/components.manifest` | Manifest failure ⇒ existing `halt_boot` path (`:38-41`) |
| `policy/voidgate.rules.{a,b}` | **Not** Creator-signed (mutable, §21.4). `vg-persist` verifies: CRC32 + SHA-256 hash-chain link + full grammar/semantic validation. AegisDetect's role: none directly (its primitives are not involved) — stated plainly so nobody oversells it | CRC32 + SHA-256 chain | Slot rejected ⇒ try other slot ⇒ signed desktop profile ⇒ bootstrap seed; audit each step |
| `bin/voidgate-manager.apapplication` (P4) | `verify_application` (`:334`) Ed25519 over `PurpleOS/APAPPLICATION/v2\0`, `trust.policy` signers | Publisher Ed25519 keypair per trust policy | Launch refused; engine unaffected (manager is optional, §9.3) |

### 21.2 Domain separation (why new purpose tags)

Existing domains: `PurpleOS/COMPONENTS/v1` (manifest), `PurpleOS/ZYRIX-REPO/v1`, `PurpleOS/APAPPLICATION/v2`. Voidgate adds `PurpleOS/VOIDGATE/v1` (manifest file), `PurpleOS/VOIDGATE-SERVICE/v1` (module binaries), `PurpleOS/VOIDGATE-PROFILE/v1` (profile files). Purpose: a signature made for one artifact class can never verify as another class (no cross-protocol replay between drivers, services, profiles, apps), and `verify_service_module` is a *distinct* function from `verify_driver` even though the RSA mechanics are identical — the kernel change is a thin domain-prefixing wrapper in `aegis_detect.rs` (§35.1), not new cryptography.

### 21.3 Component-manifest integration

The disk builder (`mkaegisfs_disk`, §35.3) lists **every immutable file** under `/System/Services/Voidgate/` (modules, manifest, VERSION, profiles+sigs, schemas, licence — everything except `policy/`) in `/System/components.manifest` in the existing strict format (`<sha256hex>␣␣<path>`, sorted ascending, `aegis_detect.rs:68-105`). Consequences, all inherited for free: full-content hashing at boot when a manifest exists or `signed-components` is set; tamper with any immutable voidgate file ⇒ verification failure ⇒ `halt_boot("native component manifest failed verification")` before the service loader even runs. Mutable `policy/` files are excluded by design (§21.1) — their integrity model is §21.4.

### 21.4 Mutable policy trust model (stated residual risk)

Runtime-changed policy cannot be Creator-signed (the Creator private key is external and must stay there). Instead: each saved generation embeds `prev_sha256` = SHA-256 of the previous file's bytes (genesis = 64 zeroes), its own CRC32, generation counter, and full grammar validation by `vg-persist`. Boot load verifies chain continuity *within the A/B pair as far as both slots exist* and CRC per slot. A privileged local writer can recompute the chain — accepted residual risk, identical in kind to any root-writable config on this OS, and strictly stronger than plain CRC. Phase-3b option (recorded, not promised): admin Ed25519 signing via a `trust.policy` System signer whose private key lives in the manager's protected store — only if such a store is ever designed; until then **no document/UI may claim policy files are "signed"**. Immutable files *are* signed (§21.1) and may be claimed as such. **Engine downgrade (hardening D.9, residual risk stated):** restaging an older *validly signed* engine+manifest is indistinguishable from a legitimate rollback without a monotonic hardware counter (none exists on this platform). Mitigation is procedural, not cryptographic: the manifest `engine=` epoch is covered by the image's signed components.manifest, so a downgrade requires producing a (Creator-signed) image containing the older epoch — i.e. it is a deliberate image-producer act, auditable at build time, never a runtime-only action. No runtime epoch counter is claimed.

### 21.5 Loader verification order (fail-closed, first failure wins)

```text
0. **Read-once rule (hardening D.2):** every file is read into kernel/service-owned memory FIRST and hashed/verified against those in-memory bytes. No check-then-reopen by path anywhere in loader or `vg-persist` — a privileged writer swapping bytes between verify and use finds nothing to win, because the verified copy is the copy that executes/loads.
1. manifest exists? ──no──► engine-absent path (§6.3/§31)   [directory present but manifest missing = broken ⇒ halt]
2. verify_control_file(manifest) ──fail──► halt_boot("voidgate manifest signature failed")
3. parse manifest (§9.5) ──fail──► halt_boot("voidgate manifest invalid: <reason>")
4. for each file entry in load_order:
   a. file exists, size ≤ cap ──fail──► required? halt : skip+ audit
   b. SHA-256 == manifest hash ──fail──► halt (required) / skip (optional)
   c. modules only: verify_service_module ──fail──► halt (required) / skip (optional)
   d. modules only: header magic/type/version → ABI major → capability mask
      → CRC32 → section/table bounds + overlap → entry-in-text → W^X map
      → relocations via ksym (unknown import rejects) → register Running
   e. entry_init: svc_register/svc_lookup (§10.4) ──nonzero/missing dep──►
      required ⇒ halt_boot("voidgate service <name> failed init") / optional ⇒ unregister, continue
5. vg-persist initial load (§23.4): signed profile or A/B policy or seed → snapshot active
6. vg-core flips READY (registry) → dispatch leaves emergency posture atomically
```

Boot-log lines mirror APDRV's loaded/skipped/failed-with-reason accounting (`voidgate: <n> loaded / <n> skipped / <n> failed`, §9.3 optional semantics), printed to serial + audit `FwPolicy detail="engine-load …"`.

### 21.6 Key custody and rotation

Signing keys stay outside the repo (existing `.purpleos-keys/` / `keys/` external discipline; build script takes passphrase via env, never committed, `DRIVER_ABI.md:150-168` pattern). Rotation/revocation = restage re-signed modules+manifest+components.manifest, reboot — the APDRV model. Voidgate code must never embed, generate, or accept a private key at runtime.

## 22. eBPF integration contract (Phase 5; `vg-ebpf.apsvc`)

Kernel VM unchanged (`kernel/ebpf.rs`: 8 programs × 256 insns, forward-only verifier, `NetFilter=1` hook defined, zero net callers). The **service** attaches it:

- Context words (u32): `0=hook,1=proto,2=src_ip,3=dst_ip,4=src_port,5=dst_port,6=tcp_flags,7=icmp type<<8|code,8=pkt_len,9=state,10=owner_uid,11=app_hash_lo,12=app_hash_hi,13=service,14=iface,15=0`.
- Returns: `0=PASS` (continue to user chains), `1=DROP`; anything else ⇒ PASS + `ebpf_bad_return++`. eBPF can never ALLOW-skip rules.
- Placement: §12 step 3 (after implicit chain) — tightens only.
- Loading: via `vg_ebpf_*` imports (§10.5) from the `NET_ADMIN`-gated control op; RAM-only (persistence out of scope); executions/drop counted in inspector stats; `voidgate ebpf unload` kill-switch.
- Until Phase 5 the file ships as registered PASS-through (§9.3).

## 23. Persistence format (`VOIDGATE1`), file layout, boot loading, rollback

### 23.1 Files

Live policy: `/System/Services/Voidgate/policy/voidgate.rules.a` and `.b` (A/B slots). Factory presets: `/System/Services/Voidgate/profiles/*.rules` (§18). One system-wide policy (per-user expression via owner rules inside it; no per-user files — two files fighting over defaults is un-auditable). Max 8192 B/file, lines ≤128 B, printable ASCII, `\n` endings — same bounded-text discipline as `preferences.rs`, security rules replaced by §21.4.

### 23.2 Grammar (exact; `schemas/policy.schema` is the staged human copy)

```text
VOIDGATE1
generation=<u64>
prev_sha256=<64 hex | 64 zeros at genesis>
profile=<desktop|server|lockdown|developer|off|custom>
enabled=<0|1>
default_in=<allow|drop>
default_out=<allow|drop>
set.<id>.cidr=<ipv4>/<prefix>              (≤32 per set, id 1..=8)
rule.<id>.chain=<input|output>  ·enabled=<0|1>  ·action=<allow|drop|reject>  ·log=<0|1>
rule.<id>.proto=<any|icmp|tcp|udp>
rule.<id>.src=<any|cidr:<ipv4>/<prefix>|set:<id>>
rule.<id>.dst=<any|cidr:<ipv4>/<prefix>|set:<id>>
rule.<id>.sport=<any|<port>|<lo>-<hi>>     ·dport=<same>
rule.<id>.tcpflags=<any|<REQ>/<MASK> letters FSRPAU>
rule.<id>.icmp=<any|<type>|<type>/<code>>
rule.<id>.state=<any|new|established|related|invalid>   (comma list allowed)
rule.<id>.owner=<any|uid:<n>|app:<hex64>|system:<dns|dhcp|http|https|icmp-reply|arp|system>>
rule.<id>.iface=<any|wire|lo>   ·len=<any|<min>-<max>>
rule.<id>.label=<≤24 [A-Za-z0-9 _.-]>
… rule blocks …     crc32=<8 hex over all preceding bytes>
```

Canonical encode order (header, sets sorted, rules sorted by id) makes CRC + hash-chain deterministic. Decode is strict: unknown/duplicate keys, incomplete rule block, any §11.3 validation failure ⇒ reject whole file.

### 23.3 Identity across reboot

`generation` bumps per successful save; rule ids persisted (next-id = max+1 at load). `profile=` is *verified* on decode: recompute the named preset's rule set; mismatch ⇒ treat as `custom` (header is advisory, never trusted for semantics).

### 23.4 Boot sequence (exact placement)

After storage mount + `enforce_boot_policy()` + accounts, with `ksym::init()` done, **before** substantive packet polling (NIC/APDRV bring-up may proceed in parallel-independent boot order, but shell/desktop network use starts after — the §6.3 emergency posture covers any frame that arrives earlier):

1. Generic loader: §21.5 steps 1–4 (manifest → modules → init registrations).
2. `vg-persist` initial load, in order: (a) higher-generation valid slot of `policy/{a,b}` (CRC + chain + grammar); (b) `profiles/desktop.rules` (AegisDetect-verified §21.1); (c) `vg-bootstrap` seed (§11.10). Each step audit-logged; (a) is the normal path after first save.
3. `vg-policy` activates the snapshot; `vg-core` flips READY (§10.4 step 3). Emergency posture ends atomically at the flip — there is no instant with an empty allow-all table.
4. Phase 4: app runtime launches `voidgate-manager.apapplication` (System scope) if present.

### 23.5 Save / reload / rollback

- Mutations (syscall/shell) mark dirty. Explicit `SAVE` (shell `voidgate save` / syscall §24): `vg-persist` encodes canonical form with `prev_sha256` = hash of currently-active file bytes, writes the **inactive** slot via `vg_vfs_write`, `vg_vfs_sync`, then flips preferred-slot. Write failure ⇒ error, memory policy unchanged, still dirty (session-only, preferences-style reporting on read-only media).
- Auto-save: none in v1 (Phase-2 candidate: 60 s debounce behind a settings toggle, default off).
- `RELOAD`: re-read files per §23.4(2) (re-verifying signatures/hashes — never trust cached), swap snapshot.
- `ROLLBACK`: activate previous in-memory generation; files unchanged until next SAVE.
- Crash mid-save: torn slot fails CRC at boot ⇒ other slot (§23.4) — torn-write safe by construction.

### 23.6 What persists vs. what is RAM-only

Persisted: rules, sets, defaults, enabled, profile name, generation, id-counter basis. RAM-only: conntrack, counters (reset per boot, rule-hit monotonicity within boot only), log ring, rate buckets, prompt cache, session allows, eBPF programs.

## 24. Syscall ABI (Purple native, Category 12 — thin kernel stubs)

### 24.1 Numbers (verified free)

| Number | Name | Stub behaviour → engine op |
|---|---|---|
| `0x10C0` | `SYS_PURPLE_VOIDGATE_GET_POLICY` | cap-check → `vg-core.control(GET_POLICY)` |
| `0x10C1` | `SYS_PURPLE_VOIDGATE_SET_PROFILE` | → persist/policy apply profile file by id |
| `0x10C2` | `SYS_PURPLE_VOIDGATE_ADD_RULE` | copy+validate → policy append |
| `0x10C3` | `SYS_PURPLE_VOIDGATE_DEL_RULE` | → policy delete |
| `0x10C4` | `SYS_PURPLE_VOIDGATE_LIST_RULES` | → policy chunk read |
| `0x10C5` | `SYS_PURPLE_VOIDGATE_SET_DEFAULTS` | → policy defaults/enabled |
| `0x10C6` | `SYS_PURPLE_VOIDGATE_FLUSH` | → revert to desktop profile snapshot |
| `0x10C7` | `SYS_PURPLE_VOIDGATE_GET_STATS` | → inspector aggregation |
| `0x10C8` | `SYS_PURPLE_VOIDGATE_CONNTRACK` | op-param LIST/FLUSH → conntrack |
| `0x10C9` | `SYS_PURPLE_VOIDGATE_PERSIST_OP` | SAVE/RELOAD/ROLLBACK → persist |
| `0x10CA` | `SYS_PURPLE_VOIDGATE_TEST_PACKET` | → inspector dry-run |
| `0x10CB` | `SYS_PURPLE_VOIDGATE_SET_OP` | → policy sets |
| `0x10CC` | `SYS_PURPLE_VOIDGATE_GET_LOG` | → logging drain |
| `0x10CD` | `SYS_PURPLE_VOIDGATE_PROMPT_OP` | Phase 4 list/decide → appolicy+manager |
| `0x10CE–0x10CF` | reserved | |

**Stub contract (the kernel's entire voidgate syscall code):** (1) if no READY `voidgate.core` registration ⇒ `-ENOSYS` (+ audit `CapDenied detail="voidgate:engine-absent"`); (2) capability check (§25); (3) `safe_copy_from_user` into fixed kernel buffers, `version/struct_len` check (§24.2); (4) call `VoidgateOps.control(op, kernel_arg)`; (5) `safe_copy_to_user` results. No rule/profile/conntrack logic in stubs — a grep-auditable boundary (§4.1 gate). **Consume-on-copy (hardening D.7):** log-drain style ops (`GET_LOG`, prompt reads) remove entries from the engine ring only after the kernel copy-out fully succeeds; a fault mid-copy leaves entries queued (at-least-once delivery, duplicates acceptable, loss is not).

### 24.2 Arguments & structs

Existing Purple conventions (a1..a6, validated user pointers). Multi-field structs begin `version:u32=1, struct_len:u32`; mismatch ⇒ `-EINVAL` (the ABI-evolution seam: v2 appends fields). Structs (field lists; `#[repr(C)]` at implementation, mirrored in `voidgate-abi`): `VoidgatePolicy` (out: profile_id, enabled, defaults, generation, counts, dirty), `VoidgateRuleV1` (in/out: §11.3 fields + out-only hits/bytes), `VoidgateStats` (§28.3), `VoidgateFlow` (§11.8), `VoidgateTestPkt` (ctx fields in; verdict/matched-id/classification out), `VoidgateLogEntry` (§28.4).

### 24.3 Returns

≥0 success (id/count per call); `-EPERM` capability · `-EINVAL` validation · `-ENOSPC` table full · `-ENOENT` unknown id/profile · `-EIO` persist failure · `-ENOSYS` engine absent (stub-only code) · `-EAGAIN` empty log/prompt read.

### 24.4 Capability matrix

Everything in §24.1 requires `PURPLE_CAP_NET_ADMIN` **including reads** in v1 (traffic metadata sensitivity, §5.2). Denials audit via existing `current_task_has_cap` recording (`purple_abi.rs:673`).

## 25. Capability model

| Capability | Bit | Voidgate relevance |
|---|---|---|
| `PURPLE_CAP_SYS_ADMIN` (existing) | `1<<6` | Does **not** by itself grant voidgate control in v1 (firewall admin is a distinct principal). Shell task holds `ALL` so shell works. |
| **`PURPLE_CAP_NET_ADMIN` (new)** | `1<<7` | All §24 operations; checked in kernel stubs *before* delegation |
| `PURPLE_CAP_RAW_NET` (existing) | `1<<1` | Raw send/recv (§20) — necessary, not sufficient |

Granting mechanisms unchanged (bundle manifests / `NativeContext.capabilities`; manager app requests it explicitly — grantable only to System-scope signer policy, §21.1 last row). Exec grants no caps (`execve` preserves mask today).

## 26. AegisShell CLI grammar (exact)

`voidgate` command is registered in **`/System/CLI/cmd.dtbase`** (generated from `COMMANDS` in `scripts/generate_cmd_dtbase.py`, Creator-signed at build — never hand-edited, per `AGENTS.md`) as a `ring0:voidgate` record (alias record `firewall` → same target). The shell contains **no** hardcoded `voidgate` match arm: routing resolves the record via `cmddb::lookup` and binds the handler to its `target` string only; help/usage text comes from the database record. The handler is a **delegating stub**: parse → capability-context (shell task) → same internal control calls as syscalls → format output. Engine absent ⇒ prints `voidgate: engine not loaded (/System/Services/Voidgate absent or failed — see serial/audit)` and exits nonzero. Natural grammar via `show` (`show firewall status`) likewise resolves through cmd.dtbase records, not shell constants.

```text
voidgate status | rules [input|output] | stats | flows [n] | log [n]
voidgate add <allow|drop|reject> <input|output> <proto>
    [from <cidr|any|set:N>] [to <cidr|any|set:N>]
    [sport <any|p|lo-hi>] [dport <any|p|lo-hi>]
    [icmp <type>[/<code>]] [flags <REQ>/<MASK> FSRPAU]
    [state <new|established|related|invalid|any>]
    [owner <any|uid:N|app:ID|system:dns|…>] [len <any|min-max>]
    [label "<≤24 chars>"] [--log] [--disabled]
voidgate del <id> | enable <id> | disable <id>
voidgate default input|output <allow|drop>
voidgate profile <desktop|server|lockdown|developer|off>   (loads profiles/<name>.rules)
voidgate enable|disable            (disable ⇒ warning + type-yes confirm)
voidgate flush                     (revert to desktop profile) | flush flows
voidgate set add/del/clear/show …
voidgate test packet …             (dry-run fields as add; prints verdict+rule+class)
voidgate test                      (engine self-test suite §36.2 via vg-inspector)
voidgate save|reload|rollback      (prints resulting generation + slot)
voidgate services                  (lists manifest services: name, version, READY deps — §9.3)
voidgate bypass                    (prints §32 funnel status from inspector)
```

Mutations print new generation + `not saved — 'voidgate save' to persist`. Example: `voidgate add allow output tcp to 203.0.113.10/32 dport 443 label "bank"`.

## 27. Desktop GUI and the Ring-3 manager service

Two distinct pieces, both outside the packet path:

1. **GUI pane/app** (applications repo, §9.4/§35.4): Settings → Network → Voidgate. Master toggle (confirm dialog for off/developer), profile picker (reads `profiles/` names via `GET_POLICY` + profile list from inspector), defaults toggles, rules table CRUD (dialogs mirror §26 grammar; server-side `-EINVAL` messages surfaced verbatim), sets editor, live flows (poll `CONNTRACK LIST`), stats + drops/min sparkline (successive `GET_STATS` reads), drop-log viewer (`GET_LOG` drain; rule-id → highlight row), services page (manifest list + READY status via `voidgate services` equivalent syscall data). GUI does Ring-3 syscalls only; "would this pass?" uses `TEST_PACKET`, never a GUI reimplementation of matching.
2. **`voidgate-manager.apapplication`** (Phase 4, in `bin/` §9.1): System-scope broker service launched post-boot. Owns prompt UX plumbing (subscribes `EVENT_FW_*`, presents prompts §19.4, returns decisions via `PROMPT_OP`), log export to user storage, and policy backup/restore *file copies* (never edits live policy except through syscalls). Verified by `verify_application` (Ed25519, trust policy); requires System scope for its `SYSADMIN`-adjacent rights per existing rule (`aegis_detect.rs:371`). If absent/refused: engine unaffected, prompts simply never appear (cache denies).

## 28. Logging, audit, events, and health integration

### 28.1 Security audit (kernel ring `crypto/audit.rs`; engine calls via `vg_audit_record`)

New kinds appended: `FwPolicy=7`, `FwDrop=8` (sampled mirror only). Engine records: every mutation (op, id, pid/uid from control ctx, generation), load steps (§21.5/§23.4: loaded gen, fallback reason, seed use), enable/off transitions, optional-service failures, capability denials (stub-side, existing `CapDenied` path). `secaudit` + `SYS_PURPLE_SEC_AUDIT_READ` work unchanged; `kind_str` gains strings.

### 28.2 Kernel events (`kernel/events.rs`; via `vg_event_emit`)

New bits: `EVENT_FW_DROP=1<<8`, `EVENT_FW_POLICY=1<<9`; extend `EVENT_ALL`. Non-admin filtering precedent (`poll_since_for` hides `SEC_AUDIT`): both FW kinds admin-only in v1 (traffic metadata).

### 28.3 Stats (owned by services, aggregated by `vg-inspector`, exposed via `GET_STATS`/`health`)

Per-hook verdict counters; validation counters per §16 row; conntrack `created/expired/evicted/table_full`; limiter counters (`icmp_ratelimited`, `log_suppressed`, `reject_suppressed`, `newflow_ratelimited`); `test_queries`; `bypassed_off_mode`; engine-absent stub counters (`engine_absent_drop_in/out`, kernel-side, §6.3); eBPF counters (P5); per-rule hits/bytes (§11.3). `health.rs::ExtendedDiagnostics` gains `vg_*` fields populated **through the registered stats op** (never by kernel-side policy knowledge); legacy `fw_*` fields populated from the same op during migration (§34), then removed.

### 28.4 Sampled log ring (`vg-logging.apsvc`, RAM-only)

64 entries: `tick, hook, verdict, rule_id (0=default, MAX=implicit, ebpf:<n>=special), proto, src/dst, ports|icmp, owner_uid/hash, classification`. Try-enqueue under §17 limiters; oldest overwritten. Drained via `GET_LOG`/`voidgate log`.

## 29. Concurrency, SMP, and lock ordering

### 29.1 Snapshot publication (`vg-policy` + `vg-core` readers)

Writer path (control ops only): build+validate shadow snapshot → publish by flipping active-buffer index + generation under the policy lock → readers drain (per-generation reader counters, poor-man's RCU per existing `sync/rcu.rs` precedent; real RCU is an implementation choice with identical semantics). Buffer reuse only after drain-to-zero for that generation. `vg-core` evaluate pins generation for the whole call.

### 29.2 Counters

Per-slot atomics in `vg-policy` (Relaxed increments; saturating). Reset at swap-time only where slot's rule-id changed (writer, under lock).

### 29.3 Engine locking rules (hard requirements)

- `evaluate` never allocates, sleeps, does VFS, calls `poll()`/`send_raw()`, or takes the writer lock. Cross-service calls use function pointers cached at init (§10.4).
- Each stateful service (`conntrack`, `policy`, `logging`, `ratelimit`) owns one leaf spinlock via `svc_lock_*` imports (§10.5), held only for table ops. Order if ever nested (documented in code): `policy > conntrack > ratelimit > logging > audit/event` — and `evaluate` takes at most one leaf at a time (copy out, release, then record).
- Kernel dispatch (§6) holds no locks across engine calls; registry slot load is atomic.
- SMP: `poll()` runs anywhere; all shared engine state is snapshot-immutable, atomic, or leaf-locked as above. This section is engine-internal by design — the kernel contributes only the lock import primitives.

## 30. Memory and performance budget

**Kernel image delta:** loader/registry/dispatch/stubs only — target **<8 KiB** new static data (registry slots, emergency counters, stub buffers), verified at build (§36.1). The old `firewall.rs` statics leave with deletion.

**Engine RAM (module allocations, W^X pages):**

| Consumer | Budget |
|---|---|
| All 13 `.apsvc` code+rodata (est. ≤256 KiB each cap, typical far less) | ≤ 1 MiB total loaded, by construction (caps §10.1) |
| `vg-policy` snapshots ×2 (256 rules ×≤128 B + sets + meta) | ≈ 68 KiB |
| `vg-conntrack` 128 flows + `vg-logging` ring + buckets | ≈ 20 KiB |
| **Engine working set** | **< 256 KiB typical** — vs. the alternative (same tables compiled into kernel BSS, the failure this design avoids) |

Worst-case evaluate cost: O(1) conntrack scan (≤128) + chain scan ≤256 cheap integer tests (+≤32/entry set tests). At polling-stack rates this is noise; optimising (hashing/tries) is explicitly deferred until profiling demands it. Load time: RSA verification of ≤14 files at boot is sub-second class (APDRV bundles already do comparable work).

## 31. Failure modes — fail-closed matrix

| Failure | Behaviour |
|---|---|
| `/System/Services/Voidgate/` absent | Emergency posture §6.3; serial + audit `engine-absent`; boot continues (dev images). With `signed-components`: **halt** |
| Directory present, manifest missing/corrupt/bad-sig | `halt_boot` (§21.5) — present-but-broken is never degraded silently |
| Required `.apsvc` missing / hash / signature / ABI / init failure | `halt_boot` with service name + reason |
| Optional `.apsvc` (inspector/dnsfilter/appolicy/ebpf) fails any stage | That file refused/unregistered; engine continues without feature; audit + boot-log `skipped/failed` accounting; `voidgate services` shows it |
| `vg-persist` profile signature failure | Profile unusable; boot falls back policy→desktop→seed (§23.4); applying by name errors |
| Policy slot corrupt (CRC/chain/grammar) | Other slot → desktop profile → bootstrap seed; audit each step |
| Rule/set table full | `-ENOSPC`; shell/GUI guidance |
| Conntrack full | §15.6 eviction; inbound-new never evicts |
| Engine module bug (panic/hang in Ring 0) | Same blast radius as any signed driver: possible kernel crash. Mitigations are provenance (signing), bounded tables, no-alloc hot path — stated honestly, not papered over |
| `off` requested without `NET_ADMIN` |_stub `-EPERM` + audit_ |
| Kernel image built without… | n/a — kernel has no voidgate build options to misconfigure; engine presence is a *disk* property (§4.1) |

## 32. Bypass-closure checklist (every path — implementation sign-off)

Kernel dispatch sites (§7.2) × engine READY behaviour. `voidgate bypass` (inspector) reports this table from live registration state.

| # | Path | Dispatch point | Phase |
|---|---|---|---|
| 1 | `socket::send` (stream) | LOCAL_OUT, owner=current task | 1 |
| 2 | `socket::send_to` | LOCAL_OUT | 1 |
| 3 | `tcp_exchange`/`stream_*` | LOCAL_OUT in `send_tcp_segment`; owner snapshotted into session at connect | 1 |
| 4 | UDP via socket | #2 (`send_dgram_frame`) | 1 |
| 5 | DNS TX/RX | LOCAL_OUT `service=Dns` + flow create; reply I5 | 1 |
| 6 | DHCP TX/RX | BOOTSTRAP hook (`vg-bootstrap`) | 1 |
| 7 | `ping()` TX/RX | LOCAL_OUT `service=System` + ICMP flow | 1 |
| 8 | ICMP auto-reply TX | LOCAL_OUT `service=IcmpReply` | 1 |
| 9 | ARP TX/RX | ARP hook (`vg-arp`) | 1 |
| 10 | `SYS_PURPLE_NET_SEND_RAW` | §20 parse + LOCAL_OUT + POSTROUTE | 1 |
| 11 | `SYS_PURPLE_NET_RECV_RAW` | §20 evaluate-before-delivery; tap redesign P3 | 1 interim / 3 |
| 12 | HTTP/HTTPS clients | via #3 (service tags P2) | 1/2 |
| 13 | APDRV NIC TX | only via `send_raw` ⇒ POSTROUTE (`vg-egress`); audit no new send ksym | 1 |
| 14 | Loopback peer sockets | exempt by design (§7.3) | — |
| 15 | Engine-absent window | emergency posture §6.3 at the same sites | 1 |

## 33. Extensibility

### 33.1 IPv6

When an IPv6 stack lands: `AddrMatch::Cidr6`, `family` field already in ctx/ABI (§8), ICMPv6 reuses type/code fields, `VOIDGATE2` magic for files (v1 files never silently extended). Kernel dispatch adds ethertype 0x86DD routing; engine services update by restaging. **No kernel rebuild for the firewall change itself** — only for the stack change.

### 33.2 Forwarding / NAT

Requires upstream routing/forwarding in the stack (multi-interface, FORWARD path in `mod.rs`). Engine-side: hooks 5–7 reserved (§7.1), `Forward` chain reserved, snapshot v2 gains `default_fwd`. No NAT actions exist in v1 validation.

### 33.3 Multi-NIC

`iface` matcher (§11.3) is the seam; ctx construction changes, engine restages.

### 33.4 DNS-name blocklist (`vg-dnsfilter.apsvc`, Phase 4)

Hook in resolver (`dns::resolve_auto`): suffix list ≤64×64 B (file `policy/dnsblock.list`, grammar in persist service; mutable-data rules §21.4 apply). Match ⇒ refused answer + audit. Honest limits in all UI: bypassable via raw IPs/DoH — convenience filter, not a boundary. No SNI/Host DPI, permanently.

## 34. Migration from `firewall.rs`

1. Delete `src/net/firewall.rs` and its SDK mirror copy. No shim: its only consumers (`mod.rs` inbound, `socket.rs` ×2, `health.rs` stats) migrate in the same change to registry dispatch (§7.2) and inspector stats (§28.3). `fw_*` health fields are populated from the engine op for one phase, then removed (check `scripts/` for name dependencies at implementation).
2. No data migration: old rules were never addable or persistable (§3.1) — there is nothing to import, and no importer will be written.
3. History references in `STATUS.md`/`README.md` remain as dated history; current-status lines updated per phase (§37).

## 35. File-by-file change inventory

### 35.1 Kernel (this repo `src/`) — generic plumbing ONLY (no voidgate logic)

| File | Change |
|---|---|
| `src/net/firewall.rs` | **Deleted** (Phase 1) |
| `src/kernel/sys_services.rs` (new) | Generic system-service loader (manifest parse, §21.5 order, APDRV-shared loading primitives), service registry (`svc_register/lookup/unregister`, READY flags), `VoidgateOps`/ABI structs (§10.3), emergency posture dispatch (§6.3). *Platform code, analogous to `apdrv.rs` — contains no rules/profiles/conntrack* |
| `src/kernel/ksym.rs` | Table 24→64; add §10.5 imports (`svc_*`, `vg_vfs_*`, `vg_audit_record`, `vg_event_emit`, `vg_current_identity`, `vg_sha256`, `vg_crc32`, `vg_verify_control_file`, `vg_ebpf_*`) |
| `src/security/aegis_detect.rs` | Add domain-separated `verify_service_module` (§21.2); voidgate purpose-tag constants. (Manifest/component machinery reused unchanged) |
| `src/net/mod.rs` | Dispatch sites §7.2 (BOOTSTRAP/LOCAL_IN/ARP/ping/ICMP-reply/POSTROUTE-in-`send_raw`); `pub mod firewall` removed |
| `src/net/socket.rs` | LOCAL_OUT dispatch (2 sites) |
| `src/net/tcp.rs`, `dns.rs`, `dhcp.rs`, `icmp.rs` | Dispatch + tagging + feed sites §7.2 (icmp.rs likely unchanged) |
| `src/kernel/purple_abi.rs` | Category-12 constants + delegation stubs (§24.1 contract), `PURPLE_CAP_NET_ADMIN` |
| `src/kernel/shell.rs` | `voidgate` delegating command (§26) + `show network` engine line |
| `src/crypto/audit.rs` | `FwPolicy=7`, `FwDrop=8` + strings |
| `src/kernel/events.rs` | `EVENT_FW_DROP/POLICY` bits + names |
| `src/kernel/health.rs` | `vg_*` diagnostics via stats op; `fw_*` transitional |
| `src/kernel/ebpf.rs` | Unchanged (consumed via imports by `vg-ebpf`, P5) |
| `src/main.rs` | `sys_services::init()` call per §23.4 (after ksym/AegisDetect, before network use) |
| `sdk/aegis-sdk/devos/src/net/{firewall.rs,mod.rs,socket.rs}` + `kernel/health.rs` mirror | Delete `firewall.rs` mirror; mirror dispatch changes or retire mirror (decide at implementation, §3.4) |

### 35.2 Engine sources (new)

`services-modules/voidgate/` per §9.4 (`voidgate-abi` + the vg-* logic crates + `profiles/`, `schemas/`, `licenses/`). Each crate builds standalone (`x86_64-unknown-none`), APDRV-crate style; the 13 designed services are composed by `vg-engine` into the single shipped `voidgate.core` module (§9.1 note).

### 35.3 Build & staging

| File | Change |
|---|---|
| `scripts/build_voidgate_services.py` (new) | Build crates → pack `.apsvc` (APDRV packager reuse, §10.1) → Creator-sign (external key, env passphrase) → sign profiles/manifest sidecars → emit `manifest.voidgate` with hashes → stage to `build/services_voidgate/` |
| `scripts/verify_voidgate_services.py` (new) | Host mirror of §21 checks (CI gate; no QEMU needed for signature/hash/grammar failures) |
| `build/mkaegisfs_disk` (via its staging code) | Stage `build/services_voidgate/` → `/System/Services/Voidgate/`; add immutable files to `components.manifest` (sorted, §21.3); exclude `policy/` |
| `scripts/test_qemu_voidgate.py` (new) | §36.3 scenarios |

### 35.4 Docs & apps repo

| File | Change |
|---|---|
| `docs/VOIDGATE_FIREWALL_DESIGN.md` | This document |
| `docs/VOIDGATE_IMPLEMENTATION_PLAN.md` (new, Phase 0) | Task-level implementation checklist mirroring §37 |
| `docs/SYS_SERVICES.md` (new, Phase 1) | Generic loader/registry/`.apsvc` format spec (extracted from §10/§21 so future non-voidgate services have a home spec) |
| `docs/AEGIS64_USERSPACE_ABI.md` | Category 12 (§24) |
| `docs/ARCHITECTURE.md`, `README.md`, `STATUS.md` | Per-phase status lines |
| *(apps repo)* Settings pane, `voidgate-manager` sources | Phase 4 (§27) — never in this repo |

## 36. Testing architecture

### 36.1 Build gates (every phase)

`cargo check` kernel (default + `signed-components`); **grep gate:** no voidgate rule/profile/conntrack symbols in `src/` beyond §35.1 list (the §4.1 constraint made mechanical); **dispatch-inventory gate (hardening D.8):** `verify_voidgate_services.py` asserts the §32 table against live source — every `send_raw` caller and every `SYS_PURPLE_NET_SEND_RAW/RECV_RAW` path in `src/` must appear in the table with a dispatch site, so a new send path cannot silently bypass the engine; kernel `.bss`/image size delta <8 KiB statics (§30); `voidgate-abi` size/offset assertions vs kernel ABI (§10.3); `verify_voidgate_services.py` green; existing `posix test` + `nativetest` QEMU suites green.

### 36.2 Engine self-test (`voidgate test`, via `vg-inspector`)

Deterministic fake-clock cases (minimum): CIDR boundaries; port src/dst independence (the old either-port bug as regression); TCP flag masks; ICMP type/code; first-match + disabled-skip; defaults; validation rejects (prefix 33, lo>hi, ICMP+ports, Forward, bad label, set 9); conntrack TCP lifecycle + expiry; UDP reverse-match; ICMP pairing + unsolicited-reply Invalid; Established-bypasses-DROP then flush-kills (§12); rate limiters; martian table (§16); `VOIDGATE1` round-trip + corrupt-CRC/hash-chain rejection; `TEST_PACKET` purity (no flow, no counters); snapshot-swap generation safety (unit-sequential simulation; SMP stress in QEMU).

### 36.3 QEMU integration (`scripts/test_qemu_voidgate.py`)

Boot signed image; serial-drive shell. Scenarios: (1) boot ⇒ `voidgate status` READY/desktop, `voidgate services` lists the registered engine (`voidgate.core` today; the 13-service layout is the design target); (2) ping-in allowed desktop, denied after deleting ping rule; outbound works desktop, `-EPERM` under lockdown while DHCP still acquires (bootstrap proof); (3) **restage-without-kernel-rebuild:** rebuild only `vg-policy`, restage image, assert kernel hash unchanged + new behaviour live (the §4.1 proof); (4) tamper one module byte ⇒ boot halts with AegisDetect/voidgate reason marker; tamper `policy/` slot ⇒ boots on other slot/profile with audit trail; (5) missing engine (image built without services) ⇒ emergency posture: shell up, network inbound dead, DHCP works, banner/audit say so; with `signed-components` ⇒ halt; (6) persistence across reboot (add→save→reboot→same ids); (7) raw-send bypass attempt denied under lockdown; POSIX guest outbound `-EPERM`; (8) 256-rule + 60 s scan soak, `syshealth` HEALTHY, no panic markers. Inbound TCP *delivery* remains expected-pending (§2.2) — verdicts asserted via counters/`TEST_PACKET`.

## 37. Phased implementation plan with exit gates

| Phase | Scope | Exit gate |
|---|---|---|
| **0 — Docs** | This doc + `VOIDGATE_IMPLEMENTATION_PLAN.md` + `SYS_SERVICES.md` draft | User approval |
| **1 — Platform + core engine** | Kernel: loader/registry/dispatch/stubs (§35.1), ksym growth, `verify_service_module`; delete `firewall.rs`. Engine: bootstrap, conntrack, ratelimit, logging, policy, core, egress, arp, inspector + no-op dnsfilter/appolicy/ebpf; profiles signed files; build/sign/stage/manifest pipeline; shell delegation | §36.1 gates; `voidgate test` core groups; QEMU scenarios 1,2,5; kernel symbol grep clean |
| **2 — Hardening** | Persist service full A/B + hash-chain (§23), REJECT generation tuning, HTTP service tagging, inspector completeness (§28.3 full counters) | QEMU 6,8; corrupt-policy fallbacks proven |
| **3 — Syscalls + raw tap** | Category-12 live (§24), RECV_RAW tap (§20), manager-less GUI readiness (documented ABI frozen) | QEMU 7; ABI doc merged |
| **4 — Per-app + manager + GUI** | `vg-appolicy` full, `vg-dnsfilter` full, `bin/voidgate-manager.apapplication`, apps-repo Settings pane (§27) | Prompt flow screenshot-verified; manager refuses gracefully when absent |
| **5 — eBPF** | `vg-ebpf.apsvc` full (§22) | eBPF DROP counted end-to-end in QEMU; PASS-through regression none |

Each phase: STATUS.md dated entry + README line, build-script/staging updates in the same change as the service that needs them.

## 38. Decisions taken in this design (and open questions)

### 38.1 Taken (implementer must not silently change)

1. **No voidgate code compiled into the kernel** — engine = signed `.apsvc` services + data files in `/System/Services/Voidgate/`; kernel = generic loader/registry/dispatch/stubs/emergency-posture only (§4.1, §6).
2. AegisDetect sole trust root; domain-separated service signatures; immutable files in components.manifest; mutable policy CRC+hash-chain with stated residual risk (§21).
3. Present-but-broken engine halts boot; absent engine = emergency posture (halt under `signed-components`) (§6.3, §31).
4. Desktop profile is the factory live policy (signed file + bootstrap seed fallback), deny-inbound/allow-outbound, stealth DROP default (§18).
5. Established/Related bypass user DROP (flush conntrack to kill) (§12).
6. Two user chains, append-only, no jump chains v1 (§11.2, §12.2).
7. One system-wide mutable policy (A/B), explicit SAVE, no auto-save v1 (§23).
8. All metadata syscalls require `NET_ADMIN` v1 (§24.4).
9. Engine code loads at boot only; updates = restage + reboot (§2.2, §21.5).
10. IPv4-only claims; Forward/NAT/IPv6 reserved (§33).

### 38.2 Former open questions — DECIDED (2026-12-16 hardening revision)

Frozen; changing any of these requires a document revision in the same change:

1. Optional services: **degrade** on failure (§9.3/§31).
2. Emergency posture: **deny-outbound** (§6.3) — no dev-convenience allow path.
3. Manager service: **yes, Phase 4** (§27) — prompts are never GUI-only hacks.
4. `signed-components` coupling: **absent engine halts** signed builds (§6.3).
5. Read-only auditor capability: **no in v1** — all §24 ops need `NET_ADMIN` (§24.4).

## 39. Glossary

| Term | Meaning |
|---|---|
| Engine | The whole voidgate system as staged files + loaded services under `/System/Services/Voidgate/` |
| Service (`.apsvc`) | One signed loadable Ring-0 module file implementing one engine job (§9.3, §10.1) |
| Registry | Kernel table of named service operation tables (§10.4) |
| READY | `vg-core` has flipped the registry flag; dispatch uses engine instead of emergency posture |
| Emergency posture | Fixed policy-free deny posture in kernel dispatch (§6.3) — **not** a firewall |
| Manifest | `manifest.voidgate`: signed load order + hashes + roles (§9.5) |
| Hook / chain / snapshot / flow / classification / martian / generation | §7, §14, §11.9, §15.7, §16, §23.3 |
| Stealth DROP | Silent discard indistinguishable from absence (§13) |

## 40. Appendix A — packet walks (worked examples)

**A.1 Unsolicited inbound SYN :22, desktop.** Parse OK → dispatch(LocalIn) → READY ⇒ `vg-core`: martians pass, classification `New`, no Input rule for :22 (ping rule is ICMP), default_in DROP → silent discard, `in_drop++`. Pre-READY/emergency: same DROP, counted `engine_absent`.

**A.2 HTTPS out, desktop.** `send()` → dispatch(LocalOut, owner=AppId-hash) → default_out ALLOW → `tcp` session flow SynSent created via conntrack feed (§32#3) → SYN-ACK inbound ⇒ Established ⇒ I5 ALLOW to `tcp::receive`. Data both ways under I5.

**A.3 DNS under lockdown.** `dns::exchange` tags `service=Dns` → Rule lockdown#2 (`owner=system:dns`) ALLOW → flow created → reply Related ⇒ I5. App's own UDP:53 ⇒ no owner match ⇒ default DROP ⇒ `-EPERM`.

**A.4 Boot DHCP, engine loading.** Frames arriving during §§21.5–23.4: emergency posture (BOOTSTRAP row) admits only pending-txn-valid replies. After READY: `vg-bootstrap` callback applies the same conditions plus profile logging. A spoofed OFFER with wrong xid/MAC dies in `dhcp.rs` validation as today.

**A.5 Restaging one service.** Fix a conntrack bug: rebuild `vg-conntrack` crate → `build_voidgate_services.py` repacks+signs only it, regenerates manifest hashes → restage image (kernel binary byte-identical) → reboot: loader verifies new signature/hash, loads in same order, READY. QEMU scenario 3 asserts exactly this.

**A.6 Tampered module.** One byte flipped in `vg-policy.apsvc`: components.manifest SHA-256 fails in `enforce_boot_policy` (or manifest cross-check/signature in loader if manifest itself were regenerated without re-signing — both fail closed) → `halt_boot` with reason; serial shows which file. The machine does not boot into an unverified firewall, nor into no firewall silently.

## 41. Appendix B — limits and constants summary

| Constant | Value | § |
|---|---|---|
| Kernel voidgate-code budget | **0** (dispatch/loader statics <8 KiB) | 4.1, 30 |
| Staged engine files | Design: 27 (13 modules + manager + manifest/sig/VERSION + 5 profiles×2 + 2 policy + 2 schemas + licence). Phase-1 shipped: 1 module + 5 profiles + 2 schemas + licence + VERSION (+ manifest/sig) | 9.1 |
| `.apsvc` file cap / manifest cap | 1 MiB / 16 KiB | 10.1, 9.5 |
| Max rules / sets / flows / log entries | 256 / 8×32 / 128 / 64 | 11, 15 |
| TCP timeouts / UDP / ICMP | 30 s / 300 s / 10 s · 30 s · 5 s | 15.6 |
| Policy file cap | 8192 B, line ≤128 B | 23.1 |
| Syscall range / new cap / audit kinds / events | `0x10C0–0x10CF` / `NET_ADMIN=1<<7` / `FwPolicy=7,FwDrop=8` / `1<<8,1<<9` | 24, 25, 28 |

## 42. Appendix C — naming conventions

- Disk: `/System/Services/Voidgate/` (capital V dir, matching `/System/Services/Compositor` precedent); files lowercase-hyphen (`vg-core.apsvc`, `desktop.rules`); numeric prefixes = load order.
- Registry names: `voidgate.<component>` (e.g. `voidgate.core`). Syscalls `SYS_PURPLE_VOIDGATE_*`. Shell word `voidgate` (alias `firewall`). Magic: container `APSVC100`, policy `VOIDGATE1`, manifest `VOIDGATE-MANIFEST 1`. Domains: `PurpleOS/VOIDGATE/v1`, `…/VOIDGATE-SERVICE/v1`, `…/VOIDGATE-PROFILE/v1` (all NUL-terminated per existing convention).
- No `fw_` identifiers survive migration (§34); `vg_` prefix = engine-side (services, counters in stats output as operators expect), kernel-side names stay generic (`sys_services`, `svc_*`).

---

## Appendix D — Hardening amendments (2026-12-16 revision)

Each amendment closes a specific flaw found by adversarial review of the
prior draft. IDs D.1–D.9 are normative references for implementers/tests.

| ID | Flaw | Fix (normative) | Where |
|---|---|---|---|
| D.1 | Signed-but-buggy evaluator returning ALLOW-all is indistinguishable from `off` (§5.3) | READY requires in-engine self-test battery (fixed vectors incl. established-allow, inbound-new drop, martians, lockdown DNS-vs-app, REJECT downgrade); any mismatch = required-service init failure ⇒ halt | §10.4 step 3, §31, §36.2 |
| D.2 | Verify-then-reopen TOCTOU on engine files (privileged writer swaps bytes post-verify) | Read-once rule: hash/verify the exact in-memory copy that executes; no path re-open after verify anywhere in loader/persist | §21.5 step 0 |
| D.3 | 64-bit AppId hash collision inherits another app's allow rules | Dual-hash owner matching (two FNV-1a seeds, both must equal) | §8, §11.6 |
| D.4 | Non-IP ethertypes (incl. IPv6 in v1) had no specified disposition | Explicit kernel-dispatch DROP + `non_ip_drop` counter before hooks | §7.1 |
| D.5 | Inbound NEW-flow flood exhausts conntrack/CPU before classification limits bite | Mandatory inbound-new token bucket (50/s, burst 100) + aggregate ICMP-error limiter, engine-side | §17 |
| D.6 | Tick wraparound corrupts timeouts/rate math at long uptimes | u64 monotonic ticks + signed-difference comparisons everywhere in engine | §8 |
| D.7 | Fault mid-copy-out loses queued log/prompt entries | Consume-on-copy: entries leave rings only after fully successful kernel copy-out (at-least-once) | §24.1 stub contract |
| D.8 | A future send path added to `src/` silently bypasses §32 | Build-time dispatch-inventory gate asserts §32 table vs live source | §36.1 |
| D.9 | Downgrade to older signed engine undetectable at runtime | Stated residual risk: epoch bound to Creator-signed image manifest (producer act, auditable); no runtime counter claimed | §21.4 |

Also frozen by this revision: §38.2 decisions (degrade optionals, deny-outbound
emergency, Phase-4 manager, signed-components halt, no auditor cap in v1),
the `cmd.dtbase`-registered shell command (no hardcoded shell arm, §26 —
per `AGENTS.md`), and the header/status clarification that today's shipped
filter is the legacy `firewall.rs`, not this design.

## Appendix E — Frozen constants checklist (implementation must match)

| Item | Frozen value | § |
|---|---|---|
| Kernel voidgate code | 0 (dispatch/loader statics <8 KiB) | 4.1, 30 |
| Modules / staged files | 13 `.apsvc` + manager (P4) = 27 files | 9.1 |
| `.apsvc` magic/type | `APSVC100` / `AEGISVC1`, version 1, file ≤1 MiB | 10.1 |
| Service ABI major | 1 (reserved low16); caps mask high16, bits 0–4 defined | 10.1–10.2 |
| Policy magic / manifest magic | `VOIDGATE1` / `VOIDGATE-MANIFEST 1` | 9.5, 23 |
| Signature domains | `PurpleOS/VOIDGATE/v1\0`, `…/VOIDGATE-SERVICE/v1\0`, `…/VOIDGATE-PROFILE/v1\0` | 21.2 |
| Rules / sets / flows / log | 256 / 8×32 / 128 / 64 | 11, 15, 28 |
| Timeouts TCP/UDP/ICMP | 30s/300s/10s · 30s · 5s (signed-diff tick math) | 15.6, D.6 |
| Policy file cap | 8192 B, line ≤128 B | 23.1 |
| Syscalls / cap / audit / events | `0x10C0–0x10CF` / `NET_ADMIN=1<<7` / `FwPolicy=7,FwDrop=8` / `1<<8,1<<9` | 24, 25, 28 |
| App owner token | Dual FNV-1a-64 (seeds in §11.6) | D.3 |
| Shell command | `voidgate` (+alias `firewall`) via cmd.dtbase `ring0:voidgate` | 26 |

---

*End of design. Architecture frozen 2026-12-16 (Appendix D). Implementation
follows §37 phases; any deviation from §§4, 6, 9–10, 21 (placement,
structure, trust) requires updating this document in the same change.*
