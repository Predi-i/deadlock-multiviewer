pub(crate) use crate::source2_pickups::BridgeBuffKind;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PickupVisualKind {
    BridgeSpawner { active: bool },
    BridgeBuff(BridgeBuffKind),
    Tome(&'static str),
    GoldIdol { big: bool },
    SoulBag,
    Rejuvenator { drop_number: u8, falling: bool },
    SoulOrb {
        radius_scale: f32,
        launch_time: f32,
        attackable_time: f32,
        end_attackable_time: f32,
        launch_num: u32,
    },
    HealthOrb,
    AssignedSoulOrb,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PickupVacuum {
    pub(crate) target_handle: u32,
    pub(crate) target_position: [f32; 3],
    pub(crate) elapsed: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CarriedSoulBag {
    pub(crate) particle: u32,
    pub(crate) scale: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldPickup {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) kind: PickupVisualKind,
    pub(crate) team: u8,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) vacuum: Option<PickupVacuum>,
}

impl WorldPickup {
    pub(crate) fn next_interpolation_sample<'a>(&self, next: &'a [Self]) -> Option<&'a Self> {
        let index = next
            .binary_search_by_key(&self.entity_index, |pickup| pickup.entity_index)
            .ok()?;
        let next = &next[index];
        let compatible_pull = match (self.vacuum, next.vacuum) {
            (None, None) => true,
            (Some(current), Some(next)) => {
                current.target_handle == next.target_handle && next.elapsed >= current.elapsed
            }
            _ => false,
        };
        if next.serial != self.serial || !compatible_pull {
            return None;
        }
        // The particle renderer treats each orb launch as a separate visual instance.
        match (self.kind, next.kind) {
            (
                PickupVisualKind::SoulOrb { launch_num, .. },
                PickupVisualKind::SoulOrb {
                    launch_num: next_launch,
                    ..
                },
            ) if launch_num == next_launch => Some(next),
            (PickupVisualKind::SoulOrb { .. }, _) | (_, PickupVisualKind::SoulOrb { .. }) => None,
            _ => Some(next),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UrnPhase {
    Dropping,
    OnGround,
    PickingUp {
        picker_handle: u32,
        target_position: [f32; 3],
        progress: f32,
    },
    Carried {
        carrier_handle: u32,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UrnItem {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) team_bias: u8,
    pub(crate) phase: UrnPhase,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UrnReturnAltar {
    pub(crate) position: [f32; 3],
    pub(crate) team: u8,
}

impl super::Timeline {
    pub(crate) fn pickup_carrier(&self, handle: u32) -> Option<usize> {
        self.shown.iter().position(|shown| {
            shown.as_ref().is_some_and(|p| {
                p.pawn_handle == Some(handle) && p.alive() && !p.hidden
            })
        })
    }

    pub(crate) fn pickup_seconds(&self) -> f32 {
        (self.clock / crate::TICKS_PER_SECOND) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bag_interpolation_stops_on_transfer_and_interrupted_pull() {
        let bag = |target_handle, elapsed| WorldPickup {
            entity_index: 84,
            serial: 112,
            kind: PickupVisualKind::SoulBag,
            team: 3,
            position: [1., 2., 3.],
            rotation: [0.; 3],
            scale: 1.,
            vacuum: Some(PickupVacuum { target_handle, target_position: [5.; 3], elapsed }),
        };
        let current = bag(22, 0.1);
        assert!(current.next_interpolation_sample(&[bag(22, 0.2)]).is_some());
        assert!(current.next_interpolation_sample(&[bag(22, 0.)]).is_none());
        assert!(current.next_interpolation_sample(&[bag(22 + (1 << 14), 0.2)]).is_none());
        let interrupted = WorldPickup { vacuum: None, position: [42.; 3], ..current };
        assert!(current.next_interpolation_sample(&[interrupted]).is_none());
        assert!(interrupted.next_interpolation_sample(&[current]).is_none());
        assert!(interrupted.next_interpolation_sample(&[WorldPickup {
            position: [43.; 3],
            ..interrupted
        }]).is_some());
    }

    #[test]
    fn soul_orb_interpolation_does_not_cross_launches() {
        let orb = |launch_num, x, attackable_time| WorldPickup {
            entity_index: 3437,
            serial: 215,
            kind: PickupVisualKind::SoulOrb {
                radius_scale: 1.0,
                launch_time: 1.0,
                attackable_time,
                end_attackable_time: 3.0,
                launch_num,
            },
            team: 2,
            position: [x, 0.0, 0.0],
            rotation: [0.0; 3],
            scale: 1.0,
            vacuum: None,
        };
        let start = orb(130, 10.0, 1.5);
        let moved = orb(130, 15.0, 1.6);
        let relaunched = orb(131, 30.0, 2.5);
        assert_eq!(
            start.next_interpolation_sample(&[moved]).map(|p| p.position),
            Some(moved.position)
        );
        assert!(start.next_interpolation_sample(&[relaunched]).is_none());
        let reused = WorldPickup {
            serial: moved.serial + 1,
            ..moved
        };
        assert!(start.next_interpolation_sample(&[reused]).is_none());
        let assigned = WorldPickup {
            kind: PickupVisualKind::AssignedSoulOrb,
            ..moved
        };
        assert!(start.next_interpolation_sample(&[assigned]).is_none());
        assert!(assigned.next_interpolation_sample(&[moved]).is_none());
        assert!(assigned.next_interpolation_sample(&[assigned]).is_some());
    }
}
