//! A voice channel in the content pane: its name under the speaker, over
//! the people in its call.

use gpui::{App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};
use loaf_core::rooms::{Channel, ChannelKind, Participant};

use crate::messages;
use crate::ui::list_row::{IconName, Lead};
use crate::ui::pane_header::PaneHeader;
use crate::ui::people_grid::{GridPerson, PeopleGrid};

/// The pane of a voice channel: who is in its call.
#[derive(IntoElement)]
pub struct VoicePane {
    /// The channel's name.
    name: SharedString,
    /// The people in its call, who joined first first.
    people: Vec<GridPerson>,
}

impl VoicePane {
    /// The pane of `channel`, showing the people in its call; nobody for a
    /// text channel, which has no call.
    pub fn new(channel: &Channel) -> Self {
        let in_call: &[Participant] = match &channel.kind {
            ChannelKind::Voice { in_call } => in_call,
            ChannelKind::Text => &[],
        };
        Self {
            name: channel.name.clone().into(),
            people: in_call.iter().map(GridPerson::from).collect(),
        }
    }
}

impl From<&Participant> for GridPerson {
    /// Someone in a call as the grid shows them.
    fn from(person: &Participant) -> Self {
        Self {
            id: person.user.as_str().to_owned().into(),
            name: person.name.clone().into(),
        }
    }
}

impl RenderOnce for VoicePane {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(PaneHeader::new(self.name).lead(Lead::Icon(IconName::Volume2)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(PeopleGrid::new(self.people, messages::NOBODY_IN_CALL)),
            )
    }
}
