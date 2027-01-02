//! A voice channel in the content pane: the speaker and its name, over the
//! people in its call, or over their video once anyone sends a picture.

use alloc::rc::Rc;

use gpui::{App, IntoElement, ParentElement as _, Pixels, Point, RenderOnce, SharedString, Styled as _, Window, div};
use loaf_core::calls::{Level, Picture, PictureId, PictureKind, PictureSender, Voice};
use loaf_core::rooms::{Channel, Participant};
use loaf_core::session::UserId;

use crate::messages;
use crate::ui::avatar::VoiceMark;
use crate::ui::icon::IconName;
use crate::ui::list_row::Lead;
use crate::ui::pane_header::PaneHeader;
use crate::ui::people_grid::{GridPerson, PeopleGrid};
use crate::ui::popover::Anchoring;
use crate::ui::text::{Text, TextStyle, Tone};
use crate::ui::theme::{SPACE_2, SPACE_4};
use crate::ui::video::{Fit, VideoFeed};
use crate::ui::video_grid::{ColumnEntry, VideoGrid, VideoTile};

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

/// What a right-click on a person beside the video runs, with who they
/// are and where in the window the pointer was.
type OnColumnSecondaryClick = Rc<dyn Fn(&UserId, Point<Pixels>, &mut Window, &mut App)>;

/// A picture someone in the call sends, as the pane draws it.
pub struct PanePicture {
    /// Who sends it, and what it shows.
    pub picture: Picture,
    /// Its frames; `None` for a picture the media engine has none for.
    pub feed: Option<VideoFeed>,
    /// How it sits in its tile.
    pub fit: Fit,
}

impl PanePicture {
    /// The tile of this picture, which `person` sends; a right-click on it
    /// runs `on_secondary_click`.
    fn tile(&self, person: &GridPerson, on_secondary_click: Option<&OnTileSecondaryClick>) -> VideoTile {
        let (name, voice) = match self.picture.kind {
            PictureKind::Camera => (person.name.clone(), person.voice),
            PictureKind::Screen => {
                let name = match self.picture.sender {
                    PictureSender::ThisDevice => messages::YOUR_SCREEN.into(),
                    PictureSender::AnotherDevice => messages::screen_of(&person.name).into(),
                };
                (name, VoiceMark::Quiet)
            }
        };
        // A picture with no frames stays on its avatar.
        let feed = self.feed.clone().unwrap_or_default();
        let id = self.picture.id;
        // People see their own camera as a mirror shows them.
        let mirrored = self.picture.sender == PictureSender::ThisDevice && self.picture.kind == PictureKind::Camera;
        let tile = VideoTile::new(id.get().to_string(), person.id.clone(), name, feed)
            .fit(self.fit)
            .mirrored(mirrored)
            .voice(voice);
        match on_secondary_click.cloned() {
            Some(handler) => tile.on_secondary_click(move |at, window, cx| handler(id, at, window, cx)),
            None => tile,
        }
    }
}

/// The share on the stage among `pictures`: the newest.
pub fn staged<'call>(pictures: impl IntoIterator<Item = &'call Picture>) -> Option<&'call Picture> {
    pictures
        .into_iter()
        .filter(|picture| picture.kind == PictureKind::Screen)
        .max_by_key(|picture| picture.id)
}

/// What the pane shows of a call's people.
enum Arranged {
    /// The video grid: someone sends a picture.
    Video(VideoGrid),
    /// The people alone: nobody sends one.
    People(Vec<GridPerson>),
}

impl Arranged {
    /// `people` and the `pictures` they send; the people alone when none
    /// of the pictures is sent by one of them. A screen share takes the
    /// stage, the newest when there are several, with everyone in the
    /// column, the sharer first. Without one, each camera is a tile and
    /// the people without one are in the column. A right-click on a tile
    /// runs `on_tile`.
    fn new(people: Vec<GridPerson>, pictures: &[PanePicture], on_tile: Option<&OnTileSecondaryClick>) -> Self {
        let is_sent_by = |shown: &PanePicture, person: &GridPerson| shown.picture.user.as_str() == person.id.as_ref();
        let sent: Vec<&PanePicture> = pictures
            .iter()
            .filter(|shown| people.iter().any(|person| is_sent_by(shown, person)))
            .collect();
        if sent.is_empty() {
            return Self::People(people);
        }
        let share = staged(sent.iter().map(|shown| &shown.picture)).and_then(|staged| {
            let shown = sent.iter().find(|shown| shown.picture.id == staged.id)?;
            let sharer = people.iter().find(|person| is_sent_by(shown, person))?;
            Some((sharer.id.clone(), shown.tile(sharer, on_tile)))
        });
        let seen = |person: GridPerson| {
            let camera = sent
                .iter()
                .filter(|shown| shown.picture.kind == PictureKind::Camera && is_sent_by(shown, &person))
                .max_by_key(|shown| shown.picture.id);
            match camera {
                Some(shown) => ColumnEntry::Tile(shown.tile(&person, on_tile)),
                None => ColumnEntry::Person(person),
            }
        };
        if let Some((sharer, stage)) = share {
            let (first, rest): (Vec<GridPerson>, Vec<GridPerson>) =
                people.into_iter().partition(|person| person.id == sharer);
            return Self::Video(VideoGrid::stage(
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
        Self::Video(VideoGrid::tiles(tiles, column))
    }
}

/// What floats over the pane.
pub enum Floating {
    /// By the person held, in the people grid.
    ByPerson(UserId, Anchoring),
    /// At the point of the window held, over the video.
    At(Point<Pixels>, Anchoring),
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
    /// The pictures the people in the call send.
    pictures: Vec<PanePicture>,
    /// What a right-click on a video tile runs.
    on_tile_secondary_click: Option<OnTileSecondaryClick>,
    /// What a right-click on a person beside the video runs.
    on_column_secondary_click: Option<OnColumnSecondaryClick>,
    /// What floats over the pane.
    floating: Option<Floating>,
    /// A line under the header, over the people.
    note: Option<SharedString>,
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
            pictures: Vec::new(),
            on_tile_secondary_click: None,
            on_column_secondary_click: None,
            floating: None,
            note: None,
        })
    }

    /// Says `words` in a line under the header, over the people.
    #[must_use]
    pub fn note(mut self, words: impl Into<SharedString>) -> Self {
        self.note = Some(words.into());
        self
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

    /// Runs `handler` with a person beside the video who is right-clicked,
    /// and where in the window the pointer was.
    #[must_use]
    pub fn on_column_secondary_click(
        mut self,
        handler: impl Fn(&UserId, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_column_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Floats `floating` over the pane.
    #[must_use]
    pub fn float(mut self, floating: Floating) -> Self {
        self.floating = Some(floating);
        self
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
        let (users, beside_video) = (self.users.clone(), self.users);
        let people = match Arranged::new(self.people, &self.pictures, self.on_tile_secondary_click.as_ref()) {
            Arranged::Video(video) => {
                let video = match self.on_column_secondary_click {
                    Some(handler) => video.on_person_secondary_click(move |id, at, window, cx| {
                        if let Some(user) = beside_video.iter().find(|user| user.as_str() == id.as_ref()) {
                            handler(user, at, window, cx);
                        }
                    }),
                    None => video,
                };
                match self.floating {
                    Some(Floating::At(point, anchoring)) => video.anchor(point, anchoring),
                    Some(Floating::ByPerson(_, _)) | None => video,
                }
                .into_any_element()
            }
            Arranged::People(people) => {
                let grid = PeopleGrid::new(people);
                let grid = match self.on_secondary_click {
                    Some(handler) => grid.on_secondary_click(move |id, window, cx| {
                        if let Some(user) = users.iter().find(|user| user.as_str() == id.as_ref()) {
                            handler(user, window, cx);
                        }
                    }),
                    None => grid,
                };
                match self.floating {
                    Some(Floating::ByPerson(user, anchoring)) => {
                        grid.anchor(user.as_str().to_owned().into(), anchoring)
                    }
                    Some(Floating::At(_, _)) | None => grid,
                }
                .into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name).lead(Lead::Icon(IconName::Volume2)))
            .children(self.note.map(|note| {
                // Inset as the header's name is.
                div()
                    .flex_none()
                    .px(SPACE_4)
                    .pb(SPACE_2)
                    .child(Text::new(TextStyle::Caption, note).tone(Tone::Muted))
            }))
            .child(div().flex_1().min_h_0().child(people))
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, WindowAppearance, div};

    use super::VoicePane;
    use crate::messages;
    use crate::test_support::{bounds, themed_window};

    /// An empty voice channel's pane, with the note it is given.
    struct Shown(Option<&'static str>);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use gpui::{ParentElement as _, Styled as _};

            let pane = VoicePane {
                name: "lounge".into(),
                people: Vec::new(),
                users: Vec::new(),
                on_secondary_click: None,
                pictures: Vec::new(),
                on_tile_secondary_click: None,
                on_column_secondary_click: None,
                floating: None,
                note: None,
            };
            div().size_full().child(match self.0 {
                Some(note) => pane.note(note),
                None => pane,
            })
        }
    }

    fn open<'cx>(cx: &'cx mut TestAppContext, note: Option<&'static str>) -> &'cx mut VisualTestContext {
        let (_, cx) = themed_window(cx, WindowAppearance::Light, |_, _| Shown(note));
        cx.run_until_parked();
        cx
    }

    #[gpui::test]
    fn a_note_is_drawn_between_the_header_and_the_people(cx: &mut TestAppContext) {
        let cx = open(cx, Some("no calls here"));
        let header = bounds(cx, "pane-header lounge");
        let note = bounds(cx, "text no calls here");
        let people = bounds(cx, &format!("text {}", messages::NOBODY_IN_CALL));
        assert!(note.top() >= header.bottom());
        assert!(people.top() >= note.bottom());
    }

    #[gpui::test]
    fn a_pane_without_a_note_draws_none(cx: &mut TestAppContext) {
        let cx = open(cx, None);
        assert!(cx.debug_bounds("text no calls here").is_none());
        bounds(cx, "pane-header lounge");
    }
}
