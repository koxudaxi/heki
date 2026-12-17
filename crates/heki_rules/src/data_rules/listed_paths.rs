//! `DATA105` (`quoted-git-pathnames`): a line of git's output listing pathnames without `-z`,
//! used as the name of a file.
//!
//! The facts are `heki_effect::data_values::listed`'s: the git commands a function runs or gets
//! the output of from its project calls, the command lines closed where the words are literal,
//! and the uses of a pathname each listing reaches, in the function or in a project function it
//! hands a line to. Each output is reported once, at its first use, and each use once.

use crate::{CheckContext, ModuleUnit};
use heki_ast::text;
use heki_diagnostics::Diagnostic;
use heki_effect::FuncKey;
use heki_effect::data_values::listed::{Found, Listing, Origin, PathUse, Reaches, Root, resolve};

pub(crate) fn run(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled("DATA105", unit) {
        return;
    }
    let summary_of = |k: &FuncKey| cx.index.summary(k);
    for f in &unit.input.ir.functions {
        let key = CheckContext::key(unit, f);
        let Some(facts) = (cx.index.summary(&key)).and_then(|s| s.listed_paths.as_deref()) else {
            continue;
        };
        let mut found: Vec<(&Found<'_>, &(Listing, Origin<'_>))> = Vec::new();
        let uses = resolve(&summary_of, facts, Root::Own).uses;
        found.extend(uses.iter().filter_map(|f| Some((f, f.listing.as_ref()?))));
        found.sort_by_key(|(f, _)| (f.span.start, f.span.end));
        // A use two outputs reach (`ls-files` output joined to `ls-files --others` output) is the
        // first use of both.
        let (mut origins, mut spans) = (Vec::new(), Vec::new());
        for (f, (listing, origin)) in found {
            if origins.contains(&(origin.span, &listing.command)) {
                continue;
            }
            origins.push((origin.span, &listing.command));
            if !spans.contains(&f.span) {
                spans.push(f.span);
                report(cx, unit, &key, f, listing, origin, out);
            }
        }
    }
}

fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    key: &FuncKey,
    found: &Found<'_>,
    listing: &Listing,
    origin: &Origin<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let command = &listing.command;
    let line = cx.line(&unit.input.path, origin.span);
    let origin = match origin.runner {
        Some(runner) => text![
            format!(
                "`{command}` output (run by `{}`, called at line ",
                runner.qualname
            ),
            line,
            ")"
        ],
        None => text![format!("`{command}` output (run at line "), line, ")"],
    };
    let used = match found.reaches {
        Reaches::Use(PathUse::Path) => "is used as a path here".to_owned(),
        Reaches::Use(PathUse::Hashed) => "is kept here as a set member or a dict key".to_owned(),
        Reaches::Use(PathUse::Matched) => "is matched here as a pathname".to_owned(),
        Reaches::Use(PathUse::Member) => "is looked up here among pathnames".to_owned(),
        Reaches::Callee(callee) if callee.qualname.ends_with("comp>") => {
            "is used as a pathname in this comprehension".to_owned()
        }
        Reaches::Callee(callee) => format!(
            "is passed to `{}`, which uses it as a pathname",
            callee.qualname
        ),
    };
    let message = text![
        "a line of ",
        origin,
        format!(
            " {used}: without `-z`, git writes a name holding a byte above 0x7f, `\"`, `\\` or a control character in quotes, its bytes as octal escapes (`\"tests/caf\\303\\251.py\"`), so the line does not name the file"
        )
    ];
    cx.emit(
        out,
        "DATA105",
        unit,
        found.span,
        &key.qualname,
        command.clone(),
        message,
        Some("add `-z` to the git command and split its output on `\"\\0\"`".to_owned()),
        &[],
    );
}
