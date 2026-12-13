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

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_count_names_both_numbers() {
        assert_eq!(rooms_arrived(130, 310), "130 of 310 rooms");
    }

    #[test]
    fn connecting_names_the_server() {
        assert_eq!(connecting_to("loaf.moe"), "connecting to loaf.moe");
    }

    #[test]
    fn cant_reach_names_the_server() {
        assert_eq!(cant_reach("loaf.moe"), "can't reach loaf.moe");
        assert_eq!(TRYING_AGAIN, "Trying again.");
    }

    #[test]
    fn unsupported_names_the_server_the_feature_and_its_msc() {
        assert_eq!(cant_sync_with("loaf.example"), "can't sync with loaf.example");
        assert_eq!(
            lacks_feature("loaf.example", RequiredFeature::SimplifiedSlidingSync),
            "loaf.example doesn't support Simplified Sliding Sync (MSC4186)."
        );
    }

    #[test]
    fn the_heading_and_the_button_read_as_the_wires_do() {
        assert_eq!(format!("{YOUR_LOAF_IS} {RISING}"), "Your loaf is rising");
        assert_eq!(SIGN_OUT, "sign out");
    }
}
