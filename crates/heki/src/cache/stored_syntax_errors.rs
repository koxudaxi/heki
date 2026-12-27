//! Syntax errors stored with their file name as the bytes of the units the file system gave
//! (bytes on Unix, UTF-16 units on Windows, little-endian), so a name that is not Unicode survives
//! a hit (serde's path form refuses it) and the stored layout is one on every system.

use heki_rules::project::{FileError, FileErrorKind};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ffi::{OsStr, OsString};

/// The syntax errors of `errors`: every run finds the other errors itself, reading the files.
pub fn of(errors: &[FileError]) -> Vec<FileError> {
    (errors.iter().filter(|e| e.kind == FileErrorKind::Syntax))
        .cloned()
        .collect()
}

#[cfg(unix)]
fn units(name: &OsStr) -> Vec<u8> {
    std::os::unix::ffi::OsStrExt::as_bytes(name).to_vec()
}
#[cfg(windows)]
fn units(name: &OsStr) -> Vec<u8> {
    (std::os::windows::ffi::OsStrExt::encode_wide(name))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(unix)]
fn name(units: Vec<u8>) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(units)
}
#[cfg(windows)]
fn name(units: Vec<u8>) -> OsString {
    let wide: Vec<u16> = (units.chunks_exact(2))
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    std::os::windows::ffi::OsStringExt::from_wide(&wide)
}

#[derive(Serialize, Deserialize)]
struct Stored {
    path: Vec<u8>,
    position: Option<(u32, u32)>,
    span: Option<heki_ast::Span>,
    message: String,
}

pub fn serialize<S: Serializer>(errors: &[FileError], serializer: S) -> Result<S::Ok, S::Error> {
    let stored: Vec<Stored> = errors
        .iter()
        .map(|e| Stored {
            path: units(e.path.as_os_str()),
            position: e.position,
            span: e.span,
            message: e.message.clone(),
        })
        .collect();
    stored.serialize(serializer)
}

pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<FileError>, D::Error> {
    let stored = Vec::<Stored>::deserialize(deserializer)?;
    Ok(stored
        .into_iter()
        .map(|s| FileError {
            position: s.position,
            span: s.span,
            ..FileError::new(name(s.path).into(), FileErrorKind::Syntax, s.message)
        })
        .collect())
}
