//! The reports of the files that do not parse or decode (`invalid-syntax`), and what such files
//! may do when Python runs them.

use super::{FileError, FileErrorKind, ProjectEnv, display_path};
use heki_ast::SourceError;
use heki_diagnostics::Diagnostic;
use heki_env::Severity;
use heki_env::problem::INVALID_SYNTAX;
use std::path::{Path, PathBuf};

impl<C> ProjectEnv<C> {
    /// `error` with the severity its report has in this project.
    pub(super) fn graded(&self, mut error: FileError) -> FileError {
        if error.kind.is_report() {
            error.severity = crate::severity::of_invalid_syntax(&self.cfg.lint);
        }
        error
    }

    /// The report of the file of `error` in this project ([`FileError::diagnostic`]).
    pub fn file_report(&self, error: &FileError) -> Option<Diagnostic> {
        self.graded(error.clone()).diagnostic()
    }
}

impl FileErrorKind {
    /// What kept a file from being read: `cause`, as [`heki_ast::read_source`] gives it.
    fn of(cause: &std::io::Error) -> Self {
        let source = (cause.get_ref()).and_then(|e| e.downcast_ref::<SourceError>());
        match source {
            Some(SourceError::Unsupported(_)) => Self::UnreadEncoding,
            _ if cause.kind() == std::io::ErrorKind::InvalidData => Self::Undecodable,
            _ => Self::Unreadable,
        }
    }
}

impl FileError {
    /// Whether the file may patch `builtins` when it runs ([`super::runtime_patches_builtins`]):
    /// heki cannot tell what it does, and Python may run it. Python refuses a file that does not
    /// parse or is not text in its encoding as heki does.
    pub fn may_patch_builtins(&self) -> bool {
        matches!(
            self.kind,
            FileErrorKind::Unreadable | FileErrorKind::UnreadEncoding
        ) && !heki_effect::is_stub(&self.path)
    }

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

    /// A read error of the file at `path` ([`FileErrorKind::of`]).
    pub fn unreadable(path: &Path, cause: &std::io::Error) -> Self {
        Self::new(
            display_path(path),
            FileErrorKind::of(cause),
            cause.to_string(),
        )
    }

    /// The report of a file that does not parse or decode: an exact report of no rule
    /// ([`heki_env::problem::INVALID_SYNTAX`]), at the first syntax error, or at the start of a
    /// file that is not text in its encoding, as Python sees both. A Ratchet baseline records it
    /// by the file, so data kept broken on purpose can be recorded and a module that breaks
    /// later is a new report. `None` for a file that cannot be read or changed while fixing:
    /// the run failed there.
    pub fn diagnostic(&self) -> Option<Diagnostic> {
        let help = match self.kind {
            FileErrorKind::Syntax => "fix the syntax error",
            // Saved as UTF-8, a file still decodes as its encoding declaration says.
            FileErrorKind::Undecodable | FileErrorKind::UnreadEncoding => {
                "save the file as UTF-8 text and change or remove an encoding declaration (`# -*- coding: ... -*-`) that names another encoding"
            }
            FileErrorKind::Unreadable | FileErrorKind::ChangedWhileFixing => return None,
        };
        let message = match self.kind {
            FileErrorKind::Undecodable | FileErrorKind::UnreadEncoding => {
                format!("the file is not text in its encoding: {}", self.message)
            }
            _ => self.message.clone(),
        };
        let at = (self.path.clone(), self.position.unwrap_or((1, 1)));
        let report = Diagnostic::of_no_rule(INVALID_SYNTAX, at, self.severity, &message);
        Some(Diagnostic {
            span: self.span.unwrap_or(report.span),
            help: Some(help.into()),
            ..report
        })
    }
}
