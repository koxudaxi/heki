//! The attributes that lead from one class to another (`author = relationship("Author")`,
//! `author = models.ForeignKey(Author)`: the rows of `[[relations]]`), and what reading one on an
//! instance gives ([`ProjectDecls::relation_read`]). What a class body declares may add an
//! attribute to the class it names (`related_name="books"`), so the reads are filed for the whole
//! project ([`ProjectDecls::relation_reads`]).

use super::sentinels::{called_name, module_read};
use super::stores::untyped_key;
use super::{
    Asker, BoundArg, KeyKind, ModuleDecls, ProjectDecls, TypeCtx, bound_arg, dotted_text,
    first_arg, is_unknown_base, subscript, unquote,
};
use crate::attempts::{CallArgs, call_args};
use crate::readonly::ContainerFamily;
use crate::relation_reads;
use crate::types::{Args, Elem, Ty};
use heki_ir::walk::FnShape;
use heki_ir::{DictEntry, GlobalStores, Inst, InstKind, VarId};
use heki_kb::{ClassAttribute, EffectiveEcosystemKb, Relation, Side, split_items};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What the class bodies of a module say of relations ([`super::SparseDecls::relations`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relations {
    declared: Vec<Declared>,
    /// The tables the foreign keys of the module's classes point to, with the class.
    keys: Vec<(String, String)>,
    /// The names the module's classes give their tables, with the class.
    tables: Vec<(String, String)>,
}

/// An attribute a class body binds to a call of a `[[relations]]` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Declared {
    class: String,
    attr: String,
    /// The base the class has when the call declares a relation ([`Relation::base`]).
    base: Option<String>,
    /// The class it leads to, `by_name` with a string only the library looks up among its own.
    target: Option<String>,
    by_name: bool,
    annotated: Option<Ty>,
    gives: Gives,
    /// The attribute the related class gets.
    reverse: Option<(String, Gives)>,
}

/// How many objects reading a relation gives: `None` where the foreign keys say it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Gives {
    side: Option<Side>,
    /// The class of a collection, `None` where the call makes one of another class.
    many: Option<String>,
    /// Reading it loads them ([`Relation::loading`]).
    on_read: bool,
}

/// What reading a relation gives, and whether it runs a query to load that unless something
/// before did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Read {
    /// `None` where two declarations say different things.
    gives: Option<Ty>,
    queries: bool,
}

/// The reads of the relations, by attribute and class.
pub(super) type Reads = FxHashMap<String, BTreeMap<String, Read>>;

/// Where the foreign keys of each class point to (a class, or a table by its name with and without
/// `_`), and the name each class gives its table.
type Keys<'d> = (
    FxHashMap<String, FxHashSet<String>>,
    FxHashMap<String, &'d str>,
);

/// The project class a string may mean, by its name, a place ([`ProjectDecls::models_named`]) and
/// a base of the class; `None` where several do.
type Models<'d> = FxHashMap<(&'d str, &'d str, String), Option<String>>;

/// Finds the relations of a module's class bodies.
pub(super) struct Finder<'a> {
    pub kb: &'a EffectiveEcosystemKb,
    pub found: Relations,
}

/// A call of a module-level name, without `*` or `**` arguments.
struct Call<'s> {
    shape: &'s FnShape<'s>,
    symbol: String,
    passed: CallArgs<'s>,
}

impl<'s> Call<'s> {
    fn of(
        shape: &'s FnShape<'s>,
        value: VarId,
        (decls, stores): (&ModuleDecls, &GlobalStores<'_>),
    ) -> Option<Self> {
        let call = &shape.inst(shape.copy_root(value))?.kind;
        let passed = call_args(call).filter(|passed| !passed.unpacks)?;
        // A method of an object the module makes (`db = SQLAlchemy()`).
        let of_own = || match call {
            InstKind::MethodCall { recv, method, .. } => module_read(shape, *recv)
                .map(|object| format!("{}.{object}.{method}", decls.module_name)),
            _ => None,
        };
        let symbol = called_name(shape, value, decls, stores).or_else(of_own)?;
        Some(Self {
            shape,
            symbol,
            passed,
        })
    }

    /// What the call passes at the position `arg` or by the keyword `name`.
    fn given(&self, arg: Option<u8>, name: Option<&str>) -> Option<VarId> {
        match bound_arg(self.passed.args, self.passed.kwargs, None, (arg, name)) {
            BoundArg::Var(v) => Some(v),
            BoundArg::Unbound | BoundArg::Unpacked => None,
        }
    }

    /// The string `var` holds.
    fn text(&self, var: VarId) -> Option<&'s str> {
        self.shape.str_const(self.shape.copy_root(var))
    }

    /// `True` or `False`, when `var` is one.
    fn switch(&self, var: VarId) -> Option<bool> {
        self.shape.bool_const(self.shape.copy_root(var))
    }

    /// How many objects the relation gives as the keywords say it, `side` where none does.
    fn gives(&self, row: &Relation, side: Option<Side>) -> Gives {
        let one = self.given(None, row.one_unless.as_deref());
        let one = one.and_then(|v| self.switch(v));
        let many = (self.given(row.many_with.arg, row.many_with.param.as_deref())).is_some();
        let side = match one {
            Some(false) => Some(Side::One),
            one => (one.is_some() || many).then_some(Side::Many).or(side),
        };
        let replaced = (row.other_collections.iter()).any(|(name, values)| {
            let kept = |s: &str| !values.is_empty() && !values.iter().any(|v| v == s);
            let kept = |v: VarId| self.text(v).is_some_and(kept) || self.switch(v).is_some();
            (self.given(None, Some(name))).is_some_and(|v| !kept(v))
        });
        let many = (!replaced).then(|| row.many.clone());
        let on_read = self.on_read(row);
        Gives {
            side,
            many,
            on_read,
        }
    }

    /// Whether the call leaves loading the related objects to a read ([`Relation::loading`]).
    fn on_read(&self, row: &Relation) -> bool {
        let Some(loading) = &row.loading else {
            return true;
        };
        let within = (loading.within.as_ref()).and_then(|name| self.given(None, Some(name)));
        let said = match within.map(|v| self.shape.inst(self.shape.copy_root(v))) {
            None => self.given(None, Some(&loading.param)),
            Some(Some(Inst {
                kind: InstKind::DictLiteral { entries, .. },
                ..
            })) => entries.iter().rev().find_map(|entry| match entry {
                DictEntry::KeyValue { key, value } => {
                    (self.text(*key)? == loading.param).then_some(*value)
                }
                DictEntry::Unpack { dict } => Some(*dict),
            }),
            Some(_) => return false,
        };
        said.is_none_or(|v| {
            let on_read = |text: &str| loading.on_read.iter().any(|t| t == text);
            self.text(v).is_some_and(on_read) || self.switch(v) == Some(true)
        })
    }
}

impl Finder<'_> {
    /// Files what was found in `decls`, sorted: the bindings of a class body come in no order.
    pub(super) fn record(mut self, decls: &mut ModuleDecls) {
        (self.found.declared).sort_by(|a, b| (&a.class, &a.attr).cmp(&(&b.class, &b.attr)));
        self.found.keys.sort();
        self.found.tables.sort();
        if self.found != Relations::default() {
            decls.sparse.get_or_insert_with(Box::default).relations = self.found;
        }
    }

    /// Notes the relation, the foreign key, or the name of the table that the class body `shape`
    /// binds to `attr` with `value`.
    pub(super) fn bind(
        &mut self,
        shape: &FnShape<'_>,
        attr: &str,
        value: VarId,
        names: (&ModuleDecls, &GlobalStores<'_>),
    ) {
        let class = &shape.f.qualname;
        let named = |row: &Relation| row.table.as_deref() == Some(attr);
        if let Some(table) = shape.str_const(shape.copy_root(value))
            && self.kb.relations.iter().any(named)
        {
            self.found.tables.push((class.clone(), table.to_owned()));
        }
        let Some(call) = Call::of(shape, value, names) else {
            return;
        };
        let Some((row, base)) = self.kb.relation(&call.symbol) else {
            for &column in call.passed.args {
                let key = Call::of(shape, column, names);
                let table = key.and_then(|key| self.key_table(&key, names.0));
                (self.found.keys).extend(table.map(|table| (class.clone(), table)));
            }
            return;
        };
        let decls = names.0;
        let passed = call.given(row.target.arg, row.target.param.as_deref());
        let text = passed.and_then(|v| call.text(v)).map(str::to_owned);
        let by_name = text.is_some();
        let named = || decls.resolve_dotted(&dotted_text(shape, passed?)?, true);
        let annotation = (shape.f.local_annotations.iter()).find(|a| a.target == attr);
        let said = annotation.map(|a| annotated(row, &a.annotation, decls));
        self.found.declared.push(Declared {
            class: class.clone(),
            attr: attr.to_owned(),
            base,
            target: text.or_else(named),
            by_name,
            gives: call.gives(row, row.gives),
            annotated: said,
            reverse: reverse(row, &call, names),
        });
    }

    /// The table the foreign key `call` makes points to (`author` of `ForeignKey("author.id")`),
    /// or the class of the column it is given (`ForeignKey(Author.id)`).
    fn key_table(&self, call: &Call<'_>, decls: &ModuleDecls) -> Option<String> {
        let name = last_name(&call.symbol);
        let made = (self.kb.relations.iter()).any(|row| row.key.as_deref() == Some(name));
        let column = *call.passed.args.first().filter(|_| made)?;
        let Some(text) = call.text(column) else {
            let column = dotted_text(call.shape, column)?;
            return decls.resolve_dotted(column.rsplit_once('.')?.0, true);
        };
        Some(last_name(text.rsplit_once('.')?.0).to_owned())
    }
}

/// The type the annotation `text` of a relation gives its reads ([`Relation::wrappers`]). One heki
/// cannot read may name another collection: it says no more than an object.
fn annotated(row: &Relation, text: &str, decls: &ModuleDecls) -> Ty {
    let text = unquote(text);
    let known = |head: String| row.wrappers.contains(&head);
    let wraps = |head: &str| decls.resolve_dotted(head, true).is_some_and(known);
    let held = subscript(text).filter(|(head, _)| wraps(head));
    let said = decls.resolve_annotation_ty(held.map_or(text, |(_, inner)| first_arg(inner)));
    said.unwrap_or_else(|| Ty::inst("builtins.object"))
}

/// The attribute `call` adds to the related class, and what the call says of its reads.
fn reverse(
    row: &Relation,
    call: &Call<'_>,
    names: (&ModuleDecls, &GlobalStores<'_>),
) -> Option<(String, Gives)> {
    let back = row.reverse.as_ref()?;
    // Many to many is so from both classes.
    let both = call.given(row.many_with.arg, row.many_with.param.as_deref());
    let side = both.map(|_| Side::Many).or(back.gives);
    let made = Gives {
        side,
        many: Some(row.many.clone()),
        on_read: true,
    };
    let named = call.given(back.arg, Some(&back.param));
    let (name, gives) = match named.map(|var| (var, call.text(var))) {
        None => {
            let class = call.shape.f.qualname.rsplit('.').next()?.to_lowercase();
            let name = back.default.as_ref()?.replace("{class}", &class);
            (name, made)
        }
        Some((_, Some(name))) => (name.to_owned(), made),
        Some((var, None)) => {
            let back = Call::of(call.shape, var, names)?;
            let name = back.text(*back.passed.args.first()?)?;
            (name.to_owned(), back.gives(row, side))
        }
    };
    // Django makes no attribute of a name ending in `+`, and completes one with `%` for each
    // subclass.
    (!name.contains(['%', '+'])).then_some((name, gives))
}

impl TypeCtx<'_> {
    /// What reading `attr` on an instance of `class` gives when the attribute is a relation. The
    /// collection a library also keeps on each class, Django's manager, is of a class deriving
    /// from the one the related class has.
    pub(crate) fn relation_read(&self, class: &str, attr: &str) -> Option<Ty> {
        let read = self.project.relation_read(class, attr)?.gives.clone()?;
        let collection = read.obj()?;
        let keeps = |row: &&ClassAttribute| split_items(&row.class).0 == collection.class;
        let Some(kept) = self.kb.class_attributes.iter().find(keeps) else {
            return Some(read);
        };
        let related = &collection.args.item().ty()?.obj()?.class.clone();
        let own = self.default_kept(related, kept)?;
        Some(self.class_row(&own, related)?.opened())
    }

    /// The class of the object of `row` that the library takes from `class` for the relations
    /// leading to it, Django's default manager: the one the first class along the MRO to bind any
    /// binds, whatever its name (`None` where it binds several, whose order heki does not keep), or
    /// the library's.
    fn default_kept(&self, class: &str, row: &ClassAttribute) -> Option<String> {
        let (project, asker) = (self.project, self.asker());
        let find = || {
            let (kept, mro) = ([split_items(&row.class).0], project.mro(class));
            let bound = (mro.iter().filter_map(|c| Some((c, project.class(c)?))))
                .map(|(c, decl)| Vec::from_iter(project.may_bind_instances_of(c, decl, &kept)));
            let bound = { bound }.find(|names| !names.is_empty());
            let library = mro.iter().find(|c| project.of_library(c));
            let held = |name| project.class_object_attribute(class, name, false, self.kb, asker);
            match bound.as_deref() {
                None if library.is_some_and(|c| *c != row.base) => Some((row.class.clone(), true)),
                None => held(&row.attribute),
                Some([name]) => held(name),
                Some(_) => None,
            }
        };
        // Kept with the answers for one attribute: the class of the row names none.
        let key = (class.to_owned(), row.class.clone(), false, asker);
        Some(project.class_object_attributes.ask(project, key, find)?.0)
    }

    /// The relation that reading `attr` on an instance of `class` runs a query for, unless
    /// something loaded it.
    pub fn relation(&self, class: &str, attr: &str) -> Option<relation_reads::Relation> {
        let read = (self.project.relation_read(class, attr)).filter(|read| read.queries)?;
        let gives = read.gives.as_ref()?.through_open().obj()?;
        let many = !self.project.is_project_class(&gives.class);
        let item = if many {
            gives.args.item().ty()?
        } else {
            Ty::Inst(gives.clone())
        };
        Some(relation_reads::Relation {
            class: class.to_owned(),
            attr: attr.to_owned(),
            to: item.through_open().obj()?.class.clone(),
            many,
            manager: many && ContainerFamily::of(&gives.class).is_none(),
        })
    }

    /// [`Self::relation`] of the last of the attributes `path`, read one after the other from an
    /// instance of `class` on. The way back leads to the object the function came from, which has
    /// it: `None`.
    pub fn relation_at(&self, class: &str, path: &[String]) -> Option<relation_reads::Relation> {
        let mut read: Option<relation_reads::Relation> = None;
        for attr in path {
            let on = read.as_ref().map_or(class, |r| &r.to);
            let next = self.relation(on, attr)?;
            if !next.many && read.is_some_and(|r| r.class == next.to) {
                return None;
            }
            read = Some(next);
        }
        read
    }
}

impl ProjectDecls {
    /// Whether a project class that derives from the library class `base` has the method `name`.
    /// Kept for the project with the answers for one attribute of a project class.
    pub(crate) fn method_below(&self, base: &str, name: &str, asker: Asker) -> bool {
        let find = || {
            let below = self.subclasses_of(base, asker).into_iter();
            let mut having = below.filter(|class| self.mro_method(class, name).is_some());
            having.next().map(|class| (class, true))
        };
        let key = (base.to_owned(), name.to_owned(), false, asker);
        self.class_object_attributes.ask(self, key, find).is_some()
    }

    /// Whether a class has a relation of the name `attr`.
    pub(crate) fn names_relation(&self, attr: &str) -> bool {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        self.elsewhere.relations.contains_key(attr)
    }

    /// The relation of the first class along the MRO of `class` that has the attribute `attr`.
    fn relation_read(&self, class: &str, attr: &str) -> Option<&Read> {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        let reads = self.elsewhere.relations.get(attr)?;
        let binds = |c: &String| self.class(c).is_some_and(|c| c.members.contains(attr));
        let mro = self.mro(class);
        let first = (mro.iter()).find(|c| reads.contains_key(*c) || binds(c))?;
        reads.get(first)
    }

    /// Whether `class` is one of a library, whose bases heki does not know (`AbstractUser`).
    fn of_library(&self, class: &str) -> bool {
        !(class.starts_with("builtins.") || self.is_project_class(class))
    }

    /// [`super::stores::Elsewhere::relations`]. An annotation wins over the call.
    pub(super) fn relation_reads(&self) -> Reads {
        let mut reads = Reads::default();
        let mut declared: Vec<(String, &Declared)> = Vec::new();
        let mut keys = Keys::default();
        for (m, sparse) in (self.modules.values()).filter_map(|m| Some((m, m.sparse.as_ref()?))) {
            let relations = &sparse.relations;
            let fqn = |class: &str| format!("{}.{class}", m.module_name);
            declared.extend(relations.declared.iter().map(|d| (fqn(&d.class), d)));
            for (class, to) in &relations.keys {
                // The library names the table after the class (`order_item`).
                let names = [self.canonical(to), to.replace('_', "")];
                keys.0.entry(fqn(class)).or_default().extend(names);
            }
            let tables = relations.tables.iter();
            (keys.1).extend(tables.map(|(class, table)| (fqn(class), &**table)));
        }
        let models = self.models_named(&declared);
        // The library decides at run time what a read gives.
        let mut file = |class: &str, attr: &str, gives: Option<Ty>, queries: bool| {
            let gives = gives.map(|t| t.opened());
            let of_attr = reads.entry(attr.to_owned()).or_default();
            (of_attr.entry(class.to_owned()))
                .and_modify(|held| {
                    held.gives = held.gives.take().filter(|t| Some(t) == gives.as_ref());
                    held.queries &= queries;
                })
                .or_insert(Read { gives, queries });
        };
        for (class, d) in &declared {
            let of = |c: &String, base| self.of_library(c) || *c == self.canonical(base);
            if (d.base.as_ref()).is_some_and(|base| !self.mro(class).iter().any(|c| of(c, base))) {
                continue;
            }
            let target = d.target.as_ref().and_then(|name| match d.by_name {
                true => self.model_named(class, name, &models),
                false => Some(self.canonical(name)).filter(|t| self.is_project_class(t)),
            });
            let gives = |from: &str, to: &str, gives: &Gives| {
                let side = gives.side.or_else(|| self.side_by_keys(from, to, &keys));
                let items = || Args::items(Elem::Of(Ty::inst(to)));
                Some(match side? {
                    Side::One => Ty::inst(to),
                    Side::Many => Ty::container(gives.many.as_ref()?, items()),
                })
            };
            let read = match &d.annotated {
                Some(said) => self.declared_ty(said).filter(|t| {
                    let known =
                        |c: &str| self.is_project_class(c) || ContainerFamily::of(c).is_some();
                    t.obj().is_some_and(|o| known(&o.class))
                }),
                None => (target.as_ref()).and_then(|target| gives(class, target, &d.gives)),
            };
            // The class with a backref: none where the relation gives a mapping.
            let related = |read: &Ty| match &read.obj()?.args {
                Args::Items(item) => Some(item.clone().ty()?.obj()?.class.clone()),
                _ => Some(read.obj()?.class.clone()),
            };
            let target = target.or_else(|| related(read.as_ref()?));
            file(class, &d.attr, read, d.gives.on_read);
            if let (Some((name, back)), Some(target)) = (&d.reverse, &target) {
                file(target, name, gives(target, class, back), back.on_read);
            }
        }
        reads
    }

    /// The classes the strings of the relations `declared` may mean, each at `""`, at its package
    /// with a dot after it, and at the paths a string may give before its name (one part of the
    /// module's path in Django, its end in SQLAlchemy). The base `""` is any class of a library.
    fn models_named<'d>(&'d self, declared: &[(String, &'d Declared)]) -> Models<'d> {
        let asked = declared.iter().filter(|(_, d)| d.by_name);
        let asked = asked.filter_map(|(_, d)| Some(last_name(d.target.as_ref()?)));
        let asked: FxHashSet<&str> = asked.collect();
        let mut models = Models::default();
        for m in self.modules.values() {
            let module = &*m.module_name;
            let ends = module.match_indices('.').map(|(i, _)| &module[i + 1..]);
            let paths = ends.chain(module.split('.'));
            let places: BTreeSet<&str> = paths.chain(["", module, package(module)]).collect();
            for class in m.classes.keys().filter(|c| asked.contains(last_name(c))) {
                let fqn = format!("{module}.{class}");
                let mro = self.mro(&fqn);
                let shared = |base: &&String| *base != "builtins.object" && !is_unknown_base(base);
                let library = mro.iter().any(|c| self.of_library(c)).then(String::new);
                for base in mro.iter().filter(shared).cloned().chain(library) {
                    for place in &places {
                        (models.entry((last_name(class), place, base.clone())))
                            .and_modify(|held| *held = None)
                            .or_insert_with(|| Some(fqn.clone()));
                    }
                }
            }
        }
        models
    }

    /// The class the library finds under `name` for a relation of `class`: itself (`"self"`),
    /// or the one class of the name that derives from a base of `class` below the path the name
    /// gives (`"shop.Order"`), or in the module of `class`, beside it or anywhere. In the first of
    /// these places it may be any class of a library's.
    fn model_named(&self, class: &str, name: &str, models: &Models<'_>) -> Option<String> {
        if name == "self" {
            return Some(class.to_owned());
        }
        let module = class.rsplit_once('.')?.0;
        let (places, name) = match name.rsplit_once('.') {
            Some((path, name)) => (vec![path], name),
            None => (vec![module, package(module), ""], name),
        };
        let named = |place, base: &str| models.get(&(name, place, base.to_owned()))?.clone();
        let (own, mro) = (places[0], self.mro(class));
        let mut places = places.into_iter();
        let shared = places.find_map(|place| mro.iter().find_map(|base| named(place, base)));
        shared.or_else(|| named(own, ""))
    }

    /// How many objects of the class `to` belong to one of `from`: the class whose table holds
    /// the foreign key has one of the other.
    fn side_by_keys(&self, from: &str, to: &str, (keys, tables): &Keys<'_>) -> Option<Side> {
        let points = |from: &str, to: &str| {
            let (from, classes) = (self.mro(from), self.mro(to));
            let table = classes.iter().find_map(|c| tables.get(c).copied());
            let table = table.map_or_else(|| last_name(to).to_lowercase(), str::to_owned);
            let is = |to: &FxHashSet<String>| {
                to.contains(&table) || classes.iter().any(|c| to.contains(c))
            };
            from.iter().filter_map(|c| keys.get(c)).any(is)
        };
        match (points(from, to), points(to, from)) {
            (true, false) => Some(Side::One),
            (false, true) => Some(Side::Many),
            _ => None,
        }
    }
}

/// The name of a class without its module or package.
fn last_name(class: &str) -> &str {
    class.rsplit('.').next().unwrap_or(class)
}

/// The package of `module` with the dot after it, or `""`.
fn package(module: &str) -> &str {
    module.rfind('.').map_or("", |dot| &module[..=dot])
}
