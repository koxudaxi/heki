//! What `heki_semantic` tells a library caller about a module, against CPython.

mod common;

use common::{Project, repo_file, run_python};

/// Every name `SemanticModel::module_hazards` looks for is one of the standard library: a name
/// misspelled in the table would never be found. Some names no other system than Linux has.
#[test]
fn every_name_of_the_hazards_is_in_the_standard_library() {
    let table = repo_file("crates/heki_semantic/src/hazards/names.rs");
    let names: Vec<&str> = (table.lines())
        .filter_map(|line| line.trim().strip_prefix("(\"")?.split_once("\", Counts::"))
        .map(|(name, _)| name)
        .collect();
    let p = Project::new("module_hazards_names");
    p.write("names.txt", &names.join("\n"));
    p.write(
        "look.py",
        "\
import importlib
import sys
from pathlib import Path

names = Path('names.txt').read_text().split()
for name in names:
    parts = name.split('.')
    # The longest module, then attributes of it.
    for end in range(len(parts) - 1, 0, -1):
        try:
            found = importlib.import_module('.'.join(parts[:end]))
        except ModuleNotFoundError:
            continue
        break
    for part in parts[end:-1]:
        found = getattr(found, part, None)
    last = parts[-1]
    if sys.platform == 'linux' and not any(n == last or last[-1] == '*' and n.startswith(last[:-1]) for n in dir(found)):
        print('missing', name)
print(len(names))
",
    );
    assert_eq!(
        run_python(&p.dir, "look.py").trim(),
        names.len().to_string()
    );
    assert!(names.len() > 100, "{names:?}");
}
