//! The sound a share carries: what every other app plays, mixed by
//! `PipeWire` into a capture stream of Loaf's own that each app's playback is
//! linked into. Loaf's own playback (the call) is left out.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use core::cell::RefCell;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::mpsc::sync_channel;
use std::thread::{self, JoinHandle};
use std::{env, process};

use kodecs_pipewire::channel::{Receiver, Sender, channel};
use kodecs_pipewire::client::{Client as PipeWireClient, ClientListener};
use kodecs_pipewire::context::ContextRc;
use kodecs_pipewire::core::CoreRc;
use kodecs_pipewire::keys;
use kodecs_pipewire::link::Link;
use kodecs_pipewire::main_loop::MainLoopRc;
use kodecs_pipewire::node::{Node, NodeListener};
use kodecs_pipewire::properties::properties;
use kodecs_pipewire::registry::{GlobalObject, Listener, RegistryRc};
use kodecs_pipewire::spa::param::ParamType;
use kodecs_pipewire::spa::param::audio::{AudioChannel, AudioFormat, AudioInfoRaw, MAX_CHANNELS};
use kodecs_pipewire::spa::pod::{Object, PodBuf, Value};
use kodecs_pipewire::spa::utils::SpaTypes;
use kodecs_pipewire::spa::utils::dict::DictRef;
use kodecs_pipewire::stream::{Connect, Input, InputStream, StreamFlags, StreamListener, StreamState};
use kodecs_pipewire::types::ObjectType;

use super::{SOUND_CHANNELS, SOUND_RATE};

/// The name of the thread the sound arrives on.
const THREAD: &str = "pipewire-share-sound";

/// The name `PipeWire` knows the capture stream by.
const STREAM_NAME: &str = "loaf screen share";

/// What `PipeWire` calls a stream an app plays sound through.
const PLAYBACK: &str = "Stream/Output/Audio";

/// The samples in 10 ms of sound: 480 frames of two.
const TEN_MS_SAMPLES: usize = 960;

/// Why a share has no sound.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(super) enum NoSound {
    /// The `PipeWire` library isn't on this system, or didn't load.
    #[error("{0}")]
    NotLoaded(String),
    /// `PipeWire` wasn't reached: on its socket, or inside a sandbox that
    /// doesn't share it.
    #[error("{0}")]
    NoSocket(String),
    /// The capture stream wasn't made.
    #[error("{0}")]
    Stream(String),
}

/// The channel a port carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Channel {
    /// The left one.
    Left,
    /// The right one.
    Right,
    /// The only one.
    Mono,
    /// One a stereo share has no place for.
    Other,
}

impl Channel {
    /// The channel `PipeWire` names `name`.
    fn of(name: Option<&str>) -> Self {
        match name {
            Some("FL") => Self::Left,
            Some("FR") => Self::Right,
            Some("MONO") => Self::Mono,
            Some(_) | None => Self::Other,
        }
    }
}

/// Which way sound goes through a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// Out of its node.
    Out,
    /// Into its node.
    In,
}

/// A port of a node, as the registry describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Port {
    /// Its id.
    id: u32,
    /// Its node's id.
    node: u32,
    /// Which way sound goes through it.
    direction: Direction,
    /// The channel it carries.
    channel: Channel,
}

impl Port {
    /// The port the registry announced as `id` with `props`; `None` for
    /// one that names no node or direction.
    fn of(id: u32, props: &DictRef) -> Option<Self> {
        Some(Self {
            id,
            node: props.get(*keys::NODE_ID)?.parse().ok()?,
            direction: match props.get(*keys::PORT_DIRECTION)? {
                "out" => Direction::Out,
                "in" => Direction::In,
                _ => return None,
            },
            channel: Channel::of(props.get(*keys::AUDIO_CHANNEL)),
        })
    }
}

/// A process as `PipeWire`'s clients name the one they play for: its id,
/// and its program's file name. Inside a Flatpak sandbox the id is the
/// sandbox's own count, where every app's first process has the same one,
/// so the program's name tells them apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Player {
    /// `application.process.id`.
    process: Option<u32>,
    /// `application.process.binary`.
    program: Option<String>,
}

impl Player {
    /// The process `props` name: a node's, or a client's.
    fn of(props: &DictRef) -> Self {
        Self {
            process: props.get(*keys::APP_PROCESS_ID).and_then(|id| id.parse().ok()),
            program: props.get(*keys::APP_PROCESS_BINARY).map(str::to_owned),
        }
    }

    /// This process, as its own clients name it.
    fn this_process() -> Self {
        let program = env::current_exe().ok();
        Self {
            process: Some(process::id()),
            program: program
                .as_deref()
                .and_then(Path::file_name)
                .and_then(OsStr::to_str)
                .map(str::to_owned),
        }
    }

    /// Whether this is `loaf`: the same process id, and the same program
    /// where both name one.
    fn is(&self, loaf: &Self) -> bool {
        let same_program = match (&self.program, &loaf.program) {
            (Some(program), Some(loafs)) => program == loafs,
            (None, _) | (_, None) => true,
        };
        self.process.is_some() && self.process == loaf.process && same_program
    }
}

/// Where the sound a playback node plays comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sound {
    /// The app that made the node.
    ItsOwn,
    /// Sound that entered `PipeWire` elsewhere and is played again: the
    /// node is the output half of a loopback, a filter chain or an echo
    /// canceller (it names a `node.link-group`). What it plays is either
    /// another app's playback, which the share already carries, or what a
    /// microphone hears.
    PlayedAgain,
}

/// A node an app plays sound through, as its own properties describe it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Playback {
    /// The process the node names. One that plays through `PipeWire`'s
    /// Pulse server names it; one that plays through `PipeWire` itself or
    /// ALSA leaves that to its client.
    player: Player,
    /// The client that made the node.
    client: Option<u32>,
    /// Where its sound comes from.
    sound: Sound,
}

impl Playback {
    /// The playback node with `props`; `None` for a node of another kind.
    fn of(props: &DictRef) -> Option<Self> {
        (props.get(*keys::MEDIA_CLASS) == Some(PLAYBACK)).then(|| Self {
            player: Player::of(props),
            client: props.get(*keys::CLIENT_ID).and_then(|id| id.parse().ok()),
            sound: match props.get(*keys::NODE_LINK_GROUP) {
                Some(_) => Sound::PlayedAgain,
                None => Sound::ItsOwn,
            },
        })
    }
}

/// What is known of a client the registry announced.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Client {
    /// It was asked which process it is and hasn't answered.
    Asked,
    /// The process it is.
    Of(Player),
}

/// The links that carry `playback`, one node's output ports, into
/// `capture`, the capture stream's input ports, as output and input port:
/// left into left, right into right, and a lone channel into both.
fn links_for(playback: &[Port], capture: &[Port]) -> Vec<(u32, u32)> {
    let into = |wanted: Channel| capture.iter().filter(move |port| port.channel == wanted);
    playback
        .iter()
        .flat_map(|output| {
            let inputs: Vec<&Port> = match output.channel {
                Channel::Left => into(Channel::Left).collect(),
                Channel::Right => into(Channel::Right).collect(),
                Channel::Mono => into(Channel::Left).chain(into(Channel::Right)).collect(),
                Channel::Other => Vec::new(),
            };
            inputs.into_iter().map(move |input| (output.id, input.id))
        })
        .collect()
}

/// What the registry has told of the graph: the playback nodes, the
/// clients that made them, and the ports.
#[derive(Debug, Default)]
struct Graph {
    /// Every playback node that has described itself, by id.
    playback: BTreeMap<u32, Playback>,
    /// Every client announced, by id.
    clients: BTreeMap<u32, Client>,
    /// Every port, by id.
    ports: BTreeMap<u32, Port>,
}

impl Graph {
    /// Forgets the node, client or port `id`, which is gone.
    fn remove(&mut self, id: u32) {
        self.playback.remove(&id);
        self.clients.remove(&id);
        self.ports.remove(&id);
    }

    /// Whether the share carries `playback`: an app's own sound, of a
    /// process other than `loaf`. The process is the one the node names,
    /// and otherwise its client's, once that has answered; a node whose
    /// client this connection isn't shown is some other app's.
    fn is_shared(&self, playback: &Playback, loaf: &Player) -> bool {
        if playback.sound == Sound::PlayedAgain {
            return false;
        }
        if playback.player.process.is_some() {
            return !playback.player.is(loaf);
        }
        match playback.client.and_then(|client| self.clients.get(&client)) {
            Some(Client::Of(player)) => !player.is(loaf),
            Some(Client::Asked) => false,
            None => true,
        }
    }

    /// The links the graph calls for now, into the capture stream that is
    /// the node `capture`, with Loaf's own playback, `loaf`'s, left out.
    fn links_into(&self, capture: u32, loaf: &Player) -> BTreeSet<(u32, u32)> {
        let ports_of = |node: u32, direction: Direction| {
            let ports = self.ports.values().copied();
            ports
                .filter(|port| port.node == node && port.direction == direction)
                .collect::<Vec<_>>()
        };
        let inputs = ports_of(capture, Direction::In);
        let shared = self
            .playback
            .iter()
            .filter(|(_, playback)| self.is_shared(playback, loaf));
        shared
            .flat_map(|(node, _)| links_for(&ports_of(*node, Direction::Out), &inputs))
            .collect()
    }
}

/// Sound of any length, handed on 10 ms at a time.
#[derive(Debug, Default)]
struct TenMs {
    /// The samples that don't fill 10 ms yet.
    waiting: Vec<i16>,
}

impl TenMs {
    /// Takes `samples` and hands `on_sound` each 10 ms they complete.
    fn push(&mut self, samples: impl IntoIterator<Item = i16>, on_sound: &mut impl FnMut(&[i16])) {
        for sample in samples {
            self.waiting.push(sample);
            if self.waiting.len() == TEN_MS_SAMPLES {
                on_sound(&self.waiting);
                self.waiting.clear();
            }
        }
    }
}

/// The share's sound being captured, on a thread of its own. Dropping it
/// takes the links and the stream away and ends the thread.
pub(super) struct ShareSound {
    /// Tells the thread to stop.
    stop: Sender<()>,
    /// The thread; `None` once it was joined.
    thread: Option<JoinHandle<()>>,
}

impl ShareSound {
    /// Starts capturing what every app but Loaf plays. `on_sound` gets it
    /// 10 ms at a time, as interleaved 16-bit samples at [`SOUND_RATE`] in
    /// [`SOUND_CHANNELS`] channels, on the sound's thread; nothing comes
    /// while nothing plays.
    ///
    /// # Errors
    ///
    /// Why no sound is captured.
    pub(super) fn start(on_sound: impl FnMut(&[i16]) + Send + 'static) -> Result<Self, NoSound> {
        kodecs_pipewire::load().map_err(|error| NoSound::NotLoaded(error.to_string()))?;
        let (stop, stopped) = channel().map_err(|error| NoSound::Stream(error.to_string()))?;
        let (report_start, start) = sync_channel(1);
        let thread = thread::Builder::new()
            .name(THREAD.to_owned())
            .spawn(move || {
                let (capturing, started) = match Capturing::new(on_sound) {
                    Ok(capturing) => (Some(capturing), Ok(())),
                    Err(error) => (None, Err(error)),
                };
                // Whoever started this waits for the answer.
                drop(report_start.send(started));
                if let Some(capturing) = capturing {
                    capturing.run(stopped);
                }
            })
            .map_err(|error| NoSound::Stream(format!("the {THREAD} thread didn't start: {error}")))?;
        match start.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(NoSound::Stream(format!(
                "the {THREAD} thread ended before it connected"
            ))),
        }
    }
}

impl Drop for ShareSound {
    fn drop(&mut self) {
        // A thread that ended takes no more.
        let _already_ended = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has ended all the same.
            drop(thread.join());
        }
    }
}

/// What the registry's and the nodes' callbacks share.
struct Linking {
    /// Makes the links.
    core: CoreRc,
    /// Binds the nodes.
    registry: RegistryRc,
    /// The capture stream.
    stream: InputStream,
    /// What is known of the graph.
    graph: RefCell<Graph>,
    /// This process, whose playback is left out.
    loaf: Player,
    /// The links made, by output and input port. Dropping one removes it.
    links: RefCell<BTreeMap<(u32, u32), Link>>,
    /// The playback nodes asked to describe themselves, by id.
    asked: RefCell<BTreeMap<u32, (Node, NodeListener)>>,
    /// The clients asked which process they are, by id.
    asked_clients: RefCell<BTreeMap<u32, (PipeWireClient, ClientListener)>>,
}

impl Linking {
    /// Takes what the registry announced: a port is noted, and a client
    /// and a node an app plays through are asked to describe themselves.
    fn take(self: &Rc<Self>, global: &GlobalObject<&DictRef>) {
        let Some(props) = global.props else {
            return;
        };
        let port = (global.type_ == ObjectType::Port).then(|| Port::of(global.id, props));
        if let Some(port) = port.flatten() {
            self.graph.borrow_mut().ports.insert(global.id, port);
            self.link();
        }
        if global.type_ == ObjectType::Client {
            self.ask_which_process(global);
        }
        if global.type_ == ObjectType::Node && props.get(*keys::MEDIA_CLASS) == Some(PLAYBACK) {
            self.ask_whose(global);
        }
    }

    /// Asks the client `global` for its properties, which name its
    /// process; the registry's announcement doesn't.
    fn ask_which_process(self: &Rc<Self>, global: &GlobalObject<&DictRef>) {
        let client = match self.registry.bind::<PipeWireClient, _>(global) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%error, client = global.id, "a client couldn't be asked which process it is");
                return;
            }
        };
        let (linking, id) = (Rc::downgrade(self), global.id);
        let listener = client
            .add_listener_local()
            .info(move |info| {
                let (Some(linking), Some(props)) = (linking.upgrade(), info.props()) else {
                    return;
                };
                linking
                    .graph
                    .borrow_mut()
                    .clients
                    .insert(id, Client::Of(Player::of(props)));
                linking.link();
            })
            .register();
        self.graph.borrow_mut().clients.insert(id, Client::Asked);
        self.asked_clients.borrow_mut().insert(id, (client, listener));
    }

    /// Asks the playback node `global` for its properties, which name its
    /// process, its client and its link group; the registry's announcement
    /// doesn't.
    fn ask_whose(self: &Rc<Self>, global: &GlobalObject<&DictRef>) {
        let node = match self.registry.bind::<Node, _>(global) {
            Ok(node) => node,
            Err(error) => {
                tracing::warn!(%error, node = global.id, "an app's playback couldn't be asked whose it is");
                return;
            }
        };
        let (linking, id) = (Rc::downgrade(self), global.id);
        let listener = node
            .add_listener_local()
            .info(move |info| {
                let Some(linking) = linking.upgrade() else {
                    return;
                };
                if let Some(playback) = info.props().and_then(Playback::of) {
                    linking.graph.borrow_mut().playback.insert(id, playback);
                    linking.link();
                }
            })
            .register();
        self.asked.borrow_mut().insert(id, (node, listener));
    }

    /// Forgets the node, client or port `id`, which is gone, with its
    /// links.
    fn forget(&self, id: u32) {
        self.graph.borrow_mut().remove(id);
        self.asked.borrow_mut().remove(&id);
        self.asked_clients.borrow_mut().remove(&id);
        self.link();
    }

    /// Makes the links the graph calls for and has none of yet, and drops
    /// the ones it no longer calls for.
    fn link(&self) {
        let wanted = self.graph.borrow().links_into(self.stream.node_id(), &self.loaf);
        let mut links = self.links.borrow_mut();
        links.retain(|ports, _| wanted.contains(ports));
        for (output, input) in wanted {
            if links.contains_key(&(output, input)) {
                continue;
            }
            let properties = properties! {
                *keys::LINK_OUTPUT_PORT => output.to_string(),
                *keys::LINK_INPUT_PORT => input.to_string(),
                // The link goes when the share's sound does.
                *keys::OBJECT_LINGER => "false",
            };
            match self.core.create_object::<Link>("link-factory", &properties) {
                Ok(link) => drop(links.insert((output, input), link)),
                Err(error) => tracing::warn!(%error, output, input, "an app's sound wasn't linked into the share"),
            }
        }
    }
}

/// The capture stream connected, on the thread that owns it.
struct Capturing {
    /// The loop the callbacks run on.
    main_loop: MainLoopRc,
    /// Hears of the stream's sound and state.
    _stream_listener: StreamListener<Input>,
    /// Hears of nodes and ports coming and going.
    _registry_listener: Listener,
    /// What those callbacks share.
    _linking: Rc<Linking>,
}

impl Capturing {
    /// Connects to `PipeWire` and makes the capture stream, which nothing
    /// is linked into until an app plays.
    fn new(on_sound: impl FnMut(&[i16]) + 'static) -> Result<Self, NoSound> {
        let no_socket = |error: kodecs_pipewire::Error| NoSound::NoSocket(error.to_string());
        let no_stream = |error: kodecs_pipewire::Error| NoSound::Stream(error.to_string());
        let main_loop = MainLoopRc::new(None).map_err(no_socket)?;
        let context = ContextRc::new(&main_loop, None).map_err(no_socket)?;
        let core = context.connect_rc(None).map_err(no_socket)?;
        let registry = core.get_registry_rc().map_err(no_socket)?;
        let properties = properties! {
            *keys::MEDIA_TYPE => "Audio",
            *keys::MEDIA_CATEGORY => "Capture",
            *keys::MEDIA_CLASS => "Stream/Input/Audio",
            *keys::NODE_NAME => STREAM_NAME,
            // Loaf links what it carries; nothing else is to be linked in.
            *keys::NODE_AUTOCONNECT => "false",
        };
        let stream = InputStream::new(core.clone(), STREAM_NAME, properties).map_err(no_stream)?;
        let linking = Rc::new(Linking {
            core,
            registry: registry.clone(),
            stream: stream.clone(),
            graph: RefCell::default(),
            loaf: Player::this_process(),
            links: RefCell::default(),
            asked: RefCell::default(),
            asked_clients: RefCell::default(),
        });
        let sound = RefCell::new((TenMs::default(), on_sound));
        let stream_listener = stream
            .add_listener_local()
            .state_changed({
                let linking = Rc::downgrade(&linking);
                move |_, _, new| {
                    if let StreamState::Error(error) = new {
                        tracing::warn!(%error, "the share's sound stopped");
                    } else if let Some(linking) = linking.upgrade() {
                        // The stream may have its node and ports now.
                        linking.link();
                    } else {
                        // The capture is being taken down.
                    }
                }
            })
            .process(move |process| {
                while let Some(buffer) = process.dequeue_buffer() {
                    let Some(data) = buffer.datas().first() else {
                        continue;
                    };
                    let (Some(bytes), Some(chunk)) = (data.data(), data.chunk()) else {
                        continue;
                    };
                    let filled = usize::try_from(chunk.offset())
                        .ok()
                        .zip(usize::try_from(chunk.size()).ok())
                        .and_then(|(offset, size)| bytes.get(offset..offset.checked_add(size)?));
                    let Some(filled) = filled else {
                        continue;
                    };
                    let (pairs, _half_a_sample) = filled.as_chunks::<2>();
                    let samples = pairs.iter().map(|[low, high]| sample_of(*low, *high));
                    let (ten_ms, on_sound) = &mut *sound.borrow_mut();
                    ten_ms.push(samples, on_sound);
                }
            })
            .register();
        let registry_listener = registry
            .add_listener_local()
            .global({
                let linking = Rc::downgrade(&linking);
                move |global| {
                    if let Some(linking) = linking.upgrade() {
                        linking.take(global);
                    }
                }
            })
            .global_remove({
                let linking = Rc::downgrade(&linking);
                move |id| {
                    if let Some(linking) = linking.upgrade() {
                        linking.forget(id);
                    }
                }
            })
            .register();
        let format = PodBuf::new(&Value::Object(sound_format())).map_err(|error| NoSound::Stream(error.to_string()))?;
        stream
            .connect(Connect {
                id: None,
                flags: StreamFlags::MAP_BUFFERS,
                params: &[&*format],
            })
            .map_err(no_stream)?;
        Ok(Self {
            main_loop,
            _stream_listener: stream_listener,
            _registry_listener: registry_listener,
            _linking: linking,
        })
    }

    /// Runs until `stopped` gets a message.
    fn run(self, stopped: Receiver<()>) {
        let main_loop = self.main_loop.clone();
        let _attached = stopped.attach(self.main_loop.loop_(), move |()| main_loop.quit());
        self.main_loop.run();
    }
}

/// The 16-bit sample that is `low` then `high` in memory, as the stream's
/// format puts the lower byte first.
fn sample_of(low: u8, high: u8) -> i16 {
    (u16::from(high).wrapping_shl(8) | u16::from(low)).cast_signed()
}

/// The format the capture stream takes: 16-bit samples, left then right,
/// at [`SOUND_RATE`].
fn sound_format() -> Object {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::S16LE);
    info.set_rate(SOUND_RATE);
    // Two channels are fewer than any limit, so this can't fail.
    drop(info.set_channels(SOUND_CHANNELS));
    let mut position = [AudioChannel::Unknown; MAX_CHANNELS];
    let [left, right, ..] = &mut position;
    (*left, *right) = (AudioChannel::FL, AudioChannel::FR);
    info.set_position(position);
    Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// The process `id` running `program`.
    fn player(id: u32, program: &str) -> Player {
        Player {
            process: Some(id),
            program: Some(program.to_owned()),
        }
    }

    /// This process, as the tests name Loaf.
    fn loaf() -> Player {
        player(4242, "loaf")
    }

    /// A playback node of an app's own sound that names `player` and the
    /// client `client`.
    const fn playback(player: Player, client: Option<u32>) -> Playback {
        Playback {
            player,
            client,
            sound: Sound::ItsOwn,
        }
    }

    /// The playback node 20, with a left and a right port, 21 and 22, in
    /// the graph the capture stream is in.
    fn graph_playing(playback: Playback) -> Graph {
        let mut graph = graph();
        graph.ports.insert(21, output(21, 20, Channel::Left));
        graph.ports.insert(22, output(22, 20, Channel::Right));
        graph.playback.insert(20, playback);
        graph
    }

    /// The links for the whole of node 20.
    fn linked() -> BTreeSet<(u32, u32)> {
        BTreeSet::from([(21, 11), (22, 12)])
    }

    /// The capture stream's node.
    const CAPTURE: u32 = 10;

    /// An output port `id` of `node` carrying `channel`.
    const fn output(id: u32, node: u32, channel: Channel) -> Port {
        Port {
            id,
            node,
            direction: Direction::Out,
            channel,
        }
    }

    /// A graph with the capture stream's two input ports, 11 and 12.
    fn graph() -> Graph {
        let mut graph = Graph::default();
        for (id, channel) in [(11, Channel::Left), (12, Channel::Right)] {
            graph.ports.insert(
                id,
                Port {
                    id,
                    node: CAPTURE,
                    direction: Direction::In,
                    channel,
                },
            );
        }
        graph
    }

    #[test]
    fn a_node_that_names_another_process_is_shared_and_loafs_own_is_not() {
        let other = graph_playing(playback(player(900, "firefox"), None));
        let own = graph_playing(playback(loaf(), None));

        assert_eq!(other.links_into(CAPTURE, &loaf()), linked());
        assert!(own.links_into(CAPTURE, &loaf()).is_empty());
    }

    #[test]
    fn another_sandboxs_process_with_loafs_id_is_shared() {
        let graph = graph_playing(playback(player(4242, "firefox"), None));

        assert_eq!(graph.links_into(CAPTURE, &loaf()), linked());
    }

    #[test]
    fn a_process_with_loafs_id_that_names_no_program_is_loaf() {
        let unnamed_program = Player {
            process: Some(4242),
            program: None,
        };
        let graph = graph_playing(playback(unnamed_program, None));

        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());
    }

    #[test]
    fn a_node_that_names_no_process_is_its_clients() {
        // An app that plays through PipeWire itself or ALSA: only its
        // client names the process.
        let mut own = graph_playing(playback(Player::default(), Some(5)));
        own.clients.insert(5, Client::Of(loaf()));
        let mut other = graph_playing(playback(Player::default(), Some(5)));
        other.clients.insert(5, Client::Of(player(900, "mpv")));

        assert!(own.links_into(CAPTURE, &loaf()).is_empty());
        assert_eq!(other.links_into(CAPTURE, &loaf()), linked());
    }

    #[test]
    fn a_node_waits_for_its_client_to_say_which_process_it_is() {
        let mut graph = graph_playing(playback(Player::default(), Some(5)));
        graph.clients.insert(5, Client::Asked);
        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());

        graph.clients.insert(5, Client::Of(player(900, "mpv")));

        assert_eq!(graph.links_into(CAPTURE, &loaf()), linked());
    }

    #[test]
    fn a_node_whose_client_isnt_shown_is_shared() {
        let no_client = graph_playing(playback(Player::default(), None));
        let hidden_client = graph_playing(playback(Player::default(), Some(5)));

        assert_eq!(no_client.links_into(CAPTURE, &loaf()), linked());
        assert_eq!(hidden_client.links_into(CAPTURE, &loaf()), linked());
    }

    #[test]
    fn sound_played_again_is_not_shared() {
        // The output half of a loopback, a filter chain or an echo
        // canceller.
        let graph = graph_playing(Playback {
            player: Player::default(),
            client: None,
            sound: Sound::PlayedAgain,
        });

        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());
    }

    #[test]
    fn stereo_is_linked_by_channel_and_mono_to_both() {
        let capture = graph().ports.into_values().collect::<Vec<_>>();
        let stereo = [output(21, 20, Channel::Left), output(22, 20, Channel::Right)];
        let mono = [output(31, 30, Channel::Mono)];
        let rear = [output(41, 40, Channel::Other)];

        assert_eq!(links_for(&stereo, &capture), [(21, 11), (22, 12)]);
        assert_eq!(links_for(&mono, &capture), [(31, 11), (31, 12)]);
        assert_eq!(links_for(&rear, &capture), []);
    }

    #[test]
    fn a_node_that_appears_later_is_linked() {
        let mut graph = graph();
        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());

        // An app starts playing: its ports are announced, then it
        // describes itself as another process's.
        graph.ports.insert(21, output(21, 20, Channel::Left));
        graph.ports.insert(22, output(22, 20, Channel::Right));
        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());
        graph.playback.insert(20, playback(player(900, "firefox"), None));

        assert_eq!(graph.links_into(CAPTURE, &loaf()), linked());
    }

    #[test]
    fn a_node_that_goes_takes_its_links_with_it() {
        let mut graph = graph_playing(playback(player(900, "firefox"), None));
        assert_eq!(graph.links_into(CAPTURE, &loaf()), linked());

        graph.remove(21);
        graph.remove(22);
        graph.remove(20);

        assert!(graph.links_into(CAPTURE, &loaf()).is_empty());
    }

    #[test]
    fn a_client_that_goes_is_forgotten() {
        let mut graph = graph_playing(playback(Player::default(), Some(5)));
        graph.clients.insert(5, Client::Of(loaf()));

        graph.remove(5);

        assert!(graph.clients.is_empty());
    }

    #[test]
    fn a_sample_is_read_lower_byte_first() {
        assert_eq!(sample_of(0x34, 0x12), 0x1234);
        assert_eq!(sample_of(0xFF, 0xFF), -1);
        assert_eq!(sample_of(0x00, 0x80), i16::MIN);
    }

    #[test]
    fn sound_of_any_length_is_handed_on_in_ten_ms_pieces() {
        let mut ten_ms = TenMs::default();
        let mut pieces = Vec::new();
        let mut on_sound = |piece: &[i16]| pieces.push(piece.to_vec());
        let mut next = 0_i16;
        let mut samples = |count: usize| {
            let from = next;
            next += i16::try_from(count).unwrap();
            from..next
        };

        ten_ms.push(samples(100), &mut on_sound);
        ten_ms.push(samples(1000), &mut on_sound);
        ten_ms.push(samples(860), &mut on_sound);

        // 1960 samples: two pieces, and 40 that wait.
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0], (0..960).collect::<Vec<i16>>());
        assert_eq!(pieces[1], (960..1920).collect::<Vec<i16>>());
    }
}
