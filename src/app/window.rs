use super::{App, Display, Event, Next};
use crate::graphics::Gpu;
use std::{sync::Arc, time::Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    platform::wayland::WindowAttributesExtWayland,
    window::{Window, WindowId},
};

const APP_ID: &str = "io.github.rimg.Rimg";

impl ApplicationHandler<Event> for App {
    fn exiting(&mut self, _events: &ActiveEventLoop) {
        if let Some(profile) = &mut self.frame_profile {
            profile.flush();
        }
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.display.is_some() {
            return;
        }
        let start = Instant::now();
        let initial = self.initial.take().map(|path| self.start_load(path));
        let result = (|| {
            let attributes = Window::default_attributes()
                .with_title("Rimg")
                .with_inner_size(LogicalSize::new(960.0, 640.0))
                .with_min_inner_size(LogicalSize::new(360.0, 240.0))
                .with_name(APP_ID, "");
            let window = Arc::new(
                events
                    .create_window(attributes)
                    .map_err(|err| err.to_string())?,
            );
            let gpu = crate::profile::Stage::measure("gpu_init", || {
                // Let the worker resize while Vulkan creates the device and pipelines.
                futures_lite::future::block_on(Gpu::new(window.clone(), |texture_limit| {
                    if let Some(sender) = initial {
                        let _ = sender.send(super::io::PreviewTarget {
                            viewport: window.inner_size(),
                            texture_limit,
                        });
                    }
                }))
            })?;
            let input = egui_winit::State::new(
                self.ctx.clone(),
                egui::ViewportId::ROOT,
                &*window,
                Some(window.scale_factor() as f32),
                window.theme(),
                Some(gpu.max_texture_dimension() as usize),
            );
            Ok::<_, String>(Display { window, input, gpu })
        })();
        match result {
            Ok(display) => {
                self.display = Some(display);
                self.redraw();
                eprintln!("rimg: graphics ready in {} ms", start.elapsed().as_millis());
            }
            Err(error) => {
                self.fatal = Some(error);
                events.exit();
            }
        }
    }

    fn new_events(&mut self, events: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.repaint_at = None;
            events.set_control_flow(ControlFlow::Wait);
            self.redraw();
        }
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Repaint(at) if at > Instant::now() => {
                schedule_redraw(&mut self.repaint_at, at, events);
                return;
            }
            Event::Repaint(_) => {}
            Event::GifAdvanced(id, result) => {
                let Some(gif) = self.gif.as_mut().filter(|gif| gif.id == id) else {
                    return;
                };
                match result {
                    Ok(Some(frame)) => {
                        gif.receive(Some(frame));
                        // A prefetched frame only changes the screen at its deadline.
                        let Some(at) = gif.next_deadline() else {
                            return;
                        };
                        if at > Instant::now() {
                            schedule_redraw(&mut self.repaint_at, at, events);
                            return;
                        }
                    }
                    Ok(None) => gif.receive(None),
                    Err(error) => {
                        gif.receive(None);
                        self.error = Some(format!("Could not play GIF: {error}"));
                    }
                }
            }
            Event::File(event) => self.complete_file_job(events, event),
        }
        self.redraw();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(display) = &mut self.display else {
            return;
        };
        if display.window.id() != id {
            return;
        }
        if let Some(profile) = &mut self.frame_profile {
            match event {
                WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Touch(_) => profile.input(Instant::now()),
                WindowEvent::Focused(false) | WindowEvent::Occluded(true) => profile.clear_input(),
                _ => {}
            }
        }
        let response = display.input.on_window_event(&display.window, &event);
        // egui asks to repaint for RedrawRequested itself. This event already draws.
        if response.repaint && !matches!(event, WindowEvent::RedrawRequested) {
            display.window.request_redraw();
        }
        match event {
            WindowEvent::ModifiersChanged(modifiers) => {
                self.super_pressed = modifiers.state().super_key()
            }
            WindowEvent::Focused(false) => {
                self.super_pressed = false;
                self.crop_repeat.reset();
                Self::close_more(&self.ctx, &mut self.toolbar_focus, false);
            }
            WindowEvent::CloseRequested => self.request(Next::Exit, events),
            WindowEvent::DroppedFile(path) => self.request(Next::File(path), events),
            WindowEvent::Resized(_)
            | WindowEvent::ScaleFactorChanged { .. }
            | WindowEvent::Occluded(false) => self.redraw(),
            WindowEvent::RedrawRequested => {
                let frame_start = self.profile.then(Instant::now);
                if let Some(gif) = &mut self.gif {
                    if gif.advance_if_due(Instant::now()) {
                        display.gpu.upload_playback_frame(&gif.frame.pixels);
                    }
                    if let Some(at) = gif.next_deadline() {
                        schedule_redraw(&mut self.repaint_at, at, events);
                    }
                }
                let ui_start = self.profile.then(Instant::now);
                let input = display.input.take_egui_input(&display.window);
                let ctx = self.ctx.clone();
                let mut preview = None;
                let output = ctx.run_ui(input, |ui| {
                    preview = self.ui(ui, events);
                });
                let ui_elapsed = ui_start.map(|start| start.elapsed());
                let display = self.display.as_mut().expect("redraw requires a window");
                display
                    .input
                    .handle_platform_output(&display.window, output.platform_output.clone());
                match display.gpu.draw(
                    &display.window,
                    &ctx,
                    output,
                    preview.zip(
                        self.document
                            .as_ref()
                            .map(|doc| doc.image.source.as_ref())
                            .or_else(|| self.gif.as_ref().map(|gif| &gif.frame.pixels)),
                    ),
                    self.settings.canvas(),
                ) {
                    Ok(frame) => {
                        if frame.photo_presented
                            && !self.loading
                            && let Some(opened) = self.first_photo_since.take()
                        {
                            let _job = self.photo_job.map(crate::profile::Job::enter);
                            crate::profile::log_elapsed("first_photo", opened);
                            if let (Some(start), Some(ui), Some(gpu), Some(ready)) = (
                                frame_start,
                                ui_elapsed,
                                frame.timing,
                                self.first_photo_ready.take(),
                            ) {
                                eprintln!(
                                    "rimg profile first_wait_ms={:.3} first_frame_ms={:.3} first_ui_ms={:.3} first_acquire_ms={:.3} first_submit_ms={:.3}",
                                    start.saturating_duration_since(ready).as_secs_f64() * 1000.0,
                                    start.elapsed().as_secs_f64() * 1000.0,
                                    ui.as_secs_f64() * 1000.0,
                                    gpu.acquire.as_secs_f64() * 1000.0,
                                    gpu.submit.as_secs_f64() * 1000.0,
                                );
                            }
                        }
                        if let (Some(profile), Some(start), Some(ui), Some(timing)) = (
                            &mut self.frame_profile,
                            frame_start,
                            ui_elapsed,
                            frame.timing,
                        ) {
                            profile.record(start, ui, timing);
                        }
                        if frame.retry || frame.refining {
                            display.window.request_redraw();
                        }
                    }
                    Err(error) => {
                        self.fatal = Some(error);
                        events.exit();
                    }
                }
            }
            _ => {}
        }
    }
}

fn schedule_redraw(current: &mut Option<Instant>, at: Instant, events: &ActiveEventLoop) {
    let wake = current.map_or(at, |old| old.min(at));
    *current = Some(wake);
    events.set_control_flow(ControlFlow::WaitUntil(wake));
}
