//! Lookup table for ability projectile visuals decoded from `scripts/abilities.vdata_c`.
//!
//! Source 2 projectiles transmit `m_abilityID` as a 32-bit `CUtlStringToken` (MurmurHash2
//! with Valve's `0x31415926` seed over the lowercase ability subclass key). When a projectile
//! omits `m_hParticleDef` / `m_sParticleName` or `m_hModel` on the wire (for example Grey Talon
//! Guided Owl, Sinclair Magic Bolt, or older replays), this table recovers the authored particle
//! and model resource IDs directly from the game's VData. Abilities fired as bullets can
//! instead author travel visuals on a weapon, with no projectile entity to look up.

mod areas;

use crate::{
    particles::expr::kv_f32,
    source2_projectiles::NULL_MODEL,
    source2_resource::resource_id,
    vpk::{read_kv3, shared_pak01},
};
use source2_model::kv3::KvValue;
use std::{
    collections::{HashMap, HashSet},
    sync::OnceLock,
};

const VALVE_TOKEN_SEED: u32 = 0x3141_5926;
const FIRED_AS_BULLET: &str = "CITADEL_ABILITY_BEHAVIOR_PROJECTILE_FIRED_AS_BULLET";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AbilityProjectileVisuals {
    pub(crate) particle: Option<u64>,
    pub(crate) model: Option<u64>,
    from_custom_model: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AbilityBulletTravel {
    pub(crate) particle: u64,
    pub(crate) explode_particle: Option<u64>,
    pub(crate) speed: f32,
    pub(crate) gravity_scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BulletTracer {
    Primary,
    Assigned(u64),
}

#[derive(Default)]
struct AbilityTable {
    areas: areas::AreaIndex,
    form_models: HashSet<u64>,
    // Only the canonical key and gameplay fields survive the existing one-time parse.
    names: HashMap<u32, Option<String>>,
    parry: HashMap<u64, Option<ParryRole>>,
    projectiles: HashMap<u32, AbilityProjectileVisuals>,
    bullet_travel: HashMap<u32, AbilityBulletTravel>,
    // None marks multiple variant names for the same (actor, resource).
    assigned_tracers: HashMap<(u32, u64), Option<AbilityBulletTravel>>,
}

static TABLE: OnceLock<AbilityTable> = OnceLock::new();

pub(super) fn project_areas(
    tick: i32,
    interval: f32,
    native: &[crate::match_state::particles::NativeParticleInstance],
) -> Vec<crate::match_state::world_effects::WorldEffect> {
    let index = &TABLE.get_or_init(build_table).areas;
    native
        .iter()
        .filter_map(|p| index.sample(tick, interval, p))
        .collect()
}

pub(super) fn ability_token(name: &str) -> Option<u32> {
    let token = string_token(name);
    if name.is_empty() || token == 0 {
        return None;
    }
    match TABLE.get_or_init(build_table).names.get(&token) {
        // A historical name absent from this build still needs an exact live token and slot.
        None => Some(token),
        Some(Some(known)) if known.eq_ignore_ascii_case(name) => Some(token),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParryRole {
    Active,
    Override,
    Deflected,
    Reflected,
    Victim,
}

pub(super) fn parry_role(resource: u64) -> Option<ParryRole> {
    TABLE
        .get_or_init(build_table)
        .parry
        .get(&resource)
        .copied()
        .flatten()
}

/// Match only the observed two-field model-change descriptor, not arbitrary
/// model-name strings (many projectiles and props have those). The lookup is
/// consulted only for a model actually present on the full-serial visible pawn.
pub(super) fn documented_model_change(id: u64) -> bool {
    TABLE.get_or_init(build_table).form_models.contains(&id)
}

fn index_model_changes(v: &KvValue, ids: &mut HashSet<u64>, depth: u8) {
    if depth > 12 {
        return;
    }
    match v {
        KvValue::Object(o) => {
            if o.len() == 2
                && v.get("m_nPriority").and_then(KvValue::as_u32).is_some()
                && let Some(s) = v.get("m_ModelName").and_then(KvValue::as_string)
                && let Some(stem) = s
                    .strip_prefix("models/")
                    .and_then(|p| p.strip_suffix(".vmdl"))
                && stem.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'/' | b'_' | b'-' | b'.')
                })
                && stem.split('/').all(|c| !matches!(c, "" | "." | ".."))
            {
                ids.insert(resource_id(s));
                return;
            }
            for child in o.values() {
                index_model_changes(child, ids, depth + 1);
            }
        }
        KvValue::Array(a) => {
            for child in a {
                index_model_changes(child, ids, depth + 1);
            }
        }
        _ => {}
    }
}

fn index_parry(table: &mut AbilityTable, entry: &KvValue) {
    use ParryRole::*;
    let mut add = |value: Option<&KvValue>, role| {
        if let Some(id) = non_empty_resource(value) {
            table
                .parry
                .entry(id)
                .and_modify(|prior| {
                    if *prior != Some(role) {
                        *prior = None;
                    }
                })
                .or_insert(Some(role));
        }
    };
    // A melee weapon can itself author a success sound, particle and
    // m_ParryActivateParticle. That is not the innate defender ability.
    if entry.get("m_ParryActiveModifier").is_some() && entry.get("m_ActiveParryParticle").is_some()
    {
        add(entry.get("m_ActiveParryParticle"), Active);
        add(entry.get("m_SuccessfulParryParticle"), Deflected);
        add(entry.get("m_SuccessfulAbilityParryParticle"), Reflected);
        add(
            entry
                .get("m_ParryVictimModifier")
                .and_then(|v| v.get("m_strParticleEffect")),
            Victim,
        );
    }
    if let Some(modifiers) = entry
        .get("m_AutoIntrinsicModifiers")
        .and_then(KvValue::as_array)
    {
        for modifier in modifiers {
            add(modifier.get("m_ParryFXOverride"), Override);
        }
    }
}

pub(crate) fn lookup_ability_projectile(
    ability_id: u32,
    wire_particle: Option<u64>,
) -> Option<AbilityProjectileVisuals> {
    TABLE
        .get_or_init(build_table)
        .resolve_projectile(ability_id, wire_particle)
}

/// Use the exact ability token (FireBullets tag 15) only for confirmed ability-as-bullet
/// events. A replacement must match an explicit variant, never just the primary.
pub(crate) fn lookup_ability_bullet_travel(
    ability_id: u32,
    tracer: BulletTracer,
) -> Option<AbilityBulletTravel> {
    TABLE
        .get_or_init(build_table)
        .resolve_travel(ability_id, tracer)
}

impl AbilityTable {
    fn resolve_projectile(
        &self,
        token: u32,
        wire_particle: Option<u64>,
    ) -> Option<AbilityProjectileVisuals> {
        let visual = *self.projectiles.get(&token)?;
        // A different wire effect may already own the mesh. A separately
        // authored canonical body with no trail is still independent.
        if (visual.from_custom_model || visual.particle.is_some())
            && wire_particle.is_some()
            && wire_particle != visual.particle
        {
            return None;
        }
        Some(visual)
    }

    fn resolve_travel(&self, token: u32, tracer: BulletTracer) -> Option<AbilityBulletTravel> {
        // A later token collision invalidates the weapon and all its variants.
        let primary = *self.bullet_travel.get(&token)?;
        match tracer {
            BulletTracer::Primary => Some(primary),
            BulletTracer::Assigned(id) => *self.assigned_tracers.get(&(token, id))?,
        }
    }

    fn index_assigned_tracers(
        &mut self,
        root: &KvValue,
        key: &str,
        token: u32,
        ability: &KvValue,
        primary: AbilityBulletTravel,
    ) {
        let KvValue::Object(fields) = ability else {
            return;
        };
        // A detonation is a stop signal only if the triggered ability points
        // back to this actor. Do not inherit a primary or unrelated explosion.
        let trigger = ability
            .get("m_AbilityToTrigger")
            .and_then(KvValue::as_string)
            .filter(|&name| name != key)
            .and_then(|name| root.get(name))
            .filter(|target| {
                target
                    .get("m_mapDependentAbilities")
                    .and_then(|deps| deps.get(key))
                    .is_some()
            });
        for (field, value) in fields {
            let Some(variant) = field
                .strip_prefix("m_")
                .and_then(|name| name.strip_suffix("TrailParticle"))
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let Some(particle) = bullet_particle(Some(value)) else {
                continue;
            };
            let explode_particle = trigger.and_then(|target| {
                bullet_particle(target.get(&format!("m_Detonate{variant}Particle")))
            });
            self.assigned_tracers
                .entry((token, particle))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(AbilityBulletTravel {
                    particle,
                    explode_particle,
                    ..primary
                }));
        }
    }
}

/// Source 2 `CUtlStringToken` hash (MurmurHash2 over ASCII lowercase bytes, seed `0x31415926`).
pub(crate) fn string_token(name: &str) -> u32 {
    let lower = name.to_ascii_lowercase();
    murmur2_32(lower.as_bytes(), VALVE_TOKEN_SEED)
}

fn murmur2_32(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let mut h = seed ^ (data.len() as u32);
    let mut chunks = data.chunks_exact(4);
    for chunk in &mut chunks {
        let mut k = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        k = k.wrapping_mul(M);
        k ^= k >> 24;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    let rem = chunks.remainder();
    match rem.len() {
        3 => {
            h ^= u32::from(rem[2]) << 16;
            h ^= u32::from(rem[1]) << 8;
            h ^= u32::from(rem[0]);
            h = h.wrapping_mul(M);
        }
        2 => {
            h ^= u32::from(rem[1]) << 8;
            h ^= u32::from(rem[0]);
            h = h.wrapping_mul(M);
        }
        1 => {
            h ^= u32::from(rem[0]);
            h = h.wrapping_mul(M);
        }
        _ => {}
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    h
}

fn non_empty_resource(val: Option<&KvValue>) -> Option<u64> {
    let s = val?.as_string()?.trim();
    if s.is_empty() {
        return None;
    }
    let id = resource_id(s);
    (id != 0 && id != NULL_MODEL).then_some(id)
}

fn extract_from_proj_info(info: &KvValue) -> AbilityProjectileVisuals {
    let particle = non_empty_resource(info.get("m_particle"))
        .or_else(|| non_empty_resource(info.get("m_DefaultParticle")));
    let model = non_empty_resource(info.get("m_ProjectileModel"))
        .or_else(|| non_empty_resource(info.get("m_ModelName")));
    AbilityProjectileVisuals {
        particle,
        model,
        from_custom_model: false,
    }
}

fn custom_projectile_model(info: &KvValue) -> Option<u64> {
    let value = info.get("m_customModel")?;
    let path = value.as_string()?.trim();
    let stem = path.strip_prefix("models/")?.strip_suffix(".vmdl")?;
    if stem.split('/').any(|s| matches!(s, "" | "." | ".."))
        || !stem.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'/' | b'_' | b'-' | b'.')
        })
    {
        return None;
    }
    non_empty_resource(Some(value))
}

fn bullet_particle(value: Option<&KvValue>) -> Option<u64> {
    let path = value?.as_string()?.trim();
    if !path.ends_with(".vpcf") {
        return None;
    }
    non_empty_resource(value)
}

fn extract_bullet_travel(ability: &KvValue) -> Option<AbilityBulletTravel> {
    let behaviors = ability.get("m_AbilityBehaviorsBits")?.as_string()?;
    if !behaviors
        .split('|')
        .any(|flag| flag.trim() == FIRED_AS_BULLET)
    {
        return None;
    }
    // Neither a weapon variant nor a second projectile path can be selected by
    // ability token alone. Never borrow another entry's tracer or motion fields.
    let KvValue::Object(weapons) = ability.get("m_mapWeaponInfos")? else {
        return None;
    };
    if weapons.len() != 1 || ability.get("m_mapProjectileInfos").is_some() {
        return None;
    }
    let primary = weapons.get("primary")?;
    let speed = kv_f32(primary.get("m_flBulletSpeed")?)?;
    let gravity_scale = kv_f32(primary.get("m_flBulletGravityScale")?)?;
    if !speed.is_finite() || speed <= 0.0 || !gravity_scale.is_finite() || gravity_scale < 0.0 {
        return None;
    }
    Some(AbilityBulletTravel {
        particle: bullet_particle(primary.get("m_szBulletTravelTracerParticle"))?,
        explode_particle: bullet_particle(ability.get("m_ExplodeParticle")),
        speed,
        gravity_scale,
    })
}

fn build_table() -> AbilityTable {
    let Some(vpk) = shared_pak01() else {
        return AbilityTable::default();
    };
    let Ok(root) = read_kv3(&vpk, "scripts/abilities.vdata") else {
        return AbilityTable::default();
    };
    index_abilities(&root)
}

fn index_abilities(root: &KvValue) -> AbilityTable {
    let KvValue::Object(obj) = root else {
        return AbilityTable::default();
    };
    let mut table = AbilityTable::default();
    let mut seen = HashSet::with_capacity(obj.len());
    for (key, val) in obj {
        if key.starts_with('_') || key == "generic_data_type" {
            continue;
        }
        index_parry(&mut table, val);
        index_model_changes(val, &mut table.form_models, 0);
        table.areas.observe(val);
        let token = string_token(key);
        // A collision with even a non-ability weapon makes the event ambiguous.
        let unique = seen.insert(token);
        if unique && token != 0 {
            table.names.insert(token, Some(key.clone()));
        } else {
            table.names.insert(token, None);
        }
        if !unique || token == 0 {
            // Neither ordering nor the presence of a trail resolves a token
            // collision. This includes canonical models, not only custom ones.
            table.bullet_travel.remove(&token);
            table.projectiles.remove(&token);
            continue;
        }
        if let Some(travel) = extract_bullet_travel(val) {
            table.bullet_travel.insert(token, travel);
            table.index_assigned_tracers(root, key, token, val, travel);
        }
        let Some(KvValue::Object(proj_map)) = val.get("m_mapProjectileInfos") else {
            continue;
        };
        // A token alone cannot choose between variants. Recover only fields
        // which agree across every candidate (absence is evidence too), never
        // splice a model from one variant onto a different variant's trail.
        let canonical = non_empty_resource(val.get("m_ProjectileModel"))
            .or_else(|| non_empty_resource(val.get("m_ModelName")));
        let mut variants = proj_map.values().map(|info| {
            let mut vis = extract_from_proj_info(info);
            vis.model = vis.model.or(canonical);
            vis
        });
        let Some(mut vis) = variants.next() else {
            continue;
        };
        for candidate in variants {
            if candidate.particle != vis.particle {
                vis.particle = None;
            }
            if candidate.model != vis.model {
                vis.model = None;
            }
        }
        // CCitadelProjectileVData's direct model is independent of its trail.
        // Only a sole primary is identifiable by ability token alone.
        if vis.model.is_none()
            && proj_map.len() == 1
            && let Some(model) = proj_map.get("primary").and_then(custom_projectile_model)
        {
            vis.model = Some(model);
            vis.from_custom_model = true;
        }
        if vis.particle.is_some() || vis.model.is_some() {
            table.projectiles.insert(token, vis);
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object<const N: usize>(entries: [(&str, KvValue); N]) -> KvValue {
        KvValue::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
        )
    }

    #[test]
    fn model_change_support_requires_the_descriptor_not_an_arbitrary_model_name() {
        let path = "models/abilities/future_shape.vmdl";
        let name = || ("m_ModelName", KvValue::String(path.into()));
        let priority = || ("m_nPriority", KvValue::Int(5));
        let mut ids = HashSet::new();
        for rejected in [
            object([name()]),
            object([name(), ("m_RandomValue", KvValue::Int(2))]),
            object([name(), priority(), ("m_ProjectileSpeed", KvValue::Int(33))]),
            object([
                (
                    "m_ModelName",
                    KvValue::String("models/../outside.vmdl".into()),
                ),
                priority(),
            ]),
        ] {
            index_model_changes(&rejected, &mut ids, 0);
        }
        assert!(ids.is_empty());
        index_model_changes(
            &object([(
                "m_AnyFutureModifier",
                KvValue::Array(vec![object([name(), priority()])]),
            )]),
            &mut ids,
            0,
        );
        assert_eq!(ids, HashSet::from([resource_id(path)]));
    }

    #[test]
    fn parry_classification_requires_the_authored_component_and_rejects_alias_conflicts() {
        let mut table = AbilityTable::default();
        let name = "particles/new/fixture.vpcf";
        let id = resource_id(name);
        let value = KvValue::String(name.into());
        index_parry(
            &mut table,
            &object([("m_SuccessfulParryParticle", value.clone())]),
        );
        assert!(table.parry.is_empty());
        index_parry(
            &mut table,
            &object([
                ("m_ParryActiveModifier", object([])),
                ("m_ActiveParryParticle", value.clone()),
            ]),
        );
        assert_eq!(table.parry.get(&id), Some(&Some(ParryRole::Active)));
        let item = object([("m_ParryFXOverride", value)]);
        index_parry(
            &mut table,
            &object([("m_AutoIntrinsicModifiers", KvValue::Array(vec![item]))]),
        );
        assert_eq!(table.parry.get(&id), Some(&None));
    }

    fn travel_weapon(speed: f64, gravity: f64, particle: &str) -> KvValue {
        object([
            ("m_flBulletSpeed", KvValue::Float(speed)),
            ("m_flBulletGravityScale", KvValue::Float(gravity)),
            (
                "m_szBulletTravelTracerParticle",
                KvValue::String(particle.into()),
            ),
        ])
    }

    fn bullet_ability(weapons: KvValue) -> KvValue {
        object([
            (
                "m_AbilityBehaviorsBits",
                KvValue::String(format!("A | {FIRED_AS_BULLET} | B")),
            ),
            ("m_mapWeaponInfos", weapons),
        ])
    }

    #[test]
    fn projectile_recovery_never_splices_incompatible_variants_or_colliding_tokens() {
        let path = |s: &str| KvValue::String(s.into());
        let particle = ("m_particle", path("particles/a.vpcf"));
        let model = ("m_ProjectileModel", path("models/b.vmdl"));
        let first = object([particle.clone()]);
        let second = object([model.clone()]);
        let both = object([particle, model]);
        let ability = |map| object([("m_mapProjectileInfos", map)]);
        let table = index_abilities(&object([
            (
                "one",
                ability(object([
                    ("primary", first.clone()),
                    ("other", second.clone()),
                ])),
            ),
            (
                "two",
                ability(object([("renamed", first.clone()), ("primary", second)])),
            ),
            (
                "same",
                ability(object([("new", both.clone()), ("other", both.clone())])),
            ),
            (
                "common",
                ability(object([("a", first), ("b", both.clone())])),
            ),
            ("alias", ability(object([("primary", both)]))),
            ("ALIAS", KvValue::Null),
        ]));
        let resolve = |name, wire| table.resolve_projectile(string_token(name), wire);
        for key in ["one", "two", "alias"] {
            assert_eq!(resolve(key, None), None);
        }
        let common = resolve("common", None).unwrap();
        assert_eq!(common.particle, Some(resource_id("particles/a.vpcf")));
        assert!(common.model.is_none());
        let same = resolve("same", common.particle).unwrap();
        assert_eq!(same.model, Some(resource_id("models/b.vmdl")));
        assert_eq!(
            resolve("same", Some(resource_id("particles/replacement.vpcf"))),
            None
        );
    }

    #[test]
    fn projectile_custom_model_requires_a_single_valid_primary() {
        let text = |s: &str| KvValue::String(s.into());
        let custom = object([("m_customModel", text("models/direct.vmdl"))]);
        let ability = |map| object([("m_mapProjectileInfos", map)]);
        let primary = |info| ability(object([("primary", info)]));
        let model = |val| {
            index_abilities(&object([("test", val)]))
                .projectiles
                .get(&string_token("test"))
                .and_then(|v| v.model)
        };
        assert_eq!(
            model(primary(custom.clone())),
            Some(resource_id("models/direct.vmdl"))
        );
        for malformed in [
            KvValue::Null,
            KvValue::Int(1),
            text(""),
            text("  "),
            text("models/null.vmdl"),
            text("models/wrong.vpcf"),
            text("models/compiled.vmdl_c"),
            text("models/../outside.vmdl"),
            text("models/.vmdl"),
        ] {
            assert_eq!(model(primary(object([("m_customModel", malformed)]))), None);
        }
        let trail = object([("m_particle", text("particles/trail.vpcf"))]);
        for map in [
            object([("secondary", custom.clone())]),
            object([("primary", trail.clone()), ("secondary", custom.clone())]),
            object([("primary", custom.clone()), ("secondary", trail.clone())]),
        ] {
            assert_eq!(model(ability(map)), None);
        }
        assert_eq!(
            model(object([
                ("m_customModel", text("models/unrelated.vmdl")),
                ("m_mapProjectileInfos", object([("primary", trail)])),
            ])),
            None
        );
        for field in ["m_ProjectileModel", "m_ModelName"] {
            let canonical = text("models/canonical.vmdl");
            let inner = primary(object([
                (field, canonical.clone()),
                ("m_customModel", text("models/direct.vmdl")),
            ]));
            let outer = object([
                (field, canonical),
                (
                    "m_mapProjectileInfos",
                    object([("primary", custom.clone())]),
                ),
            ]);
            for val in [inner, outer] {
                assert_eq!(model(val), Some(resource_id("models/canonical.vmdl")));
            }
        }
    }

    #[test]
    fn projectile_custom_model_rejects_replaced_trails_and_ambiguous_tokens() {
        let text = |s: &str| KvValue::String(s.into());
        let primary = |info| object([("m_mapProjectileInfos", object([("primary", info)]))]);
        let model = ("m_customModel", text("models/direct.vmdl"));
        let trail = ("m_particle", text("particles/trail.vpcf"));
        let body = primary(object([model.clone()]));
        let table = index_abilities(&object([
            ("body", body.clone()),
            ("both", primary(object([model, trail]))),
            (
                "canonical",
                primary(object([("m_ProjectileModel", text("models/old.vmdl"))])),
            ),
            ("FIRST", body.clone()),
            ("first", KvValue::Null),
            ("LAST", KvValue::Null),
            ("last", body),
        ]));
        let resolve = |name, wire| {
            table
                .resolve_projectile(string_token(name), wire)
                .and_then(|v| v.model)
        };
        let matching = Some(resource_id("particles/trail.vpcf"));
        let replacement = Some(resource_id("particles/replacement.vpcf"));
        assert_eq!(
            resolve("both", matching),
            Some(resource_id("models/direct.vmdl"))
        );
        assert_eq!(resolve("both", replacement), None);
        assert_eq!(resolve("body", replacement), None);
        assert_eq!(
            resolve("canonical", replacement),
            Some(resource_id("models/old.vmdl"))
        );
        assert_eq!(resolve("first", None), None);
        assert_eq!(resolve("last", None), None);
    }

    #[test]
    fn projectile_custom_model_resolves_mounted_bodies_without_inventing_particle_models() {
        let Some(pak) = crate::vpk::pak01_path() else {
            return;
        };
        if let Ok(info) = std::fs::read_to_string(pak.with_file_name("steam.inf"))
            && !info
                .lines()
                .any(|line| matches!(line.trim(), "ClientVersion=6912" | "ClientVersion=6913"))
        {
            return;
        }
        // Build 6912: the trap has both a body and a trail. The canister
        // has only a body; it must not disappear from the projectile index.
        let visuals = |name| {
            lookup_ability_projectile(string_token(name), None).map(|v| (v.model, v.particle))
        };
        assert_eq!(string_token("ability_immobilize_trap"), 512_733_154);
        assert_eq!(
            string_token("citadel_ability_mobile_resupply"),
            2_142_734_020
        );
        assert_eq!(
            [
                visuals("ability_immobilize_trap"),
                visuals("citadel_ability_mobile_resupply"),
            ],
            [
                Some((Some(0xcd2d_9f89_5577_4545), Some(0x62a1_ba09_aa35_f354))),
                Some((Some(0xd430_cd37_c2b3_54c9), None)),
            ]
        );
        // Venator's child VPCF owns the trap mesh. Perched Predator specifies
        // models/null.vmdl alongside its particle. Neither has a direct body.
        for (name, particle) in [
            (
                "ability_priest_beartrap",
                "particles/abilities/priest/priest_snaptrap_projectile.vpcf",
            ),
            (
                "ability_perched_predator",
                "particles/abilities/nano/nano_cat_model.vpcf",
            ),
        ] {
            assert_eq!(
                visuals(name),
                Some((None, Some(resource_id(particle)))),
                "{name}"
            );
        }
    }

    #[test]
    fn bullet_travel_requires_explicit_behavior_and_unambiguous_identity() {
        let weapon = travel_weapon(1250.0, 0.0, "particles/test.vpcf");
        let primary = object([("primary", weapon.clone())]);
        let ability = bullet_ability(primary.clone());
        let ordinary = object([
            (
                "m_AbilityBehaviorsBits",
                KvValue::String(format!("{FIRED_AS_BULLET}_OTHER")),
            ),
            ("m_mapWeaponInfos", primary.clone()),
        ]);
        let projectile = object([("m_particle", KvValue::String("other.vpcf".into()))]);
        let dual = object([
            (
                "m_AbilityBehaviorsBits",
                KvValue::String(FIRED_AS_BULLET.into()),
            ),
            ("m_mapWeaponInfos", primary),
            ("m_mapProjectileInfos", object([("primary", projectile)])),
        ]);
        let alternate = object([("scrap", weapon.clone())]);
        let multi = object([("primary", weapon.clone()), ("scrap", weapon)]);
        let root = object([
            ("test", ability.clone()),
            ("gun", ordinary.clone()),
            ("alias", ordinary),
            ("ALIAS", ability),
            ("alternate", bullet_ability(alternate)),
            ("multi", bullet_ability(multi)),
            ("dual", dual),
        ]);
        let table = index_abilities(&root);
        assert_eq!(table.projectiles.len(), 1);
        assert_eq!(
            table.projectiles[&string_token("dual")].particle,
            Some(resource_id("other.vpcf"))
        );
        assert_eq!(table.bullet_travel.len(), 1);
        assert_eq!(
            table.bullet_travel[&string_token("test")],
            AbilityBulletTravel {
                particle: resource_id("particles/test.vpcf"),
                explode_particle: None,
                speed: 1250.0,
                gravity_scale: 0.0,
            }
        );
    }

    #[test]
    fn bullet_travel_rejects_invalid_motion_and_missing_tracers() {
        for weapon in [
            travel_weapon(0.0, 1.0, "test.vpcf"),
            travel_weapon(f64::INFINITY, 1.0, "test.vpcf"),
            travel_weapon(10.0, f64::NAN, "test.vpcf"),
            travel_weapon(10.0, -1.0, "test.vpcf"),
            travel_weapon(10.0, 1.0, " "),
            travel_weapon(10.0, 1.0, "test.vmdl"),
            object([("m_flBulletSpeed", KvValue::Int(100))]),
        ] {
            let ability = bullet_ability(object([("primary", weapon)]));
            assert_eq!(extract_bullet_travel(&ability), None, "{ability:?}");
        }
    }

    #[test]
    fn assigned_travel_requires_a_unique_own_trail_and_reciprocal_detonation() {
        let text = |s: &str| KvValue::String(s.into());
        let weapons = object([("primary", travel_weapon(1250., 1., "default.vpcf"))]);
        let actor = object([
            ("m_AbilityBehaviorsBits", text(FIRED_AS_BULLET)),
            ("m_mapWeaponInfos", weapons.clone()),
            ("m_ExplodeParticle", text("default_burst.vpcf")),
            ("m_AbilityToTrigger", text("trigger")),
            ("m_RedTrailParticle", text("red.vpcf")),
            ("m_BlueTrailParticle", text("shared.vpcf")),
            ("m_GreenTrailParticle", text("shared.vpcf")),
            ("m_TrailParticle", text("generic.vpcf")),
            ("m_BadTrailParticle", text("wrong.vmdl")),
        ]);
        let trigger = object([
            (
                "m_mapDependentAbilities",
                object([("actor", KvValue::Null)]),
            ),
            ("m_DetonateRedParticle", text("red_burst.vpcf")),
            ("m_OtherTrailParticle", text("other.vpcf")),
        ]);
        let table = index_abilities(&object([
            ("actor", actor.clone()),
            ("one_way", actor.clone()),
            ("COLLISION", actor),
            ("collision", KvValue::Null),
            ("primary_only", bullet_ability(weapons)),
            ("trigger", trigger),
        ]));
        let assigned = |actor, path| {
            table.resolve_travel(
                string_token(actor),
                BulletTracer::Assigned(resource_id(path)),
            )
        };
        let red = assigned("actor", "red.vpcf").unwrap();
        assert_eq!(red.particle, resource_id("red.vpcf"));
        assert_eq!(red.explode_particle, Some(resource_id("red_burst.vpcf")));
        assert_eq!((red.speed, red.gravity_scale), (1250., 1.));
        let unpaired = assigned("one_way", "red.vpcf").unwrap();
        assert_eq!(unpaired.explode_particle, None);
        for path in [
            "default.vpcf",
            "shared.vpcf",
            "generic.vpcf",
            "wrong.vmdl",
            "other.vpcf",
        ] {
            assert_eq!(assigned("actor", path), None, "{path}");
        }
        assert_eq!(assigned("primary_only", "red.vpcf"), None);
        assert_eq!(assigned("collision", "red.vpcf"), None);
        let default = table
            .resolve_travel(string_token("actor"), BulletTracer::Primary)
            .unwrap();
        assert_eq!(default.particle, resource_id("default.vpcf"));
        assert_eq!(
            default.explode_particle,
            Some(resource_id("default_burst.vpcf"))
        );
    }

    #[test]
    fn recorded_assigned_trails_resolve_distinct_authored_resources() {
        // Fire and Barrier: 116596729.dem t3849 and t6199. Silence uses
        // the primary graph explicitly: 115804130.dem t2841. All three send
        // the same weapon_info_id (754438087), not an assignment identity.
        let Some(pak) = crate::vpk::pak01_path() else {
            return;
        };
        if let Ok(info) = std::fs::read_to_string(pak.with_file_name("steam.inf"))
            && !info
                .lines()
                .any(|line| matches!(line.trim(), "ClientVersion=6912" | "ClientVersion=6913"))
        {
            return;
        }
        let token = string_token("ability_baba_hexing_brew_throw");
        assert_eq!(token, 1_169_498_311);
        let primary = lookup_ability_bullet_travel(token, BulletTracer::Primary).unwrap();
        assert_eq!(
            primary.particle,
            resource_id("particles/abilities/baba/baba_hexing_bolt_projectile.vpcf")
        );
        assert_ne!(primary.explode_particle, Some(0xf5a2_787a_61fd_78ba));
        for (particle, burst) in [
            (0xf5fb_7377_4b02_ea27, 0xf5a2_787a_61fd_78ba),
            (0x9f98_8abd_a329_0663, 0x6160_7fcb_47f7_575c),
            (0x8d89_8de7_d73d_6b41, 0xff6d_0eeb_7a8f_7982),
        ] {
            let assigned = BulletTracer::Assigned(particle);
            assert_eq!(particle == primary.particle, burst == 0xf5a2_787a_61fd_78ba);
            assert_eq!(
                lookup_ability_bullet_travel(token, assigned),
                Some(AbilityBulletTravel {
                    particle,
                    explode_particle: Some(burst),
                    speed: 1300.,
                    gravity_scale: 1.85,
                })
            );
            assert_eq!(lookup_ability_bullet_travel(18_921_423, assigned), None);
        }
    }

    #[test]
    fn bullet_travel_resolves_authored_deadlock_weapons_only() {
        if shared_pak01().is_none() {
            return;
        }
        // Build 6912. FireBullets tag 15 in 115804130.dem at ticks 3761 and 4229.
        assert_eq!(string_token("ability_ice_grenade"), 18_921_423);
        assert_eq!(lookup_ability_projectile(18_921_423, None), None);
        assert_eq!(
            lookup_ability_bullet_travel(18_921_423, BulletTracer::Primary),
            Some(AbilityBulletTravel {
                particle: 0x343d_7aa4_58bd_6b29,
                explode_particle: Some(0xbcb0_6bba_ea11_ce64),
                speed: 1600.0,
                gravity_scale: 1.0,
            })
        );
        assert_eq!(
            string_token("citadel_ability_chrono_pulse_grenade"),
            58_655_583
        );
        assert_eq!(
            lookup_ability_bullet_travel(58_655_583, BulletTracer::Primary),
            Some(AbilityBulletTravel {
                particle: 0xcca2_4305_4bb9_f082,
                explode_particle: None,
                speed: 1600.0,
                gravity_scale: 1.0,
            })
        );
        let nano = lookup_ability_bullet_travel(
            string_token("ability_nano_proximity_ritual"),
            BulletTracer::Primary,
        )
        .expect("Nano must use her own primary weapon values");
        assert_eq!(nano.particle, 0x714f_798f_398a_c814);
        assert_eq!((nano.speed, nano.gravity_scale), (1800.0, 1.5));

        for key in [
            "weapon_base",
            "citadel_ability_stomp",
            "ability_ratking_scrap_grenade",
            "citadel_ability_hornet_chain",
            "citadel_ability_shiv_dagger",
            "ability_bookworm_dragonfire",
            "upgrade_thermal_detonator",
        ] {
            assert_eq!(
                lookup_ability_bullet_travel(string_token(key), BulletTracer::Primary),
                None,
                "{key}"
            );
        }
        // A dual definition still resolves its original, distinct projectile visual.
        let dragon = lookup_ability_projectile(604_448_162, None).unwrap();
        assert_eq!(
            dragon.particle,
            Some(resource_id(
                "particles/abilities/bookworm/bookworm_dragonfire.vpcf"
            ))
        );
    }

    #[test]
    fn string_token_matches_verified_deadlock_wire_ids() {
        // Verified directly against CDemoSendTables + real replay wire values:
        // CProjectile_Synth_PlasmaFlux.m_abilityID = 1976701714 (0x75d21312)
        assert_eq!(string_token("synth_plasma_flux"), 1_976_701_714);
        assert_eq!(string_token("citadel_ability_stomp"), 0xe027_d057);
    }

    #[test]
    fn abilities_vdata_resolves_real_deadlock_projectile_models_and_particles() {
        if shared_pak01().is_none() {
            return;
        }
        let stomp = lookup_ability_projectile(string_token("citadel_ability_stomp"), None)
            .expect("citadel_ability_stomp must resolve from abilities.vdata_c");
        assert_eq!(
            stomp.particle,
            Some(resource_id(
                "particles/abilities/dynamo/dynamo_gravity_wave.vpcf"
            ))
        );

        let cloak = lookup_ability_projectile(string_token("synth_plasma_flux"), None)
            .expect("synth_plasma_flux must resolve from abilities.vdata_c");
        assert_eq!(
            cloak.particle,
            Some(resource_id(
                "particles/abilities/pocket/pocket_flying_cloak_projectile.vpcf"
            ))
        );

        let owl = lookup_ability_projectile(string_token("ability_guided_arrow"), None)
            .expect("ability_guided_arrow must resolve from abilities.vdata_c");
        assert_eq!(
            owl.model,
            Some(resource_id(
                "models/heroes_staging/grey_talon/grey_talon_owl.vmdl"
            ))
        );
        assert_eq!(
            owl.particle,
            Some(resource_id(
                "particles/abilities/archer/archer_guided_arrow_owl_trail.vpcf"
            ))
        );
    }
}
