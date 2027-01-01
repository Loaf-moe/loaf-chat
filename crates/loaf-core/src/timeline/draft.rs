//! A message to send, the people it mentions, and what it replies to.

use core::mem;

use crate::session::UserId;
use crate::timeline::formatted::{MATRIX_TO, escaped, link_safe};
use crate::timeline::people::Person;
use crate::timeline::rows::EventId;

/// A message to send: words, the people it mentions among them, and
/// the message it replies to, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// Its words and mentions, in order.
    parts: Vec<DraftPart>,
    /// The message it replies to.
    reply: Option<ReplyTo>,
}

/// The message a draft replies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyTo {
    /// The message replied to.
    pub to: EventId,
    /// Whether the reply mentions that message's author.
    pub ping: Ping,
}

/// Whether a reply mentions the author of the message it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
    /// It mentions them, so they are notified; never the account itself.
    Author,
    /// It doesn't.
    Quiet,
}

/// A piece of a [`Draft`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftPart {
    /// Words, as typed.
    Text(String),
    /// A mention of `user`, reading `name`, or their id when `name` is
    /// blank.
    Mention {
        /// Whom it mentions.
        user: UserId,
        /// The name it reads, as they go by in the room.
        name: String,
    },
}

impl Draft {
    /// The message made of `parts`, in order.
    #[must_use]
    pub const fn new(parts: Vec<DraftPart>) -> Self {
        Self { parts, reply: None }
    }

    /// `text` as typed, each `@` that names one of `people` a mention of
    /// them reading the words as typed. An `@` names someone when it
    /// starts the text or follows what is no letter or digit, and goes on
    /// with their id, name or username, case ignored, up to the end or to
    /// what is no letter or digit; the longest such wins.
    #[must_use]
    pub fn typed(text: &str, people: &[Person]) -> Self {
        let mut parts = Vec::new();
        let mut words = String::new();
        let mut before: Option<char> = None;
        let mut rest = text;
        while let Some(next) = rest.chars().next() {
            let starts_word = before.is_none_or(|before| !before.is_alphanumeric());
            if let Some((user, length)) = starts_word.then(|| named(rest, people)).flatten()
                && let Some((name, after)) = rest.split_at_checked(length)
            {
                if !words.is_empty() {
                    parts.push(DraftPart::Text(mem::take(&mut words)));
                }
                parts.push(DraftPart::Mention {
                    user: user.clone(),
                    name: name.to_owned(),
                });
                before = name.chars().last();
                rest = after;
                continue;
            }
            words.push(next);
            before = Some(next);
            rest = rest.get(next.len_utf8()..).unwrap_or_default();
        }
        if !words.is_empty() {
            parts.push(DraftPart::Text(words));
        }
        Self { parts, reply: None }
    }

    /// This message as a reply to `to`, mentioning its author when `ping`
    /// says so.
    #[must_use]
    pub fn in_reply_to(self, to: EventId, ping: Ping) -> Self {
        Self {
            reply: Some(ReplyTo { to, ping }),
            ..self
        }
    }

    /// The message it replies to, if any.
    pub(crate) const fn reply(&self) -> Option<&ReplyTo> {
        self.reply.as_ref()
    }

    /// The plain text: the words, with each mention as its name.
    pub(crate) fn body(&self) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                DraftPart::Text(text) => text.as_str(),
                DraftPart::Mention { user, name } => reads(user, name),
            })
            .collect()
    }

    /// The HTML, each mention a matrix.to link to its person reading
    /// their name; `None` when nobody is mentioned, so the message goes
    /// as plain text.
    pub(crate) fn html(&self) -> Option<String> {
        if self.mentioned().is_empty() {
            return None;
        }
        let mut html = String::new();
        for part in &self.parts {
            match part {
                DraftPart::Text(text) => html.push_str(&escaped(text, false).replace('\n', "<br>")),
                DraftPart::Mention { user, name } => {
                    html.push_str("<a href=\"");
                    html.push_str(MATRIX_TO);
                    html.push_str(&link_safe(user.as_str()));
                    html.push_str("\">");
                    html.push_str(&escaped(reads(user, name), false));
                    html.push_str("</a>");
                }
            }
        }
        Some(html)
    }

    /// The people it mentions, each once, in the order first mentioned.
    pub(crate) fn mentioned(&self) -> Vec<UserId> {
        let mut users: Vec<UserId> = Vec::new();
        for part in &self.parts {
            if let DraftPart::Mention { user, name: _ } = part
                && !users.contains(user)
            {
                users.push(user.clone());
            }
        }
        users
    }
}

impl From<&str> for Draft {
    /// `text` as a message with no mentions.
    fn from(text: &str) -> Self {
        Self {
            parts: vec![DraftPart::Text(text.to_owned())],
            reply: None,
        }
    }
}

/// Whom of `people` the `@` that starts `text` names, and how long the
/// naming is: the longest of their ids, `@` and names, and `@` and
/// usernames that `text` starts with, case ignored, before its end or what
/// is no letter or digit.
fn named<'people>(text: &str, people: &'people [Person]) -> Option<(&'people UserId, usize)> {
    people
        .iter()
        .flat_map(|person| {
            let names = [
                Some(person.user.as_str().to_owned()),
                person.name.as_ref().map(|name| format!("@{name}")),
                Some(format!("@{}", person.user.local_part())),
            ];
            names
                .into_iter()
                .flatten()
                .filter(|naming| starts_naming(text, naming))
                .map(move |naming| (&person.user, naming.len()))
        })
        .max_by_key(|&(_, length)| length)
}

/// Whether `text` starts with `naming`, case ignored, before its end or
/// what is no letter or digit.
fn starts_naming(text: &str, naming: &str) -> bool {
    text.split_at_checked(naming.len()).is_some_and(|(start, after)| {
        start.to_lowercase() == naming.to_lowercase() && after.chars().next().is_none_or(|next| !next.is_alphanumeric())
    })
}

/// What a mention of `user` reads: `name`, or their id when it is blank.
fn reads<'draft>(user: &'draft UserId, name: &'draft str) -> &'draft str {
    if name.trim().is_empty() { user.as_str() } else { name }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn mention(user: &str, name: &str) -> DraftPart {
        DraftPart::Mention {
            user: UserId::try_from(user).unwrap(),
            name: name.to_owned(),
        }
    }

    fn text(words: &str) -> DraftPart {
        DraftPart::Text(words.to_owned())
    }

    #[test]
    fn words_alone_are_plain_text_mentioning_nobody() {
        let draft = Draft::from("hi <all>");
        assert_eq!(draft.body(), "hi <all>");
        assert_eq!(draft.html(), None);
        assert_eq!(draft.mentioned(), []);
    }

    #[test]
    fn a_mention_is_a_link_reading_the_name() {
        let draft = Draft::new(vec![text("hi "), mention("@mika:x.org", "Mika"), text("!")]);
        assert_eq!(draft.body(), "hi Mika!");
        assert_eq!(
            draft.html().unwrap(),
            r#"hi <a href="https://matrix.to/#/@mika:x.org">Mika</a>!"#
        );
        assert_eq!(draft.mentioned(), [UserId::try_from("@mika:x.org").unwrap()]);
    }

    #[test]
    fn words_beside_a_mention_are_escaped_with_their_line_breaks() {
        let draft = Draft::new(vec![text("a < b & c\nd "), mention("@mika:x.org", "Mika")]);
        assert_eq!(
            draft.html().unwrap(),
            r#"a &lt; b &amp; c<br>d <a href="https://matrix.to/#/@mika:x.org">Mika</a>"#
        );
    }

    #[test]
    fn a_name_and_an_odd_id_are_escaped_in_the_link() {
        let draft = Draft::new(vec![mention("@m\"i#k:x.org", "<Mika>")]);
        assert_eq!(
            draft.html().unwrap(),
            r#"<a href="https://matrix.to/#/@m%22i%23k:x.org">&lt;Mika&gt;</a>"#
        );
    }

    #[test]
    fn a_mention_with_a_blank_name_reads_the_id() {
        let draft = Draft::new(vec![mention("@mika:x.org", "  ")]);
        assert_eq!(draft.body(), "@mika:x.org");
        assert_eq!(
            draft.html().unwrap(),
            r#"<a href="https://matrix.to/#/@mika:x.org">@mika:x.org</a>"#
        );
    }

    fn person(id: &str, name: Option<&str>) -> Person {
        Person {
            user: UserId::try_from(id).unwrap(),
            name: name.map(str::to_owned),
        }
    }

    fn room() -> Vec<Person> {
        vec![
            person("@mika:x.org", Some("Mika")),
            person("@juno:x.org", Some("Juno")),
            person("@jpark:x.org", Some("Juno Park")),
        ]
    }

    #[test]
    fn an_at_and_a_name_mention_them_as_typed() {
        assert_eq!(
            Draft::typed("hi @mika!", &room()),
            Draft::new(vec![text("hi "), mention("@mika:x.org", "@mika"), text("!")])
        );
    }

    #[test]
    fn the_longest_name_wins() {
        assert_eq!(
            Draft::typed("@Juno Park and @Juno", &room()),
            Draft::new(vec![
                mention("@jpark:x.org", "@Juno Park"),
                text(" and "),
                mention("@juno:x.org", "@Juno"),
            ])
        );
    }

    #[test]
    fn an_id_or_a_username_mentions_them() {
        assert_eq!(
            Draft::typed("@juno:x.org @jpark", &room()),
            Draft::new(vec![
                mention("@juno:x.org", "@juno:x.org"),
                text(" "),
                mention("@jpark:x.org", "@jpark"),
            ])
        );
    }

    #[test]
    fn an_at_inside_or_before_a_longer_word_mentions_nobody() {
        for typed in ["mail@Mika", "@Mikael", "@"] {
            assert_eq!(Draft::typed(typed, &room()), Draft::from(typed), "{typed}");
        }
    }

    #[test]
    fn with_nobody_in_the_room_it_is_the_words() {
        assert_eq!(Draft::typed("hi @Mika", &[]), Draft::from("hi @Mika"));
    }

    #[test]
    fn a_person_mentioned_twice_is_mentioned_once() {
        let draft = Draft::new(vec![
            mention("@mika:x.org", "Mika"),
            text(" and "),
            mention("@mika:x.org", "Mika"),
        ]);
        assert_eq!(draft.mentioned(), [UserId::try_from("@mika:x.org").unwrap()]);
    }
}
