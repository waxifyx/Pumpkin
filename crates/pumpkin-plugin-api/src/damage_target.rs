//! Registering a living non-player entity whose damage this plugin decides.
//!
//! A registration routes hits aimed at the entity to this plugin's optional
//! `damage-admission` export instead of the host's native target path. Keep the
//! returned [`TargetRegistration`] alive for as long as the entity should stay
//! registered; dropping it unregisters the target, and tearing down the plugin
//! store also unregisters it.
//!
//! While registered, a callback that returns false, fails, or traps refuses that
//! hit, like a cancelled damage event. A callback that returns true reports
//! success while skipping the native target effects, and caller-side success
//! effects still run. Dropping the handle removes the registration, and tearing
//! down the plugin store removes it too, for example after a trap leaves the store
//! unusable. Once the registration is gone, later hits follow the normal vanilla
//! damage path again. The host does not persist registrations, so the caller
//! keeps the handle alive for as long as interception is wanted.
//!
//! The same plugin runtime may replace its own registration; the replacement
//! invalidates the older lease, and dropping the older lease cannot remove the
//! replacement.
//!
//! Without the `damage-admission` feature and its export, the host denies every
//! hit aimed at a registered target instead of falling back to native damage.

pub use crate::wit::pumpkin::plugin::damage_target::{TargetRegistration, register_target};
