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
    Dim,
    Clear,
    Dark,
    Adaptive,
    AdaptContent,
    Contrast,
    ReduceTransparency,
    ReduceMotion,
    LightAngle,
    LightTravel,
    RimShade,
    Hairline,
    OuterEdge,
    LightPower,
    ShadowOffset,
    TintStrength,
    TintRed,
    TintGreen,
    TintBlue,
    LightLift,
    LightLuminance,
    LightLuminanceMix,
    LightLighten,
    LightDarkenTo,
    LightDarken,
    DarkLift,
    DarkLuminance,
    DarkLuminanceMix,
    DarkLighten,
    DarkDarkenTo,
    DarkDarken,
    PowerFactor,
    RefractionA,
    RefractionB,
    RefractionC,
    RefractionD,
    FPower,
    GlowWeight,
    GlowBias,
    GlowEdge0,
    GlowEdge1,
    Tint,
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

pub const FIELDS: [GlassField; 60] = [
    GlassField::Tint,
    GlassField::Dim,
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
    GlassField::Clear,
    GlassField::Dark,
    GlassField::Adaptive,
    GlassField::AdaptContent,
    GlassField::Contrast,
    GlassField::ReduceTransparency,
    GlassField::ReduceMotion,
    GlassField::LightAngle,
    GlassField::LightTravel,
    GlassField::RimShade,
    GlassField::Hairline,
    GlassField::OuterEdge,
    GlassField::LightPower,
    GlassField::ShadowOffset,
    GlassField::TintStrength,
    GlassField::TintRed,
    GlassField::TintGreen,
    GlassField::TintBlue,
    GlassField::LightLift,
    GlassField::LightLuminance,
    GlassField::LightLuminanceMix,
    GlassField::LightLighten,
    GlassField::LightDarkenTo,
    GlassField::LightDarken,
    GlassField::DarkLift,
    GlassField::DarkLuminance,
    GlassField::DarkLuminanceMix,
    GlassField::DarkLighten,
    GlassField::DarkDarkenTo,
    GlassField::DarkDarken,
    GlassField::PowerFactor,
    GlassField::RefractionA,
    GlassField::RefractionB,
    GlassField::RefractionC,
    GlassField::RefractionD,
    GlassField::FPower,
    GlassField::GlowWeight,
    GlassField::GlowBias,
    GlassField::GlowEdge0,
    GlassField::GlowEdge1,
];

impl GlassField {
    pub fn key(self) -> &'static str {
        match self {
            Self::Tint => "settings.glass.tint",
            Self::Dim => "settings.glass.dim",
            Self::Clear => "settings.glass.clear",
            Self::Dark => "settings.glass.dark",
            Self::Adaptive => "settings.glass.adaptive",
            Self::AdaptContent => "settings.glass.adaptContent",
            Self::Contrast => "settings.glass.contrast",
            Self::ReduceTransparency => "settings.glass.reduceTransparency",
            Self::ReduceMotion => "settings.glass.reduceMotion",
            Self::LightAngle => "settings.glass.lightAngle",
            Self::LightTravel => "settings.glass.lightTravel",
            Self::RimShade => "settings.glass.rimShade",
            Self::Hairline => "settings.glass.hairline",
            Self::OuterEdge => "settings.glass.outerEdge",
            Self::LightPower => "settings.glass.lightPower",
            Self::ShadowOffset => "settings.glass.shadowOffset",
            Self::TintStrength => "settings.glass.tintStrength",
            Self::TintRed => "settings.glass.tintRed",
            Self::TintGreen => "settings.glass.tintGreen",
            Self::TintBlue => "settings.glass.tintBlue",
            Self::LightLift => "settings.glass.lightLift",
            Self::LightLuminance => "settings.glass.lightLuminance",
            Self::LightLuminanceMix => "settings.glass.lightLuminanceMix",
            Self::LightLighten => "settings.glass.lightLighten",
            Self::LightDarkenTo => "settings.glass.lightDarkenTo",
            Self::LightDarken => "settings.glass.lightDarken",
            Self::DarkLift => "settings.glass.darkLift",
            Self::DarkLuminance => "settings.glass.darkLuminance",
            Self::DarkLuminanceMix => "settings.glass.darkLuminanceMix",
            Self::DarkLighten => "settings.glass.darkLighten",
            Self::DarkDarkenTo => "settings.glass.darkDarkenTo",
            Self::DarkDarken => "settings.glass.darkDarken",
            Self::PowerFactor => "settings.glass.powerFactor",
            Self::RefractionA => "settings.glass.refractionA",
            Self::RefractionB => "settings.glass.refractionB",
            Self::RefractionC => "settings.glass.refractionC",
            Self::RefractionD => "settings.glass.refractionD",
            Self::FPower => "settings.glass.fPower",
            Self::GlowWeight => "settings.glass.glowWeight",
            Self::GlowBias => "settings.glass.glowBias",
            Self::GlowEdge0 => "settings.glass.glowEdge0",
            Self::GlowEdge1 => "settings.glass.glowEdge1",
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
            Self::LightAngle => (-180, 180, 1),
            Self::LightTravel => (0, 180, 1),
            Self::ShadowOffset => (-40, 40, 1),
            Self::TintRed | Self::TintGreen | Self::TintBlue => (0, 255, 1),
            Self::Clear
            | Self::Dark
            | Self::Adaptive
            | Self::AdaptContent
            | Self::Contrast
            | Self::ReduceTransparency
            | Self::ReduceMotion => (0, 1, 1),
            Self::Tint
            | Self::Dim
            | Self::RimShade
            | Self::Hairline
            | Self::OuterEdge
            | Self::LightPower
            | Self::TintStrength
            | Self::LightLift
            | Self::LightLuminance
            | Self::LightLuminanceMix
            | Self::LightLighten
            | Self::LightDarkenTo
            | Self::LightDarken
            | Self::DarkLift
            | Self::DarkLuminance
            | Self::DarkLuminanceMix
            | Self::DarkLighten
            | Self::DarkDarkenTo
            | Self::DarkDarken => (0, 100, 1),
            Self::PowerFactor => (50, 1000, 1),
            Self::RefractionA => (0, 2000, 1),
            Self::RefractionB => (0, 2000, 1),
            Self::RefractionC => (0, 2000, 1),
            Self::RefractionD => (0, 2000, 1),
            Self::FPower => (10, 1000, 1),
            Self::GlowWeight => (-200, 200, 1),
            Self::GlowBias => (-200, 200, 1),
            Self::GlowEdge0 => (-200, 200, 1),
            Self::GlowEdge1 => (-200, 200, 1),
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
            Self::TargetFps => (0, 240, 1),
        }
    }

    pub fn visible(self, gpu: bool) -> bool {
        match self {
            Self::Tint
            | Self::Blur
            | Self::Refraction
            | Self::EdgeBend
            | Self::Chrom
            | Self::EdgeHighlight
            | Self::ZRadius
            | Self::Opacity
            | Self::ShadowOpacity
            | Self::ShadowSpread
            | Self::TargetFps => true,
            Self::TouchLight
            | Self::Specular
            | Self::Fresnel
            | Self::Distortion
            | Self::Grain
            | Self::Saturation
            | Self::Brightness
            | Self::BevelMode
            | Self::PowerFactor
            | Self::RefractionA
            | Self::RefractionB
            | Self::RefractionC
            | Self::RefractionD
            | Self::FPower
            | Self::GlowWeight
            | Self::GlowBias
            | Self::GlowEdge0
            | Self::GlowEdge1 => !gpu,
            _ => gpu,
        }
    }

    pub fn enabled(self, data: &NotchSettings) -> bool {
        match self {
            Self::ShadowOpacity | Self::ShadowSpread | Self::ShadowOffset => data.enable_shadow,
            _ => true,
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::LightAngle | Self::LightTravel => "°",
            Self::Clear
            | Self::Dark
            | Self::Adaptive
            | Self::AdaptContent
            | Self::Contrast
            | Self::ReduceTransparency
            | Self::ReduceMotion
            | Self::TintRed
            | Self::TintGreen
            | Self::TintBlue => "",
            Self::ShadowOffset => " pt",
            Self::TargetFps => " fps",
            Self::BevelMode => "",
            Self::ShadowSpread => " px",
            _ => "%",
        }
    }

    pub fn read(self, config: &LiquidGlassConfig) -> i32 {
        let advanced = &config.advanced;
        let base = if config.variant == 1 {
            liquid_rust::Material::clear()
        } else {
            liquid_rust::Material::regular()
        };
        let percent = |value: f32| round_to_i32_ties_even(f64::from(value) * 100.);
        match self {
            Self::Dim => config.dim_percent(true),
            Self::Clear => config.variant,
            Self::Dark => i32::from(advanced.dark_face.unwrap_or(true)),
            Self::Adaptive => i32::from(advanced.adaptive.unwrap_or(base.adaptive)),
            Self::AdaptContent => i32::from(advanced.adapt_to_content.unwrap_or(true)),
            Self::Contrast => i32::from(advanced.increase_contrast.unwrap_or(false)),
            Self::ReduceTransparency => i32::from(advanced.reduce_transparency.unwrap_or(false)),
            Self::ReduceMotion => i32::from(advanced.reduce_motion.unwrap_or(false)),
            Self::LightAngle => advanced.light_angle.unwrap_or(0),
            Self::LightTravel => advanced.light_travel.unwrap_or(18),
            Self::RimShade => advanced.rim_shade.unwrap_or(percent(base.rim_shade)),
            Self::Hairline => advanced.hairline.unwrap_or(percent(base.hairline)),
            Self::OuterEdge => advanced.outer_edge.unwrap_or(percent(
                base.edge + crate::glass::gpu::scalar(config.fresnel * 0.25),
            )),
            Self::LightPower => advanced.light_power.unwrap_or(percent(
                (base.specular + crate::glass::gpu::scalar(config.specular)).min(1.),
            )),
            Self::ShadowOffset => advanced.shadow_offset.unwrap_or(0),
            Self::TintStrength => advanced.tint_strength.unwrap_or(0),
            Self::TintRed => advanced.tint_red.unwrap_or(255),
            Self::TintGreen => advanced.tint_green.unwrap_or(255),
            Self::TintBlue => advanced.tint_blue.unwrap_or(255),
            Self::LightLift => advanced.light_lift.unwrap_or(percent(base.light_tone.lift)),
            Self::LightLuminance => advanced
                .light_luminance
                .unwrap_or(percent(base.light_tone.luminance)),
            Self::LightLuminanceMix => advanced
                .light_luminance_mix
                .unwrap_or(percent(base.light_tone.luminance_mix)),
            Self::LightLighten => advanced
                .light_lighten
                .unwrap_or(percent(base.light_tone.lighten)),
            Self::LightDarkenTo => advanced
                .light_darken_to
                .unwrap_or(percent(base.light_tone.darken_to)),
            Self::LightDarken => advanced
                .light_darken
                .unwrap_or(percent(base.light_tone.darken)),
            Self::DarkLift => advanced.dark_lift.unwrap_or(percent(base.dark_tone.lift)),
            Self::DarkLuminance => advanced
                .dark_luminance
                .unwrap_or(percent(base.dark_tone.luminance)),
            Self::DarkLuminanceMix => advanced
                .dark_luminance_mix
                .unwrap_or(percent(base.dark_tone.luminance_mix)),
            Self::DarkLighten => advanced
                .dark_lighten
                .unwrap_or(percent(base.dark_tone.lighten)),
            Self::DarkDarkenTo => advanced
                .dark_darken_to
                .unwrap_or(percent(base.dark_tone.darken_to)),
            Self::DarkDarken => advanced
                .dark_darken
                .unwrap_or(percent(base.dark_tone.darken)),
            Self::PowerFactor => round_to_i32_ties_even(config.power_factor * 100.),
            Self::RefractionA => round_to_i32_ties_even(config.refraction_a * 100.),
            Self::RefractionB => round_to_i32_ties_even(config.refraction_b * 100.),
            Self::RefractionC => round_to_i32_ties_even(config.refraction_c * 100.),
            Self::RefractionD => round_to_i32_ties_even(config.refraction_d * 100.),
            Self::FPower => round_to_i32_ties_even(config.f_power * 100.),
            Self::GlowWeight => round_to_i32_ties_even(config.glow_weight * 100.),
            Self::GlowBias => round_to_i32_ties_even(config.glow_bias * 100.),
            Self::GlowEdge0 => round_to_i32_ties_even(config.glow_edge0 * 100.),
            Self::GlowEdge1 => round_to_i32_ties_even(config.glow_edge1 * 100.),
            Self::Tint => round_to_i32_ties_even(config.glass_tint * 100.0),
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
            Self::Tint => config.glass_tint = ratio,
            Self::Dim => config.advanced.dim = Some(value),
            Self::Clear => {
                config.variant = value;
                config.custom_regular = value == 0;
            }
            Self::Dark => config.advanced.dark_face = Some(value != 0),
            Self::Adaptive => config.advanced.adaptive = Some(value != 0),
            Self::AdaptContent => config.advanced.adapt_to_content = Some(value != 0),
            Self::Contrast => config.advanced.increase_contrast = Some(value != 0),
            Self::ReduceTransparency => config.advanced.reduce_transparency = Some(value != 0),
            Self::ReduceMotion => config.advanced.reduce_motion = Some(value != 0),
            Self::LightAngle => config.advanced.light_angle = Some(value),
            Self::LightTravel => config.advanced.light_travel = Some(value),
            Self::RimShade => config.advanced.rim_shade = Some(value),
            Self::Hairline => config.advanced.hairline = Some(value),
            Self::OuterEdge => config.advanced.outer_edge = Some(value),
            Self::LightPower => config.advanced.light_power = Some(value),
            Self::ShadowOffset => config.advanced.shadow_offset = Some(value),
            Self::TintStrength => config.advanced.tint_strength = Some(value),
            Self::TintRed => config.advanced.tint_red = Some(value),
            Self::TintGreen => config.advanced.tint_green = Some(value),
            Self::TintBlue => config.advanced.tint_blue = Some(value),
            Self::LightLift => config.advanced.light_lift = Some(value),
            Self::LightLuminance => config.advanced.light_luminance = Some(value),
            Self::LightLuminanceMix => config.advanced.light_luminance_mix = Some(value),
            Self::LightLighten => config.advanced.light_lighten = Some(value),
            Self::LightDarkenTo => config.advanced.light_darken_to = Some(value),
            Self::LightDarken => config.advanced.light_darken = Some(value),
            Self::DarkLift => config.advanced.dark_lift = Some(value),
            Self::DarkLuminance => config.advanced.dark_luminance = Some(value),
            Self::DarkLuminanceMix => config.advanced.dark_luminance_mix = Some(value),
            Self::DarkLighten => config.advanced.dark_lighten = Some(value),
            Self::DarkDarkenTo => config.advanced.dark_darken_to = Some(value),
            Self::DarkDarken => config.advanced.dark_darken = Some(value),
            Self::PowerFactor => config.power_factor = ratio,
            Self::RefractionA => config.refraction_a = ratio,
            Self::RefractionB => config.refraction_b = ratio,
            Self::RefractionC => config.refraction_c = ratio,
            Self::RefractionD => config.refraction_d = ratio,
            Self::FPower => config.f_power = ratio,
            Self::GlowWeight => config.glow_weight = ratio,
            Self::GlowBias => config.glow_bias = ratio,
            Self::GlowEdge0 => config.glow_edge0 = ratio,
            Self::GlowEdge1 => config.glow_edge1 = ratio,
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
        let (min, max, _) = self.range();
        let value = value.clamp(min, max);
        if !self.enabled(data) || self.read(&data.liquid_glass) == value {
            return;
        }
        if data.liquid_glass_preset != "custom" {
            data.liquid_glass.custom_regular = data.liquid_glass.variant == 0;
        }
        self.write(&mut data.liquid_glass, value);
        "custom".clone_into(&mut data.liquid_glass_preset);
        data.liquid_glass_custom = Some(data.liquid_glass.clone());
    }

    fn load_value(self, previous: Option<i32>, next: &mut LiquidGlassConfig, custom: bool) {
        let value = self.read(next);
        let (min, max, step) = self.range();
        let displayed = if custom || Some(value) == previous {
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
        if displayed != value {
            self.write(next, displayed);
        }
    }
}

pub fn load_controls(data: &mut NotchSettings) {
    if data.liquid_glass_preset != "custom" {
        data.liquid_glass = resolved(data);
    } else if data.liquid_glass_custom.is_none() {
        data.liquid_glass = crate::glass::shell_config(data);
    }
    data.liquid_glass_custom
        .get_or_insert_with(|| data.liquid_glass.clone());
    for field in FIELDS {
        // The initial XAML edge bend is the only non-tick default.
        let previous = (field == GlassField::EdgeBend).then_some(165);
        field.load_value(
            previous,
            &mut data.liquid_glass,
            data.liquid_glass_preset == "custom",
        );
    }
}

pub fn select_preset(data: &mut NotchSettings, index: usize) {
    let Some(&tag) = PRESETS.get(index) else {
        return;
    };
    if data.liquid_glass_preset == tag {
        return;
    }
    data.liquid_glass_custom
        .get_or_insert_with(|| data.liquid_glass.clone());
    tag.clone_into(&mut data.liquid_glass_preset);
    data.liquid_glass = resolved(data);
}

pub(crate) fn resolved(data: &NotchSettings) -> LiquidGlassConfig {
    let current = &data.liquid_glass;
    let tag = data.liquid_glass_preset.as_str();
    let mut next = match tag {
        "frosted" => LiquidGlassConfig {
            blur_amount: 0.25,
            glass_tint: 0.60,
            ..regular()
        },
        "dark" => LiquidGlassConfig {
            dark_glass: true,
            glass_tint: 0.75,
            ..regular()
        },
        "ultrathin" => LiquidGlassConfig {
            blur_amount: 0.05,
            glass_tint: 0.,
            z_radius: 0.18,
            ..clear()
        },
        "thin" => LiquidGlassConfig {
            blur_amount: 0.10,
            glass_tint: 0.25,
            z_radius: 0.22,
            ..clear()
        },
        "regular" => regular(),
        "thick" => LiquidGlassConfig {
            glass_tint: 0.70,
            z_radius: 0.30,
            ..regular()
        },
        "ultrathick" => LiquidGlassConfig {
            blur_amount: 0.20,
            glass_tint: 0.90,
            z_radius: 0.34,
            ..regular()
        },
        "clear" => clear(),
        "custom" => data.liquid_glass_custom.as_ref().unwrap_or(current).clone(),
        _ => return current.clone(),
    };
    next.target_fps = current.target_fps;
    if current.touch_light <= 0.0 && tag != "custom" {
        next.touch_light = 0.0;
    }
    next.use_gpu_refraction = current.use_gpu_refraction;
    next.use_ultimate_gpu = current.use_ultimate_gpu;
    next.hide_from_screen_capture = current.hide_from_screen_capture;
    next.corner_radius = current.corner_radius;
    next.extension_data.clone_from(&current.extension_data);
    next
}

pub(crate) fn regular() -> LiquidGlassConfig {
    LiquidGlassConfig {
        touch_light: 0.40,
        glow_weight: 0.30,
        glow_bias: 0.0,
        glow_edge0: 0.06,
        glow_edge1: 0.0,
        ..LiquidGlassConfig::default()
    }
}

fn clear() -> LiquidGlassConfig {
    LiquidGlassConfig {
        touch_light: 0.45,
        saturation: 0.0,
        shadow_opacity: 0.25,
        shadow_spread: 12,
        variant: 1,
        refraction_a: 0.992,
        refraction_b: 2.332,
        refraction_c: 4.544,
        refraction_d: 6.923,
        f_power: 1.779,
        glow_weight: 0.0,
        glow_bias: 0.0,
        glow_edge0: 0.06,
        glow_edge1: 0.0,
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
        editor.edit(Action::Slider(Slider::Glass(GlassField::Blur)), 0.43);
        editor.edit(
            Action::Slider(Slider::Glass(GlassField::Refraction)),
            70.0 / 150.0,
        );
        editor.edit(Action::Slider(Slider::Glass(GlassField::TargetFps)), 0.5);
        let custom = editor.data.liquid_glass.clone();
        assert_eq!(GlassField::Blur.read(&custom), 43);
        assert_eq!(GlassField::Refraction.read(&custom), 70);
        assert_eq!(custom.target_fps, 120);

        load_controls(&mut editor.data);
        assert_eq!(editor.data.liquid_glass, custom);
        for (index, expected) in [43, 25, 15, 5, 10, 15, 15, 20, 15]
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
                assert_eq!(GlassField::TouchLight.read(config), 0);
                assert_eq!(config.target_fps, 120);
                assert!(config.hide_from_screen_capture && config.use_ultimate_gpu);
                assert!(!config.use_gpu_refraction);
                assert_eq!(
                    config.variant,
                    i32::from(matches!(PRESETS[index], "clear" | "thin" | "ultrathin"))
                );
                assert_eq!(
                    GlassField::Tint.read(config),
                    [50, 60, 75, 0, 25, 50, 70, 90, 50][index]
                );
                assert_eq!(config.dark_glass, PRESETS[index] == "dark");
            }
            assert_eq!(editor.data.liquid_glass_custom.as_ref(), Some(&custom));
        }
        editor.edit(Action::Select(Choice::GlassPreset, 0), 0.0);
        assert_eq!(editor.data.liquid_glass_custom.as_ref(), Some(&custom));
        assert_eq!(editor.data.liquid_glass, custom);
        assert!(initial.value_equals(&editor.cancel()));
    }

    #[test]
    fn regular_and_clear_keep_neutral_plates_and_refract_the_edges() {
        let mut data = NotchSettings::default();
        let defaults = data.liquid_glass.clone();
        select_preset(&mut data, 5);
        let regular = data.liquid_glass.clone();
        select_preset(&mut data, 8);
        let clear = &data.liquid_glass;
        for glass in [&defaults, &regular, clear] {
            assert_eq!(GlassField::Brightness.read(glass), 0);
            assert_eq!(GlassField::Grain.read(glass), 0);
            assert_eq!(GlassField::Distortion.read(glass), 0);
            assert!(glass.refraction >= 1. && glass.edge_bend >= 1.5);
            assert!(glass.z_radius >= 0.20 && glass.chromatic_aberration <= 0.16);
            assert!(glass.shadow_opacity <= 0.4);
        }
        assert_eq!(GlassField::Blur.read(&defaults), 15);
        assert_eq!(GlassField::Blur.read(&regular), 15);
        assert_eq!(GlassField::Blur.read(clear), 15);
        assert_eq!(GlassField::Saturation.read(clear), 0);
        assert_eq!(clear.edge_bend, regular.edge_bend);
        assert_eq!(regular.f_power, 1.0);
        assert_eq!(regular.glow_weight, 0.30);
        assert_eq!(clear.f_power, 1.779);
        assert_eq!(clear.glow_weight, 0.0);
    }

    #[test]
    fn glass_preset_snaps_changed_values_and_edit_preserves_hidden_curve() {
        let mut editor = Editor::new(&NotchSettings::default(), Section::Skins);
        editor.edit(Action::Select(Choice::Skin, 1), 0.0);
        assert_eq!(GlassField::EdgeBend.read(&editor.data.liquid_glass), 150);
        assert_eq!(GlassField::Grain.read(&editor.data.liquid_glass), 0);
        editor.edit(Action::Select(Choice::GlassPreset, 1), 0.0);
        let frosted = &editor.data.liquid_glass;
        assert_eq!(GlassField::EdgeBend.read(frosted), 150);
        assert_eq!(GlassField::ShadowOpacity.read(frosted), 35);
        assert_eq!(GlassField::Brightness.read(frosted), 0);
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
    fn saved_preset_and_tint_edits_use_the_same_native_material() {
        let mut data = NotchSettings::default();
        data.liquid_glass_preset = "regular".into();
        data.liquid_glass.blur_amount = 0.75;
        load_controls(&mut data);
        assert_eq!(GlassField::Blur.read(&data.liquid_glass), 15);
        GlassField::Tint.edit(&mut data, 80);
        let native = crate::glass::shell_config(&data);
        assert_eq!(native.variant, 0);
        assert_eq!(GlassField::Tint.read(&native), 80);
        select_preset(&mut data, 8);
        select_preset(&mut data, 0);
        assert_eq!(data.liquid_glass, native);
    }

    #[test]
    fn touch_light_opt_in_round_trips_through_preset_changes() {
        let mut data = NotchSettings::default();
        GlassField::TouchLight.edit(&mut data, 75);
        select_preset(&mut data, 1);
        assert!(data.liquid_glass.touch_light > 0.);
        select_preset(&mut data, 0);
        assert_eq!(GlassField::TouchLight.read(&data.liquid_glass), 75);
    }

    #[test]
    fn glass_controls_match_the_renderer() {
        assert!(GlassField::Dim.visible(true));
        assert!(!GlassField::Dim.visible(false));
        assert!(GlassField::RefractionA.visible(false));
        assert!(!GlassField::RefractionA.visible(true));
        for gpu in [false, true] {
            assert!(GlassField::Blur.visible(gpu));
            assert!(GlassField::ShadowSpread.visible(gpu));
        }
    }

    #[test]
    fn advanced_glass_survives_preset_switch_and_reload() {
        let mut data = NotchSettings::default();
        select_preset(&mut data, 8);
        assert_eq!(GlassField::Dim.read(&data.liquid_glass), 35);
        for (field, value) in [
            (GlassField::Dim, 0),
            (GlassField::Dark, 0),
            (GlassField::Clear, 0),
            (GlassField::Hairline, 32),
            (GlassField::DarkLift, 17),
            (GlassField::TintRed, 127),
            (GlassField::LightAngle, -65),
        ] {
            field.edit(&mut data, value);
        }
        let saved = data.liquid_glass.clone();
        select_preset(&mut data, 5);
        select_preset(&mut data, 0);
        load_controls(&mut data);
        assert_eq!(data.liquid_glass, saved);
        assert_eq!(crate::glass::shell_config(&data).variant, 0);
        assert_eq!(GlassField::Dim.read(&saved), 0);
        assert_eq!(GlassField::Dark.read(&saved), 0);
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
}
