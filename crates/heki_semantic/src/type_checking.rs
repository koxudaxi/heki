//! Which imports under `if TYPE_CHECKING:` a module needs for nothing but plain annotations.

use crate::walk::{Below, FunctionBodies};
use crate::{ModuleImport, NameResolution, ScopeId, ScopeKind, SemanticModel};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{
    ExceptHandler, Expr, FStringPartRef, InterpolatedStringElement, Operator, Parameter, Pattern,
    Stmt,
};
use heki_ast::{ParsedModule, Ranged, Span};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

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
    /// (`f = route(f)` does what `@route` does, and so does `Annotated[int, Depends(f)]`). No code of the module evaluates annotations or
    /// reads its own namespace (`__annotations__`, `get_type_hints`, `annotationlib`, `eval`,
    /// `globals()`, `sys.modules`). The module has no `__getattr__`, which could load the name when
    /// another module asks for it, no string outside docstrings and those annotations holds the
    /// name (`__all__`, a table of names to load, `TypeVar(bound="B")`), and at least one of the
    /// annotations uses it as a name, in a quoted type or not: a name that the module does not use
    /// is there for others. Nothing in the module but an import, or `TYPE_CHECKING = False`, gives
    /// a value to `TYPE_CHECKING`, or to another name that its guards may read, in whatever scope,
    /// so the clause never runs.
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
        let guarded = || self.imports.iter().filter(|import| import.in_type_checking);
        if guarded().next().is_none() {
            return Vec::new();
        }
        let named = |name: &'static str| {
            (self.imports.iter())
                .filter(move |import| import.module.is_some() && import.imported_name == name)
                .map(move |import| (import.bound_name.as_str(), name))
        };
        let mut uses = Uses {
            model: self,
            bodies: FunctionBodies::of(self, module.suite()),
            imported: guarded().map(|import| &*import.bound_name).collect(),
            sys: (self.imports.iter())
                .filter(|import| import.module.is_none() && import.imported_name == "sys")
                .map(|import| import.bound_name.as_str())
                .collect(),
            renamed: named("Annotated").chain(named("Literal")).collect(),
            around: Around::Plain,
            hides: self.names_evaluator(),
            elsewhere: FxHashSet::default(),
            functions: Vec::new(),
            noted: Vec::new(),
            handed: FxHashSet::default(),
            asked: FxHashSet::default(),
            written: FxHashSet::default(),
        };
        uses.visit_body(module.suite());
        // By a function of the module that declares it `global`, too.
        let gives_names = self.scopes.iter().any(|scope| {
            let of_module = scope.id == ScopeId(0);
            let bound = of_module && scope.bindings.iter().any(|b| b.name == "__getattr__");
            bound || scope.global_decls.iter().any(|name| name == "__getattr__")
        });
        let closed = self.has_future_annotations
            && !gives_names
            && !uses.hides
            && self.guards_stay_false(&uses);
        let handed: Vec<bool> = (uses.functions.iter())
            .map(|function| uses.handed.contains(*function))
            .collect();
        // Per name and the scope an annotation reads it from, whether all such annotations are of
        // functions that are only called, and whether one uses the name.
        let mut plain: FxHashMap<(ScopeId, &str), (bool, bool)> = FxHashMap::default();
        for note in &uses.noted {
            let (called, used) = plain
                .entry((note.scope, note.name))
                .or_insert((true, false));
            *called &= handed.get(note.function) == Some(&false);
            *used |= note.used;
        }
        let read = self.read_names();
        let can_prune = |name: &str, scope: ScopeId| {
            closed
                && !uses.elsewhere.contains(name)
                && !read.contains(&(name, scope == ScopeId(0)))
                && plain.get(&(scope, name)) == Some(&(true, true))
        };
        guarded()
            .map(|import| TypeCheckingBinding {
                name: import.bound_name.clone(),
                span: import.span,
                can_prune_type_checking_binding: can_prune(&import.bound_name, import.scope),
            })
            .collect()
    }

    /// Whether each name that a guard may read is `TYPE_CHECKING`, or a module that has it, in every
    /// scope and at any time: only imports bind it, and `TYPE_CHECKING = False`.
    fn guards_stay_false(&self, uses: &Uses) -> bool {
        let is_flag = |import: &&ModuleImport| import.imported_name == "TYPE_CHECKING";
        let mut flags: FxHashSet<&str> = (self.imports.iter().filter(is_flag))
            .map(|import| &*import.bound_name)
            .collect();
        flags.insert("TYPE_CHECKING");
        let imported = self.imports.iter().all(|import| {
            let name = &*import.bound_name;
            let is_module = import.module.is_none() || import.scope == ScopeId(0);
            is_flag(&import)
                || import.in_type_checking
                || !flags.contains(name) && (is_module || !uses.asked.contains(name))
        });
        imported && flags.is_disjoint(&uses.written) && uses.asked.is_disjoint(&uses.written)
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
    /// them. A name that a comprehension binds counts as read: what the scope lists does not tell
    /// whether every read is inside of it (`[B for B in x], [B for _ in x]`).
    fn read_names(&self) -> FxHashSet<(&str, bool)> {
        let reads = (self.scopes.iter())
            .flat_map(|scope| scope.reads.iter().map(move |read| (scope.kind, read)));
        let inlined = (self.scopes.iter())
            .flat_map(|scope| scope.bindings.iter().filter(|b| b.in_comprehension))
            .flat_map(|binding| [(&*binding.name, false), (&*binding.name, true)]);
        reads
            .flat_map(|(kind, (name, resolution))| {
                let of_module = *resolution == NameResolution::Global || kind == ScopeKind::Class;
                [Some((&**name, false)), of_module.then_some((&**name, true))]
            })
            .flatten()
            .chain(inlined)
            .collect()
    }
}

/// What is around a definition or an annotation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Around {
    /// The module, or functions without decorators.
    Plain,
    /// A class body, or a function with a decorator.
    Other,
    /// The signature of this function (an index into [`Uses::functions`]), which has no decorator
    /// and is in [`Self::Plain`], with the scope of its body.
    Signature(usize, ScopeId),
}

/// One of [`Uses::imported`] in an annotation of a plain function.
struct Note<'a> {
    name: &'a str,
    /// The scope that binds it there.
    scope: ScopeId,
    /// An index into [`Uses::functions`].
    function: usize,
    /// It is a name in the annotation, not a word in a string that is no type.
    used: bool,
}

struct Uses<'a> {
    model: &'a SemanticModel,
    bodies: FunctionBodies,
    /// The names the imports under `if TYPE_CHECKING:` bind.
    imported: FxHashSet<&'a str>,
    /// The names of the module `sys`.
    sys: FxHashSet<&'a str>,
    /// The names that `Annotated` and `Literal` are imported under.
    renamed: FxHashMap<&'a str, &'static str>,
    around: Around,
    /// Whether the module names one of [`EVALUATORS`], or adds up strings (`'B' + 'ar'`), which may
    /// make any name.
    hides: bool,
    /// Those of `imported` in another annotation or in a string.
    elsewhere: FxHashSet<&'a str>,
    /// The names of the functions of [`Around::Signature`].
    functions: Vec<&'a str>,
    noted: Vec<Note<'a>>,
    /// The names that are read other than to call them, those in annotations among them: what
    /// evaluates `Annotated[int, Depends(f)]` hands `f` on.
    handed: FxHashSet<Cow<'a, str>>,
    /// The names whose `TYPE_CHECKING` the module reads (`typing.TYPE_CHECKING`).
    asked: FxHashSet<&'a str>,
    /// The names that something else than an import binds, in whatever scope.
    written: FxHashSet<&'a str>,
}

impl<'a> Uses<'a> {
    /// An expression outside annotations.
    fn look(&mut self, expr: &'a Expr, called: bool) {
        let mut below = Below::new(expr, called);
        while let Some((expr, called)) = below.next() {
            below.at = false;
            self.hides |= self.is_evaluator(expr);
            match expr {
                Expr::Name(name) if !called => {
                    self.handed.insert(Cow::Borrowed(name.id.as_str()));
                    if !name.ctx.is_load() {
                        self.written.insert(name.id.as_str());
                    }
                }
                Expr::Attribute(flag) if flag.attr.as_str() == "TYPE_CHECKING" => {
                    let of = flag.value.as_name_expr().map(|name| name.id.as_str());
                    self.asked.extend(of);
                }
                Expr::StringLiteral(_) | Expr::FString(_) | Expr::TString(_) => {
                    for word in self.words(expr) {
                        self.elsewhere.insert(word);
                    }
                }
                Expr::BinOp(sum) if sum.op == Operator::Add => {
                    self.hides |= is_text(&sum.left) && is_text(&sum.right);
                }
                Expr::Call(call) => {
                    below.add(&call.func, true);
                    below.visit_arguments(&call.arguments);
                    continue;
                }
                _ => {}
            }
            visitor::walk_expr(&mut below, expr);
        }
    }

    /// An annotation, with the types it quotes: `list["B"]` uses `B` as `list[B]` does, but
    /// `Literal["B"]` does not, nor does `Annotated[int, "B"]`.
    fn annotation(&mut self, annotation: &Expr) {
        let mut quoted = Vec::new();
        self.annotation_part(annotation, &mut quoted);
        while let Some(text) = quoted.pop() {
            if let Some(expr) = heki_ast::parse_expression(text.trim()) {
                self.annotation_part(&expr, &mut quoted);
            }
        }
    }

    /// Adds the strings that stand for types to `quoted`.
    fn annotation_part(&mut self, annotation: &Expr, quoted: &mut Vec<String>) {
        let mut below = Below::new(annotation, true);
        while let Some((expr, is_type)) = below.next() {
            below.at = is_type;
            self.hides |= self.is_evaluator(expr);
            match expr {
                Expr::Name(name) => {
                    let name = name.id.as_str();
                    self.note(name, true);
                    if !self.handed.contains(name) {
                        self.handed.insert(Cow::Owned(name.to_owned()));
                    }
                }
                Expr::StringLiteral(_) | Expr::FString(_) | Expr::TString(_) => {
                    for word in self.words(expr) {
                        self.note(word, false);
                    }
                    if let Some(string) = expr.as_string_literal_expr().filter(|_| is_type) {
                        quoted.push(string.value.to_str().to_owned());
                    }
                    below.at = false;
                }
                Expr::Call(_) => below.at = false,
                Expr::Subscript(item) => {
                    let data = self.is_named(&item.value, "Literal");
                    below.add(&item.value, is_type);
                    match &*item.slice {
                        Expr::Tuple(parts) if self.is_named(&item.value, "Annotated") => {
                            for (i, part) in parts.elts.iter().enumerate() {
                                below.add(part, is_type && i == 0);
                            }
                        }
                        slice => below.add(slice, is_type && !data),
                    }
                    continue;
                }
                _ => {}
            }
            visitor::walk_expr(&mut below, expr);
        }
    }

    /// Whether `expr` itself names one of [`EVALUATORS`] or `sys.modules`.
    fn is_evaluator(&self, expr: &Expr) -> bool {
        let known = |name: &str| EVALUATORS.contains(&name);
        match expr {
            Expr::Name(name) => known(&name.id),
            Expr::Attribute(attribute) => {
                let name = attribute.attr.as_str();
                known(name) || name == "modules" && self.is_sys(&attribute.value)
            }
            Expr::StringLiteral(string) => known(string.value.to_str()),
            Expr::Call(call) => (call.arguments.keywords.iter())
                .filter_map(|keyword| keyword.arg.as_ref())
                .any(|name| known(name)),
            _ => false,
        }
    }

    fn is_sys(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(name) => self.sys.contains(name.id.as_str()),
            Expr::Attribute(attribute) => attribute.attr.as_str() == "sys",
            _ => false,
        }
    }

    /// Whether `expr` is `name` of `typing`, under whatever name it is imported.
    fn is_named(&self, expr: &Expr, name: &str) -> bool {
        match expr {
            Expr::Name(read) => {
                read.id.as_str() == name || self.renamed.get(read.id.as_str()) == Some(&name)
            }
            Expr::Attribute(attribute) => attribute.attr.as_str() == name,
            _ => false,
        }
    }

    /// Those of `imported` that the text of a string holds as a word.
    fn words(&self, string: &Expr) -> Vec<&'a str> {
        let texts = match string {
            Expr::StringLiteral(string) => vec![Cow::Borrowed(string.value.to_str())],
            _ => joined_texts(string).into_iter().map(Cow::Owned).collect(),
        };
        let mut found = Vec::new();
        for text in &texts {
            let words =
                text.split(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '_');
            // Some characters outside ASCII that are no letters can stand in a name (`l·l`).
            let narrower = (!text.is_ascii())
                .then(|| text.split(|c: char| !c.is_alphanumeric() && c != '_'))
                .into_iter()
                .flatten();
            found.extend(
                words
                    .chain(narrower)
                    .filter_map(|word| self.imported.get(word)),
            );
        }
        found
    }

    /// A name in an annotation, or a word in a string there.
    fn note(&mut self, name: &str, used: bool) {
        let Some(name) = self.imported.get(name).copied() else {
            return;
        };
        if let Around::Signature(function, body) = self.around {
            let binder = self.model.annotation_binder(body, name);
            let scope = binder.map_or(ScopeId(0), |scope| scope.id);
            self.noted.push(Note {
                name,
                scope,
                function,
                used,
            });
        } else {
            self.elsewhere.insert(name);
        }
    }
}

/// Whether `stmt` is `TYPE_CHECKING = False`, which gives the name the value it has in `typing`.
fn is_false_flag(stmt: &Stmt) -> bool {
    let (target, value) = match stmt {
        Stmt::Assign(assign) => match &*assign.targets {
            [target] => (target, Some(&*assign.value)),
            _ => return false,
        },
        Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()),
        _ => return false,
    };
    target
        .as_name_expr()
        .is_some_and(|name| name.id.as_str() == "TYPE_CHECKING")
        && matches!(value, Some(Expr::BooleanLiteral(value)) if !value.value)
}

fn is_text(expr: &Expr) -> bool {
    matches!(expr, Expr::StringLiteral(_) | Expr::FString(_))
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
            _ if is_false_flag(stmt) => {}
            Stmt::FunctionDef(def) => {
                self.written.insert(def.name.as_str());
                let plain = around == Around::Plain && def.decorator_list.is_empty();
                let body = self.bodies.at(def.start().to_u32()).filter(|_| plain);
                def.decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                def.type_params
                    .iter()
                    .for_each(|params| self.visit_type_params(params));
                self.functions.push(def.name.as_str());
                let function = self.functions.len() - 1;
                self.around = body.map_or(Around::Other, |body| Around::Signature(function, body));
                self.visit_parameters(&def.parameters);
                def.returns
                    .iter()
                    .for_each(|returns| self.visit_annotation(returns));
                self.around = if plain { Around::Plain } else { Around::Other };
                self.visit_body(&def.body);
            }
            Stmt::ClassDef(class) => {
                self.written.insert(class.name.as_str());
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
        self.look(expr, false);
    }

    fn visit_annotation(&mut self, annotation: &'a Expr) {
        self.annotation(annotation);
    }

    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.written.insert(parameter.name.as_str());
        visitor::walk_parameter(self, parameter);
    }

    fn visit_except_handler(&mut self, handler: &'a ExceptHandler) {
        let ExceptHandler::ExceptHandler(caught) = handler;
        self.written.extend(caught.name.as_deref());
        visitor::walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        let name = match pattern {
            Pattern::MatchAs(part) => part.name.as_deref(),
            Pattern::MatchStar(part) => part.name.as_deref(),
            Pattern::MatchMapping(part) => part.rest().map(|name| name.as_str()),
            _ => None,
        };
        self.written.extend(name);
        visitor::walk_pattern(self, pattern);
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
            "def f(x: ' list[a.B, \"B\"]'): ...\n",
            "def f(x: Pair[int][B]): ...\n",
            "import typing as t\ndef f(x: B, y: t.Literal['B'], z: t.Annotated[int, 'B']): ...\n",
            "def f(x: B, y: Literal['B'], z: Annotated[int, 'B', g]): ...\ndef g(): ...\n",
            "def f(x: B): ...\ndef g(tc=1):\n    if tc: return ['a' + g(), 1 + 2]\n",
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
            "def f(x: B): ...\n@route\ndef g(x: Annotated[int, Depends(f)]): ...\n",
            "def f(x: B): ...\n@route\ndef g(x: 'Annotated[int, Depends(f)]'): ...\n",
            "def f(x: B): ...\nclass C: x: Annotated[int, f]\n",
            "def f(x: B, y: Lazy['B']): ...\nroute(f)\n",
            // No annotation uses the name.
            "def f(x: 'other.B'): ...\n",
            "def f(x: Literal['B']): ...\n",
            "import typing as t\ndef f(x: t.Literal['B']): ...\n",
            "def f(x: 'Literal[\"B\"]'): ...\n",
            "from typing import Literal as L, Annotated as A\ndef f(x: L['B'], y: A[int, 'B']): ...\n",
            "def f(x: Annotated[int, 'B']): ...\n",
            "def f(x: g('B')): ...\n",
            "def f(x: 'B is what it takes'): ...\n",
            "def f(x: f'{y}B'): ...\n",
            // A name that nobody can see.
            "def f(x: B): ...\n__all__ = ['f'] + ['B' + '']\n",
            "def f(x: B): ...\ndef load():\n    global __getattr__\n    def __getattr__(name): ...\n",
            "def f(x: B): return [B for B in x], [B for _ in x]\n",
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
    }

    /// Where another value of the guard's name may run the import.
    #[test]
    fn a_guard_that_may_run_keeps_its_import() {
        for (head, prune) in [
            ("def g(tc=True):\n    if tc:", false),
            ("def g(typing):\n    if typing.TYPE_CHECKING:", false),
            (
                "def g():\n    tc = 1\n    def h():\n        ...\n    if tc:",
                false,
            ),
            ("def g():\n    from b import on as tc\n    if tc:", false),
            (
                "def g(a):\n    from typing import TYPE_CHECKING as tc\n    if tc:",
                true,
            ),
            (
                "def g(a):\n    import typing\n    if typing.TYPE_CHECKING:",
                true,
            ),
            ("def g(a):\n    if not tc: b = 1\n    else:", true),
            (
                "def g():\n    from b import typing\n    if typing.TYPE_CHECKING:",
                false,
            ),
            // Another value beside the import, in the scope of the guard or from another one.
            (
                "def g():\n    from typing import TYPE_CHECKING as tc\n    tc = True\n    if tc:",
                false,
            ),
            ("tc |= True\ndef g():\n    if tc:", false),
            (
                "def on():\n    global tc\n    tc = True\ndef g():\n    if tc:",
                false,
            ),
            (
                "def g():\n    from typing import TYPE_CHECKING as tc\n    def on():\n        \
                 nonlocal tc\n        tc = True\n    if tc:",
                false,
            ),
            (
                "try: x()\nexcept E as typing: ...\ndef g():\n    if typing.TYPE_CHECKING:",
                false,
            ),
            (
                "match x:\n    case [*tc] | {**tc} | tc: ...\ndef g():\n    if tc:",
                false,
            ),
            ("def g():\n    if tc:\n        def tc(): ...", false),
            ("def g():\n    if tc:\n        class tc: ...", false),
            // No other value.
            (
                "TYPE_CHECKING = False\ndef g():\n    if TYPE_CHECKING:",
                true,
            ),
            (
                "TYPE_CHECKING: bool = False\ndef g(a):\n    a.tc = f(tc=1)\n    if TYPE_CHECKING:",
                true,
            ),
            ("def g(a, b):\n    a = b = False\n    if tc:", true),
            ("TYPE_CHECKING = True\ndef g():\n    if tc:", false),
        ] {
            let source = format!(
                "from __future__ import annotations\nimport typing\n\
                 from typing import TYPE_CHECKING as tc\n{head}\n        \
                 from a import B\n    def f(x: B): ...\n    f(1)\n"
            );
            let found = bindings(&source);
            assert_eq!(found.len(), 1, "{source}");
            assert_eq!(found[0].can_prune_type_checking_binding, prune, "{source}");
        }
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
