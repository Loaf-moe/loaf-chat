//! Discovering another server from a name, a link or a full user id, looked
//! up once typing pauses.

use alloc::rc::Rc;
use alloc::sync::Arc;
use core::time::Duration;

use gpui::{AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use loaf_core::session::{DiscoverError, Server};

use super::{Screen, SignInScreen, copy};
use crate::bridge::Bridge;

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
    /// The server is there; "continue" goes to its choices.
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
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("loaf.moe, https://… or @you:server"));
        let subscription = cx.subscribe_in(&field, window, |this, field, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                let text = field.read(cx).value().to_string();
                this.server_typed(text, cx);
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
    fn server_typed(&mut self, text: String, cx: &mut Context<Self>) {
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
        let host = copy::lookup_host(&text);
        let prefill = copy::username_prefill(&text);
        let session = Arc::clone(cx.global::<Bridge>().core().session());
        let discovery = cx
            .global::<Bridge>()
            .run(cx, async move { session.discover(&text).await });
        let named = host.clone();
        let task = cx.spawn(async move |this, cx| {
            if let Some(result) = discovery.await {
                drop(this.update(cx, |this, cx| this.looked_up(&named, result, prefill, cx)));
            }
        });
        entry.lookup = Lookup::Looking { host, _task: task };
        cx.notify();
    }

    /// Shows what the lookup of `host` found.
    fn looked_up(
        &mut self,
        host: &str,
        result: Result<Server, DiscoverError>,
        prefill: Option<String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(server) => self.lookup_found(Rc::new(server), prefill, cx),
            Err(error) => {
                if let Screen::ServerEntry(entry) = &mut self.screen {
                    entry.lookup = Lookup::Failed(copy::discover_error(host, &error));
                    cx.notify();
                }
            }
        }
    }

    /// Marks `server` found; "continue" goes on to it.
    pub fn lookup_found(&mut self, server: Rc<Server>, prefill: Option<String>, cx: &mut Context<Self>) {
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
