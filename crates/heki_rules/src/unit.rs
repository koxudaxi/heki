//! One analyzed module, and the texts a check renders its reports from.

use crate::RunTexts;
use heki_ast::LineIndex;
use heki_ast::text::Sources;
use heki_effect::ModuleInput;
use rustc_hash::FxHashMap;
use std::path::Path;

/// One analyzed module: its summarization input and its text. A rule reads the text only
/// through an analysis ([`Self::analyzed_source`]): text a report shows names places
/// ([`heki_ast::text::Piece`]), which the run renders from the text it reads ([`CheckSources`]).
#[derive(Clone)]
pub struct ModuleUnit<'a> {
    pub input: ModuleInput<'a>,
    source: &'a str,
    lines: LineIndex,
}

impl<'a> ModuleUnit<'a> {
    pub fn new(input: ModuleInput<'a>, source: &'a str) -> Self {
        Self {
            input,
            source,
            lines: LineIndex::from_source(source),
        }
    }

    /// The module's text, for an analysis that reads it (the rewrites of the `OPT` rules).
    pub(crate) fn analyzed_source(&self) -> &'a str {
        self.source
    }

    /// The module's lines, for the layers that place what they show themselves: suppression
    /// comments and `heki inspect`.
    pub(crate) fn placing_lines(&self) -> &LineIndex {
        &self.lines
    }
}

/// The texts a check renders its reports from: those of the checked modules, then those the
/// run reads besides.
pub(crate) struct CheckSources<'c, 'a> {
    pub units: &'a [ModuleUnit<'a>],
    pub unit_by_path: &'c FxHashMap<&'a Path, usize>,
    pub texts: Option<&'a RunTexts<'a>>,
}

impl Sources for CheckSources<'_, '_> {
    fn read(&self, path: &Path, read: &mut dyn FnMut(&str, &LineIndex)) {
        if let Some(&i) = self.unit_by_path.get(path) {
            let unit = &self.units[i];
            read(unit.source, &unit.lines);
        } else if let Some(file) = self.texts.and_then(|texts| texts.get(path)) {
            read(&file.text, &file.lines);
        }
    }
}
