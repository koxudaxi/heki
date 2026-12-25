//! The attributes that lead from one class to another (`author = relationship("Author")`,
//! `author = models.ForeignKey(Author)`: the rows of `[[relations]]`), and what reading one on an
//! instance gives ([`ProjectDecls::relation_read`]). What a class body declares may add an
//! attribute to the class it names (`related_name="books"`), so the reads are filed for the whole
//! project ([`ProjectDecls::relation_reads`]).

use super::sentinels::called_name;
use super::stores::untyped_key;
use super::{
    KeyKind, ModuleDecls, ProjectDecls, TypeCtx, dotted_text, first_arg, is_unknown_base,
    subscript, unquote,
};
use crate::attempts::{CallArgs, call_args};
use crate::readonly::ContainerFamily;
use crate::types::{Args, Elem, Ty};
use heki_ir::walk::FnShape;
use heki_ir::{GlobalStores, VarId};
use heki_kb::{ClassAttribute, EffectiveEcosystemKb, Relation, Side, split_items};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    target: Option<Target>,
    annotated: Option<Ty>,
    gives: Gives,
    /// The attribute the related class gets.
    reverse: Option<(String, Gives)>,
}

/// The class a relation leads to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Target {
    /// By the name the module gives it.
    Class(String),
    /// By a string only the library looks up, among its own classes.
    Model(String),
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

/// The project classes of each name, by module and qualname.
type Models<'d> = FxHashMap<&'d str, Vec<(&'d str, &'d str)>>;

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
        let side = match row.many_with.as_deref().and_then(|name| self.keyword(name)) {
            _ if one == Some(false) => Some(Side::One),
            Some(_) => Some(Side::Many),
            None => side,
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
                let table = key.and_then(|key| self.key_table(&key));
                (self.found.keys).extend(table.map(|table| (class.clone(), table)));
            }
            return;
        };
        let decls = names.0;
        let position = row.target.arg.map_or(usize::MAX, usize::from);
        let passed = (call.passed.args.get(position).copied())
            .or_else(|| call.keyword(row.target.param.as_deref()?));
        let target = passed.and_then(|v| match call.text(v) {
            Some(name) => Some(match decls.resolve_dotted(name, true) {
                Some(class) => Target::Class(class),
                None => Target::Model(name.to_owned()),
            }),
            None => decls
                .resolve_dotted(&dotted_text(shape, v)?, true)
                .map(Target::Class),
        });
        let annotation = (shape.f.local_annotations.iter()).find(|a| a.target == attr);
        self.found.declared.push(Declared {
            class: class.clone(),
            attr: attr.to_owned(),
            base,
            target,
            annotated: annotation.and_then(|a| annotated(row, &a.annotation, decls)),
            gives: call.gives(row, row.gives),
            reverse: reverse(row, &call, names),
        });
    }

    /// The table the foreign key `call` makes points to (`author` of `ForeignKey("author.id")`).
    fn key_table(&self, call: &Call<'_>) -> Option<String> {
        let name = call.symbol.rsplit('.').next();
        let is_key = |row: &Relation| row.key.is_some() && row.key.as_deref() == name;
        let made = self.kb.relations.iter().any(is_key);
        let column = made
            .then(|| call.text(*call.passed.args.first()?))
            .flatten()?;
        let (table, _) = column.rsplit_once('.')?;
        Some(table.rsplit('.').next().unwrap_or(table).to_owned())
    }
}

/// The type the annotation `text` of a relation gives its reads ([`Relation::wrappers`]).
fn annotated(row: &Relation, text: &str, decls: &ModuleDecls) -> Option<Ty> {
    let text = unquote(text);
    let wraps = |head: &str| {
        let head = decls.resolve_dotted(head, true);
        head.is_some_and(|head| row.wrappers.contains(&head))
    };
    let held = subscript(text).filter(|(head, _)| wraps(head));
    decls.resolve_annotation_ty(held.map_or(text, |(_, inner)| first_arg(inner)))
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
    let (name, gives) = match call.keyword(&back.param) {
        None => {
            let class = call.shape.f.qualname.rsplit('.').next()?.to_lowercase();
            let name = back.default.as_ref()?.replace("{class}", &class);
            (name, Gives { side, many })
        }
        Some(var) => match call.text(var) {
            Some(name) => (name.to_owned(), Gives { side, many }),
            None => {
                let made = Call::of(call.shape, var, names)?;
                let name = made.text(*made.passed.args.first()?)?;
                (name.to_owned(), made.gives(row, side))
            }
        },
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
        let read = self.project.relation_read(class, attr)?;
        let collection = read.through_open().obj().map(|o| o.class.as_str());
        let keeps = |row: &&ClassAttribute| Some(split_items(&row.class).0) == collection;
        let Some(kept) = self.kb.class_attributes.iter().find(keeps) else {
            return Some(read);
        };
        let related = read.through_open().obj()?.args.item().ty()?;
        let related = &related.through_open().obj()?.class;
        let (own, _) = self.project.class_object_attribute(
            related,
            &kept.attribute,
            false,
            self.kb,
            self.asker(),
        )?;
        Some(self.class_row(&own, related)?.opened())
    }
}

impl ProjectDecls {
    /// What reading `attr` on an instance of `class` gives when the attribute is a relation: the
    /// one of the first class along the MRO that has the attribute.
    fn relation_read(&self, class: &str, attr: &str) -> Option<Ty> {
        self.read(|k| k.note(KeyKind::GrownGlobal, &untyped_key(attr)));
        let reads = self.elsewhere.relations.get(attr)?;
        for class in self.mro(class).iter() {
            if let Some(read) = reads.get(class) {
                return read.clone();
            }
            if self.class(class).is_some_and(|c| c.members.contains(attr)) {
                return None;
            }
        }
        None
    }

    /// [`super::stores::Elsewhere::relations`]. An annotation is taken as any other is. Without
    /// one, what heki finds by the name of a model or by the foreign keys is open, and so is
    /// every collection, which is of one of the library's own classes.
    pub(super) fn relation_reads(&self) -> Reads {
        let mut reads = Reads::default();
        let mut declared: Vec<(String, &Declared)> = Vec::new();
        let mut keys = Keys::default();
        for m in self.modules.values() {
            let Some(relations) = m.sparse.as_ref().map(|s| &s.relations) else {
                continue;
            };
            let fqn = |class: &str| format!("{}.{class}", m.module_name);
            declared.extend(relations.declared.iter().map(|d| (fqn(&d.class), d)));
            for (class, table) in &relations.keys {
                keys.0.entry(fqn(class)).or_default().push(table);
            }
            let tables = relations.tables.iter();
            (keys.1).extend(tables.map(|(class, table)| (fqn(class), &**table)));
        }
        let named = |(_, d): &(_, &Declared)| matches!(d.target, Some(Target::Model(_)));
        let by_name = declared.iter().any(named);
        let mut models = Models::default();
        for m in self.modules.values().filter(|_| by_name) {
            for class in m.classes.keys() {
                (models.entry(last_name(class)).or_default()).push((&m.module_name, class));
            }
        }
        let mut file = |class: &str, attr: &str, read: Option<Ty>| {
            let of_attr = reads.entry(attr.to_owned()).or_default();
            (of_attr.entry(class.to_owned()))
                .and_modify(|held| *held = held.take().filter(|t| Some(t) == read.as_ref()))
                .or_insert(read);
        };
        for (class, d) in &declared {
            let derives = |base: &String| self.mro(class).contains(&self.canonical(base));
            if !d.base.as_ref().is_none_or(derives) {
                continue;
            }
            let target = match &d.target {
                Some(Target::Class(name)) => Some(self.canonical(name)),
                Some(Target::Model(name)) => self.model_named(class, name, &models),
                None => None,
            };
            let target = target.filter(|t| self.is_project_class(t));
            let gives = |from: &str, to: &str, gives: &Gives| {
                let side = gives.side.or_else(|| self.side_by_keys(from, to, &keys));
                match side? {
                    Side::One => Some(Ty::inst(to)),
                    Side::Many => {
                        let items = Args::items(Elem::Of(Ty::inst(to)));
                        Some(Ty::container(gives.many.as_ref()?, items))
                    }
                }
            };
            let read = match (self.annotated_read(d), &target) {
                (Some(read), _) => Some(read),
                (None, Some(target)) => gives(class, target, &d.gives).map(|read| {
                    let known = matches!(d.target, Some(Target::Class(_)));
                    let known = known && d.gives.side == Some(Side::One);
                    if known { read } else { read.opened() }
                }),
                (None, None) => None,
            };
            file(class, &d.attr, read);
            if let (Some((name, back)), Some(target)) = (&d.reverse, &target) {
                file(target, name, gives(target, class, back).map(|t| t.opened()));
            }
        }
        reads
    }

    /// What the annotation of `d` says a read gives: an instance of a project class, or a
    /// collection.
    fn annotated_read(&self, d: &Declared) -> Option<Ty> {
        let read = self.declared_ty(d.annotated.as_ref()?)?;
        let class = &read.obj()?.class;
        let known = self.is_project_class(class) || ContainerFamily::of(class).is_some();
        known.then_some(read)
    }

    /// The class the library finds under `name` for a relation of `class`: itself (`"self"`),
    /// or the one class of the name that derives from a base of `class`, in a package the name
    /// gives (`"shop.Order"`), the one beside `class` where several do.
    fn model_named(&self, class: &str, name: &str, models: &Models<'_>) -> Option<String> {
        if name == "self" {
            return Some(class.to_owned());
        }
        let mro = self.mro(class);
        let shares = |base: &String| {
            base != "builtins.object" && !is_unknown_base(base) && mro.contains(base)
        };
        let (package, name) = name.rsplit_once('.').unwrap_or(("", name));
        let named = models.get(name)?.iter().filter(|(module, model)| {
            let mut parts = package.split('.').filter(|part| !part.is_empty());
            parts.all(|part| module.split('.').any(|p| p == part))
                && self.mro(&format!("{module}.{model}")).iter().any(shares)
        });
        let named: Vec<String> = named
            .map(|(module, model)| format!("{module}.{model}"))
            .collect();
        let package = |class: &str| class.rsplitn(3, '.').nth(2).map(str::to_owned);
        let mut near = named.iter().filter(|m| package(m) == package(class));
        match (&named[..], near.next(), near.next()) {
            ([only], ..) | (_, Some(only), None) => Some(only.clone()),
            _ => None,
        }
    }

    /// How many objects of the class `to` belong to one of `from`: the class whose table holds
    /// the foreign key has one of the other.
    fn side_by_keys(&self, from: &str, to: &str, (keys, tables): &Keys<'_>) -> Option<Side> {
        let points = |from: &str, to: &str| {
            let table = self.mro(to).iter().find_map(|c| tables.get(c).copied());
            let points_to = |key: &&str| match table {
                Some(table) => *key == table,
                // The library names the table after the class (`order_item`).
                None => key.replace('_', "") == last_name(to).to_lowercase(),
            };
            let from = self.mro(from);
            let mut keys = from.iter().filter_map(|c| keys.get(c)).flatten();
            keys.any(points_to)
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
