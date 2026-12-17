//! Keeping the session across launches: restore, refresh, wipe and sign-out.

use alloc::sync::Arc;
use std::fs::{read_dir, remove_dir_all, remove_file, write};
use std::io::ErrorKind;
use std::thread;

use loaf_core::core::{AppState, Core};
use loaf_core::ports::secret_store::SecretStore as _;
use loaf_core::ports::secret_store::SecretStoreError;
use loaf_core::session::{EmptyFields, FinishError, PasswordError, ProfileError, RestoreError, SessionState};
use loaf_core::test_support::HeldResponse;
use loaf_core::test_support::break_sync_setup;
use serde_json::json;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{
    ACCESS, MockHomeserver, PASSWORD, REFRESH, SESSION_KEY, TestDevice, account, empty_ok, hold_login, is_alice,
    is_signed_in, is_signed_out, launch_and_discover_password, launch_and_discover_sso, launch_signed_in, matrix_error,
    quit, refreshed_tokens, restore_error, signed_out_state, wait_until,
};

#[tokio::test]
async fn nothing_stored_starts_signed_out() {
    let device = TestDevice::new();
    let core = device.launch().await;
    assert!(is_signed_out(&core));
    assert_eq!(restore_error(&core), None);
}

#[tokio::test]
async fn stored_session_restores_offline_with_the_keys_made_at_sign_in() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let first_core = launch_signed_in(&homeserver, &device).await;
    let key = account(&first_core).unwrap().device_key().to_owned();
    quit(first_core).await;

    // Point the stored session at a port nothing listens on.
    let mut stored = device.stored_session().await.unwrap();
    stored["homeserver"] = json!("http://127.0.0.1:1/");
    device.secrets.set(SESSION_KEY, &stored.to_string()).await.unwrap();

    let core = device.launch().await;
    assert!(is_alice(&core));
    assert_eq!(account(&core).unwrap().device_key(), key);
}

#[tokio::test]
async fn an_account_that_was_signed_out_says_so() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_logout(empty_ok(), 1).await;
    let alice = account(&core).unwrap();
    alice.sign_out().await;

    assert_eq!(alice.display_name().await, Err(ProfileError::SignedOut));
}

#[tokio::test]
async fn an_account_that_was_signed_out_cant_sign_a_later_one_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    // Each login makes a device of its own, as a real server's does.
    for device_id in ["DEVICE1", "DEVICE2"] {
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": ACCESS,
                "refresh_token": REFRESH,
                "device_id": device_id,
                "user_id": "@alice:example.org",
            })))
            .up_to_n_times(1)
            .mount(&homeserver.mock)
            .await;
    }
    homeserver.mount_logout(empty_ok(), 1).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let mut states = core.session().state();
    assert!(matches!(states.next().await, Some(SessionState::SignedOut(_))));
    password.sign_in("alice", PASSWORD).await.unwrap();
    let Some(SessionState::SignedIn(first)) = states.next().await else {
        return assert!(is_signed_in(&core));
    };
    first.sign_out().await;
    password.sign_in("alice", PASSWORD).await.unwrap();

    first.sign_out().await;
    assert_eq!(first.display_name().await, Err(ProfileError::SignedOut));
    assert!(account(&core).is_some_and(|second| second.device().as_str() == "DEVICE2"));
}

#[tokio::test]
async fn a_refused_session_write_fails_sign_in_logs_out_and_leaves_nothing() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    homeserver.mount_password_login().await;
    homeserver.mount_logout(empty_ok(), 1).await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    device.secrets.fail_next_set_of(SESSION_KEY);

    let failed = password.sign_in("alice", PASSWORD).await.unwrap_err();
    assert_eq!(
        failed,
        PasswordError::CouldntFinish(FinishError::Secrets(SecretStoreError::Unavailable))
    );
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn a_login_the_client_wont_take_logs_its_token_out() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let login = hold_login(&homeserver).await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/logout"))
        .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
        .respond_with(empty_ok())
        .expect(1)
        .mount(&homeserver.mock)
        .await;
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;

    let (signed_in, ()) = tokio::join!(password.sign_in("alice", PASSWORD), async {
        login.wait_for_request().await;
        // The store breaks while the server is still answering.
        for entry in read_dir(device.store_dir()).unwrap() {
            let path = entry.unwrap().path();
            // SQLite maps each `-shm` file into memory, and shrinking a
            // mapped file kills the process with SIGBUS.
            if !path.to_string_lossy().ends_with("-shm") {
                write(path, "not a database").unwrap();
            }
        }
        login.release();
    });
    let error = signed_in.unwrap_err();
    assert!(
        matches!(error, PasswordError::CouldntFinish(FinishError::Sdk { message: _ })),
        "{error:?}"
    );
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn secret_store_error_at_start_keeps_store_and_secrets() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.fail_next_get();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    let error = restore_error(&core).unwrap();
    assert_eq!(error, RestoreError::SecretStore(SecretStoreError::Unavailable));
    assert!(device.keeps_session_data().await);
}

#[tokio::test]
async fn an_unreadable_session_never_shows_its_tokens() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    // A token where the session's `auth` object belongs, as a session
    // written in another shape could hold it.
    let stored = format!(r#"{{"auth":"{ACCESS}"}}"#);
    device.secrets.set(SESSION_KEY, &stored).await.unwrap();

    let core = device.launch().await;
    let error = restore_error(&core).unwrap();
    assert_eq!(
        error,
        RestoreError::Unreadable {
            message: "the JSON isn't shaped like a session at line 1, column 27".into()
        }
    );
    assert!(!error.to_string().contains(ACCESS), "{error}");
    assert!(!format!("{error:?}").contains(ACCESS), "{error:?}");
}

#[tokio::test]
async fn a_locked_store_keeps_its_data_and_restores_once_free() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let first_core = launch_signed_in(&homeserver, &device).await;
    let key = account(&first_core).unwrap().device_key().to_owned();
    quit(first_core).await;

    let lock = device.lock_store();
    let locked_core = device.launch().await;
    assert_eq!(
        restore_error(&locked_core),
        Some(RestoreError::WontRestore {
            message: "Failed to load database version: database is locked".into()
        })
    );
    assert!(device.keeps_session_data().await);
    quit(locked_core).await;
    drop(lock);

    let core = device.launch().await;
    assert!(is_alice(&core));
    assert_eq!(account(&core).unwrap().device_key(), key);
}

#[tokio::test]
async fn corrupt_session_keeps_store_and_secrets() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.set(SESSION_KEY, "{").await.unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    let error = restore_error(&core).unwrap();
    assert_eq!(
        error,
        RestoreError::Unreadable {
            message: "the text is cut short at line 1, column 1".into()
        }
    );
    assert!(device.keeps_session_data().await);
}

#[tokio::test]
async fn missing_passphrase_keeps_the_store_and_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    // A session that holds no passphrase, its store's kept under a key
    // that holds none either.
    let mut stored = device.stored_session().await.unwrap();
    stored.as_object_mut().unwrap().remove("passphrase");
    device.secrets.set(SESSION_KEY, &stored.to_string()).await.unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    let error = restore_error(&core).unwrap();
    assert_eq!(error, RestoreError::NoPassphrase);
    assert!(device.store_dir().exists());
    assert!(device.secret(SESSION_KEY).await.is_some());
}

#[tokio::test]
async fn store_that_wont_restore_keeps_store_and_secrets() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    let mut stored = device.stored_session().await.unwrap();
    stored["passphrase"] = json!("not-the-passphrase");
    device.secrets.set(SESSION_KEY, &stored.to_string()).await.unwrap();

    let core = device.launch().await;
    assert!(is_signed_out(&core));
    let error = restore_error(&core).unwrap();
    assert_eq!(
        error,
        RestoreError::WontRestore {
            message: "Failed to initialize the store cipher: Error encrypting or decrypting a value: `aead::Error`"
                .into()
        }
    );
    assert!(device.keeps_session_data().await);
}

#[tokio::test]
async fn signing_in_and_out_after_a_failed_restore_clears_its_reason() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    device.secrets.set(SESSION_KEY, "{").await.unwrap();
    homeserver.mount_logout(empty_ok(), 1).await;
    let core = device.launch().await;
    assert!(restore_error(&core).is_some());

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
    account(&core).unwrap().sign_out().await;
    assert!(is_signed_out(&core));
    assert_eq!(restore_error(&core), None);
}

/// Launches `device` again after its store was made to refuse setting the
/// sync up, so the stored session stays and the core starts signed out
/// with [`RestoreError::SyncSetup`].
async fn launch_with_sync_setup_broken(homeserver: &MockHomeserver, device: &TestDevice) -> Arc<Core> {
    let core = launch_signed_in(homeserver, device).await;
    break_sync_setup(&account(&core).unwrap()).await.unwrap();
    quit(core).await;
    let core = device.launch().await;
    assert!(matches!(
        restore_error(&core),
        Some(RestoreError::SyncSetup { message: _ })
    ));
    core
}

#[tokio::test]
async fn a_sign_in_the_server_refuses_clears_the_restore_error() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/login"))
        .and(body_partial_json(json!({ "password": "wrong" })))
        .respond_with(matrix_error(403, "M_FORBIDDEN", "Invalid password"))
        .mount(&homeserver.mock)
        .await;
    let core = launch_with_sync_setup_broken(&homeserver, &device).await;
    let signed_out = signed_out_state(&core).unwrap();

    let server = signed_out.discover(&homeserver.address()).await.unwrap();
    let refused = server.password_sign_in().unwrap().sign_in("alice", "wrong").await;
    assert_eq!(refused, Err(PasswordError::WrongPassword));
    assert_eq!(restore_error(&core), None);
    assert_eq!(signed_out.restore_error(), None);
}

#[tokio::test]
async fn a_sign_in_that_sends_nothing_keeps_the_restore_error() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_with_sync_setup_broken(&homeserver, &device).await;
    let reason = restore_error(&core);
    let signed_out = signed_out_state(&core).unwrap();

    let server = signed_out.discover(&homeserver.address()).await.unwrap();
    let empty = server.password_sign_in().unwrap().sign_in("alice", "").await;
    assert_eq!(empty, Err(PasswordError::Empty(EmptyFields::Password)));
    assert_eq!(restore_error(&core), reason);
    assert_eq!(signed_out.restore_error(), reason);
}

#[tokio::test]
async fn secrets_left_without_their_store_say_keys_missing_at_every_launch() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    remove_dir_all(device.store_dir()).unwrap();

    assert_keys_missing_at_two_launches(&device).await;
}

#[tokio::test]
async fn refreshed_tokens_reach_the_secret_store() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_expired_first_token(refreshed_tokens()).await;

    assert_eq!(account(&core).unwrap().display_name().await, Ok(Some("Alice".into())));

    wait_until(async || {
        device.stored_session().await.is_some_and(|stored| {
            stored["auth"]
                == json!({
                    "kind": "Matrix",
                    "access_token": "syt_refreshed_secret",
                    "refresh_token": "syr_refreshed_secret",
                })
        })
    })
    .await;
    assert!(is_alice(&core));
}

/// The stored session holds the tokens [`refreshed_tokens`] hands out.
async fn has_stored_refreshed_tokens(device: &TestDevice) -> bool {
    device.stored_session().await.is_some_and(|stored| {
        stored["auth"]
            == json!({
                "kind": "Matrix",
                "access_token": "syt_refreshed_secret",
                "refresh_token": "syr_refreshed_secret",
            })
    })
}

#[tokio::test]
async fn refreshed_tokens_the_secret_store_refused_are_written_again() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_expired_first_token(refreshed_tokens()).await;
    device.secrets.fail_next_set_of(SESSION_KEY);

    account(&core).unwrap().display_name().await.unwrap();

    wait_until(async || has_stored_refreshed_tokens(&device).await).await;
    assert!(is_alice(&core));
}

#[tokio::test]
async fn going_to_the_background_writes_tokens_the_secret_store_refused() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_expired_first_token(refreshed_tokens()).await;
    device.secrets.fail_next_set_of(SESSION_KEY);
    account(&core).unwrap().display_name().await.unwrap();
    device.secrets.wait_for_failed_set().await;
    assert!(!has_stored_refreshed_tokens(&device).await);

    core.session().set_app_state(AppState::Background).await;
    assert!(has_stored_refreshed_tokens(&device).await);
}

#[tokio::test]
async fn a_refresh_the_server_couldnt_answer_keeps_the_session() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    // matrix-sdk's own refresh, then the one that asks why it failed: both
    // reach a gateway error. The third, after the test asks again, works.
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(ResponseTemplate::new(502).set_body_string("Bad Gateway"))
        .up_to_n_times(2)
        .mount(&homeserver.mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/_matrix/client/v3/refresh"))
        .respond_with(refreshed_tokens())
        .mount(&homeserver.mock)
        .await;
    homeserver.mount_display_name_after_expired_token().await;

    account(&core).unwrap().display_name().await.unwrap_err();
    wait_until(async || homeserver.refresh_count().await >= 2).await;
    // Asked again, the token is refreshed; the watcher writes it only if it
    // kept the session through the gateway errors.
    account(&core).unwrap().display_name().await.unwrap();
    wait_until(async || has_stored_refreshed_tokens(&device).await).await;
    assert!(is_alice(&core));
    assert!(device.store_dir().exists());
}

#[tokio::test]
async fn unrefreshable_token_signs_out_and_wipes() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver
        .mount_expired_first_token(matrix_error(401, "M_UNKNOWN_TOKEN", "Refresh token revoked"))
        .await;

    account(&core).unwrap().display_name().await.unwrap_err();

    wait_until(async || is_signed_out(&core)).await;
    wait_until(async || device.is_wiped().await).await;
}

#[tokio::test]
async fn sign_out_wipes_even_when_server_logout_fails() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_logout(ResponseTemplate::new(500), 1).await;

    account(&core).unwrap().sign_out().await;
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn second_sign_out_in_flight_does_nothing() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    let (logout, responder) = HeldResponse::new(empty_ok());
    homeserver.mount_logout(responder, 1).await;

    let alice = account(&core).unwrap();
    tokio::join!(alice.sign_out(), async {
        logout.wait_for_request().await;
        alice.sign_out().await;
        logout.release();
    });
    assert!(is_signed_out(&core));
    assert!(device.is_wiped().await);
}

#[tokio::test]
async fn signing_in_again_after_signing_out_works() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let core = launch_signed_in(&homeserver, &device).await;
    homeserver.mount_logout(empty_ok(), 1).await;
    account(&core).unwrap().sign_out().await;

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
    assert!(is_alice(&core));
}

#[tokio::test]
async fn sign_in_futures_are_send() {
    fn assert_send<T>(_: &T)
    where
        T: Send,
    {
    }
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let (core, password) = launch_and_discover_password(&homeserver, &device).await;
    let other_homeserver = MockHomeserver::new().await;
    let browser = launch_and_discover_sso(&other_homeserver, &TestDevice::new()).await.1;
    let signed_out_handle = signed_out_state(&core).unwrap();
    assert_send(&signed_out_handle.discover("loaf.moe"));
    assert_send(&password.sign_in("alice", PASSWORD));
    assert_send(&browser.sign_in());
    let third_homeserver = MockHomeserver::new().await;
    let signed_in = launch_signed_in(&third_homeserver, &TestDevice::new()).await;
    let alice = account(&signed_in).unwrap();
    assert_send(&alice.sign_out());
    assert_send(&alice.display_name());
}

#[tokio::test]
async fn a_signed_in_core_can_be_dropped_on_a_plain_thread() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    let signed_in = launch_signed_in(&homeserver, &device).await;
    thread::spawn(move || drop(signed_in)).join().unwrap();

    // A restored client holds open store connections, whose pool needs a
    // tokio reactor to close.
    let restored = device.launch().await;
    assert!(is_alice(&restored));
    thread::spawn(move || drop(restored)).join().unwrap();
}

#[tokio::test]
async fn a_store_that_lost_its_keys_says_keys_missing_at_every_launch() {
    let homeserver = MockHomeserver::new().await;
    let device = TestDevice::new();
    quit(launch_signed_in(&homeserver, &device).await).await;
    // What a half-finished delete leaves: the store without its key database.
    for entry in read_dir(device.store_dir()).unwrap() {
        let file = entry.unwrap();
        if file.file_name().to_string_lossy().contains("crypto") {
            // SQLite deletes its own `-wal` and `-shm` files as the store
            // finishes closing, so one listed a moment ago may be gone.
            match remove_file(file.path()) {
                Err(error) if error.kind() != ErrorKind::NotFound => panic!("{error}"),
                Ok(()) | Err(_) => {}
            }
        }
    }

    assert_keys_missing_at_two_launches(&device).await;
}

/// Launches `device` twice, and each launch stays signed out with
/// [`RestoreError::KeysMissing`]: the empty store matrix-sdk made at the
/// first, with keys of its own, never signs the session in. The secrets
/// stay for a sign-in to replace.
async fn assert_keys_missing_at_two_launches(device: &TestDevice) {
    for _ in 0_u32..2 {
        let core = device.launch().await;
        assert!(is_signed_out(&core));
        assert_eq!(restore_error(&core), Some(RestoreError::KeysMissing));
        assert!(device.keeps_session_data().await);
        quit(core).await;
    }
}
