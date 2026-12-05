use crate::{animation::Motion, cameras::Preview, director::Director, scene::actors::Actor};
use bevy::{
    camera::visibility::{InheritedVisibility, VisibilitySystems, VisibleEntities},
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
};
use std::{any::TypeId, io::Write, path::PathBuf};

#[derive(Resource)]
struct DashAudit {
    dir: PathBuf,
    log: std::fs::File,
    slot: usize,
    last_tick: Option<i32>,
    last_dash: Option<i32>,
}

pub(super) fn register(app: &mut App) {
    let Some(dir) = std::env::var_os("DEADLOCK_DASH_TRACE").map(PathBuf::from) else {
        return;
    };
    let Some(slot) = std::env::var("DEADLOCK_DASH_SLOT")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| (1..=crate::SLOT_COUNT).contains(value))
        .map(|value| value - 1)
    else {
        warn!("Set DEADLOCK_DASH_SLOT to a camera slot from 1 to 12");
        return;
    };
    let output = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::File::create(dir.join("trace.txt")))
        .and_then(|mut log| {
            writeln!(
                log,
                "tick dash active whole skinned shown inherited pelvis_ndc head_ndc root_offset"
            )?;
            Ok(log)
        });
    let log = match output {
        Ok(log) => log,
        Err(error) => {
            warn!("Cannot open dash audit output: {error}");
            return;
        }
    };
    app.insert_resource(DashAudit {
        dir,
        log,
        slot,
        last_tick: None,
        last_dash: None,
    })
    .add_systems(PostUpdate, sample.after(VisibilitySystems::CheckVisibility));
}

fn sample(
    mut commands: Commands,
    director: Res<Director>,
    audit: Option<ResMut<DashAudit>>,
    rigs: Query<(Entity, &ChildOf), With<Motion>>,
    actors: Query<&Actor>,
    cameras: Query<(&Preview, &Camera, &GlobalTransform, &VisibleEntities)>,
    children: Query<&Children>,
    nodes: Query<(&Name, &Transform, &GlobalTransform)>,
    mesh: Query<(&InheritedVisibility, Has<bevy::mesh::skinning::SkinnedMesh>), With<Mesh3d>>,
) {
    let Some(mut audit) = audit else { return };
    let Some(tick) = director.timeline.last_tick else {
        return;
    };
    if Some(tick) == audit.last_tick {
        return;
    }
    if audit.last_tick.is_some_and(|last| tick < last) {
        audit.last_dash = None;
    }
    let Some(player) = &director.timeline.shown[audit.slot] else {
        return;
    };
    if !player.alive() {
        return;
    }
    let dash = player.flags.ground_dashing || player.flags.air_dashing;
    if dash {
        audit.last_dash = Some(tick);
    } else if audit.last_dash.is_none_or(|last| tick - last > 8) {
        return;
    }
    let Some((entity, _)) = rigs.iter().find(|(_, parent)| {
        actors
            .get(parent.parent())
            .is_ok_and(|actor| actor.slot == audit.slot)
    }) else {
        return;
    };
    let Some((_, camera, transform, visible)) = cameras.iter().find(|(view, _, _, _)| {
        if director.focus {
            director.selected == audit.slot && view.slot.is_none()
        } else {
            view.slot == Some(audit.slot)
        }
    }) else {
        return;
    };
    let mut total = 0;
    let mut skinned = 0;
    let mut shown = 0;
    let mut inherited = 0;
    let mut pelvis = None;
    let mut head = None;
    let mut root = None;
    for child in children.iter_descendants(entity) {
        if let Ok((vis, skin)) = mesh.get(child) {
            total += 1;
            skinned += usize::from(skin);
            inherited += usize::from(vis.get());
            shown += usize::from(visible.get(TypeId::of::<Mesh3d>()).contains(&child));
        }
        if let Ok((name, local, joint)) = nodes.get(child) {
            match name.as_str() {
                "pelvis" if pelvis.is_none() => {
                    pelvis = camera.world_to_ndc(transform, joint.translation())
                }
                "head" if head.is_none() => {
                    head = camera.world_to_ndc(transform, joint.translation())
                }
                "DirectorPoseRoot" => root = Some(local.translation),
                _ => {}
            }
        }
    }
    audit.last_tick = Some(tick);
    if let Err(error) = writeln!(
        audit.log,
        "{tick} {dash} {} {total} {skinned} {shown} {inherited} {pelvis:?} {head:?} {root:?}",
        camera.is_active
    ) {
        warn!("Cannot write dash audit output: {error}");
        commands.remove_resource::<DashAudit>();
        return;
    }
    if total > 0 && camera.is_active && (tick % 4 == 0 || shown == 0) {
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(audit.dir.join(format!("{tick}.png"))));
    }
}
