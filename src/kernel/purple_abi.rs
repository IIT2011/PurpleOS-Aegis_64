//! Aegis64 / PurpleOS Native System Call Architecture & ABI (Pure Rust)
//!
//! Exclusively Native First-Class System Calls for High-Performance, Heavy-Load Workloads:
//!   - Category 1: Linear Framebuffer & 2D/3D GPU Hardware Acceleration
//!   - Category 2: Digital Audio Processing & Hardware DSP Streaming
//!   - Category 3: Low-Latency Zero-Copy IPC & High-Speed Ring Channels
//!   - Category 4: Multi-Core SMP Parallelism, Affinity & Execution Control
//!   - Category 5: High-Precision Timers, Clocks & Monotonic Performance Counters
//!   - Category 6: Raw Networking, Layer-2 Direct DMA & Packet Filtering
//!   - Category 7: Hardware Introspection, PurpleDetect & Device Telemetry
//!   - Category 8: Advanced Raw Block I/O & Storage Telemetry
//!   - Category 9: Real-Time Input Subsystem & Raw Event Streaming
//!   - Category 10: Process Management & Native Sandbox Security Capabilities
//!
//! Strict Aegis64 Rules:
//!   - 100% Pure Bare-Metal Rust (#![no_std]). Zero C/C++ runtime code.
//!   - Strictly Native PurpleOS ABI: Range 0x1000..0x10AF (Zero POSIX/Linux overlaps).
//!   - Safe memory validation: Strict separation of user and kernel virtual address spaces.

use crate::drivers::audio;
use crate::drivers::block_dev;
use crate::drivers::keyboard;
use crate::drivers::mouse;
use crate::drivers::pci;
use crate::drivers::pit::{self, get_ticks, play_tone};
use crate::drivers::purple_detect;
use crate::drivers::rtc::{self, get_time, WallTime};
use crate::drivers::serial;
use crate::drivers::video;
use crate::kernel::posix::{
    self, E2BIG, EAGAIN, EBADF, EBUSY, EFAULT, EINVAL, EIO, ENODEV, ENOMEM, ENOSYS, EOPNOTSUPP,
    EOVERFLOW, EPERM, ESRCH,
};
use crate::kernel::smp;
use crate::kernel::task::{self, TaskPriority, TaskState, MAX_TASKS, SCHED};
use crate::kernel::uaccess;
use crate::mm::heap;
use crate::mm::pmm::{self, PAGE_SIZE};
use crate::sync::Spinlock;

/* =========================================================================
 * 1. NATIVE SYSTEM CALL NUMBERS (PurpleOS Custom Native ABI: 0x1000 - 0x10AF)
 * ========================================================================= */
pub const SYS_PURPLE_BASE: u64 = 0x1000;
pub const SYS_PURPLE_MAX: u64 = 0x10CF; // extended for Voidgate Category 12 (0x10C0..0x10CF)

// Category 12: Voidgate control (0x10C0..0x10CF) — thin delegation stubs
// into the registered engine ops (design §24). No policy logic here.
pub const SYS_PURPLE_VOIDGATE_GET_POLICY: u64 = 0x10C0;
pub const SYS_PURPLE_VOIDGATE_SET_PROFILE: u64 = 0x10C1;
pub const SYS_PURPLE_VOIDGATE_ADD_RULE: u64 = 0x10C2;
pub const SYS_PURPLE_VOIDGATE_DEL_RULE: u64 = 0x10C3;
pub const SYS_PURPLE_VOIDGATE_LIST_RULES: u64 = 0x10C4;
pub const SYS_PURPLE_VOIDGATE_SET_DEFAULTS: u64 = 0x10C5;
pub const SYS_PURPLE_VOIDGATE_FLUSH: u64 = 0x10C6;
pub const SYS_PURPLE_VOIDGATE_GET_STATS: u64 = 0x10C7;
pub const SYS_PURPLE_VOIDGATE_CONNTRACK: u64 = 0x10C8;
pub const SYS_PURPLE_VOIDGATE_PERSIST_OP: u64 = 0x10C9;
pub const SYS_PURPLE_VOIDGATE_TEST_PACKET: u64 = 0x10CA;
pub const SYS_PURPLE_VOIDGATE_SET_OP: u64 = 0x10CB;
pub const SYS_PURPLE_VOIDGATE_GET_LOG: u64 = 0x10CC;
pub const SYS_PURPLE_VOIDGATE_PROMPT_OP: u64 = 0x10CD;

// Category 1: Linear Framebuffer & 2D/3D GPU Acceleration (0x1000..0x101F)
pub const SYS_PURPLE_FB_GET_INFO: u64 = 0x1000;
pub const SYS_PURPLE_FB_ACQUIRE: u64 = 0x1001;
pub const SYS_PURPLE_FB_RELEASE: u64 = 0x1002;
pub const SYS_PURPLE_FB_FLIP: u64 = 0x1003;
pub const SYS_PURPLE_GPU_CLEAR: u64 = 0x1004;
pub const SYS_PURPLE_GPU_RECT_FILL: u64 = 0x1005;
pub const SYS_PURPLE_GPU_BLIT: u64 = 0x1006;
pub const SYS_PURPLE_GPU_DRAW_LINE: u64 = 0x1007;
pub const SYS_PURPLE_GPU_SUBMIT_3D: u64 = 0x1008;
pub const SYS_PURPLE_GPU_GET_CAPS: u64 = 0x1009;

// Category 2: Digital Audio Processing & Hardware DSP (0x1020..0x102F)
pub const SYS_PURPLE_AUDIO_GET_CAPS: u64 = 0x1020;
pub const SYS_PURPLE_AUDIO_STREAM_START: u64 = 0x1021;
pub const SYS_PURPLE_AUDIO_STREAM_STOP: u64 = 0x1022;
pub const SYS_PURPLE_AUDIO_SUBMIT_PCM: u64 = 0x1023;
pub const SYS_PURPLE_AUDIO_SET_VOLUME: u64 = 0x1024;
pub const SYS_PURPLE_AUDIO_GET_VOLUME: u64 = 0x1025;
pub const SYS_PURPLE_AUDIO_PLAY_SYNTH_TONE: u64 = 0x1026;
pub const SYS_PURPLE_AUDIO_GET_POSITION: u64 = 0x1027;

// Category 3: Low-Latency Zero-Copy IPC & Native Ring Channels (0x1030..0x103F)
pub const SYS_PURPLE_CHAN_CREATE: u64 = 0x1030;
pub const SYS_PURPLE_CHAN_SEND: u64 = 0x1031;
pub const SYS_PURPLE_CHAN_RECV: u64 = 0x1032;
pub const SYS_PURPLE_CHAN_CLOSE: u64 = 0x1033;
pub const SYS_PURPLE_CHAN_STAT: u64 = 0x1034;
pub const SYS_PURPLE_SHM_CREATE: u64 = 0x1035;
pub const SYS_PURPLE_SHM_MAP: u64 = 0x1036;
pub const SYS_PURPLE_SHM_UNMAP: u64 = 0x1037;

// Category 4: Multi-Core SMP Parallelism, Affinity & Execution Control (0x1040..0x104F)
pub const SYS_PURPLE_CPU_COUNT: u64 = 0x1040;
pub const SYS_PURPLE_CPU_GET_CURRENT: u64 = 0x1041;
pub const SYS_PURPLE_CPU_SET_AFFINITY: u64 = 0x1042;
pub const SYS_PURPLE_CPU_GET_AFFINITY: u64 = 0x1043;
pub const SYS_PURPLE_TASK_SET_PRIORITY: u64 = 0x1044;
pub const SYS_PURPLE_TASK_GET_PRIORITY: u64 = 0x1045;
pub const SYS_PURPLE_TASK_SET_SLICE: u64 = 0x1046;
pub const SYS_PURPLE_CORE_YIELD_TO: u64 = 0x1047;
pub const SYS_PURPLE_SPIN_PAUSE: u64 = 0x1048;

// Category 5: High-Precision Timers, Clocks & Monotonic Performance Counters (0x1050..0x105F)
pub const SYS_PURPLE_CLOCK_WALL: u64 = 0x1050;
pub const SYS_PURPLE_CLOCK_TICKS: u64 = 0x1051;
pub const SYS_PURPLE_CLOCK_NANOS: u64 = 0x1052;
pub const SYS_PURPLE_CLOCK_CYCLES: u64 = 0x1053;
pub const SYS_PURPLE_TIMER_CREATE: u64 = 0x1054;
pub const SYS_PURPLE_TIMER_CANCEL: u64 = 0x1055;
pub const SYS_PURPLE_MICRO_SLEEP: u64 = 0x1056;

// Category 6: Raw Networking, Layer-2 Direct DMA & Packet Filtering (0x1060..0x106F)
pub const SYS_PURPLE_NET_GET_DEV_INFO: u64 = 0x1060;
pub const SYS_PURPLE_NET_SEND_RAW: u64 = 0x1061;
pub const SYS_PURPLE_NET_RECV_RAW: u64 = 0x1062;
pub const SYS_PURPLE_NET_GET_STATS: u64 = 0x1063;
pub const SYS_PURPLE_NET_PING: u64 = 0x1064;
pub const SYS_PURPLE_NET_SET_CONFIG: u64 = 0x1065;
pub const SYS_PURPLE_NET_DNS_RESOLVE: u64 = 0x1066;

// Category 7: Hardware Introspection, PurpleDetect & Device Telemetry (0x1070..0x107F)
pub const SYS_PURPLE_DEVICE_COUNT: u64 = 0x1070;
pub const SYS_PURPLE_DEVICE_GET_INFO: u64 = 0x1071;
pub const SYS_PURPLE_MEM_METRICS: u64 = 0x1072;
pub const SYS_PURPLE_SYS_TELEMETRY: u64 = 0x1073;
pub const SYS_PURPLE_SEC_INTEGRITY_CHECK: u64 = 0x1074;
pub const SYS_PURPLE_PCI_QUERY: u64 = 0x1075;

// Category 8: Advanced Raw Block I/O & Storage Telemetry (0x1080..0x108F)
pub const SYS_PURPLE_STORAGE_COUNT: u64 = 0x1080;
pub const SYS_PURPLE_STORAGE_INFO: u64 = 0x1081;
pub const SYS_PURPLE_STORAGE_READ_BLOCKS: u64 = 0x1082;
pub const SYS_PURPLE_STORAGE_WRITE_BLOCKS: u64 = 0x1083;
pub const SYS_PURPLE_STORAGE_FLUSH: u64 = 0x1084;

// Category 9: Real-Time Input Subsystem & Raw Event Streaming (0x1090..0x109F)
pub const SYS_PURPLE_INPUT_MOUSE_STATE: u64 = 0x1090;
pub const SYS_PURPLE_INPUT_KEY_EVENT: u64 = 0x1091;
pub const SYS_PURPLE_INPUT_POLL_EVENTS: u64 = 0x1092;

// Category 10: Process Management & Native Sandbox Security (0x10A0..0x10AF)
pub const SYS_PURPLE_TASK_SPAWN: u64 = 0x10A0;
pub const SYS_PURPLE_TASK_KILL: u64 = 0x10A1;
pub const SYS_PURPLE_TASK_GET_INFO: u64 = 0x10A2;
pub const SYS_PURPLE_TASK_LIST: u64 = 0x10A3;
pub const SYS_PURPLE_SEC_CAP_DROP: u64 = 0x10A4;
pub const SYS_PURPLE_SEC_CAP_GET: u64 = 0x10A5;

// Category 11: Kernel Events, Security Audit, Health Watchdog & IPC Stats (0x10B0..0x10B4)
pub const SYS_PURPLE_EVENT_POLL: u64 = 0x10B0;
pub const SYS_PURPLE_EVENT_SUB: u64 = 0x10B1;
pub const SYS_PURPLE_SEC_AUDIT_READ: u64 = 0x10B2;
pub const SYS_PURPLE_HEALTH_CHECK: u64 = 0x10B3;
pub const SYS_PURPLE_IPC_STATS: u64 = 0x10B4;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleIpcStats {
    pub active_channels: u32,
    pub queued_messages: u32,
    pub active_pipes: u32,
    pub reserved: u32,
}

/* =========================================================================
 * 2. NATIVE SANDBOX CAPABILITIES
 * ========================================================================= */
pub const PURPLE_CAP_RAW_IO: u64 = 1 << 0;
pub const PURPLE_CAP_RAW_NET: u64 = 1 << 1;
pub const PURPLE_CAP_RAW_STORAGE: u64 = 1 << 2;
pub const PURPLE_CAP_DIRECT_GPU: u64 = 1 << 3;
pub const PURPLE_CAP_DIRECT_AUDIO: u64 = 1 << 4;
pub const PURPLE_CAP_MULTI_CORE: u64 = 1 << 5;
pub const PURPLE_CAP_SYS_ADMIN: u64 = 1 << 6;
/// Voidgate network-admin (design §25): gates every Category-12 op.
/// Distinct from SYS_ADMIN by design — firewall admin is its own principal.
pub const PURPLE_CAP_NET_ADMIN: u64 = 1 << 7;
/// Sentinel meaning "every capability".
///
/// `SYS_PURPLE_SEC_CAP_GET` returns an `i64` and negative values are errno, so
/// the raw `!0` mask would be indistinguishable from `-EPERM`. Bit 63 is not a
/// real capability: the syscall reserves it and reports `!0 & !(1 << 63)`.
/// Callers comparing for "all caps" must mask bit 63 (or test bits).
pub const PURPLE_CAP_ALL: u64 = !0;
const MAX_STORAGE_BLOCKS_PER_SYSCALL: u64 = 32;
const MAX_FRAMEBUFFER_RETRACE_POLLS: u32 = 100_000;
const MAX_TASK_SLICE_TICKS: u64 = 1_000;
const MAX_SPIN_PAUSE_CYCLES: u64 = 100_000;
const MAX_MICRO_SLEEP_US: u64 = 5_000_000;
const MAX_TONE_DURATION_MS: u64 = 5_000;
const AUDIO_RATE_MASK_44100: u32 = 1 << 0;
const AUDIO_DEPTH_MASK_16: u32 = 1 << 0;

/* =========================================================================
 * 3. USER-FACING C-COMPATIBLE DATA STRUCTURES
 * ========================================================================= */

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleFbInfo {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    pub bpp: u32,
    pub fb_phys: u64,
    pub flags: u32,
    pub _reserved: [u32; 2],
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleGpuRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub color: u32,
    pub _reserved: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleGpuBlit {
    pub src_ptr: u64,
    pub dst_x: u32,
    pub dst_y: u32,
    pub width: u32,
    pub height: u32,
    pub src_pitch: u32,
    pub _reserved: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleGpuCaps {
    pub vendor_id: u16,
    pub device_id: u16,
    pub flags: u32,
    pub max_texture_dim: u32,
    pub vram_bytes: u64,
    pub name: [u8; 32],
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleAudioCaps {
    pub sample_rates_mask: u32,
    pub bit_depths_mask: u32,
    pub channels: u32,
    pub current_volume: u32,
    pub is_hardware_ready: u32,
    pub codecs_count: u32,
    pub dma_ring_bytes: u32,
    pub _reserved: u32,
}

pub const PURPLE_CHAN_MAX_MSG_LEN: usize = 256;
pub const PURPLE_CHAN_QUEUE_CAP: usize = 16;
pub const PURPLE_MAX_CHANNELS: usize = 16;
/// K-07 per-owner quotas for the small global purple registries.
pub const MAX_CHANNELS_PER_OWNER: usize = 8;
pub const MAX_TIMERS_PER_OWNER: usize = 8;
pub const PURPLE_MAX_SHM_REGIONS: usize = 16;
pub const PURPLE_SHM_MAX_PAGES: usize = 256;
pub const ETH_MIN_FRAME_LEN: usize = 14;
pub const ETH_MAX_FRAME_LEN: usize = 1518;
pub const VGA_INPUT_STATUS_1: u16 = 0x03DA;
pub const KERNEL_VERSION_MAJOR: u16 = 0;
pub const KERNEL_VERSION_MINOR: u16 = 5;
pub const KERNEL_VERSION_PATCH: u16 = 0;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleChanStat {
    pub id: u32,
    pub messages_queued: u32,
    pub max_capacity: u32,
    pub readers_count: u32,
    pub writers_count: u32,
    pub _reserved: u32,
    pub total_messages_sent: u64,
    pub total_messages_recv: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleWallClock {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub _pad: u8,
    pub epoch_seconds: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleNetDevInfo {
    pub mac: [u8; 6],
    pub link_speed_mbps: u16,
    pub ip: [u8; 4],
    pub subnet: [u8; 4],
    pub gateway: [u8; 4],
    pub mtu: u16,
    pub link_up: u8,
    pub driver_type: u8,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleNetStats {
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub tx_dropped: u64,
    pub rx_dropped: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleDeviceDesc {
    pub id: u32,
    pub category: u32,
    pub state: u32,
    pub irq: u8,
    pub bus_str: [u8; 8],
    pub name_str: [u8; 16],
    pub vendor_str: [u8; 24],
    pub model_str: [u8; 32],
    pub address: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleMemMetrics {
    pub total_frames: u64,
    pub free_frames: u64,
    pub allocated_frames: u64,
    pub reserved_frames: u64,
    pub frame_size: u64,
    pub heap_allocated_bytes: u64,
    pub heap_total_bytes: u64,
    pub _reserved: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleSysTelemetry {
    pub uptime_ticks: u64,
    pub online_cpus: u32,
    pub active_tasks: u32,
    pub total_context_switches: u64,
    pub kernel_version_major: u16,
    pub kernel_version_minor: u16,
    pub kernel_version_patch: u16,
    pub _reserved: u16,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleIntegrityReport {
    pub verified_components: u32,
    pub total_components: u32,
    pub tampered_components: u32,
    pub is_trusted: u32,
    pub timestamp_epoch: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurplePciDeviceInfo {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub irq_line: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_id: u8,
    pub subclass_id: u8,
    pub prog_if: u8,
    pub _pad: u8,
    pub bar0: u32,
    pub bar1: u32,
    pub bar2: u32,
    pub bar3: u32,
    pub bar4: u32,
    pub bar5: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleStorageDevInfo {
    pub dev_index: u32,
    pub block_size: u32,
    pub total_blocks: u64,
    pub category: u32,
    pub name: [u8; 32],
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleMouseState {
    pub x: i32,
    pub y: i32,
    pub buttons: u32,
    pub scroll_delta: i32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleInputEvent {
    pub event_type: u16,
    pub keycode: u8,
    pub ascii: u8,
    pub modifiers: u16,
    pub data1: i32,
    pub data2: i32,
    pub timestamp_ticks: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct PurpleTaskInfo {
    pub id: u32,
    pub state: u32,
    pub priority: u32,
    pub last_cpu: u32,
    pub time_slice_ticks: u32,
    pub ticks_remaining: u32,
    pub cpu_affinity: u64,
    pub is_user: u32,
    pub name: [u8; 16],
    pub cap_mask: u64,
}

/* =========================================================================
 * 4. INTERNAL KERNEL MANAGERS FOR NATIVE SUBSYSTEMS
 * ========================================================================= */

// Channel IPC
#[derive(Copy, Clone)]
struct PurpleMessage {
    len: usize,
    data: [u8; PURPLE_CHAN_MAX_MSG_LEN],
    sender_tid: u32,
}

impl PurpleMessage {
    const fn empty() -> Self {
        Self {
            len: 0,
            data: [0; PURPLE_CHAN_MAX_MSG_LEN],
            sender_tid: 0,
        }
    }
}

struct PurpleChannel {
    active: bool,
    queue: [PurpleMessage; PURPLE_CHAN_QUEUE_CAP],
    head: usize,
    tail: usize,
    count: usize,
    readers_count: u32,
    writers_count: u32,
    total_sent: u64,
    total_recv: u64,
    owner_pid: u32,
    owner_uid: u16,
}

impl PurpleChannel {
    const fn empty() -> Self {
        Self {
            active: false,
            queue: [PurpleMessage::empty(); PURPLE_CHAN_QUEUE_CAP],
            head: 0,
            tail: 0,
            count: 0,
            readers_count: 0,
            writers_count: 0,
            owner_pid: 0,
            owner_uid: 0,
            total_sent: 0,
            total_recv: 0,
        }
    }
}

static CHANNELS: Spinlock<[PurpleChannel; PURPLE_MAX_CHANNELS]> =
    Spinlock::new([const { PurpleChannel::empty() }; PURPLE_MAX_CHANNELS]);

// ============================================================================
// PurpleNative timers (SYS_PURPLE_TIMER_CREATE / TIMER_CANCEL).
// Deadlines are PIT ticks (100 Hz). On expiry the owner task gets SIGALRM
// (signal 14) pending; periodic timers re-arm from their original schedule.
// ============================================================================

pub const PURPLE_MAX_TIMERS: usize = 16;

#[derive(Copy, Clone)]
struct PurpleTimer {
    active: bool,
    owner_pid: u32,
    deadline_tick: u64,
    period_ticks: u64,
}

impl PurpleTimer {
    const EMPTY: Self = Self {
        active: false,
        owner_pid: 0,
        deadline_tick: 0,
        period_ticks: 0,
    };
}

static PURPLE_TIMERS: Spinlock<[PurpleTimer; PURPLE_MAX_TIMERS]> =
    Spinlock::new([PurpleTimer::EMPTY; PURPLE_MAX_TIMERS]);

/// Called from the scheduler tick. Fires due timers exactly once per period
/// by setting the owner's SIGALRM pending bit.
pub fn on_timer_tick() {
    let now = pit::get_ticks();
    let mut owners = [0u32; PURPLE_MAX_TIMERS];
    let mut fired = 0usize;
    {
        let mut timers = PURPLE_TIMERS.lock();
        for timer in timers.iter_mut() {
            if timer.active && now >= timer.deadline_tick {
                owners[fired] = timer.owner_pid;
                fired += 1;
                if timer.period_ticks > 0 {
                    // Re-arm on the original schedule, skipping missed periods.
                    let missed = (now - timer.deadline_tick) / timer.period_ticks + 1;
                    timer.deadline_tick = timer
                        .deadline_tick
                        .saturating_add(missed.saturating_mul(timer.period_ticks));
                } else {
                    *timer = PurpleTimer::EMPTY;
                }
            }
        }
    }
    if fired == 0 {
        return;
    }
    let mut dead_owners = [0u32; PURPLE_MAX_TIMERS];
    let mut dead_count = 0usize;
    {
        let mut s = SCHED.lock();
        for owner in owners[..fired].iter() {
            let mut alive = false;
            for t in s.tasks.iter_mut() {
                if t.id == *owner
                    && !matches!(t.state, TaskState::Unused | TaskState::Terminated)
                {
                    t.sig_pending |= 1u64 << (crate::kernel::posix::SIGALRM - 1);
                    alive = true;
                }
            }
            // K-07: never signal a zombie; reclaim its timer instead.
            if !alive && !dead_owners.contains(owner) {
                dead_owners[dead_count] = *owner;
                dead_count += 1;
            }
        }
    }
    if dead_count > 0 {
        let mut timers = PURPLE_TIMERS.lock();
        for timer in timers.iter_mut() {
            if timer.active && dead_owners[..dead_count].contains(&timer.owner_pid) {
                *timer = PurpleTimer::EMPTY;
            }
        }
    }
}

// Network Telemetry
static NET_STATS: Spinlock<PurpleNetStats> = Spinlock::new(PurpleNetStats {
    tx_packets: 0,
    rx_packets: 0,
    tx_bytes: 0,
    rx_bytes: 0,
    tx_dropped: 0,
    rx_dropped: 0,
});

// Framebuffer direct rendering lock
static FB_ACQUIRED_BY: Spinlock<Option<u32>> = Spinlock::new(None);

/* =========================================================================
 * 5. SAFE MEMORY TRANSFER UTILITIES (USER / KERNEL DUAL MODE)
 * ========================================================================= */

/// Raw global input (key/mouse queues) is single-seat physical input:
/// only the focused window's owner task or a SYS_ADMIN caller may
/// read it; non-admin callers are denied while the desktop is locked
/// (U-03: the
/// previously-focused app must not harvest PIN digits typed at the
/// lock screen; same-uid sibling tasks get nothing either).
/// Kernel-internal input paths do not use dispatch.
fn input_focus_ok() -> bool {
    let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
    if is_admin {
        return true;
    }
    if crate::kernel::desktop_lock::is_locked() {
        return false;
    }
    let Some(owner_tid) = crate::compositor::focused_owner_tid() else {
        return false;
    };
    owner_tid == current_task_id()
}

/// U-03 atomic variant for consuming handlers: caller holds the
/// returned COMPOSITOR guard across check + keyboard pop so focus
/// (set only under that lock) and lock state cannot change between
/// authorization and consumption. SYS_ADMIN is precomputed by the
/// caller to keep lock order COMPOSITOR-only here.
fn input_focus_ok_with_engine(
    engine: &crate::compositor::CompositorEngine,
    is_admin: bool,
) -> bool {
    if is_admin {
        return true;
    }
    if crate::kernel::desktop_lock::is_locked() {
        return false;
    }
    let Some(fid) = engine.focused_window_id else {
        return false;
    };
    engine
        .windows
        .iter()
        .flatten()
        .find(|w| w.id == fid)
        .and_then(|w| w.owner)
        .is_some_and(|owner| owner == current_task_id())
}

fn is_caller_user() -> bool {
    let cpu_id = task::get_current_cpu();
    let s = SCHED.lock();
    s.current[cpu_id]
        .map(|idx| s.tasks[idx].is_user)
        .unwrap_or(false)
}

fn current_task_id() -> u32 {
    task::get_current_task_id()
}

/// Returns `(cr3, is_user)` for the calling task, for address-space syscalls
/// such as SHM_MAP which must refuse to operate on the kernel's own PML4.
fn current_task_pml4() -> (u64, bool) {
    let cpu_id = task::get_current_cpu();
    let s = SCHED.lock();
    match s.current[cpu_id] {
        Some(idx) => (s.tasks[idx].cr3, s.tasks[idx].is_user),
        None => (0, false),
    }
}

fn current_task_has_cap_quiet(cap: u64) -> (bool, u32) {
    let cpu_id = task::get_current_cpu();
    let s = SCHED.lock();
    let idx = match s.current[cpu_id] {
        Some(idx) => idx,
        None => return (false, 0),
    };
    let current = &s.tasks[idx];
    ((current.cap_mask & cap) == cap, current.id)
}

fn current_task_uid() -> u16 {
    current_task_uid_opt().unwrap_or(0)
}

/// K-03 administrative caller: SYS_ADMIN capability or uid 0 (root).
/// Kernel tasks carry PURPLE_CAP_ALL, so kernel-internal callers pass.
fn caller_is_admin() -> bool {
    current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN).0 || current_task_uid_opt() == Some(0)
}

/// Fail-closed identity: `None` when no task is current on this CPU.
/// Ownership checks must treat `None` as denial, never as root.
fn current_task_uid_opt() -> Option<u16> {
    let cpu_id = task::get_current_cpu();
    let s = SCHED.lock();
    s.current[cpu_id].map(|idx| s.tasks[idx].uid)
}

/// Channel access: only the creating task under its creating identity
/// (pid **and** uid must match — a task whose identity was switched via
/// `set_current_account` does not retain its previous channels), root,
/// or a SYS_ADMIN holder.
fn chan_owner_ok(ch: &PurpleChannel) -> bool {
    let caller_uid = match current_task_uid_opt() {
        Some(u) => u,
        None => {
            crate::crypto::audit::record(
                crate::crypto::audit::AuditKind::UserSepDenied,
                current_task_id(),
                ch.owner_pid as u64,
                "channel access denied",
            );
            return false;
        }
    };
    if (ch.owner_pid == current_task_id() && ch.owner_uid == caller_uid)
        || caller_uid == 0
        || current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN).0
    {
        return true;
    }
    crate::crypto::audit::record(
        crate::crypto::audit::AuditKind::UserSepDenied,
        current_task_id(),
        ch.owner_pid as u64,
        "channel access denied",
    );
    false
}

/// SHM access: only regions owned by the caller's user (or root/SYS_ADMIN).
fn shm_owner_ok(slot: usize) -> bool {
    match crate::kernel::ipc::shm_owner(slot) {
        Some((_, owner_uid)) => {
            let caller = match current_task_uid_opt() {
                Some(u) => u,
                None => {
                    crate::crypto::audit::record(
                        crate::crypto::audit::AuditKind::UserSepDenied,
                        current_task_id(),
                        slot as u64,
                        "shm access denied",
                    );
                    return false;
                }
            };
            if caller == 0
                || caller == owner_uid
                || current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN).0
            {
                return true;
            }
            crate::crypto::audit::record(
                crate::crypto::audit::AuditKind::UserSepDenied,
                current_task_id(),
                slot as u64,
                "shm access denied",
            );
            false
        }
        None => false,
    }
}

pub(crate) fn task_has_cap(cap: u64) -> bool {
    current_task_has_cap_quiet(cap).0
}

/// Syscall-gate check for capability-guarded kernel entry points: Ring 3
/// callers must hold `cap`; kernel tasks carry `PURPLE_CAP_ALL` and pass.
pub fn caller_may_use(cap: u64) -> bool {
    !is_caller_user() || current_task_has_cap_quiet(cap).0
}

fn current_task_has_cap(cap: u64) -> bool {
    let (allowed, tid) = current_task_has_cap_quiet(cap);
    if !allowed {
        crate::crypto::audit::record(
            crate::crypto::audit::AuditKind::CapDenied,
            tid,
            cap,
            "cap_denied",
        );
    }
    allowed
}

pub fn release_fb_for_task(tid: u32) {
    let mut acq = FB_ACQUIRED_BY.lock();
    if *acq == Some(tid) {
        *acq = None;
    }
}

/* =========================================================================
 * K-07 shared-resource cleanup on task death
 * ========================================================================= */

/// Deferred releases queued while SCHED is held (reclaim_task_at);
/// drained from exit/epilogue/wait4 paths that hold no SCHED lock,
/// which keeps lock order SCHED -> CHANNELS impossible.
static PENDING_RELEASES: Spinlock<([u32; MAX_TASKS], usize)> =
    Spinlock::new(([0; MAX_TASKS], 0));

pub fn queue_task_release(tid: u32) {
    if tid == 0 {
        return;
    }
    let mut q = PENDING_RELEASES.lock();
    let len = q.1;
    if len < MAX_TASKS && !q.0[..len].contains(&tid) {
        q.0[len] = tid;
        q.1 = len + 1;
    }
}

pub fn drain_pending_releases() {
    loop {
        let tid = {
            let mut q = PENDING_RELEASES.lock();
            if q.1 == 0 {
                return;
            }
            q.1 -= 1;
            q.0[q.1]
        };
        release_task_resources(tid);
    }
}

/// Free every purple-registry resource owned by a dead task:
/// channels, timers, SHM attachments/regions, futex wait slots.
/// Idempotent. Callers must NOT hold SCHED (channel/timer locks).
pub fn release_task_resources(tid: u32) {
    if tid == 0 {
        return;
    }
    {
        let mut channels = CHANNELS.lock();
        for ch in channels.iter_mut() {
            if ch.active && ch.owner_pid == tid {
                *ch = PurpleChannel::empty();
            }
        }
    }
    {
        let mut timers = PURPLE_TIMERS.lock();
        for timer in timers.iter_mut() {
            if timer.active && timer.owner_pid == tid {
                *timer = PurpleTimer::EMPTY;
            }
        }
    }
    crate::kernel::ipc::release_shm_for_task(tid);
    crate::kernel::posix::release_futex_for_task(tid);
}

/// K-01/SMAP: classify a pointer by its active mapping, not the
/// caller's privilege. A kernel caller passing a user VA must go
/// through validated uaccess (STAC/CLAC); a kernel caller passing a
/// supervisor buffer (identity-mapped heap/stack) takes the raw path
/// only after a present, supervisor-only mapping check. Anything
/// unmapped fails closed instead of dereferencing blindly.
fn addr_mapped_as(addr: u64, len: usize, write: bool, want_user: bool) -> bool {
    use crate::mm::vmm::{PAGE_PRESENT, PAGE_USER, PAGE_WRITABLE};
    if addr == 0 || len == 0 {
        return false;
    }
    let end = match addr.checked_add(len as u64) {
        Some(e) => e,
        None => return false,
    };
    if want_user && (addr < uaccess::USER_SPACE_MIN || end > uaccess::USER_SPACE_MAX) {
        return false;
    }
    let pml4 = uaccess::get_active_pml4();
    if pml4.is_null() {
        return false;
    }
    let mut page = addr & !0xFFF;
    let last = (end.saturating_sub(1)) & !0xFFF;
    loop {
        match crate::mm::vmm::get_mapping(pml4, page) {
            Some((_p, flags)) => {
                if (flags & PAGE_PRESENT) == 0
                    || ((flags & PAGE_USER) != 0) != want_user
                    || (write && want_user && (flags & PAGE_WRITABLE) == 0)
                {
                    return false;
                }
            }
            None => return false,
        }
        if page == last {
            return true;
        }
        page += 4096;
    }
}

pub fn safe_copy_to_user(kernel_src: &[u8], user_dst: u64) -> Result<(), i64> {
    if kernel_src.is_empty() {
        return Ok(());
    }
    if user_dst == 0 {
        return Err(-EFAULT);
    }
    if is_caller_user()
        || user_dst < uaccess::USER_SPACE_MAX
        || addr_mapped_as(user_dst, kernel_src.len(), true, true)
    {
        uaccess::copy_to_user(kernel_src, user_dst)
    } else if addr_mapped_as(user_dst, kernel_src.len(), true, false) {
        unsafe {
            core::ptr::copy_nonoverlapping(
                kernel_src.as_ptr(),
                user_dst as *mut u8,
                kernel_src.len(),
            );
        }
        Ok(())
    } else {
        Err(-EFAULT)
    }
}

pub fn safe_copy_from_user(user_src: u64, kernel_dst: &mut [u8]) -> Result<(), i64> {
    if kernel_dst.is_empty() {
        return Ok(());
    }
    if user_src == 0 {
        return Err(-EFAULT);
    }
    if is_caller_user()
        || user_src < uaccess::USER_SPACE_MAX
        || addr_mapped_as(user_src, kernel_dst.len(), false, true)
    {
        uaccess::copy_from_user(user_src, kernel_dst)
    } else if addr_mapped_as(user_src, kernel_dst.len(), false, false) {
        unsafe {
            core::ptr::copy_nonoverlapping(
                user_src as *const u8,
                kernel_dst.as_mut_ptr(),
                kernel_dst.len(),
            );
        }
        Ok(())
    } else {
        Err(-EFAULT)
    }
}

/* =========================================================================
 * 6. BACKWARD COMPATIBLE EXPORTS
 * ========================================================================= */
pub fn get_wall_clock() -> WallTime {
    get_time()
}

pub fn get_system_ticks() -> u64 {
    get_ticks()
}

/* =========================================================================
 * 7. DISPATCH NATIVE SYSTEM CALLS
 * ========================================================================= */

#[inline]
pub fn dispatch_native_syscall(
    sys_no: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
) -> i64 {
    task::record_current_syscall();
    match sys_no {
        /* =====================================================================
         * Category 1: Linear Framebuffer & 2D/3D GPU Acceleration
         * ===================================================================== */
        SYS_PURPLE_FB_GET_INFO => {
            if let Some((w, h, pitch, bpp, fb_phys)) = video::get_fb_info() {
                let info = PurpleFbInfo {
                    width: w as u32,
                    height: h as u32,
                    pitch: pitch as u32,
                    bpp: bpp as u32,
                    // K-02: geometry is public; the physical framebuffer
                    // address (== kernel VA, identity mapped) is only
                    // disclosed to admin callers (uid 0 / SYS_ADMIN,
                    // incl. kernel tasks). User rendering goes through
                    // FB_ACQUIRE/compositor.
                    fb_phys: if caller_is_admin() { fb_phys } else { 0 },
                    flags: 0x01, // LFB active
                    _reserved: [0; 2],
                };
                let slice = unsafe {
                    core::slice::from_raw_parts(
                        &info as *const PurpleFbInfo as *const u8,
                        core::mem::size_of::<PurpleFbInfo>(),
                    )
                };
                match safe_copy_to_user(slice, a1) {
                    Ok(()) => 0,
                    Err(e) => e,
                }
            } else {
                -ENODEV
            }
        }

        SYS_PURPLE_FB_ACQUIRE => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            let tid = current_task_id();
            let mut acq = FB_ACQUIRED_BY.lock();
            match *acq {
                Some(owner) if owner != tid => -EBUSY,
                _ => {
                    *acq = Some(tid);
                    0
                }
            }
        }

        SYS_PURPLE_FB_RELEASE => {
            let tid = current_task_id();
            let mut acq = FB_ACQUIRED_BY.lock();
            if *acq == Some(tid) {
                *acq = None;
                0
            } else {
                -EPERM
            }
        }

        SYS_PURPLE_FB_FLIP => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            if !crate::drivers::gpu::GPU.lock().double_buffered {
                return -EOPNOTSUPP;
            }
            if a1 != 0 {
                let mut timeout = MAX_FRAMEBUFFER_RETRACE_POLLS;
                while timeout > 0 {
                    let status = unsafe { crate::arch::x86_64::io::inb(VGA_INPUT_STATUS_1) };
                    if (status & 0x08) != 0 {
                        break;
                    }
                    timeout -= 1;
                    core::hint::spin_loop();
                }
                if timeout == 0 {
                    return -EAGAIN;
                }
            }
            crate::drivers::gpu::GPU.lock().flip_page();
            0
        }

        SYS_PURPLE_GPU_CLEAR => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            if !video::is_available() {
                return -ENODEV;
            }
            video::clear_screen(a1 as u32);
            0
        }

        SYS_PURPLE_GPU_RECT_FILL => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            if !video::is_available() {
                return -ENODEV;
            }
            let mut rect = PurpleGpuRect::default();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut rect as *mut PurpleGpuRect as *mut u8,
                    core::mem::size_of::<PurpleGpuRect>(),
                )
            };
            if let Err(e) = safe_copy_from_user(a1, slice) {
                return e;
            }
            video::draw_rect(
                rect.x as usize,
                rect.y as usize,
                rect.width as usize,
                rect.height as usize,
                rect.color,
            );
            0
        }

        SYS_PURPLE_GPU_BLIT => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            if !video::is_available() {
                return -ENODEV;
            }
            let mut blit = PurpleGpuBlit::default();
            let slice = unsafe {
                core::slice::from_raw_parts_mut(
                    &mut blit as *mut PurpleGpuBlit as *mut u8,
                    core::mem::size_of::<PurpleGpuBlit>(),
                )
            };
            if let Err(e) = safe_copy_from_user(a1, slice) {
                return e;
            }
            let width = blit.width as usize;
            let height = blit.height as usize;
            let pitch = blit.src_pitch as usize;
            let row_bytes = match width.checked_mul(core::mem::size_of::<u32>()) {
                Some(bytes) => bytes,
                None => return -EOVERFLOW,
            };
            if width == 0 || height == 0 || pitch < row_bytes {
                return -EINVAL;
            }
            let source_span = match (height - 1)
                .checked_mul(pitch)
                .and_then(|offset| offset.checked_add(row_bytes))
            {
                Some(bytes) => bytes,
                None => return -EOVERFLOW,
            };
            if source_span > isize::MAX as usize {
                return -E2BIG;
            }
            let mut copied = 0usize;
            let mut row_buffer = [0u32; 1024];
            for row in 0..height {
                let source_row = match (row as u64)
                    .checked_mul(pitch as u64)
                    .and_then(|offset| blit.src_ptr.checked_add(offset))
                {
                    Some(address) => address,
                    None => return -EOVERFLOW,
                };
                let mut column = 0usize;
                while column < width {
                    let count = (width - column).min(row_buffer.len());
                    let byte_count = count * core::mem::size_of::<u32>();
                    let source = match source_row.checked_add((column * 4) as u64) {
                        Some(address) => address,
                        None => return -EOVERFLOW,
                    };
                    let bytes = unsafe {
                        core::slice::from_raw_parts_mut(
                            row_buffer.as_mut_ptr() as *mut u8,
                            byte_count,
                        )
                    };
                    if let Err(e) = safe_copy_from_user(source, bytes) {
                        return e;
                    }
                    let draw_x = (blit.dst_x as usize).saturating_add(column);
                    let draw_y = (blit.dst_y as usize).saturating_add(row);
                    let drawn =
                        video::blit_rect(&row_buffer[..count], draw_x, draw_y, count, 1, count);
                    copied = copied.saturating_add(drawn);
                    column += count;
                }
            }
            copied as i64
        }

        SYS_PURPLE_GPU_DRAW_LINE => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                return -EPERM;
            }
            if !video::is_available() {
                return -ENODEV;
            }
            let x0 = a1 as usize;
            let y0 = a2 as usize;
            let x1 = a3 as usize;
            let y1 = a4 as usize;
            if x0 >= video::get_width()
                || x1 >= video::get_width()
                || y0 >= video::get_height()
                || y1 >= video::get_height()
            {
                return -EINVAL;
            }
            let color = a5 as u32;
            video::draw_line(x0, y0, x1, y1, color);
            0
        }

        SYS_PURPLE_GPU_SUBMIT_3D => {
            if a1 >= 0x10 {
                let allowed = !is_caller_user()
                    || current_task_has_cap(PURPLE_CAP_DIRECT_GPU)
                    || crate::kernel::task::current_native().is_some();
                if !allowed {
                    return -EPERM;
                }
                match a1 {
                    // Opcode 0x10: Render Aegis3D scene into user-provided ARGB8888 buffer (a2 = *RenderSceneParams)
                    0x10 => {
                        let mut params = crate::drivers::gpu3d::RenderSceneParams::default();
                        let p_slice = unsafe {
                            core::slice::from_raw_parts_mut(
                                &mut params as *mut crate::drivers::gpu3d::RenderSceneParams
                                    as *mut u8,
                                core::mem::size_of::<crate::drivers::gpu3d::RenderSceneParams>(),
                            )
                        };
                        if let Err(e) = safe_copy_from_user(a2, p_slice) {
                            return e;
                        }
                        if !(32..=800).contains(&params.width)
                            || !(32..=600).contains(&params.height)
                        {
                            return -EINVAL;
                        }
                        let byte_len = (params.width as usize) * (params.height as usize) * 4;
                        if is_caller_user() {
                            if let Err(e) = uaccess::validate_user_range(params.target_ptr, byte_len, true) {
                                return e;
                            }
                        } else if params.target_ptr == 0 {
                            return -EFAULT;
                        }
                        let copy_res = crate::drivers::gpu3d::with_rendered_scene(&params, |pixels| {
                            let bytes = unsafe {
                                core::slice::from_raw_parts(pixels.as_ptr() as *const u8, byte_len)
                            };
                            safe_copy_to_user(bytes, params.target_ptr)
                        });
                        match copy_res {
                            Ok(()) => {
                                crate::drivers::gpu_accel::GPU_3D.lock().submitted_batches += 1;
                                0
                            }
                            Err(e) => e,
                        }
                    }
                    // Opcode 0x11: Query Aegis3D pipeline telemetry (a2 = *mut Purple3dStats)
                    0x11 => {
                        let stats = crate::drivers::gpu3d::get_stats();
                        let slice = unsafe {
                            core::slice::from_raw_parts(
                                &stats as *const crate::drivers::gpu3d::Purple3dStats as *const u8,
                                core::mem::size_of::<crate::drivers::gpu3d::Purple3dStats>(),
                            )
                        };
                        match safe_copy_to_user(slice, a2) {
                            Ok(()) => 0,
                            Err(e) => e,
                        }
                    }
                    // Opcode 0x12: Custom user Vertex3D + u16 index mesh render
                    0x12 => {
                        let mut params = crate::drivers::gpu3d::RenderSceneParams::default();
                        let p_slice = unsafe {
                            core::slice::from_raw_parts_mut(
                                &mut params as *mut crate::drivers::gpu3d::RenderSceneParams
                                    as *mut u8,
                                core::mem::size_of::<crate::drivers::gpu3d::RenderSceneParams>(),
                            )
                        };
                        if let Err(e) = safe_copy_from_user(a2, p_slice) {
                            return e;
                        }
                        if !(32..=800).contains(&params.width)
                            || !(32..=600).contains(&params.height)
                            || !(3..=4096).contains(&a4)
                            || !(3..=12288).contains(&a6)
                            || a6 % 3 != 0
                        {
                            return -EINVAL;
                        }
                        let byte_len = (params.width as usize) * (params.height as usize) * 4;
                        if is_caller_user() {
                            if let Err(e) = uaccess::validate_user_range(params.target_ptr, byte_len, true) {
                                return e;
                            }
                        } else if params.target_ptr == 0 {
                            return -EFAULT;
                        }
                        let mut verts = alloc::vec![
                            crate::drivers::gpu3d::Vertex3D::new(
                                crate::drivers::gpu3d::Vec3::ZERO,
                                crate::drivers::gpu3d::Vec3::ZERO,
                                0,
                                0,
                                0,
                            );
                            a4 as usize
                        ];
                        let v_bytes = unsafe {
                            core::slice::from_raw_parts_mut(
                                verts.as_mut_ptr() as *mut u8,
                                verts.len() * core::mem::size_of::<crate::drivers::gpu3d::Vertex3D>(),
                            )
                        };
                        if let Err(e) = safe_copy_from_user(a3, v_bytes) {
                            return e;
                        }
                        let mut indices = alloc::vec![0u16; a6 as usize];
                        let i_bytes = unsafe {
                            core::slice::from_raw_parts_mut(
                                indices.as_mut_ptr() as *mut u8,
                                indices.len() * core::mem::size_of::<u16>(),
                            )
                        };
                        if let Err(e) = safe_copy_from_user(a5, i_bytes) {
                            return e;
                        }
                        let copy_res = crate::drivers::gpu3d::with_rendered_custom(
                            &params,
                            &verts,
                            &indices,
                            |pixels| {
                                let bytes = unsafe {
                                    core::slice::from_raw_parts(
                                        pixels.as_ptr() as *const u8,
                                        byte_len,
                                    )
                                };
                                safe_copy_to_user(bytes, params.target_ptr)
                            },
                        );
                        match copy_res {
                            Ok(()) => {
                                crate::drivers::gpu_accel::GPU_3D.lock().submitted_batches += 1;
                                0
                            }
                            Err(e) => e,
                        }
                    }
                    // Opcodes 0x20..0x2c: Aegis3D Ring-3 service ABI.
                    // Context ownership still comes from the authenticated
                    // task identity, never from the request arguments.
                    0x20..=0x2d => {
                        return crate::drivers::aegis3d::dispatch_syscall(
                            a1,
                            a2,
                            a3,
                            a4,
                            a5,
                            a6,
                            current_task_id(),
                            current_task_uid(),
                        );
                    }
                    _ => -EINVAL,
                }
            } else {
                if !current_task_has_cap(PURPLE_CAP_DIRECT_GPU) {
                    return -EPERM;
                }
                let mut gpu_3d = crate::drivers::gpu_accel::GPU_3D.lock();
                if !gpu_3d.is_ready {
                    return -ENODEV;
                }
                match a1 {
                    // Opcode 1: Intel draw triangles (a2 = vertex_count, a3 = start_vertex)
                    1 => {
                        let (Ok(count), Ok(start)) = (u32::try_from(a2), u32::try_from(a3)) else {
                            return -EINVAL;
                        };
                        if count == 0 || start.checked_add(count).is_none() {
                            return -EINVAL;
                        }
                        gpu_3d
                            .intel_submit_draw_triangles(count, start)
                            .err()
                            .unwrap_or(0)
                    }
                    // Opcode 2: AMD sequential vertices (a2 = vertex_count).
                    2 => {
                        let Ok(count) = u32::try_from(a2) else {
                            return -EINVAL;
                        };
                        if count == 0 {
                            return -EINVAL;
                        }
                        gpu_3d.amd_submit_pm4_draw(count).err().unwrap_or(0)
                    }
                    // Opcode 3: NVIDIA Pushbuffer draw (a2 = vertex_count)
                    3 => {
                        let Ok(count) = u32::try_from(a2) else {
                            return -EINVAL;
                        };
                        match gpu_3d.nvgd_submit_pushbuffer_draw(count) {
                            Ok(()) => 0,
                            Err(_) => -EINVAL,
                        }
                    }
                    // Opcode 4: Raw DWORD batch buffer stream (a2 = user_ptr, a3 = dword_count)
                    4 => {
                        if gpu_3d.gpu_type != crate::drivers::gpu_accel::AccelGpuType::Nvgd {
                            return -EOPNOTSUPP;
                        }
                        let count = a3 as usize;
                        if count == 0 || count > 1024 {
                            return -EINVAL;
                        }
                        let mut batch = [0u32; 256];
                        let mut offset = 0usize;
                        while offset < count {
                            let chunk = (count - offset).min(batch.len());
                            let user_src = match a2.checked_add((offset * 4) as u64) {
                                Some(addr) => addr,
                                None => return -EOVERFLOW,
                            };
                            let slice = unsafe {
                                core::slice::from_raw_parts_mut(
                                    batch.as_mut_ptr() as *mut u8,
                                    chunk * 4,
                                )
                            };
                            if let Err(e) = safe_copy_from_user(user_src, slice) {
                                return e;
                            }
                            for i in 0..chunk {
                                unsafe { gpu_3d.write_dword(batch[i]) };
                            }
                            offset += chunk;
                        }
                        gpu_3d.ring_doorbell();
                        gpu_3d.submitted_batches += 1;
                        0
                    }
                    _ => -EINVAL,
                }
            }
        }

        SYS_PURPLE_GPU_GET_CAPS => {
            // Lock order across the tree is GPU_3D then GPU (gpu_accel's
            // submission path takes GPU_3D and then reaches GPU), so never
            // hold GPU while acquiring GPU_3D here.
            let gpu_3d = crate::drivers::gpu_accel::GPU_3D.lock();
            let gpu = crate::drivers::gpu::GPU.lock();
            let mut flags = if gpu.is_ready { 0x01 } else { 0 }; // 0x01: 2D linear framebuffer
            flags |= 0x04; // 0x04: Aegis3D Unified 3D Pipeline Active
            let vendor_id;
            let device_id;
            let mut name = [0u8; 32];
            if gpu_3d.is_ready {
                flags |= 0x02; // 0x02: Hardware 3D Acceleration available
                vendor_id = gpu_3d.vendor_id;
                device_id = gpu_3d.device_id;
                let drv_name: &[u8] = match gpu_3d.gpu_type {
                    crate::drivers::gpu_accel::AccelGpuType::Igd => b"Intel igd 3D Accel",
                    crate::drivers::gpu_accel::AccelGpuType::Radeongd => b"AMD radeongd 3D Accel",
                    crate::drivers::gpu_accel::AccelGpuType::Nvgd => b"NVIDIA nvgd 3D Accel",
                    _ => b"PurpleOS Hardware 3D",
                };
                name[..drv_name.len()].copy_from_slice(drv_name);
            } else {
                vendor_id = gpu.vendor_id;
                device_id = gpu.device_id;
                let dev_name = b"PurpleOS Aegis3D + FB";
                name[..dev_name.len()].copy_from_slice(dev_name);
            }
            drop(gpu);
            drop(gpu_3d);
            let caps = PurpleGpuCaps {
                vendor_id,
                device_id,
                flags,
                max_texture_dim: 4096,
                vram_bytes: 16 * 1024 * 1024,
                name,
            };
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &caps as *const PurpleGpuCaps as *const u8,
                    core::mem::size_of::<PurpleGpuCaps>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        /* =====================================================================
         * Category 2: Digital Audio Processing & Hardware DSP
         * ===================================================================== */
        SYS_PURPLE_AUDIO_GET_CAPS => {
            let hda = audio::HDA.lock();
            let num_codecs = hda.num_codecs as u32;
            let is_ready = hda.is_ready;
            drop(hda);

            let caps = PurpleAudioCaps {
                sample_rates_mask: if is_ready { AUDIO_RATE_MASK_44100 } else { 0 },
                bit_depths_mask: if is_ready { AUDIO_DEPTH_MASK_16 } else { 0 },
                channels: if is_ready { 2 } else { 0 },
                current_volume: audio::get_volume() as u32,
                is_hardware_ready: if is_ready && num_codecs > 0 { 1 } else { 0 },
                codecs_count: num_codecs,
                dma_ring_bytes: crate::drivers::audio::HDA_DMA_BUFFER_SIZE as u32,
                _reserved: 0,
            };
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &caps as *const PurpleAudioCaps as *const u8,
                    core::mem::size_of::<PurpleAudioCaps>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_AUDIO_STREAM_START => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_AUDIO) {
                return -EPERM;
            }
            crate::drivers::serial::println("ABI: SYS_PURPLE_AUDIO_STREAM_START invoked");
            crate::drivers::audio::start_stream();
            0
        }

        SYS_PURPLE_AUDIO_STREAM_STOP => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_AUDIO) {
                return -EPERM;
            }
            crate::drivers::serial::println("ABI: SYS_PURPLE_AUDIO_STREAM_STOP invoked");
            crate::drivers::audio::stop_stream();
            0
        }

        SYS_PURPLE_AUDIO_SUBMIT_PCM => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_AUDIO) {
                return -EPERM;
            }
            let buf_ptr = a1;
            let len = a2 as usize;
            if len == 0 {
                return 0;
            }
            let chunk_len = len.min(crate::drivers::audio::HDA_DMA_BUFFER_SIZE);
            let mut bounce = [0u8; 4096];
            let mut submitted = 0usize;
            while submitted < chunk_len {
                let piece = (chunk_len - submitted).min(bounce.len());
                let src_addr = match buf_ptr.checked_add(submitted as u64) {
                    Some(addr) => addr,
                    None => return -EFAULT,
                };
                if let Err(e) = safe_copy_from_user(src_addr, &mut bounce[..piece]) {
                    return if submitted > 0 { submitted as i64 } else { e };
                }
                let written = crate::drivers::audio::submit_pcm(&bounce[..piece]);
                submitted += written;
                if written < piece {
                    break;
                }
            }
            submitted as i64
        }

        SYS_PURPLE_AUDIO_SET_VOLUME => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_AUDIO) {
                return -EPERM;
            }
            let vol = (a1 as u32).min(100) as u8;
            audio::set_volume(vol);
            0
        }

        SYS_PURPLE_AUDIO_GET_VOLUME => audio::get_volume() as i64,

        SYS_PURPLE_AUDIO_PLAY_SYNTH_TONE => {
            if !current_task_has_cap(PURPLE_CAP_DIRECT_AUDIO) {
                return -EPERM;
            }
            if a1 == 0
                || a1 > crate::drivers::pit::PIT_MAX_TONE_FREQUENCY_HZ as u64
                || a2 > MAX_TONE_DURATION_MS
            {
                return -EINVAL;
            }
            play_tone(a1 as u32, a2 as u32);
            0
        }

        SYS_PURPLE_AUDIO_GET_POSITION => audio::get_stream_position() as i64,

        /* =====================================================================
         * Category 3: Low-Latency Zero-Copy IPC & Native Ring Channels
         * ===================================================================== */
        SYS_PURPLE_CHAN_CREATE => {
            let mut channels = CHANNELS.lock();
            // K-07: per-owner channel quota (live exhaustion guard).
            let caller = current_task_id();
            let owned = channels
                .iter()
                .filter(|c| c.active && c.owner_pid == caller)
                .count();
            if owned >= MAX_CHANNELS_PER_OWNER {
                return -ENOMEM;
            }
            for (i, ch) in channels.iter_mut().enumerate() {
                if !ch.active {
                    ch.active = true;
                    ch.head = 0;
                    ch.tail = 0;
                    ch.count = 0;
                    ch.readers_count = 1;
                    ch.writers_count = 1;
                    ch.total_sent = 0;
                    ch.total_recv = 0;
                    ch.owner_pid = current_task_id();
                    ch.owner_uid = current_task_uid();
                    return (i as i64) + 1; // 1-based channel descriptor
                }
            }
            -ENOMEM
        }

        SYS_PURPLE_CHAN_SEND => {
            let chan_id = a1 as usize;
            if chan_id == 0 || chan_id > PURPLE_MAX_CHANNELS {
                return -EINVAL;
            }
            let len = a3 as usize;
            if len == 0 || len > PURPLE_CHAN_MAX_MSG_LEN {
                return -EINVAL;
            }
            let mut msg_buf = [0u8; PURPLE_CHAN_MAX_MSG_LEN];
            if let Err(e) = safe_copy_from_user(a2, &mut msg_buf[..len]) {
                return e;
            }

            let mut channels = CHANNELS.lock();
            let ch = &mut channels[chan_id - 1];
            if !ch.active {
                return -EBADF;
            }
            if !chan_owner_ok(ch) {
                return -EPERM;
            }
            if ch.count >= PURPLE_CHAN_QUEUE_CAP {
                return -EAGAIN;
            }

            let slot = &mut ch.queue[ch.head];
            slot.len = len;
            slot.data[..len].copy_from_slice(&msg_buf[..len]);
            slot.sender_tid = current_task_id();
            ch.head = (ch.head + 1) % PURPLE_CHAN_QUEUE_CAP;
            ch.count += 1;
            ch.total_sent = ch.total_sent.saturating_add(1);
            len as i64
        }

        SYS_PURPLE_CHAN_RECV => {
            let chan_id = a1 as usize;
            if chan_id == 0 || chan_id > PURPLE_MAX_CHANNELS {
                return -EINVAL;
            }
            let max_len = a3 as usize;
            if max_len == 0 {
                return -EINVAL;
            }

            let mut channels = CHANNELS.lock();
            let ch = &mut channels[chan_id - 1];
            if !ch.active {
                return -EBADF;
            }
            if !chan_owner_ok(ch) {
                return -EPERM;
            }
            if ch.count == 0 {
                return -EAGAIN;
            }

            if is_caller_user() {
                if let Err(e) = uaccess::validate_user_range(a2, max_len, true) {
                    return e;
                }
            }
            let slot = &ch.queue[ch.tail];
            let copy_len = slot.len.min(max_len);
            let mut temp = [0u8; PURPLE_CHAN_MAX_MSG_LEN];
            temp[..copy_len].copy_from_slice(&slot.data[..copy_len]);

            // Deliver before consuming: a faulting destination must leave the
            // message queued for the next receive instead of losing it.
            if let Err(e) = safe_copy_to_user(&temp[..copy_len], a2) {
                return e;
            }
            ch.tail = (ch.tail + 1) % PURPLE_CHAN_QUEUE_CAP;
            ch.count -= 1;
            ch.total_recv = ch.total_recv.saturating_add(1);
            drop(channels);
            copy_len as i64
        }

        SYS_PURPLE_CHAN_CLOSE => {
            let chan_id = a1 as usize;
            if chan_id == 0 || chan_id > PURPLE_MAX_CHANNELS {
                return -EINVAL;
            }
            let mut channels = CHANNELS.lock();
            let ch = &mut channels[chan_id - 1];
            if !ch.active {
                return -EBADF;
            }
            if !chan_owner_ok(ch) {
                return -EPERM;
            }
            ch.active = false;
            ch.count = 0;
            0
        }

        SYS_PURPLE_CHAN_STAT => {
            let chan_id = a1 as usize;
            if chan_id == 0 || chan_id > PURPLE_MAX_CHANNELS {
                return -EINVAL;
            }
            let channels = CHANNELS.lock();
            let ch = &channels[chan_id - 1];
            if !ch.active {
                return -EBADF;
            }
            if !chan_owner_ok(ch) {
                return -EPERM;
            }
            let stat = PurpleChanStat {
                id: chan_id as u32,
                messages_queued: ch.count as u32,
                max_capacity: PURPLE_CHAN_QUEUE_CAP as u32,
                readers_count: ch.readers_count,
                writers_count: ch.writers_count,
                _reserved: 0,
                total_messages_sent: ch.total_sent,
                total_messages_recv: ch.total_recv,
            };
            drop(channels);

            let slice = unsafe {
                core::slice::from_raw_parts(
                    &stat as *const PurpleChanStat as *const u8,
                    core::mem::size_of::<PurpleChanStat>(),
                )
            };
            match safe_copy_to_user(slice, a2) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // SHM ABI (external IDs are 1-based, like channels):
        //   SHM_CREATE(key=a1, pages=a2)            -> id
        //   SHM_MAP(id=a1, vaddr=a2, writable=a3)   -> mapped vaddr
        //        a2 == 0 lets the kernel pick a free user range.
        //   SHM_UNMAP(id=a1, vaddr=a2)              -> 0
        SYS_PURPLE_SHM_CREATE => {
            let key = a1;
            let pages = a2 as usize;
            if a2 == 0 || a2 > crate::kernel::ipc::MAX_SHM_PAGES as u64 {
                return -EINVAL;
            }
            let owner = current_task_id();
            match crate::kernel::ipc::shm_create(key, pages, owner, current_task_uid()) {
                Ok(slot) => (slot + 1) as i64,
                Err("Invalid shared memory page count") => -EINVAL,
                Err(_) => -ENOMEM,
            }
        }

        SYS_PURPLE_SHM_MAP => {
            let ext_id = a1 as usize;
            if ext_id == 0 || ext_id > PURPLE_MAX_SHM_REGIONS || a3 > 1 {
                return -EINVAL;
            }
            let slot = ext_id - 1;
            let (cr3, is_user) = current_task_pml4();
            if !is_user || cr3 == 0 {
                return -EPERM;
            }
            if !shm_owner_ok(slot) {
                return -EPERM;
            }
            let pml4 = cr3 as *mut crate::mm::vmm::PageTable;
            // Resolve the page count first so a hint of 0 can be allocated.
            let vaddr = if a2 == 0 {
                let pages = match crate::kernel::ipc::shm_pages(slot) {
                    Some(p) => p,
                    None => return -EBADF,
                };
                match crate::kernel::ipc::find_free_user_range(pml4, pages) {
                    Some(addr) => addr,
                    None => return -ENOMEM,
                }
            } else {
                if a2 & 0xFFF != 0 {
                    return -EINVAL;
                }
                a2
            };
            match crate::kernel::ipc::shm_map(slot, pml4, vaddr, a3 != 0, current_task_id()) {
                Ok(_) => vaddr as i64,
                Err("Invalid SHM region") => -EBADF,
                Err("Unaligned SHM virtual address") => -EINVAL,
                Err(_) => -ENOMEM,
            }
        }

        SYS_PURPLE_SHM_UNMAP => {
            let ext_id = a1 as usize;
            if ext_id == 0 || ext_id > PURPLE_MAX_SHM_REGIONS {
                return -EINVAL;
            }
            let slot = ext_id - 1;
            let (cr3, is_user) = current_task_pml4();
            if !is_user || cr3 == 0 {
                return -EPERM;
            }
            if !shm_owner_ok(slot) {
                return -EPERM;
            }
            if a2 & 0xFFF != 0 {
                return -EINVAL;
            }
            let pml4 = cr3 as *mut crate::mm::vmm::PageTable;
            match crate::kernel::ipc::shm_unmap(slot, pml4, a2, current_task_id()) {
                Ok(()) => 0,
                Err("Invalid SHM region") => -EBADF,
                Err(_) => -ENOMEM,
            }
        }

        /* =====================================================================
         * Category 4: Multi-Core SMP Parallelism, Affinity & Execution Control
         * ===================================================================== */
        SYS_PURPLE_CPU_COUNT => smp::get_online_count() as i64,

        SYS_PURPLE_CPU_GET_CURRENT => smp::get_cpu_id() as i64,

        SYS_PURPLE_CPU_SET_AFFINITY => {
            if !current_task_has_cap(PURPLE_CAP_MULTI_CORE) {
                return -EPERM;
            }
            if a1 > u32::MAX as u64 {
                return -EINVAL;
            }
            let target_tid = a1 as u32;
            let mask = a2;
            let online = smp::get_online_count() as usize;
            let online_mask = if online >= u64::BITS as usize {
                u64::MAX
            } else {
                (1u64 << online) - 1
            };
            if mask == 0 || mask & !online_mask != 0 {
                return -EINVAL;
            }
            let (is_admin, _caller_tid) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);

            let mut s = SCHED.lock();
            let cpu_id = task::get_current_cpu();
            let cur_tid = s.current[cpu_id].map(|idx| s.tasks[idx].id).unwrap_or(0);
            let tid = if target_tid == 0 { cur_tid } else { target_tid };
            if tid != cur_tid && !is_admin {
                drop(s);
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            if tid == cur_tid && mask & (1u64 << cpu_id) == 0 {
                return -EINVAL;
            }
            for t in s.tasks.iter_mut() {
                if t.id == tid && t.state != TaskState::Unused {
                    t.cpu_affinity = mask;
                    return 0;
                }
            }
            -ESRCH
        }

        SYS_PURPLE_CPU_GET_AFFINITY => {
            if a1 > u32::MAX as u64 {
                return -EINVAL;
            }
            let target_tid = a1 as u32;
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            let caller_uid =
                crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
            let s = SCHED.lock();
            let cpu_id = task::get_current_cpu();
            let cur_tid = s.current[cpu_id].map(|idx| s.tasks[idx].id).unwrap_or(0);
            let tid = if target_tid == 0 { cur_tid } else { target_tid };

            for t in s.tasks.iter() {
                if t.id == tid && t.state != TaskState::Unused {
                    // Cross-user reads denied (same-uid or admin only),
                    // mirroring CPU_SET_AFFINITY.
                    if tid != cur_tid && t.uid != caller_uid && !is_admin {
                        drop(s);
                        let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                        return -EPERM;
                    }
                    return t.cpu_affinity as i64;
                }
            }
            -ESRCH
        }

        SYS_PURPLE_TASK_SET_PRIORITY => {
            if a1 > u32::MAX as u64 || a2 > 3 {
                return -EINVAL;
            }
            let target_tid = a1 as u32;
            let prio_val = a2 as u32;
            let prio = TaskPriority::from_u32(prio_val);
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            if prio == TaskPriority::High && !is_admin {
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            let mut s = SCHED.lock();
            let cpu_id = task::get_current_cpu();
            let cur_tid = s.current[cpu_id].map(|idx| s.tasks[idx].id).unwrap_or(0);
            let tid = if target_tid == 0 { cur_tid } else { target_tid };
            if tid != cur_tid && !is_admin {
                drop(s);
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            for t in s.tasks.iter_mut() {
                if t.id == tid && t.state != TaskState::Unused {
                    t.priority = prio;
                    return 0;
                }
            }
            -ESRCH
        }

        SYS_PURPLE_TASK_GET_PRIORITY => {
            if a1 > u32::MAX as u64 {
                return -EINVAL;
            }
            let target_tid = a1 as u32;
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            let caller_uid =
                crate::kernel::posix::posix_geteuid().clamp(0, u16::MAX as i64) as u16;
            let s = SCHED.lock();
            let cpu_id = task::get_current_cpu();
            let cur_tid = s.current[cpu_id].map(|idx| s.tasks[idx].id).unwrap_or(0);
            let tid = if target_tid == 0 { cur_tid } else { target_tid };

            for t in s.tasks.iter() {
                if t.id == tid && t.state != TaskState::Unused {
                    // Cross-user reads denied (same-uid or admin only),
                    // mirroring TASK_SET_PRIORITY.
                    if tid != cur_tid && t.uid != caller_uid && !is_admin {
                        drop(s);
                        let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                        return -EPERM;
                    }
                    return t.priority.as_u32() as i64;
                }
            }
            -ESRCH
        }

        SYS_PURPLE_TASK_SET_SLICE => {
            if !current_task_has_cap(PURPLE_CAP_SYS_ADMIN) {
                return -EPERM;
            }
            if a1 > u32::MAX as u64 || a2 == 0 || a2 > MAX_TASK_SLICE_TICKS {
                return -EINVAL;
            }
            let target_tid = a1 as u32;
            let slice_ticks = a2 as u32;
            let mut s = SCHED.lock();
            let cpu_id = task::get_current_cpu();
            let cur_tid = s.current[cpu_id].map(|idx| s.tasks[idx].id).unwrap_or(0);
            let tid = if target_tid == 0 { cur_tid } else { target_tid };

            for t in s.tasks.iter_mut() {
                if t.id == tid && t.state != TaskState::Unused {
                    t.time_slice_ticks = slice_ticks;
                    return 0;
                }
            }
            -ESRCH
        }

        SYS_PURPLE_CORE_YIELD_TO => -EOPNOTSUPP,

        SYS_PURPLE_SPIN_PAUSE => {
            let cycles = a1.min(MAX_SPIN_PAUSE_CYCLES) as u32;
            for _ in 0..cycles {
                core::hint::spin_loop();
            }
            0
        }

        /* =====================================================================
         * Category 5: High-Precision Timers, Clocks & Monotonic Performance
         * ===================================================================== */
        SYS_PURPLE_CLOCK_WALL => {
            let wt = rtc::get_time();
            let epoch_sec = posix::rtc_to_unix_epoch(&wt).max(0) as u64;
            let wc = PurpleWallClock {
                year: wt.year,
                month: wt.month,
                day: wt.day,
                hour: wt.hour,
                minute: wt.minute,
                second: wt.second,
                _pad: 0,
                epoch_seconds: epoch_sec,
            };
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &wc as *const PurpleWallClock as *const u8,
                    core::mem::size_of::<PurpleWallClock>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_CLOCK_TICKS => pit::get_ticks() as i64,

        SYS_PURPLE_CLOCK_NANOS => {
            let ticks = pit::get_ticks();
            match i64::try_from(pit::ticks_to_nanos(ticks)).ok() {
                Some(ns) => ns,
                None => i64::MAX,
            }
        }

        SYS_PURPLE_CLOCK_CYCLES => {
            let tsc = unsafe { core::arch::x86_64::_rdtsc() };
            tsc as i64
        }

        // TIMER_CREATE(delay_ticks=a1, period_ticks=a2): a2 == 0 is one-shot.
        // Returns a 1-based timer ID. Expiry sets SIGALRM pending on the owner.
        // TIMER_CANCEL(timer_id=a1) -> 0, or -EBADF for an unknown ID.
        SYS_PURPLE_TIMER_CREATE => {
            if a1 == 0 || a1 > i64::MAX as u64 {
                return -EINVAL;
            }
            let owner = current_task_id();
            let now = pit::get_ticks();
            let mut timers = PURPLE_TIMERS.lock();
            // K-07: per-owner timer quota.
            let owned = timers
                .iter()
                .filter(|t| t.active && t.owner_pid == owner)
                .count();
            if owned >= MAX_TIMERS_PER_OWNER {
                return -ENOMEM;
            }
            let Some(slot) = timers.iter().position(|t| !t.active) else {
                return -ENOMEM;
            };
            timers[slot] = PurpleTimer {
                active: true,
                owner_pid: owner,
                deadline_tick: now.saturating_add(a1),
                period_ticks: a2,
            };
            (slot + 1) as i64
        }

        SYS_PURPLE_TIMER_CANCEL => {
            let ext_id = a1 as usize;
            if ext_id == 0 || ext_id > PURPLE_MAX_TIMERS {
                return -EINVAL;
            }
            let mut timers = PURPLE_TIMERS.lock();
            let timer = &mut timers[ext_id - 1];
            if !timer.active {
                return -EBADF;
            }
            // Only the owner (or a SYS_ADMIN caller) may cancel a timer.
            let (is_admin, caller) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            if timer.owner_pid != caller && !is_admin {
                return -EPERM;
            }
            *timer = PurpleTimer::EMPTY;
            0
        }

        SYS_PURPLE_MICRO_SLEEP => {
            let us = a1.min(MAX_MICRO_SLEEP_US); // Maximum blocking delay
            crate::drivers::pit::delay_us_long(us);
            0
        }

        /* =====================================================================
         * Category 6: Raw Networking, Layer-2 Direct DMA & Packet Filtering
         * ===================================================================== */
        SYS_PURPLE_NET_GET_DEV_INFO => {
            let mut dev_info = PurpleNetDevInfo::default();
            if let Some(mac) = crate::net::get_my_mac() {
                dev_info.mac = mac;
            }
            dev_info.ip = crate::net::get_ip();
            dev_info.gateway = crate::net::get_gateway();
            dev_info.subnet = crate::net::get_subnet();
            dev_info.driver_type = if crate::net::nic_is_module() {
                dev_info.mtu = crate::net::IPV4_DEFAULT_MTU as u16;
                1
            } else if crate::drivers::rtl8139::is_ready() {
                dev_info.mtu = crate::net::IPV4_DEFAULT_MTU as u16;
                2
            } else {
                0
            };

            let slice = unsafe {
                core::slice::from_raw_parts(
                    &dev_info as *const PurpleNetDevInfo as *const u8,
                    core::mem::size_of::<PurpleNetDevInfo>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_NET_SEND_RAW => {
            if !current_task_has_cap(PURPLE_CAP_RAW_NET) {
                return -EPERM;
            }
            if a2 < ETH_MIN_FRAME_LEN as u64 || a2 > ETH_MAX_FRAME_LEN as u64 {
                return -EINVAL;
            }
            let len = a2 as usize;
            if len < ETH_MIN_FRAME_LEN || len > ETH_MAX_FRAME_LEN {
                return -EINVAL;
            }
            let mut frame = [0u8; ETH_MAX_FRAME_LEN];
            if let Err(e) = safe_copy_from_user(a1, &mut frame[..len]) {
                return e;
            }
            // Voidgate (§20): a raw frame is parsed and evaluated before it
            // can reach the NIC — LOCAL_OUT for IP frames, the ARP hook for
            // ARP. POSTROUTE still runs inside send_raw. Without this an
            // app holding RAW_NET could bypass outbound policy entirely.
            if len < 14 {
                return -EINVAL;
            }
            let ether_type = u16::from_be_bytes([frame[12], frame[13]]);
            let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                crate::kernel::sys_services::HOOK_LOCAL_OUT,
            );
            let (uid, h1, h2, pid, has_app) =
                crate::kernel::sys_services::current_identity();
            ctx.owner_uid = uid;
            ctx.owner_pid = pid;
            ctx.owner_app_hash = h1;
            ctx.owner_app_hash2 = h2;
            ctx.has_owner = 1;
            ctx.has_app = has_app as u8;
            ctx.pkt_len = len as u32;
            match ether_type {
                crate::net::eth::ETHERTYPE_IPV4 => {
                    match crate::net::ipv4::Ipv4Header::parse(&frame[14..len]) {
                        Some((ip, payload)) => {
                            ctx.proto = ip.protocol;
                            ctx.src_ip = ip.src_ip;
                            ctx.dst_ip = ip.dst_ip;
                            ctx.pkt_len = ip.total_len as u32;
                            let (sp, dp) =
                                crate::kernel::sys_services::ports_of(ip.protocol, payload);
                            ctx.src_port = sp;
                            ctx.dst_port = dp;
                            if ip.protocol == crate::net::ipv4::IP_PROTO_TCP {
                                ctx.tcp_flags =
                                    crate::kernel::sys_services::tcp_flags_of(payload);
                            }
                            if ip.protocol == crate::net::ipv4::IP_PROTO_ICMP
                                && payload.len() >= 2
                            {
                                ctx.icmp_type = payload[0];
                                ctx.icmp_code = payload[1];
                                if payload.len() >= 6 {
                                    ctx.src_port =
                                        u16::from_be_bytes([payload[4], payload[5]]);
                                }
                            }
                        }
                        None => return -EINVAL,
                    }
                    if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
                        return -EPERM;
                    }
                }
                crate::net::eth::ETHERTYPE_ARP => {
                    ctx.hook = crate::kernel::sys_services::HOOK_ARP;
                    ctx.service = crate::kernel::sys_services::SVC_ARP;
                    if !crate::kernel::sys_services::dispatch_arp(&ctx) {
                        return -EPERM;
                    }
                }
                _ => {
                    // Other ethertypes: only Any-proto owner rules can
                    // match; POSTROUTE drops them anyway.
                    if !crate::kernel::sys_services::dispatch_local_out(&ctx) {
                        return -EPERM;
                    }
                }
            }
            match crate::net::send_raw(&frame[..len]) {
                Ok(()) => {
                    let mut st = NET_STATS.lock();
                    st.tx_packets = st.tx_packets.saturating_add(1);
                    st.tx_bytes = st.tx_bytes.saturating_add(len as u64);
                    len as i64
                }
                Err(_) => {
                    let mut st = NET_STATS.lock();
                    st.tx_dropped = st.tx_dropped.saturating_add(1);
                    -EIO
                }
            }
        }

        SYS_PURPLE_NET_RECV_RAW => {
            if !current_task_has_cap(PURPLE_CAP_RAW_NET) {
                return -EPERM;
            }
            if a2 == 0 || a2 > ETH_MAX_FRAME_LEN as u64 {
                return -EINVAL;
            }
            let max_len = a2 as usize;
            // Validate the destination before dequeuing: a bad pointer must
            // not consume a frame. The copy length is bounded by max_len.
            if a1 == 0 {
                return -EFAULT;
            }
            if is_caller_user() {
                if let Err(e) = crate::kernel::uaccess::validate_user_range(a1, max_len, true) {
                    return e;
                }
            } else if !addr_mapped_as(a1, max_len, true, true)
                && !addr_mapped_as(a1, max_len, true, false)
            {
                return -EFAULT;
            }
            let mut frame = [0u8; ETH_MAX_FRAME_LEN];
            let read_bytes = if let Some(ops) = crate::kernel::apdrv::net_ops().filter(|o| o.is_ready()) {
                ops.recv(&mut frame[..max_len])
            } else if crate::drivers::rtl8139::is_ready() {
                crate::drivers::rtl8139::recv(&mut frame[..max_len])
            } else {
                0
            };
            // Never trust the driver length: it must fit the buffer we
            // handed over and the caller's destination.
            let read_bytes = read_bytes.min(max_len).min(ETH_MAX_FRAME_LEN);

            if read_bytes == 0 {
                return -EAGAIN;
            }
            // Voidgate interim (§20): raw-received frames are LOCAL_IN
            // evaluated with caller owner before delivery; deny ⇒ -EAGAIN
            // (nothing leaks). Non-IPv4 frames are not delivered in v1.
            {
                let allow = if read_bytes >= 14
                    && u16::from_be_bytes([frame[12], frame[13]])
                        == crate::net::eth::ETHERTYPE_IPV4
                {
                    match crate::net::ipv4::Ipv4Header::parse(&frame[14..read_bytes]) {
                        Some((ip, payload)) => {
                            let mut ctx = crate::kernel::sys_services::PacketCtx::new(
                                crate::kernel::sys_services::HOOK_LOCAL_IN,
                            );
                            ctx.proto = ip.protocol;
                            ctx.src_ip = ip.src_ip;
                            ctx.dst_ip = ip.dst_ip;
                            let (sp, dp) = crate::kernel::sys_services::ports_of(ip.protocol, payload);
                            ctx.src_port = sp;
                            ctx.dst_port = dp;
                            ctx.pkt_len = ip.total_len as u32;
                            let (uid, h1, h2, pid, has_app) =
                                crate::kernel::sys_services::current_identity();
                            ctx.owner_uid = uid;
                            ctx.owner_pid = pid;
                            ctx.owner_app_hash = h1;
                            ctx.owner_app_hash2 = h2;
                            ctx.has_owner = 1;
                            ctx.has_app = has_app as u8;
                            crate::kernel::sys_services::dispatch_local_in(&ctx)
                        }
                        None => false,
                    }
                } else {
                    false
                };
                if !allow {
                    return -EAGAIN;
                }
            }
            if let Err(e) = safe_copy_to_user(&frame[..read_bytes], a1) {
                return e;
            }
            let mut st = NET_STATS.lock();
            st.rx_packets = st.rx_packets.saturating_add(1);
            st.rx_bytes = st.rx_bytes.saturating_add(read_bytes as u64);
            read_bytes as i64
        }

        SYS_PURPLE_NET_GET_STATS => {
            let stats = *NET_STATS.lock();
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &stats as *const PurpleNetStats as *const u8,
                    core::mem::size_of::<PurpleNetStats>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_NET_PING => {
            if [a1, a2, a3, a4].iter().any(|octet| *octet > u8::MAX as u64) {
                return -EINVAL;
            }
            let ip0 = a1 as u8;
            let ip1 = a2 as u8;
            let ip2 = a3 as u8;
            let ip3 = a4 as u8;
            match crate::net::ping([ip0, ip1, ip2, ip3]) {
                Ok(rtt) => rtt as i64,
                Err(_) => -EIO,
            }
        }

        SYS_PURPLE_NET_SET_CONFIG => {
            if !current_task_has_cap(PURPLE_CAP_SYS_ADMIN) {
                return -EPERM;
            }
            if [a1, a2, a3].iter().any(|value| *value > u32::MAX as u64) {
                return -EINVAL;
            }
            let ip_u32 = a1 as u32;
            let gw_u32 = a2 as u32;
            let sub_u32 = a3 as u32;
            let ip = [
                (ip_u32 >> 24) as u8,
                (ip_u32 >> 16) as u8,
                (ip_u32 >> 8) as u8,
                ip_u32 as u8,
            ];
            let gw = [
                (gw_u32 >> 24) as u8,
                (gw_u32 >> 16) as u8,
                (gw_u32 >> 8) as u8,
                gw_u32 as u8,
            ];
            let sub = [
                (sub_u32 >> 24) as u8,
                (sub_u32 >> 16) as u8,
                (sub_u32 >> 8) as u8,
                sub_u32 as u8,
            ];
            if crate::net::set_config(ip, gw, sub).is_ok() {
                0
            } else {
                -EINVAL
            }
        }

        SYS_PURPLE_NET_DNS_RESOLVE => {
            let len = a2 as usize;
            if a1 == 0 || a3 == 0 || len == 0 || len > 253 {
                return -EINVAL;
            }
            let mut host_buf = [0u8; 253];
            if let Err(e) = uaccess::copy_from_user(a1, &mut host_buf[..len]) {
                return e;
            }
            let Ok(host) = core::str::from_utf8(&host_buf[..len]) else {
                return -EINVAL;
            };
            let ip = if let Some(parsed) = crate::net::parse_ipv4(host) {
                parsed
            } else {
                match crate::net::dns::resolve_auto(host) {
                    Ok(ip) => ip,
                    Err(_) => return -EIO,
                }
            };
            if let Err(e) = uaccess::copy_to_user(&ip, a3) {
                return e;
            }
            0
        }

        /* =====================================================================
         * Category 7: Hardware Introspection, PurpleDetect & Device Telemetry
         * ===================================================================== */
        SYS_PURPLE_DEVICE_COUNT => purple_detect::get_device_count() as i64,

        SYS_PURPLE_DEVICE_GET_INFO => {
            let idx = a1 as usize;
            if let Some(dev) = purple_detect::get_device(idx) {
                let desc = PurpleDeviceDesc {
                    id: dev.id,
                    category: dev.category as u32,
                    state: dev.state as u32,
                    irq: dev.irq,
                    bus_str: dev.bus,
                    name_str: dev.name,
                    vendor_str: dev.vendor,
                    model_str: dev.model,
                    address: dev.address,
                };
                let slice = unsafe {
                    core::slice::from_raw_parts(
                        &desc as *const PurpleDeviceDesc as *const u8,
                        core::mem::size_of::<PurpleDeviceDesc>(),
                    )
                };
                match safe_copy_to_user(slice, a2) {
                    Ok(()) => 0,
                    Err(e) => e,
                }
            } else {
                -ENODEV
            }
        }

        SYS_PURPLE_MEM_METRICS => {
            // K-03: exact global frame/heap accounting is admin-only.
            if !caller_is_admin() {
                return -EPERM;
            }
            let (heap_alloc, heap_tot) = heap::get_status();
            let metrics = PurpleMemMetrics {
                total_frames: pmm::total_frames_count() as u64,
                free_frames: pmm::free_frames_count() as u64,
                allocated_frames: pmm::allocated_frames_count() as u64,
                reserved_frames: pmm::reserved_frames_count() as u64,
                frame_size: PAGE_SIZE as u64,
                heap_allocated_bytes: heap_alloc as u64,
                heap_total_bytes: heap_tot as u64,
                _reserved: 0,
            };
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &metrics as *const PurpleMemMetrics as *const u8,
                    core::mem::size_of::<PurpleMemMetrics>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_SYS_TELEMETRY => {
            // K-03: non-admin callers get their own uid's task count
            // and no global context-switch total.
            let admin = caller_is_admin();
            let caller_uid = current_task_uid_opt();
            let s = SCHED.lock();
            let mut active = 0u32;
            for t in s.tasks.iter() {
                if t.state != TaskState::Unused
                    && (admin || caller_uid == Some(t.uid))
                {
                    active += 1;
                }
            }
            let telem = PurpleSysTelemetry {
                uptime_ticks: pit::get_ticks(),
                online_cpus: smp::get_online_count(),
                active_tasks: active,
                total_context_switches: if admin { s.ticks } else { 0 },
                kernel_version_major: KERNEL_VERSION_MAJOR,
                kernel_version_minor: KERNEL_VERSION_MINOR,
                kernel_version_patch: KERNEL_VERSION_PATCH,
                _reserved: 0,
            };
            drop(s);

            let slice = unsafe {
                core::slice::from_raw_parts(
                    &telem as *const PurpleSysTelemetry as *const u8,
                    core::mem::size_of::<PurpleSysTelemetry>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_SEC_INTEGRITY_CHECK => {
            let (verified, total, unverified, missing) =
                crate::security::aegis_detect::verify_storage();
            let wt = rtc::get_time();
            // K-03: component counts are admin-only; the trusted
            // verdict itself stays available to any caller.
            let admin = caller_is_admin();
            let rep = PurpleIntegrityReport {
                verified_components: if admin { verified as u32 } else { 0 },
                total_components: if admin { total as u32 } else { 0 },
                tampered_components: if admin { unverified as u32 } else { 0 },
                is_trusted: if total > 0 && verified == total && unverified == 0 && missing == 0 {
                    1
                } else {
                    0
                },
                timestamp_epoch: posix::rtc_to_unix_epoch(&wt) as u64,
            };
            let slice = unsafe {
                core::slice::from_raw_parts(
                    &rep as *const PurpleIntegrityReport as *const u8,
                    core::mem::size_of::<PurpleIntegrityReport>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_PCI_QUERY => {
            let target_idx = a1 as usize;
            let mut found_dev = None;
            let mut cur_idx = 0usize;
            pci::for_each_device(|dev| {
                if cur_idx == target_idx {
                    found_dev = Some(*dev);
                }
                cur_idx += 1;
            });

            if let Some(dev) = found_dev {
                // K-03: BDF/IDs/class are lspci-class public info; raw
                // BAR apertures (incl. the GPU framebuffer BAR) are
                // physical MMIO addresses and admin-only.
                let admin = caller_is_admin();
                let info = PurplePciDeviceInfo {
                    bus: dev.bus,
                    slot: dev.slot,
                    func: dev.func,
                    irq_line: dev.irq_line,
                    vendor_id: dev.vendor_id,
                    device_id: dev.device_id,
                    class_id: dev.class_id,
                    subclass_id: dev.subclass_id,
                    prog_if: dev.prog_if,
                    _pad: 0,
                    bar0: if admin { dev.bar0 } else { 0 },
                    bar1: if admin { dev.bar1 } else { 0 },
                    bar2: if admin { dev.bar2 } else { 0 },
                    bar3: if admin { dev.bar3 } else { 0 },
                    bar4: if admin { dev.bar4 } else { 0 },
                    bar5: if admin { dev.bar5 } else { 0 },
                };
                let slice = unsafe {
                    core::slice::from_raw_parts(
                        &info as *const PurplePciDeviceInfo as *const u8,
                        core::mem::size_of::<PurplePciDeviceInfo>(),
                    )
                };
                match safe_copy_to_user(slice, a2) {
                    Ok(()) => 0,
                    Err(e) => e,
                }
            } else {
                -ENODEV
            }
        }

        /* =====================================================================
         * Category 8: Advanced Raw Block I/O & Storage Telemetry
         * ===================================================================== */
        SYS_PURPLE_STORAGE_COUNT => block_dev::count() as i64,

        SYS_PURPLE_STORAGE_INFO => {
            let dev_idx = a1 as usize;
            let mut info = PurpleStorageDevInfo::default();
            info.dev_index = dev_idx as u32;

            let exists = block_dev::with_dev(dev_idx, |dev| {
                info.block_size = dev.block_size();
                info.total_blocks = dev.total_blocks();
                info.category = dev.category() as u32;
                let name_bytes = dev.name().as_bytes();
                let len = name_bytes.len().min(info.name.len() - 1);
                info.name[..len].copy_from_slice(&name_bytes[..len]);
            });

            if exists.is_some() {
                let slice = unsafe {
                    core::slice::from_raw_parts(
                        &info as *const PurpleStorageDevInfo as *const u8,
                        core::mem::size_of::<PurpleStorageDevInfo>(),
                    )
                };
                match safe_copy_to_user(slice, a2) {
                    Ok(()) => 0,
                    Err(e) => e,
                }
            } else {
                -ENODEV
            }
        }

        SYS_PURPLE_STORAGE_READ_BLOCKS => {
            if !current_task_has_cap(PURPLE_CAP_RAW_STORAGE) {
                return -EPERM;
            }
            let dev_idx = a1 as usize;
            let lba = a2;
            if a3 > MAX_STORAGE_BLOCKS_PER_SYSCALL {
                return -EINVAL;
            }
            let count = a3 as u32;
            if count == 0 {
                return 0;
            }
            let buf_ptr = a4;
            let mut kbuf = [0u8; 16384];

            let bsize_opt = block_dev::with_dev(dev_idx, |dev| dev.block_size() as usize);
            let bsize = match bsize_opt {
                Some(bs) => bs,
                None => return -ENODEV,
            };
            let byte_count = (count as usize) * bsize;
            if byte_count > kbuf.len() {
                return -EINVAL;
            }

            let res = block_dev::with_dev(dev_idx, |dev| {
                dev.read_blocks(lba, count, &mut kbuf[..byte_count])
            });

            match res {
                Some(block_dev::BLOCK_DEV_OK) => {
                    if let Err(e) = safe_copy_to_user(&kbuf[..byte_count], buf_ptr) {
                        e
                    } else {
                        count as i64
                    }
                }
                Some(_) => -EIO,
                None => -ENODEV,
            }
        }

        SYS_PURPLE_STORAGE_WRITE_BLOCKS => {
            if !current_task_has_cap(PURPLE_CAP_RAW_STORAGE) {
                return -EPERM;
            }
            let dev_idx = a1 as usize;
            let lba = a2;
            if a3 > MAX_STORAGE_BLOCKS_PER_SYSCALL {
                return -EINVAL;
            }
            let count = a3 as u32;
            if count == 0 {
                return 0;
            }
            let buf_ptr = a4;
            let mut kbuf = [0u8; 16384];

            let bsize_opt = block_dev::with_dev(dev_idx, |dev| dev.block_size() as usize);
            let bsize = match bsize_opt {
                Some(bs) => bs,
                None => return -ENODEV,
            };
            let byte_count = (count as usize) * bsize;
            if byte_count > kbuf.len() {
                return -EINVAL;
            }
            if let Err(e) = safe_copy_from_user(buf_ptr, &mut kbuf[..byte_count]) {
                return e;
            }

            let res = block_dev::with_dev(dev_idx, |dev| {
                dev.write_blocks(lba, count, &kbuf[..byte_count])
            });

            match res {
                Some(block_dev::BLOCK_DEV_OK) => count as i64,
                Some(_) => -EIO,
                None => -ENODEV,
            }
        }

        SYS_PURPLE_STORAGE_FLUSH => {
            if !current_task_has_cap(PURPLE_CAP_RAW_STORAGE) {
                return -EPERM;
            }
            let dev_idx = a1 as usize;
            // F4: a no-op inherited flush must not report success as a
            // durability barrier. Devices without a real flush are rejected.
            match block_dev::with_dev(dev_idx, |dev| dev.flush_is_durable()) {
                None => return -ENODEV,
                Some(false) => return -EOPNOTSUPP,
                Some(true) => {}
            }
            let res = block_dev::with_dev(dev_idx, |dev| dev.flush());
            match res {
                Some(block_dev::BLOCK_DEV_OK) => 0,
                Some(_) => -EIO,
                None => -ENODEV,
            }
        }

        /* =====================================================================
         * Category 9: Real-Time Input Subsystem & Raw Event Streaming
         * ===================================================================== */
        SYS_PURPLE_INPUT_MOUSE_STATE => {
            if !input_focus_ok() {
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            let m = mouse::MOUSE.lock();
            let state = PurpleMouseState {
                x: m.x,
                y: m.y,
                buttons: m.buttons as u32,
                scroll_delta: 0,
            };
            drop(m);

            let slice = unsafe {
                core::slice::from_raw_parts(
                    &state as *const PurpleMouseState as *const u8,
                    core::mem::size_of::<PurpleMouseState>(),
                )
            };
            match safe_copy_to_user(slice, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_INPUT_KEY_EVENT => {
            // Validate the destination before popping a key: a faulting
            // pointer must not swallow the character. Done before taking the
            // compositor lock so no VMM/COMPOSITOR lock nesting is created.
            let ev_size = core::mem::size_of::<PurpleInputEvent>();
            let dst_ok = if is_caller_user() {
                crate::kernel::uaccess::validate_user_range(a1, ev_size, true).is_ok()
            } else {
                a1 != 0
                    && (addr_mapped_as(a1, ev_size, true, true)
                        || addr_mapped_as(a1, ev_size, true, false))
            };
            if !dst_ok {
                return -EFAULT;
            }
            // U-03: authorize + pop atomically under the compositor lock.
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            let engine = crate::compositor::COMPOSITOR.lock();
            if !input_focus_ok_with_engine(&engine, is_admin) {
                drop(engine);
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            let popped = if keyboard::has_char() {
                keyboard::try_getchar()
            } else {
                None
            };
            drop(engine);
            if let Some(c) = popped {
                let ev = PurpleInputEvent {
                    event_type: 1, // KeyPress
                    keycode: c,
                    ascii: c,
                    modifiers: 0,
                    data1: c as i32,
                    data2: 0,
                    timestamp_ticks: pit::get_ticks(),
                };
                let slice = unsafe {
                    core::slice::from_raw_parts(
                        &ev as *const PurpleInputEvent as *const u8,
                        core::mem::size_of::<PurpleInputEvent>(),
                    )
                };
                match safe_copy_to_user(slice, a1) {
                    Ok(()) => 1,
                    Err(e) => e,
                }
            } else {
                -EAGAIN
            }
        }

        SYS_PURPLE_INPUT_POLL_EVENTS => {
            // U-03: authorize + drain atomically under the compositor lock.
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            let engine = crate::compositor::COMPOSITOR.lock();
            if !input_focus_ok_with_engine(&engine, is_admin) {
                drop(engine);
                let _ = current_task_has_cap(PURPLE_CAP_SYS_ADMIN);
                return -EPERM;
            }
            let max_ev = (a2 as usize).min(16);
            if max_ev == 0 {
                drop(engine);
                return 0;
            }
            let mut ev_count = 0usize;
            let mut events = [PurpleInputEvent::default(); 16];

            while ev_count < max_ev && keyboard::has_char() {
                if let Some(c) = keyboard::try_getchar() {
                    events[ev_count] = PurpleInputEvent {
                        event_type: 1,
                        keycode: c,
                        ascii: c,
                        modifiers: 0,
                        data1: c as i32,
                        data2: 0,
                        timestamp_ticks: pit::get_ticks(),
                    };
                    ev_count += 1;
                }
            }
            drop(engine);

            if ev_count > 0 {
                let byte_len = ev_count * core::mem::size_of::<PurpleInputEvent>();
                let slice =
                    unsafe { core::slice::from_raw_parts(events.as_ptr() as *const u8, byte_len) };
                if let Err(e) = safe_copy_to_user(slice, a1) {
                    return e;
                }
            }
            ev_count as i64
        }

        /* =====================================================================
         * Category 10: Process Management & Native Sandbox Security
         * ===================================================================== */
        SYS_PURPLE_TASK_SPAWN => -EOPNOTSUPP,

        SYS_PURPLE_TASK_KILL => {
            if !current_task_has_cap(PURPLE_CAP_SYS_ADMIN) {
                return -EPERM;
            }
            if a1 > u32::MAX as u64 {
                return -EINVAL;
            }
            let tid = a1 as u32;
            match task::kill(tid) {
                Ok(()) => 0,
                Err(_) => -ESRCH,
            }
        }

        SYS_PURPLE_TASK_GET_INFO => {
            if a1 > u32::MAX as u64 {
                return -EINVAL;
            }
            let tid = a1 as u32;
            // K-03: cross-user task introspection denied (same rule as
            // CPU_GET_AFFINITY); cap_mask only for self/admin.
            let caller_uid = current_task_uid_opt();
            let admin = caller_is_admin();
            let self_tid = current_task_id();
            let s = SCHED.lock();
            for t in s.tasks.iter() {
                if t.id == tid && t.state != TaskState::Unused {
                    if !admin && caller_uid != Some(t.uid) {
                        return -EPERM;
                    }
                    let info = PurpleTaskInfo {
                        id: t.id,
                        state: t.state as u32,
                        priority: t.priority.as_u32(),
                        last_cpu: t.last_cpu,
                        time_slice_ticks: t.time_slice_ticks,
                        ticks_remaining: t.ticks_remaining,
                        cpu_affinity: t.cpu_affinity,
                        is_user: if t.is_user { 1 } else { 0 },
                        name: t.name,
                        cap_mask: if admin || t.id == self_tid {
                            t.cap_mask
                        } else {
                            0
                        },
                    };
                    drop(s);
                    let slice = unsafe {
                        core::slice::from_raw_parts(
                            &info as *const PurpleTaskInfo as *const u8,
                            core::mem::size_of::<PurpleTaskInfo>(),
                        )
                    };
                    return match safe_copy_to_user(slice, a2) {
                        Ok(()) => 0,
                        Err(e) => e,
                    };
                }
            }
            -ESRCH
        }

        SYS_PURPLE_TASK_LIST => {
            let max_count = (a2 as usize).min(MAX_TASKS);
            let mut list = [0u32; MAX_TASKS];
            let mut count = 0usize;
            // K-03: non-admin callers list only their own user's tasks.
            let admin = caller_is_admin();
            let caller_uid = current_task_uid_opt();
            let s = SCHED.lock();
            for t in s.tasks.iter() {
                if t.state != TaskState::Unused
                    && (admin || caller_uid == Some(t.uid))
                    && count < max_count
                {
                    list[count] = t.id;
                    count += 1;
                }
            }
            drop(s);

            let byte_len = count * 4;
            let slice =
                unsafe { core::slice::from_raw_parts(list.as_ptr() as *const u8, byte_len) };
            if let Err(e) = safe_copy_to_user(slice, a1) {
                return e;
            }
            count as i64
        }

        SYS_PURPLE_SEC_CAP_DROP => {
            let cpu_id = task::get_current_cpu();
            let tid_opt = {
                let mut s = SCHED.lock();
                if let Some(idx) = s.current[cpu_id] {
                    s.tasks[idx].cap_mask &= !a1;
                    Some(s.tasks[idx].id)
                } else {
                    None
                }
            };
            if let Some(tid) = tid_opt {
                crate::crypto::audit::record(
                    crate::crypto::audit::AuditKind::CapDrop,
                    tid,
                    a1,
                    "cap_drop",
                );
                0
            } else {
                -ESRCH
            }
        }

        SYS_PURPLE_SEC_CAP_GET => {
            let cpu_id = task::get_current_cpu();
            let s = SCHED.lock();
            if let Some(idx) = s.current[cpu_id] {
                // Return is i64 and negative values are errno, so clear the
                // reserved sign bit: a raw u64 mask (PURPLE_CAP_ALL == !0)
                // would otherwise read as -EPERM. No capability uses bit 63.
                (s.tasks[idx].cap_mask & !(1u64 << 63)) as i64
            } else {
                -ESRCH
            }
        }

        SYS_PURPLE_EVENT_POLL => {
            // a1 = last_seq, a2 = user_ptr to [KernelEvent; max], a3 = max_count
            if a2 == 0 || a3 == 0 {
                return -EINVAL;
            }
            let max_count = (a3 as usize).min(32);
            let buf_bytes = max_count * core::mem::size_of::<crate::kernel::events::KernelEvent>();
            if is_caller_user() {
                if let Err(e) = crate::kernel::uaccess::validate_user_range(a2, buf_bytes, true) {
                    return e;
                }
            }
            let tid = task::get_current_task_id();
            let (is_admin, _) = current_task_has_cap_quiet(PURPLE_CAP_SYS_ADMIN);
            let mask = crate::kernel::events::mask_for(tid);
            let mut kbuf = [crate::kernel::events::KernelEvent::EMPTY; 32];
            let count = crate::kernel::events::poll_since_for(
                a1,
                mask,
                tid,
                is_admin,
                &mut kbuf[..max_count],
            );
            if count > 0 {
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        kbuf.as_ptr() as *const u8,
                        count * core::mem::size_of::<crate::kernel::events::KernelEvent>(),
                    )
                };
                if let Err(e) = safe_copy_to_user(bytes, a2) {
                    return e;
                }
            }
            count as i64
        }

        SYS_PURPLE_EVENT_SUB => {
            let tid = task::get_current_task_id();
            match crate::kernel::events::subscribe(tid, a1 as u32) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_SEC_AUDIT_READ => {
            // a1 = user_ptr to [AuditEntry; max], a2 = max_count
            if !current_task_has_cap(PURPLE_CAP_SYS_ADMIN) {
                return -EPERM;
            }
            if a1 == 0 || a2 == 0 {
                return -EINVAL;
            }
            let max_count = (a2 as usize).min(32);
            let buf_bytes = max_count * core::mem::size_of::<crate::crypto::audit::AuditEntry>();
            if is_caller_user() {
                if let Err(e) = crate::kernel::uaccess::validate_user_range(a1, buf_bytes, true) {
                    return e;
                }
            }
            let mut kbuf = [crate::crypto::audit::AuditEntry::EMPTY; 32];
            let count = crate::crypto::audit::read_recent(&mut kbuf[..max_count]);
            if count > 0 {
                let bytes = unsafe {
                    core::slice::from_raw_parts(
                        kbuf.as_ptr() as *const u8,
                        count * core::mem::size_of::<crate::crypto::audit::AuditEntry>(),
                    )
                };
                if let Err(e) = safe_copy_to_user(bytes, a1) {
                    return e;
                }
            }
            count as i64
        }

        SYS_PURPLE_HEALTH_CHECK => {
            // K-03: exact heap/PMM/audit telemetry is admin-only.
            if !caller_is_admin() {
                return -EPERM;
            }
            if a1 == 0 {
                return -EINVAL;
            }
            let report = crate::kernel::health::collect_report();
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    &report as *const _ as *const u8,
                    core::mem::size_of::<crate::kernel::health::SystemHealthReport>(),
                )
            };
            match safe_copy_to_user(bytes, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        SYS_PURPLE_IPC_STATS => {
            if a1 == 0 {
                return -EINVAL;
            }
            let (active_channels, queued_messages) = {
                let ch = CHANNELS.lock();
                let mut active = 0u32;
                let mut queued = 0u32;
                for c in ch.iter() {
                    if c.active {
                        active += 1;
                        queued += c.count as u32;
                    }
                }
                (active, queued)
            };
            let stats = PurpleIpcStats {
                active_channels,
                queued_messages,
                active_pipes: crate::kernel::ipc::active_pipe_count() as u32,
                reserved: 0,
            };
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    &stats as *const _ as *const u8,
                    core::mem::size_of::<PurpleIpcStats>(),
                )
            };
            match safe_copy_to_user(bytes, a1) {
                Ok(()) => 0,
                Err(e) => e,
            }
        }

        // Category 12: Voidgate control — thin delegation stubs (§24).
        // Cap check first (fail-closed, audited), engine-absent = -ENOSYS.
        // Struct args carry [version u32=1][struct_len u32] at offset 0;
        // the stub copies a bounded kernel buffer in/out and delegates.
        s if (0x10C0..=0x10CF).contains(&s) => {
            if !current_task_has_cap(PURPLE_CAP_NET_ADMIN) {
                return -EPERM;
            }
            if !crate::kernel::sys_services::engine_ready() {
                crate::crypto::audit::record(
                    crate::crypto::audit::AuditKind::CapDenied,
                    current_task_id(),
                    s,
                    "voidgate:engine-absent",
                );
                return -38; // ENOSYS
            }
            const MAX_ARG: usize = 4096;
            const MIN_ARG: usize = 8;
            let mut len = a2 as usize;
            if a2 == 0 || a2 > MAX_ARG as u64 {
                // Peek struct_len from the user buffer header.
                let mut hdr = [0u8; 8];
                if safe_copy_from_user(a1, &mut hdr).is_err() {
                    return -EINVAL;
                }
                let version = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
                let struct_len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
                if version != 1 || !(MIN_ARG..=MAX_ARG).contains(&struct_len) {
                    return -EINVAL;
                }
                len = struct_len;
            }
            // The stub always writes the 8-byte header word, so a shorter
            // buffer (e.g. a2 in 1..=7) is rejected instead of panicking.
            if !(MIN_ARG..=MAX_ARG).contains(&len) {
                return -EINVAL;
            }
            let mut buf = alloc::vec![0u8; len];
            if let Err(e) = safe_copy_from_user(a1, &mut buf) {
                return e;
            }
            // Engine contract: header word1 := actual buffer length
            // (payload capacity = len-8), regardless of caller struct_len.
            buf[4..8].copy_from_slice(&(len as u32).to_le_bytes());
            let rc = crate::kernel::sys_services::control((s - 0x10C0) as u32, buf.as_mut_ptr());
            if rc >= 0 {
                // Copy back the (possibly updated) struct.
                if let Err(e) = safe_copy_to_user(&buf, a1) {
                    // Engine-side rings are only consumed below, after a
                    // fully successful copy: a fault mid-copy loses
                    // nothing (hardening D.7, at-least-once).
                    return e;
                }
                // Consume-on-copy for the log-drain op.
                if s == SYS_PURPLE_VOIDGATE_GET_LOG && rc > 8 {
                    const LOG_ENTRY_SIZE: usize = 48;
                    let n = ((rc as usize - 8) / LOG_ENTRY_SIZE) as u32;
                    if n > 0 {
                        let mut consume = [0u8; 16];
                        consume[0..4].copy_from_slice(&1u32.to_le_bytes());
                        consume[4..8].copy_from_slice(&16u32.to_le_bytes());
                        consume[8..12].copy_from_slice(&n.to_le_bytes());
                        let _ = crate::kernel::sys_services::control(
                            crate::kernel::sys_services::VG_OP_LOG_CONSUME,
                            consume.as_mut_ptr(),
                        );
                    }
                }
            }
            rc
        }

        _ => -ENOSYS,
    }
}

/* =========================================================================
 * 8. IN-KERNEL VALIDATION & TEST SUITE FOR NATIVE SYSTEM CALLS
 * ========================================================================= */

pub fn run_native_syscall_self_test() -> (usize, usize) {
    serial::println("\n=======================================================");
    serial::println("  Aegis64 / PurpleOS Native System Call Validation Suite");
    serial::println("  Native syscall subsystem smoke checks");
    serial::println("=======================================================");

    let mut passed = 0usize;
    let mut skipped = 0usize;
    let mut total = 0usize;

    // Test 1: Category 1 - Framebuffer & 2D Rasterization
    total += 1;
    serial::print("[NATIVE TEST 1/25] Linear Framebuffer & 2D/3D GPU Info... ");
    let mut fb_info = PurpleFbInfo::default();
    let res = dispatch_native_syscall(
        SYS_PURPLE_FB_GET_INFO,
        &raw mut fb_info as u64,
        0,
        0,
        0,
        0,
        0,
    );
    if res == 0 && fb_info.width > 0 && fb_info.height > 0 {
        serial::print("[PASSED] (");
        serial::print_u64(fb_info.width as u64);
        serial::print("x");
        serial::print_u64(fb_info.height as u64);
        serial::println(" LFB verified)");
        passed += 1;
    } else {
        serial::println("[FAILED: No Framebuffer]");
    }

    // Test 2: Category 2 - Audio DSP & Volume Control
    total += 1;
    serial::print("[NATIVE TEST 2/25] Audio capability query and volume state... ");
    let mut audio_caps = PurpleAudioCaps::default();
    let res = dispatch_native_syscall(
        SYS_PURPLE_AUDIO_GET_CAPS,
        &raw mut audio_caps as u64,
        0,
        0,
        0,
        0,
        0,
    );
    let set_res = dispatch_native_syscall(SYS_PURPLE_AUDIO_SET_VOLUME, 75, 0, 0, 0, 0, 0);
    let cur_vol = dispatch_native_syscall(SYS_PURPLE_AUDIO_GET_VOLUME, 0, 0, 0, 0, 0, 0);
    if res == 0 && set_res == 0 && (cur_vol == 75 || cur_vol == 255) {
        if cur_vol == 75 {
            serial::println("[PASSED] (Volume state set/get returned 75%)");
        } else {
            serial::println("[PASSED] (1-bit pcspk backend returned full-on 255)");
        }
        passed += 1;
    } else {
        serial::print("[FAILED: res=");
        serial::print_i64(res);
        serial::print(" set=");
        serial::print_i64(set_res);
        serial::print(" vol=");
        serial::print_i64(cur_vol);
        serial::println("]");
    }

    // Test 3: Category 3 - Low-Latency Channel IPC Ring Buffers
    total += 1;
    serial::print(
        "[NATIVE TEST 3/25] Native Zero-Copy Channel IPC (Create, Send, Recv, Close)... ",
    );
    let chan = dispatch_native_syscall(SYS_PURPLE_CHAN_CREATE, 0, 0, 0, 0, 0, 0);
    if chan > 0 {
        let msg = b"PURPLE_OS_HIGH_SPEED_IPC_TEST";
        let sent = dispatch_native_syscall(
            SYS_PURPLE_CHAN_SEND,
            chan as u64,
            msg.as_ptr() as u64,
            msg.len() as u64,
            0,
            0,
            0,
        );
        let mut recv_buf = [0u8; 64];
        let recv = dispatch_native_syscall(
            SYS_PURPLE_CHAN_RECV,
            chan as u64,
            recv_buf.as_mut_ptr() as u64,
            recv_buf.len() as u64,
            0,
            0,
            0,
        );
        let _ = dispatch_native_syscall(SYS_PURPLE_CHAN_CLOSE, chan as u64, 0, 0, 0, 0, 0);
        if sent == msg.len() as i64 && recv == msg.len() as i64 && &recv_buf[..msg.len()] == msg {
            serial::println("[PASSED] (Zero-copy payload matched)");
            passed += 1;
        } else {
            serial::println("[FAILED: Payload mismatch]");
        }
    } else {
        serial::println("[FAILED: Cannot create channel]");
    }

    // Test 4: Category 4 - Multi-Core SMP Parallelism & Affinity
    total += 1;
    serial::print("[NATIVE TEST 4/25] Multi-Core SMP Core Count & Affinity Controls... ");
    let cpus = dispatch_native_syscall(SYS_PURPLE_CPU_COUNT, 0, 0, 0, 0, 0, 0);
    let cur_cpu = dispatch_native_syscall(SYS_PURPLE_CPU_GET_CURRENT, 0, 0, 0, 0, 0, 0);
    let _ = dispatch_native_syscall(SYS_PURPLE_CPU_SET_AFFINITY, 0, 0x01, 0, 0, 0, 0);
    let aff = dispatch_native_syscall(SYS_PURPLE_CPU_GET_AFFINITY, 0, 0, 0, 0, 0, 0);
    if cpus >= 1 && cur_cpu >= 0 && (aff & 0x01) != 0 {
        serial::print("[PASSED] (Online CPUs: ");
        serial::print_u64(cpus as u64);
        serial::println(", Affinity mask: 0x01)");
        passed += 1;
    } else {
        serial::println("[FAILED: SMP CPU query error]");
    }

    // Test 5: Category 5 - High-Precision Clocks & Monotonic Timers
    total += 1;
    serial::print("[NATIVE TEST 5/25] High-Precision RTC Wall-Clock & Monotonic TSC Cycles... ");
    let mut wall = PurpleWallClock::default();
    let res = dispatch_native_syscall(SYS_PURPLE_CLOCK_WALL, &raw mut wall as u64, 0, 0, 0, 0, 0);
    let ticks = dispatch_native_syscall(SYS_PURPLE_CLOCK_TICKS, 0, 0, 0, 0, 0, 0);
    let cycles = dispatch_native_syscall(SYS_PURPLE_CLOCK_CYCLES, 0, 0, 0, 0, 0, 0);
    if res == 0 && wall.year >= 2024 && ticks > 0 && cycles > 0 {
        serial::print("[PASSED] (Year: ");
        serial::print_u64(wall.year as u64);
        serial::print(", Ticks: ");
        serial::print_u64(ticks as u64);
        serial::println(")");
        passed += 1;
    } else {
        serial::println("[FAILED: Clock invalid]");
    }

    // Test 6: Category 6 - Raw Layer-2 Direct DMA Networking
    total += 1;
    serial::print("[NATIVE TEST 6/25] Raw Layer-2 Network Device Telemetry & Stats... ");
    let mut net_info = PurpleNetDevInfo::default();
    let res = dispatch_native_syscall(
        SYS_PURPLE_NET_GET_DEV_INFO,
        &raw mut net_info as u64,
        0,
        0,
        0,
        0,
        0,
    );
    let mut stats = PurpleNetStats::default();
    let _ = dispatch_native_syscall(
        SYS_PURPLE_NET_GET_STATS,
        &raw mut stats as u64,
        0,
        0,
        0,
        0,
        0,
    );
    if res == 0 && net_info.driver_type != 0 {
        serial::print("[PASSED] (IP: ");
        serial::print_u64(net_info.ip[0] as u64);
        serial::print(".");
        serial::print_u64(net_info.ip[1] as u64);
        serial::print(".");
        serial::print_u64(net_info.ip[2] as u64);
        serial::print(".");
        serial::print_u64(net_info.ip[3] as u64);
        serial::println(")");
        passed += 1;
    } else {
        serial::println("[FAILED: Net info failed]");
    }

    // Test 7: Category 7 - PurpleDetect & Memory Manager Telemetry
    total += 1;
    serial::print("[NATIVE TEST 7/25] Hardware Device Introspection & PMM Memory Metrics... ");
    let dev_count = dispatch_native_syscall(SYS_PURPLE_DEVICE_COUNT, 0, 0, 0, 0, 0, 0);
    let mut mem_met = PurpleMemMetrics::default();
    let res = dispatch_native_syscall(
        SYS_PURPLE_MEM_METRICS,
        &raw mut mem_met as u64,
        0,
        0,
        0,
        0,
        0,
    );
    if dev_count >= 1 && res == 0 && mem_met.free_frames > 0 {
        serial::print("[PASSED] (Devices: ");
        serial::print_u64(dev_count as u64);
        serial::print(", Free Frames: ");
        serial::print_u64(mem_met.free_frames);
        serial::println(")");
        passed += 1;
    } else {
        serial::println("[FAILED: Devices / Memory metrics failed]");
    }

    // Test 8: Category 8 - Raw Block Storage Subsystem
    total += 1;
    serial::print("[NATIVE TEST 8/25] Advanced Raw Block I/O Device Inventory & Geometry... ");
    let stor_count = dispatch_native_syscall(SYS_PURPLE_STORAGE_COUNT, 0, 0, 0, 0, 0, 0);
    if stor_count >= 1 {
        let mut stor_info = PurpleStorageDevInfo::default();
        let res = dispatch_native_syscall(
            SYS_PURPLE_STORAGE_INFO,
            0,
            &raw mut stor_info as u64,
            0,
            0,
            0,
            0,
        );
        if res == 0 && stor_info.block_size == 512 {
            serial::print("[PASSED] (Disks: ");
            serial::print_u64(stor_count as u64);
            serial::print(", Block size: ");
            serial::print_u64(stor_info.block_size as u64);
            serial::println(" bytes)");
            passed += 1;
        } else {
            serial::println("[FAILED: Storage geometry error]");
        }
    } else {
        serial::println("[SKIPPED: No storage device detected]");
        skipped += 1;
    }

    // Test 9: Category 9 - Real-Time Input Subsystem (Mouse & Keyboard)
    total += 1;
    serial::print("[NATIVE TEST 9/25] Real-Time Input Subsystem (Mouse Coordinates & Keys)... ");
    let mut m_state = PurpleMouseState::default();
    let res = dispatch_native_syscall(
        SYS_PURPLE_INPUT_MOUSE_STATE,
        &raw mut m_state as u64,
        0,
        0,
        0,
        0,
        0,
    );
    if res == 0 {
        serial::println("[PASSED] (Mouse state query returned)");
        passed += 1;
    } else {
        serial::println("[FAILED: Input subsystem error]");
    }

    // Test 10: Category 10 - Process Management & Sandbox Security
    total += 1;
    serial::print("[NATIVE TEST 10/25] Native Process Capabilities & Security Sandbox... ");
    let caps = dispatch_native_syscall(SYS_PURPLE_SEC_CAP_GET, 0, 0, 0, 0, 0, 0);
    let saved_caps = {
        let cpu_id = task::get_current_cpu();
        let s = SCHED.lock();
        s.current[cpu_id]
            .map(|idx| s.tasks[idx].cap_mask)
            .unwrap_or(0)
    };
    let _ = dispatch_native_syscall(
        SYS_PURPLE_SEC_CAP_DROP,
        PURPLE_CAP_RAW_STORAGE,
        0,
        0,
        0,
        0,
        0,
    );
    let dropped_caps = dispatch_native_syscall(SYS_PURPLE_SEC_CAP_GET, 0, 0, 0, 0, 0, 0);
    // Restore exactly the mask that was present before the drop.
    let cpu_id = task::get_current_cpu();
    let mut s = SCHED.lock();
    if let Some(idx) = s.current[cpu_id] {
        s.tasks[idx].cap_mask = saved_caps;
    }
    drop(s);
    if caps != 0 && (dropped_caps & PURPLE_CAP_RAW_STORAGE as i64) == 0 {
        serial::println("[PASSED] (Capability mask drop/get verified)");
        passed += 1;
    } else {
        serial::println("[FAILED: Sandbox capability failure]");
    }

    // Test 11: Memory Pressure & Heap Fragmentation Diagnostics
    total += 1;
    serial::print("[NATIVE TEST 11/25] Heap Pressure & Fragmentation Diagnostics... ");
    let hdiag = crate::mm::heap::diagnostics();
    if hdiag.total_bytes > 0
        && hdiag.peak_allocated_bytes >= hdiag.allocated_bytes
        && hdiag.fragmentation_pct <= 100
    {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 12: Unified Kernel Event & FS Watch Bus
    total += 1;
    serial::print("[NATIVE TEST 12/25] Kernel Event Bus & VFS Notifications... ");
    let base_seq = crate::kernel::events::latest_seq();
    let _ = dispatch_native_syscall(
        SYS_PURPLE_EVENT_SUB,
        crate::kernel::events::EVENT_ALL as u64,
        0,
        0,
        0,
        0,
        0,
    );
    let _ = crate::fs::vfs::write("/tmp/.ev_test", b"ev");
    let _ = crate::fs::vfs::delete("/tmp/.ev_test");
    let mut evs = [crate::kernel::events::KernelEvent::EMPTY; 8];
    let ev_n = dispatch_native_syscall(
        SYS_PURPLE_EVENT_POLL,
        base_seq,
        &raw mut evs as u64,
        8,
        0,
        0,
        0,
    );
    let bad_ev = dispatch_native_syscall(SYS_PURPLE_EVENT_POLL, 0, 0, 0, 0, 0, 0);
    if ev_n >= 2 && bad_ev == -EINVAL {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 13: Security Audit Ring Buffer
    total += 1;
    serial::print("[NATIVE TEST 13/25] Security Audit Ring & Invalid Arg Guard... ");
    let mut audits = [crate::crypto::audit::AuditEntry::EMPTY; 8];
    let aud_n = dispatch_native_syscall(
        SYS_PURPLE_SEC_AUDIT_READ,
        &raw mut audits as u64,
        8,
        0,
        0,
        0,
        0,
    );
    let bad_aud = dispatch_native_syscall(SYS_PURPLE_SEC_AUDIT_READ, 0, 0, 0, 0, 0, 0);
    if aud_n >= 1 && bad_aud == -EINVAL {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 14: Native Loopback Interface (127.0.0.1)
    total += 1;
    serial::print("[NATIVE TEST 14/25] Native Loopback Interface (127.0.0.1)... ");
    let before_lo = crate::net::loopback_packet_count();
    let ping_res = crate::net::ping([127, 0, 0, 1]);
    let after_lo = crate::net::loopback_packet_count();
    if ping_res.is_ok() && after_lo > before_lo {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 15: Subsystem Health Watchdog & Boot Timings
    total += 1;
    serial::print("[NATIVE TEST 15/25] System Health Watchdog & Null Guard... ");
    let mut hrep = crate::kernel::health::SystemHealthReport::default();
    let hres = dispatch_native_syscall(SYS_PURPLE_HEALTH_CHECK, &raw mut hrep as u64, 0, 0, 0, 0, 0);
    let bad_h = dispatch_native_syscall(SYS_PURPLE_HEALTH_CHECK, 0, 0, 0, 0, 0, 0);
    if hres == 0 && hrep.heap_total > 0 && bad_h == -EINVAL {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 16: IPC Diagnostics & Null Guard
    total += 1;
    serial::print("[NATIVE TEST 16/25] IPC Channel/Pipe Stats & Null Guard... ");
    let mut ipc_st = PurpleIpcStats::default();
    let ires = dispatch_native_syscall(SYS_PURPLE_IPC_STATS, &raw mut ipc_st as u64, 0, 0, 0, 0, 0);
    let bad_i = dispatch_native_syscall(SYS_PURPLE_IPC_STATS, 0, 0, 0, 0, 0, 0);
    if ires == 0 && bad_i == -EINVAL {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 17: Event Bus Subscriber Capacity & Overflow Guard
    total += 1;
    serial::print("[NATIVE TEST 17/25] Event Bus Subscriber Overflow & Unsubscribe... ");
    let mut sub_count = 0u32;
    let mut overflowed = false;
    for pid in 9001u32..9040u32 {
        match crate::kernel::events::subscribe(pid, crate::kernel::events::EVENT_ALL) {
            Ok(()) => sub_count += 1,
            Err(_) => {
                overflowed = true;
                break;
            }
        }
    }
    for pid in 9001u32..(9001 + sub_count) {
        crate::kernel::events::unsubscribe(pid);
    }
    if sub_count >= 30 && overflowed {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 18: Security Audit Read Authorization
    total += 1;
    serial::print("[NATIVE TEST 18/25] Security Audit Read Authorization (-EPERM)... ");
    let mut aud_buf = [crate::crypto::audit::AuditEntry::EMPTY; 4];
    let saved_caps18 = {
        let s = task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        s.current[cpu]
            .map(|idx| s.tasks[idx].cap_mask)
            .unwrap_or(0)
    };
    let _ = dispatch_native_syscall(SYS_PURPLE_SEC_CAP_DROP, PURPLE_CAP_SYS_ADMIN, 0, 0, 0, 0, 0);
    let unauth = dispatch_native_syscall(
        SYS_PURPLE_SEC_AUDIT_READ,
        aud_buf.as_mut_ptr() as u64,
        4,
        0,
        0,
        0,
        0,
    );
    {
        let mut s = task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        if let Some(idx) = s.current[cpu] {
            s.tasks[idx].cap_mask = saved_caps18;
        }
    }
    if unauth == -EPERM {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 19: Truthful Syscall Telemetry Counter
    total += 1;
    serial::print("[NATIVE TEST 19/25] Truthful Syscall Telemetry Accounting... ");
    let sc_cnt = {
        let s = task::SCHED.lock();
        let cpu = crate::kernel::smp::get_current_cpu();
        s.current[cpu].map(|idx| s.tasks[idx].syscall_count).unwrap_or(0)
    };
    if sc_cnt > 0 {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 20: First-Run Auth Enrollment, Recovery & Lockout Hardening
    total += 1;
    serial::print("[NATIVE TEST 20/25] First-Run Auth Enrollment & Bypass Guard... ");
    if crate::kernel::desktop_lock::run_auth_self_test() {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 21: AegisFS v4 Journal Durability & Power-Failure Injection
    total += 1;
    serial::print("[NATIVE TEST 21/25] AegisFS Journal Fault-Injection & Recovery... ");
    if crate::fs::aegisfs_v4::run_journal_fault_tests() {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 22: VMM Refcounted Page-Table Ownership & Isolation
    total += 1;
    serial::print("[NATIVE TEST 22/25] VMM Page-Table Ownership, Clone & Churn... ");
    if crate::mm::vmm::run_vmm_ownership_tests() {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 23: Graphics Bounds, Refresh Safety & Hardware Correctness
    total += 1;
    serial::print("[NATIVE TEST 23/25] Graphics Bounds, Refresh & Hardware Safety... ");
    let mut g_hw_ok = true;
    // Reject oversized / overflow surface allocations
    if crate::compositor::surface::Surface::new(0, 100).is_some()
        || crate::compositor::surface::Surface::new(16384, 16384).is_some()
        || crate::compositor::surface::Surface::new(usize::MAX / 2, 4).is_some()
    {
        g_hw_ok = false;
    }
    // Dynamic refresh rate clamping
    let orig_hz = crate::compositor::desktop::current_refresh_hz();
    crate::compositor::desktop::set_refresh_hz(144);
    if crate::compositor::desktop::current_refresh_hz() != 144 {
        g_hw_ok = false;
    }
    crate::compositor::desktop::set_refresh_hz(0);
    if crate::compositor::desktop::current_refresh_hz() != 30 {
        g_hw_ok = false;
    }
    crate::compositor::desktop::set_refresh_hz(orig_hz);
    // Reject non-existent PCI device power state & safe thermal query & hot-unplug miss
    if crate::drivers::pci::set_power_state(255, 31, 7, 3).is_ok()
        || crate::drivers::block_dev::unregister_by_name("/usb/nonexistent")
    {
        g_hw_ok = false;
    }
    let _ = crate::kernel::power::cpu_thermal_celsius();
    if g_hw_ok {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 24: Motion Engine, Toast Suppression & io_ring Cross-PID DMA Guard
    total += 1;
    serial::print("[NATIVE TEST 24/25] Motion Engine, Toasts & io_ring Guard... ");
    let mut m_ok = true;
    let orig_tier = crate::compositor::motion::configured_tier();
    crate::compositor::motion::set_quality_tier(crate::compositor::motion::QualityTier::Cinematic);
    let mut tl = crate::compositor::motion::Timeline::settled(0);
    tl.retarget(1000, 200, crate::compositor::motion::EaseCurve::EaseOutCubic);
    let _ = tl.advance(100);
    if tl.current <= 0 || tl.current >= 1000 {
        m_ok = false;
    }
    tl.reverse();
    if tl.to != 0 {
        m_ok = false;
    }
    let mut sp = crate::compositor::motion::Spring::new(0, 220, 28);
    sp.set_target(500);
    let _ = sp.step(16);
    if sp.value() <= 0 {
        m_ok = false;
    }
    // Numerical easing curve & Minimal-tier verification
    if crate::compositor::motion::EaseCurve::Linear.evaluate_permille(500) != 500
        || crate::compositor::motion::EaseCurve::EaseOutCubic.evaluate_permille(500) != 875
        || crate::compositor::motion::EaseCurve::EaseInOutCubic.evaluate_permille(500) != 500
        || crate::compositor::motion::EaseCurve::EaseOutBack.evaluate_permille(1000) != 1000
    {
        m_ok = false;
    }
    tl.cancel();
    if tl.active {
        m_ok = false;
    }
    crate::compositor::motion::set_quality_tier(crate::compositor::motion::QualityTier::Minimal);
    if crate::compositor::motion::blur_enabled() || crate::compositor::motion::duration_scale_pct() != 0 {
        m_ok = false;
    }
    crate::compositor::motion::set_quality_tier(orig_tier);
    if let (Ok(ring_id), Ok((buf_idx, _)), Ok((own_buf, _))) = (
        crate::kernel::io_ring::setup(101),
        crate::kernel::io_ring::register_dma_buf(1, 202),
        crate::kernel::io_ring::register_dma_buf(1, 101),
    ) {
        let sqe_cross = crate::kernel::io_ring::IoSqe {
            opcode: 1,
            flags: 0,
            fd: 0,
            offset: 0,
            addr: buf_idx as u64,
            len: 16,
            user_data: 77,
        };
        let sqe_bad_fd = crate::kernel::io_ring::IoSqe {
            opcode: 1,
            flags: 0,
            fd: -1,
            offset: 0,
            addr: own_buf as u64,
            len: 16,
            user_data: 78,
        };
        let sqe_oob_len = crate::kernel::io_ring::IoSqe {
            opcode: 2,
            flags: 0,
            fd: 1,
            offset: 0,
            addr: own_buf as u64,
            len: 8192,
            user_data: 79,
        };
        if crate::kernel::io_ring::push_sqe(ring_id, sqe_cross).is_err()
            || crate::kernel::io_ring::push_sqe(ring_id, sqe_bad_fd).is_err()
            || crate::kernel::io_ring::push_sqe(ring_id, sqe_oob_len).is_err()
            || crate::kernel::io_ring::submit_and_process(ring_id, 3) != Ok(3)
            || crate::kernel::io_ring::pop_cqe(ring_id).map(|c| c.res) != Some(-14)
            || crate::kernel::io_ring::pop_cqe(ring_id).map(|c| c.res) != Some(-9)
            || crate::kernel::io_ring::pop_cqe(ring_id).map(|c| c.res) != Some(-14)
            || crate::kernel::io_ring::unregister_dma_buf(buf_idx, 101).is_ok()
            || crate::kernel::io_ring::unregister_dma_buf(buf_idx, 202).is_err()
            || crate::kernel::io_ring::unregister_dma_buf(own_buf, 101).is_err()
            || crate::kernel::io_ring::destroy_ring(ring_id, 202).is_ok()
            || crate::kernel::io_ring::destroy_ring(ring_id, 101).is_err()
        {
            m_ok = false;
        }
    }
    if m_ok {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::println("[FAILED]");
    }

    // Test 25: Gaming Mode, Controller Deadzone & Transactional Updater
    total += 1;
    serial::print("[NATIVE TEST 25/25] Gaming Mode, Controllers & Updater... ");
    let mut g2_ok = true;
    let mut g2_fail: &str = "";
    let (_, before_policy) = crate::kernel::topology_sched::snapshot();
    let before_active = crate::kernel::gaming::is_active();
    crate::kernel::gaming::set_enabled(true);
    if !crate::kernel::gaming::is_active() {
        g2_ok = false;
        g2_fail = "active";
    }
    // Toast overlay must be suppressed while Gaming Mode is active
    if crate::kernel::desktop_services::latest_toast(u64::MAX / 2).is_some() {
        g2_ok = false;
        g2_fail = "toast";
    }
    crate::kernel::gaming::set_enabled(before_active);
    let (_, after_policy) = crate::kernel::topology_sched::snapshot();
    if !before_active && after_policy != before_policy {
        g2_ok = false;
        g2_fail = "policy";
    }
    if let Some(cidx) = crate::kernel::gaming::register_controller(0x045e, 0x02ea, 2048) {
        let _ = crate::kernel::gaming::update_controller(cidx, 1000, -5000, 0, 0, 0x5);
        if let Some(st) = crate::kernel::gaming::get_controller(cidx) {
            if st.left_x != 0 || st.left_y != -5000 || st.buttons != 0x5 {
                g2_ok = false;
            }
        } else {
            g2_ok = false;
        }
        let _ = crate::kernel::gaming::unregister_controller(cidx);
    }
    if !crate::kernel::gaming::set_game_profile("purple-arena", 144, true) {
        g2_ok = false;
        g2_fail = "profile";
    }
    let payload = b"purple-os-kernel-patch-v2";
    let digest = crate::crypto::sha256::hash(payload);
    let mut bad_digest = digest;
    bad_digest[0] ^= 0xff;
    // Hardened updater policy: hash-only staging succeeds for integrity,
    // commit() MUST refuse unsigned/hash-only updates, and rollback() recovers.
    if crate::kernel::updater::stage_and_verify("2.0.1", payload, &bad_digest).is_ok()
        || crate::kernel::updater::stage_and_verify_signed("2.0.1", payload, &[0u8; 256]).is_ok()
        || crate::kernel::updater::stage_and_verify("2.0.1", payload, &digest).is_err()
        || crate::kernel::updater::commit().is_ok()
        || crate::kernel::updater::rollback().is_err()
        || crate::kernel::updater::status().state != crate::kernel::updater::UpdateState::RolledBack
    {
        g2_ok = false;
        g2_fail = "updater";
    }
    let _ = crate::kernel::updater::recovery_check();
    // Verify SYS_FUTEX invalid/unaligned pointer rejection
    if crate::kernel::posix::posix_futex(0, 0, 0).is_ok()
        || crate::kernel::posix::posix_futex(3, 1, 1).is_ok()
    {
        g2_ok = false;
        g2_fail = "futex";
    }
    if g2_ok {
        serial::println("[PASSED]");
        passed += 1;
    } else {
        serial::print("[FAILED");
        if !g2_fail.is_empty() {
            serial::print(": ");
            serial::print(g2_fail);
        }
        serial::println("]");
    }

    serial::println("-------------------------------------------------------");
    serial::print("Native Syscall Test Summary: ");
    serial::print_u64(passed as u64);
    serial::print("/");
    serial::print_u64(total as u64);
    serial::print(" Subsystem checks passed; skipped: ");
    serial::print_u64(skipped as u64);
    serial::println(" (not a conformance result)");
    serial::println("=======================================================\n");

    (passed, total)
}
