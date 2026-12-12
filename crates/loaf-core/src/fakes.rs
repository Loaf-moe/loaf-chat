//! In-memory stand-ins for the platform ports, driven by the core's tests.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::mem::take;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, Notify};
use url::Url;

use crate::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use crate::ports::secret_store::{SecretStore, SecretStoreError};

/// A `SecretStore` in memory that fails when a test says so.
#[derive(Default)]
pub struct FakeSecretStore {
    /// What is stored, by key.
    values: Mutex<HashMap<String, String>>,
    /// The key whose next `set` fails.
    fail_next_set_of: Mutex<Option<String>>,
    /// Whether the next `get` fails.
    fail_next_get: Mutex<bool>,
    /// Locked by a test to make every `set` wait.
    holding_sets: AsyncMutex<()>,
    /// Signalled each time a `set` arrives.
    set_arrived: Notify,
}

impl FakeSecretStore {
    /// An empty store that fails nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The next `set` of `key` fails; sets of other keys still succeed.
    pub fn fail_next_set_of(&self, key: &str) {
        *lock(&self.fail_next_set_of) = Some(key.to_owned());
    }

    /// The next `get` fails; later ones succeed.
    pub fn fail_next_get(&self) {
        *lock(&self.fail_next_get) = true;
    }

    /// Every `set` waits until the returned guard is dropped.
    pub async fn hold_sets(&self) -> AsyncMutexGuard<'_, ()> {
        self.holding_sets.lock().await
    }

    /// Resolves once a `set` has arrived, whether or not it is held.
    pub async fn set_arrived(&self) {
        self.set_arrived.notified().await;
    }

    /// The stored values. A poisoned lock only means another test thread
    /// panicked; the map is still sound.
    fn values(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl SecretStore for FakeSecretStore {
    async fn get(&self, key: &str) -> Result<Option<String>, SecretStoreError> {
        if take(&mut *lock(&self.fail_next_get)) {
            return Err(SecretStoreError::Unavailable);
        }
        Ok(self.values().get(key).cloned())
    }

    async fn set(&self, key: &str, value: &str) -> Result<(), SecretStoreError> {
        self.set_arrived.notify_one();
        let _released = self.holding_sets.lock().await;
        let failing_key = {
            let mut failing = lock(&self.fail_next_set_of);
            let matches = failing.as_deref() == Some(key);
            if matches {
                *failing = None;
            }
            matches
        };
        if failing_key {
            return Err(SecretStoreError::Unavailable);
        }
        self.values().insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        self.values().remove(key);
        Ok(())
    }
}

/// Locks `mutex`. A poisoned lock only means another test thread panicked;
/// the data is still sound.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the browser does with one page it is asked to open.
type Step = Box<dyn FnOnce(&Url) -> Result<Url, AuthBrowserError> + Send>;

/// An `AuthBrowser` that answers each `authenticate` with the next step a
/// test scripted.
pub struct ScriptedAuthBrowser {
    /// What `redirect_uri` answers.
    redirect: Url,
    /// The scripted answers, in order.
    steps: Mutex<VecDeque<Step>>,
}

impl ScriptedAuthBrowser {
    /// A browser with nothing scripted, sending the person back to `redirect`.
    #[must_use]
    pub fn new(redirect: Url) -> Arc<Self> {
        Arc::new(Self {
            redirect,
            steps: Mutex::new(VecDeque::new()),
        })
    }

    /// The next `authenticate` resolves with what `step` makes of the page.
    pub fn then<F>(&self, step: F)
    where
        F: FnOnce(&Url) -> Result<Url, AuthBrowserError> + Send + 'static,
    {
        lock(&self.steps).push_back(Box::new(step));
    }
}

#[async_trait]
impl AuthBrowser for ScriptedAuthBrowser {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Ok(self.redirect.clone())
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        let step = lock(&self.steps).pop_front();
        // An unscripted page is a browser the person closed.
        step.map_or(Err(AuthBrowserError::Cancelled), |run| run(&url))
    }
}
