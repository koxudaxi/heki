//! Prototype facts of `heki inspect --states` (local, IR-free): the attributes and module
//! globals a function's branch conditions read, the sets of them that dominate one block
//! together, and the function's own rebinding writes with the kind of value they store and
//! whether they are a lazy initialization.

use crate::guards::lazy_init_branches;
use crate::resolver::Val;
use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BinOpKind, BlockId, ConstLiteral, InstKind, Terminator, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::rc::Rc;

/// The most tests one block keeps on its paths; past it the block's co-tests are open.
const MAX_TESTS: usize = 16;

/// What one function tests and how it rebinds state that outlives the call.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFacts {
    /// Each attribute or global a branch condition reads, once per branch.
    pub tests: Vec<StateTest>,
    /// The sets of tests (indices into `tests`) on every path past one branch, two or more.
    pub together: Vec<Vec<u16>>,
    /// Blocks whose tests ran past [`MAX_TESTS`]: their co-tests are unknown.
    pub open_blocks: u32,
    /// The function's own rebinding writes of attributes and globals.
    pub writes: Vec<StateWrite>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateSubject {
    /// `obj.attr` on an object of class `class`; `obj`: the copy root of the object, so tests
    /// of one object can be told from those of another in the same function.
    Attr {
        class: String,
        attr: String,
        obj: u32,
    },
    /// A module global, by fully qualified name.
    Global(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateTest {
    pub subject: StateSubject,
    pub span: Span,
    /// The test is a lazy initialization branch of the same object and attribute.
    pub lazy: bool,
}

/// The value a rebinding write stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredValue {
    /// An augmented assignment with a number (`self.pos += 1`).
    Augmented,
    /// A literal (`True`, `None`, `"done"`, `3`), or a module constant or class attribute
    /// read (`State.DONE`, `IDLE`).
    Constant,
    /// `del`, or a computed value.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateWrite {
    pub subject: StateSubject,
    pub span: Span,
    pub value: StoredValue,
    /// The write runs only where a lazy initialization test of the same object and name
    /// found it unset.
    pub lazy: bool,
}

/// The facts of `shape`'s function. `types` are its inferred values, `owner` the class of a
/// method, `global` the fully qualified name of a module-level name read in its module.
pub fn extract(
    shape: &FnShape<'_>,
    types: &FxHashMap<VarId, Val>,
    owner: Option<&str>,
    global: &dyn Fn(&str) -> String,
) -> Option<StateFacts> {
    let f = shape.f;
    if f.is_module_body || f.is_class_body {
        return None;
    }
    let root = |v: VarId| shape.copy_root(v);
    let class_of = |obj: VarId| -> Option<String> {
        let obj = root(obj);
        match types.get(&obj) {
            Some(Val::Inst(c, _)) => Some(c.clone()),
            _ => (f.params.first().is_some_and(|p| p.var == obj))
                .then(|| owner.map(str::to_owned))
                .flatten(),
        }
    };
    let module_of = |obj: VarId| -> Option<String> {
        match types.get(&root(obj)) {
            Some(Val::Ref(m)) => Some(m.clone()),
            _ => None,
        }
    };
    let subject_of_attr = |obj: VarId, attr: &str| -> Option<StateSubject> {
        if let Some(class) = class_of(obj) {
            return Some(StateSubject::Attr {
                class,
                attr: attr.to_owned(),
                obj: root(obj).0,
            });
        }
        module_of(obj).map(|m| StateSubject::Global(format!("{m}.{attr}")))
    };
    let dom = shape.dominators();
    let dominates = |a: BlockId, mut b: BlockId| loop {
        if a == b {
            return true;
        }
        match dom.strict_dominator(b) {
            Some(d) => b = d,
            None => return false,
        }
    };
    let lazy = lazy_init_branches(shape);
    let lazy_global = lazy_global_branches(shape);
    let lazy_attr_write = |b: BlockId, obj: VarId, attr: &str| {
        lazy.iter()
            .any(|l| l.attr == attr && root(l.obj) == root(obj) && dominates(l.init, b))
    };

    let mut facts = StateFacts::default();
    // Writes.
    for (bi, block) in f.blocks.iter().enumerate() {
        let b = BlockId(u32::try_from(bi).unwrap_or(u32::MAX));
        if !shape.reachable(b) {
            continue;
        }
        for inst in &block.insts {
            let (subject, value, is_lazy) = match &inst.kind {
                InstKind::AttrStore { obj, attr, value } => {
                    let Some(s) = subject_of_attr(*obj, attr) else {
                        continue;
                    };
                    let lazy = lazy_attr_write(b, *obj, attr);
                    (s, stored_value(shape, *value, attr), lazy)
                }
                InstKind::AttrDelete { obj, attr } => {
                    let Some(s) = subject_of_attr(*obj, attr) else {
                        continue;
                    };
                    (s, StoredValue::Other, false)
                }
                InstKind::StoreGlobal { name, value } => {
                    let lazy =
                        (lazy_global.iter()).any(|(n, init)| n == name && dominates(*init, b));
                    (
                        StateSubject::Global(global(name)),
                        stored_value(shape, *value, name),
                        lazy,
                    )
                }
                InstKind::Delete {
                    name, global: true, ..
                } => (
                    StateSubject::Global(global(name)),
                    StoredValue::Other,
                    false,
                ),
                _ => continue,
            };
            facts.writes.push(StateWrite {
                subject,
                span: inst.span,
                value,
                lazy: is_lazy,
            });
        }
    }
    // Tests, and the tests on every path past each branch, in one pass over the dominator tree.
    let lazy_tests: FxHashSet<(BlockId, VarId, &str)> = lazy
        .iter()
        .map(|l| (l.test, root(l.obj), l.attr.as_str()))
        .collect();
    let lazy_global_tests: FxHashSet<(BlockId, &str)> = lazy_global_tests(shape, &lazy_global);
    let mut past: Vec<Option<Option<Rc<Vec<u16>>>>> = vec![None; f.blocks.len()];
    let mut sets: FxHashSet<Vec<u16>> = FxHashSet::default();
    for &b in shape.rpo() {
        let before = match dom.strict_dominator(b) {
            Some(d) => past[d.0 as usize].clone().unwrap_or(None),
            None => Some(Rc::new(Vec::new())),
        };
        let here = match &f.block(b).terminator {
            Terminator::Branch { cond, .. } => {
                let mut read = Vec::new();
                read_condition(shape, *cond, &mut read);
                let mut new = before.as_deref().cloned();
                for (obj, name, span) in read {
                    let (subject, is_lazy) = match obj {
                        Some(obj) => {
                            let Some(s) = subject_of_attr(obj, &name) else {
                                continue;
                            };
                            let l = lazy_tests.contains(&(b, root(obj), name.as_str()));
                            (s, l)
                        }
                        None => {
                            let l = lazy_global_tests.contains(&(b, name.as_str()));
                            (StateSubject::Global(global(&name)), l)
                        }
                    };
                    let i = u16::try_from(facts.tests.len()).unwrap_or(u16::MAX);
                    facts.tests.push(StateTest {
                        subject,
                        span,
                        lazy: is_lazy,
                    });
                    if let Some(set) = new.as_mut()
                        && !is_lazy
                    {
                        set.push(i);
                    }
                }
                let new = new.filter(|s| s.len() <= MAX_TESTS);
                match &new {
                    Some(set) if set.len() >= 2 => {
                        sets.insert(set.clone());
                    }
                    Some(_) => {}
                    None => facts.open_blocks += 1,
                }
                new.map(Rc::new)
            }
            _ => before,
        };
        past[b.0 as usize] = Some(here);
    }
    let mut together: Vec<Vec<u16>> = sets.into_iter().collect();
    together.sort();
    facts.together = together;
    (!facts.tests.is_empty() || !facts.writes.is_empty()).then_some(facts)
}

/// What a branch condition reads: `(object, attribute, span)` for an attribute load, `(None,
/// name, span)` for a module global, through copies, `not`, comparisons, the merges of `and`
/// / `or` / conditional expressions, and `bool`, `len`, `isinstance`, `hasattr`, `callable`.
fn read_condition(shape: &FnShape<'_>, cond: VarId, out: &mut Vec<(Option<VarId>, String, Span)>) {
    let mut stack = vec![cond];
    let mut seen: FxHashSet<VarId> = stack.iter().copied().collect();
    while let Some(v) = stack.pop() {
        let mut next: Vec<VarId> = Vec::new();
        if let Some(inst) = shape.inst(v) {
            match &inst.kind {
                InstKind::Copy { src, .. } => next.push(*src),
                InstKind::UnaryOp { operand, .. } => next.push(*operand),
                InstKind::Compare { lhs, rhs, .. } => next.extend([*lhs, *rhs]),
                InstKind::AttrLoad { obj, attr, .. } => {
                    out.push((Some(*obj), attr.clone(), inst.span));
                }
                InstKind::LoadGlobal { name, .. } => out.push((None, name.clone(), inst.span)),
                InstKind::Call { callee, args, .. } => {
                    let builtin = matches!(
                        callee.as_str(),
                        "bool" | "len" | "isinstance" | "hasattr" | "callable"
                    );
                    if builtin && let Some(first) = args.first() {
                        next.push(*first);
                    }
                }
                _ => {}
            }
        } else if let heki_ir::walk::Def::Phi(b, i) = shape.def(v) {
            let phi = &shape.f.block(b).phis[i as usize];
            next.extend(phi.incoming.iter().map(|(_, w)| *w));
        }
        stack.extend(next.into_iter().filter(|w| seen.insert(*w)));
    }
}

/// The value `value` a write of `name` stores.
fn stored_value(shape: &FnShape<'_>, value: VarId, name: &str) -> StoredValue {
    match shape.inst(shape.copy_root(value)).map(|i| &i.kind) {
        Some(InstKind::Const { literal, .. }) => match literal {
            ConstLiteral::Other | ConstLiteral::Bytes => StoredValue::Other,
            _ => StoredValue::Constant,
        },
        Some(InstKind::LoadGlobal { .. }) => StoredValue::Constant,
        Some(InstKind::AttrLoad { obj, .. })
            if matches!(
                shape.inst(shape.copy_root(*obj)).map(|i| &i.kind),
                Some(InstKind::LoadGlobal { .. })
            ) =>
        {
            StoredValue::Constant
        }
        Some(InstKind::BinOp {
            op: BinOpKind::Add | BinOpKind::Sub,
            lhs,
            rhs,
            in_place: true,
            ..
        }) if reads_name(shape, *lhs, name)
            && matches!(
                shape.inst(shape.copy_root(*rhs)).map(|i| &i.kind),
                Some(InstKind::Const {
                    literal: ConstLiteral::Int(_) | ConstLiteral::Float(_),
                    ..
                }) | Some(InstKind::AttrLoad { .. } | InstKind::LoadGlobal { .. })
                    | Some(InstKind::Call { .. })
            ) =>
        {
            StoredValue::Augmented
        }
        _ => StoredValue::Other,
    }
}

fn reads_name(shape: &FnShape<'_>, v: VarId, name: &str) -> bool {
    match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
        Some(InstKind::AttrLoad { attr, .. }) => attr == name,
        Some(InstKind::LoadGlobal { name: n, .. }) => n == name,
        _ => false,
    }
}

/// The lazy initialization branches of module globals: `(name, init block)` of `if G is
/// None:` / `== None` / `if not G:` (the `then` block) and `is not None` / `if G:` (the
/// `else` block). Only a block the test alone leads to counts.
fn lazy_global_branches(shape: &FnShape<'_>) -> Vec<(String, BlockId)> {
    lazy_global_tests_of(shape)
        .into_iter()
        .map(|(name, _, init)| (name, init))
        .collect()
}

fn lazy_global_tests<'s>(
    shape: &FnShape<'_>,
    branches: &'s [(String, BlockId)],
) -> FxHashSet<(BlockId, &'s str)> {
    let tests = lazy_global_tests_of(shape);
    branches
        .iter()
        .flat_map(|(name, init)| {
            (tests.iter())
                .filter(move |(n, _, i)| n == name && i == init)
                .map(move |(_, test, _)| (*test, name.as_str()))
        })
        .collect()
}

fn lazy_global_tests_of(shape: &FnShape<'_>) -> Vec<(String, BlockId, BlockId)> {
    let mut out = Vec::new();
    for &b in shape.rpo() {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } = &shape.f.block(b).terminator
        else {
            continue;
        };
        // `(global name, the test is true when it is unset)`.
        let tested = |v: VarId| match shape.inst(shape.copy_root(v)).map(|i| &i.kind) {
            Some(InstKind::LoadGlobal { name, .. }) => Some(name.clone()),
            _ => None,
        };
        let is_none = |v: VarId| {
            matches!(
                shape.inst(shape.copy_root(v)).map(|i| &i.kind),
                Some(InstKind::Const {
                    literal: ConstLiteral::None,
                    ..
                })
            )
        };
        let found = match shape.inst(shape.copy_root(*cond)).map(|i| &i.kind) {
            Some(InstKind::Compare { op, lhs, rhs, .. }) if is_none(*rhs) => {
                use heki_ir::CompareOpKind as C;
                match op {
                    C::Is | C::Eq => tested(*lhs).map(|n| (n, true)),
                    C::IsNot | C::NotEq => tested(*lhs).map(|n| (n, false)),
                    _ => None,
                }
            }
            Some(InstKind::UnaryOp {
                op: heki_ir::UnaryOpKind::Not,
                operand,
                ..
            }) => tested(*operand).map(|n| (n, true)),
            Some(InstKind::LoadGlobal { name, .. }) => Some((name.clone(), false)),
            _ => None,
        };
        if let Some((name, unset_when_true)) = found {
            let init = if unset_when_true { *then_bb } else { *else_bb };
            if shape.preds(init).len() == 1 {
                out.push((name, b, init));
            }
        }
    }
    out
}
