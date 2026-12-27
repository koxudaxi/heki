use super::ModuleHazardFlags as Flags;
use super::*;
use crate::analyze_module;
use heki_ast::parse_module;
use heki_env::{PythonVersion, RuntimeProfile};

const DOC: Flags = Flags::INTROSPECTS_SOURCE_OR_DOC;
const PROCESS: Flags = Flags::MUTATES_PROCESS_STATE;
const SYS: Flags = Flags::MUTATES_SYS_STATE;
const IMPORT: Flags = Flags::USES_DYNAMIC_IMPORT;
const DYNAMIC: Flags = Flags::USES_DYNAMIC_ATTR_OR_GLOBALS;
const EFFECTS: Flags = Flags::HAS_IMPORT_SIDE_EFFECTS;
const VARIES: Flags = Flags::USES_NON_DETERMINISTIC_CALLS;
const NONE: Flags = Flags(0);

fn hazards(source: &str) -> ModuleHazards {
    let module = parse_module(source).unwrap();
    let profile = RuntimeProfile::from(PythonVersion::PY315);
    analyze_module(&module, source, profile).hazards(&module)
}

/// The flags of a module without those every module has whose body calls something.
fn flags(source: &str) -> Flags {
    Flags(hazards(source).module.flags.0 & !EFFECTS.0)
}

fn open(source: &str) -> Flags {
    Flags(hazards(source).module.open.0 & !EFFECTS.0)
}

/// Each source has the flags, and none is open.
fn all_have(expected: Flags, sources: &[&str]) {
    for source in sources {
        assert_eq!((flags(source), open(source)), (expected, NONE), "{source}");
    }
}

#[test]
fn an_import_is_followed_by_whatever_name_it_has() {
    all_have(
        PROCESS,
        &[
            "from os import chdir as cd\ncd('/tmp')\n",
            "from os import chdir as cd\n",
            "import os\nos.chdir('/tmp')\n",
            "import os as o\ndef f(): o.umask(0)\n",
            "import os.path\nos.chdir('/tmp')\n",
            "import os.path as p, os as q\nq.putenv('A', 'b')\n",
            "def f():\n    import os\n    os.unsetenv('A')\n",
            "try:\n    from signal import signal\nexcept ImportError:\n    signal = None\nsignal(2, f)\n",
            "def f():\n    global os\n    import os\ndef g(): os.chdir('/')\n",
            "import os\ndef f():\n    def g(): return lambda: [os.chdir(d) for d in x]\n",
            "import os\nclass C:\n    os = 1\n    def f(self): os.chdir('/')\n",
            "import contextlib\nwith contextlib.chdir('/'): pass\n",
            "import os\ngetattr(os, 'chdir')('/')\n",
            "import os\ngetattr(os, 'environ', {})['A'] = 'b'\n",
        ],
    );
    all_have(
        VARIES,
        &[
            "import datetime\ndatetime.datetime.now()\n",
            "from datetime import datetime as dt\ndef f(): return dt.utcnow()\n",
            "from datetime import date\ndate.today()\n",
            "from random import choice\n",
            "import random\nrandom.Random(1).random()\n",
            "import uuid, time\nf(time.time, uuid.uuid4)\n",
            "from os import spawnlp, system\n",
            "import subprocess as sp\nsp.run(['ls'], stdout=sp.PIPE)\n",
            "import socket\nclass S(socket.socket): ...\n",
        ],
    );
}

#[test]
fn an_assignment_gives_another_name() {
    all_have(
        PROCESS,
        &[
            "import os\ncd = os.chdir\ndef f(): cd('/')\n",
            "import os\na = b = os\nc: object = b\nc.chdir('/')\n",
            "import os\ndef f():\n    env = os.environ\n    env['A'] = 'b'\n",
            "import os\ndef f():\n    e = os\n    def g():\n        nonlocal e\n        e.environ.clear()\n",
            // Whatever the order, and round in a circle.
            "import os\na = b\na = c\nb = a\nc = os\nb.chdir('/')\n",
            "import os\ngo = getattr(os, 'chdir')\n",
        ],
    );
    for (source, at_import) in [
        ("import os\ndef f(a, cd=os.chdir, /): cd('/')\n", PROCESS),
        ("import os\ndef f(*a, o=os): o.umask(0)\n", NONE),
        (
            "import os\nclass C:\n    o = os\n    def f(self, o=o.environ): o.clear()\n",
            NONE,
        ),
    ] {
        let found = hazards(source);
        assert_eq!(found.at_import.flags, at_import, "{source}");
        assert_eq!(found.functions[0].hazards.flags, PROCESS, "{source}");
    }
    let found = hazards("import os\ncd = os.chdir\ndef f(): cd('/')\n");
    // Giving it a name runs nothing.
    assert_eq!(found.at_import, Hazards::default());
    assert_eq!(found.functions[0].hazards.flags, PROCESS);
    // As a member of a class it is out of sight.
    let found = hazards("import os\nclass C:\n    cd = os.chdir\n    env = os.environ\n");
    assert_eq!(
        (found.at_import.flags, found.at_import.open),
        (PROCESS, PROCESS)
    );
    all_have(DYNAMIC, &["get = getattr\nget(x, y)\n"]);
    // A class body reads a name from the module until it binds one itself.
    all_have(
        PROCESS,
        &[
            "import os\nclass C:\n    os.chdir('/')\n    os = 1\n",
            "from os import chdir\nclass C:\n    chdir = chdir\n",
            // Whichever it is where the module's may still be the one read.
            "import os\nclass C:\n    os = g()\n    os.chdir('/')\n",
        ],
    );
    all_have(DYNAMIC, &["class C:\n    vars = vars\n"]);
}

#[test]
fn another_thing_of_the_same_name_does_not_count() {
    all_have(
        NONE,
        &[
            "import os\ndef f(os): os.chdir('/')\n",
            "import os\ndef f():\n    os = g()\n    os.chdir('/')\n",
            "import os\ndef f(os):\n    def g(): os.chdir('/')\n",
            "import os\nx = lambda os: os.chdir('/')\n",
            "import os\nx = lambda *a, os=1, **k: [os.chdir(d) for d in a]\n",
            "import os\nx = [os.chdir('/') for os in y]\n",
            "import os\nx = {os.chdir('/'): 1 for a, (os, *b) in y}\n",
            "import os\nx = {os.chdir('/') for [a, os] in y}\n",
            "import os\nx = list(os.chdir('/') for os in y)\n",
            "import os\nx = {(lambda: os.chdir('/')) for os in y}\n",
            "def getattr(a, b): ...\ngetattr(x, y)\n",
            "def f(eval, exec): eval(exec)\n",
            "from .os import chdir\nchdir('/')\n",
            "from mine.os import chdir\nimport mine.sys as sys\nchdir('/')\nsys.path.append('/')\n",
            "import os\nself.os.chdir('/')\nos.path.chdir('/')\n",
            "chdir('/')\nos.chdir('/')\n",
        ],
    );
    // The iterable of a comprehension is read outside of it.
    all_have(PROCESS, &["import os\nx = [1 for os in os.chdir('/')]\n"]);
    all_have(
        PROCESS,
        &["import os\ndef f(): return [os for os in y], [os.chdir(d) for d in y]\n"],
    );
    // A name bound twice counts for each.
    all_have(PROCESS, &["import os\nos = g()\ndef f(): os.chdir('/')\n"]);
}

#[test]
fn text_and_code_that_does_not_run_do_not_count() {
    all_have(
        NONE,
        &[
            "# doctest, __doc__, os.chdir\n\"\"\"doctest and inspect.getsource\"\"\"\nx = 'os.chdir'\n",
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from os import chdir\n    cd = chdir\n    from random import *\n    chdir('/')\ndef f(): choice()\n",
            "import os\nif __name__ == '__main__':\n    from random import choice\n    os.chdir('/')\n",
        ],
    );
    assert_eq!(
        hazards("if __name__ == '__main__': main()\n"),
        ModuleHazards::default()
    );
}

#[test]
fn a_change_of_what_the_process_shares_counts() {
    for (held, flag) in [
        ("os.environ", PROCESS),
        ("sys.modules", SYS),
        ("sys.path", SYS),
    ] {
        let import = "import os, sys\n";
        for change in [
            "{}['a'] = 'b'",
            "x, {}['a'] = 'b', 1",
            "{}['a'] += 'b'",
            "del {}['a']",
            "{} |= x",
            "{} = x",
            "del {}",
            "{}[:] = []",
            "for {}[0] in x: pass",
            "{}.update(a='b')",
            "{}.pop('a')",
            "{}.setdefault('a', 'b')",
            "{}.insert(0, 'a')",
            "add = {}.append",
            "f({}.__setitem__)",
        ] {
            let source = format!("{import}def f():\n    {}\n", change.replace("{}", held));
            assert_eq!((flags(&source), open(&source)), (flag, NONE), "{source}");
        }
        for look in [
            "{}['a']",
            "{}.get('a')",
            "{}.copy()",
            "'a' in {}",
            "{} == x",
            "{} + x",
            "[a for a in {}]",
            "{**x, **{}}",
            "f(*{})",
            "f'{{}}'",
            "len({}), dict({}), sorted({}), isinstance({}, dict)",
            "x = {}",
            "{}['a'].b = 1",
        ] {
            let source = format!("{import}def f():\n    {}\n", look.replace("{}", held));
            assert_eq!((flags(&source), open(&source)), (NONE, NONE), "{source}");
        }
        for handed in [
            "f({})",
            "f(a={})",
            "return {}",
            "x.a = {}",
            "x = {} or {}",
            "f([{}])",
            "f(lambda: {})",
            "print(f({}))",
            "yield {'a': {}}",
        ] {
            let source = format!("{import}def f():\n    {}\n", handed.replace("{}", held));
            assert_eq!((flags(&source), open(&source)), (NONE, flag), "{source}");
        }
    }
    all_have(
        PROCESS,
        &[
            "from os import environ as e\ne['X'] = '1'\n",
            "from os import environ\nenviron |= {}\n",
        ],
    );
    all_have(
        SYS,
        &[
            "import sys as _s\n_s.modules['a'] = x\n",
            "import sys\nsys.stdout = x\n",
            "from sys import path\npath.append('a')\n",
            "import sys\nwith f() as sys.stdin: pass\n",
        ],
    );
    all_have(
        NONE,
        &[
            "import sys\nsys.exit(sys.version.split())\nsys.stdout.write('a')\nf(sys.stderr)\n",
            "import os\nos.sep = '/'\nos.getcwd()\n",
        ],
    );
}

#[test]
fn what_is_only_compared_or_noted_does_not_count() {
    all_have(
        NONE,
        &[
            "import os\nx is os.chdir\n",
            "import datetime\ndef f(a: datetime.datetime, *b: datetime.date) -> list[datetime.datetime | None]: ...\n",
            "import random\nx: random.Random\nclass C:\n    y: dict[str, random.Random]\n",
            "import random\ntype A[T: random.Random] = list[random.Random]\n",
            "import random\ndef f[T: random.Random](): ...\nclass C[T = random.Random]: ...\n",
            "import socket, subprocess\ntry: f(socket.AF_INET, subprocess.PIPE)\nexcept (socket.timeout, subprocess.CalledProcessError): ...\n",
            "import os\ndef f():\n    x: g(os.chdir)\n",
            "from __future__ import annotations\nimport os\nx: g(os.chdir)\ndef f(a: g(os.chdir)): ...\n",
            "import datetime\nisinstance(x, datetime.datetime)\n",
        ],
    );
    // What an annotation calls runs, at once or when it is asked for.
    let found = hazards("import time\nx: Annotated[int, f(time.time)]\n");
    assert_eq!((found.module.flags, found.module.open), (VARIES, EFFECTS));
}

#[test]
fn a_module_handed_on_is_open() {
    for (source, expected) in [
        (
            "import os\npatch(os, 'getcwd')\n",
            Flags(PROCESS.0 | VARIES.0),
        ),
        ("import sys\nx = [sys]\n", SYS),
        (
            "from datetime import datetime\nx = Field(datetime)\n",
            VARIES,
        ),
        (
            "import os\nx = getattr(os, name)\n",
            Flags(PROCESS.0 | VARIES.0),
        ),
        ("import os\nhasattr(os, 'fork')\n", NONE),
        ("import json\nf(json)\n", NONE),
    ] {
        assert_eq!(open(source), expected, "{source}");
    }
}

#[test]
fn a_name_of_a_star_import_is_open() {
    for (source, expected) in [
        ("from os import *\nchdir('/')\n", PROCESS),
        ("from os import *\nenviron['a'] = 'b'\n", PROCESS),
        ("from random import *\nchoice(x)\n", VARIES),
        ("from .helpers import *\nchdir('/')\n", PROCESS),
        ("from helpers import *\ndef f(): os.chdir('/')\n", PROCESS),
        ("from helpers import *\ncd = os.chdir\n", PROCESS),
        ("from helpers import *\nchdir = 1\nf(chdir)\n", NONE),
        ("from helpers import *\ndef f(chdir): chdir('/')\n", NONE),
        ("from os import *\nlen(x)\ngetcwd()\n", NONE),
    ] {
        assert_eq!((flags(source), open(source)), (NONE, expected), "{source}");
    }
    // What an import or `builtins` gives stays certain.
    all_have(
        PROCESS,
        &["from helpers import *\nimport os\nos.chdir('/')\n"],
    );
    all_have(DYNAMIC, &["from helpers import *\nglobals()\n"]);
}

#[test]
fn source_and_docstrings_are_read_by_these_names() {
    all_have(
        DOC,
        &[
            "from inspect import getsource as gs\n",
            "import inspect\ninspect.getsourcelines(f)\n",
            "print(__doc__)\n",
            "f.__doc__ = g.__doc__\n",
            "getattr(f, '__doc__')\n",
            "import doctest\ndoctest.testmod()\n",
            "import doctest\ndoctest.DocTestParser.parse(x)\n",
            "import linecache\nx = linecache.getline\n",
            "def f(frame): return frame.f_lineno\n",
            "f.__code__.co_firstlineno\n",
        ],
    );
    all_have(
        NONE,
        &[
            "f.__doc__ = 'a'\n__doc__ = 'b'\n",
            "import inspect\ninspect.signature(f)\n",
            "import doctest\n",
        ],
    );
}

#[test]
fn loads_and_attributes_by_a_name_the_code_does_not_show() {
    all_have(
        IMPORT,
        &[
            "__import__('a')\n",
            "import importlib\nimportlib.import_module(name)\n",
            "from importlib import import_module\nimport_module(f'a.{name}')\n",
            "from importlib import import_module\nimport_module('.a', package=name)\n",
            "from importlib import import_module\nimport_module(*names)\n",
            "from importlib import import_module\nimport_module('a', **options)\n",
            "from importlib import import_module\nload(import_module)\n",
            "import importlib.util\nimportlib.util.spec_from_file_location('a', path)\n",
            "import runpy\nrunpy.run_path('a.py')\n",
        ],
    );
    all_have(
        DYNAMIC,
        &[
            "getattr(x, name)\n",
            "getattr(*x)\n",
            "getattr(*x, 'a')\n",
            "map(getattr, x, y)\n",
            "setattr(x, 'a', 1)\n",
            "delattr(x, 'a')\n",
            "globals()['a'] = 1\n",
            "def f(): return locals(), vars()\n",
            "import builtins\nbuiltins.vars(x)\n",
            "x.__dict__.update(y)\n",
            "x.__dict__ = y\n",
            "from operator import attrgetter\nattrgetter(name)(x)\n",
        ],
    );
    all_have(
        NONE,
        &[
            "from importlib import import_module\nimport_module('a.b')\nimport_module('.c', __package__)\nimport_module(name='.c', package='a')\nimport_module('.c', package=__name__)\n",
            "getattr(x, 'a')\ngetattr(x, 'a', None)\n",
            "from operator import attrgetter\nattrgetter('a', 'b.c')\n",
        ],
    );
    // Text that runs can do anything, but only an import has effects of an import.
    let found = hazards("def f(): exec(text)\neval(text)\n");
    assert_eq!(found.functions[0].hazards.flags, DYNAMIC);
    assert_eq!(
        found.functions[0].hazards.open,
        Flags(Flags::ALL.0 & !EFFECTS.0)
    );
    assert_eq!(found.at_import.open, Flags::ALL);
}

#[test]
fn an_import_has_effects_when_it_does_more_than_bind_names() {
    for source in [
        "x = f()\n",
        "x.a = 1\n",
        "x['a'] = 1\n",
        "x.a += 1\n",
        "del x['a']\n",
        "class C:\n    x = f()\n",
        "def g(a=f()): ...\n",
        "g = lambda a=f(): a\n",
        "@app.route\ndef g(): ...\n",
        "@register\nclass C: ...\n",
        "x = [f(a) for a in b]\n",
        "if a:\n    f()\n",
        "for x.a in b: ...\n",
        "getattr(x, 'a')\n",
        "x = getattr(a, 'b', c).d\n",
        "def property(f): ...\nclass C:\n    @property\n    def g(self): ...\n",
    ] {
        assert_eq!(hazards(source).at_import.flags, EFFECTS, "{source}");
    }
    for source in [
        "import a\nfrom b import c\nX = 1\nY = [X, a.b, X + 1]\n",
        "def g(): x.a = f()\n",
        "g = lambda: f()\n",
        "class C:\n    x: int = 1\n    @property\n    def g(self): return f()\n    @staticmethod\n    def h(): ...\n",
        "class E(ValueError): ...\n",
        "from __future__ import annotations\nx: f()\n",
    ] {
        assert_eq!(hazards(source).at_import, Hazards::default(), "{source}");
    }
    // What Python calls by itself.
    for source in [
        "from a import B\nclass C(B): ...\n",
        "class C(metaclass=M): ...\n",
        "with lock: ...\n",
    ] {
        let found = hazards(source).at_import;
        assert_eq!((found.flags, found.open), (NONE, EFFECTS), "{source}");
    }
}

#[test]
fn each_function_has_its_own() {
    let source = "\
import os, sys, time

@time.time
def outer(a=os.umask(0)):
    def inner(): sys.path.append(a)
    class Local:
        def method(self): return self.__dict__

class Shop:
    class Till:
        async def run(self): os.chdir('/')
    key = lambda self: time.time()
    def nothing(self): return 1

def hands(): return os.environ
";
    let found = hazards(source);
    let functions: Vec<_> = (found.functions.iter())
        .map(|f| {
            let text = &source[f.span.start as usize..f.span.end as usize];
            let head = text.lines().next().unwrap();
            (f.qualname.as_str(), head, f.hazards.flags, f.hazards.open)
        })
        .collect();
    assert_eq!(
        functions,
        [
            ("outer", "@time.time", SYS | DYNAMIC, NONE),
            (
                "Shop.Till.run",
                "async def run(self): os.chdir('/')",
                PROCESS,
                NONE
            ),
            ("Shop.<lambda>", "lambda self: time.time()", VARIES, NONE),
            ("hands", "def hands(): return os.environ", NONE, PROCESS),
        ]
    );
    assert_eq!(found.at_import.flags, EFFECTS | VARIES | PROCESS);
    let all = EFFECTS | VARIES | PROCESS | SYS | DYNAMIC;
    assert_eq!((found.module.flags, found.module.open), (all, PROCESS));
    assert!(found.functions[3].hazards.may(PROCESS | SYS));
    assert!(!found.functions[3].hazards.may(SYS));
}

/// The answer in the form a caller keeps.
#[test]
fn an_answer_can_be_saved() {
    let found = hazards("import os\ndef f(): os.chdir(os.environ)\nexec(x)\n");
    let saved = serde_json::to_string(&found).unwrap();
    assert_eq!(
        serde_json::from_str::<ModuleHazards>(&saved).unwrap(),
        found
    );
    let one = r#"{"flags":["mutates_process_state"],"open":["mutates_process_state"]}"#;
    assert!(saved.contains(one), "{saved}");
    // A flag of another version, and an answer without what heki cannot tell, are no answers.
    let refused = |text: &str| {
        serde_json::from_str::<Hazards>(text)
            .unwrap_err()
            .to_string()
    };
    let error = refused(r#"{"flags":["opens_a_door"],"open":[]}"#);
    assert!(error.starts_with("unknown flag `opens_a_door`"), "{error}");
    let error = refused(r#"{"flags":[]}"#);
    assert!(error.starts_with("missing field `open`"), "{error}");
    assert!(!Flags::ALL.is_empty() && Flags::ALL.contains(PROCESS | SYS));
    assert_eq!(Flags::ALL.names().count(), 7);
}
