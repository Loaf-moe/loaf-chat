//! `PipeWire`'s audio devices as its registry and its default metadata
//! give them, and what a choice of device resolves to among them.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use core::cell::RefCell;

use kodecs_pipewire::keys;
use kodecs_pipewire::metadata::{Metadata, MetadataListener};
use kodecs_pipewire::registry::{GlobalObject, Listener, RegistryRc};
use kodecs_pipewire::spa::utils::dict::DictRef;
use kodecs_pipewire::types::ObjectType;
use serde_json::Value;

use crate::audio::devices::Direction;
use crate::audio::{AudioDevices, DeviceChoice};

/// The default metadata's key for the default input's node.
const DEFAULT_SOURCE: &str = "default.audio.source";

/// The default metadata's key for the default output's node.
const DEFAULT_SINK: &str = "default.audio.sink";

/// An audio device's node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    /// Whether it is captured from or played on.
    pub direction: Direction,
    /// What `PipeWire` knows it by, and a stream targets it by.
    pub name: String,
    /// What people call it.
    pub description: String,
    /// How much `PipeWire` prefers it while no default is set.
    pub priority: i32,
}

impl Node {
    /// The audio device `global` is; `None` for any other object.
    fn of(global: &GlobalObject<&DictRef>) -> Option<Self> {
        if global.type_ != ObjectType::Node {
            return None;
        }
        let props = global.props?;
        let direction = match props.get(&keys::MEDIA_CLASS)? {
            "Audio/Source" => Direction::Input,
            "Audio/Sink" => Direction::Output,
            _ => return None,
        };
        let name = props.get(&keys::NODE_NAME)?.to_owned();
        let description = props.get(&keys::NODE_DESCRIPTION).unwrap_or(&name).to_owned();
        let priority = props
            .get(&keys::PRIORITY_SESSION)
            .and_then(|value| value.parse().ok())
            .unwrap_or(0_i32);
        Some(Self {
            direction,
            name,
            description,
            priority,
        })
    }
}

/// What a stream is opened on for a choice of device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    /// The device's name for people.
    pub description: String,
    /// The node to target; `None` for the system's default, which
    /// `PipeWire` then follows by itself.
    pub node: Option<String>,
}

/// The audio devices `PipeWire` has, and which it uses by default.
#[derive(Debug, Default)]
pub(super) struct Graph {
    /// The devices' nodes by the registry's id.
    nodes: BTreeMap<u32, Node>,
    /// The default input's node, when one is set.
    default_source: Option<String>,
    /// The default output's node, when one is set.
    default_sink: Option<String>,
}

impl Graph {
    /// The devices of `direction`.
    fn devices_of(&self, direction: Direction) -> impl Iterator<Item = &Node> {
        self.nodes.values().filter(move |node| node.direction == direction)
    }

    /// The device `PipeWire` uses by default for `direction`: the one its
    /// metadata names, or the one it prefers most while none is named or
    /// the named one isn't there.
    fn default_of(&self, direction: Direction) -> Option<&Node> {
        let named = match direction {
            Direction::Input => self.default_source.as_deref(),
            Direction::Output => self.default_sink.as_deref(),
        };
        named
            .and_then(|name| self.devices_of(direction).find(|node| node.name == name))
            .or_else(|| self.devices_of(direction).max_by_key(|node| node.priority))
    }

    /// The machine's devices by the names people know them by.
    pub(super) fn devices(&self) -> AudioDevices {
        let described = |direction| {
            self.devices_of(direction)
                .map(|node| node.description.clone())
                .collect()
        };
        let default = |direction| self.default_of(direction).map(|node| node.description.clone());
        AudioDevices {
            inputs: described(Direction::Input),
            default_input: default(Direction::Input),
            outputs: described(Direction::Output),
            default_output: default(Direction::Output),
        }
    }

    /// What a stream of `direction` is opened on for `choice`: the named
    /// device when the machine has it, the system's default otherwise.
    /// `None` when the machine has no device of `direction`.
    pub(super) fn target(&self, choice: &DeviceChoice, direction: Direction) -> Option<Target> {
        let chosen = match choice {
            DeviceChoice::SystemDefault => None,
            DeviceChoice::Named(name) => self.devices_of(direction).find(|node| node.description == *name),
        };
        if let Some(node) = chosen {
            return Some(Target {
                description: node.description.clone(),
                node: Some(node.name.clone()),
            });
        }
        self.default_of(direction).map(|node| Target {
            description: node.description.clone(),
            node: None,
        })
    }

    /// Takes in the default metadata's entry `key` being `value` now;
    /// `None` for `key` clears every entry. Returns whether a default
    /// device may be another now.
    fn set_default(&mut self, key: Option<&str>, value: Option<&str>) -> bool {
        let node = value.and_then(node_named_in);
        match key {
            Some(DEFAULT_SOURCE) => self.default_source = node,
            Some(DEFAULT_SINK) => self.default_sink = node,
            Some(_) => return false,
            None => {
                self.default_source = None;
                self.default_sink = None;
            }
        }
        true
    }
}

/// The node named in a default device's metadata value, `{"name": "…"}`.
fn node_named_in(value: &str) -> Option<String> {
    let value: Value = serde_json::from_str(value).ok()?;
    Some(value.get("name")?.as_str()?.to_owned())
}

/// Whether `global` is the metadata that names the default devices.
fn is_default_metadata(global: &GlobalObject<&DictRef>) -> bool {
    global.type_ == ObjectType::Metadata && global.props.and_then(|props| props.get("metadata.name")) == Some("default")
}

/// The default metadata and what hears its entries.
type BoundMetadata = Rc<RefCell<Option<(MetadataListener, Metadata)>>>;

/// Keeps a [`Graph`] as `PipeWire` has it, until dropped.
pub(super) struct Tracking {
    /// Hears of objects that come and go.
    _registry: Listener,
    /// The default metadata, once the registry showed it.
    _metadata: BoundMetadata,
}

impl Tracking {
    /// Keeps `graph` as `registry` shows the devices, calling `changed`
    /// after each change to it, on the registry's loop.
    pub(super) fn start(registry: &RegistryRc, graph: &Rc<RefCell<Graph>>, changed: impl Fn() + 'static) -> Self {
        let changed = Rc::new(changed);
        let metadata: BoundMetadata = Rc::default();
        let listener = registry
            .add_listener_local()
            .global({
                let (graph, changed, metadata, registry) = (
                    Rc::clone(graph),
                    Rc::clone(&changed),
                    Rc::clone(&metadata),
                    registry.downgrade(),
                );
                move |global| {
                    if let Some(node) = Node::of(global) {
                        graph.borrow_mut().nodes.insert(global.id, node);
                        changed();
                        return;
                    }
                    if is_default_metadata(global)
                        && let Some(registry) = registry.upgrade()
                        && let Ok(bound) = registry.bind::<Metadata, _>(global)
                    {
                        let (graph, changed) = (Rc::clone(&graph), Rc::clone(&changed));
                        let heard = bound
                            .add_listener_local()
                            .property(move |_, key, _, value| {
                                let is_changed = graph.borrow_mut().set_default(key, value);
                                if is_changed {
                                    changed();
                                }
                                0_i32
                            })
                            .register();
                        *metadata.borrow_mut() = Some((heard, bound));
                    }
                }
            })
            .global_remove({
                let graph = Rc::clone(graph);
                move |id| {
                    let removed = graph.borrow_mut().nodes.remove(&id);
                    if removed.is_some() {
                        changed();
                    }
                }
            })
            .register();
        Self {
            _registry: listener,
            _metadata: metadata,
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use alloc::borrow::ToOwned as _;
    use alloc::vec;

    use super::*;

    /// A device's node.
    fn node(direction: Direction, name: &str, description: &str, priority: i32) -> Node {
        Node {
            direction,
            name: name.to_owned(),
            description: description.to_owned(),
            priority,
        }
    }

    /// A machine with speakers and a headset, which plays and captures.
    fn graph() -> Graph {
        let mut graph = Graph::default();
        graph
            .nodes
            .insert(40, node(Direction::Output, "alsa_output.pci", "Speakers", 1000));
        graph
            .nodes
            .insert(41, node(Direction::Output, "bluez_output.headset", "Headset", 900));
        graph
            .nodes
            .insert(42, node(Direction::Input, "bluez_input.headset", "Headset", 900));
        graph
    }

    #[test]
    fn devices_are_listed_by_direction_with_the_named_default() {
        let mut graph = graph();
        graph.set_default(Some(DEFAULT_SINK), Some(r#"{"name":"bluez_output.headset"}"#));

        let devices = graph.devices();

        assert_eq!(devices.outputs, vec!["Speakers".to_owned(), "Headset".to_owned()]);
        assert_eq!(devices.default_output.as_deref(), Some("Headset"));
        assert_eq!(devices.inputs, vec!["Headset".to_owned()]);
        assert_eq!(devices.default_input.as_deref(), Some("Headset"));
    }

    #[test]
    fn with_no_default_named_the_preferred_device_is_the_default() {
        assert_eq!(graph().devices().default_output.as_deref(), Some("Speakers"));
    }

    #[test]
    fn a_default_naming_a_node_that_isnt_there_falls_to_the_preferred() {
        let mut graph = graph();
        graph.set_default(Some(DEFAULT_SINK), Some(r#"{"name":"gone"}"#));

        assert_eq!(graph.devices().default_output.as_deref(), Some("Speakers"));
    }

    #[test]
    fn a_named_choice_targets_its_node_and_the_default_targets_none() {
        let graph = graph();

        let named = graph
            .target(&DeviceChoice::Named("Headset".to_owned()), Direction::Output)
            .unwrap();
        let default = graph.target(&DeviceChoice::SystemDefault, Direction::Output).unwrap();

        assert_eq!(named.node.as_deref(), Some("bluez_output.headset"));
        assert_eq!((default.description.as_str(), default.node), ("Speakers", None));
    }

    #[test]
    fn a_named_choice_the_machine_doesnt_have_opens_on_the_default() {
        let target = graph()
            .target(&DeviceChoice::Named("Yeti".to_owned()), Direction::Input)
            .unwrap();

        assert_eq!((target.description.as_str(), target.node), ("Headset", None));
    }

    #[test]
    fn a_machine_with_no_device_of_a_direction_has_no_target() {
        let mut graph = graph();
        graph.nodes.remove(&42);

        assert_eq!(graph.target(&DeviceChoice::SystemDefault, Direction::Input), None);
    }

    #[test]
    fn only_the_default_devices_entries_are_changes() {
        let mut graph = graph();

        assert!(!graph.set_default(Some("default.configured.audio.sink"), Some("{}")));
        assert!(graph.set_default(Some(DEFAULT_SOURCE), None));
        assert!(graph.set_default(None, None));
    }
}
