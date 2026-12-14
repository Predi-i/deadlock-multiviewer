//! B+001 test-only join of actual Lash wire phase, sealed native frame, and one use.
use super::*;
use crate::{
    ingest::source2::{FrameSink, MatchVisitor, entities::unsigned},
    match_state::{
        EffectKind,
        animation::{AbilityMotion, AbilityPhase},
    },
};
use haste::{entities::fkey_from_path, fxhash};
use std::sync::{Arc, Mutex};

const SOURCE: &str = "141230379.dem";
const BYTES: u64 = 12 * 1024 * 1024;
const THROUGH: i32 = 2351;
const SAMPLES: [i32; 4] = [2323, 2333, 2340, 2350];
const PAWN_ID: Actor = Actor {
    edict: 79,
    full_serial: 651,
};
const ABILITY_ID: Actor = Actor {
    edict: 2879,
    full_serial: 609,
};
const PAWN_WIRE: u32 = 10_666_063;
const ABILITY_WIRE: u32 = 0x984b3f;
const TOKEN: u32 = 3_561_817_145;
const KEY: &str = "citadel_ability_lash_down_strike";
const CLASS: u64 = fxhash::hash_bytes(b"CCitadel_Ability_LashDownStrike");
const OWNER: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const SLOT: u64 = fkey_from_path(&["m_eAbilitySlot"]);
const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
const CRASH: u64 = fkey_from_path(&["m_bIsCrashingDown"]);
const WINDUP: u64 = fkey_from_path(&["m_bInCastDelay"]);
const DONE: u64 = fkey_from_path(&["m_flCastCompletedTime"]);

#[derive(Debug)]
struct WireRow {
    tick: i32,
    net: u32,
    crash: bool,
    delay: bool,
    completed: f32,
}

#[derive(Debug)]
struct FrameRow {
    tick: i32,
    motion: Option<AbilityMotion>,
    uses: Vec<EffectKind>,
    own_ultimate: bool,
}

struct Probe {
    native: MatchVisitor,
    stamp: Stamp,
    previous_tick: Option<i32>,
    strictly_sealed: bool,
    rows: Vec<WireRow>,
    uses: Vec<Stamp>,
}

impl Probe {
    fn sample(&mut self, ctx: &Context, tick: i32) -> Result<()> {
        let p = pawn_at(ctx, PAWN_ID.edict);
        let a = entity_at(ctx, ABILITY_ID.edict).context("Lash ability missing at sealed tick")?;
        ensure!(
            owner_is(PAWN_ID, p, Some(PAWN_WIRE))
                && owner_is(ABILITY_ID, Some(Actor::read(a)), Some(ABILITY_WIRE))
                && a.serializer_name_heq(CLASS)
                && unsigned(a, OWNER) == Some(PAWN_WIRE)
                && unsigned(a, SLOT) == Some(0)
                && unsigned(a, SUBCLASS) == Some(TOKEN)
                && !self.native.outside_pvs.contains(&PAWN_ID.edict)
                && !self.native.outside_pvs.contains(&ABILITY_ID.edict),
            "Lash recorded owner/ability/slot not current at {tick}"
        );
        let net = self.native.net_tick.context("no recorded NET tick")?;
        ensure!(
            self.native.net_source_tick == Some(tick) && ctx.tick_interval() == 1. / 64.,
            "Lash NET tick source/rate changed"
        );
        self.rows.push(WireRow {
            tick,
            net,
            crash: a
                .get_value(&CRASH)
                .context("absent or non-bool crash flag")?,
            delay: a
                .get_value(&WINDUP)
                .context("absent or non-bool cast delay")?,
            completed: a.get_value(&DONE).context("absent or non-f32 cast time")?,
        });
        Ok(())
    }
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, ctx: &Context, h: &CmdHeader, data: &[u8]) -> Result<()> {
        self.stamp.command += 1;
        if let Some(tick) = self.previous_tick {
            ensure!(h.tick >= tick, "out-of-order Lash replay command");
            if h.tick > tick && SAMPLES.contains(&tick) {
                self.sample(ctx, tick)?;
            }
        }
        if h.tick > THROUGH && self.previous_tick == Some(THROUGH) {
            self.strictly_sealed = true;
        }
        self.previous_tick = Some(h.tick);
        self.stamp.tick = h.tick;
        self.stamp.message = 0;
        self.native.on_cmd(ctx, h, data)
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, e: &Entity) -> Result<()> {
        self.native.on_entity(ctx, delta, e)
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.native.on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        self.stamp.message += 1;
        if (SAMPLES[0]..=THROUGH).contains(&self.stamp.tick) && kind == IMPORTANT_ABILITY_USED {
            let p = ImportantAbilityUsed::decode(data)?;
            if p.ability_name.as_deref() == Some(KEY) {
                ensure!(
                    p.caster == Some(PAWN_WIRE)
                        && p.player == Some(PAWN_WIRE)
                        && pawn_at(ctx, PAWN_ID.edict) == Some(PAWN_ID),
                    "recorded Ground Strike did not match the same full pawn"
                );
                ensure!(
                    self.uses.len() < 3,
                    "unexpected Ground Strike repeats in sealed window"
                );
                self.uses.push(self.stamp);
            }
        }
        self.native.on_packet(ctx, kind, data)
    }
}

#[test]
#[ignore = "mounted 141230379; strict 12 MiB prefix through 2351, no skipped missing state"]
fn recorded_lash_crash_moves_phase_without_an_extra_cast() -> Result<()> {
    let path = deadlock_replay(SOURCE).context("missing exact Lash replay")?;
    let file = File::open(path)?;
    assert_eq!(file.metadata()?.len(), 457_844_934);
    let stream = DemoFile::start_reading(BufReader::new(PrefixFile {
        file,
        pos: 0,
        end: BYTES,
    }))?;
    let rows = Arc::new(Mutex::new(Vec::new()));
    let output = Arc::clone(&rows);
    let mut p = Probe {
        native: MatchVisitor::new(FrameSink::Inspect {
            through: THROUGH,
            inspect: Box::new(move |f| {
                if (SAMPLES[0]..=THROUGH).contains(&f.tick) {
                    let pawn = f.players.iter().find(|p| {
                        p.pawn_handle == Some(PAWN_WIRE)
                            && p.pawn_serial == Some(PAWN_ID.full_serial)
                    });
                    let uses = f
                        .effects
                        .iter()
                        .filter(|e| e.ability_name.as_deref() == Some(KEY))
                        .map(|e| {
                            assert_eq!(e.tick, f.tick);
                            assert_eq!(
                                e.slot,
                                Some(pawn.expect("Lash use without full pawn").slot)
                            );
                            e.kind
                        })
                        .collect();
                    output.lock().unwrap().push(FrameRow {
                        tick: f.tick,
                        motion: pawn.and_then(|p| p.animation.abilities[0]),
                        uses,
                        own_ultimate: f.effects.iter().any(|e| {
                            e.kind == EffectKind::Ultimate
                                && pawn.is_some_and(|p| e.slot == Some(p.slot))
                        }),
                    });
                }
                true
            }),
        }),
        stamp: Stamp::default(),
        previous_tick: None,
        strictly_sealed: false,
        rows: Vec::new(),
        uses: Vec::new(),
    };
    let err = Parser::from_stream_with_visitor(stream, &mut p)?
        .run_to_end()
        .expect_err("Lash byte-budget EOF is not a seal");
    ensure!(
        p.strictly_sealed && err.is::<InspectionComplete>(),
        "unsealed Lash prefix: {err:#}"
    );
    let rendered = rows.lock().unwrap();
    let motion = |tick| {
        rendered
            .iter()
            .find(|r| r.tick == tick)
            .and_then(|r| r.motion)
            .expect("sealed native Lash motion sample missing")
    };
    eprintln!(
        "[B001_LASH] {SOURCE} cap={BYTES} boundary={} pawn={PAWN_ID:?} ability={ABILITY_ID:?} \
         wire={:?} named_uses={:?} native_phases={:?}",
        p.stamp.command,
        p.rows,
        p.uses,
        SAMPLES.map(|tick| (tick, motion(tick)))
    );
    let expected = [
        (2323, false, true, 0., AbilityPhase::Windup),
        (2333, true, false, 142.75, AbilityPhase::Active),
        (2340, false, false, 142.75, AbilityPhase::Idle),
        (2350, false, false, 142.75, AbilityPhase::Idle),
    ];
    assert_eq!(p.rows.len(), expected.len());
    for (r, (tick, crash, delay, completed, phase)) in p.rows.iter().zip(expected) {
        assert_eq!(
            (r.tick, r.net, r.crash, r.delay, r.completed),
            (tick, (tick + 6803) as u32, crash, delay, completed)
        );
        let m = motion(tick);
        assert_eq!(
            (m.handle, m.serial, m.subclass, m.completed, m.phase),
            (
                ABILITY_WIRE,
                ABILITY_ID.full_serial,
                Some(TOKEN),
                completed,
                phase
            )
        );
    }
    assert_eq!(p.uses.iter().map(|u| u.tick).collect::<Vec<_>>(), [2333]);
    assert!(rendered.iter().map(|r| r.tick).eq(SAMPLES[0]..=THROUGH));
    for r in rendered.iter() {
        assert!(
            r.motion.is_some(),
            "watched Lash slot missing at {}",
            r.tick
        );
        assert!(
            !r.own_ultimate,
            "ordinary Ground Strike created an Ultimate"
        );
        let expected_uses: &[EffectKind] = if r.tick == 2333 {
            &[EffectKind::Ability]
        } else {
            &[]
        };
        assert_eq!(r.uses.as_slice(), expected_uses);
    }
    Ok(())
}
