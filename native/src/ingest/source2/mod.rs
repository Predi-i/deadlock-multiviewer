pub(super) mod entities;
mod essence_bomb;
pub(super) mod events;
mod particle_cues;
mod particle_streams;
mod particles;

use self::{
    entities::{
        CONTROLLER, HANDLE, HP, MAX_HP, PAWN, TEAM, classify_objective, entity_index,
        pawn_position, player_state, signed, unsigned,
    },
    events::{
        DAMAGE_MSG, FIRE_BULLETS, HERO_KILLED_MSG, IMPORTANT_ABILITY_USED, MELEE_HIT_MSG,
        ability_effect, damage_effect, decode_shot, kill_effect, melee_effect, show_shot,
    },
};
use super::{Message, SAMPLE_INTERVAL, send};
use crate::{
    content::particle_programs::FeedPlans,
    match_state::{Effect, Frame, Objective, ObjectiveKind},
};
use anyhow::{Result, bail};
use haste::{
    entities::{DeltaHeader, Entity},
    parser::{Context, Visitor},
};
use particles::{PARTICLE_MANAGER, ParticleLinks};
use prost::Message as _;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
};

pub(super) enum FrameSink {
    Channel {
        tx: SyncSender<Message>,
        stop: Arc<AtomicBool>,
    },
    Collect(Arc<Mutex<Vec<Frame>>>),
}

impl FrameSink {
    fn stopped(&self) -> bool {
        match self {
            Self::Channel { stop, .. } => stop.load(Ordering::Relaxed),
            Self::Collect(_) => false,
        }
    }

    fn push(&mut self, frame: Frame) -> bool {
        match self {
            Self::Channel { tx, stop } => send(tx, stop, Message::Frame(frame)),
            Self::Collect(frames) => {
                frames.lock().unwrap().push(frame);
                true
            }
        }
    }
}

pub(super) struct MatchVisitor {
    sink: FrameSink,
    controllers: BTreeSet<i32>,
    objectives: BTreeMap<i32, ObjectiveKind>,
    pawn_slots: HashMap<i32, (u8, u8)>,
    pawn_handles: HashMap<u32, u8>,
    effects: Vec<Effect>,
    particle_links: ParticleLinks,
    particle_cues: particle_cues::ParticleCues,
    particle_streams: particle_streams::ParticleStreams,
    essence_bombs: essence_bomb::EssenceBombs,
    last_tick: Option<i32>,
}

impl MatchVisitor {
    pub(in crate::ingest) fn new(sink: FrameSink, plans: FeedPlans) -> Self {
        Self {
            sink,
            controllers: BTreeSet::new(),
            objectives: BTreeMap::new(),
            pawn_slots: HashMap::new(),
            pawn_handles: HashMap::new(),
            effects: Vec::new(),
            particle_links: ParticleLinks::default(),
            particle_cues: particle_cues::ParticleCues::new(plans.cues),
            particle_streams: particle_streams::ParticleStreams::new(plans.streams),
            essence_bombs: essence_bomb::EssenceBombs::default(),
            last_tick: None,
        }
    }
}

impl Visitor for MatchVisitor {
    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            self.essence_bombs.entity(ctx.tick(), delta, entity);
            let idx = entity.index();
            if delta == DeltaHeader::DELETE {
                self.particle_links.entity_deleted(idx);
                self.particle_streams.entity_deleted(idx);
            }
            if entity.serializer_name_heq(CONTROLLER) {
                if delta == DeltaHeader::DELETE {
                    self.controllers.remove(&idx);
                } else {
                    self.controllers.insert(idx);
                }
            } else if let Some(kind) = classify_objective(entity) {
                if delta == DeltaHeader::DELETE {
                    self.objectives.remove(&idx);
                } else {
                    self.objectives.insert(idx, kind);
                }
            }
        }
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        let tick = ctx.tick();
        if kind == PARTICLE_MANAGER {
            if let Ok(packet) = particles::ParticleMessage::decode(data) {
                self.essence_bombs.apply(tick, &packet);
                self.particle_cues.apply(tick, &packet);
                self.particle_streams.apply(tick, &packet);
                self.particle_links.apply(tick, packet);
            }
            return Ok(());
        }
        let effect = match kind {
            FIRE_BULLETS => {
                decode_shot(tick, data, &self.pawn_slots).and_then(|(shot, ability)| {
                    self.particle_cues.shot(&shot);
                    show_shot(&shot, ability, &self.pawn_slots).then_some(shot)
                })
            }
            IMPORTANT_ABILITY_USED => ability_effect(ctx, tick, data, &self.pawn_slots),
            DAMAGE_MSG => damage_effect(tick, data, &self.pawn_slots),
            HERO_KILLED_MSG => kill_effect(ctx, tick, data, &self.pawn_slots),
            MELEE_HIT_MSG => melee_effect(ctx, tick, data, &self.pawn_slots),
            _ => None,
        };
        if let Some(effect) = effect {
            self.effects.push(effect);
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        let tick = ctx.tick();
        if tick <= 0
            || self
                .last_tick
                .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return Ok(());
        }
        let Some(entities) = ctx.entities() else {
            return Ok(());
        };
        if self.sink.stopped() {
            bail!("Live input stopped");
        }
        self.particle_cues.finish_tick(tick);

        self.pawn_slots.clear();
        self.pawn_handles.clear();
        let mut players = Vec::with_capacity(12);
        for &index in &self.controllers {
            let Some(controller) = entities.get(&index) else {
                continue;
            };
            if !controller.serializer_name_heq(CONTROLLER) {
                continue;
            }
            let Some(handle) = unsigned(controller, HANDLE) else {
                continue;
            };
            let Some(pawn_idx) = entity_index(handle) else {
                continue;
            };
            let Some(pawn) = entities
                .get(&pawn_idx)
                .filter(|entity| entity.serializer_name_heq(PAWN))
            else {
                continue;
            };
            if let Some(player) = player_state(controller, pawn, tick) {
                self.pawn_slots.insert(pawn_idx, (player.slot, player.team));
                self.pawn_handles.insert(handle, player.slot);
                players.push(player);
            }
        }
        if !players.is_empty() {
            players.sort_unstable_by_key(|player| player.slot);
            self.last_tick = Some(tick);
            let mut objectives = Vec::with_capacity(self.objectives.len());
            for (&idx, &kind) in &self.objectives {
                let Some(entity) = entities.get(&idx) else {
                    continue;
                };
                let Some(position) = pawn_position(entity) else {
                    continue;
                };
                let team = unsigned(entity, TEAM).unwrap_or(0) as u8;
                let hp = signed(entity, HP).unwrap_or(1);
                let max_hp = signed(entity, MAX_HP).unwrap_or(1).max(1);
                if kind != ObjectiveKind::Urn && hp <= 0 {
                    continue;
                }
                objectives.push(Objective {
                    entity_index: idx,
                    kind,
                    team,
                    position,
                    hp,
                    max_hp,
                });
            }
            let mut particles = self.particle_cues.snapshot();
            self.particle_streams.sample(
                tick,
                |handle| {
                    let entity = entities.get(&entity_index(handle)?)?;
                    if entity.serializer_name_heq(PAWN) && !self.pawn_handles.contains_key(&handle)
                    {
                        return None;
                    }
                    pawn_position(entity)
                },
                &mut particles,
            );
            let frame = Frame {
                tick,
                players,
                effects: std::mem::take(&mut self.effects),
                objectives,
                links: self.particle_links.sample(entities, &self.pawn_handles),
                particles,
                world_effects: self.essence_bombs.sample(tick, entities),
            };
            if !self.sink.push(frame) {
                bail!("Live input stopped");
            }
        } else {
            self.effects.clear();
        }
        Ok(())
    }
}
