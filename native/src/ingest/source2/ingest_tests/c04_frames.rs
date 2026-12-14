//! Strict consumer-side check of the two independently inspected lifetimes.
use super::{BroadcastFile, scan_stream};
use crate::{
    TICKS_PER_SECOND,
    ingest::source2::abilities_vdata::lookup_ability_projectile,
    match_state::{
        Frame, Timeline,
        projectiles::{Projectile, ProjectileParticle},
    },
};
use anyhow::{Context as _, Result, ensure};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::{Arc, Mutex},
};

// Expected exact archive digest (checked in the independent packet probe and
// by the guarded launcher if it repeats the fingerprint). There is deliberately
// no hash dependency or second fixture read from this test.
const BUNDLE_SHA: &str = "031a76cb25da69f5235ef4ab74dd598bfda98e716df03d20c247ced633532e2d";
const FILE_BYTES: u64 = 6389803;
const BEGIN: i32 = 112020;
const END: i32 = 112150;
const CHECKPOINTS: [i32; 7] = [112020, 112021, 112144, 112145, 112148, 112149, 112150];

#[derive(Clone, Copy)]
struct Case {
    id: (i32, u32),
    start: i32,
    end: i32,
    ability: u32,
    particle: u64,
    // Independently retained source-space positions and raw body-angle bits.
    endpoints: [([u32; 3], [u32; 3]); 2],
}
const CASES: [Case; 2] = [
    Case {
        id: (3505, 368),
        start: 112145,
        end: 112149,
        ability: 2656490109,
        particle: 0x4cbf4c8c2b2861a4,
        endpoints: [
            (
                [0x45f88e00, 0x452c8800, 0x43b53000],
                [0x4337bd64, 0x438007ff, 0x00000000],
            ),
            (
                [0x45f8ecc0, 0x452f8480, 0x43b1d800],
                [0x433bb4e2, 0x438007ff, 0x00000000],
            ),
        ],
    },
    Case {
        id: (4091, 344),
        start: 112021,
        end: 112145,
        ability: 1792983333,
        particle: 0x8f3d45320b8274ab,
        endpoints: [
            (
                [0x45c9a9c0, 0x4594c240, 0x44356000],
                [0x43128fce, 0x42fc1638, 0x00000000],
            ),
            (
                [0x45d56c40, 0x458498c0, 0x43c39000],
                [0x436ec6e0, 0x42fc1638, 0x43340000],
            ),
        ],
    },
];

fn assert_lifetime<'a>(
    samples: impl Iterator<Item = &'a Projectile>,
    c: Case,
    tick: i32,
) -> Option<&'a Projectile> {
    let mut matches = samples.filter(|p| p.identity() == c.id);
    let p = matches.next();
    assert!(matches.next().is_none(), "duplicate {:?} in {tick}", c.id);
    assert_eq!(
        p.is_some(),
        (c.start..c.end).contains(&tick),
        "{:?} at {tick}",
        c.id
    );
    if let Some(p) = p {
        assert_eq!(p.visible_since, c.start);
        assert_eq!(p.appearance.model, None, "NULL_MODEL is not a mesh");
        // The current PM ownership handoff requires a real direct model; these
        // particle-only lifetimes retain the exact wire resource.
        assert_eq!(
            p.appearance.particle,
            ProjectileParticle::Fallback(c.particle)
        );
        assert!(
            p.rotation
                .is_some_and(|angles| angles.into_iter().all(f32::is_finite))
        );
        if tick == c.start || tick == c.end - 1 {
            let i = usize::from(tick != c.start);
            let (point, angles) = c.endpoints[i];
            assert_eq!(p.position.map(f32::to_bits), point, "{:?} at {tick}", c.id);
            assert_eq!(
                p.rotation.unwrap().map(f32::to_bits),
                angles,
                "{:?} at {tick}",
                c.id
            );
        }
    }
    p
}

#[test]
#[ignore = "strict source-pinned bundled replay decode; run in a guarded replay slot"]
fn recorded_c04_exact_frames_rewind_without_readmitting_retired_lifetimes() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    let file = File::open(&path).context("bundled replay is required, not a skip")?;
    ensure!(
        file.metadata()?.len() == FILE_BYTES,
        "bundled length changed"
    );
    let mut data = Vec::with_capacity(FILE_BYTES as usize);
    file.take(FILE_BYTES).read_to_end(&mut data)?;
    ensure!(data.len() == FILE_BYTES as usize, "short bundled source");
    let capture = Arc::new(Mutex::new((BEGIN, Vec::with_capacity(CHECKPOINTS.len()))));
    let collect = Arc::clone(&capture);
    scan_stream(
        &path,
        BroadcastFile::start_reading(Cursor::new(data)),
        END,
        move |frame| {
            if (BEGIN..=END).contains(&frame.tick) {
                let mut rows = collect.lock().unwrap();
                assert_eq!(frame.tick, rows.0, "missing, duplicate or unsealed frame");
                for c in CASES {
                    assert_lifetime(frame.projectiles.iter(), c, frame.tick);
                }
                rows.0 += 1;
                if CHECKPOINTS.contains(&frame.tick) {
                    rows.1.push(frame.clone());
                }
            }
            true
        },
    )?;
    let (next, checkpoints): (i32, Vec<Frame>) = Arc::into_inner(capture)
        .context("frame inspector retained unexpected readers")?
        .into_inner()
        .unwrap();
    assert_eq!(next, END + 1);
    assert!(checkpoints.iter().map(|f| f.tick).eq(CHECKPOINTS));
    // An unavailable authored registry stays explicitly unknown. If the mounted
    // exact definition is present, this fixture must really select no body.
    let mounted_model =
        CASES.map(|c| lookup_ability_projectile(c.ability, Some(c.particle)).map(|v| v.model));
    assert!(
        mounted_model
            .into_iter()
            .flatten()
            .all(|model| model.is_none())
    );

    let mut timeline = Timeline::new(checkpoints);
    timeline.advance(0., true);
    let visits = [
        112020., 112021., 112144., 112144.5, 112145., 112148., 112148.5, 112149., 112150.,
    ];
    for pass in 0..2 {
        for clock in visits {
            timeline.advance((clock - timeline.clock) / TICKS_PER_SECOND, true);
            let tick = clock.floor() as i32;
            assert_eq!((timeline.clock, timeline.last_tick), (clock, Some(tick)));
            for c in CASES {
                let expected = assert_lifetime(timeline.projectile_samples(), c, tick);
                let mut poses = timeline
                    .projectile_poses()
                    .filter(|(p, _)| p.identity() == c.id);
                let presented = poses.next();
                assert!(poses.next().is_none());
                assert_eq!(
                    presented.map(|(_, pose)| pose.source_position),
                    expected.map(|p| p.position)
                );
            }
        }
        // Real Demo advance loop from the last captured tick to the original
        // pre-onset frame, not a fake latch or parser seek that skips history.
        if pass == 0 {
            let old = timeline.particle_stamp();
            timeline.advance(1. / TICKS_PER_SECOND, true);
            assert_eq!(timeline.last_tick, Some(END));
            timeline.advance(0., true);
            assert_eq!(
                (timeline.clock, timeline.last_tick),
                (f64::from(BEGIN), Some(BEGIN))
            );
            assert_ne!(timeline.particle_stamp(), old);
        }
    }
    eprintln!(
        "[C04_FRAME] expected_sha={BUNDLE_SHA} bounded_bytes={FILE_BYTES} frame_ticks={BEGIN}..={END} warden=4 tier2=124 model_lookup={mounted_model:?} rewind=2-pass"
    );
    Ok(())
}
