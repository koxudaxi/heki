//! The rows of the module's tables: module-level names bound once to a tuple, list, set, or
//! dict display (or `frozenset` / `types.MappingProxyType` of one) whose items a configuration's `[sources]` reads as rows ([`ModuleDecls::literal_rows`],
//! [`super::ProjectDecls::literal_rows`]).

use super::{ArgSlot, Asker, ModuleDecls, ModuleRead, ProjectDecls, import_target, module_read};
use crate::ModuleInput;
use crate::lambdas::dotted_name;

use heki_ast::Span;
use heki_ir::walk::FnShape;
use heki_ir::{BuiltinKind, ConstLiteral, DictEntry, InstKind, VarId};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// One row of a table, as the display writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiteralRow {
    /// A call (`Fact("pkg.Model", name="_cache")`): the callee by the dotted name the module's
    /// names give it, and the arguments it passes by position and by keyword.
    Call {
        callee: String,
        args: Box<[Cell]>,
        kwargs: Box<[(String, Cell)]>,
    },
    /// A tuple display's items, by position.
    Items(Box<[Cell]>),
    /// A dict item's key and value. A later item of the same key, or an unpacked mapping after
    /// it, may replace it ([`ProjectDecls::source_rows`]).
    Entry(Box<[Cell]>),
    /// A row heki does not read: an unpacked one (`*MORE`, `**more`), a call with an unpacked
    /// argument, or any other value (a comprehension, a variable, a call of a method).
    Unreadable,
}

/// One value of a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cell {
    /// A string literal.
    Text(Arc<str>),
    /// A name, or an attribute of one, by the dotted name the module's names give it: a class
    /// (`Model`), an enum member (`Kind.FACT`), another constant.
    Name(String),
    /// Any other value: a number, an f-string, a call.
    Unreadable,
}

impl Cell {
    fn readable(&self) -> bool {
        !matches!(self, Self::Unreadable)
    }
}

/// [`ModuleDecls::literal_rows`]: the rows of each name the module's IR fixes as a table
/// (`heki_ir::ModuleConstants::tables`), unless an import binds it. A table none of whose
/// values heki reads (`OFFSETS = ((0, 1), (2, 3))`) is left out: no source reads a field of it.
pub(super) fn literal_rows(
    input: &ModuleInput<'_>,
    decls: &ModuleDecls,
) -> BTreeMap<String, Box<[LiteralRow]>> {
    let tables = &input.ir.constants.tables;
    if tables.is_empty() {
        return BTreeMap::new();
    }
    let body = input.ir.function(input.ir.module_fn);
    let shape = FnShape::new(body);
    let imports: FxHashMap<Span, String> = (input.semantic.imports.iter())
        .filter_map(|imp| Some((imp.span, import_target(imp, input)?)))
        .collect();
    let cell = |v: VarId| -> Cell {
        if let Some(InstKind::Const {
            literal: ConstLiteral::Str(text),
            ..
        }) = shape.inst(shape.copy_root(v)).map(|i| &i.kind)
        {
            return Cell::Text(Arc::from(text.as_str()));
        }
        let text = match module_read(&shape, &imports, v) {
            Some(ModuleRead::Imported(fqn)) => return Cell::Name(fqn),
            Some(ModuleRead::Name(text)) => Some(text),
            // A name the module body binds itself, a class it defines (`Fact`) or an attribute
            // of one (`Kind.FACT`), is its value in the body, named by the name it holds.
            None => dotted_name(&shape, true, v),
        };
        match text.and_then(|text| decls.resolve_dotted(&text, true)) {
            Some(fqn) => Cell::Name(fqn),
            None => Cell::Unreadable,
        }
    };
    let row = |v: VarId| -> LiteralRow {
        let root = shape.copy_root(v);
        let Some(inst) = shape.inst(root) else {
            return LiteralRow::Unreadable;
        };
        match &inst.kind {
            InstKind::Call {
                callee_var: Some(callee),
                args,
                kwargs,
                star_from: None,
                ..
            } if kwargs.iter().all(|(k, _)| k.is_some()) => match cell(*callee) {
                Cell::Name(callee) => LiteralRow::Call {
                    callee,
                    args: args.iter().map(|a| cell(*a)).collect(),
                    kwargs: (kwargs.iter())
                        .filter_map(|(k, v)| Some((k.clone()?, cell(*v))))
                        .collect(),
                },
                _ => LiteralRow::Unreadable,
            },
            InstKind::AllocBuiltin {
                dst,
                kind: BuiltinKind::Tuple,
                elems,
            } if (0..elems.len()).all(|i| !body.is_starred(*dst, i)) => {
                LiteralRow::Items(elems.iter().map(|e| cell(*e)).collect())
            }
            _ => LiteralRow::Unreadable,
        }
    };
    let mut out = BTreeMap::new();
    for inst in body.blocks.iter().flat_map(|b| &b.insts) {
        let InstKind::StoreGlobal { name, value } = &inst.kind else {
            continue;
        };
        if !tables.contains(name) || decls.imports.contains_key(name) {
            continue;
        }
        // `tables` holds only names bound to a tuple, list, set or dict display, or to a call of
        // `frozenset` or `types.MappingProxyType` (also on the module) around one, its one argument
        // ([`heki_ir::ModuleConstants::tables`]): the items of a dict, the elements of the others.
        let display = match shape.inst(shape.copy_root(*value)).map(|i| &i.kind) {
            Some(InstKind::Call { args, .. } | InstKind::MethodCall { args, .. }) => args[0],
            _ => *value,
        };
        let root = shape.inst(shape.copy_root(display)).map(|i| &i.kind);
        let entries: &[DictEntry] = match root {
            Some(InstKind::DictLiteral { entries, .. }) => entries,
            _ => &[],
        };
        let rows: Box<[LiteralRow]> = match root {
            // A set member is a row of one value, as a dict key is a row's first value.
            Some(InstKind::AllocBuiltin { dst, elems, kind }) => (elems.iter().enumerate())
                .map(|(i, e)| match body.is_starred(*dst, i) {
                    true => LiteralRow::Unreadable,
                    false if *kind == BuiltinKind::Set => LiteralRow::Items(Box::new([cell(*e)])),
                    false => row(*e),
                })
                .collect(),
            _ => (entries.iter())
                .map(|entry| match entry {
                    DictEntry::KeyValue { key, value } => {
                        LiteralRow::Entry(Box::new([cell(*key), cell(*value)]))
                    }
                    DictEntry::Unpack { .. } => LiteralRow::Unreadable,
                })
                .collect(),
        };
        let readable = |r: &LiteralRow| match r {
            LiteralRow::Call { args, kwargs, .. } => {
                args.iter().any(Cell::readable) || kwargs.iter().any(|(_, c)| c.readable())
            }
            LiteralRow::Items(cells) | LiteralRow::Entry(cells) => cells.iter().any(Cell::readable),
            LiteralRow::Unreadable => false,
        };
        if rows.iter().any(readable) {
            out.insert(name.clone(), rows);
        }
    }
    out
}

/// A value a source reads of a row ([`ProjectDecls::source_rows`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowValue {
    /// A string literal, or the text of the string constant the row names.
    Text(String),
    /// A name that is no string constant, by its canonical dotted name: a class, an enum
    /// member.
    Name(String),
}

/// The values of a source's fields in one row, by the field's position in the source's
/// `fields`: `None` where the row passes nothing heki reads for the field (a value it does not
/// read, or none, which leaves a default heki does not guess).
pub type RowFields = Box<[Option<RowValue>]>;

impl ProjectDecls {
    /// The rows of the table `table` ([`Self::literal_rows`]) as a source reads them: each the
    /// values of `fields`, those of a call of the class `rows` by keyword or by the position its
    /// constructor binds them to, or without `rows` the items of a tuple display or a dict
    /// item's key and value by position. A row of another shape (a call of another callable, a
    /// tuple where `rows` names a class) is `None`, as is one heki does not read. `None` when
    /// `table` names no table heki reads.
    pub fn source_rows(
        &self,
        table: &str,
        rows: Option<&str>,
        fields: &[String],
        asker: Asker,
    ) -> Option<Vec<Option<RowFields>>> {
        let literal = self.literal_rows(table, asker)?;
        let class = rows.map(|class| self.canonical(class));
        // The field each position of a call binds, found once per position.
        let mut positions: Vec<Option<usize>> = Vec::new();
        let value = |cell: &Cell| match cell {
            Cell::Text(text) => Some(RowValue::Text(text.to_string())),
            Cell::Name(fqn) => Some(match self.str_constant(fqn, asker) {
                Some(text) => RowValue::Text(text.to_owned()),
                None => RowValue::Name(self.canonical(fqn)),
            }),
            Cell::Unreadable => None,
        };
        let field = |name: &str| fields.iter().position(|f| f == name);
        let mut out = Vec::with_capacity(literal.len());
        for row in literal {
            let mut values: Vec<Option<RowValue>> = vec![None; fields.len()];
            match (row, &class) {
                (
                    LiteralRow::Call {
                        callee,
                        args,
                        kwargs,
                    },
                    Some(class),
                ) if self.canonical(callee) == *class => {
                    for (i, cell) in args.iter().enumerate() {
                        // A field is named as a keyword names it: a field's alias, not its name.
                        if positions.len() <= i {
                            let bound = self.parameter_keyword(class, ArgSlot::Position(i));
                            positions.push(bound.and_then(|name| field(&name)));
                        }
                        if let Some(k) = positions[i] {
                            values[k] = value(cell);
                        }
                    }
                    for (name, cell) in kwargs {
                        if let Some(k) = field(name) {
                            values[k] = value(cell);
                        }
                    }
                }
                (LiteralRow::Items(cells) | LiteralRow::Entry(cells), None) => {
                    for (k, cell) in cells.iter().take(fields.len()).enumerate() {
                        values[k] = value(cell);
                    }
                }
                _ => {
                    out.push(None);
                    continue;
                }
            }
            out.push(Some(values.into_boxed_slice()));
        }
        // Python keeps the last item of a key in a dict display, so an item a later one of the
        // same key replaces is no row. A key heki cannot read, or an unpacked mapping (a dict's
        // unreadable row), may be any key: the items before it are not read either.
        let mut later: FxHashSet<RowValue> = FxHashSet::default();
        let mut any_later = false;
        for (i, row) in literal.iter().enumerate().rev() {
            let key = match row {
                LiteralRow::Entry(cells) => cells.first().and_then(value),
                LiteralRow::Unreadable => None,
                LiteralRow::Items(_) | LiteralRow::Call { .. } => continue,
            };
            if any_later || key.as_ref().is_some_and(|k| later.contains(k)) {
                out[i] = None;
            }
            match key {
                Some(key) => _ = later.insert(key),
                None => any_later = true,
            }
        }
        Some(out)
    }
}
