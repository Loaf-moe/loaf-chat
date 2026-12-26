//! The sync state the apps show, and the rule that derives it from what
//! the sync reports.

use eyeball::Subscriber;

use super::sdk::{AccountSync, SyncStatus};

/// Where the account's sync stands, as the apps show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    /// The first sync on this device is still bringing the account's rooms
    /// in.
    Gathering {
        /// How many rooms have arrived of how many the server counts;
        /// `None` until the server has given its count.
        progress: Option<Progress>,
        /// Whether the server answers.
        reachable: Reachability,
    },
    /// A sync has finished on this device, now or on an earlier start, so
    /// the lists are complete enough to show.
    Ready {
        /// Whether the server answers.
        reachable: Reachability,
    },
    /// The server lacks something Loaf needs to sync, so nothing syncs.
    Unsupported {
        /// The account's server name, such as `loaf.example`.
        server: String,
        /// What it lacks.
        feature: RequiredFeature,
    },
}

/// How far the first sync has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Rooms the sync has brought in.
    pub arrived: u32,
    /// Rooms the server says the account has.
    pub expected: u32,
}

/// Whether the account's server answers the sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reachability {
    /// The sync is running.
    Reachable,
    /// The sync isn't running: the server can't be reached, or the sync
    /// stopped and is being restarted.
    CantReach {
        /// The account's server name, such as `loaf.example`.
        server: String,
    },
}

impl Reachability {
    /// The server that can't be reached; `None` while the sync is running.
    #[must_use]
    pub fn unreachable_server(&self) -> Option<&str> {
        match self {
            Self::Reachable => None,
            Self::CantReach { server } => Some(server),
        }
    }
}

/// Something the server must support for Loaf to sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiredFeature {
    /// Simplified Sliding Sync, MSC4186.
    SimplifiedSlidingSync,
}

impl RequiredFeature {
    /// The number of the MSC that specifies the feature: 4186 for
    /// Simplified Sliding Sync.
    #[must_use]
    pub const fn msc(self) -> u16 {
        match self {
            Self::SimplifiedSlidingSync => 4186,
        }
    }
}

/// The sync state now and as it changes.
pub struct SyncStates {
    /// The state, as the sync publishes it.
    states: Subscriber<SyncState>,
}

impl SyncStates {
    /// The states `states` publishes.
    pub(crate) const fn new(states: Subscriber<SyncState>) -> Self {
        Self { states }
    }

    /// The state now.
    #[must_use]
    pub fn get(&self) -> SyncState {
        self.states.get()
    }

    /// The current state at once on the first call; each later call waits
    /// for a change. `None` once the sync has ended with its sign-in.
    pub async fn next(&mut self) -> Option<SyncState> {
        self.states.next().await
    }
}

/// Whether the server has sliding sync, as far as is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Support {
    /// Not asked yet.
    Unchecked,
    /// Asked, and the server didn't answer; asking again.
    Unanswered,
    /// It has.
    Supported,
    /// It hasn't, so nothing syncs.
    Unsupported,
}

/// What the sync reported, from which [`SyncState::after`] derives the state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyncReport {
    /// Whether a sync finished on this device on an earlier start.
    pub finished_before: bool,
    /// The server's count of the rooms on the all-rooms list; `None` until
    /// it has given one.
    pub expected: Option<u32>,
    /// The rooms that list holds.
    pub arrived: u32,
    /// What the sync service is doing.
    pub status: SyncStatus,
    /// Whether the server has sliding sync, as far as is known.
    pub support: Support,
}

impl SyncReport {
    /// What `sync` reports now, with whether a sync `finished_before` on
    /// this device and the server's `support` for sliding sync as known.
    pub(crate) fn new(sync: &AccountSync, finished_before: bool, support: Support) -> Self {
        Self {
            finished_before,
            expected: sync.server_room_count(),
            arrived: sync.room_count(),
            status: sync.status(),
            support,
        }
    }

    /// Whether the server answers, naming `server` when it doesn't: it
    /// doesn't while the sync is down without having been asked to stop,
    /// or while it hasn't answered whether it has sliding sync.
    fn reachability(&self, server: &str) -> Reachability {
        if self.status.is_down() || self.support == Support::Unanswered {
            Reachability::CantReach {
                server: server.to_owned(),
            }
        } else {
            Reachability::Reachable
        }
    }

    /// Whether every room the server counts has arrived; false until it
    /// has given a count.
    fn is_all_arrived(&self) -> bool {
        self.expected.is_some_and(|expected| self.arrived >= expected)
    }

    /// How far the first sync has come; `None` until the server has given
    /// its count.
    fn progress(&self) -> Option<Progress> {
        self.expected.map(|expected| Progress {
            arrived: self.arrived,
            expected,
        })
    }
}

impl SyncState {
    /// The state `report` amounts to, naming `server` when it lacks sliding
    /// sync or can't be reached. `Unsupported` for a server without sliding
    /// sync; otherwise `Ready` once a sync has finished before or every
    /// counted room has arrived, and `Gathering` until then.
    pub(crate) fn after(report: &SyncReport, server: &str) -> Self {
        if report.support == Support::Unsupported {
            return Self::Unsupported {
                server: server.to_owned(),
                feature: RequiredFeature::SimplifiedSlidingSync,
            };
        }
        let reachable = report.reachability(server);
        if report.finished_before || report.is_all_arrived() {
            Self::Ready { reachable }
        } else {
            Self::Gathering {
                progress: report.progress(),
                reachable,
            }
        }
    }

    /// Whether this state, derived from `report`, is the first time a sync
    /// counts as finished on this device.
    pub(crate) const fn finishes_first_sync(&self, report: &SyncReport) -> bool {
        !report.finished_before && matches!(self, Self::Ready { reachable: _ })
    }
}

#[cfg(test)]
mod unit_tests {
    use eyeball::SharedObservable;

    use super::*;

    /// The server every state here names.
    const SERVER: &str = "loaf.example";

    /// A first sync, running, with `arrived` of `expected` rooms in.
    const fn gathering(expected: Option<u32>, arrived: u32) -> SyncReport {
        SyncReport {
            finished_before: false,
            expected,
            arrived,
            status: SyncStatus::Running,
            support: Support::Supported,
        }
    }

    #[test]
    fn before_the_count_progress_is_none() {
        assert_eq!(
            SyncState::after(&gathering(None, 12), SERVER),
            SyncState::Gathering {
                progress: None,
                reachable: Reachability::Reachable,
            }
        );
    }

    #[test]
    fn with_the_count_progress_is_arrived_of_expected() {
        assert_eq!(
            SyncState::after(&gathering(Some(310), 130), SERVER),
            SyncState::Gathering {
                progress: Some(Progress {
                    arrived: 130,
                    expected: 310,
                }),
                reachable: Reachability::Reachable,
            }
        );
    }

    #[test]
    fn all_rooms_arrived_is_ready() {
        let report = gathering(Some(310), 310);
        let state = SyncState::after(&report, SERVER);
        assert_eq!(
            state,
            SyncState::Ready {
                reachable: Reachability::Reachable,
            }
        );
        assert!(state.finishes_first_sync(&report));
    }

    #[test]
    fn more_than_expected_is_ready() {
        assert_eq!(
            SyncState::after(&gathering(Some(300), 310), SERVER),
            SyncState::Ready {
                reachable: Reachability::Reachable,
            }
        );
    }

    #[test]
    fn an_account_with_no_rooms_is_ready() {
        assert_eq!(
            SyncState::after(&gathering(Some(0), 0), SERVER),
            SyncState::Ready {
                reachable: Reachability::Reachable,
            }
        );
    }

    #[test]
    fn finished_before_is_ready_at_once() {
        for (expected, arrived) in [(None, 0), (Some(310), 0), (Some(310), 400)] {
            let report = SyncReport {
                finished_before: true,
                ..gathering(expected, arrived)
            };
            let state = SyncState::after(&report, SERVER);
            assert_eq!(
                state,
                SyncState::Ready {
                    reachable: Reachability::Reachable,
                }
            );
            assert!(!state.finishes_first_sync(&report));
        }
    }

    #[test]
    fn a_stop_asked_for_is_still_reachable() {
        let stopped = SyncReport {
            status: SyncStatus::Stopped,
            ..gathering(Some(310), 310)
        };
        assert_eq!(
            SyncState::after(&stopped, SERVER),
            SyncState::Ready {
                reachable: Reachability::Reachable,
            }
        );
    }

    #[test]
    fn a_server_without_sliding_sync_is_unsupported_whatever_else() {
        for status in [SyncStatus::Stopped, SyncStatus::Offline] {
            let report = SyncReport {
                finished_before: true,
                status,
                support: Support::Unsupported,
                ..gathering(Some(310), 310)
            };
            let state = SyncState::after(&report, SERVER);
            assert_eq!(
                state,
                SyncState::Unsupported {
                    server: SERVER.to_owned(),
                    feature: RequiredFeature::SimplifiedSlidingSync,
                }
            );
            assert!(!state.finishes_first_sync(&report));
        }
    }

    #[test]
    fn a_server_that_hasnt_said_whether_it_has_sliding_sync_is_cant_reach() {
        let unanswered = SyncReport {
            status: SyncStatus::Stopped,
            support: Support::Unanswered,
            ..gathering(None, 0)
        };
        assert_eq!(
            SyncState::after(&unanswered, SERVER),
            SyncState::Gathering {
                progress: None,
                reachable: Reachability::CantReach {
                    server: SERVER.to_owned(),
                },
            }
        );
    }

    #[test]
    fn a_sync_that_is_down_is_cant_reach_in_either_state() {
        let cant_reach = Reachability::CantReach {
            server: SERVER.to_owned(),
        };
        let stopped = SyncReport {
            status: SyncStatus::Offline,
            ..gathering(Some(310), 130)
        };
        assert_eq!(
            SyncState::after(&stopped, SERVER),
            SyncState::Gathering {
                progress: Some(Progress {
                    arrived: 130,
                    expected: 310,
                }),
                reachable: cant_reach.clone(),
            }
        );
        let stopped_after = SyncReport {
            finished_before: true,
            ..stopped
        };
        assert_eq!(
            SyncState::after(&stopped_after, SERVER),
            SyncState::Ready { reachable: cant_reach }
        );
    }

    #[tokio::test]
    async fn the_first_next_is_the_state_now_then_each_change() {
        let state = SharedObservable::new(SyncState::after(&gathering(None, 0), SERVER));
        let mut states = SyncStates::new(state.subscribe_reset());
        assert_eq!(states.next().await, Some(states.get()));

        let ready = SyncState::after(&gathering(Some(0), 0), SERVER);
        state.set(ready.clone());
        assert_eq!(states.next().await, Some(ready));

        drop(state);
        assert_eq!(states.next().await, None);
    }
}
