use wasmtime::component::Resource;

use crate::{
    PluginHostState,
    pumpkin::plugin::{damage_attribution::Host, uuid::Uuid as WitUuid, world::World as WitWorld},
    uuid::UuidExt,
};

impl Host for PluginHostState {
    fn get_player_attacker(
        &mut self,
        world: Resource<WitWorld>,
        damager_id: i32,
    ) -> wasmtime::Result<Option<WitUuid>> {
        let world = self.get(&world)?;
        if let Some(player) = world.get_player_by_id(damager_id) {
            return Ok(Some(WitUuid::to_wit(&player.gameprofile.id)));
        }
        let Some(entity) = world.get_entity_by_id(damager_id) else {
            return Ok(None);
        };
        let Some(owner) = entity.get_projectile_owner() else {
            return Ok(None);
        };
        let Some(player) = owner.get_player(world) else {
            return Ok(None);
        };
        Ok(Some(WitUuid::to_wit(&player.gameprofile.id)))
    }
}
