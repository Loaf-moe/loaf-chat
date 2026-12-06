//! The only code that calls the core. Core's futures run on its own runtime
//! and any executor can await them, so views await them on GPUI's.

use alloc::sync::Arc;

use gpui::{App, AppContext as _, Entity, Global, Task};
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::SessionState;

/// The running core.
pub struct Bridge {
    /// The core; every command goes through it.
    core: Arc<Core>,
}

impl Global for Bridge {}

/// The core couldn't be started.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    /// The Keychain couldn't be opened.
    #[error("couldn't open the keychain: {0}")]
    Keychain(#[from] SecretStoreError),
    /// The core couldn't start.
    #[error(transparent)]
    Core(#[from] StartError),
}

impl Bridge {
    /// Starts the core, resolving once the stored session, if any, is restored.
    ///
    /// # Errors
    ///
    /// [`BridgeError::Core`] when the core can't start.
    pub async fn start(config: CoreConfig) -> Result<Self, BridgeError> {
        Ok(Self {
            core: Core::start(config).await?,
        })
    }

    /// The session's state as an entity, updated as the core publishes it.
    pub fn session_model(&self, cx: &mut App) -> Entity<SessionModel> {
        let mut states = self.core.session().state();
        let state = states.get();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while let Some(state) = states.next().await {
                    let updated = model.update(cx, |model: &mut SessionModel, cx| {
                        model.state = state;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            SessionModel { state, _listen: listen }
        })
    }

    /// The core; views await its calls on GPUI's background executor.
    #[must_use]
    pub const fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

/// The session's latest state, for views to observe.
pub struct SessionModel {
    /// What the core last published.
    state: SessionState,
    /// Applies the core's states to this entity.
    _listen: Task<()>,
}

impl SessionModel {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SessionState {
        &self.state
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use loaf_core::session::SessionState;

    use crate::test_support::{Homeserver, Ports, eventually, signed_out};

    #[gpui::test]
    fn session_model_follows_core(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let ports = Ports::new();
        let server = ports.block_on(async {
            let server = Homeserver::new().await;
            server.offers_password().await;
            server.accepts_password("alice", "pw").await;
            server.accepts_logout().await;
            server
        });
        let bridge = ports.bridge();
        let model = cx.update(|cx| bridge.session_model(cx));
        assert!(matches!(
            cx.read(|cx| model.read(cx).state().clone()),
            SessionState::SignedOut(_)
        ));

        let signed_out = signed_out(&bridge);
        let address = server.address();
        let _signing_in = cx.update(|cx| {
            cx.background_executor().spawn(async move {
                let server = signed_out.discover(&address).await.unwrap();
                server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
            })
        });
        let mut signed_in = None;
        eventually(cx, |cx| {
            if let SessionState::SignedIn(account) = cx.read(|cx| model.read(cx).state().clone()) {
                signed_in = Some(account);
            }
            signed_in.is_some()
        });
        let account = signed_in.unwrap();

        let _signing_out = cx.update(|cx| cx.background_executor().spawn(async move { account.sign_out().await }));
        eventually(cx, |cx| {
            matches!(cx.read(|cx| model.read(cx).state().clone()), SessionState::SignedOut(_))
        });
    }
}
