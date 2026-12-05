use bevy::{
    camera::visibility::{VisibilitySystems, VisibleEntities},
    prelude::*,
};
use std::{any::TypeId, collections::BTreeMap, fs::File, io::Write};

use crate::{cameras::Preview, director::Director, scene::particles::ImportedParticle};

#[derive(Resource)]
struct Audit {
    out: File,
    last_tick: Option<i32>,
}

pub(super) fn register(app: &mut App) {
    let Some(path) = std::env::var_os("DEADLOCK_PARTICLE_AUDIT") else {
        return;
    };
    match File::create_new(path) {
        Ok(out) => {
            app.insert_resource(Audit {
                out,
                last_tick: None,
            })
            .add_systems(PostUpdate, sample.after(VisibilitySystems::CheckVisibility));
        }
        Err(error) => warn!("Cannot create particle audit: {error}"),
    }
}

fn sample(
    mut commands: Commands,
    mut audit: ResMut<Audit>,
    director: Res<Director>,
    cameras: Query<(&Preview, &Camera, &VisibleEntities)>,
    particles: Query<&ImportedParticle>,
) {
    let Some(tick) = director.timeline.last_tick else {
        return;
    };
    if Some(tick) == audit.last_tick {
        return;
    }
    audit.last_tick = Some(tick);
    for (view, camera, visible) in &cameras {
        if !camera.is_active {
            continue;
        }
        let mut counts = BTreeMap::<u64, usize>::new();
        for &entity in visible.get(TypeId::of::<Mesh3d>()) {
            if let Ok(particle) = particles.get(entity) {
                *counts.entry(particle.0).or_default() += 1;
            }
        }
        let slot = view.slot.unwrap_or(director.selected) + 1;
        for (resource, meshes) in counts {
            if let Err(error) = writeln!(audit.out, "{tick} {slot} {resource:016x} {meshes}") {
                warn!("Cannot write particle audit: {error}");
                commands.remove_resource::<Audit>();
                return;
            }
        }
    }
}
