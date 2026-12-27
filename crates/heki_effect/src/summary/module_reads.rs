//! What a function takes of the project's modules by value, as an import would
//! ([`AccessKind::ModuleRead`]): the modules it reaches, and the names it reads of them.

use super::Extractor;
use crate::environment::{AccessKind, ExternalAccess};
use crate::resolver::{Symbol, Val, plain_call};
use heki_ast::Span;
use heki_ir::InstKind;

impl Extractor<'_> {
    /// Record `inst` when it takes by value what an import would.
    pub(super) fn module_read(&mut self, inst: &InstKind, span: Span) {
        let reached = self.module_reached(inst, span);
        // `pkg._impl` holding that submodule is a read of the module alone.
        let named = (self.name_read(inst))
            .filter(|name| (reached.as_ref()).is_none_or(|m| *m != name.replacen(':', ".", 1)));
        for name in reached.into_iter().chain(named) {
            let kind = AccessKind::ModuleRead(self.timing_at(span));
            self.external.push(ExternalAccess::new(kind, name, span));
        }
    }

    /// The project module that `inst` reaches without importing it: an attribute (`pkg._impl`,
    /// `pkg.helpers.impl` holding it), a subscript, or a call giving the module (`getattr(pkg,
    /// "_impl")`), and an import of a name holding another module than the one it names (`from
    /// pkg.helpers import impl`). `sys.modules["m"]` reaches any module heki can name. A call
    /// importing a module by name is an import ([`Self::import_by_name`]), and a load of a name
    /// or a copy reaches nothing: the import or the read binding it does.
    fn module_reached(&self, inst: &InstKind, span: Span) -> Option<String> {
        let held = |v| self.val(v).map(Val::closed);
        let Some(Val::Ref(module)) = inst.dst().and_then(held) else {
            return None;
        };
        let project = self.cx.project;
        let of_project = || matches!(project.symbol(module), Symbol::Module);
        let reached = match inst {
            InstKind::SubscriptLoad { obj, .. } if matches!(held(*obj), Some(Val::Ref(h)) if h == "sys.modules") => {
                true
            }
            InstKind::Import { .. } => {
                self.cx
                    .import_target(span)
                    .is_some_and(|named| named != module)
                    && of_project()
            }
            InstKind::AttrLoad { .. } | InstKind::SubscriptLoad { .. } => of_project(),
            // A call that recorded an import site of its own (`Self::import_by_name`) is that
            // import, which its report already counts.
            InstKind::Call { .. } | InstKind::MethodCall { .. } => {
                self.imports.sites.last().map(|site| site.span) != Some(span) && of_project()
            }
            _ => false,
        };
        reached.then(|| module.clone())
    }

    /// The name of a project module (`module:name`) that `inst` reads through the module object,
    /// calling it or not (`m._f()`, `getattr(m, "_f")`, `vars(m)["_f"]`, `vars(m).get("_f")`),
    /// when a contract may forbid importing it.
    fn name_read(&self, inst: &InstKind) -> Option<String> {
        let by_name = plain_call(inst, &["builtins.getattr"], |v| self.val(v));
        let (holder, name) = match (by_name, inst) {
            (Some((_, _, args)), _) => (*args.first()?, self.key_of(None, *args.get(1)?)?),
            (_, InstKind::AttrLoad { obj, attr, .. }) => (*obj, attr.clone()),
            (
                _,
                InstKind::MethodCall {
                    recv, method, args, ..
                },
            ) => match self.dict_of.get(recv) {
                None => (*recv, method.clone()),
                Some(dict) if method == "get" => (dict.var?, self.key_of(None, *args.first()?)?),
                Some(_) => return None,
            },
            (
                _,
                InstKind::SubscriptLoad {
                    obj,
                    index,
                    key_const,
                    ..
                },
            ) => {
                let holder = self.dict_of.get(obj)?.var?;
                (holder, self.key_of(key_const.as_deref(), *index)?)
            }
            _ => return None,
        };
        let Some(Val::Ref(module)) = self.val(holder).map(Val::closed) else {
            return None;
        };
        (matches!(self.cx.project.symbol(module), Symbol::Module)
            && self.contracts?.may_forbid_name(module, &name))
        .then(|| format!("{module}:{name}"))
    }
}
