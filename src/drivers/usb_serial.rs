//! USB CDC-ACM serial driver.
//!
//! Implements the USB Communications Device Class, Abstract Control Model
//! (CDC-ACM, USB-IF class 0x02/subclass 0x02) on top of the xHCI host stack in
//! [`crate::drivers::usb`].  The driver owns the class protocol: descriptor
//! discovery (communication interface, data interface, notification endpoint,
//! bulk IN/OUT endpoints), line-coding negotiation and the bulk data path.
//!
//! Vendor-specific USB serial chips (FTDI FT232, Prolific PL2303, ...) expose
//! class 0xFF interfaces and are deliberately not driven here: they need
//! vendor request sets and chip-specific baud-rate encodings.  A configuration
//! that only contains such an interface is rejected with a diagnostic.
//!
//! # Wiring
//!
//! `usb.rs` currently enumerates and claims HID boot keyboards and USB mass
//! storage inside `XhciController::probe_port`.  A CDC interface therefore has
//! to be handed to this driver: `usb.rs` should call [`register_host`] with an
//! implementation of [`CdcAcmHost`] backed by the slot's EP0 and bulk rings,
//! then call [`init`].  Nothing else in this module touches controller
//! internals, which keeps the xHCI stack as the single owner of slots, rings
//! and the device context array.
//!
//! The driver is polled (no MSI/INTx handler): every transfer performed by the
//! host implementation must have its own bounded timeout, and [`read`] /
//! [`write`] bound the number of transfers they issue.

use crate::drivers::purple_detect::{self, DeviceCategory, DeviceState};
use crate::drivers::{serial, usb};
use crate::sync::Spinlock;

pub type CdcResult<T> = Result<T, &'static str>;

// ---- USB class and descriptor codes ----

/// Communications interface class (`bInterfaceClass`).
pub const USB_CLASS_COMM: u8 = 0x02;
/// CDC data interface class.
pub const USB_CLASS_CDC_DATA: u8 = 0x0A;
/// Vendor-specific interface class used by FTDI/PL2303 style bridges.
pub const USB_CLASS_VENDOR_SPEC: u8 = 0xFF;

/// Abstract Control Model subclass.
pub const USB_CDC_SUBCLASS_ACM: u8 = 0x02;
/// AT-commands protocol (the usual CDC-ACM protocol value).
pub const USB_CDC_PROTOCOL_AT: u8 = 0x01;

const USB_DT_CONFIG: u8 = 0x02;
const USB_DT_INTERFACE: u8 = 0x04;
const USB_DT_ENDPOINT: u8 = 0x05;
const USB_DT_CS_INTERFACE: u8 = 0x24;

// CDC functional descriptor subtypes (CDC 1.2, table 12).
const CDC_FUNC_HEADER: u8 = 0x00;
const CDC_FUNC_CALL_MANAGEMENT: u8 = 0x01;
const CDC_FUNC_ACM: u8 = 0x02;
const CDC_FUNC_UNION: u8 = 0x06;

// Endpoint attributes.
const EP_ATTR_BULK: u8 = 0x02;
const EP_ATTR_INTERRUPT: u8 = 0x03;

const EP_DIR_IN: u8 = 0x80;

// ---- CDC class requests ----

/// Host-to-device class request type for the communication interface.
pub const CDC_REQUEST_TYPE_OUT: u8 = 0x21;
/// Device-to-host class request type for the communication interface.
pub const CDC_REQUEST_TYPE_IN: u8 = 0xA1;

pub const CDC_SET_LINE_CODING: u8 = 0x20;
pub const CDC_GET_LINE_CODING: u8 = 0x21;
pub const CDC_SET_CONTROL_LINE_STATE: u8 = 0x22;
pub const CDC_SEND_BREAK: u8 = 0x23;

pub const CDC_CONTROL_LINE_STATE_DTR: u16 = 0x0001;
pub const CDC_CONTROL_LINE_STATE_RTS: u16 = 0x0002;

/// `struct usb_cdc_line_coding` is 7 bytes on the wire.
pub const LINE_CODING_BYTES: usize = 7;

/// Build an 8-byte USB setup packet (USB 2.0, section 9.3).
pub fn setup_packet(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> [u8; 8] {
    let mut packet = [0u8; 8];
    packet[0] = request_type;
    packet[1] = request;
    packet[2..4].copy_from_slice(&value.to_le_bytes());
    packet[4..6].copy_from_slice(&index.to_le_bytes());
    packet[6..8].copy_from_slice(&length.to_le_bytes());
    packet
}

// ---- Line coding ----

/// CDC line coding (`dwDTERate`, `bCharFormat`, `bParityType`, `bDataBits`).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct LineCoding {
    pub baud_rate: u32,
    /// 0 = 1 stop bit, 1 = 1.5 stop bits, 2 = 2 stop bits.
    pub stop_bits: u8,
    /// 0 = none, 1 = odd, 2 = even, 3 = mark, 4 = space.
    pub parity: u8,
    /// 5..=8 data bits.
    pub data_bits: u8,
}

impl LineCoding {
    /// 115200 baud, 8 data bits, no parity, 1 stop bit - the conventional
    /// serial-console setting.
    pub const fn eight_n_one(baud_rate: u32) -> Self {
        Self {
            baud_rate,
            stop_bits: 0,
            parity: 0,
            data_bits: 8,
        }
    }

    pub fn new(baud_rate: u32, stop_bits: u8, parity: u8, data_bits: u8) -> Option<Self> {
        if stop_bits > 2 || parity > 4 || !(5..=8).contains(&data_bits) {
            return None;
        }
        Some(Self {
            baud_rate,
            stop_bits,
            parity,
            data_bits,
        })
    }

    pub fn to_bytes(self) -> [u8; LINE_CODING_BYTES] {
        let baud = self.baud_rate.to_le_bytes();
        let stop_bits = self.stop_bits.min(2);
        let parity = self.parity.min(4);
        let data_bits = self.data_bits.clamp(5, 8);
        [
            baud[0], baud[1], baud[2], baud[3], stop_bits, parity, data_bits,
        ]
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let baud = u32::from_le_bytes([
            *bytes.first()?,
            *bytes.get(1)?,
            *bytes.get(2)?,
            *bytes.get(3)?,
        ]);
        Self::new(baud, *bytes.get(4)?, *bytes.get(5)?, *bytes.get(6)?)
    }
}

// ---- Descriptor parsing ----

/// A USB endpoint descriptor.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct Endpoint {
    pub address: u8,
    pub max_packet: u16,
    pub interval: u8,
}

impl Endpoint {
    pub fn is_in(self) -> bool {
        (self.address & EP_DIR_IN) != 0
    }

    pub fn number(self) -> u8 {
        self.address & 0x0F
    }
}

/// The CDC-ACM interfaces and endpoints found in a configuration descriptor.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct CdcAcmInfo {
    pub config_value: u8,
    pub communication_interface: u8,
    pub data_interface: u8,
    pub acm_capabilities: u8,
    /// Interrupt IN endpoint carrying `SERIAL_STATE` notifications.
    pub notification: Option<Endpoint>,
    pub bulk_in: Endpoint,
    pub bulk_out: Endpoint,
}

impl CdcAcmInfo {
    /// Reject endpoint descriptions that cannot be driven.
    pub fn validate(&self) -> CdcResult<()> {
        if !self.bulk_in.is_in() || self.bulk_in.number() == 0 {
            return Err("CDC bulk IN endpoint address is invalid");
        }
        if self.bulk_out.is_in() || self.bulk_out.number() == 0 {
            return Err("CDC bulk OUT endpoint address is invalid");
        }
        if self.bulk_in.max_packet == 0 || self.bulk_out.max_packet == 0 {
            return Err("CDC endpoint has a zero max packet size");
        }
        if let Some(notification) = self.notification {
            if !notification.is_in() || notification.number() == 0 {
                return Err("CDC notification endpoint address is invalid");
            }
        }
        Ok(())
    }
}

#[derive(Copy, Clone)]
struct InterfaceInfo {
    number: u8,
    class: u8,
}

fn read_le16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(slice.try_into().ok()?))
}

fn endpoint_from(descriptor: &[u8]) -> Option<Endpoint> {
    Some(Endpoint {
        address: *descriptor.get(2)?,
        max_packet: read_le16(descriptor, 4)? & 0x07FF,
        interval: *descriptor.get(6)?,
    })
}

/// `bmAttributes` transfer type bits of an endpoint descriptor.
fn endpoint_attribute_bits(descriptor: &[u8]) -> u8 {
    match descriptor.get(3) {
        Some(attributes) => attributes & 0x03,
        None => 0,
    }
}

/// Parse a configuration descriptor and locate a CDC-ACM interface pair.
///
/// Returns an error for vendor-specific-only serial bridges and for
/// descriptors with inconsistent lengths.
pub fn parse_configuration(config: &[u8]) -> CdcResult<CdcAcmInfo> {
    if config.get(1).copied() != Some(USB_DT_CONFIG) {
        return Err("not a USB configuration descriptor");
    }
    let declared = usize::from(read_le16(config, 2).ok_or("truncated configuration descriptor")?);
    if declared < 9 || declared > config.len() {
        return Err("invalid configuration descriptor length");
    }
    let total = declared;
    let header_len = usize::from(*config.first().ok_or("empty configuration descriptor")?);
    if header_len < 9 || header_len > total {
        return Err("invalid configuration descriptor header length");
    }
    let config_value = *config.get(5).ok_or("missing configuration value")?;

    let mut offset = header_len;
    let mut current: Option<InterfaceInfo> = None;
    let mut communication_interface: Option<u8> = None;
    let mut data_interface: Option<u8> = None;
    let mut union_subordinate: Option<u8> = None;
    let mut call_management_data: Option<u8> = None;
    let mut acm_capabilities = 0u8;
    let mut notification: Option<Endpoint> = None;
    let mut bulk_in: Option<Endpoint> = None;
    let mut bulk_out: Option<Endpoint> = None;
    let mut saw_vendor_specific = false;

    while total.saturating_sub(offset) >= 2 {
        let length = usize::from(*config.get(offset).ok_or("truncated descriptor")?);
        if length < 2 {
            return Err("malformed descriptor length");
        }
        let end = offset
            .checked_add(length)
            .ok_or("descriptor length overflow")?;
        if end > total {
            return Err("descriptor exceeds configuration length");
        }
        let descriptor_type = *config.get(offset + 1).ok_or("truncated descriptor type")?;
        let descriptor = config.get(offset..end).ok_or("truncated descriptor")?;

        match descriptor_type {
            USB_DT_INTERFACE if length >= 9 => {
                let number = *descriptor.get(2).ok_or("truncated interface descriptor")?;
                let class = *descriptor.get(5).ok_or("truncated interface descriptor")?;
                let subclass = *descriptor.get(6).ok_or("truncated interface descriptor")?;
                current = Some(InterfaceInfo { number, class });
                if class == USB_CLASS_COMM && subclass == USB_CDC_SUBCLASS_ACM {
                    if communication_interface.is_none() {
                        communication_interface = Some(number);
                    }
                } else if class == USB_CLASS_CDC_DATA {
                    if data_interface.is_none() {
                        data_interface = Some(number);
                    }
                } else if class == USB_CLASS_VENDOR_SPEC {
                    saw_vendor_specific = true;
                }
            }
            USB_DT_ENDPOINT if length >= 7 => {
                let Some(interface) = current else {
                    offset = end;
                    continue;
                };
                let Some(endpoint) = endpoint_from(descriptor) else {
                    offset = end;
                    continue;
                };
                match interface.class {
                    USB_CLASS_COMM
                        if endpoint.is_in()
                            && endpoint_attribute_bits(descriptor) == EP_ATTR_INTERRUPT =>
                    {
                        if notification.is_none() {
                            notification = Some(endpoint);
                        }
                    }
                    USB_CLASS_CDC_DATA if endpoint_attribute_bits(descriptor) == EP_ATTR_BULK => {
                        if data_interface == Some(interface.number) {
                            if endpoint.is_in() {
                                if bulk_in.is_none() {
                                    bulk_in = Some(endpoint);
                                }
                            } else if bulk_out.is_none() {
                                bulk_out = Some(endpoint);
                            }
                        }
                    }
                    _ => {}
                }
            }
            USB_DT_CS_INTERFACE if length >= 3 => {
                let subtype = *descriptor.get(2).ok_or("truncated functional descriptor")?;
                match subtype {
                    CDC_FUNC_HEADER => {}
                    CDC_FUNC_CALL_MANAGEMENT if length >= 5 => {
                        if let Some(interface) = current {
                            if interface.class == USB_CLASS_COMM {
                                call_management_data = descriptor.get(4).copied();
                            }
                        }
                    }
                    CDC_FUNC_ACM if length >= 4 => {
                        if let Some(interface) = current {
                            if interface.class == USB_CLASS_COMM {
                                if let Some(capabilities) = descriptor.get(3) {
                                    acm_capabilities = *capabilities;
                                }
                            }
                        }
                    }
                    CDC_FUNC_UNION if length >= 5 => {
                        if let Some(interface) = current {
                            if interface.class == USB_CLASS_COMM {
                                union_subordinate = descriptor.get(4).copied();
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        offset = end;
    }

    let communication_interface = match communication_interface {
        Some(number) => number,
        None if saw_vendor_specific => {
            return Err("vendor-specific USB serial chip (FTDI/PL2303) is not supported")
        }
        None => return Err("no CDC-ACM communication interface"),
    };
    let data_interface = data_interface
        .or(union_subordinate)
        .or(call_management_data)
        .ok_or("no CDC data interface")?;
    let bulk_in = bulk_in.ok_or("no CDC bulk IN endpoint")?;
    let bulk_out = bulk_out.ok_or("no CDC bulk OUT endpoint")?;

    let info = CdcAcmInfo {
        config_value,
        communication_interface,
        data_interface,
        acm_capabilities,
        notification,
        bulk_in,
        bulk_out,
    };
    info.validate()?;
    Ok(info)
}

// ---- Host transport handoff ----

/// Transfer operations a CDC-ACM host adapter provides.
///
/// The xHCI implementation lives in `usb.rs` because slots, rings and device
/// contexts are private to that stack.  `control_out` / `control_in` issue
/// class requests on EP0; `bulk_out` / `bulk_in` use the data interface's bulk
/// pair.  `bulk_in` returns `Ok(0)` when no data is pending (a NAK), and every
/// call must return within a bounded time.
pub trait CdcAcmHost: Send + Sync {
    fn control_out(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> CdcResult<()>;
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
    ) -> CdcResult<usize>;
    fn bulk_out(&mut self, data: &[u8]) -> CdcResult<usize>;
    fn bulk_in(&mut self, data: &mut [u8]) -> CdcResult<usize>;
}

// ---- Driver state ----

/// Largest single bulk transfer; a full-speed bulk endpoint is at most 64
/// bytes and a high-speed one 512 bytes.
const MAX_BULK_CHUNK: usize = 512;
/// Bounds on transfers issued by one read/write call.
const MAX_RX_TRANSFERS: usize = 16;
const MAX_TX_TRANSFERS: usize = 16;

struct UsbSerial {
    host: &'static mut dyn CdcAcmHost,
    info: CdcAcmInfo,
    slot_id: u8,
    ready: bool,
    line: LineCoding,
    control_line_state: u16,
    last_error: Option<&'static str>,
}

impl UsbSerial {
    fn new(host: &'static mut dyn CdcAcmHost, info: CdcAcmInfo, slot_id: u8) -> Self {
        Self {
            host,
            info,
            slot_id,
            ready: false,
            line: LineCoding::eight_n_one(115200),
            control_line_state: 0,
            last_error: None,
        }
    }

    /// Send the line coding and raise DTR/RTS, then read the coding back as a
    /// best-effort consistency check.
    fn configure(&mut self) -> CdcResult<()> {
        let coding = self.line.to_bytes();
        self.host
            .control_out(
                CDC_SET_LINE_CODING,
                0,
                u16::from(self.info.data_interface),
                &coding,
            )
            .map_err(|_| "SET_LINE_CODING failed")?;

        let line_state = CDC_CONTROL_LINE_STATE_DTR | CDC_CONTROL_LINE_STATE_RTS;
        match self.host.control_out(
            CDC_SET_CONTROL_LINE_STATE,
            line_state,
            u16::from(self.info.communication_interface),
            &[],
        ) {
            Ok(()) => self.control_line_state = line_state,
            // Some CDC-ACM firmwares do not implement the request; the data
            // path still works, so this is not fatal.
            Err(err) => self.last_error = Some(err),
        }

        let mut echoed = [0u8; LINE_CODING_BYTES];
        if let Ok(count) = self.host.control_in(
            CDC_GET_LINE_CODING,
            0,
            u16::from(self.info.data_interface),
            &mut echoed,
        ) {
            if count >= LINE_CODING_BYTES {
                if let Some(line) = LineCoding::from_bytes(&echoed) {
                    self.line = line;
                }
            }
        }

        self.ready = true;
        Ok(())
    }

    fn read(&mut self, out: &mut [u8]) -> usize {
        if !self.ready || out.is_empty() {
            return 0;
        }
        let mut chunk = [0u8; MAX_BULK_CHUNK];
        let mut copied = 0usize;
        let mut transfers = 0usize;
        while copied < out.len() && transfers < MAX_RX_TRANSFERS {
            transfers += 1;
            let limit = (out.len() - copied).min(chunk.len());
            let target = match chunk.get_mut(..limit) {
                Some(target) => target,
                None => break,
            };
            match self.host.bulk_in(target) {
                Ok(0) => break,
                Ok(received) => {
                    let received = received.min(limit);
                    if received == 0 {
                        break;
                    }
                    match out.get_mut(copied..copied + received) {
                        Some(destination) => {
                            // `target` holds exactly `received` valid bytes.
                            destination.copy_from_slice(&target[..received]);
                            copied += received;
                        }
                        None => break,
                    }
                }
                Err(err) => {
                    self.last_error = Some(err);
                    break;
                }
            }
        }
        copied
    }

    fn write(&mut self, data: &[u8]) -> usize {
        if !self.ready || data.is_empty() {
            return 0;
        }
        let mut sent = 0usize;
        let mut transfers = 0usize;
        while sent < data.len() && transfers < MAX_TX_TRANSFERS {
            transfers += 1;
            let end = sent.saturating_add(MAX_BULK_CHUNK).min(data.len());
            let chunk = match data.get(sent..end) {
                Some(chunk) if !chunk.is_empty() => chunk,
                _ => break,
            };
            match self.host.bulk_out(chunk) {
                Ok(0) => break,
                Ok(accepted) => {
                    let accepted = accepted.min(chunk.len());
                    if accepted == 0 {
                        break;
                    }
                    sent += accepted;
                }
                Err(err) => {
                    self.last_error = Some(err);
                    break;
                }
            }
        }
        sent
    }
}

static DEVICE: Spinlock<Option<UsbSerial>> = Spinlock::new(None);

fn xhci_ready() -> bool {
    // `try_lock` keeps init() safe even if a future caller still holds the
    // xHCI lock while enumerating a port.
    usb::XHCI
        .try_lock()
        .is_some_and(|controller| controller.is_ready)
}

// ---- Public API ----

/// Hand a discovered CDC-ACM interface to the driver.
///
/// Must be called without holding the xHCI lock; the host adapter will take it
/// for each transfer.
pub fn register_host(
    host: &'static mut dyn CdcAcmHost,
    info: CdcAcmInfo,
    slot_id: u8,
) -> CdcResult<()> {
    info.validate()?;
    let mut slot = DEVICE.lock();
    if slot.is_some() {
        return Err("USB CDC-ACM interface already registered");
    }
    *slot = Some(UsbSerial::new(host, info, slot_id));
    Ok(())
}

/// Bring up the registered CDC-ACM interface.
///
/// Without a registered host this only reports whether the xHCI controller is
/// online, because enumeration is owned by `usb.rs`.
pub fn init() {
    let mut configured: Option<(u8, u8, u8, bool)> = None;
    let mut failure: Option<&'static str> = None;
    {
        let mut slot = DEVICE.lock();
        if let Some(device) = slot.as_mut() {
            if !device.ready {
                match device.configure() {
                    Ok(()) => {
                        configured = Some((
                            device.slot_id,
                            device.info.communication_interface,
                            device.info.data_interface,
                            device.info.notification.is_some(),
                        ));
                    }
                    Err(err) => {
                        device.last_error = Some(err);
                        failure = Some(err);
                    }
                }
            }
        }
    }

    if let Some((slot_id, communication, data, has_notification)) = configured {
        let _ = purple_detect::register(
            DeviceCategory::Serial,
            "USB CDC-ACM",
            "USB-IF",
            "CDC-ACM serial adapter",
            "USB",
            u64::from(slot_id),
            0,
            DeviceState::Active,
        );
        serial::print("USB CDC-ACM: serial interface online (slot ");
        serial::print_u64(u64::from(slot_id));
        serial::print(", comm if ");
        serial::print_u64(u64::from(communication));
        serial::print(", data if ");
        serial::print_u64(u64::from(data));
        serial::println(if has_notification {
            ", notification endpoint)"
        } else {
            ")"
        });
    } else if let Some(err) = failure {
        serial::print("USB CDC-ACM: unavailable: ");
        serial::println(err);
    } else if DEVICE.lock().is_none() && xhci_ready() {
        serial::println("USB CDC-ACM: xHCI online; no CDC interface handed over by usb.rs");
    }
}

/// Whether a CDC-ACM interface is configured and usable.
pub fn is_available() -> bool {
    DEVICE.lock().as_ref().is_some_and(|device| device.ready)
}

/// Read pending serial data. Returns the number of bytes copied (0 when no
/// data is pending or no device is available).
pub fn read(buf: &mut [u8]) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let mut slot = DEVICE.lock();
    match slot.as_mut() {
        Some(device) => device.read(buf),
        None => 0,
    }
}

/// Write serial data. Returns the number of bytes accepted by the device.
pub fn write(data: &[u8]) -> usize {
    if data.is_empty() {
        return 0;
    }
    let mut slot = DEVICE.lock();
    match slot.as_mut() {
        Some(device) => device.write(data),
        None => 0,
    }
}

/// Descriptor of the registered interface, when one has been handed over.
pub fn info() -> Option<CdcAcmInfo> {
    DEVICE.lock().as_ref().map(|device| device.info)
}

/// Last transfer error reported by the driver or host adapter.
pub fn last_error() -> Option<&'static str> {
    DEVICE.lock().as_ref().and_then(|device| device.last_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    // QEMU-style CDC-ACM configuration: two interfaces, notification
    // interrupt IN endpoint and a bulk pair on the data interface.
    const CDC_CONFIG: [u8; 67] = [
        0x09, 0x02, 0x43, 0x00, 0x02, 0x01, 0x00, 0x80, 0x32, // configuration
        0x09, 0x04, 0x00, 0x00, 0x01, 0x02, 0x02, 0x01, 0x00, // comm interface
        0x05, 0x24, 0x00, 0x10, 0x01, // header
        0x05, 0x24, 0x01, 0x00, 0x01, // call management
        0x04, 0x24, 0x02, 0x02, // ACM capabilities
        0x05, 0x24, 0x06, 0x00, 0x01, // union: master 0, subordinate 1
        0x07, 0x05, 0x82, 0x03, 0x08, 0x00, 0x10, // notification IN
        0x09, 0x04, 0x01, 0x00, 0x02, 0x0A, 0x00, 0x00, 0x00, // data interface
        0x07, 0x05, 0x01, 0x02, 0x40, 0x00, 0x00, // bulk OUT
        0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00, // bulk IN
    ];

    #[test]
    fn parses_cdc_acm_configuration() {
        let result = parse_configuration(&CDC_CONFIG);
        assert!(result.is_ok());
        let Ok(info) = result else {
            return;
        };
        assert_eq!(info.config_value, 1);
        assert_eq!(info.communication_interface, 0);
        assert_eq!(info.data_interface, 1);
        assert_eq!(info.acm_capabilities, 2);
        assert_eq!(info.bulk_in.address, 0x81);
        assert_eq!(info.bulk_in.max_packet, 64);
        assert_eq!(info.bulk_out.address, 0x01);
        assert_eq!(info.notification.map(|ep| ep.address), Some(0x82));
        assert!(info.validate().is_ok());
    }

    #[test]
    fn rejects_truncated_configuration() {
        assert!(parse_configuration(&CDC_CONFIG[..40]).is_err());
        assert!(parse_configuration(&[]).is_err());
    }

    #[test]
    fn rejects_vendor_specific_serial_bridge() {
        const FTDI_CONFIG: [u8; 18] = [
            0x09, 0x02, 0x12, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32, 0x09, 0x04, 0x00, 0x00, 0x00,
            0xFF, 0xFF, 0xFF, 0x00,
        ];
        assert!(parse_configuration(&FTDI_CONFIG).is_err());
    }

    #[test]
    fn line_coding_round_trips() {
        let line = LineCoding::eight_n_one(115200);
        let bytes = line.to_bytes();
        assert_eq!(bytes, [0x00, 0xC2, 0x01, 0x00, 0x00, 0x00, 0x08]);
        assert_eq!(LineCoding::from_bytes(&bytes), Some(line));
        assert_eq!(LineCoding::from_bytes(&[0; 6]), None);
        assert_eq!(LineCoding::from_bytes(&[0, 0, 0, 0, 0, 0, 4]), None);
    }

    #[test]
    fn setup_packet_is_little_endian() {
        let packet = setup_packet(CDC_REQUEST_TYPE_OUT, CDC_SET_LINE_CODING, 0, 1, 7);
        assert_eq!(packet, [0x21, 0x20, 0x00, 0x00, 0x01, 0x00, 0x07, 0x00]);
    }
}
