//! A call's audio: what was chosen and what is in use, shared by every
//! connection, and the backend that captures and plays it.

/// The machine's audio devices and which a call uses.
mod devices;
/// The call's audio through `PipeWire`.
#[cfg(all(target_os = "linux", feature = "pipewire"))]
mod pipewire;
/// The call's audio through `WebRTC`'s own audio device.
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
mod webrtc;

use alloc::sync::Arc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use loaf_core::calls::{AudioDirection, DeviceChoice, Volume};
use loaf_core::ports::media_engine::MicrophoneError;

#[cfg(all(target_os = "linux", feature = "pipewire"))]
use self::pipewire as backend;
#[cfg(not(all(target_os = "linux", feature = "pipewire")))]
use self::webrtc as backend;

pub(super) use self::backend::{AudioNext, ConnectionAudio, MicrophoneCapture};
use self::devices::InUse;
use crate::messages;

/// The audio every connection shares: what was chosen, and what is in use
/// while a connection is open.
#[derive(Default)]
pub(super) struct EngineAudio {
    /// What was chosen and what is in use.
    state: Mutex<AudioState>,
    /// What the backend keeps for every connection.
    backend: backend::Backend,
}

/// What was chosen for a call's audio, and what is in use.
#[derive(Default)]
struct AudioState {
    /// What to capture from.
    input: DeviceChoice,
    /// What to play on.
    output: DeviceChoice,
    /// How loud the microphone is sent.
    microphone_volume: Volume,
    /// What is captured from; `None` while nothing is.
    input_in_use: Option<InUse>,
    /// What is played on; `None` while no connection is open.
    output_in_use: Option<InUse>,
    /// How many connections are open.
    open: usize,
}

impl AudioState {
    /// What is in use for `direction`.
    const fn in_use(&mut self, direction: AudioDirection) -> &mut Option<InUse> {
        match direction {
            AudioDirection::Input => &mut self.input_in_use,
            AudioDirection::Output => &mut self.output_in_use,
        }
    }

    /// What was chosen for `direction`.
    const fn choice(&self, direction: AudioDirection) -> &DeviceChoice {
        match direction {
            AudioDirection::Input => &self.input,
            AudioDirection::Output => &self.output,
        }
    }

    /// What is chosen for `direction` from now on.
    fn choose(&mut self, direction: AudioDirection, choice: &DeviceChoice) {
        match direction {
            AudioDirection::Input => self.input.clone_from(choice),
            AudioDirection::Output => self.output.clone_from(choice),
        }
    }
}

/// A connection counted as open until this is dropped.
pub(super) struct OpenConnection(Arc<EngineAudio>);

impl Drop for OpenConnection {
    /// With the last connection closed, the call's sound isn't played and
    /// nothing is in use.
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.open = state.open.saturating_sub(1);
        if state.open == 0 {
            state.input_in_use = None;
            state.output_in_use = None;
            // Under the state's lock, so a connection opening now finds the
            // backend closed.
            self.0.backend.last_closed();
        }
    }
}

/// Why a device of the machine can't be captured from or played on.
enum DeviceUnusable {
    /// The machine has none for that direction.
    NoDevice,
    /// The backend couldn't switch to it, in its own words.
    NotSwitched {
        /// The backend's own text.
        message: String,
    },
}

impl DeviceUnusable {
    /// Why, in words, for a device that captures or plays as `direction`
    /// says.
    fn into_message(self, direction: AudioDirection) -> String {
        match self {
            Self::NoDevice => messages::no_device_found(direction).to_owned(),
            Self::NotSwitched { message } => message,
        }
    }
}

impl From<DeviceUnusable> for MicrophoneError {
    /// Why the microphone isn't published, when its input is what can't be
    /// used.
    fn from(unusable: DeviceUnusable) -> Self {
        match unusable {
            DeviceUnusable::NoDevice => Self::NoInputDevice,
            DeviceUnusable::NotSwitched { message } => Self::InputNotOpened { message },
        }
    }
}

impl EngineAudio {
    /// What was chosen and what is in use. A poisoned lock only means a
    /// panic elsewhere; each value is assigned whole.
    fn state(&self) -> MutexGuard<'_, AudioState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one more connection as open, until what it returns is
    /// dropped. A connection is counted before it takes a device into use:
    /// the last one closing then leaves that device in use.
    pub(super) fn count_open(self: &Arc<Self>) -> OpenConnection {
        let mut state = self.state();
        state.open = state.open.saturating_add(1);
        OpenConnection(Arc::clone(self))
    }

    /// Holds `device` as what `direction` uses, while a connection is open.
    fn set_in_use(&self, direction: AudioDirection, device: InUse) {
        let mut state = self.state();
        if state.open > 0 {
            *state.in_use(direction) = Some(device);
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;

    use loaf_core::calls::{AudioDirection, DeviceChoice};

    use super::EngineAudio;
    use super::devices::InUse;

    /// The speakers, in use as the system's default.
    fn speakers() -> InUse {
        InUse {
            choice: DeviceChoice::SystemDefault,
            name: "Speakers".to_owned(),
        }
    }

    #[test]
    fn a_connection_opened_as_the_last_closes_keeps_its_output_in_use() {
        let audio = Arc::new(EngineAudio::default());
        let leaving = audio.count_open();
        audio.set_in_use(AudioDirection::Output, speakers());

        // The next call's connection opens while the last of this one's
        // closes.
        let joining = audio.count_open();
        audio.set_in_use(AudioDirection::Output, speakers());
        drop(leaving);

        assert_eq!(audio.state().output_in_use, Some(speakers()));
        drop(joining);
        assert_eq!(audio.state().output_in_use, None);
    }

    #[test]
    fn a_device_isnt_in_use_with_no_connection_open() {
        let audio = Arc::new(EngineAudio::default());

        audio.set_in_use(AudioDirection::Input, speakers());

        assert_eq!(audio.state().input_in_use, None);
    }
}
