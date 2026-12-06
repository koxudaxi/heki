//! `DATA104` (`invalid-regex-pattern`, opt-in): a string literal a library compiles as a regular
//! expression that its engine refuses. The pydantic side: the `pattern` of a field of a model,
//! compiled when the model is built by the engine the model's merged configuration chooses.

use crate::premises::{self, OpenCause};
use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::{Diagnostic, OpenRecord};
use heki_effect::resolver::MergedSetting;
use heki_kb::PatternEngine;

const CODE: &str = "DATA104";

pub(super) fn run(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled(CODE, unit) {
        return;
    }
    let module_name = &unit.input.module_name;
    let module = cx.decls.module(module_name);
    for f in (unit.input.ir.functions.iter()).filter(|f| f.is_class_body) {
        let class = format!("{module_name}.{}", f.qualname);
        let decl = module.and_then(|m| m.classes.get(&f.qualname));
        let members = decl.map(|c| &c.members);
        // A `ClassVar` is no field: pydantic builds no field of it and compiles no pattern.
        let class_var =
            |name: &str| decl.is_some_and(|c| c.class_vars.iter().any(|v| &**v == name));
        for a in f
            .local_annotations
            .iter()
            .filter(|a| !a.target.contains('.') && !class_var(&a.target))
        {
            let start = a.span.start as usize;
            let text = &unit.source[start..a.span.end as usize];
            if !text.contains("pattern") {
                continue;
            }
            for found in heki_ast::keyword_strings(text, "pattern") {
                let (head, rest) = found.callee.split_once('.').unwrap_or((&found.callee, ""));
                // A name the class body binds is no import.
                if members.is_some_and(|m| m.contains(head)) {
                    continue;
                }
                let Some(target) = module.and_then(|m| m.fixed_import(head)) else {
                    continue;
                };
                let symbol = match rest {
                    "" => target.clone(),
                    _ => format!("{target}.{rest}"),
                };
                let Some(row) = cx.kb.pattern_parameter(&symbol) else {
                    continue;
                };
                let PatternEngine::PydanticModel = row.engine;
                let open: &[&'static OpenCause] =
                    match cx.decls.model_regex_engine(&class, &row.model_bases) {
                        MergedSetting::Set(None | Some("rust-regex")) => &[],
                        MergedSetting::Open => &[&premises::CONFIG_UNREAD],
                        // Python's `re`, or a value pydantic refuses when it reads the configuration.
                        MergedSetting::Set(Some(_)) | MergedSetting::NotAModel => continue,
                    };
                let Some(reason) = heki_env::regex::rust_regex_refusal(&found.value) else {
                    continue;
                };
                let span = Span {
                    start: a.span.start + found.at.start,
                    end: a.span.start + found.at.end,
                };
                report(
                    cx,
                    unit,
                    &f.qualname,
                    span,
                    &symbol,
                    &found.value,
                    &reason,
                    open,
                    out,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    class: &str,
    span: Span,
    symbol: &str,
    pattern: &str,
    reason: &str,
    open: &[&'static OpenCause],
    out: &mut Vec<Diagnostic>,
) {
    let message = format!(
        "the pattern `{pattern}` passed to `{symbol}` does not compile in pydantic's default regex \
         engine (Rust's `regex` crate): {reason}; building the model `{class}` raises `SchemaError`"
    );
    let help = "rewrite the pattern, or set `regex_engine=\"python-re\"` in the model's \
                `model_config` if Python's `re` reads it";
    let d = cx
        .emit(
            out,
            CODE,
            unit,
            span,
            class,
            pattern.to_owned(),
            message,
            Some(help.into()),
            &[],
        )
        .expect("`run` checked that DATA104 runs on the unit");
    d.certainty = premises::tier(CODE, open.is_empty()).at_most(d.certainty);
    if cx.open_premises {
        d.open_records = (open.iter())
            .map(|c| OpenRecord::from(c.open_at(None, None)))
            .collect();
    }
}
