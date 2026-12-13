//! The app once a sync has finished: the spaces rail, the channel column
//! and the content beside it.

use gpui::{Context, Entity, IntoElement, Render, Window};
use loaf_core::session::Account;

use crate::bridge::SyncModel;
use crate::ui::space_rail::SpaceRail;
use crate::ui::surface::Surface;

/// The signed-in app.
pub struct Shell {
    /// Who is signed in.
    _account: Account,
    /// The account's sync state.
    _sync: Entity<SyncModel>,
}

impl Shell {
    /// The app for `account`, whose sync is `sync`.
    pub const fn new(account: Account, sync: Entity<SyncModel>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            _account: account,
            _sync: sync,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Surface::new(SpaceRail::new(Vec::new()))
    }
}
