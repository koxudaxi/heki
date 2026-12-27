//! What calls and decorators pass and name. The functions that take a tree borrow from it; those
//! that take text parse it and ask them.

use crate::{LiteralValue, Span, literal_value, parse_expression, parse_module};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_pattern, walk_stmt};
use ruff_python_ast::{Expr, ExprCall, ExprStringLiteral, Pattern, Stmt};
use ruff_text_size::Ranged;
use std::collections::HashMap;

/// Every call in `body`, also in the functions, classes, annotations and f-strings it holds, one
/// before those in its own callee and arguments. The code in a string annotation is not read. Code
/// nested to any depth takes no more stack than a flat one, but for a format specification in
/// another one, which Python nests two deep at most.
pub fn calls_in(body: &[Stmt]) -> Vec<&ExprCall> {
    enum Node<'a> {
        Stmt(&'a Stmt),
        Expr(&'a Expr),
        Pattern(&'a Pattern),
    }
    /// The nodes to walk, the next one last.
    struct Ahead<'a>(Vec<Node<'a>>);
    impl<'a> Visitor<'a> for Ahead<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            self.0.push(Node::Stmt(stmt));
        }
        fn visit_expr(&mut self, expr: &'a Expr) {
            self.0.push(Node::Expr(expr));
        }
        fn visit_pattern(&mut self, pattern: &'a Pattern) {
            self.0.push(Node::Pattern(pattern));
        }
    }
    let mut calls = Vec::new();
    let mut ahead = Ahead(body.iter().rev().map(Node::Stmt).collect());
    while let Some(node) = ahead.0.pop() {
        let walked = ahead.0.len();
        match node {
            Node::Stmt(stmt) => walk_stmt(&mut ahead, stmt),
            Node::Expr(expr) => {
                calls.extend(expr.as_call_expr());
                walk_expr(&mut ahead, expr);
            }
            Node::Pattern(pattern) => walk_pattern(&mut ahead, pattern),
        }
        ahead.0[walked..].reverse();
    }
    calls
}

/// The string literal `call` passes as the keyword argument `keyword`. `None` does not say that
/// the parameter gets no string: it may be passed by position, by `**`, or as another expression
/// (an f-string is no string literal).
pub fn keyword_string<'a>(call: &'a ExprCall, keyword: &str) -> Option<&'a ExprStringLiteral> {
    (call.arguments.keywords.iter())
        .filter(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == keyword))
        .find_map(|k| k.value.as_string_literal_expr())
}

/// A call in a statement that passes a string literal as one keyword argument
/// ([`keyword_strings`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeywordString {
    /// The callee as a dotted name (`Field`, `pydantic.Field`).
    pub callee: String,
    /// The value of the literal, its parts joined (`r"a" "b"` is `ab`).
    pub value: String,
    /// Where the literal is, from the start of the statement text.
    pub at: Span,
}

/// Every call in the statement `text` whose callee is a dotted name and whose `keyword`
/// argument is a string literal (`tag: str = Field(pattern=r"^a")`, also inside an annotation:
/// `Annotated[str, StringConstraints(pattern="b")]`). An f-string or bytes is no string literal.
/// Text that is no statement gives none. [`calls_in`] and [`keyword_string`] read a parsed tree.
pub fn keyword_strings(text: &str, keyword: &str) -> Vec<KeywordString> {
    let Ok(parsed) = parse_module(text) else {
        return Vec::new();
    };
    (calls_in(parsed.suite()).into_iter())
        .filter_map(|call| {
            let literal = keyword_string(call, keyword)?;
            Some(KeywordString {
                callee: dotted_name(&call.func)?,
                value: literal.value.to_str().to_owned(),
                at: Span::from(literal.range),
            })
        })
        .collect()
}

/// What a call passes for one parameter of what it calls ([`passed_arguments`]).
#[derive(Debug, Clone, Copy)]
pub enum Passed<'a> {
    /// Left out: the parameter takes its default.
    Absent,
    /// This expression.
    Value(&'a Expr),
    /// An unpacked argument may pass it, or leave it out.
    Open,
}

impl Passed<'_> {
    /// The value of the literal it passes ([`literal_value`]). `None` for any other argument, one
    /// left out too.
    pub fn literal(self) -> Option<LiteralValue> {
        match self {
            Self::Value(expr) => literal_value(expr),
            Self::Absent | Self::Open => None,
        }
    }
}

/// What `call` passes for each of `params`, the callee's parameters in their order, matched by
/// position and keyword. An unpacked argument (`*args`, `**options`) may pass any parameter the
/// call does not pass by name or by position before it: [`Passed::Open`], unless the mapping is a
/// name whose keys `mapping_keys` gives: it passes those parameters alone. `None` for a call that
/// passes more positional arguments than `params` holds, a keyword not among them, or one
/// parameter twice.
///
/// Whether `params` are the parameters of what the call reaches is for the caller to know: a
/// method called on an object has its first one filled already.
pub fn passed_arguments<'a>(
    call: &'a ExprCall,
    params: &[&str],
    mapping_keys: &dyn Fn(&str) -> Option<Vec<String>>,
) -> Option<Vec<Passed<'a>>> {
    let absent = |passed: &&mut Passed<'_>| matches!(passed, Passed::Absent);
    let (args, keywords) = (&call.arguments.args, &call.arguments.keywords);
    let starred = args
        .iter()
        .position(Expr::is_starred_expr)
        .unwrap_or(args.len());
    let positions: HashMap<&str, usize> = params.iter().enumerate().map(|(i, p)| (*p, i)).collect();
    let mut passed = vec![Passed::Absent; params.len()];
    for (at, arg) in args[..starred].iter().enumerate() {
        *passed.get_mut(at)? = Passed::Value(arg);
    }
    for (name, arg) in keywords
        .iter()
        .filter_map(|k| Some((k.arg.as_ref()?, &k.value)))
    {
        let at = positions.get(name.as_str())?;
        *passed.get_mut(*at).filter(absent)? = Passed::Value(arg);
    }
    let mut open = starred < args.len();
    for mapping in keywords.iter().filter(|k| k.arg.is_none()) {
        let keys = (mapping.value.as_name_expr()).and_then(|name| mapping_keys(name.id.as_str()));
        let Some(keys) = keys else {
            open = true;
            continue;
        };
        // A key the call passes by name too, or no parameter takes, changes nothing here: it is
        // an error at run time, and what the call passes by name stays.
        for at in keys.iter().filter_map(|k| positions.get(k.as_str())) {
            if let Some(a) = passed.get_mut(*at).filter(absent) {
                *a = Passed::Open;
            }
        }
    }
    if open {
        let open = passed.iter_mut().filter(absent);
        open.for_each(|a| *a = Passed::Open);
    }
    Some(passed)
}

/// What a call passes for one parameter of what it calls ([`call_arguments`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Argument {
    /// Left out: the parameter takes its default.
    Absent,
    /// The literal `None`.
    None,
    /// A boolean literal.
    Bool(bool),
    /// An integer literal (`0`, `1_000`, `0x40`), `u64::MAX` for one past it.
    Int(u64),
    /// Any other expression (a name, `-1`, `size + 1`): only a run gives its value.
    Other,
}

impl From<Passed<'_>> for Argument {
    fn from(passed: Passed<'_>) -> Self {
        match passed {
            Passed::Absent => Self::Absent,
            Passed::Value(Expr::NoneLiteral(_)) => Self::None,
            Passed::Value(Expr::BooleanLiteral(b)) => Self::Bool(b.value),
            Passed::Value(Expr::NumberLiteral(n)) => (n.value.as_int())
                .map_or(Self::Other, |i| Self::Int(i.as_u64().unwrap_or(u64::MAX))),
            Passed::Value(_) | Passed::Open => Self::Other,
        }
    }
}

/// How a decorator expression applies what its dotted name names ([`call_arguments`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// As it is (`@cache`): no call passes anything.
    Directly,
    /// Called, with what the call passes for each asked parameter, in their order.
    Called(Vec<Argument>),
}

/// How the expression `text`, a dotted name or a call of one, applies what it names, with what
/// the call passes for each of `params`, as [`passed_arguments`] reads it from the parsed call (a
/// comment or a line break inside it passes nothing), whose [`Passed::Open`] is an
/// [`Argument::Other`]. `None` for any other expression, and for a call it has no answer for.
pub fn call_arguments(
    text: &str,
    params: &[&str],
    mapping_keys: &dyn Fn(&str) -> Option<Vec<String>>,
) -> Option<Applied> {
    let expr = parse_expression(text)?;
    let branch = DecoratorBranch::of(&expr)?;
    branch.applied(params, mapping_keys)
}

/// The dotted name an expression spells (`a`, `a.b.c`), or `None` for any other expression.
pub fn dotted_name(expr: &Expr) -> Option<String> {
    let mut attributes = Vec::new();
    let mut head = expr;
    while let Expr::Attribute(attribute) = head {
        attributes.push(attribute.attr.as_str());
        head = &attribute.value;
    }
    let mut name = head.as_name_expr()?.id.to_string();
    for attribute in attributes.iter().rev() {
        name.push('.');
        name.push_str(attribute);
    }
    Some(name)
}

/// A branch of a decorator expression: a dotted name, or a call of one ([`decorator_branches`]).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DecoratorBranch<'a> {
    /// The dotted name.
    pub name: String,
    /// The call, `None` for a branch that is the name itself.
    pub call: Option<&'a ExprCall>,
}

impl<'a> DecoratorBranch<'a> {
    fn of(expr: &'a Expr) -> Option<Self> {
        let call = expr.as_call_expr();
        let name = dotted_name(call.map_or(expr, |call| &call.func))?;
        Some(Self { name, call })
    }

    /// How the branch applies what it names, with what its call passes for each of `params`
    /// ([`passed_arguments`], which has no answer for some calls).
    pub fn applied(
        &self,
        params: &[&str],
        mapping_keys: &dyn Fn(&str) -> Option<Vec<String>>,
    ) -> Option<Applied> {
        let Some(call) = self.call else {
            return Some(Applied::Directly);
        };
        let passed = passed_arguments(call, params, mapping_keys)?;
        Some(Applied::Called(
            passed.into_iter().map(Argument::from).collect(),
        ))
    }
}

/// The expressions a decorator decorates with, one on each path: the branches of a conditional
/// expression from left to right, else the decorator itself.
fn branch_expressions(decorator: &Expr) -> Vec<&Expr> {
    let mut branches = Vec::new();
    let mut ahead = vec![decorator];
    while let Some(expr) = ahead.pop() {
        match expr {
            Expr::If(either) => ahead.extend([&*either.orelse, &*either.body]),
            branch => branches.push(branch),
        }
    }
    branches
}

/// What a decorator expression decorates with, by branch: a dotted name is itself (`@a.b`), a
/// call of one is what calling it returns (`@a.b(x)`), and a conditional expression is either
/// branch's (`@a() if c else b`), so it holds both. A branch of another kind (a lambda, a
/// subscript) is `None`.
///
/// The name is as the source writes it: which object it names, and whether that object gives the
/// function back, is not told.
pub fn decorator_branches(decorator: &Expr) -> Vec<Option<DecoratorBranch<'_>>> {
    let branches = branch_expressions(decorator).into_iter();
    branches.map(DecoratorBranch::of).collect()
}

/// The decorator expression `text`. It is read inside parentheses, since the decorator's own may
/// let it span lines, so its positions are one byte past those in `text`.
pub fn parse_decorator(text: &str) -> Option<Expr> {
    parse_expression(&format!("({text})"))
}

/// A branch of a decorator expression ([`decorator_uses`]): its dotted name, whether it is
/// called, and its own source text.
pub type DecoratorUse = (String, bool, String);

/// The branches of the decorator expression `text`, as [`decorator_branches`] gives those of a
/// parsed one, with their texts. Text that is no expression is one branch of another kind.
pub fn decorator_uses(text: &str) -> Vec<Option<DecoratorUse>> {
    let Some(decorator) = parse_decorator(text) else {
        return vec![None];
    };
    let one = |expr: &Expr| {
        let DecoratorBranch { name, call } = DecoratorBranch::of(expr)?;
        let before = |offset: ruff_text_size::TextSize| offset.to_usize().checked_sub(1);
        let written = text.get(before(expr.start())?..before(expr.end())?)?;
        Some((name, call.is_some(), written.to_owned()))
    };
    let branches = branch_expressions(&decorator).into_iter();
    branches.map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Argument, Passed, calls_in, decorator_branches, decorator_uses, dotted_name,
        keyword_string, parse_decorator, passed_arguments,
    };
    use crate::raw_ast::{Expr, ExprCall};
    use crate::{LiteralValue, parse_expression, parse_module};

    fn call(source: &str) -> ExprCall {
        let parsed = parse_expression(source).and_then(Expr::call_expr);
        parsed.expect("a call")
    }

    #[test]
    fn calls_are_found_in_every_part_of_a_module_in_order() {
        let source = r#"
@d1()
class C(d2(d3())):
    x: d4() = d5(f"{d6()}")
    async def f(self, a: d7() = d8()) -> d9():
        match d10():
            case A(b=-1) if d11(): await d12().d13(lambda: d14())
        return [d15() for _ in d16()]
"#;
        let module = parse_module(source).unwrap();
        let found: Vec<String> = (calls_in(module.suite()).into_iter())
            .map(|call| match &*call.func {
                Expr::Attribute(method) => method.attr.to_string(),
                name => dotted_name(name).unwrap(),
            })
            .collect();
        let expected = [
            "d1", "d2", "d3", "d5", "d6", "d4", "d8", "d7", "d9", "d10", "d11", "d13", "d12",
            "d14", "d16", "d15",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn an_argument_is_the_expression_the_call_passes() {
        let keys = |name: &str| (name == "known").then(|| vec!["c".to_owned(), "z".to_owned()]);
        let shape = |source: &str| -> Option<String> {
            let call = call(source);
            let passed = passed_arguments(&call, &["a", "b", "c"], &keys)?;
            let one = |passed: &Passed<'_>| match passed {
                Passed::Absent => '-',
                Passed::Value(_) => 'v',
                Passed::Open => '?',
            };
            Some(passed.iter().map(one).collect())
        };
        for (source, expected) in [
            ("f(x)", Some("v--")),
            ("f(x, *y)", Some("v??")),
            ("f(b=x, **y)", Some("?v?")),
            ("f(**known)", Some("--?")),
            ("f(1, 2, 3, 4)", None),
            ("f(1, a=2)", None),
            ("f(d=2)", None),
        ] {
            assert_eq!(shape(source).as_deref(), expected, "{source}");
        }
        let given = call("f(-1, c='x')");
        let passed = passed_arguments(&given, &["a", "b", "c"], &keys).unwrap();
        let literals: Vec<_> = passed.iter().map(|p| p.literal()).collect();
        let text = LiteralValue::Str("x".to_owned());
        assert_eq!(literals, [Some(LiteralValue::Int(-1)), None, Some(text)]);
        let arguments: Vec<_> = passed.into_iter().map(Argument::from).collect();
        assert_eq!(
            arguments,
            [Argument::Other, Argument::Absent, Argument::Other]
        );
    }

    #[test]
    fn a_keyword_string_is_borrowed_from_its_call() {
        let found = call("f(1, name='a' 'b', other=f'{x}')");
        let name = keyword_string(&found, "name").unwrap();
        assert_eq!(name.value.to_str(), "ab");
        assert!(keyword_string(&found, "other").is_none());
        assert!(keyword_string(&found, "missing").is_none());
    }

    #[test]
    fn a_decorator_has_a_branch_for_each_path() {
        let text = "a.b(1) if x else (c\n.d if y else (lambda f: f))";
        let decorator = parse_decorator(text).unwrap();
        let branches: Vec<_> = (decorator_branches(&decorator).into_iter())
            .map(|branch| branch.map(|b| (b.name, b.call.is_some())))
            .collect();
        let named = |name: &str, called| Some((name.to_owned(), called));
        assert_eq!(branches, [named("a.b", true), named("c.d", false), None]);
        let written = |text: &str| Some(text.to_owned());
        let texts: Vec<_> = (decorator_uses(text).into_iter())
            .map(|used| used.map(|(_, _, text)| text))
            .collect();
        assert_eq!(texts, [written("a.b(1)"), written("c\n.d"), None]);
        assert_eq!(decorator_uses("a b"), [None]);
    }

    #[test]
    fn deep_code_takes_no_more_stack() {
        const DEPTH: usize = 20_000;
        let source = [
            format!("y = x{}\n", ".a".repeat(DEPTH)),
            format!("z = f(){}\n", " + f()".repeat(DEPTH)),
            format!("w = f(){}\n", ".m()".repeat(DEPTH)),
            format!("@{}c\ndef g(): pass\n", "a if b else ".repeat(DEPTH)),
        ];
        // The parser recurses into a conditional expression.
        let parser = std::thread::Builder::new().stack_size(256 << 20);
        let parsed = parser.spawn(move || parse_module(&source.concat()).unwrap());
        let module = parsed.unwrap().join().unwrap();
        let read = move || {
            assert_eq!(calls_in(module.suite()).len(), 2 * (DEPTH + 1));
            let (names, function) = (&module.suite()[0], &module.suite()[3]);
            let name = dotted_name(&names.as_assign_stmt().unwrap().value);
            assert_eq!(name.unwrap().len(), 1 + 2 * DEPTH);
            let decorator = &function.as_function_def_stmt().unwrap().decorator_list[0];
            assert_eq!(decorator_branches(&decorator.expression).len(), DEPTH + 1);
        };
        let reader = std::thread::Builder::new().stack_size(128 << 10);
        reader.spawn(read).unwrap().join().unwrap();
    }
}
