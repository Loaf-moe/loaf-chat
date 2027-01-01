//! The I/O the core needs from its host that matrix-sdk doesn't provide.

/// The system browser that browser sign-ins happen in.
pub mod auth_browser;
/// What carries a call's media.
pub mod media_engine;
/// Where the platform keeps secrets.
pub mod secret_store;
/// Where the app's own settings are kept.
pub mod settings_store;
/// Web pages, fetched for link previews.
pub mod web_pages;
