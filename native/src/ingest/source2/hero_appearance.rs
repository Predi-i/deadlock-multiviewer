//! Choose between the rigged base appearance and a directly transmitted pawn model.
//! Catalog data never creates a transformation or an ability/combat event.
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct HeroAppearance(HashMap<u32, Baseline>);

struct Baseline {
    normal: u64,
    catalog: Option<u64>,
}

impl HeroAppearance {
    pub(super) fn observe(
        &mut self,
        hero: u32,
        observed: u64,
        catalog: impl FnOnce(u32) -> Option<u64>,
        documented_change: impl FnOnce(u64) -> bool,
    ) -> Option<u64> {
        let baseline = self.0.entry(hero).or_insert_with(|| {
            let catalog = catalog(hero);
            // Old recordings may use a different normal model. An unfamiliar first
            // model alone must not replace the rigged hero with a static prop.
            let normal = match catalog {
                Some(base) if base != observed && documented_change(observed) => base,
                _ => observed,
            };
            Baseline { normal, catalog }
        });
        // Positive evidence outranks an earlier, provisional first observation.
        if baseline.catalog == Some(observed) {
            baseline.normal = observed;
        }
        (observed != baseline.normal).then_some(observed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_recorded_models_for_two_distinct_cold_observer_starts() {
        // Recorded visible full-serial pawn states. The session starts in the
        // alternative form, not at DEM tick 1. This is not a real Live transport.
        for (hero, normal, form) in [
            (80, 0xb851_dea9_4182_9312, 0x2012_08c5_b1af_56d7), // 118405647: 27190..28150
            (16, 0xa39b_c6c0_f838_a322, 0x963b_6fcc_5baf_f5a4), // 115804130: 3266..4005
        ] {
            for (input, expected) in [
                (
                    [form, form, normal, form],
                    [Some(form), Some(form), None, Some(form)],
                ),
                (
                    [normal, form, normal, normal],
                    [None, Some(form), None, None],
                ),
            ] {
                let mut a = HeroAppearance::default();
                let mut reads = 0;
                for (id, want) in input.into_iter().zip(expected) {
                    let actual = a.observe(
                        hero,
                        id,
                        |_| {
                            reads += 1;
                            Some(normal)
                        },
                        |id| id == form,
                    );
                    assert_eq!(actual, want);
                }
                assert_eq!(reads, 1);
            }
        }
    }

    #[test]
    fn missing_ambiguous_or_unfamiliar_catalog_does_not_invent_an_initial_form() {
        for catalog in [None, Some(99)] {
            let mut a = HeroAppearance::default();
            let mut see = |id| a.observe(42, id, |_| catalog, |_| false);
            assert_eq!(see(45), None);
            assert_eq!(see(57), Some(57));
            assert_eq!(see(45), None);
            if catalog.is_some() {
                assert_eq!(see(99), None);
                assert_eq!(see(45), Some(45)); // actual wire model, not an inferred ability
            }
        }
        let mut a = HeroAppearance::default();
        assert_eq!(
            a.observe(7, 45, |_| None, |_| panic!("missing catalog")),
            None
        );
        assert_eq!(
            a.observe(8, 45, |_| Some(45), |_| panic!("already base")),
            None
        );
        assert_eq!(
            a.observe(7, 57, |_| panic!("cached"), |_| panic!("cached")),
            Some(57)
        );
    }

    #[test]
    #[ignore = "mounted Deadlock content and two named recordings; read-only replay SIM"]
    fn mounted_raw_forms_and_cold_start_recover_at_the_exact_recorded_return() -> anyhow::Result<()>
    {
        use super::super::{
            abilities_vdata::documented_model_change, ingest_tests::scan_demo_through,
        };
        use crate::content::hero_models::catalog_base_model;
        use anyhow::ensure;
        use std::sync::{Arc, Mutex};
        let dir = crate::vpk::find_deadlock_root()?.join("game/citadel/replays");
        for (file, hero, serial, enter, leave, normal, form) in [
            (
                "118405647.dem",
                80,
                962,
                27190,
                28150,
                0xb851_dea9_4182_9312,
                0x2012_08c5_b1af_56d7,
            ),
            (
                "115804130.dem",
                16,
                388,
                3266,
                4005,
                0xa39b_c6c0_f838_a322,
                0x963b_6fcc_5baf_f5a4,
            ),
        ] {
            ensure!(catalog_base_model(hero) == Some(normal) && documented_model_change(form));
            let out = Arc::new(Mutex::new(Vec::new()));
            let save = out.clone();
            scan_demo_through(&dir.join(file), leave + 1, move |f| {
                if [enter - 1, enter, leave - 1, leave].contains(&f.tick) {
                    if let Some(p) = f
                        .players
                        .iter()
                        .find(|p| p.hero == hero && p.pawn_serial == Some(serial))
                    {
                        save.lock()
                            .unwrap()
                            .push((f.tick, p.scene_model, p.model_override));
                    }
                }
                true
            })?;
            let locked = out.lock().unwrap();
            assert_eq!(
                locked.as_slice(),
                &[
                    (enter - 1, Some(normal), None),
                    (enter, Some(form), Some(form)),
                    (leave - 1, Some(form), Some(form)),
                    (leave, Some(normal), None)
                ]
            );
            // Independent, fresh appearance state from the real stream's form boundary.
            // No claim that this is a live connection or a captured rendered image.
            let mut cold = HeroAppearance::default();
            for (_, model, want) in &locked[1..] {
                assert_eq!(
                    cold.observe(
                        hero,
                        model.unwrap(),
                        catalog_base_model,
                        documented_model_change
                    ),
                    *want
                );
            }
        }
        Ok(())
    }
}
