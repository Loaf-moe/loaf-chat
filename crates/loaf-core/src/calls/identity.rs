//! Who a device in a call is to the call's backends.

use core::fmt;

use crate::session::UserId;

/// A device's identity on a call backend: `{user_id}:{device_id}`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MediaIdentity(String);

impl MediaIdentity {
    /// The identity of `user`'s device `device`.
    pub(crate) fn new(user: &UserId, device: &str) -> Self {
        Self(format!("{}:{device}", user.as_str()))
    }

    /// The identity as the backend has it.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MediaIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
