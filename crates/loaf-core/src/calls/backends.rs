//! Call backends (MSC4195): a `LiveKit` SFU behind its token service, and
//! which of them a call's people are on.

use url::Url;

/// A call backend: a `LiveKit` SFU, named by the URL of the token service
/// in front of it (`livekit_service_url`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Backend {
    /// Where the token service exchanges an `OpenID` token for a `LiveKit`
    /// one: `sfu/get` under the service's own path.
    token_url: Url,
    /// The URL as it was advertised, which other clients compare as text.
    service_url: String,
}

impl Backend {
    /// The token service's host, with any port: what the app calls the
    /// backend.
    pub(crate) fn host(&self) -> String {
        url_host(&self.token_url)
    }

    /// The token service's URL as it was advertised: the
    /// `livekit_service_url` to name the backend by.
    pub(crate) fn service_url(&self) -> &str {
        &self.service_url
    }

    /// Whether `other` is the same backend, however its URL is spelled:
    /// both take their tokens from one address.
    pub(crate) fn is_same_as(&self, other: &Self) -> bool {
        self.token_url == other.token_url
    }

    /// Where the token service exchanges an `OpenID` token for a `LiveKit`
    /// one: `sfu/get` under the service's own path.
    pub(crate) const fn token_url(&self) -> &Url {
        &self.token_url
    }
}

impl TryFrom<&str> for Backend {
    type Error = InvalidServiceUrl;

    /// Reads a `livekit_service_url`: an `http` or `https` URL with a host.
    fn try_from(service_url: &str) -> Result<Self, InvalidServiceUrl> {
        let mut url = Url::parse(service_url)?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(InvalidServiceUrl::NotHttp);
        }
        let path = format!("{}/sfu/get", url.path().trim_end_matches('/'));
        url.set_path(&path);
        Ok(Self {
            token_url: url,
            service_url: service_url.to_owned(),
        })
    }
}

/// Why text isn't a token service's URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum InvalidServiceUrl {
    /// It isn't a URL at all.
    #[error("not a URL: {0}")]
    NotAUrl(#[from] url::ParseError),
    /// It is a URL of another scheme, or one with no host: a scheme-less
    /// `rtc.example:8443/jwt` reads as scheme `rtc.example`.
    #[error("not an http or https URL with a host")]
    NotHttp,
}

/// The host of `url`, with any port.
fn url_host(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    url.port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

/// The host `url` names, with any port; `url` whole when it doesn't read.
pub(crate) fn host_with_port(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |url| url_host(&url))
}

/// The backends a device must connect to, to be in a call: `own`, where it
/// sends its media, then each other distinct backend of `others` (every
/// other member's first preferred one, `None` for a member that names
/// none), in the order given.
pub(crate) fn backends_to_connect(own: &Backend, others: impl IntoIterator<Item = Option<Backend>>) -> Vec<Backend> {
    let mut backends = vec![own.clone()];
    for backend in others.into_iter().flatten() {
        if !backends.iter().any(|known| known.is_same_as(&backend)) {
            backends.push(backend);
        }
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
    fn the_own_backend_is_always_connected() {
        let own = backend("https://own.test");
        let others = [backend("https://one.test"), backend("https://two.test")];

        let apart = backends_to_connect(&own, others.clone().map(Some));
        let shared = backends_to_connect(&own, [Some(own.clone()), Some(others[0].clone())]);

        assert_eq!(apart, [own.clone(), others[0].clone(), others[1].clone()]);
        assert_eq!(shared, [own, others[0].clone()]);
    }

    #[test]
    fn an_empty_call_connects_to_the_own_backend_alone() {
        let own = backend("https://rtc.home.example");
        assert_eq!(backends_to_connect(&own, []), [&own]);
    }

    #[test]
    fn people_on_one_backend_need_one_connection() {
        let own = backend("https://rtc.home.example");
        let theirs = backend("https://rtc.away.example");
        let others = [Some(theirs.clone()), Some(theirs.clone())];
        assert_eq!(backends_to_connect(&own, others), [own, theirs]);
    }

    #[test]
    fn people_on_two_backends_need_both_in_join_order() {
        let own = backend("https://rtc.home.example");
        let first = backend("https://rtc.one.example");
        let second = backend("https://rtc.two.example");
        let others = [Some(first.clone()), Some(second.clone()), Some(first.clone())];
        assert_eq!(backends_to_connect(&own, others), [own, first, second]);
    }

    #[test]
    fn a_member_with_no_backend_is_skipped() {
        let own = backend("https://rtc.home.example");
        let theirs = backend("https://rtc.away.example");
        assert_eq!(backends_to_connect(&own, [None, Some(theirs.clone())]), [own, theirs]);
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
        assert_eq!(
            backend("https://rtc.example").token_url().as_str(),
            "https://rtc.example/sfu/get"
        );
    }

    #[test]
    fn two_spellings_of_a_url_need_one_connection() {
        let own = backend("https://rtc.home.example");
        let bare = backend("https://rtc.example/jwt");
        let slashed = backend("https://rtc.example/jwt/");
        assert_eq!(
            backends_to_connect(&own, [Some(bare.clone()), Some(slashed)]),
            [own, bare]
        );
    }

    #[test]
    fn a_backend_is_named_by_its_url_as_advertised() {
        // `Url` would add a slash, and other clients compare the text.
        assert_eq!(backend("https://rtc.example").service_url(), "https://rtc.example");
    }

    #[test]
    fn a_service_url_that_is_no_url_is_refused() {
        assert_eq!(
            Backend::try_from("livekit"),
            Err(InvalidServiceUrl::NotAUrl(url::ParseError::RelativeUrlWithoutBase))
        );
        assert_eq!(
            Backend::try_from("rtc.example:8443/jwt"),
            Err(InvalidServiceUrl::NotHttp)
        );
    }

    #[test]
    fn the_host_keeps_a_port_and_drops_the_path() {
        assert_eq!(backend("https://rtc.example:8443/jwt").host(), "rtc.example:8443");
    }
}
