//! A call's audio on macOS, through Core Audio.

use alloc::string::ToString as _;

use super::{AudioError, AudioOperation};

mod devices;
#[expect(dead_code, reason = "opened by the call's audio, which the next change adds")]
mod unit;

pub use devices::{DeviceWatch, list_devices};

/// Core Audio's refusal of `operation`, with its code and text.
pub(super) fn refused(operation: AudioOperation) -> impl FnOnce(coreaudio::Error) -> AudioError {
    move |error| AudioError::Refused {
        operation,
        code: Some(error.as_os_status()),
        text: error.to_string(),
    }
}
