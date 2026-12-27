//! The SQL a DB-API call runs, as far as the code fixes it: `EFF103` counts no query where a
//! schema or setting statement runs (it still blocks).

use super::Extractor;
use crate::resolver::{Callee, literal_strings};
use heki_ir::{BinOpKind, BuiltinKind, InstKind, ModuleConstants, ParamInfo, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::Arc;

/// DB-API (PEP 249) methods, and SQLAlchemy's `exec_driver_sql`, whose first argument is the
/// statement they run.
const SQL_EXECUTORS: &[&str] = &["execute", "executemany", "executescript", "exec_driver_sql"];

/// Leading keywords of statements that change a schema or a connection setting.
const DDL_KEYWORDS: &[&str] = &["CREATE", "ALTER", "DROP", "PRAGMA"];

/// SQLite pragmas that read or set an option of the connection itself, without touching the
/// database file (`PRAGMA busy_timeout = 5000`).
const CONNECTION_PRAGMAS: &[&str] = &[
    "automatic_index",
    "busy_timeout",
    "cache_size",
    "cache_spill",
    "case_sensitive_like",
    "defer_foreign_keys",
    "foreign_keys",
    "query_only",
    "recursive_triggers",
    "synchronous",
    "temp_store",
    "trusted_schema",
];

/// Constructors of a SQLAlchemy statement from its text (`text("CREATE TABLE ...")`).
const SQL_TEXT_CONSTRUCTORS: &[&str] = &[
    "sqlalchemy.text",
    "sqlalchemy.sql.text",
    "sqlalchemy.sql.expression.text",
];

/// `str` methods whose result starts with the words their receiver starts with, in another case
/// or without the leading blanks.
const SAME_WORDS: &[&str] = &["strip", "lstrip", "rstrip", "upper", "lower", "casefold"];

/// The longest chain of steps the walk follows from a statement to the texts it is built from:
/// a string concatenated from more parts is not followed, so a generated one cannot exhaust the
/// stack.
const MAX_DEPTH: u32 = 64;

/// What the code fixes of one text a statement may be.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Text {
    /// The whole text.
    Whole(Arc<str>),
    /// How the text starts: a literal followed by values only known at run time (`f"ALTER
    /// TABLE {name}"`, `"DROP TABLE %s" % name`).
    Head(Arc<str>),
}

impl Text {
    /// The statement is DDL or a setting: its first word is a [`DDL_KEYWORDS`] keyword. A
    /// blank text runs no statement either. The first word of a head counts only when the head
    /// goes on past it (`CREATE{kind}` may be `CREATED`).
    fn is_ddl(&self) -> bool {
        let (text, whole) = match self {
            Text::Whole(t) => (t.trim_start(), true),
            Text::Head(h) => (h.trim_start(), false),
        };
        if whole && text.is_empty() {
            return true;
        }
        let word = match text.find(|c: char| !c.is_ascii_alphabetic()) {
            Some(end) => &text[..end],
            None if whole => text,
            None => return false,
        };
        DDL_KEYWORDS.iter().any(|k| word.eq_ignore_ascii_case(k))
    }

    /// The statement reads or sets an option of the connection ([`CONNECTION_PRAGMAS`]): the
    /// pragma's name is fixed (a head names it when something follows it).
    fn is_connection_setting(&self) -> bool {
        let (text, whole) = match self {
            Text::Whole(t) => (t.trim_start(), true),
            Text::Head(h) => (h.trim_start(), false),
        };
        let Some(rest) = text
            .get(..6)
            .filter(|w| w.eq_ignore_ascii_case("PRAGMA"))
            .map(|_| text[6..].trim_start())
        else {
            return false;
        };
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        let name = match end {
            Some(end) => &rest[..end],
            None if whole => rest,
            None => return false,
        };
        CONNECTION_PRAGMAS
            .iter()
            .any(|p| name.eq_ignore_ascii_case(p))
    }

    /// The text, or how it starts.
    pub(super) fn text(&self) -> &str {
        match self {
            Text::Whole(t) | Text::Head(t) => t,
        }
    }

    /// The whole text: `None` for a head.
    pub(super) fn whole(self) -> Option<Arc<str>> {
        match self {
            Text::Whole(t) => Some(t),
            Text::Head(_) => None,
        }
    }

    /// The same text as the head of a longer one.
    fn into_head(self) -> Text {
        match self {
            Text::Whole(t) | Text::Head(t) => Text::Head(t),
        }
    }
}

/// The state of one walk from a statement ([`Extractor::statement_texts`]).
#[derive(Default)]
pub(super) struct Walk {
    /// Whether only the texts the value holds exactly count: a `str` method that changes the
    /// case or the blanks gives no text then. A SQL keyword matches in any case; a module name
    /// does not.
    exact: bool,
    /// The phis the steps of the walk under way merge.
    merging: FxHashSet<VarId>,
    /// The steps from the statement to the value the walk is at.
    depth: u32,
    /// The answer for each value the walk has decided: a value reached again along another
    /// path (`sql = sql.upper() if flag else sql.lower()`) is decided once.
    decided: FxHashMap<VarId, Option<Vec<Text>>>,
}

impl Walk {
    /// A walk taking only the texts the value holds exactly ([`Self::exact`]).
    pub(super) fn exact() -> Self {
        Self {
            exact: true,
            ..Self::default()
        }
    }

    /// `step` one step further from the statement, unless that passes [`MAX_DEPTH`].
    fn deeper<T>(&mut self, step: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let out = step(self);
        self.depth -= 1;
        out
    }
}

/// Whether `symbol` is a SQL statement executor whose first positional argument is SQL text
/// (excluding non-SQL `execute` methods such as Redis pipelines or PostgREST builders).
fn is_sql_executor(symbol: &str) -> bool {
    let method = symbol.rsplit('.').next().unwrap_or(symbol);
    SQL_EXECUTORS.contains(&method)
        && !symbol.starts_with("redis.")
        && !symbol.starts_with("postgrest.")
        || symbol.starts_with("duckdb.") && matches!(method, "sql" | "query" | "from_query")
}

impl Extractor<'_> {
    /// Whether `v` is known to hold only DDL or setting statements (`CREATE`, `ALTER`, `DROP`,
    /// `PRAGMA`), memoized per IR variable.
    pub(super) fn is_ddl_var(&self, v: VarId) -> bool {
        if let Some(&cached) = self.ddl_cache.borrow().get(&v) {
            return cached;
        }
        let is_ddl = self
            .statement_texts(v, &mut Walk::default())
            .is_some_and(|texts| texts.iter().all(Text::is_ddl));
        self.ddl_cache.borrow_mut().insert(v, is_ddl);
        is_ddl
    }

    /// The parameter of the current function passed directly as the SQL statement to a DB-API
    /// executor (`def run(conn, sql): conn.execute(sql)`), when `DbQuery` is in `effects`.
    pub(super) fn sql_statement_param(
        &self,
        symbol: &str,
        statement: Option<VarId>,
        effects: &heki_ir::small::SmallSet<heki_kb::ExecEffectKind>,
    ) -> Option<u8> {
        if !effects.contains(&heki_kb::ExecEffectKind::DbQuery) || !is_sql_executor(symbol) {
            return None;
        }
        statement.and_then(|v| self.own_param(v))
    }

    /// Add `ValueTest::NotDdl` input/given guards and clear unconditional `DbQuery` when a
    /// DB-API executor takes parameter `param` directly as its SQL statement. A statement that is
    /// no DDL is certainly a query only where the call sends every other one.
    pub(super) fn apply_sql_param_guards(
        &self,
        param: u8,
        complete: bool,
        by_value: &mut Vec<(heki_kb::ExecEffectKind, crate::InputGuard)>,
        unconditional: &mut u32,
        given: &mut Vec<(heki_kb::ExecEffectKind, u8, crate::ValueTest)>,
    ) {
        by_value.push((
            heki_kb::ExecEffectKind::DbQuery,
            crate::InputGuard {
                subject: crate::GuardSubject { param, attr: None },
                test: crate::GuardTest::Value(Box::new(crate::ValueTest::NotDdl)),
                holds: true,
            },
        ));
        let query = crate::effect_bit(heki_kb::ExecEffectKind::DbQuery);
        let sends = *unconditional & query != 0;
        *unconditional &= !query;
        if sends && complete {
            given.push((
                heki_kb::ExecEffectKind::DbQuery,
                param,
                crate::ValueTest::NotDdl,
            ));
        }
    }

    /// A flag of the catalog call that only `False` switches off (`Executor.shutdown(wait=...)`,
    /// `Lock.acquire(blocking=...)`), passed on from a parameter of this function.
    pub(super) fn forwarded_flag<'e>(
        &self,
        entry: &'e heki_kb::EcosystemEntry,
        passed: super::Passed<'_>,
    ) -> Option<(&'e [heki_kb::ExecEffectKind], u8)> {
        entry.cases.iter().find_map(|c| {
            if c.equals != Some(heki_kb::ArgLiteral::Bool(false)) {
                return None;
            }
            let v = passed.var((c.arg, c.param.as_deref()))?;
            let (p, None) = self.param_alias.get(&v)? else {
                return None;
            };
            Some((c.effects.as_deref()?, *p))
        })
    }

    /// A project class object held by `var` (`Child.build()`, `Child.helper()`).
    pub(super) fn project_class_var(&self, var: VarId) -> Option<&str> {
        match self.val(var)? {
            crate::resolver::Val::Ref(c) | crate::resolver::Val::Class(c)
                if self.cx.project.is_project_class(c) =>
            {
                Some(c.as_str())
            }
            _ => None,
        }
    }

    /// The argument a statement executor takes its statement from, the first or the one passed
    /// by the name `entry` gives the first parameter, and whether the call of `symbol` runs a
    /// schema or setting statement (`cur.execute("CREATE TABLE IF NOT EXISTS ...")`): it is a
    /// statement executor, and every text the code lets the statement be is DDL. Other calls'
    /// first arguments are no statements (a Redis key named `created_at`).
    pub(super) fn statement_of(
        &self,
        entry: &heki_kb::EcosystemEntry,
        symbol: &str,
        passed: super::Passed<'_>,
    ) -> (Option<VarId>, bool) {
        let keyword = entry.params.first().map(String::as_str);
        let statement = passed.var((Some(0), keyword));
        let ddl = is_sql_executor(symbol) && statement.is_some_and(|v| self.is_ddl_var(v));
        (statement, ddl)
    }

    /// Whether the call of `symbol`, given `statement`, only reads or sets an option of its
    /// connection (`conn.execute("PRAGMA busy_timeout = 5000")`): it is a statement executor,
    /// and every text the code lets the statement be is such a pragma. It does not wait on the
    /// database.
    pub(super) fn runs_connection_setting(&self, symbol: &str, statement: Option<VarId>) -> bool {
        let executes = SQL_EXECUTORS.contains(&symbol.rsplit('.').next().unwrap_or(symbol));
        executes
            && statement
                .and_then(|v| self.statement_texts(v, &mut Walk::default()))
                .is_some_and(|texts| texts.iter().all(Text::is_connection_setting))
    }

    /// Every text `v` may hold, when the code fixes each (`None` when one is unknown), each
    /// once: the texts of every value the copies and phis from `v` merge
    /// ([`Self::source_texts`]), each phi once, so a cycle of copies and phis adds no text. A
    /// phi that an earlier step of the walk merges makes the texts unknown: the text may go
    /// around a cycle that changes it (`sql = sql + ", y"` in a loop).
    pub(super) fn statement_texts(&self, v: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        if let Some(decided) = walk.decided.get(&v) {
            return decided.clone();
        }
        let texts = self.merged_texts(v, walk).map(|mut texts| {
            texts.sort();
            texts.dedup();
            texts
        });
        walk.decided.insert(v, texts.clone());
        texts
    }

    /// [`Self::statement_texts`] before it is kept, one step further from the statement.
    fn merged_texts(&self, v: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        walk.deeper(|walk| {
            let mut sources = Vec::new();
            let mut merged = Vec::new();
            let mut seen = FxHashSet::default();
            let mut stack = vec![v];
            while let Some(x) = stack.pop() {
                if !seen.insert(x) {
                    continue;
                }
                if let Some((_, phi)) = self.guard_inputs().phi(x) {
                    if walk.merging.contains(&x) {
                        return None;
                    }
                    merged.push(x);
                    stack.extend(phi.incoming.iter().map(|(_, input)| *input));
                } else if let Some(InstKind::Copy { src, .. }) = self.defs.get(&x).map(|i| &i.kind)
                {
                    stack.push(*src);
                } else {
                    sources.push(x);
                }
            }
            walk.merging.extend(merged.iter().copied());
            let texts: Option<Vec<Text>> = (sources.iter())
                .map(|s| self.source_texts(*s, walk))
                .collect::<Option<Vec<Vec<Text>>>>()
                .map(|texts| texts.into_iter().flatten().collect());
            for phi in &merged {
                walk.merging.remove(phi);
            }
            texts
        })
    }

    /// The texts the value `v` defines, which is no copy or phi: a constant (`resolved_str`, a
    /// module's string constant), the head of an f-string, of a `+` or `%` with a constant first
    /// operand, or of `.format(...)` on one, what a `str` method keeping the first word or
    /// SQLAlchemy's `text()` is given, none for a local read before it is bound, each item a
    /// loop over constant texts yields, an item of a module's constant texts, and the strings a
    /// parameter's `Literal` annotation allows.
    fn source_texts(&self, v: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        if let Some(s) = self.resolved_str(v) {
            return Some(vec![Text::Whole(Arc::from(s))]);
        }
        if let Some(head) = self.f.str_head(v) {
            return Some(vec![Text::Head(Arc::from(head))]);
        }
        if let Some(param) = self.f.params.iter().find(|p| p.var == v) {
            return self.literal_texts(param);
        }
        match &self.defs.get(&v)?.kind {
            InstKind::LoadGlobal { name, .. } => Some(vec![Text::Whole(
                self.fixed(name, &self.constants().strs)?.clone(),
            )]),
            // A local read before it is bound raises: no statement runs on that path.
            InstKind::LoadName { .. } if !self.f.is_module_body && !self.f.is_class_body => {
                Some(Vec::new())
            }
            InstKind::BinOp {
                op: BinOpKind::Add | BinOpKind::Mod,
                lhs,
                in_place: false,
                ..
            } => self.head_texts(*lhs, walk),
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                star_from,
                ..
            } => match method.as_str() {
                "format" => self.head_texts(*recv, walk),
                "get"
                    if kwargs.is_empty()
                        && star_from.is_none()
                        && matches!(args.len(), 1 | 2)
                        && self.str_table(*recv).is_some() =>
                {
                    self.got_texts(*recv, args)
                }
                m if !walk.exact
                    && SAME_WORDS.contains(&m)
                    && args.is_empty()
                    && kwargs.is_empty() =>
                {
                    self.statement_texts(*recv, walk)
                }
                _ => {
                    let callee = self.method_callee(*recv, method);
                    self.wrapped_statement(&callee, args, walk)
                }
            },
            InstKind::Call {
                callee_var, args, ..
            } => {
                let callee = self.cx.resolve_call(callee_var.and_then(|c| self.val(c)));
                self.wrapped_statement(&callee, args, walk)
            }
            // The iterator is a `MakeIter`, whose one operand is the iterable.
            InstKind::IterNext { iter, .. } => {
                let iterable = *self.defs.get(iter)?.kind.operands().first()?;
                self.item_texts(iterable, walk)
            }
            InstKind::SubscriptLoad {
                obj,
                is_slice: false,
                ..
            } => self.item_values(*obj),
            _ => None,
        }
    }

    /// The strings the function's parameter `param` may hold when its annotation allows only
    /// strings: a `Literal` of them, written there (`kind: Literal["a", "b"]`) or through a
    /// type alias of the module (`Kind = Literal["a", "b"]`, `ModuleDecls::literal_type_names`).
    /// A type checker keeps every call to them.
    fn literal_texts(&self, param: &ParamInfo) -> Option<Vec<Text>> {
        let annotation =
            (param.annotation.as_deref()).filter(|_| !param.is_vararg && !param.is_kwarg)?;
        let text = |s: &String| Text::Whole(Arc::from(s.as_str()));
        Some(match literal_strings(annotation) {
            Some(strings) => strings.iter().map(text).collect(),
            None => (self.cx.module.literal_type_names.get(annotation)?.iter())
                .map(text)
                .collect(),
        })
    }

    /// The texts reading an item of `container` gives, whatever the key: a value of a module's
    /// table of string constants ([`Self::table_values`]), or an item of its tuple of them.
    fn item_values(&self, container: VarId) -> Option<Vec<Text>> {
        let name = self.global_read(container)?;
        let texts = match self.table_values(name) {
            Some(values) => values,
            None => self.fixed(name, &self.constants().str_tuples)?,
        };
        Some(texts.iter().map(|t| Text::Whole(t.clone())).collect())
    }

    /// The texts `container.get(key)` or `container.get(key, default)` gives on a module's
    /// table of string constants: one of its values, or the default when it is a string
    /// constant or an item of a module's constant texts (`_T.get(kind, _T["default"])`). The
    /// `None` a missing key gives without a default names nothing: a statement or a module name
    /// given it raises.
    fn got_texts(&self, container: VarId, args: &[VarId]) -> Option<Vec<Text>> {
        let values = self.str_table(container)?;
        let mut out: Vec<Text> = values.iter().map(|t| Text::Whole(t.clone())).collect();
        if let [_, default] = args {
            match self.resolved_str(*default) {
                Some(text) => out.push(Text::Whole(Arc::from(text))),
                None => {
                    let def = self.defs.get(&self.shape.copy_root(*default))?;
                    let InstKind::SubscriptLoad {
                        obj,
                        is_slice: false,
                        ..
                    } = &def.kind
                    else {
                        return None;
                    };
                    out.extend(self.item_values(*obj)?);
                }
            }
        }
        Some(out)
    }

    /// The values of the module's table of string constants `v` reads ([`Self::table_values`]).
    fn str_table(&self, v: VarId) -> Option<&Arc<[Arc<str>]>> {
        self.table_values(self.global_read(v)?)
    }

    /// The module global `v` reads, through copies.
    fn global_read(&self, v: VarId) -> Option<&str> {
        match &self.defs.get(&self.shape.copy_root(v))?.kind {
            InstKind::LoadGlobal { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The texts of `v` as heads of the longer texts built from it.
    fn head_texts(&self, v: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        Some(
            self.statement_texts(v, walk)?
                .into_iter()
                .map(Text::into_head)
                .collect(),
        )
    }

    /// The statement SQLAlchemy's `text(statement)` (the callee) builds from `args`.
    fn wrapped_statement(
        &self,
        callee: &Callee,
        args: &[VarId],
        walk: &mut Walk,
    ) -> Option<Vec<Text>> {
        match callee {
            Callee::External(symbol) if SQL_TEXT_CONSTRUCTORS.contains(&symbol.as_str()) => {
                self.statement_texts(*args.first()?, walk)
            }
            _ => None,
        }
    }

    /// Every item iterating `iterable` yields, when the code fixes each: the items of a tuple
    /// display or of a module's constant tuple, of a list or set display iterated where it is
    /// written, the keys of a module's table, the values of its table of string constants, and
    /// the pieces `.split(sep)` / `.splitlines()` cut a whole text into.
    fn item_texts(&self, iterable: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        walk.deeper(|walk| self.items_by_definition(iterable, walk))
    }

    /// [`Self::item_texts`] from the definition of `iterable`.
    fn items_by_definition(&self, iterable: VarId, walk: &mut Walk) -> Option<Vec<Text>> {
        match &self.defs.get(&iterable)?.kind {
            // A list a name holds may have grown since its display.
            InstKind::Copy { src, .. } => match &self.defs.get(src)?.kind {
                InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple,
                    ..
                }
                | InstKind::Copy { .. }
                | InstKind::LoadGlobal { .. } => self.item_texts(*src, walk),
                _ => None,
            },
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                elems,
            } => {
                let mut out = Vec::new();
                for (i, e) in elems.iter().enumerate() {
                    if self.f.is_starred(*dst, i) {
                        return None;
                    }
                    out.extend(self.statement_texts(*e, walk)?);
                }
                Some(out)
            }
            InstKind::LoadGlobal { name, .. } => {
                match self.fixed(name, &self.constants().str_tuples) {
                    Some(items) => Some(items.iter().map(|s| Text::Whole(s.clone())).collect()),
                    None => self.table_keys(name),
                }
            }
            InstKind::MethodCall {
                recv,
                method,
                args,
                kwargs,
                ..
            } if kwargs.is_empty() => {
                let separator = match (method.as_str(), args.as_slice()) {
                    ("split", [sep]) => Some(self.resolved_str(*sep)?),
                    ("splitlines", []) => None,
                    ("keys", []) => return self.table_keys(self.global_read(*recv)?),
                    ("values", []) => {
                        let values = self.str_table(*recv)?;
                        return Some(values.iter().map(|t| Text::Whole(t.clone())).collect());
                    }
                    _ => return None,
                };
                let mut out = Vec::new();
                for text in self.statement_texts(*recv, walk)? {
                    // A head may be cut anywhere after it.
                    let Text::Whole(whole) = text else {
                        return None;
                    };
                    // `split("")` raises before any statement runs.
                    let pieces: Vec<&str> = match &separator {
                        Some(sep) => whole.split(sep.as_str()).collect(),
                        None => lines(&whole).collect(),
                    };
                    out.extend(pieces.into_iter().map(|p| Text::Whole(Arc::from(p))));
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// The entry of the module constant `name` in `table`, unless another module rebinds or
    /// deletes the name (`db.SQL = "SELECT 1"`, `ProjectDecls::rebound_elsewhere`). Nothing
    /// else other code does with a string or a tuple changes it.
    fn fixed<'t, T>(&self, name: &str, table: &'t BTreeMap<String, T>) -> Option<&'t T> {
        let entry = table.get(name)?;
        let fqn = format!("{}.{name}", self.cx.module_name());
        (!self.cx.project.rebound_elsewhere(&fqn, self.cx.asker())).then_some(entry)
    }

    /// The values of the module's table of string constants `name`
    /// ([`ModuleConstants::str_tables`]), unless another module changes the table or rebinds
    /// the name (`ProjectDecls::table_changed_elsewhere`).
    fn table_values(&self, name: &str) -> Option<&Arc<[Arc<str>]>> {
        let values = self.constants().str_tables.get(name)?;
        let fqn = format!("{}.{name}", self.cx.module_name());
        let changed =
            (self.cx.project).table_changed_elsewhere(self.cx.module, &fqn, true, self.cx.asker());
        (!changed).then_some(values)
    }

    /// The keys of the module's table `name` (`ProjectDecls::table_or_keys`): what iterating
    /// it gives, when nothing in the module changes it either, through any name bound to it
    /// ([`ModuleConstants::tables`]: a class attribute bound to it included).
    fn table_keys(&self, name: &str) -> Option<Vec<Text>> {
        if !self.constants().tables.contains(name) {
            return None;
        }
        let fqn = format!("{}.{name}", self.cx.module_name());
        let table = self.cx.project.table_or_keys(&fqn, self.cx.asker())?;
        Some(
            table
                .iter()
                .map(|(key, _)| Text::Whole(Arc::from(&**key)))
                .collect(),
        )
    }

    /// The constants of this module (`ModuleIr::constants`).
    fn constants(&self) -> &ModuleConstants {
        &self.cx.ir().constants
    }
}

/// The lines Python's `str.splitlines()` cuts `text` into: at `\n`, `\r`, `\r\n`, and the
/// other line boundaries it knows (`\v`, `\f`, `\x1c`-`\x1e`, `\x85`, `\u2028`, `\u2029`).
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let boundary = |c: char| {
            matches!(
                c,
                '\n' | '\r'
                    | '\x0b'
                    | '\x0c'
                    | '\x1c'
                    | '\x1d'
                    | '\x1e'
                    | '\u{85}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
        };
        let Some(at) = rest.find(boundary) else {
            return Some(std::mem::take(&mut rest));
        };
        let line = &rest[..at];
        let width = if rest[at..].starts_with("\r\n") {
            2
        } else {
            rest[at..].chars().next().map_or(1, char::len_utf8)
        };
        rest = &rest[at + width..];
        Some(line)
    })
}

/// Whether the catalog API `symbol` runs the statement passed to it first ([`SQL_EXECUTORS`]).
pub(crate) fn runs_statement(symbol: &str) -> bool {
    SQL_EXECUTORS.contains(&symbol.rsplit('.').next().unwrap_or(symbol))
}

/// SQL aggregate functions: over the rows of a query without `GROUP BY` they give one row. `min`
/// and `max` given more than one argument are scalar functions instead.
const AGGREGATES: &[&str] = &["AVG", "COUNT", "GROUP_CONCAT", "MAX", "MIN", "SUM", "TOTAL"];

/// Words that, outside parentheses, make a query give more than one row of aggregates: a grouping,
/// a compound query, or a window.
const MANY_AGGREGATE_ROWS: &[&str] = &["EXCEPT", "GROUP", "INTERSECT", "OVER", "UNION", "WINDOW"];

/// The most rows the single query `text` gives when its text fixes the number: the count of a
/// `LIMIT` with a literal count at its end (`LIMIT 3`, `LIMIT 3 OFFSET 6`, `LIMIT 6, 3`), or one
/// row for a `SELECT` of aggregates only with no grouping, compound query, or window
/// (`SELECT COUNT(*) FROM t`). A `LIMIT` inside parentheses (a subquery) bounds only that part.
pub(crate) fn fixed_rows(text: &str) -> Option<u32> {
    let tokens = top_level_tokens(text)?;
    let end = tokens
        .iter()
        .position(|t| *t == Token::End)
        .unwrap_or(tokens.len());
    if tokens[end..].iter().any(|t| *t != Token::End) {
        return None;
    }
    let tokens = &tokens[..end];
    if !matches!(tokens.first(), Some(Token::Word(w)) if w.eq_ignore_ascii_case("SELECT")) {
        return None;
    }
    let limit = limit_count(tokens);
    let aggregate = aggregates_only(tokens).then_some(1);
    match (limit, aggregate) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The count of the `LIMIT` that ends `tokens`, when it is a literal.
fn limit_count(tokens: &[Token<'_>]) -> Option<u32> {
    let at = tokens
        .iter()
        .rposition(|t| matches!(t, Token::Word(w) if w.eq_ignore_ascii_case("LIMIT")))?;
    let count = match &tokens[at + 1..] {
        [Token::Int(n)] | [Token::Int(_), Token::Comma, Token::Int(n)] => *n,
        [Token::Int(n), Token::Word(w), Token::Int(_)] if w.eq_ignore_ascii_case("OFFSET") => *n,
        _ => return None,
    };
    u32::try_from(count).ok()
}

/// The `SELECT` of `tokens` lists only aggregate calls, each with an optional alias, and nothing
/// outside parentheses groups, combines, or windows them ([`MANY_AGGREGATE_ROWS`]).
fn aggregates_only(tokens: &[Token<'_>]) -> bool {
    let is_word = |t: &Token<'_>, words: &[&str]| matches!(t, Token::Word(w) if words.iter().any(|k| w.eq_ignore_ascii_case(k)));
    if tokens.iter().any(|t| is_word(t, MANY_AGGREGATE_ROWS)) {
        return false;
    }
    let rest = &tokens[1..];
    let listed = rest
        .iter()
        .position(|t| is_word(t, &["FROM"]))
        .map_or(rest, |at| &rest[..at]);
    let aggregate = |name: &str, inner: &str| {
        // `min(a, b)` and `max(a, b)` compare their arguments in each row.
        let scalar = ["MIN", "MAX"].iter().any(|m| name.eq_ignore_ascii_case(m))
            && top_level_tokens(inner).is_none_or(|t| t.contains(&Token::Comma));
        AGGREGATES.iter().any(|a| name.eq_ignore_ascii_case(a)) && !scalar
    };
    !listed.is_empty()
        && listed.split(|t| *t == Token::Comma).all(|item| match item {
            [Token::Word(name), Token::Group(inner)]
            | [
                Token::Word(name),
                Token::Group(inner),
                Token::Word(_) | Token::Other,
            ] => aggregate(name, inner),
            [
                Token::Word(name),
                Token::Group(inner),
                Token::Word(as_),
                Token::Word(_) | Token::Other,
            ] if as_.eq_ignore_ascii_case("AS") => aggregate(name, inner),
            _ => false,
        })
}

/// A token of SQL text outside parentheses ([`top_level_tokens`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'t> {
    /// A keyword or a name.
    Word(&'t str),
    /// An integer literal.
    Int(u64),
    Comma,
    /// `;`.
    End,
    /// A parenthesized part, by its text inside the parentheses.
    Group(&'t str),
    /// Anything else: an operator, a quoted string or name, a parameter.
    Other,
}

/// The tokens of `text` outside parentheses, comments and blanks left out; `None` when a quote,
/// a comment, or a parenthesis is left open.
fn top_level_tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c' => i += 1,
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                i = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = i + 2 + text[i + 2..].find("*/")? + 2;
            }
            b'\'' | b'"' | b'`' => {
                i = quoted_end(bytes, i, c)?;
                out.push(Token::Other);
            }
            b'[' => {
                i += text[i..].find(']')? + 1;
                out.push(Token::Other);
            }
            b'(' => {
                let close = group_end(bytes, i)?;
                out.push(Token::Group(&text[i + 1..close]));
                i = close + 1;
            }
            b')' => return None,
            b',' => {
                out.push(Token::Comma);
                i += 1;
            }
            b';' => {
                out.push(Token::End);
                i += 1;
            }
            b'0'..=b'9' => {
                let end = bytes[i..]
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.'))
                    .map_or(bytes.len(), |n| i + n);
                out.push(text[i..end].parse().map_or(Token::Other, Token::Int));
                i = end;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let end = bytes[i..]
                    .iter()
                    .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$'))
                    .map_or(bytes.len(), |n| i + n);
                out.push(Token::Word(&text[i..end]));
                i = end;
            }
            _ => {
                out.push(Token::Other);
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    Some(out)
}

/// Past the quote `quote` opening at `start`, where a doubled quote stands for itself.
fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut i = start + 1;
    loop {
        let at = i + bytes[i..].iter().position(|b| *b == quote)?;
        if bytes.get(at + 1) == Some(&quote) {
            i = at + 2;
        } else {
            return Some(at + 1);
        }
    }
}

/// The `)` closing the parenthesis at `open`, past quotes and nested parentheses.
fn group_end(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            q @ (b'\'' | b'"' | b'`') => {
                i = quoted_end(bytes, i, q)?;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::fixed_rows;

    #[test]
    fn a_limit_or_an_aggregate_fixes_the_rows_of_a_query() {
        for (text, rows) in [
            ("SELECT id FROM t LIMIT 3", Some(3)),
            ("select id from t limit 3;", Some(3)),
            ("SELECT id FROM t LIMIT 3 OFFSET 6", Some(3)),
            ("SELECT id FROM t LIMIT 6, 3", Some(3)),
            (
                "SELECT id FROM t ORDER BY id LIMIT 3 -- the first\n",
                Some(3),
            ),
            ("SELECT id /* all */ FROM t LIMIT 3", Some(3)),
            ("SELECT COUNT(*) FROM t", Some(1)),
            (
                "SELECT count(*) AS n, max(x) m FROM t WHERE y = 'a;b'",
                Some(1),
            ),
            ("SELECT total(x), group_concat(x, ',') FROM t", Some(1)),
            ("SELECT COUNT(*) FROM t LIMIT 5", Some(1)),
            ("SELECT COUNT(*) FROM t LIMIT 0", Some(0)),
            (
                "SELECT [id] FROM \"t\" WHERE `x` = 'it''s' LIMIT 2",
                Some(2),
            ),
            // The data decides how many rows there are.
            ("SELECT id FROM t", None),
            ("SELECT id FROM t LIMIT ?", None),
            ("SELECT id FROM t LIMIT 3 FOR UPDATE", None),
            (
                "SELECT id FROM t WHERE id IN (SELECT id FROM u LIMIT 3)",
                None,
            ),
            ("SELECT COUNT(*) FROM t GROUP BY x", None),
            ("SELECT COUNT(*) FROM t UNION SELECT COUNT(*) FROM u", None),
            ("SELECT COUNT(*) OVER () FROM t", None),
            ("SELECT COUNT(*) FILTER (WHERE x) FROM t", None),
            ("SELECT max(a, b) FROM t", None),
            ("SELECT COUNT(*), id FROM t", None),
            ("SELECT DISTINCT COUNT(*) FROM t", None),
            ("SELECT FROM t", None),
            ("SELECT id FROM t LIMIT 99999999999", None),
            ("DELETE FROM t LIMIT 3", None),
            ("SELECT id FROM t LIMIT 3; SELECT id FROM u", None),
            ("WITH x AS (SELECT 1) SELECT * FROM x LIMIT 3", None),
            // Text heki does not read as a whole.
            ("SELECT id FROM t WHERE x = 'open LIMIT 3", None),
            ("SELECT id FROM t /* open LIMIT 3", None),
            ("SELECT id FROM [t LIMIT 3", None),
            ("SELECT id FROM t WHERE (x = 1 LIMIT 3", None),
            ("SELECT id FROM t) LIMIT 3", None),
            ("SELECT COUNT(*) FROM t WHERE x = 'é' LIMIT 1", Some(1)),
            ("SELECT 1.5e3 FROM t LIMIT 3", Some(3)),
            ("SELECT x @ y FROM t LIMIT 3", Some(3)),
            ("SELECT min((a)) FROM t", Some(1)),
            ("SELECT min('a', b) FROM t", None),
            ("SELECT count(\"it\"\"s\") FROM t", Some(1)),
            ("SELECT min('open) FROM t", None),
        ] {
            assert_eq!(fixed_rows(text), rows, "{text}");
        }
    }
}
