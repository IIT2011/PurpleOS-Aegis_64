#!/usr/bin/env python3
"""
Generates the PurpleOS Command Database (/System/CLI/cmd.dtbase).
Computes the SHA-256 cryptographic checksum over the database records
and embeds it into the database header.
"""

import hashlib
import sys
import os
from pathlib import Path

COMMANDS = [
    # Navigation
    ("cd", "Navigation", "ring0:cd", "Change current working directory", "cd <path>"),
    ("chdir", "Navigation", "ring0:cd", "Change current working directory", "chdir <path>"),
    ("pwd", "Navigation", "ring0:pwd", "Print current working directory", "pwd"),
    ("dir", "Navigation", "ring0:dir", "MS-DOS formatted directory listing", "dir [path]"),
    ("ls", "Navigation", "ring0:ls", "Linux formatted directory listing", "ls [-l] [path]"),
    ("tree", "Navigation", "ring0:tree", "Display visual directory hierarchy", "tree"),
    ("stat", "Navigation", "ring0:stat", "Display file status and metadata", "stat <file>"),

    # File Operations & Text
    ("cat", "FileOps", "ring0:cat", "Display file contents", "cat <file>"),
    ("type", "FileOps", "ring0:cat", "Display file contents (MS-DOS)", "type <file>"),
    ("read", "FileOps", "ring0:cat", "Read and display file contents", "read <file>"),
    ("peek", "FileOps", "ring0:peek", "Peek at beginning of file", "peek <file>"),
    ("head", "FileOps", "ring0:head", "Display first lines of file", "head [n] <file>"),
    ("tail", "FileOps", "ring0:tail", "Display last lines of file", "tail [n] <file>"),
    ("grep", "FileOps", "ring0:grep", "Search for pattern in file or stream", "grep <pattern> [file]"),
    ("find", "FileOps", "ring0:grep", "Find pattern in file or stream", "find <pattern> [file]"),
    ("wc", "FileOps", "ring0:wc", "Count lines words and bytes in file", "wc <file>"),
    ("dump", "FileOps", "ring0:dump", "16-byte hexadecimal memory or file dump", "dump <file|device>"),
    ("hex", "FileOps", "ring0:dump", "Hexadecimal file dump", "hex <file>"),
    ("xxd", "FileOps", "ring0:dump", "XXD compatible hex dump", "xxd <file>"),
    ("touch", "FileOps", "ring0:touch", "Create empty file or update timestamp", "touch <file>"),
    ("create", "FileOps", "ring0:touch", "Create new empty file", "create <file>"),
    ("write", "FileOps", "ring0:write", "Write text to file (overwrite)", "write <file> <text>"),
    ("append", "FileOps", "ring0:append", "Append text to file", "append <file> <text>"),
    ("echo", "FileOps", "ring0:echo", "Display line of text or variable", "echo [text]"),
    ("copy", "FileOps", "ring0:copy", "Copy file to destination", "copy <src> <dst>"),
    ("cp", "FileOps", "ring0:copy", "Copy file (POSIX cp)", "cp <src> <dst>"),
    ("move", "FileOps", "ring0:move", "Move or rename file", "move <src> <dst>"),
    ("mv", "FileOps", "ring0:move", "Move or rename file (POSIX mv)", "mv <src> <dst>"),
    ("del", "FileOps", "ring0:del", "Delete file from filesystem", "del <file>"),
    ("rm", "FileOps", "ring0:del", "Remove file (POSIX rm)", "rm <file>"),
    ("delete", "FileOps", "ring0:del", "Delete file", "delete <file>"),
    ("mkdir", "FileOps", "ring0:mkdir", "Create new directory", "mkdir <dir>"),
    ("md", "FileOps", "ring0:mkdir", "Make directory (MS-DOS md)", "md <dir>"),
    ("rmdir", "FileOps", "ring0:rmdir", "Remove empty directory", "rmdir <dir>"),
    ("rd", "FileOps", "ring0:rmdir", "Remove directory (MS-DOS rd)", "rd <dir>"),

    # Storage & Hardware
    ("disk", "Storage", "ring0:disk", "List physical storage devices and GPT partitions", "disk [status|list]"),
    ("disks", "Storage", "ring0:disks", "List physical storage block devices", "disks"),
    ("diskutil", "Storage", "ring0:disks", "List physical disks and GPT partition layout", "diskutil"),
    ("diskpart", "Storage", "ring0:disks", "Display GPT partitions and disk layout", "diskpart"),
    ("df", "Storage", "ring0:df", "Display filesystem disk space usage", "df"),
    ("filesystem", "Storage", "ring0:df", "Filesystem status and superblock", "filesystem"),
    ("filesystems", "Storage", "ring0:filesystems", "List registered filesystem drivers", "filesystems"),
    ("mount", "Storage", "ring0:mount", "Display active VFS mountpoints", "mount"),
    ("list", "Navigation", "ring0:list", "List directory files or storage disks", "list <files|disks>"),
    ("sync", "Storage", "ring0:sync", "Synchronize cached disk writes to storage", "sync"),
    ("remount", "Storage", "ring0:remount", "Remount filesystem read-only or read-write", "remount <ro|rw>"),
    ("devices", "Storage", "ring0:devices", "List enumerated hardware peripherals", "devices"),
    ("hwinfo", "Storage", "ring0:devices", "Hardware peripheral inventory", "hwinfo"),
    ("pci", "Storage", "ring0:pci", "Scan and list PCI bus devices", "pci"),
    ("lspci", "Storage", "ring0:pci", "List PCI devices (POSIX lspci)", "lspci"),
    ("mouse", "Storage", "ring0:mouse", "PS/2 mouse controller status", "mouse"),
    ("video", "Storage", "ring0:video", "GPU framebuffer video mode status", "video"),
    ("gpu3d", "Storage", "ring0:gpu3d", "Hardware 3D command processor status", "gpu3d"),
    ("3d", "Storage", "ring0:gpu3d", "3D command processor info", "3d"),

    # GUI & Compositor
    ("compositor", "GUI", "ring0:compositor", "Native window server and framebuffer compositor", "compositor [status|start|stop|demo|render]"),
    ("gui", "GUI", "ring0:compositor", "Graphical user interface environment manager", "gui [start|stop|demo|status]"),
    ("window", "GUI", "ring0:window", "Manage desktop windows and Z-order stack", "window [list|close|focus|move|demo]"),

    # Network
    ("ifconfig", "Network", "ring0:ifconfig", "Network interface configuration and stats", "ifconfig"),
    ("ping", "Network", "ring0:ping", "Send ICMP ECHO_REQUEST to network hosts", "ping <ip>"),
    ("ping6", "Network", "ring0:ping6", "Send ICMPv6 ECHO_REQUEST over IPv6", "ping6 <ipv6|host>"),
    ("ipv6config", "Network", "ring0:ipv6config", "Show or set IPv6 address/prefix/gateway", "ipv6config [addr/prefix [gateway]]"),
    ("sock6", "Network", "ring0:sock6", "Dual-stack socket self-test (IPv6 loopback)", "sock6"),
    ("netget", "Network", "ring0:netget", "HTTPS fetch through the Ring 3 netd service", "netget <https-url>"),
    ("arp", "Network", "ring0:arp", "Display Address Resolution Protocol cache", "arp"),
    ("dhcp", "Network", "ring0:dhcp", "Acquire IPv4 lease dynamically via DHCPv4", "dhcp"),
    ("netstat", "Network", "ring0:netstat", "Display network telemetry, TCP stats, and ARP cache", "netstat"),
    ("route", "Network", "ring0:route", "Display kernel IPv4 routing table", "route"),
    ("nslookup", "Network", "ring0:nslookup", "Resolve hostname A record via DNS", "nslookup <host> [dns]"),
    ("dig", "Network", "ring0:nslookup", "DNS lookup utility", "dig <host> [dns]"),
    ("httpget", "Network", "ring0:httpget", "Fetch HTTP/1.1 URL over TCP/IP", "httpget <url>"),
    ("curl", "Network", "ring0:httpget", "HTTP client transfer utility", "curl <url>"),
    ("httpsget", "Network", "ring0:httpsget", "Fetch HTTPS URL over validated TLS 1.3 (Mozilla roots, SNTP-disciplined clock)", "httpsget <url>"),

    # Extended System & Text Utilities
    ("dmesg", "System", "ring0:dmesg", "Print kernel ring buffer diagnostic messages", "dmesg"),
    ("memdiag", "System", "ring0:memdiag", "Display heap fragmentation and memory pressure diagnostics", "memdiag"),
    ("kevents", "System", "ring0:kevents", "Display recent Unified Kernel Event Bus notifications", "kevents"),
    ("secaudit", "Security", "ring0:secaudit", "Display Aegis security audit ring buffer events", "secaudit"),
    ("syshealth", "System", "ring0:syshealth", "Display overall system health and boot phase timings", "syshealth"),
    ("ipcstat", "System", "ring0:ipcstat", "Display native IPC channel and pipe diagnostics", "ipcstat"),
    ("lscpu", "System", "ring0:lscpu", "Display CPU architecture and ISA features", "lscpu"),
    ("lsblk", "Storage", "ring0:lsblk", "List block devices and detected filesystems", "lsblk"),
    ("blkid", "Storage", "ring0:lsblk", "Probe block device filesystem signatures", "blkid"),
    ("battery", "System", "ring0:battery", "Display ACPI battery and AC power telemetry", "battery"),
    ("power", "System", "ring0:battery", "Display ACPI power status", "power"),
    ("cal", "CLI", "ring0:cal", "Display calendar for the current month", "cal"),
    ("notify", "GUI", "ring0:notify", "Send desktop notification toast", "notify [title |] <msg>"),
    ("sort", "FileOps", "ring0:sort", "Sort lines of text file alphabetically", "sort <file>"),
    ("uniq", "FileOps", "ring0:uniq", "Filter adjacent duplicate lines from file", "uniq <file>"),
    ("rev", "FileOps", "ring0:rev", "Reverse characters of each line", "rev <file>"),
    ("tac", "FileOps", "ring0:tac", "Concatenate and print files in reverse line order", "tac <file>"),
    ("nl", "FileOps", "ring0:nl", "Number lines of a text file", "nl <file>"),
    ("cut", "FileOps", "ring0:cut", "Extract fields from delimited text lines", "cut -d<delim> -f<n> <file>"),
    ("tr", "FileOps", "ring0:tr", "Translate characters in a file", "tr <from> <to> <file>"),
    ("strings", "FileOps", "ring0:strings", "Extract printable ASCII strings from file", "strings <file>"),
    ("sha256sum", "Security", "ring0:sha256sum", "Compute SHA-256 cryptographic digest of file", "sha256sum <file>"),
    ("crc32", "Security", "ring0:crc32", "Compute IEEE 802.3 CRC-32 checksum of file", "crc32 <file>"),
    ("base64", "FileOps", "ring0:base64", "Encode file bytes in Base64", "base64 <file>"),
    ("diff", "FileOps", "ring0:diff", "Compare two text files line by line", "diff <file1> <file2>"),
    ("cmp", "FileOps", "ring0:cmp", "Compare two files byte by byte", "cmp <file1> <file2>"),

    # Modules & Symbols
    ("modules", "System", "ring0:modules", "List loaded APDRV kernel driver modules", "modules"),
    ("lsmod", "System", "ring0:modules", "List kernel modules (POSIX lsmod)", "lsmod"),
    ("insmod", "System", "ring0:insmod", "Load APDRV kernel driver module", "insmod <module>"),
    ("ksym", "System", "ring0:ksym", "Display kernel symbol table exports", "ksym"),

    # System & Execution
    ("smp", "System", "ring0:smp", "Symmetric multiprocessing core status", "smp"),
    ("smptest", "System", "ring0:smptest", "Multi-core inter-processor interrupt test", "smptest"),
    ("tasks", "System", "ring0:tasks", "Process and thread task manager", "tasks"),
    ("ps", "System", "ring0:tasks", "List active tasks and CPU affinity", "ps"),
    ("posix", "System", "ring0:posix", "POSIX subsystem status and test suite", "posix [status|test]"),
    ("native", "System", "ring0:native", "Native PurpleOS 68-syscall catalog and test", "native [status|test|list]"),
    ("?", "System", "ring0:help", "Alias for help", "? [command]"),
    ("hexdump", "FileOps", "ring0:dump", "Hex dump alias", "hexdump <file>"),
    ("show", "System", "ring0:show", "Show system information sections", "show <disks|filesystem|memory|system|...>"),
    ("get", "System", "ring0:show", "Alias for show", "get <topic>"),
    ("ren", "FileOps", "ring0:move", "Rename/move alias", "ren <src> <dst>"),
    ("rename", "FileOps", "ring0:move", "Rename/move alias", "rename <src> <dst>"),
    ("remove", "FileOps", "ring0:del", "Delete alias", "remove <path>"),
    ("erase", "FileOps", "ring0:del", "Delete alias", "erase <path>"),
    ("load", "System", "ring0:load", "Load an APDRV driver module", "load [module] <name>"),
    ("task", "System", "ring0:tasks", "List tasks alias", "task"),
    ("usersep", "Security", "ring0:usersep", "User/user separation status and test", "usersep [test]"),
    ("posixtest", "System", "ring0:posix", "POSIX test suite alias", "posixtest"),
    ("nativetest", "System", "ring0:native", "Native subsystem test alias", "nativetest"),
    ("purple", "System", "ring0:native", "Native subsystem status alias", "purple"),
    ("purpletest", "System", "ring0:native", "Native subsystem test alias", "purpletest"),
    ("mem", "System", "ring0:mem", "Physical memory frame allocator and heap status", "mem"),
    ("memory", "System", "ring0:mem", "System memory statistics", "memory"),
    ("free", "System", "ring0:mem", "Free physical and heap memory", "free"),
    ("cpuinfo", "System", "ring0:cpuinfo", "CPU features and topology", "cpuinfo"),
    ("sysinfo", "System", "ring0:sysinfo", "System hardware and kernel architecture summary", "sysinfo"),
    ("uptime", "System", "ring0:uptime", "System running time and PIT counter", "uptime"),
    ("date", "System", "ring0:date", "Current date from CMOS RTC", "date"),
    ("time", "System", "ring0:time", "Current time from CMOS RTC", "time"),
    ("ver", "System", "ring0:ver", "Operating system kernel version", "ver"),
    ("version", "System", "ring0:ver", "Kernel version details", "version"),
    ("uname", "System", "ring0:uname", "Print operating system name and architecture", "uname [-a]"),
    ("whoami", "System", "ring0:whoami", "Print active user identity", "whoami"),
    ("id", "System", "ring0:whoami", "Print user and group identity", "id"),
    ("clear", "System", "ring0:clear", "Clear console display buffer", "clear"),
    ("cls", "System", "ring0:clear", "Clear console screen (MS-DOS cls)", "cls"),
    ("reboot", "System", "ring0:reboot", "Reboot computer via 8042 keyboard controller", "reboot"),
    ("restart", "System", "ring0:reboot", "Restart system", "restart"),
    ("exit", "System", "ring0:exit", "Exit current shell session", "exit"),
    ("panic", "System", "ring0:panic", "Trigger diagnostic kernel panic", "panic"),

    # Security
    ("aegisdetect", "Security", "ring0:aegisdetect", "Verify system components against SHA-256 baseline", "aegisdetect"),
    ("voidgate", "Security", "ring0:voidgate", "Voidgate firewall / network manager control", "voidgate status|rules|profile|save"),
    ("firewall", "Security", "ring0:voidgate", "Voidgate firewall (alias)", "firewall status|rules|profile|save"),
    ("verify", "Security", "ring0:aegisdetect", "Cryptographic integrity verification", "verify security"),
    ("verify security", "Security", "ring0:aegisdetect", "Full SHA-256 baseline integrity verification", "verify security"),

    # Ring 3 (Userland)
    ("ring3", "Userland", "ring3:control", "Ring 3 user mode control and diagnostics", "ring3 [info|test|fault]"),
    ("userland", "Userland", "ring3:control", "Userland subsystem control", "userland [info|test|fault]"),

    # CLI Engine & Utilities
    ("help", "CLI", "ring0:help", "Display categorized commands and command usage manual", "help [command]"),
    ("cmd", "CLI", "ring0:cmd", "Command database manager from /System/CLI/cmd.dtbase", "cmd [reload|verify|info]"),
    ("path", "CLI", "ring0:path", "Search path manager from /System/CLI/path.dtbase", "path [add|remove|reload]"),
    ("history", "CLI", "ring0:history", "Display command execution history", "history"),
    ("alias", "CLI", "ring0:alias", "Define or display command aliases", "alias [name=command]"),
    ("unalias", "CLI", "ring0:unalias", "Remove defined command alias", "unalias <name>"),
    ("export", "CLI", "ring0:export", "Set or display shell environment variables", "export [VAR=val]"),
    ("set", "CLI", "ring0:export", "Set environment variable", "set [VAR=val]"),
    ("env", "CLI", "ring0:env", "Print all exported environment variables", "env"),
    ("calc", "CLI", "ring0:calc", "Mathematical and bitwise hexadecimal calculator", "calc <expression>"),
    ("expr", "CLI", "ring0:calc", "Evaluate arithmetic expression", "expr <expression>"),
    ("which", "CLI", "ring0:which", "Locate command in /System/CLI/cmd.dtbase", "which <command>"),
    ("edit", "CLI", "ring0:edit", "In-terminal visual multi-line text editor", "edit <file>"),
    ("nano", "CLI", "ring0:edit", "Text editor (nano alias)", "nano <file>"),
    ("source", "CLI", "ring0:source", "Execute commands from batch script file", "source <script.sh>"),
    ("run", "CLI", "ring0:source", "Run script batch file", "run <script.sh>"),
    ("batch", "CLI", "ring0:source", "Batch file runner", "batch <script.bat>"),
    ("sleep", "CLI", "ring0:sleep", "Delay execution for specified seconds", "sleep <seconds>"),
    ("seq", "CLI", "ring0:seq", "Print sequence of numbers", "seq <first> [incr] <last>"),
    ("fortune", "CLI", "ring0:fortune", "Display random operating system wisdom or tip", "fortune"),
    ("tip", "CLI", "ring0:fortune", "Display productivity tip", "tip"),
    ("theme", "CLI", "ring0:theme", "Display or switch visual console color theme", "theme [name]"),
    ("color", "CLI", "ring0:color", "Change console text color", "color <hex>"),
    ("title", "CLI", "ring0:title", "Set terminal window title", "title <text>"),
    ("jobs", "CLI", "ring0:jobs", "List active background jobs and tasks", "jobs"),
    ("start", "CLI", "ring0:start", "Launch command or task in background", "start <command>"),
    ("kill", "CLI", "ring0:kill", "Terminate running task by TID", "kill <tid>"),
    ("top", "CLI", "ring0:top", "Display real-time task manager and CPU load", "top"),
    ("monitor", "CLI", "ring0:top", "System performance monitor", "monitor"),
    ("bench", "CLI", "ring0:bench", "Run CPU and memory performance benchmark", "bench"),
    ("sysbench", "CLI", "ring0:bench", "Run full system benchmark suite", "sysbench"),
    ("view", "CLI", "ring0:view", "View file with scroll pager", "view <file>"),
    ("pager", "CLI", "ring0:view", "Terminal pager for text viewing", "pager <file>"),
    ("prompt", "CLI", "ring0:prompt", "Customize interactive shell prompt format", "prompt [format]"),

    # Package management (handler bound by target in kernel shell dispatch)
    ("zyrix", "Packages", "ring0:zyrix", "ZYRIX package manager console", "zyrix <verb> [args]"),
]

# --- Command policy attributes -------------------------------------------
# These policies used to be match arms and name lists inside the kernel shell.
# They now travel in the signed database and are enforced by
# src/kernel/cmddb.rs + src/kernel/shell.rs at runtime.  The generator emits
# restrictive attributes before availability flags so a truncated policy blob
# can only lose availability, never a restriction.

# Commands exposed in the Purple Terminal (GUI shell), by target.
GUI_TARGETS = {
    "ring0:aegisdetect", "ring0:base64", "ring0:battery", "ring0:bench",
    "ring0:cal", "ring0:calc", "ring0:cat", "ring0:cd", "ring0:cmd",
    "ring0:cmp", "ring0:compositor", "ring0:copy", "ring0:cpuinfo",
    "ring0:crc32", "ring0:cut", "ring0:date", "ring0:del", "ring0:devices",
    "ring0:df", "ring0:diff", "ring0:dir", "ring0:disk", "ring0:disks",
    "ring0:dmesg", "ring0:dump", "ring0:echo", "ring0:filesystems",
    "ring0:fortune", "ring0:gpu3d", "ring0:grep", "ring0:head", "ring0:help",
    "ring0:ifconfig", "ring0:list", "ring0:ls", "ring0:lsblk", "ring0:lscpu",
    "ring0:mem", "ring0:mkdir", "ring0:modules", "ring0:mount",
    "ring0:mouse", "ring0:move", "ring0:native", "ring0:netstat", "ring0:nl",
    "ring0:path", "ring0:pci", "ring0:peek", "ring0:posix", "ring0:pwd",
    "ring0:rev", "ring0:rmdir", "ring0:route", "ring0:seq",
    "ring0:sha256sum", "ring0:smp", "ring0:sort", "ring0:stat",
    "ring0:strings", "ring0:sysinfo", "ring0:tac", "ring0:tail",
    "ring0:tasks", "ring0:time", "ring0:top", "ring0:touch", "ring0:tree",
    "ring0:uname", "ring0:uniq", "ring0:uptime", "ring0:ver", "ring0:video",
    "ring0:view", "ring0:wc", "ring0:which", "ring0:whoami", "ring0:window",
    "ring0:write",
}

# Commands reachable through the development sudo bridge, by target.
GUI_SUDO_TARGETS = {
    "ring0:alias", "ring0:append", "ring0:cmd", "ring0:copy", "ring0:del",
    "ring0:env", "ring0:export", "ring0:history", "ring0:ifconfig",
    "ring0:insmod", "ring0:jobs", "ring0:ksym", "ring0:mkdir", "ring0:move",
    "ring0:path", "ring0:prompt", "ring0:remount", "ring0:rmdir", "ring0:sync",
    "ring0:touch", "ring0:unalias", "ring0:whoami", "ring0:write",
}

# Allowed subcommands per target.  An empty value allows only no subcommand;
# an absent attribute allows everything.  The empty subcommand is always
# allowed when the attribute is present.
GUI_SUBS = {
    "ring0:tasks": "info,status",
    "ring0:devices": "info,status",
    "ring0:compositor": "info,status",
    "ring0:video": "info,status,mode",
    "ring0:gpu3d": "info,status,bench,stats",
    "ring0:window": "list",
    "ring0:ifconfig": "",
    "ring0:posix": "info",
    "ring0:native": "info,list",
    "ring0:cmd": "info,verify",
    "ring0:path": "list,show",
}

# `video mode <w> <h>` bounds: minW-maxW x minH-maxH x width alignment.
GUI_MODE = {"ring0:video": "800-1600x600-1080x8"}

# Positional argument that names a file (subject to GUI device-node checks).
GUI_FILE = {
    "ring0:cat": "first", "ring0:wc": "first", "ring0:dump": "first",
    "ring0:stat": "first", "ring0:peek": "first", "ring0:view": "first",
    "ring0:sort": "first", "ring0:uniq": "first", "ring0:rev": "first",
    "ring0:tac": "first", "ring0:nl": "first", "ring0:sha256sum": "first",
    "ring0:crc32": "first", "ring0:strings": "first", "ring0:diff": "first",
    "ring0:cmp": "first",
    "ring0:base64": "nonflag", "ring0:cut": "nonflag",
    "ring0:head": "head", "ring0:tail": "head",
    "ring0:grep": "second",
}
# Per-command overrides win over the target mapping.
GUI_FILE_OVERRIDES = {"find": "find"}

# Name used to execute the command when it differs from the target suffix.
GUI_EXEC = {"find": "find"}

# GUI filesystem operation implemented for a target.
GUI_OPS = {
    "ring0:mkdir": "mkdir", "ring0:rmdir": "rmdir", "ring0:touch": "touch",
    "ring0:write": "write", "ring0:del": "del", "ring0:copy": "copy",
    "ring0:move": "move",
}

# Subcommands allowed without sudo.  Grammar: comma-separated rules of the
# form `verb` (any arguments) or `verb/alt|alt|...` (the second word must be
# one of the alternatives; an empty alternative allows the bare verb).
GUI_RO = {
    "ring0:zyrix": (
        "status,list,info,search,policy,history,verify,plan,"
        "source/|list|test|apps,repo/list,doctor/|info|status"
    ),
}


def policy_attributes(name, target):
    attributes = []
    if target in GUI_RO:
        attributes.append(f"gui_ro={GUI_RO[target]}")
    if target in GUI_SUBS:
        attributes.append(f"gui_subs={GUI_SUBS[target]}")
    if target in GUI_MODE:
        attributes.append(f"gui_mode={GUI_MODE[target]}")
    if name in GUI_FILE_OVERRIDES:
        attributes.append(f"gui_file={GUI_FILE_OVERRIDES[name]}")
    elif target in GUI_FILE:
        attributes.append(f"gui_file={GUI_FILE[target]}")
    if name in GUI_EXEC:
        attributes.append(f"gui_exec={GUI_EXEC[name]}")
    if target in GUI_OPS:
        attributes.append(f"gui_op={GUI_OPS[target]}")
    if target in GUI_SUDO_TARGETS:
        attributes.append("gui_sudo=1")
    # Availability is emitted last: it is the only attribute truncation may drop.
    if target in GUI_TARGETS:
        attributes.append("gui=1")
    return attributes


# Must match src/kernel/cmddb.rs (MAX_POLICY_LEN / MAX_DATABASE_SIZE).  The
# kernel truncates an oversized policy blob, so fail the build instead.
MAX_POLICY_BYTES = 224
MAX_DATABASE_BYTES = 32768


def build_payload():
    lines = []
    for name, cat, target, desc, usage in COMMANDS:
        attributes = policy_attributes(name, target)
        for attribute in attributes:
            # Entries are space-separated in the kernel policy blob.
            if " " in attribute or "\n" in attribute:
                raise SystemExit(f"[ERROR] {name}: malformed policy {attribute!r}")
        policy_bytes = sum(len(attribute) + 1 for attribute in attributes)
        if policy_bytes > MAX_POLICY_BYTES:
            raise SystemExit(
                f"[ERROR] {name}: policy is {policy_bytes} bytes "
                f"(kernel limit {MAX_POLICY_BYTES})"
            )
        lines.append(f"[cmd:{name}]")
        lines.append(f"cat={cat}")
        lines.append(f"target={target}")
        lines.append(f"desc={desc}")
        lines.append(f"usage={usage}")
        lines.extend(attributes)
        lines.append("")
    payload = "\n".join(lines).encode("utf-8")
    if len(payload) >= MAX_DATABASE_BYTES:
        raise SystemExit(
            f"[ERROR] payload is {len(payload)} bytes (kernel limit {MAX_DATABASE_BYTES})"
        )
    return payload

import subprocess
import shutil

REPOSITORY_ROOT = Path(__file__).resolve().parents[1]
OPENSSL_CANDIDATES = [shutil.which("openssl")]

def get_openssl_bin() -> str:
    for cand in OPENSSL_CANDIDATES:
        if cand and os.path.exists(cand):
            return cand
    raise RuntimeError("OpenSSL executable not found.")

def get_creator_private_key():
    configured_key = os.environ.get("AEGIS_CREATOR_PRIVATE_KEY")
    if configured_key:
        configured_path = Path(configured_key)
        if not configured_path.is_file():
            raise RuntimeError(
                f"Creator RSA private key not found at explicitly supplied path: {configured_key}"
            )
        return str(configured_path.resolve())
    key_path = REPOSITORY_ROOT / "keys" / "creator_private_key.pem"
    if key_path.is_file():
        return str(key_path.resolve())
    raise RuntimeError(
        "Creator RSA private key file not found. Set AEGIS_CREATOR_PRIVATE_KEY "
        "or place the key in the repository's ignored keys directory."
    )

def sign_payload_rsa(payload: bytes, key_path: str) -> str:
    openssl = get_openssl_bin()
    cmd = [openssl, "dgst", "-sha256", "-sign", key_path]
    pass_file = Path(key_path).parent / "creator_key.txt"
    if pass_file.is_file():
        cmd.extend(["-passin", f"file:{pass_file}"])
    elif os.environ.get("AEGIS_CREATOR_KEY_PASSPHRASE"):
        cmd.extend(["-passin", "env:AEGIS_CREATOR_KEY_PASSPHRASE"])
    p = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE
    )
    sig_bytes, err = p.communicate(input=payload)
    if p.returncode != 0:
        raise RuntimeError(f"OpenSSL signing failed: {err.decode('utf-8', errors='replace')}")
    if len(sig_bytes) != 256:
        raise RuntimeError(f"Unexpected signature length: {len(sig_bytes)} (expected 256 bytes)")
    return sig_bytes.hex()

def generate_database(key_path: str = None):
    if key_path is None:
        key_path = get_creator_private_key()
    payload = build_payload()
    sig = sign_payload_rsa(payload, key_path)
    
    header = (
        f"# PURPLEOS COMMAND DATABASE\n"
        f"# SIGNER: Creator (Aegis Root Developer)\n"
        f"# KEY_ID: AEGIS-CREATOR-V1\n"
        f"# ALGORITHM: RSA-2048 PKCS#1 v1.5 / SHA-256\n"
        f"# SIGNATURE: {sig}\n"
        f"# CANONICAL PATH: /System/CLI/cmd.dtbase\n"
        f"# COMMAND COUNT: {len(COMMANDS)}\n\n"
    ).encode("utf-8")
    
    full_content = header + payload
    return full_content, sig

if __name__ == "__main__":
    if "--validate" in sys.argv[1:]:
        payload = build_payload()
        print(f"[OK] Payload validates: {len(payload)} bytes, {len(COMMANDS)} commands")
        sys.exit(0)
    out_path = sys.argv[1] if len(sys.argv) > 1 else str(REPOSITORY_ROOT / "build" / "cmd.dtbase")
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    content, sig = generate_database()
    with open(out_path, "wb") as f:
        f.write(content)
    print(f"[OK] Generated {out_path} ({len(content)} bytes, {len(COMMANDS)} commands)")
    print(f"[OK] Creator Cryptographic Signature: {sig}")
