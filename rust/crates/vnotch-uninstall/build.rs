//! Filters `Locales/*.json` to uninstaller keys and emits a pure-Rust Win32 `.res` containing
//! the `ComCtl32` v6 manifest (`RT_MANIFEST`) and version metadata (`RT_VERSION`).

use std::collections::BTreeMap;
use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const MEM_FLAGS: u16 = 0x1030;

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
  <assemblyIdentity version="2.7.0.0" processorArchitecture="amd64" name="VNotch.Uninstall" type="win32"/>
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

struct ResHeader {
    data_size: u32,
    header_size: u32,
    res_type: u16,
    res_id: u16,
    memory_flags: u16,
    lang_id: u16,
}

struct VersionMeta {
    file_version_num: [u16; 4],
    file_version: String,
    product_version: String,
    file_description: &'static str,
    internal_name: &'static str,
    original_filename: &'static str,
}

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let locales_dir = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("Locales");
    println!("cargo:rerun-if-changed={}", locales_dir.display());
    println!("cargo:rerun-if-env-changed=VNOTCH_FILE_VERSION");
    println!("cargo:rerun-if-env-changed=VNOTCH_PRODUCT_VERSION");

    let filtered = collect_filtered_locales(&locales_dir);
    let locales_out = out_dir.join("uninstall_locales.rs");
    fs::write(&locales_out, generate_locales_rs(&filtered))?;

    let meta = resolve_version_meta("V-Notch Uninstaller", "uninstall", "uninstall.exe");
    let version_bytes = build_version_info(&meta)?;
    let res_bytes = build_uninstall_res(UNINSTALL_MANIFEST_XML.as_bytes(), &version_bytes)?;
    let res_path = out_dir.join("vnotch_uninstall.res");
    fs::write(&res_path, res_bytes)?;
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
    Ok(())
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

type LocaleSpanRow = [(u16, u16); 16];

fn pack_locale_blob(
    catalog: &BTreeMap<String, BTreeMap<String, String>>,
) -> (String, Vec<(&str, LocaleSpanRow)>) {
    let mut blob = String::with_capacity(14_336);
    let mut offsets: BTreeMap<String, (u16, u16)> = BTreeMap::new();
    let mut table: Vec<(&str, LocaleSpanRow)> = Vec::with_capacity(catalog.len());
    for (lang, entries) in catalog {
        let mut row = [(0_u16, 0_u16); 16];
        for (slot, &key) in row.iter_mut().zip(UNINSTALLER_KEYS.iter()) {
            let Some(val) = entries.get(key) else {
                continue;
            };
            let Ok(len) = u16::try_from(val.len()) else {
                continue;
            };
            if let Some(&existing) = offsets.get(val) {
                *slot = existing;
            } else if let Ok(off) = u16::try_from(blob.len()) {
                blob.push_str(val);
                offsets.insert(val.clone(), (off, len));
                *slot = (off, len);
            }
        }
        table.push((lang.as_str(), row));
    }
    (blob, table)
}

fn generate_locales_rs(catalog: &BTreeMap<String, BTreeMap<String, String>>) -> String {
    use std::fmt::Write as _;

    let (blob, table) = pack_locale_blob(catalog);
    let mut out = String::with_capacity(blob.len() + 4096);
    let _ = writeln!(
        out,
        "const UNINSTALLER_KEYS: [&str; {}] = [",
        UNINSTALLER_KEYS.len()
    );
    for key in UNINSTALLER_KEYS {
        let _ = writeln!(out, "    {key:?},");
    }
    out.push_str("];\n\n");
    let _ = writeln!(out, "const UNINSTALL_LOCALE_BLOB: &str = {blob:?};\n");
    let _ = writeln!(
        out,
        "const UNINSTALL_LOCALES: &[(&str, [(u16, u16); {}])] = &[",
        UNINSTALLER_KEYS.len()
    );
    for (lang, row) in table {
        let _ = write!(out, "    ({lang:?}, [");
        for (off, len) in row {
            let _ = write!(out, "({off}, {len}), ");
        }
        out.push_str("]),\n");
    }
    out.push_str("];\n");
    out
}

fn build_uninstall_res(manifest_xml: &[u8], version_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(128 + manifest_xml.len() + version_bytes.len());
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
    push_res_record(&mut buf, RT_MANIFEST, 1, manifest_xml)?;
    push_res_record(&mut buf, RT_VERSION, 1, version_bytes)?;
    Ok(buf)
}

fn push_res_record(
    buf: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    data: &[u8],
) -> Result<(), String> {
    let data_size = u32::try_from(data.len())
        .map_err(|_| "Win32 resource payload exceeds u32::MAX".to_owned())?;
    push_res_header(
        buf,
        &ResHeader {
            data_size,
            header_size: 32,
            res_type,
            res_id,
            memory_flags: MEM_FLAGS,
            lang_id: LANG_EN_US,
        },
    );
    buf.extend_from_slice(data);
    pad4(buf);
    Ok(())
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

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|val| val.trim().to_owned())
        .filter(|val| !val.is_empty())
}

fn parse_version_quad(raw: &str) -> [u16; 4] {
    let mut parts = [0_u16; 4];
    for (slot, token) in parts.iter_mut().zip(raw.split('.')) {
        let digits: String = token.chars().take_while(char::is_ascii_digit).collect();
        *slot = digits.parse::<u16>().unwrap_or(0);
    }
    parts
}

fn resolve_version_meta(
    file_description: &'static str,
    internal_name: &'static str,
    original_filename: &'static str,
) -> VersionMeta {
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_owned());
    let (file_version, file_version_num) =
        if let Some(explicit) = env_non_empty("VNOTCH_FILE_VERSION") {
            let quad = parse_version_quad(&explicit);
            (explicit, quad)
        } else {
            let quad = parse_version_quad(&pkg_version);
            (
                format!("{}.{}.{}.{}", quad[0], quad[1], quad[2], quad[3]),
                quad,
            )
        };
    let product_version = env_non_empty("VNOTCH_PRODUCT_VERSION").unwrap_or(pkg_version);
    VersionMeta {
        file_version_num,
        file_version,
        product_version,
        file_description,
        internal_name,
        original_filename,
    }
}

fn build_version_info(meta: &VersionMeta) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(1024);
    let root = begin_ver_block(&mut buf, "VS_VERSION_INFO", 52, false)?;
    push_fixed_file_info(&mut buf, meta.file_version_num);
    push_string_file_info(&mut buf, meta)?;
    push_var_file_info(&mut buf)?;
    patch_block_len(&mut buf, root)?;
    Ok(buf)
}

fn push_fixed_file_info(buf: &mut Vec<u8>, quad: [u16; 4]) {
    let ver_high = (u32::from(quad[0]) << 16) | u32::from(quad[1]);
    let ver_low = (u32::from(quad[2]) << 16) | u32::from(quad[3]);
    let fields: [u32; 13] = [
        0xFEEF_04BD, // dwSignature
        0x0001_0000, // dwStrucVersion
        ver_high,    // dwFileVersionMS
        ver_low,     // dwFileVersionLS
        ver_high,    // dwProductVersionMS
        ver_low,     // dwProductVersionLS
        0x0000_003F, // dwFileFlagsMask (VS_FFI_FILEFLAGSMASK)
        0,           // dwFileFlags
        0x0004_0004, // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001, // dwFileType (VFT_APP)
        0,           // dwFileSubtype
        0,           // dwFileDateMS
        0,           // dwFileDateLS
    ];
    for word in fields {
        buf.extend_from_slice(&word.to_le_bytes());
    }
}

fn push_string_file_info(buf: &mut Vec<u8>, meta: &VersionMeta) -> Result<(), String> {
    let sfi = begin_ver_block(buf, "StringFileInfo", 0, false)?;
    let table = begin_ver_block(buf, "040904B0", 0, false)?;
    let entries: [(&str, &str); 8] = [
        ("CompanyName", "w0otdev"),
        ("FileDescription", meta.file_description),
        ("FileVersion", &meta.file_version),
        ("InternalName", meta.internal_name),
        ("LegalCopyright", "Copyright (c) 2026 w0otdev"),
        ("OriginalFilename", meta.original_filename),
        ("ProductName", "V-Notch"),
        ("ProductVersion", &meta.product_version),
    ];
    for (key, value) in entries {
        push_ver_string(buf, key, value)?;
    }
    patch_block_len(buf, table)?;
    patch_block_len(buf, sfi)
}

fn push_var_file_info(buf: &mut Vec<u8>) -> Result<(), String> {
    let vfi = begin_ver_block(buf, "VarFileInfo", 0, false)?;
    let var = begin_ver_block(buf, "Translation", 4, false)?;
    buf.extend_from_slice(&LANG_EN_US.to_le_bytes());
    buf.extend_from_slice(&0x04B0_u16.to_le_bytes());
    patch_block_len(buf, var)?;
    patch_block_len(buf, vfi)
}

fn push_ver_string(buf: &mut Vec<u8>, key: &str, value: &str) -> Result<(), String> {
    let val_units = u16::try_from(value.encode_utf16().count() + 1)
        .map_err(|_| "Version string value exceeds u16::MAX".to_owned())?;
    let start = begin_ver_block(buf, key, val_units, true)?;
    push_utf16z(buf, value)?;
    patch_block_len(buf, start)
}

fn begin_ver_block(
    buf: &mut Vec<u8>,
    key: &str,
    value_len: u16,
    is_text: bool,
) -> Result<usize, String> {
    pad4(buf);
    let start = buf.len();
    buf.extend_from_slice(&0_u16.to_le_bytes());
    buf.extend_from_slice(&value_len.to_le_bytes());
    buf.extend_from_slice(&u16::from(is_text).to_le_bytes());
    push_utf16z(buf, key)?;
    pad4(buf);
    Ok(start)
}

fn push_utf16z(buf: &mut Vec<u8>, text: &str) -> Result<(), String> {
    for unit in text.encode_utf16() {
        buf.extend_from_slice(&unit.to_le_bytes());
    }
    buf.extend_from_slice(&0_u16.to_le_bytes());
    if buf.len() > usize::from(u16::MAX) {
        return Err("VS_VERSION_INFO exceeds u16::MAX".to_owned());
    }
    Ok(())
}

fn patch_block_len(buf: &mut [u8], start: usize) -> Result<(), String> {
    let len = u16::try_from(buf.len().saturating_sub(start))
        .map_err(|_| "VS_VERSION_INFO block exceeds u16::MAX".to_owned())?;
    let slot = buf
        .get_mut(start..start + 2)
        .ok_or_else(|| "Invalid VS_VERSION_INFO block start".to_owned())?;
    slot.copy_from_slice(&len.to_le_bytes());
    Ok(())
}

fn pad4(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}
