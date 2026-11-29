//! Symbolic paths (`path-boundaries`): where a path value starts and the segments after it, read
//! from the steps [`path_step`] decomposes a value into, with an unknown part kept as unknown.

use super::{PathStep, path_step};
use heki_ir::{BuiltinKind, ConstLiteral, Inst, InstKind, VarId};
use serde::{Deserialize, Serialize};

/// Where a path starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathBase {
    /// The file of the module (`__file__`), by the module's name.
    ModuleFile(String),
    /// The file system's root: the text starts with `/`.
    Absolute,
    /// The working directory: a relative text, which the process resolves where it runs.
    WorkingDirectory,
    /// Where the path of another module's constant starts, by the constant's name: a module
    /// constant built from an imported one (`EXPECTED = conftest.DATA / "expected"`), placed when
    /// it is read ([`super::ProjectDecls::path_constant`]).
    Constant(String),
    /// The result of a call of the named object (`stored_expected("a.txt")`), by its name.
    Result(String),
    /// A value heki cannot place: a parameter, an attribute, a call it does not name.
    Unknown,
}

/// One segment after a path's base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathSegment {
    Name(String),
    /// `..`, `.parent`, `os.path.dirname`.
    Parent,
    /// A segment whose text heki does not know (a parameter, a loop over several names).
    Unknown,
}

/// A path value: its base and the segments after it, at most [`MAX_PATH_SEGMENTS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymPath {
    pub base: PathBase,
    pub segments: Vec<PathSegment>,
}

/// The segments a path keeps: past them its value is unknown.
pub const MAX_PATH_SEGMENTS: usize = 16;

/// The values [`sym_path`] reads for one path, at most: past them the path is unknown.
const MAX_PATH_STEPS: usize = 64;

impl SymPath {
    pub const UNKNOWN: Self = Self {
        base: PathBase::Unknown,
        segments: Vec::new(),
    };

    fn based(base: PathBase) -> Self {
        Self {
            base,
            segments: Vec::new(),
        }
    }

    pub fn is_unknown(&self) -> bool {
        self.base == PathBase::Unknown
    }

    /// The path a text names: from the root for `/...`, else from the working directory.
    fn of_text(text: &str) -> Self {
        let base = if text.starts_with('/') {
            PathBase::Absolute
        } else {
            PathBase::WorkingDirectory
        };
        Self::based(base).pushed_text(text)
    }

    fn push(mut self, segment: PathSegment) -> Self {
        if self.is_unknown() {
            return self;
        }
        if self.segments.len() >= MAX_PATH_SEGMENTS {
            return Self::UNKNOWN;
        }
        self.segments.push(segment);
        self
    }

    /// `base` with the segments of `self` after it: the path of a constant built from the
    /// constant `base` is the path of.
    pub(crate) fn placed_on(self, base: Self) -> Self {
        self.segments.into_iter().fold(base, Self::push)
    }

    /// The path with the segments of a relative text after it.
    fn pushed_text(self, text: &str) -> Self {
        text.split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .fold(self, |p, s| {
                p.push(match s {
                    ".." => PathSegment::Parent,
                    _ => PathSegment::Name(s.to_owned()),
                })
            })
    }

    /// `self / other`: a path from the root or of unknown base replaces `self`'s, which is kept
    /// unknown for the latter; the segments of one from the working directory follow `self`'s.
    fn joined(self, other: Self) -> Self {
        match other.base {
            PathBase::Absolute => other,
            PathBase::WorkingDirectory => other.segments.into_iter().fold(self, Self::push),
            // A name heki does not know is taken as relative, one segment: `ROOT / name`.
            PathBase::Unknown => self.push(PathSegment::Unknown),
            PathBase::ModuleFile(_) | PathBase::Constant(_) | PathBase::Result(_) => other,
        }
    }

    /// The path with its last segment replaced by one heki does not know (`with_suffix`, text
    /// appended with `+`).
    fn last_unknown(self) -> Self {
        self.push(PathSegment::Parent).push(PathSegment::Unknown)
    }

    /// The path both `self` and `other` can be: the same, or the segments they share, then an
    /// unknown one, after the same base.
    fn join(self, other: &Self) -> Self {
        if &self == other {
            return self;
        }
        if self.base != other.base || self.is_unknown() {
            return Self::UNKNOWN;
        }
        let shared = (self.segments.iter())
            .zip(&other.segments)
            .take_while(|(a, b)| a == b)
            .count();
        let mut out = self;
        out.segments.truncate(shared);
        out.push(PathSegment::Unknown)
    }
}

/// What [`sym_path`] reads besides the instructions.
pub struct PathReads<'r> {
    /// The module whose `__file__` the code reads.
    pub module: &'r str,
    /// The path of a module constant the instruction reads (`EXPECTED`, `conftest.EXPECTED`).
    pub constant: &'r dyn Fn(&Inst) -> Option<SymPath>,
    /// The text of a module string constant the instruction reads.
    pub text: &'r dyn Fn(&Inst) -> Option<String>,
    /// The inputs of a phi (`true`), or `false` for any other value.
    pub phi_inputs: &'r dyn Fn(VarId, &mut Vec<VarId>) -> bool,
}

/// The symbolic path of `var`: the chain of steps [`path_step`] builds it by, from its base (a
/// text, `__file__`, a module constant, a call's result, a phi, a loop over a display, the
/// unpacking of one). The operands a chain takes (the right side of `/`, the inputs of a phi,
/// the items of a display) are chains of their own whose operands are read as values only, so
/// the walk nests two chains deep: a loop's back edge ends there, unknown. Past
/// [`MAX_PATH_STEPS`] values the path is unknown.
pub fn sym_path<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    reads: &PathReads<'_>,
    var: VarId,
) -> SymPath {
    let walk = Walk {
        def,
        name_of,
        reads,
        steps: std::cell::Cell::new(0),
    };
    let value = |v: VarId| walk.chain(v, &|w| walk.value(w));
    walk.chain(var, &value)
}

struct Walk<'w, 'r, D, N> {
    def: &'w D,
    name_of: &'w N,
    reads: &'w PathReads<'r>,
    steps: std::cell::Cell<usize>,
}

/// One step of a chain after its base, applied innermost first.
enum Op {
    Join(SymPath),
    /// `+ text`, or `+` of a value heki does not know (`None`).
    Concat(Option<String>),
    Parent,
    WithName(Option<String>),
    WithSuffix(Option<String>),
}

impl SymPath {
    fn then(self, op: Op) -> Self {
        match op {
            Op::Join(other) => self.joined(other),
            Op::Concat(Some(text)) if text.starts_with('/') => self.pushed_text(&text),
            Op::Concat(_) => self.last_unknown(),
            Op::Parent => self.push(PathSegment::Parent),
            Op::WithName(Some(name)) if !name.contains('/') && !self.is_unknown() => {
                self.push(PathSegment::Parent).pushed_text(&name)
            }
            Op::WithName(_) => self.last_unknown(),
            Op::WithSuffix(suffix) => match (self.segments.last(), suffix) {
                (Some(PathSegment::Name(last)), Some(suffix)) => {
                    let stem = match last.rfind('.') {
                        Some(dot) if dot > 0 => &last[..dot],
                        _ => last.as_str(),
                    };
                    let name = format!("{stem}{suffix}");
                    self.push(PathSegment::Parent).push(PathSegment::Name(name))
                }
                _ => self.last_unknown(),
            },
        }
    }

    /// The path all of `paths` can be ([`Self::join`]); unknown for none.
    fn join_all(paths: impl IntoIterator<Item = Self>) -> Self {
        paths
            .into_iter()
            .reduce(|a, b| a.join(&b))
            .unwrap_or(Self::UNKNOWN)
    }
}

impl<'i, D, N> Walk<'_, '_, D, N>
where
    D: Fn(VarId) -> Option<&'i Inst>,
    N: Fn(VarId) -> Option<String>,
{
    /// Whether the walk may read one more value.
    fn step(&self) -> bool {
        self.steps.set(self.steps.get() + 1);
        self.steps.get() <= MAX_PATH_STEPS
    }

    /// The path of `var` from the base of its chain, its operands read by `operand`.
    fn chain(&self, var: VarId, operand: &dyn Fn(VarId) -> SymPath) -> SymPath {
        let mut ops: Vec<Op> = Vec::new();
        let mut cur = var;
        let base = loop {
            if !self.step() {
                return SymPath::UNKNOWN;
            }
            let mut inputs = Vec::new();
            if (self.reads.phi_inputs)(cur, &mut inputs) {
                break SymPath::join_all(inputs.into_iter().map(operand));
            }
            match path_step(self.def, self.name_of, cur) {
                PathStep::Text(text) => break SymPath::of_text(text),
                PathStep::ModuleFile => {
                    break SymPath::based(PathBase::ModuleFile(self.reads.module.into()));
                }
                PathStep::Copy(src) => cur = src,
                PathStep::Join(lhs, rhs) => {
                    ops.push(Op::Join(operand(rhs)));
                    cur = lhs;
                }
                PathStep::Concat(lhs, rhs) => {
                    ops.push(Op::Concat(self.text(rhs)));
                    cur = lhs;
                }
                PathStep::Parent(obj) => {
                    ops.push(Op::Parent);
                    cur = obj;
                }
                PathStep::Function(name, args) => match (name.as_str(), args) {
                    ("os.path.dirname", [arg]) => {
                        ops.push(Op::Parent);
                        cur = *arg;
                    }
                    ("pathlib.Path" | "pathlib.PurePath", []) => {
                        break SymPath::based(PathBase::WorkingDirectory);
                    }
                    ("pathlib.Path" | "pathlib.PurePath" | "os.path.join", [first, rest @ ..]) => {
                        ops.extend(rest.iter().rev().map(|a| Op::Join(operand(*a))));
                        cur = *first;
                    }
                    // `str`, `os.fspath`, `os.path.abspath`, `os.path.realpath`,
                    // `os.path.normpath`: the same file.
                    (_, [arg]) => cur = *arg,
                    _ => break SymPath::UNKNOWN,
                },
                PathStep::Method(method, recv, args) => {
                    let text = || args.first().and_then(|a| self.text(*a));
                    match method {
                        "joinpath" => ops.extend(args.iter().rev().map(|a| Op::Join(operand(*a)))),
                        "with_name" => ops.push(Op::WithName(text())),
                        "with_suffix" => ops.push(Op::WithSuffix(text())),
                        // `resolve`, `absolute`: the same file.
                        _ => {}
                    }
                    cur = recv;
                }
                PathStep::Other(inst) => {
                    break inst.map_or(SymPath::UNKNOWN, |i| self.base(i, operand));
                }
            }
        };
        ops.into_iter().rev().fold(base, SymPath::then)
    }

    /// The path of `var` read as a value: a text, `__file__`, a module constant; any other is
    /// unknown.
    fn value(&self, var: VarId) -> SymPath {
        if !self.step() {
            return SymPath::UNKNOWN;
        }
        match path_step(self.def, self.name_of, var) {
            PathStep::Text(text) => SymPath::of_text(text),
            PathStep::ModuleFile => SymPath::based(PathBase::ModuleFile(self.reads.module.into())),
            PathStep::Other(Some(inst)) => self.base(inst, &|_| SymPath::UNKNOWN),
            _ => SymPath::UNKNOWN,
        }
    }

    /// The text of a literal or of a module string constant.
    fn text(&self, var: VarId) -> Option<String> {
        let inst = (self.def)(var)?;
        match &inst.kind {
            InstKind::Const {
                literal: ConstLiteral::Str(text),
                ..
            } => Some(text.clone()),
            _ => (self.reads.text)(inst),
        }
    }

    /// A chain's base: a module constant, a module string constant, the call of a named object,
    /// the items of a display a loop iterates (joined) or an unpacking takes, read by `operand`.
    fn base(&self, inst: &Inst, operand: &dyn Fn(VarId) -> SymPath) -> SymPath {
        if let Some(path) = (self.reads.constant)(inst) {
            return path;
        }
        if let Some(text) = (self.reads.text)(inst) {
            return SymPath::of_text(&text);
        }
        match &inst.kind {
            InstKind::Call {
                callee_var: Some(callee),
                ..
            } => (self.name_of)(*callee).map_or(SymPath::UNKNOWN, |name| {
                SymPath::based(PathBase::Result(name))
            }),
            InstKind::IterNext { iter, .. } => match self.display_of_iterator(*iter) {
                Some(items) => SymPath::join_all(items.iter().map(|v| operand(*v))),
                None => SymPath::UNKNOWN,
            },
            InstKind::SubscriptLoad { obj, index, .. } => {
                let item = match (self.display(*obj), self.index(*index)) {
                    (Some(items), Some(i)) if i < 0 => items
                        .len()
                        .checked_sub(usize::try_from(i.unsigned_abs()).unwrap_or(usize::MAX))
                        .and_then(|at| items.get(at)),
                    (Some(items), Some(i)) => usize::try_from(i).ok().and_then(|at| items.get(at)),
                    _ => None,
                };
                item.map_or(SymPath::UNKNOWN, |v| operand(*v))
            }
            _ => SymPath::UNKNOWN,
        }
    }

    /// The items of the tuple, list, or set display `var` is, through one copy.
    fn display(&self, var: VarId) -> Option<&'i [VarId]> {
        let inst = (self.def)(var)?;
        let inst = match &inst.kind {
            InstKind::Copy { src, .. } => (self.def)(*src)?,
            _ => inst,
        };
        match &inst.kind {
            InstKind::AllocBuiltin {
                kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                elems,
                ..
            } => Some(elems),
            _ => None,
        }
    }

    /// The items of the display a loop's iterator iterates.
    fn display_of_iterator(&self, iter: VarId) -> Option<&'i [VarId]> {
        match &(self.def)(iter)?.kind {
            InstKind::MakeIter { iterable, .. } => self.display(*iterable),
            _ => None,
        }
    }

    fn index(&self, var: VarId) -> Option<i64> {
        match &(self.def)(var)?.kind {
            InstKind::Const {
                literal: ConstLiteral::Int(i),
                ..
            } => Some(*i),
            _ => None,
        }
    }
}
