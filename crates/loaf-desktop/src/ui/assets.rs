//! The app's assets: Loaf's own artwork, then gpui-component's icons.

use alloc::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Loaf's own files, by the path they're served at: the logo, the Lucide
/// icons gpui-component's default set leaves out, and Simple Icons' Discord.
const LOAF: [(&str, &[u8]); 16] = [
    ("logo/cat.svg", include_bytes!("../../assets/logo/cat.svg")),
    ("icons/discord.svg", include_bytes!("../../assets/icons/discord.svg")),
    ("icons/hash.svg", include_bytes!("../../assets/icons/hash.svg")),
    ("icons/house.svg", include_bytes!("../../assets/icons/house.svg")),
    (
        "icons/locate-fixed.svg",
        include_bytes!("../../assets/icons/locate-fixed.svg"),
    ),
    ("icons/lock.svg", include_bytes!("../../assets/icons/lock.svg")),
    ("icons/mic-off.svg", include_bytes!("../../assets/icons/mic-off.svg")),
    ("icons/monitor.svg", include_bytes!("../../assets/icons/monitor.svg")),
    (
        "icons/monitor-up.svg",
        include_bytes!("../../assets/icons/monitor-up.svg"),
    ),
    (
        "icons/phone-off.svg",
        include_bytes!("../../assets/icons/phone-off.svg"),
    ),
    ("icons/reply.svg", include_bytes!("../../assets/icons/reply.svg")),
    ("icons/send.svg", include_bytes!("../../assets/icons/send.svg")),
    (
        "icons/sliders-horizontal.svg",
        include_bytes!("../../assets/icons/sliders-horizontal.svg"),
    ),
    ("icons/video.svg", include_bytes!("../../assets/icons/video.svg")),
    (
        "icons/video-off.svg",
        include_bytes!("../../assets/icons/video-off.svg"),
    ),
    ("icons/volume-2.svg", include_bytes!("../../assets/icons/volume-2.svg")),
];

/// Serves Loaf's own files, then everything else from gpui-component's icon
/// set.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = LOAF.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        if path.starts_with("logo/") {
            return Ok(None);
        }
        gpui_kit_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_kit_assets::Assets.list(path)?;
        names.extend(
            LOAF.iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_cat_the_kits_icons_and_loafs_own_load() {
        assert!(Assets.load("logo/cat.svg").unwrap().is_some());
        assert!(Assets.load("icons/check.svg").unwrap().is_some());
        assert!(Assets.load("icons/house.svg").unwrap().is_some());
        assert!(Assets.load("logo/nothing.svg").unwrap().is_none());
    }
}
