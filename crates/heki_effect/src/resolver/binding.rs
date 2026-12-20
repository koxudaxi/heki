//! What a call binds to each parameter of a project function, as Python binds arguments: the one
//! rule the facts about parameters read. Pass 1 records the calls handing the caller's own
//! parameters on by the name they call ([`super::HandingCall`], [`super::forwarded::ForwardingCall`]),
//! which the completion of handed callables and of forwarded returns binds through [`Arguments`];
//! the completion of a module records by the inferred types what each call passes for the
//! parameters the private-class join reads (`fields::FieldValues::passed`), bound the same way.

use super::FunctionDecl;
use heki_ir::walk::{Def, FnShape};
use heki_ir::{IrFunction, VarId};

/// The arguments of one call, as [`Arguments::bound`] binds them to a callee's parameters.
pub(super) struct Arguments<'c, N, V> {
    /// How many positional arguments come before any `*` unpacking.
    pub positional: usize,
    /// The callee's parameter the first positional argument binds: 1 where the call binds the
    /// receiver itself (a method of an instance), 0 otherwise.
    pub first: u8,
    /// The keyword arguments, `**` unpackings without a name.
    pub keywords: &'c [(N, V)],
    /// A `*` or `**` unpacking may bind parameters no argument names.
    pub unpacked: bool,
}

/// The name of a keyword argument, `None` for a `**` unpacking.
pub(super) trait KeywordName {
    fn keyword(&self) -> Option<&str>;
}

impl KeywordName for Box<str> {
    fn keyword(&self) -> Option<&str> {
        Some(self)
    }
}

impl KeywordName for Option<String> {
    fn keyword(&self) -> Option<&str> {
        self.as_deref()
    }
}

/// What a call binds to one parameter of its callee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Bound {
    /// The positional argument at this index.
    Position(usize),
    /// The keyword argument at this index of [`Arguments::keywords`].
    Keyword(usize),
    /// Both a position and a keyword: the call raises `TypeError`.
    Twice,
    /// No argument names it, and an unpacking may bind it.
    Unpacked,
    /// Nothing: its default, or `TypeError` for a required one.
    Unbound,
}

impl<N: KeywordName, V> Arguments<'_, N, V> {
    /// What the call binds to parameter `k` of `callee`: a position binds only the parameters
    /// before `callee`'s `*` (or `*args`), a keyword only one a keyword can bind.
    pub(super) fn bound(&self, callee: &FunctionDecl, k: u8) -> Bound {
        let positional = (k >= self.first && k < callee.positional_params)
            .then(|| usize::from(k - self.first))
            .filter(|p| *p < self.positional);
        let by_keyword = (self.keywords.iter()).position(|(name, _)| {
            name.keyword()
                .is_some_and(|name| callee.keyword_param(name) == Some(usize::from(k)))
        });
        match (positional, by_keyword) {
            (Some(p), None) => Bound::Position(p),
            (None, Some(i)) => Bound::Keyword(i),
            (Some(_), Some(_)) => Bound::Twice,
            (None, None) if self.unpacked => Bound::Unpacked,
            (None, None) => Bound::Unbound,
        }
    }
}

/// The position of the parameter of `f` that `var` is, below 64 (the facts keep one bit per
/// parameter), never `*args` or `**kwargs`. Only the first 64 parameters are scanned: a
/// generated constructor storing each of hundreds of parameters reads each store in constant
/// time.
pub(super) fn own_param(f: &IrFunction, var: VarId) -> Option<u8> {
    let i = (f.params.iter().take(64)).position(|p| p.var == var)?;
    let p = &f.params[i];
    (!p.is_vararg && !p.is_kwarg).then(|| u8::try_from(i).ok())?
}

/// The values `var` of `f` may be through copies and one choice: each input of the choice its
/// copies start from, or that value itself.
pub(super) fn choices<'s>(
    shape: &'s FnShape<'_>,
    f: &'s IrFunction,
    var: VarId,
) -> impl Iterator<Item = VarId> + 's {
    let root = shape.copy_root(var);
    let incoming = match shape.def(root) {
        Def::Phi(block, i) => Some(&f.block(block).phis[i as usize].incoming),
        _ => None,
    };
    let itself = incoming.is_none().then_some(root);
    let inputs = incoming.into_iter().flatten();
    itself
        .into_iter()
        .chain(inputs.map(|(_, x)| shape.copy_root(*x)))
}
