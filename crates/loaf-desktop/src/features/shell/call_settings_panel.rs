//! The call settings panel: the device a call captures from and the one it
//! plays on, how loud each is, and the camera it films with. A change
//! applies at once.

use alloc::rc::Rc;

use gpui::{App, Div, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};
use loaf_core::calls::{AudioDevices, AudioSettings, DeviceChoice, DeviceName, Volume};

use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::list_row::IconName;
use crate::ui::select::Select;
use crate::ui::slider::Slider;
use crate::ui::text::{Text, TextStyle};
use crate::ui::theme::{SPACE_2, SPACE_4};

/// What reading the machine's devices again runs.
type OnList = Rc<dyn Fn(&mut Window, &mut App)>;

/// The machine's devices a call can use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallDevices {
    /// What it can capture sound from and play on.
    pub audio: AudioDevices,
    /// What it can film with.
    pub cameras: Cameras,
}

/// The call settings panel's three groups: "microphone", "sound" and
/// "camera".
#[derive(IntoElement)]
pub struct AudioPanel {
    /// The machine's inputs, as last read.
    inputs: Choices,
    /// The machine's outputs, as last read.
    outputs: Choices,
    /// How loud the microphone is sent.
    microphone_volume: Volume,
    /// How loud every call is played.
    playback_volume: Volume,
    /// The account's call, which takes the changes.
pub struct CallSettingsPanel {
    devices: CallDevices,
    call: Entity<ObservedCall>,
    /// Reads the machine's devices again, as a select's menu opens.
    on_list: OnList,
}

impl AudioPanel {
    /// The panel over `devices`, with `settings` as they stand, for the
    /// call `call`; `on_list` reads the devices again.
impl CallSettingsPanel {
    pub fn new(
        devices: &AudioDevices,
        settings: &AudioSettings,
        devices: CallDevices,
        call: Entity<ObservedCall>,
        on_list: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            inputs: Choices::new(
                &devices.inputs,
                devices.default_input.as_ref(),
                &settings.input,
                messages::NO_INPUT_DEVICE,
            ),
            outputs: Choices::new(
                &devices.outputs,
                devices.default_output.as_ref(),
                &settings.output,
                messages::NO_OUTPUT_DEVICE,
            ),
            microphone_volume: settings.microphone_volume,
            playback_volume: settings.playback_volume,
            call,
            on_list: Rc::new(on_list),
        }
    }
}

/// A device as a select lists it: what the machine calls it, then its
/// name.
type Listed<'device> = (&'device str, &'device str);

/// One kind of device as a select lists it.
struct Choices {
    /// The machine's devices: the select's rows after its first, which is
    /// the system's default. None on a machine with no device.
    devices: Vec<DeviceName>,
    /// The rows' words. None on a machine with no device.
    rows: Vec<SharedString>,
    /// The row that is the current choice; `None` for a chosen device the
    /// machine doesn't have now.
    chosen: Option<usize>,
    /// What the select reads.
    label: SharedString,
}

impl Choices {
    /// The rows for `devices`, of which the system uses the one named
    /// `default`, with `chosen` the id of the current choice, or `None`
    /// for the system's default; `none` is what the select reads on a
    /// machine with no device.
    fn new(devices: &[DeviceName], default: Option<&DeviceName>, choice: &DeviceChoice, none: &'static str) -> Self {
    fn new(devices: &[Listed<'_>], default: Option<&str>, chosen: Option<&str>, none: &'static str) -> Self {
        if devices.is_empty() {
            return Self {
                devices: Vec::new(),
                rows: Vec::new(),
                chosen: None,
                label: none.into(),
            };
        }
        let system_default: SharedString = messages::system_default(default.map(DeviceName::as_str)).into();
        let listed = devices.iter().map(|device| device.as_str().to_owned().into());
        let rows = [system_default.clone()].into_iter().chain(listed).collect();
        let (chosen, label) = match choice {
            DeviceChoice::SystemDefault => (Some(0), system_default),
            DeviceChoice::Device(name) => (
                devices
                    .iter()
                    .position(|device| device == name)
                    .map(|place| place.saturating_add(1)),
                name.as_str().to_owned().into(),
            ),
        };
        Self {
            devices: devices.to_vec(),
            rows,
            chosen,
            label,
        }
    }

    /// The choice the row at `place` is: the system's default first, then
    /// each device.
    fn choice_at(devices: &[DeviceName], place: usize) -> DeviceChoice {
        place
            .checked_sub(1)
            .and_then(|device| devices.get(device))
            .cloned()
            .into()
    }
}

/// The camera a select reports as `key`.
fn camera_keyed(key: &str) -> CameraChoice {
    id_keyed(key).map_or(CameraChoice::SystemDefault, CameraChoice::Camera)
}

/// A group titled `title`: a select, over a slider when it has one.
fn draw_group(title: &'static str, select: Select, slider: Option<Slider>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .child(Text::new(TextStyle::TitleSm, title))
        .child(select)
        .children(slider)
}

impl RenderOnce for AudioPanel {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (inputs, outputs) = (self.inputs, self.outputs);
        let no_input = inputs.rows.is_empty();
        let (list_inputs, list_outputs) = (Rc::clone(&self.on_list), self.on_list);
        let (input, output, microphone, sound) = (self.call.clone(), self.call.clone(), self.call.clone(), self.call);
        let (input_devices, output_devices) = (inputs.devices, outputs.devices);
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(draw_group(
                messages::MICROPHONE,
                Select::new("input", inputs.label, inputs.rows, inputs.chosen)
                    .on_open(move |window, cx| list_inputs(window, cx))
                    .on_choose(move |place, _, cx| {
                        input.read(cx).choose_input(Choices::choice_at(&input_devices, place));
                    }),
                Slider::new(
                    messages::MICROPHONE_VOLUME,
                    self.microphone_volume.percent(),
                    Volume::TOP,
                )
                .icon(IconName::Mic)
                .disabled(no_input)
                .on_change(move |percent, _, cx| {
                    if let Ok(volume) = Volume::try_from(percent) {
                        microphone.read(cx).set_microphone_volume(volume);
                    }
                }),
            ))
            .child(draw_group(
                messages::SOUND,
                Select::new("output", outputs.label, outputs.rows, outputs.chosen)
                    .on_open(move |window, cx| list_outputs(window, cx))
                    .on_choose(move |place, _, cx| {
                        output
                            .read(cx)
                            .choose_output(Choices::choice_at(&output_devices, place));
                    }),
                Slider::new(messages::SOUND_VOLUME, self.playback_volume.percent(), Volume::TOP)
                    .icon(IconName::Volume2)
                    .on_change(move |percent, _, cx| {
                        if let Ok(volume) = Volume::try_from(percent) {
                            sound.read(cx).set_playback_volume(volume);
                        }
                    }),
            ))
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{AudioDeviceId, Camera};

    use super::*;

    #[test]
    fn a_chosen_device_the_machine_lacks_is_read_and_not_ticked() {
        let devices = [DeviceName::from("MacBook Pro Microphone")];
        let default = DeviceName::from("MacBook Pro Microphone");
        let gone = DeviceChoice::Device(DeviceName::from("Yeti Nano"));
        let choices = Choices::new(&devices, Some(&default), &gone, "none");
        let choices = Choices::of_audio(&devices, Some("MacBook Pro Microphone"), &gone, "none");
        assert_eq!((choices.chosen, choices.label.as_ref()), (None, "Yeti Nano"));
        assert_eq!(choices.rows.len(), 2);

        let here = DeviceChoice::Device(DeviceName::from("MacBook Pro Microphone"));
        let choices = Choices::new(&devices, Some(&default), &here, "none");
        let choices = Choices::of_audio(&devices, Some("MacBook Pro Microphone"), &here, "none");
        assert_eq!(choices.chosen, Some(1));
    }

    #[test]
    fn a_row_is_the_default_or_the_device_listed_there() {
        let devices = [DeviceName::from("default"), DeviceName::from("Yeti Nano")];
        assert_eq!(Choices::choice_at(&devices, 0), DeviceChoice::SystemDefault);
        // A device may be named like the default.
        assert_eq!(
            Choices::choice_at(&devices, 1),
            DeviceChoice::Device(DeviceName::from("default"))
        );
        assert_eq!(
            Choices::choice_at(&devices, 2),
            DeviceChoice::Device(DeviceName::from("Yeti Nano"))
        );
    }

    #[test]
    fn the_cameras_are_listed_under_the_systems_default_with_the_chosen_one_ticked() {
        let cameras = Cameras::new(
            vec![
                Camera::new("FaceTime HD Camera", "FaceTime HD Camera"),
                Camera::new("Studio Display Camera", "Studio Display Camera"),
            ],
            Some("FaceTime HD Camera".into()),
        );

        let chosen = CameraChoice::Camera("Studio Display Camera".into());
        let choices = Choices::of_cameras(&cameras, &chosen);
        assert_eq!(choices.options.len(), 3);
        assert_eq!(
            (choices.chosen, choices.label.as_ref()),
            (Some(2), "Studio Display Camera")
        );

        let gone = CameraChoice::Camera("Unplugged Webcam".into());
        let choices = Choices::of_cameras(&cameras, &gone);
        assert_eq!((choices.chosen, choices.label.as_ref()), (None, "Unplugged Webcam"));

        assert_eq!(
            Choices::of_cameras(&cameras, &CameraChoice::SystemDefault).chosen,
            Some(0)
        );
        assert_eq!(Choices::of_cameras(&Cameras::default(), &chosen).options.len(), 0);
    }

    #[test]
    fn a_reported_key_is_the_camera_it_was_listed_for() {
        let listed = format!("{DEVICE_KEY}Studio Display Camera");
        assert_eq!(
            camera_keyed(&listed),
            CameraChoice::Camera("Studio Display Camera".into())
        );
        assert_eq!(camera_keyed(DEFAULT_KEY), CameraChoice::SystemDefault);
    }
}
