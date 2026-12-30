//! The call's audio through `PipeWire`: the inputs and outputs it has,
//! capture from an input and playback on an output, each stream on a
//! thread of its own.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use core::fmt::{self, Display, Formatter};
use std::collections::HashSet;
use std::io::Cursor;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{Builder, JoinHandle};

use livekit::webrtc::native::pipewire as webrtc_pipewire;
use loaf_core::calls::AudioDirection;
use pipewire::channel::{Receiver, Sender, channel};
use pipewire::context::ContextRc;
use pipewire::core::{CoreRc, Listener, PW_ID_CORE};
use pipewire::keys;
use pipewire::main_loop::MainLoopRc;
use pipewire::metadata::Metadata;
use pipewire::properties::properties;
use pipewire::registry::GlobalObject;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::sys::{SPA_AUDIO_CHANNEL_FL, SPA_AUDIO_CHANNEL_FR};
use pipewire::spa::utils::dict::DictRef;
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{Stream, StreamBox, StreamFlags, StreamState};
use pipewire::types::ObjectType;
use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

use super::super::devices::Listed;
use super::pipeline::SAMPLE_RATE;
use crate::messages;

/// The inputs or the outputs `PipeWire` has, as the device list knows
/// them, and the node a stream targets for each entry of that list.
pub(super) struct Devices {
    /// Their names, the system's default first.
    list: Listed,
    /// The node to target for each entry of `list`; `None` for the
    /// default's entry, so the stream follows the default as it changes.
    targets: Vec<Option<String>>,
}

impl Devices {
    /// Their names, the system's default first.
    pub(super) const fn list(&self) -> &Listed {
        &self.list
    }

    /// The node to target for the list's entry at `index`; `None` follows
    /// the system's default.
    pub(super) fn target(&self, index: usize) -> Option<String> {
        self.targets.get(index).cloned().flatten()
    }
}

/// An audio device's node as the registry gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    /// Whether it is captured from or played on.
    direction: AudioDirection,
    /// What it is known by in `PipeWire`, and targeted by.
    name: String,
    /// What it is called for people.
    description: String,
    /// How much `PipeWire` prefers it when nothing is set as default.
    priority: i32,
}

/// Why `PipeWire` couldn't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::platform::media_engine) struct PipeWireError {
    /// `PipeWire`'s own words.
    cause: String,
}

impl PipeWireError {
    /// `PipeWire` failed, in `cause`'s words.
    pub(super) const fn new(cause: String) -> Self {
        Self { cause }
    }
}

impl Display for PipeWireError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&messages::pipewire_unreachable(&self.cause))
    }
}

impl From<pipewire::Error> for PipeWireError {
    fn from(error: pipewire::Error) -> Self {
        Self {
            cause: error.to_string(),
        }
    }
}

/// Loads `PipeWire` for this process.
///
/// libwebrtc's own copies of `PipeWire`'s functions take the library's place
/// in Loaf, and stay unset until libwebrtc has loaded it.
///
/// # Errors
///
/// `libpipewire-0.3.so.0` couldn't be loaded.
pub(super) fn load() -> Result<(), PipeWireError> {
    if webrtc_pipewire::initialize() {
        Ok(())
    } else {
        Err(PipeWireError {
            cause: "libpipewire-0.3.so.0 couldn't be loaded".to_owned(),
        })
    }
}

/// The inputs or the outputs `PipeWire` has now, as `direction` says, asked
/// of it once.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached.
pub(super) fn devices(direction: AudioDirection) -> Result<Devices, PipeWireError> {
    load()?;
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let nodes = Rc::new(RefCell::new(Vec::new()));
    let default = Rc::new(RefCell::new(None));
    // The default metadata's listener and the metadata, kept until it has
    // answered; the listener drops first, while its proxy still exists.
    let metadata = Rc::new(RefCell::new(None));
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (nodes, default, metadata, registry) = (
                Rc::clone(&nodes),
                Rc::clone(&default),
                Rc::clone(&metadata),
                registry.downgrade(),
            );
            move |global| {
                if let Some(node) = audio_node(global) {
                    nodes.borrow_mut().push(node);
                    return;
                }
                if is_default_metadata(global)
                    && let Some(registry) = registry.upgrade()
                    && let Ok(bound) = registry.bind::<Metadata, _>(global)
                {
                    let default = Rc::clone(&default);
                    let listener = bound
                        .add_listener_local()
                        .property(move |_, key, _, value| {
                            if key == Some(default_key(direction)) {
                                *default.borrow_mut() = value.and_then(node_name_in);
                            }
                            0_i32
                        })
                        .register();
                    *metadata.borrow_mut() = Some((listener, bound));
                }
            }
        })
        .register();
    // One round trip lists the objects; a second has the metadata answer.
    for _ in 0..2_u8 {
        round_trip(&main_loop, &core)?;
    }
    let nodes = nodes.borrow().clone();
    let default = default.borrow().clone();
    Ok(read_devices(nodes, direction, default.as_deref()))
}

/// Waits until `PipeWire` has answered everything asked of it so far.
///
/// # Errors
///
/// The connection to `PipeWire` was lost meanwhile.
fn round_trip(main_loop: &MainLoopRc, core: &CoreRc) -> Result<(), PipeWireError> {
    let done = Rc::new(Cell::new(false));
    let lost = Rc::new(RefCell::new(None));
    let pending = core.sync(0)?;
    let _listener = core
        .add_listener_local()
        .done({
            let (done, main_loop) = (Rc::clone(&done), main_loop.downgrade());
            move |id, seq| {
                if id == PW_ID_CORE && seq == pending {
                    done.set(true);
                    if let Some(main_loop) = main_loop.upgrade() {
                        main_loop.quit();
                    }
                }
            }
        })
        .error({
            let (lost, main_loop) = (Rc::clone(&lost), main_loop.downgrade());
            move |id, _, _, message| {
                if id == PW_ID_CORE {
                    *lost.borrow_mut() = Some(message.to_owned());
                    if let Some(main_loop) = main_loop.upgrade() {
                        main_loop.quit();
                    }
                }
            }
        })
        .register();
    while !done.get() {
        if let Some(cause) = lost.borrow_mut().take() {
            return Err(PipeWireError { cause });
        }
        main_loop.run();
    }
    Ok(())
}

/// The audio device's node `global` is; `None` for any other object.
fn audio_node(global: &GlobalObject<&DictRef>) -> Option<Node> {
    if global.type_ != ObjectType::Node {
        return None;
    }
    let props = global.props?;
    let direction = match props.get(*keys::MEDIA_CLASS)? {
        "Audio/Source" => AudioDirection::Input,
        "Audio/Sink" => AudioDirection::Output,
        _ => return None,
    };
    let name = props.get(*keys::NODE_NAME)?.to_owned();
    let description = props.get(*keys::NODE_DESCRIPTION).unwrap_or(&name).to_owned();
    let priority = props
        .get(*keys::PRIORITY_SESSION)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0_i32);
    Some(Node {
        direction,
        name,
        description,
        priority,
    })
}

/// The key of the default metadata that names the default device of
/// `direction`.
const fn default_key(direction: AudioDirection) -> &'static str {
    match direction {
        AudioDirection::Input => "default.audio.source",
        AudioDirection::Output => "default.audio.sink",
    }
}

/// Whether `global` is the metadata that names the default devices.
fn is_default_metadata(global: &GlobalObject<&DictRef>) -> bool {
    global.type_ == ObjectType::Metadata && global.props.and_then(|props| props.get("metadata.name")) == Some("default")
}

/// The node named in a default device's metadata value, `{"name": "…"}`.
fn node_name_in(value: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Named {
        /// The node's name.
        name: String,
    }
    serde_json::from_str::<Named>(value).ok().map(|named| named.name)
}

/// The devices of `direction` that `nodes` make, `default` being the
/// default's node name. With no default set, `PipeWire` uses the node it
/// prefers most.
fn read_devices(nodes: Vec<Node>, direction: AudioDirection, default: Option<&str>) -> Devices {
    let nodes: Vec<Node> = nodes.into_iter().filter(|node| node.direction == direction).collect();
    let default = default
        .and_then(|name| nodes.iter().find(|node| node.name == name))
        .or_else(|| nodes.iter().max_by_key(|node| node.priority))
        .map(|node| node.description.clone());
    let mut targets = vec![None];
    targets.extend(nodes.iter().map(|node| Some(node.name.clone())));
    let entries = default
        .into_iter()
        .chain(nodes.into_iter().map(|node| node.description));
    Devices {
        list: Listed::read(entries),
        targets,
    }
}

/// A stream on a thread of its own, running until it is dropped.
pub(super) struct StreamThread {
    /// Tells the stream's thread to stop.
    quit: Sender<()>,
    /// The stream's thread.
    thread: Option<JoinHandle<()>>,
}

impl Drop for StreamThread {
    fn drop(&mut self) {
        // A thread whose loop is gone has stopped already.
        let _gone = self.quit.send(());
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("a PipeWire stream's thread panicked");
        }
    }
}

/// Which way a stream goes, and what it is called.
#[derive(Clone, Copy)]
enum StreamKind {
    /// The microphone, captured.
    Capture,
    /// The call's sound, played.
    Playback,
}

impl StreamKind {
    /// What its node and thread are called.
    const fn name(self) -> &'static str {
        match self {
            Self::Capture => "loaf-microphone",
            Self::Playback => "loaf-playback",
        }
    }

    /// Which way its samples go, for `PipeWire`.
    const fn direction(self) -> Direction {
        match self {
            Self::Capture => Direction::Input,
            Self::Playback => Direction::Output,
        }
    }

    /// What `PipeWire` files it under.
    const fn category(self) -> &'static str {
        match self {
            Self::Capture => "Capture",
            Self::Playback => "Playback",
        }
    }
}

/// Captures from `target`, or the system's default for `None`, one channel
/// at [`SAMPLE_RATE`] with samples from -1 to 1, handing each batch of
/// samples to `samples` on the capture's thread. Why `PipeWire` stopped
/// capturing goes to `stopped`.
///
/// # Errors
///
/// `PipeWire` can't be reached, or won't make the capture.
pub(super) fn capture(
    target: Option<String>,
    mut samples: impl FnMut(&[f32]) + Send + 'static,
    stopped: UnboundedSender<String>,
) -> Result<StreamThread, PipeWireError> {
    start(StreamKind::Capture, target, stopped, move |stream| {
        take_captured(stream, &mut samples);
    })
}

/// Hands the samples of `stream`'s next captured buffer to `samples`, as
/// the 32-bit floats they were asked for in; nothing when it has none.
pub(super) fn take_captured(stream: &Stream, samples: &mut impl FnMut(&[f32])) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let chunk = data.chunk();
    let (offset, size) = (usize::try_from(chunk.offset()), usize::try_from(chunk.size()));
    let (Ok(offset), Ok(size)) = (offset, size) else {
        return;
    };
    if let Some(bytes) = data
        .data()
        .and_then(|bytes| bytes.get(offset..offset.saturating_add(size)))
    {
        // The format asked for is little-endian floats.
        #[expect(clippy::little_endian_bytes, reason = "PipeWire gives F32LE as asked")]
        let floats: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect();
        samples(&floats);
    }
}

/// Plays on `target`, or the system's default for `None`, at
/// [`SAMPLE_RATE`], asking `fill` on the playback's thread for each batch
/// it plays: one sample from -1 to 1 a frame, which both ears hear. Why
/// `PipeWire` stopped playing goes to `stopped`.
///
/// # Errors
///
/// `PipeWire` can't be reached, or won't make the playback.
pub(super) fn play(
    target: Option<String>,
    mut fill: impl FnMut(&mut [f32]) + Send + 'static,
    stopped: UnboundedSender<String>,
) -> Result<StreamThread, PipeWireError> {
    let mut floats = Vec::new();
    start(StreamKind::Playback, target, stopped, move |stream| {
        let Some(mut buffer) = stream.dequeue_buffer() else {
            return;
        };
        let requested = usize::try_from(buffer.requested()).unwrap_or(usize::MAX);
        let Some(data) = buffer.datas_mut().first_mut() else {
            return;
        };
        let Some(bytes) = data.data() else {
            return;
        };
        let (room, _) = bytes.as_chunks_mut::<FRAME_BYTES>();
        // Asked for nothing in particular, the whole buffer is filled.
        let frames = if requested == 0 {
            room.len()
        } else {
            requested.min(room.len())
        };
        floats.resize(frames, 0.0);
        fill(&mut floats);
        write_frames(&floats, room);
        let chunk = data.chunk_mut();
        *chunk.offset_mut() = 0;
        *chunk.stride_mut() = PLAYBACK_STRIDE;
        *chunk.size_mut() = u32::try_from(frames.saturating_mul(FRAME_BYTES)).unwrap_or(u32::MAX);
    })
}

/// Bytes in one sample of the format streams are made in.
const SAMPLE_BYTES: usize = 4;

/// The playback's channels: left and right.
const PLAYBACK_CHANNELS: u8 = 2;

/// Bytes in one frame of the playback: a sample for each ear.
#[expect(clippy::as_conversions, reason = "widening a u8; `From` isn't const")]
const FRAME_BYTES: usize = SAMPLE_BYTES * PLAYBACK_CHANNELS as usize;

/// Bytes from one frame of the playback to the next.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "eight bytes; `TryFrom` isn't const"
)]
const PLAYBACK_STRIDE: i32 = FRAME_BYTES as i32;

/// Writes each of `samples` into the frame it plays in, for both ears, as
/// the playback's format has it.
fn write_frames(samples: &[f32], frames: &mut [[u8; FRAME_BYTES]]) {
    for (sample, frame) in samples.iter().zip(frames) {
        // The format asked for is little-endian floats.
        #[expect(clippy::little_endian_bytes, reason = "PipeWire takes F32LE as asked")]
        let le = sample.to_le_bytes();
        frame.as_chunks_mut::<SAMPLE_BYTES>().0.fill(le);
    }
}

/// Starts a stream of `kind` on `target`, or the system's default for
/// `None`, on a thread of its own, calling `process` there each time
/// `PipeWire` has a buffer for it. Why `PipeWire` stopped it goes to
/// `stopped`.
///
/// # Errors
///
/// `PipeWire` can't be reached, or won't make the stream.
fn start(
    kind: StreamKind,
    target: Option<String>,
    stopped: UnboundedSender<String>,
    process: impl FnMut(&Stream) + Send + 'static,
) -> Result<StreamThread, PipeWireError> {
    on_thread(kind.name(), move |quit, started| {
        run_stream(kind, target, process, stopped, quit, started)
    })
}

/// Runs `run` on a thread of its own named `name`, and waits until it says
/// it started. `run` gets what tells it to stop.
///
/// # Errors
///
/// The thread couldn't be made, or `run` failed before it started.
pub(super) fn on_thread(
    name: &str,
    run: impl FnOnce(Receiver<()>, Started) -> Result<(), PipeWireError> + Send + 'static,
) -> Result<StreamThread, PipeWireError> {
    let (quit, quit_received) = channel();
    let (started, start) = sync_channel(1);
    let thread = Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let failed = started.clone();
            if let Err(error) = run(quit_received, Started(started)) {
                // Only the waiting call is told; it is there until it hears.
                let _told = failed.send(Err(error));
            }
        })
        .map_err(|error| PipeWireError {
            cause: error.to_string(),
        })?;
    let stream = StreamThread {
        quit,
        thread: Some(thread),
    };
    match start.recv() {
        Ok(Ok(())) => Ok(stream),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(PipeWireError {
            cause: "its thread ended before it started".to_owned(),
        }),
    }
}

/// Tells [`on_thread`]'s caller that the thread's work started.
pub(super) struct Started(SyncSender<Result<(), PipeWireError>>);

impl Started {
    /// Tells it.
    pub(super) fn tell(self) {
        // Only the waiting call is told; it is there until it hears.
        let _told = self.0.send(Ok(()));
    }
}

/// Tells `stopped` why the connection to `PipeWire` was lost, for as long
/// as what it returns is kept.
fn tell_loss(core: &CoreRc, stopped: UnboundedSender<String>) -> Listener {
    core.add_listener_local()
        .error(move |id, _, _, message| {
            if id == PW_ID_CORE {
                // The connection is gone, and so is whoever listened.
                let _told = stopped.send(message.to_owned());
            }
        })
        .register()
}

/// Runs a stream of `kind` on this thread until `quit` is received;
/// `started` is called once it is connected.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached, or won't make the stream.
fn run_stream(
    kind: StreamKind,
    target: Option<String>,
    mut process: impl FnMut(&Stream) + 'static,
    stopped: UnboundedSender<String>,
    quit: Receiver<()>,
    started: Started,
) -> Result<(), PipeWireError> {
    load()?;
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let _core_listener = tell_loss(&core, stopped.clone());
    let mut props = properties! {
        *keys::MEDIA_TYPE => "Audio",
        *keys::MEDIA_CATEGORY => kind.category(),
        *keys::MEDIA_ROLE => "Communication",
        *keys::NODE_NAME => kind.name(),
        *keys::APP_NAME => "Loaf",
    };
    if let Some(target) = target {
        props.insert(*keys::TARGET_OBJECT, target);
    }
    let stream = StreamBox::new(&core, kind.name(), props)?;
    let _stream_listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, (), _, now| {
            if let StreamState::Error(message) = now {
                let _told = stopped.send(message);
            }
        })
        .process(move |stream, ()| process(stream))
        .register()?;
    let format = format_pod(kind)?;
    let mut params = [Pod::from_bytes(&format).ok_or_else(|| PipeWireError {
        cause: "the stream's format didn't serialize".to_owned(),
    })?];
    stream.connect(
        kind.direction(),
        None,
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    });
    started.tell();
    main_loop.run();
    Ok(())
}

/// Calls `changed` whenever an input or output is added or removed, or
/// another becomes the system's default, until what it returns is dropped.
/// Why `PipeWire` stopped telling goes to `stopped`.
///
/// # Errors
///
/// `PipeWire` can't be reached.
pub(super) fn watch_devices(
    changed: impl Fn() + Send + 'static,
    stopped: UnboundedSender<String>,
) -> Result<StreamThread, PipeWireError> {
    on_thread("loaf-devices", move |quit, started| {
        run_watch(changed, stopped, quit, started)
    })
}

/// Watches the devices on this thread as [`watch_devices`] says, until
/// `quit` is received.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached.
fn run_watch(
    changed: impl Fn() + 'static,
    stopped: UnboundedSender<String>,
    quit: Receiver<()>,
    started: Started,
) -> Result<(), PipeWireError> {
    load()?;
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let _core_listener = tell_loss(&core, stopped);
    let registry = core.get_registry_rc()?;
    // What `PipeWire` has when the watch starts isn't a change.
    let listed = Rc::new(Cell::new(false));
    let changed = Rc::new({
        let listed = Rc::clone(&listed);
        move || {
            if listed.get() {
                changed();
            }
        }
    });
    let seen = Rc::new(RefCell::new(Seen::default()));
    // As in `devices`: the listener drops first, while its proxy exists.
    let metadata = Rc::new(RefCell::new(None));
    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (changed, seen, metadata, registry) = (
                Rc::clone(&changed),
                Rc::clone(&seen),
                Rc::clone(&metadata),
                registry.downgrade(),
            );
            move |global| {
                if audio_node(global).is_some() {
                    seen.borrow_mut().added(global.id);
                    changed();
                    return;
                }
                if is_default_metadata(global)
                    && let Some(registry) = registry.upgrade()
                    && let Ok(bound) = registry.bind::<Metadata, _>(global)
                {
                    let changed = Rc::clone(&changed);
                    let listener = bound
                        .add_listener_local()
                        .property(move |_, key, _, _| {
                            if names_a_default(key) {
                                changed();
                            }
                            0_i32
                        })
                        .register();
                    *metadata.borrow_mut() = Some((listener, bound));
                }
            }
        })
        .global_remove({
            let changed = Rc::clone(&changed);
            move |id| {
                if seen.borrow_mut().removed(id) {
                    changed();
                }
            }
        })
        .register();
    // As in `devices`: the objects, then the metadata's answer.
    for _ in 0..2_u8 {
        round_trip(&main_loop, &core)?;
    }
    listed.set(true);
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.downgrade();
        move |()| {
            if let Some(main_loop) = main_loop.upgrade() {
                main_loop.quit();
            }
        }
    });
    started.tell();
    main_loop.run();
    Ok(())
}

/// The inputs' and outputs' nodes the device watch has seen, by id: the
/// registry gives only the id of an object that goes away.
#[derive(Default)]
struct Seen(HashSet<u32>);

impl Seen {
    /// The node `id` is an input or an output.
    fn added(&mut self, id: u32) {
        self.0.insert(id);
    }

    /// Whether the object `id` that went away was an input or an output.
    fn removed(&mut self, id: u32) -> bool {
        self.0.remove(&id)
    }
}

/// Whether the default metadata's entry `key` changing may make another
/// device the system's default; `None` clears every entry.
fn names_a_default(key: Option<&str>) -> bool {
    key.is_none_or(|key| key == default_key(AudioDirection::Input) || key == default_key(AudioDirection::Output))
}

/// The format a stream of `kind` is made in, as `PipeWire` takes it:
/// 32-bit floats at [`SAMPLE_RATE`], one channel captured and two played,
/// left and right. `PipeWire` converts from and to it.
///
/// # Errors
///
/// It didn't serialize.
fn format_pod(kind: StreamKind) -> Result<Vec<u8>, PipeWireError> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(SAMPLE_RATE);
    match kind {
        StreamKind::Capture => info.set_channels(1),
        StreamKind::Playback => {
            // A mono stream can end up linked to the left ear alone.
            info.set_channels(PLAYBACK_CHANNELS.into());
            let mut position = info.position();
            position[0] = SPA_AUDIO_CHANNEL_FL;
            position[1] = SPA_AUDIO_CHANNEL_FR;
            info.set_position(position);
        }
    }
    let object = Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(bytes, _)| bytes.into_inner())
        .map_err(|error| PipeWireError {
            cause: format!("the stream's format didn't serialize: {error:?}"),
        })
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{DeviceChoice, DeviceName};

    use super::*;

    #[test]
    #[expect(clippy::little_endian_bytes, reason = "the playback's format is F32LE")]
    fn each_sample_played_goes_to_both_ears_in_order() {
        let mut frames = [[0_u8; FRAME_BYTES]; 2];
        write_frames(&[0.5, -0.25], &mut frames);
        let ears = |frame: &[u8; FRAME_BYTES]| {
            let (left, right) = frame.split_at(SAMPLE_BYTES);
            (
                f32::from_le_bytes(left.try_into().unwrap()),
                f32::from_le_bytes(right.try_into().unwrap()),
            )
        };
        assert_eq!(ears(&frames[0]), (0.5, 0.5));
        assert_eq!(ears(&frames[1]), (-0.25, -0.25));
    }

    fn node(name: &str, description: &str, priority: i32) -> Node {
        Node {
            direction: AudioDirection::Input,
            name: name.to_owned(),
            description: description.to_owned(),
            priority,
        }
    }

    fn output(name: &str, description: &str, priority: i32) -> Node {
        Node {
            direction: AudioDirection::Output,
            ..node(name, description, priority)
        }
    }

    fn read_inputs_of(nodes: Vec<Node>, default: Option<&str>) -> Devices {
        read_devices(nodes, AudioDirection::Input, default)
    }

    #[test]
    fn outputs_are_listed_by_their_descriptions_with_the_default_named() {
        let outputs = read_devices(
            vec![
                output("alsa_output.headset", "Headset", 1000),
                output("alsa_output.speakers", "Speakers", 2000),
            ],
            AudioDirection::Output,
            Some("alsa_output.headset"),
        );
        assert_eq!(outputs.list().default_name(), Some("Headset"));
        assert_eq!(
            outputs.list().devices(),
            vec![DeviceName::from("Headset"), DeviceName::from("Speakers")]
        );
    }

    #[test]
    fn outputs_arent_inputs() {
        let inputs = read_inputs_of(
            vec![
                node("alsa_input.rode", "RØDE NT-USB", 0),
                output("alsa_output.headset", "Headset", 9),
            ],
            None,
        );
        assert_eq!(inputs.list().devices(), vec![DeviceName::from("RØDE NT-USB")]);
        assert_eq!(inputs.list().default_name(), Some("RØDE NT-USB"));
    }

    #[test]
    fn inputs_arent_outputs() {
        let outputs = read_devices(
            vec![
                node("alsa_input.rode", "RØDE NT-USB", 9),
                output("alsa_output.headset", "Headset", 0),
            ],
            AudioDirection::Output,
            Some("alsa_input.rode"),
        );
        assert_eq!(outputs.list().devices(), vec![DeviceName::from("Headset")]);
        assert_eq!(outputs.list().default_name(), Some("Headset"));
    }

    #[test]
    fn inputs_are_listed_by_their_descriptions_with_the_default_named() {
        let inputs = read_inputs_of(
            vec![
                node("alsa_input.rode", "RØDE NT-USB", 1000),
                node("alsa_input.builtin", "Built-in", 2000),
            ],
            Some("alsa_input.rode"),
        );
        assert_eq!(inputs.list().default_name(), Some("RØDE NT-USB"));
        assert_eq!(
            inputs.list().devices(),
            vec![DeviceName::from("RØDE NT-USB"), DeviceName::from("Built-in")]
        );
    }

    #[test]
    fn a_chosen_input_targets_its_node() {
        let inputs = read_inputs_of(vec![node("alsa_input.rode", "RØDE NT-USB", 0)], Some("alsa_input.rode"));
        let choice = DeviceChoice::Device(DeviceName::from("RØDE NT-USB"));
        let selected = inputs.list().select(&choice).expect("an input");
        assert_eq!(inputs.target(selected.index).as_deref(), Some("alsa_input.rode"));
    }

    #[test]
    fn the_default_follows_the_system_rather_than_one_node() {
        let inputs = read_inputs_of(vec![node("alsa_input.rode", "RØDE NT-USB", 0)], Some("alsa_input.rode"));
        let selected = inputs.list().select(&DeviceChoice::SystemDefault).expect("an input");
        assert_eq!(inputs.target(selected.index), None);
    }

    #[test]
    fn with_no_default_set_the_preferred_input_is_the_default() {
        let inputs = read_inputs_of(vec![node("a", "Low", 1), node("b", "High", 9)], None);
        assert_eq!(inputs.list().default_name(), Some("High"));
    }

    #[test]
    fn with_no_inputs_there_is_no_default() {
        let inputs = read_inputs_of(Vec::new(), Some("gone"));
        assert_eq!(inputs.list().default_name(), None);
        assert_eq!(inputs.list().select(&DeviceChoice::SystemDefault), None);
    }

    #[test]
    fn a_default_naming_a_node_that_isnt_there_falls_to_the_preferred() {
        let inputs = read_inputs_of(vec![node("a", "Only", 0)], Some("unplugged"));
        assert_eq!(inputs.list().default_name(), Some("Only"));
    }

    #[test]
    fn the_metadata_value_names_its_node() {
        assert_eq!(
            node_name_in(r#"{"name":"alsa_input.rode"}"#).as_deref(),
            Some("alsa_input.rode")
        );
        assert_eq!(node_name_in("not json"), None);
    }

    #[test]
    fn a_device_seen_then_removed_is_a_change_once() {
        let mut seen = Seen::default();
        seen.added(42);

        assert!(seen.removed(42));
        assert!(!seen.removed(42));
    }

    #[test]
    fn an_object_never_seen_as_a_device_going_away_is_no_change() {
        let mut seen = Seen::default();
        seen.added(42);

        assert!(!seen.removed(7));
    }

    #[test]
    fn only_the_default_devices_in_the_metadata_are_changes() {
        for (key, is_change) in [
            (Some("default.audio.source"), true),
            (Some("default.audio.sink"), true),
            (None, true),
            (Some("default.configured.audio.sink"), false),
            (Some("default.video.source"), false),
        ] {
            assert_eq!(names_a_default(key), is_change, "{key:?}");
        }
    }
}
