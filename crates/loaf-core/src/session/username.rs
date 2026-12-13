//! A username as typed into a password sign-in.

use super::error::PasswordError;
use super::server::host_with_port;

/// A username as typed: a name alone, or a full id with or without its `@`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Username {
    /// The name, never empty.
    name: String,
    /// The server typed after a colon, lowercased with any port.
    server: Option<String>,
}

impl Username {
    /// Reads `text`, trimmed: `sam`, `@sam`, `sam:loaf.moe` or
    /// `@sam:loaf.moe`. `None` when there's no name, or the part after the
    /// colon isn't a server.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let bare = text.trim();
        let bare = bare.strip_prefix('@').unwrap_or(bare);
        let (name, server) = match bare.split_once(':') {
            Some((name, server)) => (name, Some(host_with_port(server)?)),
            None => (bare, None),
        };
        (!name.is_empty()).then(|| Self {
            name: name.to_owned(),
            server,
        })
    }

    /// The name, without its `@` or server.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The server typed with it, if any.
    #[must_use]
    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    /// Its full id, on `signing_in_to` unless it names its own server.
    #[must_use]
    pub fn full_id(&self, signing_in_to: &str) -> String {
        format!("@{}:{}", self.name, self.server().unwrap_or(signing_in_to))
    }

    /// What to send to the server named `server_name` (when discovery
    /// learned it): the name alone, or the full id when one was typed.
    ///
    /// # Errors
    ///
    /// [`PasswordError::OtherServer`] when the typed id lives on another
    /// server, so the password isn't sent to one it doesn't belong to.
    pub fn to_send(&self, server_name: Option<&str>) -> Result<String, PasswordError> {
        match (self.server(), server_name) {
            (None, _) => Ok(self.name.clone()),
            (Some(typed), Some(signing_in_to)) if typed != signing_in_to => Err(PasswordError::OtherServer {
                user: self.full_id(typed),
                server: typed.to_owned(),
            }),
            (Some(typed), _) => Ok(self.full_id(typed)),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The parts `text` reads as: the name, and the server if one was typed.
    fn parts(text: &str) -> Option<(String, Option<String>)> {
        Username::parse(text).map(|username| (username.name().to_owned(), username.server().map(str::to_owned)))
    }

    #[test]
    fn a_name_alone_has_no_server() {
        assert_eq!(parts(" sam "), Some(("sam".to_owned(), None)));
    }

    #[test]
    fn the_at_is_optional() {
        assert_eq!(parts("@sam"), Some(("sam".to_owned(), None)));
        assert_eq!(
            parts("sam:loaf.moe"),
            Some(("sam".to_owned(), Some("loaf.moe".to_owned())))
        );
        assert_eq!(
            parts("@sam:Loaf.moe"),
            Some(("sam".to_owned(), Some("loaf.moe".to_owned())))
        );
    }

    #[test]
    fn a_server_keeps_its_port() {
        assert_eq!(
            parts("@sam:loaf.moe:8448"),
            Some(("sam".to_owned(), Some("loaf.moe:8448".to_owned())))
        );
    }

    #[test]
    fn no_name_is_no_username() {
        for text in ["", "  ", "@", "@:loaf.moe", ":loaf.moe"] {
            assert_eq!(parts(text), None, "{text:?}");
        }
    }

    #[test]
    fn text_after_the_colon_must_be_a_server() {
        assert_eq!(parts("sam:not a server"), None);
    }

    #[test]
    fn its_full_id_falls_back_to_the_server_signed_in_to() {
        let id = |text| Username::parse(text).unwrap().full_id("loaf.moe");
        assert_eq!(id("sam"), "@sam:loaf.moe");
        assert_eq!(id("@sam"), "@sam:loaf.moe");
        assert_eq!(id("sam:matrix.org"), "@sam:matrix.org");
    }

    #[test]
    fn a_name_alone_is_sent_as_typed() {
        let sent = Username::parse("@sam").unwrap().to_send(Some("loaf.moe"));
        assert_eq!(sent, Ok("sam".to_owned()));
    }

    #[test]
    fn an_id_on_the_server_is_sent_whole() {
        let sent = Username::parse("sam:loaf.moe").unwrap().to_send(Some("loaf.moe"));
        assert_eq!(sent, Ok("@sam:loaf.moe".to_owned()));
    }

    #[test]
    fn an_id_on_another_server_is_not_sent() {
        let sent = Username::parse("sam:matrix.org").unwrap().to_send(Some("loaf.moe"));
        assert_eq!(
            sent,
            Err(PasswordError::OtherServer {
                user: "@sam:matrix.org".to_owned(),
                server: "matrix.org".to_owned(),
            })
        );
    }

    #[test]
    fn without_a_known_server_name_the_server_decides() {
        let sent = Username::parse("sam:matrix.org").unwrap().to_send(None);
        assert_eq!(sent, Ok("@sam:matrix.org".to_owned()));
    }
}
