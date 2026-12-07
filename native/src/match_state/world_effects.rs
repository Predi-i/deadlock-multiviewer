#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldEffectKind {
    Warning,
    Explosion,
    Residue,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WorldEffect {
    pub(crate) kind: WorldEffectKind,
    pub(crate) start_tick: i32,
    pub(crate) position: [f32; 3],
    pub(crate) radius: f32,
}
