//! The machine's audio devices for one direction, which of them a call
//! uses, and what to do when they change.

use loaf_codecs::audio as codecs;
use loaf_core::calls::{AudioDirection, DeviceChoice};

/// The machine's inputs or its outputs. A device is known by its name
/// here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Listed {
    /// The name of the device the system uses by default; `None` when the
    /// machine has none.
    default: Option<String>,
    /// The devices' names.
    names: Vec<String>,
}

/// The device a call captures from or plays on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InUse {
    /// Whether it is used as the system's default or as itself.
    pub choice: DeviceChoice,
    /// Its name.
    pub name: String,
}

/// What a change of the machine's devices means for the one in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DeviceChange {
    /// It is still the one to use.
    None,
    /// The system's default is another device now, and the one in use is
    /// still on the machine.
    Followed,
    /// The one in use went away, and the system's default takes over.
    FellBack {
        /// The name of the device that went away.
        gone: String,
        /// The name of the system's default.
        now: String,
    },
}

impl Listed {
    /// The inputs or the outputs among `devices`, as `direction` says.
    pub(super) fn of(devices: &codecs::AudioDevices, direction: AudioDirection) -> Self {
        match direction {
            AudioDirection::Input => Self {
                default: devices.default_input.clone(),
                names: devices.inputs.clone(),
            },
            AudioDirection::Output => Self {
                default: devices.default_output.clone(),
                names: devices.outputs.clone(),
            },
        }
    }

    /// The name of the device the system uses by default.
    pub(super) fn default_name(&self) -> Option<&str> {
        self.default.as_deref()
    }

    /// The device to use for `choice`: the system's default when `choice`
    /// is a device the machine doesn't have. `None` when the machine has no
    /// device at all.
    pub(super) fn select(&self, choice: &DeviceChoice) -> Option<InUse> {
        let default = self.default.as_ref()?;
        Some(match choice {
            DeviceChoice::Device(name) if self.has(name.as_str()) => InUse {
                choice: choice.clone(),
                name: name.as_str().to_owned(),
            },
            DeviceChoice::SystemDefault | DeviceChoice::Device(_) => InUse {
                choice: DeviceChoice::SystemDefault,
                name: default.clone(),
            },
        })
    }

    /// Whether the machine has a device named `name`.
    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|listed| listed == name)
    }
}

impl InUse {
    /// What the machine's devices being `list` now means for this one.
    pub(super) fn after(&self, list: &Listed) -> DeviceChange {
        let Some(default) = list.default_name() else {
            return DeviceChange::None;
        };
        let is_listed = list.has(&self.name);
        match self.choice {
            DeviceChoice::Device(_) if is_listed => DeviceChange::None,
            DeviceChoice::SystemDefault if default == self.name => DeviceChange::None,
            DeviceChoice::SystemDefault if is_listed => DeviceChange::Followed,
            DeviceChoice::SystemDefault | DeviceChoice::Device(_) => DeviceChange::FellBack {
                gone: self.name.clone(),
                now: default.to_owned(),
            },
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{AudioDirection, DeviceChoice, DeviceName};

    use super::*;

    /// A machine's outputs named `names`, the first being the system's
    /// default.
    fn listed(names: &[&str]) -> Listed {
        let devices = codecs::AudioDevices {
            outputs: names.iter().map(|&name| name.to_owned()).collect(),
            default_output: names.first().map(|&name| name.to_owned()),
            ..codecs::AudioDevices::default()
        };
        Listed::of(&devices, AudioDirection::Output)
    }

    /// The device named `name`.
    fn device(name: &str) -> DeviceChoice {
        DeviceChoice::Device(DeviceName::from(name))
    }

    #[test]
    fn a_direction_lists_its_own_devices() {
        let devices = codecs::AudioDevices {
            inputs: vec!["Yeti Nano".to_owned()],
            default_input: Some("Yeti Nano".to_owned()),
            outputs: vec!["Speakers".to_owned()],
            default_output: Some("Speakers".to_owned()),
        };

        let inputs = Listed::of(&devices, AudioDirection::Input);

        assert_eq!(inputs.default_name(), Some("Yeti Nano"));
        assert_eq!(
            inputs.select(&device("Speakers")).unwrap().choice,
            DeviceChoice::SystemDefault
        );
    }

    #[test]
    fn a_machine_with_no_device_selects_none() {
        let list = listed(&[]);

        assert_eq!(list.default_name(), None);
        assert_eq!(list.select(&DeviceChoice::SystemDefault), None);
    }

    #[test]
    fn a_choice_selects_the_device_it_names() {
        let list = listed(&["Built-in", "Yeti Nano"]);

        let default = list.select(&DeviceChoice::SystemDefault).unwrap();
        assert_eq!(
            (default.name.as_str(), &default.choice),
            ("Built-in", &DeviceChoice::SystemDefault)
        );
        let yeti = list.select(&device("Yeti Nano")).unwrap();
        assert_eq!((yeti.name.as_str(), &yeti.choice), ("Yeti Nano", &device("Yeti Nano")));
    }

    #[test]
    fn a_chosen_device_that_is_absent_selects_the_default() {
        let list = listed(&["Built-in"]);

        let selected = list.select(&device("Yeti Nano")).unwrap();

        assert_eq!(selected.name, "Built-in");
        assert_eq!(selected.choice, DeviceChoice::SystemDefault);
    }

    #[test]
    fn a_chosen_device_that_went_away_falls_back_to_the_default() {
        let in_use = listed(&["Built-in", "Yeti Nano"]).select(&device("Yeti Nano")).unwrap();

        let change = in_use.after(&listed(&["Built-in"]));

        assert_eq!(
            change,
            DeviceChange::FellBack {
                gone: "Yeti Nano".to_owned(),
                now: "Built-in".to_owned()
            }
        );
    }

    #[test]
    fn a_chosen_device_that_is_still_there_stays() {
        let in_use = listed(&["Built-in", "Yeti Nano"]).select(&device("Yeti Nano")).unwrap();

        assert_eq!(in_use.after(&listed(&["Yeti Nano", "Built-in"])), DeviceChange::None);
    }

    #[test]
    fn the_default_going_away_falls_back_to_the_new_default() {
        let in_use = listed(&["AirPods", "Built-in"])
            .select(&DeviceChoice::SystemDefault)
            .unwrap();

        let change = in_use.after(&listed(&["Built-in"]));

        assert_eq!(
            change,
            DeviceChange::FellBack {
                gone: "AirPods".to_owned(),
                now: "Built-in".to_owned()
            }
        );
    }

    #[test]
    fn a_new_default_is_followed_without_a_word() {
        let in_use = listed(&["Built-in"]).select(&DeviceChoice::SystemDefault).unwrap();

        assert_eq!(in_use.after(&listed(&["AirPods", "Built-in"])), DeviceChange::Followed);
    }

    #[test]
    fn the_last_device_going_away_changes_nothing() {
        let in_use = listed(&["Built-in"]).select(&DeviceChoice::SystemDefault).unwrap();

        assert_eq!(in_use.after(&listed(&[])), DeviceChange::None);
    }
}
