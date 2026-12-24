//! Which groups of the suggestions `--only-path` and `--only-private` leave in the output and in
//! `--diff`. The analysis is the whole project's.

use super::types::Group;
use schemars::JsonSchema;
use serde::Serialize;
use std::path::Path;

/// How many groups a [`Narrowing`] left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct NarrowedOut {
    pub exact: usize,
    pub heuristic: usize,
}

impl NarrowedOut {
    /// The line of the text on them, when there are any.
    pub(super) fn line(self) -> Option<String> {
        let Self { exact, heuristic } = self;
        (exact + heuristic > 0).then(|| {
            format!(
                "  --only-path and --only-private leave out {exact} exact and {heuristic} \
                 heuristic group(s)"
            )
        })
    }
}

/// What `heki recommend --only-path` and `--only-private` keep of the groups.
#[derive(Debug, Clone, Default)]
pub struct Narrowing {
    /// Each file a group edits matches one of these globs, or lies in a directory one matches,
    /// as the output writes the path (none: every file).
    pub paths: Vec<heki_env::glob::AnyGlob>,
    /// No function of the group is public.
    pub private_only: bool,
}

impl Narrowing {
    pub(super) fn keeps(&self, group: &Group) -> bool {
        let matches = |path: &str| {
            (Path::new(path).ancestors())
                .filter_map(Path::to_str)
                .filter(|p| !p.is_empty())
                .any(|p| self.paths.iter().any(|glob| glob.is_match(p)))
        };
        let in_paths = self.paths.is_empty()
            || (group.items.iter().map(|i| &i.path))
                .chain(group.edits.iter().map(|e| &e.path))
                .all(|path| matches(path));
        in_paths && !(self.private_only && group.labels.iter().any(|l| l == "public"))
    }

    /// The options that narrow a `heki recommend` in the same way.
    pub(super) fn options(&self) -> Vec<String> {
        let Self {
            paths,
            private_only,
        } = self;
        let globs = paths.iter().flat_map(|pattern| pattern.globs());
        let mut words: Vec<String> = globs
            .flat_map(|glob| ["--only-path".to_owned(), glob.glob().to_owned()])
            .collect();
        words.extend(private_only.then(|| "--only-private".to_owned()));
        words
    }
}
