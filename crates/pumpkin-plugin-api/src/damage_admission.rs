//! Opt-in damage-admission export.
//!
//! Enable the `damage-admission` feature and implement
//! [`Plugin::admit_damage`](crate::Plugin::admit_damage) to export the
//! `admit-damage` function. The canonical plugin world is unchanged; guests
//! built without the feature do not export it.

pub use crate::DamageType;
pub use crate::wit::pumpkin::plugin::uuid::Uuid;

/// One hit the host may apply to a registered synthetic core target.
#[derive(Clone, Debug)]
pub struct DamageRequest {
    /// Name of the world containing the target.
    pub world_name: String,
    /// Dimension of the world containing the target.
    pub dimension: String,
    /// Runtime entity ID of the target.
    pub target_id: i32,
    /// Resolved attacking player, when the host could attribute the hit.
    pub attacker: Option<Uuid>,
    /// Damage before the host's native mob effects.
    pub damage: f32,
    /// Damage type the host attributes the hit to.
    pub damage_type: DamageType,
}
