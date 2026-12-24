//! The audio devices a call uses, where they aren't the ones chosen.

use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use super::audio::{AudioDirection, AudioSettings, DeviceChoice};
use crate::ports::media_engine::MediaEngine;

/// How many fallbacks wait for a reader that is behind before the oldest
/// is dropped.
const WAITING_FALLBACKS: usize = 8;

/// A device a call was using went away, and another took over. The choice
/// stays as it was, for the next call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFallback {
    /// Whether the device captured or played.
    pub direction: AudioDirection,
    /// The name of the device that went away.
    pub gone: String,
    /// The name of the device in use now.
    pub now: String,
}

/// Each device that falls back during the account's calls, as it happens.
#[derive(Debug)]
pub struct DeviceFallbacks {
    /// The fallbacks; `None` for a sign-in that has ended.
    fallbacks: Option<broadcast::Receiver<DeviceFallback>>,
}

impl DeviceFallbacks {
    /// Where the account's calls report their fallbacks.
    pub(crate) fn sender() -> broadcast::Sender<DeviceFallback> {
        broadcast::Sender::new(WAITING_FALLBACKS)
    }

    /// The fallbacks `sender` reports from here on.
    pub(crate) fn of(sender: &broadcast::Sender<DeviceFallback>) -> Self {
        Self {
            fallbacks: Some(sender.subscribe()),
        }
    }

    /// Fallbacks that have ended, for a sign-in that has.
    pub(crate) const fn ended() -> Self {
        Self { fallbacks: None }
    }

    /// The next device to fall back; `None` once the account has been
    /// signed out. A reader that is far behind skips to the newest.
    pub async fn next(&mut self) -> Option<DeviceFallback> {
        let fallbacks = self.fallbacks.as_mut()?;
        loop {
            match fallbacks.recv().await {
                Ok(fallback) => return Some(fallback),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return None,
            }
        }
    }
}

/// Has `media` capture from and play on what `settings` choose, for a call
/// that starts now. A chosen device the machine doesn't have gives the
/// system's default for this call. A device `media` can't move to is
/// logged.
pub(crate) fn use_chosen_devices(media: &dyn MediaEngine, settings: &AudioSettings) {
    let devices = media.audio_devices();
    let default = DeviceChoice::SystemDefault;
    let input = if devices
        .as_ref()
        .is_ok_and(|devices| !devices.has_input(&settings.input))
    {
        &default
    } else {
        &settings.input
    };
    let output = if devices
        .as_ref()
        .is_ok_and(|devices| !devices.has_output(&settings.output))
    {
        &default
    } else {
        &settings.output
    };
    choose_device(media, AudioDirection::Input, input);
    choose_device(media, AudioDirection::Output, output);
}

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
