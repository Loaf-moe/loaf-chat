//! The icons Loaf draws. gpui-component names every Lucide icon and ships
//! the files of a few; an icon named here is one whose file the app serves,
//! which this module's test checks for each of them.

use gpui::SharedString;
use gpui_kit_assets::IconNamed;

/// Declares [`IconName`] with each icon's file, and the list of them all.
macro_rules! icon_names {
    ($($name:ident => $file:literal,)*) => {
        /// An icon Loaf draws, named as Lucide names it.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum IconName {
            $(
                #[doc = concat!("`", $file, "`.")]
                $name,
            )*
        }

        impl IconName {
            /// Every icon.
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];

            /// The asset path of the icon's file.
            #[must_use]
            pub const fn file(self) -> &'static str {
                match self {
                    $(Self::$name => concat!("icons/", $file, ".svg"),)*
                }
            }
        }
    };
}

icon_names! {
    ArrowDown => "arrow-down",
    ArrowLeft => "arrow-left",
    Check => "check",
    ChevronsUpDown => "chevrons-up-down",
    CircleAlert => "circle-alert",
    CircleCheck => "circle-check",
    Close => "close",
    Copy => "copy",
    Discord => "discord",
    Hash => "hash",
    House => "house",
    Info => "info",
    LocateFixed => "locate-fixed",
    Lock => "lock",
    Mic => "mic",
    MicOff => "mic-off",
    Monitor => "monitor",
    MonitorUp => "monitor-up",
    PhoneOff => "phone-off",
    Plus => "plus",
    Reply => "reply",
    Send => "send",
    Settings => "settings",
    SlidersHorizontal => "sliders-horizontal",
    TriangleAlert => "triangle-alert",
    Video => "video",
    VideoOff => "video-off",
    Volume2 => "volume-2",
}

impl IconNamed for IconName {
    fn path(self) -> SharedString {
        self.file().into()
    }
}

#[cfg(test)]
mod unit_tests {
    use gpui::AssetSource as _;

    use super::*;
    use crate::ui::assets::Assets;

    #[test]
    fn every_icon_has_its_file() {
        for icon in IconName::ALL {
            assert!(
                Assets.load(icon.file()).is_ok_and(|file| file.is_some()),
                "{icon:?} has no file at {}",
                icon.file()
            );
        }
    }
}
