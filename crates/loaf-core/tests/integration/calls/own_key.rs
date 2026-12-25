//! This device's media key in an encrypted call, sent to the call's
//! devices through a homeserver that keeps real keys.

use loaf_core::fakes::{CameraCall, ShareCall};
use loaf_core::test_support::{
    EncryptedPeer, SentToDevices, mount_encryption, mount_send_to_device, mount_send_to_device_answer,
};
use matrix_sdk::ruma::OwnedUserId;
use wiremock::matchers::path;

use super::*;
use crate::support::{REFRESH, matrix_error};

/// How long the homeserver holds its answer to a key that was sent, where
/// a test acts between the send and its answer.
const SEND_HOLD: Duration = Duration::from_millis(500);

/// This device's identity on a backend.
const OWN_IDENTITY: &str = "@alice:example.org:DEVICE1";

/// An account in a call's room, on a homeserver that keeps keys.
struct KeyFixture {
    /// The signed-in account.
    account: Fixture,
    /// The encrypted to-device events the homeserver was sent.
    sent: SentToDevices,
    /// A backend the others in the call are on.
    theirs: TokenService,
    /// The room as the account first synced it.
    room: SyncedRoom,
}

impl KeyFixture {
    /// Signs in to an account in the encrypted lounge, with `devices` in
    /// its call, on a homeserver that keeps keys and answers a sent key
    /// after `hold`.
    async fn in_call_with(devices: &[CallDevice<'_>], hold: Duration) -> Self {
        let theirs = start_token_service().await;
        let room = lounge_room().encrypted().in_call_on(&theirs.url(), devices);
        Self::in_room(room, theirs, hold).await
    }

    /// Signs in to an account in `room`, on a homeserver that keeps keys.
    async fn in_room(room: SyncedRoom, theirs: TokenService, hold: Duration) -> Self {
        let homeserver = MockHomeserver::new().await;
        let token = mount_encryption(&homeserver.mock).await;
        // The login hands out the token the homeserver keeps keys under.
        Mock::given(method("POST"))
            .and(path("/_matrix/client/v3/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": token,
                "refresh_token": REFRESH,
                "device_id": "DEVICE1",
                "user_id": "@alice:example.org",
            })))
            .with_priority(1)
            .mount(homeserver.mock.server())
            .await;
        let sent = mount_send_to_device(&homeserver.mock, hold).await;
        let account = account_on(homeserver, from_ref(&room)).await;
        Self {
            account,
            sent,
            theirs,
            room,
        }
    }

    /// The device `device` is, with keys of its own on the homeserver.
    async fn peer(&self, device: &CallDevice<'_>) -> EncryptedPeer {
        let user = OwnedUserId::try_from(device.user).unwrap();
        EncryptedPeer::new(&self.account.homeserver.mock, &user, device.device).await
    }

    /// Has `devices` join the call beside those in it.
    fn join(&self, devices: &[CallDevice<'_>]) {
        let room = self.room.clone().in_call_on(&self.theirs.url(), devices);
        self.account.sync.set(&[room], 1);
    }

    /// Has `device` leave the call.
    fn leave(&self, device: &CallDevice<'_>) {
        let room = self.room.clone().left_call(device.user, device.device);
        self.account.sync.set(&[room], 1);
    }

    /// Waits until `device` was sent `count` events, and returns the call
    /// keys `peer` decrypts from them.
    async fn keys_sent_to(&self, device: &CallDevice<'_>, peer: &EncryptedPeer, count: usize) -> Vec<Value> {
        wait_until(async || self.sent.to(device.user, device.device).len() == count).await;
        let sent = self.sent.to(device.user, device.device);
        peer.receive(&self.account.homeserver.mock, &sent).await
    }

    /// The keys set for this device on its own connection, oldest first:
    /// index and key.
    fn own_keys(&self) -> Vec<(u8, Vec<u8>)> {
        let connection = self.account.connection_to(&self.account.tokens);
        let keys = connection.map_or_default(|connection| connection.keys);
        keys.into_iter()
            .filter(|(identity, _, _)| identity == OWN_IDENTITY)
            .map(|(_, index, key)| (index, key))
            .collect()
    }
}

/// The key a decrypted call key event `content` carries: index and bytes.
fn key_in(content: &Value) -> (u8, Vec<u8>) {
    let index = content["media_key"]["index"].as_u64().unwrap();
    let key = content["media_key"]["key"].as_str().unwrap();
    let bytes = Base64::<Standard>::parse(key).unwrap().into_inner();
    (u8::try_from(index).unwrap(), bytes)
}

/// The error of people's devices the key didn't reach.
fn keys_not_sent(devices: &[CallDevice<'_>]) -> NotHeard {
    keys_not_sent_for(devices, None)
}

/// The error of people's devices the key didn't reach because of `cause`.
fn keys_not_sent_for(devices: &[CallDevice<'_>], cause: Option<CallError>) -> NotHeard {
    NotHeard::KeysNotSent {
        people: devices
            .iter()
            .map(|device| UserId::try_from(device.user).unwrap())
            .collect(),
        cause,
    }
}

#[tokio::test]
async fn an_encrypted_call_sends_its_key_before_the_microphone() {
    let fixture = KeyFixture::in_call_with(&[myra()], SEND_HOLD).await;
    let peer = fixture.peer(&myra()).await;

    fixture.account.join_lounge().await;

    // The key is with the homeserver, which hasn't answered yet.
    wait_until(async || fixture.sent.count() == 1 && fixture.own_keys().len() == 1).await;
    assert_eq!(fixture.account.own_connection().published, Vec::<bool>::new());
    fixture.account.wait_for_published(&[false]).await;
    let received = fixture.keys_sent_to(&myra(), &peer, 1).await;
    let [content] = received.as_slice() else {
        panic!("Myra decrypted {received:?}");
    };
    assert_eq!(content["room_id"], LOUNGE);
    assert_eq!(content["member"]["claimed_device_id"], "DEVICE1");
    assert_eq!(content["member_id"], OWN_IDENTITY);
    assert_eq!(content["keys"], content["media_key"]);
    let (index, key) = key_in(content);
    assert_eq!((index, key.len()), (0, 32));
    assert_eq!(fixture.own_keys(), [(0, key)]);
    assert_eq!(fixture.account.wait_for_unsent(&[]).await.unsent, []);
}

#[tokio::test]
async fn an_encrypted_call_starts_the_camera_after_the_first_key() {
    let fixture = KeyFixture::in_call_with(&[myra()], SEND_HOLD).await;
    // Myra's device has keys, so there is someone to send the key to.
    let _myra = fixture.peer(&myra()).await;
    fixture.account.join_lounge().await;

    fixture.account.calls().turn_camera_on();

    // The key is with the homeserver, which hasn't answered yet.
    wait_until(async || fixture.sent.count() == 1).await;
    assert_eq!(fixture.account.own_connection().camera_calls, []);
    wait_until(async || fixture.account.own_connection().camera_calls == [CameraCall::Start]).await;
}

#[tokio::test]
async fn an_encrypted_call_starts_the_share_after_the_first_key() {
    let fixture = KeyFixture::in_call_with(&[myra()], SEND_HOLD).await;
    // Myra's device has keys, so there is someone to send the key to.
    let _myra = fixture.peer(&myra()).await;
    fixture.account.join_lounge().await;

    fixture.account.calls().share_screen();

    // The key is with the homeserver, which hasn't answered yet.
    wait_until(async || fixture.sent.count() == 1).await;
    assert_eq!(fixture.account.own_connection().share_calls, []);
    wait_until(async || fixture.account.own_connection().share_calls == [ShareCall::Start]).await;
}

#[tokio::test]
async fn a_joiner_is_sent_the_key() {
    let fixture = KeyFixture::in_call_with(&[], Duration::ZERO).await;
    let peer = fixture.peer(&myra()).await;
    fixture.account.join_lounge().await;
    fixture.account.wait_for_published(&[false]).await;
    assert_eq!(fixture.sent.count(), 0);

    fixture.join(&[myra()]);

    let received = fixture.keys_sent_to(&myra(), &peer, 1).await;
    assert_eq!(received.iter().map(key_in).collect::<Vec<_>>(), fixture.own_keys());
    assert_eq!(fixture.own_keys().len(), 1);
}

#[tokio::test]
async fn a_leaver_gives_those_who_stay_a_new_key_before_it_is_used() {
    let fixture = KeyFixture::in_call_with(&[myra(), carol()], Duration::ZERO).await;
    let of_myra = fixture.peer(&myra()).await;
    let _of_carol = fixture.peer(&carol()).await;
    fixture.account.join_lounge().await;
    fixture.keys_sent_to(&myra(), &of_myra, 1).await;

    // Carol leaves: she must not read what is said from here on.
    fixture.leave(&carol());

    let received = fixture.keys_sent_to(&myra(), &of_myra, 2).await;
    assert_eq!(fixture.sent.to(carol().user, carol().device).len(), 1);
    let rotated = key_in(&received[1]);
    assert_eq!(rotated.0, 1);
    assert_ne!(rotated.1, key_in(&received[0]).1);
    assert_eq!(fixture.own_keys().len(), 1);
    wait_until(async || fixture.own_keys().len() == 2).await;
    assert_eq!(fixture.own_keys()[1], rotated);
}

#[tokio::test]
async fn a_leaver_while_a_key_is_on_its_way_rotates_once_it_is_out() {
    let fixture = KeyFixture::in_call_with(&[myra(), carol()], SEND_HOLD).await;
    let of_myra = fixture.peer(&myra()).await;
    let _of_carol = fixture.peer(&carol()).await;
    fixture.account.join_lounge().await;
    // The first key is with the homeserver, which hasn't answered yet.
    wait_until(async || fixture.sent.count() == 2).await;

    fixture.leave(&carol());

    let received = fixture.keys_sent_to(&myra(), &of_myra, 2).await;
    assert_eq!(received.iter().map(|key| key_in(key).0).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(fixture.sent.to(carol().user, carol().device).len(), 1);
}

#[tokio::test]
async fn a_device_the_homeserver_wont_list_is_in_unsent() {
    let fixture = KeyFixture::in_call_with(&[myra()], Duration::ZERO).await;
    let _peer = fixture.peer(&myra()).await;
    let queries = Mock::given(method("POST")).and(path_regex("^/_matrix/client/.*/keys/query$"));
    fixture
        .account
        .answer(queries.respond_with(matrix_error(403, "M_FORBIDDEN", "no devices for you")))
        .await;

    fixture.account.join_lounge().await;

    fixture.account.wait_for_unsent(&[keys_not_sent(&[myra()])]).await;
    fixture.account.wait_for_published(&[false]).await;
    assert_eq!(fixture.sent.count(), 0);
}

#[tokio::test]
async fn a_device_the_key_cant_be_encrypted_for_is_in_unsent() {
    // Myra's device has no keys on the homeserver.
    let fixture = KeyFixture::in_call_with(&[myra()], Duration::ZERO).await;

    fixture.account.join_lounge().await;

    let call = fixture.account.wait_for_unsent(&[keys_not_sent(&[myra()])]).await;
    assert_eq!(call.unheard, []);
    fixture.account.wait_for_published(&[false]).await;
    assert_eq!(fixture.sent.count(), 0);
}

#[tokio::test]
async fn a_key_request_the_homeserver_refuses_is_sent_at_the_next_change() {
    let fixture = KeyFixture::in_call_with(&[myra()], Duration::ZERO).await;
    let of_myra = fixture.peer(&myra()).await;
    let of_carol = fixture.peer(&carol()).await;
    let refusal = matrix_error(403, "M_FORBIDDEN", "no to-device for you");
    mount_send_to_device_answer(&fixture.account.homeserver.mock, refusal, 1).await;

    fixture.account.join_lounge().await;

    fixture.account.wait_for_unsent(&[keys_not_sent(&[myra()])]).await;
    fixture.account.wait_for_published(&[false]).await;

    fixture.join(&[carol()]);

    let to_myra = fixture.keys_sent_to(&myra(), &of_myra, 1).await;
    let to_carol = fixture.keys_sent_to(&carol(), &of_carol, 1).await;
    assert_eq!(to_myra.iter().map(key_in).collect::<Vec<_>>(), fixture.own_keys());
    assert_eq!(to_carol.iter().map(key_in).collect::<Vec<_>>(), fixture.own_keys());
    fixture.account.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn a_room_update_that_changes_nobody_sends_no_key() {
    let fixture = KeyFixture::in_call_with(&[myra()], Duration::ZERO).await;
    let _of_myra = fixture.peer(&myra()).await;
    let _of_carol = fixture.peer(&carol()).await;
    let refusal = matrix_error(403, "M_FORBIDDEN", "no to-device for you");
    mount_send_to_device_answer(&fixture.account.homeserver.mock, refusal, 2).await;
    fixture.account.join_lounge().await;
    fixture.account.wait_for_unsent(&[keys_not_sent(&[myra()])]).await;
    assert_eq!(fixture.account.requests_to("sendToDevice").await, 1);

    // The room changes, and who is in its call doesn't.
    let syncs = fixture.account.requests_to("sync").await;
    let renamed = fixture.room.clone().with_own_name("Alice of the lounge");
    fixture.account.sync.set(from_ref(&renamed), 1);
    wait_until(async || fixture.account.requests_to("sync").await >= syncs.saturating_add(4)).await;
    assert_eq!(fixture.account.requests_to("sendToDevice").await, 1);

    // Carol joins: the homeserver's second refusal meets this send.
    let with_carol = renamed.in_call_on(&fixture.theirs.url(), &[carol()]);
    fixture.account.sync.set(&[with_carol], 1);
    fixture
        .account
        .wait_for_unsent(&[keys_not_sent(&[myra(), carol()])])
        .await;
    assert_eq!(fixture.account.requests_to("sendToDevice").await, 2);
}

#[tokio::test]
async fn a_key_the_homeserver_gives_no_session_for_is_unsent_because_of_the_refusal() {
    let fixture = KeyFixture::in_call_with(&[myra()], Duration::ZERO).await;
    let _peer = fixture.peer(&myra()).await;
    let claims = Mock::given(method("POST")).and(path_regex("^/_matrix/client/.*/keys/claim$"));
    fixture
        .account
        .answer(claims.respond_with(matrix_error(403, "M_FORBIDDEN", "no keys for you")))
        .await;

    fixture.account.join_lounge().await;

    let refused = CallError::HomeserverFailed {
        server: "example.org".to_owned(),
        code: "M_FORBIDDEN".to_owned(),
        text: "no keys for you".to_owned(),
    };
    fixture
        .account
        .wait_for_unsent(&[keys_not_sent_for(&[myra()], Some(refused))])
        .await;
    fixture.account.wait_for_published(&[false]).await;
    assert_eq!(fixture.sent.count(), 0);
}

#[tokio::test]
async fn an_unencrypted_call_sends_no_key() {
    let theirs = start_token_service().await;
    let room = lounge_room().in_call_on(&theirs.url(), &[myra()]);
    let fixture = KeyFixture::in_room(room, theirs, Duration::ZERO).await;
    let _peer = fixture.peer(&myra()).await;

    fixture.account.join_lounge().await;

    fixture.account.wait_for_published(&[false]).await;
    assert_eq!(fixture.account.wait_for_unsent(&[]).await.unsent, []);
    assert_eq!(fixture.sent.count(), 0);
    assert_eq!(fixture.own_keys(), []);
}
