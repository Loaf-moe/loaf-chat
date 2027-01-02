//! Windows: a named pipe the running copy holds. Pipe names are shared by
//! everyone signed in to the machine, so the pipe is named for its user.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::thread;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::Claim;
use crate::identity::BUNDLE_ID;

/// The Windows error for a pipe whose holder is busy with another launch
/// (`ERROR_PIPE_BUSY`).
const PIPE_BUSY: i32 = 231;

/// The pipe of the running copy, and what its connections are awaited on.
pub struct Instance {
    /// The pipe's name.
    name: String,
    /// The next launch connects to it. Closed before its runtime is.
    server: NamedPipeServer,
    /// Waits for the pipe's connections.
    runtime: Runtime,
}

/// The name of the pipe `user`'s copy holds: `\\.\pipe\moe.loaf.chat.<user>`,
/// or without the last part when the system names no user.
#[must_use]
pub fn pipe_name(user: Option<OsString>) -> String {
    let shared = format!(r"\\.\pipe\{BUNDLE_ID}");
    user.map_or(shared.clone(), |user| format!("{shared}.{}", user.to_string_lossy()))
}

/// Claims the pipe `name`, or tells the copy holding it about this launch.
///
/// # Errors
///
/// No copy answered and the pipe couldn't be created.
pub fn claim(name: &str) -> io::Result<Claim> {
    if tell_running_copy(name)? {
        return Ok(Claim::Running);
    }
    match create_first(name) {
        Ok(instance) => Ok(Claim::First(instance)),
        Err(refusal) => tell_the_copy_that_created_first(name, refusal),
    }
}

/// Tells the copy that created the pipe `name` between this launch's look
/// and its own try about this launch.
///
/// # Errors
///
/// `refusal`, why this launch couldn't create the pipe, when nobody holds it
/// after all.
fn tell_the_copy_that_created_first(name: &str, refusal: io::Error) -> io::Result<Claim> {
    if tell_running_copy(name)? {
        Ok(Claim::Running)
    } else {
        Err(refusal)
    }
}

/// Connects to the pipe `name`, which is the whole message; false when
/// nobody holds it.
fn tell_running_copy(name: &str) -> io::Result<bool> {
    match OpenOptions::new().read(true).write(true).open(name) {
        Ok(_) => Ok(true),
        // Its holder is hearing another launch, so a copy is running.
        Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Creates the pipe `name` as its first holder; fails when another process
/// holds it already.
fn create_first(name: &str) -> io::Result<Instance> {
    let runtime = Builder::new_current_thread().enable_io().build()?;
    let entered = runtime.enter();
    let server = ServerOptions::new().first_pipe_instance(true).create(name)?;
    drop(entered);
    Ok(Instance {
        name: name.to_owned(),
        server,
        runtime,
    })
}

impl Instance {
    /// Each later launch of the app, heard on a thread of its own.
    #[must_use]
    pub fn listen_for_launches(self) -> UnboundedReceiver<()> {
        let (notify, launches) = unbounded_channel();
        thread::spawn(move || {
            let Self {
                name,
                mut server,
                runtime,
            } = self;
            runtime.block_on(async {
                loop {
                    // The pipe the next launch connects to is there before
                    // this launch's is closed, so the name is never free.
                    // A launch that connected and left before this waited
                    // for it counts as connected.
                    let heard = server.connect().await.and_then(|()| ServerOptions::new().create(&name));
                    match heard {
                        Ok(next) => server = next,
                        Err(error) => {
                            // It fails again at once, so stop: later
                            // launches then start copies of their own.
                            tracing::error!(%error, "stopped listening for later launches");
                            return;
                        }
                    }
                    if notify.send(()).is_err() {
                        // Nobody is listening for launches any more.
                        return;
                    }
                }
            });
        });
        launches
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;
    use std::fs::OpenOptions;
    use std::io;
    use std::process;

    use tokio::time::timeout;

    use super::{claim, create_first, pipe_name, tell_the_copy_that_created_first};
    use crate::single_instance::Claim;

    /// A pipe name no other test or process uses.
    fn own_name(test: &str) -> String {
        pipe_name(Some(format!("test-{}-{test}", process::id()).into()))
    }

    #[test]
    fn the_pipe_is_named_for_its_user() {
        assert_eq!(pipe_name(Some("chris".into())), r"\\.\pipe\moe.loaf.chat.chris");
    }

    #[test]
    fn without_a_user_the_pipe_has_the_apps_name_alone() {
        assert_eq!(pipe_name(None), r"\\.\pipe\moe.loaf.chat");
    }

    #[test]
    fn the_first_claim_creates_the_pipe() {
        assert!(matches!(claim(&own_name("first")).unwrap(), Claim::First(_)));
    }

    #[test]
    fn a_second_claim_finds_it_running() {
        let name = own_name("second");
        let _first = claim(&name).unwrap();
        assert!(matches!(claim(&name).unwrap(), Claim::Running));
    }

    #[test]
    fn a_second_creator_is_refused() {
        let name = own_name("creator");
        let _first = claim(&name).unwrap();
        assert!(create_first(&name).is_err());
    }

    #[test]
    fn a_launch_that_lost_the_race_to_create_finds_the_winner_running() {
        let name = own_name("lost");
        let _first = claim(&name).unwrap();
        let refusal = create_first(&name).err().unwrap();
        assert!(matches!(
            tell_the_copy_that_created_first(&name, refusal).unwrap(),
            Claim::Running
        ));
    }

    #[test]
    fn a_refusal_with_nobody_holding_the_pipe_is_the_error() {
        let refusal = io::Error::other("refused");
        let error = tell_the_copy_that_created_first(&own_name("nobody"), refusal)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "refused");
    }

    #[test]
    fn a_claim_while_the_pipe_is_busy_finds_it_running() {
        let name = own_name("busy");
        let _first = claim(&name).unwrap();
        // A launch the holder has yet to hear keeps the pipe busy.
        let _unheard = OpenOptions::new().read(true).write(true).open(&name).unwrap();
        assert!(matches!(claim(&name).unwrap(), Claim::Running));
    }

    #[test]
    fn a_claim_after_the_holder_has_gone_creates_it_again() {
        let name = own_name("gone");
        drop(claim(&name).unwrap());
        assert!(matches!(claim(&name).unwrap(), Claim::First(_)));
    }

    #[tokio::test]
    async fn a_later_launch_reaches_the_first() {
        let name = own_name("later");
        let Claim::First(instance) = claim(&name).unwrap() else {
            panic!("nothing should be running");
        };
        let mut launches = instance.listen_for_launches();
        assert!(matches!(claim(&name).unwrap(), Claim::Running));
        timeout(Duration::from_secs(5), launches.recv()).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn every_later_launch_reaches_the_first() {
        let name = own_name("every");
        let Claim::First(instance) = claim(&name).unwrap() else {
            panic!("nothing should be running");
        };
        let mut launches = instance.listen_for_launches();
        for _ in 0..2_u8 {
            assert!(matches!(claim(&name).unwrap(), Claim::Running));
            timeout(Duration::from_secs(5), launches.recv()).await.unwrap().unwrap();
        }
    }
}
