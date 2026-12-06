mod origins;

use anyhow::{ensure, Context as _, Result};
use haste::{
    demofile::DemoFile,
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
    resources: BTreeMap<String, Observation>,
    #[serde(skip)]
    slots: HashMap<u32, String>,
    #[serde(skip)]
    trace: Option<BufWriter<File>>,
    #[serde(skip)]
    reference_trace: bool,
    #[serde(skip)]
    origins: Option<origins::Origins>,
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

impl Audit {
    fn apply(&mut self, tick: i32, packet: CUserMsgParticleManager) {
        use ParticleMessage::*;

        if packet.r#type == GameParticleManagerEventCreate as i32 {
            self.slots.remove(&packet.index);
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

        let Some(id) = self.slots.get(&packet.index) else {
            return;
        };
        let observation = self.resources.get_mut(id).expect("slot has an observation");
        match ParticleMessage::try_from(packet.r#type) {
            Ok(GameParticleManagerEventUpdateEnt) => {
                observation.entity_bindings += 1;
                if let Some(update) = packet.update_particle_ent {
                    observation
                        .control_points
                        .insert(update.control_point.unwrap_or_default());
                }
            }
            Ok(GameParticleManagerEventUpdateTransform) => {
                if let Some(update) = packet.update_particle_transform {
                    observation.transforms += 1;
                    observation
                        .control_points
                        .insert(update.control_point.unwrap_or_default());
                }
            }
            Ok(GameParticleManagerEventDestroy) => observation.destroys += 1,
            Ok(GameParticleManagerEventRelease) => {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use haste::valveprotos::common::c_user_msg_particle_manager::{
        CreateParticle, UpdateParticleTransform,
    };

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
