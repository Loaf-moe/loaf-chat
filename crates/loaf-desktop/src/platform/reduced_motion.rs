//! Whether the system asks for reduced motion, which GPUI doesn't read
//! itself.

use gpui::{App, Task};

/// Whether "Reduce motion" is on in the Accessibility settings.
#[cfg(target_os = "macos")]
pub fn system_reduces_motion(_cx: &App) -> Task<bool> {
    Task::ready(objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
}

/// Whether the desktop asks for reduced motion, through the settings
/// portal. A desktop with no settings portal gets full motion.
#[cfg(target_os = "linux")]
pub fn system_reduces_motion(cx: &App) -> Task<bool> {
    use ashpd::desktop::settings::{ReducedMotion, Settings};

    use super::portal;

    cx.spawn(async move |_| {
        let reduced = async { Settings::new().await?.reduced_motion().await }.await;
        match reduced {
            Ok(reduced) => reduced == ReducedMotion::ReducedMotion,
            Err(error) if portal::is_missing(&error) => {
                tracing::debug!(%error, "no settings portal to read reduced motion from");
                false
            }
            Err(error) => {
                // Read at every return to the window, so not worth a warning each time.
                tracing::debug!(%error, "couldn't read reduced motion from the settings portal");
                false
            }
        }
    })
}
