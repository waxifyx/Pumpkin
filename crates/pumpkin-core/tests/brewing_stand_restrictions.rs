use std::sync::Arc;
use std::sync::atomic::Ordering;

use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use pumpkin_core::block::entities::{BlockEntity, brewing_stand::BrewingStandBlockEntity};
use pumpkin_core::data::VanillaData;
use pumpkin_core::item::potion::PotionContents;
use pumpkin_core::server::Server;
use pumpkin_data::data_component_impl::PotionContentsImpl;
use pumpkin_data::dimension::Dimension;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::potion::Potion;
use pumpkin_inventory::Inventory;
use pumpkin_protocol::codec::recipe::{DynamicRecipe, OwnedBrewingRecipe};
use pumpkin_util::math::position::BlockPos;

async fn server_with_restriction(
    deny_banned_potion_brewing: bool,
) -> Result<(tempfile::TempDir, Arc<Server>), Box<dyn std::error::Error>> {
    let folder = tempfile::tempdir()?;
    let basic_config = BasicConfiguration {
        default_level_name: folder.path().to_string_lossy().into_owned(),
        allow_nether: false,
        allow_end: false,
        allow_chat_reports: false,
        ..Default::default()
    };
    let mut advanced_config = AdvancedConfiguration::default();
    advanced_config.update_checker.enabled = false;
    advanced_config.networking.java.online_mode = false;
    advanced_config.networking.bedrock.enabled = false;
    advanced_config.networking.bedrock.authentication.enabled = false;
    advanced_config.restrictions.deny_banned_potion_brewing = deny_banned_potion_brewing;
    let server = Server::new(
        basic_config,
        advanced_config,
        TelemetryConfig::default(),
        VanillaData::default(),
        Vec::new(),
    )
    .await?;
    Ok((folder, server))
}

fn potion(item: &'static Item, variant: &Potion) -> ItemStack {
    let mut stack = ItemStack::new(1, item);
    stack.set_data_component(PotionContentsImpl {
        potion_id: Some(variant.id.into()),
        custom_color: None,
        custom_effects: Vec::new(),
        custom_name: None,
    });
    stack
}

fn potion_id(stack: &ItemStack) -> Option<i32> {
    stack
        .get_data_component::<PotionContentsImpl>()
        .and_then(|contents| contents.potion_id)
}

/// Poison and glowstone dust are a banned output (strong poison), healing and glowstone
/// dust are a permitted one (strong healing), so one brew can mix both.
#[tokio::test]
async fn denied_brew_blocks_banned_results_and_spends_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(true).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let blocked = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    blocked.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    blocked.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    blocked.fuel.store(3, Ordering::Relaxed);
    blocked.tick(&world);
    assert_eq!(blocked.brew_time.load(Ordering::Relaxed), 0);
    assert_eq!(blocked.fuel.load(Ordering::Relaxed), 3);
    assert_eq!(blocked.get_stack(3).item_count, 1);
    assert_eq!(
        potion_id(&blocked.get_stack(0)),
        Some(i32::from(Potion::POISON.id))
    );

    let mixed = BrewingStandBlockEntity::new(BlockPos::new(1, 64, 0));
    mixed.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    mixed.set_stack(1, potion(&Item::POTION, &Potion::HEALING));
    mixed.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    mixed.fuel.store(5, Ordering::Relaxed);
    mixed.brew_time.store(1, Ordering::Relaxed);
    mixed.tick(&world);
    assert_eq!(
        potion_id(&mixed.get_stack(0)),
        Some(i32::from(Potion::POISON.id))
    );
    assert_eq!(
        potion_id(&mixed.get_stack(1)),
        Some(i32::from(Potion::STRONG_HEALING.id))
    );
    assert!(mixed.get_stack(3).is_empty());
    assert_eq!(mixed.fuel.load(Ordering::Relaxed), 5);

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn flag_off_still_brews_banned_variant() -> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(false).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let stand = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    stand.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    stand.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    stand.fuel.store(5, Ordering::Relaxed);
    stand.brew_time.store(1, Ordering::Relaxed);
    stand.tick(&world);

    let output = stand.get_stack(0);
    assert_eq!(
        potion_id(&output),
        Some(i32::from(Potion::STRONG_POISON.id))
    );
    assert!(PotionContents::is_banned_potion_variant(&output));

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn empty_tank_only_burns_blaze_powder_for_a_permitted_brew()
-> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(true).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let denied_only = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    denied_only.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    denied_only.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    denied_only.set_stack(4, ItemStack::new(1, &Item::BLAZE_POWDER));
    denied_only.tick(&world);
    assert_eq!(denied_only.brew_time.load(Ordering::Relaxed), 0);
    assert_eq!(denied_only.fuel.load(Ordering::Relaxed), 0);
    assert_eq!(denied_only.total_fuel.load(Ordering::Relaxed), 0);
    assert_eq!(denied_only.get_stack(4).item_count, 1);

    let mixed = BrewingStandBlockEntity::new(BlockPos::new(1, 64, 0));
    mixed.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    mixed.set_stack(1, potion(&Item::POTION, &Potion::HEALING));
    mixed.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    mixed.set_stack(4, ItemStack::new(1, &Item::BLAZE_POWDER));
    mixed.tick(&world);
    let total_fuel = mixed.total_fuel.load(Ordering::Relaxed);
    assert!(total_fuel > 0);
    assert_eq!(mixed.fuel.load(Ordering::Relaxed), total_fuel - 1);
    assert!(mixed.brew_time.load(Ordering::Relaxed) > 0);
    assert!(mixed.get_stack(4).is_empty());

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn empty_tank_burns_blaze_powder_for_banned_brew_when_flag_is_off()
-> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(false).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let stand = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    stand.set_stack(0, potion(&Item::POTION, &Potion::POISON));
    stand.set_stack(3, ItemStack::new(1, &Item::GLOWSTONE_DUST));
    stand.set_stack(4, ItemStack::new(1, &Item::BLAZE_POWDER));
    stand.tick(&world);
    let total_fuel = stand.total_fuel.load(Ordering::Relaxed);
    assert!(total_fuel > 0);
    assert_eq!(stand.fuel.load(Ordering::Relaxed), total_fuel - 1);
    assert!(stand.brew_time.load(Ordering::Relaxed) > 0);
    assert!(stand.get_stack(4).is_empty());

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn idle_stand_refills_blaze_powder_with_restriction_enabled()
-> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(true).await?;
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let idle = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    idle.set_stack(4, ItemStack::new(1, &Item::BLAZE_POWDER));
    idle.tick(&world);
    let total_fuel = idle.total_fuel.load(Ordering::Relaxed);
    assert!(total_fuel > 0);
    assert_eq!(idle.fuel.load(Ordering::Relaxed), total_fuel);
    assert_eq!(idle.brew_time.load(Ordering::Relaxed), 0);
    assert!(idle.get_stack(4).is_empty());

    server.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn unresolved_dynamic_output_does_not_start_denied_brew()
-> Result<(), Box<dyn std::error::Error>> {
    let (_folder, server) = server_with_restriction(true).await?;
    server
        .recipe_manager
        .add_recipe(DynamicRecipe::Brewing(OwnedBrewingRecipe {
            recipe_id: "test:unresolved_brew".to_string(),
            input_item: "minecraft:potion".to_string(),
            input_potion: None,
            reagent: "minecraft:diamond".to_string(),
            output_item: "minecraft:not_a_real_item".to_string(),
            output_potion: None,
        }));
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

    let stand = BrewingStandBlockEntity::new(BlockPos::new(0, 64, 0));
    stand.set_stack(0, potion(&Item::POTION, &Potion::WATER));
    stand.set_stack(3, ItemStack::new(1, &Item::DIAMOND));
    stand.fuel.store(5, Ordering::Relaxed);
    stand.tick(&world);
    assert_eq!(stand.brew_time.load(Ordering::Relaxed), 0);
    assert_eq!(stand.fuel.load(Ordering::Relaxed), 5);
    assert_eq!(
        potion_id(&stand.get_stack(0)),
        Some(i32::from(Potion::WATER.id))
    );

    server.shutdown().await;
    Ok(())
}
