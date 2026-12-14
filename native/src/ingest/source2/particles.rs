use haste::valveprotos::common::{CMsgQuaternion, CMsgVector};

pub(super) const PARTICLE_MANAGER: u32 = 145;

#[derive(prost::Message)]
pub(super) struct ParticleMessage {
    #[prost(int32, tag = "1")]
    pub(super) kind: i32,
    #[prost(uint32, optional, tag = "2")]
    pub(super) index: Option<u32>,
    #[prost(message, optional, tag = "4")]
    pub(super) create: Option<Create>,
    #[prost(message, optional, tag = "5")]
    pub(super) destroy: Option<Destroy>,
    #[prost(message, optional, tag = "6")]
    pub(super) destroy_involving: Option<DestroyInvolving>,
    #[prost(message, optional, tag = "7")]
    pub(super) update_pos: Option<UpdatePos>,
    #[prost(message, optional, tag = "10")]
    pub(super) update_fallback: Option<UpdatePos>,
    #[prost(message, optional, tag = "11")]
    pub(super) update_offset: Option<UpdateOffset>,
    #[prost(message, optional, tag = "12")]
    pub(super) bind: Option<Bind>,
    #[prost(message, optional, tag = "14")]
    pub(super) visibility: Option<DrawState>,
    #[prost(message, optional, tag = "17")]
    pub(super) update_entity_pos: Option<UpdateEntityPos>,
    #[prost(message, optional, tag = "25")]
    pub(super) tint_and_desat: Option<TintAndDesat>,
    #[prost(message, optional, tag = "26")]
    pub(super) destroy_named: Option<DestroyNamed>,
    #[prost(message, optional, tag = "30")]
    pub(super) transform: Option<ControlPointTransform>,
}

#[derive(prost::Message)]
pub(super) struct UpdatePos {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct UpdateOffset {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) origin_offset: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct UpdateEntityPos {
    #[prost(uint32, optional, tag = "1")]
    pub(super) handle: Option<u32>,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct TintAndDesat {
    #[prost(fixed32, optional, tag = "1")]
    pub(super) tint: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct Create {
    #[prost(fixed64, tag = "1")]
    pub(super) resource: u64,
    #[prost(int32, optional, tag = "2")]
    pub(super) attach_type: Option<i32>,
    #[prost(uint32, optional, tag = "3")]
    pub(super) owner: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct Bind {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(uint32, optional, tag = "2")]
    pub(super) handle: Option<u32>,
    #[prost(int32, optional, tag = "3")]
    pub(super) attach_type: Option<i32>,
    #[prost(int32, optional, tag = "4")]
    pub(super) attachment: Option<i32>,
    #[prost(message, optional, tag = "5")]
    pub(super) fallback: Option<CMsgVector>,
    #[prost(message, optional, tag = "7")]
    pub(super) offset_position: Option<CMsgVector>,
}

#[derive(prost::Message)]
pub(super) struct DrawState {
    #[prost(bool, tag = "1")]
    pub(super) draw: bool,
}

#[derive(prost::Message)]
pub(super) struct Destroy {
    #[prost(bool, tag = "1")]
    pub(super) immediate: bool,
}

#[derive(prost::Message)]
pub(super) struct DestroyInvolving {
    #[prost(bool, tag = "1")]
    pub(super) immediate: bool,
    #[prost(uint32, optional, tag = "3")]
    pub(super) handle: Option<u32>,
}

#[derive(prost::Message)]
pub(super) struct DestroyNamed {
    #[prost(fixed64, tag = "1")]
    pub(super) resource: u64,
    #[prost(uint32, optional, tag = "2")]
    pub(super) owner: Option<u32>,
    #[prost(bool, tag = "3")]
    pub(super) immediate: bool,
}

#[derive(prost::Message)]
pub(super) struct ControlPointTransform {
    #[prost(int32, tag = "1")]
    pub(super) point: i32,
    #[prost(message, optional, tag = "2")]
    pub(super) position: Option<CMsgVector>,
    #[prost(message, optional, tag = "3")]
    pub(super) orientation: Option<CMsgQuaternion>,
}

// D11 replay witness only. These fields are neither production overrides nor
// a new serialized contract: capture the original payload before deciding
// which model/pose provider can safely consume it.
#[cfg(test)]
mod override_probe {
    use super::*;
    use anyhow::Result;
    use haste::{demofile::DemoFile, demostream::CmdHeader, parser::{Context, Parser, Visitor}};
    use prost::Message as _;
    use std::{collections::BTreeMap, fs::File, io::BufReader};

    const SET_MODEL: i32 = 18;
    const SET_SNAPSHOT: i32 = 19;

    #[derive(::prost::Message)]
    struct ObservedPacket {
        #[prost(int32, tag = "1")]
        kind: i32,
        #[prost(uint32, optional, tag = "2")]
        index: Option<u32>,
        #[prost(message, optional, tag = "4")]
        create: Option<Create>,
        #[prost(message, optional, tag = "21")]
        model: Option<NamedControlPoint>,
        #[prost(message, optional, tag = "22")]
        snapshot: Option<NamedControlPoint>,
    }

    #[derive(::prost::Message)]
    struct NamedControlPoint {
        #[prost(int32, optional, tag = "1")]
        point: Option<i32>,
        #[prost(string, optional, tag = "2")]
        path: Option<String>,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Lifetime {
        instance_start: i32,
        ordinal: u32,
        resource: u64,
        owner: Option<u32>,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Receipt {
        tick: i32,
        index: u32,
        kind: i32,
        life: Lifetime,
        point: Option<i32>,
        name: Option<String>,
    }

    struct Probe {
        tick: i32,
        sequence: u32,
        live: BTreeMap<u32, Lifetime>,
        rows: Vec<Receipt>,
    }

    impl Probe {
        fn for_tick(tick: i32) -> Self {
            Self { tick, sequence: 0, live: BTreeMap::new(), rows: Vec::new() }
        }

        fn observe(&mut self, tick: i32, data: &[u8]) -> Result<()> {
            if tick != self.tick {
                return Ok(());
            }
            let p = ObservedPacket::decode(data)?;
            let Some(index) = p.index else { return Ok(()) };
            self.sequence += 1;
            match p.kind {
                0 => {
                    self.live.remove(&index);
                    if let Some(c) = p.create {
                        self.live.insert(index, Lifetime {
                            instance_start: tick, ordinal: self.sequence, resource: c.resource, owner: c.owner,
                        });
                    }
                }
                7 | 9 => {
                    self.live.remove(&index);
                }
                SET_MODEL | SET_SNAPSHOT => {
                    let Some(&life) = self.live.get(&index) else {
                        // This deliberately narrow probe only proves overrides
                        // attached to a same-tick observed CREATE.
                        return Ok(());
                    };
                    let selected = if p.kind == SET_MODEL { p.model } else { p.snapshot };
                    if let Some(entry) = selected {
                        self.rows.push(Receipt {
                            tick, index, kind: p.kind, life, point: entry.point, name: entry.path,
                        });
                    }
                }
                _ => {}
            }
            if self.live.len() > 1024 || self.rows.len() > 1024 {
                anyhow::bail!("single-tick control-point override probe overflow");
            }
            Ok(())
        }
    }

    impl Visitor for &mut Probe {
        fn on_cmd(&mut self, _: &Context, header: &CmdHeader, _: &[u8]) -> Result<()> {
            if header.tick > self.tick {
                return Err(anyhow::Error::msg(super::super::demo_window::InspectionComplete));
            }
            Ok(())
        }

        fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
            if kind == PARTICLE_MANAGER {
                self.observe(ctx.tick(), data)?;
            }
            Ok(())
        }
    }

    #[test]
    fn override_probe_keeps_same_tick_lifetimes_and_optional_clear_separate() -> Result<()> {
        let start = |id, resource, owner| ObservedPacket {
            index: Some(id), create: Some(Create { resource, owner: Some(owner), ..Default::default() }),
            ..Default::default()
        };
        let model = |id, path: &str| ObservedPacket {
            kind: SET_MODEL, index: Some(id), model: Some(NamedControlPoint {
                point: Some(3), path: Some(path.into()),
            }), ..Default::default()
        };
        let snapshot = ObservedPacket {
            kind: SET_SNAPSHOT, index: Some(80), snapshot: Some(NamedControlPoint {
                point: Some(7), path: None,
            }), ..Default::default()
        };
        let mut probe = Probe::for_tick(71);
        let release = ObservedPacket { kind: 9, index: Some(14), ..Default::default() };
        for p in [start(14, 111, 77), start(80, 222, 44), model(14, "models/one.vmdl"),
            release, model(14, "models/stale.vmdl"), start(14, 333, 77), model(14, ""), snapshot]
        {
            probe.observe(71, &p.encode_to_vec())?;
        }
        assert_eq!(probe.rows.len(), 3);
        assert!(probe.rows[0].life.ordinal < probe.rows[1].life.ordinal);
        assert_eq!(probe.rows.iter().map(|p| (p.index, p.life.resource, p.point, p.name.as_deref()))
            .collect::<Vec<_>>(), [
                (14, 111, Some(3), Some("models/one.vmdl")),
                (14, 333, Some(3), Some("")),
                (80, 222, Some(7), None),
            ]);
        Ok(())
    }

    #[test]
    #[ignore = "mounted game demo 141230379 required; replay until a recorded override"]
    fn recorded_control_point_model_yields_the_raw_payload() -> Result<()> {
        let replay = crate::vpk::find_deadlock_root()?.join("game/citadel/replays/141230379.dem");
        let mut found = Probe::for_tick(11688);
        let stream = DemoFile::start_reading(BufReader::new(File::open(replay)?))?;
        let mut parser = Parser::from_stream_with_visitor(stream, &mut found)?;
        match parser.run_to_end() {
            Err(error) if error.is::<super::super::demo_window::InspectionComplete>() => (),
            other => other?,
        }
        drop(parser);
        let rows: Vec<_> = found.rows.iter().filter(|p| p.index == 9462).collect();
        assert_eq!(rows.len(), 1, "model override index 9462; same-tick decoded receipts: {}", found.rows.len());
        let row = rows[0];
        eprintln!("recorded same-tick control-point override (before validation): {row:?}");
        assert_eq!((row.kind, row.life.instance_start, row.life.resource, row.life.owner),
            (SET_MODEL, 11688, 0x1794_daa0_e7e4_c993, Some(15597649)));
        assert_eq!(row.point, Some(2));
        assert_eq!(row.name.as_deref(),
            Some("models/props_gameplay/powerup_tomes/powerup_spirit_tome.vmdl"));
        Ok(())
    }
}
