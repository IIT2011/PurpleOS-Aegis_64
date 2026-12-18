//! Kernel Virtio-Input driver.
//!
//! Modern Virtio-PCI transport for input devices (PCI `1AF4:1052`).  The
//! event queue (0) carries evdev-style key, button and motion events; the
//! status queue (1) carries feedback such as keyboard LED state.  Keyboard
//! events are translated to PS/2 set-1 scancodes and fed into the existing
//! keyboard ring, pointer/tablet motion updates the PS/2 mouse position
//! through its public API.  The device is polled; no interrupt handler is
//! registered.

use aegis3d::virtio_gpu::{
    parse_pci_capabilities, QueueRequest, VirtioMmio, VirtioPciLayout, VirtioPciModern,
    DESC_F_WRITE,
};

use crate::drivers::{dma, keyboard, mouse, pci, purple_detect, serial, video};
use crate::mm::vmm;
use crate::sync::Spinlock;
use core::sync::atomic::{fence, Ordering};

const VIRTIO_INPUT_VENDOR: u16 = 0x1af4;
/// Modern (non-transitional) Virtio input device.
const VIRTIO_INPUT_DEVICE: u16 = 0x1052;

const EVENT_QUEUE: u16 = 0;
const STATUS_QUEUE: u16 = 1;
const QUEUE_SIZE: u16 = 64;
const QUEUE_PAGES_BYTES: usize = 4096;
const EVENT_BYTES: usize = 8;
const EVENT_BUFFER_BYTES: usize = EVENT_BYTES * QUEUE_SIZE as usize;
const STATUS_BYTES: usize = 8;
/// Events drained from one queue per poll call.
const EVENT_POLL_LIMIT: usize = QUEUE_SIZE as usize;
const RESET_POLL_LIMIT: u32 = 100_000;
const MAX_INPUT_DEVICES: usize = 4;

// `virtio_input_config` layout and selectors.
const CFG_SIZE_OFFSET: u64 = 2;
const CFG_UNION_OFFSET: u64 = 8;
const CFG_ID_NAME: u8 = 0x01;
const CFG_EV_BITS: u8 = 0x11;
const CFG_ABS_INFO: u8 = 0x12;
const ABS_INFO_BYTES: u8 = 20;

// evdev event types, codes and values used by this driver.
const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
const EV_LED: u16 = 0x11;
const SYN_REPORT: u16 = 0x00;
const SYN_DROPPED: u16 = 0x03;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const LED_CAPSL: u16 = 0x01;
const KEY_CAPSLOCK: u16 = 58;
const BTN_FIRST: u16 = 0x100;
const BTN_LAST: u16 = 0x151;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct DmaPage {
    cpu: u64,
    dma: u64,
}

struct KernelMmio {
    bars: [u64; 6],
}

fn mmio_read8(address: u64) -> u8 {
    // SAFETY: address is inside a BAR mapped PAGE_MMIO by `map_virtio_bars`.
    unsafe { core::ptr::read_volatile(address as *const u8) }
}

fn mmio_read16(address: u64) -> u16 {
    // SAFETY: see `mmio_read8`; 16-bit access is aligned by the Virtio layout.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn mmio_read32(address: u64) -> u32 {
    // SAFETY: see `mmio_read8`; 32-bit access is aligned by the Virtio layout.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn mmio_write8(address: u64, value: u8) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u8, value) }
}

fn mmio_write16(address: u64, value: u16) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn mmio_write32(address: u64, value: u32) {
    // SAFETY: see `mmio_read8`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

impl KernelMmio {
    fn address(&self, bar: u8, offset: u64) -> Option<u64> {
        let base = *self.bars.get(bar as usize)?;
        if base == 0 {
            None
        } else {
            base.checked_add(offset)
        }
    }
}

impl VirtioMmio for KernelMmio {
    fn read8(&mut self, bar: u8, offset: u64) -> u8 {
        self.address(bar, offset).map(mmio_read8).unwrap_or(0)
    }

    fn read16(&mut self, bar: u8, offset: u64) -> u16 {
        self.address(bar, offset).map(mmio_read16).unwrap_or(0)
    }

    fn read32(&mut self, bar: u8, offset: u64) -> u32 {
        self.address(bar, offset).map(mmio_read32).unwrap_or(0)
    }

    fn write8(&mut self, bar: u8, offset: u64, value: u8) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write8(address, value);
        }
    }

    fn write16(&mut self, bar: u8, offset: u64, value: u16) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write16(address, value);
        }
    }

    fn write32(&mut self, bar: u8, offset: u64, value: u32) {
        if let Some(address) = self.address(bar, offset) {
            mmio_write32(address, value);
        }
    }
}

fn read_u16(address: u64) -> u16 {
    // SAFETY: queue and event memory is DMA-visible RAM owned by this module;
    // accesses are aligned and within an allocated page.
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn write_u16(address: u64, value: u16) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn read_u32(address: u64) -> u32 {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn write_u32(address: u64, value: u32) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u32, value) }
}

fn write_u64(address: u64, value: u64) {
    // SAFETY: see `read_u16`.
    unsafe { core::ptr::write_volatile(address as *mut u64, value) }
}

fn read_pci_config(device: &pci::PciDevice) -> [u8; 256] {
    let mut config = [0u8; 256];
    let mut offset = 0usize;
    while offset < config.len() {
        let value = pci::read_config_u32(device.bus, device.slot, device.func, offset as u8);
        config[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        offset += 4;
    }
    config
}

/// Clear PCI bus-master enable after a failed bring-up.
fn disable_bus_mastering(device: &pci::PciDevice) {
    let command = pci::read_config_u32(device.bus, device.slot, device.func, 0x04) as u16;
    pci::write_config_u32(
        device.bus,
        device.slot,
        device.func,
        0x04,
        u32::from(command & !0x0004),
    );
}

fn raw_bar(device: &pci::PciDevice, index: usize) -> u32 {
    match index {
        0 => device.bar0,
        1 => device.bar1,
        2 => device.bar2,
        3 => device.bar3,
        4 => device.bar4,
        5 => device.bar5,
        _ => u32::MAX,
    }
}

fn map_virtio_bars(
    device: &pci::PciDevice,
    layout: VirtioPciLayout,
) -> Result<KernelMmio, &'static str> {
    let mut bars = [0u64; 6];
    for capability in [layout.common, layout.notify, layout.isr, layout.device]
        .into_iter()
        .flatten()
    {
        let index = capability.bar as usize;
        if index >= 6 || raw_bar(device, index) & 1 != 0 {
            return Err("Virtio capability is not in an MMIO BAR");
        }
        let base = device.bar_addr_64(index);
        if base == 0 || capability.length == 0 {
            return Err("Virtio MMIO BAR is unavailable");
        }
        let start = base
            .checked_add(capability.offset as u64)
            .ok_or("Virtio MMIO offset overflow")?;
        let length = capability.length as usize;
        vmm::map_mmio_range(start, length)?;
        bars[index] = base;
    }
    Ok(KernelMmio { bars })
}

fn allocate_dma(bytes: usize) -> Result<DmaPage, &'static str> {
    // SAFETY: the kernel DMA helper returns a zeroed, page-aligned,
    // kernel-owned coherent allocation.
    let (pointer, dma) = unsafe { dma::alloc_coherent(bytes) }.ok_or("DMA allocation failed")?;
    Ok(DmaPage {
        cpu: pointer as u64,
        dma,
    })
}

fn free_dma(page: DmaPage, bytes: usize) {
    if page.cpu != 0 {
        // SAFETY: page was returned by allocate_dma and is freed once after
        // the queue using it is gone.
        unsafe { dma::free_coherent(page.cpu as *mut u8, bytes) };
    }
}

/// Split-virtqueue descriptor (16 bytes, little endian in memory).
fn write_descriptor(base: u64, index: u16, address: u64, length: u32, flags: u16) {
    let entry = base + u64::from(index) * 16;
    write_u64(entry, address);
    write_u32(entry + 8, length);
    write_u16(entry + 12, flags);
    write_u16(entry + 14, 0);
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct InputEvent {
    type_: u16,
    code: u16,
    value: u32,
}

impl InputEvent {
    fn read(address: u64) -> Self {
        Self {
            type_: read_u16(address),
            code: read_u16(address + 2),
            value: read_u32(address + 4),
        }
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
struct AbsAxis {
    min: u32,
    max: u32,
}

/// Translate a Linux `KEY_*` code to a PS/2 set-1 scancode.
///
/// The evdev key codes for the main key block are the AT scancodes, so those
/// map by identity; the extended keys need the `E0` prefix.
fn keycode_to_scancode(code: u16) -> Option<(bool, u8)> {
    match code {
        0x01..=0x53 => Some((false, code as u8)),
        // 102nd key, F11, F12 keep their set-1 positions.
        0x56..=0x58 => Some((false, code as u8)),
        0x60 => Some((true, 0x1c)), // keypad enter
        0x61 => Some((true, 0x1d)), // right ctrl
        0x62 => Some((true, 0x35)), // keypad slash
        0x63 => Some((true, 0x37)), // print screen
        0x64 => Some((true, 0x38)), // right alt
        0x66 => Some((true, 0x47)), // home
        0x67 => Some((true, 0x48)), // up
        0x68 => Some((true, 0x49)), // page up
        0x69 => Some((true, 0x4b)), // left
        0x6a => Some((true, 0x4d)), // right
        0x6b => Some((true, 0x4f)), // end
        0x6c => Some((true, 0x50)), // down
        0x6d => Some((true, 0x51)), // page down
        0x6e => Some((true, 0x52)), // insert
        0x6f => Some((true, 0x53)), // delete
        0x7d => Some((true, 0x5b)), // left meta
        0x7e => Some((true, 0x5c)), // right meta
        0x7f => Some((true, 0x5d)), // compose
        _ => None,
    }
}

fn scale_abs(value: u32, axis: AbsAxis, extent: u32) -> i32 {
    if axis.max <= axis.min || extent == 0 {
        return 0;
    }
    let span = u64::from(axis.max - axis.min);
    let scaled =
        u64::from(value.saturating_sub(axis.min)) * u64::from(extent.saturating_sub(1)) / span;
    scaled as i32
}

struct VirtioInput {
    transport: VirtioPciModern<KernelMmio>,
    location: (u8, u8, u8),
    event_desc: DmaPage,
    event_avail: DmaPage,
    event_used: DmaPage,
    status_desc: DmaPage,
    status_avail: DmaPage,
    status_used: DmaPage,
    event_buffers: DmaPage,
    status_buffer: DmaPage,
    event_avail_index: u16,
    event_published: u16,
    event_used_seen: u16,
    status_avail_index: u16,
    status_used_seen: u16,
    status_in_flight: bool,
    pending_led: Option<InputEvent>,
    abs_x: Option<AbsAxis>,
    abs_y: Option<AbsAxis>,
    rel_x: i32,
    rel_y: i32,
    abs_pending_x: Option<u32>,
    abs_pending_y: Option<u32>,
    logged_button_skip: bool,
    logged_wheel_skip: bool,
    logged_axis_skip: bool,
    logged_motion_note: bool,
}

impl VirtioInput {
    fn new(transport: VirtioPciModern<KernelMmio>, location: (u8, u8, u8)) -> Self {
        Self {
            transport,
            location,
            event_desc: DmaPage::default(),
            event_avail: DmaPage::default(),
            event_used: DmaPage::default(),
            status_desc: DmaPage::default(),
            status_avail: DmaPage::default(),
            status_used: DmaPage::default(),
            event_buffers: DmaPage::default(),
            status_buffer: DmaPage::default(),
            event_avail_index: 0,
            event_published: 0,
            event_used_seen: 0,
            status_avail_index: 0,
            status_used_seen: 0,
            status_in_flight: false,
            pending_led: None,
            abs_x: None,
            abs_y: None,
            rel_x: 0,
            rel_y: 0,
            abs_pending_x: None,
            abs_pending_y: None,
            logged_button_skip: false,
            logged_wheel_skip: false,
            logged_axis_skip: false,
            logged_motion_note: false,
        }
    }

    /// Hand every event buffer to the device once and ring the doorbell.
    fn fill_event_queue(&mut self) {
        for index in 0..QUEUE_SIZE {
            let address = self.event_buffers.dma + u64::from(index) * EVENT_BYTES as u64;
            write_descriptor(
                self.event_desc.cpu,
                index,
                address,
                EVENT_BYTES as u32,
                DESC_F_WRITE,
            );
        }
        for index in 0..QUEUE_SIZE {
            self.post_event_buffer(index);
        }
        self.publish_event();
    }

    /// Return one consumed descriptor to the available ring.  Refuses to
    /// overwrite entries the device has not consumed yet.
    fn post_event_buffer(&mut self, index: u16) {
        if self.event_avail_index.wrapping_sub(self.event_used_seen) >= QUEUE_SIZE {
            return;
        }
        let slot = u64::from(self.event_avail_index % QUEUE_SIZE);
        write_u16(self.event_avail.cpu + 4 + slot * 2, index);
        self.event_avail_index = self.event_avail_index.wrapping_add(1);
    }

    fn publish_event(&mut self) {
        if self.event_published == self.event_avail_index {
            return;
        }
        fence(Ordering::SeqCst);
        write_u16(self.event_avail.cpu + 2, self.event_avail_index);
        // The notification must not be reordered before the index update.
        fence(Ordering::SeqCst);
        if self.transport.notify_queue(EVENT_QUEUE).is_ok() {
            self.event_published = self.event_avail_index;
        }
    }

    fn send_status(&mut self) {
        if self.status_in_flight {
            return;
        }
        let Some(event) = self.pending_led.take() else {
            return;
        };
        let cpu = self.status_buffer.cpu;
        write_u16(cpu, event.type_);
        write_u16(cpu + 2, event.code);
        write_u32(cpu + 4, event.value);
        write_descriptor(
            self.status_desc.cpu,
            0,
            self.status_buffer.dma,
            STATUS_BYTES as u32,
            0,
        );
        let slot = u64::from(self.status_avail_index % QUEUE_SIZE);
        write_u16(self.status_avail.cpu + 4 + slot * 2, 0);
        self.status_avail_index = self.status_avail_index.wrapping_add(1);
        fence(Ordering::SeqCst);
        write_u16(self.status_avail.cpu + 2, self.status_avail_index);
        fence(Ordering::SeqCst);
        let _ = self.transport.notify_queue(STATUS_QUEUE);
        self.status_in_flight = true;
    }

    fn poll_status(&mut self) {
        let used_index = read_u16(self.status_used.cpu + 2);
        // The device writes the used element before publishing the index.
        fence(Ordering::SeqCst);
        let mut budget = EVENT_POLL_LIMIT;
        while self.status_used_seen != used_index && budget > 0 {
            let slot = u64::from(self.status_used_seen % QUEUE_SIZE);
            let base = self.status_used.cpu + 4 + slot * 8;
            let id = read_u32(base);
            self.status_used_seen = self.status_used_seen.wrapping_add(1);
            budget -= 1;
            if id == 0 {
                self.status_in_flight = false;
            }
        }
        self.send_status();
    }

    fn poll(&mut self) {
        let mut budget = EVENT_POLL_LIMIT;
        loop {
            let used_index = read_u16(self.event_used.cpu + 2);
            if used_index == self.event_used_seen || budget == 0 {
                break;
            }
            fence(Ordering::SeqCst);
            let slot = u64::from(self.event_used_seen % QUEUE_SIZE);
            let base = self.event_used.cpu + 4 + slot * 8;
            let id = read_u32(base);
            let length = read_u32(base + 4);
            self.event_used_seen = self.event_used_seen.wrapping_add(1);
            budget -= 1;
            if id < u32::from(QUEUE_SIZE) {
                let index = id as u16;
                if length as usize >= EVENT_BYTES {
                    let address = self.event_buffers.cpu + u64::from(index) * EVENT_BYTES as u64;
                    let event = InputEvent::read(address);
                    self.handle_event(event);
                }
                self.post_event_buffer(index);
            }
        }
        self.poll_status();
        self.publish_event();
    }

    fn handle_event(&mut self, event: InputEvent) {
        match event.type_ {
            EV_SYN => match event.code {
                SYN_REPORT => self.flush_motion(),
                SYN_DROPPED => {
                    // The device lost events: drop partial packets instead of
                    // applying them to a later SYN_REPORT.
                    self.rel_x = 0;
                    self.rel_y = 0;
                    self.abs_pending_x = None;
                    self.abs_pending_y = None;
                }
                _ => {}
            },
            EV_KEY => self.handle_key(event.code, event.value),
            EV_REL => self.handle_rel(event.code, event.value),
            EV_ABS => self.handle_abs(event.code, event.value),
            _ => {}
        }
    }

    fn handle_key(&mut self, code: u16, value: u32) {
        if (BTN_FIRST..=BTN_LAST).contains(&code) {
            if !self.logged_button_skip {
                self.logged_button_skip = true;
                serial::println(
                    "Virtio-Input: pointer buttons have no kernel injection API; skipped",
                );
            }
            return;
        }
        // Typematic repeats are generated by the keyboard layer itself.
        if value == 2 {
            return;
        }
        let Some((extended, scancode)) = keycode_to_scancode(code) else {
            return;
        };
        if extended {
            keyboard::process_scancode(0xE0);
        }
        if value == 0 {
            keyboard::process_scancode(scancode | 0x80);
        } else {
            keyboard::process_scancode(scancode);
            if code == KEY_CAPSLOCK {
                let caps = keyboard::caps_lock_active();
                self.queue_led(LED_CAPSL, if caps { 1 } else { 0 });
            }
        }
    }

    fn handle_rel(&mut self, code: u16, value: u32) {
        let delta = value as i32;
        match code {
            REL_X => self.rel_x = self.rel_x.saturating_add(delta),
            REL_Y => self.rel_y = self.rel_y.saturating_add(delta),
            REL_WHEEL | REL_HWHEEL => {
                if !self.logged_wheel_skip {
                    self.logged_wheel_skip = true;
                    serial::println(
                        "Virtio-Input: wheel events have no kernel injection API; skipped",
                    );
                }
            }
            _ => {}
        }
    }

    fn handle_abs(&mut self, code: u16, value: u32) {
        match code {
            ABS_X => self.abs_pending_x = Some(value),
            ABS_Y => self.abs_pending_y = Some(value),
            _ => {
                if !self.logged_axis_skip {
                    self.logged_axis_skip = true;
                    serial::println("Virtio-Input: unsupported absolute axis; skipped");
                }
            }
        }
    }

    fn queue_led(&mut self, code: u16, value: u32) {
        self.pending_led = Some(InputEvent {
            type_: EV_LED,
            code,
            value,
        });
        self.send_status();
    }

    /// Apply a REL/ABS packet to the pointer position at `SYN_REPORT`.
    fn flush_motion(&mut self) {
        let (mut x, mut y) = {
            let state = mouse::MOUSE.lock();
            (state.x, state.y)
        };
        let (width, height) = if video::is_available() {
            (video::get_width() as u32, video::get_height() as u32)
        } else {
            (1024, 768)
        };
        let max_x = width.saturating_sub(1) as i32;
        let max_y = height.saturating_sub(1) as i32;

        let mut moved = false;
        if self.rel_x != 0 || self.rel_y != 0 {
            // evdev relative axes already use screen orientation (Y down).
            x = x.saturating_add(self.rel_x);
            y = y.saturating_add(self.rel_y);
            self.rel_x = 0;
            self.rel_y = 0;
            moved = true;
        }
        if let (Some(value), Some(axis)) = (self.abs_pending_x.take(), self.abs_x) {
            x = scale_abs(value, axis, width);
            moved = true;
        }
        if let (Some(value), Some(axis)) = (self.abs_pending_y.take(), self.abs_y) {
            y = scale_abs(value, axis, height);
            moved = true;
        }
        if !moved {
            return;
        }
        mouse::set_position(x.clamp(0, max_x), y.clamp(0, max_y));
        if !self.logged_motion_note {
            self.logged_motion_note = true;
            serial::println(
                "Virtio-Input: pointer position updated; no compositor event injection API",
            );
        }
    }
}

impl Drop for VirtioInput {
    fn drop(&mut self) {
        // Stop the device before returning queue memory to the allocator: a
        // device that still owns the queues could DMA into freed pages.
        let _ = self.transport.reset(RESET_POLL_LIMIT);
        free_dma(self.event_desc, QUEUE_PAGES_BYTES);
        free_dma(self.event_avail, QUEUE_PAGES_BYTES);
        free_dma(self.event_used, QUEUE_PAGES_BYTES);
        free_dma(self.status_desc, QUEUE_PAGES_BYTES);
        free_dma(self.status_avail, QUEUE_PAGES_BYTES);
        free_dma(self.status_used, QUEUE_PAGES_BYTES);
        free_dma(self.event_buffers, EVENT_BUFFER_BYTES);
        free_dma(self.status_buffer, STATUS_BYTES);
    }
}

struct InputState {
    devices: [Option<VirtioInput>; MAX_INPUT_DEVICES],
}

static INPUT_STATE: Spinlock<InputState> = Spinlock::new(InputState {
    devices: [const { None }; MAX_INPUT_DEVICES],
});

fn config_select(
    transport: &mut VirtioPciModern<KernelMmio>,
    select: u8,
    subsel: u8,
) -> Option<u8> {
    transport.write_device_config8(0, select).ok()?;
    transport.write_device_config8(1, subsel).ok()?;
    transport.read_device_config8(CFG_SIZE_OFFSET).ok()
}

fn read_config_u32(transport: &mut VirtioPciModern<KernelMmio>, offset: u64) -> Option<u32> {
    let mut bytes = [0u8; 4];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = transport.read_device_config8(offset + index as u64).ok()?;
    }
    Some(u32::from_le_bytes(bytes))
}

fn read_config_string(
    transport: &mut VirtioPciModern<KernelMmio>,
    select: u8,
) -> ([u8; 64], usize) {
    let mut bytes = [0u8; 64];
    let Some(size) = config_select(transport, select, 0) else {
        return (bytes, 0);
    };
    let length = (size as usize).min(bytes.len());
    for (index, byte) in bytes.iter_mut().take(length).enumerate() {
        *byte = transport
            .read_device_config8(CFG_UNION_OFFSET + index as u64)
            .unwrap_or(0);
    }
    (bytes, length)
}

fn read_ev_bits_size(transport: &mut VirtioPciModern<KernelMmio>, event_type: u8) -> u8 {
    config_select(transport, CFG_EV_BITS, event_type).unwrap_or(0)
}

fn read_abs_axis(transport: &mut VirtioPciModern<KernelMmio>, axis: u8) -> Option<AbsAxis> {
    let size = config_select(transport, CFG_ABS_INFO, axis)?;
    if size < ABS_INFO_BYTES {
        return None;
    }
    let min = read_config_u32(transport, CFG_UNION_OFFSET)?;
    let max = read_config_u32(transport, CFG_UNION_OFFSET + 4)?;
    if max <= min {
        return None;
    }
    Some(AbsAxis { min, max })
}

fn bring_up(device: &pci::PciDevice) -> Result<VirtioInput, &'static str> {
    pci::enable_bus_mastering(device.bus, device.slot, device.func);
    match bring_up_inner(device) {
        Ok(input) => Ok(input),
        Err(reason) => {
            // Revoke bus-master enable so a failed probe leaves no
            // DMA-capable owner behind.
            disable_bus_mastering(device);
            Err(reason)
        }
    }
}

fn bring_up_inner(device: &pci::PciDevice) -> Result<VirtioInput, &'static str> {
    let config = read_pci_config(device);
    let layout = parse_pci_capabilities(&config);
    if !layout.complete() {
        return Err("Virtio modern PCI capabilities incomplete");
    }
    let mmio = map_virtio_bars(device, layout)?;
    let transport = VirtioPciModern::new(mmio, layout).map_err(|_| "Virtio transport rejected")?;
    let mut input = VirtioInput::new(transport, (device.bus, device.slot, device.func));

    input.event_desc = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.event_avail = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.event_used = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.status_desc = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.status_avail = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.status_used = allocate_dma(QUEUE_PAGES_BYTES)?;
    input.event_buffers = allocate_dma(EVENT_BUFFER_BYTES)?;
    input.status_buffer = allocate_dma(STATUS_BYTES)?;

    let queues = [
        QueueRequest {
            index: EVENT_QUEUE,
            size: QUEUE_SIZE,
            desc_addr: input.event_desc.dma,
            avail_addr: input.event_avail.dma,
            used_addr: input.event_used.dma,
        },
        QueueRequest {
            index: STATUS_QUEUE,
            size: QUEUE_SIZE,
            desc_addr: input.status_desc.dma,
            avail_addr: input.status_avail.dma,
            used_addr: input.status_used.dma,
        },
    ];
    input
        .transport
        .initialize(0, &queues, RESET_POLL_LIMIT)
        .map_err(|_| "Virtio feature negotiation or queue setup failed")?;

    let (name, name_length) = read_config_string(&mut input.transport, CFG_ID_NAME);
    let key_events = read_ev_bits_size(&mut input.transport, EV_KEY as u8);
    let rel_events = read_ev_bits_size(&mut input.transport, EV_REL as u8);
    let abs_events = read_ev_bits_size(&mut input.transport, EV_ABS as u8);
    input.abs_x = read_abs_axis(&mut input.transport, ABS_X as u8);
    input.abs_y = read_abs_axis(&mut input.transport, ABS_Y as u8);

    serial::print("Virtio-Input: ");
    serial::print(core::str::from_utf8(&name[..name_length]).unwrap_or("?"));
    serial::print(" key=");
    serial::print_u64(u64::from(key_events));
    serial::print(" rel=");
    serial::print_u64(u64::from(rel_events));
    serial::print(" abs=");
    serial::print_u64(u64::from(abs_events));
    if let Some(axis) = input.abs_x {
        serial::print(" x=");
        serial::print_u64(u64::from(axis.min));
        serial::print("-");
        serial::print_u64(u64::from(axis.max));
    }
    if let Some(axis) = input.abs_y {
        serial::print(" y=");
        serial::print_u64(u64::from(axis.min));
        serial::print("-");
        serial::print_u64(u64::from(axis.max));
    }
    serial::println("");

    input.fill_event_queue();
    Ok(input)
}

/// Probe every Virtio-Input PCI function and bring it up.
pub fn init() -> bool {
    let mut state = INPUT_STATE.lock();
    let mut available = false;
    pci::for_each_device(|device| {
        if device.vendor_id != VIRTIO_INPUT_VENDOR || device.device_id != VIRTIO_INPUT_DEVICE {
            return;
        }
        let location = (device.bus, device.slot, device.func);
        if state
            .devices
            .iter()
            .flatten()
            .any(|input| input.location == location)
        {
            available = true;
            return;
        }
        let Some(slot) = state.devices.iter().position(Option::is_none) else {
            return;
        };
        match bring_up(device) {
            Ok(input) => {
                state.devices[slot] = Some(input);
                available = true;
                serial::print("Virtio-Input: online at ");
                serial::print_u64(u64::from(device.bus));
                serial::print(":");
                serial::print_u64(u64::from(device.slot));
                serial::print(".");
                serial::print_u64(u64::from(device.func));
                serial::println(", registered with PurpleDetect");
                let address = ((device.bus as u64) << 16)
                    | ((device.slot as u64) << 11)
                    | ((device.func as u64) << 8);
                let _ = purple_detect::register(
                    purple_detect::DeviceCategory::Input,
                    "VIRTIO_IN",
                    "Virtio",
                    "Virtio Input Device",
                    "PCI",
                    address,
                    device.irq_line,
                    purple_detect::DeviceState::Active,
                );
            }
            Err(reason) => {
                serial::print("Virtio-Input: unavailable: ");
                serial::println(reason);
            }
        }
    });
    available
}

/// Drain the used rings of every initialized device and forward events.
pub fn poll_events() {
    let mut state = INPUT_STATE.lock();
    for input in state.devices.iter_mut().flatten() {
        input.poll();
    }
}

pub fn is_available() -> bool {
    INPUT_STATE.lock().devices.iter().any(Option::is_some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_block_keycodes_are_at_scancodes() {
        assert_eq!(keycode_to_scancode(1), Some((false, 0x01))); // ESC
        assert_eq!(keycode_to_scancode(30), Some((false, 0x1e))); // A
        assert_eq!(keycode_to_scancode(28), Some((false, 0x1c))); // Enter
        assert_eq!(keycode_to_scancode(103), Some((true, 0x48))); // Up
        assert_eq!(keycode_to_scancode(0x200), None);
    }

    #[test]
    fn absolute_axes_scale_to_the_screen_extent() {
        let axis = AbsAxis { min: 100, max: 200 };
        assert_eq!(scale_abs(100, axis, 640), 0);
        assert_eq!(scale_abs(200, axis, 640), 639);
        assert_eq!(scale_abs(150, axis, 640), 319);
        assert_eq!(scale_abs(7, AbsAxis { min: 0, max: 0 }, 640), 0);
    }
}
