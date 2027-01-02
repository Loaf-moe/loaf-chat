//! The session: discovery, signing in on a fresh store, restoring at start,
//! storing refreshed tokens and signing out.

use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball::SharedObservable;
use rand::distr::{Alphanumeric, SampleString as _};
use tokio::fs::{read_dir, remove_dir_all};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use url::Url;

use super::error::{DiscoverError, Ended, FinishError, NotStarted, RestoreError};
use super::profile::AccountProfile;
#[cfg(any(test, feature = "test-support"))]
use super::sdk::Seam;
use super::sdk::{MatrixClient, TokenChange, TokenChanges};
use super::sign_in::Server;
use super::state::{Login, LoginState, SessionStates};
use super::stored::{PASSPHRASE_KEY, SESSION_KEY, StoreName, StoredSession};
use super::{DeviceId, UserId, sdk, server};
use crate::core::{AppState, CoreRuntime, Platform};
use crate::ports::auth_browser::AuthBrowser;
use crate::ports::media_engine::MediaEngine;
use crate::ports::secret_store::{SecretStore, SecretStoreError};
use crate::retry::next_retry;
use crate::rooms::{RoomsService, SyncSetupError};

/// Characters in the passphrase that encrypts the SDK store.
const PASSPHRASE_LENGTH: usize = 32;

/// The account on this device: its state, the signed-in client and the
/// secrets behind them. A shell watches and changes it through `Core`.
pub struct Session {
    /// Where every public call does its work.
    runtime: Arc<CoreRuntime>,
    /// Who is signed in; the shell observes it as [`SessionStates`].
    state: SharedObservable<LoginState>,
    /// Where the session and the store passphrase are kept.
    secrets: Arc<dyn SecretStore>,
    /// The system browser for browser sign-ins.
    auth_browser: Arc<dyn AuthBrowser>,
    /// Carries the media of the account's calls.
    media: Arc<dyn MediaEngine>,
    /// The name other sessions see for this device.
    device_name: String,
    /// The app's data directory. Each Matrix store is a directory in it,
    /// named by a [`StoreName`].
    data_dir: PathBuf,
    /// Held for the whole of a sign-in, so a second one finds it taken.
    /// Shared so the guard can move into the task that finishes a sign-in.
    signing_in: Arc<AsyncMutex<()>>,
    /// What the shell last reported. Held while it is applied to a client,
    /// so a client signed in meanwhile gets it too, in order.
    app_state: AsyncMutex<AppState>,
    /// A sign-out is under way; another call does nothing.
    signing_out: AtomicBool,
    /// The secret store wouldn't take the last refreshed tokens, so the
    /// client's current ones are only in memory until a write works.
    tokens_unsaved: AtomicBool,
    /// The signed-in client and the task keeping its tokens.
    signed_in: Mutex<Option<SignedInClient>>,
}

/// A Matrix store on this device: its directory and the passphrase that
/// encrypts it.
#[derive(Clone)]
struct StoreKey {
    /// The store's directory in the data directory.
    name: StoreName,
    /// Encrypts the store.
    passphrase: String,
}

impl StoreKey {
    /// The store in the directory `name`, encrypted with `passphrase`.
    const fn new(name: StoreName, passphrase: String) -> Self {
        Self { name, passphrase }
    }

    /// A store no sign-in has used: a new directory name and a new random
    /// passphrase.
    fn new_random() -> Self {
        Self::new(
            StoreName::new_random(),
            Alphanumeric.sample_string(&mut rand::rng(), PASSPHRASE_LENGTH),
        )
    }
}

/// A client signed in on its store with its sync set up, ready to be held:
/// what a restore or an accepted sign-in makes.
struct ReadyClient {
    /// Signed in on `store`.
    client: MatrixClient,
    /// The account's sync, not started yet, and its profile.
    services: AccountServices,
    /// The store `client` runs on.
    store: StoreKey,
    /// Who it signed in.
    login: Login,
}

impl ReadyClient {
    /// `client`, signed in as `session` says on `store`, with `services`
    /// set up on it.
    fn new(client: MatrixClient, services: AccountServices, store: StoreKey, session: StoredSession) -> Self {
        Self {
            client,
            services,
            store,
            login: Login::from(session),
        }
    }
}

/// A signed-in client, its sync, its account's profile and the task writing
/// its refreshed tokens.
struct SignedInClient {
    /// Signed in and refreshing its own tokens.
    client: MatrixClient,
    /// The store `client` runs on, written with each refreshed session.
    store: StoreKey,
    /// The account's sync, running while the app is in the foreground.
    rooms: Arc<RoomsService>,
    /// The account's profile, asked for when the sync says to.
    profile: AccountProfile,
    /// The device this sign-in made, which no other sign-in shares.
    device: DeviceId,
    /// Runs [`watch_token_changes`] for `client`.
    change_watcher: JoinHandle<()>,
}

/// A signed-in account's sync, set up on its store, and the profile the
/// sync keeps current.
struct AccountServices {
    /// The account's sync, not yet started.
    rooms: Arc<RoomsService>,
    /// The account's profile.
    profile: AccountProfile,
}

impl Drop for Session {
    /// matrix-sdk's store pool needs a tokio reactor to close, so the
    /// signed-in client is dropped inside the core's runtime, whichever
    /// thread drops the session.
    fn drop(&mut self) {
        let signed_in = self.signed_in.get_mut().unwrap_or_else(PoisonError::into_inner).take();
        let _entered = self.runtime.enter();
        drop(signed_in);
    }
}

impl Session {
    /// A session that starts signed out, before
    /// [`Self::restore_stored_session`] has run.
    pub(crate) fn new(runtime: Arc<CoreRuntime>, platform: Platform, device_name: String, data_dir: PathBuf) -> Self {
        Self {
            runtime,
            state: SharedObservable::new(LoginState::SignedOut(None)),
            secrets: platform.secrets,
            auth_browser: platform.auth_browser,
            media: platform.media,
            device_name,
            data_dir,
            signing_in: Arc::new(AsyncMutex::new(())),
            app_state: AsyncMutex::new(AppState::Foreground),
            signing_out: AtomicBool::new(false),
            tokens_unsaved: AtomicBool::new(false),
            signed_in: Mutex::new(None),
        }
    }

    /// The session's state now and as it changes; its first `next()` yields
    /// the current state at once.
    pub fn state(self: &Arc<Self>) -> SessionStates {
        SessionStates::new(Arc::clone(self), self.state.subscribe_reset())
    }

    /// Finds the server `input` names (a server name, URL or full user id)
    /// and what it offers to sign in with.
    pub(crate) async fn discover(self: &Arc<Self>, input: &str) -> Result<Server, DiscoverError> {
        if !self.is_signed_out() {
            return Err(DiscoverError::NotSignedOut);
        }
        let host = server::parse_server_name(input).ok_or(DiscoverError::NotAServer)?;
        let address = if server::is_plain_http(input) {
            format!("http://{host}")
        } else {
            host.clone()
        };
        let discovered = self.run(async move { sdk::discover_server(&address).await }).await?;
        Ok(Server::new(self, host, discovered))
    }

    /// The app moved to `state`. Records it and applies it to the signed-in
    /// client: the store closes in the background and opens again in the
    /// foreground. Going to the background first writes refreshed tokens
    /// the secret store hasn't taken yet: the last chance before the app
    /// may be suspended or killed. A sign-in under way keeps its store open
    /// until it finishes, then gets the state recorded here. Runs to the
    /// end even if the caller stops waiting.
    pub async fn set_app_state(self: &Arc<Self>, state: AppState) {
        let session = Arc::clone(self);
        self.runtime
            .run_to_end(async move {
                let mut current = session.app_state.lock().await;
                if *current == state {
                    return;
                }
                *current = state;
                let Some((client, rooms)) = session.client_and_rooms() else {
                    return;
                };
                match state {
                    AppState::Background => {
                        if session.tokens_unsaved.load(Ordering::SeqCst) {
                            session.write_refreshed_session().await;
                        }
                        rooms.stop().await;
                        client.close_stores().await;
                    }
                    AppState::Foreground => {
                        client.reopen_stores().await;
                        rooms.start().await;
                    }
                }
            })
            .await;
    }

    /// Runs `work` on the core's runtime; dropping the returned future stops it.
    pub(crate) async fn run<T>(&self, work: impl Future<Output = T> + Send + 'static) -> T
    where
        T: Send + 'static,
    {
        self.runtime.run(work).await
    }

    /// A poisoned lock only means a panic elsewhere; the slot is assigned
    /// whole, so it stays consistent.
    fn lock_signed_in(&self) -> MutexGuard<'_, Option<SignedInClient>> {
        self.signed_in.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// No account is signed in.
    pub(crate) fn is_signed_out(&self) -> bool {
        matches!(*self.state.read(), LoginState::SignedOut(_))
    }

    /// Clears the restore error as a sign-in attempt starts, publishing
    /// `SignedOut` with none; publishes nothing when there is none to clear.
    fn clear_restore_error(&self) {
        self.state.update_if(|state| match state {
            LoginState::SignedOut(restore_error) => restore_error.take().is_some(),
            LoginState::SignedIn(_) => false,
        });
    }

    /// Why the stored session didn't restore at start; `None` once a
    /// sign-in attempt has started, or while signed in.
    pub(crate) fn restore_error(&self) -> Option<RestoreError> {
        match &*self.state.read() {
            LoginState::SignedOut(restore_error) => restore_error.clone(),
            LoginState::SignedIn(_) => None,
        }
    }

    /// The system browser browser sign-ins open their pages in.
    pub(crate) fn auth_browser(&self) -> Arc<dyn AuthBrowser> {
        Arc::clone(&self.auth_browser)
    }

    /// The signed-in client.
    fn client(&self) -> Option<MatrixClient> {
        self.lock_signed_in().as_ref().map(|signed_in| signed_in.client.clone())
    }

    /// The signed-in client and its store.
    fn client_and_store(&self) -> Option<(MatrixClient, StoreKey)> {
        self.lock_signed_in()
            .as_ref()
            .map(|signed_in| (signed_in.client.clone(), signed_in.store.clone()))
    }

    /// The signed-in client and its sync.
    fn client_and_rooms(&self) -> Option<(MatrixClient, Arc<RoomsService>)> {
        self.lock_signed_in()
            .as_ref()
            .map(|signed_in| (signed_in.client.clone(), Arc::clone(&signed_in.rooms)))
    }

    /// The sync of the sign-in that made `device`.
    ///
    /// # Errors
    ///
    /// [`Ended`] once that sign-in has ended, whoever is signed in now.
    pub(crate) fn rooms_of(&self, device: &DeviceId) -> Result<Arc<RoomsService>, Ended> {
        self.lock_signed_in()
            .as_ref()
            .filter(|signed_in| signed_in.device == *device)
            .map(|signed_in| Arc::clone(&signed_in.rooms))
            .ok_or(Ended)
    }

    /// The profile of the account whose sign-in made `device`.
    ///
    /// # Errors
    ///
    /// [`Ended`] once that sign-in has ended, whoever is signed in now.
    pub(crate) fn profile_of(&self, device: &DeviceId) -> Result<AccountProfile, Ended> {
        self.lock_signed_in()
            .as_ref()
            .filter(|signed_in| signed_in.device == *device)
            .map(|signed_in| signed_in.profile.clone())
            .ok_or(Ended)
    }

    /// The client of the sign-in that made `device`; `None` once that
    /// sign-in has ended, whoever is signed in now.
    pub(crate) fn client_of(&self, device: &DeviceId) -> Option<MatrixClient> {
        self.lock_signed_in()
            .as_ref()
            .filter(|signed_in| signed_in.device == *device)
            .map(|signed_in| signed_in.client.clone())
    }

    /// Signs in to `homeserver` on a fresh store, then keeps the session: its
    /// secrets written, then `SignedIn` published. Runs on the core's
    /// runtime; callers reach it through [`Self::run`].
    ///
    /// The store is a new directory with a name no store has had, so the
    /// store the stored session names stays as it is until the server has
    /// accepted. A refused or failed sign-in deletes its own store; a dropped
    /// one leaves it for the next launch or accepted sign-in to delete. Once
    /// it has started, it clears the restore error, whether the sign-in then
    /// succeeds, fails or is dropped. One that doesn't start keeps it.
    ///
    /// `ask` is everything up to the server's answer, and `finish` signs the
    /// client in with that answer. Dropping the returned future stops the
    /// sign-in only while `ask` runs. Once the server has answered, a token
    /// may exist there, so the rest runs to the end in a task of its own and
    /// the session is kept even if nobody is waiting for it any more.
    pub(crate) async fn sign_in_on_fresh_store<A, E, F>(
        self: &Arc<Self>,
        homeserver: &Url,
        ask: impl AsyncFnOnce(&MatrixClient, &str) -> Result<A, E>,
        finish: impl FnOnce(A) -> F + Send + 'static,
    ) -> Result<(), E>
    where
        A: Send + 'static,
        E: From<NotStarted> + From<FinishError> + Send + 'static,
        F: Future<Output = Result<(), E>> + Send + 'static,
    {
        let Ok(guard) = Arc::clone(&self.signing_in).try_lock_owned() else {
            return Err(NotStarted::Busy.into());
        };
        if !self.is_signed_out() {
            return Err(NotStarted::NotSignedOut.into());
        }
        self.clear_restore_error();
        let store = StoreKey::new_random();
        let client = match sdk::build_sign_in_client(homeserver, &self.store_path(&store.name), &store.passphrase).await
        {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%error, "couldn't open a store to sign in on");
                self.delete_store(&store.name).await;
                return Err(error.into());
            }
        };
        let answer = match ask(&client, &self.device_name).await {
            Ok(answer) => answer,
            Err(error) => {
                client.close_stores().await;
                self.delete_store(&store.name).await;
                return Err(error);
            }
        };
        // The server has answered. A dropped sign-in is stopped at an
        // `.await`, and there is none between the answer arriving and this
        // task being spawned, so from here the sign-in can't be cut short.
        let session = Arc::clone(self);
        self.runtime
            .run_to_end(async move {
                let kept = session.keep_answered_sign_in(client, store, finish(answer)).await;
                drop(guard);
                kept
            })
            .await
    }

    /// The rest of a sign-in the server has answered: `finishing` signs
    /// `client` in on `store`, the sync is set up, the session is written,
    /// every other store is deleted and `SignedIn` is published.
    ///
    /// The session is one secret holding the store's name and passphrase, so
    /// writing it moves the stored session to `store` in one step: until
    /// then the old session and its store are as they were, and after it no
    /// other store is needed. A failure before the write logs out the new
    /// token where there is one and deletes `store`. A write that fails may
    /// still have replaced the old session in the secret store; that session
    /// can't be brought back.
    async fn keep_answered_sign_in<E>(
        self: &Arc<Self>,
        client: MatrixClient,
        store: StoreKey,
        finishing: impl Future<Output = Result<(), E>>,
    ) -> Result<(), E>
    where
        E: From<FinishError>,
    {
        if let Err(error) = finishing.await {
            client.close_stores().await;
            self.delete_store(&store.name).await;
            return Err(error);
        }
        match self.set_up_sync_and_write_session(&client, &store).await {
            Ok((session, services)) => {
                self.delete_stores_except(Some(&store.name)).await;
                self.delete_secret(PASSPHRASE_KEY).await;
                self.set_signed_in(ReadyClient::new(client, services, store, session))
                    .await;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't keep the signed-in session; logging it out");
                client.log_out_on_server().await;
                client.close_stores().await;
                self.delete_store(&store.name).await;
                Err(error.into())
            }
        }
    }

    /// Sets the sync up on `client`'s store, then writes the session
    /// `client` holds, naming `store`.
    ///
    /// # Errors
    ///
    /// The client holds no session, the sync couldn't be set up, or the
    /// secret store wouldn't take the session.
    async fn set_up_sync_and_write_session(
        &self,
        client: &MatrixClient,
        store: &StoreKey,
    ) -> Result<(StoredSession, AccountServices), FinishError> {
        let session = client.stored_session(&store.name, &store.passphrase).await?;
        let services = self.set_up_sync(client, &session.user).await?;
        self.write_session(&session).await?;
        Ok((session, services))
    }

    /// Reads the profile kept for `user` in `client`'s store and sets the
    /// sync up on that store, not yet started.
    ///
    /// # Errors
    ///
    /// The sync couldn't be set up.
    async fn set_up_sync(&self, client: &MatrixClient, user: &UserId) -> Result<AccountServices, SyncSetupError> {
        #[cfg(any(test, feature = "test-support"))]
        client.fail_if_broken(Seam::SyncSetup).await?;
        let profile = AccountProfile::load(client).await;
        let rooms = RoomsService::new(client, user, Arc::clone(&self.media), &self.runtime, profile.clone()).await?;
        Ok(AccountServices { rooms, profile })
    }

    /// Writes `session` to the secret store. A session that won't turn into
    /// text is reported as the store's own failure, never written empty.
    async fn write_session(&self, session: &StoredSession) -> Result<(), SecretStoreError> {
        let secret = String::try_from(session).map_err(|error| SecretStoreError::Other {
            message: error.to_string(),
        })?;
        self.secrets.set(SESSION_KEY, &secret).await
    }

    /// Signs in from the stored session with no network. With no session
    /// stored, wipes whatever a sign-out left behind. With one stored, a
    /// failure deletes nothing it may need, so the next launch tries again;
    /// it is logged and published in `SignedOut`.
    pub(crate) async fn restore_stored_session(self: &Arc<Self>) {
        match self.restore_stored_client().await {
            Ok(Some(ready)) => self.set_signed_in(ready).await,
            // The first launch: there is nothing to restore, and nothing to say.
            Ok(None) => self.wipe_store_and_secrets().await,
            Err(error) => self.report_restore_error(error),
        }
    }

    /// Logs `error` and publishes `SignedOut` with it.
    fn report_restore_error(&self, error: RestoreError) {
        tracing::warn!(%error, "couldn't restore the stored session; staying signed out");
        self.state.set(LoginState::SignedOut(Some(error)));
    }

    /// The client the stored session restores to, with its sync; `None`
    /// when no session is stored. Once the session is read, deletes every
    /// store but the one it names: what dropped sign-ins left.
    ///
    /// # Errors
    ///
    /// The [`RestoreError`] that stopped it; the store is closed again
    /// when it opened without the session's keys or the sync couldn't be
    /// set up on it.
    async fn restore_stored_client(&self) -> Result<Option<ReadyClient>, RestoreError> {
        let Some(secret) = self.secrets.get(SESSION_KEY).await? else {
            return Ok(None);
        };
        let session = StoredSession::try_from(secret.as_str())?;
        self.delete_stores_except(Some(&session.store)).await;
        let store = StoreKey::new(session.store.clone(), self.stored_passphrase(&session).await?);
        let client = sdk::restore_client(&session, &self.store_path(&store.name), &store.passphrase).await?;
        // A store that is missing, or missing its keys, restores as a new,
        // empty one with new keys under the old device id: what a wipe that
        // couldn't delete the secrets, or a half-deleted store, leaves.
        if client.device_key().await.as_deref() != Some(session.device_key.as_str()) {
            client.close_stores().await;
            return Err(RestoreError::KeysMissing);
        }
        match self.set_up_sync(&client, &session.user).await {
            Ok(services) => Ok(Some(ReadyClient::new(client, services, store, session))),
            Err(error) => {
                client.close_stores().await;
                Err(error.into())
            }
        }
    }

    /// The passphrase of `session`'s store: the one it holds, or the one
    /// kept under [`PASSPHRASE_KEY`].
    ///
    /// # Errors
    ///
    /// The secret store errored, or it holds no passphrase for the store.
    async fn stored_passphrase(&self, session: &StoredSession) -> Result<String, RestoreError> {
        match &session.passphrase {
            Some(passphrase) => Ok(passphrase.clone()),
            None => self
                .secrets
                .get(PASSPHRASE_KEY)
                .await?
                .ok_or(RestoreError::NoPassphrase),
        }
    }

    /// Holds `ready`'s client as the one signed in, starts writing its
    /// refreshed tokens, starts its sync in the foreground, and publishes
    /// `SignedIn`.
    async fn set_signed_in(self: &Arc<Self>, ready: ReadyClient) {
        let ReadyClient {
            client,
            services: AccountServices { rooms, profile },
            store,
            login,
        } = ready;
        // Held until the client is in place, so a state reported meanwhile
        // waits and then reaches it.
        let app_state = self.app_state.lock().await;
        match *app_state {
            AppState::Background => client.close_stores().await,
            AppState::Foreground => rooms.start().await,
        }
        // Subscribed before the task starts, so no change is missed.
        let changes = client.token_changes();
        let change_watcher = self.runtime.spawn(watch_token_changes(Arc::downgrade(self), changes));
        *self.lock_signed_in() = Some(SignedInClient {
            client,
            store,
            rooms,
            profile,
            device: login.device().clone(),
            change_watcher,
        });
        self.tokens_unsaved.store(false, Ordering::SeqCst);
        self.state.set(LoginState::SignedIn(login));
    }

    /// Writes the session as the client now holds it, after a token refresh.
    /// `false` when the secret store wouldn't take it: the stored tokens are
    /// then stale, and the write has to be tried again.
    async fn write_refreshed_session(&self) -> bool {
        // Signed out meanwhile: nothing is left to write.
        let Some((client, store)) = self.client_and_store() else {
            return true;
        };
        let Ok(session) = client.stored_session(&store.name, &store.passphrase).await else {
            return true;
        };
        let written = self.write_session(&session).await;
        if let Err(error) = &written {
            tracing::warn!(%error, "couldn't store refreshed tokens; will try again");
        }
        self.tokens_unsaved.store(written.is_err(), Ordering::SeqCst);
        written.is_ok()
    }

    /// Whether the server refused to refresh the signed-in client's token;
    /// `false` when it couldn't be reached, which loses nothing.
    async fn is_token_lost(&self) -> bool {
        let Some(client) = self.client() else { return false };
        client.is_refresh_refused().await
    }

    /// The server refused to refresh the token: wipes local data and
    /// publishes `SignedOut`.
    async fn sign_out_locally(&self) {
        if self.signing_out.load(Ordering::SeqCst) {
            return;
        }
        tracing::warn!("the server refused to refresh the session token; signing out");
        // Detaches the change watcher, which is the task running this.
        let signed_in = self.lock_signed_in().take();
        if let Some(SignedInClient {
            client,
            rooms,
            profile: _,
            device: _,
            store: _,
            change_watcher: _,
        }) = signed_in
        {
            rooms.stop().await;
            drop(rooms);
            client.close_stores().await;
        }
        self.wipe_store_and_secrets().await;
        self.state.set(LoginState::SignedOut(None));
    }

    /// Signs out the sign-in that made `device`: logs out on the server
    /// where it can, then always wipes this device's data and publishes
    /// `SignedOut`. Runs to the end even if the caller stops waiting. Does
    /// nothing while a sign-out is under way, or when that sign-in has
    /// already ended: a later one is left alone.
    pub(crate) async fn sign_out(self: &Arc<Self>, device: &DeviceId) {
        // Checked before the flag is taken, so an ended sign-in's handle
        // never holds up the sign-out of the current one.
        if self.client_of(device).is_none() || self.signing_out.swap(true, Ordering::SeqCst) {
            return;
        }
        let session = Arc::clone(self);
        let ending = device.clone();
        self.runtime
            .run_to_end(async move {
                let signed_in = session.lock_signed_in().take_if(|signed_in| signed_in.device == ending);
                if let Some(SignedInClient {
                    client,
                    rooms,
                    profile: _,
                    device: _,
                    store: _,
                    change_watcher,
                }) = signed_in
                {
                    change_watcher.abort();
                    // Its states end as it goes, before the server is asked.
                    rooms.stop().await;
                    drop(rooms);
                    client.log_out_on_server().await;
                    client.close_stores().await;
                    session.wipe_store_and_secrets().await;
                    session.state.set(LoginState::SignedOut(None));
                }
                session.signing_out.store(false, Ordering::SeqCst);
            })
            .await;
    }

    /// Deletes every Matrix store and both secrets. A failing step is
    /// logged and the rest still run. A store left without the session goes
    /// at the next launch; a session left without its store gives
    /// [`RestoreError::KeysMissing`] at each launch until a sign-in.
    async fn wipe_store_and_secrets(&self) {
        self.delete_stores_except(None).await;
        for key in [SESSION_KEY, PASSPHRASE_KEY] {
            self.delete_secret(key).await;
        }
    }

    /// Deletes the secret under `key`, logging a failure.
    async fn delete_secret(&self, key: &str) {
        if let Err(error) = self.secrets.delete(key).await {
            tracing::warn!(%error, key, "couldn't delete a stored secret");
        }
    }

    /// Deletes every directory in the data directory named like a store
    /// (a [`StoreName`]), except `keep`. Stops at the first entry the data
    /// directory can't be read past, and logs it.
    async fn delete_stores_except(&self, keep: Option<&StoreName>) {
        let mut entries = match read_dir(&self.data_dir).await {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(%error, "couldn't list the data directory's stores");
                return;
            }
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(%error, "couldn't read the data directory's next entry");
                    return;
                }
            };
            let name = entry
                .file_name()
                .into_string()
                .ok()
                .and_then(|name| StoreName::try_from(name).ok());
            if let Some(name) = name.filter(|name| Some(name) != keep) {
                self.delete_store(&name).await;
            }
        }
    }

    /// Where the store `name` lives.
    fn store_path(&self, name: &StoreName) -> PathBuf {
        self.data_dir.join(name.as_str())
    }

    /// Deletes the store `name`; one that isn't there is already deleted.
    ///
    /// Windows refuses to delete a file that is open, and matrix-sdk closes
    /// each SQLite connection on a blocking thread a moment after
    /// [`MatrixClient::close_stores`] returns. So there a failed delete is
    /// tried [`DELETE_TRIES`] times, [`DELETE_RETRY_WAIT`] apart. What is
    /// left after the last try goes at the next launch or accepted sign-in.
    async fn delete_store(&self, name: &StoreName) {
        let path = self.store_path(name);
        for tries_left in (0..DELETE_TRIES).rev() {
            match remove_dir_all(&path).await {
                Ok(()) => return,
                Err(error) if error.kind() == ErrorKind::NotFound => return,
                Err(_) if tries_left > 0 => sleep(DELETE_RETRY_WAIT).await,
                Err(error) => {
                    tracing::warn!(%error, store = name.as_str(), "couldn't delete a Matrix store");
                }
            }
        }
    }
}

/// How many times a store's delete is tried: more than once only on
/// Windows, where a file that is still open fails it.
const DELETE_TRIES: u32 = if cfg!(target_os = "windows") { 20 } else { 1 };

/// The wait between two tries of a store's delete.
const DELETE_RETRY_WAIT: Duration = Duration::from_millis(50);

/// Follows the client's token changes for as long as it is kept: writes
/// refreshed tokens, trying again until the secret store takes them, and
/// signs out when the server refuses to refresh the token.
async fn watch_token_changes(weak: Weak<Session>, mut changes: TokenChanges) {
    // `Some` while the last write of refreshed tokens failed: how long to
    // wait before trying it again.
    let mut retry_write_in: Option<Duration> = None;
    loop {
        let change = match retry_write_in {
            None => changes.next().await,
            // A change that arrives first is handled as usual. With none,
            // the wait is over and the write is due again.
            Some(delay) => timeout(delay, changes.next())
                .await
                .unwrap_or(Some(TokenChange::Refreshed)),
        };
        let Some(session) = weak.upgrade() else { return };
        match change {
            Some(TokenChange::Refreshed) => {
                retry_write_in = if session.write_refreshed_session().await {
                    None
                } else {
                    Some(next_retry(retry_write_in))
                };
            }
            Some(TokenChange::Rejected) => {
                if session.is_token_lost().await {
                    return session.sign_out_locally().await;
                }
            }
            None => return,
        }
    }
}
