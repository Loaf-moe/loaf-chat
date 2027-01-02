//! Whether the operating system lets this app use the microphone and the
//! camera. macOS asks the person once for each and keeps the answer. On
//! Linux the desktop's camera portal asks for the camera and keeps the
//! answer, and nothing asks for the microphone. Windows's build uses
//! neither yet.

/// A device the operating system asks the person about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardedDevice {
    /// The microphone.
    Microphone,
    /// The camera.
    Camera,
}

/// Whether this app may use a device.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// It may.
    Allowed,
    /// The person or a policy refused it; only the system's settings
    /// change that.
    Refused,
    /// The system asked the person and got no answer.
    #[cfg_attr(
        target_os = "linux",
        expect(dead_code, reason = "a portal's request ends with an answer or an error")
    )]
    Unanswered,
    /// The system couldn't be asked, for the reason it gave.
    NotAsked {
        /// The system's own text.
        text: String,
    },
}

impl GuardedDevice {
    /// The page of the system's settings that lists the apps allowed the
    /// device: macOS has one, Linux and Windows's build none.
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

    /// Whether this app may use the device as things are, with nobody
    /// asked: macOS has the person's yes already.
    #[cfg(target_os = "macos")]
    pub fn is_allowed_already(self) -> bool {
        use macos_privacy::{AuthorizationStatus, Permission, status};

        let permission = match self {
            Self::Microphone => Permission::Microphone,
            Self::Camera => Permission::Camera,
        };
        status(permission).known() == Some(AuthorizationStatus::Authorized)
    }

    /// Whether this app may use the device as things are, with nobody
    /// asked: nothing guards the microphone, and the camera's portal is
    /// always asked.
    #[cfg(target_os = "linux")]
    pub const fn is_allowed_already(self) -> bool {
        matches!(self, Self::Microphone)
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

    /// Whether this app may use the device. The desktop's camera portal
    /// (`org.freedesktop.portal.Camera`) is asked for the camera: it asks
    /// the person first when it hasn't yet, and this resolves with their
    /// answer. Nothing guards the microphone.
    #[cfg(target_os = "linux")]
    pub async fn access(self) -> Access {
        match self {
            Self::Microphone => Access::Allowed,
            Self::Camera => ask_camera_portal().await.into(),
        }
    }
}

/// Asks the desktop's camera portal to let this app use the camera.
///
/// # Errors
///
/// The portal's own error: the person's refusal is its cancelled response.
#[cfg(target_os = "linux")]
async fn ask_camera_portal() -> Result<(), ashpd::Error> {
    use ashpd::desktop::camera::{Camera, CameraAccessOptions};

    let portal = Camera::new().await?;
    portal.request_access(CameraAccessOptions::default()).await?.response()
}

#[cfg(target_os = "linux")]
impl From<Result<(), ashpd::Error>> for Access {
    /// The camera portal's answer, as the app acts on it. A desktop with
    /// no camera portal guards no camera, so the app may use it.
    fn from(answer: Result<(), ashpd::Error>) -> Self {
        use ashpd::desktop::ResponseError;

        match answer {
            Ok(()) => Self::Allowed,
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => Self::Refused,
            Err(error) if super::portal::is_missing(&error) => Self::Allowed,
            Err(error) => Self::NotAsked {
                text: error.to_string(),
            },
        }
    }
}

#[cfg(target_os = "macos")]
impl From<macos_privacy::AuthorizationStatus> for Access {
    /// macOS's answer, as the app acts on it: a policy's refusal is a
    /// refusal like the person's.
    fn from(status: macos_privacy::AuthorizationStatus) -> Self {
        use macos_privacy::AuthorizationStatus;

        match status {
            AuthorizationStatus::Authorized => Self::Allowed,
            AuthorizationStatus::Denied | AuthorizationStatus::Restricted => Self::Refused,
            AuthorizationStatus::NotDetermined => Self::Unanswered,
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
        assert_eq!(Access::from(AuthorizationStatus::NotDetermined), Access::Unanswered);
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod unit_tests {
    use ashpd::PortalError;
    use ashpd::desktop::ResponseError;
    use ashpd::zbus::names::OwnedInterfaceName;

    use super::Access;

    #[test]
    fn a_granted_request_is_allowed() {
        assert_eq!(Access::from(Ok(())), Access::Allowed);
    }

    #[test]
    fn a_cancelled_request_is_refused() {
        let cancelled = ashpd::Error::Response(ResponseError::Cancelled);

        assert_eq!(Access::from(Err(cancelled)), Access::Refused);
    }

    #[test]
    fn a_missing_portal_is_allowed() {
        let no_camera = OwnedInterfaceName::try_from("org.freedesktop.portal.Camera").unwrap();

        assert_eq!(
            Access::from(Err(ashpd::Error::PortalNotFound(no_camera))),
            Access::Allowed
        );
    }

    #[test]
    fn any_other_portal_error_keeps_its_text() {
        let failed = ashpd::Error::Portal(PortalError::NotAllowed("no camera for this app".to_owned()));

        let access = Access::from(Err(failed));

        let Access::NotAsked { text } = &access else {
            panic!("expected a portal that couldn't be asked, got {access:?}");
        };
        assert!(text.contains("no camera for this app"), "{text}");
    }
}
