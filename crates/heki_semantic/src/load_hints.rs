//! The modules and files a module names in the calls that load them.

use crate::SemanticModel;
use crate::scope_names::ScopeNames;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Operator, Stmt};
use heki_ast::{ParsedModule, Ranged, Span, fstring_head, interpolated_expressions};
use rustc_hash::{FxHashMap, FxHashSet};

/// What a [`LoadHint`] is passed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
}

/// The text a call passes, as far as it is written in the source.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HintText {
    /// All of it.
    Literal(String),
    /// What it starts with, never empty: the text of an f-string before its first field, or the
    /// parts of a path before one that is no literal (`data/` of `Path("data") / name`).
    Prefix(String),
}

/// A module name or a relative path a call passes as a literal ([`SemanticModel::load_hints`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

impl SemanticModel {
    /// The module names and relative paths `module`, the module the model was built from, passes
    /// as string literals to the calls of [`LoadKind`], by position. Computed by a walk over the
    /// module.
    ///
    /// A hint does not prove that the module or file is loaded, or that it exists: the call may
    /// not run, `Path("a")` opens nothing, a relative path depends on the working directory, and
    /// a program can change it. No hint does not prove that nothing is loaded either. A call is
    /// left out when its name is not known to be the function (a name of the module, a function
    /// or a class around the call hides it, or it is bound by anything besides imports of the same
    /// function), when it passes no text that starts with a literal, when the path is absolute on
    /// Linux, macOS or Windows, and in code under `if TYPE_CHECKING:`.
    pub fn load_hints(&self, module: &ParsedModule) -> Vec<LoadHint> {
        let mut globals = Scope::new(ScopeNames::of(self, module.suite()), false);
        // A function that declares a name `global` binds the module's.
        for scope in self.scopes.iter().skip(1) {
            let bound = scope.bindings.iter().map(|b| &b.name);
            for name in bound.filter(|name| scope.global_decls.contains(name)) {
                globals.imports.insert(name.clone(), None);
            }
        }
        let mut finder = Finder {
            model: self,
            scopes: vec![globals],
            found: Vec::new(),
        };
        finder.visit_body(module.suite());
        finder.found.sort_by_key(|hint| hint.span);
        finder.found
    }
}

/// The names of a scope around the code being visited.
struct Scope {
    /// The names it binds, with the dotted name every binding imports, or `None`.
    imports: FxHashMap<String, Option<String>>,
    /// The names it declares `global`.
    globals: FxHashSet<String>,
    /// A class body, whose names only the code directly in it sees.
    class: bool,
}

impl Scope {
    fn new(names: ScopeNames<'_, '_>, class: bool) -> Self {
        let mut imports: FxHashMap<String, Option<String>> = FxHashMap::default();
        for (name, import) in names.live.bound {
            (imports.entry(name.to_owned()))
                .and_modify(|known| {
                    if *known != import {
                        *known = None;
                    }
                })
                .or_insert_with(|| import.clone());
        }
        Self {
            imports,
            globals: names.live.globals.into_iter().map(str::to_owned).collect(),
            class,
        }
    }
}

struct Finder<'m> {
    model: &'m SemanticModel,
    /// The scopes around the code being visited, the module's first.
    scopes: Vec<Scope>,
    found: Vec<LoadHint>,
}

impl Finder<'_> {
    /// The dotted name of what `expr`, a name or an attribute of one, names by the imports of the
    /// module: `importlib.import_module` for `load` after `from importlib import import_module as
    /// load`, `builtins.open` for a name no scope binds.
    fn dotted(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Name(name) => self.imported(&name.id),
            Expr::Attribute(attribute) => Some(format!(
                "{}.{}",
                self.dotted(&attribute.value)?,
                attribute.attr
            )),
            _ => None,
        }
    }

    fn imported(&self, name: &str) -> Option<String> {
        let (module, nested) = self.scopes.split_first()?;
        let innermost = nested.len().wrapping_sub(1);
        let binder = (nested.iter().enumerate().rev())
            .filter(|(i, scope)| !scope.class || *i == innermost)
            .map(|(_, scope)| scope)
            .find(|scope| scope.imports.contains_key(name) || scope.globals.contains(name))
            .filter(|scope| !scope.globals.contains(name))
            .unwrap_or(module);
        match binder.imports.get(name) {
            Some(import) => {
                let import = import.as_deref()?;
                let backport = import.strip_prefix("importlib_resources");
                Some(backport.map_or(import.to_owned(), |rest| {
                    format!("importlib.resources{rest}")
                }))
            }
            None => {
                let hidden = (self.model.star_imports.iter()).any(|star| !star.in_type_checking);
                (!hidden).then(|| format!("builtins.{name}"))
            }
        }
    }

    /// The path `call` makes when it is a `Path(...)` or a call of `importlib.resources`.
    fn path(&self, call: &ast::ExprCall) -> Option<PathText> {
        let callee = self.dotted(&call.func)?;
        if callee == "pathlib.Path" {
            let mut path = PathText::new(LoadKind::Path, None);
            path.join(&call.arguments.args);
            return Some(path);
        }
        let function = callee.strip_prefix("importlib.resources.")?;
        let anchor = ["anchor", "package"]
            .iter()
            .find_map(|name| call.arguments.find_argument_value(name, 0));
        let mut path = PathText::new(LoadKind::Resource, anchor.and_then(literal));
        let names = call.arguments.args.get(1..).unwrap_or_default();
        match function {
            "files" => {}
            // Before Python 3.13 the encoding could follow the one name by position.
            "read_text" | "open_text" if call.arguments.find_keyword("encoding").is_none() => {
                path.join(names.get(..1).unwrap_or_default());
            }
            "read_text" | "open_text" | "read_binary" | "open_binary" | "path" | "is_resource" => {
                path.join(names);
            }
            _ => return None,
        }
        if let Some(resource) = call.arguments.find_keyword("resource") {
            path.join(std::slice::from_ref(&resource.value));
        }
        Some(path)
    }

    /// The hint of a call that is no path to join to.
    fn call(&self, call: &ast::ExprCall) -> Option<LoadHint> {
        let arguments = &call.arguments;
        let (kind, name) = match self.dotted(&call.func)?.as_str() {
            "importlib.import_module" => (LoadKind::Import, "name"),
            // A level counts the dots of a relative import, which the name does not have.
            "builtins.__import__" | "importlib.__import__"
                if arguments.find_argument("level", 4).is_none() =>
            {
                (LoadKind::Import, "name")
            }
            "builtins.open" | "io.open" => (LoadKind::Open, "file"),
            _ => return None,
        };
        let mut text = PathText::new(kind, None);
        text.join(std::slice::from_ref(
            arguments.find_argument_value(name, 0)?,
        ));
        if kind == LoadKind::Import {
            text.anchor = arguments
                .find_argument_value("package", 1)
                .and_then(literal);
        }
        text.hint(Span::from(call.range()))
    }

    /// Visit `visit` with the names of `scope` around it.
    fn within(&mut self, scope: Scope, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(scope);
        visit(self);
        self.scopes.pop();
    }
}

impl<'a> Visitor<'a> for Finder<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.model.in_type_checking(stmt.start().to_u32()) {
            return;
        }
        match stmt {
            Stmt::FunctionDef(def) => {
                def.decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                self.visit_parameters(&def.parameters);
                let names = ScopeNames::of_function(self.model, def);
                self.within(Scope::new(names, false), |f| f.visit_body(&def.body));
            }
            Stmt::ClassDef(class) => {
                class
                    .decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                class
                    .arguments
                    .iter()
                    .for_each(|arguments| self.visit_arguments(arguments));
                let names = ScopeNames::of(self.model, &class.body);
                self.within(Scope::new(names, true), |f| f.visit_body(&class.body));
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        // The expression a path is joined to, and what is joined, the last part first.
        let mut parts = Vec::new();
        let mut base = expr;
        while let Some((left, right)) = joined(base) {
            parts.push(right);
            base = left;
        }
        let path = base.as_call_expr().and_then(|call| self.path(call));
        if let Some(mut path) = path {
            parts.iter().rev().for_each(|part| path.join(part));
            self.found.extend(path.hint(Span::from(expr.range())));
        } else if let Expr::Call(call) = base {
            self.found.extend(self.call(call));
        }
        match base {
            Expr::Lambda(lambda) => {
                let mut names = ScopeNames::new(self.model);
                if let Some(parameters) = &lambda.parameters {
                    self.visit_parameters(parameters);
                    names.bind_parameters(parameters);
                }
                self.within(Scope::new(names, false), |f| f.visit_expr(&lambda.body));
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_) => {
                let mut names = ScopeNames::new(self.model);
                let targets = generators(base).iter().map(|g| &g.target);
                targets.for_each(|target| names.visit_expr(target));
                self.within(Scope::new(names, false), |f| visitor::walk_expr(f, base));
            }
            _ => visitor::walk_expr(self, base),
        }
        for part in parts.iter().rev().copied().flatten() {
            self.visit_expr(part);
        }
    }
}

/// The `for` clauses of a comprehension, none for any other expression.
fn generators(expr: &Expr) -> &[ast::Comprehension] {
    match expr {
        Expr::ListComp(c) => &c.generators,
        Expr::SetComp(c) => &c.generators,
        Expr::DictComp(c) => &c.generators,
        Expr::Generator(c) => &c.generators,
        _ => &[],
    }
}

/// The path `expr` joins to, and what it joins: `a / b`, `a.joinpath(b, c)`.
fn joined(expr: &Expr) -> Option<(&Expr, &[Expr])> {
    match expr {
        Expr::BinOp(join) if join.op == Operator::Div => {
            Some((&join.left, std::slice::from_ref(&*join.right)))
        }
        Expr::Call(call) => {
            let method =
                (call.func.as_attribute_expr()).filter(|a| a.attr.as_str() == "joinpath")?;
            Some((&method.value, &call.arguments.args))
        }
        _ => None,
    }
}

/// The text of a string literal or of an f-string without fields.
fn literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::StringLiteral(string) => Some(string.value.to_str().to_owned()),
        _ => fstring_head(expr).filter(|_| interpolated_expressions(expr).is_empty()),
    }
}

/// A module name, or a path joined from its parts.
struct PathText {
    kind: LoadKind,
    anchor: Option<String>,
    text: String,
    /// Something that is no literal follows the text.
    open: bool,
}

impl PathText {
    fn new(kind: LoadKind, anchor: Option<String>) -> Self {
        Self {
            kind,
            anchor,
            text: String::new(),
            open: false,
        }
    }

    /// Add `parts` as `pathlib` joins them: an absolute one takes the place of those before it.
    fn join(&mut self, parts: &[Expr]) {
        for part in parts {
            if self.open {
                return;
            }
            let whole = literal(part);
            self.open = whole.is_none();
            let text = whole.or_else(|| fstring_head(part)).unwrap_or_default();
            if is_absolute(&text) {
                self.text.clear();
            } else if !self.text.is_empty()
                && !self.text.ends_with('/')
                && (self.open || !text.is_empty())
            {
                self.text.push('/');
            }
            self.text.push_str(&text);
        }
    }

    fn hint(self, span: Span) -> Option<LoadHint> {
        if self.text.is_empty() || self.kind != LoadKind::Import && is_absolute(&self.text) {
            return None;
        }
        Some(LoadHint {
            kind: self.kind,
            span,
            text: if self.open {
                HintText::Prefix(self.text)
            } else {
                HintText::Literal(self.text)
            },
            anchor: self.anchor,
        })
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
