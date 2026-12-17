//! Normal, opt-in Open Mix workflow. Reading/decoding a file never replaces a
//! live or local session unless the operator chooses Play and parsing succeeds.
use super::{FEED, INPUT_EDGE, TEXT, layout::text};
use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    camera_clip::CameraClip,
    director::Director,
    dlns::{
        Desk,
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

// Do not pass a large Desk by value through the channel or across Bevy's update stack.
type Prepared = (Vec<Frame>, Box<Desk>);

enum Reply {
    Inspect(Setup),
    Play(Result<Prepared>),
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
    add_button(row, OpenMix, "Open Mix…", font, false);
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
                    (Action::Play, "Play Mix"),
                    (Action::Earlier(300), "-5 min"),
                    (Action::Earlier(30), "-30 s"),
                    (Action::Later(30), "+30 s"),
                    (Action::Later(300), "+5 min"),
                    (Action::Length, "Length"),
                    (Action::Pov, "Change POV"),
                    (Action::Cancel, "Cancel"),
                ] {
                    add_button(row, action, label, font, matches!(action, Action::Play));
                }
            });
    });
}

fn add_button(
    row: &mut ChildSpawnerCommands,
    action: impl Component,
    label: &str,
    font: &TextFont,
    primary: bool,
) {
    let mut accessibility = accesskit::Node::new(accesskit::Role::Button);
    accessibility.set_label(label);
    row.spawn((
        action,
        Button,
        AccessibilityNode(accessibility),
        Node {
            height: px(32),
            padding: UiRect::horizontal(px(if primary { 14 } else { 7 })),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            ..default()
        },
        BorderColor::all(INPUT_EDGE),
        BackgroundColor(if primary { TEXT } else { FEED }),
    ))
    .with_children(|node| {
        let ink = if primary { FEED } else { TEXT };
        let size = if primary { 16. } else { 13. };
        node.spawn((FocusPolicy::Pass, text(label, font, size, ink)));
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

fn prepare_play(
    file: &Path,
    span: Span,
    last: i32,
    pov: Option<usize>,
    guard: DemoReadControl,
    clip: CameraClip,
) -> Result<Reply> {
    guard.check()?;
    // Building the 4 Hz snapshots traces the whole chosen interval through Midtown.
    // Keep this on the file worker, not inside the window's Update schedule. The
    // worker holds no ECS resources, and publication still goes through can_rehearse.
    let ready = Desk::open_local(file, span, last, pov, guard.clone(), &clip)
        .map(|(frames, desk)| (frames, Box::new(desk)));
    guard.check()?;
    Ok(Reply::Play(ready))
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
            Ok(Reply::Play(ready)) => match ready {
                Ok((frames, desk)) => {
                    bevy::log::info!(
                        "Opened local Mix replay: ticks {}..{}, {} frames",
                        frames[0].tick,
                        frames.last().unwrap().tick,
                        frames.len()
                    );
                    director.timeline = Timeline::new(frames);
                    director.status.clear();
                    warmup.restart_for_local_rehearsal();
                    commands.insert_resource(*desk);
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
            let last = setup.range.last;
            let clip = (*clip).clone();
            match start_worker(false, move |guard| {
                prepare_play(&file, span, last, pov, guard, clip)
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

// File and player labels are untrusted. They must never insert another line
// into the prompt, reorder a slot number, or push Play off the right edge.
fn display_name(name: &str, limit: usize) -> String {
    name.chars()
        .filter(|&c| !c.is_control() && !matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}'
        ))
        .take(limit)
        .collect()
}

fn selection_summary(setup: &Setup, note: Option<&str>) -> String {
    let pov = setup
        .pov
        .and_then(|p| setup.choices.iter().find(|(slot, _)| *slot == p))
        .map_or_else(
            || "manual POV".to_owned(),
            |(slot, name)| format!("#{slot} {}", display_name(name, 18)),
        );
    let time = |tick| {
        let seconds = (tick - setup.first) / TICKS_PER_SEC;
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    };
    let filename = display_name(
        &setup.file.file_name().unwrap_or_default().to_string_lossy(),
        28,
    );
    format!(
        "{} | {} - {} | SIM {}\n{} | Total {} | Ticks {}-{}{} | Double-click a camera to switch locally.",
        note.unwrap_or("Press Play Mix to start"),
        time(setup.span.start),
        time(setup.span.end),
        pov,
        filename,
        time(setup.range.last),
        setup.span.start,
        setup.span.end,
        if setup.preset_used { " | Preset" } else { "" },
    )
}

pub(super) fn refresh(
    picker: Res<Picker>,
    mut panel: Query<&mut Node, With<MixPanel>>,
    mut summary: Query<&mut Text, With<MixSummary>>,
    mut actions: Query<(&Action, &mut Visibility)>,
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
    // Preserve button geometry: a click on Play must not become Cancel as
    // loading starts. Hidden controls are not bogus active-looking choices.
    let ready = picker.worker.is_none() && picker.setup.is_some();
    for (action, mut visibility) in &mut actions {
        visibility.set_if_neq(if ready || matches!(action, Action::Cancel) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    let status = if let Some(worker) = &picker.worker {
        if worker.inspecting {
            "Reading recording and players…".into()
        } else {
            "Loading the selected section…".into()
        }
    } else if let Some(setup) = &picker.setup {
        selection_summary(setup, picker.note)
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
    use crate::{dlns::Options, ingest::ReplayPlayer};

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
    fn cancelled_play_never_touches_the_file_or_publishes_a_desk() {
        let guard = DemoReadControl::new(Duration::from_secs(10));
        guard.cancel();
        let reply = prepare_play(
            Path::new("missing.dem"),
            Span { start: 1, end: 65 },
            65,
            None,
            guard,
            CameraClip::default(),
        );
        assert!(reply.err().unwrap().to_string().contains("cancelled"));
    }

    #[test]
    fn cancelling_and_replacing_a_picker_disconnects_the_old_worker() {
        let (ready, gate) = mpsc::sync_channel(0);
        let (sent, received) = mpsc::channel();
        let old = start_worker(false, move |guard| {
            gate.recv().unwrap();
            sent.send(guard.check().is_err()).unwrap();
            Ok(Reply::Play(Err(anyhow::anyhow!("obsolete"))))
        })
        .unwrap();
        old.control.cancel();
        drop(old);
        let replacement = start_worker(false, |_| {
            Ok(Reply::Play(Err(anyhow::anyhow!("current"))))
        })
        .unwrap();
        ready.send(()).unwrap();
        let timeout = Duration::from_secs(5);
        assert!(received.recv_timeout(timeout).unwrap());
        let reply = replacement.result.lock().unwrap().recv_timeout(timeout).unwrap();
        assert!(matches!(reply, Ok(Reply::Play(Err(error))) if error.to_string() == "current"));
    }

    #[test]
    #[ignore = "caller-supplied DEM and matching collision.bin; no GPU or game"]
    fn repeated_real_play_prepares_geometry_on_the_worker() -> Result<()> {
        use std::{io::BufReader, time::Instant};
        let path = PathBuf::from(std::env::var_os("DM_MIX_KNOWN_REPLAY").context("Missing DEM")?);
        let collision = std::env::var_os("DM_MIX_COLLISION").context("Missing collision.bin")?;
        let mut reader = BufReader::with_capacity(4 * 1024 * 1024, File::open(collision)?);
        let clip = CameraClip::from_triangles(
            crate::map_vpk::physics::read_collision_cache(&mut reader)?,
        );
        let info = inspect(
            &path,
            Path::new("no-global-profiles-in-this-test"),
            &DemoReadControl::new(Duration::from_secs(40)),
        )?;
        let caller = std::thread::current().id();
        for lap in 1..=2 {
            let copy = clip.clone();
            let setup = info.clone();
            let started = Instant::now();
            let worker = start_worker(false, move |guard| {
                assert_ne!(std::thread::current().id(), caller);
                prepare_play(&setup.file, setup.span, setup.range.last, setup.pov, guard, copy)
            })?;
            let reply = worker.result.lock().unwrap().recv_timeout(Duration::from_secs(110))??;
            let received = Instant::now();
            let Reply::Play(ready) = reply else { panic!("unexpected inspection") };
            let (frames, desk) = ready?;
            assert_eq!(frames.len(), info.span.len() as usize);
            assert_eq!(desk.program().map(|slot| slot + 1), info.pov);
            let timeline = Timeline::new(frames);
            let handoff = received.elapsed();
            assert_eq!(timeline.rehearsal_frames()[0].tick, info.span.start);
            let dropping = Instant::now();
            drop(timeline);
            let scene_drop = dropping.elapsed();
            let desk_start = Instant::now();
            drop(desk);
            println!(
                "open {lap}: worker {:?}; timeline handoff {:?}; scene_drop {:?}; desk_drop {:?}",
                received.duration_since(started), handoff, scene_drop, desk_start.elapsed()
            );
        }
        Ok(())
    }

    #[test]
    fn replay_prompt_names_the_next_step_and_cannot_be_spoofed_by_a_newline() {
        let range = ReplayRange::new(1, 200_001).unwrap();
        let mut setup = Setup {
            file: PathBuf::from("Demo\u{202e}\nArchive.dem"),
            first: 1,
            span: range.window(769, 5120),
            range,
            pov: Some(12),
            choices: vec![(12, "\u{2028}Player\r\nOne".into())],
            preset_used: false,
        };
        let summary = selection_summary(&setup, None);
        assert!(
            summary.starts_with("Press Play Mix to start | 00:12 - 01:31 | SIM #12 PlayerOne\n")
        );
        assert!(summary.contains("DemoArchive.dem | Total 52:05 | Ticks 769-5888"));
        assert_eq!(summary.lines().count(), 2);
        setup.preset_used = true;
        setup.pov = None;
        let error = selection_summary(&setup, Some("Try another section."));
        assert!(error.starts_with("Try another section."));
        assert!(!error.contains("Press Play Mix"));
        assert!(error.contains("manual POV"));
        assert!(error.contains("Preset"));
    }

    #[test]
    fn primary_play_only_appears_for_a_selectable_section() {
        let mut app = App::new();
        app.init_resource::<Picker>()
            .add_systems(Startup, |mut commands: Commands| {
                commands.spawn(Node::default()).with_children(|root| {
                    panel(root, &TextFont::default());
                });
            })
            .add_systems(Update, refresh);
        app.world_mut().resource_mut::<Picker>().note = Some("Read error");
        app.update();
        let check = |world: &mut World, ready: bool| {
            let mut buttons = 0;
            for (action, visibility, color) in world
                .query::<(&Action, &Visibility, &BackgroundColor)>()
                .iter(world)
            {
                buttons += 1;
                assert_eq!(
                    *visibility != Visibility::Hidden,
                    ready || matches!(action, Action::Cancel)
                );
                assert_eq!(color.0 == TEXT, matches!(action, Action::Play));
            }
            assert_eq!(buttons, 8);
        };
        check(app.world_mut(), false);
        let range = ReplayRange::new(1, 9000).unwrap();
        app.world_mut().insert_resource(Picker {
            setup: Some(Setup {
                file: PathBuf::from("recording.dem"),
                first: 1,
                range,
                span: range.default_span(),
                pov: None,
                choices: Vec::new(),
                preset_used: false,
            }),
            ..default()
        });
        app.update();
        check(app.world_mut(), true);
        let (_tx, rx) = mpsc::sync_channel(1);
        app.world_mut().resource_mut::<Picker>().worker = Some(Worker {
            result: Mutex::new(rx),
            control: DemoReadControl::new(Duration::from_secs(30)),
            inspecting: false,
        });
        app.update();
        check(app.world_mut(), false);
    }

    #[test]
    #[ignore = "unprofiled 144525386.dem and matching collision.bin; no GPU or game"]
    fn real_picker_five_minutes_then_play_has_movement_in_all_slots() -> Result<()> {
        use std::{io::BufReader, time::Instant};

        fn await_reply(app: &mut App, seconds: u64) -> Duration {
            let start = Instant::now();
            let mut timings = Vec::new();
            while app.world().resource::<Picker>().worker.is_some() {
                assert!(
                    start.elapsed() < Duration::from_secs(seconds),
                    "loader stalled"
                );
                let update_started = Instant::now();
                app.update();
                timings.push(update_started.elapsed().as_micros());
                if app.world().resource::<Picker>().worker.is_some() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            let elapsed = start.elapsed();
            timings.sort_unstable();
            let n = timings.len();
            assert!(n > 0);
            println!(
                "picker {n} update calls (us) p50={} p95={} p99={} max={}",
                timings[n / 2],
                timings[n * 95 / 100],
                timings[n * 99 / 100],
                timings[n - 1]
            );
            assert_eq!(app.world().resource::<Picker>().note, None);
            elapsed
        }
        fn check_setup(world: &mut World, span: Span, time: &str) {
            let setup = world.resource::<Picker>().setup.as_ref().unwrap();
            assert!(!setup.preset_used);
            assert_eq!(setup.choices.len(), SLOT_COUNT);
            assert_eq!(setup.pov, Some(1));
            assert_eq!(setup.span, span);
            let summary = world
                .query_filtered::<&Text, With<MixSummary>>()
                .single(world)
                .unwrap();
            assert!(summary.0.contains(time));
            assert!(summary.0.contains("SIM #1 "));
            assert!(
                summary
                    .0
                    .contains(&format!("Ticks {}-{}", span.start, span.end))
            );
        }
        fn press(app: &mut App, matches: fn(&Action) -> bool) {
            let world = app.world_mut();
            let mut buttons = world.query::<(Entity, &Action, &Visibility, &mut Interaction)>();
            let mut matching = buttons
                .iter_mut(world)
                .filter(|(_, action, _, _)| matches(action));
            let (button, _, visibility, mut action) = matching.next().unwrap();
            assert_ne!(*visibility, Visibility::Hidden);
            *action = Interaction::Pressed;
            assert!(matching.next().is_none());
            app.update();
            *app.world_mut().get_mut::<Interaction>(button).unwrap() = Interaction::None;
        }

        let file =
            PathBuf::from(std::env::var_os("DM_MIX_SECOND_REPLAY").context("Missing DEM")?);
        ensure!(
            !file.with_extension("dlns.json").exists(),
            "unexpected preset"
        );
        let collision = std::env::var_os("DM_MIX_COLLISION").context("Missing collision.bin")?;
        let mut reader = BufReader::with_capacity(4 * 1024 * 1024, File::open(collision)?);
        let clip =
            CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut reader)?);

        // Build the real warmup state without running the renderer or touching a window.
        let warmup = {
            let mut init = App::new();
            init.insert_sub_app(bevy::render::RenderApp, bevy::app::SubApp::new());
            crate::scene::warmup::register(&mut init, Instant::now(), false);
            init.world_mut().remove_resource::<SceneWarmup>().unwrap()
        };
        let mut app = App::new();
        app.insert_non_send_resource(WindowThread)
            .insert_resource(Director::new(PathBuf::new(), Vec::new(), None))
            .insert_resource(DeadlockBridge::disconnected_for_test())
            .insert_resource(clip)
            .insert_resource(warmup)
            .init_resource::<Picker>()
            .add_systems(Startup, |mut commands: Commands| {
                commands.spawn(Node::default()).with_children(|root| {
                    panel(root, &TextFont::default());
                });
            })
            .add_systems(Update, (update, refresh).chain());
        assert!(can_rehearse(
            app.world().resource::<Director>(),
            app.world().resource::<DeadlockBridge>(),
        ));
        // Supply only a local path instead of starting the native Open dialog.
        let worker = start_worker(true, move |guard| {
            inspect(&file, Path::new("no-global-profiles-in-this-test"), &guard).map(Reply::Inspect)
        })?;
        app.world_mut().resource_mut::<Picker>().worker = Some(worker);
        let inspected = await_reply(&mut app, 45);
        check_setup(
            app.world_mut(),
            Span {
                start: 769,
                end: 5888,
            },
            "00:12",
        );
        press(&mut app, |action| matches!(action, Action::Later(300)));
        let span = Span {
            start: 19969,
            end: 25088,
        };
        check_setup(app.world_mut(), span, "05:12");
        assert!(app.world().resource::<Picker>().worker.is_none());
        press(&mut app, |action| matches!(action, Action::Play));
        assert!(app.world().resource::<Picker>().worker.is_some());
        assert!(!app.world().contains_resource::<Desk>());
        // The extra time only bounds the harness. start_worker still enforces 100s.
        let loaded = await_reply(&mut app, 110);
        assert!(app.world().resource::<Picker>().setup.is_none());
        assert!(
            app.world()
                .resource::<SceneWarmup>()
                .hold_initial_rehearsal()
        );
        let desk = app.world().resource::<Desk>();
        assert!(desk.enabled());
        assert_eq!(desk.mode(), crate::dlns::Mode::Mix);
        assert_eq!(desk.program(), Some(0));

        // Measure the latched live-player positions, not the mere existence of frames.
        let mut director = app.world_mut().resource_mut::<Director>();
        let timeline = &mut director.timeline;
        assert_eq!(timeline.source, crate::match_state::Source::Demo);
        assert_eq!(timeline.rehearsal_frames().len(), span.len() as usize);
        let mut previous: [Option<Vec3>; SLOT_COUNT] = [None; SLOT_COUNT];
        let mut moved = [0usize; SLOT_COUNT];
        for tick in span.start..=span.end {
            timeline.advance(1.0 / f64::from(TICKS_PER_SEC), tick != span.start);
            assert_eq!(timeline.last_tick, Some(tick));
            for (slot, player) in timeline.shown.iter().enumerate() {
                let current = player
                    .as_ref()
                    .filter(|player| player.alive() && !player.hidden)
                    .map(|player| crate::spatial::world(player.position));
                if let (Some(a), Some(b)) = (previous[slot], current) {
                    // Ignore noise, respawns and large jumps.
                    moved[slot] += usize::from((0.03..2.0).contains(&a.distance(b)));
                }
                previous[slot] = current;
            }
        }
        println!(
            "picker inspect {inspected:?}, play {loaded:?}, SIM #1, {span:?}, moved {moved:?}"
        );
        assert!(moved.iter().all(|&count| count >= 16), "motion: {moved:?}");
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
