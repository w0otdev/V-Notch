//! Card presentation metadata, size units, file badges, glyphs, and age buckets.

use super::model::{
    CardPresentation, ClipboardEntry, ClipboardKind, FileVisualStyle, SizeUnit, TrayIconKind,
};

const TICKS_PER_MINUTE: i64 = 600_000_000;
const TICKS_PER_HOUR: i64 = 36_000_000_000;
const TICKS_PER_DAY: i64 = 864_000_000_000;

/// Computes `(age_bucket, age_value)` matching `vn_clipboard_card_compute_age_bucket`.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Age buckets represent minute/hour/day deltas within i32 range"
)]
pub const fn compute_age_bucket(now_utc_ticks: i64, copied_utc_ticks: i64) -> (i32, i32) {
    let delta = now_utc_ticks.saturating_sub(copied_utc_ticks);
    if delta < TICKS_PER_MINUTE {
        (0, 0)
    } else if delta < TICKS_PER_HOUR {
        (1, (delta / TICKS_PER_MINUTE) as i32)
    } else if delta < TICKS_PER_DAY {
        (2, (delta / TICKS_PER_HOUR) as i32)
    } else {
        (3, (delta / TICKS_PER_DAY) as i32)
    }
}

/// Computes the byte-size display unit matching `ClipboardCardViewModel.FormatSize`.
#[must_use]
pub const fn compute_size_unit(byte_size: i64) -> SizeUnit {
    if byte_size < 1024 {
        SizeUnit::Bytes
    } else if byte_size < 1024 * 1024 {
        SizeUnit::Kb
    } else {
        SizeUnit::Mb
    }
}

/// Input parameters for [`compute_presentation_from_fields`].
#[derive(Debug, Clone, Copy)]
pub struct CardPresentationInput<'a> {
    /// Entry clipboard kind.
    pub kind: ClipboardKind,
    /// Attached file count.
    pub file_count: i32,
    /// Lowercase primary file extension.
    pub primary_extension: &'a str,
    /// Payload size in bytes.
    pub byte_size: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
    /// Capture UTC ticks.
    pub copied_utc_ticks: i64,
}

/// Computes [`CardPresentation`] for an entry snapshot at `now_utc_ticks`.
#[must_use]
pub fn compute_card_presentation(entry: &ClipboardEntry, now_utc_ticks: i64) -> CardPresentation {
    compute_presentation_from_fields(CardPresentationInput {
        kind: entry.kind,
        file_count: entry.file_count,
        primary_extension: &entry.primary_extension,
        byte_size: entry.byte_size,
        now_utc_ticks,
        copied_utc_ticks: entry.copied_utc.0,
    })
}

/// Computes [`CardPresentation`] from raw card fields.
#[must_use]
pub fn compute_presentation_from_fields(input: CardPresentationInput<'_>) -> CardPresentation {
    let (age_bucket, age_value) = compute_age_bucket(input.now_utc_ticks, input.copied_utc_ticks);
    let size_unit = compute_size_unit(input.byte_size);
    let file_extension = if matches!(input.kind, ClipboardKind::File | ClipboardKind::Code)
        && input.file_count == 1
    {
        input.primary_extension.to_lowercase()
    } else {
        String::new()
    };
    let file_type_tag = compute_file_type_tag(input.kind, input.file_count, &file_extension);
    let file_visual_style = classify_file_visual_style(&file_extension, input.kind);
    let (accent_argb, badge_argb) = style_colors(file_visual_style);
    let glyph_utf16 = compute_glyph(input.kind, &file_extension);
    let icon_kind = compute_icon_kind(input.kind);

    CardPresentation {
        age_bucket,
        age_value,
        size_unit,
        file_visual_style,
        icon_kind,
        accent_argb,
        badge_argb,
        glyph_utf16,
        file_extension,
        file_type_tag,
    }
}

fn compute_file_type_tag(kind: ClipboardKind, file_count: i32, ext: &str) -> String {
    if file_count > 1 {
        return String::new();
    }
    if ext.is_empty() {
        return if kind == ClipboardKind::Code {
            "CODE".to_owned()
        } else {
            "FILE".to_owned()
        };
    }
    let clean = ext.trim_start_matches('.');
    clean.chars().take(5).collect::<String>().to_uppercase()
}

/// Maps normalized lowercase extension + kind to [`FileVisualStyle`].
#[must_use]
pub fn classify_file_visual_style(ext: &str, kind: ClipboardKind) -> FileVisualStyle {
    if kind == ClipboardKind::Code {
        return FileVisualStyle::Code;
    }
    match ext {
        ".zip" | ".rar" | ".7z" | ".tar" | ".gz" | ".bz2" => FileVisualStyle::Archive,
        ".pdf" => FileVisualStyle::Pdf,
        ".doc" | ".docx" | ".rtf" | ".odt" | ".txt" | ".md" => FileVisualStyle::Document,
        ".xls" | ".xlsx" | ".csv" | ".tsv" => FileVisualStyle::Spreadsheet,
        ".ppt" | ".pptx" | ".key" => FileVisualStyle::Presentation,
        ".cs" | ".js" | ".ts" | ".py" | ".cpp" | ".c" | ".h" | ".json" | ".xml" | ".html"
        | ".css" | ".sql" => FileVisualStyle::Code,
        ".mp3" | ".wav" | ".flac" | ".m4a" | ".aac" | ".ogg" => FileVisualStyle::Audio,
        ".mp4" | ".mkv" | ".mov" | ".avi" | ".wmv" | ".webm" => FileVisualStyle::Video,
        _ => FileVisualStyle::Default,
    }
}

/// Returns `(accent_argb, badge_argb)` for [`FileVisualStyle`].
#[must_use]
pub const fn style_colors(style: FileVisualStyle) -> (u32, u32) {
    match style {
        FileVisualStyle::Code => (0xFF64_D2FF, 0x2864_D2FF),
        FileVisualStyle::Archive => (0xFFFF_9F0A, 0x28FF_9F0A),
        FileVisualStyle::Pdf => (0xFFFF_453A, 0x28FF_453A),
        FileVisualStyle::Document => (0xFF0A_84FF, 0x280A_84FF),
        FileVisualStyle::Spreadsheet => (0xFF30_D158, 0x2830_D158),
        FileVisualStyle::Presentation => (0xFFFF_6961, 0x28FF_6961),
        FileVisualStyle::Audio => (0xFFBF_5AF2, 0x28BF_5AF2),
        FileVisualStyle::Video => (0xFF5E_5CE6, 0x285E_5CE6),
        FileVisualStyle::Default => (0xFF8E_8E93, 0x1EFF_FFFF),
    }
}

/// Computes the Segoe Fluent icon UTF-16 codepoint for a card.
#[must_use]
pub fn compute_glyph(kind: ClipboardKind, ext: &str) -> u16 {
    match kind {
        ClipboardKind::Image => 0xEB9F,
        ClipboardKind::Link => 0xE71B,
        ClipboardKind::File => match ext {
            ".zip" | ".rar" | ".7z" | ".tar" | ".gz" => 0xF012,
            ".pdf" => 0xEA90,
            ".mp3" | ".wav" | ".flac" | ".m4a" => 0xEC4F,
            ".mp4" | ".mkv" | ".mov" | ".avi" => 0xE714,
            _ => 0xE8A5,
        },
        ClipboardKind::Code => 0xE943,
        ClipboardKind::Color => 0xE790,
        ClipboardKind::Text => 0xE8A4,
    }
}

/// Maps [`ClipboardKind`] to [`TrayIconKind`].
#[must_use]
pub const fn compute_icon_kind(kind: ClipboardKind) -> TrayIconKind {
    match kind {
        ClipboardKind::Image => TrayIconKind::Images,
        ClipboardKind::Link => TrayIconKind::Links,
        ClipboardKind::File => TrayIconKind::Files,
        ClipboardKind::Color => TrayIconKind::Colors,
        ClipboardKind::Code => TrayIconKind::Code,
        ClipboardKind::Text => TrayIconKind::Text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_bucket_and_presentation_match_viewmodel_rules() {
        assert_eq!(compute_age_bucket(1_000_000_000, 1_000_000_000), (0, 0));
        assert_eq!(compute_age_bucket(1_200_000_000, 0), (1, 2));
        assert_eq!(compute_age_bucket(72_000_000_000, 0), (2, 2));
        assert_eq!(compute_age_bucket(1_728_000_000_000, 0), (3, 2));

        let p = compute_presentation_from_fields(CardPresentationInput {
            kind: ClipboardKind::File,
            file_count: 1,
            primary_extension: ".PDF",
            byte_size: 2048,
            now_utc_ticks: 1_200_000_000,
            copied_utc_ticks: 0,
        });
        assert_eq!(p.file_extension, ".pdf");
        assert_eq!(p.file_type_tag, "PDF");
        assert_eq!(p.file_visual_style, FileVisualStyle::Pdf);
        assert_eq!(p.accent_argb, 0xFFFF_453A);
        assert_eq!(p.badge_argb, 0x28FF_453A);
        assert_eq!(p.glyph_utf16, 0xEA90);
        assert_eq!(p.size_unit, SizeUnit::Kb);
    }
}
