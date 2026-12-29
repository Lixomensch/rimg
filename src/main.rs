mod annotation;
mod app;
mod commands;
mod document;
mod files;
mod graphics;
mod profile;
mod settings;
mod ui;

use std::{path::PathBuf, process::ExitCode};

use app::App;
use winit::event_loop::{ControlFlow, EventLoop};

fn main() -> ExitCode {
    let launched = std::time::Instant::now();
    let mut args = std::env::args_os().skip(1);
    let file = args.next();
    if file
        .as_ref()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "Usage: rimg [FILE]\n\nView an image on Wayland and edit supported still images.\nUse --mime-types to list the input types in this build."
        );
        return ExitCode::SUCCESS;
    }
    if file.as_ref().is_some_and(|arg| arg == "--mime-types") {
        println!("{};", files::MIME_TYPES.join(";"));
        return ExitCode::SUCCESS;
    }
    if file.as_ref().is_some_and(|arg| arg == "--version") {
        println!("rimg {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.next().is_some() {
        eprintln!("Usage: rimg [FILE]");
        return ExitCode::from(2);
    }
    let result = (|| {
        let events =
            profile::Stage::measure("event_loop_init", || EventLoop::with_user_event().build())
                .map_err(|error| error.to_string())?;
        events.set_control_flow(ControlFlow::Wait);
        let mut app = App::new(events.create_proxy(), file.map(PathBuf::from), launched)?;
        events
            .run_app(&mut app)
            .map_err(|error| error.to_string())?;
        app.finish()
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rimg: {error}");
            ExitCode::FAILURE
        }
    }
}
