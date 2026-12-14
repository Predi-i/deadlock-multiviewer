//! Mounted VMAT roles and the actual texture selected by the current
//! importer. The atlas still has one base-colour page/layer per material;
//! listing a role here does not implement that role in the shader.
use super::*;

fn texture_roles(material: &KvValue) -> Vec<(&str, String)> {
    material
        .get("m_textureParams")
        .and_then(KvValue::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(|row| {
            let slot = row.get("m_name")?.as_string()?;
            let path = row.get("m_pValue")?.as_string()?;
            if path.is_empty() {
                return None;
            }
            let mut norm = path.replace('\\', "/").to_ascii_lowercase();
            if norm.ends_with(".vtex") {
                norm.push_str("_c");
            }
            Some((slot, norm))
        })
        .collect()
}

#[test]
fn slot_inventory_keeps_duplicate_paths_with_separate_authored_roles() {
    fn role(name: &str, path: &str) -> KvValue {
        KvValue::Object(
            [
                ("m_name".into(), KvValue::String(name.into())),
                ("m_pValue".into(), KvValue::String(path.into())),
            ]
            .into_iter()
            .collect(),
        )
    }
    let sample = KvValue::Object(
        [(
            "m_textureParams".into(),
            KvValue::Array(vec![
                role("g_tColor", "materials\\A.vtex"),
                role("g_tMask", "MATERIALS/a.vtex_c"),
                role("g_tNormal", ""),
            ]),
        )]
        .into_iter()
        .collect(),
    );
    assert_eq!(
        texture_roles(&sample),
        [
            ("g_tColor", "materials/a.vtex_c".to_owned()),
            ("g_tMask", "materials/a.vtex_c".to_owned())
        ]
    );
}

fn has_selected_base_color(aliases: &[(&str, &str)], expected: &str) -> bool {
    aliases
        .iter()
        .any(|&(slot, path)| slot.eq_ignore_ascii_case("g_tColor") && path == expected)
}

#[test]
fn selected_material_asset_requires_the_actual_base_colour_role_and_path() {
    let desired = "materials/desired_color.vtex_c";
    assert!(!has_selected_base_color(&[], desired));
    assert!(!has_selected_base_color(&[("g_tNormal", desired)], desired));
    assert!(!has_selected_base_color(
        &[("g_tColor", "materials/fallback.vtex_c")],
        desired
    ));
    assert!(has_selected_base_color(
        &[("g_tNormal", desired), ("g_tColor", desired)],
        desired
    ));
}

#[test]
#[ignore = "mounted Midtown 6913 VMAT and at most one base-colour texture per control"]
fn mounted_material_roles_report_selection_masks_and_core_fallbacks() {
    let (map_path, pak_path) = crate::map_vpk::midtown_vpk_paths().expect("installed Midtown");
    let map = VpkArchive::open(&map_path).expect("open map");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel");
    let mut atlas = MaterialAtlasBuilder::new();
    for (asset, expected_shader, expected_color, mask, cutoff, occlusion) in [
        (
            "materials/overlays/sigil_markings_01.vmat_c",
            "citadel_overlay.vfx",
            Some("materials/overlays/sigil_markings_01_trans_psd_588a1cf.vtex_c"),
            false,
            0,
            Some(false),
        ),
        (
            "materials/overlays/drip_a.vmat_c",
            "citadel_overlay.vfx",
            Some("materials/overlays/drip_a_psd_8ee15800.vtex_c"),
            false,
            0,
            Some(true),
        ),
        (
            "materials/models/props_nature/leaves_01.vmat_c",
            "pbr.vfx",
            Some("materials/overlays/leaves_01_color_psd_c763e6da.vtex_c"),
            true,
            179,
            None,
        ),
        (
            "materials/models/solids/black.vmat_c",
            "generic.vfx",
            Some("materials/models/solids/black_color_tga_3c3d2e3d.vtex_c"),
            false,
            0,
            None,
        ),
        (
            "materials/dev/black_cheap.vmat_c",
            "black.vfx",
            None,
            false,
            0,
            None,
        ),
    ] {
        let bytes = atlas
            .extract_material_asset(asset, &pak, &map)
            .expect(asset);
        let resource = Resource::parse(bytes).expect(asset);
        let material = kv3::parse(resource.block_bytes("DATA").expect(asset)).expect(asset);
        let shader = material
            .get("m_shaderName")
            .and_then(KvValue::as_string)
            .expect(asset);
        let roles = texture_roles(&material);
        let resolved = atlas.resolve_material(asset, &pak, &map);
        // Independently authored roles may alias the selected texture. That does not
        // mean the shader sampled their authored channels/layers.
        let aliases: Vec<_> = roles
            .iter()
            .filter(|(_, path)| {
                atlas
                    .tex_to_slot
                    .get(path)
                    .is_some_and(|&(bc7, page, layer)| {
                        let tagged = if bc7 { page | (1usize << 31) } else { page };
                        (tagged, layer) != (0, 0)
                            && (tagged, layer) == (resolved.page_idx, resolved.layer)
                    })
            })
            .map(|(slot, path)| (*slot, path.as_str()))
            .collect();
        assert_eq!(shader, expected_shader, "{asset}");
        if let Some(expected) = expected_color {
            assert!(
                has_selected_base_color(&aliases, expected),
                "{asset}: {roles:?} -> {aliases:?}"
            );
        } else {
            // Authored black.vfx is the intentional exception to requiring a texture.
            assert!(roles.is_empty() && aliases.is_empty(), "{asset}");
            assert_eq!((resolved.page_idx, resolved.layer), (0, 0), "{asset}");
            assert_eq!(resolved.tint, [0.0, 0.0, 0.0, 1.0], "{asset}");
        }
        assert_eq!(
            (
                resolved.mask,
                resolved.alpha_cutoff_u8,
                resolved.overlay_writes_occlusion
            ),
            (mask, cutoff, occlusion),
            "{asset}"
        );
        let all: Vec<_> = roles.iter().map(|(slot, _)| *slot).collect();
        eprintln!(
            "[MAP_VMAT] asset={asset} shader={shader} roles={all:?} selected_asset_aliases={aliases:?} mask={} cutoff={} occlusion={occlusion:?}",
            resolved.mask, resolved.alpha_cutoff_u8
        );
    }
}

mod layered;
