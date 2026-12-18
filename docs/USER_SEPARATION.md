# User/User Separation — Design

PurpleOS already separates kernel from user space (Ring 0 / Ring 3,
per-task PML4, validated `uaccess`). This document describes the
second, orthogonal boundary: **one user's processes must not reach
another user's files, processes, or IPC objects**, enforced by the
kernel on every access path — not by convention in applications.

## Identity model

- The kernel account registry (`src/kernel/accounts.rs`) holds up to
  four boot-scoped profiles (uid/gid/home), loaded from the signed
  `/System/Configuration/account.conf` (`APACCOUNT1`, AegisDetect
  verified) or provisioned defaults. Homes are created mode `0700`,
  owned by their profile.
- **Every task carries its own identity**: `uid`, `gid`, and `home`
  fields on `Task`, assigned at spawn/install from the active profile
  and by `set_current_account` at app launch. Switching the active
  profile therefore affects only *new* tasks; running tasks keep the
  identity they were spawned with. All enforcement below derives
  identity from the **calling task**, never from the global active
  profile (the previous VFS home check used the active profile, which
  let a task of user A reach user B's home after a profile switch).

## Enforcement domains

| Domain | Rule | Where |
|---|---|---|
| Filesystem namespace | `/Users/<other>/**` denied outright (open/stat/access/list), even before mode bits are consulted | `fs::vfs::check_path_access` via per-task home |
| File mode bits | Owner/group/other class of the *caller* evaluated against inode uid/gid/mode (AegisFS metadata) | `check_path_access`; POSIX `access` re-evaluates with the same classes |
| `/tmp` | Shared creation; **sticky** delete/rename — only the file owner (or root) may remove or rename over another user's file | `TmpEntry.owner_uid` in `fs::vfs` delete/rename |
| Writes outside home | Non-root writes restricted to the caller's home or `/tmp` (system areas read-only) | `posix::require_writable_path` (task-home based) |
| Signals | `kill` requires same uid or root (all signals incl. 0-probe) | `posix::posix_kill` |
| Process visibility | `/proc/tasks` lists only the caller's own users' tasks (root sees all) | `fs::vfs` procfs |
| Task control | Monitor kill/suspend/resume restricted to same-uid targets (root exempt); scheduler-policy op remains gated by the trusted monitor app identity | `app_runtime::task_control` |
| IPC channels | Purple channels are owned by their creating task's user; send/recv/close/stat by other users denied (`-EPERM`), root/SYS_ADMIN exempt | `purple_abi` channel owner fields |
| Shared memory | `SHM_MAP`/`SHM_UNMAP` require region owner-uid == caller uid (or root/SYS_ADMIN); key collisions return an ID whose mapping is still gated | `ipc::ShmRegion.owner_uid`, `purple_abi` SHM gates |
| Pipes/sockets | Possession of the fd *is* the capability (standard Unix model), unchanged | fd tables |

`wait4` was already parent-scoped (a process can only reap its own
children). Preferences and the desktop PIN were already per-profile;
they now compose with the same per-task identity (existing tasks keep
their spawning profile's identity after a switch).

## Non-goals / known residuals

- No setuid/setgid, capabilities-per-binary, or ACLs beyond
  owner/group/other mode bits.
- `/tmp` *contents* are readable by mode bits (default file creation
  modes apply); stickiness governs removal, not reading.
- Fork-frame capture validation distinguishes address spaces by CR3;
  sibling threads sharing one CR3 are a documented theoretical residual.
- GUI apps declaring capabilities in their signed manifest are still
  mediated by the existing capability checks (separate axis from uid).

## Audit trail

Every non-root denial from the VFS access check, cross-user `kill`,
channel/SHM ownership checks, and monitor task-control is recorded
in the kernel audit ring (`AuditKind::UserSepDenied`, readable via
the Purple audit syscall and the shell `secaudit` command) with the
caller pid, requested access bits, and the denied path/object.

## Verification

`usersep test` in AegisShell runs a 12-check suite (temporarily
switching the shell task between two synthetic users and restoring
it): owner home write; cross-user open/stat/access denial; own-home
read/write; `/tmp` sticky ownership; channel ownership; cross-user
signal denial; procfs per-user visibility; guest Ring3 tasks spawned
under distinct uids (cross-user open; SHM map ownership); and
`chmod` + group/other mode classes (`chmod`/`fchmod` syscalls 90/91
are implemented as part of this work).

## Post-audit corrections (2026-12-15)

An adversarial audit of this feature found and this change fixes:

- **Raw devices:** `/ssd|hdd|usb|sdxc|sdhc/` paths and raw
  `/dev/kmsg`, `/dev/fb0`, `/dev/compositor`, and block-device
  nodes now require `PURPLE_CAP_RAW_STORAGE` in
  `check_path_access` (previously group/owner bits-for-everyone
  let any non-root task read sector 0, bypassing the Purple ABI
  storage gate).
- **`/tmp` copy/redirect:** `copy_to_tmpfs` and `redirect_tmpfs`
  now enforce the destination mode check plus sticky ownership
  before overwriting an existing entry.
- **Audit completeness:** `require_writable_path`, the
  mkdir/rmdir/unlink home gates, and `chmod`/`access` denials now
  record `UserSepDenied` like the VFS wrapper does; `posix_kill`
  audit records now carry the caller pid (previously the uid).
- **Stat coherence:** `posix_stat` reports real AegisFS inode
  modes and real `/tmp` owner uid/gid/mode (TmpEntry gained an
  owner gid), so `access()` evaluates the caller's true class and
  owners can `chmod` their own `/tmp` files.
- **Monitor snapshot:** task enumeration is filtered to the
  caller's uid for non-root callers (root sees all), matching
  `/proc/tasks`.
- **Spawn identity:** `install_user_task_with_parent` now inherits
  the parent task's uid/gid/home (only parentless spawns use the
  active profile); identity fallbacks in channel/SHM/task-control
  fail closed instead of defaulting to root; `do_secaudit` gates
  on SYS_ADMIN internally; `vfs::set_mode` enforces ownership at
  the VFS layer; the audit ring grew to 128 entries and now counts
  `UserSepDenied` in denial totals.

Verified in QEMU (2026-12-15, before the 2026-12-16 hardening): `usersep test` 12/12
(incl. raw-device cap denial and audit-record checks) and POSIX core suite 12/12 passed.
The suite now runs **22 checks** (`run_user_separation_tests`, `src/kernel/posix.rs`;
checks 17–22 cover the hardening below), so the 12/12 figure is historical, not the current count.

## Post-audit corrections (2026-12-16 isolation hardening)

- **Shared-resource lifecycle (K-07):** task death (self-exit, wait4,
  orphan reap, slot reclaim) now sweeps the dead task's purple
  channels, timers, SHM attachments/regions and futex wait slots.
  SHM attachments are recorded (pid/CR3/vaddr); owner death destroys
  unattached regions and transfers ownership to a surviving attacher
  (fork-inherited unrecorded mappings orphan the region rather than
  freeing live frames). SHM key collisions across uids no longer
  return the foreign slot. Per-owner quotas: 8 channels, 8 timers,
  8 SHM regions. Deferred kills wake Stopped tasks; `poll`/futex
  waits return `-EINTR` on force-exit; `posix_kill` no longer
  terminates a running/in-syscall victim in place.
- **Per-user quotas (U-02):** max 16 live tasks per uid (root/kernel
  exempt) enforced at app launch, clone and fork; charged user
  memory (mmap/brk/native heap/fork copy/exec image) summed over a
  uid's live tasks capped at 256 MiB. Threads sharing a CR3 are
  charged once (to the space owner).
- **Username enumeration (U-04):** `/Users` listings (synthetic,
  VFS-dir and on-disk passes) show non-root callers only their own
  profile; `/System/Configuration/account.conf(.sig)` is root-only
  in the VFS access check. `0x1116/0x1117` remain Settings-gated.
- **GUI input (U-03):** raw Purple input requires the exact focused
  owner (no same-uid allowance) and is denied while locked, with
  authorization + pop atomic under the compositor lock; POSIX stdin
  reads/poll are denied to user tasks while locked; client poll and
  window creation are gated while locked and client queues flush on
  lock; runtime window creation restores the previous focus.
- **Privileged identity (U-01):** reserved IDs require proven System
  placement at launch/install/ZYRIX-verify; dispatch arms for
  Settings/Files/Monitor/ZYRIX also require System scope (carried on
  `NativeContext`); `execve` drops native identity with cap_mask.

`usersep test` now runs 22 checks (17-22 cover enumeration,
telemetry/fb gating, quota+sweep, per-user task quota, reserved-ID +
locked-poll gates, and CR0.WP/SMEP/SMAP presence).
POSIX EXT 1/10 (uname/sysinfo/clock_getres) — untouched by this
change.
