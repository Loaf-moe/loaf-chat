//! Whether the system asks for reduced motion, which GPUI doesn't read
//! itself.

use gpui::{App, Task};
#[cfg(target_os = "windows")]
use windows::UI::ViewManagement::UISettings;
#[cfg(target_os = "windows")]
use windows::core::Result as WindowsResult;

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

/// Whether "Animation effects" is off in the Accessibility settings. When
/// Windows can't be asked, motion is full.
#[cfg(target_os = "windows")]
pub fn system_reduces_motion(_cx: &App) -> Task<bool> {
    Task::ready(animations_are_off().unwrap_or_else(|error| {
        tracing::debug!(%error, "couldn't read whether Windows shows animations");
        false
    }))
}

/// Whether Windows has its animations turned off.
///
/// # Errors
///
/// Windows's own error when its settings can't be read.
#[cfg(target_os = "windows")]
fn animations_are_off() -> WindowsResult<bool> {
    let shown = UISettings::new()?.AnimationsEnabled()?;
    Ok(!shown)
}

#[cfg(test)]
#[cfg(target_os = "windows")]
mod unit_tests {
    use super::animations_are_off;

    #[test]
    fn windows_answers_whether_it_shows_animations() {
        animations_are_off().unwrap();
    }
}
