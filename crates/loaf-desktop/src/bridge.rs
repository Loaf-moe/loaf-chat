//! The only code that calls the core. Core's futures need tokio, and GPUI's
//! executor isn't tokio, so the bridge owns a runtime and runs them there.

use alloc::sync::Arc;
use std::io;

use gpui::Global;
use loaf_core::core::{Core, CoreConfig, StartError};
use loaf_core::ports::secret_store::SecretStoreError;
use tokio::runtime::{Builder, Runtime};

/// The tokio runtime and the core running on it.
pub struct Bridge {
    /// Kept for its threads; Core's tasks run on it.
    _runtime: Runtime,
    /// The core; every command goes through it.
    _core: Arc<Core>,
}

impl Global for Bridge {}

/// The core couldn't be started.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    /// The tokio runtime couldn't be built.
    #[error("couldn't start the async runtime: {0}")]
    Runtime(#[source] io::Error),
    /// The Keychain couldn't be opened.
    #[error("couldn't open the keychain: {0}")]
    Keychain(#[from] SecretStoreError),
    /// The core couldn't start.
    #[error(transparent)]
    Core(#[from] StartError),
}

impl Bridge {
    /// Builds the runtime and starts the core on it, returning once the
    /// stored session, if any, is restored.
    ///
    /// # Errors
    ///
    /// [`BridgeError`] when the runtime or the core can't start.
    pub fn start(config: CoreConfig) -> Result<Self, BridgeError> {
        let runtime = Builder::new_multi_thread()
            .enable_all()
            .thread_name("loaf-core")
            .build()
            .map_err(BridgeError::Runtime)?;
        let core = runtime.block_on(Core::start(config))?;
        Ok(Self {
            _runtime: runtime,
            _core: core,
        })
    }
}
