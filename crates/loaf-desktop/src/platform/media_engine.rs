//! A call's media over LiveKit: connects to an SFU, plays what its
//! participants send through WebRTC's own audio device, and decrypts with
//! the keys the core hands over.

use async_trait::async_trait;
use livekit::e2ee::key_provider::{KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::id::ParticipantIdentity;
use livekit::webrtc::native::frame_cryptor::KeyDerivationAlgorithm;
use livekit::{DisconnectReason, PlatformAudio, Room, RoomError, RoomEvent, RoomOptions};
use livekit::rtc_engine::EngineError;
use livekit_signaling::SignalError;
use loaf_core::ports::media_engine::{MediaConnection, MediaEngine, MediaEnd, MediaError, MediaEvent};
use tokio::sync::mpsc::UnboundedReceiver;

/// How many of a sender's ratcheted keys are tried for a frame; Element
/// Call's value, which every sender in a call assumes.
const RATCHET_WINDOW: i32 = 10;

/// How many keys a sender's ring holds: every index a media key can have.
const KEY_RING_SIZE: i32 = 256;

/// The media engine over LiveKit's Rust SDK.
pub struct LiveKitEngine;

#[async_trait]
impl MediaEngine for LiveKitEngine {
    async fn connect(&self, url: &str, token: &str, encrypted: bool) -> Result<Box<dyn MediaConnection>, MediaError> {
        // Turns WebRTC's audio device on, which plays every subscribed
        // track; LiveKit turns it off with the last one dropped.
        let audio = PlatformAudio::new().map_err(|error| MediaError::Other {
            message: error.to_string(),
        })?;
        let keys = encrypted.then(build_key_provider);
        let mut options = RoomOptions::default();
        options.encryption = keys.clone().map(|key_provider| E2eeOptions {
            encryption_type: EncryptionType::Gcm,
            key_provider,
        });
        let (room, events) = Room::connect(url, token, options)
            .await
            .map_err(|error| media_error(&error))?;
        Ok(Box::new(LiveKitConnection {
            room,
            events,
            keys,
            _audio: audio,
        }))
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

/// A LiveKit room this device listens in.
struct LiveKitConnection {
    /// The room.
    room: Room,
    /// What happens to the room.
    events: UnboundedReceiver<RoomEvent>,
    /// The senders' keys; `None` for an unencrypted call.
    keys: Option<KeyProvider>,
    /// Keeps WebRTC's audio device on while the room is held.
    _audio: PlatformAudio,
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
        loop {
            match self.events.recv().await? {
                RoomEvent::Reconnecting => return Some(MediaEvent::Reconnecting),
                RoomEvent::Reconnected => return Some(MediaEvent::Reconnected),
                // Our own disconnect is no event of the connection's.
                RoomEvent::Disconnected {
                    reason: DisconnectReason::ClientInitiated,
                } => return None,
                RoomEvent::Disconnected { reason } => return Some(MediaEvent::Ended(media_end(reason))),
                _ => {}
            }
        }
    }

    async fn disconnect(self: Box<Self>) {
        if let Err(error) = self.room.close().await {
            tracing::warn!(%error, "closing the LiveKit room failed");
        }
    }
}

/// Why LiveKit says a room ended, as the core names it. (A function, since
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
        other => MediaEnd::Other(format!("{other:?}")),
    }
}

/// Why LiveKit couldn't connect, as the core names it: a backend that
/// gave no usable answer is unreachable, and one that answered with a
/// refusal is kept in LiveKit's words.
fn media_error(error: &RoomError) -> MediaError {
    match error {
        RoomError::Engine(EngineError::Connection(_))
        | RoomError::Engine(EngineError::Signal(
            SignalError::Connection(_)
            | SignalError::Timeout(_)
            | SignalError::Handshake { .. }
            | SignalError::Server(..)
            | SignalError::Closed,
        )) => MediaError::Unreachable,
        other => MediaError::Other {
            message: other.to_string(),
        },
    }
}


#[cfg(test)]
mod unit_tests {
    use livekit::rtc_engine::EngineError;
    use livekit_signaling::SignalError;
    use livekit::{DisconnectReason, RoomError};
    use loaf_core::ports::media_engine::{MediaEnd, MediaEngine as _, MediaError};

    use super::{LiveKitEngine, media_end, media_error};

    #[test]
    fn a_removal_a_closed_room_and_a_lost_signal_end_differently() {
        assert_eq!(media_end(DisconnectReason::ParticipantRemoved), MediaEnd::Removed);
        assert_eq!(media_end(DisconnectReason::RoomDeleted), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::RoomClosed), MediaEnd::Closed);
        assert_eq!(media_end(DisconnectReason::SignalClose), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::JoinFailure), MediaEnd::Unreachable);
        assert_eq!(media_end(DisconnectReason::UnknownReason), MediaEnd::Unreachable);
        assert!(matches!(media_end(DisconnectReason::DuplicateIdentity), MediaEnd::Other(_)));
    }

    #[test]
    fn a_backend_that_refuses_is_kept_in_its_own_words() {
        let refused = RoomError::Engine(EngineError::Signal(SignalError::TokenFormat));
        assert!(matches!(media_error(&refused), MediaError::Other { .. }));
        let silent = RoomError::Engine(EngineError::Signal(SignalError::Closed));
        assert_eq!(media_error(&silent), MediaError::Unreachable);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connect_that_reaches_nothing_is_unreachable() {
        let outcome = LiveKitEngine.connect("wss://nothing.invalid", "token", false).await;
        assert_eq!(outcome.err(), Some(MediaError::Unreachable));
    }
}
