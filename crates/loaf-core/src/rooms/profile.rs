//! The account's own profile, as the profile card shows it.

use eyeball::{SharedObservable, Subscriber};

/// The account's profile as last known.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    /// The account's display name; `None` until one is known, or when the
    /// account has none.
    pub display_name: Option<String>,
}

/// The account's profile now and as it changes.
pub struct Profiles {
    /// The profile, as the sync publishes it.
    profiles: Subscriber<Profile>,
}

impl Profiles {
    /// The profiles `profiles` publishes.
    pub(crate) const fn new(profiles: Subscriber<Profile>) -> Self {
        Self { profiles }
    }

    /// Profiles whose [`Self::next`] is `None` at once, for a sign-in that
    /// has ended. [`Self::get`] reads a profile with no name.
    pub(crate) fn ended() -> Self {
        Self::new(SharedObservable::new(Profile::default()).subscribe_reset())
    }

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
