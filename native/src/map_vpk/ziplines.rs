use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use source2_model::{
    Resource,
    kv3::{self, KvValue},
    vpk_extract::VpkArchive,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ZiplineRoute {
    pub(crate) lane: u8,
    pub(crate) color: Option<[f32; 3]>,
    pub(crate) points: Vec<[f32; 3]>,
}

fn kv_str<'a>(v: &'a KvValue, key: &str) -> Option<&'a str> {
    v.get(key).and_then(KvValue::as_string)
}

fn kv_f32_slice(v: &KvValue) -> Option<Vec<f32>> {
    let arr = v.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item {
            KvValue::Float(f) => out.push(*f as f32),
            KvValue::Int(i) => out.push(*i as f32),
            KvValue::UInt(u) => out.push(*u as f32),
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn extract_ziplines(map_vpk: &VpkArchive) -> Result<Vec<ZiplineRoute>> {
    let mut routes = Vec::new();
    for path in map_vpk
        .list_entries()
        .into_iter()
        .filter(|path| path.ends_with(".vents_c"))
    {
        let resource = Resource::parse(map_vpk.extract_entry(&path)?)?;
        let root = kv3::parse(resource.block_bytes("DATA").context("Entity lump data")?)?;
        let rows = root
            .get("m_entityKeyValues")
            .and_then(KvValue::as_array)
            .unwrap_or(&[]);
        for row in rows {
            let Some(values) = row.get("keyValues3Data").and_then(|r| r.get("values")) else {
                continue;
            };
            if kv_str(values, "classname") != Some("citadel_zipline_path") {
                continue;
            }
            let Some(origin) = values
                .get("origin")
                .and_then(kv_f32_slice)
                .filter(|v| v.len() == 3)
            else {
                continue;
            };
            let Some(nodes_str) = kv_str(values, "pathNodes") else {
                continue;
            };
            let lane: u8 = kv_str(values, "lane_number")
                .and_then(|v| v.parse().ok())
                .unwrap_or_default();
            let color = values
                .get("color_tint")
                .and_then(kv_f32_slice)
                .filter(|v| v.len() == 3)
                .map(|v| [v[0], v[1], v[2]]);
            let angles = values
                .get("angles")
                .and_then(kv_f32_slice)
                .unwrap_or_else(|| vec![0.0; 3]);
            let nodes: Vec<Vec<f32>> = nodes_str
                .split(']')
                .filter_map(|row| {
                    let (_, numbers) = row.rsplit_once('[')?;
                    let values: Vec<f32> = numbers
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .map(str::parse)
                        .collect::<std::result::Result<_, _>>()
                        .ok()?;
                    (values.len() == 9).then_some(values)
                })
                .collect();
            if nodes.len() < 2 {
                continue;
            }
            let (sin, cos) = angles.get(1).copied().unwrap_or(0.0).to_radians().sin_cos();
            let mut curve = Vec::<[f32; 3]>::new();
            for segment in nodes.windows(2) {
                let a = &segment[0];
                let b = &segment[1];
                let length =
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
                let steps = ((length / 110.0).ceil() as usize).clamp(3, 64);
                for step in (if curve.is_empty() { 0 } else { 1 })..=steps {
                    let t = step as f32 / steps as f32;
                    let rest = 1.0 - t;
                    let local: [f32; 3] = std::array::from_fn(|i| {
                        rest.powi(3) * a[i]
                            + 3.0 * rest.powi(2) * t * (a[i] + a[i + 6])
                            + 3.0 * rest * t.powi(2) * (b[i] + b[i + 3])
                            + t.powi(3) * b[i]
                    });
                    curve.push([
                        origin[0] + cos * local[0] - sin * local[1],
                        origin[1] + sin * local[0] + cos * local[1],
                        origin[2] + local[2],
                    ]);
                }
            }
            routes.push(ZiplineRoute {
                lane,
                color,
                points: curve,
            });
        }
    }
    anyhow::ensure!(!routes.is_empty(), "No zipline routes in Midtown entity lumps");
    Ok(routes)
}
