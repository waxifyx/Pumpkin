use serde::{Deserialize, Serialize};

/// Item and entity restriction configuration.
///
/// These settings are opt-in. Every setting is disabled by default so a server
/// without explicit restriction configuration behaves like vanilla.
#[derive(Deserialize, Serialize, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct RestrictionsConfig {
    /// Whether prohibited potion variants are removed from a real player's
    /// carried inventory when the player logs in.
    ///
    /// The check covers the main inventory, armor, off-hand, and the contents of
    /// carried containers nested inside those stacks. Ender chest contents are
    /// not covered. It runs once per login after saved inventory data is loaded
    /// and before the player is admitted; it does not scan continuously.
    #[toml(default = Self::default().remove_banned_potions_on_login)]
    pub remove_banned_potions_on_login: bool,

    /// Whether to deny a real Java player's use of a prohibited potion variant
    /// held in the active hand.
    ///
    /// This blocks the use action itself and is separate from
    /// [`Self::remove_banned_potions_on_login`]; neither setting implies the
    /// other. It covers only a Java player using the item in hand: Bedrock
    /// players, dispensers, brewing, and how a potion was obtained are not
    /// covered.
    #[toml(default = Self::default().deny_banned_potion_use)]
    pub deny_banned_potion_use: bool,
}

impl Default for RestrictionsConfig {
    fn default() -> Self {
        Self {
            remove_banned_potions_on_login: false,
            deny_banned_potion_use: false,
        }
    }
}
