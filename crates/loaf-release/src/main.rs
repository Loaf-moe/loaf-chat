//! The release's own steps that are written in Rust.
//!
//! - `loaf-release feeds <version> <build> <dmg> <minimum macOS> <AppImage> <out folder>`
//!   writes `appcast.xml` and `latest.json` into the folder, signed with the
//!   keys in `SPARKLE_PRIVATE_KEY` and `APPIMAGE_PRIVATE_KEY`.
//! - `loaf-release embed-sparkle <app> <cache folder> <identity>` puts
//!   Sparkle into the macOS bundle, configured and signed.
//! - `loaf-release verify-sparkle <app>` checks the signed bundle.

use core::num::ParseIntError;
use std::env;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use loaf_release::feed::{FeedError, Keys, ReleaseFiles, appcast, latest_json};
use loaf_release::sparkle::{embed_sparkle, verify_sparkle};

/// How the command is called.
const USAGE: &str = "usage: loaf-release feeds <version> <build> <dmg> <minimum macOS> <AppImage> <out folder>
       loaf-release embed-sparkle <app> <cache folder> <identity>
       loaf-release verify-sparkle <app>";

/// Why the feeds were not written.
#[derive(Debug, thiserror::Error)]
enum Failure {
    /// The arguments are not the command's.
    #[error("{USAGE}")]
    Usage,
    /// The version is not one.
    #[error("{text} is not a version: {source}")]
    Version {
        /// What was given.
        text: String,
        /// Why it is no version.
        source: semver::Error,
    },
    /// The build number is not one.
    #[error("{text} is not a build number: {source}")]
    Build {
        /// What was given.
        text: String,
        /// Why it is no build number.
        source: ParseIntError,
    },
    /// A feed could not be made.
    #[error(transparent)]
    Feed(#[from] FeedError),
    /// Sparkle could not be embedded, or the bundle is not right.
    #[error(transparent)]
    Sparkle(#[from] gpui_updater_release::Error),
    /// A feed could not be written.
    #[error("couldn't write {}: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// The system's error.
        source: io::Error,
    },
}

/// Writes `text` to `path`.
fn write(path: &Path, text: &str) -> Result<(), Failure> {
    fs::write(path, text).map_err(|source| Failure::Write {
        path: path.to_path_buf(),
        source,
    })
}

/// Writes the feeds for `version` and `build` into `out`. `minimum_macos` is
/// the oldest macOS the app in `dmg` runs on.
fn write_feeds(
    version: &str,
    build: &str,
    dmg: &str,
    minimum_macos: &str,
    appimage: &str,
    out: &str,
) -> Result<(), Failure> {
    let parsed_version = version.parse().map_err(|source| Failure::Version {
        text: version.to_owned(),
        source,
    })?;
    let parsed_build = build.parse().map_err(|source| Failure::Build {
        text: build.to_owned(),
        source,
    })?;
    let keys = Keys::read(|name| env::var(name).ok())?;
    let release = ReleaseFiles::new(
        parsed_version,
        parsed_build,
        PathBuf::from(dmg),
        minimum_macos.parse()?,
        PathBuf::from(appimage),
    );
    let folder = Path::new(out);
    write(&folder.join("appcast.xml"), &appcast(&release, &keys.sparkle)?)?;
    write(&folder.join("latest.json"), &latest_json(&release, &keys.appimage)?)
}

/// Does what the arguments ask for.
fn run(arguments: &[String]) -> Result<(), Failure> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match *words.as_slice() {
        ["feeds", version, build, dmg, minimum_macos, appimage, out] => {
            write_feeds(version, build, dmg, minimum_macos, appimage, out)
        }
        ["embed-sparkle", app, cache, identity] => Ok(embed_sparkle(Path::new(app), Path::new(cache), identity)?),
        ["verify-sparkle", app] => Ok(verify_sparkle(Path::new(app))?),
        _ => Err(Failure::Usage),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            // Nothing is left to do if the terminal itself is gone.
            drop(writeln!(io::stderr(), "loaf-release: {failure}"));
            ExitCode::FAILURE
        }
    }
}
