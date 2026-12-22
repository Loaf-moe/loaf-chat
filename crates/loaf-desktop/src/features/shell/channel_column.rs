//! The channel column: the open space's name over its rows, or Home's
//! direct messages and rooms.

use alloc::rc::Rc;

use gpui::{App, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};
use loaf_core::rooms::{Channel, ConversationKind, DirectRow, RoomId, SpaceRow};

use super::room::RoomKind;
use crate::messages;
use crate::ui::avatar::Avatar;
use crate::ui::heading::Heading;
use crate::ui::inset_panel::Divider;
use crate::ui::list_row::{IconName, Lead};
use crate::ui::row_list::{ListEntry, RowList, RowListState, RowSpec};
use crate::ui::text::TextStyle;
use crate::ui::theme::{SPACE_3, SPACE_4};

/// How wide the column is.
pub const WIDTH: f32 = 260.0;
/// What a category's path is joined with in its label.
const PATH_SEPARATOR: &str = " / ";

/// The column: `title` over the list `rows` holds.
#[derive(IntoElement)]
pub struct ChannelColumn {
    /// The open space's name, or Home's.
    title: SharedString,
    /// The rows and their selection.
    rows: Entity<RowListState>,
}

impl ChannelColumn {
    /// The column titled `title` over `rows`.
    pub fn new(title: impl Into<SharedString>, rows: &Entity<RowListState>) -> Self {
        Self {
            title: title.into(),
            rows: rows.clone(),
        }
    }
}

impl RenderOnce for ChannelColumn {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .min_h_0()
            .child(
                div()
                    .flex_none()
                    .px(SPACE_4)
                    .py(SPACE_3)
                    .min_w_0()
                    .truncate()
                    .child(Heading::new(TextStyle::TitleLg, self.title)),
            )
            .child(Divider::Across)
            .child(div().flex_1().min_h_0().child(RowList::new(&self.rows)))
    }
}

/// The room the row keyed `key` opens, among a space's `rows`: a channel.
pub fn space_room(rows: &[SpaceRow], key: &str) -> Option<(RoomId, RoomKind)> {
    rows.iter().zip(category_keys(rows)).find_map(|(row, category)| {
        let SpaceRow::Channel(channel) = row else {
            return None;
        };
        (channel_row(channel, category.as_deref()).key().as_ref() == key)
            .then(|| (channel.id.clone(), RoomKind::Channel))
    })
}

/// The room the row keyed `key` opens, among Home's direct rows and
/// rooms, and which of the two it is.
pub fn home_room(direct: &[DirectRow], rooms: &[Channel], key: &str) -> Option<(RoomId, RoomKind)> {
    let conversations = direct.iter().filter_map(|row| match row {
        DirectRow::Conversation { room, name: _, kind: _ } | DirectRow::Nested { room, name: _ } => {
            Some((room, RoomKind::Conversation))
        }
        DirectRow::Person { user: _, name: _ } => None,
    });
    conversations
        .chain(rooms.iter().map(|room| (&room.id, RoomKind::Channel)))
        .find(|(room, _)| room.as_str() == key)
        .map(|(room, kind)| (room.clone(), kind))
}

/// A space's rows as the column lists them: each category a section
/// labelled with its path, each channel a row with the hash, muted with a
/// disabled join when the account isn't in it.
pub fn space_entries(rows: &[SpaceRow]) -> Vec<ListEntry> {
    rows.iter()
        .zip(category_keys(rows))
        .map(|(row, category)| space_entry(row, category.as_deref()))
        .collect()
}

/// For each of `rows`, the key of the category it sits under, a category's
/// heading under its own; `None` above the first category.
fn category_keys<'rows>(rows: &'rows [SpaceRow]) -> impl Iterator<Item = Option<Rc<str>>> + 'rows {
    rows.iter().scan(
        (Vec::new(), None),
        |(seen, category): &mut (Vec<&'rows RoomId>, Option<Rc<str>>), row| {
            if let SpaceRow::Category { id, path: _, joined: _ } = row {
                *category = Some(category_key(id, seen).into());
                seen.push(id);
            }
            Some(category.clone())
        },
    )
}

/// `row` as the column lists it: a category as a section labelled with its
/// path, a channel as a row under the category keyed `category`.
fn space_entry(row: &SpaceRow, category: Option<&str>) -> ListEntry {
    match row {
        SpaceRow::Category { id: _, path, joined: _ } => ListEntry::Section(path.join(PATH_SEPARATOR).into()),
        SpaceRow::Channel(channel) => ListEntry::Row(channel_row(channel, category)),
    }
}

/// The key of the category `id`, which `seen` lists the categories above:
/// its id, numbered from 2 when it is listed again (a category reached by
/// two paths). Unique in the list, and the same after a rename.
fn category_key(id: &RoomId, seen: &[&RoomId]) -> String {
    let before = seen.iter().filter(|other| **other == id).count();
    if before == 0 {
        id.as_str().to_owned()
    } else {
        format!("{} {}", id.as_str(), before.saturating_add(1))
    }
}

/// Home's rows as the column lists them: "Direct messages" over the direct
/// rows, then "Rooms" over the named rooms; a section with no rows isn't
/// listed.
pub fn home_entries(direct: &[DirectRow], rooms: &[Channel]) -> Vec<ListEntry> {
    section(messages::DIRECT_MESSAGES, direct.iter().map(ListEntry::from))
        .chain(section(
            messages::ROOMS,
            rooms.iter().map(|room| ListEntry::Row(channel_row(room, None))),
        ))
        .collect()
}

/// A section labelled `label` over `rows`; nothing when there are no rows.
fn section(label: &'static str, rows: impl Iterator<Item = ListEntry>) -> impl Iterator<Item = ListEntry> {
    let mut rows = rows.peekable();
    let heading = rows.peek().is_some().then(|| ListEntry::Section(label.into()));
    heading.into_iter().chain(rows)
}

/// `channel` as a row, keyed by its room and the `category` it sits under
/// (its key from [`category_key`]), since a room can sit under two
/// categories and a category can be reached by two paths.
fn channel_row(channel: &Channel, category: Option<&str>) -> RowSpec {
    let key = category.map_or_else(
        || channel.id.as_str().to_owned(),
        |category| format!("{category} {}", channel.id.as_str()),
    );
    let row = RowSpec::new(key, channel.name.clone()).lead(Lead::Icon(IconName::Hash));
    if channel.joined {
        row
    } else {
        row.unjoined(messages::join_unavailable(&channel.name))
    }
}

impl From<&DirectRow> for ListEntry {
    /// A direct row: a conversation as a row with its person's or its
    /// group's avatar, a person as a label over their rooms, and those rooms
    /// as rows nested under them.
    fn from(row: &DirectRow) -> Self {
        match row {
            DirectRow::Conversation { room, name, kind } => Self::Row(
                RowSpec::new(room.as_str().to_owned(), name.clone()).lead(Lead::Avatar(match kind {
                    ConversationKind::Person { user } => Avatar::person(user.as_str().to_owned(), name.clone()),
                    ConversationKind::Group => Avatar::room(room.as_str().to_owned(), name.clone()),
                })),
            ),
            DirectRow::Person { user, name } => Self::Label {
                key: user.as_str().to_owned().into(),
                name: name.clone().into(),
                lead: Lead::Avatar(Avatar::person(user.as_str().to_owned(), name.clone())),
            },
            DirectRow::Nested { room, name } => Self::Row(
                RowSpec::new(
                    room.as_str().to_owned(),
                    name.as_deref().unwrap_or(messages::DIRECT_MESSAGE).to_owned(),
                )
                .nested(),
            ),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::session::UserId;

    use super::*;
    use crate::ui::avatar::Pair;

    /// The room `!{name}:x`.
    fn id(name: &str) -> RoomId {
        RoomId::try_from(format!("!{name}:x")).unwrap()
    }

    /// A channel named `name`.
    fn channel(name: &str, joined: bool) -> Channel {
        Channel {
            id: id(name),
            name: name.to_owned(),
            joined,
            kind: loaf_core::rooms::ChannelKind::Text,
        }
    }

    /// What each entry is: `# label` for a section, the name for a row.
    fn shown(entries: &[ListEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                ListEntry::Section(label) => format!("# {label}"),
                ListEntry::Row(row) => row.name().to_string(),
                ListEntry::Label { key: _, name, lead: _ } => name.to_string(),
                ListEntry::Nested { key: _, name, lead: _ } => format!("- {name}"),
            })
            .collect()
    }

    /// The rows' keys in `entries`.
    fn keys(entries: &[ListEntry]) -> Vec<String> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                ListEntry::Row(row) => Some(row.key().to_string()),
                ListEntry::Section(_)
                | ListEntry::Label {
                    key: _,
                    name: _,
                    lead: _,
                }
                | ListEntry::Nested {
                    key: _,
                    name: _,
                    lead: _,
                } => None,
            })
            .collect()
    }

    #[test]
    fn a_category_is_a_section_named_by_its_path() {
        let entries = space_entries(&[
            SpaceRow::Channel(channel("general", true)),
            SpaceRow::Category {
                id: id("archive"),
                path: vec!["Projects".to_owned(), "Archive".to_owned()],
                joined: true,
            },
            SpaceRow::Channel(channel("old", true)),
        ]);
        assert_eq!(shown(&entries), ["general", "# Projects / Archive", "old"]);
    }

    #[test]
    fn an_unjoined_channel_is_muted_with_the_join_plus() {
        let entries = space_entries(&[SpaceRow::Channel(channel("infra", false))]);
        let Some(ListEntry::Row(row)) = entries.first() else {
            panic!("no row");
        };
        assert!(!row.is_pickable());
        assert_eq!(
            row.join_label().map(AsRef::as_ref),
            Some(messages::join_unavailable("infra").as_str())
        );
    }

    #[test]
    fn a_room_under_two_categories_has_two_keys() {
        let category = |name: &str| SpaceRow::Category {
            id: id(name),
            path: vec![name.to_owned()],
            joined: true,
        };
        let entries = space_entries(&[
            category("a"),
            SpaceRow::Channel(channel("shared", true)),
            category("b"),
            SpaceRow::Channel(channel("shared", true)),
        ]);
        let keys = keys(&entries);
        assert_eq!(keys, ["!a:x !shared:x", "!b:x !shared:x"]);
    }

    #[test]
    fn a_category_reached_by_two_paths_gives_its_rows_two_keys() {
        // Archive sits under both Projects and Ops, so the core lists it twice.
        let archive = |parent: &str| SpaceRow::Category {
            id: id("archive"),
            path: vec![parent.to_owned(), "Archive".to_owned()],
            joined: true,
        };
        let entries = space_entries(&[
            archive("Projects"),
            SpaceRow::Channel(channel("old", true)),
            archive("Ops"),
            SpaceRow::Channel(channel("old", true)),
        ]);
        let keys = keys(&entries);
        assert_eq!(keys.len(), 2);
        assert_ne!(keys.first(), keys.get(1), "{keys:?}");
    }

    #[test]
    fn a_category_under_two_parents_of_one_name_gives_its_rows_two_keys() {
        // Two categories both named Projects each hold Archive, so the core
        // lists Archive twice with the same path.
        let archive = || SpaceRow::Category {
            id: id("archive"),
            path: vec!["Projects".to_owned(), "Archive".to_owned()],
            joined: true,
        };
        let entries = space_entries(&[
            archive(),
            SpaceRow::Channel(channel("old", true)),
            archive(),
            SpaceRow::Channel(channel("old", true)),
        ]);
        let keys = keys(&entries);
        assert_eq!(keys.len(), 2);
        assert_ne!(keys.first(), keys.get(1), "{keys:?}");
    }

    #[test]
    fn renaming_a_category_keeps_its_rows_keys() {
        let projects = |name: &str| {
            space_entries(&[
                SpaceRow::Category {
                    id: id("projects"),
                    path: vec![name.to_owned()],
                    joined: true,
                },
                SpaceRow::Channel(channel("plans", true)),
            ])
        };
        assert_eq!(keys(&projects("Projects")), keys(&projects("Plans and projects")));
    }

    /// The colours of the avatar leading `entry`.
    fn avatar_pair(entry: &ListEntry) -> Pair {
        let lead = match entry {
            ListEntry::Row(row) => row.leading(),
            ListEntry::Label { key: _, name: _, lead } => lead,
            ListEntry::Section(_) => panic!("a section has no avatar"),
        };
        let Lead::Avatar(avatar) = lead else {
            panic!("no avatar leads the entry");
        };
        avatar.pair()
    }

    #[test]
    fn a_person_keeps_their_colour_when_a_second_room_with_them_appears() {
        let bob = UserId::try_from("@bob:x").unwrap();
        let room = id("lounge");
        assert_ne!(Pair::for_id(room.as_str()), Pair::for_id(bob.as_str()));
        let only_room = ListEntry::from(&DirectRow::Conversation {
            room,
            name: "Bob".to_owned(),
            kind: ConversationKind::Person { user: bob.clone() },
        });
        let label = ListEntry::from(&DirectRow::Person {
            user: bob,
            name: "Bob".to_owned(),
        });
        assert_eq!(avatar_pair(&only_room), avatar_pair(&label));
    }

    #[test]
    fn home_lists_only_the_sections_with_rows() {
        assert_eq!(
            shown(&home_entries(&[], &[channel("books", true)])),
            [format!("# {}", messages::ROOMS).as_str(), "books"]
        );
        assert!(home_entries(&[], &[]).is_empty());
    }

    #[test]
    fn a_nameless_nested_room_is_a_direct_message_and_a_person_cant_be_picked() {
        let user = UserId::try_from("@bob:x").unwrap();
        let entries = home_entries(
            &[
                DirectRow::Person {
                    user,
                    name: "Bob".to_owned(),
                },
                DirectRow::Nested {
                    room: id("bob"),
                    name: None,
                },
            ],
            &[],
        );
        assert_eq!(
            shown(&entries),
            [
                format!("# {}", messages::DIRECT_MESSAGES).as_str(),
                "Bob",
                messages::DIRECT_MESSAGE
            ]
        );
        assert!(matches!(
            entries.as_slice(),
            [
                ListEntry::Section(_),
                ListEntry::Label { key: _, name: _, lead: _ },
                ListEntry::Row(nested),
            ] if nested.is_nested() && nested.is_pickable()
        ));
    }
}
