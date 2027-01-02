//! The desktop's own screen picker, through the `ScreenCast` portal
//! (`org.freedesktop.portal.ScreenCast`): what the person picks is a
//! `PipeWire` node, on a connection to `PipeWire` the portal opens.

use core::future;
use std::os::fd::OwnedFd;

use ashpd::desktop::screencast::{
    CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType, StartCastOptions, Stream,
};
use ashpd::desktop::{CreateSessionOptions, PersistMode, ResponseError, Session};
use ashpd::zbus::{self, fdo};
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use loaf_core::calls::{PortalStep, ShareError};
use tokio::select;
use tokio::sync::oneshot;

/// What the person picked, being captured by the desktop.
pub(super) struct Picked<Session = PortalSession> {
    /// The portal's session; dropping it ends the desktop's capture.
    pub session: Session,
    /// A connection to `PipeWire` that reaches the picked content's node.
    pub remote: OwnedFd,
    /// The node the content's frames come from.
    pub node: u32,
}

/// Why nothing was picked.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotPicked {
    /// The person closed the picker.
    Cancelled,
    /// The portal failed.
    Failed(ShareError),
}

/// A portal session that captures what was picked. Dropping it closes the
/// session, which ends the capture and the desktop's sign of it.
pub(super) struct PortalSession {
    /// Dropped with the session, which has it closed.
    _held: oneshot::Sender<()>,
    /// Resolves when the desktop closed the session.
    closed: oneshot::Receiver<()>,
}

impl PortalSession {
    /// Resolves once the desktop closed the session: the person stopped
    /// the share from the desktop's own controls, or what was shared is
    /// gone.
    pub(super) async fn closed(&mut self) {
        if (&mut self.closed).await.is_err() {
            // Nothing watches the session any more, so nothing more is
            // heard of it.
            future::pending::<()>().await;
        }
    }
}

/// Shows the desktop's picker for one screen or window, and has the
/// desktop capture what the person picks, with the cursor in the picture.
/// Dropping the future closes the picker. Needs a Tokio runtime.
///
/// # Errors
///
/// [`NotPicked::Cancelled`] when the person closed the picker, and
/// [`NotPicked::Failed`] with why the portal has nothing captured.
pub(super) async fn pick() -> Result<Picked, NotPicked> {
    let (report, picked) = oneshot::channel();
    tokio::spawn(hold_session(report));
    match picked.await {
        Ok(picked) => picked,
        Err(_) => Err(NotPicked::Failed(ShareError::Portal {
            step: PortalStep::Pick,
            text: "the task that asks the portal ended".to_owned(),
        })),
    }
}

/// Opens a session, has the person pick in it and reports to `report`
/// what came of it; then holds the session until the desktop closes it or
/// the [`PortalSession`] is dropped. A picker nobody waits for any more is
/// closed.
async fn hold_session(mut report: oneshot::Sender<Result<Picked, NotPicked>>) {
    let portal = match Screencast::new().await {
        Ok(portal) => portal,
        Err(error) => return drop(report.send(Err(not_picked(PortalStep::Pick, &error)))),
    };
    let session = match portal.create_session(CreateSessionOptions::default()).await {
        Ok(session) => session,
        Err(error) => return drop(report.send(Err(not_picked(PortalStep::Pick, &error)))),
    };
    let picked = select! {
        picked = pick_in(&portal, &session) => picked,
        () = report.closed() => return close(&session).await,
    };
    let (remote, node, mut closures) = match picked {
        Ok(picked) => picked,
        Err(not_picked) => {
            drop(report.send(Err(not_picked)));
            return close(&session).await;
        }
    };
    let (held, mut dropped) = oneshot::channel();
    let (report_closed, closed) = oneshot::channel();
    let picked = Picked {
        session: PortalSession { _held: held, closed },
        remote,
        node,
    };
    if report.send(Ok(picked)).is_ok() {
        select! {
            // The desktop closed it; the session's holder may be gone.
            _ = closures.next() => drop(report_closed.send(())),
            _ = &mut dropped => {}
        }
    }
    drop(closures);
    close(&session).await;
}

/// The signals of a session being closed by the desktop.
type Closures<'session> = BoxStream<'session, ()>;

/// Has the person pick one screen or window in `session` and the desktop
/// capture it: the connection to `PipeWire`, the content's node, and the
/// session's closing as the desktop reports it.
async fn pick_in<'session>(
    portal: &Screencast,
    session: &'session Session<Screencast>,
) -> Result<(OwnedFd, u32, Closures<'session>), NotPicked> {
    let at = |step: PortalStep| move |error: ashpd::Error| not_picked(step, &error);
    // Heard from before the capture starts, so no closing is missed.
    let closures = session.receive_closed().await.map_err(at(PortalStep::Pick))?;
    let offered = portal.available_source_types().await.map_err(at(PortalStep::Pick))?;
    let cursors = portal.available_cursor_modes().await.map_err(at(PortalStep::Pick))?;
    let options = SelectSourcesOptions::default()
        .set_multiple(false)
        .set_sources(offered & (SourceType::Monitor | SourceType::Window))
        .set_cursor_mode(cursors.contains(CursorMode::Embedded).then_some(CursorMode::Embedded))
        .set_persist_mode(PersistMode::DoNot);
    portal
        .select_sources(session, options)
        .await
        .and_then(|request| request.response())
        .map_err(at(PortalStep::Pick))?;
    let streams = portal
        .start(session, None, StartCastOptions::default())
        .await
        .and_then(|request| request.response())
        .map_err(at(PortalStep::Pick))?;
    let node = streams.streams().first().map(Stream::pipe_wire_node_id);
    let node = node.ok_or_else(|| {
        NotPicked::Failed(ShareError::Portal {
            step: PortalStep::Start,
            text: "the portal started a capture with no stream".to_owned(),
        })
    })?;
    let remote = portal
        .open_pipe_wire_remote(session, OpenPipeWireRemoteOptions::default())
        .await
        .map_err(at(PortalStep::Start))?;
    Ok((remote, node, closures.map(|_details| ()).boxed()))
}

/// Closes `session`. One the desktop already closed is gone, which the
/// portal answers with an error that is only logged.
async fn close(session: &Session<Screencast>) {
    if let Err(error) = session.close().await {
        tracing::debug!(%error, "the screen share's portal session was already closed");
    }
}

/// Why nothing was picked, from the portal's `error` at `step`.
fn not_picked(step: PortalStep, error: &ashpd::Error) -> NotPicked {
    let is_missing = matches!(error, ashpd::Error::PortalNotFound(_))
        || matches!(error, ashpd::Error::Zbus(bus) if is_missing_portal(bus));
    if matches!(error, ashpd::Error::Response(ResponseError::Cancelled)) {
        NotPicked::Cancelled
    } else if is_missing {
        NotPicked::Failed(ShareError::NoPortal)
    } else {
        NotPicked::Failed(ShareError::Portal {
            step,
            text: error.to_string(),
        })
    }
}

/// The names the bus gives the errors that say nothing answers as the
/// portal.
const MISSING: [&str; 4] = [
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownObject",
];

/// Whether `error` is the bus saying that nothing answers as the portal.
fn is_missing_portal(error: &zbus::Error) -> bool {
    if let zbus::Error::FDO(named) = error {
        matches!(
            **named,
            fdo::Error::ServiceUnknown(_)
                | fdo::Error::NameHasNoOwner(_)
                | fdo::Error::UnknownInterface(_)
                | fdo::Error::UnknownObject(_)
        )
    } else if let zbus::Error::MethodError(name, _, _) = error {
        MISSING.contains(&name.as_str())
    } else {
        matches!(error, zbus::Error::InterfaceNotFound)
    }
}

#[cfg(test)]
mod unit_tests {
    use ashpd::PortalError;
    use ashpd::zbus::names::OwnedInterfaceName;

    use super::*;

    #[test]
    fn a_cancelled_request_is_not_a_failure() {
        assert_eq!(
            not_picked(PortalStep::Pick, &ashpd::Error::Response(ResponseError::Cancelled)),
            NotPicked::Cancelled
        );
    }

    #[test]
    fn a_missing_portal_is_no_portal() {
        let no_service = fdo::Error::ServiceUnknown("org.freedesktop.portal.Desktop".to_owned());
        let no_interface = fdo::Error::UnknownInterface("org.freedesktop.portal.ScreenCast".to_owned());
        let no_screen_cast = OwnedInterfaceName::try_from("org.freedesktop.portal.ScreenCast").unwrap();

        for error in [
            ashpd::Error::Zbus(zbus::Error::FDO(Box::new(no_service))),
            ashpd::Error::Zbus(zbus::Error::FDO(Box::new(no_interface))),
            ashpd::Error::PortalNotFound(no_screen_cast),
        ] {
            assert_eq!(
                not_picked(PortalStep::Pick, &error),
                NotPicked::Failed(ShareError::NoPortal)
            );
        }
    }

    #[test]
    fn any_other_portal_error_keeps_its_text_and_step() {
        let refused = ashpd::Error::Portal(PortalError::NotAllowed("no screen cast for this app".to_owned()));
        let text = refused.to_string();

        assert_eq!(
            not_picked(PortalStep::Start, &refused),
            NotPicked::Failed(ShareError::Portal {
                step: PortalStep::Start,
                text: text.clone(),
            })
        );
        assert!(text.contains("no screen cast for this app"), "{text}");
        assert_eq!(
            not_picked(PortalStep::Pick, &ashpd::Error::Response(ResponseError::Other)),
            NotPicked::Failed(ShareError::Portal {
                step: PortalStep::Pick,
                text: ashpd::Error::Response(ResponseError::Other).to_string(),
            })
        );
    }
}
