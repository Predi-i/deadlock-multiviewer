"""Prepare an isolated native trace binary from the local checkout."""

import shutil
import sys
from pathlib import Path

DRIVER = r"""fn main() -> anyhow::Result<()> {
    use match_state::{ObjectiveKind, pickups::UrnPhase, EffectKind};
    use std::{io::Write, path::PathBuf, collections::VecDeque};
    use serde_json::json;
    let mut args=std::env::args().skip(1);
    let mid:u64=args.next().unwrap().parse()?;
    let root=PathBuf::from(args.next().unwrap());
    let out=PathBuf::from(args.next().unwrap());
    let path=root.join(format!("{mid}.dem"));
    let mut writer=std::io::BufWriter::new(std::fs::File::create(out.join(format!("{mid}.ndjson")))?);
    let mut data=std::io::BufReader::new(std::fs::File::open(args.next().unwrap())?);
    let clip=camera_clip::CameraClip::from_triangles(map_vpk::physics::read_collision_cache(&mut data)?);
    let onair:Vec<u8>=std::fs::read(root.join("rerun/samples.csv")).map(|bytes|String::from_utf8(bytes).unwrap())?.lines().filter_map(|line|{
        let mut f=line.split(',');
        if f.next()?.parse::<u64>().ok()?!=mid {return None}
        f.nth(1)?.parse().ok()
    }).collect();
    let mut queue=VecDeque::new();
    let mut director=alerts::AlertDirector::default();
    let mut cue=alerts::TakeCueState::default();
    let mut count=0;
    ingest::source2::demo_window::scan_demo(&path,i32::MAX,move |f| {
        director.ingest_live_frame(f,Some(mid));
        director.update_lead_from_client(20.0,0.0);
        let mut live=[false;12];
        for p in &f.players { live[p.slot as usize-1]=p.alive(); }
        queue.push_back((f.tick,live));
        while queue.front().is_some_and(|(tick,_)| *tick<=f.tick-1280) {
            let (tick,alive)=queue.pop_front().unwrap();
            let current=onair.get((tick/16) as usize).and_then(|v|v.checked_sub(1)).map(usize::from);
            let cues=cue.update_for_display(&director,Some(mid),(Some(tick as f64),tick as f64),current,&alive,tick as f64/64.);
            if tick%16==1 || cues.iter().any(|c|matches!(c,Some(alerts::TakePhase::Now{..}))){
                let reds:Vec<_>=cues.iter().enumerate().filter_map(|(i,c)|matches!(c,Some(alerts::TakePhase::Now{..})).then_some(i+1)).collect();
                if !reds.is_empty(){writeln!(writer,"{}",json!(["cue",tick,reds])).unwrap();}
            }
        }
        let impacts:Vec<_>=f.effects.iter().filter(|e|e.kind==EffectKind::Hit&&e.slot.is_some()&&e.target_slot.is_some()).map(|e|json!([e.tick,e.slot,e.target_slot,e.amount])).collect();
        if !impacts.is_empty(){writeln!(writer,"{}",json!(["damage",f.tick,impacts])).unwrap();}
        if f.tick%16==1{
            let players:Vec<_>=f.players.iter().map(|p|{
                let pose=cameras::offline_camera(p,&clip);
                json!([p.slot,p.pawn_index,p.hero,p.position,p.pitch,p.yaw,p.alive(),p.flags.ducked,p.animation.zoomed,p.flags.ziplining,pose,p.hidden])
            }).collect();
            let obj:Vec<_>=f.objectives.iter().filter(|o|matches!(o.kind,ObjectiveKind::MidBoss|ObjectiveKind::Walker|ObjectiveKind::Patron|ObjectiveKind::Guardian)).map(|o|json!([format!("{:?}",o.kind),o.entity_index,o.position,o.hp,o.team])).collect();
            let urn:Vec<_>=f.urns.iter().map(|u|{
                let handle=match u.phase {UrnPhase::Carried{carrier_handle}=>Some(carrier_handle),UrnPhase::PickingUp{picker_handle,..}=>Some(picker_handle),_=>None};
                let slot=handle.and_then(|h|f.players.iter().find(|p|p.pawn_handle==Some(h)).map(|p|p.slot));
                json!([slot,u.position])
            }).collect();
            writeln!(writer,"{}",json!(["frame",f.tick,players,obj,urn])).unwrap();
        }
        count+=1;
        if count%20000==0{eprintln!("{} {}",mid,f.tick);}
        true
    })?;
    Ok(())
}
"""
CAMERA = r"""pub(crate) fn offline_camera(p:&crate::match_state::Player,clip:&crate::camera_clip::CameraClip) -> Option<([f32;3],[f32;3],[f32;3])> {
    let v=profiles::for_hero(p.hero)?.offsets(p.flags.ducked,p.animation.zoomed,p.flags.ziplining);
    let forward=aim(p.pitch,p.yaw);
    let right=forward.cross(Vec3::Y).normalize_or_zero();
    let base=world(p.position);
    let eye=base+Vec3::Y*v.height;
    let target=eye-forward*v.back+right*v.right;
    let chest=base+Vec3::Y*0.52;
    let pose=shoulder::follow(clip,None,eye,target,chest,0.25).frame(forward,chest);
    Some((pose.translation.to_array(),pose.forward().to_array(),[v.height,v.back,v.right]))
}
"""

if __name__ == "__main__":
    src = Path("native").resolve()
    work = Path(sys.argv[1]).resolve() / "probe"
    work.mkdir(parents=True, exist_ok=False)
    (work / "driver.txt").write_text(DRIVER + "\n")
    (work / "camera.txt").write_text(CAMERA)
    dst = work / "native"
    for folder in ("src",):
        shutil.copytree(src / folder, dst / folder, dirs_exist_ok=True)
    shutil.copytree(src.parent / "shared", work / "shared", dirs_exist_ok=True)
    (work / "tools").mkdir(exist_ok=True)
    for nm in ["world-clip-roles.json", "world-models.json"]:
        shutil.copy2(src.parent / "tools" / nm, work / "tools" / nm)
    cargo = (
        (src / "Cargo.toml")
        .read_text()
        .replace('name = "deadlock-multiviewer"', 'name = "dlns-probe"')
        .replace('path = "../../', 'path = "' + src.parent.parent.as_posix() + "/")
    )
    (dst / "Cargo.toml").write_text(cargo)
    shutil.copy2(src / "Cargo.lock", dst / "Cargo.lock")

    def patch(file, a, b):
        path = dst / "src" / file
        s = path.read_text(encoding="utf8")
        if a not in s:
            raise ValueError(f"Native probe needs updating for {file}")
        path.write_text(s.replace(a, b, 1), encoding="utf8")

    patch("ingest/mod.rs", "mod source2;", "pub(crate) mod source2;")
    patch(
        "ingest/source2/mod.rs",
        "pub(super) mod demo_window;",
        "pub(crate) mod demo_window;",
    )
    patch(
        "ingest/source2/demo_window.rs",
        "pub(super) fn scan_demo(",
        "pub(crate) fn scan_demo(",
    )
    p = dst / "src/main.rs"
    p.write_text(
        "#![allow(warnings)]\n"
        + p.read_text()
        .split("mod alerts;")[1]
        .split("fn main(")[0]
        .join(["mod alerts;", (work / "driver.txt").read_text()])
    )
    with (dst / "src/cameras.rs").open("a") as f:
        f.write("\n" + (work / "camera.txt").read_text())
