"""Add VERSIONINFO to unsigned copies of the two tested Windows Rust outputs."""

import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile

from release_version import numeric_version


NATIVE_FILES = {"vnotch_rust.dll": "V-Notch native runtime", "uninstall.exe": "V-Notch uninstaller"}


def wide(value):
    return (value + "\0").encode("utf-16le")


def aligned(data):
    return data + bytes(-len(data) % 4)


def block(key, value=b"", children=(), *, binary=False):
    # VERSIONINFO blocks have DWORD-aligned values and children. Text lengths
    # count UTF-16 code units, while binary lengths count bytes.
    body = aligned(bytes(6) + wide(key)) + value
    for child in children:
        body = aligned(body) + child
    size = len(value) if binary else len(value) // 2
    return struct.pack("<HHH", len(body), size, int(not binary)) + body[6:]


def version_resource(filename, product_version, windows_version):
    major, minor, build, revision = numeric_version(windows_version, min_components=4)
    high = major << 16 | minor
    low = build << 16 | revision
    kind = 2 if filename.endswith(".dll") else 1
    fixed = struct.pack("<13I", 0xFEEF04BD, 0x10000, high, low, high, low,
                        0x3F, 0, 0x40004, kind, 0, 0, 0)
    fields = {"ProductName": "V-Notch", "ProductVersion": product_version,
              "FileDescription": NATIVE_FILES[filename], "FileVersion": windows_version,
              "OriginalFilename": filename, "InternalName": Path(filename).stem}
    strings = block("040904B0", children=[block(key, wide(value)) for key, value in fields.items()])
    translation = block("Translation", struct.pack("<HH", 0x409, 1200), binary=True)
    return block("VS_VERSION_INFO", fixed, [block("StringFileInfo", children=[strings]),
                                            block("VarFileInfo", children=[translation])], binary=True)


def write_resource(path, resource):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    begin = kernel.BeginUpdateResourceW
    begin.argtypes = [wintypes.LPCWSTR, wintypes.BOOL]
    begin.restype = wintypes.HANDLE
    update = kernel.UpdateResourceW
    update.argtypes = [wintypes.HANDLE, ctypes.c_void_p, ctypes.c_void_p, wintypes.WORD,
                       ctypes.c_void_p, wintypes.DWORD]
    update.restype = wintypes.BOOL
    end = kernel.EndUpdateResourceW
    end.argtypes = [wintypes.HANDLE, wintypes.BOOL]
    end.restype = wintypes.BOOL

    handle = begin(str(path.resolve()), False)  # Keep the uninstaller's manifest.
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    # RT_VERSION = 16, VS_VERSION_INFO = 1, US English = 0x0409.
    if not update(handle, 16, 1, 0x409, resource, len(resource)):
        error = ctypes.WinError(ctypes.get_last_error())
        end(handle, True)
        raise error
    if not end(handle, False):
        raise ctypes.WinError(ctypes.get_last_error())


def stamp(directory, product_version, windows_version):
    if not re.fullmatch(r"[0-9]+(?:\.[0-9]+){2,3}(?:-beta\.\d+\.\d+)?\+build\.\d+\.\d+\.sha\.[0-9a-f]{40}",
                        product_version):
        raise ValueError("Expected the complete product version from the verified build.")
    with tempfile.TemporaryDirectory(dir=directory.parent) as staging:
        for filename in NATIVE_FILES:
            source = directory / filename
            if source.is_symlink() or not source.is_file():
                raise ValueError(f"Expected a regular native file: {source}")
            target = Path(staging) / filename
            shutil.copyfile(source, target)
            write_resource(target, version_resource(filename, product_version, windows_version))
        for filename in NATIVE_FILES:
            os.replace(Path(staging) / filename, directory / filename)


if __name__ == "__main__":
    stamp(Path("release"), os.environ["PRODUCT_VERSION"], os.environ["WINDOWS_VERSION"])
