//! What the code of a module may do that a caller has to know before it runs the module beside
//! others, keeps a result of it, or imports it again.

use crate::walk::{Below, FunctionBodies};
use crate::{ScopeId, ScopeKind, SemanticModel, top_level::target_names};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Stmt};
use heki_ast::{ParsedModule, Ranged, Span, TextRange};
use holders::{Block, Holders, class_at, given_names, is_class, path};
use names::Counts;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use std::borrow::Cow;
use std::ops::{BitOr, BitOrAssign};

mod holders;
mod names;
#[cfg(test)]
mod tests;

/// A set of things code may do ([`SemanticModel::hazards`]). Each is told by names of the standard
/// library and by the shape of the code, never by names of other libraries.
///
/// A flag that is not set proves nothing about code the module calls: a function of another
/// module, a library, or a C extension can do all of it.
///
/// It is saved as a list of the names of its flags, such as `["mutates_sys_state"]`. A name this
/// version does not know is an error, so that no flag is lost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ModuleHazardFlags(u16);

impl ModuleHazardFlags {
    /// Reads docstrings, source text, or line numbers, which can change while
    /// [`crate::semantic_fingerprint`] stays the same: `__doc__`, `doctest`, `inspect.getsource`
    /// and what else of `inspect` gives lines or docstrings, `linecache`, `f_lineno`,
    /// `co_firstlineno`. The text of tracebacks and warnings is not looked for.
    pub const INTROSPECTS_SOURCE_OR_DOC: Self = Self(1);
    /// Changes what the whole process shares: the working directory, the umask, environment
    /// variables (`os.putenv`, any change of `os.environ`), signal handlers, the locale.
    pub const MUTATES_PROCESS_STATE: Self = Self(1 << 1);
    /// Changes what `sys` holds: `sys.modules`, `sys.path` and the other lists and mappings of the
    /// import system, `sys.argv`, any attribute of `sys` given another value (`sys.stdout = ...`),
    /// trace functions and limits.
    pub const MUTATES_SYS_STATE: Self = Self(1 << 2);
    /// Loads a module that the call does not name: `import_module(name)`, and every use of
    /// `__import__`, `importlib.reload`, `runpy`, and other functions that load by a name or a
    /// path. `import_module("a.b")` does not count: [`SemanticModel::load_hints`] tells it.
    pub const USES_DYNAMIC_IMPORT: Self = Self(1 << 3);
    /// Reaches attributes or variables whose names the code does not show: `getattr` without a
    /// literal name, `setattr`, `delattr`, `globals()`, `locals()`, `vars()`, `eval`, `exec`,
    /// `__dict__`. Names used that way are invisible to every other flag.
    pub const USES_DYNAMIC_ATTR_OR_GLOBALS: Self = Self(1 << 4);
    /// Does more than bind names when the module is imported: a call, a decorator, a write to an
    /// attribute or an item, wherever in the module body, class bodies and default arguments
    /// included. The imports themselves do not count, and neither do operators, iteration, and
    /// attribute reads, which can run code too.
    pub const HAS_IMPORT_SIDE_EFFECTS: Self = Self(1 << 5);
    /// Uses a clock, random numbers, a socket, or another process: `time.time`, `datetime.now`,
    /// `random`, `uuid.uuid4`, `os.urandom`, `socket`, `subprocess`, `os.system`.
    ///
    /// **Its absence is no proof of purity.** Functions of other modules, libraries and C
    /// extensions stay opaque, and so do files and databases. Use the flag to set code apart
    /// (never to keep its results, always to run it alone), not to declare other code safe.
    pub const USES_NON_DETERMINISTIC_CALLS: Self = Self(1 << 6);

    const ALL: Self = Self((1 << 7) - 1);

    /// Whether every flag of `flags` is set.
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    /// Whether a flag of `flags` is set.
    pub const fn intersects(self, flags: Self) -> bool {
        self.0 & flags.0 != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The names of the flags that are set, as they are saved.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        let set = FLAG_NAMES
            .into_iter()
            .filter(move |(flag, _)| self.contains(*flag));
        set.map(|(_, name)| name)
    }
}

const FLAG_NAMES: [(ModuleHazardFlags, &str); 7] = [
    (
        ModuleHazardFlags::INTROSPECTS_SOURCE_OR_DOC,
        "introspects_source_or_doc",
    ),
    (
        ModuleHazardFlags::MUTATES_PROCESS_STATE,
        "mutates_process_state",
    ),
    (ModuleHazardFlags::MUTATES_SYS_STATE, "mutates_sys_state"),
    (
        ModuleHazardFlags::USES_DYNAMIC_IMPORT,
        "uses_dynamic_import",
    ),
    (
        ModuleHazardFlags::USES_DYNAMIC_ATTR_OR_GLOBALS,
        "uses_dynamic_attr_or_globals",
    ),
    (
        ModuleHazardFlags::HAS_IMPORT_SIDE_EFFECTS,
        "has_import_side_effects",
    ),
    (
        ModuleHazardFlags::USES_NON_DETERMINISTIC_CALLS,
        "uses_non_deterministic_calls",
    ),
];

impl BitOr for ModuleHazardFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for ModuleHazardFlags {
    fn bitor_assign(&mut self, other: Self) {
        *self = *self | other;
    }
}

impl Serialize for ModuleHazardFlags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.names().collect::<Vec<_>>())
    }
}

impl<'de> Deserialize<'de> for ModuleHazardFlags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut flags = Self::default();
        for name in Vec::<Cow<'de, str>>::deserialize(deserializer)? {
            let known = FLAG_NAMES.into_iter().find(|(_, known)| *known == name);
            let (flag, _) =
                known.ok_or_else(|| D::Error::custom(format!("unknown flag `{name}`")))?;
            flags |= flag;
        }
        Ok(flags)
    }
}

/// What some code does, as far as its source tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Hazards {
    /// What a name in the code stands for.
    pub flags: ModuleHazardFlags,
    /// What the code may do besides, where heki cannot tell: it hands `os.environ` or the module
    /// `os` to other code, reads a name that only `from m import *` can bind, or runs text (`exec`).
    pub open: ModuleHazardFlags,
}

impl Hazards {
    /// Whether the code does one of `flags` or heki cannot tell: what a caller asks that must not
    /// miss one.
    pub const fn may(self, flags: ModuleHazardFlags) -> bool {
        self.flags.intersects(flags) || self.open.intersects(flags)
    }

    const fn is_empty(self) -> bool {
        self.flags.is_empty() && self.open.is_empty()
    }

    fn add(&mut self, flags: ModuleHazardFlags, certain: bool) {
        *(if certain {
            &mut self.flags
        } else {
            &mut self.open
        }) |= flags;
    }
}

/// [`Hazards`] of a module and of its parts ([`SemanticModel::hazards`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModuleHazards {
    /// All of the module: `at_import`, the `functions`, and the functions it only imports or gives
    /// another name (`from os import chdir`, `cd = os.chdir`), which other modules can take from it.
    pub module: Hazards,
    /// What runs when the module is imported: its body, class bodies, decorators, default
    /// arguments.
    pub at_import: Hazards,
    /// The functions, methods and lambdas inside no other function that do or may do something, by
    /// position. What a function defined in another does counts to the outer one.
    pub functions: Vec<FunctionHazards>,
}

/// [`Hazards`] of one function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FunctionHazards {
    /// Python's `__qualname__`: `run`, `Shop.run`, `<lambda>`. Several functions may share one, as
    /// two definitions in the branches of an `if` do.
    pub qualname: String,
    /// The `def` statement with its decorators, or the lambda.
    pub span: Span,
    pub hazards: Hazards,
}

impl SemanticModel {
    /// What `module`, the module the model was built from, may do when it is imported and when its
    /// functions run. Computed by a walk over the module. Comments, strings, docstrings, and code
    /// under `if TYPE_CHECKING:` or `if __name__ == "__main__":` do not count.
    ///
    /// Names are followed through imports, wherever they stand and whatever they are called, and
    /// through assignments of one name to another (`cd = os.chdir`) and defaults of the parameters
    /// of a `def` (`def f(cd=os.chdir)`). A parameter or a local variable with the name of an import
    /// does not count. A name with several bindings counts for each. A function counts where it is
    /// called or handed on (`run(os.chdir)`), but not where it is only compared or stands in an
    /// annotation. What takes it from there does not count again: the code of `run`, or code that
    /// reads it from a list, from `(cd := os.chdir)`, or from the parameter of a lambda.
    ///
    /// The flags do not say what other modules do, and some ways to the same functions are not
    /// followed: a module or a value taken from another module (`from helpers import os`,
    /// `helpers.env["A"] = "1"`), from `sys.modules` or from what `import_module` returns, and one
    /// kept in an attribute or a container. A module that imports a function under a name of its
    /// own (`from os import chdir as cd`) has the flag in [`ModuleHazards::module`], so a caller
    /// that asks every module that one loads finds it.
    ///
    /// Store the version of this crate beside a saved answer: another version may know more names.
    pub fn hazards(&self, module: &ParsedModule) -> ModuleHazards {
        let bodies = FunctionBodies::of(self, module.suite());
        let holders = Holders::of(self, &bodies, module.suite());
        let mut search = Search {
            model: self,
            bodies,
            holders,
            at: At {
                block: Block::body(ScopeId(0)),
                function: None,
                role: Role::Handed,
            },
            class: None,
            found: ModuleHazards::default(),
        };
        search.imported_functions();
        search.visit_body(module.suite());
        let mut found = search.found;
        found
            .functions
            .retain(|function| !function.hazards.is_empty());
        found.functions.sort_by_key(|function| function.span);
        let parts = (found.functions.iter()).map(|function| function.hazards);
        for part in parts.chain([found.at_import]) {
            found.module.add(part.flags, true);
            found.module.add(part.open, false);
        }
        found
    }
}

/// What the code around an expression does with its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Calls it.
    Called,
    /// Passes, returns or keeps it, so that other code may call or change it.
    Handed,
    /// Reads it and keeps nothing: an operand, what a loop goes over.
    Looked,
    /// Changes what it holds: an item set or deleted, `+=`.
    Changed,
    /// Gives it another value.
    Stored,
    /// Gives it a name that [`Holders`] follows.
    Named,
    /// Is an annotation: a type, not a use.
    Noted,
}

/// Where an expression stands.
#[derive(Clone, Copy)]
struct At {
    block: Block,
    /// The function whose call runs it (an index into [`ModuleHazards::functions`]); `None` for
    /// what the import runs.
    function: Option<usize>,
    role: Role,
}

impl At {
    fn with(self, role: Role) -> Self {
        Self { role, ..self }
    }

    /// Where a part of the expression stands that `role` applies to outside annotations.
    fn part(self, role: Role) -> Self {
        self.with(if self.role == Role::Noted {
            Role::Noted
        } else {
            role
        })
    }
}

struct Search<'a> {
    model: &'a SemanticModel,
    bodies: FunctionBodies,
    holders: Holders<'a>,
    /// Where the statement being visited stands.
    at: At,
    /// The qualified name of the class whose body is being visited, outside functions.
    class: Option<&'a str>,
    found: ModuleHazards,
}

impl<'a> Search<'a> {
    fn imported_functions(&mut self) {
        for place in &self.holders.imported {
            if let Some((_, Counts::Used, flags)) = names::entry(place) {
                self.found.module.add(*flags, true);
            }
        }
    }

    fn count(&mut self, at: At, flags: ModuleHazardFlags, certain: bool) {
        match at.function.and_then(|i| self.found.functions.get_mut(i)) {
            Some(function) => {
                let import = ModuleHazardFlags::HAS_IMPORT_SIDE_EFFECTS;
                (function.hazards).add(ModuleHazardFlags(flags.0 & !import.0), certain);
            }
            None => self.found.at_import.add(flags, certain),
        }
    }

    /// Something that runs code or changes an object, whatever it is.
    fn acts(&mut self, at: At, certain: bool) {
        if at.function.is_none() {
            self.count(at, ModuleHazardFlags::HAS_IMPORT_SIDE_EFFECTS, certain);
        }
    }

    fn look(&mut self, expr: &'a Expr, role: Role) {
        let mut below = Below::new(expr, self.at.with(role));
        while let Some((expr, at)) = below.next() {
            below.at = at.part(Role::Handed);
            self.expression(expr, at, &mut below);
        }
    }

    fn expression(&mut self, expr: &'a Expr, at: At, below: &mut Below<'a, At>) {
        match expr {
            Expr::Name(name) if !name.ctx.is_load() && at.role != Role::Changed => {}
            Expr::Name(_) => self.path(expr, None, at, below),
            Expr::Attribute(attribute) if attribute.ctx.is_load() => {
                self.path(expr, None, at, below);
            }
            Expr::Attribute(_) => {
                self.acts(at, true);
                self.path(expr, None, at.with(Role::Stored), below);
            }
            Expr::Subscript(item) => {
                let role = if item.ctx.is_load() {
                    at.part(Role::Looked)
                } else {
                    self.acts(at, true);
                    at.with(Role::Changed)
                };
                below.add(&item.value, role);
                below.add(&item.slice, below.at);
            }
            Expr::Call(call) => self.call(expr, call, at, below),
            Expr::Lambda(lambda) => {
                let parameters = lambda.parameters.as_deref();
                for parameter in parameters.into_iter().flat_map(ast::Parameters::iter) {
                    parameter
                        .default()
                        .into_iter()
                        .for_each(|d| below.visit_expr(d));
                }
                let names = (parameters.into_iter().flat_map(ast::Parameters::iter))
                    .map(|parameter| parameter.name().as_str());
                let block = self.holders.block_inside(at.block, names.collect());
                let function = self.function(at, "<lambda>", expr.range());
                below.add(
                    &lambda.body,
                    At {
                        block,
                        function,
                        role: Role::Handed,
                    },
                );
            }
            Expr::ListComp(c) => self.comprehension(&c.generators, &[&c.elt], at, below),
            Expr::SetComp(c) => self.comprehension(&c.generators, &[&c.elt], at, below),
            Expr::Generator(c) => self.comprehension(&c.generators, &[&c.elt], at, below),
            Expr::DictComp(c) => {
                let elements: Vec<&Expr> =
                    c.key.as_deref().into_iter().chain([&*c.value]).collect();
                self.comprehension(&c.generators, &elements, at, below);
            }
            Expr::Dict(dict) => {
                for item in &dict.items {
                    let unpacked = item.key.is_none();
                    item.key.iter().for_each(|key| below.visit_expr(key));
                    let role = if unpacked { Role::Looked } else { Role::Handed };
                    below.add(&item.value, at.part(role));
                }
            }
            Expr::Compare(_)
            | Expr::BinOp(_)
            | Expr::UnaryOp(_)
            | Expr::FString(_)
            | Expr::Starred(_) => {
                below.at = at.part(Role::Looked);
                visitor::walk_expr(below, expr);
            }
            _ => visitor::walk_expr(below, expr),
        }
    }

    fn call(&mut self, expr: &'a Expr, call: &'a ast::ExprCall, at: At, below: &mut Below<'a, At>) {
        // `getattr(os, "environ")` is the attribute.
        if !std::ptr::eq(path(expr).0, expr) {
            return self.path(expr, None, at, below);
        }
        self.acts(at, at.role != Role::Noted);
        let reads = self
            .holders
            .is_builtin(&call.func, at.block, &names::READERS);
        below.at = at.with(if reads { Role::Looked } else { Role::Handed });
        below.visit_arguments(&call.arguments);
        self.path(&call.func, Some(call), at.with(Role::Called), below);
    }

    fn comprehension(
        &mut self,
        generators: &'a [ast::Comprehension],
        elements: &[&'a Expr],
        at: At,
        below: &mut Below<'a, At>,
    ) {
        let mut names = Vec::new();
        generators
            .iter()
            .for_each(|each| target_names(&each.target, &mut names));
        let inside = At {
            block: self.holders.block_inside(at.block, names),
            ..at
        };
        for (i, each) in generators.iter().enumerate() {
            // The first iterable is evaluated outside.
            let around = if i == 0 { at } else { inside };
            below.add(&each.iter, around.part(Role::Looked));
            below.add(&each.target, inside.part(Role::Handed));
            (each.ifs.iter()).for_each(|test| below.add(test, inside.part(Role::Looked)));
        }
        (elements.iter()).for_each(|element| below.add(element, inside.part(Role::Handed)));
    }

    /// A name with the attributes taken of it, or such attributes of another expression.
    fn path(
        &mut self,
        expr: &'a Expr,
        call: Option<&'a ast::ExprCall>,
        at: At,
        below: &mut Below<'a, At>,
    ) {
        let (base, attributes, named) = path(expr);
        for call in named {
            self.acts(at, at.role != Role::Noted);
            (call.arguments.args.iter().skip(2)).for_each(|default| below.visit_expr(default));
        }
        for (i, attribute) in attributes.iter().enumerate() {
            let written = at.role == Role::Stored && i + 1 == attributes.len();
            for (name, flags) in names::ATTRIBUTES {
                let gives = !written || flags != ModuleHazardFlags::INTROSPECTS_SOURCE_OR_DOC;
                if name == *attribute && gives {
                    self.count(at, flags, true);
                }
            }
        }
        let Expr::Name(name) = base else {
            // A callee that is no name is looked at like any other expression.
            return below.add(base, at.part(Role::Looked));
        };
        let name = name.id.as_str();
        if name == "__doc__" && at.role != Role::Changed {
            self.count(at, ModuleHazardFlags::INTROSPECTS_SOURCE_OR_DOC, true);
        }
        let held = self.holders.held(name, at.block);
        // A name that only a star import binds is not followed.
        let role = match at.role {
            Role::Named if !held.certain => Role::Handed,
            role => role,
        };
        for place in held.places {
            let Some(found) = used(place, &attributes, role, call) else {
                continue;
            };
            if found.only_named {
                self.found.module.add(found.flags, true);
                continue;
            }
            self.count(at, found.flags, found.certain && held.certain);
            if matches!(found.name, "builtins.eval" | "builtins.exec") {
                self.count(at, ModuleHazardFlags::ALL, false);
            }
        }
    }

    /// The function that what `definition` holds counts to: the one around it, or itself.
    fn function(&mut self, at: At, name: &str, definition: TextRange) -> Option<usize> {
        if at.function.is_some() {
            return at.function;
        }
        self.found.functions.push(FunctionHazards {
            qualname: match self.class {
                Some(class) => format!("{class}.{name}"),
                None => name.to_owned(),
            },
            span: Span::from(definition),
            hazards: Hazards::default(),
        });
        Some(self.found.functions.len() - 1)
    }
}

impl<'a> Visitor<'a> for Search<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let start = stmt.start().to_u32();
        if self.model.in_type_checking(start) || self.model.in_main_guard(start) {
            return;
        }
        match stmt {
            Stmt::FunctionDef(def) => self.function_def(def),
            Stmt::ClassDef(class) => self.class_def(class),
            Stmt::Assign(assign) => {
                self.look(&assign.value, self.role_of_value(stmt));
                assign
                    .targets
                    .iter()
                    .for_each(|target| self.visit_expr(target));
            }
            Stmt::AnnAssign(assign) => {
                // Python evaluates no annotation of a variable in a function.
                let scope = self.model.scope(self.at.block.scope);
                if scope.is_none_or(|scope| scope.kind != ScopeKind::Function) {
                    self.visit_annotation(&assign.annotation);
                }
                let role = self.role_of_value(stmt);
                assign.value.iter().for_each(|value| self.look(value, role));
                if assign.value.is_some() {
                    self.visit_expr(&assign.target);
                }
            }
            Stmt::AugAssign(assign) => {
                self.visit_expr(&assign.value);
                self.look(&assign.target, Role::Changed);
            }
            Stmt::TypeAlias(alias) => {
                self.look(&alias.value, Role::Noted);
                alias
                    .type_params
                    .iter()
                    .for_each(|params| self.visit_type_params(params));
            }
            Stmt::For(each) => {
                self.look(&each.iter, Role::Looked);
                self.visit_expr(&each.target);
                self.visit_body(&each.body);
                self.visit_body(&each.orelse);
            }
            Stmt::With(_) => {
                // Python calls `__enter__` and `__exit__`.
                self.acts(self.at, false);
                visitor::walk_stmt(self, stmt);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        self.look(expr, self.at.role);
    }

    fn visit_annotation(&mut self, annotation: &'a Expr) {
        if !self.model.has_future_annotations {
            self.look(annotation, Role::Noted);
        }
    }

    fn visit_type_params(&mut self, params: &'a ast::TypeParams) {
        let around = self.at;
        self.at.role = Role::Noted;
        visitor::walk_type_params(self, params);
        self.at = around;
    }
}

impl<'a> Search<'a> {
    /// What an assignment does with its value: another name for it is followed, but not one that
    /// becomes an attribute of a class.
    fn role_of_value(&self, stmt: &Stmt) -> Role {
        if !is_class(self.model, self.at.block.scope) && given_names(stmt).is_some() {
            Role::Named
        } else {
            Role::Handed
        }
    }

    fn decorators(&mut self, decorators: &'a [ast::Decorator]) {
        for decorator in decorators {
            let plain = ["classmethod", "property", "staticmethod"];
            let block = self.at.block;
            if !(self.holders).is_builtin(&decorator.expression, block, &plain) {
                self.acts(self.at, true);
            }
            self.visit_expr(&decorator.expression);
        }
    }

    fn function_def(&mut self, def: &'a ast::StmtFunctionDef) {
        self.decorators(&def.decorator_list);
        self.visit_parameters(&def.parameters);
        def.type_params
            .iter()
            .for_each(|params| self.visit_type_params(params));
        def.returns
            .iter()
            .for_each(|returns| self.visit_annotation(returns));
        let around = self.at;
        let scope = self.bodies.at(def.start().to_u32());
        self.at = At {
            block: scope.map_or(around.block, Block::body),
            function: self.function(around, def.name.as_str(), def.range()),
            ..around
        };
        self.visit_body(&def.body);
        self.at = around;
    }

    fn class_def(&mut self, class: &'a ast::StmtClassDef) {
        self.decorators(&class.decorator_list);
        class
            .type_params
            .iter()
            .for_each(|params| self.visit_type_params(params));
        if let Some(arguments) = &class.arguments {
            // The class of a base, or the one `metaclass` names, makes the class, and a base may
            // have an `__init_subclass__`.
            let block = self.at.block;
            let mut plain = |base: &'a Expr| self.holders.is_free(base, block);
            if !arguments.keywords.is_empty() || !arguments.args.iter().all(&mut plain) {
                self.acts(self.at, false);
            }
            self.visit_arguments(arguments);
        }
        let around = (self.at, self.class);
        if let Some(info) = class_at(self.model, class.start().to_u32()) {
            self.at.block = Block::body(info.scope);
            self.class = Some(&info.qualname);
        }
        self.visit_body(&class.body);
        (self.at, self.class) = around;
    }
}

/// What the use of a place of [`names`] means.
struct Use {
    name: &'static str,
    flags: ModuleHazardFlags,
    certain: bool,
    /// The code only gives it another name, which is followed.
    only_named: bool,
}

/// The use of `attributes` of `place`, or of `place` itself without any, as `role` tells; `call` is
/// the call for [`Role::Called`].
fn used(
    place: &'static str,
    attributes: &[&str],
    role: Role,
    call: Option<&ast::ExprCall>,
) -> Option<Use> {
    let mut rest = attributes.iter();
    let mut place = place;
    let (name, counts, flags) = loop {
        if let Some(entry) = names::entry(place) {
            break *entry;
        }
        let Some(attribute) = rest.next() else {
            // Whoever gets a module or a class can use all of it.
            return (role == Role::Handed).then(|| Use {
                name: place,
                flags: names::flags_below(place),
                certain: false,
                only_named: false,
            });
        };
        place = names::leads_to(place, attribute)?;
    };
    let below = rest.next();
    let (counts, certain) = match (counts, below) {
        (Counts::Used | Counts::Unnamed, Some(_)) => (role != Role::Noted, true),
        (Counts::Used, None) => {
            let uses = matches!(role, Role::Called | Role::Handed | Role::Named);
            (uses, true)
        }
        (Counts::Unnamed, None) => {
            let says = call.is_some_and(|call| says_name(name, &call.arguments));
            let uses = role == Role::Handed || role == Role::Called && !says;
            (uses, true)
        }
        (Counts::Changed, Some(method)) => {
            let changes = role != Role::Noted && !names::LOOKS.contains(method);
            (changes, true)
        }
        (Counts::Changed, None) => {
            let changes = matches!(role, Role::Stored | Role::Changed);
            (changes || role == Role::Handed, changes)
        }
        (Counts::Rebound, below) => (below.is_none() && role == Role::Stored, true),
    };
    counts.then_some(Use {
        name,
        flags,
        certain,
        only_named: role == Role::Named && below.is_none(),
    })
}

/// Whether a call of the function `name` says by literals what it takes.
fn says_name(name: &str, arguments: &ast::Arguments) -> bool {
    let unpacked = arguments.args.iter().any(Expr::is_starred_expr)
        || arguments
            .keywords
            .iter()
            .any(|keyword| keyword.arg.is_none());
    if name != "importlib.import_module" {
        return !unpacked && arguments.args.iter().all(Expr::is_string_literal_expr);
    }
    // The module's own package is known to who knows the module.
    let own = |e: &Expr| {
        let name = e.as_name_expr().map(|name| name.id.as_str());
        e.is_string_literal_expr() || matches!(name, Some("__package__" | "__name__"))
    };
    let argument = |name, at| arguments.find_argument_value(name, at);
    !unpacked
        && argument("name", 0).is_some_and(Expr::is_string_literal_expr)
        && argument("package", 1).is_none_or(own)
}
