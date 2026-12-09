//! `MUT121` (`restored-attribute-unset`, opt-in, heuristic until certified): an instance built
//! without its `__init__` (rebuilt by pickle or copy from a state, or made by `cls.__new__(cls)`)
//! lacks an attribute `__init__` stores, nothing stores it later, and a method reads it: the read
//! raises `AttributeError` once the method runs on such an instance.
//!
//! The premises P1-P5 (the attribute, the path, no later store, no default, the copy and pickle
//! protocol reaching the path) are decided in `heki_effect::ProjectDecls::unset_attributes` over
//! the declarations. P6, the read, is decided here: the first `self.x` in source order in a
//! method of the class that `__init__` does not call, outside the restore and copy methods, in a
//! method with no `except` clause and no string constant naming the attribute (`hasattr(self,
//! "x")`, `getattr(self, "x", None)`).

use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_ast::text;
use heki_ast::text::Text;
use heki_diagnostics::Diagnostic;
use heki_effect::{RestoredBy, UnsetPath};
use heki_ir::walk::{Budget, FnShape, Visit, reach};
use heki_ir::{InstKind, IrFunction};
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};

const CODE: &str = "MUT121";

/// Methods that run before the object is one (`__init__`), on the original object
/// (`__getstate__`, `__copy__`, `__deepcopy__`), or that are the restore itself.
const NOT_READERS: &[&str] = &[
    "__init__",
    "__post_init__",
    "__new__",
    "__getstate__",
    "__setstate__",
    "__copy__",
    "__deepcopy__",
];

pub(crate) fn mut121(cx: &CheckContext<'_>, unit: &ModuleUnit<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.enabled(CODE, unit) {
        return;
    }
    let mut by_class: BTreeMap<&str, Vec<&IrFunction>> = BTreeMap::new();
    for f in unit.input.ir.functions.iter().filter(|f| !f.is_class_body) {
        if let Some(class) = &f.owner_class_qualname {
            by_class.entry(class).or_default().push(f);
        }
    }
    for (qualname, methods) in by_class {
        let class = format!("{}.{qualname}", unit.input.module_name);
        let paths = cx.decls.unset_attributes(&class);
        if paths.is_empty() {
            continue;
        }
        let wanted: BTreeSet<&str> = paths
            .iter()
            .flat_map(|(_, a)| a)
            .map(String::as_str)
            .collect();
        let reads = first_reads(&methods, &wanted);
        let short = qualname.rsplit('.').next().unwrap_or(qualname);
        for (path, attrs) in &paths {
            for attr in attrs {
                if let Some(&(method, span)) = reads.get(attr.as_str()) {
                    report(cx, unit, short, path, attr, method, span, out);
                }
            }
        }
    }
}

/// The methods `__init__` and `__post_init__` call through `self`, and those they call in turn
/// (the two themselves included): a walk over the method names, each visited once.
fn init_closure<'f>(methods: &[&'f IrFunction]) -> BTreeSet<&'f str> {
    let mut by_name: FxHashMap<&str, Vec<&IrFunction>> = FxHashMap::default();
    for &f in methods {
        by_name.entry(f.name.as_str()).or_default().push(f);
    }
    let calls = |name: &'f str, out: &mut Vec<&'f str>| {
        for f in by_name.get(name).into_iter().flatten() {
            out.extend(self_calls(f));
        }
    };
    let mut closure: BTreeSet<&str> = BTreeSet::new();
    // The budget is unmetered (each name is visited once, so the walk is linear in the class's
    // methods), so the walk is never open; open, it would have found less.
    let budget = Budget::unmetered("mut121::init_closure");
    let _ = reach(&budget, ["__init__", "__post_init__"], calls, |name| {
        closure.insert(name);
        Visit::<()>::Expand
    })
    .open_means(None);
    closure
}

/// The names of the methods `f` calls through its first parameter.
fn self_calls(f: &IrFunction) -> Vec<&str> {
    let this = f.params.first().map(|p| p.var);
    let shape = FnShape::new(f);
    (f.blocks.iter().flat_map(|b| &b.insts))
        .filter_map(|i| match &i.kind {
            InstKind::MethodCall { recv, method, .. } if Some(shape.copy_root(*recv)) == this => {
                Some(method.as_str())
            }
            _ => None,
        })
        .collect()
}

/// By attribute of `wanted`, the method and the span of the first read of it through `self` in
/// source order (P6).
fn first_reads<'f>(
    methods: &[&'f IrFunction],
    wanted: &BTreeSet<&str>,
) -> BTreeMap<&'f str, (&'f IrFunction, Span)> {
    let closure = init_closure(methods);
    let mut reads: BTreeMap<&str, Vec<(&IrFunction, Span)>> = BTreeMap::new();
    for &f in methods {
        let static_or_class = f
            .decorators
            .iter()
            .any(|d| d == "staticmethod" || d == "classmethod");
        let this = f.params.first().map(|p| p.var);
        if static_or_class
            || NOT_READERS.contains(&f.name.as_str())
            || closure.contains(f.name.as_str())
        {
            continue;
        }
        let insts: Vec<_> = f.blocks.iter().flat_map(|b| &b.insts).collect();
        if insts
            .iter()
            .any(|i| matches!(i.kind, InstKind::CatchException { .. }))
        {
            continue;
        }
        let shape = FnShape::new(f);
        let named: BTreeSet<&str> = (insts.iter())
            .filter_map(|i| shape.str_const(i.kind.dst()?))
            .collect();
        for i in &insts {
            let InstKind::AttrLoad { obj, attr, .. } = &i.kind else {
                continue;
            };
            let attr = attr.as_str();
            if Some(shape.copy_root(*obj)) != this || !wanted.contains(attr) || named.contains(attr)
            {
                continue;
            }
            reads.entry(attr).or_default().push((f, i.span));
        }
    }
    (reads.into_iter())
        .filter_map(|(attr, at)| Some((attr, at.into_iter().min_by_key(|(_, s)| s.start)?)))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn report(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    class: &str,
    path: &UnsetPath,
    attr: &str,
    method: &IrFunction,
    span: Span,
    out: &mut Vec<Diagnostic>,
) {
    let short = |fqn: &str| fqn.rsplit('.').next().unwrap_or(fqn).to_owned();
    let (built, why, help) = match path {
        UnsetPath::Restore { by, copies } => {
            let built = if *copies {
                format!("a copied or unpickled `{class}`")
            } else {
                format!("an unpickled `{class}`")
            };
            let why = match by {
                RestoredBy::SetState(c) => format!("`{}.__setstate__` does not set it", short(c)),
                RestoredBy::GetState(c) => format!(
                    "`{}.__getstate__` leaves it out of the state, and the default restore only updates `__dict__`",
                    short(c)
                ),
            };
            let why = Text::from(why);
            (
                built,
                why,
                "set the attribute in `__setstate__` (or keep it in the state), or give the class a default",
            )
        }
        UnsetPath::Site { function, span } => (
            format!("a `{class}` made by `{function}`"),
            text![
                format!("`{function}` makes it with `__new__` at line "),
                cx.line(&unit.input.path, *span),
                " and does not set it"
            ],
            "set the attribute on the new object before it is handed on, or build it through `__init__`",
        ),
    };
    cx.emit(
        out,
        CODE,
        unit,
        span,
        &method.qualname,
        format!("{class}.{attr}"),
        text![
            format!("{built} has no `{attr}`: "),
            why,
            format!(
                ", and nothing sets it later. `{}` reads it, which raises AttributeError on such an instance",
                method.name
            )
        ],
        Some(help.to_owned()),
        &[],
    );
}
