//! The camera nodes `PipeWire` shows on a connection.

use alloc::rc::Rc;
use core::cell::RefCell;

use kodecs_pipewire::core::PW_ID_CORE;
use kodecs_pipewire::keys;
use kodecs_pipewire::main_loop::MainLoopRc;
use kodecs_pipewire::types::ObjectType;
use loaf_core::calls::{Camera, CameraChoice, CameraError, CameraId, Cameras};

use crate::platform::pipewire_video::{PipeWireError, Remote, not_connected};

/// The role `PipeWire` gives a node that is a camera.
const CAMERA_ROLE: &str = "Camera";

/// A node as the registry announces it: its id and its properties.
type Global = (u32, Vec<(String, String)>);

/// A camera's node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    /// The node's id on the connection it was read from.
    pub id: u32,
    /// What the camera is known by from one connection to the next: the
    /// node's name, which `PipeWire` keeps apart for two cameras of one
    /// description.
    pub camera: CameraId,
    /// The camera's name, for people.
    pub name: String,
}

/// The camera nodes on a connection, in the order `PipeWire` announced
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Nodes(Vec<Node>);

impl Nodes {
    /// The camera nodes at `remote` as they are now: what the registry
    /// announces until it has answered a round trip.
    ///
    /// # Errors
    ///
    /// [`PipeWireError::NotLoaded`] when the `PipeWire` library didn't load,
    /// [`PipeWireError::NotConnected`] when the connection wasn't made, and
    /// [`PipeWireError::Stream`] when it failed before the registry
    /// answered.
    pub(super) fn read(remote: &Remote) -> Result<Self, PipeWireError> {
        kodecs_pipewire::load().map_err(|error| PipeWireError::NotLoaded(error.to_string()))?;
        let main_loop = MainLoopRc::new(None).map_err(|error| not_connected(&error))?;
        let core = remote.try_clone()?.connect(&main_loop)?;
        let registry = core.get_registry_rc().map_err(|error| not_connected(&error))?;
        let globals = Rc::new(RefCell::new(Vec::<Global>::new()));
        let failure = Rc::new(RefCell::new(None));
        let _announced = registry
            .add_listener_local()
            .global({
                let globals = Rc::clone(&globals);
                move |global| {
                    if let (ObjectType::Node, Some(properties)) = (&global.type_, global.props) {
                        let properties = properties.iter().map(|(key, value)| (key.to_owned(), value.to_owned()));
                        globals.borrow_mut().push((global.id, properties.collect()));
                    }
                }
            })
            .register();
        let answered = core.sync(0).map_err(|error| not_connected(&error))?;
        let _answers = core
            .add_listener_local()
            .done({
                let main_loop = main_loop.clone();
                move |object, sequence| {
                    if object == PW_ID_CORE && sequence == answered {
                        main_loop.quit();
                    }
                }
            })
            .error({
                let (main_loop, failure) = (main_loop.clone(), Rc::clone(&failure));
                move |object, _sequence, _code, message| {
                    if object == PW_ID_CORE {
                        *failure.borrow_mut() = Some(PipeWireError::Stream(message.to_owned()));
                        main_loop.quit();
                    }
                }
            })
            .register();
        main_loop.run();
        match failure.take() {
            Some(error) => Err(error),
            None => Ok(Self::of(globals.take())),
        }
    }

    /// The cameras among `globals`: the nodes whose role is a camera's,
    /// each once, named by its description, or its nick or name when it
    /// has none, and known by its name, or by what it is named when it has
    /// none.
    fn of(globals: impl IntoIterator<Item = Global>) -> Self {
        let mut nodes = Vec::<Node>::new();
        for (id, properties) in globals {
            let property = |key: &str| {
                let found = properties.iter().find(|(name, _)| name == key);
                found.map(|(_, value)| value.as_str())
            };
            let node_name = property(&keys::NODE_NAME);
            let name = property(&keys::NODE_DESCRIPTION)
                .or_else(|| property(&keys::NODE_NICK))
                .or(node_name);
            let is_new = nodes.iter().all(|node| node.id != id);
            if let (Some(CAMERA_ROLE), Some(name), true) = (property(&keys::MEDIA_ROLE), name, is_new) {
                nodes.push(Node {
                    id,
                    camera: CameraId::from(node_name.unwrap_or(name)),
                    name: name.to_owned(),
                });
            }
        }
        Self(nodes)
    }

    /// The nodes as the core lists them; the first is the default, since
    /// `PipeWire` names none here.
    pub(super) fn listed(&self) -> Cameras {
        Cameras::new(
            self.0
                .iter()
                .map(|node| Camera::new(node.camera.clone(), node.name.as_str()))
                .collect(),
            self.0.first().map(|node| node.camera.clone()),
        )
    }

    /// The node `choice` is captured from: the chosen camera's when it is
    /// here, the first otherwise.
    ///
    /// # Errors
    ///
    /// [`CameraError::NoCamera`] when there is no camera node.
    pub(super) fn chosen(&self, choice: &CameraChoice) -> Result<&Node, CameraError> {
        self.listed()
            .chosen_index(choice)
            .and_then(|index| self.0.get(index))
            .ok_or(CameraError::NoCamera)
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    /// A node's announcement: its id and its properties.
    fn global(id: u32, properties: &[(&str, &str)]) -> (u32, Vec<(String, String)>) {
        let properties = properties
            .iter()
            .map(|&(key, value)| (key.to_owned(), value.to_owned()));
        (id, properties.collect())
    }

    /// A camera node's announcement, called `name` and described as
    /// `description`.
    fn camera(id: u32, name: &str, description: &str) -> (u32, Vec<(String, String)>) {
        global(
            id,
            &[
                ("media.role", "Camera"),
                ("node.name", name),
                ("node.description", description),
            ],
        )
    }

    /// The ids and names of `nodes`.
    fn named(nodes: &Nodes) -> Vec<(u32, &str)> {
        nodes.0.iter().map(|node| (node.id, node.name.as_str())).collect()
    }

    /// The id of the node `nodes` captures the camera called `name` from.
    fn chosen(nodes: &Nodes, name: &str) -> Result<u32, CameraError> {
        nodes
            .chosen(&CameraChoice::Camera(CameraId::from(name)))
            .map(|node| node.id)
    }

    #[test]
    fn only_camera_nodes_are_listed() {
        let nodes = Nodes::of([
            global(
                40,
                &[("media.class", "Audio/Source"), ("node.description", "Microphone")],
            ),
            camera(41, "v4l2_input.pci-1", "Integrated Camera"),
            global(42, &[("media.role", "Screen"), ("node.description", "A window")]),
        ]);

        assert_eq!(named(&nodes), [(41, "Integrated Camera")]);
    }

    #[test]
    fn a_camera_is_named_by_its_description_then_nick_then_name() {
        let nodes = Nodes::of([
            camera(1, "v4l2_input.pci-0000", "HD Pro Webcam C920"),
            global(
                2,
                &[
                    ("media.role", "Camera"),
                    ("node.name", "v4l2_input.usb-1"),
                    ("node.nick", "C920"),
                ],
            ),
            global(3, &[("media.role", "Camera"), ("node.name", "v4l2_input.usb-2")]),
        ]);

        assert_eq!(
            named(&nodes),
            [(1, "HD Pro Webcam C920"), (2, "C920"), (3, "v4l2_input.usb-2")]
        );
    }

    #[test]
    fn a_node_seen_twice_is_one_camera() {
        let nodes = Nodes::of([
            camera(7, "v4l2_input.usb-1", "HD Webcam"),
            camera(7, "v4l2_input.usb-1", "HD Webcam"),
        ]);

        assert_eq!(named(&nodes), [(7, "HD Webcam")]);
    }

    #[test]
    fn a_camera_is_known_by_its_node_name_and_the_first_is_the_default() {
        let nodes = Nodes::of([
            camera(1, "v4l2_input.pci-1", "Integrated Camera"),
            camera(2, "v4l2_input.usb-1", "HD Webcam"),
        ]);

        assert_eq!(
            nodes.listed(),
            Cameras::new(
                vec![
                    Camera::new("v4l2_input.pci-1", "Integrated Camera"),
                    Camera::new("v4l2_input.usb-1", "HD Webcam"),
                ],
                Some(CameraId::from("v4l2_input.pci-1")),
            )
        );
        assert_eq!(nodes.chosen(&CameraChoice::SystemDefault).map(|node| node.id), Ok(1));
        assert_eq!(chosen(&nodes, "v4l2_input.usb-1"), Ok(2));
    }

    #[test]
    fn two_cameras_of_one_description_are_told_apart() {
        let nodes = Nodes::of([
            camera(1, "v4l2_input.usb-1", "HD Webcam"),
            camera(2, "v4l2_input.usb-2", "HD Webcam"),
        ]);

        assert_eq!(chosen(&nodes, "v4l2_input.usb-1"), Ok(1));
        assert_eq!(chosen(&nodes, "v4l2_input.usb-2"), Ok(2));
    }

    #[test]
    fn a_camera_whose_node_has_no_name_is_known_by_its_description() {
        let nodes = Nodes::of([global(
            5,
            &[("media.role", "Camera"), ("node.description", "HD Webcam")],
        )]);

        assert_eq!(chosen(&nodes, "HD Webcam"), Ok(5));
        assert_eq!(nodes.listed().listed(), [Camera::new("HD Webcam", "HD Webcam")]);
    }

    #[test]
    fn a_chosen_camera_that_is_gone_falls_to_the_first() {
        let nodes = Nodes::of([camera(1, "v4l2_input.pci-1", "Integrated Camera")]);

        assert_eq!(chosen(&nodes, "v4l2_input.usb-1"), Ok(1));
    }

    #[test]
    fn no_nodes_is_no_camera() {
        let nodes = Nodes::of([]);

        assert_eq!(nodes.listed(), Cameras::default());
        assert_eq!(
            nodes.chosen(&CameraChoice::SystemDefault).map(|node| node.id),
            Err(CameraError::NoCamera)
        );
    }
}
