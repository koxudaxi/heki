//! Module- and function-level state mutations, process-wide hazards, and source/frame
//! introspection queries resolved over [`SemanticModel`] scopes and imports.

use crate::{NameResolution, ScopeId, ScopeKind, SemanticModel};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Number, Stmt, UnaryOp};
use heki_ast::{LineIndex, ParsedModule, Ranged, Span, dotted_name};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Process-wide or interpreter-wide mutations and side effects unsafe for shared-process or
/// shared-sub-interpreter test execution without isolation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessHazards {
    /// Writes or deletes in `os.environ`, `os.putenv`, `os.unsetenv`, or `monkeypatch.setenv` /
    /// `delenv`.
    pub env_mutation: bool,
    /// `os.chdir`, `os.fchdir`, `os.chroot`, `os.umask`, or `monkeypatch.chdir`.
    pub cwd_or_umask: bool,
    /// Mutations of `sys.modules`, `sys.path`, `sys.meta_path`, `sys.path_hooks`,
    /// `monkeypatch.syspath_prepend`, or `importlib.reload`.
    pub sys_modules_or_path: bool,
    /// `signal.signal`, `signal.pthread_sigmask`, `signal.setitimer`, `signal.alarm`, or
    /// `locale.setlocale`.
    pub signal_or_locale: bool,
    /// `tracemalloc`, `faulthandler`, `sys.settrace`, `sys.setprofile`, `sys.monitoring`,
    /// `sys.setrecursionlimit`, `sys.setswitchinterval`, `gc.disable`, `gc.set_threshold`,
    /// `asyncio.set_event_loop`, `asyncio.set_event_loop_policy`, or `ctypes`.
    pub interpreter_global: bool,
    /// Time or monkeypatch state frameworks (`time_machine`, `_time_machine`, `freezegun`,
    /// `unittest.mock.patch` / `stopall`, `monkeypatch.setattr` / `delattr` / `setitem` /
    /// `delitem`, `pytester`, `testdir`).
    pub runtime_patching: bool,
    /// `__import__`, `importlib.import_module`, or `from ... import *`.
    pub dynamic_import: bool,
}

impl ProcessHazards {
    /// Union two hazard summaries.
    pub fn union(&mut self, other: Self) {
        self.env_mutation |= other.env_mutation;
        self.cwd_or_umask |= other.cwd_or_umask;
        self.sys_modules_or_path |= other.sys_modules_or_path;
        self.signal_or_locale |= other.signal_or_locale;
        self.interpreter_global |= other.interpreter_global;
        self.runtime_patching |= other.runtime_patching;
        self.dynamic_import |= other.dynamic_import;
    }

    /// True when the code mutates OS-process-wide state that crosses `PEP 734` sub-interpreter
    /// boundaries (`environ`, working directory, `umask`, signals, locale, `tracemalloc`,
    /// `faulthandler`, `ctypes`, `time_machine`, `pytester`).
    pub fn requires_process_isolation(&self) -> bool {
        self.env_mutation
            || self.cwd_or_umask
            || self.signal_or_locale
            || self.interpreter_global
            || self.runtime_patching
    }

    /// True when any process, interpreter, or dynamic-import hazard is present.
    pub fn any(&self) -> bool {
        self.requires_process_isolation() || self.sys_modules_or_path || self.dynamic_import
    }
}

/// Source-text, docstring, or line-number introspection that makes AST-normalized caching or
/// line-number remapping observable to the program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntrospectionUses {
    /// Reads `.__doc__`, calls `inspect.getdoc` / `inspect.cleandoc`, or imports/uses `doctest`.
    pub docstrings: bool,
    /// Calls `inspect.getsource`, `getsourcelines`, `findsource`, `getframeinfo`, `currentframe`,
    /// `stack`, `trace`, `linecache`, `traceback.extract_stack`, `sys._getframe`, or reads frame /
    /// code line attributes (`f_lineno`, `co_firstlineno`, `co_lines`, `co_positions`,
    /// `co_lnotab`).
    pub source_or_lines: bool,
}

impl IntrospectionUses {
    pub fn union(&mut self, other: Self) {
        self.docstrings |= other.docstrings;
        self.source_or_lines |= other.source_or_lines;
    }

    pub fn any(&self) -> bool {
        self.docstrings || self.source_or_lines
    }
}

/// State-mutation and effect summary of one function or method ([`ModuleHazards::functions`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionHazards {
    pub scope: Option<ScopeId>,
    pub name: String,
    pub span: Span,
    pub def_line: u32,
    pub is_async: bool,
    /// Declares `global` (rebinds or deletes a module variable).
    pub declares_global: bool,
    /// Declares `nonlocal` targeting a scope outside this function's own nested closures.
    pub declares_external_nonlocal: bool,
    /// Mutates a variable bound in this module's top-level namespace (via attribute/subscript
    /// write, `del`, `setattr`/`delattr`, or mutating container method call).
    pub mutates_module_state: bool,
    /// Mutates an object or module bound via `import` / `from ... import ...` at module scope
    /// (for example, `import app.config; app.config.DEBUG = True`).
    pub mutates_imported_state: bool,
    /// Calls a real network/socket/sleep I/O primitive (`open_connection`, `urlopen`, non-zero
    /// `sleep`, etc.).
    pub performs_direct_io: bool,
    pub process: ProcessHazards,
    pub introspection: IntrospectionUses,
}

impl FunctionHazards {
    /// True when executing this function may mutate shared module, imported, or process state.
    pub fn is_stateful(&self) -> bool {
        self.declares_global
            || self.declares_external_nonlocal
            || self.mutates_module_state
            || self.mutates_imported_state
            || self.process.any()
    }
}

/// Module-wide and per-function hazard, mutation, and introspection summary
/// ([`SemanticModel::module_hazards`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleHazards {
    /// Hazards observed at module import time or across any function outside `if TYPE_CHECKING:`
    /// and `if __name__ == "__main__":`.
    pub process: ProcessHazards,
    /// Introspection uses anywhere in the module outside `if TYPE_CHECKING:`.
    pub introspection: IntrospectionUses,
    /// Any function in the module rebinds a `global` or mutates a module-level or imported object.
    pub mutates_shared_state: bool,
    /// Top-level and class-method functions (plus nested functions) in source order.
    pub functions: Vec<FunctionHazards>,
}

impl ModuleHazards {
    /// True when test execution order within this module can affect outcomes across items.
    pub fn requires_declaration_order(&self) -> bool {
        self.mutates_shared_state
            || self.process.env_mutation
            || self.process.cwd_or_umask
            || self.process.sys_modules_or_path
    }
}

const MUTATING_CONTAINER_METHODS: &[&str] = &[
    "append",
    "extend",
    "insert",
    "pop",
    "popitem",
    "remove",
    "clear",
    "update",
    "setdefault",
    "add",
    "discard",
    "sort",
    "reverse",
    "__setitem__",
    "__delitem__",
    "__ior__",
    "__iadd__",
    "__isub__",
    "__imul__",
    "__iand__",
    "__ixor__",
];

const DIRECT_IO_CALLS: &[&str] = &[
    "open_connection",
    "open_unix_connection",
    "start_server",
    "start_unix_server",
    "urlopen",
    "socketpair",
];

struct ScopeTable {
    parent: Option<ScopeId>,
    kind: ScopeKind,
    locals: FxHashSet<String>,
    globals: FxHashSet<String>,
    global_reads: FxHashSet<String>,
}

impl SemanticModel {
    /// Static state-mutation, process-hazard, and source/docstring-introspection summary of
    /// `module`, resolved through this [`SemanticModel`]'s LEGB scopes, imports, and guards.
    ///
    /// Ignores comments, string literals, and `if TYPE_CHECKING:` blocks, and excludes
    /// `if __name__ == "__main__":` blocks from import-time and test-execution process/state
    /// hazards while still recording introspection uses in the file.
    pub fn module_hazards(&self, module: &ParsedModule, lines: &LineIndex) -> ModuleHazards {
        let scopes: Vec<ScopeTable> = self
            .scopes
            .iter()
            .map(|s| ScopeTable {
                parent: s.parent,
                kind: s.kind,
                locals: s.bindings.iter().map(|b| b.name.clone()).collect(),
                globals: s.global_decls.iter().cloned().collect(),
                global_reads: s
                    .reads
                    .iter()
                    .filter(|(_, r)| *r == NameResolution::Global)
                    .map(|(n, _)| n.clone())
                    .collect(),
            })
            .collect();

        let mut module_imported_names = FxHashSet::default();
        let mut module_own_vars = FxHashSet::default();
        let mut imported_targets: FxHashMap<&str, Vec<String>> = FxHashMap::default();
        let mut runtime_hazards = ProcessHazards::default();
        let mut introspection = IntrospectionUses::default();

        for star in &self.star_imports {
            if !star.in_type_checking && !self.in_main_guard(star.span.start) {
                runtime_hazards.dynamic_import = true;
            }
        }

        for imp in &self.imports {
            if imp.in_type_checking {
                continue;
            }
            if imp.scope == ScopeId(0) {
                module_imported_names.insert(imp.bound_name.as_str());
            }
            if imp.level == 0 {
                let canonical = match &imp.module {
                    Some(m) => format!("{m}.{}", imp.imported_name),
                    None if imp.has_alias => imp.imported_name.clone(),
                    None => imp.bound_name.clone(),
                };
                let top = canonical.split('.').next().unwrap_or("");
                if top == "doctest" {
                    introspection.docstrings = true;
                }
                if top == "linecache" {
                    introspection.source_or_lines = true;
                }
                if !self.in_main_guard(imp.span.start) {
                    classify_imported_module_hazard(top, &canonical, &mut runtime_hazards);
                }
                let list = imported_targets.entry(imp.bound_name.as_str()).or_default();
                if !list.contains(&canonical) {
                    list.push(canonical);
                }
            }
        }

        for b in &self.scopes[0].bindings {
            if !matches!(b.name.as_str(), "pytestmark" | "__all__")
                && !module_imported_names.contains(b.name.as_str())
            {
                module_own_vars.insert(b.name.as_str());
            }
        }

        let fn_scopes = self.function_scopes();
        let mut walker = HazardWalker {
            model: self,
            module,
            lines,
            fn_scopes: &fn_scopes,
            scopes: &scopes,
            imported_targets: &imported_targets,
            module_imported_names: &module_imported_names,
            module_own_vars: &module_own_vars,
            current_scope: ScopeId(0),
            enclosing_fn_Idx: Vec::new(),
            top_process: runtime_hazards,
            introspection,
            functions: Vec::new(),
        };
        walker.visit_body(module.suite());

        let mut total_process = walker.top_process;
        let mut mutates_shared_state = false;
        for f in &walker.functions {
            total_process.union(f.process);
            walker.introspection.union(f.introspection);
            mutates_shared_state |=
                f.declares_global || f.mutates_module_state || f.mutates_imported_state;
        }

        ModuleHazards {
            process: total_process,
            introspection: walker.introspection,
            mutates_shared_state,
            functions: walker.functions,
        }
    }
}

fn classify_imported_module_hazard(top: &str, canonical: &str, out: &mut ProcessHazards) {
    match top {
        "tracemalloc" | "faulthandler" | "ctypes" => out.interpreter_global = true,
        "time_machine" | "_time_machine" | "freezegun" => out.runtime_patching = true,
        _ => {}
    }
    if matches!(
        canonical,
        "unittest.mock.patch" | "mock.patch" | "_pytest.pytester"
    ) {
        out.runtime_patching = true;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootOrigin {
    LocalToFunction,
    ExternalEnclosing,
    ModuleOwn,
    ModuleImported,
    OtherGlobal,
}

fn root_identifier(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(n) => Some(n.id.as_str()),
        Expr::Attribute(a) => root_identifier(&a.value),
        Expr::Subscript(s) => root_identifier(&s.value),
        _ => None,
    }
}

fn is_zero_literal(expr: &Expr) -> bool {
    match expr {
        Expr::NumberLiteral(n) => {
            matches!(&n.value, Number::Int(i) if i.as_usize() == Some(0))
                || matches!(&n.value, Number::Float(f) if *f == 0.0)
        }
        Expr::UnaryOp(u) if matches!(u.op, UnaryOp::UAdd | UnaryOp::USub) => {
            is_zero_literal(&u.operand)
        }
        _ => false,
    }
}

fn is_subprocess_isolated_decorator(expr: &Expr) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == "run_in_subprocess",
        Expr::Attribute(a) => a.attr.as_str() == "run_in_subprocess",
        Expr::Call(c) => is_subprocess_isolated_decorator(&c.func),
        _ => false,
    }
}

#[allow(non_snake_case)]
struct HazardWalker<'a> {
    model: &'a SemanticModel,
    module: &'a ParsedModule,
    lines: &'a LineIndex,
    fn_scopes: &'a crate::FunctionScopes<'a>,
    scopes: &'a [ScopeTable],
    imported_targets: &'a FxHashMap<&'a str, Vec<String>>,
    module_imported_names: &'a FxHashSet<&'a str>,
    module_own_vars: &'a FxHashSet<&'a str>,
    current_scope: ScopeId,
    enclosing_fn_Idx: Vec<(usize, Option<ScopeId>)>,
    top_process: ProcessHazards,
    introspection: IntrospectionUses,
    functions: Vec<FunctionHazards>,
}

impl HazardWalker<'_> {
    fn resolve_dotted_targets(&self, expr: &Expr) -> Vec<String> {
        let Some(dotted) = dotted_name(expr) else {
            return Vec::new();
        };
        let head = dotted.split('.').next().unwrap_or("");
        let rest = &dotted[head.len()..];
        let mut out = Vec::new();
        // If `head` is shadowed locally inside the current scope (and not imported there), do not
        // misattribute a local variable `os = ...` to the `os` module unless imported.
        let is_local_non_import = self.current_scope != ScopeId(0)
            && self
                .scopes
                .get(self.current_scope.0 as usize)
                .is_some_and(|s| {
                    s.locals.contains(head) && !self.imported_targets.contains_key(head)
                });
        if !is_local_non_import && let Some(bases) = self.imported_targets.get(head) {
            for b in bases {
                out.push(format!("{b}{rest}"));
            }
        }
        if out.is_empty()
            && matches!(
                head,
                "__import__"
                    | "setattr"
                    | "delattr"
                    | "monkeypatch"
                    | "mocker"
                    | "pytester"
                    | "testdir"
            )
        {
            out.push(dotted);
        }
        out
    }

    /// Classify where `name` read/mutated inside `self.current_scope` is bound relative to
    /// `root_fn_scope` (the function being summarized).
    fn classify_root(&self, name: &str, root_fn_scope: Option<ScopeId>) -> RootOrigin {
        let cur = &self.scopes[self.current_scope.0 as usize];
        if cur.globals.contains(name) || cur.global_reads.contains(name) {
            return self.classify_module_name(name);
        }
        if cur.locals.contains(name) {
            return RootOrigin::LocalToFunction;
        }
        // Walk enclosing function scopes (skipping class bodies, as Python LEGB does) up to
        // `root_fn_scope` and then to module scope.
        let mut inside_root_fn = root_fn_scope.is_some_and(|r| r != self.current_scope);
        let mut cursor = cur.parent;
        while let Some((pid, pscope)) =
            cursor.and_then(|id| self.scopes.get(id.0 as usize).map(|s| (id, s)))
        {
            if pid == ScopeId(0) {
                break;
            }
            if pscope.kind != ScopeKind::Class && pscope.locals.contains(name) {
                return if inside_root_fn {
                    RootOrigin::LocalToFunction
                } else {
                    RootOrigin::ExternalEnclosing
                };
            }
            if Some(pid) == root_fn_scope {
                inside_root_fn = false;
            }
            cursor = pscope.parent;
        }
        self.classify_module_name(name)
    }

    fn classify_module_name(&self, name: &str) -> RootOrigin {
        if self.module_imported_names.contains(name) {
            RootOrigin::ModuleImported
        } else if self.module_own_vars.contains(name) {
            RootOrigin::ModuleOwn
        } else {
            RootOrigin::OtherGlobal
        }
    }

    fn active_process_mut(&mut self) -> &mut ProcessHazards {
        if let Some(&(fn_idx, _)) = self.enclosing_fn_Idx.last() {
            &mut self.functions[fn_idx].process
        } else {
            &mut self.top_process
        }
    }

    fn active_introspection_mut(&mut self) -> &mut IntrospectionUses {
        if let Some(&(fn_idx, _)) = self.enclosing_fn_Idx.last() {
            &mut self.functions[fn_idx].introspection
        } else {
            &mut self.introspection
        }
    }

    fn note_container_target(&mut self, target: &Expr) {
        for c in self.resolve_dotted_targets(target) {
            match c.as_str() {
                "os.environ" => self.active_process_mut().env_mutation = true,
                "sys.modules" | "sys.path" | "sys.meta_path" | "sys.path_hooks" => {
                    self.active_process_mut().sys_modules_or_path = true;
                }
                _ => {}
            }
        }
        if let Some(root) = root_identifier(target) {
            for &(fn_idx, root_scope) in &self.enclosing_fn_Idx {
                match self.classify_root(root, root_scope) {
                    RootOrigin::ModuleOwn => self.functions[fn_idx].mutates_module_state = true,
                    RootOrigin::ModuleImported => {
                        self.functions[fn_idx].mutates_imported_state = true;
                    }
                    RootOrigin::ExternalEnclosing => {
                        self.functions[fn_idx].declares_external_nonlocal = true;
                    }
                    RootOrigin::LocalToFunction | RootOrigin::OtherGlobal => {}
                }
            }
        }
    }

    fn scan_write_lhs(&mut self, expr: &Expr) {
        match expr {
            Expr::Subscript(s) => {
                self.note_container_target(&s.value);
                self.visit_expr(&s.value);
                self.visit_expr(&s.slice);
            }
            Expr::Attribute(a) => {
                self.note_container_target(&a.value);
                self.visit_expr(&a.value);
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.scan_write_lhs(e)),
            Expr::List(l) => l.elts.iter().for_each(|e| self.scan_write_lhs(e)),
            Expr::Starred(s) => self.scan_write_lhs(&s.value),
            _ => {}
        }
    }
}

impl<'a> Visitor<'a> for HazardWalker<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let off = stmt.start().to_u32();
        if self.model.in_type_checking(off) {
            return;
        }
        let in_main = self.model.in_main_guard(off);
        if in_main {
            // Code under `if __name__ == "__main__":` never runs when pytest imports the module;
            // only check it for source/docstring introspection.
            let saved_proc = self.top_process;
            let saved_len = self.functions.len();
            self.walk_stmt_inner(stmt, true);
            self.top_process = saved_proc;
            self.functions.truncate(saved_len);
            return;
        }
        self.walk_stmt_inner(stmt, false);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Attribute(attr) => {
                match attr.attr.as_str() {
                    "__doc__" => self.active_introspection_mut().docstrings = true,
                    "f_lineno" | "co_firstlineno" | "co_lines" | "co_positions" | "co_lnotab" => {
                        self.active_introspection_mut().source_or_lines = true;
                    }
                    _ => {}
                }
                visitor::walk_expr(self, expr);
            }
            Expr::Name(n) => {
                if matches!(
                    n.id.as_str(),
                    "pytester" | "testdir" | "time_machine" | "_time_machine"
                ) {
                    self.active_process_mut().runtime_patching = true;
                }
            }
            Expr::Call(call) => {
                self.inspect_call(call);
                visitor::walk_expr(self, expr);
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}

impl<'a> HazardWalker<'_> {
    fn walk_stmt_inner(&mut self, stmt: &'a Stmt, in_main: bool) {
        match stmt {
            Stmt::FunctionDef(f) => {
                for dec in &f.decorator_list {
                    self.visit_expr(&dec.expression);
                }
                if !in_main
                    && f.decorator_list
                        .iter()
                        .any(|d| is_subprocess_isolated_decorator(&d.expression))
                {
                    return;
                }
                let start_ln = self.lines.line(f.start().to_u32());
                let def_line = self
                    .module
                    .definition_keyword_line(stmt, self.lines)
                    .unwrap_or(start_ln);
                let scope_id = self.fn_scopes.get(f.name.as_str(), def_line);
                let declares_global = scope_id
                    .and_then(|sid| self.scopes.get(sid.0 as usize))
                    .is_some_and(|st| !st.globals.is_empty());
                for p in f
                    .parameters
                    .posonlyargs
                    .iter()
                    .chain(&f.parameters.args)
                    .chain(&f.parameters.kwonlyargs)
                {
                    if let Some(ref ann) = p.parameter.annotation {
                        self.visit_expr(ann);
                    }
                    if let Some(ref def_val) = p.default {
                        self.visit_expr(def_val);
                    }
                }
                if let Some(ref ret) = f.returns {
                    self.visit_expr(ret);
                }

                let fn_idx = self.functions.len();
                let mut proc = ProcessHazards::default();
                for p in f
                    .parameters
                    .posonlyargs
                    .iter()
                    .chain(&f.parameters.args)
                    .chain(&f.parameters.kwonlyargs)
                {
                    if matches!(
                        p.parameter.name.as_str(),
                        "pytester" | "testdir" | "time_machine"
                    ) {
                        proc.runtime_patching = true;
                    }
                }
                self.functions.push(FunctionHazards {
                    scope: scope_id,
                    name: f.name.to_string(),
                    span: Span::from(f.range),
                    def_line,
                    is_async: f.is_async,
                    declares_global,
                    declares_external_nonlocal: false,
                    mutates_module_state: false,
                    mutates_imported_state: false,
                    performs_direct_io: false,
                    process: proc,
                    introspection: IntrospectionUses::default(),
                });

                let saved_scope = self.current_scope;
                if let Some(sid) = scope_id {
                    self.current_scope = sid;
                }
                self.enclosing_fn_Idx.push((fn_idx, scope_id));
                self.visit_body(&f.body);
                self.enclosing_fn_Idx.pop();
                self.current_scope = saved_scope;
            }
            Stmt::Global(_) => {
                for &(fn_idx, _) in &self.enclosing_fn_Idx {
                    self.functions[fn_idx].declares_global = true;
                }
            }
            Stmt::Nonlocal(nl) => {
                for id in &nl.names {
                    for &(fn_idx, root_scope) in &self.enclosing_fn_Idx {
                        if self.classify_root(id.as_str(), root_scope)
                            == RootOrigin::ExternalEnclosing
                        {
                            self.functions[fn_idx].declares_external_nonlocal = true;
                        }
                    }
                }
            }
            Stmt::Assign(a) => {
                for t in &a.targets {
                    self.scan_write_lhs(t);
                }
                self.visit_expr(&a.value);
            }
            Stmt::AugAssign(a) => {
                self.note_container_target(&a.target);
                self.scan_write_lhs(&a.target);
                self.visit_expr(&a.value);
            }
            Stmt::AnnAssign(a) => {
                if let Some(ref val) = a.value {
                    self.scan_write_lhs(&a.target);
                    self.visit_expr(val);
                }
                self.visit_expr(&a.annotation);
            }
            Stmt::Delete(d) => {
                for t in &d.targets {
                    self.scan_write_lhs(t);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn inspect_call(&mut self, call: &ast::ExprCall) {
        let targets = self.resolve_dotted_targets(&call.func);
        for c in &targets {
            match c.as_str() {
                "os.putenv" | "os.unsetenv" | "posix.putenv" | "posix.unsetenv"
                | "monkeypatch.setenv" | "monkeypatch.delenv" => {
                    self.active_process_mut().env_mutation = true;
                }
                "os.chdir" | "os.fchdir" | "os.chroot" | "os.umask" | "posix.chdir"
                | "posix.umask" | "monkeypatch.chdir" => {
                    self.active_process_mut().cwd_or_umask = true;
                }
                "monkeypatch.syspath_prepend" | "importlib.reload" => {
                    self.active_process_mut().sys_modules_or_path = true;
                }
                "signal.signal"
                | "signal.pthread_sigmask"
                | "signal.setitimer"
                | "signal.alarm"
                | "locale.setlocale" => {
                    self.active_process_mut().signal_or_locale = true;
                }
                "sys.settrace"
                | "sys.setprofile"
                | "sys.setrecursionlimit"
                | "sys.setswitchinterval"
                | "gc.disable"
                | "gc.set_threshold"
                | "asyncio.set_event_loop"
                | "asyncio.set_event_loop_policy" => {
                    self.active_process_mut().interpreter_global = true;
                }
                "monkeypatch.setattr"
                | "monkeypatch.delattr"
                | "monkeypatch.setitem"
                | "monkeypatch.delitem"
                | "unittest.mock.patch"
                | "unittest.mock.patch.object"
                | "unittest.mock.patch.dict"
                | "unittest.mock.patch.multiple"
                | "unittest.mock.patch.stopall"
                | "mock.patch"
                | "mocker.patch" => {
                    self.active_process_mut().runtime_patching = true;
                }
                "__import__" | "importlib.__import__" | "importlib.import_module" => {
                    self.active_process_mut().dynamic_import = true;
                }
                "setattr" | "delattr" => {
                    if let Some(first) = call.arguments.args.first() {
                        self.note_container_target(first);
                    }
                }
                "inspect.getdoc" | "inspect.cleandoc" => {
                    self.active_introspection_mut().docstrings = true;
                }
                "inspect.getsource"
                | "inspect.getsourcelines"
                | "inspect.findsource"
                | "inspect.getframeinfo"
                | "inspect.currentframe"
                | "inspect.stack"
                | "inspect.trace"
                | "sys._getframe"
                | "traceback.extract_stack" => {
                    self.active_introspection_mut().source_or_lines = true;
                }
                _ if c.starts_with("tracemalloc.")
                    || c.starts_with("faulthandler.")
                    || c.starts_with("sys.monitoring.")
                    || c.starts_with("ctypes.") =>
                {
                    self.active_process_mut().interpreter_global = true;
                }
                _ if c.starts_with("linecache.") => {
                    self.active_introspection_mut().source_or_lines = true;
                }
                _ if c.starts_with("doctest.") => {
                    self.active_introspection_mut().docstrings = true;
                }
                _ => {}
            }
        }

        let method_name = match &*call.func {
            Expr::Attribute(a) => Some((a.attr.as_str(), Some(&*a.value))),
            Expr::Name(n) => Some((n.id.as_str(), None)),
            _ => None,
        };
        if let Some((name, recv)) = method_name {
            if let Some(receiver) = recv
                && MUTATING_CONTAINER_METHODS.contains(&name)
            {
                self.note_container_target(receiver);
            }
            if matches!(
                name,
                "set_debug"
                    | "set_exception_handler"
                    | "set_task_factory"
                    | "set_event_loop"
                    | "set_event_loop_policy"
            ) {
                self.active_process_mut().interpreter_global = true;
            }
            let is_io = DIRECT_IO_CALLS.contains(&name)
                || (name == "sleep"
                    && !call.arguments.args.first().map_or_else(
                        || {
                            matches!(
                                call.arguments.keywords.as_slice(),
                                [kw] if kw.arg.as_deref() == Some("delay") && is_zero_literal(&kw.value)
                            )
                        },
                        is_zero_literal,
                    ));
            if is_io {
                for &(fn_idx, _) in &self.enclosing_fn_Idx {
                    self.functions[fn_idx].performs_direct_io = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn hazards(source: &str) -> ModuleHazards {
        let module = parse_module(source).unwrap();
        let lines = LineIndex::from_source(source);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        analyze_module(&module, source, profile).module_hazards(&module, &lines)
    }

    #[test]
    fn resolves_aliased_process_hazards_and_ignores_comments_and_type_checking() {
        let clean = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import tracemalloc
    from os import chdir

# Do not call os.chdir('/tmp') or os.umask(0) or inspect.getsource(f) here!
DOC = \"os.environ['X'] = '1' and time_machine and __doc__\"

def test_pure():
    items = []
    push = lambda v: items.append(v)
    push(1)
    assert items == [1]
";
        let h = hazards(clean);
        assert!(
            !h.process.any(),
            "comments/strings/TYPE_CHECKING must be clean: {h:?}"
        );
        assert!(
            !h.introspection.any(),
            "string mentioning __doc__ must not flag introspection"
        );
        assert!(
            !h.mutates_shared_state,
            "local closure mutation is not module state"
        );
        assert!(!h.functions[0].is_stateful());

        let aliased = "\
from os import chdir as jump_dir, environ as env_map
import inspect as ins

def test_hazard():
    jump_dir(\"/tmp\")
    env_map.update({\"A\": \"1\"})
    return ins.getdoc(test_hazard)
";
        let ha = hazards(aliased);
        assert!(ha.process.cwd_or_umask);
        assert!(ha.process.env_mutation);
        assert!(ha.process.requires_process_isolation());
        assert!(ha.introspection.docstrings);
        assert!(ha.requires_declaration_order());
    }

    #[test]
    fn detects_imported_object_mutation_and_own_module_state_mutation() {
        let src = "\
import app.config as cfg
CACHE = {}

def test_modifies_imported():
    cfg.DEBUG = True

def test_modifies_own():
    CACHE[\"k\"] = 1
";
        let h = hazards(src);
        assert!(h.mutates_shared_state);
        assert!(h.requires_declaration_order());
        assert!(h.functions[0].mutates_imported_state);
        assert!(!h.functions[0].mutates_module_state);
        assert!(h.functions[1].mutates_module_state);
    }

    #[test]
    fn covers_process_calls_introspection_closures_subprocesses_and_main_guards() {
        let src = "\
from wild_pkg import *
from . import local_rel
import sys
import sys
import os
import signal
import inspect
import importlib
import tracemalloc
import linecache
import doctest
import ctypes
import time
from unittest.mock import patch

STATE = [0]
STATE.append(1)
sys.path.append(\"/extra\")
_ = linecache.getline(__file__, 1)
_ = doctest.testmod()

@run_in_subprocess
def isolated_one():
    os.chdir(\"/\")

@helper.run_in_subprocess()
def isolated_two():
    os.umask(0)

@[trace_dec][0]
def outer(pytester, x: int = 1) -> int:
    box = [0]
    global STATE

    class LocalCls:
        cls_items = []
        cls_items.append(1)

    def inner():
        nonlocal box
        global STATE
        bare_inner_ann: int

        def grandchild():
            box.append(2)
            len.tag = 3

        box.append(1)
        STATE[0] += 1
        (a.b, [c[0], *d.rest]) = (1, [2, 3])
        cfg_local: int = 1
        del box[0]
        os.putenv(\"K\", \"V\")
        importlib.reload(sys)
        signal.alarm(0)
        sys.setrecursionlimit(2000)
        monkeypatch.setattr(os, \"name\", \"posix\")
        __import__(\"math\")
        setattr(STATE, \"tag\", 1)
        inspect.getsource(inner)
        tracemalloc.start()
        loop.set_debug(True)
        (get_fn())()
        (1)[0] = 2
        time.sleep(0)
        time.sleep(-0.0)
        time.sleep(delay=0)
        time.sleep(x)
        return frame.f_lineno + time_machine.travel() + (grandchild() or 0)

    return inner()

if __name__ == \"__main__\":
    os.chdir(\"/tmp\")
    _ = outer.__doc__
";
        let h = hazards(src);
        assert!(!ModuleHazards::default().requires_declaration_order());
        let mut sys_only = ModuleHazards::default();
        sys_only.process.sys_modules_or_path = true;
        assert!(sys_only.requires_declaration_order());
        assert!(h.process.dynamic_import);
        assert!(h.process.env_mutation);
        assert!(h.process.sys_modules_or_path);
        assert!(h.process.signal_or_locale);
        assert!(h.process.interpreter_global);
        assert!(h.process.runtime_patching);
        assert!(h.introspection.docstrings);
        assert!(h.introspection.source_or_lines);
        assert!(h.requires_declaration_order());

        let outer_fn = h.functions.iter().find(|f| f.name == "outer").unwrap();
        let inner_fn = h.functions.iter().find(|f| f.name == "inner").unwrap();
        assert!(outer_fn.declares_global);
        assert!(!outer_fn.declares_external_nonlocal);
        assert!(inner_fn.declares_external_nonlocal);
        assert!(inner_fn.performs_direct_io);
        assert!(inner_fn.is_stateful());
        assert!(
            !h.functions.iter().any(|f| f.name.starts_with("isolated_")),
            "run_in_subprocess functions are isolated from shared-worker hazards"
        );
    }
}
