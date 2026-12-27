"""Verify pure-Rust workspace structure, zero-cc deny policy, and update key invariants."""

from pathlib import Path
import re
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
FORBIDDEN_BUILD_CRATES = {"cc", "cmake", "bindgen", "alloca", "winres", "embed-resource"}
REQUIRED_DENY_BANS = {"cc", "alloca", "cmake", "bindgen"}


class RustWorkspaceInvariantsTests(unittest.TestCase):
    def test_workspace_manifest_defines_version_unwind_and_core_members(self):
        manifest = tomllib.loads((ROOT / "rust/Cargo.toml").read_text(encoding="utf-8"))
        version = manifest["workspace"]["package"]["version"]
        self.assertRegex(version, r"^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$")
        self.assertEqual("unwind", manifest["profile"]["release"]["panic"])
        members = set(manifest["workspace"]["members"])
        for required in ("crates/vnotch-core", "crates/vnotch-ffi", "crates/vnotch-uninstall"):
            self.assertIn(required, members)

    def test_cargo_deny_enforces_zero_cc_for_windows_msvc(self):
        deny = tomllib.loads((ROOT / "rust/deny.toml").read_text(encoding="utf-8"))
        targets = deny.get("graph", {}).get("targets", [])
        self.assertIn("x86_64-pc-windows-msvc", targets)
        banned = {
            entry["crate"] if isinstance(entry, dict) else entry
            for entry in deny.get("bans", {}).get("deny", [])
        }
        missing = sorted(REQUIRED_DENY_BANS - banned)
        self.assertEqual([], missing, f"rust/deny.toml must ban native C/C++ build crates: {missing}")

    def test_crate_manifests_forbid_native_build_helper_crates(self):
        for cargo_toml in sorted((ROOT / "rust/crates").glob("*/Cargo.toml")):
            data = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
            declared = set()
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                declared.update(data.get(section, {}).keys())
            leaked = sorted(declared & FORBIDDEN_BUILD_CRATES)
            self.assertEqual([], leaked, f"{cargo_toml.relative_to(ROOT)} declares forbidden crates: {leaked}")

    def test_pinned_update_public_key_is_valid_spki_pem(self):
        pem = (ROOT / "Security/update-public-key.pem").read_text(encoding="utf-8").strip()
        self.assertTrue(pem.startswith("-----BEGIN PUBLIC KEY-----"))
        self.assertTrue(pem.endswith("-----END PUBLIC KEY-----"))
        self.assertIsNotNone(re.search(r"[A-Za-z0-9+/=]{40,}", pem))


if __name__ == "__main__":
    unittest.main()
