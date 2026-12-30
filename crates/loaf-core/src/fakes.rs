//! In-memory stand-ins for the platform ports, driven by the core's tests.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::future::pending;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, Notify, watch};
use url::Url;

use crate::calls::{
    AudioDevices, AudioDevicesError, CameraChoice, Cameras, DeviceChoice, MicrophoneProcessing, PlayedVolume,
    ScreenSharing, ShareQuality, Unshareable, Volume,
};
use crate::ports::auth_browser::{AuthBrowser, AuthBrowserError};
use crate::ports::media_engine::{
    CameraUnsent, DeviceNotUsed, MediaConnection, MediaEncryption, MediaEngine, MediaError, MediaEvent,
    MicrophoneError, ShareUnsent,
};
use crate::ports::secret_store::{SecretStore, SecretStoreError};
use crate::ports::settings_store::{SettingsStore, SettingsStoreError};
use crate::ports::web_pages::{Page, WebPageError, WebPages};
use crate::settings::AppSettings;

/// `WebPages` in memory: serves what a test puts up, and counts fetches.
#[derive(Default)]
pub struct FakeWebPages {
    /// The pages up, by link.
    pages: Mutex<HashMap<Url, Result<Page, WebPageError>>>,
    /// The images up, by link.
    images: Mutex<HashMap<Url, Result<Vec<u8>, WebPageError>>>,
    /// The pages and images that answer only once released, by link.
    held: Mutex<HashMap<Url, watch::Receiver<bool>>>,
    /// How many pages and images were fetched.
    fetches: AtomicUsize,
}

/// A page or image held by [`FakeWebPages::hold`]: its fetch answers once
/// this is released or dropped.
pub struct HeldFetch(watch::Sender<bool>);

impl HeldFetch {
    /// Lets the fetch answer.
    pub fn release(&self) {
        self.0.send_replace(true);
    }
}

impl FakeWebPages {
    /// No pages up.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `url` answers with `html`.
    pub fn put_page(&self, url: &Url, html: &str) {
        let page = Page {
            url: url.clone(),
            html: html.to_owned(),
        };
        lock(&self.pages).insert(url.clone(), Ok(page));
    }

    /// `url` answers with the image `bytes`.
    pub fn put_image(&self, url: &Url, bytes: &[u8]) {
        lock(&self.images).insert(url.clone(), Ok(bytes.to_vec()));
    }

    /// Fetching the page or image at `url` fails with `error`.
    pub fn fail(&self, url: &Url, error: WebPageError) {
        lock(&self.pages).insert(url.clone(), Err(error.clone()));
        lock(&self.images).insert(url.clone(), Err(error));
    }

    /// Fetching the page or image at `url` answers only once the returned
    /// hold is released.
    #[must_use]
    pub fn hold(&self, url: &Url) -> HeldFetch {
        let (release, released) = watch::channel(false);
        lock(&self.held).insert(url.clone(), released);
        HeldFetch(release)
    }

    /// How many pages and images were fetched.
    pub fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }

    /// What `url` answers in `up`, once released if held; a host nobody put
    /// up can't be reached.
    async fn answer<T>(&self, up: &Mutex<HashMap<Url, Result<T, WebPageError>>>, url: &Url) -> Result<T, WebPageError>
    where
        T: Clone,
    {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let held = lock(&self.held).get(url).cloned();
        if let Some(mut held) = held {
            // A hold dropped unreleased lets the fetch answer too.
            drop(held.wait_for(|released| *released).await);
        }
        lock(up).get(url).cloned().unwrap_or_else(|| {
            Err(WebPageError::CouldntReach {
                host: url.host_str().unwrap_or_default().to_owned(),
            })
        })
    }
}

#[async_trait]
impl WebPages for FakeWebPages {
    async fn page(&self, url: &Url) -> Result<Page, WebPageError> {
        self.answer(&self.pages, url).await
    }

    async fn image(&self, url: &Url) -> Result<Vec<u8>, WebPageError> {
        self.answer(&self.images, url).await
    }
}

/// A `SettingsStore` in memory that fails when a test says so.
#[derive(Default)]
pub struct FakeSettingsStore {
    /// What is kept; `None` until something is written.
    kept: Mutex<Option<AppSettings>>,
    /// The error the next `read` fails with; `None` when it reads.
    next_read_error: Mutex<Option<SettingsStoreError>>,
    /// The error the next `write` fails with; `None` when it keeps.
    next_write_error: Mutex<Option<SettingsStoreError>>,
}

impl FakeSettingsStore {
    /// An empty store that fails nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The next `read` fails with `error`; later ones read.
    pub fn fail_next_read_with(&self, error: SettingsStoreError) {
        *lock(&self.next_read_error) = Some(error);
    }

    /// The next `write` fails with `error` and keeps nothing; later ones keep.
    pub fn fail_next_write_with(&self, error: SettingsStoreError) {
        *lock(&self.next_write_error) = Some(error);
    }
}

#[async_trait]
impl SettingsStore for FakeSettingsStore {
    async fn read(&self) -> Result<Option<AppSettings>, SettingsStoreError> {
        if let Some(error) = lock(&self.next_read_error).take() {
            return Err(error);
        }
        Ok(lock(&self.kept).clone())
    }

    async fn write(&self, settings: &AppSettings) -> Result<(), SettingsStoreError> {
        if let Some(error) = lock(&self.next_write_error).take() {
            return Err(error);
        }
        *lock(&self.kept) = Some(settings.clone());
        Ok(())
    }
}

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

    /// The next `get` fails with [`SecretStoreError::Locked`], as a store
    /// still locked at launch does; later ones succeed.
    pub fn fail_next_get(&self) {
        self.fail_next_get_with(SecretStoreError::Locked);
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
            return Err(SecretStoreError::Locked);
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

/// A `MediaEngine` that connects to nothing and does what a test says.
pub struct FakeMediaEngine {
    /// The hosts whose connects fail, and with what.
    failing: Mutex<Vec<(String, MediaError)>>,
    /// Every connection made, oldest first.
    made: Mutex<Vec<Arc<MadeConnection>>>,
    /// Connects to a URL containing this wait; `None` when none do.
    held: watch::Sender<Option<String>>,
    /// Signalled each time a connect arrives, held or not.
    connect_arrived: Notify,
    /// The machine's audio, as every connection sees it.
    audio: Arc<Mutex<FakeAudio>>,
    /// The machine's cameras, as every connection sees them.
    camera: Arc<Mutex<FakeCamera>>,
    /// The machine's screen sharing, as every connection sees it.
    share: Arc<Mutex<FakeShare>>,
}

/// The machine's screen sharing as a test set it and as the core left it.
#[derive(Default)]
struct FakeShare {
    /// Why the machine's screen can't be shared; `None` while it can.
    unshareable: Option<Unshareable>,
    /// Why starting a share fails; `None` while it works.
    refusal: Option<ShareUnsent>,
    /// Whether a start is left unanswered, for a test to answer.
    holds_answers: bool,
    /// How a share was last told to be sent.
    quality: ShareQuality,
}

/// What the core told a connection to do with the screen share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareCall {
    /// To ask what to share and start it.
    Start,
    /// To ask again what to share.
    PickAgain,
    /// To pause it.
    Pause,
    /// To resume it.
    Resume,
    /// To stop it.
    Stop,
}

/// The machine's cameras as a test set them and as the core left them.
#[derive(Default)]
struct FakeCamera {
    /// The cameras the machine has.
    cameras: Cameras,
    /// Why starting the camera fails; `None` while it works.
    refusal: Option<CameraUnsent>,
    /// Whether a start is left unanswered, for a test to answer.
    holds_answers: bool,
    /// The camera chosen last.
    chosen: CameraChoice,
}

/// What the core told a connection to do with the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraCall {
    /// To start it.
    Start,
    /// To stop it.
    Stop,
}

/// The machine's audio as a test set it and as the core left it.
#[derive(Default)]
struct FakeAudio {
    /// The devices the machine has.
    devices: AudioDevices,
    /// Why the devices can't be read; `None` while they can.
    devices_failure: Option<AudioDevicesError>,
    /// Why no device can be moved to; `None` while each can.
    choice_failure: Option<DeviceNotUsed>,
    /// Why publishing the microphone fails; `None` while it works.
    microphone_refusal: Option<MicrophoneError>,
    /// The microphone volume set last.
    microphone_volume: Volume,
    /// The microphone processing set last.
    microphone_processing: MicrophoneProcessing,
    /// The input chosen last.
    input: DeviceChoice,
    /// The output chosen last.
    output: DeviceChoice,
}

/// A connection the fake engine made, as it stands.
struct MadeConnection {
    /// The backend's URL.
    url: String,
    /// The token it was made with.
    token: String,
    /// How its media is encrypted.
    encryption: MediaEncryption,
    /// The keys set on it: identity, index, key.
    keys: Mutex<Vec<(String, u8, Vec<u8>)>>,
    /// Whether the microphone was muted at each publish, oldest first.
    published: Mutex<Vec<bool>>,
    /// Whether the published microphone is muted; `None` before a publish.
    muted: Mutex<Option<bool>>,
    /// The volume set last for each identity.
    volumes: Mutex<Vec<(String, PlayedVolume)>>,
    /// The volume set last for each identity's screen share.
    share_volumes: Mutex<Vec<(String, PlayedVolume)>>,
    /// What it was told to do with the camera, oldest first.
    camera_calls: Mutex<Vec<CameraCall>>,
    /// What it was told to do with the screen share, oldest first.
    share_calls: Mutex<Vec<ShareCall>>,
    /// The machine's screen sharing.
    share: Arc<Mutex<FakeShare>>,
    /// The machine's audio.
    audio: Arc<Mutex<FakeAudio>>,
    /// The machine's cameras.
    camera: Arc<Mutex<FakeCamera>>,
    /// Whether it has been told to disconnect.
    disconnected: AtomicBool,
    /// Whether disconnecting it never finishes.
    hangs: AtomicBool,
    /// Feeds the connection its events; `None` once they are over.
    events: Mutex<Option<UnboundedSender<MediaEvent>>>,
}

/// A connection the fake engine made, as a test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeConnection {
    /// The backend's URL.
    pub url: String,
    /// The token it was made with.
    pub token: String,
    /// How its media is encrypted.
    pub encryption: MediaEncryption,
    /// The keys set on it: identity, index, key.
    pub keys: Vec<(String, u8, Vec<u8>)>,
    /// Whether the microphone was muted at each publish, oldest first.
    pub published: Vec<bool>,
    /// Whether the published microphone is muted; `None` before a publish.
    pub muted: Option<bool>,
    /// The volume set last for each identity.
    pub volumes: Vec<(String, PlayedVolume)>,
    /// The volume set last for each identity's screen share.
    pub share_volumes: Vec<(String, PlayedVolume)>,
    /// What it was told to do with the camera, oldest first.
    pub camera_calls: Vec<CameraCall>,
    /// What it was told to do with the screen share, oldest first.
    pub share_calls: Vec<ShareCall>,
    /// Whether it has been told to disconnect.
    pub disconnected: bool,
}

impl FakeMediaEngine {
    /// An engine whose every connect succeeds at once.
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            failing: Mutex::new(Vec::new()),
            made: Mutex::new(Vec::new()),
            held: watch::Sender::new(None),
            connect_arrived: Notify::new(),
            audio: Arc::default(),
            camera: Arc::default(),
            share: Arc::default(),
        })
    }

    /// The machine has `cameras` from here on.
    pub fn set_cameras(&self, cameras: Cameras) {
        lock(&self.camera).cameras = cameras;
    }

    /// Starting a screen share fails with `error` from here on.
    pub fn refuse_share(&self, error: impl Into<ShareUnsent>) {
        lock(&self.share).refusal = Some(error.into());
    }

    /// Starting a screen share works from here on.
    pub fn allow_share(&self) {
        lock(&self.share).refusal = None;
    }

    /// A share that is started gets no answer from here on: a test gives
    /// the connection's answer itself.
    pub fn hold_share_answers(&self) {
        lock(&self.share).holds_answers = true;
    }

    /// The machine's screen can't be shared from here on, for `why`.
    pub fn forbid_screen_sharing(&self, why: Unshareable) {
        lock(&self.share).unshareable = Some(why);
    }

    /// How the core last said a share is sent.
    #[must_use]
    pub fn share_quality(&self) -> ShareQuality {
        lock(&self.share).quality
    }

    /// Starting the camera fails with `error` from here on.
    pub fn refuse_camera(&self, error: impl Into<CameraUnsent>) {
        lock(&self.camera).refusal = Some(error.into());
    }

    /// Starting the camera works from here on.
    pub fn allow_camera(&self) {
        lock(&self.camera).refusal = None;
    }

    /// A camera that is started gets no answer from here on: a test gives
    /// it with [`Self::emit`].
    pub fn hold_camera_answers(&self) {
        lock(&self.camera).holds_answers = true;
    }

    /// The camera the core chose last; the system default before it chose
    /// one.
    #[must_use]
    pub fn chosen_camera(&self) -> CameraChoice {
        lock(&self.camera).chosen.clone()
    }

    /// The machine has `devices` from here on.
    pub fn set_devices(&self, devices: AudioDevices) {
        lock(&self.audio).devices = devices;
    }

    /// Reading the machine's devices fails with `error` from here on.
    pub fn fail_devices(&self, error: AudioDevicesError) {
        lock(&self.audio).devices_failure = Some(error);
    }

    /// Moving to any device fails with `error` from here on.
    pub fn fail_choices(&self, error: DeviceNotUsed) {
        lock(&self.audio).choice_failure = Some(error);
    }

    /// Publishing the microphone fails with `error` from here on.
    pub fn refuse_microphone(&self, error: MicrophoneError) {
        lock(&self.audio).microphone_refusal = Some(error);
    }

    /// Publishing the microphone works from here on.
    pub fn allow_microphone(&self) {
        lock(&self.audio).microphone_refusal = None;
    }

    /// The microphone volume the core set last; full before it set one.
    #[must_use]
    pub fn microphone_volume(&self) -> Volume {
        lock(&self.audio).microphone_volume
    }

    /// The microphone processing the core set last; every process on
    /// before it set any.
    #[must_use]
    pub fn microphone_processing(&self) -> MicrophoneProcessing {
        lock(&self.audio).microphone_processing
    }

    /// The input and the output the core chose last; the system default
    /// before it chose one.
    #[must_use]
    pub fn chosen(&self) -> (DeviceChoice, DeviceChoice) {
        let audio = lock(&self.audio);
        (audio.input.clone(), audio.output.clone())
    }

    /// Every connect to a URL containing `host` fails with `error` from
    /// here on.
    pub fn fail_connects_to(&self, host: &str, error: MediaError) {
        lock(&self.failing).push((host.to_owned(), error));
    }

    /// The latest connection to a URL containing `host` reports `event`
    /// next.
    ///
    /// # Panics
    ///
    /// No connection to `host` was made yet: the event would be lost.
    #[expect(clippy::panic, reason = "a test that emits too early fails where it does so")]
    pub fn emit(&self, host: &str, event: MediaEvent) {
        let made = lock(&self.made);
        let Some(connection) = made.iter().rev().find(|made| made.url.contains(host)) else {
            panic!("no connection to {host} was made yet");
        };
        // Nothing is sent once a test has cut the events.
        drop(lock(&connection.events).as_ref().map(|events| events.send(event)));
    }

    /// The events of every connection made so far to a URL containing
    /// `host` are over, with no [`MediaEvent::Ended`] to say why.
    pub fn cut_events_from(&self, host: &str) {
        for connection in lock(&self.made).iter().filter(|made| made.url.contains(host)) {
            *lock(&connection.events) = None;
        }
    }

    /// Every connect waits until [`Self::release_connects`].
    pub fn hold_connects(&self) {
        // Every URL contains it.
        self.hold_connects_to("");
    }

    /// Every connect to a URL containing `host`, and no other, waits until
    /// [`Self::release_connects`].
    pub fn hold_connects_to(&self, host: &str) {
        self.held.send_replace(Some(host.to_owned()));
    }

    /// Lets the held connects, and every later one, through.
    pub fn release_connects(&self) {
        self.held.send_replace(None);
    }

    /// Disconnecting any connection made so far to a URL containing `host`
    /// starts and never finishes.
    pub fn hang_disconnects_from(&self, host: &str) {
        for connection in lock(&self.made).iter().filter(|made| made.url.contains(host)) {
            connection.hangs.store(true, Ordering::SeqCst);
        }
    }

    /// Resolves once a connect has arrived, whether or not it is held.
    pub async fn wait_for_connect(&self) {
        self.connect_arrived.notified().await;
    }

    /// Every connection made, oldest first, as it stands now.
    #[must_use]
    pub fn connections(&self) -> Vec<FakeConnection> {
        lock(&self.made)
            .iter()
            .map(|made| FakeConnection {
                url: made.url.clone(),
                token: made.token.clone(),
                encryption: made.encryption,
                keys: lock(&made.keys).clone(),
                published: lock(&made.published).clone(),
                muted: *lock(&made.muted),
                volumes: lock(&made.volumes).clone(),
                share_volumes: lock(&made.share_volumes).clone(),
                camera_calls: lock(&made.camera_calls).clone(),
                share_calls: lock(&made.share_calls).clone(),
                disconnected: made.disconnected.load(Ordering::SeqCst),
            })
            .collect()
    }
}

#[async_trait]
impl MediaEngine for FakeMediaEngine {
    async fn connect(
        &self,
        url: &str,
        token: &str,
        encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError> {
        self.connect_arrived.notify_one();
        let mut held = self.held.subscribe();
        // The sender lives as long as the engine, so the wait can't fail.
        drop(
            held.wait_for(|held| held.as_ref().is_none_or(|host| !url.contains(host.as_str())))
                .await,
        );
        let failure = lock(&self.failing)
            .iter()
            .find(|(host, _)| url.contains(host.as_str()))
            .map(|(_, error)| error.clone());
        if let Some(error) = failure {
            return Err(error);
        }
        let (events, receiver) = unbounded_channel();
        let made = Arc::new(MadeConnection {
            url: url.to_owned(),
            token: token.to_owned(),
            encryption,
            keys: Mutex::new(Vec::new()),
            published: Mutex::new(Vec::new()),
            muted: Mutex::new(None),
            volumes: Mutex::new(Vec::new()),
            share_volumes: Mutex::new(Vec::new()),
            camera_calls: Mutex::new(Vec::new()),
            share_calls: Mutex::new(Vec::new()),
            share: Arc::clone(&self.share),
            audio: Arc::clone(&self.audio),
            camera: Arc::clone(&self.camera),
            disconnected: AtomicBool::new(false),
            hangs: AtomicBool::new(false),
            events: Mutex::new(Some(events)),
        });
        lock(&self.made).push(Arc::clone(&made));
        Ok(Box::new(FakeMediaConnection { made, events: receiver }))
    }

    fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        let audio = lock(&self.audio);
        audio
            .devices_failure
            .clone()
            .map_or_else(|| Ok(audio.devices.clone()), Err)
    }

    fn choose_input(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        let mut audio = lock(&self.audio);
        if let Some(error) = audio.choice_failure.clone() {
            return Err(error);
        }
        audio.input = choice.clone();
        Ok(())
    }

    fn choose_output(&self, choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        let mut audio = lock(&self.audio);
        if let Some(error) = audio.choice_failure.clone() {
            return Err(error);
        }
        audio.output = choice.clone();
        Ok(())
    }

    fn set_microphone_volume(&self, volume: Volume) {
        lock(&self.audio).microphone_volume = volume;
    }

    fn set_microphone_processing(&self, processing: MicrophoneProcessing) {
        lock(&self.audio).microphone_processing = processing;
    }

    fn cameras(&self) -> Cameras {
        lock(&self.camera).cameras.clone()
    }

    fn choose_camera(&self, choice: &CameraChoice) {
        lock(&self.camera).chosen = choice.clone();
    }

    fn screen_sharing(&self) -> ScreenSharing {
        lock(&self.share)
            .unshareable
            .clone()
            .map_or(ScreenSharing::Available, ScreenSharing::Unavailable)
    }

    fn set_share_quality(&self, quality: ShareQuality) {
        lock(&self.share).quality = quality;
    }
}

/// The fake engine's connection, as the core holds it.
struct FakeMediaConnection {
    /// What tests read.
    made: Arc<MadeConnection>,
    /// The events a test emits.
    events: UnboundedReceiver<MediaEvent>,
}

#[async_trait]
impl MediaConnection for FakeMediaConnection {
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>) {
        lock(&self.made.keys).push((identity.to_owned(), index, key));
    }

    fn publish_microphone(&mut self, muted: bool) {
        let refusal = lock(&self.made.audio).microphone_refusal.clone();
        let outcome = if let Some(error) = refusal {
            MediaEvent::MicrophoneNotSent(error)
        } else {
            lock(&self.made.published).push(muted);
            *lock(&self.made.muted) = Some(muted);
            MediaEvent::MicrophoneSent
        };
        // The connection holds the receiver, so a send can't fail; nothing
        // is sent once a test has cut the events.
        drop(lock(&self.made.events).as_ref().map(|events| events.send(outcome)));
    }

    fn set_muted(&self, muted: bool) {
        let mut state = lock(&self.made.muted);
        if state.is_some() {
            *state = Some(muted);
        }
    }

    fn set_volume(&self, identity: &str, volume: PlayedVolume) {
        let mut volumes = lock(&self.made.volumes);
        volumes.retain(|(known, _)| known != identity);
        volumes.push((identity.to_owned(), volume));
    }

    fn start_camera(&mut self) {
        lock(&self.made.camera_calls).push(CameraCall::Start);
        let (refusal, holds_answers) = {
            let camera = lock(&self.made.camera);
            (camera.refusal.clone(), camera.holds_answers)
        };
        if !holds_answers {
            let outcome = refusal.map_or(MediaEvent::CameraSent, MediaEvent::CameraNotSent);
            // Nothing is sent once a test has cut the events.
            drop(lock(&self.made.events).as_ref().map(|events| events.send(outcome)));
        }
    }

    fn stop_camera(&mut self) {
        lock(&self.made.camera_calls).push(CameraCall::Stop);
    }

    fn start_share(&mut self) {
        lock(&self.made.share_calls).push(ShareCall::Start);
        let (refusal, holds_answers) = {
            let share = lock(&self.made.share);
            (share.refusal.clone(), share.holds_answers)
        };
        if !holds_answers {
            let outcome = refusal.map_or(MediaEvent::ShareSent, MediaEvent::ShareNotSent);
            // Nothing is sent once a test has cut the events.
            drop(lock(&self.made.events).as_ref().map(|events| events.send(outcome)));
        }
    }

    fn pick_share_again(&mut self) {
        lock(&self.made.share_calls).push(ShareCall::PickAgain);
    }

    fn stop_share(&mut self) {
        lock(&self.made.share_calls).push(ShareCall::Stop);
    }

    fn set_share_paused(&mut self, paused: bool) {
        lock(&self.made.share_calls).push(if paused { ShareCall::Pause } else { ShareCall::Resume });
    }

    fn set_share_volume(&self, identity: &str, volume: PlayedVolume) {
        let mut volumes = lock(&self.made.share_volumes);
        volumes.retain(|(known, _)| known != identity);
        volumes.push((identity.to_owned(), volume));
    }

    async fn next_event(&mut self) -> Option<MediaEvent> {
        self.events.recv().await
    }

    async fn disconnect(self: Box<Self>) {
        self.made.disconnected.store(true, Ordering::SeqCst);
        if self.made.hangs.load(Ordering::SeqCst) {
            pending::<()>().await;
        }
    }
}
