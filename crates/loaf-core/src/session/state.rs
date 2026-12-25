//! The session's state and the handle each state carries. What can be done
//! signed out or signed in is reached only through that state's handle, and
//! a handle that outlived its state says so.

use alloc::sync::Arc;
use core::fmt;

use eyeball::Subscriber;

use super::error::{DiscoverError, Ended, ProfileError, RestoreError};
use super::lifecycle::Session;
use super::profile::Profiles;
#[cfg(any(test, feature = "test-support"))]
use super::sdk::{MatrixClient, Seam};
use super::sign_in::Server;
use super::stored::StoredSession;
use super::{DeviceId, UserId};
#[cfg(any(test, feature = "test-support"))]
use crate::calls::{CallError, extend_call_membership, forget_encryption, keep_call_audio, restart_delayed_leave};
use crate::rooms::Rooms;
#[cfg(any(test, feature = "test-support"))]
use crate::rooms::{RoomId, SpaceRow, kept_space_rows};
#[cfg(any(test, feature = "test-support"))]
use crate::test_support::SeamError;

/// Who is signed in on this device. A device id belongs to one sign-in, so
/// it tells that sign-in from any later one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Login {
    /// The account.
    user: UserId,
    /// The device this sign-in made.
    device: DeviceId,
    /// The device's ed25519 key.
    device_key: String,
}

impl Login {
    /// `user` signed in as `device`, whose ed25519 key is `device_key`.
    pub(crate) const fn new(user: UserId, device: DeviceId, device_key: String) -> Self {
        Self {
            user,
            device,
            device_key,
        }
    }

    /// The device this sign-in made.
    pub(crate) const fn device(&self) -> &DeviceId {
        &self.device
    }
}

impl From<StoredSession> for Login {
    /// Who `session` signs in, without its tokens.
    fn from(session: StoredSession) -> Self {
        Self::new(session.user, session.device, session.device_key)
    }
}

/// Whether an account is signed in on this device, as the session publishes
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoginState {
    /// Signed in as this login.
    SignedIn(Login),
    /// Signed out; holds why the stored session didn't restore at start,
    /// until a sign-in attempt starts or an account signs in.
    SignedOut(Option<RestoreError>),
}

/// Whether this device holds a signed-in account, with the handle for what
/// can be done in that state.
#[derive(Debug, Clone)]
pub enum SessionState {
    SignedOut(SignedOut),
    SignedIn(Account),
}

impl SessionState {
    /// The state `login` stands for, with its handle on `session`.
    fn new(session: Arc<Session>, login: LoginState) -> Self {
        match login {
            LoginState::SignedOut(_) => Self::SignedOut(SignedOut { session }),
            LoginState::SignedIn(login) => Self::SignedIn(Account { session, login }),
        }
    }
}

/// The session's state now and as it changes.
pub struct SessionStates {
    /// What the handles in each state act on.
    session: Arc<Session>,
    /// Who is signed in, as the session publishes it.
    logins: Subscriber<LoginState>,
}

impl SessionStates {
    /// The states of `session`, read from `logins`.
    pub(crate) const fn new(session: Arc<Session>, logins: Subscriber<LoginState>) -> Self {
        Self { session, logins }
    }

    /// The state now.
    #[must_use]
    pub fn get(&self) -> SessionState {
        SessionState::new(Arc::clone(&self.session), self.logins.get())
    }

    /// The current state at once on the first call; each later call waits
    /// for a change. `None` only once the session is gone, which holding
    /// this prevents.
    pub async fn next(&mut self) -> Option<SessionState> {
        let login = self.logins.next().await?;
        Some(SessionState::new(Arc::clone(&self.session), login))
    }
}

/// No account is signed in: signing in starts here.
#[derive(Clone)]
pub struct SignedOut {
    /// Discovers and signs in.
    session: Arc<Session>,
}

impl SignedOut {
    /// Finds the server `input` names (a server name, URL or full user id)
    /// and what it offers to sign in with.
    ///
    /// # Errors
    ///
    /// See [`DiscoverError`]; [`DiscoverError::NotSignedOut`] when an account
    /// has signed in since this handle was handed out.
    pub async fn discover(&self, input: &str) -> Result<Server, DiscoverError> {
        self.session.discover(input).await
    }

    /// Why the session stored on this device didn't sign in when the core
    /// started, read from the session's state now. `None` on a first launch,
    /// once a sign-in attempt has started, once an account has
    /// signed in, and after any later sign-out.
    #[must_use]
    pub fn restore_error(&self) -> Option<RestoreError> {
        self.session.restore_error()
    }
}

// Has nothing of its own to show.
impl fmt::Debug for SignedOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignedOut").finish_non_exhaustive()
    }
}

/// The account signed in on this device. Once it has been signed out, by
/// [`Self::sign_out`] or by the server, its calls say so.
#[derive(Clone)]
pub struct Account {
    /// Holds the signed-in client.
    session: Arc<Session>,
    /// Which sign-in this is.
    login: Login,
}

impl Account {
    #[must_use]
    pub const fn user(&self) -> &UserId {
        &self.login.user
    }

    #[must_use]
    pub const fn device(&self) -> &DeviceId {
        &self.login.device
    }

    /// This device's ed25519 key, which other clients show for it in their
    /// device lists.
    #[must_use]
    pub fn device_key(&self) -> &str {
        &self.login.device_key
    }

    /// The account's display name, as the server has it; `None` when the
    /// account has none.
    ///
    /// # Errors
    ///
    /// See [`ProfileError`].
    pub async fn display_name(&self) -> Result<Option<String>, ProfileError> {
        let client = self
            .session
            .client_of(&self.login.device)
            .ok_or(ProfileError::SignedOut)?;
        self.session.run(async move { client.display_name().await }).await
    }

    /// The account's profile, kept with the store so it is there at once,
    /// offline too, and asked of the server as sync runs. Ends with the
    /// sign-in.
    ///
    /// # Errors
    ///
    /// [`Ended`] once the account has been signed out.
    pub fn profile(&self) -> Result<Profiles, Ended> {
        Ok(self.session.profile_of(&self.login.device)?.profiles())
    }

    /// The account's rooms and their sync.
    #[must_use]
    pub fn rooms(&self) -> Rooms {
        Rooms::new(Arc::clone(&self.session), self.login.device.clone())
    }

    /// Logs out on the server where it can, then always wipes this device's
    /// data and publishes `SignedOut`. Runs to the end even if the caller
    /// stops waiting. Does nothing while a sign-out is under way, or once
    /// the account has been signed out.
    pub async fn sign_out(&self) {
        self.session.sign_out(&self.login.device).await;
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Account {
    /// Breaks `seam` in this sign-in's store, or mends it.
    ///
    /// # Errors
    ///
    /// See [`SeamError`].
    pub(crate) async fn set_broken(&self, seam: Seam, broken: bool) -> Result<(), SeamError> {
        let client = self.client()?;
        Ok(self
            .session
            .run(async move { client.set_broken(seam, broken).await })
            .await?)
    }

    /// Forgets what the server said of its versions and features, as a
    /// store that never held an answer.
    ///
    /// # Errors
    ///
    /// See [`SeamError`].
    pub(crate) async fn forget_server_versions(&self) -> Result<(), SeamError> {
        let client = self.client()?;
        Ok(self
            .session
            .run(async move { client.forget_server_versions().await })
            .await?)
    }

    /// Makes this sign-in not know whether the voice channel `room` is
    /// encrypted.
    ///
    /// # Errors
    ///
    /// [`Ended`] once the account has been signed out.
    pub(crate) async fn forget_encryption(&self, room: &RoomId) -> Result<(), Ended> {
        let client = self.client()?;
        let room = room.clone();
        self.session
            .run(async move { forget_encryption(&client, &room).await })
            .await;
        Ok(())
    }

    /// Puts the delayed leave `delay_id` of `room`'s call off once; returns
    /// whether the homeserver did.
    ///
    /// # Errors
    ///
    /// [`Ended`] once the account has been signed out.
    pub(crate) async fn restart_delayed_leave(&self, room: &RoomId, delay_id: &str) -> Result<bool, Ended> {
        let client = self.client()?;
        let (room, delay_id) = (room.clone(), delay_id.to_owned());
        Ok(self
            .session
            .run(async move { restart_delayed_leave(&client, &room, delay_id).await })
            .await)
    }

    /// Extends this device's membership in `room`'s call, on the backend at
    /// `service_url`, to `lifetimes` lifetimes.
    ///
    /// # Errors
    ///
    /// The homeserver didn't take it, or there is no such call, as once
    /// this sign-in has been signed out.
    pub(crate) async fn extend_call_membership(
        &self,
        room: &RoomId,
        service_url: &str,
        lifetimes: u32,
    ) -> Result<(), CallError> {
        let client = self.client().map_err(|Ended| CallError::NotAVoiceChannel)?;
        let (room, service_url) = (room.clone(), service_url.to_owned());
        self.session
            .run(async move { extend_call_membership(&client, &room, &service_url, lifetimes).await })
            .await
    }

    /// Has this sign-in's store hold `value` as its call settings, for
    /// tests; does nothing once it has been signed out.
    ///
    /// # Errors
    ///
    /// The store wouldn't take it.
    pub(crate) async fn keep_call_audio(&self, value: Vec<u8>) -> Result<(), matrix_sdk::StoreError> {
        let Ok(client) = self.client() else {
    pub(crate) async fn keep_call_settings(&self, value: Vec<u8>) -> Result<(), matrix_sdk::StoreError> {
            return Ok(());
        };
        self.session
            .run(async move { keep_call_settings(&client, value).await })
            .await
    }

    /// Whether this sign-in's store holds the call settings as they are
    /// now; false once it has been signed out.
    pub(crate) async fn is_call_audio_kept(&self) -> bool {
        let Ok(rooms) = self.session.rooms_of(&self.login.device) else {
    pub(crate) async fn are_call_settings_kept(&self) -> bool {
            return false;
        };
        self.session
            .run(async move { rooms.calls().are_settings_kept().await })
            .await
    }

    /// The rows this sign-in's store keeps for `space`; `None` when it
    /// keeps none.
    ///
    /// # Errors
    ///
    /// [`Ended`] once the account has been signed out.
    pub(crate) async fn kept_space_rows(&self, space: &RoomId) -> Result<Option<Vec<SpaceRow>>, Ended> {
        let client = self.client()?;
        let space = space.clone();
        Ok(self
            .session
            .run(async move { kept_space_rows(&client, &space).await })
            .await)
    }

    /// This sign-in's client.
    fn client(&self) -> Result<MatrixClient, Ended> {
        self.session.client_of(&self.login.device).ok_or(Ended)
    }
}

// Shows who is signed in, not the core behind it.
impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("user", &self.login.user)
            .field("device", &self.login.device)
            .finish_non_exhaustive()
    }
}
