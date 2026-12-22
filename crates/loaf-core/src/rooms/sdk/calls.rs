//! Who is in the calls of the voice channels one list shows, read from
//! the MatrixRTC memberships (MSC4143, MSC3401's member event) sync keeps
//! in the store.

use std::collections::HashSet;

use futures_util::future::BoxFuture;
use futures_util::stream::{BoxStream, SelectAll};
use futures_util::{FutureExt as _, StreamExt as _, stream};
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId};
use matrix_sdk::{Client, Room};
use tokio::select;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

use super::super::rows::{Person, participants};
use super::super::{Channel, ChannelKind};
use crate::session::UserId;

/// The calls of the voice channels one list shows.
pub(crate) struct ListedCalls {
    /// The client whose store holds the calls' memberships.
    client: Client,
    /// Yields each time sync touches a voice room the list shows.
    updates: SelectAll<BoxStream<'static, ()>>,
    /// The watched rooms with someone in their call the store has no name
    /// for, whose members haven't been loaded.
    unnamed: Vec<Room>,
    /// Loads rooms' members; resolves to whether any loaded. `None` while
    /// nothing is loading.
    loading: Option<BoxFuture<'static, bool>>,
}

impl ListedCalls {
    /// The calls of a list that shows no voice channel yet.
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            updates: SelectAll::new(),
            unnamed: Vec::new(),
            loading: None,
        }
    }

    /// Puts the people in its call on each joined voice channel of
    /// `channels`, from the store, and watches those rooms from here on in
    /// place of the rooms watched before.
    pub(crate) async fn fill<'list>(&mut self, channels: impl IntoIterator<Item = &'list mut Channel>) {
        self.updates = SelectAll::new();
        self.unnamed.clear();
        let mut watched = HashSet::new();
        for channel in channels {
            let Some(room) = joined_room(&self.client, channel) else {
                continue;
            };
            let ChannelKind::Voice { in_call } = &mut channel.kind else {
                continue;
            };
            // Watched before it is read, so no change after is missed.
            if watched.insert(room.room_id().to_owned()) {
                self.watch(room.room_id().to_owned());
            }
            let people = people_in_call(&room).await;
            if !room.are_members_synced() && people.iter().any(|person| person.name.is_none()) {
                self.unnamed.push(room.clone());
            }
            *in_call = participants(people);
        }
    }

    /// Starts loading the members of each watched room that has someone in
    /// its call the store doesn't name, unless a load is under way.
    /// [`Self::changed`] resolves once any has loaded. A room's members are
    /// loaded once: the SDK keeps them in the store.
    pub(crate) fn load_missing_names(&mut self) {
        if self.loading.is_some() || self.unnamed.is_empty() {
            return;
        }
        let rooms = core::mem::take(&mut self.unnamed);
        self.loading = Some(load_members(rooms).boxed());
    }

    /// Makes [`Self::changed`] resolve each time sync touches `room`.
    fn watch(&mut self, room: OwnedRoomId) {
        let updates = self.client.subscribe_to_room_updates(&room);
        self.updates.push(changes_of(updates).boxed());
    }

    /// Resolves when sync next touches a watched room, or a room's members
    /// have loaded: its call or its people's names may have changed.
    /// `None` with no room watched and nothing loading, or once the client
    /// is gone.
    pub(crate) async fn changed(&mut self) -> Option<()> {
        loop {
            let Some(loading) = &mut self.loading else {
                return self.updates.next().await;
            };
            select! {
                Some(()) = self.updates.next() => return Some(()),
                loaded = loading => {
                    self.loading = None;
                    if loaded {
                        return Some(());
                    }
                }
            }
        }
    }
}

/// Loads the members of each of `rooms` from the server into the store;
/// returns whether any loaded. One that won't load is logged.
async fn load_members(rooms: Vec<Room>) -> bool {
    let mut any_loaded = false;
    for room in rooms {
        match room.sync_members().await {
            Ok(()) => any_loaded = true,
            Err(error) => tracing::warn!(%error, room = %room.room_id(), "couldn't load a room's members"),
        }
    }
    any_loaded
}

/// The room of `channel` when the account is in it.
fn joined_room(client: &Client, channel: &Channel) -> Option<Room> {
    if !channel.joined {
        return None;
    }
    let id = OwnedRoomId::try_from(channel.id.as_str()).ok()?;
    client.get_room(&id)
}

/// Yields once for each message `updates` receives, and once for a run of
/// messages it fell too far behind to keep, since those changed something
/// too. Ends when the sender is gone.
fn changes_of<T: Clone + Send + 'static>(updates: Receiver<T>) -> impl stream::Stream<Item = ()> + Send + 'static {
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
    fn updates_it_fell_behind_on_still_read_as_a_change() {
        let (sender, receiver) = broadcast::channel(2);
        let changes = changes_of(receiver);
        futures_util::pin_mut!(changes);
        for update in 0..5 {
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
