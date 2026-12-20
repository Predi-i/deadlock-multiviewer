#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod alerts;
mod animation;
mod app;
mod bridge;
mod camera_clip;
mod cameras;
mod content;
mod diagnostics;
mod director;
mod dlns;
mod ingest;
mod map_vpk;
mod match_state;
mod operator;
mod particles;
mod perf;
mod grid_atlas;
mod grid_material;
mod platform;
mod preview_clusters;
#[path = "../../shared/preview_clusters.rs"]
mod preview_clusters_format;
mod scene;
#[path = "../../shared/voxel_vis.rs"]
mod voxel_vis;
#[path = "../../shared/source2_resource.rs"]
mod source2_resource;
#[path = "../../shared/source2_pickups.rs"]
mod source2_pickups;
#[path = "../../shared/source2_projectiles.rs"]
mod source2_projectiles;
mod spatial;
mod vpk;
mod ziplines;

use bevy::app::AppExit;

const APP_NAME: &str = "Deadlock Multiviewer";
const SLOT_COUNT: usize = 12;
const TICKS_PER_SECOND: f64 = 64.0;

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(result) = ingest::run_lookup_worker() {
        return result;
    }
    if let Some(result) = diagnostics::run_live_command() {
        return match result {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error:#}");
                std::process::ExitCode::FAILURE
            }
        };
    }

    match app::run() {
        Ok(AppExit::Success) => std::process::ExitCode::SUCCESS,
        Ok(_) => std::process::ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            // The packaged launcher can recover from a moved library in this session without
            // changing Steam, the registry or permanent environment. All other errors stay distinct.
            if error.is::<map_vpk::MissingGameResources>()
                && std::env::var("DM_TOURNAMENT_LAUNCHER").as_deref() == Ok("1")
            {
                return std::process::ExitCode::from(43);
            }
            let no_focus = std::env::var("DM_NO_FOCUS").ok();
            if !std::env::args()
                .skip(1)
                .any(|arg| app::skip_startup_dialog(&arg, no_focus.as_deref()))
            {
                platform::startup_error(&error.to_string());
            }
            std::process::ExitCode::FAILURE
        }
    }
}
