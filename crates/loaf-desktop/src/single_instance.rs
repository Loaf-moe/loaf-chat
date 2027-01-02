//! One copy of the app at a time on Linux, over a Unix socket. macOS gets
//! this from its bundle.

use core::time::Duration;
use std::fs::{create_dir_all, remove_file};
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::thread;
use std::time::Instant;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// Who has the socket.
pub enum Claim {
    /// This process: no copy was running.
    First(Instance),
    /// A copy is running, and has been told about this launch.
    Running,
}

/// How long a patient claim waits before it looks at the socket again.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// Claims the socket at `path` as [`claim`] does, waiting up to `patience`
/// for a copy that holds it to quit. The app that replaces a running copy
/// after an update starts while that copy is still on its way out.
///
/// # Errors
///
/// No copy answered and the socket couldn't be bound.
pub fn claim_once_free(path: &Path, patience: Duration) -> io::Result<Claim> {
    let started = Instant::now();
    loop {
        match claim(path)? {
            Claim::Running if started.elapsed() < patience => thread::sleep(LOOK_AGAIN),
            settled @ (Claim::First(_) | Claim::Running) => return Ok(settled),
        }
    }
}

/// The bound socket of the running copy.
pub struct Instance {
    /// Each later launch connects to it.
    listener: UnixListener,
}

/// Claims the socket at `path`, or tells the copy holding it about this
/// launch.
///
/// # Errors
///
/// No copy answered and the socket couldn't be bound.
pub fn claim(path: &Path) -> io::Result<Claim> {
    if let Some(folder) = path.parent() {
        create_dir_all(folder)?;
    }
    // The connection is the whole message.
    match UnixStream::connect(path) {
        Ok(_) => return Ok(Claim::Running),
        // A file nobody listens on, left by a copy that died.
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => remove_file(path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // ponytail: two launches in the same instant can both get here, and both
    // run; the later one holds the socket. A lock file would close that gap.
    let listener = UnixListener::bind(path)?;
    Ok(Claim::First(Instance { listener }))
}

impl Instance {
    /// Each later launch of the app, heard on a thread of its own.
    #[must_use]
    pub fn listen_for_launches(self) -> UnboundedReceiver<()> {
        let (notify, launches) = unbounded_channel();
        thread::spawn(move || {
            for connection in self.listener.incoming() {
                match connection {
                    Ok(_) => {}
                    // The launch gave up before it was accepted.
                    Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => continue,
                    Err(error) => {
                        // Accepting fails again at once (out of file
                        // descriptors, say), so stop: later launches then
                        // start copies of their own.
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
        launches
    }
}

#[cfg(test)]
mod unit_tests {
    use core::time::Duration;
    use std::fs::{Permissions, set_permissions};
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    use std::os::unix::net::UnixStream;
    use std::thread;

    use tempfile::TempDir;
    use tokio::time::timeout;

    use super::{Claim, claim, claim_once_free};

    #[test]
    fn the_first_claim_binds() {
        let dir = TempDir::new().unwrap();
        assert!(matches!(claim(&dir.path().join("sock")).unwrap(), Claim::First(_)));
    }

    #[test]
    fn a_patient_claim_waits_for_the_holder_to_leave() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let first = claim(&path).unwrap();
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            drop(first);
        });
        assert!(matches!(
            claim_once_free(&path, Duration::from_secs(5)).unwrap(),
            Claim::First(_)
        ));
        leaving.join().unwrap();
    }

    #[test]
    fn a_patient_claim_gives_up_on_a_holder_that_stays() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let _first = claim(&path).unwrap();
        assert!(matches!(
            claim_once_free(&path, Duration::from_millis(200)).unwrap(),
            Claim::Running
        ));
    }

    #[test]
    fn a_second_claim_finds_it_running() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let _first = claim(&path).unwrap();
        assert!(matches!(claim(&path).unwrap(), Claim::Running));
    }

    #[test]
    fn a_stale_socket_is_replaced() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        drop(claim(&path).unwrap());
        assert!(path.exists());
        assert!(matches!(claim(&path).unwrap(), Claim::First(_)));
    }

    #[test]
    fn a_socket_in_a_missing_folder_binds() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("not-yet").join("sock");
        assert!(matches!(claim(&path).unwrap(), Claim::First(_)));
    }

    #[test]
    fn a_socket_it_cannot_reach_is_left_alone() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let _first = claim(&path).unwrap();
        // Root connects whatever the permissions, so there's nothing to test.
        if dir.path().metadata().unwrap().uid() == 0 {
            return;
        }
        // Connecting needs write permission on the socket.
        set_permissions(&path, Permissions::from_mode(0o000)).unwrap();
        assert!(claim(&path).is_err());
        assert!(path.exists());
    }

    #[tokio::test]
    async fn a_later_launch_reaches_the_first() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("sock");
        let Claim::First(instance) = claim(&path).unwrap() else {
            panic!("nothing should be running");
        };
        let mut launches = instance.listen_for_launches();
        UnixStream::connect(&path).unwrap();
        timeout(Duration::from_secs(5), launches.recv()).await.unwrap().unwrap();
    }
}
