use std::collections::BTreeMap;

use bevy::math::{Quat, Vec3};
use haste::valveprotos::common::{CMsgQuaternion, CMsgVector};

use super::{entities::entity_index, particles::ParticleMessage};
use crate::{
    content::essence_bomb as essence_recipe,
    match_state::particles::{ControlPointSample, NativeParticleInstance},
    source2_resource::resource_id,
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

const HOLDING_GOLD_NEUTRAL: u64 = resource_id("particles/generic/holding_gold_neutral.vpcf");
const GHOST_LIFE_DRAIN: u64 = resource_id("particles/abilities/ghost/ghost_life_drain.vpcf");

fn is_custom_rendered(resource: u64) -> bool {
    matches!(
        resource,
        HOLDING_GOLD_NEUTRAL
            | GHOST_LIFE_DRAIN
            | essence_recipe::WARNING
            | essence_recipe::EXPLOSION
            | essence_recipe::RESIDUE
    )
}

#[derive(Clone, Copy)]
struct CustomOriginFollow {
    awaiting_spawn_transform: bool,
    resolved_owner: bool,
}

type EntityPose = ([f32; 3], Option<[f32; 4]>);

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
}

impl Default for ControlPointState {
    fn default() -> Self {
        Self {
            source: CpSource::World([0.0; 3]),
            orientation: [0.0, 0.0, 0.0, 1.0],
            has_explicit_orientation: false,
        }
    }
}

impl ControlPointState {
    fn set_world_position(&mut self, position: [f32; 3]) {
        self.source = CpSource::World(position);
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
        let mut points = Vec::with_capacity(self.points.len());
        for (&index, cp) in &mut self.points {
            let position = match &mut cp.source {
                CpSource::World(p) => *p,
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
                    let pose = follow_entity.then(|| resolve(*handle)).flatten();
                    if let Some((ent_pos, rot)) = pose {
                        if let Some(follow) = custom_origin_follow {
                            follow.resolved_owner = true;
                        }
                        let rot = source_rotation(rot);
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
                        && let Some(idx) = entity_index(*handle)
                        && let Some(serial) = serial_at(idx)
                        && serial & 0x3ff != *handle >> 14
                    {
                        // A replacement is definitive; a missing pose can recover.
                        self.stop_tick = Some(tick);
                    }
                    let Some(anchor) = *last_anchor else { continue };
                    (Vec3::from_array(anchor) + Vec3::from_array(*explicit_offset)).to_array()
                }
            };
            points.push(ControlPointSample {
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
    pub(super) fn apply(&mut self, tick: i32, packet: &ParticleMessage) {
        match packet.kind {
            8 => {
                // DESTROY_INVOLVING
                if let Some(ev) = &packet.destroy_involving
                    && let Some(handle) = ev.handle.filter(|&h| entity_index(h).is_some())
                {
                    if ev.immediate {
                        self.indexed.retain(|_, inst| !inst.involves(handle));
                        self.detached.retain(|inst| !inst.involves(handle));
                    } else {
                        for inst in self.indexed.values_mut().chain(&mut self.detached) {
                            if inst.involves(handle) && inst.stop_tick.is_none() {
                                inst.stop_tick = Some(tick);
                            }
                        }
                    }
                }
                return;
            }
            14 => {
                // UPDATE_ENTITY_POSITION
                if let Some(ev) = &packet.update_entity_pos
                    && let Some(handle) = ev.handle
                    && let Some(pos) = ev.position.and_then(valid_vec)
                {
                    for inst in self.indexed.values_mut().chain(&mut self.detached) {
                        for cp in inst.points.values_mut() {
                            if let CpSource::Entity {
                                handle: h,
                                custom_origin_follow,
                                last_anchor,
                                ..
                            } = &mut cp.source
                                && *h == handle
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
                    if ev.immediate {
                        self.indexed.retain(|_, inst| !matches(inst));
                        self.detached.retain(|inst| !matches(inst));
                    } else {
                        for inst in self.indexed.values_mut().chain(&mut self.detached) {
                            if matches(inst) && inst.stop_tick.is_none() {
                                inst.stop_tick = Some(tick);
                            }
                        }
                    }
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
                if is_custom_rendered(create.resource) {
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
                            has_explicit_orientation: false,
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
                    && !inst.point_is_frozen(up.point)
                    && let Some(pos) = up.position.and_then(valid_vec)
                {
                    let cp = inst.points.entry(up.point as u8).or_default();
                    match &mut cp.source {
                        CpSource::Entity { last_anchor, .. } => *last_anchor = Some(pos),
                        CpSource::World(w) => *w = pos,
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
                        inst.points.insert(
                            pt,
                            ControlPointState {
                                source: CpSource::Entity {
                                    handle,
                                    custom_origin_follow: None,
                                    bind_fallback: fallback,
                                    last_anchor: fallback,
                                    point_follow_attachment: bind.attachment.filter(|&index| {
                                        bind.attach_type == Some(POINT_FOLLOW_ATTACH) && index > 0
                                    }),
                                    attachment_offset: None,
                                    explicit_offset,
                                },
                                orientation: [0.0, 0.0, 0.0, 1.0],
                                has_explicit_orientation: false,
                            },
                        );
                    } else if let Some(fb) = fallback {
                        inst.points.insert(
                            pt,
                            ControlPointState {
                                source: CpSource::World([
                                    fb[0] + explicit_offset[0],
                                    fb[1] + explicit_offset[1],
                                    fb[2] + explicit_offset[2],
                                ]),
                                orientation: [0.0, 0.0, 0.0, 1.0],
                                has_explicit_orientation: false,
                            },
                        );
                    }
                }
            }
            6 => {
                // UPDATE_OFFSET
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(off) = &packet.update_offset
                    && (0..64).contains(&off.point)
                    && !inst.point_is_frozen(off.point)
                    && let Some(vec) = off.origin_offset.and_then(valid_vec)
                {
                    if let Some(cp) = inst.points.get_mut(&(off.point as u8)) {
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
                        inst.stop_tick = Some(tick);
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
                    && !inst.point_is_frozen(tr.point)
                {
                    let cp = inst.points.entry(tr.point as u8).or_default();
                    if let Some(pos) = tr.position.and_then(valid_vec) {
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

    pub(super) fn entity_deleted(&mut self, tick: i32, idx: i32) {
        for inst in self.indexed.values_mut().chain(&mut self.detached) {
            if inst.involves_entity_index(idx) && inst.stop_tick.is_none() {
                inst.stop_tick = Some(tick);
            }
        }
    }

    pub(super) fn snapshot_with_serials(
        &mut self,
        tick: i32,
        mut resolve: impl FnMut(u32) -> Option<EntityPose>,
        mut serial_at: impl FnMut(i32) -> Option<u32>,
    ) -> Vec<NativeParticleInstance> {
        self.indexed.retain(|_, inst| !inst.is_expired(tick));
        self.detached.retain(|inst| !inst.is_expired(tick));
        let mut out = Vec::with_capacity(self.indexed.len() + self.detached.len());
        for inst in self.indexed.values_mut() {
            if let Some(snap) = inst.snapshot(tick, &mut resolve, &mut serial_at) {
                out.push(snap);
            }
        }
        for inst in &mut self.detached {
            if let Some(snap) = inst.snapshot(tick, &mut resolve, &mut serial_at) {
                out.push(snap);
            }
        }
        out
    }

    #[cfg(test)]
    fn snapshot(
        &mut self,
        tick: i32,
        resolve: impl FnMut(u32) -> Option<EntityPose>,
    ) -> Vec<NativeParticleInstance> {
        self.snapshot_with_serials(tick, resolve, |_| None)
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
                Some((1 << 10) | (MOVING_OWNER >> 14))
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
    fn custom_rendered_resources_are_excluded_from_native_tracker() {
        let mut tracker = NativeParticleTracker::default();
        for (idx, res) in [
            HOLDING_GOLD_NEUTRAL,
            GHOST_LIFE_DRAIN,
            essence_recipe::WARNING,
            essence_recipe::EXPLOSION,
            essence_recipe::RESIDUE,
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
        assert!(snaps.is_empty(), "custom-rendered resources must not duplicate in native tracker");
    }
}
