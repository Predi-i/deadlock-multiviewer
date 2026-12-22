//! CPU checks for the real loader worker, not a game or render-device test.
use super::*;
use std::time::{Duration, Instant};

const MODEL: &str = "models/heroes_staging/chrono/chrono_projectile_fx_model.vmdl";
const MISSING: &str = "models/diagnostic_invalid_deliberate_99999.vmdl";
const WAIT: Duration = Duration::from_secs(25);

fn assert_floats(a: &[f32], b: &[f32]) {
    assert_eq!(a.len(), b.len());
    assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()));
}
fn assert_optional_floats(a: Option<&[f32]>, b: Option<&[f32]>) {
    match (a, b) {
        (Some(a), Some(b)) => assert_floats(a, b),
        (None, None) => {}
        _ => panic!("optional float buffer presence changed"),
    }
}

fn assert_payload(a: &RenderModel, b: &RenderModel) {
    assert_eq!(a.default_mesh_group_mask, b.default_mesh_group_mask);
    assert_eq!(a.primitives.len(), b.primitives.len());
    assert_eq!(a.materials.len(), b.materials.len());
    assert!(!a.primitives.is_empty());
    assert!(!a.materials.is_empty());
    for (a, b) in a.primitives.iter().zip(&b.primitives) {
        assert_floats(&a.positions, &b.positions);
        assert_optional_floats(a.normals.as_deref(), b.normals.as_deref());
        assert_optional_floats(a.texcoords.as_deref(), b.texcoords.as_deref());
        assert_optional_floats(a.weights.as_deref(), b.weights.as_deref());
        assert_eq!(a.joints, b.joints);
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.material, b.material);
        assert_eq!(a.mesh_group_mask, b.mesh_group_mask);
    }
    for (a, b) in a.materials.iter().zip(&b.materials) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.base_color_png, b.base_color_png);
        assert_eq!(a.normal_png, b.normal_png);
        assert_eq!(a.orm_png, b.orm_png);
        assert_eq!(a.emissive_png, b.emissive_png);
        assert_floats(&a.base_color_factor, &b.base_color_factor);
        assert_eq!(a.alpha_cutoff.to_bits(), b.alpha_cutoff.to_bits());
        assert_optional_floats(
            a.emissive_factor.as_ref().map(|x| &x[..]),
            b.emissive_factor.as_ref().map(|x| &x[..]),
        );
        assert_eq!(
            std::mem::discriminant(&a.alpha_mode),
            std::mem::discriminant(&b.alpha_mode),
        );
    }
    match (&a.skeleton, &b.skeleton) {
        (Some(a), Some(b)) => {
            assert_eq!(a.bones.len(), b.bones.len());
            assert_eq!(a.inverse_bind_matrices.len(), b.inverse_bind_matrices.len());
            for (a, b) in a.bones.iter().zip(&b.bones) {
                assert_eq!((&a.name, a.parent, a.flags), (&b.name, b.parent, b.flags));
                assert_floats(&a.bind_pos, &b.bind_pos);
                assert_floats(&a.bind_rot, &b.bind_rot);
                assert_floats(&a.bind_scale, &b.bind_scale);
                assert_floats(&a.local_bind_matrix, &b.local_bind_matrix);
                assert_floats(&a.model_bind_matrix, &b.model_bind_matrix);
            }
            for (a, b) in a.inverse_bind_matrices.iter().zip(&b.inverse_bind_matrices) {
                assert_floats(a, b);
            }
        }
        (None, None) => {}
        _ => panic!("model skeleton presence changed"),
    }
}

fn assert_installed_mesh(a: &Mesh, b: &Mesh) {
    assert_eq!(a.primitive_topology(), b.primitive_topology());
    let a_indices = a.indices().expect("control indices");
    let b_indices = b.indices().expect("worker indices");
    assert!(a_indices.len() > 0 && a_indices.iter().eq(b_indices.iter()));
    for attr in [
        Mesh::ATTRIBUTE_POSITION,
        Mesh::ATTRIBUTE_NORMAL,
        Mesh::ATTRIBUTE_UV_0,
    ] {
        match (a.attribute(attr), b.attribute(attr)) {
            (
                Some(VertexAttributeValues::Float32x2(a)),
                Some(VertexAttributeValues::Float32x2(b)),
            ) => {
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b) {
                    assert_floats(a, b);
                }
            }
            (
                Some(VertexAttributeValues::Float32x3(a)),
                Some(VertexAttributeValues::Float32x3(b)),
            ) => {
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(b) {
                    assert_floats(a, b);
                }
            }
            _ => panic!("unexpected installed model attribute {attr:?}"),
        }
    }
}

fn assert_installed_texture(a: Option<&Image>, b: Option<&Image>) {
    match (a, b) {
        (Some(a), Some(b)) => {
            assert_eq!(a.texture_descriptor.size, b.texture_descriptor.size);
            assert_eq!(a.texture_descriptor.format, b.texture_descriptor.format);
            assert!(a.data.is_some(), "control texture must have CPU texels");
            assert_eq!(a.data, b.data);
        }
        (None, None) => {}
        _ => panic!("installed texture presence changed"),
    }
}

#[test]
#[ignore = "mounted, unchanged Deadlock VPKs; local CPU worker only"]
fn cold_worker_model_matches_reopen_and_installs() {
    let pak = crate::vpk::pak01_path().expect("installed citadel VPK");
    let stamp = || {
        let stat = std::fs::metadata(&pak).expect("citadel directory VPK metadata");
        (stat.len(), stat.modified().expect("citadel timestamp"))
    };
    let before = stamp();
    let control = source2_model::decode_model_render_model(&pak, &format!("{MODEL}_c"))
        .expect("legacy reopening path decodes the control model");
    let missing_control = source2_model::decode_model_render_model(&pak, &format!("{MISSING}_c"))
        .expect_err("missing control must not resolve");

    assert!(matches!(
        &missing_control,
        source2_model::Source2Error::EntryNotFound(_)
    ));

    let mut engine = NativeParticleEngine::default();
    let mounted = engine.archive.as_ref().expect("normal particle archive");
    let missing_mounted = mounted
        .decode_model(MISSING)
        .expect_err("missing mounted model");
    assert_eq!(
        missing_control.to_string(),
        missing_mounted.root_cause().to_string(),
    );

    // Inspect an independent real worker response without transforming the payload.
    let probe = ParticleAsyncWorker::spawn(mounted.clone_for_worker());
    probe.tx.send(AsyncLoadReq::Model(MODEL.into())).unwrap();
    probe.tx.send(AsyncLoadReq::Model(MISSING.into())).unwrap();
    {
        let inbox = probe.rx.lock().unwrap();
        let AsyncLoadResp::Model {
            path,
            decoded: Some((model, scale)),
        } = inbox
            .recv_timeout(WAIT)
            .expect("cold model worker response")
        else {
            panic!("expected successful model response");
        };
        assert_eq!(path, MODEL);
        assert_eq!(scale.to_bits(), 1.0f32.to_bits());
        assert_payload(&control, &model);
        let AsyncLoadResp::Model {
            path,
            decoded: None,
        } = inbox
            .recv_timeout(WAIT)
            .expect("missing model worker response")
        else {
            panic!("expected missing-model response");
        };
        assert_eq!(path, MISSING);
    }
    drop(probe);

    // Independent production queue/drain path: let the real response install the meshes.
    assert!(engine.model_meshes.is_empty());
    assert!(engine.queue_async_model(MODEL));
    assert!(
        !engine.queue_async_model(MODEL),
        "one in-flight request per path"
    );
    assert!(engine.queue_async_model(MISSING));

    let mut control_meshes = Assets::<Mesh>::default();
    let mut control_images = Assets::<Image>::default();
    let control_parts = NativeParticleEngine::build_model_mesh_parts(
        &control,
        1.0,
        &mut control_meshes,
        &mut control_images,
    )
    .expect("control installs model parts");
    let mut meshes = Assets::<Mesh>::default();
    let mut images = Assets::<Image>::default();
    let deadline = Instant::now() + WAIT;
    while !engine.pending_models.is_empty() {
        engine.drain_async_responses(&mut meshes, &mut images);
        assert!(
            Instant::now() < deadline,
            "timed out draining cold worker results"
        );
        if !engine.pending_models.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let parts = engine.model_meshes[MODEL]
        .as_ref()
        .expect("worker installed parts");
    assert_eq!(control_parts.len(), parts.len());
    assert!(engine.model_meshes[MISSING].is_none());
    for (a, b) in control_parts.iter().zip(parts) {
        assert_installed_mesh(
            control_meshes.get(&a.mesh).unwrap(),
            meshes.get(&b.mesh).unwrap(),
        );
        assert_floats(&a.base_color_factor, &b.base_color_factor);
        assert_eq!(a.is_blend, b.is_blend);
        assert_eq!(a.is_mask.map(f32::to_bits), b.is_mask.map(f32::to_bits));
        assert_installed_texture(
            a.base_tex.as_ref().and_then(|h| control_images.get(h)),
            b.base_tex.as_ref().and_then(|h| images.get(h)),
        );
    }
    assert_eq!(
        stamp(),
        before,
        "the installed VPK index changed during the test"
    );
}
