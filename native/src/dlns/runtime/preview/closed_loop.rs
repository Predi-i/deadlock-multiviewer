//! Opt-in offline test: drive the real decision desk from the selected path, not historical overrides.
//! App/test registration is cfg(test); private fixtures and traces stay outside the package.
use super::*;

#[test]
#[ignore = "F_CLOSED_INPUT/OUTPUT: private archived replay, explicit offline scenario"]
fn sequential_archive() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("F_CLOSED_INPUT")?);
    let out = PathBuf::from(std::env::var("F_CLOSED_OUTPUT")?);
    let style = std::env::var("F_CLOSED_MANUAL").unwrap_or_else(|_| "all".into());
    let react: u32 = std::env::var("F_CLOSED_REACTION_BINS").unwrap_or_else(|_| "4".into()).parse()?;
    let early = std::env::var("F_CLOSED_EARLY").as_deref()==Ok("1");
    let accept = std::env::var("F_CLOSED_ACCEPT").unwrap_or_else(|_| "all".into());
    anyhow::ensure!(["all","half","hold4"].contains(&style.as_str()) && ["all","half","none"].contains(&accept.as_str()) && [4,6,8,10,12].contains(&react));
    let case: Case=serde_json::from_slice(&std::fs::read(&dir)?)?;
    let n=case.frames.len(); anyhow::ensure!(n>80);
    let mut desk=Desk::for_test(Mode::Scenes,None,None);
    let ids = std::array::from_fn(|i| (1+i as i32,1+i as u32,if i<6 {2} else {3}));
    for (i,&(active,views,obj,paused,_)) in case.frames.iter().enumerate(){
        desk.recording.samples.push(Some(Sample{tick:1+16*i as i32,active:flags(active),framed:views.map(flags),objective:flags(obj)}));
        desk.recording.lineups.push((!paused).then_some(ids));
    }
    desk.recording.events.hits=case.hits; desk.recording.events.kills=case.kills;desk.recording.events.lane_hits=case.lane_hits;
    let frames:Vec<_>=(1..=1+(n-1)*16).map(|t|{let mut f=sparse_demo_frame(t as i32);f.players=Vec::new();f.match_time_secs=Some(t as f64/64.);f}).collect();
    let mut log=std::io::BufWriter::new(std::fs::File::create_new(out)?);
    writeln!(log,"tick,historic,start_pov,prepare,gold,preview,end_pov,manual,take")?;
    let mut prev_h=0;
    let mut last_cut:i32=-100;
    let mut manual_n=0;
    let mut last_target=0;
    let mut target_start=0u32;
    let mut last_gold=0;
    let mut num_offers=0;
    // The historical-control mode exactly mirrors archived.rs even in ungradable intervals.
    // Other paths reset on unknown and pause boundaries and never claim a fictional air shot during them.
    let exact_hist=style=="all" && accept=="none";
    for (i,&(active,_,_,paused,h0)) in case.frames.iter().enumerate(){
        let h=if !exact_hist && (paused || h0>0 && active&(1<<(h0-1))==0){0}else{h0};
        let j=i as i32;
        let mut manual=0;
        if h!=prev_h {
            manual_n+=usize::from(h>0 && prev_h>0);
            let take=h==0 || prev_h==0 || match style.as_str() {"hold4"=>j-last_cut>=16,"half"=>manual_n%2==1,_=>true};
            if take && desk.program!=h.checked_sub(1){
                if h==0 {desk.end_offer("unknown");desk.clear_context();desk.program=None;}else{desk.take(h-1);}
                manual=if h==0||prev_h==0{2}else{1};last_cut=j; last_target=0;last_gold=0;
            }
        }
        prev_h=h;
        let p=desk.program.map_or(0,|x|x+1);
        desk.legacy.next=(16*i+desk.lead as usize).min(frames.len()-1)+1;
        desk.step(&frames,1+16*j,flags(active));
        let prep=desk.preparation().map_or(0,|p|p.0+1);let gold=desk.cue().map_or(0,|p|p.0+1);let pre=desk.preview().map_or(0,|p|p.0+1);
        let target=if gold>0{gold}else if early{prep.max(pre)}else{0};
        if target!=last_target{target_start=i as u32;} last_target=target;
        if gold!=last_gold && gold!=0 {num_offers+=1;}last_gold=gold;
        let respond=match accept.as_str(){"all"=>true,"half"=>num_offers%2==1,_=>false};
        let take=usize::from(respond && manual==0 && gold>0 && p>0 && p!=gold &&
            i as u32-target_start>=react && active&(1<<(gold-1))!=0);
        if take==1{desk.take(gold-1);last_target=0;last_gold=0;last_cut=j;}
        let end=desk.program.map_or(0,|x|x+1);
        writeln!(log,"{},{h0},{p},{prep},{gold},{pre},{end},{manual},{take}",1+16*j)?;
    }
    log.flush()?;println!("Exact closed-loop desk: {} / {} samples",case.mid,n);
    Ok(())
}
