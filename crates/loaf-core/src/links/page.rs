//! Reading a page's `OpenGraph` tags.

use core::cell::RefCell;
use std::collections::HashMap;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use html5ever::{LocalName, TokenizerResult, local_name};
use url::Url;

use super::{PageImage, PageMedia};
use crate::timeline::PixelSize;

/// What the page `html`, fetched from `page`, offers to show. Links resolve
/// against `page`; only https ones count.
pub(super) fn media(html: &str, page: &Url) -> PageMedia {
    let tags = meta_tags(html);
    let link = |key: &str| {
        let value = tags.get(key)?;
        page.join(value).ok().filter(|url| url.scheme() == "https")
    };
    let side = |key: &str| tags.get(key)?.trim().parse::<u32>().ok();
    let image = link("og:image:secure_url")
        .or_else(|| link("og:image"))
        .or_else(|| link("twitter:image"))
        .map(|url| PageImage {
            url,
            size: side("og:image:width")
                .zip(side("og:image:height"))
                .and_then(|(width, height)| PixelSize::new(width, height)),
        });
    let video = link("og:video:secure_url").or_else(|| link("og:video"));
    PageMedia { image, video }
}

/// The page's `<meta property|name=… content=…>` tags before its body, the
/// first of each key.
fn meta_tags(html: &str) -> HashMap<String, String> {
    let tokenizer = Tokenizer::new(MetaTags::default(), TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    while let TokenizerResult::Script(()) = tokenizer.feed(&input) {}
    tokenizer.end();
    tokenizer.sink.tags.into_inner()
}

/// Collects meta tags until the body starts.
#[derive(Default)]
struct MetaTags {
    /// Each key's content.
    tags: RefCell<HashMap<String, String>>,
    /// Whether the body has started, after which nothing is collected.
    done: RefCell<bool>,
}

impl TokenSink for MetaTags {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        let Token::TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        if *self.done.borrow() || tag.kind != TagKind::StartTag {
            return TokenSinkResult::Continue;
        }
        let attribute = |name: LocalName| {
            tag.attrs
                .iter()
                .find(|attribute| attribute.name.local == name)
                .map(|attribute| attribute.value.to_string())
        };
        match tag.name {
            local_name!("meta") => {
                if let Some(key) = attribute(local_name!("property")).or_else(|| attribute(local_name!("name")))
                    && let Some(content) = attribute(local_name!("content"))
                {
                    self.tags
                        .borrow_mut()
                        .entry(key.trim().to_ascii_lowercase())
                        .or_insert(content);
                }
            }
            local_name!("body") => *self.done.borrow_mut() = true,
            _ => {}
        }
        TokenSinkResult::Continue
    }

    fn end(&self) {}

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn page() -> Url {
        Url::parse("https://tenor.com/view/stagger-dog").unwrap()
    }

    fn url(link: &str) -> Url {
        Url::parse(link).unwrap()
    }

    #[test]
    fn the_og_image_and_its_size_are_read() {
        let html = r#"<html><head>
            <meta property="og:image" content="https://media1.tenor.com/m/x/dog.gif">
            <meta property="og:image:width" content="400">
            <meta property="og:image:height" content="300">
            </head><body></body></html>"#;

        assert_eq!(
            media(html, &page()).image,
            Some(PageImage {
                url: url("https://media1.tenor.com/m/x/dog.gif"),
                size: PixelSize::new(400, 300),
            })
        );
    }

    #[test]
    fn the_secure_url_is_read_before_the_plain_one() {
        let html = r#"<meta property="og:image" content="https://a.example/plain.gif">
            <meta property="og:image:secure_url" content="https://a.example/secure.gif">"#;

        assert_eq!(
            media(html, &page()).image.map(|image| image.url),
            Some(url("https://a.example/secure.gif"))
        );
    }

    #[test]
    fn the_twitter_image_stands_in_for_a_missing_og_image() {
        let html = r#"<meta name="twitter:image" content="https://a.example/card.gif">"#;

        assert_eq!(
            media(html, &page()).image.map(|image| image.url),
            Some(url("https://a.example/card.gif"))
        );
    }

    #[test]
    fn a_relative_link_resolves_against_the_page() {
        let html = r#"<meta property="og:image" content="/media/dog.gif">"#;

        assert_eq!(
            media(html, &page()).image.map(|image| image.url),
            Some(url("https://tenor.com/media/dog.gif"))
        );
    }

    #[test]
    fn a_plain_http_image_is_not_shown() {
        let html = r#"<meta property="og:image" content="http://a.example/dog.gif">"#;

        assert_eq!(media(html, &page()).image, None);
    }

    #[test]
    fn the_og_video_is_read() {
        let html = r#"<meta property="og:video" content="https://media.tenor.com/x/dog.mp4">"#;

        assert_eq!(
            media(html, &page()).video,
            Some(url("https://media.tenor.com/x/dog.mp4"))
        );
    }

    #[test]
    fn a_size_no_image_can_have_is_no_size() {
        let html = r#"<meta property="og:image" content="https://a.example/dog.gif">
            <meta property="og:image:width" content="0">
            <meta property="og:image:height" content="300">"#;

        assert_eq!(media(html, &page()).image.and_then(|image| image.size), None);
    }

    #[test]
    fn tags_in_the_body_are_not_read() {
        let html = r#"<html><head></head><body>
            <meta property="og:image" content="https://a.example/dog.gif"></body></html>"#;

        assert_eq!(media(html, &page()), PageMedia::default());
    }

    #[test]
    fn a_page_without_tags_offers_nothing() {
        assert_eq!(
            media("<html><head><title>x</title></head></html>", &page()),
            PageMedia::default()
        );
    }
}
