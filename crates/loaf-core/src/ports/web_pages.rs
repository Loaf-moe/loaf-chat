//! Web pages and the files they point at, fetched by the app itself.

use async_trait::async_trait;
use url::Url;

/// A page as fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Where it ended up, after any redirects: its relative links resolve
    /// against this.
    pub url: Url,
    /// Its HTML, or the start of it when the page is long.
    pub html: String,
}

/// A page or file couldn't be fetched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebPageError {
    /// The host couldn't be reached: no answer, a reset or a failed lookup.
    #[error("can't reach {host}")]
    CouldntReach { host: String },
    /// The host answered with an error, or redirected past the most
    /// redirects the app follows.
    #[error("{host} answered {status}")]
    Refused { host: String, status: u16 },
    /// The host is on a private or local network, which a message may not
    /// make the app fetch from.
    #[error("{host} is on a private network")]
    PrivateAddress { host: String },
    /// A page was asked for and something else came back.
    #[error("{host} didn't answer with a web page")]
    NotAPage { host: String },
    /// An image was asked for and something else came back.
    #[error("{host} didn't answer with an image")]
    NotAnImage { host: String },
    /// The file is bigger than the app fetches.
    #[error("{host}'s file is over {limit_mib} MiB")]
    TooBig { host: String, limit_mib: u32 },
}

/// Fetches web pages, and the images they point at.
#[async_trait]
pub trait WebPages: Send + Sync {
    /// The page at `url`.
    ///
    /// # Errors
    ///
    /// [`WebPageError::CouldntReach`], [`WebPageError::Refused`],
    /// [`WebPageError::PrivateAddress`] or [`WebPageError::NotAPage`].
    async fn page(&self, url: &Url) -> Result<Page, WebPageError>;

    /// The image at `url`, whole.
    ///
    /// # Errors
    ///
    /// [`WebPageError::CouldntReach`], [`WebPageError::Refused`],
    /// [`WebPageError::PrivateAddress`], [`WebPageError::NotAnImage`] or
    /// [`WebPageError::TooBig`].
    async fn image(&self, url: &Url) -> Result<Vec<u8>, WebPageError>;
}
