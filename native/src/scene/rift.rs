use super::particle_material::ParticleMaterial;
use super::pickup_visuals::{
    OverrideSceneMaterial, PickupCommonArt, PickupVisual, linear_emissive, make_card_material,
    make_glow_model_material, srgb_color,
};
use crate::{
    content::pickups::{MODEL_UNIT_SCALE, PickupCatalog},
    director::Director,
    match_state::rift::RiftPhase,
    spatial::{SCALE, world},
};
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use std::{collections::HashMap, f32::consts::TAU};

const CYLINDER_MODEL_RADIUS_M: f32 = 0.254;
const PROGRESS_SEGMENTS: usize = 48;

#[derive(Resource)]
struct RiftArt {
    timer_portal: Handle<StandardMaterial>,
    timer_zone: Handle<ParticleMaterial>,
    timer_ring: Handle<ParticleMaterial>,
    timer_beam: Handle<ParticleMaterial>,
    active_portal: Handle<StandardMaterial>,
    active_ground: Handle<ParticleMaterial>,
    active_pillar: Handle<ParticleMaterial>,
    amber_arc: Handle<StandardMaterial>,
    sapphire_arc: Handle<StandardMaterial>,
    noise_tex: Option<Handle<Image>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RiftVisualPhase {
    Countdown,
    Active,
}

struct SpawnedRift {
    root: Entity,
    serial: u32,
    phase: RiftVisualPhase,
    portal_child: Option<Entity>,
    cylinder_mat: Option<Handle<StandardMaterial>>,
    zone_mat: Option<Handle<ParticleMaterial>>,
    amber_mesh: Option<Handle<Mesh>>,
    sapphire_mesh: Option<Handle<Mesh>>,
    last_zone_rgb: Option<[u8; 3]>,
    last_amber: f32,
    last_sapphire: f32,
    seen: bool,
}

#[derive(Resource, Default)]
struct RiftPool {
    items: HashMap<i32, SpawnedRift>,
}

pub(super) fn register(app: &mut App) {
    app.init_resource::<RiftPool>()
        .add_systems(Update, update_rifts.after(crate::director::read_feed));
}

pub(super) fn spawn(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    std_mats: &mut Assets<StandardMaterial>,
    card_mats: &mut Assets<ParticleMaterial>,
) {
    let beam = catalog.texture("beam_generic_2.png");
    let ring = catalog.texture("particle_ring_wave.png");
    let zone = catalog.texture("generic_rangefinder.png");
    let ground_rift = catalog.texture("koth_ground_rift.png");
    let noise = catalog.texture("koth_cylinder_noise.png");

    commands.insert_resource(RiftArt {
        timer_portal: make_glow_model_material(std_mats, None, [30, 255, 236], 0.55, 2.4, true),
        timer_zone: make_card_material(card_mats, zone, [30, 255, 236], 0.55, 1.6, 3.0, true),
        timer_ring: make_card_material(card_mats, ring, [30, 255, 236], 0.8, 2.0, 3.0, true),
        timer_beam: make_card_material(
            card_mats,
            beam.clone(),
            [29, 255, 213],
            0.75,
            2.5,
            2.0,
            true,
        ),
        active_portal: make_glow_model_material(std_mats, None, [29, 255, 213], 0.72, 2.6, true),
        active_ground: make_card_material(
            card_mats,
            ground_rift,
            [20, 240, 215],
            0.82,
            2.0,
            3.0,
            true,
        ),
        active_pillar: make_card_material(card_mats, beam, [29, 255, 213], 0.70, 2.6, 2.0, true),
        amber_arc: make_glow_model_material(std_mats, None, [245, 175, 58], 0.90, 2.6, true),
        sapphire_arc: make_glow_model_material(std_mats, None, [68, 160, 255], 0.90, 2.6, true),
        noise_tex: noise,
    });
}

fn update_rifts(
    mut commands: Commands,
    time: Res<Time>,
    director: Res<Director>,
    catalog: Option<Res<PickupCatalog>>,
    common: Option<Res<PickupCommonArt>>,
    art: Option<Res<RiftArt>>,
    mut pool: ResMut<RiftPool>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut card_mats: ResMut<Assets<ParticleMaterial>>,
    mut transforms: Query<&mut Transform>,
) {
    let (Some(catalog), Some(common), Some(art)) = (catalog, common, art) else {
        return;
    };
    let elapsed = time.elapsed_secs();

    for entry in pool.items.values_mut() {
        entry.seen = false;
    }

    for rift in &director.timeline.rifts {
        let phase_tag = match rift.phase {
            RiftPhase::Countdown { .. } => RiftVisualPhase::Countdown,
            RiftPhase::Active { .. } => RiftVisualPhase::Active,
        };
        let needs_spawn = pool
            .items
            .get(&rift.entity_index)
            .is_none_or(|e| e.serial != rift.serial || e.phase != phase_tag);
        if needs_spawn {
            if let Some(old) = pool.items.remove(&rift.entity_index) {
                commands.entity(old.root).despawn();
            }
            let spawned = spawn_rift(
                &mut commands,
                &catalog,
                &common,
                &art,
                &mut meshes,
                &mut std_mats,
                &mut card_mats,
                rift,
                phase_tag,
            );
            pool.items.insert(rift.entity_index, spawned);
        }

        let Some(entry) = pool.items.get_mut(&rift.entity_index) else {
            continue;
        };
        entry.seen = true;

        if let Ok(mut tf) = transforms.get_mut(entry.root) {
            let mut next_tf = *tf;
            next_tf.translation = world(rift.position);
            tf.set_if_neq(next_tf);
        }
        if let Some(portal) = entry.portal_child
            && let Ok(mut tf) = transforms.get_mut(portal)
        {
            tf.rotation = Quat::from_rotation_y(elapsed * 0.75);
        }

        if let RiftPhase::Active {
            scoring_team,
            teams,
            ..
        } = rift.phase
        {
            let zone_rgb = resolve_zone_color(scoring_team, &teams, elapsed);
            if entry.last_zone_rgb != Some(zone_rgb) {
                entry.last_zone_rgb = Some(zone_rgb);
                if let Some(handle) = &entry.cylinder_mat
                    && let Some(mat) = std_mats.get_mut(handle)
                {
                    mat.base_color = srgb_color(zone_rgb, 0.34);
                    mat.emissive = linear_emissive(zone_rgb, 1.5);
                }
                if let Some(handle) = &entry.zone_mat
                    && let Some(mat) = card_mats.get_mut(handle)
                {
                    mat.base.base_color = srgb_color(zone_rgb, 0.72);
                    mat.base.emissive = linear_emissive(zone_rgb, 1.9);
                }
            }

            let radius_world = rift.radius * SCALE;
            let amber_frac = teams[0].progress;
            if let Some(handle) = &entry.amber_mesh
                && (amber_frac - entry.last_amber).abs() > 0.004
                && let Some(mesh) = meshes.get_mut(handle)
            {
                *mesh = build_arc_mesh(radius_world * 0.88, radius_world * 0.94, amber_frac);
                entry.last_amber = amber_frac;
            }
            let sapphire_frac = teams[1].progress;
            if let Some(handle) = &entry.sapphire_mesh
                && (sapphire_frac - entry.last_sapphire).abs() > 0.004
                && let Some(mesh) = meshes.get_mut(handle)
            {
                *mesh = build_arc_mesh(radius_world * 0.80, radius_world * 0.86, sapphire_frac);
                entry.last_sapphire = sapphire_frac;
            }
        }
    }

    pool.items.retain(|_, entry| {
        if entry.seen {
            true
        } else {
            commands.entity(entry.root).despawn();
            false
        }
    });
}

fn resolve_zone_color(
    scoring_team: i8,
    teams: &[crate::match_state::rift::RiftTeamState; 2],
    elapsed: f32,
) -> [u8; 3] {
    if teams[0].blocked || teams[1].blocked {
        let pulse = 0.5 + 0.5 * (elapsed * 7.0).sin();
        return if pulse > 0.5 {
            [245, 78, 56]
        } else {
            [255, 165, 65]
        };
    }
    if scoring_team == 2 {
        return [245, 175, 58];
    }
    if scoring_team == 3 {
        return [68, 160, 255];
    }
    match (teams[0].capturers > 0, teams[1].capturers > 0) {
        (true, false) => [245, 175, 58],
        (false, true) => [68, 160, 255],
        (true, true) => [245, 95, 65],
        _ => [18, 222, 198],
    }
}

fn spawn_rift(
    commands: &mut Commands,
    catalog: &PickupCatalog,
    common: &PickupCommonArt,
    art: &RiftArt,
    meshes: &mut Assets<Mesh>,
    std_mats: &mut Assets<StandardMaterial>,
    card_mats: &mut Assets<ParticleMaterial>,
    rift: &crate::match_state::rift::RiftState,
    phase_tag: RiftVisualPhase,
) -> SpawnedRift {
    let radius_world = rift.radius * SCALE;
    let diameter = radius_world * 2.0;
    let mut portal_child = None;
    let mut cylinder_mat = None;
    let mut zone_mat = None;
    let mut amber_mesh = None;
    let mut sapphire_mesh = None;

    let root = commands
        .spawn((
            PickupVisual,
            Visibility::Visible,
            Transform::from_translation(world(rift.position)),
        ))
        .with_children(|parent| match phase_tag {
            RiftVisualPhase::Countdown => {
                if let Some(scene) = catalog.scene("koth_rift_model_fx") {
                    portal_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                OverrideSceneMaterial(art.timer_portal.clone()),
                                Transform::from_xyz(0.0, 1.8, 0.0).with_scale(
                                    Vec3::new(0.5, 0.85, 0.5) * (MODEL_UNIT_SCALE * 2.0),
                                ),
                            ))
                            .id(),
                    );
                }
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(art.timer_zone.clone()),
                    Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(diameter)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(art.timer_ring.clone()),
                    Transform::from_xyz(0.0, 0.06, 0.0).with_scale(Vec3::splat(4.5)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(art.timer_beam.clone()),
                    Transform::from_xyz(0.0, 6.0, 0.0).with_scale(Vec3::new(1.1, 12.0, 1.0)),
                ));
            }
            RiftVisualPhase::Active => {
                let cyl_mat = make_glow_model_material(
                    std_mats,
                    art.noise_tex.clone(),
                    [18, 222, 198],
                    0.34,
                    1.5,
                    true,
                );
                let xz_scale = radius_world / CYLINDER_MODEL_RADIUS_M;
                if let Some(scene) = catalog.scene("generic_cylinder_fx_model") {
                    parent.spawn((
                        SceneRoot(scene),
                        OverrideSceneMaterial(cyl_mat.clone()),
                        Transform::from_xyz(0.0, 2.2, 0.0).with_scale(Vec3::new(
                            xz_scale,
                            18.0,
                            xz_scale,
                        )),
                    ));
                }
                cylinder_mat = Some(cyl_mat);

                if let Some(scene) = catalog.scene("koth_rift_model_fx") {
                    portal_child = Some(
                        parent
                            .spawn((
                                SceneRoot(scene),
                                OverrideSceneMaterial(art.active_portal.clone()),
                                Transform::from_xyz(0.0, 1.9, 0.0)
                                    .with_scale(Vec3::splat(MODEL_UNIT_SCALE * 2.2)),
                            ))
                            .id(),
                    );
                }

                let z_mat = make_card_material(
                    card_mats,
                    catalog.texture("generic_rangefinder.png"),
                    [30, 255, 236],
                    0.72,
                    1.9,
                    3.0,
                    true,
                );
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(z_mat.clone()),
                    Transform::from_xyz(0.0, 0.05, 0.0).with_scale(Vec3::splat(diameter)),
                ));
                zone_mat = Some(z_mat);

                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(art.active_ground.clone()),
                    Transform::from_xyz(0.0, 0.06, 0.0).with_scale(Vec3::splat(6.5)),
                ));
                parent.spawn((
                    Mesh3d(common.unit_quad.clone()),
                    MeshMaterial3d(art.active_pillar.clone()),
                    Transform::from_xyz(0.0, 6.0, 0.0).with_scale(Vec3::new(1.4, 12.0, 1.0)),
                ));

                let a_mesh = meshes.add(build_arc_mesh(radius_world * 0.88, radius_world * 0.94, 0.0));
                let s_mesh = meshes.add(build_arc_mesh(radius_world * 0.80, radius_world * 0.86, 0.0));
                parent.spawn((
                    Mesh3d(a_mesh.clone()),
                    MeshMaterial3d(art.amber_arc.clone()),
                    Transform::from_xyz(0.0, 0.08, 0.0),
                ));
                parent.spawn((
                    Mesh3d(s_mesh.clone()),
                    MeshMaterial3d(art.sapphire_arc.clone()),
                    Transform::from_xyz(0.0, 0.09, 0.0),
                ));
                amber_mesh = Some(a_mesh);
                sapphire_mesh = Some(s_mesh);
            }
        })
        .id();

    SpawnedRift {
        root,
        serial: rift.serial,
        phase: phase_tag,
        portal_child,
        cylinder_mat,
        zone_mat,
        amber_mesh,
        sapphire_mesh,
        last_zone_rgb: None,
        last_amber: 0.0,
        last_sapphire: 0.0,
        seen: true,
    }
}

fn build_arc_mesh(inner_r: f32, outer_r: f32, fraction: f32) -> Mesh {
    let frac = fraction.clamp(0.0, 1.0);
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    let steps = ((PROGRESS_SEGMENTS as f32) * frac).ceil() as usize;
    if steps == 0 {
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, Vec::<[f32; 2]>::new());
        mesh.insert_indices(Indices::U32(Vec::new()));
        return mesh;
    }

    let total_angle = TAU * frac;
    let mut positions = Vec::with_capacity((steps + 1) * 2);
    let mut normals = Vec::with_capacity((steps + 1) * 2);
    let mut uvs = Vec::with_capacity((steps + 1) * 2);
    let mut indices = Vec::with_capacity(steps * 6);

    for i in 0..=steps {
        let t = (i as f32 / steps as f32).min(1.0);
        let angle = t * total_angle - std::f32::consts::FRAC_PI_2;
        let (s, c) = angle.sin_cos();
        positions.push([c * inner_r, 0.0, s * inner_r]);
        positions.push([c * outer_r, 0.0, s * outer_r]);
        normals.push([0.0, 1.0, 0.0]);
        normals.push([0.0, 1.0, 0.0]);
        uvs.push([t, 0.0]);
        uvs.push([t, 1.0]);
    }
    for i in 0..steps as u32 {
        let b = i * 2;
        indices.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
    }

    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}
