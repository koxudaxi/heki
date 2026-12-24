//! The conditions of a run that are no reports on the analyzed code.

use crate::{Certainty, Diagnostic};
use heki_ast::Span;
use heki_env::Severity;
use std::path::PathBuf;

/// What a [`RunNotice`] is about, as SARIF 2.1.0 tells conditions of a run apart: a condition
/// met while running (3.20.21, `toolExecutionNotifications`), or one of the tool's
/// configuration (3.20.22, `toolConfigurationNotifications`), which is meant for whoever
/// configures heki rather than for the developers of the analyzed code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// A file the run could not read or parse, or an analysis it could not finish.
    Execution,
    /// A baseline update the run refused.
    BaselineUpdate,
    /// An entry of the configuration or of the baseline that a setting judges, named by the
    /// setting (`unmatched-contract-entries`).
    Configuration(&'static str),
}

impl NoticeKind {
    /// Whether the notice is about the configuration or the baseline, not about the run.
    pub(crate) fn is_configuration(self) -> bool {
        matches!(self, Self::Configuration(_))
    }

    /// The `rule_code` of the notice among the reports in JSON output. An unreadable file has
    /// none: its error is on stderr, and the exit code says that the run is incomplete.
    fn code(self) -> Option<&'static str> {
        match self {
            Self::Configuration(setting) => Some(setting),
            Self::BaselineUpdate => Some("baseline-not-updated"),
            Self::Execution => None,
        }
    }
}

/// A condition of the run rather than a report on the analyzed code. An `error` fails the run:
/// GitHub output writes it as an annotation, SARIF as a notification of the run's invocation,
/// which then did not execute successfully, and JSON output as one more report
/// ([`RunNotice::report`]); the text formats leave it to the lines the caller writes to stderr
/// ([`RunNotice::line`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunNotice {
    pub kind: NoticeKind,
    pub level: Severity,
    /// The file the condition is in, when it has one: the analyzed file, or the configuration or
    /// baseline file that holds the entry.
    pub path: Option<PathBuf>,
    /// The 1-based line and byte column in `path`, when the condition has one.
    pub position: Option<(u32, u32)>,
    pub message: String,
}

impl RunNotice {
    /// The notice as one line of the log, `error: <message>`.
    pub fn line(&self) -> String {
        format!("{}: {}", self.level.word(), self.message)
    }

    /// Whether the notice fails the run.
    pub fn fails(&self) -> bool {
        self.level == Severity::Error
    }

    /// The notice as JSON output lists it among the reports: only one that fails the run, so that
    /// an empty array is a run that passed. A notice of no file has an empty path.
    pub fn report(&self) -> Option<Diagnostic> {
        let code = self.kind.code().filter(|_| self.fails())?;
        let path = self.path.clone().unwrap_or_default();
        let at = self.position.unwrap_or((1, 1));
        Some(Diagnostic::of_no_rule(
            code,
            (path, at),
            self.level,
            &self.message,
        ))
    }
}

impl Diagnostic {
    /// An exact report of no rule, named `code`, at a position of a file.
    pub fn of_no_rule(
        code: &str,
        (path, (line, column)): (PathBuf, (u32, u32)),
        severity: Severity,
        message: &str,
    ) -> Self {
        Self {
            path,
            line,
            column,
            span: Span { start: 0, end: 0 },
            qualname: String::new(),
            rule_code: code.to_owned(),
            rule_slug: code.to_owned(),
            target: Default::default(),
            severity,
            certainty: Certainty::Exact,
            consequence: None,
            message: message.into(),
            help: None,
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
        }
    }
}
