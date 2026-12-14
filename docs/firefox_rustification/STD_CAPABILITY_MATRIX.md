# Rust `std` Capability Matrix (`x86_64-aegis64`)

> Canonical port tree: applications repository (`applications/firefox/`, docs mirror there). Gecko build frozen at the FreeType wall (patch 0031 applied, unverified); see `AI_RESUME.md`. Paths below predate the repository separation.

| Capability | Status | Backing Interface / Evidence |
| :--- | :--- | :--- |
| `alloc` / `collections` | **Executed & Verified** | `sys/alloc/aegis64.rs` 64 KiB chunked allocator over `SYS_ALLOC (0x1108)` / `SYS_FREE (0x1109)` |
| `std::sync` (`Mutex`, `Condvar`, `Once`, `Arc`) | **Executed & Verified** | `sys/sync/futex/aegis64.rs` over `SYS_FUTEX (202)` |
| `std::thread` (`spawn`, `join`, `sleep`, `yield_now`) | **Executed & Verified** | `sys/thread/aegis64.rs` over `SYS_CLONE (56)`, `SYS_MMAP (9)`, `SYS_FUTEX (202)`, `SYS_NANOSLEEP (35)` |
| `std::thread_local!` (per-thread `FSBASE`) | **Executed & Verified** | `sys/thread_local/key/aegis64.rs` using `IA32_FS_BASE` (`SYS_ARCH_PRCTL = 158`, `fs:[0]`) |
| `std::time` (`Instant`, `SystemTime`) | **Executed & Verified** | `sys/time/aegis64.rs` over `SYS_CLOCK_GETTIME (228)` |
| `std::io::{stdin, stdout, stderr}` | **Executed & Verified** | `sys/stdio/aegis64.rs` over `SYS_READ (0)` / `SYS_WRITE (1)` |
| `std::fs` (`File`, `metadata`, `read_dir`, `remove_file`, `mkdir`) | **Executed & Verified** | `sys/fs/aegis64.rs` over `SYS_OPEN`, `SYS_READ`, `SYS_WRITE`, `SYS_STAT`, `SYS_GETDENTS64`, `SYS_UNLINK` |
| `std::env` (`vars`, `var`, `set_var`, `current_dir`, `chdir`, `temp_dir`) | **Executed & Verified** | `sys/env/aegis64.rs` + `sys/paths/aegis64.rs` over `SYS_GETCWD (79)` / `SYS_CHDIR (80)` |
| `std::net` (`TcpListener`, `TcpStream`, `UdpSocket`, `ToSocketAddrs`) | **Executed & Verified** | `sys/net/connection/aegis64.rs` over `SYS_SOCKET`/`SYS_BIND`/`SYS_LISTEN`/`SYS_ACCEPT`/`SYS_CONNECT`/`SYS_GETSOCKNAME`/`SYS_GETPEERNAME`/`SYS_DNS_RESOLVE (0x111d)` (loopback `127.0.0.1` TCP + `localhost` DNS verified) |
| `std::process` (`Command`, `id`, `Pipe`, `wait`/`kill`) | **Executed & Verified (Native Spawn)** | `sys/process/aegis64.rs` + `sys/pipe/aegis64.rs` over `SYS_SPAWN_APP (0x111c)`, `SYS_PIPE2 (293)`, `SYS_WAIT4 (61)`, `SYS_KILL (62)`, `SYS_GETPID (39)` (`Command::output()` verified in QEMU; `fork`/`execve` remain `ENOSYS`) |
| Unwinding (`panic_unwind`) | **Unsupported** | Target uses `panic = "abort"` |
