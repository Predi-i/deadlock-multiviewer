//! Quiet, present-time context. These labels do not request, trigger or predict a cut.
use super::*;
use crate::dlns::{Scene, SceneContext, StatsReply};
use std::fmt::Write;

const SLOTS: u16 = (1 << crate::SLOT_COUNT) - 1;
const TEAM_A: u16 = (1 << (crate::SLOT_COUNT / 2)) - 1;

// Occupy unused space alongside the two team headings. A new flex row here
// would cross the 2x3 / 3x2 grid threshold at common small monitor sizes.
pub(super) fn spawn(bank: &mut ChildSpawnerCommands, font: &TextFont, first: bool) {
    bank.spawn((
        Control::ScenePanel,
        FocusPolicy::Pass,
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            top: px(0),
            left: px(112),
            right: px(0),
            height: px(24),
            padding: UiRect::horizontal(px(3)),
            border: UiRect::left(px(1)),
            align_items: AlignItems::Center,
            column_gap: px(4),
            overflow: Overflow::clip(),
            ..default()
        },
        BorderColor::all(EDGE),
    ))
    .with_children(|row| {
        if first {
            row.spawn((FocusPolicy::Pass, Label::Current, text("", font, 14., TEXT)));
        } else {
            other_and_stats(row, font);
        }
    });
}

// The manual check has a reserved hit target; hiding it during a cue never
// moves the other contacts or changes camera sizes. It is not a take button.
fn other_and_stats(row: &mut ChildSpawnerCommands, font: &TextFont) {
    let details = || Node {
        display: Display::None,
        flex_grow: 1.,
        flex_basis: px(0),
        min_width: px(0),
        column_gap: px(4),
        align_items: AlignItems::Center,
        overflow: Overflow::clip(),
        ..default()
    };
    row.spawn((Control::OtherPanel, FocusPolicy::Pass, details()))
        .with_children(|parts| {
            // Always explicit history. Fixed 24 px; the addresses never
            // shift when a third name or an estimate appears.
            parts.spawn((
                FocusPolicy::Pass,
                text("Past\nhits", font, 12., MUTED),
                bevy::text::LineHeight::Px(12.),
            ));
            for index in 0..2 {
                let mut lane = details();
                lane.display = Display::Flex;
                parts
                    .spawn((FocusPolicy::Pass, lane))
                    .with_children(|part| {
                        part.spawn((
                            FocusPolicy::Pass,
                            Label::Other(index),
                            text("", font, 14., TEXT),
                        ));
                    });
            }
        });
    row.spawn((Control::StatsMessage, FocusPolicy::Pass, details()))
        .with_children(|part| {
            part.spawn((FocusPolicy::Pass, Label::Reply, text("", font, 15., TEXT)));
        });
    row.spawn((
        FocusPolicy::Pass,
        Node {
            width: px(66),
            height: px(24),
            flex_shrink: 0.,
            ..default()
        },
    ))
    .with_children(|slot| {
        let mut access = accesskit::Node::new(accesskit::Role::Button);
        access.set_label("Stats 5s?");
        access.set_description("Estimate pressure for a five-second stats graphic. No OBS action.");
        slot.spawn((
            Control::Stats,
            Interaction::None,
            FocusPolicy::Block,
            AccessibilityNode(access),
            Node {
                display: Display::None,
                width: percent(100),
                height: percent(100),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(3)),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BorderColor::all(INPUT_EDGE),
            BackgroundColor(FEED),
        ))
        .with_children(|button| {
            button.spawn((FocusPolicy::Pass, text("Stats 5s?", font, 14., TEXT)));
        });
    });
}

pub(super) fn estimate(reply: Option<StatsReply>) -> &'static str {
    match reply {
        Some(StatsReply::Low) => "Low pressure (estimate)",
        Some(StatsReply::Busy) => "Busy (estimate)",
        Some(StatsReply::Unknown) => "Estimate unavailable",
        None => "",
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Observed {
    pub selected: Option<f32>,
    pub tower: Option<u8>,
    pub approach: Option<usize>,
}

#[derive(Default)]
pub(super) struct Lines {
    pub narrow: bool,
    pub current: String,
    pub other: [String; 2],
    previous: Option<(usize, i32)>,
    last_hit: Option<i32>,
    past: [Option<Past>; 2],
}

pub(in crate::operator) fn recent(s: &Scene, tick: i32, available: u16) -> bool {
    // At most the causal 1 s history + one incomplete 4 Hz display bin.
    s.slot < crate::SLOT_COUNT
        && available & (1 << s.slot) != 0
        && s.visible & (1 << s.slot) != 0
        && s.participants & !SLOTS == 0
        && s.participants & !(s.visible & available) == 0
        && s.participants & TEAM_A != 0
        && s.participants & (SLOTS ^ TEAM_A) != 0
        && (0..80).contains(&tick.saturating_sub(s.last_seen_tick))
}

// A mask is the union of opposing player pairs measured in this view.
// With two or three participants the edges are implied. With more, a
// 2-v-2 can be disjoint, so only report the group size. # is a camera;
// P identifies a player, never a keyboard shortcut or damage direction.
fn contact(line: &mut String, mask: u16, narrow: bool) {
    let count = mask.count_ones();
    let sides = ((mask & TEAM_A).count_ones(), (mask & (SLOTS ^ TEAM_A)).count_ones());
    if mask & !SLOTS != 0 || !matches!(sides, (1, 1) | (1, 2) | (2, 1)) {
        let _ = write!(line, "{count} players");
        return;
    }
    for (i, team) in [mask & TEAM_A, mask & (SLOTS ^ TEAM_A)]
        .into_iter()
        .enumerate()
    {
        if i != 0 {
            line.push_str(if narrow { "v" } else { " vs " });
        }
        let _ = write!(line, "P{}", team.trailing_zeros() + 1);
        if team.count_ones() == 2 {
            line.push_str(if narrow { "," } else { "+P" });
            let _ = write!(line, "{}", u16::BITS - team.leading_zeros());
        }
    }
}

// A confirmed pair can be the remainder of an immediately preceding
// three-player exchange. Remember the identity only in this same lane,
// through at most three more 4 Hz snapshots. No new camera or cue is held.
#[derive(Clone, Copy)]
struct Past {
    scene: Scene,
    at: i32,
    last: i32,
}

fn participants(
    memory: &mut Option<Past>,
    scene: Scene,
    tick: i32,
    available: u16,
    occupied: u16,
) -> u16 {
    // The sample lattice is aligned to the scene onset, not to an arbitrary
    // file tick. Repeated renders of one sample must not extend its history.
    let previous = memory.take();
    let raw = scene.participants;
    let Some(span) = tick.checked_sub(scene.since_tick).filter(|&n| n >= 0) else {
        return raw;
    };
    let base = tick - span % 16;
    if scene.id == 0 || !(0..=64).contains(&base.saturating_sub(scene.last_seen_tick)) {
        return raw;
    }
    if raw.count_ones() == 3 {
        *memory = Some(Past {
            scene,
            at: base,
            last: base,
        });
        return raw;
    }
    let Some(mut past) = previous.filter(|p| {
        let trio = p.scene.participants;
        raw.count_ones() == 2
            && p.scene.id == scene.id
            && p.scene.slot == scene.slot
            && p.scene.since_tick == scene.since_tick
            && raw & trio == raw
            && trio & !scene.visible == 0
            && trio & !available == 0
            && trio & occupied == 0
            && matches!(base.checked_sub(p.last), Some(0 | 16))
            // Original hits were in [at - 64, at]. Even during the final
            // partial snapshot, their age is strictly less than two seconds.
            && (0..64).contains(&tick.saturating_sub(p.at))
    }) else {
        return raw;
    };
    past.last = base;
    *memory = Some(past);
    past.scene.participants
}

impl Lines {
    pub fn clear(&mut self) {
        self.current.clear();
        for line in &mut self.other {
            line.clear();
            line.push('-');
        }
        self.previous = None;
        self.last_hit = None;
        self.past.fill(None);
    }

    pub fn update(&mut self, director: &Director, desk: &Desk) {
        // The roster validates the two banks against the player teams.
        // Ingestion accepts only identified, direct cross-team player hits.
        // Without both facts a bit count cannot prove an opposing pair.
        let Some(tick) = director
            .timeline
            .last_tick
            .filter(|_| director.timeline.roster_valid)
        else {
            self.clear();
            return;
        };
        let available = (0..crate::SLOT_COUNT)
            .filter(|&slot| target(director, slot).is_some())
            .fold(0u16, |m, s| m | (1 << s));
        self.describe(
            tick,
            desk.program(),
            Observed {
                selected: desk.selected_secs(),
                tower: desk.tower(),
                approach: desk.recent_approach(),
            },
            desk.indication().phase,
            available,
            desk.context(),
        );
    }

    pub fn describe(
        &mut self,
        tick: i32,
        program: Option<usize>,
        Observed {
            selected,
            tower,
            approach,
        }: Observed,
        phase: Phase,
        available: u16,
        context: SceneContext,
    ) {
        // A short lookahead need not invalidate *current* evidence. Sync loss does.
        let current = context.current.filter(|s| {
            program == Some(s.slot)
                && s.slot < crate::SLOT_COUNT
                && (s.visible & available) & (1 << s.slot) != 0
                && (0..if s.participants == 0 { 16 } else { 80 })
                    .contains(&tick.saturating_sub(s.last_seen_tick))
                && matches!(
                    phase,
                    Phase::Monitoring
                        | Phase::Cooldown
                        | Phase::NoTarget
                        | Phase::ShortLead
                        | Phase::ShortWindow
                        | Phase::ClipEnd
                )
        });
        let Some(s) = current else {
            self.clear();
            self.current.push_str("No confirmed view");
            return;
        };
        let fresh = self.previous.is_some_and(|(slot, at)| {
            slot == s.slot && (0..=32).contains(&tick.saturating_sub(at))
        });
        if !fresh {
            self.last_hit = None;
            self.past.fill(None);
        }
        self.previous = Some((s.slot, tick));
        self.current.clear();
        let _ = write!(self.current, "SIM #{}", s.slot + 1);
        // Only a recent hit against a confirmed low lane Guardian. Do not
        // suggest a cut, announce the outcome or use the attacker's team.
        match tower {
            Some(2) => self.current.push_str("  |  HK Guardian hit"),
            Some(3) => self.current.push_str("  |  AM Guardian hit"),
            _ => {
                if let Some(t) = selected.filter(|t| t.is_finite() && (0.0..=9999.).contains(t)) {
                    let _ = write!(self.current, "  |  Selected {}s", t.floor() as u32);
                }
            }
        }
        let mut occupied = 0u16;
        if recent(&s, tick, available) {
            occupied = s.participants;
            self.last_hit = Some(s.last_seen_tick);
            self.current.push_str("  |  Hits: ");
            contact(&mut self.current, occupied, self.narrow);
        } else if let Some(age) = self
            .last_hit
            .map(|at| tick.saturating_sub(at))
            .filter(|age| (0..320).contains(age))
        {
            // Historical recovery after a glance at OBS. No actionable target.
            if age < 64 {
                self.current.push_str("  |  Contact <1s ago");
            } else {
                let _ = write!(self.current, "  |  Contact {}s ago", age / 64);
            }
        } else {
            let side = if s.slot < crate::SLOT_COUNT / 2 {
                TEAM_A
            } else {
                SLOTS ^ TEAM_A
            };
            let others = s.visible & available & !(1 << s.slot);
            // A recent approach describes the selected pair, not a future
            // exchange. Current hits and the five-second recap always win.
            let closing = approach.is_some_and(|other| {
                other < crate::SLOT_COUNT && (available & !side) & (1 << other) != 0
            });
            self.current.push_str(if closing {
                "  |  Just closed in"
            } else if others & !side != 0 {
                "  |  Opponent in view"
            } else if others != 0 {
                "  |  Ally in view"
            } else {
                "  |  Solo view"
            });
        }
        for (lane, (line, scene)) in self.other.iter_mut().zip(context.alternatives).enumerate() {
            line.clear();
            if let Some(other) = scene.filter(|other| {
                other.slot != s.slot
                    && recent(other, tick, available)
                    && occupied & other.participants == 0
            }) {
                // Neither a current hit nor either other lane may lose a
                // participant to a historical label, regardless of iteration order.
                let peer = context.alternatives[1 - lane].map_or(0, |row| row.participants);
                let named = participants(
                    &mut self.past[lane],
                    other,
                    tick,
                    available,
                    occupied | peer,
                );
                occupied |= named;
                let _ = write!(line, "#{}", other.slot + 1);
                line.push_str(if self.narrow { " " } else { ": " });
                contact(line, named, self.narrow);
            } else {
                self.past[lane] = None;
                line.push('-');
            }
        }
    }
}
