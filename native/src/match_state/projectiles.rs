use bevy::prelude::*;

use super::Timeline;
use crate::spatial::model_rotation;

// Reserved for projected single-tracer ability bullets, above all 14-bit network edicts.
pub(crate) const ABILITY_BULLET_INDICES: std::ops::Range<i32> = 0x4000..0x4040;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ProjectileAppearance {
    pub(crate) model: Option<u64>,
    pub(crate) particle: ProjectileParticle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum ProjectileParticle {
    #[default]
    None,
    Fallback(u64),
    /// A specific, fully resolved ParticleManager lifetime, not a resource ID.
    Native(u64),
}

impl ProjectileParticle {
    pub(crate) fn fallback(self) -> Option<u64> {
        match self {
            Self::Fallback(resource) => Some(resource),
            Self::None | Self::Native(_) => None,
        }
    }
}

impl From<Option<u64>> for ProjectileParticle {
    fn from(resource: Option<u64>) -> Self {
        resource.map_or(Self::None, Self::Fallback)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Projectile {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) visible_since: i32,
    pub(crate) appearance: ProjectileAppearance,
    pub(crate) position: [f32; 3],
    pub(crate) rotation: Option<[f32; 3]>,
    pub(crate) scale: Option<f32>,
    pub(crate) radius: Option<f32>,
    pub(crate) width: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectileKey((i32, u32), i32, ProjectileAppearance);

#[derive(Clone, Copy)]
pub(crate) struct ProjectilePose {
    pub(crate) source_position: [f32; 3],
    start_angles: [f32; 3],
    end_angles: Option<[f32; 3]>,
    blend: f32,
}

impl ProjectilePose {
    pub(crate) fn model_rotation(self) -> Quat {
        self.rotation(model_rotation)
    }

    pub(crate) fn source_rotation(self) -> Quat {
        self.rotation(|[pitch, yaw, roll]| {
            Quat::from_euler(
                EulerRot::ZYX,
                yaw.to_radians(),
                pitch.to_radians(),
                roll.to_radians(),
            )
        })
    }

    fn rotation(self, convert: impl Fn([f32; 3]) -> Quat) -> Quat {
        let start = convert(self.start_angles);
        match self.end_angles {
            Some(end) if end != self.start_angles && self.blend > 0.0 => {
                start.slerp(convert(end), self.blend)
            }
            _ => start,
        }
    }
}

impl Projectile {
    pub(crate) fn identity(&self) -> (i32, u32) {
        (self.entity_index, self.serial)
    }

    fn interpolate(&self, next: &[Self], blend: f32) -> ProjectilePose {
        let mut pose = ProjectilePose {
            source_position: self.position,
            start_angles: self.rotation.unwrap_or_default(),
            end_angles: None,
            blend,
        };
        if let Some(next) = next
            .binary_search_by_key(&self.entity_index, |sample| sample.entity_index)
            .ok()
            .map(|index| &next[index])
            .filter(|next| {
                next.identity() == self.identity()
                    && next.visible_since == self.visible_since
                    && next.appearance == self.appearance
            })
        {
            pose.source_position = Vec3::from_array(self.position)
                .lerp(Vec3::from_array(next.position), blend)
                .to_array();
            // The default orientation is a display fallback, not a received
            // starting sample. Keep position independent of angle coverage.
            pose.end_angles = self.rotation.and(next.rotation);
        }
        pose
    }
}

/// A warmup request, never a simulation or draw command. A numeric system ID
/// and a model ID occupy different namespaces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProjectileAsset {
    System(u64),
    Model(u64),
}

const MAX_PREWARM_FRAMES: usize = 2 * crate::TICKS_PER_SECOND as usize;

fn prewarm(
    upcoming: impl Iterator<Item = ProjectileAppearance>,
    free_slots: usize,
    mut request: impl FnMut(ProjectileAsset) -> bool,
) -> usize {
    use ProjectileAsset::{Model, System};

    // Bound a cold scan as well as a fully cached scan. Do not retain misses
    // between ticks: denial, rewind and stream changes must all be retryable.
    let budget = free_slots.min(2);
    if budget == 0 {
        return 0;
    }
    let mut seen = [None; 32];
    let (mut probes, mut admitted) = (0, 0);
    for a in upcoming.take(256) {
        for asset in [a.particle.fallback().map(System), a.model.map(Model)]
            .into_iter()
            .flatten()
        {
            if matches!(asset, System(0 | u64::MAX) | Model(0 | u64::MAX))
                || seen[..probes].contains(&Some(asset))
            {
                continue;
            }
            seen[probes] = Some(asset);
            probes += 1;
            admitted += usize::from(request(asset));
            if admitted == budget || probes == seen.len() {
                return admitted;
            }
        }
    }
    admitted
}

impl Timeline {
    /// Called only after active objects have queued their resources. Return
    /// the number of new async loads; cache hits consume no queue slots.
    pub(crate) fn prewarm_projectiles(
        &self,
        free_slots: usize,
        request: impl FnMut(ProjectileAsset) -> bool,
    ) -> usize {
        let Some(now) = self.last_tick else { return 0 };
        if self.source != super::Source::Live || free_slots == 0 {
            return 0;
        }
        let upcoming = self
            .upcoming_frames()
            .take(MAX_PREWARM_FRAMES)
            .filter(move |frame| frame.tick > now)
            .flat_map(|frame| frame.projectiles.iter().map(|sample| sample.appearance));
        prewarm(upcoming, free_slots, request)
    }

    pub(crate) fn projectile_samples(&self) -> impl Iterator<Item = &Projectile> {
        self.projectiles.iter()
    }

    pub(crate) fn projectile_native_claims(&self) -> impl Iterator<Item = (u64, &Projectile)> + '_ {
        self.projectiles.iter().filter_map(|p| {
            let ProjectileParticle::Native(id) = p.appearance.particle else {
                return None;
            };
            Some((id, p))
        })
    }

    pub(crate) fn projectile_keys(&self) -> impl Iterator<Item = ProjectileKey> + '_ {
        self.projectiles
            .iter()
            .map(|p| ProjectileKey(p.identity(), p.visible_since, p.appearance))
    }

    pub(crate) fn projectile_poses(
        &self,
    ) -> impl Iterator<Item = (Projectile, ProjectilePose)> + '_ {
        let next = self
            .next_frame()
            .filter(|frame| Some(frame.tick) > self.last_tick)
            .map_or(&[][..], |frame| frame.projectiles.as_slice());
        let blend = self.blend();
        self.projectiles
            .iter()
            .map(move |&projectile| (projectile, projectile.interpolate(next, blend)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projectile_handoff_preserves_appearance_layout() {
        let optional_id = std::mem::size_of::<Option<u64>>();
        assert_eq!(std::mem::size_of::<ProjectileParticle>(), optional_id);
        assert_eq!(std::mem::size_of::<ProjectileAppearance>(), 2 * optional_id);
        assert_eq!(ProjectileParticle::Native(123).fallback(), None);
        assert_eq!(ProjectileParticle::Fallback(123).fallback(), Some(123));
    }

    #[test]
    fn prewarm_live_only_nearest_future_with_no_timeline_side_effects() {
        use crate::match_state::{Frame, Source};
        use ProjectileAsset::{Model, System};

        let frame = |tick, particle: Option<u64>, model| Frame {
            tick,
            players: vec![],
            effects: vec![],
            objectives: vec![],
            projectiles: vec![Projectile {
                entity_index: 19,
                serial: 5,
                visible_since: tick,
                appearance: ProjectileAppearance {
                    model,
                    particle: particle.into(),
                },
                position: [1., 2., 3.],
                rotation: None,
                scale: None,
                radius: None,
                width: None,
            }],
            world_props: vec![],
            links: vec![],
            native_particles: vec![],
            world_effects: vec![],
            pickups: vec![],
            urns: vec![],
            urn_return: None,
            rifts: vec![],
            match_time_secs: None,
        };
        let mut timeline = Timeline::new(vec![frame(101, Some(12), None)]);
        assert_eq!(timeline.prewarm_projectiles(2, |_| panic!("demo")), 0);
        timeline.reset(Source::Live);
        let edge = 100 + MAX_PREWARM_FRAMES as i32;
        for f in [
            frame(99, Some(88), None),
            frame(100, Some(77), None),
            frame(101, Some(55), Some(55)),
            frame(102, Some(55), None),
            frame(edge, Some(66), None),
            frame(edge + 1, Some(11), None),
        ] {
            timeline.push_live(f)
        }
        assert_eq!(
            timeline.prewarm_projectiles(2, |_| panic!("no published frame")),
            0
        );
        timeline.latch(&frame(100, Some(77), None));
        let before = timeline.projectiles[0];
        let mut probes = Vec::new();
        let admitted = timeline.prewarm_projectiles(8, |asset| {
            probes.push(asset);
            // The first system load was cached; the next two were queued.
            asset != System(55)
        });
        assert_eq!(admitted, 2);
        assert_eq!(probes, [System(55), Model(55), System(66)]);
        assert_eq!(timeline.last_tick, Some(100));
        assert_eq!(timeline.next_frame().map(|f| f.tick), Some(101));
        assert_eq!(timeline.projectiles[0].identity(), before.identity());
        assert_eq!(timeline.projectiles[0].appearance, before.appearance);
        assert_eq!(timeline.projectiles[0].position, before.position);
        assert_eq!(timeline.prewarm_projectiles(0, |_| panic!("busy")), 0);
    }

    #[test]
    fn prewarm_deduplicates_before_probes_and_spends_only_real_admissions() {
        use ProjectileAsset::{Model, System};
        let both = ProjectileAppearance {
            model: Some(11),
            particle: ProjectileParticle::Fallback(11),
        };
        let other = ProjectileAppearance {
            model: Some(32),
            particle: ProjectileParticle::Fallback(22),
        };
        let bad = ProjectileAppearance {
            model: Some(0),
            particle: ProjectileParticle::Fallback(u64::MAX),
        };
        let paths = [bad, both, both, bad, both, other];
        let mut probes = Vec::new();
        let admitted = prewarm(paths.into_iter(), 100, |id| {
            probes.push(id);
            id != System(11)
        });
        assert_eq!(probes, [System(11), Model(11), System(22)]);
        assert_eq!(admitted, 2);
        // No stale skip on rewind: a formerly unavailable graph can win.
        assert_eq!(prewarm(paths.into_iter(), 1, |id| id == System(11)), 1);
        assert_eq!(prewarm(paths.into_iter(), 0, |_| panic!("full queue")), 0);
        let mut count = 0;
        assert_eq!(
            prewarm(
                (1..).map(|id| ProjectileAppearance {
                    particle: ProjectileParticle::Fallback(id),
                    model: None
                }),
                2,
                |_| {
                    count += 1;
                    false
                }
            ),
            0
        );
        assert_eq!(count, 32);
        count = 0;
        assert_eq!(
            prewarm(std::iter::repeat(both).inspect(|_| count += 1), 2, |_| {
                false
            }),
            0
        );
        assert_eq!(count, 256);
    }

    #[test]
    fn projectile_trail_and_model_follow_shortest_turn_over_yaw_wrap() {
        let start = Projectile {
            entity_index: 19,
            serial: 5,
            visible_since: 10,
            appearance: ProjectileAppearance::default(),
            position: [10., 0., 0.],
            rotation: Some([0., 170., 0.]),
            scale: None,
            radius: None,
            width: None,
        };
        let turned = Projectile {
            position: [20., 0., 0.],
            rotation: Some([0., -170., 0.]),
            ..start
        };
        let middle = start.interpolate(&[turned], 0.5);
        assert_eq!(middle.source_position, [15., 0., 0.]);
        assert!((middle.source_rotation() * Vec3::X + Vec3::X).length() < 1e-5);
        assert!(
            middle
                .model_rotation()
                .dot(model_rotation([0., 180., 0.]))
                .abs()
                > 1.0 - 1e-5
        );
        let reentered = Projectile {
            visible_since: 11,
            ..turned
        };
        let no_blend = start.interpolate(&[reentered], 0.5);
        assert_eq!(no_blend.source_position, start.position);
        assert!(
            no_blend
                .source_rotation()
                .dot(middle.source_rotation())
                .abs()
                < 0.999
        );
    }

    #[test]
    fn projectile_missing_orientation_cannot_blend_from_an_invented_start() {
        let omitted = Projectile {
            entity_index: 41, serial: 1301, visible_since: 80,
            appearance: ProjectileAppearance::default(), position: [10., 0., 0.],
            rotation: None, scale: None, radius: None, width: None,
        };
        let end = Projectile {
            position: [20., 0., 0.], rotation: Some([0., 120., 0.]), ..omitted
        };
        let explicit_zero = Projectile { rotation: Some([0.; 3]), ..omitted };
        let real_half = explicit_zero.interpolate(&[end], 0.5);
        let sixty_deg = Vec3::new(0.5, 0.866_025_4, 0.);
        assert!((real_half.source_rotation() * Vec3::X).distance(sixty_deg) < 1e-5);
        assert!(real_half.model_rotation().dot(model_rotation([0., 60., 0.])).abs() > 0.999_99);
        let right_missing = end.interpolate(&[omitted], 0.5);
        let right_missing_reference = end.interpolate(&[], 0.0);
        assert!(right_missing.source_rotation().dot(right_missing_reference.source_rotation()).abs() > 0.999_99);
        assert_eq!(right_missing.source_position, [15., 0., 0.]);

        // Per-lifetime position has both endpoints; orientation does not.
        // Preserve the usual display fallback, but do not use a rotation from
        // an unsampled tick until that endpoint becomes the current sample.
        let default_now = omitted.interpolate(&[], 0.0);
        for right in [end, Projectile { rotation: Some([40., -75., 5.]), ..end }] {
            let still_missing = omitted.interpolate(&[right], 0.5);
            assert_eq!(still_missing.source_position, [15., 0., 0.]);
            assert!(still_missing.source_rotation().dot(default_now.source_rotation()).abs() > 0.999_99,
                "a future orientation cannot manufacture an earlier endpoint");
            assert!(still_missing.model_rotation().dot(default_now.model_rotation()).abs() > 0.999_99);
            let relatch = right.interpolate(&[], 0.0);
            assert!(relatch.source_rotation().dot(default_now.source_rotation()).abs() < 0.99);
        }
        let packed_alias = Projectile { serial: omitted.serial + 1024, ..end };
        let mismatched = omitted.interpolate(&[packed_alias], 0.5);
        assert_eq!(mismatched.source_position, omitted.position);
        assert_eq!(mismatched.source_rotation(), default_now.source_rotation());
    }

    #[test]
    fn interpolation_stays_within_the_same_visible_instance_and_appearance() {
        let start = Projectile {
            entity_index: 19,
            serial: 5,
            visible_since: 10,
            appearance: ProjectileAppearance {
                model: Some(1),
                particle: ProjectileParticle::None,
            },
            position: [10., 0., 0.],
            rotation: None,
            scale: Some(1.),
            radius: None,
            width: None,
        };
        let end = Projectile {
            position: [20., 0., 0.],
            ..start
        };
        assert_eq!(
            start.interpolate(&[end], 0.5).source_position,
            [15., 0., 0.]
        );
        for unrelated in [
            Projectile { serial: 6, ..end },
            Projectile {
                visible_since: 11,
                ..end
            },
            Projectile {
                appearance: ProjectileAppearance::default(),
                ..end
            },
        ] {
            assert_eq!(
                start.interpolate(&[unrelated], 0.5).source_position,
                start.position
            );
        }
        assert_eq!(start.interpolate(&[], 0.5).source_position, start.position);
    }
}
