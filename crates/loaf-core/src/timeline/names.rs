//! A room's members and the names they go by in it, for the mentions of
//! them.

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

/// The people joined or invited to a room, and the names they go by
/// there.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Names(HashMap<UserId, Option<String>>);

impl Names {
    /// The members a room's state `events` give, each given as its JSON:
    /// the people joined or invited, with the names they set.
    pub(crate) fn from_events<'event>(events: impl IntoIterator<Item = &'event str>) -> Self {
        Self(
            events
                .into_iter()
                .filter_map(|event| serde_json::from_str::<MemberEvent>(event).ok())
                .filter(|event| event.kind == "m.room.member")
                .filter(|event| ["join", "invite"].contains(&event.content.membership.as_str()))
                .map(|event| (event.state_key, shown(event.content.displayname)))
                .collect(),
        )
    }

    /// `user`, a member, renamed to `name`, or to no name.
    pub(crate) fn rename(&mut self, user: UserId, name: Option<String>) {
        self.0.insert(user, shown(name));
    }

    /// `user` gone from the room.
    pub(crate) fn leave(&mut self, user: &UserId) {
        self.0.remove(user);
    }

    /// The name `user` goes by, when Loaf knows one.
    pub(crate) fn get(&self, user: &UserId) -> Option<&str> {
        self.0.get(user).and_then(Option::as_deref)
    }

    /// The members, each with the name they go by, in no order.
    pub(crate) fn members(&self) -> impl Iterator<Item = (&UserId, Option<&str>)> {
        self.0.iter().map(|(user, name)| (user, name.as_deref()))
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
    fn people_gone_are_no_members() {
        let events = [
            member("@left:x.org", "leave", Some("Left")),
            member("@banned:x.org", "ban", Some("Banned")),
        ];
        let names = Names::from_events(events.iter().map(String::as_str));
        assert_eq!(names.members().count(), 0);
    }

    #[test]
    fn members_without_a_name_are_kept_nameless() {
        let events = [
            member("@blank:x.org", "join", Some("  ")),
            member("@none:x.org", "join", None),
        ];
        let names = Names::from_events(events.iter().map(String::as_str));
        let mut members: Vec<_> = names.members().map(|(user, name)| (user.as_str(), name)).collect();
        members.sort_unstable();
        assert_eq!(members, [("@blank:x.org", None), ("@none:x.org", None)]);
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
    fn dropping_a_name_keeps_the_member_nameless() {
        let events = [member("@mika:x.org", "join", Some("Mika"))];
        let mut names = Names::from_events(events.iter().map(String::as_str));
        names.rename(user("@mika:x.org"), None);
        assert_eq!(names.members().collect::<Vec<_>>(), [(&user("@mika:x.org"), None)]);
    }

    #[test]
    fn leaving_takes_a_member_out() {
        let events = [member("@mika:x.org", "join", Some("Mika"))];
        let mut names = Names::from_events(events.iter().map(String::as_str));
        names.leave(&user("@mika:x.org"));
        assert_eq!(names.members().count(), 0);
        assert_eq!(names.get(&user("@mika:x.org")), None);
    }
}
