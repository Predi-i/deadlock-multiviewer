use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{fs, path::Path};

pub(super) fn run(args: &[String]) -> Result<()> {
    let [directory, manifest] = args else {
        bail!("Usage: mask-particle-textures <decoded-dir> <mask-list.json>")
    };
    let requests: Vec<Value> = serde_json::from_slice(&fs::read(manifest)?)?;
    for request in requests {
        let texture = request["texture"].as_str().context("missing texture")?;
        let mask = request["mask"].as_str().context("missing channel mask")?;
        let stem = texture_stem(texture)?;
        let source = Path::new(directory).join(stem);
        let name = source
            .file_name()
            .and_then(|part| part.to_str())
            .context("missing texture name")?;
        let parent = source.parent().context("missing texture directory")?;
        if !parent.is_dir() {
            continue;
        }
        for path in fs::read_dir(parent)? {
            let path = path?.path();
            let Some(frame) = path.file_stem().and_then(|part| part.to_str()) else {
                continue;
            };
            if path.extension().is_none_or(|ext| ext != "png")
                || frame.contains(".mask-")
                || (frame != name
                    && !frame
                        .strip_prefix(name)
                        .is_some_and(|suffix| suffix.starts_with("_seq")))
            {
                continue;
            }
            let mut image = image::open(&path)?.into_rgba8();
            for pixel in image.pixels_mut() {
                pixel.0 = channel(pixel.0, mask)?;
            }
            image.save(parent.join(format!("{frame}.mask-{mask}.png")))?;
        }
    }
    Ok(())
}

fn texture_stem(texture: &str) -> Result<&str> {
    let stem = texture
        .strip_suffix(".vtex")
        .context("expected a .vtex resource")?;
    ensure!(
        stem.split('/').all(|segment| !segment.is_empty()
            && !segment.ends_with('.')
            && segment
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))),
        "invalid texture path {texture}"
    );
    Ok(stem)
}

fn channel([r, g, b, a]: [u8; 4], mode: &str) -> Result<[u8; 4]> {
    let luma = ((u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000) as u8;
    let rgba = match mode {
        "a" => [255, 255, 255, a],
        "rgb" => [r, g, b, 255],
        "rgba_rgbalpha" => [r, g, b, luma],
        "a_rgbalpha" | "rgb_a_rgbalpha" => [255, 255, 255, luma],
        "r" => [r, r, r, 255],
        "g" => [g, g, g, 255],
        "b" => [b, b, b, 255],
        "ralpha" => [r; 4],
        "galpha" => [g; 4],
        "balpha" => [b; 4],
        "rgb_alphamask" | "rgb_rgbmask" => {
            let weight = if mode == "rgb_alphamask" { a } else { luma };
            let mix = |color| (255 - (255 - u16::from(color)) * u16::from(weight) / 255) as u8;
            [mix(r), mix(g), mix(b), 255]
        }
        _ => bail!("Unsupported particle texture mask {mode}"),
    };
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_only_keeps_coverage_and_discards_rgb() {
        assert_eq!(
            channel([45, 205, 231, 66], "a").unwrap(),
            [255, 255, 255, 66]
        );
    }

    #[test]
    fn authored_numbered_texture_paths_keep_their_basename() {
        assert_eq!(
            texture_stem("materials/particle/ghosts/ghost_anim.004.vtex").unwrap(),
            "materials/particle/ghosts/ghost_anim.004"
        );
        for path in [
            "../escape.vtex",
            "materials/./escape.vtex",
            "C:/escape.vtex",
            "/escape.vtex",
        ] {
            assert!(texture_stem(path).is_err());
        }
    }
}
