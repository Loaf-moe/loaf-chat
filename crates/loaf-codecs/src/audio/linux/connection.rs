//! A connection to `PipeWire`, and a thread that runs one.

use alloc::borrow::ToOwned as _;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString as _};
use core::cell::{Cell, RefCell};
use core::error::Error as _;
use std::sync::mpsc::sync_channel;
use std::thread::{Builder, JoinHandle};

use kodecs_pipewire::channel::{Sender, channel};
use kodecs_pipewire::context::ContextRc;
use kodecs_pipewire::core::{CoreRc, PW_ID_CORE};
use kodecs_pipewire::main_loop::MainLoopRc;
use kodecs_pipewire::registry::RegistryRc;

use crate::audio::{AudioError, AudioOperation};

/// `error` in `PipeWire`'s words, with what caused it.
pub(super) fn words(error: &kodecs_pipewire::Error) -> String {
    error
        .source()
        .map_or_else(|| error.to_string(), |cause| format!("{error}: {cause}"))
}

/// `PipeWire` refusing `operation`, in its own `text`.
pub(super) const fn refused(operation: AudioOperation, text: String) -> AudioError {
    AudioError::Refused {
        operation,
        code: None,
        text,
    }
}

/// The error `PipeWire` reports on its core when the connection to its
/// daemon broke: `EPIPE`.
const BROKEN_PIPE: i32 = 32;

/// Whether an error with the result `res` on the object `id` is the
/// connection to `PipeWire` being lost. Any other error on the core is
/// one request that failed.
pub(super) const fn is_connection_lost(id: u32, res: i32) -> bool {
    id == PW_ID_CORE && res == BROKEN_PIPE.wrapping_neg()
}

/// A connection to `PipeWire` on the thread that made it.
pub(super) struct Connection {
    /// The loop its callbacks run on.
    pub main_loop: MainLoopRc,
    /// The connection.
    pub core: CoreRc,
    /// The objects `PipeWire` has.
    pub registry: RegistryRc,
}

impl Connection {
    /// Loads `PipeWire`'s library and connects to its daemon.
    ///
    /// # Errors
    ///
    /// [`AudioError::NoPipeWire`] when the library doesn't load or no
    /// daemon answers.
    pub(super) fn open() -> Result<Self, AudioError> {
        let none = |error: kodecs_pipewire::Error| AudioError::NoPipeWire { text: words(&error) };
        kodecs_pipewire::load().map_err(|error| none(kodecs_pipewire::Error::Load(error)))?;
        let main_loop = MainLoopRc::new(None).map_err(none)?;
        let context = ContextRc::new(&main_loop, None).map_err(none)?;
        let core = context.connect_rc(None).map_err(none)?;
        let registry = core.get_registry_rc().map_err(none)?;
        Ok(Self {
            main_loop,
            core,
            registry,
        })
    }

    /// Runs the loop until `PipeWire` has answered everything asked of it
    /// so far.
    ///
    /// # Errors
    ///
    /// [`AudioError::NoPipeWire`] when the connection is lost meanwhile.
    pub(super) fn round_trip(&self) -> Result<(), AudioError> {
        let done = Rc::new(Cell::new(false));
        let lost = Rc::new(RefCell::new(None));
        let pending = self
            .core
            .sync(0)
            .map_err(|error| AudioError::NoPipeWire { text: words(&error) })?;
        let _listener = self
            .core
            .add_listener_local()
            .done({
                let (done, main_loop) = (Rc::clone(&done), self.main_loop.clone());
                move |id, seq| {
                    if id == PW_ID_CORE && seq == pending {
                        done.set(true);
                        main_loop.quit();
                    }
                }
            })
            .error({
                let (lost, main_loop) = (Rc::clone(&lost), self.main_loop.clone());
                move |id, _, res, message| {
                    if is_connection_lost(id, res) {
                        *lost.borrow_mut() = Some(message.to_owned());
                        main_loop.quit();
                    }
                }
            })
            .register();
        while !done.get() {
            if let Some(text) = lost.borrow_mut().take() {
                return Err(AudioError::NoPipeWire { text });
            }
            self.main_loop.run();
        }
        Ok(())
    }
}

/// A thread that runs a connection to `PipeWire` and takes messages on
/// it, until dropped.
pub(super) struct LoopThread<Message: Send + 'static> {
    /// Messages for the thread; `None` tells it to end.
    messages: Sender<Option<Message>>,
    /// The thread; `None` once it was joined.
    thread: Option<JoinHandle<()>>,
}

impl<Message: Send + 'static> LoopThread<Message> {
    /// Starts a thread named `name` that connects to `PipeWire`, makes
    /// what it keeps with `set_up`, and then gives `take` each message
    /// sent to it. Returns once `set_up` has.
    ///
    /// # Errors
    ///
    /// The thread doesn't start (`operation` is what was refused then),
    /// `PipeWire` can't be reached, or `set_up` fails.
    pub(super) fn start<Kept>(
        name: &'static str,
        operation: AudioOperation,
        set_up: impl FnOnce(&Connection) -> Result<Kept, AudioError> + Send + 'static,
        take: fn(&Kept, Message),
    ) -> Result<Self, AudioError>
    where
        Kept: 'static,
    {
        let thread_refused = |text: String| refused(operation, text);
        kodecs_pipewire::load().map_err(|error| AudioError::NoPipeWire {
            text: words(&kodecs_pipewire::Error::Load(error)),
        })?;
        let (messages, received) = channel().map_err(|error| refused(operation, words(&error)))?;
        let (say_started, started) = sync_channel(1);
        let thread = Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let made = Connection::open().and_then(|connection| Ok((set_up(&connection)?, connection)));
                let (kept, connection) = match made {
                    Ok(made) => made,
                    Err(error) => {
                        // Whoever started this waits for the answer.
                        let _told = say_started.send(Err(error));
                        return;
                    }
                };
                let _told = say_started.send(Ok(()));
                let main_loop = connection.main_loop.clone();
                let _attached = received.attach(connection.main_loop.loop_(), move |message| match message {
                    Some(message) => take(&kept, message),
                    None => main_loop.quit(),
                });
                connection.main_loop.run();
            })
            .map_err(|error| thread_refused(format!("the {name} thread didn't start: {error}")))?;
        let running = Self {
            messages,
            thread: Some(thread),
        };
        match started.recv() {
            Ok(Ok(())) => Ok(running),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(thread_refused(format!("the {name} thread ended before it started"))),
        }
    }

    /// Gives `message` to the thread. Returns whether it is still there
    /// to take it.
    pub(super) fn send(&self, message: Message) -> bool {
        self.messages.send(Some(message)).is_ok()
    }
}

impl<Message: Send + 'static> Drop for LoopThread<Message> {
    fn drop(&mut self) {
        // A thread that ended takes no more.
        let _already_ended = self.messages.send(None);
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has ended all the same.
            drop(thread.join());
        }
    }
}
