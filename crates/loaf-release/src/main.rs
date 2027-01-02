//! `loaf-release feeds <version> <build> <dmg> <AppImage> <out folder>`
//! writes `appcast.xml` and `latest.json` into the folder, signed with the
//! keys in `SPARKLE_PRIVATE_KEY` and `APPIMAGE_PRIVATE_KEY`.

use std::env;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use loaf_release::feed::{FeedError, Keys, ReleaseFiles, appcast, latest_json};

/// How the command is called.
const USAGE: &str = "usage: loaf-release feeds <version> <build> <dmg> <AppImage> <out folder>";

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
    #[error("{0} is not a build number")]
    Build(String),
    /// A feed could not be made.
    #[error(transparent)]
    Feed(#[from] FeedError),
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

/// Writes the feeds the arguments ask for.
fn run(arguments: &[String]) -> Result<(), Failure> {
    let [command, version, build, dmg, appimage, out] = arguments else {
        return Err(Failure::Usage);
    };
    if command != "feeds" {
        return Err(Failure::Usage);
    }
    let version = version.parse().map_err(|source| Failure::Version {
        text: version.clone(),
        source,
    })?;
    let build = build.parse().map_err(|_| Failure::Build(build.clone()))?;
    let keys = Keys::read(|name| env::var(name).ok())?;
    let release = ReleaseFiles::new(version, build, PathBuf::from(dmg), PathBuf::from(appimage));
    let out = Path::new(out);
    write(&out.join("appcast.xml"), &appcast(&release, &keys.sparkle)?)?;
    write(&out.join("latest.json"), &latest_json(&release, &keys.appimage)?)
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
