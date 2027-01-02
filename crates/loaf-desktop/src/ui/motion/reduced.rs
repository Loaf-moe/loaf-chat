//! The system's reduced-motion setting, read into GPUI's, which every
//! [`Transition`](super::Transition) honours. GPUI doesn't read it itself.
//! The setting is read when the window opens and each time it becomes active:
//! changing it means visiting the system's settings, which takes focus away.

use gpui::{App, Context, Window};
#[cfg(target_os = "windows")]
use windows::UI::ViewManagement::UISettings;
#[cfg(target_os = "windows")]
use windows::core::Result as WindowsResult;

/// Reads the system's reduced-motion setting into the app now, and again
/// whenever `window` becomes active, for as long as `cx`'s view lives.
pub fn follow_reduced_motion<V>(window: &mut Window, cx: &mut Context<V>)
where
    V: 'static,
{
    read(cx);
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() {
            read(cx);
        }
    })
    .detach();
}

/// Sets the app's reduced motion to the system's.
#[cfg(target_os = "macos")]
fn read(cx: &mut App) {
    cx.set_reduce_motion(system_reduces_motion());
}

/// Whether "Reduce motion" is on in the Accessibility settings.
#[cfg(target_os = "macos")]
fn system_reduces_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Sets the app's reduced motion to the desktop's, through the settings
/// portal. Without a portal, motion stays as it is.
#[cfg(target_os = "linux")]
fn read(cx: &mut App) {
    use ashpd::desktop::settings::{ReducedMotion, Settings};

    cx.spawn(async move |cx| {
        let reduced = async {
            let settings = Settings::new().await?;
            settings.reduced_motion().await
        }
        .await;
        match reduced {
            Ok(reduced) => cx.update(|cx| {
                cx.set_reduce_motion(reduced == ReducedMotion::ReducedMotion);
            }),
            Err(error) => tracing::debug!(%error, "couldn't read reduced motion from the settings portal"),
        }
    })
    .detach();
}

/// Sets the app's reduced motion to Windows's. When Windows can't be asked,
/// motion stays as it is.
#[cfg(target_os = "windows")]
fn read(cx: &mut App) {
    match system_reduces_motion() {
        Ok(reduced) => cx.set_reduce_motion(reduced),
        Err(error) => tracing::debug!(%error, "couldn't read whether Windows shows animations"),
    }
}

/// Whether "Animation effects" is off in the Accessibility settings.
///
/// # Errors
///
/// Windows's own error when its settings can't be read.
#[cfg(target_os = "windows")]
fn system_reduces_motion() -> WindowsResult<bool> {
    let shown = UISettings::new()?.AnimationsEnabled()?;
    Ok(!shown)
}

#[cfg(test)]
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod unit_tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn reading_takes_the_system_setting(cx: &mut TestAppContext) {
        #[cfg(target_os = "macos")]
        let system = system_reduces_motion();
        #[cfg(target_os = "windows")]
        let system = system_reduces_motion().unwrap();
        cx.update(|cx| {
            cx.set_reduce_motion(!system);
            read(cx);
            assert_eq!(cx.reduce_motion(), system);
        });
    }
}
