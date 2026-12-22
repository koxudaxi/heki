//! The reports of the files that do not parse or decode (`invalid-syntax`).

use super::{FileError, FileErrorKind, ProjectEnv, rel_posix};
use heki_ast::Span;
use heki_diagnostics::{Certainty, Diagnostic};
use heki_effect::code_kind::is_test_module;
use heki_env::Severity;
use std::path::PathBuf;

impl<C> ProjectEnv<C> {
    /// `error` with the severity its report has in this project.
    pub(super) fn graded(&self, mut error: FileError) -> FileError {
        if error.kind.is_report() {
            let rel = rel_posix(&error.path, &self.root);
            let in_test_code = is_test_module(&rel, &self.cfg.test_files);
            error.severity = crate::severity::of_invalid_syntax(&self.cfg.lint, in_test_code);
        }
        error
    }

    /// The report of the file of `error` in this project ([`FileError::diagnostic`]).
    pub fn file_report(&self, error: &FileError) -> Option<Diagnostic> {
        self.graded(error.clone()).diagnostic()
    }
}

impl FileError {
    /// The error of the file at `path` (its display path), without a place in it.
    pub fn new(path: PathBuf, kind: FileErrorKind, message: String) -> Self {
        Self {
            path,
            position: None,
            span: None,
            message,
            kind,
            severity: Severity::Error,
        }
    }

    /// The report of a file that does not parse or decode: an exact report of no rule
    /// ([`heki_env::problem::INVALID_SYNTAX`]), at the first syntax error, or at the start of a
    /// file that is not text in its encoding, as Python sees both. A Ratchet baseline records it
    /// by the file, so data kept broken on purpose can be recorded and a module that breaks
    /// later is a new report. `None` for a file that cannot be read or changed while fixing:
    /// the run failed there.
    pub fn diagnostic(&self) -> Option<Diagnostic> {
        let help = match self.kind {
            FileErrorKind::Syntax => {
                "fix the syntax error, or exclude the file with `extend-exclude`"
            }
            // Saved as UTF-8, a file still decodes as its encoding declaration says.
            FileErrorKind::Undecodable => {
                "save the file as UTF-8 text and change or remove an encoding declaration (`# -*- coding: ... -*-`) that names another encoding, or exclude the file with `extend-exclude`"
            }
            FileErrorKind::Unreadable | FileErrorKind::ChangedWhileFixing => return None,
        };
        let message = match self.kind {
            FileErrorKind::Undecodable => {
                format!("the file is not text in its encoding: {}", self.message)
            }
            _ => self.message.clone(),
        };
        let (line, column) = self.position.unwrap_or((1, 1));
        let name = heki_env::problem::INVALID_SYNTAX;
        Some(Diagnostic {
            path: self.path.clone(),
            line,
            column,
            span: self.span.unwrap_or(Span { start: 0, end: 0 }),
            qualname: String::new(),
            rule_code: name.to_owned(),
            rule_slug: name.to_owned(),
            target: Default::default(),
            severity: self.severity,
            certainty: Certainty::Exact,
            consequence: None,
            message: message.into(),
            help: Some(help.into()),
            evidence: None,
            blocker: None,
            related: Vec::new(),
            contract_locations: Vec::new(),
            fix: None,
            sites: 1,
            unresolved_sites: Vec::new(),
            fold_key: None,
            open_records: Vec::new(),
            heuristic_reason: None,
            contracts: Vec::new(),
            contract_entries: Vec::new(),
            allowed_examples: Vec::new(),
            group: false,
            key_target: None,
            key_module: None,
            reached: Vec::new(),
            key_qualname: None,
            folded: Vec::new(),
            fails_run_by_config: false,
            baseline_never: false,
            finding: None,
            claim_sinks: Vec::new(),
            takes_report_of: Vec::new(),
        })
    }
}
