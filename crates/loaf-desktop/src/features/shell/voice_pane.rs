//! A voice channel in the content pane: the speaker and its name, over the
//! people in its call.
//! the people in its call, or over their video once anyone sends a
//! picture.

use alloc::rc::Rc;

use gpui::{
    AnyElement, App, IntoElement, ParentElement as _, Pixels, Point, RenderOnce, SharedString, Styled as _, Window,
    div, prelude::FluentBuilder as _,
};
use loaf_core::calls::{Level, Picture, PictureId, PictureKind, Voice};
use loaf_core::rooms::{Channel, Participant};
use loaf_core::session::UserId;

use crate::ui::avatar::VoiceMark;
use crate::ui::list_row::{IconName, Lead};
use crate::ui::pane_header::PaneHeader;
use crate::ui::people_grid::{GridPerson, PeopleGrid};
use crate::ui::popover::Anchoring;
use crate::ui::video::{Fit, VideoFeed};
use crate::ui::video_grid::{ColumnEntry, GridTile, VideoGrid};

/// What a right-click on a person runs, with who they are.
type OnSecondaryClick = Rc<dyn Fn(&UserId, &mut Window, &mut App)>;

impl From<&Voice> for VoiceMark {
    /// How an avatar marks `voice`: someone muted is never marked as
    /// speaking.
    fn from(voice: &Voice) -> Self {
        match (voice.muted, voice.speaking) {
            (true, _) => Self::Muted,
            (false, Some(level)) => Self::Speaking(Level::percent(level)),
            (false, None) => Self::Quiet,
        }
    }
}

/// What a right-click on a video tile runs, with its picture and where in
/// the window the pointer was.
type OnTileSecondaryClick = Rc<dyn Fn(PictureId, Point<Pixels>, &mut Window, &mut App)>;

/// What a right-click on a person beside the video runs, with their user
/// id and where in the window the pointer was.
type OnColumnSecondaryClick = Rc<dyn Fn(&SharedString, Point<Pixels>, &mut Window, &mut App)>;

/// A picture someone in the call sends, as the pane draws it.
pub struct PanePicture {
    /// Who sends it, and what it shows.
    pub picture: Picture,
    /// Its frames.
    pub feed: VideoFeed,
    /// How it sits in its tile.
    pub fit: Fit,
}

impl PanePicture {
    /// What the grid calls this picture's tile.
    fn tile_id(&self) -> SharedString {
        self.picture.id.get().to_string().into()
    }

    /// The tile of this picture, which `person` sends.
    fn tile(&self, person: &GridPerson) -> GridTile {
        let (name, speaking, muted) = match self.picture.kind {
            PictureKind::Camera => (person.name.clone(), person.speaking, person.muted),
            PictureKind::Screen => (messages::screen_of(&person.name).into(), None, false),
        };
        GridTile {
            id: self.tile_id(),
            person: person.id.clone(),
            name,
            feed: self.feed.clone(),
            fit: self.fit,
            // People see their own camera as a mirror shows them.
            mirrored: self.picture.own && self.picture.kind == PictureKind::Camera,
            speaking,
            muted,
        }
    }
}

/// The video grid of `people` and the `pictures` they send; the people
/// back when none of the pictures is sent by one of them. A screen share takes the
/// stage, the newest when there are several, with everyone in the column,
/// the sharer first. Without one, each camera is a tile and the people
/// without one are in the column.
fn arrange(people: Vec<GridPerson>, pictures: &[PanePicture]) -> Result<VideoGrid, Vec<GridPerson>> {
    let is_sent_by_one = |shown: &PanePicture| {
        people
            .iter()
            .any(|person| person.id.as_ref() == shown.picture.user.as_str())
    };
    if !pictures.iter().any(is_sent_by_one) {
        return Err(people);
    }
    let sent_by = |person: &GridPerson, kind: PictureKind| {
        pictures
            .iter()
            .filter(|shown| shown.picture.kind == kind && shown.picture.user.as_str() == person.id.as_ref())
            .max_by_key(|shown| shown.picture.id)
    };
    let share = people
        .iter()
        .filter_map(|person| Some((person, sent_by(person, PictureKind::Screen)?)))
        .max_by_key(|(_, shown)| shown.picture.id)
        .map(|(sharer, shown)| (sharer.id.clone(), shown.tile(sharer)));
    let seen = |person: GridPerson| match sent_by(&person, PictureKind::Camera) {
        Some(shown) => ColumnEntry::Tile(shown.tile(&person)),
        None => ColumnEntry::Person(person),
    };
    if let Some((sharer, stage)) = share {
        let (first, rest): (Vec<GridPerson>, Vec<GridPerson>) =
            people.into_iter().partition(|person| person.id == sharer);
        return Ok(VideoGrid::stage(
            stage,
            first.into_iter().chain(rest).map(seen).collect(),
        ));
    }
    let (mut tiles, mut column) = (Vec::new(), Vec::new());
    for person in people {
        match seen(person) {
            ColumnEntry::Tile(tile) => tiles.push(tile),
            entry @ ColumnEntry::Person(_) => column.push(entry),
        }
    }
    Ok(VideoGrid::tiles(tiles, column))
}

/// The pane of a voice channel: who is in its call.
#[derive(IntoElement)]
pub struct VoicePane {
    /// The channel's name.
    name: SharedString,
    /// The people in its call, who joined first first.
    people: Vec<GridPerson>,
    /// Who each of them is, in the same order.
    users: Vec<UserId>,
    /// What a right-click on a person runs.
    on_secondary_click: Option<OnSecondaryClick>,
    /// The person something floats by, and what anchors it to them.
    anchored: Option<(SharedString, Anchoring)>,
    /// The pictures the people in the call send.
    pictures: Vec<PanePicture>,
    /// What a right-click on a video tile runs.
    on_tile_secondary_click: Option<OnTileSecondaryClick>,
    /// What a right-click on a person beside the video runs.
    on_column_secondary_click: Option<OnColumnSecondaryClick>,
    /// Where in the window something floats over the video, and what
    /// anchors it there.
    anchored_at: Option<(Point<Pixels>, Anchoring)>,
}

impl VoicePane {
    /// The pane of `channel`, showing the people in its call; `None` for a
    /// channel with no call the account is in.
    pub fn of(channel: &Channel) -> Option<Self> {
        let in_call = channel.in_call()?;
        Some(Self {
            name: channel.name.clone().into(),
            people: in_call.iter().map(GridPerson::from).collect(),
            users: in_call.iter().map(|person| person.user.clone()).collect(),
            on_secondary_click: None,
            anchored: None,
            pictures: Vec::new(),
            on_tile_secondary_click: None,
            on_column_secondary_click: None,
            anchored_at: None,
        })
    }

    /// Shows who is speaking and who is muted, as `voices` has it.
    #[must_use]
    pub fn voices(mut self, voices: &[Voice]) -> Self {
        for (person, user) in self.people.iter_mut().zip(&self.users) {
            if let Some(voice) = voices.iter().find(|voice| voice.user == *user) {
                person.voice = VoiceMark::from(voice);
            }
        }
        self
    }

    /// Runs `handler` with the person who is right-clicked.
    #[must_use]
    pub fn on_secondary_click(mut self, handler: impl Fn(&UserId, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Makes `user` the anchor of what `anchoring` floats by them.
    #[must_use]
    pub fn anchor(mut self, user: &UserId, anchoring: Anchoring) -> Self {
        self.anchored = Some((user.as_str().to_owned().into(), anchoring));
        self
    }

    /// Shows the video of `pictures`, which people in the call send, in
    /// place of the people alone.
    #[must_use]
    pub fn pictures(mut self, pictures: Vec<PanePicture>) -> Self {
        self.pictures = pictures;
        self
    }

    /// Runs `handler` with the picture of a video tile that is
    /// right-clicked, and where in the window the pointer was.
    #[must_use]
    pub fn on_tile_secondary_click(
        mut self,
        handler: impl Fn(PictureId, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_tile_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Runs `handler` with the user id of a person beside the video who
    /// is right-clicked, and where in the window the pointer was.
    #[must_use]
    pub fn on_column_secondary_click(
        mut self,
        handler: impl Fn(&SharedString, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_column_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Makes `point` in the window the anchor of what `anchoring` floats
    /// over the video.
    #[must_use]
    pub fn anchor_at(mut self, point: Point<Pixels>, anchoring: Anchoring) -> Self {
        self.anchored_at = Some((point, anchoring));
        self
    }

    /// The people in the call, each opening what their right-click runs.
    fn draw_people(
        people: Vec<GridPerson>,
        on_secondary_click: Option<OnSecondaryClick>,
        anchored: Option<(SharedString, Anchoring)>,
    ) -> AnyElement {
        PeopleGrid::new(people, messages::NOBODY_IN_CALL)
            .when_some(on_secondary_click, |grid, handler| {
                grid.on_secondary_click(move |id, window, cx| handler(id, window, cx))
            })
            .when_some(anchored, |grid, (id, anchoring)| grid.anchor(id, anchoring))
            .into_any_element()
    }
}

impl From<&Participant> for GridPerson {
    /// Someone in a call as the grid shows them, silent until their voice
    /// is known.
    fn from(person: &Participant) -> Self {
        Self {
            id: person.user.as_str().to_owned().into(),
            name: person.name.clone().into(),
            voice: VoiceMark::Quiet,
        }
    }
}

impl RenderOnce for VoicePane {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let users = self.users;
        let grid = PeopleGrid::new(self.people)
            .when_some(self.on_secondary_click, |grid, handler| {
                grid.on_secondary_click(move |id, window, cx| {
                    if let Some(user) = users.iter().find(|user| user.as_str() == id.as_ref()) {
                        handler(user, window, cx);
                    }
                })
            })
            .when_some(self.anchored, |grid, (id, anchoring)| grid.anchor(id, anchoring));
                .when_some(on_column, |video, handler| {
                    video.on_person_secondary_click(move |id, at, window, cx| handler(id, at, window, cx))
                })
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name).lead(Lead::Icon(IconName::Volume2)))
            .child(div().flex_1().min_h_0().child(people))
    }
}
