//! Attribute reads, writes, constructor store checks, and exact-binding helpers on instances of a
//! class: exact-class checks stay on the class's MRO without walking subclasses, while open-
//! receiver checks share cached class-wide facts across functions, siblings, and attributes on
//! `ProjectDecls`.

use std::sync::Arc;

use super::{
    Asker, AttrRead, Chase, ClassDecl, EVERY_STORE, KeyKind, ModuleDecls, PLAIN_BASES,
    ProjectDecls, unread_base,
};

/// Key of [`ProjectDecls::attr_reads`], separating public [`AttrRead`] entries from class-level
/// read-hook, global read-hook, per-class blocked-write, and family-level store caches without
/// string sentinels.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum AttrReadKey {
    Attr(String, String, Asker),
    ClassHooks(String, Asker),
    GlobalHooks(Asker),
    ClassOwnBlocked(String),
    ClassWriteFacts(String),
}

/// Cached entry in [`ProjectDecls::attr_reads`]. Private to the resolver so public [`AttrRead`]
/// only carries fields accurately populated by [`ProjectDecls::attr_read`].
#[derive(Debug, Clone, Default)]
pub(super) struct KeptAttrRead {
    pub(super) read: AttrRead,
    pub(super) flag: bool,
    pub(super) names: Arc<[String]>,
    pub(super) blocked: Arc<[Arc<[String]>]>,
}

/// Pack blocked-attribute slices into at most `MAX_UNMERGED + 1` sorted `Arc<[String]>` slices:
/// keeps up to `MAX_UNMERGED` largest slices above `LARGE_SET_LEN` shared by `Arc::clone` (so
/// large shared ancestors are never copied into sibling families) and merges the remaining
/// slices into one sorted slice so lookups stay O(log B).
fn pack_blocked_sets(mut sets: Vec<Arc<[String]>>) -> Arc<[Arc<[String]>]> {
    const MAX_UNMERGED: usize = 4;
    const LARGE_SET_LEN: usize = 16;
    if sets.len() <= MAX_UNMERGED + 1 {
        return sets.into();
    }
    sets.sort_by_key(|a| std::cmp::Reverse(a.len()));
    let keep = sets
        .iter()
        .take(MAX_UNMERGED)
        .take_while(|s| s.len() > LARGE_SET_LEN)
        .count();
    let rest = sets.split_off(keep);
    let mut merged: Vec<String> = rest.iter().flat_map(|s| s.iter().cloned()).collect();
    merged.sort();
    merged.dedup();
    sets.push(Arc::from(merged));
    sets.into()
}

impl ProjectDecls {
    /// [`Self::canonical_value`] for a class construction read under `fqn` in the code `asker`
    /// names: also follows unambiguous static module aliases bound once when the module has no
    /// star import or dynamic globals, nothing statically rebinds the alias or what it reads
    /// through, and the terminal target is a top-level class (not a nested class whose enclosing
    /// class body may rebind it).
    pub(crate) fn exact_value(&self, fqn: &str, asker: Asker) -> Option<String> {
        let found = self.follow(fqn, Chase::Exact(asker))?;
        let nested_in_class = found
            .name
            .rsplit_once('.')
            .and_then(|(owner, _)| self.split_module(owner))
            .is_some_and(|(m, qualname)| m.classes.contains_key(qualname));
        (!nested_in_class).then_some(found.name)
    }

    /// Whether `m`'s module-level `__getattr__` may serve `name`: false when `m` binds no
    /// `__getattr__`, or when its hook is closed, untouched elsewhere, and lists `name` in
    /// neither `served` nor `may_serve_bound` (both sorted).
    pub(super) fn getattr_may_serve(&self, m: &ModuleDecls, name: &str) -> bool {
        if !m.binds("__getattr__") {
            return false;
        }
        self.read(|k| {
            k.note(
                KeyKind::GrownGlobal,
                &format!("{}.__getattr__", m.module_name),
            )
        });
        if self.getattr_open.contains(&m.module_name) {
            return true;
        }
        !m.lazy_listing.as_deref().is_some_and(|l| {
            l.closed
                && l.served.binary_search_by(|s| s.as_str().cmp(name)).is_err()
                && l.may_serve_bound
                    .binary_search_by(|s| s.as_str().cmp(name))
                    .is_err()
        })
    }

    /// Whether the module-level alias `name` of `m` is guaranteed to hold its single static
    /// target in the code `asker` names.
    pub(super) fn stable_exact_alias(&self, m: &ModuleDecls, name: &str, asker: Asker) -> bool {
        !m.classes.contains_key(name)
            && !m.functions.contains_key(name)
            && !m.sparse.as_deref().is_some_and(|s| {
                s.multi_store_aliases
                    .binary_search_by(|a| a.as_ref().cmp(name))
                    .is_ok()
            })
            && m.star_imports.is_none()
            && m.rebound_by_statement.is_none()
            && !m.binds_unnamed
            && !self.getattr_may_serve(m, name)
            && !self.alias_rebound(&m.module_name, name, asker)
            && !self.alias_through_param_store(m, name, asker)
    }

    /// Sorted attribute names blocked from plain instance writes on the single canonical class
    /// `class` itself (properties and non-plain `code_attrs`), cached once per class so sibling
    /// subclasses share their ancestor's blocked-attribute set without rescanning or copying it.
    fn own_blocked_write_attrs(&self, class: &str) -> Arc<[String]> {
        let key = AttrReadKey::ClassOwnBlocked(class.to_owned());
        self.kept(&self.attr_reads, key, || {
            self.read(|k| k.note(KeyKind::ClassFact, class));
            let mut blocked = Vec::new();
            if let Some(d) = self.class(class) {
                let plain_function = |attr: &str| {
                    self.own_method(class, attr)
                        .and_then(|k| self.function_decl(&k))
                        .is_some_and(|f| f.called_as_defined || f.is_property)
                };
                blocked.extend(d.properties.iter().cloned());
                blocked.extend(
                    d.code_attrs
                        .iter()
                        .filter(|attr| !plain_function(attr))
                        .cloned(),
                );
                blocked.sort();
                blocked.dedup();
            }
            KeptAttrRead {
                names: blocked.into(),
                ..KeptAttrRead::default()
            }
        })
        .names
    }

    /// Class-wide store facts across `value_classes` of the canonical `class`: `flag` records
    /// whether every class in the family lacks `__setattr__`/`__delattr__`, custom metaclasses,
    /// unknown external bases, and model config/keywords on a catalog-stored base; `blocked` holds
    /// sorted slices packed by [`pack_blocked_sets`] so large shared ancestor sets stay shared via
    /// `Arc` while wide families keep lookups O(log B) with zero per-subclass cache probes.
    fn class_write_facts(
        &self,
        class: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> KeptAttrRead {
        let key = AttrReadKey::ClassWriteFacts(class.to_owned());
        self.kept(&self.attr_reads, key, || {
            let classes = self.value_classes(class);
            let hooks = &["__setattr__", "__delattr__"];
            let decls = || classes.iter().filter_map(|c| self.class(c));
            let catalog_base = |d: &ClassDecl| {
                d.bases.iter().any(|b| {
                    let base = self.canonical(b);
                    !self.is_project_class(&base) && catalog_stores(&base)
                })
            };
            let stores_plainly = self.binds_none_among(class, &classes, hooks, &catalog_stores)
                && (!decls().any(catalog_base)
                    || decls().all(|d| !d.passes_keywords && !d.configures_model()));
            let blocked: Arc<[Arc<[String]>]> = if stores_plainly {
                let sets: Vec<Arc<[String]>> = classes
                    .iter()
                    .map(|c| self.own_blocked_write_attrs(c))
                    .filter(|s| !s.is_empty())
                    .collect();
                pack_blocked_sets(sets)
            } else {
                Arc::default()
            };
            KeptAttrRead {
                flag: stores_plainly,
                blocked,
                ..KeptAttrRead::default()
            }
        })
    }

    /// Whether every attribute in `attrs` writes directly into the instance on every class an
    /// instance of canonical `class` may be, using [`Self::class_write_facts`].
    fn family_writes_store_values(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let facts = self.class_write_facts(class, catalog_stores);
        facts.flag
            && facts.blocked.iter().all(|set| {
                attrs
                    .iter()
                    .all(|attr| set.binary_search_by(|b| b.as_str().cmp(*attr)).is_err())
            })
    }

    /// Whether storing `stores` during `class`'s `__init__` chain writes directly into the
    /// instance: exact constructions check only `mro`, while conservative (`!exact`) checks reuse
    /// [`Self::class_write_facts`] across extractors.
    pub(super) fn constructor_stores_plain(
        &self,
        class: &str,
        exact: bool,
        mro: &[String],
        stores: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        if exact {
            let classes: Vec<String> = (mro.iter())
                .filter(|c| self.is_project_class(c))
                .cloned()
                .collect();
            return self.writes_store_values_among(&class, &classes, stores, catalog_stores);
        }
        self.family_writes_store_values(&class, stores, catalog_stores)
    }

    /// Whether storing or deleting `attr` on a value of the class `class` changes that
    /// instance's own attribute, or raises, on every class the value may be under R2: no class
    /// along their MROs defines `__setattr__` or `__delattr__`, binds `attr` to a property or to
    /// anything that may be a descriptor (`ClassDecl::code_attrs`), or has a metaclass heki does
    /// not know, and every class outside the project is a plain base or one whose `__setattr__`
    /// the ecosystem catalog says stores on the instance (`catalog_stores`: R3,
    /// `pydantic.BaseModel`); and nothing may bind a hook on one after its body
    /// ([`Self::bound_after_body`]). A strict form of [`Self::attr_write_runs_code`]'s question,
    /// for an exact claim.
    pub fn attr_store_on_instance(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.binds_none_of(class, &["__setattr__", "__delattr__"], &catalog_stores)
            && !self.value_classes(class).iter().any(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c)
                    .is_some_and(|d| d.properties.contains(attr) || d.code_attrs.contains(attr))
            })
    }

    /// Whether storing or deleting each of `attrs` on a value of the project class `class` runs
    /// no code on every class it may be under R2: as [`Self::attr_store_on_instance`], except
    /// that a class body may bind the name to a function it defines that no decorator replaces
    /// (a method, which an instance's own attribute shadows) or that is a getter without a
    /// setter or deleter (`FunctionDecl::is_property`: a `property` raises, a cached property's
    /// value is the instance's own attribute).
    pub(crate) fn attr_write_runs_no_code(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let classes = self.value_classes(&class);
        self.writes_run_no_code_among(&class, &classes, attrs, catalog_stores)
    }

    /// [`Self::attr_write_runs_no_code`] of the canonical `class`, with `classes` the classes an
    /// instance of it may be.
    fn writes_run_no_code_among(
        &self,
        class: &str,
        classes: &[String],
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let plain_function = |c: &str, attr: &str| {
            self.own_method(c, attr)
                .and_then(|k| self.function_decl(&k))
                .is_some_and(|f| f.called_as_defined || f.is_property)
        };
        let hooks = &["__setattr__", "__delattr__"];
        self.binds_none_among(class, classes, hooks, &catalog_stores)
            && classes.iter().all(|c| {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                self.class(c).is_some_and(|d| {
                    attrs.iter().all(|attr| {
                        !d.properties.contains(*attr)
                            && (!d.code_attrs.contains(*attr) || plain_function(c, attr))
                    })
                })
            })
    }

    /// [`Self::attr_write_stores_value`] of the canonical `class`, with `classes` the classes an
    /// instance of it may be.
    fn writes_store_values_among(
        &self,
        class: &str,
        classes: &[String],
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        if !self.writes_run_no_code_among(class, classes, attrs, &catalog_stores) {
            return false;
        }
        let decls = || classes.iter().filter_map(|c| self.class(c));
        let catalog_base = |d: &ClassDecl| {
            d.bases.iter().any(|b| {
                let base = self.canonical(b);
                !self.is_project_class(&base) && catalog_stores(&base)
            })
        };
        !decls().any(catalog_base) || decls().all(|d| !d.passes_keywords && !d.configures_model())
    }

    /// Whether storing or deleting `attr` on a value of the project class `class` raises instead
    /// of writing, on the class and on each project subclass the code `asker` names
    /// ([`Self::instance_refuses`]). A base of the class that is one candidate
    /// ([`ClassDecl::candidate_bases`]) proves nothing; a subclass read through one derives from
    /// the class where a value of it is meant. `object.__setattr__` gets past the class's own
    /// refusal, so this is the answer for a plain store, `setattr` and `delattr` only.
    pub fn store_raises(&self, class: &str, attr: &str, asker: Asker) -> bool {
        self.store_raises_on(class, false, attr, asker)
    }

    /// [`Self::store_raises`] for an instance of `class`: when `exact` is true, the value is an
    /// instance of `class` itself (never a subclass), so only `class`'s own MRO is checked.
    pub fn store_raises_on(&self, class: &str, exact: bool, attr: &str, asker: Asker) -> bool {
        let class = self.canonical(class);
        self.is_project_class(&class)
            && !self.passes_candidate_base(&self.mro(&class), asker)
            && self.instance_refuses(&class, attr, asker)
            && (exact
                || (self.subclasses_of(&class, asker).iter())
                    .all(|c| self.instance_refuses(c, attr, asker)))
    }

    /// Whether storing `attr` on a value of the project class `class` binds the instance's own
    /// attribute to the value itself and runs no code of the project, on every class it may be
    /// under R2: as [`Self::attr_write_runs_no_code`], and when one of those classes derives from
    /// a base the catalog says stores on the instance (`catalog_stores`), none of them configures
    /// it: binds a model configuration ([`ClassDecl::configures_model`]) or passes class keywords
    /// (`ClassDecl::passes_keywords`). With `validate_assignment`, `pydantic.BaseModel` stores a
    /// validated conversion and runs the project's validators, which may keep the value.
    pub(crate) fn attr_write_stores_value(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.attr_write_stores_value_on(class, false, attr, catalog_stores)
    }

    /// [`Self::attr_write_stores_value`] for an instance of `class`: when `exact` is true, the
    /// value is an instance of `class` itself (never a subclass), so only project classes along
    /// its MRO are checked; otherwise [`Self::class_write_facts`] shares the class-wide subclass
    /// check and its dependencies across all attributes.
    pub(crate) fn attr_write_stores_value_on(
        &self,
        class: &str,
        exact: bool,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        if exact {
            let classes: Vec<String> = (self.mro(&class).iter())
                .filter(|c| self.is_project_class(c))
                .cloned()
                .collect();
            return self.writes_store_values_among(&class, &classes, &[attr], catalog_stores);
        }
        self.family_writes_store_values(&class, &[attr], catalog_stores)
    }

    /// Whether reading `attr` on a value of the class `class` finds the value an instance
    /// stores there, as [`Self::plain_attr`] decides for project classes, with the classes
    /// outside the project along the MROs of every class the value may be (R2) plain bases or
    /// ones whose `__setattr__` the catalog says stores on the instance, which install no
    /// descriptor and define no `__getattribute__` (`catalog_stores`: `pydantic.BaseModel`).
    pub fn attr_read_finds_stored(
        &self,
        class: &str,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.attr_read_finds_stored_on(class, false, attr, catalog_stores)
    }

    /// Whether any project store binds `__getattribute__` or `__getattr__` through a receiver
    /// that may be a class object ([`Self::bound_on_classes`]). Cached once per `asker` in
    /// `self.attr_reads` so `on_classes_built` is scanned at most once across all classes and
    /// attributes.
    fn read_hooks_bound_on_classes(&self, asker: Asker) -> bool {
        let key = AttrReadKey::GlobalHooks(asker);
        self.kept(&self.attr_reads, key, || KeptAttrRead {
            flag: self.bound_on_classes("__getattribute__", asker)
                || self.bound_on_classes("__getattr__", asker),
            ..KeptAttrRead::default()
        })
        .flag
    }

    /// Class-level post-body read hooks and non-plain external bases across `value_classes` of
    /// the canonical `class`, cached once per class independently of the attribute name.
    fn class_read_hooks(&self, class: &str, asker: Asker) -> KeptAttrRead {
        let key = AttrReadKey::ClassHooks(class.to_owned(), asker);
        self.kept(&self.attr_reads, key, || {
            let mut flag = false;
            let mut external_bases = Vec::new();
            for c in self.value_classes_for(class, asker) {
                self.read(|k| k.note(KeyKind::ClassFact, &c));
                let Some(d) = self.class(&c) else { continue };
                if !flag {
                    flag = self.bound_on_class(&c, "__getattribute__", asker)
                        || self.bound_on_class(&c, "__getattr__", asker);
                }
                for b in d.bases.iter().map(|b| self.canonical(b)) {
                    if !self.is_project_class(&b)
                        && !PLAIN_BASES.contains(&b.as_str())
                        && !external_bases.contains(&b)
                    {
                        external_bases.push(b);
                    }
                }
            }
            KeptAttrRead {
                flag,
                names: external_bases.into(),
                ..KeptAttrRead::default()
            }
        })
    }

    /// [`Self::attr_read_finds_stored`] for an instance of `class`: when `exact` is true, the
    /// value is an instance of `class` itself (never a subclass), so only its MRO is checked
    /// without reading subclasses.
    pub fn attr_read_finds_stored_on(
        &self,
        class: &str,
        exact: bool,
        attr: &str,
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        if !self.is_project_class(&class) || self.read_hooks_bound_on_classes(EVERY_STORE) {
            return false;
        }
        if exact {
            let mut declared = false;
            for c in self.mro(&class).iter() {
                self.read(|k| k.note(KeyKind::ClassFact, c));
                let Some(d) = self.class(c) else {
                    if !PLAIN_BASES.contains(&c.as_str()) && !catalog_stores(c) {
                        return false;
                    }
                    continue;
                };
                declared |= d.members.contains(attr);
                if d.custom_metaclass
                    || d.members.contains("__getattribute__")
                    || d.members.contains("__getattr__")
                    || d.code_attrs.contains(attr)
                    || self.bound_on_class(c, "__getattribute__", EVERY_STORE)
                    || self.bound_on_class(c, "__getattr__", EVERY_STORE)
                {
                    return false;
                }
                for b in d.bases.iter().map(|b| self.canonical(b)) {
                    if !self.is_project_class(&b)
                        && !PLAIN_BASES.contains(&b.as_str())
                        && !catalog_stores(&b)
                    {
                        return false;
                    }
                }
            }
            return declared;
        }
        let read = self.attr_read(&class, attr);
        if !read.declared || read.runs_hook(true) || !read.code_binders.is_empty() {
            return false;
        }
        let hooks = self.class_read_hooks(&class, EVERY_STORE);
        !hooks.flag && hooks.names.iter().all(|b| catalog_stores(b))
    }

    /// [`Self::attr_read`] over the classes a value may be in the code `asker` names
    /// ([`Self::value_classes_for`]).
    pub(super) fn attr_read_for(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let class = self.canonical(class);
        let key = AttrReadKey::Attr(class.clone(), attr.to_owned(), asker);
        self.kept(&self.attr_reads, key, || KeptAttrRead {
            read: self.read_attr(&class, attr, asker),
            ..KeptAttrRead::default()
        })
        .read
    }

    /// [`Self::attr_read`] of the canonical `class`.
    pub(super) fn read_attr(&self, class: &str, attr: &str, asker: Asker) -> AttrRead {
        let mut read = AttrRead {
            bases_known: true,
            ..AttrRead::default()
        };
        for c in self.mro(class).iter() {
            self.read(|k| k.note(KeyKind::ClassFact, c));
            match self.class(c) {
                Some(d) => read.declared |= d.members.contains(attr),
                None => read.bases_known &= PLAIN_BASES.contains(&c.as_str()),
            }
        }
        for c in self.value_classes_for(class, asker) {
            self.read(|k| k.note(KeyKind::ClassFact, &c));
            let Some(d) = self.class(&c) else { continue };
            read.custom_metaclass |= d.custom_metaclass;
            for b in d.bases.iter().map(|b| self.canonical(b)) {
                if b != class
                    && !self.is_project_class(&b)
                    && unread_base(&b)
                    && !read.unread_bases.contains(&b)
                {
                    read.unread_bases.push(b);
                }
            }
            read.getattribute |= d.members.contains("__getattribute__");
            read.getattr |= d.members.contains("__getattr__");
            if d.members.contains(attr) {
                read.binders.push(c.clone());
            }
            if d.class_stores.contains_key(attr) {
                read.stored_on.push(c.clone());
            }
            if d.code_attrs.contains(attr) {
                read.code_binders.push(c);
            }
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::pack_blocked_sets;
    use std::sync::Arc;

    #[test]
    fn pack_blocked_sets_shares_large_ancestors_and_merges_excess() {
        let large_base: Arc<[String]> = (0..100).map(|i| format!("a{i}")).collect();
        let smalls: Vec<Arc<[String]>> = (0..5).map(|i| Arc::from([format!("m{i}")])).collect();
        let mut mixed = vec![Arc::clone(&large_base)];
        mixed.extend(smalls);
        let packed = pack_blocked_sets(mixed);
        assert_eq!(packed.len(), 2);
        assert!(Arc::ptr_eq(&packed[0], &large_base));
        assert_eq!(&*packed[1], ["m0", "m1", "m2", "m3", "m4"]);

        let four_large_mixins: Vec<Arc<[String]>> = (0..4)
            .map(|k| (0..20).map(|i| format!("k{k}_{i}")).collect())
            .collect();
        let mut base_and_four = vec![Arc::clone(&large_base)];
        base_and_four.extend(four_large_mixins);
        let kept_five = pack_blocked_sets(base_and_four);
        assert_eq!(kept_five.len(), 5);
        assert!(Arc::ptr_eq(&kept_five[0], &large_base));

        let five_large_mixins: Vec<Arc<[String]>> = (0..5)
            .map(|k| (0..20).map(|i| format!("k{k}_{i}")).collect())
            .collect();
        let mut base_and_five = vec![Arc::clone(&large_base)];
        base_and_five.extend(five_large_mixins);
        let packed_many = pack_blocked_sets(base_and_five);
        assert_eq!(packed_many.len(), 5);
        assert!(Arc::ptr_eq(&packed_many[0], &large_base));
        assert_eq!(packed_many[4].len(), 40);
    }
}
