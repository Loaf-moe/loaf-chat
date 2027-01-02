//! The machine's audio devices from `PipeWire`, and a watch on them.

use alloc::rc::Rc;
use core::cell::{Cell, RefCell};

use super::connection::{Connection, LoopThread};
use super::graph::{Graph, Tracking};
use crate::audio::{AudioDevices, AudioError, AudioOperation};

/// Has `connection` answer until `graph` holds the devices and their
/// defaults: one round trip lists the objects, a second has the default
/// metadata answer.
pub(super) fn read_graph(connection: &Connection) -> Result<(), AudioError> {
    connection.round_trip()?;
    connection.round_trip()
}

/// The machine's audio devices, asked of `PipeWire` once.
///
/// # Errors
///
/// [`AudioError::NoPipeWire`] when `PipeWire` can't be loaded or reached.
pub fn list_devices() -> Result<AudioDevices, AudioError> {
    let connection = Connection::open()?;
    let graph = Rc::new(RefCell::new(Graph::default()));
    let _tracking = Tracking::start(&connection.registry, &graph, || {});
    read_graph(&connection)?;
    let devices = graph.borrow().devices();
    Ok(devices)
}

/// Tells of each change to the machine's audio devices or to which of
/// them is a default, until dropped.
pub struct DeviceWatch {
    /// The thread that hears `PipeWire`.
    _thread: LoopThread<()>,
}

impl DeviceWatch {
    /// Calls `changed`, on a thread of this crate's, each time a device
    /// comes or goes or another becomes a default.
    ///
    /// # Errors
    ///
    /// [`AudioError::NoPipeWire`] when `PipeWire` can't be loaded or
    /// reached, or the watch's thread doesn't start.
    pub fn start(changed: impl Fn() + Send + Sync + 'static) -> Result<Self, AudioError> {
        let thread = LoopThread::start(
            "loaf-devices",
            AudioOperation::WatchDevices,
            move |connection| {
                let graph = Rc::new(RefCell::new(Graph::default()));
                // What the machine has when the watch starts is no change.
                let is_listed = Rc::new(Cell::new(false));
                let tracking = Tracking::start(&connection.registry, &graph, {
                    let is_listed = Rc::clone(&is_listed);
                    move || {
                        if is_listed.get() {
                            changed();
                        }
                    }
                });
                read_graph(connection)?;
                is_listed.set(true);
                Ok(tracking)
            },
            |_tracking, ()| {},
        )?;
        Ok(Self { _thread: thread })
    }
}
