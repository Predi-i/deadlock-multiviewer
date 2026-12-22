//! Opt-in offline evidence only. No planner, HUD, OBS or replay journal writes.
use super::{
    FrameSink, MatchVisitor,
    demo_window::{self, InspectionComplete, PawnId},
    entities::PAWN,
    events::{DAMAGE_MSG, HERO_KILLED_MSG},
};
use anyhow::{Context as _, Result, ensure};
use haste::{
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity},
    parser::{Context, Parser, Visitor},
    valveprotos::{common::EDemoCommands, deadlock::CCitadelUserMsgHeroKilled},
};
use prost::Message as _;
use std::{collections::HashSet, path::PathBuf};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Stamp {
    epoch: u64,
    tick: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Death {
    stamp: Stamp,
    victim: PawnId,
    /// Explicit scoreboard credit. Never an attacker or a suggested POV.
    credited: Option<PawnId>,
}

#[derive(Clone, Copy)]
struct AtImpact {
    victim: PawnId,
    credited: Option<PawnId>,
}

fn index(field: Option<i32>) -> Option<i32> {
    field.filter(|i| (1..16383).contains(i))
}

fn decode(
    kind: u32,
    data: &[u8],
    mut pawn: impl FnMut(i32) -> Option<PawnId>,
) -> Result<Option<AtImpact>> {
    if kind != HERO_KILLED_MSG {
        return Ok(None);
    }
    let raw = CCitadelUserMsgHeroKilled::decode(data)?;
    let Some(victim) = index(raw.entindex_victim).and_then(&mut pawn) else {
        return Ok(None);
    };
    Ok(Some(AtImpact {
        victim,
        credited: index(raw.entindex_scorer).and_then(pawn),
    }))
}

fn visible_pawn(ctx: &Context, visible: &HashSet<i32>, index: i32) -> Option<PawnId> {
    if !visible.contains(&index) {
        return None;
    }
    let entity = ctx.entities()?.get(&index)?;
    entity.serializer_name_heq(PAWN).then_some(PawnId {
        index,
        serial: entity.serial(),
    })
}

const MAX_DEATHS_PER_TICK: usize = 32;

#[derive(Default)]
struct DeathNotices {
    stamp: Option<Stamp>,
    last_seal: Option<Stamp>,
    pending: Vec<AtImpact>,
    overflow: bool,
}

impl DeathNotices {
    fn record(
        &mut self,
        stamp: Stamp,
        kind: u32,
        data: &[u8],
        pawn: impl FnMut(i32) -> Option<PawnId>,
    ) -> Result<()> {
        if stamp.tick <= 0
            || self.last_seal.is_some_and(|closed| stamp <= closed)
            || self.stamp.is_some_and(|pending| stamp < pending)
        {
            return Ok(());
        }
        let Some(death) = decode(kind, data, pawn)? else {
            return Ok(());
        };
        if self.stamp != Some(stamp) {
            self.pending.clear();
            self.overflow = false;
            self.stamp = Some(stamp);
        }
        // Conflicting duplicate credit becomes unknown; the victim's evidence
        // is not discarded if both packets agree on its full identity.
        if let Some(old) = self
            .pending
            .iter_mut()
            .find(|old| old.victim == death.victim)
        {
            if old.credited != death.credited {
                old.credited = None;
            }
        } else if self.pending.len() < MAX_DEATHS_PER_TICK {
            self.pending.push(death);
        } else {
            self.overflow = true;
        }
        Ok(())
    }

    fn departed(&mut self, index: i32) {
        self.pending.retain(|d| d.victim.index != index);
        for death in &mut self.pending {
            if death.credited.is_some_and(|c| c.index == index) {
                death.credited = None;
            }
        }
    }

    fn seal(&mut self, stamp: Stamp, mut pawn: impl FnMut(i32) -> Option<PawnId>) -> Vec<Death> {
        if self.last_seal.is_some_and(|closed| stamp <= closed)
            || self.stamp.is_some_and(|pending| stamp < pending)
        {
            return Vec::new();
        }
        self.last_seal = Some(stamp);
        let same_tick = self.stamp.take() == Some(stamp);
        let overflow = std::mem::take(&mut self.overflow);
        if !same_tick || overflow {
            self.pending.clear();
            return Vec::new();
        }
        self.pending
            .drain(..)
            .filter_map(|death| {
                (pawn(death.victim.index) == Some(death.victim)).then(|| Death {
                    stamp,
                    victim: death.victim,
                    credited: death.credited.filter(|c| pawn(c.index) == Some(*c)),
                })
            })
            .collect()
    }
}

const TARGET: Stamp = Stamp {
    epoch: 1,
    tick: 21193,
};
const BASELINE: i32 = 19200;
const THROUGH: i32 = 21194;

fn pawn(index: i32, serial: u32) -> PawnId {
    PawnId { index, serial }
}

fn fixture(victim: i32, direct: i32, scorer: Option<i32>) -> Vec<u8> {
    CCitadelUserMsgHeroKilled {
        entindex_victim: Some(victim),
        entindex_inflictor: Some(direct),
        entindex_attacker: Some(direct),
        entindex_scorer: scorer,
        entindex_assisters: vec![79],
        ..Default::default()
    }
    .encode_to_vec()
}

fn visible(index: i32) -> Option<PawnId> {
    match index {
        104 => Some(pawn(104, 7)),
        80 => Some(pawn(80, 8)),
        98 => Some(pawn(98, 9)),
        _ => None,
    }
}

#[test]
fn explicit_credit_is_separate_and_repeats_are_not_extra_deaths() -> Result<()> {
    let mut tracker = DeathNotices::default();
    let raw = fixture(104, 1797, Some(80));
    let decoded = CCitadelUserMsgHeroKilled::decode(raw.as_slice())?;
    assert_eq!(
        (decoded.entindex_attacker, decoded.entindex_scorer),
        (Some(1797), Some(80))
    );
    tracker.record(TARGET, HERO_KILLED_MSG, &raw, visible)?;
    tracker.record(TARGET, HERO_KILLED_MSG, &raw, visible)?;
    // Direct pawn case and independent victim on the same tick.
    tracker.record(TARGET, HERO_KILLED_MSG, &fixture(98, 80, Some(80)), visible)?;
    let expected = [104, 98].map(|victim| Death {
        stamp: TARGET,
        victim: visible(victim).unwrap(),
        credited: visible(80),
    });
    assert_eq!(tracker.seal(TARGET, visible), expected);
    tracker.record(TARGET, HERO_KILLED_MSG, &raw, visible)?;
    assert!(tracker.seal(TARGET, visible).is_empty());
    Ok(())
}

#[test]
fn death_notices_require_full_victim_generation_and_current_epoch() -> Result<()> {
    let raw = fixture(104, 1797, Some(80));
    let mut tracker = DeathNotices::default();
    tracker.record(TARGET, HERO_KILLED_MSG, &raw, visible)?;
    assert!(
        tracker
            .seal(TARGET, |i| visible(i).map(|p| pawn(i, p.serial + 1024)))
            .is_empty()
    );
    let next = Stamp { epoch: 2, ..TARGET };
    tracker.record(next, HERO_KILLED_MSG, &raw, visible)?;
    assert!(
        tracker
            .seal(Stamp { epoch: 3, ..TARGET }, visible)
            .is_empty()
    );
    tracker.record(next, HERO_KILLED_MSG, &raw, visible)?;
    assert!(tracker.seal(next, visible).is_empty());

    let latest = Stamp { epoch: 4, ..TARGET };
    tracker.record(latest, HERO_KILLED_MSG, &raw, visible)?;
    tracker.departed(104);
    assert!(
        tracker.seal(latest, visible).is_empty(),
        "PVS leave cancels pending victim"
    );
    Ok(())
}

#[test]
fn missing_reused_or_conflicting_credit_never_replaces_the_attacker() -> Result<()> {
    for case in 0..5 {
        let mut tracker = DeathNotices::default();
        let scorer = [None, Some(16383), Some(80), Some(80), Some(80)][case];
        tracker.record(
            TARGET,
            HERO_KILLED_MSG,
            &fixture(104, 1797, scorer),
            visible,
        )?;
        if case == 3 {
            tracker.record(
                TARGET,
                HERO_KILLED_MSG,
                &fixture(104, 1797, Some(98)),
                visible,
            )?;
        } else if case == 4 {
            tracker.departed(80);
        }
        let death = tracker.seal(TARGET, |i| {
            if i == 80 && case == 2 {
                Some(pawn(i, 1032))
            } else {
                visible(i)
            }
        });
        assert_eq!(
            death,
            [Death {
                stamp: TARGET,
                victim: visible(104).unwrap(),
                credited: None
            }]
        );
    }
    Ok(())
}

#[test]
fn no_death_from_health_effects_or_malformed_or_ambiguous_victim() -> Result<()> {
    let mut tracker = DeathNotices::default();
    tracker.record(TARGET, DAMAGE_MSG, &fixture(104, 1797, Some(80)), visible)?;
    tracker.record(
        TARGET,
        HERO_KILLED_MSG,
        &fixture(1797, 80, Some(80)),
        visible,
    )?;
    assert!(
        tracker
            .record(TARGET, HERO_KILLED_MSG, &[8, 128], visible)
            .is_err()
    );
    assert!(tracker.seal(TARGET, visible).is_empty());
    Ok(())
}

struct RecordedWitness {
    visit: MatchVisitor,
    tracker: DeathNotices,
    full_baseline: bool,
    sealed: bool,
    rows: Vec<(Option<i32>, Option<i32>, Option<i32>)>,
    at_impact: Option<PawnId>,
    at_seal: Option<PawnId>,
    credit_at_impact: Option<PawnId>,
    credit_at_seal: Option<PawnId>,
    departed_after_packet: HashSet<i32>,
    marks: Vec<Death>,
}

impl Visitor for &mut RecordedWitness {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.full_baseline |= header.tick == BASELINE && header.cmd == EDemoCommands::DemFullPacket;
        let prior = self.visit.last_tick;
        let result = self.visit.on_cmd(ctx, header, data);
        // The production tick boundary has published the Frame, but Haste has
        // not applied the next command body; ctx still describes the sealed tick.
        if prior != Some(TARGET.tick) && self.visit.last_tick == Some(TARGET.tick) {
            self.sealed = true;
            let visible = &self.visit.visible_pawns;
            self.at_seal = visible_pawn(ctx, visible, 104);
            self.credit_at_seal = visible_pawn(ctx, visible, 80);
            self.marks = self.tracker.seal(TARGET, |i| visible_pawn(ctx, visible, i));
        }
        result
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if ctx.tick() == TARGET.tick
            && (delta == DeltaHeader::DELETE || delta == DeltaHeader::CREATE)
        {
            if !self.rows.is_empty() {
                self.departed_after_packet.insert(entity.index());
            }
            self.tracker.departed(entity.index());
        }
        self.visit.on_entity(ctx, delta, entity)
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        if ctx.tick() == TARGET.tick {
            if !self.rows.is_empty() {
                self.departed_after_packet.insert(index);
            }
            self.tracker.departed(index);
        }
        self.visit.on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if ctx.tick() == TARGET.tick && kind == HERO_KILLED_MSG {
            let raw = CCitadelUserMsgHeroKilled::decode(data)?;
            self.rows.push((
                raw.entindex_victim,
                raw.entindex_attacker,
                raw.entindex_scorer,
            ));
            let visible = &self.visit.visible_pawns;
            if raw.entindex_victim == Some(104) {
                self.at_impact = visible_pawn(ctx, visible, 104);
                self.credit_at_impact = visible_pawn(ctx, visible, 80);
                ensure!(
                    demo_window::packet_at_impact(ctx, kind, data, visible)?.is_none(),
                    "direct legacy path unexpectedly found two eligible pawns"
                );
            }
            self.tracker
                .record(TARGET, kind, data, |i| visible_pawn(ctx, visible, i))?;
        }
        self.visit.on_packet(ctx, kind, data)
    }
}

#[test]
#[ignore = "CPU-only witness, one verified seek snapshot and 1994 ordered DEM ticks"]
fn recorded_nonpawn_fatal_source_death_notice_at_exact_seal() -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("DM_DEATH_WITNESS_DEM")
            .context("provide hash-verified 155691241.verified.dem")?,
    );
    ensure!(
        path.file_name().and_then(|n| n.to_str()) == Some("155691241.verified.dem")
            && path.metadata()?.len() == 223_762_136,
        "wrong local fixture"
    );
    let mut witness = RecordedWitness {
        visit: MatchVisitor::new(FrameSink::Inspect {
            through: THROUGH,
            inspect: Box::new(|_| true),
        }),
        tracker: DeathNotices::default(),
        full_baseline: false,
        sealed: false,
        rows: Vec::new(),
        at_impact: None,
        at_seal: None,
        credit_at_impact: None,
        credit_at_seal: None,
        departed_after_packet: HashSet::new(),
        marks: Vec::new(),
    };
    {
        let mut parser =
            Parser::from_stream_with_visitor(demo_window::open_demo(&path)?, &mut witness)?;
        parser.run_to_tick(BASELINE)?;
        ensure!(
            parser.context().tick() == BASELINE && parser.context().entities().is_some(),
            "did not mount the declared FullPacket"
        );
        match parser.run_to_end() {
            Err(err) if err.is::<InspectionComplete>() => {}
            other => {
                other?;
                anyhow::bail!("missing the declared stop boundary");
            }
        }
    }
    ensure!(
        witness.full_baseline && witness.sealed && witness.visit.last_tick == Some(THROUGH),
        "checkpoint did not seal the declared tick range"
    );
    assert_eq!(
        witness.rows,
        [(Some(104), Some(1797), Some(80))],
        "exact raw message"
    );
    let expect_death = witness.at_impact.is_some_and(|p| {
        Some(p) == witness.at_seal && !witness.departed_after_packet.contains(&104)
    });
    assert_eq!(witness.marks.len(), usize::from(expect_death));
    if let Some(mark) = witness.marks.first() {
        assert_eq!((mark.stamp, Some(mark.victim)), (TARGET, witness.at_impact));
        assert_eq!(Some(mark.victim), witness.at_seal);
        assert_eq!(
            mark.credited,
            witness.credit_at_impact.filter(|p| {
                Some(*p) == witness.credit_at_seal && !witness.departed_after_packet.contains(&80)
            })
        );
        println!("DEATH_WITNESS CONFIRMED {mark:?}; direct_pair=false");
    } else {
        println!(
            "DEATH_WITNESS UNKNOWN: raw={} sealed={}, impact_pawn={:?}, sealed_pawn={:?}; direct_pair=false",
            witness.rows.len(),
            witness.sealed,
            witness.at_impact,
            witness.at_seal
        );
    }
    Ok(())
}
