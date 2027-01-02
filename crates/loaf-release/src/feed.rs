//! `appcast.xml`, which Sparkle on macOS and the AppImage's updater read,
//! and `latest.json`, which the AppImages of the Dart app read.

use core::str::FromStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_compact::KeyPair;
use gpui_updater_release::{Appcast, AppcastItem, Enclosure, SparkleKey, sha256_file};
use semver::Version;
use serde_json::json;

/// The public half of the key the appcast's downloads are signed with,
/// which every installed app holds.
pub const SPARKLE_PUBLIC_KEY: &str = include_str!("../../../tool/release/keys/sparkle.pub").trim_ascii();
/// The public half of the key `latest.json` is signed with, which the Dart
/// app's AppImages hold.
pub const APPIMAGE_PUBLIC_KEY: &str = include_str!("../../../tool/release/keys/appimage.pub").trim_ascii();
/// The environment variable that holds the appcast's signing key.
const SPARKLE_PRIVATE_KEY: &str = "SPARKLE_PRIVATE_KEY";
/// The environment variable that holds `latest.json`'s signing key.
const APPIMAGE_PRIVATE_KEY: &str = "APPIMAGE_PRIVATE_KEY";
/// Where GitHub serves the files of the repository's releases.
const RELEASES: &str = "https://github.com/Loaf-moe/loaf-chat/releases/download";
/// The page the feed belongs to.
const SITE: &str = "https://get.loaf.moe";

/// A feed that could not be written.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// A signing key's environment variable is not set.
    #[error("{0} is not set")]
    KeyMissing(&'static str),
    /// `SPARKLE_PRIVATE_KEY` does not hold a key.
    #[error("{SPARKLE_PRIVATE_KEY} can't be read as a key: {0}")]
    SparkleKeyUnreadable(#[source] gpui_updater_release::Error),
    /// `APPIMAGE_PRIVATE_KEY` does not hold a key.
    #[error("{APPIMAGE_PRIVATE_KEY} can't be read as a key: {0}")]
    AppImageKeyUnreadable(#[source] ed25519_compact::Error),
    /// The oldest macOS the disk image runs on is not a version.
    #[error("{0:?} is not a macOS version like 15.0")]
    NotAMacosVersion(String),
    /// A signing key is not the one the installed apps check against.
    #[error("{name} is not the key releases are signed with: its public half is {found}, and {published} is published")]
    WrongKey {
        /// The environment variable.
        name: &'static str,
        /// The public half of the key it holds.
        found: String,
        /// The public half in `tool/release/keys`.
        published: &'static str,
    },
    /// A release's file has no name to serve it under.
    #[error("{} has no file name", .0.display())]
    NoFileName(PathBuf),
    /// A release's file could not be read.
    #[error("couldn't read {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The system's error.
        source: io::Error,
    },
    /// A release's file could not be hashed or signed, or the appcast is
    /// not one Sparkle reads.
    #[error(transparent)]
    Appcast(#[from] gpui_updater_release::Error),
}

/// A macOS version: numbers separated by dots, as `LSMinimumSystemVersion`
/// and the appcast write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosVersion(String);

impl FromStr for MacosVersion {
    type Err = FeedError;

    fn from_str(text: &str) -> Result<Self, FeedError> {
        let numbered = text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
        if numbered {
            Ok(Self(text.to_owned()))
        } else {
            Err(FeedError::NotAMacosVersion(text.to_owned()))
        }
    }
}

/// The files of one release, and where they are downloaded from.
#[derive(Debug, Clone)]
pub struct ReleaseFiles {
    /// The release's version, as its tag names it.
    version: Version,
    /// The release's build number.
    build: u64,
    /// The macOS disk image.
    dmg: PathBuf,
    /// The oldest macOS the disk image's app runs on.
    minimum_macos: MacosVersion,
    /// The Linux AppImage.
    appimage: PathBuf,
    /// The address the files are served under.
    downloads: String,
}

impl ReleaseFiles {
    /// The files of release `version`, build `build`, served as the assets
    /// of its GitHub release. `minimum_macos` is the oldest macOS the app in
    /// `dmg` runs on.
    #[must_use]
    pub fn new(version: Version, build: u64, dmg: PathBuf, minimum_macos: MacosVersion, appimage: PathBuf) -> Self {
        let downloads = format!("{RELEASES}/v{version}");
        Self {
            version,
            build,
            dmg,
            minimum_macos,
            appimage,
            downloads,
        }
    }

    /// The same files, served under `downloads`.
    #[must_use]
    pub fn served_from(mut self, downloads: impl Into<String>) -> Self {
        self.downloads = downloads.into();
        self
    }

    /// The address `file` is downloaded from.
    fn url_of(&self, file: &Path) -> Result<String, FeedError> {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| FeedError::NoFileName(file.to_path_buf()))?;
        Ok(format!("{}/{name}", self.downloads))
    }
}

/// The key `latest.json` is signed with.
pub struct AppImageKey(KeyPair);

impl AppImageKey {
    /// The key in `pem`, as `openssl genpkey -algorithm ed25519` writes it.
    ///
    /// # Errors
    ///
    /// `pem` is not such a key.
    pub fn from_pem(pem: &str) -> Result<Self, FeedError> {
        KeyPair::from_pem(pem)
            .map(Self)
            .map_err(FeedError::AppImageKeyUnreadable)
    }

    /// The key's public half, in base64.
    fn public_key_base64(&self) -> String {
        STANDARD.encode(self.0.pk.as_ref())
    }

    /// The signature of `text`, in base64.
    fn sign(&self, text: &str) -> String {
        STANDARD.encode(self.0.sk.sign(text, None).as_ref())
    }
}

/// The two keys a release's feeds are signed with.
pub struct Keys {
    /// Signs the appcast's downloads.
    pub sparkle: SparkleKey,
    /// Signs `latest.json`.
    pub appimage: AppImageKey,
}

impl Keys {
    /// The keys in the environment `var` reads, checked against the public
    /// halves the installed apps hold.
    ///
    /// # Errors
    ///
    /// A variable is unset, holds no key, or holds a key other than the
    /// published one.
    pub fn read(var: impl Fn(&'static str) -> Option<String>) -> Result<Self, FeedError> {
        let sparkle = var(SPARKLE_PRIVATE_KEY).ok_or(FeedError::KeyMissing(SPARKLE_PRIVATE_KEY))?;
        let appimage = var(APPIMAGE_PRIVATE_KEY).ok_or(FeedError::KeyMissing(APPIMAGE_PRIVATE_KEY))?;
        let sparkle = SparkleKey::from_base64(&sparkle).map_err(FeedError::SparkleKeyUnreadable)?;
        let appimage = AppImageKey::from_pem(&appimage)?;
        check_published(SPARKLE_PRIVATE_KEY, sparkle.public_key_base64(), SPARKLE_PUBLIC_KEY)?;
        check_published(APPIMAGE_PRIVATE_KEY, appimage.public_key_base64(), APPIMAGE_PUBLIC_KEY)?;
        Ok(Self { sparkle, appimage })
    }
}

/// Checks that the key in `name` has the `published` public half: a release
/// signed with any other key is one no installed app accepts.
fn check_published(name: &'static str, found: String, published: &'static str) -> Result<(), FeedError> {
    if found == published {
        Ok(())
    } else {
        Err(FeedError::WrongKey { name, found, published })
    }
}

/// `appcast.xml` for `release`: the disk image for Sparkle on Apple
/// silicon, and the AppImage for the Linux updater, each signed with `key`.
///
/// # Errors
///
/// A file could not be read, or has no name.
pub fn appcast(release: &ReleaseFiles, key: &SparkleKey) -> Result<String, FeedError> {
    let build = release.build.to_string();
    let version = release.version.to_string();
    let dmg = Enclosure::for_file(&release.dmg, release.url_of(&release.dmg)?, Some(key))?;
    let appimage = Enclosure::for_file(&release.appimage, release.url_of(&release.appimage)?, Some(key))?.os("linux");
    let appcast = Appcast::new("Loaf Chat", SITE)
        .item(
            AppcastItem::new(build.clone(), dmg)
                .short_version(version.clone())
                .hardware_requirements("arm64")
                // Sparkle leaves a Mac on an older macOS where it is.
                .minimum_system_version(release.minimum_macos.0.clone()),
        )
        .item(AppcastItem::new(build, appimage).short_version(version));
    appcast.validate()?;
    Ok(appcast.render())
}

/// `latest.json` for `release`: where its AppImage is, its hash and size,
/// and `key`'s signature over the text the Dart app rebuilds and checks.
///
/// # Errors
///
/// The AppImage could not be read, or has no name.
pub fn latest_json(release: &ReleaseFiles, key: &AppImageKey) -> Result<String, FeedError> {
    let (version, build, appimage) = (&release.version, release.build, &release.appimage);
    let sha256 = sha256_file(appimage)?;
    let size = fs::metadata(appimage)
        .map_err(|source| FeedError::Read {
            path: appimage.clone(),
            source,
        })?
        .len();
    let signature = key.sign(&format!("loaf-chat-appimage\n{version}\n{build}\n{sha256}"));
    let feed = json!({
        "version": version.to_string(),
        "build": build,
        "appimage": {
            "url": release.url_of(appimage)?,
            "sha256": sha256,
            "size": size,
            "signature": signature,
        },
    });
    Ok(format!("{feed:#}\n"))
}

#[cfg(test)]
mod unit_tests {
    use std::fs;
    use std::path::Path;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use ed25519_compact::{KeyPair, PublicKey, Seed, Signature};
    use gpui_updater_core::verify::verify_ed25519;
    use gpui_updater_release::SparkleKey;
    use serde_json::Value;
    use tempfile::TempDir;

    use super::{AppImageKey, FeedError, Keys, MacosVersion, ReleaseFiles, appcast, latest_json};

    /// The files of release 0.2.0, build 1431, in a folder of their own.
    fn release(dir: &Path) -> ReleaseFiles {
        let dmg = dir.join("Loaf-Chat-0.2.0.dmg");
        let appimage = dir.join("Loaf-Chat-0.2.0-x86_64.AppImage");
        fs::write(&dmg, b"a disk image").unwrap();
        fs::write(&appimage, b"an AppImage").unwrap();
        ReleaseFiles::new("0.2.0".parse().unwrap(), 1431, dmg, "15.0".parse().unwrap(), appimage)
    }

    /// The `<item>` of `xml` that holds `marker`.
    fn item_with<'xml>(xml: &'xml str, marker: &str) -> &'xml str {
        xml.split("<item>")
            .skip(1)
            .find(|item| item.contains(marker))
            .unwrap_or_else(|| panic!("no item with {marker} in {xml}"))
    }

    /// The value of `name="..."` in `xml`.
    fn attribute<'xml>(xml: &'xml str, name: &str) -> &'xml str {
        let (_, after) = xml.split_once(&format!("{name}=\"")).unwrap();
        after.split_once('"').unwrap().0
    }

    #[test]
    fn the_mac_item_is_marked_arm64_and_carries_the_build() {
        let dir = TempDir::new().unwrap();
        let files = release(dir.path());
        let key = SparkleKey::generate();
        let xml = appcast(&files, &key).unwrap();
        let item = item_with(&xml, ".dmg");
        assert!(item.contains("<sparkle:version>1431</sparkle:version>"), "{item}");
        assert!(
            item.contains("<sparkle:shortVersionString>0.2.0</sparkle:shortVersionString>"),
            "{item}"
        );
        assert!(
            item.contains("<sparkle:hardwareRequirements>arm64</sparkle:hardwareRequirements>"),
            "{item}"
        );
        assert_eq!(
            attribute(item, "url"),
            "https://github.com/Loaf-moe/loaf-chat/releases/download/v0.2.0/Loaf-Chat-0.2.0.dmg"
        );
        verify_ed25519(
            &files.dmg,
            &key.public_key_base64(),
            attribute(item, "sparkle:edSignature"),
        )
        .unwrap();
    }

    #[test]
    fn the_mac_item_names_the_oldest_macos_that_runs_it() {
        let dir = TempDir::new().unwrap();
        let xml = appcast(&release(dir.path()), &SparkleKey::generate()).unwrap();
        assert!(
            item_with(&xml, ".dmg").contains("<sparkle:minimumSystemVersion>15.0</sparkle:minimumSystemVersion>"),
            "{xml}"
        );
        assert!(!item_with(&xml, ".AppImage").contains("minimumSystemVersion"), "{xml}");
    }

    #[test]
    fn a_macos_version_is_numbers_and_dots() {
        "26.0".parse::<MacosVersion>().unwrap();
        "15.6.1".parse::<MacosVersion>().unwrap();
        for text in ["", "sequoia", "15.", ".15", "15..0", "15.0\n26.0"] {
            assert!(
                matches!(text.parse::<MacosVersion>(), Err(FeedError::NotAMacosVersion(_))),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_linux_item_is_the_appimage_signed_for_its_updater() {
        let dir = TempDir::new().unwrap();
        let files = release(dir.path());
        let key = SparkleKey::generate();
        let xml = appcast(&files, &key).unwrap();
        let item = item_with(&xml, "sparkle:os=\"linux\"");
        assert!(
            item.contains("<sparkle:shortVersionString>0.2.0</sparkle:shortVersionString>"),
            "{item}"
        );
        assert_eq!(
            attribute(item, "url"),
            "https://github.com/Loaf-moe/loaf-chat/releases/download/v0.2.0/Loaf-Chat-0.2.0-x86_64.AppImage"
        );
        verify_ed25519(
            &files.appimage,
            &key.public_key_base64(),
            attribute(item, "sparkle:edSignature"),
        )
        .unwrap();
    }

    #[test]
    fn latest_json_is_signed_the_way_the_dart_app_checks() {
        let dir = TempDir::new().unwrap();
        let files = release(dir.path());
        let pair = KeyPair::from_seed(Seed::new([7; 32]));
        let key = AppImageKey::from_pem(&pair.sk.to_pem()).unwrap();
        let json: Value = serde_json::from_str(&latest_json(&files, &key).unwrap()).unwrap();

        assert_eq!(json["version"], "0.2.0");
        assert_eq!(json["build"], 1431_u64);
        assert_eq!(
            json["appimage"]["url"],
            "https://github.com/Loaf-moe/loaf-chat/releases/download/v0.2.0/Loaf-Chat-0.2.0-x86_64.AppImage"
        );
        assert_eq!(json["appimage"]["size"], 11_u64);
        let sha256 = json["appimage"]["sha256"].as_str().unwrap();
        assert_eq!(sha256, gpui_updater_release::sha256_file(&files.appimage).unwrap());
        let signed = format!("loaf-chat-appimage\n0.2.0\n1431\n{sha256}");
        let signature = STANDARD
            .decode(json["appimage"]["signature"].as_str().unwrap())
            .unwrap();
        PublicKey::from_slice(pair.pk.as_ref())
            .unwrap()
            .verify(signed, &Signature::from_slice(&signature).unwrap())
            .unwrap();
    }

    #[test]
    fn a_missing_key_is_named() {
        let keys = Keys::read(|name| (name == "SPARKLE_PRIVATE_KEY").then(|| SparkleKey::generate().to_base64()));
        assert!(
            matches!(keys, Err(FeedError::KeyMissing("APPIMAGE_PRIVATE_KEY"))),
            "{:?}",
            keys.err()
        );
        let keys = Keys::read(|_| None);
        assert!(
            matches!(keys, Err(FeedError::KeyMissing("SPARKLE_PRIVATE_KEY"))),
            "{:?}",
            keys.err()
        );
    }

    #[test]
    fn a_key_that_is_not_the_published_one_is_refused() {
        let pem = KeyPair::from_seed(Seed::new([7; 32])).sk.to_pem();
        let keys = Keys::read(|name| {
            Some(if name == "SPARKLE_PRIVATE_KEY" {
                SparkleKey::generate().to_base64()
            } else {
                pem.clone()
            })
        });
        assert!(
            matches!(
                keys,
                Err(FeedError::WrongKey {
                    name: "SPARKLE_PRIVATE_KEY",
                    found: _,
                    published: _
                })
            ),
            "{:?}",
            keys.err()
        );
    }

    #[test]
    fn a_key_that_cannot_be_read_is_named() {
        assert!(matches!(
            AppImageKey::from_pem("not a key"),
            Err(FeedError::AppImageKeyUnreadable(_))
        ));
    }
}
