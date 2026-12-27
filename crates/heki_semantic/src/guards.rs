//! The clauses of `if` statements that `TYPE_CHECKING` and `__name__ == "__main__"` decide.

use crate::SemanticModel;
use heki_ast::raw_ast::statement_visitor::{StatementVisitor, walk_stmt};
use heki_ast::raw_ast::{self as ast, Expr, Stmt};
use heki_ast::{ParsedModule, Ranged, Span, TextRange};
use serde::{Deserialize, Serialize};

/// What a [`Guard`] clause is guarded by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardKind {
    TypeChecking,
    MainGuard,
}

/// A clause of an `if` statement that a guard decides, by where its code stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guard {
    pub kind: GuardKind,
    pub span: Span,
}

/// A clause of an `if` statement a guard decides, with its header ([`SemanticModel::dead_clauses`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadClause {
    pub kind: GuardKind,
    /// From the `if`, `elif`, or `else` of the clause to the end of its body, a `;` ending the
    /// body included; the whole statement when the guard decides each of its clauses. A comment
    /// between the header and the end of the body is inside, one after it is not.
    pub span: Span,
    /// The text to put in the place of `span` so that the source still parses: `pass` for a whole
    /// statement (which may be the only one of its suite), nothing for an `elif` or `else` clause,
    /// and `if False: pass` for the first clause of a statement whose later clauses stay. Every
    /// clause of a module can be replaced at once, one inside another with that one.
    ///
    /// Inside a function or a class the result can run differently, or not compile: Python takes
    /// a name bound in code that never runs for a local variable all the same, and a function
    /// with a `yield` there for a generator, and a nested function that declares a name `nonlocal`
    /// needs the clause when only that binds it.
    pub stand_in: &'static str,
}

impl SemanticModel {
    /// The clauses of [`Self::guards`] with their headers, for a report on lines or a tool that
    /// takes the code out: by position, an outer clause before those inside it. `module` is the
    /// module the model was built from. Computed by a walk over its statements, and only when
    /// there is a guard.
    ///
    /// A clause of [`GuardKind::TypeChecking`] runs in no program, as long as `TYPE_CHECKING` is
    /// the one of `typing`: heki takes any imported name `TYPE_CHECKING` for it, and does not look
    /// at a parameter or a local variable of that name. A clause of [`GuardKind::MainGuard`] is
    /// dead only for an import of the module: it runs when the module runs as a script. Its `else`
    /// is live, and not listed.
    ///
    /// Of the clauses of one kind none is inside another; a clause of one kind can be inside, or
    /// the same as, one of the other kind.
    pub fn dead_clauses(&self, module: &ParsedModule) -> Vec<DeadClause> {
        let mut found = DeadClauses {
            model: self,
            module,
            found: Vec::new(),
        };
        if !self.guards.is_empty() {
            found.visit_body(module.suite());
        }
        (found.found).sort_by_key(|clause| (clause.span.start, std::cmp::Reverse(clause.span.end)));
        found.found
    }

    /// Whether a guard of `kind` decides the clause of an `if` statement with this body, and none
    /// around the statement does already.
    pub(crate) fn guards_body(&self, kind: GuardKind, body: &[Stmt]) -> bool {
        let start = body.first().map(|first| first.start().to_u32());
        let guard = |g: &Guard| (g.kind, Some(g.span.start));
        self.guards
            .binary_search_by_key(&(kind, start), guard)
            .is_ok()
    }

    /// Whether the code at offset `at` stands under `if TYPE_CHECKING:` ([`GuardKind::TypeChecking`]).
    pub fn in_type_checking(&self, at: u32) -> bool {
        self.in_guard(GuardKind::TypeChecking, at)
    }

    /// Whether the code at offset `at` stands under `if __name__ == "__main__":`
    /// ([`GuardKind::MainGuard`]).
    pub fn in_main_guard(&self, at: u32) -> bool {
        self.in_guard(GuardKind::MainGuard, at)
    }

    /// Whether the import of the module can run the code at offset `at`, which is in no guard.
    pub(crate) fn runs_on_import(&self, at: u32) -> bool {
        !self.in_type_checking(at) && !self.in_main_guard(at)
    }

    pub(crate) fn in_guard(&self, kind: GuardKind, at: u32) -> bool {
        let from = self.guards.partition_point(|g| g.kind < kind);
        let to = self.guards.partition_point(|g| g.kind <= kind);
        let run = &self.guards[from..to];
        let i = run.partition_point(|g| g.span.end <= at);
        run.get(i).is_some_and(|g| g.span.start <= at)
    }
}

/// Collects [`SemanticModel::dead_clauses`].
struct DeadClauses<'m> {
    model: &'m SemanticModel,
    module: &'m ParsedModule,
    found: Vec<DeadClause>,
}

impl DeadClauses<'_> {
    fn of_statement(&mut self, stmt: &ast::StmtIf, kind: GuardKind) {
        let dead = |body: &[Stmt]| self.model.guards_body(kind, body);
        let whole = if_clauses(stmt).all(|(_, body)| dead(body));
        let clauses = if whole {
            vec![(stmt.range, "pass")]
        } else {
            let stand_ins = std::iter::once("if False: pass").chain(std::iter::repeat(""));
            if_clauses(stmt)
                .zip(stand_ins)
                .filter(|((_, body), _)| dead(body))
                .map(|((range, _), stand_in)| (range, stand_in))
                .collect()
        };
        self.found
            .extend(clauses.into_iter().map(|(range, stand_in)| {
                let mut span = Span::from(range);
                span.end = self.module.past_semicolon(span.end);
                DeadClause {
                    kind,
                    span,
                    stand_in,
                }
            }));
    }
}

impl<'a> StatementVisitor<'a> for DeadClauses<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if let Stmt::If(stmt) = stmt {
            self.of_statement(stmt, GuardKind::TypeChecking);
            self.of_statement(stmt, GuardKind::MainGuard);
        }
        walk_stmt(self, stmt);
    }
}

/// The clauses of `stmt` in their order: where each stands, from its keyword on, and its body.
fn if_clauses(stmt: &ast::StmtIf) -> impl Iterator<Item = (TextRange, &[Stmt])> {
    let end = stmt.body.last().map_or(stmt.end(), Ranged::end);
    let first = (TextRange::new(stmt.start(), end), &*stmt.body);
    let later = (stmt.elif_else_clauses.iter()).map(|clause| (clause.range, &*clause.body));
    std::iter::once(first).chain(later)
}

/// `guards` ordered by kind, then by position ([`SemanticModel::guards`]).
pub(crate) fn sorted_guards(mut guards: Vec<Guard>) -> Vec<Guard> {
    guards.sort_by_key(|g| (g.kind, g.span.start));
    guards
}

/// What a module-scope binding makes a name, for `TYPE_CHECKING` guards.
pub(crate) enum GuardBinding {
    /// `typing.TYPE_CHECKING` itself, or `False`.
    TypeChecking,
    /// Any other imported name (a module whose `TYPE_CHECKING` attribute a guard may read).
    Import,
    Other,
}

/// `__name__ == "__main__"`, either way round: true only when the module runs as a script.
pub(crate) fn is_main_guard(test: &Expr) -> bool {
    let Expr::Compare(compare) = test else {
        return false;
    };
    let is_name = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == "__name__");
    let is_main = |e: &Expr| matches!(e, Expr::StringLiteral(s) if s.value.to_str() == "__main__");
    match (&*compare.ops, &*compare.operands) {
        ([ast::CmpOp::Eq], [left, right]) => {
            (is_name(left) && is_main(right)) || (is_main(left) && is_name(right))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn dead(source: &str) -> Vec<DeadClause> {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        analyze_module(&module, source, profile).dead_clauses(&module)
    }

    /// The source with its dead clauses replaced: those of an import of the module.
    fn replaced(source: &str) -> String {
        let mut out = String::new();
        let mut from = 0;
        for clause in dead(source) {
            // One inside another goes with it.
            if clause.span.start as usize >= from {
                out += &source[from..clause.span.start as usize];
                out += clause.stand_in;
                from = clause.span.end as usize;
            }
        }
        out + &source[from..]
    }

    #[test]
    fn a_dead_clause_is_replaced_with_its_header() {
        let typing = "from typing import TYPE_CHECKING\n";
        for (source, expected) in [
            (
                "if TYPE_CHECKING:  # why\n    import a\n    # still\n    import b  # b\nx\n",
                "pass  # b\nx\n",
            ),
            (
                "def f():\n    if TYPE_CHECKING: import a; import b ;\n",
                "def f():\n    pass\n",
            ),
            (
                "if TYPE_CHECKING:\n    import a\n# between\nelse:\n    a = 1\n",
                "if False: pass\n# between\nelse:\n    a = 1\n",
            ),
            (
                "if TYPE_CHECKING:\n    import a\nelif x:\n    a = 1\nelse:\n    a = 2\n",
                "if False: pass\nelif x:\n    a = 1\nelse:\n    a = 2\n",
            ),
            (
                "if not TYPE_CHECKING:\n    a = 1\nelif x:\n    a = 2\nelse:\n    import a\nx\n",
                "if not TYPE_CHECKING:\n    a = 1\n\n\nx\n",
            ),
            (
                "if x:\n    a = 1\nelif (\n    TYPE_CHECKING\n):\n    @b\n    def a(): ...\nelse:\n    a = 2\n",
                "if x:\n    a = 1\n\nelse:\n    a = 2\n",
            ),
            (
                "if TYPE_CHECKING:\n    import a\nelif TYPE_CHECKING:\n    import b\n",
                "pass\n",
            ),
            (
                "class C:\n    if TYPE_CHECKING:\n        if TYPE_CHECKING: x: int\n        else: y: int\n",
                "class C:\n    pass\n",
            ),
            // The clauses inside a clause that stays come before the ones after it.
            (
                "if x:\n    if TYPE_CHECKING: import a\n    if __name__ == '__main__': b\nelif TYPE_CHECKING:\n    if __name__ == '__main__': c\nelse: d\n",
                "if x:\n    pass\n    pass\n\nelse: d\n",
            ),
            (
                "if TYPE_CHECKING and x:\n    import a\n",
                "if TYPE_CHECKING and x:\n    import a\n",
            ),
        ] {
            let got = replaced(&format!("{typing}{source}"));
            assert_eq!(got, format!("{typing}{expected}"), "{source}");
            assert!(parse_module(&got).is_ok(), "{got}");
        }
    }

    /// The `else` of a main guard runs when the module is imported.
    #[test]
    fn a_main_guard_is_dead_without_its_else() {
        let clauses = |source: &str| {
            let text = |c: &DeadClause| &source[c.span.start as usize..c.span.end as usize];
            (dead(source).iter())
                .map(|c| (c.kind, text(c).to_owned(), c.stand_in))
                .collect::<Vec<_>>()
        };
        let main = "if \"__main__\" == __name__:\n    main()";
        assert_eq!(
            clauses(&format!("{main}\nelse:\n    setup()\n")),
            [(GuardKind::MainGuard, main.to_owned(), "if False: pass")]
        );
        // The clauses of one guard inside those of the other are listed too.
        let both = format!("import typing\nif typing.TYPE_CHECKING:\n    import a\nel{main}\n");
        assert_eq!(
            clauses(&both),
            [
                (
                    GuardKind::TypeChecking,
                    "if typing.TYPE_CHECKING:\n    import a".to_owned(),
                    "if False: pass"
                ),
                (GuardKind::MainGuard, format!("el{main}"), "")
            ]
        );
        assert_eq!(clauses("if __name__ != \"__main__\":\n    setup()\n"), []);
    }
}
