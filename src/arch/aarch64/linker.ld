/* AegisARM64 kernel image layout.
 *
 * The image is loaded at 0x40080000 (QEMU virt RAM window).  Every section is
 * page aligned so the MMU can give each region its own W^X permissions:
 *   .text   read-only  + executable (EL1 only)
 *   .rodata read-only  + non-executable
 *   .data   read-write + non-executable
 *   .bss    read-write + non-executable (boot stack included)
 *
 * The boot stack lives in .bss (so it is covered by the kernel reservation in
 * the PMM) with a guard page directly below it.  The guard page is remapped
 * read-only + non-executable by vmm::init; a stack overflow faults instead of
 * silently corrupting adjacent data.
 */
ENTRY(_start)

SECTIONS
{
    . = 0x40080000;
    __kernel_start = .;

    .text : {
        __text_start = .;
        *(.text._start)
        *(.text .text.*)
        *(.init .fini)
        . = ALIGN(4096);
        __text_end = .;
    }

    .rodata : {
        __rodata_start = .;
        *(.rodata .rodata.*)
        *(.note .note.*)
        *(.eh_frame_hdr .eh_frame)
        . = ALIGN(4096);
        __rodata_end = .;
    }

    .data : {
        __data_start = .;
        *(.data .data.*)
        *(.got .got.plt)
        . = ALIGN(4096);
        __data_end = .;
    }

    .bss : {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __boot_stack_guard = .;
        . += 4096;
        __boot_stack_bottom = .;
        . += 64 * 1024;
        __boot_stack_top = .;
        . = ALIGN(4096);
        __bss_end = .;
    }

    . = ALIGN(4096);
    __kernel_end = .;

    /* The boot stack must be large, 16-byte aligned (AAPCS / SCTLR_EL1.SA)
     * and must sit entirely inside the kernel image reservation. */
    ASSERT(__boot_stack_top - __boot_stack_bottom == 64 * 1024,
           "aarch64 boot stack size changed unexpectedly")
    ASSERT(__boot_stack_top % 16 == 0,
           "aarch64 boot stack top must be 16-byte aligned")
    ASSERT(__boot_stack_guard >= __bss_start,
           "aarch64 boot stack guard outside .bss")
    ASSERT(__kernel_end > __kernel_start,
           "aarch64 kernel image is empty")
    /* The image must stay below the fixed DTB fallback address used by the
     * entry stub when firmware passes no DTB pointer. */
    ASSERT(__kernel_end <= 0x44000000,
           "aarch64 kernel image overlaps the 0x44000000 DTB window")
}
