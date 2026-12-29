//! Compiles `Locales/*.json` into a deduplicated static key table, uncompressed `"en"` values
//! for zero-copy startup, pre-extracted metadata, and deflate-compressed value tables for the
//! remaining embedded languages.

use std::collections::{BTreeMap, HashMap};
use std::env;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::DeflateEncoder;
use serde_json::Value;

const DEFAULT_LANGUAGE_ORDER: &[&str] = &[
    "en", "vi", "zh", "pt", "ru", "ar", "ko", "es", "fr", "de", "ja", "hi", "it", "tr", "pl", "nl",
    "id",
];

struct ParsedLocale {
    code: &'static str,
    meta: Option<(String, String)>,
    entries: BTreeMap<String, String>,
}

struct KeyPool {
    keys: Vec<String>,
    index: HashMap<String, usize>,
}

struct PackedBlob {
    text: String,
    ends: Vec<u32>,
}

struct LocaleRecord {
    code: &'static str,
    meta: Option<(String, String)>,
    deflated: Option<(String, usize)>,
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

    let parsed = load_all_locales(&locales_dir)?;
    let pool = build_key_pool(&parsed)?;
    let key_blob = pack_string_blob(&pool.keys)?;
    let en = parsed
        .first()
        .ok_or("missing embedded default 'en' locale")?;
    let en_values: Vec<String> = en.entries.values().cloned().collect();
    let en_blob = pack_string_blob(&en_values)?;
    let records = write_compressed_locales(&parsed, &pool.index, &out_dir)?;

    let mut generated = generate_rust_table(&key_blob, &en_blob, &records);
    let (baseline, added) = release_delta(en).unwrap_or_else(|error| {
        println!("cargo:warning=Settings badges disabled: {error}");
        Default::default()
    });
    writeln!(
        generated,
        "/// Stable release used for new settings.\npub const SETTINGS_BASELINE: &str = {baseline:?};"
    )?;
    writeln!(
        generated,
        "/// Locale keys introduced since the stable release.\npub const ADDED_KEYS: &[&str] = &{added:?};"
    )?;
    fs::write(out_dir.join("embedded_locales.rs"), generated)?;
    Ok(())
}

fn git(args: &[&str]) -> Result<String, Box<dyn Error>> {
    let result = std::process::Command::new("git").args(args).output()?;
    if !result.status.success() {
        return Err(format!("git {} failed", args[0]).into());
    }
    Ok(String::from_utf8(result.stdout)?)
}

fn track_release_refs() -> Result<(), Box<dyn Error>> {
    for path in git(&[
        "rev-parse",
        "--git-path",
        "HEAD",
        "--git-path",
        "logs/HEAD",
        "--git-path",
        "refs/tags",
        "--git-path",
        "packed-refs",
    ])?
    .lines()
    {
        if Path::new(path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    Ok(())
}

fn release_delta(en: &ParsedLocale) -> Result<(String, Vec<&str>), Box<dyn Error>> {
    track_release_refs()?;
    // A tagged release must still display the features it introduces.
    let tags = git(&[
        "tag",
        "--merged",
        "HEAD^",
        "--sort=-version:refname",
        "--list",
        "v[0-9]*",
    ])?;
    let tag = tags
        .lines()
        .find(|tag| {
            let mut numbers = tag[1..].split('.');
            (2..=4).contains(&numbers.clone().count())
                && numbers.all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
        .ok_or("no previous stable release tag")?;
    let json = git(&["show", &format!("refs/tags/{tag}:Locales/en.json")])?;
    let previous = parse_locale_file("en", json.as_bytes())?;
    let added = en
        .entries
        .keys()
        .filter(|key| !previous.entries.contains_key(*key))
        .map(String::as_str)
        .collect();
    Ok((tag.to_owned(), added))
}

fn load_all_locales(locales_dir: &Path) -> Result<Vec<ParsedLocale>, Box<dyn Error>> {
    let mut parsed = Vec::with_capacity(DEFAULT_LANGUAGE_ORDER.len());
    for &code in DEFAULT_LANGUAGE_ORDER {
        let path = locales_dir.join(format!("{code}.json"));
        println!("cargo:rerun-if-changed={}", path.display());
        let raw = fs::read(&path)?;
        parsed.push(parse_locale_file(code, &raw)?);
    }
    Ok(parsed)
}

fn write_compressed_locales(
    parsed: &[ParsedLocale],
    key_index: &HashMap<String, usize>,
    out_dir: &Path,
) -> Result<Vec<LocaleRecord>, Box<dyn Error>> {
    let mut records = Vec::with_capacity(parsed.len());
    for locale in parsed {
        if locale.code == "en" {
            records.push(LocaleRecord {
                code: locale.code,
                meta: locale.meta.clone(),
                deflated: None,
            });
            continue;
        }
        let encoded = encode_locale_values(&locale.entries, key_index)?;
        let uncompressed_len = encoded.len();
        let compressed = deflate_best(&encoded)?;
        let file_name = format!("locale_{}.deflate", locale.code);
        fs::write(out_dir.join(&file_name), compressed)?;
        records.push(LocaleRecord {
            code: locale.code,
            meta: locale.meta.clone(),
            deflated: Some((file_name, uncompressed_len)),
        });
    }
    Ok(records)
}

fn parse_locale_file(code: &'static str, raw: &[u8]) -> Result<ParsedLocale, Box<dyn Error>> {
    let payload = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let value: Value = serde_json::from_slice(payload)?;
    let Value::Object(map) = value else {
        return Err(format!("locale '{code}' root must be a JSON object").into());
    };

    let meta = extract_metadata(code, map.get("_metadata"));
    let mut entries = BTreeMap::new();
    for (key, val) in map {
        let Value::String(text) = val else {
            continue;
        };
        if key.is_empty() || key.starts_with('_') || key == text {
            continue;
        }
        entries.insert(key, text);
    }

    Ok(ParsedLocale {
        code,
        meta,
        entries,
    })
}

fn extract_metadata(code: &str, raw: Option<&Value>) -> Option<(String, String)> {
    let Value::Object(obj) = raw? else {
        return None;
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let culture = obj
        .get("culture")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let has_name = name.as_deref().is_some_and(|n| !n.trim().is_empty());
    let has_culture = culture.as_deref().is_some_and(|c| !c.trim().is_empty());
    if !has_name && !has_culture {
        return None;
    }
    Some((
        name.unwrap_or_else(|| code.to_owned()),
        culture.unwrap_or_else(|| "en-US".to_owned()),
    ))
}

fn build_key_pool(locales: &[ParsedLocale]) -> Result<KeyPool, Box<dyn Error>> {
    let mut keys = Vec::with_capacity(2048);
    let mut index = HashMap::with_capacity(2048);

    // Place all "en" keys first in BTreeMap order so EN values map 1:1 to 0..en_len.
    if let Some(en) = locales.first() {
        for key in en.entries.keys() {
            let idx = keys.len();
            keys.push(key.clone());
            index.insert(key.clone(), idx);
        }
    }
    for locale in locales.iter().skip(1) {
        for key in locale.entries.keys() {
            if !index.contains_key(key) {
                let idx = keys.len();
                keys.push(key.clone());
                index.insert(key.clone(), idx);
            }
        }
    }
    if keys.len() > usize::from(u16::MAX) {
        return Err("embedded locale key count exceeds u16::MAX".into());
    }
    Ok(KeyPool { keys, index })
}

fn pack_string_blob(items: &[String]) -> Result<PackedBlob, Box<dyn Error>> {
    let total_bytes: usize = items.iter().map(String::len).sum();
    let mut text = String::with_capacity(total_bytes);
    let mut ends = Vec::with_capacity(items.len());
    for item in items {
        text.push_str(item);
        let end = u32::try_from(text.len())
            .map_err(|_| "embedded locale string blob exceeds u32::MAX")?;
        ends.push(end);
    }
    Ok(PackedBlob { text, ends })
}

fn encode_varint(mut value: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = u8::try_from(value & 0x7F).unwrap_or(0);
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn encode_locale_values(
    entries: &BTreeMap<String, String>,
    key_index: &HashMap<String, usize>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut ordered: Vec<(usize, &str)> = Vec::with_capacity(entries.len());
    for (key, val) in entries {
        let &idx = key_index
            .get(key)
            .ok_or_else(|| format!("missing key '{key}' in embedded key pool"))?;
        ordered.push((idx, val.as_str()));
    }
    ordered.sort_unstable_by_key(|&(idx, _)| idx);

    let mut out = Vec::with_capacity(ordered.len() * 32);
    let mut prev_plus_one = 0_usize;
    for (idx, val) in ordered {
        let delta = idx
            .checked_sub(prev_plus_one)
            .ok_or("non-monotonic embedded locale key index")?;
        prev_plus_one = idx + 1;
        encode_varint(delta, &mut out);
        encode_varint(val.len(), &mut out);
        out.extend_from_slice(val.as_bytes());
    }
    Ok(out)
}

fn deflate_best(input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut encoder = DeflateEncoder::new(Vec::with_capacity(input.len() / 2), Compression::best());
    encoder.write_all(input)?;
    Ok(encoder.finish()?)
}

fn write_u32_slice(out: &mut String, name: &str, values: &[u32]) {
    out.push_str(
        "#[allow(clippy::unreadable_literal, reason = \"Generated offset table from build.rs\")]\n",
    );
    let _ = writeln!(out, "pub(crate) const {name}: &[u32] = &[");
    for chunk in values.chunks(16) {
        out.push_str("    ");
        for &v in chunk {
            let _ = write!(out, "{v}, ");
        }
        out.push('\n');
    }
    out.push_str("];\n\n");
}

fn write_locale_entry(out: &mut String, record: &LocaleRecord) {
    let _ = writeln!(out, "    EmbeddedLocaleEntry {{");
    let _ = writeln!(out, "        code: {:?},", record.code);
    match &record.meta {
        Some((name, culture)) => {
            let _ = writeln!(out, "        meta: Some(({name:?}, {culture:?})),");
        }
        None => out.push_str("        meta: None,\n"),
    }
    match &record.deflated {
        None => out.push_str("        payload: EmbeddedLocalePayload::StaticEn,\n"),
        Some((file_name, uncompressed_len)) => {
            out.push_str("        payload: EmbeddedLocalePayload::Deflated {\n");
            let _ = writeln!(
                out,
                "            bytes: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file_name}\")),"
            );
            let _ = writeln!(out, "            uncompressed_len: {uncompressed_len},");
            out.push_str("        },\n");
        }
    }
    out.push_str("    },\n");
}

fn generate_rust_table(
    key_blob: &PackedBlob,
    en_blob: &PackedBlob,
    records: &[LocaleRecord],
) -> String {
    let mut out = String::with_capacity(key_blob.text.len() + en_blob.text.len() + 32_768);
    let _ = writeln!(
        out,
        "pub(crate) const EMBEDDED_KEY_BLOB: &str = {:?};\n",
        key_blob.text
    );
    write_u32_slice(&mut out, "EMBEDDED_KEY_ENDS", &key_blob.ends);
    let _ = writeln!(
        out,
        "pub(crate) const EMBEDDED_EN_VAL_BLOB: &str = {:?};\n",
        en_blob.text
    );
    write_u32_slice(&mut out, "EMBEDDED_EN_VAL_ENDS", &en_blob.ends);
    out.push_str(
        "#[allow(clippy::unreadable_literal, reason = \"Generated byte lengths from build.rs\")]\n",
    );
    out.push_str("pub(crate) const EMBEDDED_LOCALES: &[EmbeddedLocaleEntry] = &[\n");
    for record in records {
        write_locale_entry(&mut out, record);
    }
    out.push_str("];\n");
    out
}
