//! The call section of the account's call, as the profile card carries it.

use gpui::{App, Entity, SharedString};
use loaf_core::calls::{
    Call, CallConnection, CallSettings, CallStatus, CameraState, ScreenSharing, ShareState, Unshareable,
};
use loaf_core::ports::media_engine::MediaEncryption;

use super::call_toasts::MicrophoneTrouble;
use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::call_section::{
    CallControls, CallSection, CallStage, CameraControl, MicrophoneControl, OnPress, SettingsControl, ShareControl,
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

impl ShareControl {
    /// The share control of a share that stands as `share` says, on a
    /// machine whose screen can or can't be shared, as `sharing` says.
    fn new(share: &ShareState, sharing: ScreenSharing) -> Self {
        match (sharing, share) {
            (ScreenSharing::Unavailable(why), _) => Self::Unavailable {
                why: match why {
                    Unshareable::SignedOut => messages::SIGNED_OUT_SHARE.into(),
                    Unshareable::NoX11Session => messages::NO_X11_SESSION.into(),
                    Unshareable::NoXExtension { name } => messages::no_x_extension(&name).into(),
                    Unshareable::NoGpuExport => messages::NO_GPU_EXPORT.into(),
                    Unshareable::NoEncoder { device } => messages::no_share_encoder(&device).into(),
                    Unshareable::XServer { failure } => messages::x_server_failed(&failure).into(),
                },
            },
            (ScreenSharing::Available, ShareState::Off { unshared: _ }) => Self::Off,
            (ScreenSharing::Available, ShareState::Starting) => Self::Starting,
            (ScreenSharing::Available, ShareState::On { showing: _, paused: _ }) => Self::Sharing,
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

/// The panels a call section's controls open.
pub struct SectionPanels {
    /// How the call settings panel stands.
    pub settings: SettingsControl,
    /// Opens or closes the call settings panel.
    pub on_settings: OnPress,
    /// Opens or closes the share settings panel.
    pub on_share_settings: OnPress,
}

/// The section for `call`, in the voice channel named `channel`, whose
/// microphone stands as `microphone` says. Its mute mutes or unmutes
/// through `calls`, its camera control turns the camera on or off through
/// it, its share control shares the screen through it, and its leave
/// leaves the call through it, or abandons the join. Its call settings
/// control and, while the screen is shared, its share control open what
/// `panels` says.
pub fn draw_call_section(
    call: &Call,
    channel: SharedString,
    microphone: MicrophoneControl,
    calls: Entity<ObservedCall>,
    panels: SectionPanels,
    cx: &App,
) -> CallSection {
    let SectionPanels {
        settings,
        on_settings,
        on_share_settings,
    } = panels;
    let (in_call, with_camera, with_share) = (calls.clone(), calls.clone(), calls.clone());
    let camera = CameraControl::from(&call.camera);
    let share = ShareControl::new(&call.share, calls.read(cx).screen_sharing());
    let controls = CallControls::new(microphone, camera, share.clone())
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
        .on_share(move |window, cx| match &share {
            ShareControl::Off => with_share.read(cx).share_screen(),
            ShareControl::Sharing => on_share_settings(window, cx),
            // Its control is disabled.
            ShareControl::Starting | ShareControl::Unavailable { why: _ } => {}
        })
        .on_settings(on_settings)
        .on_leave(move |_, cx| {
            in_call.read(cx).leave(cx).detach();
        });
    CallSection::new(channel, CallStage::from(call.connection), controls)
        .encrypted(call.encryption == MediaEncryption::PerSender)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_screen_that_cant_be_shared_says_why() {
        let off = ShareState::Off { unshared: None };
        for (why, words) in [
            (Unshareable::SignedOut, messages::SIGNED_OUT_SHARE.to_owned()),
            (Unshareable::NoX11Session, messages::NO_X11_SESSION.to_owned()),
            (
                Unshareable::NoXExtension {
                    name: "DAMAGE".to_owned(),
                },
                messages::no_x_extension("DAMAGE"),
            ),
            (Unshareable::NoGpuExport, messages::NO_GPU_EXPORT.to_owned()),
            (
                Unshareable::NoEncoder {
                    device: "/dev/dri/renderD128".to_owned(),
                },
                messages::no_share_encoder("/dev/dri/renderD128"),
            ),
            (
                Unshareable::XServer {
                    failure: "X11 Setup: its screen is 30 bits deep".to_owned(),
                },
                messages::x_server_failed("X11 Setup: its screen is 30 bits deep"),
            ),
        ] {
            assert_eq!(
                ShareControl::new(&off, ScreenSharing::Unavailable(why)),
                ShareControl::Unavailable { why: words.into() }
            );
        }
    }
}
