//! Loaf's design system for the desktop: tokens, fonts and components.
//! Feature code uses these, never gpui-component directly.

#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod brand_panel;
#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod button;
#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod error_note;
pub mod fonts;
#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod heading;
#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod spinner;
#[cfg_attr(not(test), expect(dead_code, reason = "the sign-in screens use it"))]
pub mod text_field;
pub mod theme;

#[cfg(test)]
mod tests;
