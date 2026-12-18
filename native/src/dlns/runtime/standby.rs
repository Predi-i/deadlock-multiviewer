//! Pacing layer over an approved Scenes cut. Never generates a new camera,
//! touches the raw scores or advances the program. Durations use replay ticks.
use super::{Desk, Recording};
use crate::dlns::window::STEP;

#[derive(Clone, Copy)]
pub(super) struct Standby {
    pub slot: usize,
    pub due: i32,
    pub through: i32,
    push: bool,
}

impl Desk {
    #[cfg(test)]
    pub(crate) fn prepared_test_desk() -> Self {
        let mut desk = Self::for_test(super::Mode::Scenes, Some(1), None);
        desk.display = Some(129);
        desk.standby = Some(Standby::fixture());
        desk
    }
    /// Camera, seconds until the offer opens, and why we are holding.
    pub(crate) fn preparation(&self) -> Option<(usize, u32, bool)> {
        let plan = self.standby?;
        let ticks = u32::try_from(plan.due.checked_sub(self.display?)?).ok()?;
        (ticks > 0).then_some((plan.slot, ticks.div_ceil(64), plan.push))
    }
}

#[cfg(test)]
impl Standby {
    pub(super) fn fixture() -> Self {
        Self {
            slot: 2,
            due: 513,
            through: 929,
            push: true,
        }
    }
}

impl Recording {
    /// Called only after evaluate validated this exact clock, roster and prefix.
    /// Wait for a useful entry after a push, or skip a quiet approach to PvP.
    pub(super) fn prepare(
        &self,
        first: usize,
        horizon: usize,
        visible: i32,
        current: usize,
        slot: usize,
    ) -> Option<Standby> {
        let t = self.samples.get(first)?.as_ref()?.tick;
        let hits = &self.events.lane_hits;
        let start = hits.partition_point(|&(tick, _)| tick < t - 32);
        let end = hits.partition_point(|&(tick, _)| tick <= (t + 96).min(visible));
        let push = hits[start..end]
            .iter()
            .filter(|(_, mask)| mask & (1 << current) != 0)
            .count()
            >= 3;
        let max = (horizon + 39).min(usize::try_from(visible.checked_sub(t)?).ok()? / 16);
        let rows = self.samples.get(first..=first + max)?;
        if rows.iter().any(Option::is_none) {
            return None;
        }
        let row = |j: usize| rows[j].as_ref().unwrap();
        let framed = |j: usize, a: usize, b: usize| {
            let view = &row(j).framed[slot];
            view.get(a) == Some(&true) && view.get(b) == Some(&true)
        };
        let pvp = &self.events.hits;
        let contact = |j: usize| {
            let tick = row(j).tick;
            let from = pvp.partition_point(|h| h.tick < tick - 32);
            pvp[from..]
                .iter()
                .take_while(|h| h.tick < tick + 32)
                .any(|h| framed(j, h.attacker, h.victim))
        };
        // Never delay an ongoing exchange on an otherwise idle program camera.
        // Leave about two seconds of setup before a quiet approach pays off.
        if max < 26 {
            return None;
        }
        let delay = if push {
            let last = hits[start..]
                .iter()
                .take_while(|(tick, _)| *tick <= (t + 7 * 64).min(t + max as i32 * STEP))
                .filter(|(_, mask)| mask & (1 << current) != 0)
                .map(|(tick, _)| *tick)
                .last()?;
            ((last - t - 64).clamp(0, 6 * 64) / STEP) as usize
        } else {
            (0..=20).find(|&j| contact(j))?.saturating_sub(8)
        };
        // Require two seconds of preparation and a verified four-second shot
        // after the full response interval. Check both cameras up to the cut.
        let through = delay + 24 + 2;
        if delay < 8
            || through > max
            || !(0..=delay + 8).all(|j| row(j).active[current] && row(j).active[slot])
            || (delay + 8..delay + 24).filter(|&j| contact(j)).count() < 4
        {
            return None;
        }
        // A fast ending in the target view cannot wait for this slower entry.
        let due = row(delay).tick;
        let kills = &self.events.kills;
        if kills[kills.partition_point(|k| k.tick <= t)..]
            .iter()
            .take_while(|k| k.tick <= due + 4 * 64)
            .any(|k| {
                let end = ((k.tick - t - 1) / STEP) as usize;
                (end.saturating_sub(4)..=end).any(|j| framed(j, k.killer, k.victim))
            })
        {
            return None;
        }
        Some(Standby {
            slot,
            due,
            through: row(through).tick,
            push,
        })
    }
}
