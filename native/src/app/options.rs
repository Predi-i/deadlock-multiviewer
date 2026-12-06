use crate::{SLOT_COUNT, director::ViewRate, ingest::Relay};
use std::path::PathBuf;

pub(super) struct Options {
    pub(super) assets: PathBuf,
    pub(super) live: Option<u64>,
    pub(super) relay: Option<Relay>,
    pub(super) follow_watch: bool,
    pub(super) report: Option<PathBuf>,
    pub(super) screenshot: Option<PathBuf>,
    pub(super) capture_tick: Option<i32>,
    pub(super) replay_file: Option<PathBuf>,
    pub(super) visual_audit: bool,
    pub(super) no_imported_particles: bool,
    pub(super) legacy_startup: bool,
    pub(super) preview_distance: f32,
    pub(super) preview_atlas: Option<bool>,
    pub(super) uncapped: bool,
    pub(super) focus_slot: Option<usize>,
    pub(super) view_rate: Option<ViewRate>,
    pub(super) seconds: f32,
    pub(super) grid_experiment: crate::cameras::GridExperiment,
    pub(super) render_profile: bool,
}

impl Options {
    pub(super) fn parse() -> anyhow::Result<Self> {
        let exe = std::env::current_exe()?;
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut assets = exe
            .parent()
            .expect("Windows executable directory")
            .join("assets");
        if !assets.is_dir() && exe.starts_with(workspace.join("target")) {
            assets = workspace.join("assets");
        }
        let mut live = None;
        let mut relay = None;
        let mut follow_watch = false;
        let mut report = None;
        let mut screenshot = None;
        let mut capture_tick = None;
        let mut replay_file = None;
        let mut visual_audit = false;
        let mut no_imported_particles = false;
        let mut legacy_startup = false;
        let mut preview_distance = 58.;
        let mut preview_atlas = None;
        let mut uncapped = false;
        let mut focus_slot = None;
        let mut view_rate = None;
        let mut seconds = 18.;
        let mut grid_experiment = crate::cameras::GridExperiment::default();
        let mut render_profile = false;
        let mut arguments = std::env::args().skip(1);
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--match" => {
                    let id = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing Match ID"))?;
                    live =
                        Some(id.parse::<u64>().ok().filter(|&id| id > 0).ok_or_else(|| {
                            anyhow::anyhow!("Match ID must be a positive number")
                        })?);
                }
                "--broadcast-url" => {
                    relay = Some(
                        arguments
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("Missing SourceTV broadcast URL"))?
                            .parse()?,
                    );
                }
                "--follow-watch" => follow_watch = true,
                "--assets" => {
                    assets = PathBuf::from(
                        arguments
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("Missing asset path"))?,
                    )
                }
                "--benchmark" => {
                    report =
                        Some(PathBuf::from(arguments.next().ok_or_else(|| {
                            anyhow::anyhow!("Missing benchmark output path")
                        })?))
                }
                "--screenshot" => screenshot = arguments.next().map(PathBuf::from),
                "--screenshot-tick" => {
                    capture_tick = Some(
                        arguments
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("Missing screenshot tick"))?
                            .parse()?,
                    );
                }
                "--replay-file" => {
                    replay_file = Some(PathBuf::from(
                        arguments
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("Missing replay path"))?,
                    ))
                }
                "--visual-audit" => visual_audit = true,
                "--no-imported-particles" => no_imported_particles = true,
                "--legacy-startup" => legacy_startup = true,
                "--preview-atlas" => preview_atlas = Some(true),
                "--original-grid" => preview_atlas = Some(false),
                "--uncapped" => uncapped = true,
                "--grid-far-cull" => grid_experiment.cull_distant_map = true,
                "--grid-indirect" => grid_experiment.indirect = true,
                "--grid-rigid-props" => grid_experiment.rigid_props = true,
                "--grid-batched-tracers" => grid_experiment.batched_tracers = true,
                "--grid-no-map" => grid_experiment.no_map = true,
                "--grid-no-objectives" => grid_experiment.no_objectives = true,
                "--grid-no-actors" => grid_experiment.no_actors = true,
                "--grid-no-effects" => grid_experiment.no_effects = true,
                "--render-profile" => render_profile = true,
                "--grid-views" => {
                    let views = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing view count"))?
                        .parse::<usize>()?;
                    anyhow::ensure!(
                        [1, 3, 6, 12].contains(&views),
                        "Grid view count must be 1, 3, 6 or 12"
                    );
                    grid_experiment.views = Some(views);
                }
                "--preview-distance" => {
                    preview_distance = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing preview distance"))?
                        .parse()?;
                    anyhow::ensure!(
                        (28.0..=68.0).contains(&preview_distance),
                        "Preview distance must be 28–68"
                    );
                }
                "--full-rate" => view_rate = Some(ViewRate::Full),
                "--balanced" => view_rate = Some(ViewRate::Balanced),
                "--economy" => view_rate = Some(ViewRate::Economy),
                "--focus" => {
                    let slot: usize = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing camera slot"))?
                        .parse()?;
                    anyhow::ensure!(
                        (1..=SLOT_COUNT).contains(&slot),
                        "Camera slot must be 1 through 12"
                    );
                    focus_slot = Some(slot - 1);
                }
                "--seconds" => {
                    seconds = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing duration"))?
                        .parse()?;
                    anyhow::ensure!(
                        (5.0..=180.0).contains(&seconds),
                        "Benchmark duration must be 5–180 seconds"
                    );
                }
                _ => anyhow::bail!("Unknown argument {argument}"),
            }
        }
        anyhow::ensure!(
            live.is_none() || relay.is_none(),
            "Use either --match or --broadcast-url"
        );
        anyhow::ensure!(
            !follow_watch || (live.is_none() && relay.is_none() && replay_file.is_none()),
            "Use --follow-watch on its own instead of --match, --broadcast-url or --replay-file"
        );
        anyhow::ensure!(
            !render_profile || report.is_some(),
            "Render profiling requires --benchmark"
        );
        anyhow::ensure!(
            grid_experiment.views.is_none() || (report.is_some() && focus_slot.is_none()),
            "Fixed grid view count requires a Grid benchmark"
        );
        Ok(Self {
            assets,
            live,
            relay,
            follow_watch,
            report,
            screenshot,
            capture_tick,
            replay_file,
            visual_audit,
            no_imported_particles,
            legacy_startup,
            preview_distance,
            preview_atlas,
            uncapped,
            focus_slot,
            view_rate,
            seconds,
            grid_experiment,
            render_profile,
        })
    }
}
