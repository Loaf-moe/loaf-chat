//! Previews of link-only messages, and the web client that fetches them.

use loaf_core::links::http::HttpWebPages;
use loaf_core::links::{LinkPreviewError, LoneLink, PageImage};
use loaf_core::ports::web_pages::{WebPageError, WebPages as _};
use loaf_core::settings::LinkPreviews;
use loaf_core::timeline::PixelSize;
use matrix_sdk::reqwest::Client;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::support::TestDevice;

const PAGE: &str = "https://tenor.com/view/stagger-dog";
const GIF: &str = "https://media1.tenor.com/m/x/dog.gif";

fn url(link: &str) -> Url {
    Url::parse(link).unwrap()
}

fn link() -> LoneLink {
    LoneLink::of(PAGE).unwrap()
}

/// Tenor's page for the dog, and its GIF.
fn put_up_the_dog(device: &TestDevice) {
    device.web_pages.put_page(
        &url(PAGE),
        r#"<head><meta property="og:image" content="https://media1.tenor.com/m/x/dog.gif">
        <meta property="og:image:width" content="400"><meta property="og:image:height" content="300"></head>"#,
    );
    device.web_pages.put_image(&url(GIF), b"GIF89a");
}

/// The dog's GIF as the page offers it.
fn dog_image() -> PageImage {
    PageImage {
        url: url(GIF),
        size: PixelSize::new(400, 300),
    }
}

#[tokio::test]
async fn a_links_page_offers_its_image_at_its_size() {
    let device = TestDevice::new();
    put_up_the_dog(&device);
    let core = device.launch().await;

    let image = core.links().page(&link()).await;

    assert_eq!(image, Ok(dog_image()));
}

#[tokio::test]
async fn a_pages_image_is_fetched_whole() {
    let device = TestDevice::new();
    put_up_the_dog(&device);
    let core = device.launch().await;

    let bytes = core.links().image(&dog_image()).await.unwrap();

    assert_eq!(&*bytes, b"GIF89a");
}

#[tokio::test]
async fn a_page_with_no_image_has_nothing_to_show() {
    let device = TestDevice::new();
    device.web_pages.put_page(&url(PAGE), "<head><title>dog</title></head>");
    let core = device.launch().await;

    let image = core.links().page(&link()).await;

    assert_eq!(
        image,
        Err(LinkPreviewError::NothingToShow {
            host: "tenor.com".to_owned()
        })
    );
}

#[tokio::test]
async fn a_page_that_cant_be_fetched_says_why() {
    let device = TestDevice::new();
    let refused = WebPageError::Refused {
        host: "tenor.com".to_owned(),
        status: 404,
    };
    device.web_pages.fail(&url(PAGE), refused.clone());
    let core = device.launch().await;

    let image = core.links().page(&link()).await;

    assert_eq!(image, Err(LinkPreviewError::Fetch(refused)));
}

#[tokio::test]
async fn an_image_that_cant_be_fetched_says_why() {
    let device = TestDevice::new();
    let unreachable = WebPageError::CouldntReach {
        host: "media1.tenor.com".to_owned(),
    };
    device.web_pages.fail(&url(GIF), unreachable.clone());
    let core = device.launch().await;

    let bytes = core.links().image(&dog_image()).await;

    assert_eq!(bytes, Err(LinkPreviewError::Fetch(unreachable)));
}

#[tokio::test]
async fn with_previews_off_nothing_is_fetched() {
    let device = TestDevice::new();
    put_up_the_dog(&device);
    let core = device.launch().await;
    core.settings().set_link_previews(LinkPreviews::Off).await.unwrap();

    let image = core.links().page(&link()).await;
    let bytes = core.links().image(&dog_image()).await;

    assert_eq!(
        (image, bytes, device.web_pages.fetches()),
        (Err(LinkPreviewError::Off), Err(LinkPreviewError::Off), 0)
    );
}

#[tokio::test]
async fn a_page_and_image_once_fetched_are_kept_for_the_session() {
    let device = TestDevice::new();
    put_up_the_dog(&device);
    let core = device.launch().await;

    for _ in 0..2_u8 {
        let image = core.links().page(&link()).await.unwrap();
        core.links().image(&image).await.unwrap();
    }

    assert_eq!(device.web_pages.fetches(), 2);
}

/// The web client, fetching from `server` without the public-only checks.
fn web() -> HttpWebPages {
    HttpWebPages::new(Client::new())
}

async fn serving(at: &str, response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn the_client_reads_a_page_from_where_it_ends_up() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/old"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/new"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/new"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<head></head>", "text/html; charset=utf-8"))
        .mount(&server)
        .await;

    let page = web().page(&url(&format!("{}/old", server.uri()))).await.unwrap();

    assert_eq!((page.url.path(), page.html.as_str()), ("/new", "<head></head>"));
}

#[tokio::test]
async fn the_client_says_when_a_page_isnt_one() {
    let server = serving("/x", ResponseTemplate::new(200).set_body_raw("{}", "application/json")).await;

    let page = web().page(&url(&format!("{}/x", server.uri()))).await;

    assert_eq!(
        page,
        Err(WebPageError::NotAPage {
            host: "127.0.0.1".to_owned()
        })
    );
}

#[tokio::test]
async fn the_client_says_when_the_host_refuses() {
    let server = serving("/x", ResponseTemplate::new(404)).await;

    let page = web().page(&url(&format!("{}/x", server.uri()))).await;

    assert_eq!(
        page,
        Err(WebPageError::Refused {
            host: "127.0.0.1".to_owned(),
            status: 404
        })
    );
}

#[tokio::test]
async fn the_client_fetches_an_image_whole() {
    let server = serving(
        "/dog.gif",
        ResponseTemplate::new(200).set_body_raw(&b"GIF89a"[..], "image/gif"),
    )
    .await;

    let image = web().image(&url(&format!("{}/dog.gif", server.uri()))).await;

    assert_eq!(image, Ok(b"GIF89a".to_vec()));
}

#[tokio::test]
async fn the_client_says_when_an_image_isnt_one() {
    let server = serving(
        "/dog.gif",
        ResponseTemplate::new(200).set_body_raw("<html>", "text/html"),
    )
    .await;

    let image = web().image(&url(&format!("{}/dog.gif", server.uri()))).await;

    assert_eq!(
        image,
        Err(WebPageError::NotAnImage {
            host: "127.0.0.1".to_owned()
        })
    );
}
