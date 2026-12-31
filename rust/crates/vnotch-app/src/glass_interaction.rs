//! Pointer and light samples sent to the native Liquid Glass lens.
use vnotch_core::glass::GlassInteractionState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensInput {
    pub pointer: (f64, f64),
    pub active: f64,
    pub press: f64,
    pub flex: f64,
    pub light: (f64, f64),
}

impl LensInput {
    // A standalone WPF shader has a different initial light from a bound controller.
    pub const SHADER_DEFAULTS: Self = Self {
        pointer: (0.5, 0.5),
        active: 0.0,
        press: 0.0,
        flex: 1.1,
        light: (0.15, -0.15),
    };

    fn update(&mut self, state: &GlassInteractionState, settled: bool) {
        let tolerance = if settled { 0.0 } else { 1e-4 };
        for (channel, value) in [
            (&mut self.pointer.0, state.x),
            (&mut self.pointer.1, state.y),
            (&mut self.active, state.active),
            (&mut self.press, state.press),
            (&mut self.light.0, state.light_x),
            (&mut self.light.1, state.light_y),
        ] {
            if (*channel - value).abs() > tolerance {
                *channel = value;
            }
        }
    }
}

pub struct Interaction {
    state: GlassInteractionState,
    output: LensInput,
    last_ms: Option<f64>,
}

impl Default for Interaction {
    fn default() -> Self {
        let mut state = GlassInteractionState {
            target_x: 0.5,
            target_y: 0.5,
            ..Default::default()
        };
        state.snap_to_targets();
        let mut output = LensInput::SHADER_DEFAULTS;
        output.update(&state, true);
        Self {
            state,
            output,
            last_ms: None,
        }
    }
}

impl Interaction {
    pub fn animating(&self) -> bool {
        self.last_ms.is_some()
    }

    pub fn move_to(&mut self, (x, y): (f64, f64), held: bool, now: f64) {
        self.state.target_x = x.clamp(0.0, 1.0);
        self.state.target_y = y.clamp(0.0, 1.0);
        self.state.active_target = 1.0;
        if !held {
            self.state.press_target = 0.0;
        }
        self.last_ms.get_or_insert(now);
    }

    pub fn press(&mut self, point: (f64, f64), now: f64) {
        self.move_to(point, true, now);
        self.state.press_target = 1.0;
        self.state.press = 0.7;
    }

    pub fn release(&mut self, inside: bool, now: f64) {
        self.state.press_target = 0.0;
        self.state.active_target = f64::from(u8::from(inside));
        self.last_ms.get_or_insert(now);
    }

    pub fn hide(&mut self) {
        self.state.active_target = 0.0;
        self.state.press_target = 0.0;
        self.snap();
    }

    fn snap(&mut self) {
        self.state.snap_to_targets();
        self.output.update(&self.state, true);
        self.last_ms = None;
    }

    pub fn sample(&mut self, now: f64, reduced_motion: bool) -> LensInput {
        if let Some(previous) = self.last_ms {
            if reduced_motion {
                self.snap();
            } else if now > previous {
                let settled = self.state.advance((now - previous) * 0.001);
                self.output.update(&self.state, settled);
                self.last_ms = (!settled).then_some(now);
            }
        }
        let mut sample = self.output;
        if reduced_motion {
            sample.press = 0.0;
            sample.flex = 0.0;
        }
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_release_and_leave_return_to_exact_rest_without_an_idle_timer() {
        let mut interaction = Interaction::default();
        let rest = interaction.sample(0.0, false);
        assert_eq!(rest.light, (0.5, -0.08));
        assert!(!interaction.animating());
        interaction.press((0.75, 0.25), 6000.0);
        let pressed = interaction.sample(6016.0, false);
        assert!(pressed.press > 0.7 && pressed.pointer.0 < 0.75);
        // The first x displacement is below the WPF lens upload threshold.
        assert!(interaction.state.light_x > rest.light.0);
        assert_eq!(pressed.light.0, rest.light.0);
        assert!(pressed.light.1 > rest.light.1);
        assert!(interaction.sample(6032.0, false).light.0 > rest.light.0);
        interaction.move_to((1.25, -0.25), false, 6036.0);
        interaction.release(false, 6046.0);
        for tick in 1..=180 {
            interaction.sample(6046.0 + f64::from(tick) * 1000.0 / 60.0, false);
        }
        assert!(!interaction.animating());
        assert_eq!(
            interaction.sample(10000.0, false),
            LensInput {
                pointer: (1.0, 0.0),
                ..rest
            }
        );
    }

    #[test]
    fn reduced_motion_snaps_drag_and_clears_a_missed_button_up() {
        let mut interaction = Interaction::default();
        interaction.press((0.9, 0.45), 0.0);
        let pressed = interaction.sample(1.0, true);
        assert_eq!(pressed.pointer, (0.9, 0.45));
        assert!(pressed.flex.abs() < f64::EPSILON);
        assert!(pressed.press.abs() < f64::EPSILON);
        let restored = interaction.sample(1.5, false);
        assert!(restored.flex > 0.0 && restored.press > 0.99);
        assert!((pressed.light.1 - 0.45).abs() < 1e-9);
        assert!(!interaction.animating());
        interaction.move_to((0.6, 0.6), false, 2.0);
        let released = interaction.sample(2.0, true);
        assert_eq!(released.light, (0.5, -0.08));
        assert!(released.active > 0.99 && released.press.abs() < f64::EPSILON);
        interaction.release(false, 3.0);
        interaction.hide();
        assert!(!interaction.animating());
        assert_eq!(interaction.sample(4.0, false).pointer, (0.6, 0.6));
    }

    #[test]
    fn repeated_mouse_moves_never_postpone_a_running_spring() {
        let mut interaction = Interaction::default();
        interaction.move_to((0.1, 0.3), false, 10.0);
        interaction.move_to((0.2, 0.4), false, 25.0);
        let sample = interaction.sample(26.0, false);
        assert!(sample.active > 0.01 && sample.pointer.0 < 0.495);
    }
}
