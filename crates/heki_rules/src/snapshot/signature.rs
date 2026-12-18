//! The parameters of a public function as the summary snapshot writes them, as Python text
//! (`(path, /, mode, *, strict=...)`), and the calls a change of them breaks (`IMP107`).

use heki_ir::ParamInfo;
use rustc_hash::{FxHashMap, FxHashSet};

/// How a call binds a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Before `/`, or named `__x` by the older convention: a position binds it.
    Positional,
    /// A position or its name binds it.
    Either,
    /// `*args`.
    VarPositional,
    /// After `*` or `*args`: only its name binds it.
    Keyword,
    /// `**kwargs`.
    VarKeyword,
}

/// One parameter of a [`Signature`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Param {
    pub name: String,
    pub kind: Kind,
    pub default: bool,
}

/// The parameters a call gives arguments to: the receiver of a method is left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Signature {
    pub params: Vec<Param>,
}

impl Signature {
    /// The signature of the parameters `params`, the first `skip` of them (the receiver) left out.
    /// With no `/`, the leading parameters named `__x` (not dunder) are positional-only, as the
    /// typing specification reads code written before Python 3.8.
    pub(crate) fn of(params: &[ParamInfo], skip: usize) -> Self {
        let rest = params.get(skip..).unwrap_or_default();
        let slash = rest.iter().any(|p| p.pos_only);
        let mut legacy = !slash;
        let params = (rest.iter())
            .map(|p| {
                let kind = if p.is_vararg {
                    Kind::VarPositional
                } else if p.is_kwarg {
                    Kind::VarKeyword
                } else if p.kw_only {
                    Kind::Keyword
                } else if p.pos_only {
                    Kind::Positional
                } else {
                    legacy &= p.name.starts_with("__") && !p.name.ends_with("__");
                    if legacy {
                        Kind::Positional
                    } else {
                        Kind::Either
                    }
                };
                Param {
                    name: p.name.clone(),
                    kind,
                    default: p.has_default,
                }
            })
            .collect();
        Self { params }
    }

    /// The Python text of the parameter list, defaults written `=...`.
    pub(crate) fn text(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut positional_open = false;
        let mut star = false;
        for p in &self.params {
            if positional_open && p.kind != Kind::Positional {
                parts.push("/".into());
                positional_open = false;
            }
            let default = if p.default { "=..." } else { "" };
            match p.kind {
                Kind::Positional => {
                    positional_open = true;
                    parts.push(format!("{}{default}", p.name));
                }
                Kind::Either => parts.push(format!("{}{default}", p.name)),
                Kind::VarPositional => {
                    star = true;
                    parts.push(format!("*{}", p.name));
                }
                Kind::Keyword => {
                    if !star {
                        star = true;
                        parts.push("*".into());
                    }
                    parts.push(format!("{}{default}", p.name));
                }
                Kind::VarKeyword => parts.push(format!("**{}", p.name)),
            }
        }
        if positional_open {
            parts.push("/".into());
        }
        format!("({})", parts.join(", "))
    }

    /// The signature [`Self::text`] wrote; `None` for other text.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let inner = text.strip_prefix('(')?.strip_suffix(')')?;
        let mut params: Vec<Param> = Vec::new();
        if inner.is_empty() {
            return Some(Self { params });
        }
        let mut keyword = false;
        for part in inner.split(", ") {
            match part {
                "/" => {
                    for p in params.iter_mut() {
                        p.kind = Kind::Positional;
                    }
                    continue;
                }
                "*" => {
                    keyword = true;
                    continue;
                }
                _ => {}
            }
            let (kind, name) = if let Some(name) = part.strip_prefix("**") {
                (Kind::VarKeyword, name)
            } else if let Some(name) = part.strip_prefix('*') {
                keyword = true;
                (Kind::VarPositional, name)
            } else if keyword {
                (Kind::Keyword, part)
            } else {
                (Kind::Either, part)
            };
            let (name, default) = match name.strip_suffix("=...") {
                Some(name) => (name, true),
                None => (name, false),
            };
            let word = !name.is_empty() && name.chars().all(|c| c == '_' || c.is_alphanumeric());
            word.then_some(())?;
            params.push(Param {
                name: name.to_owned(),
                kind,
                default,
            });
        }
        Some(Self { params })
    }
}

/// A change of a signature that makes a call the earlier one took fail or bind its arguments
/// to other parameters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Break {
    /// No parameter takes the name, and nothing takes other keywords.
    Removed(String),
    /// A parameter of another name took its position and the name is gone.
    Renamed(String, String),
    /// Only its name binds it now.
    KeywordOnly(String),
    /// Only a position binds it now.
    PositionalOnly(String),
    /// A call leaving it out raises `TypeError` now.
    LostDefault(String),
    /// A parameter every call has to give.
    NewRequired(String),
    /// A position binds it, another than before.
    Moved(String),
    /// Calls give at most this many arguments by position now, and gave more.
    FewerPositions(usize),
    /// `*args` or `**kwargs` is gone.
    NoVarPositional(String),
    NoVarKeyword(String),
}

impl Break {
    /// The change as the target of a report names it (`removed:path`).
    pub(crate) fn key(&self) -> String {
        match self {
            Break::Removed(p) => format!("removed:{p}"),
            Break::Renamed(p, q) => format!("renamed:{p}:{q}"),
            Break::KeywordOnly(p) => format!("keyword-only:{p}"),
            Break::PositionalOnly(p) => format!("positional-only:{p}"),
            Break::LostDefault(p) => format!("required:{p}"),
            Break::NewRequired(p) => format!("added:{p}"),
            Break::Moved(p) => format!("moved:{p}"),
            Break::FewerPositions(n) => format!("positions:{n}"),
            Break::NoVarPositional(p) => format!("removed:*{p}"),
            Break::NoVarKeyword(p) => format!("removed:**{p}"),
        }
    }

    /// The change as the message of a report says it.
    pub(crate) fn describe(&self) -> String {
        match self {
            Break::Removed(p) => format!("`{p}` was removed"),
            Break::Renamed(p, q) => format!("`{p}` was renamed `{q}`"),
            Break::KeywordOnly(p) => format!("`{p}` is keyword-only"),
            Break::PositionalOnly(p) => format!("`{p}` is positional-only"),
            Break::LostDefault(p) => format!("`{p}` lost its default"),
            Break::NewRequired(p) => format!("`{p}` is a new parameter without a default"),
            Break::Moved(p) => format!("`{p}` moved to another position"),
            Break::FewerPositions(n) => format!("it takes at most {n} positional arguments"),
            Break::NoVarPositional(p) => format!("`*{p}` was removed"),
            Break::NoVarKeyword(p) => format!("`**{p}` was removed"),
        }
    }
}

/// The changes from `old` to `new` that break a call `old` took (empty when every call still
/// binds as before). Adding a parameter with a default, or `*args` / `**kwargs`, breaks none.
pub(crate) fn breaks(old: &Signature, new: &Signature) -> Vec<Break> {
    let positional = |s: &Signature| -> Vec<Param> {
        (s.params.iter())
            .filter(|p| matches!(p.kind, Kind::Positional | Kind::Either))
            .cloned()
            .collect()
    };
    let var = |s: &Signature, kind: Kind| s.params.iter().find(|p| p.kind == kind).cloned();
    let (old_pos, new_pos) = (positional(old), positional(new));
    let new_args = var(new, Kind::VarPositional).is_some();
    let (old_kwargs, new_kwargs) = (var(old, Kind::VarKeyword), var(new, Kind::VarKeyword));
    let new_kwargs = new_kwargs.is_some();
    // The parameters a name binds, and the position of each positional one, looked up once.
    fn names(s: &Signature) -> FxHashMap<&str, &Param> {
        (s.params.iter())
            .filter(|p| !matches!(p.kind, Kind::VarPositional | Kind::VarKeyword))
            .map(|p| (p.name.as_str(), p))
            .collect()
    }
    let positions = |ps: &[Param]| -> FxHashMap<String, usize> {
        (ps.iter().enumerate().rev())
            .map(|(i, p)| (p.name.clone(), i))
            .collect()
    };
    let (old_named, new_named) = (names(old), names(new));
    let (old_at, new_at) = (positions(&old_pos), positions(&new_pos));
    let mut out = Vec::new();
    let mut renamed_to: FxHashSet<String> = FxHashSet::default();
    for (i, p) in old.params.iter().enumerate() {
        let now = match p.kind {
            Kind::VarPositional if !new_args => {
                out.push(Break::NoVarPositional(p.name.clone()));
                continue;
            }
            Kind::VarKeyword if !new_kwargs => {
                out.push(Break::NoVarKeyword(p.name.clone()));
                continue;
            }
            Kind::VarPositional | Kind::VarKeyword => continue,
            // The name of a positional-only parameter is no business of a call.
            Kind::Positional => {
                let i = old_at.get(&p.name).copied().unwrap_or(i);
                if let Some(q) = new_pos.get(i).filter(|q| p.default && !q.default) {
                    out.push(Break::LostDefault(q.name.clone()));
                }
                continue;
            }
            Kind::Either | Kind::Keyword => new_named.get(p.name.as_str()).copied(),
        };
        let Some(q) = now else {
            if new_kwargs {
                continue;
            }
            let i = old_at.get(&p.name).copied();
            let taker = i
                .and_then(|i| new_pos.get(i))
                .filter(|q| q.kind == Kind::Either && !old_named.contains_key(q.name.as_str()));
            match taker {
                Some(q) => {
                    renamed_to.insert(q.name.clone());
                    out.push(Break::Renamed(p.name.clone(), q.name.clone()));
                }
                None => out.push(Break::Removed(p.name.clone())),
            }
            continue;
        };
        if p.default && !q.default {
            out.push(Break::LostDefault(p.name.clone()));
        }
        match (p.kind, q.kind) {
            (Kind::Either, Kind::Keyword) => out.push(Break::KeywordOnly(p.name.clone())),
            (Kind::Either | Kind::Keyword, Kind::Positional) => {
                out.push(Break::PositionalOnly(p.name.clone()))
            }
            (Kind::Either, Kind::Either) => {
                if old_at.get(&p.name) != new_at.get(&p.name) {
                    out.push(Break::Moved(p.name.clone()));
                }
            }
            _ => {}
        }
    }
    // A call giving every position the earlier parameters had fails now, unless a report of a
    // positional parameter removed, renamed, or made keyword-only says so already: a lost
    // position of a positional-only one, or of one `**kwargs` now takes by name, is reported
    // here.
    let gone_reported = out.iter().any(|b| match b {
        Break::Removed(p) | Break::Renamed(p, _) | Break::KeywordOnly(p) => old_at.contains_key(p),
        _ => false,
    });
    if !new_args && new_pos.len() < old_pos.len() && !gone_reported {
        out.push(Break::FewerPositions(new_pos.len()));
    }
    for q in &new.params {
        if q.default || matches!(q.kind, Kind::VarPositional | Kind::VarKeyword) {
            continue;
        }
        // The earlier parameter at the position of a positional one.
        let before = (new_at.get(&q.name)).and_then(|&j| old_pos.get(j));
        let known = match q.kind {
            // A positional-only parameter takes the argument of the same position: the
            // earlier signature gave every call one there unless its parameter had a default,
            // whose loss is reported above.
            Kind::Positional => before.is_some(),
            // So does one a position or its name binds, at the position of a positional-only
            // parameter, whose name no call gave: none could where no `**kwargs` took it. A
            // lost default there is reported above.
            _ => {
                old_named.contains_key(q.name.as_str())
                    || renamed_to.contains(&q.name)
                    || (q.kind == Kind::Either
                        && old_kwargs.is_none()
                        && before.is_some_and(|o| o.kind == Kind::Positional))
            }
        };
        if !known {
            out.push(Break::NewRequired(q.name.clone()));
        }
    }
    out.sort();
    out.dedup();
    out
}
