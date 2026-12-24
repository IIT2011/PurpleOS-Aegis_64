#!/usr/bin/env python3
"""Build a genuine APDRV driver module from a Rust no_std crate.

Compiles the crate for the selected target (default x86_64-unknown-none;
aarch64-aegis64.json is the AArch64 spec at the repo root), merges its
sections, translates ELF relocations into APDRV relocations, packs an
APDRV v3 container (header/imports/relocs/exports/sections), CRCs it
and signs it (appended 512-char hex RSA signature, AegisDetect format).

x86-64: GOTPCREL imports get synthesized GOT slots in .data.
AArch64: instruction relocations against module-local symbols are
resolved here (the final loader layout is known at package time);
imports referenced by branch instructions get synthesized PLT-style
trampolines backed by GOT slots, so the kernel loader only ever sees
the relocation types it already implements (ABS64/32/PC32/PLT32).

Loader layout contract (see src/kernel/apdrv.rs): sections are mapped
page-aligned in order text, rodata, data, bss at module base; reloc
offsets/addends emitted here are computed in that loader layout.
"""

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

HEADER_FMT = "<8sII8s32s64s32s" + ("I" * 18) + "HHIII"
HEADER_SIZE = struct.calcsize(HEADER_FMT)  # 240
CHECKSUM_OFFSET = 232
RELOC_FMT = "<IIIq"
SYM_FMT = "<32sQ"
PAGE = 4096

APDRV_RELOC_64 = 1
APDRV_RELOC_PC32 = 2
APDRV_RELOC_PLT32 = 4
APDRV_RELOC_32 = 10
APDRV_SEC_TEXT = 0xFFF0
APDRV_SEC_RODATA = 0xFFF1
APDRV_SEC_DATA = 0xFFF2
APDRV_SEC_BSS = 0xFFF3
SEC_OF_CLASS = {"text": APDRV_SEC_TEXT, "rodata": APDRV_SEC_RODATA,
                "data": APDRV_SEC_DATA, "bss": APDRV_SEC_BSS}

# ELF x86-64 reloc types we can translate.
ELF_R_64 = 1
ELF_R_PC32 = 2
ELF_R_PLT32 = 4
ELF_R_GOTPCREL = 9
ELF_R_32 = 10
ELF_R_32S = 11

# ELF AArch64 relocation types we can translate (ELF for the 64-bit Arm
# architecture, AAELF64).  Instruction relocations are applied to the
# merged section bytes at package time; only ABS64/ABS32 against imports
# are left for the kernel loader.
A64_ABS64 = 257
A64_ABS32 = 258
A64_PREL32 = 261
A64_MOVW_UABS_G0 = 263
A64_MOVW_UABS_G0_NC = 264
A64_MOVW_UABS_G1 = 265
A64_MOVW_UABS_G1_NC = 266
A64_MOVW_UABS_G2 = 267
A64_MOVW_UABS_G2_NC = 268
A64_MOVW_UABS_G3 = 269
A64_ADR_PREL_LO21 = 274
A64_ADR_PREL_PG_HI21 = 275
A64_ADR_PREL_PG_HI21_NC = 276
A64_ADD_ABS_LO12_NC = 277
A64_LDST8_ABS_LO12_NC = 278
A64_LDST16_ABS_LO12_NC = 284
A64_LDST32_ABS_LO12_NC = 285
A64_LDST64_ABS_LO12_NC = 286
A64_LDST128_ABS_LO12_NC = 299
A64_JUMP26 = 282
A64_CALL26 = 283
A64_ADR_GOT_PAGE = 311
A64_LD64_GOT_LO12_NC = 312
A64_LDST_SCALE = {
    A64_LDST8_ABS_LO12_NC: 0,
    A64_LDST16_ABS_LO12_NC: 1,
    A64_LDST32_ABS_LO12_NC: 2,
    A64_LDST64_ABS_LO12_NC: 3,
    A64_LDST128_ABS_LO12_NC: 4,
}
A64_MOVW_SHIFT = {
    A64_MOVW_UABS_G0: 0, A64_MOVW_UABS_G0_NC: 0,
    A64_MOVW_UABS_G1: 16, A64_MOVW_UABS_G1_NC: 16,
    A64_MOVW_UABS_G2: 32, A64_MOVW_UABS_G2_NC: 32,
    A64_MOVW_UABS_G3: 48,
}
SHN_ABS = 0xFFF1

# Undefined symbols the kernel driver ABI provides (ksym table).
ALLOWED_IMPORTS = {
    "pci_find_bar0", "pci_enable_bus_mastering", "mmio_map_range",
    "dma_alloc_coherent", "dma_free_coherent", "log_str",
    "memcpy", "memset", "memmove",
    "port_read_u8", "port_read_u16", "port_read_u32",
    "port_write_u8", "port_write_u16", "port_write_u32",
    # ABI v3 driver surface
    "pci_read_config", "pci_write_config",
    "dev_get_loc", "dev_get_id", "dev_get_bar",
    "irq_alloc_msi", "irq_alloc_msix", "irq_register", "irq_unregister", "irq_ack",
    "dma_map", "dma_unmap",
    "blk_register", "blk_unregister",
    "audio_register", "audio_unregister",
    "request_firmware", "release_firmware",
}

META_MAGIC = 0x334D5041
META_SIZE = 64
MATCH_SIZE = 24
APDRV_META_SECTION = ".apdrv_meta"
APDRV_MATCH_SECTION = ".apdrv_match"

SHT_SYMTAB = 2
SHT_RELA = 4
SHT_NOBITS = 8
STB_LOCAL = 0
STT_SECTION = 3
SHN_UNDEF = 0
SHN_COMMON = 0xFFF2


def align_up(v, a):
    return (v + a - 1) & ~(a - 1)


class ElfObject:
    def __init__(self, path):
        self.path = Path(path)
        data = self.path.read_bytes()
        assert data[:4] == b"\x7fELF" and data[4] == 2 and data[5] == 1, f"{path}: not ELF64 LE"
        (self.e_shoff,) = struct.unpack_from("<Q", data, 0x28)
        (self.e_shentsize, self.e_shnum, self.e_shstrndx) = struct.unpack_from("<HHH", data, 0x3A)
        self.data = data
        self.sections = []
        for i in range(self.e_shnum):
            off = self.e_shoff + i * self.e_shentsize
            name, typ, flags, addr, offset, size, link, info, align, entsize = struct.unpack_from(
                "<IIQQQQIIQQ", data, off)
            self.sections.append({
                "name_idx": name, "type": typ, "flags": flags, "addr": addr,
                "offset": offset, "size": size, "link": link, "info": info,
                "align": align or 1, "entsize": entsize, "index": i,
            })
        shstr = self.sections[self.e_shstrndx]
        strs = data[shstr["offset"]:shstr["offset"] + shstr["size"]]
        for s in self.sections:
            end = strs.find(b"\0", s["name_idx"])
            s["name"] = strs[s["name_idx"]:end].decode("utf-8", "replace")
        # linked string table + symbols per symtab section
        self.symbols = {}  # symtab section index -> list of symbol dicts
        self.strtabs = {}
        for s in self.sections:
            if s["type"] == SHT_SYMTAB:
                strsec = self.sections[s["link"]]
                strs = data[strsec["offset"]:strsec["offset"] + strsec["size"]]
                self.strtabs[s["link"]] = strs
                syms = []
                for j in range(s["size"] // s["entsize"]):
                    noff, info, other, shndx, value, size = struct.unpack_from(
                        "<IBBHQQ", data, s["offset"] + j * s["entsize"])
                    end = strs.find(b"\0", noff) if noff else noff
                    nm = strs[noff:end].decode("utf-8", "replace") if noff else ""
                    syms.append({"name": nm, "bind": info >> 4, "type": info & 0xF,
                                 "shndx": shndx, "value": value, "size": size, "index": j})
                self.symbols[s["index"]] = syms

    def section_data(self, sec):
        if sec["type"] == SHT_NOBITS:
            return b""
        return self.data[sec["offset"]:sec["offset"] + sec["size"]]

    def relocs_for(self, sec_index):
        out = []
        for s in self.sections:
            if s["type"] == SHT_RELA and s["info"] == sec_index:
                for j in range(s["size"] // s["entsize"]):
                    off, info, add = struct.unpack_from("<QQq", self.data, s["offset"] + j * s["entsize"])
                    out.append({"offset": off, "type": info & 0xFFFFFFFF,
                                "sym": info >> 32, "addend": add})
        return out


def classify(sec_name):
    if sec_name in (APDRV_META_SECTION, APDRV_MATCH_SECTION):
        return "rodata"
    if sec_name.startswith(".text"):
        return "text"
    if sec_name.startswith(".rodata"):
        return "rodata"
    if sec_name.startswith(".data"):
        return "data"
    if sec_name.startswith(".bss"):
        return "bss"
    return None


def resolve_target(value):
    """Return (target argument, arch, is_json_spec)."""
    root = Path(__file__).resolve().parents[1]
    aliases = {
        "aarch64-aegis64": root / "aarch64-aegis64.json",
        "x86_64-aegis64": root / "x86_64-aegis64.json",
    }
    if value in aliases:
        value = str(aliases[value])
    path = Path(value)
    if path.suffix == ".json":
        spec = json.loads(path.read_text())
        return str(path), spec.get("arch", ""), True
    return value, value.split("-")[0], False


def _get_u32(buf, off):
    return struct.unpack_from("<I", buf, off)[0]


def _put_u32(buf, off, val):
    struct.pack_into("<I", buf, off, val & 0xFFFFFFFF)


def _patch_adrp(buf, off, place, target):
    insn = _get_u32(buf, off)
    if insn & 0x9F000000 != 0x90000000:
        sys.exit(f"error: expected ADRP at text+0x{off:x}, got 0x{insn:08x}")
    delta = ((target & ~0xFFF) - (place & ~0xFFF)) >> 12
    if not -(1 << 20) <= delta < (1 << 20):
        sys.exit("error: ADRP page delta out of range")
    insn = (insn & ~((3 << 29) | (0x7FFFF << 5)))
    insn |= ((delta & 3) << 29) | (((delta >> 2) & 0x7FFFF) << 5)
    _put_u32(buf, off, insn)


def _patch_adr(buf, off, place, target):
    insn = _get_u32(buf, off)
    if insn & 0x9F000000 != 0x10000000:
        sys.exit(f"error: expected ADR at text+0x{off:x}, got 0x{insn:08x}")
    delta = target - place
    if not -(1 << 20) <= delta < (1 << 20):
        sys.exit("error: ADR delta out of range")
    insn = (insn & ~((3 << 29) | (0x7FFFF << 5)))
    insn |= ((delta & 3) << 29) | (((delta >> 2) & 0x7FFFF) << 5)
    _put_u32(buf, off, insn)


def _patch_add_lo12(buf, off, target):
    insn = _get_u32(buf, off)
    _put_u32(buf, off, (insn & ~(0xFFF << 10)) | ((target & 0xFFF) << 10))


def _patch_ldst_lo12(buf, off, target, scale):
    insn = _get_u32(buf, off)
    imm = (target & 0xFFF) >> scale
    _put_u32(buf, off, (insn & ~(0xFFF << 10)) | (imm << 10))


def _patch_movw(buf, off, value, shift):
    insn = _get_u32(buf, off)
    imm = (value >> shift) & 0xFFFF
    _put_u32(buf, off, (insn & ~(0xFFFF << 5)) | (imm << 5))


def _patch_branch26(buf, off, place, target):
    insn = _get_u32(buf, off)
    if insn & 0x7C000000 != 0x14000000:
        sys.exit(f"error: expected B/BL at text+0x{off:x}, got 0x{insn:08x}")
    delta = target - place
    if delta & 3 or not -(1 << 27) <= delta < (1 << 27):
        sys.exit("error: branch26 target out of range")
    _put_u32(buf, off, (insn & 0xFC000000) | ((delta >> 2) & 0x03FFFFFF))


def aarch64_link(objects, sec_place, defined, merged, layout_offsets):
    """Translate AArch64 ELF relocations for the APDRV loader.

    Mutates the merged section buffers (instruction fixups, appended
    trampolines) and returns (imports, relocs_out, data_with_got).
    """
    relocs = []
    for oi, obj in enumerate(objects):
        for sec in obj.sections:
            if sec["type"] == SHT_NOBITS or classify(sec["name"]) is None:
                continue
            for rs in obj.sections:
                if rs["type"] == SHT_RELA and rs["info"] == sec["index"]:
                    syms = obj.symbols[rs["link"]]
                    for j in range(rs["size"] // rs["entsize"]):
                        off, info, add = struct.unpack_from(
                            "<QQq", obj.data, rs["offset"] + j * rs["entsize"])
                        relocs.append({
                            "oi": oi, "sec": sec, "sym": syms[info >> 32],
                            "rtype": info & 0xFFFFFFFF, "off": off, "add": add,
                        })
    relocs.sort(key=lambda r: (r["oi"], r["sec"]["index"], r["off"]))
    by_section = {}
    for i, r in enumerate(relocs):
        by_section.setdefault((r["oi"], r["sec"]["index"]), []).append(i)
    # Next relocation in the same section (for ADRP + ADD/LDST pairing).
    next_cache = {}
    for key, idxs in by_section.items():
        for k, i in enumerate(idxs):
            next_cache[i] = relocs[idxs[k + 1]] if k + 1 < len(idxs) else None
    reloc_index = {id(r): i for i, r in enumerate(relocs)}

    def next_of(r):
        return next_cache[reloc_index[id(r)]]

    def resolve(r):
        sym, add, oi = r["sym"], r["add"], r["oi"]
        if sym["shndx"] == SHN_UNDEF:
            return ("import", sym["name"])
        if sym["shndx"] == SHN_ABS:
            return ("abs", sym["value"] + add)
        if sym["type"] == STT_SECTION:
            cls, within = sec_place[(oi, sym["shndx"])]
            return ("def", cls, within + sym["value"] + add)
        hit = defined.get(sym["name"])
        if hit is not None:
            return ("def", hit[0], hit[1] + add)
        place = sec_place.get((oi, sym["shndx"]))
        if place is not None:
            return ("def", place[0], place[1] + sym["value"] + add)
        sys.exit(f"error: cannot resolve AArch64 symbol {sym['name']}")

    def import_kind(r):
        """How an undefined symbol is reached: trampoline, GOT or ABS64."""
        if r["sym"]["shndx"] != SHN_UNDEF:
            return None
        rt = r["rtype"]
        if rt in (A64_CALL26, A64_JUMP26):
            return "tramp"
        if rt == A64_ABS64 or rt == A64_ABS32:
            return "abs"
        if rt in (A64_ADR_GOT_PAGE, A64_LD64_GOT_LO12_NC):
            return "got"
        if rt in (A64_ADR_PREL_PG_HI21, A64_ADR_PREL_PG_HI21_NC):
            nxt = next_of(r)
            if nxt is not None and nxt["rtype"] in A64_LDST_SCALE:
                return "got"
            return "tramp"
        if rt in (A64_ADR_PREL_LO21, A64_PREL32):
            return "tramp"
        if rt in A64_MOVW_SHIFT:
            return "tramp"
        sys.exit(f"error: unhandled AArch64 relocation type {rt} against import "
                 f"{r['sym']['name']}")

    tramp_names = []
    got_names = []
    for r in relocs:
        kind = import_kind(r)
        if kind is None:
            continue
        nm = r["sym"]["name"]
        if kind == "tramp" and nm not in tramp_names:
            tramp_names.append(nm)
        if kind == "got" and nm not in got_names:
            got_names.append(nm)
    # Every trampoline loads its target through a GOT slot as well.
    for nm in tramp_names:
        if nm not in got_names:
            got_names.append(nm)

    text = merged["text"]
    if len(text) % 4:
        text.extend(b"\0" * (4 - len(text) % 4))
    tramp_off = {}
    for nm in tramp_names:
        tramp_off[nm] = len(text)
        text.extend(b"\0" * 12)  # adrp x16 / ldr x16,[x16] / br x16

    data = merged["data"]
    got_base = align_up(len(data), 8)
    got_slot = {nm: got_base + 8 * i for i, nm in enumerate(got_names)}
    data_len = got_base + 8 * len(got_names)
    layout = layout_offsets(len(text), len(merged["rodata"]), data_len)

    imports = []
    import_index = {}

    def import_idx(nm):
        if nm not in ALLOWED_IMPORTS:
            sys.exit(f"error: unresolved undefined symbol {nm} "
                     "(not in driver ABI import allowlist)")
        if nm not in import_index:
            import_index[nm] = len(imports)
            imports.append(nm)
        return import_index[nm]

    relocs_out = []
    for r in relocs:
        cls, within = sec_place[(r["oi"], r["sec"]["index"])]
        p = layout[cls] + within + r["off"]
        buf = merged[cls]
        target = resolve(r)
        kind = import_kind(r)
        rt = r["rtype"]

        def final_addr():
            if target[0] == "def":
                return layout[target[1]] + target[2]
            if target[0] == "abs":
                return target[1]
            nm = target[1]
            if kind == "got":
                return layout["data"] + got_slot[nm]
            return layout["text"] + tramp_off[nm]

        if rt in (A64_CALL26, A64_JUMP26):
            _patch_branch26(buf, within + r["off"], p, final_addr())
        elif rt in (A64_ADR_PREL_PG_HI21, A64_ADR_PREL_PG_HI21_NC):
            _patch_adrp(buf, within + r["off"], p, final_addr())
        elif rt == A64_ADR_GOT_PAGE:
            if target[0] != "import":
                sys.exit("error: ADR_GOT_PAGE against a defined symbol is unsupported")
            _patch_adrp(buf, within + r["off"], p, layout["data"] + got_slot[target[1]])
        elif rt == A64_ADR_PREL_LO21:
            _patch_adr(buf, within + r["off"], p, final_addr())
        elif rt == A64_ADD_ABS_LO12_NC:
            _patch_add_lo12(buf, within + r["off"], final_addr())
        elif rt in A64_LDST_SCALE:
            _patch_ldst_lo12(buf, within + r["off"], final_addr(), A64_LDST_SCALE[rt])
        elif rt == A64_LD64_GOT_LO12_NC:
            if target[0] != "import":
                sys.exit("error: LD64_GOT_LO12_NC against a defined symbol is unsupported")
            _patch_ldst_lo12(buf, within + r["off"],
                             layout["data"] + got_slot[target[1]], 3)
        elif rt in A64_MOVW_SHIFT:
            _patch_movw(buf, within + r["off"], final_addr(), A64_MOVW_SHIFT[rt])
        elif rt == A64_ABS64:
            if target[0] == "import":
                relocs_out.append((p, APDRV_RELOC_64, import_idx(target[1]), r["add"]))
            else:
                struct.pack_into("<Q", buf, within + r["off"],
                                 final_addr() & 0xFFFFFFFFFFFFFFFF)
        elif rt == A64_ABS32:
            if target[0] == "import":
                relocs_out.append((p, APDRV_RELOC_32, import_idx(target[1]), r["add"]))
            else:
                struct.pack_into("<I", buf, within + r["off"],
                                 final_addr() & 0xFFFFFFFF)
        elif rt == A64_PREL32:
            value = final_addr() - p
            if not -(1 << 31) <= value < (1 << 31):
                sys.exit("error: PREL32 value out of range")
            struct.pack_into("<i", buf, within + r["off"], value)
        else:
            sys.exit(f"error: unsupported AArch64 relocation type {rt} for "
                     f"symbol {r['sym']['name']}")

    # Fill the synthesized GOT slots with the import addresses.
    for nm in got_names:
        relocs_out.append((layout["data"] + got_slot[nm], APDRV_RELOC_64,
                           import_idx(nm), 0))

    # Emit the trampolines now that the final layout is known.
    for nm, toff in tramp_off.items():
        t = layout["text"] + toff
        slot = layout["data"] + got_slot[nm]
        _put_u32(text, toff, 0x90000010)          # adrp x16, <page>
        _patch_adrp(text, toff, t, slot)
        imm12 = (slot & 0xFFF) >> 3
        if imm12 > 0xFFF:
            sys.exit("error: GOT slot not reachable from trampoline LDR")
        _put_u32(text, toff + 4, 0xF9400210 | (imm12 << 10))  # ldr x16, [x16, #imm]
        _put_u32(text, toff + 8, 0xD61F0200)      # br x16

    data_out = (bytes(data) + b"\0" * (got_base - len(data))
                + b"\0" * (8 * len(got_names)))
    return imports, relocs_out, data_out


def main():
    ap = argparse.ArgumentParser(description="Build a genuine APDRV driver module from a Rust crate")
    ap.add_argument("--crate-dir", required=True)
    ap.add_argument("--name", required=True)
    ap.add_argument("--desc", default="")
    ap.add_argument("--author", default="Purple OS Hardware Group")
    ap.add_argument("--vendor", type=lambda x: int(x, 0), required=True)
    ap.add_argument("--device", type=lambda x: int(x, 0), default=0xFFFF)
    ap.add_argument("--out", required=True)
    ap.add_argument("--signing-key")
    ap.add_argument("--passin-env", default="AEGIS_CREATOR_KEY_PASSPHRASE")
    ap.add_argument("--abi-major", type=int, default=2)
    ap.add_argument("--caps", type=lambda x: int(x, 0), default=0xF)
    ap.add_argument("--mod-version", type=lambda x: int(x, 0), default=0x00010000)
    ap.add_argument("--exports", default="net_send,net_recv,net_mac,net_ready")
    ap.add_argument("--entry-init", default="driver_init")
    ap.add_argument("--entry-probe", default="driver_probe")
    ap.add_argument("--entry-fini", default="driver_fini")
    ap.add_argument("--target-dir")
    ap.add_argument("--target", default="x86_64-unknown-none",
                    help="Rust target triple or target JSON path "
                         "(default: x86_64-unknown-none; aarch64-aegis64 is "
                         "an alias for aarch64-aegis64.json)")
    args = ap.parse_args()

    crate_dir = Path(args.crate_dir).resolve()
    target_dir = Path(args.target_dir or (crate_dir.parent.parent / "target" / f"driver-{args.name}")).resolve()
    target, target_arch, target_is_json = resolve_target(args.target)
    env = os.environ.copy()
    flags = "-C relocation-model=static -C code-model=small -C panic=abort -C debuginfo=0 -C codegen-units=1"
    target_out_name = target
    if target_is_json:
        # Hand the JSON spec to rustc itself: RUST_TARGET_PATH points at the
        # spec's directory and cargo --target gets the bare target name.
        # No -Zjson-target-spec (a cargo-only unstable flag) is used.
        # Custom targets are still a rustc unstable feature, hence
        # -Zunstable-options through RUSTFLAGS.
        spec = Path(target)
        search = [str(spec.parent)]
        if env.get("RUST_TARGET_PATH"):
            search.append(env["RUST_TARGET_PATH"])
        env["RUST_TARGET_PATH"] = os.pathsep.join(search)
        flags += " -Zunstable-options"
        target_out_name = spec.stem
        target = spec.stem
    env["RUSTFLAGS"] = (env.get("RUSTFLAGS", "") + " " + flags).strip()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    cargo_cmd = ["cargo", "build", "--manifest-path", str(crate_dir / "Cargo.toml"),
                 "--target", target, "--release"]
    if target_is_json:
        # Custom target specs have no precompiled core in the sysroot:
        # build core/compiler_builtins from rust-src. -Z flags need the
        # bootstrap switch on a stable toolchain.
        cargo_cmd += ["-Z", "build-std=core,compiler_builtins"]
        env["RUSTC_BOOTSTRAP"] = "1"
    print(f"[build] cargo build {crate_dir} ({target})")
    subprocess.run(cargo_cmd, env=env, check=True, capture_output=True, text=True)
    import tomllib
    pkg_name = tomllib.loads((crate_dir / "Cargo.toml").read_text())["package"]["name"]
    libname = pkg_name.replace("-", "_")
    release = target_dir / target_out_name / "release"
    preferred = release / f"lib{libname}.rlib"
    if preferred.is_file():
        rlib = preferred
    else:
        found = sorted(release.rglob(f"lib{libname}-*.rlib")) or sorted(release.rglob("*.rlib"))
        if not found:
            sys.exit(f"error: rlib for {libname} not found under {target_dir}")
        rlib = found[0]

    tmp = Path(tempfile.mkdtemp(prefix="apdrv-build-"))
    try:
        subprocess.run(["llvm-ar", "x", str(rlib)], cwd=tmp, check=True, capture_output=True)
        obj_paths = sorted(tmp.glob("*.o"))
        if not obj_paths:
            sys.exit("error: no object files in rlib")
        objects = [ElfObject(p) for p in obj_paths]
        print(f"[build] merging {len(objects)} object file(s) from {rlib.name}")

        # --- merge sections per class ---
        # ABI v3 metadata and match table must lead the rodata section so
        # the loader finds ApdrvMetaV3 at rodata offset 0.
        merged = {"text": bytearray(), "rodata": bytearray(), "data": bytearray()}
        bss_size = 0
        # (obj_idx, sec_idx) -> (class, within_class_offset)
        sec_place = {}
        entries = {"text": [], "rodata": [], "data": [], "bss": []}
        for oi, obj in enumerate(objects):
            for sec in obj.sections:
                cls = classify(sec["name"])
                if cls is None:
                    continue
                entries[cls].append((oi, obj, sec))
        def ro_priority(entry):
            name = entry[2]["name"]
            if name == APDRV_META_SECTION:
                return 0
            if name == APDRV_MATCH_SECTION:
                return 1
            return 2
        entries["rodata"].sort(key=ro_priority)
        seen_special = set()
        for oi, obj, sec in entries["rodata"]:
            if sec["name"] in (APDRV_META_SECTION, APDRV_MATCH_SECTION):
                if sec["name"] in seen_special:
                    sys.exit(f"error: duplicate {sec['name']} section")
                seen_special.add(sec["name"])
        for cls in ("text", "rodata", "data", "bss"):
            for oi, obj, sec in entries[cls]:
                if cls == "bss":
                    aligned = align_up(bss_size, sec["align"])
                    sec_place[(oi, sec["index"])] = (cls, aligned)
                    bss_size = aligned + sec["size"]
                    continue
                buf = merged[cls]
                aligned = align_up(len(buf), sec["align"])
                if aligned > len(buf):
                    buf.extend(b"\0" * (aligned - len(buf)))
                sec_place[(oi, sec["index"])] = (cls, len(buf))
                buf.extend(obj.section_data(sec))

        # Final in-rodata offsets of the ABI v3 descriptor sections.
        special = {}
        for oi, obj, sec in entries["rodata"]:
            if sec["name"] in (APDRV_META_SECTION, APDRV_MATCH_SECTION):
                cls, within = sec_place[(oi, sec["index"])]
                special[sec["name"]] = (within, sec["size"])

        # --- symbol tables: defined globals (for exports/entries/cross-object refs) ---
        defined = {}  # name -> (class, within_class_offset)
        for oi, obj in enumerate(objects):
            for sec_idx, syms in obj.symbols.items():
                for sym in syms:
                    if sym["shndx"] in (SHN_UNDEF, SHN_COMMON) or not sym["name"]:
                        continue
                    place = sec_place.get((oi, sym["shndx"]))
                    if place is None:
                        continue
                    cls, within = place
                    defined[sym["name"]] = (cls, within + sym["value"])

        # --- ABI v3: validate and complete the metadata descriptor ---
        if args.abi_major >= 3:
            if APDRV_META_SECTION not in special:
                sys.exit(f"error: ABI v3 module has no {APDRV_META_SECTION} descriptor (use apdrv_module!)")
            meta_off, meta_len = special[APDRV_META_SECTION]
            if meta_off != 0 or meta_len != META_SIZE:
                sys.exit(f"error: {APDRV_META_SECTION} must be 64 bytes at rodata offset 0 "
                         f"(got off={meta_off} len={meta_len})")
            ro = merged["rodata"]
            magic, version, size = struct.unpack_from("<IHH", ro, 0)
            if magic != META_MAGIC or version != 3 or size != META_SIZE:
                sys.exit("error: invalid ABI v3 metadata header emitted by driver")
            match_off, match_len = special.get(APDRV_MATCH_SECTION, (0, 0))
            if match_len % MATCH_SIZE != 0:
                sys.exit(f"error: match table size {match_len} is not a multiple of {MATCH_SIZE}")
            match_count = match_len // MATCH_SIZE
            if match_count > 64:
                sys.exit("error: match table exceeds 64 entries")
            struct.pack_into("<II", ro, 12, match_off, match_count)
            lifecycle = ["apdrv_remove", "apdrv_suspend", "apdrv_resume",
                         "apdrv_shutdown", "apdrv_handoff"]
            for i, sym_name in enumerate(lifecycle):
                hit = defined.get(sym_name)
                val = hit[1] if hit and hit[0] == "text" else 0xFFFFFFFF
                struct.pack_into("<I", ro, 20 + i * 4, val)

        # --- imports + GOT slots + relocations ---
        def layout_offsets(text_len, rodata_len, data_len):
            text_off = 0
            rodata_off = text_off + align_up(text_len, PAGE)
            data_off = rodata_off + align_up(rodata_len, PAGE)
            bss_off = data_off + align_up(data_len, PAGE)
            return {"text": text_off, "rodata": rodata_off, "data": data_off, "bss": bss_off}

        if target_arch == "aarch64":
            imports, relocs_out, data_with_got = aarch64_link(
                objects, sec_place, defined, merged, layout_offsets)
            for cls in merged:
                merged[cls] = bytes(merged[cls])
        else:
            for cls in merged:
                merged[cls] = bytes(merged[cls])

            imports = []          # ordered import names
            import_index = {}
            got_slots = {}        # import name -> slot index in appended data
            relocs_out = []       # (loader_offset, apdrv_type, sym_index, addend)

            # first pass needs data length incl. GOT slots: collect GOT imports first
            def iter_relocs():
                for oi, obj in enumerate(objects):
                    for sec in obj.sections:
                        if sec["type"] == SHT_NOBITS or classify(sec["name"]) is None:
                            continue
                        # rela sections carry link -> symtab index
                        for rs in obj.sections:
                            if rs["type"] == SHT_RELA and rs["info"] == sec["index"]:
                                syms = obj.symbols[rs["link"]]
                                for j in range(rs["size"] // rs["entsize"]):
                                    off, info, add = struct.unpack_from(
                                        "<QQq", obj.data, rs["offset"] + j * rs["entsize"])
                                    yield oi, sec, syms[info >> 32], (info & 0xFFFFFFFF), off, add

            # discover GOT imports (unknown syms referenced by GOTPCREL)
            for oi, sec, sym, rtype, roff, add in iter_relocs():
                if rtype == ELF_R_GOTPCREL and sym["shndx"] == SHN_UNDEF:
                    nm = sym["name"]
                    if nm not in got_slots:
                        got_slots[nm] = len(got_slots)
            data_with_got = merged["data"] + b"\0" * (8 * len(got_slots))
            layout = layout_offsets(len(merged["text"]), len(merged["rodata"]), len(data_with_got))

            unknown_undefs = set()
            for oi, sec, sym, rtype, roff, add in iter_relocs():
                cls, within = sec_place[(oi, sec["index"])]
                p_loader = layout[cls] + within + roff
                if rtype == ELF_R_GOTPCREL:
                    if sym["shndx"] != SHN_UNDEF:
                        sys.exit(f"error: GOTPCREL against defined symbol {sym['name']} unsupported")
                    nm = sym["name"]
                    slot = got_slots[nm]
                    slot_loader_off = layout["data"] + len(merged["data"]) + slot * 8
                    # PC32-style displacement to the GOT slot (loader PC32 formula)
                    addend_new = (slot_loader_off - layout["data"]) + add
                    relocs_out.append((p_loader, APDRV_RELOC_PC32, APDRV_SEC_DATA, addend_new))
                    continue
                type_map = {ELF_R_64: APDRV_RELOC_64, ELF_R_PC32: APDRV_RELOC_PC32,
                            ELF_R_PLT32: APDRV_RELOC_PLT32, ELF_R_32: APDRV_RELOC_32,
                            ELF_R_32S: APDRV_RELOC_32}
                if rtype not in type_map:
                    sys.exit(f"error: unsupported ELF relocation type {rtype} for symbol {sym['name']}")
                atype = type_map[rtype]
                if sym["shndx"] == SHN_UNDEF:
                    nm = sym["name"]
                    if nm not in ALLOWED_IMPORTS:
                        unknown_undefs.add(nm)
                        continue
                    if nm not in import_index:
                        import_index[nm] = len(imports)
                        imports.append(nm)
                    relocs_out.append((p_loader, atype, import_index[nm], add))
                else:
                    # section or defined symbol: resolve to (class, within-class offset)
                    if sym["type"] == STT_SECTION:
                        scls, swithin = sec_place[(oi, sym["shndx"])]
                        s_within_class = swithin + sym["value"]
                    else:
                        hit = defined.get(sym["name"])
                        if hit is None:
                            # local defined symbol in this object
                            place = sec_place.get((oi, sym["shndx"]))
                            if place is None:
                                continue
                            scls, swithin = place
                            s_within_class = swithin + sym["value"]
                        else:
                            scls, s_within_class = hit
                    relocs_out.append((p_loader, atype, SEC_OF_CLASS[scls], s_within_class + add))
            if unknown_undefs:
                sys.exit(f"error: unresolved undefined symbols (not in driver ABI import allowlist): {sorted(unknown_undefs)}")
            # GOT slot fill relocs (ABS64 -> import)
            for nm, slot in got_slots.items():
                if nm not in import_index:
                    if nm not in ALLOWED_IMPORTS:
                        sys.exit(f"error: GOT import {nm} not in driver ABI allowlist")
                    import_index[nm] = len(imports)
                    imports.append(nm)
                slot_loader_off = layout["data"] + len(merged["data"]) + slot * 8
                relocs_out.append((slot_loader_off, APDRV_RELOC_64, import_index[nm], 0))

        # --- exports + entries (within-text offsets) ---
        def text_offset_of(sym_name):
            hit = defined.get(sym_name)
            if hit is None or hit[0] != "text":
                sys.exit(f"error: symbol {sym_name} not defined in text")
            return hit[1]

        export_names = [e.strip() for e in args.exports.split(",") if e.strip()]
        exports = []
        for nm in export_names:
            exports.append((nm.encode()[:31], text_offset_of(nm)))
        entry_init = text_offset_of(args.entry_init) if args.entry_init else 0xFFFFFFFF
        entry_probe = text_offset_of(args.entry_probe) if args.entry_probe else 0xFFFFFFFF
        entry_fini = text_offset_of(args.entry_fini) if args.entry_fini else 0xFFFFFFFF

        # --- assemble file ---
        import_bytes = b"".join(struct.pack(SYM_FMT, nm.encode()[:31], 0) for nm in imports)
        reloc_bytes = b"".join(struct.pack(RELOC_FMT, off, typ, sym, add)
                                for (off, typ, sym, add) in relocs_out)
        export_bytes = b"".join(struct.pack(SYM_FMT, nm, addr) for (nm, addr) in exports)

        cursor = HEADER_SIZE
        import_offset = cursor; cursor += len(import_bytes)
        reloc_offset = cursor; cursor += len(reloc_bytes)
        export_offset = cursor; cursor += len(export_bytes)
        text_offset = cursor; cursor += len(merged["text"])
        rodata_offset = cursor; cursor += len(merged["rodata"])
        data_offset = cursor; cursor += len(data_with_got)
        reserved = (args.caps << 16) | (args.abi_major & 0xFFFF)
        flags = 0x0001 | 0x0002
        hdr = struct.pack(
            HEADER_FMT,
            b"APDRV100", 3, HEADER_SIZE, b"AEGISMOD",
            args.name.encode()[:31], args.desc.encode()[:63], args.author.encode()[:31],
            args.mod_version,
            text_offset, len(merged["text"]),
            rodata_offset, len(merged["rodata"]),
            data_offset, len(data_with_got),
            bss_size,
            reloc_offset, len(relocs_out),
            import_offset, len(imports),
            export_offset, len(exports),
            entry_init, entry_fini, entry_probe, 0xFFFFFFFF,
            args.vendor, args.device,
            flags,
            0,
            reserved,
        )
        assert len(hdr) == HEADER_SIZE
        full = bytearray(hdr + import_bytes + reloc_bytes + export_bytes
                         + merged["text"] + merged["rodata"] + data_with_got)
        checksum = zlib.crc32(bytes(full)) & 0xFFFFFFFF
        struct.pack_into("<I", full, CHECKSUM_OFFSET, checksum)
        full = bytes(full)

        if args.signing_key:
            cmd = ["openssl", "dgst", "-sha256", "-sign", args.signing_key]
            if args.passin_env:
                cmd += ["-passin", f"env:{args.passin_env}"]
            signed = subprocess.run(cmd, input=full, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, check=True, env=env)
            sig_hex = signed.stdout.hex().encode("ascii")
            if len(sig_hex) != 512:
                sys.exit("error: signing key must produce an RSA-2048 signature")
            full += sig_hex

        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_bytes(full)
        print(f"[OK] {out_path} ({len(full)} bytes) text={len(merged['text'])} "
              f"rodata={len(merged['rodata'])} data={len(data_with_got)} bss={bss_size} "
              f"imports={imports} relocs={len(relocs_out)} exports={[e[0].decode() for e in exports]}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
