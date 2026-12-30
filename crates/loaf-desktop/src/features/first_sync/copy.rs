//! What the first-sync page says, and the can't-reach banner the app shows
//! too. Labels are lowercase; sentences are capitalised and punctuated.

use loaf_core::rooms::RequiredFeature;

/// The heading's words before its emphasis.
pub const YOUR_LOAF_IS: &str = "Your loaf is";
/// The heading's emphasised last word.
pub const RISING: &str = "rising";
/// The line under the can't-reach banner's title.
pub const TRYING_AGAIN: &str = "Trying again.";
/// The way off the page.
pub const SIGN_OUT: &str = "sign out";

/// The count under the bar: `arrived` rooms of `expected`.
#[must_use]
pub fn rooms_arrived(arrived: u32, expected: u32) -> String {
    format!("{arrived} of {expected} rooms")
}

/// The line under the bar until `server` has said how many rooms there are.
#[must_use]
pub fn connecting_to(server: &str) -> String {
    format!("connecting to {server}")
}

/// The can't-reach banner's title.
#[must_use]
pub fn cant_reach(server: &str) -> String {
    format!("can't reach {server}")
}

/// The unsupported banner's title.
#[must_use]
pub fn cant_sync_with(server: &str) -> String {
    format!("can't sync with {server}")
}

/// The unsupported banner's line: what `server` lacks, by name and MSC.
#[must_use]
pub fn lacks_feature(server: &str, feature: RequiredFeature) -> String {
    let name = match feature {
        RequiredFeature::SimplifiedSlidingSync => "Simplified Sliding Sync",
    };
    format!("{server} doesn't support {name} (MSC{}).", feature.msc())
}
