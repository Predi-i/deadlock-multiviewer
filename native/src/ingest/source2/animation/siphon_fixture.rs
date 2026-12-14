//! A recorded visual-link witness. It doesn't author a caster aura or prove a
//! gameplay modifier interval.
use crate::{
    ingest::source2::demo_window::scan_demo, source2_resource::resource_id, vpk::find_deadlock_root,
};
use anyhow::Result;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[test]
#[ignore = "mounted 130448715; a single bounded production-parser pass"]
fn recorded_siphon_links_attest_distinct_targets_without_inventing_an_aura() -> Result<()> {
    const BEAM: u64 = resource_id("particles/abilities/abrams/abrams_siphon_life_debuff.vpcf");
    const OWNER_ONLY: u64 = resource_id("particles/abilities/abrams/abrams_siphon_life_buff.vpcf");
    const OWNER: u32 = 7946308;
    let selected = [2413, 2414, 2723, 2724, 4194, 11282, 11335, 11336];
    let path = find_deadlock_root()?.join("game/citadel/replays/130448715.dem");
    let captured = Arc::new(Mutex::new(BTreeMap::new()));
    let output = Arc::clone(&captured);
    scan_demo(&path, *selected.last().unwrap(), move |f| {
        if selected.contains(&f.tick) {
            let caster = f
                .players
                .iter()
                .find(|p| p.pawn_handle == Some(OWNER))
                .expect("exact recorded caster lifetime");
            assert!(caster.pawn_serial.is_some_and(|s| s & 0x3ff == OWNER >> 14));
            assert!(!f.native_particles.iter().any(|p| p.resource == OWNER_ONLY));
            let original_beams: Vec<_> = f
                .links
                .iter()
                .filter(|l| l.resource == BEAM && l.source.handle == OWNER)
                .map(|l| {
                    assert_eq!(l.source.slot, Some(caster.slot));
                    assert_eq!(
                        f.native_particles.iter().filter(|p| p.id == l.id).count(),
                        1,
                        "the link must describe, not re-create, its one original effect"
                    );
                    (l.index, l.target.handle)
                })
                .collect();
            output.lock().unwrap().insert(f.tick, original_beams);
        }
        true
    })?;
    let found = captured.lock().unwrap();
    assert_eq!(found.len(), selected.len());
    assert_eq!(found[&2414], [(516, 13647942)]);
    assert!(found[&2413].is_empty());
    assert!(
        found[&2723]
            .iter()
            .any(|&(index, target)| index == 516 && target == 13647942)
    );
    assert!(found[&2724].iter().all(|&(index, _)| index != 516));
    assert_eq!(
        found[&4194],
        [(1378, 12585711), (1379, 9522141), (1380, 2132933)]
    );
    assert!(found[&11282].is_empty() && found[&11335].is_empty());
    assert_eq!(found[&11336], [(3311, 6914121)]);
    Ok(())
}
