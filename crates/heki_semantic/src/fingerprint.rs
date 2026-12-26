//! A hash of what a module does when it runs, whatever its layout, comments, and docstrings.

use crate::guards::if_clauses;
use crate::scope_names::{Names, ScopeNames};
use crate::{GuardKind, SemanticModel};
use heki_ast::raw_ast::comparable::{ComparableExpr, ComparablePattern, ComparableStmt};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, ExprContext, InterpolatedStringElement, Stmt};
use heki_ast::{ParsedModule, Ranged, TextRange};
use rustc_hash::FxHashSet;
use std::hash::{Hash, Hasher};

/// A hash of the module's syntax tree that is the same for two sources that differ only in what
/// has no effect when the module runs: comments, white space, line breaks, redundant parentheses,
/// the quotes of strings and how they are split into adjacent literals, `pass`, the docstrings of
/// modules, classes and functions, and the clauses `if TYPE_CHECKING:` keeps from running
/// ([`SemanticModel::dead_clauses`], under the premises told there). `module` was parsed from
/// `source`, and `model` was built from both.
///
/// Everything else counts, annotations included: Python evaluates them, at once or when they are
/// asked for (PEP 649), and libraries read them. So do type parameters and `type` statements (PEP
/// 695), the text a t-string keeps of its expressions (PEP 750), and `lazy` on an import (PEP 810).
///
/// Different hashes do not prove that two modules behave differently (`x = 1 + 1`, `x = 2`). Equal
/// hashes prove it neither for a program that looks at its own text: a docstring read through
/// `__doc__` (`argparse`, `click`, FastAPI, `doctest`) can change with the hash staying the same,
/// and so can line numbers in tracebacks and warnings, `inspect.getsource`, and comments that tools
/// read. The hash covers this module alone, not those it imports.
///
/// The value is the same on every platform and for every [`heki_env::RuntimeProfile`]. It can
/// change with a release of this crate, as the parser's tree does: store the version beside a hash.
pub fn semantic_fingerprint(
    module: &ParsedModule,
    source: &str,
    model: &SemanticModel,
) -> blake3::Hash {
    let mut fingerprint = Fingerprint {
        module,
        source,
        model,
        hash: Digest(blake3::Hasher::new()),
    };
    fingerprint.documented_body(module.suite());
    fingerprint.hash.0.finalize()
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

/// What comes next in the hashed bytes, so that no two trees write the same ones.
#[repr(u8)]
enum Tag {
    /// The end of a suite, or of the clauses of a statement.
    End,
    Statement,
    If,
    Match,
    Try,
    Clause,
    Else,
    Text,
    Locals,
}

struct Fingerprint<'m> {
    module: &'m ParsedModule,
    source: &'m str,
    model: &'m SemanticModel,
    hash: Digest,
}

impl Fingerprint<'_> {
    fn tag(&mut self, tag: Tag) {
        self.hash.write_u8(tag as u8);
    }

    /// The body of a module, a class, or a function, without its docstring.
    fn documented_body(&mut self, body: &[Stmt]) {
        let docstring = (body.first())
            .and_then(Stmt::as_expr_stmt)
            .is_some_and(|first| first.value.is_string_literal_expr());
        self.suite(&body[usize::from(docstring)..]);
    }

    fn suite(&mut self, body: &[Stmt]) {
        self.statements(body);
        self.tag(Tag::End);
    }

    fn statements(&mut self, body: &[Stmt]) {
        body.iter().for_each(|stmt| self.statement(stmt));
    }

    /// A statement with suites is hashed without them first, then suite by suite, for each to
    /// leave out what does not run. The headers are built field by field, so that a new field of
    /// the parser's tree has to be decided here.
    fn statement(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Pass(_) => {}
            Stmt::FunctionDef(def) => {
                self.leaf(&Stmt::FunctionDef(ast::StmtFunctionDef {
                    node_index: def.node_index.clone(),
                    range: def.range,
                    is_async: def.is_async,
                    decorator_list: def.decorator_list.clone(),
                    name: def.name.clone(),
                    type_params: def.type_params.clone(),
                    parameters: def.parameters.clone(),
                    returns: def.returns.clone(),
                    body: ast::Suite::default(),
                }));
                self.documented_body(&def.body);
                self.locals_of_dead_code(def);
            }
            Stmt::ClassDef(class) => {
                self.leaf(&Stmt::ClassDef(ast::StmtClassDef {
                    node_index: class.node_index.clone(),
                    range: class.range,
                    decorator_list: class.decorator_list.clone(),
                    name: class.name.clone(),
                    type_params: class.type_params.clone(),
                    arguments: class.arguments.clone(),
                    body: ast::Suite::default(),
                }));
                self.documented_body(&class.body);
            }
            Stmt::For(each) => {
                self.leaf(&Stmt::For(ast::StmtFor {
                    node_index: each.node_index.clone(),
                    range: each.range,
                    is_async: each.is_async,
                    target: each.target.clone(),
                    iter: each.iter.clone(),
                    body: ast::Suite::default(),
                    orelse: ast::Suite::default(),
                }));
                self.suite(&each.body);
                self.suite(&each.orelse);
            }
            Stmt::While(each) => {
                self.leaf(&Stmt::While(ast::StmtWhile {
                    node_index: each.node_index.clone(),
                    range: each.range,
                    test: each.test.clone(),
                    body: ast::Suite::default(),
                    orelse: ast::Suite::default(),
                }));
                self.suite(&each.body);
                self.suite(&each.orelse);
            }
            Stmt::With(with) => {
                self.leaf(&Stmt::With(ast::StmtWith {
                    node_index: with.node_index.clone(),
                    range: with.range,
                    is_async: with.is_async,
                    items: with.items.clone(),
                    body: ast::Suite::default(),
                }));
                self.suite(&with.body);
            }
            Stmt::If(branch) => self.if_statement(branch),
            Stmt::Match(choice) => {
                self.tag(Tag::Match);
                self.expression(&choice.subject);
                for case in &choice.cases {
                    self.tag(Tag::Clause);
                    ComparablePattern::from(&case.pattern).hash(&mut self.hash);
                    self.visit_pattern(&case.pattern);
                    self.optional(case.guard.as_deref());
                    self.suite(&case.body);
                }
                self.tag(Tag::End);
            }
            Stmt::Try(tried) => {
                self.tag(Tag::Try);
                tried.is_star.hash(&mut self.hash);
                self.suite(&tried.body);
                for ast::ExceptHandler::ExceptHandler(handler) in &tried.handlers {
                    self.tag(Tag::Clause);
                    self.optional(handler.type_.as_deref());
                    handler.name.as_deref().hash(&mut self.hash);
                    self.suite(&handler.body);
                }
                self.tag(Tag::End);
                self.suite(&tried.orelse);
                self.suite(&tried.finalbody);
            }
            _ => self.leaf(stmt),
        }
    }

    /// An `if` statement without the clauses `TYPE_CHECKING` keeps from running. Once they are
    /// gone, an `else` left alone always runs: its statements count as those around it.
    fn if_statement(&mut self, stmt: &ast::StmtIf) {
        let model = self.model;
        let mut tested = false;
        let live = if_clauses(stmt)
            .filter(|clause| !model.guards_body(GuardKind::TypeChecking, clause.body));
        for clause in live {
            if let Some(test) = clause.test {
                self.tag(if tested { Tag::Clause } else { Tag::If });
                self.expression(test);
                self.suite(clause.body);
                tested = true;
            } else if tested {
                self.tag(Tag::Else);
                self.suite(clause.body);
            } else {
                self.statements(clause.body);
            }
        }
        if tested {
            self.tag(Tag::End);
        }
    }

    /// A statement, or the header of one, all of which counts.
    fn leaf(&mut self, stmt: &Stmt) {
        self.tag(Tag::Statement);
        ComparableStmt::from(stmt).hash(&mut self.hash);
        self.visit_stmt(stmt);
    }

    fn expression(&mut self, expr: &Expr) {
        ComparableExpr::from(expr).hash(&mut self.hash);
        self.visit_expr(expr);
    }

    fn optional(&mut self, expr: Option<&Expr>) {
        expr.is_some().hash(&mut self.hash);
        expr.into_iter().for_each(|expr| self.expression(expr));
    }

    /// Python compiles the code of `function` that never runs all the same: a name bound only
    /// there is a local variable the running code finds unbound, one declared `global` there is the
    /// module's, and a `yield` there makes a generator. Counts what of this the running code meets.
    fn locals_of_dead_code(&mut self, function: &ast::StmtFunctionDef) {
        let ScopeNames { live, dead, .. } = ScopeNames::of_function(self.model, function);
        let declared = |names: &Names<'_>, name: &str| {
            names.globals.contains(&name) || names.nonlocals.contains(&name)
        };
        let mut locals: Vec<&str> = (dead.bound.iter())
            .map(|(name, _)| *name)
            .filter(|name| !live.binds(name) && !declared(&live, name) && !declared(&dead, name))
            .collect();
        let mut names: Vec<(&str, bool)> = Vec::new();
        if !locals.is_empty() {
            let mut reads = LiveReads {
                model: self.model,
                in_class: false,
                names: FxHashSet::default(),
            };
            reads.visit_body(&function.body);
            locals.retain(|name| reads.names.contains(name));
            names.extend(locals.into_iter().map(|name| (name, false)));
        }
        let outer = dead.globals.iter().chain(&dead.nonlocals).copied();
        names.extend(
            outer
                .filter(|name| live.binds(name))
                .map(|name| (name, true)),
        );
        names.sort_unstable();
        names.dedup();
        let generator = dead.yields && !live.yields;
        if generator || !names.is_empty() {
            self.tag(Tag::Locals);
            (generator, names).hash(&mut self.hash);
        }
    }

    fn text(&mut self, text: &str) {
        self.tag(Tag::Text);
        text.hash(&mut self.hash);
    }

    /// The parser reads each lone surrogate (`"\ud800"`) as the replacement character, so that only
    /// the source tells one from another.
    fn surrogates(&mut self, value: &str, range: TextRange) {
        if value.contains(char::REPLACEMENT_CHARACTER) {
            let source = self.source;
            self.text(source.get(range.to_std_range()).unwrap_or_default());
        }
    }
}

/// Counts what the parser's comparison of expressions leaves out although it runs differently.
impl<'a> Visitor<'a> for Fingerprint<'_> {
    fn visit_t_string(&mut self, t_string: &'a ast::TString) {
        for field in t_string.elements.interpolations() {
            // The text before a `=` is a part of the string already.
            if field.debug_text.is_none() {
                let text = self.module.interpolation_text(self.source, field);
                self.text(&text);
            }
        }
        visitor::walk_t_string(self, t_string);
    }

    fn visit_string_literal(&mut self, literal: &'a ast::StringLiteral) {
        self.surrogates(&literal.value, literal.range);
    }

    fn visit_interpolated_string_element(&mut self, element: &'a InterpolatedStringElement) {
        if let InterpolatedStringElement::Literal(literal) = element {
            self.surrogates(&literal.value, literal.range);
        }
        visitor::walk_interpolated_string_element(self, element);
    }
}

/// The names the running code of a function reads, that of the functions and classes in it
/// included.
struct LiveReads<'a, 'm> {
    model: &'m SemanticModel,
    /// Whether the statement being visited is in a class body, whose annotations are evaluated;
    /// those of a function's variables never are.
    in_class: bool,
    names: FxHashSet<&'a str>,
}

impl<'a> Visitor<'a> for LiveReads<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.model.in_type_checking(stmt.start().to_u32()) {
            return;
        }
        let around = self.in_class;
        match stmt {
            Stmt::AnnAssign(assign) if !self.in_class => {
                self.visit_expr(&assign.target);
                assign.value.iter().for_each(|value| self.visit_expr(value));
                return;
            }
            Stmt::ClassDef(_) => self.in_class = true,
            Stmt::FunctionDef(_) => self.in_class = false,
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
        self.in_class = around;
    }

    fn visit_annotation(&mut self, annotation: &'a Expr) {
        if !self.model.has_future_annotations {
            self.visit_expr(annotation);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Name(name) = expr
            && name.ctx == ExprContext::Load
        {
            self.names.insert(&name.id);
        }
        visitor::walk_expr(self, expr);
    }
}
