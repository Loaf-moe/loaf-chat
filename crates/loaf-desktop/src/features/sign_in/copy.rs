//! What the sign-in screens say for each answer from the core. Labels and
//! headers are lowercase; sentences are capitalised and punctuated.

use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::{
    AccountError, BrowserError, DiscoverError, EmptyFields, FinishError, NotStarted, PasswordError, Refusal,
    RestoreError, Unreachable, UserId, Username,
};

/// A sign-in already running.
const BUSY: &str = "Already signing in.";
/// Signed in already.
const ALREADY_SIGNED_IN: &str = "You're already signed in.";

/// The way to the server field.
pub const ANOTHER_SERVER: &str = "use another server";
/// The way to the password form.
pub const USE_A_PASSWORD: &str = "use a password";
/// The title of a failed browser sign-in's banner.
pub const COULDNT_SIGN_IN: &str = "couldn't sign in";
/// Why a server that answers can't be used.
pub const NO_WAY_IN: &str = "It offers no way in that loaf supports.";

/// The heading naming the server being signed in to.
#[must_use]
pub fn sign_in_to(name: &str) -> String {
    format!("sign in to {name}")
}

/// The line while `name` is being looked up.
#[must_use]
pub fn looking_for(name: &str) -> String {
    format!("looking for {name}")
}

/// The hint once `name` is found.
#[must_use]
pub fn found(name: &str) -> String {
    format!("Found {name}.")
}

/// The line while the browser step runs at `provider`.
#[must_use]
pub fn finish_on(provider: &str) -> String {
    format!("Sign in on {provider}, then come back here.")
}

/// The button that signs in through `provider`'s browser sign-in.
#[must_use]
pub fn continue_with(provider: &str) -> String {
    format!("continue with {provider}")
}

/// The banner title for a server with no way in.
#[must_use]
pub fn cant_sign_in_to(name: &str) -> String {
    format!("can't sign in to {name}")
}

/// Why a server gave no answer, as a sentence.
#[must_use]
pub fn unreachable_cause(cause: Unreachable) -> String {
    match cause {
        Unreachable::Connect | Unreachable::Timeout => "Check your connection, then try again.".to_owned(),
        Unreachable::NotMatrix => "It isn't answering as a Matrix server.".to_owned(),
        Unreachable::Status { code } => format!("It answered with error {code}."),
    }
}

/// What to say, in one sentence, when `name` couldn't be found or used.
#[must_use]
pub fn discover_error(name: &str, error: &DiscoverError) -> String {
    match error {
        DiscoverError::NotAServer => "That doesn't look like a server.".to_owned(),
        DiscoverError::CouldntReach(cause) => couldnt_reach(name, *cause),
        DiscoverError::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// The banner's title and body when `name` couldn't be found or used.
#[must_use]
pub fn discover_banner(name: &str, error: &DiscoverError) -> (String, String) {
    match error {
        DiscoverError::CouldntReach(cause) => (format!("can't reach {name}"), unreachable_cause(*cause)),
        DiscoverError::NotAServer => (format!("can't use {name}"), discover_error(name, error)),
        DiscoverError::NotSignedOut => (cant_sign_in_to(name), ALREADY_SIGNED_IN.to_owned()),
    }
}

/// The banner's title and body when the stored session didn't restore.
#[must_use]
pub fn restore_banner(error: &RestoreError) -> (String, String) {
    (
        "couldn't restore your session".to_owned(),
        format!("{} {}", restore_cause(error), restore_ending(error)),
    )
}

/// What to say when a password sign-in to `name` as `username` failed.
#[must_use]
pub fn password_error(name: &str, username: &str, error: &PasswordError) -> String {
    match error {
        PasswordError::NotStarted(why) => not_started(*why),
        PasswordError::Empty(EmptyFields::Username) => "Enter your username.".to_owned(),
        PasswordError::Empty(EmptyFields::Password) => "Enter your password.".to_owned(),
        PasswordError::Empty(EmptyFields::Both) => "Enter your username and password.".to_owned(),
        PasswordError::WrongPassword => format!("That password is wrong for {}.", user_id(name, username)),
        PasswordError::InvalidUsername => format!("That username isn't valid on {name}."),
        PasswordError::OtherServer { user, server } => {
            format!("{user} is a {server} account. Sign in to {server} to use it.")
        }
        PasswordError::Account(account) => account_error(name, account),
        PasswordError::RateLimited { retry_after: _ } => "Too many tries. Wait a moment, then try again.".to_owned(),
        PasswordError::Refused(Refusal { code, message }) => {
            format!("{name} refused the sign-in: {message} ({code}).")
        }
        PasswordError::CouldntReach(cause) => couldnt_reach(name, *cause),
        PasswordError::CouldntFinish(finish) => finish_error(finish),
    }
}

/// What to say when a browser sign-in to `name` through `provider` failed;
/// nothing for a browser the person closed.
#[must_use]
pub fn browser_error(name: &str, provider: &str, error: &BrowserError) -> Option<String> {
    let copy = match error {
        BrowserError::Cancelled => return None,
        BrowserError::NotStarted(why) => not_started(*why),
        BrowserError::BrowserDidntOpen { message: _ } => "Couldn't open your browser.".to_owned(),
        BrowserError::Declined => format!("Sign-in was declined on {provider}."),
        BrowserError::RegistrationRefused => format!("{name} doesn't let loaf sign in through the browser."),
        BrowserError::Account(account) => account_error(name, account),
        BrowserError::ProviderDidntFinish => format!("{provider} didn't finish signing you in."),
        BrowserError::CouldntReach(cause) => couldnt_reach(name, *cause),
        BrowserError::CouldntFinish(finish) => finish_error(finish),
    };
    Some(copy)
}

/// The host the lookup line names: a user id's server, else the text.
#[must_use]
pub fn lookup_host(text: &str) -> String {
    UserId::try_from(text).map_or_else(|_| text.trim().to_owned(), |user| user.server_name().to_owned())
}

/// The username a typed user id fills in: the whole id.
#[must_use]
pub fn username_prefill(text: &str) -> Option<String> {
    UserId::try_from(text).ok().map(|user| user.as_str().to_owned())
}

/// The full id for `username` on `name`, as the server reads it: the `@` is
/// optional, and a typed server is kept.
fn user_id(name: &str, username: &str) -> String {
    Username::parse(username).map_or_else(|| username.trim().to_owned(), |username| username.full_id(name))
}

/// Why a sign-in didn't start.
fn not_started(why: NotStarted) -> String {
    match why {
        NotStarted::Busy => BUSY.to_owned(),
        NotStarted::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// "Can't reach <name>. <cause>".
fn couldnt_reach(name: &str, cause: Unreachable) -> String {
    format!("Can't reach {name}. {}", unreachable_cause(cause))
}

/// What the server said about the account.
fn account_error(name: &str, error: &AccountError) -> String {
    match error {
        AccountError::Deactivated => "This account has been deactivated.".to_owned(),
        AccountError::Locked => format!("This account is locked. Ask {name}'s admin to unlock it."),
        AccountError::ServerFull { admin_contact } => format!("{name} is full right now. Contact {admin_contact}."),
    }
}

/// Why the stored session didn't restore, as a sentence.
fn restore_cause(error: &RestoreError) -> String {
    match error {
        RestoreError::SecretStore(SecretStoreError::Unavailable) => {
            "Your keychain is locked or not running.".to_owned()
        }
        RestoreError::SecretStore(SecretStoreError::Denied) => "Keychain access was denied.".to_owned(),
        RestoreError::SecretStore(SecretStoreError::Other { message }) => format!("Your keychain failed: {message}."),
        RestoreError::SyncSetup { message } => sentence(message),
        RestoreError::Unreadable { message } => format!("The saved session is unreadable: {message}."),
        RestoreError::NoPassphrase => "The saved session is missing its store's passphrase.".to_owned(),
        RestoreError::WontRestore { message } => format!("The saved session's store wouldn't restore: {message}."),
        RestoreError::KeysMissing => "The saved session's store is missing its encryption keys.".to_owned(),
    }
}

/// What to do next, by whether the stored session's data is still on this
/// device.
const fn restore_ending(error: &RestoreError) -> &'static str {
    if error.keeps_local_data() {
        "Reopen loaf to try again. Any sign-in attempt erases this device's data and encryption keys."
    } else {
        "Its data was deleted from this device. Sign in again."
    }
}

/// `text` as a sentence: its first letter capitalised, and a full stop.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(char::to_uppercase).into_iter().flatten();
    format!("{}{}.", first.collect::<String>(), chars.as_str())
}

/// Why an accepted sign-in couldn't be kept on this device.
fn finish_error(error: &FinishError) -> String {
    match error {
        FinishError::Sdk { message } => format!("Couldn't set up this device: {message}."),
        FinishError::SyncSetup(error) => format!("Couldn't set up this device: {error}."),
        FinishError::Secrets(SecretStoreError::Unavailable) => {
            "Couldn't save your sign-in: your keychain is locked.".to_owned()
        }
        FinishError::Secrets(SecretStoreError::Denied) => {
            "Couldn't save your sign-in: keychain access was denied.".to_owned()
        }
        FinishError::Secrets(SecretStoreError::Other { message }) => format!("Couldn't save your sign-in: {message}."),
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use loaf_core::ports::secret_store::SecretStoreError;
    use loaf_core::session::{
        AccountError, BrowserError, DiscoverError, EmptyFields, FinishError, NotStarted, PasswordError, Refusal,
        RestoreError, Unreachable,
    };

    use super::*;

    const NAME: &str = "loaf.moe";

    #[test]
    fn unreachable_causes() {
        let connection = "Check your connection, then try again.";
        assert_eq!(unreachable_cause(Unreachable::Connect), connection);
        assert_eq!(unreachable_cause(Unreachable::Timeout), connection);
        assert_eq!(
            unreachable_cause(Unreachable::NotMatrix),
            "It isn't answering as a Matrix server."
        );
        assert_eq!(
            unreachable_cause(Unreachable::Status { code: 502 }),
            "It answered with error 502."
        );
    }

    #[test]
    fn discover_errors() {
        assert_eq!(
            discover_error(NAME, &DiscoverError::NotAServer),
            "That doesn't look like a server."
        );
        assert_eq!(
            discover_error(NAME, &DiscoverError::CouldntReach(Unreachable::Connect)),
            "Can't reach loaf.moe. Check your connection, then try again."
        );
        assert_eq!(
            discover_error(NAME, &DiscoverError::NotSignedOut),
            "You're already signed in."
        );
    }

    #[test]
    fn discover_banners() {
        assert_eq!(
            discover_banner(NAME, &DiscoverError::CouldntReach(Unreachable::NotMatrix)),
            (
                "can't reach loaf.moe".to_owned(),
                "It isn't answering as a Matrix server.".to_owned()
            )
        );
        assert_eq!(
            discover_banner(NAME, &DiscoverError::NotAServer),
            (
                "can't use loaf.moe".to_owned(),
                "That doesn't look like a server.".to_owned()
            )
        );
        assert_eq!(
            discover_banner(NAME, &DiscoverError::NotSignedOut),
            (
                "can't sign in to loaf.moe".to_owned(),
                "You're already signed in.".to_owned()
            )
        );
    }

    #[test]
    fn password_errors() {
        let cases = [
            (PasswordError::NotStarted(NotStarted::Busy), "Already signing in."),
            (
                PasswordError::NotStarted(NotStarted::NotSignedOut),
                "You're already signed in.",
            ),
            (PasswordError::Empty(EmptyFields::Username), "Enter your username."),
            (PasswordError::Empty(EmptyFields::Password), "Enter your password."),
            (
                PasswordError::Empty(EmptyFields::Both),
                "Enter your username and password.",
            ),
            (
                PasswordError::WrongPassword,
                "That password is wrong for @chris:loaf.moe.",
            ),
            (PasswordError::InvalidUsername, "That username isn't valid on loaf.moe."),
            (
                PasswordError::Account(AccountError::Deactivated),
                "This account has been deactivated.",
            ),
            (
                PasswordError::Account(AccountError::Locked),
                "This account is locked. Ask loaf.moe's admin to unlock it.",
            ),
            (
                PasswordError::Account(AccountError::ServerFull {
                    admin_contact: "mailto:a@b".to_owned(),
                }),
                "loaf.moe is full right now. Contact mailto:a@b.",
            ),
            (
                PasswordError::RateLimited {
                    retry_after: Duration::from_secs(3),
                },
                "Too many tries. Wait a moment, then try again.",
            ),
            (
                PasswordError::Refused(Refusal {
                    code: "M_UNKNOWN".to_owned(),
                    message: "nope".to_owned(),
                }),
                "loaf.moe refused the sign-in: nope (M_UNKNOWN).",
            ),
            (
                PasswordError::CouldntReach(Unreachable::Timeout),
                "Can't reach loaf.moe. Check your connection, then try again.",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Sdk {
                    message: "disk full".to_owned(),
                }),
                "Couldn't set up this device: disk full.",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable)),
                "Couldn't save your sign-in: your keychain is locked.",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Denied)),
                "Couldn't save your sign-in: keychain access was denied.",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Other {
                    message: "odd".to_owned(),
                })),
                "Couldn't save your sign-in: odd.",
            ),
            (
                PasswordError::OtherServer {
                    user: "@chris:matrix.org".to_owned(),
                    server: "matrix.org".to_owned(),
                },
                "@chris:matrix.org is a matrix.org account. Sign in to matrix.org to use it.",
            ),
        ];
        for (error, copy) in cases {
            assert_eq!(password_error(NAME, "chris", &error), copy, "{error:?}");
        }
    }

    #[test]
    fn a_wrong_password_names_the_id_as_the_server_reads_it() {
        for (typed, id) in [
            ("chris", "@chris:loaf.moe"),
            ("@chris", "@chris:loaf.moe"),
            ("chris:loaf.moe", "@chris:loaf.moe"),
            ("@chris:loaf.moe", "@chris:loaf.moe"),
        ] {
            assert_eq!(
                password_error(NAME, typed, &PasswordError::WrongPassword),
                format!("That password is wrong for {id}."),
                "{typed}"
            );
        }
    }

    #[test]
    fn a_wrong_password_names_a_typed_user_id_as_typed() {
        assert_eq!(
            password_error(NAME, " @sam:matrix.org ", &PasswordError::WrongPassword),
            "That password is wrong for @sam:matrix.org."
        );
    }

    #[test]
    fn browser_errors() {
        let cases = [
            (BrowserError::NotStarted(NotStarted::Busy), Some("Already signing in.")),
            (
                BrowserError::NotStarted(NotStarted::NotSignedOut),
                Some("You're already signed in."),
            ),
            (BrowserError::Cancelled, None),
            (
                BrowserError::BrowserDidntOpen {
                    message: "no browser".to_owned(),
                },
                Some("Couldn't open your browser."),
            ),
            (BrowserError::Declined, Some("Sign-in was declined on GitHub.")),
            (
                BrowserError::RegistrationRefused,
                Some("loaf.moe doesn't let loaf sign in through the browser."),
            ),
            (
                BrowserError::Account(AccountError::Deactivated),
                Some("This account has been deactivated."),
            ),
            (
                BrowserError::ProviderDidntFinish,
                Some("GitHub didn't finish signing you in."),
            ),
            (
                BrowserError::CouldntReach(Unreachable::Status { code: 503 }),
                Some("Can't reach loaf.moe. It answered with error 503."),
            ),
            (
                BrowserError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable)),
                Some("Couldn't save your sign-in: your keychain is locked."),
            ),
        ];
        for (error, copy) in cases {
            assert_eq!(browser_error(NAME, "GitHub", &error).as_deref(), copy, "{error:?}");
        }
    }

    #[test]
    fn restore_banners() {
        let kept = "Reopen loaf to try again. Any sign-in attempt erases this device's data and encryption keys.";
        let deleted = "Its data was deleted from this device. Sign in again.";
        let cases = [
            (
                RestoreError::SecretStore(SecretStoreError::Unavailable),
                format!("Your keychain is locked or not running. {kept}"),
            ),
            (
                RestoreError::SecretStore(SecretStoreError::Denied),
                format!("Keychain access was denied. {kept}"),
            ),
            (
                RestoreError::SecretStore(SecretStoreError::Other {
                    message: "odd".to_owned(),
                }),
                format!("Your keychain failed: odd. {kept}"),
            ),
            (
                RestoreError::SyncSetup {
                    message: "couldn't set up sync on the account's store: database is locked".to_owned(),
                },
                format!("Couldn't set up sync on the account's store: database is locked. {kept}"),
            ),
            (
                RestoreError::Unreadable {
                    message: "EOF while parsing".to_owned(),
                },
                format!("The saved session is unreadable: EOF while parsing. {deleted}"),
            ),
            (
                RestoreError::NoPassphrase,
                format!("The saved session is missing its store's passphrase. {deleted}"),
            ),
            (
                RestoreError::WontRestore {
                    message: "bad cipher".to_owned(),
                },
                format!("The saved session's store wouldn't restore: bad cipher. {deleted}"),
            ),
            (
                RestoreError::KeysMissing,
                format!("The saved session's store is missing its encryption keys. {deleted}"),
            ),
        ];
        for (error, body) in cases {
            assert_eq!(
                restore_banner(&error),
                ("couldn't restore your session".to_owned(), body),
                "{error:?}"
            );
        }
    }

    #[test]
    fn lookup_host_reads_user_ids() {
        assert_eq!(lookup_host(" @sam:matrix.org\n"), "matrix.org");
        assert_eq!(lookup_host("https://x.org/a"), "https://x.org/a");
        assert_eq!(lookup_host("  matrix.org "), "matrix.org");
    }

    #[test]
    fn username_prefill_keeps_whole_ids() {
        assert_eq!(
            username_prefill(" @sam:matrix.org\n").as_deref(),
            Some("@sam:matrix.org")
        );
        assert_eq!(username_prefill("sam"), None);
        assert_eq!(username_prefill("matrix.org"), None);
    }
}
