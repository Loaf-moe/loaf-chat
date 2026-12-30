//! The session as the secret store keeps it, and the keys it is kept under.

use core::fmt;

use rand::distr::{Alphanumeric, SampleString as _};
use serde::{Deserialize, Serialize};
use serde_json::error::Category;
use url::Url;

use super::sdk::UserIdFault;
use super::{DeviceId, UserId};

/// Secret store entry holding the serialised [`StoredSession`].
pub(crate) const SESSION_KEY: &str = "session";
/// Secret store entry holding the passphrase of the store in `matrix`, for a
/// session that doesn't hold its own.
pub(crate) const PASSPHRASE_KEY: &str = "store-passphrase";
/// The store directory of a session that names none, and the start of every
/// other store directory's name.
const MATRIX: &str = "matrix";
/// Letters and digits after `matrix-` in a new store's name: 16 random
/// characters, about 82 random bits on a file system that ignores case.
const STORE_NAME_LENGTH: usize = 16;

/// Everything needed to restore a signed-in account without the network.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredSession {
    /// The base URL the client talks to.
    pub homeserver: Url,
    /// The signed-in account.
    pub user: UserId,
    /// This device's login on the server.
    pub device: DeviceId,
    /// The ed25519 key the store made for this device at sign-in. A store
    /// that holds another key, or none, isn't this session's.
    pub device_key: String,
    /// The tokens, by the kind of login.
    pub auth: StoredAuth,
    /// The directory in the data directory that holds this session's store.
    #[serde(default = "StoreName::matrix")]
    pub store: StoreName,
    /// The passphrase that encrypts the store; `None` when it is kept under
    /// [`PASSPHRASE_KEY`].
    #[serde(default)]
    pub passphrase: Option<String>,
}

/// The name of a Matrix store's directory in the data directory: `matrix`,
/// or `matrix-` and ASCII letters and digits. It is always one plain path
/// component, so the path it joins to stays in the data directory. The core
/// deletes directories in the data directory by matching these names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct StoreName(String);

impl StoreName {
    /// `matrix`: the store of a session that names none.
    fn matrix() -> Self {
        Self(MATRIX.to_owned())
    }

    /// A name for a new store, random, so it is not one any store had.
    pub(crate) fn new_random() -> Self {
        let suffix = Alphanumeric.sample_string(&mut rand::rng(), STORE_NAME_LENGTH);
        Self(format!("{MATRIX}-{suffix}"))
    }

    /// The directory's name.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for StoreName {
    type Error = InvalidStoreName;

    /// `name` as a store name; [`InvalidStoreName`] for anything but `matrix`
    /// or `matrix-` and letters and digits.
    fn try_from(name: String) -> Result<Self, InvalidStoreName> {
        let suffix_is_plain =
            |suffix: &str| !suffix.is_empty() && suffix.chars().all(|character| character.is_ascii_alphanumeric());
        let valid = name == MATRIX || name.strip_prefix("matrix-").is_some_and(suffix_is_plain);
        if valid { Ok(Self(name)) } else { Err(InvalidStoreName) }
    }
}

impl From<StoreName> for String {
    fn from(name: StoreName) -> Self {
        name.0
    }
}

/// Text that isn't a Matrix store's directory name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the name of a Matrix store's directory")]
pub(crate) struct InvalidStoreName;

/// The credentials a login produced, by the kind of login.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub(crate) enum StoredAuth {
    /// A password or SSO login, with the Matrix API's own tokens.
    Matrix {
        /// Sent with every request.
        access_token: String,
        /// Gets a new access token; `None` for a server that issued none.
        refresh_token: Option<String>,
    },
    /// An OAuth 2.0 login.
    OAuth {
        /// What dynamic registration issued for this sign-in.
        client_id: String,
        /// Sent with every request.
        access_token: String,
        /// Gets a new access token; `None` for a server that issued none.
        refresh_token: Option<String>,
    },
}

/// Why the stored secret isn't a session this version can read. Its text
/// never holds a value from the secret, which carries the tokens.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CorruptSession {
    /// The secret isn't the JSON of a session.
    #[error(transparent)]
    Json(#[from] JsonFault),
    /// matrix-sdk refused the session's user id.
    #[error(transparent)]
    UserId(#[from] UserIdFault),
}

/// Where and how the secret failed to parse as a session, read from
/// `serde_json`'s error without the values it quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{problem} at line {line}, column {column}")]
pub struct JsonFault {
    /// What is wrong with the text.
    pub problem: JsonProblem,
    /// The line it went wrong on, from 1.
    pub line: usize,
    /// The column it went wrong at, from 1.
    pub column: usize,
}

/// What is wrong with text that should be a session's JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JsonProblem {
    /// Reading it failed before it could be parsed.
    #[error("the text couldn't be read")]
    Unread,
    /// It isn't JSON.
    #[error("the text isn't JSON")]
    NotJson,
    /// It is JSON of another shape than a session's.
    #[error("the JSON isn't shaped like a session")]
    WrongShape,
    /// It ends before the JSON does.
    #[error("the text is cut short")]
    CutShort,
}

impl From<Category> for JsonProblem {
    /// The problem `serde_json` files an error under.
    fn from(category: Category) -> Self {
        match category {
            Category::Io => Self::Unread,
            Category::Syntax => Self::NotJson,
            Category::Data => Self::WrongShape,
            Category::Eof => Self::CutShort,
        }
    }
}

impl From<serde_json::Error> for JsonFault {
    /// The kind of fault `error` is, with its line and column.
    fn from(error: serde_json::Error) -> Self {
        Self {
            problem: error.classify().into(),
            line: error.line(),
            column: error.column(),
        }
    }
}

impl TryFrom<&StoredSession> for String {
    type Error = serde_json::Error;

    /// The text kept in the secret store: the session as JSON.
    fn try_from(session: &StoredSession) -> Result<Self, serde_json::Error> {
        serde_json::to_string(session)
    }
}

impl TryFrom<&str> for StoredSession {
    type Error = CorruptSession;

    /// Reads back the text a session was stored as; [`CorruptSession`] when
    /// `secret` isn't one.
    fn try_from(secret: &str) -> Result<Self, CorruptSession> {
        serde_json::from_str(secret).map_err(|error| CorruptSession::from(JsonFault::from(error)))
    }
}

// Hand-written so a log line or panic message can't carry a token.
impl fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredSession")
            .field("homeserver", &self.homeserver.as_str())
            .field("user", &self.user)
            .field("device", &self.device)
            .field("device_key", &self.device_key)
            .field("auth", &self.auth)
            .field("store", &self.store)
            .field("passphrase", &self.passphrase.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl fmt::Debug for StoredAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const REDACTED: &str = "<redacted>";
        match self {
            Self::Matrix {
                access_token: _,
                refresh_token,
            } => f
                .debug_struct("Matrix")
                .field("access_token", &REDACTED)
                .field("refresh_token", &refresh_token.as_ref().map(|_| REDACTED))
                .finish(),
            Self::OAuth {
                client_id,
                refresh_token,
                access_token: _,
            } => f
                .debug_struct("OAuth")
                .field("client_id", client_id)
                .field("access_token", &REDACTED)
                .field("refresh_token", &refresh_token.as_ref().map(|_| REDACTED))
                .finish(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn session(auth: StoredAuth) -> StoredSession {
        StoredSession {
            homeserver: Url::parse("https://matrix.example.org").unwrap(),
            user: UserId::try_from("@alice:example.org").unwrap(),
            device: DeviceId::from("DEVICE1".to_owned()),
            device_key: "ed25519-key".to_owned(),
            auth,
            store: StoreName::new_random(),
            passphrase: Some("store_passphrase_secret".to_owned()),
        }
    }

    fn matrix() -> StoredAuth {
        StoredAuth::Matrix {
            access_token: "syt_access_secret".into(),
            refresh_token: Some("syr_refresh_secret".into()),
        }
    }

    fn oauth() -> StoredAuth {
        StoredAuth::OAuth {
            client_id: "client-123".into(),
            access_token: "oat_access_secret".into(),
            refresh_token: Some("ort_refresh_secret".into()),
        }
    }

    #[test]
    fn round_trips_matrix_and_oauth() {
        for auth in [matrix(), oauth()] {
            let original = session(auth);
            let secret = String::try_from(&original).unwrap();
            let restored = StoredSession::try_from(secret.as_str()).unwrap();
            assert_eq!(restored, original);
        }
    }

    #[test]
    fn a_store_name_is_matrix_or_matrix_and_letters_and_digits() {
        for name in ["matrix", "matrix-a", "matrix-Ab12"] {
            assert_eq!(StoreName::try_from(name.to_owned()).unwrap().as_str(), name);
        }
        for name in [
            "",
            ".",
            "..",
            "/",
            "/tmp",
            "matrix/..",
            "matrix-",
            "matrix-..",
            "matrix-a/b",
            "matrix-a\\b",
            "matrix-a.b",
            "../matrix",
            "other",
            "Matrix",
        ] {
            assert_eq!(StoreName::try_from(name.to_owned()), Err(InvalidStoreName), "{name:?}");
        }
    }

    #[test]
    fn new_store_names_are_valid_and_never_the_same() {
        let first = StoreName::new_random();
        let second = StoreName::new_random();
        assert_ne!(first, second);
        assert_eq!(StoreName::try_from(first.as_str().to_owned()), Ok(first));
    }

    #[test]
    fn a_session_stored_without_a_store_names_matrix() {
        let mut stored: serde_json::Value =
            serde_json::from_str(&String::try_from(&session(matrix())).unwrap()).unwrap();
        stored.as_object_mut().unwrap().remove("store");
        stored.as_object_mut().unwrap().remove("passphrase");
        let read = StoredSession::try_from(stored.to_string().as_str()).unwrap();
        assert_eq!(read.store.as_str(), "matrix");
        assert_eq!(read.passphrase, None);
    }

    #[test]
    fn corrupt_secret_is_an_error() {
        StoredSession::try_from("{").unwrap_err();
        StoredSession::try_from("{}").unwrap_err();
    }

    #[test]
    fn debug_redacts_tokens() {
        for auth in [matrix(), oauth()] {
            let shown = format!("{:?}", session(auth));
            for secret in ["access_secret", "refresh_secret", "passphrase_secret"] {
                assert!(!shown.contains(secret), "{shown}");
            }
            assert!(shown.contains("<redacted>"));
        }
    }
}
