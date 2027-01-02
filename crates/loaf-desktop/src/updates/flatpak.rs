//! Updates for a Flatpak: the Flatpak portal says when a newer commit of the
//! app exists, installs it, and starts the new one.

use alloc::sync::Arc;
use core::fmt;

use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;
use gpui::{BackgroundExecutor, Task};
use gpui_updater::{Asset, DriverEvent, DriverEvents, ErrorKind, Release, UpdateDriver, UpdateError};
use semver::Version;

#[cfg(target_os = "linux")]
pub mod portal;

/// The commits of the app the Flatpak portal reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commits {
    /// The commit this process runs.
    pub running: String,
    /// The commit installed on this machine.
    pub local: String,
    /// The newest commit the remote has.
    pub remote: String,
}

/// A step of the portal installing an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStep {
    /// It is this far, from 0 to 100.
    Running {
        /// The share done, in hundredths.
        percent: u32,
    },
    /// The update is installed.
    Done,
    /// The system does not let the app install its own updates.
    Refused,
    /// The install failed.
    Failed(PortalFailure),
}

/// The errors the portal gives when the system does not let the app install
/// its own update: the new version asks for more permissions, the desktop
/// has nothing that draws Flatpak's "Update loaf?" dialog, the person said
/// no, or the desktop service Flatpak asked to draw the dialog can't.
const REFUSALS: [&str; 3] = [
    "org.freedesktop.DBus.Error.NotSupported",
    "org.freedesktop.DBus.Error.AccessDenied",
    "org.freedesktop.DBus.Error.ServiceUnknown",
];

impl InstallStep {
    /// The step for an install the portal ended with the error `name` and
    /// its `message`.
    #[must_use]
    pub fn from_portal_error(name: &str, message: &str) -> Self {
        if REFUSALS.contains(&name) {
            Self::Refused
        } else {
            Self::Failed(PortalFailure::new(PortalCall::Update, &format!("{name}: {message}")))
        }
    }
}

/// A method of the Flatpak portal the app calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalCall {
    /// `Update`, on the app's update monitor: installs the newest commit.
    Update,
    /// `Spawn`: starts the installed commit of the app.
    Spawn,
}

impl fmt::Display for PortalCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match *self {
            Self::Update => "Update",
            Self::Spawn => "Spawn",
        })
    }
}

/// A call to the Flatpak portal that failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{call}: {text}")]
pub struct PortalFailure {
    /// The portal's method that failed.
    pub call: PortalCall,
    /// The error, as the portal gave it.
    pub text: String,
}

impl PortalFailure {
    /// `call` failed with `error`.
    pub fn new(call: PortalCall, error: &impl ToString) -> Self {
        Self {
            call,
            text: error.to_string(),
        }
    }
}

impl From<PortalFailure> for UpdateError {
    fn from(failure: PortalFailure) -> Self {
        Self::new(ErrorKind::Install, failure.to_string())
    }
}

/// The Flatpak portal's part in updates.
pub trait UpdatePortal: Send + Sync + 'static {
    /// The app's commits, each time the portal reports them.
    fn commits(&self) -> BoxStream<'static, Commits>;
    /// Installs the newest commit, a step at a time. The stream ends after
    /// [`InstallStep::Done`], [`InstallStep::Refused`] or
    /// [`InstallStep::Failed`].
    fn install(&self) -> BoxStream<'static, InstallStep>;
    /// Starts the installed commit of the app.
    fn relaunch(&self) -> BoxFuture<'static, Result<(), PortalFailure>>;
}

/// The environment variable the portal sets on the app it starts after an
/// update, while the app it replaces is still quitting.
#[cfg(target_os = "linux")]
pub const RELAUNCHED: &str = "LOAF_RELAUNCHED";

/// Reads the newest release's version, which the portal's commits do not
/// carry.
type ReadVersion = Arc<dyn Fn() -> BoxFuture<'static, Option<Version>> + Send + Sync>;

/// Updates a Flatpak through its portal. The portal keeps its own schedule,
/// and the driver installs each update as soon as the portal reports it.
pub struct FlatpakDriver {
    /// The portal.
    portal: Arc<dyn UpdatePortal>,
    /// Reads the newest release's version from the feed.
    read_version: ReadVersion,
    /// Runs once the portal has started the new app, for this one to quit.
    quit: Arc<dyn Fn() + Send + Sync>,
    /// Runs the driver's waiting.
    executor: BackgroundExecutor,
    /// Where the driver reports, once started.
    events: Option<DriverEvents>,
    /// Follows the portal's signals.
    following: Option<Task<()>>,
    /// The relaunch in progress.
    relaunching: Option<Task<()>>,
}

impl FlatpakDriver {
    /// A driver over `portal`. `read_version` gives the newest release's
    /// version, and `quit` runs once the portal has started the new app.
    pub fn new(
        portal: impl UpdatePortal,
        read_version: impl Fn() -> BoxFuture<'static, Option<Version>> + Send + Sync + 'static,
        quit: impl Fn() + Send + Sync + 'static,
        executor: BackgroundExecutor,
    ) -> Self {
        Self {
            portal: Arc::new(portal),
            read_version: Arc::new(read_version),
            quit: Arc::new(quit),
            executor,
            events: None,
            following: None,
            relaunching: None,
        }
    }
}

impl UpdateDriver for FlatpakDriver {
    fn start(&mut self, events: DriverEvents) {
        let follower = Follower {
            portal: Arc::clone(&self.portal),
            read_version: Arc::clone(&self.read_version),
            events: events.clone(),
            asked: None,
        };
        self.following = Some(self.executor.spawn(follower.follow()));
        self.events = Some(events);
    }

    fn check(&mut self) {}

    fn install(&mut self) {}

    fn relaunch(&mut self) {
        let Some(events) = self.events.clone() else {
            return;
        };
        let relaunch = self.portal.relaunch();
        let quit = Arc::clone(&self.quit);
        self.relaunching = Some(self.executor.spawn(async move {
            match relaunch.await {
                Ok(()) => quit(),
                Err(failure) => events.emit(DriverEvent::Failed(failure.into())),
            }
        }));
    }

    /// Nothing: the portal's install, once asked for, cannot be stopped.
    fn cancel(&mut self) {}
}

/// Follows the portal's signals and installs what they report.
struct Follower {
    /// The portal.
    portal: Arc<dyn UpdatePortal>,
    /// Reads the newest release's version from the feed.
    read_version: ReadVersion,
    /// Where it reports.
    events: DriverEvents,
    /// What became of the last remote commit the portal was asked to
    /// install, which a later signal for the same commit does not ask for
    /// again.
    asked: Option<Asked>,
}

/// How an install the portal was asked for ended.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    /// This remote commit is installed.
    Installed(String),
    /// The system refused to install this remote commit for the app.
    Refused(String),
}

impl Follower {
    /// Handles each signal in turn, so one install runs at a time.
    async fn follow(mut self) {
        let mut signals = self.portal.commits();
        while let Some(commits) = signals.next().await {
            if commits.local != commits.running {
                if let Some(version) = (self.read_version)().await {
                    self.events.emit(DriverEvent::ReadyToRelaunch(version));
                }
            } else if commits.remote != commits.local {
                self.install(commits.remote).await;
            } else {
                // The app runs the newest commit.
            }
        }
    }

    /// Installs the `remote` commit and reports how it went. Without a
    /// version to name, the install still runs and nothing is reported.
    async fn install(&mut self, remote: String) {
        if self.asked == Some(Asked::Installed(remote.clone())) {
            return;
        }
        let version = (self.read_version)().await;
        if let Some(found) = version.clone() {
            self.events
                .emit(DriverEvent::Found(Release::new(found, Asset::new("", "", 0))));
        }
        if self.asked == Some(Asked::Refused(remote.clone())) {
            return;
        }
        if version.is_some() {
            // The portal's first progress can be a while coming, and until
            // then the update is being fetched, not left for the person.
            self.events.emit(DriverEvent::Downloading {
                downloaded: 0,
                total: None,
            });
        }
        let mut steps = self.portal.install();
        while let Some(step) = steps.next().await {
            match step {
                InstallStep::Running { percent } => {
                    if version.is_some() {
                        self.events.emit(DriverEvent::Downloading {
                            downloaded: u64::from(percent),
                            total: Some(100),
                        });
                    }
                }
                InstallStep::Done => {
                    self.asked = Some(Asked::Installed(remote));
                    if let Some(installed) = version {
                        self.events.emit(DriverEvent::ReadyToRelaunch(installed));
                    }
                    return;
                }
                InstallStep::Refused => {
                    self.asked = Some(Asked::Refused(remote));
                    self.events.emit(DriverEvent::Settled);
                    return;
                }
                InstallStep::Failed(failure) => {
                    self.events.emit(DriverEvent::Failed(failure.into()));
                    return;
                }
            }
        }
        // The portal ended the install with nothing to install.
        if version.is_some() {
            self.events.emit(DriverEvent::UpToDate);
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::collections::VecDeque;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;
    use futures_util::stream::{self, BoxStream};
    use futures_util::{FutureExt as _, StreamExt as _};
    use gpui::TestAppContext;
    use gpui_updater::{DriverEvent, DriverEvents, ErrorKind, UpdateDriver as _};
    use semver::Version;
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::{Commits, FlatpakDriver, InstallStep, PortalCall, PortalFailure, UpdatePortal};

    /// A portal whose signals a test sends and whose installs a test scripts.
    struct FakePortal {
        commits: Mutex<Option<BoxStream<'static, Commits>>>,
        installs: Mutex<VecDeque<Vec<InstallStep>>>,
        pending_installs: Arc<Mutex<VecDeque<UnboundedReceiver<InstallStep>>>>,
        install_calls: Arc<AtomicUsize>,
        relaunch_calls: Arc<AtomicUsize>,
        relaunch_fails: bool,
    }

    impl UpdatePortal for FakePortal {
        fn commits(&self) -> BoxStream<'static, Commits> {
            self.commits.lock().unwrap().take().unwrap()
        }

        fn install(&self) -> BoxStream<'static, InstallStep> {
            self.install_calls.fetch_add(1, Ordering::SeqCst);
            if let Some(steps) = self.pending_installs.lock().unwrap().pop_front() {
                return stream::unfold(steps, |mut steps| async move {
                    steps.recv().await.map(|step| (step, steps))
                })
                .boxed();
            }
            stream::iter(self.installs.lock().unwrap().pop_front().unwrap_or_default()).boxed()
        }

        fn relaunch(&self) -> BoxFuture<'static, Result<(), PortalFailure>> {
            self.relaunch_calls.fetch_add(1, Ordering::SeqCst);
            let outcome = if self.relaunch_fails {
                Err(PortalFailure {
                    call: PortalCall::Spawn,
                    text: "no".to_owned(),
                })
            } else {
                Ok(())
            };
            async move { outcome }.boxed()
        }
    }

    /// A started driver and everything a test watches it through.
    struct Rig {
        driver: FlatpakDriver,
        signals: UnboundedSender<Commits>,
        events: Arc<Mutex<Vec<String>>>,
        version: Arc<Mutex<Option<Version>>>,
        /// Installs whose steps a test sends by hand, used before `installs`.
        pending_installs: Arc<Mutex<VecDeque<UnboundedReceiver<InstallStep>>>>,
        install_calls: Arc<AtomicUsize>,
        relaunch_calls: Arc<AtomicUsize>,
        relaunched: Arc<AtomicUsize>,
    }

    impl Rig {
        fn start(cx: &TestAppContext, installs: Vec<Vec<InstallStep>>, relaunch_fails: bool) -> Self {
            let (signals, commits) = unbounded_channel();
            let install_calls = Arc::new(AtomicUsize::new(0));
            let relaunch_calls = Arc::new(AtomicUsize::new(0));
            let relaunched = Arc::new(AtomicUsize::new(0));
            let pending_installs = Arc::new(Mutex::new(VecDeque::new()));
            let version = Arc::new(Mutex::new(Some(Version::new(0, 2, 1))));
            let portal = FakePortal {
                commits: Mutex::new(Some(
                    stream::unfold(commits, |mut commits| async move {
                        commits.recv().await.map(|signal| (signal, commits))
                    })
                    .boxed(),
                )),
                installs: Mutex::new(installs.into()),
                pending_installs: Arc::clone(&pending_installs),
                install_calls: Arc::clone(&install_calls),
                relaunch_calls: Arc::clone(&relaunch_calls),
                relaunch_fails,
            };
            let read = Arc::clone(&version);
            let count = Arc::clone(&relaunched);
            let mut driver = FlatpakDriver::new(
                portal,
                move || {
                    let version = read.lock().unwrap().clone();
                    async move { version }.boxed()
                },
                move || {
                    count.fetch_add(1, Ordering::SeqCst);
                },
                cx.executor(),
            );
            let events = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&events);
            driver.start(DriverEvents::new(move |event| {
                seen.lock().unwrap().push(match event {
                    DriverEvent::Found(release) => format!("Found({})", release.version),
                    DriverEvent::Downloading { downloaded, total } => format!("Downloading({downloaded}, {total:?})"),
                    DriverEvent::ReadyToRelaunch(version) => format!("Ready({version})"),
                    DriverEvent::Failed(error) => {
                        assert_eq!(error.kind(), ErrorKind::Install);
                        format!("Failed({})", error.message())
                    }
                    DriverEvent::Checking => String::from("Checking"),
                    DriverEvent::UpToDate => String::from("UpToDate"),
                    DriverEvent::Installing => String::from("Installing"),
                    DriverEvent::Settled | _ => String::from("Settled"),
                });
            }));
            Self {
                driver,
                signals,
                events,
                version,
                pending_installs,
                install_calls,
                relaunch_calls,
                relaunched,
            }
        }

        fn signal(&self, running: &str, local: &str, remote: &str) {
            self.signals
                .send(Commits {
                    running: running.to_owned(),
                    local: local.to_owned(),
                    remote: remote.to_owned(),
                })
                .unwrap();
        }

        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    #[test]
    fn an_install_the_system_does_not_allow_is_refused() {
        for name in [
            "org.freedesktop.DBus.Error.NotSupported",
            "org.freedesktop.DBus.Error.AccessDenied",
        ] {
            assert_eq!(InstallStep::from_portal_error(name, "no"), InstallStep::Refused);
        }
    }

    #[test]
    fn an_install_flatpak_cannot_ask_about_is_refused() {
        // What the portal reports on a desktop whose portal backend can't
        // draw Flatpak's "Update loaf?" dialog.
        assert_eq!(
            InstallStep::from_portal_error(
                "org.freedesktop.DBus.Error.ServiceUnknown",
                "The name is not activatable"
            ),
            InstallStep::Refused
        );
    }

    #[test]
    fn any_other_portal_error_is_a_failure_with_its_text() {
        assert_eq!(
            InstallStep::from_portal_error("org.freedesktop.DBus.Error.Failed", "disk full"),
            InstallStep::Failed(PortalFailure {
                call: PortalCall::Update,
                text: "org.freedesktop.DBus.Error.Failed: disk full".to_owned(),
            })
        );
    }

    #[gpui::test]
    fn an_update_the_system_installed_is_ready(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![], false);
        rig.signal("a", "b", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Ready(0.2.1)"]);
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 0);
    }

    #[gpui::test]
    fn a_newer_remote_is_installed_and_then_ready(cx: &mut TestAppContext) {
        let rig = Rig::start(
            cx,
            vec![vec![InstallStep::Running { percent: 40 }, InstallStep::Done]],
            false,
        );
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(
            rig.events(),
            [
                "Found(0.2.1)",
                "Downloading(0, None)",
                "Downloading(40, Some(100))",
                "Ready(0.2.1)"
            ]
        );
    }

    #[gpui::test]
    fn a_refused_install_stays_available(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![vec![InstallStep::Refused]], false);
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Found(0.2.1)", "Downloading(0, None)", "Settled"]);
    }

    #[gpui::test]
    fn an_install_reads_as_downloading_before_the_portal_reports_any_progress(cx: &mut TestAppContext) {
        let (steps, rest) = unbounded_channel();
        let rig = Rig::start(cx, vec![], false);
        rig.pending_installs.lock().unwrap().push_back(rest);
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Found(0.2.1)", "Downloading(0, None)"]);
        drop(steps);
    }

    #[gpui::test]
    fn an_install_with_nothing_to_install_ends_up_to_date(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![vec![]], false);
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Found(0.2.1)", "Downloading(0, None)", "UpToDate"]);
    }

    #[gpui::test]
    fn a_refused_install_is_not_asked_for_again(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![vec![InstallStep::Refused]], false);
        rig.signal("a", "a", "b");
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn a_refused_update_is_named_once_its_version_can_be_read(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![vec![InstallStep::Refused]], false);
        *rig.version.lock().unwrap() = None;
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        *rig.version.lock().unwrap() = Some(Version::new(0, 2, 1));
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Settled", "Found(0.2.1)"]);
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn a_failed_install_reports_flatpaks_error(cx: &mut TestAppContext) {
        let failure = PortalFailure {
            call: PortalCall::Update,
            text: "disk full".to_owned(),
        };
        let rig = Rig::start(cx, vec![vec![InstallStep::Failed(failure)]], false);
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(
            rig.events(),
            ["Found(0.2.1)", "Downloading(0, None)", "Failed(Update: disk full)"]
        );
    }

    #[gpui::test]
    fn a_second_signal_mid_install_starts_nothing(cx: &mut TestAppContext) {
        let rig = Rig::start(
            cx,
            vec![vec![InstallStep::Running { percent: 40 }, InstallStep::Done]],
            false,
        );
        rig.signal("a", "a", "b");
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            rig.events(),
            [
                "Found(0.2.1)",
                "Downloading(0, None)",
                "Downloading(40, Some(100))",
                "Ready(0.2.1)"
            ]
        );
    }

    #[gpui::test]
    fn an_unreadable_version_still_installs_and_the_notice_waits(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![vec![InstallStep::Done]], false);
        *rig.version.lock().unwrap() = None;
        rig.signal("a", "a", "b");
        cx.run_until_parked();
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 1);
        assert_eq!(rig.events(), Vec::<String>::new());

        *rig.version.lock().unwrap() = Some(Version::new(0, 2, 1));
        rig.signal("a", "b", "b");
        cx.run_until_parked();
        assert_eq!(rig.events(), ["Ready(0.2.1)"]);
    }

    #[gpui::test]
    fn the_same_commits_everywhere_report_nothing(cx: &mut TestAppContext) {
        let rig = Rig::start(cx, vec![], false);
        rig.signal("a", "a", "a");
        cx.run_until_parked();
        assert_eq!(rig.events(), Vec::<String>::new());
        assert_eq!(rig.install_calls.load(Ordering::SeqCst), 0);
    }

    #[gpui::test]
    fn relaunch_asks_the_portal_for_the_latest_version(cx: &mut TestAppContext) {
        let mut rig = Rig::start(cx, vec![], false);
        rig.driver.relaunch();
        cx.run_until_parked();
        assert_eq!(rig.relaunch_calls.load(Ordering::SeqCst), 1);
        assert_eq!(rig.relaunched.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn a_relaunch_the_portal_refuses_is_a_failure(cx: &mut TestAppContext) {
        let mut rig = Rig::start(cx, vec![], true);
        rig.driver.relaunch();
        cx.run_until_parked();
        assert_eq!(rig.relaunched.load(Ordering::SeqCst), 0);
        assert_eq!(rig.events(), ["Failed(Spawn: no)"]);
    }
}
