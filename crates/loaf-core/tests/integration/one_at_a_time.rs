//! One sign-in at a time, and the store following the app into the background.

use core::time::Duration;

use loaf_core::core::AppState;
use loaf_core::session::{NotStarted, PasswordError};
use tokio::time::{sleep, timeout};
use wiremock::Mock;
use wiremock::matchers::{method, path};

use crate::support::{
    MockHomeserver, PASSWORD, TestDevice, account, is_alice, is_signed_out, launch_and_discover_password,
    launch_signed_in, login_ok, wait_until,
};

#[tokio::test]
async fn sign_in_during_another_is_busy() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok().set_delay(Duration::from_millis(500)))
        .mount(&homeserver.mock)
        .await;
    let (core, first) = launch_and_discover_password(&homeserver, &device).await;
    let second = first.clone();

    let (first_result, second_result) = tokio::join!(first.sign_in("alice", PASSWORD), async {
        sleep(Duration::from_millis(100)).await;
        second.sign_in("alice", PASSWORD).await
    });
    first_result.unwrap();
    assert_eq!(second_result.unwrap_err(), PasswordError::NotStarted(NotStarted::Busy));
    assert!(is_alice(&core));
}

#[tokio::test]
async fn sign_in_after_success_with_another_handle_is_not_signed_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_password_login().await;
    let (_core, first) = launch_and_discover_password(&homeserver, &device).await;
    let second = first.clone();

    first.sign_in("alice", PASSWORD).await.unwrap();
    assert_eq!(
        second.sign_in("alice", PASSWORD).await.unwrap_err(),
        PasswordError::NotStarted(NotStarted::NotSignedOut)
    );
}

#[tokio::test]
async fn dropping_a_sign_in_before_the_server_answers_stops_it() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok().set_delay(Duration::from_millis(500)))
        .mount(&homeserver.mock)
        .await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    timeout(Duration::from_millis(100), password.sign_in("alice", PASSWORD))
        .await
        .unwrap_err();
    // Past the server's answer: a sign-in still running would be signed in.
    sleep(Duration::from_millis(800)).await;
    assert!(is_signed_out(&core));
}

#[tokio::test]
async fn a_sign_in_dropped_after_the_server_answered_is_kept() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_password_login().await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let held = device.secrets.hold_sets().await;

    let mut sign_in = Box::pin(password.sign_in("alice", PASSWORD));
    // The session is only written once the server has answered.
    tokio::select! {
        _ = &mut sign_in => panic!("signed in while the secret store was held"),
        () = device.secrets.set_arrived() => {}
    }
    drop(sign_in);
    drop(held);

    wait_until(async || is_alice(&core)).await;
    assert!(device.stored_session().await.is_some());
}

#[tokio::test]
async fn background_closes_the_signed_in_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    assert!(device.has_open_store());

    core.session().set_app_state(AppState::Background).await;
    wait_until(async || !device.has_open_store()).await;
}

#[tokio::test]
async fn foreground_after_background_opens_the_store_again() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_display_name().await;
    let core = launch_signed_in(&homeserver, &device).await;

    core.session().set_app_state(AppState::Background).await;
    core.session().set_app_state(AppState::Foreground).await;
    assert!(device.has_open_store());
    assert_eq!(account(&core).unwrap().display_name().await, Ok(Some("Alice".into())));
}

#[tokio::test]
async fn a_sign_in_that_finishes_in_the_background_closes_its_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .respond_with(login_ok().set_delay(Duration::from_millis(300)))
        .mount(&homeserver.mock)
        .await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let (signed_in, ()) = tokio::join!(password.sign_in("alice", PASSWORD), async {
        sleep(Duration::from_millis(100)).await;
        core.session().set_app_state(AppState::Background).await;
    });
    signed_in.unwrap();
    assert!(is_alice(&core));
    wait_until(async || !device.has_open_store()).await;
}
