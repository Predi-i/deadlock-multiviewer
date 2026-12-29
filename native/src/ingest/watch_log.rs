use super::Relay;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const CONNECT: &str = "CCreateGameClientJob creating client connection to '";
const TAIL_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) fn path() -> anyhow::Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(super::steam::find_deadlock()?.join("game/citadel/console.log"))
    }
    #[cfg(not(windows))]
    anyhow::bail!("Following Deadlock Watch requires Deadlock installed through Steam on Windows.")
}

pub(crate) fn read(path: &Path, match_id: Option<u64>) -> io::Result<Option<Relay>> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let lines = if start == 0 {
        &text
    } else {
        text.split_once('\n').map_or("", |(_, tail)| tail)
    };
    Ok(find_relay(lines, match_id))
}

fn find_relay(lines: &str, match_id: Option<u64>) -> Option<Relay> {
    for line in lines.lines().rev() {
        if match_id.is_none()
            && line.contains("[HLTV Broadcast]")
            && line.contains("OnDemoStreamStop()")
        {
            return None;
        }
        let Some((prefix, connection)) = line.split_once(CONNECT) else {
            continue;
        };
        if !prefix.contains("[Client]") {
            continue;
        }
        let relay = connection
            .split_once('\'')
            .and_then(|(url, _)| url.parse::<Relay>().ok());
        match match_id {
            None => return relay,
            Some(id) if relay.as_ref().is_some_and(|relay| relay.match_id == id) => return relay,
            Some(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const WATCH: &str = "12/06 02:51:20 [Client] CL:  CCreateGameClientJob creating client connection to 'http://dist1-ord1.steamcontent.com/tv/42_123'";
    const STOP: &str = "12/06 02:53:00 [HLTV Broadcast] OnDemoStreamStop()";

    #[test]
    fn follows_the_current_source_tv_connection_and_reuses_the_address_by_id_after_leaving() {
        assert_eq!(find_relay(WATCH, None).unwrap().match_id, 42);
        let log = format!("{WATCH}\n{STOP}");
        assert!(find_relay(&log, None).is_none());
        assert_eq!(find_relay(&log, Some(42)).unwrap().match_id, 42);
        assert!(find_relay(&log, Some(43)).is_none());
    }

    #[test]
    fn ignores_arbitrary_urls_and_does_not_follow_the_previous_game_after_reconnecting() {
        let next = "12/06 02:54:00 [Client] CL:  CCreateGameClientJob creating client connection to 'loopback'";
        let log = format!("{WATCH}\n{next}");
        assert!(find_relay(&log, None).is_none());
        assert!(find_relay(&WATCH.replace("steamcontent.com", "example.com"), None).is_none());
        assert!(find_relay(&WATCH.replace("[Client]", "[Console]"), None).is_none());
    }
}
