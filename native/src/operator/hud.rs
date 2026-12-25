//! Dark Cockpit Spotlight HUD & Tile renderer.
//! Implements smooth scrim lerping (zero jarring pops), one-shot 260 ms arrival
//! bloom (zero strobe/blinking), spatial progress bar, and instant auto-resolve.

use super::{
    input::{FpsInput, Search},
    phone::PhoneMirror,
    *,
};
use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::radar::{CuePhase, RadarState},
    perf::PerformanceSettings,
    scene::map::MidtownReady,
};
use bevy::{ecs::system::SystemParam, input_focus::InputFocus};

#[derive(SystemParam)]
pub(super) struct TopBarQueries<'w, 's> {
    dot: Query<'w, 's, &'static mut BackgroundColor, With<StatusDot>>,
    status_text: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    clock_text: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<ClockText>,
            Without<StatusText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    lead_text: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<LeadText>,
            Without<StatusText>,
            Without<ClockText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    match_field: Query<'w, 's, (Entity, &'static mut BorderColor), With<MatchField>>,
    match_value: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<MatchValue>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    match_notice: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<MatchNotice>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    mute_label: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<MuteCueLabel>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    phone_label: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<PhoneLabel>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
}

#[derive(SystemParam)]
pub(super) struct SettingsQueries<'w, 's> {
    drawer: Query<'w, 's, &'static mut Node, With<SettingsDrawer>>,
    cadence_btns: Query<
        'w,
        's,
        (&'static CadencePreset, &'static mut BackgroundColor),
        (Without<StatusDot>, Without<FpsField>),
    >,
    fps_field: Query<'w, 's, (Entity, &'static mut BorderColor), (With<FpsField>, Without<MatchField>)>,
    fps_value: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<FpsValue>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    fps_status: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<FpsStatus>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    tags_label: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<ToggleTagsLabel>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    click_label: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<ToggleClickLabel>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    demo_pause_btn: Query<
        'w,
        's,
        &'static mut Node,
        (With<DemoPauseButton>, Without<SettingsDrawer>),
    >,
    demo_pause_label: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<DemoPauseLabel>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<BridgeHealthText>,
            Without<PhoneUrlText>,
        ),
    >,
    bridge_health: Query<
        'w,
        's,
        (&'static mut Text, &'static mut TextColor),
        (
            With<BridgeHealthText>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<PhoneUrlText>,
        ),
    >,
    phone_url: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<PhoneUrlText>,
            Without<StatusText>,
            Without<ClockText>,
            Without<LeadText>,
            Without<MatchValue>,
            Without<MatchNotice>,
            Without<MuteCueLabel>,
            Without<PhoneLabel>,
            Without<FpsValue>,
            Without<FpsStatus>,
            Without<ToggleTagsLabel>,
            Without<ToggleClickLabel>,
            Without<DemoPauseLabel>,
            Without<BridgeHealthText>,
        ),
    >,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh(
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    radar: Res<RadarState>,
    settings: Res<UiSettings>,
    phone: Res<PhoneMirror>,
    perf: Res<PerformanceSettings>,
    map: Res<MidtownReady>,
    search: Res<Search>,
    fps_input: Res<FpsInput>,
    focus: Res<InputFocus>,
    mut top: TopBarQueries,
    mut drawer: SettingsQueries,
    mut feeds: Query<(&PreviewImage, &mut Visibility)>,
) {
    let is_live = director.timeline.source == Source::Live && director.active_match.is_some();
    let is_demo = director.demo_stream.is_some();
    let signal_ok = director.signal_ok();

    let (dot_color, st_str, st_color) = if is_demo {
        (
            if director.demo_paused { STATUS_WARN } else { LIVE_CYAN },
            if director.demo_paused { "PAUSED" } else { "DEMO" },
            if director.demo_paused { STATUS_WARN } else { LIVE_CYAN },
        )
    } else if is_live && signal_ok {
        (STATUS_GREEN, "LIVE", TEXT)
    } else if is_live {
        (STATUS_WARN, "SYNC", STATUS_WARN)
    } else {
        (DIM_TEXT, "IDLE", MUTED)
    };
    if let Ok(mut bg) = top.dot.single_mut() {
        bg.0 = dot_color;
    }
    if let Ok((mut txt, mut col)) = top.status_text.single_mut() {
        if txt.0 != st_str {
            txt.0 = st_str.into();
        }
        col.0 = st_color;
    }
    if let Ok(mut txt) = top.clock_text.single_mut() {
        let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
        let next = format!("{:02}:{:02}", secs / 60, secs % 60);
        if txt.0 != next {
            txt.0 = next;
        }
    }
    if let Ok(mut txt) = top.lead_text.single_mut() {
        let next = radar
            .lead_secs
            .filter(|&l| l >= 0.5)
            .map_or_else(String::new, |l| format!("+{:.0}s", l.round()));
        if txt.0 != next {
            txt.0 = next;
        }
    }

    // Match ID field
    let match_focused = top
        .match_field
        .single_mut()
        .ok()
        .is_some_and(|(entity, mut border)| {
            let focused = focus.0 == Some(entity);
            border.set_if_neq(BorderColor::all(if focused { LIVE_CYAN } else { CHROME_EDGE }));
            focused
        });
    if let Ok((mut txt, mut col)) = top.match_value.single_mut() {
        let shown = if match_focused {
            let (a, b) = search.value.split_at(search.caret.min(search.value.len()));
            format!("{a}|{b}")
        } else if search.value.is_empty() {
            "Match ID / URL".into()
        } else {
            search.value.clone()
        };
        if txt.0 != shown {
            txt.0 = shown;
        }
        col.0 = if search.value.is_empty() && !match_focused {
            DIM_TEXT
        } else {
            TEXT
        };
    }

    // Compact notice (errors or transient bridge messages only)
    if let Ok(mut txt) = top.match_notice.single_mut() {
        let next = if let Some(err) = search.error {
            err.to_owned()
        } else if let Some(msg) = bridge.as_deref().and_then(|b| b.switch_notice()) {
            msg.to_owned()
        } else if !map.ready() {
            "Loading Midtown…".to_owned()
        } else if !director.status.is_empty() && (!is_live || !signal_ok) {
            director.status.clone()
        } else {
            String::new()
        };
        if txt.0 != next {
            txt.0 = next;
        }
    }

    // Top-right button labels
    if let Ok((mut txt, mut col)) = top.mute_label.single_mut() {
        let label = if radar.muted { "Cues OFF" } else { "Cues ON" };
        if txt.0 != label {
            txt.0 = label.into();
        }
        col.0 = if radar.muted { STATUS_WARN } else { MUTED };
    }
    if let Ok((mut txt, mut col)) = top.phone_label.single_mut() {
        let label = if phone.enabled { "Phone ON" } else { "Phone" };
        if txt.0 != label {
            txt.0 = label.into();
        }
        col.0 = if phone.enabled { LIVE_CYAN } else { MUTED };
    }

    // Settings drawer
    if let Ok(mut node) = drawer.drawer.single_mut() {
        let want = if settings.settings_open {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
    }
    if settings.settings_open {
        for (CadencePreset(preset), mut bg) in &mut drawer.cadence_btns {
            bg.0 = if *preset == perf.cadence {
                ACTIVE_CHIP
            } else {
                Color::NONE
            };
        }
        let fps_focused = drawer
            .fps_field
            .single_mut()
            .ok()
            .is_some_and(|(entity, mut border)| {
                let focused = focus.0 == Some(entity);
                border.set_if_neq(BorderColor::all(if focused { LIVE_CYAN } else { INPUT_EDGE }));
                focused
            });
        if let Ok(mut txt) = drawer.fps_value.single_mut() {
            let shown = if fps_focused {
                let (a, b) = fps_input.value.split_at(fps_input.caret.min(fps_input.value.len()));
                format!("{a}|{b}")
            } else {
                fps_input.value.clone()
            };
            if txt.0 != shown {
                txt.0 = shown;
            }
        }
        if let Ok(mut txt) = drawer.fps_status.single_mut() {
            let next = if let Some(err) = fps_input.error {
                err.to_owned()
            } else {
                format!("{:.0} fps", perf.live_fps)
            };
            if txt.0 != next {
                txt.0 = next;
            }
        }
        if let Ok(mut txt) = drawer.tags_label.single_mut() {
            let label = if settings.show_cue_tags { "Tags: ON" } else { "Tags: OFF" };
            if txt.0 != label {
                txt.0 = label.into();
            }
        }
        if let Ok(mut txt) = drawer.click_label.single_mut() {
            let label = if settings.double_click_guard {
                "Click: Double"
            } else {
                "Click: Single"
            };
            if txt.0 != label {
                txt.0 = label.into();
            }
        }
        if let Ok(mut node) = drawer.demo_pause_btn.single_mut() {
            node.display = if is_demo { Display::Flex } else { Display::None };
        }
        if let Ok(mut txt) = drawer.demo_pause_label.single_mut() {
            let label = if director.demo_paused { "Resume" } else { "Pause" };
            if txt.0 != label {
                txt.0 = label.into();
            }
        }
        if let Ok((mut txt, mut col)) = drawer.bridge_health.single_mut() {
            let (s, c) = match bridge.as_deref() {
                Some(b) if b.connected && b.is_freecam => ("Bridge: Freecam", STATUS_WARN),
                Some(b) if b.connected && b.is_spectator => ("Bridge: Spectator OK", STATUS_GREEN),
                Some(b) if b.connected => ("Bridge: Connected (not spectating)", STATUS_WARN),
                _ => ("Bridge: Offline", MUTED),
            };
            if txt.0 != s {
                txt.0 = s.into();
            }
            col.0 = c;
        }
        if let Ok(mut txt) = drawer.phone_url.single_mut() {
            let next = phone
                .url
                .as_deref()
                .map_or_else(|| "Phone: Off".to_owned(), |u| format!("Phone: {u}"));
            if txt.0 != next {
                txt.0 = next;
            }
        }
    }

    // Show/hide 3D tile preview images when players exist
    for (PreviewImage(slot), mut vis) in &mut feeds {
        let has_player = director.timeline.shown.get(*slot).and_then(|p| p.as_ref()).is_some();
        vis.set_if_neq(if has_player {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

#[derive(Default)]
pub(super) struct TileAnimState {
    scrim_alpha: [f32; SLOT_COUNT],
    last_cue_key: Option<(usize, CuePhase)>,
    bloom_timer: f32,
}

#[derive(SystemParam)]
pub(super) struct TileQueries<'w, 's> {
    frames: Query<
        'w,
        's,
        (&'static TileFrame, &'static mut BorderColor),
        (
            Without<TileScrim>,
            Without<TileProgressTrack>,
            Without<TileProgressFill>,
            Without<TileSlotPill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    scrims: Query<
        'w,
        's,
        (&'static TileScrim, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileProgressTrack>,
            Without<TileProgressFill>,
            Without<TileSlotPill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    tracks: Query<
        'w,
        's,
        (&'static TileProgressTrack, &'static mut Visibility, &'static mut Node),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileProgressFill>,
            Without<TileSlotPill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    fills: Query<
        'w,
        's,
        (&'static TileProgressFill, &'static mut Node, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileProgressTrack>,
            Without<TileSlotPill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    slot_pills: Query<
        'w,
        's,
        (&'static TileSlotPill, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileProgressTrack>,
            Without<TileProgressFill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    slot_texts: Query<
        'w,
        's,
        (&'static TileSlotText, &'static mut TextColor),
        (Without<TileRightText>, Without<HeroName>),
    >,
    right_badges: Query<
        'w,
        's,
        (
            &'static TileRightBadge,
            &'static mut Visibility,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileProgressTrack>,
            Without<TileProgressFill>,
            Without<TileSlotPill>,
            Without<TileSecondaryDot>,
            Without<TileHpFill>,
        ),
    >,
    right_texts: Query<
        'w,
        's,
        (&'static TileRightText, &'static mut Text, &'static mut TextColor),
        (Without<TileSlotText>, Without<HeroName>),
    >,
    sec_dots: Query<
        'w,
        's,
        (&'static TileSecondaryDot, &'static mut Visibility),
        (Without<TileProgressTrack>, Without<TileRightBadge>),
    >,
    heroes: Query<
        'w,
        's,
        (&'static HeroName, &'static mut Text, &'static mut TextColor),
        (Without<TileSlotText>, Without<TileRightText>),
    >,
    hp_fills: Query<
        'w,
        's,
        (&'static TileHpFill, &'static mut Node, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileProgressTrack>,
            Without<TileProgressFill>,
            Without<TileSlotPill>,
            Without<TileRightBadge>,
            Without<TileSecondaryDot>,
        ),
    >,
}

pub(super) fn refresh_tiles(
    time: Res<Time>,
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    radar: Res<RadarState>,
    settings: Res<UiSettings>,
    mut anim: Local<TileAnimState>,
    mut q: TileQueries,
) {
    let dt = time.delta_secs().clamp(0.0, 0.1);

    let live_slot = if director.demo_stream.is_some() {
        director.demo_pov
    } else {
        bridge.as_deref().and_then(|b| {
            if !b.connected || !b.is_spectator || b.is_freecam {
                return None;
            }
            b.unique_target(&director)
        })
    };

    let primary = radar.primary;
    let secondary = radar.secondary;

    // Trigger one-shot 260ms bloom pulse strictly when entering HeadsUp or Prime (NO blinking!)
    let cue_key = primary.map(|c| (c.slot, c.phase));
    if cue_key != anim.last_cue_key {
        if let Some((_, phase)) = cue_key
            && matches!(phase, CuePhase::HeadsUp | CuePhase::Prime)
        {
            anim.bloom_timer = 0.26;
        }
        anim.last_cue_key = cue_key;
    }
    if anim.bloom_timer > 0.0 {
        anim.bloom_timer = (anim.bloom_timer - dt).max(0.0);
    }
    let bloom_t = (anim.bloom_timer / 0.26).clamp(0.0, 1.0);
    let bloom_ease = bloom_t * bloom_t * bloom_t; // cubic ease-out decay

    // Background dimming scrim level for non-featured tiles
    let bg_dim = match primary.map(|c| c.phase) {
        None => 0.0,
        Some(CuePhase::HeadsUp) => 0.16,
        Some(CuePhase::Prime | CuePhase::Active) => 0.34,
    };

    // Per-slot alive & HP info
    let mut alive = [false; SLOT_COUNT];
    let mut hp_ratio = [0.0f32; SLOT_COUNT];
    for slot in 0..SLOT_COUNT {
        if let Some(p) = director.timeline.shown[slot].as_ref() {
            alive[slot] = p.alive();
            if p.alive() && p.max_hp > 0 {
                hp_ratio[slot] = (p.hp.max(0) as f32 / p.max_hp as f32).clamp(0.0, 1.0);
            }
        }
    }

    // Smoothly lerp scrims (~250ms settle)
    let alpha_step = 1.0 - (-dt / 0.12).exp();
    for slot in 0..SLOT_COUNT {
        let is_live = live_slot == Some(slot);
        let is_cue = primary.is_some_and(|c| c.slot == slot);
        let has_player = director.timeline.shown[slot].is_some();
        let target = if has_player && !alive[slot] {
            0.58
        } else if is_cue || is_live {
            0.0
        } else {
            bg_dim
        };
        anim.scrim_alpha[slot] += (target - anim.scrim_alpha[slot]) * alpha_step;
    }

    // Layer 1: Scrim overlays
    for (TileScrim(slot), mut bg) in &mut q.scrims {
        bg.0 = Color::srgba(0.024, 0.031, 0.047, anim.scrim_alpha[*slot]);
    }

    // Layer 2: Frame borders (fixed 3px thickness so 3D viewport never shifts/resizes!)
    for (TileFrame(slot), mut border) in &mut q.frames {
        let is_live = live_slot == Some(*slot);
        let is_sec = secondary == Some(*slot);
        let color = if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let base = match cue.phase {
                CuePhase::HeadsUp => CUE_AMBER,
                CuePhase::Prime | CuePhase::Active => CUE_PRIME,
            };
            if bloom_ease > 0.01 {
                base.mix(&CUE_BLOOM, bloom_ease * 0.65)
            } else {
                base
            }
        } else if is_live {
            LIVE_CYAN
        } else if is_sec {
            CUE_SECONDARY
        } else {
            EDGE
        };
        border.set_if_neq(BorderColor::all(color));
    }

    // Layer 3: Spatial bottom progress bar (ONLY on Primary CUE)
    for (TileProgressTrack(slot), mut vis, mut node) in &mut q.tracks {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            vis.set_if_neq(Visibility::Inherited);
            let h = if cue.phase == CuePhase::HeadsUp { px(3) } else { px(4) };
            if node.height != h {
                node.height = h;
            }
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    for (TileProgressFill(slot), mut node, mut bg) in &mut q.fills {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            node.width = percent((cue.progress.clamp(0.0, 1.0) * 100.0).max(2.0));
            bg.0 = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else {
                CUE_PRIME
            };
        }
    }

    // Layer 4a: Slot number pill (inverted Ice-Cyan anchor on LIVE)
    for (TileSlotPill(slot), mut bg) in &mut q.slot_pills {
        bg.0 = if live_slot == Some(*slot) {
            LIVE_CYAN
        } else {
            Color::srgba_u8(11, 14, 20, 200)
        };
    }
    for (TileSlotText(slot), mut col) in &mut q.slot_texts {
        col.0 = if live_slot == Some(*slot) {
            BACKGROUND
        } else {
            TEXT
        };
    }

    // Layer 4b: Top-Right badge (1-word tag on Primary CUE, or quiet LIVE pill)
    for (TileRightBadge(slot), mut vis, mut bg, mut border) in &mut q.right_badges {
        if let Some(cue) = primary.filter(|c| c.slot == *slot && settings.show_cue_tags) {
            vis.set_if_neq(Visibility::Inherited);
            bg.0 = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else {
                CUE_PRIME
            };
            border.set_if_neq(BorderColor::all(Color::NONE));
        } else if live_slot == Some(*slot) {
            vis.set_if_neq(Visibility::Inherited);
            bg.0 = LIVE_CYAN_BG;
            border.set_if_neq(BorderColor::all(LIVE_CYAN_BORDER));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    for (TileRightText(slot), mut txt, mut col) in &mut q.right_texts {
        if let Some(cue) = primary.filter(|c| c.slot == *slot && settings.show_cue_tags) {
            let label = cue.kind.label();
            if txt.0 != label {
                txt.0 = label.into();
            }
            col.0 = TOP_BAR_BG;
        } else if live_slot == Some(*slot) {
            if txt.0 != "LIVE" {
                txt.0 = "LIVE".into();
            }
            col.0 = LIVE_CYAN;
        }
    }

    // Layer 4c: Secondary cue dot
    for (TileSecondaryDot(slot), mut vis) in &mut q.sec_dots {
        let show = secondary == Some(*slot)
            && live_slot != Some(*slot)
            && primary.is_none_or(|c| c.slot != *slot);
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    // Layer 4d: Hero name + quiet 2px HP sliver
    for (HeroName(slot), mut txt, mut col) in &mut q.heroes {
        let name = director.timeline.shown[*slot]
            .as_ref()
            .map_or("", |p| director.hero_name(p));
        if txt.0 != name {
            txt.0 = name.to_owned();
        }
        let bright = live_slot == Some(*slot) || primary.is_some_and(|c| c.slot == *slot);
        col.0 = if bright { TEXT } else { TEXT_SOFT };
    }
    for (TileHpFill(slot), mut node, mut bg) in &mut q.hp_fills {
        let r = hp_ratio[*slot];
        node.width = percent(r * 100.0);
        bg.0 = if r > 0.0 && r < 0.25 {
            HP_LOW_RED
        } else {
            HP_NEUTRAL
        };
    }
}
