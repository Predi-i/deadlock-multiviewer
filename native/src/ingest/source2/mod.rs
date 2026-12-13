pub(crate) mod abilities_vdata;
mod animation;
mod bullet_travel;
mod carried_souls;
pub(super) mod demo_window;
pub(super) mod entities;
mod essence_bomb;
pub(super) mod events;
#[cfg(test)]
pub(crate) mod ingest_tests;
mod native_particles;
pub(crate) mod particle_systems;
mod particles;
mod pickups;
mod world_entities;
pub(crate) mod world_props;

use self::{
    abilities_vdata::{lookup_ability_bullet_travel, lookup_ability_projectile},
    entities::{
        CONTROLLER, HANDLE, HP, MAX_HP, PAWN, TEAM, WorldOrigin, boss_phase, entity_index,
        player_state, scene_mesh_group_mask, scene_model, scene_render_color, scene_render_mode,
        scene_rotation, scene_scale, signed, unsigned, world_object_drawn,
    },
    events::{
        DAMAGE_MSG, FIRE_BULLETS, HERO_KILLED_MSG, IMPORTANT_ABILITY_USED, MELEE_HIT_MSG,
        ability_effect, damage_effect, kill_effect, melee_effect,
    },
};
use super::{Message, SAMPLE_INTERVAL, send};
use crate::match_state::{
    Effect, Frame, Objective,
    projectiles::{Projectile, ProjectileAppearance},
    world_props::WorldProp,
};
use anyhow::{Result, bail};
use haste::{
    demostream::CmdHeader,
    entities::{DeltaHeader, Entity},
    parser::{Context, Visitor},
    valveprotos::{
        common::{CnetMsgTick, NetMessages},
        deadlock::CCitadelUserMessageDamage,
    },
};
use particles::{PARTICLE_MANAGER, ParticleLinks};
use prost::Message as _;
use crate::source2_projectiles::{
    NULL_MODEL, ability_id, particle_def, particle_radius, projectile_width,
};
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
    Inspect {
        through: i32,
        inspect: Box<dyn FnMut(&Frame) -> bool + Send>,
    },
}

impl FrameSink {
    fn stopped(&self) -> bool {
        match self {
            Self::Channel { stop, .. } => stop.load(Ordering::Relaxed),
            Self::Collect(_) | Self::Inspect { .. } => false,
        }
    }

    fn push(&mut self, frame: Frame) -> bool {
        match self {
            Self::Channel { tx, stop } => send(tx, stop, Message::Frame(frame)),
            Self::Collect(frames) => {
                frames.lock().unwrap().push(frame);
                true
            }
            Self::Inspect { inspect, .. } => inspect(&frame),
        }
    }
}

pub(super) struct MatchVisitor {
    sink: FrameSink,
    world_origin: WorldOrigin,
    controllers: BTreeSet<i32>,
    world_entities: world_entities::WorldEntities,
    world_particle_systems: particle_systems::WorldParticleSystems,
    pickups: pickups::WorldPickups,
    pawn_slots: HashMap<i32, (u8, u8)>,
    pawn_handles: HashMap<u32, u8>,
    hero_base_models: HashMap<u32, u64>,
    effects: Vec<Effect>,
    ability_contacts: HashSet<i32>,
    pose_recipes: animation::PoseRecipeCache,
    bullet_travel: bullet_travel::BulletTravel,
    carried_souls: carried_souls::CarriedSouls,
    particle_links: ParticleLinks,
    native_particles: native_particles::NativeParticleTracker,
    essence_bombs: essence_bomb::EssenceBombs,
    net_tick: Option<u32>,
    last_tick: Option<i32>,
}

impl MatchVisitor {
    pub(in crate::ingest) fn new(sink: FrameSink) -> Self {
        Self {
            sink,
            world_origin: WorldOrigin::default(),
            controllers: BTreeSet::new(),
            world_entities: world_entities::WorldEntities::default(),
            world_particle_systems: particle_systems::WorldParticleSystems::default(),
            pickups: pickups::WorldPickups::default(),
            pawn_slots: HashMap::new(),
            pawn_handles: HashMap::new(),
            hero_base_models: HashMap::new(),
            effects: Vec::new(),
            ability_contacts: HashSet::new(),
            pose_recipes: animation::PoseRecipeCache::default(),
            bullet_travel: bullet_travel::BulletTravel::default(),
            carried_souls: carried_souls::CarriedSouls::default(),
            particle_links: ParticleLinks::default(),
            native_particles: native_particles::NativeParticleTracker::default(),
            essence_bombs: essence_bomb::EssenceBombs::default(),
            net_tick: None,
            last_tick: None,
        }
    }
}

impl Visitor for MatchVisitor {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        // Bound inspection even when no entities have produced a frame yet.
        if let FrameSink::Inspect { through, .. } = &self.sink
            && header.tick > *through
        {
            return Err(anyhow::Error::msg(demo_window::InspectionComplete));
        }
        self.world_entities.read_command(header, data)
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            let idx = entity.index();
            if delta == DeltaHeader::DELETE {
                self.world_entities.remove(idx);
                self.world_particle_systems.remove(idx);
                self.pickups.remove(idx);
                if entity.serializer_name_heq(PAWN) {
                    self.bullet_travel.remove_pawn(idx, &mut self.pawn_handles);
                    self.carried_souls.remove_pawn(idx);
                    self.pose_recipes.remove_pawn(idx);
                }
                self.particle_links.entity_deleted(idx);
                self.native_particles.entity_deleted(ctx.tick(), idx);
            } else if delta == DeltaHeader::CREATE {
                if let Some(origin) = WorldOrigin::from_world(entity) {
                    self.world_origin = origin;
                }
                self.world_entities.enter(ctx.tick(), entity);
                self.world_particle_systems.enter(ctx.tick(), entity);
                self.pickups.enter(ctx.tick(), entity, self.world_origin);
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
        self.world_particle_systems.leave(index);
        self.pickups.leave(index);
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if kind == NetMessages::NetTick as u32 {
            if let Ok(msg) = CnetMsgTick::decode(data)
                && let Some(t) = msg.tick
            {
                self.net_tick = Some(t);
            }
            return Ok(());
        }
        let tick = ctx.tick();
        if kind == PARTICLE_MANAGER {
            if let Ok(packet) = particles::ParticleMessage::decode(data) {
                self.bullet_travel.particle(tick, &packet, &self.pawn_handles);
                self.essence_bombs.apply(tick, &packet);
                self.native_particles.apply(tick, &packet);
                self.carried_souls.apply(tick, &packet);
                self.particle_links.apply(tick, packet);
            }
            return Ok(());
        }
        let effect = match kind {
            FIRE_BULLETS => self.bullet_travel.fire(
                tick,
                data,
                &self.pawn_slots,
                &self.pawn_handles,
                ctx.tick_interval(),
                lookup_ability_bullet_travel,
            ),
            bullet_travel::REMOVE_BULLET => {
                self.bullet_travel.remove_bullet(tick, data);
                None
            }
            IMPORTANT_ABILITY_USED => {
                ability_effect(ctx, tick, data, &self.pawn_slots, self.world_origin)
            }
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
            HERO_KILLED_MSG => kill_effect(ctx, tick, data, &self.pawn_slots, self.world_origin),
            MELEE_HIT_MSG => melee_effect(ctx, tick, data, &self.pawn_slots, self.world_origin),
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
        self.bullet_travel.end_tick(tick);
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
            if let Some(mut player) = player_state(controller, pawn, tick, self.world_origin) {
                if let Some(model_id) = scene_model(pawn).filter(|&id| id != NULL_MODEL) {
                    let base = *self.hero_base_models.entry(player.hero).or_insert(model_id);
                    if model_id != base {
                        player.model_override = Some(model_id);
                    }
                }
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
        let mut world_props = Vec::new();
        for (index, instance) in self.world_entities.iter() {
            let Some(entity) = entities.get(&index) else {
                continue;
            };
            let Some(position) = self.world_origin.position(entity) else {
                continue;
            };
            match instance.kind {
                world_entities::Kind::Objective(kind) => {
                    let hp = signed(entity, HP).unwrap_or(1);
                    let raw_max_hp = signed(entity, MAX_HP).unwrap_or(0);
                    // Entities without a health pool (e.g. CNPC_Boss_Tier3Core in Phase 2, which
                    // has hp=0/max_hp=0 and controls visibility via m_MeshGroupMask) must still be emitted.
                    let alive_or_healthless = raw_max_hp <= 0 || hp > 0;
                    if alive_or_healthless && world_object_drawn(entity) {
                        objectives.push(Objective {
                            entity_index: index,
                            serial: instance.serial,
                            kind,
                            team: unsigned(entity, TEAM).unwrap_or(0) as u8,
                            position,
                            hp: if raw_max_hp <= 0 { 1 } else { hp },
                            max_hp: raw_max_hp.max(1),
                            model: scene_model(entity),
                            rotation: scene_rotation(entity),
                            scale: scene_scale(entity),
                            phase: boss_phase(entity),
                            mesh_group_mask: scene_mesh_group_mask(entity),
                        });
                    }
                }
                world_entities::Kind::Projectile => {
                    if world_object_drawn(entity) {
                        let mut model = scene_model(entity).filter(|&id| id != NULL_MODEL);
                        let mut particle = particle_def(entity);
                        if (particle.is_none() || model.is_none())
                            && let Some(ab_id) = ability_id(entity)
                            && let Some(vdata) = lookup_ability_projectile(ab_id, particle)
                        {
                            if particle.is_none() {
                                particle = vdata.particle;
                            }
                            if model.is_none() {
                                model = vdata.model;
                            }
                        }
                        projectiles.push(Projectile {
                            entity_index: index,
                            serial: instance.serial,
                            visible_since: instance.visible_since,
                            appearance: ProjectileAppearance { model, particle },
                            position,
                            rotation: scene_rotation(entity),
                            scale: scene_scale(entity),
                            radius: particle_radius(entity),
                            width: projectile_width(entity),
                        });
                    }
                }
                world_entities::Kind::WorldProp => {
                    if world_object_drawn(entity)
                        && let Some(model) = scene_model(entity).filter(|&id| id != NULL_MODEL)
                    {
                        let render_mode = scene_render_mode(entity);
                        let translucent = matches!(render_mode, 1 | 2 | 4 | 5);
                        world_props.push(WorldProp {
                            entity_index: index,
                            serial: instance.serial,
                            visible_since: instance.visible_since,
                            model,
                            position,
                            rotation: scene_rotation(entity),
                            scale: scene_scale(entity).unwrap_or(1.0),
                            team: unsigned(entity, TEAM).unwrap_or(0) as u8,
                            render_color: scene_render_color(entity),
                            translucent,
                            mesh_group_mask: scene_mesh_group_mask(entity),
                        });
                    }
                }
            }
        }
        self.bullet_travel.append_samples(tick, &mut projectiles);
        let world_effects = self.essence_bombs.sample(tick).collect::<Vec<_>>();
        let resolve_entity_handle = |handle: u32| {
            let index = entity_index(handle)?;
            let entity = entities.get(&index)?;
            if !self.world_entities.visible(index)
                || entity.serial() & 0x3ff != handle >> 14
                || (entity.serializer_name_heq(PAWN) && !self.pawn_handles.contains_key(&handle))
            {
                return None;
            }
            let pos = self.world_origin.position(entity)?;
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
        };
        let mut native_particles = self.native_particles.snapshot_with_serials(
            tick,
            &resolve_entity_handle,
            |index| entities.get(&index).map(|entity| entity.serial()),
        );
        self.world_particle_systems.append_snapshot(
            &mut native_particles,
            self.world_origin,
            |idx| entities.get(&idx),
            &resolve_entity_handle,
        );
        let links = self.particle_links.sample(
            entities,
            self.world_origin,
            &self.pawn_handles,
            |index| self.world_entities.visible(index),
        );
        let (pickups, urns, urn_return, rifts) = self.pickups.snapshot(
            tick,
            self.world_origin,
            |index| entities.get(&index),
            &carrier_poses,
        );
        let match_time_secs = self
            .pickups
            .game_clock_params(|index| entities.get(&index))
            .map(|(start, paused_ticks, pause_start)| {
                let iv = ctx.tick_interval();
                let tick_interval = if iv.is_finite() && iv > 0.0 {
                    f64::from(iv)
                } else {
                    1.0 / crate::TICKS_PER_SECOND
                };
                let mut effective_tick = self.net_tick.map(i64::from).unwrap_or(i64::from(tick));
                if let Some(freeze_tick) = pause_start {
                    effective_tick = effective_tick.min(i64::from(freeze_tick));
                }
                ((effective_tick - i64::from(paused_ticks)) as f64 * tick_interval
                    - f64::from(start))
                .max(0.0)
            });
        if self.last_tick.is_none()
            && players.is_empty()
            && objectives.is_empty()
            && projectiles.is_empty()
            && world_props.is_empty()
            && world_effects.is_empty()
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
            world_props,
            links,
            native_particles,
            world_effects,
            pickups,
            urns,
            urn_return,
            rifts,
            match_time_secs,
        };
        if !self.sink.push(frame) {
            if matches!(&self.sink, FrameSink::Inspect { .. }) {
                return Err(anyhow::Error::msg(demo_window::InspectionComplete));
            }
            bail!("Live input stopped");
        }
        Ok(())
    }
}
