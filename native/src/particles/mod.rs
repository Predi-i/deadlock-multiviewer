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

    #[test]
    fn vpk_particles_cover_all_texture_channels_blends_and_inputs() {
        use std::collections::BTreeSet;
        let Some(archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let Some(vpk) = crate::vpk::shared_pak01() else {
            return;
        };
        let recording =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !recording.is_file() {
            return;
        }
        let frames = crate::ingest::replay_frames(&recording).expect("parse broadcast.bin");
        let mut queue: Vec<String> = frames
            .iter()
            .flat_map(|f| f.native_particles.iter())
            .filter_map(|p| archive.path_for_id(p.resource).map(str::to_owned))
            .collect();
        queue.extend([
            "particles/generic/spirit_orb_ambient.vpcf".to_owned(),
            "particles/generic/spirit_orb_ambient_enemy.vpcf".to_owned(),
            "particles/environment/spirit_orb_dropped_ambient.vpcf".to_owned(),
            "particles/environment/spirit_orb_dropped_ambient_enemy.vpcf".to_owned(),
        ]);

        let known_channels = [
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_A",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_A_RGBALPHA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RALPHA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_R",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_GALPHA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_G",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_BALPHA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_B",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RGBA_RGBALPHA",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A",
            "SPRITECARD_TEXTURE_CHANNEL_MIX_RGB_A_RGBALPHA",
        ];
        let known_tex_types = [
            "SPRITECARD_TEXTURE_DIFFUSE",
            "SPRITECARD_TEXTURE_UVDISTORTION",
            "SPRITECARD_TEXTURE_UVDISTORTION_ZOOM",
            "SPRITECARD_TEXTURE_ZOOM",
            "SPRITECARD_TEXTURE_1D_COLOR_LOOKUP",
        ];
        let known_blends = [
            "PARTICLE_OUTPUT_BLEND_MODE_ALPHA",
            "PARTICLE_OUTPUT_BLEND_MODE_ADD",
            "PARTICLE_OUTPUT_BLEND_MODE_LIGHTEN",
            "PARTICLE_OUTPUT_BLEND_MODE_HALF_BLEND_ADD",
        ];
        let known_set_methods = [
            "PARTICLE_SET_REPLACE_VALUE",
            "PARTICLE_SET_SCALE_INITIAL_VALUE",
            "PARTICLE_SET_ADD_TO_INITIAL_VALUE",
            "PARTICLE_SET_SCALE_CURRENT_VALUE",
            "PARTICLE_SET_ADD_TO_CURRENT_VALUE",
        ];
        let known_map_types = [
            "PF_MAP_TYPE_DIRECT",
            "PF_MAP_TYPE_MULT",
            "PF_MAP_TYPE_REMAP",
            "PF_MAP_TYPE_REMAP_BIASED",
            "PF_MAP_TYPE_CURVE",
            "PF_MAP_TYPE_NOTCHED",
        ];
        let known_input_types = [
            "PF_TYPE_LITERAL",
            "PF_TYPE_RANDOM_UNIFORM",
            "PF_TYPE_RANDOM_BIASED",
            "PF_TYPE_PARTICLE_AGE",
            "PF_TYPE_PARTICLE_AGE_NORMALIZED",
            "PF_TYPE_PARTICLE_LIFETIME",
            "PF_TYPE_PARTICLE_NUMBER",
            "PF_TYPE_PARTICLE_NUMBER_NORMALIZED",
            "PF_TYPE_PARTICLE_SPEED",
            "PF_TYPE_PARTICLE_NOISE",
            "PF_TYPE_PARTICLE_FLOAT",
            "PF_TYPE_PARTICLE_VECTOR_COMPONENT",
            "PF_TYPE_CONTROL_POINT_COMPONENT",
            "PF_TYPE_CONTROL_POINT_SPEED",
            "PF_TYPE_CONTROL_POINT_DISTANCE",
            "PF_TYPE_COLLECTION_AGE",
            "PF_TYPE_EMITTER_AGE",
            "PF_TYPE_CLOSEST_CAMERA_DISTANCE",
            "PVEC_TYPE_LITERAL",
            "PVEC_TYPE_LITERAL_COLOR",
            "PVEC_TYPE_CP_VALUE",
            "PVEC_TYPE_PARTICLE_VECTOR",
            "PVEC_TYPE_FLOAT_COMPONENTS",
            "PVEC_TYPE_RANDOM_UNIFORM",
            "PVEC_TYPE_RANDOM_UNIFORM_OFFSET",
            "PVEC_TYPE_FLOAT_INTERP_GRADIENT",
        ];

        let mut visited = BTreeSet::new();
        let mut unknown = BTreeSet::new();

        while let Some(path) = queue.pop() {
            if !visited.insert(path.clone()) {
                continue;
            }
            let Ok(kv) = crate::vpk::read_kv3(&vpk, &crate::vpk::compiled_path(&path)) else {
                continue;
            };
            if let Some(children) = kv.get("m_Children").and_then(|v| v.as_array()) {
                for c in children {
                    if c.get("m_bDisableChild").and_then(|v| v.as_bool()) == Some(true) {
                        continue;
                    }
                    if let Some(cp) = c.get("m_ChildRef").and_then(|v| v.as_string()) {
                        queue.push(crate::vpk::normalize_canonical(cp));
                    }
                }
            }
            for sec in ["m_Emitters", "m_Initializers", "m_Operators", "m_Renderers"] {
                let Some(arr) = kv.get(sec).and_then(|v| v.as_array()) else {
                    continue;
                };
                for item in arr {
                    if item.get("m_bDisableOperator").and_then(|v| v.as_bool()) == Some(true) {
                        continue;
                    }
                    if let Some(sm) = item.get("m_nSetMethod").and_then(|v| v.as_string())
                        && !known_set_methods.contains(&sm)
                    {
                        unknown.insert(format!("SetMethod:{sm}"));
                    }
                    if let Some(bm) = item.get("m_nOutputBlendMode").and_then(|v| v.as_string())
                        && !known_blends.contains(&bm)
                    {
                        unknown.insert(format!("BlendMode:{bm}"));
                    }
                    if let Some(iv) = item.get("m_InputValue") {
                        if let Some(t) = iv.get("m_nType").and_then(|v| v.as_string())
                            && !known_input_types.contains(&t)
                        {
                            unknown.insert(format!("InputType:{t}"));
                        }
                        if let Some(m) = iv.get("m_nMapType").and_then(|v| v.as_string())
                            && !known_map_types.contains(&m)
                        {
                            unknown.insert(format!("MapType:{m}"));
                        }
                    }
                    if let Some(tarr) = item.get("m_vecTexturesInput").and_then(|v| v.as_array()) {
                        for te in tarr {
                            if te.get("m_bEnabled").and_then(|v| v.as_bool()) == Some(false) {
                                continue;
                            }
                            if let Some(tt) = te.get("m_nTextureType").and_then(|v| v.as_string())
                                && !known_tex_types.contains(&tt)
                            {
                                unknown.insert(format!("TextureType:{tt}"));
                            }
                            if let Some(tc) = te.get("m_nTextureChannels").and_then(|v| v.as_string())
                                && !known_channels.contains(&tc)
                            {
                                unknown.insert(format!("TextureChannel:{tc}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            visited.len() >= 100,
            "expected >= 100 unique VPK particle systems, scanned {}",
            visited.len()
        );
        assert!(
            unknown.is_empty(),
            "unhandled VPK particle enums found across {} systems: {unknown:#?}",
            visited.len()
        );
    }
}
