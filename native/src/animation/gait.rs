use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum Gait {
    Idle = 0,
    Forward,
    Back,
    Left,
    Right,
    CrouchIdle,
    CrouchForward,
    CrouchBack,
    CrouchLeft,
    CrouchRight,
    Zipline,
    ZiplineBoosted,
    Slide,
    WallForward,
    WallLeft,
    WallRight,
    DashGround,
    DashAirForward,
    DashAirBack,
    DashAirLeft,
    DashAirRight,
    Air,
    Melee,
    Cast,
    Ult,
    Stun,
    Death,
}

impl Gait {
    pub(super) fn is_zipline(self) -> bool {
        matches!(self, Self::Zipline | Self::ZiplineBoosted)
    }

    pub(super) fn is_stride(self) -> bool {
        matches!(
            self,
            Self::Forward
                | Self::Back
                | Self::Left
                | Self::Right
                | Self::CrouchForward
                | Self::CrouchBack
                | Self::CrouchLeft
                | Self::CrouchRight
        )
    }

    pub(super) fn is_air_dash(self) -> bool {
        matches!(self, Self::DashAirForward | Self::DashAirBack | Self::DashAirLeft | Self::DashAirRight)
    }
}

pub(super) fn directional_gait(
    velocity: Vec3,
    speed: f32,
    forward: Vec3,
    previous: Gait,
    crouched: bool,
) -> Gait {
    let was_idle = matches!(previous, Gait::Idle | Gait::CrouchIdle);
    let move_threshold = if was_idle { 0.48 } else { 0.28 };
    if speed < move_threshold {
        return if crouched {
            Gait::CrouchIdle
        } else {
            Gait::Idle
        };
    }
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    // Apply 12-degree angular hysteresis at diagonals to avoid rapid gait flickering.
    let was_lateral = matches!(
        previous,
        Gait::Left | Gait::Right | Gait::CrouchLeft | Gait::CrouchRight
    );
    let bias = if was_lateral { 0.80 } else { 1.25 };
    let pick_along = along.abs() * bias >= sideways.abs();
    match (crouched, pick_along, along >= 0., sideways >= 0.) {
        (false, true, true, _) => Gait::Forward,
        (false, true, false, _) => Gait::Back,
        (false, false, _, true) => Gait::Right,
        (false, false, _, false) => Gait::Left,
        (true, true, true, _) => Gait::CrouchForward,
        (true, true, false, _) => Gait::CrouchBack,
        (true, false, _, true) => Gait::CrouchRight,
        (true, false, _, false) => Gait::CrouchLeft,
    }
}

pub(super) fn air_dash_gait(velocity: Vec3, forward: Vec3) -> Gait {
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    if along.abs() >= sideways.abs() {
        if along >= 0. {
            Gait::DashAirForward
        } else {
            Gait::DashAirBack
        }
    } else if sideways >= 0. {
        Gait::DashAirRight
    } else {
        Gait::DashAirLeft
    }
}

pub(super) fn wall_gait(velocity: Vec3, forward: Vec3) -> Gait {
    let along = velocity.dot(forward);
    let sideways = velocity.dot(forward.cross(Vec3::Y));
    if sideways.abs() > along.abs() * 0.7 {
        if sideways >= 0. {
            Gait::WallRight
        } else {
            Gait::WallLeft
        }
    } else {
        Gait::WallForward
    }
}
