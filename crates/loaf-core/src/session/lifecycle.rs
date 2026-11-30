//! The session: discovery, signing in on a fresh store, restoring at start,
//! storing refreshed tokens and signing out.

use alloc::sync::{Arc, Weak};
use core::sync::atomic::{AtomicBool, Ordering};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use eyeball::{SharedObservable, Subscriber};
use rand::distr::{Alphanumeric, SampleString as _};
use tokio::fs::remove_dir_all;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use url::Url;

use super::error::{BrowserError, DiscoverError, FinishError, PasswordError, ProfileError};
use super::sdk::{MatrixClient, TokenChange, TokenChanges};
use super::sign_in::Server;
use super::stored::{PASSPHRASE_KEY, SESSION_KEY, StoredSession};
use super::{DeviceId, SessionState, UserId, sdk, server};
use crate::core::{AppState, CoreRuntime, Platform};
use crate::ports::auth_browser::AuthBrowser;
use crate::ports::secret_store::{SecretStore, SecretStoreError};

/// Characters in the passphrase that encrypts the SDK store.
const PASSPHRASE_LENGTH: usize = 32;

/// The account on this device: its state, the signed-in client and the
/// secrets behind them. A shell watches and changes it through `Core`.
pub struct Session {
    /// Where every public call does its work.
    runtime: Arc<CoreRuntime>,
    /// What the shell observes.
    state: SharedObservable<SessionState>,
    /// Where the session and the store passphrase are kept.
    secrets: Arc<dyn SecretStore>,
    /// The system browser for browser sign-ins.
    auth_browser: Arc<dyn AuthBrowser>,
    /// The name other sessions see for this device.
    device_name: String,
    /// matrix-sdk's store: `data_dir/matrix`.
    store_dir: PathBuf,
    /// Held for the whole of a sign-in, so a second one finds it taken.
    signing_in: AsyncMutex<()>,
    /// What the shell last reported. Held while it is applied to a client,
    /// so a client signed in meanwhile gets it too, in order.
    app_state: AsyncMutex<AppState>,
    /// A sign-out is under way; another call does nothing.
    signing_out: AtomicBool,
    /// The signed-in client and the task keeping its tokens.
    signed_in: Mutex<Option<SignedInClient>>,
}

/// A signed-in client and the task writing its refreshed tokens.
struct SignedInClient {
    /// Signed in and refreshing its own tokens.
    client: MatrixClient,
    /// Runs [`watch_token_changes`] for `client`.
    change_watcher: JoinHandle<()>,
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

/// Why `Session::sign_in_on_fresh_store` didn't sign in.
#[derive(Debug)]
pub(crate) enum SignInError<E> {
    /// Another sign-in holds the guard.
    Busy,
    /// An account is signed in.
    NotSignedOut,
    /// The server accepted, but the session couldn't be kept.
    CouldntFinish(FinishError),
    /// The sign-in itself failed.
    SignIn(E),
}

impl From<SignInError<PasswordError>> for PasswordError {
    fn from(error: SignInError<Self>) -> Self {
        match error {
            SignInError::Busy => Self::Busy,
            SignInError::NotSignedOut => Self::NotSignedOut,
            SignInError::CouldntFinish(finish) => finish.into(),
            SignInError::SignIn(sign_in) => sign_in,
        }
    }
}

impl From<SignInError<BrowserError>> for BrowserError {
    fn from(error: SignInError<Self>) -> Self {
        match error {
            SignInError::Busy => Self::Busy,
            SignInError::NotSignedOut => Self::NotSignedOut,
            SignInError::CouldntFinish(finish) => finish.into(),
            SignInError::SignIn(sign_in) => sign_in,
        }
    }
}

impl Session {
    /// A session that starts signed out, before
    /// [`Self::restore_stored_session`] has run.
    pub(crate) fn new(runtime: Arc<CoreRuntime>, platform: Platform, device_name: String, store_dir: PathBuf) -> Self {
        Self {
            runtime,
            state: SharedObservable::new(SessionState::SignedOut),
            secrets: platform.secrets,
            auth_browser: platform.auth_browser,
            device_name,
            store_dir,
            signing_in: AsyncMutex::new(()),
            app_state: AsyncMutex::new(AppState::Foreground),
            signing_out: AtomicBool::new(false),
            signed_in: Mutex::new(None),
        }
    }

    /// A subscriber whose first `next()` yields the current state at once;
    /// each later `next()` waits for a change.
    pub fn state(&self) -> Subscriber<SessionState> {
        self.state.subscribe_reset()
    }

    /// Finds the server `input` names (a server name, URL or full user id)
    /// and what it offers to sign in with.
    ///
    /// # Errors
    ///
    /// See [`DiscoverError`].
    pub async fn discover(self: &Arc<Self>, input: &str) -> Result<Server, DiscoverError> {
        if !self.is_signed_out() {
            return Err(DiscoverError::NotSignedOut);
        }
        let host = server::parse_server_name(input).ok_or(DiscoverError::NotAServer)?;
        let address = if server::typed_http(input) {
            format!("http://{host}")
        } else {
            host.clone()
        };
        let discovered = self.run(async move { sdk::discover_server(&address).await }).await?;
        Ok(Server::new(self, host, discovered))
    }

    /// This device's ed25519 key, which other clients show for it in their
    /// device lists; `None` while signed out.
    pub async fn device_key(&self) -> Option<String> {
        let client = self.client()?;
        self.run(async move { client.device_key().await }).await
    }

    /// The signed-in account's display name, as the server has it; `None`
    /// when the account has none.
    ///
    /// # Errors
    ///
    /// See [`ProfileError`].
    pub async fn display_name(&self) -> Result<Option<String>, ProfileError> {
        let client = self.client().ok_or(ProfileError::NotSignedIn)?;
        self.run(async move { client.display_name().await }).await
    }

    /// Records `state` and applies it to the signed-in client: the store
    /// closes in the background and opens again in the foreground. A sign-in
    /// under way keeps its store open until it finishes, then gets the state
    /// recorded here.
    pub(crate) async fn set_app_state(self: &Arc<Self>, state: AppState) {
        let session = Arc::clone(self);
        self.runtime
            .run_to_end(async move {
                let mut current = session.app_state.lock().await;
                if *current == state {
                    return;
                }
                *current = state;
                let Some(client) = session.client() else { return };
                match state {
                    AppState::Background => client.close_stores().await,
                    AppState::Foreground => client.reopen_stores().await,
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
        self.state.get() == SessionState::SignedOut
    }

    /// The system browser browser sign-ins open their pages in.
    pub(crate) fn auth_browser(&self) -> Arc<dyn AuthBrowser> {
        Arc::clone(&self.auth_browser)
    }

    /// The signed-in client.
    fn client(&self) -> Option<MatrixClient> {
        self.lock_signed_in().as_ref().map(|signed_in| signed_in.client.clone())
    }

    /// Signs in to `homeserver` with `sign_in` on a fresh store, then keeps
    /// the session: its secrets written, then `SignedIn` published. Runs on
    /// the core's runtime; callers reach it through [`Self::run`].
    pub(crate) async fn sign_in_on_fresh_store<E>(
        self: &Arc<Self>,
        homeserver: &Url,
        sign_in: impl AsyncFnOnce(&MatrixClient, &str) -> Result<(), E>,
    ) -> Result<(), SignInError<E>> {
        let Ok(_guard) = self.signing_in.try_lock() else {
            return Err(SignInError::Busy);
        };
        if !self.is_signed_out() {
            return Err(SignInError::NotSignedOut);
        }
        // Signed out, so nothing in the store is worth keeping; a sign-in
        // dropped earlier may have left one behind.
        self.wipe_store().await;
        let passphrase = Alphanumeric.sample_string(&mut rand::rng(), PASSPHRASE_LENGTH);
        let client = match sdk::build_sign_in_client(homeserver, &self.store_dir, &passphrase).await {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%error, "couldn't open a store to sign in on");
                self.wipe_store().await;
                return Err(SignInError::CouldntFinish(error));
            }
        };
        if let Err(error) = sign_in(&client, &self.device_name).await {
            client.close_stores().await;
            self.wipe_store().await;
            return Err(SignInError::SignIn(error));
        }
        let written = match StoredSession::try_from(&client) {
            Ok(session) => self
                .write_session_and_passphrase(&session, &passphrase)
                .await
                .map(|()| session)
                .map_err(FinishError::from),
            Err(no_session) => Err(no_session.into()),
        };
        match written {
            Ok(session) => {
                self.set_signed_in(client, session.user, session.device).await;
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't store the signed-in session; logging it out");
                client.log_out_on_server().await;
                client.close_stores().await;
                self.wipe_store_and_secrets().await;
                Err(SignInError::CouldntFinish(error))
            }
        }
    }

    /// Writes `session`, then the passphrase its store is encrypted with.
    async fn write_session_and_passphrase(
        &self,
        session: &StoredSession,
        passphrase: &str,
    ) -> Result<(), SecretStoreError> {
        self.secrets.set(SESSION_KEY, &session.to_secret()).await?;
        self.secrets.set(PASSPHRASE_KEY, passphrase).await
    }

    /// Signs in from the stored session with no network. A missing or
    /// unreadable session, or a store that won't restore, wipes local data;
    /// a secret store that errors leaves it alone so the next launch can retry.
    pub(crate) async fn restore_stored_session(self: &Arc<Self>) {
        let secret = match self.secrets.get(SESSION_KEY).await {
            Ok(Some(secret)) => secret,
            Ok(None) => return self.wipe_store_and_secrets().await,
            Err(error) => return tracing::warn!(%error, "secret store unavailable at start; staying signed out"),
        };
        let Ok(session) = StoredSession::from_secret(&secret) else {
            tracing::warn!("stored session is unreadable; wiping local data");
            return self.wipe_store_and_secrets().await;
        };
        let passphrase = match self.secrets.get(PASSPHRASE_KEY).await {
            Ok(Some(passphrase)) => passphrase,
            Ok(None) => {
                tracing::warn!("store passphrase is missing; wiping local data");
                return self.wipe_store_and_secrets().await;
            }
            Err(error) => return tracing::warn!(%error, "secret store unavailable at start; staying signed out"),
        };
        match sdk::restore_client(&session, &self.store_dir, &passphrase).await {
            Ok(client) => self.set_signed_in(client, session.user, session.device).await,
            Err(error) => {
                tracing::warn!(%error, "wiping local data");
                self.wipe_store_and_secrets().await;
            }
        }
    }

    /// Holds `client` as the signed-in one, starts writing its refreshed
    /// tokens, and publishes `SignedIn`.
    async fn set_signed_in(self: &Arc<Self>, client: MatrixClient, user: UserId, device: DeviceId) {
        // Held until the client is in place, so a state reported meanwhile
        // waits and then reaches it.
        let app_state = self.app_state.lock().await;
        if *app_state == AppState::Background {
            client.close_stores().await;
        }
        // Subscribed before the task starts, so no change is missed.
        let changes = client.token_changes();
        let change_watcher = self.runtime.spawn(watch_token_changes(Arc::downgrade(self), changes));
        *self.lock_signed_in() = Some(SignedInClient { client, change_watcher });
        self.state.set(SessionState::SignedIn { user, device });
    }

    /// Writes the session as the client now holds it, after a token refresh.
    async fn write_refreshed_session(&self) {
        let current = self
            .lock_signed_in()
            .as_ref()
            .and_then(|signed_in| StoredSession::try_from(&signed_in.client).ok());
        let Some(session) = current else { return };
        if let Err(error) = self.secrets.set(SESSION_KEY, &session.to_secret()).await {
            tracing::warn!(%error, "couldn't store refreshed tokens");
        }
    }

    /// The token couldn't be refreshed: wipes local data and publishes `SignedOut`.
    async fn sign_out_locally(&self) {
        if self.signing_out.load(Ordering::SeqCst) {
            return;
        }
        tracing::warn!("session token couldn't be refreshed; signing out");
        // Detaches the change watcher, which is the task running this.
        let signed_in = self.lock_signed_in().take();
        if let Some(SignedInClient {
            client,
            change_watcher: _,
        }) = signed_in
        {
            client.close_stores().await;
        }
        self.wipe_store_and_secrets().await;
        self.state.set(SessionState::SignedOut);
    }

    /// Logs out on the server where it can, then always wipes this device's
    /// data and publishes `SignedOut`. Runs to the end even if the caller
    /// stops waiting; a call while one is under way does nothing.
    pub async fn sign_out(self: &Arc<Self>) {
        if self.signing_out.swap(true, Ordering::SeqCst) {
            return;
        }
        let session = Arc::clone(self);
        self.runtime
            .run_to_end(async move {
                let signed_in = session.lock_signed_in().take();
                if let Some(SignedInClient { client, change_watcher }) = signed_in {
                    change_watcher.abort();
                    client.log_out_on_server().await;
                    client.close_stores().await;
                    session.wipe_store_and_secrets().await;
                    session.state.set(SessionState::SignedOut);
                }
                session.signing_out.store(false, Ordering::SeqCst);
            })
            .await;
    }

    /// Deletes the Matrix store and both secrets. A failing step is logged
    /// and the rest still run; the next launch wipes whichever half is left.
    async fn wipe_store_and_secrets(&self) {
        self.wipe_store().await;
        for key in [SESSION_KEY, PASSPHRASE_KEY] {
            if let Err(error) = self.secrets.delete(key).await {
                tracing::warn!(%error, key, "couldn't delete a stored secret");
            }
        }
    }

    /// Deletes matrix-sdk's store; one that isn't there is already deleted.
    async fn wipe_store(&self) {
        match remove_dir_all(&self.store_dir).await {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                tracing::warn!(%error, "couldn't delete the Matrix store");
            }
            Ok(()) | Err(_) => {}
        }
    }
}

/// Follows the client's token changes for as long as it is kept: writes
/// refreshed tokens, and signs out when the token is lost.
async fn watch_token_changes(weak: Weak<Session>, mut changes: TokenChanges) {
    loop {
        let change = changes.next().await;
        let Some(session) = weak.upgrade() else { return };
        match change {
            Some(TokenChange::Refreshed) => session.write_refreshed_session().await,
            Some(TokenChange::Lost) => return session.sign_out_locally().await,
            None => return,
        }
    }
}
