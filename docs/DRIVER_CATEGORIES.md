# APDRVB Driver Category Registry

Registry version 1. 1123 standard categories.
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
| 225 | `PORTS` | Ports, connectors and high-speed serial buses | `—` |
| 226 | `PORTS_USB` | USB ports | `PORTS` |
| 227 | `PORTS_USB_C` | USB-C ports | `PORTS_USB` |
| 228 | `PORTS_USB4` | USB4 ports | `PORTS` |
| 229 | `PORTS_THUNDERBOLT` | Thunderbolt ports | `PORTS` |
| 230 | `PORTS_THUNDERBOLT_1` | Thunderbolt 1 | `PORTS_THUNDERBOLT` |
| 231 | `PORTS_THUNDERBOLT_2` | Thunderbolt 2 | `PORTS_THUNDERBOLT` |
| 232 | `PORTS_THUNDERBOLT_3` | Thunderbolt 3 | `PORTS_THUNDERBOLT` |
| 233 | `PORTS_THUNDERBOLT_4` | Thunderbolt 4 | `PORTS_THUNDERBOLT` |
| 234 | `PORTS_THUNDERBOLT_5` | Thunderbolt 5 | `PORTS_THUNDERBOLT` |
| 235 | `NETWORK` | General networking | `—` |
| 236 | `NETWORK_CONTROLLER` | Network controllers | `NETWORK` |
| 237 | `NETWORK_ETHERNET` | Ethernet | `NETWORK` |
| 238 | `NETWORK_WIFI` | Wi-Fi | `NETWORK` |
| 239 | `NETWORK_WLAN` | Wireless LAN | `NETWORK` |
| 240 | `NETWORK_BLUETOOTH` | Bluetooth networking | `NETWORK` |
| 241 | `NETWORK_CELLULAR` | Cellular networking | `NETWORK` |
| 242 | `NETWORK_MODEM` | Modems | `NETWORK` |
| 243 | `NETWORK_5G` | 5G | `NETWORK` |
| 244 | `NETWORK_4G` | 4G/LTE | `NETWORK` |
| 245 | `NETWORK_3G` | 3G | `NETWORK` |
| 246 | `NETWORK_2G` | 2G | `NETWORK` |
| 247 | `NETWORK_NR` | 5G NR | `NETWORK` |
| 248 | `NETWORK_LTE` | LTE | `NETWORK` |
| 249 | `NETWORK_GSM` | GSM | `NETWORK` |
| 250 | `NETWORK_CDMA` | CDMA | `NETWORK` |
| 251 | `NETWORK_WIMAX` | WiMAX | `NETWORK` |
| 252 | `NETWORK_ZIGBEE` | Zigbee networking | `NETWORK` |
| 253 | `NETWORK_THREAD` | Thread | `NETWORK` |
| 254 | `NETWORK_MATTER` | Matter networking | `NETWORK` |
| 255 | `NETWORK_ZWAVE` | Z-Wave | `NETWORK` |
| 256 | `NETWORK_LORA` | LoRa | `NETWORK` |
| 257 | `NETWORK_LORAWAN` | LoRaWAN | `NETWORK` |
| 258 | `NETWORK_NFC` | NFC networking | `NETWORK` |
| 259 | `NETWORK_UWB` | UWB networking | `NETWORK` |
| 260 | `NETWORK_IR` | Infrared networking | `NETWORK` |
| 261 | `NETWORK_FIBER` | Fiber network interfaces | `NETWORK` |
| 262 | `NETWORK_OPTICAL` | Optical networking | `NETWORK` |
| 263 | `NETWORK_FC` | Fibre Channel networking | `NETWORK` |
| 264 | `NETWORK_INFINIBAND` | InfiniBand | `NETWORK` |
| 265 | `NETWORK_RDMA` | RDMA | `NETWORK` |
| 266 | `NETWORK_ROCE` | RoCE | `NETWORK` |
| 267 | `NETWORK_IWARP` | iWARP | `NETWORK` |
| 268 | `NETWORK_DPU` | DPU networking | `NETWORK` |
| 269 | `NETWORK_SMARTNIC` | SmartNIC | `NETWORK` |
| 270 | `NETWORK_VIRTUAL` | Virtual network devices | `NETWORK` |
| 271 | `NETWORK_VIRTIO` | VirtIO networking | `NETWORK` |
| 272 | `NETWORK_LOOPBACK` | Loopback | `NETWORK` |
| 273 | `NETWORK_TUN` | TUN | `NETWORK` |
| 274 | `NETWORK_TAP` | TAP | `NETWORK` |
| 275 | `NETWORK_BRIDGE` | Network bridge devices | `NETWORK` |
| 276 | `NETWORK_SWITCH` | Network switch devices | `NETWORK` |
| 277 | `NETWORK_ROUTER` | Router hardware | `NETWORK` |
| 278 | `NETWORK_PHY` | PHY devices | `NETWORK` |
| 279 | `NETWORK_MAC` | MAC devices | `NETWORK` |
| 280 | `NETWORK_SFP` | SFP interfaces | `NETWORK` |
| 281 | `NETWORK_QSFP` | QSFP interfaces | `NETWORK` |
| 282 | `NETWORK_PON` | Passive optical networking | `NETWORK` |
| 283 | `NETWORK_GPON` | GPON | `NETWORK` |
| 284 | `NETWORK_EPON` | EPON | `NETWORK` |
| 285 | `NETWORK_DOCSIS` | DOCSIS | `NETWORK` |
| 286 | `NETWORK_POWERLINE` | Powerline networking | `NETWORK` |
| 287 | `NETWORK_AVB` | Audio Video Bridging | `NETWORK` |
| 288 | `NETWORK_TSN` | Time-Sensitive Networking | `NETWORK` |
| 289 | `NETWORK_CAN` | CAN networking | `NETWORK` |
| 290 | `NETWORK_CANFD` | CAN FD | `NETWORK` |
| 291 | `NETWORK_LIN` | LIN bus networking | `NETWORK` |
| 292 | `NETWORK_FLEXRAY` | FlexRay | `NETWORK` |
| 293 | `NETWORK_AUTOMOTIVE_ETH` | Automotive Ethernet | `NETWORK` |
| 294 | `NETWORK_MESH` | Mesh networking | `NETWORK` |
| 295 | `NETWORK_OFFLOAD` | Network offload engines | `NETWORK` |
| 296 | `NETWORK_PACKET_ACCEL` | Packet acceleration | `NETWORK` |
| 297 | `NETWORK_SECURITY` | Network security hardware | `NETWORK` |
| 298 | `NETWORK_FIREWALL` | Firewall hardware | `NETWORK` |
| 299 | `NETWORK_FILTER` | Network filtering devices | `NETWORK` |
| 300 | `USB` | General USB | `—` |
| 301 | `USB_HOST` | USB host controllers | `USB` |
| 302 | `USB_DEVICE` | USB device controllers | `USB` |
| 303 | `USB_XHCI` | xHCI | `USB` |
| 304 | `USB_EHCI` | EHCI | `USB` |
| 305 | `USB_OHCI` | OHCI | `USB` |
| 306 | `USB_UHCI` | UHCI | `USB` |
| 307 | `USB_USB1` | USB 1.x | `USB` |
| 308 | `USB_USB2` | USB 2.0 | `USB` |
| 309 | `USB_USB3` | USB 3.x | `USB` |
| 310 | `USB_USB4` | USB4 | `USB` |
| 311 | `USB_TYPEC` | USB Type-C | `USB` |
| 312 | `USB_PD` | USB Power Delivery | `USB` |
| 313 | `USB_ALT_MODE` | USB alternate modes | `USB` |
| 314 | `USB_HUB` | USB hubs | `USB` |
| 315 | `USB_DOCK` | USB docks | `USB` |
| 316 | `USB_STORAGE` | USB mass storage | `USB` |
| 317 | `USB_AUDIO` | USB audio | `USB` |
| 318 | `USB_VIDEO` | USB video | `USB` |
| 319 | `USB_HID` | USB HID | `USB` |
| 320 | `USB_SERIAL` | USB serial | `USB` |
| 321 | `USB_PRINTER` | USB printers | `USB` |
| 322 | `USB_NETWORK` | USB networking | `USB` |
| 323 | `USB_DEBUG` | USB debug interfaces | `USB` |
| 324 | `USB_SECURITY` | USB security devices | `USB` |
| 325 | `USB_CHARGER` | USB charging devices | `USB` |
| 326 | `USB_ACCESSORY` | USB accessories | `USB` |
| 327 | `USB_RETIMER` | USB retimers | `USB` |
| 328 | `USB_MUX` | USB multiplexers | `USB` |
| 329 | `USB_BRIDGE` | USB bridges | `USB` |
| 330 | `USB4_ROUTER` | USB4 routers | `—` |
| 331 | `USB_THUNDERBOLT` | Thunderbolt | `USB` |
| 332 | `USB_THUNDERBOLT3` | Thunderbolt 3 | `USB` |
| 333 | `USB_THUNDERBOLT4` | Thunderbolt 4 | `USB` |
| 334 | `USB_THUNDERBOLT5` | Thunderbolt 5 | `USB` |
| 335 | `BUS` | General bus infrastructure | `—` |
| 336 | `BUS_PCI` | PCI | `BUS` |
| 337 | `BUS_PCIE` | PCI Express | `BUS` |
| 338 | `BUS_PCI_X` | PCI-X | `BUS_PCI` |
| 339 | `BUS_AGP` | AGP | `BUS` |
| 340 | `BUS_CXL` | Compute Express Link | `BUS` |
| 341 | `BUS_THUNDERBOLT` | Thunderbolt | `BUS` |
| 342 | `BUS_HYPERTRANSPORT` | HyperTransport | `BUS` |
| 343 | `BUS_QPI` | Intel QPI | `BUS` |
| 344 | `BUS_UPI` | Intel UPI | `BUS` |
| 345 | `BUS_INFINITY_FABRIC` | AMD Infinity Fabric | `BUS` |
| 346 | `BUS_AMBA` | AMBA | `BUS` |
| 347 | `BUS_AXI` | AXI | `BUS` |
| 348 | `BUS_AHB` | AHB | `BUS` |
| 349 | `BUS_APB` | APB | `BUS` |
| 350 | `BUS_WISHBONE` | Wishbone | `BUS` |
| 351 | `BUS_OPENCORES` | OpenCores interconnect | `BUS` |
| 352 | `BUS_VME` | VME | `BUS` |
| 353 | `BUS_CAMAC` | CAMAC | `BUS` |
| 354 | `BUS_PCCARD` | PC Card | `BUS` |
| 355 | `BUS_CARDBUS` | CardBus | `BUS` |
| 356 | `BUS_EXPRESSCARD` | ExpressCard | `BUS` |
| 357 | `BUS_MXM` | MXM | `BUS` |
| 358 | `BUS_MINIPCIE` | Mini PCIe | `BUS` |
| 359 | `BUS_M2` | M.2 | `BUS` |
| 360 | `BUS_OCULINK` | OCuLink | `BUS` |
| 361 | `BUS_SATA` | SATA interconnect | `BUS` |
| 362 | `BUS_SAS` | SAS interconnect | `BUS` |
| 363 | `BUS_FABRIC` | General fabric | `BUS` |
| 364 | `BUS_BRIDGE` | Bus bridges | `BUS` |
| 365 | `BUS_SWITCH` | Bus switches | `BUS` |
| 366 | `BUS_MUX` | Bus multiplexers | `BUS` |
| 367 | `BUS_RETIMER` | Bus retimers | `BUS` |
| 368 | `BUS_ENUMERATION` | Bus enumeration | `BUS` |
| 369 | `BUS_HOTPLUG` | Bus hotplug | `BUS` |
| 370 | `BUS_RESOURCE` | Bus resource allocation | `BUS` |
| 371 | `BUS_POWER` | Bus power coordination | `BUS` |
| 372 | `BUS_SECURITY` | Bus security | `BUS` |
| 373 | `BUS_VIRTUAL` | Virtual buses | `BUS` |
| 374 | `BUS_VIRTIO` | VirtIO bus | `BUS` |
| 375 | `BUS_PLATFORM` | Platform bus | `BUS` |
| 376 | `BUS_DEVICE_TREE` | Device Tree bus integration | `BUS` |
| 377 | `ME` | Intel Management Engine | `—` |
| 378 | `ME_INTEL` | Intel ME | `ME` |
| 379 | `ME_AMT` | Intel AMT | `ME` |
| 380 | `ME_HECI` | Host Embedded Controller Interface | `ME` |
| 381 | `ME_SOL` | Serial-over-LAN | `ME` |
| 382 | `ME_POWER` | ME power integration | `ME` |
| 383 | `ME_SECURITY` | ME security integration | `ME` |
| 384 | `ME_FIRMWARE` | ME firmware interfaces | `ME` |
| 385 | `ME_STATUS` | ME status and diagnostics | `ME` |
| 386 | `AMD_PSP` | AMD Platform Security Processor | `—` |
| 387 | `AMD_SMU` | AMD System Management Unit | `—` |
| 388 | `AMD_MP2` | AMD Sensor Fusion Hub | `—` |
| 389 | `PLATFORM_MANAGEMENT` | General platform management | `PLATFORM` |
| 390 | `PLATFORM_BMC` | Baseboard management controllers | `PLATFORM` |
| 391 | `PLATFORM_IPMI` | IPMI | `PLATFORM` |
| 392 | `PLATFORM_REDFISH` | Redfish interfaces | `PLATFORM` |
| 393 | `PLATFORM_DASH` | DASH management | `PLATFORM` |
| 394 | `PLATFORM_MANAGEMENT_BUS` | Management bus | `PLATFORM_MANAGEMENT` |
| 395 | `PLATFORM_MANAGEMENT_NETWORK` | Management networking | `PLATFORM_MANAGEMENT` |
| 396 | `PLATFORM_MANAGEMENT_STORAGE` | Management storage | `PLATFORM_MANAGEMENT` |
| 397 | `PLATFORM_MANAGEMENT_POWER` | Management power | `PLATFORM_MANAGEMENT` |
| 398 | `PLATFORM_MANAGEMENT_THERMAL` | Management thermal | `PLATFORM_MANAGEMENT` |
| 399 | `INPUT` | General input | `—` |
| 400 | `INPUT_KEYBOARD` | Keyboards | `INPUT` |
| 401 | `INPUT_MOUSE` | Mice | `INPUT` |
| 402 | `INPUT_TOUCHPAD` | Touchpads | `INPUT` |
| 403 | `INPUT_TOUCHSCREEN` | Touchscreens | `INPUT` |
| 404 | `INPUT_TRACKBALL` | Trackballs | `INPUT` |
| 405 | `INPUT_TRACKPOINT` | Trackpoints | `INPUT` |
| 406 | `INPUT_STYLUS` | Stylus | `INPUT` |
| 407 | `INPUT_PEN` | Digital pens | `INPUT` |
| 408 | `INPUT_DIGITIZER` | Digitizers | `INPUT` |
| 409 | `INPUT_TABLET` | Graphics tablets | `INPUT` |
| 410 | `INPUT_GAMEPAD` | Gamepads | `INPUT` |
| 411 | `INPUT_JOYSTICK` | Joysticks | `INPUT` |
| 412 | `INPUT_FLIGHT_STICK` | Flight sticks | `INPUT` |
| 413 | `INPUT_WHEEL` | Steering wheels | `INPUT` |
| 414 | `INPUT_PEDALS` | Pedals | `INPUT` |
| 415 | `INPUT_CONTROLLER` | Controllers | `INPUT` |
| 416 | `INPUT_HID` | HID | `INPUT` |
| 417 | `INPUT_HID_I2C` | HID over I2C | `INPUT_HID` |
| 418 | `INPUT_HID_SPI` | HID over SPI | `INPUT_HID` |
| 419 | `INPUT_HID_USB` | HID over USB | `INPUT_HID` |
| 420 | `INPUT_HID_BLUETOOTH` | HID over Bluetooth | `INPUT_HID` |
| 421 | `INPUT_BUTTON` | Buttons | `INPUT` |
| 422 | `INPUT_SWITCH` | Switches | `INPUT` |
| 423 | `INPUT_ENCODER` | Encoders | `INPUT` |
| 424 | `INPUT_ROTARY` | Rotary controls | `INPUT` |
| 425 | `INPUT_REMOTE` | Remote controls | `INPUT` |
| 426 | `INPUT_IR` | Infrared input | `INPUT` |
| 427 | `INPUT_NFC` | NFC input | `INPUT` |
| 428 | `INPUT_FINGERPRINT` | Fingerprint input | `INPUT` |
| 429 | `INPUT_BIOMETRIC` | Biometric input interfaces | `INPUT` |
| 430 | `INPUT_GESTURE` | Gesture input | `INPUT` |
| 431 | `INPUT_PROXIMITY` | Proximity input | `INPUT` |
| 432 | `INPUT_MOTION` | Motion input | `INPUT` |
| 433 | `INPUT_VR` | VR controllers | `INPUT` |
| 434 | `INPUT_AR` | AR controllers | `INPUT` |
| 435 | `INPUT_ACCESSIBILITY` | Accessibility input | `INPUT` |
| 436 | `INPUT_BRAILLE` | Braille input | `INPUT` |
| 437 | `INPUT_EYE_TRACKING` | Eye tracking | `INPUT` |
| 438 | `INPUT_HEAD_TRACKING` | Head tracking | `INPUT` |
| 439 | `INPUT_VOICE` | Voice input devices | `INPUT` |
| 440 | `OUTPUT` | General output | `—` |
| 441 | `OUTPUT_PRINTER` | Printers | `OUTPUT` |
| 442 | `OUTPUT_SCANNER` | Scanners | `OUTPUT` |
| 443 | `OUTPUT_PLOTTER` | Plotters | `OUTPUT` |
| 444 | `OUTPUT_PROJECTOR` | Projectors | `OUTPUT` |
| 445 | `OUTPUT_HAPTIC` | Haptic output | `OUTPUT` |
| 446 | `OUTPUT_VIBRATION` | Vibration devices | `OUTPUT` |
| 447 | `OUTPUT_LED` | LED indicators | `OUTPUT` |
| 448 | `OUTPUT_RGB` | RGB lighting | `OUTPUT` |
| 449 | `OUTPUT_STATUS` | Status indicators | `OUTPUT` |
| 450 | `OUTPUT_SIGNAGE` | Digital signage | `OUTPUT` |
| 451 | `OUTPUT_BRAILLE` | Braille output | `OUTPUT` |
| 452 | `OUTPUT_ACCESSIBILITY` | Accessibility output | `OUTPUT` |
| 453 | `OUTPUT_SMARTCARD` | Smartcard interfaces | `OUTPUT` |
| 454 | `OUTPUT_ACTUATOR` | Actuators | `OUTPUT` |
| 455 | `OUTPUT_RELAY` | Relay devices | `OUTPUT` |
| 456 | `OUTPUT_MOTOR` | Motor controllers | `OUTPUT` |
| 457 | `OUTPUT_SERVO` | Servo controllers | `OUTPUT` |
| 458 | `OUTPUT_LIGHTING` | Lighting controllers | `OUTPUT` |
| 459 | `OUTPUT_FAN` | Fan controllers | `OUTPUT` |
| 460 | `OUTPUT_PANEL` | Output panels | `OUTPUT` |
| 461 | `OUTPUT_KVM` | KVM output | `OUTPUT` |
| 462 | `OUTPUT_VIRTUAL` | Virtual output | `OUTPUT` |
| 463 | `AUDIO` | General audio | `—` |
| 464 | `AUDIO_CONTROLLER` | Audio controllers | `AUDIO` |
| 465 | `AUDIO_CODEC` | Audio codecs | `AUDIO` |
| 466 | `AUDIO_DSP` | Audio DSP | `AUDIO` |
| 467 | `AUDIO_HDA` | Intel High Definition Audio | `AUDIO` |
| 468 | `AUDIO_AC97` | AC97 | `AUDIO` |
| 469 | `AUDIO_I2S` | I2S | `AUDIO` |
| 470 | `AUDIO_TDM` | TDM audio | `AUDIO` |
| 471 | `AUDIO_PDM` | PDM audio | `AUDIO` |
| 472 | `AUDIO_SPDIF` | S/PDIF | `AUDIO` |
| 473 | `AUDIO_AES` | AES audio | `AUDIO` |
| 474 | `AUDIO_ADAT` | ADAT | `AUDIO` |
| 475 | `AUDIO_MIDI` | MIDI | `AUDIO` |
| 476 | `AUDIO_USB` | USB audio | `AUDIO` |
| 477 | `AUDIO_BLUETOOTH` | Bluetooth audio | `AUDIO` |
| 478 | `AUDIO_ANALOG` | Analog audio | `AUDIO` |
| 479 | `AUDIO_DIGITAL` | Digital audio | `AUDIO` |
| 480 | `AUDIO_INPUT` | Audio input | `AUDIO` |
| 481 | `AUDIO_OUTPUT` | Audio output | `AUDIO` |
| 482 | `AUDIO_MICROPHONE` | Microphones | `AUDIO` |
| 483 | `AUDIO_SPEAKER` | Speakers | `AUDIO` |
| 484 | `AUDIO_HEADPHONE` | Headphones | `AUDIO` |
| 485 | `AUDIO_AMPLIFIER` | Amplifiers | `AUDIO` |
| 486 | `AUDIO_DAC` | DAC | `AUDIO` |
| 487 | `AUDIO_ADC` | ADC | `AUDIO` |
| 488 | `AUDIO_MIXER` | Mixers | `AUDIO` |
| 489 | `AUDIO_INTERFACE` | Audio interfaces | `AUDIO` |
| 490 | `AUDIO_PRO` | Professional audio | `AUDIO` |
| 491 | `AUDIO_SURROUND` | Surround audio | `AUDIO` |
| 492 | `AUDIO_SPATIAL` | Spatial audio hardware | `AUDIO` |
| 493 | `AUDIO_VOICE` | Voice processing | `AUDIO` |
| 494 | `AUDIO_ECHO` | Echo cancellation hardware | `AUDIO` |
| 495 | `AUDIO_NOISE` | Noise processing hardware | `AUDIO` |
| 496 | `AUDIO_HAPTIC` | Audio-haptic interfaces | `AUDIO` |
| 497 | `AUDIO_VIRTUAL` | Virtual audio | `AUDIO` |
| 498 | `AUDIO_HDMI` | HDMI audio | `AUDIO` |
| 499 | `AUDIO_DISPLAYPORT` | DisplayPort audio | `AUDIO` |
| 500 | `AUDIO_FIRMWARE` | Audio firmware interfaces | `AUDIO` |
| 501 | `AUDIO_POWER` | Audio power management | `AUDIO` |
| 502 | `CAMERA` | Cameras | `—` |
| 503 | `CAMERA_USB` | USB cameras | `CAMERA` |
| 504 | `CAMERA_MIPI` | MIPI cameras | `CAMERA` |
| 505 | `CAMERA_CSI` | CSI cameras | `CAMERA` |
| 506 | `CAMERA_ISP` | Image signal processors | `CAMERA` |
| 507 | `CAMERA_DEPTH` | Depth cameras | `CAMERA` |
| 508 | `CAMERA_STEREO` | Stereo cameras | `CAMERA` |
| 509 | `CAMERA_TOF` | Time-of-flight cameras | `CAMERA` |
| 510 | `CAMERA_INFRARED` | Infrared cameras | `CAMERA` |
| 511 | `CAMERA_THERMAL` | Thermal cameras | `CAMERA` |
| 512 | `CAMERA_WEBCAM` | Webcams | `CAMERA` |
| 513 | `CAMERA_DOCUMENT` | Document cameras | `CAMERA` |
| 514 | `CAMERA_SCANNER` | Imaging scanners | `CAMERA` |
| 515 | `CAMERA_CAPTURE` | Capture devices | `CAMERA` |
| 516 | `CAMERA_FRAME_GRABBER` | Frame grabbers | `CAMERA` |
| 517 | `CAMERA_CODEC` | Camera codecs | `CAMERA` |
| 518 | `CAMERA_FLASH` | Camera flash | `CAMERA` |
| 519 | `CAMERA_LENS` | Lens controllers | `CAMERA` |
| 520 | `CAMERA_FOCUS` | Focus controllers | `CAMERA` |
| 521 | `CAMERA_STABILIZATION` | Stabilization hardware | `CAMERA` |
| 522 | `CAMERA_PRIVACY` | Camera privacy controllers | `CAMERA` |
| 523 | `CAMERA_VIRTUAL` | Virtual cameras | `CAMERA` |
| 524 | `IMAGE_ACCELERATOR` | Image accelerators | `—` |
| 525 | `IMAGE_PROCESSING` | Image processing hardware | `—` |
| 526 | `IMAGE_ENCODING` | Image encoding hardware | `—` |
| 527 | `IMAGE_DECODING` | Image decoding hardware | `—` |
| 528 | `SENSOR` | General sensors | `—` |
| 529 | `SENSOR_ACCELEROMETER` | Accelerometers | `SENSOR` |
| 530 | `SENSOR_GYROSCOPE` | Gyroscopes | `SENSOR` |
| 531 | `SENSOR_MAGNETOMETER` | Magnetometers | `SENSOR` |
| 532 | `SENSOR_COMPASS` | Compass | `SENSOR` |
| 533 | `SENSOR_BAROMETER` | Barometers | `SENSOR` |
| 534 | `SENSOR_PRESSURE` | Pressure sensors | `SENSOR` |
| 535 | `SENSOR_TEMPERATURE` | Temperature sensors | `SENSOR` |
| 536 | `SENSOR_HUMIDITY` | Humidity sensors | `SENSOR` |
| 537 | `SENSOR_LIGHT` | Ambient light | `SENSOR` |
| 538 | `SENSOR_PROXIMITY` | Proximity sensors | `SENSOR` |
| 539 | `SENSOR_COLOR` | Color sensors | `SENSOR` |
| 540 | `SENSOR_GESTURE` | Gesture sensors | `SENSOR` |
| 541 | `SENSOR_MOTION` | Motion sensors | `SENSOR` |
| 542 | `SENSOR_PRESENCE` | Presence sensors | `SENSOR` |
| 543 | `SENSOR_OCCUPANCY` | Occupancy sensors | `SENSOR` |
| 544 | `SENSOR_HALL` | Hall sensors | `SENSOR` |
| 545 | `SENSOR_HALL_EFFECT` | Hall-effect sensors | `SENSOR_HALL` |
| 546 | `SENSOR_GPS` | GPS receivers | `SENSOR` |
| 547 | `SENSOR_GNSS` | GNSS receivers | `SENSOR` |
| 548 | `SENSOR_ULTRASONIC` | Ultrasonic sensors | `SENSOR` |
| 549 | `SENSOR_RADAR` | Radar sensors | `SENSOR` |
| 550 | `SENSOR_LIDAR` | LiDAR | `SENSOR` |
| 551 | `SENSOR_TOF` | Time-of-flight | `SENSOR` |
| 552 | `SENSOR_GAS` | Gas sensors | `SENSOR` |
| 553 | `SENSOR_AIR_QUALITY` | Air quality | `SENSOR` |
| 554 | `SENSOR_CO2` | CO2 sensors | `SENSOR` |
| 555 | `SENSOR_PARTICULATE` | Particulate sensors | `SENSOR` |
| 556 | `SENSOR_FLAME` | Flame sensors | `SENSOR` |
| 557 | `SENSOR_SMOKE` | Smoke sensors | `SENSOR` |
| 558 | `SENSOR_WATER` | Water sensors | `SENSOR` |
| 559 | `SENSOR_LEAK` | Leak sensors | `SENSOR` |
| 560 | `SENSOR_VIBRATION` | Vibration sensors | `SENSOR` |
| 561 | `SENSOR_STRAIN` | Strain sensors | `SENSOR` |
| 562 | `SENSOR_LOAD` | Load sensors | `SENSOR` |
| 563 | `SENSOR_FORCE` | Force sensors | `SENSOR` |
| 564 | `SENSOR_TORQUE` | Torque sensors | `SENSOR` |
| 565 | `SENSOR_FLOW` | Flow sensors | `SENSOR` |
| 566 | `SENSOR_LEVEL` | Level sensors | `SENSOR` |
| 567 | `SENSOR_ROTATION` | Rotation sensors | `SENSOR` |
| 568 | `SENSOR_POSITION` | Position sensors | `SENSOR` |
| 569 | `SENSOR_DISTANCE` | Distance sensors | `SENSOR` |
| 570 | `SENSOR_SPEED` | Speed sensors | `SENSOR` |
| 571 | `SENSOR_CURRENT` | Current sensors | `SENSOR` |
| 572 | `SENSOR_VOLTAGE` | Voltage sensors | `SENSOR` |
| 573 | `SENSOR_POWER` | Power sensors | `SENSOR` |
| 574 | `SENSOR_ENERGY` | Energy sensors | `SENSOR` |
| 575 | `SENSOR_BATTERY` | Battery sensors | `SENSOR` |
| 576 | `SENSOR_BIOMETRIC` | Biometric sensors | `SENSOR` |
| 577 | `SENSOR_HEART_RATE` | Heart-rate interfaces | `SENSOR` |
| 578 | `SENSOR_BLOOD_OXYGEN` | Oxygen sensors | `SENSOR` |
| 579 | `SENSOR_MEDICAL` | Medical sensors | `SENSOR` |
| 580 | `SENSOR_INDUSTRIAL` | Industrial sensors | `SENSOR` |
| 581 | `SENSOR_AUTOMOTIVE` | Automotive sensors | `SENSOR` |
| 582 | `SENSOR_VIRTUAL` | Virtual sensors | `SENSOR` |
| 583 | `POWER` | General power management | `—` |
| 584 | `POWER_CONTROLLER` | Power controllers | `POWER` |
| 585 | `POWER_SUPPLY` | Power supplies | `POWER` |
| 586 | `POWER_PSU` | PSU interfaces | `POWER` |
| 587 | `POWER_BATTERY` | Batteries | `POWER` |
| 588 | `POWER_BMS` | Battery management systems | `POWER` |
| 589 | `POWER_CHARGER` | Chargers | `POWER` |
| 590 | `POWER_USB_PD` | USB Power Delivery | `POWER` |
| 591 | `POWER_WIRELESS` | Wireless charging | `POWER` |
| 592 | `POWER_ACPI` | ACPI power interfaces | `POWER` |
| 593 | `POWER_PM` | Power management | `POWER` |
| 594 | `POWER_SLEEP` | Sleep states | `POWER` |
| 595 | `POWER_HIBERNATION` | Hibernation interfaces | `POWER` |
| 596 | `POWER_WAKE` | Wake controllers | `POWER` |
| 597 | `POWER_REGULATOR` | Voltage regulators | `POWER` |
| 598 | `POWER_VRM` | Voltage regulator modules | `POWER` |
| 599 | `POWER_VOLTAGE` | Voltage control | `POWER` |
| 600 | `POWER_CURRENT` | Current control | `POWER` |
| 601 | `POWER_ENERGY` | Energy monitoring | `POWER` |
| 602 | `POWER_METER` | Power meters | `POWER` |
| 603 | `POWER_UPS` | UPS interfaces | `POWER` |
| 604 | `POWER_SOLAR` | Solar controllers | `POWER` |
| 605 | `POWER_INVERTER` | Inverters | `POWER` |
| 606 | `POWER_PMIC` | Power management ICs | `POWER` |
| 607 | `POWER_DVFS` | Dynamic voltage/frequency scaling | `POWER` |
| 608 | `POWER_DOMAIN` | Power domains | `POWER` |
| 609 | `POWER_SEQUENCE` | Power sequencing | `POWER` |
| 610 | `POWER_THROTTLING` | Power throttling | `POWER` |
| 611 | `POWER_LIMIT` | Power limits | `POWER` |
| 612 | `POWER_EFFICIENCY` | Efficiency controls | `POWER` |
| 613 | `THERMAL` | General thermal management | `—` |
| 614 | `THERMAL_CONTROLLER` | Thermal controllers | `THERMAL` |
| 615 | `THERMAL_ZONE` | Thermal zones | `THERMAL` |
| 616 | `THERMAL_SENSOR` | Thermal sensors | `THERMAL` |
| 617 | `THERMAL_FAN` | Fan thermal control | `THERMAL` |
| 618 | `THERMAL_COOLING` | Cooling devices | `THERMAL` |
| 619 | `THERMAL_PUMP` | Cooling pumps | `THERMAL` |
| 620 | `THERMAL_LIQUID` | Liquid cooling | `THERMAL` |
| 621 | `THERMAL_HEATPIPE` | Heat pipe monitoring | `THERMAL` |
| 622 | `THERMAL_THROTTLING` | Thermal throttling | `THERMAL` |
| 623 | `THERMAL_EMERGENCY` | Thermal emergency controls | `THERMAL` |
| 624 | `THERMAL_CHASSIS` | Chassis thermal management | `THERMAL` |
| 625 | `THERMAL_CPU` | CPU thermal management | `THERMAL` |
| 626 | `THERMAL_GPU` | GPU thermal management | `THERMAL` |
| 627 | `THERMAL_STORAGE` | Storage thermal management | `THERMAL` |
| 628 | `THERMAL_MEMORY` | Memory thermal management | `THERMAL` |
| 629 | `FIRMWARE` | General firmware interfaces | `—` |
| 630 | `FIRMWARE_BIOS` | BIOS | `FIRMWARE` |
| 631 | `FIRMWARE_UEFI` | UEFI | `FIRMWARE` |
| 632 | `FIRMWARE_ACPI` | ACPI | `FIRMWARE` |
| 633 | `FIRMWARE_SMBIOS` | SMBIOS | `FIRMWARE` |
| 634 | `FIRMWARE_DMI` | DMI | `FIRMWARE` |
| 635 | `FIRMWARE_DEVICE_TREE` | Device Tree | `FIRMWARE` |
| 636 | `FIRMWARE_EFI_RUNTIME` | EFI runtime services | `FIRMWARE` |
| 637 | `FIRMWARE_VARIABLES` | Firmware variables | `FIRMWARE` |
| 638 | `FIRMWARE_UPDATE` | Firmware updates | `FIRMWARE` |
| 639 | `FIRMWARE_CAPSULE` | Firmware capsules | `FIRMWARE` |
| 640 | `FIRMWARE_BOOT` | Boot firmware interfaces | `FIRMWARE` |
| 641 | `FIRMWARE_PLATFORM` | Platform firmware | `FIRMWARE` |
| 642 | `FIRMWARE_CHIPSET` | Chipset firmware | `FIRMWARE` |
| 643 | `FIRMWARE_EMBEDDED` | Embedded firmware | `FIRMWARE` |
| 644 | `FIRMWARE_RECOVERY` | Firmware recovery | `FIRMWARE` |
| 645 | `FIRMWARE_CONFIGURATION` | Firmware configuration | `FIRMWARE` |
| 646 | `FIRMWARE_POWER` | Firmware power interfaces | `FIRMWARE` |
| 647 | `FIRMWARE_SECURITY` | Firmware security | `FIRMWARE` |
| 648 | `FIRMWARE_MEASURED` | Measured boot interfaces | `FIRMWARE` |
| 649 | `FIRMWARE_HANDOFF` | Firmware handoff | `FIRMWARE` |
| 650 | `PLATFORM` | General platform devices | `—` |
| 651 | `PLATFORM_BOARD` | Board-specific devices | `PLATFORM` |
| 652 | `PLATFORM_CHIPSET` | Chipsets | `PLATFORM` |
| 653 | `PLATFORM_SOC` | SoC platform | `PLATFORM` |
| 654 | `PLATFORM_EMBEDDED` | Embedded platforms | `PLATFORM` |
| 655 | `PLATFORM_DESKTOP` | Desktop platforms | `PLATFORM` |
| 656 | `PLATFORM_LAPTOP` | Laptop platforms | `PLATFORM` |
| 657 | `PLATFORM_SERVER` | Server platforms | `PLATFORM` |
| 658 | `PLATFORM_WORKSTATION` | Workstations | `PLATFORM` |
| 659 | `PLATFORM_TABLET` | Tablets | `PLATFORM` |
| 660 | `PLATFORM_MOBILE` | Mobile platforms | `PLATFORM` |
| 661 | `PLATFORM_MINIPC` | Mini PCs | `PLATFORM` |
| 662 | `PLATFORM_SINGLE_BOARD` | Single-board computers | `PLATFORM` |
| 663 | `PLATFORM_DEVBOARD` | Development boards | `PLATFORM` |
| 664 | `PLATFORM_RACK` | Rack systems | `PLATFORM` |
| 665 | `PLATFORM_BACKPLANE` | Platform backplanes | `PLATFORM` |
| 666 | `PLATFORM_DOCKING` | Docking stations | `PLATFORM` |
| 667 | `PLATFORM_EXPANSION` | Expansion systems | `PLATFORM` |
| 668 | `PLATFORM_HOTPLUG` | Platform hotplug | `PLATFORM` |
| 669 | `PLATFORM_IDENTIFICATION` | Platform identification | `PLATFORM` |
| 670 | `PLATFORM_CONFIGURATION` | Platform configuration | `PLATFORM` |
| 671 | `PLATFORM_QUIRKS` | Platform quirks | `PLATFORM` |
| 672 | `PLATFORM_RESOURCE` | Platform resources | `PLATFORM` |
| 673 | `SECURITY` | General security hardware | `—` |
| 674 | `SECURITY_TPM` | TPM | `SECURITY` |
| 675 | `SECURITY_TPM12` | TPM 1.2 | `SECURITY` |
| 676 | `SECURITY_TPM20` | TPM 2.0 | `SECURITY` |
| 677 | `SECURITY_TPM_CRB` | TPM CRB | `SECURITY_TPM` |
| 678 | `SECURITY_TPM_FIFO` | TPM FIFO | `SECURITY_TPM` |
| 679 | `SECURITY_TEE` | Trusted execution environments | `SECURITY` |
| 680 | `SECURITY_SE` | Secure elements | `SECURITY` |
| 681 | `SECURITY_HSM` | Hardware security modules | `SECURITY` |
| 682 | `SECURITY_PUF` | Physical unclonable functions | `SECURITY` |
| 683 | `SECURITY_RNG` | Hardware RNG | `SECURITY` |
| 684 | `SECURITY_TRNG` | True random generators | `SECURITY` |
| 685 | `SECURITY_CRYPTO` | Cryptographic hardware | `SECURITY` |
| 686 | `SECURITY_AES` | AES acceleration | `SECURITY` |
| 687 | `SECURITY_SHA` | SHA acceleration | `SECURITY` |
| 688 | `SECURITY_RSA` | RSA acceleration | `SECURITY` |
| 689 | `SECURITY_ECC` | ECC acceleration | `SECURITY` |
| 690 | `SECURITY_PKCS` | PKCS hardware interfaces | `SECURITY` |
| 691 | `SECURITY_KEYSTORE` | Hardware key storage | `SECURITY` |
| 692 | `SECURITY_KEY_MANAGER` | Key management hardware | `SECURITY` |
| 693 | `SECURITY_ENCRYPTION` | Encryption engines | `SECURITY` |
| 694 | `SECURITY_DECRYPTION` | Decryption engines | `SECURITY` |
| 695 | `SECURITY_AUTHENTICATION` | Authentication devices | `SECURITY` |
| 696 | `SECURITY_BIOMETRIC` | Biometric security | `SECURITY` |
| 697 | `SECURITY_FINGERPRINT` | Fingerprint security | `SECURITY` |
| 698 | `SECURITY_SMARTCARD` | Smartcards | `SECURITY` |
| 699 | `SECURITY_FIDO` | FIDO security devices | `SECURITY` |
| 700 | `SECURITY_FIDO2` | FIDO2 | `SECURITY` |
| 701 | `SECURITY_U2F` | U2F | `SECURITY` |
| 702 | `SECURITY_HID` | Security HID devices | `SECURITY` |
| 703 | `SECURITY_ATTESTATION` | Hardware attestation | `SECURITY` |
| 704 | `SECURITY_MEASURED_BOOT` | Measured boot | `SECURITY` |
| 705 | `SECURITY_SECURE_BOOT` | Secure boot hardware | `SECURITY` |
| 706 | `SECURITY_DMA_PROTECTION` | DMA protection | `SECURITY` |
| 707 | `SECURITY_MEMORY_PROTECTION` | Memory protection hardware | `SECURITY` |
| 708 | `SECURITY_IOMMU` | IOMMU | `SECURITY` |
| 709 | `SECURITY_VTD` | Intel VT-d | `SECURITY` |
| 710 | `SECURITY_AMD_VI` | AMD-Vi | `SECURITY` |
| 711 | `SECURITY_SMM` | System Management Mode interfaces | `SECURITY` |
| 712 | `SECURITY_OPAL` | TCG Opal storage security | `SECURITY` |
| 713 | `SECURITY_SELF_ENCRYPTING` | Self-encrypting storage | `SECURITY` |
| 714 | `SECURITY_PRIVACY` | Privacy/security controllers | `SECURITY` |
| 715 | `SECURITY_ANTI_TAMPER` | Anti-tamper hardware | `SECURITY` |
| 716 | `SECURITY_RECOVERY` | Security recovery hardware | `SECURITY` |
| 717 | `CLOCK` | General clocks | `—` |
| 718 | `CLOCK_CONTROLLER` | Clock controllers | `CLOCK` |
| 719 | `CLOCK_REALTIME` | Real-time clocks | `CLOCK` |
| 720 | `CLOCK_RTC` | RTC | `CLOCK` |
| 721 | `CLOCK_PIT` | Programmable interval timer | `CLOCK` |
| 722 | `CLOCK_HPET` | HPET | `CLOCK` |
| 723 | `CLOCK_TSC` | Time-stamp counter | `CLOCK` |
| 724 | `CLOCK_APIC` | APIC timers | `CLOCK` |
| 725 | `CLOCK_PM_TIMER` | ACPI PM timers | `CLOCK` |
| 726 | `CLOCK_COUNTER` | Hardware counters | `CLOCK` |
| 727 | `CLOCK_FREQUENCY` | Frequency control | `CLOCK` |
| 728 | `CLOCK_PLL` | PLL | `CLOCK` |
| 729 | `CLOCK_OSCILLATOR` | Oscillators | `CLOCK` |
| 730 | `CLOCK_SYNCHRONIZATION` | Clock synchronization | `CLOCK` |
| 731 | `CLOCK_PTP` | Precision Time Protocol hardware | `CLOCK` |
| 732 | `CLOCK_TIMESTAMP` | Timestamping devices | `CLOCK` |
| 733 | `CLOCK_VIRTUAL` | Virtual clocks | `CLOCK` |
| 734 | `TIMER` | General timers | `—` |
| 735 | `TIMER_WATCHDOG` | Watchdogs | `TIMER` |
| 736 | `TIMER_HARDWARE` | Hardware timers | `TIMER` |
| 737 | `TIMER_VIRTUAL` | Virtual timers | `TIMER` |
| 738 | `INTERRUPT` | General interrupt infrastructure | `—` |
| 739 | `INTERRUPT_CONTROLLER` | Interrupt controllers | `INTERRUPT` |
| 740 | `INTERRUPT_APIC` | APIC | `INTERRUPT` |
| 741 | `INTERRUPT_XAPIC` | xAPIC | `INTERRUPT` |
| 742 | `INTERRUPT_X2APIC` | x2APIC | `INTERRUPT` |
| 743 | `INTERRUPT_IOAPIC` | IOAPIC | `INTERRUPT` |
| 744 | `INTERRUPT_PIC` | Legacy PIC | `INTERRUPT` |
| 745 | `INTERRUPT_GIC` | ARM GIC | `INTERRUPT` |
| 746 | `INTERRUPT_MSI` | MSI | `INTERRUPT` |
| 747 | `INTERRUPT_MSIX` | MSI-X | `INTERRUPT` |
| 748 | `INTERRUPT_ROUTING` | Interrupt routing | `INTERRUPT` |
| 749 | `INTERRUPT_REMAP` | Interrupt remapping | `INTERRUPT` |
| 750 | `INTERRUPT_VIRTUAL` | Virtual interrupts | `INTERRUPT` |
| 751 | `INTERRUPT_IPI` | Interprocessor interrupts | `INTERRUPT` |
| 752 | `DMA` | General DMA | `—` |
| 753 | `DMA_CONTROLLER` | DMA controllers | `DMA` |
| 754 | `DMA_ISA` | ISA DMA | `DMA` |
| 755 | `DMA_BUSMASTER` | Bus mastering | `DMA` |
| 756 | `DMA_IOMMU` | DMA translation | `DMA` |
| 757 | `DMA_VIRTUAL` | Virtual DMA | `DMA` |
| 758 | `DMA_COHERENCY` | DMA coherency | `DMA` |
| 759 | `DMA_REMAP` | DMA remapping | `DMA` |
| 760 | `DMA_PROTECTION` | DMA protection | `DMA` |
| 761 | `SERIAL` | Serial interfaces | `—` |
| 762 | `SERIAL_UART` | UART | `SERIAL` |
| 763 | `SERIAL_8250` | 8250 UART | `SERIAL` |
| 764 | `SERIAL_16550` | 16550 UART | `SERIAL` |
| 765 | `SERIAL_PL011` | PL011 UART | `SERIAL` |
| 766 | `SERIAL_RS232` | RS-232 | `SERIAL` |
| 767 | `SERIAL_RS422` | RS-422 | `SERIAL` |
| 768 | `SERIAL_RS485` | RS-485 | `SERIAL` |
| 769 | `SERIAL_USB` | USB serial | `SERIAL` |
| 770 | `SERIAL_VIRTUAL` | Virtual serial | `SERIAL` |
| 771 | `SERIAL_MODEM` | Modem serial | `SERIAL` |
| 772 | `SERIAL_CONSOLE` | Console serial | `SERIAL` |
| 773 | `BUS_I2C` | I2C | `BUS` |
| 774 | `BUS_I3C` | I3C | `BUS` |
| 775 | `BUS_SPI` | SPI | `BUS` |
| 776 | `BUS_QSPI` | QSPI | `BUS` |
| 777 | `BUS_OSPI` | Octal SPI | `BUS` |
| 778 | `BUS_SMBUS` | SMBus | `BUS` |
| 779 | `BUS_PMBUS` | PMBus | `BUS` |
| 780 | `BUS_IPMB` | IPMB | `BUS` |
| 781 | `BUS_CAN` | CAN | `BUS` |
| 782 | `BUS_CANFD` | CAN FD | `BUS` |
| 783 | `BUS_LIN` | LIN | `BUS` |
| 784 | `BUS_FLEXRAY` | FlexRay | `BUS` |
| 785 | `BUS_MOST` | MOST | `BUS` |
| 786 | `BUS_1394` | IEEE 1394 | `BUS` |
| 787 | `BUS_FIREWIRE` | FireWire | `BUS` |
| 788 | `BUS_GPIB` | GPIB | `BUS` |
| 789 | `BUS_SC` | Smartcard bus | `BUS` |
| 790 | `BUS_1WIRE` | 1-Wire | `BUS` |
| 791 | `BUS_MDIO` | MDIO | `BUS` |
| 792 | `BUS_MDC` | MDC | `BUS` |
| 793 | `BUS_JTAG` | JTAG | `BUS` |
| 794 | `BUS_SWD` | Serial Wire Debug | `BUS` |
| 795 | `BUS_TRACE` | Trace buses | `BUS` |
| 796 | `BUS_DEBUG` | Debug buses | `BUS` |
| 797 | `BUS_TEST` | Test interfaces | `BUS` |
| 798 | `BUS_GPIO` | GPIO bus interfaces | `BUS` |
| 799 | `BUS_RPMSG` | Remote processor messaging | `BUS` |
| 800 | `BUS_MAILBOX` | Hardware mailbox | `BUS` |
| 801 | `BUS_DOORBELL` | Doorbell interfaces | `BUS` |
| 802 | `BUS_INTERPROCESSOR` | Interprocessor communication | `BUS` |
| 803 | `BUS_CHIP_TO_CHIP` | Chip-to-chip links | `BUS` |
| 804 | `BUS_DIE_TO_DIE` | Die-to-die links | `BUS` |
| 805 | `BUS_PACKAGE` | Package interconnect | `BUS` |
| 806 | `GPIO` | General GPIO | `—` |
| 807 | `GPIO_CONTROLLER` | GPIO controllers | `GPIO` |
| 808 | `GPIO_EXPANDER` | GPIO expanders | `GPIO` |
| 809 | `GPIO_VIRTUAL` | Virtual GPIO | `GPIO` |
| 810 | `PINCTRL` | Pin control | `—` |
| 811 | `PINMUX` | Pin multiplexing | `—` |
| 812 | `PIN_CONFIG` | Pin configuration | `—` |
| 813 | `PAD_CONTROLLER` | Pad controllers | `—` |
| 814 | `BOARD_IO` | Board I/O | `—` |
| 815 | `BOARD_SWITCH` | Board switches | `—` |
| 816 | `BOARD_BUTTON` | Board buttons | `—` |
| 817 | `BOARD_LED` | Board LEDs | `—` |
| 818 | `BOARD_INDICATOR` | Board indicators | `—` |
| 819 | `BOARD_CONNECTOR` | Board connectors | `—` |
| 820 | `BOARD_SIGNAL` | Board signal routing | `—` |
| 821 | `BOARD_RESET` | Board reset control | `—` |
| 822 | `BOARD_POWER` | Board power control | `—` |
| 823 | `BOARD_MISC` | Miscellaneous board devices | `—` |
| 824 | `VIRT` | General virtualization | `—` |
| 825 | `VIRT_HYPERVISOR` | Hypervisors | `VIRT` |
| 826 | `VIRT_KVM` | KVM | `VIRT` |
| 827 | `VIRT_HYPERV` | Hyper-V | `VIRT` |
| 828 | `VIRT_VMWARE` | VMware | `VIRT` |
| 829 | `VIRT_XEN` | Xen | `VIRT` |
| 830 | `VIRT_VBOX` | VirtualBox | `VIRT` |
| 831 | `VIRT_QEMU` | QEMU | `VIRT` |
| 832 | `VIRT_VIRTIO` | VirtIO | `VIRT` |
| 833 | `VIRT_VIRTIO_BLK` | VirtIO block | `VIRT_VIRTIO` |
| 834 | `VIRT_VIRTIO_NET` | VirtIO network | `VIRT_VIRTIO` |
| 835 | `VIRT_VIRTIO_GPU` | VirtIO GPU | `VIRT_VIRTIO` |
| 836 | `VIRT_VIRTIO_INPUT` | VirtIO input | `VIRT_VIRTIO` |
| 837 | `VIRT_VIRTIO_CONSOLE` | VirtIO console | `VIRT_VIRTIO` |
| 838 | `VIRT_VIRTIO_FS` | VirtIO filesystem | `VIRT_VIRTIO` |
| 839 | `VIRT_VIRTIO_SCSI` | VirtIO SCSI | `VIRT_VIRTIO` |
| 840 | `VIRT_VIRTIO_RNG` | VirtIO RNG | `VIRT_VIRTIO` |
| 841 | `VIRT_VIRTIO_BALLOON` | VirtIO balloon | `VIRT_VIRTIO` |
| 842 | `VIRT_VIRTIO_MEM` | VirtIO memory | `VIRT_VIRTIO` |
| 843 | `VIRT_VIRTIO_IOMMU` | VirtIO IOMMU | `VIRT_VIRTIO` |
| 844 | `VIRT_VIRTIO_SOUND` | VirtIO sound | `VIRT_VIRTIO` |
| 845 | `VIRT_VIRTIO_VIDEO` | VirtIO video | `VIRT_VIRTIO` |
| 846 | `VIRT_VIRTIO_PCI` | VirtIO PCI | `VIRT_VIRTIO` |
| 847 | `VIRT_VIRTIO_MMIO` | VirtIO MMIO | `VIRT_VIRTIO` |
| 848 | `VIRT_VIRTIO_TRANSPORT` | VirtIO transports | `VIRT_VIRTIO` |
| 849 | `VIRT_DEVICE` | Virtual devices | `VIRT` |
| 850 | `VIRT_PLATFORM` | Virtual platforms | `VIRT` |
| 851 | `VIRT_CPU` | Virtual CPU | `VIRT` |
| 852 | `VIRT_MEMORY` | Virtual memory | `VIRT` |
| 853 | `VIRT_INTERRUPT` | Virtual interrupts | `VIRT` |
| 854 | `VIRT_CLOCK` | Virtual clocks | `VIRT` |
| 855 | `VIRT_DMA` | Virtual DMA | `VIRT` |
| 856 | `VIRT_IOMMU` | Virtual IOMMU | `VIRT` |
| 857 | `VIRT_PASSTHROUGH` | Device passthrough | `VIRT` |
| 858 | `VIRT_MEDIATION` | Mediated devices | `VIRT` |
| 859 | `VIRT_GPU` | Virtual GPU | `VIRT` |
| 860 | `VIRT_NETWORK` | Virtual network | `VIRT` |
| 861 | `VIRT_STORAGE` | Virtual storage | `VIRT` |
| 862 | `VIRT_INPUT` | Virtual input | `VIRT` |
| 863 | `VIRT_OUTPUT` | Virtual output | `VIRT` |
| 864 | `VIRT_DEBUG` | Virtual debugging | `VIRT` |
| 865 | `VIRT_PARAVIRT` | Paravirtualization | `VIRT` |
| 866 | `VIRT_CONFIDENTIAL` | Confidential computing | `VIRT` |
| 867 | `ROBOTICS` | Robotics interfaces | `—` |
| 868 | `ROBOT_MOTOR` | Robot motor control | `—` |
| 869 | `ROBOT_SERVO` | Robot servos | `—` |
| 870 | `ROBOT_ACTUATOR` | Robot actuators | `—` |
| 871 | `ROBOT_SENSOR` | Robot sensors | `—` |
| 872 | `ROBOT_ARM` | Robot arms | `—` |
| 873 | `ROBOT_GRIPPER` | Grippers | `—` |
| 874 | `ROBOT_MOTION` | Motion control | `—` |
| 875 | `ROBOT_NAVIGATION` | Navigation | `—` |
| 876 | `ROBOT_LOCALIZATION` | Localization hardware | `—` |
| 877 | `ROBOT_LIDAR` | Robot LiDAR | `—` |
| 878 | `ROBOT_RADAR` | Robot radar | `—` |
| 879 | `ROBOT_CAMERA` | Robot cameras | `—` |
| 880 | `ROBOT_IMU` | Robot IMUs | `—` |
| 881 | `ROBOT_FORCE` | Force feedback | `—` |
| 882 | `ROBOT_HAPTIC` | Robot haptics | `—` |
| 883 | `INDUSTRIAL` | Industrial devices | `—` |
| 884 | `INDUSTRIAL_PLC` | PLCs | `INDUSTRIAL` |
| 885 | `INDUSTRIAL_DCS` | Distributed control | `INDUSTRIAL` |
| 886 | `INDUSTRIAL_SCADA` | SCADA hardware | `INDUSTRIAL` |
| 887 | `INDUSTRIAL_FIELD_BUS` | Fieldbus | `INDUSTRIAL` |
| 888 | `INDUSTRIAL_MODBUS` | Modbus | `INDUSTRIAL` |
| 889 | `INDUSTRIAL_PROFINET` | PROFINET | `INDUSTRIAL` |
| 890 | `INDUSTRIAL_ETHERCAT` | EtherCAT | `INDUSTRIAL` |
| 891 | `INDUSTRIAL_CANOPEN` | CANopen | `INDUSTRIAL` |
| 892 | `INDUSTRIAL_PROFIBUS` | PROFIBUS | `INDUSTRIAL` |
| 893 | `INDUSTRIAL_OPC` | OPC interfaces | `INDUSTRIAL` |
| 894 | `INDUSTRIAL_IO` | Industrial I/O | `INDUSTRIAL` |
| 895 | `INDUSTRIAL_CONTROL` | Industrial controllers | `INDUSTRIAL` |
| 896 | `INDUSTRIAL_SAFETY` | Safety controllers | `INDUSTRIAL` |
| 897 | `INDUSTRIAL_MOTION` | Motion control | `INDUSTRIAL` |
| 898 | `INDUSTRIAL_DRIVE` | Drives | `INDUSTRIAL` |
| 899 | `INDUSTRIAL_INVERTER` | Industrial inverters | `INDUSTRIAL` |
| 900 | `INDUSTRIAL_METER` | Industrial meters | `INDUSTRIAL` |
| 901 | `INDUSTRIAL_ANALOG` | Analog instrumentation | `INDUSTRIAL` |
| 902 | `INDUSTRIAL_DIGITAL` | Digital instrumentation | `INDUSTRIAL` |
| 903 | `INDUSTRIAL_COUNTER` | Counters | `INDUSTRIAL` |
| 904 | `INDUSTRIAL_TIMER` | Industrial timers | `INDUSTRIAL` |
| 905 | `INDUSTRIAL_GATEWAY` | Gateways | `INDUSTRIAL` |
| 906 | `INDUSTRIAL_REMOTE_IO` | Remote I/O | `INDUSTRIAL` |
| 907 | `AUTO` | Automotive hardware | `—` |
| 908 | `AUTO_ECU` | ECUs | `AUTO` |
| 909 | `AUTO_CAN` | Automotive CAN | `AUTO` |
| 910 | `AUTO_CANFD` | Automotive CAN FD | `AUTO` |
| 911 | `AUTO_LIN` | Automotive LIN | `AUTO` |
| 912 | `AUTO_FLEXRAY` | FlexRay | `AUTO` |
| 913 | `AUTO_ETHERNET` | Automotive Ethernet | `AUTO` |
| 914 | `AUTO_MOST` | MOST | `AUTO` |
| 915 | `AUTO_DIAGNOSTICS` | Diagnostic interfaces | `AUTO` |
| 916 | `AUTO_OBD` | OBD | `AUTO` |
| 917 | `AUTO_OBD2` | OBD-II | `AUTO` |
| 918 | `AUTO_TELEMATICS` | Telematics | `AUTO` |
| 919 | `AUTO_GPS` | Automotive GNSS | `AUTO` |
| 920 | `AUTO_RADAR` | Automotive radar | `AUTO` |
| 921 | `AUTO_LIDAR` | Automotive LiDAR | `AUTO` |
| 922 | `AUTO_CAMERA` | Automotive cameras | `AUTO` |
| 923 | `AUTO_ULTRASONIC` | Ultrasonic parking sensors | `AUTO` |
| 924 | `AUTO_BMS` | Vehicle battery management | `AUTO` |
| 925 | `AUTO_CHARGING` | EV charging | `AUTO` |
| 926 | `AUTO_POWERTRAIN` | Powertrain interfaces | `AUTO` |
| 927 | `AUTO_BODY` | Body control | `AUTO` |
| 928 | `AUTO_INFOTAINMENT` | Infotainment | `AUTO` |
| 929 | `AUTO_AUDIO` | Automotive audio | `AUTO` |
| 930 | `AUTO_DISPLAY` | Automotive displays | `AUTO` |
| 931 | `AUTO_HMI` | Automotive HMI | `AUTO` |
| 932 | `AUTO_SAFETY` | Safety systems | `AUTO` |
| 933 | `AUTO_ADAS` | ADAS hardware | `AUTO` |
| 934 | `AUTO_V2X` | Vehicle-to-everything | `AUTO` |
| 935 | `AUTO_V2V` | Vehicle-to-vehicle | `AUTO` |
| 936 | `AUTO_V2I` | Vehicle-to-infrastructure | `AUTO` |
| 937 | `AUTO_V2P` | Vehicle-to-pedestrian | `AUTO` |
| 938 | `AUTO_V2N` | Vehicle-to-network | `AUTO` |
| 939 | `AUTO_TIRE` | Tire pressure systems | `AUTO` |
| 940 | `AUTO_TPMS` | TPMS | `AUTO` |
| 941 | `AUTO_GATEWAY` | Automotive gateways | `AUTO` |
| 942 | `AUTO_SECURE` | Automotive security | `AUTO` |
| 943 | `AUTO_KEY` | Automotive key systems | `AUTO` |
| 944 | `AUTO_IMMOBILIZER` | Immobilizers | `AUTO` |
| 945 | `AUTO_SEAT` | Seat controls | `AUTO` |
| 946 | `AUTO_CLIMATE` | Climate controls | `AUTO` |
| 947 | `AUTO_LIGHTING` | Automotive lighting | `AUTO` |
| 948 | `AUTO_MOTOR` | Automotive motor controllers | `AUTO` |
| 949 | `MOBILE` | Mobile hardware | `—` |
| 950 | `MOBILE_MODEM` | Mobile modems | `MOBILE` |
| 951 | `MOBILE_RF` | RF frontends | `MOBILE` |
| 952 | `MOBILE_SIM` | SIM interfaces | `MOBILE` |
| 953 | `MOBILE_ESIM` | eSIM | `MOBILE` |
| 954 | `MOBILE_UICC` | UICC | `MOBILE` |
| 955 | `MOBILE_DISPLAY` | Mobile displays | `MOBILE` |
| 956 | `MOBILE_TOUCH` | Mobile touch | `MOBILE` |
| 957 | `MOBILE_CAMERA` | Mobile cameras | `MOBILE` |
| 958 | `MOBILE_AUDIO` | Mobile audio | `MOBILE` |
| 959 | `MOBILE_SENSOR` | Mobile sensors | `MOBILE` |
| 960 | `MOBILE_POWER` | Mobile power | `MOBILE` |
| 961 | `MOBILE_CHARGING` | Mobile charging | `MOBILE` |
| 962 | `MOBILE_THERMAL` | Mobile thermal | `MOBILE` |
| 963 | `MOBILE_VIBRATOR` | Vibrator controllers | `MOBILE` |
| 964 | `MOBILE_BUTTON` | Mobile buttons | `MOBILE` |
| 965 | `MOBILE_FINGERPRINT` | Fingerprint hardware | `MOBILE` |
| 966 | `MOBILE_FACE` | Face authentication hardware | `MOBILE` |
| 967 | `MOBILE_NFC` | Mobile NFC | `MOBILE` |
| 968 | `MOBILE_UWB` | Mobile UWB | `MOBILE` |
| 969 | `MOBILE_WIRELESS` | Mobile wireless | `MOBILE` |
| 970 | `MOBILE_ANTENNA` | Antenna control | `MOBILE` |
| 971 | `MOBILE_RF_SWITCH` | RF switches | `MOBILE_RF` |
| 972 | `MOBILE_COEXISTENCE` | Wireless coexistence | `MOBILE` |
| 973 | `WEARABLE` | Wearable hardware | `—` |
| 974 | `WEARABLE_WATCH` | Smartwatch | `WEARABLE` |
| 975 | `WEARABLE_HEALTH` | Health sensors | `WEARABLE` |
| 976 | `WEARABLE_DISPLAY` | Wearable displays | `WEARABLE` |
| 977 | `WEARABLE_AUDIO` | Wearable audio | `WEARABLE` |
| 978 | `WEARABLE_HAPTIC` | Wearable haptics | `WEARABLE` |
| 979 | `WEARABLE_BATTERY` | Wearable power | `WEARABLE` |
| 980 | `WEARABLE_BIO` | Wearable biometric devices | `WEARABLE` |
| 981 | `EMBEDDED` | Embedded hardware | `—` |
| 982 | `EMBEDDED_CONTROLLER` | Embedded controllers | `EMBEDDED` |
| 983 | `EMBEDDED_DISPLAY` | Embedded displays | `EMBEDDED` |
| 984 | `EMBEDDED_SENSOR` | Embedded sensors | `EMBEDDED` |
| 985 | `EMBEDDED_STORAGE` | Embedded storage | `EMBEDDED` |
| 986 | `EMBEDDED_NETWORK` | Embedded networking | `EMBEDDED` |
| 987 | `EMBEDDED_POWER` | Embedded power | `EMBEDDED` |
| 988 | `EMBEDDED_FIRMWARE` | Embedded firmware interfaces | `EMBEDDED` |
| 989 | `EMBEDDED_DEBUG` | Embedded debug | `EMBEDDED` |
| 990 | `EMBEDDED_BOOT` | Embedded boot hardware | `EMBEDDED` |
| 991 | `PRINTER` | Printer devices | `—` |
| 992 | `PRINTER_USB` | USB printers | `PRINTER` |
| 993 | `PRINTER_NETWORK` | Network printers | `PRINTER` |
| 994 | `PRINTER_SERIAL` | Serial printers | `PRINTER` |
| 995 | `PRINTER_PARALLEL` | Parallel printers | `PRINTER` |
| 996 | `PRINTER_RAW` | Raw printer interfaces | `PRINTER` |
| 997 | `PRINTER_PCL` | PCL devices | `PRINTER` |
| 998 | `PRINTER_POSTSCRIPT` | PostScript devices | `PRINTER` |
| 999 | `PRINTER_LABEL` | Label printers | `PRINTER` |
| 1000 | `PRINTER_THERMAL` | Thermal printers | `PRINTER` |
| 1001 | `PRINTER_3D` | 3D printers | `PRINTER` |
| 1002 | `SCANNER` | Scanner devices | `—` |
| 1003 | `SCANNER_USB` | USB scanners | `SCANNER` |
| 1004 | `SCANNER_NETWORK` | Network scanners | `SCANNER` |
| 1005 | `SCANNER_DOCUMENT` | Document scanners | `SCANNER` |
| 1006 | `SCANNER_FLATBED` | Flatbed scanners | `SCANNER` |
| 1007 | `SCANNER_BARCODE` | Barcode scanners | `SCANNER` |
| 1008 | `SCANNER_QR` | QR scanners | `SCANNER` |
| 1009 | `SCANNER_OCR` | OCR hardware | `SCANNER` |
| 1010 | `SMARTCARD` | Smartcard devices | `—` |
| 1011 | `SMARTCARD_READER` | Smartcard readers | `SMARTCARD` |
| 1012 | `SMARTCARD_NFC` | NFC smartcards | `SMARTCARD` |
| 1013 | `SMARTCARD_CONTACT` | Contact smartcards | `SMARTCARD` |
| 1014 | `SMARTCARD_CONTACTLESS` | Contactless smartcards | `SMARTCARD` |
| 1015 | `OFFICE_PERIPHERAL` | Office peripherals | `—` |
| 1016 | `OFFICE_DOCK` | Office docks | `—` |
| 1017 | `OFFICE_KVM` | Office KVM | `—` |
| 1018 | `OFFICE_PRESENTATION` | Presentation devices | `—` |
| 1019 | `OFFICE_CONF` | Conference devices | `—` |
| 1020 | `REMOVABLE` | Removable media | `—` |
| 1021 | `REMOVABLE_FLASH` | Flash media | `REMOVABLE` |
| 1022 | `REMOVABLE_USB` | USB removable media | `REMOVABLE` |
| 1023 | `REMOVABLE_SD` | SD media | `REMOVABLE` |
| 1024 | `REMOVABLE_MMC` | MMC media | `REMOVABLE` |
| 1025 | `REMOVABLE_CF` | CompactFlash | `REMOVABLE` |
| 1026 | `REMOVABLE_MS` | Memory Stick | `REMOVABLE` |
| 1027 | `REMOVABLE_XD` | xD media | `REMOVABLE` |
| 1028 | `REMOVABLE_OPTICAL` | Removable optical media | `REMOVABLE` |
| 1029 | `REMOVABLE_TAPE` | Removable tape | `REMOVABLE` |
| 1030 | `REMOVABLE_HOTPLUG` | Hotplug media | `REMOVABLE` |
| 1031 | `REMOVABLE_ENCLOSURE` | Removable enclosures | `REMOVABLE` |
| 1032 | `REMOVABLE_CARD_READER` | Card readers | `REMOVABLE` |
| 1033 | `REMOVABLE_SECURITY` | Removable media security | `REMOVABLE` |
| 1034 | `COMMUNICATIONS` | Communications hardware | `—` |
| 1035 | `COMM_MODEM` | Modems | `—` |
| 1036 | `COMM_DSL` | DSL | `—` |
| 1037 | `COMM_CABLE` | Cable modems | `—` |
| 1038 | `COMM_SATELLITE` | Satellite communications | `—` |
| 1039 | `COMM_RADIO` | Radio interfaces | `—` |
| 1040 | `COMM_RF` | RF devices | `—` |
| 1041 | `COMM_TRANSCEIVER` | Transceivers | `—` |
| 1042 | `COMM_OPTICAL` | Optical communications | `—` |
| 1043 | `COMM_FIBER` | Fiber interfaces | `—` |
| 1044 | `COMM_SFP` | SFP | `—` |
| 1045 | `COMM_QSFP` | QSFP | `—` |
| 1046 | `COMM_SWITCH` | Switch ASICs | `—` |
| 1047 | `COMM_ROUTER` | Router ASICs | `—` |
| 1048 | `COMM_PACKET` | Packet processing | `—` |
| 1049 | `COMM_ACCELERATOR` | Communications accelerators | `—` |
| 1050 | `COMM_BASEBAND` | Baseband | `—` |
| 1051 | `COMM_RF_FRONTEND` | RF frontend | `COMM_RF` |
| 1052 | `COMM_ANTENNA` | Antenna systems | `—` |
| 1053 | `COMM_SIGNAL` | Signal processing | `—` |
| 1054 | `COMM_SDR` | Software-defined radio | `—` |
| 1055 | `COMM_DAB` | Digital radio | `—` |
| 1056 | `COMM_FM` | FM radio | `—` |
| 1057 | `COMM_AM` | AM radio | `—` |
| 1058 | `COMM_TV` | TV tuners | `—` |
| 1059 | `COMM_DVB` | DVB | `—` |
| 1060 | `COMM_ATSC` | ATSC | `—` |
| 1061 | `COMM_ISDB` | ISDB | `—` |
| 1062 | `COMM_DEMODULATOR` | Demodulators | `—` |
| 1063 | `COMM_TUNER` | Tuners | `—` |
| 1064 | `COMM_BROADCAST` | Broadcast interfaces | `—` |
| 1065 | `DEBUG` | Debug devices | `—` |
| 1066 | `DEBUG_JTAG` | JTAG | `DEBUG` |
| 1067 | `DEBUG_SWD` | SWD | `DEBUG` |
| 1068 | `DEBUG_TRACE` | Trace interfaces | `DEBUG` |
| 1069 | `DEBUG_ETM` | Embedded Trace Macrocell | `DEBUG` |
| 1070 | `DEBUG_ETE` | Embedded Trace Extension | `DEBUG` |
| 1071 | `DEBUG_ITM` | Instrumentation Trace Macrocell | `DEBUG` |
| 1072 | `DEBUG_DWT` | Data Watchpoint and Trace | `DEBUG` |
| 1073 | `DEBUG_PROBE` | Debug probes | `DEBUG` |
| 1074 | `DEBUG_UART` | Debug UART | `DEBUG` |
| 1075 | `DEBUG_USB` | USB debugging | `DEBUG` |
| 1076 | `DEBUG_PCIE` | PCIe debugging | `DEBUG` |
| 1077 | `DEBUG_POST` | POST interfaces | `DEBUG` |
| 1078 | `DEBUG_LED` | Debug indicators | `DEBUG` |
| 1079 | `DEBUG_DISPLAY` | Debug displays | `DEBUG` |
| 1080 | `DEBUG_CONSOLE` | Debug consoles | `DEBUG` |
| 1081 | `DEBUG_PROFILER` | Profiling hardware | `DEBUG` |
| 1082 | `DEBUG_COUNTER` | Performance counters | `DEBUG` |
| 1083 | `DEBUG_ANALYZER` | Hardware analyzers | `DEBUG` |
| 1084 | `DEBUG_LOGGER` | Hardware loggers | `DEBUG` |
| 1085 | `DEBUG_TEST` | Hardware test interfaces | `DEBUG` |
| 1086 | `DEBUG_BOUNDARY_SCAN` | Boundary scan | `DEBUG` |
| 1087 | `DEBUG_BIST` | Built-in self-test | `DEBUG` |
| 1088 | `DEBUG_DIAGNOSTICS` | Diagnostic hardware | `DEBUG` |
| 1089 | `DEBUG_FAULT` | Fault-injection test interfaces | `DEBUG` |
| 1090 | `DEBUG_VIRTUAL` | Virtual debugging | `DEBUG` |
| 1091 | `LEGACY` | Legacy hardware | `—` |
| 1092 | `LEGACY_ISA` | ISA | `LEGACY` |
| 1093 | `LEGACY_EISA` | EISA | `LEGACY` |
| 1094 | `LEGACY_MCA` | MCA | `LEGACY` |
| 1095 | `LEGACY_VLB` | VLB | `LEGACY` |
| 1096 | `LEGACY_PCMCIA` | PCMCIA | `LEGACY` |
| 1097 | `LEGACY_PS2` | PS/2 | `LEGACY` |
| 1098 | `LEGACY_LPT` | Parallel port | `LEGACY` |
| 1099 | `LEGACY_GAMEPORT` | Gameport | `LEGACY` |
| 1100 | `LEGACY_FDC` | Floppy controller | `LEGACY` |
| 1101 | `LEGACY_PIC` | Legacy PIC | `LEGACY` |
| 1102 | `LEGACY_PIT` | Legacy PIT | `LEGACY` |
| 1103 | `LEGACY_VGA` | VGA | `LEGACY` |
| 1104 | `LEGACY_BIOS` | Legacy BIOS interfaces | `LEGACY` |
| 1105 | `LEGACY_SERIAL` | Legacy serial | `LEGACY` |
| 1106 | `LEGACY_PARALLEL` | Legacy parallel | `LEGACY` |
| 1107 | `LEGACY_AUDIO` | Legacy audio | `LEGACY` |
| 1108 | `LEGACY_STORAGE` | Legacy storage | `LEGACY` |
| 1109 | `LEGACY_NETWORK` | Legacy networking | `LEGACY` |
| 1110 | `MISC` | Miscellaneous hardware | `—` |
| 1111 | `MISC_VENDOR` | Vendor-specific devices | `MISC` |
| 1112 | `MISC_UNKNOWN` | Unknown but identified devices | `MISC` |
| 1113 | `MISC_BRIDGE` | Miscellaneous bridges | `MISC` |
| 1114 | `MISC_ADAPTER` | Miscellaneous adapters | `MISC` |
| 1115 | `MISC_CONVERTER` | Miscellaneous converters | `MISC` |
| 1116 | `MISC_MUX` | Miscellaneous multiplexers | `MISC` |
| 1117 | `MISC_EXPANDER` | Miscellaneous expanders | `MISC` |
| 1118 | `MISC_CONTROLLER` | Miscellaneous controllers | `MISC` |
| 1119 | `MISC_COPROCESSOR` | Coprocessors | `MISC` |
| 1120 | `MISC_ACCELERATOR` | Miscellaneous accelerators | `MISC` |
| 1121 | `MISC_VIRTUAL` | Miscellaneous virtual devices | `MISC` |
| 1122 | `MISC_PLATFORM` | Miscellaneous platform devices | `MISC` |
| 1123 | `MISC_EXPERIMENTAL` | Experimental device classes | `MISC` |
