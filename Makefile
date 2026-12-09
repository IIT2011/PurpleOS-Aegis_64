# Pure Rust Aegis64 (Purple OS) Makefile

TARGET ?= x86_64-unknown-none
CARGO ?= cargo
QEMU ?= qemu-system-x86_64
UEFI_CODE ?= firmware/uefi/OVMF_CODE.4m.fd
UEFI_VARS ?= firmware/uefi/OVMF_VARS.4m.fd
DISK_IMG ?= build/aegis64-uefi.img

KERNEL_BIN = target/$(TARGET)/debug/aegis64
UEFI_DRIVES = -drive if=pflash,unit=0,format=raw,readonly=on,file="$(UEFI_CODE)" \
	-drive if=pflash,unit=1,format=raw,file="$(UEFI_VARS)" \
	-drive file="$(DISK_IMG)",format=raw,index=0,media=disk

.PHONY: all build check run run-headless clean $(KERNEL_BIN)

all: build

build: $(KERNEL_BIN)

$(KERNEL_BIN):
	$(CARGO) build --target $(TARGET)

check:
	$(CARGO) check --target $(TARGET)

run:
	$(QEMU) -serial stdio -vga std -m 256M -smp 4 -snapshot $(UEFI_DRIVES)

run-headless:
	$(QEMU) -serial stdio -display none -m 256M -smp 4 -snapshot $(UEFI_DRIVES)

clean:
	$(CARGO) clean
