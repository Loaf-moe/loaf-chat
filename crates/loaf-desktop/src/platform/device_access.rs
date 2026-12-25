//! Whether the operating system lets this app use the microphone and the
//! camera. macOS asks the person once for each and keeps the answer;
//! Linux asks nothing.

/// A device the operating system asks the person about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardedDevice {
    /// The microphone.
    Microphone,
    /// The camera.
    Camera,
}

/// Whether this app may use a device.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "Linux asks nothing, so it only ever allows")
)]
pub enum Access {
    /// It may.
    Allowed,
    /// The person or a policy refused it; only the system's settings
    /// change that.
    Refused,
    /// The system couldn't be asked, for the reason it gave.
    NotAsked {
        /// The system's own text.
        text: String,
    },
}

impl GuardedDevice {
    /// The page of the system's settings that lists the apps allowed the
    /// device: macOS has one, Linux none.
    #[must_use]
    pub const fn settings(self) -> Option<&'static str> {
        if cfg!(target_os = "macos") {
            Some(match self {
                Self::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
                Self::Camera => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
            })
        } else {
            None
        }
    }

    /// Whether this app may use the device. macOS asks the person first
    /// when it hasn't yet, and this resolves with their answer.
    #[cfg(target_os = "macos")]
    pub async fn access(self) -> Access {
        use macos_privacy::{AuthorizationStatus, Permission, Requestable, request, status};

        let (permission, requestable) = match self {
            Self::Microphone => (Permission::Microphone, Requestable::Microphone),
            Self::Camera => (Permission::Camera, Requestable::Camera),
        };
        match status(permission).known() {
            Some(
                known @ (AuthorizationStatus::Authorized
                | AuthorizationStatus::Denied
                | AuthorizationStatus::Restricted),
            ) => known.into(),
            Some(AuthorizationStatus::NotDetermined) | None => match request(requestable).await {
                Ok(answer) => answer.into(),
                // An app with no usage description can't ask.
                Err(error) => Access::NotAsked {
                    text: error.to_string(),
                },
            },
        }
    }

    /// Whether this app may use the device: always, on Linux.
    #[cfg(target_os = "linux")]
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "macOS waits for the person's answer"
    )]
    pub async fn access(self) -> Access {
        Access::Allowed
    }
}

#[cfg(target_os = "macos")]
impl From<macos_privacy::AuthorizationStatus> for Access {
    /// macOS's answer, as the app acts on it: a policy's refusal is a
    /// refusal like the person's, and a person who closed the question
    /// without answering wasn't asked.
    fn from(status: macos_privacy::AuthorizationStatus) -> Self {
        use macos_privacy::AuthorizationStatus;

        match status {
            AuthorizationStatus::Authorized => Self::Allowed,
            AuthorizationStatus::Denied | AuthorizationStatus::Restricted => Self::Refused,
            AuthorizationStatus::NotDetermined => Self::NotAsked {
                text: "macOS gave no answer".to_owned(),
            },
        }
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod unit_tests {
    use macos_privacy::AuthorizationStatus;

    use super::Access;

    #[test]
    fn a_policys_refusal_is_a_refusal_like_the_persons() {
        assert_eq!(Access::from(AuthorizationStatus::Denied), Access::Refused);
        assert_eq!(Access::from(AuthorizationStatus::Restricted), Access::Refused);
        assert_eq!(Access::from(AuthorizationStatus::Authorized), Access::Allowed);
    }

    #[test]
    fn a_question_left_unanswered_is_no_refusal() {
        assert!(matches!(
            Access::from(AuthorizationStatus::NotDetermined),
            Access::NotAsked { text: _ }
        ));
    }
}
