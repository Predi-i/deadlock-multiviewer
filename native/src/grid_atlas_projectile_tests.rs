//! Staggered atlas scheduling only. An eligible tile is not evidence of GPU submission.
use super::*;
use crate::{
    TICKS_PER_SECOND,
    match_state::{
        Frame, Timeline,
        projectiles::{Projectile, ProjectileAppearance},
    },
    particles::render::ParticleCadence,
};
use bevy::camera::CameraProjection;

const SHOT: Projectile = Projectile {
    entity_index: 19,
    serial: 5,
    visible_since: 4229,
    appearance: ProjectileAppearance {
        model: None,
        particle: crate::match_state::projectiles::ProjectileParticle::Fallback(11),
    },
    position: [0., 1000., 0.],
    rotation: None,
    scale: None,
    radius: None,
    width: None,
};

fn frame(tick: i32, samples: &[Projectile]) -> Frame {
    Frame {
        tick,
        projectiles: samples.to_vec(),
        players: vec![],
        effects: vec![],
        objectives: vec![],
        world_props: vec![],
        links: vec![],
        native_particles: vec![],
        world_effects: vec![],
        pickups: vec![],
        urns: vec![],
        urn_return: None,
        rifts: vec![],
        match_time_secs: None,
    }
}

fn camera(x: f32) -> ExtractedSlotCam {
    let pos = Vec3::X * x;
    let projection = PerspectiveProjection {
        fov: std::f32::consts::FRAC_PI_2,
        aspect_ratio: 1.,
        ..default()
    };
    let clip = projection.get_clip_from_view() * Mat4::from_translation(-pos);
    ExtractedSlotCam {
        active: true,
        pos,
        layers_mask: layers_to_mask(None),
        frustum: Frustum::from_clip_from_world(&clip),
        ..default()
    }
}

struct Grid {
    perf: PerformanceSettings,
    replay: Option<Timeline>,
    particles: ParticleCadence,
    extract: GridAtlasExtract,
    gpu: GridAtlasGpu,
}

impl Grid {
    fn new(cadence: TileCadence) -> Self {
        Self {
            perf: PerformanceSettings::new(Some(60), cadence),
            replay: Some(Timeline::new(Vec::new())),
            particles: default(),
            extract: GridAtlasExtract {
                slots: std::array::from_fn(|i| camera(i as f32 * 100.)),
                ..default()
            },
            gpu: default(),
        }
    }

    fn step(&mut self, timeline: &Timeline) -> u16 {
        self.perf.advance_cadence(false);
        self.extract.dirty_mask = self.perf.dirty_slot_mask();
        self.extract.preview_distance = self.perf.effective_preview_distance(95.);
        if self
            .particles
            .begin_rebuild(timeline, self.perf.particle_sim_step(), false)
            .is_some()
        {
            self.particles
                .rebuild_projectile_poses(timeline)
                .for_each(drop);
        }
        self.extract.projectiles.extract(
            timeline.clock,
            timeline.particle_stamp(),
            self.perf.cadence,
            self.particles.presented_projectiles(),
        );
        let active = self.extract.active_mask();
        let mask = self.gpu.schedule_slots(&mut self.extract, active, false);
        self.gpu.mark_encoded();
        mask
    }

    fn at(&mut self, tick: i32, samples: &[Projectile]) -> u16 {
        // Each call is the next presentation of the same replay, including
        // rewinds. A new Timeline is a new presentation namespace, not motion
        // of a projectile within the current namespace.
        let mut timeline = self.replay.take().expect("synthetic replay");
        timeline.clock = f64::from(tick);
        timeline.latch(&frame(tick, samples));
        let mask = self.step(&timeline);
        self.replay = Some(timeline);
        mask
    }

    fn warm(&mut self, frames: i32) {
        for tick in 4229 - frames..4229 {
            self.at(tick, &[]);
        }
    }
}

#[test]
fn low_two_tick_lifetime_survives_missed_and_aligned_phases() {
    for (warm, cadence, expected) in [
        (4, [0x0f0, 0xf00, 0x00f], [0x0f1, 0xf00, 0x00f]),
        (6, [0x00f, 0x0f0, 0xf00], [0x00f, 0x0f0, 0xf01]),
    ] {
        let mut grid = Grid::new(TileCadence::Low);
        grid.warm(warm);
        let moved = Projectile {
            position: [25., 1000., 0.],
            ..SHOT
        };
        let mut timeline = Timeline::new(vec![
            frame(4229, &[SHOT]),
            frame(4230, &[moved]),
            frame(4231, &[]),
        ]);
        for i in 0..3 {
            timeline.advance(1. / TICKS_PER_SECOND, true);
            assert_eq!(timeline.last_tick, Some(4229 + i as i32));
            assert_eq!(grid.step(&timeline), expected[i]);
            assert_eq!(grid.perf.dirty_slot_mask(), cadence[i]);
            assert!(!grid.gpu.full_redraw);
        }
    }
}

#[test]
fn retirement_cleans_a_slot_first_refreshed_during_flight() {
    let mut grid = Grid::new(TileCadence::Low);
    grid.warm(4);
    assert_eq!(grid.at(4229, &[SHOT]), 0x0f1);
    // Slots 8 and 9 now face the sample, but only 8 has the default layer.
    grid.extract.slots[8] = camera(0.);
    grid.extract.slots[9] = camera(0.);
    grid.extract.slots[9].layers_mask = 2;
    grid.extract.slots[5] = camera(0.); // Visible but not scheduled.
    assert_eq!(grid.at(4230, &[SHOT]), 0xf00);
    grid.extract.slots[8] = camera(800.);
    assert_eq!(grid.at(4231, &[]), 0x10f);
    assert_eq!(grid.at(4232, &[]), 0x0f0);
}

#[test]
fn retirement_cleans_a_slot_seeing_the_held_launch_pose() {
    let mut grid = Grid::new(TileCadence::Low);
    grid.warm(4);
    assert_eq!(grid.at(4229, &[SHOT]), 0x0f1);

    // Low has not simulated again after one tick. At 90 degrees FOV
    // slot 8 sees the held origin, not the current point 0.25 m to its left.
    grid.extract.slots[8] = camera(9.9);
    let moved = Projectile {
        position: [-25., 1000., 0.],
        ..SHOT
    };
    assert_eq!(grid.at(4230, &[moved]), 0xf00);
    assert_eq!(grid.at(4231, &[]), 0x10f);
}

#[test]
fn retirement_cleans_a_slot_seeing_a_later_held_pose() {
    let mut grid = Grid::new(TileCadence::Low);
    grid.warm(4);
    let launched = Projectile {
        position: [-500., 1000., 0.],
        ..SHOT
    };
    assert_eq!(grid.at(4229, &[launched]), 0x0f1);

    // After five ticks Low rebuilds at x=0. Slot 1 only sees that new held
    // position on the following frame, not the launch or current sample.
    assert_eq!(grid.at(4234, &[SHOT]), 0xf00);
    grid.extract.slots[1] = camera(9.9);
    let moved = Projectile {
        position: [-25., 1000., 0.],
        ..SHOT
    };
    assert_eq!(grid.at(4235, &[moved]), 0x00f);
    assert_eq!(grid.at(4236, &[]), 0x0f3);
}

#[test]
fn replacement_and_rewind_retire_old_tiles_and_refresh_only_new_observers() {
    let other = Projectile {
        position: [10_000., 1000., 0.],
        ..SHOT
    };
    let ongoing = Projectile {
        entity_index: 99,
        position: [20_000., 1000., 0.],
        ..SHOT
    };
    for replacement in [
        Projectile {
            entity_index: 20,
            ..other
        },
        Projectile { serial: 6, ..other },
        Projectile {
            visible_since: 4230,
            ..other
        },
        Projectile {
            appearance: ProjectileAppearance {
                model: Some(12),
                particle: crate::match_state::projectiles::ProjectileParticle::None,
            },
            ..other
        },
    ] {
        let mut grid = Grid::new(TileCadence::Low);
        grid.warm(4);
        assert_eq!(grid.at(4229, &[SHOT, ongoing]), 0x0f5);
        assert_eq!(grid.at(4230, &[replacement, ongoing]), 0xf03);
    }
    let mut grid = Grid::new(TileCadence::Low);
    grid.warm(4);
    assert_eq!(grid.at(4234, &[other]), 0x0f2);
    assert_eq!(grid.at(4229, &[SHOT]), 0xf03);
}

#[test]
fn same_clock_source_cut_retires_old_projectile_slots_and_refreshes_new_observers() {
    let relocated = Projectile {
        position: [10_000., 1000., 0.],
        ..SHOT
    };
    let mut grid = Grid::new(TileCadence::Low);
    grid.warm(4);
    assert_eq!(grid.at(4229, &[SHOT]), 0x0f1);

    // Independent replay namespace, the same clock, key and viewport mask.
    let mut next = Timeline::new(vec![frame(4229, &[relocated])]);
    next.advance(0., true);
    assert_eq!(grid.step(&next), 0xf03);
    assert_eq!(grid.perf.dirty_slot_mask(), 0xf00);
    assert!(!grid.gpu.full_redraw);
    assert_eq!(grid.gpu.projectiles.samples[0].eligible, 0x002);

    // Ordinary forward motion keeps cadence and the last simulated origin.
    let mut continuous = Grid::new(TileCadence::Low);
    continuous.warm(4);
    assert_eq!(continuous.at(4229, &[SHOT]), 0x0f1);
    assert_eq!(continuous.at(4230, &[relocated]), 0xf00);
    assert_eq!(continuous.gpu.projectiles.samples[0].eligible, 0x001);
}

#[test]
fn eligibility_respects_active_layers_range_and_source_units() {
    // At 10 m forward and 90 degrees FOV, a point 11 m to the side
    // misses the frustum, but a sphere with 1 m radius intersects it.
    for (position, radius, width, visible) in [
        ([0., 1000., 0.], None, None, true),
        ([0., -1000., 0.], None, None, false),
        ([1100., 1000., 0.], None, None, false),
        ([1100., 1000., 0.], Some(100.), None, true),
        ([1100., 1000., 0.], None, Some(100.), true),
        ([0., 4650., 0.], None, None, true),
        ([0., 4651., 0.], None, None, false),
        ([0., 4751., 0.], Some(100.), None, false),
        ([0., 5000., 0.], Some(500.), None, true),
    ] {
        let mut grid = Grid::new(TileCadence::Low);
        grid.extract.slots[1] = camera(0.);
        grid.extract.slots[1].active = false;
        grid.extract.slots[2] = camera(0.);
        grid.extract.slots[2].layers_mask = 2;
        grid.warm(4);
        let shot = Projectile {
            position,
            radius,
            width,
            ..SHOT
        };
        assert_eq!(grid.at(4229, &[shot]), 0x0f0 | u16::from(visible));
    }
}

#[test]
fn full_bypasses_history_and_balanced_keeps_its_normal_motion_cadence() {
    let mut full = Grid::new(TileCadence::Full);
    full.warm(5);
    assert_eq!(full.at(4229, &[SHOT]), ALL_SLOTS_MASK);
    assert!(full.gpu.projectiles.samples.is_empty());
    assert_eq!(full.at(4230, &[]), ALL_SLOTS_MASK);

    let mut grid = Grid::new(TileCadence::Balanced);
    grid.warm(5);
    assert_eq!(grid.at(4229, &[SHOT]), 0xfc1);
    assert_eq!(grid.at(4230, &[SHOT]), 0x03f);
    assert_eq!(grid.at(4231, &[]), 0xfc1);
    let absent = Projectile {
        appearance: default(),
        ..SHOT
    };
    grid.at(4232, &[]);
    assert_eq!(grid.at(4233, &[absent]), 0xfc0);
}
