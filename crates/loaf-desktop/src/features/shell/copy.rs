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
