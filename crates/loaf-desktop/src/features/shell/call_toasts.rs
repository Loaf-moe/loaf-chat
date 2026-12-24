//! What a change in the account's call says in toasts: that its connection
//! dropped, and each error it brings.

use gpui::SharedString;
use loaf_core::calls::{CallConnection, CallError, CallStage, CallStatus};
use loaf_core::rooms::RoomId;

use crate::messages;
use crate::ui::banner::{Banner, BannerTone};

/// The banner that says the call's connection dropped and is being made
/// again; `None` when `status` is anything else.
pub fn lost_connection_banner(status: &CallStatus) -> Option<Banner> {
    match status {
        CallStatus::Active(call) => (call.connection == CallConnection::Reconnecting)
            .then(|| Banner::new(BannerTone::Warning, messages::LOST_CONNECTION).body(messages::RECONNECTING)),
        CallStatus::None
        | CallStatus::Ended {
            room: _,
            error: _,
            during: _,
        } => None,
    }
}

/// Something that went wrong with the account's call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFailure {
    /// The voice channel's room.
    room: RoomId,
    /// What the error did to the call.
    effect: FailureEffect,
    /// What went wrong.
    error: CallError,
}

/// What an error did to a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureEffect {
    /// The call couldn't be joined.
    NotJoined,
    /// The call the account was in ended.
    Ended,
    /// The people on one backend can't be heard; the call goes on.
    Unheard,
}

impl From<CallStage> for FailureEffect {
    /// What an error that ends a call at `stage` does to it.
    fn from(stage: CallStage) -> Self {
        match stage {
            CallStage::Joining => Self::NotJoined,
            CallStage::Joined => Self::Ended,
        }
    }
}

impl CallFailure {
    /// What went wrong when the call's status went from `before` to `now`:
    /// the error that ended it, or each error `now` has in `unheard` that
    /// `before` hadn't.
    pub fn between(before: &CallStatus, now: &CallStatus) -> Vec<Self> {
        match (before, now) {
            (_, CallStatus::None) => Vec::new(),
            (_, CallStatus::Ended { room, error, during }) => vec![Self {
                room: room.clone(),
                effect: (*during).into(),
                error: error.clone(),
            }],
            (CallStatus::Active(earlier), CallStatus::Active(call)) if earlier.room == call.room => {
                newly_unheard(&call.room, &earlier.unheard, &call.unheard)
            }
            (_, CallStatus::Active(call)) => newly_unheard(&call.room, &[], &call.unheard),
        }
    }

    /// The voice channel's room.
    pub const fn room(&self) -> &RoomId {
        &self.room
    }

    /// The red banner that says what went wrong in the call of the voice
    /// channel named `channel`.
    pub fn banner(&self, channel: &str) -> Banner {
        let title = match self.effect {
            FailureEffect::NotJoined => messages::couldnt_join(channel).into(),
            FailureEffect::Ended => SharedString::from(messages::CALL_ENDED),
            FailureEffect::Unheard => messages::CANT_HEAR_EVERYONE.into(),
        };
        Banner::new(BannerTone::Danger, title).body(messages::call_error(channel, &self.error))
    }
}

/// A failure of `room`'s call for each error in `now` beyond those in
/// `before`; two backends can fail with equal errors, and each counts.
fn newly_unheard(room: &RoomId, before: &[CallError], now: &[CallError]) -> Vec<CallFailure> {
    let mut known: Vec<&CallError> = before.iter().collect();
    now.iter()
        .filter(|error| match known.iter().position(|seen| seen == error) {
            Some(index) => {
                known.swap_remove(index);
                false
            }
            None => true,
        })
        .cloned()
        .map(|error| CallFailure {
            room: room.clone(),
            effect: FailureEffect::Unheard,
            error,
        })
        .collect()
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::Call;
    use loaf_core::ports::media_engine::MediaEncryption;

    use super::*;

    /// The voice channel `name`'s room.
    fn room(name: &str) -> RoomId {
        RoomId::try_from(format!("!{name}:x").as_str()).unwrap()
    }

    /// In the hangout's call or joining it, as `connection` says, not
    /// hearing the people on the backends `unheard` names.
    fn active(connection: CallConnection, unheard: &[&str]) -> CallStatus {
        CallStatus::Active(Call {
            room: room("hangout"),
            encryption: MediaEncryption::None,
            connection,
            unheard: unheard.iter().map(|host| unreachable(host)).collect(),
            unsent: Vec::new(),
        })
    }

    /// The backend at `host` can't be reached.
    fn unreachable(host: &str) -> CallError {
        CallError::BackendUnreachable { host: host.to_owned() }
    }

    /// The call of the channel `name` ended, with the account as far into
    /// it as `during` says, because the backend at `a` can't be reached.
    fn ended(name: &str, during: CallStage) -> CallStatus {
        CallStatus::Ended {
            room: room(name),
            error: unreachable("a"),
            during,
        }
    }

    /// The error of the backend at `host`, which can't be reached, had
    /// `effect` on the call of the channel `name`.
    fn failure(name: &str, effect: FailureEffect, host: &str) -> CallFailure {
        CallFailure {
            room: room(name),
            effect,
            error: unreachable(host),
        }
    }

    #[test]
    fn an_end_is_what_core_says_it_is_whatever_was_shown_before() {
        // Core's statuses can go from joining, or from another call, to an
        // end with the ones between skipped.
        for before in [
            CallStatus::None,
            ended("hangout", CallStage::Joined),
            active(CallConnection::Joining, &[]),
            active(CallConnection::Connected, &[]),
            active(CallConnection::Reconnecting, &[]),
        ] {
            for name in ["hangout", "lounge"] {
                assert_eq!(
                    CallFailure::between(&before, &ended(name, CallStage::Joining)),
                    [failure(name, FailureEffect::NotJoined, "a")],
                    "{before:?}"
                );
                assert_eq!(
                    CallFailure::between(&before, &ended(name, CallStage::Joined)),
                    [failure(name, FailureEffect::Ended, "a")],
                    "{before:?}"
                );
            }
        }
    }

    #[test]
    fn only_a_newly_unheard_backend_is_a_failure() {
        let between = |before: &[&str], now: &[&str]| {
            CallFailure::between(
                &active(CallConnection::Connected, before),
                &active(CallConnection::Reconnecting, now),
            )
        };
        let unheard = |host| failure("hangout", FailureEffect::Unheard, host);
        assert_eq!(between(&[], &["a", "b"]), [unheard("a"), unheard("b")]);
        assert_eq!(between(&["a"], &["b", "a"]), [unheard("b")]);
        assert_eq!(between(&["a"], &["a", "a"]), [unheard("a")]);
        assert_eq!(between(&["a", "b"], &["b"]), []);
    }

    #[test]
    fn leaving_and_connecting_fail_at_nothing() {
        let connected = active(CallConnection::Connected, &[]);
        assert_eq!(CallFailure::between(&connected, &CallStatus::None), []);
        assert_eq!(
            CallFailure::between(&active(CallConnection::Joining, &[]), &connected),
            []
        );
    }
}
