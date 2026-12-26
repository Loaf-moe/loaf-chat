//! The one place that touches matrix-sdk's types: building clients, probing
//! a server, the sign-ins, the signed-in client's stores, tokens and profile,
//! and converting SDK errors and sessions into the core's own types.

use core::error::Error;
use core::iter::{empty, successors};
use core::time::Duration;
#[cfg(any(test, feature = "test-support"))]
use std::io;
use std::path::Path;
use std::time::SystemTime;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::error::{
    BasicErrorResponseType, OAuthAuthorizationCodeError, OAuthDiscoveryError, RequestTokenError,
};
use matrix_sdk::authentication::oauth::registration::{ApplicationType, ClientMetadata, Localized, OAuthGrantType};
use matrix_sdk::authentication::oauth::{ClientId, ClientRegistrationData, OAuthError, OAuthSession, UserSession};
use matrix_sdk::config::RequestConfig;
use matrix_sdk::reqwest::header::CONTENT_TYPE;
use matrix_sdk::reqwest::{self, StatusCode};
use matrix_sdk::ruma::api::client::session::get_login_types::v3::LoginType;
use matrix_sdk::ruma::api::client::session::login::{
    self,
    v3::{LoginInfo, Password, Token},
};
use matrix_sdk::ruma::api::client::uiaa::{MatrixUserIdentifier, UserIdentifier};
use matrix_sdk::ruma::api::error::{Error as ApiError, ErrorBody, ErrorKind, RetryAfter};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{IdParseError, OwnedDeviceId, OwnedUserId, UserId as SdkUserId};
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::{
    AuthSession, Client, ClientBuildError, HttpError, RefreshTokenError, SessionChange, SessionMeta, SessionTokens,
    StoreError,
};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::timeout;
use url::{Host, Url};

use super::UserId;
use super::error::{
    AccountError, BrowserError, FinishError, PasswordError, ProfileError, Refusal, RestoreError, Unreachable,
};
use super::server::{IdentityProvider, ServerOffer, host_with_port};
use super::stored::{CorruptSession, StoreName, StoredAuth, StoredSession};
use crate::ports::auth_browser::AuthBrowser;

/// How long a rate limit lasts when the server doesn't say.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(30);

/// The query parameter an SSO callback carries the login token in.
const LOGIN_TOKEN_PARAM: &str = "loginToken";

/// How long a server logout may take before local data is wiped anyway.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(15);

/// The store's custom value that keeps the account's display name.
const DISPLAY_NAME: &[u8] = b"loaf.display_name";

/// Sign-in requests fail at once, with no retry, so a rate limit reaches
/// the UI as soon as the server answers.
fn no_retry_requests() -> RequestConfig {
    RequestConfig::new().disable_retry()
}

/// A server that answered discovery.
pub(crate) struct DiscoveredServer {
    /// The base URL the server delegates to.
    pub homeserver: Url,
    /// The server's name, the part after the colon in its users' ids, when
    /// discovery went through its well-known; `None` for an address that is
    /// the homeserver itself.
    pub server_name: Option<String>,
    /// The ways to sign in it offers.
    pub offer: ServerOffer,
}

/// Resolves `address` (a host, or `http://` and a host) and reads what it
/// offers, on a client with no store.
pub(crate) async fn discover_server(address: &str) -> Result<DiscoveredServer, Unreachable> {
    let client = Client::builder()
        .server_name_or_homeserver_url(address)
        .request_config(no_retry_requests())
        .build()
        .await
        .map_err(|error| {
            tracing::debug!(%error, "server didn't resolve");
            Unreachable::from(&error)
        })?;
    let login_types = client.matrix_auth().get_login_types().await.map_err(|error| {
        tracing::debug!(%error, "server's login types didn't load");
        Unreachable::from(&error)
    })?;
    let password = login_types
        .flows
        .iter()
        .any(|flow| matches!(flow, LoginType::Password(_)));
    let sso = login_types.flows.into_iter().find_map(|flow| {
        if let LoginType::Sso(sso_type) = flow {
            Some(
                sso_type
                    .identity_providers
                    .into_iter()
                    .map(|provider| IdentityProvider {
                        id: provider.id,
                        name: (!provider.name.is_empty()).then_some(provider.name),
                    })
                    .collect(),
            )
        } else {
            None
        }
    });
    let oauth = match client.oauth().server_metadata().await {
        Ok(_) => true,
        // A 404 that isn't `M_UNRECOGNIZED`, as a proxy in front of the
        // server answers, is still a server without OAuth.
        Err(OAuthDiscoveryError::NotSupported) => false,
        Err(OAuthDiscoveryError::Http(error))
            if error
                .as_client_api_error()
                .is_some_and(|api_error| api_error.status_code == StatusCode::NOT_FOUND) =>
        {
            false
        }
        Err(error) => {
            tracing::debug!(%error, "server's OAuth metadata didn't load");
            return Err(Unreachable::from(&error));
        }
    };
    Ok(DiscoveredServer {
        homeserver: client.homeserver(),
        server_name: client.server().and_then(|server| host_with_port(server.as_str())),
        offer: ServerOffer { oauth, sso, password },
    })
}

/// A matrix-sdk client on a store; the rest of the core holds it without
/// touching matrix-sdk's types.
#[derive(Clone)]
pub(crate) struct MatrixClient(Client);

impl MatrixClient {
    /// The SDK's client, for the rooms' own SDK adapter.
    pub(crate) const fn sdk(&self) -> &Client {
        &self.0
    }

    /// The client's token changes from now on.
    pub(crate) fn token_changes(&self) -> TokenChanges {
        TokenChanges(self.0.subscribe_to_session_changes())
    }

    /// Closes every store the client holds, waiting for operations in
    /// flight, so nothing it holds writes into a store about to be wiped
    /// and no file stays locked. matrix-sdk hands each SQLite connection to
    /// a blocking thread to close, so the last one closes a moment after
    /// this returns. SQLite may leave a database's `-wal` and `-shm` files
    /// behind, with nothing holding them.
    pub(crate) async fn close_stores(&self) {
        if let Err(error) = self.0.pause().await {
            tracing::warn!(%error, "couldn't close the Matrix store");
        }
    }

    /// Opens the stores [`Self::close_stores`] closed.
    pub(crate) async fn reopen_stores(&self) {
        if let Err(error) = self.0.resume().await {
            tracing::warn!(%error, "couldn't reopen the Matrix store");
        }
    }

    /// Logs out on the server, giving up after [`LOGOUT_TIMEOUT`].
    pub(crate) async fn log_out_on_server(&self) {
        match timeout(LOGOUT_TIMEOUT, self.0.logout()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "server logout failed"),
            Err(_elapsed) => tracing::warn!("server logout timed out"),
        }
    }

    /// Refreshes the tokens once more and says whether the server refused:
    /// `true` only when the session is gone for good. matrix-sdk reports a
    /// rejected token the same way whether its refresh was refused or never
    /// reached the server, so the refresh is tried again to tell the two
    /// apart. A refresh that works this time arrives as
    /// [`TokenChange::Refreshed`].
    pub(crate) async fn is_refresh_refused(&self) -> bool {
        let Err(error) = self.0.refresh_access_token().await else {
            return false;
        };
        tracing::debug!(%error, "token refresh failed again");
        match error {
            // The server rejected the access token and there is nothing to
            // refresh it with.
            RefreshTokenError::RefreshTokenRequired => true,
            RefreshTokenError::MatrixAuth(http) => http.as_client_api_error().is_some_and(|api_error| {
                let refused =
                    api_error.status_code == StatusCode::UNAUTHORIZED || api_error.status_code == StatusCode::FORBIDDEN;
                refused && matches!(api_error.body, ErrorBody::Standard(_))
            }),
            RefreshTokenError::OAuth(oauth) => matches!(
                oauth.as_ref(),
                OAuthError::RefreshToken(RequestTokenError::ServerResponse(response))
                    if *response.error() == BasicErrorResponseType::InvalidGrant
            ),
        }
    }

    /// The ed25519 key the client's store holds for this device, which
    /// other clients show for it; `None` when the store holds none.
    pub(crate) async fn device_key(&self) -> Option<String> {
        self.0.encryption().ed25519_key().await
    }

    /// The session the client holds now, in the form the secret store
    /// keeps, with the key its store holds for the device. `store` is the
    /// directory of the client's store and `passphrase` encrypts it.
    pub(crate) async fn stored_session(&self, store: &StoreName, passphrase: &str) -> Result<StoredSession, NoSession> {
        let client = &self.0;
        let device_key = self.device_key().await.ok_or(NoSession)?;
        let (meta, auth) = match client.session().ok_or(NoSession)? {
            AuthSession::Matrix(MatrixSession { meta, tokens }) => (
                meta,
                StoredAuth::Matrix {
                    access_token: tokens.access_token,
                    refresh_token: tokens.refresh_token,
                },
            ),
            AuthSession::OAuth(session) => {
                let OAuthSession {
                    client_id,
                    user: UserSession { meta, tokens },
                } = *session;
                (
                    meta,
                    StoredAuth::OAuth {
                        client_id: client_id.as_str().to_owned(),
                        access_token: tokens.access_token,
                        refresh_token: tokens.refresh_token,
                    },
                )
            }
            _ => return Err(NoSession),
        };
        Ok(StoredSession {
            homeserver: client.homeserver(),
            user: UserId::from(&*meta.user_id),
            device: meta.device_id.to_string().into(),
            device_key,
            auth,
            store: store.clone(),
            passphrase: Some(passphrase.to_owned()),
        })
    }

    /// The account's display name, as the server has it.
    pub(crate) async fn display_name(&self) -> Result<Option<String>, ProfileError> {
        self.0.account().get_display_name().await.map_err(|error| {
            tracing::debug!(%error, "display name didn't load");
            ProfileError::from(&error)
        })
    }

    /// The account's display name as kept with the store; `None` when none
    /// is kept or it couldn't be read, which is logged.
    pub(crate) async fn kept_display_name(&self) -> Option<String> {
        match self.kept_value(DISPLAY_NAME).await {
            Ok(name) => name.and_then(|name| String::from_utf8(name).ok()),
            Err(error) => {
                tracing::warn!(%error, "couldn't read the kept display name");
                None
            }
        }
    }

    /// Keeps `name` with the store as the account's display name; `None`
    /// keeps that it has none.
    ///
    /// # Errors
    ///
    /// The store wouldn't take it.
    pub(crate) async fn keep_display_name(&self, name: Option<&str>) -> Result<(), StoreError> {
        self.keep_value(DISPLAY_NAME, name.map(|name| name.as_bytes().to_vec()))
            .await
    }

    /// What the core keeps with the client's store under `key`; `None` when
    /// it keeps nothing there. Sign-out deletes the store, and every value
    /// kept with it.
    ///
    /// # Errors
    ///
    /// The store couldn't be read.
    pub(crate) async fn kept_value(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.state_store().get_custom_value(key).await
    }

    /// Keeps `value` with the client's store under `key`; `None` removes
    /// what is kept there.
    ///
    /// # Errors
    ///
    /// The store wouldn't take it.
    pub(crate) async fn keep_value(&self, key: &[u8], value: Option<Vec<u8>>) -> Result<(), StoreError> {
        #[cfg(any(test, feature = "test-support"))]
        self.fail_if_broken(Seam::KeptValues).await?;
        let store = self.0.state_store();
        match value {
            Some(value) => store.set_custom_value(key, value).await,
            None => store.remove_custom_value(key).await,
        }
        .map(|_previous| ())
    }
}

/// Something a test breaks in a client's store, to see what the core does
/// when a real store fails there. Only test builds have it.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seam {
    /// Setting the sync up, at every later start.
    SyncSetup,
    /// Keeping a value with the store.
    KeptValues,
    /// Opening a room's timeline.
    Timelines,
    /// Sending a message, sending one again and deleting one.
    Sends,
    /// Reading who is in a voice channel's call.
    CallMemberships,
}

#[cfg(any(test, feature = "test-support"))]
impl Seam {
    /// The store's custom value that says this is broken.
    pub(crate) const fn key(self) -> &'static [u8] {
        match self {
            Self::SyncSetup => b"loaf.test.fail_sync_setup",
            Self::KeptValues => b"loaf.test.refuse_kept_values",
            Self::Timelines => b"loaf.test.fail_timelines",
            Self::Sends => b"loaf.test.fail_sends",
            Self::CallMemberships => b"loaf.test.fail_call_memberships",
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl MatrixClient {
    /// Breaks `seam` in the client's store, or mends it.
    ///
    /// # Errors
    ///
    /// The store wouldn't take the value that says so.
    pub(crate) async fn set_broken(&self, seam: Seam, broken: bool) -> Result<(), StoreError> {
        let store = self.0.state_store();
        if broken {
            store.set_custom_value(seam.key(), vec![1]).await
        } else {
            store.remove_custom_value(seam.key()).await
        }
        .map(|_previous| ())
    }

    /// Forgets what the server said of its versions and features, in
    /// memory and in the store, as a store that never held an answer.
    ///
    /// # Errors
    ///
    /// The store wouldn't let go of it.
    pub(crate) async fn forget_server_versions(&self) -> Result<(), StoreError> {
        match self.0.reset_supported_versions().await {
            Ok(()) => Ok(()),
            Err(matrix_sdk::Error::StateStore(error)) => Err(*error),
            Err(other) => Err(StoreError::backend(other)),
        }
    }

    /// Fails as a store that won't answer does when a test has broken
    /// `seam`.
    ///
    /// # Errors
    ///
    /// `seam` is broken, or the store couldn't be read.
    pub(crate) async fn fail_if_broken(&self, seam: Seam) -> Result<(), StoreError> {
        if self.0.state_store().get_custom_value(seam.key()).await?.is_some() {
            return Err(StoreError::backend(io::Error::other("a test broke the store here")));
        }
        Ok(())
    }
}

/// What happened to a signed-in client's tokens.
pub(crate) enum TokenChange {
    /// The client refreshed them, or may have: what it holds now is current.
    Refreshed,
    /// The server rejected the access token and the client's own refresh
    /// didn't replace it. That refresh may have failed only because the
    /// server couldn't be reached; [`MatrixClient::is_refresh_refused`] tells.
    Rejected,
}

/// A signed-in client's token changes, oldest first.
pub(crate) struct TokenChanges(Receiver<SessionChange>);

impl TokenChanges {
    /// The next change; `None` once the client is gone.
    pub(crate) async fn next(&mut self) -> Option<TokenChange> {
        match self.0.recv().await {
            // A missed change may have been a refresh; the client's current
            // tokens are what to keep either way.
            Ok(SessionChange::TokensRefreshed) | Err(RecvError::Lagged(_)) => Some(TokenChange::Refreshed),
            Ok(SessionChange::UnknownToken(_)) => Some(TokenChange::Rejected),
            Err(RecvError::Closed) => None,
        }
    }
}

/// A client for signing in to `homeserver`, on a new store at `store`
/// encrypted with `passphrase`, refreshing its own tokens once signed in.
pub(crate) async fn build_sign_in_client(
    homeserver: &Url,
    store: &Path,
    passphrase: &str,
) -> Result<MatrixClient, FinishError> {
    let client = Client::builder()
        .homeserver_url(homeserver.as_str())
        .sqlite_store(store, Some(passphrase))
        .request_config(no_retry_requests())
        .handle_refresh_tokens()
        .build()
        .await?;
    Ok(MatrixClient(client))
}

impl From<ClientBuildError> for RestoreError {
    /// The store wouldn't open, for instance with the wrong passphrase.
    fn from(error: ClientBuildError) -> Self {
        Self::StoreWontOpen {
            message: error.to_string(),
        }
    }
}

impl From<matrix_sdk::Error> for RestoreError {
    /// The store opened but wouldn't take the session.
    fn from(error: matrix_sdk::Error) -> Self {
        Self::SessionRefused {
            message: error.to_string(),
        }
    }
}

/// Brings `session` back on its store, with no network.
pub(crate) async fn restore_client(
    session: &StoredSession,
    store: &Path,
    passphrase: &str,
) -> Result<MatrixClient, RestoreError> {
    let auth = AuthSession::try_from(session)?;
    let client = MatrixClient(
        Client::builder()
            .homeserver_url(session.homeserver.as_str())
            .sqlite_store(store, Some(passphrase))
            .handle_refresh_tokens()
            .build()
            .await?,
    );
    if let Err(error) = client.0.restore_session(auth).await {
        // Closed, so the store holds no connection from a failed restore.
        client.close_stores().await;
        return Err(error.into());
    }
    Ok(client)
}

/// A `/login` the server accepted: its tokens exist on the server, and
/// [`Self::finish`] sets the client up with them.
pub(crate) struct LoginAnswer {
    /// The client that sent the `/login`.
    client: Client,
    /// The server's answer, tokens included.
    response: login::v3::Response,
}

impl LoginAnswer {
    /// Signs the client in with the answer. If matrix-sdk fails to set the
    /// session up on this device, the answer's token is logged out first.
    pub(crate) async fn finish(self) -> Result<(), FinishError> {
        let Self { client, response } = self;
        let access_token = response.access_token.clone();
        let session = MatrixSession {
            meta: SessionMeta {
                user_id: response.user_id,
                device_id: response.device_id,
            },
            tokens: SessionTokens {
                access_token: response.access_token,
                refresh_token: response.refresh_token,
            },
        };
        let restored = client
            .matrix_auth()
            .restore_session(session, RoomLoadSettings::default())
            .await;
        if let Err(error) = restored {
            tracing::warn!(%error, "the client wouldn't take the server's login; logging it out");
            // The server issued a token the client won't hold; it would stay
            // valid there with nothing on this device to log it out later.
            log_out_token(&client, &access_token).await;
            return Err(FinishError::from(&error));
        }
        Ok(())
    }
}

/// What a browser sign-in came back with: the rest of the sign-in is
/// [`Self::finish`].
pub(crate) enum BrowserAnswer {
    /// SSO: the server accepted the login token.
    Login(LoginAnswer),
    /// OAuth: the browser came back with a callback to finish from.
    OAuth {
        /// The client the authorization was started on.
        client: Client,
        /// Where the browser came back to, authorization code included.
        callback: Url,
    },
}

impl BrowserAnswer {
    /// Signs the client in with the answer.
    pub(crate) async fn finish(self) -> Result<(), BrowserError> {
        match self {
            Self::Login(login) => Ok(login.finish().await?),
            Self::OAuth { client, callback } => client.oauth().finish_login(callback.into()).await.map_err(|error| {
                tracing::debug!(%error, "OAuth authorization didn't finish");
                BrowserError::from(&error)
            }),
        }
    }
}

/// Sends one `/login` with `info`, asking for a refresh token, and returns
/// as soon as the server has answered, with nothing awaited in between: the
/// caller decides what happens to a token that now exists. The SDK's own
/// login builder retries on its own, which would hide a rate limit from the
/// UI.
async fn send_login(client: &Client, info: LoginInfo, device_name: &str) -> Result<LoginAnswer, matrix_sdk::Error> {
    let mut request = login::v3::Request::new(info);
    request.initial_device_display_name = Some(device_name.to_owned());
    request.refresh_token = true;
    let response = client.send(request).with_request_config(no_retry_requests()).await?;
    Ok(LoginAnswer {
        client: client.clone(),
        response,
    })
}

/// Logs `access_token` out on the server `client` points at, giving up after
/// [`LOGOUT_TIMEOUT`]. The client doesn't hold the token, so the request
/// goes out on its HTTP client directly.
async fn log_out_token(client: &Client, access_token: &str) {
    let url = format!(
        "{}/_matrix/client/v3/logout",
        client.homeserver().as_str().trim_end_matches('/')
    );
    let sent = client
        .http_client()
        .post(url)
        .bearer_auth(access_token)
        .header(CONTENT_TYPE, "application/json")
        .body("{}")
        .timeout(LOGOUT_TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status);
    if let Err(error) = sent {
        tracing::warn!(%error, "couldn't log out a token the client wouldn't hold");
    }
}

/// Sends the `/login` for `m.id.user` with `user` and `password`.
pub(crate) async fn password_sign_in(
    MatrixClient(client): &MatrixClient,
    user: &str,
    password: &str,
    device_name: &str,
) -> Result<LoginAnswer, PasswordError> {
    let identifier = UserIdentifier::Matrix(MatrixUserIdentifier::new(user.to_owned()));
    let info = LoginInfo::Password(Password::new(identifier, password.to_owned()));
    send_login(client, info, device_name)
        .await
        .map_err(|error| PasswordError::from_login(&error, SystemTime::now()))
}

/// Opens the server's SSO page for `provider` (or its only page) and sends
/// the `/login` for the login token the browser comes back with.
pub(crate) async fn sso_sign_in(
    MatrixClient(client): &MatrixClient,
    browser: &dyn AuthBrowser,
    provider: Option<&str>,
    device_name: &str,
) -> Result<BrowserAnswer, BrowserError> {
    let redirect = browser.redirect_uri().await?;
    let page_text = client
        .matrix_auth()
        .get_sso_login_url(redirect.as_str(), provider)
        .await
        .map_err(|error| BrowserError::from(&error))?;
    let page = Url::parse(&page_text).map_err(|error| FinishError::Sdk {
        message: error.to_string(),
    })?;
    let callback = browser.authenticate(page).await?;
    let token = callback
        .query_pairs()
        .find_map(|(key, value)| (key == LOGIN_TOKEN_PARAM).then(|| value.into_owned()))
        .ok_or(BrowserError::ProviderDidntFinish)?;
    send_login(client, LoginInfo::Token(Token::new(token)), device_name)
        .await
        .map(BrowserAnswer::Login)
        .map_err(|error| {
            tracing::debug!(%error, "server refused the login token");
            BrowserError::from(&error)
        })
}

/// Registers loaf as a public client, opens the authorization page and
/// returns the callback the browser comes back with.
pub(crate) async fn oauth_sign_in(
    MatrixClient(client): &MatrixClient,
    browser: &dyn AuthBrowser,
) -> Result<BrowserAnswer, BrowserError> {
    let redirect = browser.redirect_uri().await?;
    let registration = oauth_registration_data(&redirect)?;
    let oauth = client.oauth();
    let authorization = oauth
        .login(redirect, None, Some(registration), None)
        .build()
        .await
        .map_err(|error| {
            tracing::debug!(%error, "couldn't start the OAuth authorization");
            BrowserError::from(&error)
        })?;
    let callback = browser.authenticate(authorization.url).await?;
    Ok(BrowserAnswer::OAuth {
        client: client.clone(),
        callback,
    })
}

/// What dynamic registration sends for loaf: a native public client using
/// the authorization-code grant with `redirect`.
fn oauth_registration_data(redirect: &Url) -> Result<ClientRegistrationData, FinishError> {
    let sdk_error = |error: &dyn Error| FinishError::Sdk {
        message: error.to_string(),
    };
    let client_uri = Url::parse("https://loaf.moe").map_err(|error| sdk_error(&error))?;
    let mut metadata = ClientMetadata::new(
        ApplicationType::Native,
        vec![OAuthGrantType::AuthorizationCode {
            redirect_uris: vec![registered_redirect(redirect)],
        }],
        Localized::new(client_uri, empty()),
    );
    metadata.client_name = Some(Localized::new("Loaf Chat".to_owned(), empty()));
    Raw::new(&metadata)
        .map(ClientRegistrationData::new)
        .map_err(|error| sdk_error(&error))
}

/// The redirect as registered: a loopback redirect without its port, as the
/// Matrix spec requires of native clients; any other redirect as it is.
pub(crate) fn registered_redirect(redirect: &Url) -> Url {
    let loopback = match redirect.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(domain)) => domain == "localhost",
        None => false,
    };
    let mut registered = redirect.clone();
    if loopback && registered.set_port(None).is_ok() {
        registered
    } else {
        redirect.clone()
    }
}

/// The network failure somewhere in `error`'s chain of causes, if any. An
/// error wrapped transparently is skipped by `source()`, so callers holding
/// one match it directly.
fn find_unreachable(error: &(dyn Error + 'static)) -> Option<Unreachable> {
    successors(Some(error), |&cause| cause.source())
        .find_map(|cause| {
            cause
                .downcast_ref::<reqwest::Error>()
                .or_else(|| cause.downcast_ref::<Box<reqwest::Error>>().map(AsRef::as_ref))
        })
        .map(Unreachable::from)
}

/// The error the server answered with, in `error` or in the one matrix-sdk
/// kept from an earlier request; `None` when it is no server's answer.
pub(crate) fn server_error(error: &HttpError) -> Option<&ApiError> {
    if let HttpError::Cached(kept) = error {
        server_error(kept)
    } else {
        error.as_client_api_error()
    }
}

impl From<&reqwest::Error> for Unreachable {
    fn from(failure: &reqwest::Error) -> Self {
        if failure.is_timeout() {
            Self::Timeout
        } else {
            Self::Connect
        }
    }
}

impl From<&HttpError> for Unreachable {
    fn from(error: &HttpError) -> Self {
        if let HttpError::Cached(inner) = error {
            return Self::from(inner.as_ref());
        }
        if let HttpError::Reqwest(failure) = error {
            return Self::from(failure);
        }
        match error.as_client_api_error() {
            Some(api_error)
                if api_error.status_code.is_server_error() || matches!(api_error.body, ErrorBody::Standard(_)) =>
            {
                Self::Status {
                    code: api_error.status_code.as_u16(),
                }
            }
            Some(_) | None => Self::NotMatrix,
        }
    }
}

impl From<&ClientBuildError> for Unreachable {
    fn from(error: &ClientBuildError) -> Self {
        if let ClientBuildError::Http(http) = error {
            Self::from(http)
        } else {
            // Discovery found no homeserver: the name's well-known and its
            // `/versions` didn't answer as Matrix.
            find_unreachable(error).unwrap_or(Self::NotMatrix)
        }
    }
}

impl From<&OAuthDiscoveryError> for Unreachable {
    fn from(error: &OAuthDiscoveryError) -> Self {
        if let OAuthDiscoveryError::Http(http) = error {
            Self::from(http)
        } else {
            Self::NotMatrix
        }
    }
}

/// The error isn't a failure to reach the server: the server answered, or
/// the failure was on this device.
#[derive(Debug)]
pub struct Answered;

impl TryFrom<&matrix_sdk::Error> for Unreachable {
    type Error = Answered;

    /// The reason a request got no Matrix answer; [`Answered`] when the
    /// server answered with an error the caller classifies.
    fn try_from(error: &matrix_sdk::Error) -> Result<Self, Answered> {
        let matrix_sdk::Error::Http(http) = error else {
            return Err(Answered);
        };
        let answered = server_error(http).is_some_and(|api_error| {
            matches!(api_error.body, ErrorBody::Standard(_)) || api_error.status_code.is_client_error()
        });
        if answered {
            Err(Answered)
        } else {
            Ok(Self::from(http.as_ref()))
        }
    }
}

impl From<ClientBuildError> for FinishError {
    fn from(error: ClientBuildError) -> Self {
        Self::Sdk {
            message: error.to_string(),
        }
    }
}

impl From<&matrix_sdk::Error> for FinishError {
    fn from(error: &matrix_sdk::Error) -> Self {
        Self::Sdk {
            message: error.to_string(),
        }
    }
}

/// The server's error is about something other than the account.
#[derive(Debug)]
pub struct NotAboutTheAccount;

impl TryFrom<&ErrorKind> for AccountError {
    type Error = NotAboutTheAccount;

    /// What `kind` says about the account.
    fn try_from(kind: &ErrorKind) -> Result<Self, NotAboutTheAccount> {
        if matches!(kind, ErrorKind::UserDeactivated) {
            Ok(Self::Deactivated)
        } else if matches!(kind, ErrorKind::UserLocked) {
            Ok(Self::Locked)
        } else if let ErrorKind::ResourceLimitExceeded(limit) = kind {
            Ok(Self::ServerFull {
                admin_contact: limit.admin_contact.clone(),
            })
        } else {
            Err(NotAboutTheAccount)
        }
    }
}

impl PasswordError {
    /// A failed password login, as of `now` for a rate limit given as a date.
    pub(crate) fn from_login(error: &matrix_sdk::Error, now: SystemTime) -> Self {
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return unreachable.into();
        }
        let Some(api_error) = error.as_client_api_error() else {
            return FinishError::from(error).into();
        };
        let kind = api_error.error_kind();
        if let Some(account) = kind.and_then(|about| AccountError::try_from(about).ok()) {
            return account.into();
        }
        match kind {
            Some(ErrorKind::Forbidden) => Self::WrongPassword,
            Some(ErrorKind::InvalidUsername) => Self::InvalidUsername,
            Some(ErrorKind::LimitExceeded(limit)) => Self::RateLimited {
                retry_after: retry_after(limit.retry_after.as_ref(), now),
            },
            _ => Self::Refused(Refusal::from(api_error)),
        }
    }
}

impl From<&matrix_sdk::Error> for ProfileError {
    fn from(error: &matrix_sdk::Error) -> Self {
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return unreachable.into();
        }
        match error.as_client_api_error() {
            Some(api_error) => Self::Refused(Refusal::from(api_error)),
            None if matches!(error, matrix_sdk::Error::AuthenticationRequired) => Self::SignedOut,
            None => Self::Sdk {
                message: error.to_string(),
            },
        }
    }
}

impl From<&ApiError> for Refusal {
    /// A server error kept whole: its `errcode` and text, or the HTTP
    /// status and its reason for a body that isn't a Matrix error.
    fn from(api_error: &ApiError) -> Self {
        if let ErrorBody::Standard(body) = &api_error.body {
            Self {
                code: body.kind.errcode().as_str().to_owned(),
                message: body.message.clone(),
            }
        } else {
            let status = api_error.status_code;
            Self {
                code: status.as_str().to_owned(),
                message: status.canonical_reason().unwrap_or_default().to_owned(),
            }
        }
    }
}

impl From<&matrix_sdk::Error> for BrowserError {
    /// A failed request while signing in through the browser: building the
    /// SSO page, the login token, or finishing OAuth.
    fn from(error: &matrix_sdk::Error) -> Self {
        if let matrix_sdk::Error::OAuth(oauth) = error {
            return if matches!(
                oauth.as_ref(),
                OAuthError::AuthorizationCode(OAuthAuthorizationCodeError::Cancelled)
            ) {
                Self::Declined
            } else {
                find_unreachable(oauth.as_ref()).map_or(Self::ProviderDidntFinish, Self::from)
            };
        }
        if let Ok(unreachable) = Unreachable::try_from(error) {
            return unreachable.into();
        }
        match error.as_client_api_error() {
            // The server answered and refused, with a Matrix error or without.
            Some(api_error) => api_error
                .error_kind()
                .and_then(|kind| AccountError::try_from(kind).ok())
                .map_or(Self::ProviderDidntFinish, Self::from),
            None => FinishError::from(error).into(),
        }
    }
}

impl From<&OAuthError> for BrowserError {
    /// A failure before the authorization page opens: discovery or
    /// registration. One while finishing arrives as a `matrix_sdk::Error`.
    fn from(error: &OAuthError) -> Self {
        if let Some(unreachable) = find_unreachable(error) {
            return unreachable.into();
        }
        if let OAuthError::Discovery(discovery) = error {
            Unreachable::from(discovery).into()
        } else if let OAuthError::ClientRegistration(_) = error {
            Self::RegistrationRefused
        } else {
            FinishError::Sdk {
                message: error.to_string(),
            }
            .into()
        }
    }
}

/// The server's delay as of `now`, rounded up to whole seconds and at least
/// one; thirty seconds when it names none.
pub(crate) fn retry_after(retry_after: Option<&RetryAfter>, now: SystemTime) -> Duration {
    let delay = match retry_after {
        None => return DEFAULT_RETRY_AFTER,
        Some(RetryAfter::Delay(delay)) => *delay,
        Some(RetryAfter::DateTime(at)) => at.duration_since(now).unwrap_or(Duration::ZERO),
    };
    let seconds = delay.as_secs().saturating_add(u64::from(delay.subsec_nanos() > 0));
    Duration::from_secs(seconds.max(1))
}

/// A signed-in client turned out to hold no session, or no key for its
/// device.
#[derive(Debug, thiserror::Error)]
#[error("signed-in client holds no session")]
pub(crate) struct NoSession;

impl From<NoSession> for FinishError {
    fn from(error: NoSession) -> Self {
        Self::Sdk {
            message: error.to_string(),
        }
    }
}

/// Why matrix-sdk refused the session's user id, in its words, which name
/// the rule the id breaks and never quote the id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("matrix-sdk refused its user id: {reason}")]
pub struct UserIdFault {
    /// matrix-sdk's text.
    pub reason: String,
}

impl From<IdParseError> for UserIdFault {
    /// The rule `error` says the id breaks.
    fn from(error: IdParseError) -> Self {
        Self {
            reason: error.to_string(),
        }
    }
}

impl TryFrom<&StoredSession> for AuthSession {
    type Error = CorruptSession;

    /// The SDK's form of a stored session.
    fn try_from(session: &StoredSession) -> Result<Self, CorruptSession> {
        let meta = SessionMeta {
            user_id: OwnedUserId::try_from(session.user.as_str())
                .map_err(|error| CorruptSession::from(UserIdFault::from(error)))?,
            device_id: OwnedDeviceId::from(session.device.as_str()),
        };
        Ok(match &session.auth {
            StoredAuth::Matrix {
                access_token,
                refresh_token,
            } => Self::Matrix(MatrixSession {
                meta,
                tokens: SessionTokens {
                    access_token: access_token.clone(),
                    refresh_token: refresh_token.clone(),
                },
            }),
            StoredAuth::OAuth {
                client_id,
                access_token,
                refresh_token,
            } => Self::OAuth(Box::new(OAuthSession {
                client_id: ClientId::new(client_id.clone()),
                user: UserSession {
                    meta,
                    tokens: SessionTokens {
                        access_token: access_token.clone(),
                        refresh_token: refresh_token.clone(),
                    },
                },
            })),
        })
    }
}

impl From<&SdkUserId> for UserId {
    /// An id the server sent, which matrix-sdk has already checked.
    fn from(id: &SdkUserId) -> Self {
        Self {
            id: id.as_str().to_owned(),
            server_name: id.server_name().as_str().to_owned(),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use std::time::SystemTime;

    use matrix_sdk::ruma::api::error::RetryAfter;
    use url::Url;

    use super::*;

    #[test]
    fn retry_after_defaults_to_thirty_seconds() {
        assert_eq!(retry_after(None, SystemTime::now()), Duration::from_secs(30));
    }

    #[test]
    fn retry_after_rounds_up_to_whole_seconds() {
        let now = SystemTime::now();
        let delay = |millis| retry_after(Some(&RetryAfter::Delay(Duration::from_millis(millis))), now);
        assert_eq!(delay(2000), Duration::from_secs(2));
        assert_eq!(delay(2001), Duration::from_secs(3));
        let at = retry_after(Some(&RetryAfter::DateTime(now + Duration::from_millis(2200))), now);
        assert_eq!(at, Duration::from_secs(3));
    }

    #[test]
    fn retry_after_is_at_least_a_second() {
        let now = SystemTime::now();
        assert_eq!(
            retry_after(Some(&RetryAfter::Delay(Duration::ZERO)), now),
            Duration::from_secs(1)
        );
        let past = retry_after(Some(&RetryAfter::DateTime(now - Duration::from_secs(10))), now);
        assert_eq!(past, Duration::from_secs(1));
    }

    #[test]
    fn only_loopback_redirects_lose_their_port() {
        for (redirect, registered) in [
            ("http://127.0.0.1:4567/callback", "http://127.0.0.1/callback"),
            ("http://[::1]:4567/callback", "http://[::1]/callback"),
            ("http://localhost:4567/callback", "http://localhost/callback"),
            ("https://loaf.moe:8443/callback", "https://loaf.moe:8443/callback"),
            ("moe.loaf.chat:/callback", "moe.loaf.chat:/callback"),
        ] {
            assert_eq!(registered_redirect(&Url::parse(redirect).unwrap()).as_str(), registered);
        }
    }
}
