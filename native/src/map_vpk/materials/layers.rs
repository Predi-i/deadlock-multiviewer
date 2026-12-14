//! Resolve uniform environment paint when importing, without changing draw
//! formats, the number of shader samples, or the meaning of tint/opacity.
//! Variable paint and non-repeating masks need a different representation.
use super::*;

const TILE_BYTES: usize = RGBA_PAGE_SIZE as usize * RGBA_PAGE_SIZE as usize * 4;
// Bound temporary decode memory (~24 MiB) and additional atlas data (<22 MiB).
const MAX_INPUTS: usize = 384;
const MAX_TILES: usize = 256;

#[derive(Default)]
pub(super) struct TileCache {
    inputs: HashMap<String, Option<Arc<Vec<u8>>>>,
    outputs: HashMap<(String, [u8; 2]), Option<(usize, u8)>>,
}

impl TileCache {
    // Keep only the 128² preview, not the multi-megabyte resource. The base
    // texture was already read for the regular (unpainted) draw path.
    pub(super) fn prime(&mut self, path: &str, hdr: &VtexHeader, data: &[u8]) {
        if self.inputs.len() < MAX_INPUTS && !self.inputs.contains_key(path) {
            let tile = decode_tile(hdr, data).filter(|v| v.len() == TILE_BYTES);
            self.inputs.insert(path.into(), tile.map(Arc::new));
        }
    }
}

#[derive(Debug)]
pub(super) struct Recipe {
    name: String,
    base: Color,
    coats: Vec<Coat>,
}

#[derive(Debug)]
struct Color {
    texture: String,
    tint: [f32; 3],
    mask_tint: bool,
    grade: [f32; 3],
}

#[derive(Debug)]
struct Coat {
    color: Color,
    reveal: String,
    offset: f32,
    softness: f32,
    invert: bool,
}

fn param<'a>(kv: &'a KvValue, group: &str, name: &str) -> Option<&'a KvValue> {
    kv.get(group)?.as_array()?.iter().find(|p| {
        p.get("m_name")
            .and_then(KvValue::as_string)
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
    })
}

fn number(v: &KvValue) -> Option<f32> {
    let n = match v {
        KvValue::Float(f) => *f as f32,
        KvValue::Int(i) => *i as f32,
        _ => return None,
    };
    n.is_finite().then_some(n)
}

fn vector(kv: &KvValue, name: &str, default: [f32; 4]) -> Option<[f32; 4]> {
    let Some(p) = param(kv, "m_vectorParams", name) else {
        return Some(default);
    };
    let v = p.get("m_value")?.as_array()?;
    let [a, b, c, d] = v else { return None };
    Some([number(a)?, number(b)?, number(c)?, number(d)?])
}

fn texture(kv: &KvValue, name: &str) -> Option<String> {
    let path = param(kv, "m_textureParams", name)?
        .get("m_pValue")?
        .as_string()?
        .replace('\\', "/")
        .to_ascii_lowercase();
    let raw = path.strip_suffix("_c").unwrap_or(&path);
    raw.ends_with(".vtex").then(|| format!("{raw}_c"))
}

// This linear subset commutes with interpolation and mip filtering. Do not
// turn nonzero output minima or nonidentity *input* windows into a multiplier.
pub(super) fn overlay_alpha(kv: &KvValue) -> Option<f32> {
    let identity = [0., 1., 0., 0.];
    let input = vector(kv, "g_vColorTranslucencyInputRange", identity)?;
    let output = vector(kv, "g_vColorTranslucencyOutputRange", identity)?;
    (input[..2] == identity[..2] && output[0] == 0. && (0.0..=1.0).contains(&output[1]))
        .then_some(output[1])
}

impl Recipe {
    pub(super) fn parse(name: &str, shader: &str, kv: &KvValue, masked: bool) -> Option<Self> {
        if shader != "environment_blend.vfx" || masked {
            return None;
        }
        let integer = |key: &str, default: i64| {
            param(kv, "m_intParams", key).map_or(Some(default), |p| p.get("m_nValue")?.as_i64())
        };
        let scalar = |key: &str, default: f32| {
            param(kv, "m_floatParams", key).map_or(Some(default), |p| number(p.get("m_flValue")?))
        };
        let identity = [1., 0., 0., 0.];
        let white = [1., 1., 1., 0.];
        // UVs are rebased by an integer per island. A fractional mask scale
        // changes its phase under rebasing: sampling it on the unit tile is wrong.
        let color = |i| {
            if vector(kv, &format!("g_vScaleRotationTranslation{i}"), identity)? != identity {
                return None;
            }
            Some(Color {
                texture: texture(kv, &format!("g_tColor{i}"))?,
                tint: vector(kv, &format!("g_vColorTint{i}"), white)?[..3]
                    .try_into()
                    .ok()?,
                grade: vector(
                    kv,
                    &format!("g_vAlbedoContrastSaturationBrightness{i}"),
                    white,
                )?[..3]
                    .try_into()
                    .ok()?,
                mask_tint: integer(&format!("g_bMaskColorTint{i}"), 1)? != 0,
            })
        };
        let n = match integer("F_LAYER_COUNT", 0)? {
            0 => 2,
            1 => 3,
            _ => return None,
        };
        let base = color(1)?;
        let mut coats = Vec::new();
        for i in 2..=n {
            if integer(&format!("g_bRevealUseSecondaryUv{i}"), 0)? != 0
                || vector(
                    kv,
                    &format!("g_vRevealScaleRotationTranslation{i}"),
                    identity,
                )? != identity
            {
                return None;
            }
            let softness = scalar(&format!("g_flRevealSoftness{i}"), 0.125)?;
            let offset = scalar(&format!("g_flRevealOffset{i}"), 0.)?;
            if !(0.0..=0.5).contains(&softness) || !(-1.0..=1.0).contains(&offset) {
                return None;
            }
            coats.push(Coat {
                color: color(i)?,
                reveal: texture(kv, &format!("g_tRevealMask{i}"))?,
                offset,
                softness,
                invert: integer(&format!("g_bRevealInvert{i}"), 0)? != 0,
            });
        }
        Some(Self {
            name: name.into(),
            base,
            coats,
        })
    }
}

fn reveal_weight(paint: u8, red: u8, invert: bool, offset: f32, softness: f32) -> f32 {
    if paint == 0 {
        return 0.;
    }
    if paint == 255 {
        return 1.;
    }
    let mask = f32::from(if invert { 255 - red } else { red }) / 255.;
    let mid = 0.5 * (1. + offset);
    let value = if mask < 0.5 {
        2. * mask * mid
    } else {
        mid + (2. * mask - 1.) * (1. - mid)
    };
    let threshold = value.clamp(0.0001, 0.9999) * (1. - 2. * softness) + softness;
    let x = f32::from(paint) / 255.;
    if softness == 0. {
        return if x >= threshold { 1. } else { 0. };
    }
    let w = ((x - threshold + softness) / (2. * softness)).clamp(0., 1.);
    w * w * (3. - 2. * w)
}

fn encode(x: f32) -> u8 {
    let s = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (s * 255.).round() as u8
}

impl Color {
    fn sample(&self, rgba: &[u8]) -> [f32; 3] {
        static LINEAR: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|i| {
                let x = i as f32 / 255.;
                if x <= 0.04045 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            })
        });
        let rgb = [rgba[0], rgba[1], rgba[2]].map(|x| LINEAR[usize::from(x)]);
        let mask = if self.mask_tint {
            f32::from(rgba[3]) / 255.
        } else {
            1.
        };
        // Approximate the VMAT grade in linear light without the engine's full color matrix.
        let [contrast, saturation, brightness] = self.grade;
        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        std::array::from_fn(|i| {
            let sat = luma + (rgb[i] - luma) * saturation;
            ((sat - 0.18) * contrast + 0.18) * brightness * (1. + (self.tint[i] - 1.) * mask)
        })
    }
}

impl MaterialAtlasBuilder {
    fn tile_input(
        &mut self,
        path: &str,
        pak: &VpkArchive,
        map: &VpkArchive,
    ) -> Option<Arc<Vec<u8>>> {
        if let Some(tile) = self.layers.inputs.get(path) {
            return tile.clone();
        }
        if self.layers.inputs.len() >= MAX_INPUTS {
            return None;
        }
        let tile = (|| {
            let res = Resource::parse(self.extract_material_asset(path, pak, map).ok()?).ok()?;
            let hdr = VtexHeader::parse(&res).ok()?;
            decode_tile(&hdr, &res.data)
                .filter(|v| v.len() == TILE_BYTES)
                .map(Arc::new)
        })();
        self.layers.inputs.insert(path.into(), tile.clone());
        tile
    }

    fn bake(
        &mut self,
        recipe: &Recipe,
        paint: [u8; 2],
        pak: &VpkArchive,
        map: &VpkArchive,
    ) -> Option<(usize, u8)> {
        let base = self.tile_input(&recipe.base.texture, pak, map)?;
        let mut active = Vec::new();
        for (c, p) in recipe.coats.iter().zip(paint) {
            if p == 0 {
                continue;
            }
            let color = self.tile_input(&c.color.texture, pak, map)?;
            let reveal = self.tile_input(&c.reveal, pak, map)?;
            active.push((c, p, color, reveal));
        }
        let mut bytes = Vec::with_capacity(TILE_BYTES);
        for i in (0..TILE_BYTES).step_by(4) {
            let mut rgb = recipe.base.sample(&base[i..]);
            for (coat, p, color, reveal) in &active {
                // Raw linear red, not alpha, not sRGB-decoded luminance.
                let weight = reveal_weight(*p, reveal[i], coat.invert, coat.offset, coat.softness);
                let top = coat.color.sample(&color[i..]);
                for j in 0..3 {
                    rgb[j] += (top[j] - rgb[j]) * weight;
                }
            }
            bytes.extend_from_slice(&rgb.map(encode));
            bytes.push(255); // opaque only: source A is a tint mask
        }
        let (_, page, layer) = self.push_rgba(rgba_mip_chain(bytes, RGBA_PAGE_SIZE));
        Some((page, layer))
    }

    pub(crate) fn resolve_draw(
        &mut self,
        mut mat: ResolvedMaterial,
        paint: Option<[u8; 2]>,
        pak: &VpkArchive,
        map: &VpkArchive,
    ) -> ResolvedMaterial {
        let (Some(recipe), Some(mut paint)) = (mat.recipe.as_ref(), paint) else {
            return mat;
        };
        if recipe.coats.len() == 1 {
            paint[1] = 0;
        }
        if paint == [0, 0] || (mat.page_idx == 0 && mat.layer == 0) {
            return mat;
        }
        let key = (recipe.name.clone(), paint);
        let slot = if let Some(&v) = self.layers.outputs.get(&key) {
            v
        } else if self.layers.outputs.len() >= MAX_TILES {
            None
        } else {
            let result = self.bake(recipe, paint, pak, map);
            self.layers.outputs.insert(key, result);
            result
        };
        if let Some((page, layer)) = slot {
            mat.page_idx = page;
            mat.layer = layer;
            mat.tint[..3].fill(1.);
        }
        mat
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn item(name: &str, key: &str, value: KvValue) -> KvValue {
        KvValue::Object(BTreeMap::from([
            ("m_name".into(), KvValue::String(name.into())),
            (key.into(), value),
        ]))
    }

    fn vector_param(name: &str, values: [f64;4]) -> KvValue {
        item(name, "m_value", KvValue::Array(values.map(KvValue::Float).to_vec()))
    }

    #[test]
    fn only_a_matching_uv_domain_can_be_baked() {
        let parse = |mask: &str, x: f64, secondary:i64, alpha:bool| {
            let kv = KvValue::Object(BTreeMap::from([
                ("m_textureParams".into(), KvValue::Array(
                    [("g_tColor1","base.vtex"), ("g_tColor2","top.vtex"),(mask,"mask.vtex")]
                    .map(|(n,p)| item(n,"m_pValue",KvValue::String(p.into()))).to_vec())),
                ("m_vectorParams".into(), KvValue::Array(vec![
                    vector_param("g_vRevealScaleRotationTranslation2", [x,0.,0.,0.])
                ])),
                ("m_intParams".into(), KvValue::Array(vec![
                    item("g_bRevealUseSecondaryUv2","m_nValue",KvValue::Int(secondary))
                ])),
            ]));
            Recipe::parse("test.vmat_c","environment_blend.vfx",&kv,alpha)
        };
        let ok=parse("g_tRevealMask2",1.,0,false).unwrap();
        assert_eq!(ok.base.texture, "base.vtex_c");
        assert_eq!(ok.coats[0].color.texture, "top.vtex_c");
        assert_eq!(ok.coats[0].reveal, "mask.vtex_c");
        assert!(parse("g_tRevealMask2",0.233,0,false).is_none());
        assert!(parse("g_tRevealMask2",1.,1,false).is_none());
        assert!(parse("g_tTintMask2",1.,0,false).is_none());
        assert!(parse("g_tRevealMask2",1.,0,true).is_none());
    }

    #[test]
    fn reveal_uses_linear_mask_polarity_offset_and_softness() {
        for p in [0,1,128,254,255] {
            assert_eq!(reveal_weight(0,p,true,-0.072,0.346),0.);
            assert_eq!(reveal_weight(255,p,false,0.1,0.15),1.);
        }
        assert_eq!(reveal_weight(128,0,false,0.,0.125),1.);
        assert_eq!(reveal_weight(128,0,true,0.,0.125),0.);
        assert_eq!(reveal_weight(128,128,false,0.6,0.),0.);
        assert_eq!(reveal_weight(128,128,false,-0.6,0.),1.);
        assert!((reveal_weight(128,128,false,0.,0.125)-0.5).abs()<0.005);
    }

    #[test]
    fn only_linear_overlay_translucency_scales_existing_alpha() {
        let scale = |lo,hi,out_lo,out_hi| {
            let kv=KvValue::Object(BTreeMap::from([
                ("m_vectorParams".into(), KvValue::Array(vec![
                    vector_param("g_vColorTranslucencyInputRange",[lo,hi,0.,0.]),
                    vector_param("g_vColorTranslucencyOutputRange",[out_lo,out_hi,0.,0.]),
                ]))
            ]));
            overlay_alpha(&kv)
        };
        assert_eq!((scale(0.,1.,0.,0.333).unwrap()*255.).round(),85.);
        assert_eq!(scale(0.,0.5,0.,1.),None);
        assert_eq!(scale(0.,1.,0.25,1.),None);
    }
}
