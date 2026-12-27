//! The module names and relative paths a module passes to what loads modules and opens files.

mod file_paths;

use crate::SemanticModel;
use crate::module_loads::ByName;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Operator, Stmt};
use heki_ast::{
    ParsedModule, Ranged, Span, TextRange, dotted_name, fstring_head, fstring_known, is_dotted_name,
};
use heki_env::pytest_plugins::PATCH_METHODS;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// What a [`LoadHint`] is passed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LoadKind {
    /// `importlib.import_module(...)`, `importlib.__import__(...)` or `__import__(...)`: the text
    /// is a module name, with the dots of a relative one.
    Import,
    /// `open(...)` or `io.open(...)`, to read or to write: the text is a path.
    Open,
    /// `pathlib.Path(...)`, with what `/` and `.joinpath(...)` add to it: the text is a path.
    Path,
    /// `importlib.resources` (or its backport `importlib_resources`): `files(...)` with what `/`
    /// and `.joinpath(...)` add to it, or a function that takes a package and names in it
    /// (`read_text("pkg", "data.txt")`). The text is a path in the package.
    Resource,
    /// A path made from `__file__`: `Path(__file__).parent / "data"`, or `HERE / "data"` with
    /// `HERE = os.path.dirname(__file__)`. The text is a path from the folder of the module's
    /// file, with `..` in front only. That folder (the empty text) or one above it (`..`) is
    /// listed where it is used in another way (`HERE.glob("*.json")`), which may read anything in
    /// it.
    ///
    /// Whatever else becomes of `__file__` gives an empty [`HintText::Prefix`]: the module may
    /// name any file, most often one below its folder (`HERE / name`, `load(__file__, "a.csv")`).
    /// Only what reads the file itself or its name gives none (`Path(__file__).read_text()`).
    PathFromFile,
    /// `unittest.mock.patch(...)`, `patch.dict(...)`, `patch.multiple(...)`, and the methods of
    /// `monkeypatch` and `mocker` that replace what a string names. The text is a dotted name: a
    /// module, which is the longest start of it that names one, and what is replaced in it (for
    /// `patch.multiple` it may be the module alone).
    /// `patch.object` is none of them: it takes the object, and raises a `TypeError` for a string.
    PatchTarget,
}

/// The text a call passes, as far as it is written in the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HintText {
    /// All of it.
    Literal(String),
    /// What it starts with: the text of an f-string before its first field, or the parts of a path
    /// before one that is no literal (`data/` of `Path("data") / name`). Empty only for a
    /// [`LoadKind::PathFromFile`] that is not known.
    Prefix(String),
}

/// A module name or a relative path a call passes as a literal ([`SemanticModel::load_hints`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LoadHint {
    pub kind: LoadKind,
    /// The call, or the whole expression that joins a path from it (`Path("a") / "b"`).
    pub span: Span,
    pub text: HintText,
    /// The package the text is relative to, where the call names it by a literal: the `package`
    /// of `import_module(".a", package="pkg")`, the first argument of `files("pkg")`. `None` for
    /// a call without one and for one that passes anything else (`__package__`).
    pub anchor: Option<String>,
}

/// The functions that take a module name or a path, by kind.
const FUNCTIONS: [(&str, LoadKind); 23] = [
    ("builtins.__import__", LoadKind::Import),
    ("importlib.__import__", LoadKind::Import),
    ("importlib.import_module", LoadKind::Import),
    ("builtins.open", LoadKind::Open),
    ("io.open", LoadKind::Open),
    ("pathlib.Path", LoadKind::Path),
    ("importlib.resources.files", LoadKind::Resource),
    ("importlib.resources.is_resource", LoadKind::Resource),
    ("importlib.resources.open_binary", LoadKind::Resource),
    ("importlib.resources.open_text", LoadKind::Resource),
    ("importlib.resources.path", LoadKind::Resource),
    ("importlib.resources.read_binary", LoadKind::Resource),
    ("importlib.resources.read_text", LoadKind::Resource),
    ("builtins.str", LoadKind::PathFromFile),
    ("os.path.abspath", LoadKind::PathFromFile),
    ("os.path.basename", LoadKind::PathFromFile),
    ("os.path.dirname", LoadKind::PathFromFile),
    ("os.path.join", LoadKind::PathFromFile),
    ("os.path.normpath", LoadKind::PathFromFile),
    ("os.path.realpath", LoadKind::PathFromFile),
    ("unittest.mock.patch", LoadKind::PatchTarget),
    ("unittest.mock.patch.dict", LoadKind::PatchTarget),
    ("unittest.mock.patch.multiple", LoadKind::PatchTarget),
];

impl SemanticModel {
    /// The module names and relative paths `module`, the module the model was built from, passes
    /// as string literals to the calls of [`LoadKind`], by position. Computed by a walk over the
    /// module, which takes more stack the deeper the code is nested, as
    /// [`crate::analyze_module`] does.
    ///
    /// A hint names a dependency that may be there. It does not prove that the module or file is
    /// loaded, or that it exists: the call may not run, `Path("a")` opens nothing, a relative path
    /// depends on the working directory, and a program can change it. No scopes are resolved, so
    /// that a call is listed too often rather than missed: `open` and `__import__` count wherever
    /// they are called, and every other function by each name an import anywhere in the module
    /// binds it or its module to. A name that is bound to something else as well can give a hint
    /// that is none. A name or an attribute (`HERE`, `self.here`) that an assignment anywhere in
    /// the module binds to a path made from `__file__` counts as that path; where assignments give
    /// it several, as one that is not known.
    ///
    /// No hint does not prove that nothing is loaded. Left out are calls by any other name (`load =
    /// import_module`, a name from `import *`, one another module hands on), texts that do not
    /// start with a literal or an f-string that does (`"a" + name`, `os.path.join("a", name)`),
    /// paths that are absolute on Linux, macOS or Windows, `__import__` with a `level`, and code
    /// under `if TYPE_CHECKING:`; and what becomes of a path that is handed on (`load(HERE / "a",
    /// ".json")`), or that another module takes from this one.
    pub fn load_hints(&self, module: &ParsedModule) -> Vec<LoadHint> {
        let mut found = Vec::new();
        self.visit_places(module, |place| {
            if let Place::Call(call) = place {
                found.extend(hint(call));
            }
        });
        let mut reads = self.scopes.iter().flat_map(|scope| &scope.reads);
        if reads.any(|(name, _)| name == file_paths::OWN_FILE) {
            found.extend(file_paths::hints(Functions::of(self), module));
        }
        found.sort_by_key(|hint| hint.span);
        let mut listed = FxHashSet::default();
        found.retain(|hint| !self.in_type_checking(hint.span.start) && listed.insert(hint.clone()));
        found
    }

    /// Calls `read` with every [`Place`] of `module`, one before those inside it.
    pub(crate) fn visit_places<'a>(&self, module: &'a ParsedModule, read: impl FnMut(Place<'a>)) {
        let functions = Functions::of(self);
        Places { functions, read }.visit_body(module.suite());
    }
}

/// The names that may lead to one of [`FUNCTIONS`], each with the dotted names imports give it: of
/// the function, or of a module around it.
struct Functions<'m>(FxHashMap<&'m str, Vec<String>>);

impl<'m> Functions<'m> {
    fn of(model: &'m SemanticModel) -> Self {
        let mut loaders: FxHashMap<&str, Vec<String>> = FxHashMap::default();
        for builtin in ["open", "__import__", "str"] {
            loaders.insert(builtin, vec![format!("builtins.{builtin}")]);
        }
        for import in model.imports.iter().filter(|import| import.level == 0) {
            let dotted = match &import.module {
                Some(module) => format!("{module}.{}", import.imported_name),
                None if import.has_alias => import.imported_name.clone(),
                None => import.bound_name.clone(),
            };
            // The backports have the functions of the standard library under their names.
            let backport =
                |name: &str, own: &str| Some(format!("{own}{}", dotted.strip_prefix(name)?));
            let dotted = backport("importlib_resources", "importlib.resources")
                .or_else(|| backport("mock", "unittest.mock"))
                .unwrap_or(dotted);
            let leads = |function: &str| {
                (function.strip_prefix(&dotted)).is_some_and(|r| r.is_empty() || r.starts_with('.'))
            };
            if FUNCTIONS.iter().any(|(function, _)| leads(function)) {
                let known = loaders.entry(&import.bound_name).or_default();
                if !known.contains(&dotted) {
                    known.push(dotted);
                }
            }
        }
        Self(loaders)
    }

    /// Those of [`FUNCTIONS`] that `callee` may be.
    fn called(&self, callee: &Expr) -> Vec<(&'static str, LoadKind)> {
        // No name of a function has more than three attributes, and that of a long chain is long.
        let inner = |expr, _| Some(&*Expr::as_attribute_expr(expr)?.value);
        let is_long = (0..4).try_fold(callee, inner).is_some();
        let dotted = (!is_long).then(|| dotted_name(callee)).flatten();
        let dotted = dotted.unwrap_or_default();
        let name = dotted.split('.').next().unwrap_or_default();
        let imported = self.0.get(name).map_or(&[][..], |names| names);
        let attributes = &dotted[name.len()..];
        let is = |function: &str| {
            (imported.iter()).any(|i| function.strip_prefix(i.as_str()) == Some(attributes))
        };
        let mut functions: Vec<_> = FUNCTIONS.into_iter().filter(|(f, _)| is(f)).collect();
        if functions.is_empty() {
            functions.extend(patch_method(callee));
        }
        functions
    }
}

/// The one of [`FUNCTIONS`] that `callee` patches like, when it ends as one of [`PATCH_METHODS`] of
/// any object: a fixture has the name its parameter gives it.
fn patch_method(callee: &Expr) -> Option<(&'static str, LoadKind)> {
    let method = callee.as_attribute_expr()?;
    let object = file_paths::name_of(&method.value).unwrap_or_default();
    let dotted = format!("unittest.mock.{object}.{}", method.attr);
    let of_patch = FUNCTIONS.into_iter().find(|(f, _)| *f == dotted);
    let is_method = PATCH_METHODS.contains(&method.attr.as_str());
    of_patch.or_else(|| is_method.then_some(("unittest.mock.patch", LoadKind::PatchTarget)))
}

/// A place of a module that may say what the module loads.
pub(crate) enum Place<'a> {
    Call(LoaderCall<'a>),
    Statement(&'a Stmt),
    /// An expression that is no call and no division, nor the function of a [`LoaderCall`] that
    /// imports.
    Expr(&'a Expr),
}

/// A call of what may be `function`, one of [`FUNCTIONS`].
pub(crate) struct LoaderCall<'a> {
    pub(crate) function: &'static str,
    pub(crate) kind: LoadKind,
    pub(crate) call: &'a ast::ExprCall,
    /// What `/` and `.joinpath(...)` join to its result, in the expression `whole`.
    parts: Vec<&'a Expr>,
    whole: TextRange,
}

/// Goes over the [`Place`]s of a module.
struct Places<'m, F> {
    functions: Functions<'m>,
    read: F,
}

impl<'a, F: FnMut(Place<'a>)> Visitor<'a> for Places<'_, F> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        (self.read)(Place::Statement(stmt));
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(_) => self.visit_joined(expr),
            Expr::BinOp(join) if join.op == Operator::Div => self.visit_joined(expr),
            // On its own, so that a long chain of operators takes little stack.
            _ => {
                (self.read)(Place::Expr(expr));
                visitor::walk_expr(self, expr);
            }
        }
    }
}

impl<'a, F: FnMut(Place<'a>)> Places<'_, F> {
    /// Visit a call, or an expression with what `/` and `.joinpath(...)` join to it.
    fn visit_joined(&mut self, expr: &'a Expr) {
        // What is joined, the last first.
        let mut joins = Vec::new();
        let mut base = expr;
        while let Some((left, join)) = joined(base) {
            joins.push(join);
            base = left;
        }
        joins.reverse();
        if let Expr::Call(call) = base {
            let functions = self.functions.called(&call.func);
            let is_import = functions.iter().any(|(_, kind)| *kind == LoadKind::Import);
            for (function, kind) in functions {
                (self.read)(Place::Call(LoaderCall {
                    function,
                    kind,
                    call,
                    parts: joins.iter().flat_map(|(parts, _)| *parts).collect(),
                    whole: expr.range(),
                }));
            }
            if !is_import {
                self.visit_expr(&call.func);
            }
            self.visit_arguments(&call.arguments);
        } else {
            self.visit_expr(base);
        }
        for (parts, keywords) in joins {
            parts.iter().for_each(|part| self.visit_expr(part));
            keywords.iter().for_each(|k| self.visit_keyword(k));
        }
    }
}

/// The parts one `/` or `.joinpath(...)` joins to a path, and the keyword arguments beside them.
type Join<'e> = (&'e [Expr], &'e [ast::Keyword]);

/// The two sides of an expression that joins a path: `a / b`, `a.joinpath(b, c)`.
fn joined(expr: &Expr) -> Option<(&Expr, Join<'_>)> {
    match expr {
        Expr::BinOp(join) if join.op == Operator::Div => {
            Some((&join.left, (std::slice::from_ref(&*join.right), &[])))
        }
        Expr::Call(call) => {
            let method = call.func.as_attribute_expr()?;
            let parts = (&*call.arguments.args, &*call.arguments.keywords);
            (method.attr.as_str() == "joinpath").then_some((&*method.value, parts))
        }
        _ => None,
    }
}

fn hint(loader: LoaderCall<'_>) -> Option<LoadHint> {
    let (function, kind) = (loader.function, loader.kind);
    let arguments = &loader.call.arguments;
    let argument = |names: &[&str], position: usize| {
        (names.iter()).find_map(|name| arguments.find_argument_value(name, position))
    };
    let mut hint = LoadHint {
        kind,
        span: Span::from(loader.call.range()),
        text: HintText::Literal(String::new()),
        anchor: None,
    };
    hint.text = match kind {
        LoadKind::Import => {
            let by_name = ByName::of(function, loader.call)?;
            hint.anchor = by_name.package.and_then(literal);
            text_of(by_name.name)
        }
        LoadKind::Open => path(argument(&["file"], 0).into_iter())?,
        LoadKind::PatchTarget => {
            let is_dict = function.ends_with(".dict");
            let target = argument(&[if is_dict { "in_dict" } else { "target" }], 0)?;
            patched(target, function.ends_with(".multiple"))?
        }
        // [`file_paths`] reads them, from what is passed to the call.
        LoadKind::PathFromFile => return None,
        LoadKind::Path => {
            hint.span = Span::from(loader.whole);
            path(arguments.args.iter().chain(loader.parts))?
        }
        LoadKind::Resource => {
            // The other functions return what is in the file, or a path of the file system.
            let joins = function.ends_with(".files");
            if joins {
                hint.span = Span::from(loader.whole);
            }
            hint.anchor = argument(&["anchor", "package"], 0).and_then(literal);
            // Before Python 3.13 the encoding of a text could follow its one name by position.
            let encoded =
                function.ends_with("_text") && arguments.find_keyword("encoding").is_none();
            let names = arguments.args.iter().skip(1);
            let names = names.take(if encoded { 1 } else { usize::MAX });
            let named = ["resource", "name"].map(|name| arguments.find_keyword(name));
            let named = named.into_iter().flatten().map(|keyword| &keyword.value);
            let parts = loader.parts.into_iter().filter(|_| joins);
            path(names.chain(named).chain(parts))?
        }
    };
    let (HintText::Literal(text) | HintText::Prefix(text)) = &hint.text;
    (!text.is_empty()).then_some(hint)
}

/// The text `parts` join to as `pathlib` joins them, up to the first that is no literal. `None`
/// for an absolute path: one after any other part takes the place of all before it.
fn path<'e>(parts: impl Iterator<Item = &'e Expr>) -> Option<HintText> {
    let mut path = String::new();
    let mut open = false;
    for part in parts {
        let part = text_of(part);
        let (HintText::Literal(text) | HintText::Prefix(text)) = &part;
        if is_absolute(text) {
            return None;
        }
        if open {
            continue;
        }
        open = matches!(part, HintText::Prefix(_));
        if !path.is_empty() && !path.ends_with('/') && (open || !text.is_empty()) {
            path.push('/');
        }
        path.push_str(text);
    }
    Some(if open {
        HintText::Prefix(path)
    } else {
        HintText::Literal(path)
    })
}

/// The dotted name of what a patch replaces: an attribute, which needs a module in front of it, or
/// with `is_module` what has the attributes.
fn patched(target: &Expr, is_module: bool) -> Option<HintText> {
    let text = text_of(target);
    let (HintText::Literal(name) | HintText::Prefix(name)) = &text;
    let is_target = is_module || name.contains('.');
    (is_target && is_dotted_name(name.trim_end_matches('.'))).then_some(text)
}

/// The text of a string literal or of an f-string without fields, else the text an f-string starts
/// with, which is empty for any other expression.
fn text_of(expr: &Expr) -> HintText {
    match literal(expr) {
        Some(text) => HintText::Literal(text),
        None => HintText::Prefix(fstring_head(expr).unwrap_or_default()),
    }
}

fn literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::StringLiteral(string) => Some(string.value.to_str().to_owned()),
        _ => fstring_known(expr, |_| None).and_then(|(text, whole)| whole.then_some(text)),
    }
}

/// Whether a path is absolute on some system, or relative to a drive of Windows.
fn is_absolute(path: &str) -> bool {
    let mut chars = path.chars();
    match chars.next() {
        Some('/' | '\\') => true,
        Some(drive) => drive.is_ascii_alphabetic() && chars.next() == Some(':'),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    /// The hints of a source: kind, text (`...` after a prefix), and anchor.
    fn hints(source: &str) -> Vec<(LoadKind, String, Option<String>)> {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);
        (model.load_hints(&module).into_iter())
            .map(|hint| {
                let text = match hint.text {
                    HintText::Literal(text) => text,
                    HintText::Prefix(text) => format!("{text}..."),
                };
                (hint.kind, text, hint.anchor)
            })
            .collect()
    }

    fn texts(source: &str) -> Vec<String> {
        hints(source).into_iter().map(|(_, text, _)| text).collect()
    }

    #[test]
    fn module_names_of_dynamic_imports() {
        let import = |text: &str, anchor: Option<&str>| {
            (LoadKind::Import, text.to_owned(), anchor.map(str::to_owned))
        };
        let source = "\
import importlib
import importlib as il
from importlib import import_module, import_module as load

importlib.import_module(\"a.b\")
il.import_module(\".c\", package=\"pkg\")
import_module(\".d\", __package__)
load(name=f\"plugins.{name}\")
load(f\"plugins\" \".all\")
__import__(\"e\")
importlib.__import__(f\"f{x}.g\")
__import__(\"g\", level=0)
__import__(\"h\", None, None, (), 0)

load(name)
load(f\"{name}.i\")
load()
__import__(\"j\", level=x)
__import__(\"i\", globals(), None, (), 1)
importlib.reload(\"j\")
";
        assert_eq!(
            hints(source),
            [
                import("a.b", None),
                import(".c", Some("pkg")),
                import(".d", None),
                import("plugins....", None),
                import("plugins.all", None),
                import("e", None),
                import("f...", None),
                import("g", None),
                import("h", None),
            ]
        );
    }

    #[test]
    fn relative_paths_of_files() {
        let source = "\
import io, pathlib
from pathlib import Path
open(\"a.txt\", \"w\")
io.open(file=\"b\" \".txt\")
open(f\"data/{name}.json\")
pathlib.Path(\"c\", \"d\")
Path(\"e/\") / \"f\" / name / \"g\"
Path(\"h\").joinpath(\"i\", f\"j{x}\").read_text()
open(Path(\"k\") / \"\")
(Path(\"l\").parent / open(\"m\")).joinpath(Path(\"n\"))

open(\"/etc/hosts\"), open(r\"C:\\x\"), open(\"\\\\\\\\host\"), open(f\"/tmp/{x}\")
Path(\"o\") / \"/p\", Path(\"o\") / x / \"/p\", Path(\"o\", x, \"/p\", \"q\"), Path(), Path(\"\"), Path(*parts), Path(x) / \"q\", open(b\"r\"), open(1)
";
        assert_eq!(
            texts(source),
            [
                "a.txt", "b.txt", "data/...", "c/d", "e/f/...", "h/i/j...", "k", "l", "m", "n",
            ]
        );
    }

    #[test]
    fn files_of_packages() {
        let resource = |text: &str, anchor: Option<&str>| {
            (
                LoadKind::Resource,
                text.to_owned(),
                anchor.map(str::to_owned),
            )
        };
        let source = "\
import importlib.resources
try:
    from importlib import resources
    from importlib.resources import files
except ImportError:
    import importlib_resources as resources
    from importlib_resources import files

files(\"pkg\") / \"a.txt\"
files(__package__).joinpath(\"b\", \"c.txt\")
importlib.resources.files(anchor=\"pkg\").joinpath(\"d\") / f\"e{x}\"
resources.read_text(\"pkg\", \"f.txt\", \"utf-8\")
resources.read_text(\"pkg\", \"g\", \"h.txt\", encoding=\"utf-8\")
resources.open_binary(package=\"pkg\", resource=\"i.bin\")
resources.path(\"pkg\", \"j\")
resources.is_resource(package=\"pkg\", name=\"k\")
resources.read_text(\"pkg\", \"l\") / files(\"pkg\").joinpath(\"m\")

files(\"pkg\"), files(\"pkg\") / name, resources.contents(\"pkg\")
";
        assert_eq!(
            hints(source),
            [
                resource("a.txt", Some("pkg")),
                resource("b/c.txt", None),
                resource("d/e...", Some("pkg")),
                resource("f.txt", Some("pkg")),
                resource("g/h.txt", Some("pkg")),
                resource("i.bin", Some("pkg")),
                resource("j", Some("pkg")),
                resource("k", Some("pkg")),
                resource("l", Some("pkg")),
                resource("m", Some("pkg")),
            ]
        );
    }

    /// The texts of `source` below imports of what it uses, for the one `kind` it has.
    fn texts_of(kind: LoadKind, source: &str) -> Vec<String> {
        let imports = "import os, pathlib, unittest.mock\nfrom pathlib import Path\nfrom unittest import mock\nfrom unittest.mock import patch, patch as p\n";
        let found = hints(&format!("{imports}{source}\n"));
        assert!(found.iter().all(|hint| hint.0 == kind && hint.2.is_none()));
        found.into_iter().map(|(_, text, _)| text).collect()
    }

    #[test]
    fn paths_made_from_the_modules_own_file() {
        for (path, expected) in [
            (
                "Path(__file__).parent / \"data\" / \"case.json\"",
                "data/case.json",
            ),
            ("Path(__file__).resolve().parent.parent / \"a\"", "../a"),
            ("Path(__file__).parents[0] / \"a/\"", "a"),
            ("Path(__file__).parents[2] / \"./a//b\"", "../../a/b"),
            (
                "pathlib.Path(__file__).absolute().parent.joinpath(\"a\", \"b\")",
                "a/b",
            ),
            ("Path(__file__).with_name(\"a.json\")", "a.json"),
            ("Path(__file__).with_name(name=\"a\") / \"b\"", "a/b"),
            (
                "os.path.join(os.path.dirname(__file__), \"a\", \"b/c\")",
                "a/b/c",
            ),
            (
                "os.path.join(os.path.dirname(os.path.abspath(path=__file__)), \"a\")",
                "a",
            ),
            (
                "os.path.normpath(os.path.join(__file__, \"../../a\"))",
                "../a",
            ),
            (
                "Path(os.path.dirname(os.path.realpath(__file__)), \"a\")",
                "a",
            ),
            ("str(Path(__file__).parent / \"..\" / \"a\")", "../a"),
            ("(Path(__file__).parent / \"a/b\").parent / \"c\"", "a/c"),
            // A `..` counts as the last part of a path until it is resolved.
            ("(Path(__file__).parent / \"..\").parent / \"a\"", "..."),
            ("(Path(__file__).parent / \"a/../b\").parent", "..."),
            (
                "os.path.dirname(os.path.join(os.path.dirname(__file__), \"a/\"))",
                "...",
            ),
            (
                "(Path(__file__).parent / \"..\").resolve().parent / \"a\"",
                "../../a",
            ),
            (
                "os.path.dirname(os.path.abspath(os.path.dirname(__file__) + \"/..\"))",
                "...",
            ),
            // More follows what is known.
            (
                "Path(__file__).parents[1] / f\"a/b{name}.json\"",
                "../a/b...",
            ),
            (
                "os.path.join(os.path.dirname(__file__), \"a\", *names)",
                "a/...",
            ),
            (
                "Path(__file__).parent / f\"../a/{name}\" / \"b\"",
                "../a/...",
            ),
            ("str(Path(__file__).parent / \"a\") + \".json\"", "a..."),
            ("f\"{Path(__file__).parent / 'a'}.{name}\"", "a..."),
            ("Path(__file__).parents[1] / name", "../..."),
            // Nothing is known.
            ("Path(__file__).parent / name / \"a\"", "..."),
            ("(Path(__file__).parents[1] / \"a\" / name).parent", "..."),
            ("Path(__file__).parent / \"a\" / name / \"../../b\"", "..."),
            ("Path(__file__).parent / f\"..{name}\"", "..."),
            (
                "(Path(__file__).parent / \"a\").with_suffix(\".json\")",
                "...",
            ),
            ("Path(__file__).parents[n] / \"a\"", "..."),
            (
                "next(p for p in Path(__file__).parents if p.name == \"a\")",
                "...",
            ),
            ("os.path.dirname(__file__) + \"/a\"", "..."),
            ("load(__file__, \"a\")", "..."),
            ("os.path.splitext(__file__)[0] + \".json\"", "..."),
            ("__file__ + \".json\"", "..."),
            ("Path(__file__) / \"a\"", "..."),
            // The folder itself, for a call that may read all of it.
            ("os.listdir(Path(__file__).parent)", ""),
            ("Path(__file__).parent.parent.glob(\"*.json\")", ".."),
            // An absolute part takes the place of all before it.
            ("Path(__file__).parent / \"/a\"", ""),
        ] {
            assert_eq!(texts_of(LoadKind::PathFromFile, path), [expected], "{path}");
        }
        for path in [
            "open(__file__), open(file=__file__), Path(__file__).open()",
            "Path(__file__).read_text(encoding=\"utf-8\"), Path(__file__).read_bytes()",
            "Path(__file__).stem, Path(__file__).resolve().name, os.path.basename(__file__)",
            "NAME = Path(__file__).name\nf\"{NAME}.a\", NAME + \"a\", NAME[0]",
            "Path(name).parent / \"a\"",
            "__file__ = \"a\"",
            "if mock.TYPE_CHECKING: Path(__file__).parent / \"a\"",
        ] {
            let source = path.replace("mock.TYPE", "TYPE");
            let source = format!("from typing import TYPE_CHECKING\n{source}");
            assert_eq!(texts_of(LoadKind::PathFromFile, &source), [""; 0], "{path}");
        }
    }

    /// What is not read to its end gives a hint that is open, never one with a part of the path.
    #[test]
    fn long_paths_made_from_the_modules_own_file() {
        for (path, expected) in [
            (
                format!("Path(__file__).parent{}", " / \"a\"".repeat(40)),
                "...",
            ),
            (format!("Path(__file__){}", ".parent".repeat(40)), "..."),
            (
                format!(
                    "A = Path(__file__).parent / \"{}\"\nA / \"b\"",
                    "a".repeat(2000)
                ),
                "...",
            ),
        ] {
            let found = texts_of(LoadKind::PathFromFile, &path);
            assert_eq!(found.last().unwrap(), expected, "{path}");
        }
        let long = format!("a{}, open(__file__)", ".strip()".repeat(40));
        assert_eq!(texts_of(LoadKind::PathFromFile, &long), [""; 0]);
    }

    #[test]
    fn names_of_paths_made_from_the_modules_own_file() {
        for (source, expected) in [
            // The constant stands below the function that reads it.
            (
                "def f(): return HERE / \"a\"\nHERE = Path(__file__).parent",
                vec!["a"],
            ),
            (
                "class A:\n    def a(self): self.root / \"a\"\n    def b(self): self.root = THERE\nTHERE = HERE\nHERE = Path(__file__).parent",
                vec!["a"],
            ),
            (
                "a / \"x\"\na = b\nb = c\nc = d\nd = e\ne = Path(__file__).parent",
                vec!["...", ""],
            ),
            // A path is listed where it is made, a folder around the file where its name is read.
            (
                "HERE: Path = Path(__file__).parent\nDATA = HERE / \"data\"\nopen(DATA / \"b\"), DATA",
                vec!["data", "data/b"],
            ),
            (
                "HERE = os.path.dirname(__file__)\nos.path.join(HERE, \"a\"), os.listdir(HERE)",
                vec!["a", ""],
            ),
            (
                "THIS = Path(__file__)\nTHIS.with_name(\"a\"), load(THIS)",
                vec!["a", "..."],
            ),
            // One that no code here reads.
            ("HERE = THERE = Path(__file__).parents[1]", vec![".."]),
            ("a[0] = Path(__file__).parent", vec![""]),
            // Several paths.
            (
                "a = Path(__file__).parent / \"b\"\na = Path(__file__).parents[1]\na / \"c\"",
                vec!["b", "..."],
            ),
            (
                "a = Path(__file__).parent\na = a.parent\nos.listdir(a)",
                vec!["...", "..."],
            ),
            (
                "a = os.path.dirname(__file__)\na += \"/b\"\nopen(a)",
                vec!["...", "..."],
            ),
            (
                "a = Path(__file__).parent / \"b\"\na /= \"c\"\nopen(str(a)), a / \"d\"",
                vec!["b", "...", "..."],
            ),
            ("a = Path(__file__).parent / b\nopen(a)", vec!["..."]),
            (
                "HERE = THERE = Path(__file__).parent\nHERE / (THERE / \"a\").read_text()",
                vec!["...", "a"],
            ),
            // Attributes.
            (
                "class A:\n    b = Path(__file__).parent\n    def f(self):\n        self.c = self.b / \"d\"\n        self.c / \"e\"",
                vec!["d", "d/e"],
            ),
            (
                "self.parent = Path(__file__).parent\nself.parent / \"a\"",
                vec!["a"],
            ),
            (
                "root = Path(__file__).parent\nLayout(root).root / \"a\"",
                vec!["a", ""],
            ),
            // The name of a path, and the module.
            (
                "path = os.path.dirname(__file__)\nos.path.join(path, \"a\"), os.path.exists(b)",
                vec!["a"],
            ),
            // The functions of several imports.
            (
                "def f(): from os.path import abspath as g\ndef h(): from os.path import dirname as g\nos.path.join(g(__file__), \"a\")",
                vec!["..."],
            ),
            ("HERE: Path\nHERE / \"a\"", vec![]),
        ] {
            assert_eq!(
                texts_of(LoadKind::PathFromFile, source),
                expected,
                "{source}"
            );
        }
    }

    #[test]
    fn what_a_patch_replaces() {
        for (call, expected) in [
            ("patch(\"a.b.c\")", vec!["a.b.c"]),
            ("mock.patch(target=\"a.b\")", vec!["a.b"]),
            ("unittest.mock.patch.multiple(\"a.b\", c=1)", vec!["a.b"]),
            // It takes what has the attributes, the others an attribute.
            (
                "p.multiple(\"a\", b=1), mocker.patch.multiple(target=\"a\", b=1), p(\"a\")",
                vec!["a", "a"],
            ),
            ("p.dict(in_dict=\"a.B\", x=1)", vec!["a.B"]),
            // An entry of the dictionary.
            (
                "p.dict(\"a.B\", target=\"c.d\"), mocker.patch.dict(target=\"c.d\")",
                vec!["a.B"],
            ),
            ("monkeypatch.setattr(\"a.b\", 1)", vec!["a.b"]),
            ("self.patches.delattr(\"a.b\")", vec!["a.b"]),
            (
                "mocker.patch(\"a.b\"), mocker.patch.dict(\"c.d\")",
                vec!["a.b", "c.d"],
            ),
            (
                "find(patch(\"a.b\")).x.y.z.patch(\"c.d\")",
                vec!["c.d", "a.b"],
            ),
            (
                "patch(f\"a.b.{name}\"), patch(f\"{name}.b\"), patch(f\"a{name}\")",
                vec!["a.b...."],
            ),
            // The object, no name of it.
            (
                "patch.object(a, \"b.c\"), monkeypatch.setattr(a, \"b\", 1)",
                vec![],
            ),
            (
                "setattr(a, \"b.c\", 1), monkeypatch.setitem(a, \"b.c\", 1)",
                vec![],
            ),
            // Requests of a web client.
            (
                "client.patch(\"/a.b\"), client.patch(\"a\"), client.patch(f\"/a/{b}\")",
                vec![],
            ),
            ("patch(name), patch(), patch.dict(os.environ)", vec![]),
        ] {
            assert_eq!(texts_of(LoadKind::PatchTarget, call), expected, "{call}");
        }
    }

    #[test]
    fn the_written_form_of_a_hint() {
        let source = "from importlib import import_module, resources\nfrom pathlib import Path\nfrom unittest.mock import patch\nimport_module(\".a\", \"b\"), open(\"c\"), Path(f\"d/{x}\"), resources.files(\"e\") / \"f\", Path(__file__).parent / \"g\", patch(\"h.i\")\n";
        let module = parse_module(source).unwrap();
        let model = analyze_module(&module, source, PythonVersion::PY315.into());
        let found = model.load_hints(&module);
        let written = |hint: &LoadHint| serde_json::to_string(hint).unwrap();
        let written: Vec<String> = found.iter().map(written).collect();
        let expected = [
            r#"{"kind":"import","span":{"start":104,"end":128},"text":{"literal":".a"},"anchor":"b"}"#,
            r#"{"kind":"open","span":{"start":130,"end":139},"text":{"literal":"c"},"anchor":null}"#,
            r#"{"kind":"path","span":{"start":141,"end":155},"text":{"prefix":"d/"},"anchor":null}"#,
            r#"{"kind":"resource","span":{"start":157,"end":183},"text":{"literal":"f"},"anchor":"e"}"#,
            r#"{"kind":"path_from_file","span":{"start":185,"end":212},"text":{"literal":"g"},"anchor":null}"#,
            r#"{"kind":"patch_target","span":{"start":214,"end":226},"text":{"literal":"h.i"},"anchor":null}"#,
        ];
        assert_eq!(written, expected);
        let read = expected.map(|hint| serde_json::from_str::<LoadHint>(hint).unwrap());
        assert_eq!(read[..], found);
    }

    #[test]
    fn a_hint_is_listed_once_for_all_that_a_name_may_be() {
        let source = "\
def f():
    from importlib.resources import open_binary as read
def g():
    from importlib.resources import open_text as read
def h():
    from importlib.resources import read_binary as read
read(\"pkg\", \"a\", \"b\")
importlib.resources.x.files(\"pkg\").joinpath(\"c\")
";
        assert_eq!(texts(source), ["a/b", "a"]);
    }

    /// One name can be several things in a module: a call by it counts as each import says.
    #[test]
    fn a_name_counts_wherever_it_is_called() {
        for (source, expected) in [
            ("def f(open): open(\"a\")\n", vec!["a"]),
            ("[open for open in open(\"a\")]\n", vec!["a"]),
            (
                "def f():\n    from pathlib import Path\nPath = list\nPath(\"a\")\n",
                vec!["a"],
            ),
            (
                "from pathlib import Path\nfrom zipfile import *\nPath(\"a\")\n",
                vec!["a"],
            ),
            (
                "from typing import TYPE_CHECKING\ndef f():\n    if TYPE_CHECKING:\n        from a import open\n        open(\"a\")\n    open(\"b\")\n",
                vec!["b"],
            ),
            (
                "import io as x\nif y: import pathlib as x\nx.open(\"a\"), x.Path(\"b\"), x(\"c\")\n",
                vec!["a", "b"],
            ),
            // Every name an import binds to `open` is one more way to the same hint.
            ("from io import open\nopen(\"a\")\n", vec!["a"]),
            (
                "from pathlib import *\nPath(\"a\")\nfrom .pathlib import Path\nPath(\"a\")\n",
                vec![],
            ),
            (
                "from importlib import import_module\nload = import_module\nload(\"a\"), x.open(\"a\"), x[0](\"a\")\n",
                vec![],
            ),
        ] {
            assert_eq!(texts(source), expected, "{source}");
        }
    }

    #[test]
    fn a_call_is_found_in_every_expression() {
        let source = "\
from typing import TYPE_CHECKING
@d(open(\"a\"))
def f[T: open(\"b\")](x: open(\"c\") = open(\"d\")) -> open(\"e\"): (yield open(\"f\"))
class C[T = open(\"g\")](b(open(\"h\")), x=open(\"i\")): x: open(\"j\")
if not TYPE_CHECKING: ...
elif open(\"k\"): open(\"dead\")
builder.joinpath(open(\"l\"), data=open(\"m\"))
f\"{open('n'):>{open('o')}}\", lambda x=open(\"p\"): open(\"q\")
match x:
    case open.a if open(\"r\"): open(\"s\")
open(open(\"t\") / open(\"u\"))
";
        let letters: Vec<String> = ('a'..='u').map(String::from).collect();
        assert_eq!(texts(source), letters);
    }
}
