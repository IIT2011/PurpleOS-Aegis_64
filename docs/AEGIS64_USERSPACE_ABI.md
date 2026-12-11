# Aegis64 / Purple OS Userspace ABI Specification

## 1. Calling Convention (`x86_64` `SYSCALL` / `SYSRET`)
- **Syscall Number:** `rax`
- **Arguments (1–6):** `rdi`, `rsi`, `rdx`, `r10`, `r8`, `r9`
- **Return Value:** `rax` (`>= 0` on success, `-errno` on failure)
- **Clobbered:** `rcx`, `r11` (hardware `SYSCALL` state)
- **User Virtual Address Base (`.apapplication`):** `0x0000_0080_0000_0000` (`sdk/gui/purple_gui.ld`)
- **Memory Protection:** W^X enforced (`PROT_WRITE | PROT_EXEC` rejected on `SYS_MPROTECT` and `SYS_MMAP`)

## 2. POSIX Syscall Table (`src/kernel/syscall.rs`)
- **File & Descriptor I/O:** `SYS_READ=0`, `SYS_WRITE=1`, `SYS_OPEN=2`, `SYS_CLOSE=3`, `SYS_STAT=4`, `SYS_FSTAT=5`, `SYS_POLL=7`, `SYS_LSEEK=8`, `SYS_IOCTL=16`, `SYS_PREAD64=17`, `SYS_PWRITE64=18`, `SYS_ACCESS=21`, `SYS_PIPE=22`, `SYS_DUP=32`, `SYS_DUP2=33`, `SYS_FCNTL=72`, `SYS_TRUNCATE=76`, `SYS_FTRUNCATE=77`, `SYS_GETCWD=79`, `SYS_CHDIR=80`, `SYS_RENAME=82`, `SYS_MKDIR=83`, `SYS_RMDIR=84`, `SYS_UNLINK=87`, `SYS_UMASK=95`, `SYS_GETDENTS64=217`, `SYS_DUP3=292`, `SYS_PIPE2=293`
- **Virtual Memory:** `SYS_MMAP=9`, `SYS_MPROTECT=10`, `SYS_MUNMAP=11`, `SYS_BRK=12`
- **Signals & Clocks:** `SYS_RT_SIGACTION=13`, `SYS_RT_SIGPROCMASK=14`, `SYS_PAUSE=34`, `SYS_NANOSLEEP=35`, `SYS_CLOCK_GETTIME=228`, `SYS_CLOCK_GETRES=229`, `SYS_CLOCK_NANOSLEEP=230`, `SYS_GETRANDOM=318`
- **Process & Synchronization:** `SYS_SCHED_YIELD=24`, `SYS_GETPID=39`, `SYS_FORK=57` (`ENOSYS`), `SYS_EXECVE=59` (`ENOSYS`), `SYS_EXIT=60`, `SYS_WAIT4=61`, `SYS_KILL=62`, `SYS_UNAME=63`, `SYS_SYSINFO=99`, `SYS_GETUID=102`, `SYS_GETGID=104`, `SYS_GETEUID=107`, `SYS_GETEGID=108`, `SYS_SETPGID=109`, `SYS_GETPPID=110`, `SYS_SETSID=112`, `SYS_GETPGID=121`, `SYS_GETSID=124`, `SYS_FUTEX=202` (`FUTEX_WAIT=0`, `FUTEX_WAKE=1`; waiters are `CR3`-scoped and an unwoken wait returns `-ETIMEDOUT`), `SYS_EXIT_GROUP=231`
- **Networking:** `SYS_SOCKET=41`, `SYS_CONNECT=42`, `SYS_BIND=49`

## 3. Purple Native & GUI Syscalls (`src/kernel/purple_abi.rs`, `src/kernel/app_runtime.rs`)
- **Native (`0x1000..=0x10B4`):** Audio, Input, Channel IPC, Net (`SYS_PURPLE_NET_DNS_RESOLVE=0x1066`), Capabilities (`SYS_PURPLE_SEC_CAP_DROP=0x1090`), Events (`0x10B0..0x10B1`), Audit (`0x10B2`), Health (`0x10B3`), IPC Stats (`0x10B4`)
- **GUI & App Runtime (`0x1100..=0x111B`):** `SYS_ABI_VERSION=0x1100`, `SYS_STARTUP_INFO=0x1101`, `SYS_CREATE_WINDOW=0x1102`, `SYS_CLOSE_WINDOW=0x1103`, `SYS_PRESENT=0x1104`, `SYS_POLL_EVENT=0x1105`, `SYS_WINDOW_SIZE=0x1106`, `SYS_ALLOC=0x1108`, `SYS_FREE=0x1109`, `SYS_SET_GLASS=0x110C`, `SYS_NOTIFICATION_SEND=0x1110`, `SYS_SYSTEM_TICKS=0x1118`, `SYS_SLEEP_TICKS=0x111B`
