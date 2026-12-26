//! The account's own profile, as the profile card shows it: kept with the
//! store so it is there at once, and asked of the server when the sync says
//! it may have changed.

use alloc::sync::Arc;

use eyeball::{SharedObservable, Subscriber};
use tokio::sync::Mutex as AsyncMutex;

use super::UserId;
use super::sdk::MatrixClient;
use crate::rooms::name_or_local_part;

/// The account's profile as last known.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    /// The account's display name; `None` until one is known, or when the
    /// account has none.
    pub display_name: Option<String>,
}

impl Profile {
    /// The name the account `user`, whose profile this is, shows: its
    /// display name when something in it shows, or its user id's local part.
    #[must_use]
    pub fn shown_name<'profile>(&'profile self, user: &'profile UserId) -> &'profile str {
        name_or_local_part(self.display_name.as_deref(), user)
    }
}

/// The account's profile now and as it changes.
pub struct Profiles {
    /// The profile, as [`AccountProfile`] publishes it.
    profiles: Subscriber<Profile>,
}

impl Profiles {
    /// The profile now.
    #[must_use]
    pub fn get(&self) -> Profile {
        self.profiles.get()
    }

    /// The current profile at once on the first call; each later call waits
    /// for a change. `None` once the profile has ended with its sign-in.
    pub async fn next(&mut self) -> Option<Profile> {
        self.profiles.next().await
    }
}

/// The signed-in account's profile: what is published, and the asks that
/// keep it current. Held beside the signed-in client; the sync says when to
/// ask.
#[derive(Clone)]
pub(crate) struct AccountProfile {
    /// Who asks, and whose store keeps the answer.
    client: MatrixClient,
    /// The profile as last known.
    profile: SharedObservable<Profile>,
    /// Held for the whole of an ask, so asks answer in the order sent.
    one_at_a_time: Arc<AsyncMutex<()>>,
}

impl AccountProfile {
    /// The profile of `client`'s account, starting from the display name
    /// kept with its store.
    pub(crate) async fn load(client: &MatrixClient) -> Self {
        Self {
            profile: SharedObservable::new(Profile {
                display_name: client.kept_display_name().await,
            }),
            client: client.clone(),
            one_at_a_time: Arc::default(),
        }
    }

    /// The profile now and as it changes.
    pub(crate) fn profiles(&self) -> Profiles {
        Profiles {
            profiles: self.profile.subscribe_reset(),
        }
    }

    /// Asks the server for the display name and, when it differs from the
    /// one known, keeps it with the store and publishes it. A blank name
    /// reads as none. A failed ask is logged and changes nothing.
    pub(crate) async fn ask(self) {
        let _one_at_a_time = self.one_at_a_time.lock().await;
        let display_name = match self.client.display_name().await {
            Ok(name) => name.filter(|name| !name.trim().is_empty()),
            Err(error) => {
                tracing::warn!(%error, "couldn't ask the server for the account's display name");
                return;
            }
        };
        if self.profile.get().display_name != display_name {
            self.keep(display_name).await;
        }
    }

    /// Keeps `display_name` with the store and then publishes it. A store
    /// that won't take it is logged and the profile left as it was, so the
    /// next ask writes the same name again.
    async fn keep(&self, display_name: Option<String>) {
        match self.client.keep_display_name(display_name.as_deref()).await {
            Ok(()) => {
                self.profile.set(Profile { display_name });
            }
            Err(error) => tracing::warn!(%error, "couldn't keep the account's display name"),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn an_account_shows_its_display_name_or_its_local_part() {
        let user = UserId::try_from("@alice:loaf.example").unwrap();
        let named = Profile {
            display_name: Some("Alice".to_owned()),
        };
        assert_eq!(named.shown_name(&user), "Alice");
        assert_eq!(Profile::default().shown_name(&user), "alice");
        let invisible = Profile {
            display_name: Some("\u{200B}".to_owned()),
        };
        assert_eq!(invisible.shown_name(&user), "alice");
    }
}
