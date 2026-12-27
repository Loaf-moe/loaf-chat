//! What the account's call says in toasts: that its connection dropped,
//! each error a change brings, why its microphone can't be used, and whose
//! devices its key missed.

use gpui::SharedString;
use loaf_core::calls::{
    CallConnection, CallError, CallStage, CallStatus, CameraError, CameraState, DeviceSwitch, NotHeard, NotSeen,
    NotShared, Playback, ShareFailure, SharePhase,
};
use loaf_core::rooms::RoomId;
use loaf_core::session::UserId;

use crate::messages;
use crate::platform::device_access::GuardedDevice;
use crate::ui::banner::{Banner, BannerTone};

/// The banner that says the call's connection dropped and is being made
/// again; `None` when `status` is anything else.
pub fn lost_connection_banner(status: &CallStatus) -> Option<Banner> {
    match status {
        CallStatus::Active(call) => (call.connection == CallConnection::Reconnecting)
            .then(|| Banner::new(BannerTone::Warning, messages::LOST_CONNECTION).body(messages::RECONNECTING)),
        CallStatus::None
        | CallStatus::Ended {
            room: _,
            error: _,
            during: _,
        } => None,
    }
}

/// The notice for a call whose sound dropped out, for as long as the media
/// engine tries to play it again; `None` while it plays, and outside a
/// call.
pub fn lost_playback_banner(status: &CallStatus) -> Option<Banner> {
    match status {
        CallStatus::Active(call) => match &call.playback {
            Playback::Playing => None,
            Playback::Lost => {
                Some(Banner::new(BannerTone::Info, messages::SOUND_DROPPED_OUT).body(messages::RECONNECTING))
            }
        },
        CallStatus::None
        | CallStatus::Ended {
            room: _,
            error: _,
            during: _,
        } => None,
    }
}

/// Something that went wrong with the account's call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFailure {
    /// The voice channel's room.
    room: RoomId,
    /// What the error did to the call.
    effect: FailureEffect,
    /// What went wrong.
    error: CallError,
}

/// What an error did to a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureEffect {
    /// The call couldn't be joined.
    NotJoined,
    /// The call the account was in ended.
    Ended,
    /// The people on one backend can't be heard; the call goes on.
    Unheard,
}

impl From<CallStage> for FailureEffect {
    /// What an error that ends a call at `stage` does to it.
    fn from(stage: CallStage) -> Self {
        match stage {
            CallStage::Joining => Self::NotJoined,
            CallStage::Joined => Self::Ended,
        }
    }
}

impl CallFailure {
    /// What went wrong when the call's status went from `before` to `now`:
    /// the error that ended it, or each error `now` has in `unheard` that
    /// `before` hadn't.
    pub fn between(before: &CallStatus, now: &CallStatus) -> Vec<Self> {
        match (before, now) {
            (_, CallStatus::None) => Vec::new(),
            (_, CallStatus::Ended { room, error, during }) => vec![Self {
                room: room.clone(),
                effect: (*during).into(),
                error: error.clone(),
            }],
            (CallStatus::Active(earlier), CallStatus::Active(call)) if earlier.room == call.room => {
                newly_unheard(&call.room, &earlier.unheard, &call.unheard)
            }
            (_, CallStatus::Active(call)) => newly_unheard(&call.room, &[], &call.unheard),
        }
    }

    /// The voice channel's room.
    pub const fn room(&self) -> &RoomId {
        &self.room
    }

    /// The red banner that says what went wrong in the call of the voice
    /// channel named `channel`.
    pub fn banner(&self, channel: &str) -> Banner {
        let title = match self.effect {
            FailureEffect::NotJoined => messages::couldnt_join(channel).into(),
            FailureEffect::Ended => SharedString::from(messages::CALL_ENDED),
            FailureEffect::Unheard => messages::CANT_HEAR_EVERYONE.into(),
        };
        Banner::new(BannerTone::Danger, title).body(messages::call_error(channel, &self.error))
    }
}

/// Why the call's microphone can't be used: it is sent to nobody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicrophoneTrouble {
    /// The operating system refused this app the microphone.
    Refused,
    /// The machine has no input to capture from.
    NoInput,
    /// The machine's input couldn't be opened.
    InputNotOpened {
        /// The media engine's own text.
        text: String,
    },
    /// The call's own backend can't be connected, for this reason.
    NoBackend(CallError),
    /// The backend at `host` didn't take it.
    NotSent {
        /// The host of the backend's `LiveKit` server.
        host: String,
        /// The media engine's own text.
        text: String,
    },
    /// It dropped out, while the media engine captures it again.
    DroppedOut,
}

impl MicrophoneTrouble {
    /// Why the microphone of the call `status` holds can't be used; `None`
    /// when it can, and outside a call.
    pub fn of(status: &CallStatus) -> Option<Self> {
        match status {
            CallStatus::Active(call) => call.unsent.iter().find_map(|why| Self::try_from(why).ok()),
            CallStatus::None
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => None,
        }
    }

    /// The banner that says so, for as long as it lasts. `channel` is the
    /// voice channel's name.
    pub fn banner(&self, channel: &str) -> Banner {
        match self {
            Self::Refused => {
                let banner =
                    Banner::new(BannerTone::Warning, messages::MICROPHONE_BLOCKED).body(messages::MICROPHONE_REFUSED);
                match GuardedDevice::Microphone.settings() {
                    Some(settings) => banner.action(messages::OPEN_SETTINGS, move |_, cx| cx.open_url(settings)),
                    None => banner,
                }
            }
            Self::NoInput => {
                Banner::new(BannerTone::Warning, messages::NO_MICROPHONE).body(messages::NO_INPUT_DEVICE_HERE)
            }
            Self::InputNotOpened { text } => {
                Banner::new(BannerTone::Danger, messages::CANT_BE_HEARD).body(messages::input_not_opened(text))
            }
            Self::NoBackend(error) => {
                Banner::new(BannerTone::Danger, messages::CANT_BE_HEARD).body(messages::call_error(channel, error))
            }
            Self::NotSent { host, text } => {
                Banner::new(BannerTone::Danger, messages::CANT_BE_HEARD).body(messages::microphone_not_sent(host, text))
            }
            Self::DroppedOut => {
                Banner::new(BannerTone::Info, messages::MICROPHONE_DROPPED_OUT).body(messages::RECONNECTING)
            }
        }
    }
}

/// The microphone is sent: only a key missed some people, who alone don't
/// hear it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicrophoneSent;

impl TryFrom<&NotHeard> for MicrophoneTrouble {
    type Error = MicrophoneSent;

    /// What `why`, which keeps this device from being heard, says of the
    /// microphone.
    fn try_from(why: &NotHeard) -> Result<Self, MicrophoneSent> {
        match why {
            NotHeard::Backend(error) => Ok(Self::NoBackend(error.clone())),
            NotHeard::MicrophoneRefused => Ok(Self::Refused),
            NotHeard::NoInputDevice => Ok(Self::NoInput),
            NotHeard::InputNotOpened { text } => Ok(Self::InputNotOpened { text: text.clone() }),
            NotHeard::MicrophoneNotSent { host, text } => Ok(Self::NotSent {
                host: host.clone(),
                text: text.clone(),
            }),
            NotHeard::MicrophoneInterrupted => Ok(Self::DroppedOut),
            NotHeard::KeysNotSent { people: _, cause: _ } => Err(MicrophoneSent),
        }
    }
}

/// Why the call's camera can't be used for as long as the system's
/// settings stay as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraTrouble {
    /// The operating system refused this app the camera.
    Refused,
}

impl CameraTrouble {
    /// Why the camera of the call `status` holds can't be used; `None`
    /// when it can or may the next time, and outside a call.
    pub fn of(status: &CallStatus) -> Option<Self> {
        match status {
            CallStatus::Active(call) => match &call.camera {
                CameraState::Off { unseen } => unseen.as_ref().and_then(Self::from_unseen),
                CameraState::Starting | CameraState::On => None,
            },
            CallStatus::None
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => None,
        }
    }

    /// What `why`, which keeps this device from being seen, says of the
    /// camera for as long as it lasts; `None` for a reason that may be
    /// gone the next time the camera is turned on.
    pub fn from_unseen(why: &NotSeen) -> Option<Self> {
        (*why == NotSeen::Camera(CameraError::AccessRefused)).then_some(Self::Refused)
    }

    /// The banner that says so, for as long as it lasts.
    pub fn banner(self) -> Banner {
        match self {
            Self::Refused => {
                let banner = Banner::new(BannerTone::Warning, messages::CAMERA_BLOCKED).body(messages::CAMERA_REFUSED);
                match GuardedDevice::Camera.settings() {
                    Some(settings) => banner.action(messages::OPEN_SETTINGS, move |_, cx| cx.open_url(settings)),
                    None => banner,
                }
            }
        }
    }
}

/// The banner that says the call's camera isn't seen for `why`. `channel`
/// is the voice channel's name.
pub fn camera_banner(why: &NotSeen, channel: &str) -> Banner {
    let didnt_start = |body: String| Banner::new(BannerTone::Danger, messages::CAMERA_DIDNT_START).body(body);
    match why {
        NotSeen::Camera(CameraError::AccessRefused) => CameraTrouble::Refused.banner(),
        NotSeen::Camera(CameraError::NoCamera) => {
            Banner::new(BannerTone::Warning, messages::NO_CAMERA).body(messages::NO_CAMERA_HERE)
        }
        NotSeen::Camera(
            error @ (CameraError::AccessUnanswered
            | CameraError::AccessNotAsked { text: _ }
            | CameraError::UnusableFrameSize {
                camera: _,
                width: _,
                height: _,
                stride: _,
            }
            | CameraError::SessionRefused { camera: _, part: _ }
            | CameraError::NotPermitted { path: _ }
            | CameraError::InUse { camera: _ }
            | CameraError::Disconnected { camera: _ }
            | CameraError::WrongFormat { camera: _, format: _ }
            | CameraError::Failed {
                camera: _,
                step: _,
                code: _,
                text: _,
            }
            | CameraError::ShortFrame {
                camera: _,
                bytes: _,
                whole: _,
            }
            | CameraError::StoppedWithoutError { camera: _ }
            | CameraError::ThreadNotStarted { camera: _, text: _ }
            | CameraError::CaptureLost
            | CameraError::NotEncoded { message: _ }),
        ) => didnt_start(messages::camera_error(error)),
        NotSeen::BackendUnreachable { host } => didnt_start(messages::backend_unreachable(host)),
        NotSeen::CameraNotSent { host, text } => didnt_start(messages::camera_not_sent(host, text)),
        NotSeen::CameraNotSentAgain { host } => didnt_start(messages::camera_not_sent_again(host)),
        NotSeen::Backend(error) => didnt_start(messages::call_error(channel, error)),
    }
}

/// The banner that says why the call's screen share failed: one that was
/// sent stopped, and one that was starting didn't start. `channel` is the
/// voice channel's name.
pub fn share_banner(failure: &ShareFailure, channel: &str) -> Banner {
    let title = match failure.during {
        SharePhase::Running => messages::SHARE_STOPPED,
        SharePhase::Starting => messages::SHARE_DIDNT_START,
    };
    let body = match &failure.why {
        NotShared::Capture(error) => messages::share_error(error),
        NotShared::BackendUnreachable { host } => messages::backend_unreachable(host),
        NotShared::ShareNotSent { host, text } => messages::share_not_sent(host, text),
        NotShared::ShareNotSentAgain { host } => messages::share_not_sent_again(host),
        NotShared::Backend(error) => messages::call_error(channel, error),
    };
    Banner::new(BannerTone::Danger, title).body(body)
}

/// The people whose devices the call's key didn't reach: they hear
/// silence from this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeysMissed {
    /// Whose devices.
    people: Vec<UserId>,
}

impl KeysMissed {
    /// Each set of people the key is missing as the call's status goes from
    /// `before` to `now` that it wasn't missing before, or was missing in
    /// another call.
    pub fn between(before: &CallStatus, now: &CallStatus) -> Vec<Self> {
        let earlier = match (before, now) {
            (CallStatus::Active(earlier), CallStatus::Active(call)) if earlier.room == call.room => {
                earlier.unsent.as_slice()
            }
            (
                CallStatus::None
                | CallStatus::Active(_)
                | CallStatus::Ended {
                    room: _,
                    error: _,
                    during: _,
                },
                _,
            ) => &[],
        };
        let unsent = match now {
            CallStatus::Active(call) => call.unsent.as_slice(),
            CallStatus::None
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => &[],
        };
        unsent
            .iter()
            .filter(|why| !earlier.contains(why))
            .filter_map(|why| match why {
                NotHeard::KeysNotSent { people, cause: _ } => Some(Self { people: people.clone() }),
                NotHeard::Backend(_)
                | NotHeard::MicrophoneRefused
                | NotHeard::NoInputDevice
                | NotHeard::InputNotOpened { text: _ }
                | NotHeard::MicrophoneInterrupted
                | NotHeard::MicrophoneNotSent { host: _, text: _ } => None,
            })
            .collect()
    }

    /// The red banner that names them; `person_name` gives a person's
    /// name.
    pub fn banner(&self, person_name: impl Fn(&UserId) -> String) -> Banner {
        let names: Vec<String> = self.people.iter().map(person_name).collect();
        Banner::new(BannerTone::Danger, messages::NOT_EVERYONE_HEARS).body(messages::keys_missed(&names))
    }
}

/// The banner that says which device the call moved to by itself, and why.
pub fn switch_banner(switch: &DeviceSwitch) -> Banner {
    match switch {
        DeviceSwitch::FellBack {
            direction: _,
            gone,
            now,
        } => Banner::new(BannerTone::Info, messages::device_disconnected(gone)).body(messages::using_device(now)),
        DeviceSwitch::Returned { direction: _, device } => {
            Banner::new(BannerTone::Info, messages::device_returned(device)).body(messages::using_device(device))
        }
    }
}

/// A failure of `room`'s call for each error in `now` beyond those in
/// `before`; two backends can fail with equal errors, and each counts.
fn newly_unheard(room: &RoomId, before: &[CallError], now: &[CallError]) -> Vec<CallFailure> {
    let mut known: Vec<&CallError> = before.iter().collect();
    now.iter()
        .filter(|error| match known.iter().position(|seen| seen == error) {
            Some(index) => {
                known.swap_remove(index);
                false
            }
            None => true,
        })
        .cloned()
        .map(|error| CallFailure {
            room: room.clone(),
            effect: FailureEffect::Unheard,
            error,
        })
        .collect()
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{Call, PersonVolumes, ShareState};
    use loaf_core::ports::media_engine::MediaEncryption;

    use super::*;

    /// The voice channel `name`'s room.
    fn room(name: &str) -> RoomId {
        RoomId::try_from(format!("!{name}:x").as_str()).unwrap()
    }

    /// In the hangout's call or joining it, as `connection` says, not
    /// hearing the people on the backends `unheard` names.
    fn active(connection: CallConnection, unheard: &[&str]) -> CallStatus {
        CallStatus::Active(Call {
            room: room("hangout"),
            encryption: MediaEncryption::None,
            connection,
            unheard: unheard.iter().map(|host| unreachable(host)).collect(),
            unsent: Vec::new(),
            camera: CameraState::Off { unseen: None },
            share: ShareState::Off { unshared: None },
            share_volumes: PersonVolumes::none(),
            playback: Playback::Playing,
        })
    }

    /// The backend at `host` can't be reached.
    fn unreachable(host: &str) -> CallError {
        CallError::BackendUnreachable { host: host.to_owned() }
    }

    /// The call of the channel `name` ended, with the account as far into
    /// it as `during` says, because the backend at `a` can't be reached.
    fn ended(name: &str, during: CallStage) -> CallStatus {
        CallStatus::Ended {
            room: room(name),
            error: unreachable("a"),
            during,
        }
    }

    /// The error of the backend at `host`, which can't be reached, had
    /// `effect` on the call of the channel `name`.
    fn failure(name: &str, effect: FailureEffect, host: &str) -> CallFailure {
        CallFailure {
            room: room(name),
            effect,
            error: unreachable(host),
        }
    }

    #[test]
    fn an_end_is_what_core_says_it_is_whatever_was_shown_before() {
        // Core's statuses can go from joining, or from another call, to an
        // end with the ones between skipped.
        for before in [
            CallStatus::None,
            ended("hangout", CallStage::Joined),
            active(CallConnection::Joining, &[]),
            active(CallConnection::Connected, &[]),
            active(CallConnection::Reconnecting, &[]),
        ] {
            for name in ["hangout", "lounge"] {
                assert_eq!(
                    CallFailure::between(&before, &ended(name, CallStage::Joining)),
                    [failure(name, FailureEffect::NotJoined, "a")],
                    "{before:?}"
                );
                assert_eq!(
                    CallFailure::between(&before, &ended(name, CallStage::Joined)),
                    [failure(name, FailureEffect::Ended, "a")],
                    "{before:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_newly_unheard_backend_is_a_failure() {
        let between = |before: &[&str], now: &[&str]| {
            CallFailure::between(
                &active(CallConnection::Connected, before),
                &active(CallConnection::Reconnecting, now),
            )
        };
        let unheard = |host| failure("hangout", FailureEffect::Unheard, host);
        assert_eq!(between(&[], &["a", "b"]), [unheard("a"), unheard("b")]);
        assert_eq!(between(&["a"], &["b", "a"]), [unheard("b")]);
        assert_eq!(between(&["a"], &["a", "a"]), [unheard("a")]);
        assert_eq!(between(&["a", "b"], &["b"]), []);
    }

    /// In the hangout's call, with `unsent` keeping this device from being
    /// heard.
    fn unsent(unsent: &[&NotHeard]) -> CallStatus {
        CallStatus::Active(Call {
            room: room("hangout"),
            encryption: MediaEncryption::PerSender,
            connection: CallConnection::Connected,
            unheard: Vec::new(),
            unsent: unsent.iter().copied().cloned().collect(),
            camera: CameraState::Off { unseen: None },
            share: ShareState::Off { unshared: None },
            share_volumes: PersonVolumes::none(),
            playback: Playback::Playing,
        })
    }

    /// The people with the user ids `users`.
    fn people(users: &[&str]) -> Vec<UserId> {
        users.iter().map(|user| UserId::try_from(*user).unwrap()).collect()
    }

    /// The call's key didn't reach the devices of `users`.
    fn keys_not_sent(users: &[&str]) -> NotHeard {
        NotHeard::KeysNotSent {
            people: people(users),
            cause: None,
        }
    }

    /// In the hangout's call with the camera standing as `camera` says.
    fn with_camera(camera: CameraState) -> CallStatus {
        CallStatus::Active(Call {
            room: room("hangout"),
            encryption: MediaEncryption::PerSender,
            connection: CallConnection::Connected,
            unheard: Vec::new(),
            unsent: Vec::new(),
            camera,
            share: ShareState::Off { unshared: None },
            share_volumes: PersonVolumes::none(),
            playback: Playback::Playing,
        })
    }

    #[test]
    fn the_camera_is_in_trouble_only_while_the_system_refuses_it() {
        let off_for = |why: NotSeen| with_camera(CameraState::Off { unseen: Some(why) });
        let in_use = NotSeen::Camera(CameraError::InUse {
            camera: "FaceTime HD Camera".to_owned(),
        });
        assert_eq!(
            CameraTrouble::of(&off_for(NotSeen::Camera(CameraError::AccessRefused))),
            Some(CameraTrouble::Refused)
        );
        assert_eq!(CameraTrouble::of(&off_for(in_use)), None, "it may work the next time");
        assert_eq!(CameraTrouble::of(&with_camera(CameraState::Off { unseen: None })), None);
        assert_eq!(CameraTrouble::of(&with_camera(CameraState::On)), None);
        assert_eq!(CameraTrouble::of(&ended("hangout", CallStage::Joined)), None);
    }

    #[test]
    fn the_microphone_is_in_trouble_for_everything_unsent_but_a_missed_key() {
        let not_sent = NotHeard::MicrophoneNotSent {
            host: "sfu.x".to_owned(),
            text: "refused".to_owned(),
        };
        let not_opened = NotHeard::InputNotOpened {
            text: "device busy".to_owned(),
        };
        let missed = keys_not_sent(&["@myra:x"]);
        let trouble = |unsent_now: &[&NotHeard]| MicrophoneTrouble::of(&unsent(unsent_now));
        assert_eq!(trouble(&[]), None);
        assert_eq!(trouble(&[&missed]), None);
        let refused = NotHeard::KeysNotSent {
            people: people(&["@myra:x"]),
            cause: Some(unreachable("matrix.x")),
        };
        assert_eq!(trouble(&[&refused]), None, "a key the homeserver refused to pass on");
        assert_eq!(
            trouble(&[&NotHeard::MicrophoneRefused]),
            Some(MicrophoneTrouble::Refused)
        );
        assert_eq!(trouble(&[&NotHeard::NoInputDevice]), Some(MicrophoneTrouble::NoInput));
        assert_eq!(
            trouble(&[&not_opened]),
            Some(MicrophoneTrouble::InputNotOpened {
                text: "device busy".to_owned(),
            })
        );
        assert_eq!(
            trouble(&[&missed, &not_sent]),
            Some(MicrophoneTrouble::NotSent {
                host: "sfu.x".to_owned(),
                text: "refused".to_owned(),
            })
        );
        assert_eq!(
            trouble(&[&NotHeard::Backend(unreachable("sfu.x"))]),
            Some(MicrophoneTrouble::NoBackend(unreachable("sfu.x"))),
            "the own backend being tried again"
        );
        assert_eq!(MicrophoneTrouble::of(&ended("hangout", CallStage::Joined)), None);
    }

    #[test]
    fn a_key_is_missed_once_for_each_set_of_people() {
        let myra = keys_not_sent(&["@myra:x"]);
        let both = keys_not_sent(&["@myra:x", "@juno:x"]);
        let missed = |users: &[&str]| KeysMissed { people: people(users) };
        let between = |before: &[&NotHeard], now: &[&NotHeard]| KeysMissed::between(&unsent(before), &unsent(now));
        assert_eq!(between(&[], &[&myra]), [missed(&["@myra:x"])]);
        assert_eq!(between(&[&myra], &[&myra]), []);
        assert_eq!(between(&[&myra], &[&both]), [missed(&["@myra:x", "@juno:x"])]);
        assert_eq!(between(&[&myra], &[&NotHeard::MicrophoneRefused]), []);
        assert_eq!(
            KeysMissed::between(&CallStatus::None, &unsent(&[&myra])),
            [missed(&["@myra:x"])]
        );
        assert_eq!(KeysMissed::between(&unsent(&[&myra]), &CallStatus::None), []);
    }

    #[test]
    fn leaving_and_connecting_fail_at_nothing() {
        let connected = active(CallConnection::Connected, &[]);
        assert_eq!(CallFailure::between(&connected, &CallStatus::None), []);
        assert_eq!(
            CallFailure::between(&active(CallConnection::Joining, &[]), &connected),
            []
        );
    }
}
