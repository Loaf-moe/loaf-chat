//! The channel column: the open space's name over its rows, or Home's
//! direct messages and rooms.

use alloc::rc::Rc;
use core::iter;

use gpui::{App, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};
use loaf_core::calls::Voice;
use loaf_core::rooms::{Channel, ChannelKind, ConversationKind, DirectRow, Participant, RoomId, SpaceRow};
use loaf_core::session::UserId;

use super::room::RoomKind;
use crate::messages;
use crate::ui::avatar::{Avatar, VoiceMark};
use crate::ui::heading::Heading;
use crate::ui::icon::IconName;
use crate::ui::inset_panel::Divider;
use crate::ui::list_row::{IconName, Lead};
use crate::ui::row_list::{LabelPlace, ListEntry, RowList, RowListState, RowSpec};
use crate::ui::text::TextStyle;
use crate::ui::theme::{SPACE_3, SPACE_4};

/// How wide the column is.
pub const WIDTH: f32 = 260.0;
/// How many of the people in a voice channel's call are listed under its
/// row; the rest are counted.
const PEOPLE_SHOWN: usize = 8;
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
    space_channel(rows, key).map(|channel| (channel.id.clone(), RoomKind::Channel))
}

/// The channel the row keyed `key` is for, among a space's `rows`.
pub fn space_channel<'rows>(rows: &'rows [SpaceRow], key: &str) -> Option<&'rows Channel> {
    rows.iter().zip(category_keys(rows)).find_map(|(row, category)| {
        let SpaceRow::Channel(channel) = row else {
            return None;
        };
        keys_channel(key, channel, category.as_deref()).then_some(channel)
    })
}

/// The keys of the rows that are for `room`, among a space's `rows`; a room
/// listed twice has two.
pub fn space_rows_of(rows: &[SpaceRow], room: &RoomId) -> Vec<SharedString> {
    let keyed = rows.iter().zip(category_keys(rows)).filter_map(|(row, category)| {
        let SpaceRow::Channel(channel) = row else {
            return None;
        };
        (channel.id == *room).then(|| channel_row(channel, category.as_deref()).key().clone())
    });
    keyed.collect()
}

/// The person the row keyed `key` lists under a voice channel, among a
/// space's `rows`.
pub fn space_person<'rows>(rows: &'rows [SpaceRow], key: &str) -> Option<&'rows Participant> {
    rows.iter().zip(category_keys(rows)).find_map(|(row, category)| {
        let SpaceRow::Channel(channel) = row else {
            return None;
        };
        person_under(channel_row(channel, category.as_deref()).key(), channel, key)
    })
}

/// The person the row keyed `key` lists under a voice room, among Home's
/// `rooms`.
pub fn home_person<'rooms>(rooms: &'rooms [Channel], key: &str) -> Option<&'rooms Participant> {
    rooms.iter().find_map(|room| person_under(room.id.as_str(), room, key))
}

/// The person in the call of `channel`, whose row is keyed `row`, that the
/// row keyed `key` lists under it.
fn person_under<'channel>(row: &str, channel: &'channel Channel, key: &str) -> Option<&'channel Participant> {
    let listed = channel.in_call()?.iter().take(PEOPLE_SHOWN);
    listed.into_iter().find(|person| person_key(row, &person.user) == key)
}

/// The key of the row that lists `user` under the row keyed `row`: the row
/// and the person, since a room can be listed twice.
fn person_key(row: &str, user: &UserId) -> String {
    format!("{row} {}", user.as_str())
}

/// The channels among a space's `rows`; one listed twice comes twice.
pub fn space_channels(rows: &[SpaceRow]) -> impl Iterator<Item = &Channel> {
    rows.iter().filter_map(|row| match row {
        SpaceRow::Channel(channel) => Some(channel),
        SpaceRow::Category {
            id: _,
            path: _,
            joined: _,
        } => None,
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

/// The room the row keyed `key` is for, among Home's `rooms`.
pub fn home_channel<'rooms>(rooms: &'rooms [Channel], key: &str) -> Option<&'rooms Channel> {
    rooms.iter().find(|room| room.id.as_str() == key)
}

/// A space's rows as the column lists them: each category a section
/// labelled with its path, each channel a row with the hash or, for a
/// voice channel, the speaker, muted with a disabled join when the account
/// isn't in it; under a voice channel, the people in its call.
pub fn space_entries(rows: &[SpaceRow]) -> Vec<ListEntry> {
    rows.iter()
        .zip(category_keys(rows))
        .flat_map(|(row, category)| space_entry(row, category.as_deref()))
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
/// path, a channel as its entries under the category keyed `category`.
fn space_entry(row: &SpaceRow, category: Option<&str>) -> Vec<ListEntry> {
    match row {
        SpaceRow::Category { id: _, path, joined: _ } => vec![ListEntry::Section(path.join(PATH_SEPARATOR).into())],
        SpaceRow::Channel(channel) => channel_entries(channel, category),
    }
}

/// `channel` as the column lists it under the category keyed `category`:
/// its row and, for a voice channel the account is in, the people in its
/// call under it.
fn channel_entries(channel: &Channel, category: Option<&str>) -> Vec<ListEntry> {
    let row = channel_row(channel, category);
    let people = channel.in_call().map(|in_call| people_entries(row.key(), in_call));
    iter::once(ListEntry::Row(row))
        .chain(people.unwrap_or_default())
        .collect()
}

/// The people `in_call` as they are listed under the row keyed `row`: the
/// first [`PEOPLE_SHOWN`] each a nested row led by their avatar, then one
/// nested row counting the rest when there are more.
fn people_entries(row: &str, in_call: &[Participant]) -> Vec<ListEntry> {
    let shown = in_call.iter().take(PEOPLE_SHOWN).map(|person| ListEntry::Label {
        key: person_key(row, &person.user).into(),
        name: person.name.clone().into(),
        lead: Lead::Avatar(Avatar::person(person.user.as_str().to_owned(), person.name.clone())),
        place: LabelPlace::Under,
    });
    let more = in_call.len().checked_sub(PEOPLE_SHOWN).filter(|rest| *rest > 0);
    let more = more.map(|rest| ListEntry::Label {
        key: format!("{row} more").into(),
        name: messages::more_in_call(rest).into(),
        lead: Lead::Blank,
        place: LabelPlace::Under,
    });
    shown.chain(more).collect()
}

/// Marks who is speaking and who is muted, as `voices` has it, on the
/// people listed under each of the rows keyed `call_rows`, and marks
/// everyone listed under another row as quiet. A person's avatar is known
/// by their user id.
pub fn show_voices(entries: &mut [ListEntry], voices: &[Voice], call_rows: &[SharedString]) {
    let mut in_call = false;
    for entry in entries {
        match entry {
            ListEntry::Row(row) => in_call = call_rows.contains(row.key()),
            ListEntry::Section(_) => in_call = false,
            ListEntry::Label {
                key: _,
                name: _,
                lead: Lead::Avatar(avatar),
                place: _,
            } => {
                let voice = in_call
                    .then(|| voices.iter().find(|voice| voice.user.as_str() == avatar.id().as_ref()))
                    .flatten();
                *avatar = avatar.clone().voice(voice.map_or(VoiceMark::Quiet, VoiceMark::from));
            }
            ListEntry::Label {
                key: _,
                name: _,
                lead: Lead::Icon(_) | Lead::Blank | Lead::None,
                place: _,
            } => {}
        }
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
/// rows, then "Rooms" over the named rooms, a voice room with the people in
/// its call under it; a section with no rows isn't listed.
pub fn home_entries(direct: &[DirectRow], rooms: &[Channel]) -> Vec<ListEntry> {
    section(messages::DIRECT_MESSAGES, direct.iter().map(ListEntry::from))
        .chain(section(
            messages::ROOMS,
            rooms.iter().flat_map(|room| channel_entries(room, None)),
        ))
        .collect()
}

/// A section labelled `label` over `rows`; nothing when there are no rows.
fn section(label: &'static str, rows: impl Iterator<Item = ListEntry>) -> impl Iterator<Item = ListEntry> {
    let mut rows = rows.peekable();
    let heading = rows.peek().is_some().then(|| ListEntry::Section(label.into()));
    heading.into_iter().chain(rows)
}

/// The key of `channel`'s row under `category` (its key from
/// [`category_key`]): the category's key, a space and the room's id, or
/// the id alone under no category. A room can sit under two categories
/// and a category can be reached by two paths.
fn channel_key(channel: &Channel, category: Option<&str>) -> String {
    category.map_or_else(
        || channel.id.as_str().to_owned(),
        |category| format!("{category} {}", channel.id.as_str()),
    )
}

/// Whether `key` is [`channel_key`]'s for `channel` under `category`.
fn keys_channel(key: &str, channel: &Channel, category: Option<&str>) -> bool {
    let room = category.map_or(Some(key), |category| {
        let rest = key.strip_prefix(category)?;
        rest.strip_prefix(' ')
    });
    room == Some(channel.id.as_str())
}

/// `channel` as a row, keyed by [`channel_key`].
fn channel_row(channel: &Channel, category: Option<&str>) -> RowSpec {
    let lead = Lead::Icon(match channel.kind {
        ChannelKind::Text { joined: _ } => IconName::Hash,
        ChannelKind::Voice { in_call: _ } | ChannelKind::UnjoinedVoice => IconName::Volume2,
    });
    let row = RowSpec::new(channel_key(channel, category), channel.name.clone()).lead(lead);
    if channel.is_joined() {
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
                place: LabelPlace::Over,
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
    use std::collections::HashSet;

    use loaf_core::calls::Level;
    use loaf_core::rooms::{ChannelKind, Participant};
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
            kind: ChannelKind::Text { joined },
        }
    }

    /// What each entry is: `# label` for a section, the name for a row.
    fn shown(entries: &[ListEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                ListEntry::Section(label) => format!("# {label}"),
                ListEntry::Row(row) => row.name().to_string(),
                ListEntry::Label {
                    key: _,
                    name,
                    lead: _,
                    place: LabelPlace::Under,
                } => format!("- {name}"),
                ListEntry::Label {
                    key: _,
                    name,
                    lead: _,
                    place: LabelPlace::Over,
                } => name.to_string(),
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
                    place: _,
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
            ListEntry::Label {
                key: _,
                name: _,
                lead,
                place: _,
            } => lead,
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
                ListEntry::Label { key: _, name: _, lead: _, place: LabelPlace::Over },
                ListEntry::Row(nested),
            ] if nested.is_nested() && nested.is_pickable()
        ));
    }

    /// The people `@p0:x` to `@p{count - 1}:x`, named `p0` and on.
    fn people(count: usize) -> Vec<Participant> {
        (0..count)
            .map(|number| Participant {
                user: UserId::try_from(format!("@p{number}:x")).unwrap(),
                name: format!("p{number}"),
            })
            .collect()
    }

    /// A voice channel the account is in, named `name`, with `in_call` in
    /// its call.
    fn voice(name: &str, in_call: Vec<Participant>) -> Channel {
        Channel {
            kind: ChannelKind::Voice { in_call },
            ..channel(name, true)
        }
    }

    /// A voice channel the account isn't in, named `name`.
    fn unjoined_voice(name: &str) -> Channel {
        Channel {
            kind: ChannelKind::UnjoinedVoice,
            ..channel(name, false)
        }
    }

    /// The nested entries' names in `entries`.
    fn nested(entries: &[ListEntry]) -> Vec<String> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                ListEntry::Label {
                    key: _,
                    name,
                    lead: _,
                    place: LabelPlace::Under,
                } => Some(name.to_string()),
                ListEntry::Row(_)
                | ListEntry::Section(_)
                | ListEntry::Label {
                    key: _,
                    name: _,
                    lead: _,
                    place: LabelPlace::Over,
                } => None,
            })
            .collect()
    }

    /// Every entry's key in `entries`, a section's being its label.
    fn every_key(entries: &[ListEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                ListEntry::Section(label) => label.to_string(),
                ListEntry::Row(row) => row.key().to_string(),
                ListEntry::Label {
                    key,
                    name: _,
                    lead: _,
                    place: _,
                } => key.to_string(),
            })
            .collect()
    }

    #[test]
    fn a_voice_channels_people_follow_its_row() {
        let entries = space_entries(&[
            SpaceRow::Channel(voice("hangout", people(2))),
            SpaceRow::Channel(channel("general", true)),
        ]);
        assert_eq!(shown(&entries), ["hangout", "- p0", "- p1", "general"]);
    }

    #[test]
    fn a_home_voice_rooms_people_follow_its_row() {
        let entries = home_entries(&[], &[voice("lounge", people(1))]);
        assert_eq!(shown(&entries), [&format!("# {}", messages::ROOMS), "lounge", "- p0"]);
    }

    /// The names of the people in `entries` whose avatar is ringed, and of
    /// those whose avatar is marked muted.
    fn sounding(entries: &[ListEntry]) -> (Vec<String>, Vec<String>) {
        let marked = |is_marked: fn(&Avatar) -> bool| {
            entries
                .iter()
                .filter_map(|entry| match entry {
                    ListEntry::Label {
                        key: _,
                        name,
                        lead: Lead::Avatar(avatar),
                        place: _,
                    } if is_marked(avatar) => Some(name.to_string()),
                    ListEntry::Label {
                        key: _,
                        name: _,
                        lead: _,
                        place: _,
                    }
                    | ListEntry::Row(_)
                    | ListEntry::Section(_) => None,
                })
                .collect()
        };
        (marked(Avatar::is_ringed), marked(Avatar::is_muted))
    }

    #[test]
    fn voices_mark_the_people_under_the_calls_row_only() {
        // Two voice channels with the same two people in their calls.
        let mut entries = space_entries(&[
            SpaceRow::Channel(voice("hangout", people(2))),
            SpaceRow::Channel(voice("lounge", people(2))),
        ]);
        let [speaker, muted] = people(2).try_into().unwrap();
        let voices = [
            Voice {
                user: speaker.user,
                speaking: Some(Level::try_from(40).unwrap()),
                muted: false,
            },
            Voice {
                user: muted.user,
                speaking: None,
                muted: true,
            },
        ];
        let lounge = entries
            .iter()
            .find_map(|entry| match entry {
                ListEntry::Row(row) if row.name() == "lounge" => Some(row.key().clone()),
                ListEntry::Row(_)
                | ListEntry::Section(_)
                | ListEntry::Label {
                    key: _,
                    name: _,
                    lead: _,
                    place: _,
                } => None,
            })
            .unwrap();

        show_voices(&mut entries, &voices, &[lounge]);

        assert_eq!(sounding(&entries), (vec!["p0".to_owned()], vec!["p1".to_owned()]));
        let under_lounge = entries
            .iter()
            .position(|entry| matches!(entry, ListEntry::Row(row) if row.name() == "lounge"));
        let (first, _) = entries.split_at(under_lounge.unwrap());
        assert_eq!(sounding(first), (vec![], vec![]), "the hangout's people are unmarked");

        // The call moves to no row: everyone is quiet again.
        show_voices(&mut entries, &voices, &[]);
        assert_eq!(sounding(&entries), (vec![], vec![]));
    }

    #[test]
    fn only_a_row_under_a_voice_channel_lists_a_person() {
        let rows = [SpaceRow::Channel(voice("hangout", people(9)))];
        let entries = space_entries(&rows);
        let users: Vec<Option<String>> = every_key(&entries)
            .iter()
            .map(|key| space_person(&rows, key).map(|person| person.user.as_str().to_owned()))
            .collect();
        let mut expected: Vec<Option<String>> = vec![None];
        expected.extend(
            people(8)
                .into_iter()
                .map(|person| Some(person.user.as_str().to_owned())),
        );
        // The row counting the rest.
        expected.push(None);
        assert_eq!(users, expected);
    }

    #[test]
    fn eight_people_show_eight() {
        let entries = space_entries(&[SpaceRow::Channel(voice("hangout", people(8)))]);
        let names: Vec<String> = people(8).into_iter().map(|person| person.name).collect();
        assert_eq!(nested(&entries), names);
    }

    #[test]
    fn twelve_people_show_eight_and_the_rest_counted() {
        let entries = space_entries(&[SpaceRow::Channel(voice("hangout", people(12)))]);
        let mut names: Vec<String> = people(8).into_iter().map(|person| person.name).collect();
        names.push(messages::more_in_call(4));
        assert_eq!(nested(&entries), names);
    }

    #[test]
    fn an_unjoined_voice_channel_is_a_muted_row_alone() {
        let entries = space_entries(&[SpaceRow::Channel(unjoined_voice("stage"))]);
        assert_eq!(shown(&entries), ["stage"]);
        assert!(matches!(entries.first(), Some(ListEntry::Row(row)) if !row.is_pickable()));
    }

    #[test]
    fn a_persons_row_opens_no_room() {
        let rows = [SpaceRow::Channel(voice("hangout", people(1)))];
        let keys = every_key(&space_entries(&rows));
        assert_eq!(keys.len(), 2);
        assert_eq!(space_room(&rows, &keys[0]), Some((id("hangout"), RoomKind::Channel)));
        assert_eq!(space_room(&rows, &keys[1]), None);
        assert_eq!(space_channel(&rows, &keys[1]), None);
    }

    #[test]
    fn the_channel_of_a_row_is_found_by_its_key() {
        let hangout = voice("hangout", people(1));
        let rows = [
            SpaceRow::Channel(hangout.clone()),
            SpaceRow::Channel(channel("general", true)),
            SpaceRow::Channel(unjoined_voice("stage")),
        ];
        assert_eq!(space_channel(&rows, "!hangout:x"), Some(&hangout));
        assert_eq!(space_channel(&rows, "!nowhere:x"), None);
    }

    #[test]
    fn the_room_of_a_home_row_is_found_by_its_key() {
        let lounge = voice("lounge", Vec::new());
        let rooms = [channel("general", true), lounge.clone()];
        assert_eq!(home_channel(&rooms, "!lounge:x"), Some(&lounge));
        assert_eq!(home_channel(&rooms, "!nowhere:x"), None);
    }

    #[test]
    fn a_room_under_two_categories_keys_its_people_apart() {
        let category = |name: &str| SpaceRow::Category {
            id: id(name),
            path: vec![name.to_owned()],
            joined: true,
        };
        let entries = space_entries(&[
            category("a"),
            SpaceRow::Channel(voice("shared", people(12))),
            category("b"),
            SpaceRow::Channel(voice("shared", people(12))),
        ]);
        let keys = every_key(&entries);
        let distinct: HashSet<&String> = keys.iter().collect();
        assert_eq!(distinct.len(), keys.len(), "{keys:?}");
    }
}
