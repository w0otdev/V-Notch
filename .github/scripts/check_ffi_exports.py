"""Check Rust export arity and, on Windows, updater hooks in a built DLL."""

import argparse
import ctypes
import re
from pathlib import Path


TEST_EXPORTS = (
    "vn_updater_set_http_hook",
    "vn_updater_set_signature_hook",
    "vn_updater_send_https_probe_utf8",
)


def export_parameters(source):
    # Preserve strings (including ABI names), but ignore comments and their punctuation.
    tokens = re.compile(r'"(?:\\.|[^"\\])*"|//[^\n]*|/\*[\s\S]*?\*/')
    source = tokens.sub(lambda m: m[0] if m[0].startswith('"') else " " * len(m[0]), source)
    pattern = r'pub\s+(?:unsafe\s+)?extern\s+"(?:system|C)"\s+fn\s+(vn_\w+)\s*\('
    for match in re.finditer(pattern, source):
        depth = 0
        count = 0
        has_parameter = False
        previous = ""
        for char in source[match.end():]:
            if char == ")" and depth == 0:
                yield match[1], count + int(has_parameter)
                break
            if char == "," and depth == 0:
                count += int(has_parameter)
                has_parameter = False
            elif not char.isspace():
                has_parameter = True
            if char in "(<[{":
                depth += 1
            elif char in ")]}":
                depth -= 1
            elif char == ">" and previous != "-":
                depth -= 1
            previous = char
        else:
            raise ValueError(f"Unterminated export signature: {match[1]}")


def check_dll(path, test_hooks):
    library = ctypes.WinDLL(str(path.resolve()))
    errors = []
    for name in TEST_EXPORTS:
        present = hasattr(library, name)
        if present != test_hooks:
            errors.append(f"{path}: {name} must be {'present' if test_hooks else 'absent'}")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dll", type=Path)
    parser.add_argument("--test-hooks", action="store_true")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    errors = []
    for path in sorted((root / "rust/crates/vnotch-ffi/src").rglob("*.rs")):
        for name, count in export_parameters(path.read_text(encoding="utf-8")):
            if count > 4:
                errors.append(f"{path.relative_to(root)}: {name} has {count} parameters (limit 4)")
    if args.dll:
        errors.extend(check_dll(args.dll, args.test_hooks))
    if errors:
        raise SystemExit("\n".join(errors))
    print("FFI export checks passed.")


if __name__ == "__main__":
    main()
