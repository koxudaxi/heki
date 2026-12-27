//! The paths a module makes from the path of its own file.

use super::{Functions, HintText, LoadHint, LoadKind, is_absolute, text_of};
use heki_ast::raw_ast::visitor::{self, Visitor};
use heki_ast::raw_ast::{Expr, ExprAttribute, ExprCall, ExprName, Operator, Stmt};
use heki_ast::{ParsedModule, Ranged, TextRange, TextSize};
use rustc_hash::FxHashMap;
use std::slice::from_ref;

/// The most steps read of one expression, so that a long chain which makes no path costs little.
const MOST_STEPS: usize = 32;

/// The longest path a name holds, so that many names for longer and longer ones cost little.
const LONGEST: usize = 1024;

/// How often the module is gone over for names that are read above their assignment.
const MOST_PASSES: usize = 4;

/// The global with the path of the module's own file.
pub(super) const OWN_FILE: &str = "__file__";

/// The hints of [`LoadKind::PathFromFile`]. Whatever becomes of [`OWN_FILE`] is told: where it is
/// not followed, as [`FromFile::unknown`].
pub(super) fn hints<'m>(functions: Functions<'m>, module: &'m ParsedModule) -> Vec<LoadHint> {
    let mut finder = Finder {
        functions,
        named: FxHashMap::default(),
        changed: None,
        bound: None,
        cut: TextSize::default(),
        found: Vec::new(),
    };
    for _ in 0..MOST_PASSES {
        finder.changed = None;
        finder.cut = TextSize::default();
        finder.found.clear();
        finder.visit_body(module.suite());
        if finder.changed.is_none() {
            break;
        }
    }
    if let Some(binding) = finder.changed {
        finder.tell(binding, FromFile::unknown());
    }
    // Other modules may read them.
    for named in std::mem::take(&mut finder.named).into_values() {
        if !(named.is_read || named.path.is_told) {
            finder.tell(named.bound_at, named.path);
        }
    }
    finder.found
}

/// A path from the folder of the module's file, with `..` in front only.
#[derive(Clone, PartialEq)]
struct FromFile {
    /// [`OWN_FILE`] for the file itself, or if `open`, for its name or what it holds.
    text: String,
    /// More follows the text. When that is empty, nothing is known of the path.
    open: bool,
    /// Whether `parent` and `dirname` give the folder above. They take a `..` for a name, and
    /// `dirname` the nothing behind a last slash: `(HERE / "..").parent` is `HERE`.
    has_parent: bool,
    /// Whether a name was bound to it that is listed there.
    is_told: bool,
}

impl FromFile {
    fn closed(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            open: false,
            has_parent: true,
            is_told: false,
        }
    }

    fn unknown() -> Self {
        Self {
            open: true,
            ..Self::closed("")
        }
    }

    /// Whether it is the file itself, its folder, or one above: what reads a name for it tells
    /// which path in the folder is meant.
    fn is_around(&self) -> bool {
        !self.open && (self.text.split('/')).all(|part| ["", "..", OWN_FILE].contains(&part))
    }

    fn push(&mut self, part: &str) {
        if !self.text.is_empty() {
            self.text.push('/');
        }
        self.text.push_str(part);
    }

    fn climb(&mut self) {
        let last = self.text.rfind('/').map_or(0, |at| at + 1);
        match &self.text[last..] {
            "" | ".." => self.push(".."),
            _ => self.text.truncate(last.saturating_sub(1)),
        }
    }

    fn up(mut self) -> Self {
        if self.open || !self.has_parent {
            return Self::unknown();
        }
        self.is_told = false;
        self.climb();
        self
    }

    /// The path with any text behind it: `str(HERE / "a") + ".json"`.
    fn and_more(self) -> Self {
        if self.text == OWN_FILE && !self.open {
            return Self::unknown();
        }
        Self {
            open: true,
            is_told: false,
            ..self
        }
    }

    /// The name of the module's own file, or what it holds: neither names another file.
    fn of_itself(self) -> Option<Self> {
        (self.text == OWN_FILE).then_some(Self { open: true, ..self })
    }

    /// `None` for an absolute part, which takes the place of all before it.
    fn join(mut self, part: HintText) -> Option<Self> {
        let (HintText::Literal(text) | HintText::Prefix(text)) = &part;
        if is_absolute(text) {
            return None;
        }
        let goes_on = matches!(part, HintText::Prefix(_));
        if self.open && text.contains("..") || goes_on && text.ends_with("..") {
            return Some(Self::unknown());
        }
        self.is_told = false;
        self.has_parent &= (text.split('/')).all(|part| !["", ".", ".."].contains(&part));
        if !self.open {
            for part in text.split('/') {
                match part {
                    "" | "." => {}
                    ".." => self.climb(),
                    part => self.push(part),
                }
            }
            if goes_on && (text.is_empty() || text.ends_with('/')) {
                self.push("");
            }
            self.open = goes_on;
        }
        Some(self)
    }
}

/// What a name or an attribute is bound to.
struct Named {
    /// [`FromFile::unknown`] for several paths.
    path: FromFile,
    bound_at: TextRange,
    is_read: bool,
}

struct Finder<'m> {
    functions: Functions<'m>,
    /// The names bound to paths made from [`OWN_FILE`].
    named: FxHashMap<&'m str, Named>,
    /// The last value that changed one of them in this pass.
    changed: Option<TextRange>,
    /// The value the statement binds to names.
    bound: Option<TextRange>,
    /// Where the expressions end that have too many steps. What starts before is part of one.
    cut: TextSize,
    found: Vec<LoadHint>,
}

impl<'m> Finder<'m> {
    /// The path that `expr` makes in at most `steps` steps, or that its name is bound to.
    /// `joined` gets the other expressions in it.
    fn path(
        &mut self,
        expr: &'m Expr,
        steps: usize,
        joined: &mut Vec<&'m Expr>,
    ) -> Option<FromFile> {
        let Some(steps) = steps.checked_sub(1) else {
            self.cut = self.cut.max(expr.end());
            return None;
        };
        let known = joined.len();
        if let Some(path) = self.made(expr, steps, joined) {
            return Some(path);
        }
        joined.truncate(known);
        let of = expr.as_attribute_expr().map(|attribute| &*attribute.value);
        // `os.path`, where a name `path` is bound too.
        if (of.and_then(name_of)).is_some_and(|name| self.functions.0.contains_key(name)) {
            return None;
        }
        let named = self.named.get_mut(name_of(expr)?)?;
        named.is_read = true;
        joined.extend(of);
        Some(named.path.clone())
    }

    fn made(
        &mut self,
        expr: &'m Expr,
        steps: usize,
        joined: &mut Vec<&'m Expr>,
    ) -> Option<FromFile> {
        match expr {
            Expr::Name(name) => (name.id.as_str() == OWN_FILE).then(|| FromFile::closed(OWN_FILE)),
            Expr::Attribute(of) => {
                let path = self.path(&of.value, steps, joined)?;
                match of.attr.as_str() {
                    "parent" => Some(path.up()),
                    "parents" => Some(FromFile::unknown()),
                    "name" | "stem" => path.of_itself(),
                    _ => None,
                }
            }
            Expr::Subscript(folder) => {
                let parents = (folder.value.as_attribute_expr()).filter(|of| &of.attr == "parents");
                let path = self.path(&parents?.value, steps, joined)?;
                let index = folder.slice.as_number_literal_expr();
                let index = index.and_then(|index| index.value.as_int()?.as_u8());
                let folder = index.map(|index| (0..=index).fold(path, |path, _| path.up()));
                Some(folder.unwrap_or_else(FromFile::unknown))
            }
            Expr::BinOp(join) if join.op == Operator::Div => {
                joined.push(&join.right);
                (self.path(&join.left, steps, joined)?).join(text_of(&join.right))
            }
            Expr::BinOp(add) if add.op == Operator::Add => {
                joined.push(&add.right);
                Some(self.path(&add.left, steps, joined)?.and_more())
            }
            Expr::FString(text) => {
                let mut fields = text.value.elements().map(|part| part.as_interpolation());
                let first = fields.next()??;
                joined.extend(fields.flatten().map(|field| &*field.expression));
                Some(self.path(&first.expression, steps, joined)?.and_more())
            }
            Expr::Call(call) => self.called(call, steps, joined),
            _ => None,
        }
    }

    fn called(
        &mut self,
        call: &'m ExprCall,
        steps: usize,
        joined: &mut Vec<&'m Expr>,
    ) -> Option<FromFile> {
        let keywords = call.arguments.keywords.iter().map(|keyword| &keyword.value);
        let mut passed = call.arguments.args.iter().chain(keywords);
        let functions = self.functions.called(&call.func);
        let (function, path) = match functions.first() {
            Some((function, _)) => (*function, passed.next()?),
            None => {
                let method = call.func.as_attribute_expr()?;
                (method.attr.as_str(), &*method.value)
            }
        };
        let mut path = self.path(path, steps, joined)?;
        joined.extend(passed.clone());
        let mut parts = passed.map(text_of);
        match function {
            // One name for several functions.
            _ if functions.len() > 1 => Some(FromFile::unknown()),
            "builtins.str" | "absolute" => Some(path),
            "os.path.abspath" | "os.path.normpath" | "os.path.realpath" | "resolve" => {
                path.has_parent = true;
                Some(path)
            }
            "os.path.dirname" => Some(path.up()),
            "os.path.join" | "pathlib.Path" | "joinpath" => parts.try_fold(path, FromFile::join),
            "with_name" => parts.try_fold(path.up(), FromFile::join),
            "with_stem" | "with_suffix" => Some(FromFile::unknown()),
            "builtins.open" | "os.path.basename" | "open" | "read_bytes" | "read_text" => {
                path.of_itself()
            }
            _ => None,
        }
    }

    /// Lists the path `expr` makes, if it makes one.
    fn list(&mut self, expr: &'m Expr) -> bool {
        let mut joined = Vec::new();
        let Some(path) = self.path(expr, MOST_STEPS, &mut joined) else {
            return false;
        };
        let is_bound = self.bound == Some(expr.range());
        if !(path.is_told || is_bound && path.is_around()) {
            let is_whole = expr.start() >= self.cut;
            self.tell(
                expr.range(),
                if is_whole { path } else { FromFile::unknown() },
            );
        }
        joined.into_iter().for_each(|part| self.visit_expr(part));
        true
    }

    fn tell(&mut self, place: TextRange, path: FromFile) {
        let text = match path {
            FromFile { text, open, .. } if text == OWN_FILE && open => return,
            FromFile { text, .. } if text.starts_with(OWN_FILE) => HintText::Prefix(String::new()),
            FromFile { text, open, .. } if open => HintText::Prefix(text),
            FromFile { text, .. } => HintText::Literal(text),
        };
        self.found.push(LoadHint {
            kind: LoadKind::PathFromFile,
            span: place.into(),
            text,
            anchor: None,
        });
    }

    fn bind(&mut self, name: &'m str, mut path: FromFile, bound_at: TextRange) {
        path.is_told |= !path.is_around();
        let named = self.named.get(name);
        let other = named.map_or(&path, |named| &named.path);
        if *other != path || path.text.len() > LONGEST {
            let is_told = path.is_told && other.is_told;
            path = FromFile {
                is_told,
                ..FromFile::unknown()
            };
        }
        if named.is_none_or(|named| named.path != path) {
            self.changed = Some(bound_at);
            let is_read = named.is_some_and(|named| named.is_read);
            self.named.insert(
                name,
                Named {
                    path,
                    bound_at,
                    is_read,
                },
            );
        }
    }
}

/// The name that `expr` binds or reads. An attribute counts as the name whatever it is of: `HERE`
/// for `self.HERE`.
pub(super) fn name_of(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Name(name) => Some(&name.id),
        Expr::Attribute(attribute) => Some(&attribute.attr),
        _ => None,
    }
}

impl<'m> Visitor<'m> for Finder<'m> {
    fn visit_stmt(&mut self, stmt: &'m Stmt) {
        self.bound = None;
        let (targets, value) = match stmt {
            Stmt::Assign(assign) => (&*assign.targets, Some(&*assign.value)),
            Stmt::AnnAssign(assign) => (from_ref(&*assign.target), assign.value.as_deref()),
            Stmt::AugAssign(assign) => {
                let name = name_of(&assign.target);
                if let Some(name) = name.filter(|name| self.named.contains_key(name)) {
                    self.bind(name, FromFile::unknown(), assign.range());
                    self.tell(assign.range(), FromFile::unknown());
                }
                (&[][..], None)
            }
            _ => (&[][..], None),
        };
        let path = value.and_then(|value| self.path(value, MOST_STEPS, &mut Vec::new()));
        if let (Some(value), Some(path)) = (value, path) {
            let names: Vec<&str> = targets.iter().filter_map(name_of).collect();
            self.bound = (names.len() == targets.len()).then_some(value.range());
            for name in names {
                self.bind(name, path.clone(), value.range());
            }
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'m Expr) {
        let is_read = match expr {
            Expr::Name(ExprName { ctx, .. }) | Expr::Attribute(ExprAttribute { ctx, .. }) => {
                ctx.is_load()
            }
            _ => true,
        };
        // On its own, so that a long chain of operators takes little stack.
        if !(is_read && self.list(expr)) {
            visitor::walk_expr(self, expr);
        }
    }
}
