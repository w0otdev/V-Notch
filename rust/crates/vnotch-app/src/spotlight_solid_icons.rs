//! Vector solid icons from `SpotlightSolidIcons.cs` with cached 4x4 AA alpha masks.
use crate::canvas::{Canvas, Color, WHITE, layout_count, pixel_bound};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::f64::consts::TAU;
use std::sync::{Arc, OnceLock};
use vnotch_core::foundation::math::{
    MorphComputeInput, MorphSampleInput, morph_compute_points, morph_sample_contour,
};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::spotlight::{
    AiProvider, SpotlightResultKind, SpotlightSearchItem, find_system_entry_by_target,
    get_extension,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SolidIcon {
    Settings,
    Restart,
    Power,
    Lock,
    SignOut,
    Moon,
    Trash,
    File,
    CodeFile,
    TextFile,
    ArchiveFile,
    PdfFile,
    ImageFile,
    AudioFile,
    VideoFile,
    Folder,
    Application,
    Calculator,
}

const PATH_SETTINGS: &str = "M18.929 9.130 L21.848 10.264 L21.848 13.736 L18.929 14.870 L18.929 14.870 L20.192 17.736 L17.736 20.192 L14.870 18.929 L14.870 18.929 L13.736 21.848 L10.264 21.848 L9.130 18.929 L9.130 18.929 L6.264 20.192 L3.808 17.736 L5.071 14.870 L5.071 14.870 L2.152 13.736 L2.152 10.264 L5.071 9.130 L5.071 9.130 L3.808 6.264 L6.264 3.808 L9.130 5.071 L9.130 5.071 L10.264 2.152 L13.736 2.152 L14.870 5.071 L14.870 5.071 L17.736 3.808 L20.192 6.264 L18.929 9.130 Z M12 8 A4 4 0 1 0 12 16 A4 4 0 1 0 12 8 Z";
const PATH_RESTART: &str = "M4 4 L4 9 L9 9 L7.2 7.2 A7 7 0 1 1 5 12 L2 12 A10 10 0 1 0 5.1 5.1 Z";
const PATH_POWER: &str =
    "M10.5 2 L13.5 2 L13.5 12 L10.5 12 Z M6 4 L8 6.5 A7 7 0 1 0 16 6.5 L18 4 A10 10 0 1 1 6 4 Z";
const PATH_LOCK: &str = "M7 10 L7 7 A5 5 0 0 1 17 7 L17 10 L19 10 Q20 10 20 11 L20 21 Q20 22 19 22 L5 22 Q4 22 4 21 L4 11 Q4 10 5 10 Z M10 10 L14 10 L14 7 A2 2 0 0 0 10 7 Z M11 14 L11 18 L13 18 L13 14 Z";
const PATH_SIGN_OUT: &str = "M3 2 L12 2 L12 5 L6 5 L6 19 L12 19 L12 22 L3 22 Z M15 6 L22 12 L15 18 L15 14 L9 14 L9 10 L15 10 Z";
const PATH_MOON: &str = "M14 2 A10 10 0 1 0 22 16 A9 9 0 0 1 14 2 Z";
const PATH_TRASH: &str = "M8 2 L16 2 L17 5 L21 5 L21 8 L3 8 L3 5 L7 5 Z M5 10 L19 10 L18 21 Q18 22 16 22 L8 22 Q6 22 6 21 Z";

// Phosphor Icons (MIT), pinned sources and attribution in docs/THIRD_PARTY_NOTICES.md.
const PATH_FILE: &str = "F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM152,88V44l44,44Z";
const PATH_CODE_FILE: &str = "F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34Zm-104,88a8,8,0,0,1-11.32,11.32l-24-24a8,8,0,0,1,0-11.32l24-24a8,8,0,0,1,11.32,11.32L91.31,152Zm72-12.68-24,24a8,8,0,0,1-11.32-11.32L164.69,152l-18.35-18.34a8,8,0,0,1,11.32-11.32l24,24A8,8,0,0,1,181.66,157.66ZM152,88V44l44,44Z";
const PATH_TEXT_FILE: &str = "F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM160,176H96a8,8,0,0,1,0-16h64a8,8,0,0,1,0,16Zm0-32H96a8,8,0,0,1,0-16h64a8,8,0,0,1,0,16Zm-8-56V44l44,44Z";
const PATH_ARCHIVE_FILE: &str = "F1 M184,144H168a8,8,0,0,0-8,8v55.73a8.17,8.17,0,0,0,7.47,8.25,8,8,0,0,0,8.53-8v-8h7.4c15.24,0,28.14-11.92,28.59-27.15A28,28,0,0,0,184,144Zm-.35,40H176V160h8A12,12,0,0,1,196,173.16,12.25,12.25,0,0,1,183.65,184ZM136,152v55.73a8.17,8.17,0,0,1-7.47,8.25,8,8,0,0,1-8.53-8V152.27a8.17,8.17,0,0,1,7.47-8.25A8,8,0,0,1,136,152ZM96,208.53A8.17,8.17,0,0,1,87.73,216H56.23a8.27,8.27,0,0,1-6-2.5A8,8,0,0,1,49.05,204l25.16-44H56.27A8.17,8.17,0,0,1,48,152.53,8,8,0,0,1,56,144H87.77a8.27,8.27,0,0,1,6,2.5A8,8,0,0,1,95,156L69.79,200H88A8,8,0,0,1,96,208.53ZM213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v76a4,4,0,0,0,4,4H212a4,4,0,0,0,4-4V88A8,8,0,0,0,213.66,82.34ZM152,88V44l44,44Z";
const PATH_PDF_FILE: &str = "F1 M44,120H212a4,4,0,0,0,4-4V88a8,8,0,0,0-2.34-5.66l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v76A4,4,0,0,0,44,120ZM152,44l44,44H152Zm72,108.53a8.18,8.18,0,0,1-8.25,7.47H192v16h15.73a8.17,8.17,0,0,1,8.25,7.47,8,8,0,0,1-8,8.53H192v15.73a8.17,8.17,0,0,1-7.47,8.25,8,8,0,0,1-8.53-8V152a8,8,0,0,1,8-8h32A8,8,0,0,1,224,152.53ZM64,144H48a8,8,0,0,0-8,8v55.73A8.17,8.17,0,0,0,47.47,216,8,8,0,0,0,56,208v-8h7.4c15.24,0,28.14-11.92,28.59-27.15A28,28,0,0,0,64,144Zm-.35,40H56V160h8a12,12,0,0,1,12,13.16A12.25,12.25,0,0,1,63.65,184ZM128,144H112a8,8,0,0,0-8,8v56a8,8,0,0,0,8,8h15.32c19.66,0,36.21-15.48,36.67-35.13A36,36,0,0,0,128,144Zm-.49,56H120V160h8a20,20,0,0,1,20,20.77C147.58,191.59,138.34,200,127.51,200Z";
const PATH_IMAGE_FILE: &str = "F1 M158.66,219.56A8,8,0,0,1,152,232H24a8,8,0,0,1-6.73-12.33l36-56a8,8,0,0,1,13.46,0l9.76,15.18,20.85-31.29a8,8,0,0,1,13.32,0ZM216,88V216a16,16,0,0,1-16,16h-8a8,8,0,0,1,0-16h8V96H152a8,8,0,0,1-8-8V40H56v88a8,8,0,0,1-16,0V40A16,16,0,0,1,56,24h96a8,8,0,0,1,5.66,2.34l56,56A8,8,0,0,1,216,88Zm-56-8h28.69L160,51.31Z";
const PATH_AUDIO_FILE: &str = "F1 M152,180a40.55,40.55,0,0,1-20,34.91A8,8,0,0,1,124,201.09a24.49,24.49,0,0,0,0-42.18A8,8,0,0,1,132,145.09,40.55,40.55,0,0,1,152,180ZM99.06,128.61a8,8,0,0,0-8.72,1.73L68.69,152H48a8,8,0,0,0-8,8v40a8,8,0,0,0,8,8H68.69l21.65,21.66A8,8,0,0,0,104,224V136A8,8,0,0,0,99.06,128.61ZM216,88V216a16,16,0,0,1-16,16H168a8,8,0,0,1,0-16h32V96H152a8,8,0,0,1-8-8V40H56v80a8,8,0,0,1-16,0V40A16,16,0,0,1,56,24h96a8,8,0,0,1,5.66,2.34l56,56A8,8,0,0,1,216,88Zm-56-8h28.69L160,51.31Z";
const PATH_VIDEO_FILE: &str = "F1 M213.66,82.34l-56-56A8,8,0,0,0,152,24H56A16,16,0,0,0,40,40v72a8,8,0,0,0,16,0V40h88V88a8,8,0,0,0,8,8h48V216h-8a8,8,0,0,0,0,16h8a16,16,0,0,0,16-16V88A8,8,0,0,0,213.66,82.34ZM160,51.31,188.69,80H160ZM155.88,145a8,8,0,0,0-8.12.22l-19.95,12.46A16,16,0,0,0,112,144H48a16,16,0,0,0-16,16v48a16,16,0,0,0,16,16h64a16,16,0,0,0,15.81-13.68l19.95,12.46A8,8,0,0,0,160,216V152A8,8,0,0,0,155.88,145ZM144,201.57l-16-10V176.43l16-10Z";
const PATH_FOLDER: &str = "F1 M216,72H131.31L104,44.69A15.88,15.88,0,0,0,92.69,40H40A16,16,0,0,0,24,56V200.62A15.41,15.41,0,0,0,39.39,216h177.5A15.13,15.13,0,0,0,232,200.89V88A16,16,0,0,0,216,72ZM40,56H92.69l16,16H40Z";
const PATH_APPLICATION: &str = "F1 M216,40H40A16,16,0,0,0,24,56V200a16,16,0,0,0,16,16H216a16,16,0,0,0,16-16V56A16,16,0,0,0,216,40ZM68,96A12,12,0,1,1,80,84,12,12,0,0,1,68,96Zm40,0a12,12,0,1,1,12-12A12,12,0,0,1,108,96Z";
const PATH_CALCULATOR: &str = "F1 M200,24H56A16,16,0,0,0,40,40V216a16,16,0,0,0,16,16H200a16,16,0,0,0,16-16V40A16,16,0,0,0,200,24ZM88,200a12,12,0,1,1,12-12A12,12,0,0,1,88,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,88,160Zm40,40a12,12,0,1,1,12-12A12,12,0,0,1,128,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,128,160Zm40,40a12,12,0,1,1,12-12A12,12,0,0,1,168,200Zm0-40a12,12,0,1,1,12-12A12,12,0,0,1,168,160Zm16-56a8,8,0,0,1-8,8H80a8,8,0,0,1-8-8V64a8,8,0,0,1,8-8h96a8,8,0,0,1,8,8Z";

impl SolidIcon {
    fn geometry(self) -> (&'static str, f64) {
        match self {
            Self::Settings => (PATH_SETTINGS, 24.0),
            Self::Restart => (PATH_RESTART, 24.0),
            Self::Power => (PATH_POWER, 24.0),
            Self::Lock => (PATH_LOCK, 24.0),
            Self::SignOut => (PATH_SIGN_OUT, 24.0),
            Self::Moon => (PATH_MOON, 24.0),
            Self::Trash => (PATH_TRASH, 24.0),
            Self::File => (PATH_FILE, 256.0),
            Self::CodeFile => (PATH_CODE_FILE, 256.0),
            Self::TextFile => (PATH_TEXT_FILE, 256.0),
            Self::ArchiveFile => (PATH_ARCHIVE_FILE, 256.0),
            Self::PdfFile => (PATH_PDF_FILE, 256.0),
            Self::ImageFile => (PATH_IMAGE_FILE, 256.0),
            Self::AudioFile => (PATH_AUDIO_FILE, 256.0),
            Self::VideoFile => (PATH_VIDEO_FILE, 256.0),
            Self::Folder => (PATH_FOLDER, 256.0),
            Self::Application => (PATH_APPLICATION, 256.0),
            Self::Calculator => (PATH_CALCULATOR, 256.0),
        }
    }

    pub(super) fn for_item(item: &SpotlightSearchItem) -> Option<Self> {
        match item.kind {
            SpotlightResultKind::File => Some(file_icon_for_target(&item.target)),
            SpotlightResultKind::Folder => Some(Self::Folder),
            SpotlightResultKind::Application => Some(Self::Application),
            SpotlightResultKind::Calculation => Some(Self::Calculator),
            SpotlightResultKind::Settings => Some(Self::Settings),
            SpotlightResultKind::SystemAction => system_action_icon(&item.target),
        }
    }
}

fn system_action_icon(target: &str) -> Option<SolidIcon> {
    match find_system_entry_by_target(target)?.key {
        "restart" | "advancedRestart" => Some(SolidIcon::Restart),
        "shutdown" => Some(SolidIcon::Power),
        "lock" => Some(SolidIcon::Lock),
        "signOut" => Some(SolidIcon::SignOut),
        "hibernate" => Some(SolidIcon::Moon),
        "recycleBin" => Some(SolidIcon::Trash),
        _ => None,
    }
}

fn file_icon_for_target(target: &str) -> SolidIcon {
    match get_extension(target).to_ascii_lowercase().as_str() {
        ".rs" | ".cs" | ".csx" | ".cpp" | ".c" | ".h" | ".hpp" | ".swift" | ".go" | ".py"
        | ".rb" | ".java" | ".kt" | ".js" | ".jsx" | ".ts" | ".tsx" | ".html" | ".css"
        | ".scss" | ".xaml" | ".xml" | ".json" | ".toml" | ".yaml" | ".yml" | ".sh" | ".ps1"
        | ".bat" | ".cmd" | ".sql" => SolidIcon::CodeFile,
        ".txt" | ".md" | ".log" | ".rtf" | ".doc" | ".docx" | ".odt" | ".csv" | ".xls"
        | ".xlsx" | ".ppt" | ".pptx" => SolidIcon::TextFile,
        ".zip" | ".7z" | ".rar" | ".tar" | ".gz" | ".bz2" | ".xz" => SolidIcon::ArchiveFile,
        ".pdf" => SolidIcon::PdfFile,
        ".png" | ".jpg" | ".jpeg" | ".gif" | ".webp" | ".bmp" | ".ico" | ".svg" | ".tif"
        | ".tiff" | ".heic" | ".avif" => SolidIcon::ImageFile,
        ".mp3" | ".wav" | ".flac" | ".aac" | ".m4a" | ".ogg" | ".wma" => SolidIcon::AudioFile,
        ".mp4" | ".mkv" | ".mov" | ".avi" | ".webm" | ".wmv" | ".m4v" => SolidIcon::VideoFile,
        ".exe" | ".lnk" | ".cpl" | ".msc" | ".appref-ms" => SolidIcon::Application,
        _ => SolidIcon::File,
    }
}

pub(super) fn prefer_file_type_icon(target: &str) -> bool {
    !matches!(
        file_icon_for_target(target),
        SolidIcon::ImageFile | SolidIcon::AudioFile | SolidIcon::VideoFile | SolidIcon::Application
    )
}

pub(super) fn prefer_solid_icon(item: &SpotlightSearchItem) -> bool {
    SolidIcon::for_item(item).is_some()
        && (matches!(
            item.kind,
            SpotlightResultKind::Settings | SpotlightResultKind::SystemAction
        ) || (item.kind == SpotlightResultKind::File && prefer_file_type_icon(&item.target)))
}

pub(super) fn icon_request_key(item: &SpotlightSearchItem) -> Option<String> {
    if prefer_solid_icon(item)
        || !matches!(
            item.kind,
            SpotlightResultKind::Application
                | SpotlightResultKind::File
                | SpotlightResultKind::Folder
        )
    {
        return None;
    }
    item.icon_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .or_else(|| {
            let target = item.target.trim();
            (!target.is_empty()).then_some(target)
        })
        .map(str::to_owned)
}

#[derive(Clone, Copy)]
enum FillRule {
    EvenOdd,
    NonZero,
}

struct PathCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> PathCursor<'a> {
    fn new(data: &'a str) -> (Self, FillRule) {
        let trimmed = data.trim_start();
        let (rest, rule) = if let Some(after) = trimmed.strip_prefix("F1") {
            (after, FillRule::NonZero)
        } else if let Some(after) = trimmed.strip_prefix("F0") {
            (after, FillRule::EvenOdd)
        } else {
            (trimmed, FillRule::EvenOdd)
        };
        (
            Self {
                bytes: rest.as_bytes(),
                pos: 0,
            },
            rule,
        )
    }

    fn skip_sep(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b',')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_sep();
        self.bytes.get(self.pos).copied()
    }

    fn next_cmd(&mut self, prev: u8) -> Option<u8> {
        let byte = self.peek()?;
        if byte.is_ascii_alphabetic() {
            self.pos += 1;
            Some(byte)
        } else if prev != 0
            && !prev.eq_ignore_ascii_case(&b'Z')
            && (byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.'))
        {
            Some(match prev {
                b'M' => b'L',
                b'm' => b'l',
                other => other,
            })
        } else {
            None
        }
    }

    fn next_flag(&mut self) -> Option<bool> {
        match self.peek()? {
            b'0' => {
                self.pos += 1;
                Some(false)
            }
            b'1' => {
                self.pos += 1;
                Some(true)
            }
            _ => None,
        }
    }

    fn scan_exp(&mut self) {
        let saved = self.pos;
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let digits_start = self.pos;
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
            if self.pos == digits_start {
                self.pos = saved;
            }
        }
    }

    fn next_num(&mut self) -> Option<f64> {
        self.skip_sep();
        let start = self.pos;
        if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
            self.pos += 1;
        }
        let mut has_digit = false;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
            has_digit = true;
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
                has_digit = true;
            }
        }
        if !has_digit {
            self.pos = start;
            return None;
        }
        self.scan_exp();
        std::str::from_utf8(self.bytes.get(start..self.pos)?)
            .ok()?
            .parse::<f64>()
            .ok()
    }

    fn next_pair(&mut self) -> Option<[f64; 2]> {
        Some([self.next_num()?, self.next_num()?])
    }
}

struct ArcArgs {
    rx: f64,
    ry: f64,
    rot_deg: f64,
    large_arc: bool,
    sweep: bool,
    end: [f64; 2],
}

struct ArcGeometry {
    center: [f64; 2],
    radii: [f64; 2],
    sin_cos: (f64, f64),
    theta1: f64,
    dtheta: f64,
}

fn vec_angle((ux, uy): (f64, f64), (vx, vy): (f64, f64)) -> f64 {
    (ux * vy - uy * vx).atan2(ux * vx + uy * vy)
}

fn arc_center_prime(
    (rx, ry): &mut (f64, f64),
    (x1p, y1p): (f64, f64),
    same_sign: bool,
) -> (f64, f64) {
    let lambda = (x1p * x1p) / (*rx * *rx) + (y1p * y1p) / (*ry * *ry);
    if lambda > 1.0 {
        let grow = lambda.sqrt();
        *rx *= grow;
        *ry *= grow;
    }
    let (rx2, ry2) = (*rx * *rx, *ry * *ry);
    let denom = rx2 * y1p * y1p + ry2 * x1p * x1p;
    let ratio = if denom > 1e-18 {
        ((rx2 * ry2 - denom).max(0.0) / denom).sqrt()
    } else {
        0.0
    };
    let coef = if same_sign { -ratio } else { ratio };
    (coef * (*rx * y1p / *ry), -coef * (*ry * x1p / *rx))
}

fn resolve_arc(start: [f64; 2], arc: &ArcArgs) -> Option<ArcGeometry> {
    let mut radii = (arc.rx.abs(), arc.ry.abs());
    if radii.0 <= 1e-9 || radii.1 <= 1e-9 {
        return None;
    }
    let (rot_sin, rot_cos) = arc.rot_deg.to_radians().sin_cos();
    let (dx2, dy2) = ((start[0] - arc.end[0]) * 0.5, (start[1] - arc.end[1]) * 0.5);
    let (x1p, y1p) = (
        rot_cos * dx2 + rot_sin * dy2,
        -rot_sin * dx2 + rot_cos * dy2,
    );
    let (cxp, cyp) = arc_center_prime(&mut radii, (x1p, y1p), arc.large_arc == arc.sweep);
    let center = [
        rot_cos * cxp - rot_sin * cyp + f64::midpoint(start[0], arc.end[0]),
        rot_sin * cxp + rot_cos * cyp + f64::midpoint(start[1], arc.end[1]),
    ];
    let u1 = ((x1p - cxp) / radii.0, (y1p - cyp) / radii.1);
    let u2 = ((-x1p - cxp) / radii.0, (-y1p - cyp) / radii.1);
    let mut dtheta = vec_angle(u1, u2);
    if !arc.sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if arc.sweep && dtheta < 0.0 {
        dtheta += TAU;
    }
    Some(ArcGeometry {
        center,
        radii: [radii.0, radii.1],
        sin_cos: (rot_sin, rot_cos),
        theta1: vec_angle((1.0, 0.0), u1),
        dtheta,
    })
}

struct PathBuilder {
    scale: f64,
    subpaths: Vec<Vec<[f64; 2]>>,
    current: Vec<[f64; 2]>,
    pen: [f64; 2],
    start: [f64; 2],
    last_ctrl: Option<[f64; 2]>,
}

impl PathBuilder {
    fn new(scale: f64) -> Self {
        Self {
            scale,
            subpaths: Vec::new(),
            current: Vec::new(),
            pen: [0.0, 0.0],
            start: [0.0, 0.0],
            last_ctrl: None,
        }
    }

    fn finish_subpath(&mut self) {
        if self.current.len() >= 3 {
            self.subpaths.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    fn move_to(&mut self, pt: [f64; 2]) {
        self.finish_subpath();
        self.pen = pt;
        self.start = pt;
        self.current.push(pt);
    }

    fn line_to(&mut self, pt: [f64; 2]) {
        if self.current.is_empty() {
            self.current.push(self.pen);
        }
        self.pen = pt;
        self.current.push(pt);
    }

    fn quad_to(&mut self, ctrl: [f64; 2], end: [f64; 2]) {
        let p0 = self.pen;
        let dev = (p0[0] - 2.0 * ctrl[0] + end[0]).hypot(p0[1] - 2.0 * ctrl[1] + end[1]) * 0.25;
        let count = pixel_bound((dev / 0.1).sqrt().ceil()).clamp(2, 32);
        for idx in 1..count {
            let frac = f64::from(idx) / f64::from(count);
            let inv = 1.0 - frac;
            let px = inv * inv * p0[0] + 2.0 * inv * frac * ctrl[0] + frac * frac * end[0];
            let py = inv * inv * p0[1] + 2.0 * inv * frac * ctrl[1] + frac * frac * end[1];
            self.current.push([px, py]);
        }
        self.line_to(end);
    }

    fn cubic_to(&mut self, c1: [f64; 2], c2: [f64; 2], end: [f64; 2]) {
        let p0 = self.pen;
        let d1 = (p0[0] - 2.0 * c1[0] + c2[0]).hypot(p0[1] - 2.0 * c1[1] + c2[1]);
        let d2 = (c1[0] - 2.0 * c2[0] + end[0]).hypot(c1[1] - 2.0 * c2[1] + end[1]);
        let count = pixel_bound((0.75 * d1.max(d2) / 0.1).sqrt().ceil()).clamp(2, 48);
        for idx in 1..count {
            let frac = f64::from(idx) / f64::from(count);
            let inv = 1.0 - frac;
            let px = inv.powi(3) * p0[0]
                + 3.0 * inv * inv * frac * c1[0]
                + 3.0 * inv * frac * frac * c2[0]
                + frac.powi(3) * end[0];
            let py = inv.powi(3) * p0[1]
                + 3.0 * inv * inv * frac * c1[1]
                + 3.0 * inv * frac * frac * c2[1]
                + frac.powi(3) * end[1];
            self.current.push([px, py]);
        }
        self.line_to(end);
    }

    fn arc_to(&mut self, arc: &ArcArgs) {
        if (arc.end[0] - self.pen[0]).hypot(arc.end[1] - self.pen[1]) <= 1e-9 {
            return;
        }
        let Some(geom) = resolve_arc(self.pen, arc) else {
            self.line_to(arc.end);
            return;
        };
        let max_r = geom.radii[0].max(geom.radii[1]).max(0.5);
        let count = pixel_bound((geom.dtheta.abs() / (0.4 / max_r).sqrt()).ceil()).clamp(2, 64);
        let (rot_sin, rot_cos) = geom.sin_cos;
        for idx in 1..count {
            let angle = geom.theta1 + geom.dtheta * (f64::from(idx) / f64::from(count));
            let (ang_sin, ang_cos) = angle.sin_cos();
            let ex = geom.radii[0] * ang_cos;
            let ey = geom.radii[1] * ang_sin;
            self.current.push([
                geom.center[0] + rot_cos * ex - rot_sin * ey,
                geom.center[1] + rot_sin * ex + rot_cos * ey,
            ]);
        }
        self.line_to(arc.end);
    }

    fn read_pt(&self, cursor: &mut PathCursor<'_>, relative: bool) -> Option<[f64; 2]> {
        let [raw_x, raw_y] = cursor.next_pair()?;
        let (sx, sy) = (raw_x * self.scale, raw_y * self.scale);
        Some(if relative {
            [self.pen[0] + sx, self.pen[1] + sy]
        } else {
            [sx, sy]
        })
    }

    fn read_arc(&self, cursor: &mut PathCursor<'_>, relative: bool) -> Option<ArcArgs> {
        let rx = cursor.next_num()? * self.scale;
        let ry = cursor.next_num()? * self.scale;
        let rot_deg = cursor.next_num()?;
        let large_arc = cursor.next_flag()?;
        let sweep = cursor.next_flag()?;
        let end = self.read_pt(cursor, relative)?;
        Some(ArcArgs {
            rx,
            ry,
            rot_deg,
            large_arc,
            sweep,
            end,
        })
    }

    fn step_curve(&mut self, cmd: u8, cursor: &mut PathCursor<'_>, rel: bool) -> Option<()> {
        match cmd {
            b'Q' => {
                let ctrl = self.read_pt(cursor, rel)?;
                let end = self.read_pt(cursor, rel)?;
                self.quad_to(ctrl, end);
                self.last_ctrl = None;
            }
            b'C' => {
                let c1 = self.read_pt(cursor, rel)?;
                let c2 = self.read_pt(cursor, rel)?;
                let end = self.read_pt(cursor, rel)?;
                self.cubic_to(c1, c2, end);
                self.last_ctrl = Some(c2);
            }
            b'S' => {
                let c1 = self.last_ctrl.map_or(self.pen, |prev| {
                    [2.0 * self.pen[0] - prev[0], 2.0 * self.pen[1] - prev[1]]
                });
                let c2 = self.read_pt(cursor, rel)?;
                let end = self.read_pt(cursor, rel)?;
                self.cubic_to(c1, c2, end);
                self.last_ctrl = Some(c2);
            }
            b'A' => {
                let arc = self.read_arc(cursor, rel)?;
                self.arc_to(&arc);
                self.last_ctrl = None;
            }
            _ => return None,
        }
        Some(())
    }

    fn step_command(&mut self, cmd: u8, cursor: &mut PathCursor<'_>) -> Option<()> {
        let rel = cmd.is_ascii_lowercase();
        let upper = cmd.to_ascii_uppercase();
        if !matches!(upper, b'C' | b'S') {
            self.last_ctrl = None;
        }
        match upper {
            b'M' => self.move_to(self.read_pt(cursor, rel)?),
            b'L' => self.line_to(self.read_pt(cursor, rel)?),
            b'H' => {
                let val = cursor.next_num()? * self.scale;
                self.line_to([if rel { self.pen[0] + val } else { val }, self.pen[1]]);
            }
            b'V' => {
                let val = cursor.next_num()? * self.scale;
                self.line_to([self.pen[0], if rel { self.pen[1] + val } else { val }]);
            }
            b'Z' => {
                self.pen = self.start;
                self.finish_subpath();
            }
            _ => return self.step_curve(upper, cursor, rel),
        }
        Some(())
    }
}

fn parse_path(data: &str, scale: f64) -> (Vec<Vec<[f64; 2]>>, FillRule) {
    let (mut cursor, rule) = PathCursor::new(data);
    let mut builder = PathBuilder::new(scale);
    let mut prev = 0_u8;
    while let Some(cmd) = cursor.next_cmd(prev) {
        prev = cmd;
        if builder.step_command(cmd, &mut cursor).is_none() {
            break;
        }
    }
    builder.finish_subpath();
    (builder.subpaths, rule)
}

fn collect_crossings(subpaths: &[Vec<[f64; 2]>], scan_y: f64, out: &mut Vec<(f64, i32)>) {
    out.clear();
    for poly in subpaths {
        let Some(&[mut ax, mut ay]) = poly.last() else {
            continue;
        };
        for &[bx, by] in poly {
            if (ay > scan_y) != (by > scan_y) {
                let x_hit = ax + (bx - ax) * (scan_y - ay) / (by - ay);
                out.push((x_hit, if by > ay { 1 } else { -1 }));
            }
            (ax, ay) = (bx, by);
        }
    }
    out.sort_unstable_by(|lhs, rhs| lhs.0.total_cmp(&rhs.0));
}

fn accumulate_row(row_cov: &mut [f64], crossings: &[(f64, i32)], rule: FillRule) {
    let width = row_cov.len();
    let mut winding = 0_i32;
    let mut span_start = 0.0_f64;
    for &(span_end, dir) in crossings {
        let filled = match rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => (winding & 1) != 0,
        };
        if filled && span_end > span_start {
            let first = usize::try_from(pixel_bound(span_start.floor()))
                .unwrap_or(width)
                .min(width);
            let last = usize::try_from(pixel_bound(span_end.ceil()))
                .unwrap_or(width)
                .min(width);
            for (col, slot) in row_cov[first..last].iter_mut().enumerate() {
                let edge = layout_count(first + col);
                let overlap = (span_end.min(edge + 1.0) - span_start.max(edge)).max(0.0);
                *slot += overlap * 0.25;
            }
        }
        winding += dir;
        span_start = span_end;
    }
}

fn rasterize_mask(icon: SolidIcon, px_size: u32) -> Arc<[u8]> {
    let (data, viewbox) = icon.geometry();
    let (subpaths, rule) = parse_path(data, f64::from(px_size) / viewbox);
    let side = usize::try_from(px_size).unwrap_or(1);
    let mut mask = vec![0_u8; side * side];
    let mut row_cov = vec![0.0_f64; side];
    let mut crossings = Vec::with_capacity(64);
    for (row_idx, out_row) in mask.chunks_exact_mut(side).enumerate() {
        row_cov.fill(0.0);
        let row_y = layout_count(row_idx);
        for sub_y in [0.125, 0.375, 0.625, 0.875] {
            collect_crossings(&subpaths, row_y + sub_y, &mut crossings);
            accumulate_row(&mut row_cov, &crossings, rule);
        }
        for (dst, &cov) in out_row.iter_mut().zip(&row_cov) {
            *dst = crate::render::byte(cov.clamp(0.0, 1.0) * 255.0);
        }
    }
    Arc::from(mask)
}

type MaskCache = Mutex<HashMap<(SolidIcon, u32), Arc<[u8]>>>;

static MASK_CACHE: OnceLock<MaskCache> = OnceLock::new();
static MORPH_CACHE: OnceLock<MorphCache> = OnceLock::new();

pub(super) fn trim_caches() {
    trim(MASK_CACHE.get(), MORPH_CACHE.get());
}

fn trim(masks: Option<&MaskCache>, morphs: Option<&MorphCache>) {
    if let Some(cache) = masks {
        let mut map = cache.lock();
        map.clear();
        map.shrink_to_fit();
    }
    if let Some(cache) = morphs {
        let mut map = cache.lock();
        map.clear();
        map.shrink_to_fit();
    }
}

pub(super) fn mask_for(icon: SolidIcon, px_size: u32) -> Arc<[u8]> {
    let mutex = MASK_CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(64)));
    cached_mask(mutex, icon, px_size)
}

fn cached_mask(mutex: &MaskCache, icon: SolidIcon, px_size: u32) -> Arc<[u8]> {
    let clamped = px_size.clamp(1, 256);
    if let Some(hit) = mutex.lock().get(&(icon, clamped)).cloned() {
        return hit;
    }
    let built = rasterize_mask(icon, clamped);
    let mut map = mutex.lock();
    if map.len() >= 256 {
        map.clear();
    }
    Arc::clone(map.entry((icon, clamped)).or_insert(built))
}

pub(super) fn draw(
    surface: &mut Canvas<'_>,
    icon: SolidIcon,
    (cx, cy): (f64, f64),
    (size_dip, color): (f64, Color),
) {
    let px_size = pixel_bound((size_dip * surface.target.scale).round()).max(1);
    let mask = mask_for(icon, px_size);
    let half = f64::from(px_size) * 0.5;
    let left = round_to_i32_ties_even((surface.target.origin.0 + cx) * surface.target.scale - half);
    let top = round_to_i32_ties_even((surface.target.origin.1 + cy) * surface.target.scale - half);
    let side = usize::try_from(px_size).unwrap_or(1);
    for (row_idx, row) in mask.chunks_exact(side).enumerate() {
        let Ok(dy) = i32::try_from(row_idx) else {
            continue;
        };
        let Ok(py) = u32::try_from(top.saturating_add(dy)) else {
            continue;
        };
        for (col_idx, &alpha) in row.iter().enumerate() {
            if alpha > 0
                && let Ok(dx) = i32::try_from(col_idx)
                && let Ok(px) = u32::try_from(left.saturating_add(dx))
            {
                surface
                    .target
                    .blend((px, py), color, f64::from(alpha) / 255.0);
            }
        }
    }
}

const MORPH_SAMPLES: usize = 96;
const PATH_MAGNIFIER: &str = "F0 M0.292,15.001l0.707,0.707c0.389,0.389,1.025,0.389,1.414,0l3.675-3.675C7.08,12.646,8.249,13,9.5,13 c3.59,0,6.5-2.91,6.5-6.5S13.09,0,9.5,0S3,2.91,3,6.5c0,1.251,0.354,2.42,0.967,3.412l-3.675,3.675 C-0.097,13.976-0.097,14.612,0.292,15.001z M9.5,11c-1.202,0-2.332-0.468-3.182-1.318C5.468,8.832,5,7.702,5,6.5 s0.468-2.332,1.318-3.182S8.298,2,9.5,2s2.332,0.468,3.182,1.318C13.532,4.168,14,5.298,14,6.5s-0.468,2.332-1.318,3.182 C11.832,10.532,10.702,11,9.5,11z";
const PATH_OPENAI: &str = "F0 M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z";
const PATH_GEMINI: &str = "F0 M20.616 10.835a14.147 14.147 0 01-4.45-3.001 14.111 14.111 0 01-3.678-6.452.503.503 0 00-.975 0 14.134 14.134 0 01-3.679 6.452 14.155 14.155 0 01-4.45 3.001c-.65.28-1.318.505-2.002.678a.502.502 0 000 .975c.684.172 1.35.397 2.002.677a14.147 14.147 0 014.45 3.001 14.112 14.112 0 013.679 6.453.502.502 0 00.975 0c.172-.685.397-1.351.677-2.003a14.145 14.145 0 013.001-4.45 14.113 14.113 0 016.453-3.678.503.503 0 000-.975 13.245 13.245 0 01-2.003-.678z";
const PATH_CLAUDE: &str = "F1 M54.375 118.75L56.125 111L58.125 101L59.75 93L61.25 83.125L62.125 79.875L62 79.625L61.375 79.75L53.875 90L42.5 105.375L33.5 114.875L31.375 115.75L27.625 113.875L28 110.375L30.125 107.375L42.5 91.5L50 81.625L54.875 76L54.75 75.25H54.5L21.5 96.75L15.625 97.5L13 95.125L13.375 91.25L14.625 90L24.5 83.125L49.125 69.375L49.5 68.125L49.125 67.5H47.875L43.75 67.25L29.75 66.875L17.625 66.375L5.75 65.75L2.75 65.125L0 61.375L0.25 59.5L2.75 57.875L6.375 58.125L14.25 58.75L26.125 59.5L34.75 60L47.5 61.375H49.5L49.75 60.5L49.125 60L48.625 59.5L36.25 51.25L23 42.5L16 37.375L12.25 34.75L10.375 32.375L9.625 27.125L13 23.375L17.625 23.75L18.75 24L23.375 27.625L33.25 35.25L46.25 44.875L48.125 46.375L49 45.875V45.5L48.125 44.125L41.125 31.375L33.625 18.375L30.25 13L29.375 9.75C29.0417 8.625 28.875 7.375 28.875 6L32.75 0.750006L34.875 0L40.125 0.750006L42.25 2.625L45.5 10L50.625 21.625L58.75 37.375L61.125 42.125L62.375 46.375L62.875 47.75H63.75V47L64.375 38L65.625 27.125L66.875 13.125L67.25 9.125L69.25 4.375L73.125 1.87501L76.125 3.25L78.625 6.875L78.25 9.125L76.875 18.75L73.875 33.875L72 44.125H73.125L74.375 42.75L79.5 36L88.125 25.25L91.875 21L96.375 16.25L99.25 14H104.625L108.5 19.875L106.75 26L101.25 33L96.625 38.875L90 47.75L86 54.875L86.375 55.375H87.25L102.125 52.125L110.25 50.75L119.75 49.125L124.125 51.125L124.625 53.125L122.875 57.375L112.625 59.875L100.625 62.25L82.75 66.5L82.5 66.625L82.75 67L90.75 67.75L94.25 68H102.75L118.5 69.125L122.625 71.875L125 75.125L124.625 77.75L118.25 80.875L109.75 78.875L89.75 74.125L83 72.5H82V73L87.75 78.625L98.125 88L111.25 100.125L111.875 103.125L110.25 105.625L108.5 105.375L97 96.625L92.5 92.75L82.5 84.375H81.875V85.25L84.125 88.625L96.375 107L97 112.625L96.125 114.375L92.875 115.5L89.5 114.875L82.25 104.875L74.875 93.5L68.875 83.375L68.25 83.875L64.625 121.625L63 123.5L59.25 125L56.125 122.625L54.375 118.75Z";
const PATH_DEEPSEEK: &str = "F0 M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614zm1-6.44a.306.306 0 01.415-.287.302.302 0 01.2.288.306.306 0 01-.31.307.303.303 0 01-.304-.308zm3.11 1.596c-.2.081-.399.151-.59.16a1.245 1.245 0 01-.798-.254c-.274-.23-.47-.358-.552-.758a1.73 1.73 0 01.016-.588c.07-.327-.008-.537-.239-.727-.187-.156-.426-.199-.688-.199a.559.559 0 01-.254-.078c-.11-.054-.2-.19-.114-.358.028-.054.16-.186.192-.21.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.391.451.462.576.685.914.176.265.336.537.445.848.067.195-.019.354-.25.452z";
const PATH_NEUTRAL_BRAND: &str =
    "F1 M4 3 H20 Q22 3 22 5 V16 Q22 18 20 18 H10 L5 22 V18 H4 Q2 18 2 16 V5 Q2 3 4 3 Z";
const PATH_SHORTCUT_ARROW: &str =
    "F1 M1 15 L1 9 Q1 4 6 4 L8 4 L8 0 L16 6 L8 12 L8 8 L6 8 Q5 8 5 10 L5 15 Z";
const PATH_MEDIA_PIN: &str = "F1 M6,3 Q5,3 5,4 Q5,5 6,5 L7,5 L7,9 L4.5,11.5 Q4,12 4,13 L9,13 L9,17 L10,19 L11,17 L11,13 L16,13 Q16,12 15.5,11.5 L13,9 L13,5 L14,5 Q15,5 15,4 Q15,3 14,3 Z";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum MorphIcon {
    Magnifier,
    OpenAi,
    Gemini,
    Claude,
    DeepSeek,
    Neutral,
}

impl MorphIcon {
    pub(super) fn from_brand(brand: Option<AiProvider>) -> Self {
        match brand {
            Some(AiProvider::OpenAi) => Self::OpenAi,
            Some(AiProvider::Gemini) => Self::Gemini,
            Some(AiProvider::Claude) => Self::Claude,
            Some(AiProvider::DeepSeek) => Self::DeepSeek,
            None => Self::Neutral,
        }
    }

    fn path_data(self) -> &'static str {
        match self {
            Self::Magnifier => PATH_MAGNIFIER,
            Self::OpenAi => PATH_OPENAI,
            Self::Gemini => PATH_GEMINI,
            Self::Claude => PATH_CLAUDE,
            Self::DeepSeek => PATH_DEEPSEEK,
            Self::Neutral => PATH_NEUTRAL_BRAND,
        }
    }
}

struct SampledContour {
    xy: [f64; MORPH_SAMPLES * 2],
    center: (f64, f64),
    area: f64,
}

struct MorphShape {
    contours: Vec<SampledContour>,
    rule: FillRule,
}

fn subpath_bounds(subpaths: &[Vec<[f64; 2]>]) -> (f64, f64, f64, f64) {
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for poly in subpaths {
        for &[px, py] in poly {
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
    }
    (min_x, min_y, max_x, max_y)
}

fn sample_morph_shape(icon: MorphIcon) -> Arc<MorphShape> {
    let (subpaths, rule) = parse_path(icon.path_data(), 1.0);
    let (min_x, min_y, max_x, max_y) = subpath_bounds(&subpaths);
    let span = (max_x - min_x).max(max_y - min_y).max(1e-6);
    let inv = 1.0 / span;
    let cx = f64::midpoint(min_x, max_x);
    let cy = f64::midpoint(min_y, max_y);
    let matrix = [inv, 0.0, 0.0, inv, -cx * inv, -cy * inv];
    let mut contours = Vec::with_capacity(subpaths.len());
    let mut raw = Vec::new();
    for poly in &subpaths {
        raw.clear();
        for &[px, py] in poly {
            raw.push(px);
            raw.push(py);
        }
        let mut xy = [0.0; MORPH_SAMPLES * 2];
        let input = MorphSampleInput {
            raw_xy: &raw,
            matrix6: matrix,
            is_closed: true,
            sample_count: MORPH_SAMPLES,
        };
        if let Ok(stats) = morph_sample_contour(&input, &mut xy) {
            contours.push(SampledContour {
                xy,
                center: (stats.center_x, stats.center_y),
                area: stats.bbox_area,
            });
        }
    }
    contours.sort_by(|a, b| b.area.total_cmp(&a.area));
    Arc::new(MorphShape { contours, rule })
}

type MorphCache = Mutex<HashMap<MorphIcon, Arc<MorphShape>>>;

fn morph_shape(icon: MorphIcon) -> Arc<MorphShape> {
    let mutex = MORPH_CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(8)));
    cached_shape(mutex, icon)
}

fn cached_shape(mutex: &MorphCache, icon: MorphIcon) -> Arc<MorphShape> {
    if let Some(hit) = mutex.lock().get(&icon).cloned() {
        return hit;
    }
    let built = sample_morph_shape(icon);
    Arc::clone(mutex.lock().entry(icon).or_insert(built))
}

fn rasterize_subpaths(
    surface: &mut Canvas<'_>,
    subpaths: &[Vec<[f64; 2]>],
    (left, top, side): (i32, i32, u32),
    (rule, color): (FillRule, Color),
) {
    let dim = usize::try_from(side).unwrap_or(1);
    let mut row_cov = vec![0.0_f64; dim];
    let mut crossings = Vec::with_capacity(64);
    for row_idx in 0..dim {
        row_cov.fill(0.0);
        let row_y = layout_count(row_idx);
        for sub_y in [0.125, 0.375, 0.625, 0.875] {
            collect_crossings(subpaths, row_y + sub_y, &mut crossings);
            accumulate_row(&mut row_cov, &crossings, rule);
        }
        let Ok(dy) = i32::try_from(row_idx) else {
            continue;
        };
        let Ok(py) = u32::try_from(top.saturating_add(dy)) else {
            continue;
        };
        for (col_idx, &cov) in row_cov.iter().enumerate() {
            if cov > 0.0
                && let Ok(dx) = i32::try_from(col_idx)
                && let Ok(px) = u32::try_from(left.saturating_add(dx))
            {
                surface.target.blend((px, py), color, cov.clamp(0.0, 1.0));
            }
        }
    }
}

pub(super) fn draw_mode_morph(
    surface: &mut Canvas<'_>,
    (from, to): (MorphIcon, MorphIcon),
    (cx, cy, size_dip): (f64, f64, f64),
    t: f64,
) {
    let px_size = pixel_bound((size_dip * surface.target.scale).round()).max(1);
    let side = px_size.saturating_add(2);
    let half = f64::from(side) * 0.5;
    let scale = f64::from(px_size);
    let (src, dst) = (morph_shape(from), morph_shape(to));
    let count = src.contours.len().max(dst.contours.len());
    let mut subpaths = Vec::with_capacity(count);
    let mut out = [0.0; MORPH_SAMPLES * 2];
    for idx in 0..count {
        let a = src.contours.get(idx);
        let b = dst.contours.get(idx);
        let center = a.or(b).map_or((0.0, 0.0), |c| c.center);
        let req = MorphComputeInput {
            from_xy: a.map(|c| c.xy.as_slice()),
            to_xy: b.map(|c| c.xy.as_slice()),
            center,
            progress: t.clamp(0.0, 1.0),
            sample_count: MORPH_SAMPLES,
        };
        if morph_compute_points(&req, &mut out).is_ok() {
            let poly: Vec<[f64; 2]> = out
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[ux, uy]| [half + ux * scale, half + uy * scale])
                .collect();
            subpaths.push(poly);
        }
    }
    let left = round_to_i32_ties_even((surface.target.origin.0 + cx) * surface.target.scale - half);
    let top = round_to_i32_ties_even((surface.target.origin.1 + cy) * surface.target.scale - half);
    let rule = if t < 0.5 { src.rule } else { dst.rule };
    rasterize_subpaths(surface, &subpaths, (left, top, side), (rule, WHITE));
}

fn dilated_outline(mask: &[u8], side: usize) -> Vec<u8> {
    let mut out = vec![0_u8; mask.len()];
    for row in 0..side {
        for col in 0..side {
            let mut best = 0_u8;
            for dr in -1_isize..=1 {
                for dc in -1_isize..=1 {
                    let nr = row.cast_signed() + dr;
                    let nc = col.cast_signed() + dc;
                    if nr >= 0 && nc >= 0 && nr < side.cast_signed() && nc < side.cast_signed() {
                        let sample = mask[nr.cast_unsigned() * side + nc.cast_unsigned()];
                        best = best.max(sample);
                    }
                }
            }
            out[row * side + col] = best;
        }
    }
    out
}

pub(super) fn draw_shortcut_arrow(surface: &mut Canvas<'_>, (slot_x, slot_y): (f64, f64)) {
    let scale = surface.target.scale;
    let side_px = pixel_bound((14.0 * scale).round()).max(1);
    let side = usize::try_from(side_px).unwrap_or(1);
    let (subpaths, rule) = parse_path(PATH_SHORTCUT_ARROW, f64::from(side_px) / 16.0);
    let mut fill = vec![0_u8; side * side];
    let mut row_cov = vec![0.0_f64; side];
    let mut crossings = Vec::with_capacity(32);
    for (row_idx, out_row) in fill.chunks_exact_mut(side).enumerate() {
        row_cov.fill(0.0);
        for sub_y in [0.125, 0.375, 0.625, 0.875] {
            collect_crossings(&subpaths, layout_count(row_idx) + sub_y, &mut crossings);
            accumulate_row(&mut row_cov, &crossings, rule);
        }
        for (dst, &cov) in out_row.iter_mut().zip(&row_cov) {
            *dst = crate::render::byte(cov.clamp(0.0, 1.0) * 255.0);
        }
    }
    let outline = dilated_outline(&fill, side);
    let left = round_to_i32_ties_even((surface.target.origin.0 + slot_x - 1.0) * scale);
    let top = round_to_i32_ties_even((surface.target.origin.1 + slot_y + 19.0) * scale);
    blend_pair_mask(surface, (&outline, &fill), (left, top, side));
}

fn blend_pair_mask(
    surface: &mut Canvas<'_>,
    (outline, fill): (&[u8], &[u8]),
    (left, top, side): (i32, i32, usize),
) {
    for row_idx in 0..side {
        let Ok(dy) = i32::try_from(row_idx) else {
            continue;
        };
        let Ok(py) = u32::try_from(top.saturating_add(dy)) else {
            continue;
        };
        for col_idx in 0..side {
            let Ok(dx) = i32::try_from(col_idx) else {
                continue;
            };
            let Ok(px) = u32::try_from(left.saturating_add(dx)) else {
                continue;
            };
            let idx = row_idx * side + col_idx;
            let border = f64::from(outline[idx]) / 255.0 * (216.0 / 255.0);
            if border > 0.0 {
                surface.target.blend((px, py), [0; 3], border);
            }
            let inner = f64::from(fill[idx]) / 255.0;
            if inner > 0.0 {
                surface.target.blend((px, py), WHITE, inner);
            }
        }
    }
}

pub(super) fn draw_media_pin_badge(
    surface: &mut Canvas<'_>,
    (slot_x, slot_y): (f64, f64),
    reveal: f64,
) {
    let clamped = reveal.clamp(0.0, 1.0);
    if clamped <= 0.001 {
        return;
    }
    let scale = surface.target.scale;
    let side_px = pixel_bound((18.0 * scale).round()).max(1);
    let half = f64::from(side_px) * 0.5;
    let pin_scale = (0.8 + 0.2 * clamped) * (12.75 / 24.0) * scale;
    let angle = (35.0 - 12.0 * (1.0 - clamped)).to_radians();
    let (sin, cos) = angle.sin_cos();
    let (mut subpaths, rule) = parse_path(PATH_MEDIA_PIN, 1.0);
    for poly in &mut subpaths {
        for pt in poly {
            let (lx, ly) = ((pt[0] - 10.0) * pin_scale, (pt[1] - 10.0) * pin_scale);
            *pt = [half + lx * cos - ly * sin, half + lx * sin + ly * cos];
        }
    }
    let cx = slot_x + 29.875;
    let cy = slot_y + 29.875;
    let left = round_to_i32_ties_even((surface.target.origin.0 + cx) * scale - half);
    let top = round_to_i32_ties_even((surface.target.origin.1 + cy) * scale - half);
    let shadow_dy = round_to_i32_ties_even(scale).max(1);
    let old = surface.target.opacity;
    surface.target.opacity = old * clamped * 0.7;
    rasterize_subpaths(
        surface,
        &subpaths,
        (left, top.saturating_add(shadow_dy), side_px),
        (rule, [0; 3]),
    );
    surface.target.opacity = old * clamped;
    rasterize_subpaths(surface, &subpaths, (left, top, side_px), (rule, WHITE));
    surface.target.opacity = old;
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ICONS: [SolidIcon; 18] = [
        SolidIcon::Settings,
        SolidIcon::Restart,
        SolidIcon::Power,
        SolidIcon::Lock,
        SolidIcon::SignOut,
        SolidIcon::Moon,
        SolidIcon::Trash,
        SolidIcon::File,
        SolidIcon::CodeFile,
        SolidIcon::TextFile,
        SolidIcon::ArchiveFile,
        SolidIcon::PdfFile,
        SolidIcon::ImageFile,
        SolidIcon::AudioFile,
        SolidIcon::VideoFile,
        SolidIcon::Folder,
        SolidIcon::Application,
        SolidIcon::Calculator,
    ];

    #[test]
    fn all_18_solid_icon_masks_rasterize_with_smooth_anti_aliasing() {
        // Other render tests may trim the process caches between lookups.
        let masks = MaskCache::default();
        let mask_for = |icon, size| cached_mask(&masks, icon, size);
        for icon in ALL_ICONS {
            let mask = mask_for(icon, 24);
            assert_eq!(mask.len(), 24 * 24, "{icon:?}");
            let filled = mask.iter().filter(|&&alpha| alpha >= 200).count();
            let empty = mask.iter().filter(|&&alpha| alpha == 0).count();
            let edges = mask
                .iter()
                .filter(|&&alpha| (1..255).contains(&alpha))
                .count();
            assert!(filled > 20, "{icon:?} filled={filled}");
            assert!(empty > 20, "{icon:?} empty={empty}");
            assert!(edges > 0, "{icon:?} has no anti-aliased edges");
            assert!(Arc::ptr_eq(&mask, &mask_for(icon, 24)));
        }
        let gear = mask_for(SolidIcon::Settings, 24);
        assert_eq!(gear[12 * 24 + 12], 0);
        let calc = mask_for(SolidIcon::Calculator, 24);
        assert_eq!(calc[8 * 24 + 12], 0);
    }

    #[test]
    fn prefer_file_type_icon_distinguishes_media_and_documents() {
        for target in [r"C:\a.rs", r"C:\b.TXT", r"C:\c.pdf", r"C:\d.zip", r"C:\e"] {
            assert!(prefer_file_type_icon(target), "{target}");
        }
        for target in [
            r"C:\a.PNG",
            r"C:\b.mp3",
            r"C:\c.mp4",
            r"C:\d.exe",
            r"C:\e.lnk",
            r"C:\f.msc",
            r"C:\g.cpl",
            r"C:\h.appref-ms",
        ] {
            assert!(!prefer_file_type_icon(target), "{target}");
        }
    }

    #[test]
    fn solid_icon_mapping_and_preference_match_wpf() {
        let cases = [
            (
                SpotlightResultKind::File,
                r"C:\x.rs",
                Some(SolidIcon::CodeFile),
                true,
            ),
            (
                SpotlightResultKind::File,
                r"C:\x.png",
                Some(SolidIcon::ImageFile),
                false,
            ),
            (
                SpotlightResultKind::Folder,
                r"C:\Docs",
                Some(SolidIcon::Folder),
                false,
            ),
            (
                SpotlightResultKind::Application,
                r"C:\a.exe",
                Some(SolidIcon::Application),
                false,
            ),
            (
                SpotlightResultKind::Calculation,
                "42",
                Some(SolidIcon::Calculator),
                false,
            ),
            (
                SpotlightResultKind::Settings,
                "ms-settings:display",
                Some(SolidIcon::Settings),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:restart",
                Some(SolidIcon::Restart),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:shutdown",
                Some(SolidIcon::Power),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:lock",
                Some(SolidIcon::Lock),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:signOut",
                Some(SolidIcon::SignOut),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:hibernate",
                Some(SolidIcon::Moon),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "shell:RecycleBinFolder",
                Some(SolidIcon::Trash),
                true,
            ),
            (
                SpotlightResultKind::SystemAction,
                "vnotch-action:unknown",
                None,
                false,
            ),
        ];
        for (kind, target, expected_icon, expected_prefer) in cases {
            let item = SpotlightSearchItem::new("id", kind, "title", target);
            assert_eq!(SolidIcon::for_item(&item), expected_icon, "{target}");
            assert_eq!(prefer_solid_icon(&item), expected_prefer, "{target}");
        }
    }

    #[test]
    fn icon_request_key_falls_back_to_target_when_icon_path_is_none() {
        let uwp = SpotlightSearchItem::new(
            "uwp",
            SpotlightResultKind::Application,
            "Calc",
            r"shell:AppsFolder\Microsoft.WindowsCalculator!App",
        );
        assert_eq!(icon_request_key(&uwp).as_deref(), Some(uwp.target.as_str()));
        let mut custom = uwp.clone();
        custom.icon_path = Some(r"C:\Custom\icon.ico".into());
        assert_eq!(
            icon_request_key(&custom).as_deref(),
            Some(r"C:\Custom\icon.ico")
        );
        let mut blank = uwp;
        blank.icon_path = Some("   ".into());
        assert_eq!(
            icon_request_key(&blank).as_deref(),
            Some(blank.target.as_str())
        );
        let photo = SpotlightSearchItem::new("p", SpotlightResultKind::File, "a.png", r"C:\a.png");
        assert_eq!(icon_request_key(&photo).as_deref(), Some(r"C:\a.png"));
        let mut doc =
            SpotlightSearchItem::new("d", SpotlightResultKind::File, "a.txt", r"C:\a.txt");
        doc.icon_path = Some(r"C:\a.txt".into());
        assert_eq!(icon_request_key(&doc), None);
        let dir = SpotlightSearchItem::new("f", SpotlightResultKind::Folder, "Docs", r"C:\Docs");
        assert_eq!(icon_request_key(&dir).as_deref(), Some(r"C:\Docs"));
        let calc = SpotlightSearchItem::new("c", SpotlightResultKind::Calculation, "2+2", "4");
        let settings =
            SpotlightSearchItem::new("s", SpotlightResultKind::Settings, "S", "ms-settings:");
        assert_eq!(icon_request_key(&calc), None);
        assert_eq!(icon_request_key(&settings), None);
    }

    #[test]
    fn mode_morph_and_badges_render_smooth_anti_aliased_pixels() -> crate::Result<()> {
        let mut image = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 255]));
        let mut font = crate::text::Font::animated(96, crate::text::Weight::Bold)?;
        let mut surface = crate::dialogs::canvas(&mut image, &mut font, 1.0);
        draw_mode_morph(
            &mut surface,
            (MorphIcon::Magnifier, MorphIcon::OpenAi),
            (20.0, 20.0, 19.0),
            0.5,
        );
        draw_shortcut_arrow(&mut surface, (2.0, 30.0));
        draw_media_pin_badge(&mut surface, (28.0, 28.0), 1.0);
        let masks = MaskCache::default();
        let morphs = MorphCache::default();
        let mask_before = cached_mask(&masks, SolidIcon::Settings, 24);
        cached_shape(&morphs, MorphIcon::Magnifier);
        assert!(!masks.lock().is_empty());
        assert!(!morphs.lock().is_empty());
        trim(Some(&masks), Some(&morphs));
        assert!(masks.lock().is_empty());
        assert!(morphs.lock().is_empty());
        assert_eq!(cached_mask(&masks, SolidIcon::Settings, 24), mask_before);
        let lit = image.pixels().filter(|px| px[0] > 200).count();
        let edges = image
            .pixels()
            .filter(|px| (1..255).contains(&px[0]))
            .count();
        assert!(lit > 40 && edges > 20);
        Ok(())
    }
}
