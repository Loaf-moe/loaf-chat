//! A voice channel in the content pane: the speaker and its name, over the
//! people in its call.

use alloc::rc::Rc;

use gpui::{
    App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use loaf_core::calls::{Level, Voice};
use loaf_core::rooms::{Channel, Participant};

use crate::ui::list_row::{IconName, Lead};
use crate::ui::pane_header::PaneHeader;
use crate::ui::people_grid::{GridPerson, PeopleGrid};
use crate::ui::popover::Anchoring;

/// What a right-click on a person runs, with their user id.
type OnSecondaryClick = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The pane of a voice channel: who is in its call.
#[derive(IntoElement)]
pub struct VoicePane {
    /// The channel's name.
    name: SharedString,
    /// The people in its call, who joined first first.
    people: Vec<GridPerson>,
    /// What a right-click on a person runs.
    on_secondary_click: Option<OnSecondaryClick>,
    /// The person something floats by, and what anchors it to them.
    anchored: Option<(SharedString, Anchoring)>,
}

impl VoicePane {
    /// The pane of `channel`, showing the people in its call; `None` for a
    /// channel with no call the account is in.
    pub fn of(channel: &Channel) -> Option<Self> {
        Some(Self {
            name: channel.name.clone().into(),
            people: channel.in_call()?.iter().map(GridPerson::from).collect(),
            on_secondary_click: None,
            anchored: None,
        })
    }

    /// Shows who is speaking and who is muted, as `voices` has it.
    #[must_use]
    pub fn voices(mut self, voices: &[Voice]) -> Self {
        for person in &mut self.people {
            if let Some(voice) = voices.iter().find(|voice| voice.user.as_str() == person.id.as_ref()) {
                person.speaking = voice.speaking.map(Level::percent);
                person.muted = voice.muted;
            }
        }
        self
    }

    /// Runs `handler` with the user id of a person who is right-clicked.
    #[must_use]
    pub fn on_secondary_click(mut self, handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.on_secondary_click = Some(Rc::new(handler));
        self
    }

    /// Makes the person whose user id is `id` the anchor of what
    /// `anchoring` floats by them.
    #[must_use]
    pub fn anchor(mut self, id: SharedString, anchoring: Anchoring) -> Self {
        self.anchored = Some((id, anchoring));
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
            speaking: None,
            muted: false,
        }
    }
}

impl RenderOnce for VoicePane {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let grid = PeopleGrid::new(self.people, messages::NOBODY_IN_CALL)
            .when_some(self.on_secondary_click, |grid, handler| {
                grid.on_secondary_click(move |id, window, cx| handler(id, window, cx))
            })
            .when_some(self.anchored, |grid, (id, anchoring)| grid.anchor(id, anchoring));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name).lead(Lead::Icon(IconName::Volume2)))
            .child(div().flex_1().min_h_0().child(grid))
    }
}
