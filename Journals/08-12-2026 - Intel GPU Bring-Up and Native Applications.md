# December 8, 2026 — Intel GPU bring-up and native applications

- QEMU VFIO exposed the physical Intel Iris Xe Alder Lake-P device (`8086:46a6`) to PurpleOS at guest PCI `00:04.0`.
- Hardware tests confirmed render forcewake and restoration of a borrowed nonpresent GGTT entry. The probe found 237 nonpresent and 275 present entries in the first window, with no all-ones reads.
- The graphics-aperture test now checks whether guest scratch memory can be read through a temporary GGTT mapping. GPU-written completion, offscreen drawing, and hardware desktop composition remain pending.
- The compositor now uses alignment-safe framebuffer copies, coalesced drag updates, and an isolated-window redraw path. Resizing with the compositor stopped preserves the new geometry when it restarts.
- QEMU opened Terminal, Purple Files, and Purple Settings together after kernel task stacks increased to 64 KiB. The installed VLC bundle opened separately.
- The Rust VLC frontend now builds as a freestanding native ELF and uses the current GUI ABI. Its generated audio demo and software-rendered UI precede general media playback.
- The APDRV loader can read a GPU category container with signed Intel and AMD members. The packaging fixtures do not implement hardware queue initialization.
