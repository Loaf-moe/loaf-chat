//! The call section of the account's call, as the profile card carries it.

use gpui::{App, Entity, SharedString, Window};
use loaf_core::calls::{Call, CallConnection, CallSettings, CallStatus, CameraState};
use loaf_core::ports::media_engine::MediaEncryption;

use super::call_toasts::MicrophoneTrouble;
use crate::bridge::ObservedCall;
use crate::ui::call_section::{
    CallControls, CallSection, CallStage, CameraControl, MicrophoneControl, SettingsControl,
};

impl From<&CameraState> for CameraControl {
    /// The camera control of a camera that stands as `camera` says.
    fn from(camera: &CameraState) -> Self {
        match camera {
            CameraState::Off { unseen: _ } => Self::Off,
            CameraState::Starting => Self::Starting,
            CameraState::On => Self::On,
        }
    }
}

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
pub fn microphone_control(status: &CallStatus, settings: &CallSettings) -> MicrophoneControl {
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
/// through `calls`, its camera control turns the camera on or off through
/// it, and its leave leaves the call through it, or abandons the join; its
/// call settings control runs `on_settings`, and shows the panel as
/// `settings` says.
pub fn draw_call_section(
    call: &Call,
    channel: SharedString,
    microphone: MicrophoneControl,
    calls: Entity<ObservedCall>,
    settings: SettingsControl,
    on_settings: impl Fn(&mut Window, &mut App) + 'static,
) -> CallSection {
    let (in_call, with_camera) = (calls.clone(), calls.clone());
    let camera = CameraControl::from(&call.camera);
    let controls = CallControls::new(microphone, camera)
        .settings(settings)
        .on_mute(move |_, cx| {
            let calls = calls.read(cx);
            calls.set_muted(!calls.settings().muted);
        })
        .on_camera(move |_, cx| {
            let calls = with_camera.read(cx);
            match camera {
                CameraControl::Off => calls.turn_camera_on(),
                CameraControl::On => calls.turn_camera_off(),
                // Its control is disabled.
                CameraControl::Starting => {}
            }
        })
        .on_settings(on_settings)
        .on_leave(move |_, cx| {
            in_call.read(cx).leave(cx).detach();
        });
    CallSection::new(channel, CallStage::from(call.connection), controls)
        .encrypted(call.encryption == MediaEncryption::PerSender)
}
