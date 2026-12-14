pub(crate) mod archive;
pub(crate) mod expr;
pub(crate) mod material;
pub(crate) mod render;
pub(crate) mod sim;
#[cfg(test)]
mod ability_tests;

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
            binding_current: true,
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
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let recording =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !recording.is_file() {
            return;
        }
        let frames = crate::ingest::replay_frames(&recording).expect("parse broadcast.bin");
        super::ability_tests::check_broadcast_moving_path(&frames, &mut archive);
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

    #[test]
    fn core_vpk_and_regression_invariants_hold_on_real_deadlock_assets() {
        use super::{
            archive::{ChannelMix, RendererDef, TextureBlendMode, select_active_textures},
            render::{resolve_tex0_mode, resolve_tex1_mode},
        };
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };

        // 1. Core VPK fallback decodes textures absent from game/citadel/pak01_dir.vpk.
        let core_glow = archive
            .decode_texture("materials/particles/light_flare/light_glow_01.vtex")
            .expect("light_glow_01.vtex should decode from core/pak01_dir.vpk");
        assert!(core_glow.width > 0 && core_glow.height > 0);

        // 2. m_vecColorScale parses m_LiteralColor (not defaulting to white).
        let xp_bits = archive
            .system_by_path("particles/generic/spirit_xp_earned_bits.vpcf")
            .expect("compile spirit_xp_earned_bits.vpcf");
        let bits_color = xp_bits.renderers.iter().find_map(|r| match r {
            RendererDef::Sprites { color_blend, .. } => Some(*color_blend),
            _ => None,
        });
        assert!(
            bits_color.is_some_and(|c| c.x < 0.2 && c.y < 0.3 && c.z < 0.3),
            "spirit_xp_earned_bits m_vecColorScale should be dark tint, got {bits_color:?}"
        );

        // 3. m_flMaxSize screen-fraction parses from FloatExpr objects.
        let xp_ember = archive
            .system_by_path("particles/generic/spirit_xp_earned_ember.vpcf")
            .expect("compile spirit_xp_earned_ember.vpcf");
        let ember_max_size = xp_ember.renderers.iter().find_map(|r| match r {
            RendererDef::Sprites { max_size, .. } => Some(*max_size),
            _ => None,
        });
        assert!(
            ember_max_size.is_some_and(|s| s > 0.0 && s < 0.1),
            "spirit_xp_earned_ember m_flMaxSize should be < 0.1, got {ember_max_size:?}"
        );

        // 4. C_OP_RenderTrails parses m_bIgnoreDT=true on spirit_orb_ambient_streak.
        let orb_streak = archive
            .system_by_path("particles/generic/spirit_orb_ambient_streak.vpcf")
            .expect("compile spirit_orb_ambient_streak.vpcf");
        let streak_ignore_dt = orb_streak.renderers.iter().find_map(|r| match r {
            RendererDef::Trails { ignore_dt, .. } => Some(*ignore_dt),
            _ => None,
        });
        assert_eq!(
            streak_ignore_dt,
            Some(true),
            "spirit_orb_ambient_streak should parse m_bIgnoreDT=true"
        );

        // 5. Gradient textures (m_bReplaceTextureWithGradient) are preserved on dropped soul trail.
        let dropped_trail = archive
            .system_by_path("particles/environment/spirit_orb_dropped_ambient_trail.vpcf")
            .expect("compile spirit_orb_dropped_ambient_trail.vpcf");
        let mut found_gradient = false;
        for r in &dropped_trail.renderers {
            let textures = match r {
                RendererDef::Sprites { textures, .. }
                | RendererDef::Ropes { textures, .. }
                | RendererDef::Trails { textures, .. } => textures,
                RendererDef::Models { .. } | RendererDef::Light { .. } => continue,
            };
            let (t0, t1) = select_active_textures(textures);
            for t in [t0, t1].into_iter().flatten() {
                if let Some(stops) = &t.gradient_stops {
                    assert!(stops.len() >= 2, "gradient stops should be parsed from KV3");
                    found_gradient = true;
                }
            }
        }
        assert!(
            found_gradient,
            "spirit_orb_dropped_ambient_trail must preserve its m_bReplaceTextureWithGradient mask"
        );

        // 6. Channel mix shader modes prevent opaque-square artifacts.
        let ring_blur = archive
            .decode_texture("materials/particle/particle_ring_blur.vtex")
            .expect("decode particle_ring_blur.vtex");
        assert!(
            !ring_blur.opaque_alpha,
            "particle_ring_blur.vtex has a real radial alpha channel"
        );
        assert_eq!(
            resolve_tex0_mode(ChannelMix::RgbAlpha, ring_blur.opaque_alpha, false),
            7,
            "RgbAlpha with real alpha must use mode 7 (t0.a * lum), never mode 4"
        );
        assert_eq!(
            resolve_tex0_mode(ChannelMix::AlphaOrLum, true, false),
            8,
            "AlphaOrLum on opaque-alpha texture must use mode 8 (luminance alpha)"
        );
        assert_eq!(
            resolve_tex1_mode(ChannelMix::RedAsAlpha, TextureBlendMode::Subtract, false),
            19,
            "Subtract blend mode must encode +16 offset in tex1_mode"
        );

        // 7. ENDCAP_ON Decay / RampScalarLinearSimple must NOT kill dropped soul enemy model while alive.
        let mut sim = ParticleSimWorld::default();
        sim.begin_frame(0.0);
        let dropped_enemy_id =
            resource_id("particles/environment/spirit_orb_dropped_ambient_enemy.vpcf");
        let cp0 = [ControlPointSample {
            binding_current: true,
            index: 0,
            position: [0.0, 0.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        }];
        sim.sync_instance(
            1,
            dropped_enemy_id,
            0.25,
            false,
            true,
            None,
            1.0,
            &cp0,
            &mut archive,
            true,
        );
        for step in 1..=60 {
            let dt = sim.begin_frame(step as f64 / 60.0);
            sim.sync_instance(
                1,
                dropped_enemy_id,
                0.25,
                false,
                true,
                None,
                1.0,
                &cp0,
                &mut archive,
                true,
            );
            sim.step_all(dt, true);
        }
        let inst = sim.instances.get(&1).expect("dropped enemy orb alive");
        let model_sub = inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("dropped_ambient_enemy_model"))
            .expect("enemy model subsystem present");
        assert!(
            !model_sub.particles.is_empty(),
            "spirit_orb_dropped_ambient_enemy_model must stay alive while not stopped (ENDCAP_ON Decay)"
        );

        // 8. SoulOrb with CP1=[4.0, 2.2, 1.0] spawns visible model particles with authored radius/alpha.
        let orb_id = resource_id("particles/generic/spirit_orb_ambient.vpcf");
        let orb_cps = [
            ControlPointSample {
                binding_current: true,
                index: 0,
                position: [0.0, 0.0, 100.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
            ControlPointSample {
                binding_current: true,
                index: 1,
                position: [4.0, 2.2, 1.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
        ];
        sim.sync_instance(
            2,
            orb_id,
            0.25,
            false,
            true,
            None,
            1.0,
            &orb_cps,
            &mut archive,
            true,
        );
        let orb_inst = sim.instances.get(&2).expect("soul orb instance");
        let orb_model = orb_inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("spirit_orb_ambient_model"))
            .expect("soul orb model subsystem");
        assert!(
            !orb_model.particles.is_empty(),
            "spirit_orb_ambient_model should have live particles with CP1 set"
        );
        let mp = &orb_model.particles[0];
        assert!(
            mp.radius > 0.3 && mp.alpha > 0.1,
            "spirit_orb_ambient_model particle should have non-zero radius ({}) and alpha ({})",
            mp.radius,
            mp.alpha
        );

        // 9. spirit_xp_earned_enemy runs parent PreEmissionOperators (CP61/CP62 HSV shift)
        //    and PositionLock does not cancel outward particle motion.
        let xp_enemy_id = resource_id("particles/generic/spirit_xp_earned_enemy.vpcf");
        sim.sync_instance(
            3,
            xp_enemy_id,
            0.0,
            false,
            true,
            None,
            1.0,
            &cp0,
            &mut archive,
            true,
        );
        for step in 61..=75 {
            let dt = sim.begin_frame(step as f64 / 60.0);
            let moved_cp0 = [ControlPointSample {
                binding_current: true,
                index: 0,
                position: [(step - 60) as f32 * 4.0, 0.0, 64.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            }];
            sim.sync_instance(
                3,
                xp_enemy_id,
                0.0,
                false,
                true,
                None,
                1.0,
                &moved_cp0,
                &mut archive,
                true,
            );
            sim.step_all(dt, true);
        }
        let xp_inst = sim.instances.get(&3).expect("xp_enemy alive");
        assert!(
            xp_inst.cp_positions[61].x > 0.5 || xp_inst.cp_positions[62].length() > 0.1,
            "spirit_xp_earned_enemy PreEmissionOperators should populate CP61/CP62, got cp61={:?} cp62={:?}",
            xp_inst.cp_positions[61],
            xp_inst.cp_positions[62]
        );

        // 10. All spirit_xp_earned child particle rotation speeds stay in realistic degree units
        //     and outward particles move away from CP0 instead of being frozen by PositionLock.
        let xp_id = resource_id("particles/generic/spirit_xp_earned.vpcf");
        sim.sync_instance(4, xp_id, 0.0, false, true, None, 1.0, &cp0, &mut archive, true);
        for step in 76..=95 {
            let dt = sim.begin_frame(step as f64 / 60.0);
            let moved_cp0 = [ControlPointSample {
                binding_current: true,
                index: 0,
                position: [0.0, (step - 75) as f32 * 3.0, 64.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            }];
            sim.sync_instance(
                4,
                xp_id,
                0.0,
                false,
                true,
                None,
                1.0,
                &moved_cp0,
                &mut archive,
                true,
            );
            sim.step_all(dt, true);
        }
        let xp_ally = sim.instances.get(&4).expect("xp_ally alive");
        let mut max_dist_from_cp0 = 0.0f32;
        for sub in &xp_ally.subsystems {
            for p in &sub.particles {
                assert!(
                    p.rot_speed_deg.abs() <= 3600.0 && p.rotation_deg.is_finite(),
                    "rotation values must stay bounded in degrees"
                );
                max_dist_from_cp0 = max_dist_from_cp0.max(p.pos.distance(xp_ally.cp_positions[0]));
            }
        }
        assert!(
            max_dist_from_cp0 > 1.0,
            "spirit_xp_earned particles should move outward instead of being glued to CP0"
        );
    }

    #[test]
    fn broadcast_particle_textures_decode_across_citadel_and_core_vpks() {
        use std::collections::BTreeSet;
        use super::archive::{RendererDef, select_active_textures};

        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let recording =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !recording.is_file() {
            return;
        }
        let frames = crate::ingest::replay_frames(&recording).expect("parse broadcast.bin");
        let mut ids: BTreeSet<u64> = frames
            .iter()
            .flat_map(|f| f.native_particles.iter().map(|p| p.resource))
            .collect();
        ids.extend([
            resource_id("particles/generic/spirit_orb_ambient.vpcf"),
            resource_id("particles/generic/spirit_orb_ambient_enemy.vpcf"),
            resource_id("particles/environment/spirit_orb_dropped_ambient.vpcf"),
            resource_id("particles/environment/spirit_orb_dropped_ambient_enemy.vpcf"),
        ]);

        let mut tex_paths = BTreeSet::new();
        for id in ids {
            let Some(root) = archive.system_by_id(id) else {
                continue;
            };
            let mut stack = vec![root];
            while let Some(sys) = stack.pop() {
                for r in &sys.renderers {
                    let textures = match r {
                        RendererDef::Sprites { textures, .. }
                        | RendererDef::Ropes { textures, .. }
                        | RendererDef::Trails { textures, .. } => textures,
                        RendererDef::Models { .. } | RendererDef::Light { .. } => continue,
                    };
                    let (t0, t1) = select_active_textures(textures);
                    for t in [t0, t1].into_iter().flatten() {
                        if t.gradient_stops.is_none() {
                            tex_paths.insert(t.path.clone());
                        }
                    }
                }
                for ch in &sys.children {
                    stack.push(std::sync::Arc::clone(&ch.system));
                }
            }
        }
        let mut missing = Vec::new();
        for path in &tex_paths {
            if archive.decode_texture(path).is_err() {
                missing.push(path.clone());
            }
        }
        assert!(
            missing.is_empty(),
            "decoded {}/{} particle textures across citadel+core VPKs; failed: {missing:#?}",
            tex_paths.len() - missing.len(),
            tex_paths.len()
        );
    }

    #[test]
    fn refract_ropes_are_filtered_out() {
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        for path in [
            "particles/abilities/melee_quick_wave_refract.vpcf",
            "particles/abilities/melee_swing_wave_refract.vpcf",
        ] {
            let sys = archive.system_by_path(path).expect("refract rope system");
            assert!(
                sys.renderers.is_empty(),
                "{path} has m_bRefract=true and must not emit normal-map ribbons"
            );
        }
    }

    #[test]
    fn soul_orb_override_textures_promote_zero_alpha_to_visible() {
        let Some(archive) = VpkParticleArchive::open_default() else {
            return;
        };
        for vmat in [
            "materials/models/particle/generic_soul_orb.vmat",
            "materials/models/particle/generic_soul_orb_enemy.vmat",
        ] {
            let tex = archive.override_material_meta(vmat).tex_path;
            let tex_path = tex.expect("soul orb vmat color texture");
            let decoded = archive
                .decode_texture(&tex_path)
                .expect("decode soul orb texture");
            assert!(decoded.opaque_alpha);
            assert!(
                decoded.rgba.chunks_exact(4).all(|px| px[3] == 255),
                "{vmat} texture {tex_path} must promote constant-0 alpha to 255 for StandardMaterial"
            );
        }
    }

    #[test]
    fn zipline_symbol_rings_orient_by_velocity_and_fade_when_start_fade_is_zero() {
        use super::{
            archive::{OrientationType, RendererDef},
            render::quantize_size_params,
            sim::ParticleSimWorld,
        };
        use crate::match_state::particles::ControlPointSample;

        assert_eq!(quantize_size_params(5000.0, 0.0, 0.15), (0, 0, 150));

        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let path = "particles/generic/zipline_bullet_safe_buff_symbol.vpcf";
        let sys = archive.system_by_path(path).expect("zipline symbol vpcf");
        let Some(RendererDef::Sprites {
            orientation,
            start_fade_size,
            end_fade_size,
            ..
        }) = sys.renderers.first()
        else {
            panic!("expected sprite renderer on {path}");
        };
        assert_eq!(*orientation, OrientationType::ParticleNormal);
        assert!(*start_fade_size <= 0.001 && *end_fade_size > 0.05);

        let id = crate::source2_resource::resource_id(path);
        let cp = [ControlPointSample {
            binding_current: true,
            index: 0,
            position: [0.0, 0.0, 100.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        }];
        let mut sim = ParticleSimWorld::default();
        for step in 0..5 {
            let t = 1.0 + step as f64 * (1.0 / 30.0);
            let dt = sim.begin_frame(t);
            sim.sync_instance(1, id, (t - 1.0) as f32, false, true, None, 1.0, &cp, &mut archive, true);
            sim.step_all(dt, true);
        }
        let inst = sim.instances.get(&1).expect("zipline symbol instance");
        let sub = inst.subsystems.first().expect("root subsystem");
        assert_eq!(sub.particles.len(), 3, "expected 3 orbiting rings");
        for p in &sub.particles {
            assert!(
                p.normal.z.abs() < 0.2 && p.normal.length() > 0.9,
                "expected horizontal orbital tangent normal from RemapVelocityToVector, got {:?}",
                p.normal
            );
        }
    }

    #[test]
    fn hard_u_edges_detected_for_unmasked_noise_ribbons() {
        let Some(archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let noise = archive
            .decode_texture("materials/particle/noise/noise_voronoi_tiled/noise_voronoi_alpha.vtex")
            .expect("decode noise_voronoi_alpha");
        assert!(noise.hard_u_edges, "tiled noise ribbon needs auto U-edge fade");

        let glow = archive
            .decode_texture("materials/particle/glows/glow07.vtex")
            .expect("decode glow07");
        assert!(!glow.hard_u_edges, "radial glow already fades to black at edges");
    }

    #[test]
    fn soul_orb_models_parse_ignore_radius_and_vmat_modes() {
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let sys = archive
            .system_by_path("particles/generic/spirit_orb_ambient_model.vpcf")
            .expect("load spirit_orb_ambient_model");
        let shell = sys
            .renderers
            .iter()
            .find_map(|r| match r {
                super::archive::RendererDef::Models {
                    ignore_radius,
                    override_material,
                    alpha_test_field,
                    ..
                } if override_material
                    .as_deref()
                    .is_some_and(|m| m.contains("generic_soul_orb_shell")) =>
                {
                    Some((*ignore_radius, *alpha_test_field))
                }
                _ => None,
            })
            .expect("shell model renderer");
        assert!(shell.0, "generic_soul_orb_shell must set m_bIgnoreRadius=true");
        assert_eq!(shell.1, Some(26), "generic_soul_orb_shell drives $ALPHATEST from field 26");

        let core_meta =
            archive.override_material_meta("materials/models/particle/generic_soul_orb.vmat");
        assert!(
            !core_meta.additive && !core_meta.translucent && core_meta.alpha_test.is_none(),
            "generic_soul_orb.vmat is opaque pbr.vfx, got {core_meta:?}"
        );

        let enemy_meta =
            archive.override_material_meta("materials/models/particle/generic_soul_orb_enemy.vmat");
        assert!(
            !enemy_meta.additive && !enemy_meta.translucent && enemy_meta.alpha_test.is_none(),
            "generic_soul_orb_enemy.vmat is opaque pbr.vfx"
        );
        let enemy_col = enemy_meta.color.expect("enemy orb g_vColorTint1");
        assert!(
            enemy_col.x > 0.9 && enemy_col.y < 0.7 && enemy_col.z < 0.35,
            "enemy orb should parse orange g_vColorTint1, got {enemy_col:?}"
        );

        let shell_meta =
            archive.override_material_meta("materials/models/particle/generic_soul_orb_shell.vmat");
        assert!(
            shell_meta.alpha_test.is_some() && shell_meta.double_sided,
            "generic_soul_orb_shell.vmat must be alpha-tested and double-sided, got {shell_meta:?}"
        );

        let shield_meta =
            archive.override_material_meta("materials/particle/npc/tier1boss_shield.vmat");
        assert!(shield_meta.additive, "tier1boss_shield.vmat must be additive");
    }

    #[test]
    fn soul_orb_size_immediate_despawn_and_no_stop_linger() {
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let rid = crate::source2_resource::resource_id("particles/generic/spirit_orb_ambient.vpcf");
        let mut sim = super::sim::ParticleSimWorld::default();
        let cps = [
            ControlPointSample {
                binding_current: true,
                index: 0,
                position: [0.0, 0.0, 100.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
            ControlPointSample {
                binding_current: true,
                index: 1,
                position: [3.0, 1.0, 1.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
        ];
        for step in 0..10 {
            let dt = sim.begin_frame(step as f64 / 60.0);
            sim.sync_instance(1, rid, 0.25, false, true, None, 1.0, &cps, &mut archive, true);
            sim.set_destroy_on_missing(1, true);
            sim.step_all(dt, true);
        }
        let model_sub = sim
            .instances
            .get(&1)
            .and_then(|i| i.subsystems.iter().find(|s| s.def.path.contains("ambient_model")))
            .expect("ambient_model subsystem");
        assert_eq!(model_sub.particles.len(), 1);
        let r = model_sub.particles[0].radius;
        assert!(
            (0.45..=0.75).contains(&r),
            "standard soul orb model radius scale should be ~0.6 (6 in world), got {r}"
        );

        // Once the orb disappears from timeline.pickups, destroy_on_missing clears it immediately.
        let dt = sim.begin_frame(10.0 / 60.0);
        sim.step_all(dt, true);
        assert!(
            !sim.instances.contains_key(&1),
            "floating soul orb must disappear immediately once removed from timeline.pickups"
        );

        // Even under soft-stop (stopped=true), none of the previously lingering effects
        // may remain alive past 1.5s after stopping.
        let previously_lingering = [
            "particles/generic/spirit_orb_ambient.vpcf",
            "particles/generic/spirit_orb_ambient_enemy.vpcf",
            "particles/environment/spirit_orb_dropped_ambient.vpcf",
            "particles/environment/spirit_orb_dropped_ambient_enemy.vpcf",
            "particles/abilities/frank/frank_painaura_aura.vpcf",
            "particles/npc/tier2boss/tier2boss_electric_beam_charge.vpcf",
            "particles/generic/air_dash.vpcf",
            "particles/generic/air_jump.vpcf",
            "particles/generic/down_dash.vpcf",
            "particles/generic/roll_jump.vpcf",
            "particles/generic/hero_shopping_status.vpcf",
            "particles/generic/powerup_spawner_gained.vpcf",
            "particles/upgrades/bullet_shield_impact_break.vpcf",
        ];
        for path in previously_lingering {
            let Some(_) = archive.system_by_path(path) else {
                continue;
            };
            let id = crate::source2_resource::resource_id(path);
            let mut s = super::sim::ParticleSimWorld::default();
            for step in 0..45 {
                let dt = s.begin_frame(step as f64 / 60.0);
                s.sync_instance(id, id, 0.0, false, true, None, 1.0, &cps, &mut archive, true);
                s.step_all(dt, true);
            }
            for step in 45..135 {
                let dt = s.begin_frame(step as f64 / 60.0);
                s.step_all(dt, true);
            }
            let alive: Vec<_> = s
                .instances
                .get(&id)
                .map(|inst| {
                    inst.subsystems
                        .iter()
                        .filter(|sub| !sub.particles.is_empty())
                        .map(|sub| format!("{} (n={})", sub.def.path, sub.particles.len()))
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                alive.is_empty(),
                "effect {path} still lingered >1.5s after stop: {alive:?}"
            );
        }
    }

    #[test]
    fn spirit_xp_earned_soul_lut_tint_and_overbright_calibration() {
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let soul = archive
            .system_by_path("particles/generic/spirit_xp_earned_soul.vpcf")
            .expect("load spirit_xp_earned_soul");
        let tinted = soul.renderers.iter().any(|r| match r {
            super::archive::RendererDef::Sprites { color_blend, .. } => {
                color_blend.x < 0.5 && color_blend.y > 0.8 && color_blend.z > 0.65
            }
            _ => false,
        });
        assert!(
            tinted,
            "spirit_xp_earned_soul must pick up cyan tint from SPRITECARD_TEXTURE_1D_COLOR_LOOKUP"
        );

        let dark_trail = archive
            .system_by_path("particles/generic/spirit_orb_ambient_trail_dark.vpcf")
            .expect("load spirit_orb_ambient_trail_dark");
        for r in &dark_trail.renderers {
            if let super::archive::RendererDef::Ropes { color_blend, .. } = r {
                // spirit_orb_ambient_trail_dark has m_vecColorScale=[173,255,47] plus a grayscale
                // 1D LUT ([255]->[0]); verify the grayscale LUT does not darken/override color_blend.
                assert!(
                    (color_blend.y - 1.0).abs() < 1e-3 && color_blend.x > 0.6,
                    "grayscale 1D LUT must not darken color_blend, got {color_blend:?}"
                );
            }
        }

        // Additive overbright calibration stays bounded below white-clipping even at ob=10.0.
        let add_high = super::render::calibrate_overbright(10.0, super::archive::BlendMode::Add);
        assert!(add_high <= 0.95 && add_high >= 0.70, "got {add_high}");
        let alpha_unit =
            super::render::calibrate_overbright(1.0, super::archive::BlendMode::Alpha);
        assert!((alpha_unit - 1.0).abs() < 1e-4, "got {alpha_unit}");
    }

    #[test]
    fn soul_orb_attackable_transition_drives_black_shell_and_pop_flash() {
        // 1. Verify state curve: dark & compact before attackable_time, pop overshoot at transition, settled after.
        let (z_pre, s_pre, tint_pre) = super::render::soul_orb_attackable_state(10.0, 10.65);
        assert_eq!(z_pre, 0.0);
        assert!(s_pre < 0.9);
        assert!(tint_pre[0] < 60 && tint_pre[1] < 60 && tint_pre[2] < 60);

        let (z_pop, s_pop, _) = super::render::soul_orb_attackable_state(10.72, 10.65);
        assert!(z_pop > 0.5 && s_pop > 1.05, "expected pop overshoot, got z={z_pop} s={s_pop}");

        let (z_post, s_post, tint_post) = super::render::soul_orb_attackable_state(11.0, 10.65);
        assert_eq!(z_post, 1.0);
        assert!((s_post - 1.0).abs() < 1e-4);
        assert_eq!(tint_post, [255, 255, 255]);

        // 2. Verify spirit_orb_ambient*.vpcf reacts to CP1.z = 0 (solid black shell, flash off) -> 1 (shell dissolves to 0.6, flash on).
        let Some(mut archive) = VpkParticleArchive::open_default() else {
            return;
        };
        let rid = crate::source2_resource::resource_id("particles/generic/spirit_orb_ambient.vpcf");
        let mut sim = super::sim::ParticleSimWorld::default();
        for step in 0..10 {
            let now = 10.0 + step as f32 / 60.0;
            let (cp1_z, pop, tint) = super::render::soul_orb_attackable_state(now, 10.65);
            let cps = [
                ControlPointSample {
                    binding_current: true,
                    index: 0,
                    position: [0.0, 0.0, 100.0],
                    orientation: [0.0, 0.0, 0.0, 1.0],
                },
                ControlPointSample {
                    binding_current: true,
                    index: 1,
                    position: [1.35, 1.2, cp1_z],
                    orientation: [0.0, 0.0, 0.0, 1.0],
                },
            ];
            let dt = sim.begin_frame(f64::from(now));
            sim.sync_instance(1, rid, 0.0, false, true, Some(tint), pop, &cps, &mut archive, true);
            sim.step_all(dt, true);
        }
        let inst = sim.instances.get(&1).expect("orb instance");
        let model_sub = inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("ambient_model"))
            .expect("ambient_model");
        assert!(
            model_sub.particles[0].get_scalar(26) <= 1e-4,
            "invulnerable orb must have $ALPHATEST field 26 == 0.0 (solid black shell)"
        );
        let flash_sub = inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("ambient_flash"))
            .expect("ambient_flash");
        assert!(
            flash_sub.particles.iter().all(|p| p.alpha <= 1e-4),
            "invulnerable orb must keep pop flash hidden before m_flAttackableTime"
        );

        // Advance past m_flAttackableTime (10.65s -> 10.85s)
        for step in 10..55 {
            let now = 10.0 + step as f32 / 60.0;
            let (cp1_z, pop, tint) = super::render::soul_orb_attackable_state(now, 10.65);
            let cps = [
                ControlPointSample {
                    binding_current: true,
                    index: 0,
                    position: [0.0, 0.0, 100.0],
                    orientation: [0.0, 0.0, 0.0, 1.0],
                },
                ControlPointSample {
                    binding_current: true,
                    index: 1,
                    position: [1.35, 1.2, cp1_z],
                    orientation: [0.0, 0.0, 0.0, 1.0],
                },
            ];
            let dt = sim.begin_frame(f64::from(now));
            sim.sync_instance(1, rid, 0.0, false, true, Some(tint), pop, &cps, &mut archive, true);
            sim.step_all(dt, true);
        }
        let inst = sim.instances.get(&1).expect("orb instance after attackable");
        let model_sub = inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("ambient_model"))
            .expect("ambient_model");
        assert!(
            (model_sub.particles[0].get_scalar(26) - 0.6).abs() < 0.02,
            "attackable orb must dissolve black shell to $ALPHATEST ~0.60"
        );
        let flash_sub = inst
            .subsystems
            .iter()
            .find(|s| s.def.path.contains("ambient_flash"))
            .expect("ambient_flash");
        assert!(
            flash_sub.particles.iter().any(|p| p.alpha > 0.5),
            "attackable orb must pop flash ON after m_flAttackableTime"
        );

        // 3. Verify broadcast.bin replicates real m_timeLaunch / m_flAttackableTime / m_flEndAttackableTime.
        let recording =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if recording.is_file() {
            let frames = crate::ingest::replay_frames(&recording).expect("parse broadcast.bin");
            let mut timed_orbs = 0usize;
            for f in &frames {
                for p in &f.pickups {
                    if let crate::match_state::pickups::PickupVisualKind::SoulOrb {
                        launch_time,
                        attackable_time,
                        end_attackable_time,
                        ..
                    } = p.kind
                        && launch_time > 0.0
                        && attackable_time > launch_time
                        && end_attackable_time > attackable_time
                    {
                        timed_orbs += 1;
                    }
                }
            }
            assert!(
                timed_orbs > 0,
                "expected CItemXP pickups in broadcast.bin with real m_timeLaunch < m_flAttackableTime < m_flEndAttackableTime"
            );
        }
    }
}
