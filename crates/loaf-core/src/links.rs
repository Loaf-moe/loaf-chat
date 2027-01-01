//! A message that is only a link, and its preview: the server's, else, on a
//! GIF site, the animated GIF the page offers.

use alloc::sync::Arc;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use url::Url;

use crate::core::CoreRuntime;
use crate::ports::web_pages::{WebPageError, WebPages};
use crate::settings::{LinkPreviews, Settings};
use crate::timeline::{ImageMedia, PixelSize, ServerPreviews};

mod page;

pub mod http;

/// A message body that is one https link and nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LoneLink(Url);

impl LoneLink {
    /// The link `body` is, when it is one https link and nothing else.
    #[must_use]
    pub fn of(body: &str) -> Option<Self> {
        let body = body.trim();
        if body.chars().any(char::is_whitespace) {
            return None;
        }
        let url = Url::parse(body).ok()?;
        (url.scheme() == "https" && url.host_str().is_some()).then_some(Self(url))
    }

    /// The link.
    #[must_use]
    pub const fn url(&self) -> &Url {
        &self.0
    }

    /// The host it links to.
    #[must_use]
    pub fn host(&self) -> &str {
        self.0.host_str().unwrap_or_default()
    }

    /// Whether it links to a GIF site, whose pages Loaf fetches itself for
    /// their GIF.
    #[must_use]
    pub fn is_gif_host(&self) -> bool {
        let host = self.host();
        GIF_HOSTS
            .iter()
            .any(|site| host == *site || host.strip_suffix(site).is_some_and(|sub| sub.ends_with('.')))
    }
}

/// The GIF sites, whose page's image is the GIF itself.
const GIF_HOSTS: [&str; 3] = ["tenor.com", "giphy.com", "klipy.com"];

/// What a link-only message shows under its link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPreview {
    /// The server's preview of the page.
    Card(LinkCard),
    /// A GIF site's GIF, which Loaf fetched itself.
    Gif(PageImage),
}

/// The server's preview of a page: what it names, says and shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCard {
    /// The site's name (`og:site_name`).
    pub site: Option<String>,
    /// The page's title (`og:title`).
    pub title: Option<String>,
    /// What the page says of itself (`og:description`).
    pub description: Option<String>,
    /// Its image, as the server keeps it.
    pub image: Option<CardImage>,
}

/// The image of a server's preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardImage {
    /// Where the server keeps it, for [`Timeline::image`](crate::timeline::Timeline::image).
    pub media: ImageMedia,
    /// Its size, when the server gives one an image can have.
    pub size: Option<PixelSize>,
}

impl LinkCard {
    /// The card the server's preview `data` describes: `None` when it
    /// names no title and shows no image.
    fn from_data(data: &serde_json::Value) -> Option<Self> {
        let words = |key: &str| {
            data.get(key)?
                .as_str()
                .map(str::trim)
                .filter(|words| !words.is_empty())
                .map(str::to_owned)
        };
        let side = |key: &str| u32::try_from(data.get(key)?.as_u64()?).ok();
        let gif = words("og:image:type").as_deref() == Some("image/gif");
        let image = words("og:image")
            .and_then(|uri| ImageMedia::from_mxc(&uri, gif))
            .map(|media| CardImage {
                media,
                size: side("og:image:width")
                    .zip(side("og:image:height"))
                    .and_then(|(width, height)| PixelSize::new(width, height)),
            });
        let title = words("og:title");
        (title.is_some() || image.is_some()).then(|| Self {
            site: words("og:site_name"),
            title,
            description: words("og:description"),
            image,
        })
    }
}

/// What a page offers to show, from its `OpenGraph` tags.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageMedia {
    /// Its image: `og:image`, else `twitter:image`.
    pub image: Option<PageImage>,
    /// Its video: `og:video`.
    pub video: Option<Url>,
}

/// A page's image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageImage {
    /// Where it is.
    pub url: Url,
    /// Its size, when the page gives one an image can have.
    pub size: Option<PixelSize>,
}

/// A link couldn't be previewed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkPreviewError {
    /// Link previews are switched off.
    #[error("link previews are off")]
    Off,
    /// Neither the server nor, on a GIF site, the page has a preview.
    #[error("{host} has no preview")]
    NothingToShow { host: String },
    /// A GIF site's image couldn't be fetched.
    #[error(transparent)]
    Fetch(#[from] WebPageError),
}

/// Previews link-only messages, unless the settings say not to: the
/// server's preview, else a GIF site's GIF, then the GIF's file.
pub struct Links {
    /// What the fetches run on.
    runtime: Arc<CoreRuntime>,
    /// Whether previews are on.
    settings: Arc<Settings>,
    /// Fetches the pages and images.
    web: Arc<dyn WebPages>,
    /// Each link's preview, as found so far this session.
    previews: Arc<Mutex<HashMap<LoneLink, LinkPreview>>>,
    /// Each image fetched so far this session, by where it is.
    images: Arc<Mutex<HashMap<Url, Arc<[u8]>>>>,
}

impl Links {
    /// Previews fetched through `web` while `settings` have them on, run on
    /// `runtime`.
    pub(crate) fn new(runtime: Arc<CoreRuntime>, settings: Arc<Settings>, web: Arc<dyn WebPages>) -> Self {
        Self {
            runtime,
            settings,
            web,
            previews: Arc::default(),
            images: Arc::default(),
        }
    }

    /// `link`'s preview: what `server` makes of it, else, on a GIF site,
    /// the image its page offers. Kept for the session once found; a
    /// server that won't preview it, and a GIF page that can't be fetched,
    /// are logged.
    ///
    /// # Errors
    ///
    /// [`LinkPreviewError::Off`] when previews are switched off, and nothing
    /// is asked; [`LinkPreviewError::NothingToShow`] when there is no
    /// preview.
    pub fn preview(
        &self,
        link: &LoneLink,
        server: &ServerPreviews,
    ) -> impl Future<Output = Result<LinkPreview, LinkPreviewError>> + Send + use<> {
        let on = self.on();
        let (runtime, web, previews, server, link) = (
            Arc::clone(&self.runtime),
            Arc::clone(&self.web),
            Arc::clone(&self.previews),
            server.clone(),
            link.clone(),
        );
        async move {
            if !on {
                return Err(LinkPreviewError::Off);
            }
            if let Some(preview) = lock(&previews).get(&link).cloned() {
                return Ok(preview);
            }
            let asked = link.clone();
            let found = runtime
                .run(async move {
                    if let Some(card) = server.data(asked.url()).await.as_ref().and_then(LinkCard::from_data) {
                        return Some(LinkPreview::Card(card));
                    }
                    if !asked.is_gif_host() {
                        return None;
                    }
                    match web.page(asked.url()).await {
                        Ok(page) => page::media(&page.html, &page.url).image.map(LinkPreview::Gif),
                        Err(error) => {
                            tracing::debug!(%error, url = %asked.url(), "a GIF site's page wasn't fetched");
                            None
                        }
                    }
                })
                .await;
            let preview = found.ok_or_else(|| LinkPreviewError::NothingToShow {
                host: link.host().to_owned(),
            })?;
            lock(&previews).insert(link, preview.clone());
            Ok(preview)
        }
    }

    /// `image`'s file, whole, kept for the session once fetched.
    ///
    /// # Errors
    ///
    /// [`LinkPreviewError::Off`] when previews are switched off, and nothing
    /// is fetched; [`LinkPreviewError::Fetch`] when the image couldn't be
    /// fetched.
    pub fn image(&self, image: &PageImage) -> impl Future<Output = Result<Arc<[u8]>, LinkPreviewError>> + Send + use<> {
        let on = self.on();
        let (runtime, web, images, url) = (
            Arc::clone(&self.runtime),
            Arc::clone(&self.web),
            Arc::clone(&self.images),
            image.url.clone(),
        );
        async move {
            if !on {
                return Err(LinkPreviewError::Off);
            }
            if let Some(bytes) = lock(&images).get(&url).cloned() {
                return Ok(bytes);
            }
            let fetched = url.clone();
            let bytes: Arc<[u8]> = runtime.run(async move { web.image(&fetched).await }).await?.into();
            lock(&images).insert(url, Arc::clone(&bytes));
            Ok(bytes)
        }
    }

    /// Whether previews are switched on.
    fn on(&self) -> bool {
        self.settings.get().link_previews() == LinkPreviews::On
    }
}

/// `held`, even if a thread panicked holding it: what it holds is only ever
/// inserted whole.
fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn a_body_that_is_one_https_link_is_a_lone_link() {
        let link = LoneLink::of("  https://tenor.com/view/stagger-dog-meme-gif-8199700697277664635\n").unwrap();

        assert_eq!(link.host(), "tenor.com");
    }

    #[test]
    fn a_gif_site_and_its_subdomains_are_gif_hosts() {
        for link in [
            "https://tenor.com/view/x",
            "https://media1.giphy.com/x",
            "https://klipy.com/gifs/x",
        ] {
            assert!(LoneLink::of(link).unwrap().is_gif_host(), "{link}");
        }
    }

    #[test]
    fn a_site_whose_name_only_ends_like_a_gif_sites_isnt_one() {
        for link in [
            "https://nottenor.com/x",
            "https://www.youtube.com/watch?v=x",
            "https://tenor.com.evil.example/x",
        ] {
            assert!(!LoneLink::of(link).unwrap().is_gif_host(), "{link}");
        }
    }

    #[test]
    fn anything_but_one_https_link_is_not() {
        for body in [
            "look https://tenor.com/view/x",
            "https://tenor.com/a https://tenor.com/b",
            "http://tenor.com/view/x",
            "tenor.com/view/x",
            "hello",
            "",
        ] {
            assert_eq!(LoneLink::of(body), None, "{body:?}");
        }
    }
}
