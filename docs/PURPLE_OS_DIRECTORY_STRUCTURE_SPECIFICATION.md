# PURPLE OS / AEGIS64 — FILESYSTEM DIRECTORY STRUCTURE (actual image)

> **2026-12-16 correction:** the tree in §2 below is the *original
> design*. The shipped image (ground truth: `build/mkaegisfs_disk`
> staging) differs in the ways listed in the delta table at the end
> of this file. Read the delta table as normative.

System packages use lowercase identifiers such as `terminal`,
`purple.files`, `purple.settings`, and `purple.monitor`. Drivers stage
as signed APDRVB category bundles (`/System/Drivers/<Category>.apdrvb`,
e.g. `GPU.apdrvb`, `Network.apdrvb`) with standalone `.apdrv` members
only as dev fallback — the old `gpu.apdrv` concatenation is retired.

The current bootable image uses AegisFS (builder default v3; v4 via
`--format v4`, the validated format). The guest system volume holds
`/System/Kernel/kernel.elf` and `/System/Kernel/kernel.sig`. The
separate FAT EFI System Partition holds AegisX64. See
[boot trust](AEGISDETECT_BOOT_TRUST.md) and
`docs/SECURITY_MODEL.md` for the current build. For the complete
system map see `docs/SYSTEM_OVERVIEW.md`.

**Document Version:** 1.1.0 (2026-12-16)
**Status:** Design (§1–2) + normative actual-image delta (§3)
**Kernel:** Aegis64 Native 64-bit Kernel (Pure Rust)
**Filesystem:** AegisFS v2/v3/v4 (current format v4) / GPT Partition Hierarchy

---

## 1. Executive Summary

Purple OS establishes a secure, human-readable, single-root hierarchical directory architecture. It strictly eliminates Unix-style legacy paths (`/usr/bin`, `/etc`, `/var`, `/home`) and enforces clear privilege boundaries between **Core System Components**, **System Applications**, **Dynamic Drivers**, and **User Accounts**.

### Fundamental Rules:
1. **Core Applications:** All built-in system applications reside strictly in `/System/Applications/`.
2. **Prohibited Path:** `/System/Kernel/Applications/` is **strictly prohibited and must not exist**. The kernel core is isolated in `/System/Kernel/` and does not house application packages.
3. **User-Installed Applications (actual):** third-party/user applications reside in `/Users/<account>/A/` (slot files + `USERAPPS1` index), synthesized by the VFS — not `/System/Users/<user>/Applications/` as originally designed. See delta table in §3.
4. **Subsystem Drivers:** All `.apdrv` driver modules reside in `/System/Drivers/`.

---

## 2. On-Disk Directory Hierarchy

```text
/ (PurpleRootFS)
├── Boot/                                      # Bootloader & EFI Stage Files
│   └── EFI/
│       └── Boot/
│           └── BOOTX64.EFI                    # UEFI 64-bit bootloader
│
├── System/                                    # Operating System Core Hierarchy
│   ├── Kernel/                                # Monolithic Kernel Core (NO Applications)
│   │   ├── aegis64.elf                        # Native 64-bit kernel image
│   │   └── kernel.sym                         # Dynamic export symbol table
│   │
│   ├── Applications/                          # Core System Applications
|   |   |__<app>.apapplication
│   ├── Drivers/                               # Relocatable W^X APDRV Kernel Modules
│   │   ├── Storage.apdrv                      # SATA AHCI & NVMe block storage
│   │   ├── Graphics.apdrv                     # GPU & Bochs VBE display engine
│   │   ├── Network.apdrv                      # Gigabit Ethernet (E1000, RTL8139)
│   │   ├── Audio.apdrv                        # Intel HDA & AC97 audio engine
│   │   ├── USB.apdrv                          # xHCI 3.0 & EHCI 2.0 host controller
│   │   ├── Input.apdrv                        # PS/2 & USB HID input driver
│   │   ├── WiFi.apdrv                         # 802.11 wireless network adapter
│   │   ├── Bluetooth.apdrv                    # HCI Bluetooth controller
│   │   └── Camera.apdrv                       # UVC video capture
│   │
│   ├── Frameworks/                            # Compositor & Graphical UI Toolkits
│   │   ├── Compositor.framework               # Window compositor & blit pipeline
│   │   └── PurpleUI.framework                 # Widget layout & rendering primitives
│   │
│   ├── Services/                              # Background Kernel Services & Daemons
│   │   ├── AegisDetect                        # Cryptographic integrity daemon
│   │   └── PurpleDetect                       # Peripheral discovery & inventory daemon
│   │
│   ├── Configuration/                         # System-Wide Configuration
│   │   ├── system.conf                        # OS release & scheduler policy
│   │   └── desktop.cfg                        # Screen resolution, theme, dock config
│   │
│   ├── Resources/                             # Shared Visual & Font Assets
│   │   ├── Fonts/                             # NotoSans TrueType vector fonts
│   │   ├── Icons/                             # Application and MIME type icons
│   │   └── Wallpapers/                        # Cosmic purple desktop backgrounds
│   │
│   ├── Libraries/                             # Shared Dynamic Relocatable Libraries (.lib)
│   │   └── libc.lib                           # Pure Rust ABI compatibility runtime
│   │
|── Users/                                     # User Accounts & Profiles
│   │   ├── <Username>/                        # Default Interactive User
│   │   │   ├── A/                             # User-installed .apapplication slots + USERAPPS1 index
│   │   │   ├── Desktop/                       # User desktop shortcuts & documents
│   │   │   ├── Documents/                     # User files & project files
│   │   │   ├── Downloads/                     # Downloaded artifacts
│   │   │   ├── Pictures/                      # User photos & screenshots
│   │   │   ├── Videos/                        # Video clips & captures
│   │   │   ├── Music/                         # Audio files
│   │   │   ├── Settings/                      # Per-user application configuration
│   │   │   ├── Cache/                         # Temporary render & shader caches
│   │   │   └── Trash/                         # Soft-deleted files
│   │   │
│   │   └── Admin/                             # System Administrator Profile
│   │       ├── A/                             # Administrator-installed app slots + index
│   │       ├── Desktop/
│   │       └── Documents/
│   │
│   └── .manifest.aegis                         # Cryptographic SHA-256 Trusted Baseline (Hidden)
│
└── Recovery/                                  # Mount point for Partition 3 (RO)
    └── (Dedicated fallback rescue environment, kernel, and diagnostic tools)
```

---

## 3. Application Search & Resolution Order

When the shell or desktop launcher attempts to launch an application by ID (e.g. `launch PurpleTerminal` or `launch VLC`):

1. **Per-user Application Store (non-reserved IDs):** `/Users/<active_user>/A/<slot>.apapplication`, resolved through the `USERAPPS1` index.
2. **ZYRIX System Store:** the active system path supplied by the ZYRIX coordinator (non-critical system apps).
3. **System Core Search:** `/System/Applications/<name>.apapplication`
4. **Fail-Closed Enforcement:** AegisDetect verifies the complete [application bundle](APAPPLICATION_SPECIFICATION.md) and authorizes its requested capabilities before launch. Once a candidate path is chosen, a verification failure fails the launch without searching for another copy.
5. **Invalid Locations:** Any path referencing `/System/Kernel/Applications` is rejected immediately with an invalid path error (`AFS3_ERR_INVALID_PATH`).

---

## 4. Actual shipped image — normative delta (2026-12-16)

Ground truth: `build/mkaegisfs_disk` staging + `build_uefi_disk.py` GPT
assembly. Root of the AegisFS system volume:

```
/  (AegisFS "PurpleSystem", GPT partition 2; partition 1 = FAT ESP)
├── motd
├── System/
│   ├── Kernel/{kernel.elf, kernel.sig}
│   ├── CLI/{cmd.dtbase, path.dtbase}        ← path.dtbase unsigned by design
│   ├── Core/GlassyEngine/{Configuration, Profiles, Materials}  ← Glassy runtime data
│   ├── Configuration/{desktop.cfg, account.conf(+sig, optional),
│   │                  <pin verifier, mode 0600, runtime>}
│   ├── Services/
│   │   ├── Compositor
│   │   └── Voidgate/                      ← signed service tree (only with
│   │       ├── manifest.voidgate(+sig)      --voidgate-services):
│   │       ├── modules/00-vg-engine.apsvc   signed engine + Creator-signed
│   │       ├── profiles/*.rules(+sig)       profiles (VOIDGATE-PROFILE)
│   │       └── policy/ (runtime A/B slots)
│   ├── Frameworks/Compositor.framework/compositor.conf
│   ├── Core/GlassyEngine/{Configuration,Materials,Profiles,README}
│   │                                        ← UI material/animation data,
│   │                                          staged from assets/glassy/
│   │                                          (docs/GLASSY_ENGINE.md)
│   ├── Applications/{trust.policy(+sig),
│   │   terminal,purple.files,purple.settings,purple.monitor,
│   │   netd .apapplication}
│   ├── Drivers/{CPU,RAM,GPU,Storage,Network,Input,Audio,USB,
│   │            Filesystems,ME,WiFi,Bluetooth,Camera,Graphics}.apdrvb
│   │         + standalone members {e1000,r8139,virtio-blk,
│   │            virtio-net,...}.apdrv     ← bundles staged INSTEAD of
│   │                                          standalone .apdrv where both
│   │                                          exist (dev fallback)
│   ├── Resources/{Fonts/Inter-*.ttf(+Inter.conf,LICENSE),
│   │              Icons/*.svg}
│   ├── Network/https-roots.pem(+sig)        ← only with --https-roots
│   ├── Zyrix/{db000000, repos, sources.dtbase}  ← runtime-mutable,
│   │                                              manifest-excluded
│   └── components.manifest(+sig)            ← SHA-256 baseline;
│                                              excludes path.dtbase, optional
│                                              text, Users/<acct>/A/*, System/Zyrix/*
└── Users/                                   ← VFS-synthesized at runtime
    └── <account>/A/{index, %08d.apapplication}   ← user apps (if staged)
```

Deltas from the original design above: no `/Boot/BOOTX64.EFI` on this
volume (ESP holds `AegisX64.efi` + `BOOTX64.EFI` fallback), no
`/Recovery/`, no `kernel.sym`, no `Libraries/`; user apps live under
`/Users/<account>/A/`; per-user `Desktop/Documents/Downloads` folders
are created at runtime, not staged; `.manifest.aegis` is actually
`System/components.manifest` (+ `.sig`).
