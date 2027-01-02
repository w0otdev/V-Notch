use super::super::{NotchSettings, Result};
use super::ModelPanel;
use super::{Effect, HARDWARE, MODEL};
use crate::settings::Transfer;
use crate::settings_editor::{Choice, Editor, ModelStage, Section};
use crate::translation_models;
use crate::translation_models::backend::Unload;
use crate::translation_models::{Custom, CustomList, Job, Operation};
use std::io;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub(super) struct CustomJob {
    reply: crossbeam_channel::Receiver<std::result::Result<CustomList, &'static str>>,
    removed: Option<String>,
}

#[derive(Default)]
pub(super) struct ModelJobs {
    pub(super) model: Option<Job>,
    model_tick: Option<(std::time::Instant, u64)>,
    pub(super) custom_job: Option<CustomJob>,
    inspected: Option<String>,
    pub(super) watched_model: String,
    hardware: Option<crossbeam_channel::Receiver<(f64, f64, usize)>>,
    pub(super) custom_loaded: bool,
}

impl ModelJobs {
    pub(super) fn new(data: &NotchSettings) -> Self {
        Self {
            watched_model: data.translation_model_id.clone(),
            ..Self::default()
        }
    }

    pub(super) fn detect_hardware(&mut self, hwnd: HWND, editor: &Editor) -> Result<()> {
        if self.hardware.is_some() || editor.hardware.is_some() {
            return Ok(());
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("translation-hardware".into())
            .spawn(move || {
                let _ = tx.send(crate::settings::translation_hardware());
            })?;
        // SAFETY: Owned by this dialog until the worker replies or the HWND closes.
        if unsafe { SetTimer(hwnd, HARDWARE, 50, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.hardware = Some(rx);
        Ok(())
    }

    pub(super) fn poll_hardware(&mut self, hwnd: HWND, editor: &mut Editor) -> Effect {
        let Some(rx) = &self.hardware else {
            return Effect::None;
        };
        match rx.try_recv() {
            Ok(info) => editor.hardware = Some(info),
            Err(crossbeam_channel::TryRecvError::Empty) => return Effect::None,
            Err(error) => crate::media::report(format_args!("Translation hardware: {error}")),
        }
        self.hardware = None;
        // SAFETY: No subsequent hardware reply is pending for this HWND.
        unsafe { KillTimer(hwnd, HARDWARE) };
        Effect::Paint
    }

    fn start_custom(
        &mut self,
        (hwnd, editor): (HWND, &mut Editor),
        operation: Custom,
        unload: Option<Unload>,
    ) -> Result<()> {
        if self.model.is_some() || self.custom_job.is_some() {
            return Ok(());
        }
        let (kind, removed) = match &operation {
            Custom::List => (Operation::Check, None),
            Custom::Import(..) => (Operation::Import, None),
            Custom::Remove(id) => (Operation::Remove, Some(id.clone())),
        };
        // SAFETY: This dialog serializes catalog changes and built-in model operations.
        if unsafe { SetTimer(hwnd, MODEL, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let reply = translation_models::custom_models(operation, unload).inspect_err(|_| {
            // SAFETY: No operation owns this timer if the worker failed to start.
            unsafe { KillTimer(hwnd, MODEL) };
        })?;
        self.custom_job = Some(CustomJob { reply, removed });
        editor.model.operation = Some(kind);
        editor.model.stage = match kind {
            Operation::Import => ModelStage::Importing,
            Operation::Remove => ModelStage::Removing,
            _ => ModelStage::Idle,
        };
        editor.model.percent = 0;
        editor.model.downloaded_bytes = 0;
        editor.model.bytes_per_sec = 0.0;
        editor.model.status = None;
        Ok(())
    }

    fn begin_model_job(
        &mut self,
        (hwnd, editor): (HWND, &mut Editor),
        operation: Operation,
        job: Job,
    ) -> Result<()> {
        // SAFETY: This HWND exclusively owns the model job and its polling timer.
        if unsafe { SetTimer(hwnd, MODEL, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.begin_model(editor, operation, job);
        Ok(())
    }

    pub(super) fn model_progress(
        &mut self,
        editor: &mut Editor,
        progress: u8,
        runtime: bool,
    ) -> Effect {
        if !self.update_progress(&mut editor.model, progress, runtime) {
            return Effect::None;
        }
        if editor.section == Section::Translation || editor.searching() {
            Effect::Paint
        } else {
            Effect::None
        }
    }

    fn poll_custom(
        &mut self,
    ) -> Option<(CustomJob, std::result::Result<CustomList, &'static str>)> {
        use crossbeam_channel::TryRecvError;
        let job = self.custom_job.take()?;
        let result = match job.reply.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => {
                self.custom_job = Some(job);
                return None;
            }
            Err(TryRecvError::Disconnected) => Err("translation.installUnexpected"),
        };
        Some((job, result))
    }

    fn begin_model(&mut self, editor: &mut Editor, operation: Operation, job: Job) {
        self.model = Some(job);
        self.model_tick = Some((std::time::Instant::now(), 0));
        let model = &mut editor.model;
        model.operation = Some(operation);
        model.stage = match operation {
            Operation::Download => ModelStage::Connecting,
            Operation::Import => ModelStage::Importing,
            Operation::Remove => ModelStage::Removing,
            Operation::Check => ModelStage::Idle,
        };
        model.total_bytes = translation_models::selected(&editor.data)
            .map_or(0, |m| m.assets.iter().map(|a| a.size_bytes).sum());
        model.downloaded_bytes = 0;
        model.bytes_per_sec = 0.0;
        model.percent = 0;
        model.status = None;
    }

    fn finish_model(&mut self, editor: &mut Editor) {
        self.model = None;
        self.model_tick = None;
        editor.model.operation = None;
        editor.model.stage = ModelStage::Idle;
        editor.model.bytes_per_sec = 0.0;
    }

    fn update_progress(
        &mut self,
        model: &mut crate::settings_editor::ModelPanel,
        progress: u8,
        runtime: bool,
    ) -> bool {
        let was_runtime = model.stage == ModelStage::Runtime;
        if model.percent == progress && was_runtime == runtime {
            return false;
        }
        model.percent = progress;
        if runtime {
            model.stage = ModelStage::Runtime;
            return true;
        }
        if was_runtime {
            self.model_tick = Some((std::time::Instant::now(), 0));
        }
        model.stage = match progress {
            0 => ModelStage::Connecting,
            100.. => ModelStage::Verifying,
            _ => ModelStage::Downloading,
        };
        let dl = model.total_bytes.saturating_mul(u64::from(progress)) / 100;
        if let Some((last, prev_dl)) = self.model_tick {
            let dt = last.elapsed().as_secs_f64();
            if dt > 0.05 && dl >= prev_dl {
                let delta =
                    u32::try_from((dl - prev_dl).min(u64::from(u32::MAX))).unwrap_or(u32::MAX);
                model.bytes_per_sec = f64::from(delta) / dt;
                self.model_tick = Some((std::time::Instant::now(), dl));
            }
        }
        model.downloaded_bytes = dl;
        true
    }

    fn should_cancel_model_job(job: &Job, id: Option<&str>, data: &NotchSettings) -> bool {
        Some(job.id.as_str()) != id
            || (job.operation == Operation::Download
                && (data.enable_local_only_mode || !data.enable_live_translation))
    }
}

impl ModelPanel<'_> {
    pub(super) fn pick_model(&mut self) -> Result<Option<String>> {
        let Some(profile) = translation_models::selected(&self.input.editor.data) else {
            return Ok(None);
        };
        let first = profile
            .assets
            .first()
            .ok_or("Empty translation model manifest")?;
        let filter = format!("{}\0{}\0", profile.display_name, first.name);
        let Some(path) = self.files().pick_file(Transfer::Import, Some(&filter))? else {
            return Ok(None);
        };
        let path = std::path::Path::new(&path);
        if path
            .file_name()
            .is_none_or(|name| !name.eq_ignore_ascii_case(first.name))
        {
            self.input.editor.model.status = Some("translation.modelInvalid");
            return Ok(None);
        }
        Ok(Some(
            path.parent()
                .and_then(std::path::Path::to_str)
                .ok_or("Invalid model directory")?
                .to_string(),
        ))
    }

    pub(super) fn import_custom(&mut self) -> Result<()> {
        use vnotch_core::translation::policy::PromptKind;
        if self.models.model.is_some() || self.models.custom_job.is_some() || self.input.probe {
            return Ok(());
        }
        let kind = match self.input.editor.model.prompt {
            1 => PromptKind::TranslateGemma,
            2 => PromptKind::Hunyuan,
            _ => PromptKind::General,
        };
        if let Some(path) = self
            .files()
            .pick_file(Transfer::Import, Some("GGUF\0*.gguf\0"))?
        {
            self.models.start_custom(
                (self.input.hwnd, self.input.editor),
                Custom::Import(path.into(), kind),
                None,
            )?;
        }
        Ok(())
    }

    pub(super) fn replace_custom_models(&mut self, models: CustomList) -> Option<String> {
        let mut additions = models
            .keys()
            .filter(|id| !self.input.editor.model.custom.contains_key(*id));
        let imported = additions
            .next()
            .cloned()
            .filter(|_| additions.next().is_none());
        self.input.editor.model.custom = models;
        if self
            .input
            .editor
            .input
            .dropdown
            .is_some_and(|p| p.kind == Choice::Model)
        {
            self.input.ui.pointer.pressed = None;
            let _ = self.input.pointer_input().cancel_active_drag();
            self.input.editor.input.dropdown = None;
        }
        imported
    }

    pub(super) fn finish_custom(
        &mut self,
        operation: Option<Operation>,
        removed: Option<String>,
        models: CustomList,
    ) -> Effect {
        let imported = self.replace_custom_models(models);
        if let Some(id) = removed {
            let replaced_saved = self.input.editor.remove_custom_selection(&id);
            self.models.inspected = None;
            return if replaced_saved {
                Effect::CustomSelectionReset
            } else {
                Effect::Preview
            };
        } else if operation == Some(Operation::Import) {
            if let Some(id) = imported {
                self.input.editor.select_custom_model(id);
            }
        } else {
            return Effect::Paint;
        }
        self.models.inspected = None;
        Effect::Preview
    }

    pub(super) fn poll_custom(&mut self) -> Effect {
        let Some((job, result)) = self.models.poll_custom() else {
            return Effect::None;
        };
        // SAFETY: The owning thread cancels its window timer by the same numeric ID.
        unsafe { KillTimer(self.input.hwnd, MODEL) };
        let operation = self.input.editor.model.operation.take();
        self.input.editor.model.stage = ModelStage::Idle;
        self.input.editor.model.bytes_per_sec = 0.0;
        match result {
            Ok(models) => self.finish_custom(operation, job.removed, models),
            Err(key) => {
                self.input.editor.model.status = Some(key);
                Effect::Paint
            }
        }
    }

    pub(super) fn handle_model(
        &mut self,
        operation: Operation,
        unload: Option<Unload>,
    ) -> Result<()> {
        if self.models.custom_job.is_some() || (self.input.probe && operation != Operation::Check) {
            return Ok(());
        }
        let id = &self.input.editor.data.translation_model_id;
        if operation == Operation::Remove && self.input.editor.model.custom.contains_key(id) {
            let operation = Custom::Remove(id.clone());
            return self.models.start_custom(
                (self.input.hwnd, self.input.editor),
                operation,
                unload,
            );
        }
        if let Some(job) = &self.models.model {
            if job.operation == Operation::Download && operation == Operation::Download {
                job.cancel();
            }
            return Ok(());
        }
        if operation == Operation::Download
            && (self.input.editor.data.enable_local_only_mode
                || self.input.editor.baseline().enable_local_only_mode)
        {
            self.input.editor.model.status = Some("translation.downloadBlocked");
            return Ok(());
        }
        let source = if operation == Operation::Import {
            let Some(folder) = self.pick_model()? else {
                return Ok(());
            };
            Some(folder)
        } else {
            None
        };
        let job = Job::start(&self.input.editor.data, operation, source, unload)?;
        self.models
            .begin_model_job((self.input.hwnd, self.input.editor), operation, job)
    }

    pub(super) fn loading_custom_models(&mut self) -> bool {
        if self.models.custom_job.is_some() {
            return true;
        }
        if !self.models.custom_loaded
            && (self.input.editor.section == Section::Translation || self.input.editor.searching())
            && self.models.model.is_none()
        {
            self.models.custom_loaded = true;
            if let Err(error) =
                self.models
                    .start_custom((self.input.hwnd, self.input.editor), Custom::List, None)
            {
                self.input.editor.model.status = Some("translation.modelIoFailed");
                crate::media::report(format_args!("Custom model discovery: {error}"));
            } else {
                return true;
            }
        }
        false
    }

    pub(super) fn watch_model(&mut self) {
        if self.models.watched_model != self.input.editor.data.translation_model_id {
            self.models
                .watched_model
                .clone_from(&self.input.editor.data.translation_model_id);
            self.input.editor.model.installed = false;
            self.models.inspected = None;
            self.input.editor.model.status = None;
        }
        if self.loading_custom_models() {
            return;
        }
        let data = &self.input.editor.data;
        let id = translation_models::selected(data)
            .map(|p| p.id)
            .or_else(|| {
                self.input
                    .editor
                    .model
                    .custom
                    .contains_key(&data.translation_model_id)
                    .then_some(data.translation_model_id.as_str())
            });
        if let Some(job) = &self.models.model {
            if ModelJobs::should_cancel_model_job(job, id, data) {
                job.cancel();
                self.models.inspected = None;
            }
            return;
        }
        if (self.input.editor.section != Section::Translation && !self.input.editor.searching())
            || self.models.inspected.as_deref() == id
        {
            return;
        }
        self.inspect_model(id.map(str::to_owned));
    }

    pub(super) fn inspect_model(&mut self, id: Option<String>) {
        self.models.inspected = id;
        self.input.editor.model.installed = false;
        if self.models.inspected.is_none() {
            self.input.editor.model.status = Some("translation.modelInvalid");
        } else if let Err(error) = self.handle_model(Operation::Check, None) {
            self.input.editor.model.status = Some("translation.modelIoFailed");
            crate::media::report(format_args!("Translation model discovery: {error}"));
        }
    }

    pub(super) fn poll_model(&mut self) -> Effect {
        use crossbeam_channel::TryRecvError;
        if self.models.custom_job.is_some() {
            return self.poll_custom();
        }
        let Some(job) = &self.models.model else {
            return Effect::None;
        };
        let result = match job.reply.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                let (progress, runtime) = job.progress();
                return self
                    .models
                    .model_progress(self.input.editor, progress, runtime);
            }
            Err(TryRecvError::Disconnected) => Err("translation.installUnexpected"),
        };
        let changed = result.is_ok()
            && job.id == self.input.editor.data.translation_model_id
            && self.input.editor.model.operation != Some(Operation::Check);
        if self.input.editor.data.translation_model_id == job.id {
            match result {
                Ok(installed) => self.input.editor.model.installed = installed,
                Err(key) => self.input.editor.model.status = Some(key),
            }
        }
        self.models.finish_model(self.input.editor);
        // SAFETY: The owning thread cancels its window timer by the same numeric ID.
        unsafe { KillTimer(self.input.hwnd, MODEL) };
        if changed {
            Effect::ModelChanged
        } else {
            Effect::Paint
        }
    }
}
