//! Test-only mounted layer evidence. No texture payload, GPU or cache writes.
use super::*;

const BLEND_SHADER: &str = "environment_blend.vfx";
const LAYER_SHADER: &str = "environment_layer.vfx";
const BRICK: &str = "materials/brick/brick_wall_indus_03_red_blend.vmat_c";
const STONE_GREY: &str = "materials/stone/stone_tile_01/stone_tile_01_grey.vmat_c";
const STONE_MANSION: &str = "materials/stone/stone_tile_01/stone_tile_01_mansion_01.vmat_c";

type Roles<'a> = [(&'a str, String)];

fn exact_role<'a>(roles: &'a Roles<'_>, required: &str) -> Option<&'a str> {
    let mut matched = roles.iter().filter(|(slot, _)| *slot == required);
    let path = matched.next()?.1.as_str();
    matched.next().is_none().then_some(path)
}

// Inspect the archived material binding, not the VRF shader variable's index.
// Missing INSG is not proof that the compiled mesh lacks a paint stream.
fn trace_input_signature(asset: &str, resource: &Resource) {
    let Some(block) = resource.block_bytes("INSG") else {
        eprintln!("[MAP_VMAT_INSG] asset={asset} outcome=missing_block");
        return;
    };
    let Ok(data) = kv3::parse(block) else {
        eprintln!("[MAP_VMAT_INSG] asset={asset} outcome=unparsed_block");
        return;
    };
    let Some(rows) = data.get("m_elems").and_then(KvValue::as_array) else {
        eprintln!("[MAP_VMAT_INSG] asset={asset} outcome=missing_elements");
        return;
    };
    let typed: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let name = row.get("m_pName")?.as_string()?;
            let semantic = row.get("m_pSemantic")?.as_string()?;
            let d3d_name = row.get("m_pD3DSemanticName")?.as_string()?;
            let d3d_index = u32::try_from(row.get("m_nD3DSemanticIndex")?.as_i64()?).ok()?;
            Some((name, semantic, d3d_name, d3d_index))
        })
        .collect();
    eprintln!(
        "[MAP_VMAT_INSG] asset={asset} outcome=decoded typed={}/{} elements={typed:?}",
        typed.len(),
        rows.len()
    );
}

fn two_layer_roles<'a>(roles: &'a Roles<'_>) -> Option<(&'a str, &'a str, &'a str)> {
    Some((
        exact_role(roles, "g_tColor1")?,
        exact_role(roles, "g_tColor2")?,
        exact_role(roles, "g_tRevealMask2")?,
    ))
}

#[test]
fn same_albedo_is_not_evidence_for_same_reveal_recipe() {
    fn roles(mask_path: &str) -> Vec<(&'static str, String)> {
        vec![
            ("g_tColor1", "materials/shared_color.vtex_c".into()),
            ("g_tColor2", "materials/shared_color.vtex_c".into()),
            ("g_tRevealMask2", mask_path.into()),
        ]
    }
    let a = roles("materials/white_reveal.vtex_c");
    let b = roles("materials/other_reveal.vtex_c");
    let (a_base, a_second, a_reveal) = two_layer_roles(&a).unwrap();
    let (b_base, b_second, b_reveal) = two_layer_roles(&b).unwrap();
    assert_eq!((a_base, a_second), (b_base, b_second));
    assert_ne!(a_reveal, b_reveal);

    let mut wrong_role = a.clone();
    wrong_role[2].0 = "g_tNormalRoughness2";
    assert!(two_layer_roles(&wrong_role).is_none());
    let mut duplicate_role = b.clone();
    duplicate_role.push(a[2].clone());
    assert!(two_layer_roles(&duplicate_role).is_none());

    // A flat "unique texture paths" set also loses semantics when two roles
    // alias the same asset. We still require both explicitly authored roles.
    let mut missing_second = b.clone();
    missing_second.remove(1);
    assert!(two_layer_roles(&missing_second).is_none());
}

#[test]
#[ignore = "mounted Midtown 6913 paired archive; three exact VMATs only, no VTEX"]
fn mounted_layered_vmat_masks_are_distinct_from_the_selected_base_texture() {
    use std::collections::BTreeMap;

    let (map_path, pak_path) = crate::map_vpk::midtown_vpk_paths().expect("installed Midtown");
    let map = VpkArchive::open(&map_path).expect("open map");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel");
    let mut atlas = MaterialAtlasBuilder::new();
    let mut observed = BTreeMap::new();

    for asset in [BRICK, STONE_GREY, STONE_MANSION] {
        assert!(
            pak.contains_entry(asset),
            "expected exact Citadel entry {asset}"
        );
        let bytes = atlas
            .extract_material_asset(asset, &pak, &map)
            .expect(asset);
        let resource_len = bytes.len();
        assert!(
            (1..=64 * 1024).contains(&resource_len),
            "{asset}: {resource_len}"
        );
        let resource = Resource::parse(bytes).expect(asset);
        trace_input_signature(asset, &resource);
        let material = kv3::parse(resource.block_bytes("DATA").expect(asset)).expect(asset);
        let shader = material
            .get("m_shaderName")
            .and_then(KvValue::as_string)
            .expect(asset);
        let authored = texture_roles(&material);
        eprintln!(
            "[MAP_VMAT_AUTHORED] asset={asset} shader={shader} bytes={resource_len} roles={authored:?}"
        );
        let base_color = exact_role(&authored, "g_tColor1").expect(asset);
        let blend = match shader {
            BLEND_SHADER => Some(two_layer_roles(&authored).unwrap_or_else(|| {
                panic!("{asset}: incomplete or ambiguous blend recipe {authored:?}")
            })),
            LAYER_SHADER => None,
            _ => panic!("{asset}: unclassified shader {shader}"),
        };

        // Give every authored texture path a distinct resident test slot.
        // This exercises the real selector with zero VTEX payload reads; it
        // does not claim that any VTEX decoded or that its texels were sampled.
        for (_, texture) in &authored {
            assert!(texture.ends_with(".vtex_c"), "{asset}: {texture}");
            if !atlas.tex_to_slot.contains_key(texture) {
                let layer = u8::try_from(atlas.tex_to_slot.len() + 1).unwrap();
                atlas.tex_to_slot.insert(texture.clone(), (false, 0, layer));
            }
        }
        let count_before = atlas.tex_to_slot.len();
        let resolved = atlas.resolve_material(asset, &pak, &map);
        assert_eq!(atlas.tex_to_slot.len(), count_before, "{asset}");
        let (_, expected_page, expected_layer) = atlas.tex_to_slot[base_color];
        let selected = (resolved.page_idx, resolved.layer);
        assert_eq!(selected, (expected_page, expected_layer), "{asset}");
        assert!(
            !resolved.skip && !resolved.mask && !resolved.use_vertex_color,
            "{asset}"
        );
        eprintln!(
            "[MAP_VMAT_LAYER] asset={asset} shader={shader} bytes={resource_len} roles={} selected_base={base_color} blend_albedo2={:?} blend_reveal2={:?} authored_reveal2={:?} overlay_uv={:?} overlay_world={:?} lookup={selected:?}",
            authored.len(),
            blend.map(|r| r.1),
            blend.map(|r| r.2),
            exact_role(&authored, "g_tRevealMask2"),
            exact_role(&authored, "g_tColorOverlay"),
            exact_role(&authored, "g_tColorWorldOverlay")
        );

        if asset == BRICK {
            assert_eq!(shader, BLEND_SHADER);
            let recipe = blend.unwrap();
            assert_eq!(authored.len(), 14, "{asset}");
            assert_eq!(
                recipe.0,
                "materials/brick/brick_wall_indus_01a_color_tga_9f958fbb.vtex_c"
            );
            assert_eq!(
                recipe.1,
                "materials/brick/brick_wall_indus_03e_color_tga_48ddcb4.vtex_c"
            );
            assert_eq!(
                exact_role(&authored, "g_tColor3"),
                Some("materials/brick/brick_wall_side_02_color_tga_e6541920.vtex_c")
            );
            assert_eq!(
                exact_role(&authored, "g_tColorOverlay"),
                Some("materials/brick/_source/overlay_uv_brick_side_wall_01_psd_cdc98177.vtex_c")
            );
            assert_eq!(
                recipe.2,
                "materials/brick/brick_wall_side_02_disp_tga_9729bdd0.vtex_c"
            );
            assert!(exact_role(&authored, "g_tRevealMask3").is_some());
        } else if asset == STONE_GREY {
            // Mounted 6913 fixture differs from the older Midtown export.
            // Retaining a mask path (if present) is not evidence this shader
            // evaluates any environment_blend reveal equation.
            assert_eq!(shader, LAYER_SHADER);
            assert!(blend.is_none());
        }

        let authored_count = authored.len();
        let authored = authored
            .into_iter()
            .map(|(slot, path)| (slot.to_owned(), path))
            .collect::<BTreeMap<_, _>>();
        // No coincidental map overwrite from a second role with the same name.
        assert_eq!(authored.len(), authored_count, "{asset}");
        observed.insert(asset, (shader.to_owned(), selected, authored));
    }

    let (grey_shader, grey_base, grey) = &observed[STONE_GREY];
    let (mansion_shader, mansion_base, mansion) = &observed[STONE_MANSION];
    let mut keys: Vec<_> = grey.keys().chain(mansion.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    let changed: Vec<_> = keys
        .into_iter()
        .filter(|&key| grey.get(key) != mansion.get(key))
        .collect();
    eprintln!(
        "[MAP_VMAT_PAIR] left={STONE_GREY} right={STONE_MANSION} shaders=({grey_shader},{mansion_shader}) same_selected_base={} changed_authored_texture_roles={changed:?} blend_equivalence=unproven",
        grey_base == mansion_base
    );
    assert_ne!(*grey_base, observed[BRICK].1);
}
