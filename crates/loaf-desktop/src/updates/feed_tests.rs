//! The updater an AppImage runs, against a feed served on this machine.

use core::time::Duration;
use std::fs;
use std::path::PathBuf;

use gpui::{Entity, TestAppContext};
use gpui_updater::{ErrorKind, UpdateStatus, Updater};
use gpui_updater_release::{Appcast, AppcastItem, Enclosure, SparkleKey};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::engine_updater;

const OLD: &[u8] = b"the AppImage that is running";
const NEW: &[u8] = b"the AppImage of the next release";

/// A feed with one release for Linux, and the installed AppImage it would
/// replace.
struct Feed {
    runtime: Runtime,
    server: MockServer,
    /// The key the app trusts.
    trusted: SparkleKey,
    dir: TempDir,
}

impl Feed {
    /// Serves `version`, its AppImage signed by `signer`, or by the key the
    /// app trusts when there is none.
    fn serving(version: &str, signer: Option<&SparkleKey>) -> Self {
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(MockServer::start());
        let trusted = SparkleKey::generate();
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("Loaf.AppImage"), OLD).unwrap();
        let released = dir.path().join("released.AppImage");
        fs::write(&released, NEW).unwrap();
        let enclosure = Enclosure::for_file(
            &released,
            format!("{}/Loaf-Chat-{version}-x86_64.AppImage", server.uri()),
            Some(signer.unwrap_or(&trusted)),
        )
        .unwrap()
        .os("linux");
        let appcast = Appcast::new("Loaf Chat", "https://get.loaf.moe")
            .item(AppcastItem::new("1431", enclosure).short_version(version))
            .render();
        runtime.block_on(async {
            Mock::given(method("GET"))
                .and(path("/appcast.xml"))
                .respond_with(ResponseTemplate::new(200).set_body_string(appcast))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/Loaf-Chat-{version}-x86_64.AppImage")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(NEW))
                .mount(&server)
                .await;
        });
        Self {
            runtime,
            server,
            trusted,
            dir,
        }
    }

    fn installed(&self) -> PathBuf {
        self.dir.path().join("Loaf.AppImage")
    }

    /// The updater of release 0.2.0 on this feed, once it has nothing left
    /// to do.
    fn updater(&self, cx: &mut TestAppContext) -> Entity<Updater> {
        let feed = format!("{}/appcast.xml", self.server.uri());
        let updater = cx.update(|cx| {
            engine_updater(
                &feed,
                &self.trusted.public_key_base64(),
                &"0.2.0".parse().unwrap(),
                &self.installed(),
                cx,
            )
        });
        for _ in 0..50 {
            cx.run_until_parked();
            if !updater.read_with(cx, |updater, _| updater.status().is_busy()) {
                break;
            }
            cx.executor().advance_clock(Duration::from_millis(200));
        }
        updater
    }

    fn downloads(&self) -> usize {
        self.runtime
            .block_on(self.server.received_requests())
            .unwrap()
            .iter()
            .filter(|request| request.url.path().ends_with(".AppImage"))
            .count()
    }
}

#[gpui::test]
fn a_signed_newer_release_is_downloaded_for_the_next_start(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.1", None);
    let updater = feed.updater(cx);
    assert_eq!(
        updater.read_with(cx, |updater, _| updater.status().clone()),
        UpdateStatus::Staged("0.2.1".parse().unwrap())
    );
    assert_eq!(feed.downloads(), 1);
}

#[gpui::test]
fn restarting_replaces_the_appimage(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.1", None);
    let updater = feed.updater(cx);
    updater.update(cx, |updater, cx| updater.restart(cx));
    assert_eq!(fs::read(feed.installed()).unwrap(), NEW);
}

#[gpui::test]
fn a_badly_signed_release_leaves_the_appimage(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.1", Some(&SparkleKey::generate()));
    let updater = feed.updater(cx);
    let status = updater.read_with(cx, |updater, _| updater.status().clone());
    assert!(
        matches!(&status, UpdateStatus::Errored(error) if error.kind() == ErrorKind::Verification),
        "{status:?}"
    );
    assert_eq!(fs::read(feed.installed()).unwrap(), OLD);
}

#[gpui::test]
fn the_running_release_downloads_nothing(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.0", None);
    let updater = feed.updater(cx);
    assert_eq!(
        updater.read_with(cx, |updater, _| updater.status().clone()),
        UpdateStatus::UpToDate
    );
    assert_eq!(feed.downloads(), 0);
}

#[gpui::test]
fn a_staged_release_is_not_fetched_again_an_hour_later(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.1", None);
    let updater = feed.updater(cx);
    cx.executor().advance_clock(Duration::from_secs(2 * 60 * 60));
    cx.run_until_parked();
    assert_eq!(
        updater.read_with(cx, |updater, _| updater.status().clone()),
        UpdateStatus::Staged("0.2.1".parse().unwrap())
    );
    assert_eq!(feed.downloads(), 1);
}

#[gpui::test]
fn a_release_that_comes_out_later_is_found_within_the_hour(cx: &mut TestAppContext) {
    let feed = Feed::serving("0.2.0", None);
    let updater = feed.updater(cx);
    let appcasts = |feed: &Feed| {
        feed.runtime
            .block_on(feed.server.received_requests())
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == "/appcast.xml")
            .count()
    };
    assert_eq!(appcasts(&feed), 1);
    cx.executor().advance_clock(Duration::from_secs(61 * 60));
    cx.run_until_parked();
    assert_eq!(appcasts(&feed), 2);
    drop(updater);
}
