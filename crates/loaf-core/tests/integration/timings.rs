//! Temporary: how long the parts of opening a Matrix store take on this
//! machine. It fails on Windows so the runner's log shows the numbers, and
//! is removed before this branch merges.

use std::env::var_os;
use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::time::Instant;

use matrix_sdk::{Client, ClientBuildError};
use tempfile::TempDir;

/// Opens a store at `store` and says how many milliseconds that took.
async fn open_store(store: &Path, passphrase: Option<&str>) -> Result<u128, ClientBuildError> {
    let started = Instant::now();
    let client = Client::builder()
        .homeserver_url("http://127.0.0.1:9")
        .sqlite_store(store, passphrase)
        .build()
        .await?;
    let took = started.elapsed().as_millis();
    drop(client);
    Ok(took)
}

#[tokio::test]
async fn how_long_a_store_takes_to_open() {
    let folder = TempDir::new().unwrap();

    let started = Instant::now();
    for number in 0_u8..100 {
        let mut file = File::create(folder.path().join(format!("flush-{number}"))).unwrap();
        file.write_all(&[0; 4096]).unwrap();
        file.sync_all().unwrap();
    }
    let flushes = started.elapsed().as_millis();

    let started = Instant::now();
    for number in 0_u8..100 {
        let mut file = File::create(folder.path().join(format!("plain-{number}"))).unwrap();
        file.write_all(&[0; 4096]).unwrap();
    }
    let writes = started.elapsed().as_millis();

    let new_plain = open_store(&folder.path().join("plain"), None).await.unwrap();
    let new_locked = open_store(&folder.path().join("locked"), Some("passphrase"))
        .await
        .unwrap();
    let again_plain = open_store(&folder.path().join("plain"), None).await.unwrap();
    let again_locked = open_store(&folder.path().join("locked"), Some("passphrase"))
        .await
        .unwrap();

    let report = format!(
        "100 files written and flushed: {flushes} ms; 100 written, not flushed: {writes} ms; \
         new store, no passphrase: {new_plain} ms; new store, passphrase: {new_locked} ms; \
         open again, no passphrase: {again_plain} ms; open again, passphrase: {again_locked} ms"
    );
    assert!(
        !cfg!(target_os = "windows") && var_os("LOAF_TIMINGS").is_none(),
        "{report}"
    );
}
