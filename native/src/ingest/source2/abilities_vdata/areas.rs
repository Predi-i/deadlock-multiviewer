//! Interpret world-area phases from the same PM instances used for drawing.
//! No second clock, packet tracker, synthesized onset or extra mesh. A stop
//! ends gameplay evidence, not the native graph's independent endcap.

use super::{KvValue, bullet_particle, kv_f32};
use crate::match_state::{
    particles::NativeParticleInstance,
    world_effects::{WorldEffect, WorldEffectKind as Kind},
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Warning { seconds: f32 },
    Burst,
    Persistent { height: f32 },
}

#[derive(Default)]
pub(super) struct AreaIndex(HashMap<u64, Option<Role>>);

fn positive(v: &KvValue) -> Option<f32> {
    let n = kv_f32(v).or_else(|| v.as_string()?.parse::<f32>().ok())?;
    (n.is_finite() && n > 0.).then_some(n)
}

impl AreaIndex {
    fn add(&mut self, id: u64, role: Role) {
        self.0
            .entry(id)
            .and_modify(|previous| {
                if *previous != Some(role) {
                    *previous = None;
                }
            })
            .or_insert(Some(role));
    }

    pub(super) fn observe(&mut self, entry: &KvValue) {
        let KvValue::Object(fields) = entry else {
            return;
        };
        let Some(properties) = entry.get("m_mapAbilityProperties") else {
            return;
        };
        let Some(seconds) = properties
            .get("ArmingDuration")
            .and_then(|v| v.get("m_strValue"))
            .and_then(positive)
        else {
            return;
        };
        let Some(KvValue::Object(variants)) = entry.get("m_mapProjectileInfos") else {
            return;
        };
        if properties.get("Radius").is_none() {
            return;
        }
        let Some(burst) = bullet_particle(entry.get("m_ExplodeParticle")) else {
            return;
        };
        // Require an explicit warning graph, radius property, timer and burst.
        // An explosion reference by itself cannot identify the launching cast.
        let mut warnings = variants
            .values()
            .filter_map(|v| bullet_particle(v.get("m_warningParticle")));
        let Some(first) = warnings.next() else { return };
        self.add(first, Role::Warning { seconds });
        for id in warnings {
            self.add(id, Role::Warning { seconds });
        }
        self.add(burst, Role::Burst);
        // A periodic volume must have one unambiguous particle and authored
        // height. Confirm that height independently in the incoming CP1.Z.
        for value in fields.values() {
            let KvValue::Object(modifier) = value else {
                continue;
            };
            let Some(height) = value.get("m_flHeight").and_then(positive) else {
                continue;
            };
            if value.get("m_flTickRate").and_then(positive).is_none() {
                continue;
            }
            let mut resources = modifier.values().filter_map(|v| bullet_particle(Some(v)));
            if let (Some(id), None) = (resources.next(), resources.next()) {
                self.add(id, Role::Persistent { height });
            }
        }
    }

    pub(super) fn sample(
        &self,
        tick: i32,
        interval: f32,
        p: &NativeParticleInstance,
    ) -> Option<WorldEffect> {
        let role = (*self.0.get(&p.resource)?)?;
        if !p.visible || p.start_tick > tick || p.stop_tick.is_some_and(|stop| tick >= stop) {
            return None;
        }
        // A frozen fallback can sustain particles, but it does not prove a
        // current area centre or radius. Keep confirmed scalar channels raw.
        let cp = |index| {
            p.points
                .iter()
                .find(|pt| pt.index == index && pt.binding_current)
                .map(|pt| pt.position)
        };
        let position = cp(0)?;
        if !position.into_iter().all(f32::is_finite) {
            return None;
        }
        let age = tick.checked_sub(p.start_tick)?;
        let (kind, radius) = match role {
            Role::Warning { seconds } => {
                if p.released
                    && (!interval.is_finite()
                        || interval <= 0.
                        || age >= (seconds / interval).round().max(1.) as i32)
                {
                    return None;
                }
                (Kind::Warning, cp(2)?[0])
            }
            // Only the onset is established here. Child renderers have their
            // own lifetimes; a released index is not their retirement signal.
            Role::Burst if age == 0 => (Kind::Explosion, cp(1)?[0]),
            Role::Persistent { height } if !p.released => {
                let [r, _, z] = cp(1)?;
                if !z.is_finite() || (z - height).abs() > 0.01 {
                    return None;
                }
                (Kind::Residue, r)
            }
            _ => return None,
        };
        (radius.is_finite() && radius > 0.).then_some(WorldEffect {
            kind,
            start_tick: p.start_tick,
            position,
            radius,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{match_state::particles::ControlPointSample, source2_resource::resource_id};

    fn object<const N: usize>(entries: [(&str, KvValue); N]) -> KvValue {
        KvValue::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }

    fn record(name: &str, duration: f64, height: f64) -> KvValue {
        let path = |phase| KvValue::String(format!("{name}/{phase}.vpcf"));
        object([
            (
                "m_mapAbilityProperties",
                object([
                    (
                        "Radius",
                        object([("m_strValue", KvValue::String("1m".into()))]),
                    ),
                    (
                        "ArmingDuration",
                        object([("m_strValue", KvValue::String(duration.to_string()))]),
                    ),
                ]),
            ),
            (
                "m_mapProjectileInfos",
                object([("variant", object([("m_warningParticle", path("a"))]))]),
            ),
            ("m_ExplodeParticle", path("b")),
            (
                "unrelated_modifier",
                object([
                    ("m_flTickRate", KvValue::Float(0.5)),
                    ("m_flHeight", KvValue::Float(height)),
                    ("renamed_graph", path("c")),
                ]),
            ),
        ])
    }

    fn sample(id: u64, resource: u64, r: f32, h: f32) -> NativeParticleInstance {
        let cp = |index, position| ControlPointSample {
            binding_current: true,
            index,
            position,
            orientation: [0., 0., 0., 1.],
        };
        NativeParticleInstance {
            id,
            resource,
            start_tick: 10,
            stop_tick: None,
            released: true,
            visible: true,
            tint: None,
            points: vec![
                cp(0, [4., 5., 6.]),
                cp(1, [r, 1., h]),
                cp(2, [r + 1., 2., 3.]),
            ],
        }
    }

    #[test]
    fn area_phase_uses_authored_timer_raw_scalar_and_native_instance_lifetime() {
        for (name, seconds, r, h) in [
            ("alpha", 0.5, 160., 56.),
            ("beta", 1.25, 300., 90.),
            ("alpha", 0.25, 480., 20.),
        ] {
            let mut index = AreaIndex::default();
            index.observe(&record(name, seconds, h));
            let make = |id, phase| {
                sample(
                    id,
                    resource_id(&format!("{name}/{phase}.vpcf")),
                    r,
                    h as f32,
                )
            };
            let mut warning = make(1, "a");
            let burst = make(2, "b");
            let mut volume = make(3, "c");
            let end = 10 + (seconds * 64.) as i32;
            let at = |t, p: &NativeParticleInstance| index.sample(t, 1. / 64., p);
            assert_eq!(at(end - 1, &warning).unwrap().radius, r + 1.);
            assert!(at(end, &warning).is_none());
            assert!(at(9, &warning).is_none());
            assert_eq!(at(10, &burst).unwrap().radius, r);
            assert!(at(11, &burst).is_none());
            assert!(at(10, &volume).is_none());
            volume.released = false;
            assert_eq!(at(70, &volume).unwrap().radius, r);
            volume.stop_tick = Some(12);
            assert!(at(12, &volume).is_none());
            assert_eq!(at(11, &volume).unwrap().position, [4., 5., 6.]);
            volume.points[1].position[2] += 1.;
            assert!(at(10, &volume).is_none());
            warning.visible = false;
            assert!(at(10, &warning).is_none());
            warning.visible = true;
            warning.points[2].position[0] = f32::NAN;
            assert!(at(10, &warning).is_none());
            index.observe(&record(name, seconds * 2., h));
            assert!(index.sample(10, 1. / 64., &make(4, "a")).is_none());
        }
    }

    #[test]
    fn area_projection_requires_current_anchor_and_scalar_channels() {
        let mut index = AreaIndex::default();
        index.observe(&record("test", 0.5, 50.));
        for (phase, dimension, kind) in [
            ("a", 2, Kind::Warning),
            ("b", 1, Kind::Explosion),
            ("c", 1, Kind::Residue),
        ] {
            let mut p = sample(10, resource_id(&format!("test/{phase}.vpcf")), 160., 50.);
            p.released = kind != Kind::Residue;
            // An orientation-only CP0 and a real world origin can both be zero.
            p.points[0].position = [0.; 3];
            let project = |p: &NativeParticleInstance| index.sample(10, 1. / 64., p);
            for cp in [0, dimension] {
                p.points[cp].binding_current = false;
                assert!(project(&p).is_none(), "{kind:?} accepts stale CP{cp}");
                p.points[cp].binding_current = true;
            }
            p.points[3 - dimension].binding_current = false;
            let area = project(&p).unwrap();
            assert_eq!(area.kind, kind);
            assert_eq!(area.radius, p.points[dimension].position[0]);
        }
    }

    #[test]
    fn area_reuse_never_revives_a_cancelled_or_future_phase() {
        for name in ["alpha", "other"] {
            let mut index = AreaIndex::default();
            index.observe(&record(name, 0.5, 50.));
            let path = |leaf| resource_id(&format!("{name}/{leaf}.vpcf"));
            let mut a = sample(123, path("a"), 279., 50.);
            let mut b = sample(123, path("c"), 420., 50.);
            let mut other = sample(124, path("a"), 421., 50.);
            a.stop_tick = Some(13);
            b.released = false;
            b.start_tick = 13;
            b.stop_tick = Some(25);
            other.start_tick = 12;
            other.points[0].position = [8., 9., 10.];
            let radii = |t| {
                [&a, &b, &other]
                    .into_iter()
                    .filter_map(|p| index.sample(t, 1. / 64., p).map(|w| w.radius))
                    .collect::<Vec<_>>()
            };
            assert_eq!(radii(12), [280., 422.]);
            assert_eq!(radii(13), [420., 422.]);
            assert_eq!(radii(25), [422.]);
            assert!(radii(44).is_empty());
            assert_eq!(radii(12), [280., 422.]);
            // Same numeric ID, new start and resource, no stale inference.
            b.resource = path("missing");
            assert!(index.sample(13, 1. / 64., &b).is_none());
        }
    }

    #[test]
    fn raw_pm_area_early_destroy_and_same_index_reuse_preserve_only_proven_phases() {
        use crate::ingest::source2::{
            native_particles::NativeParticleTracker,
            particles::{Create, Destroy, ParticleMessage, UpdatePos},
        };
        use haste::valveprotos::common::CMsgVector;
        use prost::Message as _;

        for (immediate, address, name) in [(false, 44, "raw_alpha"), (true, 91, "raw_beta")] {
            let mut index = AreaIndex::default();
            index.observe(&record(name, 0.5, 50.));
            let warning = resource_id(&format!("{name}/a.vpcf"));
            let mut tracker = NativeParticleTracker::default();
            let base = |kind| ParticleMessage { kind, index: Some(address), ..Default::default() };
            let create = || ParticleMessage {
                create: Some(Create { resource: warning, attach_type: Some(8), owner: None }),
                ..base(0)
            };
            let pos = |point: i32, [x, y, z]: [f32; 3]| ParticleMessage {
                update_pos: Some(UpdatePos { point, position: Some(CMsgVector {
                    x: Some(x), y: Some(y), z: Some(z), w: None,
                }) }),
                ..base(1)
            };
            let destroy = || ParticleMessage { destroy: Some(Destroy { immediate }), ..base(7) };
            let push = |t, tracker: &mut NativeParticleTracker, p: ParticleMessage| {
                let raw = p.encode_to_vec();
                tracker.apply(t, &ParticleMessage::decode(raw.as_slice()).unwrap());
            };
            let snapshot = |t, tracker: &mut NativeParticleTracker| {
                tracker.snapshot_with_serials(t, |_| None, |_| None)
            };
            let areas = |t, native: &[NativeParticleInstance]| native.iter()
                .filter_map(|p| index.sample(t, 1. / 64., p)).collect::<Vec<_>>();

            // CP and close packets without an indexed CREATE cannot establish a phase.
            push(9, &mut tracker, pos(0, [77., 1., 2.]));
            push(9, &mut tracker, destroy());
            assert!(snapshot(9, &mut tracker).is_empty());
            push(10, &mut tracker, create());
            push(10, &mut tracker, pos(0, [1., 2., 3.]));
            push(10, &mut tracker, pos(2, [160., 1., 2.]));
            let first = snapshot(10, &mut tracker);
            assert_eq!(first.len(), 1);
            let old = first[0].id;
            assert_eq!(areas(10, &first)[0].radius, 160.);

            push(12, &mut tracker, destroy());
            let cancelled = snapshot(12, &mut tracker);
            assert!(areas(12, &cancelled).is_empty());
            assert_eq!(cancelled.len(), usize::from(!immediate));
            if let Some(tail) = cancelled.first() {
                assert_eq!((tail.id, tail.stop_tick), (old, Some(12)));
            }
            // Index recycling is not the previous particle's identity or CP0.
            push(12, &mut tracker, create());
            push(12, &mut tracker, pos(2, [420., 1., 2.]));
            let incomplete = snapshot(12, &mut tracker);
            assert!(areas(12, &incomplete).is_empty());
            let new = incomplete.iter().find(|p| p.id != old).expect("fresh CP2 only");
            assert_eq!(new.start_tick, 12);
            assert!(!new.points.iter().any(|p| p.index == 0));
            let fresh_id = new.id;
            push(12, &mut tracker, pos(0, [7., 8., 9.]));
            let fresh = snapshot(12, &mut tracker);
            assert!(fresh.iter().any(|p| p.id == fresh_id && p.stop_tick.is_none()));
            let output = areas(12, &fresh);
            assert_eq!(output.len(), 1);
            assert_eq!((output[0].kind, output[0].start_tick, output[0].position, output[0].radius),
                (Kind::Warning, 12, [7., 8., 9.], 420.));
        }
    }

    #[test]
    fn mounted_area_registry_preserves_recorded_world_control_points() {
        if crate::vpk::shared_pak01().is_none() {
            eprintln!("needs mounted abilities VData");
            return;
        }
        let index = &super::super::TABLE
            .get_or_init(super::super::build_table)
            .areas;
        let mut p = sample(82681, 0x8707_d24d_71c9_0747, 460.62988, 80.);
        p.points[0].position = [-6181.36475, -4644.25195, 386.07611];
        p.points[2].position = [460.62988; 3];
        p.start_tick = 112196;
        assert_eq!(
            index.sample(112246, 1. / 64., &p).unwrap().kind,
            Kind::Warning
        );
        assert!(index.sample(112247, 1. / 64., &p).is_none());
        p.start_tick = 112247;
        p.id = 82701;
        p.resource = 0xe6e9_8cb8_41bc_e467;
        p.points[0].position = [-6180.51367, -4645.4873, 386.07611];
        p.points[1].position = [460.62988; 3];
        assert_eq!(
            index.sample(112247, 1. / 64., &p).unwrap().kind,
            Kind::Explosion
        );
        p.id = 82710;
        p.resource = 0x21cb_3352_d414_e798;
        p.released = false;
        p.stop_tick = Some(112631);
        p.points[1].position[2] = 80.;
        assert_eq!(
            index.sample(112630, 1. / 64., &p).unwrap().kind,
            Kind::Residue
        );
        assert!(index.sample(112631, 1. / 64., &p).is_none());
    }
}
