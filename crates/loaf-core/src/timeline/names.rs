//! The names a room's people go by in it, for the mentions of them.

use std::collections::HashMap;

use serde::Deserialize;

use crate::session::UserId;

/// A member event, as far as Loaf reads it.
#[derive(Deserialize)]
struct MemberEvent {
    /// Its type.
    #[serde(rename = "type")]
    kind: String,
    /// Whose membership it is.
    state_key: UserId,
    /// The membership.
    content: MemberContent,
}

/// What a member event says.
#[derive(Deserialize)]
struct MemberContent {
    /// Joined, invited, left or banned.
    membership: String,
    /// The name they go by in the room, when they set one.
    displayname: Option<String>,
}

/// The names the people in a room go by there.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Names(HashMap<UserId, String>);

impl Names {
    /// The names a room's state `events` give, each given as its JSON:
    /// those of the people joined or invited who set one.
    pub(crate) fn from_events<'event>(events: impl IntoIterator<Item = &'event str>) -> Self {
        Self(
            events
                .into_iter()
                .filter_map(|event| serde_json::from_str::<MemberEvent>(event).ok())
                .filter(|event| event.kind == "m.room.member")
                .filter(|event| ["join", "invite"].contains(&event.content.membership.as_str()))
                .filter_map(|event| Some((event.state_key, shown(event.content.displayname)?)))
                .collect(),
        )
    }

    /// `user` renamed to `name`, or to no name.
    pub(crate) fn rename(&mut self, user: UserId, name: Option<String>) {
        match shown(name) {
            Some(name) => self.0.insert(user, name),
            None => self.0.remove(&user),
        };
    }

    /// The name `user` goes by, when Loaf knows one.
    pub(crate) fn get(&self, user: &UserId) -> Option<&str> {
        self.0.get(user).map(String::as_str)
    }
}

/// `name` trimmed, when anything is left of it.
fn shown(name: Option<String>) -> Option<String> {
    name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty())
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A member event for `user` with `membership` and `name`.
    fn member(user: &str, membership: &str, name: Option<&str>) -> String {
        serde_json::json!({
            "type": "m.room.member",
            "state_key": user,
            "content": { "membership": membership, "displayname": name },
        })
        .to_string()
    }

    /// `text` as a user id.
    fn user(text: &str) -> UserId {
        UserId::try_from(text).unwrap()
    }

    #[test]
    fn joined_and_invited_people_go_by_their_names() {
        let events = [
            member("@mika:x.org", "join", Some("Mika")),
            member("@ana:x.org", "invite", Some(" Ana ")),
        ];
        let names = Names::from_events(events.iter().map(String::as_str));
        assert_eq!(names.get(&user("@mika:x.org")), Some("Mika"));
        assert_eq!(names.get(&user("@ana:x.org")), Some("Ana"));
    }

    #[test]
    fn people_gone_or_without_a_name_have_none() {
        let events = [
            member("@left:x.org", "leave", Some("Left")),
            member("@banned:x.org", "ban", Some("Banned")),
            member("@blank:x.org", "join", Some("  ")),
            member("@none:x.org", "join", None),
        ];
        let names = Names::from_events(events.iter().map(String::as_str));
        for gone in ["@left:x.org", "@banned:x.org", "@blank:x.org", "@none:x.org"] {
            assert_eq!(names.get(&user(gone)), None, "{gone}");
        }
    }

    #[test]
    fn other_state_names_nobody() {
        let topic = serde_json::json!({ "type": "m.room.topic", "state_key": "", "content": { "topic": "x" } });
        let names = Names::from_events([topic.to_string().as_str()]);
        assert_eq!(names, Names::default());
    }

    #[test]
    fn a_rename_replaces_the_name() {
        let events = [member("@mika:x.org", "join", Some("Mika"))];
        let mut names = Names::from_events(events.iter().map(String::as_str));
        names.rename(user("@mika:x.org"), Some("Miko".to_owned()));
        assert_eq!(names.get(&user("@mika:x.org")), Some("Miko"));
    }

    #[test]
    fn dropping_a_name_forgets_it() {
        let events = [member("@mika:x.org", "join", Some("Mika"))];
        let mut names = Names::from_events(events.iter().map(String::as_str));
        names.rename(user("@mika:x.org"), None);
        assert_eq!(names.get(&user("@mika:x.org")), None);
    }
}
