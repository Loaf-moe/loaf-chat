//! Signing in: the screen state, its transitions and its views.

mod browser;
pub mod copy;
mod countdown;
mod password;
mod server_entry;
mod view;

use alloc::rc::Rc;

use gpui::{Context, Task, Window};
use loaf_core::session::{DiscoverError, Server, SignedOut};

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
        /// Why, in words.
        detail: String,
    },
    /// The server answers but offers no way in loaf supports.
    NoWayIn {
        /// The server.
        server: Rc<Server>,
    },
}

impl SignInScreen {
    /// A screen discovering `home` through `signed_out`.
    pub fn new(home: String, signed_out: SignedOut, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let screen = Self::discover(&signed_out, home.clone(), None, cx);
        Self {
            screen,
            home,
            signed_out,
        }
    }

    /// What the screen shows now.
    #[cfg(test)]
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.screen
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
        if let Screen::Unreachable { name, detail: _ } = &self.screen {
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
        let looked_up = name.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = lookup.await;
            // The screen is gone when the person signed in or closed it.
            drop(this.update(cx, |this, cx| this.discovered(looked_up, result, prefill, cx)));
        });
        Screen::Discovering { name, _task: task }
    }

    /// Shows what discovering `name` found.
    fn discovered(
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
                let detail = copy::discover_error(&name, &error);
                Screen::Unreachable { name, detail }
            }
        };
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
