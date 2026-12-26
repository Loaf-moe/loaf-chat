//! The room a row of the column opens, as its row lists it.

use gpui::SharedString;
use loaf_core::rooms::RoomId;

use crate::messages;
use crate::ui::list_row::Lead;
use crate::ui::row_list::RowSpec;

/// What kind of room is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomKind {
    /// A channel, named with its hash.
    Channel,
    /// A conversation with a person or a group.
    Conversation,
}

/// A room as the column lists it.
pub struct Room {
    /// The room.
    id: RoomId,
    /// A channel or a conversation.
    kind: RoomKind,
    /// The name its row shows.
    name: SharedString,
    /// What leads its row: a channel's hash, a person's avatar.
    lead: Lead,
}

impl Room {
    /// The room `id`, of `kind`, as `row` lists it.
    pub fn new(id: RoomId, kind: RoomKind, row: &RowSpec) -> Self {
        Self {
            id,
            kind,
            name: row.name().clone(),
            lead: row.leading().clone(),
        }
    }

    /// The room.
    pub const fn id(&self) -> &RoomId {
        &self.id
    }

    /// The name its row shows.
    pub const fn name(&self) -> &SharedString {
        &self.name
    }

    /// What leads its row.
    pub const fn lead(&self) -> &Lead {
        &self.lead
    }

    /// Lists the room under `name` led by `lead`, as its row now does.
    pub fn show_as(&mut self, name: SharedString, lead: Lead) {
        self.name = name;
        self.lead = lead;
    }

    /// What an empty message box reads in this room.
    pub fn placeholder(&self) -> String {
        match self.kind {
            RoomKind::Channel => messages::channel_placeholder(&self.name),
            RoomKind::Conversation => messages::conversation_placeholder(&self.name),
        }
    }
}
