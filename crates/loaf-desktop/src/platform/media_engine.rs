//! A call's media over `LiveKit`: connects to an SFU, plays what its
//! participants send through `WebRTC`'s own audio device, and decrypts with
//! the keys the core hands over.

use async_trait::async_trait;
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::id::ParticipantIdentity;
use livekit::rtc_engine::EngineError;
use livekit::webrtc::native::frame_cryptor::KeyDerivationAlgorithm;
use livekit::{DisconnectReason, PlatformAudio, Room, RoomError, RoomEvent, RoomOptions};
use livekit_signaling::SignalError;
use loaf_core::ports::media_engine::{MediaConnection, MediaEncryption, MediaEnd, MediaEngine, MediaError, MediaEvent};
use rustls::crypto::aws_lc_rs;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::messages;

/// How many of a sender's ratcheted keys are tried for a frame; Element
/// Call's value, which every sender in a call assumes.
const RATCHET_WINDOW: i32 = 10;

/// How many keys a sender's ring holds: every index a media key can have.
const KEY_RING_SIZE: i32 = 256;

/// The media engine over `LiveKit`'s Rust SDK.
pub struct LiveKitEngine;

#[async_trait]
impl MediaEngine for LiveKitEngine {
    async fn connect(
        &self,
        url: &str,
        token: &str,
        encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError> {
        let keys = (encryption == MediaEncryption::PerSender).then(build_key_provider);
        let mut options = RoomOptions::default();
        options.encryption = keys.clone().map(|key_provider| E2eeOptions {
            encryption_type: EncryptionType::Gcm,
            key_provider,
        });
        choose_tls_backend();
        let (room, events) = Room::connect(url, token, options)
            .await
            .map_err(|error| media_error(&error))?;
        let audio = match open_audio_output() {
            Ok(audio) => audio,
            Err(error) => {
                close(&room).await;
                return Err(error);
            }
        };
        Ok(Box::new(LiveKitConnection {
            room,
            events,
            keys,
            audio,
        }))
    }
}

/// Makes AWS-LC the TLS backend of every rustls connection that names none,
/// `LiveKit`'s websocket among them. The build holds two backends (AWS-LC
/// and ring), and rustls panics when asked to pick between them.
fn choose_tls_backend() {
    // Fails when a backend is chosen already, which then stays.
    drop(aws_lc_rs::default_provider().install_default());
}

/// Turns `WebRTC`'s audio device on, which plays every subscribed track;
/// `LiveKit` turns it off with the last one dropped.
///
/// # Errors
///
/// [`MediaError::NoAudioOutput`] when the device can't be initialised, or
/// lists no output.
fn open_audio_output() -> Result<PlatformAudio, MediaError> {
    let audio = PlatformAudio::new().map_err(|error| MediaError::NoAudioOutput {
        message: error.to_string(),
    })?;
    if audio.playout_devices().next().is_none() {
        return Err(MediaError::NoAudioOutput {
            message: messages::NO_OUTPUT_DEVICE.to_owned(),
        });
    }
    Ok(audio)
}

/// Closes `room`; a room `LiveKit` has closed by itself, as it does when a
/// call ends, is closed already.
async fn close(room: &Room) {
    match room.close().await {
        Ok(()) | Err(RoomError::AlreadyClosed) => {}
        Err(error) => tracing::warn!(%error, "closing the LiveKit room failed"),
    }
}

/// A key provider that derives and ratchets keys as Element Call does:
/// each sender has its own keys, derived with HKDF.
fn build_key_provider() -> KeyProvider {
    KeyProvider::new(KeyProviderOptions {
        ratchet_window_size: RATCHET_WINDOW,
        key_ring_size: KEY_RING_SIZE,
        key_derivation_algorithm: KeyDerivationAlgorithm::HKDF,
        ..KeyProviderOptions::default()
    })
}

/// A `LiveKit` room this device listens in.
struct LiveKitConnection {
    /// The room.
    room: Room,
    /// What happens to the room.
    events: UnboundedReceiver<RoomEvent>,
    /// The senders' keys; `None` for an unencrypted call.
    keys: Option<KeyProvider>,
    /// Keeps `WebRTC`'s audio device on until the connection is left.
    audio: PlatformAudio,
}

#[async_trait]
impl MediaConnection for LiveKitConnection {
    fn set_key(&self, identity: &str, index: u8, key: Vec<u8>) {
        if let Some(keys) = &self.keys {
            let identity = ParticipantIdentity(identity.to_owned());
            if !keys.set_key(&identity, i32::from(index), key) {
                tracing::warn!(%identity, index, "LiveKit refused a media key");
            }
        }
    }

    async fn next_event(&mut self) -> Option<MediaEvent> {
        // Who is in the room and what they publish is passed over.
        loop {
            let event = self.events.recv().await?;
            if matches!(event, RoomEvent::Reconnecting) {
                return Some(MediaEvent::Reconnecting);
            }
            if matches!(event, RoomEvent::Reconnected) {
                return Some(MediaEvent::Reconnected);
            }
            if let RoomEvent::Disconnected { reason } = event {
                // Our own disconnect is no event of the connection's.
                return (reason != DisconnectReason::ClientInitiated).then(|| MediaEvent::Ended(media_end(reason)));
            }
        }
    }

    async fn disconnect(self: Box<Self>) {
        // LiveKit can take a while to close a room; its audio stops now.
        drop(self.audio);
        close(&self.room).await;
    }
}

/// Why `LiveKit` says a room ended, as the core names it. (A function, since
/// both types belong to other crates.)
fn media_end(reason: DisconnectReason) -> MediaEnd {
    match reason {
        DisconnectReason::ParticipantRemoved => MediaEnd::Removed,
        DisconnectReason::RoomDeleted | DisconnectReason::RoomClosed => MediaEnd::Closed,
        DisconnectReason::UnknownReason
        | DisconnectReason::ServerShutdown
        | DisconnectReason::StateMismatch
        | DisconnectReason::JoinFailure
        | DisconnectReason::Migration
        | DisconnectReason::SignalClose
        | DisconnectReason::ConnectionTimeout
        | DisconnectReason::MediaFailure => MediaEnd::Unreachable,
        other @ (DisconnectReason::ClientInitiated
        | DisconnectReason::DuplicateIdentity
        | DisconnectReason::UserUnavailable
        | DisconnectReason::UserRejected
        | DisconnectReason::SipTrunkFailure
        | DisconnectReason::AgentError) => MediaEnd::Other {
            message: format!("{other:?}"),
        },
    }
}

/// Why `LiveKit` couldn't connect, as the core names it: a backend that
/// gave no answer is unreachable, and one that answered, with any HTTP
/// status, is kept in `LiveKit`'s words.
fn media_error(error: &RoomError) -> MediaError {
    match error {
        RoomError::Engine(
            EngineError::Connection(_)
            | EngineError::Signal(SignalError::Connection(_) | SignalError::Timeout(_) | SignalError::Closed),
        ) => MediaError::Unreachable,
        other @ (RoomError::Engine(_)
        | RoomError::Internal(_)
        | RoomError::Rtc(_)
        | RoomError::TrackAlreadyPublished
        | RoomError::AlreadyClosed
        | RoomError::Request { reason: _, message: _ }) => MediaError::Other {
            message: other.to_string(),
        },
    }
}

#[cfg(test)]
mod unit_tests {
    use livekit::rtc_engine::EngineError;
    use livekit::{DisconnectReason, RoomError};
    use livekit_signaling::SignalError;
    use loaf_core::ports::media_engine::{MediaEncryption, MediaEnd, MediaEngine as _, MediaError};
    use tokio::net::TcpListener;

    use super::{LiveKitEngine, media_end, media_error};

    #[test]
    fn a_removal_a_closed_room_and_a_lost_signal_end_differently() {
        assert_eq!(media_end(DisconnectReason::ParticipantRemoved), MediaEnd::Removed);
        assert_eq!(media_end(DisconnectReason::RoomDeleted), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::RoomClosed), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::SignalClose), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::JoinFailure), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::UnknownReason), MediaEnd::Unreachable);
        assert!(matches!(
            media_end(DisconnectReason::DuplicateIdentity),
            MediaEnd::Other { message: _ }
        ));
    }

    #[test]
    fn a_backend_that_refuses_is_kept_in_its_own_words() {
        let refused = RoomError::Engine(EngineError::Signal(SignalError::TokenFormat));
        assert!(matches!(media_error(&refused), MediaError::Other { message: _ }));
        let failing = RoomError::Engine(EngineError::Signal(SignalError::Server(
            http::StatusCode::SERVICE_UNAVAILABLE,
            "draining".to_owned(),
        )));
        assert_eq!(
            media_error(&failing),
            MediaError::Other {
                message: "engine: signal failure: server error: 503 Service Unavailable - draining".to_owned()
            }
        );
        let silent = RoomError::Engine(EngineError::Signal(SignalError::Closed));
        assert_eq!(media_error(&silent), MediaError::Unreachable);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connect_that_reaches_nothing_is_unreachable() {
        let outcome = LiveKitEngine
            .connect("wss://nothing.invalid", "token", MediaEncryption::None)
            .await;
        assert_eq!(outcome.err(), Some(MediaError::Unreachable));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backend_that_hangs_up_during_the_tls_handshake_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let outcome = LiveKitEngine
            .connect(&format!("wss://127.0.0.1:{port}"), "token", MediaEncryption::None)
            .await;
        assert_eq!(outcome.err(), Some(MediaError::Unreachable));
    }
}
