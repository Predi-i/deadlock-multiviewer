//! Normal, opt-in local replay workflow. Reading/decoding a file never replaces a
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
use bevy::{
    a11y::{AccessibilityNode, ActionRequest},
    camera::RenderTarget,
    ecs::{message::MessageCursor, system::SystemParam},
    prelude::*,
    ui::{ComputedNode, ComputedUiTargetCamera, FocusPolicy},
    window::{PrimaryWindow, WindowRef},
};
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

impl Picker {
    pub(super) fn engaged(&self) -> bool {
        self.worker.is_some() || self.setup.is_some() || self.note.is_some()
    }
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
    add_button(row, OpenMix, "Open replay…", font, false, false);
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
        // The renderer's Text alone has no accessible object. Expose precisely
        // the visible local setup/error, not an independent telemetry stream.
        let mut status = accesskit::Node::new(accesskit::Role::Status);
        status.set_hidden();
        panel.spawn((MixSummary, AccessibilityNode(status), text("", font, 14., TEXT)));
        panel
            .spawn(Node {
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(5),
                row_gap: px(4),
                ..default()
            })
            .with_children(|row| {
                for (action, label) in [
                    (Action::Play, "Play replay"),
                    (Action::Earlier(300), "-5 min"),
                    (Action::Earlier(30), "-30 s"),
                    (Action::Later(30), "+30 s"),
                    (Action::Later(300), "+5 min"),
                    (Action::Length, "Length"),
                    (Action::Pov, "Change POV"),
                    (Action::Cancel, "Cancel"),
                ] {
                    add_button(row, action, label, font, matches!(action, Action::Play), true);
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
    initially_hidden: bool,
) {
    let mut accessibility = accesskit::Node::new(accesskit::Role::Button);
    accessibility.set_label(label);
    accessibility.add_action(accesskit::Action::Click);
    if initially_hidden {
        accessibility.set_hidden();
    }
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

#[derive(Clone, Copy)]
enum PickerPress {
    Open,
    Control(Action),
}

impl PickerPress {
    fn available(self, picker: &Picker) -> bool {
        match self {
            Self::Open => picker.worker.is_none(),
            Self::Control(Action::Cancel) => picker.engaged(),
            Self::Control(_) => picker.worker.is_none() && picker.setup.is_some(),
        }
    }
}

#[derive(SystemParam)]
pub(super) struct AccessiblePicker<'w, 's> {
    // Winit registers and publishes this queue. CPU-only worlds need no Winit.
    messages: Option<Res<'w, Messages<ActionRequest>>>,
    cursor: Local<'s, MessageCursor<ActionRequest>>,
    windows: Query<'w, 's, (Entity, &'static Window, Has<PrimaryWindow>)>,
    cameras: Query<'w, 's, (&'static Camera, &'static RenderTarget)>,
    controls: Query<
        'w, 's,
        (
            &'static AccessibilityNode,
            &'static Node,
            &'static ComputedNode,
            &'static ComputedUiTargetCamera,
            &'static Visibility,
            &'static InheritedVisibility,
            Has<OpenMix>,
            Option<&'static Action>,
        ),
        With<Button>,
    >,
}

impl AccessiblePicker<'_, '_> {
    fn choose(&mut self, picker: &Picker, allowed: bool, mouse: Option<PickerPress>) -> Option<PickerPress> {
        let Some(messages) = self.messages.as_deref() else { return mouse };
        // Bevy's public ActionRequest has a target node, but no originating window.
        // Fail closed if there is not exactly one visible primary application window.
        let window = self.windows.single().ok()
            .filter(|(_, wnd, primary)| *primary && wnd.visible)
            .map(|(entity, _, _)| entity);
        let mut chosen = mouse;
        for ActionRequest(request) in self.cursor.read(messages) {
            // Always consume the entire batch, including duplicates and clicks
            // received while hidden/loading. Never replay a stale click after Cancel.
            let Some(window) = window.filter(|_| allowed && chosen.is_none()) else { continue };
            if request.action != accesskit::Action::Click || request.data.is_some() {
                continue;
            }
            let Some(entity) = Entity::try_from_bits(request.target.0) else { continue };
            let Ok((node, ui, layout, target, visibility, inherited, open, action)) =
                self.controls.get(entity)
            else {
                continue;
            };
            if *visibility == Visibility::Hidden || !inherited.get() || ui.display == Display::None
                || node.is_hidden() || !node.supports_action(accesskit::Action::Click)
                || !layout.size().is_finite() || layout.is_empty()
            {
                continue;
            }
            let Some(camera) = target.get() else { continue };
            let Ok((camera, target)) = self.cameras.get(camera) else { continue };
            let on_window = match target {
                RenderTarget::Window(WindowRef::Primary) => true,
                RenderTarget::Window(WindowRef::Entity(entity)) => *entity == window,
                _ => false,
            };
            if !camera.is_active || !on_window {
                continue;
            }
            let press = match (open, action) {
                (true, None) => Some(PickerPress::Open),
                (false, Some(&action)) => Some(PickerPress::Control(action)),
                _ => None,
            };
            chosen = press.filter(|press| press.available(picker));
        }
        chosen
    }
}

pub(super) fn update(
    _thread: NonSend<WindowThread>,
    mut commands: Commands,
    button: Query<&Interaction, (With<OpenMix>, Changed<Interaction>)>,
    actions: Query<(&Action, &Interaction), Changed<Interaction>>,
    mut accessible: AccessiblePicker,
    mut picker: ResMut<Picker>,
    mut director: ResMut<Director>,
    bridge: Res<DeadlockBridge>,
    clip: Res<CameraClip>,
    mut warmup: ResMut<SceneWarmup>,
) {
    let allowed = can_rehearse(&director, &bridge);
    // Keep the normal mouse route independent. If the OS also delivered an
    // accessibility request this frame, it cannot invoke a second operation.
    let mut mouse = None;
    for (&action, interaction) in &actions {
        let press = PickerPress::Control(action);
        if *interaction == Interaction::Pressed && press.available(&picker) {
            mouse.get_or_insert(press);
            if matches!(action, Action::Cancel) {
                mouse = Some(press);
                break;
            }
        }
    }
    if !matches!(mouse, Some(PickerPress::Control(Action::Cancel)))
        && PickerPress::Open.available(&picker)
        && button.iter().any(|value| *value == Interaction::Pressed)
    {
        mouse = Some(PickerPress::Open);
    }
    let pressed = accessible.choose(&picker, allowed, mouse);
    if matches!(pressed, Some(PickerPress::Control(Action::Cancel))) || !allowed {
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
                    picker.note = Some(
                        "Could not prepare this section. Try another part or a newer recording. The current view is unchanged.",
                    );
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
    if matches!(pressed, Some(PickerPress::Open)) {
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
    let Some(PickerPress::Control(action)) = pressed else { return };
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
        note.unwrap_or("Press Play replay to start"),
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
    mut summary: Query<(&mut Text, &mut AccessibilityNode), With<MixSummary>>,
    mut actions: Query<(&Action, &mut Visibility, &mut AccessibilityNode), Without<MixSummary>>,
) {
    if !picker.is_changed() {
        return;
    }
    let show = picker.engaged();
    for mut node in &mut panel {
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    // Preserve button geometry: a click on Play must not become Cancel as
    // loading starts. Hidden controls are not bogus active-looking choices.
    let ready = picker.worker.is_none() && picker.setup.is_some();
    for (action, mut visibility, mut access) in &mut actions {
        let available = ready || matches!(action, Action::Cancel);
        let hidden = !show || !available;
        if access.is_hidden() != hidden {
            if hidden { access.set_hidden() } else { access.clear_hidden() }
        }
        visibility.set_if_neq(if available {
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
    for (mut label, mut access) in &mut summary {
        if show {
            if access.is_hidden() { access.clear_hidden(); }
            if access.label() != Some(status.as_str()) { access.set_label(status.as_str()); }
        } else {
            if !access.is_hidden() { access.set_hidden(); }
            if access.label().is_some() { access.clear_label(); }
        }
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
            summary.starts_with("Press Play replay to start | 00:12 - 01:31 | SIM #12 PlayerOne\n")
        );
        assert!(summary.contains("DemoArchive.dem | Total 52:05 | Ticks 769-5888"));
        assert_eq!(summary.lines().count(), 2);
        setup.preset_used = true;
        setup.pov = None;
        let error = selection_summary(&setup, Some("Try another section."));
        assert!(error.starts_with("Try another section."));
        assert!(!error.contains("Press Play replay"));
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

    fn await_picker_reply(app: &mut App, seconds: u64, fixture: &str) -> Duration {
        use std::time::Instant;

        let start = Instant::now();
        let mut timings = Vec::new();
        while app.world().resource::<Picker>().worker.is_some() {
            assert!(
                start.elapsed() < Duration::from_secs(seconds),
                "loader stalled for {fixture}"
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
        assert!(
            app.world().resource::<Picker>().note.is_none(),
            "cannot prepare {fixture}: {:?}",
            app.world().resource::<Picker>().note
        );
        elapsed
    }

    fn check_picker_setup(
        world: &mut World,
        span: Span,
        time: Option<&str>,
        pov: usize,
        preset: bool,
        require_full_roster: bool,
    ) {
        let setup = world.resource::<Picker>().setup.as_ref().unwrap();
        assert_eq!(setup.preset_used, preset);
        assert!(setup.choices.iter().any(|(slot, _)| *slot == pov));
        if require_full_roster {
            assert_eq!(setup.choices.len(), SLOT_COUNT);
        }
        assert_eq!(setup.pov, Some(pov));
        assert_eq!(setup.span, span);
        let summary = world
            .query_filtered::<&Text, With<MixSummary>>()
            .single(world)
            .unwrap();
        if let Some(time) = time {
            assert!(summary.0.contains(time));
        }
        assert!(summary.0.contains(&format!("SIM #{pov} ")));
        assert!(
            summary
                .0
                .contains(&format!("Ticks {}-{}", span.start, span.end))
        );
    }


    #[test]
    fn accessible_picker_uses_one_visible_current_action_and_drains_denied_requests() {
        use bevy::{
            app::{HierarchyPropagatePlugin, PropagateSet},
            ui::{IsDefaultUiCamera, UiScale, UiTargetCamera, update::propagate_ui_target_cameras},
        };

        // Observe the production message selector without opening a native dialog.
        // Existing picker integration tests still exercise normal mouse/worker/Play.
        #[derive(Resource)]
        struct Decision {
            allowed: bool,
            mouse: Option<PickerPress>,
            actual: Option<PickerPress>,
        }
        let mut app = App::new();
        app.add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
            .init_resource::<UiScale>()
            .init_resource::<Picker>()
            .add_message::<ActionRequest>()
            .insert_resource(Decision { allowed: true, mouse: None, actual: None })
            .add_systems(
                Update,
                |mut inputs: AccessiblePicker, picker: Res<Picker>, mut decision: ResMut<Decision>| {
                    let mouse = decision.mouse.take();
                    decision.actual = inputs.choose(&picker, decision.allowed, mouse);
                },
            )
            .add_systems(PostUpdate, propagate_ui_target_cameras)
            .configure_sets(
                PostUpdate,
                PropagateSet::<ComputedUiTargetCamera>::default().after(propagate_ui_target_cameras),
            );

        let window = app.world_mut().spawn((Window::default(), PrimaryWindow)).id();
        let camera = app.world_mut().spawn((Camera::default(), IsDefaultUiCamera)).id();

        fn control(world: &mut World, camera: Entity, component: impl Component) -> Entity {
            let mut node = accesskit::Node::new(accesskit::Role::Button);
            node.add_action(accesskit::Action::Click);
            world.spawn((
                component,
                Button,
                Node::default(),
                ComputedNode { size: Vec2::new(72., 32.), ..default() },
                InheritedVisibility::VISIBLE,
                UiTargetCamera(camera),
                AccessibilityNode(node),
            )).id()
        }
        fn send(app: &mut App, node: Entity, action: accesskit::Action) {
            app.world_mut().resource_mut::<Messages<ActionRequest>>().write(ActionRequest(
                accesskit::ActionRequest {
                    target: accesskit::NodeId(node.to_bits()),
                    action,
                    data: None,
                }
            ));
        }
        fn expect(app: &mut App, predicate: impl FnOnce(Option<PickerPress>) -> bool) {
            app.update();
            assert!(predicate(app.world().resource::<Decision>().actual));
        }

        let open = control(app.world_mut(), camera, OpenMix);
        let length = control(app.world_mut(), camera, Action::Length);
        let pov = control(app.world_mut(), camera, Action::Pov);
        let cancel = control(app.world_mut(), camera, Action::Cancel);
        expect(&mut app, |p| p.is_none()); // CPU initialization of real target propagation
        assert_eq!(app.world().get::<ComputedUiTargetCamera>(open).unwrap().get(),Some(camera));

        let click = accesskit::Action::Click;
        send(&mut app, length, click); // no setup: invalid even if stale geometry is present
        send(&mut app, open, accesskit::Action::Focus);
        send(&mut app, open, click);
        send(&mut app, open, click);
        expect(&mut app, |p| matches!(p, Some(PickerPress::Open)));
        expect(&mut app, |p| p.is_none());

        let range = ReplayRange::new(1, 20000).unwrap();
        app.world_mut().resource_mut::<Picker>().setup = Some(Setup {
            file: "ordinary.dem".into(), first: 1, range, span: range.default_span(),
            pov: Some(1), choices: vec![(1, "Bebop".into()), (2, "Ivy".into())], preset_used: false,
        });
        send(&mut app, length, click);
        send(&mut app, pov, click);
        expect(&mut app, |p| matches!(p, Some(PickerPress::Control(Action::Length))));
        expect(&mut app, |p| p.is_none());

        app.world_mut().resource_mut::<Decision>().mouse = Some(PickerPress::Control(Action::Pov));
        send(&mut app, length, click);
        expect(&mut app, |p| matches!(p, Some(PickerPress::Control(Action::Pov))));
        expect(&mut app, |p| p.is_none());

        app.world_mut().get_mut::<AccessibilityNode>(length).unwrap().set_hidden();
        send(&mut app, length, click);
        expect(&mut app, |p| p.is_none());
        app.world_mut().get_mut::<AccessibilityNode>(length).unwrap().clear_hidden();
        expect(&mut app, |p| p.is_none());

        let foreign = app.world_mut().spawn_empty().id();
        *app.world_mut().get_mut::<RenderTarget>(camera).unwrap() =
            RenderTarget::Window(WindowRef::Entity(foreign));
        send(&mut app, pov, click);
        expect(&mut app, |p| p.is_none());
        *app.world_mut().get_mut::<RenderTarget>(camera).unwrap() =
            RenderTarget::Window(WindowRef::Primary);
        let other = app.world_mut().spawn(Window::default()).id();
        send(&mut app, pov, click);
        expect(&mut app, |p| p.is_none()); // request has no window provenance
        app.world_mut().despawn(other);
        app.world_mut().get_mut::<Window>(window).unwrap().visible = false;
        send(&mut app, pov, click);
        expect(&mut app, |p| p.is_none());
        app.world_mut().get_mut::<Window>(window).unwrap().visible = true;
        expect(&mut app, |p| p.is_none());

        let (worker_tx, worker_rx) = mpsc::sync_channel(1);
        app.world_mut().resource_mut::<Picker>().worker = Some(Worker {
            result: Mutex::new(worker_rx),
            control: DemoReadControl::new(Duration::from_secs(2)),
            inspecting: true,
        });
        send(&mut app, pov, click);
        send(&mut app, cancel, click);
        expect(&mut app, |p| matches!(p, Some(PickerPress::Control(Action::Cancel))));
        drop(worker_tx);
        expect(&mut app, |p| p.is_none());

        app.world_mut().resource_mut::<Decision>().allowed = false;
        send(&mut app, cancel, click);
        expect(&mut app, |p| p.is_none());
        app.world_mut().resource_mut::<Decision>().allowed = true;
        expect(&mut app, |p| p.is_none());

        app.world_mut().despawn(cancel);
        send(&mut app, cancel, click);
        expect(&mut app, |p| p.is_none());
    }

    fn press_picker_action(app: &mut App, matches: fn(&Action) -> bool) {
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

    #[test]
    fn first_run_distinguishes_empty_read_error_cancel_buffered_replay_and_live() {
        use crate::operator::{input::Search, layout::GridBanks, source_start::{self, StartCard}};
        use std::time::Instant;

        let mut init = App::new();
        init.insert_sub_app(bevy::render::RenderApp, bevy::app::SubApp::new());
        crate::scene::warmup::register(&mut init, Instant::now(), false);
        let mut app = App::new();
        app.insert_non_send_resource(WindowThread)
            .insert_resource(Director::new(default(), vec![], None))
            .insert_resource(DeadlockBridge::disconnected_for_test())
            .insert_resource(CameraClip::default())
            .insert_resource(init.world_mut().remove_resource::<SceneWarmup>().unwrap())
            .init_resource::<Picker>()
            .init_resource::<Search>()
            .add_systems(Startup, |mut commands: Commands| {
                commands.spawn(Node::default()).with_children(|root| {
                    let font = TextFont::default();
                    button(root, &font);
                    panel(root, &font);
                    source_start::spawn(root, &font);
                    root.spawn((GridBanks, Node::default()));
                });
            })
            .add_systems(Update, (update, refresh, source_start::refresh).chain());
        fn surfaces(world: &mut World) -> (Display,Display,Display) {
            (world.query_filtered::<&Node, With<StartCard>>().single(world).unwrap().display,
             world.query_filtered::<&Node, With<MixPanel>>().single(world).unwrap().display,
             world.query_filtered::<&Node, With<GridBanks>>().single(world).unwrap().display)
        }
        let shown = Display::Flex;
        let hidden = Display::None;
        app.update();
        assert_eq!(surfaces(app.world_mut()), (shown,hidden,hidden));
        let words: Vec<_> = app.world_mut().query::<&Text>().iter(app.world()).map(|x|x.0.clone()).collect();
        assert!(words.iter().any(|s|s=="Open replay…"));
        assert!(words.iter().any(|s|s=="Play replay"));
        assert!(words.iter().any(|s|s.contains("From a file:") && s.contains("From the game:")));

        // Pressing Enter with invalid text is not the same as having no source.
        app.world_mut().resource_mut::<Search>().error = Some("Invalid match ID");
        app.update();
        assert_eq!(surfaces(app.world_mut()), (hidden,hidden,hidden));
        app.world_mut().resource_mut::<Search>().error = None;

        // Exercise the real asynchronous error handling, not a pre-composed message.
        let (tx,rx) = mpsc::channel();
        app.world_mut().resource_mut::<Picker>().worker = Some(Worker {
            result: Mutex::new(rx), control: DemoReadControl::new(Duration::from_secs(30)), inspecting: true,
        });
        app.update();
        assert_eq!(surfaces(app.world_mut()), (hidden,shown,hidden));
        tx.send(Err(anyhow::anyhow!("fixture read failure"))).unwrap();
        app.update();
        let world=app.world_mut();
        let (shown_error, accessible)=world.query_filtered::<(&Text,&AccessibilityNode),With<MixSummary>>().single(world).unwrap();
        assert!(shown_error.0.starts_with("Could not read"));
        assert_eq!(accessible.role(),accesskit::Role::Status);
        assert_eq!(accessible.label(),Some(shown_error.0.as_str()));
        assert!(!accessible.is_hidden());
        for (action,node) in world.query::<(&Action,&AccessibilityNode)>().iter(world) {
            assert_eq!(node.is_hidden(),!matches!(action,Action::Cancel));
        }
        assert_eq!(surfaces(world), (hidden,shown,hidden));
        press_picker_action(&mut app, |action|matches!(action,Action::Cancel));
        assert_eq!(surfaces(app.world_mut()), (shown,hidden,hidden));
        let world=app.world_mut();
        let cleared=world.query_filtered::<&AccessibilityNode,With<MixSummary>>().single(world).unwrap();
        assert!(cleared.is_hidden() && cleared.label().is_none());
        assert!(world.query_filtered::<&AccessibilityNode,With<Action>>().iter(world).all(|n|n.is_hidden()));

        app.world_mut().resource_mut::<DeadlockBridge>().client_count=1;
        app.update();
        let world=app.world_mut();
        assert!(world.query::<&Text>().iter(world).any(|s| s.0.starts_with("A game bridge is connected")));
        world.resource_mut::<DeadlockBridge>().client_count=0;
        // A replay can be loaded but not latched while cameras prepare. Do not mask it.
        let frame = Frame { tick:64, players:vec![],effects:vec![], objectives:vec![],
            projectiles:vec![],world_props:vec![],links:vec![],native_particles:vec![],
            world_effects:vec![],pickups:vec![],urns:vec![],urn_return:None,rifts:vec![],
            match_time_secs:Some(1.) };
        app.insert_resource(Director::new(default(),vec![frame],None));
        app.update();
        assert_eq!(surfaces(app.world_mut()), (hidden,hidden,shown));
        // A real source epoch + receiver, with deliberately no packets or game client.
        let (_tx,rx) = mpsc::channel();
        app.world_mut().resource_mut::<Director>().use_live_receiver(42,None,Instant::now(),rx);
        app.update();
        assert_eq!(surfaces(app.world_mut()), (hidden,hidden,shown));
        app.insert_resource(Director::new(default(),vec![],Some("fixture error".into())));
        app.update();
        assert_eq!(surfaces(app.world_mut()), (hidden,hidden,shown));
        app.insert_resource(Director::new(default(),vec![],None));
        app.update();
        assert_eq!(surfaces(app.world_mut()), (shown,hidden,hidden));
    }

    fn open_picker_fixture(env: &str, without_preset: bool) -> Result<(App, Duration)> {
        use std::{io::BufReader, time::Instant};

        let file = PathBuf::from(std::env::var_os(env).with_context(|| format!("Missing {env}"))?);
        if without_preset {
            ensure!(!file.with_extension("dlns.json").exists(), "unexpected preset");
        }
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
        let inspected = await_picker_reply(&mut app, 45, env);
        Ok((app, inspected))
    }

    fn play_picker_fixture(app: &mut App, fixture: &str) -> Duration {
        assert!(app.world().resource::<Picker>().worker.is_none());
        press_picker_action(app, |action| matches!(action, Action::Play));
        assert!(app.world().resource::<Picker>().worker.is_some());
        assert!(!app.world().contains_resource::<Desk>());
        // The extra time only bounds the harness. start_worker still enforces 100s.
        let loaded = await_picker_reply(app, 110, fixture);
        assert!(app.world().resource::<Picker>().setup.is_none());
        assert!(
            app.world()
                .resource::<SceneWarmup>()
                .hold_initial_rehearsal()
        );
        loaded
    }

    #[test]
    #[ignore = "unprofiled 144525386.dem and matching collision.bin; no GPU or game"]
    fn real_picker_five_minutes_then_play_has_movement_in_all_slots() -> Result<()> {
        const FIXTURE: &str = "DM_MIX_SECOND_REPLAY";
        let (mut app, inspected) = open_picker_fixture(FIXTURE, true)?;
        check_picker_setup(
            app.world_mut(),
            Span {
                start: 769,
                end: 5888,
            },
            Some("00:12"),
            1,
            false,
            true,
        );
        press_picker_action(&mut app, |action| matches!(action, Action::Later(300)));
        let span = Span {
            start: 19969,
            end: 25088,
        };
        check_picker_setup(app.world_mut(), span, Some("05:12"), 1, false, true);
        let loaded = play_picker_fixture(&mut app, FIXTURE);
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
    #[ignore = "legacy 35568391.dem and matching collision.bin; no GPU, game, or window"]
    fn real_three_tick_recording_plays_in_review_without_cues() -> Result<()> {
        const FIXTURE: &str = "DM_MIX_LEGACY_REPLAY";
        let (mut app, inspected) = open_picker_fixture(FIXTURE, true)?;
        let span = Span {
            start: 1761,
            end: 6880,
        };
        check_picker_setup(app.world_mut(), span, Some("00:12"), 1, false, false);
        let setup = app.world().resource::<Picker>().setup.as_ref().unwrap();
        assert_eq!(
            setup.file.file_name().and_then(|name| name.to_str()),
            Some("35568391.dem")
        );
        let loaded = play_picker_fixture(&mut app, FIXTURE);
        {
            use crate::dlns::Mode;
            let mut desk = app.world_mut().resource_mut::<Desk>();
            assert!(desk.enabled());
            assert!(desk.review_only(), "sparse snapshots are for manual review only");
            assert_eq!(desk.program(), Some(0));
            assert_eq!(desk.mode(), Mode::Muted);
            desk.set_mode(Mode::Mix);
            assert_eq!(desk.mode(), Mode::Muted, "legacy demo must not start Mix cues");
            assert_eq!(desk.program(), Some(0), "keep the chosen manual camera");
        }

        let mut director = app.world_mut().resource_mut::<Director>();
        let timeline = &mut director.timeline;
        assert_eq!(timeline.source, crate::match_state::Source::Demo);
        let frames = timeline.rehearsal_frames();
        assert_eq!(frames.len(), 1707);
        assert!(
            frames.iter().map(|frame| frame.tick).eq((span.start..=span.end).step_by(3))
        );

        let mut previous: [Option<Vec3>; SLOT_COUNT] = [None; SLOT_COUNT];
        let mut moved = [0usize; SLOT_COUNT];
        let mut usable_slots = [false; SLOT_COUNT];
        let mut valid_roster_ticks = 0;
        for tick in span.start..=span.end {
            timeline.advance(1.0 / f64::from(TICKS_PER_SEC), tick != span.start);
            assert_eq!(timeline.clock, f64::from(tick));
            assert_eq!(timeline.last_tick, Some(tick - (tick - span.start) % 3));
            valid_roster_ticks += usize::from(timeline.roster_valid);
            for (slot, player) in timeline.shown.iter().enumerate() {
                usable_slots[slot] |= player.as_ref().is_some_and(|p| {
                    p.hero != 0 && p.position.iter().all(|value| value.is_finite())
                });
                let current = player
                    .as_ref()
                    .filter(|player| player.alive() && !player.hidden)
                    .map(|player| crate::spatial::world(player.position));
                if let (Some(a), Some(b)) = (previous[slot], current) {
                    moved[slot] += usize::from((0.03..2.0).contains(&a.distance(b)));
                }
                previous[slot] = current;
            }
        }
        let usable = usable_slots.into_iter().filter(|slot| *slot).count();
        println!(
            "{FIXTURE}: inspected {inspected:?}, play {loaded:?}, REPLAY REVIEW SIM #1; \
             1707 observed frames; requested {}..{}, final input {:?}; \
             {usable}/{SLOT_COUNT} usable slots, valid_roster_ticks={valid_roster_ticks}, movement={moved:?}",
            span.start, span.end, timeline.last_tick
        );
        // A pre-match camera may be still; a complete usable roster and an
        // advancing playback clock are independent of motion or a match clock.
        assert!(
            moved.iter().any(|&count| count > 0) || usable == SLOT_COUNT,
            "legacy demo produced neither motion nor a usable roster"
        );
        Ok(())
    }

    #[test]
    #[ignore = "dense 144508467.dem with preset and matching collision.bin; no GPU or game"]
    fn real_dense_recording_still_plays_in_mix() -> Result<()> {
        const FIXTURE: &str = "DM_MIX_KNOWN_REPLAY";
        let (mut app, inspected) = open_picker_fixture(FIXTURE, false)?;
        let span = Span {
            start: 19361,
            end: 24481,
        };
        check_picker_setup(app.world_mut(), span, None, 10, true, true);
        let loaded = play_picker_fixture(&mut app, FIXTURE);
        let desk = app.world().resource::<Desk>();
        assert!(desk.enabled());
        assert!(!desk.review_only());
        assert_eq!(desk.mode(), crate::dlns::Mode::Mix);
        assert_eq!(desk.program(), Some(9));
        let mut director = app.world_mut().resource_mut::<Director>();
        let timeline = &mut director.timeline;
        assert_eq!(timeline.source, crate::match_state::Source::Demo);
        assert!(
            timeline.rehearsal_frames().iter().map(|frame| frame.tick).eq(span.start..=span.end)
        );

        let mut valid = 0;
        for tick in span.start..=span.end {
            timeline.advance(1.0 / f64::from(TICKS_PER_SEC), tick != span.start);
            assert_eq!(timeline.last_tick, Some(tick));
            valid += usize::from(timeline.roster_valid);
        }
        assert!(valid > 0, "dense control lost the valid roster");
        println!(
            "{FIXTURE}: inspected {inspected:?}, play {loaded:?}, MIX SIM #10; \
             {} observed frames; valid_roster_ticks={valid}",
            span.len()
        );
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
