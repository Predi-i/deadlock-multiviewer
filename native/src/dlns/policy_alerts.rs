//! Ignored, offline-only, streaming reference control. No HUD or recorded
//! observer is used. Retain the full detector and recompute its suppression
//! against *each* sequential POV. Unlike old dlns_probe this probe samples
//! on a 4 Hz display grid, so no red onset can consume a mid-bin future tick.
use crate::{
    SLOT_COUNT,
    alerts::{AlertDirector, TakeCueState, TakePhase},
    ingest::scan_demo_through,
    match_state::Frame,
};
use std::{
    collections::VecDeque,
    env,
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
    time::Instant,
};

const HZ: i32 = 64;
const GRID: i32 = 16;
const RESERVE: i32 = 8;

struct Screen {
    tick: i32,
    clock: Option<f64>,
    live: [bool; SLOT_COUNT],
    pos: [[f32; 3]; SLOT_COUNT],
}

impl Screen {
    fn sample(f: &Frame) -> Self {
        let mut live = [false; SLOT_COUNT];
        let mut pos = [[0.0; 3]; SLOT_COUNT];
        for p in &f.players {
            if (1..=SLOT_COUNT as u8).contains(&p.slot) {
                let slot = usize::from(p.slot) - 1;
                live[slot] = p.alive() && !p.hidden;
                pos[slot] = p.position;
            }
        }
        Self {
            tick: f.tick,
            clock: f.match_time_secs,
            live,
            pos,
        }
    }

    fn nearest(&self, p: usize) -> Option<usize> {
        (0..SLOT_COUNT).filter(|&s| self.live[s]).min_by_key(|&s| {
            let d = self.pos[s]
                .iter()
                .zip(self.pos[p])
                .map(|(&a, b)| (a - b).powi(2))
                .sum::<f32>();
            (d.to_bits(), s)
        })
    }
}

struct Route {
    cue: TakeCueState,
    start: usize,
    current: usize,
    prev: u16,
    pending: Option<(i32, usize)>,
    offers: VecDeque<i32>,
    quota: usize,
    gap: i32,
    reaction: i32,
    require_red: bool,
}

impl Route {
    fn step(&mut self, director: &AlertDirector, mid: u64, screen: &Screen) -> [i32; 4] {
        let t = screen.tick;
        let mut taken = 0;
        if let Some((at, slot)) = self.pending
            && (!screen.live[slot] || (at > t && !screen.live[self.current]))
        {
            self.pending = None;
        }
        let mut live = screen.live[self.current];
        if !live && let Some(s) = screen.nearest(self.current) {
            self.current = s;
            taken = 2;
            live = true;
        }
        let phases = self.cue.update_for_display(
            director,
            Some(mid),
            (Some(f64::from(t)), f64::from(t)),
            live.then_some(self.current),
            &screen.live,
            f64::from(t) / 64.0,
        );
        let mut red = 0u16;
        for (i, phase) in phases.into_iter().enumerate() {
            if matches!(phase, Some(TakePhase::Now { .. })) {
                red |= 1 << i;
            }
        }
        if let Some((at, slot)) = self.pending {
            if self.require_red && red & (1u16 << slot) == 0 {
                self.pending = None;
            } else if at <= t {
                self.pending = None;
                if at == t && screen.live[slot] {
                    self.current = slot;
                    taken = 1;
                    live = true;
                }
            }
        }
        let onsets = red & !self.prev;
        self.prev = red;
        let mut offer = 0;
        while self.offers.front().is_some_and(|last| t - last >= HZ * 60) {
            self.offers.pop_front();
        }
        // Original unthrottled red grid is retained. The human-model filter
        // only governs what the simulated operator attends to and accepts.
        if live
            && onsets != 0
            && self.pending.is_none()
            && self.offers.len() < self.quota
            && self.offers.back().is_none_or(|last| t - last >= self.gap)
        {
            let slot = onsets.trailing_zeros() as usize;
            if self.current != slot {
                self.offers.push_back(t);
                self.pending = Some((t + self.reaction, slot));
                offer = slot as i32 + 1;
            }
        }
        [
            if live { self.current as i32 + 1 } else { 0 },
            taken,
            i32::from(onsets),
            offer,
        ]
    }
}

#[test]
#[ignore = "requires DLNS_ALERT_DEMO and a new DLNS_ALERT_OUT; no game or OBS"]
fn stream_sequential_alerts() -> anyhow::Result<()> {
    let path = PathBuf::from(env::var("DLNS_ALERT_DEMO")?);
    let mid: u64 = path
        .file_stem()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!("expected numeric filename"))?
        .parse()?;
    let lead: i32 = env::var("DLNS_ALERT_LEAD")
        .unwrap_or_else(|_| "1280".into())
        .parse()?;
    let stop: i32 = env::var("DLNS_ALERT_THROUGH")
        .unwrap_or_else(|_| i32::MAX.to_string())
        .parse()?;
    anyhow::ensure!((GRID..=32 * HZ).contains(&lead) && lead % GRID == 0 && stop > lead);
    let dest = PathBuf::from(env::var("DLNS_ALERT_OUT")?);
    anyhow::ensure!(dest.extension().is_some_and(|s| s == "ndjson") && dest.is_absolute());
    let mut out = BufWriter::new(File::create_new(dest)?);
    let mut detector = AlertDirector::default();
    let mut queue = VecDeque::new();
    let mut routes = Vec::<Route>::new();
    let mut order = Vec::new();
    for (cap, gap, reaction, require_red) in [
        (3, 8, 4, false),
        (3, 8, 4, true),
        (2, 20, 4, false),
        (3, 8, 2, false),
        (3, 8, 7, false),
    ] {
        for start in 0..SLOT_COUNT {
            let r = Route {
                cue: TakeCueState::default(),
                start,
                current: start,
                prev: 0,
                pending: None,
                offers: VecDeque::new(),
                quota: cap,
                gap: gap * HZ,
                reaction: reaction * GRID,
                require_red,
            };
            order.push([
                r.start + 1,
                cap,
                gap as usize,
                reaction as usize,
                usize::from(require_red),
            ]);
            routes.push(r);
        }
    }
    writeln!(
        out,
        "{}",
        serde_json::json!({"match":mid,"lead":lead,"reserve":RESERVE,"order":order})
    )?;
    let before = Instant::now();
    let mut prev = None;
    scan_demo_through(&path, stop, move |f| {
        if let Some(t) = prev {
            assert_eq!(f.tick, t + 1, "discontinuous replay");
        }
        prev = Some(f.tick);
        detector.ingest_live_frame(f, Some(mid));
        detector.update_lead_from_client(f64::from(lead - RESERVE) / 64.0, 0.0);
        if f.tick.rem_euclid(GRID) == 1 {
            queue.push_back(Screen::sample(f));
        }
        if queue
            .front()
            .is_some_and(|s| s.tick + lead - RESERVE == f.tick)
        {
            let s = queue.pop_front().unwrap();
            let mut rows = Vec::with_capacity(routes.len());
            for r in &mut routes {
                rows.push(r.step(&detector, mid, &s));
            }
            writeln!(out, "{}", serde_json::json!([s.tick, s.clock, rows])).unwrap();
            if s.tick % (64 * 120) == 1 {
                out.flush().unwrap();
            }
        }
        true
    })?;
    eprintln!(
        "Sequential Alerts match {mid}, through {stop}: {:?}",
        before.elapsed()
    );
    Ok(())
}
