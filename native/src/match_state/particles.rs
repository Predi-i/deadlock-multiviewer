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
