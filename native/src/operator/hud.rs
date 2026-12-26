//! Header status refresh & calm Spotlight tile cue renderer on the original 32cef34 UI.

use super::{
    input::{FpsInput, Search},
    phone::PhoneMirror,
    *,
};
use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::radar::{CuePhase, RadarMode, RadarState},
    perf::PerformanceSettings,
    scene::map::MidtownReady,
};
use bevy::{ecs::system::SystemParam, input_focus::InputFocus};

pub(super) const NO_SOURCE_STATUS: &str = "Open a live match in Deadlock Watch or enter a Match ID.";

#[derive(SystemParam)]
pub(super) struct HeaderQueries<'w, 's> {
    match_field: Query<'w, 's, (Entity, &'static mut BorderColor), (With<MatchField>, Without<FpsField>)>,
    fps_field: Query<'w, 's, (Entity, &'static mut BorderColor), (With<FpsField>, Without<MatchField>)>,
    cadence_btns: Query<
        'w,
        's,
        (&'static CadencePreset, &'static mut BackgroundColor),
        (Without<RadarModeButton>, Without<PhoneButton>),
    >,
    radar_btn: Query<
        'w,
        's,
        &'static mut BackgroundColor,
        (With<RadarModeButton>, Without<CadencePreset>, Without<PhoneButton>),
    >,
    phone_btn: Query<
        'w,
        's,
        &'static mut BackgroundColor,
        (With<PhoneButton>, Without<CadencePreset>, Without<RadarModeButton>),
    >,
    demo_chips: Query<'w, 's, &'static mut Node, With<DemoControlChip>>,
    labels: Query<'w, 's, (&'static HudLabel, &'static mut Text, &'static mut TextColor)>,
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
    mut header: HeaderQueries,
    mut feeds: Query<(&PreviewImage, &mut Visibility)>,
) {
    let is_demo = director.demo_stream.is_some();
    let now = std::time::Instant::now();

    let match_focused = header
        .match_field
        .single_mut()
        .ok()
        .is_some_and(|(entity, mut border)| {
            let focused = focus.0 == Some(entity);
            border.set_if_neq(BorderColor::all(if focused { ON_AIR_BLUE } else { INPUT_EDGE }));
            focused
        });
    let fps_focused = header
        .fps_field
        .single_mut()
        .ok()
        .is_some_and(|(entity, mut border)| {
            let focused = focus.0 == Some(entity);
            border.set_if_neq(BorderColor::all(if focused { ON_AIR_BLUE } else { INPUT_EDGE }));
            focused
        });

    for (CadencePreset(preset), mut bg) in &mut header.cadence_btns {
        bg.set_if_neq(BackgroundColor(if *preset == perf.cadence {
            ACTIVE_CHIP
        } else {
            Color::NONE
        }));
    }
    if let Ok(mut bg) = header.radar_btn.single_mut() {
        bg.set_if_neq(BackgroundColor(if radar.muted { Color::NONE } else { ACTIVE_CHIP }));
    }
    if let Ok(mut bg) = header.phone_btn.single_mut() {
        bg.set_if_neq(BackgroundColor(if phone.enabled { ACTIVE_CHIP } else { Color::NONE }));
    }

    let demo_disp = if is_demo { Display::Flex } else { Display::None };
    for mut node in &mut header.demo_chips {
        if node.display != demo_disp {
            node.display = demo_disp;
        }
    }

    let match_shown = if match_focused {
        let (a, b) = search.value.split_at(search.caret.min(search.value.len()));
        format!("{a}|{b}")
    } else {
        search.value.clone()
    };

    let match_status = if !map.ready() && !map.status.is_empty() {
        map.status.clone()
    } else if map.failed() && !map.status.is_empty() {
        map.status.clone()
    } else if let Some(err) = search.error {
        err.to_owned()
    } else if let Some(msg) = bridge.as_deref().and_then(|b| b.switch_notice()) {
        msg.to_owned()
    } else if is_demo {
        let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
        let lead = radar
            .lead_secs
            .filter(|&l| l >= 0.5)
            .map_or_else(String::new, |l| format!(" · +{:.0}s", l.round()));
        format!(
            "{} · {:02}:{:02}{lead}",
            if director.demo_paused { "Paused" } else { "Demo" },
            secs / 60,
            secs % 60
        )
    } else if director.timeline.source == Source::Live && director.active_match.is_some() {
        let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
        let lead = radar
            .lead_secs
            .filter(|&l| l >= 0.5)
            .map_or_else(String::new, |l| format!(" · +{:.0}s", l.round()));
        if director.signal_ok() {
            format!("Live · {:02}:{:02}{lead}", secs / 60, secs % 60)
        } else if !director.status.is_empty() {
            director.status.clone()
        } else {
            "Connecting to SourceTV…".to_owned()
        }
    } else if !director.status.is_empty() {
        director.status.clone()
    } else {
        NO_SOURCE_STATUS.to_owned()
    };

    let fps_shown = if fps_focused {
        let (a, b) = fps_input.value.split_at(fps_input.caret.min(fps_input.value.len()));
        format!("{a}|{b}")
    } else {
        fps_input.value.clone()
    };
    let fps_status = if let Some(err) = fps_input.error {
        err.to_owned()
    } else if perf.live_fps > 0.5 {
        format!("{:.0} fps", perf.live_fps)
    } else {
        "0 = uncapped".to_owned()
    };
    let cadence_status = format!("Tiles · {}", perf.cadence.subtitle());

    let (radar_str, radar_col) = if radar.muted {
        ("Radar: OFF", STATUS_WARN)
    } else {
        (
            radar.mode.label(),
            if radar.mode == RadarMode::Calm { ON_AIR_BLUE } else { TEXT },
        )
    };
    let (tools_status, tools_col) = if settings.phone_copied_until.is_some_and(|t| now < t) {
        ("Phone URL copied!".to_owned(), ON_AIR_BLUE)
    } else if let Some(url) = phone.url.as_deref() {
        (format!("Phone: {url} (click to copy)"), ON_AIR_BLUE)
    } else {
        match bridge.as_deref() {
            Some(b) if b.connected && b.is_freecam => ("Bridge: Freecam".to_owned(), STATUS_WARN),
            Some(b) if b.connected && b.is_spectator => ("Bridge: Spectator OK".to_owned(), MUTED),
            Some(b) if b.connected => ("Bridge: Connected".to_owned(), MUTED),
            _ => ("Space=Jump · RMB/Esc=Dismiss".to_owned(), MUTED),
        }
    };

    for (label, mut txt, mut col) in &mut header.labels {
        match label {
            HudLabel::MatchValue => {
                if txt.0 != match_shown {
                    txt.0 = match_shown.clone();
                }
            }
            HudLabel::MatchStatus => {
                if txt.0 != match_status {
                    txt.0 = match_status.clone();
                }
                col.set_if_neq(TextColor(
                    if !map.ready() || map.failed() || search.error.is_some() {
                        STATUS_WARN
                    } else {
                        MUTED
                    },
                ));
            }
            HudLabel::FpsValue => {
                if txt.0 != fps_shown {
                    txt.0 = fps_shown.clone();
                }
            }
            HudLabel::FpsStatus => {
                if txt.0 != fps_status {
                    txt.0 = fps_status.clone();
                }
            }
            HudLabel::CadenceStatus => {
                if txt.0 != cadence_status {
                    txt.0 = cadence_status.clone();
                }
            }
            HudLabel::RadarMode => {
                if txt.0 != radar_str {
                    txt.0 = radar_str.into();
                }
                col.set_if_neq(TextColor(radar_col));
            }
            HudLabel::Phone => {
                let s = if phone.enabled { "Phone ON" } else { "Phone" };
                if txt.0 != s {
                    txt.0 = s.into();
                }
                col.set_if_neq(TextColor(if phone.enabled { ON_AIR_BLUE } else { MUTED }));
            }
            HudLabel::DemoPause => {
                let s = if director.demo_paused { "Resume" } else { "Pause" };
                if txt.0 != s {
                    txt.0 = s.into();
                }
            }
            HudLabel::DemoSpeed => {
                let s = if director.demo_speed > 1.5 { "2x" } else { "1x" };
                if txt.0 != s {
                    txt.0 = s.into();
                }
                col.set_if_neq(TextColor(if director.demo_speed > 1.5 { ON_AIR_BLUE } else { MUTED }));
            }
            HudLabel::ToolsStatus => {
                if txt.0 != tools_status {
                    txt.0 = tools_status.clone();
                }
                col.set_if_neq(TextColor(tools_col));
            }
        }
    }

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
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    scrims: Query<
        'w,
        's,
        (&'static TileScrim, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    rings: Query<
        'w,
        's,
        (
            &'static TileCueRing,
            &'static mut Visibility,
            &'static mut Node,
            &'static mut BorderColor,
            &'static mut BackgroundColor,
        ),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    inner_glows: Query<
        'w,
        's,
        (&'static TileCueInnerGlow, &'static mut Visibility, &'static mut BorderColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    tracks: Query<
        'w,
        's,
        (&'static TileTimerTrack, &'static mut Visibility),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    bars: Query<
        'w,
        's,
        (&'static TileTimerBar, &'static mut Node, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    on_air: Query<
        'w,
        's,
        (&'static TileOnAir, &'static mut Visibility),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    cue_badges: Query<
        'w,
        's,
        (&'static TileCueBadge, &'static mut Visibility, &'static mut BackgroundColor),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileSecondaryDot>,
            Without<HeroCaption>,
        ),
    >,
    cue_texts: Query<'w, 's, (&'static TileCueText, &'static mut Text), Without<HeroName>>,
    sec_dots: Query<
        'w,
        's,
        (&'static TileSecondaryDot, &'static mut Visibility),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<HeroCaption>,
        ),
    >,
    captions: Query<
        'w,
        's,
        (&'static HeroCaption, &'static mut Visibility),
        (
            Without<TileFrame>,
            Without<TileScrim>,
            Without<TileCueRing>,
            Without<TileCueInnerGlow>,
            Without<TileTimerTrack>,
            Without<TileTimerBar>,
            Without<TileOnAir>,
            Without<TileCueBadge>,
            Without<TileSecondaryDot>,
        ),
    >,
    heroes: Query<'w, 's, (&'static HeroName, &'static mut Text), Without<TileCueText>>,
}

pub(super) fn refresh_tiles(
    time: Res<Time>,
    director: Res<Director>,
    bridge: Option<Res<DeadlockBridge>>,
    radar: Res<RadarState>,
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

    // One-shot peripheral arrival bloom (360ms on Prime, 240ms on HeadsUp; zero blinking!)
    let cue_key = primary.map(|c| (c.slot, c.phase));
    if cue_key != anim.last_cue_key {
        if let Some((_, phase)) = cue_key {
            match phase {
                CuePhase::Prime => anim.bloom_timer = 0.36,
                CuePhase::HeadsUp => anim.bloom_timer = 0.24,
                CuePhase::Active => {}
            }
        }
        anim.last_cue_key = cue_key;
    }
    if anim.bloom_timer > 0.0 {
        anim.bloom_timer = (anim.bloom_timer - dt).max(0.0);
    }
    let bloom_t = (anim.bloom_timer / 0.36).clamp(0.0, 1.0);
    let bloom_ease = bloom_t * bloom_t;

    // True Broadcast Spotlight dimming so peripheral vision locks onto the active cue in <0.1s.
    let bg_dim = match primary.map(|c| c.phase) {
        None => 0.0,
        Some(CuePhase::HeadsUp) => 0.34,
        Some(CuePhase::Prime | CuePhase::Active) => 0.58,
    };

    let alpha_step = 1.0 - (-dt / 0.11).exp();
    for slot in 0..SLOT_COUNT {
        let player = director.timeline.shown[slot].as_ref();
        let is_live = live_slot == Some(slot);
        let is_cue = primary.is_some_and(|c| c.slot == slot);
        let target = if let Some(p) = player {
            if !p.alive() {
                0.56
            } else if is_cue || is_live {
                0.0
            } else {
                bg_dim
            }
        } else {
            0.0
        };
        let next = anim.scrim_alpha[slot] + (target - anim.scrim_alpha[slot]) * alpha_step;
        anim.scrim_alpha[slot] = if (next - target).abs() < 0.004 { target } else { next };
    }

    for (TileScrim(slot), mut bg) in &mut q.scrims {
        bg.set_if_neq(BackgroundColor(Color::srgba(
            0.025,
            0.03,
            0.04,
            anim.scrim_alpha[*slot],
        )));
    }

    for (TileFrame(slot), mut border) in &mut q.frames {
        let is_live = live_slot == Some(*slot);
        let is_sec = secondary == Some(*slot);
        let color = if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let base = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else {
                CUE_PRIME
            };
            if bloom_ease > 0.01 {
                base.mix(&CUE_BLOOM, bloom_ease * 0.85)
            } else {
                base
            }
        } else if is_live {
            ON_AIR_BLUE
        } else if is_sec {
            CUE_SECONDARY
        } else {
            EDGE
        };
        border.set_if_neq(BorderColor::all(color));
    }

    for (TileCueRing(slot), mut vis, mut node, mut border, mut bg) in &mut q.rings {
        let is_live = live_slot == Some(*slot);
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            vis.set_if_neq(Visibility::Inherited);
            let (thick, base, flash_alpha) = if cue.phase == CuePhase::HeadsUp {
                (4.0, CUE_AMBER, bloom_ease * 0.12)
            } else {
                (6.0, CUE_PRIME, bloom_ease * 0.24)
            };
            let desired_border = UiRect::all(px(thick));
            if node.border != desired_border {
                node.border = desired_border;
            }
            let ring_col = if bloom_ease > 0.01 {
                base.mix(&CUE_BLOOM, bloom_ease * 0.90)
            } else {
                base
            };
            border.set_if_neq(BorderColor::all(ring_col));
            let tint = if flash_alpha > 0.005 {
                Color::srgba(1.0, 0.92, 0.55, flash_alpha)
            } else {
                Color::NONE
            };
            bg.set_if_neq(BackgroundColor(tint));
        } else if is_live && director.timeline.shown[*slot].is_some() {
            vis.set_if_neq(Visibility::Inherited);
            let desired_border = UiRect::all(px(3.0));
            if node.border != desired_border {
                node.border = desired_border;
            }
            border.set_if_neq(BorderColor::all(ON_AIR_BLUE));
            bg.set_if_neq(BackgroundColor(Color::NONE));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    for (TileCueInnerGlow(slot), mut vis, mut border) in &mut q.inner_glows {
        if let Some(cue) = primary.filter(|c| c.slot == *slot && c.phase != CuePhase::HeadsUp) {
            vis.set_if_neq(Visibility::Inherited);
            let col = if bloom_ease > 0.01 {
                CUE_GLOW_INNER.mix(&CUE_BLOOM, bloom_ease * 0.65)
            } else if cue.phase == CuePhase::Prime {
                CUE_GLOW_INNER
            } else {
                CUE_GLOW_INNER.with_alpha(0.45)
            };
            border.set_if_neq(BorderColor::all(col));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }

    for (TileTimerTrack(slot), mut vis) in &mut q.tracks {
        let show = primary.is_some_and(|c| c.slot == *slot);
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    for (TileTimerBar(slot), mut node, mut bg) in &mut q.bars {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let w = percent((cue.progress.clamp(0.0, 1.0) * 100.0).max(2.0));
            if node.width != w {
                node.width = w;
            }
            let col = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else if bloom_ease > 0.01 {
                CUE_PRIME.mix(&CUE_BLOOM, bloom_ease * 0.70)
            } else {
                CUE_PRIME
            };
            bg.set_if_neq(BackgroundColor(col));
        }
    }

    for (TileOnAir(slot), mut vis) in &mut q.on_air {
        let show = live_slot == Some(*slot) && director.timeline.shown[*slot].is_some();
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }

    for (TileCueBadge(slot), mut vis, mut bg) in &mut q.cue_badges {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            vis.set_if_neq(Visibility::Inherited);
            let col = if cue.phase == CuePhase::HeadsUp {
                CUE_AMBER
            } else if bloom_ease > 0.01 {
                CUE_PRIME.mix(&CUE_BLOOM, bloom_ease * 0.65)
            } else {
                CUE_PRIME
            };
            bg.set_if_neq(BackgroundColor(col));
        } else {
            vis.set_if_neq(Visibility::Hidden);
        }
    }
    for (TileCueText(slot), mut txt) in &mut q.cue_texts {
        if let Some(cue) = primary.filter(|c| c.slot == *slot) {
            let label = if cue.phase == CuePhase::HeadsUp {
                cue.kind.label()
            } else {
                cue.kind.prime_label()
            };
            if txt.0 != label {
                txt.0 = label.into();
            }
        }
    }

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

    for (HeroCaption(slot), mut vis) in &mut q.captions {
        let show = director.timeline.shown[*slot].is_some();
        vis.set_if_neq(if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    for (HeroName(slot), mut txt) in &mut q.heroes {
        let name = director.timeline.shown[*slot]
            .as_ref()
            .map_or("", |p| director.hero_name(p));
        if txt.0 != name {
            txt.0 = name.to_owned();
        }
    }
}
