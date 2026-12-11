use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use pumpkin_data::attributes::Attributes;
use pumpkin_data::damage::DamageType;
use pumpkin_data::entity::EntityType;
use pumpkin_data::sound::Sound;
use pumpkin_data::tag::{self, Taggable};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_util::Difficulty;
use pumpkin_util::math::boundingbox::EntityDimensions;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;

use crate::entity::ai::behavior::hunting::{self, Hunt};
use crate::entity::ai::target_match::TargetMatch;
use crate::entity::custom_sound::CustomSound;
use crate::entity::mob::spawn::SpawnRuleLevel;
use crate::entity::{
    Entity, EntityBase,
    ai::goal::Goal,
    mob::{
        Mob, MobEntity,
        cube_mob::{
            CubeMob, CubeMobData, CubeMobFloatGoal, CubeMobKeepOnJumpingGoal, CubeMobMoveControl,
            CubeMobRandomDirectionGoal,
        },
        spawn::EntitySpawnReason,
    },
};
use crate::world::World;
use pumpkin_util::random::RandomImpl;
use rand::RngExt;

const PASSENGER_SINK_PER_SIZE: f64 = 0.015_625;
const CORE_LOGICAL_SIZE: i32 = 1;

/// Empty space this primitive adds outside every face of a core hitbox, in blocks.
pub const CORE_FACE_CLEARANCE: f32 = 0.01;

const SLIME_HUNTS: &[Hunt] = &[
    Hunt::new(1, TargetMatch::Type(&EntityType::PLAYER), true)
        .matching(hunting::within_four_blocks_height),
    Hunt::new(3, TargetMatch::Type(&EntityType::IRON_GOLEM), true),
];

/// Damage core hitboxes accept through the normal living-entity damage pipeline:
/// player melee, mob melee, and projectiles. Everything else is refused before health
/// is touched. Refusing only skips the damage application, not the caller's own effects
/// such as fall distance, fire ticks or block collision callbacks.
fn accepts_core_damage(damage_type: DamageType) -> bool {
    damage_type.has_tag(&tag::DamageType::MINECRAFT_IS_PLAYER_ATTACK)
        || damage_type.has_tag(&tag::DamageType::MINECRAFT_IS_PROJECTILE)
        || damage_type == DamageType::MOB_ATTACK
        || damage_type == DamageType::MOB_ATTACK_NO_AGGRO
        || damage_type == DamageType::STING
        || damage_type == DamageType::SPIT
        || damage_type == DamageType::FIREWORKS
}

pub struct SlimeEntity {
    entity: Arc<MobEntity>,
    cube: CubeMobData,
    has_split: AtomicBool,
    core: bool,
}

impl SlimeEntity {
    fn construct(entity: Entity, core: bool) -> Arc<Self> {
        Arc::new(Self {
            entity: Arc::new(MobEntity::new(entity)),
            cube: CubeMobData::default(),
            has_split: AtomicBool::new(false),
            core,
        })
    }

    pub fn new(entity: Entity) -> Arc<Self> {
        let mob_arc = Self::construct(entity, false);
        let weak = {
            let cube: Arc<dyn CubeMob> = mob_arc.clone();
            Arc::downgrade(&cube)
        };

        {
            let mut move_control = mob_arc
                .entity
                .move_control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *move_control = Box::new(CubeMobMoveControl::new(weak.clone()));

            let goal_selector = &mob_arc.entity.goals_selector;
            let target_selector = &mob_arc.entity.target_selector;

            goal_selector.add_goal(1, Box::new(CubeMobFloatGoal::new(weak.clone())));
            goal_selector.add_goal(2, Box::new(SlimeAttackGoal::new(Arc::downgrade(&mob_arc))));
            goal_selector.add_goal(3, Box::new(CubeMobRandomDirectionGoal::new(weak.clone())));
            goal_selector.add_goal(5, Box::new(CubeMobKeepOnJumpingGoal::new(weak)));

            hunting::apply(target_selector, &mob_arc.entity, SLIME_HUNTS);
        };

        mob_arc.randomize_size();

        mob_arc
    }

    /// Full edge length of a cubic core hitbox for a core of `core_edge`, with
    /// [`CORE_FACE_CLEARANCE`] outside every face.
    #[must_use]
    pub const fn core_hitbox_width(core_edge: f32) -> f32 {
        core_edge + 2.0 * CORE_FACE_CLEARANCE
    }

    /// Builds an inert, invisible core slime whose cubic hitbox is centered on `center`.
    ///
    /// `width` is the full edge length of the hitbox on all three axes, not the slime's
    /// logical size, which stays pinned to 1. The scale attribute carries the size
    /// (`width / 0.52`), so the hitbox is `width` wide and tall and `get_size()` returns 1.
    /// Returns `None` when `width` is not finite or falls outside the scale attribute's
    /// range (`0.0325..=8.32`). The entity is not spawned; call [`Self::spawn_core`].
    pub fn new_core_at_center(
        world: Arc<World>,
        center: Vector3<f64>,
        width: f32,
    ) -> Option<Arc<Self>> {
        let (scale, width) = Self::core_scale(width)?;
        Some(Self::new_core(
            world,
            Vector3::new(center.x, center.y - f64::from(width) / 2.0, center.z),
            scale,
        ))
    }

    /// Builds an inert, invisible core slime whose cubic hitbox bottom-center is `bottom`.
    ///
    /// `width` has the same contract as [`Self::new_core_at_center`].
    pub fn new_core_at_bottom(
        world: Arc<World>,
        bottom: Vector3<f64>,
        width: f32,
    ) -> Option<Arc<Self>> {
        let (scale, _) = Self::core_scale(width)?;
        Some(Self::new_core(world, bottom, scale))
    }

    /// Returns the scale and the resulting hitbox width, or `None` outside the
    /// scale attribute's bounds.
    fn core_scale(width: f32) -> Option<(f32, f32)> {
        if !width.is_finite() {
            return None;
        }
        let base_width = EntityType::SLIME.dimension[0];
        let scale = width / base_width;
        let min = Attributes::SCALE.min_value as f32;
        let max = Attributes::SCALE.max_value as f32;
        (min..=max)
            .contains(&scale)
            .then_some((scale, base_width * scale))
    }

    fn new_core(world: Arc<World>, bottom: Vector3<f64>, scale: f32) -> Arc<Self> {
        let entity = Entity::new(world, bottom, &EntityType::SLIME);
        let slime = Self::construct(entity, true);
        slime.set_size(CORE_LOGICAL_SIZE, true);
        slime
            .entity
            .living_entity
            .set_attribute_base(&Attributes::SCALE, f64::from(scale));
        slime.entity.living_entity.entity.scale.store(scale);
        slime.entity.living_entity.entity.refresh_dimensions();
        slime.entity.set_no_ai(true);
        slime.entity.set_persistence_required();
        slime.entity.living_entity.entity.set_invisible(true);
        slime.entity.living_entity.entity.set_silent(true);
        slime
    }

    /// Adds this core slime to its stored world as a live, unsaved hitbox.
    ///
    /// `spawn_entity_non_save` skips only the immediate chunk write; the save path also
    /// skips core slimes, which is what keeps them out of chunk data. This runs the data
    /// tracker setup that `spawn_entity_non_save` omits. The core is marked
    /// persistence-required, and the world tick exempts it from a Peaceful sweep. Java
    /// scale sync happens when the entity tracker pairs a client, so the spawn does not
    /// need to broadcast it.
    pub fn spawn_core(self: &Arc<Self>) {
        let world = self.entity.living_entity.entity.world.load_full();
        let entity: Arc<dyn EntityBase> = self.clone();
        entity.init_data_tracker();
        world.spawn_entity_non_save(entity);
    }

    /// Whether this is a disposable core hitbox rather than an ordinary slime.
    #[must_use]
    pub const fn is_core(&self) -> bool {
        self.core
    }

    pub fn randomize_size(&self) {
        let mut size_scale = rand::random_range(0..3);
        if size_scale < 2 && rand::random_range(0.0..1.0) < 0.5 {
            size_scale += 1;
        }
        let size = 1 << size_scale;
        self.set_size(size, true);
    }

    pub fn set_size(&self, size: i32, update_health: bool) {
        let actual_size = size.clamp(1, 127);
        let entity = &self.entity.living_entity.entity;
        entity.data.store(actual_size, Ordering::Relaxed);

        // Update attributes
        {
            let mut attributes = self
                .entity
                .living_entity
                .attributes
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(health) = attributes.get_mut(&Attributes::MAX_HEALTH.id) {
                health.base_value = (actual_size * actual_size) as f64;
                health.dirty.store(true, Ordering::Relaxed);
            }
            if let Some(speed) = attributes.get_mut(&Attributes::MOVEMENT_SPEED.id) {
                speed.base_value = (0.2 + 0.1 * actual_size as f32) as f64;
                speed.dirty.store(true, Ordering::Relaxed);
            }
            if let Some(damage) = attributes.get_mut(&Attributes::ATTACK_DAMAGE.id) {
                damage.base_value = actual_size as f64;
                damage.dirty.store(true, Ordering::Relaxed);
            }
        }

        if update_health {
            let max_health = self
                .entity
                .living_entity
                .get_attribute_value(&Attributes::MAX_HEALTH) as f32;
            self.entity.living_entity.health.store(max_health);
        }

        // Refresh dimensions
        let scaled_dimensions = EntityDimensions {
            width: entity.entity_type.dimension[0] * actual_size as f32,
            height: entity.entity_type.dimension[1] * actual_size as f32,
            eye_height: entity.entity_type.eye_height * actual_size as f32,
        };
        entity.set_default_dimensions(scaled_dimensions);

        entity.set_synced_data(pumpkin_data::tracked_data::slime::ID_SIZE, actual_size);
        if let Some(meta) = self.mob_metadata() {
            entity.send_bedrock_actor_data(&meta.to_bedrock_actor_data());
        }
    }

    /// Vanilla `AbstractCubeMob.dealDamage`: touching isn't enough, the player must be in
    /// melee range and in sight. Sight is checked fresh, not through the sensing cache, which
    /// `NoAI` cubes never clear.
    pub fn deal_damage(&self, player: &crate::entity::player::Player) {
        if self.entity.is_in_attack_range(player)
            && self.get_entity().has_line_of_sight(player.get_entity())
            && self.entity.try_attack(self, player)
        {
            self.on_attack(player);
        }
    }

    pub fn get_size(&self) -> i32 {
        CubeMob::get_size(self)
    }

    pub fn is_tiny(&self) -> bool {
        CubeMob::is_tiny(self)
    }

    pub fn check_slime_spawn_rules(
        entity_type: &'static EntityType,
        world: &dyn SpawnRuleLevel,
        pos: &BlockPos,
        reason: EntitySpawnReason,
    ) -> bool {
        if world.world().level_info.load().difficulty == Difficulty::Peaceful {
            return false;
        }
        if reason.is_spawner() {
            return MobEntity::check_mob_spawn_rules(entity_type, world, pos, reason);
        }

        // Swamp/Surface Spawning
        // TODO: fix
        // let biome = world.get_biome(pos);
        // if biome.has_tag(&pumpkin_data::tag::WorldgenBiome::MINECRAFT_ALLOWS_SURFACE_SLIME_SPAWNS)
        //     && pos.0.y > 50
        //     && pos.0.y < 70
        // {
        //     let time = world.level_time.lock().await.time_of_day;
        //     let moon_phase = (time / 24000) % 8;
        //     let surface_slime_spawn_chance = Self::get_spawn_chance(moon_phase);
        //     let mut rng = rand::rng();
        //     if rng.random::<f32>() < surface_slime_spawn_chance
        //         && world.get_max_local_raw_brightness(pos) <= rng.random_range(0..8)
        //     {
        //         return true;
        //     }
        // }

        // Slime Chunk Spawning
        let chunk_pos = pos.chunk_position();
        let world_seed = world.world().level.seed.0;
        let slime_seed = pumpkin_util::random::seed_slime_chunk(
            chunk_pos.x,
            chunk_pos.y,
            world_seed,
            987_234_911,
        );
        let mut slime_rand = pumpkin_util::random::legacy_rand::LegacyRand::from_seed(slime_seed);

        let mut rng = rand::rng();
        if rng.random_range(0..10) == 0 && slime_rand.next_bounded_i32(10) == 0 && pos.0.y < 40 {
            return MobEntity::check_mob_spawn_rules(entity_type, world, pos, reason);
        }

        false
    }

    // const fn get_spawn_chance(moon_phase: i64) -> f32 {
    //     match moon_phase {
    //         0 => 1.0,
    //         1 | 7 => 0.75,
    //         2 | 6 => 0.5,
    //         3 | 5 => 0.25,
    //         _ => 0.0,
    //     }
    // }
}

impl CubeMob for SlimeEntity {
    fn cube_data(&self) -> &CubeMobData {
        &self.cube
    }

    fn get_jump_sound(&self) -> Sound {
        if self.is_tiny() {
            Sound::EntitySlimeJumpSmall
        } else {
            Sound::EntitySlimeJump
        }
    }

    fn get_squish_sound(&self) -> Sound {
        if self.is_tiny() {
            Sound::EntitySlimeSquishSmall
        } else {
            Sound::EntitySlimeSquish
        }
    }
}

impl CustomSound for SlimeEntity {
    fn death_sound(&self) -> Option<Sound> {
        let size = self.get_size();
        Some(if size == 1 {
            Sound::EntitySlimeDeathSmall
        } else {
            Sound::EntitySlimeDeath
        })
    }
    fn hurt_sound(&self) -> Option<Sound> {
        let size = self.get_size();
        Some(if size == 1 {
            Sound::EntitySlimeHurtSmall
        } else {
            Sound::EntitySlimeHurt
        })
    }
}

impl Mob for SlimeEntity {
    fn is_monster_class(&self) -> bool {
        false
    }

    fn xp_reward(&self) -> u32 {
        if self.core {
            0
        } else {
            u32::try_from(self.get_size()).unwrap_or(0)
        }
    }

    fn should_drop_loot(&self) -> bool {
        // Slimes are not monster-class, so the default gate is the living-entity one.
        !self.core && self.entity.living_entity.should_drop_loot()
    }

    fn as_custom_sound(&self) -> Option<&dyn crate::entity::custom_sound::CustomSound> {
        Some(self)
    }

    fn mob_write_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_int("Size", self.get_size() - 1);
        nbt.put_bool(
            "wasOnGround",
            self.cube.was_on_ground.load(Ordering::Relaxed),
        );
    }

    fn mob_read_nbt(&self, nbt: &NbtCompound) {
        self.set_size(nbt.get_int("Size").unwrap_or(0) + 1, false);
        self.cube.was_on_ground.store(
            nbt.get_bool("wasOnGround").unwrap_or(false),
            Ordering::Relaxed,
        );
    }

    fn get_mob_entity(&self) -> &MobEntity {
        &self.entity
    }

    fn mob_passenger_attachment_point(
        &self,
        _passenger: &dyn EntityBase,
        _index: usize,
    ) -> Option<Vector3<f64>> {
        let living = &self.entity.living_entity;
        let scale = living.get_attribute_value(&Attributes::SCALE);
        Some(Vector3::new(
            0.0,
            f64::from(living.entity.height())
                - PASSENGER_SINK_PER_SIZE * f64::from(self.get_size()) * scale,
            0.0,
        ))
    }

    fn mob_metadata(&self) -> Option<crate::entity::mob::MobMetadata> {
        let metadata = crate::entity::mob::MobMetadata::new().slime_size(self.get_size());
        Some(if self.core {
            metadata.no_ai(true)
        } else {
            metadata
        })
    }

    fn mob_tick(&self, _caller: &dyn EntityBase) {
        // Core hitboxes are embedded in their structure and never move, so skip the
        // squish/jump sound tick that would otherwise bypass the silent flag.
        if !self.core {
            crate::entity::mob::cube_mob::tick_cube_mob(self);
        }
    }

    fn mob_hurt_server(
        &self,
        _amount: f32,
        damage_type: DamageType,
        _position: Option<Vector3<f64>>,
        _source: Option<&dyn EntityBase>,
        _cause: Option<&dyn EntityBase>,
    ) -> Option<bool> {
        // The hitbox overlaps the solid core blocks, so suffocation would destroy it
        // immediately. Refuse every non-attack type; accepted hits still run through
        // LivingEntity::damage_with_context and its plugin events.
        (self.core && !accepts_core_damage(damage_type)).then_some(false)
    }

    fn mob_receives_player_touch(&self) -> bool {
        !self.core
    }

    fn mob_player_collision(&self, player: &Arc<crate::entity::player::Player>) {
        if !self.core && !self.is_tiny() {
            self.deal_damage(player);
        }
    }

    fn mob_is_pushable(&self) -> bool {
        !self.core
            && self
                .get_mob_entity()
                .living_entity
                .can_be_pushed(Mob::on_climbable(self))
    }

    fn pushes_entities(&self) -> bool {
        !self.core
    }

    fn post_tick(&self) {
        if self.core {
            return;
        }
        if self.entity.living_entity.dead.load(Ordering::Relaxed)
            && self.get_size() > 1
            && self
                .has_split
                .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let size = self.get_size();
            let world = self.entity.living_entity.entity.world.load();
            let pos = self.entity.living_entity.entity.pos.load();
            let half_size = size / 2;
            let count = 2 + rand::random_range(0..3);

            let width = self
                .entity
                .living_entity
                .entity
                .entity_dimension
                .load()
                .width;
            let xz_offset = width / 4.0;

            for i in 0..count {
                let xd = ((i % 2) as f32 - 0.5) * xz_offset;
                let zd = ((i / 2) as f32 - 0.5) * xz_offset;

                let new_pos = pumpkin_util::math::vector3::Vector3::new(
                    pos.x + xd as f64,
                    pos.y + 0.5,
                    pos.z + zd as f64,
                );
                let new_entity = Entity::new(
                    world.clone(),
                    new_pos,
                    self.entity.living_entity.entity.entity_type,
                );
                let slime_like = Self::new(new_entity);
                slime_like.set_size(half_size, true);
                slime_like
                    .entity
                    .living_entity
                    .entity
                    .yaw
                    .store(rand::random_range(0.0..360.0));
                world.spawn_entity_non_save(slime_like as Arc<dyn EntityBase>);
            }
        }
    }
}

pub struct SlimeAttackGoal {
    slime: Weak<SlimeEntity>,
    grow_tired_timer: i32,
}

impl SlimeAttackGoal {
    #[must_use]
    pub const fn new(slime: Weak<SlimeEntity>) -> Self {
        Self {
            slime,
            grow_tired_timer: 0,
        }
    }
}

impl Goal for SlimeAttackGoal {
    fn can_start(&mut self, mob: &dyn Mob) -> bool {
        mob.get_mob_entity().get_target().is_some()
    }

    fn start(&mut self, _mob: &dyn Mob) {
        self.grow_tired_timer = 300;
    }

    fn should_continue(&mut self, mob: &dyn Mob) -> bool {
        mob.get_mob_entity().get_target().is_some() && self.grow_tired_timer > 0
    }

    fn tick(&mut self, _mob: &dyn Mob) {
        let Some(slime) = self.slime.upgrade() else {
            return;
        };
        self.grow_tired_timer -= 1;
        if let Some(target) = slime.entity.get_target() {
            let pos = target.get_entity().pos.load();
            let my_pos = slime.entity.living_entity.entity.pos.load();
            let dx = pos.x - my_pos.x;
            let dz = pos.z - my_pos.z;
            let yaw = dx.atan2(dz).to_degrees() as f32;
            slime.cube_data().target_yaw.store(yaw);
        }
        slime
            .cube_data()
            .is_aggressive
            .store(true, Ordering::Relaxed);
    }

    fn should_run_every_tick(&self) -> bool {
        true
    }

    fn controls(&self) -> crate::entity::ai::goal::Controls {
        crate::entity::ai::goal::Controls::LOOK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support::world;

    #[tokio::test]
    async fn zero_speed_requests_are_consumed_as_movement_operations()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = world(&folder);
        let slime = SlimeEntity::new(Entity::new(
            world.clone(),
            Vector3::new(0.0, 64.0, 0.0),
            &EntityType::SLIME,
        ));
        let living = &slime.entity.living_entity;
        living.entity.on_ground.store(true, Ordering::Relaxed);
        slime.cube.jump_delay.store(10, Ordering::Relaxed);
        slime.entity.set_speed(0.5);
        let (speed, delay, pending) = {
            let mut control = slime
                .entity
                .move_control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.set_wanted_position(0.0, 64.0, 8.0, 0.0);
            control.tick(&*slime);
            (
                living.get_speed(),
                slime.cube.jump_delay.load(Ordering::Relaxed),
                control.has_wanted(),
            )
        };
        slime.entity.set_speed(0.5);
        let waiting_speed = {
            let mut control = slime
                .entity
                .move_control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            control.tick(&*slime);
            living.get_speed()
        };
        world.level.shutdown().await;
        assert_eq!((speed, delay, pending), (0.0, 9, false));
        assert_eq!(waiting_speed, 0.5);
        assert_eq!(living.movement_input.load().z, 0.0);
        Ok(())
    }
}
