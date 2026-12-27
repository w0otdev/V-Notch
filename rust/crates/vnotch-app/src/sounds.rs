//! The main window and its popups share M07's burst gate and audio voices.
use crate::media::report;
use crossbeam_channel::{Receiver, Sender, bounded};
use std::cell::RefCell;
use std::time::Instant;
use vnotch_core::audio::{GateEvalInput, InteractionCue};
use vnotch_core::settings::NotchSettings;
use vnotch_rust::sys::m07::sfx;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_and_muted_feedback_never_opens_an_audio_device() {
        let mut data = NotchSettings {
            enable_interaction_sounds: false,
            ..Default::default()
        };
        assert!(level(&data).is_none());
        data.enable_interaction_sounds = true;
        data.interaction_sound_volume = 0.0;
        assert!(level(&data).is_none());
        data.interaction_sound_volume = 0.55;
        assert!((level(&data).unwrap() - 0.55).abs() < 0.00001);
        data.interaction_sound_volume = f64::NAN;
        assert!(level(&data).is_none());
        stop();
    }

    #[test]
    fn spotlight_audio_path_prefers_m4a_and_falls_back_to_mp3_in_parents() -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!("VNotch-SfxPath-{}", std::process::id()));
        let nested = root.join("a").join("b");
        let assets = root.join("Assets");
        std::fs::create_dir_all(&nested)?;
        std::fs::create_dir_all(&assets)?;
        let mp3 = assets.join("SPL_CLICK_SFX.mp3");
        let m4a = assets.join("SPL_CLICK_SFX.m4a");
        let _ = std::fs::remove_file(&m4a);
        std::fs::write(&mp3, b"mp3")?;
        assert_eq!(
            resolve_spotlight_audio(&nested).as_deref(),
            Some(mp3.as_path())
        );
        std::fs::write(&m4a, b"m4a")?;
        assert_eq!(
            resolve_spotlight_audio(&nested).as_deref(),
            Some(m4a.as_path())
        );
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}

fn level(settings: &NotchSettings) -> Option<f32> {
    let gain = settings.interaction_sound_volume;
    if !settings.enable_interaction_sounds || !gain.is_finite() || gain <= 0.0 {
        return None;
    }
    let units = vnotch_core::platform::round_to_i32_ties_even(gain.min(1.0) * 65535.0);
    Some(f32::from(u16::try_from(units).ok()?) / 65535.0)
}

type Sound = (Option<InteractionCue>, f32, Instant);

struct Audio {
    tx: Sender<Sound>,
    thread: std::thread::JoinHandle<()>,
}

thread_local! {
    static AUDIO: RefCell<Option<Audio>> = const {RefCell::new(None)};
}

pub fn stop() {
    if let Some(Audio { tx, thread }) = AUDIO.take() {
        drop(tx);
        if thread.join().is_err() {
            report(format_args!(
                "Interaction sound thread stopped unexpectedly"
            ));
        }
    }
}

pub fn play(data: &NotchSettings, cue: InteractionCue) {
    enqueue(data, Some(cue));
}

pub fn spotlight(data: &NotchSettings) {
    enqueue(data, None);
}

fn enqueue(data: &NotchSettings, cue: Option<InteractionCue>) {
    if cfg!(test) || std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some() {
        return;
    }
    let Some(gain) = level(data) else {
        if AUDIO.with_borrow(Option::is_some) {
            stop();
        }
        return;
    };
    AUDIO.with_borrow_mut(|audio| {
        if audio.as_ref().is_some_and(|a| a.thread.is_finished()) {
            *audio = None;
        }
        if audio.is_none() {
            let (tx, rx) = bounded(8);
            match std::thread::Builder::new()
                .name("ui-sounds".into())
                .stack_size(512 * 1024)
                .spawn(move || {
                    if let Err(error) = run(&rx) {
                        report(format_args!("Interaction sounds: {error}"));
                    }
                }) {
                Ok(thread) => *audio = Some(Audio { tx, thread }),
                Err(error) => report(format_args!("Starting interaction sounds: {error}")),
            }
        }
        if let Some(worker) = audio {
            // A saturated queue already covers this burst. Do not delay input.
            let _ = worker.tx.try_send((cue, gain, Instant::now()));
        }
    });
}

struct Engine(i64);

impl Drop for Engine {
    fn drop(&mut self) {
        if !sfx::destroy_sfx_engine(self.0) {
            report(format_args!("Missing interaction sound engine"));
        }
    }
}

fn resolve_spotlight_audio(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut current = Some(start);
    for _ in 0..6 {
        let dir = current?;
        let assets = dir.join("Assets");
        for name in ["SPL_CLICK_SFX.m4a", "SPL_CLICK_SFX.mp3"] {
            let candidate = assets.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        current = dir.parent();
    }
    None
}

fn load_spotlight(engine: &Engine) -> crate::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    let exe = std::env::current_exe()?;
    let Some(file) = exe.parent().and_then(resolve_spotlight_audio) else {
        return Ok(false);
    };
    let path: Vec<_> = file.as_os_str().encode_wide().collect();
    if let Err((error, _)) = sfx::sfx_spotlight_load(engine.0, &path) {
        report(format_args!("Spotlight sound: {error}"));
        return Ok(false);
    }
    Ok(true)
}

fn run(rx: &Receiver<Sound>) -> crate::Result<()> {
    let start = Instant::now();
    let engine = Engine(sfx::create_sfx_engine()?);
    let mut last = None;
    let mut loaded = false;
    let mut reported = false;
    for (cue, gain, at) in rx {
        let elapsed = at.saturating_duration_since(start);
        let now_ms = i64::try_from(elapsed.as_millis())?;
        let result = if let Some(cue) = cue {
            let input = GateEvalInput {
                cue: cue as i32,
                now_ms,
                has_override: false,
                random: elapsed.subsec_nanos(),
            };
            sfx::sfx_interaction_play(engine.0, input, gain)
        } else {
            if last.is_some_and(|prev| now_ms - prev < 220) {
                continue;
            }
            last = Some(now_ms);
            if !loaded {
                loaded = load_spotlight(&engine)?;
                if !loaded {
                    continue;
                }
            }
            sfx::sfx_spotlight_play(engine.0, (gain * 1.35).min(1.0))
        };
        if !reported && let Err(error) = &result {
            report(format_args!("Playing interaction sound: {error}"));
        }
        reported = result.is_err();
    }
    Ok(())
}
