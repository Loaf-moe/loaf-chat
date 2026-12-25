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
mod toasts;
mod video_tile_menu;
mod voice_pane;

use alloc::rc::Rc;
use core::mem;
use std::collections::HashMap;

use gpui::Task;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use loaf_core::calls::{AudioDevices, AudioDevicesError, CallStatus, DeviceFallback};
use loaf_core::rooms::{Channel, DirectRow, LiveList, Participant, RoomId, Rooms, Space, SpaceRow, SyncState};
use loaf_core::session::{Account, Ended, UserId};

use crate::bridge::{Bridge, ObservedCall, ObservedProfile, ObservedRows, ObservedSync, VoicesChange};
use crate::messages;
use crate::ui::banner::{Banner, BannerTone};
use crate::ui::call_section::{AudioControl, CallSection};
use crate::ui::inset_panel::{Divider, InsetPanel};
use crate::ui::popover::{Anchoring, Popover, Side};
use crate::ui::row_list::{LabelSecondaryClick, ListEntry, RowListState, RowOpening, RowSpec};
use crate::ui::space_rail::{self, RailItem, SpaceRail};
use crate::ui::surface::Surface;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::SPACE_2;
use crate::ui::video::Fit;
use crate::ui::window_chrome::TitleBarRow;
use audio_panel::AudioPanel;
use call_section::{draw_call_section, microphone_control};
use call_toasts::{CallFailure, KeysMissed, MicrophoneTrouble, fallback_banner, lost_connection_banner};
use channel_column::{
    ChannelColumn, home_channel, home_entries, home_person, home_room, show_voices, space_channel, space_channels,
    space_entries, space_person, space_room, space_rows_of,
};
use conversation::Conversation;
use person_volume::{VolumePlace, VolumeShown, VolumeTarget};
use profile_card::ProfileCard;
use room::{Room, RoomKind};
use toasts::{ToastCause, Toasts};
use voice_pane::VoicePane;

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
/// The cause of the toast for a call whose camera the system refused.
const CAMERA: &str = "camera";

/// The popover that is open over the shell: one at a time.
enum OpenPopover {
    /// The call settings panel, over the machine's devices as last read.
    CallSettings(CallDevices),
    /// Someone's volume.
    Volume(VolumeTarget),
    /// A video tile's popover.
    TileMenu(TileMenu),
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
    /// Whether the audio panel is open, and the machine's devices it lists.
    audio_panel: AudioPanelShown,
    /// Reads the machine's devices for the audio panel; dropped, the read
    /// is abandoned.
    reading_devices: Option<Task<()>>,
    /// Whose volume is open.
    volume: VolumeShown,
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
    /// says which device took over from one that went away, opens the
    /// volume of a person whose row is right-clicked, marks who speaks and
    /// who is muted, and tries the microphone again when the window becomes
    /// active.
    _observing: [Subscription; 10],
}

/// Whether the audio panel is open, and the machine's devices it lists.
enum AudioPanelShown {
    /// Not opened yet.
    Unopened,
    /// Open over the devices as last read.
    Open(AudioDevices),
    /// Closed: it fades out over the devices it last listed.
    Closed(AudioDevices),
}

impl AudioPanelShown {
    /// The devices the panel lists, open or fading out.
    const fn devices(&self) -> Option<&AudioDevices> {
        match self {
            Self::Unopened => None,
            Self::Open(devices) | Self::Closed(devices) => Some(devices),
        }
    }

    /// How the call's audio settings control shows it.
    const fn control(&self) -> AudioControl {
        match self {
            Self::Open(_) => AudioControl::PanelOpen,
            Self::Unopened | Self::Closed(_) => AudioControl::PanelClosed,
        }
    }

    /// Closes it over the devices it lists; whether it was open.
    fn close(&mut self) -> bool {
        match mem::replace(self, Self::Unopened) {
            Self::Open(devices) => {
                *self = Self::Closed(devices);
                true
            }
            closed @ (Self::Unopened | Self::Closed(_)) => {
                *self = closed;
                false
            }
        }
    }
    /// says which device took over from one that went away and why the
    /// camera isn't seen, opens the volume of a person whose row is
    /// right-clicked, and tries the microphone again when the window
    /// becomes active.
    _observing: [Subscription; 10],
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
            let mut shell = Self {
                account,
                rooms,
                sync,
                profile,
                call,
                call_shown,
                call_channels: HashMap::new(),
                toasts: cx.new(|_| Toasts::default()),
                audio_panel: AudioPanelShown::Unopened,
                reading_devices: None,
                volume: VolumeShown::None,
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
        if self.tile_menu().is_some() {
            self.popover = None;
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
        self.receive_drawn_pictures(cx);
        cx.notify();
    }

    /// Joins the call of the voice channel the row keyed `key` is for,
    /// leaving any other call; a row for anything else changes no call.
    fn join_call(&mut self, key: &str, cx: &App) {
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
                let shell = cx.entity().downgrade();
                Some(draw_call_section(
                    call,
                    self.call_channel(&call.room),
                    microphone_control(observed.status(), observed.audio()),
                    self.call.clone(),
                    self.audio_panel.control(),
                    self.call_settings.is_some(),
                    self.call_settings().is_some(),
                    move |_, cx| {
                        // A shell already gone has no panel to open.
                        drop(shell.update(cx, Self::toggle_call_settings));
                    },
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
    /// microphone can't be used for as long as it can't, each new error
    /// and each new set of people its key missed. The audio panel closes
    /// with the call, and a call in another room is marked on its rows.
    /// who speaks and who is muted; shows why the camera isn't seen; and
    /// closes the call settings panel and forgets how the pictures sat
    /// with the call.
    /// Draws the call as it is now: says what stands in its way, shows
    /// each error that is new, lists who speaks and who is muted, receives
    /// the pictures that are drawn, and lets go of what ended with the
    /// call.
    fn show_call_change(&mut self, cx: &mut Context<Self>) {
        let now = self.call.read(cx).status().clone();
        self.show_while(ToastCause::CallConnection, lost_connection_banner(&now), cx);
        self.show_microphone_trouble(&now, cx);
        let before = mem::replace(&mut self.call_shown, now);
        self.show_new_failures(&before, cx);
        self.show_missed_keys(&before, cx);
        self.close_panel_with_call(cx);
        if call_room(&before) != call_room(&self.call_shown) {
            self.show_rows(cx);
        }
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
        let blocked = CameraTrouble::of(status).map(CameraTrouble::banner);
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
        for missed in KeysMissed::between(before, &self.call_shown) {
            let banner = missed.banner(|user| self.person_name(user, cx));
            self.show_timed(banner, cx);
        }
    }

    /// Closes the audio panel when the account is in no call.
    fn close_panel_with_call(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.call_shown, CallStatus::Active(_)) {
            self.close_audio_panel(cx);
            self.call_settings = None;
            self.fits.clear();
        self.close_gone_popovers(cx);
        }
    }

    /// Marks who speaks and who is muted on the people the column lists
    /// under the call's rows, and draws the voice pane with them.
    fn show_voices_change(&mut self, cx: &mut Context<Self>) {
        let voices = self.call.read(cx).voices().to_vec();
        let call_rows = &self.call_rows;
        self.column.update(cx, |column, cx| {
            column.change_entries(|entries| show_voices(entries, &voices, call_rows), cx);
        });
        self.receive_drawn_pictures(cx);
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

    /// Closes the open audio panel, or reads the machine's devices and
    /// opens it over them.
    fn toggle_audio_panel(&mut self, cx: &mut Context<Self>) {
        if self.audio_panel.close() {
            self.reading_devices = None;
            cx.notify();
        } else {
            self.read_devices(Self::open_audio_panel, cx);
        }
    }

    /// Opens the audio panel over `devices`.
    fn open_audio_panel(&mut self, devices: AudioDevices, cx: &mut Context<Self>) {
        self.audio_panel = AudioPanelShown::Open(devices);
        cx.notify();
    }

    /// Closes the audio panel.
    fn close_audio_panel(&mut self, cx: &mut Context<Self>) {
        self.reading_devices = None;
        if self.audio_panel.close() {
    /// Closes the call settings panel.
    fn close_call_settings(&mut self, cx: &mut Context<Self>) {
        if self.call_settings().is_some() {
            self.set_popover(None, cx);
        }
    }

    /// Has the open call settings panel list the machine's devices as they
    /// are now.
    fn list_devices_again(&mut self, cx: &mut Context<Self>) {
        self.read_devices(
            |shell, devices, cx| {
                if matches!(shell.audio_panel, AudioPanelShown::Open(_)) {
                    shell.open_audio_panel(devices, cx);
                }
            },
            cx,
        );
        if self.call_settings.is_some() {
            self.call_settings = Some(self.list_devices(cx));
        if self.call_settings().is_some() {
            self.popover = Some(OpenPopover::CallSettings(self.list_devices(cx)));
    }

    /// Reads the machine's audio devices as they are now and hands them to
    /// `show`; none, with what failed shown for five seconds, when they
    /// can't be read. A read still under way is abandoned for this one.
    fn read_devices(
        &mut self,
        show: impl FnOnce(&mut Self, AudioDevices, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let reading = self.call.read(cx).audio_devices(cx);
        self.reading_devices = Some(cx.spawn(async move |shell, cx| {
            let read = reading.await;
            // A shell already gone has no panel to show them in.
            drop(shell.update(cx, |shell, cx| {
                let devices = read.unwrap_or_else(|error| {
                    shell.show_devices_not_listed(&error, cx);
                    AudioDevices::default()
                });
                show(shell, devices, cx);
            }));
        }));
    }

    /// Says for five seconds that the machine's audio devices couldn't be
    /// read, and why.
    fn show_devices_not_listed(&mut self, error: &AudioDevicesError, cx: &mut Context<Self>) {
        let banner = Banner::new(BannerTone::Danger, messages::COULDNT_LIST_DEVICES)
            .body(messages::devices_not_listed(&error.text));
        self.show_timed(banner, cx);
    }

    /// Opens the volume of `user` in the open voice channel's call, under
    /// their tile in the grid.
    fn open_volume_in_grid(&mut self, user: &UserId, cx: &mut Context<Self>) {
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

    /// Opens the volume of the person `target` names where it says; the
    /// account's own opens nothing.
    fn open_volume(&mut self, target: VolumeTarget, cx: &mut Context<Self>) {
        if target.user == *self.account.user() {
            return;
        }
        self.volume = VolumeShown::Open(target);
        self.anchor_volume(cx);
            VolumePlace::Grid | VolumePlace::Video(_) => column.clear_anchor(cx),
        self.tile_menu = None;
        cx.notify();
    }

    /// Closes the open volume, which fades out where it floats.
    fn close_volume(&mut self, cx: &mut Context<Self>) {
        if let VolumeShown::Open(target) = mem::take(&mut self.volume) {
            self.volume = VolumeShown::Closing(target);
            self.anchor_volume(cx);
            cx.notify();
        if self.volume_open().is_some() {
            self.set_popover(None, cx);
        }
    }

    /// Floats the volume by the column's row it is for, open or fading
    /// out; one in the grid, and none, leave nothing by a row.
    fn anchor_volume(&self, cx: &mut Context<Self>) {
        let by_row = match self.volume.target().map(|target| &target.place) {
            Some(VolumePlace::Row(key)) => self.volume_anchoring(cx).map(|anchoring| (key.clone(), anchoring)),
            Some(VolumePlace::Grid) | None => None,
        };
        self.column.update(cx, |column, cx| match by_row {
            Some((key, anchoring)) => column.anchor(key, anchoring, cx),
            None => column.clear_anchor(cx),
        });
    }

    /// Drops the volume when the person it is for is no longer where it
    /// floats: under a row `entries` no longer lists, or in the grid of a
    /// call they left.
    fn close_gone_volume(&mut self, entries: &[ListEntry], cx: &mut Context<Self>) {
        let is_there = self.volume.target().is_none_or(|target| match &target.place {
            VolumePlace::Grid => self
        let is_there = self.volume_open().is_none_or(|target| match &target.place {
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
            .on_secondary_click(move |user, _, cx| {
            .pictures(pictures)
                // A shell already gone has no volume to open.
                drop(shell.update(cx, |shell, cx| shell.open_volume_in_grid(user, cx)));
                drop(shell.update(cx, |shell, cx| shell.open_volume_in_pane(id, VolumePlace::Grid, cx)));
                drop(in_grid.update(cx, |shell, cx| shell.open_volume_in_pane(id, VolumePlace::Grid, cx)));
            })
            .on_column_secondary_click(move |id, at, _, cx| {
                // A shell already gone has no volume to open.
                drop(in_column.update(cx, |shell, cx| {
                    shell.open_volume_in_pane(id, VolumePlace::Video(at), cx);
                }));
            })
            .on_tile_secondary_click(move |picture, at, _, cx| {
                // A shell already gone has no popover to open.
                drop(over_tile.update(cx, |shell, cx| shell.open_tile_menu(picture, at, cx)));
            });
        Some(match (self.volume.target(), self.volume_anchoring(cx)) {
            (Some(target), Some(anchoring)) if target.place == VolumePlace::Grid => {
                pane.anchor(&target.user, anchoring)
            }
            (Some(_) | None, _) => pane,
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
        let (closing, listing) = (shell.clone(), shell.clone());
        let name = self.profile.read(cx).profile().shown_name(user).to_owned();
        let card = ProfileCard::new(user.as_str().to_owned(), name).call(self.draw_call(cx));
        let audio = Popover::new("audio", card)
        self.receive_drawn_pictures(cx);
        let settings = Popover::new("call settings", card)
            .side(Side::Above)
            .width(foot_width())
            .fill_width()
            .open(matches!(self.audio_panel, AudioPanelShown::Open(_)))
            .open(self.call_settings.is_some())
            .open(self.call_settings().is_some())
            .on_close(move |_, cx| {
                // A shell already gone has no panel to close.
                drop(closing.update(cx, Self::close_call_settings));
            })
            .when_some(self.audio_panel.devices(), |audio, devices| {
                let settings = self.call.read(cx).audio();
                audio.child(AudioPanel::new(devices, settings, self.call.clone(), move |_, cx| {
            .when_some(self.call_settings.clone(), |settings, devices| {
            .when_some(self.call_settings().cloned(), |settings, devices| {
                settings.child(CallSettingsPanel::new(devices, self.call.clone(), move |_, cx| {
                    // A shell already gone has no devices to list.
                    drop(listing.update(cx, Self::list_devices_again));
                }))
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
                        .child(settings)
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
