//! The tokens every theme shares. The set mirrors the design system whole, so
//! some go unused by the app.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the set mirrors the design system; the app uses part of it")
)]

use gpui::{Pixels, px};

/// `space-1`: an icon nudged against its label; a badge's inner gap.
pub const SPACE_1: Pixels = px(4.0);
/// `space-2`: between an icon and its label; tight stacks.
pub const SPACE_2: Pixels = px(8.0);
/// `space-3`: between controls in a row; a banner's inner gap.
pub const SPACE_3: Pixels = px(12.0);
/// `space-4`: small card padding; list row padding.
pub const SPACE_4: Pixels = px(16.0);
/// `space-5`: sheet and dialog side padding on phones.
pub const SPACE_5: Pixels = px(20.0);
/// `space-6`: card padding; between cards.
pub const SPACE_6: Pixels = px(24.0);
/// `space-8`: large card padding; between sections.
pub const SPACE_8: Pixels = px(32.0);
/// `space-10`: above a screen's primary action.
pub const SPACE_10: Pixels = px(40.0);
/// `space-12`: onboarding sections.
pub const SPACE_12: Pixels = px(48.0);
/// `space-16`: marketing sections on small screens.
pub const SPACE_16: Pixels = px(64.0);
/// `space-20`: marketing sections.
pub const SPACE_20: Pixels = px(80.0);
/// `space-24`: a marketing hero's top and bottom.
pub const SPACE_24: Pixels = px(96.0);

/// `radius-sm`: checkboxes, inline code.
pub const RADIUS_SM: Pixels = px(4.0);
/// `radius-md`: menu items, tooltips, small thumbnails.
pub const RADIUS_MD: Pixels = px(8.0);
/// `radius-lg`: inputs, banners, file tiles, message bubbles.
pub const RADIUS_LG: Pixels = px(12.0);
/// `radius-xl`: cards, sheets, dialogs.
pub const RADIUS_XL: Pixels = px(16.0);
/// `radius-2xl`: large feature cards.
pub const RADIUS_2XL: Pixels = px(22.0);
/// `radius-3xl`: marketing panels.
pub const RADIUS_3XL: Pixels = px(28.0);
/// `radius-full`: every action and status, and people's avatars.
pub const RADIUS_FULL: Pixels = px(9999.0);

/// `control-sm`: the height of every small control.
pub const CONTROL_SM: Pixels = px(32.0);
/// `control-md`: the default height of every control.
pub const CONTROL_MD: Pixels = px(40.0);
/// `control-lg`: the height of every large control.
pub const CONTROL_LG: Pixels = px(48.0);
/// `touch-min`: the smallest hit area on touch screens.
pub const TOUCH_MIN: Pixels = px(44.0);
/// `icon-sm`: icons in small controls and badges.
pub const ICON_SM: Pixels = px(16.0);
/// `icon-md`: the default icon size.
pub const ICON_MD: Pixels = px(20.0);
/// `icon-lg`: icons in large controls and navigation.
pub const ICON_LG: Pixels = px(24.0);
/// `line-hairline`: the width of a `border` line.
pub const LINE_HAIRLINE: Pixels = px(1.0);
/// `line-control`: the width of a control's `border-strong` edge.
pub const LINE_CONTROL: Pixels = px(1.5);
/// `line-focus`: the width and offset of the focus ring.
pub const LINE_FOCUS: Pixels = px(2.0);

/// `opacity-disabled`: every disabled control, whole.
pub const OPACITY_DISABLED: f32 = 0.45;
