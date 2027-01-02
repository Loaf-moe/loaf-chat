//! The Mac's audio devices, and being told when they or their formats
//! change.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::{self, NonNull};
use std::sync::{Mutex, PoisonError};

use block2::RcBlock;
use coreaudio::audio_unit::Scope;
use coreaudio::audio_unit::macos_helpers::{
    get_audio_device_ids, get_audio_device_supports_scope, get_default_device_id, get_device_name,
};
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectGetPropertyData, AudioObjectPropertyAddress,
    AudioObjectRemovePropertyListenerBlock, kAudioDevicePropertyDeviceCanBeDefaultDevice,
    kAudioDevicePropertyNominalSampleRate, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices, kAudioHardwarePropertyServiceRestarted,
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
            captures: !PlayOnly::includes(id)
                && get_audio_device_supports_scope(id, Scope::Input).unwrap_or(false)
                && can_be_default(id, kAudioObjectPropertyScopeInput),
            plays: get_audio_device_supports_scope(id, Scope::Output).unwrap_or(false)
                && can_be_default(id, kAudioObjectPropertyScopeOutput),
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

/// The Core Audio ids of the devices that played and didn't capture when
/// a voice-processing unit of this process opened; `None` while none is
/// open.
static PLAY_ONLY: Mutex<Option<BTreeSet<u32>>> = Mutex::new(None);

/// Marks the devices that only play, from before Apple's voice processing
/// opens until this is dropped. While the unit is open, outputs have an
/// input stream of their own: the copy of what is played, which the unit
/// listens to. With a headset as the call's devices the Mac's own
/// speakers get one too. It is no microphone, and Core Audio shows it only
/// to this process, so those devices are listed as what they were before
/// the unit opened. A device plugged in afterwards is listed as it is.
pub(super) struct PlayOnly;

impl PlayOnly {
    /// Marks the devices that play and don't capture now, before a
    /// voice-processing unit is opened.
    pub(super) fn mark() -> Self {
        let play_only = devices().map_or_else(
            |_unlisted| BTreeSet::new(),
            |devices| {
                devices
                    .into_iter()
                    .filter(|device| device.plays && !device.captures)
                    .map(|device| device.id)
                    .collect()
            },
        );
        *PLAY_ONLY.lock().unwrap_or_else(PoisonError::into_inner) = Some(play_only);
        Self
    }

    /// Whether the device `id` was marked as one that only plays.
    fn includes(id: u32) -> bool {
        PLAY_ONLY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|play_only| play_only.contains(&id))
    }
}

impl Drop for PlayOnly {
    fn drop(&mut self) {
        *PLAY_ONLY.lock().unwrap_or_else(PoisonError::into_inner) = None;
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
/// Two devices can carry one name: the system's default is the one found
/// when it is among them.
pub(super) fn device_id(name: &str, direction: Direction) -> Option<u32> {
    id_named(&devices().ok()?, default_id(direction), name, direction)
}

/// The id of the device among `devices` named `name` that goes in
/// `direction`: the one with the id `default` when it is so named, else
/// the first.
fn id_named(devices: &[Device], default: Option<u32>, name: &str, direction: Direction) -> Option<u32> {
    let mut named = devices
        .iter()
        .filter(|device| device.name == name && device.goes(direction))
        .map(|device| device.id);
    let first = named.next()?;
    Some(if default == Some(first) {
        first
    } else {
        named.find(|id| default == Some(*id)).unwrap_or(first)
    })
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

/// The value of the property `selector` in `scope` of the Core Audio
/// object `object`; `None` when the object has none of that size or went
/// away.
fn read<Value>(object: u32, selector: u32, scope: u32) -> Option<Value>
where
    Value: Copy + Default,
{
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut value = Value::default();
    let wanted = u32::try_from(size_of::<Value>()).ok()?;
    let mut size = wanted;
    #[expect(unsafe_code, reason = "Core Audio's properties are read through its C API")]
    // SAFETY: the address, the size and the value are live for the length
    // of the call, and Core Audio writes at most `size` bytes, which is
    // the size of the value.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && size == wanted).then_some(value)
}

/// The rate the device with the Core Audio id `device` runs at now, in
/// hertz; `None` when it went away.
pub(super) fn nominal_rate(device: u32) -> Option<u32> {
    let rate: f64 = read(
        device,
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
    )?;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a sample rate is a small positive whole number of hertz"
    )]
    Some(rate.round() as u32)
}

/// Whether the system offers the device with the Core Audio id `device`
/// as a default in the direction of `scope`. It doesn't for the devices
/// it makes for its own use, like the one Apple's voice processing runs
/// on.
fn can_be_default(device: u32, scope: u32) -> bool {
    read::<u32>(device, kAudioDevicePropertyDeviceCanBeDefaultDevice, scope).is_some_and(|can| can != 0)
}

/// One device's rate, watched until this is dropped.
pub(super) struct FormatWatch {
    /// The device's rate.
    _watch: PropertyWatch,
}

impl FormatWatch {
    /// Has `changed` called, on a thread of the system's, each time the
    /// rate of the device with the Core Audio id `device` changes.
    pub(super) fn start(device: u32, changed: impl Fn() + Send + Sync + 'static) -> Result<Self, AudioError> {
        Ok(Self {
            _watch: PropertyWatch::start(
                device,
                kAudioDevicePropertyNominalSampleRate,
                kAudioObjectPropertyScopeGlobal,
                &queue("moe.loaf.chat.audio-format"),
                Arc::new(changed),
            )?,
        })
    }
}

/// Core Audio's own restarts, watched until this is dropped. A restart
/// stops every stream and forgets every other watch.
pub(super) struct RestartWatch {
    /// The system's restart notice.
    _watch: PropertyWatch,
}

impl RestartWatch {
    /// Has `restarted` called, on a thread of the system's, each time
    /// Core Audio restarts.
    pub(super) fn start(restarted: impl Fn() + Send + Sync + 'static) -> Result<Self, AudioError> {
        Ok(Self {
            _watch: PropertyWatch::start(
                kAudioObjectSystemObject.unsigned_abs(),
                kAudioHardwarePropertyServiceRestarted,
                kAudioObjectPropertyScopeGlobal,
                &queue("moe.loaf.chat.audio-restart"),
                Arc::new(restarted),
            )?,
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

    /// A device that plays.
    fn output(id: u32, name: &str) -> Device {
        Device {
            id,
            name: name.to_owned(),
            captures: false,
            plays: true,
        }
    }

    #[test]
    fn of_two_devices_with_one_name_the_default_is_the_one_found() {
        let displays = [output(40, "Studio Display"), output(41, "Studio Display")];

        assert_eq!(
            id_named(&displays, Some(41), "Studio Display", Direction::Output),
            Some(41)
        );
        assert_eq!(
            id_named(&displays, Some(7), "Studio Display", Direction::Output),
            Some(40)
        );
        assert_eq!(id_named(&displays, Some(41), "Studio Display", Direction::Input), None);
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
        let _restarts = RestartWatch::start(|| {}).unwrap();
        if let Some(output) = default_id(Direction::Output) {
            let _format = FormatWatch::start(output, || {}).unwrap();
            assert!(nominal_rate(output).is_some_and(|rate| rate >= 8_000));
        }
    }
}
