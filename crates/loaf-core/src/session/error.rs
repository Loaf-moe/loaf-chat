//! Every way discovery and signing in can fail, as types a UI matches on.
//! Each outcome a UI would handle differently has its own variant; anything
//! without one still arrives whole.

use core::time::Duration;

use crate::ports::auth_browser::AuthBrowserError;
use crate::ports::secret_store::SecretStoreError;
use crate::rooms::SyncSetupError;

/// Why `discover` found no server.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscoverError {
    /// The input holds no plausible host; nothing was sent.
    #[error("that isn't a server name")]
    NotAServer,
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// An account has signed in since the `SignedOut` handle was handed out.
    #[error("an account is already signed in")]
    NotSignedOut,
}

/// Why a password sign-in didn't sign in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    /// The sign-in didn't start.
    #[error(transparent)]
    NotStarted(#[from] NotStarted),
    /// A field was empty, so nothing was sent.
    #[error("enter a username and password")]
    Empty(EmptyFields),
    /// `M_FORBIDDEN`.
    #[error("wrong username or password")]
    WrongPassword,
    /// `M_INVALID_USERNAME`.
    #[error("that isn't a valid username")]
    InvalidUsername,
    /// The username is a full id on another server, so nothing was sent.
    #[error("{user} lives on {server}")]
    OtherServer {
        /// The full id typed.
        user: String,
        /// The server it lives on.
        server: String,
    },
    /// The account can't sign in, whatever the password.
    #[error(transparent)]
    Account(#[from] AccountError),
    /// `M_LIMIT_EXCEEDED`: try again after `retry_after`, whole seconds and at least one.
    #[error("too many attempts; try again in {} s", retry_after.as_secs())]
    RateLimited { retry_after: Duration },
    /// Any other answer, kept whole.
    #[error("sign-in refused: {0}")]
    Refused(Refusal),
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server may have accepted, but nothing was kept and any token was logged out.
    #[error(transparent)]
    CouldntFinish(#[from] FinishError),
}

/// Why a browser sign-in didn't sign in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowserError {
    /// The sign-in didn't start.
    #[error(transparent)]
    NotStarted(#[from] NotStarted),
    /// The person closed the browser.
    #[error("the browser was closed")]
    Cancelled,
    /// The platform couldn't open a browser for the page; `message` says why.
    #[error("the browser couldn't be opened: {message}")]
    BrowserDidntOpen { message: String },
    /// The person declined on the provider's page (OAuth `access_denied`).
    #[error("sign-in was declined")]
    Declined,
    /// The server wouldn't register loaf as an OAuth client: it doesn't offer
    /// dynamic registration, or it refused loaf's metadata.
    #[error("the server wouldn't register this app")]
    RegistrationRefused,
    /// The account can't sign in, whichever way it tries.
    #[error(transparent)]
    Account(#[from] AccountError),
    /// The server refused what the provider sent back: a login token or
    /// authorization code, or a callback that doesn't match the request.
    #[error("the provider didn't finish signing in")]
    ProviderDidntFinish,
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server may have accepted, but nothing was kept and any token was logged out.
    #[error(transparent)]
    CouldntFinish(#[from] FinishError),
}

impl From<AuthBrowserError> for BrowserError {
    fn from(error: AuthBrowserError) -> Self {
        match error {
            AuthBrowserError::Cancelled => Self::Cancelled,
            AuthBrowserError::CouldntOpen { message } => Self::BrowserDidntOpen { message },
        }
    }
}

/// Why the account's display name didn't load.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    /// The account has been signed out since its handle was handed out.
    #[error("this account has been signed out")]
    SignedOut,
    /// The server gave no Matrix answer.
    #[error(transparent)]
    CouldntReach(#[from] Unreachable),
    /// The server's answer, kept whole.
    #[error("profile refused: {0}")]
    Refused(Refusal),
    /// matrix-sdk failed on this device; `message` is its own text.
    #[error("couldn't load the profile: {message}")]
    Sdk { message: String },
}

/// Why a sign-in didn't start, the same for every way of signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotStarted {
    /// Another sign-in was under way.
    #[error("another sign-in is running")]
    Busy,
    /// An account is signed in.
    #[error("an account is already signed in")]
    NotSignedOut,
}

/// A server's refusal that has no variant of its own, kept whole.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} ({code})")]
pub struct Refusal {
    /// The Matrix `errcode`, custom codes included, or the HTTP status for
    /// a body that isn't a Matrix error.
    pub code: String,
    /// The server's own text, or the status's reason.
    pub message: String,
}

/// Which fields of a password sign-in were empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyFields {
    /// Only the username, once trimmed.
    Username,
    /// Only the password.
    Password,
    /// The username and the password.
    Both,
}

impl EmptyFields {
    /// Which of `user` (trimmed) and `password` are empty; `None` when neither is.
    #[must_use]
    pub fn of(user: &str, password: &str) -> Option<Self> {
        match (user.trim().is_empty(), password.is_empty()) {
            (true, true) => Some(Self::Both),
            (true, false) => Some(Self::Username),
            (false, true) => Some(Self::Password),
            (false, false) => None,
        }
    }
}

/// Why text isn't a user id like `@alice:example.org`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidUserId {
    /// It doesn't start with `@`, as a plain username doesn't.
    #[error("a user id starts with @")]
    MissingAt,
    /// Nothing between the `@` and the colon.
    #[error("a user id has a username before the colon")]
    EmptyUsername,
    /// No colon, or nothing after it.
    #[error("a user id ends with a colon and the server's name")]
    MissingServer,
    /// Whitespace somewhere inside it.
    #[error("a user id has no spaces")]
    HasSpaces,
}

/// What the server said about the account itself, the same for every way of
/// signing in.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccountError {
    /// `M_USER_DEACTIVATED`: the account is gone for good.
    #[error("this account has been deactivated")]
    Deactivated,
    /// `M_USER_LOCKED`: the server's admins locked it; it may be unlocked.
    #[error("this account is locked")]
    Locked,
    /// `M_RESOURCE_LIMIT_EXCEEDED`: the server is at a limit, such as its
    /// monthly active users; `admin_contact` is a URI for its admins.
    #[error("the server is at its limit; contact {admin_contact}")]
    ServerFull { admin_contact: String },
}

/// Why the server gave no Matrix answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unreachable {
    /// No connection: the name didn't resolve, nothing answered, or TLS failed.
    #[error("couldn't connect to the server")]
    Connect,
    /// The server didn't answer in time.
    #[error("the server didn't answer in time")]
    Timeout,
    /// Something answered, but not with a Matrix answer loaf could read: a
    /// web server that isn't a homeserver, or a malformed reply.
    #[error("that isn't a Matrix server")]
    NotMatrix,
    /// The server answered with an error status, such as a 502 from its proxy.
    #[error("the server answered with HTTP {code}")]
    Status { code: u16 },
}

/// Why a sign-in the server may have accepted couldn't be kept on this device.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FinishError {
    /// matrix-sdk failed on this device: opening its store or setting up the
    /// session in it. `message` is its own text.
    #[error("couldn't set up the session on this device: {message}")]
    Sdk { message: String },
    /// The platform's secret store wouldn't take the session.
    #[error("couldn't store the session: {0}")]
    Secrets(#[from] SecretStoreError),
}

/// Why the session stored on this device didn't sign in when the core
/// started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RestoreError {
    /// The platform's secret store errored reading the session or its
    /// passphrase.
    #[error("couldn't read the stored session: {0}")]
    SecretStore(#[from] SecretStoreError),
    /// The stored session isn't one this version can read. `message` says
    /// how and where it failed to parse (cut short, not JSON, or the wrong
    /// shape, with line and column) or the rule matrix-sdk says its user id
    /// breaks. It never holds a value from the session, which carries the
    /// tokens.
    #[error("the stored session is unreadable: {message}")]
    Unreadable { message: String },
    /// The session is stored, but the passphrase of its store isn't.
    #[error("the stored session's store passphrase is missing")]
    NoPassphrase,
    /// The Matrix store wouldn't open or take the session; `message` is
    /// matrix-sdk's own text.
    #[error("the Matrix store wouldn't restore the session: {message}")]
    WontRestore { message: String },
    /// The Matrix store opened without the stored session's keys.
    #[error("the Matrix store doesn't hold the stored session's keys")]
    KeysMissing,
    /// The sync couldn't be set up on the restored store; `message` is its
    /// whole text.
    #[error("{message}")]
    SyncSetup { message: String },
}

impl RestoreError {
    /// Whether this device's data stays, so a later launch may restore the
    /// session: the secret store may be locked for now, and the Matrix store
    /// may be busy, held by another copy of the app or out of space. Signing
    /// in meanwhile wipes that data.
    #[must_use]
    pub const fn keeps_local_data(&self) -> bool {
        matches!(self, Self::SecretStore(_) | Self::SyncSetup { message: _ })
    }
}

impl From<SyncSetupError> for RestoreError {
    /// The sync couldn't be set up on the restored store.
    fn from(error: SyncSetupError) -> Self {
        Self::SyncSetup {
            message: error.to_string(),
        }
    }
}

impl From<SyncSetupError> for FinishError {
    /// The sync couldn't be set up in the session's store.
    fn from(error: SyncSetupError) -> Self {
        Self::Sdk {
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_sync_that_wont_set_up_names_sync_and_the_cause() {
        let error = FinishError::from(SyncSetupError::new(&"database is locked"));
        assert_eq!(
            error.to_string(),
            "couldn't set up the session on this device: couldn't set up sync on the account's store: database is locked"
        );
    }

    #[test]
    fn empty_fields_name_what_was_empty() {
        assert_eq!(EmptyFields::of(" ", "pw"), Some(EmptyFields::Username));
        assert_eq!(EmptyFields::of("alice", ""), Some(EmptyFields::Password));
        assert_eq!(EmptyFields::of("", ""), Some(EmptyFields::Both));
        assert_eq!(EmptyFields::of("alice", "pw"), None);
    }
}
