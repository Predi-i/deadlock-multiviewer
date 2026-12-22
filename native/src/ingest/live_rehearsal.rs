//! Offline dress rehearsal. A whole ordinary .dem supplies event/pose truth; only
//! the transport arrival times, spectator telemetry and human gestures are simulated.
//! Nothing uses announcements, kills or future decisions to select the initial POV.
use super::*;
use crate::{
    alerts::AlertDirector, bridge::{RecordedBridge, SimTime, poll_bridge},
    camera_clip::CameraClip, director::{Director, read_feed},
    dlns::{Notice, live::Tap}, operator::Trial, scene::map::MidtownReady,
};
use bevy::prelude::{App, Interaction, IntoScheduleConfigs, Time, Update};
use haste::demofile::DemoFile;
use std::{
    collections::VecDeque, fs::File, io::{BufReader, BufWriter, Write},
    path::PathBuf, sync::mpsc, time::Instant,
};

#[test]
#[ignore = "CPU offline: entire DM_LIVE_REHEARSAL_DEM, collision and two fresh private output files"]
fn ordinary_dem_full_live_rehearsal() -> Result<()> {
    full_live_rehearsal(true)
}

#[test]
#[ignore = "CPU offline: one entire ordinary match in a predeclared multi-match cohort"]
fn cohort_dem_full_live_rehearsal() -> Result<()> {
    // All safety, teardown, accounting and recovery assertions below remain mandatory.
    // Whether a particular match has enough suitable cuts to exercise expiry is DATA, not a bug.
    // Report this separately and require actual exercised cases at corpus/strict-fixture level.
    full_live_rehearsal(false)
}

fn full_live_rehearsal(require_active_expiry: bool) -> Result<()> {
    fn path(name: &str) -> Result<PathBuf> {
        std::env::var_os(name).map(PathBuf::from).with_context(|| name.to_owned())
    }
    // Distinct off-air delivery scenario, never an attempt to alter an upstream spectator delay.
    // The operator telemetry is still sampled from recorded PAST frames and all runtime proof requirements stay on.
    let lead_profile = std::env::var("DM_LIVE_REHEARSAL_LEAD").unwrap_or_else(|_| "standard".into());
    ensure!(matches!(lead_profile.as_str(), "standard" | "limited-variable"), "unknown synthetic lead profile");
    let input = path("DM_LIVE_REHEARSAL_DEM")?;
    let stem = input.file_stem().and_then(|s| s.to_str()).context("numeric match filename")?;
    let id: u64 = stem.strip_suffix(".verified").unwrap_or(stem).parse()?;
    let collision = path("DM_MIX_COLLISION")?;
    let output = path("DM_LIVE_REHEARSAL_LOG")?;
    let truth_path = path("DM_LIVE_REHEARSAL_INPUTS")?;
    let mut collision = BufReader::with_capacity(4 * 1024 * 1024, File::open(collision)?);
    let clip = CameraClip::from_triangles(crate::map_vpk::physics::read_collision_cache(&mut collision)?);
    let capture = File::create_new(output)?;
    let mut truth = BufWriter::new(File::create_new(truth_path)?);
    let start = Instant::now();
    // Decode once, streaming, with the same visitor, tap, bounded TX and same-tick
    // sealing as Live. The transport below sees only the next published messages.
    let (tx, raw) = mpsc::sync_channel(512);
    let decode = std::thread::spawn(move || -> Result<()> {
        let visitor = RefCell::new(MatchVisitor::new(FrameSink::Channel {
            tx, stop: Arc::new(AtomicBool::new(false)), tap: Some(Box::new(Tap::new(clip))),
        }));
        let stream = DemoFile::start_reading(BufReader::new(File::open(input)?))?;
        let mut parser = match_parser(stream, &visitor)?;
        parser.run_to_end()?;
        visitor.borrow_mut().seal_pending(parser.context())?;
        Ok(())
    });
    let mut app = App::new();
    let (mut feed_tx, feed_rx) = mpsc::sync_channel(512);
    Director::attach_recorded_channel(&mut app, feed_rx);
    {
        let mut d = app.world_mut().resource_mut::<Director>();
        d.active_match = Some(id);
        d.opened_at = Some(start);
    }
    let mut transport = RecordedBridge::attach(&mut app);
    app.insert_resource(SimTime(start)).init_resource::<Time>()
        .insert_resource(MidtownReady::ready_for_camera_test())
        .init_resource::<AlertDirector>()
        .add_systems(Update, (poll_bridge, read_feed).chain());
    let button = Trial::attach_recorded(&mut app, capture);
    transport.clients(1);
    let mut queued = VecDeque::new();
    let mut clocks: VecDeque<(i32, f64, [u32;12])> = VecDeque::new();
    let mut first: Option<i32> = None;
    let mut last = None;
    let mut count = 0usize;
    let mut step = 0u64;
    let mut feed_count = 0usize;
    let mut eligible = 0usize;
    let mut asked = 0usize;
    let mut accepted = 0usize;
    let mut switched = 0usize;
    let mut interrupted_offer = false;
    let mut withheld = 0usize;
    let mut suppressed = 0usize;
    let mut faults = [0usize; 7];
    let mut seen_clock = None;
    let mut requested_slot = 3usize;
    let mut previous_offer = None;
    let mut ignored_open: Option<(usize,u64)> = None;
    let mut ignored_durations = Vec::new();
    let mut previous_hero = None;
    let mut freeze = None;
    let mut last_phase = "";
    let mut source_epoch = 0u8;
    let mut old_channel_rejected = 0;
    let mut last_payload = String::new();
    let mut last_report_ms = 0u64;
    let clock_text = |seconds: f64| {
        let n = seconds.floor() as i64;
        let v = n.unsigned_abs();
        format!("{}{}:{:02}", if n < 0 { "-" } else { "" }, v/60, v%60)
    };
    // The operator stays on #4 initially, accepts alternate new offers only after
    // a sample, and otherwise holds. No magical access to the planner's inputs.
    while let Ok(msg) = raw.recv() {
        let Message::Frame(frame, observation) = msg else { continue };
        let tick = frame.tick;
        ensure!(last.is_none_or(|t| t < tick), "non-monotone decoded stream at {tick}");
        last = Some(tick);
        count += 1;
        let begin = *first.get_or_insert(tick);
        let mut ids = [0u32; 12];
        for p in &frame.players {
            if let Some(slot) = usize::from(p.slot).checked_sub(1).and_then(|q| ids.get_mut(q)) { *slot = p.hero; }
        }
        if let Some(seconds) = frame.match_time_secs.filter(|s| s.is_finite()) {
            clocks.push_back((tick, seconds, ids));
        }
        while clocks.front().is_some_and(|(t, ..)| tick - *t > 64*32) { clocks.pop_front(); }
        let offset = tick - begin;
        // A short outage is truly discarded, not delivered later as a false burst.
        let at_seconds = offset / 64;
        let route = match at_seconds { 630..=644 => 1, 645..=647 => 2, 648.. => 3, _ => 0 };
        if route != source_epoch {
            // Same code that connects a real SourceTV relay. Do not copy the
            // old roster, buffered observations, or unread old packets.
            let (new_tx, new_rx) = mpsc::sync_channel(512);
            let opened = start + Duration::from_secs_f64(f64::from(offset)/64.);
            let mut d = app.world_mut().resource_mut::<Director>();
            d.use_live_receiver(if route==2 {id+1} else {id}, None, opened, new_rx);
            ensure!(d.timeline.live_head_tick().is_none() && d.source_age_at(opened).is_none());
            ensure!(matches!(feed_tx.try_send(Message::Status("late retired producer".into())),
                Err(mpsc::TrySendError::Disconnected(_))), "old source still has a receiver");
            old_channel_rejected += 1;
            feed_tx = new_tx;
            withheld += queued.len();
            queued.clear();
            source_epoch = route;
        }
        // The source selected during the wrong-match interval has no playable
        // local recording. Never hand it frames belonging to the original ID.
        if route != 2 && !(550..559).contains(&at_seconds) && !(610..611).contains(&at_seconds) {
            queued.push_back(Message::Frame(frame, observation));
        } else {
            withheld += 1;
        }
        // Render at 8 Hz, distinct from the installed Panorama bridge's 4 Hz poll.
        // A 4 Hz render locked to a single late frame phase can hide all 8-tick
        // opportunities even though a normally running viewer would see them.
        if offset.rem_euclid(8) != 0 { continue; }
        step += 1;
        let ms = (offset as u64)*1000/64;
        let now = start + Duration::from_millis(ms);
        app.world_mut().resource_mut::<SimTime>().0 = now;
        app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(125));
        // network: alternates 1- and 3-second packet batches; keep ECS channel bounded.
        let burst = if (at_seconds / 47) % 2 == 0 { 8 } else { 24 };
        let mut delivered = 0usize;
        if step % burst == 0 {
            while let Some(mut item) = queued.pop_front() {
                if let Message::Frame(_, Some(ref mut ob)) = item { ob.arrived = Some(now); }
                feed_tx.try_send(item).map_err(|e| anyhow::anyhow!("sizing/schedule bug: {e}"))?;
                delivered += 1;
            }
        }
        feed_count += delivered;
        let lead_ticks = if (680..702).contains(&at_seconds) { 5*64 }
            else if lead_profile=="limited-variable" {
                // In a 6-minute cycle, hold 12s, drift to 17s over a minute, hold, drift back.
                // Progress stays monotone away from the deliberately forced short-lead fault.
                let cycle=offset.rem_euclid(360*64);
                let delta=(cycle-60*64).clamp(0,60*64).min((300*64-cycle).clamp(0,60*64));
                12*64 + delta/12
            } else { 20*64 };
        let playhead = tick - lead_ticks;
        let sensor = clocks.iter().rev().find(|(t,..)| *t <= playhead).copied();
        let phase = match at_seconds {
            450..=454 => "freecam", 470..=475 => "two spectators",
            500..=505 => "clock frozen", 525..=531 => "no heartbeat",
            550..=558 => "relay outage", 610 => "missing ticks",
            630..=631 => "reopened source", 645..=647 => "different source",
            680..=701 => "short lead", 720..=723 => "manual camera",
            _ => "steady",
        };
        if phase != last_phase {
            if phase == "two spectators" { transport.clients(2); }
            if last_phase == "two spectators" { transport.clients(1); }
            if phase == "manual camera" { requested_slot = (requested_slot+1)%12; }
            if phase == "clock frozen" { freeze = seen_clock; }
            if last_phase == "clock frozen" { freeze = None; }
            last_phase = phase;
        }
        let mut sent_clock = None;
        let mut hero = None;
        if let Some((_, seconds, roster)) = sensor {
            let hud = freeze.unwrap_or(seconds).floor();
            hero = (phase != "freecam").then_some(roster[requested_slot]).filter(|&v| v>0);
            // The installed bridge sends whole-second clock_text, not floating
            // game_time. Changed state is forwarded on the next 250 ms poll;
            // otherwise the current script renews the heartbeat every 2 seconds.
            let payload = serde_json::json!({"type":"sync","clock_text":clock_text(hud),
                "is_spectator":true,"spectating_hero_id":hero}).to_string();
            if phase != "no heartbeat" && step%2==1 &&
                (last_payload != payload || ms.saturating_sub(last_report_ms) >= 2000) {
                transport.packet(&payload, now);
                if step % 71 == 0 { transport.packet(&payload, now); } // repeated network input
                sent_clock = Some(hud);
                seen_clock = Some(hud);
                last_payload = payload;
                last_report_ms = ms;
            }
        }
        let button_can_confirm = app.world().resource::<Trial>().awaiting_check();
        // Confirm only a preceding, actually displayed request; never on the false source.
        let confirm = button_can_confirm && phase != "different source" && phase != "reopened source" && hero.is_some() && hero == previous_hero;
        *app.world_mut().get_mut::<Interaction>(button).unwrap() =
            if confirm { Interaction::Pressed } else { Interaction::None };
        previous_hero = hero;
        app.update();
        app.world_mut().resource_mut::<Director>().timeline.drain_effects().for_each(drop);
        Director::take_recorded_receipts(&mut app);
        transport.assert_no_commands();
        let trial = app.world().resource::<Trial>();
        if trial.is_armed() { eligible += 1; }
        let offered = match trial.test_notice() { Notice::Switch(q,_) => Some(q), _ => None };
        if offered.is_some() { switched += 1; }
        let expect_clear = match phase {
            "freecam" if at_seconds >= 451 => Some(0), "two spectators" => Some(1),
            "clock frozen" if at_seconds >= 502 => Some(2),
            "no heartbeat" if at_seconds >= 527 => Some(3),
            "relay outage" if at_seconds >= 558 => Some(4),
            "different source" | "reopened source" => Some(5),
            "short lead" if (684..700).contains(&at_seconds) => Some(6),
            _ => None,
        };
        if let Some(idx) = expect_clear {
            faults[idx] += 1; suppressed += 1;
            ensure!(trial.test_notice() == Notice::Hold, "stale output during {phase} at {tick}: {:?}",trial.test_notice());
        }
        if let Some((q,since)) = ignored_open && offered!=Some(q) {
            ignored_durations.push(ms-since);
            ignored_open=None;
        }
        let mut action = "hold";
        if offered.is_some() && offered != previous_offer {
            asked += 1;
            if asked%2 == 1 { requested_slot = offered.unwrap(); accepted += 1; action = "accept next sample"; }
            else { action = "ignore"; ignored_open=offered.map(|q|(q,ms)); }
        }
        previous_offer = offered;
        let input = serde_json::json!({"step":step,"elapsedMs":ms,"inputTick":tick,"sentFrames":delivered,
            "phase":phase,"sourceEpoch":source_epoch,"oldChannelRejects":old_channel_rejected,"observerInputTick":sensor.map(|s| s.0),"sentHudSec":if phase=="no heartbeat"{None}else{sent_clock},
            "sentHero":sent_clock.and(hero),"confirm":confirm,"expectClear":expect_clear.is_some(),
            "action":action,"clientCount":if phase=="two spectators"{2}else{1}});
        writeln!(truth,"{input}")?;
        // A scheduled outage often lands while the adviser is already quiet.
        // Also challenge a visible recommendation directly, without resampling
        // or choosing a successful take in advance.
        if offered.is_some() && !interrupted_offer {
            let at = now + Duration::from_millis(1);
            let payload = serde_json::json!({"type":"sync","clock_text":seen_clock.map(&clock_text),"is_spectator":true}).to_string();
            transport.packet(&payload, at);
            last_payload = payload;
            last_report_ms = ms+1;
            app.world_mut().resource_mut::<SimTime>().0 = at;
            app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(1));
            *app.world_mut().get_mut::<Interaction>(button).unwrap() = Interaction::None;
            app.update();
            let after = app.world().resource::<Trial>();
            ensure!(after.test_notice() == Notice::Hold, "changing to freecam retained an actual switch");
            transport.assert_no_commands();
            writeln!(truth,"{}",serde_json::json!({"step":step,"elapsedMs":ms+1,"inputTick":tick,
                "phase":"freecam during active switch","sourceEpoch":source_epoch,"expectClear":true,"sentFrames":0,
                "sentHudSec":seen_clock,"sentHero":null,"clientCount":1,"confirm":false,"action":"interrupt active switch"}))?;
            interrupted_offer = true;
        }
    }
    // Release every final decoded frame remaining in the simulated packet batch
    // before notifying the application of EOF. Only declared faults may drop data.
    let mut tail = 0;
    let at = app.world().resource::<SimTime>().0 + Duration::from_millis(250);
    while let Some(mut item) = queued.pop_front() {
        if let Message::Frame(_, Some(ref mut ob)) = item { ob.arrived = Some(at); }
        feed_tx.try_send(item).map_err(|e| anyhow::anyhow!("tail queue: {e}"))?;
        tail += 1;
    }
    app.world_mut().resource_mut::<SimTime>().0 = at;
    app.update();
    feed_count += tail;
    ensure!(feed_count + withheld == count, "transport silently lost frames");
    ensure!(old_channel_rejected == 3, "missing same-ID reopen / different-match receiver replacement");
    ensure!(app.world().resource::<Director>().timeline.live_head_tick() == last.map(f64::from), "EOF tail not consumed");
    // EOF/dropped relay: the same runtime must immediately revoke every notice.
    drop(feed_tx);
    decode.join().map_err(|_| anyhow::anyhow!("demo decoder panicked"))??;
    app.world_mut().resource_mut::<SimTime>().0 += Duration::from_millis(250);
    app.update();
    let trial = app.world().resource::<Trial>();
    ensure!(trial.test_notice() == Notice::Hold && !trial.is_armed(),"EOF left a cue active");
    transport.assert_no_commands();
    truth.flush()?;
    let observed_ignored_expiry = ignored_durations.iter().any(|&ms| ms>=1000);
    println!("ignored_switch_visible_ms={ignored_durations:?}");
    println!("full recorded DEM {id}, offline observer and transport: frames_decoded={count} frames_delivered={feed_count} intentionally_withheld={withheld} active_offer_cleared={interrupted_offer} ticks={first:?}..{last:?} steps={step} armed={eligible} switch_samples={switched} offers={asked} accepted={accepted} suppressed={suppressed} fault_counts={faults:?} commands=0; no game, OBS or real live session.");
    println!("QA-RECEIPT:{}", serde_json::json!({"id":id,"syntheticLeadProfile":lead_profile,"decoded":count,"delivered":feed_count,"withheld":withheld,"first":first,"last":last,"samples":step,"armedSamples":eligible,"offered":asked,"acceptedScripted":accepted,"faultSamples":faults,"suppressedSamples":suppressed,"activeOfferInterrupted":interrupted_offer,"ignoredStableOneSecond":observed_ignored_expiry,"oldReceiversRevoked":old_channel_rejected,"eofSuppressed":true,"gameCommands":0}));
    ensure!(eligible > 50 && suppressed > 0 && faults.iter().all(|n| *n>0),
        "insufficient fixture coverage; samples armed={eligible}, faults={faults:?}");
    if require_active_expiry {
        ensure!(observed_ignored_expiry, "no stable ignored recommendation survived one second: {ignored_durations:?}");
        ensure!(interrupted_offer, "no actual shown offer was forced through camera loss");
    }
    Ok(())
}

#[cfg(test)]
#[path="external_numeric.rs"]
mod external_numeric;
