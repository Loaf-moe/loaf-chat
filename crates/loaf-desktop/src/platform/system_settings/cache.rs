//! The desktop's last reported scheme, kept between launches so the first
//! frame wears it while the desktop is asked again.

use core::fmt::Display;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::Scheme;

/// The cache file couldn't be read, written or removed.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {cause}")]
pub struct CacheError {
    /// The file.
    path: String,
    /// The io or serde error's words.
    cause: String,
}

impl CacheError {
    /// The error for `path`, in `cause`'s words.
    fn new(path: &Path, cause: &dyn Display) -> Self {
        Self {
            path: path.display().to_string(),
            cause: cause.to_string(),
        }
    }
}

/// The file's shape.
#[derive(Serialize, Deserialize)]
struct Cached {
    /// The scheme last reported.
    scheme: CachedScheme,
}

/// A scheme, as the file names it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CachedScheme {
    /// `"light"`.
    Light,
    /// `"dark"`.
    Dark,
}

/// The scheme cached at `path`; `None` when there's no file.
///
/// # Errors
///
/// The file couldn't be read or isn't a cached scheme.
pub fn read_cache(path: &Path) -> Result<Option<Scheme>, CacheError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(CacheError::new(path, &error)),
    };
    let cached: Cached = serde_json::from_slice(&bytes).map_err(|error| CacheError::new(path, &error))?;
    Ok(Some(match cached.scheme {
        CachedScheme::Light => Scheme::Light,
        CachedScheme::Dark => Scheme::Dark,
    }))
}

/// Caches `scheme` at `path`, whole: a finished temp file beside it is
/// renamed over it. Makes the folder if it isn't there.
///
/// # Errors
///
/// The folder or the file couldn't be written.
pub fn write_cache(path: &Path, scheme: Scheme) -> Result<(), CacheError> {
    let couldnt = |error: &dyn Display| CacheError::new(path, error);
    let cached = Cached {
        scheme: match scheme {
            Scheme::Light => CachedScheme::Light,
            Scheme::Dark => CachedScheme::Dark,
        },
    };
    let json = serde_json::to_vec(&cached).map_err(|error| couldnt(&error))?;
    let folder = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(folder).map_err(|error| couldnt(&error))?;
    let mut file = NamedTempFile::new_in(folder).map_err(|error| couldnt(&error))?;
    file.write_all(&json).map_err(|error| couldnt(&error))?;
    file.persist(path).map_err(|error| couldnt(&error.error))?;
    Ok(())
}

/// Removes the cache at `path`; nothing to remove is fine.
///
/// # Errors
///
/// The file is there but couldn't be removed.
pub fn remove_cache(path: &Path) -> Result<(), CacheError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CacheError::new(path, &error)),
    }
}

#[cfg(test)]
mod unit_tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{read_cache, remove_cache, write_cache};
    use crate::platform::system_settings::Scheme;

    #[test]
    fn no_file_is_nothing_cached() {
        let dir = TempDir::new().unwrap();
        assert_eq!(read_cache(&dir.path().join("system.json")).unwrap(), None);
    }

    #[test]
    fn a_cached_scheme_reads_back() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache/system.json");
        for scheme in [Scheme::Dark, Scheme::Light] {
            write_cache(&path, scheme).unwrap();
            assert_eq!(read_cache(&path).unwrap(), Some(scheme));
        }
    }

    #[test]
    fn a_write_leaves_only_the_cache_file() {
        let dir = TempDir::new().unwrap();
        write_cache(&dir.path().join("system.json"), Scheme::Dark).unwrap();
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["system.json"]);
    }

    #[test]
    fn a_file_that_isnt_a_cached_scheme_is_an_error_naming_it() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("system.json");
        fs::write(&path, "{\"scheme\":\"purple\"}").unwrap();
        let error = read_cache(&path).unwrap_err();
        assert!(error.to_string().contains(&path.display().to_string()), "{error}");
    }

    #[test]
    fn a_removed_cache_reads_as_nothing_cached() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("system.json");
        write_cache(&path, Scheme::Dark).unwrap();
        remove_cache(&path).unwrap();
        remove_cache(&path).unwrap();
        assert_eq!(read_cache(&path).unwrap(), None);
    }
}
