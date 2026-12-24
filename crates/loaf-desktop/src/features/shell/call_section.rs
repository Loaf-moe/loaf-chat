//! The call section of the account's call, as the profile card carries it.

use gpui::{Entity, SharedString};
use loaf_core::calls::{Call, CallConnection};
use loaf_core::ports::media_engine::MediaEncryption;

use crate::bridge::ObservedCall;
use crate::ui::call_section::{CallControls, CallSection, CallStage, MicrophoneControl};

impl From<CallConnection> for CallStage {
    /// A call whose connection is being made again is still joined: the
    /// lost connection has a toast of its own.
    fn from(connection: CallConnection) -> Self {
        match connection {
            CallConnection::Joining => Self::Joining,
            CallConnection::Connected | CallConnection::Reconnecting => Self::Joined,
        }
    }
}

/// The section for `call`, in the voice channel named `channel`. Its leave
/// leaves the call through `calls`, or abandons the join.
pub fn draw_call_section(call: &Call, channel: SharedString, calls: Entity<ObservedCall>) -> CallSection {
    let controls = CallControls::new(
        MicrophoneControl::Live,
        |_, _| {},
        |_, _| {},
        move |_, cx| {
            calls.read(cx).leave(cx).detach();
        },
    );
    CallSection::new(channel, CallStage::from(call.connection), controls).encrypted(call.encrypted)
}
