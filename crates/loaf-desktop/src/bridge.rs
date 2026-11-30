//! The only code that calls the core. Core's futures need tokio, and GPUI's
//! executor isn't tokio, so the bridge owns a runtime and runs them there.

use alloc::sync::Arc;
use std::io;

use gpui::{App, AppContext as _, Entity, Global, Task};
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::SessionState;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The tokio runtime and the core running on it.
pub struct Bridge {
    /// Kept for its threads; Core's tasks run on it.
    runtime: Runtime,
    /// The core; every command goes through it.
    core: Arc<Core>,
}

impl Global for Bridge {}

/// The core couldn't be started.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    /// The tokio runtime couldn't be built.
    #[error("couldn't start the async runtime: {0}")]
    Runtime(#[source] io::Error),
    /// The Keychain couldn't be opened.
    #[error("couldn't open the keychain: {0}")]
    Keychain(#[from] SecretStoreError),
    /// The core couldn't start.
    #[error(transparent)]
    Core(#[from] StartError),
}

impl Bridge {
    /// Runs `future` on the core's runtime. The returned task resolves with
    /// its output, or `None` if it panicked; dropping the task aborts it.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the sign-in screen, built next, runs its commands here")
    )]
    pub fn run<T, F>(&self, cx: &App, future: F) -> Task<Option<T>>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let mut running = AbortOnDrop(self.runtime.spawn(future));
        cx.background_executor()
            .spawn(async move { (&mut running.0).await.ok() })
    }

    /// The session's state as an entity, updated as the core publishes it.
    pub fn session_model(&self, cx: &mut App) -> Entity<SessionModel> {
        let mut states = self.core.session().state();
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let forward = AbortOnDrop(self.runtime.spawn(async move {
            while let Some(state) = states.next().await {
                if sender.send(state).is_err() {
                    break;
                }
            }
        }));
        let state = self.core.session().state().get();
        cx.new(|cx| {
            let listen = cx.spawn(async move |model, cx| {
                while let Some(state) = receiver.recv().await {
                    let updated = model.update(cx, |model: &mut SessionModel, cx| {
                        model.state = state;
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
            });
            SessionModel {
                state,
                _forward: forward,
                _listen: listen,
            }
        })
    }

    /// Builds the runtime and starts the core on it, returning once the
    /// stored session, if any, is restored.
    ///
    /// # Errors
    ///
    /// [`BridgeError`] when the runtime or the core can't start.
    pub fn start(config: CoreConfig) -> Result<Self, BridgeError> {
        let runtime = Builder::new_multi_thread()
            .enable_all()
            .thread_name("loaf-core")
            .build()
            .map_err(BridgeError::Runtime)?;
        let core = runtime.block_on(Core::start(config))?;
        Ok(Self { runtime, core })
    }

    /// The core, for the commands a view runs through [`Self::run`].
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the sign-in screen, built next, runs its commands here")
    )]
    #[must_use]
    pub const fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

/// The session's latest state, for views to observe.
pub struct SessionModel {
    /// What the core last published.
    state: SessionState,
    /// Forwards the core's states from its runtime.
    _forward: AbortOnDrop<()>,
    /// Applies them to this entity.
    _listen: Task<()>,
}

impl SessionModel {
    /// What the core last published.
    #[must_use]
    pub const fn state(&self) -> &SessionState {
        &self.state
    }
}

/// Aborts a tokio task when dropped.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, Ordering};
    use core::time::Duration;
    use std::thread::sleep;

    use gpui::TestAppContext;
    use loaf_core::session::SessionState;
    use tokio::time::sleep as tokio_sleep;

    use crate::test_support::{Homeserver, Ports, eventually};

    #[gpui::test]
    async fn run_returns_output(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let ports = Ports::new();
        let bridge = ports.bridge();
        let task = cx.update(|cx| bridge.run(cx, async { 7_u8 }));
        assert_eq!(task.await, Some(7_u8));
    }

    #[gpui::test]
    fn dropping_task_aborts(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let ports = Ports::new();
        let bridge = ports.bridge();
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let task = cx.update(|cx| {
            bridge.run(cx, async move {
                tokio_sleep(Duration::from_millis(200)).await;
                flag.store(true, Ordering::SeqCst);
            })
        });
        drop(task);
        // The executor drops a cancelled task's future when it next runs it.
        cx.run_until_parked();
        sleep(Duration::from_millis(400));
        assert!(!finished.load(Ordering::SeqCst));
    }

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
        assert_eq!(cx.read(|cx| model.read(cx).state().clone()), SessionState::SignedOut);

        let session = Arc::clone(bridge.core().session());
        let address = server.address();
        let _signing_in = cx.update(|cx| {
            bridge.run(cx, async move {
                let server = session.discover(&address).await.unwrap();
                server.password_sign_in().unwrap().sign_in("alice", "pw").await.unwrap();
            })
        });
        eventually(cx, |cx| {
            matches!(
                cx.read(|cx| model.read(cx).state().clone()),
                SessionState::SignedIn { user: _, device: _ }
            )
        });

        let session = Arc::clone(bridge.core().session());
        let _signing_out = cx.update(|cx| bridge.run(cx, async move { session.sign_out().await }));
        eventually(cx, |cx| {
            cx.read(|cx| model.read(cx).state().clone()) == SessionState::SignedOut
        });
    }
}
