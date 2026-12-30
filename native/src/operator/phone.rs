//! Built-in, zero-dependency Phone Companion HTTP mirror.
//! Serves a Dark Cockpit 2x6 mirror page on LAN (opt-in only, off by default)
//! directly from Rust — eliminating the external Python/Tkinter launcher and
//! 55ms JSONL disk-tailing hack completely.

use crate::{
    SLOT_COUNT,
    bridge::DeadlockBridge,
    director::{Director, Source},
    dlns::radar::{Cue, RadarState},
};
use bevy::prelude::*;
use serde::Serialize;
use std::{
    net::{IpAddr, Ipv4Addr, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhoneCommand {
    Jump(usize),
    Dismiss,
    ToggleMute,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct PhoneSnapshot {
    pub live: bool,
    pub demo: bool,
    pub muted: bool,
    pub per_team: usize,
    pub match_time: String,
    pub lead_secs: Option<f32>,
    pub live_slot: Option<usize>,
    pub primary: Option<Cue>,
    pub secondary: Option<usize>,
    pub heroes: Vec<PhoneSlot>,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct PhoneSlot {
    pub slot: usize,
    pub num: usize,
    pub hero: String,
    pub alive: bool,
    pub hp_pct: u8,
}

#[derive(Resource)]
pub(crate) struct PhoneMirror {
    pub enabled: bool,
    pub url: Option<String>,
    state: Arc<Mutex<String>>,
    stop: Option<Arc<AtomicBool>>,
    join: Option<thread::JoinHandle<()>>,
    cmd_rx: Option<Mutex<mpsc::Receiver<PhoneCommand>>>,
}

impl Default for PhoneMirror {
    fn default() -> Self {
        Self {
            enabled: false,
            url: None,
            state: Arc::new(Mutex::new("{}".into())),
            stop: None,
            join: None,
            cmd_rx: None,
        }
    }
}

impl PhoneMirror {
    pub(crate) fn start(&mut self) {
        if self.enabled {
            return;
        }
        let ip = detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let state_bg = Arc::clone(&self.state);
        let (cmd_tx, cmd_rx) = mpsc::channel::<PhoneCommand>();
        let (port_tx, port_rx) = mpsc::channel::<Option<u16>>();

        let handle = thread::Builder::new()
            .name("phone-mirror".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = port_tx.send(None);
                    return;
                };
                rt.block_on(async move {
                    let bind_addr = "0.0.0.0:47822";
                    let listener = match TcpListener::bind(bind_addr).await {
                        Ok(l) => l,
                        Err(_) => match TcpListener::bind("0.0.0.0:0").await {
                            Ok(l) => l,
                            Err(_) => {
                                let _ = port_tx.send(None);
                                return;
                            }
                        },
                    };
                    let port = listener.local_addr().ok().map(|a| a.port());
                    let _ = port_tx.send(port);
                    let active = Arc::new(AtomicUsize::new(0));
                    while !stop_bg.load(Ordering::Relaxed) {
                        if let Ok(Ok((stream, _))) = tokio::time::timeout(
                            std::time::Duration::from_millis(100),
                            listener.accept(),
                        )
                        .await
                        {
                            if active.load(Ordering::Relaxed) >= 16 {
                                drop(stream);
                                continue;
                            }
                            let st = Arc::clone(&state_bg);
                            let tx = cmd_tx.clone();
                            let active = Arc::clone(&active);
                            active.fetch_add(1, Ordering::Relaxed);
                            tokio::spawn(async move {
                                let _ = handle_http(stream, st, tx).await;
                                active.fetch_sub(1, Ordering::Relaxed);
                            });
                        }
                    }
                });
            })
            .ok();

        if let Ok(Some(port)) = port_rx.recv_timeout(std::time::Duration::from_secs(2)) {
            self.enabled = true;
            self.url = Some(format!("http://{ip}:{port}/"));
            self.stop = Some(stop);
            self.join = handle;
            self.cmd_rx = Some(Mutex::new(cmd_rx));
            bevy::log::info!("Phone mirror listening on http://{ip}:{port}/");
        } else {
            stop.store(true, Ordering::Relaxed);
            if let Some(h) = handle {
                let _ = h.join();
            }
        }
    }

    pub(crate) fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
        self.enabled = false;
        self.url = None;
        self.cmd_rx = None;
    }

    pub(crate) fn toggle(&mut self) {
        if self.enabled {
            self.stop();
        } else {
            self.start();
        }
    }

    fn drain_commands(&mut self) -> Vec<PhoneCommand> {
        let Some(rx) = &mut self.cmd_rx else {
            return Vec::new();
        };
        let rx = rx.get_mut().expect("main thread");
        let mut out = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            out.push(cmd);
        }
        out
    }
}

impl Drop for PhoneMirror {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn sync_phone(
    mut director: ResMut<Director>,
    mut bridge: Option<ResMut<DeadlockBridge>>,
    mut radar: ResMut<RadarState>,
    mut settings: ResMut<super::settings::UiSettings>,
    mut phone: ResMut<PhoneMirror>,
    mut last_push: Local<Option<Instant>>,
) {
    if !phone.enabled {
        return;
    }
    let now = Instant::now();
    // Handle tap-to-jump, dismiss, and mute commands from phone.
    for cmd in phone.drain_commands() {
        match cmd {
            PhoneCommand::Jump(slot) if slot < SLOT_COUNT => {
                if director.demo_stream.is_some() {
                    director.demo_pov = Some(slot);
                } else if let (Some(player), Some(b)) = (
                    director.timeline.shown[slot].as_ref(),
                    bridge.as_deref_mut(),
                ) {
                    let target = if player.pawn_index > 0 {
                        player
                    } else {
                        director
                            .timeline
                            .newest_live_player(slot)
                            .filter(|newest| player.same_player(newest) && newest.pawn_index > 0)
                            .unwrap_or(player)
                    };
                    b.spectate_player(slot, target, director.hero_name(target));
                }
            }
            PhoneCommand::Dismiss => radar.dismiss_active(now),
            PhoneCommand::ToggleMute => {
                radar.muted = !radar.muted;
                settings.config.radar_muted = radar.muted;
                settings.save();
            }
            _ => {}
        }
    }

    if last_push.is_some_and(|t| now.duration_since(t).as_millis() < 100) {
        return;
    }
    *last_push = Some(now);

    let live_slot = if director.demo_stream.is_some() {
        director.demo_pov
    } else {
        bridge.as_deref().and_then(|b| b.unique_target(&director))
    };

    let secs = director.timeline.match_time_secs().unwrap_or(0.0).max(0.0) as u64;
    let match_time = format!("{:02}:{:02}", secs / 60, secs % 60);

    let (topbar_t2, topbar_t3) = if director.demo_stream.is_none()
        && let Some(b) = bridge.as_deref()
        && b.connected
        && b.is_spectator
    {
        (b.topbar_team2.as_slice(), b.topbar_team3.as_slice())
    } else {
        (&[][..], &[][..])
    };
    let ranks = super::compute_topbar_ranks(&director.timeline.shown, topbar_t2, topbar_t3, |p| {
        director.hero_name(p)
    });
    let per_team = super::effective_per_team(&director.timeline.shown);
    let mut order_by_visual = [0usize; SLOT_COUNT];
    for (slot, &rank) in ranks.iter().enumerate() {
        let team = slot / 6;
        order_by_visual[team * 6 + rank] = slot;
    }

    let heroes = order_by_visual
        .into_iter()
        .enumerate()
        .map(|(visual_idx, slot)| {
            let team = visual_idx / 6;
            let rank = visual_idx % 6;
            let num = super::display_slot_number(team, rank, per_team);
            if let Some(p) = director.timeline.shown[slot].as_ref() {
                let pct = if p.alive() && p.max_hp > 0 {
                    ((p.hp.max(0) as i64 * 100) / p.max_hp as i64).clamp(0, 100) as u8
                } else {
                    0
                };
                PhoneSlot {
                    slot,
                    num,
                    hero: director.hero_name(p).to_owned(),
                    alive: p.alive(),
                    hp_pct: pct,
                }
            } else {
                PhoneSlot {
                    slot,
                    num,
                    hero: format!("#{num}"),
                    alive: false,
                    hp_pct: 0,
                }
            }
        })
        .collect();

    let is_demo = director.demo_stream.is_some();
    let snap = PhoneSnapshot {
        live: director.timeline.source == Source::Live
            && director.signal_ok()
            && (director.active_match.is_some() || is_demo),
        demo: is_demo,
        muted: radar.muted,
        per_team,
        match_time,
        lead_secs: radar.lead_secs,
        live_slot,
        primary: radar.primary,
        secondary: radar.secondary,
        heroes,
    };

    if let Ok(json) = serde_json::to_string(&snap)
        && let Ok(mut guard) = phone.state.lock()
    {
        *guard = json;
    }
}

fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
        _ => None,
    }
}

fn is_cross_origin_post(req: &str) -> bool {
    let mut host: Option<&str> = None;
    let mut origin: Option<&str> = None;
    let mut fetch_site: Option<&str> = None;
    for line in req.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("host") {
                host = Some(v);
            } else if k.eq_ignore_ascii_case("origin") {
                origin = Some(v);
            } else if k.eq_ignore_ascii_case("sec-fetch-site") {
                fetch_site = Some(v);
            }
        }
    }
    if let Some(site) = fetch_site
        && site.eq_ignore_ascii_case("cross-site")
    {
        return true;
    }
    if let (Some(origin), Some(host)) = (origin, host) {
        let stripped = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .unwrap_or(origin)
            .trim_end_matches('/');
        if !stripped.eq_ignore_ascii_case(host) {
            return true;
        }
    }
    false
}

async fn handle_http(
    mut stream: TcpStream,
    state: Arc<Mutex<String>>,
    cmd_tx: mpsc::Sender<PhoneCommand>,
) -> std::io::Result<()> {
    let mut buf = [0u8; 2048];
    let Ok(read_res) =
        tokio::time::timeout(std::time::Duration::from_secs(5), stream.read(&mut buf)).await
    else {
        return Ok(());
    };
    let n = read_res?;
    if n == 0 {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut parts = req.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    if method == "POST" && is_cross_origin_post(&req) {
        return write_resp(&mut stream, "403 Forbidden", "text/plain", b"cross-origin blocked")
            .await;
    }

    if method == "GET" && path.starts_with("/api/state") {
        let body = state.lock().map(|g| g.clone()).unwrap_or_else(|_| "{}".into());
        write_resp(&mut stream, "200 OK", "application/json", body.as_bytes()).await
    } else if method == "POST" && let Some(slot_str) = path.strip_prefix("/api/jump/") {
        if let Ok(slot) = slot_str.parse::<usize>()
            && slot < SLOT_COUNT
        {
            let _ = cmd_tx.send(PhoneCommand::Jump(slot));
            return write_resp(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#).await;
        }
        write_resp(&mut stream, "400 Bad Request", "text/plain", b"bad slot").await
    } else if method == "POST" && path == "/api/dismiss" {
        let _ = cmd_tx.send(PhoneCommand::Dismiss);
        write_resp(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#).await
    } else if method == "POST" && path == "/api/mute" {
        let _ = cmd_tx.send(PhoneCommand::ToggleMute);
        write_resp(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#).await
    } else if method == "GET" && path == "/" {
        write_resp(&mut stream, "200 OK", "text/html; charset=utf-8", PHONE_HTML.as_bytes()).await
    } else {
        write_resp(&mut stream, "404 Not Found", "text/plain", b"Not Found").await
    }
}

async fn write_resp(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await
}

const PHONE_HTML: &str = r#"<!doctype html>
<html lang="en"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<title>Deadlock Multiviewer</title>
<style>
*{box-sizing:border-box;margin:0;padding:0;-webkit-tap-highlight-color:transparent}
body{background:#080a0f;color:#f8fafc;font-family:-apple-system,BlinkMacSystemFont,Segoe UI,sans-serif;height:100dvh;display:flex;flex-direction:column;padding:8px;gap:8px;overflow:hidden}
.top{height:30px;display:flex;align-items:center;justify-content:space-between;padding:0 8px;background:#0b0e14;border:1px solid #1e2430;border-radius:6px;font-size:13px;font-variant-numeric:tabular-nums}
.topr{display:flex;align-items:center;gap:8px}
.chip{border:1px solid #232936;background:transparent;color:#94a3b8;font-size:11px;font-weight:700;padding:2px 7px;border-radius:4px}
.chip.off{color:#f59e0b;border-color:rgba(245,158,11,.45)}
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;background:#64748b;margin-right:6px}
.dot.live{background:#22c55e}
.grid{flex:1;display:grid;grid-template-columns:repeat(2,1fr);grid-template-rows:repeat(6,1fr);gap:6px;min-height:0}
.grid.g3{grid-template-rows:repeat(3,1fr)}
@media(orientation:landscape){.grid{grid-template-columns:repeat(6,1fr);grid-template-rows:repeat(2,1fr)}.grid.g3{grid-template-columns:repeat(3,1fr);grid-template-rows:repeat(2,1fr)}}
.tile{position:relative;background:#11151d;border:2px solid #1a202c;border-radius:6px;padding:8px;display:flex;flex-direction:column;justify-content:space-between;overflow:hidden;transition:border-color .18s,opacity .22s}
.tile.t0{border-top:3px solid #d4870c}.tile.t1{border-top:3px solid #4e76c4}
.tile.hide{display:none}
.tile.dim1{opacity:.66}.tile.dim2{opacity:.40}.tile.dead{opacity:.32}
.tile.live{border-color:#38bdf8;border-width:3px;opacity:1}
.tile.cue1{border-color:#ffa000;border-width:3px;opacity:1}
.tile.cue2{border-color:#ffda1a;border-width:4px;box-shadow:0 0 20px rgba(255,218,26,.55);opacity:1}
.tile.sec{border-color:rgba(255,176,32,.45)}
.row{display:flex;justify-content:space-between;align-items:center}
.num{font-weight:700;font-size:15px;padding:1px 6px;border-radius:4px;background:rgba(11,14,20,.8)}
.tile.live .num{background:#7dd3fc;color:#080a0f}
.tag{font-size:11px;font-weight:800;padding:2px 6px;border-radius:4px;background:#ffb020;color:#0b0e14;letter-spacing:.04em}
.tile.cue2 .tag{background:#ffd166}
.livepill{font-size:10px;font-weight:700;color:#7dd3fc;border:1px solid rgba(125,211,252,.5);padding:1px 5px;border-radius:4px}
.hero{font-size:13px;color:#cbd5e1;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.tile.live .hero,.tile.cue1 .hero,.tile.cue2 .hero{color:#fff;font-weight:600}
.hp{height:3px;width:100%;background:rgba(255,255,255,.08);border-radius:2px;overflow:hidden;margin-top:4px}
.hpf{height:100%;background:#22c55e;transition:width .18s linear}
.tile.dead .hpf{width:0!important}
.bar{position:absolute;left:0;bottom:0;height:4px;background:#ffb020;transition:width .12s linear}
.tile.cue2 .bar{background:#ffd166}
.actions{display:none;gap:8px;height:52px}
.actions.show{display:flex}
.jump{flex:1;border:none;border-radius:8px;background:#ffb020;color:#080a0f;font-size:15px;font-weight:800;letter-spacing:.03em}
.dismiss{width:92px;border:1px solid #334155;border-radius:8px;background:#11151d;color:#cbd5e1;font-size:13px;font-weight:700}
</style></head><body>
<div class="top">
  <div><span id="dot" class="dot"></span><span id="st">IDLE</span> <span id="tm" style="margin-left:6px;color:#cbd5e1">00:00</span></div>
  <div class="topr"><span id="ld" style="color:#64748b"></span><button id="mute" class="chip">CUES ON</button></div>
</div>
<div id="grid" class="grid"></div>
<div id="actions" class="actions">
  <button id="jump" class="jump"></button>
  <button id="dismiss" class="dismiss">DISMISS</button>
</div>
<script>
const grid=document.getElementById('grid'),actions=document.getElementById('actions'),
      jumpBtn=document.getElementById('jump'),dismissBtn=document.getElementById('dismiss'),
      muteBtn=document.getElementById('mute');
let curCue=null,lastPrimeKey='';
// Arrange teams left (0..5) vs right (6..11) in portrait columns, or top/bottom rows in landscape.
const order=[0,6,1,7,2,8,3,9,4,10,5,11];
const tilesBySlot=new Array(12);
for(const i of order){
  const d=document.createElement('div');d.className='tile '+(i<6?'t0':'t1');d.dataset.s=i;d.dataset.target=i;
  d.onclick=()=>fetch('/api/jump/'+d.dataset.target,{method:'POST'});
  d.innerHTML='<div class="row"><span class="num">'+(i+1)+'</span><span class="r"></span></div><div><div class="hero">#'+(i+1)+'</div><div class="hp"><div class="hpf" style="width:0"></div></div></div><div class="bar" style="width:0"></div>';
  grid.appendChild(d);tilesBySlot[i]=d;
}
jumpBtn.onclick=()=>{if(curCue!=null)fetch('/api/jump/'+curCue.slot,{method:'POST'})};
dismissBtn.onclick=()=>fetch('/api/dismiss',{method:'POST'});
muteBtn.onclick=()=>fetch('/api/mute',{method:'POST'});
async function tick(){
  try{
    const r=await fetch('/api/state',{cache:'no-store'});const s=await r.json();
    document.getElementById('dot').className='dot'+(s.live?' live':'');
    document.getElementById('st').textContent=s.demo?'DEMO':(s.live?'LIVE':'IDLE');
    document.getElementById('tm').textContent=s.match_time||'00:00';
    document.getElementById('ld').textContent=s.lead_secs!=null?('+'+Math.round(s.lead_secs)+'s'):'';
    muteBtn.textContent=s.muted?'CUES OFF':'CUES ON';
    muteBtn.className='chip'+(s.muted?' off':'');
    curCue=s.primary||null;
    const pKey=curCue&&(curCue.phase==='prime'||curCue.phase==='active')?(curCue.slot+':'+curCue.kind):'';
    if(pKey&&pKey!==lastPrimeKey){try{navigator.vibrate&&navigator.vibrate(35);}catch(_){}}
    lastPrimeKey=pKey;
    const perTeam=s.per_team===3?3:6;
    grid.className='grid'+(perTeam===3?' g3':'');
    const dimCls=curCue?(curCue.phase==='heads_up'?'dim1':'dim2'):'';
    for(let i=0;i<12;i++){
      const el=tilesBySlot[i],h=(s.heroes&&s.heroes[i])||{slot:i,num:i+1,hero:'#'+(i+1),alive:false,hp_pct:0};
      const slotId=h.slot!=null?h.slot:i;
      const dispNum=h.num!=null?h.num:(i+1);
      el.dataset.target=slotId;
      el.querySelector('.num').textContent=dispNum;
      const hidden=perTeam===3&&((i>=3&&i<6)||(i>=9));
      const isLive=s.live_slot===slotId,isCue=curCue&&curCue.slot===slotId,isSec=s.secondary===slotId;
      let cls='tile '+(i<6?'t0':'t1');
      if(hidden)cls+=' hide';
      else if(isCue)cls+=(curCue.phase==='heads_up'?' cue1':' cue2');
      else if(isLive)cls+=' live';
      else if(isSec)cls+=' sec';
      else if(!h.alive)cls+=' dead';
      else if(dimCls)cls+=' '+dimCls;
      el.className=cls;
      el.querySelector('.hero').textContent=h.hero;
      const hpEl=el.querySelector('.hpf');
      const pct=h.alive?(h.hp_pct||0):0;
      hpEl.style.width=pct+'%';
      hpEl.style.background=pct<30?'#ef4444':(pct<60?'#f59e0b':'#22c55e');
      const right=el.querySelector('.r');
      if(isCue)right.innerHTML='<span class="tag">'+curCue.kind+'</span>';
      else if(isLive)right.innerHTML='<span class="livepill">LIVE</span>';
      else if(isSec)right.innerHTML='<span style="display:inline-block;width:7px;height:7px;border-radius:50%;background:#ffb020;opacity:.75"></span>';
      else right.innerHTML='';
      el.querySelector('.bar').style.width=isCue?Math.round(curCue.progress*100)+'%':'0%';
    }
    if(curCue){
      const match=(s.heroes||[]).find(x=>x.slot===curCue.slot);
      const name=match?match.hero:('#'+(curCue.slot+1));
      const num=match&&match.num!=null?match.num:(curCue.slot+1);
      jumpBtn.textContent='JUMP #'+num+' '+name+' · '+curCue.kind;
      actions.className='actions show';
    }else{actions.className='actions';}
  }catch(_){}
}
setInterval(tick,140);tick();
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_http_serves_html_state_and_commands() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio rt");
        rt.block_on(async {
            let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.expect("bind"));
            let addr = listener.local_addr().expect("addr");
            let state = Arc::new(Mutex::new(r#"{"live":true,"muted":false}"#.to_owned()));
            let (tx, rx) = mpsc::channel();

            let req = |raw: &'static [u8]| {
                let st = Arc::clone(&state);
                let tx = tx.clone();
                let l = Arc::clone(&listener);
                async move {
                    let server = tokio::spawn(async move {
                        let (stream, _) = l.accept().await.expect("accept");
                        handle_http(stream, st, tx).await.expect("handle");
                    });
                    let mut c = TcpStream::connect(addr).await.expect("connect");
                    c.write_all(raw).await.expect("write");
                    let mut out = Vec::new();
                    c.read_to_end(&mut out).await.expect("read");
                    server.await.expect("server join");
                    String::from_utf8_lossy(&out).into_owned()
                }
            };

            let html = req(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(html.starts_with("HTTP/1.1 200 OK"));
            assert!(html.contains("Deadlock Multiviewer"));

            let json = req(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(json.starts_with("HTTP/1.1 200 OK"));
            assert!(json.ends_with(r#"{"live":true,"muted":false}"#));

            let ok_jump = req(b"POST /api/jump/5 HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(ok_jump.starts_with("HTTP/1.1 200 OK"));
            assert_eq!(rx.try_recv().ok(), Some(PhoneCommand::Jump(5)));

            let ok_dismiss = req(b"POST /api/dismiss HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(ok_dismiss.starts_with("HTTP/1.1 200 OK"));
            assert_eq!(rx.try_recv().ok(), Some(PhoneCommand::Dismiss));

            let ok_mute = req(b"POST /api/mute HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(ok_mute.starts_with("HTTP/1.1 200 OK"));
            assert_eq!(rx.try_recv().ok(), Some(PhoneCommand::ToggleMute));

            let bad_jump = req(b"POST /api/jump/99 HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(bad_jump.starts_with("HTTP/1.1 400 Bad Request"));
            assert!(rx.try_recv().is_err());

            let xsite = req(
                b"POST /api/jump/1 HTTP/1.1\r\nHost: 192.168.1.5:47822\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\n\r\n",
            )
            .await;
            assert!(xsite.starts_with("HTTP/1.1 403 Forbidden"));
            assert!(rx.try_recv().is_err());
        });
    }
}
