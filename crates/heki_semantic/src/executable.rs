//! The statements of a module that CPython compiles to code of their own, and the lines its
//! branches lead to: what a line coverage and a branch coverage count.

use crate::{GuardKind, SemanticModel};
use heki_ast::raw_ast::{self as ast, BoolOp, ExceptHandler, Expr, Number, Pattern, Stmt, UnaryOp};
use heki_ast::{LineIndex, ParsedModule, Ranged, Span, TextRange};
use heki_env::RuntimeProfile;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

/// A statement, or a header of one, that Python runs as a line. Lines count from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableStmt {
    /// The line it is reported on: its first one. Each decorator of a function or a class is a
    /// statement of its own, and the definition stands on the line of its `def` or `class`.
    pub line: u32,
    /// The first and the last line whose execution is that of the statement: all of a simple
    /// statement, the header of a compound one.
    pub hit_lines: (u32, u32),
}

/// Where one way out of a [`BranchPoint`] leads. A suite on the line of its header is no place of
/// its own: the way into it leads to where the run goes on after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchTarget {
    /// Into the clause on these lines, first to `expected_line`.
    InRange {
        start_line: u32,
        end_line: u32,
        expected_line: i32,
    },
    /// Past the lines `excl_start..=excl_end`, first to `expected_line`: a line, or where the
    /// function, the class or the module ends there the negated `co_firstlineno` of its code.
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

    fn into(first: u32, last: u32) -> Self {
        Self::InRange {
            start_line: first,
            end_line: last,
            expected_line: first as i32,
        }
    }

    /// Past the lines of `range`, to the line `to`.
    fn past(range: (u32, u32), to: i32) -> Self {
        Self::OutsideRange {
            excl_start: range.0,
            excl_end: range.1,
            expected_line: to,
        }
    }

    /// Out of the code that starts on the line `first`.
    fn end_of_code(first: u32) -> Self {
        Self::past((1, u32::MAX), -(first as i32))
    }

    fn holds(&self, to: i32) -> bool {
        match *self {
            Self::InRange {
                start_line,
                end_line,
                ..
            } => is_among(to, (start_line, end_line)),
            Self::OutsideRange {
                excl_start,
                excl_end,
                ..
            } => !is_among(to, (excl_start, excl_end)),
        }
    }
}

fn is_among(line: i32, (first, last): (u32, u32)) -> bool {
    u32::try_from(line).is_ok_and(|line| (first..=last).contains(&line))
}

/// An `if`, an `elif`, a `for`, a `while` or a `match` with the ways out of it, two or more. One
/// whose ways the lines of a run do not tell apart is not listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchPoint {
    pub decision_line: u32,
    /// The first and the last line of each header it may leave from: its own, and for a `match`
    /// those of its cases.
    pub from_lines: Vec<(u32, u32)>,
    /// A step that several of them hold is the way of the first one.
    pub targets: Vec<BranchTarget>,
}

impl BranchPoint {
    /// Whether the step of a run from the line `from` to `to`, negative for the end of the code, is
    /// the way out `target`.
    pub fn matches_arc(&self, target: &BranchTarget, from: u32, to: i32) -> bool {
        let is_header = |line: i32| self.from_lines.iter().any(|lines| is_among(line, *lines));
        is_header(from as i32)
            && !is_header(to)
            && self.targets.iter().find(|way| way.holds(to)) == Some(target)
    }
}

/// What of a module runs line by line ([`SemanticModel::executable_code`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutableCode {
    /// In the order of the source.
    pub statements: Vec<ExecutableStmt>,
    /// The lines of the statements that are left out: those a caller leaves out, and those under
    /// `if TYPE_CHECKING:` with their header.
    pub excluded_lines: Vec<u32>,
    pub branches: Vec<BranchPoint>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    Module,
    Class,
    Function,
}

/// Where a suite stands.
#[derive(Clone, Copy)]
struct Place {
    body: BodyKind,
    /// Under an `if`, a loop, a `with`, a `try` or a `match` of `body`.
    is_nested: bool,
    is_excluded: bool,
    /// The line that runs after the suite, negative for the end of the code.
    after: i32,
    jumps: Jumps,
}

/// Where the statements lead that leave the suites around them.
#[derive(Clone, Copy)]
struct Jumps {
    by_return: BranchTarget,
    by_raise: BranchTarget,
    by_break: BranchTarget,
    by_continue: BranchTarget,
}

impl Jumps {
    fn all(to: BranchTarget) -> Self {
        Self {
            by_return: to,
            by_raise: to,
            by_break: to,
            by_continue: to,
        }
    }
}

impl Place {
    fn below(self, is_excluded: bool, after: i32) -> Self {
        Self {
            is_nested: true,
            is_excluded,
            after,
            ..self
        }
    }
}

/// How a run leaves a suite, as far as its statements tell.
#[derive(Clone, Copy)]
struct Leaves {
    /// It may go on after the suite.
    completes: bool,
    /// It may `break` the loop around the suite.
    breaks: bool,
}

impl Leaves {
    const COMPLETES: Self = Self {
        completes: true,
        breaks: false,
    };
    const NOT: Self = Self {
        completes: false,
        breaks: false,
    };

    /// By this suite or by `other`.
    fn or(self, other: Self) -> Self {
        Self {
            completes: self.completes || other.completes,
            breaks: self.breaks || other.breaks,
        }
    }
}

impl SemanticModel {
    /// The statements and branches of `module`, the module the model was built from, that CPython
    /// 3.11 to 3.15 compiles to code for `profile`, the version among them. `lines` is the index of
    /// its source. Computed by a walk over the statements.
    ///
    /// Not listed is what has no instructions: `global` and `nonlocal`, an annotation without a
    /// value that the version leaves for later or drops, and code the compiler sees that no run
    /// reaches (after a `return` or an `assert False`, under `if False:`, beside `if True:`, after a
    /// `while True:` without a `break`). Asserts count, as they do without `python -O`.
    ///
    /// Not listed either, though Python has code for it: docstrings, and the body of a
    /// `typing.overload` signature that is `...` or `pass`, which nothing calls. An annotation that
    /// is evaluated when it is asked for (PEP 649) runs on lines of its own then. What `if
    /// TYPE_CHECKING:` keeps from running is among [`ExecutableCode::excluded_lines`], under the
    /// premises of [`Self::dead_clauses`]. `else:` and `finally:` are no statements.
    ///
    /// Listed though Python has no code for it: what a constant guard keeps from running, the body
    /// of `case x if False:` and the cases after `case x if True:`. A name that some import of the
    /// module binds to `typing.overload` counts as that everywhere.
    pub fn executable_code(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        profile: RuntimeProfile,
    ) -> ExecutableCode {
        self.executable_code_with(module, lines, profile, &|_, _| false, &|_, _| false)
    }

    /// [`Self::executable_code`] without what the caller leaves out. Both functions are asked for
    /// the first and the last line of a statement or of the header of a clause. `is_excluded` leaves
    /// it out with all below the header (`# pragma: no cover`), and `is_no_branch` leaves out the
    /// [`BranchPoint`] of the header (`# pragma: no branch`).
    pub fn executable_code_with(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        profile: RuntimeProfile,
        is_excluded: &dyn Fn(u32, u32) -> bool,
        is_no_branch: &dyn Fn(u32, u32) -> bool,
    ) -> ExecutableCode {
        let type_checking = (self.dead_clauses(module).into_iter())
            .filter(|clause| clause.kind == GuardKind::TypeChecking)
            .map(|clause| clause.span);
        let mut collector = Collector {
            module,
            lines,
            defers_class_annotations: profile.pep649_deferred_annotations
                && !self.has_future_annotations,
            type_checking: type_checking.collect(),
            overload: Overload::of(self),
            is_excluded,
            is_no_branch,
            out: ExecutableCode::default(),
        };
        let place = Place {
            body: BodyKind::Module,
            is_nested: false,
            is_excluded: false,
            after: -1,
            jumps: Jumps::all(BranchTarget::end_of_code(1)),
        };
        collector.collect_body(module.suite(), place);
        collector.out
    }
}

/// The names of `typing.overload` in a module.
pub(crate) struct Overload<'m> {
    functions: FxHashSet<&'m str>,
    modules: FxHashSet<&'m str>,
}

impl<'m> Overload<'m> {
    pub(crate) fn of(model: &'m SemanticModel) -> Self {
        let typing = |name: &str| ["typing", "typing_extensions"].contains(&name);
        let bound = |takes: &dyn Fn(&crate::ModuleImport) -> bool| {
            (model.imports.iter().filter(|import| takes(import)))
                .map(|import| import.bound_name.as_str())
                .collect()
        };
        Self {
            functions: bound(&|import| {
                import.imported_name == "overload" && import.module.as_deref().is_some_and(typing)
            }),
            modules: bound(&|import| !import.is_from && typing(&import.imported_name)),
        }
    }

    /// Whether `def` is a signature whose body never runs.
    fn holds(&self, def: &ast::StmtFunctionDef) -> bool {
        self.decorates(def)
            && past_docstring(&def.body).iter().all(|stmt| match stmt {
                Stmt::Pass(_) => true,
                Stmt::Expr(e) => e.value.is_ellipsis_literal_expr(),
                _ => false,
            })
    }

    pub(crate) fn decorates(&self, def: &ast::StmtFunctionDef) -> bool {
        let is_overload = |decorator: &ast::Decorator| match &decorator.expression {
            Expr::Name(name) => self.functions.contains(name.id.as_str()),
            Expr::Attribute(member) => {
                member.attr.as_str() == "overload"
                    && matches!(&*member.value, Expr::Name(n) if self.modules.contains(n.id.as_str()))
            }
            _ => false,
        };
        def.decorator_list.iter().any(is_overload)
    }
}

/// The statements of the body of a module, a class or a function after its docstring.
fn past_docstring(body: &[Stmt]) -> &[Stmt] {
    match body {
        [Stmt::Expr(first), rest @ ..] if first.value.is_string_literal_expr() => rest,
        _ => body,
    }
}

/// What a test is whatever runs, as far as the compiler sees it: the truth of a literal, and of
/// `not`, `and` and `or` over such.
fn constant_truth(test: &Expr) -> Option<bool> {
    match test {
        Expr::BooleanLiteral(b) => Some(b.value),
        Expr::NoneLiteral(_) => Some(false),
        Expr::EllipsisLiteral(_) => Some(true),
        Expr::NumberLiteral(number) => Some(match &number.value {
            Number::Int(i) => i.as_u64() != Some(0),
            Number::Float(f) => *f != 0.0,
            Number::Complex { real, imag } => *real != 0.0 || *imag != 0.0,
        }),
        Expr::StringLiteral(s) => Some(!s.value.is_empty()),
        Expr::BytesLiteral(b) => Some(!b.value.is_empty()),
        Expr::Name(name) => (name.id.as_str() == "__debug__").then_some(true),
        Expr::UnaryOp(not) if not.op == UnaryOp::Not => {
            constant_truth(&not.operand).map(|value| !value)
        }
        Expr::BoolOp(all) => {
            // The value one operand is enough for: `x and 0` is false, `x or 1` is true.
            let decides = all.op == BoolOp::Or;
            let mut values = all.values.iter().map(constant_truth);
            let mut unknown = false;
            let decided = values.any(|value| {
                unknown |= value.is_none();
                value == Some(decides)
            });
            match decided {
                true => Some(decides),
                false => (!unknown).then_some(!decides),
            }
        }
        _ => None,
    }
}

fn is_irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::MatchAs(p) => p.pattern.as_deref().is_none_or(is_irrefutable),
        Pattern::MatchOr(p) => p.patterns.iter().any(is_irrefutable),
        _ => false,
    }
}

struct Collector<'a> {
    module: &'a ParsedModule,
    lines: &'a LineIndex,
    /// A class body leaves the annotations of its fields for later (PEP 649).
    defers_class_annotations: bool,
    /// The clauses `TYPE_CHECKING` keeps from running, with their headers, by position.
    type_checking: Vec<Span>,
    overload: Overload<'a>,
    is_excluded: &'a dyn Fn(u32, u32) -> bool,
    is_no_branch: &'a dyn Fn(u32, u32) -> bool,
    out: ExecutableCode,
}

impl Collector<'_> {
    /// The line of the last character of `range`.
    fn end_line(&self, range: TextRange) -> u32 {
        let last = range.end().to_u32().saturating_sub(1);
        self.lines.line(last.max(range.start().to_u32()))
    }

    /// The lines of a simple statement.
    fn stmt_lines(&self, stmt: &Stmt) -> (u32, u32) {
        let start = self.lines.line(stmt.start().to_u32());
        (start, self.end_line(stmt.range()))
    }

    /// The lines of the header of a compound statement or of a clause.
    fn header_lines<'n>(&self, clause: impl Into<ast::AnyNodeRef<'n>>) -> (u32, u32) {
        let clause = clause.into();
        let start = self.lines.line(clause.start().to_u32());
        let header = self.module.clause_header_lines(clause, self.lines);
        header.unwrap_or((start, start))
    }

    fn is_excluded(&self, at: impl Ranged, (first, last): (u32, u32)) -> bool {
        let at = at.start().to_u32();
        let i = self.type_checking.partition_point(|dead| dead.end <= at);
        let dead = self.type_checking.get(i);
        dead.is_some_and(|dead| dead.start <= at) || (self.is_excluded)(first, last)
    }

    /// Whether the `else` or `finally` header at `lines` leaves out its suite.
    fn is_header_excluded(&self, lines: Option<(u32, u32)>) -> bool {
        lines.is_some_and(|(first, last)| (self.is_excluded)(first, last))
    }

    fn record(&mut self, hit_lines: (u32, u32), is_excluded: bool) {
        let (line, _) = hit_lines;
        if is_excluded {
            self.out.excluded_lines.push(line);
        } else {
            self.out.statements.push(ExecutableStmt { line, hit_lines });
        }
    }

    /// Whether `stmt` has no instructions.
    fn is_silent(&self, stmt: &Stmt, place: Place) -> bool {
        match stmt {
            Stmt::Global(_) | Stmt::Nonlocal(_) => true,
            // `x.y: T` and `x[y]: T` evaluate `x`.
            Stmt::AnnAssign(field) if field.value.is_none() && field.target.is_name_expr() => {
                match place.body {
                    BodyKind::Function => true,
                    BodyKind::Class if field.simple => {
                        self.defers_class_annotations && !place.is_nested
                    }
                    BodyKind::Module if field.simple => false,
                    _ => true,
                }
            }
            _ => false,
        }
    }

    /// The first and the last line of what runs of a suite.
    fn suite_lines(&self, suite: &[Stmt], place: Place) -> Option<(u32, u32)> {
        let mut runs = suite.iter().filter(|stmt| !self.is_silent(stmt, place));
        let first = runs.next()?;
        let last = runs.next_back().unwrap_or(first);
        Some((
            self.lines.line(first.start().to_u32()),
            self.end_line(last.range()),
        ))
    }

    /// Record the decorators and the keyword line of the definition `stmt`, and tell the place of
    /// its body.
    fn define(&mut self, stmt: &Stmt, decorators: &[ast::Decorator], place: Place) -> Place {
        let (first, last) = self.header_lines(stmt);
        let is_excluded = place.is_excluded || self.is_excluded(stmt, (first, last));
        for decorator in decorators {
            let lines = (
                self.lines.line(decorator.start().to_u32()),
                self.end_line(decorator.range()),
            );
            let is_excluded = is_excluded || self.is_excluded(decorator, lines);
            self.record(lines, is_excluded);
        }
        let keyword = self.module.definition_keyword_line(stmt, self.lines);
        self.record((keyword.unwrap_or(first), last), is_excluded);
        Place {
            body: match stmt {
                Stmt::ClassDef(_) => BodyKind::Class,
                _ => BodyKind::Function,
            },
            is_nested: false,
            is_excluded,
            after: -(first as i32),
            jumps: Jumps::all(BranchTarget::end_of_code(first)),
        }
    }

    /// The line on which a run enters `stmt`, `None` when nothing of it is counted.
    fn entry(&self, stmt: &Stmt, place: Place) -> Option<i32> {
        if self.is_silent(stmt, place) {
            return None;
        }
        let lines = match stmt {
            Stmt::FunctionDef(_)
            | Stmt::ClassDef(_)
            | Stmt::If(_)
            | Stmt::For(_)
            | Stmt::While(_)
            | Stmt::With(_)
            | Stmt::Try(_)
            | Stmt::Match(_) => self.header_lines(stmt),
            _ => self.stmt_lines(stmt),
        };
        if !self.is_excluded(stmt, lines) {
            return Some(lines.0 as i32);
        }
        // The clauses after an excluded one count.
        let clauses = &stmt.as_if_stmt()?.elif_else_clauses;
        clauses.iter().find_map(|clause| {
            let header = self.header_lines(clause);
            if self.is_excluded(clause, header) {
                return None;
            }
            match clause.test {
                Some(_) => Some(header.0 as i32),
                None => (self.suite_lines(&clause.body, place)).map(|(first, _)| first as i32),
            }
        })
    }

    /// The line on which a run enters `suite`, that after the place when nothing of it is counted.
    fn first_entry(&self, suite: &[Stmt], place: Place) -> i32 {
        (suite.iter().find_map(|stmt| self.entry(stmt, place))).unwrap_or(place.after)
    }

    /// For each statement of `suite`, the line on which a run goes on after it.
    fn next_entries(&self, suite: &[Stmt], place: Place) -> Vec<i32> {
        let is_branching = |stmt: &Stmt| {
            stmt.is_if_stmt()
                || stmt.is_for_stmt()
                || stmt.is_while_stmt()
                || stmt.is_with_stmt()
                || stmt.is_try_stmt()
                || stmt.is_match_stmt()
        };
        if !suite.iter().any(is_branching) {
            return vec![place.after; suite.len()];
        }
        let mut after = place.after;
        let mut next: Vec<i32> = (suite.iter().rev())
            .map(|stmt| {
                let entry = self.entry(stmt, place).unwrap_or(after);
                std::mem::replace(&mut after, entry)
            })
            .collect();
        next.reverse();
        next
    }

    /// The way of a run for which the test before `clauses` fails, `Some(None)` when that is past
    /// all of them. `None` when it leads to nothing that counts.
    fn other_way(
        &self,
        clauses: &[ast::ElifElseClause],
        place: Place,
    ) -> Option<Option<BranchTarget>> {
        // An `elif` that is left out has its test run all the same.
        let mut tested = None;
        for clause in clauses {
            let header = self.header_lines(clause);
            let is_excluded = self.is_excluded(clause, header);
            if clause.test.is_some() {
                tested = tested.or(Some(header));
            }
            if !is_excluded {
                let into = tested.or_else(|| self.suite_lines(&clause.body, place));
                return Some(into.map(|(first, last)| BranchTarget::into(first, last)));
            }
            clause.test.as_ref()?;
        }
        Some(tested.map(|(first, last)| BranchTarget::into(first, last)))
    }

    /// The way into `suite`, whose header is on the lines `header` and belongs to the statement that
    /// ends on `end`. `None` when no line of a run tells that it was taken.
    fn way_into(
        &self,
        suite: &[Stmt],
        header: (u32, u32),
        end: u32,
        place: Place,
    ) -> Option<BranchTarget> {
        let (first, last) = self.suite_lines(suite, place)?;
        if first > header.1 {
            return Some(BranchTarget::into(first, last));
        }
        let jump = suite.iter().find_map(|stmt| match stmt {
            Stmt::Return(_) => Some(place.jumps.by_return),
            Stmt::Raise(_) => Some(place.jumps.by_raise),
            Stmt::Break(_) => Some(place.jumps.by_break),
            Stmt::Continue(_) => Some(place.jumps.by_continue),
            _ => None,
        });
        (last == header.1)
            .then(|| jump.unwrap_or_else(|| BranchTarget::past((header.0, end), place.after)))
    }

    /// Add the branch of the header at `from_lines` with the ways `into` its suite and `other`,
    /// which is past `suite` when it is `None`.
    fn branch(
        &mut self,
        from_lines: (u32, u32),
        suite: &[Stmt],
        into: Option<BranchTarget>,
        other: Option<BranchTarget>,
        place: Place,
    ) {
        let (Some(lines), Some(into)) = (self.suite_lines(suite, place), into) else {
            return;
        };
        let other = other.unwrap_or_else(|| BranchTarget::past(lines, place.after));
        if !into.holds(other.expected_line()) {
            self.out.branches.push(BranchPoint {
                decision_line: from_lines.0,
                from_lines: vec![from_lines],
                targets: vec![into, other],
            });
        }
    }

    /// Collect the body of a module, a class or a function.
    fn collect_body(&mut self, body: &[Stmt], place: Place) {
        self.collect(past_docstring(body), place);
    }

    /// Collect the statements of `suite` that a run may reach.
    fn collect(&mut self, suite: &[Stmt], place: Place) -> Leaves {
        let next = self.next_entries(suite, place);
        let mut leaves = Leaves::COMPLETES;
        for (stmt, after) in suite.iter().zip(next) {
            if self.is_silent(stmt, place) {
                continue;
            }
            let of_stmt = self.collect_stmt(stmt, Place { after, ..place });
            leaves.breaks |= of_stmt.breaks;
            leaves.completes = of_stmt.completes;
            if !leaves.completes {
                break;
            }
        }
        leaves
    }

    fn collect_stmt(&mut self, stmt: &Stmt, place: Place) -> Leaves {
        match stmt {
            Stmt::FunctionDef(def) => {
                let body = self.define(stmt, &def.decorator_list, place);
                if !self.overload.holds(def) {
                    self.collect_body(&def.body, body);
                }
                Leaves::COMPLETES
            }
            Stmt::ClassDef(class) => {
                let body = self.define(stmt, &class.decorator_list, place);
                self.collect_body(&class.body, body);
                Leaves::COMPLETES
            }
            Stmt::If(branch) => self.collect_if(branch, place),
            Stmt::For(each) => self.collect_loop(stmt, None, &each.body, &each.orelse, place),
            Stmt::While(each) => self.collect_loop(
                stmt,
                constant_truth(&each.test),
                &each.body,
                &each.orelse,
                place,
            ),
            Stmt::Try(attempt) => self.collect_try(stmt, attempt, place),
            Stmt::Match(cases) => self.collect_match(stmt, cases, place),
            Stmt::With(with) => {
                let header = self.header_lines(stmt);
                let is_excluded = place.is_excluded || self.is_excluded(stmt, header);
                self.record(header, is_excluded);
                // `__exit__` runs on the line of the last item.
                let last = with.items.last();
                let exit = last.map_or(header.0, |item| self.lines.line(item.start().to_u32()));
                let to_exit = BranchTarget::InRange {
                    start_line: header.0,
                    end_line: header.1,
                    expected_line: exit as i32,
                };
                let below = Place {
                    jumps: Jumps::all(to_exit),
                    ..place.below(is_excluded, exit as i32)
                };
                let body = self.collect(&with.body, below);
                // The context manager may swallow an exception of the body.
                body.or(Leaves::COMPLETES)
            }
            _ => {
                let lines = self.stmt_lines(stmt);
                let is_excluded = place.is_excluded || self.is_excluded(stmt, lines);
                self.record(lines, is_excluded);
                match stmt {
                    Stmt::Return(_) | Stmt::Raise(_) | Stmt::Continue(_) => Leaves::NOT,
                    Stmt::Assert(assert) if constant_truth(&assert.test) == Some(false) => {
                        Leaves::NOT
                    }
                    Stmt::Break(_) => Leaves {
                        breaks: true,
                        ..Leaves::NOT
                    },
                    _ => Leaves::COMPLETES,
                }
            }
        }
    }

    fn collect_if(&mut self, branch: &ast::StmtIf, place: Place) -> Leaves {
        let mut leaves = Leaves::NOT;
        let end = self.end_line(branch.range());
        let first = (
            ast::AnyNodeRef::from(branch),
            Some(&*branch.test),
            &branch.body,
        );
        let clauses = (branch.elif_else_clauses.iter())
            .map(|clause| (clause.into(), clause.test.as_ref(), &clause.body));
        for (i, (node, test, body)) in std::iter::once(first).chain(clauses).enumerate() {
            let header = self.header_lines(node);
            let is_excluded = place.is_excluded || self.is_excluded(node, header);
            let below = place.below(is_excluded, place.after);
            let value = test.map_or(Some(true), constant_truth);
            if test.is_some() {
                self.record(header, is_excluded);
            }
            if value.is_none() && !is_excluded && !(self.is_no_branch)(header.0, header.1) {
                // Without the way into a clause that is left out, one is left.
                if let Some(other) = self.other_way(&branch.elif_else_clauses[i..], below) {
                    let into = self.way_into(body, header, end, below);
                    self.branch(header, body, into, other, below);
                }
            }
            if value != Some(false) {
                leaves = leaves.or(self.collect(body, below));
            }
            if value == Some(true) {
                return leaves;
            }
        }
        leaves.or(Leaves::COMPLETES)
    }

    /// `test` is what the condition of the loop always is.
    fn collect_loop(
        &mut self,
        stmt: &Stmt,
        test: Option<bool>,
        body: &[Stmt],
        orelse: &[Stmt],
        place: Place,
    ) -> Leaves {
        let header = self.header_lines(stmt);
        let is_excluded = place.is_excluded || self.is_excluded(stmt, header);
        self.record(header, is_excluded);
        let is_else_excluded =
            is_excluded || self.is_header_excluded(self.module.else_header_lines(stmt, self.lines));
        let after = place.below(is_else_excluded, place.after);
        if test.is_none() && !is_excluded && !(self.is_no_branch)(header.0, header.1) {
            let lines = (self.suite_lines(orelse, place)).filter(|_| !is_else_excluded);
            let other = lines.map(|(first, last)| BranchTarget::into(first, last));
            // A body on the line of the header goes back to it.
            let into = (self.suite_lines(body, place)).filter(|(first, _)| *first > header.1);
            let into = into.map(|(first, last)| BranchTarget::into(first, last));
            self.branch(header, body, into, other, after);
        }
        let mut leaves = Leaves::NOT;
        if test != Some(false) {
            let below = Place {
                jumps: Jumps {
                    by_break: BranchTarget::past(self.stmt_lines(stmt), place.after),
                    by_continue: BranchTarget::into(header.0, header.1),
                    ..place.jumps
                },
                ..place.below(is_excluded, header.0 as i32)
            };
            let body = self.collect(body, below);
            leaves.completes = body.breaks;
        }
        if test != Some(true) {
            leaves = leaves.or(self.collect(orelse, after));
        }
        leaves
    }

    fn collect_try(&mut self, stmt: &Stmt, attempt: &ast::StmtTry, place: Place) -> Leaves {
        let header = self.header_lines(stmt);
        let is_excluded = place.is_excluded || self.is_excluded(stmt, header);
        self.record(header, is_excluded);
        let is_left_out = |lines| is_excluded || self.is_header_excluded(lines);
        let is_else_excluded = is_left_out(self.module.else_header_lines(stmt, self.lines));
        let is_final_excluded = is_left_out(self.module.finally_header_lines(stmt, self.lines));
        let last = place.below(is_final_excluded, place.after);
        let to_last = match is_final_excluded {
            true => place.after,
            false => self.first_entry(&attempt.finalbody, last),
        };
        // Every way out leads through `finally`.
        let through_last = self.suite_lines(&attempt.finalbody, last);
        let jumps = through_last.map_or(place.jumps, |(first, last)| {
            Jumps::all(BranchTarget::into(first, last))
        });
        let orelse = Place {
            jumps,
            ..place.below(is_else_excluded, to_last)
        };
        let to_else = match is_else_excluded {
            true => to_last,
            false => self.first_entry(&attempt.orelse, orelse),
        };
        let first_handler = attempt
            .handlers
            .first()
            .map(|first| self.header_lines(first));
        let by_raise = first_handler.map_or(jumps.by_raise, |(first, last)| {
            BranchTarget::into(first, last)
        });
        let body = Place {
            jumps: Jumps { by_raise, ..jumps },
            ..place.below(is_excluded, to_else)
        };
        let mut leaves = self.collect(&attempt.body, body);
        let mut handled = Leaves::NOT;
        for handler in &attempt.handlers {
            let header = self.header_lines(handler);
            let is_excluded = is_excluded || self.is_excluded(handler, header);
            self.record(header, is_excluded);
            let ExceptHandler::ExceptHandler(handler) = handler;
            let body = Place {
                jumps,
                ..place.below(is_excluded, to_last)
            };
            handled = handled.or(self.collect(&handler.body, body));
        }
        if leaves.completes {
            let after = self.collect(&attempt.orelse, orelse);
            leaves.completes = after.completes;
            leaves.breaks |= after.breaks;
        }
        let ended = self.collect(&attempt.finalbody, last);
        leaves = leaves.or(handled);
        Leaves {
            completes: leaves.completes && ended.completes,
            breaks: leaves.breaks && ended.completes || ended.breaks,
        }
    }

    fn collect_match(&mut self, stmt: &Stmt, cases: &ast::StmtMatch, place: Place) -> Leaves {
        let header = self.header_lines(stmt);
        let is_excluded = place.is_excluded || self.is_excluded(stmt, header);
        self.record(header, is_excluded);
        let mut from_lines = vec![header];
        let mut targets = Vec::new();
        let mut leaves = Leaves::NOT;
        let mut takes_all = false;
        // Each body that counts has lines of its own.
        let mut is_told = true;
        for case in &cases.cases {
            let header = self.header_lines(case);
            let is_excluded = is_excluded || self.is_excluded(case, header);
            self.record(header, is_excluded);
            from_lines.push(header);
            takes_all |= case.guard.is_none() && is_irrefutable(&case.pattern);
            let below = place.below(is_excluded, place.after);
            if !is_excluded {
                let lines = self.suite_lines(&case.body, below);
                let lines = lines.filter(|(first, _)| *first > header.1);
                is_told &= lines.is_some();
                targets.extend(lines.map(|(first, last)| BranchTarget::into(first, last)));
            }
            leaves = leaves.or(self.collect(&case.body, below));
        }
        if !takes_all {
            targets.push(BranchTarget::past(self.stmt_lines(stmt), place.after));
        }
        let is_counted = is_told && !is_excluded && !(self.is_no_branch)(header.0, header.1);
        if is_counted && targets.len() >= 2 {
            self.out.branches.push(BranchPoint {
                decision_line: header.0,
                from_lines,
                targets,
            });
        }
        match takes_all {
            true => leaves,
            false => leaves.or(Leaves::COMPLETES),
        }
    }
}

#[cfg(test)]
mod tests;
