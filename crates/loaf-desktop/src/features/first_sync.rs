//! The first-sync page: shown until a sync has finished on this device,
//! counting the account's rooms in, or saying why the server can't sync.

pub mod copy;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task, Window,
    div, prelude::FluentBuilder as _, px,
};
use loaf_core::rooms::{Progress as RoomsProgress, Reachability, RequiredFeature, SyncState};
use loaf_core::session::Account;

use crate::bridge::SyncModel;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::button::{Button, Size, Variant};
use crate::ui::heading::Heading;
use crate::ui::logo::Logo;
use crate::ui::progress::Progress;
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_4, SPACE_8};
use crate::ui::window_chrome::TitleBarRow;

/// The app icon's side.
const ICON_SIDE: f32 = 64.0;
/// The bar's width.
const BAR_WIDTH: f32 = 280.0;
/// The can't-reach banner's width.
const WARNING_WIDTH: f32 = 320.0;
/// The unsupported banner's width.
const DANGER_WIDTH: f32 = 420.0;

/// The page shown while the account's first sync runs, or when its server
/// can't sync. The root swaps it for the app once the sync is ready,
/// unless it is signing out.
pub struct FirstSync {
    /// Who is signed in; signs out.
    account: Account,
    /// The sync state the page shows.
    sync: Entity<SyncModel>,
    /// The sign-out in flight; it can't be stopped, so the button stays
    /// disabled until the core reports signed out.
    signing_out: Option<Task<()>>,
    /// What the page shows: the last state the sync reported before it was
    /// ready, whether a frame has drawn it yet or not. Once the sync is
    /// ready the page keeps showing it while it signs out.
    shown: FirstSyncContent,
    /// Shows each sync state as it changes.
    _observing: Subscription,
}

/// What the page shows for a sync state.
#[derive(Clone)]
enum FirstSyncContent {
    /// The count so far; `CantReach` adds the warning banner.
    Gathering {
        /// How many rooms have arrived of how many; `None` until counted.
        progress: Option<RoomsProgress>,
        /// The server named by the warning banner while it can't be reached.
        cant_reach: Option<String>,
    },
    /// The server lacks what Loaf needs.
    Unsupported {
        /// The account's server name.
        server: String,
        /// What it lacks.
        feature: RequiredFeature,
    },
}

/// The sync is ready: the first-sync page has nothing new to show.
struct SyncIsReady;

impl FirstSyncContent {
    /// A first sync with nothing counted yet.
    const CONNECTING: Self = Self::Gathering {
        progress: None,
        cant_reach: None,
    };
}

impl TryFrom<&SyncState> for FirstSyncContent {
    type Error = SyncIsReady;

    /// What the page shows for `state`.
    ///
    /// # Errors
    ///
    /// `state` is `Ready`: the root replaces the page then, unless it is
    /// signing out, and the page keeps what it showed last.
    fn try_from(state: &SyncState) -> Result<Self, SyncIsReady> {
        let cant_reach = |reachable: &Reachability| match reachable {
            Reachability::Reachable => None,
            Reachability::CantReach { server } => Some(server.clone()),
        };
        match state {
            SyncState::Gathering { progress, reachable } => Ok(Self::Gathering {
                progress: *progress,
                cant_reach: cant_reach(reachable),
            }),
            SyncState::Ready { reachable: _ } => Err(SyncIsReady),
            SyncState::Unsupported { server, feature } => Ok(Self::Unsupported {
                server: server.clone(),
                feature: *feature,
            }),
        }
    }
}

impl FirstSync {
    /// The page for `account`, showing `sync`. Made for a sync that is
    /// ready, it shows a first sync with nothing counted.
    pub fn new(account: Account, sync: Entity<SyncModel>, cx: &mut Context<Self>) -> Self {
        let observing = cx.observe(&sync, |this, _, cx| this.show_sync(cx));
        let shown = FirstSyncContent::try_from(sync.read(cx).state()).unwrap_or(FirstSyncContent::CONNECTING);
        Self {
            account,
            sync,
            signing_out: None,
            shown,
            _observing: observing,
        }
    }

    /// Who is signed in.
    pub const fn account(&self) -> &Account {
        &self.account
    }

    /// The sync state the page shows.
    pub const fn sync(&self) -> &Entity<SyncModel> {
        &self.sync
    }

    /// Whether "sign out" was pressed: the page stays until the core
    /// reports signed out.
    pub const fn is_signing_out(&self) -> bool {
        self.signing_out.is_some()
    }

    /// Whether the page is done: its sync is ready and it isn't signing out.
    pub fn is_finished(&self, cx: &App) -> bool {
        !self.is_signing_out() && self.sync.read(cx).is_ready()
    }

    /// Shows the sync's latest state and redraws. A ready sync keeps what
    /// the page showed last: the core's sync state stays `Ready` once it is
    /// reached, so nothing overwrites the kept content while the page signs
    /// out.
    fn show_sync(&mut self, cx: &mut Context<Self>) {
        if let Ok(content) = FirstSyncContent::try_from(self.sync.read(cx).state()) {
            self.shown = content;
        }
        cx.notify();
    }

    /// The line under the bar: the rooms counted so far, or the server
    /// being connected to until they are counted.
    fn count_line(&self, progress: Option<RoomsProgress>) -> String {
        progress.map_or_else(
            || copy::connecting_to(self.account.user().server_name()),
            |progress| copy::rooms_arrived(progress.arrived, progress.expected),
        )
    }

    /// Signs out; the root shows sign-in once the core reports it. Does
    /// nothing while a sign-out runs.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out.is_some() {
            return;
        }
        let account = self.account.clone();
        // The core finishes a sign-out even if this task is dropped with the page.
        self.signing_out = Some(cx.background_executor().spawn(async move { account.sign_out().await }));
        cx.notify();
    }

    /// The sign-out button, as `variant`.
    fn sign_out_button(&self, variant: Variant, size: Size, cx: &mut Context<Self>) -> Button {
        Button::new("sign-out", copy::SIGN_OUT)
            .variant(variant)
            .size(size)
            .disabled(self.signing_out.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx)))
    }

    /// The heading, the bar, the count, the warning banner while the server
    /// can't be reached, and sign out.
    fn draw_gathering(
        &self,
        progress: Option<RoomsProgress>,
        cant_reach: Option<String>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (arrived, expected) = progress.map_or((0, 0), |progress| (progress.arrived, progress.expected));
        let count = self.count_line(progress);
        vec![
            Heading::new(TextStyle::DisplayMd, copy::YOUR_LOAF_IS)
                .emphasis(copy::RISING)
                .into_any_element(),
            div()
                .w(px(BAR_WIDTH))
                .child(Progress::new(arrived, expected))
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(SPACE_4)
                .child(Text::new(TextStyle::BodySm, count).tone(Tone::Muted))
                .when_some(cant_reach, |column, server| {
                    column.child(
                        div().w(px(WARNING_WIDTH)).child(
                            Banner::new(BannerTone::Warning, copy::cant_reach(&server)).body(copy::TRYING_AGAIN),
                        ),
                    )
                })
                .into_any_element(),
            self.sign_out_button(Variant::Ghost, Size::Sm, cx).into_any_element(),
        ]
    }

    /// The danger banner naming what the server lacks, and sign out.
    fn draw_unsupported(&self, server: &str, feature: RequiredFeature, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            div()
                .w(px(DANGER_WIDTH))
                .child(
                    Banner::new(BannerTone::Danger, copy::cant_sync_with(server))
                        .body(copy::lacks_feature(server, feature)),
                )
                .into_any_element(),
            self.sign_out_button(Variant::Outline, Size::Md, cx).into_any_element(),
        ]
    }
}

impl Render for FirstSync {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.shown.clone() {
            FirstSyncContent::Gathering { progress, cant_reach } => self.draw_gathering(progress, cant_reach, cx),
            FirstSyncContent::Unsupported { server, feature } => self.draw_unsupported(&server, feature, cx),
        };
        Surface::new(
            div().size_full().flex().flex_col().child(TitleBarRow).child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACE_4)
                    .px(SPACE_8)
                    .child(Logo::app_icon().size(px(ICON_SIDE)))
                    .children(content),
            ),
        )
    }
}
