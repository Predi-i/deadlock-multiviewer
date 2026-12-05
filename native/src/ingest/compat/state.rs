use crate::{
    ingest::{SAMPLE_INTERVAL, is_ultimate_name, source2::entities::entity_index},
    match_state::{Effect, EffectKind, Frame, Player, PlayerFlags, ShotDetails},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Deserialize)]
pub(super) struct ControllerRow {
    pub(super) tick: i32,
    entity_index: i32,
    delta_type: String,
    pawn: Option<u32>,
    hero: Option<u32>,
    slot: Option<serde_json::Value>,
    team: Option<u8>,
    name: Option<String>,
    max_hp: Option<i32>,
}

impl ControllerRow {
    fn slot(&self) -> Option<u8> {
        let value = self.slot.as_ref();
        let as_number = value
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v).ok());
        let as_hex = value
            .and_then(serde_json::Value::as_str)
            .filter(|value| {
                value
                    .get(2..)
                    .is_some_and(|tail| tail.bytes().all(|byte| byte == b'0'))
            })
            .and_then(|value| value.get(..2))
            .and_then(|head| u8::from_str_radix(head, 16).ok());
        as_number.or(as_hex).filter(|slot| (1..=12).contains(slot))
    }

    fn merge(&mut self, update: Self) {
        self.pawn = update.pawn.or(self.pawn);
        self.hero = update.hero.or(self.hero);
        self.slot = update.slot.or(self.slot.take());
        self.team = update.team.or(self.team);
        self.name = update.name.or(self.name.take());
        self.max_hp = update.max_hp.or(self.max_hp);
    }
}

#[derive(Deserialize)]
pub(super) struct PawnRow {
    pub(super) tick: i32,
    entity_index: i32,
    delta_type: String,
    cx: Option<u16>,
    cy: Option<u16>,
    cz: Option<u16>,
    ox: Option<f32>,
    oy: Option<f32>,
    oz: Option<f32>,
    pitch: Option<f32>,
    yaw: Option<f32>,
    camera_pitch: Option<f32>,
    camera_yaw: Option<f32>,
    hp: Option<i32>,
    max_hp: Option<i32>,
}

#[derive(Default)]
struct PawnSnapshot {
    cells: [Option<u16>; 3],
    offsets: [Option<f32>; 3],
    angles: [Option<f32>; 2],
    eye_angles: [Option<f32>; 2],
    hp: i32,
    max_hp: i32,
}

impl PawnSnapshot {
    fn update(&mut self, row: PawnRow) {
        for (old, value) in self.cells.iter_mut().zip([row.cx, row.cy, row.cz]) {
            *old = value.or(*old);
        }
        for (old, value) in self.offsets.iter_mut().zip([row.ox, row.oy, row.oz]) {
            *old = value.or(*old);
        }
        self.angles = [
            row.camera_pitch.or(row.pitch).or(self.angles[0]),
            row.camera_yaw.or(row.yaw).or(self.angles[1]),
        ];
        self.eye_angles = [
            row.pitch.or(self.eye_angles[0]),
            row.yaw.or(self.eye_angles[1]),
        ];
        self.hp = row.hp.unwrap_or(self.hp);
        self.max_hp = row.max_hp.unwrap_or(self.max_hp);
    }

    fn position(&self) -> Option<[f32; 3]> {
        let mut position = [0.0; 3];
        for (axis, coordinate) in position.iter_mut().enumerate() {
            *coordinate = f32::from(self.cells[axis]?) * 512.0 + self.offsets[axis]? - 32768.0;
        }
        position
            .iter()
            .all(|value| value.is_finite())
            .then_some(position)
    }

    fn angles(&self) -> [f32; 2] {
        self.angles.map(|angle| angle.unwrap_or_default())
    }

    fn eye_angles(&self) -> [f32; 2] {
        std::array::from_fn(|axis| {
            self.eye_angles[axis]
                .or(self.angles[axis])
                .unwrap_or_default()
        })
    }
}

pub(super) enum CompatEffect {
    Point(Effect),
    Player(i32, Option<String>),
}

#[derive(Default)]
pub(super) struct CompatState {
    controllers: HashMap<i32, ControllerRow>,
    pawns: HashMap<i32, PawnSnapshot>,
    pub(super) effects: BTreeMap<i32, Vec<CompatEffect>>,
    last_frame: Option<i32>,
}

impl CompatState {
    pub(super) fn apply_controller(&mut self, row: ControllerRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.controllers.remove(&row.entity_index);
        } else if let Some(previous) = self.controllers.get_mut(&row.entity_index) {
            previous.merge(row);
        } else {
            self.controllers.insert(row.entity_index, row);
        }
    }

    pub(super) fn apply_pawn(&mut self, row: PawnRow) {
        if matches!(row.delta_type.as_str(), "delete" | "leave") {
            self.pawns.remove(&row.entity_index);
        } else {
            self.pawns.entry(row.entity_index).or_default().update(row);
        }
    }

    pub(super) fn frame(&mut self, tick: i32) -> Option<Frame> {
        if self
            .last_frame
            .is_some_and(|last| tick - last < SAMPLE_INTERVAL)
        {
            return None;
        }
        let mut players: Vec<_> = self
            .controllers
            .values()
            .filter_map(|controller| {
                let hero = controller.hero.filter(|&hero| hero != 0)?;
                let team = controller.team.filter(|team| matches!(team, 2 | 3))?;
                let slot = controller.slot()?;
                let pawn = self.pawns.get(&entity_index(controller.pawn?)?)?;
                let [pitch, yaw] = pawn.angles();
                Some(Player {
                    slot,
                    hero,
                    team,
                    name: controller
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Player {slot}")),
                    position: pawn.position()?,
                    velocity: [0.; 3],
                    pitch,
                    yaw,
                    eye_angles: pawn.eye_angles(),
                    body_yaw: pawn.eye_angles()[1],
                    hp: pawn.hp,
                    max_hp: controller.max_hp.unwrap_or(pawn.max_hp).max(pawn.hp),
                    flags: PlayerFlags {
                        alive: pawn.hp > 0,
                        ..Default::default()
                    },
                })
            })
            .collect();
        if players.is_empty() {
            return None;
        }
        players.sort_unstable_by_key(|player| player.slot);
        self.last_frame = Some(tick);
        let slots: HashMap<_, _> = self
            .controllers
            .values()
            .filter_map(|controller| {
                Some((
                    entity_index(controller.pawn?)?,
                    (controller.slot()?, controller.team?),
                ))
            })
            .collect();
        let mut effects = Vec::new();
        while self
            .effects
            .first_key_value()
            .is_some_and(|(&event_tick, _)| event_tick <= tick)
        {
            let (event_tick, entries) = self.effects.pop_first().unwrap();
            if event_tick < tick - 128 {
                continue;
            }
            effects.extend(entries.into_iter().filter_map(|entry| match entry {
                CompatEffect::Point(mut effect) => {
                    let &(slot, team) = effect.shot.shooter.and_then(|index| slots.get(&index))?;
                    effect.slot = Some(slot);
                    effect.team = team;
                    Some(effect)
                }
                CompatEffect::Player(index, name) => {
                    let pawn = self.pawns.get(&index)?;
                    let &(slot, team) = slots.get(&index)?;
                    Some(Effect {
                        tick: event_tick,
                        kind: if name.as_deref().is_some_and(is_ultimate_name) {
                            EffectKind::Ultimate
                        } else {
                            EffectKind::Ability
                        },
                        team,
                        slot: Some(slot),
                        target_slot: None,
                        amount: 0,
                        position: pawn.position()?,
                        angles: pawn.angles(),
                        ability_name: name.map(Arc::from),
                        shot: ShotDetails::default(),
                    })
                }
            }));
        }
        Some(Frame {
            tick,
            players,
            effects,
            objectives: Vec::new(),
            links: Vec::new(),
            particles: Vec::new(),
            world_effects: Vec::new(),
        })
    }
}
