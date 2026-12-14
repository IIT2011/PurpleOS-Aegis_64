# Security Audit (`Firefox Rustification — Phase IV`)

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

## 1. Verified Security Controls
- **Thread & `FSBASE` Isolation (`src/kernel/task.rs`, `src/kernel/syscall.rs`):**
  - `SYS_CLONE (56)` validates `entry_rip`, `child_rsp`, `fs_base`, and `clear_child_tid` against `USER_SPACE_MIN..USER_SPACE_MAX` via `uaccess::validate_user_range()` before creating any task.
  - `SYS_ARCH_PRCTL (158)` (`ARCH_SET_FS`) rejects non-zero `fs_base` outside `[USER_SPACE_MIN, USER_SPACE_MAX)` with `-EFAULT`.
  - `reap_task()` / `reclaim_task_at()` destroy a task `cr3` only when no other live task shares it, preventing use-after-free of shared page tables on thread exit.
- **Executable & Application Signing (`AegisDetect`, `apexec`):**
  - `purple.stdprobe.apapplication` is Ed25519-signed and authorized in Creator-signed `trust.policy` (`trust.policy.sig`).
  - `apexec` enforces `W^X` (`PAGE_WRITABLE` vs executable segments).
- **Memory & Syscall Hardening (`posix test`):** `posix_mprotect()`, `posix_munmap()`, `posix_mmap()`, and `uaccess` null/kernel pointer guards verified in live QEMU (`12/12` + `15/15` `[PASSED]`).

## 2. Remaining Security Gaps
- **TLS / HTTPS:** `rustls` certificate validation and trust-store verification are not yet integrated into `std` / userspace browser targets.
- **Process Sandboxing:** Content-process isolation (`std::process` / `fork` / `execve`) is not yet implemented (`ENOSYS`).
