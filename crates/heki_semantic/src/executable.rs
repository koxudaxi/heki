//! Which statements and branch arcs of a module CPython compiles into executable bytecode.

use crate::{GuardKind, SemanticModel};
use heki_ast::raw_ast::{self as ast, ExceptHandler, Expr, Number, Pattern, Stmt, UnaryOp};
use heki_ast::{LineIndex, ParsedModule, Ranged};
use heki_env::RuntimeProfile;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

/// An executable statement of a module, with the 1-based line range on which `sys.monitoring`
/// or `sys.settrace` may report a line event for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableStmt {
    /// The canonical 1-based statement line reported by coverage tools (for a decorated
    /// `def` or `class`, each decorator has its own entry and the definition itself stands on
    /// its keyword line).
    pub line: u32,
    /// Inclusive `(start_line, end_line)` range of lines whose runtime execution counts as
    /// executing this statement (for example, a multi-line expression or clause header).
    pub hit_lines: (u32, u32),
}

/// Where one outgoing arc of a [`BranchPoint`] lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchTarget {
    /// Enters a clause body spanning `start_line..=end_line`, reported at `expected_line`.
    InRange {
        start_line: u32,
        end_line: u32,
        expected_line: i32,
    },
    /// Leaves a skipped clause body `excl_start..=excl_end` toward `expected_line` (negative
    /// `-co_firstlineno` when exiting the enclosing function or class frame).
    OutsideRange {
        excl_start: u32,
        excl_end: u32,
        expected_line: i32,
    },
}

impl BranchTarget {
    pub fn expected_line(&self) -> i32 {
        match *self {
            Self::InRange { expected_line, .. } | Self::OutsideRange { expected_line, .. } => {
                expected_line
            }
        }
    }
}

/// A control-flow decision point (`if`, `elif`, `for`, `while`, `match`) with its outgoing arcs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchPoint {
    pub decision_line: u32,
    /// Inclusive `(start_line, end_line)` of the decision header tokens.
    pub from_lines: (u32, u32),
    pub targets: Vec<BranchTarget>,
}

impl BranchPoint {
    /// Whether an observed runtime line transition `(from, to)` satisfies `target`.
    pub fn matches_arc(&self, target: &BranchTarget, from: u32, to: i32) -> bool {
        if from < self.from_lines.0 || from > self.from_lines.1 {
            return false;
        }
        match *target {
            BranchTarget::InRange {
                start_line,
                end_line,
                ..
            } => to >= start_line as i32 && to <= end_line as i32,
            BranchTarget::OutsideRange {
                excl_start,
                excl_end,
                ..
            } => {
                let inside_header =
                    to >= self.from_lines.0 as i32 && to <= self.from_lines.1 as i32;
                !inside_header && (to < 0 || to < excl_start as i32 || to > excl_end as i32)
            }
        }
    }
}

/// The executable statements, excluded statement lines, and branch decision points of a module
/// ([`SemanticModel::executable_code`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableCode {
    pub statements: Vec<ExecutableStmt>,
    pub excluded_lines: Vec<u32>,
    pub branches: Vec<BranchPoint>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    Module,
    Class,
    Function,
}

impl SemanticModel {
    /// The statements and branch decision points CPython compiles for `module` under `profile`,
    /// without line-exclusion pragmas.
    pub fn executable_code(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        profile: RuntimeProfile,
    ) -> ExecutableCode {
        self.executable_code_with(module, lines, profile, &|_, _| false, &|_, _| false)
    }

    /// [`Self::executable_code`] with caller-supplied line-range predicates for excluded blocks
    /// (`# pragma: no cover`) and excluded branch headers (`# pragma: no branch`).
    ///
    /// Models CPython 3.11-3.15 bytecode generation:
    /// - Module, class, and function docstrings emit no bytecode.
    /// - `global` and `nonlocal` declarations emit no bytecode.
    /// - A valueless parenthesized-name annotation `(x): T` emits no bytecode in any scope.
    /// - A valueless simple annotation `x: T` emits no bytecode in a function body (PEP 526), or
    ///   in a class body on Python 3.14+ without `from __future__ import annotations` (PEP 649),
    ///   while `obj.x: T` and `seq[i]: T` evaluate their receiver in every scope.
    /// - Clauses guarded by `if TYPE_CHECKING:` ([`Self::dead_clauses`]), bodies under constant
    ///   `if False:` / `if 0:`, and stub bodies (`...` / `pass`) of `@typing.overload` functions
    ///   never run.
    pub fn executable_code_with(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        profile: RuntimeProfile,
        is_excluded: &dyn Fn(u32, u32) -> bool,
        is_no_branch: &dyn Fn(u32, u32) -> bool,
    ) -> ExecutableCode {
        let dead_tc_lines = self.dead_type_checking_lines(module, lines);
        let (overload_names, overload_modules) = self.imported_overload_symbols();
        let mut collector = ExecCollector {
            module,
            lines,
            deferred_class_annotations: profile.pep649_deferred_annotations
                && !self.has_future_annotations,
            dead_tc_lines: &dead_tc_lines,
            overload_names: &overload_names,
            overload_modules: &overload_modules,
            is_excluded,
            is_no_branch,
            out: ExecutableCode::default(),
        };
        collector.collect_suite(module.suite(), BodyKind::Module, true, false, -1);
        collector.out
    }

    pub(crate) fn dead_type_checking_lines(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
    ) -> FxHashSet<u32> {
        let mut dead = FxHashSet::default();
        for clause in self.dead_clauses(module) {
            if clause.kind != GuardKind::TypeChecking {
                continue;
            }
            let start = lines.line(clause.span.start);
            let end = lines.line(clause.span.end.saturating_sub(1).max(clause.span.start));
            dead.extend(start..=end);
        }
        dead
    }

    pub(crate) fn imported_overload_symbols(&self) -> (FxHashSet<&str>, FxHashSet<&str>) {
        let mut direct = FxHashSet::default();
        let mut modules = FxHashSet::default();
        for imp in self.imports.iter().filter(|imp| imp.level == 0) {
            let is_typing_mod = |m: &str| matches!(m, "typing" | "typing_extensions");
            if imp.is_from {
                if imp.module.as_deref().is_some_and(is_typing_mod)
                    && imp.imported_name == "overload"
                {
                    direct.insert(imp.bound_name.as_str());
                }
            } else if is_typing_mod(&imp.imported_name) {
                modules.insert(imp.bound_name.as_str());
            }
        }
        (direct, modules)
    }

    pub(crate) fn is_overload_decorator(
        expr: &Expr,
        direct: &FxHashSet<&str>,
        modules: &FxHashSet<&str>,
    ) -> bool {
        match expr {
            Expr::Name(n) => direct.contains(n.id.as_str()),
            Expr::Attribute(a) if a.attr.as_str() == "overload" => {
                matches!(&*a.value, Expr::Name(n) if modules.contains(n.id.as_str()))
            }
            _ => false,
        }
    }
}

fn is_docstring_stmt(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::Expr(e) if e.value.is_string_literal_expr())
}

pub(crate) fn is_overload_stub_body(body: &[Stmt]) -> bool {
    let rest = match body.first() {
        Some(first) if is_docstring_stmt(first) => &body[1..],
        _ => body,
    };
    !rest.is_empty()
        && rest.iter().all(|stmt| match stmt {
            Stmt::Pass(_) => true,
            Stmt::Expr(e) => e.value.is_ellipsis_literal_expr(),
            _ => false,
        })
}

pub(crate) fn is_constant_bool(expr: &Expr) -> Option<bool> {
    match expr {
        Expr::BooleanLiteral(b) => Some(b.value),
        Expr::NumberLiteral(n) => match &n.value {
            Number::Int(i) => i.as_u64().map(|v| v != 0),
            _ => None,
        },
        Expr::UnaryOp(u) if u.op == UnaryOp::Not => is_constant_bool(&u.operand).map(|b| !b),
        _ => None,
    }
}

fn is_irrefutable_pattern(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::MatchAs(p) => p.pattern.as_deref().is_none_or(is_irrefutable_pattern),
        Pattern::MatchOr(p) => p.patterns.iter().any(is_irrefutable_pattern),
        _ => false,
    }
}

fn is_irrefutable_match_case(case: &ast::MatchCase) -> bool {
    case.guard.is_none() && is_irrefutable_pattern(&case.pattern)
}

struct ExecCollector<'a> {
    module: &'a ParsedModule,
    lines: &'a LineIndex,
    deferred_class_annotations: bool,
    dead_tc_lines: &'a FxHashSet<u32>,
    overload_names: &'a FxHashSet<&'a str>,
    overload_modules: &'a FxHashSet<&'a str>,
    is_excluded: &'a dyn Fn(u32, u32) -> bool,
    is_no_branch: &'a dyn Fn(u32, u32) -> bool,
    out: ExecutableCode,
}

impl ExecCollector<'_> {
    fn end_line(&self, range: heki_ast::TextRange) -> u32 {
        let s = range.start().to_u32();
        let e = range.end().to_u32().saturating_sub(1).max(s);
        self.lines.line(e)
    }

    fn excluded(&self, start: u32, end: u32) -> bool {
        (!self.dead_tc_lines.is_empty() && (start..=end).all(|ln| self.dead_tc_lines.contains(&ln)))
            || (self.is_excluded)(start, end)
    }

    fn no_branch(&self, start: u32, end: u32) -> bool {
        (self.is_no_branch)(start, end)
    }

    fn record(&mut self, line: u32, hit_start: u32, hit_end: u32, in_excluded: bool) {
        if in_excluded {
            self.out.excluded_lines.push(line);
        } else {
            self.out.statements.push(ExecutableStmt {
                line,
                hit_lines: (hit_start, hit_end.max(hit_start)),
            });
        }
    }

    fn emits_no_bytecode(&self, stmt: &Stmt, kind: BodyKind) -> bool {
        match stmt {
            Stmt::Global(_) | Stmt::Nonlocal(_) => true,
            Stmt::AnnAssign(ann) if ann.value.is_none() => {
                if !ann.target.is_name_expr() {
                    return false;
                }
                if !ann.simple {
                    // CPython compiles `(x): T` without a value to zero instructions in every scope.
                    return true;
                }
                match kind {
                    BodyKind::Function => true,
                    BodyKind::Class => self.deferred_class_annotations,
                    BodyKind::Module => false,
                }
            }
            _ => false,
        }
    }

    fn body_span(
        &self,
        stmts: &[Stmt],
        kind: BodyKind,
        skip_docstring: bool,
    ) -> Option<(u32, u32)> {
        let start_idx = usize::from(skip_docstring && stmts.first().is_some_and(is_docstring_stmt));
        let slice = stmts.get(start_idx..)?;
        let first = slice.iter().find(|s| !self.emits_no_bytecode(s, kind))?;
        let last = slice
            .iter()
            .rev()
            .find(|s| !self.emits_no_bytecode(s, kind))?;
        let first_line = self.lines.line(first.start().to_u32());
        let last_line = self.end_line(last.range()).max(first_line);
        Some((first_line, last_line))
    }

    fn header_lines<'n>(&self, node: impl Into<ast::AnyNodeRef<'n>>, fallback: u32) -> (u32, u32) {
        self.module
            .clause_header_lines(node, self.lines)
            .unwrap_or((fallback, fallback))
    }

    fn record_decorated_header(
        &mut self,
        stmt: &Stmt,
        decorators: &[ast::Decorator],
        start_line: u32,
        h_start: u32,
        h_end: u32,
        in_excluded: bool,
    ) -> u32 {
        if decorators.is_empty() {
            self.record(start_line, h_start, h_end, in_excluded);
            return start_line;
        }
        for dec in decorators {
            let ds = self.lines.line(dec.start().to_u32());
            let de = self.end_line(dec.range());
            let dec_excl = in_excluded || self.excluded(ds, de);
            self.record(ds, ds, de, dec_excl);
        }
        let kw_line = self
            .module
            .definition_keyword_line(stmt, self.lines)
            .unwrap_or(h_end);
        self.record(kw_line, kw_line, h_end, in_excluded);
        start_line
    }

    fn stmt_entry_target(&self, stmt: &Stmt, kind: BodyKind) -> Option<i32> {
        if self.emits_no_bytecode(stmt, kind) {
            return None;
        }
        let start_line = self.lines.line(stmt.start().to_u32());
        let end_line = self.end_line(stmt.range());
        match stmt {
            Stmt::If(i) => {
                let (hs, he) = self.header_lines(stmt, start_line);
                if !self.excluded(hs, he) {
                    return Some(start_line as i32);
                }
                for cl in &i.elif_else_clauses {
                    let cs = self.lines.line(cl.start().to_u32());
                    let (_, ch) = self.header_lines(cl, cs);
                    if self.excluded(cs, ch) {
                        continue;
                    }
                    if cl.test.is_some() {
                        return Some(cs as i32);
                    }
                    if let Some((es, _)) = self.body_span(&cl.body, kind, false) {
                        return Some(es as i32);
                    }
                }
                None
            }
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {
                let (hs, he) = self.header_lines(stmt, start_line);
                (!self.excluded(hs, he)).then_some(hs as i32)
            }
            Stmt::For(_) | Stmt::While(_) | Stmt::With(_) | Stmt::Try(_) | Stmt::Match(_) => {
                let (hs, he) = self.header_lines(stmt, start_line);
                (!self.excluded(hs, he)).then_some(start_line as i32)
            }
            _ => (!self.excluded(start_line, end_line)).then_some(start_line as i32),
        }
    }

    fn first_suite_target(&self, stmts: &[Stmt], kind: BodyKind, fallback: i32) -> i32 {
        stmts
            .iter()
            .find_map(|stmt| self.stmt_entry_target(stmt, kind))
            .unwrap_or(fallback)
    }

    fn suite_next_targets(
        &self,
        stmts: &[Stmt],
        kind: BodyKind,
        skip_docstring: bool,
        fallback: i32,
    ) -> Vec<i32> {
        let needs_targets = stmts.iter().any(|s| {
            matches!(
                s,
                Stmt::If(_)
                    | Stmt::For(_)
                    | Stmt::While(_)
                    | Stmt::With(_)
                    | Stmt::Try(_)
                    | Stmt::Match(_)
            )
        });
        if !needs_targets {
            return Vec::new();
        }
        let mut next_targets = vec![fallback; stmts.len()];
        let mut running = fallback;
        for idx in (0..stmts.len()).rev() {
            next_targets[idx] = running;
            if !(idx == 0 && skip_docstring && is_docstring_stmt(&stmts[idx]))
                && let Some(entry) = self.stmt_entry_target(&stmts[idx], kind)
            {
                running = entry;
            }
        }
        next_targets
    }

    fn clause_false_target(
        &self,
        clause: &ast::ElifElseClause,
        kind: BodyKind,
    ) -> Option<BranchTarget> {
        let cs = self.lines.line(clause.start().to_u32());
        let ce = self.end_line(clause.range());
        let (_, ch) = self.header_lines(clause, cs);
        if self.excluded(cs, ch) {
            return None;
        }
        let (fs, fe, exp) = if clause.test.is_some() {
            (cs, ch.max(cs), cs as i32)
        } else if let Some((es, ee)) = self.body_span(&clause.body, kind, false) {
            (cs.min(es), ee, es as i32)
        } else {
            (cs, ce, cs as i32)
        };
        Some(BranchTarget::InRange {
            start_line: fs,
            end_line: fe,
            expected_line: exp,
        })
    }

    fn push_if_branch(
        &mut self,
        (decision_line, hdr_end): (u32, u32),
        test: Option<&Expr>,
        body: &[Stmt],
        next_clause: Option<&ast::ElifElseClause>,
        next_expected: i32,
        kind: BodyKind,
    ) {
        if test.and_then(is_constant_bool).is_some() {
            return;
        }
        let Some((bs, be)) = self.body_span(body, kind, false) else {
            return;
        };
        let mut targets = vec![BranchTarget::InRange {
            start_line: bs,
            end_line: be,
            expected_line: bs as i32,
        }];
        if let Some(cl) = next_clause {
            if let Some(ft) = self.clause_false_target(cl, kind) {
                targets.push(ft);
            }
        } else {
            targets.push(BranchTarget::OutsideRange {
                excl_start: bs,
                excl_end: be,
                expected_line: next_expected,
            });
        }
        if targets.len() >= 2 {
            self.out.branches.push(BranchPoint {
                decision_line,
                from_lines: (decision_line, hdr_end.max(decision_line)),
                targets,
            });
        }
    }

    fn push_loop_branch(
        &mut self,
        (start_line, hdr_end): (u32, u32),
        body: &[Stmt],
        orelse: &[Stmt],
        orelse_excluded: bool,
        next_expected: i32,
        kind: BodyKind,
    ) {
        let Some((bs, be)) = self.body_span(body, kind, false) else {
            return;
        };
        let exit_target =
            if !orelse_excluded && let Some((os, oe)) = self.body_span(orelse, kind, false) {
                BranchTarget::InRange {
                    start_line: os,
                    end_line: oe,
                    expected_line: os as i32,
                }
            } else {
                BranchTarget::OutsideRange {
                    excl_start: bs,
                    excl_end: be,
                    expected_line: next_expected,
                }
            };
        self.out.branches.push(BranchPoint {
            decision_line: start_line,
            from_lines: (start_line, hdr_end.max(start_line)),
            targets: vec![
                BranchTarget::InRange {
                    start_line: bs,
                    end_line: be,
                    expected_line: bs as i32,
                },
                exit_target,
            ],
        });
    }

    fn collect_suite(
        &mut self,
        stmts: &[Stmt],
        kind: BodyKind,
        skip_docstring: bool,
        in_excluded: bool,
        enclosing_fallthrough: i32,
    ) {
        let next_targets =
            self.suite_next_targets(stmts, kind, skip_docstring, enclosing_fallthrough);
        for (idx, stmt) in stmts.iter().enumerate() {
            if idx == 0 && skip_docstring && is_docstring_stmt(stmt) {
                continue;
            }
            if self.emits_no_bytecode(stmt, kind) {
                continue;
            }
            let start_line = self.lines.line(stmt.start().to_u32());
            let end_line = self.end_line(stmt.range());
            let next_expected = next_targets
                .get(idx)
                .copied()
                .unwrap_or(enclosing_fallthrough);

            match stmt {
                Stmt::FunctionDef(f) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let is_overload = f.decorator_list.iter().any(|d| {
                        SemanticModel::is_overload_decorator(
                            &d.expression,
                            self.overload_names,
                            self.overload_modules,
                        )
                    });
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    let first_lineno = self.record_decorated_header(
                        stmt,
                        &f.decorator_list,
                        start_line,
                        h_start,
                        h_end,
                        blk_excl,
                    );
                    // `typing.overload` discards the compiled stub body (`...` / `pass`), so it
                    // never executes at runtime; only a body with real statements is traversed.
                    if !(is_overload && is_overload_stub_body(&f.body)) {
                        self.collect_suite(
                            &f.body,
                            BodyKind::Function,
                            true,
                            blk_excl,
                            -(first_lineno as i32),
                        );
                    }
                }
                Stmt::ClassDef(c) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    let first_lineno = self.record_decorated_header(
                        stmt,
                        &c.decorator_list,
                        start_line,
                        h_start,
                        h_end,
                        blk_excl,
                    );
                    self.collect_suite(
                        &c.body,
                        BodyKind::Class,
                        true,
                        blk_excl,
                        -(first_lineno as i32),
                    );
                }
                Stmt::If(i) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let if_excl = in_excluded || self.excluded(h_start, h_end);
                    let const_test = is_constant_bool(&i.test);
                    self.record(start_line, h_start, h_end, if_excl);
                    if !if_excl && !in_excluded && !self.no_branch(h_start, h_end) {
                        self.push_if_branch(
                            (start_line, h_end),
                            Some(&i.test),
                            &i.body,
                            i.elif_else_clauses.first(),
                            next_expected,
                            kind,
                        );
                    }
                    if const_test != Some(false) {
                        self.collect_suite(&i.body, kind, false, if_excl, next_expected);
                    }
                    for (ci, clause) in i.elif_else_clauses.iter().enumerate() {
                        let cs = self.lines.line(clause.start().to_u32());
                        let (cl_start, cl_hdr_end) = self.header_lines(clause, cs);
                        let cl_excl = in_excluded || self.excluded(cl_start, cl_hdr_end);
                        let cl_const = clause.test.as_ref().and_then(is_constant_bool);
                        if clause.test.is_some() {
                            self.record(cl_start, cl_start, cl_hdr_end, cl_excl);
                            if !cl_excl && !self.no_branch(cl_start, cl_hdr_end) {
                                self.push_if_branch(
                                    (cl_start, cl_hdr_end),
                                    clause.test.as_ref(),
                                    &clause.body,
                                    i.elif_else_clauses.get(ci + 1),
                                    next_expected,
                                    kind,
                                );
                            }
                        }
                        if cl_const != Some(false) {
                            self.collect_suite(&clause.body, kind, false, cl_excl, next_expected);
                        }
                    }
                }
                Stmt::For(f) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    let else_excl = blk_excl
                        || self
                            .module
                            .else_header_lines(stmt, self.lines)
                            .is_some_and(|(es, ee)| self.excluded(es, ee));
                    self.record(start_line, h_start, h_end, blk_excl);
                    if !blk_excl && !self.no_branch(h_start, h_end) {
                        self.push_loop_branch(
                            (start_line, h_end),
                            &f.body,
                            &f.orelse,
                            else_excl,
                            next_expected,
                            kind,
                        );
                    }
                    self.collect_suite(&f.body, kind, false, blk_excl, start_line as i32);
                    self.collect_suite(&f.orelse, kind, false, else_excl, next_expected);
                }
                Stmt::While(w) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    let else_excl = blk_excl
                        || self
                            .module
                            .else_header_lines(stmt, self.lines)
                            .is_some_and(|(es, ee)| self.excluded(es, ee));
                    let const_test = is_constant_bool(&w.test);
                    self.record(start_line, h_start, h_end, blk_excl);
                    if !blk_excl && !self.no_branch(h_start, h_end) && const_test.is_none() {
                        self.push_loop_branch(
                            (start_line, h_end),
                            &w.body,
                            &w.orelse,
                            else_excl,
                            next_expected,
                            kind,
                        );
                    }
                    if const_test != Some(false) {
                        self.collect_suite(&w.body, kind, false, blk_excl, start_line as i32);
                    }
                    self.collect_suite(&w.orelse, kind, false, else_excl, next_expected);
                }
                Stmt::With(w) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    self.record(start_line, h_start, h_end, blk_excl);
                    self.collect_suite(&w.body, kind, false, blk_excl, next_expected);
                }
                Stmt::Try(t) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    let else_excl = blk_excl
                        || self
                            .module
                            .else_header_lines(stmt, self.lines)
                            .is_some_and(|(es, ee)| self.excluded(es, ee));
                    let finally_excl = blk_excl
                        || self
                            .module
                            .finally_header_lines(stmt, self.lines)
                            .is_some_and(|(fs, fe)| self.excluded(fs, fe));
                    self.record(start_line, h_start, h_end, blk_excl);
                    let final_tgt = if finally_excl {
                        next_expected
                    } else {
                        self.first_suite_target(&t.finalbody, kind, next_expected)
                    };
                    let body_tgt = if else_excl {
                        final_tgt
                    } else {
                        self.first_suite_target(&t.orelse, kind, final_tgt)
                    };
                    self.collect_suite(&t.body, kind, false, blk_excl, body_tgt);
                    for h in &t.handlers {
                        let hs = self.lines.line(h.start().to_u32());
                        let (eh_start, eh_hdr_end) = self.header_lines(h, hs);
                        let ExceptHandler::ExceptHandler(eh) = h;
                        let eh_excl = blk_excl || self.excluded(eh_start, eh_hdr_end);
                        self.record(eh_start, eh_start, eh_hdr_end, eh_excl);
                        self.collect_suite(&eh.body, kind, false, eh_excl, final_tgt);
                    }
                    self.collect_suite(&t.orelse, kind, false, else_excl, final_tgt);
                    self.collect_suite(&t.finalbody, kind, false, finally_excl, next_expected);
                }
                Stmt::Match(m) => {
                    let (h_start, h_end) = self.header_lines(stmt, start_line);
                    let blk_excl = in_excluded || self.excluded(h_start, h_end);
                    self.record(start_line, h_start, h_end, blk_excl);
                    let skip_match_br = blk_excl || self.no_branch(h_start, h_end);
                    let mut targets = Vec::new();
                    let mut has_wildcard = false;
                    for case in &m.cases {
                        let cs = self.lines.line(case.start().to_u32());
                        let (cs, ch) = self.header_lines(case, cs);
                        let case_excl = blk_excl || self.excluded(cs, ch);
                        self.record(cs, cs, ch, case_excl);
                        if !case_excl {
                            if is_irrefutable_match_case(case) {
                                has_wildcard = true;
                            }
                            if let Some((bs, be)) = self.body_span(&case.body, kind, false) {
                                targets.push(BranchTarget::InRange {
                                    start_line: bs,
                                    end_line: be,
                                    expected_line: bs as i32,
                                });
                            }
                        }
                        self.collect_suite(&case.body, kind, false, case_excl, next_expected);
                    }
                    if !skip_match_br && !has_wildcard && !targets.is_empty() {
                        targets.push(BranchTarget::OutsideRange {
                            excl_start: start_line,
                            excl_end: end_line,
                            expected_line: next_expected,
                        });
                    }
                    if !skip_match_br && targets.len() >= 2 {
                        self.out.branches.push(BranchPoint {
                            decision_line: start_line,
                            from_lines: (start_line, end_line.max(start_line)),
                            targets,
                        });
                    }
                }
                _ => {
                    let s_excl = in_excluded || self.excluded(start_line, end_line);
                    self.record(start_line, start_line, end_line, s_excl);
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
    use heki_env::PythonVersion;

    fn exec_lines(source: &str, version: PythonVersion) -> (Vec<u32>, Vec<(u32, Vec<i32>)>) {
        let module = parse_module(source).unwrap();
        let lines = LineIndex::from_source(source);
        let profile = RuntimeProfile::from(version);
        let model = analyze_module(&module, source, profile);
        let code = model.executable_code(&module, &lines, profile);
        let stmts = code.statements.iter().map(|s| s.line).collect();
        let branches = code
            .branches
            .iter()
            .map(|b| {
                let tgts = b.targets.iter().map(BranchTarget::expected_line).collect();
                (b.decision_line, tgts)
            })
            .collect();
        (stmts, branches)
    }

    #[test]
    fn omits_declarations_docstrings_overloads_and_pep649_class_annotations() {
        let source = "\
from typing_extensions import overload as ov
x: int
(mx): int

class C:
    \"\"\"cls doc\"\"\"
    a: int
    (ca): int
    b: int = 1
    arr = []
    arr[0]: int

@ov
def f(v: int) -> int:
    ...

def f(v: int | str) -> int | str:
    \"\"\"fn doc\"\"\"
    global x
    la: int
    (lpa): int
    if False:
        dead = 1
    return v
";
        let (lines_315, branches_315) = exec_lines(source, PythonVersion::PY315);
        assert_eq!(
            lines_315,
            vec![1, 2, 5, 9, 10, 11, 13, 14, 17, 22, 24],
            "3.15 executable lines"
        );
        assert!(branches_315.is_empty(), "if False creates no branch");
        let (_, simple_br) = exec_lines("if cond:\n    a = 1\n", PythonVersion::PY315);
        assert_eq!(simple_br, vec![(1, vec![2, -1])]);

        let (lines_313, _) = exec_lines(source, PythonVersion::PY313);
        assert!(
            lines_313.contains(&7),
            "3.13 evaluates simple class field annotations at class definition time"
        );
        assert!(
            !lines_313.contains(&8),
            "parenthesized name annotation without value never emits bytecode"
        );
    }

    #[test]
    fn branch_headers_use_exact_token_colons_and_or_wildcards() {
        let source = "\
@dec
def choose(x):
    if (
        x > 0
    ):
        # body comment before statement
        return 1
    match x:
        case 0:
            return 0
        case -1 | _:
            return -1
";
        let module = parse_module(source).unwrap();
        let lines = LineIndex::from_source(source);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);
        // Suppose line 6 (comment inside body) matches an exclusion regex: the `if` header ends on
        // line 5, so line 6 must NOT exclude the `if` statement or its branch.
        let code = model.executable_code_with(
            &module,
            &lines,
            profile,
            &|s, e| s <= 6 && 6 <= e,
            &|_, _| false,
        );
        assert_eq!(code.branches.len(), 2);
        assert_eq!(code.branches[0].from_lines, (3, 5));
        // `case -1 | _:` is irrefutable, so `match` has only 2 targets (no fallthrough to -1).
        assert_eq!(code.branches[1].targets.len(), 2);
        // Exiting `choose` targets `-1` (line 1, `@dec`, matching CPython `co_firstlineno`).
        assert_eq!(
            code.branches[0].targets[1].expected_line(),
            8,
            "false branch of `if` jumps to `match` on line 8"
        );
        assert!(code.branches[0].matches_arc(&code.branches[0].targets[0], 5, 7));
        assert!(!code.branches[0].matches_arc(&code.branches[0].targets[0], 1, 7));
        assert!(code.branches[0].matches_arc(&code.branches[0].targets[1], 5, 8));
        assert!(!code.branches[0].matches_arc(&code.branches[0].targets[1], 4, 5));
    }

    #[test]
    fn collects_loops_try_with_pragmas_constants_and_partial_match_branches() {
        let source = "\
import typing
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import dead_mod

@typing.overload
def ov(x: int) -> int:
    \"\"\"overload doc\"\"\"
    pass

@typing.overload
def ov(x: str) -> str:
    return x

@wrap_call()
def plain_wrapped():
    return 1

@cls_dec
class Worker:
    pass

def run(xs, flag):
    if not 0:
        live = 1
    if 1.5:
        only_decl: int
    if flag > 0:
        a = 1
    elif False:
        dead_elif = 0
    elif flag == 0:
        b = 2
    else:
        c = 3
    while False:
        dead_loop = 1
    for nb_item in xs:  # nobr
        nb_step = nb_item
    while flag > 100:  # nobr
        flag -= 1
    match flag:  # nobr
        case 1:
            nb_m = 1
    if flag < -1:
        d = 4
    else:
        only_else_decl: int
    for item in xs:
        step = item
    else:
        for_done = 1
    while flag > 10:
        flag -= 1
    else:
        while_done = 1
    while flag > 5:
        flag -= 1
    with ctx():
        in_with = 1
    try:
        risky()
    except RuntimeError:
        handled = 1
    else:
        ok = 1
    finally:
        clean = 1
    match flag:
        case 42:
            hit = 42
        case 43:
            only_case_decl: int
        case 99:  # excl
            hit_excl = 99
    if flag == 99:  # excl
        skip_if = 1
    elif flag == 98:
        after_excl_if = 1
    if flag == 88:
        live_before_excl_elif = 1
    elif flag == 87:  # excl
        skip_elif = 1
    if flag == 78:  # excl
        skip_a = 1
    elif flag == 79:  # excl
        skip_b = 1
    else:
        only_decl_in_else: int
    if flag == 77:  # excl
        skip_if2 = 1
    else:
        after_excl_else = 1
    if flag == 66:  # excl
        skip_all = 1
    for empty_loop in xs:
        empty_decl: int

if __name__ == \"__main__\":
    run([1], 1)
";
        let module = parse_module(source).unwrap();
        let lines = LineIndex::from_source(source);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);

        let excl_lines: FxHashSet<u32> = source
            .lines()
            .enumerate()
            .filter_map(|(i, l)| l.contains("# excl").then_some((i + 1) as u32))
            .collect();
        let nobr_lines: FxHashSet<u32> = source
            .lines()
            .enumerate()
            .filter_map(|(i, l)| l.contains("# nobr").then_some((i + 1) as u32))
            .collect();
        let code = model.executable_code_with(
            &module,
            &lines,
            profile,
            &|s, e| (s..=e).any(|ln| excl_lines.contains(&ln)),
            &|s, e| (s..=e).any(|ln| nobr_lines.contains(&ln)),
        );
        assert!(!code.excluded_lines.is_empty());
        assert!(
            code.branches.iter().any(|b| b
                .targets
                .iter()
                .any(|t| matches!(t, BranchTarget::OutsideRange { .. }))),
            "partial match and loop exit produce OutsideRange targets"
        );

        let try_src = "\
def f(x):
    if x:
        y = 1
    try:
        a = 1
    except Exception:
        b = 2
    else:  # excl
        c = 3
    finally:  # excl
        d = 4
";
        let tm = parse_module(try_src).unwrap();
        let tl = LineIndex::from_source(try_src);
        let tmod = analyze_module(&tm, try_src, profile);
        let t_excl: FxHashSet<u32> = try_src
            .lines()
            .enumerate()
            .filter_map(|(i, l)| l.contains("# excl").then_some((i + 1) as u32))
            .collect();
        let tcode = tmod.executable_code_with(
            &tm,
            &tl,
            profile,
            &|s, e| (s..=e).any(|ln| t_excl.contains(&ln)),
            &|_, _| false,
        );
        assert!(!tcode.excluded_lines.is_empty());
    }
}
