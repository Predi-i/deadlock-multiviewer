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
            binding_current: true,
            index: 0,
            position: [0.0, 0.0, 32.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
            index: 1,
            position: [140.0, 140.0, 140.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
            index: 2,
            position: [200.0, 0.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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
            binding_current: true,
            index: 0,
            position: [100.0, 200.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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
            binding_current: true,
            index: 0,
            position: [400.0, 300.0, 120.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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
            binding_current: true,
            index: 0,
            position: [0.0, 0.0, 50.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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
            binding_current: true,
            index: 0,
            position: [250.0, 400.0, 64.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
            index: 1,
            position: [216.5, 216.5, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
            index: 2,
            position: [216.5, 0.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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
            binding_current: true,
            index: 0,
            position: [100.0, 100.0, 80.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
        },
        ControlPointSample {
            binding_current: true,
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

/// Reuse the bundled replay parser run. Check actual renderer inputs, not merely
/// the presence of a rope operator or of the (non-rendering) link diagnostic.
pub(super) fn check_broadcast_moving_path(
    frames: &[crate::match_state::Frame],
    archive: &mut VpkParticleArchive,
) {
    use super::expr::Rng;
    use bevy::math::Vec3;
    let cast = frames.iter().position(|f| f.tick == 114037).expect("cast tick");
    let link = frames[cast].links.iter().find(|l| l.index == 84005).expect("recorded binding");
    assert_eq!(link.resource, resource_id("particles/abilities/ghost/ghost_life_drain.vpcf"));
    let recorded = frames[cast].native_particles.iter().find(|p| p.id == link.id).unwrap();
    for index in [0, 1] {
        assert!(recorded.points.iter().any(|cp| cp.index == index && cp.binding_current));
    }
    let run = |archive: &mut VpkParticleArchive, focus: bool| {
        let mut sim = ParticleSimWorld::default();
        let mut states = Vec::new();
        for f in &frames[cast..cast + 16] {
            let sample = f.native_particles.iter().find(|s| s.id == link.id).expect("native owner");
            assert!(sample.visible && sample.stop_tick.is_none());
            let age = f64::from(f.tick - link.start_tick) / 64.;
            let dt = 1. / 64.;
            sim.begin_frame(age);
            sim.sync_instance(sample.id, sample.resource, age as f32, false, true,
                sample.tint, 1., &sample.points, archive, focus);
            sim.step_all(dt, focus);
            let inst = &sim.instances[&sample.id];
            let sub = inst.subsystems.iter().find(|s| {
                s.def.path == "particles/abilities/ghost/ghost_life_drain_beam.vpcf"
            }).expect("compiled beam");
            let cp = &inst.cp_positions;
            assert_eq!(cp[4].x, 1.0);
            let points = &sub.particles;
            assert_eq!(points.len(), 10);
            assert!(points[0].pos.distance(cp[1]) < 0.001);
            assert!(points[9].pos.distance(cp[0]) < 0.001);
            let length = points.windows(2).map(|p| p[0].pos.distance(p[1].pos)).sum::<f32>();
            assert!(length > 1.0 && (length - cp[0].distance(cp[1])).abs() < 0.01);
            let mut dim = *cp;
            dim[4] = Vec3::ZERO;
            let brightness = |positions: &[Vec3; 64]| {
                let ctx = points[4].eval_ctx(sub.age, positions, &inst.cp_speeds);
                sub.def.renderers.iter().filter_map(|r| match r {
                    RendererDef::Ropes { overbright, .. } => Some(overbright.eval(&ctx, &mut Rng::new(1))),
                    _ => None,
                }).fold(0.0f32, f32::max)
            };
            assert_eq!((brightness(cp), brightness(&dim)), (6.0, 1.0));
            states.push((cp[0], cp[1], length.to_bits(), points[4].radius.to_bits()));
        }
        assert!(states.windows(2).any(|s| s[0].0 != s[1].0 || s[0].1 != s[1].1));
        states
    };
    let grid = run(archive, false);
    assert_eq!(grid, run(archive, false), "repeat");
    assert_eq!(grid, run(archive, true), "Focus");
}

#[test]
fn authored_direction_and_parry_distance_reach_live_particles() {
    use bevy::math::Vec3;
    let Some(mut archive) = VpkParticleArchive::open_default() else { return };
    let cp = |index, position| ControlPointSample {
        binding_current: true,
        index, position, orientation: [0., 0., 0., 1.],
    };
    let mut anchors = [cp(0, [40., 10., 50.]), cp(1, [40., 50., 50.])];
    for path in ["particles/generic/headshot_flash.vpcf", "particles/dev/bullet_debug_muzzle_flash_side.vpcf"] {
        let world = simulate_system(&mut archive, path, &anchors, 1, 1./64.);
        let effect = &world.instances[&1];
        assert!(effect.cp_forwards[0].distance(Vec3::Y) < 1e-5);
        assert!(effect.subsystems.iter().any(|s| !s.particles.is_empty()), "{path}");
    }
    anchors[1].position = [0.75, 0., 0.];
    let world = simulate_system(&mut archive, "particles/abilities/melee/melee_parry_symbol.vpcf",
        &anchors, 4, 1./64.);
    let symbol = &world.instances[&1].subsystems[0];
    assert_eq!(symbol.def.distances.len(), 1);
    assert!(!symbol.particles.is_empty());
    let center = Vec3::from_array(anchors[0].position) + Vec3::Z * 40.;
    assert!(symbol.particles.iter().all(|p| p.pos.distance(center) <= 100.001));
}

#[test]
fn mounted_remap_initial_direction_moves_normals_of_different_renderers() {
    use bevy::math::Vec3;
    let Some(mut archive) = VpkParticleArchive::open_default() else { return };
    let cp = |index, position| ControlPointSample {
        binding_current: true,
        index, position, orientation: [0., 0., 0., 1.],
    };
    let try_normals = |archive: &mut VpkParticleArchive, path, other: Vec3| {
        let world = simulate_system(archive, path, &[cp(0, [0.; 3]), cp(1, other.to_array())],
            2, 1./64.);
        let sub = &world.instances[&1].subsystems[0];
        assert!(!sub.particles.is_empty(), "{path}");
        sub.particles.iter().map(|p| p.normal).collect::<Vec<_>>()
    };
    let bits = "particles/npc/neutral_trooper_death_bits.vpcf";
    for side in [-1., 1.] {
        let normals = try_normals(&mut archive, bits, side * Vec3::X * 400.);
        assert!(normals.iter().all(|n| n.x * side < -0.9 && n.is_normalized()));
    }
    let tube = "particles/abilities/melee/melee_heavy_activate_charge_tube.vpcf";
    let normals = try_normals(&mut archive, tube, Vec3::new(30., 99., 10.));
    assert!(normals.iter().all(|n| n.is_normalized() && n.z.abs() < 0.01));
    assert!(normals.windows(2).any(|p| p[0].distance(p[1]) > 0.1));
}

#[test]
fn mounted_calculate_vector_updates_radial_normals_and_angular_spread() {
    use bevy::math::Vec3;
    let Some(mut archive) = VpkParticleArchive::open_default() else { return };
    for (path, start) in [
        ("particles/npc/npc_melee_swing_blur.vpcf", Vec3::ZERO),
        ("particles/upgrades/spirit_melee_t3_proc_ring.vpcf", Vec3::NEG_Z * 40.),
    ] {
        let origin = Vec3::new(0., 0., 250.);
        let cp = |index, position: Vec3| ControlPointSample {
            binding_current: true,
            index, position: position.to_array(), orientation: [0., 0., 0., 1.],
        };
        let world = simulate_system(&mut archive, path, &[cp(0, origin), cp(1, origin)], 2, 1./64.);
        let effect = &world.instances[&1];
        let sub = &effect.subsystems[0];
        assert!(!sub.particles.is_empty(), "{path}");
        assert!(sub.particles.iter().all(|p| {
            let expected = (p.pos - effect.cp_positions[0] + start).normalize_or_zero();
            expected.is_finite() && p.normal.distance(expected) < 0.01
        }), "{path} must apply an authored vector to live particles");
        assert!(sub.particles.windows(2).any(|p| p[0].normal.distance(p[1].normal) > 0.05));
    }
}
