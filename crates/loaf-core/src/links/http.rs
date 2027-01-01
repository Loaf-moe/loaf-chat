//! Web pages fetched over https from public hosts.

use core::error::Error;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use core::time::Duration;

use async_trait::async_trait;
use matrix_sdk::reqwest::dns::{Addrs, Name, Resolve, Resolving};
use matrix_sdk::reqwest::header::CONTENT_TYPE;
use matrix_sdk::reqwest::{Client, Response, redirect};
use tokio::net::lookup_host;
use url::Url;

use crate::ports::web_pages::{Page, WebPageError, WebPages};

/// How much of a page is read: its head is near the start.
const PAGE_BYTES: usize = 1 << 20;
/// The largest image fetched, in MiB.
const IMAGE_MIB: u32 = 32;
/// How many redirects are followed.
const REDIRECTS: usize = 5;

/// The web client couldn't start: its TLS backend's reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("couldn't start the web client for link previews: {0}")]
pub struct WebClientError(String);

/// Fetches pages and images over https from public hosts.
pub struct HttpWebPages {
    /// Does the fetching.
    client: Client,
    /// Whether a link to a private address is refused before `client` sees
    /// it: its resolver only checks names.
    public_only: bool,
}

impl HttpWebPages {
    /// Fetches through `client` as it is, with no checks of its own.
    #[must_use]
    pub const fn new(client: Client) -> Self {
        Self {
            client,
            public_only: false,
        }
    }

    /// Fetches over https only, from public addresses only, so a message
    /// can't make the app reach a device on the reader's network.
    ///
    /// # Errors
    ///
    /// [`WebClientError`] when its TLS can't start.
    pub fn public() -> Result<Self, WebClientError> {
        let client = Client::builder()
            .https_only(true)
            .dns_resolver(PublicOnly)
            .redirect(redirect::Policy::custom(|attempt| {
                if let Some(private) = private_literal(attempt.url()) {
                    attempt.error(private)
                } else if attempt.previous().len() >= REDIRECTS {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .timeout(Duration::from_secs(10))
            .user_agent("Loaf")
            .build()
            .map_err(|error| WebClientError(error.to_string()))?;
        Ok(Self {
            client,
            public_only: true,
        })
    }

    /// Fetches `url`, refusing a literal private address before connecting:
    /// the resolver only sees names. A private address reached by a
    /// redirect is named as the redirect gave it.
    async fn get(&self, url: &Url) -> Result<Response, WebPageError> {
        let host = host_of(url);
        if self.public_only
            && let Some(Private { host }) = private_literal(url)
        {
            return Err(WebPageError::PrivateAddress { host });
        }
        let response = self.client.get(url.clone()).send().await.map_err(|error| {
            private_in(&error).map_or_else(
                || WebPageError::CouldntReach { host: host.clone() },
                |private| WebPageError::PrivateAddress {
                    host: private.host.clone(),
                },
            )
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(WebPageError::Refused {
                host,
                status: status.as_u16(),
            });
        }
        Ok(response)
    }
}

#[async_trait]
impl WebPages for HttpWebPages {
    async fn page(&self, url: &Url) -> Result<Page, WebPageError> {
        let host = host_of(url);
        let mut response = self.get(url).await?;
        if !is_type(&response, "text/html") {
            return Err(WebPageError::NotAPage { host });
        }
        let at = Url::parse(response.url().as_str()).unwrap_or_else(|_| url.clone());
        let mut html = Vec::new();
        while html.len() < PAGE_BYTES {
            match response.chunk().await {
                Ok(Some(chunk)) => html.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(_) => return Err(WebPageError::CouldntReach { host }),
            }
        }
        html.truncate(PAGE_BYTES);
        Ok(Page {
            url: at,
            html: String::from_utf8_lossy(&html).into_owned(),
        })
    }

    async fn image(&self, url: &Url) -> Result<Vec<u8>, WebPageError> {
        let host = host_of(url);
        let mut response = self.get(url).await?;
        if !is_type(&response, "image/") {
            return Err(WebPageError::NotAnImage { host });
        }
        let limit = usize::try_from(IMAGE_MIB).unwrap_or(usize::MAX) << 20_u32;
        let mut image = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => image.extend_from_slice(&chunk),
                Ok(None) => return Ok(image),
                Err(_) => return Err(WebPageError::CouldntReach { host }),
            }
            if image.len() > limit {
                return Err(WebPageError::TooBig {
                    host,
                    limit_mib: IMAGE_MIB,
                });
            }
        }
    }
}

/// `url`'s host, as the errors name it.
fn host_of(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_owned()
}

/// Whether `response` says its body starts with the media type `prefix`.
fn is_type(response: &Response, prefix: &str) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().to_ascii_lowercase().starts_with(prefix))
}

/// The private address that caused `error`, somewhere down its sources.
fn private_in<'error>(error: &'error (dyn Error + 'static)) -> Option<&'error Private> {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if let Some(private) = error.downcast_ref::<Private>() {
            return Some(private);
        }
        cause = error.source();
    }
    None
}

/// `url`'s host, when it is written as a private address.
fn private_literal(url: &Url) -> Option<Private> {
    let ip = match url.host()? {
        url::Host::Ipv4(ip) => IpAddr::V4(ip),
        url::Host::Ipv6(ip) => IpAddr::V6(ip),
        url::Host::Domain(_) => return None,
    };
    (!is_public(ip)).then(|| Private { host: host_of(url) })
}

/// Whether `ip` is on the public internet: not loopback, private, link-local,
/// shared (CGNAT), unique-local, multicast, unspecified or reserved.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => ip.to_ipv4_mapped().map_or_else(|| is_public_v6(ip), is_public_v4),
    }
}

/// See [`is_public`].
fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || first == 0
        || first >= 240
        || (first == 100 && (64..128).contains(&second)))
}

/// See [`is_public`].
fn is_public_v6(ip: Ipv6Addr) -> bool {
    let [first, ..] = ip.segments();
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80)
}

/// A host on a private network: a name resolved only to private
/// addresses, or a private address written out.
#[derive(Debug, thiserror::Error)]
#[error("{host} is on a private network")]
struct Private {
    /// The host, as the link or redirect named it.
    host: String,
}

/// Resolves names to their public addresses only.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let public: Vec<SocketAddr> = lookup_host((name.as_str(), 0_u16))
                .await?
                .filter(|address| is_public(address.ip()))
                .collect();
            if public.is_empty() {
                return Err(Private { host: name }.into());
            }
            let addresses: Addrs = Box::new(public.into_iter());
            Ok(addresses)
        })
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn addresses_on_a_private_or_local_network_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.4.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "::",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "::ffff:192.168.1.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn addresses_on_the_internet_are_public() {
        for ip in [
            "93.184.215.14",
            "100.128.0.1",
            "2606:4700::1111",
            "::ffff:93.184.215.14",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_name_on_this_machine_is_refused() {
        let web = HttpWebPages::public().unwrap();

        let page = web.page(&Url::parse("https://localhost/").unwrap()).await;

        assert_eq!(
            page,
            Err(WebPageError::PrivateAddress {
                host: "localhost".to_owned()
            })
        );
    }

    #[tokio::test]
    async fn a_private_address_in_the_link_is_refused() {
        let web = HttpWebPages::public().unwrap();

        let page = web.page(&Url::parse("https://192.168.1.1/").unwrap()).await;

        assert_eq!(
            page,
            Err(WebPageError::PrivateAddress {
                host: "192.168.1.1".to_owned()
            })
        );
    }
}
