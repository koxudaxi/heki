//! The public interface a summary snapshot records (its `api` section), and `IMP107`
//! (`public-api-removed`): a public module, a name a module exports, a public member of an
//! exported class, or a call of a public function that the snapshot records and the project no
//! longer gives or takes.
//!
//! Both read the interface the same way, one module at a time ([`unit_api`]): the names a public
//! module of a distributed package exports ([`ProjectDecls::public_module`]), the public members
//! of each class the module defines under a public path ([`ProjectDecls::public_members`]), and
//! the parameters of each such function ([`Signature`]). Everything is keyed by public path, so a
//! definition that moves between private modules changes nothing.

use super::signature::{self, Break, Signature};
use crate::{CheckContext, ModuleUnit};
use heki_ast::Span;
use heki_diagnostics::Diagnostic;
use heki_effect::code_kind::CodeKind;
use heki_effect::{Asker, FuncKey, ProjectDecls, ProjectIndex, func_qualname};
use heki_ir::{InstKind, IrFunction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The public interface of the project, as `heki snapshot` writes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(deny_unknown_fields)]
pub struct ApiSnapshot {
    /// By public module of a package the project distributes, the public names it exports.
    pub modules: BTreeMap<String, Vec<String>>,
    /// By public path of a class, its public members, those of its project bases included.
    pub classes: BTreeMap<String, Vec<String>>,
    /// By public path of a function or method, its parameters as Python writes them, the
    /// receiver of a method left out and each default written `...`:
    /// `(source, /, mode=..., *, strict=...)`. Left out for a function whose parameters heki
    /// does not know: a decorator may change them, or the module defines it more than once.
    pub functions: BTreeMap<String, String>,
}

/// A class a module defines under a public path ([`UnitApi`]).
struct ClassApi<'u> {
    fqn: String,
    paths: Vec<String>,
    members: Vec<String>,
    /// heki knows every member the class has ([`heki_effect::PublicMembers::decided`]).
    decided: bool,
    body: &'u IrFunction,
}

/// A function a module defines under a public path ([`UnitApi`]).
struct FunctionApi<'u> {
    /// Each public path, with the parameters a call through it binds: `None` when heki does not
    /// know them ([`path_signature`]).
    paths: Vec<(String, Option<Signature>)>,
    def: &'u IrFunction,
}

/// What one module gives of the public interface ([`unit_api`]).
struct UnitApi<'u> {
    /// The names the module exports, when it is a public module, and whether they are all the
    /// names it may export ([`heki_effect::PublicModule::decided`]).
    module: Option<(Vec<String>, bool)>,
    classes: Vec<ClassApi<'u>>,
    functions: Vec<FunctionApi<'u>>,
}

/// The part of the public interface that `unit` defines: nothing for a module of no package the
/// project distributes (`distributed`), or for a test module. A module with a `.pyi` stub is
/// defined by its `.py` file ([`ProjectIndex::file_of`]).
fn unit_api<'u>(
    index: &ProjectIndex,
    decls: &ProjectDecls,
    unit: &'u ModuleUnit<'_>,
    distributed: bool,
) -> UnitApi<'u> {
    let input = &unit.input;
    let mut api = UnitApi {
        module: None,
        classes: Vec::new(),
        functions: Vec::new(),
    };
    if input.test_module || !distributed {
        return api;
    }
    let key = |qualname: &str| FuncKey {
        module: input.module_name.clone(),
        qualname: qualname.to_owned(),
    };
    let defines = |key: &FuncKey| index.file_of_owner(key) == Some(input.path.as_path());
    if defines(&key("<module>")) {
        api.module =
            (decls.public_module(&input.module_name)).map(|m| (m.names.clone(), m.decided));
    }
    let module = decls.module(&input.module_name);
    for f in &input.ir.functions {
        if f.is_module_body {
            continue;
        }
        let key = key(func_qualname(f));
        if !defines(&key) {
            continue;
        }
        let paths = decls.public_paths(&key.fqn());
        if paths.is_empty() {
            continue;
        }
        if f.is_class_body {
            let members = decls.public_members(&key.fqn());
            api.classes.push(ClassApi {
                fqn: key.fqn(),
                paths: paths.to_vec(),
                members: members.names,
                decided: members.decided,
                body: f,
            });
            continue;
        }
        let decl = module
            .and_then(|m| m.functions.get(&key.qualname))
            .filter(|d| {
                decls.binds_call_arguments(d)
                    && !d.definitions_differ
                    && !d.overloaded
                    && !d.is_property
                    && !module.is_some_and(|m| several_objects(m, &key.qualname, &key.fqn()))
                    && !module.is_some_and(|m| rebound_method(m, &key.qualname))
            });
        let paths = (paths.iter())
            .map(|path| {
                let signature = decl.and_then(|d| path_signature(decls, &key, f, d, path));
                (path.clone(), signature)
            })
            .collect();
        api.functions.push(FunctionApi { paths, def: f });
    }
    api
}

/// Whether the module `m` binds its name `name` to another object than `own` on some path (`try:
/// from ._speedups import read` and `except ImportError: def read(...)`,
/// [`heki_effect::ModuleDecls::alias_paths`]). Two `def` statements of one function are one
/// object here: whether their parameters differ is the function's own fact.
fn several_objects(m: &heki_effect::ModuleDecls, name: &str, own: &str) -> bool {
    (m.alias_paths.get(name)).is_some_and(|objects| objects.iter().any(|o| o != own))
}

/// Whether the class body defining the method `qualname` of the module `m` binds its name again
/// to another object made from it (`encode = staticmethod(encode)`,
/// [`heki_effect::ModuleDecls::rebound_definitions`]), whose calls the `def` does not describe.
fn rebound_method(m: &heki_effect::ModuleDecls, qualname: &str) -> bool {
    qualname.contains('.') && m.rebound_definitions.contains(qualname)
}

/// The parameters a call through the public path `path` binds of the function `key` (`f`,
/// declared `d`): those after the receiver for a method, and for a function a class body binds
/// as an attribute (`read = _read`), which binds its first parameter to the instance as a
/// method's unless `staticmethod` wraps it ([`ProjectDecls::member_binds_instance`]). `None`
/// when the module that exports it under the name may bind that name to another object as well
/// ([`several_objects`]), when code may bind the name through the module object
/// ([`ProjectDecls::bound_after_module_body`]) or the member on the class object after its body
/// ([`ProjectDecls::bound_after_class_body`]), or when heki cannot tell whether the class
/// binds the instance.
fn path_signature(
    decls: &ProjectDecls,
    key: &FuncKey,
    f: &IrFunction,
    d: &heki_effect::FunctionDecl,
    path: &str,
) -> Option<Signature> {
    // The exporting module is the longest prefix of the path that names a project module; a
    // dot in the rest names a class's member.
    let (module, rest) = (path.match_indices('.').rev())
        .map(|(i, _)| (&path[..i], &path[i + 1..]))
        .find_map(|(module, rest)| decls.module(module).map(|m| (m, rest)))?;
    let name = rest.split_once('.').map_or(rest, |(name, _)| name);
    if several_objects(module, name, &key.fqn())
        || decls.bound_after_module_body(&module.module_name, name)
    {
        return None;
    }
    // The class whose member the path names.
    let member = (rest.contains('.').then(|| path.rsplit_once('.')).flatten())
        .map(|(class, attr)| (decls.object_named(class, Asker::Production), attr));
    if let Some((class, attr)) = &member
        && decls.bound_after_class_body(class, attr)
    {
        return None;
    }
    let bound = match &member {
        _ if d.is_staticmethod => false,
        _ if d.is_method => true,
        Some((class, attr)) => decls.member_binds_instance(class, attr)?,
        None => false,
    };
    Some(Signature::of(&f.params, usize::from(bound)))
}

impl ApiSnapshot {
    /// The interface `units` define, those of the modules `distributed` accepts.
    pub(super) fn build(
        units: &[ModuleUnit<'_>],
        index: &ProjectIndex,
        decls: &ProjectDecls,
        distributed: impl Fn(&ModuleUnit<'_>) -> bool,
    ) -> Self {
        let mut api = Self::default();
        for unit in units {
            let part = unit_api(index, decls, unit, distributed(unit));
            if let Some((names, _)) = part.module {
                api.modules.insert(unit.input.module_name.clone(), names);
            }
            for class in part.classes {
                for path in class.paths {
                    api.classes.insert(path, class.members.clone());
                }
            }
            for function in part.functions {
                for (path, signature) in function.paths {
                    if let Some(signature) = signature {
                        api.functions.insert(path, signature.text());
                    }
                }
            }
        }
        api
    }

    /// This run's interface, with the entries of `earlier` under a module the run does not
    /// decide (`decides`): the modules, and the classes and functions whose public path a module
    /// of either side holds that the run does not decide.
    pub(super) fn keeping(self, earlier: Self, decides: impl Fn(&str) -> bool) -> Self {
        let modules: BTreeMap<String, Vec<String>> = (earlier.modules.into_iter())
            .filter(|(module, _)| !decides(module))
            .chain(self.modules)
            .collect();
        // Kept when the module the path is exported from, its longest prefix the interface
        // lists, is one the run does not decide.
        let kept = |path: &String| {
            let mut heads = path.match_indices('.').rev().map(|(i, _)| &path[..i]);
            heads
                .find(|head| modules.contains_key(*head))
                .is_some_and(|head| !decides(head))
        };
        let classes = (earlier.classes.into_iter())
            .filter(|(path, _)| kept(path))
            .chain(self.classes)
            .collect();
        let functions = (earlier.functions.into_iter())
            .filter(|(path, _)| kept(path))
            .chain(self.functions)
            .collect();
        Self {
            modules,
            classes,
            functions,
        }
    }
}

const HELP: &str = "restore it for the code that uses it, or, when the change is intended, run \
                    `heki snapshot --write` so that the summary snapshot records the new interface";

/// `IMP107` (default, exact): what the interface the summary snapshot records (`api`) has that
/// the project no longer gives, reported in the module that lost it.
pub(crate) fn imp107(cx: &CheckContext<'_>, api: &ApiSnapshot, out: &mut Vec<Diagnostic>) {
    for unit in cx.units {
        if !cx.enabled("IMP107", unit) {
            continue;
        }
        let distributed = cx.code_kind(&unit.input.path, &unit.input.module_name);
        let now = unit_api(cx.index, cx.decls, unit, distributed == CodeKind::Package);
        if now.module.is_some() {
            modules_gone(cx, api, unit, out);
        }
        names_gone(cx, api, unit, &now, out);
        members_gone(cx, api, unit, &now, out);
        calls_broken(cx, api, unit, &now, out);
    }
}

/// The public modules of `api` below the package of `unit` that the project no longer has,
/// reported at the top of the package's `__init__.py`: each one whose closest module of the
/// project above it is the package, when no gone module between them is recorded (a module
/// below a gone module is the gone module's report). A run over part of the project reports a
/// module only when its paths cover the module's file.
fn modules_gone(
    cx: &CheckContext<'_>,
    api: &ApiSnapshot,
    unit: &ModuleUnit<'_>,
    out: &mut Vec<Diagnostic>,
) {
    if !unit.input.is_package {
        return;
    }
    let package = unit.input.module_name.as_str();
    let dir = (unit.input.rel_path.rsplit_once('/')).map_or("", |(dir, _)| dir);
    let prefix = format!("{package}.");
    let below = (api.modules.range(prefix.clone()..)).take_while(|(m, _)| m.starts_with(&prefix));
    for (module, _) in below {
        if cx.decls.module(module).is_some() {
            continue;
        }
        let rest = &module[prefix.len()..];
        let between = rest
            .match_indices('.')
            .map(|(i, _)| &module[..prefix.len() + i]);
        if between
            .into_iter()
            .any(|m| api.modules.contains_key(m) || cx.decls.module(m).is_some())
        {
            continue;
        }
        let file = format!("{dir}/{}", rest.replace('.', "/"));
        let file = file.trim_start_matches('/');
        if !cx.covers(&format!("{file}.py")) || !cx.covers(&format!("{file}/__init__.py")) {
            continue;
        }
        cx.emit(
            out,
            "IMP107",
            unit,
            Span::default(),
            "",
            module.as_str(),
            format!("the public module `{module}`, which the summary snapshot records, is gone"),
            Some(HELP.to_owned()),
            &[],
        );
    }
}

/// The names `api` records for the module of `unit` that it no longer exports, when heki knows
/// every name it exports ([`heki_effect::PublicModule::decided`]) and no code may bind the name
/// through the module object ([`ProjectDecls::bound_after_module_body`]): reported at the
/// statement binding its `__all__`, or at the top of the module.
fn names_gone(
    cx: &CheckContext<'_>,
    api: &ApiSnapshot,
    unit: &ModuleUnit<'_>,
    now: &UnitApi<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let module = unit.input.module_name.as_str();
    let (Some(recorded), Some((names, true))) = (api.modules.get(module), &now.module) else {
        return;
    };
    let ir = unit.input.ir;
    let body = ir.function(ir.module_fn);
    let all = (body.blocks.iter().flat_map(|b| &b.insts)).find_map(|i| match &i.kind {
        InstKind::StoreGlobal { name, .. } if name == "__all__" => Some(i.span),
        _ => None,
    });
    let lost = (recorded.iter()).filter(|n| {
        names.binary_search(n).is_err() && !cx.decls.bound_after_module_body(module, n)
    });
    for name in lost {
        cx.emit(
            out,
            "IMP107",
            unit,
            all.unwrap_or_default(),
            "",
            format!("{module}.{name}"),
            format!("`{module}` no longer exports `{name}`, which the summary snapshot records"),
            Some(HELP.to_owned()),
            &[],
        );
    }
}

/// The public members `api` records for each class `unit` defines under a public path that the
/// class no longer has, when heki knows every member it has
/// ([`heki_effect::PublicMembers::decided`]) and no code may bind it on the class after its body
/// ([`ProjectDecls::bound_after_class_body`]): reported at the `class` statement. A special
/// method is never reported: `object` gives most of them.
fn members_gone(
    cx: &CheckContext<'_>,
    api: &ApiSnapshot,
    unit: &ModuleUnit<'_>,
    now: &UnitApi<'_>,
    out: &mut Vec<Diagnostic>,
) {
    for class in now.classes.iter().filter(|c| c.decided) {
        // One report per member, under the first public path that records it.
        let mut gone: BTreeMap<&str, &str> = BTreeMap::new();
        for path in &class.paths {
            let Some(recorded) = api.classes.get(path) else {
                continue;
            };
            let stored_elsewhere = |m: &str| cx.decls.bound_after_class_body(&class.fqn, m);
            let lost = (recorded.iter())
                .filter(|m| !(m.starts_with("__") && m.ends_with("__")))
                .filter(|m| class.members.binary_search(m).is_err() && !stored_elsewhere(m));
            for member in lost {
                gone.entry(member).or_insert(path);
            }
        }
        for (member, path) in gone {
            cx.emit(
                out,
                "IMP107",
                unit,
                class.body.span,
                func_qualname(class.body),
                format!("{path}.{member}"),
                format!(
                    "`{path}` no longer has the public member `{member}`, which the summary \
                     snapshot records"
                ),
                Some(HELP.to_owned()),
                &[],
            );
        }
    }
}

/// The public functions `unit` defines whose parameters no longer take every call the
/// parameters the snapshot records took ([`signature::breaks`]): one report at the `def` line,
/// naming every change from the record of the first public path that has one.
fn calls_broken(
    cx: &CheckContext<'_>,
    api: &ApiSnapshot,
    unit: &ModuleUnit<'_>,
    now: &UnitApi<'_>,
    out: &mut Vec<Diagnostic>,
) {
    for function in &now.functions {
        let broken = function.paths.iter().find_map(|(path, signature)| {
            let before = Signature::parse(api.functions.get(path)?)?;
            let breaks = signature::breaks(&before, signature.as_ref()?);
            (!breaks.is_empty()).then_some((path, before, breaks))
        });
        let Some((path, before, breaks)) = broken else {
            continue;
        };
        let changes: Vec<String> = breaks.iter().map(Break::describe).collect();
        let target: Vec<String> = breaks.iter().map(Break::key).collect();
        cx.emit(
            out,
            "IMP107",
            unit,
            function.def.span,
            func_qualname(function.def),
            format!("{path}|{}", target.join(",")),
            format!(
                "a call `{path}{}` took, as the summary snapshot records it, fails or binds \
                 other parameters now: {}",
                before.text(),
                changes.join(", ")
            ),
            Some(HELP.to_owned()),
            &[],
        );
    }
}
