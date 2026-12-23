//! PL011 UART console (QEMU `virt` places it at 0x0900_0000).

use core::ptr::{read_volatile, write_volatile};

const UART0_DEFAULT: usize = 0x0900_0000;
const DR: usize = 0x00;
const FR: usize = 0x18;
const IBRD: usize = 0x24;
const FBRD: usize = 0x28;
const LCR_H: usize = 0x2c;
const CR: usize = 0x30;
const IMSC: usize = 0x38;

const FR_RXFE: u32 = 1 << 4;
const FR_TXFF: u32 = 1 << 5;

fn uart_base() -> usize {
    crate::arch::aarch64::dtb::uart_base().unwrap_or(UART0_DEFAULT)
}

fn reg(offset: usize) -> *mut u32 {
    (uart_base() + offset) as *mut u32
}

pub fn init() {
    unsafe {
        write_volatile(reg(CR), 0);
        // 24 MHz UART clock / (16 * 115200) -> divisor 13.02
        write_volatile(reg(IBRD), 13);
        write_volatile(reg(FBRD), 1);
        write_volatile(reg(LCR_H), 0x70); // 8N1, FIFOs enabled
        write_volatile(reg(IMSC), 0);
        write_volatile(reg(CR), 0x301); // UARTEN | TXE | RXE
    }
}

pub fn put_byte(byte: u8) {
    unsafe {
        while read_volatile(reg(FR)) & FR_TXFF != 0 {
            core::hint::spin_loop();
        }
        write_volatile(reg(DR), byte as u32);
    }
}

pub fn has_char() -> bool {
    unsafe { read_volatile(reg(FR)) & FR_RXFE == 0 }
}

pub fn get_byte() -> u8 {
    while !has_char() {
        core::hint::spin_loop();
    }
    unsafe { read_volatile(reg(DR)) as u8 }
}
