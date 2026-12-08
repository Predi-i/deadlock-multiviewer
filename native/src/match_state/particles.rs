#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlPointSample {
    pub(crate) index: u8,
    pub(crate) position: [f32; 3],
    pub(crate) orientation: [f32; 4],
}

#[derive(Clone, Debug)]
pub(crate) struct NativeParticleInstance {
    pub(crate) id: u64,
    pub(crate) resource: u64,
    pub(crate) start_tick: i32,
    pub(crate) stop_tick: Option<i32>,
    pub(crate) released: bool,
    pub(crate) visible: bool,
    pub(crate) tint: Option<[u8; 3]>,
    pub(crate) points: Vec<ControlPointSample>,
}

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
