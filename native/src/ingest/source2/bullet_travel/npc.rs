//! Join ordinary fire to an observed, owned muzzle. The original effect stays
//! in ParticleManager. Only its separately authored travel can be projected.

use super::super::{
    abilities_vdata::string_token,
    entities::{classify_objective, unsigned, world_object_drawn},
    world_entities::WorldEntities,
};
use super::{
    AbilityBulletTravel, BulletCandidate, BulletTravel, Effect, ParticleMessage, entity_index,
};
use crate::{
    particles::expr::kv_f32,
    source2_resource::resource_id,
    vpk::{read_kv3, shared_pak01},
};
use haste::{entities::fkey_from_path, parser::Context};
use source2_model::kv3::KvValue;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
const ATTACH_POINT_FOLLOW: i32 = 5;

#[derive(Default)]
struct Weapons(HashMap<(u32, u64), Option<AbilityBulletTravel>>);

impl Weapons {
    fn mounted() -> &'static Self {
        static WEAPONS: OnceLock<Weapons> = OnceLock::new();
        WEAPONS.get_or_init(|| {
            shared_pak01()
                .and_then(|vpk| read_kv3(&vpk, "scripts/npc_units.vdata").ok())
                .map(|root| Self::index(&root))
                .unwrap_or_default()
        })
    }

    fn index(root: &KvValue) -> Self {
        let mut table = Self::default();
        let KvValue::Object(units) = root else {
            return table;
        };
        let mut seen = HashSet::new();
        let mut collisions = HashSet::new();
        for (key, unit) in units {
            let token = string_token(key);
            if !seen.insert(token) {
                collisions.insert(token);
            }
            let Some(KvValue::Object(weapons)) = unit.get("m_mapWeaponInfos") else {
                continue;
            };
            for info in weapons.values() {
                let Some(muzzle) = particle(info, "m_szMuzzleFlashEffectName") else {
                    continue;
                };
                // Even an unsupported second variant makes this muzzle ambiguous.
                table
                    .0
                    .entry((token, muzzle))
                    .and_modify(|v| *v = None)
                    .or_insert_with(|| travel(info));
            }
        }
        table.0.retain(|(token, _), _| !collisions.contains(token));
        table
    }
}

fn particle(info: &KvValue, key: &str) -> Option<u64> {
    let path = info.get(key)?.as_string()?.trim();
    path.ends_with(".vpcf").then(|| resource_id(path))
}

fn travel(info: &KvValue) -> Option<AbilityBulletTravel> {
    if let Some(count) = info.get("m_iBullets")
        && kv_f32(count) != Some(1.)
    {
        return None;
    }
    let speed = kv_f32(info.get("m_flBulletSpeed")?)?;
    let gravity_scale = kv_f32(info.get("m_flBulletGravityScale")?)?;
    if !speed.is_finite() || speed <= 0. || !gravity_scale.is_finite() || gravity_scale < 0. {
        return None;
    }
    Some(AbilityBulletTravel {
        particle: particle(info, "m_szBulletTravelTracerParticle")?,
        explode_particle: None,
        speed,
        gravity_scale,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Created,
    Bound,
    Released,
    Invalid,
}

struct Original {
    index: u32,
    owner: u32,
    resource: u64,
    phase: Phase,
}

#[derive(Default)]
pub(super) struct Pending {
    originals: Vec<Original>,
    shots: Vec<(Effect, Option<BulletCandidate>)>,
    overflow: bool,
}

impl Pending {
    pub(super) fn clear(&mut self) {
        self.originals.clear();
        self.shots.clear();
        self.overflow = false;
    }

    pub(super) fn observe_shot(&mut self, shot: Effect, candidate: Option<BulletCandidate>) {
        if self.shots.len() < super::MAX_FLIGHTS {
            self.shots.push((shot, candidate));
        } else {
            self.overflow = true;
        }
    }

    pub(super) fn observe_packet(&mut self, packet: &ParticleMessage) {
        let Some(index) = packet.index else { return };
        if packet.kind == 0 {
            // A new generation can never supply an older CREATE's missing bind.
            if let Some(prev) = self.originals.iter_mut().rev().find(|p| p.index == index)
                && prev.phase != Phase::Released
            {
                prev.phase = Phase::Invalid;
            }
            let Some(create) = &packet.create else { return };
            let Some(owner) = create.owner.filter(|&h| h < 0x00ff_ffff) else {
                return;
            };
            if self.originals.len() == super::MAX_PENDING_CREATES {
                self.overflow = true;
                return;
            }
            self.originals.push(Original {
                index,
                owner,
                resource: create.resource,
                phase: if create.attach_type == Some(ATTACH_POINT_FOLLOW) {
                    Phase::Created
                } else {
                    Phase::Invalid
                },
            });
            return;
        }
        let Some(p) = self.originals.iter_mut().rev().find(|p| p.index == index) else {
            return;
        };
        p.phase = match (p.phase, packet.kind) {
            (Phase::Created, 5)
                if packet.bind.as_ref().is_some_and(|b| {
                    b.point == 0
                        && b.handle == Some(p.owner)
                        && b.attach_type == Some(ATTACH_POINT_FOLLOW)
                        && b.attachment.is_some_and(|a| a > 0)
                }) =>
            {
                Phase::Bound
            }
            (Phase::Bound, 9) => Phase::Released,
            _ => Phase::Invalid,
        };
    }

    fn resolve(&self, weapons: &Weapons, owner: u32, token: u32) -> Option<AbilityBulletTravel> {
        if self.overflow {
            return None;
        }
        let mut matches = self
            .originals
            .iter()
            .filter(|o| o.owner == owner)
            .filter_map(|o| Some((o.phase, weapons.0.get(&(token, o.resource))?)));
        let (Some((Phase::Released, &Some(travel))), None) = (matches.next(), matches.next())
        else {
            return None;
        };
        // Same-tick original travel always wins, independent of packet order.
        (!self
            .originals
            .iter()
            .any(|o| o.owner == owner && o.resource == travel.particle))
        .then_some(travel)
    }
}

impl BulletTravel {
    pub(in crate::ingest::source2) fn discard_npc_pending(&mut self, index: i32) {
        // FireBullets carries only an edict and the PM owner only ten serial
        // bits. Neither can carry evidence across a visible lifetime edge.
        if !self.removals.is_empty() || !self.creates.is_empty() {
            self.resolve_ends(Some(index));
        }
        self.npcs
            .shots
            .retain(|(shot, _)| shot.shot.shooter != Some(index));
        self.npcs
            .originals
            .retain(|p| entity_index(p.owner) != Some(index));
    }

    pub(in crate::ingest::source2) fn remove_npc(&mut self, index: i32) {
        self.discard_npc_pending(index);
        self.flights
            .retain(|f| entity_index(f.owner) != Some(index));
    }

    pub(in crate::ingest::source2) fn resolve_npcs(
        &mut self,
        ctx: &Context,
        tick: i32,
        world: &WorldEntities,
    ) {
        if self.tick != Some(tick) || self.npcs.shots.is_empty() {
            return;
        }
        let Some(entities) = ctx.entities() else {
            return;
        };
        self.resolve_observed(
            tick,
            ctx.tick_interval(),
            Weapons::mounted(),
            |shooter, token| {
                let entity = entities.get(&shooter)?;
                classify_objective(entity)?;
                if !world.visible(shooter)
                    || !world_object_drawn(entity)
                    || unsigned(entity, SUBCLASS) != Some(token)
                {
                    return None;
                }
                Some(((entity.serial() & 0x3ff) << 14) | shooter as u32)
            },
        );
    }

    fn resolve_observed(
        &mut self,
        tick: i32,
        interval: f32,
        weapons: &Weapons,
        mut lifetime: impl FnMut(i32, u32) -> Option<u32>,
    ) {
        // PM has no shot ID. Two shots on the same actor in this tick cannot
        // be assigned by arrival order, even if one of them is unsupported.
        let mut pending = std::mem::take(&mut self.npcs);
        for (shot, candidate) in &pending.shots {
            let (Some(shooter), Some(candidate)) = (shot.shot.shooter, *candidate) else {
                continue;
            };
            if shot.tick != tick
                || pending
                    .shots
                    .iter()
                    .filter(|(s, _)| s.shot.shooter == Some(shooter))
                    .count()
                    != 1
            {
                continue;
            }
            let Some(owner) = lifetime(shooter, candidate.weapon_subclass_id) else {
                continue;
            };
            let Some(authored) = pending.resolve(weapons, owner, candidate.weapon_subclass_id)
            else {
                continue;
            };
            self.insert_flight(&mut shot.clone(), candidate, authored, owner, interval);
        }
        pending.clear();
        self.npcs = pending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::source2::particles::{Bind, Create};

    fn object<const N: usize>(entries: [(&str, KvValue); N]) -> KvValue {
        KvValue::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }

    fn unit(trail: &str, ambiguous: bool) -> KvValue {
        let w = object([
            (
                "m_szBulletTravelTracerParticle",
                KvValue::String(trail.into()),
            ),
            (
                "m_szMuzzleFlashEffectName",
                KvValue::String("flash.vpcf".into()),
            ),
            ("m_flBulletSpeed", KvValue::Float(640.)),
            ("m_flBulletGravityScale", KvValue::Float(0.)),
        ]);
        let entries = if ambiguous {
            object([("one", w.clone()), ("two", w)])
        } else {
            object([("unrelated", w)])
        };
        object([("m_mapWeaponInfos", entries)])
    }

    fn muzzle(owner: u32) -> [ParticleMessage; 3] {
        let msg = |kind| ParticleMessage {
            kind,
            index: Some(33),
            ..Default::default()
        };
        [
            ParticleMessage {
                create: Some(Create {
                    owner: Some(owner),
                    resource: resource_id("flash.vpcf"),
                    attach_type: Some(5),
                }),
                ..msg(0)
            },
            ParticleMessage {
                bind: Some(Bind {
                    handle: Some(owner),
                    point: 0,
                    attach_type: Some(5),
                    attachment: Some(7),
                    ..Default::default()
                }),
                ..msg(5)
            },
            msg(9),
        ]
    }

    fn shoot(b: &mut BulletTravel, tick: i32, token: u32) {
        let mut data = b"\x0a\x00\x12\x00\x28\x0a\x98\x01\x33\x78".to_vec();
        prost::encoding::encode_varint(u64::from(token), &mut data);
        assert!(
            b.fire(
                tick,
                &data,
                &HashMap::from([(76, (2, 3))]),
                &HashMap::new(),
                1. / 64.,
                |_, _| unreachable!()
            )
            .is_none()
        );
    }

    #[test]
    fn npc_uses_original_full_handle_and_only_unique_same_tick_evidence() {
        let owner = 10 + (4 << 14);
        for (name, trail) in [
            ("alpha", "red.vpcf"),
            ("beta", "blue.vpcf"),
            ("alpha", "gold.vpcf"),
        ] {
            let token = string_token(name);
            for case in 0..12 {
                let table = Weapons::index(&object([(name, unit(trail, case == 5))]));
                let mut b = BulletTravel::default();
                let mut packets = muzzle(owner);
                if case == 2 {
                    packets[1].bind.as_mut().unwrap().handle = Some(owner + (1 << 14));
                }
                if case == 3 {
                    packets.swap(1, 2);
                }
                if case == 0 {
                    shoot(&mut b, 7, token);
                }
                for p in &packets {
                    b.particle(if case == 4 { 6 } else { 7 }, p, &HashMap::new());
                }
                if case != 0 {
                    shoot(&mut b, 7, token);
                }
                match case {
                    6 => shoot(&mut b, 7, token),
                    7 => b.remove_npc(10),
                    8 => {
                        let mut native = muzzle(owner);
                        native[0].create.as_mut().unwrap().resource = resource_id(trail);
                        b.particle(7, &native[0], &HashMap::new());
                    }
                    9 => {
                        for p in &packets {
                            b.particle(7, p, &HashMap::new());
                        }
                    }
                    _ => {}
                }
                b.resolve_observed(7, 1. / 64., &table, |_, _| match case {
                    10 => None,
                    11 => Some(owner + (1 << 14)),
                    _ => Some(owner),
                });
                b.end_tick(7);
                assert_eq!(b.flights.len(), usize::from(case < 2), "case {case}");
                if case < 2 {
                    assert_eq!(
                        b.flights[0].launch.appearance.particle.fallback(),
                        Some(resource_id(trail))
                    );
                    let mut samples = Vec::new();
                    b.end_tick(8);
                    b.append_samples(8, &mut samples);
                    assert_eq!(samples[0].position, [10., 0., 0.]);
                    b.end_tick(6);
                    assert!(b.flights.is_empty());
                }
            }
        }
    }

    #[test]
    fn npc_pending_evidence_cannot_cross_visibility_or_colliding_full_generations() {
        #[derive(Clone, Copy)]
        enum Input {
            Shot,
            Muzzle,
            CreateAndBind,
            Release,
            Leave,
            Enter,
        }
        use Input::*;

        let token = string_token("unit");
        let table = Weapons::index(&object([("unit", unit("trail.vpcf", false))]));
        let older = 4;
        let newer = older + 1024;
        let handle = |full: u32| ((full & 0x3ff) << 14) | 10;
        assert_eq!(handle(older), handle(newer));
        let cases: &[(&str, &[Input], bool)] = &[
            ("continuous shot first", &[Shot, Muzzle], true),
            ("continuous muzzle first", &[Muzzle, Shot], true),
            ("old shot", &[Shot, Leave, Enter, Muzzle], false),
            ("old muzzle", &[Muzzle, Leave, Enter, Shot], false),
            (
                "old indexed bind",
                &[CreateAndBind, Leave, Enter, Release, Shot],
                false,
            ),
            ("shot during leave", &[Leave, Shot, Enter, Muzzle], false),
            ("muzzle during leave", &[Leave, Muzzle, Enter, Shot], false),
            (
                "fresh both sides replaced",
                &[Shot, Muzzle, Leave, Enter, Muzzle, Shot],
                true,
            ),
        ];
        for &(name, inputs, new_flight) in cases {
            let mut travel = BulletTravel::default();
            let packets = muzzle(handle(older));
            let emit = |travel: &mut BulletTravel, tick, packets: &[ParticleMessage]| {
                for packet in packets {
                    travel.particle(tick, packet, &HashMap::new());
                }
            };
            shoot(&mut travel, 6, token);
            emit(&mut travel, 6, &packets);
            travel.resolve_observed(6, 1. / 64., &table, |_, _| Some(handle(older)));
            travel.end_tick(6);
            assert_eq!(travel.flights.len(), 1);
            let published = travel.flights[0].launch.identity();
            let mut visible = Some(older);
            for input in inputs {
                match input {
                    Shot => shoot(&mut travel, 7, token),
                    Muzzle => emit(&mut travel, 7, &packets),
                    CreateAndBind => emit(&mut travel, 7, &packets[..2]),
                    Release => emit(&mut travel, 7, &packets[2..]),
                    Leave => {
                        visible = None;
                        travel.discard_npc_pending(10);
                    }
                    Enter => {
                        travel.discard_npc_pending(10);
                        visible = Some(newer);
                    }
                }
            }
            travel.resolve_observed(7, 1. / 64., &table, |_, _| visible.map(handle));
            travel.end_tick(7);
            assert_eq!(travel.flights.len(), 1 + usize::from(new_flight), "{name}");
            assert_eq!(travel.flights[0].launch.identity(), published, "{name}");
            assert_eq!(travel.flights[0].launch.visible_since, 6, "{name}");
            let mut shown = Vec::new();
            travel.append_samples(7, &mut shown);
            assert_eq!(shown[0].position, [10., 0., 0.], "{name}");
        }
    }

    #[test]
    fn npc_terminal_evidence_cannot_cross_the_owner_boundary() {
        let token = string_token("unit");
        let table = Weapons::index(&object([("unit", unit("trail.vpcf", false))]));
        let owner = 10 + (4 << 14); // Same wire handle after full serial 4 -> 1028.
        let launch = |b: &mut BulletTravel, tick| {
            shoot(b, tick, token);
            for p in muzzle(owner) {
                b.particle(tick, &p, &HashMap::new());
            }
            b.resolve_observed(tick, 1. / 64., &table, |_, _| Some(owner));
            b.end_tick(tick);
        };
        let removal = &[8, 10, 16, 51, 24, 0]; // shooter 10, shot 51, pellet 0
        for published in [false, true] {
            let mut b = BulletTravel::default();
            if published {
                launch(&mut b, 6);
                assert_eq!(b.flights.len(), 1);
            }
            b.remove_bullet(7, removal);
            b.discard_npc_pending(10); // LEAVE
            b.discard_npc_pending(10); // CREATE
            launch(&mut b, 7);
            assert_eq!(b.flights.len(), 1);
            assert_eq!(b.flights[0].launch.visible_since, 7);
        }

        let mut b = BulletTravel::default();
        launch(&mut b, 6);
        let mut original = muzzle(owner);
        original[0].create.as_mut().unwrap().resource = resource_id("trail.vpcf");
        b.particle(7, &original[0], &HashMap::new());
        b.remove_npc(10); // DELETE also cuts terminal evidence.
        launch(&mut b, 7);
        assert_eq!(b.flights.len(), 1);
        assert_eq!(b.flights[0].launch.visible_since, 7);
        b.remove_bullet(8, removal);
        b.discard_npc_pending(11); // An unrelated edge cannot drop this removal.
        b.end_tick(8);
        assert!(b.flights.is_empty());
    }

    #[test]
    fn match_visitor_pvs_leave_cannot_join_stale_npc_pending_evidence() -> anyhow::Result<()> {
        use crate::ingest::source2::{FrameSink, MatchVisitor};
        use haste::{
            broadcast::BroadcastFile,
            parser::{Parser, Visitor},
            valveprotos::common::EDemoCommands,
        };
        use std::io::Cursor;

        let mut header = [0u8; 10];
        header[0] = EDemoCommands::DemPacket as u8;
        header[1..5].copy_from_slice(&7i32.to_le_bytes());
        let stream = BroadcastFile::start_reading(Cursor::new(header));
        let mut parser = Parser::from_stream(stream)?;
        parser.run_to_end()?;
        let ctx = parser.context();
        assert_eq!(ctx.tick(), 7);

        let packed = |full: u32| ((full & 0x3ff) << 14) | 10;
        let old_owner = packed(4);
        let new_owner = packed(1028);
        assert_eq!(old_owner, new_owner);
        let token = string_token("unit");
        let table = Weapons::index(&object([("unit", unit("trail.vpcf", false))]));
        let emit = |travel: &mut BulletTravel, tick, owner| {
            for packet in muzzle(owner) {
                travel.particle(tick, &packet, &HashMap::new());
            }
        };
        for leave in [false, true] {
            for muzzle_first in [false, true] {
                let mut visitor = MatchVisitor::new(FrameSink::Inspect {
                    through: 7,
                    inspect: Box::new(|_| true),
                });
                shoot(&mut visitor.bullet_travel, 6, token);
                emit(&mut visitor.bullet_travel, 6, old_owner);
                visitor.bullet_travel.resolve_observed(6, 1. / 64., &table, |_, _| Some(old_owner));
                visitor.bullet_travel.end_tick(6);
                let published = visitor.bullet_travel.flights[0].launch.identity();

                if muzzle_first {
                    emit(&mut visitor.bullet_travel, 7, old_owner);
                } else {
                    shoot(&mut visitor.bullet_travel, 7, token);
                }
                if leave {
                    visitor.on_entity_leave(ctx, 10)?;
                }
                if muzzle_first {
                    shoot(&mut visitor.bullet_travel, 7, token);
                } else {
                    emit(&mut visitor.bullet_travel, 7, new_owner);
                }
                let travel = &mut visitor.bullet_travel;
                // Supply the re-entered occupant, with the same wire bits.
                // No manual pending clear or CREATE here: the LEAVE hook
                // itself must prevent the join, while leaving old flight intact.
                travel.resolve_observed(7, 1. / 64., &table, |_, _| Some(new_owner));
                travel.end_tick(7);
                assert_eq!(travel.flights.len(), 1 + usize::from(!leave));
                assert_eq!(travel.flights[0].launch.identity(), published);
            }
        }
        Ok(())
    }

    #[test]
    fn pending_npc_yields_to_same_tick_hero_but_published_travel_is_not_recycled() {
        let owner = 10 + (4 << 14);
        let token = string_token("unit");
        let table = Weapons::index(&object([("unit", unit("trail.vpcf", false))]));
        let hero = |b: &mut BulletTravel, tick: i32, shot: u8| {
            let bytes = [10, 0, 18, 0, 40, 76, 120, 56, 152, 1, shot, 200, 1, 1];
            b.fire(
                tick,
                &bytes,
                &HashMap::from([(76, (2, 3))]),
                &HashMap::from([(76 + (3 << 14), 2)]),
                1. / 64.,
                |_, _| {
                    Some(AbilityBulletTravel {
                        particle: resource_id("ability.vpcf"),
                        explode_particle: None,
                        speed: 500.,
                        gravity_scale: 1.,
                    })
                },
            )
            .unwrap()
            .shot
            .shooter
        };
        let queue = |b: &mut BulletTravel| {
            shoot(b, 7, token);
            for p in muzzle(owner) {
                b.particle(7, &p, &HashMap::new());
            }
        };
        let capacity = super::super::MAX_FLIGHTS;
        for (npc_first, fill_last) in [(true, true), (false, true), (true, false)] {
            let mut b = BulletTravel::default();
            for id in 0..capacity - 1 {
                assert_eq!(hero(&mut b, 7, id as u8), None);
            }
            if npc_first {
                queue(&mut b);
            }
            if fill_last {
                assert_eq!(hero(&mut b, 7, 90), None);
            }
            if !npc_first {
                queue(&mut b);
            }
            b.resolve_observed(7, 1. / 64., &table, |_, _| Some(owner));
            b.end_tick(7);
            assert_eq!(b.flights.len(), capacity);
            assert_eq!(b.flights.iter().any(|f| f.owner == owner), !fill_last);
            let identities = |b: &BulletTravel| {
                b.flights
                    .iter()
                    .map(|f| f.launch.identity())
                    .collect::<Vec<_>>()
            };
            let before = identities(&b);
            assert_eq!(hero(&mut b, 8, 91), Some(76));
            b.end_tick(8);
            assert_eq!(identities(&b), before);
            b.end_tick(17);
            assert!(b.flights.is_empty());
            assert_eq!(hero(&mut b, 17, 92), None);
            assert_eq!(b.flights[0].launch.entity_index, before[0].0);
            assert_ne!(b.flights[0].launch.serial, before[0].1);
        }
    }

    #[test]
    fn broadcast_npc_travel_has_one_launch_per_recorded_muzzle() -> anyhow::Result<()> {
        use crate::ingest::source2::demo_window::scan_stream;
        use haste::broadcast::BroadcastFile;
        use std::{
            fs::File,
            io::BufReader,
            path::Path,
            sync::{Arc, Mutex},
        };

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
        if !path.is_file() || shared_pak01().is_none() {
            eprintln!("skipping NPC travel: requires mounted NPC VData and broadcast.bin");
            return Ok(());
        }
        let stream = BroadcastFile::start_reading(BufReader::new(File::open(&path)?));
        let launches = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&launches);
        let roots = [
            resource_id("particles/weapon_fx/trooper/trooper_bullet_travel.vpcf"),
            resource_id("particles/trooper/trooper_lob_tracer.vpcf"),
            resource_id("particles/npc/neutrals/generic_neutral/neutral_small_projectile.vpcf"),
        ];
        scan_stream(&path, stream, i32::MAX, move |f| {
            for p in &f.projectiles {
                if p.visible_since == f.tick
                    && super::super::ABILITY_BULLET_INDICES.contains(&p.entity_index)
                    && let Some(index) = roots
                        .iter()
                        .position(|&id| p.appearance.particle.fallback() == Some(id))
                {
                    captured.lock().unwrap().push((f.tick, index));
                }
            }
            true
        })?;
        let launches = launches.lock().unwrap();
        let counts = std::array::from_fn::<_, 3, _>(|i| {
            launches.iter().filter(|(_, idx)| *idx == i).count()
        });
        let bosses: Vec<_> = launches
            .iter()
            .filter_map(|&(tick, id)| (id == 1).then_some(tick))
            .collect();
        assert_eq!(counts, [201, 2, 70], "boss ticks: {bosses:?}");
        assert_eq!(bosses, [111956, 111963]);
        Ok(())
    }
}
