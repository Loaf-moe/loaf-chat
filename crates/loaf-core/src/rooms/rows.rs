//! The rules of our own for a list's rows: a space's rows, its categories
//! and channels in one list; direct rooms grouped by person; and what
//! stands in for a missing name. Each keeps the order it is given.

use alloc::borrow::Cow;
use core::iter;
use std::collections::{HashMap, HashSet};

use icu_properties::props::DefaultIgnorableCodePoint;
use icu_properties::{CodePointSetData, CodePointSetDataBorrowed};

use super::{Channel, ChannelKind, ConversationKind, DirectRow, Participant, RoomId, Space, SpaceRow};
use crate::session::UserId;

/// What joins a group chat's people into its name.
const PEOPLE_SEPARATOR: &str = ", ";

/// Unicode's `Default_Ignorable_Code_Point` characters, drawn as nothing:
/// zero-width spaces and joiners, direction marks, variation selectors,
/// fillers, tags. A name made only of these would draw as a blank row that
/// nobody can tell apart or report, so such a name counts as no name.
const DEFAULT_IGNORABLE: CodePointSetDataBorrowed<'static> = CodePointSetData::new::<DefaultIgnorableCodePoint>();

/// One thing a space lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Child {
    /// A room.
    Channel(Channel),
    /// A space, which shows as a category.
    Space {
        /// The space.
        space: Space,
        /// Whether the account is in it.
        joined: bool,
        /// What it lists in turn, once its own list has loaded.
        tree: Option<SpaceTree>,
    },
}

/// What a space lists, with what each space in it lists in turn, as far down
/// as they go.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SpaceTree {
    /// Each child in the SDK's order.
    pub children: Vec<Child>,
}

impl SpaceTree {
    /// The space's rows: its own channels with no label, then each
    /// category's label followed by its channels, depth first, a parent
    /// before its children.
    pub(crate) fn rows(&self) -> Vec<SpaceRow> {
        self.rows_under(&[]).collect()
    }

    /// The tree's channels, then each of its categories with its own rows,
    /// made as they are read. `path` holds the names of the categories on
    /// the way down to this tree.
    fn rows_under<'tree>(&'tree self, path: &[String]) -> Box<dyn Iterator<Item = SpaceRow> + 'tree> {
        let path = path.to_vec();
        let channels = self.children.iter().filter_map(Child::channel_row);
        let categories = self
            .children
            .iter()
            .filter_map(move |child| child.category_rows(&path))
            .flatten();
        Box::new(channels.chain(categories))
    }
}

impl SpaceTree {
    /// Every channel in the tree, its own and those of the spaces inside
    /// it, as deep as they go.
    pub(crate) fn channels_mut(&mut self) -> Vec<&mut Channel> {
        let mut channels = Vec::new();
        self.push_channels(&mut channels);
        channels
    }

    /// Adds every channel in the tree to `channels`.
    fn push_channels<'tree>(&'tree mut self, channels: &mut Vec<&'tree mut Channel>) {
        for child in &mut self.children {
            match child {
                Child::Channel(channel) => channels.push(channel),
                Child::Space {
                    space: _,
                    joined: _,
                    tree,
                } => {
                    if let Some(tree) = tree {
                        tree.push_channels(channels);
                    }
                }
            }
        }
    }
}

impl Child {
    /// The row of a channel; `None` for a space.
    fn channel_row(&self) -> Option<SpaceRow> {
        match self {
            Self::Channel(channel) => Some(SpaceRow::Channel(channel.clone())),
            Self::Space {
                space: _,
                joined: _,
                tree: _,
            } => None,
        }
    }

    /// The heading of a space followed by the rows under it, the heading
    /// carrying the category names `above` and then its own; `None` for a
    /// channel.
    fn category_rows<'tree>(&'tree self, above: &[String]) -> Option<impl Iterator<Item = SpaceRow> + use<'tree>> {
        let Self::Space { space, joined, tree } = self else {
            return None;
        };
        let path: Vec<String> = above.iter().cloned().chain([space.name.clone()]).collect();
        let heading = SpaceRow::Category {
            id: space.id.clone(),
            path: path.clone(),
            joined: *joined,
        };
        let below = tree.iter().flat_map(move |tree| tree.rows_under(&path));
        Some(iter::once(heading).chain(below))
    }
}

/// How many members a room has when it holds the account and one other
/// person.
const ACCOUNT_AND_ONE_OTHER: u64 = 2;

/// One direct or group room from the SDK's room list, most recent first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirectRoom {
    /// A room with one person: a direct message with them, or a room
    /// holding only them and the account.
    Person(PersonRoom),
    /// Any other room: a direct message with several people, or a room
    /// that is no direct message and holds several other people or none.
    Group(GroupRoom),
}

/// A room with one person: a direct message with them, or a room holding
/// only them and the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PersonRoom {
    /// The room.
    pub id: RoomId,
    /// The room's own name; `None` when it has none.
    pub name: Option<String>,
    /// The person the room is with.
    pub person: Person,
}

/// A room that is a direct message with several people, or is no direct
/// message and holds several other people or none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupRoom {
    /// The room.
    pub id: RoomId,
    /// The people in the room besides the account, as the SDK picks them
    /// to name it.
    pub people: Vec<Person>,
}

impl DirectRoom {
    /// The room `id`, named `name`, a direct message with `direct_targets`,
    /// with `members` people joined or invited, the account among them, and
    /// `people` the ones besides the account that the SDK picks to name it.
    /// It is a person's room when it is direct with exactly one, named as
    /// `people` name them, or when it is direct with none and its two
    /// members are the account and the one person in `people`. Any other
    /// room is a group. A room direct with none has no name: Home lists a
    /// named one among its rooms.
    pub(crate) fn new(
        id: RoomId,
        name: Option<String>,
        people: Vec<Person>,
        direct_targets: &[UserId],
        members: u64,
    ) -> Self {
        match direct_targets {
            [user] => Self::Person(PersonRoom {
                id,
                name,
                person: person_among(&people, user),
            }),
            [] if members == ACCOUNT_AND_ONE_OTHER => match <[Person; 1]>::try_from(people) {
                Ok([person]) => Self::Person(PersonRoom { id, name, person }),
                Err(people) => Self::Group(GroupRoom { id, people }),
            },
            _ => Self::Group(GroupRoom { id, people }),
        }
    }

    /// The room.
    pub(crate) const fn id(&self) -> &RoomId {
        match self {
            Self::Person(room) => &room.id,
            Self::Group(room) => &room.id,
        }
    }

    /// The room when it is with one person; `None` for a group.
    const fn person_room(&self) -> Option<&PersonRoom> {
        match self {
            Self::Person(room) => Some(room),
            Self::Group(_) => None,
        }
    }
}

/// `user` as a person, named as `people` name them; unnamed when they
/// aren't among `people`.
fn person_among(people: &[Person], user: &UserId) -> Person {
    Person {
        user: user.clone(),
        name: people
            .iter()
            .find(|person| person.user == *user)
            .and_then(|person| person.name.clone()),
    }
}

/// Each person's rooms, most recent first, by person.
type RoomsByPerson<'rooms> = HashMap<&'rooms UserId, Vec<&'rooms PersonRoom>>;

/// Someone in a direct or group room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Person {
    /// Their account.
    pub user: UserId,
    /// Their display name; `None` when they have none.
    pub name: Option<String>,
}

/// Home's direct-message rows for `rooms`, in their order. A person's only
/// room is one row named for them; a person with several is a label at the
/// place of their most recent room with each room nested under it; any
/// other room is a group chat named for its people.
pub(crate) fn group_by_person(rooms: &[DirectRoom]) -> Vec<DirectRow> {
    let rooms_with = rooms_by_person(rooms);
    rooms
        .iter()
        .filter(|room| !is_later_of_several(room, &rooms_with))
        .flat_map(|room| rows_placed_by(room, &rooms_with))
        .collect()
}

/// The rooms of each person, in their order, for the rooms with one person
/// only.
fn rooms_by_person(rooms: &[DirectRoom]) -> RoomsByPerson<'_> {
    rooms
        .iter()
        .filter_map(DirectRoom::person_room)
        .fold(HashMap::new(), |mut rooms_with, room| {
            rooms_with.entry(&room.person.user).or_default().push(room);
            rooms_with
        })
}

/// `person`'s rooms, most recent first, when they have more than one;
/// `None` when they have one.
fn several_rooms_of<'map, 'rooms>(
    person: &Person,
    rooms_with: &'map RoomsByPerson<'rooms>,
) -> Option<&'map [&'rooms PersonRoom]> {
    rooms_with
        .get(&person.user)
        .map(Vec::as_slice)
        .filter(|rooms| rooms.len() > 1)
}

/// Whether `room` is one of a person's several rooms other than the most
/// recent, so it shows only nested under their label.
fn is_later_of_several(room: &DirectRoom, rooms_with: &RoomsByPerson<'_>) -> bool {
    room.person_room().is_some_and(|room| {
        several_rooms_of(&room.person, rooms_with)
            .and_then(<[&PersonRoom]>::first)
            .is_some_and(|first| first.id != room.id)
    })
}

/// The rows `room` places: a group chat's row, or the rows of a room with
/// one person.
fn rows_placed_by(room: &DirectRoom, rooms_with: &RoomsByPerson<'_>) -> Vec<DirectRow> {
    match room {
        DirectRoom::Group(group) => vec![DirectRow::Conversation {
            room: group.id.clone(),
            name: group_name(group),
            kind: ConversationKind::Group,
        }],
        DirectRoom::Person(room) => person_rows(room, rooms_with),
    }
}

/// The rows a room with one person places: a person's only room's
/// row or, for a person's most recent of several rooms, their label and
/// each of their rooms nested under it.
fn person_rows(room: &PersonRoom, rooms_with: &RoomsByPerson<'_>) -> Vec<DirectRow> {
    let person = &room.person;
    let Some(several) = several_rooms_of(person, rooms_with) else {
        return vec![DirectRow::Conversation {
            room: room.id.clone(),
            name: person_name(person),
            kind: ConversationKind::Person {
                user: person.user.clone(),
            },
        }];
    };
    let label = DirectRow::Person {
        user: person.user.clone(),
        name: person_name(person),
    };
    let nested = several.iter().map(|nested| DirectRow::Nested {
        room: nested.id.clone(),
        name: nested.name.as_deref().and_then(given_name).map(str::to_owned),
    });
    iter::once(label).chain(nested).collect()
}

/// The people in a call for `in_call`, its memberships' people in their
/// order: each person once, at their first membership, named by their own
/// name or their user id's local part.
pub(crate) fn participants(in_call: impl IntoIterator<Item = Person>) -> Vec<Participant> {
    let mut seen = HashSet::new();
    in_call
        .into_iter()
        .filter(|person| seen.insert(person.user.clone()))
        .map(|person| Participant {
            name: person_name(&person),
            user: person.user,
        })
        .collect()
}

/// `rows` with nobody in any voice channel's call, as they are kept for a
/// later start: who was in a call then isn't who is in it now. Rows with
/// nobody in a call are lent as they are.
pub(crate) fn forget_calls(rows: &[SpaceRow]) -> Cow<'_, [SpaceRow]> {
    if rows.iter().any(has_people_in_call) {
        Cow::Owned(rows.iter().cloned().map(forget_call).collect())
    } else {
        Cow::Borrowed(rows)
    }
}

/// Whether `row` is a voice channel with someone in its call.
fn has_people_in_call(row: &SpaceRow) -> bool {
    matches!(row, SpaceRow::Channel(channel) if channel.in_call().is_some_and(|in_call| !in_call.is_empty()))
}

/// `row` with nobody in its call, when it is a voice channel.
fn forget_call(mut row: SpaceRow) -> SpaceRow {
    if let SpaceRow::Channel(Channel {
        id: _,
        name: _,
        kind: ChannelKind::Voice { in_call },
    }) = &mut row
    {
        in_call.clear();
    }
    row
}

/// Puts Home's named rooms in order of their names, compared without
/// case, and by id where two names match, so the order is the same every
/// time.
pub(crate) fn sort_by_name(rooms: &mut [Channel]) {
    rooms.sort_by_cached_key(|room| (room.name.to_lowercase(), room.id.clone()));
}

/// `name`, or `None` when nothing in it shows: it is empty, or only
/// whitespace and characters drawn as nothing, such as U+200B.
pub(crate) fn given_name(name: &str) -> Option<&str> {
    name.chars().any(|character| !is_invisible(character)).then_some(name)
}

/// Whether `character` is drawn as nothing: whitespace, or a Unicode
/// `Default_Ignorable_Code_Point` (zero-width spaces and joiners, direction
/// marks, variation selectors, fillers, tags).
fn is_invisible(character: char) -> bool {
    character.is_whitespace() || DEFAULT_IGNORABLE.contains(character)
}

/// The name a room or space shows: its own, or its id when it has none
/// that shows.
pub(crate) fn room_name(id: &RoomId, name: Option<&str>) -> String {
    name.and_then(given_name).unwrap_or(id.as_str()).to_owned()
}

/// The name `person` shows: their own, or their user id's local part.
fn person_name(person: &Person) -> String {
    name_or_local_part(person.name.as_deref(), &person.user).to_owned()
}

/// The name `user` shows: `name` when something in it shows, or their user
/// id's local part.
pub(crate) fn name_or_local_part<'name>(name: Option<&'name str>, user: &'name UserId) -> &'name str {
    name.and_then(given_name).unwrap_or(user.local_part())
}

/// The name a group chat shows: its people's names joined, or its id when
/// it has no people.
fn group_name(room: &GroupRoom) -> String {
    if room.people.is_empty() {
        return room.id.as_str().to_owned();
    }
    room.people
        .iter()
        .map(person_name)
        .collect::<Vec<_>>()
        .join(PEOPLE_SEPARATOR)
}

#[cfg(test)]
mod unit_tests {
    use core::slice;

    use super::*;

    /// The room id `!{name}:x`.
    fn id(name: &str) -> RoomId {
        RoomId::try_from(format!("!{name}:x")).unwrap()
    }

    /// A joined channel in a space's tree: the room `!{name}:x`, named `name`.
    fn channel(name: &str) -> Child {
        Child::Channel(Channel {
            id: id(name),
            name: name.to_owned(),
            kind: ChannelKind::Text { joined: true },
        })
    }

    /// A joined category in a space's tree: the space `!{name}:x`, named
    /// `name`, holding `children`.
    fn category(name: &str, children: Vec<Child>) -> Child {
        Child::Space {
            space: Space {
                id: id(name),
                name: name.to_owned(),
            },
            joined: true,
            tree: Some(SpaceTree { children }),
        }
    }

    /// `child` as one the account isn't in.
    fn unjoined(mut child: Child) -> Child {
        match &mut child {
            Child::Channel(channel) => channel.kind = ChannelKind::Text { joined: false },
            Child::Space {
                joined,
                space: _,
                tree: _,
            } => *joined = false,
        }
        child
    }

    /// The rows of a space holding `children`.
    fn rows(children: Vec<Child>) -> Vec<SpaceRow> {
        SpaceTree { children }.rows()
    }

    /// A channel row.
    fn channel_row(name: &str, joined: bool) -> SpaceRow {
        SpaceRow::Channel(Channel {
            id: id(name),
            name: name.to_owned(),
            kind: ChannelKind::Text { joined },
        })
    }

    /// A category row for the last name of `path`.
    fn category_row(path: &[&str], joined: bool) -> SpaceRow {
        SpaceRow::Category {
            id: id(path.last().unwrap()),
            path: path.iter().map(|name| (*name).to_owned()).collect(),
            joined,
        }
    }

    #[test]
    fn channels_come_before_categories() {
        let rows = rows(vec![category("projects", vec![channel("plans")]), channel("general")]);
        assert_eq!(
            rows,
            [
                channel_row("general", true),
                category_row(&["projects"], true),
                channel_row("plans", true),
            ]
        );
    }

    #[test]
    fn a_nested_category_carries_its_path() {
        let rows = rows(vec![category(
            "projects",
            vec![category("archive", vec![channel("old")]), channel("plans")],
        )]);
        assert_eq!(
            rows,
            [
                category_row(&["projects"], true),
                channel_row("plans", true),
                category_row(&["projects", "archive"], true),
                channel_row("old", true),
            ]
        );
    }

    #[test]
    fn the_given_order_is_kept() {
        let rows = rows(vec![
            channel("zebra"),
            category("b", vec![channel("y"), channel("x")]),
            channel("apple"),
            category("a", vec![]),
        ]);
        assert_eq!(
            rows,
            [
                channel_row("zebra", true),
                channel_row("apple", true),
                category_row(&["b"], true),
                channel_row("y", true),
                channel_row("x", true),
                category_row(&["a"], true),
            ]
        );
    }

    #[test]
    fn an_unjoined_channel_stays_in_place() {
        let rows = rows(vec![channel("a"), unjoined(channel("b")), channel("c")]);
        assert_eq!(
            rows,
            [channel_row("a", true), channel_row("b", false), channel_row("c", true),]
        );
    }

    #[test]
    fn an_unjoined_category_keeps_its_channels() {
        let rows = rows(vec![unjoined(category("lore", vec![unjoined(channel("myths"))]))]);
        assert_eq!(rows, [category_row(&["lore"], false), channel_row("myths", false)]);
    }

    #[test]
    fn a_room_in_two_categories_shows_in_both() {
        let rows = rows(vec![
            category("a", vec![channel("shared")]),
            category("b", vec![channel("shared")]),
        ]);
        assert_eq!(
            rows,
            [
                category_row(&["a"], true),
                channel_row("shared", true),
                category_row(&["b"], true),
                channel_row("shared", true),
            ]
        );
    }

    /// The user `@{local}:x`.
    fn user(local: &str) -> UserId {
        UserId::try_from(format!("@{local}:x")).unwrap()
    }

    /// `@{local}:x`, named `name`.
    fn person(local: &str, name: Option<&str>) -> Person {
        Person {
            user: user(local),
            name: name.map(str::to_owned),
        }
    }

    /// The room `!{room}:x`, named `name`, direct with `direct_with` and
    /// holding `people` and the account, built by [`DirectRoom::new`].
    fn direct(room: &str, name: Option<&str>, direct_with: &[&Person], people: &[&Person]) -> DirectRoom {
        let targets: Vec<UserId> = direct_with.iter().map(|person| person.user.clone()).collect();
        DirectRoom::new(
            id(room),
            name.map(str::to_owned),
            people.iter().copied().cloned().collect(),
            &targets,
            u64::try_from(people.len()).unwrap().saturating_add(1),
        )
    }

    #[test]
    fn a_room_direct_with_exactly_one_person_is_theirs() {
        let ada = person("ada", Some("Adalind"));
        let myra = person("myra", Some("Myra"));
        let people = vec![ada.clone(), myra.clone()];
        let room = |targets: &[UserId]| DirectRoom::new(id("dm"), Some("Chat".to_owned()), people.clone(), targets, 3);
        assert_eq!(
            room(slice::from_ref(&myra.user)),
            DirectRoom::Person(PersonRoom {
                id: id("dm"),
                name: Some("Chat".to_owned()),
                person: myra.clone(),
            })
        );
        assert_eq!(
            room(&[user("stranger")]),
            DirectRoom::Person(PersonRoom {
                id: id("dm"),
                name: Some("Chat".to_owned()),
                person: person("stranger", None),
            })
        );
        let group = DirectRoom::Group(GroupRoom {
            id: id("dm"),
            people: people.clone(),
        });
        assert_eq!(room(&[]), group);
        assert_eq!(room(&[ada.user.clone(), myra.user.clone()]), group);
    }

    #[test]
    fn a_room_with_one_other_member_and_no_direct_target_is_theirs() {
        let myra = person("myra", Some("Myra"));
        let room = |people: &[Person], members: u64| DirectRoom::new(id("dm"), None, people.to_vec(), &[], members);
        assert_eq!(
            room(slice::from_ref(&myra), 2),
            DirectRoom::Person(PersonRoom {
                id: id("dm"),
                name: None,
                person: myra.clone(),
            })
        );
        // Myra has left: she still names the room, and nobody else is in it.
        assert_eq!(
            room(slice::from_ref(&myra), 1),
            DirectRoom::Group(GroupRoom {
                id: id("dm"),
                people: vec![myra.clone()],
            })
        );
        // Two members, and the SDK picks nobody to name the room.
        assert_eq!(
            room(&[], 2),
            DirectRoom::Group(GroupRoom {
                id: id("dm"),
                people: Vec::new(),
            })
        );
        let both = [person("ada", Some("Adalind")), myra];
        assert_eq!(
            room(&both, 3),
            DirectRoom::Group(GroupRoom {
                id: id("dm"),
                people: both.to_vec(),
            })
        );
    }

    #[test]
    fn a_room_with_one_other_member_nests_with_their_direct_rooms() {
        let myra = person("myra", Some("Myra"));
        let rows = group_by_person(&[
            direct("theirs", None, &[], &[&myra]),
            direct("mine", None, &[&myra], &[&myra]),
        ]);
        assert_eq!(
            rows,
            [
                DirectRow::Person {
                    user: user("myra"),
                    name: "Myra".to_owned(),
                },
                DirectRow::Nested {
                    room: id("theirs"),
                    name: None,
                },
                DirectRow::Nested {
                    room: id("mine"),
                    name: None,
                },
            ]
        );
    }

    #[test]
    fn one_direct_room_is_one_row() {
        let myra = person("myra", Some("Myra"));
        let rows = group_by_person(&[direct("dm", None, &[&myra], &[&myra])]);
        assert_eq!(
            rows,
            [DirectRow::Conversation {
                room: id("dm"),
                name: "Myra".to_owned(),
                kind: ConversationKind::Person { user: user("myra") },
            }]
        );
    }

    #[test]
    fn several_direct_rooms_nest_under_the_person() {
        let myra = person("myra", Some("Myra"));
        let ada = person("ada", Some("Adalind"));
        let rows = group_by_person(&[
            direct("work", Some("Work"), &[&myra], &[&myra]),
            direct("ada", None, &[&ada], &[&ada]),
            direct("chat", None, &[&myra], &[&myra]),
        ]);
        assert_eq!(
            rows,
            [
                DirectRow::Person {
                    user: user("myra"),
                    name: "Myra".to_owned(),
                },
                DirectRow::Nested {
                    room: id("work"),
                    name: Some("Work".to_owned()),
                },
                DirectRow::Nested {
                    room: id("chat"),
                    name: None,
                },
                DirectRow::Conversation {
                    room: id("ada"),
                    name: "Adalind".to_owned(),
                    kind: ConversationKind::Person { user: user("ada") },
                },
            ]
        );
    }

    #[test]
    fn a_room_with_several_people_is_a_group_chat() {
        let ada = person("ada", Some("Adalind"));
        let myra = person("myra", Some("Myra"));
        let rows = group_by_person(&[
            direct("both", None, &[&ada, &myra], &[&ada, &myra]),
            direct("none", None, &[], &[&ada, &myra]),
        ]);
        assert_eq!(
            rows,
            [
                DirectRow::Conversation {
                    room: id("both"),
                    name: "Adalind, Myra".to_owned(),
                    kind: ConversationKind::Group,
                },
                DirectRow::Conversation {
                    room: id("none"),
                    name: "Adalind, Myra".to_owned(),
                    kind: ConversationKind::Group,
                },
            ]
        );
    }

    #[test]
    fn blank_and_emoji_names_still_show() {
        let blank = person("blank", Some("  "));
        let unnamed = person("unnamed", None);
        let emoji = person("emoji", Some("🍞🐈"));
        let direct_rows = group_by_person(&[
            direct("blank", None, &[&blank], &[&blank]),
            direct("emoji", None, &[&emoji], &[&emoji]),
            direct("lonely", None, &[], &[]),
            direct("unnamed1", Some(" "), &[&unnamed], &[&unnamed]),
            direct("unnamed2", Some(""), &[&unnamed], &[&unnamed]),
        ]);
        assert_eq!(
            direct_rows,
            [
                DirectRow::Conversation {
                    room: id("blank"),
                    name: "blank".to_owned(),
                    kind: ConversationKind::Person { user: user("blank") },
                },
                DirectRow::Conversation {
                    room: id("emoji"),
                    name: "🍞🐈".to_owned(),
                    kind: ConversationKind::Person { user: user("emoji") },
                },
                DirectRow::Conversation {
                    room: id("lonely"),
                    name: "!lonely:x".to_owned(),
                    kind: ConversationKind::Group,
                },
                DirectRow::Person {
                    user: user("unnamed"),
                    name: "unnamed".to_owned(),
                },
                DirectRow::Nested {
                    room: id("unnamed1"),
                    name: None,
                },
                DirectRow::Nested {
                    room: id("unnamed2"),
                    name: None,
                },
            ]
        );
    }

    #[test]
    fn names_that_show_nothing_count_as_none() {
        for blank in [
            "",
            "  ",
            "\u{200B}",
            " \u{200B}\u{200D} ",
            "\u{FEFF}",
            "\u{2060}\u{3164}",
            "\u{E0041}",
        ] {
            assert_eq!(given_name(blank), None, "{blank:?}");
            assert_eq!(room_name(&id("room"), Some(blank)), "!room:x", "{blank:?}");
        }
        assert_eq!(room_name(&id("room"), None), "!room:x");
        for shown in ["a", " a ", "\u{200B}a", "🍞", "❤\u{FE0F}"] {
            assert_eq!(given_name(shown), Some(shown), "{shown:?}");
            assert_eq!(room_name(&id("room"), Some(shown)), shown, "{shown:?}");
        }
    }

    #[test]
    fn zero_width_names_fall_back_everywhere() {
        let hidden = person("hidden", Some("\u{200B}"));
        let direct_rows = group_by_person(&[
            direct("hidden", None, &[&hidden], &[&hidden]),
            direct("silent", Some("\u{200B}\u{200C}"), &[], &[]),
        ]);
        assert_eq!(
            direct_rows,
            [
                DirectRow::Conversation {
                    room: id("hidden"),
                    name: "hidden".to_owned(),
                    kind: ConversationKind::Person { user: user("hidden") },
                },
                DirectRow::Conversation {
                    room: id("silent"),
                    name: "!silent:x".to_owned(),
                    kind: ConversationKind::Group,
                },
            ]
        );
    }

    #[test]
    fn rooms_sort_by_name_without_case_then_by_id() {
        let room = |name: &str, joined_id: &str| Channel {
            kind: ChannelKind::Text { joined: true },
            id: id(joined_id),
            name: name.to_owned(),
        };
        let mut rooms = vec![
            room("kitchen", "k"),
            room("Books", "b2"),
            room("books", "b1"),
            room("Attic", "a"),
        ];
        sort_by_name(&mut rooms);
        let ids: Vec<&str> = rooms.iter().map(|room| room.id.as_str()).collect();
        assert_eq!(ids, ["!a:x", "!b1:x", "!b2:x", "!k:x"]);
    }

    /// A person named `name`, whose account is `@{name}:x`.
    fn named(name: &str) -> Person {
        Person {
            user: UserId::try_from(format!("@{name}:x")).unwrap(),
            name: Some(name.to_owned()),
        }
    }

    /// A voice channel in a tree: the room `!{name}:x` holding `in_call`.
    fn voice(name: &str, in_call: Vec<Participant>) -> Channel {
        Channel {
            id: id(name),
            name: name.to_owned(),
            kind: ChannelKind::Voice { in_call },
        }
    }

    #[test]
    fn a_person_on_two_devices_is_in_the_call_once() {
        let in_call = participants([named("adalind"), named("myra"), named("adalind")]);
        let names: Vec<&str> = in_call.iter().map(|person| person.name.as_str()).collect();
        assert_eq!(names, ["adalind", "myra"]);
    }

    #[test]
    fn a_person_in_a_call_with_no_name_that_shows_is_their_local_part() {
        let blank = Person {
            name: Some("\u{200B}".to_owned()),
            ..named("myra")
        };
        let nameless = Person {
            name: None,
            ..named("juniper")
        };
        let names: Vec<String> = participants([blank, nameless])
            .into_iter()
            .map(|person| person.name)
            .collect();
        assert_eq!(names, ["myra", "juniper"]);
    }

    #[test]
    fn channels_mut_reaches_channels_inside_categories() {
        let mut tree = SpaceTree {
            children: vec![
                channel("general"),
                Child::Space {
                    space: Space {
                        id: id("projects"),
                        name: "Projects".to_owned(),
                    },
                    joined: true,
                    tree: Some(SpaceTree {
                        children: vec![
                            channel("plans"),
                            Child::Space {
                                space: Space {
                                    id: id("archive"),
                                    name: "Archive".to_owned(),
                                },
                                joined: true,
                                tree: Some(SpaceTree {
                                    children: vec![channel("old")],
                                }),
                            },
                        ],
                    }),
                },
            ],
        };
        let reached: Vec<RoomId> = tree
            .channels_mut()
            .into_iter()
            .map(|channel| channel.id.clone())
            .collect();
        assert_eq!(reached, [id("general"), id("plans"), id("old")]);
    }

    #[test]
    fn forgetting_calls_leaves_kinds_and_empties_people() {
        let in_call = participants([named("adalind")]);
        let rows = [
            SpaceRow::Channel(voice("hangout", in_call)),
            channel_row("general", true),
        ];
        assert_eq!(
            *forget_calls(&rows),
            [
                SpaceRow::Channel(voice("hangout", Vec::new())),
                channel_row("general", true)
            ]
        );
    }
}
