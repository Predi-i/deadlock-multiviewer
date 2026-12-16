//! Normal, opt-in Open Mix workflow. Reading/decoding a file never replaces a
//! live or local session unless the operator chooses Play and parsing succeeds.
use super::{FEED, INPUT_EDGE, TEXT, layout::text};
use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    camera_clip::CameraClip,
    director::Director,
    dlns::{
        Desk, Options,
        selection::{MAX_WINDOW, ReplayRange, Span, TICKS_PER_SEC},
    },
    ingest::{DemoReadControl, ReplayInfo, inspect_local_replay},
    match_state::{Frame, Timeline},
    scene::warmup::SceneWarmup,
};
use anyhow::{Context, Result, ensure};
use bevy::{a11y::AccessibilityNode, prelude::*, ui::FocusPolicy};
use serde::Deserialize;
use std::{
    fs::File,
    io::Read,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
    time::Duration,
};

const MAX_PROFILE_BYTES: u64 = 4096;

#[derive(Resource, Default)]
pub(super) struct Picker {
    worker: Option<Worker>,
    setup: Option<Setup>,
    note: Option<&'static str>,
}

pub(super) struct WindowThread;

#[derive(Component)]
pub(super) struct OpenMix;
#[derive(Component)]
pub(super) struct MixPanel;
#[derive(Component)]
pub(super) struct MixSummary;

#[derive(Clone, Copy, Component)]
pub(super) enum Action {
    Earlier(i32),
    Later(i32),
    Length,
    Pov,
    Play,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    start: i32,
    end: i32,
    pov: Option<usize>,
}

type Recording = (Vec<Frame>, crate::dlns::Config);

enum Reply {
    Inspect(Setup),
    Play(Recording),
}

struct Worker {
    result: Mutex<mpsc::Receiver<Result<Reply>>>,
    control: DemoReadControl,
    inspecting: bool,
}

#[derive(Clone)]
struct Setup {
    file: PathBuf,
    first: i32,
    range: ReplayRange,
    span: Span,
    pov: Option<usize>,
    choices: Vec<(usize, String)>,
    preset_used: bool,
}

pub(super) fn button(row: &mut ChildSpawnerCommands, font: &TextFont) {
    add_button(row, OpenMix, "Open Mix…", font);
}

pub(super) fn panel(root: &mut ChildSpawnerCommands, font: &TextFont) {
    root.spawn((
        MixPanel,
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Column,
            row_gap: px(6),
            padding: UiRect::all(px(8)),
            border: UiRect::all(px(1)),
            ..default()
        },
        BorderColor::all(INPUT_EDGE),
        BackgroundColor(FEED),
    ))
    .with_children(|panel| {
        panel.spawn((MixSummary, text("", font, 14., TEXT)));
        panel
            .spawn(Node {
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(5),
                row_gap: px(4),
                ..default()
            })
            .with_children(|row| {
                for (action, label) in [
                    (Action::Earlier(300), "-5 min"),
                    (Action::Earlier(30), "-30 s"),
                    (Action::Later(30), "+30 s"),
                    (Action::Later(300), "+5 min"),
                    (Action::Length, "Length"),
                    (Action::Pov, "Change POV"),
                    (Action::Play, "Play Mix"),
                    (Action::Cancel, "Cancel"),
                ] {
                    add_button(row, action, label, font);
                }
            });
    });
}

fn add_button(
    row: &mut ChildSpawnerCommands,
    action: impl Component,
    label: &str,
    font: &TextFont,
) {
    let mut accessibility = accesskit::Node::new(accesskit::Role::Button);
    accessibility.set_label(label);
    row.spawn((
        action,
        Button,
        AccessibilityNode(accessibility),
        Node {
            height: px(32),
            padding: UiRect::horizontal(px(7)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(INPUT_EDGE),
        BackgroundColor(FEED),
    ))
    .with_children(|node| {
        node.spawn((FocusPolicy::Pass, text(label, font, 13., TEXT)));
    });
}

fn can_rehearse(director: &Director, bridge: &DeadlockBridge) -> bool {
    !director.focus
        && !director.receiving()
        && director.active_match.is_none()
        && director.active_relay.is_none()
        && !bridge.connected
        && bridge.client_count == 0
}

fn start_worker(
    inspecting: bool,
    job: impl FnOnce(DemoReadControl) -> Result<Reply> + Send + 'static,
) -> Result<Worker> {
    let (send, receive) = mpsc::sync_channel(1);
    let control = DemoReadControl::new(Duration::from_secs(if inspecting { 40 } else { 100 }));
    let guard = control.clone();
    std::thread::Builder::new()
        .name("mix-replay-file".into())
        .spawn(move || {
            // A damaged packet in an underlying parser must not close the live
            // application or replace the replay already shown.
            let reply = panic::catch_unwind(AssertUnwindSafe(|| job(guard))).unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "The recording contains an unreadable packet."
                ))
            });
            let _ = send.send(reply);
        })?;
    Ok(Worker {
        result: Mutex::new(receive),
        control,
        inspecting,
    })
}

pub(super) fn update(
    _thread: NonSend<WindowThread>,
    mut commands: Commands,
    button: Query<&Interaction, (With<OpenMix>, Changed<Interaction>)>,
    actions: Query<(&Action, &Interaction), Changed<Interaction>>,
    mut picker: ResMut<Picker>,
    mut director: ResMut<Director>,
    bridge: Res<DeadlockBridge>,
    clip: Res<CameraClip>,
    mut warmup: ResMut<SceneWarmup>,
) {
    let action = actions.iter().find_map(|(&action, interaction)| {
        (*interaction == Interaction::Pressed).then_some(action)
    });
    if matches!(action, Some(Action::Cancel)) || !can_rehearse(&director, &bridge) {
        if let Some(worker) = picker.worker.take() {
            worker.control.cancel();
        }
        if picker.setup.is_some() || picker.note.is_some() {
            picker.setup = None;
            picker.note = None;
        }
        return;
    }
    if picker.worker.is_some() {
        let worker = picker.worker.as_mut().unwrap();
        let reply = match worker.result.get_mut().unwrap().try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Replay loader stopped.")),
        };
        let inspecting = worker.inspecting;
        picker.worker = None;
        match reply {
            Ok(Reply::Inspect(setup)) => picker.setup = Some(setup),
            Ok(Reply::Play((frames, config))) => match Desk::new(config, &frames, &clip) {
                Ok(desk) => {
                    bevy::log::info!(
                        "Opened local Mix replay: ticks {}..{}, {} frames",
                        frames[0].tick,
                        frames.last().unwrap().tick,
                        frames.len()
                    );
                    director.timeline = Timeline::new(frames);
                    director.status.clear();
                    warmup.restart_for_local_rehearsal();
                    commands.insert_resource(desk);
                    picker.setup = None;
                }
                Err(error) => {
                    bevy::log::warn!("Could not prepare replay cameras: {error:#}");
                    picker.note =
                        Some("Replay cameras are not ready. The current view has not changed.");
                }
            },
            Err(error) => {
                bevy::log::warn!("Replay preparation: {error:#}");
                picker.note = Some(if inspecting {
                    "Could not read this recording. Check that it is a complete Deadlock replay."
                } else {
                    "Could not load this section. Try another part of the recording."
                });
            }
        }
        return;
    }
    if button.iter().any(|value| *value == Interaction::Pressed) {
        match crate::platform::pick_rehearsal_demo() {
            Ok(Some(file)) => {
                let profiles = director.assets.join("rehearsals");
                match start_worker(true, move |guard| {
                    inspect(&file, &profiles, &guard).map(Reply::Inspect)
                }) {
                    Ok(worker) => {
                        picker.setup = None;
                        picker.note = None;
                        picker.worker = Some(worker);
                    }
                    Err(_) => picker.note = Some("Could not start the replay loader."),
                }
            }
            Ok(None) => {}
            Err(error) => {
                bevy::log::warn!("Replay file picker: {error:#}");
                picker.note = Some("Could not open the replay file picker.");
            }
        }
        return;
    }
    let Some(action) = action else { return };
    let Some(setup) = &mut picker.setup else {
        return;
    };
    match action {
        Action::Earlier(s) => setup.span = setup.range.shift(setup.span, -s),
        Action::Later(s) => setup.span = setup.range.shift(setup.span, s),
        Action::Length => {
            let durations = [30, 60, 80, MAX_WINDOW / TICKS_PER_SEC];
            let available = setup.range.last - setup.range.first + 1;
            let next = durations
                .into_iter()
                .find(|&n| (n * TICKS_PER_SEC).min(available) > setup.span.len())
                .unwrap_or(30);
            setup.span = setup.range.resize(setup.span, next);
        }
        Action::Pov => {
            let next = setup
                .pov
                .and_then(|slot| setup.choices.iter().position(|(id, _)| *id == slot));
            setup.pov = setup
                .choices
                .get(next.map_or(0, |i| i + 1))
                .map(|(slot, _)| *slot);
        }
        Action::Play => {
            let (file, span, pov) = (setup.file.clone(), setup.span, setup.pov);
            match start_worker(false, move |guard| {
                Options::load_local(&file, span, pov, guard).map(Reply::Play)
            }) {
                Ok(worker) => picker.worker = Some(worker),
                Err(_) => picker.note = Some("Could not start the replay loader."),
            }
            return;
        }
        Action::Cancel => return,
    }
    setup.preset_used = false;
    picker.note = None;
}

pub(super) fn refresh(
    picker: Res<Picker>,
    mut panel: Query<&mut Node, With<MixPanel>>,
    mut summary: Query<&mut Text, With<MixSummary>>,
) {
    if !picker.is_changed() {
        return;
    }
    let show = picker.worker.is_some() || picker.setup.is_some() || picker.note.is_some();
    for mut node in &mut panel {
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    let status = if let Some(worker) = &picker.worker {
        if worker.inspecting {
            "Reading recording and players…".into()
        } else {
            "Loading the selected section…".into()
        }
    } else if let Some(setup) = &picker.setup {
        let pov = setup
            .pov
            .and_then(|p| setup.choices.iter().find(|(slot, _)| *slot == p))
            .map_or_else(
                || "manual".to_owned(),
                |(slot, name)| format!("#{slot} {name}"),
            );
        let time = |tick| {
            let seconds = (tick - setup.first) / TICKS_PER_SEC;
            format!("{:02}:{:02}", seconds / 60, seconds % 60)
        };
        let filename: String = setup
            .file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        format!(
            "{} | recording {} – {} | Play {} – {} (ticks {}–{}) | POV {}{}\n{}",
            filename,
            time(setup.first),
            time(setup.range.last),
            time(setup.span.start),
            time(setup.span.end),
            setup.span.start,
            setup.span.end,
            pov,
            if setup.preset_used { " | preset" } else { "" },
            picker.note.unwrap_or(
                "Move the start, choose length/POV, then Play Mix. Cues need usable combat data."
            )
        )
    } else {
        picker.note.unwrap_or("").into()
    };
    for mut label in &mut summary {
        if label.0 != status {
            label.0.clone_from(&status);
        }
    }
}

fn local_path(chosen: &Path) -> Result<PathBuf> {
    ensure!(
        chosen
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dem")),
        "Choose a .dem recording."
    );
    let path = chosen.canonicalize().context("Replay file is missing.")?;
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(
            matches!(
                path.components().next(),
                Some(Component::Prefix(prefix))
                    if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            ),
            "Choose a recording from a local drive."
        );
    }
    ensure!(path.is_file(), "Choose a recording file.");
    Ok(path)
}

fn inspect(chosen: &Path, profiles: &Path, guard: &DemoReadControl) -> Result<Setup> {
    let file = local_path(chosen)?;
    let info = inspect_local_replay(&file, guard)?;
    describe(file, profiles, info)
}

fn describe(file: PathBuf, profiles: &Path, info: ReplayInfo) -> Result<Setup> {
    let range = ReplayRange::new(info.first_tick, info.last_tick)
        .context("The recording has no playable aligned section.")?;
    let choices: Vec<_> = info
        .players
        .into_iter()
        .map(|p| {
            let label = if p.name.is_empty() {
                format!("Hero {}", p.hero)
            } else {
                p.name
            };
            (p.slot, label)
        })
        .collect();
    let preset = read_preset(&file, profiles, range);
    let (span, requested) =
        preset.unwrap_or_else(|| (range.default_span(), choices.first().map(|(slot, _)| *slot)));
    let pov = requested.filter(|&slot| choices.iter().any(|(id, _)| *id == slot));
    Ok(Setup {
        file,
        first: info.first_tick,
        range,
        span,
        pov,
        choices,
        preset_used: preset.is_some(),
    })
}

fn read_preset(file: &Path, profiles: &Path, range: ReplayRange) -> Option<(Span, Option<usize>)> {
    let beside = file.with_extension("dlns.json");
    let known = file
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .map(|s| profiles.join(format!("{s}.json")));
    std::iter::once(beside).chain(known).find_map(|path| {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_PROFILE_BYTES {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(MAX_PROFILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_PROFILE_BYTES {
            return None;
        }
        let item: Profile = serde_json::from_slice(&bytes).ok()?;
        let span = Span::new(item.start, item.end)?;
        if !range.contains(span) {
            return None;
        }
        let pov = item.pov.filter(|&slot| (1..=SLOT_COUNT).contains(&slot));
        Some((span, pov))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::ReplayPlayer;

    #[test]
    fn anonymous_local_clip_has_default_window_and_a_recorded_pov() {
        let file = PathBuf::from("Бой с друзьями.dem");
        let setup = describe(
            file,
            Path::new("absent-presets"),
            ReplayInfo {
                first_tick: 201_001,
                last_tick: 225_000,
                players: vec![ReplayPlayer {
                    slot: 7,
                    hero: 13,
                    name: "Player".into(),
                }],
            },
        )
        .unwrap();
        assert_eq!(setup.pov, Some(7));
        assert!(setup.span.start > 200_000);
        assert!(setup.span.len() <= MAX_WINDOW);
        assert!(!setup.preset_used);
    }

    #[test]
    #[ignore = "two caller-supplied local real .dem fixtures; no GPU window"]
    fn real_preset_and_no_profile_replay_reach_production_frames() -> Result<()> {
        let profiles = Path::new("no-global-profiles-in-this-test");
        for (env, preset) in [
            ("DM_MIX_KNOWN_REPLAY", true),
            ("DM_MIX_UNPROFILED_REPLAY", false),
        ] {
            let path: PathBuf = std::env::var_os(env)
                .context("Replay fixture was not supplied.")?
                .into();
            let guard = DemoReadControl::new(Duration::from_secs(40));
            let setup = inspect(&path, profiles, &guard)?;
            assert_eq!(setup.preset_used, preset);
            assert!(!setup.choices.is_empty());
            if preset {
                assert_eq!(
                    setup.span,
                    Span {
                        start: 19361,
                        end: 24481
                    }
                );
                assert_eq!(setup.pov, Some(10));
            }
            let guard = DemoReadControl::new(Duration::from_secs(100));
            let (frames, _) = Options::load_local(&setup.file, setup.span, setup.pov, guard)?;
            assert_eq!(frames.len(), setup.span.len() as usize);
            assert_eq!(frames.first().map(|f| f.tick), Some(setup.span.start));
            assert_eq!(frames.last().map(|f| f.tick), Some(setup.span.end));
            println!(
                "{env}: {:?}, {} active slots, {} decoded ticks",
                setup.span,
                setup.choices.len(),
                frames.len()
            );
        }
        Ok(())
    }

    #[test]
    fn live_session_never_becomes_a_rehearsal() {
        let mut director = Director::new(PathBuf::new(), Vec::new(), None);
        let mut bridge = DeadlockBridge::disconnected_for_test();
        assert!(can_rehearse(&director, &bridge));
        director.active_match = Some(42);
        assert!(!can_rehearse(&director, &bridge));
        director.active_match = None;
        bridge.client_count = 1;
        assert!(!can_rehearse(&director, &bridge));
        bridge.client_count = 0;
        director.focus = true;
        assert!(!can_rehearse(&director, &bridge));
    }
}
