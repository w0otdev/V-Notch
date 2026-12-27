"""Benchmark the release ABI with the shipped translations and changelog."""
import ctypes as c
import hashlib
import json
import statistics
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DLL = ROOT / "rust/target/release/vnotch_rust.dll"


class OwnedBytes(c.Structure):
    _fields_ = [("ptr", c.c_void_p), ("size", c.c_uint32), ("reserved", c.c_uint32)]


def check(status):
    if status != 0:
        raise RuntimeError(f"Native status {status}")


def measure(path):
    lib = c.WinDLL(str(path.resolve()))
    lib.vn_free_bytes.argtypes = [c.c_void_p, c.c_uint32]
    lib.vn_locale_create.argtypes = [c.c_char_p, c.c_uint32, c.POINTER(c.c_int64)]
    lib.vn_locale_destroy.argtypes = [c.c_int64]
    lib.vn_locale_release_translation_index.argtypes = [c.c_int64]
    for function in (lib.vn_locale_find_translations, lib.vn_locale_set_language):
        function.argtypes = [c.c_int64, c.c_char_p, c.c_uint32, c.POINTER(OwnedBytes)]
    lib.vn_markdown_parse_ir_utf8.argtypes = [
        c.c_char_p, c.c_uint32, c.c_uint32, c.POINTER(OwnedBytes)
    ]

    calls = 0

    def owned(function, *args):
        nonlocal calls
        out = OwnedBytes()
        calls += 1
        check(function(*args, c.byref(out)))
        try:
            return c.string_at(out.ptr, out.size)
        finally:
            if out.ptr:
                calls += 1
                check(lib.vn_free_bytes(out.ptr, out.size))

    handle = c.c_int64()
    check(lib.vn_locale_create(None, 0, c.byref(handle)))

    def search(value):
        return owned(lib.vn_locale_find_translations, handle, value, len(value))

    def switch():
        for language in (b"vi", b"en"):
            owned(lib.vn_locale_set_language, handle, language, len(language))

    def benchmark(operation, count):
        samples = []
        for _ in range(5):
            start = time.perf_counter_ns()
            for _ in range(count):
                operation()
            samples.append((time.perf_counter_ns() - start) / 1e6 / count)
        return samples

    try:
        catalogs = [json.loads(p.read_text(encoding="utf-8-sig"))
                    for p in sorted((ROOT / "Locales").glob("*.json"))]
        terms = sorted({v.encode() for table in catalogs for v in table.values()
                        if isinstance(v, str) and v.strip()})
        changelog = (ROOT / "CHANGELOG.md").read_bytes()
        query = b"Accent color"
        if len(json.loads(search(query))) < 2:
            raise ValueError("Expected a multilingual result")
        search_calls = calls
        cold = []
        for _ in range(5):
            check(lib.vn_locale_release_translation_index(handle))
            start = time.perf_counter_ns()
            search(query)
            cold.append((time.perf_counter_ns() - start) / 1e6)
        warm = benchmark(lambda: [search(term) for term in terms[::20]], 5)
        digest = hashlib.sha256()
        for term in terms:
            digest.update(search(term) + b"\n")
        markdown = benchmark(
            lambda: owned(lib.vn_markdown_parse_ir_utf8, changelog, len(changelog), 0), 10
        )
        switches = benchmark(switch, 20)
        return {
            "binary_bytes": path.stat().st_size, "terms": len(terms),
            "warm_batch": len(terms[::20]), "search_ffi_calls": search_calls,
            "results_sha256": digest.hexdigest(),
            "samples_ms": {"first_search": cold, "warm_search_batch": warm,
                           "changelog": markdown, "vi_en": switches},
        }
    finally:
        check(lib.vn_locale_destroy(handle))


if __name__ == "__main__":
    result = measure(Path(sys.argv[1]) if len(sys.argv) > 1 else DLL)
    for name, values in result["samples_ms"].items():
        print(name, statistics.median(values), statistics.stdev(values), file=sys.stderr)
    print(json.dumps(result))
