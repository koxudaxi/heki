//! The steps of the walk back from an object to the objects it is, or is held by
//! ([`Extractor::object_steps`]): copies, attributes and items, what the function puts in its
//! containers, and what calls hand out of what they are given.

use super::{Extractor, reached_through};
use crate::consumption::{self, HandsOut};
use crate::invokes;
use crate::ownership::{self, Key, Place, Source};
use crate::resolver::{Callee, HandedPart, Val};
use heki_ir::walk::Def;
use heki_ir::{BasicBlock, BinOpKind, BlockId, InstKind, VarId};
use rustc_hash::FxHashMap;

/// The depth that stands for itself and every greater one.
const DEEP: u8 = 3;

/// An object the walk asks of: the one `var` holds, or one below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ObjectAt<'a> {
    pub var: VarId,
    /// How many attributes or items below the object of `var` it is, up to [`DEEP`]. An object
    /// taken for a deeper one than it is reaches the same roots, and may reach more.
    depth: u8,
    /// What holds it in the object of `var`, when the code says so.
    key: Option<Key<'a>>,
    /// Every object older than the call is a root ([`crate::OuterState`]), found along
    /// [`Extractor::object_steps`]; else only what a global or a closure cell holds.
    pub outer: bool,
    /// The object of a parameter is a root too. A change of one the facts of the parameters
    /// ([`crate::EffectSummary::mutates_params`]) hold leaves it out.
    pub params: bool,
}

impl<'a> ObjectAt<'a> {
    /// The object `var` holds.
    pub fn by(var: VarId) -> Self {
        Self {
            var,
            depth: 0,
            key: None,
            outer: false,
            params: false,
        }
    }

    /// This object, with every object older than the call as roots, those of the parameters
    /// when `params`.
    pub fn outer(self, params: bool) -> Self {
        Self {
            outer: true,
            params,
            ..self
        }
    }

    /// This object, or, when `below`, any object below it.
    pub fn or_below(self, below: bool) -> Self {
        let depth = if below { DEEP } else { self.depth };
        Self { depth, ..self }
    }

    pub fn is_below(self) -> bool {
        self.depth > 0
    }

    /// This object, when `var` holds the same object, or a new one with the same items.
    fn held_by(self, var: VarId) -> Self {
        Self { var, ..self }
    }

    /// This object, when it is one that `holder` holds at `key`.
    fn part_of(self, holder: VarId, key: Option<Key<'a>>) -> Self {
        Self {
            var: holder,
            depth: DEEP.min(self.depth + 1),
            key,
            ..self
        }
    }

    /// This object, below one that holds the items of `var` in another place.
    fn among(self, var: VarId) -> Option<Self> {
        let put = PutIn {
            items: true,
            ..PutIn::at(var, None)
        };
        self.put(put)
    }

    /// This object, below one that `put` puts something in.
    fn put(self, put: PutIn<'a>) -> Option<Self> {
        let apart = matches!((self.key, put.key), (Some(a), Some(b)) if a != b);
        let depth = if self.depth == DEEP {
            DEEP
        } else {
            self.depth.checked_sub(put.level)? + u8::from(put.items)
        };
        (!apart).then_some(Self {
            var: put.value,
            depth,
            key: None,
            ..self
        })
    }
}

/// What the function puts in an object it holds: a value, or the items of one.
#[derive(Debug, Clone, Copy)]
pub(super) struct PutIn<'a> {
    value: VarId,
    key: Option<Key<'a>>,
    items: bool,
    /// How many attributes or items below the object it is put, the first of them at `key`.
    level: u8,
    /// The store that leaves nothing else at `key`.
    replaces: Option<(BlockId, u32)>,
    /// The object is made with it.
    made: bool,
}

impl<'a> PutIn<'a> {
    fn at(value: VarId, key: Option<Key<'a>>) -> Self {
        Self {
            value,
            key,
            items: false,
            level: 1,
            replaces: None,
            made: false,
        }
    }
}

/// By the copy root of an object, what the function puts in it ([`Extractor::puts`]).
pub(super) type PutsIn<'a> = FxHashMap<VarId, Vec<PutIn<'a>>>;

impl<'a> Extractor<'a> {
    /// The objects one step back from `at`, each given to `step`: the holder of an object the
    /// instruction reads, and what was put in the container that holds it. What a call of a
    /// project function gives back is a root of the walk ([`super::Root::Result`]).
    pub(super) fn object_steps(&self, at: ObjectAt<'a>, mut step: impl FnMut(ObjectAt<'a>)) {
        if self.is_scalar(at.var) {
            return;
        }
        match self.shape.def(at.var) {
            Def::Phi(b, i) => (self.f.block(b).phis[i as usize].incoming.iter())
                .for_each(|(_, v)| step(at.held_by(*v))),
            Def::Inst(b, i) => {
                let kind = &self.f.block(b).insts[i as usize].kind;
                self.instruction_steps(at, (b, i), kind, &mut step);
            }
            Def::Param | Def::None => {}
        }
        if at.is_below() {
            self.put_in(at, false, &mut step);
        }
    }

    /// Whether `v` is text, a number or a truth value, which nothing changes and which holds no
    /// object.
    pub(super) fn is_scalar(&self, v: VarId) -> bool {
        matches!(self.val(v), Some(Val::Inst(class, _)) if invokes::SCALARS.contains(&class.as_str()))
    }

    /// The objects the function puts where `at` is, each given to `step`. When `replaced`, the
    /// object it is below keeps nothing of what it was made with there.
    fn put_in(&self, at: ObjectAt<'a>, replaced: bool, step: &mut dyn FnMut(ObjectAt<'a>)) {
        let puts = self.puts_in.get_or_init(|| self.puts());
        let puts = puts.get(&at.var).into_iter().flatten();
        puts.filter(|put| !(replaced && put.made))
            .filter_map(|put| at.put(*put))
            .for_each(step);
    }

    /// Whether the function stored another object at the key of `at` on every way to `place`
    /// (`draft["tags"] = []`), so what its holder came with is not read there. A store of a
    /// block an exception may leave early replaces nothing after the block.
    fn replaced(&self, at: ObjectAt<'a>, (block, index): (BlockId, u32)) -> bool {
        let puts = self.puts_in.get_or_init(|| self.puts());
        let mut puts = puts.get(&at.var).into_iter().flatten();
        puts.any(|put| {
            let same_key = at.key.is_some() && put.key == at.key;
            let stored = put.replaces.filter(|_| same_key);
            stored.is_some_and(|(b, i)| {
                if b == block {
                    return i < index;
                }
                self.f.block(b).exc_target.is_none() && self.shape.dominators().dominates(b, block)
            })
        })
    }

    /// [`Self::object_steps`] of the value the instruction `kind`, at `place`, defines: by the
    /// one table of what an instruction makes ([`ownership::source`]), and for what that leaves
    /// open by [`Self::given_steps`].
    fn instruction_steps(
        &self,
        at: ObjectAt<'a>,
        place: (BlockId, u32),
        kind: &'a InstKind,
        step: &mut dyn FnMut(ObjectAt<'a>),
    ) {
        if self.names_library(kind) {
            return;
        }
        if let Some((_, holder, part)) = self.part_handed_back(kind) {
            return step(match part {
                HandedPart::Itself => at.held_by(holder),
                HandedPart::Attr(attr) | HandedPart::Entry { attr, .. } => {
                    at.part_of(holder, Some(Key::Attr(attr)))
                }
            });
        }
        let callee = self.callees.get(&(place.0, place.1 as usize));
        if matches!(callee, Some(Callee::Project(..))) {
            return;
        }
        let part = |holder: VarId, step: &mut dyn FnMut(ObjectAt<'a>)| {
            let key = self.taken_from(at.var).and_then(|(_, key)| key);
            let part = at.part_of(self.shape.copy_root(holder), key);
            if self.replaced(part, place) {
                self.put_in(part, true, step);
            } else {
                step(part);
            }
        };
        let constructs = self.construction(kind).is_some();
        let every = |_: VarId| true;
        match ownership::source(self.f, kind, callee, constructs, self.cx.kb, &every) {
            Source::Same(v) => step(at.held_by(v)),
            Source::Element(holder) => part(holder, step),
            Source::ElementOr(holder, default) => {
                part(holder, step);
                step(at.held_by(default));
            }
            Source::Copy(copied) if at.is_below() => {
                copied.iter().for_each(|v| step(at.held_by(*v)));
            }
            Source::Slice(of) => {
                let class = match self.val(of).map(Val::closed) {
                    Some(Val::Inst(class, _)) => Some(class.as_str()),
                    _ => None,
                };
                // A slice of an object of another class may be a view of it.
                if class.is_some() && ownership::slice_copies(class) {
                    at.among(of).into_iter().for_each(step);
                } else {
                    step(at.part_of(of, None));
                }
            }
            Source::New | Source::Unknown => self.given_steps(at, kind, callee, step),
            Source::Copy(_) | Source::Held(_) | Source::HeldOr(..) | Source::Project => {}
        }
    }

    /// [`Self::object_steps`] of a value that may hold the objects of others, or be one, where no
    /// table of exact facts says so: what awaiting an object, entering a manager, joining two
    /// containers, and a library function give.
    fn given_steps(
        &self,
        at: ObjectAt<'a>,
        kind: &'a InstKind,
        callee: Option<&Callee>,
        step: &mut dyn FnMut(ObjectAt<'a>),
    ) {
        match kind {
            InstKind::Await { value, .. } => step(at.held_by(*value)),
            // The manager, a part of it, or what the generator it is made of yields.
            InstKind::EnterWith { mgr, .. } => step(at.part_of(*mgr, None)),
            InstKind::BinOp { op, lhs, rhs, .. } => {
                let joined = match op {
                    BinOpKind::Sub => &[*lhs][..],
                    BinOpKind::Add
                    | BinOpKind::BitAnd
                    | BinOpKind::BitOr
                    | BinOpKind::BitXor
                    | BinOpKind::Mult => &[*lhs, *rhs],
                    _ => &[],
                };
                (joined.iter().filter_map(|v| at.among(*v))).for_each(step);
            }
            InstKind::MethodCall { recv, method, .. }
                if method == "popleft" || reached_through(kind).is_some() =>
            {
                step(at.part_of(*recv, None));
            }
            InstKind::Call {
                args,
                kwargs,
                star_from,
                ..
            }
            | InstKind::MethodCall {
                args,
                kwargs,
                star_from,
                ..
            } => {
                if let Some((_, holder, _)) = self.attr_load(kind) {
                    return step(at.part_of(holder, None));
                }
                let Some(Callee::External(symbol)) = callee else {
                    return;
                };
                let unpacked = star_from.and_then(|i| args.get(usize::from(i)));
                // `sum(rows, start=[])` is `sum(rows, [])`.
                let start = kwargs.iter().filter(|k| k.0.as_deref() == Some("start"));
                let args: Vec<VarId> = args.iter().copied().chain(start.map(|k| k.1)).collect();
                let recv = match kind {
                    InstKind::MethodCall { recv, .. } => Some(*recv),
                    _ => None,
                };
                for (how, v) in consumption::handed_out(symbol, recv, &args) {
                    let from = match how {
                        HandsOut::Same => Some(at.held_by(v)),
                        HandsOut::Item => Some(at.part_of(v, None)),
                        HandsOut::Argument => at.put(PutIn::at(v, None)),
                        HandsOut::Items => at.among(v),
                        HandsOut::ItemsOfItems => at.among(v).map(|at| at.part_of(v, None)),
                    };
                    // `f(*xs)` passes the items of `xs`.
                    let of_items = |at: ObjectAt<'a>| at.part_of(v, None);
                    (from.map(|at| {
                        if unpacked == Some(&v) {
                            of_items(at)
                        } else {
                            at
                        }
                    }))
                    .into_iter()
                    .for_each(&mut *step);
                }
            }
            _ => {}
        }
    }

    /// What the function puts in each container and object it holds.
    fn puts(&self) -> PutsIn<'a> {
        let mut puts = PutsIn::default();
        let insts = |b: &'a BasicBlock| (0..).zip(&b.insts).map(move |(i, inst)| ((b.id, i), inst));
        for (place, inst) in self.f.blocks.iter().flat_map(insts) {
            let rebinds = matches!(
                inst.kind,
                InstKind::AttrStore { .. }
                    | InstKind::SubscriptStore {
                        is_slice: false,
                        ..
                    }
            );
            for store in ownership::stores(self.f, &inst.kind, &|k| self.shape.str_const(k)) {
                let mut from = match store.place {
                    Place::Object(holder) => Some((holder, store.key)),
                    Place::Global(_) | Place::Cell(_) => None,
                };
                for level in 1..=DEEP {
                    let Some((holder, key)) = from else { break };
                    let holder = self.shape.copy_root(holder);
                    puts.entry(holder).or_default().push(PutIn {
                        value: store.value,
                        key,
                        items: store.items,
                        level,
                        replaces: (rebinds && level == 1).then_some(place),
                        made: store.made,
                    });
                    from = self.taken_from(holder);
                }
            }
        }
        puts
    }

    /// The object `v` is taken out of, and what it is under there (`found.setdefault(key, [])`,
    /// `rows[0]`).
    fn taken_from(&self, v: VarId) -> Option<(VarId, Option<Key<'a>>)> {
        match &self.defs.get(&v)?.kind {
            InstKind::AttrLoad { obj, attr, .. } => Some((*obj, Some(Key::Attr(attr)))),
            InstKind::SubscriptLoad {
                obj,
                index,
                is_slice: false,
                key_const,
                ..
            } => {
                let index = || self.shape.int_const(*index).filter(|at| *at >= 0);
                let position = || index().map(Key::Position);
                let key = key_const.as_deref().map(Key::Item).or_else(position);
                Some((*obj, key))
            }
            kind @ InstKind::MethodCall { args, .. } => {
                let (_, holder) = reached_through(kind)?;
                let key = args.first().and_then(|k| self.shape.str_const(*k));
                Some((holder, key.map(Key::Item)))
            }
            _ => None,
        }
    }
}
