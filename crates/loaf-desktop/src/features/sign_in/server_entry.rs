//! Discovering another server from a name, a link or a full user id, looked
//! up once typing pauses.

use alloc::rc::Rc;
use core::time::Duration;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use loaf_core::session::{DiscoverError, Server, UserId};

use super::{LOAF_MOE, Screen, SignInScreen};
use crate::messages;

/// How long typing must pause before the server is looked up.
const DEBOUNCE: Duration = Duration::from_millis(400);

/// The server field and its lookup.
pub struct ServerEntry {
    /// What the person types.
    pub field: Entity<InputState>,
    /// Where the lookup of the typed text is.
    pub lookup: Lookup,
    /// Edits and Enter in the field.
    pub _subscription: Subscription,
}

/// The lookup of what the field holds.
pub enum Lookup {
    /// Nothing typed.
    Idle,
    /// Waiting for typing to pause.
    Waiting {
        /// The pause; replacing it drops it.
        _timer: Task<()>,
    },
    /// Looking up `host`.
    Looking {
        /// The host named on the line under the field.
        host: String,
        /// The lookup; replacing it drops it.
        _task: Task<()>,
    },
    /// The server is there; the continue button goes to its choices.
    Found {
        /// The server.
        server: Rc<Server>,
        /// The username a typed user id fills in.
        prefill: Option<String>,
    },
    /// It couldn't be found or used, in words.
    Failed(String),
}

impl SignInScreen {
    /// Shows the server field.
    pub fn use_another_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(messages::server_examples(LOAF_MOE)));
        let subscription = cx.subscribe_in(&field, window, |this, field, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                let text = field.read(cx).value().to_string();
                this.restart_lookup_pause(text, cx);
            }
            InputEvent::PressEnter { secondary: _, shift: _ } => this.continue_to_server(cx),
            InputEvent::Focus | InputEvent::Blur => {}
        });
        field.read(cx).focus_handle(cx).focus(window, cx);
        self.screen = Screen::ServerEntry(ServerEntry {
            field,
            lookup: Lookup::Idle,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Restarts the pause before a lookup of `text`.
    fn restart_lookup_pause(&mut self, text: String, cx: &mut Context<Self>) {
        let Screen::ServerEntry(entry) = &mut self.screen else {
            return;
        };
        entry.lookup = if text.trim().is_empty() {
            Lookup::Idle
        } else {
            Lookup::Waiting {
                _timer: cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    drop(this.update(cx, |this, cx| this.look_up(text, cx)));
                }),
            }
        };
        cx.notify();
    }

    /// Looks up the server `text` names. An earlier lookup is dropped with
    /// the task it lived in, so only the newest text's answer lands.
    fn look_up(&mut self, text: String, cx: &mut Context<Self>) {
        let Screen::ServerEntry(entry) = &mut self.screen else {
            return;
        };
        let host = lookup_host(&text);
        let prefill = username_prefill(&text);
        let signed_out = self.signed_out.clone();
        let discovery = cx
            .background_executor()
            .spawn(async move { signed_out.discover(&text).await });
        let named = host.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = discovery.await;
            drop(this.update(cx, |this, cx| this.show_lookup_outcome(&named, result, prefill, cx)));
        });
        entry.lookup = Lookup::Looking { host, _task: task };
        cx.notify();
    }

    /// Shows what the lookup of `host` found.
    fn show_lookup_outcome(
        &mut self,
        host: &str,
        result: Result<Server, DiscoverError>,
        prefill: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(server) => self.mark_server_found(Rc::new(server), prefill, cx),
            Err(error) => {
                if let Screen::ServerEntry(entry) = &mut self.screen {
                    entry.lookup = Lookup::Failed(messages::discover_error(host, &error));
                    cx.notify();
                }
            }
        }
    }

    /// Marks `server` found; the continue button goes on to it.
    pub fn mark_server_found(&mut self, server: Rc<Server>, prefill: Option<String>, cx: &mut Context<Self>) {
        if let Screen::ServerEntry(entry) = &mut self.screen {
            entry.lookup = Lookup::Found { server, prefill };
            cx.notify();
        }
    }

    /// Goes on to a found server's choices.
    pub fn continue_to_server(&mut self, cx: &mut Context<Self>) {
        let Screen::ServerEntry(entry) = &self.screen else {
            return;
        };
        if let Lookup::Found { server, prefill } = &entry.lookup {
            let (server, prefill) = (Rc::clone(server), prefill.clone());
            self.screen = if server.password_sign_in().is_none() && server.browser_sign_ins().is_empty() {
                Screen::NoWayIn { server }
            } else {
                Screen::Choose {
                    server,
                    error: None,
                    prefill,
                }
            };
            cx.notify();
        }
    }
}

/// The host the lookup line names: a user id's server, else the text.
fn lookup_host(text: &str) -> String {
    UserId::try_from(text).map_or_else(|_| text.trim().to_owned(), |user| user.server_name().to_owned())
}

/// The username a typed user id fills in: the whole id.
fn username_prefill(text: &str) -> Option<String> {
    UserId::try_from(text).ok().map(|user| user.as_str().to_owned())
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn lookup_host_reads_user_ids() {
        assert_eq!(lookup_host(" @sam:matrix.org\n"), "matrix.org");
        assert_eq!(lookup_host("https://x.org/a"), "https://x.org/a");
        assert_eq!(lookup_host("  matrix.org "), "matrix.org");
    }

    #[test]
    fn username_prefill_keeps_whole_ids() {
        assert_eq!(
            username_prefill(" @sam:matrix.org\n").as_deref(),
            Some("@sam:matrix.org")
        );
        assert_eq!(username_prefill("sam"), None);
        assert_eq!(username_prefill("matrix.org"), None);
    }
}
