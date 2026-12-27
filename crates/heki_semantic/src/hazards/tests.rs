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
const SHARED: Flags = Flags::MUTATES_SHARED_STATE;
const PATCHES: Flags = Flags::PATCHES_OBJECTS;
const NONE: Flags = Flags(0);

fn hazards(source: &str) -> ModuleHazards {
    let module = parse_module(source).unwrap();
    let profile = RuntimeProfile::from(PythonVersion::PY315);
    let lines = LineIndex::from_source(source);
    analyze_module(&module, source, profile).module_hazards(&module, &lines)
}

/// The flags of a module without those that say less: a body that calls something has one, and a
/// change of `os.environ` in a function the other.
fn flags(source: &str) -> Flags {
    Flags(hazards(source).module.flags.0 & !(EFFECTS | SHARED).0)
}

fn open(source: &str) -> Flags {
    Flags(hazards(source).module.open.0 & !(EFFECTS | SHARED).0)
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
            "import os, builtins as b\nb.getattr(os, 'chdir')('/')\n",
            "import os\nfrom builtins import getattr as read\ngo = read(os, 'chdir')\n",
            // The class body reads the module's `read` until it binds its own.
            "import os\nfrom builtins import getattr as read\nclass C:\n    def f(self, cd=read(os, 'chdir')): cd('/')\n    from builtins import getattr as read\n",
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
            "import os\nread = getattr\nenv = read(os, 'environ')\ndef f(): env.clear()\n",
            "import os, builtins as b\nenv = again(os, 'environ')\nagain = read(b, 'getattr')\nread = getattr\ndef f(): env.clear()\n",
        ],
    );
    // A method of `os.environ` changes nothing before the call.
    for source in [
        "import os\nclear = os.environ.clear\ndef f(): clear()\n",
        "from os import environ\ne = environ\nput = e.update\ndef f(): put(A='b')\n",
    ] {
        let found = hazards(source);
        assert_eq!(found.at_import, Hazards::default(), "{source}");
        assert_eq!(found.functions[0].hazards.flags, PROCESS, "{source}");
    }
    let found = hazards("import sys\nadd = sys.path.append\nlook = sys.path.index\nlook('a')\n");
    assert_eq!(
        (found.at_import.flags, found.module.flags),
        (EFFECTS, SYS | EFFECTS)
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
            "import os\nf = lambda a: ((os := a), os.chdir('/'))\n",
            "import os\nf = lambda a: [[os.chdir('/') for b in (os := a)] for c in a]\n",
        ],
    );
    // What a lambda inside, or a default, binds is not the lambda's own.
    all_have(
        PROCESS,
        &[
            "import os\nf = lambda: (lambda: (os := 1), os.chdir('/'))\n",
            "import os\nf = lambda a=(lambda: (os := 1)): os.chdir('/')\n",
        ],
    );
    all_have(
        NONE,
        &["import os\nf = lambda: (lambda a=(os := g): a, os.chdir('/'))\n"],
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

/// Python mangles a private name inside a class, wherever it is bound.
#[test]
fn a_private_name_is_the_one_of_its_class() {
    all_have(
        PROCESS,
        &[
            "class C:\n    def f(self):\n        import os as __os\n        __os.chdir('/')\n",
            "class C:\n    import os as __os\n    __os.chdir('/')\n",
            "import os\nclass C:\n    def f(self, __cd=os.chdir): __cd('/')\n",
            "import os\nclass C:\n    def f(self):\n        __e = os.environ\n        def g(): __e.clear()\n",
            "import os as _C__os\nclass C:\n    def f(self): __os.chdir('/')\n",
            "class C:\n    def f(self):\n        global __os\n        import os as __os\n    def g(self): __os.chdir('/')\n",
            "import os as __os\ndef f(): __os.chdir('/')\n",
            "import os as __os\nclass _:\n    def f(self): __os.chdir('/')\n",
        ],
    );
    let elsewhere = "import os as __os\nclass C:\n    def f(self): __os.chdir('/')\n";
    assert_eq!(hazards(elsewhere).functions, []);
    all_have(
        NONE,
        &["import os as _C__os\nclass C:\n    def f(self, __os): __os.chdir('/')\n"],
    );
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
    // What only such code binds leaves the name to a builtin or a star import.
    let typing = "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from a import";
    let source = format!("from os import *\n{typing} chdir\nchdir('/')\ngo = chdir\n");
    assert_eq!((flags(&source), open(&source)), (NONE, PROCESS));
    all_have(DYNAMIC, &[&format!("{typing} vars\nvars(x)\n")]);
    // It may also be bound by code that runs: then it need not be the builtin.
    let source = format!(
        "import os\n{typing} sorted\nelse:\n    from b import sorted\nsorted(os.environ)\n"
    );
    assert_eq!((flags(&source), open(&source)), (NONE, PROCESS));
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
            "sorted(x, key={}.pop)",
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
            "if {}: pass\n    elif not {}: pass",
            "while {}: pass",
            "assert {} and x, 'a'",
            "x = 1 if {} or x else 2",
            "len({} or x), len({} if x else x)",
            "[a for a in x if {}]",
            "x = {}.get",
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
            "f({} if x else 1)",
            "({} or x).clear()",
            "({} if x else x)['a'] = 1",
            "if f({}): pass",
            "assert x, {}",
            "dict(a={})",
            "sorted([{}])",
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
            "import sys\nsys.CUSTOM = 1\n",
            "import sys\nsys.settrace = None\n",
            "import sys\ndel sys.last_exc\n",
            "import sys\nsys.float_repr_style += 'a'\n",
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
            "__doc__ += 'a'\n",
            "f.__doc__ += 'a'\n",
            "from builtins import getattr as read\nread(f, '__doc__')\n",
            "import inspect\ndef f(items): return sorted(items, key=inspect.getsource)\n",
        ],
    );
    all_have(
        NONE,
        &[
            "f.__doc__ = 'a'\n__doc__ = 'b'\n",
            "def f(getattr): getattr(a, '__doc__')\n",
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
            "from importlib import import_module\ndef f(__package__): import_module('.a', __package__)\n",
            "from importlib import import_module\n__name__ = 'b'\nimport_module('.a', package=__name__)\n",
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
            "from operator import methodcaller\nmethodcaller(name, 'a')\n",
            "from operator import methodcaller\nmethodcaller(*x)\n",
        ],
    );
    all_have(
        NONE,
        &[
            "from importlib import import_module\nimport_module('a.b')\nimport_module('.c', __package__)\nimport_module(name='.c', package='a')\nimport_module('.c', package=__name__)\n",
            "getattr(x, 'a')\ngetattr(x, 'a', None)\n",
            "from operator import attrgetter\nattrgetter('a', 'b.c')\n",
            "from operator import methodcaller\nmethodcaller('startswith', prefix, a=b)\n",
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
    // Without a value Python only evaluates what the target is a part of.
    for (source, expected) in [
        ("import time\ncache[time.time()]: int\n", EFFECTS | VARIES),
        ("import time\nf(time.time()).a: int\n", EFFECTS | VARIES),
        ("import os\nos.environ['a']: str\nx.a: int\n", NONE),
    ] {
        assert_eq!(hazards(source).at_import.flags, expected, "{source}");
        assert_eq!(hazards(source).at_import.open, NONE, "{source}");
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
from unittest.mock import patch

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

@patch('shop.open')
class TestTill:
    @patch('shop.shut')
    def test_run(self, shut): run = lambda: 1
";
    let found = hazards(source);
    let functions: Vec<_> = (found.functions.iter())
        .map(|f| {
            let text = &source[f.span.start as usize..f.span.end as usize];
            let head = text.lines().next().unwrap();
            (f.qualname.as_str(), head, f.def_line, f.hazards)
        })
        .collect();
    let told = |flags: Flags, open: Flags| Hazards { flags, open };
    assert_eq!(
        functions,
        [
            ("outer", "@time.time", 5, told(SYS | DYNAMIC, SHARED)),
            (
                "Shop.Till.run",
                "async def run(self): os.chdir('/')",
                12,
                told(PROCESS, NONE)
            ),
            (
                "Shop.<lambda>",
                "lambda self: time.time()",
                13,
                told(VARIES, NONE)
            ),
            (
                "hands",
                "def hands(): return os.environ",
                16,
                told(NONE, PROCESS)
            ),
            (
                "TestTill.test_run",
                "@patch('shop.shut')",
                21,
                told(PATCHES, NONE)
            ),
        ]
    );
    assert_eq!(found.at_import.flags, EFFECTS | VARIES | PROCESS | PATCHES);
    let all = EFFECTS | VARIES | PROCESS | SYS | DYNAMIC | PATCHES;
    let open = PROCESS | SHARED;
    assert_eq!((found.module.flags, found.module.open), (all, open));
    assert!(found.functions[3].hazards.may(PROCESS | SYS));
    assert!(!found.functions[3].hazards.may(SYS));
    let stateful: Vec<_> = found.functions.iter().map(|f| f.is_stateful()).collect();
    assert_eq!(stateful, [true, true, false, true, true]);
    assert!(found.requires_declaration_order());
}

/// What the functions of a module with these lines above change that others see: certain, open.
fn shared(source: &str) -> (bool, bool) {
    let above = "\
import helpers, os.path
from helpers import CONFIG as config, build
CACHE = {}
ROWS: list = [{}]
KINDS = collections.defaultdict(list)
LIMIT = 3
client = build()
class Shop:
    count = 0
";
    let found = hazards(&format!("{above}{source}"));
    let has = |flags: Flags| flags.contains(SHARED);
    assert!(
        !has(found.at_import.flags | found.at_import.open),
        "{source}"
    );
    (has(found.module.flags), has(found.module.open))
}

#[test]
fn a_change_of_what_others_reach_through_a_module_counts() {
    for source in [
        "def f():\n    global LIMIT\n    LIMIT += 1\n",
        "def f():\n    global LIMIT\n    for LIMIT in range(3): ...\n",
        "def f():\n    global LIMIT\n    del LIMIT\n",
        "def f():\n    global LIMIT\n    return [LIMIT := x for x in y]\n",
        "def f():\n    class C:\n        global LIMIT\n        LIMIT = 4\n",
        "def f(): CACHE['a'] = 1\n",
        "def f(): del CACHE['a']['b'].c[0]\n",
        "def f(): CACHE['a'] += 1\n",
        "def f(): CACHE.update(a=1)\n",
        "def f(): ROWS[0].clear()\n",
        "def f(): getattr(ROWS, 'append')(1)\n",
        "def f(): list(map(ROWS.append, x))\n",
        "def f(): KINDS['a'].append(1)\n",
        "def f(): Shop.count += 1\n",
        "def f(): f.calls = 1\n",
        "def f(): client.headers['a'] = 'b'\n",
        "def f(): helpers.LIMIT = 1\n",
        "def f(): helpers.shop.till['a'] = 1\n",
        "def f(): config['a'] = 1\n",
        "def f(): helpers.__dict__['a'] = 1\n",
        "def f(): os.path.sep = '|'\n",
        "def f():\n    for ROWS[0] in x: ...\n",
        "def f():\n    with a as Shop.count: ...\n",
        "def f():\n    def g(): CACHE['a'] = 1\n",
        "class C:\n    def f(self, x=1): CACHE[x] = 1\n",
        "f = lambda: CACHE.pop('a')\n",
    ] {
        assert_eq!(shared(source), (true, false), "{source}");
    }
}

#[test]
fn state_that_may_be_the_one_of_a_module_is_open() {
    for source in [
        // Another name for it, or for a part of it.
        "def f():\n    c = CACHE\n    c['a'] = 1\n",
        "def f():\n    c = CACHE['a']\n    c.append(1)\n",
        "def f():\n    c = d = helpers.shop\n    d.count = 1\n",
        "def f():\n    for i, row in ROWS: row['a'] = 1\n",
        "def f():\n    for row in CACHE.values(): row['a'] = 1\n",
        "def f(c=CACHE): c['a'] = 1\n",
        "def f():\n    import helpers as h\n    h.LIMIT = 1\n",
        "from helpers import *\ndef f(): SETTINGS['a'] = 1\n",
        // Another name for what changes it.
        "push = ROWS.append\ndef f(): push(1)\n",
        "push = put = ROWS[0].append\ndef f(): return map(put, x)\n",
        "def f(push=helpers.rows.append): push(1)\n",
        "def f():\n    push = CACHE.update\n    more = push\n    more(a=1)\n",
        "put = setattr\ndef f(): put(helpers, 'x', 1)\n",
        "import builtins\ndef f(): builtins.setattr(helpers, 'x', 1)\n",
        "from builtins import next as after\ndef f(): after(client)\n",
        // Other code gets it and may change it.
        "def f(): build(CACHE)\n",
        "def f(): return CACHE\n",
        "def f(): c = CACHE or {}\n",
        "def f():\n    c = ROWS\n    build(c)\n",
        // The name of the method alone tells it.
        "def f(): client.add(1)\n",
        "made = build()()\ndef f(): made.append(1)\n",
        "def f(): config.names.sort()\n",
        "def f(): CACHE.get('a').append(1)\n",
        "def f(): CACHE.get('a')[0].setdefault('b', []).append(1)\n",
        // Nobody would see the change of a new object.
        "def f(): build()['a'] = 1\n",
        "def f(): type(self).count = 1\n",
        "def f(): setattr(helpers, x, 1)\n",
        "def f(): next(client)\n",
        "def f(): vars(helpers)['a'] = 1\n",
        "def f(): globals()['a'] = 1\n",
        "def f(): exec(x)\n",
    ] {
        assert_eq!(shared(source), (false, true), "{source}");
    }
}

#[test]
fn state_of_a_call_or_only_read_does_not_count() {
    for source in [
        "def f():\n    c = {}\n    c['a'] = 1\n    c.update(CACHE['a'])\n",
        "def f(CACHE): CACHE['a'] = 1\n",
        "def f(self): self.rows.append(1)\n",
        "def f():\n    n = 0\n    def g():\n        nonlocal n\n        n += 1\n    return g\n",
        "def f(): return [CACHE.append(1) for CACHE in x]\n",
        "def f(): return CACHE['a'], len(ROWS), LIMIT, ROWS == x, helpers.LIMIT\n",
        "def f(): build(config, LIMIT, client, Shop, helpers.CONFIG)\n",
        "def f():\n    for row in ROWS: print(row)\n",
        "push = ROWS.append\ndef f():\n    push = x.append\n    push(1)\n",
        "push = ROWS.append\ndef f():\n    take = push\n    return ROWS.count(1)\n",
        "put = setattr\ndef f(x): put(x, 'a', 1)\n",
        "def f():\n    global LIMIT\n    return LIMIT\n",
        "def f(): return next(iter(x)), build().add(1)\n",
        "def f(x): (x or {}).get('a').add(1)\n",
        "def f(x: CACHE.pop('a')): ...\n",
        "CACHE['a'] = 1\nROWS.append(2)\nhelpers.LIMIT = 1\nbuild(CACHE)\n",
        "class C:\n    global LIMIT\n    LIMIT = 1\n    CACHE['a'] = 1\n",
    ] {
        assert_eq!(shared(source), (false, false), "{source}");
    }
}

#[test]
fn a_patch_counts_to_what_runs_under_it() {
    all_have(
        PATCHES,
        &[
            "from unittest import mock\ndef f():\n    with mock.patch('a.b'): ...\n",
            "import unittest.mock\ndef f(): unittest.mock.patch.object(a, 'b').start()\n",
            "from unittest.mock import patch as p\n@p.dict(a)\ndef f(): ...\n",
            "from unittest.mock import patch\nreplace = patch.object\n@replace(a, 'b')\ndef f(): ...\n",
        ],
    );
    let found =
        hazards("from unittest.mock import patch\n@patch('a')\ndef f(): ...\ndef g(): ...\n");
    assert_eq!(found.functions.len(), 1);
    assert!(found.functions[0].is_stateful() && !found.requires_declaration_order());
}

/// `start` leaves the patch in place when the function returns.
#[test]
fn a_patch_ends_only_with_a_statement_or_a_function() {
    let above = "from unittest import mock\nfrom unittest.mock import patch\n";
    for (source, lasts, functions) in [
        (
            "def f():\n    with patch('a.b') as b, x, patch.dict(c): ...\n",
            false,
            1,
        ),
        (
            "async def f():\n    async with mock.patch('a.b'): ...\n",
            false,
            1,
        ),
        (
            "@patch('a.b')\nclass C:\n    @mock.patch.object(a, 'b')\n    def f(self, b, c): ...\n",
            false,
            1,
        ),
        (
            "replace = patch.object\n@replace(a, 'b')\ndef f(): ...\n",
            false,
            1,
        ),
        ("def f(): patch('a.b').start()\n", true, 1),
        (
            "class C:\n    def setUp(self):\n        self.p = mock.patch('a.b')\n        self.p.start()\n",
            true,
            1,
        ),
        (
            "def f(self):\n    p = patch.dict(a)\n    self.b = p.start()\n",
            true,
            1,
        ),
        ("def f(self): self.enterContext(patch('a.b'))\n", true, 1),
        (
            "replace = patch.object\ndef f(): replace(a, 'b').start()\n",
            true,
            1,
        ),
        ("def f():\n    with a(patch('a.b').start()): ...\n", true, 1),
        // What starts it is not told, that the module makes it is.
        ("p = patch('a.b')\ndef f(): p.start()\n", true, 0),
        (
            "class C:\n    p = patch('a.b')\n    def f(self): self.p.start()\n",
            true,
            0,
        ),
    ] {
        let found = hazards(&format!("{above}{source}"));
        assert_eq!(found.requires_declaration_order(), lasts, "{source}");
        let stateful = found.functions.iter().filter(|f| f.is_stateful()).count();
        assert_eq!(stateful, functions, "{source}");
        let shared: Vec<_> = (found.functions.iter())
            .map(|f| (f.hazards.flags.contains(PATCHES), f.hazards.may(SHARED)))
            .collect();
        assert_eq!(shared, vec![(true, lasts); functions], "{source}");
    }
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
    assert_eq!(Flags::ALL.names().count(), 9);
}
