//! Six archived container cue tuples. Test-only constants, not runtime recognition.
use super::{Current, Join, bundled_probe};
use crate::{ingest::source2::particles::ParticleMessage, source2_resource::resource_id};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeMap;

const RESOURCE: u64 = resource_id("particles/environment/breakable_item_container.vpcf");

pub(super) struct Case {
    tick: i32,
    pub(super) index: u32,
    target: u32,
    decoys: usize,
}

const CASES: [Case; 6] = [
    Case { tick: 112596, index: 82969, target: 2639452, decoys: 0 },
    Case { tick: 113210, index: 83327, target: 6309447, decoys: 2 },
    Case { tick: 113510, index: 83479, target: 10438235, decoys: 1 },
    Case { tick: 113600, index: 83585, target: 6129246, decoys: 2 },
    Case { tick: 113813, index: 83800, target: 4687404, decoys: 2 },
    Case { tick: 114199, index: 84162, target: 16451050, decoys: 0 },
];

pub(super) fn case_at(tick: i32) -> Option<&'static Case> {
    CASES.iter().find(|case| case.tick == tick)
}

#[derive(Debug)]
struct ParticleAt {
    order: u64,
    kind: i32,
    create: Option<(u64, Option<u32>, Option<i32>)>,
    current: Option<Result<Current, Join>>,
}

#[derive(Debug)]
struct DebrisAt {
    order: u64,
    target: u32,
    position: [f32; 3],
    current: Result<Current, Join>,
}

#[derive(Default)]
struct AtTick {
    particle: Vec<ParticleAt>,
    debris: Vec<DebrisAt>,
}

#[derive(Default)]
pub(super) struct Evidence(BTreeMap<i32, AtTick>);

impl Evidence {
    pub(super) fn particle(
        &mut self, case: &Case, order: u64, pm: ParticleMessage,
        current: Option<Result<Current, Join>>,
    ) {
        self.0.entry(case.tick).or_default().particle.push(ParticleAt {
            order, kind: pm.kind, create: pm.create.map(|c| (c.resource, c.owner, c.attach_type)),
            current,
        });
    }

    pub(super) fn debris(
        &mut self, case: &Case, order: u64, target: u32, position: [f32; 3],
        current: Result<Current, Join>,
    ) {
        self.0.entry(case.tick).or_default().debris.push(DebrisAt { order, target, position, current });
    }
}

// Intentionally takes only target IDs. No coordinate or nearest-actor fallback.
fn unique_target_index(owner: u32, targets: impl IntoIterator<Item = u32>) -> Option<usize> {
    let mut found = None;
    for (index, target) in targets.into_iter().enumerate() {
        if target == owner && found.replace(index).is_some() {
            return None;
        }
    }
    found
}

fn jointly_current(a: Option<Current>, b: Option<Current>) -> Option<Current> {
    let a = a?;
    (Some(a) == b).then_some(a)
}

#[test]
#[ignore = "same bundled prefix and shared parser receipt as the raw #500 test"]
fn bundled_container_cues_join_exact_current_debris_lifetimes() -> Result<()> {
    let evidence = &bundled_probe()?.containers.0;
    ensure!(evidence.len() == CASES.len(), "missing fixture cue ticks");
    let mut proven = 0;
    let mut decoys = 0;
    for case in &CASES {
        let same_tick = evidence.get(&case.tick).context("missing exact cue tick")?;
        let [create, release] = same_tick.particle.as_slice() else {
            anyhow::bail!("unexpected particle rows at {}: {:?}", case.tick, same_tick.particle);
        };
        ensure!(create.kind == 0 && release.kind == 9 && create.order < release.order);
        ensure!(create.create == Some((RESOURCE, Some(case.target), Some(1))),
            "wrong exact resource, owner or attach at {}", case.tick);
        let hit = unique_target_index(case.target, same_tick.debris.iter().map(|d| d.target))
            .context("same-tick exact #500 target missing or ambiguous")?;
        let exact = &same_tick.debris[hit];
        let distractors = same_tick.debris.iter().filter(|d| {
            d.target != case.target && d.position == exact.position
        }).collect::<Vec<_>>();
        ensure!(distractors.len() == case.decoys, "same-position negatives changed at {}", case.tick);
        assert!(unique_target_index(case.target, distractors.iter().map(|d| d.target)).is_none());
        assert!(unique_target_index(case.target, [case.target, case.target]).is_none());
        decoys += distractors.len();

        let current = jointly_current(create.current.and_then(|sample| sample.ok()), exact.current.ok());
        eprintln!("container tick={} pm={} target={} order(PM_CREATE,PM_RELEASE,#500)=({},{},{}) pm={:?} debris={:?} agreed={:?} same_position_other_targets={:?}",
            case.tick, case.index, case.target, create.order, release.order, exact.order,
            create.current, exact.current, current,
            distractors.iter().map(|d| d.target).collect::<Vec<_>>());
        if let Some(exact_current) = current {
            // Alias with the same wire serial suffix, but another current full lifetime.
            let mut alias = exact_current;
            alias.life.serial ^= 1 << 10;
            assert!(jointly_current(Some(exact_current), Some(alias)).is_none());
            alias = exact_current;
            alias.life.entered_order += 1;
            assert!(jointly_current(Some(exact_current), Some(alias)).is_none());
            assert!(jointly_current(Some(exact_current), None).is_none());
            proven += 1;
        }
    }
    ensure!(decoys == 7, "expected seven actually recorded identical-position false targets");
    ensure!(proven > 0, "all six raw matches lacked a shared observed current model/class/lifetime");
    eprintln!("container exact raw matches=6 shared full-current candidates={proven} unresolved={} same-position negatives={decoys}; no inferred death or gameplay owner", 6-proven);
    Ok(())
}
