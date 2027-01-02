//! The media engine of a build that carries no calls, as Windows's is for
//! now: it connects to nothing, and no picture has a frame.

use async_trait::async_trait;
#[cfg(target_os = "windows")]
use loaf_core::calls::PictureId;
use loaf_core::calls::{
    AudioDevices, AudioDevicesError, CameraChoice, Cameras, DeviceChoice, ScreenSharing, ShareQuality, Volume,
};
use loaf_core::ports::media_engine::{DeviceNotUsed, MediaConnection, MediaEncryption, MediaEngine, MediaError};

#[cfg(target_os = "windows")]
use crate::ui::video::VideoFeed;

/// Why nothing connects, as the engine's own words.
const NOT_BUILT: &str = "calls aren't built for Windows yet";

/// A media engine that carries nothing.
#[derive(Default)]
pub struct NoCalls;

#[async_trait]
impl MediaEngine for NoCalls {
    async fn connect(
        &self,
        _url: &str,
        _token: &str,
        _encryption: MediaEncryption,
    ) -> Result<Box<dyn MediaConnection>, MediaError> {
        Err(MediaError::Other {
            message: NOT_BUILT.to_owned(),
        })
    }

    fn audio_devices(&self) -> Result<AudioDevices, AudioDevicesError> {
        Err(AudioDevicesError {
            text: NOT_BUILT.to_owned(),
        })
    }

    fn choose_input(&self, _choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        Ok(())
    }

    fn choose_output(&self, _choice: &DeviceChoice) -> Result<(), DeviceNotUsed> {
        Ok(())
    }

    fn set_microphone_volume(&self, _volume: Volume) {}

    fn cameras(&self) -> Cameras {
        Cameras::default()
    }

    fn choose_camera(&self, _choice: &CameraChoice) {}

    fn screen_sharing(&self) -> ScreenSharing {
        ScreenSharing::Unavailable
    }

    fn set_share_quality(&self, _quality: ShareQuality) {}
}

/// The frames of the pictures calls carry: none, in a build without calls.
#[cfg(target_os = "windows")]
#[derive(Clone, Default)]
pub struct PictureFrames;

#[cfg(target_os = "windows")]
impl PictureFrames {
    /// The feed of the picture `id`: there is none.
    #[must_use]
    pub const fn feed(&self, _id: PictureId) -> Option<VideoFeed> {
        None
    }

    /// Receives the pictures `drawn`: there are none to receive.
    pub const fn set_drawn(&self, _drawn: &[PictureId]) {}
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::ScreenSharing;
    use loaf_core::ports::media_engine::{MediaEncryption, MediaEngine as _, MediaError};

    use super::NoCalls;

    #[tokio::test]
    async fn connecting_fails_and_says_why() {
        let result = NoCalls
            .connect("wss://livekit.loaf.example", "token", MediaEncryption::None)
            .await;
        assert_eq!(
            result.err(),
            Some(MediaError::Other {
                message: "calls aren't built for Windows yet".to_owned()
            })
        );
    }

    #[test]
    fn the_screen_cant_be_shared() {
        assert_eq!(NoCalls.screen_sharing(), ScreenSharing::Unavailable);
    }
}
