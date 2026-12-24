//! What a change in the account's call says in toasts: each error it
//! brings.

use gpui::SharedString;
use loaf_core::calls::{CallConnection, CallError, CallStatus};
use loaf_core::rooms::RoomId;

use crate::messages;
use crate::ui::banner::{Banner, BannerTone};

/// Something that went wrong with the account's call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallFailure {
    /// The call couldn't be joined.
    NotJoined {
        /// The voice channel's room.
        room: RoomId,
        /// Why.
        error: CallError,
    },
    /// An error ended the call the account was in.
    Ended(CallError),
    /// The people on one backend can't be heard; the call goes on.
    Unheard(CallError),
}

impl CallFailure {
    /// What went wrong when the call's status went from `before` to `now`:
    /// the error that ended it, or each error `now` has in `unheard` that
    /// `before` hadn't.
    pub fn between(before: &CallStatus, now: &CallStatus) -> Vec<Self> {
        match (before, now) {
            (_, CallStatus::None) => Vec::new(),
            (_, CallStatus::Ended { room, error }) => vec![if was_in_call(before, room) {
                Self::Ended(error.clone())
            } else {
                Self::NotJoined {
                    room: room.clone(),
                    error: error.clone(),
                }
            }],
            (CallStatus::Active(earlier), CallStatus::Active(call)) if earlier.room == call.room => {
                newly_unheard(&earlier.unheard, &call.unheard)
            }
            (_, CallStatus::Active(call)) => newly_unheard(&[], &call.unheard),
        }
    }

    /// The red banner that says what went wrong. `server` is the account's
    /// homeserver, and `channel_name` gives a voice channel's name.
    pub fn banner(&self, server: &str, channel_name: impl FnOnce(&RoomId) -> SharedString) -> Banner {
        let (title, error) = match self {
            Self::NotJoined { room, error } => (messages::couldnt_join(&channel_name(room)).into(), error),
            Self::Ended(error) => (SharedString::from(messages::CALL_ENDED), error),
            Self::Unheard(error) => (messages::CANT_HEAR_EVERYONE.into(), error),
        };
        Banner::new(BannerTone::Danger, title).body(messages::call_error(server, error))
    }
}

/// Whether `status` is a call of `room` that has been connected.
fn was_in_call(status: &CallStatus, room: &RoomId) -> bool {
    match status {
        CallStatus::Active(call) => call.room == *room && call.connection != CallConnection::Joining,
        CallStatus::None | CallStatus::Ended { room: _, error: _ } => false,
    }
}

/// A failure for each error in `now` beyond those in `before`; two backends
/// can fail with equal errors, and each counts.
fn newly_unheard(before: &[CallError], now: &[CallError]) -> Vec<CallFailure> {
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
        .map(CallFailure::Unheard)
        .collect()
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::Call;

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
            encrypted: false,
            connection,
            unheard: unheard.iter().map(|host| unreachable(host)).collect(),
        })
    }

    /// The backend at `host` can't be reached.
    fn unreachable(host: &str) -> CallError {
        CallError::BackendUnreachable { host: host.to_owned() }
    }

    /// The call of the channel `name` ended because the backend at `a`
    /// can't be reached.
    fn ended(name: &str) -> CallStatus {
        CallStatus::Ended {
            room: room(name),
            error: unreachable("a"),
        }
    }

    /// The call of the channel `name` couldn't be joined for that reason.
    fn not_joined(name: &str) -> CallFailure {
        CallFailure::NotJoined {
            room: room(name),
            error: unreachable("a"),
        }
    }

    #[test]
    fn an_end_before_the_call_connected_is_a_failed_join() {
        for before in [CallStatus::None, ended("hangout"), active(CallConnection::Joining, &[])] {
            assert_eq!(
                CallFailure::between(&before, &ended("hangout")),
                [not_joined("hangout")],
                "{before:?}"
            );
        }
    }

    #[test]
    fn an_end_after_the_call_connected_ends_the_call() {
        for connection in [CallConnection::Connected, CallConnection::Reconnecting] {
            assert_eq!(
                CallFailure::between(&active(connection, &[]), &ended("hangout")),
                [CallFailure::Ended(unreachable("a"))],
                "{connection:?}"
            );
        }
    }

    #[test]
    fn a_failed_switch_to_another_call_is_a_failed_join() {
        assert_eq!(
            CallFailure::between(&active(CallConnection::Connected, &[]), &ended("lounge")),
            [not_joined("lounge")]
        );
    }

    #[test]
    fn only_a_newly_unheard_backend_is_a_failure() {
        let between = |before: &[&str], now: &[&str]| {
            CallFailure::between(
                &active(CallConnection::Connected, before),
                &active(CallConnection::Reconnecting, now),
            )
        };
        let unheard = |host| CallFailure::Unheard(unreachable(host));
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
