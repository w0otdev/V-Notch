//! Owner-bound `SpotlightPreferencesDialog`. The parent pumps both HWNDs.
use super::{
    Host, Item, Prefs, Result, Surface,
    motion::{Scalar, caret},
    view::{
        ContextAction, ContextItem, ContextMenu, draw_bitmap_icon, draw_rim, rrect_sdf,
        scrollbar_thumb,
    },
    win32::{self, CursorKind},
};
use crate::canvas::{Canvas, Color, WHITE, layout_count, pixel_bound, tint};
use crate::{
    clock::Clip,
    motion::progress,
    text::{Font, Weight},
};
use image::RgbaImage;
use std::cell::Cell;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::{i18n::LocaleService, spotlight::SpotlightPreferencesModel};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    UI::{
        Controls::EM_SETLIMITTEXT,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            EnableWindow, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_A, VK_BACK,
            VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::{
            GetWindowRect, HTCAPTION, KillTimer, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW,
            SetTimer, SetWindowPos, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_TIMER,
        },
    },
};

pub type Change = (Option<(Item, bool, String)>, Vec<String>);
pub enum Outcome {
    Dispatch,
    Handled,
    Done(Option<Change>),
}

fn validate(
    prefs: &Prefs,
    item: Option<&Item>,
    input: &str,
) -> std::result::Result<Change, &'static str> {
    let lookup = |key: &str| std::env::var(key).ok();
    let json = serde_json::to_string(prefs).map_err(|_| "spotlight.invalidFolder")?;
    let mut state = SpotlightPreferencesModel::from_json_str(&json, lookup)
        .map_err(|_| "spotlight.invalidFolder")?;
    let app = if let Some(item) = item {
        let pin = state.is_pinned(&item.target);
        if !state.set_app(item, pin, input) {
            return Err("spotlight.pinLimit");
        }
        Some((item.clone(), pin, state.get_alias(&item.target).to_owned()))
    } else {
        let folders = input
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(String::from)
            .collect::<Vec<_>>();
        state
            .set_excluded_folders(&folders, lookup)
            .map_err(|_| "spotlight.invalidFolder")?;
        None
    };
    Ok((app, state.state().excluded_folders.clone()))
}

struct Panel {
    image: RgbaImage,
    font: Font,
    heading: Font,
    icons: Font,
    accent: Color,
    hint: Vec<String>,
    title: String,
    badge: String,
    app_title: String,
    app_kind: String,
    cancel: String,
    save: String,
    error_lines: Vec<String>,
    top: f64,
    height: f64,
    scale: f64,
    app_icon: Option<RgbaImage>,
}

fn localized_app_title(item: &Item, loc: &LocaleService) -> String {
    if item.title.starts_with("spotlight.system.") {
        let localized = loc.get(&item.title);
        if !vnotch_core::spotlight::should_use_fallback(&localized, &item.title) {
            return localized;
        }
        if let Some(entry) = vnotch_core::spotlight::find_system_entry_by_target(&item.target) {
            return entry.fallback_title().to_owned();
        }
    }
    item.title.clone()
}
struct PrefMotion {
    hover: Option<usize>,
    pressed: Option<usize>,
    springs: [crate::motion::ButtonSpring; 4],
    ctrl_hover: [Scalar; 4],
    ctrl_press: [Scalar; 4],
    ctrl_focus: [Scalar; 4],
    blink_at: f64,
    typed_at: Option<f64>,
    tracking_leave: bool,
}

impl PrefMotion {
    fn new(now: f64) -> Self {
        Self {
            hover: None,
            pressed: None,
            springs: Default::default(),
            ctrl_hover: [Scalar::new(0.); 4],
            ctrl_press: [Scalar::new(0.); 4],
            ctrl_focus: [
                Scalar::new(1.),
                Scalar::new(0.),
                Scalar::new(0.),
                Scalar::new(0.),
            ],
            blink_at: now,
            typed_at: None,
            tracking_leave: false,
        }
    }

    fn set_hover(&mut self, target: Option<usize>, now: f64, reduced: bool) {
        self.hover = target;
        for (i, anim) in self.ctrl_hover.iter_mut().enumerate() {
            let active = target == Some(i);
            self.springs[i].set(active, self.pressed == Some(i), (now, reduced));
            let dur = match (reduced, active) {
                (true, _) => 0.,
                (false, true) => 130.,
                (false, false) => 160.,
            };
            anim.set(if active { 1. } else { 0. }, now, dur);
        }
    }

    fn update_press_visual(&mut self, hit: Option<usize>, now: f64, reduced: bool) {
        let active = self.pressed.filter(|&id| hit == Some(id));
        let dur = if reduced { 0. } else { 110. };
        for (i, anim) in self.ctrl_press.iter_mut().enumerate() {
            self.springs[i].set(
                self.hover == Some(i),
                self.pressed == Some(i),
                (now, reduced),
            );
            anim.set(if active == Some(i) { 1. } else { 0. }, now, dur);
        }
    }

    fn set_pressed(&mut self, target: Option<usize>, now: f64, reduced: bool) {
        self.pressed = target;
        self.update_press_visual(target, now, reduced);
    }

    fn set_focus(&mut self, focus: usize, now: f64, reduced: bool) {
        let dur = if reduced { 0. } else { 140. };
        for (i, anim) in self.ctrl_focus.iter_mut().enumerate() {
            anim.set(if focus == i { 1. } else { 0. }, now, dur);
        }
        if focus == 0 {
            self.blink_at = now;
        }
    }

    fn moving(&self, now: f64) -> bool {
        self.springs.iter().any(|s| s.animating(now))
            || self.ctrl_hover.iter().any(|s| s.moving(now))
            || self.ctrl_press.iter().any(|s| s.moving(now))
            || self.ctrl_focus.iter().any(|s| s.moving(now))
            || self.typed_at.is_some_and(|t| now - t < 140.)
    }

    fn timer_period(
        &self,
        now: f64,
        (opacity, closing): (f64, bool),
        (caret_active, reduced): (bool, bool),
    ) -> Option<u32> {
        if reduced {
            None
        } else if opacity < 1. || closing || self.moving(now) {
            Some(16)
        } else if caret_active {
            Some(65)
        } else {
            None
        }
    }
}

pub struct Dialog {
    host: Host,
    owner: HWND,
    panel: Surface<Panel>,
    started: f64,
    closing: Option<(f64, f64, Option<Change>)>,
    reduced: bool,
    liquid: bool,
    prefs: Prefs,
    item: Option<Item>,
    focus: usize,
    scroll: usize,
    wheel_remainder: i32,
    armed_timer_ms: Cell<Option<u32>>,
    anchor: Option<usize>,
    scroll_drag: Option<(f64, usize)>,
    click_streak: (f64, i32, i32, u8),
    context_menu: Option<ContextMenu>,
    closing_context: Option<(ContextMenu, f64, f64)>,
    motion: PrefMotion,
}

fn draw_dialog_shadow(image: &mut RgbaImage, shell: [f64; 4], (offset, scale): (f64, f64)) {
    let [left, top, width, height] = shell;
    let box_px = [
        left * scale,
        (top + offset + 4.) * scale,
        (left + width) * scale,
        (top + offset + height + 4.) * scale,
    ];
    let rad = 24. * scale;
    let pad = 22. * scale;
    let x0 = pixel_bound((box_px[0] - pad).floor());
    let x1 = pixel_bound((box_px[2] + pad).ceil()).min(image.width());
    let y0 = pixel_bound((box_px[1] - pad).floor());
    let y1 = pixel_bound((box_px[3] + pad).ceil()).min(image.height());
    for row in y0..y1 {
        let py = f64::from(row) + 0.5;
        for col in x0..x1 {
            let dist = rrect_sdf((f64::from(col) + 0.5, py), box_px, rad) / scale;
            if (0. ..22.).contains(&dist) {
                let falloff = dist * 3. / 18.;
                let shade = 0.35 / (1. + (falloff * (1.596 + 0.071 * falloff * falloff)).exp());
                let alpha = crate::render::byte((255. * shade).trunc());
                if alpha > 0 {
                    image.get_pixel_mut(col, row).0 = [0, 0, 0, alpha];
                }
            }
        }
    }
}

impl Panel {
    fn dimensions(height: f64, scale: f64) -> SIZE {
        SIZE {
            cx: round_to_i32_ties_even((520. * scale).round()),
            cy: round_to_i32_ties_even(((height + 84.) * scale).ceil()),
        }
    }

    fn new(dpi: u32, app: bool, loc: &LocaleService, accent: Color) -> Result<Surface<Self>> {
        let scale = f64::from(dpi) / 96.;
        let mut font = Font::animated(dpi, Weight::Regular)?;
        let key = if app {
            "spotlight.alias"
        } else {
            "spotlight.excludedFolders"
        };
        let title = loc.get(key).trim_end_matches(['…', '.']).to_owned();
        let hint = font.wrap_lines(&loc.get(&format!("{key}Hint")), 438. * scale, 13.)?;
        let top = 112. + if app { 84. } else { 0. } + layout_count(hint.len()) * 20.;
        let height = top + if app { 44. } else { 168. } + 24. + 79. + 17.;
        let size = Self::dimensions(height, scale);
        Surface::allocate_surface(
            Self {
                image: RgbaImage::new(u32::try_from(size.cx)?, u32::try_from(size.cy)?),
                font,
                heading: Font::animated(dpi, Weight::Semibold)?,
                icons: Font::icons(dpi)?,
                title,
                hint,
                top,
                height,
                scale,
                app_icon: None,
                accent,
                app_title: String::new(),
                app_kind: loc.get("spotlight.kind.application"),
                badge: loc.get("settings.nav.spotlight").to_uppercase(),
                cancel: loc.get("dialog.cancel"),
                save: loc.get("settings.btn.save"),
                error_lines: Vec::new(),
            },
            size,
            dpi,
        )
    }

    fn set_error(&mut self, text: &str) {
        if text.is_empty() {
            self.error_lines.clear();
        } else {
            self.error_lines = self
                .font
                .wrap_lines(text, 438. * self.scale, 12.)
                .unwrap_or_else(|_| vec![text.to_owned()]);
        }
    }

    fn bottom(&self) -> f64 {
        self.height
            + if self.error_lines.is_empty() {
                0.
            } else {
                8. + layout_count(self.error_lines.len()) * 18.
            }
    }
    fn clip(&self) -> Clip {
        Clip {
            left: 0,
            top: 0,
            right: self.image.width(),
            bottom: self.image.height(),
        }
    }

    fn draw_close(
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (hover, press, focus): (f64, f64, f64),
        transform: crate::motion::ButtonTransform,
    ) -> Result<()> {
        let active = hover.max(press).max(focus);
        let rect = transform.rect([451., 39., 32., 32.]);
        let radius = transform.radius(12.);
        if active > 0.001 {
            let [x, y, w, bh] = rect;
            let old = surface.target.opacity;
            surface.target.opacity = old * active;
            surface.fill(rect, radius, tint([58; 3], [68; 3], press));
            surface.fill(
                [x + 1., y + 1., w - 2., bh - 2.],
                radius - 1.,
                tint([29; 3], [38; 3], press),
            );
            surface.target.opacity = old;
            draw_rim(surface, rect, radius, (WHITE, 0.5 * active));
        }
        if focus > 0.001 {
            draw_rim(surface, rect, radius, ([210; 3], 1.3 * focus));
        }
        let size = 12. - 0.72 * f32::from(crate::render::byte(press * 100.)) / 100.;
        let ink = tint([184; 3], [234, 236, 239], active);
        surface
            .with_font(icons)
            .label("\u{e8bb}", transform.point((467., 55.)), (size, ink))
    }

    fn draw_app_card(&mut self, offset: f64, app: &Item) -> Result<()> {
        let mut surface = crate::dialogs::canvas(&mut self.image, &mut self.heading, self.scale);
        surface.target.origin = (0., offset);
        let card = [41., 99., 438., 66.];
        surface.fill(card, 14., [40; 3]);
        surface.fill([42., 100., 436., 64.], 13., [16; 3]);
        draw_rim(&mut surface, card, 14., (WHITE, 0.3));
        if let Some(icon) = &self.app_icon {
            draw_bitmap_icon(&mut surface, icon, (54., 116.));
        } else {
            surface
                .with_font(&mut self.icons)
                .label("\u{e71d}", (70., 132.), (22., [160; 3]))?;
        }
        let title = if self.app_title.is_empty() {
            app.title.as_str()
        } else {
            self.app_title.as_str()
        };
        surface.left(title, (96., 123., 353.), (14., [234, 236, 239]))?;
        surface
            .with_font(&mut self.font)
            .left(&self.app_kind, (96., 142., 353.), (12., [144; 3]))
    }

    fn draw_heading(
        &mut self,
        offset: f64,
        (bottom, item): (f64, Option<&Item>),
        (motion, now): (&PrefMotion, f64),
    ) -> Result<()> {
        let shell = [16., 16., 488., bottom - 32.];
        draw_dialog_shadow(&mut self.image, shell, (offset, self.scale));
        let mut surface = crate::dialogs::canvas(&mut self.image, &mut self.heading, self.scale);
        surface.target.origin = (0., offset);
        surface.fill(shell, 24., [40; 3]);
        surface.fill([17., 17., 486., bottom - 34.], 23., [5; 3]);
        draw_rim(&mut surface, shell, 24., (WHITE, 0.45));
        surface.left(&self.badge, (41., 45., 385.), (10., [144; 3]))?;
        surface.left(&self.title, (41., 70., 385.), (20., [234, 236, 239]))?;
        let close = (
            motion.ctrl_hover[3].value(now),
            motion.ctrl_press[3].value(now),
            motion.ctrl_focus[3].value(now),
        );
        Self::draw_close(
            &mut surface,
            &mut self.icons,
            close,
            motion.springs[3].transform(now, 0.94),
        )?;
        if let Some(app) = item {
            self.draw_app_card(offset, app)?;
        }
        Ok(())
    }

    fn draw_field(
        &mut self,
        offset: f64,
        height: f64,
        (motion, now): (&PrefMotion, f64),
    ) -> Result<()> {
        let mut surface = crate::dialogs::canvas(&mut self.image, &mut self.heading, self.scale);
        surface.target.origin = (0., offset);
        for (i, line) in self.hint.iter().rev().enumerate() {
            surface.with_font(&mut self.font).left(
                line,
                (41., self.top - 22. - 20. * layout_count(i), 438.),
                (13., [160; 3]),
            )?;
        }
        let hover = motion.ctrl_hover[0].value(now);
        let focus = motion.ctrl_focus[0].value(now);
        let rect = [41., self.top, 438., height];
        let focused_border = tint([64; 3], self.accent, 0.55);
        let border = tint(tint([48; 3], [64; 3], hover), focused_border, focus);
        let fill = tint(tint([20; 3], [29; 3], hover), [36; 3], focus);
        surface.fill(rect, 12., border);
        surface.fill([42., self.top + 1., 436., height - 2.], 11., fill);
        if hover > 0.001 || focus > 0.001 {
            let rim = tint(WHITE, self.accent, 0.4 * focus);
            draw_rim(&mut surface, rect, 12., (rim, 0.6 * hover.max(focus)));
        }
        for (i, line) in self.error_lines.iter().enumerate() {
            surface.with_font(&mut self.font).left(
                line,
                (41., self.top + height + 16. + layout_count(i) * 18., 438.),
                (12., [242, 139, 130]),
            )?;
        }
        Ok(())
    }

    fn draw_action_button(
        &mut self,
        (offset, bottom): (f64, f64),
        (index, x, primary): (usize, f64, bool),
        (motion, now): (&PrefMotion, f64),
    ) -> Result<()> {
        let mut surface = crate::dialogs::canvas(&mut self.image, &mut self.heading, self.scale);
        surface.target.origin = (0., offset);
        let h = motion.ctrl_hover[index].value(now);
        let p = motion.ctrl_press[index].value(now);
        let f = motion.ctrl_focus[index].value(now);
        let active = h.max(f);
        let rect = motion.springs[index]
            .transform(now, 0.96)
            .rect([x, bottom - 79., 96., 42.]);
        let radius = rect[3] * 0.5;
        let (base, ink, label) = if primary {
            let idle = tint(self.accent, WHITE, 0.14 * active);
            (tint(idle, [0; 3], 0.12 * p), [5; 3], self.save.as_str())
        } else {
            let idle = tint([20; 3], [29; 3], active);
            (
                tint(idle, [38; 3], p),
                [216, 222, 229],
                self.cancel.as_str(),
            )
        };
        let old = surface.target.opacity;
        surface.target.opacity = old * if primary { 1. - 0.18 * p } else { 1. };
        crate::dialogs::glass_button_lit(&mut surface, rect, base, active);
        if active > 0.001 {
            draw_rim(&mut surface, rect, radius, (WHITE, 0.55 * active));
        }
        if f > 0.001 {
            let ring = if primary { WHITE } else { [210; 3] };
            draw_rim(&mut surface, rect, radius, (ring, 1.3 * f));
        }
        let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
        surface.label(label, center, (13., ink))
    }

    fn draw_buttons(
        &mut self,
        offset: f64,
        bottom: f64,
        (motion, now): (&PrefMotion, f64),
    ) -> Result<()> {
        let mut surface = crate::dialogs::canvas(&mut self.image, &mut self.heading, self.scale);
        surface.target.origin = (0., offset);
        surface.fill([17., bottom - 96., 486., 1.], 0., [30; 3]);
        self.draw_action_button((offset, bottom), (1, 277., false), (motion, now))?;
        self.draw_action_button((offset, bottom), (2, 383., true), (motion, now))
    }
}

fn line_start_utf16(text: &str, row: usize) -> Option<usize> {
    let mut index = 0;
    for (i, raw) in text.split('\n').enumerate() {
        if i == row {
            return Some(index);
        }
        index += raw.encode_utf16().count() + 1;
    }
    None
}

fn text_origin(right: f64) -> f64 {
    55. - (right - 405.).max(0.)
}
fn line_advance(font: &mut Font, line: &str, units: usize, scale: f64) -> Result<f64> {
    if units == 0 {
        return Ok(0.);
    }
    let prefix = String::from_utf16_lossy(&line.encode_utf16().take(units).collect::<Vec<_>>());
    Ok(font.private_label(&prefix, 14.)?.advance / scale)
}
fn hit_line(font: &mut Font, line: &str, x: f64) -> Result<usize> {
    let mut previous = 0.;
    let mut units = 0;
    for (n, end) in font.clusters(line.trim_end_matches('\r'), 14.)? {
        if f64::midpoint(end, previous) > x {
            break;
        }
        previous = end;
        units = n;
    }
    Ok(units)
}
fn draw_line(
    text: &mut Canvas<'_>,
    line: &str,
    (cy, base, index): (f64, usize, usize),
    (selection_start, selection_end, caret_alpha): (usize, usize, Option<f64>),
) -> Result<()> {
    let scale = text.target.scale;
    let left = line_advance(text.font, line, selection_start.saturating_sub(base), scale)?;
    let right = line_advance(text.font, line, selection_end.saturating_sub(base), scale)?;
    let x = text_origin(right);
    if let Some(alpha) = caret_alpha
        && selection_end >= base
        && selection_start < index
    {
        if selection_start == selection_end {
            let old = text.target.opacity;
            text.target.opacity = old * alpha;
            text.fill([x + right, cy - 9., 1.5, 18.], 0.75, WHITE);
            text.target.opacity = old;
        } else {
            text.fill([x + left, cy - 9., right - left, 18.], 0., [85; 3]);
        }
    }
    if !line.is_empty() {
        let label = text.font.private_label(line, 14.)?;
        text.target
            .draw_label(&label, (x + label.advance / scale / 2., cy), [242; 3])?;
    }
    Ok(())
}

impl Dialog {
    fn configure(host: &Host, prefs: &Prefs, item: Option<&Item>) {
        if let Some(row) = item {
            // SAFETY: Limit uses UTF-16 code units, like WPF MaxLength.
            unsafe {
                SendMessageW(host.edit, EM_SETLIMITTEXT, 80, 0);
            }
            let alias = prefs
                .apps
                .iter()
                .find(|a| a.target.eq_ignore_ascii_case(&row.target))
                .map_or("", |a| a.alias.as_str());
            host.set(alias, true);
        } else {
            host.set(&prefs.excluded_folders.join("\r\n"), false);
            host.select(0, 0);
        }
    }

    fn center(&self) {
        let owner = self.owner;
        let mut bounds = RECT::default();
        // SAFETY: The dialog is modeless to the message loop but modal to its owner.
        unsafe {
            GetWindowRect(owner, &raw mut bounds);
            SetWindowPos(
                self.host.hwnd,
                std::ptr::null_mut(),
                (bounds.left + bounds.right - self.panel.size.cx) / 2,
                (bounds.top + bounds.bottom - self.panel.size.cy) / 2,
                self.panel.size.cx,
                self.panel.size.cy,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            EnableWindow(owner, 0);
        }
    }

    pub fn new(
        owner: HWND,
        (prefs, item, icon): (Prefs, Option<Item>, Option<RgbaImage>),
        (loc, accent, liquid): (&LocaleService, Color, bool),
        (now, reduced): (f64, bool),
    ) -> Result<Self> {
        let host = Host::editor(owner, item.is_none())?;
        // SAFETY: The owning Spotlight HWND exists for the entire lifetime of this dialog.
        let dpi = unsafe { GetDpiForWindow(owner) }.max(96);
        let mut panel = Panel::new(dpi, item.is_some(), loc, accent)?;
        panel.renderer.app_icon = icon;
        if let Some(row) = &item {
            panel.renderer.app_title = localized_app_title(row, loc);
        }
        Self::configure(&host, &prefs, item.as_ref());
        let mut dialog = Self {
            host,
            owner,
            prefs,
            item,
            panel,
            started: now,
            closing: None,
            reduced,
            liquid,
            focus: 0,
            scroll: 0,
            wheel_remainder: 0,
            armed_timer_ms: Cell::new(None),
            anchor: None,
            scroll_drag: None,
            click_streak: (-1000., 0, 0, 0),
            context_menu: None,
            closing_context: None,
            motion: PrefMotion::new(now),
        };
        dialog.center();
        dialog.paint(now)?;
        dialog.host.show();
        Ok(dialog)
    }
    pub fn owns(&self, hwnd: HWND) -> bool {
        self.host.hwnd == hwnd || self.host.edit == hwnd
    }

    fn bounds(&self) -> RECT {
        let mut r = RECT::default();
        // SAFETY: Only our live popup writes the rectangle.
        unsafe {
            GetWindowRect(self.host.hwnd, &raw mut r);
        }
        r
    }
    fn caret_alpha(&self, now: f64) -> Option<f64> {
        (self.focus == 0 && self.closing.is_none()).then(|| {
            let typed = self.motion.typed_at.map(|t| now - t);
            caret(now - self.motion.blink_at, typed, self.reduced).0
        })
    }

    fn editor_scrollbar(&self, total_lines: usize) -> Option<([f64; 4], [f64; 4])> {
        if self.item.is_some() || total_lines <= 7 {
            return None;
        }
        let track = [471., self.panel.renderer.top + 8., 4., 152.];
        let thumb = scrollbar_thumb(
            track,
            layout_count(self.scroll),
            7.,
            layout_count(total_lines),
        );
        Some((track, thumb))
    }

    fn draw_editor_thumb(text: &mut Canvas<'_>, thumb: [f64; 4]) {
        let (w, h) = text.target.image.dimensions();
        text.target.clip = Clip {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        text.target.opacity = 0.30;
        text.fill(thumb, 2., WHITE);
    }

    fn draw_editor_lines(
        text: &mut Canvas<'_>,
        value: &str,
        (top, scroll): (f64, usize),
        sel: (usize, usize, Option<f64>),
    ) -> Result<()> {
        let mut index = 0;
        for (line_no, raw) in value.split('\n').enumerate() {
            let base = index;
            index += raw.encode_utf16().count() + 1;
            if line_no < scroll || line_no >= scroll + 7 {
                continue;
            }
            let cy = top + 22. + layout_count(line_no - scroll) * 20.;
            draw_line(text, raw.trim_end_matches('\r'), (cy, base, index), sel)?;
        }
        Ok(())
    }

    fn edit_text(&mut self, offset: f64, height: f64, now: f64) -> Result<bool> {
        let (value, (sel_start, sel_end)) = self.host.read();
        let alpha = self.caret_alpha(now);
        let total_lines = value.split('\n').count();
        self.scroll = self.scroll.min(total_lines.saturating_sub(7));
        let bar = self.editor_scrollbar(total_lines);
        let renderer = &mut self.panel.renderer;
        let (scale, top) = (renderer.scale, renderer.top);
        let mut text = crate::dialogs::canvas(&mut renderer.image, &mut renderer.font, scale);
        text.target.origin = (0., offset);
        let origin = top + offset + 12.;
        text.target.clip = Clip {
            left: pixel_bound(55. * scale),
            right: pixel_bound(if bar.is_some() { 463. } else { 465. } * scale),
            top: pixel_bound(origin * scale),
            bottom: pixel_bound((origin + height - 24.) * scale),
        };
        let sel = (sel_start, sel_end, alpha);
        Self::draw_editor_lines(&mut text, &value, (top, self.scroll), sel)?;
        if let Some((_, thumb)) = bar {
            Self::draw_editor_thumb(&mut text, thumb);
        }
        Ok(sel_start == sel_end)
    }

    fn dialog_opacity(&self, now: f64) -> f64 {
        if self.reduced {
            1.
        } else if let Some((start, from, _)) = &self.closing {
            from * (1. - progress(now - start, 110.).powi(3))
        } else {
            1. - (1. - progress(now - self.started, 140.)).powi(3)
        }
    }

    fn draw_context_menu(&mut self, now: f64) -> Result<()> {
        ContextMenu::advance_exit(&mut self.closing_context, now);
        if let Some(menu) = &mut self.context_menu {
            menu.advance(now, self.reduced);
        }
        let Some(menu) = self
            .context_menu
            .as_ref()
            .or_else(|| self.closing_context.as_ref().map(|v| &v.0))
        else {
            return Ok(());
        };
        let r = &mut self.panel.renderer;
        let mut surface = crate::dialogs::canvas(&mut r.image, &mut r.font, r.scale);
        menu.draw(&mut surface, r.accent, now)
    }

    fn schedule_timer(&self, now: f64, opacity: f64, collapsed: bool) -> Result<()> {
        let moving = self.closing_context.is_some()
            || self.context_menu.as_ref().is_some_and(|m| m.moving(now));
        let period = if moving && !self.reduced {
            Some(16)
        } else {
            self.motion.timer_period(
                now,
                (opacity, self.closing.is_some()),
                (self.focus == 0 && collapsed, self.reduced),
            )
        };
        if self.armed_timer_ms.get() == period {
            return Ok(());
        }
        // SAFETY: No callback is installed. The HWND owns the timer.
        unsafe {
            if let Some(ms) = period {
                if SetTimer(self.host.hwnd, 1, ms, None) == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
            } else {
                KillTimer(self.host.hwnd, 1);
            }
        }
        self.armed_timer_ms.set(period);
        Ok(())
    }

    fn paint(&mut self, now: f64) -> Result<()> {
        let bounds = self.bounds();
        let opacity = self.dialog_opacity(now);
        let bottom = self.panel.renderer.bottom();
        let offset = (1. - opacity) * 6.;
        let height = if self.item.is_some() { 44. } else { 168. };
        let r = &mut self.panel.renderer;
        r.image.fill(0);
        r.draw_heading(offset, (bottom, self.item.as_ref()), (&self.motion, now))?;
        r.draw_field(offset, height, (&self.motion, now))?;
        r.draw_buttons(offset, bottom, (&self.motion, now))?;
        let collapsed = self.edit_text(offset, height, now)?;
        self.draw_context_menu(now)?;
        self.panel.upload(|p| (&p.image, p.clip()))?;
        let pos = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        self.panel
            .show_at(self.host.hwnd, pos, crate::render::byte(opacity * 255.))?;
        self.schedule_timer(now, opacity, collapsed)
    }

    fn finish(&mut self, save: bool, loc: &LocaleService, now: f64) {
        self.context_menu = None;
        let change = if save {
            match validate(&self.prefs, self.item.as_ref(), &self.host.read().0) {
                Ok(change) => Some(change),
                Err(key) => {
                    self.panel.renderer.set_error(&loc.get(key));
                    self.focus = 0;
                    self.motion.set_focus(0, now, self.reduced);
                    return;
                }
            }
        } else {
            None
        };
        let from = self.dialog_opacity(now);
        self.closing = Some((now, from, change));
    }
    fn hit(&mut self, x: f64, y: f64) -> Result<usize> {
        let (text, (_, end)) = self.host.read();
        let p = &mut self.panel.renderer;
        let row = pixel_bound((y - p.top - 12.) / 20.) as usize + self.scroll;
        if let Some(index) = line_start_utf16(&text, row)
            && let Some(raw) = text.split('\n').nth(row)
        {
            let line = raw.trim_end_matches('\r');
            let right = line_advance(&mut p.font, line, end.saturating_sub(index), p.scale)?;
            return Ok(index + hit_line(&mut p.font, line, x - text_origin(right))?);
        }
        Ok(text.encode_utf16().count())
    }

    fn control_hit(&self, (x, y): (f64, f64)) -> Option<usize> {
        let bottom = self.panel.renderer.bottom();
        let field_h = if self.item.is_some() { 44. } else { 168. };
        if (451.0..483.).contains(&x) && (39.0..71.).contains(&y) {
            Some(3)
        } else if (bottom - 79. ..bottom - 37.).contains(&y) && (277.0..373.).contains(&x) {
            Some(1)
        } else if (bottom - 79. ..bottom - 37.).contains(&y) && (383.0..479.).contains(&x) {
            Some(2)
        } else if (41.0..479.).contains(&x)
            && (self.panel.renderer.top..self.panel.renderer.top + field_h).contains(&y)
        {
            Some(0)
        } else {
            None
        }
    }

    fn try_scrollbar_press(&mut self, (x, y): (f64, f64)) -> bool {
        let total = self.host.read().0.split('\n').count();
        let Some((track, thumb)) = self.editor_scrollbar(total) else {
            return false;
        };
        if !(465.0..=479.).contains(&x) || !(track[1]..=track[1] + track[3]).contains(&y) {
            return false;
        }
        let max_s = total.saturating_sub(7);
        if (thumb[1]..=thumb[1] + thumb[3]).contains(&y) {
            self.scroll_drag = Some((y - thumb[1], self.scroll));
        } else {
            let frac =
                ((y - track[1] - thumb[3] * 0.5) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            self.scroll = pixel_bound((frac * layout_count(max_s)).round()) as usize;
            self.scroll_drag = Some((thumb[3] * 0.5, self.scroll));
        }
        // SAFETY: The dialog captures pointer release on its own thread.
        unsafe { SetCapture(self.host.hwnd) };
        true
    }

    fn drag_scrollbar(&mut self, y: f64) {
        let Some((grab, _)) = self.scroll_drag else {
            return;
        };
        let total = self.host.read().0.split('\n').count();
        let Some((track, thumb)) = self.editor_scrollbar(total) else {
            return;
        };
        let max_s = total.saturating_sub(7);
        let frac = ((y - grab - track[1]) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
        self.scroll = pixel_bound((frac * layout_count(max_s)).round()) as usize;
    }

    fn open_context_menu(&mut self, (x, y): (f64, f64), loc: &LocaleService, now: f64) {
        let (text, (s, e)) = self.host.read();
        let items = vec![
            ContextItem {
                action: ContextAction::Copy,
                label: loc.get("spotlight.copy"),
                enabled: s != e,
            },
            ContextItem {
                action: ContextAction::Paste,
                label: loc.get("spotlight.paste"),
                enabled: true,
            },
            ContextItem {
                action: ContextAction::SelectAll,
                label: loc.get("spotlight.selectAll"),
                enabled: !text.is_empty(),
            },
        ];
        let mx = x.clamp(24., 520. - 180.);
        let my = y.clamp(24., (self.panel.renderer.bottom() - 120.).max(24.));
        self.closing_context = None;
        self.context_menu = Some(
            ContextMenu::open_at((mx, my), items, 156., (now, self.reduced))
                .with_glass(self.liquid),
        );
    }

    fn dismiss_context(&mut self, now: f64) {
        self.closing_context = self
            .context_menu
            .take()
            .and_then(|menu| menu.closing(now, self.reduced));
    }

    fn run_context_action(&mut self, action: ContextAction, now: f64) {
        self.dismiss_context(now);
        match action {
            ContextAction::Copy => self.host.copy_selection(),
            ContextAction::Paste => {
                self.host.paste_clipboard();
                self.panel.renderer.error_lines.clear();
                self.motion.typed_at = Some(now);
                self.show_caret();
            }
            ContextAction::SelectAll => self.host.select_all(),
            ContextAction::ExcludedFolders => {}
        }
        self.motion.blink_at = now;
    }

    fn context_mouse(&mut self, message: u32, (x, y): (f64, f64), now: f64) -> bool {
        let reduced = self.reduced;
        let Some(menu) = &mut self.context_menu else {
            return false;
        };
        let hit = menu.hit(x, y);
        if message == WM_MOUSEMOVE {
            menu.buttons.drag((x, y));
        }
        self.host.set_cursor(if hit.is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        });
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                menu.set_focus(hit, now, reduced);
                menu.set_pressed(hit, now, reduced);
                menu.buttons.drag((x, y));
                // SAFETY: Capture tracks release of context menu item on UI thread.
                unsafe { SetCapture(self.host.hwnd) };
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP if !menu.contains(x, y) => self.dismiss_context(now),
            WM_MOUSEMOVE => menu.set_focus(hit, now, reduced),
            WM_LBUTTONUP => {
                let act = hit
                    .filter(|&i| menu.pressed == Some(i))
                    .map(|i| menu.items[i].action);
                menu.set_pressed(None, now, reduced);
                // SAFETY: Release capture taken on menu mouse-down.
                unsafe { ReleaseCapture() };
                if let Some(action) = act {
                    self.run_context_action(action, now);
                }
            }
            _ => {}
        }
        true
    }

    fn select_double_or_triple(&mut self, (x, y): (f64, f64), triple: bool) -> Result<()> {
        let pos = self.hit(x, y)?;
        let text = self.host.read().0;
        if triple {
            if self.item.is_some() {
                self.host.select_all();
            } else {
                let row =
                    pixel_bound((y - self.panel.renderer.top - 12.) / 20.) as usize + self.scroll;
                let lo = line_start_utf16(&text, row).unwrap_or(0);
                let hi = line_start_utf16(&text, row + 1)
                    .map_or_else(|| text.encode_utf16().count(), |n| n.saturating_sub(1));
                self.host.select(lo, hi);
            }
        } else {
            let (s, e) = win32::word_bounds_utf16(&text, pos);
            self.host.select(s, e);
        }
        Ok(())
    }

    fn press_editor(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        self.focus = 0;
        self.motion.set_focus(0, now, self.reduced);
        let (lt, lx, ly, cnt) = self.click_streak;
        let near = now - lt < 500. && (msg.pt.x - lx).abs() <= 4 && (msg.pt.y - ly).abs() <= 4;
        if near && cnt == 2 {
            self.click_streak = (now, msg.pt.x, msg.pt.y, 0);
            self.select_double_or_triple((x, y), true)?;
        } else {
            self.click_streak = (now, msg.pt.x, msg.pt.y, 1);
            self.anchor = Some(self.hit(x, y)?);
        }
        // SAFETY: The popup and its child EDIT share the same thread.
        unsafe {
            SetCapture(self.host.hwnd);
            SetFocus(self.host.edit);
        }
        Ok(())
    }

    fn press(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        if self.try_scrollbar_press((x, y)) {
            return Ok(());
        }
        match self.control_hit((x, y)) {
            Some(id @ (1..=3)) => {
                self.motion.set_pressed(Some(id), now, self.reduced);
                // SAFETY: The dialog captures pointer release on its own thread.
                unsafe { SetCapture(self.host.hwnd) };
            }
            Some(0) => self.press_editor(msg, (x, y), now)?,
            _ if y < 94. => {
                // SAFETY: Delegate the drag to DefWindowProc on the UI thread.
                unsafe {
                    SendMessageW(
                        self.host.hwnd,
                        WM_NCLBUTTONDOWN,
                        HTCAPTION as usize,
                        msg.lParam,
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn release_button(&mut self, hit: Option<usize>, loc: &LocaleService, now: f64) {
        let pressed = self.motion.pressed;
        self.motion.set_pressed(None, now, self.reduced);
        // SAFETY: Capture was set by this dialog on WM_LBUTTONDOWN.
        unsafe { ReleaseCapture() };
        if let Some(id) = pressed
            && hit == Some(id)
        {
            self.finish(id == 2, loc, now);
        }
    }

    fn track_hover(&mut self, hit: Option<usize>, now: f64) -> Result<bool> {
        let hover_hit = self
            .motion
            .pressed
            .map_or(hit, |id| hit.filter(|&h| h == id));
        let changed = hover_hit != self.motion.hover;
        if hover_hit.is_some() && !self.motion.tracking_leave {
            self.host.track_leave()?;
            self.motion.tracking_leave = true;
        }
        if changed {
            self.motion.set_hover(hover_hit, now, self.reduced);
            if self.motion.pressed.is_some() {
                self.motion.update_press_visual(hit, now, self.reduced);
            }
        }
        Ok(changed)
    }

    fn update_cursor(&self, hit: Option<usize>, x: f64) {
        let on_bar = hit == Some(0)
            && self.item.is_none()
            && x >= 465.
            && self.host.read().0.split('\n').count() > 7;
        let kind = match hit {
            Some(0) if !on_bar => CursorKind::IBeam,
            Some(0..=3) => CursorKind::Hand,
            _ => CursorKind::Arrow,
        };
        self.host.set_cursor(kind);
    }

    fn mouse_actions(
        &mut self,
        msg: &MSG,
        (x, y): (f64, f64),
        (hit, loc, now): (Option<usize>, &LocaleService, f64),
    ) -> Result<bool> {
        if msg.message == WM_RBUTTONUP && hit == Some(0) {
            self.open_context_menu((x, y), loc, now);
            return Ok(true);
        }
        if msg.message == WM_LBUTTONDBLCLK && hit == Some(0) {
            self.click_streak = (now, msg.pt.x, msg.pt.y, 2);
            self.select_double_or_triple((x, y), false)?;
            self.motion.blink_at = now;
            return Ok(true);
        }
        if msg.message == WM_LBUTTONDOWN {
            self.press(msg, (x, y), now)?;
        } else if msg.message == WM_LBUTTONUP && self.motion.pressed.is_some() {
            self.release_button(hit, loc, now);
        }
        Ok(false)
    }

    fn mouse(&mut self, msg: &MSG, loc: &LocaleService, now: f64) -> Result<bool> {
        let bounds = self.bounds();
        let x = f64::from(msg.pt.x - bounds.left) / self.panel.scale;
        let y = f64::from(msg.pt.y - bounds.top) / self.panel.scale;
        if self.context_mouse(msg.message, (x, y), now) {
            return Ok(true);
        }
        if self.scroll_drag.is_some() {
            self.drag_scrollbar(y);
            if msg.message == WM_LBUTTONUP {
                self.scroll_drag = None;
                // SAFETY: Release capture taken when starting scrollbar drag.
                unsafe { ReleaseCapture() };
            }
            return Ok(true);
        }
        let hit = self.control_hit((x, y));
        self.update_cursor(hit, x);
        let hover_changed = self.track_hover(hit, now)?;
        let handled = self.mouse_actions(msg, (x, y), (hit, loc, now))?;
        let dragged = self
            .motion
            .pressed
            .is_some_and(|index| self.motion.springs[index].drag((x, y)));
        if handled || dragged {
            return Ok(true);
        }
        if let Some(start) = self.anchor {
            let end = self.hit(x, y)?;
            self.host.select(start, end);
            self.motion.blink_at = now;
            if msg.message == WM_LBUTTONUP {
                self.anchor = None;
                // SAFETY: Capture was set by this dialog at button down.
                unsafe { ReleaseCapture() };
            }
        } else if msg.message == WM_MOUSEMOVE && !hover_changed {
            return Ok(false);
        }
        Ok(true)
    }

    fn context_key(&mut self, key: u16, now: f64) -> bool {
        let reduced = self.reduced;
        let Some(menu) = &mut self.context_menu else {
            return false;
        };
        match key {
            VK_UP | VK_DOWN | VK_TAB => menu.step(if key == VK_UP { -1 } else { 1 }, now, reduced),
            VK_RETURN | VK_SPACE => {
                if let Some(idx) = menu.focus {
                    let act = menu.items[idx].action;
                    self.run_context_action(act, now);
                }
            }
            VK_ESCAPE => self.dismiss_context(now),
            _ => {}
        }
        true
    }

    fn key(&mut self, key: u16, loc: &LocaleService, now: f64) -> Option<Outcome> {
        if self.context_key(key, now) {
            return None;
        }
        // SAFETY: Read only the input state associated with this thread.
        let (ctrl, shift) = unsafe {
            (
                GetKeyState(VK_CONTROL.into()) < 0,
                GetKeyState(VK_SHIFT.into()) < 0,
            )
        };
        match key {
            VK_ESCAPE => self.finish(false, loc, now),
            VK_RETURN if self.focus != 0 || self.item.is_some() => {
                self.finish(self.focus != 1 && self.focus != 3, loc, now);
            }
            VK_TAB => {
                self.focus = (self.focus + if shift { 3 } else { 1 }) % 4;
                self.motion.set_focus(self.focus, now, self.reduced);
            }
            VK_SPACE if self.focus != 0 => self.finish(self.focus == 2, loc, now),
            VK_BACK if self.focus == 0 && ctrl && !shift => {
                self.host.delete_prev_word();
                self.panel.renderer.error_lines.clear();
                self.motion.typed_at = Some(now);
                self.motion.blink_at = now;
                self.show_caret();
            }
            VK_A if self.focus == 0 && ctrl && !shift => self.host.select_all(),
            _ if self.focus == 0 => {
                self.motion.blink_at = now;
                return Some(Outcome::Dispatch);
            }
            _ => return Some(Outcome::Handled),
        }
        None
    }

    fn resize(&mut self, loc: &LocaleService) -> Result<()> {
        // SAFETY: The popup remains live when the DPI notification is processed.
        let dpi = unsafe { GetDpiForWindow(self.host.hwnd) };
        if dpi > 0 && (f64::from(dpi) / 96. - self.panel.scale).abs() > f64::EPSILON {
            let error = self.panel.renderer.error_lines.join(" ");
            let app_icon = self.panel.renderer.app_icon.take();
            self.panel = Panel::new(dpi, self.item.is_some(), loc, self.panel.renderer.accent)?;
            self.panel.renderer.set_error(&error);
            self.panel.renderer.app_icon = app_icon;
            self.center();
        }
        Ok(())
    }

    fn show_caret(&mut self) {
        let (value, (_, end)) = self.host.read();
        let caret = value.encode_utf16().take(end).filter(|&u| u == 10).count();
        self.scroll = self.scroll.min(caret).max(caret.saturating_sub(6));
    }

    fn scroll_wheel(&mut self, msg: &MSG) -> bool {
        let delta = crate::window::coalesce_wheel_delta(self.host.hwnd, msg);
        if delta == 0 {
            return false;
        }
        let step = accumulate_wheel_lines(&mut self.wheel_remainder, delta);
        if step == 0 {
            return false;
        }
        self.scroll = self.scroll.saturating_add_signed(step);
        true
    }

    fn on_edit_event(&mut self, message: u32, now: f64) {
        if message == win32::INPUT {
            self.panel.renderer.error_lines.clear();
            self.motion.typed_at = Some(now);
        }
        self.motion.blink_at = now;
        self.show_caret();
    }

    fn input(&mut self, msg: &MSG, loc: &LocaleService, now: f64) -> Result<Option<Outcome>> {
        match msg.message {
            win32::COMPOSITION | win32::INPUT | WM_KEYUP if self.host.composing() => {
                return Ok(Some(Outcome::Handled));
            }
            WM_KEYDOWN if self.host.composing() => return Ok(Some(Outcome::Dispatch)),
            WM_KEYDOWN => return Ok(self.key(u16::try_from(msg.wParam)?, loc, now)),
            win32::DISMISS => self.finish(false, loc, now),
            win32::COMPOSITION | win32::INPUT | WM_KEYUP => self.on_edit_event(msg.message, now),
            WM_MOUSEWHEEL => {
                if !self.scroll_wheel(msg) {
                    return Ok(Some(Outcome::Handled));
                }
            }
            super::super::WM_MOUSELEAVE => {
                self.motion.tracking_leave = false;
                self.motion.set_hover(None, now, self.reduced);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MOUSEMOVE | WM_LBUTTONUP | WM_RBUTTONUP => {
                if !self.mouse(msg, loc, now)? {
                    return Ok(Some(Outcome::Handled));
                }
            }
            win32::CAPTURE_LOST if !self.host.captured() => {
                self.anchor = None;
                self.scroll_drag = None;
                self.motion.set_pressed(None, now, self.reduced);
                if let Some(menu) = &mut self.context_menu {
                    menu.set_pressed(None, now, self.reduced);
                }
            }
            win32::CAPTURE_LOST | WM_TIMER => {}
            win32::SCALE => self.resize(loc)?,
            _ => return Ok(Some(Outcome::Dispatch)),
        }
        Ok(None)
    }

    pub fn handle(&mut self, msg: &MSG, loc: &LocaleService, now: f64) -> Result<Outcome> {
        if self.closing.is_none() {
            if let Some(result) = self.input(msg, loc, now)? {
                return Ok(result);
            }
        } else if msg.message != WM_TIMER {
            return Ok(Outcome::Handled);
        }
        if self
            .closing
            .as_ref()
            .is_some_and(|(start, ..)| self.reduced || now - start >= 110.)
        {
            return Ok(Outcome::Done(self.closing.take().and_then(|(_, _, v)| v)));
        }
        self.paint(now)?;
        Ok(Outcome::Handled)
    }
}
fn accumulate_wheel_lines(remainder: &mut i32, delta: i32) -> isize {
    let total = remainder.saturating_add(delta.saturating_mul(3));
    let lines = total / 120;
    *remainder = total % 120;
    (-lines) as isize
}

impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: Re-enable the owning HWND before Windows destroys its popup.
        unsafe {
            EnableWindow(self.owner, 1);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::Kind;
    use super::*;
    #[test]
    fn long_folder_selection_uses_scrolled_text_origin() -> Result<()> {
        let mut font = Font::animated(120, Weight::Regular)?;
        let line = "資料📁".repeat(50);
        let end = line.encode_utf16().count();
        let advance = line_advance(&mut font, &line, end, 1.25)?;
        let left = text_origin(advance);
        assert!(left < 0.);
        let first = hit_line(&mut font, &line, 55. - left)?;
        assert!(first > 0 && first < end);
        assert_eq!(hit_line(&mut font, &line, 465. - left)?, end);
        Ok(())
    }

    #[test]
    fn high_dpi_hint_wrapping_preserves_dip_line_count() -> Result<()> {
        let loc = LocaleService::new(&[]);
        loc.set_language("en");
        for app in [false, true] {
            let base = Panel::new(96, app, &loc, [216, 219, 224])?;
            for dpi in [120, 144, 192] {
                let scaled = Panel::new(dpi, app, &loc, [216, 219, 224])?;
                assert!(
                    scaled
                        .renderer
                        .hint
                        .len()
                        .abs_diff(base.renderer.hint.len())
                        <= 1,
                    "dpi={dpi} app={app}: {:?} vs {:?}",
                    scaled.renderer.hint,
                    base.renderer.hint
                );
            }
        }
        Ok(())
    }

    #[test]
    fn crlf_line_offsets_preserve_carriage_returns() {
        let text = "C:\\One\r\nC:\\日本語📁\r\nD:\\End";
        assert_eq!(line_start_utf16(text, 0), Some(0));
        assert_eq!(line_start_utf16(text, 1), Some(8));
        assert_eq!(line_start_utf16(text, 2), Some(18));
        assert_eq!(line_start_utf16(text, 3), None);
    }

    #[test]
    fn aliases_preserve_pin_and_filtered_roots() {
        let item = Item::new(
            "one",
            Kind::Application,
            "Calculator",
            r"C:\\Fixture\Calc.exe",
        );
        let mut model = SpotlightPreferencesModel::new();
        assert!(model.set_app(&item, true, "old"));
        let (_, folders) = validate(model.state(), None, "C:\\Fixture\r\n\r\nC:\\Fixture").unwrap();
        assert_eq!(folders.len(), 1);
        assert!(validate(model.state(), None, "relative").is_err());
        let (app, _) = validate(model.state(), Some(&item), "máy tính").unwrap();
        let (_, pin, alias) = app.unwrap();
        assert!(pin);
        assert_eq!(alias, "máy tính");
    }

    fn assert_no_bleed(image: &RgbaImage, [l, t, r, b]: [f64; 4], radius: f64) {
        for y in pixel_bound(t)..pixel_bound(b) {
            for x in pixel_bound(l)..pixel_bound(r) {
                let pt = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                if super::super::view::rrect_sdf(pt, [l, t, r, b], radius) > 0.5 {
                    assert_eq!(image.get_pixel(x, y).0[..3], [0; 3], "bleed ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn preferences_glass_pills_and_inputs_have_zero_protruding_corner_pixels() -> Result<()> {
        let loc = LocaleService::new(&[]);
        loc.set_language("en");
        let mut surface = Panel::new(96, false, &loc, [96, 165, 250])?;
        let p = &mut surface.renderer;
        let mut motion = PrefMotion::new(0.);
        motion.set_hover(Some(2), 0., true);
        motion.set_focus(2, 0., true);
        let bottom = p.bottom();
        p.image.fill(0);
        p.draw_buttons(0., bottom, (&motion, 10.))?;
        assert_no_bleed(&p.image, [383., bottom - 79., 479., bottom - 37.], 21.);
        assert!(p.image.get_pixel(431, pixel_bound(bottom - 78.))[2] > 0);
        motion.set_hover(Some(0), 10., true);
        motion.set_focus(0, 10., true);
        p.image.fill(0);
        p.draw_field(0., 168., (&motion, 20.))?;
        let top = p.top;
        assert_no_bleed(&p.image, [41., top, 479., top + 168.], 12.);
        p.image.fill(0);
        let mut c = crate::dialogs::canvas(&mut p.image, &mut p.heading, 1.);
        Panel::draw_close(
            &mut c,
            &mut p.icons,
            (1., 0., 0.),
            crate::motion::ButtonTransform::default(),
        )?;
        assert_no_bleed(&p.image, [451., 39., 483., 71.], 12.);
        Ok(())
    }

    #[test]
    fn four_stop_tab_focus_and_wrapped_error_expand_dialog_height() -> Result<()> {
        let loc = LocaleService::new(&[]);
        loc.set_language("en");
        let mut surface = Panel::new(96, false, &loc, [96, 165, 250])?;
        let base = surface.renderer.bottom();
        let long_err = "Invalid folder path repeated for multi-line wrapping test ".repeat(4);
        surface.renderer.set_error(&long_err);
        assert!(surface.renderer.error_lines.len() >= 2);
        assert!(surface.renderer.bottom() > base + 30.);
        let mut motion = PrefMotion::new(0.);
        motion.set_focus(3, 100., false);
        assert!(motion.ctrl_focus[3].value(180.) > 0. && motion.ctrl_focus[3].value(240.) == 1.);
        Ok(())
    }

    #[test]
    fn preferences_motion_progresses_and_settles_timer_to_idle() {
        let mut motion = PrefMotion::new(0.);
        assert_eq!(
            motion.timer_period(200., (1., false), (true, false)),
            Some(65)
        );
        assert_eq!(motion.timer_period(200., (1., false), (false, false)), None);
        assert_eq!(motion.timer_period(200., (1., false), (true, true)), None);
        motion.set_focus(1, 200., false);
        assert_eq!(
            motion.timer_period(250., (1., false), (false, false)),
            Some(16)
        );
        assert!(motion.ctrl_focus[0].value(250.) < 1. && motion.ctrl_focus[1].value(250.) > 0.);
        assert_eq!(motion.timer_period(400., (1., false), (false, false)), None);
        motion.set_hover(Some(3), 450., false);
        assert_eq!(
            motion.timer_period(500., (1., false), (false, false)),
            Some(16)
        );
        motion.set_pressed(Some(3), 500., false);
        assert!(motion.ctrl_press[3].value(540.) > 0.);
        motion.update_press_visual(None, 550., false);
        motion.set_pressed(None, 570., false);
        assert!(motion.springs[3].scale(635., 0.94) > 1.);
        motion.set_hover(None, 600., false);
        assert_eq!(motion.timer_period(800., (1., false), (false, false)), None);
    }

    #[test]
    fn touchpad_sub_detent_wheel_accumulates_instead_of_jumping_three_lines() {
        let mut remainder = 0;
        assert_eq!(accumulate_wheel_lines(&mut remainder, 0), 0);
        assert_eq!(remainder, 0);
        // Single ±1 touchpad ticks must accumulate without stepping on every tick.
        for _ in 0..39 {
            assert_eq!(accumulate_wheel_lines(&mut remainder, -1), 0);
        }
        assert_eq!(accumulate_wheel_lines(&mut remainder, -1), 1);
        assert_eq!(remainder, 0);
        // Twelve -10 ticks equal one full detent (+3 lines down total).
        let down: isize = (0..12)
            .map(|_| accumulate_wheel_lines(&mut remainder, -10))
            .sum();
        assert_eq!((down, remainder), (3, 0));
        // Full mouse detents still move ±3 lines immediately.
        assert_eq!(accumulate_wheel_lines(&mut remainder, 120), -3);
        assert_eq!(accumulate_wheel_lines(&mut remainder, -120), 3);
    }

    #[test]
    fn app_card_title_resolves_legacy_system_localization_keys() {
        let loc = LocaleService::new(&[]);
        loc.set_language("vi");
        let sys = Item::new(
            "sys:taskManager",
            vnotch_core::spotlight::SpotlightResultKind::Settings,
            "spotlight.system.taskManager",
            r"C:\Windows\System32\Taskmgr.exe",
        );
        let resolved = localized_app_title(&sys, &loc);
        assert!(!resolved.starts_with("spotlight.system."));
        assert_eq!(resolved, loc.get("spotlight.system.taskManager"));

        let app = Item::new(
            "app:notepad",
            vnotch_core::spotlight::SpotlightResultKind::Application,
            "Notepad",
            r"C:\Windows\notepad.exe",
        );
        assert_eq!(localized_app_title(&app, &loc), "Notepad");
    }
}
