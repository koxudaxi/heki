//! What the statements of one scope do to its names: every binding, where [`crate::Scope`] keeps
//! the first one of a name.

use crate::SemanticModel;
use heki_ast::Ranged;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, ExprContext, Pattern, Stmt};

/// The names some of the statements of a scope bind and declare.
#[derive(Debug, Default)]
pub(crate) struct Names<'a> {
    /// Each binding with the dotted name an absolute import gives it (`importlib.resources` for
    /// `from importlib import resources as r`), `None` for one of any other kind.
    pub bound: Vec<(&'a str, Option<String>)>,
    /// The names declared `global`.
    pub globals: Vec<&'a str>,
    /// The names declared `nonlocal`.
    pub nonlocals: Vec<&'a str>,
    /// Whether they hold a `yield` of the scope itself, which makes a function a generator.
    pub yields: bool,
}

impl Names<'_> {
    pub fn binds(&self, name: &str) -> bool {
        self.bound.iter().any(|(bound, _)| *bound == name)
    }
}

/// The names of one scope, by whether the code runs ([`SemanticModel::in_type_checking`]). Code
/// that never runs binds nothing, but Python decides by it too which names are locals.
pub(crate) struct ScopeNames<'a, 'm> {
    model: &'m SemanticModel,
    /// Whether the statement being visited never runs.
    unreached: bool,
    pub live: Names<'a>,
    pub dead: Names<'a>,
}

impl<'a, 'm> ScopeNames<'a, 'm> {
    pub fn new(model: &'m SemanticModel) -> Self {
        Self {
            model,
            unreached: false,
            live: Names::default(),
            dead: Names::default(),
        }
    }

    /// The names of the scope whose statements are `body`.
    pub fn of(model: &'m SemanticModel, body: &'a [Stmt]) -> Self {
        let mut names = Self::new(model);
        names.visit_body(body);
        names
    }

    /// The names of a function: its body and its parameters.
    pub fn of_function(model: &'m SemanticModel, function: &'a ast::StmtFunctionDef) -> Self {
        let mut names = Self::of(model, &function.body);
        names.bind_parameters(&function.parameters);
        names
    }

    pub fn bind_parameters(&mut self, parameters: &'a ast::Parameters) {
        for parameter in parameters {
            self.bind(parameter.name(), None);
        }
    }

    fn names(&mut self) -> &mut Names<'a> {
        if self.unreached {
            &mut self.dead
        } else {
            &mut self.live
        }
    }

    fn bind(&mut self, name: &'a str, import: Option<String>) {
        self.names().bound.push((name, import));
    }
}

impl<'a> Visitor<'a> for ScopeNames<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let around = self.unreached;
        self.unreached = self.model.in_type_checking(stmt.start().to_u32());
        match stmt {
            // The body and the type parameters are scopes of their own.
            Stmt::FunctionDef(def) => {
                self.bind(&def.name, None);
                def.decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                self.visit_parameters(&def.parameters);
            }
            Stmt::ClassDef(class) => {
                self.bind(&class.name, None);
                class
                    .decorator_list
                    .iter()
                    .for_each(|d| self.visit_decorator(d));
                class
                    .arguments
                    .iter()
                    .for_each(|arguments| self.visit_arguments(arguments));
            }
            Stmt::Import(import) => {
                for alias in &import.names {
                    let module = alias.name.as_str();
                    let (name, names) = match &alias.asname {
                        Some(name) => (name.as_str(), module),
                        None => {
                            let first = module.split('.').next().unwrap_or(module);
                            (first, first)
                        }
                    };
                    self.bind(name, Some(names.to_owned()));
                }
            }
            Stmt::ImportFrom(import) => {
                let module = import.module.as_deref().filter(|_| import.level == 0);
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name);
                    self.bind(
                        name,
                        module.map(|module| format!("{module}.{}", alias.name)),
                    );
                }
            }
            Stmt::Global(stmt) => {
                let names = stmt.names.iter().map(|name| name.as_str());
                self.names().globals.extend(names);
            }
            Stmt::Nonlocal(stmt) => {
                let names = stmt.names.iter().map(|name| name.as_str());
                self.names().nonlocals.extend(names);
            }
            _ => visitor::walk_stmt(self, stmt),
        }
        self.unreached = around;
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) if matches!(name.ctx, ExprContext::Store | ExprContext::Del) => {
                self.bind(&name.id, None);
            }
            // The body is a scope of its own.
            Expr::Lambda(lambda) => {
                if let Some(parameters) = &lambda.parameters {
                    self.visit_parameters(parameters);
                }
            }
            Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.names().yields = true;
                visitor::walk_expr(self, expr);
            }
            _ => visitor::walk_expr(self, expr),
        }
    }

    /// The targets are names of the comprehension; a `:=` inside binds in the scope around it.
    fn visit_comprehension(&mut self, comprehension: &'a ast::Comprehension) {
        self.visit_expr(&comprehension.iter);
        comprehension.ifs.iter().for_each(|e| self.visit_expr(e));
    }

    fn visit_except_handler(&mut self, handler: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(clause) = handler;
        if let Some(name) = &clause.name {
            self.bind(name, None);
        }
        visitor::walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a Pattern) {
        let name = match pattern {
            Pattern::MatchAs(p) => p.name.as_ref(),
            Pattern::MatchStar(p) => p.name.as_ref(),
            Pattern::MatchMapping(p) => p.rest(),
            _ => None,
        };
        if let Some(name) = name {
            self.bind(name, None);
        }
        visitor::walk_pattern(self, pattern);
    }
}
