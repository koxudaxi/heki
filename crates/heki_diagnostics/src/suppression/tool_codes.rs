//! The codes of the tools that name one code in several ways, and the keys under which a tool's
//! codes compare. pylint names a message by its id (`W0611`) or its symbol (`unused-import`), an
//! old name included, and several messages by one name: an old name split since, a category
//! (`W`), or a checker (`variables`). bandit names a test by its id (`B101`) or its name
//! (`assert_used`). Their tables are `tool_codes.tsv`, which `scripts/build_tool_codes.py` writes
//! from the releases it pins.

use heki_env::SuppressionTool;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// The tables of `tool_codes.tsv`, indexed.
struct Tables {
    /// The ids of the pylint messages each id and symbol names today, an old name's included.
    pylint_names: HashMap<&'static str, Vec<&'static str>>,
    /// The ids of the messages of each pylint checker.
    pylint_checkers: HashMap<&'static str, Vec<&'static str>>,
    /// The id of every pylint message, in order.
    pylint_ids: Vec<&'static str>,
    /// The ids of the pylint messages about lines (`MessageDefinition.scope` of pylint 4.1.5).
    pylint_line_messages: HashSet<&'static str>,
    /// The id of each bandit test, by its name.
    bandit_tests: HashMap<&'static str, &'static str>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut tables = Tables {
        pylint_names: HashMap::new(),
        pylint_checkers: HashMap::new(),
        pylint_ids: Vec::new(),
        pylint_line_messages: HashSet::new(),
        bandit_tests: HashMap::new(),
    };
    for row in include_str!("tool_codes.tsv").lines() {
        let fields: Vec<&'static str> = row.split('\t').collect();
        if let ["pylint", id, symbol, checker, scope] = fields[..] {
            tables.pylint_names.entry(id).or_default().push(id);
            tables.pylint_names.entry(symbol).or_default().push(id);
            tables.pylint_checkers.entry(checker).or_default().push(id);
            tables.pylint_ids.push(id);
            if scope == "line" {
                tables.pylint_line_messages.insert(id);
            }
        } else if let ["pylint-old", id, symbol, new] = fields[..] {
            tables.pylint_names.entry(id).or_default().push(new);
            tables.pylint_names.entry(symbol).or_default().push(new);
        } else if let ["bandit", id, name] = fields[..] {
            tables.bandit_tests.insert(name, id);
        }
    }
    tables
});

/// The ids of the messages a name in a pylint pragma turns off or on, as pylint resolves it: a
/// category letter, then a checker's name, then a message's id or symbol (an old name may stand
/// for several messages: `missing-docstring` is three today). `None` for a name heki does not
/// know: a plugin's message, `all`, or a misspelling.
fn pylint_messages(name: &str) -> Option<Vec<&'static str>> {
    let tables = &*TABLES;
    let category = name.len() == 1 && "IRCWEF".contains(name.to_ascii_uppercase().as_str());
    let mut ids = if category {
        let letter = name.to_ascii_uppercase();
        (tables.pylint_ids.iter())
            .filter(|id| id.starts_with(letter.as_str()))
            .copied()
            .collect()
    } else if let Some(ids) = tables
        .pylint_checkers
        .get(name.to_ascii_lowercase().as_str())
    {
        ids.clone()
    } else {
        // pylint takes a name whose characters after the first are digits for an id, in any case.
        let id =
            (name.get(1..)).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let name = if id {
            name.to_ascii_uppercase()
        } else {
            name.to_ascii_lowercase()
        };
        tables.pylint_names.get(name.as_str())?.clone()
    };
    ids.sort_unstable();
    ids.dedup();
    Some(ids)
}

/// Whether `key`, a key of a pylint name ([`tool_code_keys`]), is a message pylint reports on a
/// line rather than on a node of the syntax tree: a `disable` of it on a line of its own reaches
/// the rest of the statement holding the comment, not only the rest of the block. A name heki
/// does not know (a plugin's message) is taken for one about a node, whose reach is the shorter.
pub(crate) fn is_pylint_line_message(key: &str) -> bool {
    TABLES.pylint_line_messages.contains(key)
}

/// Whether bandit takes `word` of a `# nosec` comment for a test, comparing as it does, with case:
/// an id (`B101`), a plugin's or a later release's included, or the name of a test (`assert_used`).
pub(crate) fn is_bandit_test(word: &str) -> bool {
    is_bandit_id(word) || TABLES.bandit_tests.contains_key(word)
}

/// Whether `word` is `B` and digits.
fn is_bandit_id(word: &str) -> bool {
    word.strip_prefix('B')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The keys of what `code`, a code of `tool` other than heki, stands for: one code covers another
/// when it has each of the other's keys. Keys ignore case. A pylint name is the messages it stands
/// for, one key each, a bandit test its id, a mypy name takes `-` for `_`, and a code heki does
/// not know (a plugin's message) is its own key.
pub fn tool_code_keys(tool: SuppressionTool, code: &str) -> Vec<Cow<'static, str>> {
    let known = match tool {
        SuppressionTool::Pylint => {
            pylint_messages(code).map(|ids| ids.into_iter().map(Cow::Borrowed).collect())
        }
        SuppressionTool::Bandit => bandit_key(code).map(|id| vec![id]),
        SuppressionTool::Mypy => Some(vec![Cow::Owned(
            code.replace('_', "-").to_ascii_lowercase(),
        )]),
        _ => None,
    };
    known.unwrap_or_else(|| vec![Cow::Owned(code.to_ascii_lowercase())])
}

/// The id of the bandit test `code` names, without case: `None` when it names none.
fn bandit_key(code: &str) -> Option<Cow<'static, str>> {
    let upper = code.to_ascii_uppercase();
    if is_bandit_id(&upper) {
        return Some(Cow::Owned(upper));
    }
    let tests = &TABLES.bandit_tests;
    let id = (tests.get(code).copied()).or_else(|| {
        (tests.iter()).find_map(|(name, id)| name.eq_ignore_ascii_case(code).then_some(*id))
    })?;
    Some(Cow::Borrowed(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pylint_name_stands_for_the_messages_pylint_resolves_it_to() {
        let cases: &[(&str, Option<&[&str]>)] = &[
            ("unused-import", Some(&["W0611"])),
            ("W0611", Some(&["W0611"])),
            ("w0611", Some(&["W0611"])),
            ("Unused-Import", Some(&["W0611"])),
            // An old name, for the three messages it was split into.
            ("missing-docstring", Some(&["C0114", "C0115", "C0116"])),
            ("C0111", Some(&["C0114", "C0115", "C0116"])),
            // A message of an extension.
            ("magic-value-comparison", Some(&["R2004"])),
            ("all", None),
            ("rp0001", None),
            ("plugin-message", None),
            ("E9999", None),
            ("\u{e9}1234", None),
        ];
        for (name, ids) in cases {
            assert_eq!(pylint_messages(name).as_deref(), *ids, "{name}");
        }
        // A category letter, in any case, and a checker's name.
        for name in ["W", "w"] {
            let ids = pylint_messages(name).unwrap();
            assert!(ids.contains(&"W0611") && ids.iter().all(|id| id.starts_with('W')));
        }
        let variables = pylint_messages("variables").unwrap();
        assert!(variables.contains(&"W0611") && variables.contains(&"W0612"));
        assert!(!variables.contains(&"C0116"));
    }

    #[test]
    fn a_bandit_test_is_its_id_or_its_name_as_written() {
        for word in ["B101", "B950", "assert_used", "xml_bad_ElementTree"] {
            assert!(is_bandit_test(word), "{word}");
        }
        for word in ["b101", "B", "B1x", "ASSERT_USED", "this", "intentional"] {
            assert!(!is_bandit_test(word), "{word}");
        }
    }

    #[test]
    fn the_codes_of_a_tool_compare_by_their_keys() {
        let same = |tool, a, b| tool_code_keys(tool, a) == tool_code_keys(tool, b);
        assert!(same(SuppressionTool::Pylint, "unused-import", "W0611"));
        assert!(same(SuppressionTool::Pylint, "missing-docstring", "C0111"));
        assert!(same(
            SuppressionTool::Pylint,
            "plugin-message",
            "Plugin-Message"
        ));
        assert!(!same(SuppressionTool::Pylint, "unused-import", "W0612"));
        assert_eq!(
            tool_code_keys(SuppressionTool::Pylint, "missing-docstring"),
            ["C0114", "C0115", "C0116"]
        );
        assert!(same(SuppressionTool::Bandit, "assert_used", "B101"));
        assert!(same(SuppressionTool::Bandit, "ASSERT_USED", "b101"));
        assert!(same(SuppressionTool::Bandit, "xml_bad_elementtree", "B314"));
        assert!(same(SuppressionTool::Bandit, "b950", "B950"));
        assert!(same(SuppressionTool::Bandit, "a_note", "A_Note"));
        assert!(!same(SuppressionTool::Bandit, "assert_used", "B102"));
        assert!(same(
            SuppressionTool::Mypy,
            "allow_untyped_defs",
            "Allow-Untyped-Defs"
        ));
        assert!(same(SuppressionTool::Noqa, "e501", "E501"));
        assert!(!same(SuppressionTool::Noqa, "e_501", "E-501"));
    }
}
