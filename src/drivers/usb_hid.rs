//! USB HID mouse and tablet support for Aegis64.
//!
//! Implements the HID 1.11 boot-mouse report format and a report-descriptor
//! parser that locates pointer axes (relative X/Y for mice, absolute X/Y for
//! tablets), buttons and wheel in HID input reports. Motion is fed into the
//! shared [`crate::drivers::mouse::MOUSE`] position state and emitted through
//! [`crate::compositor::handle_mouse_event`].
//!
//! # Integration with `usb.rs`
//!
//! `usb.rs` owns the xHCI stack, but its enumeration, control transfers and
//! endpoint setup are private. The public xHCI surface (`XHCI`, `init_hw`,
//! `send_command`) does not expose control transfers either, so this module
//! cannot enumerate devices on its own. `usb.rs` needs a small wiring patch
//! by the integrator:
//!
//! 1. In `probe_port`, accept HID interfaces (`bInterfaceClass == 3`) with an
//!    interrupt IN endpoint. A boot mouse has subclass 1 / protocol 2; a
//!    tablet has protocol 0 and a report descriptor.
//! 2. Fetch the report descriptor (`GET_DESCRIPTOR`, type 0x22, `wIndex` =
//!    interface) and call [`attach`] with the slot, endpoint DCI, max packet
//!    size, protocol and descriptor bytes.
//! 3. In the interrupt completion handler, pass received bytes to
//!    [`handle_interrupt_report`]. Call [`detach`] when the slot is disabled.
//!
//! [`init`] only reports this wiring requirement; it never touches a device.

use crate::drivers::mouse;
use crate::drivers::serial;
use crate::drivers::usb::XHCI;
use crate::drivers::video;
use crate::sync::Spinlock;

/// Maximum number of HID pointer interfaces tracked at once.
pub const MAX_HID_DEVICES: usize = 4;
/// Upper bound for a single HID input report copied from a device.
pub const MAX_REPORT_BYTES: usize = 64;

const MAX_REPORT_LAYOUTS: usize = 8;
const MAX_LOCAL_USAGES: usize = 32;
const MAX_GLOBAL_STACK: usize = 4;
const MAX_REPORT_BITS: u32 = MAX_REPORT_BYTES as u32 * 8;

/// HID interface class.
pub const HID_CLASS: u8 = 0x03;
/// HID boot interface subclass.
pub const HID_SUBCLASS_BOOT: u8 = 0x01;
/// HID boot mouse protocol.
pub const HID_PROTOCOL_MOUSE: u8 = 0x02;

const USAGE_PAGE_GENERIC_DESKTOP: u16 = 0x01;
const USAGE_PAGE_BUTTON: u16 = 0x09;
const USAGE_X: u16 = 0x30;
const USAGE_Y: u16 = 0x31;
const USAGE_WHEEL: u16 = 0x38;

const ITEM_TYPE_MAIN: u8 = 0;
const ITEM_TYPE_GLOBAL: u8 = 1;
const ITEM_TYPE_LOCAL: u8 = 2;

const ITEM_MAIN_INPUT: u8 = 0x8;
const ITEM_MAIN_OUTPUT: u8 = 0x9;
const ITEM_MAIN_COLLECTION: u8 = 0xA;
const ITEM_MAIN_FEATURE: u8 = 0xB;
const ITEM_MAIN_END_COLLECTION: u8 = 0xC;

const ITEM_GLOBAL_USAGE_PAGE: u8 = 0x0;
const ITEM_GLOBAL_LOGICAL_MIN: u8 = 0x1;
const ITEM_GLOBAL_LOGICAL_MAX: u8 = 0x2;
const ITEM_GLOBAL_REPORT_SIZE: u8 = 0x7;
const ITEM_GLOBAL_REPORT_ID: u8 = 0x8;
const ITEM_GLOBAL_REPORT_COUNT: u8 = 0x9;
const ITEM_GLOBAL_PUSH: u8 = 0xA;
const ITEM_GLOBAL_POP: u8 = 0xB;

const ITEM_LOCAL_USAGE: u8 = 0x0;
const ITEM_LOCAL_USAGE_MIN: u8 = 0x1;
const ITEM_LOCAL_USAGE_MAX: u8 = 0x2;

/// Whether an interface is a HID boot mouse.
pub fn is_boot_mouse(class: u8, subclass: u8, protocol: u8) -> bool {
    class == HID_CLASS && subclass == HID_SUBCLASS_BOOT && protocol == HID_PROTOCOL_MOUSE
}

/// The pointer role a HID report layout was recognised as.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum HidKind {
    /// No pointer fields were recognised.
    Unknown,
    /// Relative pointer (USB mouse).
    Mouse,
    /// Absolute pointer (USB tablet).
    Tablet,
}

impl Default for HidKind {
    fn default() -> Self {
        Self::Unknown
    }
}

/// One HID field: a bit range plus its logical value range.
#[derive(Copy, Clone, Default)]
pub struct HidField {
    /// Offset of the first field in bits from the start of the report payload.
    pub bit_offset: u16,
    /// Width of one field in bits.
    pub bit_size: u8,
    /// Number of consecutive fields (used for buttons).
    pub count: u8,
    /// Logical minimum (negative means the field is signed).
    pub logical_min: i32,
    /// Logical maximum.
    pub logical_max: i32,
}

/// Pointer-relevant fields of one HID report (one report ID).
#[derive(Copy, Clone)]
pub struct ReportLayout {
    /// HID report ID, or 0 when the device does not use report IDs.
    pub report_id: u8,
    /// Total size of this report in bits.
    pub report_bits: u16,
    /// Recognised pointer role.
    pub kind: HidKind,
    /// Absolute or relative X axis.
    pub x: Option<HidField>,
    /// Absolute or relative Y axis.
    pub y: Option<HidField>,
    /// Vertical wheel.
    pub wheel: Option<HidField>,
    /// Button bits; `count` is the number of buttons in the field.
    pub buttons: Option<HidField>,
}

impl ReportLayout {
    const EMPTY: Self = Self {
        report_id: 0,
        report_bits: 0,
        kind: HidKind::Unknown,
        x: None,
        y: None,
        wheel: None,
        buttons: None,
    };

    fn is_pointer(&self) -> bool {
        self.x.is_some() || self.y.is_some() || self.buttons.is_some()
    }
}

/// Parsed HID report descriptor, reduced to pointer-relevant layouts.
#[derive(Copy, Clone)]
pub struct HidDescriptor {
    layouts: [ReportLayout; MAX_REPORT_LAYOUTS],
    count: usize,
}

impl HidDescriptor {
    /// A descriptor without any recognised pointer layout.
    pub const fn empty() -> Self {
        Self {
            layouts: [ReportLayout::EMPTY; MAX_REPORT_LAYOUTS],
            count: 0,
        }
    }

    /// Aggregated pointer role: absolute axes win over relative ones.
    pub fn kind(&self) -> HidKind {
        let mut kind = HidKind::Unknown;
        for layout in &self.layouts[..self.count] {
            match layout.kind {
                HidKind::Tablet => return HidKind::Tablet,
                HidKind::Mouse => kind = HidKind::Mouse,
                HidKind::Unknown => {}
            }
        }
        kind
    }

    /// Number of report layouts stored.
    pub fn layout_count(&self) -> usize {
        self.count
    }

    /// Select the layout matching a report and strip its report ID byte.
    fn layout_for<'a>(&self, report: &'a [u8]) -> Option<(&ReportLayout, &'a [u8])> {
        let mut fallback = None;
        for layout in &self.layouts[..self.count] {
            if !layout.is_pointer() {
                continue;
            }
            if layout.report_id == 0 {
                if fallback.is_none() {
                    fallback = Some((layout, report));
                }
            } else if report.first() == Some(&layout.report_id) {
                return Some((layout, &report[1..]));
            }
        }
        fallback
    }
}

/// Parse a HID report descriptor and keep only pointer-relevant layouts.
pub fn parse_report_descriptor(bytes: &[u8]) -> Result<HidDescriptor, &'static str> {
    if bytes.is_empty() {
        return Err("empty HID report descriptor");
    }
    let mut parser = Parser::new();
    let mut index = 0usize;
    while index < bytes.len() {
        let prefix = bytes[index];
        index += 1;
        if prefix == 0xFE {
            // Long item: prefix, data size, tag, data.
            if index + 2 > bytes.len() {
                return Err("truncated HID long item");
            }
            let size = usize::from(bytes[index]);
            index += 2;
            if index.saturating_add(size) > bytes.len() {
                return Err("truncated HID long item data");
            }
            index += size;
            continue;
        }
        let size = match prefix & 0x03 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if index.saturating_add(size) > bytes.len() {
            return Err("truncated HID item");
        }
        let mut data = 0u32;
        for offset in 0..size {
            data |= u32::from(bytes[index + offset]) << (8 * offset);
        }
        index += size;
        match (prefix >> 2) & 0x03 {
            ITEM_TYPE_MAIN => parser.main_item(prefix >> 4, data),
            ITEM_TYPE_GLOBAL => parser.global_item(prefix >> 4, data, size),
            ITEM_TYPE_LOCAL => parser.local_item(prefix >> 4, data, size),
            _ => {}
        }
    }
    let mut descriptor = HidDescriptor::empty();
    descriptor.layouts = parser.layouts;
    descriptor.count = parser.layout_count;
    Ok(descriptor)
}

/// Register a HID mouse/tablet interface discovered by `usb.rs`.
///
/// `boot_protocol` is the interface protocol byte when the device exposes a
/// boot interface (2 = boot mouse). `report_descriptor` is the HID report
/// descriptor fetched from the device, if available. Returns the registry
/// slot on success.
pub fn attach(
    slot_id: u8,
    dci: u8,
    max_packet: u16,
    boot_protocol: Option<u8>,
    report_descriptor: Option<&[u8]>,
) -> Option<usize> {
    let boot = boot_protocol == Some(HID_PROTOCOL_MOUSE);
    let descriptor = match report_descriptor {
        Some(bytes) => match parse_report_descriptor(bytes) {
            Ok(descriptor) => descriptor,
            Err(reason) => {
                serial::print("USB-HID: report descriptor rejected: ");
                serial::println(reason);
                HidDescriptor::empty()
            }
        },
        None => HidDescriptor::empty(),
    };
    let kind = if boot {
        HidKind::Mouse
    } else {
        descriptor.kind()
    };
    if kind == HidKind::Unknown {
        return None;
    }
    let device = HidDevice {
        slot_id,
        dci,
        max_packet: max_packet.max(1),
        boot,
        descriptor,
        buttons: 0,
    };
    let slot = {
        let mut registry = HID_DEVICES.lock();
        let slot = registry
            .devices
            .iter()
            .position(|entry| {
                entry
                    .as_ref()
                    .is_some_and(|dev| dev.slot_id == slot_id && dev.dci == dci)
            })
            .or_else(|| registry.devices.iter().position(Option::is_none))?;
        registry.devices[slot] = Some(device);
        slot
    };
    serial::print("USB-HID: pointer interface attached at slot ");
    serial::print_u64(u64::from(slot_id));
    serial::print(":");
    serial::print_u64(u64::from(dci));
    serial::print(" (");
    serial::println(match kind {
        HidKind::Tablet => "tablet)",
        _ => "mouse)",
    });
    Some(slot)
}

/// Forget a HID interface when its USB slot is disabled.
pub fn detach(slot_id: u8, dci: u8) {
    let mut registry = HID_DEVICES.lock();
    for entry in registry.devices.iter_mut() {
        if entry
            .as_ref()
            .is_some_and(|dev| dev.slot_id == slot_id && dev.dci == dci)
        {
            *entry = None;
        }
    }
}

/// Whether at least one HID pointer interface is registered.
pub fn is_available() -> bool {
    HID_DEVICES.lock().devices.iter().any(Option::is_some)
}

/// Feed one interrupt-IN report from a device registered with [`attach`].
///
/// The report is bounded by the endpoint max packet size and
/// [`MAX_REPORT_BYTES`]; short or unsupported reports are ignored.
pub fn handle_interrupt_report(slot_id: u8, dci: u8, report: &[u8]) {
    let mut device = {
        let registry = HID_DEVICES.lock();
        match registry
            .devices
            .iter()
            .flatten()
            .find(|dev| dev.slot_id == slot_id && dev.dci == dci)
        {
            Some(device) => *device,
            None => return,
        }
    };
    let limit = usize::from(device.max_packet).min(MAX_REPORT_BYTES).max(1);
    let report = &report[..report.len().min(limit)];
    if report.is_empty() {
        return;
    }
    device.handle_report(report);
    let mut registry = HID_DEVICES.lock();
    for entry in registry.devices.iter_mut() {
        if entry
            .as_ref()
            .is_some_and(|dev| dev.slot_id == slot_id && dev.dci == dci)
        {
            *entry = Some(device);
        }
    }
}

/// Report whether the xHCI controller is online and the HID wiring status.
///
/// Enumeration lives in `usb.rs`; this function never touches USB devices.
pub fn init() {
    let controller = XHCI
        .try_lock()
        .map(|xhci| (xhci.is_ready, xhci.max_ports, xhci.active_ports));
    serial::println("USB-HID: mouse/tablet support loaded");
    match controller {
        Some((true, ports, active)) => {
            serial::print("USB-HID: xHCI online (root ports=");
            serial::print_u64(u64::from(ports));
            serial::print(", active=");
            serial::print_u64(u64::from(active));
            serial::println("); usb.rs must call usb_hid::attach() for HID pointer interfaces");
        }
        Some((false, _, _)) => {
            serial::println("USB-HID: xHCI present but not ready; waiting for usb::init()");
        }
        None => {
            serial::println("USB-HID: xHCI busy; attach() is driven by usb.rs");
        }
    }
}

#[derive(Copy, Clone)]
struct HidDevice {
    slot_id: u8,
    dci: u8,
    max_packet: u16,
    boot: bool,
    descriptor: HidDescriptor,
    buttons: u8,
}

impl HidDevice {
    fn handle_report(&mut self, report: &[u8]) {
        if self.boot {
            self.handle_boot_mouse(report);
            return;
        }
        let (layout, data) = match self.descriptor.layout_for(report) {
            Some((layout, data)) => (*layout, data),
            None => return,
        };
        // A fixed HID report shorter than its descriptor layout is malformed;
        // ignoring it keeps missing bits from looking like released buttons.
        if usize::from(layout.report_bits) > data.len().saturating_mul(8) {
            return;
        }
        self.handle_layout(layout, data);
    }

    /// HID 1.11 boot mouse: buttons, dx, dy and an optional wheel byte.
    fn handle_boot_mouse(&mut self, report: &[u8]) {
        if report.len() < 3 {
            return;
        }
        let buttons = report[0] & 0x07;
        let dx = i32::from(report[1] as i8);
        let dy = i32::from(report[2] as i8);
        let wheel = if report.len() >= 4 {
            report[3] as i8
        } else {
            0
        };
        self.buttons = buttons;
        inject_relative(dx, dy, buttons, wheel);
    }

    fn handle_layout(&mut self, layout: ReportLayout, data: &[u8]) {
        let buttons = match layout.buttons {
            Some(field) => read_buttons(&field, data),
            None => self.buttons,
        };
        self.buttons = buttons;
        let wheel = match layout.wheel {
            Some(field) => relative_value(&field, data)
                .unwrap_or(0)
                .clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8,
            None => 0,
        };
        let (max_x, max_y) = screen_extent();
        if layout.kind == HidKind::Tablet {
            let x = layout
                .x
                .and_then(|field| absolute_axis(&field, data, max_x));
            let y = layout
                .y
                .and_then(|field| absolute_axis(&field, data, max_y));
            inject_absolute(x, y, buttons, wheel);
        } else {
            let dx = layout
                .x
                .and_then(|field| relative_value(&field, data))
                .unwrap_or(0);
            let dy = layout
                .y
                .and_then(|field| relative_value(&field, data))
                .unwrap_or(0);
            inject_relative(dx, dy, buttons, wheel);
        }
    }
}

struct HidRegistry {
    devices: [Option<HidDevice>; MAX_HID_DEVICES],
}

static HID_DEVICES: Spinlock<HidRegistry> = Spinlock::new(HidRegistry {
    devices: [None; MAX_HID_DEVICES],
});

fn screen_extent() -> (i32, i32) {
    if video::is_available() {
        let width = video::get_width() as i32;
        let height = video::get_height() as i32;
        (
            width.saturating_sub(1).max(0),
            height.saturating_sub(1).max(0),
        )
    } else {
        (1023, 767)
    }
}

fn pointer_detail(buttons: u8, wheel: i8) -> u32 {
    u32::from(buttons & 0x07) | (u32::from(wheel as u8) << 8)
}

/// Apply relative motion; HID Y grows downwards like the screen.
fn inject_relative(dx: i32, dy: i32, buttons: u8, wheel: i8) {
    let (max_x, max_y) = screen_extent();
    let buttons = buttons & 0x07;
    let mut state = mouse::MOUSE.lock();
    let old_buttons = state.buttons;
    state.buttons = buttons;
    state.x = state.x.saturating_add(dx).clamp(0, max_x);
    state.y = state.y.saturating_add(dy).clamp(0, max_y);
    let (x, y) = (state.x, state.y);
    drop(state);
    if dx != 0 || dy != 0 || wheel != 0 || buttons != old_buttons {
        crate::compositor::handle_mouse_event(x, y, pointer_detail(buttons, wheel));
    }
}

/// Apply absolute motion; `None` keeps the current axis position.
fn inject_absolute(x: Option<i32>, y: Option<i32>, buttons: u8, wheel: i8) {
    let (max_x, max_y) = screen_extent();
    let buttons = buttons & 0x07;
    let mut state = mouse::MOUSE.lock();
    let old = (state.x, state.y, state.buttons);
    if let Some(x) = x {
        state.x = x.clamp(0, max_x);
    }
    if let Some(y) = y {
        state.y = y.clamp(0, max_y);
    }
    state.buttons = buttons;
    let (x, y) = (state.x, state.y);
    let changed = old != (x, y, buttons) || wheel != 0;
    drop(state);
    if changed {
        crate::compositor::handle_mouse_event(x, y, pointer_detail(buttons, wheel));
    }
}

fn read_bits(data: &[u8], bit_offset: usize, bit_size: usize) -> Option<u32> {
    if bit_size == 0 || bit_size > 32 {
        return None;
    }
    let end = bit_offset.checked_add(bit_size)?;
    if end > data.len().checked_mul(8)? {
        return None;
    }
    let mut value = 0u32;
    for index in 0..bit_size {
        let bit = bit_offset + index;
        let byte = *data.get(bit / 8)?;
        if (byte >> (bit % 8)) & 1 != 0 {
            value |= 1u32 << index;
        }
    }
    Some(value)
}

fn sign_extend(raw: u32, bits: u8) -> i32 {
    if bits == 0 {
        return 0;
    }
    if bits >= 32 {
        return raw as i32;
    }
    let sign = 1u32 << (bits - 1);
    if raw & sign != 0 {
        (raw | (!0u32 << bits)) as i32
    } else {
        raw as i32
    }
}

fn field_raw(field: &HidField, data: &[u8]) -> Option<u32> {
    read_bits(
        data,
        usize::from(field.bit_offset),
        usize::from(field.bit_size),
    )
}

fn field_value(field: &HidField, data: &[u8]) -> Option<i32> {
    let raw = field_raw(field, data)?;
    Some(if field.logical_min < 0 {
        sign_extend(raw, field.bit_size)
    } else {
        raw as i32
    })
}

fn relative_value(field: &HidField, data: &[u8]) -> Option<i32> {
    let raw = field_raw(field, data)?;
    Some(sign_extend(raw, field.bit_size))
}

fn read_buttons(field: &HidField, data: &[u8]) -> u8 {
    let count = field.count.min(8);
    let mut buttons = 0u8;
    for index in 0..count {
        let offset = usize::from(field.bit_offset)
            .saturating_add(usize::from(field.bit_size).saturating_mul(usize::from(index)));
        if read_bits(data, offset, usize::from(field.bit_size)).is_some_and(|value| value != 0) {
            buttons |= 1u8 << index;
        }
    }
    buttons
}

fn scale_axis(value: i32, min: i32, max: i32, extent: i32) -> i32 {
    if max <= min || extent <= 0 {
        return 0;
    }
    let span = i64::from(max) - i64::from(min);
    let offset = (i64::from(value) - i64::from(min)).clamp(0, span);
    ((offset * i64::from(extent)) / span) as i32
}

fn absolute_axis(field: &HidField, data: &[u8], extent: i32) -> Option<i32> {
    let value = field_value(field, data)?;
    Some(scale_axis(
        value,
        field.logical_min,
        field.logical_max,
        extent,
    ))
}

fn item_signed(data: u32, size: usize) -> i32 {
    match size {
        0 => 0,
        1 => i32::from(data as u8 as i8),
        2 => i32::from(data as u16 as i16),
        _ => data as i32,
    }
}

/// Logical Maximum is signed per the HID spec, but many descriptors encode a
/// positive maximum such as 0xFF in one byte. Reinterpret it as unsigned when
/// the logical minimum is non-negative.
fn resolve_logical_max(min: i32, raw: u32, size: u8) -> i32 {
    let signed = item_signed(raw, usize::from(size));
    if min >= 0 && signed < 0 {
        match size {
            1 => i32::from(raw as u8),
            2 => i32::from(raw as u16),
            4 => raw as i32,
            _ => signed,
        }
    } else {
        signed
    }
}

#[derive(Copy, Clone)]
struct GlobalState {
    usage_page: u16,
    logical_min: i32,
    logical_max_raw: u32,
    logical_max_size: u8,
    report_size: u16,
    report_count: u16,
    report_id: u8,
}

impl GlobalState {
    const fn new() -> Self {
        Self {
            usage_page: 0,
            logical_min: 0,
            logical_max_raw: 0,
            logical_max_size: 0,
            report_size: 0,
            report_count: 0,
            report_id: 0,
        }
    }

    fn logical_max(&self) -> i32 {
        resolve_logical_max(
            self.logical_min,
            self.logical_max_raw,
            self.logical_max_size,
        )
    }
}

struct Parser {
    layouts: [ReportLayout; MAX_REPORT_LAYOUTS],
    layout_count: usize,
    globals: GlobalState,
    global_stack: [GlobalState; MAX_GLOBAL_STACK],
    global_depth: usize,
    usages: [u32; MAX_LOCAL_USAGES],
    usage_count: usize,
    usage_min: u32,
    usage_max: u32,
    has_usage_range: bool,
}

impl Parser {
    fn new() -> Self {
        Self {
            layouts: [ReportLayout::EMPTY; MAX_REPORT_LAYOUTS],
            layout_count: 0,
            globals: GlobalState::new(),
            global_stack: [GlobalState::new(); MAX_GLOBAL_STACK],
            global_depth: 0,
            usages: [0; MAX_LOCAL_USAGES],
            usage_count: 0,
            usage_min: 0,
            usage_max: 0,
            has_usage_range: false,
        }
    }

    fn ensure_layout(&mut self, report_id: u8) -> Option<usize> {
        if let Some(index) = self.layouts[..self.layout_count]
            .iter()
            .position(|layout| layout.report_id == report_id)
        {
            return Some(index);
        }
        if self.layout_count >= MAX_REPORT_LAYOUTS {
            return None;
        }
        let index = self.layout_count;
        self.layouts[index] = ReportLayout {
            report_id,
            ..ReportLayout::EMPTY
        };
        self.layout_count += 1;
        Some(index)
    }

    fn push_usage(&mut self, usage: u32) {
        if self.usage_count < MAX_LOCAL_USAGES {
            self.usages[self.usage_count] = usage;
            self.usage_count += 1;
        }
    }

    fn usage_at(&self, index: usize) -> u32 {
        if self.has_usage_range {
            let min = self.usage_min;
            let max = self.usage_max.max(min);
            return min.saturating_add(index as u32).min(max);
        }
        if let Some(&usage) = self.usages.get(index) {
            return usage;
        }
        if self.usage_count > 0 {
            return self.usages[self.usage_count - 1];
        }
        0
    }

    fn clear_locals(&mut self) {
        self.usage_count = 0;
        self.usage_min = 0;
        self.usage_max = 0;
        self.has_usage_range = false;
    }

    fn global_item(&mut self, tag: u8, data: u32, size: usize) {
        match tag {
            ITEM_GLOBAL_USAGE_PAGE => self.globals.usage_page = data as u16,
            ITEM_GLOBAL_LOGICAL_MIN => self.globals.logical_min = item_signed(data, size),
            ITEM_GLOBAL_LOGICAL_MAX => {
                self.globals.logical_max_raw = data;
                self.globals.logical_max_size = size as u8;
            }
            ITEM_GLOBAL_REPORT_SIZE => self.globals.report_size = data as u16,
            ITEM_GLOBAL_REPORT_ID => self.globals.report_id = data as u8,
            ITEM_GLOBAL_REPORT_COUNT => self.globals.report_count = data as u16,
            ITEM_GLOBAL_PUSH => {
                if self.global_depth < MAX_GLOBAL_STACK {
                    self.global_stack[self.global_depth] = self.globals;
                    self.global_depth += 1;
                }
            }
            ITEM_GLOBAL_POP => {
                if self.global_depth > 0 {
                    self.global_depth -= 1;
                    self.globals = self.global_stack[self.global_depth];
                }
            }
            _ => {}
        }
    }

    fn local_item(&mut self, tag: u8, data: u32, size: usize) {
        let page = u32::from(self.globals.usage_page);
        let usage = if size == 4 {
            data
        } else {
            (page << 16) | (data & 0xFFFF)
        };
        match tag {
            ITEM_LOCAL_USAGE => self.push_usage(usage),
            ITEM_LOCAL_USAGE_MIN => {
                self.usage_min = usage;
                self.has_usage_range = true;
            }
            ITEM_LOCAL_USAGE_MAX => {
                self.usage_max = usage;
                self.has_usage_range = true;
            }
            _ => {}
        }
    }

    fn main_item(&mut self, tag: u8, data: u32) {
        match tag {
            ITEM_MAIN_INPUT => self.input_item(data),
            ITEM_MAIN_OUTPUT
            | ITEM_MAIN_COLLECTION
            | ITEM_MAIN_FEATURE
            | ITEM_MAIN_END_COLLECTION => {}
            _ => {}
        }
        self.clear_locals();
    }

    fn input_item(&mut self, data: u32) {
        let size = usize::from(self.globals.report_size.min(32));
        let count = usize::from(self.globals.report_count.min(MAX_REPORT_BITS as u16));
        if size == 0 || count == 0 {
            return;
        }
        let Some(index) = self.ensure_layout(self.globals.report_id) else {
            return;
        };
        let constant = (data & 0x01) != 0;
        let variable = (data & 0x02) != 0;
        let relative = (data & 0x04) != 0;
        let logical_min = self.globals.logical_min;
        let logical_max = self.globals.logical_max();
        let mut bit = u32::from(self.layouts[index].report_bits);
        for field_index in 0..count {
            let usage = self.usage_at(field_index);
            if !constant && variable && bit < MAX_REPORT_BITS {
                self.record_field(index, usage, bit, size, relative, logical_min, logical_max);
            }
            bit = bit.saturating_add(size as u32);
        }
        self.layouts[index].report_bits = bit.min(u32::from(u16::MAX)) as u16;
    }

    fn record_field(
        &mut self,
        index: usize,
        usage: u32,
        bit: u32,
        size: usize,
        relative: bool,
        logical_min: i32,
        logical_max: i32,
    ) {
        let page = (usage >> 16) as u16;
        let usage_id = (usage & 0xFFFF) as u16;
        if usage_id == 0 {
            return;
        }
        let field = HidField {
            bit_offset: bit as u16,
            bit_size: size as u8,
            count: 1,
            logical_min,
            logical_max,
        };
        let button_count = self.globals.report_count.min(8) as u8;
        let layout = &mut self.layouts[index];
        match (page, usage_id) {
            (USAGE_PAGE_GENERIC_DESKTOP, USAGE_X) => {
                set_axis(&mut layout.x, &mut layout.kind, field, relative)
            }
            (USAGE_PAGE_GENERIC_DESKTOP, USAGE_Y) => {
                set_axis(&mut layout.y, &mut layout.kind, field, relative)
            }
            (USAGE_PAGE_GENERIC_DESKTOP, USAGE_WHEEL) => {
                if layout.wheel.is_none() {
                    layout.wheel = Some(field);
                }
            }
            (USAGE_PAGE_BUTTON, _) => {
                if layout.buttons.is_none() {
                    layout.buttons = Some(HidField {
                        count: button_count,
                        ..field
                    });
                }
            }
            _ => {}
        }
    }
}

fn set_axis(slot: &mut Option<HidField>, kind: &mut HidKind, field: HidField, relative: bool) {
    if slot.is_some() {
        return;
    }
    *slot = Some(field);
    if relative {
        if *kind == HidKind::Unknown {
            *kind = HidKind::Mouse;
        }
    } else {
        *kind = HidKind::Tablet;
    }
}
