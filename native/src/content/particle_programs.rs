mod control_points;
mod rope;
mod streaming;
mod texture_inputs;
mod world;

pub(crate) use control_points::{ControlWrite, PointTransform};
pub(crate) use rope::RopeProfile;
pub(crate) use streaming::{Emission, StreamLayer, StreamPlans, StreamShape};

use crate::{TICKS_PER_SECOND, source2_resource::resource_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
    sync::Arc,
};

pub(crate) const PACK: &str = "combat/particles";
pub(crate) type CuePlans = BTreeMap<u64, Plan>;

#[derive(Default)]
pub(crate) struct FeedPlans {
    pub(crate) cues: CuePlans,
    pub(crate) streams: StreamPlans,
}

impl<const N: usize> From<[(u64, Plan); N]> for FeedPlans {
    fn from(entries: [(u64, Plan); N]) -> Self {
        Self {
            cues: entries.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedTrigger {
    Rope([i32; 2]),
    GunShot,
    World,
    WorldBurst,
}

#[derive(Clone, Copy)]
pub(crate) struct Plan {
    pub(crate) trigger: FeedTrigger,
    pub(crate) ticks: i32,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    Points,
    GunShot,
    Link,
    World,
    WorldBurst,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    trigger: Option<Trigger>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Rope,
    Trail,
    Sprite,
}

#[derive(Clone, Copy)]
pub(crate) struct Knot {
    pub(crate) at: f32,
    pub(crate) value: f32,
    pub(crate) tangents: Option<[f32; 2]>,
}

impl Knot {
    fn linear(at: f32, value: f32) -> Self {
        Self {
            at,
            value,
            tangents: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Layer {
    pub(crate) shape: Shape,
    pub(crate) textures: Vec<Vec<String>>,
    pub(crate) radius: f32,
    pub(crate) length: f32,
    pub(crate) seconds: f32,
    pub(crate) count: u32,
    pub(crate) gradient: Vec<(f32, [u8; 3])>,
    pub(crate) alpha_curve: Vec<Knot>,
    pub(crate) path_alpha: Vec<Knot>,
    pub(crate) rope_profile: Option<RopeProfile>,
    pub(crate) scale_curve: Vec<Knot>,
    pub(crate) renderer_scale: Vec<Knot>,
    pub(crate) gain: f32,
    pub(crate) max_screen_size: f32,
    pub(crate) size_fade: [f32; 2],
    pub(crate) sprite_facing: u8,
    pub(crate) additive: bool,
    pub(crate) uv: [f32; 2],
    pub(crate) delay: f32,
    pub(crate) scatter: f32,
    pub(crate) radius_from_point: bool,
    pub(crate) speed: f32,
    pub(crate) stream_only: bool,
}

pub(crate) struct Program {
    pub(crate) trigger: Trigger,
    pub(crate) layers: Vec<Layer>,
    plan: Option<Plan>,
    streams: Vec<StreamLayer>,
    unsupported: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct Catalog(pub(crate) BTreeMap<u64, Program>);

impl Catalog {
    pub(crate) fn load(assets: &Path) -> Result<Self> {
        let package = assets.join(PACK);
        let file = package.join("catalog.json");
        if !file.is_file() {
            return Ok(Self::default());
        }
        let entries: Vec<Entry> = serde_json::from_slice(&std::fs::read(file)?)?;
        let mut programs = BTreeMap::new();
        for entry in entries {
            ensure!(
                resource_path(&entry.source, ".vpcf"),
                "Invalid particle source {}",
                entry.source
            );
            let id = resource_id(&entry.source);
            ensure!(
                !programs.contains_key(&id),
                "Duplicate particle program {}",
                entry.source
            );
            match compile(&package, &entry) {
                Ok(program) => {
                    programs.insert(id, program);
                }
                Err(error) => eprintln!("Particle {}: {error:#}", entry.source),
            }
        }
        Ok(Self(programs))
    }

    pub(crate) fn plans(&self) -> FeedPlans {
        FeedPlans {
            cues: self
                .0
                .iter()
                .filter_map(|(&id, program)| Some((id, program.plan?)))
                .collect(),
            streams: self
                .0
                .iter()
                .filter(|(_, program)| !program.streams.is_empty())
                .map(|(&id, program)| (id, program.streams.clone().into()))
                .collect(),
        }
    }

    pub(crate) fn write_report(&self, path: &Path) -> Result<()> {
        use serde_json::json;
        let report: BTreeMap<_, _> = self.0.iter().map(|(id, program)| {
            let layers: Vec<_> = program.layers.iter().map(|layer| json!({
                "shape": match layer.shape { Shape::Rope => "rope", Shape::Trail => "trail", Shape::Sprite => "sprite" },
                "radius_inches": layer.radius, "seconds": layer.seconds, "delay": layer.delay,
                "additive": layer.additive, "uv": layer.uv, "source_texture": layer.textures[0][0],
                "max_screen_size": layer.max_screen_size, "size_fade": layer.size_fade, "tint_stops": layer.gradient,
            })).collect();
            (format!("{id:016x}"), json!({"layers": layers, "unsupported": program.unsupported}))
        }).collect();
        let file = std::fs::File::create_new(path)?;
        serde_json::to_writer_pretty(file, &report)?;
        Ok(())
    }

    pub(crate) fn write_runtime_catalog(&self, assets: &Path, output: &Path) -> Result<()> {
        let input = assets.join(PACK).join("catalog.json");
        let mut entries: Vec<Entry> = serde_json::from_slice(&std::fs::read(input)?)?;
        entries.retain(|entry| self.0.contains_key(&resource_id(&entry.source)));
        serde_json::to_writer_pretty(std::fs::File::create_new(output)?, &entries)?;
        Ok(())
    }
}

fn path_points(data: &Value) -> Option<[i32; 2]> {
    let path = ops(data, "m_Operators")
        .iter()
        .chain(ops(data, "m_Initializers"))
        .find(|op| {
            matches!(
                op["_class"].as_str(),
                Some(
                    "C_OP_MaintainSequentialPath"
                        | "C_INIT_CreateSequentialPathV2"
                        | "C_OP_LockToSavedSequentialPathV2"
                )
            )
        })?;
    let params = &path["m_PathParams"];
    let from = params["m_nStartControlPointNumber"].as_i64().unwrap_or(0) as i32;
    let to = params["m_nEndControlPointNumber"].as_i64().unwrap_or(0) as i32;
    (from != to).then_some([from, to])
}

fn compile(package: &Path, entry: &Entry) -> Result<Program> {
    let read = |path: &str| -> Result<Value> {
        ensure!(
            resource_path(path, ".vpcf"),
            "Invalid particle graph path {path}"
        );
        let data: Value =
            serde_json::from_slice(&std::fs::read(package.join(format!("{path}.json")))?)?;
        ensure!(
            data["_class"] == "CParticleSystemDefinition",
            "Invalid particle graph {path}"
        );
        Ok(data)
    };
    let root = read(&entry.source)?;
    let points = path_points(&root);
    let trigger = entry.trigger.unwrap_or_else(|| {
        if points.is_some()
            && ops(&root, "m_Renderers")
                .iter()
                .any(|op| op["_class"] == "C_OP_RenderRopes")
        {
            Trigger::Points
        } else if ops(&root, "m_Renderers")
            .iter()
            .any(|op| op["_class"] == "C_OP_RenderTrails")
        {
            Trigger::GunShot
        } else {
            Trigger::World
        }
    });
    let mut pending = VecDeque::from([(
        entry.source.clone(),
        0.,
        root,
        true,
        Arc::<[ControlWrite]>::from([]),
    )]);
    let mut visited = BTreeSet::new();
    let mut layers = Vec::new();
    let mut streams = Vec::new();
    let mut unsupported = BTreeSet::new();
    while let Some((path, delay, data, root, inherited_writes)) = pending.pop_front() {
        if !visited.insert(path.clone()) {
            continue;
        }
        if trigger == Trigger::World && data["m_bScreenSpaceEffect"] == true {
            unsupported.insert(format!("{path}: screen-space effect"));
            continue;
        }
        let writes = if trigger == Trigger::World {
            match control_points::compile(&data, delay * TICKS_PER_SECOND as f32, inherited_writes)
            {
                Ok(writes) => writes,
                Err(reason) => {
                    unsupported.insert(format!("{path}: {reason}"));
                    continue;
                }
            }
        } else {
            inherited_writes
        };
        let path_binding = path_points(&data);
        let point_burst = ops(&data, "m_Initializers")
            .iter()
            .any(|op| op["_class"] == "C_INIT_CreateWithinSphereTransform");
        let world_sprite =
            trigger == Trigger::World && writes.is_empty() && world::supports_world_sprite(&data);
        for (index, renderer) in ops(&data, "m_Renderers").iter().enumerate() {
            let class = renderer["_class"].as_str().unwrap_or("unknown renderer");
            if renderer["m_bDisableOperator"] == true {
                continue;
            }
            if renderer["m_bOnlyRenderInEffectsBloomPass"] == true {
                unsupported.insert(format!("{path}#{index}: bloom pass"));
                continue;
            }
            if trigger == Trigger::World && renderer["m_bRefract"] == true {
                unsupported.insert(format!("{path}#{index}: scene refraction"));
                continue;
            }
            let stream = (trigger == Trigger::World)
                .then(|| streaming::layer(&data, class))
                .flatten();
            let shape = match (trigger, class) {
                (Trigger::Points, "C_OP_RenderRopes") if path_binding == points => Shape::Rope,
                (Trigger::Link, "C_OP_RenderRopes") if path_binding.is_some() => Shape::Rope,
                (Trigger::GunShot, "C_OP_RenderTrails") if root => Shape::Trail,
                (Trigger::World, "C_OP_RenderSprites") if world_sprite => Shape::Sprite,
                (Trigger::World, "C_OP_RenderSprites") if stream.is_some() => Shape::Sprite,
                (Trigger::World, "C_OP_RenderRopes") if stream.is_some() => Shape::Rope,
                (Trigger::GunShot | Trigger::WorldBurst, "C_OP_RenderSprites") if point_burst => {
                    Shape::Sprite
                }
                _ => {
                    unsupported.insert(format!("{path}#{index}: {class} placement"));
                    continue;
                }
            };
            let additive = match renderer["m_nOutputBlendMode"].as_str() {
                None | Some("PARTICLE_OUTPUT_BLEND_MODE_ALPHA") => false,
                Some("PARTICLE_OUTPUT_BLEND_MODE_ADD") => true,
                Some(mode) => {
                    unsupported.insert(format!("{path}#{index}: {mode}"));
                    continue;
                }
            };
            let texture = match texture_inputs::select(renderer, trigger) {
                Ok((texture, warning)) => {
                    if let Some(warning) = warning {
                        unsupported.insert(format!("{path}#{index}: {warning}"));
                    }
                    texture
                }
                Err(reason) => {
                    unsupported.insert(format!("{path}#{index}: {reason}"));
                    continue;
                }
            };
            match compile_layer(
                package,
                &data,
                renderer,
                shape,
                texture,
                world_sprite || stream.is_some(),
            ) {
                Ok(mut layer) => {
                    layer.delay = delay;
                    layer.additive = additive;
                    if let Some((stream_shape, emission, begin)) = stream {
                        let legacy_world = world_sprite && shape == Shape::Sprite;
                        layer.stream_only = !legacy_world;
                        streams.push(StreamLayer {
                            layer: layers.len(),
                            shape: stream_shape,
                            emission,
                            delay: (delay + begin) * TICKS_PER_SECOND as f32,
                            lifetime: layer.seconds * TICKS_PER_SECOND as f32,
                            max_live: data["m_nMaxParticles"]
                                .as_i64()
                                .unwrap_or(1000)
                                .clamp(1, 32) as u32,
                            // World-origin bursts already have a legacy cue. The stream
                            // handles that same graph only when it is entity-attached.
                            attached_only: legacy_world,
                            writes: writes.clone(),
                        });
                    }
                    layers.push(layer);
                }
                Err(error) => {
                    unsupported.insert(format!("{path}#{index}: {error:#}"));
                }
            }
        }
        for child in ops(&data, "m_Children") {
            if child["m_bDisableChild"] == true {
                continue;
            }
            if let Some(name) = child["m_ChildRef"].as_str() {
                if trigger == Trigger::World
                    && (child["m_bEndCap"] == true
                        || child["m_nGroupID"].as_i64().unwrap_or(0) != 0)
                {
                    unsupported.insert(format!("{name}: gated child"));
                    continue;
                }
                if visited.contains(name) {
                    continue;
                }
                match read(name) {
                    Ok(data) => pending.push_back((
                        name.to_owned(),
                        delay + number(&child["m_flDelay"], 0.).max(0.),
                        data,
                        false,
                        writes.clone(),
                    )),
                    Err(error) => {
                        unsupported.insert(format!("{name}: {error:#}"));
                    }
                }
            }
        }
    }
    ensure!(
        !layers.is_empty(),
        "No supported textured render layers: {unsupported:?}"
    );
    let ticks = (layers
        .iter()
        .map(|layer| layer.delay + layer.seconds)
        .fold(0., f32::max)
        * TICKS_PER_SECOND as f32)
        .ceil() as i32;
    let plan = match trigger {
        Trigger::Points => Some(Plan {
            trigger: FeedTrigger::Rope(points.context("Missing rope endpoints")?),
            ticks,
        }),
        Trigger::GunShot => Some(Plan {
            trigger: FeedTrigger::GunShot,
            ticks,
        }),
        Trigger::World if layers.iter().any(|layer| !layer.stream_only) => Some(Plan {
            trigger: FeedTrigger::World,
            ticks,
        }),
        Trigger::WorldBurst => Some(Plan {
            trigger: FeedTrigger::WorldBurst,
            ticks,
        }),
        Trigger::Link | Trigger::World => None,
    };
    Ok(Program {
        trigger,
        layers,
        plan,
        streams,
        unsupported,
    })
}

fn compile_layer(
    package: &Path,
    data: &Value,
    renderer: &Value,
    shape: Shape,
    texture: &str,
    authored_alpha: bool,
) -> Result<Layer> {
    ensure!(
        resource_path(texture, ".vtex"),
        "Invalid particle texture {texture}"
    );
    let init = ops(data, "m_Initializers");
    let sprite_facing = if shape == Shape::Sprite {
        let mode = &renderer["m_nOrientationType"];
        match (mode.as_str(), mode.as_u64()) {
            (Some("PARTICLE_ORIENTATION_SCREEN_ALIGNED"), _) | (_, Some(0)) => 1,
            (Some("PARTICLE_ORIENTATION_SCREEN_Z_ALIGNED"), _) | (_, Some(1)) => 2,
            (Some("PARTICLE_ORIENTATION_WORLD_Z_ALIGNED"), _) | (_, Some(2)) => 3,
            _ if mode.is_null() => 1,
            _ => anyhow::bail!("Unsupported sprite orientation {mode}"),
        }
    } else {
        0
    };
    let operators = ops(data, "m_Operators");
    let float_init = |field| {
        init.iter()
            .find(|op| {
                op["_class"] == "C_INIT_InitFloat"
                    && op["m_nOutputField"].as_i64().unwrap_or(0) == field
            })
            .map(|op| &op["m_InputValue"])
    };
    let range = init
        .iter()
        .find(|op| op["_class"] == "C_INIT_RandomSequence");
    let input = ops(renderer, "m_vecTexturesInput")
        .iter()
        .find(|input| input["m_bEnabled"] != false && input["m_hTexture"] == texture)
        .unwrap_or(&Value::Null);
    let mask_suffix = match input["m_nTextureChannels"]
        .as_str()
        .and_then(|mode| mode.strip_prefix("SPRITECARD_TEXTURE_CHANNEL_MIX_"))
    {
        None | Some("RGBA" | "RGB_A") => String::new(),
        Some(
            mode @ ("A" | "RGB" | "RGBA_RGBALPHA" | "A_RGBALPHA" | "RGB_A_RGBALPHA" | "R" | "G"
            | "B" | "RALPHA" | "GALPHA" | "BALPHA" | "RGB_ALPHAMASK" | "RGB_RGBMASK"),
        ) => format!(".mask-{}", mode.to_ascii_lowercase()),
        Some(mode) => anyhow::bail!("Unsupported texture channel mix {mode}"),
    };
    let stem = texture.strip_suffix(".vtex").expect("validated texture");
    let mut textures = Vec::new();
    {
        let min = range
            .and_then(|range| range["m_nSequenceMin"].as_u64())
            .unwrap_or(0);
        let max = range
            .and_then(|range| range["m_nSequenceMax"].as_u64())
            .unwrap_or(min)
            .min(63);
        for seq in min..=max {
            let base = format!("{stem}_seq{seq}");
            let single = format!("{base}{mask_suffix}.png");
            if package.join(&single).is_file() {
                textures.push(vec![format!("{PACK}/{single}")]);
                continue;
            }
            let frames: Vec<_> = (0..256)
                .map(|frame| format!("{base}_{frame}{mask_suffix}.png"))
                .take_while(|path| package.join(path).is_file())
                .map(|path| format!("{PACK}/{path}"))
                .collect();
            if !frames.is_empty() {
                textures.push(frames)
            }
        }
    }
    if textures.is_empty() {
        let path = format!("{stem}{mask_suffix}.png");
        ensure!(package.join(&path).is_file(), "Missing texture {texture}");
        textures.push(vec![format!("{PACK}/{path}")]);
    }
    let scale = &renderer["m_flRadiusScale"];
    let renderer_scale = if scale["m_nType"] == "PF_TYPE_COLLECTION_AGE" {
        knots(scale)
    } else {
        Vec::new()
    };
    let default_radius = if shape == Shape::Rope && authored_alpha {
        number(&data["m_flConstantRadius"], 8.)
    } else {
        8.
    };
    let radius = float_init(0).map_or(default_radius, |value| number(value, default_radius))
        * if renderer_scale.is_empty() {
            number(scale, 1.)
        } else {
            1.
        };
    let seconds = float_init(1)
        .map_or(0.1, |value| number(value, 0.1))
        .clamp(0.016, 4.);
    let count = ops(data, "m_Emitters")
        .iter()
        .find(|op| op["_class"] == "C_OP_InstantaneousEmitter")
        .map_or(1., |op| number(&op["m_nParticlesToEmit"], 1.))
        .clamp(1., 32.) as u32;
    let stops = init
        .iter()
        .chain(operators)
        .find_map(|op| op["m_InputValue"]["m_Gradient"]["m_Stops"].as_array());
    let rope_profile = if shape == Shape::Rope && authored_alpha {
        Some(rope::compile(data, renderer)?)
    } else {
        None
    };
    let gradient = if rope_profile
        .as_ref()
        .is_some_and(|profile| !profile.tint.is_empty())
    {
        Vec::new()
    } else if let Some(stops) = stops {
        stops
            .iter()
            .filter_map(|stop| Some((number(&stop["m_flPosition"], 0.), rgb(&stop["m_Color"])?)))
            .collect()
    } else if let Some(colors) = init.iter().find(|op| op["_class"] == "C_INIT_RandomColor") {
        let a = rgb(&colors["m_ColorMin"]).unwrap_or([255; 3]);
        let b = rgb(&colors["m_ColorMax"]).unwrap_or(a);
        vec![(
            0.,
            std::array::from_fn(|i| ((u16::from(a[i]) + u16::from(b[i])) / 2) as u8),
        )]
    } else {
        rgb(&data["m_ConstantColor"]).map_or_else(Vec::new, |color| vec![(0., color)])
    };
    let curve = |field: i64| {
        operators
            .iter()
            .find(|op| {
                op["_class"] == "C_OP_SetFloat"
                    && op["m_nOutputField"].as_i64().unwrap_or(0) == field
                    && op["m_InputValue"]["m_nType"] == "PF_TYPE_PARTICLE_AGE_NORMALIZED"
            })
            .map_or_else(Vec::new, |op| knots(&op["m_InputValue"]))
    };
    let mut alpha_curve = curve(renderer["m_nAlpha2Field"].as_i64().unwrap_or(7));
    if alpha_curve.is_empty()
        && let Some(fade) = operators
            .iter()
            .find(|op| op["_class"] == "C_OP_FadeAndKill")
    {
        alpha_curve = vec![
            Knot::linear(0., number(&fade["m_flStartAlpha"], 0.)),
            Knot::linear(number(&fade["m_flStartFadeInTime"], 0.125), 1.),
            Knot::linear(1., 0.),
        ];
    }
    if authored_alpha && alpha_curve.is_empty() {
        let alpha = float_init(7).map_or(1., |input| number(input, 1.));
        alpha_curve = if rope_profile.is_some() {
            rope::temporal_alpha(operators, alpha)
        } else {
            world::alpha_curve(operators, alpha)
        };
    }
    let mut scale_curve = curve(0);
    if scale_curve.is_empty()
        && let Some(growth) = operators
            .iter()
            .find(|op| op["_class"] == "C_OP_InterpolateRadius")
    {
        scale_curve = vec![
            Knot::linear(0., number(&growth["m_flStartScale"], 1.)),
            Knot::linear(1., number(&growth["m_flEndScale"], 1.)),
        ];
    }
    let controls = &input["m_TextureControls"];
    let uv_scale = number(&controls["m_flFinalTextureScaleV"], 1.)
        * number(&renderer["m_flScalarAttributeTextureCoordScale"], 1.);
    let uv_offset = number(&controls["m_flFinalTextureOffsetV"], 0.);
    let sphere = init
        .iter()
        .find(|op| op["_class"] == "C_INIT_CreateWithinSphereTransform")
        .unwrap_or(&Value::Null);
    let spread = &sphere["m_fRadiusMax"];
    Ok(Layer {
        shape,
        textures,
        radius: radius.clamp(1., 500.),
        length: number(&renderer["m_flMaxLength"], 24.).clamp(1., 120.),
        seconds,
        count,
        gradient,
        alpha_curve,
        path_alpha: float_init(7)
            .filter(|input| input["m_nType"] == "PF_TYPE_PARTICLE_NUMBER_NORMALIZED")
            .map_or_else(Vec::new, knots),
        rope_profile,
        scale_curve,
        renderer_scale,
        gain: number(&renderer["m_flOverbrightFactor"], 1.).clamp(0.1, 8.),
        max_screen_size: number(&renderer["m_flMaxSize"], 0.).max(0.),
        size_fade: [
            number(&renderer["m_flStartFadeSize"], 0.),
            number(&renderer["m_flEndFadeSize"], 0.),
        ],
        sprite_facing,
        additive: false,
        uv: [uv_scale, uv_offset],
        delay: 0.,
        scatter: number(spread, 0.).clamp(0., 500.),
        radius_from_point: spread["m_nType"] == "PF_TYPE_CONTROL_POINT_COMPONENT"
            && spread["m_nControlPoint"] == 1,
        speed: ((number(&sphere["m_fSpeedMin"], 0.) + number(&sphere["m_fSpeedMax"], 0.)) * 0.5)
            .clamp(0., 1600.),
        stream_only: false,
    })
}

fn knots(provider: &Value) -> Vec<Knot> {
    ops(&provider["m_Curve"], "m_spline")
        .iter()
        .map(|knot| Knot {
            at: number(&knot["x"], 0.),
            value: number(&knot["y"], 1.),
            tangents: Some([
                number(&knot["m_flSlopeIncoming"], 0.),
                number(&knot["m_flSlopeOutgoing"], 0.),
            ]),
        })
        .collect()
}

fn ops<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn enabled_ops<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    ops(value, key)
        .iter()
        .filter(|op| op["m_bDisableOperator"] != true)
}

fn rgb(value: &Value) -> Option<[u8; 3]> {
    Some([
        value[0].as_u64()?.min(255) as u8,
        value[1].as_u64()?.min(255) as u8,
        value[2].as_u64()?.min(255) as u8,
    ])
}

fn number(value: &Value, fallback: f32) -> f32 {
    let get = |value: &Value| {
        value
            .as_f64()
            .map(|value| value as f32)
            .filter(|value| value.is_finite())
    };
    if matches!(
        value["m_nType"].as_str(),
        Some("PF_TYPE_RANDOM_UNIFORM" | "PF_TYPE_RANDOM_BIASED")
    ) && let Some((min, max)) = get(&value["m_flRandomMin"]).zip(get(&value["m_flRandomMax"]))
    {
        return (min + max) * 0.5;
    }
    get(value)
        .or_else(|| get(&value["m_flLiteralValue"]))
        .unwrap_or(fallback)
}

fn resource_path(path: &str, suffix: &str) -> bool {
    path.ends_with(suffix)
        && path.contains('/')
        && path.split('/').all(|segment| {
            segment != "."
                && segment != ".."
                && !segment.is_empty()
                && segment
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        })
}
