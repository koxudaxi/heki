//! `IMP104` development code imported by package code: each import that runs (in the module
//! body, lazily, or in a function) of a module of the package the project distributes, whose
//! module is development code: a test module outside the package's tree or, in a src layout, a
//! module outside the source roots, or one setuptools does not ship by `packages.find`. One
//! report per function and module imported, at its first import: the names of one `from`
//! statement are one import. An import under
//! `if __name__ == "__main__":` runs only when the module runs as a script, never in an
//! installation's imports, and gives none. Which module an import loads is decided by
//! `heki_effect::imports`, and which kind of code a module is by `heki_effect::code_kind`. A
//! report is exact when the project's build is one heki reads ([`Distribution`]: premises
//! "Package code" and "Development code"), importing the package module runs the import
//! (premise "Runs on load"), and no code the package may run loads modules dynamically or
//! switches its imports to lazy ones (premise "No dynamic loading").

use super::when_text;
use crate::{CheckContext, ProjectLayout, RuleSelection, premises};
use heki_diagnostics::{Certainty, Diagnostic, OpenRecord};
use heki_effect::ProjectIndex;
use heki_effect::code_kind::{CodeKind, is_test_module};
use heki_effect::imports::{ImportFailure, ImportGraph, ImportSite, ModuleRef, Target, Timing};
use heki_effect::resolver::{Distribution, ProjectDecls};
use heki_env::HekiConfig;
use heki_ir::walk::Answer;
use rustc_hash::FxHashSet;
use std::cell::OnceCell;
use std::path::PathBuf;

const CODE: &str = "IMP104";

/// The project module of development code that the import `site` of a package module loads,
/// when the import runs and no handler gives the package a fallback; `kind` is the kind of code
/// of a project module.
fn development_import(
    site: &ImportSite,
    target: &Target,
    kind: impl Fn(u32) -> CodeKind,
) -> Option<u32> {
    // An open timing is a module-level import heki cannot place between loading the module and
    // the first use of its name, and runs at one of them.
    let runs = site.timing != Answer::Known(Timing::TypeChecking);
    // A handler taking the missing module gives the package a fallback.
    let falls_back = site.handles(ImportFailure::MissingModule);
    let d = (target.certain())
        .and_then(ModuleRef::project)
        .filter(|_| runs && !falls_back)?;
    (kind(d) == CodeKind::Development).then_some(d)
}

/// The files `IMP104` may report in, read off the whole project's imports: the package modules
/// importing development code ([`development_import`]). The tier of a report reads whether any
/// module of the package loads modules dynamically, which every module's imports decide. An
/// import only a script runs (`if __name__ == "__main__":`) counts too: the index does not tell
/// it, and its file is checked again for no report.
pub fn development_import_files(
    selection: &RuleSelection,
    config: &HekiConfig,
    layout: ProjectLayout<'_>,
    index: &ProjectIndex,
    decls: &ProjectDecls,
) -> Vec<PathBuf> {
    if !selection.is_enabled(CODE) {
        return Vec::new();
    }
    let graph = ImportGraph::build(index.files.values(), decls);
    let kind = |m: u32| {
        let module = graph.name(ModuleRef::Project(m));
        layout.code_kind(graph.path(m), module, config, decls)
    };
    let imports_development = |m: u32| {
        (graph.sites(m).into_iter().flatten())
            .any(|(site, target)| development_import(site, target, kind).is_some())
    };
    (0..graph.module_count())
        .filter(|&m| kind(m) == CodeKind::Package && imports_development(m))
        .map(|m| graph.path(m).to_path_buf())
        .collect()
}

/// `IMP104`: the imports of development code that the checked package modules make.
pub(crate) fn imp104(cx: &CheckContext<'_>, out: &mut Vec<Diagnostic>) {
    if !cx.selection.is_enabled(CODE) || cx.units.is_empty() {
        return;
    }
    let checked: FxHashSet<&str> = (cx.units.iter())
        .map(|u| u.input.module_name.as_str())
        .collect();
    // The statements of the checked modules only, as `import-boundaries` resolves them: a check
    // reads the declarations their imports name, and no others.
    let graph = ImportGraph::resolving(cx.index.files.values(), cx.decls, |m| checked.contains(m));
    let layout = cx.layout.expect("the rules run with the project's layout");
    // The build's open premise, the same for every report: packaging metadata that says the
    // project is a distribution, and a build whose shipped files heki reads.
    let build = match &layout.modules.distribution {
        Distribution::Read => (cx.config.build.as_ref().filter(|build| build.package_dir))
            .map(|_| "`[tool.setuptools] package-dir`".to_owned())
            .map(|what| (&premises::UNREAD_BUILD, Some(what))),
        Distribution::Undeclared => Some((&premises::NO_DISTRIBUTION, None)),
        Distribution::Unread(what) => Some((&premises::UNREAD_BUILD, Some(what.clone()))),
    };
    // Whether code the package may run loads modules dynamically, the same for every report:
    // asked over the whole project's graph, once, by the first report whose tier needs it.
    let dynamic = OnceCell::new();
    let loads_dynamically = || {
        *dynamic.get_or_init(|| {
            let project = super::project_graph(cx);
            super::package_loads_dynamically(&project, &super::package_modules(cx, &project))
        })
    };
    // The checked package modules, each with its unit; a module several files define is
    // checked in its owner.
    let packages = (cx.units.iter()).filter_map(|unit| {
        let module = unit.input.module_name.as_str();
        let m = graph.module(module)?;
        let owner = graph.path(m) == unit.input.path.as_path();
        (owner && cx.code_kind(&unit.input.path, module) == CodeKind::Package)
            .then_some((unit, module, m))
    });
    for (unit, module, m) in packages {
        let mut reported: FxHashSet<(&str, u32)> = FxHashSet::default();
        let kind = |d: u32| cx.code_kind(graph.path(d), graph.name(ModuleRef::Project(d)));
        for (site, target) in graph.sites(m).into_iter().flatten() {
            if unit.input.semantic.in_main_guard(site.span.start) {
                continue;
            }
            let Some(d) = development_import(site, target, kind) else {
                continue;
            };
            if !reported.insert((site.qualname.as_str(), d)) {
                continue;
            }
            let (imported, path) = (graph.name(ModuleRef::Project(d)), graph.path(d));
            let rel = cx.rel_path(path);
            let found = (cx.config.declared.as_ref()).is_some_and(|d| d.packages_find.is_some());
            let place = if is_test_module(&rel, &cx.config.test_files) {
                "test code outside the package"
            } else if found {
                "a module outside the packages setuptools finds"
            } else {
                "a module outside the source roots"
            };
            let message = format!(
                "`{}` imports `{imported}`{}, {place} (`{rel}`) that the installed package does \
                 not include",
                site.qualname,
                when_text(site, Some(module)),
            );
            let help = "move what the package needs from it into the package, or import it only \
                from tests and development scripts";
            if let Some(d) = cx.emit(
                out,
                CODE,
                unit,
                site.span,
                &site.qualname,
                imported.to_owned(),
                message,
                Some(help.to_owned()),
                &[],
            ) {
                let on_load = site.always_imports_leaving(ImportFailure::MissingModule);
                let others_established = on_load && build.is_none();
                let dynamic = (others_established || cx.open_premises) && loads_dynamically();
                let tier = premises::tier(CODE, others_established && !dynamic);
                d.certainty = tier.at_most(d.certainty);
                if cx.open_premises && tier == Certainty::Heuristic {
                    let build =
                        (build.iter()).map(|(cause, what)| cause.open_at(None, what.clone()));
                    let load = (!on_load).then(|| premises::NOT_RUN_ON_LOAD.open_at(None, None));
                    let dynamic =
                        dynamic.then(|| premises::MAY_LOAD_DYNAMICALLY.open_at(None, None));
                    d.open_records = (build.chain(load).chain(dynamic))
                        .map(OpenRecord::from)
                        .collect();
                }
            }
        }
    }
}
