#!/usr/bin/env python3
"""Build a genuine APDRV driver module from a Rust no_std crate.

Compiles the crate for x86_64-unknown-none (relocatable objects), merges
its sections, translates ELF relocations into APDRV relocations
(GOTPCREL imports get synthesized GOT slots in .data), packs an
APDRV v3 container (header/imports/relocs/exports/sections), CRCs it
and signs it (appended 512-char hex RSA signature, AegisDetect format).

Loader layout contract (see src/kernel/apdrv.rs): sections are mapped
page-aligned in order text, rodata, data, bss at module base; reloc
offsets/addends emitted here are computed in that loader layout.
"""

import argparse
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path
import pathlib as _pathlib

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

# Undefined symbols the kernel driver ABI provides (ksym table).
ALLOWED_IMPORTS = {
    "pci_find_bar0", "pci_enable_bus_mastering", "mmio_map_range",
    "dma_alloc_coherent", "dma_free_coherent", "log_str",
    "memcpy", "memset", "memmove",
    "port_read_u8", "port_read_u16", "port_read_u32",
    "port_write_u8", "port_write_u16", "port_write_u32",
    # Voidgate service ABI (design §10.5)
    "svc_register", "svc_lookup", "svc_unregister", "svc_set_voidgate_ready",
    "svc_lock_acquire", "svc_lock_release",
    "vg_vfs_read", "vg_vfs_write", "vg_vfs_file_size",
    "vg_audit_record", "vg_event_emit", "vg_current_identity",
    "vg_sha256", "vg_crc32", "vg_verify_control_file",
    "vg_ebpf_load", "vg_ebpf_run", "vg_ebpf_unload",
    "vg_alloc", "vg_alloc_zeroed", "vg_dealloc",
}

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
    if sec_name.startswith(".text"):
        return "text"
    if sec_name.startswith(".rodata"):
        return "rodata"
    if sec_name.startswith(".data"):
        return "data"
    if sec_name.startswith(".bss"):
        return "bss"
    return None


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
    ap.add_argument("--abi-major", type=int, default=1)
    ap.add_argument("--caps", type=lambda x: int(x, 0), default=0x1F)
    ap.add_argument("--mod-version", type=lambda x: int(x, 0), default=0x00010000)
    ap.add_argument("--exports", default="")
    ap.add_argument("--entry-init", default="apsvc_init")
    ap.add_argument("--entry-probe", default="")
    ap.add_argument("--entry-fini", default="apsvc_fini")
    ap.add_argument("--entry-ioctl", default="")
    ap.add_argument("--target-dir")
    args = ap.parse_args()

    crate_dir = Path(args.crate_dir).resolve()
    target_dir = Path(args.target_dir or (crate_dir.parent.parent / "target" / f"service-{args.name}")).resolve()
    env = os.environ.copy()
    flags = "-C relocation-model=static -C code-model=small -C panic=abort -C debuginfo=0 -C codegen-units=1"
    env["RUSTFLAGS"] = (env.get("RUSTFLAGS", "") + " " + flags).strip()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    print(f"[build] cargo build {crate_dir} (x86_64-unknown-none)")
    subprocess.run(["cargo", "build", "--manifest-path", str(crate_dir / "Cargo.toml"),
                    "--target", "x86_64-unknown-none", "--release"],
                   env=env, check=True, capture_output=True, text=True)
    import tomllib
    pkg_name = tomllib.loads((crate_dir / "Cargo.toml").read_text())["package"]["name"]
    libname = pkg_name.replace("-", "_")
    release = target_dir / "x86_64-unknown-none" / "release"
    preferred = release / f"lib{libname}.rlib"
    if preferred.is_file():
        rlib = preferred
    else:
        found = sorted(release.rglob(f"lib{libname}-*.rlib")) or sorted(release.rglob("*.rlib"))
        if not found:
            sys.exit(f"error: rlib for {libname} not found under {target_dir}")
        rlib = found[0]

    # Best-effort rustc-linked staticlib (deps + allocator shim resolved
    # by the real linker). Crates without a panic_handler/global
    # allocator simply fall back to the rlib path below.
    _staticlib = release / f"lib{libname}.a"
    if _staticlib.is_file():
        _staticlib.unlink()
    subprocess.run(["cargo", "rustc", "--manifest-path", str(crate_dir / "Cargo.toml"),
                    "--target", "x86_64-unknown-none", "--release",
                    "--crate-type", "staticlib"],
                   env=env, capture_output=True, text=True)

    tmp = Path(tempfile.mkdtemp(prefix="apsvc-build-"))
    try:
        # Preferred path: rustc-linked staticlib (deps + alloc shim fully
        # linked) -> lld -r --gc-sections keeps only reachable objects.
        # This is required for alloc-using multi-crate services: a bare
        # rlib lacks dependency objects and the __rust_alloc shim.
        staticlib = release / f"lib{libname}.a"
        if staticlib.is_file():
            sub = tmp / "objs"; sub.mkdir()
            subprocess.run(["llvm-ar", "x", str(staticlib)], cwd=sub, check=True, capture_output=True)
            obj_paths = sorted(sub.glob("*.o"))
            if not obj_paths:
                sys.exit("error: no object files in staticlib")
            sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, check=True).stdout.strip()
            lld_candidates = sorted(_pathlib.Path(sysroot).glob("lib/rustlib/*/bin/gcc-ld/ld.lld")) + [shutil.which("ld.lld")]
            lld = next((str(c) for c in lld_candidates if c and _pathlib.Path(c).is_file()), None)
            if not lld:
                sys.exit("error: ld.lld not found (rustc sysroot gcc-ld expected)")
            roots = []
            for sym in (args.entry_init, args.entry_fini, args.entry_ioctl):
                if sym:
                    roots += ["--undefined", sym]
            for e in [e.strip() for e in args.exports.split(",") if e.strip()]:
                roots += ["--undefined", e]
            merged_path = tmp / "merged.o"
            subprocess.run([lld, "-r", "--gc-sections", "-o", str(merged_path)] + roots +
                           [str(o) for o in obj_paths],
                           check=True, capture_output=True, text=True)
            objects = [ElfObject(merged_path)]
            print(f"[build] ld-merged {len(obj_paths)} staticlib objects -> merged.o (gc-sections)")
        else:
            subprocess.run(["llvm-ar", "x", str(rlib)], cwd=tmp, check=True, capture_output=True)
            obj_paths = sorted(tmp.glob("*.o"))
            if not obj_paths:
                sys.exit("error: no object files in rlib")
            objects = [ElfObject(p) for p in obj_paths]
            print(f"[build] merging {len(objects)} object file(s) from {rlib.name}")

        # --- merge sections per class ---
        merged = {"text": bytearray(), "rodata": bytearray(), "data": bytearray()}
        bss_size = 0
        # (obj_idx, sec_idx) -> (class, within_class_offset)
        sec_place = {}
        for oi, obj in enumerate(objects):
            for sec in obj.sections:
                cls = classify(sec["name"])
                if cls is None:
                    continue
                if cls == "bss":
                    aligned = align_up(len(merged["bss"]) if False else bss_size, sec["align"])
                    sec_place[(oi, sec["index"])] = (cls, aligned)
                    bss_size = aligned + sec["size"]
                    continue
                buf = merged[cls]
                aligned = align_up(len(buf), sec["align"])
                if aligned > len(buf):
                    buf.extend(b"\0" * (aligned - len(buf)))
                sec_place[(oi, sec["index"])] = (cls, len(buf))
                buf.extend(obj.section_data(sec))
        for cls in merged:
            merged[cls] = bytes(merged[cls])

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

        # --- imports + GOT slots + relocations ---
        imports = []          # ordered import names
        import_index = {}
        got_slots = {}        # import name -> slot index in appended data
        relocs_out = []       # (loader_offset, apdrv_type, sym_index, addend)

        def class_loader_off(cls, layout):
            return layout[cls]

        def layout_offsets(text_len, rodata_len, data_len):
            text_off = 0
            rodata_off = text_off + align_up(text_len, PAGE)
            data_off = rodata_off + align_up(rodata_len, PAGE)
            bss_off = data_off + align_up(data_len, PAGE)
            return {"text": text_off, "rodata": rodata_off, "data": data_off, "bss": bss_off}

        # first pass needs data length incl. GOT slots: collect GOT imports first
        def iter_relocs():
            for oi, obj in enumerate(objects):
                for sec in obj.sections:
                    if sec["type"] == SHT_NOBITS or classify(sec["name"]) is None:
                        continue
                    symtab_idx = sec["link"] if False else None
                    # rela sections carry link -> symtab index
                    for rs in obj.sections:
                        if rs["type"] == SHT_RELA and rs["info"] == sec["index"]:
                            syms = obj.symbols[rs["link"]]
                            for j in range(rs["size"] // rs["entsize"]):
                                off, info, add = struct.unpack_from(
                                    "<QQq", obj.data, rs["offset"] + j * rs["entsize"])
                                yield oi, sec, syms[info >> 32], (info & 0xFFFFFFFF), off, add

        # discover GOT entries: undefined imports AND defined symbols
        # (ld -r merged objects may GOT-reference local statics).
        def got_key(oi, sym):
            if sym["shndx"] == SHN_UNDEF:
                return ("imp", sym["name"])
            if sym["type"] == STT_SECTION:
                place = sec_place.get((oi, sym["shndx"]))
                if place is None:
                    return None
                return ("def", place[0], place[1] + sym["value"])
            hit = defined.get(sym["name"])
            if hit is not None:
                return ("def", hit[0], hit[1])
            place = sec_place.get((oi, sym["shndx"]))
            if place is None:
                return None
            return ("def", place[0], place[1] + sym["value"])

        for oi, sec, sym, rtype, roff, add in iter_relocs():
            if rtype == ELF_R_GOTPCREL:
                k = got_key(oi, sym)
                if k is not None and k not in got_slots:
                    got_slots[k] = len(got_slots)
        data_with_got = merged["data"] + b"\0" * (8 * len(got_slots))
        layout = layout_offsets(len(merged["text"]), len(merged["rodata"]), len(data_with_got))

        unknown_undefs = set()
        for oi, sec, sym, rtype, roff, add in iter_relocs():
            cls, within = sec_place[(oi, sec["index"])]
            p_loader = layout[cls] + within + roff
            if rtype == ELF_R_GOTPCREL:
                k = got_key(oi, sym)
                if k is None:
                    sys.exit(f"error: GOTPCREL against unplaceable symbol {sym['name']} unsupported")
                slot = got_slots[k]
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
            elif sym["type"] == STT_SECTION or sym["shndx"] in sec_place.get((oi, sym["shndx"]), (None, None)) or True:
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
        # GOT slot fill relocs (ABS64 -> import or defined section addr)
        for k, slot in got_slots.items():
            slot_loader_off = layout["data"] + len(merged["data"]) + slot * 8
            if k[0] == "imp":
                nm = k[1]
                if nm not in import_index:
                    if nm not in ALLOWED_IMPORTS:
                        sys.exit(f"error: GOT import {nm} not in driver ABI allowlist")
                    import_index[nm] = len(imports)
                    imports.append(nm)
                relocs_out.append((slot_loader_off, APDRV_RELOC_64, import_index[nm], 0))
            else:
                _, cls, within = k
                relocs_out.append((slot_loader_off, APDRV_RELOC_64, SEC_OF_CLASS[cls], within))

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
        hdr = struct.pack(
            HEADER_FMT,
            b"APSVC100", 1, HEADER_SIZE, b"AEGISVC1",
            args.name.encode()[:31], args.desc.encode()[:63], args.author.encode()[:31],
            args.mod_version,
            text_offset, len(merged["text"]),
            rodata_offset, len(merged["rodata"]),
            data_offset, len(data_with_got),
            bss_size,
            reloc_offset, len(relocs_out),
            import_offset, len(imports),
            export_offset, len(exports),
            entry_init, entry_fini, entry_probe, (text_offset_of(args.entry_ioctl) if args.entry_ioctl else 0xFFFFFFFF),
            args.vendor, args.device,
            0x0001,  # ENFORCE_WX only; AUTO_PROBE forbidden for services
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
            signed = subprocess.run(cmd, input=b"PurpleOS/VOIDGATE-SERVICE/v1\0" + full, stdout=subprocess.PIPE,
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


if __name__ == "__main__" and "--all" not in sys.argv:
    main()


# ── --all mode: build every service + stage tree + manifest (§9.1/§9.5) ──
import hashlib as _hashlib

SERVICE_TABLE = [
    # (load_order, crate, registry_name, desc, caps, required, phase)
    # Single combined module: logic crates (vg-policy/conntrack/...) are
    # composed into vg-engine because the kernel registry passes untyped
    # ops pointers with no inter-module symbol binding (see vg-engine
    # module docs). Caps: HOOK_EVALUATE(0x01) | VFS(0x02).
    (0, "vg-engine", "voidgate.core", "Voidgate engine (evaluator+policy+persist)", 0x03, 1, 1),
]


def _sign_file(path: Path, domain: bytes, key: str, passin_env: str) -> None:
    cmd = ["openssl", "dgst", "-sha256", "-sign", key]
    if passin_env:
        cmd += ["-passin", f"env:{passin_env}"]
    sig = subprocess.run(cmd, input=domain + path.read_bytes(), stdout=subprocess.PIPE,
                         stderr=subprocess.PIPE, check=True,
                         env={**os.environ}).stdout
    Path(str(path) + ".sig").write_text(sig.hex())


def run_all(argv):
    root = Path(__file__).resolve().parents[1]
    svc_root = root / "services-modules" / "voidgate"
    out_root = root / "build" / "services_voidgate"
    if out_root.is_dir():
        shutil.rmtree(out_root)  # no stale files from previous stagings
    modules_dir = out_root / "modules"
    modules_dir.mkdir(parents=True, exist_ok=True)
    signing_key = None
    passin_env = "AEGIS_CREATOR_KEY_PASSPHRASE"
    it = iter(argv)
    for a in it:
        if a == "--signing-key":
            signing_key = next(it)
    staged = []  # (relpath, abspath, role, required, load_order, phase)
    for order, crate, regname, desc, caps, required, phase in SERVICE_TABLE:
        out = modules_dir / f"{order:02d}-{crate}.apsvc"
        saved_argv = sys.argv
        sys.argv = ["build_voidgate_services.py",
                    "--crate-dir", str(svc_root / crate),
                    "--name", regname,
                    "--desc", desc,
                    "--author", "Purple OS",
                    "--vendor", "0xFFFF", "--device", "0xFFFF",
                    "--caps", hex(caps),
                    "--out", str(out)]
        if signing_key:
            sys.argv += ["--signing-key", signing_key, "--passin-env", passin_env]
        try:
            main()
        finally:
            sys.argv = saved_argv
        staged.append((f"modules/{order:02d}-{crate}.apsvc", out, "module", required, order, phase))
    # profiles (sign sidecars when key given)
    for prof in sorted((svc_root / "profiles").glob("*.rules")):
        dest = out_root / "profiles" / prof.name
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(prof.read_bytes())
        if signing_key:
            _sign_file(dest, b"PurpleOS/VOIDGATE-PROFILE/v1\0", signing_key, passin_env)
        staged.append((f"profiles/{prof.name}", dest, "profile", 1, 0, 1))
    for kind in ("schemas", "licenses"):
        for f in sorted((svc_root / kind).glob("*")):
            dest = out_root / kind / f.name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(f.read_bytes())
            staged.append((f"{kind}/{f.name}", dest, "data", 1, 0, 1))
    version_path = out_root / "VERSION"
    version_path.write_text("voidgate-engine 0.1.0\nservice-abi 1.0\npersistence VOIDGATE1\nbuild: build_voidgate_services.py --all\n")
    staged.append(("VERSION", version_path, "data", 1, 0, 1))
    # manifest (sorted by path per §9.5; module load_order preserved per-entry)
    staged.sort(key=lambda e: e[0])
    lines = ["VOIDGATE-MANIFEST 1", "engine=0.1.0  abi=1.0  format=1"]
    for n, (rel, abspath, role, required, order, phase) in enumerate(staged):
        data = abspath.read_bytes()
        payload = data[:-512] if role == "module" and signing_key else data
        digest = _hashlib.sha256(payload).hexdigest()
        lines.append(f"file.{n}.path={rel}")
        lines.append(f"file.{n}.sha256={digest}")
        lines.append(f"file.{n}.role={role}")
        lines.append(f"file.{n}.required={required}")
        lines.append(f"file.{n}.load_order={order}")
        lines.append(f"file.{n}.phase={phase}")
    manifest_path = out_root / "manifest.voidgate"
    manifest_path.write_text("\n".join(lines) + "\n")
    if signing_key:
        _sign_file(manifest_path, b"PurpleOS/VOIDGATE/v1\0", signing_key, passin_env)
    print(f"[OK] staged {len(staged)} files -> {out_root} (signing={'yes' if signing_key else 'NO — unsigned dev staging; kernel will refuse required modules'})")


if __name__ == "__main__" and "--all" in sys.argv:
    _args = sys.argv[1:]
    _args.remove("--all")
    run_all(_args)
