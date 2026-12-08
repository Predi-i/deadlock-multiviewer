mod animation;
mod carried_souls;
pub(super) mod entities;
mod essence_bomb;
pub(super) mod events;
mod native_particles;
mod particle_cues;
mod particle_streams;
mod particles;
mod pickups;
mod world_entities;

use self::{
    entities::{
        CONTROLLER, HANDLE, HP, MAX_HP, PAWN, TEAM, entity_index, pawn_position, player_state,
        scene_model, scene_rotation, scene_scale, signed, unsigned, world_object_drawn,
    },
    events::{
        DAMAGE_MSG, FIRE_BULLETS, HERO_KILLED_MSG, IMPORTANT_ABILITY_USED, MELEE_HIT_MSG,
        ability_effect, damage_effect, decode_shot, kill_effect, melee_effect, show_shot,
    },
};
use super::{Message, SAMPLE_INTERVAL, send};
use crate::{
    content::particle_programs::{Catalog, FeedPlans},
    match_state::{
        Effect, Frame, Objective,
        projectiles::{Projectile, ProjectileAppearance},
    },
};
use anyhow::{Result, bail};
use haste::{
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity},
    parser::{Context, Visitor},
    valveprotos::deadlock::CCitadelUserMessageDamage,
};
use particles::{PARTICLE_MANAGER, ParticleLinks};
use prost::Message as _;
use crate::source2_projectiles::{NULL_MODEL, particle_def};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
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
    world_entities: world_entities::WorldEntities,
    pickups: pickups::WorldPickups,
    pawn_slots: HashMap<i32, (u8, u8)>,
    pawn_handles: HashMap<u32, u8>,
    effects: Vec<Effect>,
    ability_contacts: HashSet<i32>,
    pose_recipes: animation::PoseRecipeCache,
    carried_souls: carried_souls::CarriedSouls,
    particle_links: ParticleLinks,
    particle_cues: particle_cues::ParticleCues,
    particle_streams: particle_streams::ParticleStreams,
    native_particles: native_particles::NativeParticleTracker,
    particle_catalog: Option<Catalog>,
    resolved_particles: HashSet<u64>,
    essence_bombs: essence_bomb::EssenceBombs,
    last_tick: Option<i32>,
}

impl MatchVisitor {
    pub(in crate::ingest) fn new(sink: FrameSink, plans: FeedPlans) -> Self {
        Self {
            sink,
            controllers: BTreeSet::new(),
            world_entities: world_entities::WorldEntities::default(),
            pickups: pickups::WorldPickups::default(),
            pawn_slots: HashMap::new(),
            pawn_handles: HashMap::new(),
            effects: Vec::new(),
            ability_contacts: HashSet::new(),
            pose_recipes: animation::PoseRecipeCache::default(),
            carried_souls: carried_souls::CarriedSouls::default(),
            particle_links: ParticleLinks::default(),
            particle_cues: particle_cues::ParticleCues::new(plans.cues, plans.catalog.is_some()),
            particle_streams: particle_streams::ParticleStreams::new(plans.streams),
            native_particles: native_particles::NativeParticleTracker::default(),
            particle_catalog: plans.catalog,
            resolved_particles: HashSet::new(),
            essence_bombs: essence_bomb::EssenceBombs::default(),
            last_tick: None,
        }
    }

    fn resolve_particle(&mut self, resource: u64) {
        if let Some(catalog) = &self.particle_catalog
            && self.resolved_particles.insert(resource)
            && let Some(program) = catalog.program(resource)
        {
            if let Some(plan) = program.plan {
                self.particle_cues.add_plan(resource, plan);
            }
            if !program.streams.is_empty() {
                self.particle_streams
                    .add_plan(resource, program.streams.clone());
            }
        }
    }
}

impl Visitor for MatchVisitor {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.world_entities.read_command(header, data)
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            let idx = entity.index();
            if delta == DeltaHeader::DELETE {
                self.world_entities.remove(idx);
                self.pickups.remove(idx);
                if entity.serializer_name_heq(PAWN) {
                    self.carried_souls.remove_pawn(idx);
                    self.pose_recipes.remove_pawn(idx);
                }
                self.particle_links.entity_deleted(idx);
                self.particle_streams.entity_deleted(idx);
                self.native_particles.entity_deleted(ctx.tick(), idx);
            } else if delta == DeltaHeader::CREATE {
                self.world_entities.enter(ctx.tick(), entity);
                self.pickups.enter(ctx.tick(), entity);
            }
            if entity.serializer_name_heq(CONTROLLER) {
                if delta == DeltaHeader::DELETE {
                    self.controllers.remove(&idx);
                } else {
                    self.controllers.insert(idx);
                }
            }
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, _ctx: &Context, index: i32) -> Result<()> {
        self.world_entities.leave(index);
        self.pickups.leave(index);
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        let tick = ctx.tick();
        if kind == PARTICLE_MANAGER {
            if let Ok(packet) = particles::ParticleMessage::decode(data) {
                if packet.kind == 0
                    && let Some(create) = &packet.create
                {
                    self.resolve_particle(create.resource);
                }
                self.essence_bombs.apply(tick, &packet);
                self.particle_cues.apply(tick, &packet);
                self.particle_streams.apply(tick, &packet);
                self.native_particles.apply(tick, &packet);
                self.carried_souls.apply(tick, &packet);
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
            DAMAGE_MSG => CCitadelUserMessageDamage::decode(data).ok().and_then(|damage| {
                if damage.damage() > 0
                    && let Some(victim) = damage.entindex_victim.and_then(|id| entity_index(id as u32))
                    && self.pawn_slots.contains_key(&victim)
                    && let Some(ability) = damage.entindex_ability.and_then(|id| entity_index(id as u32))
                {
                    self.ability_contacts.insert(ability);
                }
                damage_effect(tick, &damage, &self.pawn_slots)
            }),
            HERO_KILLED_MSG => kill_effect(ctx, tick, data, &self.pawn_slots),
            MELEE_HIT_MSG => melee_effect(ctx, tick, data, &self.pawn_slots),
            pickups::RETURN_IDOL_MSG => {
                self.pickups.on_user_message(kind, data);
                None
            }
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
            if let Some(mut player) = player_state(controller, pawn, tick) {
                player.animation = animation::pawn_animation(entities, pawn, &self.ability_contacts);
                player.pose_recipe = self.pose_recipes.read(pawn);
                player.soul_bag = self.carried_souls.sample(handle);
                self.pawn_slots.insert(pawn_idx, (player.slot, player.team));
                self.pawn_handles.insert(handle, player.slot);
                players.push(player);
            }
        }
        self.ability_contacts.clear();
        players.sort_unstable_by_key(|player| player.slot);
        let mut carrier_poses = HashMap::with_capacity(self.pawn_slots.len());
        for (&pawn_idx, &(slot, team)) in &self.pawn_slots {
            if let Some(player) = players.iter().find(|p| p.slot == slot) {
                let picking_up_idol = entities
                    .get(&pawn_idx)
                    .is_some_and(|pawn| entities::modifier_bit(pawn, 154));
                carrier_poses.insert(
                    pawn_idx,
                    pickups::CarrierPose {
                        slot: Some(slot),
                        team,
                        position: player.position,
                        yaw: player.body_yaw,
                        picking_up_idol,
                    },
                );
            }
        }
        let mut objectives = Vec::new();
        let mut projectiles = Vec::new();
        for (index, instance) in self.world_entities.iter() {
            let Some(entity) = entities.get(&index) else {
                continue;
            };
            let Some(position) = pawn_position(entity) else {
                continue;
            };
            match instance.kind {
                world_entities::Kind::Objective(kind) => {
                    let hp = signed(entity, HP).unwrap_or(1);
                    if hp > 0 && world_object_drawn(entity) {
                        objectives.push(Objective {
                            entity_index: index,
                            serial: instance.serial,
                            kind,
                            team: unsigned(entity, TEAM).unwrap_or(0) as u8,
                            position,
                            hp,
                            max_hp: signed(entity, MAX_HP).unwrap_or(1).max(1),
                            model: scene_model(entity),
                            rotation: scene_rotation(entity),
                            scale: scene_scale(entity),
                        });
                    }
                }
                world_entities::Kind::Projectile => {
                    if world_object_drawn(entity) {
                        projectiles.push(Projectile {
                            entity_index: index,
                            serial: instance.serial,
                            visible_since: instance.visible_since,
                            appearance: ProjectileAppearance {
                                model: scene_model(entity).filter(|&id| id != NULL_MODEL),
                                particle: particle_def(entity),
                            },
                            position,
                            rotation: scene_rotation(entity),
                            scale: scene_scale(entity),
                        });
                    }
                }
            }
        }
        let world_effects = self.essence_bombs.sample(tick).collect::<Vec<_>>();
        let mut particles = self.particle_cues.snapshot();
        self.particle_streams.sample(
            tick,
            |handle| {
                let index = entity_index(handle)?;
                let entity = entities.get(&index)?;
                if !self.world_entities.visible(index)
                    || (entity.serializer_name_heq(PAWN)
                        && !self.pawn_handles.contains_key(&handle))
                {
                    return None;
                }
                pawn_position(entity)
            },
            &mut particles,
        );
        let native_particles = self.native_particles.snapshot(tick, |handle| {
            let index = entity_index(handle)?;
            let entity = entities.get(&index)?;
            if !self.world_entities.visible(index)
                || (entity.serializer_name_heq(PAWN) && !self.pawn_handles.contains_key(&handle))
            {
                return None;
            }
            let pos = pawn_position(entity)?;
            let rot = scene_rotation(entity).map(|angles| {
                let (p, y, r) = (
                    angles[0].to_radians(),
                    angles[1].to_radians(),
                    angles[2].to_radians(),
                );
                let q = bevy::math::Quat::from_euler(bevy::math::EulerRot::ZYX, y, p, r);
                [q.x, q.y, q.z, q.w]
            });
            Some((pos, rot))
        });
        let links = self
            .particle_links
            .sample(entities, &self.pawn_handles, |index| {
                self.world_entities.visible(index)
            });
        let (pickups, urns, urn_return, rifts) =
            self.pickups
                .snapshot(tick, |index| entities.get(&index), &carrier_poses);
        if self.last_tick.is_none()
            && players.is_empty()
            && objectives.is_empty()
            && projectiles.is_empty()
            && world_effects.is_empty()
            && particles.is_empty()
            && native_particles.is_empty()
            && links.is_empty()
            && pickups.is_empty()
            && urns.is_empty()
            && urn_return.is_none()
            && rifts.is_empty()
            && self.effects.is_empty()
        {
            return Ok(());
        }
        self.last_tick = Some(tick);
        let frame = Frame {
            tick,
            players,
            effects: std::mem::take(&mut self.effects),
            objectives,
            projectiles,
            links,
            particles,
            native_particles,
            world_effects,
            pickups,
            urns,
            urn_return,
            rifts,
        };
        if !self.sink.push(frame) {
            bail!("Live input stopped");
        }
        Ok(())
    }
}
