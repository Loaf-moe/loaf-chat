//! The people a message can mention in a room.

use super::names::Names;
use super::rows::{Content, Item, MessageContent};
use crate::session::UserId;

/// Someone a message can mention: a member of the room, or someone seen
/// speaking in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Their user id.
    pub user: UserId,
    /// The name they go by in the room, when they have one.
    pub name: Option<String>,
}

impl Person {
    /// Whether `typed`, what follows an `@`, can lead to them: it is
    /// empty, or starts a word of their name or their username, case
    /// ignored.
    #[must_use]
    pub fn matches(&self, typed: &str) -> bool {
        let typed = typed.to_lowercase();
        let username = self.user.local_part().to_lowercase();
        typed.is_empty()
            || username.starts_with(&typed)
            || self
                .name
                .iter()
                .flat_map(|name| name.split_whitespace())
                .any(|word| word.to_lowercase().starts_with(&typed))
    }

    /// What they show as: their name, or their id when they have none.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| self.user.as_str())
    }

    /// How a mention of them is typed: `@` and their name, or their id,
    /// which starts with its own `@`.
    #[must_use]
    pub fn typed(&self) -> String {
        self.name
            .as_ref()
            .map_or_else(|| self.user.as_str().to_owned(), |name| format!("@{name}"))
    }
}

/// The people `items` and `names` hold: those who spoke, the latest
/// first, then the other members by name.
pub(crate) fn people_of(items: &[Item], names: &Names) -> Vec<Person> {
    let mut people: Vec<Person> = Vec::new();
    let mut add = |user: &UserId, name: Option<&str>| {
        if !people.iter().any(|person| &person.user == user) {
            people.push(Person {
                user: user.clone(),
                name: name.map(str::to_owned),
            });
        }
    };
    for item in items.iter().rev() {
        if let Item::Event(event) = item
            && spoke(&event.content)
        {
            let name = event.sender.name.as_deref().or_else(|| names.get(&event.sender.id));
            add(&event.sender.id, name);
        }
    }
    let mut members: Vec<(&UserId, Option<&str>)> = names.members().collect();
    members.sort_by_cached_key(|&(user, name)| (name.unwrap_or(user.as_str()).to_lowercase(), user.as_str()));
    for (user, name) in members {
        add(user, name);
    }
    people
}

/// Whether `content` is something someone said, rather than an event
/// shown by its JSON.
const fn spoke(content: &Content) -> bool {
    match content {
        Content::Message(MessageContent::Text(_) | MessageContent::Notice(_) | MessageContent::Image(_))
        | Content::Emote {
            action: _,
            formatted: _,
        } => true,
        Content::Message(MessageContent::Unknown(_)) => false,
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::timeline::rows::{Event, EventId, Sender, Text, Timestamp, Unknown};

    fn user(id: &str) -> UserId {
        UserId::try_from(id).unwrap()
    }

    fn person(id: &str, name: Option<&str>) -> Person {
        Person {
            user: user(id),
            name: name.map(str::to_owned),
        }
    }

    fn said(id: &str, sender: &str, name: Option<&str>, content: MessageContent) -> Item {
        Item::Event(Event {
            id: EventId::new(id),
            sender: Sender {
                id: user(sender),
                name: name.map(str::to_owned),
                network: None,
            },
            sent: Timestamp::from_millis(0),
            content: Content::Message(content),
            mentions_you: false,
            reply: None,
        })
    }

    fn text(id: &str, sender: &str, name: &str) -> Item {
        said(
            id,
            sender,
            Some(name),
            MessageContent::Text(Text {
                body: "hi".to_owned(),
                formatted: None,
            }),
        )
    }

    fn members(members: &[(&str, Option<&str>)]) -> Names {
        let events: Vec<String> = members
            .iter()
            .map(|(id, name)| {
                serde_json::json!({
                    "type": "m.room.member",
                    "state_key": id,
                    "content": { "membership": "join", "displayname": name },
                })
                .to_string()
            })
            .collect();
        Names::from_events(events.iter().map(String::as_str))
    }

    #[test]
    fn a_word_of_the_name_or_the_username_leads_to_someone() {
        let juno = person("@jpark:x.org", Some("Juno Park"));
        for typed in ["", "ju", "PA", "jpa"] {
            assert!(juno.matches(typed), "{typed}");
        }
        for typed in ["uno", "ark", "x.org", "zed"] {
            assert!(!juno.matches(typed), "{typed}");
        }
    }

    #[test]
    fn someone_nameless_shows_as_their_id() {
        assert_eq!(person("@mika:x.org", None).shown(), "@mika:x.org");
        assert_eq!(person("@mika:x.org", Some("Mika")).shown(), "Mika");
    }

    #[test]
    fn a_mention_is_typed_as_at_and_the_name_or_as_the_id() {
        assert_eq!(person("@mika:x.org", Some("Mika")).typed(), "@Mika");
        assert_eq!(person("@mika:x.org", None).typed(), "@mika:x.org");
    }

    #[test]
    fn those_who_spoke_come_first_the_latest_first() {
        let items = [
            text("$1", "@juno:x.org", "Juno"),
            text("$2", "@mika:x.org", "Mika"),
            text("$3", "@bo:x.org", "Bo"),
            text("$4", "@mika:x.org", "Mika"),
        ];
        let names = members(&[("@ana:x.org", Some("Ana"))]);
        let people = people_of(&items, &names);
        assert_eq!(
            people,
            [
                person("@mika:x.org", Some("Mika")),
                person("@bo:x.org", Some("Bo")),
                person("@juno:x.org", Some("Juno")),
                person("@ana:x.org", Some("Ana")),
            ]
        );
    }

    #[test]
    fn members_who_never_spoke_follow_by_name() {
        let names = members(&[
            ("@zed:x.org", Some("zed")),
            ("@ana:x.org", Some("Ana")),
            ("@bo:x.org", None),
        ]);
        let people = people_of(&[], &names);
        assert_eq!(
            people,
            [
                person("@bo:x.org", None),
                person("@ana:x.org", Some("Ana")),
                person("@zed:x.org", Some("zed")),
            ]
        );
    }

    #[test]
    fn an_event_shown_by_its_json_is_no_speaking() {
        let items = [said(
            "$1",
            "@mika:x.org",
            Some("Mika"),
            MessageContent::Unknown(Unknown { json: "{}".to_owned() }),
        )];
        let names = members(&[("@ana:x.org", Some("Ana")), ("@mika:x.org", Some("Mika"))]);
        assert_eq!(
            people_of(&items, &names),
            [person("@ana:x.org", Some("Ana")), person("@mika:x.org", Some("Mika"))]
        );
    }
}
