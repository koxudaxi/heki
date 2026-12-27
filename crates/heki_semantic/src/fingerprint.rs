//! A hash of what a module does when it runs, whatever its layout, comments, and docstrings.

use crate::executable::{is_constant_bool, is_overload_stub_body};
use crate::{GuardKind, SemanticModel};
use heki_ast::raw_ast::comparable::ComparableStmt;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, InterpolatedStringElement, Stmt, Suite};
use heki_ast::{LineIndex, ParsedModule, Ranged, TextRange};
use heki_env::RuntimeProfile;
use line_ends::{as_read, read_strings};
use rustc_hash::{FxHashMap, FxHashSet};
use std::hash::{Hash, Hasher};

mod line_ends;

/// Semantic hashes and line boundaries of one function or method ([`ModuleFingerprints::functions`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionFingerprint {
    /// Python `__qualname__` (`f`, `Outer.Inner.m`, `outer.<locals>.inner`).
    pub qualname: String,
    /// `0` for the first function of `qualname` in the module, `1, 2, ...` for overloaded or
    /// conditionally redefined definitions of the same qualified name.
    pub ordinal: u32,
    /// Decorated with `typing.overload` or `typing_extensions.overload`.
    pub is_overload: bool,
    /// 1-based line of the first decorator, or `def_line` without decorators (matches CPython's
    /// `co_firstlineno` and negative branch-exit arc endpoints `-first_line`).
    pub first_line: u32,
    /// 1-based line of the `async` or `def` keyword ([`ParsedModule::definition_keyword_line`]).
    pub def_line: u32,
    /// 1-based last line of the function definition.
    pub end_line: u32,
    /// Hash of decorators, `async`, name, type parameters, parameters/defaults/annotations, and
    /// return annotation.
    pub signature: blake3::Hash,
    /// Hash of the function body with its docstring and `pass` statements removed (nested
    /// function definitions keep their full body inside their enclosing function's body hash).
    pub body: blake3::Hash,
    /// Sorted 1-based executable statement lines inside this function's body (excluding lines
    /// inside nested `def` or `class` bodies).
    pub executable_lines: Vec<u32>,
}

/// Whole-module, top-level skeleton, and per-function semantic hashes computed in one pass
/// ([`module_fingerprints`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleFingerprints {
    /// Equals [`semantic_fingerprint`].
    pub module: blake3::Hash,
    /// Semantic hash of the module with every function and method body emptied: changes iff
    /// imports, module-level statements, class definitions/fields, decorators, or function
    /// signatures/defaults/annotations change.
    pub top_level: blake3::Hash,
    /// Sorted 1-based executable statement lines outside all function bodies (module-level
    /// statements, class headers and fields, decorators, and `def` lines).
    pub top_level_lines: Vec<u32>,
    /// Every function and method outside dead top-level `if TYPE_CHECKING:` clauses, in source
    /// order.
    pub functions: Vec<FunctionFingerprint>,
}

/// A hash of the module's syntax tree for a caller that keeps something until the module may
/// behave differently. Two sources that run differently have two hashes. Two that differ only in
/// what has no effect when the module runs have one: comments, white space, line ends, redundant
/// parentheses, the quotes of strings and how they are split into adjacent literals, `pass`, the
/// docstrings of modules, classes and functions, and in the module body, outside functions and
/// classes, the clauses `if TYPE_CHECKING:` keeps from running ([`SemanticModel::dead_clauses`],
/// under the premises told there). `module` was parsed from `source`, and `model` was built from
/// both.
///
/// Everything else counts, annotations included: Python evaluates them, at once or when they are
/// asked for (PEP 649), and libraries read them. So do type parameters and `type` statements (PEP
/// 695), the text a t-string keeps of its expressions (PEP 750), and `lazy` on an import (PEP 810).
///
/// Where it is not clear that two sources run alike they have two hashes. A clause under `if
/// TYPE_CHECKING:` counts in full inside a function or a class: Python compiles it with the code
/// around it, so that a name bound only there is a local variable, and a `yield` there makes a
/// generator. So does one in the module body when `TYPE_CHECKING`, or the module it is read from,
/// is imported lazily: the test loads that module (`sys.set_lazy_imports`, which makes every import
/// lazy, is not looked for). A field of a t-string counts as it is written,
/// and so does the text of a field with `=`, comments included. Some rare spellings that Python
/// reads alike have two hashes, such as `f"{x=}"` and `f"x={x!r}"`, an f-string with and without
/// an empty part (`""` beside it, an escaped line break before its first field), an integer over
/// 64 bits in two bases, `u"a"` and `"a"`, or a string with a lone surrogate or U+FFFD in other
/// quotes or escapes.
///
/// Equal hashes do not prove that a program that looks at itself behaves the same: a docstring
/// read through `__doc__` (`argparse`, `click`, FastAPI, `doctest`) can change with the hash
/// staying the same, and so can line numbers in tracebacks and warnings, `inspect.getsource`,
/// comments that tools read, and before Python 3.14 whether a module without annotations that run
/// has an `__annotations__`. The hash covers this module alone, not those it imports.
///
/// The value is the same on every platform, and for every [`heki_env::RuntimeProfile`] and
/// [`crate::ModuleIdentity`] that `model` was built with, except in a module whose
/// `__lazy_modules__` only the identity makes readable (`[__package__ + ".a"]`) or is named by the
/// annotation of a local variable, which counts as a use of it before Python 3.14 only. The value
/// can change with a release of this crate, as the parser's tree does: store the version beside a
/// hash. Like [`crate::analyze_module`], it takes more stack the deeper the code is nested.
pub fn semantic_fingerprint(
    module: &ParsedModule,
    source: &str,
    model: &SemanticModel,
) -> blake3::Hash {
    let body = reduced_module_body(module, source, model);
    hash_suite(&body, source)
}

fn reduced_module_body(module: &ParsedModule, source: &str, model: &SemanticModel) -> Suite {
    let lazy = (model.imports.iter()).filter(|import| import.is_lazy || import.lazy_open);
    let unreached = Unreached {
        model,
        lazy_names: lazy.map(|import| import.bound_name.as_str()).collect(),
    };
    let mut body: Suite = module.suite().iter().cloned().collect();
    reduce(&mut body, true, Some(&unreached));
    if source.contains('\r') {
        read_strings(&mut body, source);
    }
    body
}

fn hash_suite(body: &[Stmt], source: &str) -> blake3::Hash {
    let mut hash = Digest(blake3::Hasher::new());
    let statements: Vec<ComparableStmt<'_>> = body.iter().map(ComparableStmt::from).collect();
    statements.hash(&mut hash);
    let mut texts = SourceTexts { source, hash };
    texts.visit_body(body);
    texts.hash.0.finalize()
}

/// Computes [`ModuleFingerprints`] directly from the parsed module tree in a single normalized
/// pass without slicing, dedenting, or re-parsing function bodies.
///
/// Multi-line string literals aligned to column 0 inside indented methods and `@typing.overload`
/// definitions are preserved without ambiguity.
pub fn module_fingerprints(
    module: &ParsedModule,
    source: &str,
    model: &SemanticModel,
    lines: &LineIndex,
    profile: RuntimeProfile,
) -> ModuleFingerprints {
    let mut reduced = reduced_module_body(module, source, model);
    let module_hash = hash_suite(&reduced, source);

    let (overload_names, overload_modules) = model.imported_overload_symbols();
    let dead_tc = model.dead_type_checking_lines(module, lines);
    let deferred_class_ann = profile.pep649_deferred_annotations && !model.has_future_annotations;
    let fn_scopes = model.function_scopes();

    let mut collector = FnFpCollector {
        model,
        module,
        source,
        lines,
        fn_scopes: &fn_scopes,
        overload_names: &overload_names,
        overload_modules: &overload_modules,
        dead_tc: &dead_tc,
        deferred_class_ann,
        qual_stack: Vec::new(),
        ordinals: FxHashMap::default(),
        top_level_lines: Vec::new(),
        functions: Vec::new(),
    };
    collector.collect_top_suite(&mut reduced);
    collector.top_level_lines.sort_unstable();
    collector.top_level_lines.dedup();

    let top_level = hash_suite(&reduced, source);
    ModuleFingerprints {
        module: module_hash,
        top_level,
        top_level_lines: collector.top_level_lines,
        functions: collector.functions,
    }
}

struct FnFpCollector<'a> {
    model: &'a SemanticModel,
    module: &'a ParsedModule,
    source: &'a str,
    lines: &'a LineIndex,
    fn_scopes: &'a crate::FunctionScopes<'a>,
    overload_names: &'a FxHashSet<&'a str>,
    overload_modules: &'a FxHashSet<&'a str>,
    dead_tc: &'a FxHashSet<u32>,
    deferred_class_ann: bool,
    /// `(name, is_function)` frames for Python `__qualname__`.
    qual_stack: Vec<(String, bool)>,
    ordinals: FxHashMap<String, u32>,
    top_level_lines: Vec<u32>,
    functions: Vec<FunctionFingerprint>,
}

impl FnFpCollector<'_> {
    fn qualname_for(&self, name: &str, def_line: u32) -> String {
        if let Some(scope_id) = self.fn_scopes.get(name, def_line)
            && let Some(parent_id) = self.model.scope(scope_id).and_then(|s| s.parent)
            && let Some(parent) = self.model.scope(parent_id)
            && parent
                .global_decls
                .binary_search_by(|g| g.as_str().cmp(name))
                .is_ok()
        {
            return name.to_owned();
        }
        let mut out = String::new();
        for (part, is_fn) in &self.qual_stack {
            out.push_str(part);
            out.push_str(if *is_fn { ".<locals>." } else { "." });
        }
        out.push_str(name);
        out
    }

    fn end_line(&self, range: TextRange) -> u32 {
        let s = range.start().to_u32();
        let e = range.end().to_u32().saturating_sub(1).max(s);
        self.lines.line(e)
    }

    fn collect_top_suite(&mut self, suite: &mut Suite) {
        self.walk_suite(suite, false, false, None);
    }

    fn walk_suite(
        &mut self,
        suite: &mut Suite,
        in_class: bool,
        in_fn: bool,
        mut own_lines: Option<&mut Vec<u32>>,
    ) {
        for stmt in suite.iter_mut() {
            let start_ln = self.lines.line(stmt.start().to_u32());
            if self.dead_tc.contains(&start_ln) {
                continue;
            }
            let kw_line = matches!(stmt, Stmt::FunctionDef(_))
                .then(|| self.module.definition_keyword_line(stmt, self.lines))
                .flatten();
            match stmt {
                Stmt::Global(_) | Stmt::Nonlocal(_) => continue,
                Stmt::AnnAssign(ann) if ann.value.is_none() => {
                    if ann.target.is_name_expr()
                        && (!ann.simple || in_fn || (in_class && self.deferred_class_ann))
                    {
                        continue;
                    }
                    self.push_line(start_ln, &mut own_lines);
                }
                Stmt::FunctionDef(def) => {
                    let def_line = kw_line.unwrap_or(start_ln);
                    for dec in &def.decorator_list {
                        let dl = self.lines.line(dec.start().to_u32());
                        if !self.dead_tc.contains(&dl) {
                            self.push_line(dl, &mut own_lines);
                        }
                    }
                    self.push_line(def_line, &mut own_lines);
                    self.record_function(def, start_ln, def_line);
                }
                Stmt::ClassDef(cls) => {
                    for dec in &cls.decorator_list {
                        let dl = self.lines.line(dec.start().to_u32());
                        if !self.dead_tc.contains(&dl) {
                            self.push_line(dl, &mut own_lines);
                        }
                    }
                    self.push_line(start_ln, &mut own_lines);
                    self.qual_stack.push((cls.name.to_string(), false));
                    self.walk_suite(&mut cls.body, true, false, own_lines.as_deref_mut());
                    self.qual_stack.pop();
                }
                Stmt::If(branch) => {
                    self.push_line(start_ln, &mut own_lines);
                    if is_constant_bool(&branch.test) != Some(false) {
                        self.walk_suite(&mut branch.body, false, in_fn, own_lines.as_deref_mut());
                    }
                    for clause in &mut branch.elif_else_clauses {
                        let cl_ln = self.lines.line(clause.start().to_u32());
                        if !self.dead_tc.contains(&cl_ln) {
                            if clause.test.is_some() {
                                self.push_line(cl_ln, &mut own_lines);
                            }
                            if clause.test.as_ref().and_then(is_constant_bool) != Some(false) {
                                self.walk_suite(
                                    &mut clause.body,
                                    false,
                                    in_fn,
                                    own_lines.as_deref_mut(),
                                );
                            }
                        }
                    }
                }
                Stmt::For(s) => {
                    self.push_line(start_ln, &mut own_lines);
                    self.walk_suite(&mut s.body, false, in_fn, own_lines.as_deref_mut());
                    self.walk_suite(&mut s.orelse, false, in_fn, own_lines.as_deref_mut());
                }
                Stmt::While(s) => {
                    self.push_line(start_ln, &mut own_lines);
                    if is_constant_bool(&s.test) != Some(false) {
                        self.walk_suite(&mut s.body, false, in_fn, own_lines.as_deref_mut());
                    }
                    self.walk_suite(&mut s.orelse, false, in_fn, own_lines.as_deref_mut());
                }
                Stmt::With(s) => {
                    self.push_line(start_ln, &mut own_lines);
                    self.walk_suite(&mut s.body, false, in_fn, own_lines.as_deref_mut());
                }
                Stmt::Try(s) => {
                    self.push_line(start_ln, &mut own_lines);
                    self.walk_suite(&mut s.body, false, in_fn, own_lines.as_deref_mut());
                    for ast::ExceptHandler::ExceptHandler(eh) in &mut s.handlers {
                        let eh_ln = self.lines.line(eh.start().to_u32());
                        self.push_line(eh_ln, &mut own_lines);
                        self.walk_suite(&mut eh.body, false, in_fn, own_lines.as_deref_mut());
                    }
                    self.walk_suite(&mut s.orelse, false, in_fn, own_lines.as_deref_mut());
                    self.walk_suite(&mut s.finalbody, false, in_fn, own_lines.as_deref_mut());
                }
                Stmt::Match(s) => {
                    self.push_line(start_ln, &mut own_lines);
                    for case in &mut s.cases {
                        let cs_ln = self.lines.line(case.start().to_u32());
                        self.push_line(cs_ln, &mut own_lines);
                        self.walk_suite(&mut case.body, false, in_fn, own_lines.as_deref_mut());
                    }
                }
                _ => self.push_line(start_ln, &mut own_lines),
            }
        }
    }

    fn push_line(&mut self, line: u32, own_lines: &mut Option<&mut Vec<u32>>) {
        if let Some(lines) = own_lines.as_deref_mut() {
            lines.push(line);
        } else {
            self.top_level_lines.push(line);
        }
    }

    fn record_function(&mut self, def: &mut ast::StmtFunctionDef, first_line: u32, def_line: u32) {
        let qualname = self.qualname_for(def.name.as_str(), def_line);
        let ordinal = {
            let entry = self.ordinals.entry(qualname.clone()).or_insert(0);
            let cur = *entry;
            *entry += 1;
            cur
        };
        let is_overload = def.decorator_list.iter().any(|d| {
            SemanticModel::is_overload_decorator(
                &d.expression,
                self.overload_names,
                self.overload_modules,
            )
        });
        let end_line = self.end_line(def.range);

        // Hash the full reduced body before nested functions stub their own inner bodies for the
        // outer skeleton.
        let body_hash = hash_suite(&def.body, self.source);

        let mut fn_body = std::mem::take(&mut def.body);
        let sig_stmt = Stmt::FunctionDef(def.clone());
        let signature = hash_suite(std::slice::from_ref(&sig_stmt), self.source);

        let fn_idx = self.functions.len();
        self.functions.push(FunctionFingerprint {
            qualname: qualname.clone(),
            ordinal,
            is_overload,
            first_line,
            def_line,
            end_line,
            signature,
            body: body_hash,
            executable_lines: Vec::new(),
        });

        let mut exec_lines = Vec::new();
        if !(is_overload && is_overload_stub_body(&fn_body)) {
            self.qual_stack.push((qualname, true));
            let saved_stack_len = self.qual_stack.len();
            // Reset stack to `[qualname]` so nested functions build `<qualname>.<locals>.<inner>`.
            let saved_outer = self
                .qual_stack
                .drain(..saved_stack_len - 1)
                .collect::<Vec<_>>();
            self.walk_suite(&mut fn_body, false, true, Some(&mut exec_lines));
            self.qual_stack.pop();
            self.qual_stack = saved_outer;
        }
        exec_lines.sort_unstable();
        exec_lines.dedup();
        self.functions[fn_idx].executable_lines = exec_lines;
    }
}

/// The clauses of the module body that have no effect.
struct Unreached<'m> {
    model: &'m SemanticModel,
    /// The names whose first read may load a module.
    lazy_names: FxHashSet<&'m str>,
}

impl Unreached<'_> {
    /// Whether `TYPE_CHECKING` keeps the clause from running and its test loads no module.
    fn holds(&self, clause: &ast::ElifElseClause) -> bool {
        self.model
            .guards_body(GuardKind::TypeChecking, &clause.body)
            && !clause.test.as_ref().is_some_and(|test| self.loads(test))
    }

    /// Whether the test `TYPE_CHECKING`, `module.TYPE_CHECKING`, or `not` one of them reads a name
    /// of a lazy import.
    fn loads(&self, test: &Expr) -> bool {
        match test {
            Expr::Name(name) => self.lazy_names.contains(name.id.as_str()),
            Expr::Attribute(attribute) => self.loads(&attribute.value),
            Expr::UnaryOp(not) => self.loads(&not.operand),
            _ => false,
        }
    }
}

/// Takes out of `body` the statements that have no effect: `pass`, the docstring when it is a
/// `documented` body, and the clauses in `unreached`, which is `None` in functions and classes.
fn reduce(body: &mut Suite, documented: bool, unreached: Option<&Unreached<'_>>) {
    let docstring = documented
        && (body.first().and_then(Stmt::as_expr_stmt))
            .is_some_and(|first| first.value.is_string_literal_expr());
    let statements = std::mem::take(body);
    for stmt in statements.into_iter().skip(usize::from(docstring)) {
        let mut stmt = match stmt {
            Stmt::Pass(_) => continue,
            Stmt::If(branch) => {
                reduce_if(branch, body, unreached);
                continue;
            }
            stmt => stmt,
        };
        let suites: Vec<&mut Suite> = match &mut stmt {
            Stmt::FunctionDef(def) => {
                reduce(&mut def.body, true, None);
                Vec::new()
            }
            Stmt::ClassDef(class) => {
                reduce(&mut class.body, true, None);
                Vec::new()
            }
            Stmt::For(each) => vec![&mut each.body, &mut each.orelse],
            Stmt::While(each) => vec![&mut each.body, &mut each.orelse],
            Stmt::With(with) => vec![&mut with.body],
            Stmt::Match(choice) => (choice.cases.iter_mut()).map(|c| &mut c.body).collect(),
            Stmt::Try(tried) => (tried.handlers.iter_mut())
                .map(|ast::ExceptHandler::ExceptHandler(handler)| &mut handler.body)
                .chain([&mut tried.body, &mut tried.orelse, &mut tried.finalbody])
                .collect(),
            _ => Vec::new(),
        };
        for suite in suites {
            reduce(suite, false, unreached);
        }
        body.push(stmt);
    }
}

/// Adds to `body` what has an effect of an `if` statement. An `else` that holds one `if` alone is
/// an `elif`, as in Python's own tree, and one whose clauses above are left out always runs: its
/// statements count as those around it.
fn reduce_if(stmt: ast::StmtIf, body: &mut Suite, unreached: Option<&Unreached<'_>>) {
    let mut clauses = clauses(stmt);
    clauses.retain(|clause| !unreached.is_some_and(|unreached| unreached.holds(clause)));
    for clause in &mut clauses {
        reduce(&mut clause.body, false, unreached);
    }
    let mut clauses = clauses.into_iter();
    let Some(first) = clauses.next() else {
        return;
    };
    let Some(test) = first.test else {
        body.extend(first.body);
        return;
    };
    let mut elif_else_clauses: Vec<_> = clauses.collect();
    if let Some(mut last) = elif_else_clauses.pop_if(|clause| clause.test.is_none()) {
        match last.body.pop() {
            Some(Stmt::If(nested)) if last.body.is_empty() => {
                elif_else_clauses.extend(self::clauses(nested));
            }
            Some(stmt) => {
                last.body.push(stmt);
                elif_else_clauses.push(last);
            }
            None => {}
        }
    }
    body.push(Stmt::If(ast::StmtIf {
        node_index: first.node_index,
        range: first.range,
        test: Box::new(test),
        body: first.body,
        elif_else_clauses,
    }));
}

/// The clauses of an `if` statement in their order, the first one like the others.
fn clauses(stmt: ast::StmtIf) -> Vec<ast::ElifElseClause> {
    let first = ast::ElifElseClause {
        range: stmt.range,
        node_index: stmt.node_index,
        test: Some(*stmt.test),
        body: stmt.body,
    };
    std::iter::once(first)
        .chain(stmt.elif_else_clauses)
        .collect()
}

/// Hashes the source of what the parser's tree does not hold as Python does, in the order of a
/// tree that is hashed already.
struct SourceTexts<'s> {
    source: &'s str,
    hash: Digest,
}

impl SourceTexts<'_> {
    fn text(&mut self, range: TextRange) {
        let text = self.source.get(range.to_std_range()).unwrap_or_default();
        as_read(text).hash(&mut self.hash);
    }

    /// The parser reads each lone surrogate (`"\ud800"`) as the replacement character, so that only
    /// the source tells one from another.
    fn surrogates(&mut self, value: &str, range: TextRange) {
        if value.contains(char::REPLACEMENT_CHARACTER) {
            self.text(range);
        }
    }
}

impl<'a> Visitor<'a> for SourceTexts<'_> {
    /// A t-string keeps the text of its expressions.
    fn visit_t_string(&mut self, t_string: &'a ast::TString) {
        for field in t_string.elements.interpolations() {
            self.text(field.range);
        }
        visitor::walk_t_string(self, t_string);
    }

    /// An annotation that `from __future__ import annotations` keeps as text keeps the `u`.
    fn visit_string_literal(&mut self, literal: &'a ast::StringLiteral) {
        if literal.flags.prefix().is_unicode() {
            self.text(literal.range);
        }
        self.surrogates(&literal.value, literal.range);
    }

    fn visit_interpolated_string_element(&mut self, element: &'a InterpolatedStringElement) {
        if let InterpolatedStringElement::Literal(literal) = element {
            self.surrogates(&literal.value, literal.range);
        }
        visitor::walk_interpolated_string_element(self, element);
    }
}

/// Feeds what the standard library's and the parser's `Hash` implementations write to BLAKE3, with
/// integers of one width and byte order on every platform.
struct Digest(blake3::Hasher);

impl Hasher for Digest {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn write_u16(&mut self, i: u16) {
        self.write(&i.to_le_bytes());
    }

    fn write_u32(&mut self, i: u32) {
        self.write(&i.to_le_bytes());
    }

    fn write_u64(&mut self, i: u64) {
        self.write(&i.to_le_bytes());
    }

    fn write_u128(&mut self, i: u128) {
        self.write(&i.to_le_bytes());
    }

    /// The length of a slice.
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }

    /// The variant of an enum. The signed integers of a fixed width go through the unsigned ones.
    fn write_isize(&mut self, i: isize) {
        self.write_i64(i as i64);
    }

    fn finish(&self) -> u64 {
        let hash = *self.0.finalize().as_bytes();
        hash.first_chunk()
            .map_or(0, |bytes| u64::from_le_bytes(*bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn fingerprint(source: &str) -> blake3::Hash {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);
        semantic_fingerprint(&module, source, &model)
    }

    #[test]
    fn sources_that_run_alike_have_one_fingerprint() {
        let typing = "from typing import TYPE_CHECKING\n";
        for (a, b) in [
            ("x=1 # one\n", "\n# two\nx = (1)\n"),
            ("x = 'a' \"b\"\r\n", "x = (\n    'ab'\n)\n"),
            (
                "def f():\n    \"one\"\nclass C:\n    \"two\"\n",
                "def f(): pass\nclass C:\n    pass\n",
            ),
            (
                "async def f():\n    \"one\"\n    return 1; pass\n",
                "async def f(): return 1\n",
            ),
            (
                "if a:\n    b\nelif c:\n    d\n",
                "if a: b\nelse:\n    if c: d\n    else: pass\n",
            ),
            ("if TYPE_CHECKING:\n    import a\n", ""),
            (
                "if TYPE_CHECKING:\n    import a\nelse:\n    a = 1\n",
                "a = 1\n",
            ),
            (
                "if not TYPE_CHECKING:\n    a = 1\nelse:\n    import a\n",
                "if not TYPE_CHECKING: a = 1\n",
            ),
            (
                "if TYPE_CHECKING:\n    import a\nelif x:\n    a = 1\nelse:\n    a = 2\n",
                "if x: a = 1\nelse: a = 2\n",
            ),
            (
                "if x:\n    a\nelif not TYPE_CHECKING:\n    b\nelif (yield_ := c()):\n    d\n",
                "if x: a\nelif not TYPE_CHECKING: b\n",
            ),
            (
                "for a in b:\n    if TYPE_CHECKING: a\n    c\nwith a:\n    if TYPE_CHECKING: a\n    c\n",
                "for a in b: c\nwith a: c\n",
            ),
            (
                "try:\n    if TYPE_CHECKING: a\nexcept A:\n    if TYPE_CHECKING: a\n    b\nelse: pass\nfinally: c\n",
                "try: pass\nexcept A: b\nfinally: c\n",
            ),
            (
                "while a: pass\nelse: pass\nmatch a:\n    case 1:\n        if TYPE_CHECKING: a\n        b\n",
                "while a: pass\nmatch a:\n    case 1: b\n",
            ),
            ("try: a\nexcept (B, C): d\n", "try: a\nexcept B, C: d\n"),
            ("t'{x}' t\"{ y=}\"", "t\"{x}{ y=}\""),
            // Python reads every line end as `\n`, also in a string and in the text of a field.
            (
                "x = '''a\r\nb\rc'''\r\nif TYPE_CHECKING: a\r\n",
                "x = 'a\\nb\\nc'\n",
            ),
            ("x = b'''a\r\nb'''", "x = b'''a\nb'''"),
            (
                "f'''a\r\n{x\r\n=}'''; t'''{\r\nx}\r\n'''",
                "f'''a\n{x\n=}'''; t'''{\nx}\n'''",
            ),
        ] {
            let of = |source: &str| fingerprint(&format!("{typing}{source}"));
            assert_eq!(of(a), of(b), "{a}\n{b}");
        }
        assert_eq!(
            fingerprint("\"\"\"one\"\"\"\nx\n"),
            fingerprint("# two\n('two' 'three')\nx")
        );
    }

    #[test]
    fn sources_that_run_differently_have_two() {
        let typing = "from typing import TYPE_CHECKING\n";
        for (a, b) in [
            // Literals and expressions.
            ("x = 1", "x = 1.0"),
            ("x = 'a'", "x = b'a'"),
            ("x = '\\n'", "x = r'\\n'"),
            ("x = '''a\r\nb'''", "x = 'a\\r\\nb'"),
            ("x = b'''a\r\nb'''", "x = b'a\\r\\nb'"),
            ("x = f'''{y}\r\n'''", "x = f'{y}\\r\\n'"),
            ("x = '\\ud800'", "x = '\\udfff'"),
            // Annotations kept as text show the `u`.
            ("def f(x: u'A'): ...", "def f(x: 'A'): ..."),
            ("x = f'\\ud800{y}'", "x = f'\\udfff{y}'"),
            ("x = (y,)", "x = [y]"),
            ("f'{x}'", "f'{x!r}'"),
            ("f'{x=}'", "f'{x = }'"),
            // PEP 750: the text of a field is a part of the template.
            ("t'{x}'", "f'{x}'"),
            ("t'{x}'", "t'{ x}'"),
            ("t'{x}'", "t'{(x)}'"),
            ("f(t'{x+1}')", "f(t'{x + 1}')"),
            ("t'{f\"{x #a\n}\"}'", "t'{f\"{x #b\n}\"}'"),
            // Annotations and type parameters (PEP 649, 695, 696).
            ("x: int", "x: str"),
            ("def f(a: int): ...", "def f(a): ..."),
            ("def f() -> int: ...", "def f(): ..."),
            ("(x): int", "x: int"),
            ("type A = int", "A = int"),
            ("type A[T] = T", "type A[*T] = T"),
            ("def f[T](): ...", "def f[T: int](): ..."),
            ("class C[T]: ...", "class C[T = int]: ..."),
            // Imports (PEP 810) and the statements around code.
            ("import a", "lazy import a"),
            ("from a import b", "lazy from a import b"),
            ("from a import b", "from .a import b"),
            ("def f(): ...", "async def f(): ..."),
            ("@a\ndef f(): ...", "def f(): ..."),
            ("class C(a): ...", "class C(a=a): ..."),
            ("for a in b: c", "for a in b:\n    pass\nelse: c"),
            ("while a: b", "if a: b"),
            ("with a: b", "with a as c: b"),
            (
                "async def f():\n    with a: b",
                "async def f():\n    async with a: b",
            ),
            ("if a: b\nc", "if a:\n    b\n    c"),
            ("if a: b\nelse: c", "if a: b\nc"),
            ("match a:\n    case b: c", "match a:\n    case b if b: c"),
            ("match a:\n    case 1: c", "match a:\n    case 2: c"),
            // Exceptions (PEP 654, 758).
            ("try: a\nexcept B: c", "try: a\nexcept* B: c"),
            ("try: a\nexcept B: c", "try: a\nexcept B as c: c"),
            (
                "try: a\nexcept: b\nelse: c",
                "try: a\nexcept: b\nfinally: c",
            ),
            ("try: a\nexcept: b", "try: a\nfinally: b"),
            // A string that is no docstring, and the guard of a script.
            ("x\n'a'", "x\n'b'"),
            ("def f(): b'a'", "def f(): pass"),
            (
                "if __name__ == '__main__': a",
                "if __name__ == '__main__': b",
            ),
            (
                "if TYPE_CHECKING: a\nelse: b",
                "if TYPE_CHECKING: b\nelse: a",
            ),
            ("if TYPE_CHECKING or x: a", "if TYPE_CHECKING or x: b"),
        ] {
            let of = |source: &str| fingerprint(&format!("{typing}{source}\n"));
            assert_ne!(of(a), of(b), "{a}\n{b}");
        }
    }

    /// Python compiles the code that never runs with the function or class around it.
    #[test]
    fn dead_code_in_a_function_or_class_counts() {
        for (dead, other, around) in [
            (
                "from a import x",
                "pass",
                "def f():\n    {}\n    return x\n",
            ),
            ("(x): int", "x: int", "def f():\n    {}\n    return x\n"),
            (
                "__x = 1",
                "pass",
                "class C:\n    def f(self):\n        {}\n        return _C__x\n",
            ),
            ("yield", "pass", "async def f():\n    {}\n    return\n"),
            (
                "global x",
                "nonlocal x",
                "def f(x):\n    def g():\n        {}\n        x = 1\n",
            ),
            (
                "global x",
                "pass",
                "def f(x):\n    def g():\n        {}\n        return x\n",
            ),
            (
                "x",
                "pass",
                "def f(x):\n    def g():\n        {}\n        return locals()\n",
            ),
            (
                "x: int",
                "pass",
                "def f(x):\n    class C:\n        {}\n        y = x\n",
            ),
        ] {
            let of = |dead: &str| {
                let around = around.replace("{}", &format!("if TYPE_CHECKING: {dead}"));
                fingerprint(&format!("from typing import TYPE_CHECKING\n{around}"))
            };
            assert_ne!(of(dead), of(other), "{dead}\n{around}");
            let without = around.replace("{}", "pass");
            let without = fingerprint(&format!("from typing import TYPE_CHECKING\n{without}"));
            assert_ne!(of(dead), without, "{dead}\n{around}");
        }
        let elif = |test: &str| {
            fingerprint(&format!(
                "from typing import TYPE_CHECKING\ndef f():\n    if not TYPE_CHECKING: return 1\n    elif {test}: pass\n"
            ))
        };
        assert_ne!(elif("(yield)"), elif("x"));
    }

    /// The first read of a name a lazy import binds loads the module.
    #[test]
    fn a_test_that_loads_a_module_counts() {
        for (import, test) in [
            ("lazy from typing import TYPE_CHECKING", "TYPE_CHECKING"),
            ("lazy import typing as t", "t.TYPE_CHECKING"),
            ("lazy import typing", "not not typing.TYPE_CHECKING"),
            (
                "__lazy_modules__ = ['typing']\nimport typing",
                "typing.TYPE_CHECKING",
            ),
        ] {
            let of = |guard: &str| fingerprint(&format!("{import}\n{guard}"));
            let guard = format!("if {test}: a\n");
            assert_ne!(of(&guard), of(""), "{import}");
            let eager = import.replace("lazy ", "").replace("'typing'", "'other'");
            let of = |guard: &str| fingerprint(&format!("{eager}\n{guard}"));
            assert_eq!(of(&guard), of(""), "{eager}");
        }
    }

    /// One value for every platform. An update of the parser (the order of its variants) or of the
    /// Rust toolchain (what `derive(Hash)` writes) may change it: then put in the new value, and say
    /// in the changelog that every fingerprint changed, for those who store them.
    #[test]
    fn a_fingerprint_is_the_same_on_every_platform() {
        let source = "\
\"\"\"doc\"\"\"
lazy import a
x: int = 0x10 + 1.5 + 2j + 123456789012345678901234567890

@d
async def f[T](a, /, b=1, *c, **e) -> None:
    async with a as g:
        match g:
            case {\"k\": [1, *_]} if not a < b <= 1:
                yield t\"{ a!r:>{b}}é\"
            case _:
                return
    try:
        del c[1:2]
    except* E as h:
        raise
";
        assert_eq!(
            fingerprint(source).to_hex().as_str(),
            "7df9a38f70a079aa997e7a2edbc59e84938cd548d9a5a9ee17a51bed5cda3825"
        );
    }

    #[test]
    fn integers_are_written_with_one_width_and_order() {
        let written = |write: fn(&mut Digest)| {
            let mut digest = Digest(blake3::Hasher::new());
            write(&mut digest);
            (digest.0.finalize(), digest.finish())
        };
        for (got, bytes) in [
            (written(|d| d.write_u16(1)), &[1, 0][..]),
            (written(|d| d.write_i32(-2)), &[254, 255, 255, 255]),
            (written(|d| d.write_u64(3)), &[3, 0, 0, 0, 0, 0, 0, 0]),
            (written(|d| d.write_usize(4)), &[4, 0, 0, 0, 0, 0, 0, 0]),
            (written(|d| d.write_isize(-1)), &[255; 8]),
            (written(|d| d.write_u128(u128::MAX)), &[255; 16]),
        ] {
            let hash = blake3::hash(bytes);
            let first = <[u8; 8]>::try_from(&hash.as_bytes()[..8]).unwrap();
            assert_eq!(got, (hash, u64::from_le_bytes(first)));
        }
    }

    #[test]
    fn module_fingerprints_preserve_column_zero_multiline_strings_and_overloads() {
        let base = "\
from typing import overload

@overload
def parse(x: int) -> int: ...

@overload
def parse(x: str) -> str: ...

@wrap
def parse(x: int | str) -> int | str:
    \"\"\"doc a\"\"\"
    sql = \"\"\"SELECT 1
FROM dual\"\"\"
    return x
";
        let shifted = "\
# extra header comment
from typing import overload


@overload
def parse(x: int) -> int:
    ...

@overload
def parse(x: str) -> str:
    ...

@wrap
def parse(x: int | str) -> int | str:
    \"\"\"doc b changed\"\"\"
    # internal comment shift
    sql = \"\"\"SELECT 1
FROM dual\"\"\"
    return x
";
        let run = |src: &str| {
            let module = parse_module(src).unwrap();
            let lines = LineIndex::from_source(src);
            let profile = RuntimeProfile::from(PythonVersion::PY315);
            let model = analyze_module(&module, src, profile);
            module_fingerprints(&module, src, &model, &lines, profile)
        };
        let fp_a = run(base);
        let fp_crlf = run(&base.replace('\n', "\r\n"));
        assert_eq!(fp_a, fp_crlf);
        let fp_b = run(shifted);
        assert_eq!(fp_a.module, fp_b.module);
        assert_eq!(fp_a.top_level, fp_b.top_level);
        assert_eq!(fp_a.functions.len(), 3);
        assert_eq!(fp_b.functions.len(), 3);
        assert!(fp_a.functions[0].is_overload && fp_a.functions[0].ordinal == 0);
        assert!(fp_a.functions[1].is_overload && fp_a.functions[1].ordinal == 1);
        assert!(!fp_a.functions[2].is_overload && fp_a.functions[2].ordinal == 2);
        assert_eq!(fp_a.functions[2].body, fp_b.functions[2].body);
        assert_eq!(fp_a.functions[2].signature, fp_b.functions[2].signature);
        assert_eq!(fp_a.functions[2].first_line, 9);
        assert_eq!(fp_a.functions[2].def_line, 10);
        assert_eq!(fp_b.functions[2].first_line, 13);
        assert_eq!(fp_b.functions[2].def_line, 14);
        assert_eq!(fp_a.functions[2].executable_lines, vec![12, 14]);
        assert_eq!(fp_b.functions[2].executable_lines, vec![17, 19]);

        // Changing column-0 indentation inside the multiline string changes the body hash!
        let altered_str = shifted.replace("FROM dual", "    FROM dual");
        let fp_c = run(&altered_str);
        assert_ne!(fp_b.functions[2].body, fp_c.functions[2].body);
        assert_eq!(
            fp_b.top_level, fp_c.top_level,
            "body edit leaves top-level skeleton hash intact"
        );
    }

    #[test]
    fn module_fingerprints_cover_compound_control_flow_classes_and_global_nested_defs() {
        let src = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import only_types

STATE = 0
obj.attr: int

@cls_dec
class Box:
    field: int
    val: int = 1
    def method(self, x):
        global STATE
        (ignored): int
        local_only: int
        if TYPE_CHECKING:
            dead_in_fn = 1
        if x > 10:
            STATE = 10
        elif TYPE_CHECKING:
            dead_elif = 1
        if False:
            never = 1
        elif x > 0:
            STATE = 1
        else:
            STATE = 2
        for item in [x]:
            with mgr():
                pass
        else:
            done = True
        while x < 0:
            x += 1
        else:
            w_done = True
        try:
            work()
        except ValueError:
            recover()
        else:
            ok = True
        finally:
            cleanup()
        match x:
            case 1:
                hit = 1

        def nested():
            return x

        global hoisted_fn
        def hoisted_fn():
            return STATE
        return nested()
";
        let module = parse_module(src).unwrap();
        let lines = LineIndex::from_source(src);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, src, profile);
        let fps = module_fingerprints(&module, src, &model, &lines, profile);
        let names: Vec<&str> = fps.functions.iter().map(|f| f.qualname.as_str()).collect();
        assert_eq!(
            names,
            vec!["Box.method", "Box.method.<locals>.nested", "hoisted_fn"]
        );
        assert!(fps.top_level_lines.contains(&6));
        assert!(fps.top_level_lines.contains(&8));
        assert!(!fps.functions[0].executable_lines.is_empty());
    }
}
