//! The doubling wait between retries of something that keeps failing.

use core::time::Duration;

/// How long after the first failure the first retry comes.
const FIRST_RETRY: Duration = Duration::from_secs(1);

/// The longest wait between two retries; each wait is twice the one before,
/// up to this.
const LONGEST_RETRY: Duration = Duration::from_secs(60);

/// The wait before the next retry: [`FIRST_RETRY`] after the first failure
/// (`previous` is `None`), then twice the `previous` wait, up to
/// [`LONGEST_RETRY`].
pub(crate) fn next_retry(previous: Option<Duration>) -> Duration {
    previous.map_or(FIRST_RETRY, |delay| delay.saturating_mul(2).min(LONGEST_RETRY))
}

#[cfg(test)]
mod unit_tests {
    use core::iter::successors;

    use super::*;

    #[test]
    fn retries_double_from_a_second_up_to_a_minute() {
        let waits: Vec<u64> = successors(Some(next_retry(None)), |&wait| Some(next_retry(Some(wait))))
            .take(8)
            .map(|wait| wait.as_secs())
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
    }
}
