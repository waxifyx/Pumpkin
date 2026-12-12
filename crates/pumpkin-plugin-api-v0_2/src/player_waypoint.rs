//! Sending one Java tracked-waypoint packet with queue reporting.
//!
//! [`try_send_waypoint`] is the waypoint-specific send for guests that need to know whether the
//! host queued the packet. [`crate::JavaPlayer::send_packet`] discards that result, so a dropped
//! waypoint is indistinguishable from a queued one there. The call is async and must be awaited.
//!
//! `true` means the host accepted the packet into that connection's outbound queue after its
//! normal translation and `PacketSentEvent` processing. The accepted packet is the translated,
//! event-processed form, so a handler may replace or cancel it; `true` does not mean the exact
//! bytes encoded here were queued. It does not mean delivery either: the writer can still fail,
//! and a connection close or process stop before the flush loses the bytes. There is no retry or
//! acknowledgement. `false` means the packet was not queued, either because the player is not
//! Java, encoding failed, a `PacketSentEvent` handler cancelled it, the connection is closed, or
//! the outbound buffer is full.
//!
//! This sends exactly the supplied waypoint. It never tracks, updates, or removes a player
//! waypoint on its own.

pub use crate::java_packets::CWaypoint;
pub use crate::wit::pumpkin::plugin::player_waypoint::try_send_waypoint;
