//! Enrich the early archived generic fixture selectors, without a second PM tracker.
use super::*;
use anyhow::Context as _;
use prost::Message as _;

const SOFT: u64 = 0x82c8_4e54_4b1a_b301;
const CUT: u64 = 0x0d5d_30cc_7d5c_f0d2;
const CAP: u64 = 12 * 1024 * 1024;
const SOURCE: Source = Source {
    name: "116596729.dem",
    manifest_sha256: "d80230c005cc7e74cdc0a19ac36050a5f886ed2536523c3ac92d58df6e3cea10",
    length: 74_363_151,
    pawn: -1,
    ability: "",
    first: 0,
    through: 489,
    boundaries: &[489],
    resources: &[SOFT, CUT],
};

// Four distinct recorded lifetimes cover six selectors: #122 first, shortest
// and soft stop; #123 repetition and the already-active overlap lead; #124
// overlapping start; #142 a direct immediate destroy of an active address.
const WINDOWS: [(u32, i32, i32, u64, u32, bool); 4] = [
    (122, 120, 121, SOFT, 3_555_399, false),
    (123, 133, 299, SOFT, 3_555_399, false),
    (124, 150, 211, SOFT, 15_122_499, false),
    (142, 420, 489, CUT, 15_122_499, true),
];

#[derive(Debug)]
struct OwnerAtEdge {
    stamp: Stamp,
    address: u32,
    kind: i32,
    packed: Option<u32>,
    owner: Option<Actor>,
    born: Option<(Stamp, Actor)>,
}

struct GenericProbe {
    core: Probe,
    born: BTreeMap<i32, (Stamp, Actor)>,
    edges: Vec<OwnerAtEdge>,
}

impl Visitor for &mut GenericProbe {
    fn on_cmd(&mut self, ctx: &Context, header: &CmdHeader, data: &[u8]) -> Result<()> {
        (&mut self.core).on_cmd(ctx, header, data)
    }

    fn on_entity(&mut self, ctx: &Context, delta: DeltaHeader, entity: &Entity) -> Result<()> {
        (&mut self.core).on_entity(ctx, delta, entity)?;
        let edict = entity.index();
        if !WINDOWS.iter().any(|w| entity_index(w.4) == Some(edict)) {
            return Ok(());
        }
        if delta == DeltaHeader::CREATE {
            self.born
                .insert(edict, (self.core.stamp, Actor::read(entity)));
        } else if delta == DeltaHeader::DELETE {
            self.born.remove(&edict);
        }
        Ok(())
    }

    fn on_entity_leave(&mut self, ctx: &Context, index: i32) -> Result<()> {
        self.born.remove(&index);
        (&mut self.core).on_entity_leave(ctx, index)
    }

    fn on_packet(&mut self, ctx: &Context, kind: u32, data: &[u8]) -> Result<()> {
        let watched = if kind == PARTICLE_MANAGER && self.core.stamp.tick >= SOURCE.first {
            let p = ParticleMessage::decode(data)?;
            p.index
                .filter(|&index| WINDOWS.iter().any(|w| w.0 == index))
                .and_then(|index| {
                    // At the close, use only the already-observed indexed CREATE.
                    // Do not derive its owner from a nearby entity or some other stop.
                    let packed = match p.kind {
                        0 => p.create?.owner,
                        7 => self.core.lifetimes[*self.core.live.get(&index)?].packed,
                        _ => return None,
                    };
                    Some((index, p.kind, packed))
                })
        } else {
            None
        };
        (&mut self.core).on_packet(ctx, kind, data)?;
        if let Some((address, kind, packed)) = watched {
            ensure!(self.edges.len() < 16, "generic exact edge budget");
            let owner = packed_actor(ctx, packed);
            let born = owner.and_then(|owner| self.born.get(&owner.edict).copied());
            self.edges.push(OwnerAtEdge {
                stamp: self.core.stamp,
                address,
                kind,
                packed,
                owner,
                born,
            });
        }
        Ok(())
    }
}

fn closes(edge: Edge) -> bool {
    matches!(
        edge,
        Edge::IndexedDestroy(_)
            | Edge::DestroyInvolving(_)
            | Edge::DestroyNamed(_)
            | Edge::Release
            | Edge::Replaced
    )
}

impl GenericProbe {
    fn verify(&self) {
        let life = |address, start| {
            let mut rows = self
                .core
                .lifetimes
                .iter()
                .filter(|x| x.index == address && x.start.tick == start);
            let row = rows.next().expect("missing archived active PM lifetime");
            assert!(rows.next().is_none());
            row
        };
        let row_at = |address, stamp, kind| {
            let mut rows = self
                .edges
                .iter()
                .filter(|x| x.address == address && x.stamp == stamp && x.kind == kind);
            let row = rows.next().expect("missing exact ordered PM edge");
            assert!(rows.next().is_none());
            row
        };
        let mut closed = BTreeMap::new();
        for (address, start, end, resource, packed, immediate) in WINDOWS {
            let row = life(address, start);
            assert_eq!(row.resource, resource);
            let owner = row.who.expect("full PacketEntities owner at PM CREATE");
            assert!(owner_is(owner, row.who, Some(packed)));
            let create = row_at(address, row.start, 0);
            assert_eq!((create.packed, create.owner), (Some(packed), Some(owner)));
            let (born, created_actor) = create
                .born
                .expect("same actor visible since exact PacketEntities CREATE");
            assert_eq!(created_actor, owner);
            assert!(follows(born, create.stamp));
            let &(stop, edge) = row
                .edges
                .iter()
                .find(|x| closes(x.1))
                .expect("no terminal PM edge");
            assert_eq!((stop.tick, edge), (end, Edge::IndexedDestroy(immediate)));
            assert!(follows(row.start, stop));
            let terminal = row_at(address, stop, 7);
            assert_eq!(terminal.packed, Some(packed));
            if let Some(now) = terminal.owner {
                assert_eq!(now, owner, "recycled owner at PM terminal");
            }
            // Capture an explicit null if the actor is no longer resolvable at
            // receipt. Never substitute the owner's wire serial for a full one.
            closed.insert(address, stop);
        }
        let first = life(122, 120);
        let repeat = life(123, 133);
        let overlap = life(124, 150);
        let cut = life(142, 420);
        assert_eq!(
            self.core
                .lifetimes
                .iter()
                .find(|r| r.resource == SOFT)
                .unwrap()
                .index,
            first.index
        );
        assert_eq!(
            self.core
                .lifetimes
                .iter()
                .filter(|r| r.resource == SOFT)
                .nth(1)
                .unwrap()
                .index,
            repeat.index
        );
        assert!(follows(first.start, repeat.start));
        assert!(follows(repeat.start, overlap.start));
        assert!(follows(overlap.start, closed[&123]) && follows(overlap.start, closed[&124]));
        assert_ne!(repeat.who, overlap.who);
        assert_eq!(closed[&122].tick - first.start.tick, 1);
        assert_eq!(closed[&142].tick - cut.start.tick, 69);
        assert_eq!(self.core.at(489).completed_tick, 489);
    }
}

#[test]
#[ignore = "requires 116596729.dem through tick 489, one bounded 12 MiB prefix"]
fn recorded_a04_generic_selectors_full_actor_and_command_order() -> Result<()> {
    let input = deadlock_replay(SOURCE.name).context("A04 generic exact replay absent")?;
    let file = File::open(input)?;
    assert_eq!(file.metadata()?.len(), SOURCE.length);
    let stream = DemoFile::start_reading(BufReader::new(PrefixFile {
        file,
        pos: 0,
        end: CAP,
    }))?;
    let mut probe = GenericProbe {
        core: Probe::new(SOURCE),
        born: BTreeMap::new(),
        edges: vec![],
    };
    let end = Parser::from_stream_with_visitor(stream, &mut probe)?
        .run_to_end()
        .expect_err("A04 generic EOF before the last watched tick was sealed");
    assert!(
        end.is::<InspectionComplete>(),
        "A04 generic prefix failed: {end:#}"
    );
    eprintln!(
        "[A04_GENERIC] {} manifest_sha256={} size={} prefix_cap={} commands={} edges={:?} lifetimes={:?}",
        SOURCE.name,
        SOURCE.manifest_sha256,
        SOURCE.length,
        CAP,
        probe.core.stamp.command,
        probe.edges,
        probe
            .core
            .lifetimes
            .iter()
            .filter(|x| WINDOWS.iter().any(|w| x.index == w.0))
            .collect::<Vec<_>>()
    );
    probe.verify();
    Ok(())
}
