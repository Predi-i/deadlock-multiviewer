use super::{
    archive::{Ag2Skeleton, SourceTransform},
    eval::Ag2Pose,
};
use crate::{
    grid_material::GridActorMaterial,
    scene::{hero_bounds::HeroPoseBounds, pickup_visuals::PickupVisual},
};
use bevy::{
    mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    prelude::*,
};
use std::collections::{HashMap, HashSet};

/// Exact right-handed basis rotation VRF applies when converting Source 2 Z-up (+X forward, +Y left, +Z up)
/// to glTF Y-up (+Z forward, +X left, +Y up): `Quat(-0.5, -0.5, -0.5, 0.5)`.
const R_VRF: Quat = Quat::from_xyzw(-0.5, -0.5, -0.5, 0.5);
/// Exact basis rotation `source2-model` applies to VPK `RenderModel` meshes and bind matrices
/// (`(x, y, z)_source -> (x, z, -y)_gltf`, i.e., -90° around X, preserving Source inches).
const R_S2G: Quat = Quat::from_xyzw(
    -std::f32::consts::FRAC_1_SQRT_2,
    0.0,
    0.0,
    std::f32::consts::FRAC_1_SQRT_2,
);
const METERS_PER_INCH: f32 = 0.0254;

#[inline]
fn mat4_to_transform(m: Mat4) -> Transform {
    let (scale, rotation, translation) = m.to_scale_rotation_translation();
    if scale.is_finite() && rotation.is_finite() && translation.is_finite() {
        Transform {
            translation,
            rotation,
            scale,
        }
    } else {
        Transform::IDENTITY
    }
}

#[derive(Clone, Copy)]
struct BoundJoint {
    entity: Entity,
    skel_idx: usize,
    /// If the joint's GLB parent is also bound to a skeleton bone, its skeleton index.
    glb_parent_skel_idx: Option<usize>,
}

#[derive(Clone, Copy)]
struct FlatNode {
    parent_node: usize,
    skel_idx: Option<usize>,
    bind_local: Mat4,
}

/// Attached to descendant `SkinnedMesh` entities of an AG2 hero so `extract_grid_atlas`
/// reads precomputed root-space bone matrices directly without mutating ~250 ECS bone Transforms.
#[derive(Component)]
pub(crate) struct Ag2DirectSkin {
    pub(crate) root: Entity,
    pub(crate) inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    pub(crate) joint_nodes: Vec<Option<usize>>,
    /// Cached root-space skinning matrices (`node_globals[node] * ibp[j]`), refreshed only when
    /// `Ag2RigBinding::pose_version` changes so high-FPS extraction does a single `memcpy`.
    pub(crate) cached_skin_mats: Vec<Mat4>,
    pub(crate) cached_version: u64,
    pub(crate) has_missing_joint: bool,
}

/// Attached to descendant rigid `Mesh3d` entities of an AG2 hero (e.g. bone-attached weapons).
#[derive(Component, Clone, Copy)]
pub(crate) struct Ag2DirectNode {
    pub(crate) root: Entity,
    pub(crate) node_idx: usize,
}

#[derive(Component)]
pub(crate) struct Ag2RigBinding {
    skeleton_path: String,
    joints: Vec<BoundJoint>,
    /// Minimal subset of joints (`hand_L/R`, `leg_lower_L/R`) synced to ECS even in fast direct mode
    /// so animation diagnostics observe live bone rotations.
    diag_joints: Vec<BoundJoint>,
    /// Kept attachment sockets (`attachment_carry`, `attachment_idol`, `spine_3`) synced to ECS
    /// in fast direct mode so carried soul bags and urns track the animated skeleton.
    attachment_nodes: Vec<(Entity, usize)>,
    pose_root: Option<Entity>,
    /// Full topological BFS hierarchy under `root` (index 0 = `root`) for fast flat skinning.
    flat_nodes: Vec<FlatNode>,
    pub(crate) node_globals: Vec<Mat4>,
    muzzle_node: Option<usize>,
    pub(crate) pruned: bool,
    pub(crate) direct_active: bool,
    pub(crate) pose_version: u64,
    last_applied_clock: Option<f64>,
    last_direct_mode: bool,
    /// Scratch buffers reused each frame to avoid per-frame allocations.
    model_space_scratch: Vec<SourceTransform>,
    gltf_global_scratch: Vec<SourceTransform>,
    /// Per-VPK-bone right-multiplied rotation offset (`ag2_ref_s2g^-1 * vpk_bind_rot`)
    /// so `.vmdl_c` bone axis conventions (e.g. `root_motion`) match `.vnmskel_c` exactly.
    vpk_bind_rot_offsets: Vec<Quat>,
}

#[cfg(test)]
mod pruned_rebind_tests {
    use super::*;
    use crate::{
        animation::{Motion, ag2::Ag2Runtime, update},
        director::Director,
        match_state::{Player, pose_recipe::PoseRecipe},
        perf::{PerformanceSettings, TileCadence},
        scene::actors::GridOnlyRig,
    };
    use bevy::camera::{primitives::Aabb, visibility::VisibilityPlugin};

    const SLOT: usize = 2;
    const BASE: u64 = 1;
    const CAT: u64 = 2;

    // Drive the same selector as animate after rig discovery and slot evaluation.
    // The test injects the evaluated sample, not the result of the binding decision.
    fn bind(
        mut commands: Commands,
        director: Res<Director>,
        ag2: Res<Ag2Runtime>,
        mut roots: Query<
            (Entity, &Visibility, &mut Motion, Option<&Ag2RigBinding>),
            With<GridOnlyRig>,
        >,
        animation: Single<Entity, With<AnimationPlayer>>,
        children: Query<&Children>,
        names: Query<&Name>,
        parents: Query<&ChildOf>,
        transforms: Query<&Transform>,
        skins: Query<(
            Option<&SkinnedMesh>,
            Has<Mesh3d>,
            Has<MeshMaterial3d<GridActorMaterial>>,
            Has<PickupVisual>,
        )>,
    ) {
        for (root, visibility, mut motion, existing) in &mut roots {
            if *visibility == Visibility::Hidden {
                continue;
            }
            let shown = director.timeline.shown[SLOT].as_ref();
            let selected = update::base_rig_skeleton_with(&ag2, SLOT, shown, existing, |hero| {
                assert_eq!(hero, motion.hero);
                Some("nano.vnmskel")
            });
            motion.ag2_driven = selected.is_some();
            if let Some(skeleton) = selected
                && existing.is_none_or(|b| !b.matches_skeleton(skeleton))
            {
                let binding = Ag2RigBinding::build(
                    &mut commands,
                    root,
                    *animation,
                    true,
                    skeleton,
                    &children,
                    &names,
                    &parents,
                    &transforms,
                    &skins,
                );
                commands.entity(root).insert(binding);
            }
        }
    }

    fn viewer() -> (App, Entity, Entity) {
        let mut director = Director::new("__no_assets__".into(), vec![], None);
        director.timeline.shown[SLOT] = Some(Player {
            slot: 3,
            controller_index: 3,
            pawn_index: 103,
            hero: 16,
            team: 2,
            lane: 0,
            name: "test".into(),
            position: [1200., 0., 0.],
            velocity: [0.; 3],
            pitch: 0.,
            yaw: 0.,
            eye_angles: [0.; 2],
            body_yaw: 0.,
            hp: 100,
            max_hp: 100,
            respawn_secs: None,
            hidden: false,
            scale: 1.,
            pawn_handle: None,
            pawn_serial: None,
            scene_model: None,
            model_override: None,
            flags: default(),
            animation: default(),
            pose_recipe: None,
            soul_bag: None,
        });
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), TransformPlugin, VisibilityPlugin))
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<SkinnedMeshInverseBindposes>>()
            .insert_resource(director)
            .insert_resource(Ag2Runtime {
                archive: None,
                slots: std::array::from_fn(|_| default()),
            })
            .add_systems(Update, bind)
            .add_systems(
                PostUpdate,
                update::apply_ag2_poses.before(bevy::transform::TransformSystems::Propagate),
            );
        let world = app.world_mut();
        let parent = world.spawn((Transform::from_xyz(12., 0., 0.), Visibility::Visible)).id();
        let mut motion = Motion::new(default(), 16, Vec3::ONE);
        motion.ag2_slot = SLOT;
        let root = world
            .spawn((
                motion,
                GridOnlyRig,
                Transform::IDENTITY,
                Visibility::Inherited,
                ChildOf(parent),
            ))
            .id();
        let anim = world
            .spawn((
                AnimationPlayer::default(),
                Name::new("root_motion"),
                Transform::IDENTITY,
                ChildOf(root),
            ))
            .id();
        // Non-socket, non-diagnostic joint: only its original flat node survives pruning.
        let joint = world.spawn((Name::new("spine_0"), Transform::IDENTITY, ChildOf(anim))).id();
        let inverse_bindposes = world
            .resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
            .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY]));
        let mesh = world
            .spawn((
                ChildOf(root),
                Mesh3d::default(),
                MeshMaterial3d::<GridActorMaterial>::default(),
                SkinnedMesh { inverse_bindposes, joints: vec![joint] },
                Aabb::from_min_max(Vec3::splat(-0.1), Vec3::splat(0.1)),
            ))
            .id();
        (app, root, mesh)
    }

    // Missing recipe clears the slot. A recipe with no fresh sample holds the old
    // slot (Low cadence), even if the currently shown graph has just changed.
    fn step(app: &mut App, tick: i32, graph: Option<u64>, model: Option<u64>, inches: Option<f32>) {
        {
            let mut director = app.world_mut().resource_mut::<Director>();
            director.timeline.clock = f64::from(tick);
            director.timeline.last_tick = Some(tick);
            let player = director.timeline.shown[SLOT].as_mut().unwrap();
            player.model_override = model;
            player.pose_recipe = graph.map(|graph_id| PoseRecipe {
                algorithm: 2,
                version: 3,
                graph_id,
                graph_iteration: 0,
                serialization_iteration: 0,
                active_slot: 0,
                topology: default(),
                dynamic: default(),
                external_graphs: None,
                external_clips: None,
            });
        }
        app.world_mut().resource_scope(|world, mut ag2: Mut<Ag2Runtime>| {
            let slot = &mut ag2.slots[SLOT];
            if graph.is_none() {
                slot.has_blended = false;
            } else if let (Some(graph_id), Some(z)) = (graph, inches) {
                let (path, names) = if graph_id == CAT {
                    ("nano_cat.vnmskel", &["root_motion", "cat_spine_0"][..])
                } else {
                    ("nano.vnmskel", &["root_motion", "spine_0", "cat_spine_0"][..])
                };
                let skeleton = Ag2Skeleton {
                    path: path.into(),
                    bone_names: names.iter().map(|&n| n.into()).collect(),
                    parent_indices: (0..names.len()).map(|i| if i == 0 { -1 } else { 0 }).collect(),
                    reference_pose: vec![SourceTransform::default(); names.len()],
                    masks: vec![],
                    bone_by_lower: names.iter().enumerate().map(|(i, &n)| (n.into(), i)).collect(),
                };
                let player = world.resource::<Director>().timeline.shown[SLOT].as_ref().unwrap();
                slot.sync_identity(player, player.pose_recipe.as_ref().unwrap(), tick);
                slot.blended = Ag2Pose::from_reference(&skeleton);
                slot.blended.transforms[1].pos = Vec3::Z * z;
                slot.blended_skeleton = Some(skeleton.into());
                slot.has_blended = true;
                slot.last_blend_clock = f64::from(tick);
            }
        });
        app.update();
    }

    fn assert_skinned_point(world: &World, mesh: Entity, inches: f32) {
        assert!(world.get::<InheritedVisibility>(mesh).unwrap().get());
        assert!(world.get::<SkinnedMesh>(mesh).is_none());
        let skin = world.get::<Ag2DirectSkin>(mesh).unwrap();
        let rig = world.get::<Ag2RigBinding>(skin.root).unwrap();
        assert!(rig.pruned && rig.direct_active);
        // GridAtlas: vertex at the origin with weight 1 on spine_0. There is no
        // ECS joint fallback after pruning; a lost node uses world identity.
        let root = world.get::<GlobalTransform>(skin.root).unwrap().to_matrix();
        let matrix = skin.joint_nodes[0]
            .and_then(|i| rig.node_globals.get(i))
            .map_or(Mat4::IDENTITY, |m| root * *m);
        let binds = world.resource::<Assets<SkinnedMeshInverseBindposes>>();
        let point =
            (matrix * binds.get(&skin.inverse_bindposes).unwrap()[0]).transform_point3(Vec3::ZERO);
        let gt = world.get::<GlobalTransform>(mesh).unwrap();
        let aabb = world.get::<Aabb>(mesh).unwrap();
        let local = gt.affine().inverse().transform_point3(point);
        // Unit scale: the atlas expands the mesh OBB by a 1.5 m skin margin.
        assert!(
            (local - Vec3::from(aabb.center))
                .abs()
                .cmple(Vec3::from(aabb.half_extents) + Vec3::splat(1.5))
                .all(),
            "skin point {point:?} escaped the culling bounds at {:?}; nodes {:?} in {}",
            gt.translation(),
            skin.joint_nodes,
            rig.node_globals.len()
        );
        let expected = Vec3::new(12., inches * METERS_PER_INCH, 0.);
        assert!(point.distance(expected) < 1e-5, "got {point:?}, expected {expected:?}");
    }

    #[test]
    fn cold_override_fallback_restores_base_skin_after_recipe_gap() {
        let (mut app, _, mesh) = viewer();
        // Replacement not ready: the existing base appearance is still visible.
        step(&mut app, 4004, Some(CAT), Some(41), Some(4.));
        assert!(app.world().get::<InheritedVisibility>(mesh).unwrap().get());
        step(&mut app, 4005, None, None, None);
        step(&mut app, 4006, Some(BASE), None, Some(16.));
        assert_skinned_point(app.world(), mesh, 16.);
    }

    #[test]
    fn low_cadence_held_override_cannot_rebind_the_visible_base() {
        let (mut app, root, mesh) = viewer();
        step(&mut app, 3998, Some(BASE), None, Some(10.));
        assert_skinned_point(app.world(), mesh, 10.);
        app.world_mut().entity_mut(root).insert(Visibility::Hidden);
        step(&mut app, 4002, Some(CAT), Some(41), Some(4.));
        assert!(!app.world().get::<InheritedVisibility>(mesh).unwrap().get());

        let mut perf = PerformanceSettings::new(Some(60), TileCadence::Low);
        for _ in 0..5 {
            perf.advance_cadence(false);
        }
        assert_eq!(perf.dirty_slot_mask() & (1 << SLOT), 0);
        app.insert_resource(perf);
        app.world_mut().entity_mut(root).insert(Visibility::Inherited);
        step(&mut app, 4006, Some(BASE), None, None);
        assert_skinned_point(app.world(), mesh, 10.);

        for _ in 0..2 {
            app.world_mut().resource_mut::<PerformanceSettings>().advance_cadence(false);
        }
        step(&mut app, 4008, Some(BASE), None, Some(20.));
        assert_skinned_point(app.world(), mesh, 20.);
    }

    #[test]
    fn held_override_cannot_seed_a_cold_base_binding() {
        let (mut app, root, mesh) = viewer();
        app.world_mut().entity_mut(root).insert(Visibility::Hidden);
        step(&mut app, 4002, Some(CAT), Some(41), Some(4.));
        app.world_mut().entity_mut(root).insert(Visibility::Inherited);
        step(&mut app, 4006, Some(BASE), None, None);
        assert!(app.world().get::<Ag2RigBinding>(root).is_none());
        assert!(app.world().get::<SkinnedMesh>(mesh).is_some());
        step(&mut app, 4008, Some(BASE), None, Some(20.));
        assert_skinned_point(app.world(), mesh, 20.);
    }

    #[test]
    fn held_base_pose_requires_the_current_player_and_recipe_identity() {
        let (mut app, root, mesh) = viewer();
        step(&mut app, 3998, Some(BASE), None, Some(10.));
        step(&mut app, 3999, Some(BASE), None, None);
        assert!(app.world().get::<Motion>(root).unwrap().ag2_driven);
        assert_skinned_point(app.world(), mesh, 10.);

        let world = app.world();
        let runtime = world.resource::<Ag2Runtime>();
        let shown = world.resource::<Director>().timeline.shown[SLOT].as_ref().unwrap();
        let binding = world.get::<Ag2RigBinding>(root);
        let edits: [fn(&mut Player); 12] = [
            |p| p.slot += 1,
            |p| p.hero += 1,
            |p| p.team += 1,
            |p| p.name.make_ascii_uppercase(),
            |p| p.hp = 0,
            |p| p.hidden = true,
            |p| p.pose_recipe = None,
            |p| p.pose_recipe.as_mut().unwrap().algorithm += 1,
            |p| p.pose_recipe.as_mut().unwrap().version += 1,
            |p| p.pose_recipe.as_mut().unwrap().graph_id += 1,
            |p| p.pose_recipe.as_mut().unwrap().graph_iteration += 1,
            |p| p.pose_recipe.as_mut().unwrap().serialization_iteration += 1,
        ];
        for edit in edits {
            let mut changed = shown.clone();
            edit(&mut changed);
            assert!(
                update::base_rig_skeleton(runtime, SLOT, Some(&changed), binding).is_none(),
                "accepted held pose for {changed:?}"
            );
        }
        assert!(update::base_rig_skeleton(runtime, SLOT, Some(shown), binding).is_some());
    }

    #[test]
    fn a_fresh_graph_can_reuse_but_not_replace_a_pruned_layout() {
        let (mut app, root, mesh) = viewer();
        step(&mut app, 3998, Some(BASE), None, Some(10.));
        let same_skeleton_variant = 3;
        step(&mut app, 3999, Some(same_skeleton_variant), Some(42), Some(16.));
        assert_skinned_point(app.world(), mesh, 16.);
        step(&mut app, 4000, Some(CAT), Some(41), Some(4.));
        assert!(!app.world().get::<Motion>(root).unwrap().ag2_driven);
        assert_skinned_point(app.world(), mesh, 16.);
        step(&mut app, 4001, Some(CAT), None, Some(4.));
        assert!(!app.world().get::<Motion>(root).unwrap().ag2_driven);
        assert_skinned_point(app.world(), mesh, 16.);
        step(&mut app, 4002, Some(BASE), None, Some(20.));
        assert_skinned_point(app.world(), mesh, 20.);
    }

    #[test]
    fn an_unclassified_first_form_cannot_prune_the_visible_base() {
        // The first observed form can be classified as the default. The real
        // base may then arrive as an override, or without any model handle.
        for restored_model in [None, Some(42)] {
            let (mut app, root, mesh) = viewer();
            step(&mut app, 4003, Some(CAT), None, Some(4.));
            step(&mut app, 4004, Some(CAT), None, None);
            let world = app.world();
            assert!(world.get::<InheritedVisibility>(mesh).unwrap().get());
            assert!(!world.get::<Motion>(root).unwrap().ag2_driven);
            assert!(world.get::<Ag2RigBinding>(root).is_none());
            assert!(world.get::<Ag2DirectSkin>(mesh).is_none());
            assert!(world.get::<SkinnedMesh>(mesh).is_some());
            step(&mut app, 4005, None, None, None);
            step(&mut app, 4006, Some(BASE), restored_model, Some(16.));
            assert_skinned_point(app.world(), mesh, 16.);
        }
    }

    #[test]
    fn a_first_variant_can_bind_when_the_catalog_confirms_its_skeleton() {
        let (mut app, root, mesh) = viewer();
        let same_skeleton_variant = 3;
        step(
            &mut app,
            3998,
            Some(same_skeleton_variant),
            Some(42),
            Some(18.),
        );
        assert_skinned_point(app.world(), mesh, 18.);
        for (graph, accepted) in [(same_skeleton_variant, true), (CAT, false)] {
            step(&mut app, 3999, Some(graph), None, Some(10.));
            let world = app.world();
            let shown = world.resource::<Director>().timeline.shown[SLOT].as_ref();
            let selected = update::base_rig_skeleton_with(
                world.resource::<Ag2Runtime>(),
                SLOT,
                shown,
                world.get::<Ag2RigBinding>(root),
                |_| panic!("a pruned layout is already definitive"),
            );
            assert_eq!(selected.is_some(), accepted);
        }
    }

    #[test]
    fn absent_catalog_proof_preserves_the_original_cold_binding_rules() {
        for model in [None, Some(42)] {
            let (mut app, _, _) = viewer();
            step(&mut app, 3998, Some(BASE), model, Some(10.));
            let world = app.world();
            let shown = world.resource::<Director>().timeline.shown[SLOT].as_ref();
            let selected = update::base_rig_skeleton_with(
                world.resource::<Ag2Runtime>(),
                SLOT,
                shown,
                None,
                |_| None,
            );
            assert_eq!(selected.is_some(), model.is_none());
        }
    }

    #[test]
    #[ignore = "requires installed VPK with the two recorded graphs from 115804130"]
    fn mounted_first_form_and_base_resolve_against_the_same_catalog_model() {
        // Pawn 69, ticks 4004 -> 4006. No replay or viewer assets required.
        let mut archive = crate::animation::ag2::archive::Ag2Archive::open_default().unwrap();
        for (id, model, expected) in [
            (0x1e49_8f72_239f_3958, None, false),
            (0x4024_e8c5_8228_fae9, None, true),
            (0x4024_e8c5_8228_fae9, Some(42), true),
        ] {
            let (mut app, _, _) = viewer();
            step(&mut app, 4004, Some(id), model, Some(4.));
            let graph = archive.graph(id, None, None).unwrap();
            let world = app.world_mut();
            {
                let mut ag2 = world.resource_mut::<Ag2Runtime>();
                let slot = &mut ag2.slots[SLOT];
                slot.blended = Ag2Pose::from_reference(&graph.skeleton);
                slot.blended_skeleton = Some(graph.skeleton.clone());
            }
            let shown = world.resource::<Director>().timeline.shown[SLOT].as_ref();
            let selected =
                update::base_rig_skeleton(world.resource::<Ag2Runtime>(), SLOT, shown, None);
            assert_eq!(selected.is_some(), expected, "{}", graph.skeleton.path);
        }
    }

    #[test]
    fn pending_same_skeleton_variant_still_drives_the_bound_base() {
        let (mut app, _, mesh) = viewer();
        step(&mut app, 3998, Some(BASE), None, Some(10.));
        step(&mut app, 4002, Some(BASE), Some(42), Some(18.));
        assert_skinned_point(app.world(), mesh, 18.);
    }
}

impl Ag2RigBinding {
    pub(crate) fn matches_skeleton(&self, skeleton: &Ag2Skeleton) -> bool {
        self.skeleton_path == skeleton.path
    }

    pub(crate) fn muzzle_world_pos(&self, root_global: &GlobalTransform) -> Option<Vec3> {
        let idx = self.muzzle_node?;
        let local = self.node_globals.get(idx)?;
        Some((root_global.to_matrix() * *local).w_axis.truncate())
    }

    /// Builds a top-down mapping from every GLB node under `root` to `skeleton` and attaches
    /// `Ag2DirectSkin` / `Ag2DirectNode` to descendant meshes for zero-ECS-overhead grid skinning.
    /// For `is_grid_only` rigs (where Focus uses a separate high-detail GLB), prunes dead
    /// intermediate bone entities and strips `SkinnedMesh` so `TransformPropagate` and
    /// `bevy_pbr::skin::extract_skins` skip ~2,700 unused bones every frame.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub(crate) fn build<F: bevy::ecs::query::QueryFilter>(
        commands: &mut Commands,
        root: Entity,
        animation_root: Entity,
        is_grid_only: bool,
        skeleton: &Ag2Skeleton,
        children: &Query<&Children>,
        names: &Query<&Name>,
        parents: &Query<&ChildOf>,
        transforms: &Query<&Transform, F>,
        skinned_meshes: &Query<(
            Option<&SkinnedMesh>,
            Has<Mesh3d>,
            Has<MeshMaterial3d<GridActorMaterial>>,
            Has<PickupVisual>,
        )>,
    ) -> Self {
        let mut entity_to_skel: HashMap<Entity, usize> = HashMap::new();
        let mut entity_to_node: HashMap<Entity, usize> = HashMap::new();
        let mut pose_root = None;
        let mut muzzle_node = None;
        let mut ordered_entities = Vec::new();
        let mut flat_nodes = Vec::new();
        let mut mesh_entities = Vec::new();
        let mut attachment_nodes = Vec::new();
        let mut bfs_descendants = Vec::new();
        let mut any_grid_actor_mesh = false;

        // BFS from root guarantees parent-before-child ordering in the GLB hierarchy.
        let mut queue = std::collections::VecDeque::new();
        entity_to_node.insert(root, 0);
        flat_nodes.push(FlatNode {
            parent_node: 0,
            skel_idx: None,
            bind_local: Mat4::IDENTITY,
        });
        queue.push_back(root);

        while let Some(entity) = queue.pop_front() {
            let node_idx = entity_to_node[&entity];
            if entity != root
                && let Ok((skin_opt, has_mesh, is_grid_mat, _)) = skinned_meshes.get(entity)
                && has_mesh
            {
                any_grid_actor_mesh |= is_grid_mat;
                mesh_entities.push((
                    entity,
                    node_idx,
                    skin_opt.map(|s| (s.inverse_bindposes.clone(), s.joints.clone())),
                ));
            }
            if let Ok(kids) = children.get(entity) {
                for child in kids.iter() {
                    // Never walk into or prune runtime-attached pickup visuals (soul bags / urns).
                    if skinned_meshes
                        .get(child)
                        .is_ok_and(|(_, _, _, is_pickup)| is_pickup)
                    {
                        continue;
                    }
                    bfs_descendants.push(child);
                    let mut skel_idx = None;
                    let mut is_pose_root = false;
                    let child_node_idx = flat_nodes.len();
                    if let Ok(name) = names.get(child) {
                        let s = name.as_str();
                        if s == "DirectorPoseRoot" {
                            pose_root = Some(child);
                            is_pose_root = true;
                        }
                        if s == "muzzle_fx" {
                            muzzle_node = Some(child_node_idx);
                        }
                        if matches!(
                            s,
                            "attachment_carry"
                                | "attachment_idol"
                                | "spine_3"
                                | "spine_2"
                                | "spine_1"
                                | "pelvis"
                        ) {
                            attachment_nodes.push((child, child_node_idx));
                        }
                        if let Some(&idx) = skeleton.bone_by_lower.get(&s.to_ascii_lowercase()) {
                            entity_to_skel.insert(child, idx);
                            ordered_entities.push((child, idx));
                            skel_idx = Some(idx);
                        }
                    }
                    let bind_local = if is_pose_root {
                        Mat4::IDENTITY
                    } else {
                        transforms
                            .get(child)
                            .map_or(Mat4::IDENTITY, Transform::to_matrix)
                    };
                    entity_to_node.insert(child, child_node_idx);
                    flat_nodes.push(FlatNode {
                        parent_node: node_idx,
                        skel_idx,
                        bind_local,
                    });
                    queue.push_back(child);
                }
            }
        }

        let node_count = flat_nodes.len();
        let mut node_globals = vec![Mat4::IDENTITY; node_count];
        for i in 1..node_count {
            node_globals[i] = node_globals[flat_nodes[i].parent_node] * flat_nodes[i].bind_local;
        }

        // Attach direct node/skin references to all descendant meshes.
        for &(mesh_entity, node_idx, ref skin_info) in &mesh_entities {
            if let Some((ibp, joints)) = skin_info {
                let joint_nodes: Vec<Option<usize>> = joints
                    .iter()
                    .map(|j| entity_to_node.get(j).copied())
                    .collect();
                let has_missing_joint = joint_nodes.iter().any(Option::is_none);
                commands.entity(mesh_entity).insert(Ag2DirectSkin {
                    root,
                    inverse_bindposes: ibp.clone(),
                    joint_nodes,
                    cached_skin_mats: Vec::new(),
                    cached_version: 0,
                    has_missing_joint,
                });
            } else {
                commands
                    .entity(mesh_entity)
                    .insert(Ag2DirectNode { root, node_idx });
            }
        }

        let diag_names = ["hand_l", "hand_r", "leg_lower_l", "leg_lower_r"];
        let mut joints = Vec::with_capacity(ordered_entities.len());
        let mut diag_joints = Vec::with_capacity(4);
        for (entity, skel_idx) in ordered_entities {
            let mut glb_parent_skel_idx = None;
            let mut cur = entity;
            while let Ok(parent) = parents.get(cur) {
                let p = parent.parent();
                if p == root {
                    break;
                }
                if let Some(&p_skel) = entity_to_skel.get(&p) {
                    glb_parent_skel_idx = Some(p_skel);
                    break;
                }
                cur = p;
            }
            let bound = BoundJoint {
                entity,
                skel_idx,
                glb_parent_skel_idx,
            };
            if names
                .get(entity)
                .is_ok_and(|n| diag_names.iter().any(|d| n.as_str().eq_ignore_ascii_case(d)))
            {
                diag_joints.push(bound);
            }
            joints.push(bound);
        }

        let pruned = is_grid_only && any_grid_actor_mesh;
        if pruned {
            let mut keep: HashSet<Entity> = HashSet::with_capacity(mesh_entities.len() + 10);
            keep.insert(root);
            keep.insert(animation_root);
            for &(mesh_entity, node_idx, ref skin_info) in &mesh_entities {
                keep.insert(mesh_entity);
                let mut ec = commands.entity(mesh_entity);
                ec.insert((ChildOf(root), mat4_to_transform(node_globals[node_idx])));
                if skin_info.is_some() {
                    ec.remove::<SkinnedMesh>().remove::<HeroPoseBounds>();
                }
            }
            for &(att_entity, node_idx) in &attachment_nodes {
                keep.insert(att_entity);
                commands
                    .entity(att_entity)
                    .insert((ChildOf(root), mat4_to_transform(node_globals[node_idx])));
            }
            for dj in &diag_joints {
                if keep.insert(dj.entity) && dj.entity != root {
                    commands.entity(dj.entity).insert(ChildOf(root));
                }
            }
            if animation_root != root
                && !mesh_entities.iter().any(|&(e, _, _)| e == animation_root)
                && !attachment_nodes.iter().any(|&(e, _)| e == animation_root)
                && !diag_joints.iter().any(|d| d.entity == animation_root)
            {
                commands.entity(animation_root).insert(ChildOf(root));
            }
            // Despawn dead bone entities in reverse BFS order (leaves first) after reparenting kept nodes.
            for &entity in bfs_descendants.iter().rev() {
                if !keep.contains(&entity) {
                    commands.entity(entity).despawn();
                }
            }
            pose_root = None;
            joints.clear();
        } else {
            attachment_nodes.clear();
        }

        let bone_count = skeleton.bone_names.len();
        Self {
            skeleton_path: skeleton.path.clone(),
            joints,
            diag_joints,
            attachment_nodes,
            pose_root,
            flat_nodes,
            node_globals,
            muzzle_node,
            pruned,
            direct_active: pruned,
            pose_version: 1,
            last_applied_clock: None,
            last_direct_mode: pruned,
            model_space_scratch: Vec::with_capacity(bone_count),
            gltf_global_scratch: Vec::with_capacity(bone_count),
            vpk_bind_rot_offsets: Vec::new(),
        }
    }

    /// Creates a direct-skinned binding directly from a VPK `RenderModel` skeleton (used for
    /// runtime hero transform overrides like Silver Wolf Form or Calico Cat Form).
    /// Initialized to bind pose so the mesh renders cleanly from Frame 0 even before AG2 fires.
    pub(crate) fn for_vpk_skeleton(
        vpk_skel: &crate::scene::vpk_model_cache::VpkSkeletonData,
    ) -> Self {
        let bone_count = vpk_skel.bone_names_lower.len();
        let mut flat_nodes = Vec::with_capacity(bone_count + 1);
        let mut node_globals = Vec::with_capacity(bone_count + 1);
        flat_nodes.push(FlatNode {
            parent_node: 0,
            skel_idx: None,
            bind_local: Mat4::IDENTITY,
        });
        node_globals.push(Mat4::IDENTITY);
        for b in 0..bone_count {
            let p = vpk_skel.bone_parents[b];
            let parent_node = if p >= 0 && (p as usize) < bone_count {
                p as usize + 1
            } else {
                0
            };
            flat_nodes.push(FlatNode {
                parent_node,
                skel_idx: None,
                bind_local: vpk_skel.local_bind_matrices[b],
            });
            node_globals.push(vpk_skel.model_bind_matrices[b]);
        }
        Self {
            skeleton_path: String::new(),
            joints: Vec::new(),
            diag_joints: Vec::new(),
            attachment_nodes: Vec::new(),
            pose_root: None,
            flat_nodes,
            node_globals,
            muzzle_node: None,
            pruned: true,
            direct_active: true,
            pose_version: 1,
            last_applied_clock: None,
            last_direct_mode: true,
            model_space_scratch: Vec::with_capacity(bone_count),
            gltf_global_scratch: Vec::new(),
            vpk_bind_rot_offsets: vec![Quat::IDENTITY; bone_count],
        }
    }

    /// Evaluates a live AG2 pose directly into `source2-model`'s `R_S2G` inch coordinate space
    /// for VPK-decoded hero transform overrides. Returns `false` if `skeleton` belongs to a
    /// different form (e.g., Silver's human skeleton during a 1-frame Wolf handoff).
    pub(crate) fn apply_vpk_direct(
        &mut self,
        pose: &Ag2Pose,
        skeleton: &Ag2Skeleton,
        vpk_skel: &crate::scene::vpk_model_cache::VpkSkeletonData,
        clock: f64,
    ) -> bool {
        if let Some(expected) = vpk_skel.ag2_skeleton_ref.as_deref()
            && expected != skeleton.path
        {
            return false;
        }
        let n = skeleton.bone_names.len();
        if pose.transforms.len() != n {
            return false;
        }
        let bone_count = vpk_skel.bone_names_lower.len();
        if self.flat_nodes.len() != bone_count + 1 {
            return false;
        }
        let r_s2g_inv = R_S2G.conjugate();
        if self.skeleton_path != skeleton.path {
            let mut matched = 0usize;
            for (b, name) in vpk_skel.bone_names_lower.iter().enumerate() {
                let idx = skeleton.bone_by_lower.get(name).copied();
                self.flat_nodes[b + 1].skel_idx = idx;
                if idx.is_some() {
                    matched += 1;
                }
            }
            if vpk_skel.ag2_skeleton_ref.is_none() {
                let denom = bone_count.min(n).max(1);
                if matched < 4 || matched * 4 < denom * 3 {
                    for node in &mut self.flat_nodes[1..] {
                        node.skel_idx = None;
                    }
                    return false;
                }
            }
            // Precompute each bone's constant bind-frame axis offset between `.vnmskel_c`
            // and `.vmdl_c` so `node_globals[b + 1] * inverse_bind_matrix[b] == I` at bind pose.
            self.vpk_bind_rot_offsets.resize(bone_count, Quat::IDENTITY);
            if skeleton.reference_pose.len() == n {
                let ref_pose = Ag2Pose {
                    transforms: skeleton.reference_pose.clone(),
                    additive: false,
                };
                ref_pose.to_model_space(skeleton, &mut self.model_space_scratch);
                for b in 0..bone_count {
                    if let Some(k) = self.flat_nodes[b + 1].skel_idx {
                        let ag2_ref_rot =
                            (R_S2G * self.model_space_scratch[k].rot * r_s2g_inv).normalize();
                        let (_, vpk_bind_rot, _) =
                            vpk_skel.model_bind_matrices[b].to_scale_rotation_translation();
                        self.vpk_bind_rot_offsets[b] =
                            (ag2_ref_rot.conjugate() * vpk_bind_rot).normalize();
                    } else {
                        self.vpk_bind_rot_offsets[b] = Quat::IDENTITY;
                    }
                }
            }
            self.skeleton_path = skeleton.path.clone();
            self.last_applied_clock = None;
        }
        if self.direct_active
            && self.last_applied_clock.is_some_and(|c| (c - clock).abs() < 1e-6)
        {
            return true;
        }

        pose.to_model_space(skeleton, &mut self.model_space_scratch);
        self.node_globals.resize(bone_count + 1, Mat4::IDENTITY);
        self.node_globals[0] = Mat4::IDENTITY;

        // First populate all AG2-matched bones directly in `R_S2G` inch space.
        for i in 1..=bone_count {
            let node = self.flat_nodes[i];
            if let Some(skel_idx) = node.skel_idx {
                let m = self.model_space_scratch[skel_idx];
                let pos = R_S2G * m.pos;
                let offset = self
                    .vpk_bind_rot_offsets
                    .get(i - 1)
                    .copied()
                    .unwrap_or(Quat::IDENTITY);
                let rot = ((R_S2G * m.rot * r_s2g_inv) * offset).normalize();
                let s = if m.scale.is_finite() && m.scale > 1e-4 {
                    m.scale
                } else {
                    1.0
                };
                if pos.is_finite() && rot.is_finite() {
                    self.node_globals[i] =
                        Mat4::from_scale_rotation_translation(Vec3::splat(s), rot, pos);
                } else {
                    self.node_globals[i] = self.node_globals[node.parent_node] * node.bind_local;
                }
            } else if node.parent_node < i {
                self.node_globals[i] = self.node_globals[node.parent_node] * node.bind_local;
            }
        }
        // Second pass for any unbound secondary bones (fur/cloth/ears) whose parent appeared later.
        for i in 1..=bone_count {
            let node = self.flat_nodes[i];
            if node.skel_idx.is_none() {
                self.node_globals[i] = self.node_globals[node.parent_node] * node.bind_local;
            }
        }

        self.direct_active = true;
        self.last_direct_mode = true;
        self.last_applied_clock = Some(clock);
        self.pose_version = self.pose_version.wrapping_add(1).max(1);
        true
    }

    fn compute_gltf_globals(&mut self, pose: &Ag2Pose, skeleton: &Ag2Skeleton) -> bool {
        let n = skeleton.bone_names.len();
        if pose.transforms.len() != n {
            return false;
        }
        pose.to_model_space(skeleton, &mut self.model_space_scratch);

        // Convert every skeleton bone's model-space transform into glTF model space (meters, Y-up).
        // For bone 0 (`root_motion`), the GLB bind pose keeps identity rotation on `root_motion`
        // itself and bakes `R_VRF` into its children, so `root_motion` uses conjugated `R_VRF * q * R_VRF^-1`.
        self.gltf_global_scratch.resize(n, SourceTransform::default());
        let r_vrf_inv = R_VRF.conjugate();
        for i in 0..n {
            let m = self.model_space_scratch[i];
            let pos = (R_VRF * m.pos) * METERS_PER_INCH;
            let is_root = i == 0 && skeleton.parent_indices[0] == -1;
            let rot = if is_root {
                (R_VRF * m.rot * r_vrf_inv).normalize()
            } else {
                (R_VRF * m.rot).normalize()
            };
            self.gltf_global_scratch[i] = SourceTransform {
                pos,
                scale: m.scale,
                rot,
            };
        }
        true
    }

    /// Fast Grid-mode path: computes flat root-space bone matrices directly in memory without
    /// writing ~250 ECS `Transform` components or triggering Bevy `TransformPropagate`.
    pub(crate) fn apply_direct(
        &mut self,
        pose: &Ag2Pose,
        skeleton: &Ag2Skeleton,
        clock: f64,
        transforms: &mut Query<&mut Transform>,
    ) {
        if self.last_direct_mode
            && self.direct_active
            && self.last_applied_clock.is_some_and(|c| (c - clock).abs() < 1e-6)
        {
            return;
        }
        if !self.compute_gltf_globals(pose, skeleton) {
            return;
        }
        if !self.last_direct_mode
            && let Some(pose_root) = self.pose_root
            && let Ok(mut tf) = transforms.get_mut(pose_root)
        {
            tf.set_if_neq(Transform::IDENTITY);
        }

        // Compute flat root-space matrices for every node (bound bones + unbound cloth/attachments).
        self.node_globals.resize(self.flat_nodes.len(), Mat4::IDENTITY);
        if !self.node_globals.is_empty() {
            self.node_globals[0] = Mat4::IDENTITY;
        }
        for i in 1..self.flat_nodes.len() {
            let node = self.flat_nodes[i];
            if let Some(skel_idx) = node.skel_idx {
                let g = self.gltf_global_scratch[skel_idx];
                let s = if g.scale.is_finite() && g.scale > 1e-4 {
                    g.scale
                } else {
                    1.0
                };
                if g.pos.is_finite() && g.rot.is_finite() {
                    self.node_globals[i] =
                        Mat4::from_scale_rotation_translation(Vec3::splat(s), g.rot, g.pos);
                } else {
                    self.node_globals[i] = self.node_globals[node.parent_node] * node.bind_local;
                }
            } else {
                self.node_globals[i] = self.node_globals[node.parent_node] * node.bind_local;
            }
        }

        // Sync only the 4 diagnostic pose joints so benchmarks/tests see live bone motion.
        // When pruned, diag_joints are reparented directly under `root`, so write root-space `desired.rot`.
        for joint in &self.diag_joints {
            let desired = self.gltf_global_scratch[joint.skel_idx];
            let rot = if self.pruned {
                desired.rot
            } else if let Some(parent_idx) = joint.glb_parent_skel_idx {
                self.gltf_global_scratch[parent_idx]
                    .inverse()
                    .mul(desired)
                    .rot
            } else {
                desired.rot
            };
            if let Ok(mut tf) = transforms.get_mut(joint.entity)
                && rot.is_finite()
            {
                let mut next = *tf;
                next.rotation = rot;
                tf.set_if_neq(next);
            }
        }

        // Sync kept attachment sockets (soul bag / urn) directly from root-space bone matrices.
        for &(att_entity, node_idx) in &self.attachment_nodes {
            if let Some(&m) = self.node_globals.get(node_idx)
                && let Ok(mut tf) = transforms.get_mut(att_entity)
            {
                tf.set_if_neq(mat4_to_transform(m));
            }
        }

        self.direct_active = true;
        self.last_direct_mode = true;
        self.last_applied_clock = Some(clock);
        self.pose_version = self.pose_version.wrapping_add(1).max(1);
    }

    /// Full Focus-mode path: writes the evaluated AG2 pose into every GLB joint `Transform`
    /// so Bevy's standard PBR `SkinningPlugin` renders the focused hero identically.
    pub(crate) fn apply_ecs(
        &mut self,
        pose: &Ag2Pose,
        skeleton: &Ag2Skeleton,
        clock: f64,
        transforms: &mut Query<&mut Transform>,
    ) {
        if !self.last_direct_mode
            && self.last_applied_clock.is_some_and(|c| (c - clock).abs() < 1e-6)
        {
            return;
        }
        if let Some(pose_root) = self.pose_root
            && let Ok(mut tf) = transforms.get_mut(pose_root)
        {
            tf.translation = Vec3::ZERO;
            tf.rotation = Quat::IDENTITY;
            tf.scale = Vec3::ONE;
        }

        if !self.compute_gltf_globals(pose, skeleton) {
            return;
        }

        for joint in &self.joints {
            let desired = self.gltf_global_scratch[joint.skel_idx];
            let local = if let Some(parent_idx) = joint.glb_parent_skel_idx {
                self.gltf_global_scratch[parent_idx].inverse().mul(desired)
            } else {
                desired
            };
            if let Ok(mut tf) = transforms.get_mut(joint.entity) {
                let scale = if local.scale.is_finite() && local.scale > 1e-4 {
                    local.scale
                } else {
                    1.0
                };
                if local.pos.is_finite() && local.rot.is_finite() {
                    tf.translation = local.pos;
                    tf.rotation = local.rot;
                    tf.scale = Vec3::splat(scale);
                }
            }
        }

        self.direct_active = false;
        self.last_direct_mode = false;
        self.last_applied_clock = Some(clock);
    }
}

#[cfg(test)]
#[test]
#[ignore = "needs local VPK, demo and DM_AG2_WINDOW_DUMP; see tools/check-ag2-window.py"]
fn recorded_grid_ag2_window() -> anyhow::Result<()> {
    use super::Ag2Runtime;
    use crate::{
        TICKS_PER_SECOND, ingest,
        match_state::Timeline,
        perf::{PerformanceSettings, TileCadence},
    };
    use anyhow::Context as _;
    use std::{
        fs::File,
        io::{BufWriter, Write},
    };

    // One bound node per AG2 bone. The offline check adds GLB-only descendants and IBPs.
    fn binding(s: &Ag2Skeleton) -> Ag2RigBinding {
        let root = FlatNode {
            parent_node: 0,
            skel_idx: None,
            bind_local: Mat4::IDENTITY,
        };
        let mut flat_nodes = vec![root];
        for i in 0..s.bone_names.len() {
            flat_nodes.push(FlatNode {
                skel_idx: Some(i),
                ..root
            });
        }
        Ag2RigBinding {
            skeleton_path: s.path.clone(),
            joints: vec![],
            diag_joints: vec![],
            attachment_nodes: vec![],
            pose_root: None,
            flat_nodes,
            node_globals: vec![],
            muzzle_node: None,
            pruned: true,
            direct_active: true,
            pose_version: 1,
            last_applied_clock: None,
            last_direct_mode: true,
            model_space_scratch: vec![],
            gltf_global_scratch: vec![],
            vpk_bind_rot_offsets: vec![],
        }
    }

    const HEROES: [u32; 8] = [85, 12, 16, 27, 88, 67, 77, 19];
    let output = std::env::var_os("DM_AG2_WINDOW_DUMP")
        .context("Set DM_AG2_WINDOW_DUMP to a new file for tools/check-ag2-window.py")?;
    let path = crate::vpk::find_deadlock_root()?.join("game/citadel/replays/115804130.dem");
    let (frames, slots) = ingest::replay_cue_audit_window(&path, "3740:4232", Some(1))?;
    assert_eq!(slots, 0xff);
    assert!(frames.iter().map(|f| f.tick).eq(3740..=4232));
    let mut ag2 = Ag2Runtime::init();
    assert!(ag2.available());
    assert!(cfg!(target_endian = "little"));
    let mut out = BufWriter::new(File::create_new(output)?);
    let mut world = World::new();
    let mut query = world.query::<&mut Transform>();
    for (fps, cadence) in [
        (64, TileCadence::Full),
        (60, TileCadence::Low),
        (480, TileCadence::Low),
    ] {
        let mut perf = PerformanceSettings::new(Some(fps), cadence);
        let mut timeline = Timeline::new(frames.clone());
        ag2.slots = std::array::from_fn(|_| Default::default());
        let mut rigs: [Option<Ag2RigBinding>; 8] = std::array::from_fn(|_| None);
        let mut last = [f64::NEG_INFINITY; 8];
        let mut samples = [0; 8];
        let mut missing = [0; 8];
        let mut failed = [0; 8];

        while timeline.last_tick != Some(4232) {
            timeline.advance(
                (1. / f64::from(fps)).min((4232. - timeline.clock) / TICKS_PER_SECOND),
                true,
            );
            perf.advance_cadence(false);
            let tick = timeline.last_tick.unwrap();
            let clock = timeline.clock;
            let seconds = clock / TICKS_PER_SECOND;
            for (slot, hero) in HEROES.into_iter().enumerate() {
                let player = timeline.shown[slot].as_ref().unwrap();
                assert_eq!(player.hero, hero);
                assert!(player.alive() && !player.hidden);
                // Match animate's dirty group and due checks. Held poses need no duplicate dump.
                let dirty = perf.dirty_slot_mask() & (1 << slot) != 0;
                let due = (seconds - last[slot]).abs() >= perf.anim_min_step();
                if ag2.slot_pose(slot).is_some() && (!dirty || !due) {
                    continue;
                }
                if !ag2.update_slot(slot, &timeline) {
                    if player
                        .pose_recipe
                        .as_ref()
                        .is_some_and(|p| p.algorithm == 2 && p.version == 3)
                    {
                        failed[slot] += 1;
                    } else {
                        missing[slot] += 1;
                    }
                    continue;
                }
                last[slot] = seconds;
                let (pose, s) = ag2.slot_pose(slot).unwrap();
                let changed = rigs[slot].as_ref().is_none_or(|r| !r.matches_skeleton(s));
                if changed {
                    // Start a fresh matrix layout when a form change replaces the skeleton.
                    rigs[slot] = Some(binding(s));
                    writeln!(
                        out,
                        "{}",
                        serde_json::to_string(&(hero, &s.bone_names, &s.path))?
                    )?;
                }
                let rig = rigs[slot].as_mut().unwrap();
                assert_eq!(pose.transforms.len(), s.bone_names.len());
                rig.apply_direct(pose, s, clock, &mut query.query_mut(&mut world));
                assert_eq!(rig.last_applied_clock, Some(clock));
                for (i, g) in rig.gltf_global_scratch.iter().enumerate() {
                    let local = pose.transforms[i];
                    assert!(
                        local.pos.is_finite()
                            && local.rot.is_finite()
                            && local.scale.is_finite()
                            && g.pos.is_finite()
                            && g.rot.is_finite()
                            && g.scale.is_finite()
                            && rig.node_globals[i + 1].is_finite(),
                        "nonfinite fps={fps} hero={hero} tick={tick} bone={}",
                        s.bone_names[i]
                    );
                }
                writeln!(
                    out,
                    "{fps} {hero} {tick} {clock:.9} {}",
                    player.model_override.unwrap_or_default()
                )?;
                out.write_all(bytemuck::cast_slice(&rig.node_globals[1..]))?;
                samples[slot] += 1;
            }
        }
        out.flush()?;
        for (i, hero) in HEROES.into_iter().enumerate() {
            eprintln!(
                "AG2 fps={fps} hero={hero} poses={} no_recipe={} failed={}",
                samples[i], missing[i], failed[i]
            );
            assert!(samples[i] > 0, "no AG2 output: fps={fps} hero={hero}");
            if fps == 64 {
                assert_eq!(samples[i] + missing[i] + failed[i], 493);
            }
        }
    }
    Ok(())
}
