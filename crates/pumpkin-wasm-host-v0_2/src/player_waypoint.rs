//! Waypoint-specific Java send that reports whether the packet was queued.
//!
//! A guest passes one tracked-waypoint packet and gets the result of the connection's actual
//! enqueue attempt. True means the host accepted the packet into the outbound queue after its
//! normal translation and `PacketSentEvent` processing, not that the client received it. That
//! accepted packet is the translated, event-processed form, so a handler may replace or cancel it.
//! False means it was not queued: the player is not Java, encoding failed, a handler cancelled it,
//! the connection is closed, or the outbound buffer is full.
//!
//! The import is async and performs the enqueue on the blocking pool inside the guest's active
//! context, so `PacketSentEvent` callbacks can reenter the guest instead of borrowing the store
//! for a synchronous host call.

use pumpkin_protocol::java::client::play::{
    CWaypoint as ProtocolWaypoint, TrackedWaypoint, WaypointIcon, WaypointOperation, WaypointTarget,
};
use pumpkin_util::version::JavaMinecraftVersion;
use wasmtime::component::{Accessor, HasSelf, Resource};

use crate::{
    AccessorExt, PluginHostState,
    pumpkin::plugin::{
        java_packets::{CWaypoint, WaypointOperation as WitOperation, WaypointTarget as WitTarget},
        player::JavaPlayer as WitJavaPlayer,
        player_waypoint::{Host, HostWithStore},
    },
    run_blocking,
};

impl Host for PluginHostState {}

impl HostWithStore<PluginHostState> for HasSelf<PluginHostState> {
    async fn try_send_waypoint(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<WitJavaPlayer>,
        waypoint: CWaypoint,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        if player.client.java().is_none() {
            return Ok(false);
        }
        let Some(bytes) =
            serialize_waypoint_packet(&waypoint, pumpkin_data::packet::CURRENT_MC_VERSION)
        else {
            return Ok(false);
        };
        run_blocking(accessor, move || {
            player
                .client
                .java()
                .is_some_and(|client| client.try_enqueue_packet_data(bytes))
        })
        .await
    }
}

/// Serializes a `CWaypoint` with the existing protocol `CWaypoint` encoder.
///
/// The generated `serialize_java_packet` has no arm for this packet because the packet-mapping
/// generator cannot express its nested helper types, so this hand-written fallback covers only
/// `CWaypoint`.
pub(crate) fn serialize_waypoint_packet(
    data: &CWaypoint,
    version: JavaMinecraftVersion,
) -> Option<bytes::Bytes> {
    let operation = match data.operation {
        WitOperation::Track => WaypointOperation::Track,
        WitOperation::Untrack => WaypointOperation::Untrack,
        WitOperation::Update => WaypointOperation::Update,
    };
    let identifier =
        uuid::Uuid::from_u64_pair(data.waypoint.identifier.high, data.waypoint.identifier.low);
    let icon = data.waypoint.icon.as_ref().map(|icon| WaypointIcon {
        style: icon.style.as_deref(),
        color: icon.color,
    });
    let target = match &data.waypoint.target {
        WitTarget::Position(pos) => WaypointTarget::Position(
            pumpkin_util::math::position::BlockPos::new(pos.0, pos.1, pos.2),
        ),
        WitTarget::Chunk(chunk) => WaypointTarget::Chunk {
            x: chunk.x,
            z: chunk.z,
        },
        WitTarget::Azimuth(angle) => WaypointTarget::Azimuth(*angle),
        WitTarget::Empty => WaypointTarget::Empty,
    };
    let waypoint = TrackedWaypoint {
        identifier,
        icon,
        target,
    };
    let protocol_packet = ProtocolWaypoint {
        operation,
        waypoint,
    };
    let mut buf = Vec::new();
    if let Err(error) = pumpkin_core::net::java::JavaClient::write_packet_for_version(
        &protocol_packet,
        version,
        &mut buf,
    ) {
        tracing::warn!(?error, "Could not encode plugin waypoint packet");
        return None;
    }
    Some(buf.into())
}
