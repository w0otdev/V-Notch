//! Filters `Locales/*.json` to uninstaller keys and emits a pure-Rust Win32 `ComCtl32` v6 `.res` manifest.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

const UNINSTALLER_KEYS: &[&str] = &[
    "uninstall.action.removeData",
    "uninstall.action.removeInstallFolder",
    "uninstall.action.removeRegistry",
    "uninstall.action.removeShortcuts",
    "uninstall.action.removeStartup",
    "uninstall.action.stopApp",
    "uninstall.confirmMessage",
    "uninstall.successMessage",
    "uninstall.successTitle",
    "uninstall.title",
    "uninstall.warningMessage",
    "uninstall.warningTitle",
    "setup.uninstall.adminRequired",
    "setup.uninstall.confirm",
    "setup.uninstall.title",
    "aiUsage.remove",
];

const UNINSTALL_MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>
<assembly manifestVersion="1.0" xmlns="urn:schemas-microsoft-com:asm.v1">
  <assemblyIdentity version="2.5.1.0" processorArchitecture="amd64" name="VNotch.Uninstall" type="win32"/>
  <description>V-Notch Uninstaller</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity
        type="win32"
        name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0"
        processorArchitecture="amd64"
        publicKeyToken="6595b64144ccf1df"
        language="*"
      />
    </dependentAssembly>
  </dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
    let locales_dir = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("Locales");
    println!("cargo:rerun-if-changed={}", locales_dir.display());

    let filtered = collect_filtered_locales(&locales_dir);
    let locales_out = out_dir.join("uninstall_locales.json");
    let serialized = serde_json::to_vec(&filtered).unwrap_or_else(|_| b"{}".to_vec());
    let _ = fs::write(&locales_out, serialized);

    let res_path = out_dir.join("vnotch_uninstall_manifest.res");
    let res_bytes = build_manifest_res(UNINSTALL_MANIFEST_XML.as_bytes());
    if fs::write(&res_path, res_bytes).is_ok() {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

fn collect_filtered_locales(locales_dir: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut catalog: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(locales_dir) else {
        return catalog;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(code) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        println!("cargo:rerun-if-changed={}", path.display());
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        catalog.insert(code.to_ascii_lowercase(), filter_locale_map(&map));
    }
    catalog
}

fn filter_locale_map(map: &Map<String, Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for &key in UNINSTALLER_KEYS {
        if let Some(Value::String(val)) = map.get(key) {
            out.insert(key.to_owned(), val.clone());
        }
    }
    out
}

struct ResHeader {
    data_size: u32,
    header_size: u32,
    res_type: u16,
    res_id: u16,
    memory_flags: u16,
    lang_id: u16,
}

fn build_manifest_res(manifest_xml: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 + manifest_xml.len() + 4);
    // Standard 32-byte Win32 .res empty header record.
    push_res_header(
        &mut buf,
        &ResHeader {
            data_size: 0,
            header_size: 32,
            res_type: 0,
            res_id: 0,
            memory_flags: 0,
            lang_id: 0,
        },
    );
    let data_size = u32::try_from(manifest_xml.len()).unwrap_or(0);
    // RT_MANIFEST (24), resource ID 1, language 0x0409 (en-US).
    push_res_header(
        &mut buf,
        &ResHeader {
            data_size,
            header_size: 32,
            res_type: 24,
            res_id: 1,
            memory_flags: 0x1030,
            lang_id: 0x0409,
        },
    );
    buf.extend_from_slice(manifest_xml);
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
    buf
}

fn push_res_header(buf: &mut Vec<u8>, hdr: &ResHeader) {
    buf.extend_from_slice(&hdr.data_size.to_le_bytes());
    buf.extend_from_slice(&hdr.header_size.to_le_bytes());
    buf.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    buf.extend_from_slice(&hdr.res_type.to_le_bytes());
    buf.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    buf.extend_from_slice(&hdr.res_id.to_le_bytes());
    buf.extend_from_slice(&0_u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&hdr.memory_flags.to_le_bytes());
    buf.extend_from_slice(&hdr.lang_id.to_le_bytes());
    buf.extend_from_slice(&0_u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0_u32.to_le_bytes()); // Characteristics
}
