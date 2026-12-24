//! Joining a voice channel's call and leaving it.

use alloc::sync::Arc;
use core::time::Duration;

use loaf_core::calls::{CallConnection, CallError, CallStatus, CallStatuses, Calls};
use loaf_core::core::Core;
use loaf_core::rooms::RoomId;
use loaf_core::test_support::{
    CallDevice, CallHomeserver, SyncedRoom, TokenService, mount_call_backend, mount_sliding_sync, start_token_service,
};
use serde_json::{Value, json};
use tokio::time::timeout;
use wiremock::http::Method;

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

    /// What the account sent into the lounge as its call membership.
    fn memberships(&self) -> Vec<Value> {
        self.call_homeserver.memberships_sent(LOUNGE)
    }
}

/// The lounge's room id.
fn lounge() -> RoomId {
    RoomId::try_from(LOUNGE).unwrap()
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
    assert!(fixture.device.media.connections().iter().all(|made| made.disconnected));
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
