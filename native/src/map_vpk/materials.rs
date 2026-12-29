use anyhow::{Context, Result};
use bevy::{
    asset::RenderAssetUsages,
    image::{Image, ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use image::{ImageBuffer, Rgba, imageops::FilterType};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
    vtex::{VtexFormat, VtexHeader},
};
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::Arc,
};

mod layers;

const BC7_PAGE_SIZE: u32 = 128;
const BC7_MIPS: u32 = 8; // 128..=1 (16x smaller VRAM vs 512px, extracted directly from Source 2 BC7 mips)
const RGBA_PAGE_SIZE: u32 = 128;
const RGBA_MIPS: u32 = 8; // 128..=1
const MAX_LAYERS_PER_PAGE: usize = 256;
const EXTRA_COMPRESSED_MIP_SIZE: u32 = 4;

const ATLAS_MAGIC: &[u8; 4] = b"DMTA";
const LIGHTMAP_MAGIC: &[u8; 4] = b"DMLM";
const SKYBOX_MAGIC: &[u8; 4] = b"DMSB";
const SKYBOX_MAX_FACE_SIZE: u32 = 512;
const VTEX_FLAG_CUBE_TEXTURE: u16 = 0x10;

#[derive(Clone, Debug)]
pub(crate) struct TextureArrayData {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) layers: u32,
    pub(crate) mip_levels: u32,
    pub(crate) is_bc7: bool,
    pub(crate) data: Vec<u8>,
}

impl TextureArrayData {
    pub(crate) fn to_bevy_image(self) -> Image {
        let format = if self.is_bc7 {
            TextureFormat::Bc7RgbaUnormSrgb
        } else {
            TextureFormat::Rgba8UnormSrgb
        };
        let mut img = Image::new_uninit(
            Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: self.layers.max(1),
            },
            TextureDimension::D2,
            format,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.texture_descriptor.mip_level_count = self.mip_levels;
        img.data = Some(self.data);
        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            anisotropy_clamp: 4,
            ..ImageSamplerDescriptor::linear()
        });
        img
    }

    pub(crate) fn write_to<W: Write>(&self, w: &mut W) -> Result<()> {
        w.write_all(ATLAS_MAGIC)?;
        w.write_all(&1u32.to_le_bytes())?;
        w.write_all(&self.width.to_le_bytes())?;
        w.write_all(&self.height.to_le_bytes())?;
        w.write_all(&self.layers.to_le_bytes())?;
        w.write_all(&self.mip_levels.to_le_bytes())?;
        w.write_all(&[u8::from(self.is_bc7), 0, 0, 0])?;
        w.write_all(&(self.data.len() as u64).to_le_bytes())?;
        w.write_all(&self.data)?;
        Ok(())
    }

    pub(crate) fn read_from<R: Read>(r: &mut R) -> Result<Self> {
        let mut hdr = [0u8; 36];
        r.read_exact(&mut hdr)?;
        anyhow::ensure!(&hdr[0..4] == ATLAS_MAGIC, "Invalid texture array magic");
        let ver = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        anyhow::ensure!(ver == 1, "Unsupported texture array version {ver}");
        let width = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let height = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        let layers = u32::from_le_bytes(hdr[16..20].try_into().unwrap());
        let mip_levels = u32::from_le_bytes(hdr[20..24].try_into().unwrap());
        let is_bc7 = hdr[24] != 0;
        let data_len = usize::try_from(u64::from_le_bytes(hdr[28..36].try_into().unwrap()))
            .context("Texture array length overflow")?;
        anyhow::ensure!(
            data_len <= 512 * 1024 * 1024,
            "Texture array payload exceeds safety limit ({data_len} bytes)"
        );
        let mut data = vec![0u8; data_len];
        r.read_exact(&mut data)?;
        Ok(Self {
            width,
            height,
            layers,
            mip_levels,
            is_bc7,
            data,
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LightmapData {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<u8>,
}

impl LightmapData {
    pub(crate) fn write_to<W: Write>(&self, w: &mut W) -> Result<()> {
        w.write_all(LIGHTMAP_MAGIC)?;
        w.write_all(&1u32.to_le_bytes())?;
        w.write_all(&self.width.to_le_bytes())?;
        w.write_all(&self.height.to_le_bytes())?;
        w.write_all(&(self.data.len() as u64).to_le_bytes())?;
        w.write_all(&self.data)?;
        Ok(())
    }

    pub(crate) fn read_from<R: Read>(r: &mut R) -> Result<Self> {
        let mut hdr = [0u8; 24];
        r.read_exact(&mut hdr)?;
        anyhow::ensure!(&hdr[0..4] == LIGHTMAP_MAGIC, "Invalid lightmap magic");
        let ver = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        anyhow::ensure!(ver == 1, "Unsupported lightmap version {ver}");
        let width = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let height = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        let data_len = usize::try_from(u64::from_le_bytes(hdr[16..24].try_into().unwrap()))
            .context("Lightmap length overflow")?;
        anyhow::ensure!(
            data_len <= 256 * 1024 * 1024,
            "Lightmap payload exceeds safety limit ({data_len} bytes)"
        );
        let mut data = vec![0u8; data_len];
        r.read_exact(&mut data)?;
        Ok(Self {
            width,
            height,
            data,
        })
    }
}

pub(crate) fn extract_lightmap(map_vpk: &VpkArchive) -> Result<LightmapData> {
    let bytes = map_vpk
        .extract_entry("maps/dl_midtown/lightmaps/directional_irradiance_sh2_dc.vtex_c")
        .context("Extracting directional_irradiance_sh2_dc.vtex_c")?;
    let res = Resource::parse(bytes)?;
    let hdr = VtexHeader::parse(&res)?;
    anyhow::ensure!(
        hdr.format == VtexFormat::Bc6h,
        "Expected BC6H lightmap, got {:?}",
        hdr.format
    );
    let width = u32::from(hdr.width);
    let height = u32::from(hdr.height);
    let expected = (width as usize).div_ceil(4) * (height as usize).div_ceil(4) * 16;
    let payload = extract_vtex_mip_raw(&hdr, &res.data, 0, expected)?;
    Ok(LightmapData {
        width,
        height,
        data: payload,
    })
}

/// HDR BC6H cubemap extracted from Midtown's active `env_sky` (`materials/skybox/dl_midtown_winter_01.vmat`).
/// Stored mip-major (`mip 0..mip_levels`), 6 faces per mip in Source 2 cubemap order (`+X,-X,+Y,-Y,+Z,-Z`).
#[derive(Clone, Debug)]
pub(crate) struct SkyboxData {
    pub(crate) face_size: u32,
    pub(crate) mip_levels: u32,
    pub(crate) brightness: f32,
    pub(crate) tint: [f32; 3],
    pub(crate) data: Vec<u8>,
}

impl SkyboxData {
    pub(crate) fn write_to<W: Write>(&self, w: &mut W) -> Result<()> {
        w.write_all(SKYBOX_MAGIC)?;
        w.write_all(&1u32.to_le_bytes())?;
        w.write_all(&self.face_size.to_le_bytes())?;
        w.write_all(&self.mip_levels.to_le_bytes())?;
        w.write_all(&self.brightness.to_le_bytes())?;
        for c in self.tint {
            w.write_all(&c.to_le_bytes())?;
        }
        w.write_all(&(self.data.len() as u64).to_le_bytes())?;
        w.write_all(&self.data)?;
        Ok(())
    }

    pub(crate) fn read_from<R: Read>(r: &mut R) -> Result<Self> {
        let mut hdr = [0u8; 40];
        r.read_exact(&mut hdr)?;
        anyhow::ensure!(&hdr[0..4] == SKYBOX_MAGIC, "Invalid skybox magic");
        let ver = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        anyhow::ensure!(ver == 1, "Unsupported skybox version {ver}");
        let face_size = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
        let mip_levels = u32::from_le_bytes(hdr[12..16].try_into().unwrap());
        let brightness = f32::from_le_bytes(hdr[16..20].try_into().unwrap());
        let tint = [
            f32::from_le_bytes(hdr[20..24].try_into().unwrap()),
            f32::from_le_bytes(hdr[24..28].try_into().unwrap()),
            f32::from_le_bytes(hdr[28..32].try_into().unwrap()),
        ];
        let data_len = usize::try_from(u64::from_le_bytes(hdr[32..40].try_into().unwrap()))
            .context("Skybox length overflow")?;
        anyhow::ensure!(
            data_len <= 128 * 1024 * 1024,
            "Skybox payload exceeds safety limit ({data_len} bytes)"
        );
        let mut data = vec![0u8; data_len];
        r.read_exact(&mut data)?;
        Ok(Self {
            face_size,
            mip_levels,
            brightness,
            tint,
            data,
        })
    }
}

fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn extract_skybox(
    map_vpk: &VpkArchive,
    pak_vpk: &VpkArchive,
) -> Result<Option<SkyboxData>> {
    let mut sky_vmat = "materials/skybox/dl_midtown_winter_01.vmat".to_owned();
    let mut brightness = 1.0f32;
    let mut tint = [1.0f32; 3];

    if let Ok(root) = crate::vpk::read_kv3(map_vpk, "maps/dl_midtown/entities/default_ents.vents") {
        for row in root
            .get("m_entityKeyValues")
            .and_then(KvValue::as_array)
            .unwrap_or(&[])
        {
            let Some(vals) = row.get("keyValues3Data").and_then(|v| v.get("values")) else {
                continue;
            };
            if vals.get("_template_lump_ent_index").is_some() {
                continue;
            }
            if vals.get("classname").and_then(KvValue::as_string) != Some("env_sky") {
                continue;
            }
            if vals.get("StartDisabled").and_then(KvValue::as_bool) == Some(true) {
                continue;
            }
            if let Some(name) = vals
                .get("skyname")
                .and_then(KvValue::as_string)
                .filter(|s| !s.is_empty())
            {
                sky_vmat = name.to_owned();
            }
            if let Some(scale) = vals.get("brightnessscale").and_then(|v| match v {
                KvValue::Float(f) => Some(*f as f32),
                KvValue::Int(i) => Some(*i as f32),
                _ => None,
            }) && scale.is_finite()
                && scale > 0.0
            {
                brightness = scale;
            }
            if let Some(arr) = vals.get("tint_color").and_then(KvValue::as_array)
                && arr.len() >= 3
            {
                for (i, v) in arr[..3].iter().enumerate() {
                    let b = match v {
                        KvValue::UInt(u) => (*u).min(255) as u8,
                        KvValue::Int(n) => (*n).clamp(0, 255) as u8,
                        KvValue::Float(f) => (*f).clamp(0.0, 255.0).round() as u8,
                        _ => 255,
                    };
                    tint[i] = srgb_u8_to_linear(b);
                }
            }
            break;
        }
    }

    let mut norm_vmat = sky_vmat.replace('\\', "/").to_ascii_lowercase();
    if !norm_vmat.ends_with("_c") {
        norm_vmat.push_str("_c");
    }
    let Ok(vmat_bytes) = pak_vpk
        .extract_entry(&norm_vmat)
        .or_else(|_| map_vpk.extract_entry(&norm_vmat))
    else {
        return Ok(None);
    };
    let vmat_res = Resource::parse(vmat_bytes)?;
    let Some(vmat_data) = vmat_res.block_bytes("DATA") else {
        return Ok(None);
    };
    let vmat_kv = kv3::parse(vmat_data)?;
    if let Some(fparams) = vmat_kv.get("m_floatParams").and_then(KvValue::as_array) {
        for p in fparams {
            let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
            if name.eq_ignore_ascii_case("g_flBrightnessExposureBias")
                || name.eq_ignore_ascii_case("g_flRenderOnlyExposureBias")
            {
                if let Some(ev) = p.get("m_flValue").and_then(|v| match v {
                    KvValue::Float(f) => Some(*f as f32),
                    KvValue::Int(i) => Some(*i as f32),
                    _ => None,
                }) && ev.is_finite()
                {
                    brightness *= 2.0f32.powf(ev);
                }
            }
        }
    }
    let Some(sky_vtex) = vmat_kv
        .get("m_textureParams")
        .and_then(KvValue::as_array)
        .and_then(|arr| {
            arr.iter().find_map(|p| {
                let n = p.get("m_name")?.as_string()?;
                (n.eq_ignore_ascii_case("g_tSkyTexture") || n.eq_ignore_ascii_case("g_tColor"))
                    .then(|| p.get("m_pValue")?.as_string())
                    .flatten()
            })
        })
    else {
        return Ok(None);
    };
    let mut norm_vtex = sky_vtex.replace('\\', "/").to_ascii_lowercase();
    if !norm_vtex.ends_with("_c") {
        norm_vtex.push_str("_c");
    }
    let Ok(vtex_bytes) = pak_vpk
        .extract_entry(&norm_vtex)
        .or_else(|_| map_vpk.extract_entry(&norm_vtex))
    else {
        return Ok(None);
    };
    let vtex_res = Resource::parse(vtex_bytes)?;
    let hdr = VtexHeader::parse(&vtex_res)?;
    if hdr.format != VtexFormat::Bc6h
        || (hdr.flags & VTEX_FLAG_CUBE_TEXTURE) == 0
        || hdr.width != hdr.height
        || !hdr.width.is_power_of_two()
        || hdr.width < 4
    {
        return Ok(None);
    }

    let w = u32::from(hdr.width);
    let mips = u32::from(hdr.num_mip_levels.max(1));
    let mut start_level = 0u32;
    while start_level + 1 < mips && (w >> start_level) > SKYBOX_MAX_FACE_SIZE {
        start_level += 1;
    }
    let face_size = (w >> start_level).max(4);
    let out_mips = mips - start_level;

    // Source 2 VTEX pixel data begins right after the DATA block end (which may include
    // trailing header/extra metadata beyond `VtexHeader::data_offset`).
    let data_blk = vtex_res.block("DATA").context("skybox vtex DATA block")?;
    let mut cursor = (data_blk.offset + data_blk.size).max(hdr.data_offset);
    let compressed_sizes = vtex_compressed_mip_sizes(&hdr, &vtex_res.data);

    let mut mip_payloads: Vec<Option<Vec<u8>>> = vec![None; out_mips as usize];
    for level in (0..mips).rev() {
        let dim = (w >> level).max(1);
        let unc = bc7_mip_size(dim, dim) * 6;
        let stored = compressed_sizes
            .as_ref()
            .and_then(|s| s.get(level as usize).copied())
            .unwrap_or(unc);
        let slice = vtex_res
            .data
            .get(cursor..cursor + stored)
            .context("skybox vtex mip oob")?;
        cursor += stored;
        if level >= start_level {
            let mut decoded = if stored != unc {
                lz4_flex::block::decompress(slice, unc)
                    .map_err(|e| anyhow::anyhow!("skybox vtex lz4: {e}"))?
            } else {
                slice.to_vec()
            };
            anyhow::ensure!(decoded.len() >= unc, "skybox mip too short");
            decoded.truncate(unc);
            mip_payloads[(level - start_level) as usize] = Some(decoded);
        }
    }

    let total_bytes: usize = mip_payloads
        .iter()
        .map(|m| m.as_ref().map_or(0, Vec::len))
        .sum();
    let mut data = Vec::with_capacity(total_bytes);
    for mip in mip_payloads {
        data.extend_from_slice(&mip.context("missing skybox mip")?);
    }

    Ok(Some(SkyboxData {
        face_size,
        mip_levels: out_mips,
        brightness,
        tint,
        data,
    }))
}

fn rd_u32(d: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(p..p + 4)?.try_into().ok()?))
}

fn vtex_compressed_mip_sizes(hdr: &VtexHeader, data: &[u8]) -> Option<Vec<usize>> {
    let e = hdr
        .extra
        .iter()
        .find(|e| e.kind == EXTRA_COMPRESSED_MIP_SIZE)?;
    let count = rd_u32(data, e.offset + 4)? as usize;
    let mut sizes = Vec::with_capacity(count);
    for i in 0..count {
        sizes.push(rd_u32(data, e.offset + 8 + i * 4)? as usize);
    }
    Some(sizes)
}

fn bc7_mip_size(w: u32, h: u32) -> usize {
    (w as usize).div_ceil(4) * (h as usize).div_ceil(4) * 16
}

fn extract_vtex_mip_raw(
    hdr: &VtexHeader,
    data: &[u8],
    target_level: u32,
    expected_uncompressed: usize,
) -> Result<Vec<u8>> {
    let mips = hdr.num_mip_levels.max(1) as u32;
    let target_level = target_level.min(mips - 1);
    let compressed_sizes = vtex_compressed_mip_sizes(hdr, data);

    let mut on_disk = Vec::with_capacity(mips as usize);
    for level in 0..mips {
        let w = (u32::from(hdr.width) >> level).max(1);
        let h = (u32::from(hdr.height) >> level).max(1);
        let unc = bc7_mip_size(w, h);
        let stored = compressed_sizes
            .as_ref()
            .and_then(|s| s.get(level as usize).copied())
            .unwrap_or(unc);
        on_disk.push((unc, stored));
    }

    let mut cursor = hdr.data_offset;
    for level in (0..mips).rev() {
        let (unc, stored) = on_disk[level as usize];
        let slice = data
            .get(cursor..cursor + stored)
            .context("vtex mip data out of bounds")?;
        if level == target_level {
            let mut bytes = if stored != unc {
                lz4_flex::block::decompress(slice, unc)
                    .map_err(|e| anyhow::anyhow!("vtex lz4 decompress: {e}"))?
            } else {
                slice.to_vec()
            };
            anyhow::ensure!(
                bytes.len() >= expected_uncompressed,
                "vtex mip too short: {} < {}",
                bytes.len(),
                expected_uncompressed
            );
            bytes.truncate(expected_uncompressed);
            return Ok(bytes);
        }
        cursor += stored;
    }
    anyhow::bail!("Requested mip {target_level} not found")
}

/// Extract one atlas layer directly from a square BC7 `.vtex_c`.
fn try_extract_bc7_512_chain(hdr: &VtexHeader, data: &[u8]) -> Option<Vec<u8>> {
    if hdr.format != VtexFormat::Bc7 {
        return None;
    }
    let w = u32::from(hdr.width);
    let h = u32::from(hdr.height);
    if w != h {
        return None;
    }
    let total_bytes: usize = (0..BC7_MIPS)
        .map(|m| bc7_mip_size((BC7_PAGE_SIZE >> m).max(1), (BC7_PAGE_SIZE >> m).max(1)))
        .sum();

    // Solid 4x4 BC7 texture: tile its single 16-byte block across all mips.
    if w == 4 && h == 4 {
        let block = extract_vtex_mip_raw(hdr, data, 0, 16).ok()?;
        let mut out = Vec::with_capacity(total_bytes);
        for _ in 0..(total_bytes / 16) {
            out.extend_from_slice(&block);
        }
        return Some(out);
    }

    if w < BC7_PAGE_SIZE || !w.is_power_of_two() {
        return None;
    }
    let start_level = (w / BC7_PAGE_SIZE).trailing_zeros();
    let mips = hdr.num_mip_levels.max(1) as u32;
    if start_level >= mips {
        return None;
    }

    let compressed_sizes = vtex_compressed_mip_sizes(hdr, data);
    // VTEX stores the smallest level first. Borrow the selected payloads in
    // atlas order, but still bounds-check every mip, including discarded ones.
    let mut levels = [None; BC7_MIPS as usize];
    let mut cursor = hdr.data_offset;
    for level in (0..mips).rev() {
        let dim = w.checked_shr(level)?.max(1);
        let stored = compressed_sizes
            .as_ref()
            .and_then(|s| s.get(level as usize).copied())
            .unwrap_or_else(|| bc7_mip_size(dim, dim));
        let end = cursor.checked_add(stored)?;
        let slice = data.get(cursor..end)?;
        cursor = end;
        if (start_level..start_level + BC7_MIPS).contains(&level) {
            levels[(level - start_level) as usize] = Some(slice);
        }
    }

    let mut out = Vec::with_capacity(total_bytes);
    let mut last_mip = None;
    for (mip, payload) in levels.into_iter().enumerate() {
        let dim = (BC7_PAGE_SIZE >> mip).max(1);
        let expected = bc7_mip_size(dim, dim);
        if let Some(slice) = payload {
            let start = out.len();
            if slice.len() == expected {
                out.extend_from_slice(slice);
                last_mip = Some(start);
                continue;
            }
            out.resize(start + expected, 0);
            let written = lz4_flex::block::decompress_into(slice, &mut out[start..]).ok()?;
            if written == expected {
                last_mip = Some(start);
                continue;
            }
            // A valid but short decode is a missing level, not a partial mip.
            out.truncate(start);
        }
        // Fill missing levels from the previous complete mip's first BC7 block.
        let previous = last_mip?;
        for _ in 0..(expected / 16) {
            out.extend_from_within(previous..previous + 16);
        }
    }
    Some(out)
}

fn build_rgba8_256_chain(hdr: &VtexHeader, data: &[u8]) -> Option<Vec<u8>> {
    Some(rgba_mip_chain(decode_tile(hdr, data)?, RGBA_PAGE_SIZE))
}

fn decode_tile(hdr: &VtexHeader, data: &[u8]) -> Option<Vec<u8>> {
    let decoded = hdr.decode_preview(data, RGBA_PAGE_SIZE).ok()?;
    let current = if decoded.width == RGBA_PAGE_SIZE && decoded.height == RGBA_PAGE_SIZE {
        decoded.rgba
    } else {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_raw(decoded.width, decoded.height, decoded.rgba)?;
        image::imageops::resize(&img, RGBA_PAGE_SIZE, RGBA_PAGE_SIZE, FilterType::Triangle)
            .into_raw()
    };

    Some(current)
}

fn rgba_mip_chain(mut current: Vec<u8>, mut dim: u32) -> Vec<u8> {
    // Rgba8UnormSrgb: average RGB in linear light, but leave alpha linear.
    // Decoding half-byte boundaries lets us round back to sRGB without a pow
    // per output channel. Scale linear light so ties in the sRGB toe are exact.
    struct SrgbTables {
        linear: [f64; 256],
        round_up: [f64; 255],
    }
    static TABLES: std::sync::LazyLock<SrgbTables> = std::sync::LazyLock::new(|| {
        let decode = |code: f64| {
            let s = code / 255.0;
            if s <= 0.04045 {
                code
            } else {
                ((s + 0.055) / 1.055).powf(2.4) * (12.92 * 255.0)
            }
        };
        SrgbTables {
            linear: std::array::from_fn(|i| decode(i as f64)),
            round_up: std::array::from_fn(|i| decode(i as f64 + 0.5)),
        }
    });
    let tables = &*TABLES;
    let mut out = Vec::with_capacity((dim * dim * 4 * 4 / 3) as usize);
    for _ in 0..RGBA_MIPS {
        out.extend_from_slice(&current);
        if dim == 1 {
            break;
        }
        let next_dim = (dim / 2).max(1);
        let mut next = vec![0u8; (next_dim * next_dim * 4) as usize];
        for y in 0..next_dim {
            for x in 0..next_dim {
                let mut rgb = [0.0; 3];
                let mut alpha = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(dim - 1);
                        let sy = (y * 2 + dy).min(dim - 1);
                        let idx = ((sy * dim + sx) * 4) as usize;
                        for c in 0..3 {
                            rgb[c] += tables.linear[current[idx + c] as usize];
                        }
                        alpha += u32::from(current[idx + 3]);
                    }
                }
                let dst = ((y * next_dim + x) * 4) as usize;
                for c in 0..3 {
                    let mean = rgb[c] * 0.25;
                    next[dst + c] = tables.round_up.partition_point(|&edge| edge <= mean) as u8;
                }
                next[dst + 3] = ((alpha + 2) / 4) as u8;
            }
        }
        current = next;
        dim = next_dim;
    }
    out
}

fn solid_white_rgba_chain() -> Vec<u8> {
    let total: usize = (0..RGBA_MIPS)
        .map(|m| {
            let d = (RGBA_PAGE_SIZE >> m).max(1) as usize;
            d * d * 4
        })
        .sum();
    vec![255u8; total]
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedMaterial {
    recipe: Option<Arc<layers::Recipe>>,
    pub(crate) skip: bool,
    pub(crate) page_idx: usize,
    pub(crate) layer: u8,
    pub(crate) mask: bool,
    pub(crate) alpha_cutoff_u8: u8,
    pub(crate) double_sided: bool,
    pub(crate) depth_bias: i32,
    /// None for non-overlay shaders; otherwise the authored occlusion flag.
    pub(crate) overlay_writes_occlusion: Option<bool>,
    pub(crate) unlit: bool,
    pub(crate) tint: [f32; 4],
    pub(crate) use_vertex_color: bool,
    pub(crate) vertex_color_strength: f32,
}

pub(crate) struct MaterialAtlasBuilder {
    core_vpk: Option<Arc<VpkArchive>>,
    bc7_pages: Vec<Vec<Vec<u8>>>,
    rgba_pages: Vec<Vec<Vec<u8>>>,
    tex_to_slot: HashMap<String, (bool, usize, u8)>, // (is_bc7, kind_page_idx, layer)
    mat_cache: HashMap<String, ResolvedMaterial>,
    layers: layers::TileCache,
}

impl MaterialAtlasBuilder {
    pub(crate) fn new() -> Self {
        // Reserve RGBA page 0, layer 0 as solid white fallback.
        Self {
            core_vpk: crate::vpk::shared_core_pak01(),
            bc7_pages: Vec::new(),
            rgba_pages: vec![vec![solid_white_rgba_chain()]],
            tex_to_slot: HashMap::new(),
            mat_cache: HashMap::new(),
            layers: layers::TileCache::default(),
        }
    }

    fn push_bc7(&mut self, chain: Vec<u8>) -> (bool, usize, u8) {
        if self
            .bc7_pages
            .last()
            .is_none_or(|p| p.len() >= MAX_LAYERS_PER_PAGE)
        {
            self.bc7_pages.push(Vec::new());
        }
        let page_idx = self.bc7_pages.len() - 1;
        let layer = self.bc7_pages[page_idx].len() as u8;
        self.bc7_pages[page_idx].push(chain);
        (true, page_idx, layer)
    }

    fn push_rgba(&mut self, chain: Vec<u8>) -> (bool, usize, u8) {
        if self
            .rgba_pages
            .last()
            .is_none_or(|p| p.len() >= MAX_LAYERS_PER_PAGE)
        {
            self.rgba_pages.push(Vec::new());
        }
        let page_idx = self.rgba_pages.len() - 1;
        let layer = self.rgba_pages[page_idx].len() as u8;
        self.rgba_pages[page_idx].push(chain);
        (false, page_idx, layer)
    }

    fn extract_material_asset(
        &self,
        path: &str,
        pak_vpk: &VpkArchive,
        map_vpk: &VpkArchive,
    ) -> source2_model::Result<Vec<u8>> {
        pak_vpk
            .extract_entry(path)
            .or_else(|_| map_vpk.extract_entry(path))
            // Some materials used by Midtown (including the black solids) are
            // authored in game/core instead of the game-specific archives.
            .or_else(|err| match &self.core_vpk {
                Some(core) => core.extract_entry(path),
                None => Err(err),
            })
    }

    fn resolve_texture(
        &mut self,
        tex_path: &str,
        pak_vpk: &VpkArchive,
        map_vpk: &VpkArchive,
        cache_input: bool,
    ) -> (bool, usize, u8) {
        let mut norm = tex_path.replace('\\', "/").to_ascii_lowercase();
        if !norm.ends_with("_c") && norm.ends_with(".vtex") {
            norm.push_str("_c");
        }
        if let Some(&slot) = self.tex_to_slot.get(&norm) {
            return slot;
        }
        let slot = (|| -> Option<(bool, usize, u8)> {
            let bytes = self.extract_material_asset(&norm, pak_vpk, map_vpk).ok()?;
            let res = Resource::parse(bytes).ok()?;
            let hdr = VtexHeader::parse(&res).ok()?;
            if cache_input {
                self.layers.prime(&norm, &hdr, &res.data);
            }
            if let Some(chain) = try_extract_bc7_512_chain(&hdr, &res.data) {
                return Some(self.push_bc7(chain));
            }
            if let Some(chain) = build_rgba8_256_chain(&hdr, &res.data) {
                return Some(self.push_rgba(chain));
            }
            None
        })()
        .unwrap_or((false, 0, 0)); // solid white fallback
        self.tex_to_slot.insert(norm, slot);
        slot
    }

    /// Resolve a material path into its atlas slot & render flags.
    /// Note: `page_idx` is a temporary tagged index; call `finalize()` to get unified page indices.
    pub(crate) fn resolve_material(
        &mut self,
        mat_path: &str,
        pak_vpk: &VpkArchive,
        map_vpk: &VpkArchive,
    ) -> ResolvedMaterial {
        let mut norm = mat_path.replace('\\', "/").to_ascii_lowercase();
        if !norm.ends_with("_c") && norm.ends_with(".vmat") {
            norm.push_str("_c");
        }
        if let Some(cached) = self.mat_cache.get(&norm) {
            return cached.clone();
        }
        let resolved = self.parse_material(&norm, pak_vpk, map_vpk);
        self.mat_cache.insert(norm, resolved.clone());
        resolved
    }

    fn parse_material(
        &mut self,
        norm: &str,
        pak_vpk: &VpkArchive,
        map_vpk: &VpkArchive,
    ) -> ResolvedMaterial {
        let fallback = ResolvedMaterial {
            recipe: None,
            skip: false,
            page_idx: 0, // RGBA page 0 (tagged with high bit 0)
            layer: 0,
            mask: false,
            alpha_cutoff_u8: 0,
            double_sided: false,
            depth_bias: 0,
            overlay_writes_occlusion: None,
            unlit: false,
            tint: [1.0; 4],
            use_vertex_color: false,
            vertex_color_strength: 1.0,
        };
        if norm.starts_with("materials/tools/")
            || norm.contains("toolsnodraw")
            || norm.contains("toolsclip")
            || norm.contains("toolsinvisible")
            || norm.contains("toolstrigger")
            || norm.contains("toolsblocklight")
            || norm.contains("toolsskybox")
            || norm.contains("toolsplayerclip")
            || norm.contains("toolsnpcclip")
            || norm.contains("toolsoccluder")
            || norm.contains("toolsskip")
            // Animated/additive sky smoke, fog planes, and searchlight cones cannot render
            // cleanly in the static opaque/cutout cluster pass and appear as solid slabs.
            || norm.contains("fog_plane_test")
            || norm.contains("chimney_smoke")
            || norm.contains("campus_smoke_animated")
            || norm.contains("cloud_funnel")
            || norm.contains("funnelcloudtest")
            || norm.contains("abstract_additive_gradient")
            || norm.contains("vertcolor_gradient_glow")
            || norm.ends_with("/search_light.vmat_c")
        {
            return ResolvedMaterial {
                skip: true,
                ..fallback
            };
        }

        let Ok(bytes) = self.extract_material_asset(norm, pak_vpk, map_vpk) else {
            return fallback;
        };
        let Ok(res) = Resource::parse(bytes) else {
            return fallback;
        };
        let Some(data) = res.block_bytes("DATA") else {
            return fallback;
        };
        let Ok(kv) = kv3::parse(data) else {
            return fallback;
        };

        let shader = kv
            .get("m_shaderName")
            .and_then(KvValue::as_string)
            .unwrap_or("")
            .to_ascii_lowercase();
        // The cheap black shader has no albedo texture by design. Reuse the
        // white atlas slot with a black tint, rather than painting it white.
        if shader == "black.vfx" {
            return ResolvedMaterial {
                tint: [0.0, 0.0, 0.0, 1.0],
                ..fallback
            };
        }
        if shader == "tools_solid.vfx"
            || shader == "tools_generic.vfx"
            || shader == "sky.vfx"
            || shader == "cosmic_veil.vfx"
        {
            return ResolvedMaterial {
                skip: true,
                ..fallback
            };
        }

        let int_param = |name: &str| -> i64 {
            kv.get("m_intParams")
                .and_then(KvValue::as_array)
                .and_then(|arr| {
                    arr.iter().find_map(|p| {
                        let k = p.get("m_name").and_then(KvValue::as_string)?;
                        k.eq_ignore_ascii_case(name)
                            .then(|| p.get("m_nValue").and_then(KvValue::as_i64))
                            .flatten()
                    })
                })
                .unwrap_or(0)
        };
        let float_param = |name: &str| -> Option<f32> {
            kv.get("m_floatParams")
                .and_then(KvValue::as_array)
                .and_then(|arr| {
                    arr.iter().find_map(|p| {
                        let k = p.get("m_name").and_then(KvValue::as_string)?;
                        k.eq_ignore_ascii_case(name)
                            .then(|| match p.get("m_flValue") {
                                Some(KvValue::Float(f)) => Some(*f as f32),
                                Some(KvValue::Int(i)) => Some(*i as f32),
                                _ => None,
                            })
                            .flatten()
                    })
                })
        };

        let mut tint = [1.0f32; 4];
        let mut self_illum_tint: Option<[f32; 3]> = None;
        if let Some(vparams) = kv.get("m_vectorParams").and_then(KvValue::as_array) {
            for p in vparams {
                let name = p.get("m_name").and_then(KvValue::as_string).unwrap_or("");
                if name.eq_ignore_ascii_case("g_vColorTint")
                    || name.eq_ignore_ascii_case("g_vColorTint1")
                {
                    if let Some(arr) = p.get("m_value").and_then(KvValue::as_array) {
                        apply_vmat_rgb_tint(&mut tint, arr);
                    }
                } else if (name.eq_ignore_ascii_case("g_vSelfIllumTint")
                    || name.eq_ignore_ascii_case("g_vSelfIllumTint1"))
                    && let Some(arr) = p.get("m_value").and_then(KvValue::as_array)
                {
                    let mut si = [1.0f32; 4];
                    apply_vmat_rgb_tint(&mut si, arr);
                    self_illum_tint = Some([si[0], si[1], si[2]]);
                }
            }
        }

        let mut best_tex: Option<(String, &str)> = None;
        let mut best_score = i32::MIN;
        let params = kv.get("m_textureParams").and_then(KvValue::as_array);
        if let Some(tparams) = params {
            for p in tparams {
                let name = p
                    .get("m_name")
                    .and_then(KvValue::as_string)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let val = p.get("m_pValue").and_then(KvValue::as_string).unwrap_or("");
                if val.is_empty() {
                    continue;
                }
                let is_default_color = val
                    .to_ascii_lowercase()
                    .contains("materials/default/default_color");
                let mut score = 0;
                if name == "g_tcolor" || name == "g_tcolor1" || name == "g_talbedo" {
                    // When an environment_blend/layer material leaves g_tColor1 as
                    // default_color_tga and supplies a real g_tColorWorldOverlay /
                    // g_tColorOverlay (e.g. museum marble floors), let the overlay win.
                    score += if is_default_color { 80 } else { 300 };
                } else if name == "g_tcolora" || name == "g_tcolor0" {
                    score += 250;
                } else if name == "g_tcolorworldoverlay" || name == "g_tcoloroverlay" {
                    score += if is_default_color { 40 } else { 120 };
                } else if name == "g_tcolor2" || name == "g_tcolor3" {
                    score += 40;
                } else if name.contains("color") || name.contains("albedo") {
                    score += 100;
                } else {
                    score -= 200;
                }
                if name.contains("normal")
                    || name.contains("rough")
                    || name.contains("metal")
                    || name.contains("mask")
                    || name.contains("ao")
                    || name.contains("detail")
                    || name.contains("noise")
                    || name.contains("tint")
                    || name.contains("emissive")
                    || name.contains("illum")
                {
                    score -= 300;
                }
                if score > best_score && score > 0 {
                    best_score = score;
                    best_tex = Some((name, val));
                }
            }
        }

        let alpha_test = int_param("F_ALPHA_TEST") != 0;
        let translucent = int_param("F_TRANSLUCENT") != 0;
        let mask = alpha_test || translucent;
        let recipe = layers::Recipe::parse(norm, &shader, &kv, mask).map(Arc::new);
        let (is_bc7, kind_page, layer) = match best_tex {
            Some((name, tex)) => {
                resolve_color_slot(&name, tex, params.unwrap_or_default(), |path| {
                    self.resolve_texture(path, pak_vpk, map_vpk, recipe.is_some())
                })
            }
            None => (false, 0, 0),
        };
        // Encode BC7 pages with high bit set so we can remap cleanly in finalize().
        let tagged_page = if is_bc7 {
            kind_page | (1usize << 31)
        } else {
            kind_page
        };

        let alpha_cutoff_u8 = vmat_alpha_cutoff(&shader, alpha_test, translucent, float_param);
        let double_sided = int_param("F_RENDER_BACKFACES") != 0
            || int_param("F_TWO_SIDED") != 0
            || shader.contains("foliage")
            || mask;
        let overlay_writes_occlusion =
            (shader == "citadel_overlay.vfx").then(|| int_param("F_WRITE_OCCLUSION") != 0);
        if overlay_writes_occlusion == Some(false) && !mask {
            tint[3] = layers::overlay_alpha(&kv).unwrap_or(1.0);
        }
        let depth_bias = if overlay_writes_occlusion.is_some()
            || int_param("F_DEPTHBIAS") != 0
            || int_param("F_DEPTH_BIAS") != 0
        {
            64
        } else {
            0
        };
        // Source 2 `pbr.vfx` sets `F_SELF_ILLUM = 1` on many regular lit props (statues,
        // foliage, truck windows) that only have a small masked emissive detail. Treating
        // all `F_SELF_ILLUM` materials as fully unlit blows them out to bright HDR white.
        let self_illum = int_param("F_SELF_ILLUM") != 0;
        let is_emissive_surface = norm.contains("illum")
            || norm.contains("emissive")
            || norm.contains("neon")
            || norm.contains("glow")
            || norm.contains("bulb")
            || norm.contains("flame")
            || norm.contains("lamp")
            || norm.contains("lantern")
            || norm.contains("sign")
            || norm.contains("sconce")
            || norm.contains("portal")
            || norm.contains("runes")
            || norm.contains("waveform")
            || norm.contains("emi_")
            || norm.contains("_light_");
        let unlit = int_param("F_UNLIT") != 0
            || shader.contains("unlit")
            || shader.contains("selfillum")
            || (self_illum && is_emissive_surface);
        if self_illum
            && unlit
            && let Some(si) = self_illum_tint
            && (si[0] < 0.99 || si[1] < 0.99 || si[2] < 0.99)
        {
            for c in 0..3 {
                tint[c] *= si[c];
            }
        }
        // Environment layer paint is TEXCOORD4, independent of COLOR0.
        // Do not turn on generic vertex tint for masked environment materials.
        let use_vertex_color = !shader.contains("blend")
            && !shader.starts_with("environment_")
            && (int_param("F_VERTEX_COLOR") != 0 || int_param("F_PAINT_VERTEX_COLORS") != 0);
        let vertex_color_strength = float_param("g_fVertexColorStrength1").unwrap_or(1.0);

        ResolvedMaterial {
            recipe,
            skip: false,
            page_idx: tagged_page,
            layer,
            mask,
            alpha_cutoff_u8,
            double_sided,
            depth_bias,
            overlay_writes_occlusion,
            unlit,
            tint,
            use_vertex_color,
            vertex_color_strength,
        }
    }

    pub(crate) fn remap_page_index(&self, tagged: usize) -> usize {
        if (tagged & (1usize << 31)) != 0 {
            tagged & !(1usize << 31)
        } else {
            self.bc7_pages.len() + tagged
        }
    }

    pub(crate) fn finalize(self) -> Vec<TextureArrayData> {
        let mut pages = Vec::with_capacity(self.bc7_pages.len() + self.rgba_pages.len());
        for layers in self.bc7_pages {
            let count = layers.len() as u32;
            let total: usize = layers.iter().map(Vec::len).sum();
            let mut data = Vec::with_capacity(total);
            for l in layers {
                data.extend_from_slice(&l);
            }
            pages.push(TextureArrayData {
                width: BC7_PAGE_SIZE,
                height: BC7_PAGE_SIZE,
                layers: count,
                mip_levels: BC7_MIPS,
                is_bc7: true,
                data,
            });
        }
        for layers in self.rgba_pages {
            let count = layers.len() as u32;
            let total: usize = layers.iter().map(Vec::len).sum();
            let mut data = Vec::with_capacity(total);
            for l in layers {
                data.extend_from_slice(&l);
            }
            pages.push(TextureArrayData {
                width: RGBA_PAGE_SIZE,
                height: RGBA_PAGE_SIZE,
                layers: count,
                mip_levels: RGBA_MIPS,
                is_bc7: false,
                data,
            });
        }
        pages
    }
}

/// The first ranked texture can reference a missing or unsupported VTEX.
/// Retry only the same channel, never an adjacent layer, mask or normal.
/// A compressed page's first layer is real; only RGBA (0,0) is fallback.
fn resolve_color_slot(
    name: &str,
    primary: &str,
    params: &[KvValue],
    mut lookup: impl FnMut(&str) -> (bool, usize, u8),
) -> (bool, usize, u8) {
    const WHITE: (bool, usize, u8) = (false, 0, 0);
    let first = lookup(primary);
    if first != WHITE {
        return first;
    }
    let base = |s: &str| matches!(s, "g_tcolor" | "g_talbedo" | "g_tbasecolor");
    for param in params {
        let (Some(key), Some(path)) = (
            param.get("m_name").and_then(KvValue::as_string),
            param.get("m_pValue").and_then(KvValue::as_string),
        ) else {
            continue;
        };
        if path.is_empty() || path.eq_ignore_ascii_case(primary) {
            continue;
        }
        if key.eq_ignore_ascii_case(name) || (base(name) && base(&key.to_ascii_lowercase())) {
            let slot = lookup(path);
            if slot != WHITE {
                return slot;
            }
        }
    }
    WHITE
}

fn vmat_alpha_cutoff(
    shader: &str,
    alpha_test: bool,
    translucent: bool,
    float_param: impl Fn(&str) -> Option<f32>,
) -> u8 {
    let cutoff = if alpha_test {
        // Midtown PBR cutouts store their base layer's reference with a 1 suffix.
        match (shader, float_param("g_flAlphaTestReference")) {
            ("pbr.vfx", None) => float_param("g_flAlphaTestReference1"),
            (_, reference) => reference,
        }
        .unwrap_or(0.5)
    } else if translucent {
        0.25
    } else {
        0.0
    };
    (cutoff.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn apply_vmat_rgb_tint(tint: &mut [f32; 4], values: &[KvValue]) {
    // VMAT color tint W is shader data, not opacity. Object and vertex alpha are separate.
    for (dst, src) in tint[..3].iter_mut().zip(values) {
        match src {
            KvValue::Float(f) => *dst = *f as f32,
            KvValue::Int(n) => *dst = *n as f32,
            _ => {}
        }
    }
}

#[cfg(test)]
#[test]
fn missing_albedo_retries_aliases_without_borrowing_a_mask_or_another_layer() {
    let param = |name: &str, path: &str| KvValue::Object(std::collections::BTreeMap::from([
        ("m_name".into(), KvValue::String(name.into())),
        ("m_pValue".into(), KvValue::String(path.into())),
    ]));
    let params = [
        param("g_tColor", "missing"),
        param("g_tColorMask", "mask"),
        param("g_tColor1", "other"),
        param("g_tAlbedo", "base"),
        param("g_tBaseColor", "unnecessary"),
    ];
    let mut queried = Vec::new();
    let slot = resolve_color_slot("g_tcolor", "missing", &params, |path| {
        queried.push(path.to_owned());
        (path == "base", 0, 0)
    });
    assert_eq!(queried, ["missing", "base"]);
    assert_eq!(slot, (true, 0, 0));
    let slot = resolve_color_slot("g_tcolor1", "other", &params, |path| {
        assert_eq!(path, "other");
        (false, 0, 0)
    });
    assert_eq!(slot, (false, 0, 0));
}

#[cfg(test)]
mod rgba_mip_tests {
    use super::*;

    #[test]
    fn midtown_layer_9_filters_in_linear_light() {
        // Midtown v14 albedo-2.bin, layer 9, top-left footprint of the 4 -> 2 mip.
        let mut mip = vec![0; 4 * 4 * 4];
        mip[..8].copy_from_slice(&[117, 131, 225, 255, 70, 86, 215, 255]);
        mip[16..24].copy_from_slice(&[138, 152, 226, 255, 100, 116, 215, 255]);
        let chain = rgba_mip_chain(mip, 4);
        assert_eq!(&chain[64..68], &[110, 124, 220, 255]);
    }

    #[test]
    fn half_white_is_srgb_188_and_base_is_unchanged() {
        let mip = [0, 0, 0, 255, 255, 255, 255, 255].repeat(2);
        let chain = rgba_mip_chain(mip.clone(), 2);
        assert_eq!(&chain[..16], &mip);
        assert_eq!(&chain[16..], &[188, 188, 188, 255]);
    }

    #[test]
    fn alpha_is_averaged_as_bytes_and_rounded_half_up() {
        for (sum, expected) in [(1, 0), (2, 1), (3, 1), (255, 64)] {
            let mut mip = vec![0; 16];
            mip[3] = sum;
            assert_eq!(rgba_mip_chain(mip, 2)[19], expected);
        }
    }

    #[test]
    fn rgb_rounds_to_nearest_encoded_byte_not_nearest_linear_code() {
        let mip = vec![0, 10, 0, 255, 0, 10, 0, 255, 1, 11, 0, 255, 1, 11, 174, 255];
        let chain = rgba_mip_chain(mip, 2);
        // Re-encoded means: 0.5, 10.508337..., 91.500463... in byte units.
        // The last mean is closer to code 91 in linear light but rounds to 92.
        assert_eq!(&chain[16..], &[1, 11, 92, 255]);
    }

    #[test]
    fn solid_color_survives_every_level() {
        let pixel = [1, 11, 253, 127];
        let mip = pixel.repeat((RGBA_PAGE_SIZE * RGBA_PAGE_SIZE) as usize);
        let chain = rgba_mip_chain(mip, RGBA_PAGE_SIZE);
        assert_eq!(chain.len(), solid_white_rgba_chain().len());
        assert!(chain.chunks_exact(4).all(|p| p == pixel));
    }
}

#[cfg(test)]
mod bc7_tests {
    use super::*;
    use source2_model::vtex::ExtraData;

    // Stored lengths are indexed largest first, payloads laid out smallest first.
    fn fixture(width: u32, levels: &[&[u8]]) -> (VtexHeader, Vec<u8>) {
        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend_from_slice(&(levels.len() as u32).to_le_bytes());
        for level in levels {
            data.extend_from_slice(&(level.len() as u32).to_le_bytes());
        }
        let hdr = VtexHeader {
            version: 1,
            flags: 0,
            width: width as u16,
            height: width as u16,
            depth: 1,
            format: VtexFormat::Bc7,
            num_mip_levels: levels.len() as u8,
            extra: vec![ExtraData {
                kind: EXTRA_COMPRESSED_MIP_SIZE,
                offset: 0,
                size: data.len(),
            }],
            data_offset: data.len(),
            block_offset: 0,
        };
        for level in levels.iter().rev() {
            data.extend_from_slice(level);
        }
        (hdr, data)
    }

    fn layer_size() -> usize {
        (0..BC7_MIPS)
            .map(|m| (BC7_PAGE_SIZE as usize >> m).max(4).pow(2))
            .sum()
    }

    #[test]
    fn mixed_mips_match_source_bytes_and_validate_discarded_levels() {
        let size = BC7_PAGE_SIZE as usize;
        let discarded = vec![0xab; 4 * size * size];
        let raw = vec![0x12; size * size];
        let second: Vec<u8> = (0..size * size / 4).map(|i| i as u8).collect();
        let compressed = lz4_flex::block::compress(&second);
        let short = lz4_flex::block::compress(&[0x67; 32]);
        let (hdr, mut data) = fixture(BC7_PAGE_SIZE * 2, &[&discarded, &raw, &compressed, &short]);
        let mut expected = raw;
        expected.extend_from_slice(&second);
        // A short decode and the absent tail both reuse the last complete first block.
        expected.extend(second[..16].repeat((layer_size() - expected.len()) / 16));
        assert_eq!(try_extract_bc7_512_chain(&hdr, &data), Some(expected));

        data.pop();
        assert!(try_extract_bc7_512_chain(&hdr, &data).is_none());
    }

    #[test]
    fn malformed_or_short_first_mip_cannot_seed_a_layer() {
        let short = lz4_flex::block::compress(&[0x45; 32]);
        for payload in [&[0xff][..], &short] {
            let (hdr, data) = fixture(BC7_PAGE_SIZE, &[payload]);
            assert!(try_extract_bc7_512_chain(&hdr, &data).is_none());
            assert!(extract_vtex_mip_raw(&hdr, &data, 0, 64).is_err());
        }
    }

    #[test]
    fn solid_block_tiles_exactly_and_single_mip_extraction_honors_length() {
        let block = [0x93; 16];
        let (hdr, data) = fixture(4, &[&block]);
        let expected = block.repeat(layer_size() / 16);
        assert_eq!(try_extract_bc7_512_chain(&hdr, &data), Some(expected));
        assert_eq!(extract_vtex_mip_raw(&hdr, &data, 0, 8).unwrap(), block[..8]);
        assert!(extract_vtex_mip_raw(&hdr, &data, 0, 17).is_err());
    }

    #[test]
    fn midtown_sigil_matches_individually_extracted_source_mips() {
        let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
            return;
        };
        let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
        let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");
        let mut atlas = MaterialAtlasBuilder::new();
        atlas.resolve_material("materials/overlays/sigil_markings_01.vmat", &pak, &map);
        let (path, &(bc7, page, layer)) = atlas.tex_to_slot.iter().next().expect("sigil texture");
        assert!(bc7);
        let res = Resource::parse(pak.extract_entry(path).unwrap()).unwrap();
        let hdr = VtexHeader::parse(&res).unwrap();
        let first = (u32::from(hdr.width) / BC7_PAGE_SIZE).ilog2();
        let mut expected = Vec::new();
        for mip in 0..BC7_MIPS {
            let level = (first + mip).min(u32::from(hdr.num_mip_levels) - 1);
            let len = (BC7_PAGE_SIZE as usize >> mip).max(4).pow(2);
            expected.extend(extract_vtex_mip_raw(&hdr, &res.data, level, len).unwrap());
        }
        assert_eq!(atlas.bc7_pages[page][usize::from(layer)], expected);
    }
}

#[cfg(test)]
#[test]
fn vmat_rgb_tint_w_is_not_opacity() {
    for w in [0.0, 0.25, 1.0] {
        let mut tint = [1.0; 4];
        apply_vmat_rgb_tint(
            &mut tint,
            &[
                KvValue::Float(0.5),
                KvValue::Int(0),
                KvValue::Float(0.75),
                KvValue::Float(w),
            ],
        );
        assert_eq!(tint, [0.5, 0.0, 0.75, 1.0]);
    }
}

#[cfg(test)]
#[test]
fn midtown_resolves_core_black_materials() {
    let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
        return;
    };
    let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");
    let mut atlas = MaterialAtlasBuilder::new();

    const MAT: &str = "materials/models/solids/black.vmat_c";
    const TEX: &str = "materials/models/solids/black_color_tga_3c3d2e3d.vtex_c";
    const CHEAP: &str = "materials/dev/black_cheap.vmat_c";

    let core = atlas.core_vpk.as_ref().expect("open installed core VPK");
    assert!(core.extract_entry(MAT).is_ok());
    assert!(core.extract_entry(TEX).is_ok());
    assert!(core.extract_entry(CHEAP).is_ok());

    // Current Midtown references these from core. Should a future game build
    // also ship them in Citadel, the material must still resolve normally.
    let material = atlas.resolve_material(MAT, &pak, &map);
    assert!(!material.skip);
    assert_ne!(
        (material.page_idx, material.layer),
        (0, 0),
        "reserved white fallback"
    );
    let &(is_bc7, page, layer) = atlas
        .tex_to_slot
        .get(TEX)
        .expect("resolve black color texture");
    let chain = if is_bc7 {
        &atlas.bc7_pages[page][usize::from(layer)]
    } else {
        &atlas.rgba_pages[page][usize::from(layer)]
    };
    assert_ne!(chain, &solid_white_rgba_chain());

    let cheap = atlas.resolve_material(CHEAP, &pak, &map);
    assert!(!cheap.skip && !cheap.mask);
    assert_eq!((cheap.page_idx, cheap.layer), (0, 0));
    assert_eq!(cheap.tint, [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(atlas.tex_to_slot.len(), 1, "no extra texture for black.vfx");
}

#[cfg(test)]
#[test]
fn alpha_test_reference_respects_shader_and_mask_mode() {
    let layered = |name: &str| match name {
        "g_flAlphaTestReference1" => Some(0.7),
        "g_flAlphaTestReference2" => Some(0.1),
        _ => None,
    };
    let both = |name: &str| match name {
        "g_flAlphaTestReference" => Some(0.4),
        _ => layered(name),
    };
    let second_only = |name: &str| (name == "g_flAlphaTestReference2").then_some(0.1);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", true, false, layered), 179);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", true, true, both), 102);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", true, false, second_only), 128);
    assert_eq!(vmat_alpha_cutoff("generic.vfx", true, false, layered), 128);
    assert_eq!(vmat_alpha_cutoff("generic.vfx", true, false, both), 102);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", false, true, layered), 64);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", false, false, layered), 0);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", true, false, |_| Some(-1.0)), 0);
    assert_eq!(vmat_alpha_cutoff("pbr.vfx", true, false, |_| Some(1.5)), 255);
}

#[cfg(test)]
#[test]
fn midtown_alpha_test_cutoffs_match_authored_references_and_packed_surfaces() {
    let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
        return;
    };
    let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");
    let mut atlas = MaterialAtlasBuilder::new();

    // Imported byte and 6-bit cutoff sampled by both the cluster and grid shaders.
    let expected = [
        ("materials/metal/grate01.vmat_c", 128, 32),
        ("materials/models/editor/editor_transparent.vmat_c", 128, 32),
        (
            "models/architecture/windows/materials/window_bars_a.vmat_c",
            28,
            7,
        ),
        ("materials/models/props_nature/leaves_01.vmat_c", 179, 44),
    ];
    let resolved = expected.map(|(path, _, _)| {
        let mat = atlas.resolve_material(path, &pak, &map);
        assert!(!mat.skip && mat.mask, "{path}");
        let packed = crate::preview_clusters_format::pack_norm_surf(
            [0.0, 1.0, 0.0],
            [mat.layer, mat.alpha_cutoff_u8, 1, u8::from(mat.unlit)],
        );
        (path, mat.alpha_cutoff_u8, (packed >> 24) & 0x3f)
    });
    assert_eq!(resolved, expected);
}

#[cfg(test)]
#[test]
fn midtown_preserves_the_authored_overlay_shader_and_occlusion_flag() {
    let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
        return;
    };
    let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");
    let mut atlas = MaterialAtlasBuilder::new();

    let regular = atlas.resolve_material("materials/overlays/sigil_markings_01.vmat", &pak, &map);
    assert_eq!(regular.overlay_writes_occlusion, Some(false));
    assert_eq!((regular.tint[3] * 255.).round(), 85.);
    assert_ne!((regular.page_idx, regular.layer), (0, 0));

    let writes = atlas.resolve_material("materials/overlays/drip_a.vmat", &pak, &map);
    assert_eq!(writes.overlay_writes_occlusion, Some(true));

    let plain = atlas.resolve_material("materials/models/solids/black.vmat", &pak, &map);
    assert_eq!(plain.overlay_writes_occlusion, None);
}

#[cfg(test)]
#[test]
fn midtown_uniform_coat_uses_real_secondary_vtex_and_reuses_the_atlas_tile() {
    let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
        return;
    };
    let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");
    let mut atlas = MaterialAtlasBuilder::new();
    let path = "materials/marble/museum/museum_marble_floor_01_white.vmat";
    let base = atlas.resolve_material(path, &pak, &map);
    let resolve = |atlas: &mut MaterialAtlasBuilder, paint| {
        let mat = atlas.resolve_draw(base.clone(), paint, &pak, &map);
        (mat.page_idx, mat.layer)
    };
    let original = (base.page_idx, base.layer);
    assert_ne!(original, (0, 0));
    assert_eq!(resolve(&mut atlas, None), original);
    assert_eq!(resolve(&mut atlas, Some([0, 0])), original);
    let slot = resolve(&mut atlas, Some([255, 0]));
    assert_ne!(slot, (0, 0));
    assert_ne!(slot, original);
    assert_eq!(resolve(&mut atlas, Some([255, 0])), slot);
    let bytes = &atlas.rgba_pages[slot.0][usize::from(slot.1)];
    let red = bytes[..128 * 128 * 4].iter().step_by(4).copied();
    assert!(red.clone().max().unwrap() > red.min().unwrap());
    // This VMAT has mask scale 0.233. It cannot share a unit-period bake.
    let mansion = atlas.resolve_material("materials/stone/stone_tile_01/stone_tile_01_mansion_01.vmat", &pak, &map);
    assert!(mansion.recipe.is_none());
}

#[cfg(test)]
#[test]
fn skybox_data_roundtrip_preserves_header_and_payload() {
    let src = SkyboxData {
        face_size: 4,
        mip_levels: 1,
        brightness: 1.25,
        tint: [0.9, 0.95, 1.0],
        data: vec![0x5A; 6 * 16],
    };
    let mut bytes = Vec::new();
    src.write_to(&mut bytes).expect("write skybox");
    let loaded = SkyboxData::read_from(&mut std::io::Cursor::new(&bytes)).expect("read skybox");
    assert_eq!(loaded.face_size, src.face_size);
    assert_eq!(loaded.mip_levels, src.mip_levels);
    assert_eq!(loaded.brightness, src.brightness);
    assert_eq!(loaded.tint, src.tint);
    assert_eq!(loaded.data, src.data);
}

#[cfg(test)]
#[test]
fn midtown_skybox_and_material_fixes() {
    let Ok((map_path, pak_path)) = crate::map_vpk::midtown_vpk_paths() else {
        return;
    };
    let map = VpkArchive::open(&map_path).expect("open Midtown VPK");
    let pak = VpkArchive::open(&pak_path).expect("open Citadel VPK");

    let sky = extract_skybox(&map, &pak)
        .expect("extract_skybox")
        .expect("Midtown env_sky cubemap");
    assert_eq!(sky.face_size, 512);
    assert_eq!(sky.mip_levels, 8);
    assert_eq!(sky.data.len(), 2_097_120);

    let mut atlas = MaterialAtlasBuilder::new();
    let cat = atlas.resolve_material(
        "models/heroes_staging/nano/cat_statue/materials/cat_statue.vmat",
        &pak,
        &map,
    );
    assert!(!cat.unlit, "cat_statue should remain lit");
    let truck_glass = atlas.resolve_material(
        "models/props_vehicles/materials/classic_truck_01_glass.vmat",
        &pak,
        &map,
    );
    assert!(!truck_glass.unlit, "classic_truck_01_glass should remain lit");
    let fairfax = atlas.resolve_material("models/factory/factory_fairfax_sign_01.vmat", &pak, &map);
    assert!(
        fairfax.unlit && fairfax.tint[0] > 0.9 && fairfax.tint[2] < 0.1,
        "fairfax sign should keep authored orange self-illum tint: {:?}",
        fairfax.tint
    );
    let fog = atlas.resolve_material("materials/effects/fog_plane_test_01.vmat", &pak, &map);
    assert!(fog.skip, "sky fog plane VFX card should be skipped");
    let marble = atlas.resolve_material(
        "materials/marble/museum/museum_marble_floor_01_red.vmat",
        &pak,
        &map,
    );
    assert!(
        !marble.skip && (marble.page_idx, marble.layer) != (0, 0),
        "museum_marble_floor_01_red should resolve its world overlay texture"
    );
}

#[cfg(test)]
mod slot_audit;
