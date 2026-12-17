//! Sync starting with the session, and the state it reports.

use core::time::Duration;

use futures_util::FutureExt as _;

use loaf_core::core::AppState;
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::rooms::{Progress, Reachability, RequiredFeature, SyncState, SyncStates};
use loaf_core::session::RestoreError;
use loaf_core::test_support::{
    SyncedRoom, break_sync_setup, mount_sliding_sync, mount_sliding_sync_without_count, room_list_sync,
};
use serde_json::json;
use tokio::time::timeout;
use wiremock::ResponseTemplate;

use crate::support::{
    MockHomeserver, PASSPHRASE_KEY, SESSION_KEY, TestDevice, account, empty_ok, hold_room_list, is_signed_out,
    launch_signed_in, quit, restore_error, sliding_sync_requests, take_server_down, wait_until,
};

/// The server name of the account [`launch_signed_in`] signs in.
const SERVER: &str = "example.org";

/// Three rooms on alice's account.
fn three_rooms() -> [SyncedRoom; 3] {
    [
        SyncedRoom::room("!alpha:example.org", "Alpha"),
        SyncedRoom::room("!beta:example.org", "Beta"),
        SyncedRoom::room("!gamma:example.org", "Gamma"),
    ]
}

/// Ready, with the server answering.
const fn ready() -> SyncState {
    SyncState::Ready {
        reachable: Reachability::Reachable,
    }
}

/// Waits until `states` reports `wanted`, failing the test after five
/// seconds or if the states end first.
async fn wait_for_state(states: &mut SyncStates, wanted: &SyncState) {
    timeout(Duration::from_secs(5), async {
        loop {
            match states.next().await {
                Some(state) if state == *wanted => return,
                Some(_) => {}
                None => panic!("the sync states ended before {wanted:?}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the sync never reported {wanted:?}; last {:?}", states.get()));
}

#[tokio::test]
async fn the_first_sync_counts_up_to_ready() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let rooms = three_rooms();
    let first = hold_room_list(&homeserver, &rooms[..1], 3).await;
    let second = hold_room_list(&homeserver, &rooms, 3).await;
    mount_sliding_sync(&homeserver.mock, &rooms, 3).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let mut states = account(&core).unwrap().rooms().sync();

    assert_eq!(
        states.next().await,
        Some(SyncState::Gathering {
            progress: None,
            reachable: Reachability::Reachable,
        })
    );
    first.wait_for_request().await;
    first.release();
    wait_for_state(
        &mut states,
        &SyncState::Gathering {
            progress: Some(Progress {
                arrived: 1,
                expected: 3,
            }),
            reachable: Reachability::Reachable,
        },
    )
    .await;
    second.wait_for_request().await;
    second.release();
    wait_for_state(&mut states, &ready()).await;
}

#[tokio::test]
async fn a_later_start_is_ready_at_once() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
    let first_core = launch_signed_in(&homeserver, &device).await;
    wait_for_state(&mut account(&first_core).unwrap().rooms().sync(), &ready()).await;
    quit(first_core).await;

    // Point the stored session at a port nothing listens on.
    let mut stored = device.stored_session().await.unwrap();
    stored["homeserver"] = json!("http://127.0.0.1:1/");
    device.secrets.set(SESSION_KEY, &stored.to_string()).await.unwrap();

    let core = device.launch().await;
    let state = account(&core).unwrap().rooms().sync().get();
    assert!(matches!(state, SyncState::Ready { reachable: _ }), "{state:?}");
}

#[tokio::test]
async fn a_server_that_stops_answering_is_cant_reach_and_back() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let mut states = account(&core).unwrap().rooms().sync();
    wait_for_state(&mut states, &ready()).await;

    let outage = take_server_down(&homeserver).await;
    wait_for_state(
        &mut states,
        &SyncState::Ready {
            reachable: Reachability::CantReach {
                server: SERVER.to_owned(),
            },
        },
    )
    .await;
    drop(outage);
    wait_for_state(&mut states, &ready()).await;
}

#[tokio::test]
async fn a_server_without_sliding_sync_is_unsupported() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;

    wait_for_state(
        &mut account(&core).unwrap().rooms().sync(),
        &SyncState::Unsupported {
            server: SERVER.to_owned(),
            feature: RequiredFeature::SimplifiedSlidingSync,
        },
    )
    .await;
    assert_eq!(sliding_sync_requests(&homeserver).await, 0);
}

#[tokio::test]
async fn an_account_with_no_rooms_reaches_ready() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &[], 0).await;
    let core = launch_signed_in(&homeserver, &device).await;

    wait_for_state(&mut account(&core).unwrap().rooms().sync(), &ready()).await;
}

#[tokio::test]
async fn a_server_that_sends_no_count_reaches_ready() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync_without_count(&homeserver.mock, &three_rooms()).await;
    let core = launch_signed_in(&homeserver, &device).await;

    wait_for_state(&mut account(&core).unwrap().rooms().sync(), &ready()).await;
}

#[tokio::test]
async fn a_sync_that_errors_once_comes_back_ready() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    // A 400 with no Matrix body, which matrix-sdk doesn't retry.
    room_list_sync()
        .respond_with(ResponseTemplate::new(400))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
    let core = launch_signed_in(&homeserver, &device).await;

    // The error is answered first; dropping the server checks it was.
    wait_for_state(&mut account(&core).unwrap().rooms().sync(), &ready()).await;
}

#[tokio::test]
async fn signing_out_mid_sync_ends_it() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let rooms = three_rooms();
    let held = hold_room_list(&homeserver, &rooms, 3).await;
    mount_sliding_sync(&homeserver.mock, &rooms, 3).await;
    homeserver.mount_logout(empty_ok(), 1).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let alice = account(&core).unwrap();
    let mut states = alice.rooms().sync();
    held.wait_for_request().await;

    // The held answer holds the whole mock server, the logout included, so
    // it is let go once the sync has ended.
    let ((), ()) = tokio::join!(alice.sign_out(), async {
        timeout(Duration::from_secs(5), async { while states.next().await.is_some() {} })
            .await
            .unwrap();
        held.release();
    });
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn the_background_stops_sync_before_the_store_closes() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let rooms = three_rooms();
    mount_sliding_sync(&homeserver.mock, &rooms, 3).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let mut states = account(&core).unwrap().rooms().sync();
    wait_for_state(&mut states, &ready()).await;

    // The room list's next request is in flight when the app goes.
    let held = hold_room_list(&homeserver, &rooms, 3).await;
    held.wait_for_request().await;
    timeout(
        Duration::from_secs(10),
        core.session().set_app_state(AppState::Background),
    )
    .await
    .expect("going to the background waited for the request in flight");
    wait_until(async || !device.has_open_store()).await;
    // Stopping on purpose isn't losing the server.
    while let Some(Some(state)) = states.next().now_or_never() {
        assert_eq!(state, ready());
    }
    assert_eq!(states.get(), ready());
    held.release();

    let before = sliding_sync_requests(&homeserver).await;
    core.session().set_app_state(AppState::Foreground).await;
    wait_until(async || sliding_sync_requests(&homeserver).await > before).await;
    assert_eq!(states.get(), ready());
}

#[tokio::test]
async fn a_handle_from_an_ended_sign_in_says_so() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
    homeserver.mount_logout(empty_ok(), 1).await;
    let core = launch_signed_in(&homeserver, &device).await;
    let alice = account(&core).unwrap();
    alice.sign_out().await;

    assert_eq!(alice.rooms().sync().next().await, None);
}

#[tokio::test]
async fn a_store_that_wont_set_sync_up_keeps_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
    let core = launch_signed_in(&homeserver, &device).await;
    break_sync_setup(&account(&core).unwrap()).await.unwrap();
    quit(core).await;

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    let error = restore_error(&core).unwrap();
    assert_eq!(
        error,
        RestoreError::SyncSetup {
            message: "couldn't set up sync on the account's store: the store holds loaf.test.fail_sync_setup".into()
        }
    );
    assert!(error.keeps_local_data());
    assert!(device.secret(SESSION_KEY).await.is_some());
    assert!(device.secret(PASSPHRASE_KEY).await.is_some());
    assert!(device.store_dir().exists());
}

/// The longest a stop may take before it counts as hung: the core's own
/// bound on waiting for the sync to stop is 5 s.
const STOP_BOUND: Duration = Duration::from_secs(10);

#[tokio::test]
async fn going_to_the_background_just_after_sync_starts_returns() {
    for _ in 0_u32..20 {
        let homeserver = MockHomeserver::new().await;
        let device = TestDevice::new();
        mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
        let core = launch_signed_in(&homeserver, &device).await;
        timeout(STOP_BOUND, core.session().set_app_state(AppState::Background))
            .await
            .expect("going to the background hung");
        timeout(STOP_BOUND, core.session().set_app_state(AppState::Foreground))
            .await
            .expect("coming back hung");
        timeout(STOP_BOUND, core.session().set_app_state(AppState::Background))
            .await
            .expect("going to the background again hung");
    }
}

#[tokio::test]
async fn signing_out_just_after_sync_starts_returns() {
    for _ in 0_u32..20 {
        let homeserver = MockHomeserver::new().await;
        let device = TestDevice::new();
        mount_sliding_sync(&homeserver.mock, &three_rooms(), 3).await;
        homeserver.mount_logout(empty_ok(), 1).await;
        let core = launch_signed_in(&homeserver, &device).await;
        timeout(STOP_BOUND, account(&core).unwrap().sign_out())
            .await
            .expect("signing out hung");
        assert!(is_signed_out(&core));
    }
}
