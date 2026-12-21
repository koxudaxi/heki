//! The tables of removed forms and keys in `docs/contracts/migrating.md`, one for each release,
//! read against the real binary. Each form a row writes before, put in each place its `Where`
//! cell names, fails `heki check` with exit code 2, and the help of the error names the code of
//! the row's `Write now` cell: the help in each place names a part of it, and the helps of one
//! form in all the places name all of it. A help text that changes without the page fails here,
//! at the line of its row. The table of the other changes that stop a run is read the same way:
//! each project it describes fails as its row says, and passes once the row's step is done.

mod common;

use std::collections::BTreeSet;

use common::{Project, repo_file};

const PAGE: &str = "docs/contracts/migrating.md";

/// The headings of the tables: what 0.34.0 renamed, what 0.30.0 renamed and removed, then what
/// 0.29.0 removed.
const HEADINGS: [&str; 3] = [
    "### Renamed keys and forms",
    "### Renamed keys, values, and forms",
    "### Removed forms and keys",
];

/// The heading of the table of what else stops a run of 0.34.0 on a project 0.33 checked.
const STOPS: &str = "### Other changes that stop a run";

/// The code spans of a row's cells: every span of `Written before` is a form, and every span
/// of `Where` a place the form is written in. `every_contract` is whether `Where` says the form
/// was written in every contract table, whose spans are then examples.
struct Row {
    line: usize,
    written: Vec<String>,
    places: Vec<String>,
    every_contract: bool,
    now: Vec<String>,
}

/// How `Where` begins for a form every contract table took.
const EVERY_CONTRACT: &str = "every contract table";

/// The rows of the first table after each of [`HEADINGS`].
fn rows(page: &str) -> Vec<Row> {
    HEADINGS.iter().flat_map(|h| table_rows(page, h)).collect()
}

/// The rows of the first table after `heading`.
fn table_rows(page: &str, heading: &str) -> Vec<Row> {
    (table_lines(page, heading).into_iter())
        .map(|(at, line)| {
            let cells = cells(line);
            let every_contract = (cells.get(1)).is_some_and(|w| w.starts_with(EVERY_CONTRACT));
            let [written, places, now]: [Vec<String>; 3] = (cells.into_iter())
                .map(code_spans)
                .collect::<Vec<_>>()
                .try_into()
                .unwrap_or_else(|_| panic!("{PAGE}:{at}: a row has three cells: {line}"));
            Row {
                line: at,
                written,
                places,
                every_contract,
                now,
            }
        })
        .collect()
}

/// The lines of the first table after `heading`, below its header, with their line numbers.
fn table_lines<'p>(page: &'p str, heading: &str) -> Vec<(usize, &'p str)> {
    let lines: Vec<&str> = page.lines().collect();
    let at = (lines.iter().position(|l| *l == heading))
        .unwrap_or_else(|| panic!("{PAGE} has no `{heading}`"));
    let start = at
        + (lines[at..].iter().position(|l| l.starts_with('|')))
            .unwrap_or_else(|| panic!("{PAGE} has no table after `{heading}`"));
    let table = lines[start..].iter().take_while(|l| l.starts_with('|'));
    // The header and the line under it.
    (table.enumerate().skip(2))
        .map(|(i, line)| (start + i + 1, *line))
        .collect()
}

/// The cells of a table row, split at the pipes outside code.
fn cells(line: &str) -> Vec<&str> {
    let inner = (line.trim().strip_prefix('|'))
        .and_then(|l| l.strip_suffix('|'))
        .unwrap_or_else(|| panic!("{PAGE}: a row starts and ends with `|`: {line}"));
    let (mut out, mut code, mut from) = (Vec::new(), false, 0);
    for (i, c) in inner.char_indices() {
        if c == '`' {
            code = !code;
        } else if c == '|' && !code {
            out.push(inner[from..i].trim());
            from = i + 1;
        }
    }
    out.push(inner[from..].trim());
    out
}

/// The code spans of `text`, in their order.
fn code_spans(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// How a form goes into a configuration.
#[derive(Clone, Copy)]
enum Slot {
    /// An entry of the list of a key (or the value of `guarded-by`), as a TOML string.
    Entry,
    /// A key of a table, set to an empty list, or a table (`[sources]`), set to an empty one.
    Key,
    /// The form as it is, where the configuration gives the rest of its line.
    Bare,
}

impl Slot {
    fn write(self, form: &str) -> String {
        match self {
            Self::Entry => {
                assert!(!form.contains('\''), "`{form}` fits no TOML literal string");
                format!("'{form}'")
            }
            Self::Key => match form.strip_prefix('[').and_then(|f| f.strip_suffix(']')) {
                Some(table) => format!("{table} = {{}}"),
                None => format!("{form} = []"),
            },
            Self::Bare => form.to_owned(),
        }
    }
}

/// The configuration that writes a form in `place`, a code span of a `Where` cell, with `@`
/// where the form goes.
fn configuration(place: &str) -> Option<(Slot, String)> {
    use Slot::{Bare, Entry, Key};
    let owners = |kind: &str, target: &str| {
        format!("[[tool.heki.{kind}]]\nname = \"c\"\ntargets = [\"{target}\"]\n")
    };
    let attribute = || owners("write-owners", "pkg.mod.Store.items");
    let invalidation = || owners("invalidation", "pkg.mod.Store.items");
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg\"]\n";
    let imports = "[[tool.heki.import-boundaries]]\nname = \"c\"\nimporters = [\"pkg.*\"]\n";
    let writers = |table: &str| {
        owners("write-owners", "pkg.mod.Store.items") + &format!("allowed-writers = [{table}]\n")
    };
    let targets =
        |table: &str| format!("[[tool.heki.write-owners]]\nname = \"c\"\ntargets = [{table}]\n");
    Some(match place {
        "targets" => (Entry, "[[tool.heki.write-owners]]\nname = \"c\"\ntargets = [@]\n".into()),
        "call-owners.targets" => (
            Entry,
            "[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [@]\n".into(),
        ),
        "guarded-by" => (Entry, attribute() + "guarded-by = @\n"),
        "allowed-writers" | "allowed-protocols" => (Entry, attribute() + place + " = [@]\n"),
        "invalidators" => (Entry, invalidation() + "invalidators = [@]\n"),
        "producers" => (
            Entry,
            "[[tool.heki.readonly-returns]]\nname = \"c\"\nproducers = [@]\n".into(),
        ),
        "scopes" => (
            Entry,
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [@]\nforbid = [\"blocking\"]\n"
                .into(),
        ),
        "allow-calls" => (
            Entry,
            format!("{boundary}forbid = [\"blocking\"]\nallow-calls = [@]\n"),
        ),
        "forbid-reads" | "forbid-calls" | "forbid" => (Entry, format!("{boundary}{place} = [@]\n")),
        // The rows of 0.29.0 name the key as it was spelled then.
        "forbidden-imports" => (Entry, format!("{imports}forbid-imports = [@]\n")),
        "import-boundaries.exclude" => (Entry, format!("{imports}exclude = [@]\n")),
        "references" => (Bare, owners("call-owners", "pkg.mod.run") + "references = @\n"),
        "import-boundaries" => (Key, format!("{imports}@\n")),
        "invalidation" => (Key, invalidation() + "invalidators = [\"pkg.mod.reset\"]\n@\n"),
        // A key of a selector table, and the values of its keys.
        "{ ... }" => (Key, writers("{ modules = [\"pkg\"], @ }")),
        "classes" => (Bare, targets("{ classes = @, attributes = \"_x\" }")),
        "methods" => (Bare, writers("{ subclasses-of = [\"pkg.M\"], methods = @ }")),
        "key" => (Bare, targets("{ classes = \"pkg.M\", attributes = \"_x\", key = @ }")),
        "attributes" => (Bare, targets("{ classes = \"pkg.M\", attributes = [@] }")),
        "lint.inline-suppressions" => (
            Entry,
            "[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"heki\"]\nscopes = [@]\n"
                .into(),
        ),
        "lint.exceptions.entries" => (Entry, "[tool.heki.lint.exceptions]\nentries = [@]\n".into()),
        "lint.select" | "lint.extend-select" | "lint.ignore" => {
            let key = &place["lint.".len()..];
            (Entry, format!("[tool.heki.lint]\n{key} = [@]\n"))
        }
        "lint.severity" => (Bare, "[tool.heki.lint.severity]\n@ = \"error\"\n".into()),
        "lint.per-file-ignores" => (
            Entry,
            "[tool.heki.lint.per-file-ignores]\n\"pkg/*\" = [@]\n".into(),
        ),
        "effect-boundaries-defaults" => (
            Key,
            "[tool.heki.effect-boundaries-defaults]\n@\n".into(),
        ),
        "effect-boundaries" => (Key, format!("{boundary}forbid = [\"blocking\"]\n@\n")),
        "write-owners" | "read-owners" => (Key, owners(place, "pkg.mod.Store.items") + "@\n"),
        "call-owners" => (Key, owners(place, "pkg.mod.run") + "@\n"),
        "[tool.heki]" => (Key, "[tool.heki]\n@\n".into()),
        "[tool.heki.lint]" => (Key, "[tool.heki.lint]\n@\n".into()),
        _ => return None,
    })
}

/// The code the first help line of `stderr` names as what to write in place of `form`, or the
/// error itself where its value is a removed form (a key of a selector table, an import pair
/// written with an arrow) and the help says what the key takes. In the list of removed entries,
/// that is the forms after the arrow of the entry `form`, up to how they differ from it
/// (` (not the same: ...)`) where they do. A form with no new spelling has no arrow, and a
/// removed key is no entry: then it is the code of the help after the colon that follows
/// `removed`, up to the list of entries, and of the help lines after it that write out the
/// tables to add (`[[tool.heki.lambda-parameters]]`).
fn named_instead(stderr: &str, form: &str) -> Result<BTreeSet<String>, String> {
    let helps: Vec<&str> = (stderr.lines())
        .filter_map(|l| l.strip_prefix("  = help: "))
        .collect();
    let removed_value = (stderr.lines())
        .find_map(|l| l.strip_prefix("error: "))
        .and_then(|e| e.split_once("]: "))
        .map(|(_, why)| why)
        .filter(|why| why.contains(" removed"));
    let (help, tables) = match removed_value {
        Some(why) => (why, &[][..]),
        None => (helps.split_first())
            .map(|(first, rest)| (*first, rest))
            .ok_or("the error has no help")?,
    };
    // Text and code alternate, starting with text.
    let parts: Vec<&str> = help.split('`').collect();
    let entry = (1..parts.len())
        .step_by(2)
        .find(|&i| parts[i] == form && after_a_place(parts[i - 1]));
    if let Some(i) = entry.filter(|i| parts.get(i + 1) == Some(&" -> ")) {
        let mut instead = BTreeSet::new();
        let mut at = i + 2;
        loop {
            let new = parts.get(at).ok_or("no form after the arrow")?;
            instead.insert((*new).to_owned());
            match parts.get(at + 1).copied() {
                Some(" and ") => at += 2,
                None | Some("") => return Ok(instead),
                Some(next) if next.starts_with(", ") => return Ok(instead),
                // Where the new form differs, the help says how after it.
                Some(next) if next.starts_with(" (not the same: ") => {
                    // Where the note says to add an entry, that is a form it names.
                    for (text, code) in parts[at + 1..].iter().zip(&parts[at + 2..]).step_by(2) {
                        if text.ends_with("add ") {
                            instead.insert((*code).to_owned());
                        }
                    }
                    return Ok(instead);
                }
                Some(next) => return Err(format!("text after the new form: `{next}`")),
            }
        }
    }
    let rule = &help[..entries_start(help).unwrap_or(help.len())];
    let instead = (rule.find(" removed"))
        .and_then(|at| rule[at..].split_once(": "))
        .map_or(rule, |(_, rest)| rest);
    let written_out = tables.iter().filter(|t| t.starts_with("`["));
    Ok((std::iter::once(instead).chain(written_out.copied()))
        .flat_map(code_spans)
        .collect())
}

/// Where the count of a kind of removed form (` (3): `) starts in a help line, before the list
/// of its entries.
fn entries_start(help: &str) -> Option<usize> {
    help.match_indices(" (").map(|(at, _)| at).find(|&at| {
        let rest = &help[at + 2..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with("): ")
    })
}

/// Whether `text` ends with the place of an entry in the list of removed entries
/// (`pyproject.toml:6 `).
fn after_a_place(text: &str) -> bool {
    (text.strip_suffix(' '))
        .and_then(|t| t.rsplit_once(':'))
        .is_some_and(|(_, line)| !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
}

/// Each row of the table holds: every old form fails `heki check` in every place the row names,
/// with a help that names the code of the row's new form. A removed form the help names beside
/// it (`EFF202` in the help of `path-boundaries`) counts on neither side.
#[test]
fn each_removed_form_has_the_help_its_row_shows() {
    let page = repo_file(PAGE);
    let rows = rows(&page);
    for heading in HEADINGS {
        assert!(
            !table_rows(&page, heading).is_empty(),
            "{PAGE}: the table under `{heading}` has no rows"
        );
    }
    let old: BTreeSet<&str> = (rows.iter())
        .flat_map(|r| &r.written)
        .map(String::as_str)
        .collect();
    let p = Project::new("migrating_page");
    p.write("pkg/__init__.py", "")
        .write("pkg/mod.py", "def run():\n    pass\n");
    let mut failures = Vec::new();
    for row in &rows {
        let at = format!("{PAGE}:{}", row.line);
        let mut places = Vec::new();
        for place in &row.places {
            match configuration(place) {
                Some((slot, config)) => places.push((place, slot, config)),
                None => failures.push(format!(
                    "{at}: no configuration writes a form in `{place}` (add it to `configuration`)"
                )),
            }
        }
        if row.written.is_empty() || places.is_empty() {
            failures.push(format!(
                "{at}: the row names no old form or no place in code"
            ));
            continue;
        }
        let now: BTreeSet<&str> = (row.now.iter())
            .map(String::as_str)
            .filter(|c| !old.contains(c))
            .collect();
        for form in &row.written {
            let mut named: BTreeSet<String> = BTreeSet::new();
            for (place, slot, config) in &places {
                let case = format!("{at}: `{form}` in `{place}`");
                let config = config.replace('@', &slot.write(form));
                p.write(
                    "pyproject.toml",
                    &format!("[project]\nname = \"t\"\n\n{config}"),
                );
                let (code, stdout, stderr) = p.heki(&["check"]);
                if code != 2 {
                    failures.push(format!("{case}: exit code {code}, not 2\n{stdout}{stderr}"));
                    continue;
                }
                match named_instead(&stderr, form) {
                    Ok(instead) => {
                        let extra: Vec<&String> = (instead.iter())
                            .filter(|c| !old.contains(c.as_str()) && !now.contains(c.as_str()))
                            .collect();
                        if !extra.is_empty() {
                            failures.push(format!(
                                "{case}: the help names {extra:?}, which `Write now` does not\n{stderr}"
                            ));
                        }
                        named.extend(instead);
                    }
                    Err(why) => failures.push(format!("{case}: {why}\n{stderr}")),
                }
            }
            let unnamed: Vec<&&str> = now.iter().filter(|c| !named.contains(**c)).collect();
            if !unnamed.is_empty() {
                failures.push(format!(
                    "{at}: `Write now` names {unnamed:?}, which no help of `{form}` names"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// Every key heki removed from a contract table, a defaults table, a selector table, or the
/// settings about contracts ([`heki_env::removed_contract_keys`]) is the old form of a row, as
/// written or as a table (`[sources]`), whose `Where` names where it was written: a key removed
/// later is not left off the page, nor is a key removed from two places in one of them, nor a
/// key every contract table took left at the kinds a row names as examples.
#[test]
fn every_removed_contract_key_has_a_row() {
    use heki_env::RemovedFrom;
    let page = repo_file(PAGE);
    let rows = rows(&page);
    let written_where = |r: &Row, from: RemovedFrom| {
        // A setting is named by its table's header, a contract kind by its key.
        let names = |place: &str| r.places.iter().any(|p| p == place);
        match from {
            RemovedFrom::Table("") => names("[tool.heki]"),
            RemovedFrom::Table("lint") => names("[tool.heki.lint]"),
            RemovedFrom::Table(kind) => names(kind),
            RemovedFrom::Contract => r.every_contract,
            RemovedFrom::Selector => names("{ ... }"),
        }
    };
    let missing: Vec<(RemovedFrom, &str)> = (heki_env::removed_contract_keys().into_iter())
        .filter(|&(from, key)| {
            !rows.iter().any(|r| {
                let written = |w: &String| *w == key || *w == format!("[{key}]");
                r.written.iter().any(written) && written_where(r, from)
            })
        })
        .collect();
    assert!(
        missing.is_empty(),
        "{PAGE}: no row under {HEADINGS:?} writes the removed keys {missing:?} where they were written"
    );
}

/// Each row of [`STOPS`] holds: the project its first cell describes fails `heki check` with the
/// exit code and the error of the row, and passes once the last cell is done, a command run or a
/// line of the configuration written in place of the one the first cell names.
#[test]
fn each_other_stop_ends_with_the_step_its_row_shows() {
    let page = repo_file(PAGE);
    let table = table_lines(&page, STOPS);
    assert!(
        !table.is_empty(),
        "{PAGE}: the table under `{STOPS}` has no rows"
    );
    for (line, row) in table {
        let at = format!("{PAGE}:{line}");
        let [project, exit, error, step] = cells(row)[..] else {
            panic!("{at}: a row has four cells: {row}");
        };
        let one = |cell: &str| code_spans(cell).into_iter().next().expect("a code span");
        let (found, error, step) = (one(project), one(error), one(step));
        let p = Project::new(&format!("migrating_page_stop_{line}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/plugins/__init__.py", "")
            .write("pkg/plugins/one.py", "def load():\n    pass\n")
            .write("pkg/db.py", "def rows():\n    return []\n");
        let configuration = |entry: &str| {
            let (kind, rest) = match entry.split(' ').next() {
                Some("importers") => ("import-boundaries", "forbid-imports = [\"pkg.db\"]"),
                Some("scopes") => ("effect-boundaries", "forbid = [\"blocking\"]"),
                _ => panic!("{at}: no configuration holds `{entry}`"),
            };
            format!("[project]\nname = \"pkg\"\n\n[[tool.heki.{kind}]]\n{entry}\n{rest}\n")
        };
        let snapshot = found.ends_with(".json");
        if snapshot {
            p.write(
                "pyproject.toml",
                "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
            )
            .write(&found, "{\"version\": 1, \"functions\": {}}");
        } else {
            p.write("pyproject.toml", &configuration(&found));
        }
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code.to_string(), exit, "{at}: {stdout}{stderr}");
        assert!(stderr.contains(&error), "{at}: {stderr}");
        if snapshot {
            let mut command = step.split(' ');
            assert_eq!(command.next(), Some("heki"), "{at}: `{step}` is no command");
            let (code, stdout, stderr) = p.heki(&command.collect::<Vec<_>>());
            assert_eq!(code, 0, "{at}: `{step}`: {stdout}{stderr}");
        } else {
            // The error names the entry the row writes instead.
            let entry = step.split('"').nth(1).expect("an entry");
            assert!(stderr.contains(&format!("`{entry}`")), "{at}: {stderr}");
            p.write("pyproject.toml", &configuration(&step));
        }
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 0, "{at}: after `{step}`: {stdout}{stderr}");
    }
}
