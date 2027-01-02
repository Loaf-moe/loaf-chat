//! Where the machine's cameras are reached: on the connection to `PipeWire`
//! the desktop's camera portal (`org.freedesktop.portal.Camera`) opens, or
//! on the session's own `PipeWire` on a desktop with no camera portal.

use std::io;
use std::os::fd::OwnedFd;
use std::thread;

use ashpd::PortalError;
use ashpd::desktop::camera::{Camera, OpenPipeWireRemoteOptions};
use tokio::runtime::Builder;

use crate::platform::pipewire_video::Remote;
use crate::platform::portal::is_missing;

/// Where the cameras are, as far as this app may see.
#[derive(Debug)]
pub(super) enum Reach {
    /// On `PipeWire`, here: the connection the portal opened on a machine
    /// it says has a camera, or the session's own on a desktop with no
    /// camera portal.
    Open(Remote),
    /// Nowhere: the portal says the machine has no camera.
    NoCamera,
    /// Behind a portal that hasn't let this app in, on a machine it says
    /// has a camera.
    Refused,
    /// The portal failed, or couldn't be asked.
    Failed {
        /// Its own error, whole.
        text: String,
    },
}

impl Reach {
    /// Where the cameras are when the portal answered a request for its
    /// connection with `answer`, on a machine that has a camera or not as
    /// `has_camera` says. A desktop with no camera portal has them on the
    /// session's own `PipeWire`; a portal that opened its connection, or
    /// says the app isn't allowed, has them there or behind itself when
    /// the machine has one; any other error is the portal's failure.
    fn from_answer(answer: Result<OwnedFd, ashpd::Error>, has_camera: bool) -> Self {
        match answer {
            Ok(connection) if has_camera => Self::Open(Remote::Handed(connection)),
            Err(error) if is_missing(&error) => Self::Open(Remote::Session),
            Err(ashpd::Error::Portal(PortalError::NotAllowed(_))) if has_camera => Self::Refused,
            Ok(_) | Err(ashpd::Error::Portal(PortalError::NotAllowed(_))) => Self::NoCamera,
            Err(error) => Self::Failed {
                text: error.to_string(),
            },
        }
    }

    /// Asks the desktop's camera portal where the cameras are now.
    async fn ask() -> Self {
        let portal = match Camera::new().await {
            Ok(portal) => portal,
            Err(error) => return Self::from_answer(Err(error), false),
        };
        let answer = portal.open_pipe_wire_remote(OpenPipeWireRemoteOptions::default()).await;
        let has_camera = portal.is_present().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "the camera portal didn't say whether there is a camera");
            false
        });
        Self::from_answer(answer, has_camera)
    }
}

/// Finds where the cameras are now. It waits for the portal's answer on a
/// thread of its own, so it is called from any thread that may wait.
pub(super) fn find_cameras() -> Reach {
    let asked = thread::Builder::new().name("camera-portal".to_owned()).spawn(|| {
        let runtime = Builder::new_current_thread().build()?;
        Ok::<_, io::Error>(runtime.block_on(Reach::ask()))
    });
    match asked.map(thread::JoinHandle::join) {
        Ok(Ok(Ok(reach))) => reach,
        Ok(Ok(Err(error))) | Err(error) => Reach::Failed {
            text: format!("the thread that asks the camera portal didn't start: {error}"),
        },
        Ok(Err(_panicked)) => Reach::Failed {
            text: "the thread that asks the camera portal panicked".to_owned(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use ashpd::zbus::names::OwnedInterfaceName;

    use super::*;

    /// A connection a portal opened: one end of a pipe stands in.
    fn connection() -> OwnedFd {
        let (end, _other) = io::pipe().unwrap();
        end.into()
    }

    /// The portal's answer that the app isn't allowed.
    fn not_allowed() -> Result<OwnedFd, ashpd::Error> {
        Err(ashpd::Error::Portal(PortalError::NotAllowed("not allowed".to_owned())))
    }

    #[test]
    fn with_no_portal_the_cameras_are_on_the_sessions_pipewire() {
        let no_camera = OwnedInterfaceName::try_from("org.freedesktop.portal.Camera").unwrap();

        let reach = Reach::from_answer(Err(ashpd::Error::PortalNotFound(no_camera)), false);

        assert!(matches!(reach, Reach::Open(Remote::Session)), "{reach:?}");
    }

    #[test]
    fn a_portals_connection_has_the_cameras_of_a_machine_with_one() {
        let reach = Reach::from_answer(Ok(connection()), true);

        assert!(matches!(reach, Reach::Open(Remote::Handed(_))), "{reach:?}");
    }

    #[test]
    fn a_portals_connection_on_a_machine_with_no_camera_is_no_camera() {
        let reach = Reach::from_answer(Ok(connection()), false);

        assert!(matches!(reach, Reach::NoCamera), "{reach:?}");
    }

    #[test]
    fn a_portal_that_hasnt_let_the_app_in_refuses_the_camera_the_machine_has() {
        let reach = Reach::from_answer(not_allowed(), true);

        assert!(matches!(reach, Reach::Refused), "{reach:?}");
    }

    #[test]
    fn a_portal_that_hasnt_let_the_app_in_on_a_machine_with_no_camera_is_no_camera() {
        let reach = Reach::from_answer(not_allowed(), false);

        assert!(matches!(reach, Reach::NoCamera), "{reach:?}");
    }

    #[test]
    fn a_portal_that_fails_otherwise_keeps_its_text() {
        let failed = ashpd::Error::Portal(PortalError::Failed("PipeWire isn't running".to_owned()));

        let reach = Reach::from_answer(Err(failed), true);

        assert!(
            matches!(&reach, Reach::Failed { text } if text.contains("PipeWire isn't running")),
            "{reach:?}"
        );
    }
}
