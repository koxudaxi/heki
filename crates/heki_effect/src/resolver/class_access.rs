//! Attribute reads, writes, and store refusals on instances of a class: exact-class checks stay
//! on the class's MRO without walking its subclasses, while open-receiver checks cache what they
//! read across the class's value classes (`AttrRead`).

use super::{Asker, AttrRead, EVERY_STORE, KeyKind, PLAIN_BASES, ProjectDecls, unread_base};

impl ProjectDecls {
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

    /// Whether storing each of `attrs` on a value of the project class `class` binds the
    /// instance's own attribute to the value itself and runs no code of the project, on every
    /// class it may be under R2: as [`Self::attr_write_runs_no_code`], and when one of those
    /// classes derives from a base the catalog says stores on the instance (`catalog_stores`),
    /// none of them configures it: binds a model configuration ([`ClassDecl::configures_model`])
    /// or passes class keywords (`ClassDecl::passes_keywords`). With `validate_assignment`,
    /// `pydantic.BaseModel` stores a validated conversion and runs the project's validators,
    /// which may keep the value.
    pub(crate) fn attr_write_stores_value(
        &self,
        class: &str,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        self.attr_write_stores_value_on(class, false, attrs, catalog_stores)
    }

    /// [`Self::attr_write_stores_value`] for an instance of `class`: when `exact` is true, the
    /// value is an instance of `class` itself (never a subclass), so only project classes along
    /// its MRO are checked.
    pub(crate) fn attr_write_stores_value_on(
        &self,
        class: &str,
        exact: bool,
        attrs: &[&str],
        catalog_stores: impl Fn(&str) -> bool,
    ) -> bool {
        let class = self.canonical(class);
        let classes: Vec<String> = if exact {
            (self.mro(&class).iter())
                .filter(|c| self.is_project_class(c))
                .cloned()
                .collect()
        } else {
            self.value_classes(&class)
        };
        self.writes_store_values_among(&class, &classes, attrs, catalog_stores)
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
    /// that may be a class object ([`Self::bound_on_classes`]). Cached once per `asker` under a
    /// sentinel key in `self.attr_reads` so `on_classes_built` is scanned at most once across all
    /// classes and attributes.
    fn read_hooks_bound_on_classes(&self, asker: Asker) -> bool {
        let key = ("\0hooks".to_owned(), String::new(), asker);
        self.kept(&self.attr_reads, key, || AttrRead {
            read_hooks_after_body: self.bound_on_classes("__getattribute__", asker)
                || self.bound_on_classes("__getattr__", asker),
            ..AttrRead::default()
        })
        .read_hooks_after_body
    }

    /// Class-level post-body read hooks and non-plain external bases across `value_classes` of
    /// the canonical `class`, cached once per class independently of the attribute name.
    fn class_read_hooks(&self, class: &str, asker: Asker) -> AttrRead {
        let key = (format!("\0{class}"), String::new(), asker);
        self.kept(&self.attr_reads, key, || {
            let mut out = AttrRead::default();
            for c in self.value_classes_for(class, asker) {
                self.read(|k| k.note(KeyKind::ClassFact, &c));
                let Some(d) = self.class(&c) else { continue };
                if !out.read_hooks_after_body {
                    out.read_hooks_after_body = self.bound_on_class(&c, "__getattribute__", asker)
                        || self.bound_on_class(&c, "__getattr__", asker);
                }
                for b in d.bases.iter().map(|b| self.canonical(b)) {
                    if !self.is_project_class(&b)
                        && !PLAIN_BASES.contains(&b.as_str())
                        && !out.external_bases.contains(&b)
                    {
                        out.external_bases.push(b);
                    }
                }
            }
            out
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
        !hooks.read_hooks_after_body && hooks.external_bases.iter().all(|b| catalog_stores(b))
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
