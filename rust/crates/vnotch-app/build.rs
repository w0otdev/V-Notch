//! Emits pure-Rust Win32 PE resources (`RT_MANIFEST`, `RT_ICON`, `RT_GROUP_ICON`, `RT_VERSION`)
//! for `V-Notch.exe` without `cc`, `rc.exe`, or external resource crates.

use std::env;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const MEM_FLAGS: u16 = 0x1030;

const COMCTL32_DEPENDENCY: &str = r#"  <dependency>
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
    let repo_root = manifest_dir.join("..").join("..").join("..");
    let app_manifest_path = repo_root.join("app.manifest");
    let icon_path = repo_root.join("Assets").join("icons").join("logo.ico");

    println!("cargo:rerun-if-changed={}", app_manifest_path.display());
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-env-changed=VNOTCH_FILE_VERSION");
    println!("cargo:rerun-if-env-changed=VNOTCH_PRODUCT_VERSION");

    let manifest_xml = load_manifest_with_comctl32(&app_manifest_path)?;
    let ico_bytes = fs::read(&icon_path)?;
    let meta = resolve_version_meta("V-Notch", "V-Notch", "V-Notch.exe");
    let version_bytes = build_version_info(&meta)?;

    let mut res =
        Vec::with_capacity(manifest_xml.len() + ico_bytes.len() + version_bytes.len() + 256);
    push_empty_res_header(&mut res);
    push_res_record(&mut res, RT_MANIFEST, 1, manifest_xml.as_bytes())?;
    push_ico_resources(&mut res, &ico_bytes)?;
    push_res_record(&mut res, RT_VERSION, 1, &version_bytes)?;

    let res_path = out_dir.join("vnotch_app.res");
    fs::write(&res_path, res)?;
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
    Ok(())
}

fn load_manifest_with_comctl32(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path).map_err(|err| format!("Read app.manifest: {err}"))?;
    let trimmed = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    if trimmed.contains("Microsoft.Windows.Common-Controls") {
        return Ok(trimmed.to_owned());
    }
    let Some(close_idx) = trimmed.rfind("</assembly>") else {
        return Err("app.manifest missing </assembly> closing tag".to_owned());
    };
    let mut out = String::with_capacity(trimmed.len() + COMCTL32_DEPENDENCY.len() + 1);
    out.push_str(&trimmed[..close_idx]);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(COMCTL32_DEPENDENCY);
    out.push_str(&trimmed[close_idx..]);
    Ok(out)
}

fn push_empty_res_header(buf: &mut Vec<u8>) {
    push_res_header(
        buf,
        &ResHeader {
            data_size: 0,
            header_size: 32,
            res_type: 0,
            res_id: 0,
            memory_flags: 0,
            lang_id: 0,
        },
    );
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

fn push_ico_resources(res: &mut Vec<u8>, ico: &[u8]) -> Result<(), String> {
    let header = ico
        .get(..6)
        .ok_or_else(|| "ICO file shorter than 6-byte ICONDIR header".to_owned())?;
    let reserved = read_u16_le(header, 0)?;
    let res_type = read_u16_le(header, 2)?;
    let count = read_u16_le(header, 4)?;
    if reserved != 0 || res_type != 1 || count == 0 {
        return Err("Invalid ICO header in logo.ico".to_owned());
    }

    let mut group = Vec::with_capacity(6 + usize::from(count) * 14);
    group.extend_from_slice(header);
    for idx in 0..usize::from(count) {
        let off = 6 + idx * 16;
        let entry = ico
            .get(off..off + 16)
            .ok_or_else(|| "Truncated ICONDIRENTRY in logo.ico".to_owned())?;
        let img_len = usize::try_from(read_u32_le(entry, 8)?)
            .map_err(|_| "ICO entry length overflow".to_owned())?;
        let img_off = usize::try_from(read_u32_le(entry, 12)?)
            .map_err(|_| "ICO entry offset overflow".to_owned())?;
        let img_end = img_off
            .checked_add(img_len)
            .ok_or_else(|| "ICO entry range overflow".to_owned())?;
        let image = ico
            .get(img_off..img_end)
            .ok_or_else(|| "Truncated icon image payload in logo.ico".to_owned())?;
        let icon_id = u16::try_from(idx + 1).map_err(|_| "Too many ICO images".to_owned())?;
        push_res_record(res, RT_ICON, icon_id, image)?;
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }
    push_res_record(res, RT_GROUP_ICON, 1, &group)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "Unexpected EOF reading u16".to_owned())?;
    let arr: [u8; 2] = slice
        .try_into()
        .map_err(|_| "Invalid u16 slice length".to_owned())?;
    Ok(u16::from_le_bytes(arr))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "Unexpected EOF reading u32".to_owned())?;
    let arr: [u8; 4] = slice
        .try_into()
        .map_err(|_| "Invalid u32 slice length".to_owned())?;
    Ok(u32::from_le_bytes(arr))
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
