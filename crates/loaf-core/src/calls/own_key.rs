//! This device's media key in an encrypted call: when a new one is made,
//! who is sent which, and when it comes into use. The rules are
//! matrix-js-sdk's `RTCEncryptionManager`, which every Element Call client
//! in a call follows.

use core::fmt;
use core::time::Duration;

use rand::RngExt as _;
use tokio::time::{Instant, sleep};

use super::{CallError, NotHeard};
use crate::session::UserId;

/// How long after a new key was sent this device starts encrypting with
/// it, so that it has arrived by then.
pub(crate) const KEY_USE_DELAY: Duration = Duration::from_secs(5);

/// The age up to which the key in use is sent to someone who joins; from
/// then on a join makes a new key.
pub(crate) const KEY_SHARE_AGE: Duration = Duration::from_secs(10);

/// How many bytes a key has.
const KEY_LENGTH: usize = 32;

/// One of this device's keys.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OwnKey {
    /// Where it sits in this device's key ring.
    pub index: u8,
    /// The key itself.
    pub key: Vec<u8>,
}

// Shows which key it is and never the key: this is printed in logs and
// in failed assertions.
impl fmt::Debug for OwnKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnKey")
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl OwnKey {
    /// The first key of a call: random, at index 0.
    pub(crate) fn first() -> Self {
        Self::random_at(0)
    }

    /// The key that takes this one's place: random, at the next index,
    /// which after 255 is 0.
    pub(crate) fn after(&self) -> Self {
        Self::random_at(self.index.wrapping_add(1))
    }

    /// A random key at `index`.
    fn random_at(index: u8) -> Self {
        Self {
            index,
            key: rand::rng().random::<[u8; KEY_LENGTH]>().to_vec(),
        }
    }
}

/// What a change of the people in a call takes of this device's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyStep {
    /// Nothing: everyone in the call has the key.
    Nothing,
    /// The key in use is sent to those who joined.
    SendCurrentToJoiners,
    /// A new key is made and sent to everyone.
    Rotate,
}

impl KeyStep {
    /// What a key of `key_age` takes after `change` to the call's people
    /// since it was last sent: someone who left must not read what is said
    /// after, and someone who joined must not read what was said long
    /// before.
    pub(crate) fn for_change(key_age: Duration, change: PeopleChange) -> Self {
        match change {
            PeopleChange::Nobody => Self::Nothing,
            PeopleChange::OnlyJoiners if key_age < KEY_SHARE_AGE => Self::SendCurrentToJoiners,
            PeopleChange::SomeoneLeft | PeopleChange::OnlyJoiners => Self::Rotate,
        }
    }
}

/// How the devices in a call changed since this device's key was last
/// sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeopleChange {
    /// Everyone in the call has the key.
    Nobody,
    /// Some joined, and nobody who has the key left.
    OnlyJoiners,
    /// Someone who has the key left, whoever joined.
    SomeoneLeft,
}

/// A device in the call that keys are sent to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recipient {
    /// Whose device it is.
    pub user: UserId,
    /// The device's id.
    pub device: String,
    /// When it joined the call, in milliseconds after the Unix epoch. A
    /// device that left and joined again has no key any more.
    pub joined_ms: u64,
}

impl Recipient {
    /// Whether `other` is the same device, whenever it joined.
    fn is_device_of(&self, other: &Self) -> bool {
        (&self.user, &self.device) == (&other.user, &other.device)
    }
}

/// How sending a key went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct KeySend {
    /// The devices that didn't get it.
    pub not_sent: Vec<Recipient>,
    /// Why, when the homeserver was what kept it from them.
    pub error: Option<CallError>,
}

/// Sends this device's keys to the call's devices.
pub(crate) trait KeySends: Send + Sync + 'static {
    /// Sends `key` to each of `recipients`, Olm-encrypted, as an
    /// `io.element.call.encryption_keys` to-device event; says who didn't
    /// get it.
    fn send_key(&self, key: &OwnKey, recipients: &[Recipient]) -> impl Future<Output = KeySend> + Send;
}

/// A key on its way to some of the call's devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Distribution {
    /// The key.
    pub key: OwnKey,
    /// Who it goes to.
    pub recipients: Vec<Recipient>,
    /// Whether this device encrypts with it yet.
    pub usage: KeyUse,
}

/// Whether this device encrypts with a key on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyUse {
    /// It does already.
    InUse,
    /// It is a new key, used [`KEY_USE_DELAY`] after it was sent.
    AfterDelay,
}

/// A key that was on its way, and how sending it went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Distributed {
    /// What was sent, and to whom.
    pub distribution: Distribution,
    /// How it went.
    pub send: KeySend,
}

impl Distribution {
    /// Sends the key to its recipients through `sends`; resolves when this
    /// device is to encrypt with it: at once for a key it encrypts with
    /// already or one nobody is sent, and [`KEY_USE_DELAY`] after a new one
    /// was sent.
    pub(crate) async fn run(self, sends: impl KeySends) -> Distributed {
        let send = if self.recipients.is_empty() {
            KeySend::default()
        } else {
            let send = sends.send_key(&self.key, &self.recipients).await;
            if self.usage == KeyUse::AfterDelay {
                sleep(KEY_USE_DELAY).await;
            }
            send
        };
        Distributed {
            distribution: self,
            send,
        }
    }
}

/// This device's keys in one call, and who has the newest.
pub(crate) struct OwnKeys {
    /// The newest key.
    newest: OwnKey,
    /// When it was made.
    made: Instant,
    /// The devices it was sent to.
    shared_with: Vec<Recipient>,
    /// How sending a key last went.
    last_send: KeySend,
}

impl OwnKeys {
    /// The keys of a call just joined: its first key, sent to nobody yet.
    pub(crate) fn new() -> Self {
        Self {
            newest: OwnKey::first(),
            made: Instant::now(),
            shared_with: Vec::new(),
            last_send: KeySend::default(),
        }
    }

    /// The newest key.
    pub(crate) const fn newest(&self) -> &OwnKey {
        &self.newest
    }

    /// What the call's devices being `members` now takes: the key to send
    /// and to whom; `None` when everyone has the newest key. A device a
    /// key didn't reach is among those who joined.
    pub(crate) fn distribution_for(&mut self, members: &[Recipient]) -> Option<Distribution> {
        // A device that joined again has lost its keys.
        self.shared_with.retain(|shared| {
            !members
                .iter()
                .any(|member| member.is_device_of(shared) && member != shared)
        });
        let left = self.shared_with.iter().any(|shared| !members.contains(shared));
        let joined: Vec<Recipient> = members
            .iter()
            .filter(|member| !self.shared_with.contains(member))
            .cloned()
            .collect();
        self.shared_with.retain(|shared| members.contains(shared));
        let change = if left {
            PeopleChange::SomeoneLeft
        } else if joined.is_empty() {
            PeopleChange::Nobody
        } else {
            PeopleChange::OnlyJoiners
        };
        match KeyStep::for_change(self.made.elapsed(), change) {
            KeyStep::Nothing => None,
            KeyStep::SendCurrentToJoiners => Some(Distribution {
                key: self.newest.clone(),
                recipients: joined,
                usage: KeyUse::InUse,
            }),
            KeyStep::Rotate => {
                self.newest = self.newest.after();
                self.made = Instant::now();
                self.shared_with.clear();
                Some(Distribution {
                    key: self.newest.clone(),
                    recipients: members.to_vec(),
                    usage: KeyUse::AfterDelay,
                })
            }
        }
    }

    /// Takes in how a distribution went: who has the newest key now.
    pub(crate) fn take_in(&mut self, distributed: &Distributed) {
        if distributed.distribution.key == self.newest {
            let reached = distributed
                .distribution
                .recipients
                .iter()
                .filter(|recipient| !distributed.send.not_sent.contains(recipient));
            self.shared_with.extend(reached.cloned());
        }
        self.last_send = distributed.send.clone();
    }

    /// Why some of `members` don't hear this device: the newest key didn't
    /// reach them.
    pub(crate) fn unsent(&self, members: &[Recipient]) -> Vec<NotHeard> {
        let mut people: Vec<UserId> = Vec::new();
        for recipient in self.last_send.not_sent.iter().filter(|missed| members.contains(missed)) {
            if !people.contains(&recipient.user) {
                people.push(recipient.user.clone());
            }
        }
        if people.is_empty() {
            return Vec::new();
        }
        vec![NotHeard::KeysNotSent {
            people,
            cause: self.last_send.error.clone(),
        }]
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::sync::Arc;
    use core::future::ready;
    use core::slice::from_ref;
    use std::sync::Mutex;

    use tokio::time::advance;

    use super::*;

    /// The device `device` of `name`, in the call since `joined_ms`.
    fn recipient(name: &str, device: &str, joined_ms: u64) -> Recipient {
        Recipient {
            user: UserId::try_from(format!("@{name}:example.org").as_str()).unwrap(),
            device: device.to_owned(),
            joined_ms,
        }
    }

    /// Myra's device.
    fn myra() -> Recipient {
        recipient("myra", "MYRA", 1)
    }

    /// Carol's device.
    fn carol() -> Recipient {
        recipient("carol", "CAROL", 2)
    }

    /// Records each send, and reaches everyone but those it is told to
    /// miss.
    #[derive(Clone, Default)]
    struct RecordedSends {
        /// Each send, oldest first.
        sent: Arc<Mutex<Vec<Sent>>>,
        /// The devices no send reaches.
        missed: Vec<Recipient>,
    }

    /// A send: the key's index and who it went to.
    type Sent = (u8, Vec<Recipient>);

    impl KeySends for RecordedSends {
        fn send_key(&self, key: &OwnKey, recipients: &[Recipient]) -> impl Future<Output = KeySend> + Send {
            self.sent.lock().unwrap().push((key.index, recipients.to_vec()));
            ready(KeySend {
                not_sent: recipients
                    .iter()
                    .filter(|recipient| self.missed.contains(recipient))
                    .cloned()
                    .collect(),
                error: None,
            })
        }
    }

    /// Keys whose first key every one of `members` has.
    async fn keys_shared_with(members: &[Recipient]) -> OwnKeys {
        let mut keys = OwnKeys::new();
        let first = keys.distribution_for(members).unwrap();
        let distributed = first.run(RecordedSends::default()).await;
        keys.take_in(&distributed);
        keys
    }

    #[test]
    fn a_leaver_rotates_the_key() {
        assert_eq!(
            KeyStep::for_change(Duration::ZERO, PeopleChange::SomeoneLeft),
            KeyStep::Rotate
        );
        assert_eq!(
            KeyStep::for_change(Duration::from_secs(60), PeopleChange::Nobody),
            KeyStep::Nothing
        );
    }

    #[test]
    fn a_joiner_gets_the_current_key_while_it_is_young() {
        let at = |seconds| KeyStep::for_change(Duration::from_secs(seconds), PeopleChange::OnlyJoiners);

        assert_eq!(at(9), KeyStep::SendCurrentToJoiners);
        assert_eq!(at(10), KeyStep::Rotate);
    }

    #[test]
    fn index_255_is_followed_by_0() {
        let last = OwnKey {
            index: 255,
            key: vec![1],
        };

        assert_eq!(last.after().index, 0);
        assert_eq!(OwnKey::first().after().index, 1);
    }

    #[test]
    fn a_key_differs_from_the_one_before_it() {
        let first = OwnKey::first();

        assert_ne!(first.key, first.after().key);
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_key_goes_to_everyone_in_the_call_and_is_used_at_once() {
        let mut keys = OwnKeys::new();
        let sends = RecordedSends::default();
        let start = Instant::now();

        let first = keys.distribution_for(&[myra(), carol()]).unwrap();
        let distributed = first.run(sends.clone()).await;
        keys.take_in(&distributed);

        assert_eq!(*sends.sent.lock().unwrap(), [(0, vec![myra(), carol()])]);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(keys.distribution_for(&[myra(), carol()]), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_joiner_is_sent_the_key_in_use_alone() {
        let mut keys = keys_shared_with(&[myra()]).await;
        let in_use = keys.newest().clone();

        let distribution = keys.distribution_for(&[myra(), carol()]).unwrap();

        assert_eq!(
            distribution,
            Distribution {
                key: in_use,
                recipients: vec![carol()],
                usage: KeyUse::InUse
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_joiner_to_an_old_key_gets_a_new_one_with_everyone() {
        let mut keys = keys_shared_with(&[myra()]).await;
        advance(KEY_SHARE_AGE).await;

        let distribution = keys.distribution_for(&[myra(), carol()]).unwrap();

        assert_eq!((distribution.key.index, distribution.usage), (1, KeyUse::AfterDelay));
        assert_eq!(distribution.recipients, [myra(), carol()]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_rotated_key_is_used_five_seconds_after_it_was_sent() {
        let mut keys = keys_shared_with(&[myra(), carol()]).await;
        let sends = RecordedSends::default();
        let start = Instant::now();

        let rotation = keys.distribution_for(&[myra()]).unwrap();
        let distributed = rotation.run(sends.clone()).await;

        assert_eq!(*sends.sent.lock().unwrap(), [(1, vec![myra()])]);
        assert_eq!(start.elapsed(), KEY_USE_DELAY);
        assert_eq!(distributed.distribution.usage, KeyUse::AfterDelay);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_key_nobody_is_sent_is_used_at_once() {
        let mut keys = keys_shared_with(&[myra()]).await;
        let sends = RecordedSends::default();
        let start = Instant::now();

        let rotation = keys.distribution_for(&[]).unwrap();
        let distributed = rotation.run(sends.clone()).await;

        assert_eq!(
            (distributed.distribution.key.index, distributed.distribution.usage),
            (1, KeyUse::AfterDelay)
        );
        assert_eq!(*sends.sent.lock().unwrap(), []);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[test]
    fn a_key_printed_for_debugging_doesnt_show_its_bytes() {
        let key = OwnKey {
            index: 3,
            key: vec![0xAB; KEY_LENGTH],
        };
        assert_eq!(format!("{key:?}"), "OwnKey { index: 3, .. }");
    }

    #[tokio::test(start_paused = true)]
    async fn someone_the_key_didnt_reach_is_unsent_and_sent_it_at_the_next_change() {
        let mut keys = OwnKeys::new();
        let missing_carol = RecordedSends {
            missed: vec![carol()],
            ..RecordedSends::default()
        };
        let first = keys.distribution_for(&[myra(), carol()]).unwrap();
        keys.take_in(&first.run(missing_carol).await);
        let carol_unsent = [NotHeard::KeysNotSent {
            people: vec![carol().user],
            cause: None,
        }];
        assert_eq!(keys.unsent(&[myra(), carol()]), carol_unsent);

        // Dave joins: Carol is sent the key again with him.
        let dave = recipient("dave", "DAVE", 3);
        let members = [myra(), carol(), dave.clone()];
        let again = keys.distribution_for(&members).unwrap();
        assert_eq!(again.recipients, [carol(), dave]);
        keys.take_in(&again.run(RecordedSends::default()).await);

        assert_eq!(keys.unsent(&members), []);
    }

    #[tokio::test(start_paused = true)]
    async fn someone_who_left_is_no_longer_unsent() {
        let mut keys = OwnKeys::new();
        let missing_carol = RecordedSends {
            missed: vec![carol()],
            ..RecordedSends::default()
        };
        let first = keys.distribution_for(&[myra(), carol()]).unwrap();
        keys.take_in(&first.run(missing_carol).await);

        assert_eq!(keys.unsent(&[myra()]), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_joined_again_is_sent_the_key_again() {
        let mut keys = keys_shared_with(&[myra()]).await;
        let back = recipient("myra", "MYRA", 50);

        let distribution = keys.distribution_for(from_ref(&back)).unwrap();

        // It has the key's index still to come, so none is made for it.
        assert_eq!((distribution.key.index, distribution.usage), (0, KeyUse::InUse));
        assert_eq!(distribution.recipients, [back]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_homeservers_refusal_is_why_the_key_is_unsent() {
        let mut keys = OwnKeys::new();
        let first = keys.distribution_for(&[myra()]).unwrap();
        let unreachable = CallError::HomeserverUnreachable {
            server: "example.org".to_owned(),
        };
        let distributed = Distributed {
            distribution: first,
            send: KeySend {
                not_sent: vec![myra()],
                error: Some(unreachable.clone()),
            },
        };

        keys.take_in(&distributed);

        let keys_not_sent = NotHeard::KeysNotSent {
            people: vec![myra().user],
            cause: Some(unreachable),
        };
        assert_eq!(keys.unsent(&[myra()]), [keys_not_sent]);
    }
}
