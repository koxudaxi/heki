//! What a parsed module's tokens tell that its tree does not: where the `:` of a header stands,
//! and the text a t-string keeps of an expression.

use crate::{LineIndex, ParsedModule};
use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::{AnyNodeRef, InterpolatedElement, Stmt};
use ruff_text_size::{Ranged, TextSize};

impl ParsedModule {
    /// The 1-based lines the header of a compound statement or of one of its clauses starts and
    /// ends on: the line of its first decorator, or of its first keyword without one (`async` of
    /// `async def`), and the line of the `:` that ends the header, whatever comments, brackets or
    /// `lambda`s it holds. A body on the header's own line is on the second line.
    ///
    /// Takes a statement, an `elif` or `else` clause of an `if`, an `except` clause, or a `case`
    /// (`&Stmt`, `&ElifElseClause`, `&ExceptHandler`, `&MatchCase`); `None` for a node without a
    /// header. A `try` gives the line of `try:`. The parser's tree has no node for the `else` of a
    /// loop or a `try` and for `finally`: [`Self::else_header_lines`] and
    /// [`Self::finally_header_lines`] take the statement instead. `lines` is the index of the
    /// source the module was parsed from.
    pub fn clause_header_lines<'a>(
        &self,
        clause: impl Into<AnyNodeRef<'a>>,
        lines: &LineIndex,
    ) -> Option<(u32, u32)> {
        let clause = clause.into();
        let decorators = match clause {
            AnyNodeRef::StmtFunctionDef(def) => &*def.decorator_list,
            AnyNodeRef::StmtClassDef(class) => &*class.decorator_list,
            AnyNodeRef::StmtIf(_)
            | AnyNodeRef::StmtFor(_)
            | AnyNodeRef::StmtWhile(_)
            | AnyNodeRef::StmtWith(_)
            | AnyNodeRef::StmtTry(_)
            | AnyNodeRef::StmtMatch(_)
            | AnyNodeRef::ElifElseClause(_)
            | AnyNodeRef::ExceptHandlerExceptHandler(_)
            | AnyNodeRef::MatchCase(_) => &[],
            _ => return None,
        };
        // A decorator may hold a `lambda` outside brackets, whose `:` ends no header.
        let keyword = decorators.last().map_or(clause.start(), Ranged::end);
        self.header_lines(clause.start(), keyword, lines)
    }

    /// The lines of the `else` header of a `for`, a `while` or a `try`, as
    /// [`Self::clause_header_lines`] gives them. `None` for a statement without one, and for an
    /// `if`, whose `else` is a clause of the tree.
    pub fn else_header_lines(&self, stmt: &Stmt, lines: &LineIndex) -> Option<(u32, u32)> {
        let suite = match stmt {
            Stmt::For(s) => &s.orelse,
            Stmt::While(s) => &s.orelse,
            Stmt::Try(s) => &s.orelse,
            _ => return None,
        };
        self.keyword_header_lines(TokenKind::Else, suite, lines)
    }

    /// The lines of the `finally` header of a `try`, as [`Self::clause_header_lines`] gives them.
    /// `None` for a statement without one.
    pub fn finally_header_lines(&self, stmt: &Stmt, lines: &LineIndex) -> Option<(u32, u32)> {
        let suite = &stmt.as_try_stmt()?.finalbody;
        self.keyword_header_lines(TokenKind::Finally, suite, lines)
    }

    /// The lines of the header made of `keyword` and a `:` that opens `suite`: only its `:`, line
    /// breaks, and comments stand between the two.
    fn keyword_header_lines(
        &self,
        keyword: TokenKind,
        suite: &[Stmt],
        lines: &LineIndex,
    ) -> Option<(u32, u32)> {
        let tokens = self.parsed.tokens();
        let body =
            tokens.partition_point(|t| t.start() < suite.first().map_or_default(Ranged::start));
        let keyword = tokens[..body].iter().rfind(|t| t.kind() == keyword)?;
        self.header_lines(keyword.start(), keyword.end(), lines)
    }

    /// The line of `start`, and that of the `:` ending the header whose tokens go on at `from`:
    /// the first in no bracket (a slice, a dict display, a replacement field of an f-string) that
    /// is not the one of a `lambda`.
    fn header_lines(
        &self,
        start: TextSize,
        from: TextSize,
        lines: &LineIndex,
    ) -> Option<(u32, u32)> {
        let (mut depth, mut lambdas) = (0i32, 0u32);
        let colon = self.tokens_from(from).iter().find(|token| {
            match token.kind() {
                TokenKind::Lpar | TokenKind::Lsqb | TokenKind::Lbrace => depth += 1,
                TokenKind::Rpar | TokenKind::Rsqb | TokenKind::Rbrace => depth -= 1,
                TokenKind::Lambda if depth == 0 => lambdas += 1,
                TokenKind::Colon if depth == 0 && lambdas > 0 => lambdas -= 1,
                TokenKind::Colon => return depth == 0,
                _ => {}
            }
            false
        })?;
        Some((
            lines.line(start.to_u32()),
            lines.line(colon.start().to_u32()),
        ))
    }

    /// The offset after the `;` that follows the statement ending at `end`, `end` itself without
    /// one: the parser's statements leave it out, and Python takes none without a statement
    /// before it.
    pub fn past_semicolon(&self, end: u32) -> u32 {
        (self.tokens_from(TextSize::new(end)).first())
            .filter(|token| token.kind() == TokenKind::Semi)
            .map_or(end, |token| token.end().to_u32())
    }

    /// The text of the expression of `field`, a replacement field without `=` of an f-string or a
    /// t-string of this module, as CPython 3.15 keeps it in the `expression` of a t-string's
    /// `Interpolation`: everything between the `{` and the `!`, `:`, or `}` after the expression,
    /// white space included, without its comments, and with `\n` for every line break. CPython
    /// 3.14 drops the white space at its end. `source` is the text the module was parsed from.
    pub fn interpolation_text(&self, source: &str, field: &InterpolatedElement) -> String {
        let mut text = String::new();
        let mut from = field.start().to_usize() + 1;
        for token in self.tokens_from(field.start() + TextSize::new(1)) {
            let ends = matches!(
                token.kind(),
                TokenKind::Exclamation | TokenKind::Colon | TokenKind::Rbrace
            ) && token.start() >= field.expression.end();
            if ends || token.kind() == TokenKind::Comment {
                text.push_str(
                    source
                        .get(from..token.start().to_usize())
                        .unwrap_or_default(),
                );
                from = token.end().to_usize();
            }
            if ends {
                break;
            }
        }
        text.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// The tokens that start at `at` or after it.
    fn tokens_from(&self, at: TextSize) -> &[Token] {
        let tokens = self.parsed.tokens();
        &tokens[tokens.partition_point(|token| token.start() < at)..]
    }
}

#[cfg(test)]
mod tests {
    use crate::raw_ast::visitor::{Visitor, walk_expr, walk_stmt};
    use crate::raw_ast::{ElifElseClause, ExceptHandler, Expr, MatchCase, Stmt};
    use crate::{LineIndex, ParsedModule, parse_module};

    /// The header lines of every statement and clause of a module, in the order they open.
    struct Headers<'m> {
        module: &'m ParsedModule,
        lines: LineIndex,
        found: Vec<(&'static str, u32, u32)>,
    }

    impl Headers<'_> {
        fn note(&mut self, what: &'static str, lines: Option<(u32, u32)>) {
            self.found
                .extend(lines.map(|(start, end)| (what, start, end)));
        }
    }

    impl<'a> Visitor<'a> for Headers<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            let (module, lines) = (self.module, self.lines.clone());
            self.note("stmt", module.clause_header_lines(stmt, &lines));
            walk_stmt(self, stmt);
            self.note("else", module.else_header_lines(stmt, &lines));
            self.note("finally", module.finally_header_lines(stmt, &lines));
        }

        fn visit_elif_else_clause(&mut self, clause: &'a ElifElseClause) {
            let lines = self.module.clause_header_lines(clause, &self.lines);
            self.note("clause", lines);
            self.visit_body(&clause.body);
        }

        fn visit_except_handler(&mut self, handler: &'a ExceptHandler) {
            let lines = self.module.clause_header_lines(handler, &self.lines);
            self.note("except", lines);
        }

        fn visit_match_case(&mut self, case: &'a MatchCase) {
            let lines = self.module.clause_header_lines(case, &self.lines);
            self.note("case", lines);
        }
    }

    fn headers(source: &str) -> Vec<(&'static str, u32, u32)> {
        let module = parse_module(source).unwrap();
        let mut headers = Headers {
            module: &module,
            lines: LineIndex::from_source(source),
            found: Vec::new(),
        };
        headers.visit_body(module.suite());
        headers.found
    }

    #[test]
    fn a_header_ends_on_the_line_of_its_own_colon() {
        for (source, expected) in [
            ("x = 1\n", vec![]),
            ("if x: y = {1: 2}\n", vec![("stmt", 1, 1)]),
            (
                "def f(\n    a: int = (lambda: 1)(),  # a: comment\n    *b,\n) -> dict[str:int]:\n    pass\n",
                vec![("stmt", 1, 4)],
            ),
            (
                "@one\n# between:\n@two[1:2]\n@lambda f: f\nasync def g[T: (int, str)](): pass\n",
                vec![("stmt", 1, 5)],
            ),
            (
                "@one\n\nclass C(\n    Base,\n    metaclass=Meta,\n): x: int\n",
                vec![("stmt", 1, 6)],
            ),
            (
                "if lambda x=lambda: 1: x:\n    pass\nelif (\n    y := z[\n        1:2\n    ]\n):\n    pass\nelse:  # why:\n    pass\n",
                vec![("stmt", 1, 1), ("clause", 3, 7), ("clause", 9, 9)],
            ),
            (
                "for a in {\n    1: 2,\n}: pass\nelse: pass\n",
                vec![("stmt", 1, 3), ("else", 4, 4)],
            ),
            (
                "while f\"{x:>{w}}\" \\\n        \":\":\n    pass\nelse \\\n    :\n    # above\n    pass\n",
                vec![("stmt", 1, 2), ("else", 4, 5)],
            ),
            (
                "async def f():\n    async with (\n        a as b,\n        c,\n    ):\n        pass\n",
                vec![("stmt", 1, 1), ("stmt", 2, 5)],
            ),
            (
                "try:\n    pass\nexcept (\n    A,\n    B,\n) as e:\n    pass\nexcept C: pass\nelse:\n    if x: pass\n    else: pass\nfinally:\n    pass\n",
                vec![
                    ("stmt", 1, 1),
                    ("except", 3, 6),
                    ("except", 8, 8),
                    ("stmt", 10, 10),
                    ("clause", 11, 11),
                    ("else", 9, 9),
                    ("finally", 12, 12),
                ],
            ),
            (
                "match {\n    1: 2\n}:\n    case {\n        1: x,\n        **rest\n    } if x[\n        :1\n    ]:\n        pass\n    case _: pass\n",
                vec![("stmt", 1, 3), ("case", 4, 9), ("case", 11, 11)],
            ),
            (
                "try: pass\nfinally: pass\n",
                vec![("stmt", 1, 1), ("finally", 2, 2)],
            ),
        ] {
            assert_eq!(headers(source), expected, "{source}");
            let windows = source.replace('\n', "\r\n");
            assert_eq!(headers(&windows), expected, "{windows}");
        }
    }

    #[test]
    fn a_statement_ends_before_its_semicolon() {
        let source = "if x: y; z ;\nw\n";
        let module = parse_module(source).unwrap();
        let end = |of: &str| u32::try_from(source.find(of).unwrap() + 1).unwrap();
        assert_eq!(module.past_semicolon(end("y")), end(";"));
        assert_eq!(module.past_semicolon(end("z")), end(" ;") + 1);
        assert_eq!(module.past_semicolon(end("w")), end("w"));
    }

    /// The texts are those of `Interpolation.expression` on CPython 3.15.
    #[test]
    fn a_t_string_field_keeps_the_text_of_its_expression() {
        struct Fields<'s>(&'s ParsedModule, &'s str, Vec<String>);
        impl<'a> Visitor<'a> for Fields<'_> {
            fn visit_expr(&mut self, expr: &'a Expr) {
                if let Expr::TString(t) = expr {
                    let fields = t.value.iter().flat_map(|t| t.elements.interpolations());
                    (self.2).extend(fields.map(|f| self.0.interpolation_text(self.1, f)));
                }
                walk_expr(self, expr);
            }
        }
        for (source, expected) in [
            ("t'{x}{ x }'", vec!["x", " x "]),
            ("t'{ (x) }{( x )!r}'", vec![" (x) ", "( x )"]),
            ("t'{x+1 !r:>5}{x + 1 :{ w }}'", vec!["x+1 ", "x + 1 "]),
            ("t'''{\r\n  x  # c}\r\n}'''", vec!["\n  x  \n"]),
            ("t'{x , }' t'{f(a=1)[1:2]}'", vec!["x , ", "f(a=1)[1:2]"]),
            ("t'{t\"{ x }\"}'", vec!["t\"{ x }\"", " x "]),
            (
                "t'{(lambda: 1)()}{ {1: 2}[1] }'",
                vec!["(lambda: 1)()", " {1: 2}[1] "],
            ),
        ] {
            let module = parse_module(source).unwrap();
            let mut fields = Fields(&module, source, Vec::new());
            fields.visit_body(module.suite());
            assert_eq!(fields.2, expected, "{source}");
        }
    }
}
