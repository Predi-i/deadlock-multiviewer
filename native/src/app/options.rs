use crate::{SLOT_COUNT, ingest::Relay, perf::TileCadence};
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
    pub(super) rehearsal: crate::dlns::Options,
    pub(super) preview_distance: f32,
    pub(super) uncapped: bool,
    pub(super) fps_cap_override: Option<Option<u32>>,
    pub(super) cadence: TileCadence,
    pub(super) focus_slot: Option<usize>,
    pub(super) seconds: f32,
    pub(super) profile_full_replay: bool,
}

/// Portable binaries resolve assets next to themselves; only a local Cargo target
/// may fall back to the checkout. The optional CLI diagnostics follow the same rule.
pub(crate) fn default_assets() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let sibling = exe.parent().expect("Windows executable directory").join("assets");
    Ok(if !sibling.is_dir() && exe.starts_with(workspace.join("target")) {
        workspace.join("assets")
    } else {
        sibling
    })
}

impl Options {
    pub(super) fn parse() -> anyhow::Result<Self> {
        let mut assets = default_assets()?;
        let mut live = None;
        let mut relay = None;
        let mut follow_watch = false;
        let mut report = None;
        let mut screenshot = None;
        let mut capture_tick = None;
        let mut replay_file = None;
        let mut rehearsal = crate::dlns::Options::default();
        let mut preview_distance = 95.;
        let mut uncapped = false;
        let mut fps_cap_override = None;
        let mut cadence = TileCadence::Full;
        let mut focus_slot = None;
        let mut seconds = 18.;
        let mut profile_full_replay = false;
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
                "--uncapped" => uncapped = true,
                flag if flag.starts_with("--dlns-") => rehearsal.parse(flag, arguments.next())?,
                "--fps-cap" => {
                    let raw = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing FPS cap value"))?;
                    let parsed = crate::perf::parse_fps_cap(&raw)
                        .map_err(|msg| anyhow::anyhow!("Invalid --fps-cap: {msg}"))?;
                    fps_cap_override = Some(parsed);
                }
                "--cadence" => {
                    let raw = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing cadence preset"))?;
                    cadence = TileCadence::parse_cli(&raw).ok_or_else(|| {
                        anyhow::anyhow!("Cadence must be full, balanced, or low")
                    })?;
                }
                "--preview-distance" => {
                    preview_distance = arguments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing preview distance"))?
                        .parse()?;
                    anyhow::ensure!(
                        (40.0..=220.0).contains(&preview_distance),
                        "Preview distance must be 40–220"
                    );
                }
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
                "--profile-full-replay" => profile_full_replay = true,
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
        Ok(Self {
            assets,
            live,
            relay,
            follow_watch,
            report,
            screenshot,
            capture_tick,
            replay_file,
            rehearsal,
            preview_distance,
            uncapped,
            fps_cap_override,
            cadence,
            focus_slot,
            seconds,
            profile_full_replay,
        })
    }
}
