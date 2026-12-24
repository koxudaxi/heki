//! The parties a function starts beside its own code (`heki_kb::Starts`): child processes,
//! programs run in place of the process, threads, and the workers of pools. The effect of a
//! start (`ExecEffectKind::ProcessStart`, `ExecEffectKind::ThreadStart`) reaches the callers
//! as every effect does. What the function hands the party, and what it does with the object
//! ending it, is kept for each call here ([`crate::EffectSummary::party_starts`]), only while a
//! reader of starts runs (`heki inspect`).

use crate::Val;
use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, InstKind, Terminator, VarId};
use serde::{Deserialize, Serialize};

/// Whether `val` is a future or a task, which a call that makes a task of a coroutine
/// (`asyncio.ensure_future`) returns as it is or refuses: it starts nothing.
pub fn is_future(val: Option<&Val>) -> bool {
    matches!(val, Some(Val::Inst(class, _)) if heki_kb::FUTURE_CLASSES.contains(&class.as_str()))
}

/// One call of the function that starts a party.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyStart {
    /// The call.
    pub span: Span,
    /// The library call, as its `[[starts]]` row names it.
    pub symbol: String,
    pub party: heki_kb::Party,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argv: Option<PartyValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<PartyValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PartyValue>,
    /// The callable the party runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PartyValue>,
    /// The call waits for the party to end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    /// What the function does with the object ending the party; none when the row names no
    /// such object, or the call does not define it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<HandleUses>,
}

impl PartyStart {
    /// The start of `party` that the project's configuration says the function `symbol`, defined
    /// at `span`, makes.
    pub(crate) fn declared(party: heki_kb::Party, symbol: String, span: Span) -> Self {
        Self {
            span,
            symbol,
            party,
            argv: None,
            env: None,
            cwd: None,
            target: None,
            waits: false,
            handle: None,
        }
    }

    /// Clear the places of the call and of what it hands the party: the function's own, which
    /// its callers never copy (`heki inspect` reads them from the function's summary).
    pub(crate) fn without_locations(&mut self) {
        let none = Span { start: 0, end: 0 };
        self.span = none;
        let values = [
            &mut self.argv,
            &mut self.env,
            &mut self.cwd,
            &mut self.target,
        ];
        for value in values.into_iter().flatten() {
            value.span = value.span.map(|_| none);
        }
        for (_, span) in self.handle.iter_mut().flat_map(|h| &mut h.ends) {
            *span = none;
        }
    }
}

/// A value a call hands a party: the variable's name when the source names it, else the
/// expression computing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyValue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Span>,
    /// Bit `i`: the value may be the function's parameter `i`.
    #[serde(default, skip_serializing_if = "crate::no_params")]
    pub params: u64,
}

/// What a function does with the object whose methods end a party it starts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandleUses {
    /// The calls of a method ending the party, by method, and the `with` statements over the
    /// object (`with`), each at its span.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ends: Vec<(String, Span)>,
    /// The function returns the object: as its result (`Some(None)`), or as item `i` of the
    /// tuple it returns (`Some(Some(i))`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<Option<u8>>,
    /// The attributes (`self._process`) and module globals holding the object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_in: Vec<String>,
}

/// A start whose object ending the party is `handle`, which the methods `ends` end.
pub(crate) struct Pending<'k> {
    pub start: PartyStart,
    pub handle: Option<VarId>,
    pub ends: &'k [String],
}

/// The starts of the function of `shape`, each with what the function does with its object
/// ending the party, read in one pass over the function.
pub(crate) fn with_handle_uses(shape: &FnShape<'_>, pending: Vec<Pending<'_>>) -> Vec<PartyStart> {
    let f = shape.f;
    // Each start's object, and what awaiting it gives (`await asyncio.create_subprocess_exec()`).
    let mut roots: Vec<Vec<VarId>> = (pending.iter())
        .map(|p| p.handle.map(|h| shape.copy_root(h)).into_iter().collect())
        .collect();
    let mut uses: Vec<HandleUses> = vec![HandleUses::default(); pending.len()];
    let held = |roots: &[Vec<VarId>], v: VarId| -> Vec<usize> {
        let v = shape.copy_root(v);
        (roots.iter().enumerate())
            .filter(|(_, r)| r.contains(&v))
            .map(|(i, _)| i)
            .collect()
    };
    let place = |obj: VarId, attr: &str| {
        let holder = (f.source_var_name(obj)).map_or_else(String::new, |name| format!("{name}."));
        format!("{holder}{attr}")
    };
    // An object loaded from an attribute lives on in it.
    for (i, root) in roots.iter().enumerate() {
        if let Some(InstKind::AttrLoad { obj, attr, .. }) =
            root.first().and_then(|r| shape.inst(*r)).map(|i| &i.kind)
        {
            uses[i].kept_in.push(place(*obj, attr));
        }
    }
    for bb in &f.blocks {
        for inst in &bb.insts {
            match &inst.kind {
                InstKind::Await { dst, value } => {
                    for i in held(&roots, *value) {
                        roots[i].push(shape.copy_root(*dst));
                    }
                }
                InstKind::MethodCall { recv, method, .. } => {
                    for i in held(&roots, *recv) {
                        if pending[i].ends.contains(method) {
                            uses[i].ends.push((method.clone(), inst.span));
                        }
                    }
                }
                InstKind::EnterWith { mgr, .. } => {
                    for i in held(&roots, *mgr) {
                        if pending[i].ends.iter().any(|m| m == "__exit__") {
                            uses[i].ends.push(("with".to_owned(), inst.span));
                        }
                    }
                }
                InstKind::AttrStore { obj, attr, value } => {
                    for i in held(&roots, *value) {
                        uses[i].kept_in.push(place(*obj, attr));
                    }
                }
                InstKind::StoreGlobal { name, value } => {
                    for i in held(&roots, *value) {
                        uses[i].kept_in.push(name.clone());
                    }
                }
                _ => {}
            }
        }
        if let Terminator::Return(Some(v)) = bb.terminator {
            for i in held(&roots, v) {
                uses[i].returned = Some(None);
            }
            for (item, element) in returned_items(shape, v) {
                for i in held(&roots, element) {
                    uses[i].returned = uses[i].returned.or(Some(Some(item)));
                }
            }
        }
    }
    pending
        .into_iter()
        .zip(uses)
        .map(|(p, uses)| PartyStart {
            handle: p.handle.map(|_| uses),
            ..p.start
        })
        .collect()
}

/// The items of the tuple display `v` is, by position, up to the first starred one.
fn returned_items(shape: &FnShape<'_>, v: VarId) -> Vec<(u8, VarId)> {
    let root = shape.copy_root(v);
    let Some(InstKind::AllocBuiltin {
        kind: BuiltinKind::Tuple,
        elems,
        ..
    }) = shape.inst(root).map(|i| &i.kind)
    else {
        return Vec::new();
    };
    let starred = (shape.first_starred(root)).map_or(elems.len(), |s| s as usize);
    (elems.iter().take(starred).enumerate())
        .filter_map(|(i, e)| Some((u8::try_from(i).ok()?, *e)))
        .collect()
}
