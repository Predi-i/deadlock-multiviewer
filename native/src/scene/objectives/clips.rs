//! Approximate loop selection only. An available clip is not evidence of
//! an event. Shared by Focus and the Grid bake; see tools/world-clips.mjs.
use bevy::{gltf::Gltf, prelude::*};
use std::sync::LazyLock;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Axes {
    reject: Vec<String>,
    non_loop: Vec<String>,
    non_forward: Vec<String>,
    motion: Vec<String>,
    neutral: Vec<String>,
}

static AXES: LazyLock<Axes> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../tools/world-clip-roles.json"))
        .expect("checked-in preview role axes")
});

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    implicit_phase: bool,
    targeting: u8,
    motion: usize,
    secondary: bool,
    variant: u16,
    qualified: bool,
    imported: bool,
}

fn classify(name: &str) -> Option<(&'static str, Score)> {
    let leaf = name.rsplit('/').next()?.to_ascii_lowercase();
    let tokens: Vec<_> = leaf
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let any = |set: &[String]| set.iter().any(|t| tokens.contains(&t.as_str()));
    if any(&AXES.reject) || any(&AXES.non_loop) || any(&AXES.non_forward) {
        return None;
    }
    let idle = tokens.contains(&"idle");
    let mut motion = AXES.motion.iter().enumerate().filter(|(_, t)| tokens.contains(&t.as_str()));
    let (priority, activity) = if idle {
        (0, "idle")
    } else {
        let (priority, word) = motion.next()?;
        (priority, word.as_str())
    };
    if motion.next().is_some() {
        return None;
    }
    let numeric = |word: &str| !word.is_empty() && word.bytes().all(|c| c.is_ascii_digit());
    let index = tokens.iter().position(|&t| t == activity)?;
    let mut phase = None;
    let mut variant = None;
    for (i, &token) in tokens.iter().enumerate() {
        let Some(suffix) = token.strip_prefix("phase").filter(|s| s.is_empty() || numeric(s)) else {
            if i <= index || tokens[i - 1] == "phase" || AXES.neutral.iter().any(|known| known == token) {
                continue;
            }
            if !numeric(token) || variant.is_some() {
                return None;
            }
            variant = Some(token.parse::<u16>().ok()?);
            continue;
        };
        let value = if suffix.is_empty() { *tokens.get(i + 1)? } else { suffix };
        let number = match value {
            "one" | "1" => 1,
            "two" | "2" => 2,
            _ => return None,
        };
        if phase.replace(number).is_some_and(|prior| prior != number) {
            return None;
        }
    }

    let transformed = tokens.contains(&"transformed");
    if transformed && phase == Some(1) {
        return None;
    }
    let second = phase == Some(2) || transformed;
    let role = match (idle, second) {
        (true, false) => "idle",
        (true, true) => "phase2",
        (false, false) => "move",
        (false, true) => return None,
    };
    let targeting = if !tokens.contains(&"target") {
        1
    } else if tokens.contains(&"no") || tokens.contains(&"without") {
        0
    } else {
        2
    };
    Some((role, Score {
        implicit_phase: phase.is_none(),
        targeting,
        motion: priority,
        secondary: !tokens.contains(&"primary"),
        variant: variant.unwrap_or(0),
        qualified: tokens.len() != 1,
        imported: name.contains('/'),
    }))
}

fn select<'a>(names: impl Iterator<Item = &'a str>, role: &str) -> Option<&'a str> {
    let mut chosen = None;
    let mut best = None;
    for name in names {
        let Some((candidate, score)) = classify(name) else { continue };
        if candidate != role {
            continue;
        }
        let order = best.as_ref().map_or(std::cmp::Ordering::Less, |prior| score.cmp(prior));
        match order {
            std::cmp::Ordering::Less => {
                best = Some(score);
                chosen = Some(name);
            }
            // Do not choose an actor by map traversal or alphabetical order.
            std::cmp::Ordering::Equal => chosen = None,
            std::cmp::Ordering::Greater => {}
        }
    }
    chosen
}

pub(in crate::scene) struct Preview {
    pub idle: Option<Handle<AnimationClip>>,
    pub walk: Option<Handle<AnimationClip>>,
    pub phase2: Option<Handle<AnimationClip>>,
}

impl Preview {
    pub(in crate::scene) fn from_gltf(model: &Gltf) -> Self {
        let role = |key| {
            let name = select(model.named_animations.keys().map(|name| name.as_ref()), key)?;
            model.named_animations.get(name).cloned()
        };
        Self {
            idle: role("idle"),
            walk: role("move"),
            phase2: role("phase2"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_selection_is_per_rig_and_never_uses_ambiguous_or_reference_clips() {
        for stem in ["patron_sapphire", "other"] {
            let a = format!("{stem}_phase1_idle");
            let b = format!("root/{stem}_phase2_idle");
            let names = [a.as_str(), b.as_str()];
            assert_eq!(select(names.into_iter(), "idle"), Some(a.as_str()));
            assert_eq!(select(names.into_iter(), "phase2"), Some(b.as_str()));
        }
        for names in [
            ["a/idle", "b/idle"],
            ["b/idle", "a/idle"],
            ["bind_idle", "reference_idle"],
            ["notidle", "inactive"],
            ["phase3_idle", "crouch_idle"],
            ["phase1_phase2_idle", "idle_unknown"],
        ] {
            assert_eq!(select(names.into_iter(), "idle"), None);
        }
        assert_eq!(select(["a/idle", "b/idle", "idle"].into_iter(), "idle"), Some("idle"));
        assert_eq!(select(["idle", "run_n"].into_iter(), "move"), Some("run_n"));
    }

    #[test]
    fn preview_scores_independent_axes_without_concatenated_aliases() {
        let ready = "renamed-stand-PRIMARY-idle";
        let alternate = "other_PHASE_TWO_stand_idle";
        let moving = "other_n_run";
        let names = [ready, alternate, moving, "else_run_e", "idle_02", "death_idle"];
        assert_eq!(select(names.into_iter(), "idle"), Some(ready));
        assert_eq!(select(names.into_iter(), "phase2"), Some(alternate));
        assert_eq!(select(names.into_iter(), "move"), Some(moving));
        let same = ["idle_phase2", "phase_two_idle", "idle_phase_2"];
        assert_eq!(select(same.into_iter(), "phase2"), None);
    }
}
