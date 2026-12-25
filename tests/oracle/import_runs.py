"""Checks a program of an import rule (`IMP102`, `IMP104`, `IMP201`, `IMP302`) from `premise_generator.py`.

The claims are the reports heki gives with no premise open (`heki dump-open-premises`): the
reports of the exact tier, also while the rule's tier is capped at heuristic (`claims_of`). Each is checked by
the import it is about, in a fresh interpreter without its site-packages (`python -I -S`): a
distribution installed there would provide a module the program's installation lacks:

- `IMP102`: each module the report names is imported first, from the directories heki derives
  the names from (`roots`), and has to raise the `ImportError` of a partially initialized module
  at the reported statement (`checkers.check_imp102`). A `.pyx` file of the project is built
  before the run to a module without source beside it, as a compiled extension is: heki does
  not read it, Python imports it.
- `IMP104`: the project's wheel is built with its own build backend (`uv build`, or `pip wheel`
  without `uv`) and unpacked into a directory alone on `sys.path`. Importing the reported module
  from there has to raise `ModuleNotFoundError` for the development module at the reported
  import (`checkers.check_missing_module`).
- `IMP201`: importing the reported module has to load the module the contract forbids
  (`checkers.check_imp201`).
- `IMP302`: the wheel is built and unpacked as for `IMP104`, and stand-ins for the distributions
  the project's dependencies install lie beside it. Importing the module the report names has to
  raise `ModuleNotFoundError` for the extra's module at the reported import
  (`checkers.check_imp302`).

The program's own entry is run too: whether it fails as the program was built (`fails_at`) is
counted per premise, so a stripped premise whose program still fails shows in the summary.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import zipfile

import checkers
import driver
import generator

# Run in a fresh interpreter with a JSON list `[paths, module, base]`: imports `module` with
# `paths` first on `sys.path` and prints the outcome: the error, its message, the module a
# `ModuleNotFoundError` names, and the innermost frame of a file below `base` (relative to it).
RUNNER = r"""
import importlib, json, sys

paths, module, base = json.loads(sys.argv[1])
sys.path[:0] = paths
outcome = {"error": None}
try:
    importlib.import_module(module)
    outcome["loaded"] = sorted(sys.modules)
except BaseException as error:
    tb, where = error.__traceback__, None
    while tb is not None:
        filename = tb.tb_frame.f_code.co_filename
        if filename.startswith(base + "/"):
            where = [filename[len(base) + 1:], tb.tb_lineno]
        tb = tb.tb_next
    outcome = {"error": type(error).__name__, "message": str(error), "name": getattr(error, "name", None), "where": where, "loaded": sorted(sys.modules)}
print(json.dumps(outcome))
"""

# Builds each file given to a module without source beside it (`x.pyx` to `x.pyc`).
COMPILER = r"""
import py_compile, sys

for source in sys.argv[1:]:
    py_compile.compile(source, cfile=source[: -len(".pyx")] + ".pyc", doraise=True)
"""

BUILD_TIMEOUT = 300


class RunError(Exception):
    pass


def check_project(root, tools, meta):
    """Everything the oracle finds in one program of an import rule, as `driver.check_project`
    returns it."""
    out = {
        "reports": {},
        "checked": {},
        "refutations": [],
        "violations": [],
        "departures": [],
        "premise": None,
        "unrecorded": [],
        "recorded_checked": 0,
        "unmapped": [],
        "errors": [],
        "runs": {"total": 0, "timeout": 0, "bad-input": 0, "monitor-error": 0},
    }
    premise, spec = meta["premise"], meta["imports"]
    rule = premise["rule"]
    try:
        dumped = [r for r in run_open_premises(tools, root, rule) if r["rule"] == rule]
        reports = run_check(tools, root, rule)
    except (driver.HekiError, subprocess.TimeoutExpired, json.JSONDecodeError) as exc:
        out["errors"].append(["heki", str(exc)[:2000]])
        return out
    claims = claims_of(rule, dumped, reports)
    if claims:
        out["reports"][rule] = len(claims)
    driver._check_stripped_premise(premise, claims, out)
    if premise["stripped"] is not None:
        driver._check_open_premises(premise, dumped, None, out)
    with tempfile.TemporaryDirectory(prefix="oracle-imports-") as tmp:
        try:
            runner = Runner(root, tools, spec, tmp)
        except RunError as exc:
            out["errors"].append(["build", str(exc)[:2000]])
            return out
        if runner.base is None:
            return out
        own = runner.run(spec["entry"], out)
        if own is not None:
            out["premise"]["fails"] = own["error"] is not None
            if (own.get("where") if own["error"] else None) != spec["fails_at"]:
                outcome = checkers._import_outcome(own)
                out["errors"].append(["program", f"importing {spec['entry']} {outcome}, built to fail at {spec['fails_at']}"])
        for report in claims:
            claim = _claim(rule, report, spec)
            runs = [runner.run(module, out) for module in claim["modules"]]
            result = checkers.check(claim, [r for r in runs if r is not None])
            out["checked"][rule] = out["checked"].get(rule, 0) + result["checked"]
            for finding in result["refutations"]:
                out["refutations"].append(driver._with_report(finding, claim, {claim["id"]: report}))
    return out


def claims_of(rule, dumped, reports):
    """The `reports` of `heki check` that the program's runs check: those `dumped` with no premise
    open. `IMP201` gives one place a report per module the import leads to, which only the tier of
    each report tells apart, and the rule is not capped: its claims are its exact reports."""
    if rule == "IMP201":
        return [r for r in reports if r["certainty"] == "exact"]
    checked = {(r["path"], r["line"], r["column"]): r for r in reports}
    established = [(r["path"], r["line"], r["column"]) for r in dumped if not r["open_premises"]]
    return [checked[at] for at in established if at in checked]


def _claim(rule, report, spec):
    """The claim of `report` and the modules its run imports."""
    claim = {"id": f"{report['path']}:{report['line']}", "rule": rule, "path": report["path"], "line": report["line"]}
    if rule == "IMP102":
        claim["entries"] = named_entries(report["message"])
        claim["modules"] = claim["entries"]
        return claim
    if rule == "IMP201":
        module = report["path"].removesuffix(".py").replace("/", ".").removesuffix(".__init__")
        target = report["target"]
        project_modules = set(spec.get("project_modules") or ())
        parent = target.rsplit(".", 1)[0] if "." in target else None
        is_name = bool(parent and target not in project_modules and parent in project_modules)
        claim.update(target=target, module=module, is_name=is_name, modules=[module])
        return claim
    installed = report["path"].removeprefix(spec["source_root"] + "/") if spec["source_root"] else report["path"]
    module = installed.removesuffix(".py").replace("/", ".").removesuffix(".__init__")
    target = report["target"]
    if rule == "IMP302":
        # The target of the report is the distribution.
        target = report["message"].split(" imports `", 1)[1].split("`")[0]
        module = report["message"].split("`import ", 1)[1].split("`")[0]
    claim.update(target=target, module=module, at=[installed, report["line"]], modules=[module])
    return claim


def named_entries(message):
    """The modules an `IMP102` message says fail imported first (its "importing ..." clause);
    past the ones it names, it counts the others, which are not checked."""
    named = message.split(": importing ", 1)[1].split(" while no module")[0]
    return named.split("`")[1::2]


class Runner:
    """The program, made ready to run in `tmp`: the project copied with its `.pyx` files built
    (`IMP102`), or the wheel the project builds unpacked with its stand-ins (`IMP104`, `IMP302`). `base` is None when the
    project builds no distribution."""

    def __init__(self, root, tools, spec, tmp):
        self.tools = tools
        self.cwd = os.path.join(tmp, "cwd")
        os.makedirs(self.cwd)
        self.outcomes = {}
        copy = os.path.join(tmp, "project")
        shutil.copytree(root, copy, ignore=shutil.ignore_patterns("oracle.json", "heki.toml", ".*"))
        if spec["roots"] is not None:
            self.base = copy
            self.paths = [os.path.join(copy, r) if r else copy for r in spec["roots"]]
            self._build_extensions(copy)
        elif spec["builds"]:
            self.base = os.path.join(tmp, "site")
            self.paths = [self.base]
            self._install(copy, os.path.join(tmp, "dist"))
            # A fixture recorded for a rule that installs nothing beside the package has no entry.
            generator.write_files(self.base, spec.get("installs", {}))
        else:
            self.base = None

    def _build_extensions(self, copy):
        sources = [
            os.path.join(folder, name)
            for folder, _dirs, names in os.walk(copy)
            for name in names
            if name.endswith(".pyx")
        ]
        if sources:
            _run([self.tools.python, "-I", "-c", COMPILER, *sources], self.cwd, 60)

    def _install(self, copy, dist):
        if shutil.which("uv"):
            command = ["uv", "build", "--wheel", "--quiet", "--out-dir", dist, "--python", self.tools.python, copy]
        else:
            command = [self.tools.python, "-m", "pip", "wheel", "--no-deps", "--quiet", "--wheel-dir", dist, copy]
        _run(command, self.cwd, BUILD_TIMEOUT)
        wheels = [name for name in os.listdir(dist) if name.endswith(".whl")]
        if len(wheels) != 1:
            raise RunError(f"the build gave {wheels}")
        with zipfile.ZipFile(os.path.join(dist, wheels[0])) as wheel:
            wheel.extractall(self.base)

    def run(self, module, out):
        """The outcome of importing `module` first in a fresh interpreter; None when the run
        failed, recorded in `out`."""
        if module in self.outcomes:
            return self.outcomes[module]
        out["runs"]["total"] += 1
        argument = json.dumps([self.paths, module, self.base])
        try:
            proc = subprocess.run(
                [self.tools.python, "-I", "-S", "-c", RUNNER, argument],
                cwd=self.cwd,
                capture_output=True,
                text=True,
                timeout=30 + self.tools.run_timeout,
                env=driver._env(),
            )
            outcome = json.loads(proc.stdout)
        except subprocess.TimeoutExpired:
            out["runs"]["timeout"] += 1
            out["errors"].append(["import-timeout", module, ""])
            outcome = None
        except json.JSONDecodeError:
            out["errors"].append(["import-crash", module, proc.stderr[-2000:]])
            outcome = None
        if outcome is not None:
            outcome["entry"] = module
        self.outcomes[module] = outcome
        return outcome


def _run(command, cwd, timeout):
    try:
        proc = subprocess.run(command, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=driver._env())
    except subprocess.TimeoutExpired as exc:
        raise RunError(f"{command[0]} timed out") from exc
    if proc.returncode != 0:
        raise RunError(f"{' '.join(command[:3])} exited with {proc.returncode}: {proc.stderr[-1500:]}")


def run_open_premises(tools, root, rule):
    """The reports of `rule` `heki dump-open-premises` prints for the whole project."""
    return driver.run_open_premises(tools, root, rule, path=".")


def run_check(tools, root, rule):
    """The reports of `rule` `heki check` prints for the whole project, heuristic ones too."""
    return driver.run_heki(tools, root, "--extend-select", rule, "--heuristic", path=".")
