#!/usr/bin/env python3
"""Core guard (docs/design.md 32.8): keeps the screenshot tool small and apart from the plugin platform.

  python3 tools/check-core.py              dependency rules (any platform, needs cargo)
  python3 tools/check-core.py --binaries   also the size budgets and the import table of the
                                           release executables in target/release (or under
                                           CARGO_TARGET_DIR) after a Windows release build

Dependency rules, from `cargo metadata` of the core workspace (normal dependencies, every target):
  1. the core never depends on anything under ecosystem/ (the plugin platform is a separate product);
  2. each crate may use only the crates listed in ALLOWED, so a new dependency in the resident daemon
     is a decision someone has to write down here;
  3. no JavaScript engine or ML runtime anywhere in the core.
"""
import json
import os
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# crate -> the third-party and workspace crates its normal dependencies may name
ALLOWED = {
    "oxelis-ipc": set(),
    "oxelis-i18n": {"windows-sys"},  # the system language
    "oxelis-daemon": {"oxelis-worker", "oxelis-settings", "oxelis-ipc", "oxelis-i18n", "windows-sys"},
    "oxelis-worker": {"oxelis-ipc", "oxelis-i18n", "windows-sys", "windows"},
    "oxelis-settings": {"oxelis-worker", "oxelis-ipc", "oxelis-i18n", "windows-sys", "windows", "windows-core", "tiny-skia", "taffy"},
}
FORBIDDEN = {"rquickjs", "ort", "onnxruntime", "wry", "webview2-com", "tauri", "serde_json", "reqwest", "tokio"}

# executable -> size budget in bytes (the measured size plus headroom)
BUDGET = {
    "Oxelis.exe": 2_150_000,
}
# DLLs the executables must not import: the VC runtime (needs a redistributable) and the network
# stacks. The universal CRT (api-ms-win-crt-*) is part of Windows 10 and later and is allowed.
BAD_IMPORTS = ("vcruntime", "msvcp", "winhttp", "wininet")


def dependency_rules() -> list:
    out = subprocess.run(["cargo", "metadata", "--format-version", "1", "--manifest-path", str(ROOT / "Cargo.toml")],
                         capture_output=True, text=True, check=True, cwd=ROOT).stdout
    meta = json.loads(out)
    members = {p["id"]: p for p in meta["packages"] if p["id"] in meta["workspace_members"]}
    problems = []
    for pkg in members.values():
        name = pkg["name"]
        if name not in ALLOWED:
            problems.append(f"{name}: a workspace member with no entry in ALLOWED (tools/check-core.py)")
            continue
        for dep in pkg["dependencies"]:
            if dep["kind"] in ("dev", "build"):
                continue
            d = dep["name"]
            if dep.get("path") and "ecosystem" in Path(dep["path"]).parts:
                problems.append(f"{name} depends on {d} from ecosystem/: the core must not know the plugin platform")
            if d in FORBIDDEN:
                problems.append(f"{name} depends on {d}, which the core must not use")
            elif d not in ALLOWED[name]:
                problems.append(f"{name} depends on {d}, which is not allowed for it (tools/check-core.py ALLOWED)")
    return problems


def pe_imports(data: bytes) -> list:
    """Names of the DLLs in the import table (and the delay-load table) of a PE file."""
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        raise ValueError("not a PE file")
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    magic = struct.unpack_from("<H", data, opt)[0]
    dirs = opt + (112 if magic == 0x20B else 96)
    sections = []
    for i in range(nsec):
        s = opt + opt_size + 40 * i
        vsize, va, rsize, raw = struct.unpack_from("<IIII", data, s + 8)
        sections.append((va, max(vsize, rsize), raw))

    def off(rva):
        for va, size, raw in sections:
            if va <= rva < va + size:
                return rva - va + raw
        raise ValueError("bad RVA")

    def cstr(o):
        return data[o:data.index(b"\0", o)].decode("ascii", "replace").lower()

    names = []
    for index, stride, name_at in ((1, 20, 12), (13, 32, 4)):  # import, delay-load import
        rva, size = struct.unpack_from("<II", data, dirs + 8 * index)
        if not rva:
            continue
        o = off(rva)
        while True:
            entry = data[o:o + stride]
            if len(entry) < stride or not any(entry):
                break
            names.append(cstr(off(struct.unpack_from("<I", entry, name_at)[0])))
            o += stride
    return names


def binary_rules() -> list:
    problems = []
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    for exe, budget in BUDGET.items():
        path = ROOT / target / "release" / exe
        if not path.exists():
            problems.append(f"{exe}: not built (run cargo build --release)")
            continue
        data = path.read_bytes()
        pe = struct.unpack_from("<I", data, 0x3C)[0]
        if struct.unpack_from("<H", data, pe + 24 + 68)[0] != 2:  # IMAGE_SUBSYSTEM_WINDOWS_GUI
            problems.append(f"{exe}: expected a GUI executable without a console")
        if len(data) > budget:
            problems.append(f"{exe}: {len(data):,} bytes is over the budget of {budget:,}")
        for dll in pe_imports(data):
            if dll.startswith(BAD_IMPORTS):
                problems.append(f"{exe}: imports {dll}, which needs a runtime that is not part of Windows")
        print(f"{exe}: {len(data):,} bytes (budget {budget:,})")
    return problems


def main() -> int:
    problems = dependency_rules()
    if "--binaries" in sys.argv:
        problems += binary_rules()
    for p in problems:
        print("core guard:", p)
    if not problems:
        print("core guard: ok")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
