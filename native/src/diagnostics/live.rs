use crate::{
    SLOT_COUNT,
    content::Labels,
    ingest::{self, Message},
};
use anyhow::{Context as _, Result, ensure};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn run_live_command() -> Option<Result<()>> {
    let mut args = std::env::args().skip(1);
    let command = args.next()?;
    if !matches!(command.as_str(), "--resolve-broadcast" | "--trace-live") {
        return None;
    }
    let id = args
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&id| id > 0 && args.next().is_none());
    Some(match id {
        Some(id) if command == "--resolve-broadcast" => resolve(id),
        Some(id) => trace(id),
        None => Err(anyhow::anyhow!("Usage: {command} <match-id>")),
    })
}

fn resolve(id: u64) -> Result<()> {
    let relay =
        ingest::resolve_relay(id, &AtomicBool::new(false))?.context("Steam lookup cancelled.")?;
    println!("{}", relay.url);
    Ok(())
}

fn trace(id: u64) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(256);
    let worker = thread::spawn(move || {
        ingest::run_live(
            id,
            None,
            tx,
            Arc::new(AtomicBool::new(false)),
            Default::default(),
        )
    });
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let labels = Labels::load(&assets);
    let mut previous = [None; SLOT_COUNT];
    let mut latest_tick = None;
    println!("Match {id} | UTC epoch milliseconds, tick, hero and HP | Ctrl+C to stop");
    for message in rx {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        match message {
            Message::Status(status) => println!("{now} {status}"),
            Message::ResolvedRelay(_) => {}
            Message::Frame(frame) if latest_tick.is_none_or(|last| frame.tick > last) => {
                if latest_tick.is_none() {
                    println!("{now} first SourceTV tick {}", frame.tick);
                }
                latest_tick = Some(frame.tick);
                let mut current = [None; SLOT_COUNT];
                for player in frame.players {
                    let Some(slot) = player
                        .slot
                        .checked_sub(1)
                        .map(usize::from)
                        .filter(|&i| i < SLOT_COUNT)
                    else {
                        continue;
                    };
                    if let Some((hero, hp)) = previous[slot]
                        && hero == player.hero
                        && (hp - player.hp >= 100 || player.hp == 0 && hp > 0)
                    {
                        let name = labels.hero(player.hero).unwrap_or(&player.name);
                        println!(
                            "{now} tick {} {name} HP {hp} -> {}/{}",
                            frame.tick, player.hp, player.max_hp
                        );
                    }
                    current[slot] = Some((player.hero, player.hp));
                }
                previous = current;
            }
            Message::Frame(_) => {}
        }
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("The SourceTV reader stopped unexpectedly."))??;
    ensure!(
        latest_tick.is_some(),
        "The broadcast ended before sending any player frames."
    );
    Ok(())
}
