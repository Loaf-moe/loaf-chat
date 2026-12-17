//! In-memory stand-ins for the platform ports, driven by the core's tests.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::pending;
use core::sync::atomic::{AtomicUsize, Ordering};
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
    /// The error the next `get` fails with; `None` when it reads.
    next_get_error: Mutex<Option<SecretStoreError>>,
    /// Locked by a test to make every `set` wait.
    holding_sets: AsyncMutex<()>,
    /// Signalled each time a `set` arrives.
    set_arrived: Notify,
    /// Signalled each time a `set` fails.
    set_failed: Notify,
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

    /// The next `get` fails with [`SecretStoreError::Unavailable`]; later
    /// ones succeed.
    pub fn fail_next_get(&self) {
        self.fail_next_get_with(SecretStoreError::Unavailable);
    }

    /// The next `get` fails with `error`; later ones succeed.
    pub fn fail_next_get_with(&self, error: SecretStoreError) {
        *lock(&self.next_get_error) = Some(error);
    }

    /// Every `set` waits until the returned guard is dropped.
    pub async fn hold_sets(&self) -> AsyncMutexGuard<'_, ()> {
        self.holding_sets.lock().await
    }

    /// Resolves once a `set` has arrived, whether or not it is held.
    pub async fn wait_for_set(&self) {
        self.set_arrived.notified().await;
    }

    /// Resolves once a `set` has failed.
    pub async fn wait_for_failed_set(&self) {
        self.set_failed.notified().await;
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
        let next_error = lock(&self.next_get_error).take();
        if let Some(error) = next_error {
            return Err(error);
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
            self.set_failed.notify_one();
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

/// What a page comes back as, made from the page.
type Answer = Box<dyn FnOnce(&Url) -> Result<Url, AuthBrowserError> + Send>;

/// What the browser does with one page it is asked to open.
enum Step {
    /// Comes back at once with what the closure makes of the page.
    Answer(Answer),
    /// Never comes back, as a page the person leaves open.
    Hold,
}

/// Counts a drop of the held page it lives in.
struct CountDrop(Arc<AtomicUsize>);

impl Drop for CountDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// An `AuthBrowser` that answers each `authenticate` with the next step a
/// test scripted.
pub struct ScriptedAuthBrowser {
    /// What `redirect_uri` answers.
    redirect: Url,
    /// The scripted answers, in order.
    steps: Mutex<VecDeque<Step>>,
    /// How many pages were opened.
    opened: AtomicUsize,
    /// How many held pages were given up on.
    dropped: Arc<AtomicUsize>,
}

impl ScriptedAuthBrowser {
    /// A browser with nothing scripted, sending the person back to `redirect`.
    #[must_use]
    pub fn new(redirect: Url) -> Arc<Self> {
        Arc::new(Self {
            redirect,
            steps: Mutex::new(VecDeque::new()),
            opened: AtomicUsize::new(0),
            dropped: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// The next `authenticate` resolves with what `step` makes of the page.
    pub fn answer_next<F>(&self, step: F)
    where
        F: FnOnce(&Url) -> Result<Url, AuthBrowserError> + Send + 'static,
    {
        lock(&self.steps).push_back(Step::Answer(Box::new(step)));
    }

    /// The next `authenticate` never resolves; giving up on it counts in
    /// [`Self::pages_dropped`].
    pub fn hold(&self) {
        lock(&self.steps).push_back(Step::Hold);
    }

    /// How many pages were opened.
    #[must_use]
    pub fn pages_opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }

    /// How many held pages the caller stopped waiting for.
    #[must_use]
    pub fn pages_dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl AuthBrowser for ScriptedAuthBrowser {
    async fn redirect_uri(&self) -> Result<Url, AuthBrowserError> {
        Ok(self.redirect.clone())
    }

    async fn authenticate(&self, url: Url) -> Result<Url, AuthBrowserError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let step = lock(&self.steps).pop_front();
        match step {
            Some(Step::Answer(run)) => run(&url),
            Some(Step::Hold) => {
                let _count = CountDrop(Arc::clone(&self.dropped));
                pending().await
            }
            // An unscripted page is a browser the person closed.
            None => Err(AuthBrowserError::Cancelled),
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[tokio::test]
    async fn the_next_get_fails_with_the_error_given_then_reads_again() {
        let store = FakeSecretStore::new();
        store.set("session", "stored").await.unwrap();
        let error = SecretStoreError::Other {
            message: "keychain daemon crashed".into(),
        };
        store.fail_next_get_with(error.clone());

        assert_eq!(store.get("session").await, Err(error));
        assert_eq!(store.get("session").await, Ok(Some("stored".into())));
    }

    #[tokio::test]
    async fn fail_next_get_fails_as_unavailable() {
        let store = FakeSecretStore::new();
        store.fail_next_get();

        assert_eq!(store.get("session").await, Err(SecretStoreError::Unavailable));
        assert_eq!(store.get("session").await, Ok(None));
    }
}
