//! The machine's audio devices as `WebRTC` or `PipeWire` lists them, which of them a call
//! uses, and what to do when the list changes.

use loaf_core::calls::{DeviceChoice, DeviceName};

/// The inputs or the outputs `WebRTC` lists. Its first entry stands for
/// the system's default and names the device behind it; the devices
/// themselves follow. A device is known by its name here: the ids `WebRTC`
/// gives change when a device is plugged in again. Devices that share a
/// name are one device here, the first of them in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Listed {
    /// The name of the device the system uses by default; `None` when the
    /// machine has none.
    default: Option<String>,
    /// The devices' names, in the list's order after its default entry.
    names: Vec<String>,
}

/// A device picked from a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selected {
    /// Its place in `WebRTC`'s list.
    pub index: usize,
    /// What it is, once it is in use.
    pub in_use: InUse,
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
    /// The device chosen, which wasn't the one in use, is on the machine:
    /// back after it went away, or there after it was missing.
    Returned {
        /// Its name.
        name: String,
    },
    /// The one in use went away, and the system's default takes over.
    FellBack {
        /// The name of the device that went away.
        gone: String,
        /// The name of the system's default.
        now: String,
    },
}

impl Listed {
    /// The list whose entries are named `names`, as `WebRTC` gives them.
    pub(super) fn read(names: impl IntoIterator<Item = String>) -> Self {
        let mut names = names.into_iter();
        let default = names.next().map(|entry| default_device_name(&entry).to_owned());
        Self {
            default,
            names: names.collect(),
        }
    }

    /// The name of the device the system uses by default.
    pub(super) fn default_name(&self) -> Option<&str> {
        self.default.as_deref()
    }

    /// The devices, each known by its name and listed once.
    pub(super) fn devices(&self) -> Vec<DeviceName> {
        let mut devices: Vec<DeviceName> = Vec::new();
        for name in &self.names {
            let device = DeviceName::from(name.as_str());
            if !devices.contains(&device) {
                devices.push(device);
            }
        }
        devices
    }

    /// The device to use for `choice`: the system's default when `choice`
    /// is a device the machine doesn't have. `None` when the machine has no
    /// device at all.
    pub(super) fn select(&self, choice: &DeviceChoice) -> Option<Selected> {
        let default = self.default.as_ref()?;
        let chosen = match choice {
            DeviceChoice::SystemDefault => None,
            DeviceChoice::Device(id) => self.names.iter().position(|name| name == id.as_str()),
        };
        Some(match (chosen, choice) {
            // The devices follow the default's entry.
            (Some(position), DeviceChoice::Device(id)) => Selected {
                index: position.saturating_add(1),
                in_use: InUse {
                    choice: choice.clone(),
                    name: id.as_str().to_owned(),
                },
            },
            (_, DeviceChoice::SystemDefault | DeviceChoice::Device(_)) => Selected {
                index: 0,
                in_use: InUse {
                    choice: DeviceChoice::SystemDefault,
                    name: default.clone(),
                },
            },
        })
    }

    /// Whether the machine has a device named `name`.
    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|listed| listed == name)
    }
}

impl InUse {
    /// What the machine's devices being `list` now means for this one,
    /// `choice` being what was chosen.
    pub(super) fn after(&self, choice: &DeviceChoice, list: &Listed) -> DeviceChange {
        let Some(default) = list.default_name() else {
            return DeviceChange::None;
        };
        if let DeviceChoice::Device(id) = choice
            && self.choice != *choice
            && list.has(id.as_str())
        {
            return DeviceChange::Returned {
                name: id.as_str().to_owned(),
            };
        }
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

/// The device's name in `entry`, the list's entry for the system's default:
/// "default (Built-in)" on macOS, "default: Built-in" with `PulseAudio`.
fn default_device_name(entry: &str) -> &str {
    entry
        .strip_prefix("default (")
        .and_then(|name| name.strip_suffix(')'))
        .or_else(|| entry.strip_prefix("default: "))
        .unwrap_or(entry)
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{DeviceChoice, DeviceName};

    use super::*;

    /// The list `WebRTC` gives for a machine with `names`, the first being
    /// the system's default.
    fn listed(names: &[&str]) -> Listed {
        let default = names.first().map(|name| format!("default ({name})"));
        Listed::read(default.into_iter().chain(names.iter().map(|&name| name.to_owned())))
    }

    /// The device named `name`.
    fn device(name: &str) -> DeviceChoice {
        DeviceChoice::Device(DeviceName::from(name))
    }

    #[test]
    fn a_device_list_names_each_device() {
        let list = listed(&["MacBook Pro Microphone", "Yeti Nano"]);

        assert_eq!(list.default_name(), Some("MacBook Pro Microphone"));
        assert_eq!(
            list.devices(),
            vec![
                DeviceName::from("MacBook Pro Microphone"),
                DeviceName::from("Yeti Nano")
            ]
        );
    }

    #[test]
    fn devices_that_share_a_name_are_listed_once_and_the_first_is_selected() {
        let list = listed(&["Built-in", "USB Audio", "USB Audio"]);

        assert_eq!(
            list.devices(),
            vec![DeviceName::from("Built-in"), DeviceName::from("USB Audio")]
        );
        assert_eq!(list.select(&device("USB Audio")).unwrap().index, 2);
    }

    #[test]
    fn pulseaudios_default_entry_is_read_too() {
        let list = Listed::read(["default: Built-in Audio".to_owned(), "Built-in Audio".to_owned()]);

        assert_eq!(list.default_name(), Some("Built-in Audio"));
        assert_eq!(list.devices().len(), 1);
    }

    #[test]
    fn a_machine_with_no_device_lists_none() {
        let list = Listed::read([]);

        assert_eq!(list.default_name(), None);
        assert_eq!(list.devices(), vec![]);
        assert_eq!(list.select(&DeviceChoice::SystemDefault), None);
    }

    #[test]
    fn a_choice_selects_its_place_in_the_list() {
        let list = listed(&["Built-in", "Yeti Nano"]);

        let default = list.select(&DeviceChoice::SystemDefault).unwrap();
        assert_eq!((default.index, default.in_use.name.as_str()), (0, "Built-in"));
        assert_eq!(default.in_use.choice, DeviceChoice::SystemDefault);
        let yeti = list.select(&device("Yeti Nano")).unwrap();
        assert_eq!((yeti.index, yeti.in_use.name.as_str()), (2, "Yeti Nano"));
    }

    #[test]
    fn a_chosen_device_that_is_absent_selects_the_default() {
        let list = listed(&["Built-in"]);

        let selected = list.select(&device("Yeti Nano")).unwrap();

        assert_eq!(selected.index, 0);
        assert_eq!(selected.in_use.choice, DeviceChoice::SystemDefault);
    }

    #[test]
    fn a_chosen_device_that_went_away_falls_back_to_the_default() {
        let in_use = listed(&["Built-in", "Yeti Nano"])
            .select(&device("Yeti Nano"))
            .unwrap()
            .in_use;

        let change = in_use.after(&device("Yeti Nano"), &listed(&["Built-in"]));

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
        let in_use = listed(&["Built-in", "Yeti Nano"])
            .select(&device("Yeti Nano"))
            .unwrap()
            .in_use;

        assert_eq!(
            in_use.after(&device("Yeti Nano"), &listed(&["Yeti Nano", "Built-in"])),
            DeviceChange::None
        );
    }

    #[test]
    fn the_default_going_away_falls_back_to_the_new_default() {
        let in_use = listed(&["AirPods", "Built-in"])
            .select(&DeviceChoice::SystemDefault)
            .unwrap()
            .in_use;

        let change = in_use.after(&DeviceChoice::SystemDefault, &listed(&["Built-in"]));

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
        let in_use = listed(&["Built-in"])
            .select(&DeviceChoice::SystemDefault)
            .unwrap()
            .in_use;

        assert_eq!(
            in_use.after(&DeviceChoice::SystemDefault, &listed(&["AirPods", "Built-in"])),
            DeviceChange::Followed
        );
    }

    #[test]
    fn the_last_device_going_away_changes_nothing() {
        let in_use = listed(&["Built-in"])
            .select(&DeviceChoice::SystemDefault)
            .unwrap()
            .in_use;

        assert_eq!(
            in_use.after(&DeviceChoice::SystemDefault, &Listed::read([])),
            DeviceChange::None
        );
    }

    #[test]
    fn a_chosen_device_back_after_a_fallback_is_taken_again() {
        let in_use = listed(&["Built-in"]).select(&device("Yeti Nano")).unwrap().in_use;

        let change = in_use.after(&device("Yeti Nano"), &listed(&["Built-in", "Yeti Nano"]));

        assert_eq!(
            change,
            DeviceChange::Returned {
                name: "Yeti Nano".to_owned()
            }
        );
    }

    #[test]
    fn a_chosen_device_still_missing_stays_on_the_default() {
        let in_use = listed(&["Built-in"]).select(&device("Yeti Nano")).unwrap().in_use;

        assert_eq!(
            in_use.after(&device("Yeti Nano"), &listed(&["Built-in", "AirPods"])),
            DeviceChange::None
        );
    }
}
