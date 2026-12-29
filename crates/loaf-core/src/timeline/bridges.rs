//! The bridges in a room, and which of its people they bring in from
//! another chat network.

use serde::Deserialize;

use super::rows::Network;
use crate::session::UserId;

/// The state event types that declare a bridge.
const BRIDGE_TYPES: [&str; 2] = ["m.bridge", "uk.half-shot.bridge"];

/// A bridge state event, as far as Loaf reads it.
#[derive(Deserialize)]
struct BridgeEvent {
    /// Its type.
    #[serde(rename = "type")]
    kind: String,
    /// What it declares.
    content: BridgeContent,
}

/// What a bridge state event declares.
#[derive(Deserialize)]
struct BridgeContent {
    /// The bridge's own account.
    bridgebot: UserId,
    /// The network it bridges to.
    protocol: Protocol,
}

/// The network a bridge bridges to.
#[derive(Deserialize)]
struct Protocol {
    /// Its id, such as `discord`.
    id: String,
}

/// The bridges a room's state names.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Bridges(Vec<(UserId, Network)>);

impl Bridges {
    /// The bridges a room's state `events` declare, each given as its
    /// JSON. Only `m.bridge` and `uk.half-shot.bridge` events that name a
    /// bridge bot and a network Loaf knows declare one.
    pub(crate) fn from_events<'event>(events: impl IntoIterator<Item = &'event str>) -> Self {
        Self(
            events
                .into_iter()
                .filter_map(|event| serde_json::from_str::<BridgeEvent>(event).ok())
                .filter(|event| BRIDGE_TYPES.contains(&event.kind.as_str()))
                .filter_map(|event| {
                    let network = match event.content.protocol.id.as_str() {
                        "discord" => Network::Discord,
                        _ => return None,
                    };
                    Some((event.content.bridgebot, network))
                })
                .collect(),
        )
    }

    /// The network `sender` was brought in from, when a bridge here
    /// brought them.
    pub(crate) fn network_of(&self, sender: &UserId) -> Option<Network> {
        self.0
            .iter()
            .find(|(bot, _)| sender == bot || in_namespace(sender, bot))
            .map(|(_, network)| *network)
    }
}

/// Whether `sender` is in `bot`'s namespace: on its server, named with the
/// part of its name up to its last `_`, as OOYE's `_ooye_bot` names its
/// people `_ooye_…`.
fn in_namespace(sender: &UserId, bot: &UserId) -> bool {
    let bot_name = bot.local_part();
    let Some(cut) = bot_name.rfind('_') else {
        return false;
    };
    let prefix = bot_name.get(..=cut).unwrap_or_default();
    sender.server_name() == bot.server_name()
        && sender.local_part().len() > prefix.len()
        && sender.local_part().starts_with(prefix)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A bridge state event naming `bot` on `protocol`.
    fn bridge(bot: &str, protocol: &str) -> String {
        format!(
            r#"{{"type":"uk.half-shot.bridge","state_key":"x","content":{{"bridgebot":"{bot}","protocol":{{"id":"{protocol}","displayname":"X"}}}}}}"#
        )
    }

    /// The network of `sender` under `events`.
    fn network(events: &[String], sender: &str) -> Option<Network> {
        Bridges::from_events(events.iter().map(String::as_str)).network_of(&UserId::try_from(sender).unwrap())
    }

    /// OOYE's bridge: its bot is `@_ooye_bot:loaf.moe`.
    fn ooye() -> Vec<String> {
        vec![bridge("@_ooye_bot:loaf.moe", "discord")]
    }

    #[test]
    fn the_bridge_bot_is_from_its_network() {
        assert_eq!(network(&ooye(), "@_ooye_bot:loaf.moe"), Some(Network::Discord));
    }

    #[test]
    fn someone_named_in_the_bots_namespace_is_from_its_network() {
        assert_eq!(network(&ooye(), "@_ooye_mika:loaf.moe"), Some(Network::Discord));
    }

    #[test]
    fn someone_outside_the_bots_namespace_isnt() {
        assert_eq!(network(&ooye(), "@mika:loaf.moe"), None);
    }

    #[test]
    fn the_namespace_on_another_server_isnt() {
        assert_eq!(network(&ooye(), "@_ooye_mika:elsewhere.example"), None);
    }

    #[test]
    fn a_bridge_to_a_network_loaf_doesnt_know_marks_no_one() {
        let telegram = vec![bridge("@_tg_bot:loaf.moe", "telegram")];
        assert_eq!(network(&telegram, "@_tg_bot:loaf.moe"), None);
    }

    #[test]
    fn a_bot_with_no_namespace_in_its_name_is_alone_in_it() {
        let mautrix = vec![bridge("@discordbot:loaf.moe", "discord")];
        assert_eq!(network(&mautrix, "@discordbot:loaf.moe"), Some(Network::Discord));
        assert_eq!(network(&mautrix, "@discord_123:loaf.moe"), None);
    }

    #[test]
    fn a_state_event_of_another_type_marks_no_one() {
        let topic = vec![bridge("@_ooye_bot:loaf.moe", "discord").replace("uk.half-shot.bridge", "m.room.topic")];
        assert_eq!(network(&topic, "@_ooye_mika:loaf.moe"), None);
    }

    #[test]
    fn a_bridge_declared_as_m_bridge_counts_too() {
        let bridge = vec![bridge("@_ooye_bot:loaf.moe", "discord").replace("uk.half-shot.bridge", "m.bridge")];
        assert_eq!(network(&bridge, "@_ooye_mika:loaf.moe"), Some(Network::Discord));
    }

    #[test]
    fn an_ended_bridge_marks_no_one() {
        let ended = vec![r#"{"type":"uk.half-shot.bridge","state_key":"x","content":{}}"#.to_owned()];
        assert_eq!(network(&ended, "@_ooye_mika:loaf.moe"), None);
    }

    #[test]
    fn a_bridge_event_that_doesnt_parse_marks_no_one() {
        let broken = vec![bridge("not a user", "discord"), "not json".to_owned()];
        assert_eq!(network(&broken, "@_ooye_mika:loaf.moe"), None);
    }
}
