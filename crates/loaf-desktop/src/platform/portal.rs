//! What Loaf's uses of the desktop's portals (`xdg-desktop-portal`) share.

use ashpd::zbus::{self, fdo};

/// The names the bus gives the errors that say nothing answers as the
/// portal.
const MISSING: [&str; 4] = [
    "org.freedesktop.DBus.Error.ServiceUnknown",
    "org.freedesktop.DBus.Error.NameHasNoOwner",
    "org.freedesktop.DBus.Error.UnknownInterface",
    "org.freedesktop.DBus.Error.UnknownObject",
];

/// Whether `error` says that nothing answers as the portal that was asked:
/// the desktop runs no portal, or none with that interface.
pub(crate) fn is_missing(error: &ashpd::Error) -> bool {
    match error {
        ashpd::Error::PortalNotFound(_) => true,
        ashpd::Error::Zbus(bus) => is_missing_on_bus(bus),
        _ => false,
    }
}

/// Whether `error` is the bus saying that nothing answers as the portal.
fn is_missing_on_bus(error: &zbus::Error) -> bool {
    if let zbus::Error::FDO(named) = error {
        matches!(
            **named,
            fdo::Error::ServiceUnknown(_)
                | fdo::Error::NameHasNoOwner(_)
                | fdo::Error::UnknownInterface(_)
                | fdo::Error::UnknownObject(_)
        )
    } else if let zbus::Error::MethodError(name, _, _) = error {
        MISSING.contains(&name.as_str())
    } else {
        matches!(error, zbus::Error::InterfaceNotFound)
    }
}

#[cfg(test)]
mod unit_tests {
    use ashpd::PortalError;
    use ashpd::desktop::ResponseError;
    use ashpd::zbus::names::OwnedInterfaceName;
    use ashpd::zbus::{self, fdo};

    use super::is_missing;

    #[test]
    fn a_missing_service_interface_or_portal_is_missing() {
        let no_service = fdo::Error::ServiceUnknown("org.freedesktop.portal.Desktop".to_owned());
        let no_interface = fdo::Error::UnknownInterface("org.freedesktop.portal.Camera".to_owned());
        let no_camera = OwnedInterfaceName::try_from("org.freedesktop.portal.Camera").unwrap();

        for error in [
            ashpd::Error::Zbus(zbus::Error::FDO(Box::new(no_service))),
            ashpd::Error::Zbus(zbus::Error::FDO(Box::new(no_interface))),
            ashpd::Error::Zbus(zbus::Error::InterfaceNotFound),
            ashpd::Error::PortalNotFound(no_camera),
        ] {
            assert!(is_missing(&error), "{error}");
        }
    }

    #[test]
    fn any_other_error_is_not_missing() {
        for error in [
            ashpd::Error::Portal(PortalError::NotAllowed("no camera for this app".to_owned())),
            ashpd::Error::Response(ResponseError::Cancelled),
            ashpd::Error::Response(ResponseError::Other),
        ] {
            assert!(!is_missing(&error), "{error}");
        }
    }
}
