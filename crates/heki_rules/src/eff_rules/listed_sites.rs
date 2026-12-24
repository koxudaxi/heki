//! The places a report of an effect boundary lists because heki cannot judge them.

use super::Found;
use heki_ast::Span;
use heki_diagnostics::{
    ReadAccess, UnresolvedCall, UnresolvedRead, UnresolvedSite, UnresolvedWrite,
};
use std::path::PathBuf;

/// A site a report lists, at `span` of `path`: its line and column are rendered with the report.
pub(super) struct Listed {
    pub path: PathBuf,
    pub span: Span,
    /// The function holding the site, by fully qualified name.
    pub function: String,
    pub what: ListedWhat,
}

pub(super) enum ListedWhat {
    Call {
        callee: Option<String>,
        reason: &'static str,
        parameter: Option<String>,
    },
    Write {
        attribute: Option<String>,
        kind: &'static str,
    },
    Read {
        attribute: Option<String>,
        kind: &'static str,
    },
}

/// The sites `found` lists ([`Diagnostic::unresolved_sites`]), placed and ordered by place when
/// their report is rendered.
pub(super) fn listed_sites(found: &Found) -> Vec<UnresolvedSite> {
    (found.listed.values())
        .map(|l| {
            let (line, column) = (0, 0);
            let (path, function) = (l.path.clone(), l.function.clone());
            match &l.what {
                ListedWhat::Call {
                    callee,
                    reason,
                    parameter,
                } => UnresolvedSite::Call(UnresolvedCall {
                    path,
                    line,
                    column,
                    function,
                    callee: callee.clone(),
                    reason: (*reason).to_owned(),
                    parameter: parameter.clone(),
                    span: l.span,
                }),
                ListedWhat::Write { attribute, kind } => UnresolvedSite::Write(UnresolvedWrite {
                    path,
                    line,
                    column,
                    function,
                    attribute: attribute.clone(),
                    kind: (*kind).to_owned(),
                    span: l.span,
                }),
                ListedWhat::Read { attribute, kind } => UnresolvedSite::Read(UnresolvedRead {
                    path,
                    line,
                    column,
                    function,
                    attribute: attribute.clone(),
                    kind: (*kind).to_owned(),
                    access: ReadAccess::Read,
                    span: l.span,
                }),
            }
        })
        .collect()
}
