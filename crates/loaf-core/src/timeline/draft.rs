//! A message to send, and the people it mentions.

use crate::session::UserId;
use crate::timeline::formatted::{MATRIX_TO, escaped};

/// A message to send: words, and the people it mentions among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft(Vec<DraftPart>);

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
        Self(parts)
    }

    /// The plain text: the words, with each mention as its name.
    pub(crate) fn body(&self) -> String {
        self.0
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
        for part in &self.0 {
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
        for part in &self.0 {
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
        Self(vec![DraftPart::Text(text.to_owned())])
    }
}

/// What a mention of `user` reads: `name`, or their id when it is blank.
fn reads<'draft>(user: &'draft UserId, name: &'draft str) -> &'draft str {
    if name.trim().is_empty() { user.as_str() } else { name }
}

/// `id` with every byte a URL fragment can't hold as it is written `%XX`.
fn link_safe(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"@:._~-=/+".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            for nibble in [byte >> 4_u8, byte & 0xF_u8] {
                out.extend(char::from_digit(u32::from(nibble), 16).map(|digit| digit.to_ascii_uppercase()));
            }
        }
    }
    out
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
