use super::{
    archive::{OrientationType, RendererDef, VpkParticleArchive},
    sim::ParticleSimWorld,
};
use crate::{match_state::particles::ControlPointSample, source2_resource::resource_id};

fn simulate_system(
    archive: &mut VpkParticleArchive,
    path: &str,
    cps: &[ControlPointSample],
    steps: usize,
    dt: f32,
) -> ParticleSimWorld {
    let mut sim = ParticleSimWorld::default();
    let id = resource_id(path);
    let sys = archive
        .system_by_id(id)
        .unwrap_or_else(|| panic!("expected {path} in Deadlock pak01_dir.vpk"));
    assert!(sys.has_visuals(), "{path} should compile with visuals");
    for s in 0..steps {
        let t = s as f64 * f64::from(dt);
        let step_dt = sim.begin_frame(t);
        sim.sync_instance(1, id, t as f32, false, true, None, 1.0, cps, archive, true);
        sim.step_all(if s == 0 { dt } else { step_dt }, true);
    }
    sim
}

#[test]
fn render_projected_decals_compile_with_vmat_textures_and_simulate_live_particles() {
    let Some(mut archive) = VpkParticleArchive::open_default() else {
        return;
    };
    let cps = [
        ControlPointSample {
            index: 0,
            position: [0.0, 0.0, 32.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [140.0, 140.0, 140.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 2,
            position: [200.0, 0.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 3,
            position: [200.0, 200.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    let projected = [
        "particles/abilities/inferno/inferno_incendiary_debug_proj.vpcf",
        "particles/abilities/dynamo/dynamo_gravity_wave_proj_ground_dark.vpcf",
        "particles/abilities/dynamo/dynamo_heal_buff_proj_ground.vpcf",
        "particles/abilities/pocket/pocket_affliction_aoe_ground_proj_detail.vpcf",
        "particles/abilities/pocket/pocket_barrage_explosion_proj.vpcf",
    ];
    for path in projected {
        let id = resource_id(path);
        let sys = archive
            .system_by_id(id)
            .unwrap_or_else(|| panic!("missing {path}"));
        let sprite_rend = sys.renderers.iter().find_map(|r| match r {
            RendererDef::Sprites {
                textures,
                orientation,
                ..
            } => Some((textures, *orientation)),
            _ => None,
        });
        let (textures, orientation) =
            sprite_rend.unwrap_or_else(|| panic!("{path} must compile C_OP_RenderProjected"));
        assert_eq!(
            orientation,
            OrientationType::WorldZAligned,
            "{path} projected decal must be world-Z aligned"
        );
        assert!(!textures.is_empty(), "{path} must resolve a .vmat texture");
        let decoded = archive
            .decode_texture(&textures[0].path)
            .unwrap_or_else(|e| panic!("{path} texture {} failed to decode: {e:#}", textures[0].path));
        assert!(decoded.width > 0 && decoded.height > 0);

        let sim = simulate_system(&mut archive, path, &cps, 8, 1.0 / 30.0);
        let inst = sim.instances.get(&1).expect("instance must remain active");
        let total_live: usize = inst.subsystems.iter().map(|s| s.particles.len()).sum();
        assert!(total_live > 0, "{path} must simulate live decal particles");
        for sub in &inst.subsystems {
            for p in &sub.particles {
                assert!(p.radius.is_finite() && p.radius > 0.0, "{path} invalid radius");
                assert!(p.alpha.is_finite(), "{path} invalid alpha");
            }
        }
    }
}

#[test]
fn pocket_all_four_abilities_compile_and_simulate_expected_models_and_vfx() {
    let Some(mut archive) = VpkParticleArchive::open_default() else {
        return;
    };

    // 1st: Barrage channel + explosion (with projected decal) + tracer
    let cp_basic = [
        ControlPointSample {
            index: 0,
            position: [100.0, 200.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [500.0, 200.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    for path in [
        "particles/abilities/pocket/pocket_barrage_channel_cast.vpcf",
        "particles/abilities/pocket/pocket_barrage_explosion.vpcf",
        "particles/abilities/pocket/pocket_barrage_tracer.vpcf",
    ] {
        let sim = simulate_system(&mut archive, path, &cp_basic, 6, 1.0 / 30.0);
        let live: usize = sim
            .instances
            .get(&1)
            .map(|i| i.subsystems.iter().map(|s| s.particles.len()).sum())
            .unwrap_or(0);
        assert!(live > 0, "{path} must emit live particles");
    }

    // 2nd: Flying Cloak projectile (parent C_OP_SetControlPointsToParticle drives CP3 + cloak model)
    let cp_cloak = [
        ControlPointSample {
            index: 0,
            position: [400.0, 300.0, 120.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [177.0, 177.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    let cloak_sim = simulate_system(
        &mut archive,
        "particles/abilities/pocket/pocket_flying_cloak_projectile.vpcf",
        &cp_cloak,
        10,
        1.0 / 30.0,
    );
    let cloak_inst = cloak_sim.instances.get(&1).expect("cloak active");
    assert!(
        (cloak_inst.cp_positions[3] - bevy::math::Vec3::new(400.0, 300.0, 120.0)).length() < 50.0,
        "Flying Cloak parent C_OP_SetControlPointsToParticle must drive CP3 near CP0, got {:?}",
        cloak_inst.cp_positions[3]
    );
    let cloak_model_live: usize = cloak_inst
        .subsystems
        .iter()
        .filter(|s| {
            s.def.renderers.iter().any(|r| match r {
                RendererDef::Models { models, .. } => {
                    models.iter().any(|m| m.contains("pocket.vmdl"))
                }
                _ => false,
            })
        })
        .map(|s| s.particles.len())
        .sum();
    assert!(
        cloak_model_live > 0,
        "Flying Cloak must emit live pocket cloak model particle"
    );

    // 3rd: Enchanter's Satchel suitcase model
    let satchel_sim = simulate_system(
        &mut archive,
        "particles/abilities/pocket/pocket_satchel.vpcf",
        &cp_basic,
        8,
        1.0 / 30.0,
    );
    let satchel_inst = satchel_sim.instances.get(&1).expect("satchel active");
    let briefcase_particles: Vec<f32> = satchel_inst
        .subsystems
        .iter()
        .filter(|s| {
            s.def.renderers.iter().any(|r| match r {
                RendererDef::Models { models, .. } => {
                    models.iter().any(|m| m.contains("pocket_briefcase_model.vmdl"))
                }
                _ => false,
            })
        })
        .flat_map(|s| s.particles.iter().map(|p| p.radius))
        .collect();
    assert!(
        !briefcase_particles.is_empty(),
        "Pocket Satchel must emit pocket_briefcase_model.vmdl particle"
    );
    assert!(
        briefcase_particles.iter().all(|&r| (0.5..=3.0).contains(&r)),
        "Satchel briefcase radius multiplier should be ~0.75..2.5, got {briefcase_particles:?}"
    );

    // 4th: Affliction AoE frogs (models/abilities/pocket_frog_small.vmdl + Orient2DRelToCP)
    let cp_affliction = [
        ControlPointSample {
            index: 0,
            position: [0.0, 0.0, 50.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [450.0, 450.0, 450.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    let aff_sim = simulate_system(
        &mut archive,
        "particles/abilities/pocket/pocket_affliction_aoe.vpcf",
        &cp_affliction,
        12,
        1.0 / 30.0,
    );
    let aff_inst = aff_sim.instances.get(&1).expect("affliction active");
    let frog_yaws: Vec<f32> = aff_inst
        .subsystems
        .iter()
        .filter(|s| {
            s.def.renderers.iter().any(|r| match r {
                RendererDef::Models { models, .. } => {
                    models.iter().any(|m| m.contains("pocket_frog_small.vmdl"))
                }
                _ => false,
            })
        })
        .flat_map(|s| s.particles.iter().map(|p| p.rotation_3d.y))
        .collect();
    assert!(
        frog_yaws.len() >= 3,
        "Pocket Affliction must spawn multiple frogs, got {}",
        frog_yaws.len()
    );
    let min_yaw = frog_yaws.iter().copied().fold(f32::INFINITY, f32::min);
    let max_yaw = frog_yaws.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (max_yaw - min_yaw) > 10.0,
        "C_INIT_Orient2DRelToCP should orient frogs radially around CP0, got yaws {frog_yaws:?}"
    );
}

#[test]
fn dynamo_all_four_abilities_cheat_death_infernus_and_fan_wind_simulate_live() {
    let Some(mut archive) = VpkParticleArchive::open_default() else {
        return;
    };

    // Dynamo 1st: Kinetic Pulse wave (parent C_OP_SetChildControlPoints -> CP6 + model + projected decal)
    let cp_wave = [
        ControlPointSample {
            index: 0,
            position: [250.0, 400.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [216.5, 216.5, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 2,
            position: [216.5, 0.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 3,
            position: [216.5, 216.5, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    let wave_sim = simulate_system(
        &mut archive,
        "particles/abilities/dynamo/dynamo_gravity_wave.vpcf",
        &cp_wave,
        10,
        1.0 / 30.0,
    );
    let wave_inst = wave_sim.instances.get(&1).expect("dynamo wave active");
    let wave_model_live: usize = wave_inst
        .subsystems
        .iter()
        .filter(|s| {
            s.def.renderers.iter().any(|r| match r {
                RendererDef::Models { models, .. } => models
                    .iter()
                    .any(|m| m.contains("dynamo_gravity_wave_fx_model.vmdl")),
                _ => false,
            })
        })
        .map(|s| s.particles.len())
        .sum();
    assert!(
        wave_model_live > 0,
        "Dynamo Kinetic Pulse must emit live dynamo_gravity_wave_fx_model.vmdl particles"
    );
    let wave_projected_live: usize = wave_inst
        .subsystems
        .iter()
        .filter(|s| s.def.path.contains("proj_ground"))
        .map(|s| s.particles.len())
        .sum();
    assert!(
        wave_projected_live > 0,
        "Dynamo Kinetic Pulse must emit live projected ground decal particles"
    );

    // Dynamo 2nd, 3rd, 4th + Cheat Death + Infernus Flame Dash + Air Vent fan_wind
    let cp_std = [
        ControlPointSample {
            index: 0,
            position: [100.0, 100.0, 80.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            index: 1,
            position: [300.0, 100.0, 80.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
    ];
    for path in [
        "particles/abilities/dynamo/dynamo_void_sphere_cast.vpcf",
        "particles/abilities/dynamo/dynamo_void_sphere_travel.vpcf",
        "particles/abilities/dynamo/dynamo_heal_buff.vpcf",
        "particles/abilities/dynamo/dynamo_singularity.vpcf",
        "particles/upgrades/cheat_death_buff.vpcf",
        "particles/abilities/inferno/inferno_flame_dash.vpcf",
        "particles/abilities/inferno/inferno_incendiary_debug.vpcf",
        "particles/environment/fan_wind.vpcf",
    ] {
        let sim = simulate_system(&mut archive, path, &cp_std, 12, 1.0 / 30.0);
        let live: usize = sim
            .instances
            .get(&1)
            .map(|i| i.subsystems.iter().map(|s| s.particles.len()).sum())
            .unwrap_or(0);
        assert!(live > 0, "{path} must emit live simulated particles");
    }
}
