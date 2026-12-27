//! Whether an entry names code outside the project, which the analyzed files cannot say it
//! names none of, or is a misspelling of code of the project.

use super::modules::nearest_modules;
use super::{
    JUDGED_BY_FIRST_NAME, MIN_NEAREST_COMPARISONS, Missing, NearestBudget, PROJECT_MODULES_ONLY,
    ProjectNames, Shape, judge, last_part,
};
use crate::mut_rules::{FunctionMatcher, named_part, split_item};
use crate::{CheckContext, RuleConfigError, has_glob_syntax};
use heki_effect::ProjectIndex;
use heki_effect::imports::Named;
use heki_ir::walk::Answer;
use heki_kb::EffectiveEcosystemKb;
use rustc_hash::FxHashSet;

/// What `entry` names none of when it looks like code outside the project
/// ([`ProjectNames::names_outside`]) and is a misspelling: no analyzed file imports its first
/// name, it is no library the catalog knows, and an entry like it, with the name of a project
/// module there, names something.
pub(super) fn misspelled<'a>(
    cx: &CheckContext<'a>,
    names: &mut ProjectNames<'a>,
    shape: Shape,
    (section, context): (&'static str, &'static str),
    entry: &str,
) -> Result<Option<Missing>, RuleConfigError> {
    let first = first_name(entry);
    let known = names.is_known_outside(first)
        || cx.kb.is_opaque_to_layer3(first)
        || cx.kb.distributions_providing(entry).next().is_some();
    if !JUDGED_BY_FIRST_NAME.contains(&context) || first == entry || known {
        return Ok(None);
    }
    // The verdict has a bound of its own, so that it is the same wherever the entry stands: the
    // shared budget only says whether the names are told.
    let mut own = NearestBudget(MIN_NEAREST_COMPARISONS);
    std::mem::swap(&mut names.nearest_left, &mut own);
    let nearest = nearest_modules(names, entry, |names, like| {
        Ok(judge(cx, names, shape, (section, context), like)?.is_none())
    });
    std::mem::swap(&mut names.nearest_left, &mut own);
    Ok((!nearest.is_empty()).then(|| {
        let told = (names.nearest_left).offer(MIN_NEAREST_COMPARISONS - own.0, || nearest);
        Missing::new(shape.names_no().to_owned(), told)
    }))
}

/// The first names of the modules that the files of `index` import in any scope, besides the
/// `project` ones. The imports of a stub never run, and are declarations alone.
pub(super) fn imported<'a>(
    index: &'a ProjectIndex,
    project: &FxHashSet<&str>,
) -> FxHashSet<&'a str> {
    let sites = (index.files().values().filter_map(|f| f.imports())).flat_map(|i| &i.sites);
    let modules = sites.filter_map(|site| match &site.modules {
        Answer::Known(named) => Some(named.iter()),
        Answer::Open => None,
    });
    let declared = (index
        .files()
        .values()
        .flat_map(|f| f.decls.imports.values()))
    .filter_map(|name| name.split('.').next());
    (modules.flatten())
        .filter_map(|named| match named {
            Named::Module(module) => module.split('.').next(),
            Named::Under(head) => head.split_once('.').map(|(first, _)| first),
        })
        .chain(declared)
        .filter(|first| !project.contains(first))
        .collect()
}

/// The part of `entry` before its first dot or colon.
fn first_name(entry: &str) -> &str {
    entry.split(['.', ':']).next().unwrap_or(entry)
}

impl ProjectNames<'_> {
    /// Whether `entry` of the `call-owners` or `read-owners` targets or of the `invalidators`
    /// (`context`) names code outside the project: a symbol outside the project the analyzed files call or read, or any
    /// symbol of a module outside the project, which heki cannot list. An `<external>` entry, or
    /// one whose first name is a module of the standard library or a module the analyzed files
    /// import from outside the project (`sys._getframe`), is a rule about any use of that code,
    /// now or later. An entry whose first name is a module of the project names project code,
    /// also where the analyzed files leave out the module defining it. An entry of the other
    /// keys that may name code outside the project ([`JUDGED_BY_FIRST_NAME`]) names project
    /// code only then, or when it is a short name of a class or module of the project
    /// ([`Self::starts_like_project_code`]).
    pub(super) fn names_outside(
        &self,
        kb: &EffectiveEcosystemKb,
        context: &'static str,
        entry: &str,
    ) -> Result<bool, RuleConfigError> {
        let used = match context {
            "call-owners.targets" | "invalidation.invalidators" => &self.outside_calls,
            // The reads of an entry are judged for attributes of project classes only.
            "read-owners.targets" if split_item(entry).is_some() => return Ok(false),
            "read-owners.targets" => &self.outside_reads,
            "write-owners.targets" => &self.outside_writes,
            _ if JUDGED_BY_FIRST_NAME.contains(&context) => {
                let first = first_name(entry);
                return Ok(!self.project_modules.contains(first)
                    && !(self.starts_like_project_code(context, entry, first)));
            }
            _ if PROJECT_MODULES_ONLY.contains(&context) => {
                return Ok(has_glob_syntax(entry.split('.').next().unwrap_or(entry)));
            }
            _ => return Ok(false),
        };
        // A write target naming entries names them under the name holding them.
        let name = named_part(entry);
        let first = name.split('.').next().unwrap_or(name);
        if name.contains(':') || self.project_modules.contains(first) {
            return Ok(false);
        }
        // An invalidator names code outside the project by its full name, as MUT208 matches the
        // calls: `<external>`, and the other names of a class, are forms of the owner targets.
        let full_names = context == "invalidation.invalidators";
        let matcher = if full_names {
            FunctionMatcher::named(name, context)?
        } else {
            FunctionMatcher::outside_names(kb, name, context)?
        };
        let external = matcher.names_outside_only() && !full_names;
        let used_module = |text: &str| {
            let first = text.split('.').next().unwrap_or(text);
            heki_env::is_stdlib_module(first) || self.imported_outside.contains(first)
        };
        Ok(external
            || used.iter().any(|s| matcher.names_external(s))
            || name.contains('.') && matcher.wholes().any(|w| used_module(w.name().text())))
    }

    /// Whether an entry starting with `first` may well name code outside the project: a glob, a
    /// module of the standard library, or one the analyzed files import from outside it.
    fn is_known_outside(&self, first: &str) -> bool {
        has_glob_syntax(first)
            || heki_env::is_stdlib_module(first)
            || self.imported_outside.contains(first)
    }

    /// Whether a short entry of a key naming functions, methods, or attributes starts with a name
    /// of the project, which says it names project code as `pkg.store:Base.run` does: a class
    /// (`Base.run`, `Outer.Inner.run`) or a module below the top level (`store.Base.run`).
    /// An entry with a module part, a glob first name, or a first name of the standard library
    /// or of a module the analyzed files import from outside the project may name code outside
    /// it, and a name that exists nowhere in the project cannot be told from one.
    fn starts_like_project_code(&self, context: &str, entry: &str, first: &str) -> bool {
        !context.starts_with("import-boundaries.")
            && !entry.contains(':')
            && !self.is_known_outside(first)
            && (self.classes.ending_in(first).next().is_some()
                || self.modules.iter().any(|m| last_part(m) == first))
    }

    /// What a literal `read-owners` target naming code outside the project ([`Self::names_outside`])
    /// names none of when the analyzed files call what it names and never read it, judged only
    /// with `unmatched-contract-entries = "error"`: a call reads the name only where a library
    /// `__getattr__` serves it (`pytest.mark.skip`), so a target naming a function outside the
    /// project (`pytest.skip`) that the files only call can never match. A glob is a rule
    /// about any use, now or later.
    pub(super) fn only_called(
        &self,
        kb: &EffectiveEcosystemKb,
        context: &'static str,
        entry: &str,
    ) -> Result<Option<Missing>, RuleConfigError> {
        let name = named_part(entry);
        if context != "read-owners.targets" || !self.strict || has_glob_syntax(name) {
            return Ok(None);
        }
        let matcher = FunctionMatcher::outside_names(kb, name, context)?;
        let used = |names: &FxHashSet<&str>| names.iter().any(|s| matcher.names_external(s));
        if used(&self.outside_reads) || !used(&self.outside_calls) {
            return Ok(None);
        }
        let names_no = "read outside the project (only calls of it, and no library \
                        `__getattr__` heki knows serves it)";
        Ok(Some(Missing::new(names_no.to_owned(), Vec::new())))
    }
}
