/// High-nibble namespace tag distinguishing networked `CParticleSystem` entities from
/// `CUserMsgParticleManager` indices (`0x0`), projectiles (`0x4`), and pickups (`0x5`).
pub(crate) const WORLD_PARTICLE_SYSTEM_TAG: u64 = 0x6000_0000_0000_0000;

pub(crate) fn is_world_particle_system_id(id: u64) -> bool {
    (id & 0xf000_0000_0000_0000) == WORLD_PARTICLE_SYSTEM_TAG
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlPointSample {
    pub(crate) index: u8,
    /// Whether this point is an explicit world sample or a currently resolved
    /// binding. Fallback positions remain valid for VPCF simulation, not as pins.
    pub(crate) binding_current: bool,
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

#[cfg(test)]
#[test]
fn particle_binding_provenance_preserves_control_point_sample_size() {
    assert_eq!(std::mem::size_of::<ControlPointSample>(), 32);
}
