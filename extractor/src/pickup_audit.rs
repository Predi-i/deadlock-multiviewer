use crate::audit_coverage::AuditCoverage;
use anyhow::{bail, Context as _, Result};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    entities::{deadlock_coord_from_cell, fkey_from_path, DeltaHeader, Entity},
    fieldvalue::FieldValue,
    fxhash,
    parser::{Context, Parser, Visitor},
    valveprotos::{
        common::{CDemoClassInfo, CUserMsgParticleManager, EDemoCommands},
        prost::Message as _,
    },
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

const MODEL: u64 = fkey_from_path(&[
    "CBodyComponent",
    "m_skeletonInstance",
    "m_modelState",
    "m_hModel",
]);
const SCALE: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_flScale"]);
const SUBCLASS: u64 = fkey_from_path(&["m_nSubclassID"]);
const TEAM: u64 = fkey_from_path(&["m_iTeamNum"]);
const EFFECTS: u64 = fkey_from_path(&["m_fEffects"]);
const LIFE_STATE: u64 = fkey_from_path(&["m_lifeState"]);
const OWNER: u64 = fkey_from_path(&["m_hOwnerEntity"]);
const PARENT: u64 = fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_hParent"]);
const CELLS: [u64; 3] = [
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellX"]),
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellY"]),
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_cellZ"]),
];
const OFFSETS: [u64; 3] = [
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecX"]),
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecY"]),
    fkey_from_path(&["CBodyComponent", "m_skeletonInstance", "m_vecOrigin", "m_vecZ"]),
];

// Pickup / Idol / Rejuv / Spawner / KOTH / XP fields
const LOOT_TYPE: u64 = fkey_from_path(&["m_eLootType"]);
const CURRENCY_VAL: u64 = fkey_from_path(&["m_nCurrencyValue"]);
const MODEL_NAME: u64 = fkey_from_path(&["m_iszModelName"]);
const PICKUP_MODEL_SCALE: u64 = fkey_from_path(&["m_flModelScale"]);
const TARGET_PLAYER: u64 = fkey_from_path(&["m_hTargetPlayer"]);
const TEAM_BIAS: u64 = fkey_from_path(&["m_nTeamBias"]);
const PICKED_UP: u64 = fkey_from_path(&["m_bPickedUp"]);
const DROP_NUMBER: u64 = fkey_from_path(&["m_nDropNumber"]);
const POWERUP_ACTIVE: u64 = fkey_from_path(&["m_bPowerupActive"]);
const NEXT_DROP_TIME: u64 = fkey_from_path(&["m_tNextDropTime"]);
const PICKUP_ACTIVE: u64 = fkey_from_path(&["m_bActive"]);
const ASSIGNED_CLAIMER: u64 = fkey_from_path(&["m_hAssignedClaimer"]);
const VACUUM_TARGET: u64 = fkey_from_path(&["m_hVacuumTarget"]);
const VACUUM_START_POS: u64 = fkey_from_path(&["m_vVacuumStartPos"]);
const VACUUM_POS: u64 = fkey_from_path(&["m_vVacuumPos"]);
const VACUUM_START_TIME: u64 = fkey_from_path(&["m_flVacuumStartTime"]);
const VACUUM_FINISHED: u64 = fkey_from_path(&["m_bVacuumFinished"]);
const GOLD_REWARD: u64 = fkey_from_path(&["m_iGoldReward"]);
const ENABLE_STATE: u64 = fkey_from_path(&["m_nEnableState"]);
const CAPTURE_PROGRESS: u64 = fkey_from_path(&["m_flCaptureProgress"]);
const CAPTURE_OWNER: u64 = fkey_from_path(&["m_nCaptureProgressOwner"]);
const CAPTURING_TEAM: u64 = fkey_from_path(&["m_nActivelyCapturingTeam"]);
const ACTIVE_CAPTURERS: u64 = fkey_from_path(&["m_nActiveCapturers"]);
const XP_LAUNCH_NUM: u64 = fkey_from_path(&["m_nLaunchNum"]);

// GameRules KOTH / Rejuv fields
const GR_KOTH_SCORING_TEAM: u64 = fkey_from_path(&["m_pGameRules", "m_nKothScoringTeam"]);
const GR_KOTH_LOC: u64 = fkey_from_path(&["m_pGameRules", "m_vKothCashInCurrentLocation"]);
const GR_KOTH_CASHIN_START: u64 = fkey_from_path(&["m_pGameRules", "m_timeKothCashInStarted"]);
const GR_KOTH_GIVEUP: u64 = fkey_from_path(&["m_pGameRules", "m_timeKothGiveUp"]);
const GR_KOTH_STATES: u64 = fkey_from_path(&["m_pGameRules", "m_vecTeamKothStates"]);
const GR_AMBER_REJUV: u64 = fkey_from_path(&["m_pGameRules", "m_iAmberRejuvCount"]);
const GR_SAPPHIRE_REJUV: u64 = fkey_from_path(&["m_pGameRules", "m_iSapphireRejuvCount"]);
const GR_MIDBOSS_KILLS: u64 = fkey_from_path(&["m_pGameRules", "m_iMidbossKillCount"]);

fn array_elem(key: u64, idx: u32) -> u64 {
    fxhash::add_u64_to_hash(key, fxhash::add_u64_to_hash(0, u64::from(idx)))
}

fn u32_flex(e: &Entity, k: u64) -> Option<u32> {
    e.get_value::<u32>(&k)
        .or_else(|| u32::try_from(e.get_value::<i32>(&k)?).ok())
        .or_else(|| e.get_value::<u8>(&k).map(u32::from))
}

fn i32_flex(e: &Entity, k: u64) -> Option<i32> {
    e.get_value::<i32>(&k)
        .or_else(|| i32::try_from(e.get_value::<u32>(&k)?).ok())
        .or_else(|| e.get_value::<u8>(&k).map(i32::from))
}

fn str_val(e: &Entity, k: u64) -> Option<String> {
    let (_, val) = e.iter().find(|&(fk, _)| *fk == k)?;
    match val {
        FieldValue::String(b) | FieldValue::BinaryBlock(b) => {
            Some(String::from_utf8_lossy(b).trim_end_matches('\0').to_owned())
        }
        _ => None,
    }
}

fn pos_of(e: &Entity) -> Option<[f32; 3]> {
    let mut p = [0.0; 3];
    for i in 0..3 {
        let cell = e.get_value::<u16>(&CELLS[i])?;
        let off = e.get_value::<f32>(&OFFSETS[i])?;
        p[i] = deadlock_coord_from_cell(cell, off);
    }
    Some(p)
}

fn is_target_class(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.contains("pickup")
        || l.contains("idol")
        || l.contains("koth")
        || l.contains("rift")
        || l.contains("rejuv")
        || l.contains("itemxp")
        || l.contains("powerup")
        || l.contains("capturepoint")
        || l.contains("spawner")
}

#[derive(Default, Serialize)]
struct ClassSummary {
    enters: usize,
    updates: usize,
    leaves: usize,
    deletes: usize,
    models: BTreeSet<String>,
    subclasses: BTreeSet<u32>,
    model_names: BTreeSet<String>,
    samples: Vec<String>,
}

#[derive(Default, Serialize)]
struct AuditReport {
    classes_in_info: BTreeSet<String>,
    observed: BTreeMap<String, ClassSummary>,
    packet_counts: BTreeMap<u32, usize>,
    gamerules_koth_samples: BTreeSet<String>,
    koth_state_samples: Vec<String>,
    idol_timeline: Vec<String>,
    spawner_timeline: Vec<String>,
    rejuv_timeline: Vec<String>,
    koth_entity_timeline: Vec<String>,
    vacuum_timeline: Vec<String>,
    interesting_particles: BTreeMap<String, usize>,
}

struct PickupAudit {
    coverage: AuditCoverage,
    classes: HashMap<u64, String>,
    report: AuditReport,
    particle_names: HashMap<u64, &'static str>,
}

impl PickupAudit {
    fn new() -> Self {
        let known = [
            "particles/environment/powerup_spawner_ambient.vpcf",
            "particles/environment/powerup_spawner_inactive_ambient.vpcf",
            "particles/environment/powerup_spawner_ambient_damaged.vpcf",
            "particles/environment/powerup_spawner_ambient_simple.vpcf",
            "particles/environment/powerup_spawner_buff.vpcf",
            "particles/generic/bridge_buff.vpcf",
            "particles/generic/powerup_spawner_gained.vpcf",
            "particles/environment/soul_jar_return_location.vpcf",
            "particles/environment/soul_jar_summon.vpcf",
            "particles/environment/soul_jar_drop.vpcf",
            "particles/generic/holding_gold_dropped.vpcf",
            "particles/generic/idol_pickup_aura.vpcf",
            "particles/generic/idol_pickup_aura_running.vpcf",
            "particles/generic/idol_pickup_indicator.vpcf",
            "particles/generic/idol_pickup_indicator_enemy.vpcf",
            "particles/generic/idol_pickup_end.vpcf",
            "particles/generic/idol_pickup_end_enemy.vpcf",
            "particles/generic/koth_indicator.vpcf",
            "particles/generic/koth_rift_timer.vpcf",
            "particles/generic/koth_comet_drop_endcap.vpcf",
            "particles/generic/koth_aura.vpcf",
            "particles/npc/escort/escort_arriving.vpcf",
            "particles/npc/escort/escort_arrived.vpcf",
            "particles/npc/escort/escort_spawn.vpcf",
            "particles/environment/rejuv_ambient.vpcf",
            "particles/environment/rejuv_attackable.vpcf",
            "particles/environment/rejuv_frozen_model.vpcf",
            "particles/environment/rejuv_damaged.vpcf",
            "particles/generic/spirit_orb_ambient.vpcf",
            "particles/generic/spirit_orb_ambient_enemy.vpcf",
            "particles/generic/spirit_orb_processing.vpcf",
            "particles/generic/spirit_xp_earned.vpcf",
            "particles/generic/spirit_xp_denied.vpcf",
            "particles/environment/breakable_item_drop.vpcf",
            "particles/environment/breakable_item_container.vpcf",
        ];
        let particle_names = known
            .into_iter()
            .map(|s| (crate::source2_resource::resource_id(s), s))
            .collect();
        Self {
            coverage: AuditCoverage::default(),
            classes: HashMap::new(),
            report: AuditReport::default(),
            particle_names,
        }
    }
}

impl Visitor for &mut PickupAudit {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        self.coverage.observe(header);
        if header.cmd == EDemoCommands::DemClassInfo {
            let info = CDemoClassInfo::decode(data)?;
            for c in info.classes {
                if let Some(name) = c.network_name {
                    if is_target_class(&name) || name.contains("GameRules") {
                        self.report.classes_in_info.insert(name.clone());
                    }
                    self.classes.insert(fxhash::hash_bytes(name.as_bytes()), name);
                }
            }
        }
        Ok(())
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        let Some(name) = self.classes.get(&entity.serializer().serializer_name.hash).cloned() else {
            return Ok(());
        };
        if name == "CCitadelGameRulesProxy" {
            let scoring = i32_flex(entity, GR_KOTH_SCORING_TEAM);
            let loc = entity.get_value::<[f32; 3]>(&GR_KOTH_LOC);
            let started = entity.get_value::<f32>(&GR_KOTH_CASHIN_START);
            let giveup = entity.get_value::<f32>(&GR_KOTH_GIVEUP);
            let len = u32_flex(entity, GR_KOTH_STATES);
            let a_rejuv = i32_flex(entity, GR_AMBER_REJUV);
            let s_rejuv = i32_flex(entity, GR_SAPPHIRE_REJUV);
            let mb = i32_flex(entity, GR_MIDBOSS_KILLS);
            if scoring.is_some() || loc.is_some() || len.is_some() {
                let s = format!(
                    "scoring={scoring:?} loc={loc:?} start={started:?} giveup={giveup:?} koth_len={len:?} rejuv=({a_rejuv:?},{s_rejuv:?}) mb={mb:?}"
                );
                if self.report.gamerules_koth_samples.insert(s.clone()) && self.report.koth_state_samples.len() < 30 {
                    let mut st = Vec::new();
                    for idx in 0..len.unwrap_or(0).min(4) {
                        let base = array_elem(GR_KOTH_STATES, idx);
                        let frac = entity.get_value::<f32>(&fxhash::add_u64_to_hash(base, fxhash::hash_bytes(b"m_flCaptureProgressFrac")));
                        let cnt = i32_flex(entity, fxhash::add_u64_to_hash(base, fxhash::hash_bytes(b"m_nCapturerCount")));
                        let blk = entity.get_value::<bool>(&fxhash::add_u64_to_hash(base, fxhash::hash_bytes(b"m_bIsBlocked")));
                        st.push(format!("[{idx}: frac={frac:?} cnt={cnt:?} blk={blk:?}]"));
                    }
                    self.report.koth_state_samples.push(format!("tick={} {s} states={}", ctx.tick(), st.join(" ")));
                }
            }
            return Ok(());
        }
        if !is_target_class(&name) {
            return Ok(());
        }
        let summary = self.report.observed.entry(name.clone()).or_default();
        if delta == DeltaHeader::CREATE {
            summary.enters += 1;
        } else if delta == DeltaHeader::UPDATE {
            summary.updates += 1;
        } else if delta == DeltaHeader::LEAVE {
            summary.leaves += 1;
        } else if delta == DeltaHeader::DELETE {
            summary.deletes += 1;
        }
        if let Some(m) = entity.get_value::<u64>(&MODEL).filter(|&x| x != 0 && x != u64::MAX) {
            summary.models.insert(format!("{m:016x}"));
        }
        if let Some(sub) = u32_flex(entity, SUBCLASS) {
            summary.subclasses.insert(sub);
        }
        if let Some(mn) = str_val(entity, MODEL_NAME).filter(|s| !s.is_empty()) {
            summary.model_names.insert(mn);
        }

        let describe = || {
            format!(
                "tick={} idx={} ser={} d={:?} pos={:?} model={:?} sub={:?} team={:?} fx={:?} life={:?} scale={:?} owner={:?} parent={:?} target={:?} active={:?} pw_active={:?} next_drop={:?} picked={:?} drop#={:?} loot={:?} val={:?} gold={:?} mname={:?} mscale={:?} bias={:?} claim={:?} vac_t={:?} vac_fin={:?} en={:?} prog={:?} cown={:?} cteam={:?} caps={:?} xp_n={:?}",
                ctx.tick(),
                entity.index(),
                entity.serial(),
                delta,
                pos_of(entity),
                entity.get_value::<u64>(&MODEL).map(|x| format!("{x:016x}")),
                u32_flex(entity, SUBCLASS),
                u32_flex(entity, TEAM),
                u32_flex(entity, EFFECTS),
                u32_flex(entity, LIFE_STATE),
                entity.get_value::<f32>(&SCALE),
                u32_flex(entity, OWNER),
                u32_flex(entity, PARENT),
                u32_flex(entity, TARGET_PLAYER),
                entity.get_value::<bool>(&PICKUP_ACTIVE),
                entity.get_value::<bool>(&POWERUP_ACTIVE),
                entity.get_value::<f32>(&NEXT_DROP_TIME),
                entity.get_value::<bool>(&PICKED_UP),
                i32_flex(entity, DROP_NUMBER),
                i32_flex(entity, LOOT_TYPE),
                i32_flex(entity, CURRENCY_VAL),
                i32_flex(entity, GOLD_REWARD),
                str_val(entity, MODEL_NAME),
                entity.get_value::<f32>(&PICKUP_MODEL_SCALE),
                i32_flex(entity, TEAM_BIAS),
                u32_flex(entity, ASSIGNED_CLAIMER),
                u32_flex(entity, VACUUM_TARGET),
                entity.get_value::<bool>(&VACUUM_FINISHED),
                u32_flex(entity, ENABLE_STATE),
                entity.get_value::<f32>(&CAPTURE_PROGRESS),
                i32_flex(entity, CAPTURE_OWNER),
                i32_flex(entity, CAPTURING_TEAM),
                i32_flex(entity, ACTIVE_CAPTURERS),
                i32_flex(entity, XP_LAUNCH_NUM),
            )
        };

        if summary.samples.len() < 4 && (delta == DeltaHeader::CREATE || summary.samples.is_empty()) {
            summary.samples.push(describe());
        }
        if name.contains("Idol") && self.report.idol_timeline.len() < 80 && delta != DeltaHeader::UPDATE {
            self.report.idol_timeline.push(describe());
        }
        if self.report.vacuum_timeline.len() < 60
            && u32_flex(entity, VACUUM_TARGET).is_some_and(|h| h != 16777215)
        {
            let vpos = entity.get_value::<[f32; 3]>(&VACUUM_POS);
            let vspos = entity.get_value::<[f32; 3]>(&VACUUM_START_POS);
            let vst = entity.get_value::<f32>(&VACUUM_START_TIME);
            self.report.vacuum_timeline.push(format!(
                "{name} {} vpos={vpos:?} vspos={vspos:?} vst={vst:?}",
                describe()
            ));
        }
        if name.contains("PickupItemSpawner") && self.report.spawner_timeline.len() < 40 && delta != DeltaHeader::UPDATE {
            self.report.spawner_timeline.push(describe());
        }
        if name.contains("Rejuv") && self.report.rejuv_timeline.len() < 40 && delta != DeltaHeader::UPDATE {
            self.report.rejuv_timeline.push(describe());
        }
        if (name.contains("Koth") || name.contains("CapturePoint")) && self.report.koth_entity_timeline.len() < 40 && delta != DeltaHeader::UPDATE {
            self.report.koth_entity_timeline.push(describe());
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        if let Some(entities) = ctx.entities() {
            if let Some(entity) = entities.get(&index) {
                if let Some(name) = self.classes.get(&entity.serializer().serializer_name.hash) {
                    if is_target_class(name) {
                        self.report.observed.entry(name.clone()).or_default().leaves += 1;
                    }
                    if name.contains("Idol") && self.report.idol_timeline.len() < 40 {
                        self.report.idol_timeline.push(format!("tick={} idx={index} LEAVE {name}", ctx.tick()));
                    }
                }
            }
        }
        Ok(())
    }

    fn on_packet(&mut self, _: &Context, kind: u32, data: &[u8]) -> Result<()> {
        *self.report.packet_counts.entry(kind).or_default() += 1;
        if kind == 145 {
            if let Ok(msg) = CUserMsgParticleManager::decode(data) {
                if msg.r#type == 0 {
                    if let Some(id) = msg.create_particle.and_then(|c| c.particle_name_index) {
                        if let Some(&name) = self.particle_names.get(&id) {
                            *self.report.interesting_particles.entry(name.to_owned()).or_default() += 1;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let [output, inputs @ ..] = args else {
        bail!("Usage: audit-pickups <report.json> <recording.bin|.dem> [...]");
    };
    anyhow::ensure!(!inputs.is_empty(), "Provide at least one recording");
    AuditCoverage::require_single_input(inputs.len())?;
    let mut coverage = AuditCoverage::default();
    let mut reports = BTreeMap::new();
    for input in inputs {
        let mut audit = PickupAudit::new();
        let reader = BufReader::new(File::open(input).with_context(|| format!("Opening {input}"))?);
        match Path::new(input).extension().and_then(|s| s.to_str()) {
            Some("bin") => Parser::from_stream_with_visitor(BroadcastFile::start_reading(reader), &mut audit)?.run_to_end()?,
            Some("dem") => Parser::from_stream_with_visitor(DemoFile::start_reading(reader)?, &mut audit)?.run_to_end()?,
            _ => bail!("Expected .bin or .dem: {input}"),
        }
        coverage = audit.coverage;
        reports.insert(input.clone(), audit.report);
    }
    let mut writer = BufWriter::new(File::create(output)?);
    serde_json::to_writer_pretty(&mut writer, &reports)?;
    writer.flush()?;
    coverage.emit("audit-pickups")
}
