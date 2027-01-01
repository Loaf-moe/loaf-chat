//! This device's screen share in a call.

use loaf_core::calls::{
    CameraState, NotShared, ScreenSharing, ShareCursor, ShareError, ShareFailure, ShareFailures, ShareFrameRate,
    SharePhase, ShareQuality, ShareResolution, ShareShowing, ShareSound, ShareState, ShareStep, SharedContent,
    Unshareable,
};
use loaf_core::fakes::ShareCall;
use loaf_core::ports::media_engine::ShareUnsent;

use super::*;

impl Fixture {
    /// Reads the statuses until the connected call's share is `share`.
    async fn wait_for_share(&self, share: &ShareState) {
        let mut statuses = self.calls().status().unwrap();
        loop {
            match next(&mut statuses).await.unwrap() {
                CallStatus::Active(call) if call.connection == CallConnection::Connected && call.share == *share => {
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

    /// Waits until the own connection was told `calls` about the share,
    /// oldest first.
    async fn wait_for_share_calls(&self, calls: &[ShareCall]) {
        wait_until(async || {
            self.connection_to(&self.tokens)
                .is_some_and(|connection| connection.share_calls == calls)
        })
        .await;
    }

    /// Joins the lounge and shares the screen, which the engine sends.
    async fn join_sharing(&self) {
        self.join_lounge().await;
        self.calls().share_screen();
        self.wait_for_share(&sent()).await;
    }
}

/// A share that is sent and says nothing of what it shows.
fn sent() -> ShareState {
    ShareState::On {
        showing: ShareShowing::default(),
        paused: false,
    }
}

/// A share that is paused and says nothing of what it shows.
fn paused() -> ShareState {
    ShareState::On {
        showing: ShareShowing::default(),
        paused: true,
    }
}

/// What a share of the window titled `title` shows.
fn window(title: &str, on_screen: bool, source_fits: bool) -> ShareShowing {
    ShareShowing {
        content: SharedContent::Window {
            title: title.to_owned(),
            on_screen,
        },
        source_fits,
    }
}

/// The next share failure the account's calls report.
async fn next_failure(failures: &mut ShareFailures) -> ShareFailure {
    timeout(Duration::from_secs(5), failures.next()).await.unwrap().unwrap()
}

/// The failure of a share that was starting, for `why`.
fn while_starting(why: NotShared) -> ShareFailure {
    ShareFailure {
        why,
        during: SharePhase::Starting,
    }
}

/// The failure of a share that was sent, for `why`.
fn while_running(why: NotShared) -> ShareFailure {
    ShareFailure {
        why,
        during: SharePhase::Running,
    }
}

/// A capture the system failed at `step`.
fn failed_at(step: ShareStep) -> ShareError {
    ShareError::Failed {
        step,
        domain: "com.apple.ScreenCaptureKit.SCStreamErrorDomain".to_owned(),
        code: -3801,
        text: "The stream failed".to_owned(),
    }
}

#[tokio::test]
async fn sharing_the_screen_starts_the_share_on_the_own_backend() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&theirs).await;
    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;

    fixture.calls().share_screen();

    fixture.wait_for_share(&ShareState::Starting).await;
    fixture.wait_for_share_calls(&[ShareCall::Start]).await;
    fixture.emit(&fixture.tokens, MediaEvent::ShareSent);
    fixture.wait_for_share(&sent()).await;
    assert_eq!(fixture.connected_to(&theirs).await.share_calls, []);
}

#[tokio::test]
async fn stopping_the_share_stops_it() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.calls().stop_sharing();

    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
    assert_eq!(
        fixture.own_connection().share_calls,
        [ShareCall::Start, ShareCall::Stop]
    );
}

#[tokio::test]
async fn sharing_something_else_asks_again_and_the_share_goes_on() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.calls().share_something_else();

    fixture
        .wait_for_share_calls(&[ShareCall::Start, ShareCall::PickAgain])
        .await;
    fixture.wait_for_share(&sent()).await;
}

#[tokio::test]
async fn pausing_a_sent_share_pauses_it_on_the_own_backend() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.calls().pause_share();

    fixture.wait_for_share(&paused()).await;
    fixture
        .wait_for_share_calls(&[ShareCall::Start, ShareCall::Pause])
        .await;
}

#[tokio::test]
async fn resuming_a_paused_share_sends_it_again() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.calls().pause_share();
    fixture.wait_for_share(&paused()).await;

    fixture.calls().resume_share();

    fixture.wait_for_share(&sent()).await;
    fixture
        .wait_for_share_calls(&[ShareCall::Start, ShareCall::Pause, ShareCall::Resume])
        .await;
}

#[tokio::test]
async fn pausing_a_share_that_isnt_sent_does_nothing() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;

    fixture.calls().pause_share();
    fixture.calls().share_screen();
    fixture.calls().pause_share();

    fixture.wait_for_share(&ShareState::Starting).await;
    assert_eq!(fixture.own_connection().share_calls, [ShareCall::Start]);
}

#[tokio::test]
async fn sharing_something_else_keeps_the_share_paused() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.calls().pause_share();

    fixture.calls().share_something_else();

    fixture
        .wait_for_share_calls(&[ShareCall::Start, ShareCall::Pause, ShareCall::PickAgain])
        .await;
    fixture.wait_for_share(&paused()).await;
}

#[tokio::test]
async fn a_share_started_again_after_a_pause_is_not_paused() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.calls().pause_share();
    fixture.wait_for_share(&paused()).await;
    fixture.calls().stop_sharing();
    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;

    fixture.calls().share_screen();

    fixture.wait_for_share(&sent()).await;
}

#[tokio::test]
async fn a_sent_share_shows_what_the_engine_says_it_shows() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.emit(&fixture.tokens, MediaEvent::ShareShowing(window("notes", true, true)));

    fixture
        .wait_for_share(&ShareState::On {
            showing: window("notes", true, true),
            paused: false,
        })
        .await;
}

#[tokio::test]
async fn what_a_share_shows_before_it_is_sent_is_what_it_shows_once_sent() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share_calls(&[ShareCall::Start]).await;

    fixture.emit(&fixture.tokens, MediaEvent::ShareShowing(window("notes", false, false)));
    fixture.emit(&fixture.tokens, MediaEvent::ShareSent);

    fixture
        .wait_for_share(&ShareState::On {
            showing: window("notes", false, false),
            paused: false,
        })
        .await;
}

#[tokio::test]
async fn a_share_started_again_shows_nothing_of_the_last_one() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.emit(&fixture.tokens, MediaEvent::ShareShowing(window("notes", true, false)));
    fixture
        .wait_for_share(&ShareState::On {
            showing: window("notes", true, false),
            paused: false,
        })
        .await;
    fixture.calls().stop_sharing();
    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;

    fixture.calls().share_screen();

    fixture.wait_for_share(&sent()).await;
}

#[tokio::test]
async fn sharing_something_else_with_nothing_shared_asks_nothing() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;

    fixture.calls().share_something_else();
    fixture.calls().share_screen();
    fixture.calls().share_something_else();

    fixture.wait_for_share(&ShareState::Starting).await;
    assert_eq!(fixture.own_connection().share_calls, [ShareCall::Start]);
}

#[tokio::test]
async fn a_share_the_person_ended_outside_the_app_is_off_with_no_failure() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    let mut failures = fixture.calls().share_failures().unwrap();

    fixture.emit(&fixture.tokens, MediaEvent::ShareEnded);

    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
    // The next failure reported is the one caused below: the end was none.
    fixture.device.media.refuse_share(failed_at(ShareStep::Start));
    fixture.calls().share_screen();
    assert_eq!(
        next_failure(&mut failures).await,
        while_starting(NotShared::Capture(failed_at(ShareStep::Start)))
    );
}

#[tokio::test]
async fn a_picker_closed_with_nothing_picked_leaves_the_share_off() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share(&ShareState::Starting).await;

    fixture.emit(&fixture.tokens, MediaEvent::ShareEnded);

    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
}

#[tokio::test]
async fn a_share_that_cant_be_sent_leaves_the_call_connected_and_the_share_off() {
    let refused_track = "track limit reached".to_owned();
    let fixture = account_in_lounge().await;
    let host = fixture.tokens.sfu_host();
    let refusals = [
        (
            ShareUnsent::from(failed_at(ShareStep::Pick)),
            NotShared::Capture(failed_at(ShareStep::Pick)),
        ),
        (
            ShareUnsent::Unreachable,
            NotShared::BackendUnreachable { host: host.clone() },
        ),
        (
            ShareUnsent::NotTaken {
                message: refused_track.clone(),
            },
            NotShared::ShareNotSent {
                host: host.clone(),
                text: refused_track,
            },
        ),
        (ShareUnsent::NotSentAgain, NotShared::ShareNotSentAgain { host }),
    ];
    fixture.join_lounge().await;

    for (refusal, unshared) in refusals {
        fixture.device.media.refuse_share(refusal);
        fixture.calls().share_screen();
        fixture
            .wait_for_share(&ShareState::Off {
                unshared: Some(while_starting(unshared)),
            })
            .await;
    }

    // The next start that works clears the reason.
    fixture.device.media.allow_share();
    fixture.calls().share_screen();
    fixture.wait_for_share(&sent()).await;
}

#[tokio::test]
async fn a_share_the_system_stops_is_off_and_reported() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    let mut failures = fixture.calls().share_failures().unwrap();
    let stopped = failed_at(ShareStep::Capture);

    fixture.emit(&fixture.tokens, MediaEvent::ShareNotSent(stopped.clone().into()));

    let stopped = while_running(NotShared::Capture(stopped));
    fixture
        .wait_for_share(&ShareState::Off {
            unshared: Some(stopped.clone()),
        })
        .await;
    assert_eq!(next_failure(&mut failures).await, stopped);
}

#[tokio::test]
async fn a_share_that_is_off_takes_no_failure() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.calls().stop_sharing();
    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;

    fixture.emit(
        &fixture.tokens,
        MediaEvent::ShareNotSent(failed_at(ShareStep::Capture).into()),
    );
    // Taken in before what the connection reports next.
    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    fixture.emit(&fixture.tokens, MediaEvent::Reconnected);

    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
}

#[tokio::test]
async fn sharing_while_the_own_backend_is_down_fails_each_time() {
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
    let mut failures = fixture.calls().share_failures().unwrap();

    fixture.calls().share_screen();
    fixture.calls().share_screen();

    let down = while_starting(NotShared::Backend(unreachable));
    fixture
        .wait_for_share(&ShareState::Off {
            unshared: Some(down.clone()),
        })
        .await;
    assert_eq!(next_failure(&mut failures).await, down);
    assert_eq!(next_failure(&mut failures).await, down);
}

#[tokio::test]
async fn a_share_that_waits_for_the_own_backend_is_off_when_it_cant_be_connected() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_connects_to(&fixture.tokens.sfu_host());
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share(&ShareState::Starting).await;

    fixture
        .device
        .media
        .fail_connects_to(&fixture.tokens.sfu_host(), MediaError::Unreachable);
    fixture.device.media.release_connects();

    let down = while_starting(NotShared::Backend(CallError::BackendUnreachable {
        host: fixture.tokens.sfu_host(),
    }));
    fixture
        .wait_for_share(&ShareState::Off {
            unshared: Some(down.clone()),
        })
        .await;
}

#[tokio::test]
async fn a_share_asked_for_before_the_own_backend_connects_starts_once_it_does() {
    let theirs = start_token_service().await;
    let fixture = account_in(lounge_room().in_call_on(&theirs.url(), &[myra()])).await;
    fixture.device.media.hold_connects_to(&fixture.tokens.sfu_host());
    fixture.join_lounge().await;

    fixture.calls().share_screen();
    fixture.wait_for_share(&ShareState::Starting).await;
    fixture.device.media.release_connects();

    fixture.wait_for_share(&sent()).await;
    assert_eq!(fixture.own_connection().share_calls, [ShareCall::Start]);
}

#[tokio::test]
async fn a_connection_that_drops_and_comes_back_keeps_the_share_on() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    fixture.emit(&fixture.tokens, MediaEvent::Reconnected);

    fixture.wait_for_share(&sent()).await;
    assert_eq!(fixture.own_connection().share_calls, [ShareCall::Start]);
}

#[tokio::test]
async fn stopping_the_share_while_the_person_picks_ends_off() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share_calls(&[ShareCall::Start]).await;

    fixture.calls().stop_sharing();

    fixture.wait_for_share_calls(&[ShareCall::Start, ShareCall::Stop]).await;
    // The engine's answer to the start arrives once the share was stopped,
    // and is taken in before what the connection reports next.
    fixture.emit(&fixture.tokens, MediaEvent::ShareSent);
    fixture.emit(&fixture.tokens, MediaEvent::Reconnecting);
    wait_for_connection(&mut fixture.calls().status().unwrap(), CallConnection::Reconnecting).await;
    fixture.emit(&fixture.tokens, MediaEvent::Reconnected);
    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
    // The share that started is stopped.
    fixture
        .wait_for_share_calls(&[ShareCall::Start, ShareCall::Stop, ShareCall::Stop])
        .await;
}

#[tokio::test]
async fn a_second_press_while_the_person_picks_asks_once() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share_calls(&[ShareCall::Start]).await;

    fixture.calls().share_screen();
    // Taken in before the stop below.
    fixture.calls().stop_sharing();

    fixture.wait_for_share_calls(&[ShareCall::Start, ShareCall::Stop]).await;
}

#[tokio::test]
async fn the_camera_and_the_share_are_sent_together() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;

    fixture.calls().turn_camera_on();

    let mut statuses = fixture.calls().status().unwrap();
    wait_until(async || {
        matches!(
            next(&mut statuses).await.unwrap(),
            CallStatus::Active(call) if call.camera == CameraState::On && call.share == sent()
        )
    })
    .await;
}

#[tokio::test]
async fn a_call_that_ends_by_itself_stops_the_share() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    // As for an account that was kicked.
    fixture
        .call_homeserver
        .refuse_membership("M_FORBIDDEN", "not in the room");

    fixture.sync.set(&[lounge_room().left()], 1);

    assert_eq!(fixture.wait_for_end().await, CallError::LeftRoom);
    assert_eq!(
        fixture.own_connection().share_calls,
        [ShareCall::Start, ShareCall::Stop]
    );
}

#[tokio::test]
async fn leaving_while_the_person_picks_stops_the_share() {
    let fixture = account_in_lounge().await;
    fixture.device.media.hold_share_answers();
    fixture.join_lounge().await;
    fixture.calls().share_screen();
    fixture.wait_for_share_calls(&[ShareCall::Start]).await;

    fixture.calls().leave().await;

    fixture.wait_for_share_calls(&[ShareCall::Start, ShareCall::Stop]).await;
}

#[tokio::test]
async fn a_join_shares_nothing_after_a_call_that_shared() {
    let fixture = account_in_lounge().await;
    fixture.join_sharing().await;
    fixture.calls().leave().await;

    fixture.join_lounge().await;

    fixture.wait_for_share(&ShareState::Off { unshared: None }).await;
    assert_eq!(fixture.own_connection().share_calls, []);
}

#[tokio::test]
async fn the_share_resolution_and_frame_rate_reach_the_engine_and_outlast_the_session() {
    let mut fixture = account_in_lounge().await;
    let chosen = ShareQuality {
        resolution: ShareResolution::P1440,
        frame_rate: ShareFrameRate::Fps60,
        cursor: ShareCursor::Shown,
        sound: ShareSound::Sent,
    };

    fixture.calls().set_share_resolution(ShareResolution::P1440);
    fixture.calls().set_share_frame_rate(ShareFrameRate::Fps60);

    assert_eq!(fixture.device.media.share_quality(), chosen);
    let signed_in = account(&fixture.core).unwrap();
    wait_until(async || are_call_settings_kept(&signed_in).await).await;
    quit(fixture.core).await;
    // The app starts again with an engine that was told nothing.
    fixture.device.media = FakeMediaEngine::new();
    fixture.core = fixture.device.launch().await;

    assert_eq!(settings_of(&fixture.calls()).await.share, chosen);
    assert_eq!(fixture.device.media.share_quality(), chosen);
}

#[tokio::test]
async fn a_hidden_share_cursor_reaches_the_engine_and_outlasts_the_session() {
    let mut fixture = account_in_lounge().await;

    fixture.calls().set_share_cursor(ShareCursor::Hidden);

    assert_eq!(fixture.device.media.share_quality().cursor, ShareCursor::Hidden);
    let signed_in = account(&fixture.core).unwrap();
    wait_until(async || are_call_settings_kept(&signed_in).await).await;
    quit(fixture.core).await;
    // The app starts again with an engine that was told nothing.
    fixture.device.media = FakeMediaEngine::new();
    fixture.core = fixture.device.launch().await;

    assert_eq!(settings_of(&fixture.calls()).await.share.cursor, ShareCursor::Hidden);
    assert_eq!(fixture.device.media.share_quality().cursor, ShareCursor::Hidden);
}

#[tokio::test]
async fn share_sound_turned_off_reaches_the_engine_and_outlasts_the_session() {
    let mut fixture = account_in_lounge().await;

    fixture.calls().set_share_sound(ShareSound::Off);

    assert_eq!(fixture.device.media.share_quality().sound, ShareSound::Off);
    let signed_in = account(&fixture.core).unwrap();
    wait_until(async || are_call_settings_kept(&signed_in).await).await;
    quit(fixture.core).await;
    // The app starts again with an engine that was told nothing.
    fixture.device.media = FakeMediaEngine::new();
    fixture.core = fixture.device.launch().await;

    assert_eq!(settings_of(&fixture.calls()).await.share.sound, ShareSound::Off);
    assert_eq!(fixture.device.media.share_quality().sound, ShareSound::Off);
}

#[tokio::test]
async fn whether_the_screen_can_be_shared_is_the_engines_answer() {
    let fixture = account_in_lounge().await;
    assert_eq!(fixture.calls().screen_sharing(), ScreenSharing::Available);

    for why in [
        Unshareable::NoX11Session,
        Unshareable::NoXExtension {
            name: "DAMAGE".to_owned(),
        },
        Unshareable::NoGpuExport,
        Unshareable::NoEncoder {
            device: "/dev/dri/renderD128".to_owned(),
        },
        Unshareable::XServer {
            failure: "X11 Setup: its screen is 30 bits deep, and only 24 is captured".to_owned(),
        },
    ] {
        fixture.device.media.forbid_screen_sharing(why.clone());

        assert_eq!(fixture.calls().screen_sharing(), ScreenSharing::Unavailable(why));
    }
}

#[tokio::test]
async fn the_screen_isnt_shared_once_the_account_signed_out() {
    let fixture = account_in_lounge().await;
    let calls = fixture.calls();

    account(&fixture.core).unwrap().sign_out().await;

    assert_eq!(
        calls.screen_sharing(),
        ScreenSharing::Unavailable(Unshareable::SignedOut)
    );
}
