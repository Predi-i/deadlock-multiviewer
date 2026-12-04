use bevy::{gltf::Gltf, prelude::*};
use serde::Deserialize;
use std::{collections::HashMap, path::Path};

const CLIPS: [&str; 27] = [
    "idle",
    "forward",
    "back",
    "left",
    "right",
    "crouch_idle",
    "crouch_forward",
    "crouch_back",
    "crouch_left",
    "crouch_right",
    "zipline",
    "zipline_boosted",
    "slide",
    "wall_forward",
    "wall_left",
    "wall_right",
    "dash_ground",
    "dash_air_forward",
    "dash_air_back",
    "dash_air_left",
    "dash_air_right",
    "air",
    "melee",
    "cast",
    "ult",
    "stun",
    "death",
];

#[derive(Deserialize, Default, Clone, Copy)]
pub(super) struct StanceEntry {
    #[serde(default)]
    pub(super) idle: f32,
    #[serde(default)]
    pub(super) forward: f32,
}

#[derive(Resource, Default)]
pub(crate) struct HeroStances(pub(super) HashMap<u32, StanceEntry>);

impl HeroStances {
    pub(crate) fn load(assets: &Path) -> Self {
        let Ok(bytes) = std::fs::read(assets.join("hero-stances.json")) else {
            return Self::default();
        };
        let Ok(raw) = serde_json::from_slice::<HashMap<String, StanceEntry>>(&bytes) else {
            return Self::default();
        };
        Self(
            raw.into_iter()
                .filter_map(|(k, v)| k.parse::<u32>().ok().map(|id| (id, v)))
                .collect(),
        )
    }
}

pub(super) struct AnimationSet {
    pub(super) graph: Handle<AnimationGraph>,
    pub(super) indices: [AnimationNodeIndex; CLIPS.len()],
    pub(super) clips: [Handle<AnimationClip>; CLIPS.len()],
    pub(super) present: [bool; CLIPS.len()],
}

impl AnimationSet {
    pub(super) fn new(model: &Gltf, graphs: &mut Assets<AnimationGraph>) -> Option<Self> {
        let idle = model
            .named_animations
            .get("idle")
            .or_else(|| model.named_animations.get("crouch_idle"))
            .or_else(|| model.named_animations.get("forward"))?;
        let forward = model.named_animations.get("forward").unwrap_or(idle);
        let get = |names: &[&str], default: &Handle<AnimationClip>| {
            names
                .iter()
                .find_map(|n| model.named_animations.get(*n))
                .unwrap_or(default)
                .clone()
        };
        let mut present = [false; CLIPS.len()];
        let clips = std::array::from_fn::<Handle<AnimationClip>, { CLIPS.len() }, _>(|idx| {
            let name = CLIPS[idx];
            present[idx] = model.named_animations.contains_key(name);
            match name {
                "idle" => idle.clone(),
                "forward" => forward.clone(),
                "back" | "left" | "right" => get(&[name, "forward"], forward),
                "crouch_idle" => get(&["crouch_idle", "idle"], idle),
                "crouch_forward" => get(&["crouch_forward", "forward"], forward),
                "crouch_back" | "crouch_left" | "crouch_right" => {
                    get(&[name, "crouch_forward", "forward"], forward)
                }
                "zipline" => get(&["zipline", "air", "idle"], idle),
                "zipline_boosted" => get(&["zipline_boosted", "zipline", "air"], idle),
                "slide" => get(
                    &["slide", "crouch_forward", "crouch_idle", "forward"],
                    forward,
                ),
                "wall_forward" => get(&["wall_forward", "air", "idle"], idle),
                "wall_left" => get(&["wall_left", "wall_forward", "air"], idle),
                "wall_right" => get(&["wall_right", "wall_forward", "air"], idle),
                "dash_ground" => get(&["dash_ground", "forward"], forward),
                "dash_air_forward" => get(&["dash_air_forward", "dash_ground", "air"], forward),
                "dash_air_back" => get(&["dash_air_back", "dash_air_forward", "back"], forward),
                "dash_air_left" => get(&["dash_air_left", "dash_air_forward", "left"], forward),
                "dash_air_right" => get(&["dash_air_right", "dash_air_forward", "right"], forward),
                "air" => get(&["air", "dash_air_forward", "idle"], idle),
                "melee" => get(&["melee", "dash_ground", "forward"], forward),
                "cast" => get(&["cast", "ult", "idle"], idle),
                "ult" => get(&["ult", "cast", "idle"], idle),
                "stun" => get(&["stun", "idle"], idle),
                "death" => get(&["death", "stun", "idle"], idle),
                _ => idle.clone(),
            }
        });
        let (graph, indices) = AnimationGraph::from_clips(clips.iter().cloned());
        Some(Self {
            graph: graphs.add(graph),
            indices: indices.try_into().ok()?,
            clips,
            present,
        })
    }
}
