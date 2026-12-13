//! DM_MESH_AUDIT=1: first ready extraction per tick of a bounded Grid cue audit.
//! CPU replay of ATLAS_SKINNED, not GPU readback or a visibility claim.
use super::{Ag2DirectSkin, Ag2RigBinding, AtlasDrawRun, Director, SLOT_COUNT, SkinnedMesh};
use crate::{animation::Motion, app::BoundedDemo, director::Source, scene::warmup::SceneWarmup};
use bevy::{
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues as Attr},
    prelude::*,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

fn inspect(
    mesh: &Mesh,
    bones: &[Mat4],
    missing: &[usize],
    bind_count: usize,
) -> Result<Value, &'static str> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return Err("not_triangle_list");
    }
    let (Ok(Attr::Float32x3(pos)), Ok(Attr::Uint16x4(joints)), Ok(Attr::Float32x4(weights))) = (
        mesh.try_attribute(Mesh::ATTRIBUTE_POSITION),
        mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_INDEX),
        mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT),
    ) else {
        return Err("missing_cpu_skin_attributes");
    };
    if pos.len() != joints.len() || pos.len() != weights.len() || pos.is_empty() {
        return Err("invalid_attribute_lengths");
    }
    let indices = mesh
        .try_indices_option()
        .map_err(|_| "missing_cpu_indices")?;
    let count = indices.map_or(pos.len(), Indices::len);
    let at = |i: usize| match indices {
        Some(Indices::U16(ix)) => usize::from(ix[i]),
        Some(Indices::U32(ix)) => ix[i] as usize,
        None => i,
    };

    let (mut bad_weights, mut bad_joints, mut weighted_missing, mut weighted_no_bind) =
        (0usize, 0usize, 0usize, 0usize);
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    let mut points = Vec::with_capacity(pos.len());
    for i in 0..pos.len() {
        let w = weights[i];
        if w.iter().any(|v| !(0.0..=1.0).contains(v)) || (w.iter().sum::<f32>() - 1.0).abs() > 1e-4
        {
            bad_weights += 1;
        }
        let mut matrix = Mat4::ZERO;
        for (j, weight) in joints[i].map(usize::from).into_iter().zip(w) {
            if weight != 0.0 {
                weighted_missing += usize::from(missing.contains(&j));
                weighted_no_bind += usize::from(j >= bind_count);
            }
            if let Some(bone) = bones.get(j) {
                matrix += *bone * weight;
            } else {
                // A cross-palette read has no valid local result; don't clamp or renormalize it.
                bad_joints += 1;
                matrix = Mat4::NAN;
            }
        }
        let p = (matrix * Vec3::from_array(pos[i]).extend(1.0)).truncate();
        if p.is_finite() {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        points.push(p);
    }

    let mut bad_indices = count % 3;
    let mut valid = 0;
    let mut longest = -1.0;
    let mut edge = None;
    for tri in 0..count / 3 {
        let [a, b, c] = [0, 1, 2].map(|k| at(3 * tri + k));
        let bad = [a, b, c].into_iter().filter(|&i| i >= points.len()).count();
        bad_indices += bad;
        if bad != 0 || ![a, b, c].into_iter().all(|i| points[i].is_finite()) {
            continue;
        }
        valid += 1;
        for (x, y) in [(a, b), (b, c), (c, a)] {
            let d2 = points[x].distance_squared(points[y]);
            if d2 > longest {
                longest = d2;
                edge = Some((tri, x, y));
            }
        }
    }
    Ok(json!({
        "vertices": pos.len(), "triangles": count / 3, "valid_triangles": valid,
        "bad_indices": bad_indices, "bad_weights": bad_weights, "bad_joints": bad_joints,
        "weighted_missing": weighted_missing, "weighted_no_bind": weighted_no_bind,
        "nonfinite_bones": bones.iter().filter(|m| !m.is_finite()).count(),
        "nonfinite_vertices": points.iter().filter(|p| !p.is_finite()).count(),
        "center": ((lo+hi)*0.5).to_array(), "spread": (hi-lo).to_array(),
        "max_edge": edge.map(|_| longest.sqrt()),
        "edge": edge.map(|(tri,x,y)| json!({
            "triangle":tri, "vertices":[x,y], "points":[points[x].to_array(),points[y].to_array()],
            "joints":[joints[x],joints[y]], "weights":[weights[x],weights[y]]
        }))
    }))
}

pub(super) struct Frame {
    tick: i32,
    parts: Vec<Part>,
}

struct Part {
    instance: AtomicI32,
    draws: [AtomicI32; SLOT_COUNT],
}

impl Frame {
    pub(super) fn begin(
        world: &World,
        director: &Director,
        last: &mut Option<i32>,
    ) -> Option<Self> {
        static ENABLED: std::sync::LazyLock<bool> =
            std::sync::LazyLock::new(|| std::env::var("DM_MESH_AUDIT").as_deref() == Ok("1"));
        if !*ENABLED || director.timeline.source != Source::Demo {
            return None;
        }
        let audit = world.get_resource::<BoundedDemo>()?.cue_audit.as_ref()?;
        let tick = director.timeline.last_tick?;
        if audit.focus_slot.is_some()
            || !world.get_resource::<SceneWarmup>()?.capture_ready(director)
            || last.is_some_and(|prev| prev >= tick)
        {
            return None;
        }
        *last = Some(tick);
        Some(Self {
            tick,
            parts: Vec::new(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &mut self,
        world: &World,
        director: &Director,
        entity: Entity,
        mesh: AssetId<Mesh>,
        direct: bool,
        base: u32,
        bones: &[Mat4],
        binds: usize,
    ) {
        let skin = world.get::<SkinnedMesh>(entity);
        let mapping = world.get::<Ag2DirectSkin>(entity);
        let root = mapping.map(|d| d.root).or_else(|| {
            std::iter::successors(Some(entity), |&e| {
                world.get::<ChildOf>(e).map(ChildOf::parent)
            })
            .find(|&e| world.get::<Motion>(e).is_some())
        });
        let binding = root.and_then(|e| world.get::<Ag2RigBinding>(e));
        let motion = root.and_then(|e| world.get::<Motion>(e));
        let slot = motion.map(|m| m.ag2_slot);
        let player = slot.and_then(|s| director.timeline.shown.get(s)?.as_ref());
        // Count only actual identity fallbacks, not unresolved nodes rescued by an ECS joint.
        let missing: Vec<_> = (0..bones.len())
            .filter(|&j| {
                let mapped = direct
                    && mapping
                        .and_then(|d| *d.joint_nodes.get(j)?)
                        .is_some_and(|i| binding.is_some_and(|b| i < b.node_globals.len()));
                !mapped
                    && skin
                        .and_then(|s| s.joints.get(j))
                        .and_then(|&e| world.get::<GlobalTransform>(e))
                        .is_none()
            })
            .collect();
        let stats = world
            .resource::<Assets<Mesh>>()
            .get(mesh)
            .ok_or("missing_cpu_mesh")
            .and_then(|m| inspect(m, bones, &missing, binds))
            .unwrap_or_else(|error| json!({"error":error}));
        eprintln!(
            "[DM_MESH_AUDIT] {}",
            json!({
                "tick":self.tick, "clock":director.timeline.clock, "part":self.parts.len(),
                "mesh":format!("{mesh:?}"), "entity":format!("{entity:?}"), "root":root.map(|e| format!("{e:?}")),
                "slot":slot.map(|s| s+1), "hero":player.map(|p| p.hero),
                "shown_graph":player.and_then(|p| p.pose_recipe.as_ref()).map(|r| r.graph_id),
                "ag2":motion.map(|m| m.ag2_driven), "pruned":binding.map(|b| b.pruned),
                "mode":if direct {"direct"} else {"ecs"}, "base":base, "bones":bones.len(),
                "binds":binds, "missing":missing, "stats":stats
            })
        );
        self.parts.push(Part {
            instance: AtomicI32::new(-1),
            draws: std::array::from_fn(|_| AtomicI32::new(-1)),
        });
    }

    pub(super) fn prepare(&self, item: usize, instance: u32) {
        // Skinned items are the prefix of GridAtlasExtract::items, in extraction order.
        if let Some(part) = self.parts.get(item) {
            part.instance.store(instance as i32, Relaxed);
        }
    }

    pub(super) fn draw(&self, slot: usize, run: &AtlasDrawRun, indices: &[u32]) {
        for draw in run.first_draw..run.first_draw + run.draw_count {
            if let Some(&instance) = indices.get(draw as usize)
                && (instance as usize) < self.parts.len()
                && let Some(part) = self
                    .parts
                    .iter()
                    .find(|p| p.instance.load(Relaxed) == instance as i32)
            {
                part.draws[slot].store(draw as i32, Relaxed);
            }
        }
    }

    pub(super) fn finish(&self, encoded: bool, mask: u16) {
        let parts: Vec<_> = self
            .parts
            .iter()
            .map(|p| {
                let draws = p.draws.each_ref().map(|d| d.load(Relaxed));
                json!({"instance":p.instance.load(Relaxed), "draws":draws})
            })
            .collect();
        eprintln!(
            "[DM_MESH_DRAW] {}",
            json!({
                "tick":self.tick, "post_encoded":encoded, "effective_mask":mask, "parts":parts
            })
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::RenderAssetUsages;

    fn triangle() -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            Attr::Uint16x4(vec![[0; 4], [0; 4], [0, 1, 0, 0]]),
        );
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_JOINT_WEIGHT,
            vec![[1., 0., 0., 0.], [1., 0., 0., 0.], [0.5, 0.5, 0., 0.]],
        );
        mesh.insert_indices(Indices::U16(vec![2, 0, 1]));
        mesh
    }

    #[test]
    fn post_skin_edges_stay_within_scaled_bind_span() {
        use crate::animation::ag2::{
            archive::{Ag2Skeleton, SourceTransform},
            eval::Ag2Pose,
        };

        // Allow a whole bind span of relative motion, even on coincident seams.
        // Actor scale is external, never inferred from a potentially corrupt palette.
        let bind_span = 2.0;
        let fits =
            |rest: f32, posed: f32, actor_scale: f32| posed <= actor_scale * (rest + bind_span);
        let probe = |rest: f32, actor_scale: f32, tip: Mat4| {
            let mut mesh = triangle();
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![[0.; 3], [0.5 * rest, 0.125 * rest, 0.], [rest, 0., 0.]],
            );
            let actor = Mat4::from_scale_rotation_translation(
                Vec3::splat(actor_scale),
                Quat::from_rotation_z(0.7),
                Vec3::X * 100.,
            );
            let stats = inspect(&mesh, &[actor, actor * tip], &[], 2).unwrap();
            for key in [
                "bad_indices",
                "bad_joints",
                "bad_weights",
                "nonfinite_bones",
                "nonfinite_vertices",
            ] {
                assert_eq!(stats[key], 0, "{key}: {stats}");
            }
            // The longest edge runs from the 50/50 vertex to the origin in this fixture.
            assert_eq!(stats["edge"]["vertices"], json!([2, 0]));
            let posed = stats["max_edge"].as_f64().unwrap() as f32;
            fits(rest, posed, actor_scale)
        };

        for (actor, tip) in [(1., 1.), (1., 0.5), (3., 3.)] {
            assert!(probe(1.5, actor, Mat4::from_scale(Vec3::splat(tip))));
        }
        for seam in [0., 1e-8] {
            assert!(probe(seam, 1., Mat4::from_translation(Vec3::X * 0.1)));
            assert!(!probe(seam, 1., Mat4::from_translation(Vec3::X * 20.)));
        }

        // At t3740, one/two absolute layers added as deltas doubled/tripled each local scale.
        let rig = Ag2Skeleton {
            path: String::new(),
            bone_names: vec![String::new(); 16],
            parent_indices: (-1..15).collect(),
            reference_pose: vec![SourceTransform::default(); 16],
            masks: vec![],
            bone_by_lower: Default::default(),
        };
        for (local, rest, recorded) in [(2., 0.19514, 9659.163), (3., 0.06188, 31060.781)] {
            // Measured sleeve (t3778) and scarf (t3918) edges, in metres.
            assert!(!fits(rest, recorded, 1.));
            let mut pose = Ag2Pose::from_reference(&rig);
            let mut model = Vec::new();
            for bone in &mut pose.transforms {
                bone.scale = local;
            }
            pose.to_model_space(&rig, &mut model);
            let tip = Mat4::from_scale(Vec3::splat(model[15].scale));
            assert!(!probe(rest, 1., tip));
        }
    }

    #[test]
    fn weighted_missing_joint_stretches_an_otherwise_normal_triangle() {
        let mut mesh = triangle();
        let root = Mat4::from_translation(Vec3::X * 100.);
        let ok = inspect(&mesh, &[root, root], &[], 2).unwrap();
        assert_eq!(ok["weighted_missing"], 0);
        assert_eq!(ok["max_edge"], json!(2.0_f32.sqrt()));
        let lost = inspect(&mesh, &[root, Mat4::IDENTITY], &[1], 2).unwrap();
        assert_eq!(lost["weighted_missing"], 1);
        assert_eq!(lost["bad_weights"], 0);
        assert_eq!(lost["max_edge"], json!(2602.0_f32.sqrt()));
        assert_eq!(lost["spread"], json!([51., 1., 0.]));
        let short = inspect(&mesh, &[root], &[], 1).unwrap();
        assert_eq!(short["bad_joints"], 1);
        assert!(short["max_edge"].is_null());
        mesh.insert_indices(Indices::U32(vec![0, 1, 3]));
        assert_eq!(
            inspect(&mesh, &[root, root], &[], 2).unwrap()["bad_indices"],
            1
        );
    }
}
