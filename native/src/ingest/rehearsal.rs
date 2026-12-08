use super::{
    is_ultimate_name,
    source2::{FrameSink, MatchVisitor, entities::entity_index},
};
use crate::content::particle_programs::FeedPlans;
use crate::match_state::{Effect, EffectKind, Frame, Player, PlayerFlags, ShotDetails};
use anyhow::{Context as _, Result, bail};
use haste::{broadcast::BroadcastFile, parser::Parser};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedPlayer {
    slot: u8,
    hero_id: u32,
    hero: Option<String>,
    pawn: i32,
    team: u8,
    position: [f32; 3],
    eye_angles: [f32; 3],
    camera_angles: [f32; 3],
    hp: i32,
    max_hp: i32,
}

#[derive(Deserialize)]
struct CapturedFrame {
    tick: i32,
    players: Vec<CapturedPlayer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedShot {
    tick: i32,
    shoot_from: [f32; 3],
    angles: [f32; 3],
    shooter: Option<i32>,
    #[serde(default = "yes")]
    from_gun: bool,
    #[serde(default)]
    ability_as_bullet: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedCombat {
    tick: i32,
    #[serde(rename = "type")]
    kind: String,
    caster_handle: Option<u32>,
    player_handle: Option<u32>,
    ability_name: Option<String>,
    damage: Option<i32>,
    victim: Option<i32>,
    attacker: Option<i32>,
    origin: Option<[f32; 3]>,
}

fn json_lines<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let reader =
        BufReader::new(File::open(path).with_context(|| format!("Opening {}", path.display()))?);
    let mut records = Vec::new();
    for (index, line) in reader.lines().enumerate() {
        let line = line?;
        if !line.trim().is_empty() {
            records.push(
                serde_json::from_str(&line)
                    .with_context(|| format!("{}:{}", path.display(), index + 1))?,
            );
        }
    }
    Ok(records)
}

fn replay_broadcast_bin(bin_path: &Path, plans: FeedPlans) -> Result<Vec<Frame>> {
    let reader = BufReader::new(
        File::open(bin_path).with_context(|| format!("Opening {}", bin_path.display()))?,
    );
    let stream = BroadcastFile::start_reading(reader);
    let collected = Arc::new(Mutex::new(Vec::new()));
    let visitor = MatchVisitor::new(FrameSink::Collect(Arc::clone(&collected)), plans);
    let mut parser = Parser::from_stream_with_visitor(stream, visitor)?;
    parser.run_to_end()?;
    drop(parser);
    let frames = Arc::try_unwrap(collected)
        .map_err(|_| anyhow::anyhow!("Broadcast frame buffer still shared"))?
        .into_inner()
        .unwrap();
    if frames.is_empty() {
        bail!(
            "Broadcast replay {} produced no player frames",
            bin_path.display()
        );
    }
    Ok(frames)
}

#[cfg(test)]
pub fn replay_frames(path: &Path) -> Result<Vec<Frame>> {
    replay_with_particles(path, FeedPlans::default())
}

pub fn replay_with_particles(path: &Path, plans: FeedPlans) -> Result<Vec<Frame>> {
    if path.extension().is_some_and(|ext| ext == "bin") && path.is_file() {
        return replay_broadcast_bin(path, plans);
    }
    let broadcast_candidate = if path.is_dir() {
        path.join("broadcast.bin")
    } else {
        path.parent()
            .map(|dir| dir.join("broadcast.bin"))
            .unwrap_or_default()
    };
    if (path.is_dir() || path.file_name().is_some_and(|n| n == "player-poses.ndjson"))
        && broadcast_candidate.is_file()
    {
        return replay_broadcast_bin(&broadcast_candidate, plans);
    }
    let path = if path.is_dir() {
        path.join("player-poses.ndjson")
    } else {
        path.to_owned()
    };
    let dir = path
        .parent()
        .context("Capture path has no parent directory")?;
    let mut captured: Vec<CapturedFrame> = json_lines(&path)?;
    if captured.is_empty() {
        bail!("The capture contains no player frames");
    }
    captured.sort_unstable_by_key(|frame| frame.tick);
    let shot_path = dir.join("shots.ndjson");
    let combat_path = dir.join("combat.ndjson");
    let mut shots: Vec<CapturedShot> = if shot_path.is_file() {
        json_lines(&shot_path)?
    } else {
        Vec::new()
    };
    let mut combat: Vec<CapturedCombat> = if combat_path.is_file() {
        json_lines(&combat_path)?
    } else {
        Vec::new()
    };
    shots.sort_unstable_by_key(|shot| shot.tick);
    combat.sort_unstable_by_key(|row| row.tick);
    let first = captured[0].tick;
    let mut shot_iter = shots
        .into_iter()
        .skip_while(|shot| shot.tick < first)
        .peekable();
    let mut combat_iter = combat
        .into_iter()
        .skip_while(|row| row.tick < first)
        .peekable();
    let mut replay = Vec::with_capacity(captured.len());
    for frame in captured {
        let pawns: HashMap<_, _> = frame
            .players
            .iter()
            .map(|player| (player.pawn, player))
            .collect();
        let mut effects = Vec::new();
        while shot_iter.peek().is_some_and(|shot| shot.tick <= frame.tick) {
            let shot = shot_iter.next().unwrap();
            let shooter = shot.shooter.and_then(|idx| pawns.get(&idx));
            if shooter.is_none() && shot.from_gun && !shot.ability_as_bullet {
                continue;
            }
            effects.push(Effect {
                tick: shot.tick,
                kind: if shot.ability_as_bullet || !shot.from_gun {
                    EffectKind::Ability
                } else {
                    EffectKind::Shot
                },
                team: shooter.map_or(0, |p| p.team),
                slot: shooter.map(|p| p.slot),
                target_slot: None,
                amount: 0,
                position: shot.shoot_from,
                angles: [shot.angles[0], shot.angles[1]],
                ability_name: None,
                shot: ShotDetails::default(),
            });
        }
        while combat_iter.peek().is_some_and(|row| row.tick <= frame.tick) {
            let row = combat_iter.next().unwrap();
            match row.kind.as_str() {
                "importantAbility" => {
                    let player = [row.caster_handle, row.player_handle]
                        .into_iter()
                        .flatten()
                        .filter_map(entity_index)
                        .find_map(|index| pawns.get(&index));
                    if let Some(player) = player {
                        let is_ult = row.ability_name.as_deref().is_some_and(is_ultimate_name);
                        effects.push(Effect {
                            tick: row.tick,
                            kind: if is_ult {
                                EffectKind::Ultimate
                            } else {
                                EffectKind::Ability
                            },
                            team: player.team,
                            slot: Some(player.slot),
                            target_slot: None,
                            amount: 0,
                            position: player.position,
                            angles: [player.eye_angles[0], player.eye_angles[1]],
                            ability_name: row.ability_name.map(Arc::from),
                            shot: ShotDetails::default(),
                        });
                    }
                }
                "damage" => {
                    let amount = row.damage.unwrap_or(0);
                    if amount > 0
                        && let Some(origin) = row.origin
                    {
                        let attacker = row.attacker.and_then(|id| pawns.get(&id));
                        let victim = row.victim.and_then(|id| pawns.get(&id));
                        if attacker.is_some() || victim.is_some() {
                            effects.push(Effect {
                                tick: row.tick,
                                kind: EffectKind::Hit,
                                team: attacker.map_or(0, |p| p.team),
                                slot: attacker.map(|p| p.slot),
                                target_slot: victim.map(|p| p.slot),
                                amount,
                                position: origin,
                                angles: [0., 0.],
                                ability_name: None,
                                shot: ShotDetails::default(),
                            });
                        }
                    }
                }
                "heroKilled" => {
                    let victim = row.victim.and_then(|id| pawns.get(&id));
                    let attacker = row.attacker.and_then(|id| pawns.get(&id));
                    if let Some(victim) = victim {
                        effects.push(Effect {
                            tick: row.tick,
                            kind: EffectKind::Kill,
                            team: attacker.map_or(0, |p| p.team),
                            slot: attacker.map(|p| p.slot),
                            target_slot: Some(victim.slot),
                            amount: 0,
                            position: victim.position,
                            angles: [0., 0.],
                            ability_name: None,
                            shot: ShotDetails::default(),
                        });
                    }
                }
                _ => {}
            }
        }
        let mut players: Vec<_> = frame
            .players
            .into_iter()
            .map(|player| Player {
                animation: Default::default(),
                pose_recipe: None,
                soul_bag: None,
                slot: player.slot,
                hero: player.hero_id,
                team: player.team,
                name: player
                    .hero
                    .unwrap_or_else(|| format!("Player {}", player.slot)),
                position: player.position,
                velocity: [0.; 3],
                pitch: player.camera_angles[0],
                yaw: player.camera_angles[1],
                eye_angles: [player.eye_angles[0], player.eye_angles[1]],
                body_yaw: player.eye_angles[1],
                hp: player.hp,
                max_hp: player.max_hp,
                flags: PlayerFlags {
                    alive: player.hp > 0,
                    ..Default::default()
                },
            })
            .collect();
        players.sort_unstable_by_key(|player| player.slot);
        replay.push(Frame {
            tick: frame.tick,
            players,
            effects,
            objectives: Vec::new(),
            projectiles: Vec::new(),
            links: Vec::new(),
            particles: Vec::new(),
            native_particles: Vec::new(),
            world_effects: Vec::new(),
            pickups: Vec::new(),
            urns: Vec::new(),
            urn_return: None,
            rifts: Vec::new(),
        });
    }
    Ok(replay)
}

#[cfg(test)]
mod tests {
    #[test]
    fn abrams_muzzle_keeps_authored_shot_layers_without_an_unmasked_noise_card() {
        use crate::{
            content::particle_programs::{Catalog, PACK},
            match_state::particles::Placement,
            source2_resource::resource_id,
        };
        use std::path::Path;

        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let replay = assets.join("demo/broadcast.bin");
        if !replay.is_file() || !assets.join(PACK).join("catalog.json").is_file() {
            return;
        }
        let catalog = Catalog::load(&assets).unwrap();
        let muzzle = resource_id("particles/weapon_fx/bull/bull_muzzle_flash.vpcf");
        let program = catalog.program(muzzle).unwrap();
        let layers = &program.layers;
        for texture in ["/sparks/", "/smoke1/", "/glows/"] {
            assert!(layers.iter().any(|layer| {
                layer
                    .textures
                    .iter()
                    .flatten()
                    .any(|path| path.contains(texture))
            }));
        }
        assert!(layers.iter().all(|layer| {
            layer
                .textures
                .iter()
                .flatten()
                .all(|path| !path.contains("noise_voronoi_tiled_trans"))
        }));

        let frames = super::replay_with_particles(&replay, catalog.plans()).unwrap();
        let frame = frames.iter().find(|frame| frame.tick == 112344).unwrap();
        assert!(frame.particles.iter().any(|cue| {
            cue.resource == muzzle
                && cue.start_tick == 112343
                && matches!(cue.placement, Placement::Shot { .. })
        }));
    }

    #[test]
    fn imported_particles_match_recorded_warp_and_npc_shots() {
        use crate::{
            content::particle_programs::{FeedTrigger, Plan},
            match_state::{Source, Timeline, particles::Placement},
            source2_resource::resource_id,
        };
        use std::{collections::BTreeSet, path::Path};

        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let replay = assets.join("demo/broadcast.bin");
        if !replay.is_file() {
            return;
        }
        let warp = resource_id("particles/upgrades/warp_stone_travel_beam.vpcf");
        let trooper = resource_id("particles/weapon_fx/trooper/trooper_muzzle_flash.vpcf");
        let neutral =
            resource_id("particles/npc/neutrals/generic_neutral/neutral_muzzle_flash_small.vpcf");
        let plans = [
            (
                warp,
                Plan {
                    trigger: FeedTrigger::Rope([0, 1]),
                    ticks: 64,
                },
            ),
            (
                trooper,
                Plan {
                    trigger: FeedTrigger::GunShot,
                    ticks: 7,
                },
            ),
            (
                neutral,
                Plan {
                    trigger: FeedTrigger::GunShot,
                    ticks: 7,
                },
            ),
        ]
        .into();
        let frames = super::replay_with_particles(&replay, plans).unwrap();
        let uses = |resource| {
            frames
                .iter()
                .flat_map(|frame| &frame.particles)
                .filter(move |cue| cue.resource == resource)
        };
        let distinct = |resource| {
            uses(resource)
                .map(|cue| (cue.start_tick, cue.index))
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(
            distinct(warp),
            BTreeSet::from([(111990, 82562), (112855, 83179)])
        );
        assert_eq!(distinct(trooper).len(), 201);
        assert_eq!(distinct(neutral).len(), 70);
        assert!(
            uses(warp)
                .all(|cue| matches!(cue.placement, Placement::Rope([from, to]) if from != to))
        );
        assert!(
            uses(trooper)
                .chain(uses(neutral))
                .all(|cue| matches!(cue.placement, Placement::Shot { .. }))
        );
        let mut timeline = Timeline::new(frames);
        timeline.reset(Source::Demo);
        for _ in 0..55 {
            timeline.advance(1. / 64., true);
        }
        assert!(timeline.particles.iter().any(|cue| cue.resource == warp));
        timeline.reset(Source::Demo);
        assert!(timeline.particles.is_empty());
    }

    use super::*;

    #[test]
    fn world_models_follow_recorded_entity_variants_and_scale() {
        use crate::{match_state::ObjectiveKind, source2_resource::resource_id};

        let replay = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !replay.is_file() {
            return;
        }
        let frames = replay_frames(&replay).unwrap();
        let objects = || frames.iter().flat_map(|frame| &frame.objectives);
        for kind in [
            ObjectiveKind::Breakable,
            ObjectiveKind::LaneTrooper,
            ObjectiveKind::Neutral,
            ObjectiveKind::Walker,
            ObjectiveKind::Patron,
        ] {
            assert!(
                objects().any(|obj| obj.kind == kind
                    && obj.model.is_some()
                    && obj.scale.is_some()
                    && obj.rotation.is_some()),
                "{kind:?}"
            );
        }
        let crate_id = resource_id("models/items/item_crate.vmdl");
        for scale in [0.4_f32, 0.8] {
            assert!(objects().any(|obj| obj.kind == ObjectiveKind::Breakable
                && obj.model == Some(crate_id)
                && obj.scale.is_some_and(|size| (size - scale).abs() < 0.001)));
        }
        for frame in &frames {
            assert!(
                frame
                    .objectives
                    .windows(2)
                    .all(|pair| pair[0].entity_index < pair[1].entity_index)
            );
        }
    }

    #[test]
    fn projectiles_replay_recorded_poses_and_resolve_visuals_from_particle_ids() {
        use crate::source2_resource::resource_id;

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !path.is_file() {
            return;
        }
        let frames = replay_frames(&path).unwrap();
        let at = |tick| frames.iter().find(|frame| frame.tick == tick).unwrap();
        let ghost = resource_id("particles/abilities/ghost/ghost_blood_bomb_projectile.vpcf");
        let flask = resource_id("particles/abilities/warden/warden_flask_grenade_projectile.vpcf");
        let fireball =
            resource_id("particles/npc/tier2boss/tier2boss_barrage_fireball_projectile.vpcf");
        for resource in [ghost, flask, fireball] {
            assert!(frames.windows(2).any(|pair| {
                pair[0].projectiles.iter().any(|first| {
                    first.appearance.model.is_none()
                        && first.appearance.particle == Some(resource)
                        && pair[1].projectiles.iter().any(|next| {
                            first.identity() == next.identity() && first.position != next.position
                        })
                })
            }), "projectile {resource:016x} should move");
        }
        assert!(frames.iter().any(|frame| frame.projectiles.len() > 1));
        for (start, detonation) in [(112141, 112247), (112597, 112656), (113909, 113975)] {
            let launch = at(start).projectiles.iter()
                .find(|sample| sample.appearance.particle == Some(ghost))
                .unwrap();
            assert!(!at(detonation).projectiles.iter().any(|sample| launch.identity() == sample.identity()));
        }
        for frame in &frames {
            assert!(frame.projectiles.windows(2).all(|pair| pair[0].entity_index < pair[1].entity_index));
        }
    }

    #[test]
    fn essence_bomb_replays_recorded_warning_explosion_and_residue() {
        use crate::match_state::world_effects::WorldEffectKind as Kind;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !path.is_file() {
            return;
        }
        let frames = replay_frames(&path).unwrap();
        let has = |tick, kind, start| {
            frames
                .iter()
                .find(|frame| frame.tick == tick)
                .unwrap()
                .world_effects
                .iter()
                .find(|effect| effect.kind == kind && effect.start_tick == start)
        };
        for (impact, burst) in [(112196, 112247), (112605, 112656), (113924, 113975)] {
            assert!(has(impact - 1, Kind::Warning, impact).is_none());
            let warning = has(impact, Kind::Warning, impact).unwrap();
            assert!((warning.radius - 460.62988).abs() < 0.01);
            assert!(has(burst - 1, Kind::Warning, impact).is_some());
            assert!(has(burst, Kind::Warning, impact).is_none());
            assert!(has(burst, Kind::Explosion, burst).is_some());
            let residue = has(burst, Kind::Residue, burst).unwrap();
            assert!((residue.radius - warning.radius).abs() < 0.01);
        }
        assert!(has(112630, Kind::Residue, 112247).is_some());
        assert!(has(112631, Kind::Residue, 112247).is_none());
    }

    #[test]
    fn life_drain_tracks_the_recorded_neutral_target_and_rewinds() {
        use crate::{TICKS_PER_SECOND, match_state::Timeline};

        let bin_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !bin_path.is_file() {
            return;
        }
        let frames = replay_frames(&bin_path).expect("broadcast.bin should parse");
        let cast = frames
            .iter()
            .position(|frame| frame.tick == 114037)
            .unwrap();
        let link = frames[cast]
            .links
            .iter()
            .find(|link| link.index == 84005)
            .expect("recorded Life Drain link at its cast tick");
        assert_eq!(link.start_tick, 114037);
        assert_eq!(link.source.handle, 6209621);
        assert_eq!(link.source.slot, Some(10));
        assert_eq!(link.target.handle, 5328268);
        assert_eq!(link.target.slot, None);
        assert!(link.bright, "CP4 enables the authored overbright rope");
        assert!(link.source.attachment_sample && link.target.attachment_sample);
        assert_eq!(link.target.position, [-2712.063, 2549.5122, -3.96875]);
        assert_ne!(link.source.position, link.target.position);
        assert!(
            frames[cast - 1]
                .links
                .iter()
                .all(|link| link.index != 84005)
        );
        let active = frames[cast..]
            .iter()
            .take_while(|frame| frame.links.iter().any(|link| link.index == 84005))
            .count();
        assert!(active > 1, "drain should persist across multiple ticks");
        let last = frames.last().unwrap().tick;
        let first = frames[0].tick;
        let mut timeline = Timeline::new(frames);
        timeline.advance(0., false);
        assert!(timeline.effect_links().next().is_none());
        timeline.advance(f64::from(last - first + 1) / TICKS_PER_SECOND, true);
        assert!(timeline.effect_links().any(|(link, _)| link.index == 84005));
        timeline.advance(0., true);
        assert_eq!(timeline.last_tick, Some(first));
        assert!(timeline.effect_links().next().is_none());
    }

    #[test]
    fn broadcast_bin_extracts_64hz_states_and_effects() {
        let bin_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !bin_path.is_file() {
            return;
        }
        let frames = replay_frames(&bin_path).expect("broadcast.bin should parse");
        assert!(
            frames.len() > 200,
            "expected >200 frames, got {}",
            frames.len()
        );
        let tick_span = frames.last().unwrap().tick - frames.first().unwrap().tick;
        assert!(tick_span > 0);
        let avg_tick_step = tick_span as f32 / (frames.len() - 1) as f32;
        assert!(
            avg_tick_step <= 1.5,
            "expected ~64Hz frame cadence (step ~1), got {avg_tick_step}"
        );

        let mut sliding = 0usize;
        let mut wall_sliding = 0usize;
        let mut ground_dashing = 0usize;
        let mut air_dashing = 0usize;
        let mut ziplining = 0usize;
        let mut ducked = 0usize;
        let mut in_combat = 0usize;
        let mut ult_active = 0usize;
        let mut melee = 0usize;
        let mut moving_vel = 0usize;
        let mut shots = 0usize;
        let mut hits = 0usize;
        let mut abilities = 0usize;
        let mut ultimates = 0usize;
        let mut kills = 0usize;
        let mut team_shots = [0; 2];
        let mut named_abilities = 0usize;
        let mut aligned_body_yaw = 0usize;
        let mut live_poses = 0usize;
        let mut max_objectives = 0usize;

        for f in &frames {
            max_objectives = max_objectives.max(f.objectives.len());
            for p in &f.players {
                if p.alive() {
                    live_poses += 1;
                    let difference = (p.body_yaw - p.eye_angles[1] + 180.).rem_euclid(360.) - 180.;
                    aligned_body_yaw += usize::from(difference.abs() < 45.);
                }
                if p.flags.sliding {
                    sliding += 1;
                }
                if p.flags.wall_sliding {
                    wall_sliding += 1;
                }
                if p.flags.ground_dashing {
                    ground_dashing += 1;
                }
                if p.flags.air_dashing {
                    air_dashing += 1;
                }
                if p.flags.ziplining {
                    ziplining += 1;
                }
                if p.flags.ducked {
                    ducked += 1;
                }
                if p.flags.in_combat {
                    in_combat += 1;
                }
                if p.flags.ult_active {
                    ult_active += 1;
                }
                if p.flags.melee {
                    melee += 1;
                }
                if p.velocity[0].hypot(p.velocity[1]) > 10.0 {
                    moving_vel += 1;
                }
            }
            for e in &f.effects {
                match e.kind {
                    EffectKind::Shot => {
                        shots += 1;
                        if let Some(team) = e.team.checked_sub(2).filter(|&team| team < 2)
                            && e.slot.is_some()
                        {
                            team_shots[usize::from(team)] += 1;
                        }
                    }
                    EffectKind::Hit => hits += 1,
                    EffectKind::Ability => abilities += 1,
                    EffectKind::Ultimate => ultimates += 1,
                    EffectKind::Kill => kills += 1,
                    EffectKind::Melee => {}
                }
                named_abilities += usize::from(e.ability_name.is_some());
            }
        }
        eprintln!(
            "broadcast.bin: frames={} avg_step={:.2} vel={} slide={} wall={} gdash={} adash={} zip={} duck={} combat={} ult_state={} melee={} shots={} hits={} abil={} ults={} kills={} obj={}",
            frames.len(),
            avg_tick_step,
            moving_vel,
            sliding,
            wall_sliding,
            ground_dashing,
            air_dashing,
            ziplining,
            ducked,
            in_combat,
            ult_active,
            melee,
            shots,
            hits,
            abilities,
            ultimates,
            kills,
            max_objectives
        );
        assert!(moving_vel > 100, "expected velocity updates");
        assert!(shots > 100, "expected shots, got {shots}");
        assert!(team_shots.iter().all(|count| *count > 0) && named_abilities > 0);
        assert!(
            aligned_body_yaw * 5 > live_poses * 4,
            "body yaw must use the view basis"
        );
        assert!(hits > 10, "expected hits, got {hits}");
        assert!(
            sliding + wall_sliding + ground_dashing + air_dashing + ziplining > 0,
            "expected movement modifier states to decode"
        );
    }

    #[test]
    fn pickups_decode_bridge_spawners_soul_orbs_and_assets_exist() {
        use crate::match_state::{Timeline, pickups::PickupVisualKind};

        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let manifest_raw =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/pickup-assets.json"))
                .expect("pickup-assets.json");
        let manifest: serde_json::Value = serde_json::from_str(&manifest_raw).unwrap();
        for key in manifest["models"].as_object().unwrap().keys() {
            assert!(
                assets.join(format!("combat/pickups/models/{key}/{key}.glb")).is_file(),
                "missing pickup full GLB for {key}"
            );
            assert!(
                assets.join(format!("combat/pickups/models/{key}/{key}-grid.glb")).is_file(),
                "missing pickup grid GLB for {key}"
            );
        }
        for name in manifest["textures"].as_object().unwrap().keys() {
            assert!(
                assets.join(format!("combat/pickups/textures/{name}")).is_file(),
                "missing pickup texture {name}"
            );
        }

        let bin_path = assets.join("demo/broadcast.bin");
        if !bin_path.is_file() {
            return;
        }
        let frames = replay_frames(&bin_path).expect("broadcast.bin should parse");
        assert!(!frames.is_empty());

        let first = &frames[0];
        let spawners: Vec<_> = first
            .pickups
            .iter()
            .filter(|p| matches!(p.kind, PickupVisualKind::BridgeSpawner { .. }))
            .collect();
        assert_eq!(spawners.len(), 2, "expected both Midtown bridge buff spawners");
        assert!(spawners.iter().any(|s| (s.position[0] + 3936.0).abs() < 8.0));
        assert!(spawners.iter().any(|s| (s.position[0] - 3936.0).abs() < 8.0));

        let soul_orbs = frames
            .iter()
            .flat_map(|f| &f.pickups)
            .filter(|p| matches!(p.kind, PickupVisualKind::SoulOrb { .. }))
            .count();
        assert!(soul_orbs > 0, "expected replicated Soul Orbs (CItemXP)");

        for frame in &frames {
            assert!(
                frame
                    .pickups
                    .windows(2)
                    .all(|pair| pair[0].entity_index < pair[1].entity_index)
            );
        }

        let mut timeline = Timeline::new(Vec::new());
        timeline.latch(first);
        assert_eq!(timeline.pickups.len(), first.pickups.len());
        timeline.reset(crate::match_state::Source::Demo);
        assert!(timeline.pickups.is_empty());
        assert!(timeline.urns.is_empty());
        assert!(timeline.rifts.is_empty());
    }
}
