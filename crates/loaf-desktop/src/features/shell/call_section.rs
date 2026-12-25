//! The call section of the account's call, as the profile card carries it.

use gpui::{App, Entity, SharedString, Window};
use loaf_core::calls::{AudioSettings, Call, CallConnection, CallStatus};
use loaf_core::ports::media_engine::MediaEncryption;

use super::call_toasts::MicrophoneTrouble;
use crate::bridge::ObservedCall;
use crate::ui::call_section::{AudioControl, CallControls, CallSection, CallStage, MicrophoneControl};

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

/// How the microphone of the call `status` holds stands, with `settings`
/// as they are: unusable while it is sent to nobody, else muted or live.
pub fn microphone_control(status: &CallStatus, settings: &AudioSettings) -> MicrophoneControl {
    if MicrophoneTrouble::of(status).is_some() {
        MicrophoneControl::Unusable
    } else if settings.muted {
        MicrophoneControl::Muted
    } else {
        MicrophoneControl::Live
    }
}

/// The section for `call`, in the voice channel named `channel`, whose
/// microphone stands as `microphone` says. Its mute mutes or unmutes
/// through `calls`, and its leave leaves the call through it, or abandons
/// the join; its audio settings control runs `on_audio`, and shows the
/// panel as `audio` says.
/// through `calls`, its camera control turns the camera on or off through
/// it, and its leave leaves the call through it, or abandons the join; its
/// call settings control runs `on_settings`, and is on while `settings_open`.
pub fn draw_call_section(
    call: &Call,
    channel: SharedString,
    microphone: MicrophoneControl,
    calls: Entity<ObservedCall>,
    audio: AudioControl,
    on_audio: impl Fn(&mut Window, &mut App) + 'static,
    settings_open: bool,
    on_settings: impl Fn(&mut Window, &mut App) + 'static,
) -> CallSection {
    let leaving = calls.clone();
    let controls = CallControls::new(microphone)
        .audio(audio)
        .on_mute(move |_, cx| {
    let (leaving, filming) = (calls.clone(), calls.clone());
    let (in_call, with_camera) = (calls.clone(), calls.clone());
    let camera = call.camera;
        CameraControl::from(camera),
            let calls = calls.read(cx);
            calls.set_muted(!calls.audio().muted);
        })
        .on_audio(on_audio)
        .on_leave(move |_, cx| {
            leaving.read(cx).leave(cx).detach();
        });
    CallSection::new(channel, CallStage::from(call.connection), controls)
        .encrypted(call.encryption == MediaEncryption::PerSender)
    .settings_open(settings_open);
}
