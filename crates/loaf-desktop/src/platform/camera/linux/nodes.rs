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

/// Whether a node with `properties` is a camera.
fn is_camera(properties: &[(String, String)]) -> bool {
    let role = properties.iter().find(|(key, _)| *key == *keys::MEDIA_ROLE);
    role.is_some_and(|(_, role)| role == CAMERA_ROLE)
}

/// What a read of a connection's nodes waits for next.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Awaited {
    /// A camera's announcement.
    Camera,
    /// The answer to a round trip: everything the core had to announce
    /// when it was asked has been by then.
    #[default]
    Answer,
}

/// What a read does after a node's announcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterAnnouncement {
    /// Goes on listening.
    GoOn,
    /// Asks the core for a round trip: the first camera is here, and the
    /// ones shown with it are by the answer.
    AskRoundTrip,
}

/// The nodes a connection has announced so far, and what the read waits
/// for.
#[derive(Debug, Default)]
struct Listing {
    /// The nodes, as announced.
    globals: Vec<Global>,
    /// What comes next.
    awaited: Awaited,
}

impl Listing {
    /// A read of `remote` that has heard nothing yet. The session's own
    /// `PipeWire` has announced its cameras by its first answer; a
    /// connection a portal handed over is shown them later, so a camera is
    /// waited for.
    fn on(remote: &Remote) -> Self {
        let awaited = match *remote {
            Remote::Session => Awaited::Answer,
            Remote::Handed(_) => Awaited::Camera,
        };
        Self {
            globals: Vec::new(),
            awaited,
        }
    }

    /// Takes a node's announcement. The first camera a read was waiting
    /// for has it ask for a round trip.
    fn announce(&mut self, global: Global) -> AfterAnnouncement {
        let shows_awaited_camera = self.awaited == Awaited::Camera && is_camera(&global.1);
        self.globals.push(global);
        if shows_awaited_camera {
            self.awaited = Awaited::Answer;
            AfterAnnouncement::AskRoundTrip
        } else {
            AfterAnnouncement::GoOn
        }
    }
}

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
    /// The camera nodes at `remote`. The session's own `PipeWire` announces
    /// them all before it answers a round trip. A connection a portal
    /// handed over is shown its cameras a moment after it opens, when the
    /// session manager lets it see them, so there the read lasts until a
    /// camera is announced: it is for a machine the portal says has one.
    ///
    /// # Errors
    ///
    /// [`PipeWireError::NotLoaded`] when the `PipeWire` library didn't load,
    /// [`PipeWireError::NotConnected`] when the connection wasn't made, and
    /// [`PipeWireError::Stream`] when it failed before the cameras were
    /// announced.
    pub(super) fn read(remote: &Remote) -> Result<Self, PipeWireError> {
        kodecs_pipewire::load().map_err(|error| PipeWireError::NotLoaded(error.to_string()))?;
        let main_loop = MainLoopRc::new(None).map_err(|error| not_connected(&error))?;
        let core = remote.try_clone()?.connect(&main_loop)?;
        let registry = core.get_registry_rc().map_err(|error| not_connected(&error))?;
        let listing = Rc::new(RefCell::new(Listing::on(remote)));
        let answer = Rc::new(RefCell::new(None));
        let failure = Rc::new(RefCell::new(None));
        // Asks the core for a round trip; its answer ends the read.
        let ask_round_trip = {
            let (core, main_loop) = (core.clone(), main_loop.clone());
            let (answer, failure) = (Rc::clone(&answer), Rc::clone(&failure));
            move || match core.sync(0) {
                Ok(sequence) => *answer.borrow_mut() = Some(sequence),
                Err(error) => {
                    *failure.borrow_mut() = Some(not_connected(&error));
                    main_loop.quit();
                }
            }
        };
        let _announced = registry
            .add_listener_local()
            .global({
                let (listing, ask_round_trip) = (Rc::clone(&listing), ask_round_trip.clone());
                move |global| {
                    if let (ObjectType::Node, Some(properties)) = (&global.type_, global.props) {
                        let properties = properties.iter().map(|(key, value)| (key.to_owned(), value.to_owned()));
                        let announced = (global.id, properties.collect());
                        if listing.borrow_mut().announce(announced) == AfterAnnouncement::AskRoundTrip {
                            ask_round_trip();
                        }
                    }
                }
            })
            .register();
        let _answers = core
            .add_listener_local()
            .done({
                let (main_loop, answer) = (main_loop.clone(), Rc::clone(&answer));
                move |object, sequence| {
                    if object == PW_ID_CORE && answer.borrow().as_ref() == Some(&sequence) {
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
        if listing.borrow().awaited == Awaited::Answer {
            ask_round_trip();
        }
        main_loop.run();
        match failure.take() {
            Some(error) => Err(error),
            None => Ok(Self::of(listing.take().globals)),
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
            if let (true, Some(name), true) = (is_camera(&properties), name, is_new) {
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
    use std::io;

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

    /// A connection a portal handed over: one end of a pipe stands in.
    fn handed() -> Remote {
        let (end, _other) = io::pipe().unwrap();
        Remote::Handed(end.into())
    }

    #[test]
    fn the_sessions_own_pipewire_is_read_until_its_first_answer() {
        let mut listing = Listing::on(&Remote::Session);

        assert_eq!(listing.awaited, Awaited::Answer);
        assert_eq!(
            listing.announce(camera(1, "v4l2_input.usb-1", "HD Webcam")),
            AfterAnnouncement::GoOn
        );
    }

    #[test]
    fn a_portals_connection_is_read_until_a_camera_is_announced() {
        let mut listing = Listing::on(&handed());

        assert_eq!(listing.awaited, Awaited::Camera);
        let microphone = global(40, &[("media.class", "Audio/Source")]);
        assert_eq!(listing.announce(microphone), AfterAnnouncement::GoOn);
        assert_eq!(listing.awaited, Awaited::Camera);
        assert_eq!(
            listing.announce(camera(73, "v4l2_input.usb-1", "HD Webcam")),
            AfterAnnouncement::AskRoundTrip
        );
        assert_eq!(listing.awaited, Awaited::Answer);
    }

    #[test]
    fn a_second_camera_on_a_portals_connection_asks_no_second_round_trip() {
        let mut listing = Listing::on(&handed());
        let _first = listing.announce(camera(73, "v4l2_input.usb-1", "HD Webcam"));

        assert_eq!(
            listing.announce(camera(74, "v4l2_input.usb-2", "HD Webcam")),
            AfterAnnouncement::GoOn
        );
        assert_eq!(
            named(&Nodes::of(listing.globals)),
            [(73, "HD Webcam"), (74, "HD Webcam")]
        );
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
