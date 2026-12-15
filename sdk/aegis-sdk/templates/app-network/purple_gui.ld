/* Monorepo copy of sdk/gui/purple_gui.ld from PurpleOS-Aegis_64.
   The kernel repository copy is canonical; this copy exists so the
   applications monorepo builds standalone. If the two ever differ, the
   kernel copy wins and this file must be re-synced (see ADR-0001). */
ENTRY(_start)

PHDRS {
    code PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}

SECTIONS {
    . = 0x0000008000000000;
    .text : ALIGN(4096) { *(.text .text.* .ltext .ltext.*) } :code
    .rodata : ALIGN(4096) { *(.rodata .rodata.* .lrodata .lrodata.*) } :rodata
    .data : ALIGN(4096) { *(.data .data.* .ldata .ldata.* .got .got.*) } :data
    .bss (NOLOAD) : ALIGN(4096) { *(.bss .bss.* .lbss .lbss.*) *(COMMON) } :data
    /DISCARD/ : { *(.eh_frame .eh_frame.* .note .note.* .comment) }
}
