mod projectile_trails;

use std::collections::{BTreeMap, HashMap};

use bevy::math::{Quat, Vec3};
use haste::valveprotos::common::{CMsgQuaternion, CMsgVector};

use super::{entities::entity_index, particles::ParticleMessage};
use crate::{
    match_state::{
        links::{EffectLink, LinkEndpoint},
        particles::{ControlPointSample, NativeParticleInstance},
        projectiles::Projectile,
    },
};

const CUSTOM_ORIGIN_FOLLOW_ATTACH: i32 = 3;
const POINT_FOLLOW_ATTACH: i32 = 5;
const WORLD_ORIGIN_ATTACH: i32 = 8;
/// Keep released one-shot particle effects alive in snapshots for up to 1.5 seconds (96 ticks).
const RELEASED_TTL_TICKS: i32 = 96;
/// Keep softly destroyed particle effects alive for 1.0 second (64 ticks) so endcaps play.
const STOPPED_TTL_TICKS: i32 = 64;
/// Safety cap on long-lived detached instances.
const MAX_DETACHED: usize = 192;

#[derive(Clone, Copy)]
struct CustomOriginFollow {
    awaiting_spawn_transform: bool,
    resolved_owner: bool,
}

type EntityPose = ([f32; 3], Option<[f32; 4]>);

/// Network identity is valid independently of whether position is visible.
#[derive(Clone, Copy)]
pub(super) struct CpActorStamp {
    pub(super) serial: u32,
    pub(super) visible: bool,
}

fn serial_matches_handle(serial: u32, handle: u32) -> bool {
    serial & 0x3ff == handle >> 14
}

fn pin_binding_serial(bound: &mut Option<u32>, handle: u32, serial: u32) -> bool {
    if !serial_matches_handle(serial, handle) || bound.is_some_and(|earlier| earlier != serial) {
        return false;
    }
    *bound = Some(serial);
    true
}

fn compatible_serial(actor: Option<CpActorStamp>, handle: u32) -> Option<u32> {
    actor.map(|a| a.serial).filter(|&serial| serial_matches_handle(serial, handle))
}

#[derive(Clone, Copy)]
enum CpSource {
    World([f32; 3]),
    Entity {
        handle: u32,
        custom_origin_follow: Option<CustomOriginFollow>,
        bind_fallback: Option<[f32; 3]>,
        // World-space attachment or fallback before the mutable explicit offset.
        last_anchor: Option<[f32; 3]>,
        point_follow_attachment: Option<i32>,
        attachment_offset: Option<AttachmentOffset>,
        explicit_offset: [f32; 3],
    },
}

#[derive(Clone, Copy)]
enum AttachmentOffset {
    World(Vec3),
    ActorRelative { local: Vec3, last_world: Vec3 },
}

impl AttachmentOffset {
    fn new(world: Vec3, point_follow: bool, rotation: Option<Quat>) -> Self {
        if point_follow && let Some(q) = rotation {
            // Recover an actor-relative offset from the world sample. This follows the
            // actor's rotation, but cannot recover an independently animated bone.
            Self::ActorRelative {
                local: q.inverse() * world,
                last_world: world,
            }
        } else {
            Self::World(world)
        }
    }

    fn world_offset(&mut self, rotation: Option<Quat>) -> Vec3 {
        match self {
            Self::World(offset) => *offset,
            Self::ActorRelative { local, last_world } => {
                if let Some(q) = rotation {
                    *last_world = q * *local;
                }
                *last_world
            }
        }
    }
}

fn source_rotation(rotation: Option<[f32; 4]>) -> Option<Quat> {
    let q = Quat::from_array(rotation?);
    let len_sq = q.length_squared();
    (len_sq.is_finite() && len_sq > 1e-8).then(|| q.normalize())
}

#[derive(Clone, Copy)]
struct ControlPointState {
    source: CpSource,
    orientation: [f32; 4],
    has_explicit_orientation: bool,
    // Unknown current rotation must not prove equivalence to another default.
    current_orientation: bool,
    world_current: bool,
    // Pin the full serial for every entity-backed point, not just its ten wire bits.
    bound_serial: Option<u32>,
    resolved_now: bool,
}

impl Default for ControlPointState {
    fn default() -> Self {
        Self {
            source: CpSource::World([0.0; 3]),
            orientation: [0.0, 0.0, 0.0, 1.0],
            has_explicit_orientation: false,
            current_orientation: false,
            world_current: false,
            bound_serial: None,
            resolved_now: false,
        }
    }
}

impl ControlPointState {
    fn observe_anchor_actor(&mut self, handle: u32, actor: Option<CpActorStamp>) -> bool {
        match actor {
            // Identity alone can arrive in an ancillary update before the
            // first usable snapshot. Record it before checking visibility.
            Some(stamp) => pin_binding_serial(&mut self.bound_serial, handle, stamp.serial)
                && stamp.visible,
            // Preserve an unverified, early network fallback when metadata
            // has not arrived yet, but never overwrite an already pinned one.
            None => self.bound_serial.is_none(),
        }
    }

    fn set_world_position(&mut self, position: [f32; 3]) {
        self.source = CpSource::World(position);
        self.world_current = true;
        self.bound_serial = None;
        self.resolved_now = false;
        if !self.has_explicit_orientation {
            self.orientation = Quat::IDENTITY.to_array();
        }
    }
}

struct TrackedInstance {
    id: u64,
    resource: u64,
    start_tick: i32,
    stop_tick: Option<i32>,
    released_tick: Option<i32>,
    owner: Option<u32>,
    visible: bool,
    tint: Option<[u8; 3]>,
    points: BTreeMap<u8, ControlPointState>,
}

impl TrackedInstance {
    fn involves(&self, handle: u32) -> bool {
        if self.owner == Some(handle) {
            return true;
        }
        self.points.values().any(|cp| {
            matches!(cp.source, CpSource::Entity { handle: h, .. } if h == handle)
        })
    }

    fn involves_entity_index(&self, idx: i32) -> bool {
        if self.owner.and_then(entity_index) == Some(idx) {
            return true;
        }
        self.points.values().any(|cp| {
            matches!(cp.source, CpSource::Entity { handle, .. } if entity_index(handle) == Some(idx))
        })
    }

    fn is_expired(&self, tick: i32) -> bool {
        if let Some(stop) = self.stop_tick {
            return tick.saturating_sub(stop) >= STOPPED_TTL_TICKS;
        }
        if let Some(rel) = self.released_tick {
            return tick.saturating_sub(rel) >= RELEASED_TTL_TICKS;
        }
        false
    }

    fn point_is_frozen(&self, point: i32) -> bool {
        self.stop_tick.is_some()
            && point == 0
            && self.points.get(&0).is_some_and(|cp| {
                matches!(
                    cp.source,
                    CpSource::Entity {
                        custom_origin_follow: Some(_),
                        ..
                    }
                )
            })
    }

    fn snapshot(
        &mut self,
        tick: i32,
        resolve: &mut impl FnMut(u32) -> Option<EntityPose>,
        serial_at: &mut impl FnMut(i32) -> Option<u32>,
    ) -> Option<NativeParticleInstance> {
        if self.points.is_empty() {
            return None;
        }
        let paired = self.released_tick.is_none()
            && self.stop_tick.is_none()
            && matches!(
                (self.points.get(&0), self.points.get(&1)),
                (Some(a), Some(b)) if matches!((a.source, b.source),
                    (CpSource::Entity { handle: x, .. }, CpSource::Entity { handle: y, .. })
                        if x != y)
            );
        let mut points = Vec::with_capacity(self.points.len());
        for (&index, cp) in &mut self.points {
            cp.resolved_now = false;
            cp.current_orientation = false;
            let (position, binding_current) = match &mut cp.source {
                CpSource::World(p) => (*p, cp.world_current),
                CpSource::Entity {
                    handle,
                    custom_origin_follow,
                    bind_fallback,
                    last_anchor,
                    point_follow_attachment,
                    attachment_offset,
                    explicit_offset,
                } => {
                    let follow_entity = custom_origin_follow.is_none() || self.stop_tick.is_none();
                    let serial = entity_index(*handle).and_then(&mut *serial_at);
                    // Bind identity before looking up a pose, even for an
                    // offscreen source, a released tail or a non-link CP.
                    let same_lifetime = serial.is_some_and(|serial|
                        pin_binding_serial(&mut cp.bound_serial, *handle, serial)
                    );
                    let pose = (follow_entity && same_lifetime)
                        .then(|| resolve(*handle))
                        .flatten()
                        .filter(|(pos, _)| pos.iter().all(|v| v.is_finite()));
                    let binding_current = pose.is_some();
                    cp.resolved_now = paired && self.visible && index < 2 && binding_current;
                    if let Some((ent_pos, rot)) = pose {
                        if let Some(follow) = custom_origin_follow {
                            follow.resolved_owner = true;
                        }
                        let rot = source_rotation(rot);
                        cp.current_orientation = cp.has_explicit_orientation || rot.is_some();
                        if !cp.has_explicit_orientation && let Some(q) = rot {
                            cp.orientation = q.to_array();
                        }
                        if let Some(fb) = bind_fallback.take() {
                            let offset = Vec3::from_array(fb) - Vec3::from_array(ent_pos);
                            if offset.length_squared() < 128.0 * 128.0 {
                                *attachment_offset = Some(AttachmentOffset::new(
                                    offset,
                                    point_follow_attachment.is_some(),
                                    rot,
                                ));
                            }
                        }
                        let offset = attachment_offset
                            .as_mut()
                            .map_or(Vec3::ZERO, |offset| offset.world_offset(rot));
                        *last_anchor = Some((Vec3::from_array(ent_pos) + offset).to_array());
                    } else if follow_entity
                        && custom_origin_follow.is_some_and(|follow| follow.resolved_owner)
                        && serial.is_some()
                        && !same_lifetime
                    {
                        // A replacement is definitive; a missing pose can recover.
                        self.stop_tick = Some(tick);
                    }
                    let Some(anchor) = *last_anchor else { continue };
                    ((Vec3::from_array(anchor) + Vec3::from_array(*explicit_offset)).to_array(), binding_current)
                }
            };
            if !position.iter().all(|v| v.is_finite()) {
                cp.resolved_now = false;
                continue;
            }
            points.push(ControlPointSample {
                binding_current,
                index,
                position,
                orientation: cp.orientation,
            });
        }
        if points.is_empty() {
            return None;
        }
        Some(NativeParticleInstance {
            id: self.id,
            resource: self.resource,
            start_tick: self.start_tick,
            stop_tick: self.stop_tick,
            released: self.released_tick.is_some(),
            visible: self.visible,
            tint: self.tint,
            points,
        })
    }
}

/// A live, indexed original that an authoritative scoped PM destroy just
/// closed. Detached visual particles can still play their terminal phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ScopedParticleClose {
    pub(super) index: u32,
    pub(super) id: u64,
    pub(super) resource: u64,
    pub(super) owner: Option<u32>,
    pub(super) start_tick: i32,
}

impl TrackedInstance {
    fn scoped_close(&self, index: u32) -> ScopedParticleClose {
        ScopedParticleClose {
            index, id: self.id, resource: self.resource, owner: self.owner, start_tick: self.start_tick,
        }
    }
}

pub(super) struct NativeParticleTracker {
    next_id: u64,
    indexed: BTreeMap<u32, TrackedInstance>,
    detached: Vec<TrackedInstance>,
}

impl Default for NativeParticleTracker {
    fn default() -> Self {
        Self {
            next_id: 1,
            indexed: BTreeMap::new(),
            detached: Vec::new(),
        }
    }
}

impl NativeParticleTracker {
    #[cfg(test)]
    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        self.apply_claimed(tick, packet, false);
    }

    #[cfg(test)]
    fn apply_claimed(&mut self, tick: i32, packet: &ParticleMessage, claimed: bool) {
        let serials = self.fixture_serials();
        self.apply_claimed_with_serials(tick, packet, claimed, |index| serials.get(&index).copied());
    }

    #[cfg(test)]
    pub(super) fn apply_claimed_with_serials(
        &mut self,
        tick: i32,
        packet: &ParticleMessage,
        claimed: bool,
        serial_at: impl Fn(i32) -> Option<u32>,
    ) {
        self.apply_claimed_with_scope_receipt(tick, packet, claimed, serial_at, |_| {});
    }

    #[cfg(test)]
    fn apply_claimed_with_scope_receipt(
        &mut self,
        tick: i32,
        packet: &ParticleMessage,
        claimed: bool,
        serial_at: impl Fn(i32) -> Option<u32>,
        on_close: impl FnMut(ScopedParticleClose),
    ) {
        self.apply_claimed_with_actor_stamps(tick, packet, claimed, |index|
            serial_at(index).map(|serial| CpActorStamp { serial, visible: true }),
            on_close,
        );
    }

    pub(super) fn apply_claimed_with_actor_stamps(
        &mut self,
        tick: i32,
        packet: &ParticleMessage,
        claimed: bool,
        actor_at: impl Fn(i32) -> Option<CpActorStamp>,
        mut on_close: impl FnMut(ScopedParticleClose),
    ) {
        let stamp_for = |handle| entity_index(handle).and_then(&actor_at);
        match packet.kind {
            8 => {
                // DESTROY_INVOLVING
                if let Some(ev) = &packet.destroy_involving
                    && let Some(handle) = ev.handle.filter(|&h| entity_index(h).is_some())
                {
                    self.finish_scope(tick, ev.immediate, |inst| inst.involves(handle), &mut on_close);
                }
                return;
            }
            14 => {
                // UPDATE_ENTITY_POSITION
                if let Some(ev) = &packet.update_entity_pos
                    && let Some(handle) = ev.handle.filter(|&h| entity_index(h).is_some())
                {
                    let actor = stamp_for(handle);
                    let pos = ev.position.and_then(valid_vec);
                    for inst in self.indexed.values_mut().chain(&mut self.detached) {
                        for cp in inst.points.values_mut() {
                            if matches!(cp.source, CpSource::Entity { handle: h, .. } if h == handle)
                                && cp.observe_anchor_actor(handle, actor)
                                && let Some(pos) = pos
                                && let CpSource::Entity { custom_origin_follow, last_anchor, .. } = &mut cp.source
                                && (custom_origin_follow.is_none() || inst.stop_tick.is_none())
                            {
                                *last_anchor = Some(pos);
                            }
                        }
                    }
                }
                return;
            }
            23 => {
                // DESTROY_NAMED
                if let Some(ev) = &packet.destroy_named {
                    let matches = |inst: &TrackedInstance| {
                        inst.resource == ev.resource
                            && (ev.owner.is_none() || inst.owner == ev.owner)
                    };
                    self.finish_scope(tick, ev.immediate, matches, &mut on_close);
                }
                return;
            }
            _ => {}
        }

        let Some(index) = packet.index else { return };
        match packet.kind {
            0 => {
                // CREATE
                if let Some(mut old) = self.indexed.remove(&index) {
                    if old.stop_tick.is_none() {
                        old.stop_tick = Some(tick);
                    }
                    self.push_detached(old);
                }
                let Some(create) = &packet.create else { return };
                // A separate tracker may have acquired this specific CREATE, never its
                // preceding lifetime at the same network index.
                if claimed {
                    return;
                }
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1);
                let mut points = BTreeMap::new();
                let owner = create.owner.filter(|&h| entity_index(h).is_some());
                if create.attach_type != Some(WORLD_ORIGIN_ATTACH)
                    && let Some(handle) = owner
                {
                    points.insert(
                        0,
                        ControlPointState {
                            source: CpSource::Entity {
                                handle,
                                custom_origin_follow: (create.attach_type
                                    == Some(CUSTOM_ORIGIN_FOLLOW_ATTACH))
                                .then_some(CustomOriginFollow {
                                    awaiting_spawn_transform: true,
                                    resolved_owner: false,
                                }),
                                bind_fallback: None,
                                last_anchor: None,
                                point_follow_attachment: None,
                                attachment_offset: None,
                                explicit_offset: [0.0; 3],
                            },
                            orientation: [0.0, 0.0, 0.0, 1.0],
                            bound_serial: compatible_serial(stamp_for(handle), handle),
                            ..Default::default()
                        },
                    );
                }
                self.indexed.insert(
                    index,
                    TrackedInstance {
                        id,
                        resource: create.resource,
                        start_tick: tick,
                        stop_tick: None,
                        released_tick: None,
                        owner,
                        visible: true,
                        tint: None,
                        points,
                    },
                );
            }
            1 => {
                // UPDATE (position)
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(up) = &packet.update_pos
                    && (0..64).contains(&up.point)
                    && !inst.point_is_frozen(up.point)
                    && let Some(pos) = up.position.and_then(valid_vec)
                {
                    let cp = inst.points.entry(up.point as u8).or_default();
                    cp.set_world_position(pos);
                }
            }
            4 => {
                // UPDATE_FALLBACK
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(up) = &packet.update_fallback
                    && (0..64).contains(&up.point)
                {
                    let index = up.point as u8;
                    let frozen = inst.point_is_frozen(up.point);
                    if let Some(cp) = inst.points.get_mut(&index)
                        && let CpSource::Entity { handle, .. } = cp.source
                        && !cp.observe_anchor_actor(handle, stamp_for(handle))
                    {
                        return;
                    }
                    if !frozen && let Some(pos) = up.position.and_then(valid_vec) {
                        let cp = inst.points.entry(index).or_default();
                        match &mut cp.source {
                            CpSource::Entity { last_anchor, .. } => *last_anchor = Some(pos),
                            CpSource::World(w) => {
                                *w = pos;
                                cp.world_current = false;
                            }
                        }
                    }
                }
            }
            5 => {
                // UPDATE_ENT
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(bind) = &packet.bind
                    && (0..64).contains(&bind.point)
                    && !inst.point_is_frozen(bind.point)
                {
                    let pt = bind.point as u8;
                    let fallback = bind.fallback.and_then(valid_vec);
                    let explicit_offset = bind
                        .offset_position
                        .and_then(valid_vec)
                        .unwrap_or([0.0; 3]);
                    if let Some(handle) = bind.handle.filter(|&h| entity_index(h).is_some()) {
                        let mut previous = inst.points.get_mut(&pt).filter(|cp|
                            matches!(cp.source, CpSource::Entity { handle: h, .. } if h == handle)
                        );
                        let actor = stamp_for(handle);
                        if previous.as_deref_mut().is_some_and(|cp| !cp.observe_anchor_actor(handle, actor)) {
                            return;
                        }
                        let previous = previous.as_deref();
                        let bound_serial = previous.and_then(|cp| cp.bound_serial)
                            .or_else(|| compatible_serial(actor, handle));
                        let prior_anchor = previous.and_then(|cp| match cp.source {
                            CpSource::Entity { last_anchor, .. } => last_anchor,
                            CpSource::World(_) => None,
                        });
                        inst.points.insert(
                            pt,
                            ControlPointState {
                                source: CpSource::Entity {
                                    handle,
                                    custom_origin_follow: None,
                                    bind_fallback: fallback,
                                    last_anchor: fallback.or(prior_anchor),
                                    point_follow_attachment: bind.attachment.filter(|&index| {
                                        bind.attach_type == Some(POINT_FOLLOW_ATTACH) && index > 0
                                    }),
                                    attachment_offset: None,
                                    explicit_offset,
                                },
                                orientation: [0.0, 0.0, 0.0, 1.0],
                                bound_serial,
                                ..Default::default()
                            },
                        );
                    } else if let Some(position) = fallback.map(|anchor|
                        (Vec3::from_array(anchor) + Vec3::from_array(explicit_offset)).to_array()
                    ).filter(|point| point.iter().all(|v| v.is_finite())) {
                        inst.points.insert(
                            pt,
                            ControlPointState {
                                source: CpSource::World(position),
                                ..Default::default()
                            },
                        );
                    } else if let Some(cp) = inst.points.get_mut(&pt)
                        && let CpSource::Entity { last_anchor, explicit_offset, .. } = cp.source
                    {
                        // An explicit unbind, even with no usable fallback, is not
                        // a temporary PVS loss. Freeze only this point at its last
                        // accepted position; never keep following a cleared handle.
                        let frozen = last_anchor.map(|anchor|
                            Vec3::from_array(anchor) + Vec3::from_array(explicit_offset)
                        ).filter(|point| point.is_finite());
                        if let Some(anchor) = frozen {
                            cp.source = CpSource::World(anchor.to_array());
                            cp.world_current = false;
                            cp.bound_serial = None;
                            cp.resolved_now = false;
                        } else {
                            inst.points.remove(&pt);
                        }
                    }
                }
            }
            6 => {
                // UPDATE_OFFSET
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(off) = &packet.update_offset
                    && (0..64).contains(&off.point)
                {
                    let frozen = inst.point_is_frozen(off.point);
                    if let Some(cp) = inst.points.get_mut(&(off.point as u8)) {
                        if let CpSource::Entity { handle, .. } = cp.source
                            && !cp.observe_anchor_actor(handle, stamp_for(handle))
                        {
                            return;
                        }
                        let Some(vec) = off.origin_offset.and_then(valid_vec).filter(|_| !frozen)
                            else { return };
                        match &mut cp.source {
                            CpSource::Entity {
                                explicit_offset, ..
                            } => *explicit_offset = vec,
                            CpSource::World(w) => {
                                w[0] += vec[0];
                                w[1] += vec[1];
                                w[2] += vec[2];
                            }
                        }
                    }
                }
            }
            7 => {
                // DESTROY
                if let Some(mut inst) = self.indexed.remove(&index) {
                    let immediate = packet
                        .destroy
                        .as_ref()
                        .is_some_and(|ev| ev.immediate);
                    if !immediate {
                        // A prior scoped stop or entity deletion already started this tail.
                        inst.stop_tick.get_or_insert(tick);
                        self.push_detached(inst);
                    }
                }
            }
            9 => {
                // RELEASE
                if let Some(mut inst) = self.indexed.remove(&index) {
                    inst.released_tick = Some(tick);
                    self.push_detached(inst);
                }
            }
            11 => {
                // SHOULD_DRAW
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(vis) = &packet.visibility
                {
                    inst.visible = vis.draw;
                }
            }
            22 => {
                // SET_SCENE_OBJECT_TINT_AND_DESAT
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(td) = &packet.tint_and_desat
                    && let Some(t) = td.tint
                {
                    inst.tint = Some([(t & 0xff) as u8, ((t >> 8) & 0xff) as u8, ((t >> 16) & 0xff) as u8]);
                }
            }
            27 => {
                // UPDATE_TRANSFORM
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(tr) = &packet.transform
                    && (0..64).contains(&tr.point)
                {
                    let frozen = inst.point_is_frozen(tr.point);
                    let position = tr.position.and_then(valid_vec);
                    let cp = inst.points.entry(tr.point as u8).or_default();
                    if let CpSource::Entity { handle, custom_origin_follow, .. } = cp.source {
                        // Only the first CUSTOMORIGIN_FOLLOW position is an
                        // owner fallback. Other valid positions are explicit
                        // world writes, and detach without consulting that owner.
                        let spawn_fallback = tick == inst.start_tick
                            && custom_origin_follow.is_some_and(|f| f.awaiting_spawn_transform);
                        if (frozen || position.is_none() || spawn_fallback)
                            && !cp.observe_anchor_actor(handle, stamp_for(handle))
                        {
                            return;
                        }
                    }
                    if frozen {
                        return;
                    }
                    if let Some(pos) = position {
                        // CREATE's CUSTOMORIGIN_FOLLOW CP0 can arrive with the previous
                        // owner pose. Seed only the missing-pose fallback, never an offset.
                        if tick == inst.start_tick
                            && let CpSource::Entity {
                                custom_origin_follow: Some(follow),
                                last_anchor,
                                ..
                            } = &mut cp.source
                            && follow.awaiting_spawn_transform
                        {
                            follow.awaiting_spawn_transform = false;
                            if !follow.resolved_owner {
                                *last_anchor = Some(pos);
                            }
                        } else {
                            cp.set_world_position(pos);
                        }
                    }
                    if let Some(q) = tr.orientation.and_then(valid_quat) {
                        cp.orientation = q;
                        cp.has_explicit_orientation = true;
                    }
                }
            }
            _ => {}
        }
    }

    fn finish_scope(
        &mut self,
        tick: i32,
        immediate: bool,
        matches: impl Fn(&TrackedInstance) -> bool,
        on_close: &mut impl FnMut(ScopedParticleClose),
    ) {
        if immediate {
            self.indexed.retain(|&index, instance| {
                if !matches(instance) {
                    return true;
                }
                if instance.stop_tick.is_none() {
                    on_close(instance.scoped_close(index));
                }
                false
            });
            self.detached.retain(|instance| !matches(instance));
        } else {
            for (&index, instance) in &mut self.indexed {
                if instance.stop_tick.is_none() && matches(instance) {
                    instance.stop_tick = Some(tick);
                    on_close(instance.scoped_close(index));
                }
            }
            for instance in &mut self.detached {
                if instance.stop_tick.is_none() && matches(instance) {
                    instance.stop_tick = Some(tick);
                }
            }
        }
    }

    pub(super) fn entity_deleted(&mut self, tick: i32, idx: i32) {
        for inst in self.indexed.values_mut().chain(&mut self.detached) {
            if inst.involves_entity_index(idx) && inst.stop_tick.is_none() {
                inst.stop_tick = Some(tick);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn snapshot_with_serials(
        &mut self,
        tick: i32,
        resolve: impl FnMut(u32) -> Option<EntityPose>,
        serial_at: impl FnMut(i32) -> Option<u32>,
    ) -> Vec<NativeParticleInstance> {
        self.snapshot_and_claim_projectile_trails(tick, resolve, serial_at, &mut [])
    }

    pub(super) fn snapshot_and_claim_projectile_trails(
        &mut self,
        tick: i32,
        mut resolve: impl FnMut(u32) -> Option<EntityPose>,
        mut serial_at: impl FnMut(i32) -> Option<u32>,
        projectiles: &mut [Projectile],
    ) -> Vec<NativeParticleInstance> {
        self.indexed.retain(|_, inst| !inst.is_expired(tick));
        self.detached.retain(|inst| !inst.is_expired(tick));
        let mut out = Vec::with_capacity(self.indexed.len() + self.detached.len());
        let mut claims = projectile_trails::Claims::default();
        for inst in self.indexed.values_mut() {
            let snap = inst.snapshot(tick, &mut resolve, &mut serial_at);
            claims.observe(inst, snap.as_ref(), projectiles);
            out.extend(snap);
        }
        claims.assign(projectiles);
        for inst in &mut self.detached {
            if let Some(snap) = inst.snapshot(tick, &mut resolve, &mut serial_at) {
                out.push(snap);
            }
        }
        out
    }

    /// A diagnostic projection of the current native snapshot, never a second visual.
    /// Fallback positions may keep the underlying VPCF alive but do not prove a live
    /// link. Only paired entity CPs resolved this frame with the same full serial do.
    pub(super) fn links(&self, pawn_slots: &HashMap<u32, u8>) -> Vec<EffectLink> {
        self.indexed.iter().filter_map(|(&index, inst)| {
            if !inst.visible || inst.stop_tick.is_some() {
                return None;
            }
            let endpoint = |point| {
                let cp = inst.points.get(&point)?;
                let CpSource::Entity {
                    handle, last_anchor: Some(anchor), attachment_offset, explicit_offset, ..
                } = cp.source else { return None };
                cp.resolved_now.then(|| LinkEndpoint {
                    handle,
                    slot: pawn_slots.get(&handle).copied(),
                    position: (Vec3::from_array(anchor) + Vec3::from_array(explicit_offset)).to_array(),
                    attachment_sample: attachment_offset.is_some(),
                })
            };
            Some(EffectLink {
                index,
                id: inst.id,
                resource: inst.resource,
                start_tick: inst.start_tick,
                source: endpoint(0)?,
                target: endpoint(1)?,
            })
        }).collect()
    }

    #[cfg(test)]
    fn snapshot(
        &mut self,
        tick: i32,
        resolve: impl FnMut(u32) -> Option<EntityPose>,
    ) -> Vec<NativeParticleInstance> {
        let serials = self.fixture_serials();
        self.snapshot_with_serials(tick, resolve, |index| serials.get(&index).copied())
    }

    #[cfg(test)]
    fn fixture_serials(&self) -> HashMap<i32, u32> {
        // Pure synthetic fixtures supply positions without an entity context;
        // derive matching serials only for these test helpers.
        let mut serials = HashMap::new();
        for inst in self.indexed.values().chain(&self.detached) {
            for cp in inst.points.values() {
                if let CpSource::Entity { handle, .. } = cp.source
                    && let Some(index) = entity_index(handle)
                {
                    serials.entry(index).or_insert(cp.bound_serial.unwrap_or(handle >> 14));
                }
            }
        }
        serials
    }

    fn push_detached(&mut self, inst: TrackedInstance) {
        if self.detached.len() >= MAX_DETACHED {
            self.detached.remove(0);
        }
        self.detached.push(inst);
    }
}

fn valid_vec(v: CMsgVector) -> Option<[f32; 3]> {
    let arr = [v.x(), v.y(), v.z()];
    arr.iter().all(|f| f.is_finite()).then_some(arr)
}

fn valid_quat(q: CMsgQuaternion) -> Option<[f32; 4]> {
    let arr = [q.x(), q.y(), q.z(), q.w()];
    if !arr.iter().all(|f| f.is_finite()) {
        return None;
    }
    let len_sq = arr[0] * arr[0] + arr[1] * arr[1] + arr[2] * arr[2] + arr[3] * arr[3];
    if len_sq.is_finite() && len_sq > 1e-8 {
        let inv = 1.0 / len_sq.sqrt();
        Some([arr[0] * inv, arr[1] * inv, arr[2] * inv, arr[3] * inv])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source2_resource::resource_id;
    use crate::ingest::source2::particles::{Bind, Create, ParticleMessage, UpdateEntityPos};

    fn vec3(x: f32, y: f32, z: f32) -> CMsgVector {
        CMsgVector {
            x: Some(x),
            y: Some(y),
            z: Some(z),
            w: None,
        }
    }

    #[test]
    fn quaternion_validation_rejects_an_overflowing_norm_without_losing_real_rotation() {
        let q = |[x, y, z, w]: [f32; 4]| CMsgQuaternion {
            x: Some(x),
            y: Some(y),
            z: Some(z),
            w: Some(w),
        };
        assert_eq!(valid_quat(CMsgQuaternion::default()), None);
        for bad in [
            [0.; 4],
            [0., f32::NAN, 0., 1.],
            [0., f32::INFINITY, 0., 1.],
            [f32::MAX, 0., 0., 1.],
        ] {
            assert_eq!(valid_quat(q(bad)), None, "{bad:?}");
        }
        let identity = [0., 0., 0., 1.];
        assert_eq!(valid_quat(q(identity)), Some(identity));
        let non_unit = valid_quat(q([0., 0., -3., 4.])).expect("finite positive norm");
        assert!(
            Quat::from_array(non_unit).abs_diff_eq(Quat::from_xyzw(0., 0., -0.6, 0.8), 1e-6)
        );
        // Preserve the actual distinct stored World PM rotation (Air Dash #82682).
        let wire = [0., 0., 0.017_179_713, 0.999_852_4];
        let normalized = Quat::from_array(valid_quat(q(wire)).unwrap());
        assert!(normalized.abs_diff_eq(Quat::from_array(wire).normalize(), 1e-6));
    }

    const MOVING_OWNER: u32 = (756 << 14) | 2918;

    fn create_with_owner(attach_type: i32) -> ParticleMessage {
        ParticleMessage {
            kind: 0,
            index: Some(1),
            create: Some(Create {
                resource: 123,
                owner: Some(MOVING_OWNER),
                attach_type: Some(attach_type),
            }),
            ..Default::default()
        }
    }

    fn transform(point: i32, x: f32) -> ParticleMessage {
        use crate::ingest::source2::particles::ControlPointTransform;

        ParticleMessage {
            kind: 27,
            index: Some(1),
            transform: Some(ControlPointTransform {
                point,
                position: Some(vec3(x, 1.0, 1.0)),
                orientation: Some(CMsgQuaternion {
                    x: Some(1.0),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn saved_air_dash_transform_order_separates_explicit_rotation_from_position_only() {
        use crate::ingest::source2::particles::ControlPointTransform;
        use prost::Message as _;

        // Two separate saved #145 lifetimes; all callbacks are at their CREATE tick.
        // Payload receipt: reference-events.ndjson SHA-256 94a9dd78…d716.
        const RESOURCE: u64 = 0xe547_8529_6799_1093;
        let callbacks = |tick, index, owner, anchor: [f32; 3], strength, rotation: Option<[f32; 4]>| {
            let dispatch = |tracker: &mut NativeParticleTracker, at, msg: ParticleMessage| {
                let wire = msg.encode_to_vec();
                let decoded = ParticleMessage::decode(wire.as_slice()).unwrap();
                tracker.apply_claimed_with_actor_stamps(at, &decoded, false, |_| None, |_| {});
            };
            let bind = |point, attach_type, attachment, fallback| ParticleMessage {
                kind: 5, index: Some(index), bind: Some(Bind {
                    point, handle: Some(owner), attach_type: Some(attach_type),
                    attachment: Some(attachment), fallback, ..Default::default()
                }), ..Default::default()
            };
            let transform = |point, pos: [f32; 3], q: Option<[f32; 4]>| ParticleMessage {
                kind: 27, index: Some(index), transform: Some(ControlPointTransform {
                    point, position: Some(vec3(pos[0], pos[1], pos[2])),
                    orientation: q.map(|[x, y, z, w]| CMsgQuaternion {
                        x: Some(x), y: Some(y), z: Some(z), w: Some(w),
                    }),
                }), ..Default::default()
            };
            let mut tracker = NativeParticleTracker::default();
            dispatch(&mut tracker, tick, ParticleMessage {
                kind: 0, index: Some(index), create: Some(Create {
                    resource: RESOURCE, owner: Some(owner), attach_type: Some(2),
                }), ..Default::default()
            });
            dispatch(&mut tracker, tick, bind(0, 1, 0, None));
            dispatch(&mut tracker, tick, bind(1, 5, 3, Some(vec3(anchor[0], anchor[1], anchor[2]))));
            // An incomplete prefix has no CP2, let alone an authoritative rotation.
            assert!(!tracker.indexed[&index].points.contains_key(&2));
            dispatch(&mut tracker, tick, transform(2, anchor, rotation));
            dispatch(&mut tracker, tick, transform(3, [strength, 1., 1.], None));
            dispatch(&mut tracker, tick, ParticleMessage {
                kind: 9, index: Some(index), ..Default::default()
            });
            assert!(!tracker.indexed.contains_key(&index));
            // A late kind-27 on the retired network index cannot alter the detached life.
            dispatch(&mut tracker, tick + 1, transform(2, [100.; 3], Some([1., 0., 0., 0.])));

            let frames = tracker.snapshot_with_serials(tick + 1, |_| None, |_| None);
            let [frame] = frames.as_slice() else { panic!("released life must survive the seal") };
            assert!(frame.released && frame.visible);
            assert_eq!((frame.start_tick, frame.resource), (tick, RESOURCE));
            let p = |index| frame.points.iter().find(|p| p.index == index).unwrap();
            assert!(frame.points.iter().all(|p| p.index != 10));
            assert_eq!(p(1).position, anchor);
            assert!(!p(1).binding_current);
            assert_eq!(p(2).position, anchor);
            assert!(p(2).binding_current && p(3).binding_current);
            assert_eq!(p(3).position, [strength, 1., 1.]);
            assert_eq!(p(3).orientation, Quat::IDENTITY.to_array());
            assert!(!tracker.detached[0].points[&3].has_explicit_orientation);
            (p(2).orientation, tracker.detached[0].points[&2].has_explicit_orientation)
        };

        for (tick, index, owner, anchor, strength, q) in [
            (112199, 82682, 12288084, [7055.875, 3036.125, 684.84375],
             1., [0., 0., 0.017_179_713, 0.999_852_4]),
            (112750, 83107, 3473504, [-5692.40625, -5737.25, 889.59375],
             0.91, [0., 0., 0.741_866_2, 0.670_548]),
        ] {
            let (sample, explicit) = callbacks(tick, index, owner, anchor, strength, Some(q));
            assert!(explicit);
            assert!(Quat::from_array(sample).dot(Quat::from_array(q).normalize()).abs() > 0.99999);
            assert_ne!(sample, Quat::IDENTITY.to_array());
        }

        // Three synthetic substitutions around the same ordered captured callback:
        // real identity is admissible, position-only identity and a zero quaternion are not.
        let identity = Quat::IDENTITY.to_array();
        let same = |q| callbacks(112199, 82682, 12288084, [7055.875, 3036.125, 684.84375], 1., q);
        assert_eq!(same(Some(identity)), (identity, true));
        assert_eq!(same(None), (identity, false));
        assert_eq!(same(Some([0.; 4])), (identity, false));
        // Snapshot currently exposes the same numeric rotation and current position
        // in all three cases. This documents the input seam, not a new viewer policy.
    }

    #[test]
    fn custom_origin_follow_uses_the_spawn_transform_only_as_a_fallback() {
        let mut tracker = NativeParticleTracker::default();
        tracker.apply(1, &create_with_owner(3));
        tracker.apply(1, &transform(0, 10.0));
        tracker.apply(1, &transform(1, 236.0));
        let spawn = tracker.snapshot(1, |_| None);
        assert_eq!(spawn[0].points[0].position, [10.0, 1.0, 1.0]);

        // A one-tick lag at spawn is not an attachment offset.
        let poses = [
            (1, Some(12.0), 12.0),
            (2, None, 12.0),
            (3, Some(25.0), 25.0),
        ];
        for (tick, x, expected) in poses {
            let frame = tracker.snapshot(tick, |handle| {
                assert_eq!(handle, MOVING_OWNER);
                x.map(|x| ([x, 2.0, 3.0], Some(Quat::IDENTITY.to_array())))
            });
            let points = &frame[0].points;
            assert_eq!(points[0].position, [expected, 2.0, 3.0]);
            assert_eq!(points[0].orientation, [1.0, 0.0, 0.0, 0.0]);
            assert_eq!(points[1].position, [236.0, 1.0, 1.0]);
        }
    }

    #[test]
    fn custom_origin_follow_seed_survives_earlier_position_packets() {
        use crate::ingest::source2::particles::UpdatePos;

        let earlier = [
            ParticleMessage {
                kind: 14,
                update_entity_pos: Some(UpdateEntityPos {
                    handle: Some(MOVING_OWNER),
                    position: Some(vec3(50.0, 60.0, 70.0)),
                }),
                ..Default::default()
            },
            ParticleMessage {
                kind: 4,
                index: Some(1),
                update_fallback: Some(UpdatePos {
                    point: 0,
                    position: Some(vec3(50.0, 60.0, 70.0)),
                }),
                ..Default::default()
            },
        ];
        for packet in earlier {
            let mut tracker = NativeParticleTracker::default();
            tracker.apply(1, &create_with_owner(3));
            tracker.apply(1, &packet);
            tracker.apply(1, &transform(0, 10.0));

            let fallback = tracker.snapshot(1, |_| None);
            assert_eq!(fallback[0].points[0].position, [10.0, 1.0, 1.0]);
            let origin = [12.0, 2.0, 3.0];
            let resolved = tracker.snapshot(2, |_| Some((origin, None)));
            assert_eq!(
                resolved[0].points[0].position, origin,
                "kind {}",
                packet.kind
            );
        }
    }

    #[test]
    fn custom_origin_follow_ignores_late_cp0_updates_after_stop() {
        use crate::ingest::source2::particles::{UpdateOffset, UpdatePos};

        let pos = Some(vec3(40.0, 50.0, 60.0));
        let mut late_transform = transform(0, 100.0);
        late_transform.transform.as_mut().unwrap().orientation = Some(CMsgQuaternion {
            y: Some(1.0),
            ..Default::default()
        });
        let late = [
            ParticleMessage {
                kind: 1,
                index: Some(1),
                update_pos: Some(UpdatePos {
                    point: 0,
                    position: pos,
                }),
                ..Default::default()
            },
            ParticleMessage {
                kind: 4,
                index: Some(1),
                update_fallback: Some(UpdatePos {
                    point: 0,
                    position: pos,
                }),
                ..Default::default()
            },
            ParticleMessage {
                kind: 5,
                index: Some(1),
                bind: Some(Bind {
                    point: 0,
                    handle: Some(MOVING_OWNER + (1 << 14)),
                    fallback: pos,
                    ..Default::default()
                }),
                ..Default::default()
            },
            ParticleMessage {
                kind: 6,
                index: Some(1),
                update_offset: Some(UpdateOffset {
                    point: 0,
                    origin_offset: pos,
                }),
                ..Default::default()
            },
            late_transform,
        ];
        for packet in late {
            let mut tracker = NativeParticleTracker::default();
            tracker.apply(1, &create_with_owner(3));
            tracker.apply(1, &transform(0, 10.0));
            let origin = [12.0, 2.0, 3.0];
            let active = tracker.snapshot(1, |_| Some((origin, None)));
            tracker.entity_deleted(2, 2918);
            tracker.apply(2, &packet);
            let tail = tracker.snapshot(2, |_| None);
            assert_eq!(tail[0].stop_tick, Some(2));
            assert_eq!(tail[0].points[0].position, origin, "kind {}", packet.kind);
            assert_eq!(
                tail[0].points[0].orientation,
                active[0].points[0].orientation
            );
        }
    }

    #[test]
    fn custom_origin_follow_serial_replacement_is_not_a_temporary_pose_gap() {
        let mut tracker = NativeParticleTracker::default();
        tracker.apply(1, &create_with_owner(3));
        tracker.apply(1, &transform(0, 10.0));

        let replaced = |idx| {
            assert_eq!(idx, 2918);
            Some((MOVING_OWNER >> 14) + 1)
        };
        // A fallback alone does not establish that the binding ever resolved.
        let pending = tracker.snapshot_with_serials(1, |_| None, replaced);
        assert_eq!(pending[0].stop_tick, None);
        assert_eq!(pending[0].points[0].position, [10.0, 1.0, 1.0]);

        let last = [30.0, 20.0, 10.0];
        let resolved = tracker.snapshot(2, |_| Some((last, None)));
        assert_eq!(resolved[0].points[0].position, last);
        let absent = tracker.snapshot_with_serials(3, |_| None, |_| None);
        assert_eq!(absent[0].stop_tick, None);
        assert_eq!(absent[0].points[0].position, last);

        // A pose for the right serial may also be temporarily unavailable.
        let hidden = tracker.snapshot_with_serials(
            4,
            |_| None,
            |idx| {
                assert_eq!(idx, 2918);
                Some(MOVING_OWNER >> 14)
            },
        );
        assert_eq!(hidden[0].stop_tick, None);
        assert_eq!(hidden[0].points[0].position, last);

        let moved = [31.0, 21.0, 11.0];
        let resumed = tracker.snapshot(5, |_| Some((moved, None)));
        assert_eq!(resumed[0].points[0].position, moved);
        let reused = tracker.snapshot_with_serials(6, |_| None, replaced);
        assert_eq!(reused[0].id, resolved[0].id);
        assert_eq!(reused[0].stop_tick, Some(6));
        assert_eq!(reused[0].points[0].position, moved);
        let tail = tracker.snapshot(7, |_| panic!("a stopped binding must not resolve"));
        assert_eq!(tail[0].points[0].position, moved);
        assert!(tracker.snapshot(6 + STOPPED_TTL_TICKS, |_| None).is_empty());
    }

    #[test]
    fn custom_origin_follow_freezes_on_delete_or_particle_index_reuse() {
        for deleted in [true, false] {
            let mut tracker = NativeParticleTracker::default();
            tracker.apply(1, &create_with_owner(3));
            tracker.apply(1, &transform(0, 10.0));
            let last = [30.0, 20.0, 10.0];
            let id = tracker.snapshot(1, |_| Some((last, None)))[0].id;
            if deleted {
                tracker.entity_deleted(2, 2918);
            } else {
                tracker.apply(2, &create_with_owner(3));
            }
            tracker.apply(
                2,
                &ParticleMessage {
                    kind: 14,
                    update_entity_pos: Some(UpdateEntityPos {
                        handle: Some(MOVING_OWNER),
                        position: Some(vec3(50.0, 60.0, 70.0)),
                    }),
                    ..Default::default()
                },
            );
            let frame = tracker.snapshot(2, |_| Some(([999.0; 3], None)));
            let tail = frame.iter().find(|p| p.id == id).unwrap();
            assert_eq!(tail.stop_tick, Some(2));
            assert_eq!(tail.points[0].position, last);
        }
    }

    #[test]
    fn custom_origin_follow_does_not_override_later_transforms_or_world_origins() {
        for (attach_type, tick, seeded) in [
            (3, 1, true),
            (3, 2, true),
            (3, 2, false),
            (WORLD_ORIGIN_ATTACH, 1, false),
            (1, 1, false),
        ] {
            let mut tracker = NativeParticleTracker::default();
            tracker.apply(1, &create_with_owner(attach_type));
            if seeded {
                tracker.apply(1, &transform(0, 10.0));
            }
            tracker.apply(tick, &transform(0, 45.0));
            let frame = tracker.snapshot(3, |_| Some(([999.0; 3], None)));
            assert_eq!(frame[0].points[0].position, [45.0, 1.0, 1.0]);
        }
    }

    #[test]
    fn entity_cp_caches_last_pos_and_preserves_attachment_offset() {
        let mut tracker = NativeParticleTracker::default();
        let resource = resource_id("particles/generic/spirit_xp_earned.vpcf");
        let handle = 10u32;

        // CREATE + UPDATE_ENT with bind fallback 20 units above entity
        tracker.apply(
            1,
            &ParticleMessage {
                kind: 0,
                index: Some(1),
                create: Some(Create {
                    resource,
                    owner: Some(handle),
                    attach_type: Some(0),
                }),
                ..Default::default()
            },
        );
        tracker.apply(
            1,
            &ParticleMessage {
                kind: 5,
                index: Some(1),
                bind: Some(Bind {
                    point: 0,
                    handle: Some(handle),
                    fallback: Some(vec3(100.0, 200.0, 70.0)),
                    offset_position: None,
                    attach_type: None,
                    attachment: None,
                }),
                ..Default::default()
            },
        );

        // First snapshot resolves entity at (100, 200, 50) -> infers attachment_offset (0, 0, 20)
        let s1 = tracker.snapshot(1, |_| Some(([100.0, 200.0, 50.0], None)));
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0].points[0].position, [100.0, 200.0, 70.0]);

        // UPDATE_ENTITY_POSITION (kind 14) must NOT corrupt attachment_offset when entity still resolves
        tracker.apply(
            2,
            &ParticleMessage {
                kind: 14,
                update_entity_pos: Some(UpdateEntityPos {
                    handle: Some(handle),
                    position: Some(vec3(110.0, 200.0, 50.0)),
                }),
                ..Default::default()
            },
        );
        let s2 = tracker.snapshot(2, |_| Some(([120.0, 200.0, 50.0], None)));
        assert_eq!(s2[0].points[0].position, [120.0, 200.0, 70.0]);

        // When the entity is deleted, the effect keeps playing at its cached anchor.
        tracker.entity_deleted(3, 10);
        let s3 = tracker.snapshot(3, |_| None);
        assert_eq!(s3.len(), 1);
        assert_eq!(s3[0].points[0].position, [120.0, 200.0, 70.0]);
    }

    fn tracker_with_entity_cp() -> NativeParticleTracker {
        let mut tracker = NativeParticleTracker::default();
        tracker.apply(
            1,
            &ParticleMessage {
                kind: 0,
                index: Some(1),
                create: Some(Create {
                    resource: resource_id("particles/generic/spirit_xp_earned.vpcf"),
                    owner: Some(10),
                    attach_type: Some(1),
                }),
                ..Default::default()
            },
        );
        tracker
    }

    #[test]
    fn entity_cp_applies_the_current_offset_once_across_pose_gaps() {
        use crate::ingest::source2::particles::UpdateOffset;

        let mut tracker = tracker_with_entity_cp();
        tracker.apply(
            1,
            &ParticleMessage {
                kind: 5,
                index: Some(1),
                bind: Some(Bind {
                    point: 0,
                    handle: Some(10),
                    fallback: Some(vec3(16.0, 0.0, 8.0)),
                    offset_position: Some(vec3(3.0, 0.0, 0.0)),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let sample = |tracker: &mut NativeParticleTracker, tick, x: Option<f32>| {
            tracker.snapshot(tick, |_| x.map(|x| ([x, 0.0, 0.0], None)))[0].points[0].position
        };
        assert_eq!(sample(&mut tracker, 1, None), [19.0, 0.0, 8.0]);
        assert_eq!(sample(&mut tracker, 2, Some(0.0)), [19.0, 0.0, 8.0]);
        assert_eq!(sample(&mut tracker, 3, Some(100.0)), [119.0, 0.0, 8.0]);
        assert_eq!(sample(&mut tracker, 4, None), [119.0, 0.0, 8.0]);
        tracker.apply(
            5,
            &ParticleMessage {
                kind: 6,
                index: Some(1),
                update_offset: Some(UpdateOffset {
                    point: 0,
                    origin_offset: Some(vec3(-2.0, 0.0, 0.0)),
                }),
                ..Default::default()
            },
        );
        assert_eq!(sample(&mut tracker, 5, None), [114.0, 0.0, 8.0]);
        assert_eq!(sample(&mut tracker, 6, Some(110.0)), [124.0, 0.0, 8.0]);
    }

    #[test]
    fn entity_cp_rotation_respects_explicit_transforms_and_rebinding() {
        use crate::ingest::source2::particles::{ControlPointTransform, UpdatePos};

        let mut tracker = tracker_with_entity_cp();
        let turn = [0.0, 0.0, 1.0, 0.0];
        let rotated = |_| Some(([0.0; 3], Some(turn)));
        assert_eq!(tracker.snapshot(1, rotated)[0].points[0].orientation, turn);
        let world = ParticleMessage {
            kind: 1,
            index: Some(1),
            update_pos: Some(UpdatePos {
                point: 0,
                position: Some(vec3(1.0, 2.0, 3.0)),
            }),
            ..Default::default()
        };
        tracker.apply(2, &world);
        let identity = Quat::IDENTITY.to_array();
        assert_eq!(tracker.snapshot(2, |_| None)[0].points[0].orientation, identity);
        let bind = |handle| ParticleMessage {
            kind: 5,
            index: Some(1),
            bind: Some(Bind {
                point: 0,
                handle: Some(handle),
                fallback: Some(vec3(4.0, 5.0, 6.0)),
                ..Default::default()
            }),
            ..Default::default()
        };
        tracker.apply(3, &bind(10));
        assert_eq!(tracker.snapshot(3, rotated)[0].points[0].orientation, turn);
        // A new handle can reuse the same entity index.
        tracker.apply(4, &bind(10 | (1 << 14)));
        assert_eq!(tracker.snapshot(4, |_| None)[0].points[0].orientation, identity);
        tracker.apply(
            5,
            &ParticleMessage {
                kind: 27,
                index: Some(1),
                transform: Some(ControlPointTransform {
                    point: 0,
                    position: None,
                    orientation: Some(CMsgQuaternion {
                        x: Some(1.0),
                        y: Some(0.0),
                        z: Some(0.0),
                        w: Some(0.0),
                    }),
                }),
                ..Default::default()
            },
        );
        let explicit = [1.0, 0.0, 0.0, 0.0];
        assert_eq!(tracker.snapshot(5, rotated)[0].points[0].orientation, explicit);
        assert_eq!(tracker.snapshot(6, |_| None)[0].points[0].orientation, explicit);
        tracker.apply(7, &world);
        assert_eq!(tracker.snapshot(7, |_| None)[0].points[0].orientation, explicit);
    }

    #[test]
    fn point_follow_wire_fixture_tracks_actor_rotation_with_a_fallback_sample() {
        use haste::valveprotos::common::{
            CUserMsgParticleManager, c_user_msg_particle_manager::UpdateParticleEnt,
        };
        use prost::Message as _;

        // Bundled SourceTV fragment: UPDATE_ENT on tick 111952 for index 82523.
        // Capture supplies the fallback; the later actor poses here are synthetic.
        let tick = 111952;
        let index = 82523;
        let handle = 4145243;
        let fallback = [-5612.96875, -4801.84375, 384.03125];
        let wire = CUserMsgParticleManager {
            r#type: 5,
            index,
            update_particle_ent: Some(UpdateParticleEnt {
                control_point: Some(0),
                entity_handle: Some(handle),
                attach_type: Some(POINT_FOLLOW_ATTACH),
                attachment: Some(3),
                fallback_position: Some(vec3(fallback[0], fallback[1], fallback[2])),
                ..Default::default()
            }),
            ..Default::default()
        };
        let bind = ParticleMessage::decode(wire.encode_to_vec().as_slice()).expect("UPDATE_ENT");
        assert_eq!(bind.bind.as_ref().unwrap().attachment, Some(3));

        let mut tracker = NativeParticleTracker::default();
        tracker.apply(
            tick,
            &ParticleMessage {
                kind: 0,
                index: Some(index),
                create: Some(Create {
                    resource: 0xb27aa51a475f6ce3,
                    owner: Some(handle),
                    attach_type: Some(1),
                }),
                ..Default::default()
            },
        );
        tracker.apply(tick, &bind);
        tracker.apply(
            tick,
            &ParticleMessage {
                kind: 9,
                index: Some(index),
                ..Default::default()
            },
        );

        let no_pose = tracker.snapshot(tick, |_| None);
        assert_eq!(no_pose[0].points[0].position, fallback);
        let origin = [fallback[0] - 16.0, fallback[1], fallback[2] - 8.0];
        let first = tracker.snapshot(tick, |_| Some((origin, Some(Quat::IDENTITY.to_array()))));
        assert_eq!(first[0].points[0].position, fallback);

        let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
        let moved = tracker.snapshot(tick + 1, |_| Some(([100.0, 200.0, 30.0], Some(turn))));
        let expected = Vec3::new(100.0, 216.0, 38.0);
        let sample = Vec3::from_array(moved[0].points[0].position);
        assert!(sample.distance(expected) < 1e-4);
        assert!(moved[0].released);

        let last_rotation = moved[0].points[0].orientation;
        assert!(Quat::from_array(last_rotation).dot(Quat::from_array(turn)) > 0.99999);
        let invalid = Some([f32::NAN, 0.0, 0.0, 1.0]);
        let moved = tracker.snapshot(tick + 2, |_| Some(([110.0, 200.0, 30.0], invalid)));
        let sample = Vec3::from_array(moved[0].points[0].position);
        assert!(sample.distance(expected + Vec3::new(10.0, 0.0, 0.0)) < 1e-4);
        assert_eq!(moved[0].points[0].orientation, last_rotation);
        let lost = tracker.snapshot(tick + 3, |_| None);
        assert_eq!(lost[0].points[0].position, moved[0].points[0].position);
        assert_eq!(lost[0].points[0].orientation, last_rotation);
    }

    #[test]
    fn other_bind_modes_and_unresolved_rotations_keep_the_world_offset() {
        let cases = [
            (Some(POINT_FOLLOW_ATTACH), None, Some(Quat::IDENTITY.to_array())),
            (Some(POINT_FOLLOW_ATTACH), Some(0), Some(Quat::IDENTITY.to_array())),
            (Some(POINT_FOLLOW_ATTACH), Some(-1), Some(Quat::IDENTITY.to_array())),
            (Some(4), Some(3), Some(Quat::IDENTITY.to_array())),
            (Some(POINT_FOLLOW_ATTACH), Some(3), None),
            (Some(POINT_FOLLOW_ATTACH), Some(3), Some([0.0; 4])),
        ];
        for (attach_type, attachment, rotation) in cases {
            let resource = resource_id("particles/generic/spirit_xp_earned.vpcf");
            let mut tracker = NativeParticleTracker::default();
            tracker.apply(
                1,
                &ParticleMessage {
                    kind: 0,
                    index: Some(1),
                    create: Some(Create {
                        resource,
                        owner: Some(10),
                        attach_type: Some(1),
                    }),
                    ..Default::default()
                },
            );
            tracker.apply(
                1,
                &ParticleMessage {
                    kind: 5,
                    index: Some(1),
                    bind: Some(Bind {
                        point: 0,
                        handle: Some(10),
                        attach_type,
                        attachment,
                        fallback: Some(vec3(16.0, 0.0, 8.0)),
                        offset_position: Some(vec3(3.0, 0.0, 0.0)),
                    }),
                    ..Default::default()
                },
            );
            let first = tracker.snapshot(1, |_| Some(([0.0; 3], rotation)));
            assert_eq!(first[0].points[0].position, [19.0, 0.0, 8.0]);
            let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
            let moved = tracker.snapshot(2, |_| Some(([100.0, 200.0, 30.0], Some(turn))));
            assert_eq!(moved[0].points[0].position, [119.0, 200.0, 38.0]);
        }
    }

    #[test]
    fn softly_stopped_indexed_particles_expire_without_per_index_destroy() {
        use crate::ingest::source2::particles::{DestroyInvolving, DestroyNamed};

        let mut tracker = NativeParticleTracker::default();
        let resource = resource_id("particles/generic/spirit_xp_earned.vpcf");
        let create = |index, owner| ParticleMessage {
            kind: 0,
            index: Some(index),
            create: Some(Create {
                resource,
                owner: Some(owner),
                attach_type: Some(0),
            }),
            ..Default::default()
        };
        let resolve = |_| Some(([10.0, 20.0, 30.0], None));

        for index in 1..=4 {
            tracker.apply(1, &create(index, 10 + index));
        }
        let initial = tracker.snapshot(1, resolve);
        assert_eq!(initial.len(), 4);
        tracker.apply(
            2,
            &ParticleMessage {
                kind: 8,
                destroy_involving: Some(DestroyInvolving {
                    immediate: false,
                    handle: Some(11),
                }),
                ..Default::default()
            },
        );
        tracker.apply(
            2,
            &ParticleMessage {
                kind: 23,
                destroy_named: Some(DestroyNamed {
                    resource,
                    owner: Some(12),
                    immediate: false,
                }),
                ..Default::default()
            },
        );
        tracker.entity_deleted(2, 13);

        let tail = tracker.snapshot(2 + STOPPED_TTL_TICKS - 1, resolve);
        assert_eq!(tail.len(), 4);
        assert!(tail[..3].iter().all(|effect| effect.stop_tick == Some(2)));
        assert_eq!(tail[3].stop_tick, None);

        let tick = 2 + STOPPED_TTL_TICKS;
        let remaining = tracker.snapshot(tick, resolve);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, initial[3].id);
        assert_eq!(tracker.indexed.len(), 1);

        tracker.apply(tick + 1, &create(1, 15));
        let reused = tracker.snapshot(tick + 1, resolve);
        assert_eq!(reused.len(), 2);
        assert_ne!(reused[0].id, initial[0].id);
        assert_eq!(reused[0].stop_tick, None);
    }

    #[test]
    fn wire_link_rebind_and_release_or_repeated_destroy_preserve_tail_deadlines() {
        use super::super::particles::DestroyInvolving;
        use prost::Message as _;

        let send = |t: &mut NativeParticleTracker, tick, event: ParticleMessage| {
            let packet = ParticleMessage::decode(event.encode_to_vec().as_slice()).unwrap();
            t.apply_claimed_with_serials(tick, &packet, false, |_| Some(0));
        };
        let create = || ParticleMessage {
            index: Some(12),
            create: Some(Create { resource: 128, owner: Some(85), ..Default::default() }),
            ..Default::default()
        };
        let resolve = |h: u32| Some(([h as f32, 0., 0.], None));
        for kind in [7, 9] {
            let mut tracker = NativeParticleTracker::default();
            send(&mut tracker, 1, create());
            let id = tracker.indexed[&12].id;
            for (tick, target) in [(1, 23), (2, 24)] {
                send(&mut tracker, tick, ParticleMessage {
                    kind: 5, index: Some(12),
                    bind: Some(Bind { point: 1, handle: Some(target), ..Default::default() }),
                    ..Default::default()
                });
                tracker.snapshot_with_serials(tick, resolve, |_| Some(0));
                let links = tracker.links(&HashMap::new());
                assert_eq!(links.len(), 1);
                assert_eq!((links[0].id, links[0].start_tick, links[0].target.handle), (id, 1, target));
            }
            let expiry = if kind == 7 {
                send(&mut tracker, 3, ParticleMessage {
                    kind: 8,
                    destroy_involving: Some(DestroyInvolving { immediate: false, handle: Some(24) }),
                    ..Default::default()
                });
                assert!(tracker.links(&HashMap::new()).is_empty());
                3 + STOPPED_TTL_TICKS
            } else {
                5 + RELEASED_TTL_TICKS
            };
            send(&mut tracker, 5, ParticleMessage { kind, index: Some(12), ..Default::default() });
            assert!(tracker.links(&HashMap::new()).is_empty());
            send(&mut tracker, 6, create());
            let before = tracker.snapshot_with_serials(expiry - 1, resolve, |_| Some(0));
            assert_eq!(before.len(), 2);
            assert!(tracker.links(&HashMap::new()).is_empty());
            let tail = before.iter().find(|e| e.id == id).unwrap();
            assert_eq!(tail.released, kind == 9);
            assert_eq!(tail.stop_tick, (kind == 7).then_some(3));
            let after = tracker.snapshot_with_serials(expiry, resolve, |_| Some(0));
            assert_eq!(after.len(), 1);
            assert_ne!(after[0].id, id);
        }
    }

    #[test]
    fn paired_bindings_follow_only_current_visible_serials_and_stop_independently() {
        use super::super::particles::{Destroy, DrawState, UpdatePos};
        let mut tracker = NativeParticleTracker::default();
        let bind = |t: &mut NativeParticleTracker, index: u32, resource: u64| {
            t.apply(10, &ParticleMessage {
                index: Some(index),
                create: Some(Create { resource, owner: Some(12), ..Default::default() }),
                ..Default::default()
            });
            for (point, handle) in [(0, 12), (1, 23)] {
                t.apply(10, &ParticleMessage {
                    kind: 5, index: Some(index),
                    bind: Some(Bind {
                        point, handle: Some(handle), attachment: Some(3), attach_type: Some(5),
                        fallback: Some(vec3(handle as f32, 0., 4.)),
                        ..Default::default()
                    }),
                    ..Default::default()
                });
            }
        };
        let slots = HashMap::from([(12, 3)]);
        let sample = |t: &mut NativeParticleTracker, tick, target: Option<f32>, serial| {
            t.snapshot_with_serials(tick, |handle| {
                let x = if handle == 23 { target? } else { tick as f32 + 2.0 };
                Some(([x, 0., 0.], None))
            }, |idx| Some(if idx == 23 { serial } else { 0 }));
            t.links(&slots)
        };
        bind(&mut tracker, 1, resource_id("particles/abilities/ghost/ghost_life_drain.vpcf"));
        bind(&mut tracker, 2, 0x8c27);
        let pair = sample(&mut tracker, 10, Some(23.), 0);
        assert_eq!(pair.len(), 2);
        assert_ne!(pair[0].id, pair[1].id);
        // A PVS leave hides the pose; it is not deletion. Retain the proven
        // anchor and lifetime while the same serial is absent, then follow on return.
        let unseen = tracker.snapshot_with_serials(
            11, |handle| (handle == 12).then_some(([13., 0., 0.], None)), |_| Some(0),
        );
        assert!(tracker.links(&slots).is_empty());
        assert_eq!(unseen.len(), pair.len());
        for (frame, origin) in unseen.iter().zip(&pair) {
            assert_eq!(frame.id, origin.id);
            assert_eq!(frame.stop_tick, None);
            assert_eq!(frame.points[1].position, origin.target.position);
            assert!(frame.points[0].binding_current);
            assert!(!frame.points[1].binding_current);
        }
        assert!(sample(&mut tracker, 12, Some(f32::NAN), 0).is_empty());
        assert!(sample(&mut tracker, 13, Some(26.), 1 << 10).is_empty());
        let unavailable = tracker.snapshot_with_serials(
            13, |h| Some(([1000. + h as f32, 0., 0.], None)), |_| None,
        );
        assert!(tracker.links(&slots).is_empty());
        assert_eq!(unavailable[1].points[1].position, pair[1].target.position);
        let moved = sample(&mut tracker, 14, Some(30.), 0);
        assert_eq!(moved[1].source.position, [16., 0., 4.]);
        assert_eq!(moved[1].target.position, [30., 0., 4.]);
        assert_eq!(moved[1].source.slot, Some(3));
        assert_eq!(moved[1].target.slot, None);
        let replacement = |idx| Some(if idx == 23 { 1 << 10 } else { 0 });
        let bad = vec3(999., 9., 9.);
        let bind_update = ParticleMessage {
            kind: 5, index: Some(2),
            bind: Some(Bind { point: 1, handle: Some(23), fallback: Some(bad),
                ..Default::default() }),
            ..Default::default()
        };
        let update_fallback = ParticleMessage {
            kind: 4, index: Some(2),
            update_fallback: Some(UpdatePos { point: 1, position: Some(bad), ..Default::default() }),
            ..Default::default()
        };
        let entity_update = ParticleMessage {
            kind: 14,
            update_entity_pos: Some(UpdateEntityPos { handle: Some(23), position: Some(bad) }),
            ..Default::default()
        };
        // Test actual emitted positions as well as the diagnostic projection.
        for event in [&bind_update, &update_fallback, &entity_update] {
            for serial_at in [Some(1 << 10), None] {
                tracker.apply_claimed_with_serials(
                    14, event, false, |i| if i == 23 { serial_at } else { Some(0) },
                );
                let alias = tracker.snapshot_with_serials(14, |_| Some(([999., 0., 0.], None)), replacement);
                let instance = alias.iter().find(|e| e.id == pair[1].id).unwrap();
                assert_eq!(instance.points[1].position, moved[1].target.position);
                assert!(tracker.links(&slots).is_empty());
            }
        }
        let mut valid = bind_update;
        valid.bind.as_mut().unwrap().fallback = None;
        tracker.apply_claimed_with_serials(14, &valid, false, |_| Some(0));
        let shown = sample(&mut tracker, 14, Some(30.), 0);
        // A new bind resets the requested offset/attachment; its motion is accepted
        // again only when it resolves to the original full serial.
        assert_eq!(shown[1].target.position, [30., 0., 0.]);
        tracker.apply(14, &ParticleMessage {
            kind: 11, index: Some(1), visibility: Some(DrawState { draw: false }),
            ..Default::default()
        });
        assert_eq!(sample(&mut tracker, 14, Some(30.), 0).len(), 1);
        tracker.apply(14, &ParticleMessage {
            kind: 7, index: Some(2), destroy: Some(Destroy { immediate: false }),
            ..Default::default()
        });
        assert!(sample(&mut tracker, 14, Some(30.), 0).is_empty());
        assert!(tracker.detached.iter().any(|e| e.id == pair[1].id && e.stop_tick == Some(14)));
        tracker.apply_claimed_with_serials(15, &entity_update, false, replacement);
        let tails = tracker.snapshot_with_serials(
            15, |h| Some(([1000. + h as f32, 0., 0.], None)),
            |idx| Some(if idx == 23 { 1 << 10 } else { 0 }),
        );
        let stopped = tails.iter().find(|e| e.id == pair[1].id).unwrap();
        assert_eq!(stopped.points[1].position, [30., 0., 0.]);
        bind(&mut tracker, 2, 0x8c27);
        assert_ne!(sample(&mut tracker, 14, Some(30.), 0)[0].id, pair[1].id);
        tracker.entity_deleted(15, 23);
        assert!(sample(&mut tracker, 15, Some(30.), 0).is_empty());
    }

    #[test]
    fn hidden_create_and_non_link_bind_pin_the_first_full_serial() {
        use super::super::particles::{DrawState, UpdatePos, UpdateOffset};
        let stamp = |serial, visible| Some(CpActorStamp { serial, visible });
        let mut tracker = NativeParticleTracker::default();
        let create = ParticleMessage {
            kind: 0, index: Some(11), create: Some(Create {
                resource: 476, owner: Some(12), ..Default::default()
            }), ..Default::default()
        };
        let draw = |visible| ParticleMessage {
            kind: 11, index: Some(11), visibility: Some(DrawState { draw: visible }),
            ..Default::default()
        };
        let bind = |point, handle, x| ParticleMessage {
            kind: 5, index: Some(11), bind: Some(Bind {
                point, handle: Some(handle), fallback: Some(vec3(x, 0., 0.)),
                ..Default::default()
            }), ..Default::default()
        };
        for packet in [&create, &draw(false), &bind(1, 23, 4.), &bind(2, 26, 5.)] {
            tracker.apply_claimed_with_actor_stamps(10, packet, false, |_| stamp(0, false), |_| {});
        }
        for cp in tracker.indexed[&11].points.values() {
            assert_eq!(cp.bound_serial, Some(0));
        }

        // Even a true serial match may not move a known hidden anchor.
        for packet in [
            ParticleMessage {
                kind: 4, index: Some(11), update_fallback: Some(UpdatePos {
                    point: 1, position: Some(vec3(900., 0., 0.)),
                }), ..Default::default()
            },
            ParticleMessage {
                kind: 6, index: Some(11), update_offset: Some(UpdateOffset {
                    point: 2, origin_offset: Some(vec3(100., 0., 0.)),
                }), ..Default::default()
            },
        ] {
            tracker.apply_claimed_with_actor_stamps(10, &packet, false, |_| stamp(0, false), |_| {});
        }
        let hidden = tracker.snapshot_with_serials(10, |_| None, |_| Some(0));
        assert_eq!(hidden[0].points.len(), 2);
        assert!(hidden[0].points.iter().all(|p| !p.binding_current));
        tracker.apply(11, &draw(true));
        let pose = |h| Some(([h as f32 * 2.0, 0., 0.], None));
        let new = tracker.snapshot_with_serials(11, pose, |i| Some(if i == 12 { 0 } else { 1024 }));
        assert_eq!(new[0].points.len(), 3);
        assert_eq!(new[0].points[0].position, [24., 0., 0.]);
        assert!(new[0].points[0].binding_current);
        for (i, old) in [(1, 4.0), (2, 5.0)] {
            assert_eq!(new[0].points[i].position, [old, 0., 0.]);
            assert!(!new[0].points[i].binding_current);
        }
        assert!(tracker.links(&HashMap::new()).is_empty());

        // A later explicit bind to a different handle can start a new source,
        // for its own CP only, even when the new full serial is above 10 bits.
        tracker.apply_claimed_with_actor_stamps(12, &bind(2, 27, 8.), false,
            |i| stamp(if i == 27 { 1024 } else { 0 }, true), |_| {},
        );
        let resumed = tracker.snapshot_with_serials(12, pose, |i| Some(if i == 12 { 0 } else { 1024 }));
        assert_eq!(resumed[0].points[1].position, [4., 0., 0.]);
        assert_eq!(resumed[0].points[2].position, [8., 0., 0.]);
        assert!(resumed[0].points[2].binding_current);
    }

    #[test]
    fn intermediate_updates_pin_identity_even_when_the_anchor_is_not_updated() {
        use super::super::particles::{UpdatePos, UpdateEntityPos, UpdateOffset};
        let owner = (7 << 14) | 31;
        let bind = |x| ParticleMessage {
            kind: 5, index: Some(1), bind: Some(Bind {
                point: 2, handle: Some(owner), fallback: Some(vec3(x, 0., 0.)),
                ..Default::default()
            }), ..Default::default()
        };
        let fallback = |point, position| ParticleMessage {
            kind: 4, index: Some(1), update_fallback: Some(UpdatePos { point, position }),
            ..Default::default()
        };
        let entity_update = |position| ParticleMessage {
            kind: 14, update_entity_pos: Some(UpdateEntityPos { handle: Some(owner), position }),
            ..Default::default()
        };
        let offset = |origin_offset| ParticleMessage {
            kind: 6, index: Some(1), update_offset: Some(UpdateOffset { point: 2, origin_offset }),
            ..Default::default()
        };
        let value = Some(vec3(11., 0., 0.));
        let bad = Some(vec3(f32::NAN, 1., 2.));
        for (event, visible, expected) in [
            (fallback(2, value), true, 11.),
            (fallback(2, bad), true, 3.),
            (entity_update(None), true, 3.),
            (entity_update(value), true, 11.),
            (offset(value), true, 14.),
            (offset(value), false, 3.),
            (bind(999.), false, 3.),
        ] {
            let mut tracker = NativeParticleTracker::default();
            let first = |serial, visible| move |index| {
                (index == 31).then_some(CpActorStamp { serial, visible })
            };
            tracker.apply_claimed_with_actor_stamps(1, &create_with_owner(8), false, |_| None, |_| {});
            tracker.apply_claimed_with_actor_stamps(1, &bind(3.), false, |_| None, |_| {});
            assert_eq!(tracker.indexed[&1].points[&2].bound_serial, None);
            tracker.apply_claimed_with_actor_stamps(2, &fallback(3, None), false, first(1031, true), |_| {});
            assert!(!tracker.indexed[&1].points.contains_key(&3));
            tracker.apply_claimed_with_actor_stamps(2, &event, false, first(1032, true), |_| {});
            assert_eq!(tracker.indexed[&1].points[&2].bound_serial, None);
            tracker.apply_claimed_with_actor_stamps(2, &event, false, first(1031, visible), |_| {});
            assert_eq!(tracker.indexed[&1].points[&2].bound_serial, Some(1031));
            let stale = tracker.snapshot_with_serials(3, |_| panic!("reject the new actor with the same wire handle"), |_| Some(2055));
            assert_eq!(stale.len(), 1);
            assert_eq!(stale[0].points.len(), 1);
            assert_eq!(stale[0].points[0].position, [expected, 0., 0.]);
            assert!(!stale[0].points[0].binding_current);
        }
    }


    #[test]
    fn bound_transform_pins_before_visibility_but_valid_world_position_still_detaches() {
        use super::super::particles::ControlPointTransform;
        let owner = (7 << 14) | 31;
        let stamp = |serial, visible| move |index| {
            (index == 31).then_some(CpActorStamp { serial, visible })
        };
        let rotation = |x, y| CMsgQuaternion {
            x: Some(x), y: Some(y), z: Some(0.), w: Some(0.),
        };
        let transform = |point, position, orientation| ParticleMessage {
            kind: 27, index: Some(1), transform: Some(ControlPointTransform {
                point, position, orientation: Some(orientation),
            }), ..Default::default()
        };
        let sample = |tracker: &mut NativeParticleTracker, tick, serial| {
            tracker.snapshot_with_serials(
                tick, |_| panic!("old actor not available; never resolve the alias"),
                |index| (index == 31).then_some(serial),
            )
        };
        let original_turn = [1., 0., 0., 0.];
        let unrelated_turn = [0., 1., 0., 0.];
        let original_anchor = [3., 4., 5.];

        for (custom, visible) in [(false, true), (false, false), (true, true), (true, false)] {
            let mut tracker = NativeParticleTracker::default();
            let point = if custom { 0 } else { 2 };
            let create = ParticleMessage {
                kind: 0, index: Some(1), create: Some(Create {
                    resource: 610, owner: custom.then_some(owner),
                    attach_type: custom.then_some(CUSTOM_ORIGIN_FOLLOW_ATTACH),
                }), ..Default::default()
            };
            tracker.apply_claimed_with_actor_stamps(10, &create, false, |_| None, |_| {});
            if !custom {
                let bind = ParticleMessage {
                    kind: 5, index: Some(1), bind: Some(Bind {
                        point, handle: Some(owner), fallback: Some(vec3(3., 4., 5.)),
                        ..Default::default()
                    }), ..Default::default()
                };
                tracker.apply_claimed_with_actor_stamps(10, &bind, false, |_| None, |_| {});
            }

            // Malformed position still counts as orientation-only for the bound CP.
            let seed = if custom { Some(vec3(3., 4., 5.)) } else if visible { None } else { Some(vec3(f32::NAN, 4., 5.)) };
            tracker.apply_claimed_with_actor_stamps(
                10, &transform(point, seed, rotation(1., 0.)), false,
                stamp(1031, visible), |_| {},
            );
            let saved = tracker.indexed[&1].points[&(point as u8)];
            assert_eq!(saved.bound_serial, Some(1031));
            assert_eq!(saved.has_explicit_orientation, visible);
            let still_awaiting = matches!(saved.source, CpSource::Entity {
                custom_origin_follow: Some(follow), ..
            } if follow.awaiting_spawn_transform);
            assert_eq!(still_awaiting, custom && !visible);

            // Once the first accepted identity is recorded, an orientation-only
            // alias update cannot change it. For the hidden custom case, also
            // try a new spawn-position fallback before the first snapshot.
            let alias_seed = still_awaiting.then_some(vec3(900., 800., 700.));
            tracker.apply_claimed_with_actor_stamps(
                10, &transform(point, alias_seed, rotation(0., 1.)), false,
                stamp(2055, true), |_| {},
            );
            let held = sample(&mut tracker, 11, 2055);
            if custom && !visible {
                assert!(held.is_empty(), "rejected spawn must not create a world origin");
            } else {
                let cp = &held[0].points[0];
                assert_eq!(cp.index, point as u8);
                assert_eq!(cp.position, original_anchor);
                assert_eq!(cp.orientation, if visible { original_turn } else { Quat::IDENTITY.to_array() });
                assert!(!cp.binding_current);
            }

            // A subsequent finite world position is a deliberate detach,
            // not a rebind. It does not read current/old actor metadata.
            let replace = transform(point, Some(vec3(21., 22., 23.)), rotation(0., 1.));
            tracker.apply_claimed_with_actor_stamps(
                12, &replace, false, |_| panic!("explicit world write is independent"), |_| {},
            );
            let cp = tracker.indexed[&1].points[&(point as u8)];
            assert!(matches!(cp.source, CpSource::World(p) if p == [21., 22., 23.]));
            assert_eq!(cp.bound_serial, None);
            let detached = sample(&mut tracker, 12, 2055);
            assert_eq!(detached[0].points[0].position, [21., 22., 23.]);
            assert_eq!(detached[0].points[0].orientation, unrelated_turn);
            assert!(detached[0].points[0].binding_current);
        }
    }

    #[test]
    fn late_binding_pins_when_metadata_arrives_even_without_a_pose() {
        let mut tracker = NativeParticleTracker::default();
        tracker.apply(1, &create_with_owner(8));
        tracker.apply(1, &ParticleMessage {
            kind: 5, index: Some(1), bind: Some(Bind {
                point: 2, handle: Some((7 << 14) | 31), fallback: Some(vec3(3., 4., 5.)),
                ..Default::default()
            }), ..Default::default()
        });
        let unavailable = tracker.snapshot_with_serials(1, |_| panic!("no identity"), |_| None);
        assert_eq!(unavailable[0].points[0].position, [3., 4., 5.]);
        assert!(!unavailable[0].points[0].binding_current);
        tracker.snapshot_with_serials(2, |_| None, |_| Some(7 + 1024));
        assert_eq!(tracker.indexed[&1].points[&2].bound_serial, Some(7 + 1024));
        let alias = tracker.snapshot_with_serials(3, |_| panic!("serial rejected"), |_| Some(7 + 2048));
        assert_eq!(alias[0].points[0].position, [3., 4., 5.]);
        assert!(!alias[0].points[0].binding_current);
        let resumed = tracker.snapshot_with_serials(4, |_| Some(([12., 3., 2.], None)), |_| Some(7 + 1024));
        assert!(resumed[0].points[0].binding_current);
    }

    #[test]
    fn explicit_unbind_freezes_only_the_old_anchor_and_allows_later_bind() {
        for (handle, invalid_fallback) in [(None, false), (Some(0x00ff_ffff), false),
            (Some(u32::MAX), true)]
        {
            let mut tracker = NativeParticleTracker::default();
            let bind_to = |point, actor| Bind {
                point, handle: Some(actor), ..Default::default()
            };
            let exact = |_| Some(1 << 10);
            for index in 1..=2 {
                tracker.apply_claimed_with_serials(10, &ParticleMessage {
                    kind: 0, index: Some(index), create: Some(Create {
                        resource: u64::from(index), owner: Some(12), ..Default::default()
                    }), ..Default::default()
                }, false, exact);
                tracker.apply_claimed_with_serials(10, &ParticleMessage {
                    kind: 5, index: Some(index), bind: Some(bind_to(1, 23)),
                    ..Default::default()
                }, false, exact);
            }
            let take = |t: &mut NativeParticleTracker, tick, x: f32, exact| {
                t.snapshot_with_serials(tick, |h| {
                    let pos = if h == 12 { Vec3::Z } else { Vec3::X * x };
                    Some((pos.to_array(), None))
                }, exact)
            };
            let first = take(&mut tracker, 10, 23., exact);
            fn point1(instance: &NativeParticleInstance) -> &ControlPointSample {
                instance.points.iter().find(|p| p.index == 1).unwrap()
            }
            assert_eq!(first.len(), 2);
            let one = first.iter().find(|instance| instance.resource == 1).unwrap();
            let two = first.iter().find(|instance| instance.resource == 2).unwrap();
            assert_eq!(point1(one).position, [23., 0., 0.]);
            assert_eq!(point1(two).position, [23., 0., 0.]);
            assert!(point1(one).binding_current && point1(two).binding_current);
            assert!(tracker.indexed.values().all(|i| i.points[&1].bound_serial == Some(1024)));
            assert_eq!(tracker.links(&HashMap::new()).len(), 2);
            tracker.apply_claimed_with_serials(10, &ParticleMessage {
                kind: 5, index: Some(1), bind: Some(Bind {
                    point: 1, handle,
                    fallback: invalid_fallback.then(|| vec3(f32::NAN, 1., 2.)),
                    ..Default::default()
                }), ..Default::default()
            }, false, exact);
            for (tick, x) in [(10, 60.), (11, 80.)] {
                let frame = take(&mut tracker, tick, x, exact);
                assert_eq!(frame.len(), 2);
                let held = frame.iter().find(|instance| instance.id == one.id).unwrap();
                let moving = frame.iter().find(|instance| instance.id == two.id).unwrap();
                assert_eq!(point1(held).position, [23., 0., 0.]);
                assert!(!point1(held).binding_current);
                assert_eq!(point1(moving).position, [x, 0., 0.]);
                assert!(point1(moving).binding_current);
                assert_eq!(held.stop_tick, None);
                let links = tracker.links(&HashMap::new());
                assert_eq!(links.len(), 1);
                assert_eq!(links[0].id, two.id);
            }
            tracker.apply_claimed_with_serials(11, &ParticleMessage {
                kind: 5, index: Some(1), bind: Some(bind_to(1, 24)),
                ..Default::default()
            }, false, exact);
            let again = take(&mut tracker, 12, 97., exact);
            let rebound = again.iter().find(|instance| instance.id == one.id).unwrap();
            assert_eq!(point1(rebound).position, [97., 0., 0.]);
            assert!(point1(rebound).binding_current);
            assert_eq!(tracker.links(&HashMap::new()).len(), 2);
        }
    }

    #[test]
    fn explicit_unbind_without_a_proven_anchor_does_not_invent_coordinates() {
        let mut tracker = NativeParticleTracker::default();
        tracker.apply(1, &create_with_owner(1));
        for h in [Some(23), None] {
            tracker.apply(1, &ParticleMessage {
                kind: 5, index: Some(1), bind: Some(Bind {
                    point: 1, handle: h, ..Default::default()
                }),
                ..Default::default()
            });
        }
        let frame = tracker.snapshot_with_serials(1, |_| Some(([1.; 3], None)), |_| Some(MOVING_OWNER >> 14));
        assert_eq!(frame.len(), 1);
        assert!(frame[0].points.iter().all(|p| p.index != 1));
    }

    #[test]
    fn only_a_claimed_create_skips_native_admission_not_index_cleanup() {
        let mut tracker = NativeParticleTracker::default();
        for resource in [resource_id("particles/generic/holding_gold_neutral.vpcf"), 0xb21] {
            let mut create = create_with_owner(1);
            create.create.as_mut().unwrap().resource = resource;
            tracker.apply_claimed(1, &create, false);
            let id = tracker.indexed[&1].id;
            tracker.apply_claimed(2, &create, true);
            assert!(!tracker.indexed.contains_key(&1));
            assert!(tracker.detached.iter().any(|e| e.id == id && e.stop_tick == Some(2)));
        }
    }

    #[test]
    fn scoped_close_receipts_expose_only_live_indexed_transitions() {
        use super::super::particles::{DestroyNamed, DestroyInvolving};
        let mut tracker = NativeParticleTracker::default();
        for (index, owner, resource) in [(1, 40, 90), (2, 40, 91), (3, 50, 90), (4, 40, 90)] {
            tracker.apply(10, &ParticleMessage {
                kind: 0, index: Some(index),
                create: Some(Create { resource, owner: Some(owner), ..Default::default() }),
                ..Default::default()
            });
        }
        let lives = |tracker: &NativeParticleTracker, index| tracker.indexed[&index].scoped_close(index);
        let first = lives(&tracker, 1);
        let other_resource = lives(&tracker, 2);
        let other_owner = lives(&tracker, 3);
        tracker.apply(10, &ParticleMessage { kind: 9, index: Some(4), ..Default::default() });
        let named = ParticleMessage {
            kind: 23, destroy_named: Some(DestroyNamed { resource: 90, owner: Some(40), immediate: false }),
            ..Default::default()
        };
        let collect = |t: &mut NativeParticleTracker, tick, event: &ParticleMessage| {
            let mut closed = Vec::new();
            t.apply_claimed_with_scope_receipt(tick, event, false, |_| None, |life| closed.push(life));
            closed
        };
        assert_eq!(collect(&mut tracker, 11, &named), [first]);
        assert_eq!(tracker.indexed[&1].stop_tick, Some(11));
        assert_eq!(tracker.detached[0].stop_tick, Some(11));
        assert!(collect(&mut tracker, 12, &named).is_empty());
        let involving = |owner| ParticleMessage {
            kind: 8, destroy_involving: Some(DestroyInvolving { immediate: true, handle: Some(owner) }),
            ..Default::default()
        };
        assert!(collect(&mut tracker, 12, &involving(41)).is_empty());
        assert_eq!(collect(&mut tracker, 12, &involving(40)), [other_resource]);
        assert!(tracker.detached.is_empty());
        assert!(!tracker.indexed.contains_key(&1));
        assert_eq!(lives(&tracker, 3), other_owner);
        assert!(collect(&mut tracker, 12, &involving(40)).is_empty());
    }

    #[test]
    fn migrated_area_resources_use_the_shared_create_and_claim_path() {
        let mut tracker = NativeParticleTracker::default();
        for (idx, res) in [
            resource_id("particles/abilities/ghost/ghost_blood_bomb_warning.vpcf"),
            resource_id("particles/abilities/ghost/ghost_blood_bomb_explode.vpcf"),
            resource_id("particles/abilities/ghost/ghost_blood_bomb_spilled_blood.vpcf"),
        ]
        .into_iter()
        .enumerate()
        {
            tracker.apply(
                1,
                &ParticleMessage {
                    kind: 0,
                    index: Some(idx as u32 + 1),
                    create: Some(Create {
                        resource: res,
                        owner: Some(10),
                        attach_type: Some(0),
                    }),
                    ..Default::default()
                },
            );
        }
        let snaps = tracker.snapshot(1, |_| Some(([0.0, 0.0, 0.0], None)));
        assert_eq!(snaps.len(), 3);
        assert!(snaps.windows(2).all(|pair| pair[0].resource != pair[1].resource));
        for idx in 1..=3 {
            tracker.apply_claimed(2, &ParticleMessage {
                kind: 0,
                index: Some(idx),
                create: Some(Create { resource: 72, ..Default::default() }),
                ..Default::default()
            }, true);
        }
        let stopped = tracker.snapshot(2, |_| Some(([0.; 3], None)));
        assert_eq!(stopped.len(), 3);
        assert!(stopped.iter().all(|e| e.stop_tick == Some(2)));
        assert!(tracker.indexed.is_empty());
    }
}
