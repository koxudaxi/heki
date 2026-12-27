//! What the walks over one module share: expressions without recursion, and the scope of a `def`.

use crate::{ScopeId, ScopeKind, SemanticModel};
use heki_ast::Ranged;
use heki_ast::raw_ast::statement_visitor::{StatementVisitor, walk_stmt};
use heki_ast::raw_ast::visitor::Visitor;
use heki_ast::raw_ast::{Expr, Stmt};

/// Expressions still to be looked at, each with where it stands. `walk_expr` with this visitor
/// adds the expressions directly below one instead of descending into them, so that a long chain
/// of operators or calls takes no stack.
pub(crate) struct Below<'a, At> {
    left: Vec<(&'a Expr, At)>,
    /// Where the expressions the visitor adds stand.
    pub(crate) at: At,
}

impl<'a, At: Copy> Below<'a, At> {
    pub(crate) fn new(expr: &'a Expr, at: At) -> Self {
        Self {
            left: vec![(expr, at)],
            at,
        }
    }

    pub(crate) fn add(&mut self, expr: &'a Expr, at: At) {
        self.left.push((expr, at));
    }

    pub(crate) fn next(&mut self) -> Option<(&'a Expr, At)> {
        self.left.pop()
    }
}

impl<'a, At: Copy> Visitor<'a> for Below<'a, At> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        self.add(expr, self.at);
    }
}

/// The scopes of the function bodies of a module, by the start of the `def` statement.
#[derive(Default)]
pub(crate) struct FunctionBodies(Vec<(u32, ScopeId)>);

impl FunctionBodies {
    pub(crate) fn of(model: &SemanticModel, suite: &[Stmt]) -> Self {
        // The scopes of the bodies are numbered as their statements follow one another; a lambda
        // has a name no `def` can have.
        let bodies = (model.scopes.iter())
            .filter(|scope| scope.kind == ScopeKind::Function && scope.name != "<lambda>")
            .map(|scope| scope.id);
        let mut starts = DefinitionStarts(Vec::new());
        starts.visit_body(suite);
        Self(starts.0.into_iter().zip(bodies).collect())
    }

    /// The scope of the body of the function whose statement starts at `start`.
    pub(crate) fn at(&self, start: u32) -> Option<ScopeId> {
        let i = (self.0.binary_search_by_key(&start, |(start, _)| *start)).ok()?;
        Some(self.0.get(i)?.1)
    }
}

struct DefinitionStarts(Vec<u32>);

impl<'a> StatementVisitor<'a> for DefinitionStarts {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if stmt.is_function_def_stmt() {
            self.0.push(stmt.start().to_u32());
        }
        walk_stmt(self, stmt);
    }
}
