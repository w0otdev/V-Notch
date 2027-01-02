use super::{Action, Choice, Flag, GlassField, Result, Slider, TEXT, Ui};
use crate::settings_glass::FIELDS;
use crate::settings_view::CONTENT_END;

pub(super) const GPU_REFRACTION: Flag = Flag {
    read: |s| s.liquid_glass.use_gpu_refraction,
    write: |s| &mut s.liquid_glass.use_gpu_refraction,
};

fn lines_height(lines: &[String], line_height: f64) -> Result<f64> {
    Ok(f64::from(u32::try_from(lines.len())?) * line_height)
}

impl Ui<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "Measure the translated tree once before placing its switches and sliders"
    )]
    pub(in crate::settings_view) fn glass_page(
        &mut self,
        top: f64,
        reveal: f64,
        enabled: bool,
    ) -> Result<f64> {
        let width = self.control_right - 282.0;
        let hint = self.wrap_lines(&self.locale.get("settings.skin.hint"), width + 28.0, 12.0)?;
        let warning = self.locale.get("settings.skin.warning");
        let warning_lines = self
            .canvas
            .font
            .private_lines(&warning, 12.0, width + 28.0)?;
        let tree = top
            + 141.0
            + lines_height(&hint, 18.0)?
            + f64::from(u32::try_from(warning_lines.len())?) * 14.32;
        let collapsed = (tree - top + 10.0).max(202.64);
        if reveal <= 0.0 {
            self.card(top, collapsed);
            self.skins(top)?;
            return Ok(collapsed);
        }
        let advanced = self.wrap_lines(
            &self.locale.get("settings.glass.advancedWarning"),
            width - 4.0,
            12.0,
        )?;
        let gpu = self.wrap_lines(&self.locale.get("settings.gpuRefraction.hint"), width, 12.0)?;
        let ultimate = self.wrap_lines(
            &self.locale.get("settings.glass.ultimateGpu.hint"),
            width,
            12.0,
        )?;
        let extra = if self.editor.data.liquid_glass.use_ultimate_gpu {
            self.wrap_lines(
                &self.locale.get("settings.glass.ultimateGpu.warning"),
                width,
                11.5,
            )?
        } else {
            Vec::new()
        };

        let gpu_y = tree + 146.0 + lines_height(&advanced, 14.32)?;
        let ultimate_y = gpu_y + 74.0 + lines_height(&gpu, 18.0)?;
        let warning_y = ultimate_y + 28.0 + lines_height(&ultimate, 18.0)?;
        let extra_height = if extra.is_empty() {
            0.0
        } else {
            4.0 + lines_height(&extra, 13.72)?
        };
        let sliders = warning_y + 28.0 + extra_height;
        // The bevel row has four DIP less bottom margin than the other rows.
        let native = self.editor.data.liquid_glass.use_gpu_refraction;
        let count = FIELDS
            .into_iter()
            .filter(|field| field.visible(native))
            .count();
        let last = sliders + f64::from(u32::try_from(count - 1)?) * 98.0
            - if GlassField::BevelMode.visible(native) {
                4.0
            } else {
                0.0
            };
        let height = crate::motion::mix(collapsed, last + 111.0 - top, reveal);
        self.card(top, height);
        self.skins(top)?;

        let first = self.hits.len();
        let clip = self.canvas.target.clip;
        let opacity = self.canvas.target.opacity;
        let bottom = top + height - super::CARD_RADIUS;
        self.canvas.target.clip.bottom = clip
            .bottom
            .min(crate::canvas::pixel_bound(
                (bottom + self.canvas.target.origin.1) * self.canvas.target.scale,
            ))
            .max(clip.top);
        self.canvas.target.opacity *= reveal;
        self.branch(282.0, tree + 22.0, 22.0);
        self.text(
            "settings.glass.preset",
            282.0,
            tree + 25.0,
            width,
            14.0,
            TEXT,
        )?;
        self.combo([282.0, tree + 40.0, width, 44.0], Choice::GlassPreset)?;
        let mut y = tree + 113.2;
        for line in &advanced {
            self.canvas
                .menu_text(line, (284.0, y, width - 4.0), (12.0, [224, 163, 48]))?;
            y += 14.32;
        }
        self.branch(282.0, gpu_y - 1.0, gpu_y - tree - 23.0);
        self.flag("settings.gpuRefraction", 282.0, gpu_y, GPU_REFRACTION)?;
        self.render_lines(&gpu, (282.0, gpu_y + 34.0), 12.0, 18.0)?;
        self.branch(282.0, ultimate_y - 1.0, ultimate_y - gpu_y);
        self.ultimate_gpu(282.0, ultimate_y)?;
        self.render_lines(&ultimate, (282.0, ultimate_y + 34.0), 12.0, 18.0)?;
        y = warning_y + 7.0;
        for line in &extra {
            self.canvas
                .left(line, (282.0, y, width), (11.5, [224, 163, 48]))?;
            y += 13.72;
        }
        self.glass_sliders(sliders, ultimate_y - 1.0)?;
        self.canvas.target.clip = clip;
        self.canvas.target.opacity = opacity;
        if !enabled {
            self.hits.truncate(first);
        } else if reveal < 1.0 {
            for (rect, _) in &mut self.hits[first..] {
                rect[3] = rect[3].min((bottom - rect[1]).max(0.0));
            }
        }
        Ok(height + 16.0 * reveal)
    }

    pub(super) fn ultimate_gpu(&mut self, x: f64, y: f64) -> Result<()> {
        let config = &self.editor.data.liquid_glass;
        let enabled = config.use_gpu_refraction;
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity
            * self
                .feedback
                .dep_opacity("glass.ultimateGpu", enabled, (0.4, 0.240));
        self.toggle(
            "settings.glass.ultimateGpu",
            x,
            y,
            config.use_ultimate_gpu,
            Action::UltimateGpu,
        )?;
        self.canvas.target.opacity = opacity;
        if !enabled {
            self.hits.pop();
        }
        Ok(())
    }

    fn glass_sliders(&mut self, mut y: f64, mut previous: f64) -> Result<()> {
        let native = self.editor.data.liquid_glass.use_gpu_refraction;
        for field in FIELDS.into_iter().filter(|field| field.visible(native)) {
            if y > CONTENT_END + 98.0 {
                break;
            }
            let joint = y + 10.0;
            if y + 62.0 >= self.top {
                self.branch(282.0, joint, joint - previous);
                let enabled = field.enabled(&self.editor.data);
                let opacity = self.canvas.target.opacity;
                self.canvas.target.opacity = opacity
                    * self
                        .feedback
                        .dep_opacity(field.key(), enabled, (0.4, 0.240));
                self.slider(Slider::Glass(field), field.key(), 282.0, y)?;
                self.canvas.target.opacity = opacity;
                if !enabled {
                    self.hits.pop();
                }
            }
            previous = joint;
            y += if field == GlassField::BevelMode {
                94.0
            } else {
                98.0
            };
        }
        Ok(())
    }
}
