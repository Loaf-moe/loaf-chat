//! The microphone through `PipeWire`: the inputs it has, and capture from one
//! of them on a thread of its own.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};
use core::fmt::{self, Display, Formatter};
use std::io::Cursor;
use std::sync::mpsc::sync_channel;
use std::thread::{Builder, JoinHandle};

use livekit::webrtc::native::pipewire as webrtc_pipewire;
use pipewire::channel::{Receiver, Sender, channel};
use pipewire::context::ContextRc;
use pipewire::core::{CoreRc, PW_ID_CORE};
use pipewire::keys;
use pipewire::main_loop::MainLoopRc;
use pipewire::metadata::Metadata;
use pipewire::properties::properties;
use pipewire::registry::GlobalObject;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::utils::dict::DictRef;
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{StreamBox, StreamFlags, StreamState};
use pipewire::types::ObjectType;
use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;

use super::audio_pipeline::SAMPLE_RATE;
use super::devices::Listed;
use crate::messages;

/// The inputs `PipeWire` has, as the device list knows them, and the node a
/// capture targets for each entry of that list.
pub(super) struct Inputs {
    /// Their names, the system's default first.
    list: Listed,
    /// The node to capture from for each entry of `list`; `None` for the
    /// default's entry, so capture follows the default as it changes.
    targets: Vec<Option<String>>,
}

impl Inputs {
    /// Their names, the system's default first.
    pub(super) const fn list(&self) -> &Listed {
        &self.list
    }

    /// The node to capture from for the list's entry at `index`; `None`
    /// follows the system's default.
    pub(super) fn target(&self, index: usize) -> Option<String> {
        self.targets.get(index).cloned().flatten()
    }
}

/// An input node as the registry gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Node {
    /// What it is known by in `PipeWire`, and targeted by.
    name: String,
    /// What it is called for people.
    description: String,
    /// How much `PipeWire` prefers it when nothing is set as default.
    priority: i32,
}

/// Why `PipeWire` couldn't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PipeWireError {
    /// `PipeWire`'s own words.
    cause: String,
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
fn load() -> Result<(), PipeWireError> {
    if webrtc_pipewire::initialize() {
        Ok(())
    } else {
        Err(PipeWireError {
            cause: "libpipewire-0.3.so.0 couldn't be loaded".to_owned(),
        })
    }
}

/// The inputs `PipeWire` has now, asked of it once.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached.
pub(super) fn inputs() -> Result<Inputs, PipeWireError> {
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
                if let Some(node) = input_node(global) {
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
                            if key == Some("default.audio.source") {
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
    Ok(read_inputs(nodes, default.as_deref()))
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

/// The input node `global` is; `None` for any other object.
fn input_node(global: &GlobalObject<&DictRef>) -> Option<Node> {
    if global.type_ != ObjectType::Node {
        return None;
    }
    let props = global.props?;
    if props.get(*keys::MEDIA_CLASS) != Some("Audio/Source") {
        return None;
    }
    let name = props.get(*keys::NODE_NAME)?.to_owned();
    let description = props.get(*keys::NODE_DESCRIPTION).unwrap_or(&name).to_owned();
    let priority = props
        .get(*keys::PRIORITY_SESSION)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0_i32);
    Some(Node {
        name,
        description,
        priority,
    })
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

/// The inputs `nodes` make, `default` being the default's node name. With
/// no default set, `PipeWire` captures from the node it prefers most.
fn read_inputs(nodes: Vec<Node>, default: Option<&str>) -> Inputs {
    let default = default
        .and_then(|name| nodes.iter().find(|node| node.name == name))
        .or_else(|| nodes.iter().max_by_key(|node| node.priority))
        .map(|node| node.description.clone());
    let mut targets = vec![None];
    targets.extend(nodes.iter().map(|node| Some(node.name.clone())));
    let entries = default
        .into_iter()
        .chain(nodes.into_iter().map(|node| node.description));
    Inputs {
        list: Listed::read(entries),
        targets,
    }
}

/// Capture from an input, running until it is dropped.
pub(super) struct Capture {
    /// Tells the capture's thread to stop.
    quit: Sender<()>,
    /// The capture's thread.
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // A thread whose loop is gone has stopped already.
        let _gone = self.quit.send(());
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("the microphone's PipeWire thread panicked");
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
    samples: impl FnMut(&[f32]) + Send + 'static,
    stopped: UnboundedSender<String>,
) -> Result<Capture, PipeWireError> {
    let (quit, quit_received) = channel();
    let (started, start) = sync_channel(1);
    let thread = Builder::new()
        .name("loaf-microphone".to_owned())
        .spawn(move || {
            let running = run_capture(target, samples, stopped, quit_received, || {
                // Only the waiting call is told; it is there until it hears.
                let _told = started.send(Ok(()));
            });
            if let Err(error) = running {
                let _told = started.send(Err(error));
            }
        })
        .map_err(|error| PipeWireError {
            cause: error.to_string(),
        })?;
    let capture = Capture {
        quit,
        thread: Some(thread),
    };
    match start.recv() {
        Ok(Ok(())) => Ok(capture),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(PipeWireError {
            cause: "its thread ended before capturing".to_owned(),
        }),
    }
}

/// Runs a capture on this thread until `quit` is received; `started` is
/// called once it is connected.
///
/// # Errors
///
/// `PipeWire` can't be loaded or reached, or won't make the capture.
fn run_capture(
    target: Option<String>,
    mut samples: impl FnMut(&[f32]) + 'static,
    stopped: UnboundedSender<String>,
    quit: Receiver<()>,
    started: impl FnOnce(),
) -> Result<(), PipeWireError> {
    load()?;
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let _core_listener = core
        .add_listener_local()
        .error({
            let stopped = stopped.clone();
            move |id, _, _, message| {
                if id == PW_ID_CORE {
                    // The connection is gone, and so is whoever listened.
                    let _told = stopped.send(message.to_owned());
                }
            }
        })
        .register();
    let mut props = properties! {
        *keys::MEDIA_TYPE => "Audio",
        *keys::MEDIA_CATEGORY => "Capture",
        *keys::MEDIA_ROLE => "Communication",
        *keys::NODE_NAME => "loaf",
        *keys::APP_NAME => "Loaf",
    };
    if let Some(target) = target {
        props.insert(*keys::TARGET_OBJECT, target);
    }
    let stream = StreamBox::new(&core, "loaf-microphone", props)?;
    let _stream_listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, (), _, now| {
            if let StreamState::Error(message) = now {
                let _told = stopped.send(message);
            }
        })
        .process(move |stream, ()| {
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
        })
        .register()?;
    let format = format_pod()?;
    let mut params = [Pod::from_bytes(&format).ok_or_else(|| PipeWireError {
        cause: "the capture's format didn't serialize".to_owned(),
    })?];
    stream.connect(
        Direction::Input,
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
    started();
    main_loop.run();
    Ok(())
}

/// The format the microphone is captured in, as `PipeWire` takes it: 32-bit
/// floats, one channel, at [`SAMPLE_RATE`]. `PipeWire` converts to it.
///
/// # Errors
///
/// It didn't serialize.
fn format_pod() -> Result<Vec<u8>, PipeWireError> {
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::F32LE);
    info.set_rate(SAMPLE_RATE);
    info.set_channels(1);
    let object = Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(bytes, _)| bytes.into_inner())
        .map_err(|error| PipeWireError {
            cause: format!("the capture's format didn't serialize: {error:?}"),
        })
}

#[cfg(test)]
mod unit_tests {
    use loaf_core::calls::{DeviceChoice, DeviceName};

    use super::*;

    fn node(name: &str, description: &str, priority: i32) -> Node {
        Node {
            name: name.to_owned(),
            description: description.to_owned(),
            priority,
        }
    }

    #[test]
    fn inputs_are_listed_by_their_descriptions_with_the_default_named() {
        let inputs = read_inputs(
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
        let inputs = read_inputs(vec![node("alsa_input.rode", "RØDE NT-USB", 0)], Some("alsa_input.rode"));
        let choice = DeviceChoice::Device(DeviceName::from("RØDE NT-USB"));
        let selected = inputs.list().select(&choice).expect("an input");
        assert_eq!(inputs.target(selected.index).as_deref(), Some("alsa_input.rode"));
    }

    #[test]
    fn the_default_follows_the_system_rather_than_one_node() {
        let inputs = read_inputs(vec![node("alsa_input.rode", "RØDE NT-USB", 0)], Some("alsa_input.rode"));
        let selected = inputs.list().select(&DeviceChoice::SystemDefault).expect("an input");
        assert_eq!(inputs.target(selected.index), None);
    }

    #[test]
    fn with_no_default_set_the_preferred_input_is_the_default() {
        let inputs = read_inputs(vec![node("a", "Low", 1), node("b", "High", 9)], None);
        assert_eq!(inputs.list().default_name(), Some("High"));
    }

    #[test]
    fn with_no_inputs_there_is_no_default() {
        let inputs = read_inputs(Vec::new(), Some("gone"));
        assert_eq!(inputs.list().default_name(), None);
        assert_eq!(inputs.list().select(&DeviceChoice::SystemDefault), None);
    }

    #[test]
    fn a_default_naming_a_node_that_isnt_there_falls_to_the_preferred() {
        let inputs = read_inputs(vec![node("a", "Only", 0)], Some("unplugged"));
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
}
