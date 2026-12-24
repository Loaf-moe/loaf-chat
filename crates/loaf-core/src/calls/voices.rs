//! Who in the account's call is speaking and who is muted.

use tokio::sync::watch;

#[cfg(test)]
use super::audio::Level;
use super::audio::Voice;
use crate::ports::media_engine::MediaVoice;
use crate::session::UserId;

/// Who in the account's call is speaking and who is muted, as it changes.
/// Voices replaced before they were read are skipped.
#[derive(Debug)]
pub struct Voices {
    /// The voices, as the account's call publishes them.
    voices: watch::Receiver<Vec<Voice>>,
}

impl Voices {
    /// The voices `voices` receives, the ones it holds now first.
    pub(crate) fn new(mut voices: watch::Receiver<Vec<Voice>>) -> Self {
        voices.mark_changed();
        Self { voices }
    }

    /// Voices that have ended, for a sign-in that has.
    pub(crate) fn ended() -> Self {
        let (_, voices) = watch::channel(Vec::new());
        Self { voices }
    }

    /// The voices now on the first call; each later call waits for a
    /// change: everyone in the call a connection has reported, this account
    /// first, then who joined first first; nobody outside a call. `None`
    /// once the account has been signed out.
    pub async fn next(&mut self) -> Option<Vec<Voice>> {
        self.voices.changed().await.ok()?;
        Some(self.voices.borrow_and_update().clone())
    }
}

/// How each of `people` (a user and the identity of one of their devices
/// in the call) sounds, from what the call's connections `reported`: a
/// person once, in the order given, speaking as loud as their loudest
/// device and muted when every one of their devices is. Someone none of
/// whose devices was reported is left out.
pub(crate) fn voices_of(people: &[(UserId, String)], reported: &[MediaVoice]) -> Vec<Voice> {
    let mut voices: Vec<Voice> = Vec::new();
    for (user, identity) in people {
        for device in reported.iter().filter(|voice| voice.identity == *identity) {
            match voices.iter_mut().find(|voice| voice.user == *user) {
                Some(voice) => {
                    voice.speaking = voice.speaking.max(device.speaking);
                    voice.muted = voice.muted && device.muted;
                }
                None => voices.push(Voice {
                    user: user.clone(),
                    speaking: device.speaking,
                    muted: device.muted,
                }),
            }
        }
    }
    voices
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The user `name` on example.org.
    fn user(name: &str) -> UserId {
        UserId::try_from(format!("@{name}:example.org").as_str()).unwrap()
    }

    /// The device `device` of `name`, as the call has it.
    fn device(name: &str, device: &str) -> (UserId, String) {
        (user(name), format!("@{name}:example.org:{device}"))
    }

    /// How the device `device` of `name` sounds on a connection.
    fn reported(name: &str, device: &str, speaking: Option<u8>, muted: bool) -> MediaVoice {
        MediaVoice {
            identity: format!("@{name}:example.org:{device}"),
            speaking: speaking.map(|level| Level::try_from(level).unwrap()),
            muted,
        }
    }

    #[test]
    fn a_person_speaks_when_any_device_does() {
        let people = [device("myra", "PHONE"), device("myra", "LAPTOP")];
        let quiet_and_loud = [
            reported("myra", "PHONE", None, false),
            reported("myra", "LAPTOP", Some(40), false),
        ];
        let both = [
            reported("myra", "PHONE", Some(10), false),
            reported("myra", "LAPTOP", Some(40), false),
        ];
        let speaking_at_40 = [Voice {
            user: user("myra"),
            speaking: Some(Level::try_from(40).unwrap()),
            muted: false,
        }];

        assert_eq!(voices_of(&people, &quiet_and_loud), speaking_at_40);
        assert_eq!(voices_of(&people, &both), speaking_at_40);
    }

    #[test]
    fn a_person_is_muted_when_every_device_is() {
        let people = [device("myra", "PHONE"), device("myra", "LAPTOP")];
        let one_muted = [
            reported("myra", "PHONE", None, true),
            reported("myra", "LAPTOP", None, false),
        ];
        let both_muted = [
            reported("myra", "PHONE", None, true),
            reported("myra", "LAPTOP", None, true),
        ];

        assert!(!voices_of(&people, &one_muted)[0].muted);
        assert!(voices_of(&people, &both_muted)[0].muted);
    }

    #[test]
    fn people_are_listed_once_in_the_order_given() {
        let people = [device("carol", "A"), device("myra", "B"), device("carol", "C")];
        let everyone = [
            reported("myra", "B", None, false),
            reported("carol", "A", None, true),
            reported("carol", "C", None, true),
        ];

        let users: Vec<UserId> = voices_of(&people, &everyone)
            .into_iter()
            .map(|voice| voice.user)
            .collect();

        assert_eq!(users, [user("carol"), user("myra")]);
    }

    #[test]
    fn someone_no_connection_reports_has_no_voice() {
        let people = [device("myra", "PHONE"), device("carol", "A")];
        let only_myra = [reported("myra", "PHONE", None, false)];
        // Someone who isn't in the call is left out too.
        let with_a_stranger = [only_myra[0].clone(), reported("dave", "X", Some(90), false)];

        assert_eq!(voices_of(&people, &with_a_stranger), voices_of(&people, &only_myra));
        assert_eq!(voices_of(&people, &only_myra).len(), 1);
    }
}
