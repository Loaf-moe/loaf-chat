//! The Mac's audio devices, and being told when they or their formats
//! change.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::NonNull;

use block2::RcBlock;
use coreaudio::audio_unit::Scope;
use coreaudio::audio_unit::macos_helpers::{
    get_audio_device_ids, get_audio_device_supports_scope, get_default_device_id, get_device_name,
};
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectPropertyAddress, AudioObjectRemovePropertyListenerBlock,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreamConfiguration,
    kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};

use super::refused;
use crate::audio::devices::Direction;
use crate::audio::{AudioDevices, AudioError, AudioOperation};

/// One of the Mac's audio devices.
struct Device {
    /// Its Core Audio id.
    id: u32,
    /// The name the system shows for it.
    name: String,
    /// Whether sound can be captured from it.
    captures: bool,
    /// Whether sound can be played on it.
    plays: bool,
}

impl Device {
    /// The device with the Core Audio id `id`; `None` when it went away
    /// while it was read.
    fn read(id: u32) -> Option<Self> {
        Some(Self {
            id,
            name: get_device_name(id).ok()?,
            captures: get_audio_device_supports_scope(id, Scope::Input).unwrap_or(false),
            plays: get_audio_device_supports_scope(id, Scope::Output).unwrap_or(false),
        })
    }

    /// Whether sound goes through it in `direction`.
    const fn goes(&self, direction: Direction) -> bool {
        match direction {
            Direction::Input => self.captures,
            Direction::Output => self.plays,
        }
    }
}

/// Every audio device the Mac has now.
fn devices() -> Result<Vec<Device>, AudioError> {
    let ids = get_audio_device_ids().map_err(refused(AudioOperation::ListDevices))?;
    Ok(ids.into_iter().filter_map(Device::read).collect())
}

/// The names of `devices` that go in `direction`, each once. A headset is
/// two devices of one name, one for each direction.
fn names(devices: &[Device], direction: Direction) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for device in devices.iter().filter(|device| device.goes(direction)) {
        if !names.contains(&device.name) {
            names.push(device.name.clone());
        }
    }
    names
}

/// The name of the device among `devices` the system uses by default in
/// `direction`.
fn default_name(devices: &[Device], direction: Direction) -> Option<String> {
    let default = default_id(direction)?;
    devices
        .iter()
        .find(|device| device.id == default && device.goes(direction))
        .map(|device| device.name.clone())
}

/// The Mac's audio devices by name, and which the system uses by default.
///
/// # Errors
///
/// When Core Audio doesn't give its list of devices.
pub fn list_devices() -> Result<AudioDevices, AudioError> {
    let devices = devices()?;
    Ok(AudioDevices {
        inputs: names(&devices, Direction::Input),
        default_input: default_name(&devices, Direction::Input),
        outputs: names(&devices, Direction::Output),
        default_output: default_name(&devices, Direction::Output),
    })
}

/// The Core Audio id of the device named `name` that goes in `direction`.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the call's audio, which the next change adds")
)]
pub(super) fn device_id(name: &str, direction: Direction) -> Option<u32> {
    devices()
        .ok()?
        .into_iter()
        .find(|device| device.name == name && device.goes(direction))
        .map(|device| device.id)
}

/// The Core Audio id of the device the system uses by default in
/// `direction`; `None` when the Mac has none.
pub(super) fn default_id(direction: Direction) -> Option<u32> {
    // Core Audio answers with the id 0 when there is no such device.
    get_default_device_id(matches!(direction, Direction::Input)).filter(|&id| id != 0)
}

/// What a watch calls when what it watches changed.
type Changed = Arc<dyn Fn() + Send + Sync>;

/// The block Core Audio calls with the properties that changed.
type ListenerBlock = RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>;

/// One property of one Core Audio object, watched until this is dropped.
struct PropertyWatch {
    /// The object whose property it is.
    object: u32,
    /// Which property.
    address: AudioObjectPropertyAddress,
    /// The queue Core Audio calls the block on.
    queue: DispatchRetained<DispatchQueue>,
    /// What Core Audio calls. It holds the block for as long as a call of
    /// it can still be made.
    block: ListenerBlock,
}

#[expect(unsafe_code, reason = "a block is passed from the thread that made it")]
// SAFETY: the block's closure is `Send + Sync`, and the block itself is only
// ever handed back to Core Audio, which may be done from any thread.
unsafe impl Send for PropertyWatch {}

impl PropertyWatch {
    /// Has `changed` called on `queue` each time the property `selector`
    /// in `scope` of `object` changes.
    fn start(
        object: u32,
        selector: u32,
        scope: u32,
        queue: &DispatchRetained<DispatchQueue>,
        changed: Changed,
    ) -> Result<Self, AudioError> {
        let address = AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain,
        };
        let block: ListenerBlock =
            RcBlock::new(move |_count: u32, _addresses: NonNull<AudioObjectPropertyAddress>| changed());
        #[expect(unsafe_code, reason = "Core Audio's listeners are registered through its C API")]
        // SAFETY: the address is a live value for the length of the call,
        // and the queue and the block are live objects Core Audio retains.
        let status = unsafe {
            AudioObjectAddPropertyListenerBlock(object, NonNull::from(&address), Some(queue), RcBlock::as_ptr(&block))
        };
        coreaudio::Error::from_os_status(status).map_err(refused(AudioOperation::WatchDevices))?;
        Ok(Self {
            object,
            address,
            queue: queue.clone(),
            block,
        })
    }
}

impl Drop for PropertyWatch {
    fn drop(&mut self) {
        #[expect(unsafe_code, reason = "Core Audio's listeners are removed through its C API")]
        // SAFETY: the same object, address, queue and block the listener
        // was added with, all still live.
        let _status = unsafe {
            AudioObjectRemovePropertyListenerBlock(
                self.object,
                NonNull::from(&self.address),
                Some(&self.queue),
                RcBlock::as_ptr(&self.block),
            )
        };
    }
}

/// A queue of its own for a watch's calls, one at a time.
fn queue(label: &str) -> DispatchRetained<DispatchQueue> {
    DispatchQueue::new(label, DispatchQueueAttr::SERIAL)
}

/// The Mac's devices and defaults, watched until this is dropped.
pub struct DeviceWatch {
    /// The list of devices and each direction's default.
    _watches: [PropertyWatch; 3],
}

impl DeviceWatch {
    /// Has `changed` called, on a thread of the system's, each time the
    /// Mac's devices or one of its defaults change.
    ///
    /// # Errors
    ///
    /// When Core Audio refuses a listener.
    pub fn start(changed: impl Fn() + Send + Sync + 'static) -> Result<Self, AudioError> {
        let changed: Changed = Arc::new(changed);
        let queue = queue("moe.loaf.chat.audio-devices");
        let system = kAudioObjectSystemObject.unsigned_abs();
        let watch = |selector| {
            PropertyWatch::start(
                system,
                selector,
                kAudioObjectPropertyScopeGlobal,
                &queue,
                Arc::clone(&changed),
            )
        };
        Ok(Self {
            _watches: [
                watch(kAudioHardwarePropertyDevices)?,
                watch(kAudioHardwarePropertyDefaultInputDevice)?,
                watch(kAudioHardwarePropertyDefaultOutputDevice)?,
            ],
        })
    }
}

/// One device's format in one direction, watched until this is dropped.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the call's audio, which the next change adds")
)]
pub(super) struct FormatWatch {
    /// The device's rate and its channels.
    _watches: [PropertyWatch; 2],
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by the call's audio, which the next change adds")
)]
impl FormatWatch {
    /// Has `changed` called, on a thread of the system's, each time the
    /// rate or the channels of the device with the Core Audio id `device`
    /// change in `direction`.
    pub(super) fn start(
        device: u32,
        direction: Direction,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, AudioError> {
        let changed: Changed = Arc::new(changed);
        let queue = queue("moe.loaf.chat.audio-format");
        let scope = match direction {
            Direction::Input => kAudioObjectPropertyScopeInput,
            Direction::Output => kAudioObjectPropertyScopeOutput,
        };
        Ok(Self {
            _watches: [
                PropertyWatch::start(
                    device,
                    kAudioDevicePropertyNominalSampleRate,
                    kAudioObjectPropertyScopeGlobal,
                    &queue,
                    Arc::clone(&changed),
                )?,
                PropertyWatch::start(device, kAudioDevicePropertyStreamConfiguration, scope, &queue, changed)?,
            ],
        })
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_machine_lists_its_default_among_its_devices() {
        let devices = list_devices().unwrap();
        if let Some(default) = &devices.default_input {
            assert!(devices.inputs.contains(default), "{devices:?}");
        }
        if let Some(default) = &devices.default_output {
            assert!(devices.outputs.contains(default), "{devices:?}");
        }
    }

    #[test]
    fn a_listed_device_is_found_by_its_name() {
        let devices = list_devices().unwrap();
        for name in &devices.outputs {
            assert!(device_id(name, Direction::Output).is_some(), "{name}");
        }
        for name in &devices.inputs {
            assert!(device_id(name, Direction::Input).is_some(), "{name}");
        }
        assert_eq!(device_id("no device has this name", Direction::Output), None);
    }

    #[test]
    fn the_devices_and_a_devices_format_can_be_watched() {
        let _devices = DeviceWatch::start(|| {}).unwrap();
        if let Some(output) = default_id(Direction::Output) {
            let _format = FormatWatch::start(output, Direction::Output, || {}).unwrap();
        }
    }
}
