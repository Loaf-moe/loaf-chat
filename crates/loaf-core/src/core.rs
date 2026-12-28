//! The handle a shell holds for the whole app, and the runtime the core runs on.

use alloc::sync::Arc;
use core::future::pending;
use std::io;
use std::panic::resume_unwind;
use std::path::PathBuf;

use tokio::fs::create_dir_all;
use tokio::runtime::{Builder, EnterGuard, Handle, Runtime};
use tokio::task::{JoinError, JoinHandle};

use crate::links::Links;
use crate::ports::auth_browser::AuthBrowser;
use crate::ports::media_engine::MediaEngine;
use crate::ports::secret_store::SecretStore;
use crate::ports::settings_store::SettingsStore;
use crate::ports::web_pages::WebPages;
use crate::session::Session;
use crate::settings::Settings;

/// What the core needs from the shell to start.
pub struct CoreConfig {
    /// The directory the Matrix store lives under, in `data_dir/matrix`.
    pub data_dir: PathBuf,
    /// Shown to the user's other sessions; the shell builds it.
    pub device_name: String,
    pub platform: Platform,
}

/// The platform ports the shell supplies.
pub struct Platform {
    pub secrets: Arc<dyn SecretStore>,
    pub auth_browser: Arc<dyn AuthBrowser>,
    pub media: Arc<dyn MediaEngine>,
    pub settings: Arc<dyn SettingsStore>,
    pub web_pages: Arc<dyn WebPages>,
}

/// Whether the app is on screen, as the shell reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Foreground,
    /// In the background or quitting: the account's call is left, and the
    /// signed-in Matrix store is closed until the app is back in the
    /// foreground. A sign-in that finishes meanwhile closes its store as it
    /// finishes. iOS must report this before it suspends the app, so no file
    /// lock is held while suspended.
    Background,
}

/// The core of the app; a shell starts one and keeps it.
pub struct Core {
    /// Signing in, the session's state and signing out.
    session: Arc<Session>,
    /// The app's own settings.
    settings: Arc<Settings>,
    /// Previews of link-only messages.
    links: Links,
}

/// The core couldn't start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("couldn't start the core's runtime: {0}")]
    Runtime(#[source] io::Error),
    #[error("couldn't create the data directory: {0}")]
    DataDir(#[source] io::Error),
}

impl Core {
    /// Starts the core on a runtime of its own and returns once the stored
    /// session, if any, is restored. Any executor can await it, and every
    /// future the core hands out; none needs a tokio runtime.
    ///
    /// # Errors
    ///
    /// [`StartError::Runtime`] when the runtime's threads can't start;
    /// [`StartError::DataDir`] when `data_dir` can't be created.
    pub async fn start(config: CoreConfig) -> Result<Arc<Self>, StartError> {
        let runtime = Arc::new(CoreRuntime::new().map_err(StartError::Runtime)?);
        let session_runtime = Arc::clone(&runtime);
        let settings_runtime = Arc::clone(&runtime);
        let links_runtime = Arc::clone(&runtime);
        runtime
            .run_to_end(async move {
                create_dir_all(&config.data_dir).await.map_err(StartError::DataDir)?;
                let settings = Arc::new(Settings::load(settings_runtime, Arc::clone(&config.platform.settings)).await);
                let links = Links::new(
                    links_runtime,
                    Arc::clone(&settings),
                    Arc::clone(&config.platform.web_pages),
                );
                let session = Arc::new(Session::new(
                    session_runtime,
                    config.platform,
                    config.device_name,
                    config.data_dir,
                ));
                session.restore_stored_session().await;
                Ok(Arc::new(Self {
                    session,
                    settings,
                    links,
                }))
            })
            .await
    }

    /// The session: its state, and telling it when the app leaves and
    /// returns to the screen.
    #[must_use]
    pub const fn session(&self) -> &Arc<Session> {
        &self.session
    }

    /// The app's own settings, kept apart from any account.
    #[must_use]
    pub const fn settings(&self) -> &Arc<Settings> {
        &self.settings
    }

    /// Previews of link-only messages.
    #[must_use]
    pub const fn links(&self) -> &Links {
        &self.links
    }
}

/// The tokio runtime the core's work runs on, so a shell's executor never
/// needs one.
pub(crate) struct CoreRuntime {
    /// Spawns onto the runtime and enters it.
    handle: Handle,
    /// The runtime itself, taken only by `drop`, which stops it.
    runtime: Option<Runtime>,
}

impl CoreRuntime {
    /// A multi-threaded runtime with its I/O and timers on.
    fn new() -> io::Result<Self> {
        let runtime = Builder::new_multi_thread()
            .thread_name("loaf-core")
            .enable_all()
            .build()?;
        Ok(Self {
            handle: runtime.handle().clone(),
            runtime: Some(runtime),
        })
    }

    /// Runs `work` as a task of its own, so it goes to the end even if the
    /// caller stops waiting.
    pub(crate) fn spawn<T>(&self, work: impl Future<Output = T> + Send + 'static) -> JoinHandle<T>
    where
        T: Send + 'static,
    {
        self.handle.spawn(work)
    }

    /// Runs `work` on the runtime and waits for it from any executor.
    /// Dropping the returned future stops `work` at its next await. A panic
    /// in `work` carries on in the caller.
    pub(crate) async fn run<T>(&self, work: impl Future<Output = T> + Send + 'static) -> T
    where
        T: Send + 'static,
    {
        let mut task = AbortOnDrop(self.spawn(work));
        wait_for_task(&mut task.0).await
    }

    /// Runs `work` on the runtime and waits for it from any executor; `work`
    /// goes to the end even if the caller stops waiting. A panic in `work`
    /// carries on in the caller.
    pub(crate) async fn run_to_end<T>(&self, work: impl Future<Output = T> + Send + 'static) -> T
    where
        T: Send + 'static,
    {
        wait_for_task(self.spawn(work)).await
    }

    /// Makes this runtime current on the calling thread until the guard is
    /// dropped, for code that needs a tokio context outside a task.
    pub(crate) fn enter(&self) -> EnterGuard<'_> {
        self.handle.enter()
    }
}

/// Aborts its task when dropped: the caller stopped waiting for it.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Waits for `task` and returns its value, or carries its panic on. A task
/// is cancelled only when the runtime stops, which is when the last holder
/// of the core lets go of it; there is then no value to return, so a caller
/// still waiting keeps waiting.
async fn wait_for_task<T>(task: impl Future<Output = Result<T, JoinError>>) -> T {
    match task.await {
        Ok(value) => value,
        Err(error) => match error.try_into_panic() {
            Ok(payload) => resume_unwind(payload),
            Err(_cancelled) => pending().await,
        },
    }
}

impl Drop for CoreRuntime {
    /// Stops the runtime without waiting for its tasks, so the core can be
    /// dropped on any thread, its own and async ones included.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
