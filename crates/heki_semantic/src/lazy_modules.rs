//! Reading the module-level `__lazy_modules__` list (PEP 810).

use heki_ast::raw_ast::{self as ast, Expr};

/// The module global listing the modules whose imports are lazy (PEP 810).
pub(crate) const LAZY_MODULES: &str = "__lazy_modules__";

/// The entries of a dict display whose every key is a string literal, by key.
pub(crate) fn string_keyed_entries(value: &Expr) -> Option<Vec<(&str, &Expr)>> {
    let Expr::Dict(d) = value else {
        return None;
    };
    (d.items.iter())
        .map(|item| match &item.key {
            Some(Expr::StringLiteral(k)) => Some((k.value.to_str(), &item.value)),
            _ => None,
        })
        .collect()
}

/// What the module's own name globals hold when it is imported, and whether the builtin
/// constructors are the builtins, for reading a `__lazy_modules__` value.
pub(crate) struct LazyNames {
    /// `__spec__.parent` and `__package__`: `""` for a top-level module.
    pub(crate) package: Option<String>,
    /// `__name__`.
    pub(crate) name: Option<String>,
    /// `frozenset`, `set`, `tuple` and `list` are not rebound by the module.
    pub(crate) builtins: bool,
}

/// The strings of a list, tuple, or set display, or of a `frozenset` / `set` / `tuple` /
/// `list` call on one, whose elements are string expressions ([`lazy_string`]).
pub(crate) fn string_literals(value: &Expr, names: &LazyNames) -> Option<Vec<String>> {
    let elts = match value {
        Expr::List(l) => &l.elts,
        Expr::Tuple(t) => &t.elts,
        Expr::Set(s) => &s.elts,
        Expr::Call(c) if names.builtins && c.arguments.keywords.is_empty() => {
            let Expr::Name(f) = &*c.func else {
                return None;
            };
            if !matches!(f.id.as_str(), "frozenset" | "set" | "tuple" | "list") {
                return None;
            }
            return match &*c.arguments.args {
                [] => Some(Vec::new()),
                [one] if !matches!(one, Expr::Call(_)) => string_literals(one, names),
                _ => None,
            };
        }
        _ => return None,
    };
    elts.iter().map(|e| lazy_string(e, names)).collect()
}

/// The value of a string expression a module can know when it is imported: literals, the
/// module's name globals, f-strings of those, and `+` of them.
pub(crate) fn lazy_string(expr: &Expr, names: &LazyNames) -> Option<String> {
    match expr {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        Expr::Name(n) => match n.id.as_str() {
            "__name__" => names.name.clone(),
            "__package__" => names.package.clone(),
            _ => None,
        },
        Expr::Attribute(a) if a.attr.as_str() == "parent" => {
            matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "__spec__")
                .then(|| names.package.clone())?
        }
        Expr::BinOp(b) if b.op == ast::Operator::Add => {
            Some(lazy_string(&b.left, names)? + &lazy_string(&b.right, names)?)
        }
        Expr::FString(_) => heki_ast::fstring_known(expr, |field| lazy_string(field, names))
            .and_then(|(text, whole)| whole.then_some(text)),
        _ => None,
    }
}
