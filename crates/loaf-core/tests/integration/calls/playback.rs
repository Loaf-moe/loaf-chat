//! Whether this device plays the call's sound, and sends its microphone,
//! through the blips the media engine gets over on its own.

use loaf_core::calls::Playback;

use super::*;

/// Reads the statuses until a connected call's playback is `playback`, and
/// returns the call.
async fn wait_for_playback(fixture: &Fixture, playback: &Playback) -> Call {
    let mut statuses = fixture.calls().status().unwrap();
    loop {
        match next(&mut statuses).await.unwrap() {
            CallStatus::Active(call) if call.connection == CallConnection::Connected && call.playback == *playback => {
                return call;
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

/// What the engine says when it can't play.
const fn lost() -> MediaEvent {
    MediaEvent::PlaybackLost
}

/// The call's playback once `lost` was reported.
const fn lost_playback() -> Playback {
    Playback::Lost
}

#[tokio::test]
async fn a_call_plays_its_sound_from_the_start() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;

    wait_for_playback(&fixture, &Playback::Playing).await;
}

#[tokio::test]
async fn playback_the_engine_lost_shows_while_the_call_goes_on() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;

    fixture.emit(&fixture.tokens, lost());

    let call = wait_for_playback(&fixture, &lost_playback()).await;
    assert_eq!(call.unsent, []);
    assert!(!fixture.own_connection().disconnected);
}

#[tokio::test]
async fn playback_that_comes_back_is_playing_again() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.emit(&fixture.tokens, lost());
    wait_for_playback(&fixture, &lost_playback()).await;

    fixture.emit(&fixture.tokens, MediaEvent::PlaybackBack);

    wait_for_playback(&fixture, &Playback::Playing).await;
}

#[tokio::test]
async fn playback_lost_on_one_backend_stays_lost_until_that_one_is_back() {
    let first = start_token_service().await;
    let second = start_token_service().await;
    let room = lounge_room()
        .in_call_on(&first.url(), &[myra()])
        .in_call_on(&second.url(), &[carol()]);
    let fixture = account_in(room).await;
    fixture.join_lounge().await;
    fixture.wait_for_connection_to(&first).await;
    fixture.wait_for_connection_to(&second).await;
    fixture.emit(&second, lost());
    wait_for_playback(&fixture, &lost_playback()).await;
    let mut statuses = fixture.calls().status().unwrap();

    fixture.emit(&first, MediaEvent::PlaybackBack);
    fixture.emit(&first, MediaEvent::Reconnecting);
    wait_for_connection(&mut statuses, CallConnection::Reconnecting).await;
    fixture.emit(&first, MediaEvent::Reconnected);
    let back = loop {
        match next(&mut statuses).await.unwrap() {
            CallStatus::Active(call) if call.connection == CallConnection::Connected => break call,
            CallStatus::Active(_) => {}
            CallStatus::Ended {
                room: _,
                error,
                during: _,
            } => panic!("the call ended: {error}"),
            CallStatus::None => panic!("the account is in no call"),
        }
    };
    assert_eq!(back.playback, lost_playback());

    fixture.emit(&second, MediaEvent::PlaybackBack);
    wait_for_playback(&fixture, &Playback::Playing).await;
}

#[tokio::test]
async fn a_microphone_that_dropped_out_is_unheard_while_the_call_goes_on() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;

    fixture.emit(&fixture.tokens, MediaEvent::MicrophoneInterrupted);

    fixture.wait_for_unsent(&[NotHeard::MicrophoneInterrupted]).await;
    assert!(!fixture.own_connection().disconnected);
}

#[tokio::test]
async fn a_microphone_back_after_dropping_out_is_heard_again() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    fixture.emit(&fixture.tokens, MediaEvent::MicrophoneInterrupted);
    fixture.wait_for_unsent(&[NotHeard::MicrophoneInterrupted]).await;

    fixture.emit(&fixture.tokens, MediaEvent::MicrophoneSent);

    fixture.wait_for_unsent(&[]).await;
}

#[tokio::test]
async fn inputs_changing_while_the_microphone_dropped_out_leave_it_to_the_engine() {
    let fixture = account_in_lounge().await;
    fixture.join_lounge().await;
    fixture.wait_for_published(&[false]).await;
    fixture.emit(&fixture.tokens, MediaEvent::MicrophoneInterrupted);
    fixture.wait_for_unsent(&[NotHeard::MicrophoneInterrupted]).await;

    fixture.emit(&fixture.tokens, MediaEvent::InputsChanged);
    // Taken in after the inputs' change, so that one was taken in too.
    fixture.emit(&fixture.tokens, lost());
    let call = wait_for_playback(&fixture, &lost_playback()).await;

    assert_eq!(call.unsent, [NotHeard::MicrophoneInterrupted]);
    assert_eq!(fixture.own_connection().published, [false], "published once");
}
