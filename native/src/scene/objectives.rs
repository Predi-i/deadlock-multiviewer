use super::{
    TeamGlow,
    grid_objectives::{
        BAKED_FRAMES, BakedGridModel, BakedUnitPart, BreakableChunks, bake_gltf,
    },
};
use crate::{
    TICKS_PER_SECOND,
    animation::SOURCE_INCHES_PER_METER,
    director::Director,
    grid_material::{GridActorMaterial, GridUnitMaterial},
    match_state::{Objective, ObjectiveKind},
    source2_resource::resource_id,
    spatial::{SCALE, world},
};
use bevy::{
    animation::{
        AnimationClip, AnimationPlayer,
        graph::{AnimationGraphHandle, AnimationNodeIndex},
        transition::AnimationTransitions,
    },
    camera::visibility::VisibilityRange,
    gltf::{Gltf, GltfMesh, GltfNode},
    mesh::skinning::SkinnedMeshInverseBindposes,
    prelude::*,
    render::storage::ShaderStorageBuffer,
    scene::{SceneInstance, SceneSpawner},
};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Component)]
pub(crate) struct ObjectiveMarker;

#[derive(Component)]
pub(crate) struct WorldModel;

#[derive(Default)]
struct Visual {
    marker: Option<Entity>,
    model: Option<Entity>,
    model_id: Option<u64>,
    focus_mode: bool,
    player: Option<Entity>,
    playing: Option<AnimationNodeIndex>,
    baked_frame: Option<usize>,
    baked_parts: Vec<Entity>,
}

struct RigidModel {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    local: Transform,
}

fn rigid_model(
    gltf: &Gltf,
    nodes: &Assets<GltfNode>,
    meshes: &Assets<GltfMesh>,
    materials: &Assets<StandardMaterial>,
) -> Option<RigidModel> {
    // Keep scene spawning for animated, skinned, composite and transparent assets.
    let [node] = gltf.nodes.as_slice() else {
        return None;
    };
    if !gltf.animations.is_empty() || gltf.scenes.len() != 1 {
        return None;
    }
    let node = nodes.get(node)?;
    if node.skin.is_some() || !node.children.is_empty() {
        return None;
    }
    let [primitive] = meshes.get(node.mesh.as_ref()?)?.primitives.as_slice() else {
        return None;
    };
    let material = primitive.material.as_ref()?;
    if !matches!(
        materials.get(material)?.alpha_mode,
        AlphaMode::Opaque | AlphaMode::Mask(_)
    ) {
        return None;
    }
    Some(RigidModel {
        mesh: primitive.mesh.clone(),
        material: material.clone(),
        local: node.transform,
    })
}

#[derive(Resource)]
pub(crate) struct ObjectiveArt {
    pillar: Handle<Mesh>,
    spark_sphere: Handle<Mesh>,
    obj_boss: Handle<StandardMaterial>,
    obj_urn: Handle<StandardMaterial>,
    model_paths: HashMap<u64, String>,
}

const MID_BOSS: &str = "models/npc/midboss/midboss.vmdl";

pub(super) fn spawn(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    director: &Director,
) {
    let source: Vec<&str> = serde_json::from_str(include_str!("../../../tools/world-models.json"))
        .expect("checked-in world model list");
    let mut model_paths = HashMap::new();
    for path in source {
        let name = path.rsplit('/').next().unwrap().trim_end_matches(".vmdl");
        let full = format!("combat/world-models/{name}/{name}.glb");
        let grid = format!("combat/world-models/{name}/{name}-grid.glb");
        let asset = if !director.focus && director.assets.join(&grid).is_file() {
            grid
        } else {
            full
        };
        if director.assets.join(&asset).is_file() {
            model_paths.insert(resource_id(path), asset);
        }
    }
    let old_midboss = "combat/midboss/midboss.glb";
    if director.assets.join(old_midboss).is_file() {
        model_paths
            .entry(resource_id(MID_BOSS))
            .or_insert_with(|| old_midboss.to_owned());
    }
    commands.insert_resource(ObjectiveArt {
        pillar: meshes.add(Cylinder::new(0.30, 3.6)),
        spark_sphere: meshes.add(Sphere::new(0.24)),
        obj_boss: materials.add(StandardMaterial {
            base_color: Color::srgb(0.85, 0.45, 1.0),
            emissive: LinearRgba::new(2.2, 0.6, 3.2, 1.),
            unlit: true,
            ..default()
        }),
        obj_urn: materials.add(StandardMaterial {
            base_color: Color::srgb(0.35, 0.9, 0.65),
            emissive: LinearRgba::new(0.4, 2.8, 1.2, 1.),
            unlit: true,
            ..default()
        }),
        model_paths,
    });
}

fn marker_art<'a>(
    obj: &Objective,
    art: &'a ObjectiveArt,
    glow: &'a TeamGlow,
) -> Option<(&'a Handle<Mesh>, &'a Handle<StandardMaterial>, Transform)> {
    let (mesh, material, scale) = match obj.kind {
        ObjectiveKind::Guardian => (
            &art.pillar,
            if obj.team == 2 {
                &glow.amber
            } else {
                &glow.blue
            },
            Vec3::new(0.85, 0.55, 0.85),
        ),
        ObjectiveKind::Walker => (
            &art.pillar,
            if obj.team == 2 {
                &glow.amber
            } else {
                &glow.blue
            },
            Vec3::new(1.35, 0.85, 1.35),
        ),
        ObjectiveKind::Patron => (
            &art.pillar,
            if obj.team == 2 {
                &glow.amber
            } else {
                &glow.blue
            },
            Vec3::new(1.8, 1.15, 1.8),
        ),
        ObjectiveKind::MidBoss => (&art.pillar, &art.obj_boss, Vec3::new(1.5, 1.1, 1.5)),
        ObjectiveKind::LaneTrooper | ObjectiveKind::Neutral | ObjectiveKind::Breakable => {
            return None;
        }
        ObjectiveKind::Urn => (&art.spark_sphere, &art.obj_urn, Vec3::splat(1.3)),
    };
    let hp_scale = if obj.kind == ObjectiveKind::Urn {
        1.0
    } else {
        (obj.hp as f32 / obj.max_hp.max(1) as f32).clamp(0.15, 1.0)
    };
    let transform =
        Transform::from_translation(world(obj.position) + Vec3::Y * (1.2 * scale.y * hp_scale))
            .with_scale(Vec3::new(scale.x, scale.y * hp_scale, scale.z));
    Some((mesh, material, transform))
}

fn model_pose(obj: &Objective, next: Option<&Objective>, blend: f32) -> Transform {
    let position = world(obj.position);
    let next_pos = next.map_or(position, |next| world(next.position));
    let rotation = |angles: [f32; 3]| {
        let [pitch, yaw, roll] = angles.map(f32::to_radians);
        Quat::from_euler(
            EulerRot::YXZ,
            yaw - std::f32::consts::FRAC_PI_2,
            pitch,
            roll,
        )
    };
    let angle = rotation(obj.rotation.unwrap_or_default());
    let next_angle = next
        .and_then(|sample| sample.rotation)
        .map_or(angle, rotation);
    Transform::from_translation(position.lerp(next_pos, blend))
        .with_rotation(angle.slerp(next_angle, blend))
        .with_scale(Vec3::splat(
            SCALE * SOURCE_INCHES_PER_METER * obj.scale.unwrap_or(1.),
        ))
}

struct ModelAnimation {
    graph: Handle<AnimationGraph>,
    idle: AnimationNodeIndex,
    walk: AnimationNodeIndex,
}

fn animation_for(model: &Gltf, graphs: &mut Assets<AnimationGraph>) -> Option<ModelAnimation> {
    let clip = |names: &[&str]| {
        names.iter().find_map(|&candidate| {
            model.named_animations.get(candidate).or_else(|| {
                model
                    .named_animations
                    .iter()
                    .filter(|(name, _)| name.rsplit('/').next() == Some(candidate))
                    .min_by(|(a, _), (b, _)| a.cmp(b))
                    .map(|(_, clip)| clip)
            })
        })
    };
    let idle = clip(&[
        "primary_idle_no_target",
        "idle_no_target",
        "primary_idle",
        "boss_tier1_stand_idle",
        "unshielded_idle",
        "patron_sapphire_phase1_idle",
        "turret_idle",
        "idle",
        "idle_01",
        "stand_idle",
        "bookmoth_idle",
        "underhand_hover_idle",
        "chinatown_bell_tower_sign_02_idle",
    ])?;
    let walk = clip(&[
        "no_target_run_n",
        "run_n",
        "has_target_run_n",
        "primary_run_n",
        "walk_n",
    ])
    .unwrap_or(idle);
    let (graph, nodes) = AnimationGraph::from_clips([idle.clone(), walk.clone()]);
    Some(ModelAnimation {
        graph: graphs.add(graph),
        idle: nodes[0],
        walk: nodes[1],
    })
}

#[derive(Default)]
pub(crate) struct WorldVisuals {
    tick: Option<i32>,
    entities: HashMap<(i32, u32), Visual>,
    seen: HashSet<(i32, u32)>,
    models: HashMap<u64, Handle<Gltf>>,
    rigid_models: HashMap<AssetId<Gltf>, Option<RigidModel>>,
    animations: HashMap<AssetId<Gltf>, Option<ModelAnimation>>,
    baked_models: HashMap<(AssetId<Gltf>, bool), Option<BakedGridModel>>,
    breakable_chunks: BreakableChunks,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct ObjectiveAssets<'w> {
    nodes: Res<'w, Assets<GltfNode>>,
    gltf_meshes: Res<'w, Assets<GltfMesh>>,
    materials: Res<'w, Assets<StandardMaterial>>,
    scenes: Res<'w, Assets<Scene>>,
    clips: Res<'w, Assets<AnimationClip>>,
    inv_bindposes: Res<'w, Assets<SkinnedMeshInverseBindposes>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    actor_materials: ResMut<'w, Assets<GridActorMaterial>>,
    unit_materials: ResMut<'w, Assets<GridUnitMaterial>>,
    buffers: ResMut<'w, Assets<ShaderStorageBuffer>>,
}

pub(crate) fn update_objectives(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    spawner: Res<SceneSpawner>,
    art: Res<ObjectiveArt>,
    glow: Res<TeamGlow>,
    mut visual_state: Local<WorldVisuals>,
    mut markers: Query<
        (
            &mut Mesh3d,
            &mut MeshMaterial3d<StandardMaterial>,
            &mut Transform,
        ),
        (With<ObjectiveMarker>, Without<WorldModel>),
    >,
    mut models: Query<(&mut Transform, Option<&SceneInstance>), With<WorldModel>>,
    mut unit_mats: Query<&mut MeshMaterial3d<GridUnitMaterial>>,
    children: Query<&Children>,
    mut players: Query<(&mut AnimationPlayer, Option<&mut AnimationTransitions>)>,
    experiment: Res<crate::cameras::GridExperiment>,
    obj_assets: ObjectiveAssets,
) {
    let ObjectiveAssets {
        nodes,
        gltf_meshes: meshes,
        materials,
        scenes,
        clips,
        inv_bindposes,
        meshes: mut mesh_assets,
        mut actor_materials,
        mut unit_materials,
        mut buffers,
    } = obj_assets;
    let state = &mut *visual_state;
    let timeline = &director.timeline;
    if timeline.last_tick < state.tick {
        for (_, visual) in state.entities.drain() {
            commands.queue(move |world: &mut World| {
                for entity in [visual.marker, visual.model].into_iter().flatten() {
                    let _ = world.despawn(entity);
                }
            });
        }
        state.breakable_chunks.clear(&mut commands);
    }
    state.tick = timeline.last_tick;
    state.seen.clear();
    if director.focus {
        state.breakable_chunks.clear(&mut commands);
    } else {
        state.breakable_chunks.begin_frame();
    }
    let next = timeline
        .next_frame()
        .filter(|frame| Some(frame.tick) > timeline.last_tick);
    let blend = timeline.blend();
    let sim_time = (timeline.last_tick.unwrap_or(0) as f32 + blend) / TICKS_PER_SECOND as f32;
    for obj in &timeline.objectives {
        let key = (obj.entity_index, obj.serial);
        if !state.seen.insert(key) {
            continue;
        }
        let visual = state.entities.entry(key).or_default();
        let model_id = obj
            .model
            .or_else(|| (obj.kind == ObjectiveKind::MidBoss).then(|| resource_id(MID_BOSS)));
        if visual.model_id != model_id || visual.focus_mode != director.focus {
            if let Some(model) = visual.model.take() {
                commands.entity(model).despawn();
            }
            visual.player = None;
            visual.playing = None;
            visual.baked_frame = None;
            visual.baked_parts.clear();
            visual.model_id = model_id;
            visual.focus_mode = director.focus;
        }

        let mut model_ready = false;
        if let Some(id) = model_id
            && let Some(path) = art.model_paths.get(&id)
        {
            let model_asset = state
                .models
                .entry(id)
                .or_insert_with(|| assets.load(path.clone()));
            if let Some(gltf) = gltfs.get(model_asset.id())
                && let Some(scene) = gltf.scenes.first()
                && assets.is_loaded_with_dependencies(model_asset.id())
            {
                let next_obj = next.and_then(|frame| {
                    let index = frame
                        .objectives
                        .binary_search_by_key(&obj.entity_index, |sample| sample.entity_index)
                        .ok()?;
                    let sample = &frame.objectives[index];
                    (sample.serial == obj.serial && sample.model == obj.model).then_some(sample)
                });
                let mut pose = model_pose(obj, next_obj, blend);
                if !director.focus {
                    let is_breakable = obj.kind == ObjectiveKind::Breakable;
                    let baked = state
                        .baked_models
                        .entry((model_asset.id(), is_breakable))
                        .or_insert_with(|| {
                            bake_gltf(
                                gltf,
                                is_breakable,
                                &scenes,
                                &clips,
                                &inv_bindposes,
                                &mesh_assets,
                                &materials,
                                &mut actor_materials,
                                &mut unit_materials,
                                &mut buffers,
                                director.preview_distance,
                            )
                        });
                    match baked {
                        Some(BakedGridModel::Breakable(_)) => {
                            if let Some(old) = visual.model.take() {
                                commands.entity(old).despawn();
                            }
                            state.breakable_chunks.upsert(
                                key,
                                id,
                                model_asset.id(),
                                pose,
                            );
                            model_ready = true;
                        }
                        Some(BakedGridModel::Unit(unit)) if !unit.parts.is_empty() => {
                            let mut range =
                                VisibilityRange::abrupt(0.0, director.preview_distance + 4.0);
                            range.use_aabb = true;
                            if visual.model.is_none() {
                                if let [
                                    BakedUnitPart::Skinned {
                                        mesh, idle_frames, ..
                                    },
                                ] = unit.parts.as_slice()
                                {
                                    let entity = commands
                                        .spawn((
                                            WorldModel,
                                            Mesh3d(mesh.clone()),
                                            MeshMaterial3d(idle_frames[0].clone()),
                                            pose,
                                            range,
                                        ))
                                        .id();
                                    visual.model = Some(entity);
                                    visual.baked_parts = vec![entity];
                                } else {
                                    let root = commands
                                        .spawn((WorldModel, pose, Visibility::Inherited))
                                        .id();
                                    let mut skinned_entities = Vec::new();
                                    commands.entity(root).with_children(|parent| {
                                        for part in &unit.parts {
                                            match part {
                                                BakedUnitPart::Skinned {
                                                    mesh, idle_frames, ..
                                                } => {
                                                    let child = parent
                                                        .spawn((
                                                            Mesh3d(mesh.clone()),
                                                            MeshMaterial3d(idle_frames[0].clone()),
                                                            range.clone(),
                                                        ))
                                                        .id();
                                                    skinned_entities.push(child);
                                                }
                                                BakedUnitPart::Static {
                                                    mesh,
                                                    material,
                                                    local,
                                                } => {
                                                    parent.spawn((
                                                        Mesh3d(mesh.clone()),
                                                        MeshMaterial3d(material.clone()),
                                                        *local,
                                                        range.clone(),
                                                    ));
                                                }
                                            }
                                        }
                                    });
                                    visual.model = Some(root);
                                    visual.baked_parts = skinned_entities;
                                }
                            } else if let Some(model) = visual.model
                                && let Ok((mut transform, _)) = models.get_mut(model)
                            {
                                transform.set_if_neq(pose);
                            }

                            let moving = next.zip(next_obj).is_some_and(|(frame, sample)| {
                                let dt = (frame.tick - timeline.last_tick.unwrap_or(frame.tick))
                                    as f32
                                    / TICKS_PER_SECOND as f32;
                                world(obj.position).distance_squared(world(sample.position))
                                    > (0.25 * dt).powi(2)
                            });
                            let has_walk = unit.parts.iter().any(|p| match p {
                                BakedUnitPart::Skinned { walk_frames, .. } => {
                                    !walk_frames.is_empty()
                                }
                                BakedUnitPart::Static { .. } => false,
                            });
                            let use_walk = moving && has_walk;
                            let dur = if use_walk {
                                unit.walk_duration
                            } else {
                                unit.idle_duration
                            };
                            let frame_in_clip = if dur > 0.01 {
                                let stagger = (obj.entity_index as f32 * 0.137).fract();
                                let phase = ((sim_time / dur) + stagger).rem_euclid(1.0);
                                ((phase * BAKED_FRAMES as f32) as usize).min(BAKED_FRAMES - 1)
                            } else {
                                0
                            };
                            let key_frame = if use_walk {
                                BAKED_FRAMES + frame_in_clip
                            } else {
                                frame_in_clip
                            };
                            if visual.baked_frame != Some(key_frame) {
                                let mut part_idx = 0;
                                for part in &unit.parts {
                                    let BakedUnitPart::Skinned {
                                        idle_frames,
                                        walk_frames,
                                        ..
                                    } = part
                                    else {
                                        continue;
                                    };
                                    if let Some(&child) = visual.baked_parts.get(part_idx)
                                        && let Ok(mut mat) = unit_mats.get_mut(child)
                                    {
                                        let target = if use_walk && !walk_frames.is_empty() {
                                            walk_frames[frame_in_clip.min(walk_frames.len() - 1)]
                                                .clone()
                                        } else {
                                            idle_frames[frame_in_clip.min(idle_frames.len() - 1)]
                                                .clone()
                                        };
                                        mat.set_if_neq(MeshMaterial3d(target));
                                    }
                                    part_idx += 1;
                                }
                                visual.baked_frame = Some(key_frame);
                            }
                            model_ready = true;
                        }
                        _ => {}
                    }
                }

                if !model_ready {
                let rigid = if experiment.rigid_props
                    && path.ends_with("-grid.glb")
                    && obj.kind == ObjectiveKind::Breakable
                {
                    state
                        .rigid_models
                        .entry(model_asset.id())
                        .or_insert_with(|| rigid_model(gltf, &nodes, &meshes, &materials))
                        .as_ref()
                } else {
                    None
                };
                if let Some(rigid) = rigid {
                    pose = pose.mul_transform(rigid.local);
                }
                let model = *visual.model.get_or_insert_with(|| {
                    if let Some(rigid) = rigid {
                        commands
                            .spawn((
                                WorldModel,
                                Mesh3d(rigid.mesh.clone()),
                                MeshMaterial3d(rigid.material.clone()),
                                pose,
                            ))
                            .id()
                    } else {
                        commands
                            .spawn((WorldModel, SceneRoot(scene.clone()), pose))
                            .id()
                    }
                });
                if let Ok((mut current_pose, instance)) = models.get_mut(model) {
                    current_pose.set_if_neq(pose);
                    model_ready = rigid.is_some()
                        || instance.is_some_and(|instance| spawner.instance_is_ready(**instance));
                }
                if model_ready
                    && rigid.is_none()
                    && let Some(animation) = state
                        .animations
                        .entry(model_asset.id())
                        .or_insert_with(|| animation_for(gltf, &mut graphs))
                {
                    if visual.player.is_none() {
                        visual.player = children
                            .iter_descendants(model)
                            .find(|&child| players.contains(child));
                    }
                    if let Some(player) = visual.player
                        && let Ok((mut playback, transitions)) = players.get_mut(player)
                    {
                        let moving = next.zip(next_obj).is_some_and(|(frame, sample)| {
                            let dt = (frame.tick - timeline.last_tick.unwrap_or(frame.tick)) as f32
                                / TICKS_PER_SECOND as f32;
                            world(obj.position).distance_squared(world(sample.position))
                                > (0.25 * dt).powi(2)
                        });
                        let node = if moving {
                            animation.walk
                        } else {
                            animation.idle
                        };
                        if visual.playing != Some(node) {
                            if let Some(mut transitions) = transitions {
                                transitions
                                    .play(&mut playback, node, Duration::from_millis(125))
                                    .repeat();
                            } else {
                                let mut transitions = AnimationTransitions::new();
                                transitions
                                    .play(&mut playback, node, Duration::ZERO)
                                    .repeat();
                                commands.entity(player).insert((
                                    AnimationGraphHandle(animation.graph.clone()),
                                    transitions,
                                ));
                            }
                            visual.playing = Some(node);
                        }
                    }
                }
                }
            }
        }

        if model_ready {
            if let Some(marker) = visual.marker.take() {
                commands.entity(marker).despawn();
            }
        } else if let Some((mesh, material, pose)) = marker_art(obj, &art, &glow) {
            if let Some(marker) = visual.marker
                && let Ok((mut current_mesh, mut current_material, mut current_pose)) =
                    markers.get_mut(marker)
            {
                if current_mesh.0 != *mesh {
                    current_mesh.0 = mesh.clone();
                }
                if current_material.0 != *material {
                    current_material.0 = material.clone();
                }
                current_pose.set_if_neq(pose);
            } else {
                visual.marker = Some(
                    commands
                        .spawn((
                            ObjectiveMarker,
                            Mesh3d(mesh.clone()),
                            MeshMaterial3d(material.clone()),
                            pose,
                        ))
                        .id(),
                );
            }
        }
    }
    if !director.focus {
        state.breakable_chunks.finish_frame(
            &mut commands,
            &state.baked_models,
            &mut mesh_assets,
            director.preview_distance,
        );
    }
    state.entities.retain(|key, visual| {
        if state.seen.contains(key) {
            return true;
        }
        for entity in [visual.marker, visual.model].into_iter().flatten() {
            commands.entity(entity).despawn();
        }
        false
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_pose_faces_source_movement_heading() {
        let trooper = Objective {
            entity_index: 3035,
            serial: 1,
            kind: ObjectiveKind::LaneTrooper,
            team: 2,
            position: [7208.9, -2185.8, 0.0],
            hp: 100,
            max_hp: 100,
            model: None,
            rotation: Some([0.0, 280.86, 0.0]),
            scale: Some(1.0),
        };
        let tf = model_pose(&trooper, None, 0.0);
        let forward = tf.rotation * Vec3::Z;
        // Recorded broadcast.bin tick 112150->112155 delta for idx 3035 is Source (-13.2, +69.8) -> Bevy (-13.2, 0, -69.8).
        let expected = Vec3::new(-13.2, 0.0, -69.8).normalize();
        assert!(
            forward.dot(expected) > 0.99,
            "forward {forward:?} must align with {expected:?}"
        );
    }
}
