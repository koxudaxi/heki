//! The reads of attributes of a function ([`TypedFieldReadSite`], [`UnresolvedAccessSite`]), with
//! the entries each reads of the mapping the attribute holds ([`EntriesRead`]): what every use of
//! the value read does with it, through its copies and joins.

use super::{Extractor, Owner};
use crate::environment::AccessKind;
use crate::resolver::stores::AttrName;
use crate::resolver::{Asker, Callee, InstReach, SubscriptRead, Val, subscript_read};
use crate::types::{Excluded, Opening, Ty};
use crate::{Access, EntriesRead, ReadKind, TypedFieldReadSite, UnresolvedAccessSite};
use heki_ast::Span;
use heki_ir::walk::{Budget, Use, Visit, reach};
use heki_ir::{
    BinOpKind, BlockId, CompareOpKind, InstKind, Terminator, UNPACKED, UnaryOpKind, VarId,
};

/// The methods a lookup of a key may run: the library's own call each other on the mapping
/// (`dict[key]` calls `__missing__`, and `Mapping.get` calls `__getitem__`).
const LOOKUPS: &[&str] = &[
    "__getitem__",
    "__missing__",
    "__contains__",
    "get",
    "pop",
    "setdefault",
];

/// What one use of a value does with the mapping it holds.
enum EntryUse {
    /// The variable it defines holds the mapping too.
    Holds(VarId),
    Reads(EntriesRead),
}

impl Extractor<'_> {
    /// Whether the type of `var` says it may be another value ([`Ty::candidate`]) where the function
    /// runs.
    pub(super) fn is_candidate(&self, var: VarId) -> bool {
        let why = (self.inferred.stored(var).flatten()).and_then(Ty::candidate);
        let of_tests = Some(Opening::ClassValue {
            in_production: false,
        });
        why.is_some() && (why != of_tests || self.cx.asker() == Asker::Tests)
    }

    /// [`crate::TypeCtx::reads_unstored`] in the function, each value walked through once.
    pub(super) fn may_hold_unstored(&self, var: VarId) -> bool {
        let shape = (self.shape, &self.types);
        (self.cx).reads_unstored(var, shape, &|v| self.val(v), &self.unstored)
    }

    /// Read of attribute `attr` on the object `owner`, when it has a project class or is the
    /// class object of one (`Model.KIND`, `cls.KIND`, `kind.KIND` of a `kind: type[Model]`).
    /// `value` is the variable that holds what the read gives, `None` when heki does not see it.
    pub(super) fn typed_read(
        &mut self,
        owner: Owner,
        attr: &str,
        kind: ReadKind,
        value: Option<VarId>,
        span: Span,
    ) {
        let entries = self.entries_read(attr, kind, value);
        let project = self.cx.project;
        self.keep_access(self.reads_guarded(attr), span, owner.var);
        // A read through classes heki guessed is one of those that may have the name; when none
        // can, heki cannot tell the object's class. A declared class keeps the read: the
        // declaration states what the object is.
        let guessed = owner.guessed && !owner.typed_classes.is_empty();
        let typed_classes: Vec<String> = (owner.typed_classes.into_iter())
            .filter(|c| !guessed || project.may_have_attr(c, attr))
            .collect();
        let no_candidate = guessed && typed_classes.is_empty();
        if no_candidate
            || owner
                .var
                .map_or(owner.unknown_class, |v| self.unknown_class(v))
        {
            let read = (attr, Access::Read(kind));
            self.unresolved_access_site(read, owner.var, entries.clone(), span);
        }
        if let Some(var) = owner.var
            && let Some((module, true)) = self.named_holder(var)
        {
            let module = module.to_owned();
            self.namespace_access(&module, attr, AccessKind::NamespaceRead(Some(kind)), span);
        }
        // A read through a protocol declaring the attribute is one of every class implementing
        // it; the read contracts judge it by the protocol, the type the code reads it through.
        let protocol = match owner.value.as_deref() {
            Some(Val::Inst(c, _)) => project.is_protocol(c).then(|| c.clone()),
            _ => owner.var.and_then(|v| self.typed_protocol(v)),
        }
        .filter(|p| project.protocol_declares(p, attr));
        let held = (owner.var.and_then(|v| self.val(v))).or(owner.value.as_deref());
        let candidate = matches!(held, Some(Val::Open(_)));
        let class_object = held
            .and_then(|v| v.closed().class_object(project))
            .map(str::to_owned);
        // A class object typed `type[P]` reads the attribute of the class implementing `P` it
        // is, judged by `P` as a read through an instance of `P` is (an instance's classes
        // hold `P` already).
        let implemented = (protocol.clone()).filter(|_| class_object.is_some());
        let classes = typed_classes.into_iter().map(|c| (c, false));
        let class_objects = class_object.into_iter().chain(implemented.clone());
        for (class, class_object) in classes.chain(class_objects.map(|c| (c, true))) {
            let through_protocol = protocol.as_ref().is_some_and(|p| *p != class);
            let implementer_class = implemented.as_ref() == Some(&class);
            self.summary
                .typed_field_read_sites
                .insert(TypedFieldReadSite {
                    class_qualname: class,
                    attr: attr.to_owned(),
                    kind,
                    obj_params: owner.may_params,
                    span,
                    through_protocol,
                    class_object,
                    implementer_class,
                    candidate,
                    entries: entries.clone(),
                });
        }
    }

    /// [`Self::unresolved_access`] on an object heki cannot tie to a class.
    pub(super) fn unresolved_access_site(
        &mut self,
        (name, access): (&str, Access),
        obj: Option<VarId>,
        entries: EntriesRead,
        span: Span,
    ) {
        let Some(c) = self.contracts else {
            return;
        };
        let named = match access {
            Access::Read(_) => c.unresolved_read(name),
            Access::Call => c.unresolved_call(name),
        };
        if !named {
            return;
        }
        let obj_params = obj.map_or(0, |o| self.exact_param(o));
        let protocol = obj.and_then(|o| self.unknown_protocol(o));
        self.summary
            .unresolved_access_sites
            .insert(UnresolvedAccessSite {
                name: name.to_owned(),
                access,
                span,
                obj_params,
                protocol,
                entries,
            });
    }

    /// What the instruction being visited gives, when it makes the call itself (`own`).
    pub(super) fn result_of_own(&self, own: bool) -> Option<VarId> {
        let (bb, i) = self.pos;
        self.f.block(bb).insts[i].kind.dst().filter(|_| own)
    }

    /// The entries the read `kind` of an attribute named `attr`, which gives `value`, may read,
    /// when a contract names an entry of such an attribute; else any.
    fn entries_read(&self, attr: &str, kind: ReadKind, value: Option<VarId>) -> EntriesRead {
        if !self.contracts.is_some_and(|c| c.keyed_read(attr)) {
            return EntriesRead::Any;
        }
        match value {
            _ if kind == ReadKind::HasAttr => EntriesRead::none(),
            Some(value) if self.holds_no_entry(value) => EntriesRead::none(),
            Some(value) => self.entries_looked_up(value),
            None => EntriesRead::Any,
        }
    }

    /// Whether heki knows every class of `value`, and none is one of a mapping: a builtin type
    /// without `keys`, or a class without `__getitem__`.
    fn holds_no_entry(&self, value: VarId) -> bool {
        let classes = self.val(value).map_or(&[][..], Val::instance_classes);
        let lacks = |class: &String| {
            let method = match class.starts_with("builtins.") {
                true => "keys",
                false => "__getitem__",
            };
            (self.cx.project).never_has(class, method, self.cx.asker(), self.cx.kb)
        };
        !classes.is_empty() && classes.iter().all(lacks)
    }

    /// The entries the uses of `value`, and of the values that hold the same mapping, read; any
    /// past the budget, which the text of the keys counts against too.
    fn entries_looked_up(&self, value: VarId) -> EntriesRead {
        let of_function = || Budget::of_function("summary::entry_reads", self.f);
        let budget = self.entry_reads.get_or_init(of_function);
        let mut found = Some(Vec::new());
        let walked = reach(
            budget,
            [value],
            |v, next| {
                for &u in self.shape.readers(v) {
                    let Some(keys) = found.as_mut().filter(|_| budget.take(1)) else {
                        break;
                    };
                    match self.entry_use(value, v, u) {
                        EntryUse::Holds(w) => next.push(w),
                        EntryUse::Reads(EntriesRead::Only(read)) => {
                            budget.take(read.iter().map(|key| 1 + key.len() / 8).sum());
                            keys.extend(*read);
                        }
                        EntryUse::Reads(EntriesRead::Any) => found = None,
                    }
                }
            },
            |_| Visit::<()>::Expand,
        );
        match found.filter(|_| !walked.is_open() && !budget.spent()) {
            Some(keys) => EntriesRead::Only(Box::new(keys.into_iter().collect())),
            None => EntriesRead::Any,
        }
    }

    /// What the use `u` of `v`, which holds the mapping the read `loaded` gives, does with it.
    fn entry_use(&self, loaded: VarId, v: VarId, u: Use) -> EntryUse {
        let (bb, i) = match u {
            Use::Phi(bb, i) => return EntryUse::Holds(self.f.block(bb).phis[i as usize].dst),
            Use::Terminator(bb) => {
                return EntryUse::Reads(match self.f.block(bb).terminator {
                    Terminator::Branch { .. } => EntriesRead::none(),
                    _ => EntriesRead::Any,
                });
            }
            Use::Inst(bb, i) => (bb, i as usize),
        };
        let inst = &self.f.block(bb).insts[i];
        EntryUse::Reads(match &inst.kind {
            InstKind::Copy { dst, .. } if self.f.var_name(*dst) != Some(UNPACKED) => {
                return EntryUse::Holds(*dst);
            }
            InstKind::BinOp {
                dst,
                op: BinOpKind::BitOr,
                lhs,
                rhs,
                in_place: true,
            } if *lhs == v && *rhs != v => return EntryUse::Holds(*dst),
            InstKind::Delete { .. }
            | InstKind::Compare {
                op: CompareOpKind::Is | CompareOpKind::IsNot,
                ..
            }
            | InstKind::UnaryOp {
                op: UnaryOpKind::Not,
                ..
            } => EntriesRead::none(),
            InstKind::Compare {
                op: CompareOpKind::In | CompareOpKind::NotIn,
                lhs,
                ..
            } if *lhs != v => self.entry_looked_up(bb, v, *lhs),
            // An unpacking and a pattern read otherwise than by the subscript they are lowered to.
            InstKind::SubscriptLoad { obj, index, .. }
                if *index != v
                    && subscript_read(self.shape, *obj, *index, inst.span)
                        == SubscriptRead::Indexed =>
            {
                self.entry_looked_up(bb, v, *index)
            }
            InstKind::SubscriptStore { index, value, .. } if *index != v && *value != v => {
                EntriesRead::none()
            }
            InstKind::SubscriptDelete { index, .. } if *index != v => EntriesRead::none(),
            // `obj.attr |= other` and `obj.attr = obj.attr or {}` store the value back.
            InstKind::AttrStore { obj, attr, value } if *value == v && *obj != v => {
                match self.shape.inst(loaded).map(|load| &load.kind) {
                    Some(InstKind::AttrLoad {
                        obj: from,
                        attr: read,
                        ..
                    }) if read == attr
                        && self.shape.copy_root(*from) == self.shape.copy_root(*obj) =>
                    {
                        EntriesRead::none()
                    }
                    _ => EntriesRead::Any,
                }
            }
            InstKind::Call { callee_var, .. } if self.tests_type(*callee_var) => {
                EntriesRead::none()
            }
            kind => self.entries_of_method(bb, v, kind),
        })
    }

    /// The entries a call in block `bb` of a method of the mapping `v` reads, on it (`v.get(k)`)
    /// or on its class (`dict.get(v, k)`); any for every other use.
    fn entries_of_method(&self, bb: BlockId, v: VarId, kind: &InstKind) -> EntriesRead {
        let InstKind::MethodCall {
            dst,
            recv,
            method,
            args,
            kwargs,
            star_from: star_from @ None,
            ..
        } = kind
        else {
            return EntriesRead::Any;
        };
        let handed = self.unbound_receiver(*recv, args, *star_from);
        let Some((_, args)) = handed.filter(|(on, args)| {
            *on == v && !args.contains(&v) && !kwargs.iter().any(|(_, a)| *a == v)
        }) else {
            return EntriesRead::Any;
        };
        match (method.as_str(), args) {
            // An entry the function drops is not read: `obj.attr.pop(key, None)` only removes it.
            ("pop" | "setdefault", [_, ..])
                if self.shape.readers(*dst).is_empty()
                    && !self.runs_project_code(bb, v, LOOKUPS) =>
            {
                EntriesRead::none()
            }
            ("get" | "__getitem__" | "__contains__" | "pop" | "setdefault", [key, ..]) => {
                self.entry_looked_up(bb, v, *key)
            }
            ("__setitem__" | "__delitem__" | "update" | "clear", _)
                if !self.runs_project_code(bb, v, &[method]) =>
            {
                EntriesRead::none()
            }
            _ => EntriesRead::Any,
        }
    }

    /// The entries a lookup of `key` on the mapping `v` in block `bb` reads: that of the string
    /// the key is, or those of the strings it may be, and none for a constant that is no string;
    /// any for a key heki cannot tell, and where the lookup may run code of the project.
    fn entry_looked_up(&self, bb: BlockId, v: VarId, key: VarId) -> EntriesRead {
        if self.runs_project_code(bb, v, LOOKUPS) {
            return EntriesRead::Any;
        }
        match self.key_name(key) {
            AttrName::Named(name) => EntriesRead::Only(Box::new([name.into_owned()].into())),
            AttrName::OneOf(names) => EntriesRead::Only(Box::new(names.into_iter().collect())),
            _ if self.shape.is_no_string(key) => EntriesRead::none(),
            _ => EntriesRead::Any,
        }
    }

    /// Whether one of `methods` is a project's on one of the classes the mapping `v` may be of in
    /// block `bb`. A class outside the project is taken as itself, and a value of unknown class as
    /// a plain mapping.
    fn runs_project_code(&self, bb: BlockId, v: VarId, methods: &[&str]) -> bool {
        let held = self.val_in(bb, v).map(Val::closed);
        let runs = |on: Option<&Val>| {
            methods.iter().any(|method| {
                let callee = (self.cx).resolve_method_of(on, self.inferred.ty(v), method);
                matches!(callee, Callee::Project(..) | Callee::TooMany(_))
            })
        };
        match held.map_or(&[][..], Val::instance_classes) {
            [] | [_] => runs(held),
            classes => classes.iter().any(|class| {
                let reach = InstReach::Subclasses(Excluded::NONE.clone());
                runs(Some(&Val::Inst(class.clone(), reach)))
            }),
        }
    }

    /// Whether the function called through `callee` is `isinstance`, which reads the class of a
    /// value and nothing of it.
    fn tests_type(&self, callee: Option<VarId>) -> bool {
        let callee = self.cx.resolve_call(callee.and_then(|v| self.val(v)));
        matches!(callee, Callee::External(symbol) if symbol == "builtins.isinstance")
    }
}
