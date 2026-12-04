use crate::{SLOT_COUNT, match_state::Timeline};

#[derive(Default)]
pub(crate) struct ProgramCut {
    pub(crate) taken: Option<usize>,
    pub(crate) armed: bool,
    pub(super) armed_roster: Option<[(u32, String); SLOT_COUNT]>,
    pub(crate) cut_status: String,
}

impl ProgramCut {
    pub(super) fn check_roster(&mut self, timeline: &Timeline) {
        if self.armed
            && (!timeline.roster_valid
                || !self.armed_roster.as_ref().is_some_and(|roster| {
                    roster
                        .iter()
                        .zip(&timeline.shown)
                        .all(|((hero, name), player)| {
                            player
                                .as_ref()
                                .is_some_and(|player| player.hero == *hero && player.name == *name)
                        })
                }))
        {
            self.armed = false;
            self.cut_status =
                "Roster changed. Check all camera slots before re-enabling cuts.".into();
        }
    }
}
