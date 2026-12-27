//! In-memory choices on the language and policy pages of `SetupWindow`.
use crate::motion::{exponential, progress};
use vnotch_core::i18n::LocaleService;

// LanguagePage.cs uses a fixed native/English pair and ordering independent of the active locale.
pub const LANGUAGES: [(&str, &str, &str, &[u8]); 17] = [
    (
        "en",
        "English",
        "English",
        include_bytes!("../../../../Assets/Flags/flag_en.png"),
    ),
    (
        "vi",
        "Tiếng Việt",
        "Vietnamese",
        include_bytes!("../../../../Assets/Flags/flag_vi.png"),
    ),
    (
        "zh",
        "中文",
        "Chinese",
        include_bytes!("../../../../Assets/Flags/flag_zh.png"),
    ),
    (
        "pt",
        "Português",
        "Portuguese",
        include_bytes!("../../../../Assets/Flags/flag_pt.png"),
    ),
    (
        "ru",
        "Русский",
        "Russian",
        include_bytes!("../../../../Assets/Flags/flag_ru.png"),
    ),
    (
        "ar",
        "العربية",
        "Arabic",
        include_bytes!("../../../../Assets/Flags/flag_ar.png"),
    ),
    (
        "ko",
        "한국어",
        "Korean",
        include_bytes!("../../../../Assets/Flags/flag_ko.png"),
    ),
    (
        "es",
        "Español",
        "Spanish",
        include_bytes!("../../../../Assets/Flags/flag_es.png"),
    ),
    (
        "fr",
        "Français",
        "French",
        include_bytes!("../../../../Assets/Flags/flag_fr.png"),
    ),
    (
        "de",
        "Deutsch",
        "German",
        include_bytes!("../../../../Assets/Flags/flag_de.png"),
    ),
    (
        "ja",
        "日本語",
        "Japanese",
        include_bytes!("../../../../Assets/Flags/flag_ja.png"),
    ),
    (
        "hi",
        "हिन्दी",
        "Hindi",
        include_bytes!("../../../../Assets/Flags/flag_hi.png"),
    ),
    (
        "it",
        "Italiano",
        "Italian",
        include_bytes!("../../../../Assets/Flags/flag_it.png"),
    ),
    (
        "tr",
        "Türkçe",
        "Turkish",
        include_bytes!("../../../../Assets/Flags/flag_tr.png"),
    ),
    (
        "pl",
        "Polski",
        "Polish",
        include_bytes!("../../../../Assets/Flags/flag_pl.png"),
    ),
    (
        "nl",
        "Nederlands",
        "Dutch",
        include_bytes!("../../../../Assets/Flags/flag_nl.png"),
    ),
    (
        "id",
        "Indonesia",
        "Indonesian",
        include_bytes!("../../../../Assets/Flags/flag_id.png"),
    ),
];

#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "Lazy OnceLock flag cache for setup UI and cold-start tests"
    )
)]
static FLAGS: [std::sync::OnceLock<image::RgbaImage>; LANGUAGES.len()] =
    [const { std::sync::OnceLock::new() }; LANGUAGES.len()];

#[cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "Lazy OnceLock flag cache for setup UI and cold-start tests"
    )
)]
pub fn flag_image(index: usize) -> crate::Result<&'static image::RgbaImage> {
    let (_, _, _, bytes) = LANGUAGES
        .get(index)
        .ok_or("Unknown onboarding language index")?;
    let slot = &FLAGS[index];
    if let Some(cached) = slot.get() {
        return Ok(cached);
    }
    let decoded = image::load_from_memory(bytes)?.into_rgba8();
    Ok(slot.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn any_flag_initialized() -> bool {
    FLAGS.iter().any(|slot| slot.get().is_some())
}

#[derive(Default)]
pub struct Terms {
    pub scroll: f64,
    pub read: bool,
    pub accepted: bool,
}

impl Terms {
    pub fn markdown(language: &str) -> &'static str {
        if language == "vi" {
            include_str!("../../../../docs/TERMS_OF_SERVICE_VI.md")
        } else {
            include_str!("../../../../docs/TERMS_OF_SERVICE.md")
        }
    }

    pub fn layout(&mut self, extent: f64, viewport: f64) {
        if extent > 0.0 && viewport > 0.0 {
            let end = (extent - viewport).max(0.0);
            self.scroll = self.scroll.clamp(0.0, end);
            if !self.read && self.scroll >= end - 1.0 {
                self.read = true;
                self.accepted = true;
            }
        }
    }

    pub fn toggle(&mut self) {
        if self.read {
            self.accepted = !self.accepted;
        }
    }

    pub fn hint(&self, loc: &LocaleService) -> String {
        if self.read {
            format!("✓ {}", loc.get("setup.terms.scrollCompleted"))
        } else {
            format!("↓ {}", loc.get("setup.terms.scrollHint"))
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct LanguagePose {
    pub selection: f64,
    pub check: f64,
    pub scale: f64,
}

#[derive(Clone, Copy)]
pub(crate) struct LanguageMotion {
    from: LanguagePose,
    selected: bool,
    elapsed: f64,
}

impl LanguageMotion {
    pub fn new(selected: bool) -> Self {
        Self {
            from: LanguagePose::default(),
            selected,
            elapsed: 0.24,
        }
    }

    pub fn select(&mut self, (selected, reduced): (bool, bool)) {
        if self.selected != selected {
            self.from = self.pose();
            self.selected = selected;
            self.elapsed = 0.0;
        }
        if reduced {
            self.elapsed = 0.24;
        }
    }

    pub fn advance(&mut self, dt: f64) {
        self.elapsed = (self.elapsed + dt).min(0.24);
    }

    pub fn moving(self) -> bool {
        self.elapsed < 0.24
    }

    pub fn pose(self) -> LanguagePose {
        let target = if self.selected { 1.0 } else { 0.0 };
        let ease = |start: f64, end: f64, t: f64, duration: f64| {
            end + (start - end) * (1.0 - progress(t, duration)).powi(2)
        };
        let t = self.elapsed;
        // LanguagePage.UpdateCardVisual applies separate quadratic clocks to the
        // brushes, tick and selected card. Restart from the current sample.
        let scale = if !self.selected {
            ease(self.from.scale, 1.0, t, 0.16)
        } else if t < 0.08 {
            ease(self.from.scale, 0.97, t, 0.08)
        } else {
            ease(0.97, 1.0, t - 0.08, 0.16)
        };
        LanguagePose {
            selection: ease(self.from.selection, target, t, 0.20),
            check: ease(self.from.check, target, t, 0.18),
            scale,
        }
    }
}

pub(crate) struct Transition {
    from: u8,
    pub to: u8,
    sign: f64,
    pub time: f64,
}

impl Transition {
    pub fn new(from: u8, to: u8, forward: bool) -> Self {
        Self {
            from,
            to,
            sign: if forward { 1.0 } else { -1.0 },
            time: 0.0,
        }
    }
    fn exit(&self) -> f64 {
        if self.from == 1 { 0.16 } else { 0.18 }
    }
    pub fn exiting(&self) -> bool {
        self.time < self.exit()
    }
    pub fn visible(&self) -> u8 {
        if self.time < self.exit() {
            self.from
        } else {
            self.to
        }
    }
    pub fn step(&self, underlying: u8) -> u8 {
        let visible = self.visible();
        if visible == crate::setup::CANCEL {
            underlying
        } else {
            visible
        }
    }
    pub fn finished(&self) -> bool {
        let delay = match self.to {
            0 => 0.99,
            1 => 0.1,
            2 | 7 => 0.165,
            3 => 0.22,
            _ => 0.11,
        };
        self.time >= self.exit() + delay + 0.26
    }
    pub fn buttons(&self) -> (f64, f64) {
        let t = self.time - self.exit();
        (
            exponential(progress(t, 0.20), 3.0),
            8.0 * (1.0 - progress(t, 0.22)).powi(3),
        )
    }
    pub fn pose(&self, index: u8) -> (f64, f64) {
        if self.time < self.exit() {
            let p = progress(self.time, self.exit()).powi(3);
            let offset = if self.from == 1 { 8.0 } else { 24.0 };
            return (1.0 - p, -self.sign * offset * p);
        }
        let (delay, y) = if self.to == 1 {
            (0.05, 8.0)
        } else {
            (0.055, 12.0)
        };
        let remaining =
            (1.0 - progress(self.time - self.exit() - delay * f64::from(index), 0.26)).powi(3);
        (1.0 - remaining, self.sign * y * remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reaching_the_last_line_checks_once_and_preserves_an_explicit_opt_out() {
        let mut terms = Terms::default();
        terms.layout(0.0, 0.0);
        terms.toggle();
        assert!(!terms.accepted);
        terms.scroll = 198.9;
        terms.layout(400.0, 200.0);
        assert!(!terms.read);
        terms.scroll = 199.0;
        terms.layout(400.0, 200.0);
        assert!(terms.read && terms.accepted);
        terms.toggle();
        terms.scroll = 0.0;
        terms.layout(400.0, 200.0);
        assert!(!terms.accepted);
        terms.layout(100.0, 200.0);
        assert!(!terms.accepted);
    }
    #[test]
    fn moving_back_mirrors_the_forward_entry() {
        for page in 0..=8 {
            let a = Transition::new(page, 1, true);
            let b = Transition::new(page, 1, false);
            let (alpha, y) = a.pose(0);
            assert_eq!(alpha, 1.0);
            assert_eq!(y, -b.pose(0).1);
        }
    }
}
