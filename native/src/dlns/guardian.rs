//! Present-tense lane Guardian pressure, deliberately independent of the
//! forecasting score. CNPC_TrooperBoss is resolved against the live serializer,
//! never guessed from a coordinate, max health, class number or the future.
use crate::{
    ingest::PawnId,
    match_state::{Frame, ObjectiveKind},
    spatial::world,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pulse {
    pub team: Option<u8>,
    pub recent_hit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    entity: PawnId,
    team: u8,
    maximum: i32,
}

struct Life {
    id: Identity,
    hp: i32,
    hit: Option<i32>,
}

/// Low, damaged barracks can also make a graphics insert unwise. Keep
/// their lifetimes separate: they are never a lane Guardian in the UI.
#[derive(Default)]
pub(super) struct Pressure {
    lane: Watch,
    barracks: Watch,
}

impl Pressure {
    pub(super) fn observe(
        &mut self,
        frame: &Frame,
        lane: &[PawnId],
        barracks: &[PawnId],
        uninterrupted: bool,
    ) -> Pulse {
        let mut pulse = self.lane.observe(frame, lane, uninterrupted);
        pulse.recent_hit |= self
            .barracks
            .observe(frame, barracks, uninterrupted)
            .recent_hit;
        pulse
    }
}

#[derive(Default)]
struct Watch {
    last: Option<i32>,
    selected: Option<Identity>,
    previous: Vec<Life>,
}

impl Watch {
    pub(super) fn observe(
        &mut self,
        frame: &Frame,
        eligible: &[PawnId],
        uninterrupted: bool,
    ) -> Pulse {
        if !uninterrupted || self.last.and_then(|t| t.checked_add(16)) != Some(frame.tick) {
            self.previous.clear();
            self.selected = None;
        }
        self.last = Some(frame.tick);
        let mut current = Vec::with_capacity(eligible.len());
        let mut pulse = Pulse::default();
        for obj in &frame.objectives {
            if obj.kind != ObjectiveKind::Guardian
                || !matches!(obj.team, 2 | 3)
                || obj.max_hp <= 1
                || !(1..=obj.max_hp).contains(&obj.hp)
            {
                continue;
            }
            let entity = PawnId {
                index: obj.entity_index,
                serial: obj.serial,
            };
            if !eligible.contains(&entity) {
                continue;
            }
            let id = Identity {
                entity,
                team: obj.team,
                maximum: obj.max_hp,
            };
            let old = self.previous.iter().find(|state| state.id == id);
            let low = 100 * i64::from(obj.hp) <= 35 * i64::from(obj.max_hp);
            let origin = world(obj.position);
            let hit_now =
                low && old.is_some_and(|last| obj.hp < last.hp)
                    && frame.players.iter().any(|p| {
                        p.alive() && !p.hidden && world(p.position).distance(origin) <= 20.
                    });
            let hit = if hit_now {
                pulse.recent_hit = true;
                Some(frame.tick)
            } else if low {
                old.and_then(|last| last.hit)
                    .filter(|&t| frame.tick.abs_diff(t) < 4 * 64)
            } else {
                None
            };
            current.push(Life {
                id,
                hp: obj.hp,
                hit,
            });
        }
        let visible = current.iter().filter(|row| row.hit.is_some());
        let selected = visible
            .clone()
            .find(|x| Some(x.id) == self.selected)
            .or_else(|| {
                visible.min_by(|a, b| {
                    (i64::from(a.hp) * i64::from(b.id.maximum))
                        .cmp(&(i64::from(b.hp) * i64::from(a.id.maximum)))
                        .then_with(|| a.id.entity.index.cmp(&b.id.entity.index))
                })
            });
        self.selected = selected.map(|x| x.id);
        pulse.team = self.selected.map(|x| x.team);
        self.previous = current;
        pulse
    }
}

/// A proximity and aim proxy, not attribution of the hit or proof of visibility.
/// Only consecutive observations of the same lane entity can carry damage.
pub(super) fn facing_damage(
    before: &Frame,
    now: &Frame,
    previous: &[PawnId],
    lane: &[PawnId],
) -> u16 {
    facing_objectives(&before.objectives, now, previous, lane)
}

pub(super) fn facing_objectives(
    before: &[crate::match_state::Objective],
    now: &Frame,
    previous: &[PawnId],
    lane: &[PawnId],
) -> u16 {
    let mut mask = 0;
    for o in &now.objectives {
        let id = PawnId {
            index: o.entity_index,
            serial: o.serial,
        };
        if o.kind != ObjectiveKind::Guardian
            || !matches!(o.team, 2 | 3)
            || !lane.contains(&id)
            || !previous.contains(&id)
            || o.hp < 0
            || !before.iter().any(|b| {
                b.kind == o.kind
                    && b.entity_index == id.index
                    && b.serial == id.serial
                    && b.team == o.team
                    && b.max_hp == o.max_hp
                    && b.hp > o.hp
            })
        {
            continue;
        }
        for p in &now.players {
            if !p.alive() || p.hidden || !(1..=12).contains(&p.slot) {
                continue;
            }
            let delta = world(o.position) - world(p.position);
            let forward = crate::spatial::aim(0., p.yaw);
            if delta.length() <= 20. && delta.with_y(0.).normalize_or_zero().dot(forward) >= 0.8 {
                mask |= 1 << (p.slot - 1);
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ingest::sparse_demo_frame, match_state::Objective};

    const LANE: PawnId = PawnId {
        index: 55,
        serial: 8,
    };

    fn tower(tick: i32, hp: i32) -> Frame {
        let mut f = sparse_demo_frame(tick);
        f.players[0].flags.alive = true;
        f.players[0].position = [2000., 0., 0.];
        f.players[1].hidden = true;
        f.objectives.push(Objective {
            entity_index: LANE.index,
            serial: LANE.serial,
            kind: ObjectiveKind::Guardian,
            team: 2,
            position: [0.; 3],
            hp,
            max_hp: 100,
            model: None,
            rotation: None,
            scale: None,
            phase: Default::default(),
            mesh_group_mask: 0,
        });
        f
    }

    #[test]
    fn lane_pressure_tracks_the_facing_camera_even_above_the_low_health_threshold() {
        let before = tower(1, 90);
        let mut now = tower(17, 81);
        now.players[0].yaw = 180.;
        let hit = |frame: &Frame| facing_damage(&before, frame, &[LANE], &[LANE]);
        // The sparse fixture starts with player slot 2, regardless of vector order.
        assert_eq!(now.players[0].slot, 2);
        assert_eq!(hit(&now), 1 << (2 - 1));
        assert_eq!(facing_damage(&before, &now, &[], &[LANE]), 0);
        assert_eq!(facing_damage(&before, &now, &[LANE], &[]), 0);
        now.players[0].yaw = 0.;
        assert_eq!(hit(&now), 0);
        now.players[0].yaw = 180.;
        now.players[0].position[0] = 2001.;
        assert_eq!(hit(&now), 0);
        now.players[0].position[0] = 1500.;
        now.objectives[0].serial += 1;
        assert_eq!(hit(&now), 0);
    }

    #[test]
    fn a_low_barrack_can_veto_stats_but_never_light_a_lane_warning() {
        let mut pressure = Pressure::default();
        assert_eq!(
            pressure.observe(&tower(1, 50), &[], &[LANE], true),
            Pulse::default()
        );
        let barracks = pressure.observe(&tower(17, 34), &[], &[LANE], true);
        assert!(barracks.recent_hit);
        assert_eq!(barracks.team, None);
        // Same renderer kind and index, different serializer: no transfer.
        assert_eq!(
            pressure.observe(&tower(33, 31), &[LANE], &[], true),
            Pulse::default()
        );
        let lane = pressure.observe(&tower(49, 30), &[LANE], &[], true);
        assert!(lane.recent_hit);
        assert_eq!(lane.team, Some(2));
        assert_eq!(
            pressure.observe(&tower(65, 20), &[], &[], true),
            Pulse::default()
        );
    }

    #[test]
    fn exact_boundary_is_inclusive_and_expires_at_four_seconds() {
        let mut w = Watch::default();
        assert_eq!(w.observe(&tower(1, 36), &[LANE], true), Pulse::default());
        let p = w.observe(&tower(17, 35), &[LANE], true);
        assert!(p.recent_hit);
        assert_eq!(p.team, Some(2));
        for n in 1..16 {
            let p = w.observe(&tower(17 + 16 * n, 35), &[LANE], true);
            assert!(!p.recent_hit);
            assert_eq!(p.team, Some(2));
        }
        assert_eq!(w.observe(&tower(273, 35), &[LANE], true), Pulse::default());
    }

    #[test]
    fn visual_kind_or_same_entity_index_alone_is_not_identity() {
        for case in 0..10 {
            let mut w = Watch::default();
            w.observe(&tower(1, 50), &[LANE], true);
            let mut sample = tower(17, 30);
            let mut id = LANE;
            match case {
                0 => sample.players[0].position = [2001., 0., 0.],
                1 => sample.players[0].hidden = true,
                2 => sample.players[0].hp = 0,
                3 => sample.objectives[0].max_hp = 101,
                4 => sample.objectives[0].team = 3,
                5 => {
                    id.serial += 1024;
                    sample.objectives[0].serial = id.serial;
                }
                6 => sample.tick = 33,
                7 => id.index += 1,
                8 => sample.players[0].position[0] = f32::NAN,
                _ => {}
            }
            assert_eq!(w.observe(&sample, &[id], case != 9), Pulse::default());
        }
        let mut w = Watch::default();
        w.observe(&tower(1, 50), &[LANE], true);
        assert!(w.observe(&tower(17, 35), &[LANE], true).recent_hit);
        assert_eq!(w.observe(&tower(33, 34), &[], true), Pulse::default());
        assert_eq!(w.observe(&tower(49, 31), &[LANE], true), Pulse::default());
    }
}
