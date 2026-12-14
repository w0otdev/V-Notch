//! Streaming Atom XML feed parser, GitHub Releases JSON parser, and HTML-to-Markdown converter.

use std::collections::HashSet;
use std::fmt::Write;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::version::try_parse_release_version;
use crate::error::VnCoreError;

/// Maximum feed response bytes accepted (`2 MiB`).
pub const MAX_RELEASE_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Standard installer asset filename.
pub const SETUP_NAME: &str = "V-Notch-Setup.exe";
/// Self-contained installer asset filename (preferred).
pub const SELF_CONTAINED_SETUP_NAME: &str = "V-Notch-Setup-SelfContained.exe";

/// Parsed Atom feed entry matching the legacy JSON shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtomFeedEntry {
    /// Release tag extracted from `<id>`.
    pub tag_name: String,
    /// ISO-8601 timestamp from `<updated>`.
    pub published_at: String,
    /// Raw release notes text or HTML.
    pub body: String,
    /// `"html"` when `<content type="html">`, otherwise omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_format: Option<String>,
    /// Empty asset array for Atom compatibility.
    pub assets: Vec<ReleaseAsset>,
}

/// GitHub release asset metadata (`name` and `browser_download_url`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    /// Asset filename.
    pub name: String,
    /// Direct download URL.
    #[serde(rename = "browser_download_url")]
    pub url: String,
}

/// Normalized release record returned by both Atom and GitHub Releases API feeds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ReleaseInfo {
    /// Normalized version string (leading `v`/`V` stripped when followed by a digit).
    pub version: String,
    /// Original tag string (`v99.4.0`).
    pub release_tag: String,
    /// Direct installer download URL (populated during update probing).
    pub download_url: String,
    /// Signed manifest JSON URL.
    pub manifest_url: String,
    /// Signed manifest ECDSA signature URL.
    pub manifest_signature_url: String,
    /// Selected installer filename.
    pub installer_name: String,
    /// Release notes rendered as Markdown.
    pub release_notes: String,
    /// ISO-8601 UTC publication timestamp.
    pub published_at: String,
    /// `true` when manifest-verified and newer than `CurrentVersion`.
    pub is_newer_version: bool,
    /// `true` when marked prerelease or has a `SemVer` prerelease suffix.
    pub is_prerelease: bool,
}

#[derive(Default)]
struct AtomEntryBuilder {
    in_entry: bool,
    depth: usize,
    field: String,
    id: String,
    updated: String,
    content: String,
    content_is_html: bool,
}

impl AtomEntryBuilder {
    fn reset(&mut self) {
        self.in_entry = true;
        self.depth = 0;
        self.field.clear();
        self.id.clear();
        self.updated.clear();
        self.content.clear();
        self.content_is_html = false;
    }

    fn finish(&mut self) -> Option<AtomFeedEntry> {
        self.in_entry = false;
        let tag = self.id.rsplit('/').next().unwrap_or(&self.id).to_owned();
        if tag.is_empty() || self.updated.is_empty() {
            return None;
        }
        Some(AtomFeedEntry {
            tag_name: tag,
            published_at: self.updated.clone(),
            body: self.content.clone(),
            body_format: self.content_is_html.then(|| "html".to_owned()),
            assets: Vec::new(),
        })
    }
}

/// Parses GitHub Atom XML bytes into [`AtomFeedEntry`] items, prohibiting DTDs and >2 MiB payloads.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on empty/oversized/non-UTF-8 input or `VnCoreError::Failure` on XML/DTD error.
pub fn parse_atom_feed(xml_bytes: &[u8]) -> Result<Vec<AtomFeedEntry>, VnCoreError> {
    if xml_bytes.is_empty() || xml_bytes.len() > MAX_RELEASE_RESPONSE_BYTES {
        return Err(VnCoreError::InvalidArg("atom feed empty or exceeds 2 MiB"));
    }
    let raw = std::str::from_utf8(xml_bytes)
        .map_err(|_| VnCoreError::Failure("atom feed is not valid UTF-8".to_owned()))?;
    let xml = raw.strip_prefix('\u{FEFF}').unwrap_or(raw);

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut entries = Vec::new();
    let mut builder = AtomEntryBuilder::default();
    let mut state = AtomParseState::default();

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(ev) => process_atom_event(ev, &mut state, &mut builder, &mut entries)?,
            Err(e) => return Err(VnCoreError::Failure(format!("Atom XML parse error: {e}"))),
        }
    }
    if !state.tag_stack.is_empty() {
        return Err(VnCoreError::Failure(
            "unclosed XML element in Atom feed".to_owned(),
        ));
    }
    if state.root_count == 0 {
        return Err(VnCoreError::InvalidArg("atom feed contains no XML root"));
    }
    Ok(entries)
}

#[derive(Default)]
struct AtomParseState {
    tag_stack: Vec<Vec<u8>>,
    root_count: usize,
}

impl AtomParseState {
    fn push_open(&mut self, name: &[u8]) -> Result<(), VnCoreError> {
        if self.tag_stack.is_empty() {
            self.root_count += 1;
            if self.root_count > 1 {
                return Err(VnCoreError::Failure(
                    "multiple XML root elements in Atom feed".to_owned(),
                ));
            }
        }
        self.tag_stack.push(name.to_vec());
        Ok(())
    }

    fn note_empty(&mut self) -> Result<(), VnCoreError> {
        if self.tag_stack.is_empty() {
            self.root_count += 1;
            if self.root_count > 1 {
                return Err(VnCoreError::Failure(
                    "multiple XML root elements in Atom feed".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn pop_close(&mut self, name: &[u8]) -> Result<(), VnCoreError> {
        let Some(expected) = self.tag_stack.pop() else {
            return Err(VnCoreError::Failure(
                "unexpected closing XML tag in Atom feed".to_owned(),
            ));
        };
        if expected != name {
            return Err(VnCoreError::Failure(
                "mismatched closing XML tag in Atom feed".to_owned(),
            ));
        }
        Ok(())
    }
}

fn process_atom_event(
    ev: Event<'_>,
    state: &mut AtomParseState,
    builder: &mut AtomEntryBuilder,
    entries: &mut Vec<AtomFeedEntry>,
) -> Result<(), VnCoreError> {
    match ev {
        Event::DocType(_) => Err(VnCoreError::Failure(
            "DTD processing is prohibited in Atom feed".to_owned(),
        )),
        Event::Start(e) => {
            state.push_open(e.name().as_ref())?;
            handle_atom_start(&e, builder)
        }
        Event::Empty(_) => {
            state.note_empty()?;
            if builder.in_entry {
                builder.field.clear();
            }
            Ok(())
        }
        Event::End(e) => {
            state.pop_close(e.name().as_ref())?;
            handle_atom_end(&e, builder, entries);
            Ok(())
        }
        Event::Text(e) => handle_atom_text_event(&e.decode(), state, builder),
        Event::CData(e) => handle_atom_cdata_event(&e.decode(), state, builder),
        Event::GeneralRef(e) => handle_atom_entity_ref(&e.decode(), state, builder),
        _ => Ok(()),
    }
}

fn handle_atom_cdata_event<E: std::fmt::Display>(
    res: &Result<std::borrow::Cow<'_, str>, E>,
    state: &AtomParseState,
    builder: &mut AtomEntryBuilder,
) -> Result<(), VnCoreError> {
    if state.tag_stack.is_empty() {
        return Err(VnCoreError::Failure(
            "unexpected CDATA outside XML root".to_owned(),
        ));
    }
    append_atom_text(res, builder);
    Ok(())
}

fn handle_atom_entity_ref<E: std::fmt::Display>(
    res: &Result<std::borrow::Cow<'_, str>, E>,
    state: &AtomParseState,
    builder: &mut AtomEntryBuilder,
) -> Result<(), VnCoreError> {
    if state.tag_stack.is_empty() {
        return Err(VnCoreError::Failure(
            "unexpected entity ref outside XML root".to_owned(),
        ));
    }
    let entity = res
        .as_ref()
        .map_err(|err| VnCoreError::Failure(format!("invalid entity ref: {err}")))?;
    let decoded = decode_xml_entity(entity)?;
    push_atom_field(&decoded, builder);
    Ok(())
}

fn handle_atom_text_event<E: std::fmt::Display>(
    res: &Result<std::borrow::Cow<'_, str>, E>,
    state: &AtomParseState,
    builder: &mut AtomEntryBuilder,
) -> Result<(), VnCoreError> {
    if state.tag_stack.is_empty() {
        let non_ws = res.as_ref().map_or(true, |txt| !txt.trim().is_empty());
        if non_ws {
            return Err(VnCoreError::Failure(
                "unexpected text outside XML root".to_owned(),
            ));
        }
        return Ok(());
    }
    append_atom_text(res, builder);
    Ok(())
}

fn handle_atom_start(e: &BytesStart<'_>, b: &mut AtomEntryBuilder) -> Result<(), VnCoreError> {
    let local = e.local_name();
    let name = std::str::from_utf8(local.as_ref())
        .map_err(|err| VnCoreError::Failure(format!("invalid XML tag UTF-8: {err}")))?;
    if !b.in_entry {
        if name == "entry" {
            b.reset();
        }
        return Ok(());
    }
    b.depth += 1;
    if b.depth == 1 {
        b.field.clear();
        b.field.push_str(name);
        if name == "content" {
            b.content_is_html = has_attr_value(e, b"type", b"html");
        }
    } else {
        b.field.clear();
    }
    Ok(())
}

fn handle_atom_end(
    e: &quick_xml::events::BytesEnd<'_>,
    b: &mut AtomEntryBuilder,
    entries: &mut Vec<AtomFeedEntry>,
) {
    if !b.in_entry {
        return;
    }
    let local = e.local_name();
    if b.depth == 0 && local.as_ref() == b"entry" {
        if let Some(entry) = b.finish() {
            entries.push(entry);
        }
    } else if b.depth > 0 {
        b.depth -= 1;
    }
    b.field.clear();
}

fn append_atom_text<E: std::fmt::Display>(
    res: &Result<std::borrow::Cow<'_, str>, E>,
    b: &mut AtomEntryBuilder,
) {
    if let Ok(txt) = res {
        push_atom_field(txt, b);
    }
}

fn push_atom_field(txt: &str, b: &mut AtomEntryBuilder) {
    if !b.in_entry || b.depth != 1 {
        return;
    }
    match b.field.as_str() {
        "id" => b.id.push_str(txt),
        "updated" => b.updated.push_str(txt),
        "content" => b.content.push_str(txt),
        _ => {}
    }
}

/// Parses Atom XML bytes and serializes the entries as JSON for ABI 2.1 compatibility.
///
/// # Errors
/// Returns `VnCoreError` on invalid input, DTD, or XML parse error.
pub fn parse_atom_feed_to_json(xml_bytes: &[u8]) -> Result<String, VnCoreError> {
    let entries = parse_atom_feed(xml_bytes)?;
    serde_json::to_string(&entries)
        .map_err(|e| VnCoreError::Failure(format!("atom json serialize failed: {e}")))
}

/// Parses Atom XML bytes into [`ReleaseInfo`] list (converting HTML bodies to Markdown).
///
/// # Errors
/// Returns `VnCoreError::Failure` if feed is invalid or contains zero valid entries.
pub fn parse_atom_releases(xml_bytes: &[u8]) -> Result<Vec<ReleaseInfo>, VnCoreError> {
    let entries = parse_atom_feed(xml_bytes)?;
    if entries.is_empty() {
        return Err(VnCoreError::Failure("Empty release feed.".to_owned()));
    }
    Ok(entries
        .into_iter()
        .map(|entry| {
            let notes = if entry.body_format.as_deref() == Some("html") {
                html_to_markdown(&entry.body)
            } else {
                entry.body
            };
            build_release_info(entry.tag_name, notes, entry.published_at, false)
        })
        .collect())
}

/// Parses GitHub Releases REST API JSON bytes, filtering drafts and deduplicating by `tag_name`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` / `VnCoreError::Failure` on oversized or malformed JSON.
pub fn parse_github_releases_json(json_bytes: &[u8]) -> Result<Vec<ReleaseInfo>, VnCoreError> {
    if json_bytes.is_empty() || json_bytes.len() > MAX_RELEASE_RESPONSE_BYTES {
        return Err(VnCoreError::InvalidArg(
            "release JSON empty or exceeds 2 MiB",
        ));
    }
    let val: Value = serde_json::from_slice(json_bytes)
        .map_err(|e| VnCoreError::Failure(format!("release JSON parse error: {e}")))?;
    let Some(arr) = val.as_array() else {
        return Err(VnCoreError::Failure(
            "release JSON root must be an array".to_owned(),
        ));
    };

    let mut out = Vec::with_capacity(arr.len());
    let mut seen_tags = HashSet::with_capacity(arr.len());
    for item in arr {
        if let Some(info) = release_info_from_json_item(item, &mut seen_tags) {
            out.push(info);
        }
    }
    Ok(out)
}

fn release_info_from_json_item(
    item: &Value,
    seen_tags: &mut HashSet<String>,
) -> Option<ReleaseInfo> {
    if item.get("draft").and_then(Value::as_bool).unwrap_or(false) {
        return None;
    }
    let tag = item.get("tag_name").and_then(Value::as_str)?;
    if !seen_tags.insert(tag.to_owned()) {
        return None;
    }
    let body = item.get("body").and_then(Value::as_str).unwrap_or_default();
    let is_html = item
        .get("body_format")
        .and_then(Value::as_str)
        .is_some_and(|f| f == "html");
    let notes = if is_html {
        html_to_markdown(body)
    } else {
        body.to_owned()
    };
    let published_at = item
        .get("published_at")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let api_pre = item
        .get("prerelease")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(build_release_info(
        tag.to_owned(),
        notes,
        published_at,
        api_pre,
    ))
}

fn build_release_info(
    tag: String,
    release_notes: String,
    published_at: String,
    api_prerelease: bool,
) -> ReleaseInfo {
    let version = normalize_tag_to_version(&tag);
    let parsed_pre =
        try_parse_release_version(&tag).is_some_and(|p| !p.version.prerelease.is_empty());
    ReleaseInfo {
        version,
        release_tag: tag,
        download_url: String::new(),
        manifest_url: String::new(),
        manifest_signature_url: String::new(),
        installer_name: String::new(),
        release_notes,
        published_at,
        is_newer_version: false,
        is_prerelease: api_prerelease || parsed_pre,
    }
}

/// Strips leading `'v'` / `'V'` when followed by an ASCII digit (`v99.4.0` -> `99.4.0`).
#[must_use]
pub fn normalize_tag_to_version(tag: &str) -> String {
    let b = tag.as_bytes();
    if b.len() > 1 && (b[0] == b'v' || b[0] == b'V') && b[1].is_ascii_digit() {
        tag[1..].to_owned()
    } else {
        tag.to_owned()
    }
}

/// Selects the preferred installer asset (`SelfContained` > `Setup`) and matching `.sha256` asset.
#[must_use]
pub fn select_release_assets(
    assets: &[ReleaseAsset],
) -> (Option<ReleaseAsset>, Option<ReleaseAsset>) {
    let installer = assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(SELF_CONTAINED_SETUP_NAME))
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(SETUP_NAME))
        })
        .cloned();
    let checksum = installer.as_ref().and_then(|inst| {
        let target = format!("{}.sha256", inst.name);
        assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&target))
            .cloned()
    });
    (installer, checksum)
}

/// Converts GitHub release HTML fragments to clean Markdown using streaming `quick-xml`.
#[must_use]
pub fn html_to_markdown(html: &str) -> String {
    let mut reader = Reader::from_str(html);
    reader.config_mut().check_end_names = false;
    reader.config_mut().trim_text(false);

    let mut md = HtmlMdState::new(html.len());
    loop {
        match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(Event::Start(e)) => md.on_start(&e, false),
            Ok(Event::Empty(e)) => md.on_start(&e, true),
            Ok(Event::End(e)) => md.on_end(&e),
            Ok(Event::Text(e)) => {
                if let Ok(t) = e.decode() {
                    md.push_text(&t);
                }
            }
            Ok(Event::CData(e)) => {
                if let Ok(t) = e.decode() {
                    md.push_text(&t);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Ok(name) = e.decode() {
                    let decoded = decode_html_entity(&name);
                    md.push_text(&decoded);
                }
            }
            Ok(_) => {}
        }
    }
    md.finish()
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum TablePhase {
    Outside,
    InTable,
    InCell,
}

struct HtmlMdState {
    out: String,
    skip_depth: usize,
    in_pre: bool,
    in_code: bool,
    blockquote_depth: usize,
    list_stack: Vec<Option<usize>>,
    link_href: Option<String>,
    link_text_start: Option<usize>,
    table_phase: TablePhase,
    cell_buf: String,
    current_row: Vec<String>,
    table_rows: Vec<Vec<String>>,
}

impl HtmlMdState {
    fn new(cap: usize) -> Self {
        Self {
            out: String::with_capacity(cap),
            skip_depth: 0,
            in_pre: false,
            in_code: false,
            blockquote_depth: 0,
            list_stack: Vec::new(),
            link_href: None,
            link_text_start: None,
            table_phase: TablePhase::Outside,
            cell_buf: String::new(),
            current_row: Vec::new(),
            table_rows: Vec::new(),
        }
    }

    fn target(&mut self) -> &mut String {
        if self.table_phase == TablePhase::InCell {
            &mut self.cell_buf
        } else {
            &mut self.out
        }
    }

    fn on_start(&mut self, e: &BytesStart<'_>, is_empty: bool) {
        let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
        if self.skip_depth > 0 {
            if !is_empty && !is_html_void_tag(&name) {
                self.skip_depth += 1;
            }
            return;
        }
        if name == "script" || name == "style" || (name == "a" && has_class_token(e, "anchor")) {
            if !is_empty {
                self.skip_depth = 1;
            }
            return;
        }
        self.handle_open_tag(&name, e);
    }

    fn handle_open_tag(&mut self, name: &str, e: &BytesStart<'_>) {
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.ensure_blank_line();
                let level = usize::from(name.as_bytes()[1] - b'0');
                for _ in 0..level {
                    self.out.push('#');
                }
                self.out.push(' ');
            }
            "p" => self.handle_open_paragraph(),
            "br" => self.target().push('\n'),
            "hr" => {
                self.ensure_blank_line();
                self.out.push_str("---\n\n");
            }
            "strong" | "b" => self.target().push_str("**"),
            "em" | "i" => self.target().push('*'),
            "pre" => {
                self.ensure_blank_line();
                self.in_pre = true;
                self.out.push_str("```\n");
            }
            "code" if !self.in_pre => {
                self.in_code = true;
                self.target().push('`');
            }
            _ => self.handle_block_or_link_tag(name, e),
        }
    }

    fn handle_open_paragraph(&mut self) {
        if self.table_phase != TablePhase::Outside {
            return;
        }
        if self.blockquote_depth > 0 {
            if !self.out.ends_with("> ") {
                self.ensure_newline();
                self.out.push_str("> ");
            }
            return;
        }
        self.ensure_blank_line();
    }

    fn handle_block_or_link_tag(&mut self, name: &str, e: &BytesStart<'_>) {
        match name {
            "ul" => {
                self.ensure_newline();
                self.list_stack.push(None);
            }
            "ol" => {
                self.ensure_newline();
                self.list_stack.push(Some(1));
            }
            "li" => self.push_list_item_prefix(),
            "blockquote" => {
                self.ensure_blank_line();
                self.blockquote_depth += 1;
                self.out.push_str("> ");
            }
            "input" => self.handle_input_tag(e),
            "a" => {
                let safe_href = attr_value(e, b"href")
                    .map(|h| h.trim().to_owned())
                    .filter(|h| is_safe_markdown_href(h));
                if let Some(href) = safe_href {
                    self.link_href = Some(href);
                    self.link_text_start = Some(self.target().len());
                    self.target().push('[');
                } else {
                    self.link_href = None;
                    self.link_text_start = None;
                }
            }
            "table" | "tr" | "th" | "td" => self.handle_open_table_tag(name),
            _ => {}
        }
    }

    fn handle_open_table_tag(&mut self, name: &str) {
        match name {
            "table" => {
                self.ensure_blank_line();
                self.table_phase = TablePhase::InTable;
                self.table_rows.clear();
            }
            "tr" if self.table_phase != TablePhase::Outside => {
                self.current_row.clear();
            }
            "th" | "td" if self.table_phase != TablePhase::Outside => {
                self.table_phase = TablePhase::InCell;
                self.cell_buf.clear();
            }
            _ => {}
        }
    }

    fn push_list_item_prefix(&mut self) {
        self.ensure_newline();
        match self.list_stack.last_mut() {
            Some(Some(idx)) => {
                let _ = write!(self.out, "{idx}. ");
                *idx += 1;
            }
            _ => self.out.push_str("- "),
        }
    }

    fn handle_input_tag(&mut self, e: &BytesStart<'_>) {
        if has_attr_value(e, b"type", b"checkbox") {
            if has_attr(e, b"checked") {
                self.out.push_str("[x] ");
            } else {
                self.out.push_str("[ ] ");
            }
        }
    }

    fn on_end(&mut self, e: &quick_xml::events::BytesEnd<'_>) {
        if self.skip_depth > 0 {
            self.skip_depth -= 1;
            return;
        }
        let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
        match name.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.ensure_blank_line(),
            "p" => self.handle_close_paragraph(),
            "blockquote" => {
                self.blockquote_depth = self.blockquote_depth.saturating_sub(1);
                self.ensure_blank_line();
            }
            "strong" | "b" => self.target().push_str("**"),
            "em" | "i" => self.target().push('*'),
            "pre" => {
                self.in_pre = false;
                self.ensure_newline();
                self.out.push_str("```\n\n");
            }
            "code" if self.in_code => {
                self.in_code = false;
                self.target().push('`');
            }
            "ul" | "ol" => {
                self.list_stack.pop();
                self.ensure_blank_line();
            }
            "li" => self.ensure_newline(),
            "a" => self.handle_close_link(),
            "th" | "td" | "tr" | "table" => self.handle_close_table_tag(&name),
            _ => {}
        }
    }

    fn handle_close_link(&mut self) {
        if self.link_text_start.take().is_some()
            && let Some(href) = self.link_href.take().filter(|h| is_safe_markdown_href(h))
        {
            let target = self.target();
            target.push_str("](");
            target.push_str(&href);
            target.push(')');
        }
    }

    fn handle_close_paragraph(&mut self) {
        if self.table_phase != TablePhase::Outside {
            return;
        }
        if self.blockquote_depth > 0 {
            self.ensure_newline();
        } else {
            self.ensure_blank_line();
        }
    }

    fn handle_close_table_tag(&mut self, name: &str) {
        if self.table_phase == TablePhase::Outside {
            return;
        }
        match name {
            "th" | "td" if self.table_phase == TablePhase::InCell => {
                self.table_phase = TablePhase::InTable;
                let cleaned = self.cell_buf.trim().replace('|', "\\|").replace('\n', " ");
                self.current_row.push(cleaned);
                self.cell_buf.clear();
            }
            "tr" if !self.current_row.is_empty() => {
                let row = std::mem::take(&mut self.current_row);
                self.table_rows.push(row);
            }
            "table" => {
                self.flush_table();
                self.table_phase = TablePhase::Outside;
            }
            _ => {}
        }
    }

    fn flush_table(&mut self) {
        let rows = std::mem::take(&mut self.table_rows);
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if cols == 0 {
            return;
        }
        self.ensure_blank_line();
        let mut iter = rows.into_iter();
        if let Some(header) = iter.next() {
            write_table_row(&mut self.out, &header, cols);
            write_table_separator(&mut self.out, cols);
        }
        for row in iter {
            write_table_row(&mut self.out, &row, cols);
        }
        self.ensure_blank_line();
    }

    fn push_text(&mut self, text: &str) {
        if self.skip_depth > 0 || self.table_phase == TablePhase::InTable {
            return;
        }
        if self.in_pre {
            self.target().push_str(text);
            return;
        }
        let target = self.target();
        let mut prev_ws = target.is_empty()
            || target.ends_with('\n')
            || target.ends_with(' ')
            || target.ends_with('[');
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !prev_ws {
                    target.push(' ');
                    prev_ws = true;
                }
            } else {
                target.push(ch);
                prev_ws = false;
            }
        }
    }

    fn ensure_newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn ensure_blank_line(&mut self) {
        if self.out.is_empty() {
            return;
        }
        if !self.out.ends_with('\n') {
            self.out.push_str("\n\n");
        } else if !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn finish(self) -> String {
        self.out.trim().to_owned()
    }
}

fn write_table_row(out: &mut String, cells: &[String], cols: usize) {
    out.push('|');
    for idx in 0..cols {
        out.push(' ');
        if let Some(cell) = cells.get(idx) {
            out.push_str(cell);
        }
        out.push_str(" |");
    }
    out.push('\n');
}

fn write_table_separator(out: &mut String, cols: usize) {
    out.push('|');
    for _ in 0..cols {
        out.push_str(" --- |");
    }
    out.push('\n');
}

fn is_html_void_tag(name: &str) -> bool {
    matches!(name, "br" | "hr" | "img" | "input" | "meta" | "link")
}

enum HtmlAttrValue<'a> {
    Valueless,
    Value(&'a [u8]),
}

fn has_attr(e: &BytesStart<'_>, key: &[u8]) -> bool {
    find_html_attr(e.attributes_raw(), key).is_some()
}

fn has_attr_value(e: &BytesStart<'_>, key: &[u8], val: &[u8]) -> bool {
    matches!(
        find_html_attr(e.attributes_raw(), key),
        Some(HtmlAttrValue::Value(v)) if v.eq_ignore_ascii_case(val)
    )
}

fn has_class_token(e: &BytesStart<'_>, token: &str) -> bool {
    attr_value(e, b"class").is_some_and(|v| v.split_whitespace().any(|c| c == token))
}

fn attr_value(e: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref().eq_ignore_ascii_case(key))
        .and_then(|a| {
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(std::borrow::Cow::into_owned)
        })
        .or_else(|| match find_html_attr(e.attributes_raw(), key) {
            Some(HtmlAttrValue::Value(v)) => Some(String::from_utf8_lossy(v).into_owned()),
            _ => None,
        })
}

fn find_html_attr<'a>(mut raw: &'a [u8], key: &[u8]) -> Option<HtmlAttrValue<'a>> {
    while let Some((name, val)) = next_html_attr(&mut raw) {
        if name.eq_ignore_ascii_case(key) {
            return Some(val);
        }
    }
    None
}

fn next_html_attr<'a>(bytes: &mut &'a [u8]) -> Option<(&'a [u8], HtmlAttrValue<'a>)> {
    trim_attr_separators(bytes);
    if bytes.is_empty() || bytes[0] == b'>' {
        return None;
    }
    let name_end = bytes
        .iter()
        .position(|b| b.is_ascii_whitespace() || matches!(b, b'=' | b'/' | b'>'))
        .unwrap_or(bytes.len());
    let (name, rest) = bytes.split_at(name_end);
    *bytes = trim_ascii_ws(rest);
    if !bytes.starts_with(b"=") {
        return Some((name, HtmlAttrValue::Valueless));
    }
    *bytes = trim_ascii_ws(&bytes[1..]);
    Some((name, HtmlAttrValue::Value(take_html_attr_value(bytes))))
}

fn is_safe_markdown_href(href: &str) -> bool {
    let trimmed = href.trim();
    trimmed.len() > 8
        && trimmed.as_bytes()[..8].eq_ignore_ascii_case(b"https://")
        && !matches!(trimmed.as_bytes().get(8), Some(b'/' | b'?' | b'#'))
        && !trimmed.bytes().any(|b| {
            b.is_ascii_control()
                || b.is_ascii_whitespace()
                || matches!(b, b'(' | b')' | b'<' | b'>')
        })
}

fn trim_ascii_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = bytes.split_first() {
        if !b.is_ascii_whitespace() {
            break;
        }
        bytes = rest;
    }
    bytes
}

fn trim_attr_separators(bytes: &mut &[u8]) {
    while let Some((&b, rest)) = bytes.split_first() {
        if !(b.is_ascii_whitespace() || b == b'/') {
            break;
        }
        *bytes = rest;
    }
}

fn take_html_attr_value<'a>(bytes: &mut &'a [u8]) -> &'a [u8] {
    if let Some((&q @ (b'"' | b'\''), rest)) = bytes.split_first() {
        let end = rest.iter().position(|&b| b == q).unwrap_or(rest.len());
        let val = &rest[..end];
        *bytes = rest.get(end + 1..).unwrap_or(&[]);
        return val;
    }
    let end = bytes
        .iter()
        .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
        .unwrap_or(bytes.len());
    let (val, rest) = bytes.split_at(end);
    *bytes = rest;
    val
}

const HTML_ENTITIES: &[(&str, &str)] = &[
    ("mdash", "—"),
    ("ndash", "–"),
    ("rsquo", "’"),
    ("lsquo", "‘"),
    ("rdquo", "”"),
    ("ldquo", "“"),
    ("hellip", "…"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("bull", "•"),
    ("middot", "·"),
    ("rarr", "→"),
    ("larr", "←"),
    ("uarr", "↑"),
    ("darr", "↓"),
    ("harr", "↔"),
    ("times", "×"),
    ("divide", "÷"),
    ("minus", "−"),
    ("plusmn", "±"),
    ("le", "≤"),
    ("ge", "≥"),
    ("ne", "≠"),
    ("deg", "°"),
    ("euro", "€"),
    ("pound", "£"),
    ("yen", "¥"),
    ("sect", "§"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("ensp", " "),
    ("emsp", " "),
    ("thinsp", " "),
    ("shy", ""),
];

fn decode_html_entity(name: &str) -> String {
    if let Ok(xml) = decode_xml_entity(name) {
        return xml;
    }
    if let Some((_, val)) = HTML_ENTITIES.iter().find(|&&(k, _)| k == name) {
        return (*val).to_owned();
    }
    format!("&{name};")
}

fn decode_xml_entity(name: &str) -> Result<String, VnCoreError> {
    match name {
        "amp" => Ok("&".to_owned()),
        "lt" => Ok("<".to_owned()),
        "gt" => Ok(">".to_owned()),
        "quot" => Ok("\"".to_owned()),
        "apos" => Ok("'".to_owned()),
        "nbsp" => Ok(" ".to_owned()),
        _ if name.starts_with("#x") || name.starts_with("#X") => {
            u32::from_str_radix(&name[2..], 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .ok_or_else(|| VnCoreError::Failure(format!("invalid hex entity &{name};")))
        }
        _ if name.starts_with('#') => name[1..]
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string())
            .ok_or_else(|| VnCoreError::Failure(format!("invalid decimal entity &{name};"))),
        _ => Err(VnCoreError::Failure(format!(
            "prohibited or unknown XML entity &{name};"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn atom_parser_rejects_dtd_and_invalid_sizes() {
        let dtd = br#"<!DOCTYPE feed [<!ENTITY x "y">]><feed></feed>"#;
        assert!(parse_atom_feed(dtd).is_err());
        assert!(parse_atom_feed(b"").is_err());
    }

    #[test]
    fn atom_parser_rejects_malformed_whitespace_and_unclosed_xml() {
        for bad in [
            "<feed><entry><id>unclosed",
            "",
            "   \r\n\t  ",
            "{{{not-xml-garbage!@#$",
            "<?xml version=\"1.0\"?><!DOCTYPE feed [<!ENTITY xxe \"boom\">]><feed/>",
            "<feed><entry><id>1</id><updated>2</updated></entry>",
            "<feed/>trailing",
            "<feed/><feed/>",
        ] {
            assert!(
                parse_atom_feed(bad.as_bytes()).is_err(),
                "expected err for {bad:?}"
            );
        }
        assert_eq!(parse_atom_feed_to_json(b"<feed/>").unwrap(), "[]");
    }

    #[test]
    fn atom_parser_skips_partial_entries_and_keeps_valid_ones() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom">
          <entry><updated>2026-10-30T10:00:00Z</updated><content type="html">missing id</content></entry>
          <entry><id>tag:github.com,2008:Repo/100/v2.1.0</id><content>missing updated</content></entry>
          <entry><id>tag:github.com,2008:Repo/100/</id><updated>2026-10-30T11:00:00Z</updated></entry>
          <entry><id>tag:github.com,2008:Repo/100/v2.2.2</id><updated>2026-10-31T12:00:00Z</updated><content type="html">&lt;p&gt;ok&lt;/p&gt;</content></entry>
        </feed>"#;
        let entries = parse_atom_feed(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].tag_name, "v2.2.2");
        assert_eq!(entries[0].body, "<p>ok</p>");
    }

    #[test]
    fn html_to_markdown_strips_scripts_styles_anchors_and_maps_checkboxes() {
        let html = r##"<h3><a class="anchor" href="#whats-new">#</a>What's New</h3><script>alert(1)</script><style>body{color:red}</style><ul><li><input type="checkbox" checked="checked" />Signed manifest check</li><li><input type="checkbox" />Pending item</li></ul><p>Line 1&amp;Line 2 "quoted" \ slash</p>"##;
        let md = html_to_markdown(html);
        assert!(md.contains("[x] Signed manifest check"));
        assert!(md.contains("[ ] Pending item"));
        assert!(!md.contains("alert(1)"));
        assert!(!md.contains("color:red"));
        assert!(md.contains("Line 1&Line 2 \"quoted\" \\ slash"));
    }

    #[test]
    fn html_to_markdown_decodes_common_html_entities_and_preserves_unknown() {
        let html = "<p>V&#8209;Notch &mdash; fast &ndash; clean &lsquo;a&rsquo; &ldquo;b&rdquo;&hellip; &copy; 2026 &rarr; &bull; &unknownent;</p>";
        let md = html_to_markdown(html);
        assert!(
            md.contains("V\u{2011}Notch — fast – clean ‘a’ “b”… © 2026 → • &unknownent;"),
            "got: {md}"
        );
    }

    #[test]
    fn html_to_markdown_parses_valueless_html5_checkbox_attributes() {
        let html = r#"
          <h2>Stable Release</h2>
          <p>Open <strong>Settings</strong> &amp; choose <code>Translate</code>.</p>
          <ol><li>Read <a href="https://example.com/notes">release notes</a></li></ol>
          <ul><li><input type="checkbox" disabled checked>Ready</li><li><input type="checkbox" disabled>Pending</li><li><input checked type="checkbox">Done</li></ul>
          <blockquote><p>Keep this setting.</p></blockquote>
          <pre><code>example()</code></pre>
          <table><thead><tr><th>Version</th></tr></thead><tbody><tr><td>2.4</td></tr></tbody></table>
        "#;
        let md = html_to_markdown(html);
        assert!(md.contains("[x] Ready"), "got: {md}");
        assert!(md.contains("[ ] Pending"), "got: {md}");
        assert!(md.contains("[x] Done"), "got: {md}");
        assert!(md.contains("\n\n> Keep this setting.\n\n"), "got: {md}");
        assert!(md.contains("```\nexample()\n```"), "got: {md}");
        assert!(md.contains("| Version |\n| --- |\n| 2.4 |"), "got: {md}");
        assert!(
            md.contains("[release notes](https://example.com/notes)"),
            "got: {md}"
        );
    }

    #[test]
    fn html_to_markdown_strips_unsafe_and_non_https_link_schemes() {
        let html = r##"<p><a href="https://github.com/w0otdev/V-Notch">safe</a> <a href="javascript:alert(1)">js</a> <a href="file:///C:/Windows/win.ini">file</a> <a href="data:text/html,hi">data</a> <a href="http://example.com">http</a> <a href="#anchor">hash</a></p>"##;
        let md = html_to_markdown(html);
        assert!(
            md.contains("[safe](https://github.com/w0otdev/V-Notch)"),
            "got: {md}"
        );
        assert!(!md.contains("javascript:"), "got: {md}");
        assert!(!md.contains("file://"), "got: {md}");
        assert!(!md.contains("data:"), "got: {md}");
        assert!(!md.contains("http://example.com"), "got: {md}");
        assert!(!md.contains("#anchor"), "got: {md}");
        assert!(md.contains("js file data http hash"), "got: {md}");
    }

    fn miri_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_config())]

        #[test]
        fn parse_atom_and_html_never_panic_on_arbitrary_utf8(s in "\\PC{0,128}") {
            let _ = parse_atom_feed(s.as_bytes());
            let _ = html_to_markdown(&s);
        }
    }
}
