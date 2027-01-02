//! Where each sign-in keeps its Matrix store: a directory of its own, so an
//! attempt never touches the store the stored session restores from.

use alloc::sync::Arc;
use std::fs::rename;

use loaf_core::core::Core;
use loaf_core::ports::auth_browser::AuthBrowserError;
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::{BrowserError, FinishError, PasswordError, RestoreError};
use serde_json::json;
use wiremock::Mock;
use wiremock::matchers::{body_partial_json, method, path};

use crate::support::{
    MockHomeserver, PASSPHRASE_KEY, PASSWORD, SESSION_KEY, TestDevice, account, empty_ok, hold_login, is_alice,
    launch_and_discover_password, launch_signed_in, matrix_error, quit, refreshed_tokens, restore_error,
    signed_out_state, wait_until,
};

/// Signs alice in on `device`, then launches it with its store held locked,
/// so the restore fails and the core starts signed out; the lock is gone
/// when this returns. Returns that core and the device key made at sign-in.
async fn launch_with_store_locked(homeserver: &MockHomeserver, device: &TestDevice) -> (Arc<Core>, String) {
    let signed_in = launch_signed_in(homeserver, device).await;
    let key = account(&signed_in).unwrap().device_key().to_owned();
    quit(signed_in).await;
    (launch_locked(device).await, key)
}

/// Launches `device` with its one store held locked, so the restore fails
/// and the core starts signed out; the lock is gone when this returns.
async fn launch_locked(device: &TestDevice) -> Arc<Core> {
    let lock = device.lock_store();
    let core = device.launch().await;
    assert!(matches!(
        restore_error(&core),
        Some(RestoreError::StoreWontOpen { message: _ })
    ));
    drop(lock);
    core
}

/// Discovers `homeserver` on `core` and signs alice in there with the right
/// password.
async fn sign_in_on(core: &Core, homeserver: &MockHomeserver) -> Result<(), PasswordError> {
    let server = signed_out_state(core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    server.password_sign_in().unwrap().sign_in("alice", PASSWORD).await
}

/// Turns what `device` keeps into what an earlier version kept: the store
/// in `matrix`, its passphrase under a key of its own, and a session naming
/// neither.
async fn keep_as_before_store_names(device: &TestDevice) {
    device.wait_for_closed_store().await;
    rename(device.store_dir(), device.data_dir.path().join("matrix")).unwrap();
    let mut stored = device.stored_session().await.unwrap();
    let passphrase = stored["passphrase"].as_str().unwrap().to_owned();
    stored.as_object_mut().unwrap().remove("passphrase");
    stored.as_object_mut().unwrap().remove("store");
    device.secrets.set(SESSION_KEY, &stored.to_string()).await.unwrap();
    device.secrets.set(PASSPHRASE_KEY, &passphrase).await.unwrap();
}

/// Quits `core`, launches `device` again and checks it restores alice with
/// `key` from its one store directory.
async fn assert_relaunch_restores(core: Arc<Core>, device: &TestDevice, key: &str) {
    quit(core).await;
    let restored = device.launch().await;
    assert!(is_alice(&restored));
    assert_eq!(account(&restored).unwrap().device_key(), key);
    assert_eq!(device.store_dirs().len(), 1, "{:?}", device.store_dirs());
}

/// A second homeserver offering only a password, whose `/login` answers
/// `wrong` with `M_FORBIDDEN`.
async fn refusing_homeserver() -> MockHomeserver {
    let homeserver = MockHomeserver::new().await;
    homeserver
        .mount_login_flows(json!([{ "type": "m.login.password" }]))
        .await;
    homeserver.mount_no_oauth().await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .and(body_partial_json(json!({ "password": "wrong" })))
        .respond_with(matrix_error(403, "M_FORBIDDEN", "Invalid password"))
        .mount(&homeserver.mock)
        .await;
    homeserver
}

#[tokio::test]
async fn a_refused_sign_in_keeps_the_store_the_session_restores_from() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, key) = launch_with_store_locked(&homeserver, &device).await;
    let refusing = refusing_homeserver().await;

    let server = signed_out_state(&core)
        .unwrap()
        .discover(&refusing.address())
        .await
        .unwrap();
    let refused = server.password_sign_in().unwrap().sign_in("alice", "wrong").await;
    assert_eq!(refused, Err(PasswordError::WrongPassword));
    assert_relaunch_restores(core, &device, &key).await;
}

#[tokio::test]
async fn a_dropped_sign_in_keeps_the_store_and_its_own_goes_at_the_next_launch() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, key) = launch_with_store_locked(&homeserver, &device).await;
    let holding = MockHomeserver::new().await;
    holding.mount_login_flows(json!([{ "type": "m.login.password" }])).await;
    holding.mount_no_oauth().await;
    let login = hold_login(&holding).await;

    let server = signed_out_state(&core)
        .unwrap()
        .discover(&holding.address())
        .await
        .unwrap();
    let password = server.password_sign_in().unwrap();
    tokio::select! {
        signed_in = password.sign_in("alice", PASSWORD) => panic!("finished while held: {signed_in:?}"),
        () = login.wait_for_request() => {}
    }
    assert_eq!(device.store_dirs().len(), 2, "{:?}", device.store_dirs());
    login.release();
    assert_relaunch_restores(core, &device, &key).await;
}

#[tokio::test]
async fn a_failed_browser_sign_in_keeps_the_store_the_session_restores_from() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, key) = launch_with_store_locked(&homeserver, &device).await;
    let sso = MockHomeserver::new().await;
    sso.mount_login_flows(json!([{ "type": "m.login.sso" }])).await;
    sso.mount_no_oauth().await;
    device.browser.answer_next(|_page| Err(AuthBrowserError::Cancelled));

    let server = signed_out_state(&core).unwrap().discover(&sso.address()).await.unwrap();
    let failed = server.browser_sign_ins().remove(0).sign_in().await;
    assert_eq!(failed, Err(BrowserError::Cancelled));
    assert_relaunch_restores(core, &device, &key).await;
}

#[tokio::test]
async fn an_accepted_sign_in_leaves_only_its_own_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, old_key) = launch_with_store_locked(&homeserver, &device).await;
    let old_store = device.store_dirs();

    let server = signed_out_state(&core)
        .unwrap()
        .discover(&homeserver.address())
        .await
        .unwrap();
    server
        .password_sign_in()
        .unwrap()
        .sign_in("alice", PASSWORD)
        .await
        .unwrap();
    let key = account(&core).unwrap().device_key().to_owned();
    assert_ne!(key, old_key);
    assert_eq!(device.store_dirs().len(), 1, "{:?}", device.store_dirs());
    assert_ne!(device.store_dirs(), old_store);
    assert_relaunch_restores(core, &device, &key).await;
}

#[tokio::test]
async fn a_session_write_the_secret_store_refuses_keeps_the_old_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, key) = launch_with_store_locked(&homeserver, &device).await;
    homeserver.mount_logout(empty_ok(), 1).await;
    device.secrets.fail_next_set_of(SESSION_KEY);

    let refused = sign_in_on(&core, &homeserver).await;
    assert_eq!(
        refused,
        Err(PasswordError::CouldntFinish(FinishError::Secrets(
            SecretStoreError::Locked
        )))
    );
    assert_relaunch_restores(core, &device, &key).await;
}

#[tokio::test]
async fn a_first_sign_in_that_fails_leaves_nothing() {
    let homeserver = refusing_homeserver().await;
    let device = TestDevice::new();
    let (_core, password) = launch_and_discover_password(&homeserver, &device).await;

    let refused = password.sign_in("alice", "wrong").await;
    assert_eq!(refused, Err(PasswordError::WrongPassword));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn a_session_stored_without_its_store_restores_from_matrix_before_and_after_a_refresh() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let signed_in = launch_signed_in(&homeserver, &device).await;
    let key = account(&signed_in).unwrap().device_key().to_owned();
    quit(signed_in).await;
    keep_as_before_store_names(&device).await;

    let core = device.launch().await;
    assert!(is_alice(&core));
    assert_eq!(account(&core).unwrap().device_key(), key);
    homeserver.mount_expired_first_token(refreshed_tokens()).await;
    account(&core).unwrap().display_name().await.unwrap();
    wait_until(async || {
        device
            .stored_session()
            .await
            .is_some_and(|stored| stored["auth"]["access_token"] == "syt_refreshed_secret")
    })
    .await;
    quit(core).await;

    let refreshed = device.launch().await;
    assert!(is_alice(&refreshed));
    assert_eq!(account(&refreshed).unwrap().device_key(), key);
    assert_eq!(device.store_dirs(), ["matrix"]);
}

#[tokio::test]
async fn an_accepted_sign_in_after_a_session_without_its_store_leaves_none_of_it() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    keep_as_before_store_names(&device).await;
    let core = launch_locked(&device).await;

    sign_in_on(&core, &homeserver).await.unwrap();
    assert!(is_alice(&core));
    assert_eq!(device.store_dirs().len(), 1, "{:?}", device.store_dirs());
    assert_ne!(device.store_dirs(), ["matrix"]);
    assert_eq!(device.secret(PASSPHRASE_KEY).await, None);
}

/// Windows refuses to delete a file that is open, and matrix-sdk closes a
/// store's last connection a moment after it says the store is closed.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_store_whose_file_is_still_open_is_deleted_once_it_closes() {
    use core::time::Duration;
    use std::fs::{OpenOptions, create_dir_all};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::thread;

    let device = TestDevice::new();
    let store = device.store_dir().with_file_name("matrix-left");
    create_dir_all(&store).unwrap();
    // Opened sharing nothing, as SQLite holds its files: no delete gets past it.
    let held = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(store.join("held.sqlite3"))
        .unwrap();
    let closing = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        drop(held);
    });

    // A launch with no session stored deletes every store.
    let core = device.launch().await;

    closing.join().unwrap();
    assert!(device.store_dirs().is_empty(), "{:?}", device.store_dirs());
    quit(core).await;
}
