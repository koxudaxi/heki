//! The contract key `baseline = "never"` end to end through the real binary: the contract's
//! findings stay out of a Ratchet baseline that `--update-baseline` writes, an entry that holds
//! only them is a configuration error, and they are reported whatever the baseline holds.

mod common;

use common::Project;
use serde_json::Value;

const MODEL: &str = "\
class Model:
    def __init__(self) -> None:
        self.alpha = 1
        self.beta = 2
";

const VIEWS: &str = "\
from pkg.model import Model


def touch(m: Model) -> None:
    m.alpha = 5
    m.beta = 6
";

/// A project with two write-owners contracts, one on `alpha` and one on `beta`, whose writes in
/// `pkg/views.py` both break them; `alpha_keys` and `beta_keys` are extra keys of each table,
/// `before` text before the first table.
fn project(name: &str, before: &str, alpha_keys: &str, beta_keys: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"MUT201\"]\n\n{before}\
             [[tool.heki.write-owners]]\nname = \"alpha-guard\"\n\
             targets = [\"pkg.model.Model.alpha\"]\nallowed-writers = [\"pkg.store:*\"]\n{alpha_keys}\n\
             [[tool.heki.write-owners]]\nname = \"beta-guard\"\n\
             targets = [\"pkg.model.Model.beta\"]\nallowed-writers = [\"pkg.store:*\"]\n{beta_keys}\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write("pkg/views.py", VIEWS);
    p
}

/// The targets of the reports of `heki check` with the baseline, in report order.
fn reported(p: &Project) -> Vec<String> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| d["target"].as_str().unwrap().to_owned())
        .collect()
}

const NEVER: &str = "baseline = \"never\"\n";

#[test]
fn update_baseline_leaves_the_findings_of_the_contract_out() {
    let p = project("bn_update", "", NEVER, "");
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        format!("{stdout}{stderr}")
            .contains("Left out 1 finding(s) of contracts with `baseline = \"never\"`"),
        "{stdout}{stderr}"
    );
    let written = p.read("base.toml");
    assert!(written.contains("pkg.model.Model.beta"), "{written}");
    assert!(!written.contains("pkg.model.Model.alpha"), "{written}");
    // The entry of the other contract still suppresses; the findings of this one are reported.
    assert_eq!(reported(&p), ["pkg.model.Model.alpha"]);
}

#[test]
fn an_entry_that_holds_only_the_findings_of_the_contract_is_a_configuration_error() {
    let p = project("bn_entry", "", "", "");
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    // The key is set after the baseline recorded both contracts.
    let with_key = project("bn_entry2", "", NEVER, "");
    with_key.write("base.toml", &p.read("base.toml"));
    for args in [&[][..], &["--update-baseline"][..]] {
        let (code, stdout, stderr) = with_key.check(args);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(
            stderr.contains("baseline entry")
                && stderr.contains("pkg.model.Model.alpha")
                && stderr.contains("baseline = \"never\""),
            "{stderr}"
        );
        assert!(!stderr.contains("pkg.model.Model.beta"), "{stderr}");
    }
    // The file is as it was: a refused run writes nothing.
    assert_eq!(with_key.read("base.toml"), p.read("base.toml"));
}

#[test]
fn allow_or_no_key_keeps_the_baseline_as_it_is() {
    for (name, key) in [("bn_allow", "baseline = \"allow\"\n"), ("bn_absent", "")] {
        let p = project(name, "", key, "");
        let (code, stdout, stderr) = p.check(&["--update-baseline"]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        assert!(
            !format!("{stdout}{stderr}").contains("Left out"),
            "{stdout}{stderr}"
        );
        let written = p.read("base.toml");
        assert!(written.contains("pkg.model.Model.alpha"), "{written}");
        assert!(written.contains("pkg.model.Model.beta"), "{written}");
        assert!(reported(&p).is_empty());
    }
}

#[test]
fn a_bad_value_is_a_configuration_error() {
    let p = project("bn_bad", "", "baseline = \"sometimes\"\n", "");
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stderr.contains("baseline"), "{stderr}");
    assert!(stderr.contains("never"), "{stderr}");
}

#[test]
fn the_key_can_be_defaulted_for_every_table_of_the_kind() {
    let defaults = "[tool.heki.write-owners-defaults]\nbaseline = \"never\"\n\n";
    let p = project("bn_defaults", defaults, "", "baseline = \"allow\"\n");
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let written = p.read("base.toml");
    assert!(!written.contains("pkg.model.Model.alpha"), "{written}");
    assert!(written.contains("pkg.model.Model.beta"), "{written}");
}

#[test]
fn a_report_that_several_contracts_find_stays_out_when_one_says_never() {
    let p = project("bn_shared", "", NEVER, "");
    // A third contract names `alpha` too, without the key.
    let mut config = p.read("pyproject.toml");
    config.push_str(
        "\n[[tool.heki.write-owners]]\nname = \"alpha-twin\"\n\
         targets = [\"pkg.model.Model.alpha\"]\nallowed-writers = [\"pkg.store:*\"]\n",
    );
    p.write("pyproject.toml", &config);
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let written = p.read("base.toml");
    assert!(!written.contains("pkg.model.Model.alpha"), "{written}");
    assert_eq!(reported(&p), ["pkg.model.Model.alpha"]);
}

#[test]
fn the_findings_of_the_contract_in_another_file_are_left_out_too() {
    let p = project("bn_other_file", "", NEVER, "");
    p.write(
        "pkg/more.py",
        "from pkg.model import Model\n\n\ndef again(m: Model) -> None:\n    m.alpha = 7\n",
    );
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("Left out 2 finding(s)"),
        "{stdout}{stderr}"
    );
    assert_eq!(
        reported(&p),
        ["pkg.model.Model.alpha", "pkg.model.Model.alpha"]
    );
}
