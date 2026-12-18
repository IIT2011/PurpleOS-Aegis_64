# APDRVB Driver Category Registry

Registry version 1. 1113 standard categories.

> **2026-12-16:** registry is live — `mkaegisfs_disk` stages the bundles
> for CPU/RAM/GPU/Storage/Network/Input/Audio/USB/Filesystems/ME;
> unknown category IDs warn and load on member metadata (no kernel
> rebuild). Format: `docs/APDRVB_FORMAT_SPECIFICATION.md`.
IDs are stable: assigned sequentially in registry order, never reused.
Range 0xF000..=0xFFFF is reserved for vendor-private categories.
Unknown numeric IDs at load time: loader warns and proceeds on member
metadata (no kernel rebuild needed to recognize new categories).

| Numeric ID | Category ID | Human-readable name | Parent |
|---:|---|---|---|
| 1 | `CPU` | General processor | `—` |
| 2 | `CPU_X86` | x86 processors | `CPU` |
| 3 | `CPU_X86_64` | x86-64 processors | `CPU_X86` |
| 4 | `CPU_ARM` | ARM processors | `CPU` |
| 5 | `CPU_ARM64` | AArch64 processors | `CPU` |
| 6 | `CPU_RISCV` | RISC-V processors | `CPU` |
| 7 | `CPU_POWER_ARCH` | POWER processors | `CPU` |
| 8 | `CPU_MIPS` | MIPS processors | `CPU` |
| 9 | `CPU_VENDOR_INTEL` | Intel CPU-specific functionality | `CPU` |
| 10 | `CPU_VENDOR_AMD` | AMD CPU-specific functionality | `CPU` |
| 11 | `CPU_VENDOR_ARM` | Arm vendor/platform extensions | `CPU` |
| 12 | `CPU_VENDOR_QUALCOMM` | Qualcomm processor platforms | `CPU` |
| 13 | `CPU_VENDOR_APPLE` | Apple processor platforms | `CPU` |
| 14 | `CPU_VENDOR_SAMSUNG` | Samsung processor platforms | `CPU` |
| 15 | `CPU_VENDOR_MEDIATEK` | MediaTek processor platforms | `CPU` |
| 16 | `CPU_VENDOR_NVIDIA` | NVIDIA CPU platforms | `CPU` |
| 17 | `CPU_VENDOR_BROADCOM` | Broadcom processor platforms | `CPU` |
| 18 | `CPU_VENDOR_IBM` | IBM processor platforms | `CPU` |
| 19 | `CPU_VENDOR_HUAWEI` | Huawei processor platforms | `CPU` |
| 20 | `CPU_VENDOR_LOONGSON` | Loongson processors | `CPU` |
| 21 | `CPU_VENDOR_SIFIVE` | SiFive processors | `CPU` |
| 22 | `CPU_VENDOR_TENSTORRENT` | Tenstorrent processors | `CPU` |
| 23 | `CPU_MICROCODE` | Processor microcode support | `CPU` |
| 24 | `CPU_FEATURES` | CPU feature discovery | `CPU` |
| 25 | `CPU_TOPOLOGY` | Processor topology | `CPU` |
| 26 | `CPU_CACHE` | CPU cache management | `CPU` |
| 27 | `CPU_FREQ` | Frequency and performance control | `CPU` |
| 28 | `CPU_IDLE` | Processor idle states | `CPU` |
| 29 | `CPU_POWER_MGMT` | CPU power management | `CPU` |
| 30 | `CPU_THERMAL` | Processor thermal controls | `CPU` |
| 31 | `CPU_RAS` | Reliability, availability, serviceability | `CPU` |
| 32 | `CPU_MCE` | Machine-check handling | `CPU` |
| 33 | `CPU_APIC` | APIC-specific functionality | `CPU` |
| 34 | `CPU_SMP` | Multiprocessor coordination | `CPU` |
| 35 | `CPU_HYPERVISOR` | CPU virtualization support | `CPU` |
| 36 | `CPU_ACCELERATOR` | General compute acceleration | `CPU` |
| 37 | `NPU` | Neural processing units | `—` |
| 38 | `DSP` | Digital signal processors | `—` |
| 39 | `TPU` | Tensor processing accelerators | `—` |
| 40 | `FPGA` | FPGA compute support | `—` |
| 41 | `ASIC_ACCELERATOR` | Specialized ASIC accelerators | `—` |
| 42 | `CRYPTO_ACCELERATOR` | Cryptographic acceleration | `—` |
| 43 | `COMPRESSION_ACCELERATOR` | Hardware compression | `—` |
| 44 | `VIDEO_ACCELERATOR` | Video processing accelerators | `—` |
| 45 | `GPU` | General graphics processors | `—` |
| 46 | `GPU_INTEL` | Intel graphics | `GPU` |
| 47 | `GPU_AMD` | AMD graphics | `GPU` |
| 48 | `GPU_NVIDIA` | NVIDIA graphics | `GPU` |
| 49 | `GPU_ARM` | Arm graphics | `GPU` |
| 50 | `GPU_QUALCOMM` | Qualcomm graphics | `GPU` |
| 51 | `GPU_MEDIATEK` | MediaTek graphics | `GPU` |
| 52 | `GPU_IMAGINATION` | Imagination graphics | `GPU` |
| 53 | `GPU_BROADCOM` | Broadcom graphics | `GPU` |
| 54 | `GPU_VIRTIO` | VirtIO graphics | `GPU` |
| 55 | `GPU_VIRTUAL` | Virtual graphics | `GPU` |
| 56 | `GPU_COMPUTE` | GPU compute | `GPU` |
| 57 | `GPU_RENDER` | Rendering | `GPU` |
| 58 | `GPU_MEMORY` | Graphics memory management | `GPU` |
| 59 | `GPU_FIRMWARE` | GPU firmware interfaces | `GPU` |
| 60 | `GPU_DISPLAY_ENGINE` | GPU display engines | `GPU` |
| 61 | `GPU_POWER` | GPU power management | `GPU` |
| 62 | `GPU_THERMAL` | GPU thermal management | `GPU` |
| 63 | `GPU_PROFILING` | GPU performance interfaces | `GPU` |
| 64 | `DISPLAY` | Display controllers | `—` |
| 65 | `DISPLAY_ENGINE` | Display engines | `DISPLAY` |
| 66 | `DISPLAY_OUTPUT` | Display output control | `DISPLAY` |
| 67 | `DISPLAY_EDID` | Display identification | `DISPLAY` |
| 68 | `DISPLAY_DP` | DisplayPort | `DISPLAY` |
| 69 | `DISPLAY_HDMI` | HDMI | `DISPLAY` |
| 70 | `DISPLAY_DVI` | DVI | `DISPLAY` |
| 71 | `DISPLAY_VGA` | VGA | `DISPLAY` |
| 72 | `DISPLAY_LVDS` | LVDS | `DISPLAY` |
| 73 | `DISPLAY_EDP` | Embedded DisplayPort | `DISPLAY` |
| 74 | `DISPLAY_MIPI_DSI` | MIPI DSI | `DISPLAY` |
| 75 | `DISPLAY_USB_C` | USB-C display integration | `DISPLAY` |
| 76 | `DISPLAY_TV` | Television output | `DISPLAY` |
| 77 | `DISPLAY_HDR` | HDR capability handling | `DISPLAY` |
| 78 | `DISPLAY_COLOR` | Color management hardware | `DISPLAY` |
| 79 | `DISPLAY_BACKLIGHT` | Backlight control | `DISPLAY` |
| 80 | `DISPLAY_PANEL` | Internal panels | `DISPLAY` |
| 81 | `DISPLAY_BRIDGE` | Display bridges | `DISPLAY` |
| 82 | `DISPLAY_CONVERTER` | Display converters | `DISPLAY` |
| 83 | `DISPLAY_SWITCH` | Display switching | `DISPLAY` |
| 84 | `DISPLAY_MUX` | Display multiplexers | `DISPLAY` |
| 85 | `DISPLAY_CAPTURE` | Display capture hardware | `DISPLAY` |
| 86 | `DISPLAY_VIRTUAL` | Virtual display devices | `DISPLAY` |
| 87 | `DISPLAY_WALL` | Multi-display wall controllers | `DISPLAY` |
| 88 | `DISPLAY_KVM` | KVM display integration | `DISPLAY` |
| 89 | `FRAMEBUFFER` | Framebuffer devices | `—` |
| 90 | `VR` | Virtual reality display devices | `—` |
| 91 | `AR` | Augmented reality display devices | `—` |
| 92 | `HOLOGRAPHIC_DISPLAY` | Holographic display systems | `—` |
| 93 | `RAM` | General memory subsystem | `—` |
| 94 | `RAM_CONTROLLER` | Memory controllers | `RAM` |
| 95 | `RAM_DDR` | DDR memory | `RAM` |
| 96 | `RAM_DDR2` | DDR2 | `RAM` |
| 97 | `RAM_DDR3` | DDR3 | `RAM` |
| 98 | `RAM_DDR4` | DDR4 | `RAM` |
| 99 | `RAM_DDR5` | DDR5 | `RAM` |
| 100 | `RAM_LPDDR` | Low-power DDR | `RAM` |
| 101 | `RAM_HBM` | High-bandwidth memory | `RAM` |
| 102 | `RAM_GDDR` | Graphics memory | `RAM` |
| 103 | `RAM_SDRAM` | SDRAM | `RAM` |
| 104 | `RAM_SRAM` | SRAM | `RAM` |
| 105 | `RAM_NVRAM` | Nonvolatile RAM | `RAM` |
| 106 | `RAM_PERSISTENT` | Persistent memory | `RAM` |
| 107 | `RAM_ECC` | ECC memory | `RAM` |
| 108 | `RAM_RAS` | Memory reliability | `RAM` |
| 109 | `RAM_TOPOLOGY` | Memory topology | `RAM` |
| 110 | `RAM_NUMA` | NUMA memory | `RAM` |
| 111 | `RAM_HOTPLUG` | Memory hotplug | `RAM` |
| 112 | `RAM_CXL` | CXL memory | `RAM` |
| 113 | `RAM_FABRIC` | Memory fabric | `RAM` |
| 114 | `RAM_INTERLEAVE` | Memory interleaving | `RAM` |
| 115 | `RAM_SCRUB` | Memory scrubbing | `RAM` |
| 116 | `RAM_POISON` | Memory error/poison handling | `RAM` |
| 117 | `RAM_TRAINING` | Memory training interfaces | `RAM` |
| 118 | `RAM_POWER` | Memory power management | `RAM` |
| 119 | `RAM_THERMAL` | Memory thermal monitoring | `RAM` |
| 120 | `RAM_SECURITY` | Memory security interfaces | `RAM` |
| 121 | `RAM_ENCRYPTION` | Memory encryption | `RAM` |
| 122 | `RAM_COMPRESSION` | Memory compression accelerators | `RAM` |
| 123 | `RAM_CACHE` | Memory cache controllers | `RAM` |
| 124 | `RAM_BUFFER` | Memory buffer devices | `RAM` |
| 125 | `RAM_REGISTERED` | Registered memory interfaces | `RAM` |
| 126 | `RAM_UNBUFFERED` | Unbuffered memory interfaces | `RAM` |
| 127 | `RAM_DIMM` | DIMM-specific interfaces | `RAM` |
| 128 | `RAM_SPD` | Memory SPD interfaces | `RAM` |
| 129 | `STORAGE` | General storage | `—` |
| 130 | `STORAGE_CONTROLLER` | Storage controllers | `STORAGE` |
| 131 | `STORAGE_SATA` | SATA | `STORAGE` |
| 132 | `STORAGE_PATA` | Parallel ATA | `STORAGE` |
| 133 | `STORAGE_AHCI` | AHCI | `STORAGE` |
| 134 | `STORAGE_NVME` | NVMe | `STORAGE` |
| 135 | `STORAGE_SCSI` | SCSI | `STORAGE` |
| 136 | `STORAGE_SAS` | Serial Attached SCSI | `STORAGE` |
| 137 | `STORAGE_ATA` | ATA | `STORAGE` |
| 138 | `STORAGE_IDE` | IDE | `STORAGE` |
| 139 | `STORAGE_USB` | USB storage | `STORAGE` |
| 140 | `STORAGE_UASP` | USB Attached SCSI | `STORAGE` |
| 141 | `STORAGE_SD` | SD storage | `STORAGE` |
| 142 | `STORAGE_MMC` | MMC | `STORAGE` |
| 143 | `STORAGE_EMMC` | eMMC | `STORAGE` |
| 144 | `STORAGE_UFS` | Universal Flash Storage | `STORAGE` |
| 145 | `STORAGE_CF` | CompactFlash | `STORAGE` |
| 146 | `STORAGE_XD` | xD storage | `STORAGE` |
| 147 | `STORAGE_FLOPPY` | Floppy controllers | `STORAGE` |
| 148 | `STORAGE_OPTICAL` | Optical drives | `STORAGE` |
| 149 | `STORAGE_CDROM` | CD-ROM | `STORAGE` |
| 150 | `STORAGE_DVD` | DVD | `STORAGE` |
| 151 | `STORAGE_BLURAY` | Blu-ray | `STORAGE` |
| 152 | `STORAGE_TAPE` | Tape storage | `STORAGE` |
| 153 | `STORAGE_RAID` | RAID controllers | `STORAGE` |
| 154 | `STORAGE_HBA` | Host bus adapters | `STORAGE` |
| 155 | `STORAGE_FC` | Fibre Channel | `STORAGE` |
| 156 | `STORAGE_FCOE` | Fibre Channel over Ethernet | `STORAGE` |
| 157 | `STORAGE_NVME_FABRICS` | NVMe fabrics | `STORAGE_NVME` |
| 158 | `STORAGE_CXL` | CXL storage | `STORAGE` |
| 159 | `STORAGE_PMEM` | Persistent memory storage | `STORAGE` |
| 160 | `STORAGE_ZONED` | Zoned storage | `STORAGE` |
| 161 | `STORAGE_SMART` | SMART interfaces | `STORAGE` |
| 162 | `STORAGE_ENCLOSURE` | Storage enclosures | `STORAGE` |
| 163 | `STORAGE_BACKPLANE` | Storage backplanes | `STORAGE` |
| 164 | `STORAGE_EXPANDER` | Storage expanders | `STORAGE` |
| 165 | `STORAGE_MULTIPATH` | Multipath interfaces | `STORAGE` |
| 166 | `STORAGE_VIRTUAL` | Virtual storage | `STORAGE` |
| 167 | `STORAGE_VIRTIO` | VirtIO storage | `STORAGE` |
| 168 | `STORAGE_VMD` | Intel VMD | `STORAGE` |
| 169 | `STORAGE_BIOS` | BIOS storage interfaces | `STORAGE` |
| 170 | `STORAGE_UEFI` | UEFI storage interfaces | `STORAGE` |
| 171 | `STORAGE_FIRMWARE` | Storage firmware management | `STORAGE` |
| 172 | `STORAGE_POWER` | Storage power management | `STORAGE` |
| 173 | `STORAGE_HOTPLUG` | Storage hotplug | `STORAGE` |
| 174 | `STORAGE_SECURITY` | Storage security interfaces | `STORAGE` |
| 175 | `FS` | General filesystem drivers | `—` |
| 176 | `FS_BLOCK` | Block-backed filesystems | `FS` |
| 177 | `FS_RAM` | RAM filesystems | `FS` |
| 178 | `FS_NETWORK` | Network filesystems | `FS` |
| 179 | `FS_OPTICAL` | Optical filesystems | `FS` |
| 180 | `FS_FAT` | FAT | `FS` |
| 181 | `FS_EXFAT` | exFAT | `FS` |
| 182 | `FS_NTFS` | NTFS | `FS` |
| 183 | `FS_EXT2` | ext2 | `FS` |
| 184 | `FS_EXT3` | ext3 | `FS` |
| 185 | `FS_EXT4` | ext4 | `FS` |
| 186 | `FS_XFS` | XFS | `FS` |
| 187 | `FS_BTRFS` | Btrfs | `FS` |
| 188 | `FS_ZFS` | ZFS | `FS` |
| 189 | `FS_UDF` | UDF | `FS` |
| 190 | `FS_ISO9660` | ISO 9660 | `FS` |
| 191 | `FS_CDFS` | CD filesystems | `FS` |
| 192 | `FS_APFS` | APFS | `FS` |
| 193 | `FS_HFS` | HFS | `FS` |
| 194 | `FS_HFSPLUS` | HFS+ | `FS` |
| 195 | `FS_F2FS` | F2FS | `FS` |
| 196 | `FS_JFS` | JFS | `FS` |
| 197 | `FS_REISERFS` | ReiserFS | `FS` |
| 198 | `FS_MINIX` | Minix filesystem | `FS` |
| 199 | `FS_UFS` | UFS | `FS` |
| 200 | `FS_CRAMFS` | CramFS | `FS` |
| 201 | `FS_SQUASHFS` | SquashFS | `FS` |
| 202 | `FS_EROFS` | EROFS | `FS` |
| 203 | `FS_ROMFS` | ROMFS | `FS` |
| 204 | `FS_PSTORE` | Persistent store | `FS` |
| 205 | `FS_OVERLAY` | Overlay filesystem | `FS` |
| 206 | `FS_UNION` | Union filesystem | `FS` |
| 207 | `FS_SNAPSHOT` | Snapshot filesystem integration | `FS` |
| 208 | `FS_ENCRYPTED` | Encrypted filesystem integration | `FS` |
| 209 | `FS_COMPRESSED` | Compressed filesystem integration | `FS` |
| 210 | `FS_FUSE` | Userspace filesystem interfaces | `FS` |
| 211 | `FS_9P` | Plan 9 filesystem | `FS` |
| 212 | `FS_NFS` | NFS | `FS` |
| 213 | `FS_SMB` | SMB/CIFS | `FS` |
| 214 | `FS_CIFS` | CIFS | `FS` |
| 215 | `FS_AFS` | AFS | `FS` |
| 216 | `FS_WEBDAV` | WebDAV | `FS` |
| 217 | `FS_OBJECT` | Object storage interfaces | `FS` |
| 218 | `FS_DISTRIBUTED` | Distributed filesystem interfaces | `FS` |
| 219 | `FS_VIRTUAL` | Virtual filesystem drivers | `FS` |
| 220 | `FS_PSEUDO` | Pseudo-filesystems | `FS` |
| 221 | `FS_PROC` | Process filesystem | `FS` |
| 222 | `FS_SYS` | System filesystem | `FS` |
| 223 | `FS_DEV` | Device filesystem | `FS` |
| 224 | `FS_TMP` | Temporary filesystem | `FS` |
| 225 | `NETWORK` | General networking | `—` |
| 226 | `NETWORK_CONTROLLER` | Network controllers | `NETWORK` |
| 227 | `NETWORK_ETHERNET` | Ethernet | `NETWORK` |
| 228 | `NETWORK_WIFI` | Wi-Fi | `NETWORK` |
| 229 | `NETWORK_WLAN` | Wireless LAN | `NETWORK` |
| 230 | `NETWORK_BLUETOOTH` | Bluetooth networking | `NETWORK` |
| 231 | `NETWORK_CELLULAR` | Cellular networking | `NETWORK` |
| 232 | `NETWORK_MODEM` | Modems | `NETWORK` |
| 233 | `NETWORK_5G` | 5G | `NETWORK` |
| 234 | `NETWORK_4G` | 4G/LTE | `NETWORK` |
| 235 | `NETWORK_3G` | 3G | `NETWORK` |
| 236 | `NETWORK_2G` | 2G | `NETWORK` |
| 237 | `NETWORK_NR` | 5G NR | `NETWORK` |
| 238 | `NETWORK_LTE` | LTE | `NETWORK` |
| 239 | `NETWORK_GSM` | GSM | `NETWORK` |
| 240 | `NETWORK_CDMA` | CDMA | `NETWORK` |
| 241 | `NETWORK_WIMAX` | WiMAX | `NETWORK` |
| 242 | `NETWORK_ZIGBEE` | Zigbee networking | `NETWORK` |
| 243 | `NETWORK_THREAD` | Thread | `NETWORK` |
| 244 | `NETWORK_MATTER` | Matter networking | `NETWORK` |
| 245 | `NETWORK_ZWAVE` | Z-Wave | `NETWORK` |
| 246 | `NETWORK_LORA` | LoRa | `NETWORK` |
| 247 | `NETWORK_LORAWAN` | LoRaWAN | `NETWORK` |
| 248 | `NETWORK_NFC` | NFC networking | `NETWORK` |
| 249 | `NETWORK_UWB` | UWB networking | `NETWORK` |
| 250 | `NETWORK_IR` | Infrared networking | `NETWORK` |
| 251 | `NETWORK_FIBER` | Fiber network interfaces | `NETWORK` |
| 252 | `NETWORK_OPTICAL` | Optical networking | `NETWORK` |
| 253 | `NETWORK_FC` | Fibre Channel networking | `NETWORK` |
| 254 | `NETWORK_INFINIBAND` | InfiniBand | `NETWORK` |
| 255 | `NETWORK_RDMA` | RDMA | `NETWORK` |
| 256 | `NETWORK_ROCE` | RoCE | `NETWORK` |
| 257 | `NETWORK_IWARP` | iWARP | `NETWORK` |
| 258 | `NETWORK_DPU` | DPU networking | `NETWORK` |
| 259 | `NETWORK_SMARTNIC` | SmartNIC | `NETWORK` |
| 260 | `NETWORK_VIRTUAL` | Virtual network devices | `NETWORK` |
| 261 | `NETWORK_VIRTIO` | VirtIO networking | `NETWORK` |
| 262 | `NETWORK_LOOPBACK` | Loopback | `NETWORK` |
| 263 | `NETWORK_TUN` | TUN | `NETWORK` |
| 264 | `NETWORK_TAP` | TAP | `NETWORK` |
| 265 | `NETWORK_BRIDGE` | Network bridge devices | `NETWORK` |
| 266 | `NETWORK_SWITCH` | Network switch devices | `NETWORK` |
| 267 | `NETWORK_ROUTER` | Router hardware | `NETWORK` |
| 268 | `NETWORK_PHY` | PHY devices | `NETWORK` |
| 269 | `NETWORK_MAC` | MAC devices | `NETWORK` |
| 270 | `NETWORK_SFP` | SFP interfaces | `NETWORK` |
| 271 | `NETWORK_QSFP` | QSFP interfaces | `NETWORK` |
| 272 | `NETWORK_PON` | Passive optical networking | `NETWORK` |
| 273 | `NETWORK_GPON` | GPON | `NETWORK` |
| 274 | `NETWORK_EPON` | EPON | `NETWORK` |
| 275 | `NETWORK_DOCSIS` | DOCSIS | `NETWORK` |
| 276 | `NETWORK_POWERLINE` | Powerline networking | `NETWORK` |
| 277 | `NETWORK_AVB` | Audio Video Bridging | `NETWORK` |
| 278 | `NETWORK_TSN` | Time-Sensitive Networking | `NETWORK` |
| 279 | `NETWORK_CAN` | CAN networking | `NETWORK` |
| 280 | `NETWORK_CANFD` | CAN FD | `NETWORK` |
| 281 | `NETWORK_LIN` | LIN bus networking | `NETWORK` |
| 282 | `NETWORK_FLEXRAY` | FlexRay | `NETWORK` |
| 283 | `NETWORK_AUTOMOTIVE_ETH` | Automotive Ethernet | `NETWORK` |
| 284 | `NETWORK_MESH` | Mesh networking | `NETWORK` |
| 285 | `NETWORK_OFFLOAD` | Network offload engines | `NETWORK` |
| 286 | `NETWORK_PACKET_ACCEL` | Packet acceleration | `NETWORK` |
| 287 | `NETWORK_SECURITY` | Network security hardware | `NETWORK` |
| 288 | `NETWORK_FIREWALL` | Firewall hardware | `NETWORK` |
| 289 | `NETWORK_FILTER` | Network filtering devices | `NETWORK` |
| 290 | `USB` | General USB | `—` |
| 291 | `USB_HOST` | USB host controllers | `USB` |
| 292 | `USB_DEVICE` | USB device controllers | `USB` |
| 293 | `USB_XHCI` | xHCI | `USB` |
| 294 | `USB_EHCI` | EHCI | `USB` |
| 295 | `USB_OHCI` | OHCI | `USB` |
| 296 | `USB_UHCI` | UHCI | `USB` |
| 297 | `USB_USB1` | USB 1.x | `USB` |
| 298 | `USB_USB2` | USB 2.0 | `USB` |
| 299 | `USB_USB3` | USB 3.x | `USB` |
| 300 | `USB_USB4` | USB4 | `USB` |
| 301 | `USB_TYPEC` | USB Type-C | `USB` |
| 302 | `USB_PD` | USB Power Delivery | `USB` |
| 303 | `USB_ALT_MODE` | USB alternate modes | `USB` |
| 304 | `USB_HUB` | USB hubs | `USB` |
| 305 | `USB_DOCK` | USB docks | `USB` |
| 306 | `USB_STORAGE` | USB mass storage | `USB` |
| 307 | `USB_AUDIO` | USB audio | `USB` |
| 308 | `USB_VIDEO` | USB video | `USB` |
| 309 | `USB_HID` | USB HID | `USB` |
| 310 | `USB_SERIAL` | USB serial | `USB` |
| 311 | `USB_PRINTER` | USB printers | `USB` |
| 312 | `USB_NETWORK` | USB networking | `USB` |
| 313 | `USB_DEBUG` | USB debug interfaces | `USB` |
| 314 | `USB_SECURITY` | USB security devices | `USB` |
| 315 | `USB_CHARGER` | USB charging devices | `USB` |
| 316 | `USB_ACCESSORY` | USB accessories | `USB` |
| 317 | `USB_RETIMER` | USB retimers | `USB` |
| 318 | `USB_MUX` | USB multiplexers | `USB` |
| 319 | `USB_BRIDGE` | USB bridges | `USB` |
| 320 | `USB4_ROUTER` | USB4 routers | `—` |
| 321 | `USB_THUNDERBOLT` | Thunderbolt | `USB` |
| 322 | `USB_THUNDERBOLT3` | Thunderbolt 3 | `USB` |
| 323 | `USB_THUNDERBOLT4` | Thunderbolt 4 | `USB` |
| 324 | `USB_THUNDERBOLT5` | Thunderbolt 5 | `USB` |
| 325 | `BUS` | General bus infrastructure | `—` |
| 326 | `BUS_PCI` | PCI | `BUS` |
| 327 | `BUS_PCIE` | PCI Express | `BUS` |
| 328 | `BUS_PCI_X` | PCI-X | `BUS_PCI` |
| 329 | `BUS_AGP` | AGP | `BUS` |
| 330 | `BUS_CXL` | Compute Express Link | `BUS` |
| 331 | `BUS_THUNDERBOLT` | Thunderbolt | `BUS` |
| 332 | `BUS_HYPERTRANSPORT` | HyperTransport | `BUS` |
| 333 | `BUS_QPI` | Intel QPI | `BUS` |
| 334 | `BUS_UPI` | Intel UPI | `BUS` |
| 335 | `BUS_INFINITY_FABRIC` | AMD Infinity Fabric | `BUS` |
| 336 | `BUS_AMBA` | AMBA | `BUS` |
| 337 | `BUS_AXI` | AXI | `BUS` |
| 338 | `BUS_AHB` | AHB | `BUS` |
| 339 | `BUS_APB` | APB | `BUS` |
| 340 | `BUS_WISHBONE` | Wishbone | `BUS` |
| 341 | `BUS_OPENCORES` | OpenCores interconnect | `BUS` |
| 342 | `BUS_VME` | VME | `BUS` |
| 343 | `BUS_CAMAC` | CAMAC | `BUS` |
| 344 | `BUS_PCCARD` | PC Card | `BUS` |
| 345 | `BUS_CARDBUS` | CardBus | `BUS` |
| 346 | `BUS_EXPRESSCARD` | ExpressCard | `BUS` |
| 347 | `BUS_MXM` | MXM | `BUS` |
| 348 | `BUS_MINIPCIE` | Mini PCIe | `BUS` |
| 349 | `BUS_M2` | M.2 | `BUS` |
| 350 | `BUS_OCULINK` | OCuLink | `BUS` |
| 351 | `BUS_SATA` | SATA interconnect | `BUS` |
| 352 | `BUS_SAS` | SAS interconnect | `BUS` |
| 353 | `BUS_FABRIC` | General fabric | `BUS` |
| 354 | `BUS_BRIDGE` | Bus bridges | `BUS` |
| 355 | `BUS_SWITCH` | Bus switches | `BUS` |
| 356 | `BUS_MUX` | Bus multiplexers | `BUS` |
| 357 | `BUS_RETIMER` | Bus retimers | `BUS` |
| 358 | `BUS_ENUMERATION` | Bus enumeration | `BUS` |
| 359 | `BUS_HOTPLUG` | Bus hotplug | `BUS` |
| 360 | `BUS_RESOURCE` | Bus resource allocation | `BUS` |
| 361 | `BUS_POWER` | Bus power coordination | `BUS` |
| 362 | `BUS_SECURITY` | Bus security | `BUS` |
| 363 | `BUS_VIRTUAL` | Virtual buses | `BUS` |
| 364 | `BUS_VIRTIO` | VirtIO bus | `BUS` |
| 365 | `BUS_PLATFORM` | Platform bus | `BUS` |
| 366 | `BUS_DEVICE_TREE` | Device Tree bus integration | `BUS` |
| 367 | `ME` | Intel Management Engine | `—` |
| 368 | `ME_INTEL` | Intel ME | `ME` |
| 369 | `ME_AMT` | Intel AMT | `ME` |
| 370 | `ME_HECI` | Host Embedded Controller Interface | `ME` |
| 371 | `ME_SOL` | Serial-over-LAN | `ME` |
| 372 | `ME_POWER` | ME power integration | `ME` |
| 373 | `ME_SECURITY` | ME security integration | `ME` |
| 374 | `ME_FIRMWARE` | ME firmware interfaces | `ME` |
| 375 | `ME_STATUS` | ME status and diagnostics | `ME` |
| 376 | `AMD_PSP` | AMD Platform Security Processor | `—` |
| 377 | `AMD_SMU` | AMD System Management Unit | `—` |
| 378 | `AMD_MP2` | AMD Sensor Fusion Hub | `—` |
| 379 | `PLATFORM_MANAGEMENT` | General platform management | `PLATFORM` |
| 380 | `PLATFORM_BMC` | Baseboard management controllers | `PLATFORM` |
| 381 | `PLATFORM_IPMI` | IPMI | `PLATFORM` |
| 382 | `PLATFORM_REDFISH` | Redfish interfaces | `PLATFORM` |
| 383 | `PLATFORM_DASH` | DASH management | `PLATFORM` |
| 384 | `PLATFORM_MANAGEMENT_BUS` | Management bus | `PLATFORM_MANAGEMENT` |
| 385 | `PLATFORM_MANAGEMENT_NETWORK` | Management networking | `PLATFORM_MANAGEMENT` |
| 386 | `PLATFORM_MANAGEMENT_STORAGE` | Management storage | `PLATFORM_MANAGEMENT` |
| 387 | `PLATFORM_MANAGEMENT_POWER` | Management power | `PLATFORM_MANAGEMENT` |
| 388 | `PLATFORM_MANAGEMENT_THERMAL` | Management thermal | `PLATFORM_MANAGEMENT` |
| 389 | `INPUT` | General input | `—` |
| 390 | `INPUT_KEYBOARD` | Keyboards | `INPUT` |
| 391 | `INPUT_MOUSE` | Mice | `INPUT` |
| 392 | `INPUT_TOUCHPAD` | Touchpads | `INPUT` |
| 393 | `INPUT_TOUCHSCREEN` | Touchscreens | `INPUT` |
| 394 | `INPUT_TRACKBALL` | Trackballs | `INPUT` |
| 395 | `INPUT_TRACKPOINT` | Trackpoints | `INPUT` |
| 396 | `INPUT_STYLUS` | Stylus | `INPUT` |
| 397 | `INPUT_PEN` | Digital pens | `INPUT` |
| 398 | `INPUT_DIGITIZER` | Digitizers | `INPUT` |
| 399 | `INPUT_TABLET` | Graphics tablets | `INPUT` |
| 400 | `INPUT_GAMEPAD` | Gamepads | `INPUT` |
| 401 | `INPUT_JOYSTICK` | Joysticks | `INPUT` |
| 402 | `INPUT_FLIGHT_STICK` | Flight sticks | `INPUT` |
| 403 | `INPUT_WHEEL` | Steering wheels | `INPUT` |
| 404 | `INPUT_PEDALS` | Pedals | `INPUT` |
| 405 | `INPUT_CONTROLLER` | Controllers | `INPUT` |
| 406 | `INPUT_HID` | HID | `INPUT` |
| 407 | `INPUT_HID_I2C` | HID over I2C | `INPUT_HID` |
| 408 | `INPUT_HID_SPI` | HID over SPI | `INPUT_HID` |
| 409 | `INPUT_HID_USB` | HID over USB | `INPUT_HID` |
| 410 | `INPUT_HID_BLUETOOTH` | HID over Bluetooth | `INPUT_HID` |
| 411 | `INPUT_BUTTON` | Buttons | `INPUT` |
| 412 | `INPUT_SWITCH` | Switches | `INPUT` |
| 413 | `INPUT_ENCODER` | Encoders | `INPUT` |
| 414 | `INPUT_ROTARY` | Rotary controls | `INPUT` |
| 415 | `INPUT_REMOTE` | Remote controls | `INPUT` |
| 416 | `INPUT_IR` | Infrared input | `INPUT` |
| 417 | `INPUT_NFC` | NFC input | `INPUT` |
| 418 | `INPUT_FINGERPRINT` | Fingerprint input | `INPUT` |
| 419 | `INPUT_BIOMETRIC` | Biometric input interfaces | `INPUT` |
| 420 | `INPUT_GESTURE` | Gesture input | `INPUT` |
| 421 | `INPUT_PROXIMITY` | Proximity input | `INPUT` |
| 422 | `INPUT_MOTION` | Motion input | `INPUT` |
| 423 | `INPUT_VR` | VR controllers | `INPUT` |
| 424 | `INPUT_AR` | AR controllers | `INPUT` |
| 425 | `INPUT_ACCESSIBILITY` | Accessibility input | `INPUT` |
| 426 | `INPUT_BRAILLE` | Braille input | `INPUT` |
| 427 | `INPUT_EYE_TRACKING` | Eye tracking | `INPUT` |
| 428 | `INPUT_HEAD_TRACKING` | Head tracking | `INPUT` |
| 429 | `INPUT_VOICE` | Voice input devices | `INPUT` |
| 430 | `OUTPUT` | General output | `—` |
| 431 | `OUTPUT_PRINTER` | Printers | `OUTPUT` |
| 432 | `OUTPUT_SCANNER` | Scanners | `OUTPUT` |
| 433 | `OUTPUT_PLOTTER` | Plotters | `OUTPUT` |
| 434 | `OUTPUT_PROJECTOR` | Projectors | `OUTPUT` |
| 435 | `OUTPUT_HAPTIC` | Haptic output | `OUTPUT` |
| 436 | `OUTPUT_VIBRATION` | Vibration devices | `OUTPUT` |
| 437 | `OUTPUT_LED` | LED indicators | `OUTPUT` |
| 438 | `OUTPUT_RGB` | RGB lighting | `OUTPUT` |
| 439 | `OUTPUT_STATUS` | Status indicators | `OUTPUT` |
| 440 | `OUTPUT_SIGNAGE` | Digital signage | `OUTPUT` |
| 441 | `OUTPUT_BRAILLE` | Braille output | `OUTPUT` |
| 442 | `OUTPUT_ACCESSIBILITY` | Accessibility output | `OUTPUT` |
| 443 | `OUTPUT_SMARTCARD` | Smartcard interfaces | `OUTPUT` |
| 444 | `OUTPUT_ACTUATOR` | Actuators | `OUTPUT` |
| 445 | `OUTPUT_RELAY` | Relay devices | `OUTPUT` |
| 446 | `OUTPUT_MOTOR` | Motor controllers | `OUTPUT` |
| 447 | `OUTPUT_SERVO` | Servo controllers | `OUTPUT` |
| 448 | `OUTPUT_LIGHTING` | Lighting controllers | `OUTPUT` |
| 449 | `OUTPUT_FAN` | Fan controllers | `OUTPUT` |
| 450 | `OUTPUT_PANEL` | Output panels | `OUTPUT` |
| 451 | `OUTPUT_KVM` | KVM output | `OUTPUT` |
| 452 | `OUTPUT_VIRTUAL` | Virtual output | `OUTPUT` |
| 453 | `AUDIO` | General audio | `—` |
| 454 | `AUDIO_CONTROLLER` | Audio controllers | `AUDIO` |
| 455 | `AUDIO_CODEC` | Audio codecs | `AUDIO` |
| 456 | `AUDIO_DSP` | Audio DSP | `AUDIO` |
| 457 | `AUDIO_HDA` | Intel High Definition Audio | `AUDIO` |
| 458 | `AUDIO_AC97` | AC97 | `AUDIO` |
| 459 | `AUDIO_I2S` | I2S | `AUDIO` |
| 460 | `AUDIO_TDM` | TDM audio | `AUDIO` |
| 461 | `AUDIO_PDM` | PDM audio | `AUDIO` |
| 462 | `AUDIO_SPDIF` | S/PDIF | `AUDIO` |
| 463 | `AUDIO_AES` | AES audio | `AUDIO` |
| 464 | `AUDIO_ADAT` | ADAT | `AUDIO` |
| 465 | `AUDIO_MIDI` | MIDI | `AUDIO` |
| 466 | `AUDIO_USB` | USB audio | `AUDIO` |
| 467 | `AUDIO_BLUETOOTH` | Bluetooth audio | `AUDIO` |
| 468 | `AUDIO_ANALOG` | Analog audio | `AUDIO` |
| 469 | `AUDIO_DIGITAL` | Digital audio | `AUDIO` |
| 470 | `AUDIO_INPUT` | Audio input | `AUDIO` |
| 471 | `AUDIO_OUTPUT` | Audio output | `AUDIO` |
| 472 | `AUDIO_MICROPHONE` | Microphones | `AUDIO` |
| 473 | `AUDIO_SPEAKER` | Speakers | `AUDIO` |
| 474 | `AUDIO_HEADPHONE` | Headphones | `AUDIO` |
| 475 | `AUDIO_AMPLIFIER` | Amplifiers | `AUDIO` |
| 476 | `AUDIO_DAC` | DAC | `AUDIO` |
| 477 | `AUDIO_ADC` | ADC | `AUDIO` |
| 478 | `AUDIO_MIXER` | Mixers | `AUDIO` |
| 479 | `AUDIO_INTERFACE` | Audio interfaces | `AUDIO` |
| 480 | `AUDIO_PRO` | Professional audio | `AUDIO` |
| 481 | `AUDIO_SURROUND` | Surround audio | `AUDIO` |
| 482 | `AUDIO_SPATIAL` | Spatial audio hardware | `AUDIO` |
| 483 | `AUDIO_VOICE` | Voice processing | `AUDIO` |
| 484 | `AUDIO_ECHO` | Echo cancellation hardware | `AUDIO` |
| 485 | `AUDIO_NOISE` | Noise processing hardware | `AUDIO` |
| 486 | `AUDIO_HAPTIC` | Audio-haptic interfaces | `AUDIO` |
| 487 | `AUDIO_VIRTUAL` | Virtual audio | `AUDIO` |
| 488 | `AUDIO_HDMI` | HDMI audio | `AUDIO` |
| 489 | `AUDIO_DISPLAYPORT` | DisplayPort audio | `AUDIO` |
| 490 | `AUDIO_FIRMWARE` | Audio firmware interfaces | `AUDIO` |
| 491 | `AUDIO_POWER` | Audio power management | `AUDIO` |
| 492 | `CAMERA` | Cameras | `—` |
| 493 | `CAMERA_USB` | USB cameras | `CAMERA` |
| 494 | `CAMERA_MIPI` | MIPI cameras | `CAMERA` |
| 495 | `CAMERA_CSI` | CSI cameras | `CAMERA` |
| 496 | `CAMERA_ISP` | Image signal processors | `CAMERA` |
| 497 | `CAMERA_DEPTH` | Depth cameras | `CAMERA` |
| 498 | `CAMERA_STEREO` | Stereo cameras | `CAMERA` |
| 499 | `CAMERA_TOF` | Time-of-flight cameras | `CAMERA` |
| 500 | `CAMERA_INFRARED` | Infrared cameras | `CAMERA` |
| 501 | `CAMERA_THERMAL` | Thermal cameras | `CAMERA` |
| 502 | `CAMERA_WEBCAM` | Webcams | `CAMERA` |
| 503 | `CAMERA_DOCUMENT` | Document cameras | `CAMERA` |
| 504 | `CAMERA_SCANNER` | Imaging scanners | `CAMERA` |
| 505 | `CAMERA_CAPTURE` | Capture devices | `CAMERA` |
| 506 | `CAMERA_FRAME_GRABBER` | Frame grabbers | `CAMERA` |
| 507 | `CAMERA_CODEC` | Camera codecs | `CAMERA` |
| 508 | `CAMERA_FLASH` | Camera flash | `CAMERA` |
| 509 | `CAMERA_LENS` | Lens controllers | `CAMERA` |
| 510 | `CAMERA_FOCUS` | Focus controllers | `CAMERA` |
| 511 | `CAMERA_STABILIZATION` | Stabilization hardware | `CAMERA` |
| 512 | `CAMERA_PRIVACY` | Camera privacy controllers | `CAMERA` |
| 513 | `CAMERA_VIRTUAL` | Virtual cameras | `CAMERA` |
| 514 | `IMAGE_ACCELERATOR` | Image accelerators | `—` |
| 515 | `IMAGE_PROCESSING` | Image processing hardware | `—` |
| 516 | `IMAGE_ENCODING` | Image encoding hardware | `—` |
| 517 | `IMAGE_DECODING` | Image decoding hardware | `—` |
| 518 | `SENSOR` | General sensors | `—` |
| 519 | `SENSOR_ACCELEROMETER` | Accelerometers | `SENSOR` |
| 520 | `SENSOR_GYROSCOPE` | Gyroscopes | `SENSOR` |
| 521 | `SENSOR_MAGNETOMETER` | Magnetometers | `SENSOR` |
| 522 | `SENSOR_COMPASS` | Compass | `SENSOR` |
| 523 | `SENSOR_BAROMETER` | Barometers | `SENSOR` |
| 524 | `SENSOR_PRESSURE` | Pressure sensors | `SENSOR` |
| 525 | `SENSOR_TEMPERATURE` | Temperature sensors | `SENSOR` |
| 526 | `SENSOR_HUMIDITY` | Humidity sensors | `SENSOR` |
| 527 | `SENSOR_LIGHT` | Ambient light | `SENSOR` |
| 528 | `SENSOR_PROXIMITY` | Proximity sensors | `SENSOR` |
| 529 | `SENSOR_COLOR` | Color sensors | `SENSOR` |
| 530 | `SENSOR_GESTURE` | Gesture sensors | `SENSOR` |
| 531 | `SENSOR_MOTION` | Motion sensors | `SENSOR` |
| 532 | `SENSOR_PRESENCE` | Presence sensors | `SENSOR` |
| 533 | `SENSOR_OCCUPANCY` | Occupancy sensors | `SENSOR` |
| 534 | `SENSOR_HALL` | Hall sensors | `SENSOR` |
| 535 | `SENSOR_HALL_EFFECT` | Hall-effect sensors | `SENSOR_HALL` |
| 536 | `SENSOR_GPS` | GPS receivers | `SENSOR` |
| 537 | `SENSOR_GNSS` | GNSS receivers | `SENSOR` |
| 538 | `SENSOR_ULTRASONIC` | Ultrasonic sensors | `SENSOR` |
| 539 | `SENSOR_RADAR` | Radar sensors | `SENSOR` |
| 540 | `SENSOR_LIDAR` | LiDAR | `SENSOR` |
| 541 | `SENSOR_TOF` | Time-of-flight | `SENSOR` |
| 542 | `SENSOR_GAS` | Gas sensors | `SENSOR` |
| 543 | `SENSOR_AIR_QUALITY` | Air quality | `SENSOR` |
| 544 | `SENSOR_CO2` | CO2 sensors | `SENSOR` |
| 545 | `SENSOR_PARTICULATE` | Particulate sensors | `SENSOR` |
| 546 | `SENSOR_FLAME` | Flame sensors | `SENSOR` |
| 547 | `SENSOR_SMOKE` | Smoke sensors | `SENSOR` |
| 548 | `SENSOR_WATER` | Water sensors | `SENSOR` |
| 549 | `SENSOR_LEAK` | Leak sensors | `SENSOR` |
| 550 | `SENSOR_VIBRATION` | Vibration sensors | `SENSOR` |
| 551 | `SENSOR_STRAIN` | Strain sensors | `SENSOR` |
| 552 | `SENSOR_LOAD` | Load sensors | `SENSOR` |
| 553 | `SENSOR_FORCE` | Force sensors | `SENSOR` |
| 554 | `SENSOR_TORQUE` | Torque sensors | `SENSOR` |
| 555 | `SENSOR_FLOW` | Flow sensors | `SENSOR` |
| 556 | `SENSOR_LEVEL` | Level sensors | `SENSOR` |
| 557 | `SENSOR_ROTATION` | Rotation sensors | `SENSOR` |
| 558 | `SENSOR_POSITION` | Position sensors | `SENSOR` |
| 559 | `SENSOR_DISTANCE` | Distance sensors | `SENSOR` |
| 560 | `SENSOR_SPEED` | Speed sensors | `SENSOR` |
| 561 | `SENSOR_CURRENT` | Current sensors | `SENSOR` |
| 562 | `SENSOR_VOLTAGE` | Voltage sensors | `SENSOR` |
| 563 | `SENSOR_POWER` | Power sensors | `SENSOR` |
| 564 | `SENSOR_ENERGY` | Energy sensors | `SENSOR` |
| 565 | `SENSOR_BATTERY` | Battery sensors | `SENSOR` |
| 566 | `SENSOR_BIOMETRIC` | Biometric sensors | `SENSOR` |
| 567 | `SENSOR_HEART_RATE` | Heart-rate interfaces | `SENSOR` |
| 568 | `SENSOR_BLOOD_OXYGEN` | Oxygen sensors | `SENSOR` |
| 569 | `SENSOR_MEDICAL` | Medical sensors | `SENSOR` |
| 570 | `SENSOR_INDUSTRIAL` | Industrial sensors | `SENSOR` |
| 571 | `SENSOR_AUTOMOTIVE` | Automotive sensors | `SENSOR` |
| 572 | `SENSOR_VIRTUAL` | Virtual sensors | `SENSOR` |
| 573 | `POWER` | General power management | `—` |
| 574 | `POWER_CONTROLLER` | Power controllers | `POWER` |
| 575 | `POWER_SUPPLY` | Power supplies | `POWER` |
| 576 | `POWER_PSU` | PSU interfaces | `POWER` |
| 577 | `POWER_BATTERY` | Batteries | `POWER` |
| 578 | `POWER_BMS` | Battery management systems | `POWER` |
| 579 | `POWER_CHARGER` | Chargers | `POWER` |
| 580 | `POWER_USB_PD` | USB Power Delivery | `POWER` |
| 581 | `POWER_WIRELESS` | Wireless charging | `POWER` |
| 582 | `POWER_ACPI` | ACPI power interfaces | `POWER` |
| 583 | `POWER_PM` | Power management | `POWER` |
| 584 | `POWER_SLEEP` | Sleep states | `POWER` |
| 585 | `POWER_HIBERNATION` | Hibernation interfaces | `POWER` |
| 586 | `POWER_WAKE` | Wake controllers | `POWER` |
| 587 | `POWER_REGULATOR` | Voltage regulators | `POWER` |
| 588 | `POWER_VRM` | Voltage regulator modules | `POWER` |
| 589 | `POWER_VOLTAGE` | Voltage control | `POWER` |
| 590 | `POWER_CURRENT` | Current control | `POWER` |
| 591 | `POWER_ENERGY` | Energy monitoring | `POWER` |
| 592 | `POWER_METER` | Power meters | `POWER` |
| 593 | `POWER_UPS` | UPS interfaces | `POWER` |
| 594 | `POWER_SOLAR` | Solar controllers | `POWER` |
| 595 | `POWER_INVERTER` | Inverters | `POWER` |
| 596 | `POWER_PMIC` | Power management ICs | `POWER` |
| 597 | `POWER_DVFS` | Dynamic voltage/frequency scaling | `POWER` |
| 598 | `POWER_DOMAIN` | Power domains | `POWER` |
| 599 | `POWER_SEQUENCE` | Power sequencing | `POWER` |
| 600 | `POWER_THROTTLING` | Power throttling | `POWER` |
| 601 | `POWER_LIMIT` | Power limits | `POWER` |
| 602 | `POWER_EFFICIENCY` | Efficiency controls | `POWER` |
| 603 | `THERMAL` | General thermal management | `—` |
| 604 | `THERMAL_CONTROLLER` | Thermal controllers | `THERMAL` |
| 605 | `THERMAL_ZONE` | Thermal zones | `THERMAL` |
| 606 | `THERMAL_SENSOR` | Thermal sensors | `THERMAL` |
| 607 | `THERMAL_FAN` | Fan thermal control | `THERMAL` |
| 608 | `THERMAL_COOLING` | Cooling devices | `THERMAL` |
| 609 | `THERMAL_PUMP` | Cooling pumps | `THERMAL` |
| 610 | `THERMAL_LIQUID` | Liquid cooling | `THERMAL` |
| 611 | `THERMAL_HEATPIPE` | Heat pipe monitoring | `THERMAL` |
| 612 | `THERMAL_THROTTLING` | Thermal throttling | `THERMAL` |
| 613 | `THERMAL_EMERGENCY` | Thermal emergency controls | `THERMAL` |
| 614 | `THERMAL_CHASSIS` | Chassis thermal management | `THERMAL` |
| 615 | `THERMAL_CPU` | CPU thermal management | `THERMAL` |
| 616 | `THERMAL_GPU` | GPU thermal management | `THERMAL` |
| 617 | `THERMAL_STORAGE` | Storage thermal management | `THERMAL` |
| 618 | `THERMAL_MEMORY` | Memory thermal management | `THERMAL` |
| 619 | `FIRMWARE` | General firmware interfaces | `—` |
| 620 | `FIRMWARE_BIOS` | BIOS | `FIRMWARE` |
| 621 | `FIRMWARE_UEFI` | UEFI | `FIRMWARE` |
| 622 | `FIRMWARE_ACPI` | ACPI | `FIRMWARE` |
| 623 | `FIRMWARE_SMBIOS` | SMBIOS | `FIRMWARE` |
| 624 | `FIRMWARE_DMI` | DMI | `FIRMWARE` |
| 625 | `FIRMWARE_DEVICE_TREE` | Device Tree | `FIRMWARE` |
| 626 | `FIRMWARE_EFI_RUNTIME` | EFI runtime services | `FIRMWARE` |
| 627 | `FIRMWARE_VARIABLES` | Firmware variables | `FIRMWARE` |
| 628 | `FIRMWARE_UPDATE` | Firmware updates | `FIRMWARE` |
| 629 | `FIRMWARE_CAPSULE` | Firmware capsules | `FIRMWARE` |
| 630 | `FIRMWARE_BOOT` | Boot firmware interfaces | `FIRMWARE` |
| 631 | `FIRMWARE_PLATFORM` | Platform firmware | `FIRMWARE` |
| 632 | `FIRMWARE_CHIPSET` | Chipset firmware | `FIRMWARE` |
| 633 | `FIRMWARE_EMBEDDED` | Embedded firmware | `FIRMWARE` |
| 634 | `FIRMWARE_RECOVERY` | Firmware recovery | `FIRMWARE` |
| 635 | `FIRMWARE_CONFIGURATION` | Firmware configuration | `FIRMWARE` |
| 636 | `FIRMWARE_POWER` | Firmware power interfaces | `FIRMWARE` |
| 637 | `FIRMWARE_SECURITY` | Firmware security | `FIRMWARE` |
| 638 | `FIRMWARE_MEASURED` | Measured boot interfaces | `FIRMWARE` |
| 639 | `FIRMWARE_HANDOFF` | Firmware handoff | `FIRMWARE` |
| 640 | `PLATFORM` | General platform devices | `—` |
| 641 | `PLATFORM_BOARD` | Board-specific devices | `PLATFORM` |
| 642 | `PLATFORM_CHIPSET` | Chipsets | `PLATFORM` |
| 643 | `PLATFORM_SOC` | SoC platform | `PLATFORM` |
| 644 | `PLATFORM_EMBEDDED` | Embedded platforms | `PLATFORM` |
| 645 | `PLATFORM_DESKTOP` | Desktop platforms | `PLATFORM` |
| 646 | `PLATFORM_LAPTOP` | Laptop platforms | `PLATFORM` |
| 647 | `PLATFORM_SERVER` | Server platforms | `PLATFORM` |
| 648 | `PLATFORM_WORKSTATION` | Workstations | `PLATFORM` |
| 649 | `PLATFORM_TABLET` | Tablets | `PLATFORM` |
| 650 | `PLATFORM_MOBILE` | Mobile platforms | `PLATFORM` |
| 651 | `PLATFORM_MINIPC` | Mini PCs | `PLATFORM` |
| 652 | `PLATFORM_SINGLE_BOARD` | Single-board computers | `PLATFORM` |
| 653 | `PLATFORM_DEVBOARD` | Development boards | `PLATFORM` |
| 654 | `PLATFORM_RACK` | Rack systems | `PLATFORM` |
| 655 | `PLATFORM_BACKPLANE` | Platform backplanes | `PLATFORM` |
| 656 | `PLATFORM_DOCKING` | Docking stations | `PLATFORM` |
| 657 | `PLATFORM_EXPANSION` | Expansion systems | `PLATFORM` |
| 658 | `PLATFORM_HOTPLUG` | Platform hotplug | `PLATFORM` |
| 659 | `PLATFORM_IDENTIFICATION` | Platform identification | `PLATFORM` |
| 660 | `PLATFORM_CONFIGURATION` | Platform configuration | `PLATFORM` |
| 661 | `PLATFORM_QUIRKS` | Platform quirks | `PLATFORM` |
| 662 | `PLATFORM_RESOURCE` | Platform resources | `PLATFORM` |
| 663 | `SECURITY` | General security hardware | `—` |
| 664 | `SECURITY_TPM` | TPM | `SECURITY` |
| 665 | `SECURITY_TPM12` | TPM 1.2 | `SECURITY` |
| 666 | `SECURITY_TPM20` | TPM 2.0 | `SECURITY` |
| 667 | `SECURITY_TPM_CRB` | TPM CRB | `SECURITY_TPM` |
| 668 | `SECURITY_TPM_FIFO` | TPM FIFO | `SECURITY_TPM` |
| 669 | `SECURITY_TEE` | Trusted execution environments | `SECURITY` |
| 670 | `SECURITY_SE` | Secure elements | `SECURITY` |
| 671 | `SECURITY_HSM` | Hardware security modules | `SECURITY` |
| 672 | `SECURITY_PUF` | Physical unclonable functions | `SECURITY` |
| 673 | `SECURITY_RNG` | Hardware RNG | `SECURITY` |
| 674 | `SECURITY_TRNG` | True random generators | `SECURITY` |
| 675 | `SECURITY_CRYPTO` | Cryptographic hardware | `SECURITY` |
| 676 | `SECURITY_AES` | AES acceleration | `SECURITY` |
| 677 | `SECURITY_SHA` | SHA acceleration | `SECURITY` |
| 678 | `SECURITY_RSA` | RSA acceleration | `SECURITY` |
| 679 | `SECURITY_ECC` | ECC acceleration | `SECURITY` |
| 680 | `SECURITY_PKCS` | PKCS hardware interfaces | `SECURITY` |
| 681 | `SECURITY_KEYSTORE` | Hardware key storage | `SECURITY` |
| 682 | `SECURITY_KEY_MANAGER` | Key management hardware | `SECURITY` |
| 683 | `SECURITY_ENCRYPTION` | Encryption engines | `SECURITY` |
| 684 | `SECURITY_DECRYPTION` | Decryption engines | `SECURITY` |
| 685 | `SECURITY_AUTHENTICATION` | Authentication devices | `SECURITY` |
| 686 | `SECURITY_BIOMETRIC` | Biometric security | `SECURITY` |
| 687 | `SECURITY_FINGERPRINT` | Fingerprint security | `SECURITY` |
| 688 | `SECURITY_SMARTCARD` | Smartcards | `SECURITY` |
| 689 | `SECURITY_FIDO` | FIDO security devices | `SECURITY` |
| 690 | `SECURITY_FIDO2` | FIDO2 | `SECURITY` |
| 691 | `SECURITY_U2F` | U2F | `SECURITY` |
| 692 | `SECURITY_HID` | Security HID devices | `SECURITY` |
| 693 | `SECURITY_ATTESTATION` | Hardware attestation | `SECURITY` |
| 694 | `SECURITY_MEASURED_BOOT` | Measured boot | `SECURITY` |
| 695 | `SECURITY_SECURE_BOOT` | Secure boot hardware | `SECURITY` |
| 696 | `SECURITY_DMA_PROTECTION` | DMA protection | `SECURITY` |
| 697 | `SECURITY_MEMORY_PROTECTION` | Memory protection hardware | `SECURITY` |
| 698 | `SECURITY_IOMMU` | IOMMU | `SECURITY` |
| 699 | `SECURITY_VTD` | Intel VT-d | `SECURITY` |
| 700 | `SECURITY_AMD_VI` | AMD-Vi | `SECURITY` |
| 701 | `SECURITY_SMM` | System Management Mode interfaces | `SECURITY` |
| 702 | `SECURITY_OPAL` | TCG Opal storage security | `SECURITY` |
| 703 | `SECURITY_SELF_ENCRYPTING` | Self-encrypting storage | `SECURITY` |
| 704 | `SECURITY_PRIVACY` | Privacy/security controllers | `SECURITY` |
| 705 | `SECURITY_ANTI_TAMPER` | Anti-tamper hardware | `SECURITY` |
| 706 | `SECURITY_RECOVERY` | Security recovery hardware | `SECURITY` |
| 707 | `CLOCK` | General clocks | `—` |
| 708 | `CLOCK_CONTROLLER` | Clock controllers | `CLOCK` |
| 709 | `CLOCK_REALTIME` | Real-time clocks | `CLOCK` |
| 710 | `CLOCK_RTC` | RTC | `CLOCK` |
| 711 | `CLOCK_PIT` | Programmable interval timer | `CLOCK` |
| 712 | `CLOCK_HPET` | HPET | `CLOCK` |
| 713 | `CLOCK_TSC` | Time-stamp counter | `CLOCK` |
| 714 | `CLOCK_APIC` | APIC timers | `CLOCK` |
| 715 | `CLOCK_PM_TIMER` | ACPI PM timers | `CLOCK` |
| 716 | `CLOCK_COUNTER` | Hardware counters | `CLOCK` |
| 717 | `CLOCK_FREQUENCY` | Frequency control | `CLOCK` |
| 718 | `CLOCK_PLL` | PLL | `CLOCK` |
| 719 | `CLOCK_OSCILLATOR` | Oscillators | `CLOCK` |
| 720 | `CLOCK_SYNCHRONIZATION` | Clock synchronization | `CLOCK` |
| 721 | `CLOCK_PTP` | Precision Time Protocol hardware | `CLOCK` |
| 722 | `CLOCK_TIMESTAMP` | Timestamping devices | `CLOCK` |
| 723 | `CLOCK_VIRTUAL` | Virtual clocks | `CLOCK` |
| 724 | `TIMER` | General timers | `—` |
| 725 | `TIMER_WATCHDOG` | Watchdogs | `TIMER` |
| 726 | `TIMER_HARDWARE` | Hardware timers | `TIMER` |
| 727 | `TIMER_VIRTUAL` | Virtual timers | `TIMER` |
| 728 | `INTERRUPT` | General interrupt infrastructure | `—` |
| 729 | `INTERRUPT_CONTROLLER` | Interrupt controllers | `INTERRUPT` |
| 730 | `INTERRUPT_APIC` | APIC | `INTERRUPT` |
| 731 | `INTERRUPT_XAPIC` | xAPIC | `INTERRUPT` |
| 732 | `INTERRUPT_X2APIC` | x2APIC | `INTERRUPT` |
| 733 | `INTERRUPT_IOAPIC` | IOAPIC | `INTERRUPT` |
| 734 | `INTERRUPT_PIC` | Legacy PIC | `INTERRUPT` |
| 735 | `INTERRUPT_GIC` | ARM GIC | `INTERRUPT` |
| 736 | `INTERRUPT_MSI` | MSI | `INTERRUPT` |
| 737 | `INTERRUPT_MSIX` | MSI-X | `INTERRUPT` |
| 738 | `INTERRUPT_ROUTING` | Interrupt routing | `INTERRUPT` |
| 739 | `INTERRUPT_REMAP` | Interrupt remapping | `INTERRUPT` |
| 740 | `INTERRUPT_VIRTUAL` | Virtual interrupts | `INTERRUPT` |
| 741 | `INTERRUPT_IPI` | Interprocessor interrupts | `INTERRUPT` |
| 742 | `DMA` | General DMA | `—` |
| 743 | `DMA_CONTROLLER` | DMA controllers | `DMA` |
| 744 | `DMA_ISA` | ISA DMA | `DMA` |
| 745 | `DMA_BUSMASTER` | Bus mastering | `DMA` |
| 746 | `DMA_IOMMU` | DMA translation | `DMA` |
| 747 | `DMA_VIRTUAL` | Virtual DMA | `DMA` |
| 748 | `DMA_COHERENCY` | DMA coherency | `DMA` |
| 749 | `DMA_REMAP` | DMA remapping | `DMA` |
| 750 | `DMA_PROTECTION` | DMA protection | `DMA` |
| 751 | `SERIAL` | Serial interfaces | `—` |
| 752 | `SERIAL_UART` | UART | `SERIAL` |
| 753 | `SERIAL_8250` | 8250 UART | `SERIAL` |
| 754 | `SERIAL_16550` | 16550 UART | `SERIAL` |
| 755 | `SERIAL_PL011` | PL011 UART | `SERIAL` |
| 756 | `SERIAL_RS232` | RS-232 | `SERIAL` |
| 757 | `SERIAL_RS422` | RS-422 | `SERIAL` |
| 758 | `SERIAL_RS485` | RS-485 | `SERIAL` |
| 759 | `SERIAL_USB` | USB serial | `SERIAL` |
| 760 | `SERIAL_VIRTUAL` | Virtual serial | `SERIAL` |
| 761 | `SERIAL_MODEM` | Modem serial | `SERIAL` |
| 762 | `SERIAL_CONSOLE` | Console serial | `SERIAL` |
| 763 | `BUS_I2C` | I2C | `BUS` |
| 764 | `BUS_I3C` | I3C | `BUS` |
| 765 | `BUS_SPI` | SPI | `BUS` |
| 766 | `BUS_QSPI` | QSPI | `BUS` |
| 767 | `BUS_OSPI` | Octal SPI | `BUS` |
| 768 | `BUS_SMBUS` | SMBus | `BUS` |
| 769 | `BUS_PMBUS` | PMBus | `BUS` |
| 770 | `BUS_IPMB` | IPMB | `BUS` |
| 771 | `BUS_CAN` | CAN | `BUS` |
| 772 | `BUS_CANFD` | CAN FD | `BUS` |
| 773 | `BUS_LIN` | LIN | `BUS` |
| 774 | `BUS_FLEXRAY` | FlexRay | `BUS` |
| 775 | `BUS_MOST` | MOST | `BUS` |
| 776 | `BUS_1394` | IEEE 1394 | `BUS` |
| 777 | `BUS_FIREWIRE` | FireWire | `BUS` |
| 778 | `BUS_GPIB` | GPIB | `BUS` |
| 779 | `BUS_SC` | Smartcard bus | `BUS` |
| 780 | `BUS_1WIRE` | 1-Wire | `BUS` |
| 781 | `BUS_MDIO` | MDIO | `BUS` |
| 782 | `BUS_MDC` | MDC | `BUS` |
| 783 | `BUS_JTAG` | JTAG | `BUS` |
| 784 | `BUS_SWD` | Serial Wire Debug | `BUS` |
| 785 | `BUS_TRACE` | Trace buses | `BUS` |
| 786 | `BUS_DEBUG` | Debug buses | `BUS` |
| 787 | `BUS_TEST` | Test interfaces | `BUS` |
| 788 | `BUS_GPIO` | GPIO bus interfaces | `BUS` |
| 789 | `BUS_RPMSG` | Remote processor messaging | `BUS` |
| 790 | `BUS_MAILBOX` | Hardware mailbox | `BUS` |
| 791 | `BUS_DOORBELL` | Doorbell interfaces | `BUS` |
| 792 | `BUS_INTERPROCESSOR` | Interprocessor communication | `BUS` |
| 793 | `BUS_CHIP_TO_CHIP` | Chip-to-chip links | `BUS` |
| 794 | `BUS_DIE_TO_DIE` | Die-to-die links | `BUS` |
| 795 | `BUS_PACKAGE` | Package interconnect | `BUS` |
| 796 | `GPIO` | General GPIO | `—` |
| 797 | `GPIO_CONTROLLER` | GPIO controllers | `GPIO` |
| 798 | `GPIO_EXPANDER` | GPIO expanders | `GPIO` |
| 799 | `GPIO_VIRTUAL` | Virtual GPIO | `GPIO` |
| 800 | `PINCTRL` | Pin control | `—` |
| 801 | `PINMUX` | Pin multiplexing | `—` |
| 802 | `PIN_CONFIG` | Pin configuration | `—` |
| 803 | `PAD_CONTROLLER` | Pad controllers | `—` |
| 804 | `BOARD_IO` | Board I/O | `—` |
| 805 | `BOARD_SWITCH` | Board switches | `—` |
| 806 | `BOARD_BUTTON` | Board buttons | `—` |
| 807 | `BOARD_LED` | Board LEDs | `—` |
| 808 | `BOARD_INDICATOR` | Board indicators | `—` |
| 809 | `BOARD_CONNECTOR` | Board connectors | `—` |
| 810 | `BOARD_SIGNAL` | Board signal routing | `—` |
| 811 | `BOARD_RESET` | Board reset control | `—` |
| 812 | `BOARD_POWER` | Board power control | `—` |
| 813 | `BOARD_MISC` | Miscellaneous board devices | `—` |
| 814 | `VIRT` | General virtualization | `—` |
| 815 | `VIRT_HYPERVISOR` | Hypervisors | `VIRT` |
| 816 | `VIRT_KVM` | KVM | `VIRT` |
| 817 | `VIRT_HYPERV` | Hyper-V | `VIRT` |
| 818 | `VIRT_VMWARE` | VMware | `VIRT` |
| 819 | `VIRT_XEN` | Xen | `VIRT` |
| 820 | `VIRT_VBOX` | VirtualBox | `VIRT` |
| 821 | `VIRT_QEMU` | QEMU | `VIRT` |
| 822 | `VIRT_VIRTIO` | VirtIO | `VIRT` |
| 823 | `VIRT_VIRTIO_BLK` | VirtIO block | `VIRT_VIRTIO` |
| 824 | `VIRT_VIRTIO_NET` | VirtIO network | `VIRT_VIRTIO` |
| 825 | `VIRT_VIRTIO_GPU` | VirtIO GPU | `VIRT_VIRTIO` |
| 826 | `VIRT_VIRTIO_INPUT` | VirtIO input | `VIRT_VIRTIO` |
| 827 | `VIRT_VIRTIO_CONSOLE` | VirtIO console | `VIRT_VIRTIO` |
| 828 | `VIRT_VIRTIO_FS` | VirtIO filesystem | `VIRT_VIRTIO` |
| 829 | `VIRT_VIRTIO_SCSI` | VirtIO SCSI | `VIRT_VIRTIO` |
| 830 | `VIRT_VIRTIO_RNG` | VirtIO RNG | `VIRT_VIRTIO` |
| 831 | `VIRT_VIRTIO_BALLOON` | VirtIO balloon | `VIRT_VIRTIO` |
| 832 | `VIRT_VIRTIO_MEM` | VirtIO memory | `VIRT_VIRTIO` |
| 833 | `VIRT_VIRTIO_IOMMU` | VirtIO IOMMU | `VIRT_VIRTIO` |
| 834 | `VIRT_VIRTIO_SOUND` | VirtIO sound | `VIRT_VIRTIO` |
| 835 | `VIRT_VIRTIO_VIDEO` | VirtIO video | `VIRT_VIRTIO` |
| 836 | `VIRT_VIRTIO_PCI` | VirtIO PCI | `VIRT_VIRTIO` |
| 837 | `VIRT_VIRTIO_MMIO` | VirtIO MMIO | `VIRT_VIRTIO` |
| 838 | `VIRT_VIRTIO_TRANSPORT` | VirtIO transports | `VIRT_VIRTIO` |
| 839 | `VIRT_DEVICE` | Virtual devices | `VIRT` |
| 840 | `VIRT_PLATFORM` | Virtual platforms | `VIRT` |
| 841 | `VIRT_CPU` | Virtual CPU | `VIRT` |
| 842 | `VIRT_MEMORY` | Virtual memory | `VIRT` |
| 843 | `VIRT_INTERRUPT` | Virtual interrupts | `VIRT` |
| 844 | `VIRT_CLOCK` | Virtual clocks | `VIRT` |
| 845 | `VIRT_DMA` | Virtual DMA | `VIRT` |
| 846 | `VIRT_IOMMU` | Virtual IOMMU | `VIRT` |
| 847 | `VIRT_PASSTHROUGH` | Device passthrough | `VIRT` |
| 848 | `VIRT_MEDIATION` | Mediated devices | `VIRT` |
| 849 | `VIRT_GPU` | Virtual GPU | `VIRT` |
| 850 | `VIRT_NETWORK` | Virtual network | `VIRT` |
| 851 | `VIRT_STORAGE` | Virtual storage | `VIRT` |
| 852 | `VIRT_INPUT` | Virtual input | `VIRT` |
| 853 | `VIRT_OUTPUT` | Virtual output | `VIRT` |
| 854 | `VIRT_DEBUG` | Virtual debugging | `VIRT` |
| 855 | `VIRT_PARAVIRT` | Paravirtualization | `VIRT` |
| 856 | `VIRT_CONFIDENTIAL` | Confidential computing | `VIRT` |
| 857 | `ROBOTICS` | Robotics interfaces | `—` |
| 858 | `ROBOT_MOTOR` | Robot motor control | `—` |
| 859 | `ROBOT_SERVO` | Robot servos | `—` |
| 860 | `ROBOT_ACTUATOR` | Robot actuators | `—` |
| 861 | `ROBOT_SENSOR` | Robot sensors | `—` |
| 862 | `ROBOT_ARM` | Robot arms | `—` |
| 863 | `ROBOT_GRIPPER` | Grippers | `—` |
| 864 | `ROBOT_MOTION` | Motion control | `—` |
| 865 | `ROBOT_NAVIGATION` | Navigation | `—` |
| 866 | `ROBOT_LOCALIZATION` | Localization hardware | `—` |
| 867 | `ROBOT_LIDAR` | Robot LiDAR | `—` |
| 868 | `ROBOT_RADAR` | Robot radar | `—` |
| 869 | `ROBOT_CAMERA` | Robot cameras | `—` |
| 870 | `ROBOT_IMU` | Robot IMUs | `—` |
| 871 | `ROBOT_FORCE` | Force feedback | `—` |
| 872 | `ROBOT_HAPTIC` | Robot haptics | `—` |
| 873 | `INDUSTRIAL` | Industrial devices | `—` |
| 874 | `INDUSTRIAL_PLC` | PLCs | `INDUSTRIAL` |
| 875 | `INDUSTRIAL_DCS` | Distributed control | `INDUSTRIAL` |
| 876 | `INDUSTRIAL_SCADA` | SCADA hardware | `INDUSTRIAL` |
| 877 | `INDUSTRIAL_FIELD_BUS` | Fieldbus | `INDUSTRIAL` |
| 878 | `INDUSTRIAL_MODBUS` | Modbus | `INDUSTRIAL` |
| 879 | `INDUSTRIAL_PROFINET` | PROFINET | `INDUSTRIAL` |
| 880 | `INDUSTRIAL_ETHERCAT` | EtherCAT | `INDUSTRIAL` |
| 881 | `INDUSTRIAL_CANOPEN` | CANopen | `INDUSTRIAL` |
| 882 | `INDUSTRIAL_PROFIBUS` | PROFIBUS | `INDUSTRIAL` |
| 883 | `INDUSTRIAL_OPC` | OPC interfaces | `INDUSTRIAL` |
| 884 | `INDUSTRIAL_IO` | Industrial I/O | `INDUSTRIAL` |
| 885 | `INDUSTRIAL_CONTROL` | Industrial controllers | `INDUSTRIAL` |
| 886 | `INDUSTRIAL_SAFETY` | Safety controllers | `INDUSTRIAL` |
| 887 | `INDUSTRIAL_MOTION` | Motion control | `INDUSTRIAL` |
| 888 | `INDUSTRIAL_DRIVE` | Drives | `INDUSTRIAL` |
| 889 | `INDUSTRIAL_INVERTER` | Industrial inverters | `INDUSTRIAL` |
| 890 | `INDUSTRIAL_METER` | Industrial meters | `INDUSTRIAL` |
| 891 | `INDUSTRIAL_ANALOG` | Analog instrumentation | `INDUSTRIAL` |
| 892 | `INDUSTRIAL_DIGITAL` | Digital instrumentation | `INDUSTRIAL` |
| 893 | `INDUSTRIAL_COUNTER` | Counters | `INDUSTRIAL` |
| 894 | `INDUSTRIAL_TIMER` | Industrial timers | `INDUSTRIAL` |
| 895 | `INDUSTRIAL_GATEWAY` | Gateways | `INDUSTRIAL` |
| 896 | `INDUSTRIAL_REMOTE_IO` | Remote I/O | `INDUSTRIAL` |
| 897 | `AUTO` | Automotive hardware | `—` |
| 898 | `AUTO_ECU` | ECUs | `AUTO` |
| 899 | `AUTO_CAN` | Automotive CAN | `AUTO` |
| 900 | `AUTO_CANFD` | Automotive CAN FD | `AUTO` |
| 901 | `AUTO_LIN` | Automotive LIN | `AUTO` |
| 902 | `AUTO_FLEXRAY` | FlexRay | `AUTO` |
| 903 | `AUTO_ETHERNET` | Automotive Ethernet | `AUTO` |
| 904 | `AUTO_MOST` | MOST | `AUTO` |
| 905 | `AUTO_DIAGNOSTICS` | Diagnostic interfaces | `AUTO` |
| 906 | `AUTO_OBD` | OBD | `AUTO` |
| 907 | `AUTO_OBD2` | OBD-II | `AUTO` |
| 908 | `AUTO_TELEMATICS` | Telematics | `AUTO` |
| 909 | `AUTO_GPS` | Automotive GNSS | `AUTO` |
| 910 | `AUTO_RADAR` | Automotive radar | `AUTO` |
| 911 | `AUTO_LIDAR` | Automotive LiDAR | `AUTO` |
| 912 | `AUTO_CAMERA` | Automotive cameras | `AUTO` |
| 913 | `AUTO_ULTRASONIC` | Ultrasonic parking sensors | `AUTO` |
| 914 | `AUTO_BMS` | Vehicle battery management | `AUTO` |
| 915 | `AUTO_CHARGING` | EV charging | `AUTO` |
| 916 | `AUTO_POWERTRAIN` | Powertrain interfaces | `AUTO` |
| 917 | `AUTO_BODY` | Body control | `AUTO` |
| 918 | `AUTO_INFOTAINMENT` | Infotainment | `AUTO` |
| 919 | `AUTO_AUDIO` | Automotive audio | `AUTO` |
| 920 | `AUTO_DISPLAY` | Automotive displays | `AUTO` |
| 921 | `AUTO_HMI` | Automotive HMI | `AUTO` |
| 922 | `AUTO_SAFETY` | Safety systems | `AUTO` |
| 923 | `AUTO_ADAS` | ADAS hardware | `AUTO` |
| 924 | `AUTO_V2X` | Vehicle-to-everything | `AUTO` |
| 925 | `AUTO_V2V` | Vehicle-to-vehicle | `AUTO` |
| 926 | `AUTO_V2I` | Vehicle-to-infrastructure | `AUTO` |
| 927 | `AUTO_V2P` | Vehicle-to-pedestrian | `AUTO` |
| 928 | `AUTO_V2N` | Vehicle-to-network | `AUTO` |
| 929 | `AUTO_TIRE` | Tire pressure systems | `AUTO` |
| 930 | `AUTO_TPMS` | TPMS | `AUTO` |
| 931 | `AUTO_GATEWAY` | Automotive gateways | `AUTO` |
| 932 | `AUTO_SECURE` | Automotive security | `AUTO` |
| 933 | `AUTO_KEY` | Automotive key systems | `AUTO` |
| 934 | `AUTO_IMMOBILIZER` | Immobilizers | `AUTO` |
| 935 | `AUTO_SEAT` | Seat controls | `AUTO` |
| 936 | `AUTO_CLIMATE` | Climate controls | `AUTO` |
| 937 | `AUTO_LIGHTING` | Automotive lighting | `AUTO` |
| 938 | `AUTO_MOTOR` | Automotive motor controllers | `AUTO` |
| 939 | `MOBILE` | Mobile hardware | `—` |
| 940 | `MOBILE_MODEM` | Mobile modems | `MOBILE` |
| 941 | `MOBILE_RF` | RF frontends | `MOBILE` |
| 942 | `MOBILE_SIM` | SIM interfaces | `MOBILE` |
| 943 | `MOBILE_ESIM` | eSIM | `MOBILE` |
| 944 | `MOBILE_UICC` | UICC | `MOBILE` |
| 945 | `MOBILE_DISPLAY` | Mobile displays | `MOBILE` |
| 946 | `MOBILE_TOUCH` | Mobile touch | `MOBILE` |
| 947 | `MOBILE_CAMERA` | Mobile cameras | `MOBILE` |
| 948 | `MOBILE_AUDIO` | Mobile audio | `MOBILE` |
| 949 | `MOBILE_SENSOR` | Mobile sensors | `MOBILE` |
| 950 | `MOBILE_POWER` | Mobile power | `MOBILE` |
| 951 | `MOBILE_CHARGING` | Mobile charging | `MOBILE` |
| 952 | `MOBILE_THERMAL` | Mobile thermal | `MOBILE` |
| 953 | `MOBILE_VIBRATOR` | Vibrator controllers | `MOBILE` |
| 954 | `MOBILE_BUTTON` | Mobile buttons | `MOBILE` |
| 955 | `MOBILE_FINGERPRINT` | Fingerprint hardware | `MOBILE` |
| 956 | `MOBILE_FACE` | Face authentication hardware | `MOBILE` |
| 957 | `MOBILE_NFC` | Mobile NFC | `MOBILE` |
| 958 | `MOBILE_UWB` | Mobile UWB | `MOBILE` |
| 959 | `MOBILE_WIRELESS` | Mobile wireless | `MOBILE` |
| 960 | `MOBILE_ANTENNA` | Antenna control | `MOBILE` |
| 961 | `MOBILE_RF_SWITCH` | RF switches | `MOBILE_RF` |
| 962 | `MOBILE_COEXISTENCE` | Wireless coexistence | `MOBILE` |
| 963 | `WEARABLE` | Wearable hardware | `—` |
| 964 | `WEARABLE_WATCH` | Smartwatch | `WEARABLE` |
| 965 | `WEARABLE_HEALTH` | Health sensors | `WEARABLE` |
| 966 | `WEARABLE_DISPLAY` | Wearable displays | `WEARABLE` |
| 967 | `WEARABLE_AUDIO` | Wearable audio | `WEARABLE` |
| 968 | `WEARABLE_HAPTIC` | Wearable haptics | `WEARABLE` |
| 969 | `WEARABLE_BATTERY` | Wearable power | `WEARABLE` |
| 970 | `WEARABLE_BIO` | Wearable biometric devices | `WEARABLE` |
| 971 | `EMBEDDED` | Embedded hardware | `—` |
| 972 | `EMBEDDED_CONTROLLER` | Embedded controllers | `EMBEDDED` |
| 973 | `EMBEDDED_DISPLAY` | Embedded displays | `EMBEDDED` |
| 974 | `EMBEDDED_SENSOR` | Embedded sensors | `EMBEDDED` |
| 975 | `EMBEDDED_STORAGE` | Embedded storage | `EMBEDDED` |
| 976 | `EMBEDDED_NETWORK` | Embedded networking | `EMBEDDED` |
| 977 | `EMBEDDED_POWER` | Embedded power | `EMBEDDED` |
| 978 | `EMBEDDED_FIRMWARE` | Embedded firmware interfaces | `EMBEDDED` |
| 979 | `EMBEDDED_DEBUG` | Embedded debug | `EMBEDDED` |
| 980 | `EMBEDDED_BOOT` | Embedded boot hardware | `EMBEDDED` |
| 981 | `PRINTER` | Printer devices | `—` |
| 982 | `PRINTER_USB` | USB printers | `PRINTER` |
| 983 | `PRINTER_NETWORK` | Network printers | `PRINTER` |
| 984 | `PRINTER_SERIAL` | Serial printers | `PRINTER` |
| 985 | `PRINTER_PARALLEL` | Parallel printers | `PRINTER` |
| 986 | `PRINTER_RAW` | Raw printer interfaces | `PRINTER` |
| 987 | `PRINTER_PCL` | PCL devices | `PRINTER` |
| 988 | `PRINTER_POSTSCRIPT` | PostScript devices | `PRINTER` |
| 989 | `PRINTER_LABEL` | Label printers | `PRINTER` |
| 990 | `PRINTER_THERMAL` | Thermal printers | `PRINTER` |
| 991 | `PRINTER_3D` | 3D printers | `PRINTER` |
| 992 | `SCANNER` | Scanner devices | `—` |
| 993 | `SCANNER_USB` | USB scanners | `SCANNER` |
| 994 | `SCANNER_NETWORK` | Network scanners | `SCANNER` |
| 995 | `SCANNER_DOCUMENT` | Document scanners | `SCANNER` |
| 996 | `SCANNER_FLATBED` | Flatbed scanners | `SCANNER` |
| 997 | `SCANNER_BARCODE` | Barcode scanners | `SCANNER` |
| 998 | `SCANNER_QR` | QR scanners | `SCANNER` |
| 999 | `SCANNER_OCR` | OCR hardware | `SCANNER` |
| 1000 | `SMARTCARD` | Smartcard devices | `—` |
| 1001 | `SMARTCARD_READER` | Smartcard readers | `SMARTCARD` |
| 1002 | `SMARTCARD_NFC` | NFC smartcards | `SMARTCARD` |
| 1003 | `SMARTCARD_CONTACT` | Contact smartcards | `SMARTCARD` |
| 1004 | `SMARTCARD_CONTACTLESS` | Contactless smartcards | `SMARTCARD` |
| 1005 | `OFFICE_PERIPHERAL` | Office peripherals | `—` |
| 1006 | `OFFICE_DOCK` | Office docks | `—` |
| 1007 | `OFFICE_KVM` | Office KVM | `—` |
| 1008 | `OFFICE_PRESENTATION` | Presentation devices | `—` |
| 1009 | `OFFICE_CONF` | Conference devices | `—` |
| 1010 | `REMOVABLE` | Removable media | `—` |
| 1011 | `REMOVABLE_FLASH` | Flash media | `REMOVABLE` |
| 1012 | `REMOVABLE_USB` | USB removable media | `REMOVABLE` |
| 1013 | `REMOVABLE_SD` | SD media | `REMOVABLE` |
| 1014 | `REMOVABLE_MMC` | MMC media | `REMOVABLE` |
| 1015 | `REMOVABLE_CF` | CompactFlash | `REMOVABLE` |
| 1016 | `REMOVABLE_MS` | Memory Stick | `REMOVABLE` |
| 1017 | `REMOVABLE_XD` | xD media | `REMOVABLE` |
| 1018 | `REMOVABLE_OPTICAL` | Removable optical media | `REMOVABLE` |
| 1019 | `REMOVABLE_TAPE` | Removable tape | `REMOVABLE` |
| 1020 | `REMOVABLE_HOTPLUG` | Hotplug media | `REMOVABLE` |
| 1021 | `REMOVABLE_ENCLOSURE` | Removable enclosures | `REMOVABLE` |
| 1022 | `REMOVABLE_CARD_READER` | Card readers | `REMOVABLE` |
| 1023 | `REMOVABLE_SECURITY` | Removable media security | `REMOVABLE` |
| 1024 | `COMMUNICATIONS` | Communications hardware | `—` |
| 1025 | `COMM_MODEM` | Modems | `—` |
| 1026 | `COMM_DSL` | DSL | `—` |
| 1027 | `COMM_CABLE` | Cable modems | `—` |
| 1028 | `COMM_SATELLITE` | Satellite communications | `—` |
| 1029 | `COMM_RADIO` | Radio interfaces | `—` |
| 1030 | `COMM_RF` | RF devices | `—` |
| 1031 | `COMM_TRANSCEIVER` | Transceivers | `—` |
| 1032 | `COMM_OPTICAL` | Optical communications | `—` |
| 1033 | `COMM_FIBER` | Fiber interfaces | `—` |
| 1034 | `COMM_SFP` | SFP | `—` |
| 1035 | `COMM_QSFP` | QSFP | `—` |
| 1036 | `COMM_SWITCH` | Switch ASICs | `—` |
| 1037 | `COMM_ROUTER` | Router ASICs | `—` |
| 1038 | `COMM_PACKET` | Packet processing | `—` |
| 1039 | `COMM_ACCELERATOR` | Communications accelerators | `—` |
| 1040 | `COMM_BASEBAND` | Baseband | `—` |
| 1041 | `COMM_RF_FRONTEND` | RF frontend | `COMM_RF` |
| 1042 | `COMM_ANTENNA` | Antenna systems | `—` |
| 1043 | `COMM_SIGNAL` | Signal processing | `—` |
| 1044 | `COMM_SDR` | Software-defined radio | `—` |
| 1045 | `COMM_DAB` | Digital radio | `—` |
| 1046 | `COMM_FM` | FM radio | `—` |
| 1047 | `COMM_AM` | AM radio | `—` |
| 1048 | `COMM_TV` | TV tuners | `—` |
| 1049 | `COMM_DVB` | DVB | `—` |
| 1050 | `COMM_ATSC` | ATSC | `—` |
| 1051 | `COMM_ISDB` | ISDB | `—` |
| 1052 | `COMM_DEMODULATOR` | Demodulators | `—` |
| 1053 | `COMM_TUNER` | Tuners | `—` |
| 1054 | `COMM_BROADCAST` | Broadcast interfaces | `—` |
| 1055 | `DEBUG` | Debug devices | `—` |
| 1056 | `DEBUG_JTAG` | JTAG | `DEBUG` |
| 1057 | `DEBUG_SWD` | SWD | `DEBUG` |
| 1058 | `DEBUG_TRACE` | Trace interfaces | `DEBUG` |
| 1059 | `DEBUG_ETM` | Embedded Trace Macrocell | `DEBUG` |
| 1060 | `DEBUG_ETE` | Embedded Trace Extension | `DEBUG` |
| 1061 | `DEBUG_ITM` | Instrumentation Trace Macrocell | `DEBUG` |
| 1062 | `DEBUG_DWT` | Data Watchpoint and Trace | `DEBUG` |
| 1063 | `DEBUG_PROBE` | Debug probes | `DEBUG` |
| 1064 | `DEBUG_UART` | Debug UART | `DEBUG` |
| 1065 | `DEBUG_USB` | USB debugging | `DEBUG` |
| 1066 | `DEBUG_PCIE` | PCIe debugging | `DEBUG` |
| 1067 | `DEBUG_POST` | POST interfaces | `DEBUG` |
| 1068 | `DEBUG_LED` | Debug indicators | `DEBUG` |
| 1069 | `DEBUG_DISPLAY` | Debug displays | `DEBUG` |
| 1070 | `DEBUG_CONSOLE` | Debug consoles | `DEBUG` |
| 1071 | `DEBUG_PROFILER` | Profiling hardware | `DEBUG` |
| 1072 | `DEBUG_COUNTER` | Performance counters | `DEBUG` |
| 1073 | `DEBUG_ANALYZER` | Hardware analyzers | `DEBUG` |
| 1074 | `DEBUG_LOGGER` | Hardware loggers | `DEBUG` |
| 1075 | `DEBUG_TEST` | Hardware test interfaces | `DEBUG` |
| 1076 | `DEBUG_BOUNDARY_SCAN` | Boundary scan | `DEBUG` |
| 1077 | `DEBUG_BIST` | Built-in self-test | `DEBUG` |
| 1078 | `DEBUG_DIAGNOSTICS` | Diagnostic hardware | `DEBUG` |
| 1079 | `DEBUG_FAULT` | Fault-injection test interfaces | `DEBUG` |
| 1080 | `DEBUG_VIRTUAL` | Virtual debugging | `DEBUG` |
| 1081 | `LEGACY` | Legacy hardware | `—` |
| 1082 | `LEGACY_ISA` | ISA | `LEGACY` |
| 1083 | `LEGACY_EISA` | EISA | `LEGACY` |
| 1084 | `LEGACY_MCA` | MCA | `LEGACY` |
| 1085 | `LEGACY_VLB` | VLB | `LEGACY` |
| 1086 | `LEGACY_PCMCIA` | PCMCIA | `LEGACY` |
| 1087 | `LEGACY_PS2` | PS/2 | `LEGACY` |
| 1088 | `LEGACY_LPT` | Parallel port | `LEGACY` |
| 1089 | `LEGACY_GAMEPORT` | Gameport | `LEGACY` |
| 1090 | `LEGACY_FDC` | Floppy controller | `LEGACY` |
| 1091 | `LEGACY_PIC` | Legacy PIC | `LEGACY` |
| 1092 | `LEGACY_PIT` | Legacy PIT | `LEGACY` |
| 1093 | `LEGACY_VGA` | VGA | `LEGACY` |
| 1094 | `LEGACY_BIOS` | Legacy BIOS interfaces | `LEGACY` |
| 1095 | `LEGACY_SERIAL` | Legacy serial | `LEGACY` |
| 1096 | `LEGACY_PARALLEL` | Legacy parallel | `LEGACY` |
| 1097 | `LEGACY_AUDIO` | Legacy audio | `LEGACY` |
| 1098 | `LEGACY_STORAGE` | Legacy storage | `LEGACY` |
| 1099 | `LEGACY_NETWORK` | Legacy networking | `LEGACY` |
| 1100 | `MISC` | Miscellaneous hardware | `—` |
| 1101 | `MISC_VENDOR` | Vendor-specific devices | `MISC` |
| 1102 | `MISC_UNKNOWN` | Unknown but identified devices | `MISC` |
| 1103 | `MISC_BRIDGE` | Miscellaneous bridges | `MISC` |
| 1104 | `MISC_ADAPTER` | Miscellaneous adapters | `MISC` |
| 1105 | `MISC_CONVERTER` | Miscellaneous converters | `MISC` |
| 1106 | `MISC_MUX` | Miscellaneous multiplexers | `MISC` |
| 1107 | `MISC_EXPANDER` | Miscellaneous expanders | `MISC` |
| 1108 | `MISC_CONTROLLER` | Miscellaneous controllers | `MISC` |
| 1109 | `MISC_COPROCESSOR` | Coprocessors | `MISC` |
| 1110 | `MISC_ACCELERATOR` | Miscellaneous accelerators | `MISC` |
| 1111 | `MISC_VIRTUAL` | Miscellaneous virtual devices | `MISC` |
| 1112 | `MISC_PLATFORM` | Miscellaneous platform devices | `MISC` |
| 1113 | `MISC_EXPERIMENTAL` | Experimental device classes | `MISC` |
