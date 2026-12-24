//! Call backends (MSC4195): a LiveKit SFU behind its token service, and
//! which of them a call's people are on.

use url::Url;

/// A call backend: a LiveKit SFU, named by the URL of the token service
/// in front of it (`livekit_service_url`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Backend {
    /// The token service's URL.
    service_url: Url,
}

impl Backend {
    /// The token service's host, with any port: what the app calls the
    /// backend.
    pub(crate) fn host(&self) -> String {
        let host = self.service_url.host_str().unwrap_or_default();
        self.service_url
            .port()
            .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
    }

    /// Where the token service exchanges an OpenID token for a LiveKit
    /// one: `sfu/get` under the service's own path.
    pub(crate) fn token_url(&self) -> Url {
        let mut url = self.service_url.clone();
        let path = format!("{}/sfu/get", url.path().trim_end_matches('/'));
        url.set_path(&path);
        url
    }
}

impl TryFrom<&str> for Backend {
    type Error = url::ParseError;

    /// Reads a `livekit_service_url`.
    fn try_from(service_url: &str) -> Result<Self, url::ParseError> {
        Ok(Self {
            service_url: Url::parse(service_url)?,
        })
    }
}

/// The backends a device must connect to, to hear a call: each distinct
/// backend of `others` (every other member's first preferred one, `None`
/// for a member that names none), in the order given, or `own` alone when
/// nobody else names one.
pub(crate) fn backends_to_connect(own: &Backend, others: impl IntoIterator<Item = Option<Backend>>) -> Vec<Backend> {
    let mut backends = Vec::new();
    for backend in others.into_iter().flatten() {
        if !backends.contains(&backend) {
            backends.push(backend);
        }
    }
    if backends.is_empty() {
        backends.push(own.clone());
    }
    backends
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn backend(url: &str) -> Backend {
        Backend::try_from(url).unwrap()
    }

    #[test]
    fn an_empty_call_connects_to_the_homeservers_own_backend() {
        let own = backend("https://rtc.home.example");
        assert_eq!(backends_to_connect(&own, []), [own]);
    }

    #[test]
    fn people_on_one_backend_need_one_connection() {
        let own = backend("https://rtc.home.example");
        let theirs = backend("https://rtc.away.example");
        let others = [Some(theirs.clone()), Some(theirs.clone())];
        assert_eq!(backends_to_connect(&own, others), [theirs]);
    }

    #[test]
    fn people_on_two_backends_need_both_in_join_order() {
        let own = backend("https://rtc.home.example");
        let first = backend("https://rtc.one.example");
        let second = backend("https://rtc.two.example");
        let others = [Some(first.clone()), Some(second.clone()), Some(first.clone())];
        assert_eq!(backends_to_connect(&own, others), [first, second]);
    }

    #[test]
    fn a_member_with_no_backend_is_skipped() {
        let own = backend("https://rtc.home.example");
        let theirs = backend("https://rtc.away.example");
        assert_eq!(backends_to_connect(&own, [None, Some(theirs.clone())]), [theirs]);
    }

    #[test]
    fn the_token_url_keeps_the_services_path() {
        assert_eq!(
            backend("https://rtc.example/livekit/jwt/").token_url().as_str(),
            "https://rtc.example/livekit/jwt/sfu/get"
        );
        assert_eq!(
            backend("https://rtc.example/livekit/jwt").token_url().as_str(),
            "https://rtc.example/livekit/jwt/sfu/get"
        );
        assert_eq!(backend("https://rtc.example").token_url().as_str(), "https://rtc.example/sfu/get");
    }

    #[test]
    fn a_service_url_that_is_no_url_is_refused() {
        assert!(Backend::try_from("livekit").is_err());
    }

    #[test]
    fn the_host_keeps_a_port_and_drops_the_path() {
        assert_eq!(backend("https://rtc.example:8443/jwt").host(), "rtc.example:8443");
    }
}
