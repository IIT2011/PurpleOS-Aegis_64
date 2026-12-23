#!/usr/bin/env python3
"""APDRVB driver category registry (single source of truth).

IDs are stable numeric assignments in registry order (starting at 1;
0 = invalid/unknown). Parent = longest existing ID prefix before the
final '_' component (e.g. CPU_X86_64 -> CPU_X86 -> CPU). Ranges:
1..=0xEFFF standard (this registry), 0xF000..=0xFFFF vendor-private
(never assigned by the standard registry; builders may use them for
out-of-tree categories without a kernel rebuild).
Unknown IDs at load time: warn + continue on member metadata.
Registry version 1.
"""

REGISTRY_VERSION = 1

REGISTRY_TEXT = """
CPU|General processor
CPU_X86|x86 processors
CPU_X86_64|x86-64 processors
CPU_ARM|ARM processors
CPU_ARM64|AArch64 processors
CPU_RISCV|RISC-V processors
CPU_POWER_ARCH|POWER processors
CPU_MIPS|MIPS processors
CPU_VENDOR_INTEL|Intel CPU-specific functionality
CPU_VENDOR_AMD|AMD CPU-specific functionality
CPU_VENDOR_ARM|Arm vendor/platform extensions
CPU_VENDOR_QUALCOMM|Qualcomm processor platforms
CPU_VENDOR_APPLE|Apple processor platforms
CPU_VENDOR_SAMSUNG|Samsung processor platforms
CPU_VENDOR_MEDIATEK|MediaTek processor platforms
CPU_VENDOR_NVIDIA|NVIDIA CPU platforms
CPU_VENDOR_BROADCOM|Broadcom processor platforms
CPU_VENDOR_IBM|IBM processor platforms
CPU_VENDOR_HUAWEI|Huawei processor platforms
CPU_VENDOR_LOONGSON|Loongson processors
CPU_VENDOR_SIFIVE|SiFive processors
CPU_VENDOR_TENSTORRENT|Tenstorrent processors
CPU_MICROCODE|Processor microcode support
CPU_FEATURES|CPU feature discovery
CPU_TOPOLOGY|Processor topology
CPU_CACHE|CPU cache management
CPU_FREQ|Frequency and performance control
CPU_IDLE|Processor idle states
CPU_POWER_MGMT|CPU power management
CPU_THERMAL|Processor thermal controls
CPU_RAS|Reliability, availability, serviceability
CPU_MCE|Machine-check handling
CPU_APIC|APIC-specific functionality
CPU_SMP|Multiprocessor coordination
CPU_HYPERVISOR|CPU virtualization support
CPU_ACCELERATOR|General compute acceleration
NPU|Neural processing units
DSP|Digital signal processors
TPU|Tensor processing accelerators
FPGA|FPGA compute support
ASIC_ACCELERATOR|Specialized ASIC accelerators
CRYPTO_ACCELERATOR|Cryptographic acceleration
COMPRESSION_ACCELERATOR|Hardware compression
VIDEO_ACCELERATOR|Video processing accelerators
GPU|General graphics processors
GPU_INTEL|Intel graphics
GPU_AMD|AMD graphics
GPU_NVIDIA|NVIDIA graphics
GPU_ARM|Arm graphics
GPU_QUALCOMM|Qualcomm graphics
GPU_MEDIATEK|MediaTek graphics
GPU_IMAGINATION|Imagination graphics
GPU_BROADCOM|Broadcom graphics
GPU_VIRTIO|VirtIO graphics
GPU_VIRTUAL|Virtual graphics
GPU_COMPUTE|GPU compute
GPU_RENDER|Rendering
GPU_MEMORY|Graphics memory management
GPU_FIRMWARE|GPU firmware interfaces
GPU_DISPLAY_ENGINE|GPU display engines
GPU_POWER|GPU power management
GPU_THERMAL|GPU thermal management
GPU_PROFILING|GPU performance interfaces
DISPLAY|Display controllers
DISPLAY_ENGINE|Display engines
DISPLAY_OUTPUT|Display output control
DISPLAY_EDID|Display identification
DISPLAY_DP|DisplayPort
DISPLAY_HDMI|HDMI
DISPLAY_DVI|DVI
DISPLAY_VGA|VGA
DISPLAY_LVDS|LVDS
DISPLAY_EDP|Embedded DisplayPort
DISPLAY_MIPI_DSI|MIPI DSI
DISPLAY_USB_C|USB-C display integration
DISPLAY_TV|Television output
DISPLAY_HDR|HDR capability handling
DISPLAY_COLOR|Color management hardware
DISPLAY_BACKLIGHT|Backlight control
DISPLAY_PANEL|Internal panels
DISPLAY_BRIDGE|Display bridges
DISPLAY_CONVERTER|Display converters
DISPLAY_SWITCH|Display switching
DISPLAY_MUX|Display multiplexers
DISPLAY_CAPTURE|Display capture hardware
DISPLAY_VIRTUAL|Virtual display devices
DISPLAY_WALL|Multi-display wall controllers
DISPLAY_KVM|KVM display integration
FRAMEBUFFER|Framebuffer devices
VR|Virtual reality display devices
AR|Augmented reality display devices
HOLOGRAPHIC_DISPLAY|Holographic display systems
RAM|General memory subsystem
RAM_CONTROLLER|Memory controllers
RAM_DDR|DDR memory
RAM_DDR2|DDR2
RAM_DDR3|DDR3
RAM_DDR4|DDR4
RAM_DDR5|DDR5
RAM_LPDDR|Low-power DDR
RAM_HBM|High-bandwidth memory
RAM_GDDR|Graphics memory
RAM_SDRAM|SDRAM
RAM_SRAM|SRAM
RAM_NVRAM|Nonvolatile RAM
RAM_PERSISTENT|Persistent memory
RAM_ECC|ECC memory
RAM_RAS|Memory reliability
RAM_TOPOLOGY|Memory topology
RAM_NUMA|NUMA memory
RAM_HOTPLUG|Memory hotplug
RAM_CXL|CXL memory
RAM_FABRIC|Memory fabric
RAM_INTERLEAVE|Memory interleaving
RAM_SCRUB|Memory scrubbing
RAM_POISON|Memory error/poison handling
RAM_TRAINING|Memory training interfaces
RAM_POWER|Memory power management
RAM_THERMAL|Memory thermal monitoring
RAM_SECURITY|Memory security interfaces
RAM_ENCRYPTION|Memory encryption
RAM_COMPRESSION|Memory compression accelerators
RAM_CACHE|Memory cache controllers
RAM_BUFFER|Memory buffer devices
RAM_REGISTERED|Registered memory interfaces
RAM_UNBUFFERED|Unbuffered memory interfaces
RAM_DIMM|DIMM-specific interfaces
RAM_SPD|Memory SPD interfaces
STORAGE|General storage
STORAGE_CONTROLLER|Storage controllers
STORAGE_SATA|SATA
STORAGE_PATA|Parallel ATA
STORAGE_AHCI|AHCI
STORAGE_NVME|NVMe
STORAGE_SCSI|SCSI
STORAGE_SAS|Serial Attached SCSI
STORAGE_ATA|ATA
STORAGE_IDE|IDE
STORAGE_USB|USB storage
STORAGE_UASP|USB Attached SCSI
STORAGE_SD|SD storage
STORAGE_MMC|MMC
STORAGE_EMMC|eMMC
STORAGE_UFS|Universal Flash Storage
STORAGE_CF|CompactFlash
STORAGE_XD|xD storage
STORAGE_FLOPPY|Floppy controllers
STORAGE_OPTICAL|Optical drives
STORAGE_CDROM|CD-ROM
STORAGE_DVD|DVD
STORAGE_BLURAY|Blu-ray
STORAGE_TAPE|Tape storage
STORAGE_RAID|RAID controllers
STORAGE_HBA|Host bus adapters
STORAGE_FC|Fibre Channel
STORAGE_FCOE|Fibre Channel over Ethernet
STORAGE_NVME_FABRICS|NVMe fabrics
STORAGE_CXL|CXL storage
STORAGE_PMEM|Persistent memory storage
STORAGE_ZONED|Zoned storage
STORAGE_SMART|SMART interfaces
STORAGE_ENCLOSURE|Storage enclosures
STORAGE_BACKPLANE|Storage backplanes
STORAGE_EXPANDER|Storage expanders
STORAGE_MULTIPATH|Multipath interfaces
STORAGE_VIRTUAL|Virtual storage
STORAGE_VIRTIO|VirtIO storage
STORAGE_VMD|Intel VMD
STORAGE_BIOS|BIOS storage interfaces
STORAGE_UEFI|UEFI storage interfaces
STORAGE_FIRMWARE|Storage firmware management
STORAGE_POWER|Storage power management
STORAGE_HOTPLUG|Storage hotplug
STORAGE_SECURITY|Storage security interfaces
FS|General filesystem drivers
FS_BLOCK|Block-backed filesystems
FS_RAM|RAM filesystems
FS_NETWORK|Network filesystems
FS_OPTICAL|Optical filesystems
FS_FAT|FAT
FS_EXFAT|exFAT
FS_NTFS|NTFS
FS_EXT2|ext2
FS_EXT3|ext3
FS_EXT4|ext4
FS_XFS|XFS
FS_BTRFS|Btrfs
FS_ZFS|ZFS
FS_UDF|UDF
FS_ISO9660|ISO 9660
FS_CDFS|CD filesystems
FS_APFS|APFS
FS_HFS|HFS
FS_HFSPLUS|HFS+
FS_F2FS|F2FS
FS_JFS|JFS
FS_REISERFS|ReiserFS
FS_MINIX|Minix filesystem
FS_UFS|UFS
FS_CRAMFS|CramFS
FS_SQUASHFS|SquashFS
FS_EROFS|EROFS
FS_ROMFS|ROMFS
FS_PSTORE|Persistent store
FS_OVERLAY|Overlay filesystem
FS_UNION|Union filesystem
FS_SNAPSHOT|Snapshot filesystem integration
FS_ENCRYPTED|Encrypted filesystem integration
FS_COMPRESSED|Compressed filesystem integration
FS_FUSE|Userspace filesystem interfaces
FS_9P|Plan 9 filesystem
FS_NFS|NFS
FS_SMB|SMB/CIFS
FS_CIFS|CIFS
FS_AFS|AFS
FS_WEBDAV|WebDAV
FS_OBJECT|Object storage interfaces
FS_DISTRIBUTED|Distributed filesystem interfaces
FS_VIRTUAL|Virtual filesystem drivers
FS_PSEUDO|Pseudo-filesystems
FS_PROC|Process filesystem
FS_SYS|System filesystem
FS_DEV|Device filesystem
FS_TMP|Temporary filesystem
PORTS|Ports, connectors and high-speed serial buses
PORTS_USB|USB ports
PORTS_USB_C|USB-C ports
PORTS_USB4|USB4 ports
PORTS_THUNDERBOLT|Thunderbolt ports
PORTS_THUNDERBOLT_1|Thunderbolt 1
PORTS_THUNDERBOLT_2|Thunderbolt 2
PORTS_THUNDERBOLT_3|Thunderbolt 3
PORTS_THUNDERBOLT_4|Thunderbolt 4
PORTS_THUNDERBOLT_5|Thunderbolt 5
"""
REGISTRY_TEXT += """
NETWORK|General networking
NETWORK_CONTROLLER|Network controllers
NETWORK_ETHERNET|Ethernet
NETWORK_WIFI|Wi-Fi
NETWORK_WLAN|Wireless LAN
NETWORK_BLUETOOTH|Bluetooth networking
NETWORK_CELLULAR|Cellular networking
NETWORK_MODEM|Modems
NETWORK_5G|5G
NETWORK_4G|4G/LTE
NETWORK_3G|3G
NETWORK_2G|2G
NETWORK_NR|5G NR
NETWORK_LTE|LTE
NETWORK_GSM|GSM
NETWORK_CDMA|CDMA
NETWORK_WIMAX|WiMAX
NETWORK_ZIGBEE|Zigbee networking
NETWORK_THREAD|Thread
NETWORK_MATTER|Matter networking
NETWORK_ZWAVE|Z-Wave
NETWORK_LORA|LoRa
NETWORK_LORAWAN|LoRaWAN
NETWORK_NFC|NFC networking
NETWORK_UWB|UWB networking
NETWORK_IR|Infrared networking
NETWORK_FIBER|Fiber network interfaces
NETWORK_OPTICAL|Optical networking
NETWORK_FC|Fibre Channel networking
NETWORK_INFINIBAND|InfiniBand
NETWORK_RDMA|RDMA
NETWORK_ROCE|RoCE
NETWORK_IWARP|iWARP
NETWORK_DPU|DPU networking
NETWORK_SMARTNIC|SmartNIC
NETWORK_VIRTUAL|Virtual network devices
NETWORK_VIRTIO|VirtIO networking
NETWORK_LOOPBACK|Loopback
NETWORK_TUN|TUN
NETWORK_TAP|TAP
NETWORK_BRIDGE|Network bridge devices
NETWORK_SWITCH|Network switch devices
NETWORK_ROUTER|Router hardware
NETWORK_PHY|PHY devices
NETWORK_MAC|MAC devices
NETWORK_SFP|SFP interfaces
NETWORK_QSFP|QSFP interfaces
NETWORK_PON|Passive optical networking
NETWORK_GPON|GPON
NETWORK_EPON|EPON
NETWORK_DOCSIS|DOCSIS
NETWORK_POWERLINE|Powerline networking
NETWORK_AVB|Audio Video Bridging
NETWORK_TSN|Time-Sensitive Networking
NETWORK_CAN|CAN networking
NETWORK_CANFD|CAN FD
NETWORK_LIN|LIN bus networking
NETWORK_FLEXRAY|FlexRay
NETWORK_AUTOMOTIVE_ETH|Automotive Ethernet
NETWORK_MESH|Mesh networking
NETWORK_OFFLOAD|Network offload engines
NETWORK_PACKET_ACCEL|Packet acceleration
NETWORK_SECURITY|Network security hardware
NETWORK_FIREWALL|Firewall hardware
NETWORK_FILTER|Network filtering devices
USB|General USB
USB_HOST|USB host controllers
USB_DEVICE|USB device controllers
USB_XHCI|xHCI
USB_EHCI|EHCI
USB_OHCI|OHCI
USB_UHCI|UHCI
USB_USB1|USB 1.x
USB_USB2|USB 2.0
USB_USB3|USB 3.x
USB_USB4|USB4
USB_TYPEC|USB Type-C
USB_PD|USB Power Delivery
USB_ALT_MODE|USB alternate modes
USB_HUB|USB hubs
USB_DOCK|USB docks
USB_STORAGE|USB mass storage
USB_AUDIO|USB audio
USB_VIDEO|USB video
USB_HID|USB HID
USB_SERIAL|USB serial
USB_PRINTER|USB printers
USB_NETWORK|USB networking
USB_DEBUG|USB debug interfaces
USB_SECURITY|USB security devices
USB_CHARGER|USB charging devices
USB_ACCESSORY|USB accessories
USB_RETIMER|USB retimers
USB_MUX|USB multiplexers
USB_BRIDGE|USB bridges
USB4_ROUTER|USB4 routers
USB_THUNDERBOLT|Thunderbolt
USB_THUNDERBOLT3|Thunderbolt 3
USB_THUNDERBOLT4|Thunderbolt 4
USB_THUNDERBOLT5|Thunderbolt 5
BUS|General bus infrastructure
BUS_PCI|PCI
BUS_PCIE|PCI Express
BUS_PCI_X|PCI-X
BUS_AGP|AGP
BUS_CXL|Compute Express Link
BUS_THUNDERBOLT|Thunderbolt
BUS_HYPERTRANSPORT|HyperTransport
BUS_QPI|Intel QPI
BUS_UPI|Intel UPI
BUS_INFINITY_FABRIC|AMD Infinity Fabric
BUS_AMBA|AMBA
BUS_AXI|AXI
BUS_AHB|AHB
BUS_APB|APB
BUS_WISHBONE|Wishbone
BUS_OPENCORES|OpenCores interconnect
BUS_VME|VME
BUS_CAMAC|CAMAC
BUS_PCCARD|PC Card
BUS_CARDBUS|CardBus
BUS_EXPRESSCARD|ExpressCard
BUS_MXM|MXM
BUS_MINIPCIE|Mini PCIe
BUS_M2|M.2
BUS_OCULINK|OCuLink
BUS_SATA|SATA interconnect
BUS_SAS|SAS interconnect
BUS_FABRIC|General fabric
BUS_BRIDGE|Bus bridges
BUS_SWITCH|Bus switches
BUS_MUX|Bus multiplexers
BUS_RETIMER|Bus retimers
BUS_ENUMERATION|Bus enumeration
BUS_HOTPLUG|Bus hotplug
BUS_RESOURCE|Bus resource allocation
BUS_POWER|Bus power coordination
BUS_SECURITY|Bus security
BUS_VIRTUAL|Virtual buses
BUS_VIRTIO|VirtIO bus
BUS_PLATFORM|Platform bus
BUS_DEVICE_TREE|Device Tree bus integration
ME|Intel Management Engine
ME_INTEL|Intel ME
ME_AMT|Intel AMT
ME_HECI|Host Embedded Controller Interface
ME_SOL|Serial-over-LAN
ME_POWER|ME power integration
ME_SECURITY|ME security integration
ME_FIRMWARE|ME firmware interfaces
ME_STATUS|ME status and diagnostics
AMD_PSP|AMD Platform Security Processor
AMD_SMU|AMD System Management Unit
AMD_MP2|AMD Sensor Fusion Hub
PLATFORM_MANAGEMENT|General platform management
PLATFORM_BMC|Baseboard management controllers
PLATFORM_IPMI|IPMI
PLATFORM_REDFISH|Redfish interfaces
PLATFORM_DASH|DASH management
PLATFORM_MANAGEMENT_BUS|Management bus
PLATFORM_MANAGEMENT_NETWORK|Management networking
PLATFORM_MANAGEMENT_STORAGE|Management storage
PLATFORM_MANAGEMENT_POWER|Management power
PLATFORM_MANAGEMENT_THERMAL|Management thermal
INPUT|General input
INPUT_KEYBOARD|Keyboards
INPUT_MOUSE|Mice
INPUT_TOUCHPAD|Touchpads
INPUT_TOUCHSCREEN|Touchscreens
INPUT_TRACKBALL|Trackballs
INPUT_TRACKPOINT|Trackpoints
INPUT_STYLUS|Stylus
INPUT_PEN|Digital pens
INPUT_DIGITIZER|Digitizers
INPUT_TABLET|Graphics tablets
INPUT_GAMEPAD|Gamepads
INPUT_JOYSTICK|Joysticks
INPUT_FLIGHT_STICK|Flight sticks
INPUT_WHEEL|Steering wheels
INPUT_PEDALS|Pedals
INPUT_CONTROLLER|Controllers
INPUT_HID|HID
INPUT_HID_I2C|HID over I2C
INPUT_HID_SPI|HID over SPI
INPUT_HID_USB|HID over USB
INPUT_HID_BLUETOOTH|HID over Bluetooth
INPUT_BUTTON|Buttons
INPUT_SWITCH|Switches
INPUT_ENCODER|Encoders
INPUT_ROTARY|Rotary controls
INPUT_REMOTE|Remote controls
INPUT_IR|Infrared input
INPUT_NFC|NFC input
INPUT_FINGERPRINT|Fingerprint input
INPUT_BIOMETRIC|Biometric input interfaces
INPUT_GESTURE|Gesture input
INPUT_PROXIMITY|Proximity input
INPUT_MOTION|Motion input
INPUT_VR|VR controllers
INPUT_AR|AR controllers
INPUT_ACCESSIBILITY|Accessibility input
INPUT_BRAILLE|Braille input
INPUT_EYE_TRACKING|Eye tracking
INPUT_HEAD_TRACKING|Head tracking
INPUT_VOICE|Voice input devices
OUTPUT|General output
OUTPUT_PRINTER|Printers
OUTPUT_SCANNER|Scanners
OUTPUT_PLOTTER|Plotters
OUTPUT_PROJECTOR|Projectors
OUTPUT_HAPTIC|Haptic output
OUTPUT_VIBRATION|Vibration devices
OUTPUT_LED|LED indicators
OUTPUT_RGB|RGB lighting
OUTPUT_STATUS|Status indicators
OUTPUT_SIGNAGE|Digital signage
OUTPUT_BRAILLE|Braille output
OUTPUT_ACCESSIBILITY|Accessibility output
OUTPUT_SMARTCARD|Smartcard interfaces
OUTPUT_ACTUATOR|Actuators
OUTPUT_RELAY|Relay devices
OUTPUT_MOTOR|Motor controllers
OUTPUT_SERVO|Servo controllers
OUTPUT_LIGHTING|Lighting controllers
OUTPUT_FAN|Fan controllers
OUTPUT_PANEL|Output panels
OUTPUT_KVM|KVM output
OUTPUT_VIRTUAL|Virtual output
AUDIO|General audio
AUDIO_CONTROLLER|Audio controllers
AUDIO_CODEC|Audio codecs
AUDIO_DSP|Audio DSP
AUDIO_HDA|Intel High Definition Audio
AUDIO_AC97|AC97
AUDIO_I2S|I2S
AUDIO_TDM|TDM audio
AUDIO_PDM|PDM audio
AUDIO_SPDIF|S/PDIF
AUDIO_AES|AES audio
AUDIO_ADAT|ADAT
AUDIO_MIDI|MIDI
AUDIO_USB|USB audio
AUDIO_BLUETOOTH|Bluetooth audio
AUDIO_ANALOG|Analog audio
AUDIO_DIGITAL|Digital audio
AUDIO_INPUT|Audio input
AUDIO_OUTPUT|Audio output
AUDIO_MICROPHONE|Microphones
AUDIO_SPEAKER|Speakers
AUDIO_HEADPHONE|Headphones
AUDIO_AMPLIFIER|Amplifiers
AUDIO_DAC|DAC
AUDIO_ADC|ADC
AUDIO_MIXER|Mixers
AUDIO_INTERFACE|Audio interfaces
AUDIO_PRO|Professional audio
AUDIO_SURROUND|Surround audio
AUDIO_SPATIAL|Spatial audio hardware
AUDIO_VOICE|Voice processing
AUDIO_ECHO|Echo cancellation hardware
AUDIO_NOISE|Noise processing hardware
AUDIO_HAPTIC|Audio-haptic interfaces
AUDIO_VIRTUAL|Virtual audio
AUDIO_HDMI|HDMI audio
AUDIO_DISPLAYPORT|DisplayPort audio
AUDIO_FIRMWARE|Audio firmware interfaces
AUDIO_POWER|Audio power management
CAMERA|Cameras
CAMERA_USB|USB cameras
CAMERA_MIPI|MIPI cameras
CAMERA_CSI|CSI cameras
CAMERA_ISP|Image signal processors
CAMERA_DEPTH|Depth cameras
CAMERA_STEREO|Stereo cameras
CAMERA_TOF|Time-of-flight cameras
CAMERA_INFRARED|Infrared cameras
CAMERA_THERMAL|Thermal cameras
CAMERA_WEBCAM|Webcams
CAMERA_DOCUMENT|Document cameras
CAMERA_SCANNER|Imaging scanners
CAMERA_CAPTURE|Capture devices
CAMERA_FRAME_GRABBER|Frame grabbers
CAMERA_CODEC|Camera codecs
CAMERA_FLASH|Camera flash
CAMERA_LENS|Lens controllers
CAMERA_FOCUS|Focus controllers
CAMERA_STABILIZATION|Stabilization hardware
CAMERA_PRIVACY|Camera privacy controllers
CAMERA_VIRTUAL|Virtual cameras
IMAGE_ACCELERATOR|Image accelerators
IMAGE_PROCESSING|Image processing hardware
IMAGE_ENCODING|Image encoding hardware
IMAGE_DECODING|Image decoding hardware
SENSOR|General sensors
SENSOR_ACCELEROMETER|Accelerometers
SENSOR_GYROSCOPE|Gyroscopes
SENSOR_MAGNETOMETER|Magnetometers
SENSOR_COMPASS|Compass
SENSOR_BAROMETER|Barometers
SENSOR_PRESSURE|Pressure sensors
SENSOR_TEMPERATURE|Temperature sensors
SENSOR_HUMIDITY|Humidity sensors
SENSOR_LIGHT|Ambient light
SENSOR_PROXIMITY|Proximity sensors
SENSOR_COLOR|Color sensors
SENSOR_GESTURE|Gesture sensors
SENSOR_MOTION|Motion sensors
SENSOR_PRESENCE|Presence sensors
SENSOR_OCCUPANCY|Occupancy sensors
SENSOR_HALL|Hall sensors
SENSOR_HALL_EFFECT|Hall-effect sensors
SENSOR_GPS|GPS receivers
SENSOR_GNSS|GNSS receivers
SENSOR_ULTRASONIC|Ultrasonic sensors
SENSOR_RADAR|Radar sensors
SENSOR_LIDAR|LiDAR
SENSOR_TOF|Time-of-flight
SENSOR_GAS|Gas sensors
SENSOR_AIR_QUALITY|Air quality
SENSOR_CO2|CO2 sensors
SENSOR_PARTICULATE|Particulate sensors
SENSOR_FLAME|Flame sensors
SENSOR_SMOKE|Smoke sensors
SENSOR_WATER|Water sensors
SENSOR_LEAK|Leak sensors
SENSOR_VIBRATION|Vibration sensors
SENSOR_STRAIN|Strain sensors
SENSOR_LOAD|Load sensors
SENSOR_FORCE|Force sensors
SENSOR_TORQUE|Torque sensors
SENSOR_FLOW|Flow sensors
SENSOR_LEVEL|Level sensors
SENSOR_ROTATION|Rotation sensors
SENSOR_POSITION|Position sensors
SENSOR_DISTANCE|Distance sensors
SENSOR_SPEED|Speed sensors
SENSOR_CURRENT|Current sensors
SENSOR_VOLTAGE|Voltage sensors
SENSOR_POWER|Power sensors
SENSOR_ENERGY|Energy sensors
SENSOR_BATTERY|Battery sensors
SENSOR_BIOMETRIC|Biometric sensors
SENSOR_HEART_RATE|Heart-rate interfaces
SENSOR_BLOOD_OXYGEN|Oxygen sensors
SENSOR_MEDICAL|Medical sensors
SENSOR_INDUSTRIAL|Industrial sensors
SENSOR_AUTOMOTIVE|Automotive sensors
SENSOR_VIRTUAL|Virtual sensors
"""
REGISTRY_TEXT += """
POWER|General power management
POWER_CONTROLLER|Power controllers
POWER_SUPPLY|Power supplies
POWER_PSU|PSU interfaces
POWER_BATTERY|Batteries
POWER_BMS|Battery management systems
POWER_CHARGER|Chargers
POWER_USB_PD|USB Power Delivery
POWER_WIRELESS|Wireless charging
POWER_ACPI|ACPI power interfaces
POWER_PM|Power management
POWER_SLEEP|Sleep states
POWER_HIBERNATION|Hibernation interfaces
POWER_WAKE|Wake controllers
POWER_REGULATOR|Voltage regulators
POWER_VRM|Voltage regulator modules
POWER_VOLTAGE|Voltage control
POWER_CURRENT|Current control
POWER_ENERGY|Energy monitoring
POWER_METER|Power meters
POWER_UPS|UPS interfaces
POWER_SOLAR|Solar controllers
POWER_INVERTER|Inverters
POWER_PMIC|Power management ICs
POWER_DVFS|Dynamic voltage/frequency scaling
POWER_DOMAIN|Power domains
POWER_SEQUENCE|Power sequencing
POWER_THROTTLING|Power throttling
POWER_LIMIT|Power limits
POWER_EFFICIENCY|Efficiency controls
THERMAL|General thermal management
THERMAL_CONTROLLER|Thermal controllers
THERMAL_ZONE|Thermal zones
THERMAL_SENSOR|Thermal sensors
THERMAL_FAN|Fan thermal control
THERMAL_COOLING|Cooling devices
THERMAL_PUMP|Cooling pumps
THERMAL_LIQUID|Liquid cooling
THERMAL_HEATPIPE|Heat pipe monitoring
THERMAL_THROTTLING|Thermal throttling
THERMAL_EMERGENCY|Thermal emergency controls
THERMAL_CHASSIS|Chassis thermal management
THERMAL_CPU|CPU thermal management
THERMAL_GPU|GPU thermal management
THERMAL_STORAGE|Storage thermal management
THERMAL_MEMORY|Memory thermal management
FIRMWARE|General firmware interfaces
FIRMWARE_BIOS|BIOS
FIRMWARE_UEFI|UEFI
FIRMWARE_ACPI|ACPI
FIRMWARE_SMBIOS|SMBIOS
FIRMWARE_DMI|DMI
FIRMWARE_DEVICE_TREE|Device Tree
FIRMWARE_EFI_RUNTIME|EFI runtime services
FIRMWARE_VARIABLES|Firmware variables
FIRMWARE_UPDATE|Firmware updates
FIRMWARE_CAPSULE|Firmware capsules
FIRMWARE_BOOT|Boot firmware interfaces
FIRMWARE_PLATFORM|Platform firmware
FIRMWARE_CHIPSET|Chipset firmware
FIRMWARE_EMBEDDED|Embedded firmware
FIRMWARE_RECOVERY|Firmware recovery
FIRMWARE_CONFIGURATION|Firmware configuration
FIRMWARE_POWER|Firmware power interfaces
FIRMWARE_SECURITY|Firmware security
FIRMWARE_MEASURED|Measured boot interfaces
FIRMWARE_HANDOFF|Firmware handoff
PLATFORM|General platform devices
PLATFORM_BOARD|Board-specific devices
PLATFORM_CHIPSET|Chipsets
PLATFORM_SOC|SoC platform
PLATFORM_EMBEDDED|Embedded platforms
PLATFORM_DESKTOP|Desktop platforms
PLATFORM_LAPTOP|Laptop platforms
PLATFORM_SERVER|Server platforms
PLATFORM_WORKSTATION|Workstations
PLATFORM_TABLET|Tablets
PLATFORM_MOBILE|Mobile platforms
PLATFORM_MINIPC|Mini PCs
PLATFORM_SINGLE_BOARD|Single-board computers
PLATFORM_DEVBOARD|Development boards
PLATFORM_RACK|Rack systems
PLATFORM_BACKPLANE|Platform backplanes
PLATFORM_DOCKING|Docking stations
PLATFORM_EXPANSION|Expansion systems
PLATFORM_HOTPLUG|Platform hotplug
PLATFORM_IDENTIFICATION|Platform identification
PLATFORM_CONFIGURATION|Platform configuration
PLATFORM_QUIRKS|Platform quirks
PLATFORM_RESOURCE|Platform resources
SECURITY|General security hardware
SECURITY_TPM|TPM
SECURITY_TPM12|TPM 1.2
SECURITY_TPM20|TPM 2.0
SECURITY_TPM_CRB|TPM CRB
SECURITY_TPM_FIFO|TPM FIFO
SECURITY_TEE|Trusted execution environments
SECURITY_SE|Secure elements
SECURITY_HSM|Hardware security modules
SECURITY_PUF|Physical unclonable functions
SECURITY_RNG|Hardware RNG
SECURITY_TRNG|True random generators
SECURITY_CRYPTO|Cryptographic hardware
SECURITY_AES|AES acceleration
SECURITY_SHA|SHA acceleration
SECURITY_RSA|RSA acceleration
SECURITY_ECC|ECC acceleration
SECURITY_PKCS|PKCS hardware interfaces
SECURITY_KEYSTORE|Hardware key storage
SECURITY_KEY_MANAGER|Key management hardware
SECURITY_ENCRYPTION|Encryption engines
SECURITY_DECRYPTION|Decryption engines
SECURITY_AUTHENTICATION|Authentication devices
SECURITY_BIOMETRIC|Biometric security
SECURITY_FINGERPRINT|Fingerprint security
SECURITY_SMARTCARD|Smartcards
SECURITY_FIDO|FIDO security devices
SECURITY_FIDO2|FIDO2
SECURITY_U2F|U2F
SECURITY_HID|Security HID devices
SECURITY_ATTESTATION|Hardware attestation
SECURITY_MEASURED_BOOT|Measured boot
SECURITY_SECURE_BOOT|Secure boot hardware
SECURITY_DMA_PROTECTION|DMA protection
SECURITY_MEMORY_PROTECTION|Memory protection hardware
SECURITY_IOMMU|IOMMU
SECURITY_VTD|Intel VT-d
SECURITY_AMD_VI|AMD-Vi
SECURITY_SMM|System Management Mode interfaces
SECURITY_OPAL|TCG Opal storage security
SECURITY_SELF_ENCRYPTING|Self-encrypting storage
SECURITY_PRIVACY|Privacy/security controllers
SECURITY_ANTI_TAMPER|Anti-tamper hardware
SECURITY_RECOVERY|Security recovery hardware
CLOCK|General clocks
CLOCK_CONTROLLER|Clock controllers
CLOCK_REALTIME|Real-time clocks
CLOCK_RTC|RTC
CLOCK_PIT|Programmable interval timer
CLOCK_HPET|HPET
CLOCK_TSC|Time-stamp counter
CLOCK_APIC|APIC timers
CLOCK_PM_TIMER|ACPI PM timers
CLOCK_COUNTER|Hardware counters
CLOCK_FREQUENCY|Frequency control
CLOCK_PLL|PLL
CLOCK_OSCILLATOR|Oscillators
CLOCK_SYNCHRONIZATION|Clock synchronization
CLOCK_PTP|Precision Time Protocol hardware
CLOCK_TIMESTAMP|Timestamping devices
CLOCK_VIRTUAL|Virtual clocks
TIMER|General timers
TIMER_WATCHDOG|Watchdogs
TIMER_HARDWARE|Hardware timers
TIMER_VIRTUAL|Virtual timers
INTERRUPT|General interrupt infrastructure
INTERRUPT_CONTROLLER|Interrupt controllers
INTERRUPT_APIC|APIC
INTERRUPT_XAPIC|xAPIC
INTERRUPT_X2APIC|x2APIC
INTERRUPT_IOAPIC|IOAPIC
INTERRUPT_PIC|Legacy PIC
INTERRUPT_GIC|ARM GIC
INTERRUPT_MSI|MSI
INTERRUPT_MSIX|MSI-X
INTERRUPT_ROUTING|Interrupt routing
INTERRUPT_REMAP|Interrupt remapping
INTERRUPT_VIRTUAL|Virtual interrupts
INTERRUPT_IPI|Interprocessor interrupts
DMA|General DMA
DMA_CONTROLLER|DMA controllers
DMA_ISA|ISA DMA
DMA_BUSMASTER|Bus mastering
DMA_IOMMU|DMA translation
DMA_VIRTUAL|Virtual DMA
DMA_COHERENCY|DMA coherency
DMA_REMAP|DMA remapping
DMA_PROTECTION|DMA protection
SERIAL|Serial interfaces
SERIAL_UART|UART
SERIAL_8250|8250 UART
SERIAL_16550|16550 UART
SERIAL_PL011|PL011 UART
SERIAL_RS232|RS-232
SERIAL_RS422|RS-422
SERIAL_RS485|RS-485
SERIAL_USB|USB serial
SERIAL_VIRTUAL|Virtual serial
SERIAL_MODEM|Modem serial
SERIAL_CONSOLE|Console serial
BUS_I2C|I2C
BUS_I3C|I3C
BUS_SPI|SPI
BUS_QSPI|QSPI
BUS_OSPI|Octal SPI
BUS_SMBUS|SMBus
BUS_PMBUS|PMBus
BUS_IPMB|IPMB
BUS_CAN|CAN
BUS_CANFD|CAN FD
BUS_LIN|LIN
BUS_FLEXRAY|FlexRay
BUS_MOST|MOST
BUS_1394|IEEE 1394
BUS_FIREWIRE|FireWire
BUS_GPIB|GPIB
BUS_SC|Smartcard bus
BUS_1WIRE|1-Wire
BUS_MDIO|MDIO
BUS_MDC|MDC
BUS_JTAG|JTAG
BUS_SWD|Serial Wire Debug
BUS_TRACE|Trace buses
BUS_DEBUG|Debug buses
BUS_TEST|Test interfaces
BUS_GPIO|GPIO bus interfaces
BUS_RPMSG|Remote processor messaging
BUS_MAILBOX|Hardware mailbox
BUS_DOORBELL|Doorbell interfaces
BUS_INTERPROCESSOR|Interprocessor communication
BUS_CHIP_TO_CHIP|Chip-to-chip links
BUS_DIE_TO_DIE|Die-to-die links
BUS_PACKAGE|Package interconnect
GPIO|General GPIO
GPIO_CONTROLLER|GPIO controllers
GPIO_EXPANDER|GPIO expanders
GPIO_VIRTUAL|Virtual GPIO
PINCTRL|Pin control
PINMUX|Pin multiplexing
PIN_CONFIG|Pin configuration
PAD_CONTROLLER|Pad controllers
BOARD_IO|Board I/O
BOARD_SWITCH|Board switches
BOARD_BUTTON|Board buttons
BOARD_LED|Board LEDs
BOARD_INDICATOR|Board indicators
BOARD_CONNECTOR|Board connectors
BOARD_SIGNAL|Board signal routing
BOARD_RESET|Board reset control
BOARD_POWER|Board power control
BOARD_MISC|Miscellaneous board devices
VIRT|General virtualization
VIRT_HYPERVISOR|Hypervisors
VIRT_KVM|KVM
VIRT_HYPERV|Hyper-V
VIRT_VMWARE|VMware
VIRT_XEN|Xen
VIRT_VBOX|VirtualBox
VIRT_QEMU|QEMU
VIRT_VIRTIO|VirtIO
VIRT_VIRTIO_BLK|VirtIO block
VIRT_VIRTIO_NET|VirtIO network
VIRT_VIRTIO_GPU|VirtIO GPU
VIRT_VIRTIO_INPUT|VirtIO input
VIRT_VIRTIO_CONSOLE|VirtIO console
VIRT_VIRTIO_FS|VirtIO filesystem
VIRT_VIRTIO_SCSI|VirtIO SCSI
VIRT_VIRTIO_RNG|VirtIO RNG
VIRT_VIRTIO_BALLOON|VirtIO balloon
VIRT_VIRTIO_MEM|VirtIO memory
VIRT_VIRTIO_IOMMU|VirtIO IOMMU
VIRT_VIRTIO_SOUND|VirtIO sound
VIRT_VIRTIO_VIDEO|VirtIO video
VIRT_VIRTIO_PCI|VirtIO PCI
VIRT_VIRTIO_MMIO|VirtIO MMIO
VIRT_VIRTIO_TRANSPORT|VirtIO transports
VIRT_DEVICE|Virtual devices
VIRT_PLATFORM|Virtual platforms
VIRT_CPU|Virtual CPU
VIRT_MEMORY|Virtual memory
VIRT_INTERRUPT|Virtual interrupts
VIRT_CLOCK|Virtual clocks
VIRT_DMA|Virtual DMA
VIRT_IOMMU|Virtual IOMMU
VIRT_PASSTHROUGH|Device passthrough
VIRT_MEDIATION|Mediated devices
VIRT_GPU|Virtual GPU
VIRT_NETWORK|Virtual network
VIRT_STORAGE|Virtual storage
VIRT_INPUT|Virtual input
VIRT_OUTPUT|Virtual output
VIRT_DEBUG|Virtual debugging
VIRT_PARAVIRT|Paravirtualization
VIRT_CONFIDENTIAL|Confidential computing
"""
REGISTRY_TEXT += """
ROBOTICS|Robotics interfaces
ROBOT_MOTOR|Robot motor control
ROBOT_SERVO|Robot servos
ROBOT_ACTUATOR|Robot actuators
ROBOT_SENSOR|Robot sensors
ROBOT_ARM|Robot arms
ROBOT_GRIPPER|Grippers
ROBOT_MOTION|Motion control
ROBOT_NAVIGATION|Navigation
ROBOT_LOCALIZATION|Localization hardware
ROBOT_LIDAR|Robot LiDAR
ROBOT_RADAR|Robot radar
ROBOT_CAMERA|Robot cameras
ROBOT_IMU|Robot IMUs
ROBOT_FORCE|Force feedback
ROBOT_HAPTIC|Robot haptics
INDUSTRIAL|Industrial devices
INDUSTRIAL_PLC|PLCs
INDUSTRIAL_DCS|Distributed control
INDUSTRIAL_SCADA|SCADA hardware
INDUSTRIAL_FIELD_BUS|Fieldbus
INDUSTRIAL_MODBUS|Modbus
INDUSTRIAL_PROFINET|PROFINET
INDUSTRIAL_ETHERCAT|EtherCAT
INDUSTRIAL_CANOPEN|CANopen
INDUSTRIAL_PROFIBUS|PROFIBUS
INDUSTRIAL_OPC|OPC interfaces
INDUSTRIAL_IO|Industrial I/O
INDUSTRIAL_CONTROL|Industrial controllers
INDUSTRIAL_SAFETY|Safety controllers
INDUSTRIAL_MOTION|Motion control
INDUSTRIAL_DRIVE|Drives
INDUSTRIAL_INVERTER|Industrial inverters
INDUSTRIAL_METER|Industrial meters
INDUSTRIAL_ANALOG|Analog instrumentation
INDUSTRIAL_DIGITAL|Digital instrumentation
INDUSTRIAL_COUNTER|Counters
INDUSTRIAL_TIMER|Industrial timers
INDUSTRIAL_GATEWAY|Gateways
INDUSTRIAL_REMOTE_IO|Remote I/O
AUTO|Automotive hardware
AUTO_ECU|ECUs
AUTO_CAN|Automotive CAN
AUTO_CANFD|Automotive CAN FD
AUTO_LIN|Automotive LIN
AUTO_FLEXRAY|FlexRay
AUTO_ETHERNET|Automotive Ethernet
AUTO_MOST|MOST
AUTO_DIAGNOSTICS|Diagnostic interfaces
AUTO_OBD|OBD
AUTO_OBD2|OBD-II
AUTO_TELEMATICS|Telematics
AUTO_GPS|Automotive GNSS
AUTO_RADAR|Automotive radar
AUTO_LIDAR|Automotive LiDAR
AUTO_CAMERA|Automotive cameras
AUTO_ULTRASONIC|Ultrasonic parking sensors
AUTO_BMS|Vehicle battery management
AUTO_CHARGING|EV charging
AUTO_POWERTRAIN|Powertrain interfaces
AUTO_BODY|Body control
AUTO_INFOTAINMENT|Infotainment
AUTO_AUDIO|Automotive audio
AUTO_DISPLAY|Automotive displays
AUTO_HMI|Automotive HMI
AUTO_SAFETY|Safety systems
AUTO_ADAS|ADAS hardware
AUTO_V2X|Vehicle-to-everything
AUTO_V2V|Vehicle-to-vehicle
AUTO_V2I|Vehicle-to-infrastructure
AUTO_V2P|Vehicle-to-pedestrian
AUTO_V2N|Vehicle-to-network
AUTO_TIRE|Tire pressure systems
AUTO_TPMS|TPMS
AUTO_GATEWAY|Automotive gateways
AUTO_SECURE|Automotive security
AUTO_KEY|Automotive key systems
AUTO_IMMOBILIZER|Immobilizers
AUTO_SEAT|Seat controls
AUTO_CLIMATE|Climate controls
AUTO_LIGHTING|Automotive lighting
AUTO_MOTOR|Automotive motor controllers
MOBILE|Mobile hardware
MOBILE_MODEM|Mobile modems
MOBILE_RF|RF frontends
MOBILE_SIM|SIM interfaces
MOBILE_ESIM|eSIM
MOBILE_UICC|UICC
MOBILE_DISPLAY|Mobile displays
MOBILE_TOUCH|Mobile touch
MOBILE_CAMERA|Mobile cameras
MOBILE_AUDIO|Mobile audio
MOBILE_SENSOR|Mobile sensors
MOBILE_POWER|Mobile power
MOBILE_CHARGING|Mobile charging
MOBILE_THERMAL|Mobile thermal
MOBILE_VIBRATOR|Vibrator controllers
MOBILE_BUTTON|Mobile buttons
MOBILE_FINGERPRINT|Fingerprint hardware
MOBILE_FACE|Face authentication hardware
MOBILE_NFC|Mobile NFC
MOBILE_UWB|Mobile UWB
MOBILE_WIRELESS|Mobile wireless
MOBILE_ANTENNA|Antenna control
MOBILE_RF_SWITCH|RF switches
MOBILE_COEXISTENCE|Wireless coexistence
WEARABLE|Wearable hardware
WEARABLE_WATCH|Smartwatch
WEARABLE_HEALTH|Health sensors
WEARABLE_DISPLAY|Wearable displays
WEARABLE_AUDIO|Wearable audio
WEARABLE_HAPTIC|Wearable haptics
WEARABLE_BATTERY|Wearable power
WEARABLE_BIO|Wearable biometric devices
EMBEDDED|Embedded hardware
EMBEDDED_CONTROLLER|Embedded controllers
EMBEDDED_DISPLAY|Embedded displays
EMBEDDED_SENSOR|Embedded sensors
EMBEDDED_STORAGE|Embedded storage
EMBEDDED_NETWORK|Embedded networking
EMBEDDED_POWER|Embedded power
EMBEDDED_FIRMWARE|Embedded firmware interfaces
EMBEDDED_DEBUG|Embedded debug
EMBEDDED_BOOT|Embedded boot hardware
PRINTER|Printer devices
PRINTER_USB|USB printers
PRINTER_NETWORK|Network printers
PRINTER_SERIAL|Serial printers
PRINTER_PARALLEL|Parallel printers
PRINTER_RAW|Raw printer interfaces
PRINTER_PCL|PCL devices
PRINTER_POSTSCRIPT|PostScript devices
PRINTER_LABEL|Label printers
PRINTER_THERMAL|Thermal printers
PRINTER_3D|3D printers
SCANNER|Scanner devices
SCANNER_USB|USB scanners
SCANNER_NETWORK|Network scanners
SCANNER_DOCUMENT|Document scanners
SCANNER_FLATBED|Flatbed scanners
SCANNER_BARCODE|Barcode scanners
SCANNER_QR|QR scanners
SCANNER_OCR|OCR hardware
SMARTCARD|Smartcard devices
SMARTCARD_READER|Smartcard readers
SMARTCARD_NFC|NFC smartcards
SMARTCARD_CONTACT|Contact smartcards
SMARTCARD_CONTACTLESS|Contactless smartcards
OFFICE_PERIPHERAL|Office peripherals
OFFICE_DOCK|Office docks
OFFICE_KVM|Office KVM
OFFICE_PRESENTATION|Presentation devices
OFFICE_CONF|Conference devices
REMOVABLE|Removable media
REMOVABLE_FLASH|Flash media
REMOVABLE_USB|USB removable media
REMOVABLE_SD|SD media
REMOVABLE_MMC|MMC media
REMOVABLE_CF|CompactFlash
REMOVABLE_MS|Memory Stick
REMOVABLE_XD|xD media
REMOVABLE_OPTICAL|Removable optical media
REMOVABLE_TAPE|Removable tape
REMOVABLE_HOTPLUG|Hotplug media
REMOVABLE_ENCLOSURE|Removable enclosures
REMOVABLE_CARD_READER|Card readers
REMOVABLE_SECURITY|Removable media security
COMMUNICATIONS|Communications hardware
COMM_MODEM|Modems
COMM_DSL|DSL
COMM_CABLE|Cable modems
COMM_SATELLITE|Satellite communications
COMM_RADIO|Radio interfaces
COMM_RF|RF devices
COMM_TRANSCEIVER|Transceivers
COMM_OPTICAL|Optical communications
COMM_FIBER|Fiber interfaces
COMM_SFP|SFP
COMM_QSFP|QSFP
COMM_SWITCH|Switch ASICs
COMM_ROUTER|Router ASICs
COMM_PACKET|Packet processing
COMM_ACCELERATOR|Communications accelerators
COMM_BASEBAND|Baseband
COMM_RF_FRONTEND|RF frontend
COMM_ANTENNA|Antenna systems
COMM_SIGNAL|Signal processing
COMM_SDR|Software-defined radio
COMM_DAB|Digital radio
COMM_FM|FM radio
COMM_AM|AM radio
COMM_TV|TV tuners
COMM_DVB|DVB
COMM_ATSC|ATSC
COMM_ISDB|ISDB
COMM_DEMODULATOR|Demodulators
COMM_TUNER|Tuners
COMM_BROADCAST|Broadcast interfaces
DEBUG|Debug devices
DEBUG_JTAG|JTAG
DEBUG_SWD|SWD
DEBUG_TRACE|Trace interfaces
DEBUG_ETM|Embedded Trace Macrocell
DEBUG_ETE|Embedded Trace Extension
DEBUG_ITM|Instrumentation Trace Macrocell
DEBUG_DWT|Data Watchpoint and Trace
DEBUG_PROBE|Debug probes
DEBUG_UART|Debug UART
DEBUG_USB|USB debugging
DEBUG_PCIE|PCIe debugging
DEBUG_POST|POST interfaces
DEBUG_LED|Debug indicators
DEBUG_DISPLAY|Debug displays
DEBUG_CONSOLE|Debug consoles
DEBUG_PROFILER|Profiling hardware
DEBUG_COUNTER|Performance counters
DEBUG_ANALYZER|Hardware analyzers
DEBUG_LOGGER|Hardware loggers
DEBUG_TEST|Hardware test interfaces
DEBUG_BOUNDARY_SCAN|Boundary scan
DEBUG_BIST|Built-in self-test
DEBUG_DIAGNOSTICS|Diagnostic hardware
DEBUG_FAULT|Fault-injection test interfaces
DEBUG_VIRTUAL|Virtual debugging
LEGACY|Legacy hardware
LEGACY_ISA|ISA
LEGACY_EISA|EISA
LEGACY_MCA|MCA
LEGACY_VLB|VLB
LEGACY_PCMCIA|PCMCIA
LEGACY_PS2|PS/2
LEGACY_LPT|Parallel port
LEGACY_GAMEPORT|Gameport
LEGACY_FDC|Floppy controller
LEGACY_PIC|Legacy PIC
LEGACY_PIT|Legacy PIT
LEGACY_VGA|VGA
LEGACY_BIOS|Legacy BIOS interfaces
LEGACY_SERIAL|Legacy serial
LEGACY_PARALLEL|Legacy parallel
LEGACY_AUDIO|Legacy audio
LEGACY_STORAGE|Legacy storage
LEGACY_NETWORK|Legacy networking
MISC|Miscellaneous hardware
MISC_VENDOR|Vendor-specific devices
MISC_UNKNOWN|Unknown but identified devices
MISC_BRIDGE|Miscellaneous bridges
MISC_ADAPTER|Miscellaneous adapters
MISC_CONVERTER|Miscellaneous converters
MISC_MUX|Miscellaneous multiplexers
MISC_EXPANDER|Miscellaneous expanders
MISC_CONTROLLER|Miscellaneous controllers
MISC_COPROCESSOR|Coprocessors
MISC_ACCELERATOR|Miscellaneous accelerators
MISC_VIRTUAL|Miscellaneous virtual devices
MISC_PLATFORM|Miscellaneous platform devices
MISC_EXPERIMENTAL|Experimental device classes
"""


def _parse():
    entries = []
    seen = set()
    for line in REGISTRY_TEXT.splitlines():
        line = line.strip()
        if not line:
            continue
        cid, name = line.split("|", 1)
        if cid in seen:
            raise ValueError(f"duplicate category id: {cid}")
        seen.add(cid)
        entries.append((cid, name))
    return entries


ENTRIES = _parse()
BY_ID = {cid: i + 1 for i, (cid, _name) in enumerate(ENTRIES)}
BY_NAME = {name: cid for cid, name in ENTRIES}
NAMES = dict(ENTRIES)


def parent_of(cid):
    """Longest existing registry ID that is a prefix of cid at '_' boundary."""
    parts = cid.split("_")
    for n in range(len(parts) - 1, 0, -1):
        cand = "_".join(parts[:n])
        if cand in BY_ID:
            return cand
    return None


def category_id(cid):
    """Stable numeric ID for a registry string ID (KeyError if unknown)."""
    return BY_ID[cid]


def category_name(cid):
    return NAMES[cid]


def is_known(cid_int):
    return 1 <= cid_int <= len(ENTRIES)


def write_docs(path):
    lines = [
        "# APDRVB Driver Category Registry",
        "",
        f"Registry version {REGISTRY_VERSION}. {len(ENTRIES)} standard categories.",
        "IDs are stable: assigned sequentially in registry order, never reused.",
        "Range 0xF000..=0xFFFF is reserved for vendor-private categories.",
        "Unknown numeric IDs at load time: loader warns and proceeds on member",
        "metadata (no kernel rebuild needed to recognize new categories).",
        "",
        "| Numeric ID | Category ID | Human-readable name | Parent |",
        "|---:|---|---|---|",
    ]
    for cid, name in ENTRIES:
        parent = parent_of(cid) or "—"
        lines.append(f"| {BY_ID[cid]} | `{cid}` | {name} | `{parent}` |")
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    import sys
    if len(sys.argv) > 1 and sys.argv[1] == "--write-docs":
        write_docs(sys.argv[2] if len(sys.argv) > 2 else "docs/DRIVER_CATEGORIES.md")
        print(f"wrote {len(ENTRIES)} categories")
    else:
        print(f"{len(ENTRIES)} categories, registry v{REGISTRY_VERSION}")
        for cid in sys.argv[1:]:
            print(cid, BY_ID.get(cid), NAMES.get(cid), "parent:", parent_of(cid))
