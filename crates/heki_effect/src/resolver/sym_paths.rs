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

/// The symbolic path of `var`: how [`path_step`] builds it from texts, `__file__`, module
/// constants, and calls, through copies, phis (joined), loops over a display (its items joined),
/// and the unpacking of a display. A value whose steps go past [`MAX_PATH_STEPS`], or a phi
/// reached again before its own path is known (a loop's back edge), is unknown.
pub fn sym_path<'i>(
    def: &impl Fn(VarId) -> Option<&'i Inst>,
    name_of: &impl Fn(VarId) -> Option<String>,
    reads: &PathReads<'_>,
    var: VarId,
) -> SymPath {
    let mut walk = Walk {
        def,
        name_of,
        reads,
        steps: 0,
        open_phis: Vec::new(),
    };
    walk.path(var)
}

struct Walk<'w, 'r, D, N> {
    def: &'w D,
    name_of: &'w N,
    reads: &'w PathReads<'r>,
    steps: usize,
    open_phis: Vec<VarId>,
}

impl<'i, D, N> Walk<'_, '_, D, N>
where
    D: Fn(VarId) -> Option<&'i Inst>,
    N: Fn(VarId) -> Option<String>,
{
    fn path(&mut self, var: VarId) -> SymPath {
        self.steps += 1;
        if self.steps > MAX_PATH_STEPS {
            return SymPath::UNKNOWN;
        }
        let mut inputs = Vec::new();
        if (self.reads.phi_inputs)(var, &mut inputs) {
            return self.phi(var, &inputs);
        }
        match path_step(self.def, self.name_of, var) {
            PathStep::Text(text) => SymPath::of_text(text),
            PathStep::ModuleFile => SymPath::based(PathBase::ModuleFile(self.reads.module.into())),
            PathStep::Copy(src) => self.path(src),
            PathStep::Join(lhs, rhs) => {
                let lhs = self.path(lhs);
                let rhs = self.path(rhs);
                lhs.joined(rhs)
            }
            PathStep::Concat(lhs, rhs) => {
                let lhs = self.path(lhs);
                match self.text(rhs) {
                    Some(text) if text.starts_with('/') => lhs.pushed_text(&text),
                    _ => lhs.last_unknown(),
                }
            }
            PathStep::Parent(obj) => self.path(obj).push(PathSegment::Parent),
            PathStep::Function(name, args) => self.function(&name, args),
            PathStep::Method(method, recv, args) => self.method(method, recv, args),
            PathStep::Other(inst) => inst.map_or(SymPath::UNKNOWN, |i| self.other(i)),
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

    fn phi(&mut self, var: VarId, inputs: &[VarId]) -> SymPath {
        if self.open_phis.contains(&var) {
            return SymPath::UNKNOWN;
        }
        self.open_phis.push(var);
        let mut out: Option<SymPath> = None;
        for &input in inputs {
            let path = self.path(input);
            out = Some(match out {
                None => path,
                Some(p) => p.join(&path),
            });
        }
        self.open_phis.pop();
        out.unwrap_or(SymPath::UNKNOWN)
    }

    /// The paths of `items` joined.
    fn joined_items(&mut self, items: &[VarId]) -> SymPath {
        let mut out: Option<SymPath> = None;
        for &item in items {
            let path = self.path(item);
            out = Some(match out {
                None => path,
                Some(p) => p.join(&path),
            });
        }
        out.unwrap_or(SymPath::UNKNOWN)
    }

    fn function(&mut self, name: &str, args: &[VarId]) -> SymPath {
        match name {
            "os.path.dirname" => match args {
                [arg] => self.path(*arg).push(PathSegment::Parent),
                _ => SymPath::UNKNOWN,
            },
            "pathlib.Path" | "pathlib.PurePath" if args.is_empty() => {
                SymPath::based(PathBase::WorkingDirectory)
            }
            "pathlib.Path" | "pathlib.PurePath" | "os.path.join" => self.joined_args(args),
            // `str`, `os.fspath`, `os.path.abspath`, `os.path.realpath`, `os.path.normpath`:
            // the same file.
            _ => match args {
                [arg] => self.path(*arg),
                _ => SymPath::UNKNOWN,
            },
        }
    }

    /// `first / rest[0] / ...`.
    fn joined_args(&mut self, args: &[VarId]) -> SymPath {
        let Some((first, rest)) = args.split_first() else {
            return SymPath::UNKNOWN;
        };
        let first = self.path(*first);
        rest.iter().fold(first, |p, a| {
            let next = self.path(*a);
            p.joined(next)
        })
    }

    fn method(&mut self, method: &str, recv: VarId, args: &[VarId]) -> SymPath {
        let path = self.path(recv);
        match method {
            "joinpath" => args.iter().fold(path, |p, a| {
                let next = self.path(*a);
                p.joined(next)
            }),
            "with_name" => match args.first().and_then(|a| self.text(*a)) {
                Some(name) if !name.contains('/') && !path.is_unknown() => {
                    path.push(PathSegment::Parent).pushed_text(&name)
                }
                _ => path.last_unknown(),
            },
            "with_suffix" => {
                let suffix = args.first().and_then(|a| self.text(*a));
                match (path.segments.last(), suffix) {
                    (Some(PathSegment::Name(last)), Some(suffix)) => {
                        let stem = match last.rfind('.') {
                            Some(dot) if dot > 0 => &last[..dot],
                            _ => last.as_str(),
                        };
                        let name = format!("{stem}{suffix}");
                        path.push(PathSegment::Parent).push(PathSegment::Name(name))
                    }
                    _ => path.last_unknown(),
                }
            }
            // `resolve`, `absolute`: the same file.
            _ => path,
        }
    }

    /// A module constant, a module string constant, the call of a named object, an item of a
    /// display a loop or an unpacking takes.
    fn other(&mut self, inst: &Inst) -> SymPath {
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
                Some(items) => self.joined_items(items),
                None => SymPath::UNKNOWN,
            },
            InstKind::SubscriptLoad { obj, index, .. } => {
                match (self.display(*obj), self.index(*index)) {
                    (Some(items), Some(i)) => {
                        let at = if i < 0 {
                            items.len().checked_sub(i.unsigned_abs() as usize)
                        } else {
                            usize::try_from(i).ok()
                        };
                        at.and_then(|at| items.get(at))
                            .map_or(SymPath::UNKNOWN, |item| self.path(*item))
                    }
                    _ => SymPath::UNKNOWN,
                }
            }
            _ => SymPath::UNKNOWN,
        }
    }

    /// The items of the tuple, list, or set display `var` is, through copies.
    fn display(&self, mut var: VarId) -> Option<&'i [VarId]> {
        loop {
            match &(self.def)(var)?.kind {
                InstKind::Copy { src, .. } => var = *src,
                InstKind::AllocBuiltin {
                    kind: BuiltinKind::Tuple | BuiltinKind::List | BuiltinKind::Set,
                    elems,
                    ..
                } => return Some(elems),
                _ => return None,
            }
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
