//! Which imports under `if TYPE_CHECKING:` a module needs for nothing but plain annotations.

use crate::walk::{Below, FunctionBodies};
use crate::{NameResolution, ScopeId, ScopeKind, SemanticModel};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{Expr, FStringPartRef, InterpolatedStringElement, Stmt};
use heki_ast::{ParsedModule, Ranged, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// A name an import under `if TYPE_CHECKING:` binds for type checkers
/// ([`SemanticModel::type_checking_bindings`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TypeCheckingBinding {
    /// The name in the module ([`crate::ModuleImport::bound_name`]).
    pub name: String,
    /// The span of the import ([`crate::ModuleImport::span`]).
    pub span: Span,
    /// Whether a graph of what the module depends on may leave the import out.
    ///
    /// `true` is a proof from the source of this module. It has `from __future__ import
    /// annotations`, so that an annotation is a text, and the name stands only in annotations of
    /// parameters and returns of plain functions: none with a decorator, none in a class body or
    /// inside a function with a decorator, and none that the module hands on instead of calling it
    /// (`f = route(f)` does what `@route` does). No code of the module evaluates annotations or
    /// reads its own namespace (`__annotations__`, `get_type_hints`, `annotationlib`, `eval`,
    /// `globals()`, `sys.modules`). The module has no `__getattr__`, which could load the name when
    /// another module asks for it, no string outside docstrings and those annotations holds the
    /// name (`__all__`, a table of names to load, `TypeVar(bound="B")`), and at least one of the
    /// annotations uses it: a name that the module does not use is there for others.
    ///
    /// It does not prove that nobody evaluates the annotations. Another module that takes the
    /// function and does (`get_type_hints(m.f)`, `inspect.signature(m.f, eval_str=True)`) finds the
    /// name unbound, whatever the imported module holds; when it brings the name itself, it loads
    /// the module itself. Nor does it hold for a program that sets `typing.TYPE_CHECKING`, or for
    /// one that reads the source, such as a type checker run by a test.
    ///
    /// `false` proves nothing: the name may be needed.
    pub can_prune_type_checking_binding: bool,
}

/// The names of what evaluates annotations, or gives code the namespace they are evaluated in.
const EVALUATORS: [&str; 15] = [
    "ForwardRef",
    "__annotate__",
    "__annotations__",
    "__globals__",
    "annotationlib",
    "eval",
    "eval_str",
    "exec",
    "f_globals",
    "f_locals",
    "get_annotations",
    "get_type_hints",
    "globals",
    "locals",
    "vars",
];

impl SemanticModel {
    /// The names that imports under `if TYPE_CHECKING:` bind, by position, each with whether the
    /// import can be left out of what `module`, the module the model was built from, depends on
    /// ([`TypeCheckingBinding::can_prune_type_checking_binding`]). Computed by a walk over the
    /// module when it has such an import. `from m import *` there binds no name heki knows: it is
    /// not listed, and never can be left out.
    pub fn type_checking_bindings(&self, module: &ParsedModule) -> Vec<TypeCheckingBinding> {
        let imports = || self.imports.iter().filter(|import| import.in_type_checking);
        let mut uses = Uses {
            model: self,
            bodies: FunctionBodies::default(),
            imported: imports().map(|import| import.bound_name.as_str()).collect(),
            sys: (self.imports.iter())
                .filter(|import| import.module.is_none() && import.imported_name == "sys")
                .map(|import| import.bound_name.as_str())
                .collect(),
            around: Around::Plain,
            evaluates: self.names_evaluator(),
            elsewhere: FxHashSet::default(),
            noted: Vec::new(),
            handed: FxHashSet::default(),
        };
        if !uses.imported.is_empty() {
            uses.bodies = FunctionBodies::of(self, module.suite());
            uses.visit_body(module.suite());
        }
        let gives_names = (self.scopes.iter().take(1))
            .flat_map(|scope| &scope.bindings)
            .any(|binding| binding.name == "__getattr__");
        let closed = self.has_future_annotations && !gives_names && !uses.evaluates;
        // Per name and the scope an annotation reads it from, whether all such annotations are of
        // functions that are only called.
        let mut plain: FxHashMap<(ScopeId, &str), bool> = FxHashMap::default();
        for (name, scope, function) in &uses.noted {
            *plain.entry((*scope, name)).or_insert(true) &= !uses.handed.contains(function);
        }
        let read = self.read_names();
        let can_prune = |name: &str, scope: ScopeId| {
            closed
                && !uses.elsewhere.contains(name)
                && !read.contains(&(name, scope == ScopeId(0)))
                && plain.get(&(scope, name)) == Some(&true)
        };
        imports()
            .map(|import| TypeCheckingBinding {
                name: import.bound_name.clone(),
                span: import.span,
                can_prune_type_checking_binding: can_prune(&import.bound_name, import.scope),
            })
            .collect()
    }

    /// Whether an import names one of [`EVALUATORS`], or a module that is one, or `sys.modules`.
    fn names_evaluator(&self) -> bool {
        let stars = self.star_imports.iter().map(|star| star.module.as_deref());
        let gives_modules = |import: &crate::ModuleImport| {
            import.module.as_deref() == Some("sys") && import.imported_name == "modules"
        };
        let evaluates = (self.imports.iter())
            .flat_map(|import| [import.module.as_deref(), Some(&import.imported_name)])
            .chain(stars)
            .flatten()
            .any(|name| name.split('.').any(|part| EVALUATORS.contains(&part)));
        evaluates || self.imports.iter().any(gives_modules)
    }

    /// The names code reads outside annotations, which are texts: with `true` those that a read
    /// can find in the module's namespace, as every read of a class body can, with `false` all of
    /// them.
    fn read_names(&self) -> FxHashSet<(&str, bool)> {
        let reads = (self.scopes.iter())
            .flat_map(|scope| scope.reads.iter().map(move |read| (scope.kind, read)));
        reads
            .flat_map(|(kind, (name, resolution))| {
                let of_module = *resolution == NameResolution::Global || kind == ScopeKind::Class;
                [Some((&**name, false)), of_module.then_some((&**name, true))]
            })
            .flatten()
            .collect()
    }
}

/// What is around a definition or an annotation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around<'a> {
    /// The module, or functions without decorators.
    Plain,
    /// A class body, or a function with a decorator.
    Other,
    /// The signature of this function, which has no decorator and is in [`Self::Plain`].
    Signature(&'a str, ScopeId),
}

struct Uses<'a> {
    model: &'a SemanticModel,
    bodies: FunctionBodies,
    /// The names the imports under `if TYPE_CHECKING:` bind.
    imported: FxHashSet<&'a str>,
    /// The names of the module `sys`.
    sys: FxHashSet<&'a str>,
    around: Around<'a>,
    /// Whether the module names one of [`EVALUATORS`].
    evaluates: bool,
    /// Those of `imported` in another annotation or in a string.
    elsewhere: FxHashSet<&'a str>,
    /// Those of `imported` in the annotations of plain functions, with the scope that binds them
    /// there and the name of the function.
    noted: Vec<(&'a str, ScopeId, &'a str)>,
    /// The names that are read other than to call them.
    handed: FxHashSet<&'a str>,
}

/// How an expression stands in the code around it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stands {
    InAnnotation,
    AsCallee,
    Otherwise,
}

impl<'a> Uses<'a> {
    fn look(&mut self, expr: &'a Expr, stands: Stands) {
        let mut below = Below::new(expr, stands);
        while let Some((expr, stands)) = below.next() {
            below.at = match stands {
                Stands::AsCallee => Stands::Otherwise,
                stands => stands,
            };
            match expr {
                Expr::Name(name) => {
                    let name = name.id.as_str();
                    self.evaluates |= EVALUATORS.contains(&name);
                    match stands {
                        Stands::InAnnotation => self.note(name),
                        Stands::Otherwise => {
                            self.handed.insert(name);
                        }
                        Stands::AsCallee => {}
                    }
                }
                Expr::Attribute(attribute) => {
                    let name = attribute.attr.as_str();
                    self.evaluates |= EVALUATORS.contains(&name)
                        || name == "modules" && self.is_sys(&attribute.value);
                }
                Expr::StringLiteral(string) => self.text(string.value.to_str(), stands),
                Expr::FString(_) | Expr::TString(_) => {
                    let texts = joined_texts(expr);
                    texts.iter().for_each(|text| self.text(text, stands));
                }
                Expr::Call(call) => {
                    let mut names = call
                        .arguments
                        .keywords
                        .iter()
                        .filter_map(|k| k.arg.as_ref());
                    self.evaluates |= names.any(|name| EVALUATORS.contains(&name.as_str()));
                    if stands != Stands::InAnnotation {
                        below.add(&call.func, Stands::AsCallee);
                        below.visit_arguments(&call.arguments);
                        continue;
                    }
                }
                _ => {}
            }
            visitor::walk_expr(&mut below, expr);
        }
    }

    fn is_sys(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(name) => self.sys.contains(name.id.as_str()),
            Expr::Attribute(attribute) => attribute.attr.as_str() == "sys",
            _ => false,
        }
    }

    /// A string: the names in it count where it stands, as in a quoted annotation.
    fn text(&mut self, text: &str, stands: Stands) {
        self.evaluates |= EVALUATORS.contains(&text);
        let words = text.split(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_');
        // Some characters outside ASCII that are no letters can stand in a name (`l·l`).
        let narrower = (!text.is_ascii())
            .then(|| text.split(|c: char| !c.is_alphanumeric() && c != '_'))
            .into_iter()
            .flatten();
        for word in words.chain(narrower) {
            match (self.imported.get(word).copied(), stands) {
                (Some(name), Stands::InAnnotation) => self.note(name),
                (Some(name), _) => {
                    self.elsewhere.insert(name);
                }
                (None, _) => {}
            }
        }
    }

    /// A name in an annotation.
    fn note(&mut self, name: &'a str) {
        if !self.imported.contains(name) {
            return;
        }
        if let Around::Signature(function, body) = self.around {
            let binder = self.model.annotation_binder(body, name);
            let scope = binder.map_or(ScopeId(0), |scope| scope.id);
            self.noted.push((name, scope, function));
        } else {
            self.elsewhere.insert(name);
        }
    }
}

/// The texts of an f-string or a t-string between what it interpolates: `f'{x}B' 'ar'` holds `Bar`.
fn joined_texts<'a>(expr: &'a Expr) -> Vec<String> {
    let text = |element: &'a InterpolatedStringElement| match element {
        InterpolatedStringElement::Literal(text) => Some(&*text.value),
        InterpolatedStringElement::Interpolation(_) => None,
    };
    let mut parts: Vec<Option<&str>> = Vec::new();
    if let Expr::TString(string) = expr {
        let elements = string.value.iter().flat_map(|part| &part.elements);
        parts.extend(elements.map(text));
    }
    if let Expr::FString(string) = expr {
        for part in &string.value {
            match part {
                FStringPartRef::Literal(text) => parts.push(Some(&text.value)),
                FStringPartRef::FString(part) => parts.extend(part.elements.iter().map(text)),
            }
        }
    }
    let runs = parts.split(Option::is_none);
    runs.map(|run| run.iter().flatten().copied().collect())
        .collect()
}

impl<'a> Visitor<'a> for Uses<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let around = self.around;
        match stmt {
            // A docstring, or a string that does nothing.
            Stmt::Expr(alone) if alone.value.is_string_literal_expr() => {}
            Stmt::FunctionDef(def) => {
                let plain = around == Around::Plain && def.decorator_list.is_empty();
                let body = self.bodies.at(def.start().to_u32()).filter(|_| plain);
                def.decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                def.type_params
                    .iter()
                    .for_each(|params| self.visit_type_params(params));
                self.around = body.map_or(Around::Other, |body| {
                    Around::Signature(def.name.as_str(), body)
                });
                self.visit_parameters(&def.parameters);
                def.returns
                    .iter()
                    .for_each(|returns| self.visit_annotation(returns));
                self.around = if plain { Around::Plain } else { Around::Other };
                self.visit_body(&def.body);
            }
            Stmt::ClassDef(_) => {
                self.around = Around::Other;
                visitor::walk_stmt(self, stmt);
            }
            Stmt::AugAssign(assign) => {
                // `B |= None` reads `B`, which the scopes do not list as a read.
                let target = assign.target.as_name_expr().map(|name| name.id.as_str());
                self.elsewhere
                    .extend(target.and_then(|name| self.imported.get(name)));
                visitor::walk_stmt(self, stmt);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
        self.around = around;
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        self.look(expr, Stands::Otherwise);
    }

    fn visit_annotation(&mut self, annotation: &'a Expr) {
        self.look(annotation, Stands::InAnnotation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn bindings(source: &str) -> Vec<TypeCheckingBinding> {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        analyze_module(&module, source, profile).type_checking_bindings(&module)
    }

    const HEAD: &str = "\
from __future__ import annotations
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    from a import B
";

    /// Whether each import under `TYPE_CHECKING` of `HEAD` and `source` can be left out.
    fn prunes(source: &str) -> Vec<bool> {
        (bindings(&format!("{HEAD}{source}")).iter())
            .map(|binding| binding.can_prune_type_checking_binding)
            .collect()
    }

    #[test]
    fn an_import_for_plain_annotations_can_be_left_out() {
        for source in [
            "def f(x: B): ...\n",
            "def f(x: B, /, y: list[B] = 1, *a: B, z: 'B | None', **k: a.B) -> dict[str, B]: ...\n",
            "async def f() -> B: return g()\nf()\n",
            "def f(x: Annotated[B, g(B, k='B')]): ...\n",
            "def f(x: 'list[B]'):\n    '''A B.'''\n    return x\nx = f(1) + f(f(2))\n",
            "'''B'''\ndef f():\n    def g(x: B): ...\n    return g(1)\n",
            "import sys\ndef f(x: B): return x.modules, g().modules, sys.path\n",
            // Another `B`.
            "def f(x: B): ...\ndef g(B): return B\n",
            "def f(x: B): ...\ndef g():\n    B = 1\n    return lambda: B\n",
            "def f(x: B): ...\ndef g():\n    from inspect import signature\n    return signature(x)\n",
        ] {
            assert_eq!(prunes(source), [true], "{source}");
        }
    }

    /// The three conditions a caller cannot do without.
    #[test]
    fn a_name_that_something_may_look_at_is_kept() {
        for source in [
            // In a class body, or of a function a decorator gets.
            "class User(CustomBase): x: B\n",
            "class User:\n    def f(self, x: B): ...\n",
            "@route\ndef f(x: B): ...\n",
            "@route\ndef f():\n    def g(x: B): ...\n",
            "def f():\n    class C:\n        x: B\n",
            "def f(x: B): ...\n@route\ndef g(x: B): ...\n",
            // In code that runs, or that Python evaluates later.
            "def f(x: B = B()): ...\n",
            "class C(B): ...\ndef f(x: B): ...\n",
            "class C: B = B\ndef f(x: B): ...\n",
            "def f(x: B): return isinstance(x, B)\n",
            "def f[T: B](x: B): ...\n",
            "type A = B\ndef f(x: B): ...\n",
            "A = dict[str, B]\ndef f(x: B): ...\n",
            "if TYPE_CHECKING: A = B\ndef f(x: B): ...\n",
            "x: B = 1\ndef f(x: B): ...\n",
            "def f(x: B): y: B = x\n",
            "def f(x: B): print(f'{B}')\n",
            "    B |= None\ndef f(x: B): ...\n",
            "def f(x: B): ...\ndef g():\n    global B\n    B |= None\n",
        ] {
            assert_eq!(prunes(source), [false], "{source}");
        }
        // Without the `__future__` import Python evaluates annotations.
        let source =
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING: import a\ndef f(x: a): ...\n";
        assert!(!bindings(source)[0].can_prune_type_checking_binding);
        for evaluates in [
            "f.__annotations__",
            "from typing import get_type_hints",
            "import typing as t; t.get_type_hints(f)",
            "import annotationlib",
            "from annotationlib import *",
            "from annotationlib import Format",
            "eval('1')",
            "globals()['a']",
            "route(inspect.currentframe().f_globals['f'])",
            "route(inspect.currentframe().f_locals['f'])",
            "getattr(f, '__annotations__')",
            "signature(f(1), eval_str=True)",
            "import sys; sys.modules[__name__] = x",
            "import sys as s; s.modules[__name__] = x",
            "from sys import modules as m; m[__name__] = x",
            "import importlib; importlib.sys.modules[__name__] = x",
            "def g(x: __annotate__): ...",
        ] {
            let source = format!("def f(x: B): ...\n{evaluates}\n");
            assert_eq!(prunes(&source), [false], "{source}");
        }
    }

    /// Where those three conditions hold and leaving the import out is wrong.
    #[test]
    fn a_name_that_leaves_the_module_another_way_is_kept() {
        for source in [
            // Other modules get it from here.
            "",
            "def f(x: B): ...\ndef __getattr__(name): ...\n",
            "def f(x: B): ...\n__getattr__, __dir__ = attach(__name__)\n",
            "def f(x: B): ...\n__all__ = ['B']\n",
            "def f(x: B): ...\nNAMES = {'a': ('B',)}\n",
            // A text of a type is evaluated later.
            "def f(x: B): ...\nT = TypeVar('T', bound='B')\n",
            "def f(x): return cast('list[B]', x)\ndef g(x: B): ...\n",
            "def f(x: B): ...\ny = f'B[{x}]' f'{x}' 'B'\n",
            "def f(x: B): ...\ny = f'{x}' 'B'\n",
            // What gets the function can read its annotations, as a decorator does.
            "def f(x: B): ...\nf = route(f)\n",
            "def f(x: B): ...\nroutes = {'/': f}\n",
            "def f():\n    def g(x: B): ...\n    return g\n",
            "def f(x: B): ...\nf.kind = 1\n",
            // The annotation is of the type parameter.
            "def f[B](x: B): ...\n",
        ] {
            assert_eq!(prunes(source), [false], "{source}");
        }
    }

    /// A string is whole when its parts are joined, and a name may hold more than letters.
    #[test]
    fn a_name_in_a_string_is_found_whole() {
        for (name, string, prune) in [
            ("Bar", "[f'B' 'ar']", false),
            ("Bar", "['B' f'ar{x}']", false),
            ("Bar", "t'Bar'.strings", false),
            ("Bar", "(t'{x}B' t'ar').strings", false),
            ("Bar", "f'B{x}ar' 'Ba'", true),
            ("Bar", "t'B{x}ar'", true),
            ("l·l", "['l·l']", false),
            ("l·l", "cast('list[l·l]', x)", false),
            ("l", "'「l」'", false),
        ] {
            let source = format!(
                "from __future__ import annotations\nfrom typing import TYPE_CHECKING\n\
                 if TYPE_CHECKING: from a import {name}\ndef f(x: {name}): ...\ny = {string}\n"
            );
            let found = bindings(&source);
            assert_eq!(found[0].name, name);
            assert_eq!(found[0].can_prune_type_checking_binding, prune, "{source}");
        }
        assert_eq!(prunes("def f(x: f'{y}B'): ...\n"), [true]);
    }

    #[test]
    fn each_import_is_judged_in_its_own_scope() {
        let source = "\
from __future__ import annotations
import typing
if typing.TYPE_CHECKING:
    import a.b
    from c import D as E, F
    from g import *

def f(x: a.b.C, y: F):
    if typing.TYPE_CHECKING:
        from h import F, I
    def g(x: F): ...
    def h(x: I): ...
    g(x)
    return h
";
        let found: Vec<_> = (bindings(source).into_iter())
            .map(|b| {
                let import = source[b.span.start as usize..b.span.end as usize].to_owned();
                (b.name, import, b.can_prune_type_checking_binding)
            })
            .collect();
        let found: Vec<_> = (found.iter())
            .map(|(name, import, prune)| (name.as_str(), import.as_str(), *prune))
            .collect();
        assert_eq!(
            found,
            [
                ("a", "a.b", true),
                ("E", "D as E", false),
                ("F", "F", true),
                ("F", "F", true),
                ("I", "I", false),
            ]
        );
        assert_eq!(bindings("import a\n"), []);
        let saved = serde_json::to_string(&bindings(source)).unwrap();
        let read: Vec<TypeCheckingBinding> = serde_json::from_str(&saved).unwrap();
        assert_eq!(read, bindings(source));
    }
}
