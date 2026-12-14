//! Ownership of a duplicated, continuously attached projectile graph.
//! The network model stays authoritative. Retired, unknown and ambiguous PM
//! instances are independent effects and do not claim a projectile.
use super::{ControlPointState, CpSource, TrackedInstance, entity_index, source_rotation};
use crate::match_state::{
    particles::NativeParticleInstance,
    projectiles::{Projectile, ProjectileParticle},
};
use bevy::math::{EulerRot, Quat, Vec3};

#[derive(Default)]
pub(super) struct Claims(Vec<(usize, Option<u64>)>);

impl Claims {
    pub(super) fn observe(
        &mut self,
        inst: &TrackedInstance,
        sample: Option<&NativeParticleInstance>,
        projectiles: &[Projectile],
    ) {
        if projectiles.is_empty()
            || !inst.visible
            || inst.stop_tick.is_some()
            || inst.released_tick.is_some()
        {
            return;
        }
        let Some(owner) = inst.owner else { return };
        let Some(edict) = entity_index(owner) else {
            return;
        };
        let Ok(i) = projectiles.binary_search_by_key(&edict, |p| p.entity_index) else {
            return;
        };
        let projectile = &projectiles[i];
        if projectile.appearance.particle != ProjectileParticle::Fallback(inst.resource)
            || projectile.serial & 0x3ff != owner >> 14
        {
            return;
        }

        // Even a native instance with an unsupported transform makes this
        // owner/resource ambiguous. Count the candidate before testing proof.
        self.0.push((
            i,
            proves_same_phase(inst, owner, sample, projectile).then_some(inst.id),
        ));
    }

    pub(super) fn assign(mut self, projectiles: &mut [Projectile]) {
        self.0.sort_unstable_by_key(|claim| claim.0);
        for claims in self.0.chunk_by(|a, b| a.0 == b.0) {
            if let [(i, Some(id))] = *claims {
                projectiles[i].appearance.particle = ProjectileParticle::Native(id);
            }
        }
    }
}

fn proves_same_phase(
    inst: &TrackedInstance,
    owner: u32,
    sample: Option<&NativeParticleInstance>,
    projectile: &Projectile,
) -> bool {
    if projectile.appearance.model.is_none()
        || projectile.radius.is_some()
        || projectile.width.is_some()
        || inst.start_tick < projectile.visible_since
    {
        return false;
    }
    let Some(ControlPointState {
        source:
            CpSource::Entity {
                handle,
                custom_origin_follow: Some(_),
                attachment_offset: None,
                explicit_offset,
                ..
            },
        bound_serial: Some(serial),
        current_orientation: true,
        ..
    }) = inst.points.get(&0)
    else {
        return false;
    };
    if *handle != owner
        || *explicit_offset != [0.; 3]
        || *serial != projectile.serial
    {
        return false;
    }
    let Some(cp) = sample.and_then(|sample| sample.points.iter().find(|p| p.index == 0)) else {
        return false;
    };
    if !cp.binding_current
        || !(Vec3::from_array(cp.position).distance_squared(Vec3::from_array(projectile.position))
            <= (1. / 32_f32).powi(2))
    {
        return false;
    }
    let Some(angles) = projectile.rotation.filter(|a| a.iter().all(|v| v.is_finite())) else {
        return false;
    };
    let [p, y, r] = angles.map(f32::to_radians);
    let launch = Quat::from_euler(EulerRot::ZYX, y, p, r);
    // Opposite-sign quaternions encode the same orientation.
    source_rotation(Some(cp.orientation)).is_some_and(|q| q.dot(launch).abs() >= 0.99999)
}

#[cfg(test)]
mod tests {
    use super::super::{ControlPointSample, CustomOriginFollow};
    use super::*;
    use crate::match_state::projectiles::ProjectileAppearance;

    #[test]
    fn projectile_appearance_only_yields_to_one_current_owned_matching_trail() {
        for (resource, edict, serial) in [(19_u64, 34_i32, 6_u32), (200, 75, 1026)] {
            let handle = (serial & 0x3ff) << 14 | edict as u32;
            let position = [20., 3., 40.];
            let orientation = Quat::from_rotation_z(30_f32.to_radians()).to_array();
            let original = Projectile {
                entity_index: edict,
                serial,
                visible_since: 10,
                position,
                appearance: ProjectileAppearance {
                    model: Some(resource + 1),
                    particle: ProjectileParticle::Fallback(resource),
                },
                rotation: Some([0., 30., 0.]),
                scale: None,
                width: None,
                radius: None,
            };
            for neg in 0..17 {
                let mut inst = TrackedInstance {
                    id: 5,
                    resource,
                    start_tick: 10,
                    stop_tick: None,
                    released_tick: None,
                    owner: Some(handle),
                    visible: true,
                    tint: None,
                    points: std::collections::BTreeMap::from([(
                        0,
                        ControlPointState {
                            source: CpSource::Entity {
                                handle,
                                custom_origin_follow: Some(CustomOriginFollow {
                                    awaiting_spawn_transform: false,
                                    resolved_owner: true,
                                }),
                                bind_fallback: None,
                                last_anchor: Some(position),
                                point_follow_attachment: None,
                                attachment_offset: None,
                                explicit_offset: [0.; 3],
                            },
                            bound_serial: Some(serial),
                            current_orientation: true,
                            ..Default::default()
                        },
                    )]),
                };
                let cp = ControlPointSample {
                    index: 0,
                    position,
                    orientation,
                    binding_current: true,
                };
                let mut sample = NativeParticleInstance {
                    id: 5,
                    resource,
                    start_tick: 10,
                    stop_tick: None,
                    released: false,
                    visible: true,
                    tint: None,
                    points: vec![cp],
                };
                match neg {
                    1 => inst.points.get_mut(&0).unwrap().bound_serial = Some(serial + 1024),
                    2 => inst.points.get_mut(&0).unwrap().bound_serial = None,
                    3 => sample.points[0].binding_current = false,
                    4 => sample.points[0].position[0] += 1.,
                    5 => sample.points[0].orientation = Quat::IDENTITY.to_array(),
                    6 => inst.released_tick = Some(10),
                    7 => inst.stop_tick = Some(10),
                    8 => inst.start_tick = 9,
                    13 | 14 => inst.points.get_mut(&0).unwrap().current_orientation = false,
                    _ => {}
                }
                let mut p = original;
                match neg {
                    10 => p.radius = Some(2.),
                    11 => p.appearance.model = None,
                    12 => p.position[0] = f32::NAN,
                    13 | 16 => {
                        p.rotation = None;
                        sample.points[0].orientation = Quat::IDENTITY.to_array();
                    }
                    14 | 15 => {
                        p.rotation = Some([0.; 3]);
                        sample.points[0].orientation = Quat::IDENTITY.to_array();
                    }
                    _ => {}
                }
                if neg >= 13 {
                    // The preceding good rotation must not make an
                    // unresolved rotation current at a later snapshot.
                    let mut serial_at = |_| Some(serial);
                    inst.snapshot(10, &mut |_| Some((position, Some(Quat::IDENTITY.to_array()))), &mut serial_at).unwrap();
                    let current = (neg >= 15).then_some(Quat::IDENTITY.to_array());
                    sample = inst.snapshot(11, &mut |_| Some((position, current)), &mut serial_at).unwrap();
                    assert!(sample.points[0].binding_current);
                    assert_eq!(inst.points[&0].current_orientation, current.is_some());
                }
                let mut projectiles = [p];
                let mut matches = Claims::default();
                matches.observe(&inst, Some(&sample), &projectiles);
                if neg == 9 {
                    // Same owner and resource, but the second instance has
                    // late CP0. The first cannot claim the phase by order.
                    matches.observe(&inst, None, &projectiles);
                }
                matches.assign(&mut projectiles);
                assert_eq!(projectiles[0].appearance.model, p.appearance.model);
                assert_eq!(
                    projectiles[0].appearance.particle,
                    if matches!(neg, 0 | 15) { ProjectileParticle::Native(inst.id) } else { ProjectileParticle::Fallback(resource) },
                    "case {neg}"
                );
                assert_eq!(projectiles[0].identity(), original.identity());
                assert_eq!(projectiles[0].visible_since, original.visible_since);
            }
        }
    }
}
