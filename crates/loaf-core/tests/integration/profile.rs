//! The account's own profile: asked of the server as sync runs, and kept
//! with the store so an offline start has it at once.

use alloc::sync::Arc;
use core::time::Duration;

use loaf_core::core::Core;
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::rooms::{Reachability, SyncState, SyncStates};
use loaf_core::session::{Profile, Profiles};
use loaf_core::test_support::{RoomListAnswer, SyncedRoom, mount_sliding_sync, refuse_kept_values};
use serde_json::json;
use tokio::time::timeout;

use crate::support::{
    DisplayNameAnswer, MockHomeserver, SESSION_KEY, TestDevice, account, launch_signed_in, quit, take_server_down,
    wait_until,
};

/// A signed-in account whose server answers its display name.
struct Fixture {
    homeserver: MockHomeserver,
    device: TestDevice,
    core: Arc<Core>,
    /// What sliding sync answers.
    rooms: RoomListAnswer,
    /// What the server answers the display name with.
    name: DisplayNameAnswer,
}

/// The one room the account is in.
fn general() -> SyncedRoom {
    SyncedRoom::room("!general:example.org", "general")
}

/// Signed in as alice, whose server calls her "Alice", once the first
/// sync has finished and that name has arrived.
async fn signed_in() -> Fixture {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let rooms = mount_sliding_sync(&homeserver.mock, &[general()], 1).await;
    let name = homeserver.mount_display_name_answer("Alice").await;
    let core = launch_signed_in(&homeserver, &device).await;
    wait_for_state(&mut sync_states(&core), |state| {
        *state
            == SyncState::Ready {
                reachable: Reachability::Reachable,
            }
    })
    .await;
    wait_for_name(&mut profiles(&core), Some("Alice")).await;
    Fixture {
        homeserver,
        device,
        core,
        rooms,
        name,
    }
}

impl Fixture {
    /// Sync brings the account's own member event in `general`, as a
    /// profile change elsewhere does; `display_name` makes each event a new
    /// one.
    fn sync_own_member(&self, display_name: &str) {
        self.rooms.set(&[general().with_own_name(display_name)], 1);
    }
}

/// The signed-in account's sync states.
fn sync_states(core: &Core) -> SyncStates {
    account(core).unwrap().rooms().sync().unwrap()
}

/// The signed-in account's profiles.
fn profiles(core: &Core) -> Profiles {
    account(core).unwrap().profile().unwrap()
}

/// A profile with `name`.
fn named(name: &str) -> Profile {
    Profile {
        display_name: Some(name.to_owned()),
    }
}

/// Waits until `profiles` holds `wanted` as the display name, failing the
/// test after five seconds or if the profiles end first.
async fn wait_for_name(profiles: &mut Profiles, wanted: Option<&str>) {
    timeout(Duration::from_secs(5), async {
        loop {
            let profile = profiles.next().await.expect("the profiles ended");
            if profile.display_name.as_deref() == wanted {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the display name never became {wanted:?}: {:?}", profiles.get()));
}

/// Waits until `states` reports a state `wanted` accepts, failing the test
/// after five seconds or if the states end first.
async fn wait_for_state(states: &mut SyncStates, wanted: impl Fn(&SyncState) -> bool) {
    timeout(Duration::from_secs(5), async {
        loop {
            let state = states.next().await.expect("the states ended");
            if wanted(&state) {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the sync never reported the state wanted: {:?}", states.get()));
}

#[tokio::test]
async fn the_name_arrives_once_sync_starts() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    mount_sliding_sync(&homeserver.mock, &[general()], 1).await;
    let held = homeserver.hold_display_name().await;
    let core = launch_signed_in(&homeserver, &device).await;
    held.wait_for_request().await;

    let mut profiles = profiles(&core);
    assert_eq!(profiles.get(), Profile { display_name: None });
    held.release();
    wait_for_name(&mut profiles, Some("Alice")).await;
}

#[tokio::test]
async fn the_name_is_there_at_once_on_an_offline_start() {
    let fixture = signed_in().await;
    quit(fixture.core).await;

    // Point the stored session at a port nothing listens on.
    let mut stored = fixture.device.stored_session().await.unwrap();
    stored["homeserver"] = json!("http://127.0.0.1:1/");
    fixture
        .device
        .secrets
        .set(SESSION_KEY, &stored.to_string())
        .await
        .unwrap();

    let core = fixture.device.launch().await;
    assert_eq!(profiles(&core).get(), named("Alice"));
}

#[tokio::test]
async fn a_name_changed_elsewhere_arrives_while_running() {
    let fixture = signed_in().await;
    let mut profiles = profiles(&fixture.core);

    fixture.name.set("Alicia");
    fixture.sync_own_member("Alicia");
    wait_for_name(&mut profiles, Some("Alicia")).await;
}

#[tokio::test]
async fn a_name_changed_while_offline_arrives_on_reconnect() {
    let fixture = signed_in().await;
    let mut profiles = profiles(&fixture.core);
    let outage = take_server_down(&fixture.homeserver).await;
    wait_for_state(&mut sync_states(&fixture.core), |state| {
        matches!(
            state,
            SyncState::Ready {
                reachable: Reachability::CantReach { server: _ }
            }
        )
    })
    .await;

    fixture.name.set("Alicia");
    drop(outage);
    wait_for_name(&mut profiles, Some("Alicia")).await;
}

#[tokio::test]
async fn a_failed_ask_keeps_the_name() {
    let fixture = signed_in().await;
    fixture.name.refuse();
    let asked_before = fixture.name.asked();

    // Asks run one at a time, so once the second has reached the server the
    // first has been answered and handled.
    fixture.sync_own_member("Al");
    wait_until(async || fixture.name.asked() > asked_before).await;
    fixture.sync_own_member("Ali");
    wait_until(async || fixture.name.asked() > asked_before + 1).await;

    assert_eq!(profiles(&fixture.core).get(), named("Alice"));
}

#[tokio::test]
async fn a_name_the_store_refuses_isnt_shown_until_it_is_kept() {
    let fixture = signed_in().await;
    let alice = account(&fixture.core).unwrap();
    refuse_kept_values(&alice, true).await.unwrap();
    fixture.name.set("Alicia");
    let asked_before = fixture.name.asked();

    // Asks run one at a time, so once the second has reached the server the
    // first has been answered and the store has refused its name.
    fixture.sync_own_member("Al");
    wait_until(async || fixture.name.asked() > asked_before).await;
    fixture.sync_own_member("Ali");
    wait_until(async || fixture.name.asked() > asked_before + 1).await;
    assert_eq!(profiles(&fixture.core).get(), named("Alice"));

    // The store takes values again, and the next ask writes the name.
    refuse_kept_values(&alice, false).await.unwrap();
    fixture.sync_own_member("Alicia");
    wait_for_name(&mut profiles(&fixture.core), Some("Alicia")).await;
    quit(fixture.core).await;
    let core = fixture.device.launch().await;
    assert_eq!(profiles(&core).get(), named("Alicia"));
}
