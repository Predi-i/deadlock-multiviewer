#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod animation;
mod app;
mod camera_clip;
mod cameras;
mod content;
mod diagnostics;
mod director;
mod hotkeys;
mod ingest;
mod match_state;
mod operator;
mod preview_map;
mod scene;
mod spatial;
#[path = "../../shared/source2_resource.rs"]
mod source2_resource;
mod ziplines;

use bevy::app::AppExit;

const SLOT_COUNT: usize = 12;
const TICKS_PER_SECOND: f64 = 64.0;

fn main() -> std::process::ExitCode {
    match app::run() {
        Ok(AppExit::Success) => std::process::ExitCode::SUCCESS,
        Ok(_) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            if !std::env::args().any(|arg| arg == "--benchmark") {
                hotkeys::startup_error(&error.to_string());
            }
            std::process::ExitCode::FAILURE
        }
    }
}
