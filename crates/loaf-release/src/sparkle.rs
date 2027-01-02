//! Sparkle inside the macOS bundle: the framework, the keys it reads from
//! `Info.plist`, its signature, and the check that all three are right.

use std::path::Path;

use gpui_updater_release::Error;
use gpui_updater_release::sparkle::{
    BundleCheck, CodesignOptions, EmbedOptions, SparkleRelease, SparkleSettings, codesign_sparkle, embed, verify_bundle,
};

use crate::feed::SPARKLE_PUBLIC_KEY;

/// The feed Sparkle reads.
pub const FEED_URL: &str = "https://get.loaf.moe/appcast.xml";

/// The identity `codesign` takes for a signature with no certificate.
const AD_HOC: &str = "-";

/// How often Sparkle checks the feed, in seconds.
const CHECK_EVERY: u64 = 3600;

/// What Sparkle reads from `Info.plist`: it checks the feed every hour and
/// installs what it finds without asking. The bundle's build number is what
/// it compares, so the build need not equal the version.
fn settings() -> Result<SparkleSettings, Error> {
    Ok(SparkleSettings::new(FEED_URL, SPARKLE_PUBLIC_KEY)?
        .enable_automatic_checks(true)
        .allows_automatic_updates(true)
        .automatically_update(true)
        .scheduled_check_interval(CHECK_EVERY)
        .allow_any_bundle_version())
}

/// Puts the pinned Sparkle release into the bundle at `app`, writes its
/// settings into `Info.plist` and signs its code as `identity`. The release
/// is downloaded into `cache` and checked against its pinned hash. The app
/// itself is signed afterwards, by the caller.
///
/// # Errors
/// Whatever step failed, as the library reports it.
pub fn embed_sparkle(app: &Path, cache: &Path, identity: &str) -> Result<(), Error> {
    let sparkle = SparkleRelease::pinned().fetch(cache)?;
    embed(app, &sparkle, &EmbedOptions::default())?;
    settings()?.apply(&app.join("Contents/Info.plist"))?;
    let mut signing = CodesignOptions::new(identity);
    // Apple's timestamp server only answers for a real certificate, and the
    // hardened runtime only loads libraries signed by the app's own team,
    // which an ad hoc signature has none of.
    let certified = identity != AD_HOC;
    signing.timestamp = certified;
    signing.hardened_runtime = certified;
    codesign_sparkle(app, &signing)
}

/// Checks the signed bundle at `app`: Sparkle is embedded, `Info.plist`
/// holds the settings, and the app and Sparkle's code carry one signature
/// that `codesign --verify --deep --strict` accepts.
///
/// # Errors
/// Every problem found, in one error.
pub fn verify_sparkle(app: &Path) -> Result<(), Error> {
    verify_bundle(app, &BundleCheck::new(Some(settings()?)))
}
