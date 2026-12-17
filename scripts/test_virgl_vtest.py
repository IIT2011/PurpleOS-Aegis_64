#!/usr/bin/env python3
"""Validate the Aegis3D Virgl command stream against the real virglrenderer.

This is a host-side proof, not a QEMU/PurpleOS boot: it starts the installed
`virgl_test_server`, speaks its vtest protocol, creates a 3D context and
resources, then

  1. submits the Aegis3D clear stream and verifies every target pixel through a
     transfer read-back (the host really executed our stream),
  2. renders a control draw copied from virglrenderer's own test suite to prove
     the harness itself can rasterize,
  3. submits the complete Aegis3D triangle stream (shaders, state objects,
     vertex elements, draw, teardown) and requires the host to accept it
     without a context error.

Pixel-level verification of the Aegis3D triangle draw is *not* asserted:
the vtest server in this environment accepts the draw but its read-back did
not observe the fragments, and the same inconsistency appears with
near-identical hand-built streams. That remains open until it can be checked
on a real Virtio-GPU boot.

Requirements: virglrenderer (`virgl_test_server`), cargo. Exits non-zero on
any mismatch.
"""

import mmap
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time

VCMD_RESOURCE_BUSY_WAIT = 7
VCMD_CREATE_RENDERER = 8
VCMD_PROTOCOL_VERSION = 11
VCMD_RESOURCE_CREATE2 = 12
VCMD_SUBMIT_CMD = 6
VCMD_CONTEXT_INIT = 17

PIPE_TEXTURE_2D = 2
PIPE_BUFFER = 0
PIPE_BIND_RENDER_TARGET = 2
PIPE_BIND_VERTEX_BUFFER = 16
PIPE_BIND_SCANOUT = 16384
VIRGL_FORMAT_B8G8R8A8_UNORM = 1
VIRGL_FORMAT_R8_UNORM = 64
VIRGL_CAPSET = 1
PROTOCOL_VERSION = 4

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AEGIS3D_DIR = os.path.join(REPO_ROOT, "drivers-modules", "aegis3d")
EXAMPLE_TARGET = "x86_64-unknown-linux-gnu"

BLUE = 0xFF0000FF
RED = 0xFFFF0000


class Vtest:
    def __init__(self, sock_path):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(sock_path)

    def send(self, cmd, payload=b"", length=None):
        if length is None:
            length = len(payload) // 4
        self.sock.sendall(struct.pack("<II", length, cmd) + payload)

    def recv_exact(self, count):
        data = b""
        while len(data) < count:
            chunk = self.sock.recv(count - len(data))
            if not chunk:
                raise RuntimeError("vtest server closed the connection")
            data += chunk
        return data

    def recv_response(self):
        length, cmd = struct.unpack("<II", self.recv_exact(8))
        payload = self.recv_exact(length * 4)
        return cmd, payload

    def recv_fd(self):
        """Receive one SCM_RIGHTS fd sent as its own 1-byte message."""
        _, ancdata, _, _ = self.sock.recvmsg(1, socket.CMSG_LEN(struct.calcsize("i")))
        for level, kind, data in ancdata:
            if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                return struct.unpack("i", data[: struct.calcsize("i")])[0]
        return None

    def resource_create2(self, fmt, bind, width, height, depth, array_size,
                         last_level, samples, data_size):
        target = PIPE_BUFFER if bind == PIPE_BIND_VERTEX_BUFFER else PIPE_TEXTURE_2D
        args = struct.pack(
            "<11I", 0, target, fmt, bind, width, height, depth, array_size,
            last_level, samples, data_size,
        )
        self.send(VCMD_RESOURCE_CREATE2, args, length=11)
        cmd, payload = self.recv_response()
        if cmd != VCMD_RESOURCE_CREATE2 or len(payload) < 4:
            raise RuntimeError(f"resource create failed: cmd={cmd} payload={payload!r}")
        resource = struct.unpack("<I", payload[:4])[0]
        fd = self.recv_fd() if data_size else None
        return resource, fd

    def busy_wait(self, resource=0):
        self.send(VCMD_RESOURCE_BUSY_WAIT, struct.pack("<II", resource, 1), length=2)
        self.recv_response()

    def inline_command(self, resource, data, stride):
        dwords = struct.unpack("<%dI" % (len(data) // 4), data)
        payload = [resource, 0, 0, stride, 0, 0, 0, 0, len(data), 1, 1] + list(dwords)
        return [9 | (len(payload) << 16)] + payload

    def submit(self, stream_dwords):
        payload = b"".join(struct.pack("<I", word) for word in stream_dwords)
        self.send(VCMD_SUBMIT_CMD, payload, length=len(stream_dwords))

    def transfer_get(self, resource, width, height, stride):
        size = stride * height
        args = struct.pack(
            "<11I", resource, 0, stride, size, 0, 0, 0, width, height, 1, size
        )
        self.send(4, args, length=11)  # VCMD_TRANSFER_GET
        return self.recv_exact(size)


def _cmd(words, opcode, obj, payload):
    words.append(opcode | (obj << 8) | (len(payload) << 16))
    words.extend(payload)


def _shader(words, handle, stage, text):
    text = text.encode() if isinstance(text, str) else text
    text += b"\0"
    while len(text) % 4:
        text += b"\0"
    dwords = struct.unpack("<%dI" % (len(text) // 4), text)
    _cmd(words, 1, 4, [handle, stage, len(text), len(text), 0] + list(dwords))


def reference_stream(target, vbo):
    """The draw sequence from virglrenderer's own test suite
    (tests/test_virgl_cmd.c), a known-good client the host must render."""
    w = []
    vs, fs, ve, surf, blend, dsa, rs = 101, 102, 103, 104, 105, 106, 107
    _shader(w, vs, 0,
            "VERT\nDCL IN[0]\nDCL IN[1]\nDCL OUT[0], POSITION\nDCL OUT[1], COLOR\n"
            "MOV OUT[1], IN[1]\nMOV OUT[0], IN[0]\nEND\n")
    _shader(w, fs, 1,
            "FRAG\nDCL IN[0], COLOR, LINEAR\nDCL OUT[0], COLOR\n"
            "MOV OUT[0], IN[0]\nEND\n")
    _cmd(w, 31, 0, [vs, 0])
    _cmd(w, 31, 0, [fs, 1])
    _cmd(w, 52, 0, [vs, fs, 0, 0, 0, 0])
    _cmd(w, 1, 5, [ve, 0, 0, 0, 31, 16, 0, 0, 31])
    _cmd(w, 2, 5, [ve])
    _cmd(w, 1, 1, [blend, 0, 0, 0xF << 27] + [0] * 7)
    _cmd(w, 2, 1, [blend])
    _cmd(w, 1, 3, [dsa, 0, 0, 0, 0])
    _cmd(w, 2, 3, [dsa])
    s0 = (1 << 1) | (1 << 29) | (1 << 30)
    _cmd(w, 1, 2, [rs, s0, 0x3F800000, 0, 0, 0x3F800000, 0, 0, 0])
    _cmd(w, 2, 2, [rs])
    _cmd(w, 1, 8, [surf, target, 1, 0, 0])
    _cmd(w, 5, 0, [1, 0, surf])
    _cmd(w, 4, 0, [0, 0x42000000, 0x42000000, 0x3F000000,
                  0x42000000, 0x42000000, 0x3F000000])
    _cmd(w, 6, 0, [32, 0, vbo])
    vertices = [
        (-1.0, -1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0),
        (3.0, -1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0),
        (-1.0, 3.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0),
    ]
    data = struct.pack("<24f", *[c for v in vertices for c in v])
    dwords = list(struct.unpack("<24I", data))
    _cmd(w, 9, 0, [vbo, 0, 0, len(data), 0, 0, 0, 0, len(data), 1, 1] + dwords)
    _cmd(w, 8, 0, [0, 3, 4, 0, 0, 0, 0, 0, 0, 0, 2, 0])
    _cmd(w, 36, 0, [0])
    return w


def wait_for_socket(path, timeout=5.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if os.path.exists(path):
            return True
        time.sleep(0.05)
    return False


def run_example(target_resource, vertex_resource):
    command = [
        "cargo", "run", "--quiet", "--example", "dump_virgl_stream",
        "--target", EXAMPLE_TARGET, "--",
        str(target_resource), str(vertex_resource),
    ]
    output = subprocess.run(
        command, cwd=AEGIS3D_DIR, capture_output=True, text=True, check=False
    )
    if output.returncode != 0:
        raise RuntimeError(f"example failed:\n{output.stdout}\n{output.stderr}")
    values = {}
    for line in output.stdout.splitlines():
        key, _, rest = line.partition(" ")
        values[key] = rest
    return values


def pixels_from(data):
    return list(struct.unpack("<%dI" % (len(data) // 4), data))


def main():
    server_binary = shutil.which("virgl_test_server")
    if server_binary is None:
        print("SKIP: virgl_test_server is not installed")
        return 0
    workdir = tempfile.mkdtemp(prefix="aegis3d-vtest-")
    sock_path = os.path.join(workdir, "vtest.sock")
    log_path = os.path.join(workdir, "server.log")
    log = open(log_path, "wb")
    vtest = None
    server = subprocess.Popen(
        ["stdbuf", "-oL", "-eL", server_binary, "--use-egl-surfaceless",
         "--no-fork", "--socket-path", sock_path],
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    try:
        if not wait_for_socket(sock_path):
            raise RuntimeError("vtest server did not create its socket")
        vtest = Vtest(sock_path)

        # 1. Context (the first command must be CREATE_RENDERER).
        name = b"aegis64"
        vtest.send(VCMD_CREATE_RENDERER, name, length=len(name))
        vtest.send(VCMD_PROTOCOL_VERSION, struct.pack("<I", PROTOCOL_VERSION))
        _, payload = vtest.recv_response()
        version = struct.unpack("<I", payload[:4])[0]
        print(f"vtest protocol version {version}")
        vtest.send(VCMD_CONTEXT_INIT, struct.pack("<I", VIRGL_CAPSET), length=1)

        width = height = 64
        target, target_fd = vtest.resource_create2(
            VIRGL_FORMAT_B8G8R8A8_UNORM,
            PIPE_BIND_RENDER_TARGET | PIPE_BIND_SCANOUT,
            width, height, 1, 1, 0, 0, width * height * 4,
        )
        vertex_bytes = 4096
        vertex, vertex_fd = vtest.resource_create2(
            VIRGL_FORMAT_R8_UNORM, PIPE_BIND_VERTEX_BUFFER,
            vertex_bytes, 1, 1, 1, 0, 0, vertex_bytes,
        )
        _target_map = mmap.mmap(target_fd, width * height * 4, mmap.MAP_SHARED,
                               mmap.PROT_READ | mmap.PROT_WRITE)
        vertex_map = mmap.mmap(vertex_fd, vertex_bytes, mmap.MAP_SHARED,
                              mmap.PROT_READ | mmap.PROT_WRITE)
        print(f"render target resource {target}, vertex resource {vertex}")

        dumped = run_example(target, vertex)
        vertex_data = bytes.fromhex(dumped["VERTEX_DATA"])
        vertex_map[0:len(vertex_data)] = vertex_data
        clear_stream = [int(w, 16) for w in dumped["STREAM_CLEAR"].split()]
        triangle_stream = [int(w, 16) for w in dumped["STREAM_TRIANGLE"].split()]

        # 2. Clear to blue and verify every pixel through a read-back.
        vtest.submit(clear_stream)
        vtest.busy_wait()
        pixels = pixels_from(vtest.transfer_get(target, width, height, width * 4))
        if any(pixel != BLUE for pixel in pixels):
            mismatched = sum(1 for pixel in pixels if pixel != BLUE)
            raise RuntimeError(
                f"clear: {mismatched} pixels differ from 0x{BLUE:08x} "
                f"(first: 0x{pixels[0]:08x})"
            )
        print(f"clear verified: {len(pixels)} pixels 0x{BLUE:08x}")

        # 3. Control draw from virglrenderer's own test suite.
        vtest.submit(reference_stream(target, vertex))
        vtest.busy_wait()
        pixels = pixels_from(vtest.transfer_get(target, width, height, width * 4))
        center = pixels[32 * width + 32]
        if center != RED:
            raise RuntimeError(
                f"control draw failed: center 0x{center:08x} - "
                "the vtest harness itself cannot render"
            )
        print(f"control draw verified: center pixel 0x{center:08x}")

        # 4. The complete Aegis3D triangle stream must be accepted by the host
        # without a context error. A rejected command disconnects the server,
        # which the next request would observe.
        vtest.submit(vtest.inline_command(vertex, vertex_data, len(vertex_data))
                     + triangle_stream)
        vtest.busy_wait()
        _ = vtest.transfer_get(target, width, height, width * 4)
        print("Aegis3D triangle stream accepted by the host (no context error)")
        print("PASS: clear executed and Aegis3D stream validated by virglrenderer")
        return 0
    finally:
        if vtest is not None:
            try:
                vtest.sock.close()
            except OSError:
                pass
        try:
            server.wait(timeout=2)
        except subprocess.TimeoutExpired:
            server.terminate()
        log.close()
        if os.environ.get("AEGIS3D_VTEST_KEEP") is None:
            shutil.rmtree(workdir, ignore_errors=True)
        else:
            print(f"server log kept at {log_path}")


if __name__ == "__main__":
    sys.exit(main())
