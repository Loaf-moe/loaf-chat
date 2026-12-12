//! The app's assets: Loaf's own artwork, then gpui-component's icons.

use alloc::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// Loaf's own files, by the path they're served at.
const LOAF: [(&str, &[u8]); 1] = [("logo/cat.svg", include_bytes!("../../assets/logo/cat.svg"))];

/// Serves `logo/*` from Loaf's own files and everything else from
/// gpui-component's icon set.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with("logo/") {
            return Ok(LOAF
                .iter()
                .find(|(name, _)| *name == path)
                .map(|(_, bytes)| Cow::Borrowed(*bytes)));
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
    fn the_cat_and_the_icons_load() {
        assert!(Assets.load("logo/cat.svg").unwrap().is_some());
        assert!(Assets.load("icons/check.svg").unwrap().is_some());
        assert!(Assets.load("logo/nothing.svg").unwrap().is_none());
    }
}
