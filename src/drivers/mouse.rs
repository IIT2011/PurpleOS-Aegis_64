use crate::arch::x86_64::io::{inb, outb};
use crate::drivers::video;
use crate::sync::Spinlock;

const MOUSE_DATA: u16 = 0x60;
const MOUSE_CMD: u16 = 0x64;

/// Default UART for a serial mouse: COM2 (0x2F8). COM1 (0x3F8) belongs to the
/// kernel console in `drivers::serial`, so its receive stream must not be
/// stolen by the mouse decoder.
pub const SERIAL_MOUSE_PORT: u16 = 0x2F8;
const SERIAL_POLL_LIMIT: usize = 128;

pub struct MouseState {
    pub x: i32,
    pub y: i32,
    pub buttons: u8,
    pub has_wheel: bool,
    pub cycle: u8,
    pub packet: [u8; 4],
}

pub static MOUSE: Spinlock<MouseState> = Spinlock::new(MouseState {
    x: 0,
    y: 0,
    buttons: 0,
    has_wheel: false,
    cycle: 0,
    packet: [0; 4],
});

#[derive(Copy, Clone, PartialEq, Eq)]
enum SerialProtocol {
    Microsoft,
    MouseSystems,
}

/// Decoder state for a serial mouse. Kept separate from [`MOUSE`] so UART
/// polling never nests spinlocks with the PS/2 packet decoder.
struct SerialMouse {
    port: u16,
    active: bool,
    protocol: SerialProtocol,
    count: u8,
    packet: [u8; 5],
}

static SERIAL_MOUSE: Spinlock<SerialMouse> = Spinlock::new(SerialMouse {
    port: SERIAL_MOUSE_PORT,
    active: false,
    protocol: SerialProtocol::Microsoft,
    count: 0,
    packet: [0; 5],
});

impl SerialMouse {
    fn reset(&mut self) {
        self.count = 0;
    }

    fn feed(&mut self, byte: u8) -> Option<(i32, i32, u8)> {
        if self.count == 0 {
            if byte & 0x40 != 0 && byte & 0x80 == 0 {
                self.protocol = SerialProtocol::Microsoft;
            } else if byte & 0xF8 == 0x80 {
                self.protocol = SerialProtocol::MouseSystems;
            } else {
                return None;
            }
            self.packet[0] = byte;
            self.count = 1;
            return None;
        }

        if self.protocol == SerialProtocol::Microsoft && byte & 0x40 != 0 {
            // With 7N1 framing data bytes keep D6 clear, so a set D6 means a
            // fresh first byte: restart instead of decoding a bogus packet.
            self.packet[0] = byte;
            self.count = 1;
            return None;
        }

        let index = self.count as usize;
        if index >= self.packet.len() {
            self.count = 0;
            return None;
        }
        self.packet[index] = byte;
        self.count += 1;

        match self.protocol {
            SerialProtocol::Microsoft if self.count == 3 => {
                self.count = 0;
                decode_microsoft(&self.packet)
            }
            SerialProtocol::MouseSystems if self.count == 5 => {
                self.count = 0;
                decode_mouse_systems(&self.packet)
            }
            _ => None,
        }
    }
}

fn decode_microsoft(packet: &[u8; 5]) -> Option<(i32, i32, u8)> {
    let first = packet[0];
    if first & 0x40 == 0 {
        return None;
    }
    // Bits 5/4 are left/right; map them onto the PS/2 bit0/bit1 convention.
    let buttons = ((first >> 5) & 0x01) | (((first >> 4) & 0x01) << 1);
    let dx = (((first & 0x03) << 6) | (packet[1] & 0x3F)) as i8 as i32;
    // Microsoft reports Y positive downwards; the shared path expects up.
    let dy = -((((first & 0x0C) << 4) | (packet[2] & 0x3F)) as i8 as i32);
    Some((dx, dy, buttons))
}

fn decode_mouse_systems(packet: &[u8; 5]) -> Option<(i32, i32, u8)> {
    let first = packet[0];
    if first & 0xF8 != 0x80 {
        return None;
    }
    let mut buttons = 0u8;
    if first & 0x04 == 0 {
        buttons |= 0x01; // left
    }
    if first & 0x02 == 0 {
        buttons |= 0x04; // middle
    }
    if first & 0x01 == 0 {
        buttons |= 0x02; // right
    }
    // Mouse Systems reports Y positive upwards, matching the PS/2 path.
    Some((packet[1] as i8 as i32, packet[2] as i8 as i32, buttons))
}

/// Synchronize the PS/2 position with the software pointer when the display starts.
pub fn set_position(x: i32, y: i32) {
    let mut state = MOUSE.lock();
    state.x = x;
    state.y = y;
}

/// Inject an absolute pointer update (e.g. from VMware `vmmouse` backdoor).
pub fn inject_absolute(x: i32, y: i32, buttons: u8) {
    let mut state = MOUSE.lock();
    state.x = x;
    state.y = y;
    state.buttons = buttons;
}

unsafe fn wait_status(mask: u8, expected: u8) -> bool {
    (0..100_000).any(|_| inb(MOUSE_CMD) & mask == expected)
}

unsafe fn write(port: u16, value: u8) -> bool {
    if !wait_status(2, 0) {
        return false;
    }
    outb(port, value);
    true
}

unsafe fn mouse_command(command: u8) -> bool {
    for _ in 0..3 {
        if !write(MOUSE_CMD, 0xD4) || !write(MOUSE_DATA, command) {
            return false;
        }
        for _ in 0..64 {
            if !wait_status(1, 1) {
                return false;
            }
            let status = inb(MOUSE_CMD);
            let byte = inb(MOUSE_DATA);
            if status & 0x20 == 0 {
                crate::drivers::keyboard::process_scancode(byte);
                continue;
            }
            match byte {
                0xFA => return true,
                0xFE => break,
                _ => continue,
            }
        }
    }
    false
}

unsafe fn mouse_read_byte() -> Option<u8> {
    for _ in 0..64 {
        if !wait_status(1, 1) {
            return None;
        }
        let status = inb(MOUSE_CMD);
        let byte = inb(MOUSE_DATA);
        if status & 0x20 == 0 {
            crate::drivers::keyboard::process_scancode(byte);
            continue;
        }
        return Some(byte);
    }
    None
}

unsafe fn enable_scroll_wheel() -> bool {
    for &(cmd, arg) in &[(0xF3, 200u8), (0xF3, 100), (0xF3, 80)] {
        if !mouse_command(cmd) || !mouse_command(arg) {
            return false;
        }
    }
    if !mouse_command(0xF2) {
        return false;
    }
    matches!(mouse_read_byte(), Some(3 | 4))
}

unsafe fn configure() -> bool {
    // Pause the keyboard port while reading the controller configuration byte.
    if !write(MOUSE_CMD, 0xAD) {
        return false;
    }
    crate::drivers::keyboard::poll_hardware();
    let configured = if write(MOUSE_CMD, 0x20) && wait_status(1, 1) {
        let config = inb(MOUSE_DATA);
        write(MOUSE_CMD, 0x60)
            && write(MOUSE_DATA, (config | 0x02) & !0x20)
            && write(MOUSE_CMD, 0xA8)
    } else {
        false
    };
    let keyboard_enabled = write(MOUSE_CMD, 0xAE);
    if !(configured && keyboard_enabled && mouse_command(0xF6)) {
        return false;
    }
    let wheel = enable_scroll_wheel();
    if wheel {
        MOUSE.lock().has_wheel = true;
    }
    mouse_command(0xF4)
}

pub fn init() {
    unsafe {
        if !configure() {
            crate::drivers::serial::println("Mouse: PS/2 initialization failed");
            return;
        }
        crate::arch::x86_64::idt::register_handler(44, on_interrupt);
        crate::arch::x86_64::pic::clear_mask(2); // Slave PIC cascade line
        crate::arch::x86_64::pic::clear_mask(12); // Unmask IRQ 12
    }

    crate::drivers::serial::println("Mouse: PS/2 Mouse Initialized");
}

/// Initialise a 16550-compatible UART for a Microsoft/Mouse Systems serial
/// mouse and register it with PurpleDetect. Returns `true` when the UART was
/// configured.
///
/// COM1 (0x3F8) is owned by the kernel console in `drivers::serial`, so callers
/// should pass [`SERIAL_MOUSE_PORT`] (COM2, 0x2F8) unless the console lives
/// elsewhere. The mouse is polled with [`poll_serial`]; no IRQ is claimed.
pub fn init_serial(port: u16) -> bool {
    if port == 0 {
        return false;
    }

    unsafe {
        outb(port + 1, 0x00); // Disable UART interrupts
        outb(port + 3, 0x80); // Enable DLAB
        outb(port + 0, 0x60); // Divisor 96 -> 1200 baud (1.8432 MHz / 16)
        outb(port + 1, 0x00);
        outb(port + 3, 0x02); // 7 data bits, no parity, 1 stop bit
        outb(port + 2, 0xC7); // Enable/clear FIFOs, 14-byte threshold
        outb(port + 4, 0x03); // DTR + RTS (mouse power), no loopback

        // Drain stale receive data (bounded).
        for _ in 0..64 {
            if inb(port + 5) & 0x01 == 0 {
                break;
            }
            let _ = inb(port);
        }

        // An absent UART usually reads back all ones from the line status.
        if inb(port + 5) == 0xFF {
            crate::drivers::serial::println("Mouse: serial UART not present");
            return false;
        }
    }

    {
        let mut serial = SERIAL_MOUSE.lock();
        serial.port = port;
        serial.active = true;
        serial.reset();
    }

    let irq = match port {
        0x3F8 | 0x3E8 => 4,
        0x2F8 | 0x2E8 => 3,
        _ => 0,
    };
    let _ = crate::drivers::purple_detect::register(
        crate::drivers::purple_detect::DeviceCategory::Input,
        "SERMOU",
        "Microsoft",
        "Serial Mouse (MS/MSC)",
        "RS232",
        u64::from(port),
        irq,
        crate::drivers::purple_detect::DeviceState::Active,
    );

    crate::drivers::serial::print("Mouse: serial mouse initialized on UART 0x");
    crate::drivers::serial::print_hex(u64::from(port));
    crate::drivers::serial::println(" (1200 baud, 7N1)");
    true
}

/// Poll the configured serial port once for mouse packets. Work is bounded and
/// this is a no-op until [`init_serial`] succeeds.
pub fn poll_serial() {
    let port = {
        let serial = SERIAL_MOUSE.lock();
        if !serial.active {
            return;
        }
        serial.port
    };

    for _ in 0..SERIAL_POLL_LIMIT {
        let status = unsafe { inb(port + 5) };
        if status & 0x01 == 0 {
            break;
        }
        let byte = unsafe { inb(port) };

        let event = {
            let mut serial = SERIAL_MOUSE.lock();
            if status & 0x1E != 0 {
                // Overrun/parity/framing/break: drop the byte and resync.
                serial.reset();
                None
            } else {
                serial.feed(byte)
            }
        };

        if let Some((dx, dy, buttons)) = event {
            emit_serial_motion(dx, dy, buttons);
        }
    }
}

fn emit_serial_motion(dx: i32, dy: i32, buttons: u8) {
    let (x, y, detail) = {
        let mut m = MOUSE.lock();
        apply_motion(&mut m, dx, dy, buttons, 0)
    };
    crate::compositor::handle_mouse_event(x, y, detail);
}

pub fn reset_packet() {
    MOUSE.lock().cycle = 0;
}

fn on_interrupt(_frame: &mut crate::arch::x86_64::idt::InterruptFrame) {
    crate::drivers::keyboard::poll_hardware();
}

pub fn handle_byte(b: u8) {
    let mut m = MOUSE.lock();
    match m.cycle {
        0 => {
            if (b & 0x08) != 0 {
                // Check sync bit
                m.packet[0] = b;
                m.cycle = 1;
            }
        }
        1 => {
            m.packet[1] = b;
            m.cycle = 2;
        }
        2 => {
            m.packet[2] = b;
            if m.has_wheel {
                m.cycle = 3;
                return;
            }
            m.cycle = 0;
            drop(m);
            emit_mouse_packet(0);
        }
        3 => {
            m.packet[3] = b;
            m.cycle = 0;
            let raw_z = b & 0x0F;
            let wheel = ((raw_z << 4) as i8) >> 4;
            drop(m);
            emit_mouse_packet(wheel);
        }
        _ => m.cycle = 0,
    }
}

fn apply_motion(m: &mut MouseState, dx: i32, dy: i32, buttons: u8, wheel: i8) -> (i32, i32, u32) {
    m.buttons = buttons;
    let (max_x, max_y) = if video::is_available() {
        (
            (video::get_width() as i32).saturating_sub(1),
            (video::get_height() as i32).saturating_sub(1),
        )
    } else {
        (1023, 767)
    };
    m.x = (m.x + dx).clamp(0, max_x);
    m.y = (m.y - dy).clamp(0, max_y);

    let detail = u32::from(buttons) | (u32::from(wheel as u8) << 8);
    (m.x, m.y, detail)
}

fn emit_mouse_packet(wheel: i8) {
    let (x, y, detail) = {
        let mut m = MOUSE.lock();
        let flags = m.packet[0];
        let mut dx = m.packet[1] as i32;
        let mut dy = m.packet[2] as i32;

        if (flags & 0x10) != 0 {
            dx |= !0xFF;
        }
        if (flags & 0x20) != 0 {
            dy |= !0xFF;
        }
        if flags & 0x40 != 0 {
            dx = 0;
        }
        if flags & 0x80 != 0 {
            dy = 0;
        }

        apply_motion(&mut m, dx, dy, flags & 0x07, wheel)
    };

    crate::compositor::handle_mouse_event(x, y, detail);
}
