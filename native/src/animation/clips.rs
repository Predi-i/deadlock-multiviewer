use super::overlay;
use crate::match_state::animation::SIGNATURE_SLOTS;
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

#[derive(Deserialize, Default)]
pub(super) struct StanceEntry {
    #[serde(default)]
    pub(super) idle: f32,
    #[serde(default)]
    pub(super) forward: f32,
    #[serde(default)]
    pub(super) stride: HashMap<Box<str>, StrideEntry>,
    #[serde(default)]
    actions: HashMap<Box<str>, ActionLayer>,
}

#[derive(Deserialize)]
struct ActionLayer {
    speed: f32,
    weights: Option<Vec<(Vec<Box<str>>, f32)>>,
}

#[derive(Deserialize, Clone, Copy)]
pub(super) struct StrideEntry {
    pub(super) distance: f32,
    pub(super) phase: f32,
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
    pub(super) actions: [Option<ActionClips>; SIGNATURE_SLOTS],
    pub(super) extras: HashMap<Box<str>, Clip>,
    pub(super) additive: HashMap<Box<str>, Clip>,
}

#[derive(Clone)]
pub(super) struct Clip {
    pub(super) node: AnimationNodeIndex,
    handle: Handle<AnimationClip>,
    pub(super) speed: f32,
    pub(super) overlay: bool,
}

impl Clip {
    pub(super) fn duration(&self, clips: &Assets<AnimationClip>) -> f32 {
        clips.get(&self.handle).map_or(0., AnimationClip::duration)
    }
}

pub(super) struct ActionClips {
    pub(super) ability: Box<str>,
    pub(super) phases: HashMap<Box<str>, Clip>,
}

impl AnimationSet {
    pub(super) fn new(
        model: &Gltf,
        graphs: &mut Assets<AnimationGraph>,
        assets: &mut Assets<AnimationClip>,
        stance: Option<&StanceEntry>,
    ) -> Option<Self> {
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
        let mut graph = AnimationGraph::new();
        let composed = graph.add_additive_blend(1., graph.root);
        let mut anims: Vec<_> = model.named_animations.iter().collect();
        anims.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        let mut additive = HashMap::new();
        // Bevy combines children by ascending index and left-multiplies each
        // rotation. Put weapon deltas and aim before the base pose.
        for prefix in ["add/shoot_", "add/aim_"] {
            let parent = if prefix == "add/aim_" {
                graph.add_blend(1., composed)
            } else {
                composed
            };
            for &(name, clip) in &anims {
                if name.starts_with(prefix) {
                    let node = graph.add_clip(clip.clone(), 1., parent);
                    additive.insert(
                        name["add/".len()..].into(),
                        Clip {
                            node,
                            handle: clip.clone(),
                            speed: 1.,
                            overlay: false,
                        },
                    );
                }
            }
        }
        let base = graph.add_blend(1., composed);
        let indices = std::array::from_fn(|index| graph.add_clip(clips[index].clone(), 1., base));
        let mut actions = std::array::from_fn(|_| None);
        let mut extras = HashMap::new();
        for (name, handle) in anims {
            if let Some(action) = name.strip_prefix("action/") {
                let mut parts = action.split('/');
                let (Some(slot), Some(ability), Some(phase)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                let Some(slot) = slot
                    .parse::<usize>()
                    .ok()
                    .and_then(|slot| actions.get_mut(slot))
                else {
                    continue;
                };
                let action = slot.get_or_insert_with(|| ActionClips {
                    ability: ability.into(),
                    phases: HashMap::new(),
                });
                let recipe = stance.and_then(|stance| stance.actions.get(name.as_ref()));
                let weights = recipe.and_then(|recipe| recipe.weights.as_deref());
                let overlay = if let Some(weights) = weights {
                    let clip = overlay::masked_clip(assets.get(handle)?, Some(weights));
                    if clip.is_none() {
                        warn!("Hero action mask has no matching joints: {name}");
                    }
                    clip
                } else {
                    None
                };
                let masked = overlay.is_some();
                let handle = overlay.map_or_else(|| handle.clone(), |clip| assets.add(clip));
                let speed = recipe
                    .map(|recipe| recipe.speed)
                    .filter(|speed| speed.is_finite() && *speed > 0.)
                    .unwrap_or(1.);
                let node = graph.add_clip(handle.clone(), 1., base);
                action.phases.insert(
                    phase.into(),
                    Clip {
                        node,
                        handle,
                        speed,
                        overlay: masked,
                    },
                );
            } else if !name.starts_with("add/") && !CLIPS.contains(&name.as_ref()) {
                let reload = name.starts_with("upper/reload_");
                let handle = if reload {
                    let clip = overlay::masked_clip(assets.get(handle)?, None)?;
                    assets.add(clip)
                } else {
                    handle.clone()
                };
                let node = graph.add_clip(handle.clone(), 1., base);
                extras.insert(
                    name.as_ref().into(),
                    Clip {
                        node,
                        handle,
                        speed: 1.,
                        overlay: reload,
                    },
                );
            }
        }
        Some(Self {
            graph: graphs.add(graph),
            indices,
            clips,
            present,
            actions,
            extras,
            additive,
        })
    }
}
