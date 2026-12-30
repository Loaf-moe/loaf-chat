//! The desktop's settings portal (xdg-desktop-portal), asked at launch.

use ashpd::desktop::settings::{ColorScheme, Settings};
use zbus::Connection;
use zbus::fdo::DBusProxy;
use zbus::names::BusName;

use super::system_settings::Scheme;

/// The bus name the desktop portal answers on.
pub const PORTAL: &str = "org.freedesktop.portal.Desktop";

/// Why the settings portal couldn't be reached.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortalError {
    /// There's no session bus to ask, in zbus's words.
    #[error("no session bus: {message}")]
    NoBus { message: String },
    /// Nothing on the session bus provides the portal, running or startable.
    #[error("nothing on the session bus provides {PORTAL}")]
    NotProvided,
    /// The portal is there but its settings don't answer, in its words.
    #[error("{PORTAL} doesn't answer for its settings: {message}")]
    NoSettings { message: String },
}

/// The portal's settings, and the scheme it reports now.
///
/// # Errors
///
/// [`PortalError`]: no session bus, no portal on it, or no answer from it.
pub async fn connect() -> Result<(Settings, Scheme), PortalError> {
    let no_bus = |error: zbus::Error| PortalError::NoBus {
        message: error.to_string(),
    };
    let connection = Connection::session().await.map_err(no_bus)?;
    // Asked before any proxy exists: a proxy for a missing name logs a
    // warning from zbus each time one is made.
    if !provided(&connection).await.map_err(no_bus)? {
        return Err(PortalError::NotProvided);
    }
    let no_settings = |error: ashpd::Error| PortalError::NoSettings {
        message: error.to_string(),
    };
    let settings = Settings::with_connection(connection).await.map_err(no_settings)?;
    let scheme = settings.color_scheme().await.map_err(no_settings)?;
    Ok((settings, scheme.into()))
}

impl From<ColorScheme> for Scheme {
    /// No preference is light, as GPUI reads it.
    fn from(scheme: ColorScheme) -> Self {
        match scheme {
            ColorScheme::PreferDark => Self::Dark,
            ColorScheme::PreferLight | ColorScheme::NoPreference => Self::Light,
        }
    }
}

/// Whether the portal runs on the bus, or the bus can start it.
async fn provided(connection: &Connection) -> Result<bool, zbus::Error> {
    let bus = DBusProxy::new(connection).await?;
    let portal = BusName::try_from(PORTAL)?;
    if bus.name_has_owner(portal).await? {
        return Ok(true);
    }
    let startable = bus.list_activatable_names().await?;
    Ok(startable.iter().any(|name| name.as_str() == PORTAL))
}
