//! Where the machine's cameras are reached: on the connection to `PipeWire`
//! the desktop's camera portal (`org.freedesktop.portal.Camera`) opens, or
//! on the session's own `PipeWire` on a desktop with no camera portal.

use std::io;
use std::thread;

use ashpd::desktop::camera::{Camera, OpenPipeWireRemoteOptions};
use tokio::runtime::Builder;

use crate::platform::pipewire_video::Remote;
use crate::platform::portal::is_missing;

/// Where the cameras are, as far as this app may see.
#[derive(Debug)]
pub(super) enum Reach {
    /// On `PipeWire`, here.
    Open(Remote),
    /// Behind a portal that hasn't let this app in: it says only whether
    /// the machine has a camera.
    Closed {
        /// Whether it has one.
        has_camera: bool,
    },
}

impl Reach {
    /// Where the cameras are when the portal answered a request for its
    /// connection with `error`, on a machine that has a camera or not as
    /// `has_camera` says: a desktop with no camera portal has them on the
    /// session's own `PipeWire`.
    fn refused(error: &ashpd::Error, has_camera: bool) -> Self {
        if is_missing(error) {
            Self::Open(Remote::Session)
        } else {
            Self::Closed { has_camera }
        }
    }

    /// Where the cameras are now, as the desktop's camera portal says.
    async fn asked() -> Self {
        let portal = match Camera::new().await {
            Ok(portal) => portal,
            // Nothing to ask: no portal, or no bus to find one on.
            Err(error) => {
                tracing::debug!(%error, "the camera portal can't be asked: the session's PipeWire is used");
                return Self::Open(Remote::Session);
            }
        };
        match portal.open_pipe_wire_remote(OpenPipeWireRemoteOptions::default()).await {
            Ok(connection) => Self::Open(Remote::Handed(connection)),
            Err(error) => {
                tracing::debug!(%error, "the camera portal opened no connection to PipeWire");
                let has_camera = portal.is_present().await.unwrap_or(false);
                Self::refused(&error, has_camera)
            }
        }
    }
}

/// Where the cameras are now. It waits for the portal's answer on a thread
/// of its own, so it is called from any thread that may wait.
pub(super) fn reach() -> Reach {
    let asked = thread::Builder::new().name("camera-portal".to_owned()).spawn(|| {
        let runtime = Builder::new_current_thread().build()?;
        Ok::<_, io::Error>(runtime.block_on(Reach::asked()))
    });
    match asked.map(thread::JoinHandle::join) {
        Ok(Ok(Ok(reach))) => reach,
        Ok(Ok(Err(error))) | Err(error) => {
            tracing::warn!(%error, "the camera portal wasn't asked");
            Reach::Closed { has_camera: false }
        }
        Ok(Err(_panicked)) => {
            tracing::warn!("the thread that asks the camera portal panicked");
            Reach::Closed { has_camera: false }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use ashpd::PortalError;
    use ashpd::zbus::names::OwnedInterfaceName;

    use super::*;

    #[test]
    fn with_no_portal_the_cameras_are_on_the_sessions_pipewire() {
        let no_camera = OwnedInterfaceName::try_from("org.freedesktop.portal.Camera").unwrap();

        let reach = Reach::refused(&ashpd::Error::PortalNotFound(no_camera), true);

        assert!(matches!(reach, Reach::Open(Remote::Session)), "{reach:?}");
    }

    #[test]
    fn a_portal_that_hasnt_let_the_app_in_says_only_whether_there_is_a_camera() {
        let not_allowed = ashpd::Error::Portal(PortalError::NotAllowed("not allowed".to_owned()));

        for has_camera in [true, false] {
            let reach = Reach::refused(&not_allowed, has_camera);

            assert!(
                matches!(reach, Reach::Closed { has_camera: said } if said == has_camera),
                "{reach:?}"
            );
        }
    }
}
