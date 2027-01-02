//! Which of the machine's audio devices a call uses.

use alloc::string::String;
use alloc::vec::Vec;

/// The device a direction of a call's audio is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceChoice {
    /// Whichever device the system uses by default, followed as it changes.
    SystemDefault,
    /// The device with this name, while the machine has it.
    Named(String),
}

/// Which way sound goes through a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::audio) enum Direction {
    /// Captured from it.
    Input,
    /// Played on it.
    Output,
}

/// The machine's audio devices by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioDevices {
    /// Each device sound can be captured from.
    pub inputs: Vec<String>,
    /// The input the system uses by default; `None` when there is none.
    pub default_input: Option<String>,
    /// Each device sound can be played on.
    pub outputs: Vec<String>,
    /// The output the system uses by default; `None` when there is none.
    pub default_output: Option<String>,
}

/// The name of the device to open for `choice` on a machine whose devices
/// are `names` and whose default is `default`: a named device when the
/// machine has it, else the default. `None` when there is no device to open.
#[must_use]
pub fn resolve<'devices>(
    choice: &DeviceChoice,
    names: &'devices [String],
    default: Option<&'devices str>,
) -> Option<&'devices str> {
    match choice {
        DeviceChoice::SystemDefault => default,
        DeviceChoice::Named(chosen) => names.iter().map(String::as_str).find(|name| name == chosen).or(default),
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::borrow::ToOwned as _;
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::*;

    /// The devices named `names`.
    fn named(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn a_named_device_that_is_listed_is_itself() {
        let names = named(&["Speakers", "AirPods"]);
        let choice = DeviceChoice::Named("AirPods".to_owned());
        assert_eq!(resolve(&choice, &names, Some("Speakers")), Some("AirPods"));
    }

    #[test]
    fn a_named_device_that_is_absent_is_the_default() {
        let names = named(&["Speakers"]);
        let choice = DeviceChoice::Named("AirPods".to_owned());
        assert_eq!(resolve(&choice, &names, Some("Speakers")), Some("Speakers"));
    }

    #[test]
    fn the_default_choice_is_the_default() {
        let names = named(&["Speakers", "AirPods"]);
        assert_eq!(
            resolve(&DeviceChoice::SystemDefault, &names, Some("AirPods")),
            Some("AirPods")
        );
    }

    #[test]
    fn no_device_resolves_to_none() {
        assert_eq!(resolve(&DeviceChoice::SystemDefault, &[], None), None);
        assert_eq!(resolve(&DeviceChoice::Named("AirPods".to_owned()), &[], None), None);
    }
}
