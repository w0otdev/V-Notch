import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from check_ffi_exports import TEST_EXPORTS, check_dll, export_parameters


class ExportParametersTests(unittest.TestCase):
    def test_reports_more_than_four_parameters(self):
        source = 'pub extern "system" fn vn_bad(a: i32, b: i32, c: i32, d: i32, e: i32,) -> i32 {}'
        self.assertEqual(list(export_parameters(source)), [("vn_bad", 5)])

    def test_ignores_nested_commas_and_callback_arrows(self):
        source = '''pub unsafe extern "C" fn vn_nested(
            cb: Option<unsafe extern "system" fn(i32, i32) -> i32>,
            value: (i32, i32), bytes: [u8; 4], out: *mut i32,
        ) -> i32 {}'''
        self.assertEqual(list(export_parameters(source)), [("vn_nested", 4)])

    def test_ignores_commented_exports_and_counts_empty_signature(self):
        source = '''// pub extern "system" fn vn_fake(a, b, c, d, e)
        /* pub extern "C" fn vn_fake2(a, b, c, d, e) */
        pub extern "system" fn vn_empty(/* ignored, comma */) -> i32 {}'''
        self.assertEqual(list(export_parameters(source)), [("vn_empty", 0)])

    def test_rejects_unterminated_signature(self):
        with self.assertRaises(ValueError):
            list(export_parameters('pub extern "system" fn vn_broken(a: i32,'))

    def test_release_dll_rejects_hooks(self):
        library = SimpleNamespace(**dict.fromkeys(TEST_EXPORTS, object()))
        with patch("ctypes.WinDLL", return_value=library, create=True):
            self.assertEqual(len(check_dll(Path("fixture.dll"), False)), len(TEST_EXPORTS))
            self.assertEqual(check_dll(Path("fixture.dll"), True), [])

    def test_production_dll_has_no_test_exports(self):
        with patch("ctypes.WinDLL", return_value=SimpleNamespace(), create=True):
            self.assertEqual(check_dll(Path("fixture.dll"), False), [])
            self.assertEqual(len(check_dll(Path("fixture.dll"), True)), len(TEST_EXPORTS))


if __name__ == "__main__":
    unittest.main()
