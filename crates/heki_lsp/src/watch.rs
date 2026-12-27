//! LSP file-watcher registrations and workspace diagnostic log helpers.

use std::path::Path;

use tower_lsp::lsp_types::{
    DidChangeWatchedFilesRegistrationOptions, FileSystemWatcher, GlobPattern, MessageType,
    Registration,
};

use heki_env::Severity;
use heki_rules::project::{IGNORE_FILES, rel_posix, shared_names_message};

use crate::engine::{CONFIG_FILES, Workspace};

pub(crate) const LOADED_WATCH_ID: &str = "heki-loaded-files";

/// `path` as a glob that matches only that path: the glob metacharacters of a directory or file
/// name are put in a character class. The LSP glob syntax (3.17, "Glob Pattern") has no escape
/// character and uses `/` as its separator, so a `\` is a separator on Windows and becomes `/`,
/// and elsewhere it is a file-name character, kept in a class like the metacharacters.
pub(crate) fn literal_glob(path: &str) -> String {
    literal_glob_for(path, cfg!(windows))
}

fn literal_glob_for(path: &str, backslash_separates: bool) -> String {
    path.chars()
        .map(|c| match c {
            '\\' if backslash_separates => "/".to_owned(),
            '\\' | '*' | '?' | '[' | '{' | '}' => format!("[{c}]"),
            c => c.to_string(),
        })
        .collect()
}

/// `workspace/didChangeWatchedFiles` registration for the files `globs` name besides those of
/// the project.
pub(crate) fn loaded_files_registration(globs: &[String]) -> Registration {
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: globs
            .iter()
            .map(|glob| FileSystemWatcher {
                glob_pattern: GlobPattern::String(glob.clone()),
                kind: None,
            })
            .collect(),
    };
    Registration {
        id: LOADED_WATCH_ID.into(),
        method: "workspace/didChangeWatchedFiles".into(),
        register_options: serde_json::to_value(options).ok(),
    }
}

/// `workspace/didChangeWatchedFiles` registration for Python files and the configuration.
pub(crate) fn watched_files_registration() -> Registration {
    let watcher = |glob: String| FileSystemWatcher {
        glob_pattern: GlobPattern::String(glob),
        kind: None,
    };
    let options = DidChangeWatchedFilesRegistrationOptions {
        watchers: vec![
            watcher("**/*.{py,pyi}".into()),
            watcher(format!("**/{{{}}}", CONFIG_FILES.join(","))),
            watcher(format!("**/{{{}}}", IGNORE_FILES.join(","))),
            // Ratchet baselines (any name; the configuration says which).
            watcher("**/*.toml".into()),
        ],
    };
    Registration {
        id: "heki-watched-files".into(),
        method: "workspace/didChangeWatchedFiles".into(),
        register_options: serde_json::to_value(options).ok(),
    }
}

/// The warnings of `heki check` on the `import-boundaries` contracts whose walks leave importers
/// of the project `ws` indexes unjudged ([`heki_rules::UnjudgedImporters`]), and on the module
/// names files of several source roots have. A contract that does not compile is logged by the
/// checks.
pub(crate) fn unjudged_importers(ws: &Workspace) -> Vec<String> {
    let files: Vec<_> = (ws.modules().map(|(path, module, _)| (path, module))).collect();
    let shared = shared_names_message(&ws.env, &files, |path| rel_posix(path, &ws.env.root));
    let found =
        heki_rules::unjudged_importers(&ws.env, ws.index(), ws.declarations(), ws.selection());
    (found.into_iter().flatten())
        .map(|unjudged| unjudged.message())
        .chain(shared)
        .collect()
}

/// A line the server logs to the client.
pub(crate) struct Log {
    pub(crate) level: MessageType,
    pub(crate) text: String,
}

impl From<String> for Log {
    /// A warning, as the server logs most of what it reports.
    fn from(text: String) -> Self {
        Self {
            level: MessageType::WARNING,
            text,
        }
    }
}

/// The notices of `heki check` on the contract entries that match nothing in the project `ws`
/// indexes and on the groups and defaults tables no contract uses
/// (`lint.unmatched-contract-entries`), in the texts `heki check` uses. A folder that is not the project's root is a run over part of the project
/// (`heki check` over a subdirectory), which judges none by default; a run whose checks fail, or
/// a contract that does not compile, is logged by the checks.
pub(crate) fn unmatched_entries(ws: &Workspace, folder: &Path) -> Vec<Log> {
    let whole_project = ws.env.root.as_path() == folder;
    if ws.check_failure().is_some() || !heki_rules::judges_unmatched(&ws.env.cfg, whole_project) {
        return Vec::new();
    }
    let found =
        heki_rules::unmatched_entries(&ws.env, ws.index(), ws.declarations(), ws.selection());
    // The level of `heki check`'s notice.
    let log = |fails_by_default: bool, text: String| Log {
        level: match heki_rules::unmatched_severity(&ws.env.cfg, fails_by_default) {
            Severity::Error => MessageType::ERROR,
            _ => MessageType::WARNING,
        },
        text,
    };
    let unused = heki_rules::unused_tables(&ws.env.cfg.sources);
    (unused.into_iter().map(|(_, _, text)| log(false, text)))
        .chain((found.into_iter().flatten()).map(|e| log(e.fails_by_default(), e.message())))
        .collect()
}

/// The warnings of the Python environment a project took. The editor sends its interpreter to
/// every project, so a project that reads no library types gets no warning about it.
pub(crate) fn environment_warnings(python: &heki_env::environment::Selection) -> Vec<String> {
    match python {
        heki_env::environment::Selection::Off { .. } => Vec::new(),
        selection => selection.warnings(),
    }
}

#[cfg(test)]
mod tests {
    use super::literal_glob_for;

    #[test]
    fn literal_glob_keeps_a_backslash_where_it_is_a_name_character() {
        for (path, want) in [
            ("/p/a.toml", "/p/a.toml"),
            ("/p/we\\ird.toml", "/p/we[\\]ird.toml"),
            ("/p/a*b?[c]{d}", "/p/a[*]b[?][[]c][{]d[}]"),
        ] {
            assert_eq!(literal_glob_for(path, false), want);
        }
    }

    #[test]
    fn literal_glob_turns_a_backslash_into_a_separator_where_it_separates() {
        for (path, want) in [
            ("C:\\p\\a.toml", "C:/p/a.toml"),
            ("C:\\p\\a*b.toml", "C:/p/a[*]b.toml"),
        ] {
            assert_eq!(literal_glob_for(path, true), want);
        }
    }
}
