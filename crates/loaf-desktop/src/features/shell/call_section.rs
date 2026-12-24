//! The call section of the account's call, as the profile card carries it.

use gpui::{App, Entity, SharedString, Window};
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

/// The section for `call`, in the voice channel named `channel`, whose
/// microphone stands as `microphone` says. Its mute mutes or unmutes
/// through `calls`, and its leave leaves the call through it, or abandons
/// the join; its audio settings control runs `on_audio`, and is on while
/// `audio_open`.
pub fn draw_call_section(
    call: &Call,
    channel: SharedString,
    microphone: MicrophoneControl,
    calls: Entity<ObservedCall>,
    audio_open: bool,
    on_audio: impl Fn(&mut Window, &mut App) + 'static,
) -> CallSection {
    let leaving = calls.clone();
    let controls = CallControls::new(
        microphone,
        move |_, cx| {
            let calls = calls.read(cx);
            calls.set_muted(!calls.audio().muted);
        },
        on_audio,
        move |_, cx| {
            leaving.read(cx).leave(cx).detach();
        },
    )
    .audio_open(audio_open);
    CallSection::new(channel, CallStage::from(call.connection), controls).encrypted(call.encrypted)
}
