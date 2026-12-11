//! Process-wide allocation of damage-target owner ids.
//!
//! Both plugin API hosts share this counter so a target registered by a v0.1
//! runtime cannot be claimed by a v0.2 runtime in the same process.

use std::sync::atomic::{AtomicU64, Ordering};

use pumpkin_core::world::TargetDamageOwnerId;

/// Owner ids are unique per loaded plugin runtime and never reused.
static NEXT_TARGET_DAMAGE_OWNER: AtomicU64 = AtomicU64::new(1);

/// Allocates an owner id for one loaded plugin runtime.
#[must_use]
pub fn next_target_damage_owner() -> TargetDamageOwnerId {
    TargetDamageOwnerId::new(NEXT_TARGET_DAMAGE_OWNER.fetch_add(1, Ordering::Relaxed))
}
