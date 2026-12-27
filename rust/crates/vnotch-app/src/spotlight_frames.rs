//! Test-only driver for the isolated SpotlightFrameTests capture and compare.rs metric.
use super::{
    Host, Instant, Item, Kind, Model, Motion, NotchSettings, PathBuf, Pose, Result,
    SearchCompleteness, Spotlight, View, search,
};
use std::{env, fs, io::Write, time::Duration};
use vnotch_core::spotlight::AppSearchIndex;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_TIMER,
    TranslateMessage, WM_TIMER,
};

fn root() -> Result<PathBuf> {
    Ok(PathBuf::from(
        env::var_os("VNOTCH_SPOTLIGHT_FRAMES").ok_or("Missing Spotlight frames")?,
    ))
}

fn results() -> Vec<Item> {
    vec![
        Item::new(
            "one",
            Kind::Application,
            "Calculator",
            r"C:\Fixture\Calc.exe",
        )
        .with_subtitle("Application"),
        Item::new(
            "two",
            Kind::File,
            "Calculations.txt",
            r"C:\Fixture\Calculations.txt",
        )
        .with_subtitle("Fixture"),
    ]
}

fn series() -> Vec<(String, usize)> {
    let mut list = vec![("open".into(), 36)];
    for locale in "ar de en es fr hi id it ja ko nl pl pt ru tr vi zh".split_whitespace() {
        list.push((format!("idle-{locale}"), 1));
    }
    for (name, count) in [
        ("results", 22),
        ("selection", 18),
        ("actions-open", 26),
        ("actions-select", 13),
        ("actions-close", 24),
        ("empty", 22),
        ("partial", 4),
        ("unavailable", 4),
        ("many", 24),
        ("scroll", 18),
        ("partial-results", 24),
        ("back-to-empty", 22),
        ("clear", 22),
        ("close", 8),
    ] {
        list.push((name.into(), count));
    }
    list
}

const STEP: f64 = 1000. / 60.;

fn change(name: &str, now: f64, m: &mut Model, motion: &mut Motion, view: &mut View) {
    view.loc
        .set_language(name.strip_prefix("idle-").unwrap_or("en"));
    let time = now - STEP;
    let (query, rows) = match name {
        "results" => ("calc", results()),
        "selection" => {
            m.search.select(1, true, time);
            return;
        }
        "actions-open" => {
            m.show_menu(time);
            motion.resize(time, m.height(time));
            return;
        }
        "actions-select" => {
            m.select_action(1, time);
            return;
        }
        "actions-close" => {
            m.close_menu(time);
            motion.resize(time, m.height(time));
            return;
        }
        "empty" | "back-to-empty" => ("xyz", vec![]),
        "partial" => ("partial", vec![]),
        "unavailable" => ("offline", vec![]),
        "many" => {
            let rows = (1..=10)
                .map(|i| {
                    Item::new(
                        format!("app-{i}"),
                        Kind::Application,
                        format!("Fixture {i}"),
                        format!(r"C:\Fixture\App{i}.exe"),
                    )
                    .with_subtitle("Application")
                })
                .collect();
            ("fixture", rows)
        }
        "scroll" => {
            m.search.select(9, true, time);
            return;
        }
        "partial-results" => ("limited", results()),
        "clear" => ("", vec![]),
        "close" => {
            motion.close(now, None);
            return;
        }
        _ => return,
    };
    if name == "clear" {
        m.collapse = m.search.snapshot(time, m.partial_hint());
    }
    let g = m.search.begin(query.into(), time);
    let status = match name {
        "partial" | "partial-results" => SearchCompleteness::Partial,
        "unavailable" => SearchCompleteness::Unavailable,
        _ => SearchCompleteness::Complete,
    };
    m.search.publish((g, rows), Some(status), time);
    m.sync_esc_badge(time);
    if (motion.to.height - 66.).abs() < f64::EPSILON {
        m.reveal_at = Some(time);
    }
    motion.resize(time, m.height(time));
}

#[test]
#[ignore = "Requires WPF Spotlight captures"]
fn compare() -> Result<()> {
    compare_series(&series(), 912, "compare.csv")
}

#[test]
#[ignore = "Requires WPF Spotlight AI captures"]
fn compare_ai() -> Result<()> {
    let phases = [("open", 36), ("welcome", 36), ("markdown", 36)];
    compare_series(
        &phases.map(|(name, count)| (name.into(), count)),
        324,
        "native.csv",
    )
}

fn chat_phase(name: &str, model: &mut Model, view: &mut View) -> Result<()> {
    use vnotch_core::spotlight::SpotlightAiMessage;
    let settings = NotchSettings {
        save_ai_chat_history: false,
        allow_online_ai: false,
        ..Default::default()
    };
    let mut chat = super::ai::Chat::new(0, 0, PathBuf::new(), &settings);
    model.ai = true;
    model.index = usize::MAX;
    if name == "markdown" {
        chat.messages
            .push(SpotlightAiMessage::new("user", "How do I save a file?"));
        chat.messages.push(SpotlightAiMessage::new(
            "assistant",
            "**Save** with `Ctrl+S`.\n\n- Choose a folder\n- Enter a name",
        ));
    }
    chat.panel(model, &view.loc, (&mut view.font, view.scale))
}

struct FrameReport {
    dir: PathBuf,
    file: fs::File,
    passed: usize,
    total: usize,
    invalid: usize,
    worst: (f64, String),
}

fn compare_series(phases: &[(String, usize)], expected: usize, output: &str) -> Result<()> {
    let dir = root()?;
    let mut file = fs::File::create(dir.join(output))?;
    writeln!(
        file,
        "dpi,phase,frame,similarity,exact,render_us,width,height,opacity"
    )?;
    let mut report = FrameReport {
        dir,
        file,
        passed: 0,
        total: 0,
        invalid: 0,
        worst: (101., String::new()),
    };
    for dpi in [96, 120, 144] {
        report.compare_dpi(dpi, phases)?;
    }
    assert_eq!(report.total, expected);
    assert_eq!(
        report.passed, report.total,
        "invalid {}, worst {:?}",
        report.invalid, report.worst
    );
    Ok(())
}

fn apply_chat_phase(
    phase: &str,
    time: f64,
    (m, motion, view): (&mut Model, &mut Motion, &mut View),
) -> Result<()> {
    chat_phase(phase, m, view)?;
    if phase == "welcome" {
        m.reveal_at = Some(time);
        m.mode_switch_at = Some(time);
        m.ai_glow.set((true, false), time);
        m.sync_esc_badge(time);
        motion.resize(time, m.height(time));
    } else {
        let target = m.height(time);
        motion.from.height = target;
        motion.to.height = target;
        motion.duration = 0.;
    }
    Ok(())
}

impl FrameReport {
    fn compare_dpi(&mut self, dpi: u32, phases: &[(String, usize)]) -> Result<()> {
        let mut view = View::new(dpi, "en")?;
        // RenderTargetBitmap uses the rounded HWND viewport, including any
        // fractional DIP from the desktop monitor that hosts the WPF test.
        let (w, h) = viewport(&self.dir, dpi)?;
        assert!(view.image.width().abs_diff(w) <= 1 && view.image.height().abs_diff(h) <= 1);
        fs::write(
            self.dir.join(format!("viewport-{dpi}.txt")),
            format!("{w},{h}"),
        )?;
        view.image = image::RgbaImage::new(w, h);
        let mut m = Model::default();
        let mut motion = Motion::open(0., 66., None, false);
        let mut tick = 0;
        for (phase, count) in phases {
            if phase == "close" {
                tick += 60;
            }
            let start_time = f64::from(tick) * STEP;
            if matches!(phase.as_str(), "welcome" | "markdown") {
                apply_chat_phase(phase, start_time - STEP, (&mut m, &mut motion, &mut view))?;
            } else {
                change(phase, start_time, &mut m, &mut motion, &mut view);
            }
            for i in 0..*count {
                let now = f64::from(tick) * STEP;
                tick += 1;
                self.frame((phase, i, dpi), (&mut view, &m), (motion.sample(now), now))?;
            }
        }
        Ok(())
    }

    fn frame(
        &mut self,
        (phase, i, dpi): (&str, usize, u32),
        (view, model): (&mut View, &Model),
        (p, now): (Pose, f64),
    ) -> Result<()> {
        let start = Instant::now();
        view.draw(model, p, now)?;
        let us = start.elapsed().as_secs_f64() * 1e6;
        let name = format!("{phase}-{i:02}-{dpi}.png");
        let reference = crate::frame_batch::open(self.dir.join("wpf").join(&name))?.into_rgba8();
        let score = crate::compare::measure(&reference, &view.image);
        let (similarity, exact) = score.unwrap_or((0., 0.));
        self.invalid += usize::from(score.is_none());
        self.total += 1;
        self.passed += usize::from(similarity >= 99.);
        if similarity < self.worst.0 {
            self.worst = (similarity, name);
        }
        writeln!(
            self.file,
            "{dpi},{phase},{i},{similarity:.8},{exact:.6},{us:.2},{},{},{}",
            p.width, p.height, p.opacity
        )?;
        Ok(())
    }
}

fn viewport(dir: &std::path::Path, dpi: u32) -> Result<(u32, u32)> {
    use image::GenericImageView;
    Ok(crate::frame_batch::open(dir.join(format!("wpf/open-00-{dpi}.png")))?.dimensions())
}

fn process() -> Result<(f64, usize, usize)> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>())?,
        ..Default::default()
    };
    let mut start = FILETIME::default();
    let mut end = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: Pseudo-handle belongs to the current process. The OS only writes
    // to the stack buffers during the two calls.
    unsafe {
        let handle = GetCurrentProcess();
        if GetProcessTimes(
            handle,
            &raw mut start,
            &raw mut end,
            &raw mut kernel,
            &raw mut user,
        ) == 0
            || GetProcessMemoryInfo(handle, (&raw mut counters).cast(), counters.cb) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok((
        Duration::from_nanos((ticks(user) + ticks(kernel)) * 100).as_secs_f64() * 1000.,
        counters.WorkingSetSize,
        counters.PrivateUsage,
    ))
}
#[test]
#[ignore = "Requires the WPF viewport and an isolated desktop"]
fn bench() -> Result<()> {
    let dir = root()?;
    let mut output = fs::File::create(dir.join("process.csv"))?;
    let mut timings = fs::File::create(dir.join("render.csv"))?;
    writeln!(
        output,
        "phase,frames,cpu_ms,wall_ms,working_set,private_bytes"
    )?;
    writeln!(timings, "dpi,phase,frame,render_us")?;
    let mut views = Vec::new();
    let m = Model::default();
    for dpi in [96, 120, 144] {
        let mut view = View::new(dpi, "en")?;
        // The benchmark starts in a fresh process without the capture mapping.
        let size = fs::read_to_string(dir.join(format!("viewport-{dpi}.txt")))?;
        let (width, height) = size.split_once(',').ok_or("Invalid WPF viewport")?;
        let (w, h) = (width.parse()?, height.parse()?);
        assert!(view.image.width().abs_diff(w) <= 1 && view.image.height().abs_diff(h) <= 1);
        view.image = image::RgbaImage::new(w, h);
        view.draw(&m, Pose::default(), 0.)?;
        views.push((dpi, view));
    }
    for (phase, count) in [("idle", 0), ("render", 60)] {
        let before = process()?.0;
        let start = Instant::now();
        if count == 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        for i in 0..count {
            for (dpi, view) in &mut views {
                let now = Instant::now();
                view.draw(&m, Pose::default(), 0.)?;
                let us = now.elapsed().as_secs_f64() * 1e6;
                std::hint::black_box(&view.image);
                writeln!(timings, "{dpi},{phase},{i},{us:.2}")?;
            }
        }
        let wall = start.elapsed().as_secs_f64() * 1000.;
        let (cpu, working, private) = process()?;
        writeln!(
            output,
            "{phase},{},{},{wall},{working},{private}",
            count * 3,
            cpu - before
        )?;
    }
    drop(views);
    measure_caret(&dir, &mut output)?;
    measure_search(&dir)
}

fn measure_caret(dir: &std::path::Path, output: &mut fs::File) -> Result<()> {
    let settings = NotchSettings {
        enable_spotlight: false,
        enable_local_only_mode: true,
        save_ai_chat_history: false,
        ..Default::default()
    };
    let mut popup = Spotlight::new(std::ptr::null_mut(), dir.join("profile"), &settings, false)?;
    popup.sync_surface()?;
    popup.visibility.open = true;
    popup.model.focus = true;
    popup.draw()?;
    let cpu = process()?.0;
    let start = Instant::now();
    let mut frames = 0;
    while start.elapsed() < Duration::from_secs(2) {
        let mut message = MSG::default();
        // SAFETY: Only this fixture's hidden HWND and children are dispatched.
        unsafe {
            if PeekMessageW(&raw mut message, popup.host.hwnd, 0, 0, PM_REMOVE) == 0 {
                MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 70, QS_TIMER);
                continue;
            }
            if message.message == WM_TIMER {
                frames += 1;
            }
            if !popup.handle_message(&message)? {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    let wall = start.elapsed().as_secs_f64() * 1000.;
    let (after, working, private) = process()?;
    writeln!(
        output,
        "caret,{frames},{},{wall},{working},{private}",
        after - cpu
    )?;
    popup.shutdown()?;
    Ok(())
}

fn measure_search(dir: &std::path::Path) -> Result<()> {
    let mut views = Vec::new();
    for dpi in [96, 120, 144] {
        views.push((dpi, View::new(dpi, "en")?));
    }
    let host = Host::new(std::ptr::null_mut())?;
    let mut m = Model::default();
    m.focus = true;
    let mut rows = results();
    for i in 2..1000 {
        rows.push(Item::new(
            i.to_string(),
            Kind::Application,
            format!("Fixture {i}"),
            format!("fixture-{i}"),
        ));
    }
    let index = AppSearchIndex::new(rows);
    let mut latency = fs::File::create(dir.join("latency.csv"))?;
    writeln!(latency, "sample,dpi,edit_to_frame_us,search_us")?;
    for i in 0..300 {
        let (dpi, view) = &mut views[i % 3];
        let query = ["c", "cal", "calc", "fixture 42", "tiếng Việt"][i % 5];
        let t = Instant::now();
        host.set(query, false);
        let (text, range) = host.read();
        m.selection = range;
        let g = m.search.begin(text, 0.);
        view.draw(&m, Pose::default(), 0.)?;
        let input = t.elapsed().as_secs_f64() * 1e6;
        let t = Instant::now();
        let found = index.search(query, search::LIMIT);
        let search = t.elapsed().as_secs_f64() * 1e6;
        m.search
            .publish((g, found), Some(SearchCompleteness::Complete), 0.);
        writeln!(latency, "{i},{dpi},{input:.2},{search:.2}")?;
    }
    Ok(())
}
