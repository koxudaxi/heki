//! The reads of attributes of a function ([`TypedFieldReadSite`], [`UnresolvedAccessSite`]), with
//! the entries each reads of the mapping the attribute holds ([`EntriesRead`]): what every use of
//! the value read does with it, through its copies and joins.

use super::{Extractor, Owner};
use crate::environment::AccessKind;
use crate::resolver::stores::AttrName;
use crate::resolver::{Callee, Val};
use crate::{Access, EntriesRead, ReadKind, TypedFieldReadSite, UnresolvedAccessSite};
use heki_ast::Span;
use heki_ir::walk::{Budget, Use, Visit, reach};
use heki_ir::{BinOpKind, CompareOpKind, InstKind, Terminator, UNPACKED, UnaryOpKind, VarId};
use std::cell::RefCell;

/// What one use of a value does with the mapping it holds.
enum EntryUse {
    /// The variable it defines holds the mapping too.
    Holds(VarId),
    Reads(EntriesRead),
}

impl Extractor<'_> {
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
    /// past the budget.
    fn entries_looked_up(&self, value: VarId) -> EntriesRead {
        let of_function = || Budget::of_function("summary::entry_reads", self.f);
        let budget = self.entry_reads.get_or_init(of_function);
        let entries = RefCell::new(EntriesRead::none());
        let found = reach(
            budget,
            [value],
            |v, next| {
                let uses = self.shape.readers(v);
                if !budget.take(uses.len()) {
                    entries.replace(EntriesRead::Any);
                }
                for &u in uses {
                    if entries.borrow().is_any() {
                        break;
                    }
                    match self.entry_use(value, v, u) {
                        EntryUse::Holds(w) => next.push(w),
                        EntryUse::Reads(read) => entries.borrow_mut().add(read),
                    }
                }
            },
            |_| match entries.borrow().is_any() {
                true => Visit::Stop(()),
                false => Visit::Expand,
            },
        );
        let entries = entries.into_inner();
        match found.is_open() {
            true => EntriesRead::Any,
            false => entries,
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
        EntryUse::Reads(match &self.f.block(bb).insts[i].kind {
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
                rhs,
                ..
            } if *lhs != v && !self.runs_project_code(*rhs, &["__contains__"]) => {
                self.entry_of_key(*lhs)
            }
            InstKind::SubscriptLoad { obj, index, .. }
                if *index != v
                    && !self.runs_project_code(*obj, &["__getitem__", "__missing__"]) =>
            {
                self.entry_of_key(*index)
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
            kind => self.entries_of_method(v, kind),
        })
    }

    /// The entries a call of a method of the mapping `v` reads, on it (`v.get(k)`) or on its
    /// class (`dict.get(v, k)`); any for every other use.
    fn entries_of_method(&self, v: VarId, kind: &InstKind) -> EntriesRead {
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
        if self.runs_project_code(*recv, &[method]) {
            return EntriesRead::Any;
        }
        match (method.as_str(), args) {
            // An entry the function drops is not read: `obj.attr.pop("k", None)` only removes it.
            ("pop" | "setdefault", [_, ..]) if self.shape.readers(*dst).is_empty() => {
                EntriesRead::none()
            }
            ("get" | "__getitem__" | "__contains__" | "pop" | "setdefault", [key, ..]) => {
                self.entry_of_key(*key)
            }
            ("__setitem__" | "__delitem__" | "update" | "clear", _) => EntriesRead::none(),
            _ => EntriesRead::Any,
        }
    }

    /// The entries a lookup of `key` reads: those of the strings it may be, none for a number,
    /// which is no string, and any for a key heki cannot tell.
    fn entry_of_key(&self, key: VarId) -> EntriesRead {
        match self.key_name(key) {
            AttrName::Named(name) => EntriesRead::Only(Box::new([name.into_owned()].into())),
            AttrName::OneOf(names) => EntriesRead::Only(Box::new(names.into_iter().collect())),
            _ if self.shape.int_const(key).is_some() => EntriesRead::none(),
            _ => EntriesRead::Any,
        }
    }

    /// Whether one of `methods` looked up on `recv` may be a project's, which may read any entry.
    fn runs_project_code(&self, recv: VarId, methods: &[&str]) -> bool {
        methods.iter().any(|method| {
            let callee = self.method_callee(recv, method);
            matches!(callee, Callee::Project(..) | Callee::TooMany(_))
        })
    }

    /// Whether the function called through `callee` is `isinstance`, which reads the class of a
    /// value and nothing of it.
    fn tests_type(&self, callee: Option<VarId>) -> bool {
        let callee = self.cx.resolve_call(callee.and_then(|v| self.val(v)));
        matches!(callee, Callee::External(symbol) if symbol == "builtins.isinstance")
    }
}
