//! The app once a sync has finished: the spaces rail, the channel column
//! and the content beside it, with the profile card, which carries the
//! account's call, and the toasts floating at the bottom left.

mod call_section;
mod call_settings_panel;
mod call_toasts;
mod channel_column;
mod conversation;
mod person_volume;
mod profile_card;
mod room;
mod share_settings_panel;
mod toasts;
mod update_button;
mod video_tile_menu;
mod voice_pane;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use core::mem;
use std::collections::HashMap;

use gpui::Task;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, CallStatus, DeviceFallback, NotSeen, Picture, PictureId, PictureKind,
    ShareFailure, ShareState,
};
use loaf_core::rooms::{Channel, DirectRow, LiveList, Participant, RoomId, Rooms, Space, SpaceRow, SyncState};
use loaf_core::session::{Account, Ended, UserId};

use crate::bridge::{Bridge, ObservedCall, ObservedProfile, ObservedRows, ObservedSync, VoicesChange};
use crate::features::settings::{SettingsButton, SettingsDialog};
use crate::messages;
use crate::platform;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::call_section::{CallSection, SettingsControl};
use crate::ui::inset_panel::{Divider, InsetPanel};
use crate::ui::popover::{Anchoring, Popover, Side};
use crate::ui::row_list::{LabelSecondaryClick, ListEntry, RowListState, RowOpening, RowSpec};
use crate::ui::space_rail::{self, RailItem, SpaceRail};
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_1, SPACE_2};
use crate::ui::video::Fit;
use crate::ui::window_chrome::TitleBarRow;
use crate::updates::Updates;
use call_section::{SectionPanels, draw_call_section, microphone_control};
use call_settings_panel::{CallDevices, CallSettingsPanel};
use call_toasts::{
    CallFailure, CameraTrouble, KeysMissed, MicrophoneTrouble, camera_banner, fallback_banner, lost_connection_banner,
    share_banner,
};
use channel_column::{
    ChannelColumn, home_channel, home_entries, home_person, home_room, show_voices, space_channel, space_channels,
    space_entries, space_person, space_room, space_rows_of,
};
use conversation::Conversation;
use person_volume::{VolumePlace, VolumeShown, VolumeTarget};
use profile_card::ProfileCard;
use room::{Room, RoomKind};
use share_settings_panel::ShareSettingsPanel;
use toasts::{ToastCause, Toasts};
use update_button::UpdateButton;
use video_tile_menu::TileMenu;
use voice_pane::{Floating, PanePicture, VoicePane, staged};

/// How far the foot (the profile card and the toasts) sits in from the
/// window's left and bottom edges.
const FOOT_INSET: Pixels = SPACE_2;
/// The air between a list's last row, scrolled to the end, and the foot.
const FOOT_AIR: Pixels = SPACE_2;

/// How wide the profile card and the toasts are: the rail and the column,
/// less the foot's inset on each side.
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
    /// The sync state: a toast shows while it can't reach.
    sync: Entity<ObservedSync>,
    /// The account's profile, for the card.
    profile: Entity<ObservedProfile>,
    /// The account's call: a voice channel's row joins its call here.
    call: Entity<ObservedCall>,
    /// The call's status as last shown, to tell what a new one changes.
    call_shown: CallStatus,
    /// The name of each voice channel whose call was joined from here, by
    /// room, as last listed: it names the call whichever list is open.
    call_channels: HashMap<RoomId, SharedString>,
    /// What went wrong, above the profile card.
    toasts: Entity<Toasts>,
    /// The title bar's update button, which the window's chrome draws.
    update_button: Entity<UpdateButton>,
    /// Settings, drawn over the shell while open.
    settings: Entity<SettingsDialog>,
    /// The title bar's gear, which the window's chrome draws.
    settings_button: Entity<SettingsButton>,
    /// The panel over the profile card: the call settings or the share
    /// settings, and whether it is open.
    foot_panel: FootPanel,
    /// Reads the machine's devices for the call settings panel; dropped,
    /// the read is abandoned.
    reading_devices: Option<Task<()>>,
    /// Whose volume is open.
    volume: VolumeShown,
    /// The video tile whose popover is open.
    tile_menu: Option<TileMenu>,
    /// How each picture sits in its tile, where that was chosen in the
    /// call the account is in.
    fits: BTreeMap<PictureId, Fit>,
    /// The keys of the column's rows that are for the call's room.
    call_rows: Vec<SharedString>,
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
    /// Redraws the shell as the profile, the spaces and the call change,
    /// shows what goes wrong with the sync and the call, goes Home when
    /// the open space leaves the rail, opens the room whose row is
    /// selected, joins the call of a voice channel whose row is opened,
    /// says which device took over from one that went away and why the
    /// camera isn't seen or the screen isn't shared, opens the volume of
    /// a person whose row is right-clicked, marks who speaks and who is
    /// muted, and tries the microphone again when the window becomes
    /// active.
    _observing: [Subscription; 13],
}

/// The panel over the profile card, and whether it is open.
enum FootPanel {
    /// Not opened yet.
    Unopened,
    /// Open.
    Open(FootContent),
    /// Closed: it fades out over what it last held.
    Closed(FootContent),
}

/// What the panel over the profile card holds.
enum FootContent {
    /// The call settings, over the machine's devices as last read.
    CallSettings(CallDevices),
    /// The share settings.
    ShareSettings,
}

impl FootPanel {
    /// What the panel holds, open or fading out.
    const fn content(&self) -> Option<&FootContent> {
        match self {
            Self::Unopened => None,
            Self::Open(content) | Self::Closed(content) => Some(content),
        }
    }

    /// How the call's settings control shows it.
    const fn control(&self) -> SettingsControl {
        if self.is_call_settings_open() {
            SettingsControl::PanelOpen
        } else {
            SettingsControl::PanelClosed
        }
    }

    /// Whether the call settings are open.
    const fn is_call_settings_open(&self) -> bool {
        matches!(self, Self::Open(FootContent::CallSettings(_)))
    }

    /// Whether the share settings are open.
    const fn is_share_settings_open(&self) -> bool {
        matches!(self, Self::Open(FootContent::ShareSettings))
    }

    /// Closes it over what it holds; whether it was open.
    fn close(&mut self) -> bool {
        match mem::replace(self, Self::Unopened) {
            Self::Open(content) => {
                *self = Self::Closed(content);
                true
            }
            closed @ (Self::Unopened | Self::Closed(_)) => {
                *self = closed;
                false
            }
        }
    }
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

    /// The person the row keyed `key` lists under a voice channel.
    fn person<'app>(&self, key: &str, cx: &'app App) -> Option<&'app Participant> {
        match self {
            Self::Home {
                direct: _,
                rooms,
                _observing: _,
            } => home_person(rooms.read(cx).rows(), key),
            Self::Space {
                id: _,
                rows,
                _observing: _,
            } => space_person(rows.read(cx).rows(), key),
        }
    }

    /// The keys of the rows that are for `room`.
    fn rows_of(&self, room: &RoomId, cx: &App) -> Vec<SharedString> {
        match self {
            Self::Home {
                direct: _,
                rooms,
                _observing: _,
            } => {
                let listed = rooms.read(cx).rows().iter().filter(|listed| listed.id == *room);
                listed.map(|listed| listed.id.as_str().to_owned().into()).collect()
            }
            Self::Space {
                id: _,
                rows,
                _observing: _,
            } => space_rows_of(rows.read(cx).rows(), room),
        }
    }

    /// The channels and rooms the open lists hold now.
    fn channels<'app>(&self, cx: &'app App) -> impl Iterator<Item = &'app Channel> {
        let (home, space) = match self {
            Self::Home {
                direct: _,
                rooms,
                _observing: _,
            } => (Some(rooms.read(cx).rows()), None),
            Self::Space {
                id: _,
                rows,
                _observing: _,
            } => (None, Some(rows.read(cx).rows())),
        };
        home.into_iter()
            .flatten()
            .chain(space.into_iter().flat_map(space_channels))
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
        let profile = Bridge::observe_profile(&account, cx)?;
        let call = Bridge::observe_call(&rooms, cx)?;
        let spaces = Bridge::observe_rows(rooms.spaces()?, cx);
        let (direct, home_rooms) = Self::home_lists(&rooms)?;
        Ok(cx.new(|cx: &mut Context<Self>| {
            let column = cx.new(RowListState::new);
            let observing = [
                cx.observe(&sync, |this, _, cx| this.show_reachability(cx)),
                cx.observe_global::<Updates>(Self::show_update_failure),
                cx.observe(&call, |this, _, cx| this.show_call_change(cx)),
                cx.observe(&profile, |_, _, cx| cx.notify()),
                cx.observe(&spaces, |this, _, cx| {
                    this.rail_items = Self::rail_items(&this.spaces, cx);
                    this.close_gone_space(cx);
                    cx.notify();
                }),
                cx.observe_in(&column, window, |this, _, window, cx| {
                    this.open_selected_room(window, cx);
                }),
                cx.subscribe(&column, |this, _, opened: &RowOpening, cx| {
                    this.join_call(&opened.key, cx);
                }),
                cx.subscribe(&call, |this, _, fallback: &DeviceFallback, cx| {
                    this.show_timed(fallback_banner(fallback), cx);
                }),
                cx.subscribe(&call, |this, _, failure: &NotSeen, cx| {
                    this.show_camera_failure(failure, cx);
                }),
                cx.subscribe(&call, |this, _, failure: &ShareFailure, cx| {
                    this.show_share_failure(failure, cx);
                }),
                cx.subscribe(&column, |this, _, clicked: &LabelSecondaryClick, cx| {
                    this.open_volume_in_row(&clicked.key, cx);
                }),
                cx.subscribe(&call, |this, _, _: &VoicesChange, cx| this.show_voices_change(cx)),
                // Access to the microphone is granted in the system's settings,
                // away from this window.
                cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() {
                        this.call.read(cx).retry_microphone();
                    }
                }),
            ];
            let call_shown = call.read(cx).status().clone();
            let settings = cx.new(|cx| SettingsDialog::new(account.user().clone(), profile.clone(), cx));
            let mut shell = Self {
                account,
                rooms,
                sync,
                profile,
                call,
                call_shown,
                call_channels: HashMap::new(),
                toasts: cx.new(|_| Toasts::default()),
                update_button: cx.new(UpdateButton::new),
                settings_button: cx.new(|cx| SettingsButton::new(settings.clone(), cx)),
                settings,
                foot_panel: FootPanel::Unopened,
                reading_devices: None,
                volume: VolumeShown::None,
                tile_menu: None,
                fits: BTreeMap::new(),
                call_rows: Vec::new(),
                rail_items: Self::rail_items(&spaces, cx),
                spaces,
                content: ColumnContent::home(direct, home_rooms, cx),
                column,
                open: None,
                drafts: HashMap::new(),
                room_below: None,
                _observing: observing,
            };
            shell.show_rows(cx);
            shell.show_reachability(cx);
            shell.show_update_failure(cx);
            shell
        }))
    }

    /// The title bar's controls, for the window's chrome to draw: the
    /// update button, then the gear.
    pub fn draw_title_bar_controls(&self) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .gap(SPACE_1)
            .child(self.update_button.clone())
            .child(self.settings_button.clone())
    }

    /// Opens Settings.
    pub fn open_settings(&self, cx: &mut App) {
        self.settings.update(cx, SettingsDialog::open);
    }

    /// Shows the update's failure the person should know of, until they
    /// dismiss it or it no longer holds.
    fn show_update_failure(&mut self, cx: &mut Context<Self>) {
        let failure = cx.try_global::<Updates>().and_then(Updates::failure);
        let banner = failure.map(|(failure, version)| {
            Banner::new(BannerTone::Danger, messages::update_failure_title(*failure, version))
                .body(messages::update_failure_body(*failure))
                .on_dismiss(|_, _, cx| Updates::dismiss_failure(cx))
        });
        self.show_while(ToastCause::Update, banner, cx);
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
    /// and the call's channel as their rows are named now.
    fn show_rows(&mut self, cx: &mut Context<Self>) {
        self.update_call_channels(cx);
        let mut entries = self.content.entries(cx);
        let observed = self.call.read(cx);
        self.call_rows = match observed.status() {
            CallStatus::Active(call) => self.content.rows_of(&call.room, cx),
            CallStatus::None
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => Vec::new(),
        };
        show_voices(&mut entries, observed.voices(), &self.call_rows);
        self.close_gone_volume(&entries, cx);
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
        // A tile's popover goes with the pane it floats over.
        self.tile_menu = None;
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
        self.receive_drawn_pictures(cx);
        cx.notify();
    }

    /// Joins the call of the voice channel the row keyed `key` is for,
    /// leaving any other call; a row for anything else changes no call, and
    /// a build that carries no calls joins none.
    fn join_call(&mut self, key: &str, cx: &App) {
        if !platform::carries_calls() {
            return;
        }
        if let Some(channel) = self.content.channel(key, cx)
            && channel.in_call().is_some()
        {
            self.call_channels
                .insert(channel.id.clone(), channel.name.clone().into());
            self.call.read(cx).join(&channel.id);
        }
    }

    /// Takes the names the open lists have now for the voice channels whose
    /// calls were joined, redrawing when one changed.
    fn update_call_channels(&mut self, cx: &mut Context<Self>) {
        let mut renamed = false;
        for channel in self.content.channels(cx) {
            if let Some(name) = self.call_channels.get_mut(&channel.id)
                && *name != channel.name
            {
                *name = channel.name.clone().into();
                renamed = true;
            }
        }
        if renamed {
            cx.notify();
        }
    }

    /// The name of the voice channel `room`, whose call was joined; its id
    /// for a room no call was joined in from here.
    fn call_channel(&self, room: &RoomId) -> SharedString {
        self.call_channels
            .get(room)
            .cloned()
            .unwrap_or_else(|| room.as_str().to_owned().into())
    }

    /// The call section of the call the account is in or is joining.
    fn draw_call(&self, cx: &Context<Self>) -> Option<CallSection> {
        let observed = self.call.read(cx);
        match observed.status() {
            CallStatus::Active(call) => {
                let (shell, share_shell) = (cx.entity().downgrade(), cx.entity().downgrade());
                Some(draw_call_section(
                    call,
                    self.call_channel(&call.room),
                    microphone_control(observed.status(), observed.settings()),
                    self.call.clone(),
                    SectionPanels {
                        settings: self.foot_panel.control(),
                        on_settings: Box::new(move |_, cx| {
                            // A shell already gone has no panel to open.
                            drop(shell.update(cx, Self::toggle_call_settings));
                        }),
                        on_share_settings: Box::new(move |_, cx| {
                            // A shell already gone has no panel to open.
                            drop(share_shell.update(cx, Self::toggle_share_settings));
                        }),
                    },
                    cx,
                ))
            }
            CallStatus::None
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => None,
        }
    }

    /// Shows that the server can't be reached for as long as it can't.
    fn show_reachability(&self, cx: &mut Context<Self>) {
        let banner = self
            .unreachable_server(cx)
            .map(|server| Banner::new(BannerTone::Warning, messages::cant_reach(server)).body(messages::TRYING_AGAIN));
        self.show_while(ToastCause::Sync, banner, cx);
    }

    /// Draws the call as it is now, and shows what its new status brings:
    /// a dropped connection for as long as it is being made again, why its
    /// microphone and its camera can't be used for as long as they can't,
    /// each new error and each new set of people its key missed. The call
    /// settings panel and the tiles' fits go with the call, a popover
    /// closes once what it floats by is gone, a call in another room is
    /// marked on its rows, and the pictures that are drawn are received.
    fn show_call_change(&mut self, cx: &mut Context<Self>) {
        let now = self.call.read(cx).status().clone();
        self.show_while(ToastCause::CallConnection, lost_connection_banner(&now), cx);
        self.show_microphone_trouble(&now, cx);
        self.show_while(
            ToastCause::Camera,
            CameraTrouble::of(&now).map(CameraTrouble::banner),
            cx,
        );
        let before = mem::replace(&mut self.call_shown, now);
        self.show_new_failures(&before, cx);
        self.show_missed_keys(&before, cx);
        self.close_panel_with_call(cx);
        // The share settings are a running share's.
        if self.foot_panel.is_share_settings_open() && !self.is_sharing() {
            self.close_foot_panel(cx);
        }
        self.close_gone_popovers(cx);
        if call_room(&before) != call_room(&self.call_shown) {
            self.show_rows(cx);
        }
        self.receive_drawn_pictures(cx);
        cx.notify();
    }

    /// Says why the microphone of the call `status` holds can't be used,
    /// for as long as it can't.
    fn show_microphone_trouble(&self, status: &CallStatus, cx: &mut Context<Self>) {
        let banner = match (status, MicrophoneTrouble::of(status)) {
            (CallStatus::Active(call), Some(trouble)) => Some(trouble.banner(&self.call_channel(&call.room))),
            (
                CallStatus::None
                | CallStatus::Active(_)
                | CallStatus::Ended {
                    room: _,
                    error: _,
                    during: _,
                },
                _,
            ) => None,
        };
        self.show_while(ToastCause::Microphone, banner, cx);
    }

    /// Shows, for five seconds each, the errors the call has now that it
    /// hadn't as `before`.
    fn show_new_failures(&mut self, before: &CallStatus, cx: &mut Context<Self>) {
        for failure in CallFailure::between(before, &self.call_shown) {
            let banner = failure.banner(&self.call_channel(failure.room()));
            self.show_timed(banner, cx);
        }
    }

    /// Shows, for five seconds each, the people the call's key misses now
    /// that it didn't as `before`.
    fn show_missed_keys(&mut self, before: &CallStatus, cx: &mut Context<Self>) {
        for missed in KeysMissed::between(before, &self.call_shown) {
            let banner = missed.banner(|user| self.person_name(user, cx));
            self.show_timed(banner, cx);
        }
    }

    /// Closes the panel over the profile card and forgets how each
    /// picture sat when the account is in no call.
    fn close_panel_with_call(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.call_shown, CallStatus::Active(_)) {
            self.close_foot_panel(cx);
            self.fits.clear();
        }
    }

    /// Closes the open video tile's popover once its picture has ended,
    /// a volume open in the people grid once video has taken the grid's
    /// place, and one open beside the video once the video has ended.
    fn close_gone_popovers(&mut self, cx: &mut Context<Self>) {
        let pictures = self.call.read(cx).pictures();
        if self
            .tile_menu
            .as_ref()
            .is_some_and(|menu| !pictures.contains(&menu.picture))
        {
            self.tile_menu = None;
        }
        // The people grid and the video take each other's place.
        let is_displaced = match &self.volume {
            VolumeShown::Open(target) => match target.place {
                VolumePlace::Grid => !pictures.is_empty(),
                VolumePlace::Video(_) => pictures.is_empty(),
                VolumePlace::Row(_) => false,
            },
            VolumeShown::None | VolumeShown::Closing(_) => false,
        };
        if is_displaced {
            self.volume = VolumeShown::None;
            self.anchor_volume(cx);
        }
    }

    /// Opens the share settings panel, or closes it.
    fn toggle_share_settings(&mut self, cx: &mut Context<Self>) {
        if self.foot_panel.is_share_settings_open() {
            self.close_foot_panel(cx);
        } else {
            self.reading_devices = None;
            self.foot_panel = FootPanel::Open(FootContent::ShareSettings);
            cx.notify();
        }
    }

    /// Whether this device's screen is shared in the account's call, as
    /// last shown.
    fn is_sharing(&self) -> bool {
        matches!(&self.call_shown, CallStatus::Active(call) if call.share == ShareState::On)
    }

    /// Says for five seconds why the call's screen share failed.
    fn show_share_failure(&mut self, failure: &ShareFailure, cx: &mut Context<Self>) {
        let CallStatus::Active(call) = self.call.read(cx).status() else {
            return;
        };
        let banner = share_banner(failure, &self.call_channel(&call.room));
        self.show_timed(banner, cx);
    }

    /// Marks who speaks and who is muted on the people the column lists
    /// under the call's rows, and draws the voice pane with them.
    fn show_voices_change(&mut self, cx: &mut Context<Self>) {
        let voices = self.call.read(cx).voices().to_vec();
        let call_rows = &self.call_rows;
        self.column.update(cx, |column, cx| {
            column.change_entries(|entries| show_voices(entries, &voices, call_rows), cx);
        });
        cx.notify();
    }

    /// Shows `banner` for five seconds, beside any shown before it.
    fn show_timed(&self, banner: Banner, cx: &mut Context<Self>) {
        self.toasts.update(cx, |toasts, cx| toasts.show_timed(banner, cx));
    }

    /// The name of `user` as a voice channel the open lists hold has them
    /// in its call; the local part of their id when none does.
    fn person_name(&self, user: &UserId, cx: &App) -> String {
        self.content
            .channels(cx)
            .filter_map(Channel::in_call)
            .flatten()
            .find(|person| person.user == *user)
            .map_or_else(|| user.local_part().to_owned(), |person| person.name.clone())
    }

    /// Closes the open call settings panel, or reads the machine's devices
    /// and opens it over them.
    fn toggle_call_settings(&mut self, cx: &mut Context<Self>) {
        if self.foot_panel.is_call_settings_open() {
            self.close_foot_panel(cx);
        } else {
            self.read_devices(Self::open_call_settings, cx);
        }
    }

    /// Opens the call settings panel over `devices`.
    fn open_call_settings(&mut self, devices: CallDevices, cx: &mut Context<Self>) {
        self.foot_panel = FootPanel::Open(FootContent::CallSettings(devices));
        cx.notify();
    }

    /// Closes the panel over the profile card: the call settings or the
    /// share settings.
    fn close_foot_panel(&mut self, cx: &mut Context<Self>) {
        self.reading_devices = None;
        if self.foot_panel.close() {
            cx.notify();
        }
    }

    /// Has the open call settings panel list the machine's devices as they
    /// are now.
    fn list_devices_again(&mut self, cx: &mut Context<Self>) {
        self.read_devices(
            |shell, devices, cx| {
                if shell.foot_panel.is_call_settings_open() {
                    shell.open_call_settings(devices, cx);
                }
            },
            cx,
        );
    }

    /// Reads the machine's audio devices and cameras as they are now and
    /// hands them to `show`; no audio devices, with what failed shown for
    /// five seconds, when they can't be read. A read still under way is
    /// abandoned for this one.
    fn read_devices(
        &mut self,
        show: impl FnOnce(&mut Self, CallDevices, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (audio, cameras) = {
            let call = self.call.read(cx);
            (call.audio_devices(cx), call.cameras(cx))
        };
        self.reading_devices = Some(cx.spawn(async move |shell, cx| {
            let (audio, cameras) = (audio.await, cameras.await);
            // A shell already gone has no panel to show them in.
            drop(shell.update(cx, |shell, cx| {
                let audio = audio.unwrap_or_else(|error| {
                    shell.show_devices_not_listed(&error, cx);
                    AudioDevices::default()
                });
                show(shell, CallDevices { audio, cameras }, cx);
            }));
        }));
    }

    /// Says for five seconds why the call's camera isn't seen. A camera
    /// the system refuses has a banner of its own for as long as it is
    /// refused, and none here.
    fn show_camera_failure(&mut self, why: &NotSeen, cx: &mut Context<Self>) {
        if CameraTrouble::from_unseen(why).is_some() {
            return;
        }
        let CallStatus::Active(call) = self.call.read(cx).status() else {
            return;
        };
        let banner = camera_banner(why, &self.call_channel(&call.room));
        self.show_timed(banner, cx);
    }

    /// Opens the popover of the video tile whose picture is `id`, where
    /// the pointer was, in place of any volume that is open.
    fn open_tile_menu(&mut self, id: PictureId, at: Point<Pixels>, cx: &mut Context<Self>) {
        let picture = self
            .call
            .read(cx)
            .pictures()
            .iter()
            .find(|picture| picture.id == id)
            .cloned();
        if let Some(picture) = picture {
            let name = self.person_name(&picture.user, cx).into();
            self.close_volume(cx);
            self.tile_menu = Some(TileMenu { picture, name, at });
            cx.notify();
        }
    }

    /// Closes the open video tile's popover.
    fn close_tile_menu(&mut self, cx: &mut Context<Self>) {
        if self.tile_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Has the picture `id` sit in its tile as `fit` says until the call
    /// ends.
    fn set_fit(&mut self, id: PictureId, fit: Fit, cx: &mut Context<Self>) {
        self.fits.insert(id, fit);
        cx.notify();
    }

    /// How `picture` sits in its tile: as was chosen, or as its kind
    /// starts.
    fn fit_of(&self, picture: &Picture) -> Fit {
        self.fits.get(&picture.id).copied().unwrap_or(match picture.kind {
            // A camera covers its tile; a screen share shows whole.
            PictureKind::Camera => Fit::Fill,
            PictureKind::Screen => Fit::Fit,
        })
    }

    /// What floats the popover of the video tile `menu` names at the
    /// pointer.
    fn tile_menu_anchoring(&self, menu: &TileMenu, cx: &Context<Self>) -> Anchoring {
        let (fitting, closing) = (cx.entity().downgrade(), cx.entity().downgrade());
        let id = menu.picture.id;
        menu.anchoring(
            self.call.clone(),
            self.fit_of(&menu.picture),
            move |fit, _, cx| {
                // A shell already gone has no tile to fit.
                drop(fitting.update(cx, |shell, cx| shell.set_fit(id, fit, cx)));
            },
            move |_, cx| {
                // A shell already gone has no popover to close.
                drop(closing.update(cx, Self::close_tile_menu));
            },
        )
    }

    /// Whether the open voice channel's call is the one the account is
    /// in.
    fn is_in_open_call(&self, cx: &App) -> bool {
        self.open_voice_channel(cx)
            .is_some_and(|channel| call_room(self.call.read(cx).status()) == Some(&channel.id))
    }

    /// The pictures of the account's call as the pane draws them.
    fn pane_pictures(&self, cx: &App) -> Vec<PanePicture> {
        let frames = cx.global::<Bridge>().picture_frames();
        let pictures = self.call.read(cx).pictures().iter();
        pictures
            .map(|picture| PanePicture {
                picture: picture.clone(),
                feed: frames.feed(picture.id),
                fit: self.fit_of(picture),
            })
            .collect()
    }

    /// Receives the pictures the pane draws and no others: the cameras and
    /// the newest share of the account's call while its voice channel is
    /// open.
    fn receive_drawn_pictures(&self, cx: &App) {
        let drawn: Vec<PictureId> = if self.is_in_open_call(cx) {
            // Of the shares, only the one on the stage is drawn.
            let pictures = self.call.read(cx).pictures();
            let staged = staged(pictures).map(|picture| picture.id);
            pictures
                .iter()
                .filter(|picture| picture.kind == PictureKind::Camera || Some(picture.id) == staged)
                .map(|picture| picture.id)
                .collect()
        } else {
            Vec::new()
        };
        cx.global::<Bridge>().picture_frames().set_drawn(&drawn);
    }

    /// Says for five seconds that the machine's audio devices couldn't be
    /// read, and why.
    fn show_devices_not_listed(&mut self, error: &AudioDevicesError, cx: &mut Context<Self>) {
        let banner = Banner::new(BannerTone::Danger, messages::COULDNT_LIST_DEVICES)
            .body(messages::devices_not_listed(&error.text));
        self.show_timed(banner, cx);
    }

    /// Opens the volume of `user` in the open voice channel's call, at
    /// `place` in the pane.
    fn open_volume_in_pane(&mut self, user: &UserId, place: VolumePlace, cx: &mut Context<Self>) {
        let person = self
            .open_voice_channel(cx)
            .and_then(Channel::in_call)
            .and_then(|in_call| in_call.iter().find(|person| person.user == *user));
        if let Some(person) = person {
            let target = VolumeTarget {
                user: person.user.clone(),
                name: person.name.clone().into(),
                place,
            };
            self.open_volume(target, cx);
        }
    }

    /// Opens the volume of the person the column's row keyed `key` lists
    /// under a voice channel, under that row; a row for anything else
    /// opens nothing.
    fn open_volume_in_row(&mut self, key: &SharedString, cx: &mut Context<Self>) {
        if let Some(person) = self.content.person(key, cx) {
            let target = VolumeTarget {
                user: person.user.clone(),
                name: person.name.clone().into(),
                place: VolumePlace::Row(key.clone()),
            };
            self.open_volume(target, cx);
        }
    }

    /// Opens the volume of the person `target` names where it says, in
    /// place of any video tile's popover that is open; the account's own
    /// opens nothing.
    fn open_volume(&mut self, target: VolumeTarget, cx: &mut Context<Self>) {
        if target.user == *self.account.user() {
            return;
        }
        self.tile_menu = None;
        self.volume = VolumeShown::Open(target);
        self.anchor_volume(cx);
        cx.notify();
    }

    /// Closes the open volume, which fades out where it floats.
    fn close_volume(&mut self, cx: &mut Context<Self>) {
        if let VolumeShown::Open(target) = mem::take(&mut self.volume) {
            self.volume = VolumeShown::Closing(target);
            self.anchor_volume(cx);
            cx.notify();
        }
    }

    /// Floats the volume by the column's row it is for, open or fading
    /// out; one in the pane, and none, leave nothing by a row.
    fn anchor_volume(&self, cx: &mut Context<Self>) {
        let by_row = match self.volume.target().map(|target| &target.place) {
            Some(VolumePlace::Row(key)) => self.volume_anchoring(cx).map(|anchoring| (key.clone(), anchoring)),
            Some(VolumePlace::Grid | VolumePlace::Video(_)) | None => None,
        };
        self.column.update(cx, |column, cx| match by_row {
            Some((key, anchoring)) => column.anchor(key, anchoring, cx),
            None => column.clear_anchor(cx),
        });
    }

    /// Drops the volume when the person it is for is no longer where it
    /// floats: under a row `entries` no longer lists, or in the pane of a
    /// call they left.
    fn close_gone_volume(&mut self, entries: &[ListEntry], cx: &mut Context<Self>) {
        let is_there = self.volume.target().is_none_or(|target| match &target.place {
            VolumePlace::Grid | VolumePlace::Video(_) => self
                .open_voice_channel(cx)
                .and_then(Channel::in_call)
                .is_some_and(|in_call| in_call.iter().any(|person| person.user == target.user)),
            VolumePlace::Row(key) => entries.iter().any(|entry| match entry {
                ListEntry::Label {
                    key: listed,
                    name: _,
                    lead: _,
                    place: _,
                } => listed == key,
                ListEntry::Row(_) | ListEntry::Section(_) => false,
            }),
        });
        if !is_there {
            self.volume = VolumeShown::None;
            self.anchor_volume(cx);
            cx.notify();
        }
    }

    /// What floats the volume by the tile or row of the person it is for;
    /// `None` with nobody's volume to float.
    fn volume_anchoring(&self, cx: &Context<Self>) -> Option<Anchoring> {
        let shell = cx.entity().downgrade();
        self.volume.anchoring(self.call.clone(), move |_, cx| {
            // A shell already gone has no volume to close.
            drop(shell.update(cx, Self::close_volume));
        })
    }

    /// The voice channel whose people the pane shows.
    fn open_voice_channel<'app>(&self, cx: &'app App) -> Option<&'app Channel> {
        match &self.open {
            Some((key, OpenRoom::Voice)) => self.content.channel(key, cx),
            Some((_, OpenRoom::Messages(_))) | None => None,
        }
    }

    /// The pane of the open voice channel: the people in its call, with who
    /// speaks and who is muted in the call the account is in, each opening
    /// their volume on a right-click; or the video of that call once
    /// anyone sends a picture, each tile opening its popover on a
    /// right-click.
    fn draw_voice_pane(&self, cx: &Context<Self>) -> Option<VoicePane> {
        let channel = self.open_voice_channel(cx)?;
        let in_this_call = self.is_in_open_call(cx);
        let voices = if in_this_call { self.call.read(cx).voices() } else { &[] };
        let pictures = if in_this_call {
            self.pane_pictures(cx)
        } else {
            Vec::new()
        };
        let (in_grid, over_tile, in_column) = (
            cx.entity().downgrade(),
            cx.entity().downgrade(),
            cx.entity().downgrade(),
        );
        let pane = VoicePane::of(channel)?
            .voices(voices)
            .pictures(pictures)
            .on_secondary_click(move |user, _, cx| {
                // A shell already gone has no volume to open.
                drop(in_grid.update(cx, |shell, cx| shell.open_volume_in_pane(user, VolumePlace::Grid, cx)));
            })
            .on_column_secondary_click(move |user, at, _, cx| {
                // A shell already gone has no volume to open.
                drop(in_column.update(cx, |shell, cx| {
                    shell.open_volume_in_pane(user, VolumePlace::Video(at), cx);
                }));
            })
            .on_tile_secondary_click(move |picture, at, _, cx| {
                // A shell already gone has no popover to open.
                drop(over_tile.update(cx, |shell, cx| shell.open_tile_menu(picture, at, cx)));
            });
        let by_volume = match (self.volume.target(), self.volume_anchoring(cx)) {
            (Some(target), Some(anchoring)) => match target.place {
                VolumePlace::Grid => Some(Floating::ByPerson(target.user.clone(), anchoring)),
                VolumePlace::Video(at) => Some(Floating::At(at, anchoring)),
                VolumePlace::Row(_) => None,
            },
            (Some(_) | None, _) => None,
        };
        let floating = match &self.tile_menu {
            Some(menu) if in_this_call => Some(Floating::At(menu.at, self.tile_menu_anchoring(menu, cx))),
            Some(_) | None => by_volume,
        };
        let pane = match floating {
            Some(floating) => pane.float(floating),
            None => pane,
        };
        Some(if platform::carries_calls() {
            pane
        } else {
            pane.note(messages::CALLS_NOT_ON_WINDOWS)
        })
    }

    /// Shows the toast for `cause` with `banner`, or clears it when there is
    /// none.
    fn show_while(&self, cause: ToastCause, banner: Option<Banner>, cx: &mut Context<Self>) {
        self.toasts.update(cx, |toasts, cx| match banner {
            Some(banner) => toasts.show_until_cleared(cause, banner, cx),
            None => toasts.clear(cause, cx),
        });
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
    fn draw_pane(&self, cx: &Context<Self>) -> Div {
        let pane = div().flex_1().min_w_0().h_full();
        match &self.open {
            Some((_, OpenRoom::Messages(conversation))) => pane.child(conversation.clone()),
            Some((_, OpenRoom::Voice)) if let Some(voice) = self.draw_voice_pane(cx) => pane.child(voice),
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

    /// The server's name while it can't be reached.
    fn unreachable_server<'app>(&self, cx: &'app App) -> Option<&'app str> {
        match self.sync.read(cx).state() {
            SyncState::Ready { reachable } | SyncState::Gathering { progress: _, reachable } => {
                reachable.unreachable_server()
            }
            SyncState::Unsupported { server: _, feature: _ } => None,
        }
    }
}

/// The room of the call `status` holds.
const fn call_room(status: &CallStatus) -> Option<&RoomId> {
    match status {
        CallStatus::Active(call) => Some(&call.room),
        CallStatus::None
        | CallStatus::Ended {
            room: _,
            error: _,
            during: _,
        } => None,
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
        let (closing, listing, picking) = (shell.clone(), shell.clone(), shell.clone());
        let name = self.profile.read(cx).profile().shown_name(user).to_owned();
        let card = ProfileCard::new(user.as_str().to_owned(), name).call(self.draw_call(cx));
        let panel = match self.foot_panel.content() {
            Some(FootContent::ShareSettings) => "share settings",
            Some(FootContent::CallSettings(_)) | None => "call settings",
        };
        let foot_panel = Popover::new(panel, card)
            .side(Side::Above)
            .width(foot_width())
            .fill_width()
            .open(matches!(self.foot_panel, FootPanel::Open(_)))
            .on_close(move |_, cx| {
                // A shell already gone has no panel to close.
                drop(closing.update(cx, Self::close_foot_panel));
            })
            .when_some(self.foot_panel.content(), |popover, content| match content {
                FootContent::CallSettings(devices) => {
                    let settings = self.call.read(cx).settings();
                    popover.child(CallSettingsPanel::new(
                        devices,
                        settings,
                        self.call.clone(),
                        move |_, cx| {
                            // A shell already gone has no devices to list.
                            drop(listing.update(cx, Self::list_devices_again));
                        },
                    ))
                }
                FootContent::ShareSettings => {
                    popover.child(ShareSettingsPanel::new(self.call.clone(), move |_, cx| {
                        // A shell already gone has no panel to close.
                        drop(picking.update(cx, Self::close_foot_panel));
                    }))
                }
            });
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
                        // The lists scroll behind the foot: a click on it
                        // reaches no row there, and the wheel still scrolls
                        // them.
                        .block_mouse_except_scroll()
                        .child(self.toasts.clone())
                        .child(foot_panel)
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
                )
                .child(self.settings.clone()),
        )
    }
}
