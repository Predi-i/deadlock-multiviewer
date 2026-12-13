use crate::audit_coverage::AuditCoverage;
mod origins;

use anyhow::{ensure, Context as _, Result};
use haste::{
    demofile::DemoFile,
    demostream::CmdHeader,
    parser::{Context, Parser, Visitor},
    valveprotos::{
        common::{CUserMsgParticleManager, EBaseUserMessages, ParticleMessage},
        prost::Message as _,
    },
};
use haste_broadcast::BroadcastFile;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::Path,
};

#[derive(Default, Serialize)]
struct Audit {
    particle_messages: usize,
    undecodable_messages: usize,
    creates_without_resource: usize,
    unknown_particle_kinds: BTreeMap<i32, usize>,
    index_retirement: IndexRetirement,
    resources: BTreeMap<String, Observation>,
    #[serde(skip)]
    slots: HashMap<u32, String>,
    #[serde(skip)]
    trace: Option<BufWriter<File>>,
    #[serde(skip)]
    reference_trace: bool,
    #[serde(skip)]
    origins: Option<origins::Origins>,
    #[serde(skip)]
    coverage: AuditCoverage,
}

#[derive(Default, Serialize)]
struct Observation {
    creates: usize,
    first_create_tick: i32,
    last_create_tick: i32,
    entity_bindings: usize,
    transforms: usize,
    destroys: usize,
    releases: usize,
    control_points: BTreeSet<i32>,
    runtime_assets: BTreeSet<String>,
}

/// Index receipts from decoded packets, not proof of a GPU lifetime or
/// evidence about packets before a recording started.
#[derive(Default, Serialize)]
struct IndexRetirement {
    releases_seen: usize,
    retired_after_known_create: usize,
    // No currently tracked resource-bearing CREATE (e.g. late/missing CREATE
    // or a duplicate RELEASE). The malformed CREATE count remains separate.
    release_without_observed_create: usize,
    reused_without_release: usize,
    // Direct indexed DESTROY requests, never inferred scope/retirement.
    immediate_destroy_requests: usize,
    soft_destroy_requests: usize,
    destroy_requests_without_payload: usize,
}

impl Audit {
    fn apply(&mut self, tick: i32, packet: CUserMsgParticleManager) {
        use ParticleMessage::*;

        let event = ParticleMessage::try_from(packet.r#type).ok();
        if event.is_none() {
            *self.unknown_particle_kinds.entry(packet.r#type).or_default() += 1;
        }

        if event == Some(GameParticleManagerEventCreate) {
            if self.slots.remove(&packet.index).is_some() {
                self.index_retirement.reused_without_release += 1;
            }
            let Some(id) = packet
                .create_particle
                .and_then(|create| create.particle_name_index)
            else {
                self.creates_without_resource += 1;
                return;
            };
            let id = format!("{id:016x}");
            let observation = self.resources.entry(id.clone()).or_default();
            if observation.creates == 0 {
                observation.first_create_tick = tick;
            }
            observation.creates += 1;
            observation.last_create_tick = tick;
            self.slots.insert(packet.index, id);
            return;
        }

        let observed_id = self.slots.get(&packet.index);
        match event {
            Some(GameParticleManagerEventRelease) => {
                self.index_retirement.releases_seen += 1;
                if observed_id.is_some() {
                    self.index_retirement.retired_after_known_create += 1;
                } else {
                    self.index_retirement.release_without_observed_create += 1;
                }
            }
            Some(GameParticleManagerEventDestroy) => match &packet.destroy_particle {
                Some(event) if event.destroy_immediately.unwrap_or(false) => {
                    self.index_retirement.immediate_destroy_requests += 1;
                }
                Some(_) => self.index_retirement.soft_destroy_requests += 1,
                None => self.index_retirement.destroy_requests_without_payload += 1,
            },
            _ => {}
        }
        let Some(id) = observed_id else { return };
        let observation = self.resources.get_mut(id).expect("slot has an observation");
        match event {
            Some(GameParticleManagerEventUpdateEnt) => {
                observation.entity_bindings += 1;
                if let Some(update) = packet.update_particle_ent {
                    observation
                        .control_points
                        .insert(update.control_point.unwrap_or_default());
                }
            }
            Some(GameParticleManagerEventUpdateTransform) => {
                if let Some(update) = packet.update_particle_transform {
                    observation.transforms += 1;
                    observation
                        .control_points
                        .insert(update.control_point.unwrap_or_default());
                }
            }
            Some(GameParticleManagerEventDestroy) => observation.destroys += 1,
            Some(GameParticleManagerEventRelease) => {
                observation.releases += 1;
                self.slots.remove(&packet.index);
            }
            _ => {}
        }
        observation.runtime_assets.extend(
            [
                packet
                    .set_control_point_model
                    .and_then(|event| event.model_name),
                packet
                    .set_control_point_snapshot
                    .and_then(|event| event.snapshot_name),
                packet
                    .set_texture_attribute
                    .and_then(|event| event.texture_name),
                packet
                    .add_modellist_override_element
                    .and_then(|event| event.model_name),
                packet
                    .set_material_override
                    .and_then(|event| event.material_name),
            ]
            .into_iter()
            .flatten()
            .filter(|path| !path.is_empty()),
        );
    }

    fn trace(&mut self, tick: i32, packet: &CUserMsgParticleManager) -> Result<()> {
        let Some(writer) = &mut self.trace else {
            return Ok(());
        };
        use haste::valveprotos::common::CMsgVector;
        let position = |value: CMsgVector| [value.x, value.y, value.z];
        let create = packet.create_particle.as_ref().map(|create| {
            json!({
                "id": create.particle_name_index.map(|id| format!("{id:016x}")),
                "owner": create.entity_handle,
                "attach_type": create.attach_type,
                "configuration": create.control_point_configuration,
            })
        });
        let transform = packet.update_particle_transform.as_ref().map(|update| {
            json!({
                "point": update.control_point.unwrap_or_default(),
                "position": update.position.map(position),
                "orientation": update.orientation.map(|q| [q.x, q.y, q.z, q.w]),
                "interpolation_interval": update.interpolation_interval,
            })
        });
        let binding = packet.update_particle_ent.as_ref().map(|update| {
            json!({
                "point": update.control_point.unwrap_or_default(),
                "handle": update.entity_handle,
                "attach_type": update.attach_type,
                "attachment": update.attachment,
                "fallback": update.fallback_position.map(position),
            })
        });
        let mut event = json!({"tick": tick, "index": packet.index, "kind": packet.r#type});
        for (key, payload) in [
            ("create", create),
            ("transform", transform),
            ("binding", binding),
        ] {
            if let Some(payload) = payload {
                event[key] = payload;
            }
        }
        if self.reference_trace {
            if let Some(destroy) = &packet.destroy_particle {
                event["destroy"] =
                    json!({"immediate": destroy.destroy_immediately.unwrap_or(false)});
            }
            if let Some(destroy) = &packet.destroy_particle_involving {
                event["destroy"] = json!({
                    "immediate": destroy.destroy_immediately.unwrap_or(false),
                    "handle": destroy.entity_handle,
                });
            }
            if let Some(destroy) = &packet.destroy_particle_named {
                event["destroy"] = json!({
                    "immediate": destroy.destroy_immediately.unwrap_or(false),
                    "handle": destroy.entity_handle,
                    "id": destroy.particle_name_index.map(|id| format!("{id:016x}")),
                    "play_endcap": destroy.play_endcap.unwrap_or(false),
                });
            }
        }
        serde_json::to_writer(&mut *writer, &event)?;
        writer.write_all(b"\n")?;
        Ok(())
    }
}

impl Visitor for &mut Audit {
    fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
        self.coverage.observe(header);
        Ok(())
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        if kind == EBaseUserMessages::UmParticleManager as u32 {
            self.particle_messages += 1;
            match CUserMsgParticleManager::decode(data) {
                Ok(packet) => {
                    self.trace(ctx.tick(), &packet)?;
                    if let Some(origins) = &mut self.origins {
                        origins.apply(&packet);
                    }
                    self.apply(ctx.tick(), packet);
                }
                Err(_) => self.undecodable_messages += 1,
            }
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> Result<()> {
        if let (Some(origins), Some(writer)) = (&mut self.origins, &mut self.trace) {
            origins.sample(ctx, writer)?;
        }
        Ok(())
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    const USAGE: &str = "Usage: audit-particles <replay.dem|broadcast.bin> <observations.json> [--trace events.ndjson | --reference-trace events.ndjson | --reference-trace-with-origins events.ndjson]";
    let (input, output, trace, reference_trace, resolve_origins) = match args {
        [input, output] => (input, output, None, false, false),
        [input, output, option, trace] if option == "--trace" => {
            (input, output, Some(trace), false, false)
        }
        [input, output, option, trace] if option == "--reference-trace" => {
            (input, output, Some(trace), true, false)
        }
        [input, output, option, trace] if option == "--reference-trace-with-origins" => {
            (input, output, Some(trace), true, true)
        }
        _ => anyhow::bail!("{USAGE}"),
    };
    let reader = BufReader::new(File::open(input).with_context(|| format!("Opening {input}"))?);
    let mut audit = Audit {
        trace: trace.map(File::create_new).transpose()?.map(BufWriter::new),
        reference_trace,
        origins: resolve_origins.then(origins::Origins::default),
        ..Default::default()
    };
    let extension = Path::new(input)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("bin") {
        let stream = BroadcastFile::start_reading(reader);
        Parser::from_stream_with_visitor(stream, &mut audit)?.run_to_end()?;
    } else {
        ensure!(
            extension.eq_ignore_ascii_case("dem"),
            "Expected a .bin or .dem recording"
        );
        let stream = DemoFile::start_reading(reader)?;
        Parser::from_stream_with_visitor(stream, &mut audit)?.run_to_end()?;
    }
    if let Some(mut trace) = audit.trace.take() {
        trace.flush()?;
    }
    let mut writer =
        BufWriter::new(File::create_new(output).with_context(|| format!("Creating {output}"))?);
    serde_json::to_writer_pretty(&mut writer, &audit)?;
    writer.flush()?;
    eprintln!(
        "{} particle messages, {} unique create resources",
        audit.particle_messages,
        audit.resources.len()
    );
    audit.coverage.emit("audit-particles")
}

#[cfg(test)]
mod tests {
    use super::*;
    use haste::valveprotos::common::c_user_msg_particle_manager::{
        CreateParticle, UpdateParticleTransform,
    };

    #[test]
    fn unknown_and_retirement_receipts_do_not_infer_missing_lifetimes() {
        use haste::valveprotos::{
            common::c_user_msg_particle_manager::DestroyParticle, prost::Message as _,
        };
        use ParticleMessage::*;
        let mut audit = Audit::default();
        let event = |kind: i32, index| CUserMsgParticleManager {
            r#type: kind,
            index,
            ..Default::default()
        };
        let release = |index| event(GameParticleManagerEventRelease as i32, index);
        let create = |id| {
            let mut packet = event(GameParticleManagerEventCreate as i32, 4);
            packet.create_particle = Some(CreateParticle {
                particle_name_index: id,
                ..Default::default()
            });
            packet
        };
        let destroy = |index, mode: Option<bool>| {
            let mut packet = event(GameParticleManagerEventDestroy as i32, index);
            packet.destroy_particle = mode.map(|immediate| DestroyParticle {
                destroy_immediately: Some(immediate),
            });
            packet
        };

        // A release from a partially observed window is still an observed
        // request, but cannot create or retire a tracked resource.
        audit.apply(1, release(8));
        let unknown = event(4242, 8).encode_to_vec();
        let unknown = CUserMsgParticleManager::decode(&*unknown).expect("decoded unknown enum");
        audit.apply(2, unknown);
        assert!(audit.resources.is_empty() && audit.slots.is_empty());

        audit.apply(3, create(Some(10)));
        audit.apply(4, event(GameParticleManagerEventCanFreeze as i32, 4));
        audit.apply(5, event(-77, 4));
        assert_eq!(audit.slots.get(&4).map(String::as_str), Some("000000000000000a"));

        audit.apply(6, destroy(4, Some(true)));
        audit.apply(7, destroy(4, Some(false)));
        audit.apply(8, destroy(8, None));
        audit.apply(9, release(4));
        audit.apply(10, release(4));
        audit.apply(11, create(Some(11)));
        audit.apply(12, create(Some(12))); // no RELEASE for resource 11
        audit.apply(13, release(4));
        audit.apply(14, create(Some(13)));
        audit.apply(15, create(None));      // legacy slot removal still happens
        audit.apply(16, release(4));

        let json = serde_json::to_value(&audit).expect("audit JSON");
        assert_eq!(json["unknown_particle_kinds"], json!({ "-77": 1, "4242": 1 }));
        assert_eq!(json["index_retirement"], json!({
            "releases_seen": 5,
            "retired_after_known_create": 2,
            "release_without_observed_create": 3,
            "reused_without_release": 2,
            "immediate_destroy_requests": 1,
            "soft_destroy_requests": 1,
            "destroy_requests_without_payload": 1
        }));
        assert_eq!(audit.creates_without_resource, 1);
        assert!(audit.slots.is_empty());
        assert_eq!(audit.resources["000000000000000a"].releases, 1);
        assert_eq!(audit.resources["000000000000000a"].destroys, 2);
        assert_eq!(audit.resources["000000000000000b"].releases, 0);
        assert_eq!(audit.resources["000000000000000c"].releases, 1);
        assert_eq!(audit.resources["000000000000000d"].releases, 0);
    }

    #[test]
    fn released_and_reused_indices_keep_separate_observations() {
        use ParticleMessage::*;
        let mut audit = Audit::default();
        let create = |id| CUserMsgParticleManager {
            r#type: GameParticleManagerEventCreate as i32,
            index: 4,
            create_particle: Some(CreateParticle {
                particle_name_index: Some(id),
                ..Default::default()
            }),
            ..Default::default()
        };
        let transform = |point| CUserMsgParticleManager {
            r#type: GameParticleManagerEventUpdateTransform as i32,
            index: 4,
            update_particle_transform: Some(UpdateParticleTransform {
                control_point: Some(point),
                ..Default::default()
            }),
            ..Default::default()
        };

        audit.apply(10, create(10));
        audit.apply(11, transform(0));
        audit.apply(
            12,
            CUserMsgParticleManager {
                r#type: GameParticleManagerEventRelease as i32,
                index: 4,
                ..Default::default()
            },
        );
        audit.apply(13, transform(2));
        audit.apply(14, create(11));
        audit.apply(14, transform(1));

        let former = &audit.resources["000000000000000a"];
        let current = &audit.resources["000000000000000b"];
        assert_eq!(former.releases, 1);
        assert_eq!(former.control_points, BTreeSet::from([0]));
        assert_eq!(current.control_points, BTreeSet::from([1]));
        assert_eq!(current.first_create_tick, 14);
    }
}
