//! Reading small text files safely (the settings and build files).

use camino::Utf8Path;
use fs::FileSystem;

use crate::error::{ProjectError, ProjectResult};

/// The biggest settings or build file that is read, in bytes. Real ones are a few hundred bytes.
pub const MAX_CONFIG_FILE_BYTES: u64 = 1 << 20;

/// Reads a UTF-8 text file of at most [`MAX_CONFIG_FILE_BYTES`] bytes.
pub(crate) fn read_small_text(fs: &dyn FileSystem, path: &Utf8Path) -> ProjectResult<String> {
    let meta = fs
        .metadata(path)
        .map_err(|err| ProjectError::io("reading", path, err))?;
    let too_large = |len: u64| ProjectError::FileTooLarge {
        path: path.to_path_buf(),
        len,
        max: MAX_CONFIG_FILE_BYTES,
    };
    if meta.len > MAX_CONFIG_FILE_BYTES {
        return Err(too_large(meta.len));
    }
    let bytes = fs
        .read_bytes(path)
        .map_err(|err| ProjectError::io("reading", path, err))?;
    // The file may have grown between `metadata` and the read.
    if bytes.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return Err(too_large(bytes.len() as u64));
    }
    String::from_utf8(bytes).map_err(|_| ProjectError::FileNotUtf8(path.to_path_buf()))
}

/// Writes `text` to `path`, creating the folders on the way.
pub(crate) fn write_text(fs: &dyn FileSystem, path: &Utf8Path, text: &str) -> ProjectResult<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_str().is_empty()) {
        fs.create_dir_all(parent)
            .map_err(|err| ProjectError::io("creating directory", parent, err))?;
    }
    fs.write_bytes(path, text.as_bytes())
        .map_err(|err| ProjectError::io("writing", path, err))
}
