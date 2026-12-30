//! Which apps' sound a share takes: the links from apps' playback streams
//! to Loaf's share sound node, worked out from what `PipeWire` has.

use alloc::collections::{BTreeMap, BTreeSet};

use crate::platform::screen_capture::SoundSource;

/// The `media.class` of an app's playback stream.
const PLAYBACK_STREAM: &str = "Stream/Output/Audio";

/// A port's side of a link: one of Loaf's two input channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Side {
    /// The left channel.
    Left,
    /// The right channel.
    Right,
}

/// Which of Loaf's channels a playback port feeds, from its
/// `audio.channel`: the left and right ones their side, any other (centre,
/// bass, mono, none) both.
fn sides_of(channel: Option<&str>) -> &'static [Side] {
    match channel {
        Some("FL" | "RL" | "SL" | "FLC" | "RLC" | "TFL" | "TRL") => &[Side::Left],
        Some("FR" | "RR" | "SR" | "FRC" | "RRC" | "TFR" | "TRR") => &[Side::Right],
        _ => &[Side::Left, Side::Right],
    }
}

/// Which side of Loaf's input an input port is, from its `audio.channel`;
/// `None` for one that is neither.
fn side_of(channel: Option<&str>) -> Option<Side> {
    match channel {
        Some("FL") => Some(Side::Left),
        Some("FR") => Some(Side::Right),
        _ => None,
    }
}

/// Something `PipeWire` reports, as the patch takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    /// A node, with its `media.class` and the client that made it.
    Node {
        /// Its id.
        id: u32,
        /// Its `media.class`.
        class: Option<String>,
        /// Its `client.id`.
        client: Option<u32>,
    },
    /// A client's info, with its app's process, when it says.
    Client {
        /// Its id.
        id: u32,
        /// Its `application.process.id`.
        pid: Option<u32>,
    },
    /// A port of `node`.
    Port {
        /// Its id.
        id: u32,
        /// The node it is a port of.
        node: u32,
        /// Whether it sends sound, rather than takes it.
        output: bool,
        /// Its `audio.channel`.
        channel: Option<String>,
    },
    /// A link from the port `output` to the port `input`.
    Link {
        /// Its id.
        id: u32,
        /// The port it takes sound from.
        output: u32,
        /// The port it gives sound to.
        input: u32,
    },
    /// The node, client, port or link `id` went away.
    Gone(u32),
}

/// What to do to `PipeWire` so the share takes the sound it is meant to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Change {
    /// Link the port `output` to the port `input`.
    Link {
        /// The playback port.
        output: u32,
        /// Loaf's input port.
        input: u32,
    },
    /// Take away the link `link` Loaf made from `output` to `input`.
    Unlink {
        /// The playback port.
        output: u32,
        /// Loaf's input port.
        input: u32,
        /// The link's id.
        link: u32,
    },
}

/// A port as the patch knows it.
struct Port {
    /// The node it is a port of.
    node: u32,
    /// Whether it sends sound.
    output: bool,
    /// Its `audio.channel`.
    channel: Option<String>,
}

/// The links between apps' playback and Loaf's share sound node: those
/// the share wants, those Loaf made, and those someone took away, which
/// Loaf leaves away until it is told of another source.
pub(super) struct Patch {
    /// Loaf's own process, whose playback is never taken.
    own: u32,
    /// Whose sound is taken.
    source: SoundSource,
    /// Loaf's share sound node, once it is known.
    input: Option<u32>,
    /// The app playback streams, by node, with the client that made them.
    streams: BTreeMap<u32, Option<u32>>,
    /// The clients whose info came, by id, with their app's process.
    clients: BTreeMap<u32, Option<u32>>,
    /// Every port, by id.
    ports: BTreeMap<u32, Port>,
    /// The links `PipeWire` has, by id, as (output, input) pairs.
    links: BTreeMap<u32, (u32, u32)>,
    /// The pairs Loaf made a link for.
    made: BTreeSet<(u32, u32)>,
    /// The pairs whose link Loaf made and someone took away.
    cut: BTreeSet<(u32, u32)>,
    /// The pairs whose link Loaf made and no longer wants, before
    /// `PipeWire` reported it: taken away once it is.
    orphans: BTreeSet<(u32, u32)>,
}

impl Patch {
    /// A patch taking `source`'s sound, Loaf's own process being `own`.
    pub(super) fn new(own: u32, source: SoundSource) -> Self {
        Self {
            own,
            source,
            input: None,
            streams: BTreeMap::new(),
            clients: BTreeMap::new(),
            ports: BTreeMap::new(),
            links: BTreeMap::new(),
            made: BTreeSet::new(),
            cut: BTreeSet::new(),
            orphans: BTreeSet::new(),
        }
    }

    /// Takes Loaf's share sound node to be `node`.
    pub(super) fn input_is(&mut self, node: u32) -> Vec<Change> {
        self.input = Some(node);
        self.changes()
    }

    /// Takes `source`'s sound from here on: links cut by hand may be made
    /// again.
    pub(super) fn take_from(&mut self, source: SoundSource) -> Vec<Change> {
        self.source = source;
        self.cut.clear();
        self.changes()
    }

    /// Takes in what `PipeWire` reported.
    pub(super) fn see(&mut self, seen: Seen) -> Vec<Change> {
        match seen {
            Seen::Node { id, class, client } => {
                if class.as_deref() == Some(PLAYBACK_STREAM) {
                    self.streams.insert(id, client);
                }
            }
            Seen::Client { id, pid } => {
                self.clients.insert(id, pid);
            }
            Seen::Port {
                id,
                node,
                output,
                channel,
            } => {
                self.ports.insert(id, Port { node, output, channel });
            }
            Seen::Link { id, output, input } => {
                self.links.insert(id, (output, input));
                if self.orphans.remove(&(output, input)) {
                    let mut changes = vec![Change::Unlink {
                        output,
                        input,
                        link: id,
                    }];
                    changes.extend(self.changes());
                    return changes;
                }
            }
            Seen::Gone(id) => {
                self.streams.remove(&id);
                self.clients.remove(&id);
                self.ports.remove(&id);
                if let Some(pair) = self.links.remove(&id)
                    && self.made.remove(&pair)
                    && self.ports.contains_key(&pair.0)
                    && self.ports.contains_key(&pair.1)
                {
                    // Both ends are still there: someone took it away.
                    self.cut.insert(pair);
                }
            }
        }
        self.changes()
    }

    /// The id of a link from `output` to `input`, once `PipeWire`
    /// reported one.
    fn link_of(&self, (output, input): (u32, u32)) -> Option<u32> {
        self.links
            .iter()
            .find(|(_, pair)| **pair == (output, input))
            .map(|(id, _)| *id)
    }

    /// Whether the stream made by `client` is taken. One whose client's
    /// info hasn't come yet waits, so Loaf's own is never taken even for
    /// a moment.
    fn takes(&self, client: Option<u32>) -> bool {
        let pid = match client {
            Some(client) => match self.clients.get(&client) {
                Some(pid) => *pid,
                None => return false,
            },
            None => None,
        };
        match (self.source, pid) {
            (_, Some(pid)) if pid == self.own => false,
            (SoundSource::Apps, _) => true,
            (SoundSource::Process(wanted), Some(pid)) => pid == wanted,
            (SoundSource::Process(_), None) => false,
        }
    }

    /// The links the share wants now, as (output, input) pairs.
    fn wanted(&self) -> BTreeSet<(u32, u32)> {
        let Some(node) = self.input else {
            return BTreeSet::new();
        };
        let inputs: Vec<(u32, Side)> = self
            .ports
            .iter()
            .filter(|(_, port)| port.node == node && !port.output)
            .filter_map(|(id, port)| side_of(port.channel.as_deref()).map(|side| (*id, side)))
            .collect();
        let mut wanted = BTreeSet::new();
        for (id, port) in &self.ports {
            let taken = port.output && self.streams.get(&port.node).is_some_and(|client| self.takes(*client));
            if !taken {
                continue;
            }
            for side in sides_of(port.channel.as_deref()) {
                for (input, input_side) in &inputs {
                    if input_side == side {
                        wanted.insert((*id, *input));
                    }
                }
            }
        }
        wanted
    }

    /// What to change so the links Loaf made are the ones wanted, less
    /// those cut, in a stable order. A wanted pair someone else linked
    /// already is left to their link.
    fn changes(&mut self) -> Vec<Change> {
        let wanted: BTreeSet<(u32, u32)> = self.wanted().difference(&self.cut).copied().collect();
        // A gone port's links went with it.
        let ports = &self.ports;
        let both_there = |(output, input): &(u32, u32)| ports.contains_key(output) && ports.contains_key(input);
        self.made.retain(both_there);
        self.orphans.retain(both_there);
        let mut changes = Vec::new();
        for pair in self.made.difference(&wanted).copied().collect::<Vec<_>>() {
            self.made.remove(&pair);
            let (output, input) = pair;
            match self.link_of(pair) {
                Some(link) => changes.push(Change::Unlink { output, input, link }),
                None => {
                    self.orphans.insert(pair);
                }
            }
        }
        for pair in wanted.difference(&self.made).copied().collect::<Vec<_>>() {
            // A link of Loaf's still on its way is wanted again.
            let ours_coming = self.orphans.remove(&pair);
            if ours_coming || self.link_of(pair).is_none() {
                self.made.insert(pair);
            }
            if !ours_coming && self.link_of(pair).is_none() {
                let (output, input) = pair;
                changes.push(Change::Link { output, input });
            }
        }
        changes.sort_unstable();
        changes
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// Loaf's own process.
    const OWN: u32 = 100;
    /// Loaf's share sound node, and its left and right inputs.
    const INPUT: u32 = 1;
    const IN_LEFT: u32 = 2;
    const IN_RIGHT: u32 = 3;

    /// A node, made by a client of its own, with the same id plus 1000.
    fn node(id: u32, class: &str) -> Seen {
        Seen::Node {
            id,
            class: Some(class.to_owned()),
            client: Some(client_of(id)),
        }
    }

    /// The client that made the node `id`.
    fn client_of(id: u32) -> u32 {
        id.saturating_add(1000)
    }

    /// The info of the client that made the node `id`: its app runs as
    /// `pid`.
    fn client(id: u32, pid: Option<u32>) -> Seen {
        Seen::Client { id: client_of(id), pid }
    }

    fn port(id: u32, node: u32, output: bool, channel: Option<&str>) -> Seen {
        Seen::Port {
            id,
            node,
            output,
            channel: channel.map(str::to_owned),
        }
    }

    /// A patch taking `source`, with Loaf's node and its inputs known.
    fn patch(source: SoundSource) -> Patch {
        let mut patch = Patch::new(OWN, source);
        patch.see(port(IN_LEFT, INPUT, false, Some("FL")));
        patch.see(port(IN_RIGHT, INPUT, false, Some("FR")));
        assert_eq!(patch.input_is(INPUT), []);
        patch
    }

    /// Adds a stereo playback stream `node` of `pid`, with the ports
    /// `left` and `right`; what the patch then does.
    fn add_stream(patch: &mut Patch, (node_id, left, right): (u32, u32, u32), pid: Option<u32>) -> Vec<Change> {
        let mut changes = patch.see(client(node_id, pid));
        changes.extend(patch.see(node(node_id, PLAYBACK_STREAM)));
        changes.extend(patch.see(port(left, node_id, true, Some("FL"))));
        changes.extend(patch.see(port(right, node_id, true, Some("FR"))));
        changes
    }

    fn link(output: u32, input: u32) -> Change {
        Change::Link { output, input }
    }

    fn unlink(output: u32, input: u32, link: u32) -> Change {
        Change::Unlink { output, input, link }
    }

    /// `PipeWire` reports the link `id` from `output` to `input`; what the
    /// patch then does.
    fn reported(patch: &mut Patch, id: u32, output: u32, input: u32) -> Vec<Change> {
        patch.see(Seen::Link { id, output, input })
    }

    #[test]
    fn an_apps_stream_is_linked_channel_by_channel() {
        let mut patch = patch(SoundSource::Apps);

        assert_eq!(
            add_stream(&mut patch, (10, 11, 12), Some(200)),
            [link(11, IN_LEFT), link(12, IN_RIGHT)]
        );
    }

    #[test]
    fn loafs_own_playback_is_never_linked() {
        let mut patch = patch(SoundSource::Apps);

        assert_eq!(add_stream(&mut patch, (10, 11, 12), Some(OWN)), []);
        assert_eq!(patch.take_from(SoundSource::Process(OWN)), []);
    }

    #[test]
    fn devices_and_capture_streams_are_left_alone() {
        let mut patch = patch(SoundSource::Apps);

        for class in ["Audio/Sink", "Audio/Source", "Stream/Input/Audio", "Video/Source"] {
            patch.see(client(10, Some(200)));
            assert_eq!(patch.see(node(10, class)), []);
            assert_eq!(patch.see(port(11, 10, true, Some("FL"))), []);
            patch.see(Seen::Gone(11));
            patch.see(Seen::Gone(10));
        }
    }

    #[test]
    fn a_process_source_links_only_that_processs_streams() {
        let mut patch = patch(SoundSource::Process(300));

        assert_eq!(add_stream(&mut patch, (10, 11, 12), Some(200)), []);
        assert_eq!(add_stream(&mut patch, (20, 21, 22), None), []);
        assert_eq!(
            add_stream(&mut patch, (30, 31, 32), Some(300)),
            [link(31, IN_LEFT), link(32, IN_RIGHT)]
        );
    }

    #[test]
    fn a_mono_stream_feeds_both_channels() {
        let mut patch = patch(SoundSource::Apps);
        patch.see(client(10, Some(200)));
        patch.see(node(10, PLAYBACK_STREAM));

        assert_eq!(
            patch.see(port(11, 10, true, Some("MONO"))),
            [link(11, IN_LEFT), link(11, IN_RIGHT)]
        );
        assert_eq!(
            patch.see(port(12, 10, true, None)),
            [link(12, IN_LEFT), link(12, IN_RIGHT)]
        );
    }

    #[test]
    fn a_surround_streams_sides_go_to_their_side_and_its_centre_to_both() {
        let mut patch = patch(SoundSource::Apps);
        patch.see(client(10, Some(200)));
        patch.see(node(10, PLAYBACK_STREAM));

        assert_eq!(patch.see(port(11, 10, true, Some("RL"))), [link(11, IN_LEFT)]);
        assert_eq!(patch.see(port(12, 10, true, Some("SR"))), [link(12, IN_RIGHT)]);
        assert_eq!(
            patch.see(port(13, 10, true, Some("FC"))),
            [link(13, IN_LEFT), link(13, IN_RIGHT)]
        );
    }

    #[test]
    fn a_link_cut_by_hand_isnt_made_again() {
        let mut patch = patch(SoundSource::Apps);
        add_stream(&mut patch, (10, 11, 12), Some(200));
        patch.see(Seen::Link {
            id: 50,
            output: 11,
            input: IN_LEFT,
        });

        assert_eq!(patch.see(Seen::Gone(50)), []);
        assert_eq!(
            add_stream(&mut patch, (20, 21, 22), Some(201)),
            [link(21, IN_LEFT), link(22, IN_RIGHT)]
        );
    }

    #[test]
    fn a_link_added_by_hand_is_left_alone() {
        let mut patch = patch(SoundSource::Process(300));
        add_stream(&mut patch, (10, 11, 12), Some(200));

        assert_eq!(
            patch.see(Seen::Link {
                id: 50,
                output: 11,
                input: IN_LEFT,
            }),
            []
        );
        assert_eq!(patch.see(Seen::Gone(50)), []);
    }

    #[test]
    fn another_source_takes_the_old_links_away_makes_the_new_and_forgets_the_cuts() {
        let mut patch = patch(SoundSource::Process(200));
        add_stream(&mut patch, (10, 11, 12), Some(200));
        add_stream(&mut patch, (20, 21, 22), Some(300));
        reported(&mut patch, 50, 11, IN_LEFT);
        reported(&mut patch, 51, 12, IN_RIGHT);
        patch.see(Seen::Gone(51));

        assert_eq!(
            patch.take_from(SoundSource::Process(300)),
            [link(21, IN_LEFT), link(22, IN_RIGHT), unlink(11, IN_LEFT, 50)]
        );
        patch.see(Seen::Gone(50));
        reported(&mut patch, 52, 21, IN_LEFT);
        reported(&mut patch, 53, 22, IN_RIGHT);
        // Back to the first, its cut link is made again.
        assert_eq!(
            patch.take_from(SoundSource::Process(200)),
            [
                link(11, IN_LEFT),
                link(12, IN_RIGHT),
                unlink(21, IN_LEFT, 52),
                unlink(22, IN_RIGHT, 53)
            ]
        );
    }

    #[test]
    fn a_link_no_longer_wanted_before_it_is_reported_is_taken_away_once_it_is() {
        let mut patch = patch(SoundSource::Process(200));
        add_stream(&mut patch, (10, 11, 12), Some(200));

        assert_eq!(patch.take_from(SoundSource::Process(300)), []);

        assert_eq!(reported(&mut patch, 50, 11, IN_LEFT), [unlink(11, IN_LEFT, 50)]);
        assert_eq!(reported(&mut patch, 51, 12, IN_RIGHT), [unlink(12, IN_RIGHT, 51)]);
    }

    #[test]
    fn a_link_wanted_again_before_it_is_reported_isnt_made_twice() {
        let mut patch = patch(SoundSource::Process(200));
        add_stream(&mut patch, (10, 11, 12), Some(200));
        patch.take_from(SoundSource::Process(300));

        assert_eq!(patch.take_from(SoundSource::Process(200)), []);
        assert_eq!(reported(&mut patch, 50, 11, IN_LEFT), []);
        // It is Loaf's, so another source takes it away.
        assert_eq!(patch.take_from(SoundSource::Process(300)), [unlink(11, IN_LEFT, 50)]);
    }

    #[test]
    fn a_wanted_link_someone_else_made_is_used_and_never_taken_away() {
        let mut patch = patch(SoundSource::Process(200));
        add_stream(&mut patch, (10, 11, 12), Some(300));
        reported(&mut patch, 50, 11, IN_LEFT);

        assert_eq!(patch.take_from(SoundSource::Process(300)), [link(12, IN_RIGHT)]);
        assert_eq!(patch.take_from(SoundSource::Process(200)), []);
    }

    #[test]
    fn a_stream_that_goes_away_leaves_nothing_to_take_away() {
        let mut patch = patch(SoundSource::Apps);
        add_stream(&mut patch, (10, 11, 12), Some(200));
        patch.see(Seen::Link {
            id: 50,
            output: 11,
            input: IN_LEFT,
        });

        // Its ports go first, taking their links with them.
        assert_eq!(patch.see(Seen::Gone(11)), []);
        assert_eq!(patch.see(Seen::Gone(50)), []);
        assert_eq!(patch.see(Seen::Gone(12)), []);
        assert_eq!(patch.see(Seen::Gone(10)), []);
        // A stream that comes back later is linked anew.
        assert_eq!(
            add_stream(&mut patch, (10, 11, 12), Some(200)),
            [link(11, IN_LEFT), link(12, IN_RIGHT)]
        );
    }

    #[test]
    fn ports_seen_before_their_stream_are_linked_once_it_is_seen() {
        let mut patch = patch(SoundSource::Apps);
        assert_eq!(patch.see(port(11, 10, true, Some("FL"))), []);

        patch.see(client(10, Some(200)));

        assert_eq!(patch.see(node(10, PLAYBACK_STREAM)), [link(11, IN_LEFT)]);
    }

    #[test]
    fn a_stream_waits_for_its_clients_info_before_it_is_linked() {
        let mut patch = patch(SoundSource::Apps);
        patch.see(node(10, PLAYBACK_STREAM));
        assert_eq!(patch.see(port(11, 10, true, Some("FL"))), []);

        assert_eq!(patch.see(client(10, Some(200))), [link(11, IN_LEFT)]);
    }

    #[test]
    fn loafs_own_stream_seen_before_its_clients_info_is_never_linked() {
        let mut patch = patch(SoundSource::Apps);
        patch.see(node(10, PLAYBACK_STREAM));

        assert_eq!(patch.see(port(11, 10, true, Some("FL"))), []);
        assert_eq!(patch.see(client(10, Some(OWN))), []);
    }

    #[test]
    fn a_stream_no_client_made_is_taken_with_every_apps_sound() {
        let mut patch = patch(SoundSource::Apps);
        patch.see(Seen::Node {
            id: 10,
            class: Some(PLAYBACK_STREAM.to_owned()),
            client: None,
        });

        assert_eq!(patch.see(port(11, 10, true, Some("FL"))), [link(11, IN_LEFT)]);
    }

    #[test]
    fn nothing_is_linked_before_loafs_node_is_known() {
        let mut patch = Patch::new(OWN, SoundSource::Apps);
        patch.see(port(IN_LEFT, INPUT, false, Some("FL")));
        add_stream(&mut patch, (10, 11, 12), Some(200));
        assert_eq!(patch.see(port(IN_RIGHT, INPUT, false, Some("FR"))), []);

        assert_eq!(patch.input_is(INPUT), [link(11, IN_LEFT), link(12, IN_RIGHT)]);
    }
}
