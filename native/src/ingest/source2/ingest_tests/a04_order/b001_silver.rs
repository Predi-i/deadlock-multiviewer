//! Test-only B+001 acquisition seeded by A09 PM CREATE ticks, not cast inference.
use super::*;
use crate::{
    ingest::source2::{
        FrameSink, MatchVisitor,
        animation::pawn_animation,
        entities::{HANDLE, unsigned},
    },
    match_state::EffectKind,
};
use haste::{entities::fkey_from_path, fxhash};

const FIRST: i32 = 26_880;
const THROUGH: i32 = 28_152;
const CAP: u64 = 96 * 1024 * 1024;
const TICKS: [i32; 10] = [
    27_189, 27_190, 27_191, 27_232, 27_233, 27_256, 27_326, 28_149, 28_150, 28_151,
];
const VISUALS: [(i32, u64); 6] = [
    (27_190, 0x0d4e_c44e_8ee1_7552),
    (27_190, 0xce80_4b0f_ace9_0278),
    (27_233, 0xe2ba_4c42_a817_74b0),
    (27_256, 0x898b_059d_d4b6_9a9b),
    (27_326, 0xf7cf_d436_768e_a7d4),
    (28_150, 0xcbfb_6888_937d_79d8),
];
const KEYS: [(&str, u32, &str, usize); 4] = [
    (
        "ability_werewolf_frenzy",
        2_565_763_509,
        "CAbility_Werewolf_Frenzy",
        0,
    ),
    (
        "ability_werewolf_maulingleap",
        4_009_459_244,
        "CCitadel_Ability_Werewolf_MaulingLeap",
        1,
    ),
    (
        "ability_werewolf_cripplingslash",
        3_117_047_651,
        "CCitadel_Werewolf_CripplingSlash",
        2,
    ),
    (
        "ability_werewolf_transformation",
        515_791_019,
        "CCitadel_Werewolf_Transformation",
        3,
    ),
];
const VECTOR: u64 = fkey_from_path(&["m_CCitadelAbilityComponent", "m_vecAbilities"]);
const OWNER: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const CONTROLLER: u64 = fkey_from_path(&["m_hController"]);
const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
const SLOT: u64 = fkey_from_path(&["m_eAbilitySlot"]);
const ACTIVE: u64 = fkey_from_path(&["m_bIsTransformed"]);
const BACK: u64 = fkey_from_path(&["m_bIsTransformingBack"]);
const START: u64 = fkey_from_path(&["m_flWerewolfStartTime"]);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Subject {
    controller: Actor,
    pawn: Actor,
    form: Actor,
}

#[derive(Debug, Copy, Clone)]
struct State {
    who: Subject,
    active: Option<bool>,
    reverting: Option<bool>,
    start_seconds: Option<f32>,
    model: Option<u64>,
}

#[derive(Debug)]
struct Use {
    stamp: Stamp,
    key: &'static str,
    caster: Option<u32>,
    state: Option<State>,
    exact_ability: Option<Actor>,
    native: Option<EffectKind>,
}

struct Probe {
    native: MatchVisitor,
    stamp: Stamp,
    last_tick: Option<i32>,
    strictly_sealed: bool,
    states: Vec<(i32, State)>,
    uses: Vec<Use>,
    visuals: Vec<(Stamp, u32, u64, Option<u32>)>,
}

fn wire(actor: Actor) -> u32 {
    (actor.full_serial & 0x3ff) << 14 | actor.edict as u32
}

impl Probe {
    fn visible(&self, index: i32) -> bool {
        !self.native.outside_pvs.contains(&index)
    }

    fn state(&self, ctx: &Context, pawn_handle: u32) -> Option<State> {
        let pawn_id = entity_index(pawn_handle)?;
        let pawn_entity = entity_at(ctx, pawn_id)?;
        let pawn = pawn_at(ctx, pawn_id)?;
        if wire(pawn) != pawn_handle || !self.visible(pawn_id) {
            return None;
        }
        let mut controllers = self
            .native
            .controllers
            .iter()
            .copied()
            .filter(|&i| self.visible(i))
            .filter_map(|i| entity_at(ctx, i))
            .filter(|c| unsigned(c, HANDLE) == Some(pawn_handle))
            .map(Actor::read);
        let controller = controllers.next()?;
        if controllers.next().is_some()
            || unsigned(pawn_entity, CONTROLLER)
                .filter(|h| (0x4000..0x00ff_ffff).contains(h))
                .is_some_and(|h| h != wire(controller))
        {
            return None;
        }
        let mut forms = (0..unsigned(pawn_entity, VECTOR)?.min(128)).filter_map(|ordinal| {
            let hash = fxhash::add_u64_to_hash(VECTOR, fxhash::add_u64_to_hash(0, ordinal.into()));
            let h = unsigned(pawn_entity, hash)?;
            let index = entity_index(h).filter(|&i| self.visible(i))?;
            let a = entity_at(ctx, index)?;
            (wire(Actor::read(a)) == h
                && a.serializer_name_heq(fxhash::hash_bytes(KEYS[3].2.as_bytes()))
                && unsigned(a, OWNER) == Some(pawn_handle)
                && unsigned(a, SUBCLASS) == Some(KEYS[3].1))
            .then_some(a)
        });
        let form = forms.next()?;
        if forms.any(|a| Actor::read(a) != Actor::read(form)) {
            return None;
        }
        Some(State {
            who: Subject {
                controller,
                pawn,
                form: Actor::read(form),
            },
            active: form.get_value(&ACTIVE),
            reverting: form.get_value(&BACK),
            start_seconds: form.get_value::<f32>(&START).filter(|x| x.is_finite()),
            model: scene_model(pawn_entity),
        })
    }

    fn use_binding(
        &self,
        ctx: &Context,
        pawn_handle: u32,
        token: u32,
        class: &str,
        slot: usize,
    ) -> Option<Actor> {
        let entities = ctx.entities()?;
        let pawn = entities.get(&entity_index(pawn_handle)?)?;
        let sample = pawn_animation(entities, pawn, &self.native.ability_contacts, |i| {
            self.visible(i)
        });
        let m = sample.abilities[slot]?;
        let a = entities.get(&entity_index(m.handle)?)?;
        (m.subclass == Some(token)
            && a.serializer_name_heq(fxhash::hash_bytes(class.as_bytes()))
            && unsigned(a, OWNER) == Some(pawn_handle)
            && unsigned(a, SLOT) == Some(2 * slot as u32)
            && m.serial == a.serial())
        .then(|| Actor::read(a))
    }

    fn capture_boundary(&mut self, ctx: &Context, tick: i32) -> Result<()> {
        for &idx in &self.native.controllers {
            if let Some(h) = entity_at(ctx, idx).and_then(|e| unsigned(e, HANDLE))
                && let Some(s) = self.state(ctx, h)
            {
                ensure!(self.states.len() < 120, "bounded form snapshots");
                self.states.push((tick, s));
            }
        }
        Ok(())
    }
}

impl Visitor for &mut Probe {
    fn on_cmd(&mut self, ctx: &Context, h: &CmdHeader, data: &[u8]) -> Result<()> {
        self.stamp.command += 1;
        if let Some(tick) = self.last_tick {
            ensure!(h.tick >= tick, "out-of-order demo");
            if h.tick > tick && TICKS.contains(&tick) {
                self.capture_boundary(ctx, tick)?;
            }
        }
        if h.tick > THROUGH && self.last_tick == Some(THROUGH) {
            self.strictly_sealed = true;
        }
        self.last_tick = Some(h.tick);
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
        let prior = self.native.effects.len();
        self.native.on_packet(ctx, kind, data)?;
        if !(FIRST..=THROUGH).contains(&self.stamp.tick) {
            return Ok(());
        }
        if kind == PARTICLE_MANAGER && VISUALS.iter().any(|&(t, _)| t == self.stamp.tick) {
            let p = ParticleMessage::decode(data)?;
            if p.kind == 0
                && let (Some(index), Some(c)) = (p.index, p.create)
                && VISUALS.contains(&(self.stamp.tick, c.resource))
            {
                ensure!(self.visuals.len() < 24, "bounded exact originals");
                self.visuals.push((self.stamp, index, c.resource, c.owner));
            }
        }
        if kind == IMPORTANT_ABILITY_USED {
            let p = ImportantAbilityUsed::decode(data)?;
            if let Some(&(key, token, class, slot)) = KEYS
                .iter()
                .find(|&&(k, _, _, _)| p.ability_name.as_deref() == Some(k))
            {
                ensure!(self.uses.len() < 40, "bounded exact named-use packets");
                // Never promote a bare edict to a full handle, or use particle proximity.
                let caster = p.caster.filter(|h| (0x4000..0x00ff_ffff).contains(h));
                let state = caster.and_then(|h| self.state(ctx, h));
                let exact_ability =
                    caster.and_then(|h| self.use_binding(ctx, h, token, class, slot));
                let slot_for_caster =
                    caster.and_then(|h| self.native.pawn_handles.get(&h).copied());
                let native = self
                    .native
                    .effects
                    .get(prior)
                    .filter(|e| {
                        e.tick == self.stamp.tick
                            && e.ability_name.as_deref() == Some(key)
                            && slot_for_caster.is_some()
                            && e.slot == slot_for_caster
                    })
                    .map(|e| e.kind);
                self.uses.push(Use {
                    stamp: self.stamp,
                    key,
                    caster,
                    state,
                    exact_ability,
                    native,
                });
            }
        }
        Ok(())
    }
}

#[test]
#[ignore = "mounted 118405647 only; exact early Silver bounds, no fallback on budget/field absence"]
fn recorded_silver_form_bound_use_or_explicit_no_witness() -> Result<()> {
    let path = deadlock_replay("118405647.dem").context("missing exact Silver recording")?;
    let file = File::open(path)?;
    assert_eq!(file.metadata()?.len(), 319_677_007);
    let stream = DemoFile::start_reading(BufReader::new(PrefixFile {
        file,
        pos: 0,
        end: CAP,
    }))?;
    let mut p = Probe {
        native: MatchVisitor::new(FrameSink::Inspect {
            through: THROUGH,
            inspect: Box::new(|_| true),
        }),
        stamp: Stamp::default(),
        last_tick: None,
        strictly_sealed: false,
        states: Vec::new(),
        uses: Vec::new(),
        visuals: Vec::new(),
    };
    let err = Parser::from_stream_with_visitor(stream, &mut p)?
        .run_to_end()
        .expect_err("Silver prefix EOF (including byte budget) cannot prove terminal order");
    ensure!(
        p.strictly_sealed && err.is::<InspectionComplete>(),
        "unsealed Silver prefix: {err:#}"
    );
    for (tick, resource) in VISUALS {
        ensure!(
            p.visuals
                .iter()
                .any(|(s, _, r, _)| s.tick == tick && *r == resource),
            "missing indexed original at {tick}/{resource:016x}"
        );
    }

    // Only assert a real form use if the same full controller/pawn/transform
    // are explicit at packet time and bracketed by observed false states.
    let witnesses: Vec<_> = p
        .uses
        .iter()
        .filter(|u| {
            let Some(s) = u.state else {
                return false;
            };
            let explicit_form = s.active == Some(true) && s.reverting != Some(true);
            (TICKS[1]..=TICKS[8]).contains(&u.stamp.tick)
                && u.key != KEYS[3].0
                && u.caster.is_some()
                && explicit_form
                && u.exact_ability.is_some()
                && u.native == Some(EffectKind::Ability)
                && p.states
                    .iter()
                    .any(|(t, b)| *t == TICKS[0] && b.who == s.who && b.active == Some(false))
                && p.states.iter().any(|(t, b)| {
                    *t >= TICKS[8] && *t > u.stamp.tick && b.who == s.who && b.active == Some(false)
                })
        })
        .collect();
    eprintln!(
        "[B001_SILVER] 118405647 sha256=8cc14b8d9b1deb8c730e0349195f02db834d0cda171bec6330da7e58bd331f39 \
         cap={CAP} boundary={} anchors={:?} states={:?} uses={:?}",
        p.stamp.command, p.visuals, p.states, p.uses,
    );
    ensure!(
        !witnesses.is_empty(),
        "no recorded same-full-owner explicit form/bound-use/clear witness"
    );
    // When transmitted, these raw fields are diagnostic values, not derived durations.
    for u in witnesses {
        let s = u.state.unwrap();
        eprintln!(
            "[B001_SILVER_WITNESS] {:?} {:?} {:?} {:?}",
            u.stamp, u.exact_ability, s.start_seconds, s.model
        );
    }
    Ok(())
}
