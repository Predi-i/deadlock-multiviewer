// ghost_life_drain_beam.vpcf. The path starts at CP1 (target) and ends
// at CP0 (Geist). This recipe uses the additive electric rope renderer.
pub(crate) const TEXTURE: &str = "combat/life-drain-electric.png";
pub(crate) const WIDTH_INCHES: f32 = 12.;
pub(crate) const POINTS: u32 = 10;
pub(crate) const TARGET_COLOR: (f32, [u8; 3]) = (0.175711, [255, 70, 110]);
pub(crate) const SOURCE_COLOR: (f32, [u8; 3]) = (0.808786, [50, 224, 163]);
// The electric rope remaps CP4.x from [0, 1] to an overbright factor of [1, 6].
pub(crate) const INTENSITY: [f32; 2] = [1., 6.];
