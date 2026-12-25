pub(crate) mod actors;
mod carried_souls;
pub(crate) mod effects;
mod grid_objectives;
pub(crate) mod hero_bounds;
pub(crate) mod map;
pub(crate) mod objectives;
pub(crate) mod particle_material;
pub(crate) mod pickup_visuals;
mod pickups;
mod rift;
mod urn;
pub(crate) mod vpk_model_cache;
pub(crate) mod warmup;
pub(crate) mod world_props;

use crate::director::Director;
use bevy::{
    asset::{AssetEvent, RenderAssetUsages},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages},
};

const GRID_MAX_TEX_DIM: u32 = 128;
const GRID_SIMPLIFY_MIN_TRIS: usize = 3_000;
const GRID_SIMPLIFY_FLOOR_TRIS: usize = 1_500;

const AMBER: Color = Color::srgb_u8(240, 178, 100);
const BLUE: Color = Color::srgb_u8(144, 178, 226);

#[derive(Resource)]
pub(crate) struct TeamGlow {
    amber: Handle<StandardMaterial>,
    blue: Handle<StandardMaterial>,
}

pub(crate) fn register(app: &mut App) {
    app.init_resource::<crate::ziplines::Tracks>()
        .init_resource::<map::MidtownReady>()
        .add_systems(Startup, setup)
        .add_systems(Update, map::poll_async_map.before(crate::director::read_feed))
        .add_systems(
            PostUpdate,
            (shrink_grid_textures, shrink_grid_meshes).after(bevy::asset::AssetEventSystems),
        );
    actors::health::register(app);
    hero_bounds::register(app);
    crate::particles::register(app);
    pickup_visuals::register(app);
    carried_souls::register(app);
    pickups::register(app);
    rift::register(app);
    urn::register(app);
    world_props::register(app);
    particle_material::register(app);
}

/// In Grid mode (`384x240`..`512x320` tiles), downscale any newly loaded uncompressed 2D RGBA8
/// texture larger than 128px (Patrons 1024px, world-models 512px, rangefinder 2048px, VPK models)
/// before GPU upload and mark it `RENDER_WORLD`-only so CPU RAM is also reclaimed.
///
/// CRITICAL: Inspects every asset through immutable `images.get(id)` first and only calls
/// `images.get_mut(id)` when a texture actually needs downscaling. Calling `get_mut` on skipped
/// `RENDER_WORLD` textures (such as `albedo-0/1/2` BC7 arrays) emits a spurious
/// `AssetEvent::Modified` after Bevy has already moved out `img.data`, replacing their GPU
/// textures with uninitialized black zero textures and causing an infinite re-upload loop.
fn shrink_grid_textures(
    director: Res<Director>,
    font_atlases: Option<Res<bevy::text::FontAtlasSet>>,
    mut events: MessageReader<AssetEvent<Image>>,
    mut images: ResMut<Assets<Image>>,
) {
    if director.focus {
        events.clear();
        return;
    }
    for ev in events.read() {
        let AssetEvent::Added { id } = *ev else {
            continue;
        };
        if font_atlases
            .as_ref()
            .is_some_and(|set| set.values().any(|list| list.iter().any(|a| a.texture.id() == id)))
        {
            continue;
        }
        let resized = {
            let Some(img) = images.get(id) else {
                continue;
            };
            if img
                .texture_descriptor
                .usage
                .contains(TextureUsages::RENDER_ATTACHMENT)
                || img.texture_descriptor.dimension != TextureDimension::D2
                || img.texture_descriptor.size.depth_or_array_layers != 1
                || img.texture_descriptor.mip_level_count != 1
                || !matches!(
                    img.texture_descriptor.format,
                    TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm
                )
            {
                continue;
            }
            let w = img.texture_descriptor.size.width;
            let h = img.texture_descriptor.size.height;
            if w.max(h) <= GRID_MAX_TEX_DIM {
                continue;
            }
            let Some(raw) = img.data.as_ref() else {
                continue;
            };
            if raw.len() != (w as usize) * (h as usize) * 4 {
                continue;
            }
            let (nw, nh) = if w >= h {
                let nw = GRID_MAX_TEX_DIM;
                let nh = ((h as u64 * u64::from(nw)) / u64::from(w)).max(1) as u32;
                (nw, nh)
            } else {
                let nh = GRID_MAX_TEX_DIM;
                let nw = ((w as u64 * u64::from(nh)) / u64::from(h)).max(1) as u32;
                (nw, nh)
            };
            let Some(buf) = image::RgbaImage::from_raw(w, h, raw.clone()) else {
                continue;
            };
            let out = image::imageops::resize(
                &buf,
                nw,
                nh,
                image::imageops::FilterType::Triangle,
            );
            (nw, nh, out.into_raw())
        };
        if let Some(img) = images.get_mut_untracked(id) {
            img.texture_descriptor.size = Extent3d {
                width: resized.0,
                height: resized.1,
                depth_or_array_layers: 1,
            };
            img.data = Some(resized.2);
            img.asset_usage = RenderAssetUsages::RENDER_WORLD;
        }
    }
}

fn remap_attribute_values(values: &mut VertexAttributeValues, keep: &[usize]) {
    macro_rules! remap {
        ($vec:expr) => {{
            let mut next = Vec::with_capacity(keep.len());
            for &i in keep {
                next.push($vec[i]);
            }
            *$vec = next;
        }};
    }
    match values {
        VertexAttributeValues::Float32(v) => remap!(v),
        VertexAttributeValues::Sint32(v) => remap!(v),
        VertexAttributeValues::Uint32(v) => remap!(v),
        VertexAttributeValues::Float32x2(v) => remap!(v),
        VertexAttributeValues::Sint32x2(v) => remap!(v),
        VertexAttributeValues::Uint32x2(v) => remap!(v),
        VertexAttributeValues::Float32x3(v) => remap!(v),
        VertexAttributeValues::Sint32x3(v) => remap!(v),
        VertexAttributeValues::Uint32x3(v) => remap!(v),
        VertexAttributeValues::Float32x4(v) => remap!(v),
        VertexAttributeValues::Sint32x4(v) => remap!(v),
        VertexAttributeValues::Uint32x4(v) => remap!(v),
        VertexAttributeValues::Sint16x2(v) => remap!(v),
        VertexAttributeValues::Snorm16x2(v) => remap!(v),
        VertexAttributeValues::Uint16x2(v) => remap!(v),
        VertexAttributeValues::Unorm16x2(v) => remap!(v),
        VertexAttributeValues::Sint16x4(v) => remap!(v),
        VertexAttributeValues::Snorm16x4(v) => remap!(v),
        VertexAttributeValues::Uint16x4(v) => remap!(v),
        VertexAttributeValues::Unorm16x4(v) => remap!(v),
        VertexAttributeValues::Sint8x2(v) => remap!(v),
        VertexAttributeValues::Snorm8x2(v) => remap!(v),
        VertexAttributeValues::Uint8x2(v) => remap!(v),
        VertexAttributeValues::Unorm8x2(v) => remap!(v),
        VertexAttributeValues::Sint8x4(v) => remap!(v),
        VertexAttributeValues::Snorm8x4(v) => remap!(v),
        VertexAttributeValues::Uint8x4(v) => remap!(v),
        VertexAttributeValues::Unorm8x4(v) => remap!(v),
    }
}

fn mesh_needs_grid_compaction(mesh: &Mesh) -> bool {
    if !mesh.asset_usage.contains(RenderAssetUsages::MAIN_WORLD)
        || mesh.primitive_topology() != PrimitiveTopology::TriangleList
        || mesh.contains_attribute(Mesh::ATTRIBUTE_UV_1)
        || mesh.try_indices().is_err()
    {
        return false;
    }
    if mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT) {
        return true;
    }
    let Some(indices) = mesh.indices() else {
        return false;
    };
    let tri_count = indices.len() / 3;
    if tri_count > GRID_SIMPLIFY_MIN_TRIS && !mesh.has_morph_targets() {
        return true;
    }
    matches!(indices, Indices::U32(_)) && mesh.count_vertices() <= u16::MAX as usize
}

/// A flat patch in bind pose can become an entire moving extremity after
/// skinning. Geometry and UV error alone cannot see that change. Pin the
/// dominant joints' extrema plus one peak for each secondary-only joint,
/// at import time (the same rule as tools/hero-lod.mjs).
/// A palette slot is local to this mesh, never shared across LODs.
fn skin_support_locks(mesh: &Mesh, positions: &[[f32; 3]], indices: &[u32]) -> Vec<bool> {
    let mut locks = vec![false; positions.len()];
    let (
        Some(VertexAttributeValues::Uint16x4(joints)),
        Some(VertexAttributeValues::Float32x4(weights)),
    ) = (
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX),
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT),
    )
    else {
        return locks;
    };
    #[derive(Default)]
    struct Support {
        peak: f32,
        row: usize,
        extremes: Option<[usize; 6]>,
    }
    let mut supports = std::collections::HashMap::<u16, Support>::new();
    for &index in indices {
        let i = index as usize;
        if locks[i] {
            continue;
        }
        locks[i] = true; // temporary visited set
        let mut lane = 0;
        for k in 0..4 {
            let weight = weights[i][k];
            if weight <= 0.0 || !weight.is_finite() {
                continue;
            }
            let support = supports.entry(joints[i][k]).or_default();
            if weight > support.peak {
                support.peak = weight;
                support.row = i;
            }
            if weights[i][k] > weights[i][lane] {
                lane = k;
            }
        }
        let Some(support) = supports.get_mut(&joints[i][lane]) else {
            continue;
        };
        let bounds = support.extremes.get_or_insert([i; 6]);
        for axis in 0..3 {
            if positions[i][axis] < positions[bounds[axis]][axis] {
                bounds[axis] = i;
            }
            if positions[i][axis] > positions[bounds[3 + axis]][axis] {
                bounds[3 + axis] = i;
            }
        }
    }
    locks.fill(false);
    if supports.len() > 1 {
        for support in supports.into_values() {
            if let Some(bounds) = support.extremes {
                for i in bounds {
                    locks[i] = true;
                }
            } else {
                locks[support.row] = true;
            }
        }
    }
    locks
}

/// Locking a vertex prevents its collapse but not the removal of its final
/// triangle. Retry at most once with just those missing one-rings pinned.
fn reduce_supported(
    indices: &[u32],
    locks: &[bool],
    reduce: impl Fn(&[bool]) -> Vec<u32>,
) -> Vec<u32> {
    let first = reduce(locks);
    if first.len() * 10 >= indices.len() * 9 || !locks.contains(&true) {
        return first;
    }
    let mut missing = locks.to_vec();
    for &i in &first {
        missing[i as usize] = false;
    }
    if !missing.contains(&true) {
        return first;
    }
    let mut ring = locks.to_vec();
    for triangle in indices.chunks_exact(3) {
        if triangle.iter().any(|&i| missing[i as usize]) {
            for &i in triangle {
                ring[i as usize] = true;
            }
        }
    }
    let retry = reduce(&ring);
    missing.copy_from_slice(locks);
    for &i in &retry {
        missing[i as usize] = false;
    }
    if missing.contains(&true) {
        // Keep the prepared Grid mesh. Do not fetch a more expensive model.
        Vec::new()
    } else {
        retry
    }
}

/// Strips unused `TANGENT` attributes (16 B/vert), simplifies ultra-dense GLB character/trooper/
/// boss meshes (`> 3000` tris) for Grid tile sizes (`384x240`..`512x320`), compacts unused vertices
/// across all attributes (preserving skinning joints/weights), and shrinks `U32` indices to `U16`
/// when `vertex_count <= 65535`. Never touches S2 particle meshes (`ATTRIBUTE_UV_1`).
pub(crate) fn compact_grid_mesh(mesh: &mut Mesh) -> bool {
    compact_grid_mesh_impl::<true>(mesh)
}

fn compact_grid_mesh_impl<const PROTECT_SKIN: bool>(mesh: &mut Mesh) -> bool {
    if !mesh_needs_grid_compaction(mesh) {
        return false;
    }
    let mut changed = false;
    if mesh.try_remove_attribute(Mesh::ATTRIBUTE_TANGENT).is_ok() {
        changed = true;
    }

    let old_vcount = mesh.count_vertices();
    let idx_u32: Option<Vec<u32>> = mesh.indices().map(|idx| match idx {
        Indices::U16(v) => v.iter().map(|&i| u32::from(i)).collect(),
        Indices::U32(v) => v.clone(),
    });

    if let Some(indices) = idx_u32
        && indices.len() / 3 > GRID_SIMPLIFY_MIN_TRIS
        && !mesh.has_morph_targets()
        && old_vcount > 0
        && let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        && positions.len() == old_vcount
        && indices.len().is_multiple_of(3)
        && indices.iter().all(|&i| (i as usize) < old_vcount)
    {
        let tris = indices.len() / 3;
        let target_tris = (tris * 35 / 100).max(GRID_SIMPLIFY_FLOOR_TRIS);
        let pos_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                positions.as_ptr().cast::<u8>(),
                positions.len() * std::mem::size_of::<[f32; 3]>(),
            )
        };
        if let Ok(adapter) = meshopt::VertexDataAdapter::new(pos_bytes, 12, 0) {
            let locks = if PROTECT_SKIN {
                skin_support_locks(mesh, positions, &indices)
            } else {
                vec![false; old_vcount]
            };
            let simplified = if let Some(VertexAttributeValues::Float32x2(uvs)) =
                mesh.attribute(Mesh::ATTRIBUTE_UV_0)
                && uvs.len() == old_vcount
            {
                let mut attrs = Vec::with_capacity(old_vcount * 2);
                for uv in uvs {
                    attrs.extend_from_slice(uv);
                }
                reduce_supported(&indices, &locks, |held| {
                    meshopt::simplify_with_attributes_and_locks(
                        &indices,
                        &adapter,
                        &attrs,
                        &[0.5, 0.5],
                        8,
                        held,
                        target_tris * 3,
                        0.015,
                        meshopt::SimplifyOptions::LockBorder,
                        None,
                    )
                })
            } else {
                reduce_supported(&indices, &locks, |held| {
                    meshopt::simplify_with_locks(
                        &indices,
                        &adapter,
                        held,
                        target_tris * 3,
                        0.015,
                        meshopt::SimplifyOptions::LockBorder,
                        None,
                    )
                })
            };
            if simplified.len() >= 3 && simplified.len() * 10 < indices.len() * 9 {
                let mut old_to_new = vec![u32::MAX; old_vcount];
                let mut keep: Vec<usize> = Vec::with_capacity(old_vcount / 2);
                let mut remapped: Vec<u32> = Vec::with_capacity(simplified.len());
                for &old_i in &simplified {
                    let oi = old_i as usize;
                    let mapped = if old_to_new[oi] == u32::MAX {
                        let ni = keep.len() as u32;
                        old_to_new[oi] = ni;
                        keep.push(oi);
                        ni
                    } else {
                        old_to_new[oi]
                    };
                    remapped.push(mapped);
                }
                for (_, values) in mesh.attributes_mut() {
                    if values.len() == old_vcount {
                        remap_attribute_values(values, &keep);
                    }
                }
                if keep.len() <= u16::MAX as usize {
                    mesh.insert_indices(Indices::U16(
                        remapped.into_iter().map(|i| i as u16).collect(),
                    ));
                } else {
                    mesh.insert_indices(Indices::U32(remapped));
                }
                changed = true;
            }
        }
    }

    if let Some(Indices::U32(v)) = mesh.indices()
        && mesh.count_vertices() <= u16::MAX as usize
    {
        let compact: Vec<u16> = v.iter().map(|&i| i as u16).collect();
        mesh.insert_indices(Indices::U16(compact));
        changed = true;
    }

    changed
}

fn shrink_grid_meshes(
    director: Res<Director>,
    mut events: MessageReader<AssetEvent<Mesh>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if director.focus {
        events.clear();
        return;
    }
    for ev in events.read() {
        let AssetEvent::Added { id } = *ev else {
            continue;
        };
        let needs = meshes.get(id).is_some_and(mesh_needs_grid_compaction);
        if !needs {
            continue;
        }
        if let Some(mesh) = meshes.get_mut_untracked(id) {
            compact_grid_mesh(mesh);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn setup(
    mut commands: Commands,
    director: Res<Director>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut card_materials: ResMut<Assets<particle_material::ParticleMaterial>>,
    map_loader: Res<map::AsyncMapLoader>,
) {
    map::spawn(&mut commands, map_loader.initial_status.clone());
    let glow = TeamGlow {
        amber: materials.add(StandardMaterial {
            base_color: AMBER,
            emissive: LinearRgba::new(1.8, 0.9, 0.15, 1.),
            unlit: true,
            ..default()
        }),
        blue: materials.add(StandardMaterial {
            base_color: BLUE,
            emissive: LinearRgba::new(0.25, 0.95, 2.1, 1.),
            unlit: true,
            ..default()
        }),
    };
    actors::spawn(&mut commands, &mut meshes, &mut materials, &glow);
    effects::spawn(
        &mut commands,
        &mut meshes,
        &mut materials,
        &assets,
        &director,
        true,
    );
    objectives::spawn(&mut commands, &mut meshes, &mut materials, &director);
    let pickup_catalog = crate::content::pickups::PickupCatalog::load(
        &director.assets,
        director.focus,
        &assets,
    );
    let pickup_common = pickup_visuals::init_common_art(&mut meshes);
    pickups::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    urn::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    rift::spawn(
        &mut commands,
        &pickup_catalog,
        &mut materials,
        &mut card_materials,
    );
    commands.insert_resource(pickup_catalog);
    commands.insert_resource(pickup_common);
    commands.insert_resource(glow);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_grid_textures_never_mutates_skipped_render_world_arrays() {
        let mut app = App::new();
        app.add_plugins(bevy::asset::AssetPlugin::default())
            .init_asset::<Image>()
            .insert_resource(Director::new(std::path::PathBuf::new(), Vec::new(), None))
            .add_systems(
                PostUpdate,
                shrink_grid_textures.after(bevy::asset::AssetEventSystems),
            );

        let mut bc7_array = Image::new_uninit(
            Extent3d {
                width: 128,
                height: 128,
                depth_or_array_layers: 16,
            },
            TextureDimension::D2,
            TextureFormat::Bc7RgbaUnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        bc7_array.texture_descriptor.mip_level_count = 8;

        let big_rgba = Image::new(
            Extent3d {
                width: 512,
                height: 512,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            vec![200u8; 512 * 512 * 4],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );

        let (bc7_h, rgba_h) = {
            let mut images = app.world_mut().resource_mut::<Assets<Image>>();
            (images.add(bc7_array), images.add(big_rgba))
        };

        app.update();
        app.update();

        let images = app.world().resource::<Assets<Image>>();
        let shrunk = images.get(&rgba_h).unwrap();
        assert_eq!(shrunk.texture_descriptor.size.width, GRID_MAX_TEX_DIM);
        assert_eq!(shrunk.texture_descriptor.size.height, GRID_MAX_TEX_DIM);

        let mut modified_bc7 = false;
        let mut modified_rgba = false;
        let events = app.world().resource::<Messages<AssetEvent<Image>>>();
        let mut cursor = events.get_cursor();
        for ev in cursor.read(events) {
            if matches!(ev, AssetEvent::Modified { id } if *id == bc7_h.id()) {
                modified_bc7 = true;
            }
            if matches!(ev, AssetEvent::Modified { id } if *id == rgba_h.id()) {
                modified_rgba = true;
            }
        }
        assert!(
            !modified_bc7,
            "shrink_grid_textures must never emit AssetEvent::Modified for skipped RENDER_WORLD array textures"
        );
        assert!(
            !modified_rgba,
            "shrink_grid_textures must mutate resized RENDER_WORLD textures via get_mut_untracked so Frame N+1 never re-extracts None data"
        );
    }

    #[test]
    fn missing_anchor_retries_only_its_incident_faces_or_declines_the_reduction() {
        let ids = [0, 1, 2, 1, 2, 3, 3, 4, 5];
        let locks = [true, false, false, false, false, true];
        let calls = std::cell::Cell::new(0);
        let out = reduce_supported(&ids, &locks, |held| {
            calls.set(calls.get() + 1);
            if held == locks {
                return vec![0, 1, 2];
            }
            assert_eq!(held, [true, false, false, true, true, true]);
            vec![0, 1, 2, 3, 4, 5]
        });
        assert_eq!(out, [0, 1, 2, 3, 4, 5]);
        assert_eq!(calls.get(), 2);
        assert!(reduce_supported(&ids, &locks, |_| vec![0, 1, 2]).is_empty());
    }

    #[test]
    fn grid_reduction_preserves_independently_moving_islands_with_and_without_uvs() {
        // All positions and UVs are planar. In bind pose a reducer has no
        // geometric reason to preserve the two small interior patches.
        let side = 64u32;
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        let mut joints = Vec::new();
        for y in 0..=side {
            for x in 0..=side {
                positions.push([x as f32, 0.0, y as f32]);
                let slot: u16 = match (x, y) {
                    (9..=12, 31..=34) => 51,
                    (52..=55, 31..=34) => 7,
                    _ => 0,
                };
                joints.push([0, slot, 0, 0]);
                if x < side && y < side {
                    let a = y * (side + 1) + x;
                    let b = a + side + 1;
                    indices.extend([a, b, a + 1, a + 1, b, b + 1]);
                }
            }
        }
        for uv in [false, true] {
            let mut mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_JOINT_INDEX,
                VertexAttributeValues::Uint16x4(joints.clone()),
            );
            mesh.insert_attribute(
                Mesh::ATTRIBUTE_JOINT_WEIGHT,
                vec![[0.25f32, 0.75, 0.0, 0.0]; positions.len()],
            );
            if uv {
                let uvs: Vec<_> = positions.iter().map(|p| [p[0] / 64., p[2] / 64.]).collect();
                mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
            }
            mesh.insert_indices(Indices::U32(indices.clone()));
            assert!(compact_grid_mesh(&mut mesh));
            assert!(mesh.indices().unwrap().len() < indices.len() / 2);
            let Some(VertexAttributeValues::Float32x3(p)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("missing positions")
            };
            let Some(VertexAttributeValues::Uint16x4(j)) =
                mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
            else {
                panic!("missing joints")
            };
            for (slot, lo, hi) in [(51, 9.0, 12.0), (7, 52.0, 55.0)] {
                let rows = p
                    .iter()
                    .zip(j)
                    .filter_map(|(p, j)| (j[1] == slot).then_some(*p));
                let min = rows
                    .clone()
                    .map(Vec3::from_array)
                    .reduce(Vec3::min)
                    .unwrap();
                let max = rows.map(Vec3::from_array).reduce(Vec3::max).unwrap();
                assert_eq!(min.to_array(), [lo, 0.0, 31.0]);
                assert_eq!(max.to_array(), [hi, 0.0, 34.0]);
            }
        }
    }

    #[test]
    fn compact_grid_mesh_strips_tangent_simplifies_skinned_and_preserves_s2_particles() {
        // 1. S2 particle mesh (has UV_1 + TANGENT) must remain completely untouched.
        let mut s2 = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        s2.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0, 0.0, 0.0]; 3]);
        s2.insert_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0, 0.0]; 3]);
        s2.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0, 0.0, 0.0, 1.0]; 3]);
        s2.insert_indices(Indices::U32(vec![0, 1, 2]));
        assert!(!compact_grid_mesh(&mut s2));
        assert!(s2.contains_attribute(Mesh::ATTRIBUTE_TANGENT));

        // 1b. RENDER_WORLD-only mesh (e.g. BreakableChunks) must be skipped so we never emit
        //     a post-extract AssetEvent::Modified on already-moved mesh data.
        let mut rw = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        rw.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0, 0.0, 0.0]; 3]);
        rw.insert_indices(Indices::U32(vec![0, 1, 2]));
        assert!(!compact_grid_mesh(&mut rw));

        // 2. Dense 64x64 planar grid (8192 tris) with TANGENT + skinning joints/weights + U32 indices.
        let side = 64usize;
        let mut pos = Vec::with_capacity((side + 1) * (side + 1));
        let mut norm = Vec::with_capacity(pos.capacity());
        let mut uv0 = Vec::with_capacity(pos.capacity());
        let mut tan = Vec::with_capacity(pos.capacity());
        let mut joints = Vec::with_capacity(pos.capacity());
        let mut weights = Vec::with_capacity(pos.capacity());
        for y in 0..=side {
            for x in 0..=side {
                let fx = x as f32 / side as f32;
                let fy = y as f32 / side as f32;
                pos.push([fx, 0.0, fy]);
                norm.push([0.0, 1.0, 0.0]);
                uv0.push([fx, fy]);
                tan.push([1.0, 0.0, 0.0, 1.0]);
                joints.push([1u16, 0, 0, 0]);
                weights.push([1.0f32, 0.0, 0.0, 0.0]);
            }
        }
        let mut idx = Vec::with_capacity(side * side * 6);
        for y in 0..side {
            for x in 0..side {
                let a = (y * (side + 1) + x) as u32;
                let b = a + 1;
                let c = a + (side + 1) as u32;
                let d = c + 1;
                idx.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        let mut skinned = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        skinned.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        skinned.insert_attribute(Mesh::ATTRIBUTE_NORMAL, norm);
        skinned.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv0);
        skinned.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tan);
        skinned.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(joints));
        skinned.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, weights);
        skinned.insert_indices(Indices::U32(idx));

        assert!(compact_grid_mesh(&mut skinned));
        assert!(!skinned.contains_attribute(Mesh::ATTRIBUTE_TANGENT));
        assert!(matches!(skinned.indices(), Some(Indices::U16(_))));
        let new_v = skinned.count_vertices();
        assert!(new_v < (side + 1) * (side + 1));
        assert_eq!(skinned.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).unwrap().len(), new_v);
        assert_eq!(skinned.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).unwrap().len(), new_v);
        assert!(skinned.indices().unwrap().len() / 3 < 8192);
        // Second pass must be a no-op so no spurious Modified event can fire.
        assert!(!mesh_needs_grid_compaction(&skinned));
    }
}

#[cfg(test)]
mod grid_skin_probe;
#[cfg(test)]
mod ice_footprint_scene_probe;
