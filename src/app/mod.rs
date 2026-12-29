mod actions;
mod input;
mod io;
mod playback;
mod ui;
mod window;

use crate::{
    commands::ToneControl,
    document::{Adjustments, AspectRatio, CropSelection, Document, Pixels, Size},
    files::{ExportSettings, Format, GifFrame, SourceInfo},
    graphics::Gpu,
    settings::{self, Settings},
    ui::{
        annotation::{PreviewCache, Tool},
        canvas::Camera,
        command_line::CommandLine,
        navigation::ToolbarFocus,
    },
};
use egui::Context;
use input::CropRepeat;
use io::FileEvent;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use ui::UiAction;
use winit::{event_loop::EventLoopProxy, window::Window};

pub enum Event {
    Repaint(Instant),
    File(FileEvent),
    GifAdvanced(u64, Result<Option<GifFrame>, String>),
}

struct Display {
    window: Arc<Window>,
    gpu: Gpu,
    input: egui_winit::State,
}

#[derive(Clone)]
pub(crate) enum Next {
    Open,
    File(PathBuf),
    Exit,
}

struct Resize {
    width: String,
    height: String,
    lock: bool,
    original: Size,
    ratio: Option<AspectRatio>,
}

struct AdjustmentDraft {
    tone: Adjustments,
    focus: Option<ToneControl>,
}

pub(crate) struct LoadedImage {
    pixels: Pixels,
    preview: Option<Pixels>,
    info: Box<SourceInfo>,
    gif: Option<playback::LoadedGif>,
}

struct OpenDocument {
    path: PathBuf,
    image: Document,
    output: ExportSettings,
    saved_paths: HashMap<PathBuf, crate::files::FileVersion>,
}

enum Picker {
    Open,
    Save {
        format: Format,
        next: Option<Next>,
        from_confirmation: bool,
    },
}

pub struct App {
    proxy: EventLoopProxy<Event>,
    initial: Option<PathBuf>,
    ctx: Context,
    display: Option<Display>,
    document: Option<OpenDocument>,
    gif: Option<playback::GifPlayback>,
    source_info: Option<Box<SourceInfo>>,
    open_id: u64,
    camera: Camera,
    zoom_percent: f32,
    crop: Option<CropSelection>,
    crop_repeat: CropRepeat,
    resize: Option<Resize>,
    adjustment: Option<AdjustmentDraft>,
    info_open: bool,
    annotation: Option<Tool>,
    annotation_preview: PreviewCache,
    settings: Settings,
    config_dir: PathBuf,
    settings_error: Option<String>,
    command_line: Option<CommandLine>,
    toolbar_visible: bool,
    toolbar_focus: ToolbarFocus,
    dialog_selection: usize,
    super_pressed: bool,
    picker: Option<(Picker, tokio::sync::oneshot::Sender<()>)>,
    picker_id: u64,
    pending: Option<Next>,
    saving: bool,
    copying: bool,
    quit_after_copy: bool,
    loading: bool,
    error: Option<String>,
    status: Option<(Instant, String)>,
    fatal: Option<String>,
    repaint_at: Option<Instant>,
    profile: bool,
    frame_profile: Option<crate::profile::FrameProfile>,
    first_photo_since: Option<Instant>,
    first_photo_ready: Option<Instant>,
    photo_job: Option<crate::profile::Job>,
}

impl App {
    pub fn new(
        proxy: EventLoopProxy<Event>,
        initial: Option<PathBuf>,
        launched: Instant,
    ) -> Result<Self, String> {
        let profile = crate::profile::enabled();
        let first_photo_since = (profile && initial.is_some()).then_some(launched);
        let ctx = Context::default();
        let repaint = proxy.clone();
        ctx.set_request_repaint_callback(move |request| {
            if let Some(at) = Instant::now().checked_add(request.delay) {
                let _ = repaint.send_event(Event::Repaint(at));
            }
        });
        let config_dir = settings::config_dir()
            .ok_or("Set XDG_CONFIG_HOME or HOME to locate Rimg's config files.")?;
        let mut settings = Settings::default();
        let settings_error = crate::profile::Stage::measure("settings_init", || {
            let error = settings.reload(&config_dir);
            settings.apply_theme(&ctx);
            error
        });
        Ok(Self {
            proxy,
            initial,
            ctx,
            display: None,
            document: None,
            gif: None,
            source_info: None,
            open_id: 0,
            camera: Camera::default(),
            zoom_percent: 100.0,
            crop: None,
            crop_repeat: CropRepeat::default(),
            resize: None,
            adjustment: None,
            info_open: false,
            annotation: None,
            annotation_preview: PreviewCache::default(),
            settings,
            config_dir,
            settings_error,
            command_line: None,
            toolbar_visible: false,
            toolbar_focus: ToolbarFocus::default(),
            dialog_selection: 0,
            super_pressed: false,
            picker: None,
            picker_id: 0,
            pending: None,
            saving: false,
            copying: false,
            quit_after_copy: false,
            loading: false,
            error: None,
            status: None,
            fatal: None,
            repaint_at: None,
            profile,
            frame_profile: profile.then(crate::profile::FrameProfile::default),
            first_photo_since,
            first_photo_ready: None,
            photo_job: None,
        })
    }

    pub fn finish(self) -> Result<(), String> {
        self.fatal.map_or(Ok(()), Err)
    }

    fn redraw(&self) {
        if let Some(display) = &self.display {
            display.window.request_redraw();
        }
    }

    fn has_pending_edit(&self) -> bool {
        self.crop.is_some()
            || self.resize.is_some()
            || self.adjustment.is_some()
            || self.annotation.as_ref().is_some_and(Tool::has_draft)
    }

    fn busy(&self) -> bool {
        self.picker.is_some() || self.loading
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
