use std::collections::BTreeMap;

use haste::valveprotos::common::{CMsgQuaternion, CMsgVector};

use super::{entities::entity_index, particles::ParticleMessage};
use crate::match_state::particles::{ControlPointSample, NativeParticleInstance};

const WORLD_ORIGIN_ATTACH: i32 = 8;
/// Keep released one-shot particle effects alive in snapshots for up to 1.5 seconds (96 ticks).
const RELEASED_TTL_TICKS: i32 = 96;
/// Keep softly destroyed particle effects alive for 1.0 second (64 ticks) so endcaps play.
const STOPPED_TTL_TICKS: i32 = 64;
/// Safety cap on long-lived detached instances.
const MAX_DETACHED: usize = 192;

#[derive(Clone, Copy)]
enum CpSource {
    World([f32; 3]),
    Entity {
        handle: u32,
        fallback: Option<[f32; 3]>,
        attachment_offset: Option<[f32; 3]>,
        explicit_offset: [f32; 3],
    },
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

    fn snapshot(
        &mut self,
        resolve: &mut impl FnMut(u32) -> Option<([f32; 3], Option<[f32; 4]>)>,
    ) -> Option<NativeParticleInstance> {
        if self.points.is_empty() {
            return None;
        }
        let mut points = Vec::with_capacity(self.points.len());
        for (&index, cp) in &mut self.points {
            let (pos, ent_rot) = match &mut cp.source {
                CpSource::World(p) => (*p, None),
                CpSource::Entity {
                    handle,
                    fallback,
                    attachment_offset,
                    explicit_offset,
                } => {
                    if let Some((ent_pos, rot)) = resolve(*handle) {
                        if let Some(fb) = fallback.take() {
                            let off = [
                                fb[0] - ent_pos[0],
                                fb[1] - ent_pos[1],
                                fb[2] - ent_pos[2],
                            ];
                            let dist_sq = off[0] * off[0] + off[1] * off[1] + off[2] * off[2];
                            if dist_sq < 128.0 * 128.0 {
                                *attachment_offset = Some(off);
                            }
                        }
                        let off = attachment_offset.unwrap_or([0.0; 3]);
                        (
                            [
                                ent_pos[0] + off[0] + explicit_offset[0],
                                ent_pos[1] + off[1] + explicit_offset[1],
                                ent_pos[2] + off[2] + explicit_offset[2],
                            ],
                            rot,
                        )
                    } else if let Some(fb) = *fallback {
                        (
                            [
                                fb[0] + explicit_offset[0],
                                fb[1] + explicit_offset[1],
                                fb[2] + explicit_offset[2],
                            ],
                            None,
                        )
                    } else {
                        continue;
                    }
                }
            };
            let orientation = if cp.has_explicit_orientation {
                cp.orientation
            } else {
                ent_rot.unwrap_or(cp.orientation)
            };
            points.push(ControlPointSample {
                index,
                position: pos,
                orientation,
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
                                fallback,
                                ..
                            } = &mut cp.source
                                && *h == handle
                            {
                                *fallback = Some(pos);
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
                                fallback: None,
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
                    && let Some(pos) = up.position.and_then(valid_vec)
                {
                    let cp = inst.points.entry(up.point as u8).or_default();
                    cp.source = CpSource::World(pos);
                }
            }
            4 => {
                // UPDATE_FALLBACK
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(up) = &packet.update_fallback
                    && (0..64).contains(&up.point)
                    && let Some(pos) = up.position.and_then(valid_vec)
                {
                    let cp = inst.points.entry(up.point as u8).or_default();
                    match &mut cp.source {
                        CpSource::Entity { fallback, .. } => *fallback = Some(pos),
                        CpSource::World(w) => *w = pos,
                    }
                }
            }
            5 => {
                // UPDATE_ENT
                if let Some(inst) = self.indexed.get_mut(&index)
                    && let Some(bind) = &packet.bind
                    && (0..64).contains(&bind.point)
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
                                    fallback,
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
                {
                    let cp = inst.points.entry(tr.point as u8).or_default();
                    if let Some(pos) = tr.position.and_then(valid_vec) {
                        cp.source = CpSource::World(pos);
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

    pub(super) fn snapshot(
        &mut self,
        tick: i32,
        mut resolve: impl FnMut(u32) -> Option<([f32; 3], Option<[f32; 4]>)>,
    ) -> Vec<NativeParticleInstance> {
        self.detached.retain(|inst| !inst.is_expired(tick));
        let mut out = Vec::with_capacity(self.indexed.len() + self.detached.len());
        for inst in self.indexed.values_mut() {
            if let Some(snap) = inst.snapshot(&mut resolve) {
                out.push(snap);
            }
        }
        for inst in &mut self.detached {
            if let Some(snap) = inst.snapshot(&mut resolve) {
                out.push(snap);
            }
        }
        out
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
    if len_sq > 1e-8 {
        let inv = 1.0 / len_sq.sqrt();
        Some([arr[0] * inv, arr[1] * inv, arr[2] * inv, arr[3] * inv])
    } else {
        None
    }
}
