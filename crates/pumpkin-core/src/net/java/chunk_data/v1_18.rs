use super::util::write_compound_nbt;
use crate::antixray::{AntiXray, ChunkPacketInfo, SectionPacketInfo};
use pumpkin_protocol::codec::bit_set::BitSet;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::ser::NetworkWriteExt;
use pumpkin_protocol::ser::WritingError;
use pumpkin_util::math::position::get_local_cord;
use pumpkin_util::version::JavaMinecraftVersion;
use pumpkin_world::chunk::ChunkData;
use pumpkin_world::chunk::format::LightContainer;
use pumpkin_world::chunk::palette::NetworkPalette;
use std::io::Write;

/// Serializes chunk data for Minecraft 1.18+ through 26.2+.
pub fn write_chunk_data(
    chunk: &ChunkData,
    write: impl Write,
    version: &JavaMinecraftVersion,
) -> Result<(), WritingError> {
    write_chunk_data_inner(chunk, write, *version, None).map(|_| ())
}

/// Serializes chunk data with the anti-xray preset states in every obfuscated section's palette,
/// so a later in-place obfuscation pass can reference them without resizing the palette.
pub fn write_chunk_data_with_presets(
    chunk: &ChunkData,
    write: impl Write,
    version: &JavaMinecraftVersion,
    anti_xray: &AntiXray,
) -> Result<ChunkPacketInfo, WritingError> {
    write_chunk_data_inner(chunk, write, *version, Some(anti_xray))
}

#[expect(clippy::too_many_lines)]
fn write_chunk_data_inner(
    chunk: &ChunkData,
    mut write: impl Write,
    version: JavaMinecraftVersion,
    anti_xray: Option<&AntiXray>,
) -> Result<ChunkPacketInfo, WritingError> {
    write.write_i32_be(chunk.x)?;
    write.write_i32_be(chunk.z)?;

    let heightmaps = chunk
        .heightmap
        .lock()
        .map_err(|_| WritingError::Message("heightmap lock poisoned".into()))?;
    if version >= JavaMinecraftVersion::V_1_21_5 {
        write.write_var_int(&VarInt(3))?; // Map size

        let mut write_heightmap = |index: i32, data: &[i64]| -> Result<(), WritingError> {
            write.write_var_int(&VarInt(index))?;
            write.write_var_int(&VarInt(data.len() as i32))?;
            for val in data {
                write.write_i64_be(*val)?;
            }
            Ok(())
        };

        write_heightmap(1, heightmaps.world_surface.as_deref().unwrap_or(&[0; 37]))?;
        write_heightmap(4, heightmaps.motion_blocking.as_deref().unwrap_or(&[0; 37]))?;
        write_heightmap(
            5,
            heightmaps
                .motion_blocking_no_leaves
                .as_deref()
                .unwrap_or(&[0; 37]),
        )?;
    } else {
        let mut comp = pumpkin_nbt::compound::NbtCompound::new();
        if let Some(ref ws) = heightmaps.world_surface {
            comp.put(
                "WORLD_SURFACE",
                pumpkin_nbt::tag::NbtTag::LongArray(ws.to_vec()),
            );
        }
        if let Some(ref mb) = heightmaps.motion_blocking {
            comp.put(
                "MOTION_BLOCKING",
                pumpkin_nbt::tag::NbtTag::LongArray(mb.to_vec()),
            );
        }
        if let Some(ref mbnl) = heightmaps.motion_blocking_no_leaves {
            comp.put(
                "MOTION_BLOCKING_NO_LEAVES",
                pumpkin_nbt::tag::NbtTag::LongArray(mbnl.to_vec()),
            );
        }
        write_compound_nbt(&mut write, &comp, version)?;
    }
    drop(heightmaps);

    let mut packet_info = ChunkPacketInfo::new(chunk.section.count);
    let mut write = CountingWriter {
        inner: write,
        count: 0,
    };
    {
        let mut blocks_and_biomes_buf = Vec::new();
        let block_sections = chunk
            .section
            .block_sections
            .read()
            .map_err(|_| WritingError::Message("block_sections read lock poisoned".into()))?;
        let biome_sections = chunk
            .section
            .biome_sections
            .read()
            .map_err(|_| WritingError::Message("biome_sections read lock poisoned".into()))?;

        let mut zero_bytes_count = 0;

        for (section_index, (block_palette, biome_palette)) in
            block_sections.iter().zip(biome_sections.iter()).enumerate()
        {
            let non_empty_block_count = block_palette.non_air_block_count() as i16;
            blocks_and_biomes_buf.write_i16_be(non_empty_block_count)?;
            if version >= JavaMinecraftVersion::V_26_1 {
                // New in 26.1, fluid count
                let liquid_count = block_palette.liquid_block_count() as i16;
                blocks_and_biomes_buf.write_i16_be(liquid_count)?;
            }

            let section_y = (chunk.section.min_y >> 4) + section_index as i32;
            let presets = anti_xray
                .and_then(|anti_xray| anti_xray.get_preset_block_states(section_y))
                .unwrap_or_default();
            let modify = !presets.is_empty();

            let block_network = if modify {
                let mut unique = Vec::new();
                for &preset in presets {
                    if !unique.contains(&preset) {
                        unique.push(preset);
                    }
                }
                block_palette.convert_network_with_presets(&unique)
            } else {
                block_palette.convert_network()
            };
            blocks_and_biomes_buf.write_u8(block_network.bits_per_entry)?;

            match &block_network.palette {
                NetworkPalette::Single(registry_id) => {
                    blocks_and_biomes_buf.write_var_int(&(*registry_id).into())?;
                }
                NetworkPalette::Indirect(palette) => {
                    blocks_and_biomes_buf.write_var_int(&palette.len().try_into().map_err(
                        |_| {
                            WritingError::Message(format!(
                                "{} is not representable as a VarInt!",
                                palette.len()
                            ))
                        },
                    )?)?;
                    for registry_id in palette {
                        blocks_and_biomes_buf.write_var_int(&(*registry_id).into())?;
                    }
                }
                NetworkPalette::Direct => {}
            }

            // Record where the first packed long starts, after any list length prefix.
            if version <= JavaMinecraftVersion::V_1_21_4 {
                blocks_and_biomes_buf
                    .write_var_int(&(block_network.packed_data.len() as i32).into())?;
            }
            let packed_data_offset = blocks_and_biomes_buf.len();
            for packed in &block_network.packed_data {
                blocks_and_biomes_buf.write_i64_be(*packed)?;
            }

            if anti_xray.is_some() && modify {
                let palette = match &block_network.palette {
                    NetworkPalette::Single(registry_id) => Some(vec![*registry_id]),
                    NetworkPalette::Indirect(palette) => Some(palette.to_vec()),
                    NetworkPalette::Direct => None,
                };
                packet_info.sections[section_index] = Some(SectionPacketInfo {
                    bits_per_entry: block_network.bits_per_entry,
                    palette,
                    packed_data_offset,
                    preset_values: presets.to_vec(),
                    below_top: section_layer(&block_sections, section_index, false),
                    above_bottom: section_layer(&block_sections, section_index, true),
                });
            }

            let biome_network = biome_palette.convert_network();
            blocks_and_biomes_buf.write_u8(biome_network.bits_per_entry)?;

            match biome_network.palette {
                NetworkPalette::Single(registry_id) => {
                    blocks_and_biomes_buf.write_var_int(&registry_id.into())?;
                }
                NetworkPalette::Indirect(palette) => {
                    blocks_and_biomes_buf.write_var_int(&palette.len().try_into().map_err(
                        |_| {
                            WritingError::Message(format!(
                                "{} is not representable as a VarInt!",
                                palette.len()
                            ))
                        },
                    )?)?;
                    for registry_id in palette {
                        blocks_and_biomes_buf.write_var_int(&registry_id.into())?;
                    }
                }
                NetworkPalette::Direct => {}
            }

            if version <= JavaMinecraftVersion::V_1_21_4 {
                blocks_and_biomes_buf.write_list(&biome_network.packed_data, |buf, &packed| {
                    buf.write_i64_be(packed)
                })?;
            } else {
                for packed in &biome_network.packed_data {
                    blocks_and_biomes_buf.write_i64_be(*packed)?;
                }
            }

            if version == JavaMinecraftVersion::V_1_21_5 {
                let block_storage_len = block_network.packed_data.len() as i32;
                let biome_storage_len = biome_network.packed_data.len() as i32;
                zero_bytes_count += VarInt(block_storage_len).written_size()
                    + VarInt(biome_storage_len).written_size();
            }
        }

        drop(block_sections);
        drop(biome_sections);

        if version == JavaMinecraftVersion::V_1_21_5 && zero_bytes_count > 0 {
            blocks_and_biomes_buf.resize(blocks_and_biomes_buf.len() + zero_bytes_count, 0);
        }

        write.write_var_int(&blocks_and_biomes_buf.len().try_into().map_err(|_| {
            WritingError::Message(format!(
                "{} is not representable as a VarInt!",
                blocks_and_biomes_buf.len()
            ))
        })?)?;
        packet_info.sections_offset = write.count;
        write.write_slice(&blocks_and_biomes_buf)?;
    };

    let block_entities = chunk
        .pending_block_entities
        .lock()
        .map_err(|_| WritingError::Message("block_entities lock poisoned".into()))?;
    write.write_var_int(&VarInt(block_entities.len() as i32))?;
    for (pos, nbt) in block_entities.iter() {
        let local_xz = ((get_local_cord(pos.0.x) & 0xF) << 4) | (get_local_cord(pos.0.z) & 0xF);

        write.write_u8(local_xz as u8)?;
        write.write_i16_be(pos.0.y as i16)?;

        let id = nbt.get_string("id").map_or(0, |id_str| {
            let name = id_str.split(':').next_back().unwrap_or(id_str);
            pumpkin_data::block_properties::BLOCK_ENTITY_TYPES
                .iter()
                .position(|&n| n == name)
                .unwrap_or(0)
        });
        write.write_var_int(&VarInt(id as i32))?;

        let mut client_nbt = nbt.clone();
        client_nbt.child_tags.remove("id");
        client_nbt.child_tags.remove("x");
        client_nbt.child_tags.remove("y");
        client_nbt.child_tags.remove("z");
        client_nbt.child_tags.remove("LootTable");
        client_nbt.child_tags.remove("LootTableSeed");
        client_nbt.child_tags.remove("PumpkinCustomData");
        client_nbt.child_tags.remove("BukkitValues");
        write_compound_nbt(&mut write, &client_nbt, version)?;
    }

    {
        // Light masks include sections from -1 (below world) to num_sections (above world)
        // This means we need to account for 2 extra sections in the bitset
        let light_engine = chunk
            .light_engine
            .lock()
            .map_err(|_| WritingError::Message("light_engine lock poisoned".into()))?;
        let num_sections = light_engine.sky_light.len();

        let mut sky_light_empty_mask = 0u64;
        let mut block_light_empty_mask = 0u64;
        let mut sky_light_mask = 0u64;
        let mut block_light_mask = 0u64;

        // Bit 0 represents the section below the world (always empty)
        sky_light_empty_mask |= 1 << 0;
        block_light_empty_mask |= 1 << 0;

        // Bits 1..=num_sections represent the actual world sections
        for section_index in 0..num_sections {
            let bit_index = section_index + 1; // Offset by 1 for the below-world section

            if let LightContainer::Full(_) = &light_engine.sky_light[section_index] {
                sky_light_mask |= 1 << bit_index;
            } else {
                sky_light_empty_mask |= 1 << bit_index;
            }

            if let LightContainer::Full(_) = &light_engine.block_light[section_index] {
                block_light_mask |= 1 << bit_index;
            } else {
                block_light_empty_mask |= 1 << bit_index;
            }
        }

        // Bit num_sections+1 represents the section above the world (always empty)
        sky_light_empty_mask |= 1 << (num_sections + 1);
        block_light_empty_mask |= 1 << (num_sections + 1);

        // Trust edges (1.18 - 1.19.4; removed in 1.20)
        if version < JavaMinecraftVersion::V_1_20 {
            write.write_bool(true)?;
        }

        // Write Sky Light Mask
        BitSet(Box::new([sky_light_mask as i64])).encode_with_version(&mut write, &version)?;
        // Write Block Light Mask
        BitSet(Box::new([block_light_mask as i64])).encode_with_version(&mut write, &version)?;
        // Write Empty Sky Light Mask
        BitSet(Box::new([sky_light_empty_mask as i64]))
            .encode_with_version(&mut write, &version)?;
        // Write Empty Block Light Mask
        BitSet(Box::new([block_light_empty_mask as i64]))
            .encode_with_version(&mut write, &version)?;

        let light_data_size: VarInt = VarInt(LightContainer::ARRAY_SIZE as i32);

        // Write Sky Light arrays
        write.write_var_int(&VarInt(sky_light_mask.count_ones() as i32))?;
        for section_index in 0..num_sections {
            if let LightContainer::Full(data) = &light_engine.sky_light[section_index] {
                write.write_var_int(&light_data_size)?;
                write.write_slice(data.as_ref())?;
            }
        }

        // Write Block Light arrays
        write.write_var_int(&VarInt(block_light_mask.count_ones() as i32))?;
        for section_index in 0..num_sections {
            if let LightContainer::Full(data) = &light_engine.block_light[section_index] {
                write.write_var_int(&light_data_size)?;
                write.write_slice(data.as_ref())?;
            }
        }
    }

    Ok(packet_info)
}

/// Counts bytes written so section offsets can be rebased onto the packet payload.
struct CountingWriter<W> {
    inner: W,
    count: usize,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.count += written;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// One horizontal boundary layer of a section, used for edge visibility.
fn section_layer(
    sections: &[pumpkin_world::chunk::palette::BlockPalette],
    section_index: usize,
    upper_of_below: bool,
) -> Option<[u16; 256]> {
    let section = if upper_of_below {
        sections.get(section_index.checked_add(1)?)?
    } else {
        sections.get(section_index.checked_sub(1)?)?
    };
    let y = if upper_of_below { 0 } else { 15 };
    let mut layer = [0u16; 256];
    for z in 0..16 {
        for x in 0..16 {
            layer[z * 16 + x] = section.get(x, y, z).as_u16();
        }
    }
    Some(layer)
}
