#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RiftTeamState {
    pub(crate) progress: f32,
    pub(crate) capturers: u32,
    pub(crate) blocked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RiftPhase {
    Countdown {
        remaining_seconds: Option<f32>,
    },
    Active {
        scoring_team: i8,
        teams: [RiftTeamState; 2],
        started_time: f32,
        giveup_time: f32,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RiftState {
    pub(crate) entity_index: i32,
    pub(crate) serial: u32,
    pub(crate) position: [f32; 3],
    pub(crate) radius: f32,
    pub(crate) phase: RiftPhase,
}
