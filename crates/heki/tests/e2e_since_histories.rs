//! `heki check --since` over generated git histories: its reports are those that a full check of the
//! new tree has and a full check of a checkout of the base does not, wherever they are, matched as
//! a Ratchet baseline matches its entries. Only a suppression comment counts by its line: one is
//! new on a line the changes add or modify. With a cache the runs of a history start from what the
//! runs before them kept, and print the same.
//!
//! `HEKI_SINCE_HISTORIES=<first>..<end>` runs other histories than the ones listed here, and
//! `HEKI_SINCE_KEEP=1` keeps their directories.
#![cfg(unix)]

mod common;

use rayon::prelude::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

const CONFIG: &str = "\
[lint]
extend-select = [\"OPT101\"]
inline-suppressions = { deny = \"all\" }

[[write-owners]]
name = \"extras\"
targets = [\"**.Store.extras\"]
allowed-writers = [\"owner\"]

[[call-owners]]
name = \"saves\"
targets = [\"**.Store.save\"]
allowed-callers = [\"owner\"]
unresolved = \"report\"
";

/// The places of the modules at the start of a history. `out` and `flat` are names of local
/// variables too, and `t` is the project's own name.
const PLACES: [&str; 8] = [
    "pkg/a.py",
    "pkg/b.py",
    "pkg/sub/c.py",
    "src/waits.py",
    "src/lib/d.py",
    "out.py",
    "flat.py",
    "tests/x.py",
];

/// Where files move to and new ones appear.
const NEW_PLACES: [&str; 9] = [
    "pkg/z.py",
    "pkg/A0.py",
    "pkg/A.py",
    "src/waits/__init__.py",
    "src/late.py",
    "other.py",
    "lib/d.py",
    "tests/t/x.py",
    "zz.py",
];

const MARKERS: [&str; 5] = [
    "pkg/__init__.py",
    "pkg/sub/__init__.py",
    "src/__init__.py",
    "src/lib/__init__.py",
    "tests/__init__.py",
];

/// A pseudo-random sequence (xorshift), the same for a seed everywhere.
struct Rng(u64);

impl Rng {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % end as u64).unwrap()
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// The text of a module: its imports, then definitions two blank lines apart.
#[derive(Clone)]
struct Module {
    /// Keeps the names others import from the module apart, whatever it is called.
    id: usize,
    /// The dotted name and the id of each module imported from.
    imports: Vec<(String, usize)>,
    definitions: Vec<String>,
}

impl Module {
    fn text(&self) -> String {
        let imports: String = (self.imports.iter())
            .map(|(name, id)| {
                format!("from {name} import Store as Store_{id}, wait as wait_{id}\n")
            })
            .collect();
        format!(
            "import time\n{imports}\n\n{}\n",
            self.definitions.join("\n\n\n")
        )
    }
}

struct History {
    dir: PathBuf,
    modules: BTreeMap<String, Module>,
    links: Vec<String>,
    /// Where links lead to and no file is: new files appear there first.
    awaited: Vec<String>,
    rng: Rng,
    made: usize,
}

impl History {
    fn git(&self, args: &[&str]) -> String {
        git(&self.dir, args)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Through no link that is there.
        let _ = std::fs::remove_file(&path);
        std::fs::write(path, text).unwrap();
    }

    fn save(&self, rel: &str) {
        self.write(rel, &self.modules[rel].text());
    }

    /// The name an import gives the file `rel`, as the layout of the start has it.
    fn module_name(rel: &str) -> String {
        let rel = rel.strip_prefix("src/").unwrap_or(rel);
        let rel = rel.trim_end_matches(".py").trim_end_matches("/__init__");
        rel.replace('/', ".")
    }

    fn number(&mut self) -> usize {
        self.made += 1;
        self.made
    }

    /// A definition with a report, or without one, that may use what `imports` names.
    fn definition(&mut self, imports: &[(String, usize)]) -> String {
        let n = self.number();
        let wait = |ids: &(String, usize)| format!("wait_{}", ids.1);
        let local = *self.rng.pick(&["out", "flat", "total"]);
        match (self.rng.below(9), imports) {
            (0, _) => format!("async def waits{n}():\n    time.sleep(1)"),
            (1, _) => format!("async def delays{n}(delay):\n    time.sleep(delay)"),
            (2, _) => format!(
                "def grows{n}(items):\n    {local} = []\n    for i in items:\n        {local} = {local} + [i]\n    return {local}"
            ),
            (3, _) => format!("def unknown{n}(s):\n    s.save()"),
            (4 | 5, [.., last]) => format!("async def calls{n}():\n    {}()", wait(last)),
            (6, [first, ..]) => format!("def stores{n}(s: Store_{}):\n    s.save()", first.1),
            (7, [a, .., b]) => {
                format!(
                    "def either{n}(s: Store_{} | Store_{}):\n    s.save()",
                    a.1, b.1
                )
            }
            (8, [(name, id), ..]) => {
                format!("def keys{n}(s: Store_{id}):\n    s.extras[\"{name}.wait\"] = 1")
            }
            _ => {
                let comment = ["type: ignore", "noqa"][n % 2];
                format!("def nothing{n}():\n    return {n}  # {comment}")
            }
        }
    }

    fn module(&mut self) -> Module {
        let mut imports: Vec<(String, usize)> = (self.modules.iter())
            .map(|(rel, module)| (Self::module_name(rel), module.id))
            .collect();
        imports.retain(|_| self.rng.one_in(2));
        let returns = *self.rng.pick(&["time.sleep(1)", "return 1"]);
        let mut definitions = vec![
            "class Store:\n    extras = {}\n\n    def save(self):\n        return 1".to_owned(),
            format!("def wait():\n    {returns}"),
        ];
        for _ in 0..2 + self.rng.below(3) {
            definitions.push(self.definition(&imports));
        }
        let id = self.number();
        Module {
            id,
            imports,
            definitions,
        }
    }

    fn some_module(&mut self) -> Option<String> {
        let names: Vec<String> = self.modules.keys().cloned().collect();
        (!names.is_empty()).then(|| self.rng.pick(&names).clone())
    }

    fn free_place(&mut self) -> String {
        let place = (self.awaited.pop()).unwrap_or((*self.rng.pick(&NEW_PLACES)).to_owned());
        if self.dir.join(&place).exists() || self.modules.contains_key(&place) {
            let n = self.number();
            return format!("pkg/more{n}.py");
        }
        place
    }

    /// Change some definition of the module `rel`, or its list of them.
    fn edit(&mut self, rel: &str) {
        let mut module = self.modules[rel].clone();
        let at = self.rng.below(module.definitions.len());
        match self.rng.below(4) {
            0 => {
                let added = self.definition(&module.imports);
                module.definitions.insert(at, added);
            }
            1 if at > 1 => drop(module.definitions.remove(at)),
            2 => {
                let wait = &mut module.definitions[1];
                *wait = if wait.contains("sleep") {
                    wait.replace("time.sleep(1)", "return 1")
                } else {
                    wait.replace("return 1", "time.sleep(1)")
                };
            }
            // A caller that no longer waits through the helper.
            _ => {
                for definition in &mut module.definitions {
                    if let Some(call) = definition.find("wait_") {
                        definition.replace_range(call.., "time.sleep(1)");
                        break;
                    }
                }
            }
        }
        self.modules.insert(rel.to_owned(), module);
        self.save(rel);
    }

    /// Add a line to about half of the functions, some with a comment, and change the blanks
    /// before the comments they have.
    fn touch_functions(&mut self) {
        for (rel, mut module) in self.modules.clone() {
            for definition in &mut module.definitions {
                let body = definition.find(":\n").unwrap() + 2;
                if !definition.starts_with("class") && self.rng.one_in(2) {
                    let added = [
                        "    print(1)\n",
                        "    print(1)  # type: ignore\n",
                        "    print(1)  # noqa\n",
                    ];
                    definition.insert_str(body, self.rng.pick(&added));
                    *definition = definition.replace("  # ", " # ");
                }
            }
            self.modules.insert(rel.clone(), module);
            self.save(&rel);
        }
    }

    fn rename(&mut self, rel: &str) {
        let to = self.free_place();
        let module = self.modules.remove(rel).unwrap();
        std::fs::remove_file(self.dir.join(rel)).unwrap();
        let (old, new) = (Self::module_name(rel), Self::module_name(&to));
        self.modules.insert(to.clone(), module);
        self.save(&to);
        if !self.rng.one_in(4) {
            let mut importers = Vec::new();
            for (path, module) in &mut self.modules {
                for (name, _) in module.imports.iter_mut().filter(|(name, _)| *name == old) {
                    name.clone_from(&new);
                    importers.push(path.clone());
                }
            }
            importers.iter().for_each(|path| self.save(path));
        }
        if self.rng.one_in(2) {
            self.edit(&to);
        }
    }

    /// One change of the working tree.
    fn change(&mut self) {
        let Some(rel) = self.some_module() else {
            return;
        };
        let path = self.dir.join(&rel);
        match self.rng.below(18) {
            0..=5 => self.edit(&rel),
            6..=8 => self.rename(&rel),
            9 => {
                self.modules.remove(&rel);
                std::fs::remove_file(path).unwrap();
            }
            10 | 11 => {
                let (place, module) = (self.free_place(), self.module());
                self.modules.insert(place.clone(), module);
                self.save(&place);
            }
            12 => {
                let copy = self.free_place();
                let module = self.modules[&rel].clone();
                self.modules.insert(copy.clone(), module);
                self.save(&copy);
            }
            13 => {
                let stub = format!("{rel}i");
                if std::fs::remove_file(self.dir.join(&stub)).is_err() {
                    self.write(
                        &stub,
                        "def wait() -> None: ...\n\n\nclass Store:\n    def save(self) -> int: ...\n",
                    );
                }
            }
            14 => {
                let marker = *self.rng.pick(&MARKERS);
                if std::fs::remove_file(self.dir.join(marker)).is_err() {
                    self.write(marker, "");
                }
            }
            15 => {
                self.modules.remove(&rel);
                self.write(&rel, "def broken(:\n");
            }
            // A link beside the module or in its place, or a change of one.
            _ => {
                let link = match (self.rng.below(3), self.links.pop()) {
                    (0, Some(link)) => {
                        std::fs::remove_file(self.dir.join(&link)).unwrap();
                        return;
                    }
                    (1, Some(link)) => link,
                    (2, _) if self.modules.len() > 1 => {
                        self.modules.remove(&rel);
                        rel
                    }
                    _ => format!("link{}.py", self.number()),
                };
                let _ = std::fs::remove_file(self.dir.join(&link));
                let mut target = self.some_module().unwrap();
                if self.rng.one_in(2) {
                    target = self.free_place();
                    self.awaited.push(target.clone());
                }
                let up = "../".repeat(link.matches('/').count());
                symlink(format!("{up}{target}"), self.dir.join(&link)).unwrap();
                self.links.push(link);
            }
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let name = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let out = Command::new("git")
        .args(name)
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// `heki` in `dir`.
fn heki(dir: &Path, args: &[&str]) -> (String, String) {
    let mut command = common::heki_command();
    let out = command.args(args).current_dir(dir).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    // `heki inspect` ends with 2 where a file does not parse, and tells of the others.
    let ends_well = match out.status.code() {
        Some(2) => args[0] == "inspect" && stderr.contains("invalid-syntax"),
        code => matches!(code, Some(0 | 1)),
    };
    assert!(ends_well, "{args:?}: {stderr}");
    (String::from_utf8_lossy(&out.stdout).into_owned(), stderr)
}

/// The reports of a check with `args`, each by its place, rule, certainty and target.
fn reports(dir: &Path, args: &[&str]) -> (BTreeSet<String>, String) {
    let shown = ["check", "--heuristic", "--output-format", "json"];
    let (stdout, stderr) = heki(dir, &[&shown[..], args].concat());
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let part = |report: &Value, key: &str| report[key].to_string();
    let named = reports.iter().map(|report| {
        ["path", "line", "column", "rule_code", "certainty", "target"]
            .map(|key| part(report, key))
            .join(" ")
    });
    (named.collect(), stderr)
}

/// The module each file of the project at `dir` defines, as `heki inspect` names it.
fn modules_of(dir: &Path) -> BTreeMap<String, String> {
    let (facts, _) = heki(dir, &["inspect", "--project"]);
    let of = |fact: Value| {
        let text = |key: &str| fact[key].as_str().unwrap().to_owned();
        (text("path"), text("module"))
    };
    (facts.lines())
        .map(|line| of(serde_json::from_str(line).unwrap()))
        .collect()
}

/// The entries of the baseline `text` under the names their files have now: `renamed` pairs the
/// paths, `base` and `now` give the modules of the two trees. A file that leaves the tests keeps
/// no entry.
fn renamed_entries(
    text: &str,
    renamed: &BTreeMap<String, String>,
    base: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> String {
    let mut modules: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (path, module) in base {
        if let Some(name) = now.get(renamed.get(path).unwrap_or(path)) {
            modules.entry(module).or_default().insert(name);
        }
    }
    let member_now = |member: &str| -> String {
        let prefixes = member.rmatch_indices('.').map(|(at, _)| &member[..at]);
        let module = prefixes.into_iter().find(|p| base.values().any(|m| m == p));
        let names = module.and_then(|module| Some((module, modules.get(module)?)));
        match names {
            Some((module, names)) if names.len() == 1 => {
                format!("{}{}", names.first().unwrap(), &member[module.len()..])
            }
            _ => member.to_owned(),
        }
    };
    let mut file: toml::Table = text.parse().unwrap();
    let in_tests = |path: &str| path.starts_with("tests/");
    file["entries"].as_array_mut().unwrap().retain(|entry| {
        let path = entry["path"].as_str().unwrap();
        let now = renamed.get(path).filter(|_| in_tests(path));
        now.is_none_or(|now| in_tests(now))
    });
    for entry in file["entries"].as_array_mut().unwrap() {
        let of = |key: &str| entry[key].as_str().unwrap().to_owned();
        let (code, path, target) = (of("rule_code"), of("path"), of("target"));
        if let Some(path) = renamed.get(&path) {
            entry["path"] = path.clone().into();
        }
        // The rules of contracts name members by their modules.
        if code.starts_with("MUT20") {
            let mut members: Vec<String> = target.split('|').map(member_now).collect();
            members.sort_unstable();
            entry["target"] = members.join("|").into();
        }
    }
    toml::to_string(&file).unwrap()
}

/// The lines the changes of a history add or modify, by the resolved path of their file.
struct AddedLines {
    dir: PathBuf,
    lines: BTreeSet<(PathBuf, u64)>,
    untracked: BTreeSet<PathBuf>,
}

impl AddedLines {
    fn since(h: &History, base: &str) -> Self {
        let dir = std::fs::canonicalize(&h.dir).unwrap();
        // A link has no lines of its own: git tells of the path it leads to. Where the file system
        // ignores case, git may spell a file as it was before.
        let file = |rel: &str| {
            let path = Some(dir.join(rel)).filter(|path| !path.is_symlink())?;
            std::fs::canonicalize(path).ok()
        };
        let args = [
            "diff",
            "-M",
            "-U0",
            "--relative",
            "--no-color",
            "--diff-filter=ACMRT",
        ];
        let diff = h.git(&[&args[..], &[base, "--", "*.py", "*.pyi"]].concat());
        let mut lines = BTreeSet::new();
        let mut current = None;
        for line in diff.lines() {
            if let Some(rel) = line.strip_prefix("+++ b/") {
                current = file(rel);
            } else if let (Some(path), Some(hunk)) = (&current, line.strip_prefix("@@ ")) {
                let now = hunk.split(['+', ' ']).nth(2).unwrap();
                let (start, count) = now.split_once(',').unwrap_or((now, "1"));
                let (start, count): (u64, u64) = (start.parse().unwrap(), count.parse().unwrap());
                lines.extend((start..start + count).map(|line| (path.clone(), line)));
            }
        }
        let untracked = h.git(&["ls-files", "--others", "--exclude-standard", "-z"]);
        let untracked = untracked.split_terminator('\0').filter_map(file).collect();
        Self {
            dir,
            lines,
            untracked,
        }
    }

    /// Whether the report starts on one of them.
    fn hold(&self, report: &str) -> bool {
        let mut parts = report.split(' ');
        let path = parts.next().unwrap().trim_matches('"');
        let line = parts.next().unwrap().parse().unwrap();
        let path = std::fs::canonicalize(self.dir.join(path)).unwrap();
        self.untracked.contains(&path) || self.lines.contains(&(path, line))
    }
}

/// The runs of one history with a cache, one after another.
struct CachedRuns {
    /// The cache folders, each with the files its runs may analyze again.
    caches: Vec<(PathBuf, Option<&'static str>)>,
    /// How often the reports of the base came from where (`hit`, `warm`, `cold`).
    ways: BTreeMap<String, usize>,
}

impl CachedRuns {
    /// What heki sets by itself, any number, and so few that some bases are analyzed whole.
    const LIMITS: [Option<&'static str>; 3] = [None, Some("none"), Some("2")];

    fn new(scratch: &Path) -> Self {
        let caches = (Self::LIMITS.into_iter().enumerate())
            .map(|(at, limit)| (scratch.join(format!("cache_{at}")), limit))
            .collect();
        Self {
            caches,
            ways: BTreeMap::new(),
        }
    }

    /// Remove the kept bases of the cache at `folder`: the packs without an analysis.
    fn forget_bases(folder: &Path) {
        let versions = std::fs::read_dir(folder).into_iter().flatten();
        let packs = (versions.map(|version| version.unwrap().path()))
            .filter(|version| version.is_dir())
            .flat_map(|version| std::fs::read_dir(version).unwrap())
            .map(|file| file.unwrap().path());
        for pack in packs.filter(|path| path.extension().is_some_and(|ext| ext == "pack")) {
            let text = std::fs::read(&pack).unwrap();
            if String::from_utf8_lossy(&text).contains("\"state\":null") {
                std::fs::remove_file(pack).unwrap();
            }
        }
    }

    /// `heki check --since <base> <args>` in `dir` prints with each cache what it does with none.
    /// The runs without a limit analyze the base each time, from every state of the project.
    fn compare(&mut self, dir: &Path, base: &str, args: &[&str]) {
        let args = [&["check", "--heuristic", "--since", base], args].concat();
        let with_none = common::output(common::heki_command().args(&args).current_dir(dir));
        for (folder, limit) in &self.caches {
            if *limit == Some("none") {
                Self::forget_bases(folder);
            }
            let mut command = common::heki_command();
            (command.args(&args).current_dir(dir))
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", folder)
                .env("HEKI_CACHE_TRACE", "1");
            if let Some(limit) = limit {
                command.env("HEKI_CACHE_REFRESH_LIMIT", limit);
            }
            let (code, stdout, stderr) = common::output(&mut command);
            let (ways, stderr): (Vec<&str>, Vec<&str>) =
                (stderr.split_inclusive('\n')).partition(|line| line.starts_with("heki cache: "));
            let printed = (code, stdout, stderr.concat());
            assert_eq!(printed, with_none, "{} {ways:?}", folder.display());
            for way in ways
                .iter()
                .filter_map(|way| way.strip_prefix("heki cache: base "))
            {
                let way = way.split_whitespace().next().unwrap().to_owned();
                *self.ways.entry(way).or_default() += 1;
            }
        }
    }
}

/// What some histories compared.
#[derive(Debug, Default)]
struct Compared {
    /// The histories, and those with a base git could tell.
    histories: usize,
    known: usize,
    /// The reports of the new tree, and those of them the base did not have.
    reports: usize,
    new: usize,
    /// [`CachedRuns::ways`].
    ways: BTreeMap<String, usize>,
}

impl Compared {
    fn and(self, other: Self) -> Self {
        let mut ways = self.ways;
        for (way, n) in other.ways {
            *ways.entry(way).or_default() += n;
        }
        Self {
            ways,
            histories: self.histories + other.histories,
            known: self.known + other.known,
            reports: self.reports + other.reports,
            new: self.new + other.new,
        }
    }
}

/// Run the history of `seed`.
fn compare(seed: usize) -> Compared {
    let scratch = common::fresh_dir(&format!("since_history_{seed}"));
    let scratch = std::fs::canonicalize(scratch).unwrap();
    // Some projects are a directory of their repository.
    let project = if seed.is_multiple_of(3) {
        "service"
    } else {
        ""
    };
    let top = scratch.join("new");
    let mut h = History {
        dir: top.join(project),
        modules: BTreeMap::new(),
        links: Vec::new(),
        awaited: Vec::new(),
        rng: Rng((seed as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
        made: 0,
    };
    std::fs::create_dir_all(&h.dir).unwrap();
    h.write("pyproject.toml", "[project]\nname = \"t\"\n");
    h.write("heki.toml", CONFIG);
    for place in PLACES {
        if !h.rng.one_in(4) {
            let module = h.module();
            h.modules.insert(place.to_owned(), module);
            h.save(place);
        }
    }
    for marker in MARKERS {
        if h.rng.one_in(3) {
            h.write(marker, "");
        }
    }
    git(&top, &["init", "-q", "-b", "main"]);
    h.git(&["add", "-A"]);
    h.git(&["commit", "-q", "-m", "first"]);
    // The base may have links, copies and files that do not parse as well.
    for _ in 0..h.rng.below(4) {
        h.change();
    }
    h.git(&["add", "-A"]);
    h.git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let base = h.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let mut cached = CachedRuns::new(&scratch);
    for _ in 0..1 + h.rng.below(4) {
        h.change();
        match h.rng.below(4) {
            0 => drop(h.git(&["add", "-A"])),
            1 => {
                h.git(&["add", "-A"]);
                h.git(&["commit", "-q", "--allow-empty", "-m", "change"]);
            }
            _ => {}
        }
        cached.compare(&h.dir, &base, &[]);
    }

    // So that most reports are in code the changes touch.
    h.touch_functions();

    // The base as a checkout of its own.
    let old = scratch.join("old");
    git(
        &top,
        &["clone", "-q", "--no-checkout", ".", old.to_str().unwrap()],
    );
    git(&old, &["checkout", "-q", &base]);
    let old = old.join(project);
    let file = |name: &str| scratch.join(name).to_str().unwrap().to_owned();
    let (of_base, of_now, recorded) = (file("base"), file("now"), file("recorded"));
    let record = ["check", "--heuristic", "--update-baseline", "--baseline"];
    heki(&old, &[&record[..], &[&of_base]].concat());
    let args = [
        "diff",
        "-M",
        "--relative",
        "--name-status",
        "-z",
        "--diff-filter=R",
    ];
    let of_python = [&base, "--", "*.py", "*.pyi"];
    let renames = h.git(&[&args[..], &of_python].concat());
    let renames: Vec<&str> = renames.split_terminator('\0').collect();
    let renamed = (renames.chunks(3))
        .map(|rename| (rename[1].to_owned(), rename[2].to_owned()))
        .collect();
    let entries = std::fs::read_to_string(&of_base).unwrap();
    let entries = renamed_entries(&entries, &renamed, &modules_of(&old), &modules_of(&h.dir));
    std::fs::write(&of_now, entries).unwrap();
    let (not_in_base, _) = reports(&h.dir, &["--baseline", &of_now]);

    let (of_tree, _) = reports(&h.dir, &[]);
    let added = AddedLines::since(&h, &base);
    let since = ["--since", &base];

    let index = std::fs::read(top.join(".git/index")).unwrap();
    let status = h.git(&["--no-optional-locks", "status", "--porcelain", "-z"]);
    let (shown, stderr) = reports(&h.dir, &since);
    let known = !stderr.contains("could not analyze the project at");
    let linked = h.git(&["diff", "--raw", &base]);
    assert!(
        known || linked.contains("\n:120000") || linked.starts_with(":120000"),
        "history {seed}: {stderr}"
    );
    let expected: BTreeSet<String> = (of_tree.iter())
        .filter(|report| {
            let new = !known || not_in_base.contains(*report);
            if report.contains("\"inline-suppression\"") {
                // A comment that heki obeys may hide a new report: it is one whatever the base had.
                added.hold(report) && (new || report.ends_with("\"# noqa\""))
            } else {
                new
            }
        })
        .cloned()
        .collect();
    assert_eq!(shown, expected, "history {seed} in {}", h.dir.display());
    cached.compare(&h.dir, &base, &[]);

    // Beside a recorded baseline that holds some of the reports, a report is new to both.
    heki(&h.dir, &[&record[..], &[&recorded]].concat());
    let entries = std::fs::read_to_string(&recorded).unwrap();
    let kept: String = (entries.lines())
        .filter(|line| !line.contains("rule_code = ") || h.rng.one_in(2))
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&recorded, kept).unwrap();
    let (not_recorded, _) = reports(&h.dir, &["--baseline", &recorded]);
    let beside = [&since[..], &["--baseline", &recorded]].concat();
    let (shown, _) = reports(&h.dir, &beside);
    let expected = &expected & &not_recorded;
    assert_eq!(shown, expected, "history {seed} beside a baseline");
    cached.compare(&h.dir, &base, &["--baseline", &recorded]);
    assert_eq!(index, std::fs::read(top.join(".git/index")).unwrap());
    let after = h.git(&["--no-optional-locks", "status", "--porcelain", "-z"]);
    assert_eq!(status, after);
    if std::env::var_os("HEKI_SINCE_KEEP").is_none() {
        std::fs::remove_dir_all(&scratch).unwrap();
    }
    Compared {
        histories: 1,
        known: usize::from(known),
        reports: of_tree.len(),
        new: of_tree.intersection(&not_in_base).count(),
        ways: cached.ways,
    }
}

#[test]
fn since_shows_what_a_check_of_a_checkout_of_the_base_does_not_have() {
    let histories = std::env::var("HEKI_SINCE_HISTORIES").map_or(22..38, |range| {
        let (first, end) = range.split_once("..").expect("`<first>..<end>`");
        first.parse().unwrap()..end.parse().unwrap()
    });
    let all = (histories.into_par_iter().map(compare)).reduce(Compared::default, Compared::and);
    eprintln!("{all:?}");
    // The histories say something: most have a base git can tell, with old and new reports.
    assert!(all.known * 10 >= all.histories * 8, "{all:?}");
    assert!(all.new * 10 >= all.reports, "{all:?}");
    assert!((all.reports - all.new) * 10 >= all.reports, "{all:?}");
    assert!(
        (all.ways.keys()).eq(["cold", "hit", "warm"].iter()),
        "{all:?}"
    );
}
