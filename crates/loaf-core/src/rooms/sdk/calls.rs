//! Who is in the calls of the voice channels one list shows, read from
//! the call memberships (MSC4143, with MSC3401's member event) sync keeps
//! in the store.

use core::time::Duration;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use futures_util::future::BoxFuture;
use futures_util::stream::{BoxStream, SelectAll};
use futures_util::{FutureExt as _, StreamExt as _, future, stream};
use matrix_sdk::deserialized_responses::{RawSyncOrStrippedState, SyncOrStrippedState};
use matrix_sdk::ruma::events::SyncStateEvent;
use matrix_sdk::ruma::events::call::member::{CallMemberEventContent, MembershipData};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedRoomId, OwnedUserId};
use matrix_sdk::{Client, Room};
use tokio::select;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Instant, sleep_until};

use super::super::rows::{Person, participants};
use super::super::{Channel, ChannelKind, Participant, RoomId};
use crate::session::UserId;

/// How long after a membership's last moment the list looks again, so the
/// membership has run out by then.
const EXPIRY_MARGIN: Duration = Duration::from_millis(50);

/// The calls of the voice channels one list shows.
pub(crate) struct ListedCalls {
    /// The client whose store holds the calls' memberships.
    client: Client,
    /// The voice rooms the list shows.
    watched: HashSet<OwnedRoomId>,
    /// Yields a watched room each time sync touches it.
    updates: SelectAll<BoxStream<'static, OwnedRoomId>>,
    /// Each watched room's call as the store last had it; a room sync has
    /// touched since, whose members have loaded since or with a
    /// membership that has run out since has none.
    calls: HashMap<OwnedRoomId, Call>,
    /// The watched rooms whose members wouldn't load; sync touching one
    /// takes it out.
    refused: HashSet<OwnedRoomId>,
    /// Loads rooms' members. `None` while nothing is loading.
    loading: Option<BoxFuture<'static, Vec<MembersLoad>>>,
    /// When the next call membership of a watched room runs out, which no
    /// sync says; `None` with none ahead.
    expiry: Option<Instant>,
}

/// A room's call as the store has it.
struct Call {
    /// The room the call is in.
    room: Room,
    /// The people in it.
    people: Vec<Participant>,
    /// When its next membership runs out; `None` when none says.
    expiry: Option<SystemTime>,
    /// Whether the store has no name for someone in it and the room's
    /// members haven't been loaded.
    lacks_names: bool,
}

impl Call {
    /// `room`'s call, read from the store.
    async fn read(room: Room) -> Self {
        let people = people_in_call(&room).await;
        let lacks_names = !room.are_members_synced() && people.iter().any(|person| person.name.is_none());
        // A call with nobody in it has no membership left to run out.
        let expiry = if people.is_empty() {
            None
        } else {
            earliest_after(membership_expiries(&room).await, SystemTime::now())
        };
        Self {
            room,
            people: participants(people),
            expiry,
            lacks_names,
        }
    }
}

/// How loading one room's members went.
enum MembersLoad {
    /// The store has the room's members.
    Loaded(OwnedRoomId),
    /// The server wouldn't give them.
    Refused(OwnedRoomId),
}

impl ListedCalls {
    /// The calls of a list that shows no voice channel yet.
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            watched: HashSet::new(),
            updates: SelectAll::new(),
            calls: HashMap::new(),
            refused: HashSet::new(),
            loading: None,
            expiry: None,
        }
    }

    /// Puts the people in its call on each joined voice channel of
    /// `channels` and watches those rooms from here on. A room's call is
    /// read from the store only when it may have changed since it was
    /// last read.
    pub(crate) async fn show<'list>(&mut self, channels: impl IntoIterator<Item = &'list mut Channel>) {
        let listed: Vec<(Room, &mut Vec<Participant>)> = channels
            .into_iter()
            .filter_map(|channel| {
                let ChannelKind::Voice { in_call } = &mut channel.kind else {
                    return None;
                };
                Some((room_of(&self.client, &channel.id)?, in_call))
            })
            .collect();
        self.watch(listed.iter().map(|(room, _)| room.room_id().to_owned()).collect());
        for (room, in_call) in listed {
            in_call.clone_from(self.people_in(room).await);
        }
        self.expiry = self.next_expiry();
    }

    /// Watches `rooms` in place of the rooms watched before, when they
    /// aren't the same rooms. Every call is then read again, since a
    /// change between the two watches would be missed.
    fn watch(&mut self, rooms: HashSet<OwnedRoomId>) {
        if rooms == self.watched {
            return;
        }
        self.updates = rooms
            .iter()
            .map(|room| {
                let id = room.clone();
                changes_of(self.client.subscribe_to_room_updates(room))
                    .map(move |()| id.clone())
                    .boxed()
            })
            .collect();
        self.calls.clear();
        self.refused.retain(|room| rooms.contains(room));
        self.watched = rooms;
    }

    /// The people in `room`'s call, read from the store unless its call
    /// is as it was last read.
    async fn people_in(&mut self, room: Room) -> &Vec<Participant> {
        let call = match self.calls.entry(room.room_id().to_owned()) {
            Entry::Occupied(call) => call.into_mut(),
            Entry::Vacant(unread) => unread.insert(Call::read(room).await),
        };
        &call.people
    }

    /// When the next membership of a call runs out, a margin on.
    fn next_expiry(&self) -> Option<Instant> {
        let next = self.calls.values().filter_map(|call| call.expiry).min()?;
        let wait = next.duration_since(SystemTime::now()).unwrap_or_default();
        Instant::now().checked_add(wait.saturating_add(EXPIRY_MARGIN))
    }

    /// Starts loading the members of each watched room that has someone in
    /// its call the store doesn't name, unless a load is under way or the
    /// room's members wouldn't load. [`Self::changed`] resolves once any
    /// has loaded. A room's members are loaded once: the SDK keeps them
    /// in the store.
    pub(crate) fn load_missing_names(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let rooms: Vec<Room> = self
            .calls
            .iter()
            .filter(|(room, call)| call.lacks_names && !self.refused.contains(*room))
            .map(|(_, call)| call.room.clone())
            .collect();
        if !rooms.is_empty() {
            self.loading = Some(load_members(rooms).boxed());
        }
    }

    /// Resolves when sync next touches a watched room, a room's members
    /// have loaded, or a call membership has run out: a call or its
    /// people's names may have changed, and [`Self::show`] reads it
    /// again. `None` with no room watched and nothing loading, or once
    /// the client is gone.
    pub(crate) async fn changed(&mut self) -> Option<()> {
        loop {
            let is_watching = !self.updates.is_empty();
            if !is_watching && self.loading.is_none() {
                return None;
            }
            select! {
                touched = self.updates.next(), if is_watching => {
                    let room = touched?;
                    self.refused.remove(&room);
                    self.calls.remove(&room);
                    return Some(());
                }
                loads = or_pending(self.loading.as_mut()) => {
                    self.loading = None;
                    if self.forget_loaded(loads) {
                        return Some(());
                    }
                }
                () = or_pending(self.expiry.map(sleep_until)) => {
                    self.expiry = None;
                    self.forget_run_out(SystemTime::now());
                    return Some(());
                }
            }
        }
    }

    /// Forgets the call of each room whose members loaded, so its names
    /// are read again, and marks each that wouldn't load. Returns whether
    /// any loaded.
    fn forget_loaded(&mut self, loads: Vec<MembersLoad>) -> bool {
        let mut any_loaded = false;
        for load in loads {
            match load {
                MembersLoad::Loaded(room) => {
                    self.calls.remove(&room);
                    any_loaded = true;
                }
                MembersLoad::Refused(room) => {
                    self.refused.insert(room);
                }
            }
        }
        any_loaded
    }

    /// Forgets each call with a membership that has run out by `now`.
    fn forget_run_out(&mut self, now: SystemTime) {
        self.calls
            .retain(|_, call| call.expiry.is_none_or(|expiry| expiry > now));
    }
}

/// Resolves to what `future` resolves to; never when there is none.
async fn or_pending<F>(future: Option<F>) -> F::Output
where
    F: Future,
{
    match future {
        Some(future) => future.await,
        None => future::pending().await,
    }
}

/// When each call membership in `room`'s call that says so runs out. A
/// room whose memberships can't be read (logged) has none.
async fn membership_expiries(room: &Room) -> Vec<SystemTime> {
    match room.get_state_events_static::<CallMemberEventContent>().await {
        Ok(events) => events.iter().flat_map(expiries_of).collect(),
        Err(error) => {
            tracing::warn!(%error, room = %room.room_id(), "couldn't read a call's memberships");
            Vec::new()
        }
    }
}

/// When each membership `event` holds for the room's call runs out, for
/// those that say; none for an event that is redacted or doesn't read.
fn expiries_of(event: &RawSyncOrStrippedState<CallMemberEventContent>) -> Vec<SystemTime> {
    let Ok(SyncOrStrippedState::Sync(SyncStateEvent::Original(event))) = event.deserialize() else {
        return Vec::new();
    };
    event
        .content
        .memberships()
        .into_iter()
        .filter(MembershipData::is_room_call)
        .filter_map(|membership| {
            membership
                .expires_ts(Some(event.origin_server_ts))
                .and_then(MilliSecondsSinceUnixEpoch::to_system_time)
        })
        .collect()
}

/// The earliest of `times` that is after `now`; `None` when none is.
fn earliest_after(times: impl IntoIterator<Item = SystemTime>, now: SystemTime) -> Option<SystemTime> {
    times.into_iter().filter(|time| *time > now).min()
}

/// Loads the members of each of `rooms` from the server into the store,
/// all at once, and says how each went. One that won't load is logged.
async fn load_members(rooms: Vec<Room>) -> Vec<MembersLoad> {
    future::join_all(rooms.iter().map(|room| async move {
        match room.sync_members().await {
            Ok(()) => MembersLoad::Loaded(room.room_id().to_owned()),
            Err(error) => {
                tracing::warn!(%error, room = %room.room_id(), "couldn't load a room's members");
                MembersLoad::Refused(room.room_id().to_owned())
            }
        }
    }))
    .await
}

/// The room `id` names, when the client knows it.
fn room_of(client: &Client, id: &RoomId) -> Option<Room> {
    client.get_room(&OwnedRoomId::try_from(id).ok()?)
}

/// Yields once for each message `updates` receives, and once for a run of
/// messages it fell too far behind to keep, since those changed something
/// too. Ends when the sender is gone.
fn changes_of<T>(updates: Receiver<T>) -> impl stream::Stream<Item = ()> + Send + 'static
where
    T: Clone + Send + 'static,
{
    stream::unfold(updates, |mut updates| async move {
        match updates.recv().await {
            Ok(_) | Err(RecvError::Lagged(_)) => Some(((), updates)),
            Err(RecvError::Closed) => None,
        }
    })
}

/// The people `room`'s call memberships are for, oldest membership first,
/// a person once per device.
async fn people_in_call(room: &Room) -> Vec<Person> {
    stream::iter(room.active_room_call_participants())
        .then(|user| person_in(room, user))
        .collect()
        .await
}

/// `user` as someone in `room`, with the display name the store has for
/// them there; unnamed when it has none, or can't be read (logged).
async fn person_in(room: &Room, user: OwnedUserId) -> Person {
    let name = match room.get_member_no_sync(&user).await {
        Ok(member) => member.and_then(|member| member.display_name().map(str::to_owned)),
        Err(error) => {
            tracing::warn!(%error, %user, room = %room.room_id(), "couldn't read a member's name");
            None
        }
    };
    Person {
        user: UserId::from(&*user),
        name,
    }
}

#[cfg(test)]
mod unit_tests {
    use tokio::sync::broadcast;

    use super::*;

    #[test]
    fn the_earliest_time_after_now_is_picked() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let times = [
            now + Duration::from_secs(5),
            now + Duration::from_secs(2),
            now - Duration::from_secs(1),
        ];
        assert_eq!(earliest_after(times, now), Some(now + Duration::from_secs(2)));
    }

    #[test]
    fn no_time_after_now_is_none() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        assert_eq!(earliest_after([now - Duration::from_secs(1), now], now), None);
    }

    #[test]
    fn updates_it_fell_behind_on_still_read_as_a_change() {
        let (sender, receiver) = broadcast::channel(2);
        let changes = changes_of(receiver);
        futures_util::pin_mut!(changes);
        for update in 0_u8..5 {
            sender.send(update).unwrap();
        }

        // The run it lost, then the two it kept.
        assert_eq!(changes.next().now_or_never(), Some(Some(())));
        assert_eq!(changes.next().now_or_never(), Some(Some(())));
        assert_eq!(changes.next().now_or_never(), Some(Some(())));
        assert_eq!(changes.next().now_or_never(), None);

        drop(sender);
        assert_eq!(changes.next().now_or_never(), Some(None));
    }
}
