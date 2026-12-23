#[cfg(target_arch = "x86_64")]
use crate::arch::x86_64::io::{inb, outb};
use crate::sync::Spinlock;
use core::fmt;

#[cfg(target_arch = "x86_64")]
const COM1: u16 = 0x3F8;

fn current_cpu() -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        current_cpu()
    }
    #[cfg(target_arch = "aarch64")]
    {
        0
    }
}

fn write_byte(byte: u8) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let mut timeout = 100_000u32;
        while (inb(COM1 + 5) & 0x20) == 0 && timeout > 0 {
            timeout -= 1;
            core::hint::spin_loop();
        }
        if timeout > 0 {
            outb(COM1, byte);
        }
    }
    #[cfg(target_arch = "aarch64")]
    crate::arch::aarch64::serial::put_byte(byte);
}

pub const CAPTURE_LIMIT: usize = 4096;
pub const KMSG_CAPACITY: usize = 8192;

struct Capture {
    cpu: Option<usize>,
    buffer: [u8; CAPTURE_LIMIT],
    length: usize,
    kmsg: [u8; KMSG_CAPACITY],
    kmsg_head: usize,
    kmsg_total: usize,
}

static SERIAL_LOCK: Spinlock<Capture> = Spinlock::new(Capture {
    cpu: None,
    buffer: [0; CAPTURE_LIMIT],
    length: 0,
    kmsg: [0; KMSG_CAPACITY],
    kmsg_head: 0,
    kmsg_total: 0,
});

pub(crate) fn capturing_here() -> bool {
    SERIAL_LOCK
        .lock()
        .cpu
        .is_some_and(|cpu| cpu == current_cpu())
}

pub(crate) fn capture(output: &mut [u8], action: impl FnOnce()) -> usize {
    {
        let mut serial = SERIAL_LOCK.lock();
        serial.cpu = Some(current_cpu());
        serial.length = 0;
    }
    action();
    let mut serial = SERIAL_LOCK.lock();
    serial.cpu = None;
    let length = serial.length.min(output.len());
    output[..length].copy_from_slice(&serial.buffer[..length]);
    length
}

impl Capture {
    fn write(&mut self, bytes: &[u8]) {
        if self
            .cpu
            .is_some_and(|cpu| cpu == current_cpu())
        {
            let length = bytes.len().min(self.buffer.len() - self.length);
            self.buffer[self.length..self.length + length].copy_from_slice(&bytes[..length]);
            self.length += length;
            return;
        }
        for &byte in bytes {
            if byte != b'\r' {
                self.kmsg[self.kmsg_head] = byte;
                self.kmsg_head = (self.kmsg_head + 1) % KMSG_CAPACITY;
                self.kmsg_total = self.kmsg_total.saturating_add(1);
            }
            write_byte(byte);
        }
    }

    fn text(&mut self, text: &str) {
        for part in text.split_inclusive('\n') {
            if let Some(line) = part.strip_suffix('\n') {
                self.write(line.as_bytes());
                self.write(b"\r\n");
            } else {
                self.write(part.as_bytes());
            }
        }
    }
}

pub fn kmsg_len() -> usize {
    SERIAL_LOCK.lock().kmsg_total.min(KMSG_CAPACITY)
}

pub fn read_kmsg(offset: usize, out: &mut [u8]) -> usize {
    let serial = SERIAL_LOCK.lock();
    let avail = serial.kmsg_total.min(KMSG_CAPACITY);
    if offset >= avail || out.is_empty() {
        return 0;
    }
    let start = if serial.kmsg_total <= KMSG_CAPACITY {
        0
    } else {
        serial.kmsg_head
    };
    let count = (avail - offset).min(out.len());
    for i in 0..count {
        out[i] = serial.kmsg[(start + offset + i) % KMSG_CAPACITY];
    }
    count
}

pub fn init() {
    let _guard = SERIAL_LOCK.lock();
    #[cfg(target_arch = "aarch64")]
    {
        crate::arch::aarch64::serial::init();
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        outb(COM1 + 1, 0x00); // Disable interrupts
        outb(COM1 + 3, 0x80); // Enable DLAB
        outb(COM1 + 0, 0x03); // Divisor 3 = 38400 baud
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8 bits, no parity, 1 stop bit
        outb(COM1 + 2, 0xC7); // Enable FIFO, 14-byte threshold
        outb(COM1 + 4, 0x0B); // IRQs enabled, RTS/DSR set
    }
}

pub fn has_char() -> bool {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        (inb(COM1 + 5) & 1) != 0
    }
    #[cfg(target_arch = "aarch64")]
    crate::arch::aarch64::serial::has_char()
}

pub fn getchar() -> u8 {
    #[cfg(target_arch = "x86_64")]
    {
        while !has_char() {
            core::hint::spin_loop();
        }
        unsafe { inb(COM1) }
    }
    #[cfg(target_arch = "aarch64")]
    crate::arch::aarch64::serial::get_byte()
}

pub fn putchar(c: u8) {
    SERIAL_LOCK.lock().write(&[c]);
}

pub fn print(s: &str) {
    SERIAL_LOCK.lock().text(s);
}

pub fn println(s: &str) {
    let mut serial = SERIAL_LOCK.lock();
    serial.text(s);
    serial.write(b"\r\n");
}

pub fn print_i64(n: i64) {
    if n < 0 {
        print("-");
        print_u64(n.unsigned_abs());
    } else {
        print_u64(n as u64);
    }
}

pub fn print_u64(n: u64) {
    print_number(n, 10, 1);
}

pub fn print_hex(n: u64) {
    print_number(n, 16, 1);
}

pub fn print_hex_u64(n: u64) {
    print_number(n, 16, 16);
}

fn print_number(mut value: u64, radix: u64, minimum: usize) {
    let mut bytes = [0; 20];
    let mut index = bytes.len();
    let digits = b"0123456789abcdef";
    while value != 0 || bytes.len() - index < minimum {
        index -= 1;
        bytes[index] = digits[(value % radix) as usize];
        value /= radix;
    }
    SERIAL_LOCK.lock().write(&bytes[index..]);
}

struct SerialWriter;

impl fmt::Write for SerialWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        print(s);
        Ok(())
    }
}

pub fn _print_fmt(args: fmt::Arguments) {
    use core::fmt::Write;
    let _ = SerialWriter.write_fmt(args);
}

#[macro_export]
macro_rules! kprint {
    ($($arg:tt)*) => {
        $crate::drivers::serial::_print_fmt(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! kprintln {
    () => {
        $crate::drivers::serial::print("\n")
    };
    ($($arg:tt)*) => {
        $crate::drivers::serial::_print_fmt(format_args!($($arg)*));
        $crate::drivers::serial::print("\n");
    };
}
