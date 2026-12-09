fn main() {
    assert!(std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows"), "This vendored backend supports Windows only");
    assert!(std::env::var_os("CARGO_FEATURE_WINDOWS_NATIVE").is_some(), "Enable windows-native");
    println!("cargo:rustc-check-cfg=cfg(hidapi)");
    println!("cargo:rustc-check-cfg=cfg(libusb)");
}
