use super::*;
use source2_model::vtex::SpriteSheetFrame;

#[test]
fn secondary_sheet_corners_follow_sequence_and_time_not_primary_sheet() {
    let frame = |u| SpriteSheetFrame {
        display_time: 1.,
        cropped_min: [u, 0.],
        cropped_max: [u + 0.25, 1.],
        uncropped_min: [u, 0.],
        uncropped_max: [u + 0.25, 1.],
    };
    let sheets = [
        SpriteSheetSequence {
            frames_per_second: 2.,
            frames: vec![frame(0.), frame(0.25)],
        },
        SpriteSheetSequence {
            frames_per_second: 2.,
            frames: vec![frame(0.5), frame(0.75)],
        },
    ];
    let sample = |seq, age| {
        sample_sheet_uv(
            &sheets,
            seq,
            age,
            0.,
            2.,
            AnimationType::FixedRate,
            true,
            0.,
        )
    };
    assert_eq!(sample(0, 0.), ([0., 0.], [0.25, 1.]));
    assert_eq!(sample(1, 0.), ([0.5, 0.], [0.75, 1.]));
    assert_eq!(sample(1, 0.5), ([0.75, 0.], [1., 1.]));
    assert_eq!(sample(1, 1.), sample(1, 0.));
    assert_eq!(
        sample_sheet_uv(&[], 3, 1., 0., 2., AnimationType::FixedRate, true, 0.),
        ([0.; 2], [1.; 2])
    );
}

#[test]
#[ignore = "requires installed VPKs"]
fn mounted_sequences_and_partial_texture_weights_follow_graph_data() {
    let mut archive = VpkParticleArchive::open_default().unwrap();
    let smoke = archive
        .system_by_path("particles/abilities/lash/final_strike_impact_land_smoke.vpcf")
        .unwrap();
    assert!(has_second_sequence(&smoke));
    let mut renamed = (*smoke).clone();
    renamed.path = "particles/renamed.vpcf".to_string();
    assert!(has_second_sequence(&renamed));
    renamed.initializers.clear();
    renamed.operators.clear();
    renamed.constant_second_sequence = 0;
    assert!(!has_second_sequence(&renamed));

    for (path, expected) in [
        ("particles/abilities/melee/melee_parry_symbol.vpcf", 0.7),
        ("particles/abilities/lash/lash_pull_tgt_glow.vpcf", 0.2),
    ] {
        let graph = archive.system_by_path(path).unwrap();
        let texture = graph
            .renderers
            .iter()
            .find_map(|r| match r {
                RendererDef::Sprites { textures, .. } => select_active_textures(textures).1,
                _ => None,
            })
            .expect("active secondary layer");
        assert!((layer_weight(Some(texture)) - expected).abs() < 1e-5);
        let mut changed = texture.clone();
        changed.path = "different.vtex".to_string();
        assert_eq!(layer_weight(Some(texture)), layer_weight(Some(&changed)));
        changed.blend = 0.;
        assert_eq!(layer_weight(Some(&changed)), 0.);
        changed.blend = f32::NAN;
        assert_eq!(layer_weight(Some(&changed)), 1.);
    }
    assert_eq!(layer_weight(None), 1.);
}


#[test]
#[ignore = "requires installed VPKs for the exact compiled source recipe"]
fn mounted_d05_secondary_sequence_reaches_numeric_mesh_in_grid_and_focus() {
    use crate::{match_state::particles::NativeParticleInstance, perf::{PerformanceSettings, TileCadence}};
    use crate::particles::archive::{EmitterDef, EmitterEntry, EndCapState, InitDef};

    const SOURCE: &str = "particles/abilities/lash/final_strike_impact_land_smoke.vpcf";
    const PRIMARY: &str = "d05-test-primary.vtex";
    const SECONDARY: &str = "d05-test-secondary.vtex";
    const RESOURCE: u64 = resource_id(SOURCE);
    const ID: u64 = 74;
    const START: i32 = 1024;
    const COUNT: usize = 8;
    const WEIGHT: f32 = 0.375;
    let frame = |u, v| SpriteSheetFrame {
        display_time: 1.,
        cropped_min: [u, v],
        cropped_max: [u + 1. / 32., v + 1. / 8.],
        uncropped_min: [0., 0.],
        uncropped_max: [1., 1.],
    };
    let sheet = |frames| SpriteSheetSequence { frames_per_second: 8., frames };
    let corners = |u, v| [[u, v + 1. / 8.], [u + 1. / 32., v + 1. / 8.],
                         [u + 1. / 32., v], [u, v]];
    let mut cross_mode = None;
    for focus in [false, true] {
        let mut engine = NativeParticleEngine::default();
        engine.batch_audit = Some(Box::default());
        let archive = engine.archive.as_mut().expect("mounted VPCF");
        let mut def = (*archive.system_by_id(RESOURCE).expect("exact authored smoke")).clone();
        let [RendererDef::Sprites {
            textures, animation_rate, animation_type, animate_in_fps, alpha_scale,
            alpha2_field, radius_scale, ..
        }] = def.renderers.as_mut_slice() else { panic!("expected one authored Sprites renderer") };
        let (Some(t0), Some(t1)) = select_active_textures(textures) else {
            panic!("expected two authored smoke slots")
        };
        assert_eq!(t0.path, "materials/particle/smoke1/smoke1.vtex");
        assert_eq!(t0.path, t1.path);
        assert!(def.initializers.iter().any(|op| matches!(op,
            InitDef::RandomSequence { min: 0, max: 1, second: false })));
        assert!(def.initializers.iter().any(|op| matches!(op,
            InitDef::RandomSequence { min: 7, max: 13, second: true })));
        def.initializers.retain(|op| matches!(op, InitDef::RandomSequence { .. }));

        // Keep the real renderer kind and both authored sequence initializers.
        // Control unrelated simulation/texture inputs so the mesh has a literal oracle.
        *textures = [(PRIMARY, ChannelMix::Alpha, 1.), (SECONDARY, ChannelMix::Rgb, WEIGHT)]
            .map(|(path, channels, blend)| TextureInput {
                path: path.into(), channels, blend, gradient_stops: None,
                blend_mode: TextureBlendMode::Multiply, uv_rotation_deg: 0.,
                uv_scale: [1.; 2], uv_offset: [FloatExpr::literal(0.), FloatExpr::literal(0.)],
                is_uv_distortion: false,
            }).into();
        *animation_rate = 8.;
        *animation_type = AnimationType::FixedRate;
        *animate_in_fps = true;
        *alpha2_field = 16;
        *alpha_scale = FloatExpr::literal(1.);
        *radius_scale = FloatExpr::literal(1.);
        def.operators.clear();
        def.pre_emission.clear();
        def.forces.clear();
        def.distances.clear();
        def.max_particles = COUNT;
        def.constant_lifespan = 2.;
        def.constant_radius = 4.;
        def.constant_alpha = 1.;
        def.emitters = vec![EmitterEntry {
            emitter: EmitterDef::Instantaneous {
                count: FloatExpr::literal(COUNT as f32), start_time: FloatExpr::literal(0.),
            },
            endcap: EndCapState::Always, strength: None,
        }];
        archive.insert_compiled_system(RESOURCE, Some(std::sync::Arc::new(def)));

        let mut images = Assets::<Image>::default();
        let h0 = images.add(Image::default());
        let h1 = images.add(Image::default());
        let to_cache = |handle, sequences| Some(CachedTexture {
            handle, sequences, opaque_alpha: false, hard_u_edges: false,
        });
        let primary = engine.insert_tex_slot(PRIMARY.into(), false, to_cache(h0.clone(),
            (0..2).map(|i| sheet(vec![frame(i as f32 / 16., 0.)])).collect())) as usize;
        let secondary = engine.insert_tex_slot(SECONDARY.into(), false, to_cache(h1.clone(),
            (0..14).map(|i| sheet(vec![frame(i as f32 / 16., 0.25), frame(i as f32 / 16., 0.625)]))
                .collect())) as usize;

        let mut director = Director::new(default(), vec![], None);
        director.focus = focus;
        director.timeline.native_particles.push(NativeParticleInstance {
            id: ID, resource: RESOURCE, start_tick: START, stop_tick: None,
            points: vec![ControlPointSample {
                index: 0, binding_current: true, position: [10., 20., 30.],
                orientation: [0., 0., 0., 1.],
            }],
            visible: true, released: false, tint: None,
        });
        let mut app = App::new();
        app.insert_resource(director)
            .insert_resource(PerformanceSettings::new(None, TileCadence::Low))
            .insert_resource(engine)
            .insert_resource(images)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<S2ParticleMaterial>>()
            .add_systems(Update, update_native_particles);

        let step = |app: &mut App, elapsed| {
            app.world_mut().resource_mut::<Director>().timeline.clock = f64::from(START + elapsed);
            app.update();
        };
        let retain_slot = |app: &mut App, slot: usize| {
            app.world_mut().resource_mut::<NativeParticleEngine>().tex_slots[slot].take()
        };
        let restore_slot = |app: &mut App, slot: usize, texture| {
            app.world_mut().resource_mut::<NativeParticleEngine>().tex_slots[slot] = texture;
        };
        let check = |app: &App, elapsed, second_frame, has_layer| {
            let world = app.world();
            let engine = world.resource::<NativeParticleEngine>();
            let mut draws = engine.batch_draws();
            let (id, spans) = draws.next().expect("submitted CPU mesh");
            let [span] = spans else { panic!("one Sprite batch provenance") };
            assert!(draws.next().is_none());
            assert_eq!((span.instance, span.resource, span.renderer, span.pose_tick),
                       (ID, RESOURCE, 0, START + elapsed));
            assert_eq!(span.index_count as usize, COUNT * 6);
            let slot = engine.batches.values().find(|b| b.mesh.id() == id).unwrap();
            assert!(slot.was_visible);
            let draw = world.get::<MeshMaterial3d<S2ParticleMaterial>>(slot.entity).unwrap();
            let mat = world.resource::<Assets<S2ParticleMaterial>>().get(&draw.0).unwrap();
            assert_eq!(mat.tex0.id(), h0.id());
            assert_eq!(mat.tex1.id(), if has_layer {
                h1.id()
            } else {
                engine.white_tex.as_ref().unwrap().id()
            });
            assert_eq!(mat.uniforms.params.y, if has_layer { 1. } else { 0. });
            assert_eq!(mat.uniforms.size_params.w, WEIGHT);

            let mesh = world.resource::<Assets<Mesh>>().get(id).unwrap();
            let Some(VertexAttributeValues::Float32x2(uv0)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0)
                else { panic!("UV0 not present in Mesh") };
            let Some(VertexAttributeValues::Float32x2(uv1)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1)
                else { panic!("UV1 not present in Mesh") };
            let particles = &engine.sim.instances[&ID].subsystems[0].particles;
            assert_eq!((particles.len(), uv0.len(), uv1.len()), (COUNT, COUNT * 4, COUNT * 4));
            particles.iter().zip(uv0.chunks_exact(4).zip(uv1.chunks_exact(4)))
                .map(|(p, (a, b))| {
                    let primary = corners(p.sequence as f32 / 16., 0.);
                    let secondary = if has_layer {
                        corners(p.second_sequence as f32 / 16., if second_frame { 0.625 } else { 0.25 })
                    } else { [[0., 1.], [1., 1.], [1., 0.], [0., 0.]] };
                    assert_eq!(a, primary.as_slice());
                    assert_eq!(b, secondary.as_slice());
                    (p.sequence, p.second_sequence, primary, secondary)
                }).collect::<Vec<_>>()
        };

        step(&mut app, 0);
        let start = check(&app, 0, false, true);
        assert!(start.iter().any(|(a, b, _, _)| *a == 0 && *b == 13));
        assert!(start.iter().all(|(a, b, _, _)| (0..=1).contains(a) && (7..=13).contains(b)));
        step(&mut app, 8);
        assert_ne!(check(&app, 8, true, true), start);
        step(&mut app, 16);
        assert_eq!(check(&app, 16, false, true), start);

        // A legitimate sequence zero must not be reinterpreted as "no secondary".
        app.world_mut().resource_mut::<NativeParticleEngine>()
            .sim.instances.get_mut(&ID).unwrap().subsystems[0].particles[5].second_sequence = 0;
        step(&mut app, 24);
        let zero = check(&app, 24, true, true);
        assert_eq!((zero[5].0, zero[5].1), (1, 0));
        let cached_layer = retain_slot(&mut app, secondary);
        step(&mut app, 32);
        check(&app, 32, false, false); // failed secondary decode receipt: primary survives
        restore_slot(&mut app, secondary, cached_layer);
        step(&mut app, 40);
        check(&app, 40, true, true);
        let cached_base = retain_slot(&mut app, primary);
        step(&mut app, 48);
        assert!(app.world().resource::<NativeParticleEngine>().batch_draws().next().is_none());
        restore_slot(&mut app, primary, cached_base);

        step(&mut app, 0);
        assert_eq!(check(&app, 0, false, true), start, "rewind reproduced seed and UVs");
        if let Some(other) = &cross_mode {
            assert_eq!(other, &start, "Grid and Focus CPU submissions differ");
        } else {
            cross_mode = Some(start);
        }
    }
}
