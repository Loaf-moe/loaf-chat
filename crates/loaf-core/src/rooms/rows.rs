//! The rules of our own for a list's rows: flattening a space into its
//! categories and channels, grouping direct rooms by person, and what
//! stands in for a missing name. Each keeps the order it is given.

use std::collections::HashMap;

use super::{Channel, ConversationKind, DirectRow, RoomId, SpaceRow};
use crate::session::UserId;

/// What joins a group chat's people into its name.
const PEOPLE_SEPARATOR: &str = ", ";

/// Unicode's `Default_Ignorable_Code_Point` ranges (`DerivedCoreProperties`,
/// Unicode 16), first and last of each: characters drawn as nothing.
/// A name made only of these would draw as a blank row that nobody can
/// tell apart or report, so such a name counts as no name.
const DEFAULT_IGNORABLE: &[(char, char)] = &[
    ('\u{00AD}', '\u{00AD}'),
    ('\u{034F}', '\u{034F}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{115F}', '\u{1160}'),
    ('\u{17B4}', '\u{17B5}'),
    ('\u{180B}', '\u{180F}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{206F}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{FE00}', '\u{FE0F}'),
    ('\u{FEFF}', '\u{FEFF}'),
    ('\u{FFA0}', '\u{FFA0}'),
    ('\u{FFF0}', '\u{FFF8}'),
    ('\u{1BCA0}', '\u{1BCA3}'),
    ('\u{1D173}', '\u{1D17A}'),
    ('\u{E0000}', '\u{E0FFF}'),
];

/// One entry of an SDK space list, in the SDK's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The room or space.
    pub id: RoomId,
    /// Its own name (`m.room.name`); blank when it has none.
    pub name: String,
    /// Whether it is a space, which shows as a category.
    pub is_space: bool,
    /// The account's membership of it.
    pub membership: Membership,
}

/// The account's membership of a room a space lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Membership {
    /// The account is in the room.
    Joined,
    /// The account is invited to the room.
    Invited,
    /// The account is neither in the room nor invited.
    NotJoined,
}

/// A space's children with each category's own children, as far down as
/// they go.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SpaceTree {
    /// Each child in the SDK's order; a space child carries its own tree
    /// once its list has loaded, and `None` until then.
    pub children: Vec<(Listed, Option<SpaceTree>)>,
}

/// The rows of `space`, whose children are `tree`: its own channels with no
/// label, then each category's label followed by its channels, depth first,
/// a parent before its children. Invites are left out, and a category
/// already on the path above it (a space that lists itself, or its parent)
/// is left out where it repeats.
pub(crate) fn flatten(space: &RoomId, tree: &SpaceTree) -> Vec<SpaceRow> {
    let mut rows = Vec::new();
    push_rows(&mut rows, tree, &[space], &[]);
    rows
}

/// Pushes `tree`'s channels and then each of its categories with their own
/// rows onto `rows`. `above` holds the spaces on the path down to `tree`,
/// whose category names are `path`.
fn push_rows(rows: &mut Vec<SpaceRow>, tree: &SpaceTree, above: &[&RoomId], path: &[String]) {
    let shown = tree
        .children
        .iter()
        .filter(|(listed, _)| listed.membership != Membership::Invited);

    for (listed, _) in shown.clone().filter(|(listed, _)| !listed.is_space) {
        rows.push(SpaceRow::Channel(Channel {
            id: listed.id.clone(),
            name: room_name(&listed.id, Some(&listed.name)),
            joined: listed.membership == Membership::Joined,
        }));
    }

    for (listed, children) in shown.filter(|(listed, _)| listed.is_space) {
        if above.contains(&&listed.id) {
            continue;
        }
        let path: Vec<String> = path
            .iter()
            .cloned()
            .chain([room_name(&listed.id, Some(&listed.name))])
            .collect();
        rows.push(SpaceRow::Category {
            id: listed.id.clone(),
            path: path.clone(),
            joined: listed.membership == Membership::Joined,
        });
        if let Some(children) = children {
            let above: Vec<&RoomId> = above.iter().copied().chain([&listed.id]).collect();
            push_rows(rows, children, &above, &path);
        }
    }
}

/// One direct or group room from the SDK's room list, most recent first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectRoom {
    /// The room.
    pub id: RoomId,
    /// The room's own name; `None` when it has none.
    pub name: Option<String>,
    /// The people the room is a direct message with.
    pub direct_with: Vec<Person>,
    /// The people in the room besides the account, as the SDK picks them
    /// to name it.
    pub people: Vec<Person>,
}

/// Someone in a direct or group room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Person {
    /// Their account.
    pub user: UserId,
    /// Their display name; `None` when they have none.
    pub name: Option<String>,
}

/// Home's direct-message rows for `rooms`, in their order. A person's only
/// direct room is one row named for them; a person with several is a label
/// at the place of their most recent room with each room nested under it;
/// a room direct with several people, or with none, is a group chat named
/// for its people.
pub(crate) fn group_by_person(rooms: &[DirectRoom]) -> Vec<DirectRow> {
    let mut rooms_with: HashMap<&UserId, Vec<&DirectRoom>> = HashMap::new();
    for room in rooms {
        if let [person] = room.direct_with.as_slice() {
            rooms_with.entry(&person.user).or_default().push(room);
        }
    }

    let mut rows = Vec::new();
    for room in rooms {
        let [person] = room.direct_with.as_slice() else {
            rows.push(DirectRow::Conversation {
                room: room.id.clone(),
                name: group_name(room),
                kind: ConversationKind::Group,
            });
            continue;
        };
        match rooms_with.get(&person.user).map(Vec::as_slice) {
            Some([first, second, rest @ ..]) => {
                if first.id != room.id {
                    continue;
                }
                rows.push(DirectRow::Person {
                    user: person.user.clone(),
                    name: person_name(person),
                });
                for nested in [first, second].into_iter().chain(rest) {
                    rows.push(DirectRow::Nested {
                        room: nested.id.clone(),
                        name: nested.name.as_deref().and_then(given_name).map(str::to_owned),
                    });
                }
            }
            _ => rows.push(DirectRow::Conversation {
                room: room.id.clone(),
                name: person_name(person),
                kind: ConversationKind::Person,
            }),
        }
    }
    rows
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
    character.is_whitespace()
        || DEFAULT_IGNORABLE
            .iter()
            .any(|&(first, last)| (first..=last).contains(&character))
}

/// The name a room or space shows: its own, or its id when it has none
/// that shows.
pub(crate) fn room_name(id: &RoomId, name: Option<&str>) -> String {
    name.and_then(given_name).unwrap_or(id.as_str()).to_owned()
}

/// The name `person` shows: their own, or their user id's local part.
fn person_name(person: &Person) -> String {
    person
        .name
        .as_deref()
        .and_then(given_name)
        .unwrap_or(person.user.local_part())
        .to_owned()
}

/// The name a group chat shows: its people's names joined, or its id when
/// it has no people.
fn group_name(room: &DirectRoom) -> String {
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
    use super::*;

    /// The room id `!{name}:x`.
    fn id(name: &str) -> RoomId {
        RoomId::try_from(format!("!{name}:x")).unwrap()
    }

    /// A joined room or space named `name`, with the id `!{name}:x`.
    fn listed(name: &str, is_space: bool) -> Listed {
        Listed {
            id: id(name),
            name: name.to_owned(),
            is_space,
            membership: Membership::Joined,
        }
    }

    /// A joined channel in a space's tree.
    fn channel(name: &str) -> (Listed, Option<SpaceTree>) {
        (listed(name, false), None)
    }

    /// A joined category in a space's tree, holding `children`.
    fn category(name: &str, children: Vec<(Listed, Option<SpaceTree>)>) -> (Listed, Option<SpaceTree>) {
        (listed(name, true), Some(SpaceTree { children }))
    }

    /// `entry` with its membership set to `membership`.
    fn with(membership: Membership, mut entry: (Listed, Option<SpaceTree>)) -> (Listed, Option<SpaceTree>) {
        entry.0.membership = membership;
        entry
    }

    /// The rows of the space `!root:x` holding `children`.
    fn rows(children: Vec<(Listed, Option<SpaceTree>)>) -> Vec<SpaceRow> {
        flatten(&id("root"), &SpaceTree { children })
    }

    /// A channel row.
    fn channel_row(name: &str, joined: bool) -> SpaceRow {
        SpaceRow::Channel(Channel {
            id: id(name),
            name: name.to_owned(),
            joined,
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
        let rows = rows(vec![
            channel("a"),
            with(Membership::NotJoined, channel("b")),
            channel("c"),
        ]);
        assert_eq!(
            rows,
            [channel_row("a", true), channel_row("b", false), channel_row("c", true),]
        );
    }

    #[test]
    fn an_unjoined_category_keeps_its_channels() {
        let rows = rows(vec![with(
            Membership::NotJoined,
            category("lore", vec![with(Membership::NotJoined, channel("myths"))]),
        )]);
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

    #[test]
    fn invites_dont_show() {
        let rows = rows(vec![
            with(Membership::Invited, channel("secret")),
            with(Membership::Invited, category("hidden", vec![channel("inside")])),
            channel("general"),
        ]);
        assert_eq!(rows, [channel_row("general", true)]);
    }

    #[test]
    fn a_space_inside_itself_ends() {
        // root lists a, a lists root and b, b lists a.
        let rows = rows(vec![category(
            "a",
            vec![
                category("root", vec![channel("lobby")]),
                category("b", vec![category("a", vec![channel("loop")]), channel("bee")]),
                channel("ant"),
            ],
        )]);
        assert_eq!(
            rows,
            [
                category_row(&["a"], true),
                channel_row("ant", true),
                category_row(&["a", "b"], true),
                channel_row("bee", true),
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
    /// holding `people`.
    fn direct(room: &str, name: Option<&str>, direct_with: &[&Person], people: &[&Person]) -> DirectRoom {
        DirectRoom {
            id: id(room),
            name: name.map(str::to_owned),
            direct_with: direct_with.iter().copied().cloned().collect(),
            people: people.iter().copied().cloned().collect(),
        }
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
                kind: ConversationKind::Person,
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
                    kind: ConversationKind::Person,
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
                    kind: ConversationKind::Person,
                },
                DirectRow::Conversation {
                    room: id("emoji"),
                    name: "🍞🐈".to_owned(),
                    kind: ConversationKind::Person,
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

        let mut blank_channel = listed("blank", false);
        blank_channel.name = "\t ".to_owned();
        let mut blank_category = listed("hollow", true);
        blank_category.name = String::new();
        let space_rows = rows(vec![
            (blank_channel, None),
            channel("🍞"),
            (blank_category, Some(SpaceTree::default())),
        ]);
        assert_eq!(
            space_rows,
            [
                SpaceRow::Channel(Channel {
                    id: id("blank"),
                    name: "!blank:x".to_owned(),
                    joined: true,
                }),
                channel_row("🍞", true),
                SpaceRow::Category {
                    id: id("hollow"),
                    path: vec!["!hollow:x".to_owned()],
                    joined: true,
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
                    kind: ConversationKind::Person,
                },
                DirectRow::Conversation {
                    room: id("silent"),
                    name: "!silent:x".to_owned(),
                    kind: ConversationKind::Group,
                },
            ]
        );

        let mut channel = listed("zw", false);
        channel.name = "\u{200B}".to_owned();
        let mut category = listed("zwcat", true);
        category.name = "\u{FEFF} ".to_owned();
        assert_eq!(
            rows(vec![(channel, None), (category, Some(SpaceTree::default()))]),
            [
                SpaceRow::Channel(Channel {
                    id: id("zw"),
                    name: "!zw:x".to_owned(),
                    joined: true,
                }),
                SpaceRow::Category {
                    id: id("zwcat"),
                    path: vec!["!zwcat:x".to_owned()],
                    joined: true,
                },
            ]
        );
    }

    #[test]
    fn rooms_sort_by_name_without_case_then_by_id() {
        let room = |name: &str, joined_id: &str| Channel {
            id: id(joined_id),
            name: name.to_owned(),
            joined: true,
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
}
