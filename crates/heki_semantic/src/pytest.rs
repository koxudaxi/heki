//! Static pytest and unittest discovery over a parsed module and its [`SemanticModel`]:
//! `pytest_plugins`, markers (`pytestmark` and item decorators), fixtures (including fixed-port
//! detection), custom `pytest_addoption` CLI flags, test items (`pytest` conventions and
//! `unittest.TestCase` subclasses), Cartesian `parametrize` counts, and assertion presence.

use crate::SemanticModel;
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{
    self as ast, Decorator, Expr, Number, Stmt, StmtClassDef, StmtFunctionDef,
};
use heki_ast::{LineIndex, ParsedModule, Ranged};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

/// Naming patterns pytest uses to recognize test classes and functions (`python_classes` and
/// `python_functions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestConventions {
    pub python_classes: Vec<String>,
    pub python_functions: Vec<String>,
}

impl Default for PytestConventions {
    fn default() -> Self {
        Self {
            python_classes: vec!["Test".to_owned()],
            python_functions: vec!["test".to_owned()],
        }
    }
}

impl PytestConventions {
    pub fn matches_class(&self, name: &str) -> bool {
        self.python_classes
            .iter()
            .any(|pat| matches_pytest_name_pattern(pat, name))
    }

    pub fn matches_function(&self, name: &str) -> bool {
        self.python_functions
            .iter()
            .any(|pat| matches_pytest_name_pattern(pat, name))
    }
}

/// Match pytest's `fnmatch_ex`: a pattern with `*`, `?`, or `[` uses glob matching; a plain prefix
/// matches `name.starts_with(pat)`.
pub fn matches_pytest_name_pattern(pattern: &str, name: &str) -> bool {
    if !pattern.contains(['*', '?', '[']) {
        return name.starts_with(pattern);
    }
    fnmatch_simple(pattern.as_bytes(), name.as_bytes())
}

fn fnmatch_simple(pat: &[u8], text: &[u8]) -> bool {
    let (mut px, mut tx) = (0usize, 0usize);
    let (mut star_px, mut star_tx) = (None, 0usize);
    while tx < text.len() {
        if px < pat.len() && (pat[px] == b'?' || pat[px] == text[tx]) {
            px += 1;
            tx += 1;
        } else if px < pat.len() && pat[px] == b'*' {
            star_px = Some(px);
            px += 1;
            star_tx = tx;
        } else if let Some(sp) = star_px {
            px = sp + 1;
            star_tx += 1;
            tx = star_tx;
        } else {
            return false;
        }
    }
    while px < pat.len() && pat[px] == b'*' {
        px += 1;
    }
    px == pat.len()
}

/// Arity of a custom CLI flag discovered in `pytest_addoption`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomOptionArity {
    Flag,
    OneValue,
    OptionalValue,
    ZeroOrMore,
    OneOrMore,
    Exact(usize),
}

/// One custom CLI flag registered via `parser.addoption` / `group.addoption`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestCustomOption {
    pub flag: String,
    pub arity: CustomOptionArity,
}

/// A statically discovered `@pytest.fixture` definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestFixture {
    /// Effective fixture name (honoring `@pytest.fixture(name="...")`).
    pub name: String,
    pub function_name: String,
    /// `"function"`, `"class"`, `"module"`, `"package"`, or `"session"`.
    pub scope: String,
    pub autouse: bool,
    pub is_async: bool,
    pub first_line: u32,
    pub def_line: u32,
    /// Parameter dependencies and `@pytest.mark.usefixtures(...)` names.
    pub dependencies: Vec<String>,
    /// Explicit non-ephemeral TCP/UDP ports (`1..=65535`) passed to `.bind((host, port))` or
    /// `port=<int>` server constructors inside this fixture's AST.
    pub fixed_ports: Vec<u16>,
}

/// A statically discovered test function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestTestItem {
    /// Node path inside the file (`test_fn` or `TestSuite::Nested::test_method`).
    pub node_path: String,
    pub function_name: String,
    pub is_async: bool,
    pub is_unittest: bool,
    pub first_line: u32,
    pub def_line: u32,
    /// Expanded Cartesian case count from literal `@pytest.mark.parametrize` decorators (`>= 1`).
    pub static_cases: usize,
    /// True when any `@pytest.mark.parametrize` uses dynamic values or starred elements.
    pub has_dynamic_parametrize: bool,
    /// Literal parameter ID strings (`ids=[...]` or `pytest.param(..., id="...")`).
    pub parametrize_ids: Vec<String>,
    /// Marker names applied via module `pytestmark`, enclosing classes, or item decorators.
    pub marks: Vec<String>,
    /// Fixture names requested via parameters or `usefixtures`.
    pub fixtures: Vec<String>,
}

/// Static pytest & unittest summary of one Python module ([`SemanticModel::pytest_module`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PytestModule {
    /// Module names listed in top-level `pytest_plugins = ...` (`Assign` or `AnnAssign`).
    pub pytest_plugins: Vec<String>,
    /// Marker names unconditionally applied at module top level via `pytestmark = ...`.
    pub module_marks: Vec<String>,
    /// Every marker name referenced anywhere in the module (`pytestmark`, `@pytest.mark.<m>`,
    /// `pytest.param(..., marks=...)`), sorted. If a marker `M` is not in `all_marks` and no
    /// dynamic mark hook runs, no item in this module can carry `M`.
    pub all_marks: Vec<String>,
    /// Fixture names applied to the entire module via `pytestmark = pytest.mark.usefixtures(...)`.
    pub module_usefixtures: Vec<String>,
    /// Top-level `pytest_*` hook functions defined in this module (`pytest_addoption`,
    /// `pytest_collection_modifyitems`, `pytest_generate_tests`, `pytest_runtest_protocol`, ...).
    pub hooks: Vec<String>,
    /// True when the module defines `pytest_generate_tests`, `pytest_collection_modifyitems`,
    /// `pytest_collect_file`, calls `.add_marker(...)`, or builds top-level tests in a loop.
    pub has_dynamic_collection: bool,
    /// Custom CLI options discovered in `addoption` calls.
    pub custom_options: Vec<PytestCustomOption>,
    pub fixtures: Vec<PytestFixture>,
    pub tests: Vec<PytestTestItem>,
    /// True when the module contains an `assert` statement, a `unittest.TestCase` `self.assert*` /
    /// `self.fail*` call, or `pytest.raises` / `pytest.warns` / `pytest.deprecated_call` /
    /// `pytest.fail`.
    pub has_assertion: bool,
    /// Class and in-module base-class names whose identifiers participate in pytest `-k` matching.
    pub class_keywords: Vec<String>,
    /// True when a class in the module inherits from an unresolved external base (other than
    /// `object` or `unittest.TestCase`), whose transitive MRO names or methods are unknown here.
    pub has_external_class_bases: bool,
}

/// Kleene three-valued truth value for static file-level pytest `-m` and `-k` pruning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreeValued {
    True,
    False,
    Unknown,
}

impl ThreeValued {
    #[must_use]
    pub fn invert(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    #[must_use]
    pub fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    #[must_use]
    pub fn or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }
}

/// Parsed boolean filter expression for pytest `-m` and `-k` selection (`and`, `or`, `not`,
/// parentheses, and identifier/substring atoms).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PytestFilterExpr {
    Atom(String),
    Not(Box<PytestFilterExpr>),
    And(Box<PytestFilterExpr>, Box<PytestFilterExpr>),
    Or(Box<PytestFilterExpr>, Box<PytestFilterExpr>),
}

impl PytestFilterExpr {
    /// Parse a simple pytest `-m` / `-k` boolean expression. Returns `None` for empty inputs,
    /// unbalanced parentheses, or parametrized marker call syntax (`mark(arg=1)`), signaling the
    /// caller to skip static pruning.
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        let toks = tokenize_filter(trimmed)?;
        let mut p = FilterParser { toks, pos: 0 };
        let expr = p.parse_or()?;
        (p.pos == p.toks.len()).then_some(expr)
    }

    pub fn eval(&self, eval_atom: &impl Fn(&str) -> ThreeValued) -> ThreeValued {
        match self {
            Self::Atom(a) => eval_atom(a),
            Self::Not(inner) => inner.eval(eval_atom).invert(),
            Self::And(l, r) => l.eval(eval_atom).and(r.eval(eval_atom)),
            Self::Or(l, r) => l.eval(eval_atom).or(r.eval(eval_atom)),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum FilterTok {
    LParen,
    RParen,
    Not,
    And,
    Or,
    Atom(String),
}

fn tokenize_filter(input: &str) -> Option<Vec<FilterTok>> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '(' {
            // `mark(arg)` in `-m` calls a marker with arguments rather than grouping booleans.
            if matches!(out.last(), Some(FilterTok::Atom(_))) {
                return None;
            }
            out.push(FilterTok::LParen);
            i += 1;
            continue;
        }
        if c == ')' {
            out.push(FilterTok::RParen);
            i += 1;
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    s.push(chars[i]);
                } else if chars[i] == quote {
                    closed = true;
                    i += 1;
                    break;
                } else {
                    s.push(chars[i]);
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            out.push(FilterTok::Atom(s));
            continue;
        }
        let start = i;
        let mut bracket_depth = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '[' {
                bracket_depth += 1;
                i += 1;
                continue;
            }
            if ch == ']' {
                bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            if bracket_depth == 0 && (ch.is_whitespace() || matches!(ch, '(' | ')' | '\'' | '"')) {
                break;
            }
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();
        match word.as_str() {
            "not" | "NOT" => out.push(FilterTok::Not),
            "and" | "AND" => out.push(FilterTok::And),
            "or" | "OR" => out.push(FilterTok::Or),
            _ => out.push(FilterTok::Atom(word)),
        }
    }
    Some(out)
}

struct FilterParser {
    toks: Vec<FilterTok>,
    pos: usize,
}

impl FilterParser {
    fn parse_or(&mut self) -> Option<PytestFilterExpr> {
        let mut left = self.parse_and()?;
        while self.toks.get(self.pos) == Some(&FilterTok::Or) {
            self.pos += 1;
            left = PytestFilterExpr::Or(Box::new(left), Box::new(self.parse_and()?));
        }
        Some(left)
    }

    fn parse_and(&mut self) -> Option<PytestFilterExpr> {
        let mut left = self.parse_not()?;
        while self.toks.get(self.pos) == Some(&FilterTok::And) {
            self.pos += 1;
            left = PytestFilterExpr::And(Box::new(left), Box::new(self.parse_not()?));
        }
        Some(left)
    }

    fn parse_not(&mut self) -> Option<PytestFilterExpr> {
        if self.toks.get(self.pos) == Some(&FilterTok::Not) {
            self.pos += 1;
            return Some(PytestFilterExpr::Not(Box::new(self.parse_not()?)));
        }
        match self.toks.get(self.pos)?.clone() {
            FilterTok::LParen => {
                self.pos += 1;
                let inner = self.parse_or()?;
                (self.toks.get(self.pos) == Some(&FilterTok::RParen)).then(|| {
                    self.pos += 1;
                    inner
                })
            }
            FilterTok::Atom(s) => {
                self.pos += 1;
                Some(PytestFilterExpr::Atom(s))
            }
            _ => None,
        }
    }
}

impl PytestModule {
    /// Evaluate a `-m <expr>` marker expression over this module using three-valued Kleene logic.
    ///
    /// Pass `allow_absence_pruning = true` when no active `conftest.py` or plugin attaches markers
    /// dynamically outside the file: a marker absent from [`Self::all_marks`] then evaluates to
    /// [`ThreeValued::False`], pruning files for positive filters like `-m integration` as well as
    /// negative filters like `-m "not slow"`.
    pub fn eval_mark_expr(
        &self,
        expr: &PytestFilterExpr,
        allow_absence_pruning: bool,
    ) -> ThreeValued {
        if self.has_dynamic_collection {
            return ThreeValued::Unknown;
        }
        expr.eval(&|atom| {
            if self
                .module_marks
                .binary_search_by(|m| m.as_str().cmp(atom))
                .is_ok()
            {
                ThreeValued::True
            } else if allow_absence_pruning
                && self
                    .all_marks
                    .binary_search_by(|m| m.as_str().cmp(atom))
                    .is_err()
            {
                ThreeValued::False
            } else {
                ThreeValued::Unknown
            }
        })
    }

    /// Evaluate a `-k <expr>` keyword expression over this module (`rel_path` relative to rootdir)
    /// without matching comments, docstrings, imports, or function-body variables.
    ///
    /// Returns [`ThreeValued::False`] only when the module has no dynamic collection, no unresolved
    /// external base classes (whose MRO names or inherited test methods could match), and no
    /// parametrized test whose runtime-formatted value IDs could match the atom.
    pub fn eval_keyword_expr(&self, rel_path: &str, expr: &PytestFilterExpr) -> ThreeValued {
        let rel_low = rel_path.to_ascii_lowercase();
        let has_any_parametrize = self.tests.iter().any(|t| {
            t.static_cases > 1 || t.has_dynamic_parametrize || !t.parametrize_ids.is_empty()
        });
        expr.eval(&|atom| {
            let a_low = atom.to_ascii_lowercase();
            if rel_low.contains(&a_low)
                || self
                    .module_marks
                    .iter()
                    .any(|m| m.to_ascii_lowercase().contains(&a_low))
            {
                return ThreeValued::True;
            }
            if self.has_dynamic_collection || self.has_external_class_bases {
                return ThreeValued::Unknown;
            }
            let prefix = a_low.split_once('[').map_or(a_low.as_str(), |(p, _)| p);
            let matches_known = (!prefix.is_empty()
                && (rel_low.contains(prefix)
                    || self
                        .tests
                        .iter()
                        .any(|t| t.node_path.to_ascii_lowercase().contains(prefix))
                    || self
                        .all_marks
                        .iter()
                        .any(|m| m.to_ascii_lowercase().contains(prefix))
                    || self
                        .class_keywords
                        .iter()
                        .any(|c| c.to_ascii_lowercase().contains(prefix))))
                || self.tests.iter().any(|t| {
                    t.parametrize_ids
                        .iter()
                        .any(|id| id.to_ascii_lowercase().contains(&a_low))
                });
            if matches_known || has_any_parametrize {
                ThreeValued::Unknown
            } else {
                ThreeValued::False
            }
        })
    }
}

impl SemanticModel {
    /// Extract static pytest and unittest metadata from `module` with default pytest naming
    /// conventions (`Test*`, `test*`).
    pub fn pytest_module(&self, module: &ParsedModule, lines: &LineIndex) -> PytestModule {
        self.pytest_module_with(module, lines, &PytestConventions::default())
    }

    /// Extract static pytest and unittest metadata from `module` using `conventions`.
    pub fn pytest_module_with(
        &self,
        module: &ParsedModule,
        lines: &LineIndex,
        conventions: &PytestConventions,
    ) -> PytestModule {
        let unittest_classes = self.unittest_testcase_classes();
        let mut out = PytestModule::default();
        let mut all_marks_set = FxHashSet::default();
        let mut mod_marks_set = FxHashSet::default();

        for stmt in module.suite() {
            match stmt {
                Stmt::Assign(a) => {
                    if a.targets
                        .iter()
                        .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == "pytest_plugins"))
                    {
                        extend_string_list(&a.value, &mut out.pytest_plugins);
                    }
                    if a.targets
                        .iter()
                        .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == "pytestmark"))
                    {
                        collect_marks_and_usefixtures(
                            &a.value,
                            &mut mod_marks_set,
                            &mut out.module_usefixtures,
                        );
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let Some(ref val) = a.value
                        && let Expr::Name(n) = &*a.target
                    {
                        if n.id.as_str() == "pytest_plugins" {
                            extend_string_list(val, &mut out.pytest_plugins);
                        } else if n.id.as_str() == "pytestmark" {
                            collect_marks_and_usefixtures(
                                val,
                                &mut mod_marks_set,
                                &mut out.module_usefixtures,
                            );
                        }
                    }
                }
                Stmt::FunctionDef(f) => {
                    let fname = f.name.as_str();
                    if fname.starts_with("pytest_") {
                        out.hooks.push(fname.to_owned());
                        if matches!(
                            fname,
                            "pytest_generate_tests"
                                | "pytest_collection_modifyitems"
                                | "pytest_collect_file"
                        ) {
                            out.has_dynamic_collection = true;
                        }
                    }
                    if let Some(fix) = extract_fixture(module, stmt, f, lines) {
                        out.fixtures.push(fix);
                    } else if conventions.matches_function(fname) {
                        out.tests.push(build_test_item(
                            module,
                            stmt,
                            f,
                            fname.to_owned(),
                            false,
                            false,
                            lines,
                            &[],
                            &mod_marks_set,
                            &out.module_usefixtures,
                            &mut all_marks_set,
                        ));
                    }
                }
                Stmt::ClassDef(cls) => {
                    let is_ut = unittest_classes.contains(cls.name.as_str());
                    let is_test_cls = is_ut
                        || (conventions.matches_class(cls.name.as_str()) && !class_has_init(cls));
                    if is_test_cls {
                        collect_class_items(
                            module,
                            cls,
                            cls.name.as_str(),
                            is_ut,
                            &cls.decorator_list,
                            lines,
                            conventions,
                            &unittest_classes,
                            &mod_marks_set,
                            &out.module_usefixtures,
                            &mut all_marks_set,
                            &mut out.fixtures,
                            &mut out.tests,
                        );
                    }
                }
                Stmt::For(_) | Stmt::While(_) => {
                    out.has_dynamic_collection = true;
                }
                _ => {}
            }
        }

        all_marks_set.extend(mod_marks_set.iter().cloned());
        let mut scanner = BodyScanner {
            model: self,
            all_marks: &mut all_marks_set,
            custom_options: &mut out.custom_options,
            has_assertion: false,
            has_dynamic_mark: false,
        };
        scanner.visit_body(module.suite());
        out.has_assertion = scanner.has_assertion;
        out.has_dynamic_collection |= scanner.has_dynamic_mark;

        let mut mod_marks: Vec<String> = mod_marks_set.into_iter().collect();
        mod_marks.sort();
        out.module_marks = mod_marks;

        let mut all_marks: Vec<String> = all_marks_set.into_iter().collect();
        all_marks.sort();
        out.all_marks = all_marks;

        let local_class_names: FxHashSet<&str> =
            self.classes.iter().map(|c| c.name.as_str()).collect();
        let mut class_kw = FxHashSet::default();
        for cls in &self.classes {
            class_kw.insert(cls.name.clone());
            for base in &cls.bases {
                match base.as_deref() {
                    Some(
                        "object"
                        | "TestCase"
                        | "unittest.TestCase"
                        | "IsolatedAsyncioTestCase"
                        | "unittest.IsolatedAsyncioTestCase",
                    ) => {
                        class_kw.insert("TestCase".to_owned());
                    }
                    Some(b) if local_class_names.contains(b) => {
                        class_kw.insert(b.to_owned());
                    }
                    Some(_) | None => {
                        out.has_external_class_bases = true;
                    }
                }
            }
        }
        let mut class_keywords: Vec<String> = class_kw.into_iter().collect();
        class_keywords.sort();
        out.class_keywords = class_keywords;
        out
    }

    /// Names of classes in this module that inherit (directly or transitively within the module)
    /// from `unittest.TestCase` or `TestCase`.
    fn unittest_testcase_classes(&self) -> FxHashSet<&str> {
        let mut known_bases: FxHashSet<&str> =
            FxHashSet::from_iter(["unittest.TestCase", "unittest.IsolatedAsyncioTestCase"]);
        for imp in self.imports.iter().filter(|i| !i.in_type_checking) {
            if imp.is_from
                && imp
                    .module
                    .as_deref()
                    .is_some_and(|m| m == "unittest" || m.starts_with("unittest."))
                && matches!(
                    imp.imported_name.as_str(),
                    "TestCase" | "IsolatedAsyncioTestCase"
                )
            {
                known_bases.insert(imp.bound_name.as_str());
            }
        }
        let mut matched = FxHashSet::default();
        // Propagate across in-module base classes in a bounded pass.
        for _ in 0..self.classes.len().min(8) {
            let before = matched.len();
            for cls in &self.classes {
                let inherits = cls.bases.iter().flatten().any(|b| {
                    known_bases.contains(b.as_str())
                        || matched.contains(b.as_str())
                        || b.ends_with(".TestCase")
                        || b.ends_with(".IsolatedAsyncioTestCase")
                });
                if inherits {
                    matched.insert(cls.qualname.as_str());
                    matched.insert(cls.name.as_str());
                }
            }
            if matched.len() == before {
                break;
            }
        }
        matched
    }
}

fn class_has_init(cls: &StmtClassDef) -> bool {
    cls.body.iter().any(|s| {
        matches!(
            s,
            Stmt::FunctionDef(f) if matches!(f.name.as_str(), "__init__" | "__new__")
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn collect_class_items(
    module: &ParsedModule,
    cls: &StmtClassDef,
    qual_prefix: &str,
    is_unittest: bool,
    inherited_decorators: &[Decorator],
    lines: &LineIndex,
    conventions: &PytestConventions,
    unittest_classes: &FxHashSet<&str>,
    mod_marks: &FxHashSet<String>,
    mod_usefixtures: &[String],
    all_marks: &mut FxHashSet<String>,
    fixtures_out: &mut Vec<PytestFixture>,
    tests_out: &mut Vec<PytestTestItem>,
) {
    for stmt in &cls.body {
        match stmt {
            Stmt::FunctionDef(f) => {
                if let Some(fix) = extract_fixture(module, stmt, f, lines) {
                    fixtures_out.push(fix);
                } else {
                    let fname = f.name.as_str();
                    let is_test = if is_unittest {
                        fname.starts_with("test")
                    } else {
                        conventions.matches_function(fname)
                    };
                    if is_test {
                        let node_path = format!("{qual_prefix}::{fname}");
                        tests_out.push(build_test_item(
                            module,
                            stmt,
                            f,
                            node_path,
                            true,
                            is_unittest,
                            lines,
                            inherited_decorators,
                            mod_marks,
                            mod_usefixtures,
                            all_marks,
                        ));
                    }
                }
            }
            Stmt::ClassDef(nested) => {
                let nested_qual_dot = format!("{}.{}", qual_prefix.replace("::", "."), nested.name);
                let nested_ut = unittest_classes.contains(nested_qual_dot.as_str());
                if nested_ut
                    || (conventions.matches_class(nested.name.as_str()) && !class_has_init(nested))
                {
                    let mut decs = inherited_decorators.to_vec();
                    decs.extend(nested.decorator_list.iter().cloned());
                    let next_prefix = format!("{qual_prefix}::{}", nested.name);
                    collect_class_items(
                        module,
                        nested,
                        &next_prefix,
                        nested_ut,
                        &decs,
                        lines,
                        conventions,
                        unittest_classes,
                        mod_marks,
                        mod_usefixtures,
                        all_marks,
                        fixtures_out,
                        tests_out,
                    );
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_test_item(
    module: &ParsedModule,
    stmt: &Stmt,
    f: &StmtFunctionDef,
    node_path: String,
    in_class: bool,
    is_unittest: bool,
    lines: &LineIndex,
    class_decorators: &[Decorator],
    mod_marks: &FxHashSet<String>,
    mod_usefixtures: &[String],
    all_marks: &mut FxHashSet<String>,
) -> PytestTestItem {
    let first_line = lines.line(f.start().to_u32());
    let def_line = module
        .definition_keyword_line(stmt, lines)
        .unwrap_or(first_line);

    let mut marks_set = mod_marks.clone();
    let mut usefixtures = mod_usefixtures.to_vec();
    let mut static_cases = 1usize;
    let mut has_dynamic_parametrize = false;
    let mut parametrize_ids = Vec::new();
    let mut parametrized_args = FxHashSet::default();

    for dec in class_decorators.iter().chain(&f.decorator_list) {
        collect_marks_and_usefixtures(&dec.expression, &mut marks_set, &mut usefixtures);
        if let Some(pinfo) = inspect_parametrize(&dec.expression, all_marks) {
            if pinfo.is_dynamic {
                has_dynamic_parametrize = true;
            }
            if let Some(c) = pinfo.count {
                static_cases = static_cases.saturating_mul(c.max(1));
            }
            parametrize_ids.extend(pinfo.ids);
            for arg in pinfo.arg_names {
                parametrized_args.insert(arg);
            }
        }
    }

    all_marks.extend(marks_set.iter().cloned());
    let mut marks: Vec<String> = marks_set.into_iter().collect();
    marks.sort();

    let mut fixtures = Vec::new();
    if !is_unittest {
        for p in f
            .parameters
            .posonlyargs
            .iter()
            .chain(&f.parameters.args)
            .chain(&f.parameters.kwonlyargs)
        {
            let pname = p.parameter.name.as_str();
            if !(in_class && matches!(pname, "self" | "cls")) && !parametrized_args.contains(pname)
            {
                fixtures.push(pname.to_owned());
            }
        }
    }
    for uf in usefixtures {
        if !fixtures.contains(&uf) {
            fixtures.push(uf);
        }
    }

    PytestTestItem {
        node_path,
        function_name: f.name.to_string(),
        is_async: f.is_async,
        is_unittest,
        first_line,
        def_line,
        static_cases,
        has_dynamic_parametrize,
        parametrize_ids,
        marks,
        fixtures,
    }
}

struct ParametrizeInfo {
    arg_names: Vec<String>,
    count: Option<usize>,
    is_dynamic: bool,
    ids: Vec<String>,
}

fn parse_parametrize_argnames(expr: &Expr) -> Vec<String> {
    match expr {
        Expr::StringLiteral(s) => s
            .value
            .to_str()
            .split([',', ' '])
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect(),
        Expr::List(l) => l.elts.iter().filter_map(expr_as_str).collect(),
        Expr::Tuple(t) => t.elts.iter().filter_map(expr_as_str).collect(),
        _ => Vec::new(),
    }
}

fn inspect_parametrize(expr: &Expr, all_marks: &mut FxHashSet<String>) -> Option<ParametrizeInfo> {
    let Expr::Call(call) = expr else {
        return None;
    };
    if !callee_ends_with(&call.func, "parametrize") {
        return None;
    }
    let argnames_expr = call.arguments.find_argument_value("argnames", 0);
    let arg_names = argnames_expr
        .map(parse_parametrize_argnames)
        .unwrap_or_default();
    let argvalues = call.arguments.find_argument_value("argvalues", 1)?;

    let mut ids = Vec::new();
    let mut dynamic_ids = false;
    if let Some(ids_expr) = call.arguments.find_argument_value("ids", 3) {
        match ids_expr {
            Expr::List(l) => collect_literal_ids(&l.elts, &mut ids, &mut dynamic_ids),
            Expr::Tuple(t) => collect_literal_ids(&t.elts, &mut ids, &mut dynamic_ids),
            Expr::NoneLiteral(_) => {}
            _ => dynamic_ids = true,
        }
    }

    let (count, is_dynamic) = match argvalues {
        Expr::List(l) => inspect_param_elements(&l.elts, &mut ids, all_marks),
        Expr::Tuple(t) => inspect_param_elements(&t.elts, &mut ids, all_marks),
        Expr::Set(s) => inspect_param_elements(&s.elts, &mut ids, all_marks),
        _ => (None, true),
    };

    Some(ParametrizeInfo {
        arg_names,
        count,
        is_dynamic: is_dynamic || dynamic_ids,
        ids,
    })
}

fn collect_literal_ids(elts: &[Expr], out: &mut Vec<String>, is_dynamic: &mut bool) {
    for elt in elts {
        if let Some(s) = expr_as_str(elt) {
            out.push(s);
        } else if !elt.is_none_literal_expr() {
            *is_dynamic = true;
        }
    }
}

fn inspect_param_elements(
    elts: &[Expr],
    ids: &mut Vec<String>,
    all_marks: &mut FxHashSet<String>,
) -> (Option<usize>, bool) {
    let mut has_star = false;
    for elt in elts {
        if elt.is_starred_expr() {
            has_star = true;
        } else if let Expr::Call(call) = elt
            && callee_ends_with(&call.func, "param")
        {
            if let Some(kw) = call.arguments.find_keyword("id")
                && let Some(id_str) = expr_as_str(&kw.value)
            {
                ids.push(id_str);
            }
            if let Some(kw) = call.arguments.find_keyword("marks") {
                let mut ignore_uf = Vec::new();
                collect_marks_and_usefixtures(&kw.value, all_marks, &mut ignore_uf);
            }
        }
    }
    (Some(elts.len()), has_star)
}

fn extract_fixture(
    module: &ParsedModule,
    stmt: &Stmt,
    f: &StmtFunctionDef,
    lines: &LineIndex,
) -> Option<PytestFixture> {
    let first_line = lines.line(f.start().to_u32());
    let def_line = module
        .definition_keyword_line(stmt, lines)
        .unwrap_or(first_line);

    let mut is_fixture = false;
    let mut name = f.name.to_string();
    let mut scope = "function".to_owned();
    let mut autouse = false;
    let mut usefixtures = Vec::new();

    for dec in &f.decorator_list {
        let mut ignore_marks = FxHashSet::default();
        collect_marks_and_usefixtures(&dec.expression, &mut ignore_marks, &mut usefixtures);
        match &dec.expression {
            e if callee_ends_with(e, "fixture") => {
                is_fixture = true;
            }
            Expr::Call(call) if callee_ends_with(&call.func, "fixture") => {
                is_fixture = true;
                // `@pytest.fixture("session")` passes `scope` by position 0.
                if let Some(sc_expr) = call.arguments.find_argument_value("scope", 0)
                    && let Some(s) = expr_as_str(sc_expr)
                {
                    scope = s;
                }
                if let Some(au_expr) = call.arguments.find_argument_value("autouse", 2) {
                    autouse = match au_expr {
                        Expr::BooleanLiteral(b) => b.value,
                        Expr::NoneLiteral(_) => false,
                        _ => true,
                    };
                }
                if let Some(nm_expr) = call.arguments.find_argument_value("name", 4)
                    && let Some(n) = expr_as_str(nm_expr)
                {
                    name = n;
                }
            }
            _ => {}
        }
    }
    if !is_fixture {
        return None;
    }

    let mut dependencies = Vec::new();
    for p in f
        .parameters
        .posonlyargs
        .iter()
        .chain(&f.parameters.args)
        .chain(&f.parameters.kwonlyargs)
    {
        let pname = p.parameter.name.as_str();
        if !matches!(pname, "self" | "cls") {
            dependencies.push(pname.to_owned());
        }
    }
    for uf in usefixtures {
        if !dependencies.contains(&uf) {
            dependencies.push(uf);
        }
    }

    let mut port_finder = FixedPortFinder::default();
    port_finder.visit_body(&f.body);
    port_finder.ports.sort_unstable();
    port_finder.ports.dedup();

    Some(PytestFixture {
        name,
        function_name: f.name.to_string(),
        scope,
        autouse,
        is_async: f.is_async,
        first_line,
        def_line,
        dependencies,
        fixed_ports: port_finder.ports,
    })
}

#[derive(Default)]
struct FixedPortFinder {
    ports: Vec<u16>,
}

impl FixedPortFinder {
    fn record_port_expr(&mut self, expr: &Expr) {
        if let Expr::NumberLiteral(num) = expr
            && let Number::Int(i) = &num.value
            && let Some(p) = i.as_u64()
            && (1..=65535).contains(&p)
        {
            self.ports.push(p as u16);
        }
    }
}

impl<'a> Visitor<'a> for FixedPortFinder {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr {
            for kw in &call.arguments.keywords {
                if kw.arg.as_deref() == Some("port") {
                    self.record_port_expr(&kw.value);
                }
            }
            let is_addr_call = match &*call.func {
                Expr::Attribute(a) => matches!(
                    a.attr.as_str(),
                    "bind" | "create_server" | "HTTPServer" | "TCPServer" | "ThreadingHTTPServer"
                ),
                Expr::Name(n) => matches!(
                    n.id.as_str(),
                    "HTTPServer" | "TCPServer" | "ThreadingHTTPServer" | "UDPServer"
                ),
                _ => false,
            };
            if is_addr_call {
                for arg in &call.arguments.args {
                    match arg {
                        Expr::Tuple(t) if t.elts.len() >= 2 => self.record_port_expr(&t.elts[1]),
                        Expr::List(l) if l.elts.len() >= 2 => self.record_port_expr(&l.elts[1]),
                        _ => {}
                    }
                }
            }
        }
        visitor::walk_expr(self, expr);
    }
}

fn collect_marks_and_usefixtures(
    expr: &Expr,
    marks: &mut FxHashSet<String>,
    usefixtures: &mut Vec<String>,
) {
    match expr {
        Expr::Attribute(attr) => {
            if let Expr::Attribute(inner) = &*attr.value
                && inner.attr.as_str() == "mark"
            {
                marks.insert(attr.attr.to_string());
            }
        }
        Expr::Call(call) => {
            if callee_ends_with(&call.func, "usefixtures") {
                for arg in &call.arguments.args {
                    if let Some(s) = expr_as_str(arg) {
                        usefixtures.push(s);
                    }
                }
            }
            collect_marks_and_usefixtures(&call.func, marks, usefixtures);
        }
        Expr::List(l) => {
            for elt in &l.elts {
                collect_marks_and_usefixtures(elt, marks, usefixtures);
            }
        }
        Expr::Tuple(t) => {
            for elt in &t.elts {
                collect_marks_and_usefixtures(elt, marks, usefixtures);
            }
        }
        Expr::Set(s) => {
            for elt in &s.elts {
                collect_marks_and_usefixtures(elt, marks, usefixtures);
            }
        }
        _ => {}
    }
}

struct BodyScanner<'a> {
    model: &'a SemanticModel,
    all_marks: &'a mut FxHashSet<String>,
    custom_options: &'a mut Vec<PytestCustomOption>,
    has_assertion: bool,
    has_dynamic_mark: bool,
}

impl<'a> Visitor<'a> for BodyScanner<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.model.in_type_checking(stmt.start().to_u32()) {
            return;
        }
        if matches!(stmt, Stmt::Assert(_)) {
            self.has_assertion = true;
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Attribute(attr) => {
                if let Expr::Attribute(inner) = &*attr.value
                    && inner.attr.as_str() == "mark"
                {
                    self.all_marks.insert(attr.attr.to_string());
                }
            }
            Expr::Call(call) => {
                if let Expr::Attribute(attr) = &*call.func {
                    let m = attr.attr.as_str();
                    if m == "add_marker" {
                        self.has_dynamic_mark = true;
                    } else if matches!(
                        m,
                        "addoption" | "addargument" | "add_option" | "add_argument"
                    ) {
                        record_addoption_call(call, self.custom_options);
                    } else if (m.starts_with("assert") && m != "assert")
                        || matches!(
                            m,
                            "fail"
                                | "failIf"
                                | "failUnless"
                                | "raises"
                                | "warns"
                                | "deprecated_call"
                        )
                    {
                        self.has_assertion = true;
                    }
                } else if let Expr::Name(n) = &*call.func
                    && matches!(
                        n.id.as_str(),
                        "raises" | "warns" | "deprecated_call" | "fail"
                    )
                {
                    self.has_assertion = true;
                }
            }
            _ => {}
        }
        visitor::walk_expr(self, expr);
    }
}

fn record_addoption_call(call: &ast::ExprCall, out: &mut Vec<PytestCustomOption>) {
    let mut names = Vec::new();
    for arg in &call.arguments.args {
        if let Some(s) = expr_as_str(arg)
            && s.starts_with('-')
        {
            names.push(s);
        } else {
            break;
        }
    }
    if names.is_empty() {
        return;
    }

    let mut action_str = None;
    let mut bool_opt = false;
    let mut nargs_override = None;
    for kw in &call.arguments.keywords {
        match kw.arg.as_deref() {
            Some("action") => {
                if callee_ends_with(&kw.value, "BooleanOptionalAction") {
                    bool_opt = true;
                } else {
                    action_str = expr_as_str(&kw.value);
                }
            }
            Some("nargs") => {
                if let Some(ns) = expr_as_str(&kw.value) {
                    nargs_override = match ns.as_str() {
                        "?" => Some(CustomOptionArity::OptionalValue),
                        "*" => Some(CustomOptionArity::ZeroOrMore),
                        "+" => Some(CustomOptionArity::OneOrMore),
                        _ => None,
                    };
                } else if let Expr::NumberLiteral(num) = &kw.value
                    && let Number::Int(iv) = &num.value
                    && let Some(n) = iv.as_usize()
                {
                    nargs_override = Some(if n == 0 {
                        CustomOptionArity::Flag
                    } else {
                        CustomOptionArity::Exact(n)
                    });
                }
            }
            _ => {}
        }
    }

    let push_opt = |out: &mut Vec<PytestCustomOption>, flag: String, arity: CustomOptionArity| {
        if let Some(existing) = out.iter_mut().find(|o| o.flag == flag) {
            existing.arity = arity;
        } else {
            out.push(PytestCustomOption { flag, arity });
        }
    };

    if bool_opt {
        for name in names {
            push_opt(out, name.clone(), CustomOptionArity::Flag);
            if let Some(rest) = name.strip_prefix("--") {
                push_opt(out, format!("--no-{rest}"), CustomOptionArity::Flag);
            }
        }
        return;
    }

    let arity = nargs_override.unwrap_or(match action_str.as_deref() {
        Some("store_true" | "store_false" | "store_const" | "append_const" | "count") => {
            CustomOptionArity::Flag
        }
        _ => CustomOptionArity::OneValue,
    });
    for name in names {
        push_opt(out, name, arity);
    }
}

fn callee_ends_with(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(n) => n.id.as_str() == name,
        Expr::Attribute(a) => a.attr.as_str() == name,
        _ => false,
    }
}

fn expr_as_str(expr: &Expr) -> Option<String> {
    match expr {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        _ => None,
    }
}

fn extend_string_list(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::StringLiteral(s) => out.push(s.value.to_str().to_owned()),
        Expr::List(l) => out.extend(l.elts.iter().filter_map(expr_as_str)),
        Expr::Tuple(t) => out.extend(t.elts.iter().filter_map(expr_as_str)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze_module;
    use heki_ast::parse_module;
    use heki_env::{PythonVersion, RuntimeProfile};

    fn inspect(source: &str) -> PytestModule {
        let module = parse_module(source).unwrap();
        let lines = LineIndex::from_source(source);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        analyze_module(&module, source, profile).pytest_module(&module, &lines)
    }

    #[test]
    fn discovers_unittest_subclasses_positional_fixture_scopes_ports_and_marks() {
        let source = "\
import unittest
import pytest

pytest_plugins: list[str] = [\"tests.fixtures.db\"]
pytestmark = [pytest.mark.integration, pytest.mark.usefixtures(\"seed_db\")]

@pytest.fixture(\"session\", name=\"http_srv\")
def start_server():
    # timeout = 5000 in comment and variable below must NOT be mistaken for a fixed port
    timeout = 5000
    sock.bind((\"127.0.0.1\", 8089))
    return timeout

class WidgetChecks(unittest.TestCase):
    def __init__(self, *args):
        super().__init__(*args)

    def test_equality(self):
        self.assertEqual(1, 1)

@pytest.mark.parametrize(\"a, b\", [pytest.param(1, 2, id=\"one\", marks=pytest.mark.fast), (3, 4)])
def test_math(a, b, http_srv):
    with pytest.raises(ZeroDivisionError):
        _ = a / 0
";
        let m = inspect(source);
        assert_eq!(m.pytest_plugins, vec!["tests.fixtures.db"]);
        // pytest attaches `usefixtures` and `parametrize` as real markers selectable by `-m`.
        assert_eq!(m.module_marks, vec!["integration", "usefixtures"]);
        assert_eq!(
            m.all_marks,
            vec!["fast", "integration", "parametrize", "usefixtures"]
        );
        assert_eq!(m.module_usefixtures, vec!["seed_db"]);
        assert!(m.has_assertion);

        assert_eq!(m.fixtures.len(), 1);
        let fix = &m.fixtures[0];
        assert_eq!(fix.name, "http_srv");
        assert_eq!(fix.scope, "session");
        assert_eq!(
            fix.fixed_ports,
            vec![8089],
            "must extract only bind/port= numbers"
        );

        assert_eq!(m.tests.len(), 2);
        assert_eq!(m.tests[0].node_path, "WidgetChecks::test_equality");
        assert!(m.tests[0].is_unittest);

        let t2 = &m.tests[1];
        assert_eq!(t2.node_path, "test_math");
        assert_eq!(t2.static_cases, 2);
        assert_eq!(t2.parametrize_ids, vec!["one"]);
        assert_eq!(t2.fixtures, vec!["http_srv", "seed_db"]);
    }

    #[test]
    fn kleene_mark_and_keyword_pruning_handle_positive_marks_and_ignore_comments() {
        let source = "\
import pytest
# Comment mentions database and slow_gpu, and body imports auth_helper:
from app.auth_helper import check

@pytest.mark.unit
def test_login():
    database_url = \"sqlite://\"
    assert check(database_url)
";
        let m = inspect(source);
        let pos_mark = PytestFilterExpr::parse("slow_gpu").unwrap();
        assert_eq!(m.eval_mark_expr(&pos_mark, true), ThreeValued::False);
        assert_eq!(m.eval_mark_expr(&pos_mark, false), ThreeValued::Unknown);

        let present_mark = PytestFilterExpr::parse("unit and not slow_gpu").unwrap();
        assert_eq!(m.eval_mark_expr(&present_mark, true), ThreeValued::Unknown);

        let kw_comment = PytestFilterExpr::parse("database or auth_helper").unwrap();
        assert_eq!(
            m.eval_keyword_expr("tests/test_accounts.py", &kw_comment),
            ThreeValued::False,
            "comments, imports, and local variables must not block -k pruning"
        );

        let kw_match = PytestFilterExpr::parse("login or unit").unwrap();
        assert_eq!(
            m.eval_keyword_expr("tests/test_accounts.py", &kw_match),
            ThreeValued::Unknown
        );

        let kw_file = PytestFilterExpr::parse("not accounts").unwrap();
        assert_eq!(
            m.eval_keyword_expr("tests/test_accounts.py", &kw_file),
            ThreeValued::False
        );

        let param_cls = inspect(
            "import pytest\nclass TestAccountSuite:\n    @pytest.mark.parametrize('v', [1], ids=['cid'])\n    def test_p(self, v):\n        assert v\n",
        );
        let kw_bracket = PytestFilterExpr::parse("cid or [cid]").unwrap();
        assert_eq!(
            param_cls.eval_keyword_expr("tests/test_p.py", &kw_bracket),
            ThreeValued::Unknown
        );
    }

    #[test]
    fn covers_glob_conventions_filter_grammar_addoption_and_nested_classes() {
        let conv = PytestConventions {
            python_classes: vec!["*Suite".to_owned(), "Spec?Box".to_owned()],
            python_functions: vec!["check_*".to_owned(), "*_it".to_owned()],
        };
        assert!(conv.matches_class("AuthSuite"));
        assert!(conv.matches_class("Spec1Box"));
        assert!(!conv.matches_class("PlainHelper"));
        assert!(conv.matches_function("check_token"));
        assert!(conv.matches_function("verify_it"));
        assert!(!conv.matches_function("helper"));
        assert!(matches_pytest_name_pattern("a*b*", "axby"));
        assert!(matches_pytest_name_pattern("a*", "a"));

        assert_eq!(ThreeValued::Unknown.invert(), ThreeValued::Unknown);
        assert_eq!(ThreeValued::True.and(ThreeValued::True), ThreeValued::True);
        assert_eq!(
            ThreeValued::False.and(ThreeValued::True),
            ThreeValued::False
        );
        assert_eq!(
            ThreeValued::True.and(ThreeValued::Unknown),
            ThreeValued::Unknown
        );
        assert_eq!(ThreeValued::True.or(ThreeValued::False), ThreeValued::True);
        assert_eq!(
            ThreeValued::False.or(ThreeValued::False),
            ThreeValued::False
        );

        assert!(PytestFilterExpr::parse("   ").is_none());
        assert!(PytestFilterExpr::parse("mark(arg=1)").is_none());
        assert!(PytestFilterExpr::parse("\"unclosed").is_none());
        assert!(PytestFilterExpr::parse("(a and b").is_none());
        assert!(PytestFilterExpr::parse(")").is_none());
        assert!(PytestFilterExpr::parse("a )").is_none());
        let complex = PytestFilterExpr::parse("(a and \"b\\\"c\") or not case[1, 2]").unwrap();
        assert_eq!(
            complex.eval(&|atom| {
                if atom == "b\"c" || atom == "a" {
                    ThreeValued::True
                } else {
                    ThreeValued::False
                }
            }),
            ThreeValued::True
        );

        let src = "\
from typing import TYPE_CHECKING
from unittest import IsolatedAsyncioTestCase
import argparse
import pytest

if TYPE_CHECKING:
    pytest_plugins = \"ignored\"

pytest_plugins = (\"tests.single_plugin\",)
pytest_plugins = DYN_PLUGINS
pytest_plugins = \"tests.extra_plugin\"
OTHER_ANN: int = 1
BARE_ANN: int
pytestmark: object = (pytest.mark.suite_top, {pytest.mark.extra_set})

def pytest_addoption(parser):
    parser.addoption()
    parser.addoption(123)
    parser.addoption(\"--flag\", action=\"store_true\", other=1)
    parser.addoption(\"--flag\", action=\"count\")
    parser.addoption(\"-c\", \"--color\", action=argparse.BooleanOptionalAction)
    parser.addoption(\"--opt-q\", nargs=\"?\")
    parser.addoption(\"--opt-star\", nargs=\"*\")
    parser.addoption(\"--opt-plus\", nargs=\"+\")
    parser.addoption(\"--opt-bad\", nargs=\"invalid\")
    parser.addoption(\"--opt-dyn\", nargs=DYN_NARGS)
    parser.addoption(\"--opt-zero\", nargs=0)
    parser.addoption(\"--opt-two\", nargs=2)

def pytest_collection_modifyitems(items):
    for item in items:
        item.add_marker(pytest.mark.dynamic)

class LocalBase:
    pass

class AsyncChecks(IsolatedAsyncioTestCase, LocalBase):
    async def test_coro(self):
        raises(ValueError)

class OuterSuite:
    SUITE_TAG = 1
    @pytest.fixture
    @pytest.mark.usefixtures(\"cls_dep\", \"req_a\", DYN_FIX)
    def helper_fix(self, req_a):
        HTTPServer([\"127.0.0.1\", 9100], Handler)
        HTTPServer(\"unix.sock\", Handler)
        Server(port=0)
        Server(port=DYN_PORT)
        Server(port=9101)
        (get_factory())(1)
        return req_a

    class NonTestInner:
        pass

    class InnerSuite:
        @pytest.mark.usefixtures(\"extra_fix\")
        @pytest.mark.parametrize([\"x\"], (pytest.param(1, id=DYN_ID), 2), ids=[\"i1\", None, make_id()])
        @pytest.mark.parametrize((\"y\",), {3, *REST}, ids=(\"t1\",))
        @pytest.mark.parametrize(123, DYN_VALS, ids=None)
        @pytest.mark.parametrize(\"z\", [1], ids=DYN_IDS)
        @not_parametrize()
        def check_nested(self, x, y, z, extra_fix):
            assert x

class IgnoredWithInitSuite:
    def __init__(self):
        pass
    def check_skipped(self):
        assert True

@pytest.fixture(autouse=True)
def auto_true():
    pass

@pytest.fixture(autouse=None)
def auto_none():
    pass

@pytest.fixture(autouse=DYNAMIC_FLAG)
def auto_dyn():
    pass

for _ in range(1):
    pass
";
        let module = parse_module(src).unwrap();
        let lines = LineIndex::from_source(src);
        let profile = RuntimeProfile::from(PythonVersion::PY315);
        let model = analyze_module(&module, src, profile);
        let pm = model.pytest_module_with(&module, &lines, &conv);
        assert!(pm.has_dynamic_collection);
        assert!(pm.has_assertion);
        assert_eq!(
            pm.pytest_plugins,
            vec!["tests.single_plugin", "tests.extra_plugin"]
        );
        assert!(pm.custom_options.iter().any(|o| o.flag == "--no-color"));
        assert!(
            pm.custom_options
                .iter()
                .any(|o| o.flag == "--opt-two" && o.arity == CustomOptionArity::Exact(2))
        );
        assert!(
            pm.tests
                .iter()
                .any(|t| t.node_path == "OuterSuite::InnerSuite::check_nested"
                    && t.has_dynamic_parametrize)
        );
        let cls_fix = pm.fixtures.iter().find(|f| f.name == "helper_fix").unwrap();
        assert_eq!(cls_fix.fixed_ports, vec![9100, 9101]);
        assert_eq!(cls_fix.dependencies, vec!["req_a", "cls_dep"]);

        // Dynamic collection returns `Unknown` for `-m` and non-trivially-true `-k`.
        let f_mark = PytestFilterExpr::parse("suite_top").unwrap();
        assert_eq!(pm.eval_mark_expr(&f_mark, true), ThreeValued::Unknown);
        let f_kw = PytestFilterExpr::parse("nonexistent_xyz").unwrap();
        assert_eq!(
            pm.eval_keyword_expr("tests/s.py", &f_kw),
            ThreeValued::Unknown
        );

        // Static module with module-level mark returns `True` on `-m` and `Unknown` on external base.
        let ext_src = "\
import pytest
pytestmark = pytest.mark.smoke
class SubSuite(ExternalMixin):
    def check_one(self):
        assert True
";
        let em = parse_module(ext_src).unwrap();
        let el = LineIndex::from_source(ext_src);
        let ep = analyze_module(&em, ext_src, profile).pytest_module_with(&em, &el, &conv);
        assert!(ep.has_external_class_bases);
        let smoke = PytestFilterExpr::parse("smoke").unwrap();
        assert_eq!(ep.eval_mark_expr(&smoke, true), ThreeValued::True);
        assert_eq!(
            ep.eval_keyword_expr("tests/e.py", &f_kw),
            ThreeValued::Unknown
        );
    }
}
