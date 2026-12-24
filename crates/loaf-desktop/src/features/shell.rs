//! The app once a sync has finished: the spaces rail, the channel column
//! and the content beside it, with the profile card and the problem banner
//! floating at the bottom left.

mod channel_column;
mod conversation;
mod profile_card;
mod room;
mod voice_pane;

use alloc::rc::Rc;
use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use loaf_core::rooms::{Channel, DirectRow, LiveList, RoomId, Rooms, Space, SpaceRow, SyncState};
use loaf_core::session::{Account, Ended};

use crate::bridge::{Bridge, ObservedCall, ObservedProfile, ObservedRows, ObservedSync};
use crate::messages::{self, TRYING_AGAIN, cant_reach};
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::inset_panel::{Divider, InsetPanel};
use crate::ui::row_list::{ListEntry, RowListState, RowOpening, RowSpec};
use crate::ui::space_rail::{RailItem, SpaceRail};
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_2;
use crate::ui::window_chrome::TitleBarRow;
use channel_column::{ChannelColumn, home_channel, home_entries, home_room, space_channel, space_entries, space_room};
use conversation::Conversation;
use profile_card::ProfileCard;
use room::{Room, RoomKind};
use voice_pane::VoicePane;

/// How far the foot (the profile card and the problem banner) sits in from
/// the window's left and bottom edges.
const FOOT_INSET: Pixels = SPACE_2;
/// The air between a list's last row, scrolled to the end, and the foot.
const FOOT_AIR: Pixels = SPACE_2;

/// How wide the profile card and the problem banner are: the rail and the
/// column, less the foot's inset on each side.
#[expect(clippy::arithmetic_side_effects, reason = "four small pixel lengths")]
fn foot_width() -> Pixels {
    space_rail::WIDTH + px(channel_column::WIDTH) - FOOT_INSET - FOOT_INSET
}

/// The signed-in app. It opens on Home with nothing selected.
pub struct Shell {
    /// Who is signed in.
    account: Account,
    /// The account's spaces, channels and conversations.
    rooms: Rooms,
    /// The sync state: the problem banner shows while it can't reach.
    sync: Entity<ObservedSync>,
    /// The account's profile, for the card.
    profile: Entity<ObservedProfile>,
    /// The account's call: a voice channel's row joins its call here.
    call: Entity<ObservedCall>,
    /// The rail's spaces.
    spaces: Entity<ObservedRows<Space>>,
    /// The rail's tiles, one per space in `spaces`, made again as they
    /// change.
    rail_items: Rc<[RailItem]>,
    /// What the column lists.
    content: ColumnContent,
    /// The column's rows and the selected one.
    column: Entity<RowListState>,
    /// The room whose row is selected, by that row's key, and what the
    /// pane shows of it.
    open: Option<(SharedString, OpenRoom)>,
    /// What was written and not sent in each room opened since launch.
    drafts: HashMap<RoomId, String>,
    /// The room both lists leave under their last row, so it scrolls clear
    /// of the foot: the foot's height as last drawn, its inset and air.
    /// `None` until the foot is first drawn, while each list keeps its own.
    room_below: Option<Pixels>,
    /// Redraws the shell as the sync, the profile and the spaces change,
    /// goes Home when the open space leaves the rail, opens the room whose
    /// row is selected, and joins the call of a voice channel whose row is
    /// opened.
    _observing: [Subscription; 5],
}

/// What the pane shows of the open room.
enum OpenRoom {
    /// Its messages.
    Messages(Entity<Conversation>),
    /// The people in its call, read from the column's lists as it draws: a
    /// voice channel.
    Voice,
}

/// What the column lists, with the lists that keep it current.
enum ColumnContent {
    /// Home: direct messages, then rooms outside every space.
    Home {
        /// The direct messages.
        direct: Entity<ObservedRows<DirectRow>>,
        /// The rooms outside every space.
        rooms: Entity<ObservedRows<Channel>>,
        /// Shows the column again as either list changes.
        _observing: [Subscription; 2],
    },
    /// A space's channels, by category.
    Space {
        /// The space's id, as the rail names it.
        id: SharedString,
        /// Its rows.
        rows: Entity<ObservedRows<SpaceRow>>,
        /// Shows the column again as the rows change.
        _observing: Subscription,
    },
}

impl ColumnContent {
    /// Home, listing `direct` and `rooms` and showing the shell's column
    /// again as either changes.
    fn home(direct: LiveList<DirectRow>, rooms: LiveList<Channel>, cx: &mut Context<Shell>) -> Self {
        let direct = Bridge::observe_rows(direct, cx);
        let rooms = Bridge::observe_rows(rooms, cx);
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

    /// The space the rail names `id`, listing `rows` and showing the
    /// shell's column again as they change.
    fn space_rows(id: SharedString, rows: LiveList<SpaceRow>, cx: &mut Context<Shell>) -> Self {
        let rows = Bridge::observe_rows(rows, cx);
        let observing = cx.observe(&rows, |shell, _, cx| shell.show_rows(cx));
        Self::Space {
            id,
            rows,
            _observing: observing,
        }
    }

    /// The open space's id, as the rail names it; `None` is Home.
    const fn space_id(&self) -> Option<&SharedString> {
        match self {
            Self::Home {
                direct: _,
                rooms: _,
                _observing: _,
            } => None,
            Self::Space {
                id,
                rows: _,
                _observing: _,
            } => Some(id),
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
                id: _,
                rows,
                _observing: _,
            } => space_entries(rows.read(cx).rows()),
        }
    }

    /// The room the row keyed `key` opens, and its kind.
    fn room(&self, key: &str, cx: &App) -> Option<(RoomId, RoomKind)> {
        match self {
            Self::Home {
                direct,
                rooms,
                _observing: _,
            } => home_room(direct.read(cx).rows(), rooms.read(cx).rows(), key),
            Self::Space {
                id: _,
                rows,
                _observing: _,
            } => space_room(rows.read(cx).rows(), key),
        }
    }

    /// The channel or room the row keyed `key` is for, as its list holds
    /// it now.
    fn channel<'app>(&self, key: &str, cx: &'app App) -> Option<&'app Channel> {
        match self {
            Self::Home {
                direct: _,
                rooms,
                _observing: _,
            } => home_channel(rooms.read(cx).rows(), key),
            Self::Space {
                id: _,
                rows,
                _observing: _,
            } => space_channel(rows.read(cx).rows(), key),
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
            } => messages::PICK_A_CONVERSATION,
            Self::Space {
                id: _,
                rows: _,
                _observing: _,
            } => messages::PICK_A_CHANNEL,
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

/// The row keyed `key` among `entries`.
fn row_keyed<'entries>(entries: &'entries [ListEntry], key: &str) -> Option<&'entries RowSpec> {
    entries.iter().find_map(|entry| match entry {
        ListEntry::Row(row) if row.key() == key => Some(row),
        ListEntry::Row(_)
        | ListEntry::Section(_)
        | ListEntry::Label {
            key: _,
            name: _,
            lead: _,
            place: _,
        } => None,
    })
}

impl Shell {
    /// The app for `account`, whose sync is `sync`, open on Home.
    ///
    /// # Errors
    ///
    /// [`Ended`] when the account has already been signed out.
    pub fn open(
        account: Account,
        sync: Entity<ObservedSync>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Entity<Self>, Ended> {
        let rooms = account.rooms();
        let profile = Bridge::observe_profile(&account, cx);
        let call = Bridge::observe_call(&rooms, cx);
        let spaces = Bridge::observe_rows(rooms.spaces(), cx);
        let column = cx.new(RowListState::new);
        let observing = [
            cx.observe(&sync, |_, _, cx| cx.notify()),
            cx.observe(&profile, |_, _, cx| cx.notify()),
            cx.observe(&spaces, |this, _, cx| {
                this.close_gone_space(cx);
                cx.notify();
            }),
            cx.observe_in(&column, window, |this, _, window, cx| {
                this.open_selected_room(window, cx);
            }),
            cx.subscribe(&column, |this, _, opened: &RowOpening, cx| {
                this.join_call(&opened.key, cx);
            }),
        ];
        let content = Self::home_content(&rooms, cx);
        let mut shell = Self {
            account,
            rooms,
            sync,
            profile,
            call,
            spaces,
            content,
            column,
            open: None,
            drafts: HashMap::new(),
            room_below: None,
            _observing: observing,
        };
        shell.show_rows(cx);
        shell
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
        if self.content.space_id() == id {
            return;
        }
        let picked = id.and_then(|id| Some((id.clone(), self.space_on_rail(id, cx)?.id.clone())));
        let opened = match picked {
            Some((id, room)) => self
                .rooms
                .space(&room)
                .map(|rows| ColumnContent::space_rows(id, rows, cx)),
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
            .space_id()
            .is_some_and(|open| self.space_on_rail(open, cx).is_none());
        if gone {
            self.pick(None, cx);
        }
    }

    /// Lists the open lists' rows in the column, and shows the open room
    /// under the name and lead its row has now.
    fn show_rows(&mut self, cx: &mut Context<Self>) {
        let entries = self.content.entries(cx);
        if let Some((key, OpenRoom::Messages(conversation))) = &self.open
            && let Some(row) = row_keyed(&entries, key)
        {
            let (name, lead) = (row.name().clone(), row.leading().clone());
            conversation.update(cx, |conversation, cx| conversation.show_as(name, lead, cx));
        }
        self.column.update(cx, |column, cx| column.show(entries, cx));
    }

    /// Opens the room whose row is selected, beside the column; with
    /// nothing selected, a row that opens no room, or an account that has
    /// been signed out, nothing is open. The room already open stays as it
    /// is. What was written in the room that closes is kept, and the room
    /// that opens has what was written in it before.
    fn open_selected_room(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.column.read(cx).selection().cloned();
        if selected.as_ref() == self.open.as_ref().map(|(key, _)| key) {
            return;
        }
        if let Some((_, OpenRoom::Messages(closing))) = &self.open {
            let closing = closing.read(cx);
            let draft = closing.draft(cx);
            if !draft.is_empty() {
                self.drafts.insert(closing.room().clone(), draft);
            }
        }
        self.open = selected.and_then(|key| {
            let room = self.open_room(&key, window, cx)?;
            Some((key, room))
        });
        cx.notify();
    }

    /// Joins the call of the voice channel the row keyed `key` is for,
    /// leaving any other call; a row for anything else changes no call.
    fn join_call(&self, key: &str, cx: &App) {
        if let Some(channel) = self.content.channel(key, cx)
            && channel.in_call().is_some()
        {
            self.call.read(cx).join(&channel.id);
        }
    }

    /// What the pane shows of the room the row keyed `key` is for: the
    /// people in a voice channel's call, any other room's messages. `None`
    /// when the row opens no room.
    fn open_room(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Self>) -> Option<OpenRoom> {
        if self.content.channel(key, cx).and_then(Channel::in_call).is_some() {
            return Some(OpenRoom::Voice);
        }
        let (id, kind) = self.content.room(key, cx)?;
        let timeline = self.rooms.timeline(&id).ok().flatten()?;
        let entries = self.content.entries(cx);
        let room = Room::new(id.clone(), kind, row_keyed(&entries, key)?);
        let server: SharedString = self.account.user().server_name().to_owned().into();
        let draft = self.drafts.remove(&id).unwrap_or_default();
        Some(OpenRoom::Messages(
            cx.new(|cx| Conversation::new(room, timeline, server, draft, window, cx)),
        ))
    }

    /// The pane beside the column: the open room's messages, the people in
    /// the open voice channel's call, or the prompt to pick a room.
    fn draw_pane(&self, cx: &App) -> Div {
        let pane = div().flex_1().min_w_0().h_full();
        let voice = |key: &SharedString| self.content.channel(key, cx).and_then(VoicePane::of);
        match &self.open {
            Some((_, OpenRoom::Messages(conversation))) => pane.child(conversation.clone()),
            Some((key, OpenRoom::Voice)) if let Some(voice) = voice(key) => pane.child(voice),
            Some((_, OpenRoom::Voice)) | None => pane
                .flex()
                .items_center()
                .justify_center()
                .child(Text::new(TextStyle::Body, self.content.prompt()).tone(Tone::Muted)),
        }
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

    /// The column's heading: the open space's name as the rail has it now,
    /// or Home's.
    fn title(&self) -> SharedString {
        self.content
            .space_id()
            .and_then(|open| self.rail_items.iter().find(|item| item.id == *open))
            .map_or_else(|| messages::HOME.into(), |item| item.name.clone())
    }

    /// The space whose id is `id` as the rail lists it now; `None` when the
    /// rail doesn't list it.
    fn space_on_rail<'app>(&self, id: &str, cx: &'app App) -> Option<&'app Space> {
        self.spaces.read(cx).rows().iter().find(|space| space.id.as_str() == id)
    }

    /// The rail's tiles, one per space `spaces` lists.
    fn rail_items(spaces: &Entity<ObservedRows<Space>>, cx: &App) -> Rc<[RailItem]> {
        spaces.read(cx).rows().iter().map(RailItem::from).collect()
    }

    /// The server named by the problem banner while it can't be reached.
    fn unreachable_server<'app>(&self, cx: &'app App) -> Option<&'app str> {
        match self.sync.read(cx).state() {
            SyncState::Ready { reachable } | SyncState::Gathering { progress: _, reachable } => {
                reachable.unreachable_server()
            }
            SyncState::Unsupported { server: _, feature: _ } => None,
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
        let name = self.profile.read(cx).profile().shown_name(user).to_owned();
        let cant_reach = self.unreachable_server(cx).map(messages::cant_reach);
        let rail = SpaceRail::new(Rc::clone(&self.rail_items))
            .current(self.content.space_id().cloned())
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
                            .child(ChannelColumn::new(self.title(), &self.column))
                            .child(Divider::Down)
                            .child(self.draw_pane(cx)),
                    )),
                )
                .child(
                    div()
                        .debug_selector(|| "shell foot".to_owned())
                        .absolute()
                        .left(FOOT_INSET)
                        .bottom(FOOT_INSET)
                        .w(foot_width())
                        .flex()
                        .flex_col()
                        .gap(SPACE_2)
                        .when_some(cant_reach, |foot, title| {
                            foot.child(Banner::new(BannerTone::Warning, title).body(messages::TRYING_AGAIN))
                        })
                        .child(ProfileCard::new(user.as_str().to_owned(), name))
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
