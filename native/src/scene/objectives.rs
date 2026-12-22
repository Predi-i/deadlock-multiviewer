pub(super) mod clips;

use super::{
    TeamGlow,
    grid_objectives::{
        BAKED_FRAMES, BakedGridModel, BakedUnitPart, BreakableChunks, bake_gltf,
    },
    vpk_model_cache::VpkModelCache,
};
use crate::{
    TICKS_PER_SECOND,
    animation::SOURCE_INCHES_PER_METER,
    director::Director,
    grid_material::{GridActorMaterial, GridUnitMaterial},
    match_state::{Objective, ObjectiveKind, ParticleStamp},
    source2_resource::resource_id,
    spatial::{SCALE, model_rotation, world},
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
    vpk: bool,
    focus_mode: bool,
    player: Option<Entity>,
    playing: Option<AnimationNodeIndex>,
    baked_frame: Option<usize>,
    baked_parts: Vec<Entity>,
    baked_vis_parts: Vec<(Entity, u64)>,
    last_mesh_group_mask: Option<u64>,
}

impl Visual {
    fn select_source(
        &mut self,
        commands: &mut Commands,
        id: Option<u64>,
        focus: bool,
        vpk: bool,
    ) {
        if self.model_id == id && self.focus_mode == focus && self.vpk == vpk {
            return;
        }
        if let Some(model) = self.model.take() {
            commands.entity(model).despawn();
        }
        *self = Self {
            marker: self.marker,
            model_id: id,
            focus_mode: focus,
            vpk,
            ..default()
        };
    }

    fn update_masks(
        &mut self,
        mask: u64,
        vis_q: &mut Query<(Option<&Mesh3d>, &mut Visibility), Without<ObjectiveMarker>>,
    ) {
        if self.last_mesh_group_mask != Some(mask) {
            self.last_mesh_group_mask = Some(mask);
            for &(child, part_mask) in &self.baked_vis_parts {
                if let Ok((_, mut vis)) = vis_q.get_mut(child) {
                    vis.set_if_neq(part_visibility(part_mask, mask));
                }
            }
        }
    }
}

fn part_visibility(group: u64, mask: u64) -> Visibility {
    if group & mask != 0 {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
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
    obj_boss: Handle<StandardMaterial>,
    model_paths: HashMap<u64, String>,
}

impl ObjectiveArt {
    pub(crate) fn model_path(&self, model_id: u64) -> Option<&str> {
        self.model_paths.get(&model_id).map(String::as_str)
    }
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
        // Keep full GLBs for multi-phase boss models (only 2 Patrons on the map) so Phase 2
        // clips and mesh groups remain intact in Grid mode.
        let keep_full = path.contains("patron_");
        let asset = if !director.focus && !keep_full && director.assets.join(&grid).is_file() {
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
        obj_boss: materials.add(StandardMaterial {
            base_color: Color::srgb(0.85, 0.45, 1.0),
            emissive: LinearRgba::new(2.2, 0.6, 3.2, 1.),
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
    };
    let hp_scale = (obj.hp as f32 / obj.max_hp.max(1) as f32).clamp(0.15, 1.0);
    let transform =
        Transform::from_translation(world(obj.position) + Vec3::Y * (1.2 * scale.y * hp_scale))
            .with_scale(Vec3::new(scale.x, scale.y * hp_scale, scale.z));
    Some((mesh, material, transform))
}

fn model_pose(obj: &Objective, next: Option<&Objective>, blend: f32) -> Transform {
    let position = world(obj.position);
    let next_pos = next.map_or(position, |next| world(next.position));
    let angle = model_rotation(obj.rotation.unwrap_or_default());
    let next_angle = next
        .and_then(|sample| sample.rotation)
        .map_or(angle, model_rotation);
    Transform::from_translation(position.lerp(next_pos, blend))
        .with_rotation(angle.slerp(next_angle, blend))
        .with_scale(Vec3::splat(
            SCALE * SOURCE_INCHES_PER_METER * obj.scale.unwrap_or(1.),
        ))
}

struct ModelAnimation {
    graph: Handle<AnimationGraph>,
    idle: AnimationNodeIndex,
    phase2_idle: Option<AnimationNodeIndex>,
    walk: AnimationNodeIndex,
}

fn animation_for(model: &Gltf, graphs: &mut Assets<AnimationGraph>) -> Option<ModelAnimation> {
    let available = clips::Preview::from_gltf(model);
    let idle = available.idle?;
    let phase2 = available.phase2.filter(|h| *h != idle);
    let walk = available.walk.unwrap_or_else(|| idle.clone());
    let mut clip_list = vec![idle, walk];
    let has_phase2 = phase2.is_some();
    if let Some(p2) = phase2 {
        clip_list.push(p2);
    }
    let (graph, nodes) = AnimationGraph::from_clips(clip_list);
    Some(ModelAnimation {
        graph: graphs.add(graph),
        idle: nodes[0],
        walk: nodes[1],
        phase2_idle: has_phase2.then(|| nodes[2]),
    })
}

fn build_gltf_mesh_group_masks(
    gltf: &Gltf,
    gltf_meshes: &Assets<GltfMesh>,
    ref_masks: &[u64],
) -> HashMap<AssetId<Mesh>, u64> {
    let mut map = HashMap::new();
    if ref_masks.is_empty() || gltf.meshes.len() != ref_masks.len() {
        return map;
    }
    for (mesh_handle, &mask) in gltf.meshes.iter().zip(ref_masks) {
        if let Some(gm) = gltf_meshes.get(mesh_handle) {
            for prim in &gm.primitives {
                map.insert(prim.mesh.id(), mask);
            }
        }
    }
    map
}

#[derive(Default)]
pub(crate) struct WorldVisuals {
    tick: Option<i32>,
    observed: Option<(Option<i32>, ParticleStamp, u64)>,
    drawn: Option<ParticleStamp>,
    last_clock: f64,
    last_focus: bool,
    all_ready: bool,
    entities: HashMap<(i32, u32), Visual>,
    seen: HashSet<(i32, u32)>,
    models: HashMap<u64, (AssetId<Gltf>, Option<Handle<Gltf>>)>,
    vpk_materials: HashMap<(u64, usize), Handle<StandardMaterial>>,
    patched_gltfs: HashSet<AssetId<Gltf>>,
    mesh_group_masks: HashMap<AssetId<Gltf>, HashMap<AssetId<Mesh>, u64>>,
    rigid_models: HashMap<AssetId<Gltf>, Option<RigidModel>>,
    animations: HashMap<AssetId<Gltf>, Option<ModelAnimation>>,
    baked_models: HashMap<(AssetId<Gltf>, bool), Option<BakedGridModel>>,
    breakable_chunks: BreakableChunks,
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct ObjectiveAssets<'w> {
    nodes: Res<'w, Assets<GltfNode>>,
    gltf_meshes: Res<'w, Assets<GltfMesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    scenes: Res<'w, Assets<Scene>>,
    clips: Res<'w, Assets<AnimationClip>>,
    inv_bindposes: Res<'w, Assets<SkinnedMeshInverseBindposes>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    actor_materials: ResMut<'w, Assets<GridActorMaterial>>,
    unit_materials: ResMut<'w, Assets<GridUnitMaterial>>,
    buffers: ResMut<'w, Assets<ShaderStorageBuffer>>,
    vpk_cache: ResMut<'w, VpkModelCache>,
    perf: Option<Res<'w, crate::perf::PerformanceSettings>>,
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
    mut vis_q: Query<(Option<&Mesh3d>, &mut Visibility), Without<ObjectiveMarker>>,
    children: Query<&Children>,
    mut players: Query<(&mut AnimationPlayer, Option<&mut AnimationTransitions>)>,
    obj_assets: ObjectiveAssets,
) {
    let _timing_scope = crate::perf::Phase::Objectives.enter();
    // These are subintervals of the existing objectives scope, not extra
    // frame costs. No timers or diagnostic I/O unless DM_PROFILE is set.
    let stamp = || _timing_scope.as_ref().map(|_| std::time::Instant::now());
    let (mut meta_time, mut bake_time, mut chunks_time) =
        (Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let ObjectiveAssets {
        nodes: _,
        gltf_meshes,
        mut materials,
        scenes,
        clips,
        inv_bindposes,
        meshes: mut mesh_assets,
        mut actor_materials,
        mut unit_materials,
        mut buffers,
        mut vpk_cache,
        perf,
    } = obj_assets;
    let state = &mut *visual_state;
    let timeline = &director.timeline;
    let min_ticks = if director.focus {
        0.5
    } else {
        perf.as_ref()
            .map_or(0.5, |p| (p.objectives_min_step() * TICKS_PER_SECOND).max(0.5))
    };
    let same_or_forward_tick = if min_ticks > 0.5 {
        timeline.last_tick >= state.tick
    } else {
        state.tick == timeline.last_tick
    };
    let snapshot = timeline.particle_stamp();
    // Observe revisions even when Grid cadence skips the draw. A correction at
    // the most recently observed tick may precede the next rendered frame.
    let clock_bits = timeline.clock.to_bits();
    let prior = state.observed.replace((timeline.last_tick, snapshot, clock_bits));
    let reset = prior.is_some_and(|(tick, prev, _)| {
        tick > timeline.last_tick || prev.epoch != snapshot.epoch || prev.source != snapshot.source
    });
    let revised_same_tick = prior.is_some_and(|(tick, prev, _)| {
        tick == timeline.last_tick && prev != snapshot
    });
    // A genuinely held clock may never cross the next cadence boundary.
    // Present its last observation once, not every display frame on pause.
    let held_pending = state.drawn != Some(snapshot)
        && prior == Some((timeline.last_tick, snapshot, clock_bits));
    if state.all_ready
        && state.last_focus == director.focus
        && same_or_forward_tick
        && !reset
        && !revised_same_tick
        && !held_pending
        && (timeline.clock - state.last_clock).abs() < min_ticks
    {
        return;
    }
    // Within one offline recording, static breakable geometry was baked once per asset.
    // The usual per-snapshot reconciliation still sees every live object/key/cell.
    let reuse_chunks = same_grid_demo_rewind(prior.map(|(t, p, _)| (t,p)),
        timeline.last_tick, snapshot, state.last_focus, director.focus);
    state.last_clock = timeline.clock;
    state.last_focus = director.focus;
    let mut all_ready = !timeline.objectives.is_empty();
    if reset || timeline.last_tick < state.tick {
        for (_, visual) in state.entities.drain() {
            commands.queue(move |world: &mut World| {
                for entity in [visual.marker, visual.model].into_iter().flatten() {
                    let _ = world.despawn(entity);
                }
            });
        }
        if !reuse_chunks {
            state.breakable_chunks.clear(&mut commands);
        }
    }
    state.tick = timeline.last_tick;
    state.drawn = Some(snapshot);
    state.seen.clear();
    if director.focus {
        state.breakable_chunks.clear(&mut commands);
    } else {
        state.breakable_chunks.begin_frame(reuse_chunks);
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
        let is_breakable = obj.kind == ObjectiveKind::Breakable;
        let prepared = model_id.and_then(|id| {
            let path = art.model_paths.get(&id)?;
            let entry = state.models.entry(id).or_insert_with(|| {
                let h = assets.load(path.clone());
                (h.id(), Some(h))
            });
            let already_baked = !director.focus
                && state.baked_models.get(&(entry.0, is_breakable)).is_some_and(Option::is_some);
            if already_baked {
                return Some((id, entry.0, true, true));
            }
            // Grid may have released the GLB after baking. Reacquire on a mode change.
            if entry.1.is_none() {
                let h = assets.load(path.clone());
                *entry = (h.id(), Some(h));
            }
            let gltf_id = entry.0;
            let ready = assets.is_loaded_with_dependencies(gltf_id);
            // Do not race a live GLB load with a duplicate VPK decode. Missing,
            // failed or scene-less assets are the only reasons to fall back.
            if ready && gltfs.get(gltf_id).is_none_or(|g| g.scenes.is_empty())
                || !ready && assets.get_load_states(gltf_id).is_some_and(|(root, deps, tree)| {
                    root.is_failed() || deps.is_failed() || tree.is_failed()
                })
            {
                return None;
            }
            Some((id, gltf_id, false, ready))
        });
        visual.select_source(&mut commands, model_id, director.focus, prepared.is_none());
        let next_obj = next.and_then(|frame| {
            let index = frame
                .objectives
                .binary_search_by_key(&obj.entity_index, |sample| sample.entity_index)
                .ok()?;
            let sample = &frame.objectives[index];
            (sample.serial == obj.serial && sample.model == obj.model).then_some(sample)
        });
        let mut model_ready = false;
        if let Some((id, gltf_id, already_baked, gltf_ready)) = prepared {
            if gltf_ready {
                if !already_baked
                    && let Some(gltf) = gltfs.get(gltf_id)
                    && state.patched_gltfs.insert(gltf_id)
                {
                    let started = stamp();
                    let meta = vpk_cache.meta(id);
                    if let Some(started) = started {
                        meta_time += started.elapsed();
                    }
                    if !meta.alpha_test_materials.is_empty() {
                        for (mat_name, mat_handle) in &gltf.named_materials {
                            if meta
                                .alpha_test_materials
                                .contains(&mat_name.to_ascii_lowercase())
                                && let Some(mat) = materials.get_mut(mat_handle)
                                && matches!(mat.alpha_mode, AlphaMode::Blend)
                            {
                                mat.alpha_mode = AlphaMode::Mask(0.3);
                            }
                        }
                    }
                    let masks =
                        build_gltf_mesh_group_masks(gltf, &gltf_meshes, &meta.ref_mesh_group_masks);
                    state.mesh_group_masks.insert(gltf_id, masks);
                }
                let gltf_masks = state.mesh_group_masks.get(&gltf_id);
                let mut pose = model_pose(obj, next_obj, blend);
                if !director.focus {
                    let empty_masks = HashMap::new();
                    let masks_ref = gltf_masks.unwrap_or(&empty_masks);
                    let baked = state
                        .baked_models
                        .entry((gltf_id, is_breakable))
                        .or_insert_with(|| {
                            let gltf = gltfs.get(gltf_id)?;
                            let started = stamp();
                            let result = bake_gltf(
                                gltf,
                                is_breakable,
                                masks_ref,
                                &scenes,
                                &clips,
                                &inv_bindposes,
                                &mesh_assets,
                                &materials,
                                &mut actor_materials,
                                &mut unit_materials,
                                &mut buffers,
                                director.preview_distance,
                            );
                            if let Some(started) = started {
                                bake_time += started.elapsed();
                            }
                            result
                        });
                    if baked.is_some()
                        && let Some((_, handle_slot)) = state.models.get_mut(&id)
                    {
                        // Release Handle<Gltf> immediately after Grid bake so Bevy frees all
                        // StandardMaterials, unused PBR normal/AO/ORM textures, AnimationClips,
                        // and pre-merge breakable Meshes from VRAM and RAM.
                        *handle_slot = None;
                    }
                    match baked {
                        Some(BakedGridModel::Breakable(_)) => {
                            if let Some(old) = visual.model.take() {
                                commands.entity(old).despawn();
                            }
                            state.breakable_chunks.upsert(
                                key,
                                id,
                                gltf_id,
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
                                        mesh,
                                        idle_frames,
                                        mesh_group_mask,
                                        ..
                                    },
                                ] = unit.parts.as_slice()
                                {
                                    let vis = if (*mesh_group_mask & obj.mesh_group_mask) != 0 {
                                        Visibility::Inherited
                                    } else {
                                        Visibility::Hidden
                                    };
                                    let entity = commands
                                        .spawn((
                                            WorldModel,
                                            Mesh3d(mesh.clone()),
                                            MeshMaterial3d(idle_frames[0].clone()),
                                            pose,
                                            vis,
                                            range,
                                        ))
                                        .id();
                                    visual.model = Some(entity);
                                    visual.baked_parts = vec![entity];
                                    visual.baked_vis_parts = vec![(entity, *mesh_group_mask)];
                                    visual.last_mesh_group_mask = Some(obj.mesh_group_mask);
                                } else {
                                    let root = commands
                                        .spawn((WorldModel, pose, Visibility::Inherited))
                                        .id();
                                    let mut skinned_entities = Vec::new();
                                    let mut vis_entities = Vec::new();
                                    commands.entity(root).with_children(|parent| {
                                        for part in &unit.parts {
                                            match part {
                                                BakedUnitPart::Skinned {
                                                    mesh,
                                                    idle_frames,
                                                    mesh_group_mask,
                                                    ..
                                                } => {
                                                    let vis = if (*mesh_group_mask
                                                        & obj.mesh_group_mask)
                                                        != 0
                                                    {
                                                        Visibility::Inherited
                                                    } else {
                                                        Visibility::Hidden
                                                    };
                                                    let child = parent
                                                        .spawn((
                                                            Mesh3d(mesh.clone()),
                                                            MeshMaterial3d(idle_frames[0].clone()),
                                                            vis,
                                                            range.clone(),
                                                        ))
                                                        .id();
                                                    skinned_entities.push(child);
                                                    vis_entities.push((child, *mesh_group_mask));
                                                }
                                                BakedUnitPart::Static {
                                                    mesh,
                                                    material,
                                                    local,
                                                    mesh_group_mask,
                                                } => {
                                                    let vis = if (*mesh_group_mask
                                                        & obj.mesh_group_mask)
                                                        != 0
                                                    {
                                                        Visibility::Inherited
                                                    } else {
                                                        Visibility::Hidden
                                                    };
                                                    let child = parent
                                                        .spawn((
                                                            Mesh3d(mesh.clone()),
                                                            MeshMaterial3d(material.clone()),
                                                            *local,
                                                            vis,
                                                            range.clone(),
                                                        ))
                                                        .id();
                                                    vis_entities.push((child, *mesh_group_mask));
                                                }
                                            }
                                        }
                                    });
                                    visual.model = Some(root);
                                    visual.baked_parts = skinned_entities;
                                    visual.baked_vis_parts = vis_entities;
                                    visual.last_mesh_group_mask = Some(obj.mesh_group_mask);
                                }
                            } else if let Some(model) = visual.model
                                && let Ok((mut transform, _)) = models.get_mut(model)
                            {
                                transform.set_if_neq(pose);
                            }

                            visual.update_masks(obj.mesh_group_mask, &mut vis_q);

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
                            let has_phase2 = obj.phase.uses_second_loop()
                                && unit.parts.iter().any(|p| match p {
                                    BakedUnitPart::Skinned { phase2_frames, .. } => {
                                        !phase2_frames.is_empty()
                                    }
                                    BakedUnitPart::Static { .. } => false,
                                });
                            let use_walk = moving && has_walk;
                            let dur = if use_walk {
                                unit.walk_duration
                            } else if has_phase2 {
                                unit.phase2_duration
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
                            } else if has_phase2 {
                                2 * BAKED_FRAMES + frame_in_clip
                            } else {
                                frame_in_clip
                            };
                            if visual.baked_frame != Some(key_frame) {
                                let mut part_idx = 0;
                                for part in &unit.parts {
                                    let BakedUnitPart::Skinned {
                                        idle_frames,
                                        phase2_frames,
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
                                        } else if has_phase2 && !phase2_frames.is_empty() {
                                            phase2_frames
                                                [frame_in_clip.min(phase2_frames.len() - 1)]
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

                if !model_ready
                    && let Some(gltf) = gltfs.get(gltf_id)
                    && let Some(scene) = gltf.scenes.first()
                {
                let rigid: Option<&RigidModel> = None;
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
                    && let Some(masks) = gltf_masks
                    && !masks.is_empty()
                    && visual.last_mesh_group_mask != Some(obj.mesh_group_mask)
                {
                    visual.last_mesh_group_mask = Some(obj.mesh_group_mask);
                    for desc in children.iter_descendants(model) {
                        if let Ok((Some(mesh3d), mut vis)) = vis_q.get_mut(desc)
                            && let Some(&part_mask) = masks.get(&mesh3d.0.id())
                        {
                            let target = if (part_mask & obj.mesh_group_mask) != 0 {
                                Visibility::Inherited
                            } else {
                                Visibility::Hidden
                            };
                            vis.set_if_neq(target);
                        }
                    }
                }
                if model_ready
                    && rigid.is_none()
                    && let Some(animation) = state
                        .animations
                        .entry(gltf_id)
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
                        } else if obj.phase.uses_second_loop()
                            && let Some(p2) = animation.phase2_idle
                        {
                            p2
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
            all_ready &= model_ready;
        } else if let Some(id) = model_id {
            if let Some(decoded) = vpk_cache.get_or_queue(id) {
                // Source 2 vertices use inches, unlike the prepared GLB. This is
                // a rigid fallback, not an animated or posed neutral.
                let mut pose = model_pose(obj, next_obj, blend);
                pose.scale = Vec3::splat(SCALE * obj.scale.unwrap_or(1.));
                if let Some(root) = visual.model {
                    if let Ok((mut transform, _)) = models.get_mut(root) {
                        transform.set_if_neq(pose);
                    }
                    visual.update_masks(obj.mesh_group_mask, &mut vis_q);
                } else {
                    let root = commands.spawn((WorldModel, pose, Visibility::Inherited)).id();
                    let materials_by_part = &mut state.vpk_materials;
                    commands.entity(root).with_children(|parent| {
                        for (i, part) in decoded.parts.iter().enumerate() {
                            let mat = materials_by_part.entry((id, i)).or_insert_with(|| {
                                super::world_props::material_for_vpk_part(
                                    part, [255; 4], false, &mut materials,
                                )
                            });
                            let mut child = parent.spawn((
                                Mesh3d(part.mesh.clone()),
                                MeshMaterial3d(mat.clone()),
                                part_visibility(part.mesh_group_mask, obj.mesh_group_mask),
                            ));
                            if !director.focus {
                                let mut range = VisibilityRange::abrupt(
                                    0.0, director.preview_distance + 4.0,
                                );
                                range.use_aabb = true;
                                child.insert(range);
                            }
                            visual.baked_vis_parts.push((child.id(), part.mesh_group_mask));
                        }
                    });
                    visual.model = Some(root);
                    visual.last_mesh_group_mask = Some(obj.mesh_group_mask);
                }
                model_ready = true;
            } else {
                // Only a live request should force an update while paused.
                all_ready &= !vpk_cache.is_pending(id);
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
    state.all_ready = all_ready;
    if !director.focus {
        let started = stamp();
        state.breakable_chunks.finish_frame(
            &mut commands,
            &state.baked_models,
            &mut mesh_assets,
            director.preview_distance,
        );
        if let Some(started) = started {
            chunks_time = started.elapsed();
        }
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
    if _timing_scope.is_some()
        && (reset || meta_time + bake_time + chunks_time >= Duration::from_millis(2))
    {
        eprintln!(
            "[DM_OBJECTIVES] tick={:?} prior={:?} source={:?} epoch={} changed_epoch={} reset={} focus={} meta_us={} bake_us={} chunks_us={}",
            timeline.last_tick,
            prior.and_then(|(tick, _, _)| tick),
            snapshot.source,
            snapshot.epoch,
            prior.is_some_and(|(_, prev, _)| prev.epoch != snapshot.epoch),
            reset,
            director.focus,
            meta_time.as_micros(),
            bake_time.as_micros(),
            chunks_time.as_micros(),
        );
    }
}

fn same_grid_demo_rewind(
    prior: Option<(Option<i32>, ParticleStamp)>, tick: Option<i32>,
    current: ParticleStamp, was_focus: bool, is_focus: bool,
) -> bool {
    use crate::match_state::Source;
    !was_focus && !is_focus && current.source == Source::Demo
        && prior.is_some_and(|(prev_tick, prev)| prev.epoch == current.epoch
            && prev.source == current.source
            && prev_tick.zip(tick).is_some_and(|(a,b)| b < a))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_chunks_can_only_survive_a_backward_jump_inside_the_same_grid_demo() {
        use crate::match_state::Source;
        let old=ParticleStamp{source:Source::Demo,epoch:11,latch:71};
        let now=ParticleStamp{latch:83,..old};
        let old=Some((Some(105),old));
        assert!(same_grid_demo_rewind(old, Some(93), now, false,false));
        for (tick,stamp,was,focus) in [
            (Some(106),now,false,false), (Some(105),now,false,false), (None,now,false,false),
            (Some(93),ParticleStamp{epoch:12,..now},false,false),
            (Some(93),ParticleStamp{source:Source::Live,..now},false,false),
            (Some(93),now,true,false), (Some(93),now,false,true),
        ] { assert!(!same_grid_demo_rewind(old,tick,stamp,was,focus)); }
        assert!(!same_grid_demo_rewind(None,Some(93),now,false,false));
    }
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
            phase: Default::default(),
            mesh_group_mask: u64::MAX,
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

    #[test]
    fn update_objectives_has_no_ecs_query_conflicts() {
        let mut world = World::new();
        let mut sys = bevy::ecs::system::IntoSystem::into_system(update_objectives);
        sys.initialize(&mut world);
    }
}
