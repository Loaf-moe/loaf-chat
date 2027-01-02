//! Joining a voice channel's call and leaving it.

use alloc::sync::Arc;
use core::slice::from_ref;
use core::time::Duration;

use loaf_core::calls::{
    AudioDevices, AudioDevicesError, Call, CallConnection, CallError, CallSettings, CallStage, CallStatus,
    CallStatuses, Calls, CameraChoice, DeviceChoice, DeviceName, Level, NotHeard, PersonVolume, PersonVolumes,
    PlaybackStopped, PlayedVolume, ShareQuality, Voice, Volume,
};
use loaf_core::core::Core;
use loaf_core::fakes::{FakeConnection, FakeMediaEngine};
use loaf_core::ports::media_engine::{
    DeviceNotUsed, MediaEncryption, MediaEnd, MediaError, MediaEvent, MediaVoice, MicrophoneError,
};
use loaf_core::rooms::RoomId;
use loaf_core::session::{Ended, UserId};
use loaf_core::test_support::{
    CallDevice, CallHomeserver, HeldResponse, MembersAnswer, RoomListAnswer, SyncedRoom, SyncedToDevice,
    ToDeviceAnswer, TokenService, are_call_settings_kept, break_call_memberships, extend_call_membership,
    forget_encryption, keep_call_settings, mend_call_memberships, mount_call_backend, mount_members,
    mount_sliding_sync, mount_to_device, restart_delayed_leave, start_token_service,
};
use matrix_sdk::ruma::serde::Base64;
use matrix_sdk::ruma::serde::base64::Standard;
use serde_json::{Value, json};
use tokio::time::timeout;
use wiremock::http::Method;
use wiremock::matchers::{body_json, body_partial_json, method, path_regex, query_param, query_param_is_missing};
use wiremock::{Mock, MockBuilder, MockServer, ResponseTemplate};

use crate::lists::{rooms, wait_until_ready};
use crate::support::{MockHomeserver, TestDevice, account, empty_ok, launch_signed_in, matrix_error, quit, wait_until};

/// This device's camera, the call's pictures and a share's volume.
mod camera;
/// The devices a call captures from and plays on.
mod devices;
/// This device's key in an encrypted call.
mod own_key;
/// This device's screen share.
mod share;

/// The voice channel the tests join.
const LOUNGE: &str = "!v:x";

/// Another voice channel the account is in.
const STAGE: &str = "!w:x";

/// No request, or no membership.
const NONE: [Value; 0] = [];

/// A key's bytes.
const KEY: [u8; 3] = [1, 2, 3];

/// An account in some rooms, on a homeserver with a call backend.
struct Fixture {
    homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What the homeserver was asked about calls.
    call_homeserver: CallHomeserver,
    /// The token service of the homeserver's own backend.
    tokens: TokenService,
    /// What sliding sync answers.
    sync: RoomListAnswer,
    /// The to-device events sync delivers.
    to_device: ToDeviceAnswer,
}

/// Signs in to an account in `room` alone and waits for the first sync.
async fn account_in(room: SyncedRoom) -> Fixture {
    account_in_rooms(&[room]).await
}

/// Signs in to an account in `rooms` and waits for the first sync.
async fn account_in_rooms(synced: &[SyncedRoom]) -> Fixture {
    account_on(MockHomeserver::new().await, synced).await
}

/// Signs in to an account in `rooms` on `homeserver` and waits for the
/// first sync.
async fn account_on(homeserver: MockHomeserver, synced: &[SyncedRoom]) -> Fixture {
    let device = TestDevice::new();
    let tokens = start_token_service().await;
    let call_homeserver = mount_call_backend(&homeserver.mock, &tokens.url()).await;
    let sync = mount_sliding_sync(&homeserver.mock, synced, u32::try_from(synced.len()).unwrap()).await;
    let to_device = mount_to_device(&homeserver.mock).await;
    let core = Box::pin(launch_signed_in(&homeserver, &device)).await;
    wait_until_ready(&mut rooms(&core).sync().unwrap()).await;
    Fixture {
        homeserver,
        device,
        core,
        call_homeserver,
        tokens,
        sync,
        to_device,
    }
}

/// The voice channel [`LOUNGE`], with nobody in its call.
fn lounge_room() -> SyncedRoom {
    SyncedRoom::voice(LOUNGE, "Lounge")
}

/// Myra's device, which joined the call first.
fn myra() -> CallDevice<'static> {
    CallDevice::joined_ago("@myra:example.org", "MYRA", 60_000)
}

/// Carol's device, which joined the call after Myra's.
fn carol() -> CallDevice<'static> {
    CallDevice::joined_ago("@carol:example.org", "CAROL", 30_000)
}

/// Dave's device, which joined the call after Carol's.
fn dave() -> CallDevice<'static> {
    CallDevice::joined_ago("@dave:example.org", "DAVE", 10_000)
}

/// The refusal of `service`, told to refuse with "not here".
fn refused_by(service: &TokenService) -> CallError {
    CallError::TokenRefused {
        service: service.host(),
        code: "M_FORBIDDEN".to_owned(),
        text: "not here".to_owned(),
    }
}

/// The key `device` encrypts with in `room`'s call, at `index`.
fn key_of(device: &CallDevice<'_>, room: &str, index: u8) -> SyncedToDevice {
    SyncedToDevice::call_key(device.user, device.device, room, index, &KEY)
}

/// Signs in to an account in the voice channel [`LOUNGE`].
async fn account_in_lounge() -> Fixture {
    account_in(lounge_room()).await
}

impl Fixture {
    /// The account's calls.
    fn calls(&self) -> Calls {
        rooms(&self.core).calls().unwrap()
    }

    /// Joins the lounge's call and waits until it is connected.
    async fn join_lounge(&self) {
        self.calls().join(&lounge());
        wait_for_connection(&mut self.calls().status().unwrap(), CallConnection::Connected).await;
    }

    /// Answers with `answer` ahead of the call homeserver's own answers.
    async fn answer(&self, answer: Mock) {
        answer.with_priority(1).mount(self.homeserver.mock.server()).await;
    }

    /// Has the homeserver list `users` as the lounge's joined members.
    async fn mount_members(&self, users: &[&str]) -> MembersAnswer {
        let members: Vec<(&str, &str)> = users.iter().map(|user| (*user, "someone")).collect();
        mount_members(&self.homeserver.mock, LOUNGE, &members).await
    }

    /// How many of the requests so far were for a path containing `part`.
    async fn requests_to(&self, part: &str) -> usize {
        let requests = self.homeserver.mock.server().received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path().contains(part))
            .count()
    }

    /// Joins the lounge's call and waits for the error that ends it.
    async fn fail_to_join_lounge(&self) -> CallError {
        self.calls().join(&lounge());
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Ended { room, error, during } => {
                    assert_eq!(room, lounge());
                    assert_eq!(during, CallStage::Joining);
                    return error;
                }
                CallStatus::Active(call) if call.connection == CallConnection::Connected => {
                    panic!("the call was joined")
                }
                CallStatus::None | CallStatus::Active(_) => {}
            }
        }
    }

    /// The latest connection to the `LiveKit` server `service` names.
    fn connection_to(&self, service: &TokenService) -> Option<FakeConnection> {
        let host = service.sfu_host();
        let mut made = self.device.media.connections();
        made.retain(|connection| connection.url.contains(&host));
        made.pop()
    }

    /// Waits until a connection to the `LiveKit` server `service` names is
    /// made.
    async fn wait_for_connection_to(&self, service: &TokenService) {
        wait_until(async || self.connection_to(service).is_some()).await;
    }

    /// Waits until the latest connection to the `LiveKit` server `service`
    /// names has a key.
    async fn wait_for_key_on(&self, service: &TokenService) {
        wait_until(async || {
            self.connection_to(service)
                .is_some_and(|connection| !connection.keys.is_empty())
        })
        .await;
    }

    /// Has the lounge's call, connected on `service`, report `event`.
    fn emit(&self, service: &TokenService, event: MediaEvent) {
        self.device.media.emit(&service.sfu_host(), event);
    }

    /// Reads the statuses until a connected call has `unheard`.
    async fn wait_for_unheard(&self, unheard: &[CallError]) {
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Active(call) if call.connection == CallConnection::Connected && call.unheard == unheard => {
                    return;
                }
                CallStatus::Ended {
                    room: _,
                    error,
                    during: _,
                } => panic!("the call ended: {error}"),
                CallStatus::None | CallStatus::Active(_) => {}
            }
        }
    }

    /// Reads the statuses until a connected call's playback is `stopped`.
    async fn wait_for_playback(&self, stopped: Option<&PlaybackStopped>) -> Call {
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Active(call)
                    if call.connection == CallConnection::Connected && call.playback_stopped.as_ref() == stopped =>
                {
                    return call;
                }
                CallStatus::Ended {
                    room: _,
                    error,
                    during: _,
                } => panic!("the call ended: {error}"),
                CallStatus::None | CallStatus::Active(_) => {}
            }
        }
    }

    /// Reads the statuses until a connected call has `unsent`, and returns
    /// the call.
    async fn wait_for_unsent(&self, unsent: &[NotHeard]) -> Call {
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Active(call) if call.connection == CallConnection::Connected && call.unsent == unsent => {
                    return call;
                }
                CallStatus::Ended {
                    room: _,
                    error,
                    during: _,
                } => panic!("the call ended: {error}"),
                CallStatus::None | CallStatus::Active(_) => {}
            }
        }
    }

    /// The latest connection to `service`, once the call has one: a call
    /// is connected as soon as its own backend is.
    async fn connected_to(&self, service: &TokenService) -> FakeConnection {
        self.wait_for_connection_to(service).await;
        self.connection_to(service).unwrap()
    }

    /// The latest connection to the homeserver's own backend.
    fn own_connection(&self) -> FakeConnection {
        self.connection_to(&self.tokens).unwrap()
    }

    /// Waits until the microphone was published on the own backend as
    /// `published` says: muted or not at each publish, oldest first.
    async fn wait_for_published(&self, published: &[bool]) {
        wait_until(async || {
            self.connection_to(&self.tokens)
                .is_some_and(|connection| connection.published == published)
        })
        .await;
    }

    /// Reads the statuses until the call the account had joined has ended,
    /// and returns why.
    async fn wait_for_end(&self) -> CallError {
        let mut statuses = self.calls().status().unwrap();
        loop {
            if let CallStatus::Ended { room, error, during } = next(&mut statuses).await.unwrap() {
                assert_eq!(room, lounge());
                assert_eq!(during, CallStage::Joined);
                return error;
            }
        }
    }

    /// Waits until the client has handled every to-device event sent so
    /// far: it asks for more once it has, and an answer to that comes.
    async fn wait_for_to_device(&self) {
        let before = self.to_device.answered();
        wait_until(async || self.to_device.answered().saturating_sub(before) >= 2).await;
    }

    /// What the account sent into the lounge as its call membership.
    fn memberships(&self) -> Vec<Value> {
        self.call_homeserver.memberships_sent(LOUNGE)
    }
}

/// What keeps a join from succeeding.
#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The homeserver advertises no backend.
    NoBackend,
    /// The token service refuses the token.
    RefusedToken,
    /// The backend's `LiveKit` server can't be reached.
    UnreachableBackend,
    /// This machine's audio output can't be opened.
    NoAudioOutput,
    /// The homeserver refuses the membership.
    RefusedMembership,
}

impl Fault {
    /// Makes every later join in `fixture` meet this fault.
    fn cause(self, fixture: &Fixture) {
        let fail_connects = |error| fixture.device.media.fail_connects_to(&fixture.tokens.sfu_host(), error);
        match self {
            Self::NoBackend => fixture.call_homeserver.advertise_nothing(),
            Self::RefusedToken => fixture.tokens.refuse(403, "M_FORBIDDEN", "not in room"),
            Self::UnreachableBackend => fail_connects(MediaError::Unreachable),
            Self::NoAudioOutput => fail_connects(MediaError::NoAudioOutput {
                message: "no device".to_owned(),
            }),
            Self::RefusedMembership => fixture.call_homeserver.refuse_membership("M_FORBIDDEN", "no power"),
        }
    }
}

/// The lounge's room id.
fn lounge() -> RoomId {
    RoomId::try_from(LOUNGE).unwrap()
}

/// Matches a call member event sent with a delay.
fn delayed_leave() -> MockBuilder {
    Mock::given(method("PUT"))
        .and(path_regex("call\\.member"))
        .and(query_param("org.matrix.msc4140.delay", "8000"))
}

/// Matches a call member event sent now that joins the call.
fn membership() -> MockBuilder {
    Mock::given(method("PUT"))
        .and(path_regex("call\\.member"))
        .and(body_partial_json(json!({ "application": "m.call" })))
}

/// Matches a call member event sent now that leaves the call.
fn leave() -> MockBuilder {
    Mock::given(method("PUT"))
        .and(path_regex("call\\.member"))
        .and(query_param_is_missing("org.matrix.msc4140.delay"))
        .and(body_json(json!({})))
}

/// Matches the cancelling of a delayed leave.
fn delay_cancel() -> MockBuilder {
    Mock::given(method("POST")).and(path_regex("/delayed_events/"))
}

/// The answer of a homeserver with too much to do, as `text` says. The SDK
/// asks again at once.
fn busy(text: &str) -> ResponseTemplate {
    let body = json!({ "errcode": "M_LIMIT_EXCEEDED", "error": text, "retry_after_ms": 0_u8 });
    ResponseTemplate::new(429).set_body_json(body)
}

/// What a homeserver that answers each try with [`busy`] ends a call with.
fn too_busy(text: &str) -> CallError {
    CallError::HomeserverFailed {
        server: "example.org".to_owned(),
        code: "M_LIMIT_EXCEEDED".to_owned(),
        text: text.to_owned(),
    }
}

/// The next status, or `None` once they have ended; fails the test after
/// five seconds without either.
async fn next(statuses: &mut CallStatuses) -> Option<CallStatus> {
    timeout(Duration::from_secs(5), statuses.next()).await.unwrap()
}

/// Reads `statuses` until the account's call is at `connection`.
async fn wait_for_connection(statuses: &mut CallStatuses, connection: CallConnection) {
    loop {
        match next(statuses).await.unwrap() {
            CallStatus::Active(call) if call.connection == connection => return,
            CallStatus::Ended {
                room: _,
                error,
                during: _,
            } => panic!("the call ended: {error}"),
            CallStatus::None | CallStatus::Active(_) => {}
        }
    }
}

/// The connection of the call `status` is in; `None` when it is in none.
fn connection(status: &CallStatus) -> Option<CallConnection> {
    match status {
        CallStatus::Active(call) => Some(call.connection),
        CallStatus::None
        | CallStatus::Ended {
            room: _,
            error: _,
            during: _,
        } => None,
    }
}

#[tokio::test]
async fn joining_reports_joining_then_connected() {
    let fixture = account_in_lounge().await;
    let mut statuses = fixture.calls().status().unwrap();
    assert_eq!(next(&mut statuses).await, Some(CallStatus::None));

    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    let joining = next(&mut statuses).await.unwrap();
    assert_eq!(connection(&joining), Some(CallConnection::Joining));

    fixture.device.media.release_connects();
    let connected = next(&mut statuses).await.unwrap();
    assert_eq!(connection(&connected), Some(CallConnection::Connected));
    let connections = fixture.device.media.connections();
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].encryption, MediaEncryption::None);
    assert_eq!(connections[0].token, "jwt");
}

#[tokio::test]
async fn joining_sends_the_membership_and_schedules_the_leave() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    assert_eq!(
        fixture.memberships(),
        [json!({
            "application": "m.call",
            "call_id": "",
            "scope": "m.room",
            "device_id": "DEVICE1",
            "expires": 14_400_000_u32,
            "focus_active": { "type": "livekit", "focus_selection": "oldest_membership" },
            "foci_preferred": [{
                "type": "livekit",
                "livekit_alias": LOUNGE,
                "livekit_service_url": fixture.tokens.url(),
            }],
        })]
    );
    assert_eq!(fixture.call_homeserver.delayed_leaves_scheduled(), 1);
    // The membership and its delayed leave are the same piece of state.
    let requests = fixture.homeserver.mock.server().received_requests().await.unwrap();
    let state_keys: Vec<&str> = requests
        .iter()
        .filter(|request| request.method == Method::PUT && request.url.path().contains("call.member"))
        .filter_map(|request| request.url.path_segments()?.next_back())
        .collect();
    assert_eq!(state_keys, ["_@alice:example.org_DEVICE1_m.call"; 2]);
}

#[tokio::test]
async fn the_token_request_names_the_room_and_device() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    assert_eq!(
        fixture.tokens.requests(),
        [json!({
            "room": LOUNGE,
            "device_id": "DEVICE1",
            "openid_token": {
                "access_token": "openid-token",
                "token_type": "Bearer",
                "matrix_server_name": "example.org",
                "expires_in": 3_600_u32,
            },
        })]
    );
}

#[tokio::test]
async fn an_encrypted_rooms_call_is_encrypted() {
    let fixture = account_in(SyncedRoom::voice(LOUNGE, "Lounge").encrypted()).await;
    let mut statuses = fixture.calls().status().unwrap();
    assert_eq!(next(&mut statuses).await, Some(CallStatus::None));
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());

    let Some(CallStatus::Active(call)) = next(&mut statuses).await else {
        panic!("no call is being joined");
    };
    assert_eq!(call.encryption, MediaEncryption::PerSender);
    fixture.device.media.release_connects();
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
    assert_eq!(
        fixture.device.media.connections()[0].encryption,
        MediaEncryption::PerSender
    );
}

#[tokio::test]
async fn leaving_disconnects_and_takes_the_membership_back() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    let left = fixture.calls().leave();
    // The status doesn't wait for the homeserver.
    assert_eq!(
        next(&mut fixture.calls().status().unwrap()).await,
        Some(CallStatus::None)
    );
    left.await;

    assert!(fixture.device.media.connections()[0].disconnected);
    let memberships = fixture.memberships();
    assert_eq!(memberships.len(), 2);
    assert_eq!(memberships.last(), Some(&json!({})));
    assert_eq!(fixture.call_homeserver.delay_cancels(), 1);
}

#[tokio::test]
async fn a_second_leave_waits_for_the_first() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    drop(fixture.calls().leave());
    fixture.calls().leave().await;

    assert_eq!(fixture.memberships().last(), Some(&json!({})));
}

#[tokio::test]
async fn a_homeserver_without_delayed_events_still_joins() {
    let fixture = account_in_lounge().await;
    fixture.call_homeserver.lack_delayed_events();
    fixture.join_lounge().await;
    assert_eq!(fixture.memberships().len(), 1);

    fixture.calls().leave().await;

    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert_eq!(fixture.call_homeserver.delay_cancels(), 0);
}

#[tokio::test]
async fn leaving_before_the_backend_connects_leaves_nothing_behind() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    fixture.device.media.wait_for_connect().await;

    fixture.calls().leave().await;
    fixture.device.media.release_connects();

    assert_eq!(
        next(&mut fixture.calls().status().unwrap()).await,
        Some(CallStatus::None)
    );
    // The connect was dropped before it made a connection.
    assert_eq!(fixture.device.media.connections().len(), 0);
    assert_eq!(fixture.memberships(), NONE);
}

#[tokio::test]
async fn leaving_while_the_membership_is_sent_takes_it_back() {
    let fixture = account_in_lounge().await;
    fixture.call_homeserver.stall_joins();
    fixture.calls().join(&lounge());
    wait_until(async || fixture.memberships().len() == 1).await;

    fixture.calls().leave().await;

    assert!(fixture.device.media.connections()[0].disconnected);
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert_eq!(fixture.call_homeserver.delay_cancels(), 1);
}

#[tokio::test]
async fn joining_again_waits_for_the_leave_of_the_same_room() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.call_homeserver.fail_next_leave();

    drop(fixture.calls().leave());
    fixture.join_lounge().await;

    // The leave, its retry, and only then the new membership.
    let memberships = fixture.memberships();
    assert_eq!(memberships.len(), 4);
    assert_eq!(memberships[1..3], [json!({}), json!({})]);
    assert_eq!(memberships[3], memberships[0]);
}

#[tokio::test]
async fn joining_the_call_the_account_is_in_changes_nothing() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    let mut statuses = fixture.calls().status().unwrap();
    let before = next(&mut statuses).await;

    fixture.calls().join(&lounge());

    // Leaving and joining again would have reported joining at once.
    assert_eq!(next(&mut fixture.calls().status().unwrap()).await, before);
    fixture.calls().leave().await;
    assert_eq!(next(&mut statuses).await, Some(CallStatus::None));
    assert_eq!(fixture.memberships().len(), 2);
    assert_eq!(fixture.device.media.connections().len(), 1);
}

#[tokio::test]
async fn a_text_channel_has_no_call_to_join() {
    let fixture = account_in(SyncedRoom::room(LOUNGE, "Lounge")).await;

    fixture.calls().join(&lounge());

    assert_eq!(
        next(&mut fixture.calls().status().unwrap()).await,
        Some(CallStatus::Ended {
            room: lounge(),
            error: CallError::NotAVoiceChannel,
            during: CallStage::Joining,
        })
    );
}

#[tokio::test]
async fn a_membership_this_device_left_behind_is_replaced() {
    let old = start_token_service().await;
    let left_behind = CallDevice::joined_ago("@alice:example.org", "DEVICE1", 60_000);
    let fixture = account_in(lounge_room().in_call_on(&old.url(), &[left_behind])).await;
    fixture.join_lounge().await;

    assert_eq!(old.requests(), NONE);
    assert_eq!(fixture.tokens.requests().len(), 1);
    assert_eq!(fixture.device.media.connections().len(), 1);
    assert_eq!(
        fixture.memberships()[0]["foci_preferred"][0]["livekit_service_url"],
        json!(fixture.tokens.url())
    );
}

#[tokio::test]
async fn another_persons_backend_is_connected_beside_the_own() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;

    wait_until(async || theirs.requests().len() == 1 && fixture.tokens.requests().len() == 1).await;
    // The membership names the account's own homeserver's backend.
    assert_eq!(
        fixture.memberships()[0]["foci_preferred"][0]["livekit_service_url"],
        json!(fixture.tokens.url())
    );
}

#[tokio::test]
async fn signing_out_in_a_call_leaves_it() {
    let fixture = account_in_lounge().await;
    fixture.homeserver.mount_logout(empty_ok(), 1).await;
    fixture.join_lounge().await;
    let rooms = rooms(&fixture.core);
    let calls = fixture.calls();
    let mut statuses = calls.status().unwrap();

    account(&fixture.core).unwrap().sign_out().await;

    while next(&mut statuses).await.is_some() {}
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert!(fixture.device.media.connections()[0].disconnected);
    calls.join(&lounge());
    assert!(matches!(calls.status(), Err(Ended)));
    assert!(matches!(rooms.calls(), Err(Ended)));
}

#[tokio::test]
async fn leaving_while_the_delayed_leave_is_scheduled_cancels_it() {
    let fixture = account_in_lounge().await;
    let scheduled = ResponseTemplate::new(200).set_body_json(json!({ "delay_id": "late" }));
    let late = scheduled.set_delay(Duration::from_millis(250));
    fixture.answer(delayed_leave().respond_with(late)).await;
    fixture.calls().join(&lounge());
    wait_until(async || fixture.requests_to("call.member").await == 1).await;

    fixture.calls().leave().await;

    assert_eq!(fixture.requests_to("/delayed_events/late").await, 1);
    assert_eq!(fixture.memberships(), NONE);
}

#[tokio::test]
async fn leaving_disconnects_while_the_delayed_leave_is_scheduled() {
    let fixture = account_in_lounge().await;
    let scheduled = ResponseTemplate::new(200).set_body_json(json!({ "delay_id": "late" }));
    let (held, answer) = HeldResponse::new(scheduled);
    fixture.answer(delayed_leave().respond_with(answer)).await;
    fixture.calls().join(&lounge());
    held.wait_for_request().await;
    assert!(!fixture.device.media.connections()[0].disconnected);

    let left = fixture.calls().leave();
    // The homeserver answers only once it is released below.
    wait_until(async || fixture.device.media.connections()[0].disconnected).await;
    held.release();
    left.await;

    assert_eq!(fixture.requests_to("/delayed_events/late").await, 1);
    assert_eq!(fixture.memberships(), NONE);
}

#[tokio::test]
async fn joining_again_waits_out_a_delayed_leave_that_wasnt_cancelled() {
    let fixture = account_in_lounge().await;
    fixture
        .answer(delay_cancel().respond_with(matrix_error(403, "M_FORBIDDEN", "no")))
        .await;
    fixture.join_lounge().await;
    // Leaving doesn't wait the delay out.
    timeout(Duration::from_secs(5), fixture.calls().leave()).await.unwrap();

    fixture.calls().join(&lounge());

    // The delayed leave has most of its 8 s to go. A join that didn't wait
    // for it would connect in milliseconds.
    let mut statuses = fixture.calls().status().unwrap();
    let connected = wait_for_connection(&mut statuses, CallConnection::Connected);
    let _elapsed = timeout(Duration::from_millis(500), connected).await.unwrap_err();
    assert_eq!(fixture.device.media.connections().len(), 2);
    assert_eq!(fixture.call_homeserver.delayed_leaves_scheduled(), 1);
    assert_eq!(fixture.memberships().len(), 2);
}

#[tokio::test]
async fn a_join_tries_a_failed_homeserver_request_again() {
    let fixture = account_in_lounge().await;
    let openid = Mock::given(method("POST")).and(path_regex("/openid/request_token$"));
    for request in [openid, membership()] {
        fixture
            .answer(request.respond_with(busy("later")).up_to_n_times(1))
            .await;
    }

    fixture.join_lounge().await;

    assert_eq!(fixture.requests_to("/openid/").await, 2);
    assert_eq!(fixture.memberships().len(), 1);
}

#[tokio::test]
async fn a_homeserver_that_refuses_the_delayed_leave_is_joined_without_it() {
    let no_delay_id = ResponseTemplate::new(200).set_body_json(json!({ "event_id": "$sent-at-once" }));
    for answer in [
        matrix_error(400, "M_UNKNOWN", "no"),
        ResponseTemplate::new(404),
        matrix_error(403, "M_FORBIDDEN", "no"),
        no_delay_id,
    ] {
        let fixture = account_in_lounge().await;
        fixture.answer(delayed_leave().respond_with(answer)).await;

        fixture.join_lounge().await;

        let sent = fixture.memberships();
        assert_eq!(sent.len(), 1, "sent {sent:?}");
        // The next account's mock homeserver may listen on this one's
        // port, so the leave is answered before this account is dropped.
        fixture.calls().leave().await;
    }
}

#[tokio::test]
async fn a_delayed_leave_with_no_usable_answer_ends_the_join() {
    let fixture = account_in_lounge().await;
    fixture.answer(delayed_leave().respond_with(busy("too fast"))).await;

    assert_eq!(fixture.fail_to_join_lounge().await, too_busy("too fast"));

    // The SDK's short retry asks three times.
    assert_eq!(fixture.requests_to("call.member").await, 3);
    assert_eq!(fixture.memberships(), NONE);
    assert!(fixture.device.media.connections()[0].disconnected);
}

#[tokio::test]
async fn a_failed_join_ends_before_its_leave_is_answered() {
    let fixture = account_in_lounge().await;
    fixture
        .answer(membership().respond_with(matrix_error(403, "M_FORBIDDEN", "no")))
        .await;
    let never = ResponseTemplate::new(200).set_delay(Duration::from_secs(60));
    fixture.answer(leave().respond_with(never)).await;

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::MembershipRefused {
            server: "example.org".to_owned(),
            code: "M_FORBIDDEN".to_owned(),
            text: "no".to_owned(),
        }
    );
    assert!(fixture.device.media.connections()[0].disconnected);
}

#[tokio::test]
async fn a_homeserver_with_no_backend_says_so() {
    let fixture = account_in_lounge().await;
    Fault::NoBackend.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::NoBackend {
            server: "example.org".to_owned(),
        }
    );
    assert_eq!(fixture.memberships(), NONE);
    assert_eq!(fixture.tokens.requests(), NONE);
}

#[tokio::test]
async fn a_homeserver_that_knows_nothing_of_backends_has_none() {
    let fixture = account_in_lounge().await;
    let transports = Mock::given(method("GET")).and(path_regex("/rtc/transports$"));
    fixture
        .answer(transports.respond_with(matrix_error(404, "M_UNRECOGNIZED", "no")))
        .await;

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::NoBackend {
            server: "example.org".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_homeserver_whose_backends_url_doesnt_read_says_so() {
    let fixture = account_in_lounge().await;
    fixture.call_homeserver.advertise("livekit.example.org/jwt");

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::InvalidBackend {
            server: "example.org".to_owned(),
            url: "livekit.example.org/jwt".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_request_of_the_join_the_homeserver_refuses_ends_it() {
    let transports = || Mock::given(method("GET")).and(path_regex("/rtc/transports$"));
    let encryption = || Mock::given(method("GET")).and(path_regex("/state/m\\.room\\.encryption/?$"));
    let openid = || Mock::given(method("POST")).and(path_regex("/openid/request_token$"));
    let refused = CallError::HomeserverFailed {
        server: "example.org".to_owned(),
        code: "M_FORBIDDEN".to_owned(),
        text: "no".to_owned(),
    };
    let unreachable = CallError::HomeserverUnreachable {
        server: "example.org".to_owned(),
    };
    let forbidden = || matrix_error(403, "M_FORBIDDEN", "no");
    for (request, answer, error) in [
        (transports(), forbidden(), &refused),
        (encryption(), forbidden(), &refused),
        (encryption(), ResponseTemplate::new(502), &unreachable),
        (openid(), forbidden(), &refused),
    ] {
        let fixture = account_in_lounge().await;
        forget_encryption(&account(&fixture.core).unwrap(), &lounge())
            .await
            .unwrap();
        fixture.answer(request.respond_with(answer)).await;

        assert_eq!(fixture.fail_to_join_lounge().await, *error);
        assert_eq!(fixture.memberships(), NONE);
    }
}

#[tokio::test]
async fn a_join_asks_the_homeserver_whether_a_room_it_doesnt_know_is_encrypted() {
    let fixture = account_in_lounge().await;
    forget_encryption(&account(&fixture.core).unwrap(), &lounge())
        .await
        .unwrap();
    let encryption = Mock::given(method("GET")).and(path_regex("/state/m\\.room\\.encryption/?$"));
    let encrypted = ResponseTemplate::new(200).set_body_json(json!({ "algorithm": "m.megolm.v1.aes-sha2" }));
    fixture.answer(encryption.respond_with(encrypted)).await;

    fixture.join_lounge().await;

    assert_eq!(
        fixture.device.media.connections()[0].encryption,
        MediaEncryption::PerSender
    );
}

#[tokio::test]
async fn a_token_answer_with_no_token_ends_the_join() {
    let fixture = account_in_lounge().await;
    let no_token = json!({ "url": "wss://sfu.example" });
    fixture
        .tokens
        .answer(ResponseTemplate::new(200).set_body_json(no_token));

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::TokenUnreadable {
            service: fixture.tokens.host(),
        }
    );
}

#[tokio::test]
async fn a_refused_token_ends_the_join() {
    let fixture = account_in_lounge().await;
    Fault::RefusedToken.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::TokenRefused {
            service: fixture.tokens.host(),
            code: "M_FORBIDDEN".to_owned(),
            text: "not in room".to_owned(),
        }
    );
    // A refusal is an answer: it isn't asked for again.
    assert_eq!(fixture.tokens.requests().len(), 1);
}

#[tokio::test]
async fn a_call_is_joining_while_its_token_service_is_tried_again() {
    let fixture = account_in_lounge().await;
    fixture.tokens.go_dark();
    fixture.calls().join(&lounge());
    wait_until(async || fixture.tokens.tries().await == 1).await;

    let _elapsed = timeout(Duration::from_millis(100), fixture.wait_for_end())
        .await
        .unwrap_err();

    let status = next(&mut fixture.calls().status().unwrap()).await.unwrap();
    assert_eq!(connection(&status), Some(CallConnection::Joining));
}

#[tokio::test]
async fn a_backend_that_cant_be_reached_ends_the_join() {
    let fixture = account_in_lounge().await;
    Fault::UnreachableBackend.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::BackendUnreachable {
            host: fixture.tokens.sfu_host(),
        }
    );
}

#[tokio::test]
async fn a_backend_that_answers_with_an_error_is_named() {
    let fixture = account_in_lounge().await;
    let failing = MediaError::Other {
        message: "503 draining".to_owned(),
    };
    fixture
        .device
        .media
        .fail_connects_to(&fixture.tokens.sfu_host(), failing);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::BackendFailed {
            host: fixture.tokens.sfu_host(),
            text: "503 draining".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_store_that_cant_say_who_is_in_the_call_ends_the_join() {
    let fixture = account_in_lounge().await;
    break_call_memberships(&account(&fixture.core).unwrap()).await.unwrap();

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::Sdk {
            text: "the store holds loaf.test.fail_call_memberships".to_owned(),
        }
    );
    assert_eq!(fixture.device.media.connections().len(), 0);
}

#[tokio::test]
async fn a_store_that_cant_say_who_is_in_the_call_leaves_it_as_it_is() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room().in_call_on(&first.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;
    let account = account(&fixture.core).unwrap();
    break_call_memberships(&account).await.unwrap();

    let room = room.in_call_on(&second.url(), &[carol()]);
    fixture.sync.set(from_ref(&room), 1);
    // The change has long been read by the end of these syncs.
    for _ in 0_u8..3 {
        fixture.wait_for_to_device().await;
    }

    assert!(fixture.connection_to(&second).is_none());
    assert!(!fixture.connection_to(&first).unwrap().disconnected);
    mend_call_memberships(&account).await.unwrap();
    fixture.sync.set(&[room.in_call_on(&second.url(), &[dave()])], 1);
    wait_until(async || fixture.connection_to(&second).is_some()).await;
}

#[tokio::test]
async fn a_machine_with_no_audio_output_ends_the_join() {
    let fixture = account_in_lounge().await;
    Fault::NoAudioOutput.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::NoAudioOutput {
            text: "no device".to_owned(),
        }
    );
}

#[tokio::test]
async fn a_refused_membership_ends_the_join() {
    let fixture = account_in_lounge().await;
    Fault::RefusedMembership.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::MembershipRefused {
            server: "example.org".to_owned(),
            code: "M_FORBIDDEN".to_owned(),
            text: "no power".to_owned(),
        }
    );
    assert!(fixture.device.media.connections()[0].disconnected);
}

#[tokio::test]
async fn each_failed_join_leaves_no_membership_and_no_connection() {
    for (fault, connections_made, memberships_sent) in [
        (Fault::NoBackend, 0, 0),
        (Fault::RefusedToken, 0, 0),
        (Fault::UnreachableBackend, 0, 0),
        (Fault::NoAudioOutput, 0, 0),
        // The refused membership, and the leave that follows it.
        (Fault::RefusedMembership, 1, 2),
    ] {
        let fixture = account_in_lounge().await;
        fault.cause(&fixture);
        let error = fixture.fail_to_join_lounge().await;
        // Resolves once the homeserver has answered the failed join's leave.
        fixture.calls().leave().await;

        let connections = fixture.device.media.connections();
        assert_eq!(connections.len(), connections_made, "{fault:?}");
        assert!(connections.iter().all(|made| made.disconnected), "{fault:?}");
        let memberships = fixture.memberships();
        assert_eq!(memberships.len(), memberships_sent, "{fault:?}");
        assert!(memberships.last().is_none_or(|last| *last == json!({})), "{fault:?}");
        assert_eq!(
            fixture.call_homeserver.delay_cancels(),
            fixture.call_homeserver.delayed_leaves_scheduled(),
            "{fault:?}"
        );
        // Leaving a call that has ended keeps why it did.
        let ended = CallStatus::Ended {
            room: lounge(),
            error,
            during: CallStage::Joining,
        };
        assert_eq!(
            next(&mut fixture.calls().status().unwrap()).await,
            Some(ended),
            "{fault:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_join_can_be_joined_again() {
    let fixture = account_in_lounge().await;
    let refused = membership().respond_with(matrix_error(403, "M_FORBIDDEN", "no"));
    fixture.answer(refused.up_to_n_times(1)).await;
    fixture.fail_to_join_lounge().await;

    fixture.calls().join(&lounge());

    let mut statuses = fixture.calls().status().unwrap();
    // The failed join's error is gone at once.
    let joining = next(&mut statuses).await.unwrap();
    assert_eq!(connection(&joining), Some(CallConnection::Joining));
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
    let connections = fixture.device.media.connections();
    assert_eq!(connections.len(), 2);
    assert!(connections[0].disconnected);
    assert!(!connections[1].disconnected);
}

#[tokio::test]
async fn a_persons_key_reaches_the_backend_under_their_identity() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;

    fixture.to_device.send(key_of(&myra(), LOUNGE, 0));

    let expected = [("@myra:example.org:MYRA".to_owned(), 0, KEY.to_vec())];
    wait_until(async || {
        fixture
            .connection_to(&theirs)
            .is_some_and(|connection| connection.keys == expected)
    })
    .await;
    // A connection that drops keeps the keys it was given.
    fixture.emit(&theirs, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    assert_eq!(fixture.connected_to(&theirs).await.keys, expected);
}

#[tokio::test]
async fn a_key_that_comes_before_the_connection_is_kept() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    fixture.device.media.wait_for_connect().await;

    fixture.to_device.send(key_of(&myra(), LOUNGE, 0));
    fixture.wait_for_to_device().await;
    fixture.device.media.release_connects();

    fixture.wait_for_key_on(&theirs).await;
    let expected = [("@myra:example.org:MYRA".to_owned(), 0, KEY.to_vec())];
    assert_eq!(fixture.connected_to(&theirs).await.keys, expected);
}

#[tokio::test]
async fn a_key_for_another_room_or_from_outside_the_call_never_reaches_the_engine() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;

    fixture.to_device.send(key_of(&myra(), STAGE, 0));
    fixture.to_device.send(key_of(&carol(), LOUNGE, 1));
    // Keys are read in order, so the others were read before this one.
    fixture.to_device.send(key_of(&myra(), LOUNGE, 2));

    fixture.wait_for_key_on(&theirs).await;
    let expected = [("@myra:example.org:MYRA".to_owned(), 2, KEY.to_vec())];
    assert_eq!(fixture.connected_to(&theirs).await.keys, expected);
}

#[tokio::test]
async fn a_key_that_doesnt_read_leaves_the_next_one_be() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;

    fixture.to_device.send(SyncedToDevice::empty_call_key(myra().user));
    fixture.to_device.send(key_of(&myra(), LOUNGE, 0));

    fixture.wait_for_key_on(&theirs).await;
    let expected = [("@myra:example.org:MYRA".to_owned(), 0, KEY.to_vec())];
    assert_eq!(fixture.connection_to(&theirs).unwrap().keys, expected);
}

#[tokio::test]
async fn a_key_that_comes_before_its_senders_membership_is_kept() {
    let theirs = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;
    fixture
        .mount_members(&["@myra:example.org", "@carol:example.org"])
        .await;
    fixture.to_device.send(key_of(&carol(), LOUNGE, 0));
    fixture.to_device.send(key_of(&myra(), LOUNGE, 0));
    fixture.wait_for_key_on(&theirs).await;

    fixture.sync.set(&[room.in_call_on(&theirs.url(), &[carol()])], 1);

    let of_carol = ("@carol:example.org:CAROL".to_owned(), 0, KEY.to_vec());
    wait_until(async || fixture.connected_to(&theirs).await.keys.contains(&of_carol)).await;
}

#[tokio::test]
async fn a_key_sent_in_the_clear_to_an_encrypted_call_is_dropped() {
    let theirs = start_token_service().await;
    let room = lounge_room().encrypted().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;

    fixture.to_device.send(key_of(&myra(), LOUNGE, 0));
    fixture.wait_for_to_device().await;

    // Reconnecting comes after the key would have been handed over.
    fixture.emit(&theirs, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    assert_eq!(fixture.connected_to(&theirs).await.keys, []);
}

#[tokio::test]
async fn a_dropped_connection_reconnects() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;

    fixture.emit(&fixture.tokens, MediaEvent::Reconnected);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Connected).await;
    assert_eq!(fixture.device.media.connections().len(), 1);
}

#[tokio::test]
async fn the_call_is_back_once_every_connection_is() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room).await;
    fixture.join_lounge().await;
    wait_until(async || fixture.device.media.connections().len() == 3).await;
    let mut statuses = fixture.calls().status().unwrap();
    fixture.emit(&second, MediaEvent::Reconnecting);
    wait_for_connection(&mut statuses, CallConnection::Reconnecting).await;
    // The first connection's events are read before the second's.
    fixture.emit(&first, MediaEvent::Reconnecting);

    fixture.emit(&second, MediaEvent::Reconnected);

    let _elapsed = timeout(Duration::from_millis(100), statuses.next()).await.unwrap_err();
    fixture.emit(&first, MediaEvent::Reconnected);
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
}

#[tokio::test]
async fn a_connection_that_gives_up_ends_the_call() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    fixture.emit(&fixture.tokens, MediaEvent::Ended(MediaEnd::Unreachable));

    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    assert_eq!(fixture.wait_for_end().await, unreachable);
    assert!(fixture.device.media.connections()[0].disconnected);
    // Resolves once the homeserver has answered the ended call's leave.
    fixture.calls().leave().await;
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert_eq!(fixture.call_homeserver.delay_cancels(), 1);
}

#[tokio::test]
async fn a_connection_that_ends_without_a_word_was_lost() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    fixture.device.media.cut_events_from(&fixture.tokens.sfu_host());

    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    assert_eq!(fixture.wait_for_end().await, unreachable);
}

#[tokio::test]
async fn an_end_by_the_backend_names_it() {
    let fixture = account_in_lounge().await;
    let host = || fixture.tokens.sfu_host();
    let agent_error = || "AgentError".to_owned();
    for (end, error) in [
        (MediaEnd::Removed, CallError::Removed { host: host() }),
        (MediaEnd::Closed, CallError::CallClosed { host: host() }),
        (MediaEnd::JoinedElsewhere, CallError::JoinedElsewhere { host: host() }),
        (
            MediaEnd::Other { message: agent_error() },
            CallError::BackendFailed {
                host: host(),
                text: agent_error(),
            },
        ),
    ] {
        fixture.join_lounge().await;
        fixture.emit(&fixture.tokens, MediaEvent::Ended(end));

        assert_eq!(fixture.wait_for_end().await, error);
        assert!(fixture.device.media.connections().iter().all(|made| made.disconnected));
        fixture.calls().leave().await;
        assert_eq!(fixture.memberships().last(), Some(&json!({})));
    }
}

#[tokio::test]
async fn a_person_on_another_backend_gets_a_connection_and_loses_it() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room().in_call_on(&first.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;

    let joined = room.in_call_on(&second.url(), &[carol()]);
    fixture.sync.set(from_ref(&joined), 1);
    wait_until(async || fixture.connection_to(&second).is_some()).await;
    assert_eq!(fixture.device.media.connections().len(), 3);

    fixture.sync.set(&[joined.left_call("@carol:example.org", "CAROL")], 1);
    wait_until(async || fixture.connected_to(&second).await.disconnected).await;
    assert!(!fixture.connected_to(&first).await.disconnected);
    fixture.wait_for_unheard(&[]).await;
}

#[tokio::test]
async fn one_backend_failing_leaves_the_call_up() {
    let first = start_token_service().await;
    let refusing = start_token_service().await;
    refusing.refuse(403, "M_FORBIDDEN", "not here");
    let dark = start_token_service().await;
    let room = lounge_room().in_call_on(&first.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture
        .device
        .media
        .fail_connects_to(&dark.sfu_host(), MediaError::Unreachable);
    fixture.join_lounge().await;

    let refused = refused_by(&refusing);
    let unreachable = CallError::BackendUnreachable { host: dark.sfu_host() };
    let room = room.in_call_on(&refusing.url(), &[carol()]);
    fixture.sync.set(from_ref(&room), 1);
    fixture.wait_for_unheard(from_ref(&refused)).await;

    let room = room.in_call_on(&dark.url(), &[dave()]);
    fixture.sync.set(from_ref(&room), 1);
    fixture.wait_for_unheard(&[refused, unreachable.clone()]).await;
    // Dave's coming is no reason to try Carol's backend again.
    assert_eq!(refusing.requests().len(), 1);

    fixture.sync.set(&[room.left_call("@carol:example.org", "CAROL")], 1);
    fixture.wait_for_unheard(&[unreachable]).await;
    assert!(!fixture.connected_to(&first).await.disconnected);
}

#[tokio::test]
async fn one_backend_failing_at_join_leaves_the_call_up() {
    let first = start_token_service().await;
    let dark = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&dark.url(), &[myra()])
        .in_call_on(&first.url(), &[carol()]);
    let fixture = account_in(room).await;
    fixture
        .device
        .media
        .fail_connects_to(&dark.sfu_host(), MediaError::Unreachable);

    fixture.calls().join(&lounge());

    let unreachable = CallError::BackendUnreachable { host: dark.sfu_host() };
    fixture.wait_for_unheard(&[unreachable]).await;
    assert_eq!(fixture.memberships().len(), 1);
}

#[tokio::test]
async fn someone_whose_membership_names_no_backend_that_reads_is_unheard() {
    let first = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on("livekit.example.org/jwt", &[carol()])
        .in_call_on_nothing(&dave());
    let fixture = account_in(room.clone()).await;
    let without = CallError::PersonWithoutBackend {
        user: UserId::try_from(dave().user).unwrap(),
    };
    let invalid = CallError::PersonWithInvalidBackend {
        user: UserId::try_from(carol().user).unwrap(),
        url: "livekit.example.org/jwt".to_owned(),
    };

    fixture.join_lounge().await;

    fixture.wait_for_unheard(&[invalid, without.clone()]).await;
    fixture.sync.set(&[room.left_call("@carol:example.org", "CAROL")], 1);
    fixture.wait_for_unheard(&[without]).await;
}

#[tokio::test]
async fn a_failed_backend_is_tried_again_when_its_people_change() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    second.refuse(403, "M_FORBIDDEN", "not here");
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;
    fixture.wait_for_unheard(&[refused_by(&second)]).await;
    second.accept();

    fixture.sync.set(&[room.in_call_on(&second.url(), &[dave()])], 1);

    wait_until(async || fixture.connection_to(&second).is_some()).await;
    fixture.wait_for_unheard(&[]).await;
}

#[tokio::test]
async fn every_backend_failing_at_join_ends_the_call() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room).await;
    for service in [&fixture.tokens, &first, &second] {
        fixture
            .device
            .media
            .fail_connects_to(&service.sfu_host(), MediaError::Unreachable);
    }

    // The error is the own backend's.
    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    assert_eq!(fixture.fail_to_join_lounge().await, unreachable);
    fixture.calls().leave().await;
    assert_eq!(fixture.memberships(), NONE);
    assert_eq!(fixture.call_homeserver.delayed_leaves_scheduled(), 0);
}

#[tokio::test]
async fn joining_a_second_call_leaves_the_first() {
    let fixture = account_in_rooms(&[lounge_room(), SyncedRoom::voice(STAGE, "Stage")]).await;
    fixture.join_lounge().await;
    let never = ResponseTemplate::new(200).set_delay(Duration::from_secs(60));
    fixture.answer(leave().respond_with(never).up_to_n_times(1)).await;

    fixture.calls().join(&RoomId::try_from(STAGE).unwrap());

    // The first call's leave is never answered, and holds nothing up.
    let mut statuses = fixture.calls().status().unwrap();
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
    let status = next(&mut fixture.calls().status().unwrap()).await.unwrap();
    assert!(matches!(status, CallStatus::Active(call) if call.room.as_str() == STAGE));
    // The first call's media closes as the second call connects.
    wait_until(async || fixture.device.media.connections()[0].disconnected).await;
    let connections = fixture.device.media.connections();
    assert_eq!(connections.len(), 2);
    assert!(!connections[1].disconnected);
    assert_eq!(fixture.call_homeserver.memberships_sent(STAGE).len(), 1);
}

#[tokio::test]
async fn joining_a_second_call_takes_the_first_membership_back() {
    let fixture = account_in_rooms(&[lounge_room(), SyncedRoom::voice(STAGE, "Stage")]).await;
    fixture.join_lounge().await;

    fixture.calls().join(&RoomId::try_from(STAGE).unwrap());

    wait_until(async || fixture.memberships().last() == Some(&json!({}))).await;
    wait_until(async || fixture.call_homeserver.delay_cancels() == 1).await;
}

#[tokio::test]
async fn two_joins_in_a_row_end_in_the_second_only() {
    let fixture = account_in_rooms(&[lounge_room(), SyncedRoom::voice(STAGE, "Stage")]).await;
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    fixture.device.media.wait_for_connect().await;
    fixture.calls().join(&RoomId::try_from(STAGE).unwrap());
    fixture.device.media.release_connects();

    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Connected).await;

    let status = next(&mut fixture.calls().status().unwrap()).await.unwrap();
    assert!(matches!(status, CallStatus::Active(call) if call.room.as_str() == STAGE));
    assert_eq!(fixture.memberships(), NONE);
    assert_eq!(fixture.call_homeserver.memberships_sent(STAGE).len(), 1);
    let connections = fixture.device.media.connections();
    assert_eq!(connections.iter().filter(|made| !made.disconnected).count(), 1);
}

#[tokio::test]
async fn a_delayed_leave_the_homeserver_already_sent_holds_no_rejoin_up() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.call_homeserver.forget_delays();
    fixture.calls().leave().await;

    // Waiting for a leave that may still come would take 8 s.
    fixture.calls().join(&lounge());

    let mut statuses = fixture.calls().status().unwrap();
    let connected = wait_for_connection(&mut statuses, CallConnection::Connected);
    timeout(Duration::from_secs(2), connected).await.unwrap();
    assert_eq!(fixture.memberships().len(), 3);
}

#[tokio::test]
async fn a_delayed_leave_is_put_off_at_the_homeserver() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    let account = account(&fixture.core).unwrap();

    assert!(restart_delayed_leave(&account, &lounge(), "delay-1").await.unwrap());
    assert_eq!(fixture.call_homeserver.delay_restarts(), 1);

    fixture.call_homeserver.forget_delays();
    assert!(!restart_delayed_leave(&account, &lounge(), "delay-1").await.unwrap());
}

#[tokio::test]
async fn an_extended_membership_lasts_from_when_the_device_joined() {
    let own = CallDevice::joined_ago("@alice:example.org", "DEVICE1", 60_000);
    let fixture = account_in(lounge_room().in_call_on("https://livekit.example.org", &[own])).await;
    let account = account(&fixture.core).unwrap();

    extend_call_membership(&account, &lounge(), &fixture.tokens.url(), 2)
        .await
        .unwrap();

    let sent = &fixture.memberships()[0];
    assert_eq!(sent["created_ts"], json!(own.joined_ms));
    assert_eq!(sent["expires"], json!(28_800_000_u32));
    assert_eq!(sent["application"], json!("m.call"));
}

#[tokio::test]
async fn a_key_from_someone_who_isnt_in_the_room_is_dropped() {
    let theirs = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;
    let members = fixture.mount_members(&["@myra:example.org"]).await;
    fixture.to_device.send(key_of(&carol(), LOUNGE, 0));
    wait_until(async || members.answered() == 1).await;
    // The members' answer has long arrived by the end of these syncs.
    for _ in 0_u8..3 {
        fixture.wait_for_to_device().await;
    }

    fixture.sync.set(&[room.in_call_on(&second.url(), &[carol()])], 1);

    wait_until(async || fixture.connection_to(&second).is_some()).await;
    // Reconnecting comes after a waiting key would have been handed over.
    fixture.emit(&second, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    assert_eq!(fixture.connected_to(&theirs).await.keys, []);
    assert_eq!(fixture.connected_to(&second).await.keys, []);
}

#[tokio::test]
async fn a_key_outlasts_its_device_leaving_the_call() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let alone = lounge_room().in_call_on(&first.url(), &[myra()]);
    let both = alone.clone().in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(both.clone()).await;
    fixture.join_lounge().await;
    fixture.to_device.send(key_of(&carol(), LOUNGE, 0));
    fixture.wait_for_key_on(&second).await;
    fixture.sync.set(&[alone.left_call("@carol:example.org", "CAROL")], 1);
    wait_until(async || fixture.connected_to(&second).await.disconnected).await;

    fixture.sync.set(&[both], 1);

    // The connection they are on now is a new one.
    wait_until(async || !fixture.connected_to(&second).await.disconnected).await;
    let expected = [("@carol:example.org:CAROL".to_owned(), 0, KEY.to_vec())];
    wait_until(async || fixture.connected_to(&second).await.keys == expected).await;
}

#[tokio::test]
async fn an_own_backend_that_fails_once_everyone_left_leaves_nobody_unheard() {
    let theirs = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.tokens.refuse(403, "M_FORBIDDEN", "not here");
    fixture.join_lounge().await;
    // The own backend's refusal comes after the call is connected.
    fixture
        .wait_for_unsent(&[NotHeard::Backend(refused_by(&fixture.tokens))])
        .await;
    let mut statuses = fixture.calls().status().unwrap();
    let connected = next(&mut statuses).await;

    fixture.sync.set(&[room.left_call("@myra:example.org", "MYRA")], 1);
    wait_until(async || fixture.tokens.requests().len() == 1).await;

    let _elapsed = timeout(Duration::from_millis(200), statuses.next()).await.unwrap_err();
    assert_eq!(next(&mut fixture.calls().status().unwrap()).await, connected);
}

#[tokio::test]
async fn a_rate_limited_membership_is_not_a_refused_one() {
    let fixture = account_in_lounge().await;
    let account = account(&fixture.core).unwrap();
    let extend = async || extend_call_membership(&account, &lounge(), &fixture.tokens.url(), 2).await;
    // The SDK's short retry asks three times.
    fixture
        .answer(membership().respond_with(busy("too fast")).up_to_n_times(3))
        .await;

    assert_eq!(extend().await, Err(too_busy("too fast")));

    fixture
        .call_homeserver
        .refuse_membership("M_FORBIDDEN", "not in the room");
    let refused = CallError::MembershipRefused {
        server: "example.org".to_owned(),
        code: "M_FORBIDDEN".to_owned(),
        text: "not in the room".to_owned(),
    };
    assert_eq!(extend().await, Err(refused));
}

#[tokio::test]
async fn a_call_is_connected_while_another_backend_is_still_tried() {
    let first = start_token_service().await;
    let slow = MockServer::start().await;
    let (held, refusal) = HeldResponse::new(matrix_error(403, "M_FORBIDDEN", "not here"));
    Mock::given(method("POST")).respond_with(refusal).mount(&slow).await;
    let room = lounge_room()
        .in_call_on(&slow.uri(), &[myra()])
        .in_call_on(&first.url(), &[carol()]);
    let fixture = account_in(room).await;

    fixture.join_lounge().await;

    let status = next(&mut fixture.calls().status().unwrap()).await.unwrap();
    assert!(matches!(status, CallStatus::Active(call) if call.unheard.is_empty()));
    // The own backend's and the first's.
    wait_until(async || fixture.device.media.connections().len() == 2).await;
    fixture.to_device.send(key_of(&carol(), LOUNGE, 0));
    fixture.wait_for_key_on(&first).await;
    held.release();
    let refused = CallError::TokenRefused {
        service: slow.address().to_string(),
        code: "M_FORBIDDEN".to_owned(),
        text: "not here".to_owned(),
    };
    fixture.wait_for_unheard(&[refused]).await;
}

#[tokio::test]
async fn leaving_while_a_backend_still_connects_leaves_nothing_connected() {
    let first = start_token_service().await;
    let slow = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&slow.url(), &[carol()]);
    let fixture = account_in(room).await;
    fixture.device.media.hold_connects_to(&slow.sfu_host());
    fixture.join_lounge().await;
    wait_until(async || slow.requests().len() == 1).await;
    // The own backend and the first are connected; the slow one is held.
    wait_until(async || fixture.device.media.connections().len() == 2).await;

    fixture.calls().leave().await;
    fixture.device.media.release_connects();

    // The own backend's and the first's; the slow one's was given up on.
    let connections = fixture.device.media.connections();
    assert_eq!(connections.len(), 2);
    assert!(connections.iter().all(|made| made.disconnected));
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
}

#[tokio::test]
async fn a_held_key_outlasts_a_member_list_that_cant_be_read() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let alone = lounge_room().in_call_on(&first.url(), &[myra()]);
    let both = alone.clone().in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(both.clone()).await;
    let members = fixture.mount_members(&[]).await;
    members.refuse();
    fixture.join_lounge().await;
    fixture.to_device.send(key_of(&carol(), LOUNGE, 0));
    fixture.wait_for_key_on(&second).await;
    fixture.sync.set(&[alone.left_call("@carol:example.org", "CAROL")], 1);
    wait_until(async || fixture.connected_to(&second).await.disconnected).await;
    let unproven = SyncedToDevice::call_key("@carol:example.org", "CAROL", LOUNGE, 0, &[9]);
    fixture.to_device.send(unproven);
    wait_until(async || members.answered() == 1).await;
    // The refusal has long arrived by the end of these syncs.
    for _ in 0_u8..3 {
        fixture.wait_for_to_device().await;
    }

    fixture.sync.set(&[both], 1);

    wait_until(async || !fixture.connected_to(&second).await.disconnected).await;
    let expected = [("@carol:example.org:CAROL".to_owned(), 0, KEY.to_vec())];
    wait_until(async || fixture.connected_to(&second).await.keys == expected).await;
}

#[tokio::test]
async fn leaving_the_room_ends_its_call() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    // As for an account that was kicked.
    fixture
        .call_homeserver
        .refuse_membership("M_FORBIDDEN", "not in the room");

    fixture.sync.set(&[lounge_room().left()], 1);

    assert_eq!(fixture.wait_for_end().await, CallError::LeftRoom);
    assert!(fixture.device.media.connections()[0].disconnected);
    // Resolves once the homeserver has refused the ended call's leave.
    fixture.calls().leave().await;
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
}

#[tokio::test]
async fn leaving_waits_for_no_media_connection_to_close() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.device.media.hang_disconnects_from(&fixture.tokens.sfu_host());

    timeout(Duration::from_secs(5), fixture.calls().leave()).await.unwrap();

    assert!(fixture.device.media.connections()[0].disconnected);
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert_eq!(fixture.call_homeserver.delay_cancels(), 1);
    // Nor does joining the room again.
    fixture.join_lounge().await;
    assert_eq!(fixture.device.media.connections().len(), 2);
}

#[tokio::test]
async fn a_connection_that_ends_is_reported_while_another_still_closes() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room).await;
    fixture.join_lounge().await;
    wait_until(async || fixture.device.media.connections().len() == 3).await;
    fixture.device.media.hang_disconnects_from(&second.sfu_host());

    fixture.emit(&first, MediaEvent::Ended(MediaEnd::Removed));

    let removed = CallError::Removed { host: first.sfu_host() };
    assert_eq!(fixture.wait_for_end().await, removed);
    // Resolves once the homeserver has answered the ended call's leave.
    timeout(Duration::from_secs(5), fixture.calls().leave()).await.unwrap();
    assert!(fixture.device.media.connections().iter().all(|made| made.disconnected));
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
}

#[tokio::test]
async fn signing_out_waits_for_no_media_connection_to_close() {
    let fixture = account_in_lounge().await;
    fixture.homeserver.mount_logout(empty_ok(), 1).await;
    fixture.join_lounge().await;
    fixture.device.media.hang_disconnects_from(&fixture.tokens.sfu_host());
    let mut statuses = fixture.calls().status().unwrap();

    let account = account(&fixture.core).unwrap();
    timeout(Duration::from_secs(5), account.sign_out()).await.unwrap();

    while next(&mut statuses).await.is_some() {}
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
}

#[tokio::test]
async fn someone_who_joins_a_failed_backend_is_unheard_once_it_fails_for_them() {
    let theirs = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.tokens.refuse(403, "M_FORBIDDEN", "not here");
    fixture.join_lounge().await;
    // The own backend's refusal comes after the call is connected.
    fixture
        .wait_for_unsent(&[NotHeard::Backend(refused_by(&fixture.tokens))])
        .await;
    let connected = next(&mut fixture.calls().status().unwrap()).await;
    let alone = room.left_call("@myra:example.org", "MYRA");
    fixture.sync.set(from_ref(&alone), 1);
    wait_until(async || fixture.tokens.requests().len() == 1).await;
    // The refusal has long arrived by the end of these syncs.
    for _ in 0_u8..3 {
        fixture.wait_for_to_device().await;
    }
    fixture.tokens.accept();
    fixture.device.media.hold_connects();

    fixture
        .sync
        .set(&[alone.in_call_on(&fixture.tokens.url(), &[carol()])], 1);
    wait_until(async || fixture.tokens.requests().len() == 2).await;

    assert_eq!(next(&mut fixture.calls().status().unwrap()).await, connected);
    fixture
        .device
        .media
        .fail_connects_to(&fixture.tokens.sfu_host(), MediaError::Unreachable);
    fixture.device.media.release_connects();
    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    fixture.wait_for_unheard(&[unreachable]).await;
}

#[tokio::test]
async fn a_backend_tried_again_stays_unheard_while_someone_it_failed_for_is_on_it() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    second.refuse(403, "M_FORBIDDEN", "not here");
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room.clone()).await;
    fixture.join_lounge().await;
    let refused = refused_by(&second);
    fixture.wait_for_unheard(from_ref(&refused)).await;
    second.accept();
    fixture.device.media.hold_connects_to(&second.sfu_host());

    let room = room.in_call_on(&second.url(), &[dave()]);
    fixture.sync.set(from_ref(&room), 1);
    wait_until(async || second.requests().len() == 2).await;
    fixture.wait_for_unheard(&[refused]).await;

    // Dave came after the failure, which says nothing of him.
    fixture.sync.set(&[room.left_call("@carol:example.org", "CAROL")], 1);
    fixture.wait_for_unheard(&[]).await;
    assert_eq!(second.requests().len(), 2);
}

#[tokio::test]
async fn a_call_that_ends_while_reconnecting_had_been_joined() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;

    fixture.emit(&fixture.tokens, MediaEvent::Ended(MediaEnd::Unreachable));

    // The end says that the call had been joined, as `wait_for_end` checks.
    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    assert_eq!(fixture.wait_for_end().await, unreachable);
}

#[tokio::test]
async fn leaving_the_room_while_joining_ends_the_join() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    fixture.device.media.wait_for_connect().await;

    fixture.sync.set(&[lounge_room().left()], 1);

    let mut statuses = fixture.calls().status().unwrap();
    let ended = loop {
        let status = next(&mut statuses).await.unwrap();
        if connection(&status).is_none() {
            break status;
        }
    };
    assert_eq!(
        ended,
        CallStatus::Ended {
            room: lounge(),
            error: CallError::LeftRoom,
            during: CallStage::Joining,
        }
    );
}

/// The call settings `calls` has now.
async fn settings_of(calls: &Calls) -> CallSettings {
    timeout(Duration::from_secs(5), calls.settings().unwrap().next())
        .await
        .unwrap()
        .unwrap()
}

/// The device the machine calls `name`.
fn device_named(name: &str) -> DeviceChoice {
    DeviceChoice::Device(DeviceName::from(name))
}

/// Carol's user id.
fn carol_id() -> UserId {
    UserId::try_from("@carol:example.org").unwrap()
}

/// Sets every audio setting of `calls` to what [`changed_settings`] has.
fn change_every_setting(calls: &Calls) {
    calls.set_muted(true);
    calls.set_microphone_volume(Volume::try_from(40).unwrap());
    calls.set_playback_volume(Volume::try_from(70).unwrap());
    calls.set_volume_of(&carol_id(), PersonVolume::try_from(150).unwrap());
    calls.choose_input(device_named("Yeti Nano"));
    calls.choose_output(device_named("Headphones"));
}

/// The settings after [`change_every_setting`], `muted` or not.
fn changed_settings(muted: bool) -> CallSettings {
    CallSettings {
        muted,
        microphone_volume: Volume::try_from(40).unwrap(),
        playback_volume: Volume::try_from(70).unwrap(),
        input: device_named("Yeti Nano"),
        output: device_named("Headphones"),
        camera: CameraChoice::SystemDefault,
        share: ShareQuality::default(),
        volumes: [(carol_id(), PersonVolume::try_from(150).unwrap())]
            .into_iter()
            .collect(),
    }
}

#[tokio::test]
async fn settings_changed_outside_a_call_are_reported() {
    let fixture = account_in_lounge().await;
    let calls = fixture.calls();
    assert_eq!(settings_of(&calls).await, CallSettings::default());

    change_every_setting(&calls);

    assert_eq!(settings_of(&calls).await, changed_settings(true));
}

#[tokio::test]
async fn a_person_set_back_to_as_sent_is_no_longer_listed() {
    let fixture = account_in_lounge().await;
    let calls = fixture.calls();
    calls.set_volume_of(&carol_id(), PersonVolume::try_from(150).unwrap());

    calls.set_volume_of(&carol_id(), PersonVolume::default());

    assert_eq!(settings_of(&calls).await.volumes, PersonVolumes::none());
}

#[tokio::test]
async fn the_settings_outlast_the_session_and_mute_doesnt() {
    let mut fixture = account_in_lounge().await;
    change_every_setting(&fixture.calls());
    let signed_in = account(&fixture.core).unwrap();
    wait_until(async || are_call_settings_kept(&signed_in).await).await;
    quit(fixture.core).await;
    // The app starts again with an engine that was told nothing.
    fixture.device.media = FakeMediaEngine::new();

    fixture.core = fixture.device.launch().await;

    assert_eq!(settings_of(&fixture.calls()).await, changed_settings(false));
    assert_eq!(fixture.device.media.microphone_volume(), Volume::try_from(40).unwrap());
    assert_eq!(
        fixture.device.media.chosen(),
        (device_named("Yeti Nano"), device_named("Headphones"))
    );
}

#[tokio::test]
async fn a_stored_value_that_cant_be_read_gives_the_defaults() {
    let past_its_top = json!({
        "microphone_volume": 101_u8,
        "playback_volume": 100_u8,
        "input": null,
        "output": null,
        "volumes": [],
    });
    for stored in [b"nonsense".to_vec(), past_its_top.to_string().into_bytes()] {
        let mut fixture = account_in_lounge().await;
        keep_call_settings(&account(&fixture.core).unwrap(), stored)
            .await
            .unwrap();
        quit(fixture.core).await;

        fixture.core = fixture.device.launch().await;
        wait_until_ready(&mut rooms(&fixture.core).sync().unwrap()).await;

        assert_eq!(settings_of(&fixture.calls()).await, CallSettings::default());
        fixture.join_lounge().await;
    }
}

#[tokio::test]
async fn a_volume_and_a_device_reach_the_engine_outside_a_call() {
    let fixture = account_in_lounge().await;
    let calls = fixture.calls();

    calls.set_microphone_volume(Volume::try_from(40).unwrap());
    calls.choose_input(device_named("Yeti Nano"));
    calls.choose_output(device_named("Headphones"));

    assert_eq!(fixture.device.media.microphone_volume(), Volume::try_from(40).unwrap());
    assert_eq!(
        fixture.device.media.chosen(),
        (device_named("Yeti Nano"), device_named("Headphones"))
    );
}

#[tokio::test]
async fn joining_publishes_the_microphone_on_the_own_backend() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;

    fixture.join_lounge().await;

    fixture.wait_for_published(&[false]).await;
    assert_eq!(fixture.connected_to(&theirs).await.published, [false; 0]);
    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn muting_reaches_the_connection() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;

    fixture.calls().set_muted(true);

    wait_until(async || fixture.own_connection().muted == Some(true)).await;
    fixture.calls().set_muted(false);
    wait_until(async || fixture.own_connection().muted == Some(false)).await;
}

#[tokio::test]
async fn mute_before_the_call_connects_publishes_muted() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());
    fixture.device.media.wait_for_connect().await;

    fixture.calls().set_muted(true);
    fixture.device.media.release_connects();

    // The microphone is never live for a moment.
    fixture.wait_for_published(&[true]).await;
}

#[tokio::test]
async fn a_second_call_is_joined_as_muted_as_the_first() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.calls().set_muted(true);
    fixture.calls().leave().await;

    fixture.join_lounge().await;

    fixture.wait_for_published(&[true]).await;
}

#[tokio::test]
async fn a_microphone_that_cant_be_sent_leaves_the_call_listening() {
    let busy = "the device is busy".to_owned();
    let refusals = [
        (MicrophoneError::Refused, NotHeard::MicrophoneRefused),
        (MicrophoneError::NoInputDevice, NotHeard::NoInputDevice),
        (
            MicrophoneError::InputNotOpened { message: busy.clone() },
            NotHeard::InputNotOpened { text: busy },
        ),
    ];
    for (refusal, unsent) in refusals {
        let fixture = account_in_lounge().await;
        fixture.device.media.refuse_microphone(refusal);

        fixture.join_lounge().await;

        let call = fixture.wait_for_unsent(&[unsent]).await;
        assert_eq!(call.unheard, []);
        assert_eq!(fixture.own_connection().published, [false; 0]);
    }
}

/// The headphones, which stopped playing.
fn stopped_headphones() -> PlaybackStopped {
    PlaybackStopped {
        output: Some(DeviceName::from("AirPods")),
        reason: "the system refused to start the stream (-10875)".to_owned(),
    }
}

#[tokio::test]
async fn playback_that_stopped_keeps_the_call_and_reaches_the_app() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;

    fixture.emit(&fixture.tokens, MediaEvent::PlaybackStopped(stopped_headphones()));

    let call = fixture.wait_for_playback(Some(&stopped_headphones())).await;
    assert_eq!(call.unsent, []);
    assert_eq!(call.unheard, []);
}

#[tokio::test]
async fn playback_that_resumes_clears_what_stopped() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    fixture.emit(&fixture.tokens, MediaEvent::PlaybackStopped(stopped_headphones()));
    fixture.wait_for_playback(Some(&stopped_headphones())).await;

    fixture.emit(&fixture.tokens, MediaEvent::PlaybackResumed);

    fixture.wait_for_playback(None).await;
}

#[tokio::test]
async fn the_own_backend_failing_leaves_the_others_heard() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture
        .device
        .media
        .fail_connects_to(&fixture.tokens.sfu_host(), MediaError::Unreachable);

    fixture.join_lounge().await;

    let unreachable = CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    };
    let call = fixture.wait_for_unsent(&[NotHeard::Backend(unreachable)]).await;
    // Nobody is on the own backend, so nobody goes unheard.
    assert_eq!(call.unheard, []);
    assert!(fixture.connection_to(&theirs).is_some());
}

#[tokio::test]
async fn the_own_backend_coming_up_later_publishes_the_microphone() {
    let theirs = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = account_in(room.clone()).await;
    fixture.tokens.refuse(403, "M_FORBIDDEN", "not here");
    fixture.join_lounge().await;
    fixture
        .wait_for_unsent(&[NotHeard::Backend(refused_by(&fixture.tokens))])
        .await;
    fixture.tokens.accept();

    // Dave joins on the own backend, which is tried again for him.
    fixture
        .sync
        .set(&[room.in_call_on(&fixture.tokens.url(), &[dave()])], 1);

    fixture.wait_for_published(&[false]).await;
    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn allowing_the_microphone_publishes_it() {
    let fixture = account_in_lounge().await;
    fixture.device.media.refuse_microphone(MicrophoneError::Refused);
    fixture.join_lounge().await;
    fixture.wait_for_unsent(&[NotHeard::MicrophoneRefused]).await;

    fixture.device.media.allow_microphone();
    fixture.calls().retry_microphone();

    fixture.wait_for_published(&[false]).await;
    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn choosing_an_input_publishes_again() {
    let fixture = account_in_lounge().await;
    fixture.device.media.refuse_microphone(MicrophoneError::NoInputDevice);
    fixture.join_lounge().await;
    fixture.wait_for_unsent(&[NotHeard::NoInputDevice]).await;

    fixture.device.media.allow_microphone();
    fixture.calls().choose_input(device_named("Yeti Nano"));

    fixture.wait_for_published(&[false]).await;
    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn a_track_the_backend_refused_is_not_published_again() {
    let fixture = account_in_lounge().await;
    fixture.device.media.refuse_microphone(MicrophoneError::NotTaken {
        message: "track refused".to_owned(),
    });
    fixture.join_lounge().await;
    let refused = NotHeard::MicrophoneNotSent {
        host: fixture.tokens.sfu_host(),
        text: "track refused".to_owned(),
    };
    fixture.wait_for_unsent(from_ref(&refused)).await;
    fixture.device.media.allow_microphone();

    fixture.calls().retry_microphone();
    fixture.calls().choose_input(device_named("Yeti Nano"));

    // The mute reaches the call after both, and nothing was published.
    fixture.calls().set_muted(true);
    wait_until(async || settings_of(&fixture.calls()).await.muted).await;
    fixture.wait_for_unsent(&[refused]).await;
    assert_eq!(fixture.own_connection().published, [false; 0]);
}

/// Myra's user id.
fn myra_id() -> UserId {
    UserId::try_from("@myra:example.org").unwrap()
}

/// What playback at `playback` percent plays someone set to `person`
/// percent at.
fn played(playback: u8, person: u8) -> PlayedVolume {
    Volume::try_from(playback)
        .unwrap()
        .played_with(PersonVolume::try_from(person).unwrap())
}

/// What `connection` plays `identity` at; `None` when it wasn't told.
fn volume_on(connection: &FakeConnection, identity: &str) -> Option<PlayedVolume> {
    connection
        .volumes
        .iter()
        .find(|(known, _)| known == identity)
        .map(|&(_, volume)| volume)
}

/// The voices `calls` has now.
async fn voices_of(calls: &Calls) -> Vec<Voice> {
    timeout(Duration::from_secs(5), calls.voices().unwrap().next())
        .await
        .unwrap()
        .unwrap()
}

/// How the device `identity` sounds on a connection.
fn reported(identity: &str, speaking: Option<u8>, muted: bool) -> MediaVoice {
    MediaVoice {
        identity: identity.to_owned(),
        speaking: speaking.map(|level| Level::try_from(level).unwrap()),
        muted,
    }
}

#[tokio::test]
async fn each_persons_volume_reaches_every_connection_that_carries_them() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let laptop = CallDevice::joined_ago("@myra:example.org", "LAPTOP", 30_000);
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra(), carol()])
        .in_call_on(&second.url(), &[laptop]);
    let fixture = account_in(room).await;
    fixture.join_lounge().await;
    wait_until(async || fixture.device.media.connections().len() == 3).await;

    fixture
        .calls()
        .set_volume_of(&myra_id(), PersonVolume::try_from(150).unwrap());

    wait_until(async || {
        let on_first = fixture.connected_to(&first).await;
        let on_second = fixture.connected_to(&second).await;
        volume_on(&on_first, "@myra:example.org:MYRA") == Some(played(100, 150))
            && volume_on(&on_second, "@myra:example.org:LAPTOP") == Some(played(100, 150))
    })
    .await;
    // Carol is played as she is sent.
    let on_first = fixture.connected_to(&first).await;
    assert_eq!(volume_on(&on_first, "@carol:example.org:CAROL"), Some(played(100, 100)));
}

#[tokio::test]
async fn playback_volume_reaches_everyone() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra(), carol()])).await;
    fixture
        .calls()
        .set_volume_of(&carol_id(), PersonVolume::try_from(200).unwrap());
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;

    fixture.calls().set_playback_volume(Volume::try_from(50).unwrap());

    wait_until(async || {
        let connection = fixture.connected_to(&theirs).await;
        volume_on(&connection, "@myra:example.org:MYRA") == Some(played(50, 100))
            && volume_on(&connection, "@carol:example.org:CAROL") == Some(played(50, 200))
    })
    .await;
}

#[tokio::test]
async fn someone_who_joins_later_is_played_at_their_volume() {
    let theirs = start_token_service().await;
    let fixture = account_in_lounge().await;
    fixture
        .calls()
        .set_volume_of(&myra_id(), PersonVolume::try_from(30).unwrap());
    fixture.join_lounge().await;

    fixture
        .sync
        .set(&[lounge_room().in_call_on(&theirs.url(), &[myra()])], 1);

    wait_until(async || {
        fixture
            .connection_to(&theirs)
            .is_some_and(|connection| volume_on(&connection, "@myra:example.org:MYRA") == Some(played(100, 30)))
    })
    .await;
}

#[tokio::test]
async fn voices_follow_the_engine() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    wait_until(async || fixture.connection_to(&theirs).is_some()).await;

    fixture.emit(
        &theirs,
        MediaEvent::Voices(vec![reported("@myra:example.org:MYRA", Some(40), false)]),
    );
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Voices(vec![reported("@alice:example.org:DEVICE1", None, true)]),
    );

    let expected = [
        Voice {
            user: UserId::try_from("@alice:example.org").unwrap(),
            speaking: None,
            muted: true,
        },
        Voice {
            user: myra_id(),
            speaking: Some(Level::try_from(40).unwrap()),
            muted: false,
        },
    ];
    wait_until(async || voices_of(&fixture.calls()).await == expected).await;
}

#[tokio::test]
async fn voices_are_empty_after_leaving() {
    let fixture = account_in_lounge().await;
    assert_eq!(voices_of(&fixture.calls()).await, []);
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Voices(vec![reported("@alice:example.org:DEVICE1", Some(20), false)]),
    );
    wait_until(async || !voices_of(&fixture.calls()).await.is_empty()).await;

    fixture.calls().leave().await;

    assert_eq!(voices_of(&fixture.calls()).await, []);
}

#[tokio::test]
async fn voices_are_empty_once_the_call_ended_by_itself() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Voices(vec![reported("@alice:example.org:DEVICE1", Some(20), false)]),
    );
    wait_until(async || !voices_of(&fixture.calls()).await.is_empty()).await;

    fixture.emit(&fixture.tokens, MediaEvent::Ended(MediaEnd::Removed));

    let removed = CallError::Removed {
        host: fixture.tokens.sfu_host(),
    };
    assert_eq!(fixture.wait_for_end().await, removed);
    wait_until(async || voices_of(&fixture.calls()).await.is_empty()).await;
}
