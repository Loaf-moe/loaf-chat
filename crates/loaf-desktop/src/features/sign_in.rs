//! Signing in: the screen state, its transitions and its views.

mod browser;
mod countdown;
mod password;
mod server_entry;
mod view;

use alloc::rc::Rc;

use gpui::{Context, Entity, Subscription, Task, Window};
use loaf_core::session::{DiscoverError, RestoreError, Server, SessionState, SignedOut};

use crate::bridge::ObservedSession;

use crate::messages;

/// The server the screen discovers on open.
pub const LOAF_MOE: &str = "loaf.moe";

/// The sign-in screen; one exists while the session is signed out.
pub struct SignInScreen {
    /// What it shows.
    screen: Screen,
    /// The server it discovers on open and goes back to.
    home: String,
    /// Discovers servers; signing in starts from what it finds.
    signed_out: SignedOut,
    /// Why the stored session didn't restore, shown over every page until
    /// a sign-in attempt clears it.
    restore_error: Option<RestoreError>,
    /// Keeps `restore_error` as the session last reported it.
    _observing: Subscription,
}

/// What the sign-in screen shows.
pub enum Screen {
    /// Looking up `name`.
    Discovering {
        /// What the person asked for.
        name: String,
        /// The lookup; dropping it stops it.
        _task: Task<()>,
    },
    /// A server's ways in.
    Choose {
        /// The server and its sign-in handles.
        server: Rc<Server>,
        /// Why the last sign-in failed, if it did.
        error: Option<String>,
        /// The username a typed user id fills in.
        prefill: Option<String>,
    },
    /// Waiting for the browser step.
    Browser {
        /// The server signed in to.
        server: Rc<Server>,
        /// The provider's name.
        name: String,
        /// The username a typed user id filled in, kept for coming back.
        prefill: Option<String>,
        /// The sign-in; dropping it closes the sheet.
        _task: Task<()>,
    },
    /// The username and password form.
    Password(password::PasswordForm),
    /// The server field.
    ServerEntry(server_entry::ServerEntry),
    /// The server couldn't be found or used.
    Unreachable {
        /// What the person asked for.
        name: String,
        /// The banner's title: what failed.
        title: String,
        /// The banner's body: why.
        detail: String,
    },
    /// The server answers but offers no way in loaf supports.
    NoWayIn {
        /// The server.
        server: Rc<Server>,
    },
}

impl Screen {
    /// Names the page, so a new page fades in.
    const fn page(&self) -> &'static str {
        match self {
            Self::Discovering { name: _, _task: _ } => "discovering",
            Self::Choose {
                server: _,
                error: _,
                prefill: _,
            } => "choose",
            Self::Browser {
                server: _,
                name: _,
                prefill: _,
                _task: _,
            } => "browser",
            Self::Password(_) => "password",
            Self::ServerEntry(_) => "server entry",
            Self::Unreachable {
                name: _,
                title: _,
                detail: _,
            } => "unreachable",
            Self::NoWayIn { server: _ } => "no way in",
        }
    }
}

/// Why the stored session didn't restore, as `state` has it; none once
/// signed in.
fn restore_error_of(state: &SessionState) -> Option<RestoreError> {
    match state {
        SessionState::SignedOut(signed_out) => signed_out.restore_error(),
        SessionState::SignedIn(_) => None,
    }
}

impl SignInScreen {
    /// A screen discovering `home` through `signed_out`, the signed-out
    /// state `session` holds.
    pub fn new(home: String, signed_out: SignedOut, session: &Entity<ObservedSession>, cx: &mut Context<Self>) -> Self {
        let screen = Self::discover(&signed_out, home.clone(), None, cx);
        let observing = cx.observe(session, |this, session, cx| {
            this.show_restore_error(restore_error_of(session.read(cx).state()), cx);
        });
        Self {
            screen,
            home,
            restore_error: signed_out.restore_error(),
            signed_out,
            _observing: observing,
        }
    }

    /// Shows `restore_error` over the page, or nothing for `None`; redraws
    /// only when it changed.
    fn show_restore_error(&mut self, restore_error: Option<RestoreError>, cx: &mut Context<Self>) {
        if self.restore_error != restore_error {
            self.restore_error = restore_error;
            cx.notify();
        }
    }

    /// Opens the password form from the choices.
    pub fn use_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Screen::Choose {
            server,
            error: _,
            prefill,
        } = &self.screen
        {
            let (server, prefill) = (Rc::clone(server), prefill.clone());
            self.show_password(server, prefill, window, cx);
        }
    }

    /// Goes back from the password form to the server's choices.
    pub fn back_to_choices(&mut self, cx: &mut Context<Self>) {
        if let Screen::Password(form) = &self.screen {
            let server = Rc::clone(&form.server);
            self.screen = Screen::Choose {
                server,
                error: None,
                prefill: None,
            };
            cx.notify();
        }
    }

    /// Discovers the default server again.
    pub fn back_to_home(&mut self, cx: &mut Context<Self>) {
        self.screen = Self::discover(&self.signed_out, self.home.clone(), None, cx);
        cx.notify();
    }

    /// Looks up `name` again after it couldn't be reached.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if let Screen::Unreachable {
            name,
            title: _,
            detail: _,
        } = &self.screen
        {
            self.screen = Self::discover(&self.signed_out, name.clone(), None, cx);
            cx.notify();
        }
    }

    /// Starts discovering `name` through `signed_out`; the result replaces
    /// the screen.
    fn discover(signed_out: &SignedOut, name: String, prefill: Option<String>, cx: &mut Context<Self>) -> Screen {
        let signed_out = signed_out.clone();
        let input = name.clone();
        let lookup = cx
            .background_executor()
            .spawn(async move { signed_out.discover(&input).await });
        let server_name = name.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = lookup.await;
            // The screen is gone when the person signed in or closed it.
            drop(this.update(cx, |this, cx| {
                this.show_discovery_outcome(server_name, result, prefill, cx);
            }));
        });
        Screen::Discovering { name, _task: task }
    }

    /// Shows what discovering `name` found.
    fn show_discovery_outcome(
        &mut self,
        name: String,
        result: Result<Server, DiscoverError>,
        prefill: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.screen = match result {
            Ok(server) if server.password_sign_in().is_none() && server.browser_sign_ins().is_empty() => {
                Screen::NoWayIn {
                    server: Rc::new(server),
                }
            }
            Ok(server) => Screen::Choose {
                server: Rc::new(server),
                error: None,
                prefill,
            },
            Err(error) => {
                let messages::BannerText { title, body: detail } = messages::BannerText::for_discover(&name, &error);
                Screen::Unreachable { name, title, detail }
            }
        };
        cx.notify();
    }
}
