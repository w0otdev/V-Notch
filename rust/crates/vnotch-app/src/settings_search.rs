//! Search the same localized controls as SettingsWindow.Search and edit the current draft.
use super::{
    Action, CONTROL_FLAGS, Choice, Entry, Flag, MUTED, NotchSettings, Result, SECTIONS, Section,
    Slider, TEXT, Transfer, Ui, rows,
};
use crate::settings_editor::Editor;
use crate::settings_view::CONTENT_END;
use std::borrow::Cow;
use std::sync::Arc;
use vnotch_core::i18n::LocaleService;
use vnotch_core::settings::search::{
    DefaultUnicodeNormalizer, SearchRowSpan, evaluate_batch, normalize,
};
use vnotch_core::translation::languages::english_name;
use vnotch_rust::events::{SharedSlice, SharedText, share_slice, static_text};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_settings_follow_the_control_catalog_and_exclude_unrelated_strings() {
        let added = [
            "settings.width",
            "settings.trayEncryptFiles",
            "settings.width.hint",
            "common.new",
        ];
        let items = badge_items(&added);
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .any(|item| item.section == Section::Appearance && item.key == "settings.width")
        );
        assert!(items.iter().any(
            |item| item.section == Section::FileTray && item.key == "settings.trayEncryptFiles"
        ));
        assert!(badge_items(&[]).is_empty());
    }

    #[test]
    fn shared_search_spans_preserve_the_core_normalized_text() {
        use vnotch_core::settings::search::{normalize, normalize_row};
        let mut arena = String::from("unrelated text");
        for (section, title, hint) in [
            ("Giao diện", "Độ sáng", " Ảnh nền... "),
            ("Media", "♫", "play"),
            ("", "A/B", ""),
            ("翻訳", "文 字", "слова и буквы"),
            ("", "", ""),
            ("Tab", "F11", "\u{301}"),
        ] {
            let content = format!("{title} {hint}");
            let (reference, old) = normalize_row(title, &content, section, None);
            let new = append_normalized(&mut arena, &normalize(section, None), title, hint);
            for (offset, len, start, count) in [
                (
                    new.title_offset,
                    new.title_len,
                    old.title_offset,
                    old.title_len,
                ),
                (
                    new.content_offset,
                    new.content_len,
                    old.content_offset,
                    old.content_len,
                ),
                (
                    new.combined_offset,
                    new.combined_len,
                    old.combined_offset,
                    old.combined_len,
                ),
            ] {
                assert_eq!(
                    &arena[offset..offset + len],
                    &reference[start..start + count]
                );
            }
        }
    }

    #[test]
    fn unchanged_animation_frames_reuse_matches_and_device_changes_refresh_them() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut cache = None;
        editor.input.query = "bluetooth".into();
        Index::refresh(&mut cache, &editor, &locale);
        let index = cache.as_ref().unwrap();
        assert!(!index.matches.is_empty());
        let original = index.matches.as_ptr();
        editor.scroll = 150.0;
        Index::refresh(&mut cache, &editor, &locale);
        assert_eq!(cache.as_ref().unwrap().matches.as_ptr(), original);
        editor.input.query = "VnotchExampleHeadphones".into();
        Index::refresh(&mut cache, &editor, &locale);
        assert!(cache.as_ref().unwrap().matches.is_empty());
        let original_arena = cache.as_ref().unwrap().arena.clone();
        let stable_titles = cache.as_ref().unwrap().items.as_ptr();
        editor.update_batteries(vec![vnotch_core::power::BluetoothBatteryDevice {
            id: "sample-device".into(),
            name: editor.input.query.clone(),
            percentage: 42,
            is_connected: true,
        }]);
        Index::refresh(&mut cache, &editor, &locale);
        assert!(
            cache
                .as_ref()
                .unwrap()
                .matches
                .iter()
                .any(|item| matches!(item.control, Control::Select(Choice::Battery)))
        );
        editor.update_batteries(Vec::new());
        Index::refresh(&mut cache, &editor, &locale);
        assert!(cache.as_ref().unwrap().matches.is_empty());
        assert_eq!(cache.as_ref().unwrap().items.as_ptr(), stable_titles);
        assert_eq!(cache.as_ref().unwrap().arena, original_arena);
    }

    #[test]
    fn appearance_and_privacy_results_follow_the_same_controls_as_their_pages() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut cache = None;
        editor.input.query = locale.get("settings.idleWidget.showSeconds");
        Index::refresh(&mut cache, &editor, &locale);
        assert!(
            cache
                .as_ref()
                .unwrap()
                .matches
                .iter()
                .any(|item| item.key == "settings.idleWidget")
        );
        editor.input.query = locale.get("settings.enableSpotifyCanvas");
        editor.data.enable_spotify_lyrics = true;
        editor.data.enable_local_only_mode = true;
        Index::refresh(&mut cache, &editor, &locale);
        let index = cache.as_ref().unwrap();
        assert!(
            !index
                .items
                .iter()
                .any(|i| i.key == "settings.privacy.canvas")
        );
        let item = index
            .matches
            .iter()
            .find(|i| matches!(i.control, Control::Canvas))
            .unwrap();
        assert_eq!(item.key, "settings.enableSpotifyCanvas");
        assert!(!item.enabled(&editor.data));
        editor.data.enable_local_only_mode = false;
        assert!(item.enabled(&editor.data));
    }

    #[test]
    fn custom_models_refresh_an_already_prepared_search_index() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let mut cache = None;
        editor.input.query = "MyLocalTranslator".into();
        Index::refresh(&mut cache, &editor, &locale);
        assert!(cache.as_ref().unwrap().matches.is_empty());
        editor.model.custom.insert(
            "custom-test".into(),
            vnotch_core::translation::custom_manifest::CustomManifest {
                name: editor.input.query.clone(),
                size: 512,
                hash: "a".repeat(64),
                prompt_kind: 1,
                model_path: None,
            },
        );
        Index::refresh(&mut cache, &editor, &locale);
        assert!(
            cache
                .as_ref()
                .unwrap()
                .matches
                .iter()
                .any(|item| matches!(item.control, Control::Select(Choice::Model)))
        );
        editor.model.custom.clear();
        Index::refresh(&mut cache, &editor, &locale);
        assert!(cache.as_ref().unwrap().matches.is_empty());
    }

    #[test]
    fn hidden_controls_are_rescored_when_their_parent_is_enabled() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Advanced);
        let mut cache = None;
        editor.input.query = locale.get("settings.youtubeApiKey");
        for enabled in [false, true, false] {
            editor.data.enable_you_tube_api = enabled;
            Index::refresh(&mut cache, &editor, &locale);
            assert_eq!(
                cache
                    .as_ref()
                    .unwrap()
                    .matches
                    .iter()
                    .any(|item| matches!(item.control, Control::Input(Entry::Youtube))),
                enabled
            );
        }
    }

    #[test]
    fn tray_capture_delay_item_is_disabled_when_all_capture_filters_are_off() {
        let item = Item {
            section: Section::FileTray,
            key: "settings.trayCaptureDelay",
            control: Control::Range(Slider::Delay),
        };
        let mut data = NotchSettings {
            clipboard_capture_text: false,
            clipboard_capture_images: false,
            clipboard_capture_files: false,
            ..NotchSettings::default()
        };
        assert!(!item.enabled(&data));
        data.clipboard_capture_files = true;
        assert!(item.enabled(&data));
    }

    #[test]
    fn hidden_keywords_lyrics_providers_and_maintenance_commands_are_searchable() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut cache = None;
        for (query, expected) in [
            ("vanish", "settings.idleAutoHide"),
            ("LRCLIB", "settings.enableSpotifyLyrics"),
            ("Clear cache", "settings.clearCache"),
            ("Clear Spotlight History", "settings.privacy.clearSpotlight"),
            ("Clear Diagnostic Log", "settings.privacy.clearLog"),
        ] {
            query.clone_into(&mut editor.input.query);
            Index::refresh(&mut cache, &editor, &locale);
            assert!(
                cache
                    .as_ref()
                    .unwrap()
                    .matches
                    .iter()
                    .any(|item| item.key == expected),
                "query {query} missed {expected}"
            );
        }
    }

    #[test]
    fn excluded_apps_search_row_follows_translation_enable_state() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Translation);
        let mut cache = None;
        editor.input.query = "Apps to skip".into();
        Index::refresh(&mut cache, &editor, &locale);
        let item = cache
            .as_ref()
            .unwrap()
            .matches
            .iter()
            .copied()
            .find(|item| item.key == "translation.excludedApps")
            .unwrap();
        assert!(!item.enabled(&editor.data));
        editor.data.enable_live_translation = true;
        assert!(item.enabled(&editor.data));
    }

    #[test]
    fn search_items_and_matches_share_zero_copy_arc_and_cow_hints() {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&NotchSettings::default(), Section::Appearance);
        let mut cache = None;
        editor.input.query = "bluetooth".into();
        Index::refresh(&mut cache, &editor, &locale);
        let index = cache.as_ref().unwrap();
        let items_a = index.items_shared();
        let items_b = index.items_shared();
        assert_eq!(items_a.as_ptr(), items_b.as_ptr());
        let matches_a = index.matches_shared();
        let matches_b = index.matches_shared();
        assert_eq!(matches_a.as_ptr(), matches_b.as_ptr());
        let static_hint = Item {
            section: Section::Appearance,
            key: "aiUsage.enable",
            control: Control::Presets,
        }
        .hint();
        assert!(matches!(static_hint, Cow::Borrowed("aiUsage.hint")));
    }

    #[test]
    fn media_blur_and_lyrics_backdrop_search_gates_match_runtime() {
        let subject = Item {
            section: Section::Appearance,
            key: "settings.enableSubjectBlur",
            control: Control::Toggle(flag!(enable_subject_blur)),
        };
        let brightness = Item {
            section: Section::Appearance,
            key: "settings.blurBrightness",
            control: Control::Range(Slider::BlurBrightness),
        };
        let overlay = Item {
            section: Section::Advanced,
            key: "settings.lyricsDarkOverlay",
            control: Control::Range(Slider::DarkOverlay),
        };
        let mut data = NotchSettings {
            enable_blur_effects: true,
            show_media_art_background: false,
            enable_spotify_lyrics: false,
            enable_you_tube_subtitles: true,
            ..NotchSettings::default()
        };
        assert!(!subject.enabled(&data));
        assert!(!brightness.enabled(&data));
        assert!(overlay.enabled(&data));
        data.show_media_art_background = true;
        data.enable_you_tube_subtitles = false;
        assert!(subject.enabled(&data));
        assert!(brightness.enabled(&data));
        assert!(!overlay.enabled(&data));
    }
}

#[derive(Clone, Copy)]
enum Control {
    Toggle(Flag),
    Range(Slider),
    Select(Choice),
    Input(Entry),
    Command(Action),
    Color(usize),
    Tabs,
    Tray,
    Languages,
    Subtitles,
    Skin,
    UltimateGpu,
    Canvas,
    Presets,
    UsageChoices(Flag, [&'static str; 2]),
    UsagePalette,
}

#[derive(Clone, Copy)]
struct Item {
    section: Section,
    key: &'static str,
    control: Control,
}

// Grouped controls share a search result but keep their own dismissal keys.
fn badge_items(added: &[&str]) -> Vec<Item> {
    let mut items = Vec::new();
    for (section, _) in SECTIONS {
        let mut fields = controls(section);
        match section {
            Section::FileTray => {
                fields.extend(
                    rows(section)
                        .iter()
                        .map(|&(key, flag)| (key, Control::Toggle(flag))),
                );
                fields
                    .extend(super::TRAY_SLIDERS.map(|(key, slider)| (key, Control::Range(slider))));
            }
            Section::Appearance => {
                fields.extend(super::IDLE_FLAGS.map(|(key, flag)| (key, Control::Toggle(flag))));
            }
            _ => {}
        }
        for (key, control) in fields {
            if added.contains(&key) && !matches!(control, Control::Command(_)) {
                items.push(Item {
                    section,
                    key,
                    control,
                });
            }
        }
    }
    items
}

fn new_items() -> &'static [Item] {
    static ITEMS: std::sync::OnceLock<Vec<Item>> = std::sync::OnceLock::new();
    ITEMS.get_or_init(|| badge_items(vnotch_core::i18n::defaults::ADDED_KEYS))
}

pub(crate) fn new_setting_keys() -> Vec<&'static str> {
    let mut keys = Vec::new();
    for item in new_items() {
        let nav = SECTIONS[item.section as usize].1;
        if !keys.contains(&nav) {
            keys.push(nav);
        }
        keys.push(item.key);
    }
    keys
}

pub(in crate::settings_view) fn badge_for_action(action: Action) -> Option<&'static str> {
    if let Action::Page(section) = action {
        return Some(SECTIONS[section as usize].1);
    }
    new_items().iter().find_map(|item| {
        let matches = match (item.control, action) {
            (Control::UsageChoices(flag, _), Action::Choose(field, _)) => {
                std::ptr::fn_addr_eq(flag.write, field)
            }
            (Control::Select(a), Action::Dropdown(b)) => a == b,
            (Control::Input(a), Action::Focus(b)) => a == b,
            (Control::Color(a), Action::Swatch(b, _)) => a == b,
            (Control::Canvas, Action::Canvas)
            | (Control::UltimateGpu, Action::UltimateGpu)
            | (Control::Tabs, Action::Tab(_))
            | (Control::Skin, Action::Dropdown(Choice::Skin))
            | (Control::Presets, Action::Preset(_)) => true,
            _ => false,
        };
        matches.then_some(item.key)
    })
}

impl Item {
    fn visible(self, data: &NotchSettings) -> bool {
        if self.section == Section::Skins && !matches!(self.control, Control::Skin) {
            return data.notch_style.eq_ignore_ascii_case("liquidglass");
        }
        match self.control {
            Control::Input(Entry::Youtube) => data.enable_you_tube_api,
            Control::Select(Choice::Currency) => data.enable_currency_conversion,
            _ => true,
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Mirror the parent gates of the original controls"
    )]
    fn enabled(self, data: &NotchSettings) -> bool {
        if let Control::Range(Slider::Glass(field)) = self.control {
            return field.enabled(data);
        }
        match self.key {
            "settings.dynamicIslandWidth" | "settings.dynamicIslandHeight" => {
                data.enable_dynamic_island_mode
            }
            "settings.interactionSoundVolume" => data.enable_interaction_sounds,
            "settings.expandDelay" => data.enable_hover_expand,
            "settings.idleAutoHideDelay" => data.enable_idle_auto_hide,
            "settings.autoDismissNotify" => data.show_system_notifications,
            "settings.notificationDuration" => {
                data.show_system_notifications && data.auto_dismiss_notifications
            }
            "settings.manualCity" => data.enable_weather,
            "settings.enableSubjectBlur" | "settings.blurBrightness" => {
                data.enable_blur_effects && data.show_media_art_background
            }
            "settings.enableSpotifyCanvas" => {
                data.enable_spotify_lyrics && !data.enable_local_only_mode
            }
            "settings.spotifyCanvasBrightness" => {
                data.enable_spotify_lyrics
                    && data.enable_spotify_canvas
                    && data.allow_online_canvas
                    && !data.enable_local_only_mode
            }
            "settings.lyricsDarkOverlay" | "settings.brightenDarkLyricsBackground" => {
                data.enable_spotify_lyrics || data.enable_you_tube_subtitles
            }
            "settings.ignoreYouTubeAutoSubtitles" | "settings.subtitlePriority" => {
                data.enable_you_tube_subtitles
            }
            "settings.privacy.onlineArtwork"
            | "settings.privacy.onlineLyrics"
            | "settings.privacy.ai"
            | "settings.privacy.subtitles"
            | "settings.privacy.weather"
            | "settings.privacy.autoUpdates"
            | "settings.updates.prerelease"
            | "settings.checkUpdate" => !data.enable_local_only_mode,
            "settings.animationFps" => !data.auto_animation_fps,
            "settings.controlCenter.showBatteryPercentage" | "settings.batteryDevice" => {
                data.show_battery_indicator
            }
            "aiUsage.trackCodex" | "aiUsage.trackClaude" => data.enable_ai_usage_monitoring,
            "settings.trayCaptureDelay" => {
                data.clipboard_capture_text
                    || data.clipboard_capture_images
                    || data.clipboard_capture_files
            }
            _ => match self.section {
                Section::Translation => {
                    self.key == "translation.enable" || data.enable_live_translation
                }
                Section::Spotlight => {
                    self.key == "settings.enableSpotlight" || data.enable_spotlight
                }
                _ => true,
            },
        }
    }

    fn hint(self) -> SharedText {
        match self.key {
            "aiUsage.enable" => static_text("aiUsage.hint"),
            "translation.currencyEnable" => static_text("translation.currencyHint"),
            "translation.modelTitle" => static_text("translation.modelSourceHint"),
            "translation.source" => static_text(""),
            key if key.starts_with("translation.") => Cow::Owned(format!("{key}Hint")),
            key => Cow::Owned(format!("{key}.hint")),
        }
    }
}

pub(in crate::settings_view) type PendingIndex =
    crossbeam_channel::Receiver<(LocaleService, Index)>;

struct IndexBuilder {
    arena: String,
    dynamic_rows: Vec<(usize, String)>,
    items: Vec<Item>,
    spans: Vec<SearchRowSpan>,
}

impl IndexBuilder {
    fn new() -> Self {
        Self {
            arena: String::with_capacity(32768),
            dynamic_rows: Vec::new(),
            items: Vec::new(),
            spans: Vec::new(),
        }
    }

    fn add_section(
        &mut self,
        (section, section_text): (Section, &str),
        (editor, locale): (&Editor, &LocaleService),
    ) {
        for (title, control) in controls(section) {
            let item = Item {
                section,
                key: title,
                control,
            };
            if matches!(
                control,
                Control::Select(
                    Choice::Battery
                        | Choice::Camera
                        | Choice::Speaker
                        | Choice::Monitor
                        | Choice::Model
                )
            ) {
                self.dynamic_rows
                    .push((self.items.len(), section_text.to_owned()));
                self.spans.push(SearchRowSpan::default());
            } else {
                self.spans.push(Index::append_row(
                    &mut self.arena,
                    item,
                    section_text,
                    (editor, locale),
                ));
            }
            self.items.push(item);
        }
    }
}

pub(in crate::settings_view) struct Index {
    arena: String,
    fixed_len: usize,
    dynamic_rows: Vec<(usize, String)>,
    spans: Vec<SearchRowSpan>,
    filtered_spans: Vec<SearchRowSpan>,
    items: SharedSlice<Item>,
    devices: crate::devices::Devices,
    battery: String,
    hardware: Option<(f64, f64, usize)>,
    model_names: Vec<String>,
    query: String,
    visibility: Vec<bool>,
    matches: SharedSlice<Item>,
}

impl Index {
    pub(in crate::settings_view) fn prepare(
        language: String,
        battery_device_id: String,
    ) -> std::io::Result<PendingIndex> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-search".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let locale = LocaleService::new(&[]);
                locale.set_language(&language);
                // Only these two settings affect the initial option labels. Device
                // discovery and visibility are reconciled against the live draft.
                let data = NotchSettings {
                    language,
                    battery_device_id,
                    ..NotchSettings::default()
                };
                let editor = Editor::new(&data, Section::Appearance);
                let index = Self::build(&editor, &locale);
                let _ = tx.send((locale, index));
            })?;
        Ok(rx)
    }

    pub(in crate::settings_view) fn refresh(
        cached: &mut Option<Self>,
        editor: &Editor,
        locale: &LocaleService,
    ) {
        let index = cached.get_or_insert_with(|| Self::build(editor, locale));
        if index.battery != editor.data.battery_device_id
            || !index.devices.same_search_options(&editor.devices)
            || index.hardware != editor.hardware
            || !index
                .model_names
                .iter()
                .eq(editor.model.custom.values().map(|model| &model.name))
        {
            index.refresh_options(editor, locale);
        }
        index.select(editor, &editor.input.query);
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for immutable settings search catalog"
    )]
    fn items_shared(&self) -> SharedSlice<Item> {
        Arc::clone(&self.items)
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for immutable settings search matches"
    )]
    fn matches_shared(&self) -> SharedSlice<Item> {
        Arc::clone(&self.matches)
    }

    fn build(editor: &Editor, locale: &LocaleService) -> Self {
        let mut builder = IndexBuilder::new();
        for (section, key) in SECTIONS {
            let mut section_text = format!("{section:?}");
            append_translations(&mut section_text, locale, key);
            let section_text = normalize(&section_text, None);
            builder.add_section((section, &section_text), (editor, locale));
        }
        let fixed_len = builder.arena.len();
        let mut index = Self {
            arena: builder.arena,
            fixed_len,
            dynamic_rows: builder.dynamic_rows,
            filtered_spans: Vec::with_capacity(builder.spans.len()),
            spans: builder.spans,
            items: share_slice(builder.items),
            devices: crate::devices::Devices::default(),
            battery: String::new(),
            hardware: None,
            model_names: Vec::new(),
            query: String::new(),
            visibility: Vec::new(),
            matches: share_slice(Vec::new()),
        };
        index.refresh_options(editor, locale);
        index
    }

    fn refresh_options(&mut self, editor: &Editor, locale: &LocaleService) {
        // Keep the original WPF row order for scoring, but replace the variable
        // portion in one suffix as devices, recommendations and custom models arrive.
        self.devices.clone_from(&editor.devices);
        self.battery.clone_from(&editor.data.battery_device_id);
        self.hardware = editor.hardware;
        self.model_names = editor
            .model
            .custom
            .values()
            .map(|model| model.name.clone())
            .collect();
        self.arena.truncate(self.fixed_len);
        for (row, section) in &self.dynamic_rows {
            self.spans[*row] =
                Self::append_row(&mut self.arena, self.items[*row], section, (editor, locale));
        }
        self.visibility.clear();
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Index titles, option text and localized hints together"
    )]
    fn append_row(
        arena: &mut String,
        item: Item,
        section: &str,
        (editor, locale): (&Editor, &LocaleService),
    ) -> SearchRowSpan {
        let mut title = String::new();
        append_translations(&mut title, locale, item.key);
        let mut description = String::new();
        append_translations(&mut description, locale, &item.hint());
        append_extra_keywords(&mut description, item.key, (editor, locale));
        match item.control {
            Control::UsageChoices(_, labels) => {
                for label in labels {
                    if label.starts_with("aiUsage.") {
                        append_translations(&mut description, locale, label);
                    } else {
                        description.push(' ');
                        description.push_str(label);
                    }
                }
            }
            Control::Tray => {
                for &(key, _) in rows(Section::FileTray) {
                    append_translations(&mut title, locale, key);
                }
                for (key, _) in super::TRAY_SLIDERS {
                    append_translations(&mut title, locale, key);
                    append_translations(&mut description, locale, &format!("{key}.hint"));
                }
            }
            Control::Tabs => {
                for key in [
                    "nav.media",
                    "nav.clipboard",
                    "nav.timer",
                    "nav.audio",
                    "nav.camera",
                    "nav.aiUsage",
                    "settings.tab.reset",
                ] {
                    append_translations(&mut description, locale, key);
                }
            }
            Control::Languages => {
                append_translations(&mut title, locale, "translation.target");
                for choice in [Choice::Source, Choice::Target] {
                    add_options(&mut title, choice, editor, locale);
                }
            }
            Control::Subtitles => {
                for id in ["native", "english", "auto"] {
                    append_translations(&mut title, locale, &format!("settings.subtitleMode.{id}"));
                    title.push(' ');
                    title.push_str(id);
                }
            }
            Control::Skin => {
                append_translations(&mut description, locale, "settings.skin.warning");
                add_options(&mut title, Choice::Skin, editor, locale);
            }
            Control::Select(choice) => {
                if choice == Choice::Currency {
                    add_options(&mut description, choice, editor, locale);
                } else {
                    add_options(&mut title, choice, editor, locale);
                }
                if choice == Choice::Battery {
                    title.push(' ');
                    title.push_str(vnotch_core::settings::AUTO_BLUETOOTH_BATTERY_DEVICE_ID);
                }
                if choice == Choice::Language {
                    for language in locale.available_languages() {
                        title.push(' ');
                        title.push_str(&language.code);
                        title.push(' ');
                        title.push_str(english_name(&language.code));
                    }
                }
            }
            _ => {}
        }
        append_normalized(arena, section, &title, &description)
    }

    pub(in crate::settings_view) fn changes_empty_state(
        &mut self,
        editor: &Editor,
        next: &str,
    ) -> bool {
        let was_empty = self.matches.is_empty();
        self.select(editor, next);
        self.matches.is_empty() != was_empty
    }

    fn select(&mut self, editor: &Editor, query: &str) {
        let query = query.trim();
        let visible = self.items.iter().map(|item| item.visible(&editor.data));
        if query == self.query && visible.clone().eq(self.visibility.iter().copied()) {
            return;
        }
        query.clone_into(&mut self.query);
        self.visibility.clear();
        self.visibility.extend(visible);
        // Filter before scoring, so a hidden title cannot mask a visible description match.
        self.filtered_spans.clear();
        self.filtered_spans.extend_from_slice(&self.spans);
        for (span, shown) in self.filtered_spans.iter_mut().zip(&self.visibility) {
            if !shown {
                *span = SearchRowSpan::default();
            }
        }
        let matched = evaluate_batch(
            &self.arena,
            &self.filtered_spans,
            query,
            Some(&DefaultUnicodeNormalizer),
        )
        .matches
        .into_iter()
        .map(|result| self.items[result.row_index])
        .collect();
        self.matches = share_slice(matched);
    }
}

// Each content string starts with its title, and is itself the suffix of the
// combined field. Share those bytes across the three scoring spans.
fn append_normalized(arena: &mut String, section: &str, title: &str, hint: &str) -> SearchRowSpan {
    let title = normalize(title, None);
    let hint = normalize(hint, None);
    let combined_offset = arena.len();
    arena.push_str(section);
    arena.push(' ');
    let content_offset = arena.len();
    arena.push_str(&title);
    if !title.is_empty() && !hint.is_empty() {
        arena.push(' ');
    }
    arena.push_str(&hint);
    SearchRowSpan {
        title_offset: content_offset,
        title_len: title.len(),
        content_offset,
        content_len: arena.len() - content_offset,
        combined_offset,
        combined_len: arena.len() - combined_offset,
    }
}

fn append_translations(text: &mut String, locale: &LocaleService, key: &str) {
    let value = locale.get(key);
    if value != key {
        for translation in locale.find_translations(&value) {
            text.push(' ');
            text.push_str(&translation);
        }
    }
}

fn append_translation_keys(description: &mut String, locale: &LocaleService, keys: &[&str]) {
    for key in keys {
        append_translations(description, locale, key);
    }
}

fn extra_keyword_keys(key: &str) -> &'static [&'static str] {
    match key {
        "settings.idleWidget" => &[
            "settings.idleWidget.showSeconds",
            "settings.idleWidget.showDate",
            "settings.idleWidget.hoverOnly",
            "settings.opacity",
        ],
        "translation.enable" => &[
            "translation.usageTitle",
            "translation.usageSetup",
            "translation.usageSelection",
            "translation.usageActions",
            "translation.fromClipboard",
            "translation.qualityHint",
        ],
        "aiUsage.palette" => &[
            "aiUsage.statusColors",
            "aiUsage.customColors",
            "aiUsage.colorHint",
        ],
        "settings.idleAutoHide" => &["settings.idleAutoHide.keywords"],
        "settings.idleAutoHideDelay" => &["settings.idleAutoHideDelay.keywords"],
        _ => &[],
    }
}

fn append_advanced_translation_keywords(
    description: &mut String,
    editor: &Editor,
    locale: &LocaleService,
) {
    append_translation_keys(
        description,
        locale,
        &[
            "translation.customPrompt",
            "translation.customImport",
            "translation.customHint",
            "translation.fastPreset",
            "translation.fastHint",
            "translation.advancedReset",
        ],
    );
    add_options(description, Choice::CustomPrompt, editor, locale);
    for field in crate::settings_editor::TUNING {
        if let Some(group) = field.group {
            append_translations(
                description,
                locale,
                &format!("translation.advancedGroup.{group}"),
            );
        }
        append_translations(description, locale, field.key);
    }
}

fn append_lyrics_keywords(description: &mut String, editor: &Editor, locale: &LocaleService) {
    for provider in
        crate::settings_editor::order(&editor.data, crate::settings_editor::List::Lyrics)
    {
        description.push(' ');
        description.push_str(&provider);
    }
    append_translations(description, locale, "settings.lyrics.providers");
    append_translations(description, locale, "settings.lyrics.providers.hint");
}

fn append_extra_keywords(
    description: &mut String,
    key: &str,
    (editor, locale): (&Editor, &LocaleService),
) {
    match key {
        "translation.advanced" => append_advanced_translation_keywords(description, editor, locale),
        "settings.enableSpotifyLyrics" => append_lyrics_keywords(description, editor, locale),
        _ => append_translation_keys(description, locale, extra_keyword_keys(key)),
    }
}

fn add_options(title: &mut String, choice: Choice, editor: &Editor, locale: &LocaleService) {
    for value in choice.options(editor, locale).0 {
        for translation in locale.find_translations(&value) {
            title.push(' ');
            title.push_str(&translation);
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "One entry per searchable settings row in panel order"
)]
fn controls(section: Section) -> Vec<(&'static str, Control)> {
    use Control::{Command, Input, Range, Select, Toggle};
    let mut items = Vec::new();
    if !matches!(section, Section::FileTray | Section::Devices) {
        for &(key, flag) in rows(section) {
            if key != "settings.privacy.canvas" {
                items.push((key, Toggle(flag)));
            }
        }
    }
    match section {
        Section::Appearance => items.extend([
            ("settings.accentColor", Control::Color(0)),
            ("settings.notchFill", Control::Color(1)),
            ("settings.notchBorder", Toggle(flag!(enable_notch_border))),
            ("settings.dynamicIslandMode", Toggle(flag!(enable_dynamic_island_mode))),
            ("settings.dynamicIslandWidth", Range(Slider::IslandWidth)),
            ("settings.dynamicIslandHeight", Range(Slider::IslandHeight)),
            ("settings.width", Range(Slider::Width)),
            ("settings.height", Range(Slider::Height)),
            ("settings.cornerRadius", Range(Slider::Radius)),
            ("settings.opacity", Range(Slider::Opacity)),
            ("settings.navTabs", Control::Tabs),
            ("settings.idleWidget", Select(Choice::Idle)),
            ("settings.expandedWidget", Select(Choice::Expanded)),
            ("settings.clockPageStyle", Select(Choice::ClockStyle)),
            ("settings.mediaArtBackground", Toggle(flag!(show_media_art_background))),
            ("settings.enableSubjectBlur", Toggle(flag!(enable_subject_blur))),
            ("settings.enableSmartCrop", Toggle(flag!(enable_smart_crop))),
            ("settings.blurBrightness", Range(Slider::BlurBrightness)),
        ]),
        Section::Behavior => items.extend([
            ("settings.interactionSoundVolume", Range(Slider::Volume)),
            ("settings.expandDelay", Range(Slider::Hover)),
            ("settings.idleAutoHideDelay", Range(Slider::IdleDelay)),
            ("settings.autoDismissNotify", Toggle(flag!(auto_dismiss_notifications))),
            ("settings.notificationDuration", Range(Slider::NotificationDuration)),
            ("settings.clipboardHotkey", Input(Entry::ClipboardHotkey)),
        ]),
        Section::ControlCenter => {
            items.extend(CONTROL_FLAGS.map(|(key, flag)| (key, Toggle(flag))));
            items.push(("settings.controlCenter.showBatteryPercentage", Toggle(flag!(show_battery_percentage))));
            items.push(("settings.batteryDevice", Select(Choice::Battery)));
        }
        Section::Skins => {
            items.extend([
                ("settings.skin", Control::Skin),
                ("settings.glass.preset", Select(Choice::GlassPreset)),
                ("settings.gpuRefraction", Toggle(super::glass_page::GPU_REFRACTION)),
                ("settings.glass.ultimateGpu", Control::UltimateGpu),
            ]);
            items.extend(crate::settings_glass::FIELDS.map(|field| (field.key(), Range(Slider::Glass(field)))));
        }
        Section::Devices => items.extend([
            ("settings.activeMonitor", Select(Choice::Monitor)),
            ("settings.camera", Select(Choice::Camera)),
            ("settings.visualizerAudio", Select(Choice::Speaker)),
        ]),
        Section::System => items.extend([
            ("settings.language", Select(Choice::Language)),
            ("settings.enableWeather", Toggle(flag!(enable_weather))),
            ("settings.manualCity", Input(Entry::City)),
            ("settings.exportSettings", Command(Action::Transfer(Transfer::Export))),
            ("settings.importSettings", Command(Action::Transfer(Transfer::Import))),
        ]),
        Section::Privacy => items.extend([
            ("settings.privacy.clearSpotlight", Command(Action::ClearHistory)),
            (
                "settings.privacy.clearLog",
                Command(Action::Cleanup(crate::settings::Cleanup::Log)),
            ),
        ]),
        Section::Spotlight => items.extend([
            ("settings.spotlight.defaultMode", Select(Choice::Opening)),
            ("settings.spotlightAi.provider", Select(Choice::Provider)),
            ("settings.spotlightAi.model", Input(Entry::AiModel)),
            ("settings.spotlightAi.key", Input(Entry::AiKey)),
            ("settings.spotlightAi.speed", Range(Slider::AiSpeed)),
        ]),
        Section::Translation => items.extend([
            ("translation.enable", Toggle(flag!(enable_live_translation))),
            ("translation.source", Control::Languages),
            ("translation.modelTitle", Select(Choice::Model)),
            ("translation.auto", Toggle(flag!(auto_live_translation))),
            ("translation.ignoreFullscreen", Toggle(flag!(translation_ignore_fullscreen))),
            ("translation.excludedApps", Input(Entry::ExcludedApps)),
            ("translation.formatText", Toggle(flag!(format_translation_text))),
            ("translation.humanizer", Toggle(flag!(enable_translation_humanizer))),
            ("translation.currencyEnable", Toggle(flag!(enable_currency_conversion))),
            ("translation.currencyTarget", Select(Choice::Currency)),
            ("translation.advanced", Command(Action::Tuning)),
        ]),
        Section::AiUsage => {
            items.extend([
                ("aiUsage.enable", Toggle(flag!(enable_ai_usage_monitoring))),
                ("aiUsage.trackCodex", Toggle(flag!(track_codex_usage))),
                ("aiUsage.trackClaude", Toggle(flag!(track_claude_usage))),
            ]);
            items.extend(super::USAGE_CHOICES.map(|(key, field, labels)| (key, Control::UsageChoices(field, labels))));
            items.extend([
                ("aiUsage.palette", Control::UsagePalette),
                ("aiUsage.barHeight", Range(Slider::UsageBar)),
                ("aiUsage.motion", Range(Slider::Motion)),
            ]);
        }
        Section::FileTray => items.push(("settings.trayAdvanced", Control::Tray)),
        Section::Advanced => items.extend([
            ("settings.enableSpotifyCanvas", Control::Canvas),
            ("settings.spotifyCanvasBrightness", Range(Slider::Brightness)),
            ("settings.lyricsDarkOverlay", Range(Slider::DarkOverlay)),
            ("settings.brightenDarkLyricsBackground", Toggle(flag!(brighten_dark_lyrics_background))),
            ("settings.ignoreYouTubeAutoSubtitles", Toggle(flag!(ignore_you_tube_auto_subtitles))),
            ("settings.subtitlePriority", Control::Subtitles),
            ("settings.youtubeApi", Toggle(flag!(enable_you_tube_api))),
            ("settings.youtubeApiKey", Input(Entry::Youtube)),
        ]),
        Section::Performance => items.extend([
            ("settings.performance.presets", Control::Presets),
            ("settings.animationFps.auto", Toggle(flag!(auto_animation_fps))),
            ("settings.animationFps", Range(Slider::Fps)),
            ("settings.gpuPreference", Select(Choice::Gpu)),
            ("settings.processPriority", Select(Choice::Priority)),
        ]),
        Section::Updates => items.extend([
            ("settings.checkUpdate", Command(Action::CheckUpdates)),
            ("settings.btn.changelog", Command(Action::Changelog)),
            ("settings.reportBug", Command(Action::Link("https://github.com/w0otdev/V-Notch/issues/new"))),
            ("settings.requestFeature", Command(Action::Link("https://github.com/w0otdev/V-Notch/issues/new?labels=enhancement&template=feature_request.md"))),
            ("settings.discussions", Command(Action::Link("https://github.com/w0otdev/V-Notch/discussions"))),
            ("settings.clearCache", Command(Action::Cleanup(crate::settings::Cleanup::Cache))),
        ]),
        Section::Donating => items.extend([
            ("settings.donating", Command(Action::Link("https://www.paypal.com/paypalme/PhuocLe678"))),
            ("settings.donating.otherProjects.vertex.desc", Command(Action::Link("https://github.com/w0otdev/Vertex"))),
            ("settings.donating.otherProjects.scrollv.desc", Command(Action::Link("https://github.com/w0otdev/Scroll-V"))),
        ]),
    }
    items
}

struct Measured {
    item: Item,
    lines: Vec<String>,
    height: f64,
}

#[allow(
    clippy::too_many_lines,
    reason = "Measure and draw each XAML result row using the same control type"
)]
impl Ui<'_> {
    pub(in crate::settings_view) fn results(&mut self, start: f64, index: &Index) -> Result<f64> {
        let matches = &index.matches;
        if matches.is_empty() {
            self.empty_search(start)?;
            return Ok(414.86);
        }
        if matches
            .iter()
            .any(|item| matches!(item.control, Control::Select(Choice::Model)))
        {
            self.feedback.sync_search_model(self.editor);
        }
        let (mut measured, mut height) = self.measure_results(matches, 568.0)?;
        let overflow = height + 16.0 > CONTENT_END - self.top;
        let width = if overflow {
            (measured, height) = self.measure_results(matches, 551.2)?;
            601.2
        } else {
            618.0
        };
        self.control_right = 229.0 + width - 25.0;
        // SearchingCard has its own TranslateTransform. WPF fades small cards as one unit.
        if height <= 260.0 {
            self.reveal((start, height), false, |ui| {
                ui.search_card(start, (width, height), &measured)
            })?;
        } else {
            self.search_card(start, (width, height), &measured)?;
        }
        Ok(height + 16.0)
    }

    fn search_card(
        &mut self,
        start: f64,
        (width, height): (f64, f64),
        measured: &[Measured],
    ) -> Result<()> {
        self.canvas
            .fill([229.0, start, width, height], 18.0, [22; 3]);
        self.canvas.fill(
            [230.0, start + 1.0, width - 2.0, height - 2.0],
            17.0,
            self.card_fill,
        );
        let mut y = start + 13.0;
        // draw_page clips pointer targets after saving the full Tab order.
        for row in measured {
            let enabled = row.item.enabled(&self.editor.data)
                && !(matches!(row.item.control, Control::Command(Action::CheckUpdates))
                    && self.editor.update_busy());
            let count = self.hits.len();
            let opacity = self.canvas.target.opacity;
            if !enabled {
                self.canvas.target.opacity *= match row.item.control {
                    Control::Range(Slider::IslandWidth | Slider::IslandHeight) => 0.4,
                    _ => 0.45,
                };
            }
            self.search_row(row, y)?;
            self.canvas.target.opacity = opacity;
            if !enabled {
                self.hits.truncate(count);
            }
            y += row.height;
        }
        Ok(())
    }

    fn measure_group(
        &mut self,
        width: f64,
        draw: impl FnOnce(&mut Self) -> Result<f64>,
    ) -> Result<f64> {
        let right = self.control_right;
        let clip = self.canvas.target.clip;
        let count = self.hits.len();
        let turn = self.turn.take();
        self.control_right = 254.0 + width;
        self.canvas.target.clip.bottom = 0;
        let height = draw(self);
        self.turn = turn;
        self.control_right = right;
        self.canvas.target.clip = clip;
        self.hits.truncate(count);
        height
    }

    fn measure_results(&mut self, matches: &[Item], width: f64) -> Result<(Vec<Measured>, f64)> {
        let mut measured = Vec::with_capacity(matches.len());
        let mut extent = 34.0;
        for &item in matches {
            let key = if matches!(item.control, Control::Input(Entry::ClipboardHotkey)) {
                Cow::Owned(self.editor.hotkey_hint().to_owned())
            } else {
                item.hint()
            };
            let text = self.locale.get(&key);
            let lines = if text == *key {
                Vec::new()
            } else {
                let hint = text
                    .replace("{0}", &self.locale.get("settings.nav.system"))
                    .replace("{1}", &self.locale.get("settings.nav.privacy"));
                self.wrap_lines(&hint, width, 12.0)?
            };
            let hint = f64::from(u32::try_from(lines.len())?) * 18.0;
            let height = match item.control {
                Control::UsageChoices(field, labels) => self.measure_group(width, |ui| {
                    ui.usage_choices(item.key, field, labels, 254.0, 12.0)
                })?,
                Control::UsagePalette => self.measure_group(width, |ui| ui.usage_palette(12.0))?,
                Control::Select(Choice::Idle) => {
                    114.0 + hint + self.measure_group(width, |ui| ui.idle_options(0.0))?
                }
                Control::Select(Choice::Model) => {
                    self.measure_group(width, |ui| ui.translation_model(-183.0))? + 12.0
                }
                Control::Select(
                    Choice::Battery | Choice::Monitor | Choice::Camera | Choice::Speaker,
                ) => 106.0 + hint,
                Control::Select(_) | Control::Input(_) => 114.0 + hint,
                Control::Languages => 115.0,
                Control::Subtitles => 202.0 + hint,
                Control::Tabs => 414.0 + hint,
                Control::Tray => self.measure_group(width, |ui| ui.tray(0.0))?,
                Control::Skin => {
                    let warning = self.locale.get("settings.skin.warning");
                    let lines = self.canvas.font.private_lines(&warning, 12.0, width)?;
                    122.0 + hint + f64::from(u32::try_from(lines.len())?) * 14.32
                }
                Control::Range(Slider::IslandWidth | Slider::IslandHeight) => 101.0 + hint,
                Control::Range(_) => 105.0 + hint,
                Control::Color(index) => {
                    if index == 1 {
                        162.0 + hint + self.notch_error_height(0, width)?
                    } else {
                        110.0 + hint
                    }
                }
                Control::Presets => self.measure_group(width, |ui| ui.presets(0.0))? + 10.0,
                Control::Command(Action::Tuning) => {
                    self.measure_group(width, |ui| ui.tuning(12.0))? + 14.0
                }
                Control::Toggle(_) if item.key == "translation.enable" => {
                    self.measure_group(width, |ui| ui.translation_intro(-13.0))? + 66.0
                }
                Control::Toggle(_) if item.key == "settings.notchBorder" => {
                    72.0 + hint + self.measure_group(width, |ui| ui.border_options(0.0))?
                }
                Control::Toggle(_) if item.key == "settings.enableSpotifyLyrics" => {
                    let provider_hint = self.wrap_lines(
                        &self.locale.get("settings.lyrics.providers.hint"),
                        445.2,
                        12.0,
                    )?;
                    let count = crate::settings_editor::order(
                        &self.editor.data,
                        crate::settings_editor::List::Lyrics,
                    )
                    .len();
                    122.0
                        + hint
                        + 18.0 * f64::from(u32::try_from(provider_hint.len())?)
                        + 66.0 * f64::from(u32::try_from(count)?)
                }
                Control::Command(_) => 74.0 + hint,
                Control::Toggle(_) | Control::Canvas | Control::UltimateGpu => 72.0 + hint,
            };
            measured.push(Measured {
                item,
                lines,
                height,
            });
            extent += height;
        }
        Ok((measured, extent))
    }

    fn empty_search(&mut self, top: f64) -> Result<()> {
        self.component(top + 32.0, 156.0, |ui| {
            ui.canvas
                .menu_text("404", (257.0, top + 105.0, 535.0), (144.0, [232; 3]))
        })?;
        self.text(
            "settings.search.noResults",
            261.0,
            top + 226.32,
            558.0,
            24.0,
            TEXT,
        )?;
        self.component(top + 251.64, 16.71, |ui| {
            ui.canvas.menu_text(
                &format!("“{}”", ui.editor.input.query.trim()),
                (261.0, top + 259.0, 558.0),
                (14.0, [176; 3]),
            )
        })?;
        self.text(
            "settings.search.emptyHint",
            261.0,
            top + 283.1,
            558.0,
            13.0,
            MUTED,
        )?;
        let label = self.locale.get("settings.search.clear");
        let width = (self.canvas.font.label(&label, 13.0)?.advance / self.canvas.target.scale
            + 28.0)
            .max(132.0);
        self.button(
            [261.0, top + 320.86, width, 42.0],
            "settings.search.clear",
            Action::ClearSearch,
            true,
        )
    }

    fn search_row(&mut self, row: &Measured, y: f64) -> Result<()> {
        let key = row.item.key;
        let width = self.control_right - 254.0;
        let label = |ui: &mut Self| {
            ui.component(y + 12.0, 22.0, |ui| {
                let title = ui.locale.get(key);
                let width = ui.badged_width(key, &title, (254.0, y + 25.0, width), 14.0)?;
                ui.canvas
                    .menu_text(&title, (254.0, y + 25.0, width), (14.0, TEXT))
            })
        };
        match row.item.control {
            Control::UsageChoices(field, labels) => {
                self.usage_choices(key, field, labels, 254.0, y + 12.0)?;
            }
            Control::UsagePalette => {
                self.usage_palette(y + 12.0)?;
            }
            Control::Toggle(_) if key == "translation.enable" => {
                self.translation_intro(y - 13.0)?;
            }
            Control::Toggle(flag) => {
                self.flag(key, 254.0, y + 30.0, flag)?;
                let h = self.render_lines(&row.lines, (254.0, y + 62.0), 12.0, 18.0)?;
                if key == "settings.notchBorder" {
                    self.border_options(y + 48.0 + h)?;
                } else if key == "settings.enableSpotifyLyrics" {
                    let hint = self.wrap_lines(
                        &self.locale.get("settings.lyrics.providers.hint"),
                        445.2,
                        12.0,
                    )?;
                    self.lyrics_providers(y + 72.0 + h, &hint)?;
                }
            }
            Control::Select(Choice::Model) => {
                self.translation_model(y - 183.0)?;
            }
            Control::Select(choice) => {
                label(self)?;
                let h = self.render_lines(&row.lines, (254.0, y + 48.0), 12.0, 18.0)?;
                let pad = if matches!(
                    choice,
                    Choice::Battery | Choice::Monitor | Choice::Camera | Choice::Speaker
                ) {
                    46.0
                } else {
                    54.0
                };
                self.combo([254.0, y + pad + h, width, 44.0], choice)?;
                if choice == Choice::Idle {
                    self.idle_options(y + pad + h + 44.0)?;
                }
            }
            Control::Range(slider) => {
                self.slider(slider, key, 254.0, y + 12.0)?;
            }
            Control::Input(entry) => {
                label(self)?;
                self.field(entry, y + 46.0)?;
                self.render_lines(&row.lines, (254.0, y + 108.0), 12.0, 18.0)?;
            }
            Control::Tabs => {
                self.tabs(y + 12.0)?;
            }
            Control::Skin => self.skins(y - 13.0)?,
            Control::UltimateGpu => {
                self.ultimate_gpu(254.0, y + 30.0)?;
                self.render_lines(&row.lines, (254.0, y + 62.0), 12.0, 18.0)?;
            }
            Control::Tray => {
                self.tray(y - 13.0)?;
            }
            Control::Languages => {
                self.canvas.fill([254.0, y, width, 1.0], 0.0, [28; 3]);
                let half = (width - 16.0) / 2.0;
                for (x, name, choice) in [
                    (254.0, key, Choice::Source),
                    (270.0 + half, "translation.target", Choice::Target),
                ] {
                    self.text(name, x, y + 30.0, half, 14.0, TEXT)?;
                    self.combo([x, y + 47.0, half, 44.0], choice)?;
                }
            }
            Control::Subtitles => {
                label(self)?;
                let h = self.render_lines(&row.lines, (254.0, y + 48.0), 12.0, 18.0)?;
                self.subtitle_rows(254.0, y + 48.0 + h)?;
            }
            Control::Color(index) => {
                label(self)?;
                let h = self.render_lines(&row.lines, (254.0, y + 48.0), 12.0, 18.0)?;
                self.swatches(index, y + 70.0 + h)?;
            }
            Control::Canvas => {
                let data = &self.editor.data;
                self.text(key, 254.0, y + 31.8, width - 80.0, 14.0, TEXT)?;
                self.switch(
                    key,
                    self.control_right - 26.0,
                    y + 30.0,
                    data.enable_spotify_canvas && data.allow_online_canvas,
                );
                self.hits
                    .push(([254.0, y + 12.0, width, 36.0], Action::Canvas));
                self.render_lines(&row.lines, (254.0, y + 62.0), 12.0, 18.0)?;
            }
            Control::Presets => {
                self.presets(y - 13.0)?;
            }
            Control::Command(Action::Tuning) => {
                self.tuning(y + 12.0)?;
            }
            Control::Command(action) => {
                let caption = self.locale.get(key);
                let button = (self.canvas.font.label(&caption, 13.0)?.advance
                    / self.canvas.target.scale
                    + 36.0)
                    .clamp(132.0, width);
                self.button([254.0, y + 12.0, button, 42.0], key, action, false)?;
                self.render_lines(&row.lines, (254.0, y + 68.0), 12.0, 18.0)?;
            }
        }
        Ok(())
    }
}
