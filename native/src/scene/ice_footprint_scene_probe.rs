//! Headless test-only measured physical footprint; no native render/physics claim.
use crate::spatial::world as source_to_scene;
use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
struct Moment {
    tick: i32,
    net_tick: u32,
    now: f32,
}

#[derive(Deserialize)]
struct MeasuredPanel {
    source_id: String,
    server_build: u32,
    index: i32,
    serial: u32,
    start: f32,
    end: f32,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    before: Moment,
    active: Moment,
    expired: Moment,
}

#[derive(Clone, Copy)]
struct ReceiptKey<'a> {
    source_id: &'a str,
    server_build: u32,
    lifetime: (i32, u32),
}

fn independent_windows(a: ReceiptKey<'_>, b: ReceiptKey<'_>) -> bool {
    let a_id = a.source_id.trim();
    let b_id = b.source_id.trim();
    !a_id.is_empty() && !b_id.is_empty() && !a_id.eq_ignore_ascii_case(b_id)
        && a.server_build != 0 && b.server_build != 0 && a.server_build != b.server_build
        && a.lifetime != b.lifetime
}

#[test]
fn ice_footprint_receipt_rejects_duplicate_windows() {
    let original = ReceiptKey {
        source_id: "one.dem", server_build: 10, lifetime: (42, 3),
    };
    assert!(!independent_windows(original, original));
    let renamed_duplicate = ReceiptKey {
        source_id: "two.dem", server_build: 11, ..original
    };
    assert!(!independent_windows(original, renamed_duplicate));
}

#[derive(Clone, Copy)]
struct View {
    lifetime: (i32, u32),
    snapshot_tick: i32,
    clock: Option<Moment>,
    alive_in_sample: bool,
}

impl MeasuredPanel {
    fn receipt_key(&self) -> ReceiptKey<'_> {
        ReceiptKey {
            source_id: &self.source_id, server_build: self.server_build,
            lifetime: (self.index, self.serial),
        }
    }

    fn view(&self, moment: Moment) -> View {
        View { lifetime: (self.index, self.serial), snapshot_tick: moment.tick,
            clock: Some(moment), alive_in_sample: true }
    }

    fn cpu_mesh(&self, view: View) -> Option<Mesh> {
        let clock = view.clock?;
        if clock.tick != view.snapshot_tick || view.lifetime != (self.index, self.serial)
            || !view.alive_in_sample || ![clock.now, self.start, self.end].into_iter().all(f32::is_finite)
            || !(self.start <= clock.now && clock.now < self.end) || self.triangles.is_empty()
        {
            return None;
        }
        let points: Vec<_> = self.vertices.iter().copied().map(source_to_scene).collect();
        if points.iter().any(|p| !p.is_finite()) { return None; }
        for &[a, b, c] in &self.triangles {
            let a = *points.get(a as usize)?;
            let b = *points.get(b as usize)?;
            let c = *points.get(c as usize)?;
            let cross = (b - a).cross(c - a);
            if !cross.is_finite() || cross.y == 0. { return None; }
        }
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::MAIN_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, points.into_iter().map(|p| p.to_array()).collect::<Vec<_>>());
        mesh.insert_indices(Indices::U32(self.triangles.iter().flatten().copied().collect()));
        // Deliberately never synthesize author normals, UVs, template, or material.
        Some(mesh)
    }
}

#[derive(Component)]
struct AuditFootprint;

fn sync_audit_entity(scene: &mut World, last: &mut Option<(Entity, Handle<Mesh>)>, panel: &MeasuredPanel, view: View) {
    if let Some((entity, mesh)) = last.take() {
        scene.despawn(entity);
        scene.resource_mut::<Assets<Mesh>>().remove(mesh.id());
    }
    if let Some(mesh) = panel.cpu_mesh(view) {
        let mesh = scene.resource_mut::<Assets<Mesh>>().add(mesh);
        let entity = scene.spawn((AuditFootprint, Mesh3d(mesh.clone()), Visibility::Inherited)).id();
        *last = Some((entity, mesh));
    }
}

fn audit_count(scene: &mut World) -> usize {
    scene.query::<&AuditFootprint>().iter(scene).count()
}

#[test]
#[ignore = "P13 exact numeric positive pair exported outside repo; headless CPU mesh receipt, no viewer"]
fn mounted_ice_footprint_enters_and_leaves_test_scene_only_inside_verified_interval() {
    let path = std::env::var("DM_ICE_PATH_CPU_FOOTPRINT_FIXTURE").expect("explicit replay receipt");
    let input = std::fs::read(path).expect("read exact two-window numeric receipt");
    let rows: Vec<MeasuredPanel> = serde_json::from_slice(&input).expect("parse numeric receipt");
    let [first, second] = rows.as_slice() else {
        panic!("expected exactly two replay-window receipts");
    };
    assert!(
        independent_windows(first.receipt_key(), second.receipt_key()),
        "expected distinct replay IDs, server builds, and full (index, serial) lifetimes"
    );
    for row in rows {
        assert!(row.before.net_tick < row.active.net_tick && row.active.net_tick < row.expired.net_tick);
        let mut scene = World::new();
        scene.init_resource::<Assets<Mesh>>();
        let mut last = None;
        let active = row.view(row.active);
        for rejected in [
            row.view(row.before),
            View { clock: None, ..active },
            View { snapshot_tick: active.snapshot_tick + 1, ..active },
            View { lifetime: (row.index, row.serial ^ 1), ..active },
            View { alive_in_sample: false, ..active },
        ] {
            sync_audit_entity(&mut scene, &mut last, &row, rejected);
            assert_eq!(audit_count(&mut scene), 0);
        }
        sync_audit_entity(&mut scene, &mut last, &row, active);
        assert_eq!(audit_count(&mut scene), 1);
        let (entity, handle) = last.as_ref().unwrap();
        assert_eq!(scene.get::<Visibility>(*entity), Some(&Visibility::Inherited));
        {
            let mesh = scene.resource::<Assets<Mesh>>().get(handle).unwrap();
            let Some(VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
                panic!("expired or malformed CPU positions");
            };
            assert_eq!(positions.len(), row.vertices.len());
            assert!(positions.iter().zip(&row.vertices).all(|(&scene_pos, &source)| scene_pos == source_to_scene(source).to_array()));
            assert_eq!(mesh.indices().unwrap().len(), row.triangles.len() * 3);
            assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_none());
        }
        sync_audit_entity(&mut scene, &mut last, &row, View { alive_in_sample: false, ..active });
        assert_eq!(audit_count(&mut scene), 0, "an earlier retirement must hide a previously admitted footprint");
        assert_eq!(scene.resource::<Assets<Mesh>>().len(), 0);
        // Independent same data control: the entity remains present across expiry,
        // as in modern P13. The deadline must revoke it anyway.
        sync_audit_entity(&mut scene, &mut last, &row, active);
        assert_eq!(audit_count(&mut scene), 1);
        sync_audit_entity(&mut scene, &mut last, &row, row.view(row.expired));
        assert_eq!(audit_count(&mut scene), 0);
        assert_eq!(scene.resource::<Assets<Mesh>>().len(), 0);
    }
}
