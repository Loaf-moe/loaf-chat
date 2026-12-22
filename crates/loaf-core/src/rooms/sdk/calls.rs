//! Who is in the calls of the voice channels one list shows, read from
//! the MatrixRTC memberships (MSC4143, MSC3401's member event) sync keeps
//! in the store.

use std::collections::HashSet;

use futures_util::stream::{BoxStream, SelectAll};
use futures_util::{StreamExt as _, stream};
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId};
use matrix_sdk::{Client, Room};
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

use super::super::rows::{Person, participants};
use super::super::{Channel, ChannelKind, Participant};
use crate::session::UserId;

/// The calls of the voice channels one list shows.
pub(crate) struct ListedCalls {
    /// The client whose store holds the calls' memberships.
    client: Client,
    /// Yields each time sync touches a voice room the list shows.
    updates: SelectAll<BoxStream<'static, ()>>,
}

impl ListedCalls {
    /// The calls of a list that shows no voice channel yet.
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            updates: SelectAll::new(),
        }
    }

    /// Puts the people in its call on each joined voice channel of
    /// `channels`, from the store, and watches those rooms from here on in
    /// place of the rooms watched before.
    pub(crate) async fn fill<'list>(&mut self, channels: impl IntoIterator<Item = &'list mut Channel>) {
        self.updates = SelectAll::new();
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
            *in_call = people_in_call(&room).await;
        }
    }

    /// Makes [`Self::changed`] resolve each time sync touches `room`.
    fn watch(&mut self, room: OwnedRoomId) {
        let updates = self.client.subscribe_to_room_updates(&room);
        self.updates.push(changes_of(updates).boxed());
    }

    /// Resolves when sync next touches a watched room: its call or its
    /// members may have changed. `None` with no room watched, or once the
    /// client is gone.
    pub(crate) async fn changed(&mut self) -> Option<()> {
        self.updates.next().await
    }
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

/// The people in `room`'s call, who joined first first, each once.
async fn people_in_call(room: &Room) -> Vec<Participant> {
    let in_call: Vec<Person> = stream::iter(room.active_room_call_participants())
        .then(|user| person_in(room, user))
        .collect()
        .await;
    participants(in_call)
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
    use futures_util::FutureExt as _;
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
