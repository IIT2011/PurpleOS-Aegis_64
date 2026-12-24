# APDRVB Driver Category Registry

Registry version 1. 1122 standard categories.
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
| 5 | `CPU_RISCV` | RISC-V processors | `CPU` |
| 6 | `CPU_POWER_ARCH` | POWER processors | `CPU` |
| 7 | `CPU_MIPS` | MIPS processors | `CPU` |
| 8 | `CPU_VENDOR_INTEL` | Intel CPU-specific functionality | `CPU` |
| 9 | `CPU_VENDOR_AMD` | AMD CPU-specific functionality | `CPU` |
| 10 | `CPU_VENDOR_ARM` | Arm vendor/platform extensions | `CPU` |
| 11 | `CPU_VENDOR_QUALCOMM` | Qualcomm processor platforms | `CPU` |
| 12 | `CPU_VENDOR_APPLE` | Apple processor platforms | `CPU` |
| 13 | `CPU_VENDOR_SAMSUNG` | Samsung processor platforms | `CPU` |
| 14 | `CPU_VENDOR_MEDIATEK` | MediaTek processor platforms | `CPU` |
| 15 | `CPU_VENDOR_NVIDIA` | NVIDIA CPU platforms | `CPU` |
| 16 | `CPU_VENDOR_BROADCOM` | Broadcom processor platforms | `CPU` |
| 17 | `CPU_VENDOR_IBM` | IBM processor platforms | `CPU` |
| 18 | `CPU_VENDOR_HUAWEI` | Huawei processor platforms | `CPU` |
| 19 | `CPU_VENDOR_LOONGSON` | Loongson processors | `CPU` |
| 20 | `CPU_VENDOR_SIFIVE` | SiFive processors | `CPU` |
| 21 | `CPU_VENDOR_TENSTORRENT` | Tenstorrent processors | `CPU` |
| 22 | `CPU_MICROCODE` | Processor microcode support | `CPU` |
| 23 | `CPU_FEATURES` | CPU feature discovery | `CPU` |
| 24 | `CPU_TOPOLOGY` | Processor topology | `CPU` |
| 25 | `CPU_CACHE` | CPU cache management | `CPU` |
| 26 | `CPU_FREQ` | Frequency and performance control | `CPU` |
| 27 | `CPU_IDLE` | Processor idle states | `CPU` |
| 28 | `CPU_POWER_MGMT` | CPU power management | `CPU` |
| 29 | `CPU_THERMAL` | Processor thermal controls | `CPU` |
| 30 | `CPU_RAS` | Reliability, availability, serviceability | `CPU` |
| 31 | `CPU_MCE` | Machine-check handling | `CPU` |
| 32 | `CPU_APIC` | APIC-specific functionality | `CPU` |
| 33 | `CPU_SMP` | Multiprocessor coordination | `CPU` |
| 34 | `CPU_HYPERVISOR` | CPU virtualization support | `CPU` |
| 35 | `CPU_ACCELERATOR` | General compute acceleration | `CPU` |
| 36 | `NPU` | Neural processing units | `—` |
| 37 | `DSP` | Digital signal processors | `—` |
| 38 | `TPU` | Tensor processing accelerators | `—` |
| 39 | `FPGA` | FPGA compute support | `—` |
| 40 | `ASIC_ACCELERATOR` | Specialized ASIC accelerators | `—` |
| 41 | `CRYPTO_ACCELERATOR` | Cryptographic acceleration | `—` |
| 42 | `COMPRESSION_ACCELERATOR` | Hardware compression | `—` |
| 43 | `VIDEO_ACCELERATOR` | Video processing accelerators | `—` |
| 44 | `GPU` | General graphics processors | `—` |
| 45 | `GPU_INTEL` | Intel graphics | `GPU` |
| 46 | `GPU_AMD` | AMD graphics | `GPU` |
| 47 | `GPU_NVIDIA` | NVIDIA graphics | `GPU` |
| 48 | `GPU_ARM` | Arm graphics | `GPU` |
| 49 | `GPU_QUALCOMM` | Qualcomm graphics | `GPU` |
| 50 | `GPU_MEDIATEK` | MediaTek graphics | `GPU` |
| 51 | `GPU_IMAGINATION` | Imagination graphics | `GPU` |
| 52 | `GPU_BROADCOM` | Broadcom graphics | `GPU` |
| 53 | `GPU_VIRTIO` | VirtIO graphics | `GPU` |
| 54 | `GPU_VIRTUAL` | Virtual graphics | `GPU` |
| 55 | `GPU_COMPUTE` | GPU compute | `GPU` |
| 56 | `GPU_RENDER` | Rendering | `GPU` |
| 57 | `GPU_MEMORY` | Graphics memory management | `GPU` |
| 58 | `GPU_FIRMWARE` | GPU firmware interfaces | `GPU` |
| 59 | `GPU_DISPLAY_ENGINE` | GPU display engines | `GPU` |
| 60 | `GPU_POWER` | GPU power management | `GPU` |
| 61 | `GPU_THERMAL` | GPU thermal management | `GPU` |
| 62 | `GPU_PROFILING` | GPU performance interfaces | `GPU` |
| 63 | `DISPLAY` | Display controllers | `—` |
| 64 | `DISPLAY_ENGINE` | Display engines | `DISPLAY` |
| 65 | `DISPLAY_OUTPUT` | Display output control | `DISPLAY` |
| 66 | `DISPLAY_EDID` | Display identification | `DISPLAY` |
| 67 | `DISPLAY_DP` | DisplayPort | `DISPLAY` |
| 68 | `DISPLAY_HDMI` | HDMI | `DISPLAY` |
| 69 | `DISPLAY_DVI` | DVI | `DISPLAY` |
| 70 | `DISPLAY_VGA` | VGA | `DISPLAY` |
| 71 | `DISPLAY_LVDS` | LVDS | `DISPLAY` |
| 72 | `DISPLAY_EDP` | Embedded DisplayPort | `DISPLAY` |
| 73 | `DISPLAY_MIPI_DSI` | MIPI DSI | `DISPLAY` |
| 74 | `DISPLAY_USB_C` | USB-C display integration | `DISPLAY` |
| 75 | `DISPLAY_TV` | Television output | `DISPLAY` |
| 76 | `DISPLAY_HDR` | HDR capability handling | `DISPLAY` |
| 77 | `DISPLAY_COLOR` | Color management hardware | `DISPLAY` |
| 78 | `DISPLAY_BACKLIGHT` | Backlight control | `DISPLAY` |
| 79 | `DISPLAY_PANEL` | Internal panels | `DISPLAY` |
| 80 | `DISPLAY_BRIDGE` | Display bridges | `DISPLAY` |
| 81 | `DISPLAY_CONVERTER` | Display converters | `DISPLAY` |
| 82 | `DISPLAY_SWITCH` | Display switching | `DISPLAY` |
| 83 | `DISPLAY_MUX` | Display multiplexers | `DISPLAY` |
| 84 | `DISPLAY_CAPTURE` | Display capture hardware | `DISPLAY` |
| 85 | `DISPLAY_VIRTUAL` | Virtual display devices | `DISPLAY` |
| 86 | `DISPLAY_WALL` | Multi-display wall controllers | `DISPLAY` |
| 87 | `DISPLAY_KVM` | KVM display integration | `DISPLAY` |
| 88 | `FRAMEBUFFER` | Framebuffer devices | `—` |
| 89 | `VR` | Virtual reality display devices | `—` |
| 90 | `AR` | Augmented reality display devices | `—` |
| 91 | `HOLOGRAPHIC_DISPLAY` | Holographic display systems | `—` |
| 92 | `RAM` | General memory subsystem | `—` |
| 93 | `RAM_CONTROLLER` | Memory controllers | `RAM` |
| 94 | `RAM_DDR` | DDR memory | `RAM` |
| 95 | `RAM_DDR2` | DDR2 | `RAM` |
| 96 | `RAM_DDR3` | DDR3 | `RAM` |
| 97 | `RAM_DDR4` | DDR4 | `RAM` |
| 98 | `RAM_DDR5` | DDR5 | `RAM` |
| 99 | `RAM_LPDDR` | Low-power DDR | `RAM` |
| 100 | `RAM_HBM` | High-bandwidth memory | `RAM` |
| 101 | `RAM_GDDR` | Graphics memory | `RAM` |
| 102 | `RAM_SDRAM` | SDRAM | `RAM` |
| 103 | `RAM_SRAM` | SRAM | `RAM` |
| 104 | `RAM_NVRAM` | Nonvolatile RAM | `RAM` |
| 105 | `RAM_PERSISTENT` | Persistent memory | `RAM` |
| 106 | `RAM_ECC` | ECC memory | `RAM` |
| 107 | `RAM_RAS` | Memory reliability | `RAM` |
| 108 | `RAM_TOPOLOGY` | Memory topology | `RAM` |
| 109 | `RAM_NUMA` | NUMA memory | `RAM` |
| 110 | `RAM_HOTPLUG` | Memory hotplug | `RAM` |
| 111 | `RAM_CXL` | CXL memory | `RAM` |
| 112 | `RAM_FABRIC` | Memory fabric | `RAM` |
| 113 | `RAM_INTERLEAVE` | Memory interleaving | `RAM` |
| 114 | `RAM_SCRUB` | Memory scrubbing | `RAM` |
| 115 | `RAM_POISON` | Memory error/poison handling | `RAM` |
| 116 | `RAM_TRAINING` | Memory training interfaces | `RAM` |
| 117 | `RAM_POWER` | Memory power management | `RAM` |
| 118 | `RAM_THERMAL` | Memory thermal monitoring | `RAM` |
| 119 | `RAM_SECURITY` | Memory security interfaces | `RAM` |
| 120 | `RAM_ENCRYPTION` | Memory encryption | `RAM` |
| 121 | `RAM_COMPRESSION` | Memory compression accelerators | `RAM` |
| 122 | `RAM_CACHE` | Memory cache controllers | `RAM` |
| 123 | `RAM_BUFFER` | Memory buffer devices | `RAM` |
| 124 | `RAM_REGISTERED` | Registered memory interfaces | `RAM` |
| 125 | `RAM_UNBUFFERED` | Unbuffered memory interfaces | `RAM` |
| 126 | `RAM_DIMM` | DIMM-specific interfaces | `RAM` |
| 127 | `RAM_SPD` | Memory SPD interfaces | `RAM` |
| 128 | `STORAGE` | General storage | `—` |
| 129 | `STORAGE_CONTROLLER` | Storage controllers | `STORAGE` |
| 130 | `STORAGE_SATA` | SATA | `STORAGE` |
| 131 | `STORAGE_PATA` | Parallel ATA | `STORAGE` |
| 132 | `STORAGE_AHCI` | AHCI | `STORAGE` |
| 133 | `STORAGE_NVME` | NVMe | `STORAGE` |
| 134 | `STORAGE_SCSI` | SCSI | `STORAGE` |
| 135 | `STORAGE_SAS` | Serial Attached SCSI | `STORAGE` |
| 136 | `STORAGE_ATA` | ATA | `STORAGE` |
| 137 | `STORAGE_IDE` | IDE | `STORAGE` |
| 138 | `STORAGE_USB` | USB storage | `STORAGE` |
| 139 | `STORAGE_UASP` | USB Attached SCSI | `STORAGE` |
| 140 | `STORAGE_SD` | SD storage | `STORAGE` |
| 141 | `STORAGE_MMC` | MMC | `STORAGE` |
| 142 | `STORAGE_EMMC` | eMMC | `STORAGE` |
| 143 | `STORAGE_UFS` | Universal Flash Storage | `STORAGE` |
| 144 | `STORAGE_CF` | CompactFlash | `STORAGE` |
| 145 | `STORAGE_XD` | xD storage | `STORAGE` |
| 146 | `STORAGE_FLOPPY` | Floppy controllers | `STORAGE` |
| 147 | `STORAGE_OPTICAL` | Optical drives | `STORAGE` |
| 148 | `STORAGE_CDROM` | CD-ROM | `STORAGE` |
| 149 | `STORAGE_DVD` | DVD | `STORAGE` |
| 150 | `STORAGE_BLURAY` | Blu-ray | `STORAGE` |
| 151 | `STORAGE_TAPE` | Tape storage | `STORAGE` |
| 152 | `STORAGE_RAID` | RAID controllers | `STORAGE` |
| 153 | `STORAGE_HBA` | Host bus adapters | `STORAGE` |
| 154 | `STORAGE_FC` | Fibre Channel | `STORAGE` |
| 155 | `STORAGE_FCOE` | Fibre Channel over Ethernet | `STORAGE` |
| 156 | `STORAGE_NVME_FABRICS` | NVMe fabrics | `STORAGE_NVME` |
| 157 | `STORAGE_CXL` | CXL storage | `STORAGE` |
| 158 | `STORAGE_PMEM` | Persistent memory storage | `STORAGE` |
| 159 | `STORAGE_ZONED` | Zoned storage | `STORAGE` |
| 160 | `STORAGE_SMART` | SMART interfaces | `STORAGE` |
| 161 | `STORAGE_ENCLOSURE` | Storage enclosures | `STORAGE` |
| 162 | `STORAGE_BACKPLANE` | Storage backplanes | `STORAGE` |
| 163 | `STORAGE_EXPANDER` | Storage expanders | `STORAGE` |
| 164 | `STORAGE_MULTIPATH` | Multipath interfaces | `STORAGE` |
| 165 | `STORAGE_VIRTUAL` | Virtual storage | `STORAGE` |
| 166 | `STORAGE_VIRTIO` | VirtIO storage | `STORAGE` |
| 167 | `STORAGE_VMD` | Intel VMD | `STORAGE` |
| 168 | `STORAGE_BIOS` | BIOS storage interfaces | `STORAGE` |
| 169 | `STORAGE_UEFI` | UEFI storage interfaces | `STORAGE` |
| 170 | `STORAGE_FIRMWARE` | Storage firmware management | `STORAGE` |
| 171 | `STORAGE_POWER` | Storage power management | `STORAGE` |
| 172 | `STORAGE_HOTPLUG` | Storage hotplug | `STORAGE` |
| 173 | `STORAGE_SECURITY` | Storage security interfaces | `STORAGE` |
| 174 | `FS` | General filesystem drivers | `—` |
| 175 | `FS_BLOCK` | Block-backed filesystems | `FS` |
| 176 | `FS_RAM` | RAM filesystems | `FS` |
| 177 | `FS_NETWORK` | Network filesystems | `FS` |
| 178 | `FS_OPTICAL` | Optical filesystems | `FS` |
| 179 | `FS_FAT` | FAT | `FS` |
| 180 | `FS_EXFAT` | exFAT | `FS` |
| 181 | `FS_NTFS` | NTFS | `FS` |
| 182 | `FS_EXT2` | ext2 | `FS` |
| 183 | `FS_EXT3` | ext3 | `FS` |
| 184 | `FS_EXT4` | ext4 | `FS` |
| 185 | `FS_XFS` | XFS | `FS` |
| 186 | `FS_BTRFS` | Btrfs | `FS` |
| 187 | `FS_ZFS` | ZFS | `FS` |
| 188 | `FS_UDF` | UDF | `FS` |
| 189 | `FS_ISO9660` | ISO 9660 | `FS` |
| 190 | `FS_CDFS` | CD filesystems | `FS` |
| 191 | `FS_APFS` | APFS | `FS` |
| 192 | `FS_HFS` | HFS | `FS` |
| 193 | `FS_HFSPLUS` | HFS+ | `FS` |
| 194 | `FS_F2FS` | F2FS | `FS` |
| 195 | `FS_JFS` | JFS | `FS` |
| 196 | `FS_REISERFS` | ReiserFS | `FS` |
| 197 | `FS_MINIX` | Minix filesystem | `FS` |
| 198 | `FS_UFS` | UFS | `FS` |
| 199 | `FS_CRAMFS` | CramFS | `FS` |
| 200 | `FS_SQUASHFS` | SquashFS | `FS` |
| 201 | `FS_EROFS` | EROFS | `FS` |
| 202 | `FS_ROMFS` | ROMFS | `FS` |
| 203 | `FS_PSTORE` | Persistent store | `FS` |
| 204 | `FS_OVERLAY` | Overlay filesystem | `FS` |
| 205 | `FS_UNION` | Union filesystem | `FS` |
| 206 | `FS_SNAPSHOT` | Snapshot filesystem integration | `FS` |
| 207 | `FS_ENCRYPTED` | Encrypted filesystem integration | `FS` |
| 208 | `FS_COMPRESSED` | Compressed filesystem integration | `FS` |
| 209 | `FS_FUSE` | Userspace filesystem interfaces | `FS` |
| 210 | `FS_9P` | Plan 9 filesystem | `FS` |
| 211 | `FS_NFS` | NFS | `FS` |
| 212 | `FS_SMB` | SMB/CIFS | `FS` |
| 213 | `FS_CIFS` | CIFS | `FS` |
| 214 | `FS_AFS` | AFS | `FS` |
| 215 | `FS_WEBDAV` | WebDAV | `FS` |
| 216 | `FS_OBJECT` | Object storage interfaces | `FS` |
| 217 | `FS_DISTRIBUTED` | Distributed filesystem interfaces | `FS` |
| 218 | `FS_VIRTUAL` | Virtual filesystem drivers | `FS` |
| 219 | `FS_PSEUDO` | Pseudo-filesystems | `FS` |
| 220 | `FS_PROC` | Process filesystem | `FS` |
| 221 | `FS_SYS` | System filesystem | `FS` |
| 222 | `FS_DEV` | Device filesystem | `FS` |
| 223 | `FS_TMP` | Temporary filesystem | `FS` |
| 224 | `PORTS` | Ports, connectors and high-speed serial buses | `—` |
| 225 | `PORTS_USB` | USB ports | `PORTS` |
| 226 | `PORTS_USB_C` | USB-C ports | `PORTS_USB` |
| 227 | `PORTS_USB4` | USB4 ports | `PORTS` |
| 228 | `PORTS_THUNDERBOLT` | Thunderbolt ports | `PORTS` |
| 229 | `PORTS_THUNDERBOLT_1` | Thunderbolt 1 | `PORTS_THUNDERBOLT` |
| 230 | `PORTS_THUNDERBOLT_2` | Thunderbolt 2 | `PORTS_THUNDERBOLT` |
| 231 | `PORTS_THUNDERBOLT_3` | Thunderbolt 3 | `PORTS_THUNDERBOLT` |
| 232 | `PORTS_THUNDERBOLT_4` | Thunderbolt 4 | `PORTS_THUNDERBOLT` |
| 233 | `PORTS_THUNDERBOLT_5` | Thunderbolt 5 | `PORTS_THUNDERBOLT` |
| 234 | `NETWORK` | General networking | `—` |
| 235 | `NETWORK_CONTROLLER` | Network controllers | `NETWORK` |
| 236 | `NETWORK_ETHERNET` | Ethernet | `NETWORK` |
| 237 | `NETWORK_WIFI` | Wi-Fi | `NETWORK` |
| 238 | `NETWORK_WLAN` | Wireless LAN | `NETWORK` |
| 239 | `NETWORK_BLUETOOTH` | Bluetooth networking | `NETWORK` |
| 240 | `NETWORK_CELLULAR` | Cellular networking | `NETWORK` |
| 241 | `NETWORK_MODEM` | Modems | `NETWORK` |
| 242 | `NETWORK_5G` | 5G | `NETWORK` |
| 243 | `NETWORK_4G` | 4G/LTE | `NETWORK` |
| 244 | `NETWORK_3G` | 3G | `NETWORK` |
| 245 | `NETWORK_2G` | 2G | `NETWORK` |
| 246 | `NETWORK_NR` | 5G NR | `NETWORK` |
| 247 | `NETWORK_LTE` | LTE | `NETWORK` |
| 248 | `NETWORK_GSM` | GSM | `NETWORK` |
| 249 | `NETWORK_CDMA` | CDMA | `NETWORK` |
| 250 | `NETWORK_WIMAX` | WiMAX | `NETWORK` |
| 251 | `NETWORK_ZIGBEE` | Zigbee networking | `NETWORK` |
| 252 | `NETWORK_THREAD` | Thread | `NETWORK` |
| 253 | `NETWORK_MATTER` | Matter networking | `NETWORK` |
| 254 | `NETWORK_ZWAVE` | Z-Wave | `NETWORK` |
| 255 | `NETWORK_LORA` | LoRa | `NETWORK` |
| 256 | `NETWORK_LORAWAN` | LoRaWAN | `NETWORK` |
| 257 | `NETWORK_NFC` | NFC networking | `NETWORK` |
| 258 | `NETWORK_UWB` | UWB networking | `NETWORK` |
| 259 | `NETWORK_IR` | Infrared networking | `NETWORK` |
| 260 | `NETWORK_FIBER` | Fiber network interfaces | `NETWORK` |
| 261 | `NETWORK_OPTICAL` | Optical networking | `NETWORK` |
| 262 | `NETWORK_FC` | Fibre Channel networking | `NETWORK` |
| 263 | `NETWORK_INFINIBAND` | InfiniBand | `NETWORK` |
| 264 | `NETWORK_RDMA` | RDMA | `NETWORK` |
| 265 | `NETWORK_ROCE` | RoCE | `NETWORK` |
| 266 | `NETWORK_IWARP` | iWARP | `NETWORK` |
| 267 | `NETWORK_DPU` | DPU networking | `NETWORK` |
| 268 | `NETWORK_SMARTNIC` | SmartNIC | `NETWORK` |
| 269 | `NETWORK_VIRTUAL` | Virtual network devices | `NETWORK` |
| 270 | `NETWORK_VIRTIO` | VirtIO networking | `NETWORK` |
| 271 | `NETWORK_LOOPBACK` | Loopback | `NETWORK` |
| 272 | `NETWORK_TUN` | TUN | `NETWORK` |
| 273 | `NETWORK_TAP` | TAP | `NETWORK` |
| 274 | `NETWORK_BRIDGE` | Network bridge devices | `NETWORK` |
| 275 | `NETWORK_SWITCH` | Network switch devices | `NETWORK` |
| 276 | `NETWORK_ROUTER` | Router hardware | `NETWORK` |
| 277 | `NETWORK_PHY` | PHY devices | `NETWORK` |
| 278 | `NETWORK_MAC` | MAC devices | `NETWORK` |
| 279 | `NETWORK_SFP` | SFP interfaces | `NETWORK` |
| 280 | `NETWORK_QSFP` | QSFP interfaces | `NETWORK` |
| 281 | `NETWORK_PON` | Passive optical networking | `NETWORK` |
| 282 | `NETWORK_GPON` | GPON | `NETWORK` |
| 283 | `NETWORK_EPON` | EPON | `NETWORK` |
| 284 | `NETWORK_DOCSIS` | DOCSIS | `NETWORK` |
| 285 | `NETWORK_POWERLINE` | Powerline networking | `NETWORK` |
| 286 | `NETWORK_AVB` | Audio Video Bridging | `NETWORK` |
| 287 | `NETWORK_TSN` | Time-Sensitive Networking | `NETWORK` |
| 288 | `NETWORK_CAN` | CAN networking | `NETWORK` |
| 289 | `NETWORK_CANFD` | CAN FD | `NETWORK` |
| 290 | `NETWORK_LIN` | LIN bus networking | `NETWORK` |
| 291 | `NETWORK_FLEXRAY` | FlexRay | `NETWORK` |
| 292 | `NETWORK_AUTOMOTIVE_ETH` | Automotive Ethernet | `NETWORK` |
| 293 | `NETWORK_MESH` | Mesh networking | `NETWORK` |
| 294 | `NETWORK_OFFLOAD` | Network offload engines | `NETWORK` |
| 295 | `NETWORK_PACKET_ACCEL` | Packet acceleration | `NETWORK` |
| 296 | `NETWORK_SECURITY` | Network security hardware | `NETWORK` |
| 297 | `NETWORK_FIREWALL` | Firewall hardware | `NETWORK` |
| 298 | `NETWORK_FILTER` | Network filtering devices | `NETWORK` |
| 299 | `USB` | General USB | `—` |
| 300 | `USB_HOST` | USB host controllers | `USB` |
| 301 | `USB_DEVICE` | USB device controllers | `USB` |
| 302 | `USB_XHCI` | xHCI | `USB` |
| 303 | `USB_EHCI` | EHCI | `USB` |
| 304 | `USB_OHCI` | OHCI | `USB` |
| 305 | `USB_UHCI` | UHCI | `USB` |
| 306 | `USB_USB1` | USB 1.x | `USB` |
| 307 | `USB_USB2` | USB 2.0 | `USB` |
| 308 | `USB_USB3` | USB 3.x | `USB` |
| 309 | `USB_USB4` | USB4 | `USB` |
| 310 | `USB_TYPEC` | USB Type-C | `USB` |
| 311 | `USB_PD` | USB Power Delivery | `USB` |
| 312 | `USB_ALT_MODE` | USB alternate modes | `USB` |
| 313 | `USB_HUB` | USB hubs | `USB` |
| 314 | `USB_DOCK` | USB docks | `USB` |
| 315 | `USB_STORAGE` | USB mass storage | `USB` |
| 316 | `USB_AUDIO` | USB audio | `USB` |
| 317 | `USB_VIDEO` | USB video | `USB` |
| 318 | `USB_HID` | USB HID | `USB` |
| 319 | `USB_SERIAL` | USB serial | `USB` |
| 320 | `USB_PRINTER` | USB printers | `USB` |
| 321 | `USB_NETWORK` | USB networking | `USB` |
| 322 | `USB_DEBUG` | USB debug interfaces | `USB` |
| 323 | `USB_SECURITY` | USB security devices | `USB` |
| 324 | `USB_CHARGER` | USB charging devices | `USB` |
| 325 | `USB_ACCESSORY` | USB accessories | `USB` |
| 326 | `USB_RETIMER` | USB retimers | `USB` |
| 327 | `USB_MUX` | USB multiplexers | `USB` |
| 328 | `USB_BRIDGE` | USB bridges | `USB` |
| 329 | `USB4_ROUTER` | USB4 routers | `—` |
| 330 | `USB_THUNDERBOLT` | Thunderbolt | `USB` |
| 331 | `USB_THUNDERBOLT3` | Thunderbolt 3 | `USB` |
| 332 | `USB_THUNDERBOLT4` | Thunderbolt 4 | `USB` |
| 333 | `USB_THUNDERBOLT5` | Thunderbolt 5 | `USB` |
| 334 | `BUS` | General bus infrastructure | `—` |
| 335 | `BUS_PCI` | PCI | `BUS` |
| 336 | `BUS_PCIE` | PCI Express | `BUS` |
| 337 | `BUS_PCI_X` | PCI-X | `BUS_PCI` |
| 338 | `BUS_AGP` | AGP | `BUS` |
| 339 | `BUS_CXL` | Compute Express Link | `BUS` |
| 340 | `BUS_THUNDERBOLT` | Thunderbolt | `BUS` |
| 341 | `BUS_HYPERTRANSPORT` | HyperTransport | `BUS` |
| 342 | `BUS_QPI` | Intel QPI | `BUS` |
| 343 | `BUS_UPI` | Intel UPI | `BUS` |
| 344 | `BUS_INFINITY_FABRIC` | AMD Infinity Fabric | `BUS` |
| 345 | `BUS_AMBA` | AMBA | `BUS` |
| 346 | `BUS_AXI` | AXI | `BUS` |
| 347 | `BUS_AHB` | AHB | `BUS` |
| 348 | `BUS_APB` | APB | `BUS` |
| 349 | `BUS_WISHBONE` | Wishbone | `BUS` |
| 350 | `BUS_OPENCORES` | OpenCores interconnect | `BUS` |
| 351 | `BUS_VME` | VME | `BUS` |
| 352 | `BUS_CAMAC` | CAMAC | `BUS` |
| 353 | `BUS_PCCARD` | PC Card | `BUS` |
| 354 | `BUS_CARDBUS` | CardBus | `BUS` |
| 355 | `BUS_EXPRESSCARD` | ExpressCard | `BUS` |
| 356 | `BUS_MXM` | MXM | `BUS` |
| 357 | `BUS_MINIPCIE` | Mini PCIe | `BUS` |
| 358 | `BUS_M2` | M.2 | `BUS` |
| 359 | `BUS_OCULINK` | OCuLink | `BUS` |
| 360 | `BUS_SATA` | SATA interconnect | `BUS` |
| 361 | `BUS_SAS` | SAS interconnect | `BUS` |
| 362 | `BUS_FABRIC` | General fabric | `BUS` |
| 363 | `BUS_BRIDGE` | Bus bridges | `BUS` |
| 364 | `BUS_SWITCH` | Bus switches | `BUS` |
| 365 | `BUS_MUX` | Bus multiplexers | `BUS` |
| 366 | `BUS_RETIMER` | Bus retimers | `BUS` |
| 367 | `BUS_ENUMERATION` | Bus enumeration | `BUS` |
| 368 | `BUS_HOTPLUG` | Bus hotplug | `BUS` |
| 369 | `BUS_RESOURCE` | Bus resource allocation | `BUS` |
| 370 | `BUS_POWER` | Bus power coordination | `BUS` |
| 371 | `BUS_SECURITY` | Bus security | `BUS` |
| 372 | `BUS_VIRTUAL` | Virtual buses | `BUS` |
| 373 | `BUS_VIRTIO` | VirtIO bus | `BUS` |
| 374 | `BUS_PLATFORM` | Platform bus | `BUS` |
| 375 | `BUS_DEVICE_TREE` | Device Tree bus integration | `BUS` |
| 376 | `ME` | Intel Management Engine | `—` |
| 377 | `ME_INTEL` | Intel ME | `ME` |
| 378 | `ME_AMT` | Intel AMT | `ME` |
| 379 | `ME_HECI` | Host Embedded Controller Interface | `ME` |
| 380 | `ME_SOL` | Serial-over-LAN | `ME` |
| 381 | `ME_POWER` | ME power integration | `ME` |
| 382 | `ME_SECURITY` | ME security integration | `ME` |
| 383 | `ME_FIRMWARE` | ME firmware interfaces | `ME` |
| 384 | `ME_STATUS` | ME status and diagnostics | `ME` |
| 385 | `AMD_PSP` | AMD Platform Security Processor | `—` |
| 386 | `AMD_SMU` | AMD System Management Unit | `—` |
| 387 | `AMD_MP2` | AMD Sensor Fusion Hub | `—` |
| 388 | `PLATFORM_MANAGEMENT` | General platform management | `PLATFORM` |
| 389 | `PLATFORM_BMC` | Baseboard management controllers | `PLATFORM` |
| 390 | `PLATFORM_IPMI` | IPMI | `PLATFORM` |
| 391 | `PLATFORM_REDFISH` | Redfish interfaces | `PLATFORM` |
| 392 | `PLATFORM_DASH` | DASH management | `PLATFORM` |
| 393 | `PLATFORM_MANAGEMENT_BUS` | Management bus | `PLATFORM_MANAGEMENT` |
| 394 | `PLATFORM_MANAGEMENT_NETWORK` | Management networking | `PLATFORM_MANAGEMENT` |
| 395 | `PLATFORM_MANAGEMENT_STORAGE` | Management storage | `PLATFORM_MANAGEMENT` |
| 396 | `PLATFORM_MANAGEMENT_POWER` | Management power | `PLATFORM_MANAGEMENT` |
| 397 | `PLATFORM_MANAGEMENT_THERMAL` | Management thermal | `PLATFORM_MANAGEMENT` |
| 398 | `INPUT` | General input | `—` |
| 399 | `INPUT_KEYBOARD` | Keyboards | `INPUT` |
| 400 | `INPUT_MOUSE` | Mice | `INPUT` |
| 401 | `INPUT_TOUCHPAD` | Touchpads | `INPUT` |
| 402 | `INPUT_TOUCHSCREEN` | Touchscreens | `INPUT` |
| 403 | `INPUT_TRACKBALL` | Trackballs | `INPUT` |
| 404 | `INPUT_TRACKPOINT` | Trackpoints | `INPUT` |
| 405 | `INPUT_STYLUS` | Stylus | `INPUT` |
| 406 | `INPUT_PEN` | Digital pens | `INPUT` |
| 407 | `INPUT_DIGITIZER` | Digitizers | `INPUT` |
| 408 | `INPUT_TABLET` | Graphics tablets | `INPUT` |
| 409 | `INPUT_GAMEPAD` | Gamepads | `INPUT` |
| 410 | `INPUT_JOYSTICK` | Joysticks | `INPUT` |
| 411 | `INPUT_FLIGHT_STICK` | Flight sticks | `INPUT` |
| 412 | `INPUT_WHEEL` | Steering wheels | `INPUT` |
| 413 | `INPUT_PEDALS` | Pedals | `INPUT` |
| 414 | `INPUT_CONTROLLER` | Controllers | `INPUT` |
| 415 | `INPUT_HID` | HID | `INPUT` |
| 416 | `INPUT_HID_I2C` | HID over I2C | `INPUT_HID` |
| 417 | `INPUT_HID_SPI` | HID over SPI | `INPUT_HID` |
| 418 | `INPUT_HID_USB` | HID over USB | `INPUT_HID` |
| 419 | `INPUT_HID_BLUETOOTH` | HID over Bluetooth | `INPUT_HID` |
| 420 | `INPUT_BUTTON` | Buttons | `INPUT` |
| 421 | `INPUT_SWITCH` | Switches | `INPUT` |
| 422 | `INPUT_ENCODER` | Encoders | `INPUT` |
| 423 | `INPUT_ROTARY` | Rotary controls | `INPUT` |
| 424 | `INPUT_REMOTE` | Remote controls | `INPUT` |
| 425 | `INPUT_IR` | Infrared input | `INPUT` |
| 426 | `INPUT_NFC` | NFC input | `INPUT` |
| 427 | `INPUT_FINGERPRINT` | Fingerprint input | `INPUT` |
| 428 | `INPUT_BIOMETRIC` | Biometric input interfaces | `INPUT` |
| 429 | `INPUT_GESTURE` | Gesture input | `INPUT` |
| 430 | `INPUT_PROXIMITY` | Proximity input | `INPUT` |
| 431 | `INPUT_MOTION` | Motion input | `INPUT` |
| 432 | `INPUT_VR` | VR controllers | `INPUT` |
| 433 | `INPUT_AR` | AR controllers | `INPUT` |
| 434 | `INPUT_ACCESSIBILITY` | Accessibility input | `INPUT` |
| 435 | `INPUT_BRAILLE` | Braille input | `INPUT` |
| 436 | `INPUT_EYE_TRACKING` | Eye tracking | `INPUT` |
| 437 | `INPUT_HEAD_TRACKING` | Head tracking | `INPUT` |
| 438 | `INPUT_VOICE` | Voice input devices | `INPUT` |
| 439 | `OUTPUT` | General output | `—` |
| 440 | `OUTPUT_PRINTER` | Printers | `OUTPUT` |
| 441 | `OUTPUT_SCANNER` | Scanners | `OUTPUT` |
| 442 | `OUTPUT_PLOTTER` | Plotters | `OUTPUT` |
| 443 | `OUTPUT_PROJECTOR` | Projectors | `OUTPUT` |
| 444 | `OUTPUT_HAPTIC` | Haptic output | `OUTPUT` |
| 445 | `OUTPUT_VIBRATION` | Vibration devices | `OUTPUT` |
| 446 | `OUTPUT_LED` | LED indicators | `OUTPUT` |
| 447 | `OUTPUT_RGB` | RGB lighting | `OUTPUT` |
| 448 | `OUTPUT_STATUS` | Status indicators | `OUTPUT` |
| 449 | `OUTPUT_SIGNAGE` | Digital signage | `OUTPUT` |
| 450 | `OUTPUT_BRAILLE` | Braille output | `OUTPUT` |
| 451 | `OUTPUT_ACCESSIBILITY` | Accessibility output | `OUTPUT` |
| 452 | `OUTPUT_SMARTCARD` | Smartcard interfaces | `OUTPUT` |
| 453 | `OUTPUT_ACTUATOR` | Actuators | `OUTPUT` |
| 454 | `OUTPUT_RELAY` | Relay devices | `OUTPUT` |
| 455 | `OUTPUT_MOTOR` | Motor controllers | `OUTPUT` |
| 456 | `OUTPUT_SERVO` | Servo controllers | `OUTPUT` |
| 457 | `OUTPUT_LIGHTING` | Lighting controllers | `OUTPUT` |
| 458 | `OUTPUT_FAN` | Fan controllers | `OUTPUT` |
| 459 | `OUTPUT_PANEL` | Output panels | `OUTPUT` |
| 460 | `OUTPUT_KVM` | KVM output | `OUTPUT` |
| 461 | `OUTPUT_VIRTUAL` | Virtual output | `OUTPUT` |
| 462 | `AUDIO` | General audio | `—` |
| 463 | `AUDIO_CONTROLLER` | Audio controllers | `AUDIO` |
| 464 | `AUDIO_CODEC` | Audio codecs | `AUDIO` |
| 465 | `AUDIO_DSP` | Audio DSP | `AUDIO` |
| 466 | `AUDIO_HDA` | Intel High Definition Audio | `AUDIO` |
| 467 | `AUDIO_AC97` | AC97 | `AUDIO` |
| 468 | `AUDIO_I2S` | I2S | `AUDIO` |
| 469 | `AUDIO_TDM` | TDM audio | `AUDIO` |
| 470 | `AUDIO_PDM` | PDM audio | `AUDIO` |
| 471 | `AUDIO_SPDIF` | S/PDIF | `AUDIO` |
| 472 | `AUDIO_AES` | AES audio | `AUDIO` |
| 473 | `AUDIO_ADAT` | ADAT | `AUDIO` |
| 474 | `AUDIO_MIDI` | MIDI | `AUDIO` |
| 475 | `AUDIO_USB` | USB audio | `AUDIO` |
| 476 | `AUDIO_BLUETOOTH` | Bluetooth audio | `AUDIO` |
| 477 | `AUDIO_ANALOG` | Analog audio | `AUDIO` |
| 478 | `AUDIO_DIGITAL` | Digital audio | `AUDIO` |
| 479 | `AUDIO_INPUT` | Audio input | `AUDIO` |
| 480 | `AUDIO_OUTPUT` | Audio output | `AUDIO` |
| 481 | `AUDIO_MICROPHONE` | Microphones | `AUDIO` |
| 482 | `AUDIO_SPEAKER` | Speakers | `AUDIO` |
| 483 | `AUDIO_HEADPHONE` | Headphones | `AUDIO` |
| 484 | `AUDIO_AMPLIFIER` | Amplifiers | `AUDIO` |
| 485 | `AUDIO_DAC` | DAC | `AUDIO` |
| 486 | `AUDIO_ADC` | ADC | `AUDIO` |
| 487 | `AUDIO_MIXER` | Mixers | `AUDIO` |
| 488 | `AUDIO_INTERFACE` | Audio interfaces | `AUDIO` |
| 489 | `AUDIO_PRO` | Professional audio | `AUDIO` |
| 490 | `AUDIO_SURROUND` | Surround audio | `AUDIO` |
| 491 | `AUDIO_SPATIAL` | Spatial audio hardware | `AUDIO` |
| 492 | `AUDIO_VOICE` | Voice processing | `AUDIO` |
| 493 | `AUDIO_ECHO` | Echo cancellation hardware | `AUDIO` |
| 494 | `AUDIO_NOISE` | Noise processing hardware | `AUDIO` |
| 495 | `AUDIO_HAPTIC` | Audio-haptic interfaces | `AUDIO` |
| 496 | `AUDIO_VIRTUAL` | Virtual audio | `AUDIO` |
| 497 | `AUDIO_HDMI` | HDMI audio | `AUDIO` |
| 498 | `AUDIO_DISPLAYPORT` | DisplayPort audio | `AUDIO` |
| 499 | `AUDIO_FIRMWARE` | Audio firmware interfaces | `AUDIO` |
| 500 | `AUDIO_POWER` | Audio power management | `AUDIO` |
| 501 | `CAMERA` | Cameras | `—` |
| 502 | `CAMERA_USB` | USB cameras | `CAMERA` |
| 503 | `CAMERA_MIPI` | MIPI cameras | `CAMERA` |
| 504 | `CAMERA_CSI` | CSI cameras | `CAMERA` |
| 505 | `CAMERA_ISP` | Image signal processors | `CAMERA` |
| 506 | `CAMERA_DEPTH` | Depth cameras | `CAMERA` |
| 507 | `CAMERA_STEREO` | Stereo cameras | `CAMERA` |
| 508 | `CAMERA_TOF` | Time-of-flight cameras | `CAMERA` |
| 509 | `CAMERA_INFRARED` | Infrared cameras | `CAMERA` |
| 510 | `CAMERA_THERMAL` | Thermal cameras | `CAMERA` |
| 511 | `CAMERA_WEBCAM` | Webcams | `CAMERA` |
| 512 | `CAMERA_DOCUMENT` | Document cameras | `CAMERA` |
| 513 | `CAMERA_SCANNER` | Imaging scanners | `CAMERA` |
| 514 | `CAMERA_CAPTURE` | Capture devices | `CAMERA` |
| 515 | `CAMERA_FRAME_GRABBER` | Frame grabbers | `CAMERA` |
| 516 | `CAMERA_CODEC` | Camera codecs | `CAMERA` |
| 517 | `CAMERA_FLASH` | Camera flash | `CAMERA` |
| 518 | `CAMERA_LENS` | Lens controllers | `CAMERA` |
| 519 | `CAMERA_FOCUS` | Focus controllers | `CAMERA` |
| 520 | `CAMERA_STABILIZATION` | Stabilization hardware | `CAMERA` |
| 521 | `CAMERA_PRIVACY` | Camera privacy controllers | `CAMERA` |
| 522 | `CAMERA_VIRTUAL` | Virtual cameras | `CAMERA` |
| 523 | `IMAGE_ACCELERATOR` | Image accelerators | `—` |
| 524 | `IMAGE_PROCESSING` | Image processing hardware | `—` |
| 525 | `IMAGE_ENCODING` | Image encoding hardware | `—` |
| 526 | `IMAGE_DECODING` | Image decoding hardware | `—` |
| 527 | `SENSOR` | General sensors | `—` |
| 528 | `SENSOR_ACCELEROMETER` | Accelerometers | `SENSOR` |
| 529 | `SENSOR_GYROSCOPE` | Gyroscopes | `SENSOR` |
| 530 | `SENSOR_MAGNETOMETER` | Magnetometers | `SENSOR` |
| 531 | `SENSOR_COMPASS` | Compass | `SENSOR` |
| 532 | `SENSOR_BAROMETER` | Barometers | `SENSOR` |
| 533 | `SENSOR_PRESSURE` | Pressure sensors | `SENSOR` |
| 534 | `SENSOR_TEMPERATURE` | Temperature sensors | `SENSOR` |
| 535 | `SENSOR_HUMIDITY` | Humidity sensors | `SENSOR` |
| 536 | `SENSOR_LIGHT` | Ambient light | `SENSOR` |
| 537 | `SENSOR_PROXIMITY` | Proximity sensors | `SENSOR` |
| 538 | `SENSOR_COLOR` | Color sensors | `SENSOR` |
| 539 | `SENSOR_GESTURE` | Gesture sensors | `SENSOR` |
| 540 | `SENSOR_MOTION` | Motion sensors | `SENSOR` |
| 541 | `SENSOR_PRESENCE` | Presence sensors | `SENSOR` |
| 542 | `SENSOR_OCCUPANCY` | Occupancy sensors | `SENSOR` |
| 543 | `SENSOR_HALL` | Hall sensors | `SENSOR` |
| 544 | `SENSOR_HALL_EFFECT` | Hall-effect sensors | `SENSOR_HALL` |
| 545 | `SENSOR_GPS` | GPS receivers | `SENSOR` |
| 546 | `SENSOR_GNSS` | GNSS receivers | `SENSOR` |
| 547 | `SENSOR_ULTRASONIC` | Ultrasonic sensors | `SENSOR` |
| 548 | `SENSOR_RADAR` | Radar sensors | `SENSOR` |
| 549 | `SENSOR_LIDAR` | LiDAR | `SENSOR` |
| 550 | `SENSOR_TOF` | Time-of-flight | `SENSOR` |
| 551 | `SENSOR_GAS` | Gas sensors | `SENSOR` |
| 552 | `SENSOR_AIR_QUALITY` | Air quality | `SENSOR` |
| 553 | `SENSOR_CO2` | CO2 sensors | `SENSOR` |
| 554 | `SENSOR_PARTICULATE` | Particulate sensors | `SENSOR` |
| 555 | `SENSOR_FLAME` | Flame sensors | `SENSOR` |
| 556 | `SENSOR_SMOKE` | Smoke sensors | `SENSOR` |
| 557 | `SENSOR_WATER` | Water sensors | `SENSOR` |
| 558 | `SENSOR_LEAK` | Leak sensors | `SENSOR` |
| 559 | `SENSOR_VIBRATION` | Vibration sensors | `SENSOR` |
| 560 | `SENSOR_STRAIN` | Strain sensors | `SENSOR` |
| 561 | `SENSOR_LOAD` | Load sensors | `SENSOR` |
| 562 | `SENSOR_FORCE` | Force sensors | `SENSOR` |
| 563 | `SENSOR_TORQUE` | Torque sensors | `SENSOR` |
| 564 | `SENSOR_FLOW` | Flow sensors | `SENSOR` |
| 565 | `SENSOR_LEVEL` | Level sensors | `SENSOR` |
| 566 | `SENSOR_ROTATION` | Rotation sensors | `SENSOR` |
| 567 | `SENSOR_POSITION` | Position sensors | `SENSOR` |
| 568 | `SENSOR_DISTANCE` | Distance sensors | `SENSOR` |
| 569 | `SENSOR_SPEED` | Speed sensors | `SENSOR` |
| 570 | `SENSOR_CURRENT` | Current sensors | `SENSOR` |
| 571 | `SENSOR_VOLTAGE` | Voltage sensors | `SENSOR` |
| 572 | `SENSOR_POWER` | Power sensors | `SENSOR` |
| 573 | `SENSOR_ENERGY` | Energy sensors | `SENSOR` |
| 574 | `SENSOR_BATTERY` | Battery sensors | `SENSOR` |
| 575 | `SENSOR_BIOMETRIC` | Biometric sensors | `SENSOR` |
| 576 | `SENSOR_HEART_RATE` | Heart-rate interfaces | `SENSOR` |
| 577 | `SENSOR_BLOOD_OXYGEN` | Oxygen sensors | `SENSOR` |
| 578 | `SENSOR_MEDICAL` | Medical sensors | `SENSOR` |
| 579 | `SENSOR_INDUSTRIAL` | Industrial sensors | `SENSOR` |
| 580 | `SENSOR_AUTOMOTIVE` | Automotive sensors | `SENSOR` |
| 581 | `SENSOR_VIRTUAL` | Virtual sensors | `SENSOR` |
| 582 | `POWER` | General power management | `—` |
| 583 | `POWER_CONTROLLER` | Power controllers | `POWER` |
| 584 | `POWER_SUPPLY` | Power supplies | `POWER` |
| 585 | `POWER_PSU` | PSU interfaces | `POWER` |
| 586 | `POWER_BATTERY` | Batteries | `POWER` |
| 587 | `POWER_BMS` | Battery management systems | `POWER` |
| 588 | `POWER_CHARGER` | Chargers | `POWER` |
| 589 | `POWER_USB_PD` | USB Power Delivery | `POWER` |
| 590 | `POWER_WIRELESS` | Wireless charging | `POWER` |
| 591 | `POWER_ACPI` | ACPI power interfaces | `POWER` |
| 592 | `POWER_PM` | Power management | `POWER` |
| 593 | `POWER_SLEEP` | Sleep states | `POWER` |
| 594 | `POWER_HIBERNATION` | Hibernation interfaces | `POWER` |
| 595 | `POWER_WAKE` | Wake controllers | `POWER` |
| 596 | `POWER_REGULATOR` | Voltage regulators | `POWER` |
| 597 | `POWER_VRM` | Voltage regulator modules | `POWER` |
| 598 | `POWER_VOLTAGE` | Voltage control | `POWER` |
| 599 | `POWER_CURRENT` | Current control | `POWER` |
| 600 | `POWER_ENERGY` | Energy monitoring | `POWER` |
| 601 | `POWER_METER` | Power meters | `POWER` |
| 602 | `POWER_UPS` | UPS interfaces | `POWER` |
| 603 | `POWER_SOLAR` | Solar controllers | `POWER` |
| 604 | `POWER_INVERTER` | Inverters | `POWER` |
| 605 | `POWER_PMIC` | Power management ICs | `POWER` |
| 606 | `POWER_DVFS` | Dynamic voltage/frequency scaling | `POWER` |
| 607 | `POWER_DOMAIN` | Power domains | `POWER` |
| 608 | `POWER_SEQUENCE` | Power sequencing | `POWER` |
| 609 | `POWER_THROTTLING` | Power throttling | `POWER` |
| 610 | `POWER_LIMIT` | Power limits | `POWER` |
| 611 | `POWER_EFFICIENCY` | Efficiency controls | `POWER` |
| 612 | `THERMAL` | General thermal management | `—` |
| 613 | `THERMAL_CONTROLLER` | Thermal controllers | `THERMAL` |
| 614 | `THERMAL_ZONE` | Thermal zones | `THERMAL` |
| 615 | `THERMAL_SENSOR` | Thermal sensors | `THERMAL` |
| 616 | `THERMAL_FAN` | Fan thermal control | `THERMAL` |
| 617 | `THERMAL_COOLING` | Cooling devices | `THERMAL` |
| 618 | `THERMAL_PUMP` | Cooling pumps | `THERMAL` |
| 619 | `THERMAL_LIQUID` | Liquid cooling | `THERMAL` |
| 620 | `THERMAL_HEATPIPE` | Heat pipe monitoring | `THERMAL` |
| 621 | `THERMAL_THROTTLING` | Thermal throttling | `THERMAL` |
| 622 | `THERMAL_EMERGENCY` | Thermal emergency controls | `THERMAL` |
| 623 | `THERMAL_CHASSIS` | Chassis thermal management | `THERMAL` |
| 624 | `THERMAL_CPU` | CPU thermal management | `THERMAL` |
| 625 | `THERMAL_GPU` | GPU thermal management | `THERMAL` |
| 626 | `THERMAL_STORAGE` | Storage thermal management | `THERMAL` |
| 627 | `THERMAL_MEMORY` | Memory thermal management | `THERMAL` |
| 628 | `FIRMWARE` | General firmware interfaces | `—` |
| 629 | `FIRMWARE_BIOS` | BIOS | `FIRMWARE` |
| 630 | `FIRMWARE_UEFI` | UEFI | `FIRMWARE` |
| 631 | `FIRMWARE_ACPI` | ACPI | `FIRMWARE` |
| 632 | `FIRMWARE_SMBIOS` | SMBIOS | `FIRMWARE` |
| 633 | `FIRMWARE_DMI` | DMI | `FIRMWARE` |
| 634 | `FIRMWARE_DEVICE_TREE` | Device Tree | `FIRMWARE` |
| 635 | `FIRMWARE_EFI_RUNTIME` | EFI runtime services | `FIRMWARE` |
| 636 | `FIRMWARE_VARIABLES` | Firmware variables | `FIRMWARE` |
| 637 | `FIRMWARE_UPDATE` | Firmware updates | `FIRMWARE` |
| 638 | `FIRMWARE_CAPSULE` | Firmware capsules | `FIRMWARE` |
| 639 | `FIRMWARE_BOOT` | Boot firmware interfaces | `FIRMWARE` |
| 640 | `FIRMWARE_PLATFORM` | Platform firmware | `FIRMWARE` |
| 641 | `FIRMWARE_CHIPSET` | Chipset firmware | `FIRMWARE` |
| 642 | `FIRMWARE_EMBEDDED` | Embedded firmware | `FIRMWARE` |
| 643 | `FIRMWARE_RECOVERY` | Firmware recovery | `FIRMWARE` |
| 644 | `FIRMWARE_CONFIGURATION` | Firmware configuration | `FIRMWARE` |
| 645 | `FIRMWARE_POWER` | Firmware power interfaces | `FIRMWARE` |
| 646 | `FIRMWARE_SECURITY` | Firmware security | `FIRMWARE` |
| 647 | `FIRMWARE_MEASURED` | Measured boot interfaces | `FIRMWARE` |
| 648 | `FIRMWARE_HANDOFF` | Firmware handoff | `FIRMWARE` |
| 649 | `PLATFORM` | General platform devices | `—` |
| 650 | `PLATFORM_BOARD` | Board-specific devices | `PLATFORM` |
| 651 | `PLATFORM_CHIPSET` | Chipsets | `PLATFORM` |
| 652 | `PLATFORM_SOC` | SoC platform | `PLATFORM` |
| 653 | `PLATFORM_EMBEDDED` | Embedded platforms | `PLATFORM` |
| 654 | `PLATFORM_DESKTOP` | Desktop platforms | `PLATFORM` |
| 655 | `PLATFORM_LAPTOP` | Laptop platforms | `PLATFORM` |
| 656 | `PLATFORM_SERVER` | Server platforms | `PLATFORM` |
| 657 | `PLATFORM_WORKSTATION` | Workstations | `PLATFORM` |
| 658 | `PLATFORM_TABLET` | Tablets | `PLATFORM` |
| 659 | `PLATFORM_MOBILE` | Mobile platforms | `PLATFORM` |
| 660 | `PLATFORM_MINIPC` | Mini PCs | `PLATFORM` |
| 661 | `PLATFORM_SINGLE_BOARD` | Single-board computers | `PLATFORM` |
| 662 | `PLATFORM_DEVBOARD` | Development boards | `PLATFORM` |
| 663 | `PLATFORM_RACK` | Rack systems | `PLATFORM` |
| 664 | `PLATFORM_BACKPLANE` | Platform backplanes | `PLATFORM` |
| 665 | `PLATFORM_DOCKING` | Docking stations | `PLATFORM` |
| 666 | `PLATFORM_EXPANSION` | Expansion systems | `PLATFORM` |
| 667 | `PLATFORM_HOTPLUG` | Platform hotplug | `PLATFORM` |
| 668 | `PLATFORM_IDENTIFICATION` | Platform identification | `PLATFORM` |
| 669 | `PLATFORM_CONFIGURATION` | Platform configuration | `PLATFORM` |
| 670 | `PLATFORM_QUIRKS` | Platform quirks | `PLATFORM` |
| 671 | `PLATFORM_RESOURCE` | Platform resources | `PLATFORM` |
| 672 | `SECURITY` | General security hardware | `—` |
| 673 | `SECURITY_TPM` | TPM | `SECURITY` |
| 674 | `SECURITY_TPM12` | TPM 1.2 | `SECURITY` |
| 675 | `SECURITY_TPM20` | TPM 2.0 | `SECURITY` |
| 676 | `SECURITY_TPM_CRB` | TPM CRB | `SECURITY_TPM` |
| 677 | `SECURITY_TPM_FIFO` | TPM FIFO | `SECURITY_TPM` |
| 678 | `SECURITY_TEE` | Trusted execution environments | `SECURITY` |
| 679 | `SECURITY_SE` | Secure elements | `SECURITY` |
| 680 | `SECURITY_HSM` | Hardware security modules | `SECURITY` |
| 681 | `SECURITY_PUF` | Physical unclonable functions | `SECURITY` |
| 682 | `SECURITY_RNG` | Hardware RNG | `SECURITY` |
| 683 | `SECURITY_TRNG` | True random generators | `SECURITY` |
| 684 | `SECURITY_CRYPTO` | Cryptographic hardware | `SECURITY` |
| 685 | `SECURITY_AES` | AES acceleration | `SECURITY` |
| 686 | `SECURITY_SHA` | SHA acceleration | `SECURITY` |
| 687 | `SECURITY_RSA` | RSA acceleration | `SECURITY` |
| 688 | `SECURITY_ECC` | ECC acceleration | `SECURITY` |
| 689 | `SECURITY_PKCS` | PKCS hardware interfaces | `SECURITY` |
| 690 | `SECURITY_KEYSTORE` | Hardware key storage | `SECURITY` |
| 691 | `SECURITY_KEY_MANAGER` | Key management hardware | `SECURITY` |
| 692 | `SECURITY_ENCRYPTION` | Encryption engines | `SECURITY` |
| 693 | `SECURITY_DECRYPTION` | Decryption engines | `SECURITY` |
| 694 | `SECURITY_AUTHENTICATION` | Authentication devices | `SECURITY` |
| 695 | `SECURITY_BIOMETRIC` | Biometric security | `SECURITY` |
| 696 | `SECURITY_FINGERPRINT` | Fingerprint security | `SECURITY` |
| 697 | `SECURITY_SMARTCARD` | Smartcards | `SECURITY` |
| 698 | `SECURITY_FIDO` | FIDO security devices | `SECURITY` |
| 699 | `SECURITY_FIDO2` | FIDO2 | `SECURITY` |
| 700 | `SECURITY_U2F` | U2F | `SECURITY` |
| 701 | `SECURITY_HID` | Security HID devices | `SECURITY` |
| 702 | `SECURITY_ATTESTATION` | Hardware attestation | `SECURITY` |
| 703 | `SECURITY_MEASURED_BOOT` | Measured boot | `SECURITY` |
| 704 | `SECURITY_SECURE_BOOT` | Secure boot hardware | `SECURITY` |
| 705 | `SECURITY_DMA_PROTECTION` | DMA protection | `SECURITY` |
| 706 | `SECURITY_MEMORY_PROTECTION` | Memory protection hardware | `SECURITY` |
| 707 | `SECURITY_IOMMU` | IOMMU | `SECURITY` |
| 708 | `SECURITY_VTD` | Intel VT-d | `SECURITY` |
| 709 | `SECURITY_AMD_VI` | AMD-Vi | `SECURITY` |
| 710 | `SECURITY_SMM` | System Management Mode interfaces | `SECURITY` |
| 711 | `SECURITY_OPAL` | TCG Opal storage security | `SECURITY` |
| 712 | `SECURITY_SELF_ENCRYPTING` | Self-encrypting storage | `SECURITY` |
| 713 | `SECURITY_PRIVACY` | Privacy/security controllers | `SECURITY` |
| 714 | `SECURITY_ANTI_TAMPER` | Anti-tamper hardware | `SECURITY` |
| 715 | `SECURITY_RECOVERY` | Security recovery hardware | `SECURITY` |
| 716 | `CLOCK` | General clocks | `—` |
| 717 | `CLOCK_CONTROLLER` | Clock controllers | `CLOCK` |
| 718 | `CLOCK_REALTIME` | Real-time clocks | `CLOCK` |
| 719 | `CLOCK_RTC` | RTC | `CLOCK` |
| 720 | `CLOCK_PIT` | Programmable interval timer | `CLOCK` |
| 721 | `CLOCK_HPET` | HPET | `CLOCK` |
| 722 | `CLOCK_TSC` | Time-stamp counter | `CLOCK` |
| 723 | `CLOCK_APIC` | APIC timers | `CLOCK` |
| 724 | `CLOCK_PM_TIMER` | ACPI PM timers | `CLOCK` |
| 725 | `CLOCK_COUNTER` | Hardware counters | `CLOCK` |
| 726 | `CLOCK_FREQUENCY` | Frequency control | `CLOCK` |
| 727 | `CLOCK_PLL` | PLL | `CLOCK` |
| 728 | `CLOCK_OSCILLATOR` | Oscillators | `CLOCK` |
| 729 | `CLOCK_SYNCHRONIZATION` | Clock synchronization | `CLOCK` |
| 730 | `CLOCK_PTP` | Precision Time Protocol hardware | `CLOCK` |
| 731 | `CLOCK_TIMESTAMP` | Timestamping devices | `CLOCK` |
| 732 | `CLOCK_VIRTUAL` | Virtual clocks | `CLOCK` |
| 733 | `TIMER` | General timers | `—` |
| 734 | `TIMER_WATCHDOG` | Watchdogs | `TIMER` |
| 735 | `TIMER_HARDWARE` | Hardware timers | `TIMER` |
| 736 | `TIMER_VIRTUAL` | Virtual timers | `TIMER` |
| 737 | `INTERRUPT` | General interrupt infrastructure | `—` |
| 738 | `INTERRUPT_CONTROLLER` | Interrupt controllers | `INTERRUPT` |
| 739 | `INTERRUPT_APIC` | APIC | `INTERRUPT` |
| 740 | `INTERRUPT_XAPIC` | xAPIC | `INTERRUPT` |
| 741 | `INTERRUPT_X2APIC` | x2APIC | `INTERRUPT` |
| 742 | `INTERRUPT_IOAPIC` | IOAPIC | `INTERRUPT` |
| 743 | `INTERRUPT_PIC` | Legacy PIC | `INTERRUPT` |
| 744 | `INTERRUPT_GIC` | ARM GIC | `INTERRUPT` |
| 745 | `INTERRUPT_MSI` | MSI | `INTERRUPT` |
| 746 | `INTERRUPT_MSIX` | MSI-X | `INTERRUPT` |
| 747 | `INTERRUPT_ROUTING` | Interrupt routing | `INTERRUPT` |
| 748 | `INTERRUPT_REMAP` | Interrupt remapping | `INTERRUPT` |
| 749 | `INTERRUPT_VIRTUAL` | Virtual interrupts | `INTERRUPT` |
| 750 | `INTERRUPT_IPI` | Interprocessor interrupts | `INTERRUPT` |
| 751 | `DMA` | General DMA | `—` |
| 752 | `DMA_CONTROLLER` | DMA controllers | `DMA` |
| 753 | `DMA_ISA` | ISA DMA | `DMA` |
| 754 | `DMA_BUSMASTER` | Bus mastering | `DMA` |
| 755 | `DMA_IOMMU` | DMA translation | `DMA` |
| 756 | `DMA_VIRTUAL` | Virtual DMA | `DMA` |
| 757 | `DMA_COHERENCY` | DMA coherency | `DMA` |
| 758 | `DMA_REMAP` | DMA remapping | `DMA` |
| 759 | `DMA_PROTECTION` | DMA protection | `DMA` |
| 760 | `SERIAL` | Serial interfaces | `—` |
| 761 | `SERIAL_UART` | UART | `SERIAL` |
| 762 | `SERIAL_8250` | 8250 UART | `SERIAL` |
| 763 | `SERIAL_16550` | 16550 UART | `SERIAL` |
| 764 | `SERIAL_PL011` | PL011 UART | `SERIAL` |
| 765 | `SERIAL_RS232` | RS-232 | `SERIAL` |
| 766 | `SERIAL_RS422` | RS-422 | `SERIAL` |
| 767 | `SERIAL_RS485` | RS-485 | `SERIAL` |
| 768 | `SERIAL_USB` | USB serial | `SERIAL` |
| 769 | `SERIAL_VIRTUAL` | Virtual serial | `SERIAL` |
| 770 | `SERIAL_MODEM` | Modem serial | `SERIAL` |
| 771 | `SERIAL_CONSOLE` | Console serial | `SERIAL` |
| 772 | `BUS_I2C` | I2C | `BUS` |
| 773 | `BUS_I3C` | I3C | `BUS` |
| 774 | `BUS_SPI` | SPI | `BUS` |
| 775 | `BUS_QSPI` | QSPI | `BUS` |
| 776 | `BUS_OSPI` | Octal SPI | `BUS` |
| 777 | `BUS_SMBUS` | SMBus | `BUS` |
| 778 | `BUS_PMBUS` | PMBus | `BUS` |
| 779 | `BUS_IPMB` | IPMB | `BUS` |
| 780 | `BUS_CAN` | CAN | `BUS` |
| 781 | `BUS_CANFD` | CAN FD | `BUS` |
| 782 | `BUS_LIN` | LIN | `BUS` |
| 783 | `BUS_FLEXRAY` | FlexRay | `BUS` |
| 784 | `BUS_MOST` | MOST | `BUS` |
| 785 | `BUS_1394` | IEEE 1394 | `BUS` |
| 786 | `BUS_FIREWIRE` | FireWire | `BUS` |
| 787 | `BUS_GPIB` | GPIB | `BUS` |
| 788 | `BUS_SC` | Smartcard bus | `BUS` |
| 789 | `BUS_1WIRE` | 1-Wire | `BUS` |
| 790 | `BUS_MDIO` | MDIO | `BUS` |
| 791 | `BUS_MDC` | MDC | `BUS` |
| 792 | `BUS_JTAG` | JTAG | `BUS` |
| 793 | `BUS_SWD` | Serial Wire Debug | `BUS` |
| 794 | `BUS_TRACE` | Trace buses | `BUS` |
| 795 | `BUS_DEBUG` | Debug buses | `BUS` |
| 796 | `BUS_TEST` | Test interfaces | `BUS` |
| 797 | `BUS_GPIO` | GPIO bus interfaces | `BUS` |
| 798 | `BUS_RPMSG` | Remote processor messaging | `BUS` |
| 799 | `BUS_MAILBOX` | Hardware mailbox | `BUS` |
| 800 | `BUS_DOORBELL` | Doorbell interfaces | `BUS` |
| 801 | `BUS_INTERPROCESSOR` | Interprocessor communication | `BUS` |
| 802 | `BUS_CHIP_TO_CHIP` | Chip-to-chip links | `BUS` |
| 803 | `BUS_DIE_TO_DIE` | Die-to-die links | `BUS` |
| 804 | `BUS_PACKAGE` | Package interconnect | `BUS` |
| 805 | `GPIO` | General GPIO | `—` |
| 806 | `GPIO_CONTROLLER` | GPIO controllers | `GPIO` |
| 807 | `GPIO_EXPANDER` | GPIO expanders | `GPIO` |
| 808 | `GPIO_VIRTUAL` | Virtual GPIO | `GPIO` |
| 809 | `PINCTRL` | Pin control | `—` |
| 810 | `PINMUX` | Pin multiplexing | `—` |
| 811 | `PIN_CONFIG` | Pin configuration | `—` |
| 812 | `PAD_CONTROLLER` | Pad controllers | `—` |
| 813 | `BOARD_IO` | Board I/O | `—` |
| 814 | `BOARD_SWITCH` | Board switches | `—` |
| 815 | `BOARD_BUTTON` | Board buttons | `—` |
| 816 | `BOARD_LED` | Board LEDs | `—` |
| 817 | `BOARD_INDICATOR` | Board indicators | `—` |
| 818 | `BOARD_CONNECTOR` | Board connectors | `—` |
| 819 | `BOARD_SIGNAL` | Board signal routing | `—` |
| 820 | `BOARD_RESET` | Board reset control | `—` |
| 821 | `BOARD_POWER` | Board power control | `—` |
| 822 | `BOARD_MISC` | Miscellaneous board devices | `—` |
| 823 | `VIRT` | General virtualization | `—` |
| 824 | `VIRT_HYPERVISOR` | Hypervisors | `VIRT` |
| 825 | `VIRT_KVM` | KVM | `VIRT` |
| 826 | `VIRT_HYPERV` | Hyper-V | `VIRT` |
| 827 | `VIRT_VMWARE` | VMware | `VIRT` |
| 828 | `VIRT_XEN` | Xen | `VIRT` |
| 829 | `VIRT_VBOX` | VirtualBox | `VIRT` |
| 830 | `VIRT_QEMU` | QEMU | `VIRT` |
| 831 | `VIRT_VIRTIO` | VirtIO | `VIRT` |
| 832 | `VIRT_VIRTIO_BLK` | VirtIO block | `VIRT_VIRTIO` |
| 833 | `VIRT_VIRTIO_NET` | VirtIO network | `VIRT_VIRTIO` |
| 834 | `VIRT_VIRTIO_GPU` | VirtIO GPU | `VIRT_VIRTIO` |
| 835 | `VIRT_VIRTIO_INPUT` | VirtIO input | `VIRT_VIRTIO` |
| 836 | `VIRT_VIRTIO_CONSOLE` | VirtIO console | `VIRT_VIRTIO` |
| 837 | `VIRT_VIRTIO_FS` | VirtIO filesystem | `VIRT_VIRTIO` |
| 838 | `VIRT_VIRTIO_SCSI` | VirtIO SCSI | `VIRT_VIRTIO` |
| 839 | `VIRT_VIRTIO_RNG` | VirtIO RNG | `VIRT_VIRTIO` |
| 840 | `VIRT_VIRTIO_BALLOON` | VirtIO balloon | `VIRT_VIRTIO` |
| 841 | `VIRT_VIRTIO_MEM` | VirtIO memory | `VIRT_VIRTIO` |
| 842 | `VIRT_VIRTIO_IOMMU` | VirtIO IOMMU | `VIRT_VIRTIO` |
| 843 | `VIRT_VIRTIO_SOUND` | VirtIO sound | `VIRT_VIRTIO` |
| 844 | `VIRT_VIRTIO_VIDEO` | VirtIO video | `VIRT_VIRTIO` |
| 845 | `VIRT_VIRTIO_PCI` | VirtIO PCI | `VIRT_VIRTIO` |
| 846 | `VIRT_VIRTIO_MMIO` | VirtIO MMIO | `VIRT_VIRTIO` |
| 847 | `VIRT_VIRTIO_TRANSPORT` | VirtIO transports | `VIRT_VIRTIO` |
| 848 | `VIRT_DEVICE` | Virtual devices | `VIRT` |
| 849 | `VIRT_PLATFORM` | Virtual platforms | `VIRT` |
| 850 | `VIRT_CPU` | Virtual CPU | `VIRT` |
| 851 | `VIRT_MEMORY` | Virtual memory | `VIRT` |
| 852 | `VIRT_INTERRUPT` | Virtual interrupts | `VIRT` |
| 853 | `VIRT_CLOCK` | Virtual clocks | `VIRT` |
| 854 | `VIRT_DMA` | Virtual DMA | `VIRT` |
| 855 | `VIRT_IOMMU` | Virtual IOMMU | `VIRT` |
| 856 | `VIRT_PASSTHROUGH` | Device passthrough | `VIRT` |
| 857 | `VIRT_MEDIATION` | Mediated devices | `VIRT` |
| 858 | `VIRT_GPU` | Virtual GPU | `VIRT` |
| 859 | `VIRT_NETWORK` | Virtual network | `VIRT` |
| 860 | `VIRT_STORAGE` | Virtual storage | `VIRT` |
| 861 | `VIRT_INPUT` | Virtual input | `VIRT` |
| 862 | `VIRT_OUTPUT` | Virtual output | `VIRT` |
| 863 | `VIRT_DEBUG` | Virtual debugging | `VIRT` |
| 864 | `VIRT_PARAVIRT` | Paravirtualization | `VIRT` |
| 865 | `VIRT_CONFIDENTIAL` | Confidential computing | `VIRT` |
| 866 | `ROBOTICS` | Robotics interfaces | `—` |
| 867 | `ROBOT_MOTOR` | Robot motor control | `—` |
| 868 | `ROBOT_SERVO` | Robot servos | `—` |
| 869 | `ROBOT_ACTUATOR` | Robot actuators | `—` |
| 870 | `ROBOT_SENSOR` | Robot sensors | `—` |
| 871 | `ROBOT_ARM` | Robot arms | `—` |
| 872 | `ROBOT_GRIPPER` | Grippers | `—` |
| 873 | `ROBOT_MOTION` | Motion control | `—` |
| 874 | `ROBOT_NAVIGATION` | Navigation | `—` |
| 875 | `ROBOT_LOCALIZATION` | Localization hardware | `—` |
| 876 | `ROBOT_LIDAR` | Robot LiDAR | `—` |
| 877 | `ROBOT_RADAR` | Robot radar | `—` |
| 878 | `ROBOT_CAMERA` | Robot cameras | `—` |
| 879 | `ROBOT_IMU` | Robot IMUs | `—` |
| 880 | `ROBOT_FORCE` | Force feedback | `—` |
| 881 | `ROBOT_HAPTIC` | Robot haptics | `—` |
| 882 | `INDUSTRIAL` | Industrial devices | `—` |
| 883 | `INDUSTRIAL_PLC` | PLCs | `INDUSTRIAL` |
| 884 | `INDUSTRIAL_DCS` | Distributed control | `INDUSTRIAL` |
| 885 | `INDUSTRIAL_SCADA` | SCADA hardware | `INDUSTRIAL` |
| 886 | `INDUSTRIAL_FIELD_BUS` | Fieldbus | `INDUSTRIAL` |
| 887 | `INDUSTRIAL_MODBUS` | Modbus | `INDUSTRIAL` |
| 888 | `INDUSTRIAL_PROFINET` | PROFINET | `INDUSTRIAL` |
| 889 | `INDUSTRIAL_ETHERCAT` | EtherCAT | `INDUSTRIAL` |
| 890 | `INDUSTRIAL_CANOPEN` | CANopen | `INDUSTRIAL` |
| 891 | `INDUSTRIAL_PROFIBUS` | PROFIBUS | `INDUSTRIAL` |
| 892 | `INDUSTRIAL_OPC` | OPC interfaces | `INDUSTRIAL` |
| 893 | `INDUSTRIAL_IO` | Industrial I/O | `INDUSTRIAL` |
| 894 | `INDUSTRIAL_CONTROL` | Industrial controllers | `INDUSTRIAL` |
| 895 | `INDUSTRIAL_SAFETY` | Safety controllers | `INDUSTRIAL` |
| 896 | `INDUSTRIAL_MOTION` | Motion control | `INDUSTRIAL` |
| 897 | `INDUSTRIAL_DRIVE` | Drives | `INDUSTRIAL` |
| 898 | `INDUSTRIAL_INVERTER` | Industrial inverters | `INDUSTRIAL` |
| 899 | `INDUSTRIAL_METER` | Industrial meters | `INDUSTRIAL` |
| 900 | `INDUSTRIAL_ANALOG` | Analog instrumentation | `INDUSTRIAL` |
| 901 | `INDUSTRIAL_DIGITAL` | Digital instrumentation | `INDUSTRIAL` |
| 902 | `INDUSTRIAL_COUNTER` | Counters | `INDUSTRIAL` |
| 903 | `INDUSTRIAL_TIMER` | Industrial timers | `INDUSTRIAL` |
| 904 | `INDUSTRIAL_GATEWAY` | Gateways | `INDUSTRIAL` |
| 905 | `INDUSTRIAL_REMOTE_IO` | Remote I/O | `INDUSTRIAL` |
| 906 | `AUTO` | Automotive hardware | `—` |
| 907 | `AUTO_ECU` | ECUs | `AUTO` |
| 908 | `AUTO_CAN` | Automotive CAN | `AUTO` |
| 909 | `AUTO_CANFD` | Automotive CAN FD | `AUTO` |
| 910 | `AUTO_LIN` | Automotive LIN | `AUTO` |
| 911 | `AUTO_FLEXRAY` | FlexRay | `AUTO` |
| 912 | `AUTO_ETHERNET` | Automotive Ethernet | `AUTO` |
| 913 | `AUTO_MOST` | MOST | `AUTO` |
| 914 | `AUTO_DIAGNOSTICS` | Diagnostic interfaces | `AUTO` |
| 915 | `AUTO_OBD` | OBD | `AUTO` |
| 916 | `AUTO_OBD2` | OBD-II | `AUTO` |
| 917 | `AUTO_TELEMATICS` | Telematics | `AUTO` |
| 918 | `AUTO_GPS` | Automotive GNSS | `AUTO` |
| 919 | `AUTO_RADAR` | Automotive radar | `AUTO` |
| 920 | `AUTO_LIDAR` | Automotive LiDAR | `AUTO` |
| 921 | `AUTO_CAMERA` | Automotive cameras | `AUTO` |
| 922 | `AUTO_ULTRASONIC` | Ultrasonic parking sensors | `AUTO` |
| 923 | `AUTO_BMS` | Vehicle battery management | `AUTO` |
| 924 | `AUTO_CHARGING` | EV charging | `AUTO` |
| 925 | `AUTO_POWERTRAIN` | Powertrain interfaces | `AUTO` |
| 926 | `AUTO_BODY` | Body control | `AUTO` |
| 927 | `AUTO_INFOTAINMENT` | Infotainment | `AUTO` |
| 928 | `AUTO_AUDIO` | Automotive audio | `AUTO` |
| 929 | `AUTO_DISPLAY` | Automotive displays | `AUTO` |
| 930 | `AUTO_HMI` | Automotive HMI | `AUTO` |
| 931 | `AUTO_SAFETY` | Safety systems | `AUTO` |
| 932 | `AUTO_ADAS` | ADAS hardware | `AUTO` |
| 933 | `AUTO_V2X` | Vehicle-to-everything | `AUTO` |
| 934 | `AUTO_V2V` | Vehicle-to-vehicle | `AUTO` |
| 935 | `AUTO_V2I` | Vehicle-to-infrastructure | `AUTO` |
| 936 | `AUTO_V2P` | Vehicle-to-pedestrian | `AUTO` |
| 937 | `AUTO_V2N` | Vehicle-to-network | `AUTO` |
| 938 | `AUTO_TIRE` | Tire pressure systems | `AUTO` |
| 939 | `AUTO_TPMS` | TPMS | `AUTO` |
| 940 | `AUTO_GATEWAY` | Automotive gateways | `AUTO` |
| 941 | `AUTO_SECURE` | Automotive security | `AUTO` |
| 942 | `AUTO_KEY` | Automotive key systems | `AUTO` |
| 943 | `AUTO_IMMOBILIZER` | Immobilizers | `AUTO` |
| 944 | `AUTO_SEAT` | Seat controls | `AUTO` |
| 945 | `AUTO_CLIMATE` | Climate controls | `AUTO` |
| 946 | `AUTO_LIGHTING` | Automotive lighting | `AUTO` |
| 947 | `AUTO_MOTOR` | Automotive motor controllers | `AUTO` |
| 948 | `MOBILE` | Mobile hardware | `—` |
| 949 | `MOBILE_MODEM` | Mobile modems | `MOBILE` |
| 950 | `MOBILE_RF` | RF frontends | `MOBILE` |
| 951 | `MOBILE_SIM` | SIM interfaces | `MOBILE` |
| 952 | `MOBILE_ESIM` | eSIM | `MOBILE` |
| 953 | `MOBILE_UICC` | UICC | `MOBILE` |
| 954 | `MOBILE_DISPLAY` | Mobile displays | `MOBILE` |
| 955 | `MOBILE_TOUCH` | Mobile touch | `MOBILE` |
| 956 | `MOBILE_CAMERA` | Mobile cameras | `MOBILE` |
| 957 | `MOBILE_AUDIO` | Mobile audio | `MOBILE` |
| 958 | `MOBILE_SENSOR` | Mobile sensors | `MOBILE` |
| 959 | `MOBILE_POWER` | Mobile power | `MOBILE` |
| 960 | `MOBILE_CHARGING` | Mobile charging | `MOBILE` |
| 961 | `MOBILE_THERMAL` | Mobile thermal | `MOBILE` |
| 962 | `MOBILE_VIBRATOR` | Vibrator controllers | `MOBILE` |
| 963 | `MOBILE_BUTTON` | Mobile buttons | `MOBILE` |
| 964 | `MOBILE_FINGERPRINT` | Fingerprint hardware | `MOBILE` |
| 965 | `MOBILE_FACE` | Face authentication hardware | `MOBILE` |
| 966 | `MOBILE_NFC` | Mobile NFC | `MOBILE` |
| 967 | `MOBILE_UWB` | Mobile UWB | `MOBILE` |
| 968 | `MOBILE_WIRELESS` | Mobile wireless | `MOBILE` |
| 969 | `MOBILE_ANTENNA` | Antenna control | `MOBILE` |
| 970 | `MOBILE_RF_SWITCH` | RF switches | `MOBILE_RF` |
| 971 | `MOBILE_COEXISTENCE` | Wireless coexistence | `MOBILE` |
| 972 | `WEARABLE` | Wearable hardware | `—` |
| 973 | `WEARABLE_WATCH` | Smartwatch | `WEARABLE` |
| 974 | `WEARABLE_HEALTH` | Health sensors | `WEARABLE` |
| 975 | `WEARABLE_DISPLAY` | Wearable displays | `WEARABLE` |
| 976 | `WEARABLE_AUDIO` | Wearable audio | `WEARABLE` |
| 977 | `WEARABLE_HAPTIC` | Wearable haptics | `WEARABLE` |
| 978 | `WEARABLE_BATTERY` | Wearable power | `WEARABLE` |
| 979 | `WEARABLE_BIO` | Wearable biometric devices | `WEARABLE` |
| 980 | `EMBEDDED` | Embedded hardware | `—` |
| 981 | `EMBEDDED_CONTROLLER` | Embedded controllers | `EMBEDDED` |
| 982 | `EMBEDDED_DISPLAY` | Embedded displays | `EMBEDDED` |
| 983 | `EMBEDDED_SENSOR` | Embedded sensors | `EMBEDDED` |
| 984 | `EMBEDDED_STORAGE` | Embedded storage | `EMBEDDED` |
| 985 | `EMBEDDED_NETWORK` | Embedded networking | `EMBEDDED` |
| 986 | `EMBEDDED_POWER` | Embedded power | `EMBEDDED` |
| 987 | `EMBEDDED_FIRMWARE` | Embedded firmware interfaces | `EMBEDDED` |
| 988 | `EMBEDDED_DEBUG` | Embedded debug | `EMBEDDED` |
| 989 | `EMBEDDED_BOOT` | Embedded boot hardware | `EMBEDDED` |
| 990 | `PRINTER` | Printer devices | `—` |
| 991 | `PRINTER_USB` | USB printers | `PRINTER` |
| 992 | `PRINTER_NETWORK` | Network printers | `PRINTER` |
| 993 | `PRINTER_SERIAL` | Serial printers | `PRINTER` |
| 994 | `PRINTER_PARALLEL` | Parallel printers | `PRINTER` |
| 995 | `PRINTER_RAW` | Raw printer interfaces | `PRINTER` |
| 996 | `PRINTER_PCL` | PCL devices | `PRINTER` |
| 997 | `PRINTER_POSTSCRIPT` | PostScript devices | `PRINTER` |
| 998 | `PRINTER_LABEL` | Label printers | `PRINTER` |
| 999 | `PRINTER_THERMAL` | Thermal printers | `PRINTER` |
| 1000 | `PRINTER_3D` | 3D printers | `PRINTER` |
| 1001 | `SCANNER` | Scanner devices | `—` |
| 1002 | `SCANNER_USB` | USB scanners | `SCANNER` |
| 1003 | `SCANNER_NETWORK` | Network scanners | `SCANNER` |
| 1004 | `SCANNER_DOCUMENT` | Document scanners | `SCANNER` |
| 1005 | `SCANNER_FLATBED` | Flatbed scanners | `SCANNER` |
| 1006 | `SCANNER_BARCODE` | Barcode scanners | `SCANNER` |
| 1007 | `SCANNER_QR` | QR scanners | `SCANNER` |
| 1008 | `SCANNER_OCR` | OCR hardware | `SCANNER` |
| 1009 | `SMARTCARD` | Smartcard devices | `—` |
| 1010 | `SMARTCARD_READER` | Smartcard readers | `SMARTCARD` |
| 1011 | `SMARTCARD_NFC` | NFC smartcards | `SMARTCARD` |
| 1012 | `SMARTCARD_CONTACT` | Contact smartcards | `SMARTCARD` |
| 1013 | `SMARTCARD_CONTACTLESS` | Contactless smartcards | `SMARTCARD` |
| 1014 | `OFFICE_PERIPHERAL` | Office peripherals | `—` |
| 1015 | `OFFICE_DOCK` | Office docks | `—` |
| 1016 | `OFFICE_KVM` | Office KVM | `—` |
| 1017 | `OFFICE_PRESENTATION` | Presentation devices | `—` |
| 1018 | `OFFICE_CONF` | Conference devices | `—` |
| 1019 | `REMOVABLE` | Removable media | `—` |
| 1020 | `REMOVABLE_FLASH` | Flash media | `REMOVABLE` |
| 1021 | `REMOVABLE_USB` | USB removable media | `REMOVABLE` |
| 1022 | `REMOVABLE_SD` | SD media | `REMOVABLE` |
| 1023 | `REMOVABLE_MMC` | MMC media | `REMOVABLE` |
| 1024 | `REMOVABLE_CF` | CompactFlash | `REMOVABLE` |
| 1025 | `REMOVABLE_MS` | Memory Stick | `REMOVABLE` |
| 1026 | `REMOVABLE_XD` | xD media | `REMOVABLE` |
| 1027 | `REMOVABLE_OPTICAL` | Removable optical media | `REMOVABLE` |
| 1028 | `REMOVABLE_TAPE` | Removable tape | `REMOVABLE` |
| 1029 | `REMOVABLE_HOTPLUG` | Hotplug media | `REMOVABLE` |
| 1030 | `REMOVABLE_ENCLOSURE` | Removable enclosures | `REMOVABLE` |
| 1031 | `REMOVABLE_CARD_READER` | Card readers | `REMOVABLE` |
| 1032 | `REMOVABLE_SECURITY` | Removable media security | `REMOVABLE` |
| 1033 | `COMMUNICATIONS` | Communications hardware | `—` |
| 1034 | `COMM_MODEM` | Modems | `—` |
| 1035 | `COMM_DSL` | DSL | `—` |
| 1036 | `COMM_CABLE` | Cable modems | `—` |
| 1037 | `COMM_SATELLITE` | Satellite communications | `—` |
| 1038 | `COMM_RADIO` | Radio interfaces | `—` |
| 1039 | `COMM_RF` | RF devices | `—` |
| 1040 | `COMM_TRANSCEIVER` | Transceivers | `—` |
| 1041 | `COMM_OPTICAL` | Optical communications | `—` |
| 1042 | `COMM_FIBER` | Fiber interfaces | `—` |
| 1043 | `COMM_SFP` | SFP | `—` |
| 1044 | `COMM_QSFP` | QSFP | `—` |
| 1045 | `COMM_SWITCH` | Switch ASICs | `—` |
| 1046 | `COMM_ROUTER` | Router ASICs | `—` |
| 1047 | `COMM_PACKET` | Packet processing | `—` |
| 1048 | `COMM_ACCELERATOR` | Communications accelerators | `—` |
| 1049 | `COMM_BASEBAND` | Baseband | `—` |
| 1050 | `COMM_RF_FRONTEND` | RF frontend | `COMM_RF` |
| 1051 | `COMM_ANTENNA` | Antenna systems | `—` |
| 1052 | `COMM_SIGNAL` | Signal processing | `—` |
| 1053 | `COMM_SDR` | Software-defined radio | `—` |
| 1054 | `COMM_DAB` | Digital radio | `—` |
| 1055 | `COMM_FM` | FM radio | `—` |
| 1056 | `COMM_AM` | AM radio | `—` |
| 1057 | `COMM_TV` | TV tuners | `—` |
| 1058 | `COMM_DVB` | DVB | `—` |
| 1059 | `COMM_ATSC` | ATSC | `—` |
| 1060 | `COMM_ISDB` | ISDB | `—` |
| 1061 | `COMM_DEMODULATOR` | Demodulators | `—` |
| 1062 | `COMM_TUNER` | Tuners | `—` |
| 1063 | `COMM_BROADCAST` | Broadcast interfaces | `—` |
| 1064 | `DEBUG` | Debug devices | `—` |
| 1065 | `DEBUG_JTAG` | JTAG | `DEBUG` |
| 1066 | `DEBUG_SWD` | SWD | `DEBUG` |
| 1067 | `DEBUG_TRACE` | Trace interfaces | `DEBUG` |
| 1068 | `DEBUG_ETM` | Embedded Trace Macrocell | `DEBUG` |
| 1069 | `DEBUG_ETE` | Embedded Trace Extension | `DEBUG` |
| 1070 | `DEBUG_ITM` | Instrumentation Trace Macrocell | `DEBUG` |
| 1071 | `DEBUG_DWT` | Data Watchpoint and Trace | `DEBUG` |
| 1072 | `DEBUG_PROBE` | Debug probes | `DEBUG` |
| 1073 | `DEBUG_UART` | Debug UART | `DEBUG` |
| 1074 | `DEBUG_USB` | USB debugging | `DEBUG` |
| 1075 | `DEBUG_PCIE` | PCIe debugging | `DEBUG` |
| 1076 | `DEBUG_POST` | POST interfaces | `DEBUG` |
| 1077 | `DEBUG_LED` | Debug indicators | `DEBUG` |
| 1078 | `DEBUG_DISPLAY` | Debug displays | `DEBUG` |
| 1079 | `DEBUG_CONSOLE` | Debug consoles | `DEBUG` |
| 1080 | `DEBUG_PROFILER` | Profiling hardware | `DEBUG` |
| 1081 | `DEBUG_COUNTER` | Performance counters | `DEBUG` |
| 1082 | `DEBUG_ANALYZER` | Hardware analyzers | `DEBUG` |
| 1083 | `DEBUG_LOGGER` | Hardware loggers | `DEBUG` |
| 1084 | `DEBUG_TEST` | Hardware test interfaces | `DEBUG` |
| 1085 | `DEBUG_BOUNDARY_SCAN` | Boundary scan | `DEBUG` |
| 1086 | `DEBUG_BIST` | Built-in self-test | `DEBUG` |
| 1087 | `DEBUG_DIAGNOSTICS` | Diagnostic hardware | `DEBUG` |
| 1088 | `DEBUG_FAULT` | Fault-injection test interfaces | `DEBUG` |
| 1089 | `DEBUG_VIRTUAL` | Virtual debugging | `DEBUG` |
| 1090 | `LEGACY` | Legacy hardware | `—` |
| 1091 | `LEGACY_ISA` | ISA | `LEGACY` |
| 1092 | `LEGACY_EISA` | EISA | `LEGACY` |
| 1093 | `LEGACY_MCA` | MCA | `LEGACY` |
| 1094 | `LEGACY_VLB` | VLB | `LEGACY` |
| 1095 | `LEGACY_PCMCIA` | PCMCIA | `LEGACY` |
| 1096 | `LEGACY_PS2` | PS/2 | `LEGACY` |
| 1097 | `LEGACY_LPT` | Parallel port | `LEGACY` |
| 1098 | `LEGACY_GAMEPORT` | Gameport | `LEGACY` |
| 1099 | `LEGACY_FDC` | Floppy controller | `LEGACY` |
| 1100 | `LEGACY_PIC` | Legacy PIC | `LEGACY` |
| 1101 | `LEGACY_PIT` | Legacy PIT | `LEGACY` |
| 1102 | `LEGACY_VGA` | VGA | `LEGACY` |
| 1103 | `LEGACY_BIOS` | Legacy BIOS interfaces | `LEGACY` |
| 1104 | `LEGACY_SERIAL` | Legacy serial | `LEGACY` |
| 1105 | `LEGACY_PARALLEL` | Legacy parallel | `LEGACY` |
| 1106 | `LEGACY_AUDIO` | Legacy audio | `LEGACY` |
| 1107 | `LEGACY_STORAGE` | Legacy storage | `LEGACY` |
| 1108 | `LEGACY_NETWORK` | Legacy networking | `LEGACY` |
| 1109 | `MISC` | Miscellaneous hardware | `—` |
| 1110 | `MISC_VENDOR` | Vendor-specific devices | `MISC` |
| 1111 | `MISC_UNKNOWN` | Unknown but identified devices | `MISC` |
| 1112 | `MISC_BRIDGE` | Miscellaneous bridges | `MISC` |
| 1113 | `MISC_ADAPTER` | Miscellaneous adapters | `MISC` |
| 1114 | `MISC_CONVERTER` | Miscellaneous converters | `MISC` |
| 1115 | `MISC_MUX` | Miscellaneous multiplexers | `MISC` |
| 1116 | `MISC_EXPANDER` | Miscellaneous expanders | `MISC` |
| 1117 | `MISC_CONTROLLER` | Miscellaneous controllers | `MISC` |
| 1118 | `MISC_COPROCESSOR` | Coprocessors | `MISC` |
| 1119 | `MISC_ACCELERATOR` | Miscellaneous accelerators | `MISC` |
| 1120 | `MISC_VIRTUAL` | Miscellaneous virtual devices | `MISC` |
| 1121 | `MISC_PLATFORM` | Miscellaneous platform devices | `MISC` |
| 1122 | `MISC_EXPERIMENTAL` | Experimental device classes | `MISC` |
