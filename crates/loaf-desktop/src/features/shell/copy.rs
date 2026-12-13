//! What the app says around its lists. Labels are lowercase; sentences
//! are capitalised and punctuated. The can't-reach banner says what the
//! first-sync page's does.

/// The column's heading on Home.
pub const HOME: &str = "home";
/// Home's section of direct messages.
pub const DIRECT_MESSAGES: &str = "Direct messages";
/// Home's section of named rooms.
pub const ROOMS: &str = "Rooms";
/// A direct room with no name of its own, under its person.
pub const DIRECT_MESSAGE: &str = "direct message";
/// The content while a space is open.
pub const PICK_A_CHANNEL: &str = "Pick a channel.";
/// The content while Home is open.
pub const PICK_A_CONVERSATION: &str = "Pick a conversation.";

/// What the disabled plus on the channel `name` says.
#[must_use]
pub fn join_unavailable(name: &str) -> String {
    format!("Join {name} (not available yet)")
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_labels_read_as_the_wires_do() {
        assert_eq!(HOME, "home");
        assert_eq!(DIRECT_MESSAGES, "Direct messages");
        assert_eq!(ROOMS, "Rooms");
        assert_eq!(DIRECT_MESSAGE, "direct message");
        assert_eq!(PICK_A_CHANNEL, "Pick a channel.");
        assert_eq!(PICK_A_CONVERSATION, "Pick a conversation.");
    }

    #[test]
    fn the_join_plus_names_its_channel() {
        assert_eq!(join_unavailable("infra"), "Join infra (not available yet)");
    }
}
