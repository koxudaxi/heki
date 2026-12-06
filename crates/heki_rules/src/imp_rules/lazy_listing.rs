//! `IMP105` and `IMP106`: a module whose `__getattr__` (PEP 562) serves names lists them by
//! another rule than the hook serves them ([`heki_effect::ProjectDecls::lazy_listing`]).
//! `IMP105`: a list joining the namespace with the table of served names holds a name twice
//! once the name is bound in the module. `IMP106`: the literal `__all__` names what only the
//! hook serves, and no `__dir__` lists it, so `dir()` leaves it out.

use crate::{CheckContext, ModuleUnit};
use heki_diagnostics::Diagnostic;

/// `IMP105` and `IMP106` (opt-in, exact) for the module of `unit`.
pub(crate) fn imp105_imp106(
    cx: &CheckContext<'_>,
    unit: &ModuleUnit<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let twice = cx.selection.is_enabled("IMP105");
    let missing = cx.selection.is_enabled("IMP106");
    if !twice && !missing {
        return;
    }
    let module = unit.input.module_name.as_str();
    let Some(m) = cx.decls.module(module) else {
        return;
    };
    let Some(lazy) = cx.decls.lazy_listing(m) else {
        return;
    };
    let served = |name: &str| lazy.served.iter().any(|s| s == name);
    // Importing a submodule binds its name in the package, and no package lists its submodules
    // before they are imported.
    let submodule =
        |name: &str| m.is_package && cx.decls.module(&format!("{module}.{name}")).is_some();
    for listing in lazy.listing.listings.iter().filter(|_| twice) {
        let kept = |name: &&str| {
            !(listing.dropped_prefixes.iter()).any(|prefix| name.starts_with(prefix.as_str()))
        };
        let bound: Vec<&str> = (lazy.table_names(m, &listing.table).into_iter())
            .filter(kept)
            .filter(|name| (served(name) && lazy.listing.binds_served) || submodule(name))
            .collect();
        let Some(first) = bound.first() else {
            continue;
        };
        let how = if submodule(first) {
            "importing the submodule binds it in the package"
        } else {
            "`__getattr__` binds it in the module when it serves it"
        };
        let message = format!(
            "`{}` returns `globals()` and `{}` joined as a list, which lists `{first}` twice once \
             it has been read: {how}",
            listing.function, listing.table,
        );
        let help = "keep one table of the lazy names and list `{*globals(), *table}` as a set, \
            so each name is listed once";
        cx.emit(
            out,
            "IMP105",
            unit,
            listing.span,
            &listing.function,
            format!("{module}.{first}"),
            message,
            Some(help.to_owned()),
            &[],
        );
    }
    let (Some(span), Some(all)) = (lazy.listing.all, m.exports.as_deref()) else {
        return;
    };
    if !missing || lazy.listing.warns || m.binds("__dir__") {
        return;
    }
    let unbound = |name: &str| !m.binds(name) || m.type_checking_only.contains(name);
    let names: Vec<&str> = (all.iter().map(String::as_str))
        .filter(|name| served(name) && unbound(name) && !submodule(name))
        .collect();
    let Some(first) = names.first() else {
        return;
    };
    let listed = names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    let message = format!(
        "`__all__` lists {listed}, which only `__getattr__` serves, and the module has no \
         `__dir__`: `dir()` of the module leaves them out"
    );
    let help = "define `__dir__` returning the module's names and the lazy table as a set \
        (`sorted({*globals(), *table})`), reading the one table `__getattr__` reads";
    cx.emit(
        out,
        "IMP106",
        unit,
        span,
        "<module>",
        format!("{module}.{first}"),
        message,
        Some(help.to_owned()),
        &[],
    );
}
