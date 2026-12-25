//! The app once a sync has finished: the spaces rail, the channel column
//! and the content beside it, with the profile card and the problem banner
//! floating at the bottom left.

mod channel_column;
pub mod copy;
mod profile_card;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use loaf_core::rooms::{Channel, DirectRow, LiveList, Reachability, Rooms, Space, SpaceRow, SyncState};
use loaf_core::session::{Account, Ended};

use crate::bridge::{Bridge, ListModel, ProfileModel, SyncModel};
use crate::features::first_sync::copy::{TRYING_AGAIN, cant_reach};
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::inset_panel::{Divider, InsetPanel};
use crate::ui::row_list::{ListEntry, RowListState};
use crate::ui::space_rail::{RailItem, SpaceRail};
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_2;
use crate::ui::window_chrome::TitleBarRow;
use channel_column::{ChannelColumn, home_entries, space_entries};
use profile_card::ProfileCard;

/// How wide the profile card and the problem banner are: the rail (64) and
/// the column (260), less `space-2` on each side.
const FOOT_WIDTH: f32 = 308.0;
/// How far the foot (the profile card and the problem banner) sits in from
/// the window's left and bottom edges.
const FOOT_INSET: Pixels = SPACE_2;
/// The air between a list's last row, scrolled to the end, and the foot.
const FOOT_AIR: Pixels = SPACE_2;

/// The signed-in app. It opens on Home with nothing selected.
pub struct Shell {
    /// Who is signed in.
    account: Account,
    /// The account's spaces, channels and conversations.
    rooms: Rooms,
    /// The sync state: the problem banner shows while it can't reach.
    sync: Entity<SyncModel>,
    /// The account's profile, for the card.
    profile: Entity<ProfileModel>,
    /// The rail's spaces.
    spaces: Entity<ListModel<Space>>,
    /// What the column lists.
    content: ColumnContent,
    /// The column's rows and the selected one.
    column: Entity<RowListState>,
    /// The room both lists leave under their last row, so it scrolls clear
    /// of the foot: the foot's height as last drawn, its inset and air.
    /// `None` until the foot is first drawn, while each list keeps its own.
    room_below: Option<Pixels>,
    /// Redraws the shell as the sync, the profile and the spaces change, and
    /// goes Home when the open space leaves the rail.
    _observing: [Subscription; 3],
}

/// What the column lists, with the lists that keep it current.
enum ColumnContent {
    /// Home: direct messages, then rooms outside every space.
    Home {
        /// The direct messages.
        direct: Entity<ListModel<DirectRow>>,
        /// The rooms outside every space.
        rooms: Entity<ListModel<Channel>>,
        /// Shows the column again as either list changes.
        _observing: [Subscription; 2],
    },
    /// A space's channels, by category.
    Space {
        /// The space, as it was when picked.
        space: Space,
        /// Its rows.
        rows: Entity<ListModel<SpaceRow>>,
        /// Shows the column again as the rows change.
        _observing: Subscription,
    },
}

impl ColumnContent {
    /// Home, listing `direct` and `rooms` and showing the shell's column
    /// again as either changes.
    fn home(direct: LiveList<DirectRow>, rooms: LiveList<Channel>, cx: &mut Context<Shell>) -> Self {
        let direct = Bridge::list_model(direct, cx);
        let rooms = Bridge::list_model(rooms, cx);
        let observing = [
            cx.observe(&direct, |shell, _, cx| shell.show_rows(cx)),
            cx.observe(&rooms, |shell, _, cx| shell.show_rows(cx)),
        ];
        Self::Home {
            direct,
            rooms,
            _observing: observing,
        }
    }

    /// `space`, listing `rows` and showing the shell's column again as they
    /// change.
    fn space_rows(space: Space, rows: LiveList<SpaceRow>, cx: &mut Context<Shell>) -> Self {
        let rows = Bridge::list_model(rows, cx);
        let observing = cx.observe(&rows, |shell, _, cx| shell.show_rows(cx));
        Self::Space {
            space,
            rows,
            _observing: observing,
        }
    }

    /// The open space; `None` is Home.
    const fn space(&self) -> Option<&Space> {
        match self {
            Self::Home {
                direct: _,
                rooms: _,
                _observing: _,
            } => None,
            Self::Space {
                space,
                rows: _,
                _observing: _,
            } => Some(space),
        }
    }

    /// The open lists' rows as the column lists them.
    fn entries(&self, cx: &App) -> Vec<ListEntry> {
        match self {
            Self::Home {
                direct,
                rooms,
                _observing: _,
            } => home_entries(direct.read(cx).rows(), rooms.read(cx).rows()),
            Self::Space {
                space: _,
                rows,
                _observing: _,
            } => space_entries(rows.read(cx).rows()),
        }
    }

    /// What the content beside the column says: pick a channel in a space,
    /// a conversation on Home.
    const fn prompt(&self) -> &'static str {
        match self {
            Self::Home {
                direct: _,
                rooms: _,
                _observing: _,
            } => copy::PICK_A_CONVERSATION,
            Self::Space {
                space: _,
                rows: _,
                _observing: _,
            } => copy::PICK_A_CHANNEL,
        }
    }
}

impl From<&Space> for RailItem {
    /// `space` as a tile on the rail.
    fn from(space: &Space) -> Self {
        Self {
            id: space.id.as_str().to_owned().into(),
            name: space.name.clone().into(),
        }
    }
}

impl Shell {
    /// The app for `account`, whose sync is `sync`, open on Home.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn open(account: Account, sync: Entity<SyncModel>, cx: &mut App) -> Result<Entity<Self>, Ended> {
        let rooms = account.rooms();
        let profile = Bridge::profile_model(&account, cx)?;
        let spaces = Bridge::list_model(rooms.spaces()?, cx);
        let (direct, home_rooms) = Self::home_lists(&rooms)?;
        Ok(cx.new(|cx: &mut Context<Self>| {
            let observing = [
                cx.observe(&sync, |_, _, cx| cx.notify()),
                cx.observe(&profile, |_, _, cx| cx.notify()),
                cx.observe(&spaces, |this, _, cx| {
                    this.close_gone_space(cx);
                    cx.notify();
                }),
            ];
            let mut shell = Self {
                account,
                rooms,
                sync,
                profile,
                spaces,
                content: ColumnContent::home(direct, home_rooms, cx),
                column: cx.new(RowListState::new),
                room_below: None,
                _observing: observing,
            };
            shell.show_rows(cx);
            shell
        }))
    }

    /// Home's direct messages and its rooms.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    fn home_lists(rooms: &Rooms) -> Result<(LiveList<DirectRow>, LiveList<Channel>), Ended> {
        Ok((rooms.direct_messages()?, rooms.home_rooms()?))
    }

    /// Opens Home, or the space whose id is `id`, with nothing selected.
    /// Picking what is open already changes nothing, and so does a pick
    /// once the account has been signed out: the shell is being replaced.
    fn pick(&mut self, id: Option<&SharedString>, cx: &mut Context<Self>) {
        if self.open_space_id().as_ref() == id {
            return;
        }
        let picked = id.and_then(|id| self.space_on_rail(id, cx)).cloned();
        let opened = match picked {
            Some(space) => self
                .rooms
                .space(&space.id)
                .map(|rows| ColumnContent::space_rows(space, rows, cx)),
            None => Self::home_lists(&self.rooms).map(|(direct, rooms)| ColumnContent::home(direct, rooms, cx)),
        };
        let Ok(content) = opened else { return };
        self.content = content;
        self.column.update(cx, RowListState::clear_selection);
        self.show_rows(cx);
        cx.notify();
    }

    /// Opens Home when the open space is no longer on the rail: the account
    /// left it, here or on another device.
    fn close_gone_space(&mut self, cx: &mut Context<Self>) {
        let gone = self
            .content
            .space()
            .is_some_and(|open| self.space_on_rail(open.id.as_str(), cx).is_none());
        if gone {
            self.pick(None, cx);
        }
    }

    /// Lists the open lists' rows in the column.
    fn show_rows(&mut self, cx: &mut Context<Self>) {
        let entries = self.content.entries(cx);
        self.column.update(cx, |column, cx| column.show(entries, cx));
    }

    /// Leaves room under both lists for a foot `height` tall, redrawing
    /// when it changed.
    #[expect(clippy::arithmetic_side_effects, reason = "three small pixel lengths")]
    fn fit_foot(&mut self, height: Pixels, cx: &mut Context<Self>) {
        let room = height + FOOT_INSET + FOOT_AIR;
        if self.room_below == Some(room) {
            return;
        }
        self.room_below = Some(room);
        self.column.update(cx, |column, cx| column.set_room_below(room, cx));
        cx.notify();
    }

    /// The open space's id; `None` is Home.
    fn open_space_id(&self) -> Option<SharedString> {
        self.content.space().map(|space| space.id.as_str().to_owned().into())
    }

    /// The column's heading: the open space's name as the rail has it now,
    /// or Home's.
    fn title(&self, cx: &Context<Self>) -> String {
        self.content.space().map_or_else(
            || copy::HOME.to_owned(),
            |space| self.space_on_rail(space.id.as_str(), cx).unwrap_or(space).name.clone(),
        )
    }

    /// The space whose id is `id` as the rail lists it now; `None` when the
    /// rail doesn't list it.
    fn space_on_rail<'app>(&self, id: &str, cx: &'app App) -> Option<&'app Space> {
        self.spaces.read(cx).rows().iter().find(|space| space.id.as_str() == id)
    }

    /// The rail's tiles, one per space it lists.
    fn rail_items(&self, cx: &App) -> Vec<RailItem> {
        self.spaces.read(cx).rows().iter().map(RailItem::from).collect()
    }

    /// The account's display name, or its user id's local part when it has
    /// none.
    fn display_name(&self, cx: &App) -> String {
        self.profile
            .read(cx)
            .profile()
            .display_name
            .clone()
            .unwrap_or_else(|| self.account.user().local_part().to_owned())
    }

    /// The server named by the problem banner while it can't be reached.
    fn unreachable_server(&self, cx: &Context<Self>) -> Option<String> {
        match self.sync.read(cx).state() {
            SyncState::Ready {
                reachable: Reachability::CantReach { server },
            }
            | SyncState::Gathering {
                progress: _,
                reachable: Reachability::CantReach { server },
            } => Some(server.clone()),
            SyncState::Ready {
                reachable: Reachability::Reachable,
            }
            | SyncState::Gathering {
                progress: _,
                reachable: Reachability::Reachable,
            }
            | SyncState::Unsupported { server: _, feature: _ } => None,
        }
    }
}

/// How tall a column of `children` is, from the first one's top to the
/// last one's bottom; nothing is zero.
#[expect(clippy::arithmetic_side_effects, reason = "two pixel positions in a window")]
fn height_of(children: &[Bounds<Pixels>]) -> Pixels {
    match (children.first(), children.last()) {
        (Some(first), Some(last)) => last.bottom() - first.top(),
        (None, _) | (_, None) => px(0.0),
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let user = self.account.user();
        let shell = cx.entity().downgrade();
        let measured = shell.clone();
        let rail = SpaceRail::new(self.rail_items(cx))
            .current(self.open_space_id())
            .when_some(self.room_below, SpaceRail::room_below)
            .on_pick(move |id, _, cx| {
                // A shell already gone has nothing to open.
                drop(shell.update(cx, |shell, cx| shell.pick(id, cx)));
            });
        Surface::new(
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(TitleBarRow)
                .child(
                    div().flex_1().min_h_0().flex().child(rail).child(InsetPanel::new(
                        div()
                            .flex()
                            .size_full()
                            .child(ChannelColumn::new(self.title(cx), &self.column))
                            .child(Divider::Down)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Text::new(TextStyle::Body, self.content.prompt()).tone(Tone::Muted)),
                            ),
                    )),
                )
                .child(
                    div()
                        .debug_selector(|| "shell foot".to_owned())
                        .absolute()
                        .left(FOOT_INSET)
                        .bottom(FOOT_INSET)
                        .w(px(FOOT_WIDTH))
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .when_some(self.unreachable_server(cx), |foot, server| {
                            foot.child(Banner::new(BannerTone::Warning, cant_reach(&server)).body(TRYING_AGAIN))
                        })
                        .child(ProfileCard::new(user.as_str().to_owned(), self.display_name(cx)))
                        .on_children_prepainted(move |children, _, cx| {
                            // This runs mid-draw, where a redraw request is
                            // dropped: fitting the foot waits for the draw to
                            // end, so its redraw is drawn.
                            let height = height_of(&children);
                            let measured = measured.clone();
                            cx.defer(move |cx| {
                                // A shell already gone has no lists to fit.
                                drop(measured.update(cx, |shell, cx| shell.fit_foot(height, cx)));
                            });
                        }),
                ),
        )
    }
}
