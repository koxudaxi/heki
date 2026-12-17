//! Pathnames git lists (`DATA105`): where a function holds what git printed when it listed
//! pathnames without `-z`, and the uses of a pathname it reaches.
//!
//! Without `-z`, git writes a pathname holding a byte above 0x7f, `"`, `\`, or a control
//! character in quotes, its bytes as octal escapes (`"tests/caf\303\251.py"`), unless
//! `core.quotepath` is off. A line of such a listing is no name of the file.
//!
//! - **Sources**: the standard output of a git command a `[[starts]]` row hands back
//!   (`heki_kb::Starts::stdout`: `subprocess.run(...).stdout`, `subprocess.check_output(...)`),
//!   the words of its command line ([`Word`]) read from a list or tuple display, a parameter,
//!   or `+` of them. Also the function's parameters, and the results of its project calls, each
//!   with what it hands the callee for the words of the commands the callee returns the output
//!   of.
//! - **Flow**: a value moves through copies, phis, `decode`, `strip` and the like, `split` and
//!   `splitlines` (the output into lines, a line into pieces), items, slices, iteration, `+`,
//!   f-strings, lists and tuples built of it, `list()`, `sorted()` and the other holding
//!   builtins, `append` and `insert`, returns, and project calls. Calls heki cannot resolve end
//!   it, so every report rests on a path heki follows. What the value is at each step relative to
//!   what the flow starts from is a [`Rel`] over the [`Shape`]s.
//! - **Uses** ([`PathUse`]): a path made of the value (`Path(...)`, the other `pathlib` path
//!   classes, `/`, `open`, an `os.path` function, the path argument of a catalog call that reads,
//!   holds, or changes a path), which takes a line or a piece of one. For a listing whose lines
//!   are whole pathnames ([`Listing::whole_lines`]), also a set member, a dict key, `in` a
//!   container, `startswith`, `endswith`, or `fnmatch`, which take a whole line.
//!
//! Propagation closes a command where a caller binds the words a callee's command takes from
//! its parameters ([`ListedFacts::returns`]), and hands up which shapes passed for a parameter
//! reach a use ([`ListedFacts::path_params`]) and how a parameter is returned
//! ([`ListedFacts::returns_params`]). [`listing`] reads git's command line. The summaries keep
//! the words, so propagation needs no catalog.

use super::{DataCall, HASHING_BUILTINS, HASHING_METHODS, HOLDING_BUILTINS, LIST_PUTS};
use crate::resolver::Callee;
use crate::types::{Ty, generic};
use crate::{EffectSummary, FuncKey, TypeCtx};
use heki_ast::Span;
use heki_ir::walk::{Budget, Closure, FnShape, KeySet, Use, Visit, reach};
use heki_ir::{
    BinOpKind, BlockId, BuiltinKind, CompareOpKind, ConstLiteral, DictEntry, InstKind, IrFunction,
    Terminator, VarId,
};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

// ----------------------------------------------------------------------------- shapes

/// What a value of a flow is of a git command's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// The object a run returns, whose `stdout` holds the output (`subprocess.CompletedProcess`).
    Process,
    /// The output, or a part of it holding several lines (a record split on a separator).
    Text,
    /// A sequence of [`Shape::Text`]s.
    Texts,
    /// A sequence of lines.
    Lines,
    /// One line.
    Line,
    /// A sequence of pieces of lines.
    Pieces,
    /// A piece of a line: a field, a slice, or the line inside a longer string.
    Piece,
}

const SHAPES: [Shape; 7] = [
    Shape::Process,
    Shape::Text,
    Shape::Texts,
    Shape::Lines,
    Shape::Line,
    Shape::Pieces,
    Shape::Piece,
];

impl Shape {
    /// An item of the value, or what iterating it gives.
    fn item(self) -> Option<Shape> {
        match self {
            Self::Texts => Some(Self::Text),
            Self::Lines => Some(Self::Line),
            Self::Pieces => Some(Self::Piece),
            _ => None,
        }
    }

    /// A sequence holding the value.
    fn held(self) -> Option<Shape> {
        match self {
            Self::Text => Some(Self::Texts),
            Self::Line => Some(Self::Lines),
            Self::Piece => Some(Self::Pieces),
            _ => None,
        }
    }

    /// A slice of the value (`out[:-1]`, `line[3:]`, `lines[1:]`).
    fn slice(self) -> Option<Shape> {
        match self {
            Self::Line | Self::Piece => Some(Self::Piece),
            Self::Process => None,
            other => Some(other),
        }
    }

    /// The text of the value, changed but keeping each of its names as git wrote it
    /// (`decode`, `strip`, `str()`).
    fn text(self) -> Option<Shape> {
        matches!(self, Self::Text | Self::Line | Self::Piece).then_some(self)
    }

    /// The text of the value inside a longer string (`root + "/" + line`, an f-string).
    fn inside(self) -> Option<Shape> {
        match self {
            Self::Text => Some(Self::Text),
            Self::Line | Self::Piece => Some(Self::Piece),
            _ => None,
        }
    }

    /// The parts `split` gives: lines of the output when it splits at line ends (`lines`), else
    /// records of it, and pieces of a line.
    fn split(self, lines: bool) -> Option<Shape> {
        match self {
            Self::Text if lines => Some(Self::Lines),
            Self::Text => Some(Self::Texts),
            Self::Line | Self::Piece => Some(Self::Pieces),
            _ => None,
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// A set of [`Shape`]s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Shapes(u8);

impl Shapes {
    pub fn contains(self, shape: Shape) -> bool {
        self.0 & shape.bit() != 0
    }

    fn insert(&mut self, shape: Shape) {
        self.0 |= shape.bit();
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// What a value of a flow is for each shape the value the flow starts from may have: a map
/// from [`Shape`] to [`Shape`], partial (a value that is none of git's output any more).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Rel(u32);

impl Rel {
    const NONE: u32 = 0xF;

    /// The value the flow starts from.
    pub const IDENTITY: Rel = Rel(0xF654_3210);

    /// A value of shape `shape`, whatever the flow starts from.
    fn constant(shape: Shape) -> Rel {
        Rel((0..SHAPES.len()).fold(0xF000_0000, |r, i| r | (shape as u32) << (4 * i)))
    }

    pub fn at(self, from: Shape) -> Option<Shape> {
        let i = (self.0 >> (4 * from as u32)) & 0xF;
        SHAPES.get(i as usize).copied()
    }

    /// The value one step `f` takes this one to.
    fn map(self, f: impl Fn(Shape) -> Option<Shape>) -> Rel {
        let mut out = 0xF000_0000;
        for from in SHAPES {
            let to = self.at(from).and_then(&f).map_or(Self::NONE, |s| s as u32);
            out |= to << (4 * from as u32);
        }
        Rel(out)
    }

    /// The value a flow starting from this one reaches as `next`.
    pub fn then(self, next: Rel) -> Rel {
        self.map(|s| next.at(s))
    }

    fn is_empty(self) -> bool {
        SHAPES.iter().all(|s| self.at(*s).is_none())
    }

    /// The map taking each shape where this one does, else where `other` does: a value returned
    /// along two paths.
    fn or(self, other: Rel) -> Rel {
        let mut out = self;
        for s in SHAPES {
            if self.at(s).is_none()
                && let Some(to) = other.at(s)
            {
                let shift = 4 * s as u32;
                out = Rel((out.0 & !(0xF << shift)) | (to as u32) << shift);
            }
        }
        out
    }
}

// ----------------------------------------------------------------------------- commands

/// A word of a command line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Word {
    /// A string literal.
    Lit(String),
    /// The string the caller passes for this parameter.
    Param(u8),
    /// The words of the list or tuple the caller passes for this parameter, or of `*args`.
    Spread(u8),
    /// One word heki does not know: an operand, never a flag git reads (the premise of
    /// [`listing`]).
    Opaque,
    /// Any number of words heki does not know.
    Unknown,
}

/// What a call hands a callee's parameter, for the words of the callee's commands. A call
/// leaving a parameter out hands an [`Word::Opaque`] word for it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Arg {
    Lit(String),
    /// The caller's own parameter.
    Param(u8),
    /// A list or tuple of words: a display, or the positions `*args` collects.
    List(Vec<Word>),
}

/// The words `words` stand for where a call hands the callee `args`, by parameter.
fn bind(words: &[Word], args: &[(u8, Arg)]) -> Vec<Word> {
    let arg = |p: u8| args.iter().find(|(q, _)| *q == p).map(|(_, a)| a);
    let mut out = Vec::new();
    for w in words {
        match w {
            Word::Param(p) => out.push(match arg(*p) {
                Some(Arg::Lit(s)) => Word::Lit(s.clone()),
                Some(Arg::Param(q)) => Word::Param(*q),
                Some(Arg::List(_)) => Word::Unknown,
                None => Word::Opaque,
            }),
            Word::Spread(p) => match arg(*p) {
                Some(Arg::List(ws)) => out.extend(ws.iter().cloned()),
                Some(Arg::Param(q)) => out.push(Word::Spread(*q)),
                Some(Arg::Lit(_)) | None => out.push(Word::Unknown),
            },
            other => out.push(other.clone()),
        }
    }
    out
}

/// Whether the words take nothing from the function's parameters.
fn closed(words: &[Word]) -> bool {
    !(words.iter()).any(|w| matches!(w, Word::Param(_) | Word::Spread(_)))
}

/// A git command whose output lists pathnames in quotes ([`listing`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The command as a report names it: `git`, the subcommand, and the flag making it list
    /// pathnames (`git diff --name-only`).
    pub command: String,
    /// Each line is one pathname, not a pathname among other fields.
    pub whole_lines: bool,
}

/// The diff-like subcommands, and the flags making them list the paths they compare.
const DIFF_COMMANDS: &[&str] = &[
    "diff",
    "diff-index",
    "diff-files",
    "diff-tree",
    "log",
    "show",
    "whatchanged",
];
const DIFF_FLAGS: &[&str] = &[
    "--name-only",
    "--name-status",
    "--raw",
    "--numstat",
    "--stat",
];

/// The other subcommands listing pathnames: the subcommand, the flag making it list them (`""`:
/// it always does), and whether each line is then one pathname. A row with a flag wins over the
/// row without one, and a flag giving other fields wins over one giving whole lines.
const LISTINGS: &[(&str, &str, bool)] = &[
    ("ls-files", "", true),
    ("ls-files", "-s", false),
    ("ls-files", "--stage", false),
    ("ls-files", "-u", false),
    ("ls-files", "--unmerged", false),
    ("ls-files", "-t", false),
    ("ls-files", "-v", false),
    ("ls-files", "-f", false),
    ("ls-files", "--eol", false),
    ("ls-files", "--debug", false),
    ("ls-files", "--format", false),
    ("ls-files", "--resolve-undo", false),
    ("ls-tree", "", false),
    ("ls-tree", "--name-only", true),
    ("ls-tree", "--name-status", true),
    ("status", "--porcelain", false),
    ("status", "--short", false),
    ("status", "-s", false),
    ("grep", "-l", true),
    ("grep", "-L", true),
    ("grep", "--name-only", true),
    ("grep", "--files-with-matches", true),
    ("grep", "--files-without-match", true),
    ("check-ignore", "", true),
    ("check-ignore", "-v", false),
    ("check-ignore", "--verbose", false),
    ("check-attr", "", false),
];

/// The options before the subcommand that take the next word as their value.
const VALUE_OPTIONS: &[&str] = &[
    "-C",
    "-c",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--super-prefix",
];

/// Whether the command-line word `word` gives the flag `flag`: itself, its `--flag=value` form,
/// or a group of one-letter flags holding it (`-il` for `-l`).
fn gives(word: &str, flag: &str) -> bool {
    if word == flag {
        return true;
    }
    if let Some(long) = flag.strip_prefix("--") {
        return (word.strip_prefix("--"))
            .and_then(|w| w.strip_prefix(long))
            .is_some_and(|rest| rest.starts_with('='));
    }
    match (flag.strip_prefix('-'), word.strip_prefix('-')) {
        (Some(letter), Some(group)) if letter.len() == 1 && !group.starts_with('-') => {
            group.len() > 1
                && group.bytes().all(|b| b.is_ascii_alphabetic())
                && group.contains(letter)
        }
        _ => false,
    }
}

/// Whether the configuration `-c` sets (`name=value`) turns `core.quotepath` off.
fn quotepath_off(setting: &str) -> bool {
    let (name, value) = setting.split_once('=').unwrap_or((setting, "true"));
    name.eq_ignore_ascii_case("core.quotepath")
        && ["false", "off", "no", "0", ""]
            .iter()
            .any(|v| value.trim().eq_ignore_ascii_case(v))
}

/// The listing the closed command line `words` runs, when it is git listing pathnames in quotes:
/// the program is `git`, the options before the subcommand are literal and do not turn
/// `core.quotepath` off, the subcommand and the flag making it list pathnames are literal, and
/// no word after the subcommand is `-z` or `--null` (NUL-terminated names, unquoted) or `-q` or
/// `--quiet` (no output). A word heki does not know stands for one operand ([`Word::Opaque`]);
/// any number of unknown words decide nothing.
pub fn listing(words: &[Word]) -> Option<Listing> {
    let mut rest = words.iter();
    if !runs_git(rest.next()?) {
        return None;
    }
    let command = loop {
        let Word::Lit(word) = rest.next()? else {
            return None;
        };
        if VALUE_OPTIONS.contains(&word.as_str()) {
            let value = rest.next()?;
            if word == "-c" && !matches!(value, Word::Lit(v) if !quotepath_off(v)) {
                return None;
            }
        } else if word.starts_with("--config-env") {
            return None;
        } else if !word.starts_with('-') {
            break word.as_str();
        }
    };
    let mut flags: Vec<&str> = Vec::new();
    for word in rest {
        match word {
            Word::Lit(w) if w == "--" => break,
            Word::Lit(w) if w.starts_with('-') => flags.push(w),
            Word::Lit(_) | Word::Opaque => {}
            Word::Unknown | Word::Param(_) | Word::Spread(_) => return None,
        }
    }
    let given = |flag: &str| flags.iter().any(|w| gives(w, flag));
    if ["-z", "--null", "-q", "--quiet"].iter().any(|f| given(f)) {
        return None;
    }
    let diff = DIFF_COMMANDS.contains(&command);
    let rows = (DIFF_FLAGS.iter())
        .filter(|_| diff)
        .map(|f| (*f, diff_whole_lines(command, f)))
        .chain(
            (LISTINGS.iter())
                .filter(|(c, ..)| *c == command)
                .map(|(_, f, whole)| (*f, *whole)),
        );
    let (mut always, mut flagged) = (None, Vec::new());
    for (flag, whole) in rows {
        if flag.is_empty() {
            always = Some(whole);
        } else if given(flag) {
            flagged.push((flag, whole));
        }
    }
    let (flag, whole_lines) = match flagged.first() {
        Some(&(flag, _)) => (Some(flag), flagged.iter().all(|(_, whole)| *whole)),
        None => (None, always?),
    };
    let command = match flag {
        Some(flag) => format!("git {command} {flag}"),
        None => format!("git {command}"),
    };
    Some(Listing {
        command,
        whole_lines,
    })
}

/// The listing the command line `words` runs, for a use in the function holding it: a string a
/// parameter passes is one word heki does not know, as [`Word::Opaque`] is (the premise of
/// [`listing`]). Words a parameter spreads decide nothing.
fn listing_here(words: &[Word]) -> Option<Listing> {
    let words: Option<Vec<Word>> = (words.iter())
        .map(|w| match w {
            Word::Param(_) => Some(Word::Opaque),
            Word::Spread(_) => None,
            other => Some(other.clone()),
        })
        .collect();
    listing(&words?)
}

/// Whether the program a command line starts with is git.
fn runs_git(program: &Word) -> bool {
    matches!(program, Word::Lit(p) if p == "git" || p == "git.exe" || p.ends_with("/git"))
}

/// Whether `--name-only` makes each line of the diff-like `command` one pathname: `log`, `show`,
/// and `whatchanged` print each commit too, and `diff-tree` the commit it compares.
fn diff_whole_lines(command: &str, flag: &str) -> bool {
    flag == "--name-only" && matches!(command, "diff" | "diff-index" | "diff-files")
}

// ----------------------------------------------------------------------------- facts

/// What a function does with git's pathname listings ([`EffectSummary::listed_paths`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedFacts {
    /// The ends each source of the function reaches (local, never propagated).
    pub flows: Vec<ListedFlow>,
    /// The outputs of git commands the function returns: the words of each command, some taken
    /// from the function's parameters, and the shape it returns the output in (propagated).
    pub returns: Vec<Output>,
    /// The parameters the function may return, each with what it returns relative to what the
    /// caller passes (propagated).
    pub returns_params: Vec<(u8, Rel)>,
    /// The parameters reaching a use of a pathname in the function or in a project function it
    /// hands them to, each with the shapes of a passed value that reach one: any use, and a use
    /// taking a whole line (propagated).
    pub path_params: Vec<(u8, Shapes, Shapes)>,
}

impl ListedFacts {
    /// The facts with every span zeroed, for the Early Cutoff comparison: an edit that only
    /// moves code changes no fact ([`crate::EffectSummary::without_locations`]).
    pub(crate) fn without_locations(&self) -> Self {
        let zero = Span { start: 0, end: 0 };
        let mut out = self.clone();
        for flow in &mut out.flows {
            match &mut flow.source {
                ListedSource::Start { span, .. } | ListedSource::Result { span, .. } => {
                    *span = zero;
                }
                ListedSource::Param(_) => {}
            }
            for end in &mut flow.ends {
                match end {
                    ListedEnd::Return(_) => {}
                    ListedEnd::Use { span, .. } | ListedEnd::Arg { site: span, .. } => {
                        *span = zero;
                    }
                }
            }
        }
        out
    }

    fn is_empty(&self) -> bool {
        self.flows.is_empty()
            && self.returns.is_empty()
            && self.returns_params.is_empty()
            && self.path_params.is_empty()
    }
}

/// The ends one source of a function reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedFlow {
    pub source: ListedSource,
    pub ends: Vec<ListedEnd>,
}

/// What a flow starts from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListedSource {
    /// The output of the git command the function's own call at `span` runs, of `shape`.
    Start {
        span: Span,
        words: Vec<Word>,
        shape: Shape,
    },
    /// What the caller passes for this parameter.
    Param(u8),
    /// What the project call at `span` returns, one of `callees` running there, each with what
    /// the call hands its parameters for the words of its commands.
    Result {
        span: Span,
        callees: Vec<(FuncKey, Vec<(u8, Arg)>)>,
    },
}

/// Where a flow ends, with what the value is there relative to the flow's start.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ListedEnd {
    Return(Rel),
    Use {
        span: Span,
        kind: PathUse,
        rel: Rel,
    },
    /// It is argument `param` of `callee` at the project call at `site`.
    Arg {
        site: Span,
        callee: FuncKey,
        param: u8,
        rel: Rel,
    },
}

/// A use of a pathname.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathUse {
    /// A path is made of it: `Path(...)`, `/`, `open`, an `os.path` function, the path of a
    /// catalog call.
    Path,
    /// A set member or a dict key (its items, for a sequence `set()` takes).
    Hashed,
    /// `startswith`, `endswith`, or `fnmatch`.
    Matched,
    /// `in` against a container, or a name looked up `in` the lines.
    Member,
}

impl PathUse {
    /// Whether a value of `shape` of a listing whose lines are whole pathnames (`whole_lines`)
    /// is used as a pathname here.
    pub fn takes(self, shape: Shape, whole_lines: bool) -> bool {
        match self {
            Self::Path => matches!(shape, Shape::Line | Shape::Piece),
            Self::Hashed | Self::Matched | Self::Member => whole_lines && shape == Shape::Line,
        }
    }
}

/// The output of a git command a function returns.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Output {
    pub words: Vec<Word>,
    pub shape: Shape,
}

/// The most outputs a function's facts keep: a wrapper returns the output of one command.
const MAX_OUTPUTS: usize = 8;

// ----------------------------------------------------------------------------- local facts

/// What the summary of a function knows of it that the flow of git's listings reads.
pub(crate) struct LocalInput<'f, 'c> {
    pub f: &'f IrFunction,
    pub shape: &'c FnShape<'f>,
    pub cx: &'c TypeCtx<'f>,
    pub inferred: &'c crate::infer::Inferred,
    pub callees: &'c FxHashMap<(BlockId, usize), Callee>,
}

type Node = (VarId, Rel);

enum Step {
    To(VarId, Rel),
    End(ListedEnd),
}

/// The pathlib classes whose instances are paths made of their arguments.
const PATH_CLASSES: &[&str] = &[
    "pathlib.Path",
    "pathlib.PurePath",
    "pathlib.PosixPath",
    "pathlib.WindowsPath",
    "pathlib.PurePosixPath",
    "pathlib.PureWindowsPath",
];

/// Methods of a string giving its text, changed but keeping each name as git wrote it.
const TEXT_METHODS: &[&str] = &[
    "decode",
    "strip",
    "rstrip",
    "lstrip",
    "removeprefix",
    "removesuffix",
];

/// The local facts of `f` ([`ListedFacts::flows`]); `None` when no source reaches an end.
pub(crate) fn local_facts(
    input: LocalInput<'_, '_>,
    calls: &[DataCall<'_>],
) -> Option<Box<ListedFacts>> {
    let budget = Budget::of_function("git listing flow", input.f);
    let flow = LocalFlow {
        input,
        calls: calls.iter().map(|c| (c.at, c)).collect(),
    };
    let sources = flow.sources(calls);
    if sources.is_empty() {
        return None;
    }
    let mut ends_of: Vec<ListedEnd> = Vec::new();
    let mut end_ids: FxHashMap<ListedEnd, usize> = FxHashMap::default();
    let next_of: std::cell::RefCell<FxHashMap<Node, Vec<Node>>> = std::cell::RefCell::default();
    let closure: Closure<Node, KeySet<usize>> = Closure::new();
    let mut flows = Vec::new();
    for (source, v) in sources {
        let reached = closure.ask(
            &budget,
            (v, Rel::IDENTITY),
            |node| {
                let (own, next) = flow.node(node, &mut ends_of, &mut end_ids);
                next_of.borrow_mut().insert(node, next);
                own
            },
            |node, out| out.extend(next_of.borrow_mut().remove(&node).into_iter().flatten()),
        );
        // Past the budget nothing is decided: the function keeps no facts (below).
        let reached = reached.open_means(std::rc::Rc::default());
        let mut ends: Vec<ListedEnd> = reached.iter().map(|i| ends_of[*i].clone()).collect();
        if ends.is_empty() {
            continue;
        }
        ends.sort();
        flows.push(ListedFlow { source, ends });
    }
    let facts = ListedFacts {
        flows,
        ..ListedFacts::default()
    };
    (!facts.is_empty() && !budget.spent()).then(|| Box::new(facts))
}

struct LocalFlow<'f, 'c> {
    input: LocalInput<'f, 'c>,
    calls: FxHashMap<(BlockId, usize), &'c DataCall<'c>>,
}

impl<'f> LocalFlow<'f, '_> {
    fn inst_kind(&self, at: (BlockId, usize)) -> &'f InstKind {
        &self.input.f.block(at.0).insts[at.1].kind
    }

    /// The builtin or library function the call at `at` calls.
    fn external(&self, at: (BlockId, usize)) -> Option<&str> {
        match self.input.callees.get(&at) {
            Some(Callee::External(symbol)) => Some(symbol),
            _ => None,
        }
    }

    /// The string constant `v` holds.
    fn literal(&self, v: VarId) -> Option<&'f str> {
        let root = self.input.shape.copy_root(v);
        match self.input.shape.inst(root).map(|i| &i.kind) {
            Some(InstKind::Const {
                literal: ConstLiteral::Str(s),
                ..
            }) => Some(s),
            _ => None,
        }
    }

    /// The parameter `v` is, as the caller passes it.
    fn param(&self, v: VarId) -> Option<u8> {
        let root = self.input.shape.copy_root(v);
        let i = self.input.f.params.iter().position(|p| p.var == root)?;
        u8::try_from(i).ok()
    }

    /// The command-line word `v` is.
    fn word(&self, v: VarId) -> Word {
        match (self.literal(v), self.param(v)) {
            (Some(s), _) => Word::Lit(s.to_owned()),
            (None, Some(p)) => Word::Param(p),
            (None, None) => Word::Opaque,
        }
    }

    /// The command-line words the list `v` holds: a list or tuple display (a starred item of it
    /// spreads a parameter's words), `+` of two of them, or a parameter's.
    fn words(&self, v: VarId, depth: u8) -> Vec<Word> {
        let root = self.input.shape.copy_root(v);
        if let Some(p) = self.param(root) {
            return vec![Word::Spread(p)];
        }
        let Some(inst) = self.input.shape.inst(root).filter(|_| depth < 4) else {
            return vec![Word::Unknown];
        };
        match &inst.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::List | BuiltinKind::Tuple,
                elems,
                ..
            } => {
                let starred =
                    (self.input.shape.first_starred(root)).map_or(elems.len(), |s| s as usize);
                let mut out: Vec<Word> = elems[..starred].iter().map(|e| self.word(*e)).collect();
                if let Some(first) = elems.get(starred) {
                    out.extend(self.words(*first, depth + 1));
                }
                // Past the first starred item, an item may be starred too.
                for e in elems.iter().skip(starred + 1) {
                    out.push(match self.literal(*e) {
                        Some(s) => Word::Lit(s.to_owned()),
                        None => Word::Unknown,
                    });
                }
                out
            }
            InstKind::BinOp {
                op: BinOpKind::Add,
                lhs,
                rhs,
                ..
            } => {
                let mut out = self.words(*lhs, depth + 1);
                out.extend(self.words(*rhs, depth + 1));
                out
            }
            _ => vec![Word::Unknown],
        }
    }

    /// What the call at `at` hands a parameter of `callee` for the words of its commands: a
    /// string literal, a parameter of the function, a list or tuple display, and the positions
    /// `*args` collects. Anything else is left out ([`Word::Opaque`]).
    fn args(
        &self,
        at: (BlockId, usize),
        callee: &FuncKey,
        bound: &[(u8, VarId)],
        binds_recv: bool,
    ) -> Vec<(u8, Arg)> {
        let mut out: Vec<(u8, Arg)> = Vec::new();
        for &(p, v) in bound {
            let root = self.input.shape.copy_root(v);
            let arg = match (
                self.literal(root),
                self.param(root),
                self.input.shape.inst(root),
            ) {
                (Some(s), ..) => Arg::Lit(s.to_owned()),
                (None, Some(q), _) => Arg::Param(q),
                (
                    None,
                    None,
                    Some(heki_ir::Inst {
                        kind:
                            InstKind::AllocBuiltin {
                                kind: BuiltinKind::List | BuiltinKind::Tuple,
                                ..
                            },
                        ..
                    }),
                ) => Arg::List(self.words(root, 0)),
                _ => continue,
            };
            out.push((p, arg));
        }
        let decl = self.input.cx.project.function_decl(callee);
        let varargs = decl.and_then(|d| Some((d, u8::try_from(d.varargs_param()?).ok()?)));
        if let Some((decl, varargs)) = varargs {
            let (args, star_from) = match self.inst_kind(at) {
                InstKind::Call {
                    args, star_from, ..
                }
                | InstKind::MethodCall {
                    args, star_from, ..
                } => (args.as_slice(), *star_from),
                _ => (&[][..], None),
            };
            let first = usize::from(decl.positional_params).saturating_sub(usize::from(binds_recv));
            out.push((varargs, Arg::List(self.collected(args, first, star_from))));
        }
        out
    }

    /// The words `*args` collects of the positions `args` of a call, from `first` on, with the
    /// first `*` unpacking at `star_from`.
    fn collected(&self, args: &[VarId], first: usize, star_from: Option<u8>) -> Vec<Word> {
        let Some(starred) = star_from.map(usize::from) else {
            return (args.get(first..).unwrap_or_default().iter())
                .map(|a| self.word(*a))
                .collect();
        };
        if starred < first {
            // The unpacking may bind positional parameters as well.
            return vec![Word::Unknown];
        }
        let mut out: Vec<Word> = args[first..starred].iter().map(|a| self.word(*a)).collect();
        out.extend(self.words(args[starred], 0));
        if args.len() > starred + 1 {
            out.push(Word::Unknown);
        }
        out
    }

    /// Whether `v` may hold git's output, a line or a piece of one, or a sequence of them, as its
    /// inferred type says: a `str`, `bytes`, a container, a completed process, or an unknown type.
    fn may_hold_output(&self, v: VarId) -> bool {
        match self.input.inferred.ty(v) {
            None => true,
            Some(t @ (Ty::Inst(_) | Ty::Union(_))) => t.members().iter().any(|o| {
                matches!(
                    o.class.as_str(),
                    "builtins.str"
                        | "builtins.bytes"
                        | "builtins.object"
                        | "subprocess.CompletedProcess"
                ) || generic(&o.class).is_some()
            }),
            // A module, a class, a function, or another object heki names.
            Some(_) => false,
        }
    }

    /// The function's sources: the outputs of the git commands its calls run, its parameters,
    /// and the results of its project calls.
    fn sources(&self, calls: &[DataCall<'_>]) -> Vec<(ListedSource, VarId)> {
        let f = self.input.f;
        let mut out = Vec::new();
        for (i, p) in f.params.iter().enumerate().take(64) {
            if !p.is_kwarg && self.may_hold_output(p.var) {
                out.push((ListedSource::Param(i as u8), p.var));
            }
        }
        if f.params.is_empty()
            && let Some(iterable) = (0u32..)
                .zip(&f.var_names)
                .find(|(_, name)| name.as_deref() == Some(".0"))
                .map(|(i, _)| VarId(i))
        {
            out.push((ListedSource::Param(0), iterable));
        }
        for bb in &f.blocks {
            for (i, inst) in bb.insts.iter().enumerate() {
                if let Some((source, v)) = self.start((bb.id, i), &inst.kind, inst.span) {
                    out.push((source, v));
                }
            }
        }
        for c in calls.iter().filter(|c| self.may_hold_output(c.dst)) {
            let binds_recv = matches!(
                self.input.callees.get(&c.at),
                Some(Callee::Project(_, true))
            );
            let callees = (c.candidates.iter())
                .map(|(k, bound)| (k.clone(), self.args(c.at, k, bound, binds_recv)))
                .collect();
            out.push((
                ListedSource::Result {
                    span: c.span,
                    callees,
                },
                c.dst,
            ));
        }
        out
    }

    /// The output of the git command the call at `at` runs, when its `[[starts]]` row hands it
    /// back: closed and listing pathnames in quotes, or taking words from the parameters.
    fn start(
        &self,
        at: (BlockId, usize),
        kind: &InstKind,
        span: Span,
    ) -> Option<(ListedSource, VarId)> {
        // `subprocess.run(...)` is a method call on the module, `run(...)` a call.
        let (dst, args, kwargs) = match kind {
            InstKind::Call {
                dst, args, kwargs, ..
            }
            | InstKind::MethodCall {
                dst, args, kwargs, ..
            } => (*dst, args, kwargs),
            _ => return None,
        };
        let row = self.input.cx.kb.starts(self.external(at)?)?;
        let shape = match row.stdout? {
            heki_kb::StdoutAt::Result => Shape::Text,
            heki_kb::StdoutAt::ResultAttribute => Shape::Process,
        };
        let slot = row.argv.as_ref()?;
        let argv = (slot.arg.and_then(|a| args.get(usize::from(a))).copied()).or_else(|| {
            let name = slot.param.as_deref()?;
            kwargs
                .iter()
                .find(|(k, _)| k.as_deref() == Some(name))
                .map(|(_, v)| *v)
        })?;
        let words = self.words(argv, 0);
        if !words.first().is_some_and(runs_git) || (closed(&words) && listing(&words).is_none()) {
            return None;
        }
        Some((ListedSource::Start { span, words, shape }, dst))
    }

    fn node(
        &self,
        (v, rel): Node,
        ends_of: &mut Vec<ListedEnd>,
        end_ids: &mut FxHashMap<ListedEnd, usize>,
    ) -> (KeySet<usize>, Vec<Node>) {
        let mut own = KeySet::new();
        let mut next = Vec::new();
        for u in self.input.shape.readers(v) {
            let mut steps = Vec::new();
            match *u {
                Use::Phi(b, i) => {
                    steps.push(Step::To(self.input.f.block(b).phis[i as usize].dst, rel));
                }
                Use::Terminator(b) => {
                    if matches!(self.input.f.block(b).terminator, Terminator::Return(Some(r)) if r == v)
                    {
                        steps.push(Step::End(ListedEnd::Return(rel)));
                    }
                }
                Use::Inst(b, i) => self.inst_use((b, i as usize), v, rel, &mut steps),
            }
            for step in steps {
                match step {
                    Step::To(w, r) if !r.is_empty() => next.push((w, r)),
                    Step::To(..) => {}
                    Step::End(end) => {
                        let id = *end_ids.entry(end.clone()).or_insert_with(|| {
                            ends_of.push(end);
                            ends_of.len() - 1
                        });
                        own.insert(id);
                    }
                }
            }
        }
        (own, next)
    }

    fn use_at(span: Span, kind: PathUse, rel: Rel) -> Option<Step> {
        (!rel.is_empty()).then_some(Step::End(ListedEnd::Use { span, kind, rel }))
    }

    /// What the instruction at `at` does with `v`, a value of the flow of `rel`.
    fn inst_use(&self, at: (BlockId, usize), v: VarId, rel: Rel, out: &mut Vec<Step>) {
        let inst = &self.input.f.block(at.0).insts[at.1];
        let span = inst.span;
        match &inst.kind {
            InstKind::Copy { dst, .. } => out.push(Step::To(*dst, rel)),
            InstKind::AttrLoad { dst, attr, .. } if attr == "stdout" => {
                out.push(Step::To(
                    *dst,
                    rel.map(|s| (s == Shape::Process).then_some(Shape::Text)),
                ));
            }
            InstKind::SubscriptLoad {
                dst, obj, is_slice, ..
            } if *obj == v => {
                let step = if *is_slice { Shape::slice } else { Shape::item };
                out.push(Step::To(*dst, rel.map(step)));
            }
            InstKind::SubscriptLoad { index, .. } | InstKind::SubscriptStore { index, .. }
                if *index == v =>
            {
                out.extend(Self::use_at(span, PathUse::Hashed, rel));
            }
            InstKind::MakeIter { dst, iterable, .. } if *iterable == v => {
                for r in self.input.shape.readers(*dst) {
                    if let Use::Inst(b, i) = *r
                        && let InstKind::IterNext { dst, .. } = self.inst_kind((b, i as usize))
                    {
                        out.push(Step::To(*dst, rel.map(Shape::item)));
                    }
                }
            }
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::List | BuiltinKind::Tuple,
                ..
            } => out.push(Step::To(*dst, rel.map(Shape::held))),
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Set,
                ..
            } => out.extend(Self::use_at(span, PathUse::Hashed, rel)),
            InstKind::DictLiteral { entries, .. } => {
                let key = entries
                    .iter()
                    .any(|e| matches!(e, DictEntry::KeyValue { key, .. } if *key == v));
                if key {
                    out.extend(Self::use_at(span, PathUse::Hashed, rel));
                }
            }
            // `line in names` looks the line up among names, `name in lines` a name among the
            // lines. A string on the right is searched, not looked up in.
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                rhs,
                ..
            } if lhs != rhs => {
                let rel = if *lhs == v {
                    self.container(at.0, *rhs).then_some(rel)
                } else {
                    Some(rel.map(Shape::item))
                };
                out.extend(rel.and_then(|rel| Self::use_at(span, PathUse::Member, rel)));
            }
            InstKind::BinOp {
                op: BinOpKind::Div, ..
            } => out.extend(Self::use_at(span, PathUse::Path, rel)),
            InstKind::BinOp {
                dst,
                op: BinOpKind::Add,
                ..
            } => {
                // `out + more` joins outputs and `lines + more` sequences, `prefix + line` holds
                // the line.
                let step = |s: Shape| match s {
                    Shape::Texts | Shape::Lines | Shape::Pieces => Some(s),
                    _ => s.inside(),
                };
                out.push(Step::To(*dst, rel.map(step)));
            }
            InstKind::Format { dst, value, .. } if *value == v => {
                out.push(Step::To(*dst, rel.map(Shape::inside)));
            }
            InstKind::BuildString { dst, .. } => {
                out.push(Step::To(*dst, rel.map(Shape::inside)));
            }
            InstKind::MethodCall {
                dst,
                recv,
                method,
                args,
                ..
            } if *recv == v => self.method_use(*dst, method, args, span, rel, out),
            InstKind::Call {
                dst, args, kwargs, ..
            }
            | InstKind::MethodCall {
                dst, args, kwargs, ..
            } => self.call_use(at, *dst, args, kwargs, v, rel, span, out),
            _ => {}
        }
    }

    /// What the method `method` of the value of the flow does with it.
    fn method_use(
        &self,
        dst: VarId,
        method: &str,
        args: &[VarId],
        span: Span,
        rel: Rel,
        out: &mut Vec<Step>,
    ) {
        match method {
            m if TEXT_METHODS.contains(&m) => out.push(Step::To(dst, rel.map(Shape::text))),
            "splitlines" => out.push(Step::To(dst, rel.map(|s| s.split(true)))),
            "split" | "rsplit" => {
                let at_line_ends = match args.first() {
                    None => true,
                    Some(sep) => matches!(self.literal(*sep), Some("\n")) || self.is_none(*sep),
                };
                out.push(Step::To(dst, rel.map(|s| s.split(at_line_ends))));
            }
            "partition" | "rpartition" => {
                out.push(Step::To(dst, rel.map(|s| s.split(false))));
            }
            "startswith" | "endswith" => out.extend(Self::use_at(span, PathUse::Matched, rel)),
            "copy" => out.push(Step::To(dst, rel)),
            _ => {}
        }
    }

    fn is_none(&self, v: VarId) -> bool {
        let root = self.input.shape.copy_root(v);
        matches!(
            self.input.shape.inst(root).map(|i| &i.kind),
            Some(InstKind::Const {
                literal: ConstLiteral::None,
                ..
            })
        )
    }

    /// Whether the right side of `in` is a container, not a string `in` searches.
    fn container(&self, b: BlockId, v: VarId) -> bool {
        match self.input.inferred.ty_in(b, v) {
            Some(t @ (Ty::Inst(_) | Ty::Union(_))) => {
                (t.members().iter()).all(|o| generic(&o.class).is_some())
            }
            _ => false,
        }
    }

    /// What a call does with the value `v` of the flow it is handed.
    #[allow(clippy::too_many_arguments)]
    fn call_use(
        &self,
        at: (BlockId, usize),
        dst: VarId,
        args: &[VarId],
        kwargs: &[(Option<String>, VarId)],
        v: VarId,
        rel: Rel,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        let first = args.first() == Some(&v);
        let position = args.iter().position(|a| *a == v);
        let keyword = kwargs
            .iter()
            .find(|(_, a)| *a == v)
            .and_then(|(k, _)| k.as_deref());
        match self.input.callees.get(&at) {
            Some(Callee::External(s)) => match s.as_str() {
                s if PATH_CLASSES.contains(&s)
                    || s.starts_with("os.path.")
                    || self.path_argument(s, position, keyword) =>
                {
                    out.extend(Self::use_at(span, PathUse::Path, rel));
                }
                "builtins.str" | "os.fsdecode" if first => {
                    out.push(Step::To(dst, rel.map(Shape::text)));
                }
                "fnmatch.fnmatch" | "fnmatch.fnmatchcase" if first => {
                    out.extend(Self::use_at(span, PathUse::Matched, rel));
                }
                s if first && (HASHING_BUILTINS.contains(&s) || HASHING_METHODS.contains(&s)) => {
                    let items = HASHING_BUILTINS.contains(&s);
                    let rel = if items { rel.map(Shape::item) } else { rel };
                    out.extend(Self::use_at(span, PathUse::Hashed, rel));
                }
                s if first
                    && HOLDING_BUILTINS.contains(&s)
                    && !matches!(s, "builtins.zip" | "builtins.enumerate") =>
                {
                    let held = |s: Shape| s.item().and_then(Shape::held);
                    out.push(Step::To(dst, rel.map(held)));
                }
                s if (LIST_PUTS.iter()).any(|&(put, i)| put == s && args.get(i) == Some(&v)) => {
                    if let InstKind::MethodCall { recv, .. } = self.inst_kind(at) {
                        out.push(Step::To(*recv, rel.map(Shape::held)));
                    }
                }
                "builtins.list.extend" if first => {
                    if let InstKind::MethodCall { recv, .. } = self.inst_kind(at) {
                        out.push(Step::To(*recv, rel.map(|s| s.item().and_then(Shape::held))));
                    }
                }
                _ => {}
            },
            // A comprehension lowered as a function of its own (before Python 3.12) takes the
            // iterable it is called with as its parameter 0 (`.0`).
            Some(Callee::Project(keys, _))
                if self.inst_kind(at).comprehension_operands().map(|(i, _)| i) == Some(v) =>
            {
                out.extend(keys.iter().map(|callee| {
                    Step::End(ListedEnd::Arg {
                        site: span,
                        callee: callee.clone(),
                        param: 0,
                        rel,
                    })
                }));
            }
            Some(Callee::Project(..)) => {
                let Some(call) = self.calls.get(&at) else {
                    return;
                };
                for (callee, bound) in call.candidates {
                    for (param, var) in bound {
                        if *var == v {
                            out.push(Step::End(ListedEnd::Arg {
                                site: call.span,
                                callee: callee.clone(),
                                param: *param,
                                rel,
                            }));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether the value at position `position` (or keyword `keyword`) of a call of `symbol`
    /// is the path the catalog says the call reads, holds open, or changes.
    fn path_argument(&self, symbol: &str, position: Option<usize>, keyword: Option<&str>) -> bool {
        let Some(entry) = self.input.cx.catalog(symbol) else {
            return false;
        };
        let names = |slot: &heki_kb::ArgSlot| {
            (slot.arg.is_some_and(|a| position == Some(usize::from(a))))
                || (slot.param.as_deref()).is_some_and(|p| keyword == Some(p))
        };
        (entry.path_access.as_deref()).is_some_and(|a| names(&a.path))
            || (entry.holds_path.as_deref()).is_some_and(|h| names(&h.path))
            || (entry.changes_paths.as_deref())
                .is_some_and(|c| c.removes.iter().chain(&c.replaces).any(names))
    }
}

// ----------------------------------------------------------------------------- propagation

/// A flow reached from a root: the flow, what its start is relative to the root, and, for the
/// function's own root, the output it starts from (an index into [`Resolved::outputs`]).
type Reached = (usize, Rel, Option<usize>);

/// What a function's flows reach from a root ([`Root`]).
#[derive(Debug, Default)]
pub struct Resolved<'a> {
    /// The uses of a pathname reached.
    pub uses: Vec<Found<'a>>,
    /// The outputs of git commands the function's own sources give, closed or taking words from
    /// its parameters, each with where it comes from (the function's own root).
    pub outputs: Vec<(Output, Origin<'a>)>,
    /// The outputs the function returns (the function's own root).
    pub returns: Vec<Output>,
    /// What the function returns relative to what the caller passes (a parameter's root).
    pub returned: Option<Rel>,
}

/// Where an output of a git command comes from: the call at `span`, which runs the command or
/// gets its output from the project function `runner`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin<'a> {
    pub span: Span,
    pub runner: Option<&'a FuncKey>,
}

/// A use of a pathname a root of a function reaches.
#[derive(Debug)]
pub struct Found<'a> {
    /// For the function's own root, the closed listing reaching the use, and where it comes
    /// from.
    pub listing: Option<(Listing, Origin<'a>)>,
    /// The use, or the call handing the value to a project function that uses it.
    pub span: Span,
    pub reaches: Reaches<'a>,
    /// For a parameter's root, the shapes of a passed value that reach the use: any use, and a
    /// use taking a whole line.
    pub shapes: (Shapes, Shapes),
}

/// What a value reaches at a [`Found`]'s span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reaches<'a> {
    /// A use in the function.
    Use(PathUse),
    /// A project function the call hands the value to, which uses it.
    Callee(&'a FuncKey),
}

/// The root of a resolution ([`resolve`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    /// The outputs of the git commands the function runs or gets from its project calls.
    Own,
    /// What the caller passes for one parameter.
    Param(u8),
}

/// The outputs a flow's source gives, with where each comes from: the command of a start, and
/// each command a callee of a project call returns the output of, with the words the call hands
/// it bound.
fn outputs<'a, 'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    source: &'a ListedSource,
) -> Vec<(Output, Origin<'a>)> {
    match source {
        ListedSource::Start { span, words, shape } => vec![(
            Output {
                words: words.clone(),
                shape: *shape,
            },
            Origin {
                span: *span,
                runner: None,
            },
        )],
        ListedSource::Result { span, callees } => (callees.iter())
            .filter_map(|(k, args)| Some((k, summary_of(k)?.listed_paths.as_deref()?, args)))
            .flat_map(|(k, c, args)| {
                (c.returns.iter()).map(move |o| {
                    let words = bind(&o.words, args);
                    let origin = Origin {
                        span: *span,
                        runner: Some(k),
                    };
                    (
                        Output {
                            words,
                            shape: o.shape,
                        },
                        origin,
                    )
                })
            })
            .collect(),
        ListedSource::Param(_) => Vec::new(),
    }
}

/// Resolve `facts` of a function against its callees' facts (`summary_of`) from `root`. A flow
/// handed to a parameter a callee returns goes on from the call's result. A use counts for an
/// output that is a closed listing ([`listing`]) whose lines it takes, or, for a parameter, for
/// the shapes of a passed value that reach it.
pub fn resolve<'a, 'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    facts: &'a ListedFacts,
    root: Root,
) -> Resolved<'a> {
    let callee = |k: &FuncKey| summary_of(k).and_then(|s| s.listed_paths.as_deref());
    let mut results: FxHashMap<Span, Vec<usize>> = FxHashMap::default();
    for (j, f) in facts.flows.iter().enumerate() {
        if let ListedSource::Result { span, .. } = &f.source {
            results.entry(*span).or_default().push(j);
        }
    }
    let mut out = Resolved::default();
    let mut starts: Vec<Reached> = Vec::new();
    for (i, flow) in facts.flows.iter().enumerate() {
        match (root, &flow.source) {
            (Root::Param(p), ListedSource::Param(q)) if p == *q => {
                starts.push((i, Rel::IDENTITY, None));
            }
            (Root::Own, ListedSource::Start { .. } | ListedSource::Result { .. }) => {
                for (o, origin) in outputs(summary_of, &flow.source) {
                    if closed(&o.words) && listing(&o.words).is_none() {
                        continue;
                    }
                    let shape = o.shape;
                    let output = (o, origin);
                    let id = (out.outputs.iter().position(|x| *x == output)).unwrap_or_else(|| {
                        out.outputs.push(output);
                        out.outputs.len() - 1
                    });
                    starts.push((i, Rel::constant(shape), Some(id)));
                }
            }
            _ => {}
        }
    }
    let listings: Vec<Option<(Listing, Origin<'a>)>> = (out.outputs.iter())
        .map(|(o, origin)| Some((listing_here(&o.words)?, *origin)))
        .collect();
    let returned_at = |(i, start, o): Reached, next: &mut Vec<Reached>| {
        for end in &facts.flows[i].ends {
            if let ListedEnd::Arg {
                site,
                callee: k,
                param,
                rel,
            } = end
                && let Some(c) = callee(k)
            {
                for (_, returned) in c.returns_params.iter().filter(|(p, _)| p == param) {
                    let at = results.get(site).into_iter().flatten();
                    next.extend(at.map(|j| (*j, start.then(*rel).then(*returned), o)));
                }
            }
        }
    };
    let budget = Budget::of_graph(
        "git listing results",
        SHAPES.len() * facts.flows.iter().map(|f| 1 + f.ends.len()).sum::<usize>(),
    );
    let mut on: Vec<Reached> = Vec::new();
    // Past the budget the flows not yet visited stay off: fewer uses, never a wrong one.
    let _ = reach(&budget, starts, returned_at, |node| {
        on.push(node);
        Visit::<()>::Expand
    });
    for (i, start, o) in on {
        let flow = &facts.flows[i];
        let listing = o.and_then(|o| listings[o].clone());
        // An output taking words from the parameters is only returned: its callers close it.
        let uses = o.is_none() || listing.is_some();
        let counts = |shapes: (Shapes, Shapes)| match &listing {
            Some((l, _)) => !shapes.0.is_empty() || (l.whole_lines && !shapes.1.is_empty()),
            None => !shapes.0.is_empty() || !shapes.1.is_empty(),
        };
        for end in &flow.ends {
            let (span, reaches, shapes) = match end {
                ListedEnd::Return(rel) => {
                    let rel = start.then(*rel);
                    match o {
                        Some(o) => {
                            let (output, _) = &out.outputs[o];
                            if let Some(shape) = rel.at(output.shape) {
                                let words = output.words.clone();
                                out.returns.push(Output { words, shape });
                            }
                        }
                        None => out.returned = Some(out.returned.map_or(rel, |r| r.or(rel))),
                    }
                    continue;
                }
                ListedEnd::Use { span, kind, rel } => {
                    let shapes = taking(start.then(*rel), |s, whole| kind.takes(s, whole));
                    (*span, Reaches::Use(*kind), shapes)
                }
                ListedEnd::Arg {
                    site,
                    callee: k,
                    param,
                    rel,
                } => {
                    let rel = start.then(*rel);
                    let params = callee(k).map_or(&[][..], |c| &c.path_params);
                    let Some((_, any, whole)) = params.iter().find(|(p, ..)| p == param) else {
                        continue;
                    };
                    let shapes = taking(rel, |s, w| any.contains(s) || (w && whole.contains(s)));
                    (*site, Reaches::Callee(k), shapes)
                }
            };
            if uses && counts(shapes) {
                out.uses.push(Found {
                    listing: listing.clone(),
                    span,
                    reaches,
                    shapes,
                });
            }
        }
    }
    out.returns.sort();
    out.returns.dedup();
    out.returns.truncate(MAX_OUTPUTS);
    out
}

/// The shapes a root may have that `rel` takes to a use `takes` accepts: of any listing, and of
/// a listing whose lines are whole pathnames.
fn taking(rel: Rel, takes: impl Fn(Shape, bool) -> bool) -> (Shapes, Shapes) {
    let (mut any, mut whole) = (Shapes::default(), Shapes::default());
    for s in SHAPES {
        if let Some(to) = rel.at(s) {
            if takes(to, false) {
                any.insert(s);
            }
            if takes(to, true) {
                whole.insert(s);
            }
        }
    }
    (any, whole)
}

/// Propagate the facts of one function: the outputs it returns, the parameters it returns, and
/// the parameters reaching a use of a pathname, from its flows and its callees' facts.
pub(crate) fn propagate<'i>(
    summary_of: &'i dyn Fn(&FuncKey) -> Option<&'i EffectSummary>,
    s: &mut EffectSummary,
) {
    let Some(facts) = s.listed_paths.as_deref() else {
        return;
    };
    let returns = resolve(summary_of, facts, Root::Own).returns;
    let params: Vec<u8> = (facts.flows.iter())
        .filter_map(|f| match f.source {
            ListedSource::Param(i) => Some(i),
            _ => None,
        })
        .collect();
    let (mut returns_params, mut path_params) = (Vec::new(), Vec::new());
    for p in params {
        let r = resolve(summary_of, facts, Root::Param(p));
        if let Some(rel) = r.returned.filter(|r| !r.is_empty()) {
            returns_params.push((p, rel));
        }
        let (mut any, mut whole) = (Shapes::default(), Shapes::default());
        for found in &r.uses {
            any.0 |= found.shapes.0.0;
            whole.0 |= found.shapes.1.0;
        }
        if !any.is_empty() || !whole.is_empty() {
            path_params.push((p, any, whole));
        }
    }
    let facts = s.listed_paths.as_deref_mut().expect("checked above");
    facts.returns = returns;
    facts.returns_params = returns_params;
    facts.path_params = path_params;
    // What callers read of the parameters is decided: their flows are needed no more. Each pass
    // of a cycle starts again from the local facts.
    facts
        .flows
        .retain(|f| !matches!(f.source, ListedSource::Param(_)));
    if facts.is_empty() {
        s.listed_paths = None;
    }
}
