//! The text form of an [`InspectReport`]: at most one line per fact, a chain longer than four
//! hops shown by its first two and last two hops. Every place is the file relative to the
//! project root, as the header gives the function's, and the line.

use super::{
    EffectInfo, HandleInfo, Hop, InspectReport, Location, ParamChangeInfo, StartInfo, TimeoutInfo,
    WaitInfo,
};
use heki_diagnostics::{Cell, Stylesheet};
use std::fmt::Write;

/// A name without its module: the part after the module prefix, or the last two components.
fn short(fqn: &str, module: &str) -> String {
    match fqn.strip_prefix(module).and_then(|q| q.strip_prefix('.')) {
        Some(q) => q.to_owned(),
        None => {
            let parts: Vec<&str> = fqn.rsplitn(3, '.').collect();
            parts
                .iter()
                .take(2)
                .rev()
                .copied()
                .collect::<Vec<_>>()
                .join(".")
        }
    }
}

/// A called name as the text form shows it: its last two dotted components
/// (`Class.method`, `module.function`, `os.scandir`).
fn callee_text(name: &str) -> String {
    let parts: Vec<&str> = name.rsplitn(3, '.').collect();
    parts
        .iter()
        .take(2)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join(".")
}

/// `path:line`, padded to `width` characters.
fn place(s: &Stylesheet, path: &str, line: u32, width: usize) -> String {
    let pad = width.saturating_sub(path.chars().count() + 1 + line.to_string().len());
    format!("{}{}", s.path_line(path, line), " ".repeat(pad))
}

fn hop_text(s: &Stylesheet, h: &Hop) -> String {
    let candidates = if h.candidates > 1 {
        format!(
            "  {}",
            s.dim(format_args!("(1 of {} candidates)", h.candidates))
        )
    } else {
        String::new()
    };
    let place = place(s, &h.path, h.line, 19);
    format!("{place} {}{candidates}", callee_text(&h.calls))
}

/// The effects, each with the name of its line: a blocking effect and what it does (`net`) take
/// one line, `net (blocking)`, when they are the same calls.
fn with_categories(effects: &[EffectInfo]) -> impl Iterator<Item = (&EffectInfo, String)> {
    let same = |a: &EffectInfo, b: &EffectInfo| {
        a.effect.strip_prefix("blocking_") == Some(b.effect)
            && (a.runs, &a.guards, &a.once_per) == (b.runs, &b.guards, &b.once_per)
            && (&a.chain, &a.via_subclasses) == (&b.chain, &b.via_subclasses)
    };
    (effects.iter())
        .filter(move |e| !effects.iter().any(|blocking| same(blocking, e)))
        .map(move |e| match effects.iter().find(|does| same(e, does)) {
            Some(does) => (e, format!("{} (blocking)", does.effect)),
            None => (e, e.effect.to_owned()),
        })
}

/// One line per hop, the middle of a long chain folded.
fn chain_lines(s: &Stylesheet, out: &mut String, indent: &str, chain: &[Hop]) {
    if chain.len() <= 4 {
        for h in chain {
            let _ = writeln!(out, "{indent}{}", hop_text(s, h));
        }
        return;
    }
    for h in &chain[..2] {
        let _ = writeln!(out, "{indent}{}", hop_text(s, h));
    }
    let _ = writeln!(
        out,
        "{indent}{}",
        s.dim(format_args!(
            "... {} more (--output-format json lists every hop)",
            chain.len() - 4
        ))
    );
    for h in &chain[chain.len() - 2..] {
        let _ = writeln!(out, "{indent}{}", hop_text(s, h));
    }
}

/// A chain on one line: `file:line callee -> ... -> file:line` of the change.
fn inline_chain(s: &Stylesheet, chain: &[Hop], at: Option<&Location>) -> String {
    let mut parts: Vec<String> = chain
        .iter()
        .map(|h| format!("{} {}", s.path_line(&h.path, h.line), callee_text(&h.calls)))
        .collect();
    if parts.len() > 3 {
        let last = parts.split_off(parts.len() - 1);
        parts.truncate(1);
        parts.push("...".to_owned());
        parts.extend(last);
    }
    if let Some(at) = at {
        parts.push(s.path_line(&at.path, at.line).to_string());
    }
    parts.join(" -> ")
}

/// One start on one line: the party, when it runs and how far down, what the call hands it,
/// and what the function making the call does with the object ending it.
fn start_text(s: &Stylesheet, t: &StartInfo, module: &str) -> String {
    let how = if t.direct {
        "directly".to_owned()
    } else {
        format!("{} calls down", t.chain.len())
    };
    let mut parts = vec![format!("{} ({}), {how}", t.party, t.runs)];
    let given = [
        ("argv", &t.argv),
        ("env", &t.env),
        ("cwd", &t.cwd),
        ("target", &t.target),
    ];
    for (label, value) in given {
        parts.extend(value.iter().map(|v| format!("{label} {}", v.text)));
    }
    if t.waits {
        parts.push("waits for it".to_owned());
    }
    parts.extend(t.handle.iter().map(|h| handle_text(s, t, h, module)));
    parts.join(", ")
}

/// A wait on one line: the call, how far down, and where its timeout comes from in plain words.
fn wait_text(s: &Stylesheet, w: &WaitInfo) -> String {
    let how = if w.direct {
        "directly".to_owned()
    } else {
        format!("{} calls down", w.chain.len())
    };
    format!("{} ({}), {how}, {}", w.call, w.runs, timeout_text(s, w))
}

/// Where the timeout of `w` comes from: the value and the call deciding it, unless that is the
/// function's own parameter.
fn timeout_text(s: &Stylesheet, w: &WaitInfo) -> String {
    let t: &TimeoutInfo = &w.timeout;
    let at = s.path_line(&t.path, t.line);
    let value = t.text.as_deref().map(|v| format!("`{v}`"));
    let names = |params: &[String]| {
        let names: Vec<String> = params.iter().map(|p| format!("`{p}`")).collect();
        names.join(" and ")
    };
    let value = value.unwrap_or_default();
    match t.source {
        "absent" if t.default => format!("no timeout (left out at {at}, default {value})"),
        "absent" if t.text.is_some() => format!("no timeout ({value} at {at})"),
        "absent" => "no timeout".to_owned(),
        "constant" if t.default => {
            format!("timeout {value}, the default of a parameter left out at {at}")
        }
        "constant" => format!("timeout {value} at {at}, a constant"),
        "parameter" => format!("timeout is parameter {} as given", names(&t.params)),
        "derived" => format!(
            "timeout computed from parameter {}: {value} at {at}",
            names(&t.params)
        ),
        "deadline" => {
            let deadline = (t.deadline.as_deref())
                .map_or("a deadline".to_owned(), |d| format!("the deadline `{d}`"));
            format!("timeout left to {deadline}: {value} at {at}")
        }
        _ if t.text.is_some() => format!("timeout {value} at {at}, not followed further"),
        _ => format!("timeout passed at {at}, not followed further"),
    }
}

/// What the function making the call does with the object ending the party: the calls ending
/// it, how it returns it, where it keeps it, or none of these. A start through callees names
/// that function.
fn handle_text(s: &Stylesheet, t: &StartInfo, h: &HandleInfo, module: &str) -> String {
    let mut uses: Vec<String> = (h.ended_by.iter())
        .map(|e| format!("ended by {} at {}", e.by, s.path_line(&e.path, e.line)))
        .collect();
    uses.extend(h.returned_as.iter().map(|r| format!("returned as {r}")));
    uses.extend(h.kept_in.iter().map(|k| format!("kept in {k}")));
    if uses.is_empty() {
        uses.push("not ended".to_owned());
    }
    let uses = uses.join(", ");
    if t.direct {
        uses
    } else {
        format!("{uses} in {}", short(&h.function, module))
    }
}

/// A part of the text form below the function's header: a title and a value on one line, the
/// lines under it, or both.
struct Section {
    title: &'static str,
    value: Option<String>,
    lines: String,
}

impl Section {
    fn new(title: &'static str, value: impl Into<Option<String>>, lines: String) -> Self {
        Self {
            title,
            value: value.into(),
            lines,
        }
    }
}

/// `sections` after the header, each after a blank line, the title in bold. Sections of one line
/// in a row form one block, their values aligned.
fn sections_text(s: &Stylesheet, out: &mut String, sections: Vec<Section>) {
    let mut block: Vec<Section> = Vec::new();
    let flush = |out: &mut String, block: &mut Vec<Section>| {
        if block.is_empty() {
            return;
        }
        out.push('\n');
        let width = block.iter().map(|b| b.title.len()).max().unwrap_or(0);
        for b in block.drain(..) {
            let pad = " ".repeat(width - b.title.len());
            let value = b.value.unwrap_or_default();
            let _ = writeln!(out, "{}{pad}  {value}", s.heading(b.title));
        }
    };
    for section in sections {
        if section.lines.is_empty() {
            block.push(section);
            continue;
        }
        flush(out, &mut block);
        out.push('\n');
        match &section.value {
            Some(value) => writeln!(out, "{}  {value}", s.heading(section.title)),
            None => writeln!(out, "{}", s.heading(section.title)),
        }
        .unwrap_or_default();
        out.push_str(&section.lines);
    }
    flush(out, &mut block);
}

/// The text form of `r`: a header (the function, where it is, its verdict and what the verdict
/// assumes), then one section per fact, in `styles`.
pub fn render_text(r: &InspectReport, styles: &Stylesheet) -> String {
    let s = styles;
    let mut out = String::new();
    let f = &r.function;
    let _ = writeln!(
        out,
        "{}  {}",
        s.heading(&f.qualname),
        s.dim(format_args!("({})", f.module))
    );
    let decorators: String = f.decorators.iter().map(|d| format!("  @{d}")).collect();
    let _ = writeln!(
        out,
        "  {}-{}  {}{decorators}",
        s.path_line(&f.path, f.line),
        f.end_line,
        f.kind
    );
    let reasons = r.purity.because.join(", ");
    let _ = if reasons.is_empty() {
        writeln!(out, "  {}", r.purity.verdict)
    } else {
        writeln!(out, "  {}: {reasons}", r.purity.verdict)
    };
    evidence_text(s, &mut out, r);
    unknown_reach_text(s, &mut out, r);
    let _ = writeln!(
        out,
        "  {}",
        s.dim(format_args!("assumes: {}", r.purity.assumes.join("; ")))
    );
    let mut sections = Vec::new();
    let mut effects = String::new();
    for (e, name) in with_categories(&r.effects) {
        let how = if e.direct {
            "directly".to_owned()
        } else {
            format!("{} calls down", e.chain.len())
        };
        let _ = writeln!(effects, "  {name} ({}), {how}, {}", e.runs, guards_text(e));
        chain_lines(s, &mut effects, "    ", &e.chain);
        for sub in &e.via_subclasses {
            let _ = write!(
                effects,
                "    through subclass {} of `{}`",
                sub.class, sub.param
            );
            for also in &sub.also {
                let _ = write!(effects, " and subclass {} of `{}`", also.class, also.param);
            }
            let _ = writeln!(effects, ":");
            chain_lines(s, &mut effects, "      ", &sub.chain);
        }
    }
    let none = |lines: &String| lines.is_empty().then(|| "none".to_owned());
    sections.push(Section::new("effects", none(&effects), effects));
    // Most functions start nothing: the section is left out then.
    let mut starts = String::new();
    for t in &r.starts {
        let _ = writeln!(starts, "  {}", start_text(s, t, &f.module));
        chain_lines(s, &mut starts, "    ", &t.chain);
    }
    if !starts.is_empty() {
        sections.push(Section::new("starts", None::<String>, starts));
    }
    // Most functions wait on nothing that takes a timeout: the section is left out then.
    let mut waits = String::new();
    for w in &r.waits {
        let _ = writeln!(waits, "  {}", wait_text(s, w));
        chain_lines(s, &mut waits, "    ", &w.chain);
    }
    if !waits.is_empty() {
        sections.push(Section::new("waits", None::<String>, waits));
    }
    let changes = changes_text(s, r);
    sections.push(Section::new("changes", none(&changes), changes));
    let stored = if r.retains.stored.is_empty() {
        "stores no parameter".to_owned()
    } else {
        format!("stores {}", r.retains.stored.join(", "))
    };
    let kept = match &r.retains.kept {
        Some(k) if k.is_empty() => "keeps none".to_owned(),
        Some(k) => format!("keeps {}", k.join(", ")),
        None => "what it keeps is not computed (needs an ownership contract)".to_owned(),
    };
    sections.push(Section::new(
        "retains",
        format!("{stored}; {kept}"),
        String::new(),
    ));
    let reads = &r.only_reads;
    if !reads.containers.is_empty() {
        let others: Vec<&str> = (reads.containers.iter())
            .filter(|p| !reads.params.contains(p))
            .map(String::as_str)
            .collect();
        let only = match (reads.params.is_empty(), others.is_empty()) {
            (true, _) => format!("none of {}", others.join(", ")),
            (false, true) => reads.params.join(", "),
            (false, false) => format!("{} (not {})", reads.params.join(", "), others.join(", ")),
        };
        sections.push(Section::new("only reads", only, String::new()));
    }
    let mut registered = String::new();
    for c in &r.registered {
        let cond = &c.condition;
        let others = if cond.others_open {
            ", other names not followed"
        } else {
            ""
        };
        let at = &c.registration;
        let _ = writeln!(
            registered,
            "  {} as {} by {} ({}), when {} == {:?}{others}",
            c.param,
            c.class,
            at.function,
            s.path_line(&at.path, at.line),
            cond.selector,
            cond.equals,
        );
        for p in &c.changes {
            for (name, how) in param_change_lines(s, p, |_| false) {
                let _ = writeln!(registered, "    then changes {name}: {how}");
            }
        }
    }
    if !registered.is_empty() {
        sections.push(Section::new("registered", None, registered));
    }
    sections.extend(raises_section(s, &r.raises));
    sections.extend(imports_section(s, &r.imports));
    let mut slots = String::new();
    for slot in &r.slots {
        let classes = slot.classes.as_ref().map_or_else(
            || "values heki gives no class".to_owned(),
            |classes| {
                (classes.iter())
                    .map(|c| format!("{} ({})", c.class, c.sites.join(", ")))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        );
        let _ = writeln!(slots, "  {} {}: {classes}", slot.attr, slot.part);
    }
    if !slots.is_empty() {
        sections.push(Section::new("slots", None, slots));
    }
    let mut patches = String::new();
    for p in &r.patches {
        let name = p.call.rsplit('.').next().unwrap_or(&p.call);
        let args = [p.target.clone(), p.key.as_ref().map(|k| format!("{k:?}"))];
        let mut args: Vec<String> = args.into_iter().flatten().collect();
        if p.raising_false {
            args.push("raising=False".to_owned());
        }
        let undo = match (p.undo, p.raising_false) {
            ("if-present", true) => "only if present",
            ("if-present" | "old-value", _) => "old value",
            ("whole", _) => "the whole container",
            _ => "every call on its object",
        };
        let _ = writeln!(
            patches,
            "  {}  {name}({})  undo: {undo}",
            s.path_line(&p.at.path, p.at.line),
            args.join(", ")
        );
    }
    if !patches.is_empty() {
        sections.push(Section::new("patches", None, patches));
    }
    let ret = &r.returns;
    let origins = match &ret.origins {
        None => "a constant or a value of unknown origin".to_owned(),
        Some(o) => {
            let mut what = Vec::new();
            if o.new {
                what.push("a new object".to_owned());
            }
            if o.held {
                what.push("state that outlives the call".to_owned());
            }
            what.extend(o.params.iter().map(|p| format!("`{p}`")));
            what.extend(o.elements_of.iter().map(|p| format!("an element of `{p}`")));
            what.join(" or ")
        }
    };
    let mut returns = String::new();
    if let Some(shared) = &ret.shared_with {
        let _ = writeln!(
            returns,
            "  shared with read-only producer {}",
            shared.producer
        );
    }
    if !ret.iterated_effects.is_empty() {
        let _ = writeln!(
            returns,
            "  iterating it runs: {}",
            ret.iterated_effects.join(", ")
        );
    }
    sections.push(Section::new(
        "returns",
        format!("{}: {origins}", ret.kind),
        returns,
    ));
    let callees = callees_text(s, r);
    let count = (!callees.is_empty()).then(|| r.callees.len().to_string());
    sections.push(Section::new(
        "callees",
        count.or_else(|| none(&callees)),
        callees,
    ));
    let c = &r.callers;
    let mut callers = String::new();
    for e in &c.entries {
        let mut notes = Vec::new();
        if e.in_loop {
            notes.push("in a loop".to_owned());
        }
        if e.awaited {
            notes.push("awaited".to_owned());
        }
        if e.roles != ["call"] {
            notes.push(e.roles.join(", "));
        }
        if let Some(fixture) = &e.fixture {
            let how = match fixture.by {
                "autouse" => "autouse fixture",
                "usefixtures" => "usefixtures",
                _ => "fixture",
            };
            notes.push(format!("{how} {}", fixture.name));
        }
        if e.candidates > 1 {
            notes.push(format!("1 of {} candidates", e.candidates));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        let _ = writeln!(
            callers,
            "  {}{}  {}{notes}",
            "  ".repeat(e.depth - 1),
            short(&e.fqn, &f.module),
            s.path_line(&e.path, e.line),
        );
    }
    let value = if c.entries.is_empty() {
        "none in the checked files".to_owned()
    } else {
        let more = if c.truncated { " (truncated)" } else { "" };
        format!("{}{more}", c.count)
    };
    sections.push(Section::new("callers", value, callers));
    let rows: Vec<Vec<(Cell, String)>> = (r.reports.iter())
        .map(|d| {
            let baseline = d.baseline.map(|b| format!(" [{b}]")).unwrap_or_default();
            let path = d.diagnostic.path.to_string_lossy();
            vec![
                (Cell::Location, format!("{path}:{}", d.diagnostic.line)),
                (Cell::RuleCode, d.diagnostic.rule_code.to_string()),
                (
                    Cell::Plain,
                    format!("{}{baseline}", d.diagnostic.message.as_str()),
                ),
            ]
        })
        .collect();
    let reports: String = (s.rows(&rows).iter()).map(|l| format!("  {l}\n")).collect();
    sections.push(Section::new("reports", none(&reports), reports));
    let mut contracts = String::new();
    for c in &r.contracts {
        let _ = writeln!(contracts, "  {} {}: {}", c.kind, c.name, c.roles.join(", "));
    }
    let value = if contracts.is_empty() {
        "none name it, and no report above is of one"
    } else {
        "that name it, or that a report above is of (`reported`)"
    };
    sections.push(Section::new("contracts", value.to_owned(), contracts));
    sections_text(s, &mut out, sections);
    if !r.errors.is_empty() {
        out.push('\n');
    }
    for e in &r.errors {
        let _ = writeln!(out, "error: {e}");
    }
    out
}

/// The project functions the function calls, one line per function a call may run.
fn callees_text(s: &Stylesheet, r: &InspectReport) -> String {
    let mut out = String::new();
    let names: Vec<String> = (r.callees.iter())
        .map(|e| short(&e.fqn, &r.function.module))
        .collect();
    let width = names.iter().map(String::len).max().unwrap_or(0).min(40);
    for (name, e) in names.iter().zip(&r.callees) {
        let candidates = if e.candidates > 1 {
            format!(
                "  {}",
                s.dim(format_args!("(1 of {} candidates)", e.candidates))
            )
        } else {
            String::new()
        };
        let _ = writeln!(
            out,
            "  {name:<width$}  {}{candidates}",
            s.path_line(&e.path, e.line)
        );
    }
    out
}

/// The calls to each effect the verdict names, one line each. What the function's own body does
/// without a call has no line, and what heki cannot follow is listed after them.
fn evidence_text(s: &Stylesheet, out: &mut String, r: &InspectReport) {
    let shown: Vec<_> = (r.purity.evidence.iter())
        .filter(|e| !e.chain.is_empty() && e.target != "unresolved-calls")
        .collect();
    let width = shown.iter().map(|e| e.target.len()).max().unwrap_or(0);
    for e in shown {
        let chain = inline_chain(s, &e.chain, None);
        let _ = writeln!(out, "    {:<width$}  {chain}", e.target);
    }
}

/// The functions heki cannot follow, one line each with the chain to it.
fn unknown_reach_text(s: &Stylesheet, out: &mut String, r: &InspectReport) {
    let reach = &r.purity.unknown_reach;
    if reach.entries.is_empty() {
        return;
    }
    let more = if reach.truncated {
        format!(" (the first {})", reach.entries.len())
    } else {
        String::new()
    };
    let _ = writeln!(out, "  cannot follow{more}");
    let names: Vec<String> = reach
        .entries
        .iter()
        .map(|u| short(&u.fqn, &r.function.module))
        .collect();
    let width = names.iter().map(String::len).max().unwrap_or(0).min(40);
    for (name, u) in names.iter().zip(&reach.entries) {
        let how = if u.chain.is_empty() {
            "itself".to_owned()
        } else {
            inline_chain(s, &u.chain, None)
        };
        let _ = writeln!(out, "    {name:<width$}  {how}");
    }
}

fn guards_text(e: &super::EffectInfo) -> String {
    let mut parts: Vec<String> = e
        .guards
        .iter()
        .map(|g| {
            let subject = match &g.attr {
                Some(a) => format!("{}.{a}", g.param),
                None => g.param.clone(),
            };
            let test = match (g.test, &g.has) {
                ("truthy", _) => subject,
                ("is_none", _) => format!("{subject} is None"),
                (_, Some(name)) => format!("hasattr({subject}, {name:?})"),
                _ => format!("isinstance({subject}, {})", g.classes.join(" | ")),
            };
            if g.holds {
                format!("only when {test}")
            } else {
                format!("only unless {test}")
            }
        })
        .collect();
    if let Some(p) = &e.once_per {
        parts.push(format!("once per {}", p.join(", ")));
    }
    if parts.is_empty() {
        "whenever it runs".to_owned()
    } else {
        parts.join(", ")
    }
}

/// `(what, how)` of each object a parameter's change record names, but those `listed`
/// elsewhere: the paths below the parameter, then the containers held in its items.
fn param_change_lines(
    s: &Stylesheet,
    p: &ParamChangeInfo,
    listed: impl Fn(&String) -> bool,
) -> Vec<(String, String)> {
    let how = if p.direct {
        p.at.as_ref().map_or_else(
            || "directly".to_owned(),
            |at| format!("directly: {}", s.path_line(&at.path, at.line)),
        )
    } else {
        inline_chain(s, &p.chain, p.at.as_ref())
    };
    let mut lines = Vec::new();
    for what in p.what.iter().filter(|w| !listed(w)) {
        let name = if what.is_empty() {
            p.param.clone()
        } else if what == heki_effect::ELEMENTS_PATH {
            format!("{}[...]", p.param)
        } else {
            format!("{}.{what}", p.param)
        };
        lines.push((name, how.clone()));
    }
    // A container held in an item of the parameter, changed in place.
    for slot in p.slots.iter().filter(|s| s.starts_with('[')) {
        lines.push((format!("{}{slot}", p.param), format!("in place, {how}")));
    }
    lines
}

/// The lines of the `changes` section: what the function changes and how.
fn changes_text(s: &Stylesheet, r: &InspectReport) -> String {
    let c = &r.changes;
    let mut lines: Vec<(String, String)> = Vec::new();
    let method = r.function.class.is_some() && r.function.kind == "method";
    for p in &c.params {
        // A method's own `self` attributes are listed below, each with its chain.
        let listed =
            |what: &String| method && p.index == 0 && c.self_attrs.iter().any(|a| &a.attr == what);
        lines.extend(param_change_lines(s, p, listed));
    }
    for a in &c.self_attrs {
        let name = match &a.key {
            Some(k) => format!("self.{}[{k:?}]", a.attr),
            None => format!("self.{}", a.attr),
        };
        let how = if a.direct {
            "directly".to_owned()
        } else {
            inline_chain(s, &a.chain, a.at.as_ref())
        };
        lines.push((name, how));
    }
    for i in &c.invalidates {
        lines.push((format!("self.{i}"), "deletes the cached value".to_owned()));
    }
    for g in &c.globals {
        let name = match &g.cell_of {
            Some(owner) => format!("{} (closure of {owner})", g.name),
            None => format!("global {}", g.name),
        };
        let how = if g.direct {
            format!("directly: {}", s.path_line(&g.at.path, g.at.line))
        } else {
            inline_chain(s, &g.chain, Some(&g.at))
        };
        lines.push((name, how));
    }
    match &c.class_attrs {
        Some(writes) => {
            for w in writes.iter().filter(|w| !w.fresh) {
                let place = format!("{}.{}", w.class, w.attr);
                if !w.entries_only {
                    lines.push((place.clone(), w.kind.to_owned()));
                }
                for k in &w.keys {
                    lines.push((format!("{place}[{k}]"), w.kind.to_owned()));
                }
            }
        }
        None => lines.push((
            "other objects".to_owned(),
            "not computed (an ownership contract, MUT108, MUT112, or MUT120 propagates them)"
                .to_owned(),
        )),
    }
    let mut out = String::new();
    let width = lines
        .iter()
        .map(|(n, _)| n.len())
        .max()
        .unwrap_or(0)
        .min(40);
    for (name, how) in lines {
        let line = format!("  {name:<width$}  {how}");
        let _ = writeln!(out, "{}", line.trim_end());
    }
    out
}

/// The `raises` section: the classes a call may raise (`maybe others` when the list is open),
/// then each class with the places it is raised.
fn raises_section(s: &Stylesheet, r: &crate::inspect::Raises) -> Option<Section> {
    if r.classes.is_empty() && !r.open {
        return None;
    }
    let open = if r.open { ", maybe others" } else { "" };
    let names: Vec<&str> = r.classes.iter().map(|c| c.class.as_str()).collect();
    let listed = if names.is_empty() {
        "unknown".to_owned()
    } else {
        names.join(", ")
    };
    let mut lines = String::new();
    for c in &r.classes {
        for w in &c.ways {
            let what = match &w.callee {
                Some(callee) => format!("call of {callee}"),
                None => "raise".to_owned(),
            };
            let doubt = if w.maybe_taken {
                ", a clause may take it"
            } else {
                ""
            };
            let _ = writeln!(
                lines,
                "  {} by {what} at {}{doubt}",
                c.class,
                s.path_line(&w.at.path, w.at.line)
            );
        }
        for (side, effects) in [("before", &c.before), ("after", &c.after)] {
            if let Some(changed) = changed_names(effects) {
                let _ = writeln!(lines, "  {} {side}: changes {changed}", c.class);
            }
        }
    }
    Some(Section::new("raises", format!("{listed}{open}"), lines))
}

/// The modules the function may import, each with the `sys.modules` key it sets, the import,
/// and the calls on the way to it. `None` for none.
fn imports_section(s: &Stylesheet, r: &crate::inspect::Imports) -> Option<Section> {
    if r.modules.is_empty() && !r.more {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    let mut lines = String::new();
    for m in &r.modules {
        let (name, key) = match (&m.module, &m.param) {
            (Some(module), _) => (module.clone(), format!("{module:?}")),
            (None, Some(param)) => (format!("<{param}>"), format!("<{param}>")),
            (None, None) => ("unknown".to_owned(), "?".to_owned()),
        };
        let packages = if m.keys.len() > 1 {
            " and its packages"
        } else {
            ""
        };
        let named_by = match &m.param {
            Some(param) => format!(", named by the parameter `{param}`"),
            None => String::new(),
        };
        let through = if m.chain.is_empty() {
            String::new()
        } else {
            format!(", through {}", inline_chain(s, &m.chain, None))
        };
        let _ = writeln!(
            lines,
            "  sys.modules[{key}]{packages} by {} at {}{named_by}{through}",
            m.by,
            s.path_line(&m.at.path, m.at.line)
        );
        names.push(name);
    }
    if r.more {
        names.push("maybe others".to_owned());
    }
    Some(Section::new("imports", names.join(", "), lines))
}

/// What one side of a raise changes, as a list for a person; `None` for nothing.
fn changed_names(e: &crate::inspect::RaiseEffects) -> Option<String> {
    let mut names: Vec<String> = e.params.clone();
    names.extend(e.self_attrs.iter().map(|a| format!("self.{a}")));
    names.extend(e.globals.then(|| "globals".to_owned()));
    names.extend(e.output.then(|| "the output".to_owned()));
    names.extend(e.open.then(|| "maybe more".to_owned()));
    (!names.is_empty()).then(|| names.join(", "))
}
