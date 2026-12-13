//! Main-world ECS state after deferred spawns, before per-camera extraction.
use super::*;
use crate::perf::{PerformanceSettings, TileCadence};

fn mesh_bounds(mesh: &Mesh, kinds: &mut [bool; 2]) -> Aabb {
    assert!(mesh.indices().is_some_and(|i| i.len() >= 6));
    let (
        Some(VertexAttributeValues::Float32x3(positions)),
        Some(VertexAttributeValues::Float32x4(tangents)),
        Some(VertexAttributeValues::Float32x4(colors)),
    ) = (
        mesh.attribute(Mesh::ATTRIBUTE_POSITION),
        mesh.attribute(Mesh::ATTRIBUTE_TANGENT),
        mesh.attribute(Mesh::ATTRIBUTE_COLOR),
    )
    else {
        panic!("missing particle vertex data");
    };
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = -min;
    for ((&pos, &[kind, w, h, _]), color) in positions.iter().zip(tangents).zip(colors) {
        if w > 0. && color[3] > 0. {
            kinds[(kind == 2.) as usize] = true;
        }
        let radius = Vec3::splat(w.max(h).max(0.05));
        min = min.min(Vec3::from(pos) - radius);
        max = max.max(Vec3::from(pos) + radius);
    }
    Aabb::from_min_max(min, max)
}

#[test]
fn first_sprite_and_ribbon_batches_in_grid_and_focus() {
    if crate::vpk::pak01_path().is_none() {
        eprintln!("skipping particle batches: need Deadlock VPKs");
        return;
    }

    for focus in [false, true] {
        let mode = if focus { "Focus" } else { "Grid Low" };
        let mut director = Director::new(default(), vec![], None);
        director.focus = focus;
        let orb = WorldPickup {
            entity_index: 7,
            serial: 1,
            team: 2,
            kind: PickupVisualKind::SoulOrb {
                radius_scale: 1.,
                launch_time: 0.,
                attackable_time: 0.,
                end_attackable_time: 0.,
                launch_num: 1,
            },
            position: [1200., 1600., 400.],
            rotation: [0.; 3],
            scale: 1.,
            vacuum: None,
        };
        let mut app = App::new();
        app.insert_resource(director)
            .insert_resource(PerformanceSettings::new(Some(60), TileCadence::Low))
            .init_resource::<NativeParticleEngine>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<S2ParticleMaterial>>()
            .add_systems(Update, update_native_particles);

        let mut query = app
            .world_mut()
            .query_filtered::<(Entity, &Visibility, &Aabb, &Mesh3d), With<NativeParticleBatch>>();
        let mut first = HashSet::new();
        // One rebuild with the orb, immediate removal, then reuse the same cells.
        for (tick, active) in [(8, true), (16, false), (24, true)] {
            {
                let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                timeline.clock = tick as f64;
                timeline.pickups = active.then_some(orb).into_iter().collect();
            }
            app.update();

            let meshes = app.world().resource::<Assets<Mesh>>();
            let mut populated = HashSet::new();
            let mut visible = HashSet::new();
            let mut kinds = [false; 2];
            for (entity, vis, aabb, handle) in query.iter(app.world()) {
                let mesh = meshes.get(&handle.0).unwrap();
                if !active || mesh.count_vertices() == 0 {
                    assert_eq!(*vis, Visibility::Hidden, "{mode} t{tick}: empty batch");
                    continue;
                }
                populated.insert(entity);
                let expected = mesh_bounds(mesh, &mut kinds);
                if *vis == Visibility::Visible {
                    visible.insert(entity);
                    assert_eq!(aabb.center, expected.center, "{mode} t{tick}: center");
                    assert_eq!(
                        aabb.half_extents, expected.half_extents,
                        "{mode} t{tick}: extent"
                    );
                }
            }
            if active {
                assert_eq!(kinds, [true, true], "{mode} t{tick}: sprite and ribbon");
                assert_eq!(visible, populated, "{mode} t{tick}: nonempty batches");
                if tick == 8 {
                    first = visible;
                } else {
                    assert_eq!(first, visible, "{mode}: revived cells");
                }
            }
        }
    }
}
