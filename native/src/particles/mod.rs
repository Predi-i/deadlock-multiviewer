pub(crate) mod archive;
pub(crate) mod expr;
pub(crate) mod material;
pub(crate) mod render;
pub(crate) mod sim;

use bevy::prelude::*;

pub(crate) use render::NativeParticleEngine;

pub(crate) fn register(app: &mut App) {
    material::register_material(app);
    render::register_renderer(app);
}

#[cfg(test)]
mod tests {
    use super::{archive::VpkParticleArchive, sim::ParticleSimWorld};
    use crate::{
        match_state::particles::ControlPointSample,
        source2_resource::resource_id,
    };

    #[test]
    fn vpk_archive_compiles_and_simulates_soul_orbs_dynamo_wave_and_abrams() {
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let mut sim = ParticleSimWorld::default();
        let cp0 = [ControlPointSample {
            index: 0,
            position: [100.0, 200.0, 50.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        }];
        let targets = [
            "particles/generic/spirit_orb_ambient.vpcf",
            "particles/generic/spirit_orb_ambient_enemy.vpcf",
            "particles/environment/spirit_orb_dropped_ambient.vpcf",
            "particles/abilities/dynamo/dynamo_gravity_wave.vpcf",
            "particles/abilities/abrams/abrams_charge.vpcf",
        ];
        sim.begin_frame(0.0);
        for (idx, path) in targets.iter().enumerate() {
            let id = resource_id(path);
            let sys = archive
                .system_by_id(id)
                .unwrap_or_else(|| panic!("expected {path} in Deadlock VPK"));
            assert!(sys.has_visuals(), "{path} should compile with visuals");
            sim.sync_instance(
                idx as u64 + 1,
                id,
                0.0,
                false,
                true,
                None,
                1.0,
                &cp0,
                &mut archive,
                true,
            );
        }
        for step in 1..=20 {
            let dt = sim.begin_frame(step as f64 * (1.0 / 60.0));
            for (idx, path) in targets.iter().enumerate() {
                sim.sync_instance(
                    idx as u64 + 1,
                    resource_id(path),
                    0.0,
                    false,
                    true,
                    None,
                    1.0,
                    &cp0,
                    &mut archive,
                    true,
                );
            }
            sim.step_all(dt, true);
        }
        for (idx, path) in targets.iter().enumerate() {
            let inst = sim
                .instances
                .get(&(idx as u64 + 1))
                .unwrap_or_else(|| panic!("instance missing for {path}"));
            let live: usize = inst.subsystems.iter().map(|s| s.particles.len()).sum();
            assert!(live > 0, "{path} should have live simulated particles");
        }

        // Verify texture opaque-alpha detection and sprite sheets
        let glow = archive
            .decode_texture("materials/particle/glows/glow07.vtex")
            .expect("decode glow07.vtex");
        assert!(glow.opaque_alpha, "glow07.vtex has opaque alpha (luminance-keyed)");

        // Verify 3D model decoding for soul orb and Dynamo wave
        let sphere = archive
            .decode_model("models/particle/aligned_sphere_fx_model.vmdl")
            .expect("decode aligned_sphere_fx_model.vmdl");
        assert!(!sphere.primitives.is_empty());

        let wave = archive
            .decode_model("models/particle/dynamo_gravity_wave_fx_model.vmdl")
            .expect("decode dynamo_gravity_wave_fx_model.vmdl");
        assert!(!wave.primitives.is_empty());
    }

    #[test]
    fn broadcast_native_particles_capture_and_resolve_in_vpk() {
        let Some(archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let recording =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !recording.is_file() {
            return;
        }
        let frames = crate::ingest::replay_frames(&recording).expect("parse broadcast.bin");
        let mut unique = std::collections::HashSet::new();
        for f in &frames {
            for p in &f.native_particles {
                unique.insert(p.resource);
            }
        }
        assert!(
            unique.len() >= 20,
            "expected many unique native particle resources in broadcast.bin, got {}",
            unique.len()
        );
        let resolved = unique
            .iter()
            .filter(|&&id| archive.path_for_id(id).is_some())
            .count();
        assert_eq!(
            resolved,
            unique.len(),
            "every networked particle resource in broadcast.bin should resolve in pak01_dir.vpk"
        );
    }
}
