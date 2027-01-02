//! An updater the tests script, in place of the one a release build starts.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};

use gpui::{AppContext as _, VisualTestContext};
use gpui_updater::{Asset, DriverEvent, DriverEvents, ErrorKind, Release, UpdateDriver, UpdateError, Updater};
use loaf_desktop::{UpdateBackend, Updates};

/// What a test runs when the app asks the driver to relaunch.
type AtRelaunch = Box<dyn Fn()>;

/// The release the app under test runs as.
pub const RUNNING_RELEASE: &str = "0.2.0";

/// An updater whose driver does what a test says: the test emits the
/// driver's events and reads what the app asked of it.
#[derive(Clone, Default)]
pub struct ScriptedUpdates {
    /// Where the driver's events go, once the updater has started it.
    events: Rc<RefCell<Option<DriverEvents>>>,
    /// How many times the app asked the driver to check.
    checks: Rc<Cell<usize>>,
    /// How many times the app asked the driver to relaunch.
    relaunches: Rc<Cell<usize>>,
    /// Run at each relaunch.
    at_relaunch: Rc<RefCell<Option<AtRelaunch>>>,
}

impl UpdateDriver for ScriptedUpdates {
    fn start(&mut self, events: DriverEvents) {
        *self.events.borrow_mut() = Some(events);
    }

    fn check(&mut self) {
        self.checks.set(self.checks.get().saturating_add(1));
    }

    fn install(&mut self) {}

    fn relaunch(&mut self) {
        self.relaunches.set(self.relaunches.get().saturating_add(1));
        if let Some(act) = self.at_relaunch.borrow().as_ref() {
            act();
        }
    }

    fn cancel(&mut self) {}
}

impl ScriptedUpdates {
    /// Gives the app an updater for a build that updates through `backend`.
    pub fn give_the_app(cx: &mut VisualTestContext, backend: UpdateBackend) -> Self {
        let script = Self::default();
        let driver = script.clone();
        cx.update(|_, cx| {
            let updater = cx.new(|cx| Updater::with_driver(driver, cx));
            Updates::follow(updater, backend, &RUNNING_RELEASE.parse().unwrap(), cx);
        });
        cx.run_until_parked();
        script
    }

    /// Has the driver report `event`.
    pub fn emit(&self, cx: &mut VisualTestContext, event: DriverEvent) {
        self.events.borrow().as_ref().unwrap().emit(event);
        cx.run_until_parked();
    }

    /// Has the driver find release `version`.
    pub fn find(&self, cx: &mut VisualTestContext, version: &str) {
        let asset = Asset::new("Loaf-Chat.AppImage", "https://example.org/Loaf-Chat.AppImage", 100);
        self.emit(cx, DriverEvent::Found(Release::new(version.parse().unwrap(), asset)));
    }

    /// Has the driver fail with an error of `kind`.
    pub fn fail(&self, cx: &mut VisualTestContext, kind: ErrorKind) {
        self.emit(cx, DriverEvent::Failed(UpdateError::new(kind, "scripted")));
    }

    /// How many times the app asked the driver to check.
    pub fn checks(&self) -> usize {
        self.checks.get()
    }

    /// How many times the app asked the driver to relaunch.
    pub fn relaunches(&self) -> usize {
        self.relaunches.get()
    }

    /// Runs `act` each time the app asks the driver to relaunch. The voice
    /// tests use it, and Windows's build has no calls.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn at_relaunch(&self, act: impl Fn() + 'static) {
        *self.at_relaunch.borrow_mut() = Some(Box::new(act));
    }
}
