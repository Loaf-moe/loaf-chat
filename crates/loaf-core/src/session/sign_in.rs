//! A discovered server and the sign-ins it offers, each a handle that can
//! be tried again after a sign-in that failed.

use alloc::sync::Arc;
use core::fmt;

use url::Url;

use super::Session;
use super::error::{BrowserError, EmptyFields, PasswordError};
use super::sdk::{self, BrowserAnswer, DiscoveredServer, LoginAnswer};
use super::server::{AuthMethods, BrowserMethod};
use super::username::Username;

/// A server that answered discovery, and the ways it offers to sign in.
#[derive(Debug)]
pub struct Server {
    /// The host as typed.
    name: String,
    /// Present where the server takes a password.
    password: Option<PasswordSignIn>,
    /// OAuth alone, or one per SSO provider in the server's order.
    browser: Vec<BrowserSignIn>,
}

impl Server {
    /// The sign-ins `discovered` found on the server typed as `name`.
    pub(crate) fn new(session: &Arc<Session>, name: String, discovered: DiscoveredServer) -> Self {
        let methods = AuthMethods::from(&discovered.offer);
        let browser = methods
            .browser
            .into_iter()
            .map(|method| BrowserSignIn {
                session: Arc::clone(session),
                homeserver: discovered.homeserver.clone(),
                name: match &method {
                    BrowserMethod::SsoProvider {
                        name: provider_name,
                        id: _,
                    } => provider_name.clone(),
                    BrowserMethod::OAuth | BrowserMethod::Sso => name.clone(),
                },
                method,
            })
            .collect();
        let password = methods.password.then(|| PasswordSignIn {
            session: Arc::clone(session),
            homeserver: discovered.homeserver,
            server_name: discovered.server_name,
        });
        Self {
            name,
            password,
            browser,
        }
    }

    /// The host as typed, never the base URL it delegates to.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Signing in with a password, where the server takes one.
    #[must_use]
    pub fn password_sign_in(&self) -> Option<PasswordSignIn> {
        self.password.clone()
    }

    /// Signing in in the system browser: OAuth alone, or one per SSO provider.
    #[must_use]
    pub fn browser_sign_ins(&self) -> Vec<BrowserSignIn> {
        self.browser.clone()
    }
}

/// Signing in to one server with a username and password.
#[derive(Clone)]
pub struct PasswordSignIn {
    /// Signs in and keeps the session.
    session: Arc<Session>,
    /// The base URL discovery resolved.
    homeserver: Url,
    /// The server's name, when discovery learned it.
    server_name: Option<String>,
}

impl PasswordSignIn {
    /// Signs in as `user`, read as a [`Username`], with `password` and keeps
    /// the session.
    ///
    /// # Errors
    ///
    /// See [`PasswordError`]; [`NotStarted::NotSignedOut`] once an
    /// account is signed in. [`PasswordError::OtherServer`] and
    /// [`PasswordError::InvalidUsername`] for a username that can't be
    /// read send nothing.
    pub async fn sign_in(&self, user: &str, password: &str) -> Result<(), PasswordError> {
        if let Some(fields) = EmptyFields::of(user, password) {
            return Err(PasswordError::Empty(fields));
        }
        let username = Username::parse(user).ok_or(PasswordError::InvalidUsername)?;
        let user_text = username.to_send(self.server_name.as_deref())?;
        let session = Arc::clone(&self.session);
        let homeserver = self.homeserver.clone();
        let password_text = password.to_owned();
        self.session
            // Boxed: the sign-in's future is too large to move by value.
            .run(Box::pin(async move {
                session
                    .sign_in_on_fresh_store(
                        &homeserver,
                        async |client, device_name| {
                            sdk::password_sign_in(client, &user_text, &password_text, device_name).await
                        },
                        |answer: LoginAnswer| async move { answer.finish().await.map_err(PasswordError::from) },
                    )
                    .await
            }))
            .await
    }
}

// Shows where it signs in to, not the core behind it.
impl fmt::Debug for PasswordSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordSignIn")
            .field("homeserver", &self.homeserver.as_str())
            .finish_non_exhaustive()
    }
}

/// Signing in to one server in the system browser, by OAuth or one SSO provider.
#[derive(Clone)]
pub struct BrowserSignIn {
    /// Signs in and keeps the session.
    session: Arc<Session>,
    /// The base URL discovery resolved.
    homeserver: Url,
    /// The provider's name, or the server's for OAuth.
    name: String,
    /// OAuth, or which SSO provider.
    method: BrowserMethod,
}

impl BrowserSignIn {
    /// The provider's name, or the server's for OAuth.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Signs in through the platform's `AuthBrowser` and keeps the session.
    ///
    /// # Errors
    ///
    /// See [`BrowserError`]; [`NotStarted::NotSignedOut`] once an account
    /// is signed in.
    pub async fn sign_in(&self) -> Result<(), BrowserError> {
        let session = Arc::clone(&self.session);
        let homeserver = self.homeserver.clone();
        let method = self.method.clone();
        self.session
            // Boxed: the sign-in's future is too large to move by value.
            .run(Box::pin(async move {
                let browser = session.auth_browser();
                session
                    .sign_in_on_fresh_store(
                        &homeserver,
                        async |client, device_name| match &method {
                            BrowserMethod::OAuth => sdk::oauth_sign_in(client, browser.as_ref()).await,
                            BrowserMethod::Sso => sdk::sso_sign_in(client, browser.as_ref(), None, device_name).await,
                            BrowserMethod::SsoProvider { id, name: _ } => {
                                sdk::sso_sign_in(client, browser.as_ref(), Some(id), device_name).await
                            }
                        },
                        BrowserAnswer::finish,
                    )
                    .await
            }))
            .await
    }
}

// Shows which sign-in it is, not the core behind it.
impl fmt::Debug for BrowserSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserSignIn")
            .field("name", &self.name)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}
