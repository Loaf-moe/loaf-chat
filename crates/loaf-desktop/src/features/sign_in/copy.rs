//! What the sign-in screens say for each answer from the core.

use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::{
    AccountError, BrowserError, DiscoverError, EmptyFields, FinishError, NotStarted, PasswordError, Refusal,
    Unreachable, UserId,
};

/// A sign-in already running.
const BUSY: &str = "already signing in";
/// Signed in already.
const ALREADY_SIGNED_IN: &str = "you're already signed in";

/// The link to the server field.
pub const ANOTHER_SERVER: &str = "use another server";

/// The line while `name` is being looked up.
#[must_use]
pub fn looking_for(name: &str) -> String {
    format!("looking for {name}…")
}

/// The line naming the server being signed in to.
#[must_use]
pub fn to_server(name: &str) -> String {
    format!("to {name}")
}

/// The button that signs in through `provider`'s browser sign-in.
#[must_use]
pub fn continue_with(provider: &str) -> String {
    format!("continue with {provider}")
}

/// Why a server gave no answer, as the end of a sentence.
#[must_use]
pub fn unreachable_cause(cause: Unreachable) -> String {
    match cause {
        Unreachable::Connect => "check your connection?".to_owned(),
        Unreachable::Timeout => "it took too long to answer.".to_owned(),
        Unreachable::NotMatrix => "it isn't answering as a Matrix server.".to_owned(),
        Unreachable::Status { code } => format!("it answered with error {code}."),
    }
}

/// What to say when `name` couldn't be found or used.
#[must_use]
pub fn discover_error(name: &str, error: &DiscoverError) -> String {
    match error {
        DiscoverError::NotAServer => "that doesn't look like a server".to_owned(),
        DiscoverError::CouldntReach(cause) => couldnt_reach(name, *cause),
        DiscoverError::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// What to say when a password sign-in to `name` failed.
#[must_use]
pub fn password_error(name: &str, error: &PasswordError) -> String {
    match error {
        PasswordError::NotStarted(why) => not_started(*why),
        PasswordError::Empty(EmptyFields::Username) => "enter your username".to_owned(),
        PasswordError::Empty(EmptyFields::Password) => "enter your password".to_owned(),
        PasswordError::Empty(EmptyFields::Both) => "enter your username and password".to_owned(),
        PasswordError::WrongPassword => "that username and password don't match".to_owned(),
        PasswordError::InvalidUsername => format!("that username isn't valid on {name}"),
        PasswordError::Account(account) => account_error(name, account),
        PasswordError::RateLimited { retry_after: _ } => "too many tries, so take a breather".to_owned(),
        PasswordError::Refused(Refusal { code, message }) => format!("{name} said no: {message} ({code})"),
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
        BrowserError::BrowserDidntOpen { message: _ } => "couldn't open your browser".to_owned(),
        BrowserError::Declined => format!("sign-in was declined on {provider}"),
        BrowserError::RegistrationRefused => format!("{name} doesn't let loaf sign in through the browser"),
        BrowserError::Account(account) => account_error(name, account),
        BrowserError::ProviderDidntFinish => format!("{provider} didn't finish signing you in. try again?"),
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

/// Why a sign-in didn't start.
fn not_started(why: NotStarted) -> String {
    match why {
        NotStarted::Busy => BUSY.to_owned(),
        NotStarted::NotSignedOut => ALREADY_SIGNED_IN.to_owned(),
    }
}

/// "couldn't reach <name>. <cause>".
fn couldnt_reach(name: &str, cause: Unreachable) -> String {
    format!("couldn't reach {name}. {}", unreachable_cause(cause))
}

/// What the server said about the account.
fn account_error(name: &str, error: &AccountError) -> String {
    match error {
        AccountError::Deactivated => "this account has been deactivated".to_owned(),
        AccountError::Locked => format!("this account is locked. ask {name}'s admin"),
        AccountError::ServerFull { admin_contact } => format!("{name} is full right now. contact {admin_contact}"),
    }
}

/// Why an accepted sign-in couldn't be kept on this device.
fn finish_error(error: &FinishError) -> String {
    match error {
        FinishError::Sdk { message } => format!("couldn't set up this device: {message}"),
        FinishError::Secrets(SecretStoreError::Unavailable) => {
            "couldn't save your sign-in: your keychain is locked".to_owned()
        }
        FinishError::Secrets(SecretStoreError::Denied) => {
            "couldn't save your sign-in: keychain access was denied".to_owned()
        }
        FinishError::Secrets(SecretStoreError::Other { message }) => format!("couldn't save your sign-in: {message}"),
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;

    use loaf_core::ports::secret_store::SecretStoreError;
    use loaf_core::session::{
        AccountError, BrowserError, DiscoverError, EmptyFields, FinishError, NotStarted, PasswordError, Refusal,
        Unreachable,
    };

    use super::*;

    const NAME: &str = "loaf.moe";

    #[test]
    fn unreachable_causes() {
        assert_eq!(unreachable_cause(Unreachable::Connect), "check your connection?");
        assert_eq!(unreachable_cause(Unreachable::Timeout), "it took too long to answer.");
        assert_eq!(
            unreachable_cause(Unreachable::NotMatrix),
            "it isn't answering as a Matrix server."
        );
        assert_eq!(
            unreachable_cause(Unreachable::Status { code: 502 }),
            "it answered with error 502."
        );
    }

    #[test]
    fn discover_errors() {
        assert_eq!(
            discover_error(NAME, &DiscoverError::NotAServer),
            "that doesn't look like a server"
        );
        assert_eq!(
            discover_error(NAME, &DiscoverError::CouldntReach(Unreachable::Connect)),
            "couldn't reach loaf.moe. check your connection?"
        );
        assert_eq!(
            discover_error(NAME, &DiscoverError::NotSignedOut),
            "you're already signed in"
        );
    }

    #[test]
    fn password_errors() {
        let cases = [
            (PasswordError::NotStarted(NotStarted::Busy), "already signing in"),
            (
                PasswordError::NotStarted(NotStarted::NotSignedOut),
                "you're already signed in",
            ),
            (PasswordError::Empty(EmptyFields::Username), "enter your username"),
            (PasswordError::Empty(EmptyFields::Password), "enter your password"),
            (
                PasswordError::Empty(EmptyFields::Both),
                "enter your username and password",
            ),
            (PasswordError::WrongPassword, "that username and password don't match"),
            (PasswordError::InvalidUsername, "that username isn't valid on loaf.moe"),
            (
                PasswordError::Account(AccountError::Deactivated),
                "this account has been deactivated",
            ),
            (
                PasswordError::Account(AccountError::Locked),
                "this account is locked. ask loaf.moe's admin",
            ),
            (
                PasswordError::Account(AccountError::ServerFull {
                    admin_contact: "mailto:a@b".to_owned(),
                }),
                "loaf.moe is full right now. contact mailto:a@b",
            ),
            (
                PasswordError::RateLimited {
                    retry_after: Duration::from_secs(3),
                },
                "too many tries, so take a breather",
            ),
            (
                PasswordError::Refused(Refusal {
                    code: "M_UNKNOWN".to_owned(),
                    message: "nope".to_owned(),
                }),
                "loaf.moe said no: nope (M_UNKNOWN)",
            ),
            (
                PasswordError::CouldntReach(Unreachable::Timeout),
                "couldn't reach loaf.moe. it took too long to answer.",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Sdk {
                    message: "disk full".to_owned(),
                }),
                "couldn't set up this device: disk full",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable)),
                "couldn't save your sign-in: your keychain is locked",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Denied)),
                "couldn't save your sign-in: keychain access was denied",
            ),
            (
                PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Other {
                    message: "odd".to_owned(),
                })),
                "couldn't save your sign-in: odd",
            ),
        ];
        for (error, copy) in cases {
            assert_eq!(password_error(NAME, &error), copy, "{error:?}");
        }
    }

    #[test]
    fn browser_errors() {
        let cases = [
            (BrowserError::NotStarted(NotStarted::Busy), Some("already signing in")),
            (
                BrowserError::NotStarted(NotStarted::NotSignedOut),
                Some("you're already signed in"),
            ),
            (BrowserError::Cancelled, None),
            (
                BrowserError::BrowserDidntOpen {
                    message: "no browser".to_owned(),
                },
                Some("couldn't open your browser"),
            ),
            (BrowserError::Declined, Some("sign-in was declined on GitHub")),
            (
                BrowserError::RegistrationRefused,
                Some("loaf.moe doesn't let loaf sign in through the browser"),
            ),
            (
                BrowserError::Account(AccountError::Deactivated),
                Some("this account has been deactivated"),
            ),
            (
                BrowserError::ProviderDidntFinish,
                Some("GitHub didn't finish signing you in. try again?"),
            ),
            (
                BrowserError::CouldntReach(Unreachable::Status { code: 503 }),
                Some("couldn't reach loaf.moe. it answered with error 503."),
            ),
            (
                BrowserError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable)),
                Some("couldn't save your sign-in: your keychain is locked"),
            ),
        ];
        for (error, copy) in cases {
            assert_eq!(browser_error(NAME, "GitHub", &error).as_deref(), copy, "{error:?}");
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
