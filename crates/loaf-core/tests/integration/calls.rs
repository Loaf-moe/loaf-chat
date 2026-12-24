//! Joining a voice channel's call and leaving it.

use alloc::sync::Arc;
use core::time::Duration;

use loaf_core::calls::{CallConnection, CallError, CallStatus, CallStatuses, Calls};
use loaf_core::core::Core;
use loaf_core::ports::media_engine::MediaError;
use loaf_core::rooms::RoomId;
use loaf_core::test_support::{
    CallDevice, CallHomeserver, HeldResponse, SyncedRoom, TokenService, mount_call_backend, mount_sliding_sync,
    start_token_service,
};
use serde_json::{Value, json};
use tokio::time::timeout;
use url::Url;
use wiremock::http::Method;
use wiremock::matchers::{body_json, body_partial_json, method, path_regex, query_param, query_param_is_missing};
use wiremock::{Mock, MockBuilder, ResponseTemplate};

use crate::lists::{rooms, wait_until_ready};
use crate::support::{MockHomeserver, TestDevice, account, empty_ok, launch_signed_in, wait_until};

/// The voice channel the tests join.
const LOUNGE: &str = "!v:x";

/// No request, or no membership.
const NONE: [Value; 0] = [];

/// An account in one room, on a homeserver with a call backend.
struct Fixture {
    homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What the homeserver was asked about calls.
    call_homeserver: CallHomeserver,
    /// The token service of the homeserver's own backend.
    tokens: TokenService,
}

/// Signs in to an account in `room` alone and waits for the first sync.
async fn account_in(room: SyncedRoom) -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let tokens = start_token_service().await;
    let call_homeserver = mount_call_backend(&homeserver.mock, &tokens.url()).await;
    mount_sliding_sync(&homeserver.mock, &[room], 1).await;
    let core = Box::pin(launch_signed_in(&homeserver, &device)).await;
    wait_until_ready(&rooms(&core).sync()).await;
    Fixture {
        homeserver,
        device,
        core,
        call_homeserver,
        tokens,
    }
}

/// Signs in to an account in the voice channel [`LOUNGE`].
async fn account_in_lounge() -> Fixture {
    account_in(SyncedRoom::voice(LOUNGE, "Lounge")).await
}

impl Fixture {
    /// The account's calls.
    fn calls(&self) -> Calls {
        rooms(&self.core).calls()
    }

    /// Joins the lounge's call and waits until it is connected.
    async fn join_lounge(&self) {
        self.calls().join(&lounge());
        wait_for_connection(&mut self.calls().status(), CallConnection::Connected).await;
    }

    /// Answers with `answer` ahead of the call homeserver's own answers.
    async fn answer(&self, answer: Mock) {
        answer.with_priority(1).mount(self.homeserver.mock.server()).await;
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
        let mut statuses = self.calls().status();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Ended { room, error } => {
                    assert_eq!(room, lounge());
                    return error;
                }
                CallStatus::Active(call) if call.connection == CallConnection::Connected => {
                    panic!("the call was joined")
                }
                CallStatus::None | CallStatus::Active(_) => {}
            }
        }
    }

    /// The token service's host, with its port.
    fn token_host(&self) -> String {
        self.tokens.url().trim_start_matches("http://").to_owned()
    }

    /// The host of the `LiveKit` server the token service names.
    fn sfu_host(&self) -> String {
        let url = Url::parse(&self.tokens.url()).unwrap();
        format!("sfu.{}.test", url.port().unwrap())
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
        let fail_connects = |error| fixture.device.media.fail_connects_to(&fixture.sfu_host(), error);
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

/// A refusal in Matrix's standard form.
fn refusal(status: u16, errcode: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "errcode": errcode, "error": "no" }))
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
            CallStatus::Ended { room: _, error } => panic!("the call ended: {error}"),
            CallStatus::None | CallStatus::Active(_) => {}
        }
    }
}

/// The connection of the call `status` is in; `None` when it is in none.
fn connection(status: &CallStatus) -> Option<CallConnection> {
    match status {
        CallStatus::Active(call) => Some(call.connection),
        CallStatus::None | CallStatus::Ended { room: _, error: _ } => None,
    }
}

#[tokio::test]
async fn joining_reports_joining_then_connected() {
    let fixture = account_in_lounge().await;
    let mut statuses = fixture.calls().status();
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
    assert!(!connections[0].encrypted);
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
    let mut statuses = fixture.calls().status();
    assert_eq!(next(&mut statuses).await, Some(CallStatus::None));
    fixture.device.media.hold_connects();
    fixture.calls().join(&lounge());

    let Some(CallStatus::Active(call)) = next(&mut statuses).await else {
        panic!("no call is being joined");
    };
    assert!(call.encrypted);
    fixture.device.media.release_connects();
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
    assert!(fixture.device.media.connections()[0].encrypted);
}

#[tokio::test]
async fn leaving_disconnects_and_takes_the_membership_back() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    let left = fixture.calls().leave();
    // The status doesn't wait for the homeserver.
    assert_eq!(next(&mut fixture.calls().status()).await, Some(CallStatus::None));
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

    assert_eq!(next(&mut fixture.calls().status()).await, Some(CallStatus::None));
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
    let mut statuses = fixture.calls().status();
    let before = next(&mut statuses).await;

    fixture.calls().join(&lounge());

    // Leaving and joining again would have reported joining at once.
    assert_eq!(next(&mut fixture.calls().status()).await, before);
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
        next(&mut fixture.calls().status()).await,
        Some(CallStatus::Ended {
            room: lounge(),
            error: CallError::NotAVoiceChannel,
        })
    );
}

#[tokio::test]
async fn a_membership_this_device_left_behind_is_replaced() {
    let old = start_token_service().await;
    let left_behind = CallDevice::joined_ago("@alice:example.org", "DEVICE1", 60_000);
    let fixture = account_in(SyncedRoom::voice(LOUNGE, "Lounge").in_call_on(&old.url(), &[left_behind])).await;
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
async fn another_persons_backend_is_the_one_connected_to() {
    let theirs = start_token_service().await;
    let myra = CallDevice::joined_ago("@myra:example.org", "MYRA", 60_000);
    let fixture = account_in(SyncedRoom::voice(LOUNGE, "Lounge").in_call_on(&theirs.url(), &[myra])).await;
    fixture.join_lounge().await;

    assert_eq!(theirs.requests().len(), 1);
    assert_eq!(fixture.tokens.requests(), NONE);
    // The membership still names the account's own homeserver's backend.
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
    let calls = fixture.calls();
    let mut statuses = calls.status();

    account(&fixture.core).unwrap().sign_out().await;

    while next(&mut statuses).await.is_some() {}
    assert_eq!(fixture.memberships().last(), Some(&json!({})));
    assert!(fixture.device.media.connections()[0].disconnected);
    calls.join(&lounge());
    assert_eq!(next(&mut calls.status()).await, None);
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
        .answer(delay_cancel().respond_with(refusal(403, "M_FORBIDDEN")))
        .await;
    fixture.join_lounge().await;
    // Leaving doesn't wait the delay out.
    timeout(Duration::from_secs(5), fixture.calls().leave()).await.unwrap();

    fixture.calls().join(&lounge());

    // The delayed leave has most of its 8 s to go. A join that didn't wait
    // for it would connect in milliseconds.
    let mut statuses = fixture.calls().status();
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
        let failure = request.respond_with(ResponseTemplate::new(500)).up_to_n_times(1);
        fixture.answer(failure).await;
    }

    fixture.join_lounge().await;

    assert_eq!(fixture.requests_to("/openid/").await, 2);
    assert_eq!(fixture.memberships().len(), 1);
}

#[tokio::test]
async fn a_homeserver_that_refuses_the_delayed_leave_is_joined_without_it() {
    let no_delay_id = ResponseTemplate::new(200).set_body_json(json!({ "event_id": "$sent-at-once" }));
    for answer in [
        refusal(400, "M_UNKNOWN"),
        ResponseTemplate::new(404),
        refusal(403, "M_FORBIDDEN"),
        no_delay_id,
    ] {
        let fixture = account_in_lounge().await;
        fixture.answer(delayed_leave().respond_with(answer)).await;

        fixture.join_lounge().await;

        assert_eq!(fixture.memberships().len(), 1);
    }
}

#[tokio::test]
async fn a_delayed_leave_with_no_usable_answer_ends_the_join() {
    let unreachable = CallError::HomeserverUnreachable {
        server: "example.org".to_owned(),
    };
    let other = |code: &str| CallError::Other {
        code: code.to_owned(),
        text: "no".to_owned(),
    };
    for (answer, error) in [
        (ResponseTemplate::new(502), unreachable),
        (refusal(500, "M_UNKNOWN"), other("M_UNKNOWN")),
        (refusal(429, "M_LIMIT_EXCEEDED"), other("M_LIMIT_EXCEEDED")),
    ] {
        let fixture = account_in_lounge().await;
        fixture.answer(delayed_leave().respond_with(answer)).await;

        assert_eq!(fixture.fail_to_join_lounge().await, error);

        assert_eq!(fixture.requests_to("call.member").await, 3);
        assert_eq!(fixture.memberships(), NONE);
        assert!(fixture.device.media.connections()[0].disconnected);
    }
}

#[tokio::test]
async fn a_failed_join_ends_before_its_leave_is_answered() {
    let fixture = account_in_lounge().await;
    fixture
        .answer(membership().respond_with(refusal(403, "M_FORBIDDEN")))
        .await;
    let never = ResponseTemplate::new(200).set_delay(Duration::from_secs(60));
    fixture.answer(leave().respond_with(never)).await;

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::MembershipRefused {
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
        .answer(transports.respond_with(refusal(404, "M_UNRECOGNIZED")))
        .await;

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::NoBackend {
            server: "example.org".to_owned(),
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
            service: fixture.token_host(),
            code: "M_FORBIDDEN".to_owned(),
            text: "not in room".to_owned(),
        }
    );
    // A refusal is an answer: it isn't asked for again.
    assert_eq!(fixture.tokens.requests().len(), 1);
}

#[tokio::test]
async fn a_token_service_that_comes_back_is_joined_on() {
    let fixture = account_in_lounge().await;
    fixture.tokens.go_dark();
    fixture.calls().join(&lounge());
    wait_until(async || fixture.tokens.tries().await == 1).await;
    let status = next(&mut fixture.calls().status()).await.unwrap();
    assert_eq!(connection(&status), Some(CallConnection::Joining));

    fixture.tokens.come_back();

    wait_for_connection(&mut fixture.calls().status(), CallConnection::Connected).await;
    assert_eq!(fixture.tokens.requests().len(), 1);
}

#[tokio::test]
async fn a_backend_that_cant_be_reached_ends_the_join() {
    let fixture = account_in_lounge().await;
    Fault::UnreachableBackend.cause(&fixture);

    assert_eq!(
        fixture.fail_to_join_lounge().await,
        CallError::BackendUnreachable {
            host: fixture.sfu_host(),
        }
    );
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
        let ended = CallStatus::Ended { room: lounge(), error };
        assert_eq!(next(&mut fixture.calls().status()).await, Some(ended), "{fault:?}");
    }
}

#[tokio::test]
async fn a_failed_join_can_be_joined_again() {
    let fixture = account_in_lounge().await;
    let refused = membership().respond_with(refusal(403, "M_FORBIDDEN"));
    fixture.answer(refused.up_to_n_times(1)).await;
    fixture.fail_to_join_lounge().await;

    fixture.calls().join(&lounge());

    let mut statuses = fixture.calls().status();
    // The failed join's error is gone at once.
    let joining = next(&mut statuses).await.unwrap();
    assert_eq!(connection(&joining), Some(CallConnection::Joining));
    wait_for_connection(&mut statuses, CallConnection::Connected).await;
    let connections = fixture.device.media.connections();
    assert_eq!(connections.len(), 2);
    assert!(connections[0].disconnected);
    assert!(!connections[1].disconnected);
}
