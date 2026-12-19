//! A room's messages, as rows ready to draw that stay current.

/// The rows, and how days and runs are worked out.
mod rows;

pub use rows::{
    Date, Emote, EventId, Message, MessageContent, Notice, RowKey, RunPlace, Sender, Text, TimelineRow, Timestamp,
    Unknown,
};
