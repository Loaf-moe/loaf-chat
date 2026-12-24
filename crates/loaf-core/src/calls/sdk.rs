//! The only place in `calls` that touches matrix-sdk's types: a voice
//! channel's encryption, call backends and memberships, and what the
//! homeserver is asked for to join its call and leave it.

use core::time::Duration;

use matrix_sdk::config::RequestConfig;
use matrix_sdk::deserialized_responses::{RawSyncOrStrippedState, SyncOrStrippedState};
use matrix_sdk::reqwest::StatusCode;
use matrix_sdk::ruma::api::client::account::request_openid_token;
use matrix_sdk::ruma::api::client::delayed_events::DelayParameters;
use matrix_sdk::ruma::api::client::delayed_events::delayed_state_event::unstable as delayed_state_event;
use matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::{UpdateAction, unstable_v1 as update_delay};
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::api::client::state::send_state_event;
use matrix_sdk::ruma::api::error::FromHttpResponseError;
use matrix_sdk::ruma::events::SyncStateEvent;
use matrix_sdk::ruma::events::call::member::{
    ActiveFocus, ActiveLivekitFocus, Application, CallApplicationContent, CallMemberEventContent, CallMemberStateKey,
    CallScope, Focus, LivekitFocus, MembershipData,
};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedDeviceId, OwnedRoomId, OwnedUserId};
use matrix_sdk::{Error, HttpError, Room, RoomState};

use super::CallError;
use super::backends::Backend;
use super::token::{CallToken, OpenIdToken, request_token_until_reached};
use crate::rooms::RoomId;
use crate::session::{MatrixClient, Refusal, Unreachable, server_error};

/// How long a call membership lasts unless it is sent again.
const MEMBERSHIP_LIFETIME: Duration = Duration::from_hours(4);

/// How long after it is scheduled, or put off again, a delayed leave is
/// sent.
pub(crate) const LEAVE_DELAY: Duration = Duration::from_secs(8);

/// The code of a [`CallError::Other`] that matrix-sdk reports about this
/// device, which has none of its own.
const SDK_FAILURE: &str = "matrix-sdk";

/// A voice channel the account has joined, as this device takes part in
/// its call.
pub(crate) struct CallRoom {
    /// The channel's room.
    room: Room,
    /// The account.
    user: OwnedUserId,
    /// This device.
    device: OwnedDeviceId,
}

/// A leave the homeserver sends by itself once its delay runs out
/// (MSC4140).
pub(crate) struct DelayedLeave {
    /// The homeserver's id for it.
    delay_id: String,
}

/// Someone else's membership in a call.
struct OtherMembership {
    /// When they joined, by their homeserver's clock.
    since: MilliSecondsSinceUnixEpoch,
    /// The backend they are on; `None` when their membership names none
    /// that reads.
    backend: Option<Backend>,
}

impl CallRoom {
    /// The voice channel `id` names; `None` when it isn't one the account
    /// has joined.
    pub(crate) fn find(client: &MatrixClient, id: &RoomId) -> Option<Self> {
        let client = client.sdk();
        let room = client
            .get_room(&OwnedRoomId::try_from(id).ok()?)
            .filter(|room| room.state() == RoomState::Joined && room.room_type() == Some(RoomType::Call))?;
        let meta = client.session_meta()?;
        Some(Self {
            room,
            user: meta.user_id.clone(),
            device: meta.device_id.clone(),
        })
    }

    /// Whether the store knows the room to be encrypted.
    pub(crate) fn is_known_encrypted(&self) -> bool {
        self.room.encryption_state().is_encrypted()
    }

    /// Whether the room is encrypted, asking the homeserver when the store
    /// doesn't know.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused to say.
    pub(crate) async fn is_encrypted(&self) -> Result<bool, CallError> {
        let state = self.room.latest_encryption_state().await;
        state
            .map(|state| state.is_encrypted())
            .map_err(|error| self.homeserver_error(&error))
    }

    /// The call backend the account's homeserver advertises (MSC4143): its
    /// first `LiveKit` transport.
    ///
    /// # Errors
    ///
    /// [`CallError::NoBackend`] when it advertises none; otherwise the
    /// homeserver couldn't be reached or refused to say.
    pub(crate) async fn own_backend(&self) -> Result<Backend, CallError> {
        let transports = self.room.client().discover_rtc_transports().await;
        transports
            .map_err(|error| self.homeserver_error(&error.into()))?
            .unwrap_or_default()
            .iter()
            .find_map(livekit_backend)
            .ok_or_else(|| CallError::NoBackend { server: self.server() })
    }

    /// The backend of each membership in the call but this device's own,
    /// who joined first first; `None` for one that names no backend. This
    /// device's own is one an earlier run left behind.
    ///
    /// # Errors
    ///
    /// The store couldn't read the memberships.
    pub(crate) async fn other_backends(&self) -> Result<Vec<Option<Backend>>, CallError> {
        let events = self.room.get_state_events_static::<CallMemberEventContent>().await;
        let mut others: Vec<OtherMembership> = events
            .map_err(|error| self.homeserver_error(&error))?
            .iter()
            .flat_map(|event| self.other_memberships(event))
            .collect();
        others.sort_by_key(|membership| membership.since);
        Ok(others.into_iter().map(|membership| membership.backend).collect())
    }

    /// The memberships in the room's call that `event` holds and that
    /// haven't run out, but this device's own; none for an event that is
    /// redacted or doesn't read.
    fn other_memberships(&self, event: &RawSyncOrStrippedState<CallMemberEventContent>) -> Vec<OtherMembership> {
        let Ok(SyncOrStrippedState::Sync(SyncStateEvent::Original(event))) = event.deserialize() else {
            return Vec::new();
        };
        event
            .content
            .active_memberships(Some(event.origin_server_ts))
            .iter()
            .filter(|membership| membership.is_room_call())
            .filter(|membership| !(event.sender == self.user && membership.device_id() == self.device))
            .map(|membership| OtherMembership {
                since: membership.created_ts().unwrap_or(event.origin_server_ts),
                backend: preferred_backend(membership),
            })
            .collect()
    }

    /// Gets the token that lets this device into the call on `backend`: an
    /// `OpenID` token from the homeserver, asked for with the SDK's short
    /// retry and exchanged at the token service, which is tried for a minute
    /// while it can't be reached.
    ///
    /// # Errors
    ///
    /// The homeserver or the token service couldn't be reached or refused.
    pub(crate) async fn request_token(&self, backend: &Backend) -> Result<CallToken, CallError> {
        let client = self.room.client();
        let openid = client
            .send(request_openid_token::v3::Request::new(self.user.clone()))
            .with_request_config(RequestConfig::short_retry())
            .await;
        let openid = openid.map_err(|error| self.homeserver_error(&error.into()))?.into();
        request_token_until_reached(
            client.http_client(),
            backend,
            self.room.room_id().as_str(),
            &openid,
            self.device.as_str(),
        )
        .await
        .map_err(|error| CallError::from_token(error, backend.host()))
    }

    /// Puts this device in the call for everyone to see, on `backend`, for
    /// [`MEMBERSHIP_LIFETIME`], giving up after the SDK's short retry.
    /// Takes the place of any membership this device has there.
    ///
    /// # Errors
    ///
    /// [`CallError::MembershipRefused`] when the homeserver refuses it;
    /// otherwise it couldn't be reached.
    pub(crate) async fn send_membership(&self, backend: &Backend) -> Result<(), CallError> {
        self.send_member_event(&self.membership_on(backend))
            .await
            .map_err(|error| {
                refusal_of(&error).map_or_else(
                    || self.homeserver_error(&error),
                    |Refusal { code, message }| CallError::MembershipRefused { code, text: message },
                )
            })
    }

    /// Sends `content` as this device's call member event, giving up after
    /// the SDK's short retry.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused.
    async fn send_member_event(&self, content: &CallMemberEventContent) -> Result<(), Error> {
        let request = send_state_event::v3::Request::new(self.room.room_id().to_owned(), &self.state_key(), content)?;
        let sent = self.room.client().send(request);
        sent.with_request_config(RequestConfig::short_retry()).await?;
        Ok(())
    }

    /// Schedules this device's leave [`LEAVE_DELAY`] from now (MSC4140), so
    /// an app that dies leaves the call, giving up after the SDK's short
    /// retry. `None` when the homeserver has no delayed events (logged), as
    /// [`lacks_delayed_events`] reads it.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached, or was still failing or limiting
    /// the rate of requests on the last try.
    pub(crate) async fn schedule_leave(&self) -> Result<Option<DelayedLeave>, CallError> {
        let request = delayed_state_event::Request::new(
            self.room.room_id().to_owned(),
            self.state_key().as_ref().to_owned(),
            DelayParameters::Timeout { timeout: LEAVE_DELAY },
            &no_membership(),
        )
        .map_err(|error| self.homeserver_error(&error.into()))?;
        let sent = self.room.client().send(request);
        match sent.with_request_config(RequestConfig::short_retry()).await {
            Ok(answer) => Ok(Some(DelayedLeave {
                delay_id: answer.delay_id,
            })),
            Err(error) if lacks_delayed_events(&error) => {
                tracing::warn!(%error, "no delayed leave: a crash would leave this device in the call until its membership runs out");
                Ok(None)
            }
            Err(error) => Err(self.homeserver_error(&error.into())),
        }
    }

    /// Takes this device out of the call for everyone to see, giving up
    /// after the SDK's short retry.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused.
    pub(crate) async fn take_membership_back(&self) -> Result<(), CallError> {
        let sent = self.send_member_event(&no_membership()).await;
        sent.map_err(|error| self.homeserver_error(&error))
    }

    /// Cancels `leave`, giving up after the SDK's short retry.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused.
    pub(crate) async fn cancel_leave(&self, leave: DelayedLeave) -> Result<(), CallError> {
        let cancelled = self
            .room
            .client()
            .send(update_delay::Request::new(leave.delay_id, UpdateAction::Cancel))
            .with_request_config(RequestConfig::short_retry())
            .await;
        cancelled
            .map(|_| ())
            .map_err(|error| self.homeserver_error(&error.into()))
    }

    /// This device's membership in the call, on `backend`.
    fn membership_on(&self, backend: &Backend) -> CallMemberEventContent {
        CallMemberEventContent::new(
            Application::Call(CallApplicationContent::new(String::new(), CallScope::Room)),
            self.device.clone(),
            ActiveFocus::Livekit(ActiveLivekitFocus::new()),
            vec![Focus::Livekit(LivekitFocus::new(
                self.room.room_id().to_string(),
                backend.service_url().to_owned(),
            ))],
            None,
            Some(MEMBERSHIP_LIFETIME),
        )
    }

    /// The state key of this device's membership in a room's call.
    fn state_key(&self) -> CallMemberStateKey {
        CallMemberStateKey::new(self.user.clone(), Some(format!("{}_m.call", self.device)), true)
    }

    /// The name of the account's homeserver.
    fn server(&self) -> String {
        self.user.server_name().to_string()
    }

    /// What `error`, from asking the account's homeserver, ends a call
    /// with.
    fn homeserver_error(&self, error: &Error) -> CallError {
        if Unreachable::try_from(error).is_ok() {
            return CallError::HomeserverUnreachable { server: self.server() };
        }
        refusal_of(error).map_or_else(
            || CallError::Other {
                code: SDK_FAILURE.to_owned(),
                text: error.to_string(),
            },
            CallError::from,
        )
    }
}

/// The content of a call member event that says its device has left.
fn no_membership() -> CallMemberEventContent {
    CallMemberEventContent::new_empty(None)
}

/// The backend `transport` names; `None` when it isn't a `LiveKit` one or
/// its URL doesn't read (logged).
fn livekit_backend(transport: &RtcTransport) -> Option<Backend> {
    let RtcTransport::LiveKit(livekit) = transport else {
        return None;
    };
    read_backend(&livekit.service_url)
}

/// The backend `membership` prefers; `None` when it names none, or one
/// whose URL doesn't read (logged).
fn preferred_backend(membership: &MembershipData<'_>) -> Option<Backend> {
    let Some(Focus::Livekit(livekit)) = membership.foci_preferred().first() else {
        return None;
    };
    read_backend(&livekit.service_url)
}

/// The backend at `service_url`; `None` when that doesn't read (logged).
fn read_backend(service_url: &str) -> Option<Backend> {
    Backend::try_from(service_url)
        .inspect_err(|error| tracing::warn!(%error, service_url, "skipping a call backend whose URL doesn't read"))
        .ok()
}

/// Whether `error`, from scheduling a delayed event, is the answer of a
/// homeserver that takes none (MSC4140): any 4xx but "too many requests",
/// or a success that names no delayed event, from one that read the request
/// as an event to send now.
fn lacks_delayed_events(error: &HttpError) -> bool {
    if let HttpError::Api(answer) = error
        && matches!(**answer, FromHttpResponseError::Deserialization(_))
    {
        return true;
    }
    server_error(error).is_some_and(|refusal| {
        refusal.status_code.is_client_error() && refusal.status_code != StatusCode::TOO_MANY_REQUESTS
    })
}

/// The homeserver's refusal in `error`; `None` when it gave no Matrix
/// answer or the failure was on this device.
fn refusal_of(error: &Error) -> Option<Refusal> {
    if Unreachable::try_from(error).is_ok() {
        return None;
    }
    let Error::Http(http) = error else {
        return None;
    };
    server_error(http).map(Refusal::from)
}

impl From<Refusal> for CallError {
    /// A refusal with no variant of its own, whole.
    fn from(refusal: Refusal) -> Self {
        Self::Other {
            code: refusal.code,
            text: refusal.message,
        }
    }
}

impl From<request_openid_token::v3::Response> for OpenIdToken {
    /// The homeserver's answer, as the token service takes it.
    fn from(answer: request_openid_token::v3::Response) -> Self {
        Self {
            access_token: answer.access_token,
            token_type: answer.token_type.to_string(),
            matrix_server_name: answer.matrix_server_name.to_string(),
            expires_in: answer.expires_in.as_secs(),
        }
    }
}
