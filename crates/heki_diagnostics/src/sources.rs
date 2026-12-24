//! The source texts output reads: the lines it quotes, and where a reported span ends.

use heki_ast::text::Sources;
use heki_ast::{LineIndex, Span};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Line `line` (1-based) of the file at `path`, read from the disk.
pub fn file_line(path: &Path, line: u32) -> Option<String> {
    line_of(&FileLines::default(), path, line)
}

type FileText<'a> = (Cow<'a, str>, LineIndex);

/// Source files by the paths reports print, each with its line index: one render reads many
/// places of the same file. The default reads every file from the working directory.
#[derive(Default)]
pub struct FileLines<'a> {
    base: PathBuf,
    analyzed: BTreeMap<PathBuf, &'a str>,
    files: RefCell<BTreeMap<PathBuf, Option<FileText<'a>>>>,
}

impl<'a> FileLines<'a> {
    /// The texts a run `analyzed`, and any other file (one that does not parse, a library) from
    /// the disk, at its path relative to `base`.
    pub fn new(base: PathBuf, analyzed: BTreeMap<PathBuf, &'a str>) -> Self {
        Self {
            base,
            analyzed,
            ..Self::default()
        }
    }
}

impl Sources for FileLines<'_> {
    fn read(&self, path: &Path, read: &mut dyn FnMut(&str, &LineIndex)) {
        let mut files = self.files.borrow_mut();
        let file = files.entry(path.to_path_buf()).or_insert_with(|| {
            let text = match self.analyzed.get(path) {
                Some(text) => Cow::Borrowed(*text),
                None => heki_ast::read_source(&self.base.join(path)).ok()?.into(),
            };
            let index = LineIndex::from_source(&text);
            Some((text, index))
        });
        if let Some((text, index)) = file {
            read(text, index);
        }
    }
}

/// Line `line` (1-based) of `path` in `sources`.
pub(super) fn line_of(sources: &dyn Sources, path: &Path, line: u32) -> Option<String> {
    let mut text = None;
    sources.read(path, &mut |source, lines| {
        text = lines.line_text(source, line).map(str::to_owned);
    });
    text
}

/// The 1-based line and byte column after the last byte of `span` in `path`, whose analyzed text
/// put its start at `start`. `start` again where `sources` put it elsewhere: the file is gone or
/// changed (a run reads a file it did not analyze, and `--watch` every file, again to print it).
pub(super) fn end_of(
    sources: &dyn Sources,
    path: &Path,
    span: Span,
    start: (u32, u32),
) -> (u32, u32) {
    // A notice of the configuration has a place and no span, and its file may read once only.
    if span.start == span.end || sources.position(path, span.start) != start {
        return start;
    }
    sources.position(path, span.end)
}
