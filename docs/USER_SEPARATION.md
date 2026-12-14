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
| File mode bits | Owner/group/other class of the *caller* evaluated against inode uid/gid/mode (PurpleFS metadata) | `check_path_access`; POSIX `access` re-evaluates with the same classes |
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

`usersep test` in AegisShell runs a 10-check suite (temporarily
switching the shell task between two synthetic users and restoring
it): owner home write; cross-user open/stat/access denial; own-home
read/write; `/tmp` sticky ownership; channel ownership; cross-user
signal denial; procfs per-user visibility; guest Ring3 tasks spawned
under distinct uids (cross-user open; SHM map ownership); and
`chmod` + group/other mode classes (`chmod`/`fchmod` syscalls 90/91
are implemented as part of this work).
