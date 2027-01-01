//! A message that is only a link, and what its page offers to show: the
//! page's `OpenGraph` image (an animated GIF on GIF sites) and video.

use alloc::sync::Arc;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use url::Url;

use crate::core::CoreRuntime;
use crate::ports::web_pages::{WebPageError, WebPages};
use crate::settings::{LinkPreviews, Settings};
use crate::timeline::PixelSize;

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
    /// The page has nothing to show.
    #[error("{host}'s page has no image to show")]
    NothingToShow { host: String },
    /// The page or its image couldn't be fetched.
    #[error(transparent)]
    Fetch(#[from] WebPageError),
}

/// Previews link-only messages, unless the settings say not to: first the
/// page, for the image it offers, then that image.
pub struct Links {
    /// What the fetches run on.
    runtime: Arc<CoreRuntime>,
    /// Whether previews are on.
    settings: Arc<Settings>,
    /// Fetches the pages and images.
    web: Arc<dyn WebPages>,
    /// The image each link's page offers, as fetched so far this session.
    pages: Arc<Mutex<HashMap<LoneLink, PageImage>>>,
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
            pages: Arc::default(),
            images: Arc::default(),
        }
    }

    /// The image `link`'s page offers, kept for the session once fetched.
    ///
    /// # Errors
    ///
    /// [`LinkPreviewError::Off`] when previews are switched off, and nothing
    /// is fetched; [`LinkPreviewError::NothingToShow`] when the page has no
    /// image; [`LinkPreviewError::Fetch`] when the page couldn't be fetched.
    pub fn page(&self, link: &LoneLink) -> impl Future<Output = Result<PageImage, LinkPreviewError>> + Send + use<> {
        let on = self.on();
        let (runtime, web, pages, link) = (
            Arc::clone(&self.runtime),
            Arc::clone(&self.web),
            Arc::clone(&self.pages),
            link.clone(),
        );
        async move {
            if !on {
                return Err(LinkPreviewError::Off);
            }
            if let Some(image) = lock(&pages).get(&link).cloned() {
                return Ok(image);
            }
            let image = runtime
                .run(async move {
                    let page = web.page(link.url()).await?;
                    page::media(&page.html, &page.url)
                        .image
                        .ok_or_else(|| LinkPreviewError::NothingToShow {
                            host: link.host().to_owned(),
                        })
                        .map(|image| (link, image))
                })
                .await;
            let (link, image) = image?;
            lock(&pages).insert(link, image.clone());
            Ok(image)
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
