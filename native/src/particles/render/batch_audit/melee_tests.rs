//! Mounted, recorded melee graphs. Neither a world impact graph nor an
//! owner-bound swing identifies an attacker/victim pair without a second event.
use super::{area_tests::mounted, *};

#[test]
#[ignore = "requires bundled broadcast data and installed VPKs"]
fn recorded_light_and_heavy_melee_phases_reach_cpu_batches_in_both_modes() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/demo/broadcast.bin");
    let frames = crate::ingest::replay_frames(&path).expect("decode recorded melee PM");
    // Authored m_mapAttacks records (C10-melee-vpcf-witness); these cases
    // are not snapped to the closest attack, target, tick or asset name.
    let cases = [
        (112716, 0x42ed_9e63_3d33_4582, "light impact"),
        (112028, 0xa250_20d7_ae59_efbf, "heavy impact"),
        (113210, 0x5945_a804_5ab9_d59e, "light swing"),
        (112021, 0xa533_76fb_f0b6_77c5, "heavy swing"),
    ];
    let samples = cases.map(|(tick, resource, label)| {
        let f = frames
            .iter()
            .find(|f| f.tick == tick)
            .expect("recorded frame tick");
        let mut selected = f
            .native_particles
            .iter()
            .filter(|p| p.visible && p.resource == resource && p.start_tick == tick);
        let sample = selected
            .next()
            .unwrap_or_else(|| panic!("missing {label} input at t{tick}"));
        assert!(selected.next().is_none(), "ambiguous {label} at t{tick}");
        assert!(sample.points.iter().any(|cp| cp.index == 0
            && cp.binding_current
            && cp.position.iter().all(|x| x.is_finite())));
        (sample, label)
    });
    for focus in [false, true] {
        let mut app = mounted(focus, samples.iter().map(|(p, _)| p.resource));
        for &(instance, label) in &samples {
            let mut positive = 0usize;
            for step in [0, 1, 3, 7, 10] {
                let t = instance.start_tick + step;
                {
                    let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
                    timeline.clock = f64::from(t);
                    timeline.native_particles = vec![instance.clone()];
                }
                app.update();
                for span in app
                    .world()
                    .resource::<NativeParticleEngine>()
                    .batch_draws()
                    .flat_map(|(_, span)| span)
                {
                    assert_eq!(
                        (span.resource, span.instance),
                        (instance.resource, instance.id)
                    );
                    // Low cadence may hold the prior valid pose; a later
                    // time, wrong identity or other graph is not a receipt.
                    assert!((instance.start_tick..=t).contains(&span.pose_tick));
                    positive += span.index_count as usize;
                }
            }
            assert!(
                positive > 0,
                "focus={focus}, {label}: no owned indexed CPU geometry"
            );
            let timeline = &mut app.world_mut().resource_mut::<Director>().timeline;
            timeline.clock = f64::from(instance.start_tick - 1);
            timeline.native_particles.clear();
            app.update();
            assert!(
                app.world()
                    .resource::<NativeParticleEngine>()
                    .batch_draws()
                    .next()
                    .is_none(),
                "focus={focus}, {label}: old phase leaked through a rewind"
            );
        }
    }
}
