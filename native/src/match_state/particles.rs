#[derive(Clone, Copy, Debug)]
pub(crate) struct ParticleCue {
    pub(crate) resource: u64,
    pub(crate) index: u32,
    pub(crate) start_tick: i32,
    pub(crate) placement: Placement,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Placement {
    Rope([[f32; 3]; 2]),
    World {
        origin: [f32; 3],
    },
    WorldBurst {
        origin: [f32; 3],
        radius: f32,
    },
    Shot {
        origin: [f32; 3],
        angles: [f32; 2],
    },
    EmittedSprites {
        layer: usize,
        origin: [f32; 3],
        first: u32,
        count: u32,
    },
    TrackedRope {
        layer: usize,
        endpoints: [[f32; 3]; 2],
    },
}
