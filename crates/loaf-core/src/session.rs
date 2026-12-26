//! Signing in, keeping the session across launches and signing out.

/// Every way discovery and signing in can fail.
mod error;
/// The session itself: discovery, signing in on a fresh store, restoring at
/// start, refresh and sign-out.
mod lifecycle;
/// The account's own profile, as the profile card shows it.
mod profile;
/// Everything that touches matrix-sdk's types.
mod sdk;
/// Server input and the sign-in methods a server offers.
mod server;
/// A discovered server and its sign-in handles.
mod sign_in;
/// The session's state and the handle each state carries.
mod state;
/// The session as the secret store keeps it.
mod stored;
/// A username as typed into a password sign-in.
mod username;

pub use error::{
    AccountError, BrowserError, DiscoverError, EmptyFields, Ended, FinishError, InvalidUserId, NotStarted,
    PasswordError, ProfileError, Refusal, RestoreError, Unreachable,
};
pub use lifecycle::Session;
pub(crate) use profile::AccountProfile;
pub use profile::{Profile, Profiles};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use sdk::Seam;
pub use sdk::UserIdFault;
pub(crate) use sdk::{MatrixClient, server_error};
pub use sign_in::{BrowserSignIn, PasswordSignIn, Server};
pub use state::{Account, SessionState, SessionStates, SignedOut};
pub use stored::{CorruptSession, JsonFault, JsonProblem};
pub use username::Username;

use serde::{Deserialize, Serialize};

/// A Matrix user id such as `@alice:example.org`: an `@`, a username, a
/// colon and the name of the server the account lives on.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UserId {
    /// The whole id.
    id: String,
    /// Everything after the first colon, with any port.
    server_name: String,
}

impl UserId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.id
    }

    /// The username between the `@` and the colon: `alice` in
    /// `@alice:example.org`.
    #[must_use]
    pub fn local_part(&self) -> &str {
        self.id
            .strip_prefix('@')
            .and_then(|rest| rest.split_once(':'))
            .map_or(self.id.as_str(), |(local, _)| local)
    }

    /// The server the account lives on, such as `example.org`, with any port.
    #[must_use]
    pub fn server_name(&self) -> &str {
        &self.server_name
    }
}

impl TryFrom<&str> for UserId {
    type Error = InvalidUserId;

    /// Reads a typed user id; whitespace around it is ignored.
    fn try_from(text: &str) -> Result<Self, InvalidUserId> {
        let id = text.trim();
        let rest = id.strip_prefix('@').ok_or(InvalidUserId::MissingAt)?;
        if rest.chars().any(char::is_whitespace) {
            return Err(InvalidUserId::HasSpaces);
        }
        let (username, server_name) = rest.split_once(':').ok_or(InvalidUserId::MissingServer)?;
        if username.is_empty() {
            return Err(InvalidUserId::EmptyUsername);
        }
        if server_name.is_empty() {
            return Err(InvalidUserId::MissingServer);
        }
        Ok(Self {
            id: id.to_owned(),
            server_name: server_name.to_owned(),
        })
    }
}

impl TryFrom<String> for UserId {
    type Error = InvalidUserId;

    fn try_from(text: String) -> Result<Self, InvalidUserId> {
        Self::try_from(text.as_str())
    }
}

impl From<UserId> for String {
    fn from(user: UserId) -> Self {
        user.id
    }
}

/// The id of one device's login on the homeserver.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(String);

impl DeviceId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for DeviceId {
    fn from(id: String) -> Self {
        Self(id)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_user_id_names_its_server() {
        let user = UserId::try_from(" @alice:loaf.moe:8448 ").unwrap();
        assert_eq!(user.as_str(), "@alice:loaf.moe:8448");
        assert_eq!(user.server_name(), "loaf.moe:8448");
    }

    #[test]
    fn text_that_isnt_a_user_id_says_why() {
        for (text, why) in [
            ("alice", InvalidUserId::MissingAt),
            ("@alice", InvalidUserId::MissingServer),
            ("@alice:", InvalidUserId::MissingServer),
            ("@:loaf.moe", InvalidUserId::EmptyUsername),
            ("@al ice:loaf.moe", InvalidUserId::HasSpaces),
        ] {
            assert_eq!(UserId::try_from(text), Err(why), "{text:?}");
        }
    }

    #[test]
    fn a_stored_user_id_that_isnt_one_is_corrupt() {
        let stored: Result<UserId, _> = serde_json::from_str("\"alice\"");
        stored.unwrap_err();
    }
}
