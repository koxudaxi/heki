//! How often the code of a module binds each name.

use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Stmt};
use rustc_hash::{FxHashMap, FxHashSet};

/// The names of some code, whatever their scope ([`NameUses::of`]).
pub(crate) struct NameUses<'a, S> {
    /// How often the code binds or deletes a name or declares it `global`, parameters aside. A
    /// name of the module that counts once holds one thing in every function that reads it.
    pub(crate) bindings: FxHashMap<&'a str, u32>,
    /// The names of attributes, those that [`literal_getattr`] tells among them.
    pub(crate) attributes: FxHashSet<&'a str>,
    /// The names that are read, each with whether code outside of functions reads it.
    pub(crate) reads: FxHashMap<&'a str, bool>,
    in_function: bool,
    skipped: S,
}

impl<'a, S: Fn(&[Stmt]) -> bool> NameUses<'a, S> {
    /// The names of `suite` outside the bodies for which `skipped` holds.
    pub(crate) fn of(suite: &'a [Stmt], skipped: S) -> Self {
        let mut uses = Self {
            bindings: FxHashMap::default(),
            attributes: FxHashSet::default(),
            reads: FxHashMap::default(),
            in_function: false,
            skipped,
        };
        uses.visit_body(suite);
        uses
    }

    pub(crate) fn bindings_of(&self, name: &str) -> u32 {
        self.bindings.get(name).copied().unwrap_or_default()
    }

    fn bind(&mut self, name: &'a str) {
        *self.bindings.entry(name).or_default() += 1;
    }
}

impl<'a, S: Fn(&[Stmt]) -> bool> Visitor<'a> for NameUses<'a, S> {
    fn visit_body(&mut self, body: &'a [Stmt]) {
        if !(self.skipped)(body) {
            visitor::walk_body(self, body);
        }
    }

    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(def) => {
                self.bind(&def.name);
                for decorator in &def.decorator_list {
                    self.visit_decorator(decorator);
                }
                (def.type_params.iter()).for_each(|params| self.visit_type_params(params));
                self.visit_parameters(&def.parameters);
                (def.returns.iter()).for_each(|returns| self.visit_annotation(returns));
                let around = std::mem::replace(&mut self.in_function, true);
                self.visit_body(&def.body);
                self.in_function = around;
                return;
            }
            Stmt::ClassDef(def) => self.bind(&def.name),
            Stmt::Global(global) => global.names.iter().for_each(|name| self.bind(name)),
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) if !name.ctx.is_load() => self.bind(&name.id),
            Expr::Name(name) => *self.reads.entry(&name.id).or_default() |= !self.in_function,
            Expr::Attribute(attribute) => {
                self.attributes.insert(&attribute.attr);
            }
            Expr::Call(call) => {
                (self.attributes).extend(literal_getattr(call).map(|(_, name)| name))
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }

    fn visit_alias(&mut self, alias: &'a ast::Alias) {
        let bound = alias.asname.as_ref().unwrap_or(&alias.name);
        self.bind(bound.split('.').next().unwrap_or(bound));
    }

    fn visit_except_handler(&mut self, handler: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(caught) = handler;
        caught.name.iter().for_each(|name| self.bind(name));
        visitor::walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a ast::Pattern) {
        let name = match pattern {
            ast::Pattern::MatchAs(pattern) => pattern.name.as_ref(),
            ast::Pattern::MatchStar(pattern) => pattern.name.as_ref(),
            ast::Pattern::MatchMapping(pattern) => pattern.rest(),
            _ => None,
        };
        name.iter().for_each(|name| self.bind(name));
        visitor::walk_pattern(self, pattern);
    }
}

/// The object and the name in `getattr(object, "name")`, with a default or without one: it reads
/// what `object.name` reads where `getattr` is the builtin, but the compiler mangles no name in it.
pub(crate) fn literal_getattr(call: &ast::ExprCall) -> Option<(&Expr, &str)> {
    let [object, Expr::StringLiteral(name), ..] = &*call.arguments.args else {
        return None;
    };
    let is_getattr = (call.func.as_name_expr()).is_some_and(|func| func.id.as_str() == "getattr");
    let is_plain = !object.is_starred_expr() && call.arguments.keywords.is_empty();
    (is_getattr && is_plain).then(|| (object, name.value.to_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_to_bind_a_name_counts() {
        let source = "\
import a
import a.b
from m import x as a
def a(p): a = p
class a: pass
for a in p: pass
with p as a: pass
def f():
    global a
    del a
try: pass
except E as a: pass
match p:
    case [a, *a]: pass
    case {'k': 1, **a}: pass
    case int() as a: pass
[a for a in p if (a := 1)]
print(a, p.a)
type a = int
a += 1
if skipped:
    a = 1
";
        let module = heki_ast::parse_module(source).unwrap();
        let last = module.suite().last().unwrap().as_if_stmt().unwrap();
        let skipped = last.body[0].clone();
        let uses = NameUses::of(module.suite(), |body| body.first() == Some(&skipped));
        assert_eq!(uses.bindings_of("a"), 19);
        assert_eq!(uses.bindings_of("p"), 0);
        assert!(uses.attributes.contains("a"));
        assert_eq!(uses.reads.get("a"), Some(&true));
    }

    #[test]
    fn a_read_in_a_function_is_told_from_one_outside() {
        let source = "\
@a
def f(x: a = b): return c, x
class C:
    d
    async def m(self): e
lambda: g
def h() -> i: a
";
        let module = heki_ast::parse_module(source).unwrap();
        let uses = NameUses::of(module.suite(), |_| false);
        let mut outside: Vec<(&str, bool)> = uses.reads.into_iter().collect();
        outside.sort_unstable();
        let is_outside = |name: &str| !["c", "e", "x"].contains(&name);
        let names = ["a", "b", "c", "d", "e", "g", "i", "x"];
        assert_eq!(outside, names.map(|name| (name, is_outside(name))));
    }

    #[test]
    fn the_name_that_getattr_reads_is_known_when_it_is_written_there() {
        for (call, name) in [
            ("getattr(a.b, 'c')", Some("c")),
            ("getattr(a, 'b' 'c', None)", Some("bc")),
            ("getattr(a, b)", None),
            ("getattr(a, f'b')", None),
            ("getattr(*a, 'b')", None),
            ("getattr(a, 'b', **c)", None),
            ("getattr(a)", None),
            ("setattr(a, 'b')", None),
            ("a.getattr(a, 'b')", None),
        ] {
            let call = heki_ast::parse_expression(call).unwrap();
            let read = literal_getattr(call.as_call_expr().unwrap());
            assert_eq!(read.map(|(_, name)| name), name, "{call:?}");
        }
    }
}
