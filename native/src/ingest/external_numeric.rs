//! Offline numeric QA only. No transport requests, no game/OBS, no writes to project assets.
use super::*;
#[test]
#[ignore="Read an explicitly supplied ordinary DEM and emit a private QA stream"]
fn external_numeric_stream() -> Result<()> {
    let source=PathBuf::from(std::env::var_os("F_SEALED_DEM").context("F_SEALED_DEM")?);
    let output=PathBuf::from(std::env::var_os("F_SEALED_OUTPUT").context("F_SEALED_OUTPUT")?);
    let cache=PathBuf::from(std::env::var_os("DM_MIX_COLLISION").context("DM_MIX_COLLISION")?);
    let id=source.file_stem().and_then(|s|s.to_str()).context("filename")?
        .strip_suffix(".verified").unwrap_or_else(||source.file_stem().unwrap().to_str().unwrap()).parse::<u64>()?;
    let mut col=BufReader::with_capacity(4*1024*1024,File::open(cache)?);
    let clip=CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut col)?);
    let mut out=BufWriter::new(File::create_new(output)?);
    let (tx,rx)=mpsc::sync_channel(512);
    let worker=std::thread::spawn(move ||->Result<()> {
        let v=RefCell::new(MatchVisitor::new(FrameSink::Channel{tx,stop:Arc::new(AtomicBool::new(false)),tap:Some(Box::new(Tap::new(clip)))}));
        let demo=DemoFile::start_reading(BufReader::new(File::open(source)?))?;
        let mut parser=match_parser(demo,&v)?;
        parser.run_to_end()?;v.borrow_mut().seal_pending(parser.context())?;Ok(())
    });
    let mut first=None; let mut last=None; let mut count=0usize;let mut holes=Vec::new();
    let mut missing=0;let mut invalid=0;let mut grids=0;let mut hits_n=0;let mut kills_n=0;
    let bits=|arr:&[bool;12]| -> u16 { arr.iter().enumerate().fold(0,|mask,(i,&v)|mask|((v as u16)<<i)) };
    while let Ok(message)=rx.recv(){
        let Message::Frame(frame,ob)=message else {continue};
        let t=frame.tick;
        if let Some(p)=last {ensure!(t>p,"nonmonotone {t} after {p}");if t!=p+1{holes.push((p+1,t-1));}}
        first.get_or_insert(t);last=Some(t);count+=1;
        let Some(ob)=ob else {missing+=1;writeln!(out,"{}",serde_json::json!(["absent",t]))?;continue;};
        let (sealed,clock,ok,eligible,lane,grid,hits,kills)=ob.offline_numeric();
        ensure!(sealed==t,"different sealed and frame tick");
        if !ok{invalid+=1;writeln!(out,"{}",serde_json::json!(["invalid",t]))?;}
        if t.rem_euclid(16)==1 {
            let g=grid.as_ref().map(|g|{grids+=1; (bits(&g.active),g.framed.map(|v|bits(&v)),bits(&g.objective))});
            writeln!(out,"{}",serde_json::json!(["g",t,clock,eligible,g]))?;
        }
        if lane>0{writeln!(out,"{}",serde_json::json!(["lane",t,lane]))?;}
        for h in hits{hits_n+=1;writeln!(out,"{}",serde_json::json!(["h",h.tick,h.attacker,h.victim,h.damage,h.max_hp]))?;}
        for k in kills{kills_n+=1;writeln!(out,"{}",serde_json::json!(["k",k.tick,k.killer,k.victim]))?;}
    }
    worker.join().map_err(|_|anyhow::anyhow!("decode worker"))??;
    ensure!(count>0 && grids>0,"empty fixture");
    let end=serde_json::json!({"match_filename_id":id,"first":first,"last":last,"count":count,"holes":holes,"no_observation":missing,
      "invalid_observation":invalid,"grid_rows":grids,"hits":hits_n,"kills":kills_n,"clock":"real sealed, no observer HUD"});
    writeln!(out,"{}",serde_json::json!(["end",end]))?;out.flush()?;println!("{end}");Ok(())
}
