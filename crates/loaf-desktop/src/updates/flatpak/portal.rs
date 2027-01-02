//! The Flatpak portal (`org.freedesktop.portal.Flatpak`), through `ashpd`.

use core::future::Future;
use core::pin::pin;
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::Arc;

use ashpd::flatpak::update_monitor::{UpdateInfo, UpdateMonitor, UpdateOptions, UpdateProgress, UpdateStatus};
use ashpd::flatpak::{CreateUpdateMonitorOptions, Flatpak, SpawnFlags, SpawnOptions};
use ashpd::zbus;
use futures_util::future::BoxFuture;
use futures_util::stream::{self, BoxStream};
use futures_util::{FutureExt as _, StreamExt as _};
use gpui::BackgroundExecutor;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use super::{Commits, InstallStep, PortalFailure, RELAUNCHED, UpdatePortal};
use crate::platform::portal::is_missing;

/// The app's command inside its Flatpak.
const COMMAND: &str = "/app/bin/loaf-desktop";

/// The Flatpak portal, with a monitor for this app's updates open on it.
pub struct AshpdPortal {
    /// The portal.
    flatpak: Arc<Flatpak>,
    /// The monitor.
    monitor: Arc<UpdateMonitor>,
    /// Runs the waiting on the portal's signals.
    executor: BackgroundExecutor,
}

/// Opens an update monitor on the Flatpak portal. `None` when nothing
/// answers as the portal, or it is older than version 2, which has no
/// monitors.
pub async fn connect(executor: BackgroundExecutor) -> Option<AshpdPortal> {
    let flatpak = Flatpak::new()
        .await
        .inspect_err(|error| report("reach", error))
        .ok()?;
    let monitor = flatpak
        .create_update_monitor(CreateUpdateMonitorOptions::default())
        .await
        .inspect_err(|error| report("open an update monitor on", error))
        .ok()?;
    Some(AshpdPortal {
        flatpak: Arc::new(flatpak),
        monitor: Arc::new(monitor),
        executor,
    })
}

/// Logs that the app could not `action` the Flatpak portal, unless the
/// desktop simply has none.
fn report(action: &str, error: &ashpd::Error) {
    if is_missing(error) {
        tracing::info!("no Flatpak portal answers; updates come through `flatpak update`");
    } else {
        tracing::error!(%error, "couldn't {action} the Flatpak portal");
    }
}

impl From<(&'static str, ashpd::Error)> for PortalFailure {
    fn from((step, error): (&'static str, ashpd::Error)) -> Self {
        Self {
            step,
            text: error.to_string(),
        }
    }
}

impl From<&UpdateInfo> for Commits {
    fn from(info: &UpdateInfo) -> Self {
        Self {
            running: info.running_commit().to_owned(),
            local: info.local_commit().to_owned(),
            remote: info.remote_commit().to_owned(),
        }
    }
}

/// The step an `Update` call's own error stands for: the bus's name for it
/// tells a refusal from a failure.
fn step_of_call_error(error: ashpd::Error) -> InstallStep {
    match error {
        ashpd::Error::Zbus(zbus::Error::MethodError(ref name, ref message, _)) => {
            InstallStep::from_portal_error(name.as_str(), message.as_deref().unwrap_or_default())
        }
        other => InstallStep::Failed(("Update", other).into()),
    }
}

/// The step a progress signal stands for, if it is one the driver follows.
fn step_of_progress(progress: &UpdateProgress) -> Option<InstallStep> {
    match progress.status()? {
        UpdateStatus::Running => Some(InstallStep::Running {
            percent: progress.progress().unwrap_or(0),
        }),
        UpdateStatus::Done => Some(InstallStep::Done),
        UpdateStatus::Failed => Some(InstallStep::from_portal_error(
            progress.error().unwrap_or_default(),
            progress.error_message().unwrap_or_default(),
        )),
        // Nothing to install: the stream ends and the update stays as found.
        UpdateStatus::Empty => None,
    }
}

impl AshpdPortal {
    /// A stream of what `produce` sends, which runs for as long as the
    /// stream is held.
    fn stream_of<T, Fut>(&self, produce: impl FnOnce(UnboundedSender<T>) -> Fut) -> BoxStream<'static, T>
    where
        T: Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let (send, receive) = unbounded_channel();
        let producing = self.executor.spawn(produce(send));
        stream::unfold((receive, producing), |(mut receive, producing)| async move {
            receive.recv().await.map(|item| (item, (receive, producing)))
        })
        .boxed()
    }
}

impl UpdatePortal for AshpdPortal {
    fn commits(&self) -> BoxStream<'static, Commits> {
        let monitor = Arc::clone(&self.monitor);
        self.stream_of(|send| async move {
            let signals = match monitor.receive_update_available().await {
                Ok(signals) => signals,
                Err(error) => {
                    tracing::error!(%error, "couldn't listen for the Flatpak portal's updates");
                    return;
                }
            };
            let mut signals = pin!(signals);
            while let Some(info) = signals.next().await {
                if send.send(Commits::from(&info)).is_err() {
                    return;
                }
            }
        })
    }

    fn install(&self) -> BoxStream<'static, InstallStep> {
        let monitor = Arc::clone(&self.monitor);
        self.stream_of(|send| async move {
            // Listening starts before the install, so its first signal is heard.
            let progress = match monitor.receive_progress().await {
                Ok(progress) => progress,
                Err(error) => {
                    drop(send.send(InstallStep::Failed(("Update", error).into())));
                    return;
                }
            };
            let mut progress = pin!(progress);
            if let Err(error) = monitor.update(None, UpdateOptions::default()).await {
                drop(send.send(step_of_call_error(error)));
                return;
            }
            while let Some(signal) = progress.next().await {
                let Some(step) = step_of_progress(&signal) else {
                    if signal.status() == Some(UpdateStatus::Empty) {
                        return;
                    }
                    continue;
                };
                let ended = !matches!(step, InstallStep::Running { .. });
                if send.send(step).is_err() || ended {
                    return;
                }
            }
        })
    }

    fn relaunch(&self) -> BoxFuture<'static, Result<(), PortalFailure>> {
        let flatpak = Arc::clone(&self.flatpak);
        async move {
            flatpak
                .spawn(
                    "/",
                    &[COMMAND],
                    HashMap::<u32, OwnedFd>::new(),
                    HashMap::from([(RELAUNCHED, "1")]),
                    SpawnFlags::LatestVersion.into(),
                    SpawnOptions::default(),
                )
                .await
                .map(drop)
                .map_err(|error| ("Spawn", error).into())
        }
        .boxed()
    }
}
