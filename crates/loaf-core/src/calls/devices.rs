//! The audio devices a call uses, where they aren't the ones chosen.

use super::audio::{AudioDirection, DeviceChoice};
use super::reports::Reports;
use crate::ports::media_engine::MediaEngine;

/// A call moving to another device by itself. The choice stays as it was,
/// for the next call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceSwitch {
    /// The device the call was using went away, and another took over.
    FellBack {
        /// Whether the device captured or played.
        direction: AudioDirection,
        /// The name of the device that went away.
        gone: String,
        /// The name of the device in use now.
        now: String,
    },
    /// The chosen device is back, and in use again.
    Returned {
        /// Whether it captures or plays.
        direction: AudioDirection,
        /// Its name.
        device: String,
    },
}

/// Each device switch during the account's calls, as it happens.
pub type DeviceSwitches = Reports<DeviceSwitch>;

/// Has `media` capture from or play on `choice`. A device it can't move to
/// is logged; the choice stays, and is tried again when a call starts.
pub(crate) fn choose_device(media: &dyn MediaEngine, direction: AudioDirection, choice: &DeviceChoice) {
    let chosen = match direction {
        AudioDirection::Input => media.choose_input(choice),
        AudioDirection::Output => media.choose_output(choice),
    };
    if let Err(error) = chosen {
        tracing::warn!(%error, ?direction, "the media engine couldn't use the chosen device");
    }
}
