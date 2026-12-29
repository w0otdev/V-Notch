//! Liquid Glass controls, in the display units used by the settings sliders.
use vnotch_core::foundation::controls::elastic_slider_compute_metrics;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::{LiquidGlassConfig, NotchSettings};

pub const PRESETS: [&str; 9] = [
    "custom",
    "frosted",
    "dark",
    "ultrathin",
    "thin",
    "regular",
    "thick",
    "ultrathick",
    "clear",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassField {
    Blur,
    Refraction,
    EdgeBend,
    Chrom,
    EdgeHighlight,
    TouchLight,
    Specular,
    Fresnel,
    Distortion,
    Grain,
    ZRadius,
    Opacity,
    Saturation,
    Brightness,
    ShadowOpacity,
    ShadowSpread,
    BevelMode,
    TargetFps,
}

pub const FIELDS: [GlassField; 18] = [
    GlassField::Blur,
    GlassField::Refraction,
    GlassField::EdgeBend,
    GlassField::Chrom,
    GlassField::EdgeHighlight,
    GlassField::TouchLight,
    GlassField::Specular,
    GlassField::Fresnel,
    GlassField::Distortion,
    GlassField::Grain,
    GlassField::ZRadius,
    GlassField::Opacity,
    GlassField::Saturation,
    GlassField::Brightness,
    GlassField::ShadowOpacity,
    GlassField::ShadowSpread,
    GlassField::BevelMode,
    GlassField::TargetFps,
];

impl GlassField {
    pub fn key(self) -> &'static str {
        match self {
            Self::Blur => "settings.glass.blur",
            Self::Refraction => "settings.glass.refraction",
            Self::EdgeBend => "settings.glass.edgeBend",
            Self::Chrom => "settings.glass.chrom",
            Self::EdgeHighlight => "settings.glass.edgeHighlight",
            Self::TouchLight => "settings.glass.touchLight",
            Self::Specular => "settings.glass.specular",
            Self::Fresnel => "settings.glass.fresnel",
            Self::Distortion => "settings.glass.distortion",
            Self::Grain => "settings.glass.grain",
            Self::ZRadius => "settings.glass.zRadius",
            Self::Opacity => "settings.glass.opacity",
            Self::Saturation => "settings.glass.saturation",
            Self::Brightness => "settings.glass.brightness",
            Self::ShadowOpacity => "settings.glass.shadowOpacity",
            Self::ShadowSpread => "settings.glass.shadowSpread",
            Self::BevelMode => "settings.glass.bevelMode",
            Self::TargetFps => "settings.glass.targetFps",
        }
    }

    pub fn range(self) -> (i32, i32, i32) {
        match self {
            Self::Blur | Self::Opacity | Self::ShadowOpacity => (0, 100, 5),
            Self::Chrom
            | Self::EdgeHighlight
            | Self::Specular
            | Self::Fresnel
            | Self::Distortion
            | Self::Grain => (0, 100, 2),
            Self::Refraction => (0, 150, 5),
            Self::EdgeBend => (0, 1000, 10),
            Self::TouchLight => (0, 300, 5),
            Self::ZRadius => (5, 60, 1),
            Self::Saturation => (-100, 100, 5),
            Self::Brightness => (-50, 50, 5),
            Self::ShadowSpread => (0, 40, 2),
            Self::BevelMode => (0, 1, 1),
            Self::TargetFps => (0, vnotch_core::glass::policy::MAX_TARGET_FPS, 1),
        }
    }

    pub fn enabled(self, data: &NotchSettings) -> bool {
        match self {
            Self::ShadowOpacity | Self::ShadowSpread => data.enable_shadow,
            Self::TouchLight => data.liquid_glass.use_gpu_refraction,
            _ => true,
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::TargetFps => " fps",
            Self::BevelMode => "",
            Self::ShadowSpread => " px",
            _ => "%",
        }
    }

    pub fn read(self, config: &LiquidGlassConfig) -> i32 {
        match self {
            Self::Blur => round_to_i32_ties_even(config.blur_amount * 100.0),
            Self::Refraction => round_to_i32_ties_even(config.refraction * 100.0),
            Self::EdgeBend => round_to_i32_ties_even(config.edge_bend * 100.0),
            Self::Chrom => round_to_i32_ties_even(config.chromatic_aberration * 100.0),
            Self::EdgeHighlight => round_to_i32_ties_even(config.edge_highlight * 100.0),
            Self::TouchLight => round_to_i32_ties_even(config.touch_light * 100.0),
            Self::Specular => round_to_i32_ties_even(config.specular * 100.0),
            Self::Fresnel => round_to_i32_ties_even(config.fresnel * 100.0),
            Self::Distortion => round_to_i32_ties_even(config.distortion * 100.0),
            Self::Grain => round_to_i32_ties_even(config.noise * 100.0),
            Self::ZRadius => round_to_i32_ties_even(config.z_radius * 100.0),
            Self::Opacity => round_to_i32_ties_even(config.opacity * 100.0),
            Self::Saturation => round_to_i32_ties_even(config.saturation * 100.0),
            Self::Brightness => round_to_i32_ties_even(config.brightness * 100.0),
            Self::ShadowOpacity => round_to_i32_ties_even(config.shadow_opacity * 100.0),
            Self::ShadowSpread => config.shadow_spread,
            Self::BevelMode => config.bevel_mode,
            Self::TargetFps => config.target_fps,
        }
    }

    fn write(self, config: &mut LiquidGlassConfig, value: i32) {
        let ratio = f64::from(value) / 100.0;
        match self {
            Self::Blur => config.blur_amount = ratio,
            Self::Refraction => config.refraction = ratio,
            Self::EdgeBend => config.edge_bend = ratio,
            Self::Chrom => config.chromatic_aberration = ratio,
            Self::EdgeHighlight => config.edge_highlight = ratio,
            Self::TouchLight => config.touch_light = ratio,
            Self::Specular => config.specular = ratio,
            Self::Fresnel => config.fresnel = ratio,
            Self::Distortion => config.distortion = ratio,
            Self::Grain => config.noise = ratio,
            Self::ZRadius => config.z_radius = ratio,
            Self::Opacity => config.opacity = ratio,
            Self::Saturation => config.saturation = ratio,
            Self::Brightness => config.brightness = ratio,
            Self::ShadowOpacity => config.shadow_opacity = ratio,
            Self::ShadowSpread => config.shadow_spread = value,
            Self::BevelMode => config.bevel_mode = value,
            Self::TargetFps => config.target_fps = value,
        }
    }

    pub fn edit(self, data: &mut NotchSettings, value: i32) {
        if !self.enabled(data) || self.read(&data.liquid_glass) == value {
            return;
        }
        self.write(&mut data.liquid_glass, value);
        "custom".clone_into(&mut data.liquid_glass_preset);
        data.liquid_glass_custom = Some(data.liquid_glass.clone());
    }

    // ElasticSlider snaps on ValueChanged only. An unchanged value such as
    // the initial 165% edge bend stays between the two surrounding ticks.
    fn load_value(self, previous: Option<i32>, next: &mut LiquidGlassConfig) {
        let value = self.read(next);
        let (min, max, step) = self.range();
        let displayed = if Some(value) == previous {
            value.clamp(min, max)
        } else {
            let metrics = elastic_slider_compute_metrics(
                f64::from(value),
                f64::from(min),
                f64::from(max),
                f64::from(step),
            );
            round_to_i32_ties_even(metrics.snapped_value)
        };
        self.write(next, displayed);
    }
}

pub fn load_controls(data: &mut NotchSettings) {
    data.liquid_glass_custom
        .get_or_insert_with(|| data.liquid_glass.clone());
    for field in FIELDS {
        // The initial XAML edge bend is the only non-tick default.
        let previous = (field == GlassField::EdgeBend).then_some(165);
        field.load_value(previous, &mut data.liquid_glass);
    }
}

pub fn select_preset(data: &mut NotchSettings, index: usize) {
    let Some(&tag) = PRESETS.get(index) else {
        return;
    };
    if data.liquid_glass_preset == tag {
        return;
    }
    let current = &data.liquid_glass;
    let custom = data
        .liquid_glass_custom
        .get_or_insert_with(|| current.clone());
    let mut next = match tag {
        "frosted" => frosted(),
        "dark" => dark(),
        "ultrathin" => ultrathin(),
        "thin" => thin(),
        "regular" => regular(),
        "thick" => thick(),
        "ultrathick" => ultrathick(),
        "clear" => clear(),
        _ => custom.clone(),
    };
    next.target_fps = current.target_fps;
    next.use_gpu_refraction = current.use_gpu_refraction;
    next.use_ultimate_gpu = current.use_ultimate_gpu;
    next.hide_from_screen_capture = current.hide_from_screen_capture;
    next.corner_radius = current.corner_radius;
    next.extension_data.clone_from(&current.extension_data);
    for field in FIELDS {
        field.load_value(Some(field.read(current)), &mut next);
    }
    tag.clone_into(&mut data.liquid_glass_preset);
    data.liquid_glass = next;
}

// Match the preset factories in SettingsWindow.GlassSettings.cs before
// applying the slider ranges. The hidden refraction curves are persisted too.
fn frosted() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.20,
        refraction: 0.50,
        edge_bend: 1.15,
        chromatic_aberration: 0.08,
        edge_highlight: 0.42,
        touch_light: 0.95,
        specular: 0.22,
        fresnel: 0.58,
        distortion: 0.08,
        z_radius: 0.38,
        opacity: 1.0,
        saturation: -0.10,
        brightness: 0.06,
        shadow_opacity: 0.52,
        shadow_spread: 18,
        bevel_mode: 0,
        variant: 0,
        power_factor: 3.0,
        refraction_a: 0.55,
        refraction_b: 2.0,
        refraction_c: 4.6,
        refraction_d: 5.0,
        f_power: 1.0,
        noise: 0.16,
        glow_weight: 0.60,
        glow_bias: 0.15,
        glow_edge0: 0.08,
        glow_edge1: -0.40,
        ..LiquidGlassConfig::default()
    }
}

fn dark() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.25,
        refraction: 1.05,
        edge_bend: 1.65,
        chromatic_aberration: 0.26,
        edge_highlight: 0.22,
        touch_light: 0.90,
        specular: 0.48,
        fresnel: 0.32,
        distortion: 0.10,
        z_radius: 0.44,
        opacity: 1.0,
        saturation: -0.28,
        brightness: -0.22,
        shadow_opacity: 0.85,
        shadow_spread: 30,
        bevel_mode: 1,
        variant: 0,
        power_factor: 3.0,
        refraction_a: 0.45,
        refraction_b: 2.7,
        refraction_c: 4.2,
        refraction_d: 4.8,
        f_power: 1.2,
        noise: 0.06,
        glow_weight: 0.55,
        glow_bias: 0.10,
        glow_edge0: 0.10,
        glow_edge1: -0.35,
        ..LiquidGlassConfig::default()
    }
}

fn ultrathin() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.10,
        refraction: 0.32,
        edge_bend: 1.05,
        chromatic_aberration: 0.04,
        edge_highlight: 0.30,
        touch_light: 0.85,
        specular: 0.38,
        fresnel: 0.18,
        distortion: 0.015,
        noise: 0.02,
        z_radius: 0.10,
        opacity: 0.96,
        saturation: 0.04,
        brightness: 0.02,
        shadow_opacity: 0.30,
        shadow_spread: 10,
        bevel_mode: 0,
        variant: 0,
        power_factor: 3.0,
        refraction_a: 0.80,
        refraction_b: 1.8,
        refraction_c: 5.6,
        refraction_d: 9.2,
        f_power: 1.0,
        ..LiquidGlassConfig::default()
    }
}

fn thin() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.20,
        refraction: 0.55,
        edge_bend: 1.28,
        chromatic_aberration: 0.10,
        edge_highlight: 0.28,
        touch_light: 0.90,
        specular: 0.36,
        fresnel: 0.28,
        distortion: 0.03,
        noise: 0.04,
        z_radius: 0.18,
        opacity: 1.0,
        saturation: -0.02,
        brightness: 0.0,
        shadow_opacity: 0.50,
        shadow_spread: 15,
        bevel_mode: 0,
        variant: 0,
        power_factor: 3.0,
        refraction_a: 0.70,
        refraction_b: 2.1,
        refraction_c: 5.2,
        refraction_d: 7.6,
        f_power: 1.0,
        ..LiquidGlassConfig::default()
    }
}

fn regular() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.20,
        refraction: 0.80,
        edge_bend: 1.48,
        chromatic_aberration: 0.18,
        edge_highlight: 0.34,
        touch_light: 0.95,
        specular: 0.45,
        fresnel: 0.38,
        distortion: 0.05,
        z_radius: 0.28,
        opacity: 1.0,
        saturation: 0.08,
        brightness: -0.02,
        shadow_opacity: 0.65,
        shadow_spread: 20,
        bevel_mode: 0,
        variant: 0,
        power_factor: 3.0,
        refraction_a: 0.60,
        refraction_b: 2.4,
        refraction_c: 5.0,
        refraction_d: 6.2,
        f_power: 1.1,
        noise: 0.05,
        glow_weight: 0.692,
        glow_bias: 0.12,
        glow_edge0: 0.05,
        glow_edge1: -0.474,
        ..LiquidGlassConfig::default()
    }
}

fn thick() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.35,
        refraction: 1.15,
        edge_bend: 1.95,
        chromatic_aberration: 0.38,
        edge_highlight: 0.42,
        touch_light: 1.05,
        specular: 0.56,
        fresnel: 0.60,
        distortion: 0.15,
        noise: 0.09,
        z_radius: 0.48,
        opacity: 1.0,
        saturation: -0.14,
        brightness: -0.10,
        shadow_opacity: 0.78,
        shadow_spread: 26,
        bevel_mode: 1,
        variant: 0,
        power_factor: 2.6,
        refraction_a: 0.40,
        refraction_b: 2.9,
        refraction_c: 4.0,
        refraction_d: 4.2,
        f_power: 1.35,
        ..LiquidGlassConfig::default()
    }
}

fn ultrathick() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.50,
        refraction: 1.40,
        edge_bend: 2.40,
        chromatic_aberration: 0.55,
        edge_highlight: 0.52,
        touch_light: 1.20,
        specular: 0.72,
        fresnel: 0.78,
        distortion: 0.26,
        noise: 0.14,
        z_radius: 0.60,
        opacity: 1.0,
        saturation: -0.22,
        brightness: -0.16,
        shadow_opacity: 0.90,
        shadow_spread: 34,
        bevel_mode: 1,
        variant: 0,
        power_factor: 2.4,
        refraction_a: 0.30,
        refraction_b: 3.3,
        refraction_c: 3.6,
        refraction_d: 3.5,
        f_power: 1.65,
        ..LiquidGlassConfig::default()
    }
}

fn clear() -> LiquidGlassConfig {
    LiquidGlassConfig {
        blur_amount: 0.05,
        refraction: 0.88,
        edge_bend: 1.45,
        chromatic_aberration: 0.12,
        edge_highlight: 0.46,
        touch_light: 1.10,
        specular: 0.68,
        fresnel: 0.26,
        distortion: 0.01,
        noise: 0.0,
        z_radius: 0.16,
        opacity: 1.0,
        saturation: 0.16,
        brightness: 0.05,
        shadow_opacity: 0.22,
        shadow_spread: 10,
        bevel_mode: 0,
        variant: 1,
        power_factor: 3.0,
        refraction_a: 0.65,
        refraction_b: 2.6,
        refraction_c: 5.2,
        refraction_d: 7.2,
        f_power: 1.0,
        ..LiquidGlassConfig::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_editor::{Action, Choice, Editor, Section, Slider};
    use vnotch_core::i18n::LocaleService;

    #[test]
    fn glass_presets_keep_custom_optics_and_device_preferences_across_locales() {
        let mut initial = NotchSettings::default();
        initial.liquid_glass.hide_from_screen_capture = true;
        initial.liquid_glass.use_ultimate_gpu = true;
        initial.liquid_glass.use_gpu_refraction = false;
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(&initial, Section::Skins);
        editor.edit(Action::Select(Choice::Skin, 1), 0.0);
        editor.edit(Action::Slider(Slider::Glass(GlassField::Blur)), 0.4);
        editor.edit(
            Action::Slider(Slider::Glass(GlassField::Refraction)),
            70.0 / 150.0,
        );
        editor.edit(Action::Slider(Slider::Glass(GlassField::TargetFps)), 0.5);
        let custom = editor.data.liquid_glass.clone();
        assert_eq!(GlassField::Blur.read(&custom), 40);
        assert_eq!(GlassField::Refraction.read(&custom), 70);
        assert_eq!(custom.target_fps, 275);

        for (index, expected) in [40, 20, 25, 10, 20, 20, 35, 50, 5]
            .into_iter()
            .enumerate()
            .skip(1)
        {
            assert!(editor.edit(Action::Select(Choice::GlassPreset, index), 0.0));
            for language in ["vi", "ja", "en"] {
                locale.set_language(language);
                let (items, selected) = Choice::GlassPreset.options(&editor, &locale);
                assert_eq!(items.len(), 9);
                assert_eq!(selected, Some(index));
                let config = &editor.data.liquid_glass;
                assert_eq!(GlassField::Blur.read(config), expected);
                assert_eq!(config.target_fps, 275);
                assert!(config.hide_from_screen_capture && config.use_ultimate_gpu);
                assert!(!config.use_gpu_refraction);
                assert_eq!(config.variant, i32::from(PRESETS[index] == "clear"));
            }
            assert_eq!(editor.data.liquid_glass_custom.as_ref(), Some(&custom));
        }
        editor.edit(Action::Select(Choice::GlassPreset, 0), 0.0);
        assert_eq!(editor.data.liquid_glass_custom.as_ref(), Some(&custom));
        // Returning from Clear changes the displayed bend from 150 to 165,
        // so ElasticSlider snaps it to 170 without rewriting the custom slot.
        assert_eq!(
            editor.data.liquid_glass,
            LiquidGlassConfig {
                edge_bend: 1.7,
                ..custom
            }
        );
        assert!(initial.value_equals(&editor.cancel()));
    }

    #[test]
    fn glass_preset_snaps_changed_values_and_edit_preserves_hidden_curve() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Skins);
        editor.edit(Action::Select(Choice::Skin, 1), 0.0);
        assert_eq!(GlassField::EdgeBend.read(&editor.data.liquid_glass), 165);
        assert_eq!(GlassField::Grain.read(&editor.data.liquid_glass), 8);
        editor.edit(Action::Select(Choice::GlassPreset, 1), 0.0);
        let frosted = &editor.data.liquid_glass;
        assert_eq!(GlassField::EdgeBend.read(frosted), 120);
        assert_eq!(GlassField::ShadowOpacity.read(frosted), 50);
        assert_eq!(GlassField::Brightness.read(frosted), 5);
        editor.edit(Action::Select(Choice::GlassPreset, 8), 0.0);
        let mut expected = editor.data.liquid_glass.clone();
        expected.brightness = -0.25;
        editor.edit(Action::Slider(Slider::Glass(GlassField::Brightness)), 0.25);
        assert_eq!(editor.data.liquid_glass_preset, "custom");
        assert_eq!(editor.data.liquid_glass, expected);
        assert_eq!(editor.data.liquid_glass_custom, Some(expected));
        assert_eq!(editor.data.liquid_glass.variant, 1);
    }

    #[test]
    fn glass_slider_limits_round_trip_and_keep_the_original_on_cancel() {
        for field in FIELDS {
            let initial = NotchSettings::default();
            let mut editor = Editor::new(&initial, Section::Skins);
            editor.edit(Action::Select(Choice::Skin, 1), 0.0);
            let slider = Slider::Glass(field);
            let (min, max, _) = slider.range();
            for (fraction, value) in [(1.1, max), (-0.1, min)] {
                editor.edit(Action::Slider(slider), fraction);
                assert_eq!(slider.read(&editor.data), value, "{field:?}");
                assert_eq!(editor.data.liquid_glass_preset, "custom");
            }
            assert!(initial.value_equals(&editor.cancel()));
        }
    }

    #[test]
    fn touch_light_is_gated_on_gpu_refraction() {
        let mut data = NotchSettings::default();
        data.liquid_glass.use_gpu_refraction = true;
        assert!(GlassField::TouchLight.enabled(&data));
        data.liquid_glass.use_gpu_refraction = false;
        assert!(!GlassField::TouchLight.enabled(&data));
        let before = data.liquid_glass.touch_light;
        GlassField::TouchLight.edit(&mut data, 200);
        assert!((data.liquid_glass.touch_light - before).abs() < f64::EPSILON);
    }
}
