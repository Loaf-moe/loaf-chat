//! When a direction of a call's audio is opened again, and when its
//! stopping is reported: the two rules for which device a call is on, as
//! the system tells of changes.

use alloc::borrow::ToOwned as _;
use alloc::string::String;

use super::devices::{DeviceChoice, resolve};

/// What a direction of a call's audio was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    /// The open device runs at another format now.
    FormatChanged,
    /// The machine's devices or its default changed.
    DevicesChanged,
    /// Another device was chosen.
    Chosen,
    /// The open stream stopped by itself.
    StreamStopped {
        /// Whether any sound went through it since it was opened.
        flowed: bool,
    },
}

/// What to do about what was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Step {
    /// The direction stays as it is.
    Nothing,
    /// Open it again, on the device the choice resolves to now.
    Open,
    /// It can't go on: say that it stopped.
    Report,
}

/// One direction of a call's audio, followed as the machine changes.
#[derive(Debug, Default)]
pub(super) struct Following {
    /// The name of the device it is open on; `None` once it stopped.
    open: Option<String>,
}

impl Following {
    /// Takes in everything told since the last step, as one: what to do
    /// for the choice `chosen` on a machine whose devices are `names` and
    /// whose default is `default`.
    pub(super) fn take_in(
        &mut self,
        told: impl IntoIterator<Item = Told>,
        chosen: &DeviceChoice,
        names: &[String],
        default: Option<&str>,
    ) -> Step {
        let resolved = resolve(chosen, names, default);
        let step = told
            .into_iter()
            .map(|told| self.step_for(told, resolved))
            .max()
            .unwrap_or(Step::Nothing);
        if step == Step::Report {
            self.open = None;
        }
        step
    }

    /// What one thing told asks for, with the choice resolving to
    /// `resolved`.
    fn step_for(&self, told: Told, resolved: Option<&str>) -> Step {
        match (self.open.as_deref(), resolved) {
            // Stopped already, and nothing to open it on.
            (None, None) => Step::Nothing,
            // Stopped: a device that arrived or was chosen opens it. It
            // has no format and no stream to be told of.
            (None, Some(_)) => match told {
                Told::DevicesChanged | Told::Chosen => Step::Open,
                Told::FormatChanged | Told::StreamStopped { flowed: _ } => Step::Nothing,
            },
            (Some(_), None) => Step::Report,
            (Some(open), Some(resolved)) => match told {
                Told::StreamStopped { flowed: false } => Step::Report,
                Told::DevicesChanged | Told::Chosen if open == resolved => Step::Nothing,
                Told::FormatChanged | Told::StreamStopped { flowed: true } | Told::DevicesChanged | Told::Chosen => {
                    Step::Open
                }
            },
        }
    }

    /// The name of the device it is open on; `None` once it stopped.
    pub(super) fn open_on(&self) -> Option<&str> {
        self.open.as_deref()
    }

    /// It is open on the device named `name`.
    pub(super) fn opened(&mut self, name: &str) {
        self.open = Some(name.to_owned());
    }

    /// Opening it failed: it is stopped, and that is reported.
    pub(super) fn open_failed(&mut self) -> Step {
        self.open = None;
        Step::Report
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::*;

    /// The devices named `names`.
    fn named(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    /// A direction that is open on the device named `name`.
    fn open_on(name: &str) -> Following {
        let mut following = Following::default();
        following.opened(name);
        following
    }

    #[test]
    fn a_burst_of_format_changes_ends_on_the_last_one() {
        let names = named(&["AirPods"]);
        let mut following = open_on("AirPods");
        let default = &DeviceChoice::SystemDefault;
        // The first is acted on; the rest arrive while it is.
        assert_eq!(
            following.take_in([Told::FormatChanged], default, &names, Some("AirPods")),
            Step::Open
        );
        following.opened("AirPods");
        let rest = [Told::FormatChanged, Told::FormatChanged, Told::FormatChanged];
        assert_eq!(following.take_in(rest, default, &names, Some("AirPods")), Step::Open);
        following.opened("AirPods");
        assert_eq!(following.take_in([], default, &names, Some("AirPods")), Step::Nothing);
    }

    #[test]
    fn a_new_default_is_followed_when_the_default_was_chosen() {
        let names = named(&["Speakers", "AirPods"]);
        let mut following = open_on("Speakers");
        let step = following.take_in(
            [Told::DevicesChanged],
            &DeviceChoice::SystemDefault,
            &names,
            Some("AirPods"),
        );
        assert_eq!(step, Step::Open);
    }

    #[test]
    fn a_new_default_changes_nothing_for_a_named_device_still_there() {
        let names = named(&["Speakers", "AirPods"]);
        let mut following = open_on("Speakers");
        let chosen = DeviceChoice::Named("Speakers".to_owned());
        let step = following.take_in([Told::DevicesChanged], &chosen, &names, Some("AirPods"));
        assert_eq!(step, Step::Nothing);
    }

    #[test]
    fn a_named_device_that_went_away_opens_the_default() {
        let names = named(&["Speakers"]);
        let mut following = open_on("AirPods");
        let chosen = DeviceChoice::Named("AirPods".to_owned());
        let step = following.take_in([Told::DevicesChanged], &chosen, &names, Some("Speakers"));
        assert_eq!(step, Step::Open);
    }

    #[test]
    fn a_stream_that_stopped_after_playing_is_opened_again() {
        let names = named(&["Speakers"]);
        let mut following = open_on("Speakers");
        let default = &DeviceChoice::SystemDefault;
        let stopped = [Told::StreamStopped { flowed: true }];
        assert_eq!(
            following.take_in(stopped, default, &names, Some("Speakers")),
            Step::Open
        );
    }

    #[test]
    fn a_stream_that_stopped_before_any_sound_is_reported() {
        let names = named(&["Speakers"]);
        let mut following = open_on("Speakers");
        let default = &DeviceChoice::SystemDefault;
        let stopped = [Told::StreamStopped { flowed: false }];
        assert_eq!(
            following.take_in(stopped, default, &names, Some("Speakers")),
            Step::Report
        );
    }

    #[test]
    fn an_open_that_failed_is_reported_and_a_device_arriving_opens_again() {
        let names = named(&["Speakers"]);
        let mut following = open_on("Speakers");
        let default = &DeviceChoice::SystemDefault;
        assert_eq!(following.open_failed(), Step::Report);
        assert_eq!(
            following.take_in([Told::FormatChanged], default, &names, Some("Speakers")),
            Step::Nothing
        );
        assert_eq!(
            following.take_in([Told::DevicesChanged], default, &names, Some("Speakers")),
            Step::Open
        );
    }

    #[test]
    fn the_last_device_going_away_reports_once() {
        let mut following = open_on("Speakers");
        let default = &DeviceChoice::SystemDefault;
        assert_eq!(
            following.take_in([Told::DevicesChanged], default, &[], None),
            Step::Report
        );
        assert_eq!(
            following.take_in([Told::DevicesChanged], default, &[], None),
            Step::Nothing
        );
    }

    #[test]
    fn a_choice_that_is_already_open_changes_nothing() {
        let names = named(&["Speakers", "AirPods"]);
        let mut following = open_on("Speakers");
        let default = &DeviceChoice::SystemDefault;
        assert_eq!(
            following.take_in([Told::Chosen], default, &names, Some("Speakers")),
            Step::Nothing
        );
        let chosen = DeviceChoice::Named("AirPods".to_owned());
        assert_eq!(
            following.take_in([Told::Chosen], &chosen, &names, Some("Speakers")),
            Step::Open
        );
    }
}
