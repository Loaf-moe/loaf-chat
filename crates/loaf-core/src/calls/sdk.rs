//! Where `calls` talks to matrix-sdk's client and rooms: a voice channel's
//! encryption, call backends and memberships, and what the homeserver is
//! asked for to join its call and leave it.

use core::future::{pending, ready};
#[cfg(any(test, feature = "test-support"))]
use core::iter::empty;
use core::time::Duration;

use matrix_sdk::config::RequestConfig;
use matrix_sdk::deserialized_responses::{EncryptionInfo, RawSyncOrStrippedState, SyncOrStrippedState};
use matrix_sdk::encryption::identities::Device;
use matrix_sdk::event_handler::EventHandlerDropGuard;
use matrix_sdk::reqwest::StatusCode;
use matrix_sdk::ruma::api::client::account::request_openid_token;
use matrix_sdk::ruma::api::client::delayed_events::DelayParameters;
use matrix_sdk::ruma::api::client::delayed_events::delayed_state_event::unstable as delayed_state_event;
use matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::{UpdateAction, unstable_v1 as update_delay};
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::api::client::state::send_state_event;
use matrix_sdk::ruma::api::error::{Error as ApiError, ErrorKind, FromHttpResponseError};
use matrix_sdk::ruma::events::call::member::{
    ActiveFocus, ActiveLivekitFocus, Application, CallApplicationContent, CallMemberEventContent, CallMemberStateKey,
    CallScope, Focus, LivekitFocus, MembershipData,
};
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::{AnyToDeviceEvent, OriginalSyncStateEvent, SyncStateEvent, TimelineEventType};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedDeviceId, OwnedUserId};
use matrix_sdk::sync::{JoinedRoomUpdate, RoomUpdate, State};
use matrix_sdk::{Client, EncryptionState, Error, HttpError, Room, RoomState, StoreError};
use matrix_sdk_base::crypto::CollectStrategy;
use serde_json::Value;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::CallError;
use super::backends::Backend;
use super::identity::MediaIdentity;
use super::keys::{MEDIA_KEY_EVENT, MediaKey};
use super::membership::{DelayError, DelayedLeave, LEAVE_DELAY, MEMBERSHIP_LIFETIME, MembershipRequests};
use super::own_key::{KeySend, KeySends, OwnKey, Recipient};
use super::token::{CallToken, OpenIdToken, request_token_until_reached};
use crate::ports::media_engine::MediaEncryption;
use crate::rooms::RoomId;
#[cfg(any(test, feature = "test-support"))]
use crate::session::Seam;
use crate::session::{MatrixClient, Refusal, Unreachable, UserId, server_error};

/// The key the account's store keeps the audio settings under.
/// The key the account's store keeps the call settings under.
const CALL_SETTINGS: &[u8] = b"moe.loaf.call_audio";

/// The call settings as the account's store keeps them. Sign-out deletes
/// the store, and them with it.
#[derive(Clone)]
pub(crate) struct StoredSettings(Client);

impl StoredSettings {
    /// What `client`'s store keeps of the call settings.
    pub(crate) fn new(client: &MatrixClient) -> Self {
        Self(client.sdk().clone())
    }

    /// The kept settings as they were written; `None` when none are kept
    /// or the store won't say.
    pub(crate) async fn read(&self) -> Option<Vec<u8>> {
        self.0
            .state_store()
            .get_custom_value(CALL_SETTINGS)
            .await
            .inspect_err(|error| tracing::warn!(%error, "the store couldn't read the kept audio settings"))
            .inspect_err(|error| tracing::warn!(%error, "couldn't read the kept call settings"))
            .ok()
            .flatten()
    }

    /// Keeps `settings` as the call settings.
    ///
    /// # Errors
    ///
    /// The store wouldn't take them.
    pub(crate) async fn write(&self, settings: Vec<u8>) -> Result<(), StoreError> {
        self.0
            .state_store()
            .set_custom_value_no_read(CALL_SETTINGS, settings)
            .await
    }
}

/// A voice channel the account has joined, as this device takes part in
/// its call.
#[derive(Clone)]
pub(crate) struct CallRoom {
    /// The channel's room id.
    id: RoomId,
    /// The channel's room.
    room: Room,
    /// The account.
    user: OwnedUserId,
    /// This device.
    device: OwnedDeviceId,
}

/// Another device in a call.
pub(crate) struct OtherMember {
    /// Whose device it is.
    pub user: UserId,
    /// The device's id.
    pub device: String,
    /// Its identity on the backend.
    pub identity: MediaIdentity,
    /// The backend it is on, or why its membership names none.
    pub backend: Result<Backend, CallError>,
    /// When it joined, by its homeserver's clock.
    pub since: MilliSecondsSinceUnixEpoch,
}

impl OtherMember {
    /// The device whose `membership` is one of those in `event`.
    fn new(event: &OriginalSyncStateEvent<CallMemberEventContent>, membership: &MembershipData<'_>) -> Self {
        let user = UserId::from(&*event.sender);
        let device = membership.device_id().to_string();
        Self {
            identity: MediaIdentity::new(&user, &device),
            since: membership.created_ts().unwrap_or(event.origin_server_ts),
            backend: preferred_backend(membership, user.clone()),
            user,
            device,
        }
    }
}

impl From<&OtherMember> for Recipient {
    /// The device `member` is, as keys are sent to it.
    fn from(member: &OtherMember) -> Self {
        Self {
            user: member.user.clone(),
            device: member.device.clone(),
            joined_ms: member.since.get().into(),
        }
    }
}

/// How a user stands in a room.
pub(crate) enum Standing {
    /// They are a joined member.
    Joined,
    /// They aren't.
    NotJoined,
    /// The room's members couldn't be read.
    Unreadable,
}

/// Says when sync has changed who is in a room's call, or whether the
/// account is in the room.
pub(crate) struct RoomChanges(broadcast::Receiver<RoomUpdate>);

impl RoomChanges {
    /// Resolves when sync has next made such a change, or may have, with the
    /// change already in the store. Nothing is lost when this stops being
    /// awaited.
    pub(crate) async fn next(&mut self) {
        loop {
            match self.0.recv().await {
                Ok(RoomUpdate::Joined { room: _, updates }) if !changes_call(&updates) => {}
                Ok(_) | Err(RecvError::Lagged(_)) => return,
                // The client is gone, and the call goes with it.
                Err(RecvError::Closed) => pending().await,
            }
        }
    }
}

/// The media keys sync delivers for one room's call. Dropping it stops
/// them.
pub(crate) struct MediaKeys {
    /// The keys not taken yet.
    keys: UnboundedReceiver<MediaKey>,
    /// Removes the client's to-device handler with this.
    _handler: EventHandlerDropGuard,
}

impl MediaKeys {
    /// The next key. Nothing is lost when this stops being awaited.
    pub(crate) async fn next(&mut self) -> MediaKey {
        match self.keys.recv().await {
            Some(key) => key,
            // The client is gone, and the call goes with it.
            None => pending().await,
        }
    }
}

impl CallRoom {
    /// The voice channel `id` names; `None` when it isn't one the account
    /// has joined.
    pub(crate) fn find(client: &MatrixClient, id: &RoomId) -> Option<Self> {
        let client = client.sdk();
        let room = client.get_room(id.sdk()).filter(is_joined_voice_channel)?;
        let meta = client.session_meta()?;
        Some(Self {
            id: id.clone(),
            room,
            user: meta.user_id.clone(),
            device: meta.device_id.clone(),
        })
    }

    /// The channel's room id.
    pub(crate) const fn id(&self) -> &RoomId {
        &self.id
    }

    /// The account, and this device's identity on a backend.
    pub(crate) fn own_identity(&self) -> (UserId, MediaIdentity) {
        let user = UserId::from(&*self.user);
        let identity = MediaIdentity::new(&user, self.device.as_str());
        (user, identity)
    }

    /// Whether the account is in the room.
    pub(crate) fn is_joined(&self) -> bool {
        self.room.state() == RoomState::Joined
    }

    /// How the call's media is encrypted, as far as the store knows: not at
    /// all when it doesn't know the room to be encrypted.
    pub(crate) fn known_encryption(&self) -> MediaEncryption {
        self.room.encryption_state().into()
    }

    /// How the call's media is encrypted, asking the homeserver whether the
    /// room is when the store doesn't know.
    ///
    /// # Errors
    ///
    /// The homeserver couldn't be reached or refused to say.
    pub(crate) async fn encryption(&self) -> Result<MediaEncryption, CallError> {
        let state = self.room.latest_encryption_state().await;
        state
            .map(MediaEncryption::from)
            .map_err(|error| self.homeserver_error(&error))
    }

    /// The call backend the account's homeserver advertises (MSC4143): its
    /// first `LiveKit` transport.
    ///
    /// # Errors
    ///
    /// [`CallError::NoBackend`] when it advertises none;
    /// [`CallError::InvalidBackend`] when it advertises some, and the URL of
    /// none reads; otherwise the homeserver couldn't be reached or refused to
    /// say.
    pub(crate) async fn own_backend(&self) -> Result<Backend, CallError> {
        let transports = self.room.client().discover_rtc_transports().await;
        let transports = transports
            .map_err(|error| self.homeserver_error(&error.into()))?
            .unwrap_or_default();
        let urls: Vec<&str> = transports.iter().filter_map(livekit_url).collect();
        urls.iter()
            .find_map(|url| read_backend(url))
            .ok_or_else(|| match urls.first() {
                Some(url) => CallError::InvalidBackend {
                    server: self.server(),
                    url: (*url).to_owned(),
                },
                None => CallError::NoBackend { server: self.server() },
            })
    }

    /// Every device in the call but this one, who joined first first. A
    /// membership of this device's own is one an earlier run left behind.
    ///
    /// # Errors
    ///
    /// The store couldn't read the memberships.
    pub(crate) async fn other_members(&self) -> Result<Vec<OtherMember>, CallError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(Some(_)) = self
            .room
            .client()
            .state_store()
            .get_custom_value(Seam::CallMemberships.key())
            .await
        {
            return Err(CallError::Sdk {
                text: "the store holds loaf.test.fail_call_memberships".to_owned(),
            });
        }
        let events = self.room.get_state_events_static::<CallMemberEventContent>().await;
        let mut others: Vec<OtherMember> = events
            .map_err(|error| self.homeserver_error(&error))?
            .iter()
            .flat_map(|event| self.members_in(event))
            .collect();
        others.sort_by_key(|member| member.since);
        Ok(others)
    }

    /// How `user` stands in the room, asking the homeserver for its members
    /// when sync hasn't brought them all.
    pub(crate) async fn standing_of(&self, user: &UserId) -> Standing {
        let Ok(id) = OwnedUserId::try_from(user.as_str()) else {
            return Standing::NotJoined;
        };
        match self.room.get_member(&id).await {
            Ok(Some(member)) if *member.membership() == MembershipState::Join => Standing::Joined,
            Ok(_) => Standing::NotJoined,
            Err(error) => {
                tracing::warn!(%error, "couldn't read the room's members");
                Standing::Unreadable
            }
        }
    }

    /// Says when sync changes the room from here on.
    pub(crate) fn changes(&self) -> RoomChanges {
        RoomChanges(self.room.subscribe_to_updates())
    }

    /// Receives the media keys sync delivers for the room's call from here
    /// on. One that came in the clear to a call with `encryption` is dropped
    /// (logged): the homeserver could have made it up.
    pub(crate) fn media_keys(&self, encryption: MediaEncryption) -> MediaKeys {
        let client = self.room.client();
        let room = self.room.room_id().to_owned();
        let (sender, keys) = unbounded_channel();
        let handler = client.add_event_handler(move |event: Raw<AnyToDeviceEvent>, olm: Option<EncryptionInfo>| {
            if let Some(key) = read_media_key(&event) {
                if !key.is_for(&room) {
                    tracing::info!(room = key.room.as_str(), "dropping a media key for another room");
                } else if encryption == MediaEncryption::PerSender && olm.is_none() {
                    tracing::warn!(identity = %key.identity, "dropping a media key sent in the clear");
                } else {
                    // Nobody receives once the call has ended.
                    drop(sender.send(key));
                }
            }
            ready(())
        });
        MediaKeys {
            keys,
            _handler: client.event_handler_drop_guard(handler),
        }
    }

    /// The devices `event` puts in the room's call and whose memberships
    /// haven't run out, but this one; none for an event that is redacted or
    /// doesn't read.
    fn members_in(&self, event: &RawSyncOrStrippedState<CallMemberEventContent>) -> Vec<OtherMember> {
        let Ok(SyncOrStrippedState::Sync(SyncStateEvent::Original(event))) = event.deserialize() else {
            return Vec::new();
        };
        event
            .content
            .active_memberships(Some(event.origin_server_ts))
            .iter()
            .filter(|membership| membership.is_room_call())
            .filter(|membership| !(event.sender == self.user && membership.device_id() == self.device))
            .map(|membership| OtherMember::new(&event, membership))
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

    /// Sends `membership`, giving up after the SDK's short retry.
    ///
    /// # Errors
    ///
    /// [`CallError::MembershipRefused`] when the homeserver refuses it;
    /// otherwise it couldn't be reached, or couldn't take it just now.
    async fn send_as_member(&self, membership: &CallMemberEventContent) -> Result<(), CallError> {
        self.send_member_event(membership)
            .await
            .map_err(|error| match membership_refusal(&error) {
                Some(Refusal { code, message }) => CallError::MembershipRefused {
                    server: self.server(),
                    code,
                    text: message,
                },
                None => self.homeserver_error(&error),
            })
    }

    /// Has the homeserver do `action` to `leave`, giving up after the SDK's
    /// short retry.
    ///
    /// # Errors
    ///
    /// The homeserver holds `leave` no more, couldn't be reached or refused.
    async fn update_leave(&self, leave: &DelayedLeave, action: UpdateAction) -> Result<(), DelayError> {
        let updated = self
            .room
            .client()
            .send(update_delay::Request::new(leave.delay_id.clone(), action))
            .with_request_config(RequestConfig::short_retry())
            .await;
        match updated {
            Ok(_) => Ok(()),
            Err(error) if matches!(error.client_api_error_kind(), Some(ErrorKind::NotFound)) => Err(DelayError::Sent),
            Err(error) => Err(self.homeserver_error(&error.into()).into()),
        }
    }

    /// When this device joined the call, by its homeserver's clock; `None`
    /// when sync hasn't brought its membership back.
    async fn joined_at(&self) -> Option<MilliSecondsSinceUnixEpoch> {
        let event = self
            .room
            .get_state_event_static_for_key::<CallMemberEventContent, _>(&self.state_key())
            .await
            .inspect_err(|error| tracing::warn!(%error, "couldn't read this device's call membership"))
            .ok()??;
        let Ok(SyncOrStrippedState::Sync(SyncStateEvent::Original(event))) = event.deserialize() else {
            return None;
        };
        let membership = event.content.memberships().into_iter().next()?;
        Some(membership.created_ts().unwrap_or(event.origin_server_ts))
    }

    /// This device's membership in the call, on `backend`, which lasts
    /// `lifetime` from `joined`; from when it is sent, when that is `None`.
    fn membership_on(
        &self,
        backend: &Backend,
        joined: Option<MilliSecondsSinceUnixEpoch>,
        lifetime: Duration,
    ) -> CallMemberEventContent {
        CallMemberEventContent::new(
            Application::Call(CallApplicationContent::new(String::new(), CallScope::Room)),
            self.device.clone(),
            ActiveFocus::Livekit(ActiveLivekitFocus::new()),
            vec![Focus::Livekit(LivekitFocus::new(
                self.room.room_id().to_string(),
                backend.service_url().to_owned(),
            ))],
            joined,
            Some(lifetime),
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
        CallError::from_homeserver(error, self.server())
    }
}

impl CallRoom {
    /// The key `key` of this device, as it is sent and set.
    pub(crate) fn own_media_key(&self, key: &OwnKey) -> MediaKey {
        MediaKey::of_device(
            &self.id,
            &UserId::from(&*self.user),
            self.device.as_str(),
            key.index,
            key.key.clone(),
        )
    }

    /// The devices of `recipients` as the crypto store knows them, and the
    /// recipients it knows no device for. The homeserver is asked once for
    /// the devices of a user with one it doesn't know: someone who joined a
    /// moment ago from a new device.
    async fn devices_of(&self, recipients: &[Recipient]) -> (Vec<Device>, Vec<Recipient>) {
        let encryption = self.room.client().encryption();
        let mut asked: Vec<&UserId> = Vec::new();
        let mut devices = Vec::new();
        let mut unknown = Vec::new();
        for recipient in recipients {
            let mut device = self.device_of(recipient).await;
            if device.is_none() && !asked.contains(&&recipient.user) {
                asked.push(&recipient.user);
                if let Ok(user) = OwnedUserId::try_from(recipient.user.as_str())
                    && let Err(error) = encryption.request_user_identity(&user).await
                {
                    tracing::warn!(%error, user = recipient.user.as_str(), "couldn't ask for a user's devices");
                }
                device = self.device_of(recipient).await;
            }
            match device {
                Some(device) => devices.push(device),
                None => unknown.push(recipient.clone()),
            }
        }
        (devices, unknown)
    }

    /// The device `recipient` is, when the crypto store knows it.
    async fn device_of(&self, recipient: &Recipient) -> Option<Device> {
        let user = OwnedUserId::try_from(recipient.user.as_str()).ok()?;
        let device = OwnedDeviceId::from(recipient.device.as_str());
        let found = self.room.client().encryption().get_device(&user, &device).await;
        found
            .inspect_err(|error| tracing::warn!(%error, "couldn't read a device from the crypto store"))
            .ok()
            .flatten()
    }
}

impl KeySends for CallRoom {
    async fn send_key(&self, key: &OwnKey, recipients: &[Recipient]) -> KeySend {
        let (devices, mut not_sent) = self.devices_of(recipients).await;
        if devices.is_empty() {
            return KeySend { not_sent, error: None };
        }
        let content = self.own_media_key(key).content();
        let Ok(content) = Raw::new(&content).map(Raw::cast_unchecked) else {
            // A JSON value always serialises.
            return KeySend {
                not_sent: recipients.to_vec(),
                error: None,
            };
        };
        // Every device with a membership gets the key, verified or not, as
        // Element Call sends it.
        let sent = self
            .room
            .client()
            .encryption()
            .encrypt_and_send_raw_to_device(
                devices.iter().collect(),
                MEDIA_KEY_EVENT,
                content,
                CollectStrategy::AllDevices,
            )
            .await;
        match sent {
            Ok(missed) => {
                let missed = recipients.iter().filter(|recipient| {
                    missed.iter().any(|(user, device)| {
                        (user.as_str(), device.as_str()) == (recipient.user.as_str(), recipient.device.as_str())
                    })
                });
                not_sent.extend(missed.cloned());
                KeySend { not_sent, error: None }
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't send the call's key");
                KeySend {
                    not_sent: recipients.to_vec(),
                    error: Some(self.homeserver_error(&error)),
                }
            }
        }
    }
}

impl MembershipRequests for CallRoom {
    async fn send_membership(&self, backend: &Backend) -> Result<(), CallError> {
        self.send_as_member(&self.membership_on(backend, None, MEMBERSHIP_LIFETIME))
            .await
    }

    // A homeserver takes a state event equal to the one it has for no
    // change at all, so sending the membership as it was wouldn't extend it.
    async fn extend_membership(&self, backend: &Backend, lifetimes: u32) -> Result<(), CallError> {
        let lifetime = MEMBERSHIP_LIFETIME.saturating_mul(lifetimes);
        let joined = self.joined_at().await;
        self.send_as_member(&self.membership_on(backend, joined, lifetime))
            .await
    }

    async fn take_membership_back(&self) -> Result<(), CallError> {
        let sent = self.send_member_event(&no_membership()).await;
        sent.map_err(|error| self.homeserver_error(&error))
    }

    // Which answers mean "no delayed events" is [`lacks_delayed_events`]'s.
    async fn schedule_leave(&self) -> Result<Option<DelayedLeave>, CallError> {
        let request = delayed_state_event::Request::new(
            self.room.room_id().to_owned(),
            self.state_key().as_ref().to_owned(),
            DelayParameters::Timeout { timeout: LEAVE_DELAY },
            &no_membership(),
        )
        .map_err(|error| self.homeserver_error(&error.into()))?;
        let sent = self.room.client().send(request);
        match sent.with_request_config(RequestConfig::short_retry()).await {
            Ok(answer) => Ok(Some(answer.into())),
            Err(error) if lacks_delayed_events(&error) => {
                tracing::warn!(%error, "no delayed leave: a crash would leave this device in the call until its membership runs out");
                Ok(None)
            }
            Err(error) => Err(self.homeserver_error(&error.into())),
        }
    }

    async fn restart_leave(&self, leave: &DelayedLeave) -> Result<(), DelayError> {
        self.update_leave(leave, UpdateAction::Restart).await
    }

    async fn cancel_leave(&self, leave: &DelayedLeave) -> Result<(), CallError> {
        match self.update_leave(leave, UpdateAction::Cancel).await {
            Ok(()) | Err(DelayError::Sent) => Ok(()),
            Err(DelayError::Failed(error)) => Err(error),
        }
    }
}

/// Whether `updates` may have changed who is in the room's call: they hold
/// a call member event, or a redaction, which may be of one.
fn changes_call(updates: &JoinedRoomUpdate) -> bool {
    let (State::Before(state) | State::After(state)) = &updates.state;
    let mut in_state = state.iter().map(event_type);
    let mut in_timeline = updates.timeline.events.iter().map(|event| event_type(event.raw()));
    in_state.any(|kind| kind == Some(TimelineEventType::CallMember))
        || in_timeline.any(|kind| {
            matches!(
                kind,
                Some(TimelineEventType::CallMember | TimelineEventType::RoomRedaction)
            )
        })
}

/// The type of `event`; `None` when it has none.
fn event_type<T>(event: &Raw<T>) -> Option<TimelineEventType> {
    event.get_field("type").ok().flatten()
}

/// Whether `room` is a voice channel the account has joined.
fn is_joined_voice_channel(room: &Room) -> bool {
    room.state() == RoomState::Joined && room.room_type() == Some(RoomType::Call)
}

/// The media key `event` holds; `None` for any other event, or a key that
/// doesn't read (logged).
fn read_media_key(event: &Raw<AnyToDeviceEvent>) -> Option<MediaKey> {
    let kind: String = event.get_field("type").ok()??;
    if kind != MEDIA_KEY_EVENT {
        return None;
    }
    let sender: Option<OwnedUserId> = event.get_field("sender").ok().flatten();
    let content: Option<Value> = event.get_field("content").ok().flatten();
    let key = sender
        .zip(content)
        .and_then(|(sender, content)| MediaKey::read(&UserId::from(&*sender), &content));
    if key.is_none() {
        tracing::warn!("dropping a media key that doesn't read");
    }
    key
}

impl From<delayed_state_event::Response> for DelayedLeave {
    /// The delayed leave a homeserver answers it has scheduled.
    fn from(scheduled: delayed_state_event::Response) -> Self {
        Self {
            delay_id: scheduled.delay_id,
        }
    }
}

impl From<EncryptionState> for MediaEncryption {
    /// How the media of a room's call is encrypted, from the room's `state`.
    fn from(state: EncryptionState) -> Self {
        if state.is_encrypted() {
            Self::PerSender
        } else {
            Self::None
        }
    }
}

/// Makes `client` not know whether the voice channel `room` is encrypted,
/// for tests; does nothing for any other room.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn forget_encryption(client: &MatrixClient, room: &RoomId) {
    if let Some(room) = CallRoom::find(client, room) {
        room.room
            .update_room_info(|mut info| {
                info.mark_encryption_state_missing();
                // No reason given: matrix-sdk doesn't export the type.
                (info, empty().collect())
            })
            .await;
    }
}

/// Puts the delayed leave `delay_id` of `room`'s call off once; returns
/// whether the homeserver did.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn restart_delayed_leave(client: &MatrixClient, room: &RoomId, delay_id: String) -> bool {
    let Some(room) = CallRoom::find(client, room) else {
        return false;
    };
    room.restart_leave(&DelayedLeave { delay_id }).await.is_ok()
}

/// Extends this device's membership in `room`'s call, on the backend at
/// `service_url`, to `lifetimes` lifetimes.
///
/// # Errors
///
/// There is no such call, or the homeserver didn't take it.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn extend_call_membership(
    client: &MatrixClient,
    room: &RoomId,
    service_url: &str,
    lifetimes: u32,
) -> Result<(), CallError> {
    let (Some(room), Some(backend)) = (CallRoom::find(client, room), read_backend(service_url)) else {
        return Err(CallError::NotAVoiceChannel);
    };
    room.extend_membership(&backend, lifetimes).await
}

/// The content of a call member event that says its device has left.
fn no_membership() -> CallMemberEventContent {
    CallMemberEventContent::new_empty(None)
}

/// The `livekit_service_url` of `transport`; `None` when it isn't a
/// `LiveKit` one.
fn livekit_url(transport: &RtcTransport) -> Option<&str> {
    let RtcTransport::LiveKit(livekit) = transport else {
        return None;
    };
    Some(&livekit.service_url)
}

/// The backend `membership`, which is `user`'s, prefers.
///
/// # Errors
///
/// It names none, or one whose URL doesn't read (logged).
fn preferred_backend(membership: &MembershipData<'_>, user: UserId) -> Result<Backend, CallError> {
    let Some(Focus::Livekit(livekit)) = membership.foci_preferred().first() else {
        return Err(CallError::PersonWithoutBackend { user });
    };
    let url = &livekit.service_url;
    read_backend(url).ok_or_else(|| CallError::PersonWithInvalidBackend { user, url: url.clone() })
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
    server_error(error).is_some_and(refuses)
}

/// The homeserver's refusal of the membership in `error`, from sending it;
/// `None` for any other failure, after which it may be taken yet.
fn membership_refusal(error: &Error) -> Option<Refusal> {
    let Error::Http(http) = error else {
        return None;
    };
    server_error(http).filter(|answer| refuses(answer)).map(Refusal::from)
}

/// Whether `answer` is the homeserver saying no to the request itself: any
/// 4xx but "too many requests". The same request may be taken after any
/// other answer.
fn refuses(answer: &ApiError) -> bool {
    answer.status_code.is_client_error() && answer.status_code != StatusCode::TOO_MANY_REQUESTS
}

impl CallError {
    /// What `error`, from asking the homeserver `server` or from matrix-sdk
    /// itself, ends a call with.
    fn from_homeserver(error: &Error, server: String) -> Self {
        if Unreachable::try_from(error).is_ok() {
            return Self::HomeserverUnreachable { server };
        }
        if let Error::Http(http) = error
            && let Some(answer) = server_error(http)
        {
            let Refusal { code, message } = Refusal::from(answer);
            return Self::HomeserverFailed {
                server,
                code,
                text: message,
            };
        }
        Self::Sdk {
            text: error.to_string(),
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

/// Has `client`'s store hold `value` as its call settings, whatever it
/// is, for tests of a value that can't be read.
///
/// # Errors
///
/// The store wouldn't take it.
#[cfg(any(test, feature = "test-support"))]
pub(crate) async fn keep_call_settings(client: &MatrixClient, value: Vec<u8>) -> Result<(), StoreError> {
    StoredSettings::new(client).write(value).await
}

#[cfg(test)]
mod unit_tests {
    use futures_util::FutureExt as _;
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::api::EndpointError as _;
    use matrix_sdk::ruma::api::client::uiaa::UiaaResponse;
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::exports::http::Response;
    use matrix_sdk::ruma::room_id;
    use matrix_sdk::sync::{LeftRoomUpdate, Timeline};
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use serde_json::json;

    use super::*;

    /// A room the account is in, on a homeserver of its own.
    async fn joined_room() -> Room {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        server.sync_joined_room(&client, room_id!("!v:example.org")).await
    }

    /// The state event of type `kind` as sync brings it, with no content.
    fn state_event<T>(kind: &str) -> Raw<T> {
        Raw::new(&json!({ "type": kind, "state_key": "", "content": {} }))
            .unwrap()
            .cast_unchecked()
    }

    /// `event` in a joined room's timeline.
    fn in_timeline(event: Raw<AnySyncTimelineEvent>) -> JoinedRoomUpdate {
        JoinedRoomUpdate {
            timeline: Timeline {
                events: vec![TimelineEvent::from_plaintext(event)],
                ..Timeline::default()
            },
            ..JoinedRoomUpdate::default()
        }
    }

    /// The error of a request the homeserver answered with `status` and
    /// `body`.
    fn answered(status: u16, body: &Value) -> HttpError {
        let body = body.to_string();
        let answer = Response::builder().status(status).body(body.as_bytes());
        let error = UiaaResponse::from_http_response(answer.unwrap());
        HttpError::Api(Box::new(FromHttpResponseError::Server(error)))
    }

    #[test]
    fn an_answer_that_may_change_ends_a_call_as_it_came() {
        let failed = |code: &str| CallError::HomeserverFailed {
            server: "example.org".to_owned(),
            code: code.to_owned(),
            text: "no".to_owned(),
        };
        let unreachable = CallError::HomeserverUnreachable {
            server: "example.org".to_owned(),
        };
        for (status, code, expected) in [
            (500, "M_UNKNOWN", failed("M_UNKNOWN")),
            (429, "M_LIMIT_EXCEEDED", failed("M_LIMIT_EXCEEDED")),
            (502, "", unreachable),
        ] {
            let body = if code.is_empty() {
                Value::Null
            } else {
                json!({ "errcode": code, "error": "no" })
            };
            let error = answered(status, &body);
            assert!(!lacks_delayed_events(&error), "{status}");
            let error = Error::from(error);
            assert!(membership_refusal(&error).is_none(), "{status}");
            assert_eq!(CallError::from_homeserver(&error, "example.org".to_owned()), expected);
        }
    }

    /// Whether `changes` says the room has changed.
    fn has_changed(changes: &mut RoomChanges) -> bool {
        changes.next().now_or_never().is_some()
    }

    #[tokio::test]
    async fn only_a_change_of_the_call_or_of_being_in_the_room_is_a_change() {
        let room = joined_room().await;
        let (updates, receiver) = broadcast::channel(16);
        let mut changes = RoomChanges(receiver);
        let joined = |updates| RoomUpdate::Joined {
            room: room.clone(),
            updates,
        };
        let in_state = |state| JoinedRoomUpdate {
            state,
            ..JoinedRoomUpdate::default()
        };
        let receipt = Raw::new(&json!({ "type": "m.receipt", "content": {} })).unwrap();
        let receipt = JoinedRoomUpdate {
            ephemeral: vec![receipt.cast_unchecked()],
            ..JoinedRoomUpdate::default()
        };
        let member = "org.matrix.msc3401.call.member";
        let left = RoomUpdate::Left {
            room: room.clone(),
            updates: LeftRoomUpdate::default(),
        };

        for (index, (update, is_change)) in [
            (joined(in_timeline(state_event("m.room.message"))), false),
            (joined(receipt), false),
            (
                joined(in_state(State::Before(vec![state_event("m.room.topic")]))),
                false,
            ),
            (joined(in_timeline(state_event(member))), true),
            (joined(in_state(State::Before(vec![state_event(member)]))), true),
            (joined(in_state(State::After(vec![state_event(member)]))), true),
            // Redacting a membership takes its device out of the call.
            (joined(in_timeline(state_event("m.room.redaction"))), true),
            (left, true),
        ]
        .into_iter()
        .enumerate()
        {
            updates.send(update).unwrap();
            assert_eq!(has_changed(&mut changes), is_change, "update {index}");
        }
    }

    #[tokio::test]
    async fn updates_that_were_missed_are_a_change() {
        let room = joined_room().await;
        let (updates, receiver) = broadcast::channel(1);
        let mut changes = RoomChanges(receiver);
        for _ in 0_u8..2 {
            let update = RoomUpdate::Joined {
                room: room.clone(),
                updates: JoinedRoomUpdate::default(),
            };
            updates.send(update).unwrap();
        }

        assert!(has_changed(&mut changes));
        assert!(!has_changed(&mut changes));
    }
}
