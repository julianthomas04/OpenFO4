//! Player eyes at the world coordinates the first-person rig has to stay steady at, in engine
//! units (a tenth of a Bethesda unit; x, up, -y).

use glam::Vec3;

/// `OPENFO4_SPAWN=2048,2048,700`, the near-origin reference: f32 spaces values by 1.5e-5 here.
pub(crate) const NEAR_ORIGIN: Vec3 = Vec3::new(204.8, 70.0, -204.8);

/// The far spawn `-82352,87600,7700.14` as a replay trace records it: f32 spaces values by about
/// 0.001 here.
pub(crate) const FAR_SPAWN: Vec3 = Vec3::new(-8_235.2, 781.461_85, -8_760.003);

/// About 1e5 Bethesda units from the origin, with no round low bits.
pub(crate) const ONE_E5_BETHESDA_UNITS: Vec3 = Vec3::new(10_000.3, 1_234.7, -9_999.9);

pub(crate) const LARGE_COORDINATES: [Vec3; 2] = [FAR_SPAWN, ONE_E5_BETHESDA_UNITS];
