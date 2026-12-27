//! The hash of each function of a module, and the lines that run of it.

use super::parts::LONGEST_NAME;
use super::{digest, reduced, suites};
use crate::SemanticModel;
use crate::executable::Overload;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{self as ast, Expr, Stmt, Suite};
use heki_ast::{LineIndex, ParsedModule, Ranged, TextRange};
use heki_env::RuntimeProfile;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// A function or method of a module ([`crate::ModuleFingerprints::functions`]). Lines count from 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FunctionFingerprint {
    /// Python's `__qualname__`: `f`, `Outer.Inner.m`, `outer.<locals>.inner`. That of `__f` in a
    /// class `C` that declares `global _C__f`, which Python calls `__f`, starts with the class here.
    pub qualname: String,
    /// The number of functions with this name above it: overloads, or definitions under `if` and
    /// `else`. One that a function defines through `global` counts too, though the function may
    /// not have run: where it is added, the number of the others changes and no other hash tells.
    pub ordinal: u32,
    /// `typing.overload` decorates it, by a name that any import of the module gives it.
    pub is_overload: bool,
    /// The line of its first decorator, without the `@`, or else [`Self::def_line`]: Python's
    /// `co_firstlineno`.
    pub first_line: u32,
    /// The line of `def`, or of `async`.
    pub def_line: u32,
    pub end_line: u32,
    /// The hash of all but the body: its decorators, `async`, whether it is a generator, name, type
    /// parameters, parameters with defaults and annotations, and return annotation.
    pub signature: blake3::Hash,
    /// The hash of the body without its docstring, that of the functions in it included, and of
    /// which of its own statements share a line.
    pub body: blake3::Hash,
    /// The lines on which a statement of the body starts that Python runs
    /// ([`SemanticModel::executable_code`]), sorted: those that define a function in it, and none
    /// of the body of that function. Those of two functions with an equal [`Self::body`] stand for
    /// each other in this order.
    pub executable_lines: Vec<u32>,
}

/// The functions of a module, and what is left of it without their bodies.
pub(super) struct Functions {
    pub(super) found: Vec<FunctionFingerprint>,
    /// The hash of the module without the bodies of its functions.
    pub(super) top_level: blake3::Hash,
    /// The lines that run and are in no body of a function.
    pub(super) top_level_lines: Vec<u32>,
}

impl Functions {
    pub(super) fn of(
        module: &ParsedModule,
        source: &str,
        model: &SemanticModel,
        profile: RuntimeProfile,
    ) -> Self {
        let mut body = reduced(module, source, model, true);
        let lines = LineIndex::from_source(source);
        let mut finder = Finder {
            module,
            source,
            model,
            lines: &lines,
            overload: Overload::of(model),
            found: Vec::new(),
            seen: FxHashMap::default(),
        };
        finder.take_bodies(&mut body, &mut Around::default(), &mut Vec::new());
        let mut found = finder.found;
        let code = model.executable_code(module, &lines, profile);
        let mut starts: Vec<u32> = code.statements.iter().map(|stmt| stmt.line).collect();
        starts.sort_unstable();
        let (top_level, of_functions) = share_lines(starts, &found);
        for (function, own) in found.iter_mut().zip(of_functions) {
            function.body = own.count_in(function.body);
            function.executable_lines = own.lines;
        }
        Self {
            top_level: top_level.count_in(digest(&[body], source)),
            top_level_lines: top_level.lines,
            found,
        }
    }
}

/// Where the statements of a function start, or those outside of any.
#[derive(Default)]
struct Starts {
    lines: Vec<u32>,
    /// For each statement whether it starts a line, and does not share that of the statement or the
    /// `def` before it.
    first_on_line: Vec<u8>,
}

impl Starts {
    /// Adds a statement on `line` to those of the code whose `def` is on `def_line`.
    fn add(&mut self, line: u32, def_line: u32) {
        let last = self.lines.last().copied();
        self.first_on_line
            .push(u8::from(line != last.unwrap_or(def_line)));
        if last != Some(line) {
            self.lines.push(line);
        }
    }

    fn count_in(&self, hash: blake3::Hash) -> blake3::Hash {
        let mut whole = blake3::Hasher::new();
        whole.update(hash.as_bytes()).update(&self.first_on_line);
        whole.finalize()
    }
}

/// Gives each statement, by the line it starts on, to the innermost of the functions `found` whose
/// body it is in, or to the code outside of them, which is returned first. The first statement on
/// the line of a `def` is the definition, which the code around it runs.
fn share_lines(starts: Vec<u32>, found: &[FunctionFingerprint]) -> (Starts, Vec<Starts>) {
    let mut top_level = Starts::default();
    let mut of_functions: Vec<Starts> = found.iter().map(|_| Starts::default()).collect();
    let mut around: Vec<usize> = Vec::new();
    let mut defined = found.iter().enumerate().peekable();
    for line in starts {
        while around.pop_if(|i| found[*i].end_line < line).is_some() {}
        match around.last() {
            Some(i) => of_functions[*i].add(line, found[*i].def_line),
            None => top_level.add(line, 0),
        }
        while let Some((i, function)) = defined.next_if(|(_, f)| f.def_line <= line) {
            if function.end_line >= line {
                around.push(i);
            }
        }
    }
    (top_level, of_functions)
}

/// Whether some code holds a `yield` of its own, which makes a function with this body a generator.
#[derive(Default)]
struct Yields(bool);

impl Visitor<'_> for Yields {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        let Stmt::FunctionDef(def) = stmt else {
            return visitor::walk_stmt(self, stmt);
        };
        for decorator in &def.decorator_list {
            self.visit_decorator(decorator);
        }
        self.visit_parameters(&def.parameters);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Yield(_) | Expr::YieldFrom(_) => self.0 = true,
            Expr::Lambda(lambda) => {
                (lambda.parameters.iter()).for_each(|given| self.visit_parameters(given));
            }
            expr => visitor::walk_expr(self, expr),
        }
    }
}

/// The statement `yield`.
fn bare_yield() -> Stmt {
    let (node_index, range) = (ast::AtomicNodeIndex::NONE, TextRange::default());
    let value = Box::new(Expr::Yield(ast::ExprYield {
        node_index: node_index.clone(),
        range,
        value: None,
    }));
    Stmt::Expr(ast::StmtExpr {
        node_index,
        range,
        value,
    })
}

/// The code around a definition.
#[derive(Default)]
struct Around {
    /// What `__qualname__` puts before a name defined here: `Outer.`, `outer.<locals>.`.
    path: String,
    /// The names declared `global` here.
    globals: FxHashSet<String>,
}

impl Around {
    fn below(path: String) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }

    /// The `__qualname__` of what gets `name` here, `None` when it is too long to repeat.
    fn qualname(&self, name: &str) -> Option<String> {
        let path = if self.globals.contains(name) {
            ""
        } else {
            &self.path
        };
        (path.len() + name.len() <= LONGEST_NAME).then(|| format!("{path}{name}"))
    }
}

struct Finder<'a> {
    module: &'a ParsedModule,
    source: &'a str,
    model: &'a SemanticModel,
    lines: &'a LineIndex,
    overload: Overload<'a>,
    /// In the order of the source, a function before those in its body.
    found: Vec<FunctionFingerprint>,
    /// How many functions of a name were found.
    seen: FxHashMap<String, u32>,
}

impl Finder<'_> {
    /// Takes the bodies of the functions out of `suite` and adds their hashes to `hashes`. That of
    /// a generator leaves a `yield` behind: a call of it runs nothing, whatever it held.
    fn take_bodies(
        &mut self,
        suite: &mut Suite,
        around: &mut Around,
        hashes: &mut Vec<blake3::Hash>,
    ) {
        for stmt in suite.iter_mut() {
            let def_line = self.module.definition_keyword_line(stmt, self.lines);
            let is_type_only = self.model.in_type_checking(stmt.start().to_u32());
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) if is_type_only => {}
                Stmt::Global(global) => {
                    let names = global.names.iter().map(|name| name.to_string());
                    around.globals.extend(names);
                }
                Stmt::FunctionDef(def) => {
                    if let Some(qualname) = around.qualname(&def.name) {
                        hashes.push(self.take_body(def, qualname, def_line));
                    }
                }
                Stmt::ClassDef(class) => {
                    if let Some(qualname) = around.qualname(&class.name) {
                        let mut around = Around::below(qualname + ".");
                        self.take_bodies(&mut class.body, &mut around, hashes);
                    }
                }
                stmt => {
                    for suite in suites(stmt) {
                        self.take_bodies(suite, around, hashes);
                    }
                }
            }
        }
    }

    /// Takes the body of `def` and returns its hash.
    fn take_body(
        &mut self,
        def: &mut ast::StmtFunctionDef,
        qualname: String,
        def_line: Option<u32>,
    ) -> blake3::Hash {
        let end_line = self.lines.line(def.end().to_u32().saturating_sub(1));
        let start = self.lines.line(def.start().to_u32());
        let def_line = def_line.unwrap_or(start);
        let first_line = (def.decorator_list.first()).map_or(def_line, |first| {
            self.lines.line(first.expression.start().to_u32())
        });
        let mut body = std::mem::take(&mut def.body);
        let mut yields = Yields::default();
        yields.visit_body(&body);
        def.body.extend(yields.0.then(bare_yield));
        let signature: Suite = std::iter::once(Stmt::FunctionDef(def.clone())).collect();
        let signature = digest(&[signature], self.source);
        let seen = self.seen.entry(qualname.clone()).or_default();
        let ordinal = std::mem::replace(seen, *seen + 1);
        let path = format!("{qualname}.<locals>.");
        let place = self.found.len();
        self.found.push(FunctionFingerprint {
            qualname,
            ordinal,
            is_overload: self.overload.decorates(def),
            first_line,
            def_line,
            end_line,
            signature,
            body: signature,
            executable_lines: Vec::new(),
        });
        let mut inner = Vec::new();
        self.take_bodies(&mut body, &mut Around::below(path), &mut inner);
        let mut hash = blake3::Hasher::new();
        for part in std::iter::once(digest(&[body], self.source)).chain(inner) {
            hash.update(part.as_bytes());
        }
        self.found[place].body = hash.finalize();
        self.found[place].body
    }
}

#[cfg(test)]
mod tests {
    use crate::{FunctionFingerprint, ModuleFingerprints, ModuleIdentity, analyze_module};
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn parts(source: &str) -> ModuleFingerprints {
        let module = parse_module(source).unwrap();
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, source, profile);
        let identity = ModuleIdentity {
            name: "mod",
            is_package: false,
            root_is_package: false,
        };
        crate::module_fingerprints(&module, source, &model, identity, profile)
    }

    /// The function with this name, the last one of several.
    fn function<'p>(parts: &'p ModuleFingerprints, name: &str) -> &'p FunctionFingerprint {
        let mut named = parts.functions.iter().filter(|f| f.qualname == name);
        named.next_back().unwrap()
    }

    #[test]
    fn a_function_has_the_name_and_the_lines_python_gives_it() {
        let source = "\
from typing import TYPE_CHECKING, overload
if TYPE_CHECKING:
    def never(): pass
class Outer:
    class Inner:
        @a
        # def
        @b
        async def m(
            self,
        ):
            '''doc'''
            def helper(): return 1
            class Local:
                def n(self): x
            return helper
    def m(self): x
if a:
    def f(): pass
elif b:
    def f(): x
else:
    def f(): pass
try:
    def f(): pass
except E:
    def f(): pass
finally:
    def f(): pass
def outer():
    global hoisted, Hoisted
    def hoisted(): x
    class Hoisted:
        def m(self): x
@overload
def o(x: int) -> int: ...
def o(x): return x
class Typed:
    if TYPE_CHECKING:
        def m(self): ...
        class Never:
            def m(self): ...
    else:
        @(
            a
        )
        def m(self): return 1
def silent(): global g
def told(): '''doc'''
";
        let found: Vec<String> = (parts(source).functions.iter())
            .map(|f| {
                let lines = (f.first_line, f.def_line, f.end_line, &f.executable_lines);
                let overload = if f.is_overload { " overload" } else { "" };
                format!("{} {}{overload} {lines:?}", f.qualname, f.ordinal)
            })
            .collect();
        let expected = [
            "Outer.Inner.m 0 (6, 9, 16, [13, 14, 15, 16])",
            "Outer.Inner.m.<locals>.helper 0 (13, 13, 13, [13])",
            "Outer.Inner.m.<locals>.Local.n 0 (15, 15, 15, [15])",
            "Outer.m 0 (17, 17, 17, [17])",
            "f 0 (19, 19, 19, [19])",
            "f 1 (21, 21, 21, [21])",
            "f 2 (23, 23, 23, [23])",
            "f 3 (25, 25, 25, [25])",
            "f 4 (27, 27, 27, [27])",
            "f 5 (29, 29, 29, [29])",
            "outer 0 (30, 30, 34, [32, 33, 34])",
            "hoisted 0 (32, 32, 32, [32])",
            "Hoisted.m 0 (34, 34, 34, [34])",
            "o 0 overload (35, 36, 36, [])",
            "o 1 (37, 37, 37, [37])",
            "Typed.m 0 (45, 47, 47, [47])",
            "silent 0 (48, 48, 48, [])",
            "told 0 (49, 49, 49, [])",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn a_line_belongs_to_the_code_that_runs_it() {
        let source = "\
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    import a
x: int
@a.b
def f(
    y=1,
):
    '''doc'''
    pass
    if y:
        return 1; pass
    else: pass

class C:
    z = 1
    def m(self): pass
    def n(
        self
    ):
        pass
    def o(self):
        '''doc'''
";
        let parts = parts(source);
        let lines = |name| function(&parts, name).executable_lines.as_slice();
        assert_eq!(lines("f"), [10, 11, 12, 13]);
        assert_eq!((lines("C.m"), lines("C.n")), (&[17][..], &[21][..]));
        assert!(lines("C.o").is_empty());
        assert_eq!(parts.top_level_lines, [1, 4, 5, 6, 15, 16, 17, 18, 22]);
    }

    #[test]
    fn an_edit_changes_the_hashes_of_the_code_around_it() {
        let source = "\
@d
def outer(x=1):
    def inner(y=1):
        return 1
    return inner
def other(): return 3
X = 4
";
        let before = parts(source);
        for (from, to, changed) in [
            ("return 1", "return 0", "module inner.body outer.body"),
            (
                "return 1",
                "yield 1",
                "module inner.signature inner.body outer.body",
            ),
            (
                "inner(y=1)",
                "inner(y=2)",
                "module inner.signature outer.body",
            ),
            ("return inner", "return 0", "module outer.body"),
            ("x=1", "x=2", "module top_level outer.signature"),
            ("@d", "@e", "module top_level outer.signature"),
            ("return 3", "return 0", "module other.body"),
            // What a call gives without running the body, or to whom a `yield` belongs.
            (
                "return 3",
                "yield 3",
                "module top_level other.signature other.body",
            ),
            (
                "return 3",
                "return [(yield) for x in y]",
                "module top_level other.signature other.body",
            ),
            ("return 3", "return lambda: (yield)", "module other.body"),
            (
                "return 3",
                "return lambda x=(yield): x",
                "module top_level other.signature other.body",
            ),
            // Which statements share a line, and a `pass`.
            ("\n        return 1", " return 1", "inner.body"),
            ("return 3", "\n    return 3", "other.body"),
            ("return 3", "return 3; pass", "other.body"),
            ("X = 4", "X = 4; pass", "top_level"),
            ("X = 4", "X = 5", "module top_level"),
            ("return 3", "'''doc'''; return (3) # why", ""),
            ("@d", "\n\n@d", ""),
        ] {
            let edited = source.replacen(from, to, 1);
            assert_ne!(edited, source, "{from}");
            let after = parts(&edited);
            let mut hashes = vec![
                ("module".to_owned(), before.module, after.module),
                ("top_level".to_owned(), before.top_level, after.top_level),
            ];
            for name in ["outer.<locals>.inner", "outer", "other"] {
                let (a, b) = (function(&before, name), function(&after, name));
                let short = name.trim_start_matches("outer.<locals>.");
                hashes.push((format!("{short}.signature"), a.signature, b.signature));
                hashes.push((format!("{short}.body"), a.body, b.body));
            }
            let found: Vec<String> = (hashes.into_iter())
                .filter(|(_, a, b)| a != b)
                .map(|(name, ..)| name)
                .collect();
            assert_eq!(found.join(" "), changed, "{from:?} to {to:?}");
        }
    }

    /// Three lines run in both, but the second is the `return` of the first `if` in one of them.
    #[test]
    fn functions_with_one_hash_have_the_same_statement_on_each_line() {
        let above = parts("def f(x, y):\n    if x: return 1\n    if y:\n        return 2\n");
        let below = parts("def f(x, y):\n    if x:\n        return 1\n    if y: return 2\n");
        let (above, below) = (function(&above, "f"), function(&below, "f"));
        assert_eq!(above.executable_lines, below.executable_lines);
        assert_ne!(above.body, below.body);
    }

    /// Python runs nothing of a generator that nobody iterates: only the code around it tells that a
    /// call gives one.
    #[test]
    fn the_code_around_a_function_tells_what_a_call_of_it_gives() {
        let of = |body: &str| parts(&format!("async def f(): {body}\nassert f()\n")).top_level;
        assert_eq!(of("yield 1"), of("yield 2"));
        assert_ne!(of("yield 1"), of("return 2"));
        let nested = "\n    @(yield)\n    def g(): pass";
        assert_eq!(of(nested), of("yield 1"));
        assert_eq!(of("\n    def g(): yield"), of("return 2"));
    }

    /// The indentation of a string is a part of it, that of the code around it is not.
    #[test]
    fn a_string_of_several_lines_counts_as_python_reads_it() {
        let source = "class C:\n    def f():\n        x = '''a\nb'''\n        return x\n";
        let of = |source: &str| function(&parts(source), "C.f").clone();
        let shifted = source.replace("class C:\n", "class C:\n\n    # why\n");
        assert_eq!(of(source).body, of(&shifted).body);
        assert_eq!(of(source).executable_lines, [3, 5]);
        assert_eq!(of(&shifted).executable_lines, [5, 7]);
        assert_eq!(of(source), of(&source.replace('\n', "\r\n")));
        assert_ne!(of(source).body, of(&source.replace("\nb", "\n b")).body);
    }
}
