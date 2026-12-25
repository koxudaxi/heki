//! The attributes that lead from one class to another (`author = relationship("Author")`,
//! `author = models.ForeignKey(Author)`: the rows of `[[relations]]`), and what reading one on an
//! instance gives ([`ProjectDecls::relation_read`]). What a class body declares may add an
//! attribute to the class it names (`related_name="books"`), so the reads are filed for the whole
//! project ([`ProjectDecls::relation_reads`]).

use super::sentinels::called_name;
use super::stores::untyped_key;
use super::{
    Asker, KeyKind, ModuleDecls, ProjectDecls, TypeCtx, dotted_text, first_arg, is_unknown_base,
    subscript, unquote,
};
use crate::attempts::{CallArgs, call_args};
use crate::readonly::ContainerFamily;
use crate::types::{Args, Elem, Ty};
use heki_ir::walk::FnShape;
use heki_ir::{GlobalStores, VarId};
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
}

/// What reading each relation gives, by attribute and class; `None` where two declarations say
/// different things.
pub(super) type Reads = FxHashMap<String, BTreeMap<String, Option<Ty>>>;

/// The tables the foreign keys of each class point to, and the name each gives its table.
type Keys<'d> = (FxHashMap<String, Vec<&'d str>>, FxHashMap<String, &'d str>);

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
        let passed = call_args(&shape.inst(shape.copy_root(value))?.kind)?;
        let symbol = called_name(shape, value, decls, stores).filter(|_| !passed.unpacks)?;
        Some(Self {
            shape,
            symbol,
            passed,
        })
    }

    fn keyword(&self, name: &str) -> Option<VarId> {
        let mut passed = self.passed.kwargs.iter();
        let (_, value) = passed.find(|(k, _)| k.as_deref() == Some(name))?;
        Some(*value)
    }

    /// The string `var` holds.
    fn text(&self, var: VarId) -> Option<&'s str> {
        self.shape.str_const(self.shape.copy_root(var))
    }

    /// How many objects the relation gives as the keywords say it, `side` where none does.
    fn gives(&self, row: &Relation, side: Option<Side>) -> Gives {
        let one = (row.one_unless.as_deref()).and_then(|name| self.keyword(name));
        let one = one.and_then(|v| self.shape.bool_const(self.shape.copy_root(v)));
        let many = (row.many_with.as_deref()).is_some_and(|name| self.keyword(name).is_some());
        let side = match one {
            Some(false) => Some(Side::One),
            one => (one.is_some() || many).then_some(Side::Many).or(side),
        };
        let replaced = (row.other_collections.iter()).any(|(name, values)| {
            let kept = |s: &str| !values.is_empty() && !values.iter().any(|v| v == s);
            (self.keyword(name)).is_some_and(|v| !self.text(v).is_some_and(kept))
        });
        let many = (!replaced).then(|| row.many.clone());
        Gives { side, many }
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
        let position = row.target.arg.map_or(usize::MAX, usize::from);
        let passed = (call.passed.args.get(position).copied())
            .or_else(|| call.keyword(row.target.param.as_deref()?));
        let text = passed.and_then(|v| call.text(v));
        let by_name = text.is_some_and(|name| !decls.classes.contains_key(name));
        let name = (text.map(str::to_owned)).or_else(|| dotted_text(shape, passed?));
        let annotation = (shape.f.local_annotations.iter()).find(|a| a.target == attr);
        let said = annotation.map(|a| annotated(row, &a.annotation, decls));
        self.found.declared.push(Declared {
            class: class.clone(),
            attr: attr.to_owned(),
            base,
            target: name.and_then(|name| match by_name {
                true => Some(name),
                false => decls.resolve_dotted(&name, true),
            }),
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
    let both = (row.many_with.as_deref()).and_then(|name| call.keyword(name));
    let side = both.map(|_| Side::Many).or(back.gives);
    let many = Some(row.many.clone());
    let (name, gives) = match call.keyword(&back.param).map(|var| (var, call.text(var))) {
        None => {
            let class = call.shape.f.qualname.rsplit('.').next()?.to_lowercase();
            let name = back.default.as_ref()?.replace("{class}", &class);
            (name, Gives { side, many })
        }
        Some((_, Some(name))) => (name.to_owned(), Gives { side, many }),
        Some((var, None)) => {
            let made = Call::of(call.shape, var, names)?;
            let name = made.text(*made.passed.args.first()?)?;
            (name.to_owned(), made.gives(row, side))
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
        let read = self.project.relation_read(class, attr, self.asker())?;
        let collection = read.through_open().obj().map(|o| o.class.as_str());
        let keeps = |row: &&ClassAttribute| Some(split_items(&row.class).0) == collection;
        let Some(kept) = self.kb.class_attributes.iter().find(keeps) else {
            return Some(read);
        };
        let related = read.through_open().obj()?.args.item().ty()?;
        let related = &related.through_open().obj()?.class;
        let own = self.default_kept(related, kept)?;
        Some(self.class_row(&own, related)?.opened())
    }

    /// The class of the object of `row` that the library takes from `class` for the relations
    /// leading to it, Django's default manager: the one the first class along the MRO to bind any
    /// binds, whatever its name, or the one the library makes, or a base heki does not know may
    /// bind. `None` where that class binds several, whose order heki does not keep.
    fn default_kept(&self, class: &str, row: &ClassAttribute) -> Option<String> {
        let (project, kept) = (self.project, [split_items(&row.class).0]);
        let mro = project.mro(class);
        let bound = (mro.iter().filter_map(|c| Some((c, project.class(c)?))))
            .map(|(c, decl)| Vec::from_iter(project.may_bind_instances_of(c, decl, &kept)));
        let bound = { bound }.find(|names| !names.is_empty());
        let library = mro.iter().find(|c| project.of_library(c));
        let name = match bound.as_deref() {
            None if library.is_some_and(|c| *c != row.base) => return Some(row.class.clone()),
            None => &row.attribute,
            Some([name]) => *name,
            Some(_) => return None,
        };
        let held = project.class_object_attribute(class, name, false, self.kb, self.asker());
        Some(held?.0)
    }
}

impl ProjectDecls {
    /// What reading `attr` on an instance of `class` gives when the attribute is a relation: the
    /// one of the first class along the MRO that has the attribute, opened unless it is the same
    /// for every class the instance may be of.
    fn relation_read(&self, class: &str, attr: &str, asker: Asker) -> Option<Ty> {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        let reads = self.elsewhere.relations.get(attr)?;
        let along = |mro: &[String]| {
            let binds = |c: &&String| self.class(c).is_some_and(|c| c.members.contains(attr));
            let first = mro.iter().find(|c| reads.contains_key(*c) || binds(c))?;
            reads.get(first)?.as_ref()
        };
        let read = along(&self.mro(class))?;
        let known = read.is_open()
            || (self.row_of_every_value(&self.canonical(class), asker, along)).is_some();
        Some(if known { read.clone() } else { read.opened() })
    }

    /// Whether `class` is one of a library, whose bases heki does not know (`AbstractUser`).
    fn of_library(&self, class: &str) -> bool {
        !(class.starts_with("builtins.") || self.is_project_class(class))
    }

    /// [`super::stores::Elsewhere::relations`]. An annotation is taken as any other is. Without
    /// one the read is open: the library decides at run time what it gives.
    pub(super) fn relation_reads(&self) -> Reads {
        let mut reads = Reads::default();
        let mut declared: Vec<(String, &Declared)> = Vec::new();
        let mut keys = Keys::default();
        for (m, sparse) in (self.modules.values()).filter_map(|m| Some((m, m.sparse.as_ref()?))) {
            let relations = &sparse.relations;
            let fqn = |class: &str| format!("{}.{class}", m.module_name);
            declared.extend(relations.declared.iter().map(|d| (fqn(&d.class), d)));
            for (class, table) in &relations.keys {
                keys.0.entry(fqn(class)).or_default().push(table);
            }
            let tables = relations.tables.iter();
            (keys.1).extend(tables.map(|(class, table)| (fqn(class), &**table)));
        }
        let models = self.models_named(&declared);
        let mut file = |class: &str, attr: &str, read: Option<Ty>| {
            let of_attr = reads.entry(attr.to_owned()).or_default();
            (of_attr.entry(class.to_owned()))
                .and_modify(|held| *held = held.take().filter(|t| Some(t) == read.as_ref()))
                .or_insert(read);
        };
        for (class, d) in &declared {
            let derives = |base: &String| {
                (self.mro(class).iter()).any(|c| self.of_library(c) || *c == self.canonical(base))
            };
            if !d.base.as_ref().is_none_or(derives) {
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
                Some(said) => self.annotated_read(said),
                None => (target.as_ref())
                    .and_then(|target| gives(class, target, &d.gives))
                    .map(|read| read.opened()),
            };
            let of = |read: &Ty| {
                let item = read.obj()?.args.item().ty();
                Some(item.as_ref().unwrap_or(read).obj()?.class.clone())
            };
            let target = target.or_else(|| of(read.as_ref()?));
            file(class, &d.attr, read);
            if let (Some((name, back)), Some(target)) = (&d.reverse, &target) {
                file(target, name, gives(target, class, back).map(|t| t.opened()));
            }
        }
        reads
    }

    /// What the annotation `said` of a relation says a read gives: an instance of a project class,
    /// or a collection.
    fn annotated_read(&self, said: &Ty) -> Option<Ty> {
        let read = self.declared_ty(said)?;
        let class = &read.obj()?.class;
        let known = self.is_project_class(class) || ContainerFamily::of(class).is_some();
        known.then_some(read)
    }

    /// The classes the strings of the relations `declared` may mean, each at `""`, at its package
    /// with a dot after it, and at the paths a string may give before its name: Django names an app
    /// by one part of the module's path, SQLAlchemy a module by its end.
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
                for base in mro.iter().filter(shared) {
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
    /// or the one class of the name that derives from a base of `class`, below the path the name
    /// gives (`"shop.Order"`), else beside `class` or anywhere.
    fn model_named(&self, class: &str, name: &str, models: &Models<'_>) -> Option<String> {
        if name == "self" {
            return Some(class.to_owned());
        }
        let beside = package(class.rsplit_once('.')?.0);
        let (path, name) = name.rsplit_once('.').unwrap_or((beside, name));
        let mro = self.mro(class);
        let only = |place: &str| {
            let of = |base: &String| models.get(&(name, place, base.clone()));
            let mut found = mro.iter().filter_map(of);
            let first = found.next()?.as_ref()?;
            (found.all(|model| model.as_ref() == Some(first))).then(|| first.clone())
        };
        only(path).or_else(|| only("").filter(|_| path == beside))
    }

    /// How many objects of the class `to` belong to one of `from`: the class whose table holds
    /// the foreign key has one of the other.
    fn side_by_keys(&self, from: &str, to: &str, (keys, tables): &Keys<'_>) -> Option<Side> {
        let points = |from: &str, to: &str| {
            let table = self.mro(to).iter().find_map(|c| tables.get(c).copied());
            let points_to = |key: &&str| match table {
                // A key names a table without a dot, or the class of a column.
                _ if key.contains('.') => self.mro(to).contains(&self.canonical(key)),
                Some(table) => *key == table,
                // The library names the table after the class (`order_item`).
                None => key.replace('_', "") == last_name(to).to_lowercase(),
            };
            let from = self.mro(from);
            (from.iter().filter_map(|c| keys.get(c)).flatten()).any(points_to)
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
