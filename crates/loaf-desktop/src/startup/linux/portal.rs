//! The desktop's settings through the settings portal: its light or dark,
//! cached between launches.

use std::env::{home_dir, var_os};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use futures_util::StreamExt as _;
use gpui::{App, AsyncApp};

use crate::identity::BUNDLE_ID;
use crate::platform::portal;
use crate::platform::system_settings::{Scheme, SystemAppearance, Unavailable, read_cache, remove_cache, write_cache};

/// The system's appearance as known when the window opens: the scheme the
/// desktop reported last launch, until it answers again.
pub(in crate::startup) fn system_appearance_at_launch() -> SystemAppearance {
    match read_cache(&system_cache()) {
        Ok(Some(scheme)) => SystemAppearance::Reported(scheme),
        Ok(None) => SystemAppearance::Asking,
        Err(error) => {
            tracing::warn!(%error, "couldn't read the cached system appearance");
            SystemAppearance::Asking
        }
    }
}

/// Where the desktop's last reported appearance is cached.
fn system_cache() -> PathBuf {
    linux_cache_dir(var_os("XDG_CACHE_HOME"), home_dir()).join("system.json")
}

/// `$XDG_CACHE_HOME/moe.loaf.chat`, or `~/.cache/moe.loaf.chat` when it's
/// unset or relative (the XDG spec says to ignore a relative one).
fn linux_cache_dir(xdg_cache_home: Option<OsString>, home: Option<PathBuf>) -> PathBuf {
    xdg_cache_home
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| home.join(".cache")))
        .unwrap_or_default()
        .join(BUNDLE_ID)
}

/// Asks the settings portal for the desktop's light or dark, then follows
/// it, caching each answer. Without an answer the system's appearance is
/// unavailable, and the cache goes.
pub(in crate::startup) fn follow_system(cx: &mut App) {
    let cache = system_cache();
    let report = |scheme: Scheme, cache: &Path, cx: &mut AsyncApp| {
        cx.update(|cx| cx.set_global(SystemAppearance::Reported(scheme)));
        if let Err(error) = write_cache(cache, scheme) {
            tracing::warn!(%error, "couldn't cache the system appearance");
        }
    };
    cx.spawn(async move |cx| {
        let settings = match portal::connect().await {
            Ok((settings, scheme)) => {
                report(scheme, &cache, cx);
                settings
            }
            Err(error) => {
                tracing::info!(%error, "not following the desktop's settings");
                cx.update(|cx| cx.set_global(SystemAppearance::Unavailable(Unavailable::Portal(error))));
                if let Err(error) = remove_cache(&cache) {
                    tracing::warn!(%error, "couldn't remove the cached system appearance");
                }
                return;
            }
        };
        match settings.receive_color_scheme_changed().await {
            Ok(changes) => {
                let mut changes = Box::pin(changes);
                while let Some(scheme) = changes.next().await {
                    report(scheme.into(), &cache, cx);
                }
            }
            Err(error) => tracing::warn!(%error, "couldn't follow the desktop's light or dark"),
        }
    })
    .detach();
}

#[cfg(test)]
mod unit_tests {
    use std::path::PathBuf;

    #[test]
    fn xdg_cache_home_holds_the_cache() {
        let dir = super::linux_cache_dir(Some("/cache".into()), Some("/home/me".into()));
        assert_eq!(dir, PathBuf::from("/cache/moe.loaf.chat"));
    }

    #[test]
    fn without_xdg_cache_home_the_cache_is_in_dot_cache() {
        for xdg in [None, Some("relative/cache".into())] {
            let dir = super::linux_cache_dir(xdg, Some("/home/me".into()));
            assert_eq!(dir, PathBuf::from("/home/me/.cache/moe.loaf.chat"));
        }
    }
}
