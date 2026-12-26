pub(crate) mod abilities_vdata;
mod animation;
mod bullet_travel;
mod carried_souls;
mod hero_appearance;
#[cfg(test)]
mod death_notice;
pub(super) mod demo_window;
pub(super) mod entities;
pub(super) mod events;
#[cfg(test)]
pub(crate) mod ingest_tests;
pub(super) mod local_replay;
mod native_particles;
pub(crate) mod particle_systems;
mod particles;
mod pickups;
mod tick_close;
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
use crate::source2_projectiles::{
    NULL_MODEL, ability_id, particle_def, particle_radius, projectile_width,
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
use particles::PARTICLE_MANAGER;
use prost::Message as _;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
};
pub(super) use tick_close::match_parser;

pub(super) enum FrameSink {
    Channel {
        tx: SyncSender<Message>,
        stop: Arc<AtomicBool>,
        tap: Option<Box<crate::dlns::live::Tap>>,
    },
    Collect(Arc<Mutex<Vec<Frame>>>),
    Inspect {
        through: i32,
        inspect: Box<dyn FnMut(&Frame) -> bool + Send>,
    },
    Combat {
        through: i32,
        window: Box<demo_window::CombatWindow>,
    },
}

impl FrameSink {
    fn stopped(&self) -> bool {
        match self {
            Self::Channel { stop, .. } => stop.load(Ordering::Relaxed),
            Self::Collect(_) | Self::Inspect { .. } | Self::Combat { .. } => false,
        }
    }

    fn push(&mut self, frame: Frame, ctx: &Context) -> bool {
        match self {
            Self::Channel { tx, stop, tap } => {
                let observed = tap.as_deref_mut().and_then(|tap| {
                    let poses = frame.tick % 16 != 1
                        || frame.players.iter().all(|p| {
                            ctx.entities().and_then(|entities| {
                                Some(entities::has_observer_pose(
                                    entities.get(&p.controller_index)?,
                                    entities.get(&p.pawn_index)?,
                                    p.alive() && !p.hidden,
                                ))
                            }) == Some(true)
                        });
                    tap.seal_with_lane(&frame, poses, Vec::new())
                });
                send(tx, stop, Message::Frame(frame, observed))
            }
            Self::Collect(frames) => {
                frames.lock().unwrap().push(frame);
                true
            }
            Self::Inspect { inspect, .. } => inspect(&frame),
            Self::Combat { window, .. } => {
                window.push(frame, ctx);
                true
            }
        }
    }
}

pub(super) struct MatchVisitor {
    sink: FrameSink,
    read_control: Option<demo_window::DemoReadControl>,
    world_origin: WorldOrigin,
    controllers: BTreeSet<i32>,
    world_entities: world_entities::WorldEntities,
    world_particle_systems: particle_systems::WorldParticleSystems,
    pickups: pickups::WorldPickups,
    visible_pawns: HashSet<i32>,
    // Haste retains replicas on LEAVE, even if a stale field still refers to them.
    outside_pvs: HashSet<i32>,
    pawn_slots: HashMap<i32, (u8, u8)>,
    pawn_handles: HashMap<u32, u8>,
    hero_appearance: hero_appearance::HeroAppearance,
    effects: Vec<Effect>,
    ability_contacts: animation::AbilityContacts,
    pose_recipes: animation::PoseRecipeCache,
    bullet_travel: bullet_travel::BulletTravel,
    carried_souls: carried_souls::CarriedSouls,
    native_particles: native_particles::NativeParticleTracker,
    net_tick: Option<u32>,
    net_source_tick: Option<i32>,
    parry: animation::ParryTracker,
    last_tick: Option<i32>,
    tick_close: tick_close::TickClose,
}

impl MatchVisitor {
    pub(in crate::ingest) fn new(sink: FrameSink) -> Self {
        Self {
            sink,
            read_control: None,
            world_origin: WorldOrigin::default(),
            controllers: BTreeSet::new(),
            world_entities: world_entities::WorldEntities::default(),
            world_particle_systems: particle_systems::WorldParticleSystems::default(),
            pickups: pickups::WorldPickups::default(),
            visible_pawns: HashSet::new(),
            outside_pvs: HashSet::new(),
            pawn_slots: HashMap::new(),
            pawn_handles: HashMap::new(),
            hero_appearance: hero_appearance::HeroAppearance::default(),
            effects: Vec::new(),
            ability_contacts: animation::AbilityContacts::default(),
            pose_recipes: animation::PoseRecipeCache::default(),
            bullet_travel: bullet_travel::BulletTravel::default(),
            carried_souls: carried_souls::CarriedSouls::default(),
            native_particles: native_particles::NativeParticleTracker::default(),
            net_tick: None,
            net_source_tick: None,
            parry: animation::ParryTracker::default(),
            last_tick: None,
            tick_close: tick_close::TickClose::default(),
        }
    }
}

impl Visitor for MatchVisitor {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        if let Some(control) = &self.read_control {
            control.check()?;
        }
        // Haste has read the next header, but has not applied its body yet.
        // Its entity tables here still describe the tick we are sealing.
        if let Some(tick) = self.tick_close.before(header.tick) {
            self.complete_tick(ctx, tick)?;
        }
        // Bound inspection even when no entities have produced a frame yet.
        if let FrameSink::Inspect { through, .. } | FrameSink::Combat { through, .. } = &self.sink
            && header.tick > *through
        {
            return Err(anyhow::Error::msg(demo_window::InspectionComplete));
        }
        self.world_entities.read_command(header, data)?;
        self.tick_close.parsed_command(header.tick);
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        if delta != DeltaHeader::UPDATE {
            let idx = entity.index();
            if delta == DeltaHeader::DELETE {
                self.ability_contacts.departed(ctx.tick(), idx);
            } else if delta == DeltaHeader::CREATE {
                self.ability_contacts.created(ctx.tick(), idx);
            }
            if delta == DeltaHeader::DELETE {
                self.outside_pvs.remove(&idx);
                self.world_entities.remove(idx);
                self.bullet_travel.remove_npc(idx);
                self.world_particle_systems.remove(idx);
                self.pickups.remove(idx);
                if entity.serializer_name_heq(PAWN) {
                    self.visible_pawns.remove(&idx);
                    self.parry.forget_pawn(ctx.tick(), idx);
                    self.pawn_slots.remove(&idx);
                    self.bullet_travel.remove_pawn(idx, &mut self.pawn_handles);
                    self.carried_souls.remove_pawn(idx);
                    self.pose_recipes.remove_pawn(idx);
                }
                if entity.serializer_name_heq(animation::PARRY) {
                    self.parry.forget_ability(ctx.tick(), idx);
                }
                self.native_particles.entity_deleted(ctx.tick(), idx);
            } else if delta == DeltaHeader::CREATE {
                // Pending shots or muzzle evidence from before this generation
                // cannot join it. Existing flights continue independently.
                self.bullet_travel.discard_npc_pending(idx);
                self.outside_pvs.remove(&idx);
                if entity.serializer_name_heq(PAWN) {
                    self.visible_pawns.insert(idx);
                }
                if let Some(origin) = WorldOrigin::from_world(entity) {
                    self.world_origin = origin;
                }
                self.world_entities.enter(ctx.tick(), entity);
                self.world_particle_systems
                    .observe_actor_create(idx, entity.serial());
                self.world_particle_systems
                    .enter(ctx.tick(), entity, |index| {
                        ctx.entities()
                            .and_then(|entities| entities.get(&index))
                            .map(|entity| entity.serial())
                    });
                self.pickups.enter(ctx.tick(), entity, self.world_origin);
            }
            if entity.serializer_name_heq(CONTROLLER) {
                if delta == DeltaHeader::DELETE {
                    self.controllers.remove(&idx);
                } else {
                    self.controllers.insert(idx);
                }
            }
        } else {
            self.world_entities.update(ctx.tick(), entity);
            self.world_particle_systems.update(entity, |index| {
                ctx.entities()
                    .and_then(|entities| entities.get(&index))
                    .map(|entity| entity.serial())
            });
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.outside_pvs.insert(index);
        self.bullet_travel.discard_npc_pending(index);
        let departing = ctx.entities().and_then(|entities| entities.get(&index));
        self.ability_contacts.departed(ctx.tick(), index);
        if departing.is_some_and(|entity| entity.serializer_name_heq(animation::PARRY)) {
            self.parry.forget_ability(ctx.tick(), index);
        }
        // Haste keeps the entity on LEAVE; only a new enter restores visibility.
        // Remove the cached roster now, including consumers between this and the tick seal.
        if self.visible_pawns.remove(&index) {
            self.parry.forget_pawn(ctx.tick(), index);
            self.pawn_slots.remove(&index);
            self.pawn_handles
                .retain(|&handle, _| entity_index(handle) != Some(index));
            self.pose_recipes.remove_pawn(index);
        }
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
                self.net_source_tick = Some(ctx.tick());
            }
            return Ok(());
        }
        let tick = ctx.tick();
        if kind == PARTICLE_MANAGER {
            if let Ok(packet) = particles::ParticleMessage::decode(data) {
                self.bullet_travel
                    .particle(tick, &packet, &self.pawn_handles);
                self.parry.observe(tick, &packet);
                self.carried_souls.apply(tick, &packet);
                let parry = &mut self.parry;
                self.native_particles.apply_claimed_with_actor_stamps(
                    tick,
                    &packet,
                    self.carried_souls.owns_create(&packet),
                    |index| {
                        ctx.entities()
                            .and_then(|entities| entities.get(&index))
                            .map(|entity| native_particles::CpActorStamp {
                                serial: entity.serial(),
                                visible: !self.outside_pvs.contains(&index)
                                    && self.world_entities.visible(index)
                                    && (!entity.serializer_name_heq(PAWN)
                                        || self.visible_pawns.contains(&index)),
                            })
                    },
                    |close| parry.observe_scope_close(tick, close),
                );
            }
            return Ok(());
        }
        // Objective destruction has no pair of visible hero pawns. Restrict
        // this passive timestamp to locally recorded graphics checks.
        if kind == demo_window::BOSS_KILLED_MSG
            && let FrameSink::Combat { window, .. } = &mut self.sink
        {
            window.boss_notice(tick, data);
        }
        // The visual effects below require a renderable position, discard the
        // damage denominator and can still see the previous tick's slot map.
        if matches!(kind, DAMAGE_MSG | HERO_KILLED_MSG) {
            match &mut self.sink {
                FrameSink::Combat { window, .. } => {
                    window.packet(ctx, kind, data, &self.visible_pawns)?;
                }
                FrameSink::Channel { tap: Some(tap), .. } => {
                    // A broken optional observation must not break playback.
                    tap.packet(demo_window::packet_at_impact(
                        ctx,
                        kind,
                        data,
                        &self.visible_pawns,
                    ));
                }
                _ => {}
            }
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
            // CCitadelUserMessage_AbilityNotify: corroboration, not another effect.
            338 => {
                self.parry.notify(tick, data);
                None
            }
            IMPORTANT_ABILITY_USED => ability_effect(
                ctx,
                tick,
                data,
                &self.pawn_slots,
                &self.pawn_handles,
                self.world_origin,
                |index| !self.outside_pvs.contains(&index),
            ),
            DAMAGE_MSG => CCitadelUserMessageDamage::decode(data)
                .ok()
                .and_then(|damage| {
                    if damage.damage() > 0
                        && let Some(victim) = damage.entindex_victim
                        && let Some(ability) = damage.entindex_ability
                        && let Some(entities) = ctx.entities()
                    {
                        self.ability_contacts.record(
                            tick,
                            victim,
                            ability,
                            |index| {
                                self.visible_pawns.contains(&index)
                                    && self.pawn_slots.contains_key(&index)
                                    && entities
                                        .get(&index)
                                        .is_some_and(|e| e.serializer_name_heq(PAWN))
                            },
                            |index| {
                                if self.outside_pvs.contains(&index) {
                                    return None;
                                }
                                let ability = entities.get(&index)?;
                                animation::signature_contact_ability(entities, ability)
                            },
                        );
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
}

impl MatchVisitor {
    /// Stamp the physical fragment before its synchronous decode and any
    /// queueing. A later UI drain is not a new SourceTV arrival.
    pub(in crate::ingest) fn received_fragment(&mut self, at: std::time::Instant) {
        if let FrameSink::Channel { tap: Some(tap), .. } = &mut self.sink {
            tap.received(at);
        }
    }

    /// Call at a normal, complete input end only, not at a live chunk boundary.
    pub(super) fn seal_pending(&mut self, ctx: &Context) -> Result<()> {
        if let Some(tick) = self.tick_close.finish() {
            self.complete_tick(ctx, tick)?;
        }
        Ok(())
    }

    fn complete_tick(&mut self, ctx: &Context, tick: i32) -> Result<()> {
        self.ability_contacts.advance(tick);
        self.bullet_travel
            .resolve_npcs(ctx, tick, &self.world_entities);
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
        let rules = self.pickups.game_clock_params(|index| entities.get(&index));
        let server_time = entities::server_time(
            tick,
            self.net_source_tick,
            self.net_tick,
            ctx.tick_interval(),
            rules,
        );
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
            let Some(pawn) = entities.get(&pawn_idx).filter(|entity| {
                entity.serializer_name_heq(PAWN)
                    && self.visible_pawns.contains(&pawn_idx)
                    && entity.serial() & 0x3ff == handle >> 14
            }) else {
                continue;
            };
            if let Some(mut player) = player_state(controller, pawn, server_time, self.world_origin)
            {
                player.pawn_handle = Some(handle);
                player.pawn_serial = Some(pawn.serial());
                player.scene_model =
                    scene_model(pawn).filter(|&id| id != 0 && id != u64::MAX && id != NULL_MODEL);
                if let Some(model_id) = player.scene_model {
                    player.model_override = self.hero_appearance.observe(
                        player.hero,
                        model_id,
                        crate::content::hero_models::catalog_base_model,
                        abilities_vdata::documented_model_change,
                    );
                }
                self.parry.capture(
                    tick,
                    server_time,
                    &mut player,
                    animation::pawn_animation(entities, pawn, &self.ability_contacts, |index| {
                        !self.outside_pvs.contains(&index)
                    }),
                );
                player.flags.ult_active = player.alive() && player.animation.ultimate_active();
                player.pose_recipe = self.pose_recipes.read(pawn);
                player.soul_bag = self.carried_souls.sample(handle);
                players.push(player);
            }
        }
        normalize_team_slots(&mut players);
        for player in &players {
            self.pawn_slots.insert(player.pawn_index, (player.slot, player.team));
            if let Some(handle) = player.pawn_handle {
                self.pawn_handles.insert(handle, player.slot);
            }
        }
        self.parry.resolve(tick, &mut players);
        players.sort_unstable_by_key(|player| player.slot);
        let mut carrier_poses = HashMap::with_capacity(players.len());
        for player in &players {
            let Some(handle) = player.pawn_handle else {
                continue;
            };
            let Some(pawn_idx) = entity_index(handle) else {
                continue;
            };
            if player.hidden || !player.alive() {
                continue;
            }
            let picking_up_idol = entities
                .get(&pawn_idx)
                .is_some_and(|pawn| entities::modifier_bit(pawn, 154));
            carrier_poses.insert(
                handle,
                pickups::CarrierPose {
                    team: player.team,
                    position: player.position,
                    yaw: player.body_yaw,
                    picking_up_idol,
                },
            );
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
                            appearance: ProjectileAppearance {
                                model,
                                particle: particle.into(),
                            },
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
        let resolve_entity_pose = |handle: u32, full_serial: Option<u32>| {
            let index = entity_index(handle)?;
            let entity = entities.get(&index)?;
            if self.outside_pvs.contains(&index)
                || !self.world_entities.visible(index)
                || entity.serial() & 0x3ff != handle >> 14
                || full_serial.is_some_and(|serial| entity.serial() != serial)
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
        let resolve_entity_handle = |handle| resolve_entity_pose(handle, None);
        let mut native_particles = self.native_particles.snapshot_and_claim_projectile_trails(
            tick,
            &resolve_entity_handle,
            |index| entities.get(&index).map(|entity| entity.serial()),
            &mut projectiles,
        );
        let world_effects =
            abilities_vdata::project_areas(tick, ctx.tick_interval(), &native_particles);
        self.world_particle_systems.append_snapshot(
            &mut native_particles,
            self.world_origin,
            |idx| entities.get(&idx),
            |handle, serial| resolve_entity_pose(handle, Some(serial)),
        );
        let links = self.native_particles.links(&self.pawn_handles);
        let (pickups, urns, urn_return, rifts) = self.pickups.snapshot(
            tick,
            self.world_origin,
            |index| entities.get(&index),
            &carrier_poses,
        );
        let match_time_secs = rules.map(|(start, paused_ticks, pause_start)| {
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
            ((effective_tick - i64::from(paused_ticks)) as f64 * tick_interval - f64::from(start))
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
        if !self.sink.push(frame, ctx) {
            if matches!(&self.sink, FrameSink::Inspect { .. }) {
                return Err(anyhow::Error::msg(demo_window::InspectionComplete));
            }
            bail!("Live input stopped");
        }
        Ok(())
    }
}

/// Ensures Hidden King (`team == 2`) always maps into slots `1..=6` (left bank) and
/// Archmother (`team == 3`) always maps into slots `7..=12` (right bank), including
/// non-6v6 modes such as Street Brawl (3v3) where `m_unLobbyPlayerSlot` is numbered `1..=6`.
/// Preserves exact lobby slots untouched for standard 6v6 lobbies where teams are already split.
pub(crate) fn normalize_team_slots(players: &mut [crate::match_state::Player]) {
    let already_split = players.iter().all(|p| match p.team {
        2 => (1..=6).contains(&p.slot),
        3 => (7..=12).contains(&p.slot),
        _ => true,
    });
    if already_split {
        return;
    }
    let mut team2: Vec<usize> = Vec::with_capacity(6);
    let mut team3: Vec<usize> = Vec::with_capacity(6);
    for (idx, p) in players.iter().enumerate() {
        match p.team {
            2 => team2.push(idx),
            3 => team3.push(idx),
            _ => {}
        }
    }
    team2.sort_by_key(|&i| (players[i].slot, players[i].controller_index));
    team3.sort_by_key(|&i| (players[i].slot, players[i].controller_index));
    for (pos, &idx) in team2.iter().take(6).enumerate() {
        players[idx].slot = (pos + 1) as u8;
    }
    for (pos, &idx) in team3.iter().take(6).enumerate() {
        players[idx].slot = (pos + 7) as u8;
    }
}

#[cfg(test)]
mod team_slot_tests {
    use super::normalize_team_slots;
    use crate::match_state::{Player, PlayerFlags};

    fn mk_player(slot: u8, team: u8, ctrl: i32) -> Player {
        Player {
            slot,
            controller_index: ctrl,
            pawn_index: ctrl,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            hero: ctrl as u32,
            team,
            name: format!("P{ctrl}"),
            position: [0.0; 3],
            velocity: [0.0; 3],
            pitch: 0.0,
            yaw: 0.0,
            eye_angles: [0.0; 2],
            body_yaw: 0.0,
            hp: 500,
            max_hp: 500,
            respawn_secs: None,
            hidden: false,
            scale: 1.0,
            model_override: None,
            flags: PlayerFlags::default(),
            animation: Default::default(),
            pose_recipe: None,
            soul_bag: None,
        }
    }

    #[test]
    fn street_brawl_3v3_splits_teams_into_banks() {
        // Street Brawl assigns lobby slots 1..=6 sequentially across both teams.
        let mut players = vec![
            mk_player(1, 2, 10),
            mk_player(2, 2, 11),
            mk_player(3, 2, 12),
            mk_player(4, 3, 13),
            mk_player(5, 3, 14),
            mk_player(6, 3, 15),
        ];
        normalize_team_slots(&mut players);
        let t2: Vec<u8> = players.iter().filter(|p| p.team == 2).map(|p| p.slot).collect();
        let t3: Vec<u8> = players.iter().filter(|p| p.team == 3).map(|p| p.slot).collect();
        assert_eq!(t2, vec![1, 2, 3]);
        assert_eq!(t3, vec![7, 8, 9]);
    }

    #[test]
    fn standard_6v6_preserves_exact_lobby_slots() {
        let mut players = vec![
            mk_player(2, 2, 10),
            mk_player(5, 2, 11),
            mk_player(8, 3, 12),
            mk_player(12, 3, 13),
        ];
        normalize_team_slots(&mut players);
        let slots: Vec<u8> = players.iter().map(|p| p.slot).collect();
        assert_eq!(slots, vec![2, 5, 8, 12]);
    }
}
