//! Where `sqlite3.connect` opens the database a name names, by SQLite's rules for database
//! names: <https://www.sqlite.org/c3ref/open.html>, <https://www.sqlite.org/uri.html>, and
//! <https://docs.python.org/3/library/sqlite3.html#sqlite3-uri-tricks>.

use serde::{Deserialize, Serialize};

use crate::{ArgFact, LiteralValue};

/// Where a database name opens its database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SqliteOpens {
    /// In memory: no file is read or written.
    Memory,
    /// A database file.
    Disk,
    /// Neither is established: the private temporary database of the empty name, a name SQLite
    /// rejects, a VFS other than `memdb`, or a `file:` name the call does not read as a URI
    /// whose URI reading opens no file.
    Other,
}

/// Where `sqlite3.connect(name, uri=uri)` opens its database. A `file:` name is a URI when the
/// call passes `uri=True`, and also without it in a SQLite built with `SQLITE_USE_URI` (the
/// flag only turns URIs on), so without `uri` it opens what its plain and URI readings agree
/// on. Its plain reading is always a file, so whether a name opens a file never depends on
/// `uri`.
pub fn sqlite_opens(name: &str, uri: bool) -> SqliteOpens {
    let plain = match name {
        ":memory:" => SqliteOpens::Memory,
        "" => SqliteOpens::Other,
        _ => SqliteOpens::Disk,
    };
    let Some(rest) = name.strip_prefix("file:") else {
        return plain;
    };
    let read = uri_opens(rest.as_bytes());
    if uri || read == plain {
        read
    } else {
        SqliteOpens::Other
    }
}

/// Whether a part of a name built from parts (a directory and a file name, a URI and its
/// query) names a file by itself: read as the whole name and as a URI path (`file:` and the
/// part), so that no in-memory form or query it carries makes the whole name open no file. A
/// part holding `?` starts a URI query that the parts after it fill (`"file:x.db?"` and
/// `"mode=memory"`), so it names none. A name built only from parts that name files holds no
/// query, and opens a file whether or not `file:` names are read as URIs.
pub fn part_names_file(text: &str) -> bool {
    !text.contains('?')
        && sqlite_opens(text, false) == SqliteOpens::Disk
        && sqlite_opens(&format!("file:{text}"), true) == SqliteOpens::Disk
}

/// What a call's `uri` argument says about reading `file:` names as URIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UriFlag {
    /// Absent, or a false literal.
    Off,
    /// A true literal.
    On,
    /// A value heki cannot read.
    Unknown,
}

/// Reads the argument passed as `uri` (`None`: not passed).
pub fn uri_flag(fact: Option<&ArgFact>) -> UriFlag {
    let Some(fact) = fact else {
        return UriFlag::Off;
    };
    match fact.literal {
        Some(LiteralValue::Bool(on)) => on.into(),
        Some(LiteralValue::Int(n)) => (n != 0).into(),
        _ => UriFlag::Unknown,
    }
}

impl From<bool> for UriFlag {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// Where a URI opens its database, given what follows `file:`.
fn uri_opens(uri: &[u8]) -> SqliteOpens {
    let Some((path, options)) = split_uri(uri) else {
        return SqliteOpens::Other;
    };
    // The access `sqlite3.connect` opens with: read, write, and create.
    let mut access = READ_WRITE | CREATE;
    let mut vfs = None;
    // The options apply in order: a later `mode` replaces an earlier one, and may not ask for
    // more access than the one before it leaves (`mode=ro&mode=rwc` is rejected).
    for (name, value) in &options {
        match (name.as_slice(), value.as_slice()) {
            (b"vfs", _) => vfs = Some(value.as_slice()),
            (b"mode", mode) => match access_mode(mode) {
                Some(mode) if mode & !MEMORY <= access => access = mode,
                _ => return SqliteOpens::Other,
            },
            (b"cache", b"shared" | b"private") => {}
            (b"cache", _) => return SqliteOpens::Other,
            _ => {}
        }
    }
    match vfs {
        Some(b"memdb") => SqliteOpens::Memory,
        Some(_) => SqliteOpens::Other,
        None if access & MEMORY != 0 || path == b":memory:" => SqliteOpens::Memory,
        None if path.is_empty() => SqliteOpens::Other,
        None => SqliteOpens::Disk,
    }
}

// The open flags a URI's `mode` sets (`SQLITE_OPEN_READONLY`, `_READWRITE`, `_CREATE`, `_MEMORY`).
const READ_ONLY: u32 = 0x1;
const READ_WRITE: u32 = 0x2;
const CREATE: u32 = 0x4;
const MEMORY: u32 = 0x80;

/// The open flags of a `mode` option's value; `None` for a value SQLite rejects.
fn access_mode(value: &[u8]) -> Option<u32> {
    match value {
        b"ro" => Some(READ_ONLY),
        b"rw" => Some(READ_WRITE),
        b"rwc" => Some(READ_WRITE | CREATE),
        b"memory" => Some(MEMORY),
        _ => None,
    }
}

/// The query options of a URI, by name and value, in order.
type UriOptions = Vec<(Vec<u8>, Vec<u8>)>;

/// The part of a URI being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum UriPart {
    Path,
    Name,
    Value,
}

/// The decoded path and query options of a URI as SQLite reads them, given what follows
/// `file:`; `None` for an authority other than empty or `localhost`. `%HH` is decoded (a
/// decoded character separates nothing), `%00` ends the part it is in, `#` ends the URI, and an
/// option with an empty name is skipped.
fn split_uri(uri: &[u8]) -> Option<(Vec<u8>, UriOptions)> {
    let mut at = 0;
    if let Some(after) = uri.strip_prefix(b"//") {
        let authority = &after[..after.iter().position(|&c| c == b'/').unwrap_or(after.len())];
        if !authority.is_empty() && authority != b"localhost" {
            return None;
        }
        at = 2 + authority.len();
    }
    let (mut path, mut name, mut value) = (Vec::new(), Vec::new(), Vec::new());
    let mut options = Vec::new();
    let mut part = UriPart::Path;
    let ends_part = |part: UriPart, c: u8| match part {
        UriPart::Path => c == b'?',
        UriPart::Name => c == b'=' || c == b'&',
        UriPart::Value => c == b'&',
    };
    while let Some(&c) = uri.get(at).filter(|&&c| c != b'#') {
        at += 1;
        let decoded = match (uri.get(at), uri.get(at + 1)) {
            (Some(&hi), Some(&lo)) if c == b'%' => hex(hi).zip(hex(lo)).map(|(h, l)| (h << 4) | l),
            _ => None,
        };
        let c = match decoded {
            Some(0) => {
                at += 2;
                while uri
                    .get(at)
                    .is_some_and(|&c| c != b'#' && !ends_part(part, c))
                {
                    at += 1;
                }
                continue;
            }
            Some(octet) => {
                at += 2;
                octet
            }
            None if part == UriPart::Name && ends_part(part, c) => {
                if name.is_empty() {
                    while uri.get(at).is_some_and(|&c| c != b'#') && uri[at - 1] != b'&' {
                        at += 1;
                    }
                } else if c == b'&' {
                    options.push((std::mem::take(&mut name), Vec::new()));
                } else {
                    part = UriPart::Value;
                }
                continue;
            }
            None if ends_part(part, c) => {
                if part == UriPart::Value {
                    options.push((std::mem::take(&mut name), std::mem::take(&mut value)));
                }
                part = UriPart::Name;
                continue;
            }
            None => c,
        };
        match part {
            UriPart::Path => path.push(c),
            UriPart::Name => name.push(c),
            UriPart::Value => value.push(c),
        }
    }
    if part == UriPart::Value || !name.is_empty() {
        options.push((name, value));
    }
    Some((path, options))
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each name with what CPython 3.15 on SQLite 3.54 (built with `SQLITE_USE_URI`) opens.
    #[test]
    fn names_open_what_sqlite_opens() {
        use SqliteOpens::{Disk, Memory, Other};
        for (name, uri, opens) in [
            (":memory:", false, Memory),
            ("", false, Other),
            ("mode=memory.sqlite3", false, Disk),
            ("file::memory:", false, Other),
            ("file::memory:", true, Memory),
            ("file:x.db?mode=memory", false, Other),
            ("file:x.db?mode=memory", true, Memory),
            ("file:db0?mode=%6demory", true, Memory),
            ("file:normal.db?app_mode=memory", true, Disk),
            ("file:normal.db?app_mode=memory", false, Disk),
            ("file:x.db?mode=memory&mode=rwc", true, Disk),
            ("file:x.db?mode=rwc&mode=memory", true, Memory),
            ("file:x.db?mode=memory&mode=ro&mode=rwc", true, Other),
            ("file:x.db?mode=ro&mode=rwc", true, Other),
            ("file:x.db?mode=rw&mode=ro", true, Disk),
            ("file:x.db?MODE=memory", true, Disk),
            ("file:x.db?mode=MEMORY", true, Other),
            ("file:%3Amemory%3A", true, Memory),
            ("file:x.db#?mode=memory", true, Disk),
            ("x.db?mode=memory", true, Disk),
            ("FILE:x.db?mode=memory", true, Disk),
            ("file:x.db?vfs=memdb", true, Memory),
            ("file:x.db?vfs=unix", true, Other),
            ("file:", true, Other),
            ("file:?mode=memory", true, Memory),
            ("file://localhost/tmp/x.db", true, Disk),
            ("file:///tmp/x.db", true, Disk),
            ("file://other/x.db", true, Other),
            ("file:x.db?mode=memory%00junk", true, Memory),
            ("file:x.db?mode%3Dmemory", true, Disk),
            ("file:x.db?&mode=memory", true, Memory),
            ("file:x.db?=junk&mode=memory", true, Memory),
            ("file:x.db?nolock&mode=memory", true, Memory),
            ("file:x.db?cache=shared&mode=memory", true, Memory),
            ("file:x.db?cache=bogus", true, Other),
            ("file:x.db?mode=memory&", true, Memory),
            ("file:x.db?mode", true, Other),
            ("file:x.db?mode=", true, Other),
            ("file:x%2Edb", true, Disk),
            ("file:%", true, Disk),
            ("file:x%00y.db", true, Disk),
        ] {
            assert_eq!(sqlite_opens(name, uri), opens, "{name:?} uri={uri}");
        }
    }

    /// Each part with whether it names a file by itself.
    #[test]
    fn parts_that_name_files() {
        for (part, names) in [
            ("app.db", true),
            ("data/", true),
            ("file:", false),
            ("mode=memory", true),
            ("file:x.db?", false),
            ("x.db?mode=ro", false),
            (":memory:", false),
            ("file::memory:", false),
            ("", false),
        ] {
            assert_eq!(part_names_file(part), names, "{part}");
        }
    }
}
