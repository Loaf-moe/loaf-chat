//! Later launches of the app where the running copy listens for them
//! itself (`single_instance`): on Linux and Windows.

use std::io;

use gpui::App;
use tokio::sync::mpsc::UnboundedReceiver;

use super::refocus;
use crate::single_instance::Claim;

/// Later launches of the app, as the running copy hears of them; none when
/// its place couldn't be claimed.
pub(super) struct Launches(Option<UnboundedReceiver<()>>);

impl Launches {
    /// This run's later launches for `claim`, or `None` when a copy is
    /// already running and was told about this launch. A place that can't
    /// be claimed is logged, and the app runs without single instance.
    pub(super) fn from_claim(claim: io::Result<Claim>) -> Option<Self> {
        match claim {
            Ok(Claim::Running) => {
                tracing::info!("loaf is already running; told it about this launch");
                None
            }
            Ok(Claim::First(instance)) => Some(Self(Some(instance.listen_for_launches()))),
            Err(error) => {
                tracing::error!(%error, "couldn't claim the running copy's place; running without single instance");
                Some(Self(None))
            }
        }
    }
}

/// Brings the window forward at each later launch.
pub(super) fn refocus_on_launch(launches: Launches, cx: &mut App) {
    let Some(mut launches) = launches.0 else {
        return;
    };
    cx.spawn(async move |cx| {
        while launches.recv().await.is_some() {
            cx.update(refocus);
        }
    })
    .detach();
}
