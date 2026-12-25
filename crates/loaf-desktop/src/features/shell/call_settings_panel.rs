//! The call settings panel: the device a call captures from and the one it
//! plays on, how loud each is, and the camera it films with. A change
//! applies at once.

use alloc::rc::Rc;

use gpui::{App, Div, Entity, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div};
use loaf_core::calls::{AudioDevices, CallSettings, CameraChoice, CameraId, Cameras, DeviceChoice, DeviceName, Volume};

use crate::bridge::ObservedCall;
use crate::messages;
use crate::ui::icon::IconName;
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
pub struct CallSettingsPanel {
    /// The machine's inputs, as last read.
    inputs: Choices<DeviceName>,
    /// The machine's outputs, as last read.
    outputs: Choices<DeviceName>,
    /// The machine's cameras, as last read.
    cameras: Choices<CameraId>,
    /// How loud the microphone is sent.
    microphone_volume: Volume,
    /// How loud every call is played.
    playback_volume: Volume,
    /// The account's call, which takes the changes.
    call: Entity<ObservedCall>,
    /// Reads the machine's devices again, as a select's menu opens.
    on_list: OnList,
}

impl CallSettingsPanel {
    /// The panel over `devices`, with `settings` as they stand, for the
    /// call `call`; `on_list` reads the devices again.
    pub fn new(
        devices: &CallDevices,
        settings: &CallSettings,
        call: Entity<ObservedCall>,
        on_list: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let audio = &devices.audio;
        Self {
            inputs: Choices::of_audio(
                &audio.inputs,
                audio.default_input.as_ref(),
                &settings.input,
                messages::NO_INPUT_DEVICE,
            ),
            outputs: Choices::of_audio(
                &audio.outputs,
                audio.default_output.as_ref(),
                &settings.output,
                messages::NO_OUTPUT_DEVICE,
            ),
            cameras: Choices::of_cameras(&devices.cameras, &settings.camera),
            microphone_volume: settings.microphone_volume,
            playback_volume: settings.playback_volume,
            call,
            on_list: Rc::new(on_list),
        }
    }
}

/// One kind of device as a select lists it, each known by an `Id`.
struct Choices<Id> {
    /// The machine's devices: the select's rows after its first, which is
    /// the system's default. None on a machine with no device.
    devices: Vec<Id>,
    /// The rows' words. None on a machine with no device.
    rows: Vec<SharedString>,
    /// The row that is the current choice; `None` for a chosen device the
    /// machine doesn't have now.
    chosen: Option<usize>,
    /// What the select reads.
    label: SharedString,
}

impl<Id: Clone + PartialEq> Choices<Id> {
    /// The rows for `devices`, each with its name, of which the system
    /// uses the one named `default`. `chosen` is the current choice with
    /// what it reads as when the machine lacks it, or `None` for the
    /// system's default; `none` is what the select reads on a machine with
    /// no device.
    fn new(devices: &[(Id, &str)], default: Option<&str>, chosen: Option<(&Id, &str)>, none: &'static str) -> Self {
        if devices.is_empty() {
            return Self {
                devices: Vec::new(),
                rows: Vec::new(),
                chosen: None,
                label: none.into(),
            };
        }
        let system_default: SharedString = messages::system_default(default).into();
        let listed = devices.iter().map(|&(_, name)| name.to_owned().into());
        let rows = [system_default.clone()].into_iter().chain(listed).collect();
        let (chosen, label) = match chosen {
            None => (Some(0), system_default),
            Some((id, lacking)) => {
                let place = devices.iter().position(|(listed, _)| listed == id);
                let name = place
                    .and_then(|place| devices.get(place))
                    .map_or(lacking, |&(_, name)| name);
                (place.map(|place| place.saturating_add(1)), name.to_owned().into())
            }
        };
        Self {
            devices: devices.iter().map(|(id, _)| id.clone()).collect(),
            rows,
            chosen,
            label,
        }
    }

    /// The device the row at `place` is; `None` for the first row, which
    /// is the system's default.
    fn device_at(devices: &[Id], place: usize) -> Option<Id> {
        place.checked_sub(1).and_then(|device| devices.get(device)).cloned()
    }
}

impl Choices<DeviceName> {
    /// The rows for the audio `devices` of one direction, of which the
    /// system uses `default`, with `choice` the current one.
    fn of_audio(
        devices: &[DeviceName],
        default: Option<&DeviceName>,
        choice: &DeviceChoice,
        none: &'static str,
    ) -> Self {
        let listed: Vec<(DeviceName, &str)> = devices.iter().map(|device| (device.clone(), device.as_str())).collect();
        let chosen = match choice {
            DeviceChoice::SystemDefault => None,
            DeviceChoice::Device(name) => Some((name, name.as_str())),
        };
        Self::new(&listed, default.map(DeviceName::as_str), chosen, none)
    }
}

impl Choices<CameraId> {
    /// The rows for `cameras`, with `choice` the current one. A camera the
    /// machine lacks reads as the machine called it.
    fn of_cameras(cameras: &Cameras, choice: &CameraChoice) -> Self {
        let listed: Vec<(CameraId, &str)> = cameras
            .cameras
            .iter()
            .map(|camera| (camera.id.clone(), camera.name.as_str()))
            .collect();
        let chosen = match choice {
            CameraChoice::SystemDefault => None,
            CameraChoice::Camera(id) => Some((id, id.as_str())),
        };
        let default = cameras
            .chosen(&CameraChoice::SystemDefault)
            .map(|camera| camera.name.as_str());
        Self::new(&listed, default, chosen, messages::NO_CAMERA_DEVICE)
    }
}

/// The id of the device a select reports as `key`; `None` for the system's
/// default.
fn id_keyed<Id>(key: &str) -> Option<Id>
where
    Id: From<String>,
{
    key.strip_prefix(DEVICE_KEY).map(|id| Id::from(id.to_owned()))
}

/// The audio device a select reports as `key`.
fn choice_keyed(key: &str) -> DeviceChoice {
    id_keyed(key).map_or(DeviceChoice::SystemDefault, DeviceChoice::Device)
}

/// The camera a select reports as `key`.
fn camera_keyed(key: &str) -> CameraChoice {
    id_keyed(key).map_or(CameraChoice::SystemDefault, CameraChoice::Camera)
}

/// A group of a settings panel, titled `title` over `control`.
pub(super) fn draw_group(title: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(SPACE_2)
        .child(Text::new(TextStyle::TitleSm, title))
        .child(control)
}

impl RenderOnce for CallSettingsPanel {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let (inputs, outputs, cameras) = (self.inputs, self.outputs, self.cameras);
        let no_input = inputs.rows.is_empty();
        let (list_inputs, list_outputs, list_cameras) =
            (Rc::clone(&self.on_list), Rc::clone(&self.on_list), self.on_list);
        let (input, output, microphone, sound, camera) = (
            self.call.clone(),
            self.call.clone(),
            self.call.clone(),
            self.call.clone(),
            self.call,
        );
        let (input_devices, output_devices, camera_devices) = (inputs.devices, outputs.devices, cameras.devices);
        div()
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .child(
                draw_group(
                    messages::MICROPHONE,
                    Select::new("input", inputs.label, inputs.options, inputs.chosen)
                        .on_open(move |window, cx| list_inputs(window, cx))
                        .on_choose(move |key, _, cx| input.read(cx).choose_input(choice_keyed(key))),
                )
                .child(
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
                ),
            )
            .child(
                draw_group(
                    messages::SOUND,
                    Select::new("output", outputs.label, outputs.options, outputs.chosen)
                        .on_open(move |window, cx| list_outputs(window, cx))
                        .on_choose(move |key, _, cx| output.read(cx).choose_output(choice_keyed(key))),
                )
                .child(
                    Slider::new(messages::SOUND_VOLUME, settings.playback_volume.percent(), Volume::TOP)
                        .icon(IconName::Volume2)
                        .on_change(move |percent, _, cx| {
                            if let Ok(volume) = Volume::try_from(percent) {
                                sound.read(cx).set_playback_volume(volume);
                            }
                        }),
                ),
            )
            .child(draw_group(
                messages::CAMERA,
                Select::new("camera", cameras.label, cameras.rows, cameras.chosen)
                    .on_open(move |window, cx| list_cameras(window, cx))
                    .on_choose(move |key, _, cx| camera.read(cx).choose_camera(camera_keyed(key))),
            ))
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::Camera;

    use super::*;

    #[test]
    fn a_chosen_device_the_machine_lacks_is_read_and_not_ticked() {
        let devices = [DeviceName::from("MacBook Pro Microphone")];
        let default = DeviceName::from("MacBook Pro Microphone");
        let gone = DeviceChoice::Device(DeviceName::from("Yeti Nano"));
        let choices = Choices::of_audio(&devices, Some(&default), &gone, "none");
        assert_eq!((choices.chosen, choices.label.as_ref()), (None, "Yeti Nano"));
        assert_eq!(choices.rows.len(), 2);

        let here = DeviceChoice::Device(DeviceName::from("MacBook Pro Microphone"));
        let choices = Choices::of_audio(&devices, Some(&default), &here, "none");
        assert_eq!(choices.chosen, Some(1));
    }

    #[test]
    fn a_row_is_the_default_or_the_device_listed_there() {
        let devices = [DeviceName::from("default"), DeviceName::from("Yeti Nano")];
        assert_eq!(Choices::device_at(&devices, 0), None);
        // A device may be named like the default.
        assert_eq!(Choices::device_at(&devices, 1), Some(DeviceName::from("default")));
        assert_eq!(Choices::device_at(&devices, 2), Some(DeviceName::from("Yeti Nano")));
    }

    #[test]
    fn the_cameras_are_listed_under_the_systems_default_with_the_chosen_one_ticked() {
        let cameras = Cameras::new(
            vec![
                Camera::new("0x1420000005ac8600", "FaceTime HD Camera"),
                Camera::new("0x1100000005ac1112", "Studio Display Camera"),
            ],
            Some("0x1420000005ac8600".into()),
        );

        let chosen = CameraChoice::Camera("0x1100000005ac1112".into());
        let choices = Choices::of_cameras(&cameras, &chosen);
        assert_eq!(choices.rows.len(), 3);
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
        assert_eq!(Choices::of_cameras(&Cameras::default(), &chosen).rows.len(), 0);
    }
}
