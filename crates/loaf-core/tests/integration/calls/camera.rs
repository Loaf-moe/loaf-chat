//! This device's camera in a call, the pictures the call's people send,
//! and how loud a screen share is heard.

use loaf_core::calls::{
    CameraError, CameraFailures, CameraId, CameraState, NotSeen, Picture, PictureId, PictureKind, PictureSender,
};
use loaf_core::fakes::CameraCall;
use loaf_core::ports::media_engine::{CameraUnsent, MediaPicture};

use super::*;

/// This device's identity on a backend.
const OWN_IDENTITY: &str = "@alice:example.org:DEVICE1";

/// Myra's identity on a backend.
const MYRA_IDENTITY: &str = "@myra:example.org:MYRA";

impl Fixture {
    /// Reads the statuses until the connected call's camera is `camera`.
    async fn wait_for_camera(&self, camera: &CameraState) {
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Active(call) if call.connection == CallConnection::Connected && call.camera == *camera => {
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

    /// Waits until the own connection was told `calls` about the camera,
    /// oldest first.
    async fn wait_for_camera_calls(&self, calls: &[CameraCall]) {
        wait_until(async || {
            self.connection_to(&self.tokens)
                .is_some_and(|connection| connection.camera_calls == calls)
        })
        .await;
    }

    /// Joins the lounge and turns the camera on, which the engine sends.
    async fn join_with_camera_on(&self) {
        self.join_lounge().await;
        self.calls().turn_camera_on();
        self.wait_for_camera(&CameraState::On).await;
    }
}

/// The pictures of the account's call as they are now.
async fn pictures_of(calls: &Calls) -> Vec<Picture> {
    timeout(Duration::from_secs(5), calls.pictures().unwrap().next())
        .await
        .unwrap()
        .unwrap()
}

/// The picture numbered `id` that `identity` sends.
fn sent_by(identity: &str, kind: PictureKind, id: u64) -> MediaPicture {
    MediaPicture {
        identity: identity.to_owned(),
        kind,
        id: PictureId::from(id),
    }
}

#[tokio::test]
async fn turning_the_camera_on_starts_it_on_the_own_backend() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_camera_answers();
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;
    fixture.wait_for_camera(&CameraState::Off { unseen: None }).await;

    fixture.calls().turn_camera_on();

    fixture.wait_for_camera(&CameraState::Starting).await;
    fixture.wait_for_camera_calls(&[CameraCall::Start]).await;
    fixture.emit(&fixture.tokens, MediaEvent::CameraSent);
    fixture.wait_for_camera(&CameraState::On).await;
    assert_eq!(fixture.connected_to(&theirs).await.camera_calls, []);
}

#[tokio::test]
async fn turning_the_camera_off_stops_it() {
    let fixture = account_in_lounge().await;
    fixture.join_with_camera_on().await;

    fixture.calls().turn_camera_off();

    fixture.wait_for_camera(&CameraState::Off { unseen: None }).await;
    assert_eq!(
        fixture.own_connection().camera_calls,
        [CameraCall::Start, CameraCall::Stop]
    );
}

#[tokio::test]
async fn a_join_leaves_the_camera_off_after_a_call_that_had_it_on() {
    let fixture = account_in_lounge().await;
    fixture.join_with_camera_on().await;
    fixture.calls().leave().await;

    fixture.join_lounge().await;

    fixture.wait_for_camera(&CameraState::Off { unseen: None }).await;
    assert_eq!(fixture.own_connection().camera_calls, []);
}

/// The next camera failure the account's calls report.
async fn next_failure(failures: &mut CameraFailures) -> NotSeen {
    timeout(Duration::from_secs(5), failures.next()).await.unwrap().unwrap()
}

/// The built-in camera, held by another app.
fn in_use() -> CameraError {
    CameraError::InUse {
        camera: "FaceTime HD Camera".to_owned(),
    }
}

#[tokio::test]
async fn a_camera_that_cant_be_sent_leaves_the_call_connected_and_the_camera_off() {
    let refused_track = "track limit reached".to_owned();
    let fixture = account_in_lounge().await;
    let host = fixture.tokens.sfu_host();
    let refusals = [
        (
            CameraUnsent::from(CameraError::AccessRefused),
            NotSeen::Camera(CameraError::AccessRefused),
        ),
        (CameraUnsent::from(in_use()), NotSeen::Camera(in_use())),
        (
            CameraUnsent::Unreachable,
            NotSeen::BackendUnreachable { host: host.clone() },
        ),
        (
            CameraUnsent::NotTaken {
                message: refused_track.clone(),
            },
            NotSeen::CameraNotSent {
                host: host.clone(),
                text: refused_track,
            },
        ),
        (CameraUnsent::NotSentAgain, NotSeen::CameraNotSentAgain { host }),
    ];
    fixture.join_lounge().await;

    for (refusal, unseen) in refusals {
        fixture.device.media.refuse_camera(refusal);
        fixture.calls().turn_camera_on();
        fixture
            .wait_for_camera(&CameraState::Off {
                unseen: Some(unseen.clone()),
            })
            .await;
    }

    // The next start that works clears the reason.
    fixture.device.media.allow_camera();
    fixture.calls().turn_camera_on();
    fixture.wait_for_camera(&CameraState::On).await;
}

#[tokio::test]
async fn a_camera_that_fails_twice_for_one_reason_is_reported_twice() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    let mut failures = fixture.calls().camera_failures().unwrap();
    fixture.device.media.refuse_camera(CameraError::NoCamera);

    let no_camera = NotSeen::Camera(CameraError::NoCamera);

    // A press while the camera is being started does nothing, so the
    // second comes after the first has failed.
    fixture.calls().turn_camera_on();
    assert_eq!(next_failure(&mut failures).await, no_camera);
    fixture.calls().turn_camera_on();
    assert_eq!(next_failure(&mut failures).await, no_camera);
}

#[tokio::test]
async fn a_camera_that_stops_giving_frames_is_off() {
    let fixture = account_in_lounge().await;
    fixture.join_with_camera_on().await;
    let mut failures = fixture.calls().camera_failures().unwrap();
    let unplugged = CameraError::Disconnected {
        camera: "FaceTime HD Camera".to_owned(),
    };

    fixture.emit(&fixture.tokens, MediaEvent::CameraNotSent(unplugged.clone().into()));

    let unplugged = NotSeen::Camera(unplugged);
    fixture
        .wait_for_camera(&CameraState::Off {
            unseen: Some(unplugged.clone()),
        })
        .await;
    assert_eq!(next_failure(&mut failures).await, unplugged);
}

#[tokio::test]
async fn a_camera_that_is_off_takes_no_failure() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    fixture.emit(&fixture.tokens, MediaEvent::CameraNotSent(in_use().into()));
    // Taken in before what the connection reports next.
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Pictures(vec![sent_by(OWN_IDENTITY, PictureKind::Camera, 9)]),
    );

    wait_until(async || !pictures_of(&fixture.calls()).await.is_empty()).await;
    fixture.wait_for_camera(&CameraState::Off { unseen: None }).await;
}

#[tokio::test]
async fn turning_the_camera_on_while_the_own_backend_is_down_fails_each_time() {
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
    fixture.wait_for_unsent(&[NotHeard::Backend(unreachable.clone())]).await;
    let mut failures = fixture.calls().camera_failures().unwrap();

    fixture.calls().turn_camera_on();
    fixture.calls().turn_camera_on();

    let down = NotSeen::Backend(unreachable);
    fixture
        .wait_for_camera(&CameraState::Off {
            unseen: Some(down.clone()),
        })
        .await;
    assert_eq!(next_failure(&mut failures).await, down);
    assert_eq!(next_failure(&mut failures).await, down);
}

#[tokio::test]
async fn a_camera_that_waits_for_the_own_backend_is_off_when_it_cant_be_connected() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_connects_to(&fixture.tokens.sfu_host());
    fixture.join_lounge().await;
    fixture.calls().turn_camera_on();
    fixture.wait_for_camera(&CameraState::Starting).await;

    fixture
        .device
        .media
        .fail_connects_to(&fixture.tokens.sfu_host(), MediaError::Unreachable);
    fixture.device.media.release_connects();

    let down = NotSeen::Backend(CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    });
    fixture
        .wait_for_camera(&CameraState::Off {
            unseen: Some(down.clone()),
        })
        .await;
}

#[tokio::test]
async fn a_connection_that_drops_and_comes_back_keeps_the_camera_on() {
    let fixture = account_in_lounge().await;
    fixture.join_with_camera_on().await;

    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    fixture.emit(&fixture.tokens, MediaEvent::Reconnected);

    fixture.wait_for_camera(&CameraState::On).await;
    assert_eq!(fixture.own_connection().camera_calls, [CameraCall::Start]);
}

#[tokio::test]
async fn a_camera_turned_on_before_the_own_backend_connects_starts_once_it_does() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_connects_to(&fixture.tokens.sfu_host());
    fixture.join_lounge().await;

    fixture.calls().turn_camera_on();
    fixture.wait_for_camera(&CameraState::Starting).await;
    fixture.device.media.release_connects();

    fixture.wait_for_camera(&CameraState::On).await;
    assert_eq!(fixture.own_connection().camera_calls, [CameraCall::Start]);
}

#[tokio::test]
async fn turning_the_camera_off_before_the_engine_answers_ends_off() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_camera_answers();
    fixture.join_lounge().await;
    fixture.calls().turn_camera_on();
    fixture.wait_for_camera_calls(&[CameraCall::Start]).await;

    fixture.calls().turn_camera_off();

    fixture
        .wait_for_camera_calls(&[CameraCall::Start, CameraCall::Stop])
        .await;
    // The engine's answer to the start comes after all, and is taken in
    // before what the connection reports next.
    fixture.emit(&fixture.tokens, MediaEvent::CameraSent);
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Pictures(vec![sent_by(OWN_IDENTITY, PictureKind::Camera, 9)]),
    );
    wait_until(async || !pictures_of(&fixture.calls()).await.is_empty()).await;
    let CallStatus::Active(call) = next(&mut fixture.calls().status().unwrap()).await.unwrap() else {
        panic!("the call is over");
    };
    assert_eq!(call.camera, CameraState::Off { unseen: None });
}

#[tokio::test]
async fn the_camera_turned_on_off_and_on_again_ends_on() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_camera_answers();
    fixture.join_lounge().await;

    fixture.calls().turn_camera_on();
    fixture.calls().turn_camera_off();
    fixture.calls().turn_camera_on();

    fixture
        .wait_for_camera_calls(&[CameraCall::Start, CameraCall::Stop, CameraCall::Start])
        .await;
    // The connection, asked to start last, answers once.
    fixture.emit(&fixture.tokens, MediaEvent::CameraSent);
    fixture.wait_for_camera(&CameraState::On).await;
}

#[tokio::test]
async fn a_call_that_ends_by_itself_stops_the_camera() {
    let fixture = account_in_lounge().await;
    fixture.join_with_camera_on().await;
    // As for an account that was kicked.
    fixture
        .call_homeserver
        .refuse_membership("M_FORBIDDEN", "not in the room");

    fixture.sync.set(&[lounge_room().left()], 1);

    assert_eq!(fixture.wait_for_end().await, CallError::LeftRoom);
    assert_eq!(
        fixture.own_connection().camera_calls,
        [CameraCall::Start, CameraCall::Stop]
    );
}

#[tokio::test]
async fn leaving_while_the_camera_starts_stops_it() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_camera_answers();
    fixture.join_lounge().await;
    fixture.calls().turn_camera_on();
    fixture.wait_for_camera_calls(&[CameraCall::Start]).await;

    fixture.calls().leave().await;

    fixture
        .wait_for_camera_calls(&[CameraCall::Start, CameraCall::Stop])
        .await;
}

#[tokio::test]
async fn pictures_follow_the_connections() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    assert_eq!(pictures_of(&fixture.calls()).await, []);
    fixture.wait_for_connection_to(&theirs).await;
    fixture.wait_for_connection_to(&fixture.tokens).await;

    fixture.emit(
        &theirs,
        MediaEvent::Pictures(vec![
            sent_by(MYRA_IDENTITY, PictureKind::Camera, 1),
            sent_by(MYRA_IDENTITY, PictureKind::Screen { paused: false }, 2),
        ]),
    );
    fixture.emit(
        &fixture.tokens,
        MediaEvent::Pictures(vec![sent_by(OWN_IDENTITY, PictureKind::Camera, 3)]),
    );

    let alice = UserId::try_from("@alice:example.org").unwrap();
    let all = [
        Picture {
            user: alice,
            kind: PictureKind::Camera,
            id: PictureId::from(3),
            sender: PictureSender::ThisDevice,
        },
        Picture {
            user: myra_id(),
            kind: PictureKind::Camera,
            id: PictureId::from(1),
            sender: PictureSender::AnotherDevice,
        },
        Picture {
            user: myra_id(),
            kind: PictureKind::Screen { paused: false },
            id: PictureId::from(2),
            sender: PictureSender::AnotherDevice,
        },
    ];
    wait_until(async || pictures_of(&fixture.calls()).await == all).await;

    fixture.calls().leave().await;

    assert_eq!(pictures_of(&fixture.calls()).await, []);
}

#[tokio::test]
async fn a_share_is_heard_at_its_own_level_apart_from_its_persons_volume() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;
    let share_on = |service: &TokenService| {
        let connection = fixture.connection_to(service)?;
        connection
            .share_volumes
            .iter()
            .find(|(identity, _)| identity == MYRA_IDENTITY)
            .map(|&(_, volume)| volume)
    };
    wait_until(async || share_on(&theirs) == Some(played(100, 100))).await;

    fixture
        .calls()
        .set_volume_of(&myra_id(), PersonVolume::try_from(150).unwrap());
    wait_until(async || volume_on(&fixture.connected_to(&theirs).await, MYRA_IDENTITY) == Some(played(100, 150))).await;
    assert_eq!(share_on(&theirs), Some(played(100, 100)));

    fixture
        .calls()
        .set_share_volume_of(&myra_id(), PersonVolume::try_from(50).unwrap());

    // The call says so, for whatever shows the level.
    let half = PersonVolume::try_from(50).unwrap();
    let mut statuses = fixture.calls().status().unwrap();
    loop {
        match next(&mut statuses).await.unwrap() {
            CallStatus::Active(call) if call.share_volume_of(&myra_id()) == half => break,
            CallStatus::None
            | CallStatus::Active(_)
            | CallStatus::Ended {
                room: _,
                error: _,
                during: _,
            } => {}
        }
    }
    // Every connection is told, as with a person's volume.
    wait_until(async || {
        share_on(&theirs) == Some(played(100, 50)) && share_on(&fixture.tokens) == Some(played(100, 50))
    })
    .await;
    assert_eq!(
        volume_on(&fixture.connected_to(&theirs).await, MYRA_IDENTITY),
        Some(played(100, 150))
    );
    fixture.calls().set_playback_volume(Volume::try_from(50).unwrap());
    wait_until(async || share_on(&theirs) == Some(played(50, 50))).await;
}

#[tokio::test]
async fn a_shares_level_is_as_sent_again_in_the_next_call() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.join_lounge().await;
    let half = PersonVolume::try_from(50).unwrap();
    fixture.calls().set_share_volume_of(&myra_id(), half);
    wait_until(async || {
        matches!(
            next(&mut fixture.calls().status().unwrap()).await,
            Some(CallStatus::Active(call)) if call.share_volume_of(&myra_id()) == half
        )
    })
    .await;

    fixture.calls().leave().await;
    fixture.join_lounge().await;

    let CallStatus::Active(call) = next(&mut fixture.calls().status().unwrap()).await.unwrap() else {
        panic!("the call is over");
    };
    assert_eq!(call.share_volume_of(&myra_id()), PersonVolume::try_from(100).unwrap());
}

/// The camera named `name`.
fn camera_named(name: &str) -> CameraChoice {
    CameraChoice::Camera(CameraId::from(name.to_owned()))
}

#[tokio::test]
async fn the_chosen_camera_reaches_the_engine_and_outlasts_the_session() {
    let mut fixture = account_in_lounge().await;

    fixture.calls().choose_camera(camera_named("Studio Display Camera"));

    assert_eq!(
        fixture.device.media.chosen_camera(),
        camera_named("Studio Display Camera")
    );
    let signed_in = account(&fixture.core).unwrap();
    wait_until(async || are_call_settings_kept(&signed_in).await).await;
    quit(fixture.core).await;
    // The app starts again with an engine that was told nothing.
    fixture.device.media = FakeMediaEngine::new();
    fixture.core = fixture.device.launch().await;

    assert_eq!(
        settings_of(&fixture.calls()).await.camera,
        camera_named("Studio Display Camera")
    );
    assert_eq!(
        fixture.device.media.chosen_camera(),
        camera_named("Studio Display Camera")
    );
}
