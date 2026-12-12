//! Differential oracle for the incremental language server (docs/lsp.md): after every step of
//! an editing session over a small multi-file project, the diagnostics the server published for
//! every file must equal a fresh `heki check --output-format json` of the same files and
//! configuration.
//!
//! The steps come in groups (`steps_*`), and each group is a test of its own (`sessions!`): a
//! session that opens every file, then runs the group's steps. A step edits and saves,
//! creates, or deletes files, or changes the configuration, the way an editor and its file
//! watcher report it (`workspace/didChangeWatchedFiles`). After it, the harness waits until the
//! server is idle ([`Lsp::settle`]: `heki/stats` reports no work in flight, and every
//! publication it counts has arrived; no sleeps) and compares, file by file, the range, code,
//! severity, certainty, message (labelled for a heuristic rule), related locations, the places of
//! its contracts, and help (the last related entry, at the diagnostic's own range) of every
//! diagnostic. A step also names diagnostics
//! the CLI must (or must not) report, so it exercises what it describes, and a step marked
//! `cutoff` must stop at the edited files (Early Cutoff). A new step is a few lines; a new group
//! is a function and a line in `sessions!`.

mod common;

use common::Project;
use common::lsp::{Lsp, uri};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

// ------------------------------------------------------------------------------------ project

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
extend-select = ["MUT101", "MUT107", "MUT108", "MUT111", "EFF107", "MUT112", "MUT113", "EFF109", "EFF110", "EFF112", "EFF114", "EFF115", "EFF116", "EFF117", "EFF118", "EFF119", "EFF121", "EFF124", "DATA104", "MUT115", "MUT118", "MUT119", "MUT120", "MUT121", "OPT112", "OPT103", "OPT110", "OPT111", "OPT120", "OPT121", "OPT130", "DATA102", "DATA103"]

[tool.heki.lint.exceptions]
entries = ["pkg.escaping_cli:main"]

[[tool.heki.write-owners]]
name = "registry"
targets = ["Registry.entries"]
allowed-writers = ["Store.*"]
unresolved = "report"
message = "add entries through `Store`"

[[tool.heki.read-owners]]
name = "vault"
targets = ["Vault.secret", "Locker.secret"]
allowed-readers = ["Store.*"]

[[tool.heki.read-owners]]
name = "layer"
targets = ["Ledger.balance"]
forbidden-readers = ["pkg.layer.*"]

[[tool.heki.call-owners]]
name = "ledger"
targets = ["Ledger.post", "Receipt"]
allowed-callers = ["Store.*"]

[[tool.heki.read-owners]]
name = "seal"
targets = ["Seal.code"]
unresolved = "report"

[[tool.heki.call-owners]]
name = "seal-break"
targets = ["Seal.break_open"]
unresolved = "report"

[[tool.heki.call-owners]]
name = "reseal"
targets = ["reseal"]
unresolved = "report"

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.pure"]
forbid-reads = ["Vault.secret"]
forbid-calls = ["Ledger.post", "Receipt"]

[[tool.heki.effect-boundaries]]
name = "pass"
scopes = ["pkg.pure.tidy"]
allow-writes = ["Ledger.rows"]
forbid-writes = ["Ledger.*"]

[[tool.heki.effect-boundaries]]
name = "render"
scopes = ["pkg.gate.render", "pkg.walk_b.walk"]
forbid = ["blocking-net", "sleep"]
allow-calls = ["requests.get"]
[[tool.heki.ecosystem]]
symbol = "pkg.natives.fetch"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "typing.TextIO.write"
effects = ["blocking_net"]

[[tool.heki.ecosystem]]
symbol = "pkg.dv_keys.key"
data-key = true

[[tool.heki.ecosystem]]
symbol = "pkg.dv_schema.Schema.default"
data-value = "json"

[[tool.heki.readonly-returns]]
name = "catalog"
producers = ["pkg.catalog.Catalog.entry"]
deep = true

[[tool.heki.invalidation]]
name = "index"
targets = ["Node.kids"]
invalidators = ["Index.refresh"]

[[tool.heki.import-boundaries]]
name = "imports"
importers = ["pkg.imp_user"]
forbidden-imports = ["pkg.imp_db", "pkg.imp_pkg.sub"]

[[tool.heki.import-boundaries]]
name = "startup"
importers = ["pkg.imp_cli"]
forbidden-imports = ["pkg.imp_heavy"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "private"
importers = ["pkg.imp_priv"]
forbidden-imports = ["pkg.imp_privmod._*", "pkg.imp_banned"]
unresolved = "report"

[[tool.heki.import-boundaries]]
name = "private-modules"
importers = ["pkg.imp_pv_user"]
forbidden-imports = ["<private>"]

[[tool.heki.import-boundaries]]
name = "copied"
importers = ["pkg.imp_rt.*"]
allowed-imports = ["<stdlib>"]
relative-imports = ["pkg.imp_rt.*"]

[[tool.heki.invalidation]]
name = "dial"
targets = ["pkg.dials.*.level"]
invalidators = ["pkg.dials.recalibrate"]

[[tool.heki.effect-boundaries]]
name = "portable"
scopes = ["pkg.portable", "pkg.portable_boot.<module>"]
forbid = ["reads-environment", "writes-environment", "nondeterminism"]

[[tool.heki.effect-boundaries]]
name = "rack-view"
scopes = ["pkg.rack_view"]
forbid-writes = ["Rack.items"]
allow-calls = ["pkg.rack_ops.empty"]

[[tool.heki.effect-boundaries]]
name = "extras-pass"
scopes = ["pkg.extras_pass"]
forbid-writes = ['Extras.values["init"]']
allow-calls = ["pkg.extras.trusted_value"]

[[tool.heki.effect-boundaries]]
name = "slot-pass"
scopes = ["pkg.slot_pass"]
forbid-writes = ["Slot.tag"]

[[tool.heki.write-owners]]
name = "rack"
targets = ["Rack.items"]
allowed-writers = ["pkg.rack_ops.empty"]

[[tool.heki.effect-boundaries]]
name = "copy-pass"
scopes = ["pkg.copy_pass", "pkg.mark_pass", "pkg.guarded_build", "pkg.link_pass", "pkg.link_model_pass", "pkg.link_neg_pass", "pkg.owned_pass", "pkg.owned_flag_pass"]
forbid-writes = ["Ticket.flag", "Part.flag", "Holder.flag"]
"#;

// An `async def` two modules above a sync helper (`EFF101` with its chain).
const STDOUT_USE: &str =
    "import sys\n\n\nasync def emit(text: str) -> None:\n    sys.stdout.write(text)\n";
const STDOUT_TEE: &str = "import sys\n\n\nclass Tee:\n    def write(self, text: str) -> int:\n        return 0\n\n\nsys.stdout = Tee()\n";
// A coroutine calls a method of its declared parameter's class only past an `isinstance` test of
// that class: the call cannot run the method.
const TESTED_SVC: &str = "import requests\n\n\nclass Svc:\n    def fetch(self) -> None:\n        requests.get(\"https://example.com\")\n";
const TESTED_USE: &str = "from pkg.tested_svc import Svc\n\n\nasync def handle(s: Svc) -> None:\n    if isinstance(s, Svc):\n        return\n    s.fetch()\n";
// The same test of an attribute of `self`, while a subclass in another file binds the attribute
// to a property, whose read may give a new value.
const TESTED_HOLDER: &str = "from pkg.tested_svc import Svc\n\n\nclass Holder:\n    svc: Svc\n\n    def __init__(self, svc: Svc) -> None:\n        self.svc = svc\n\n    async def run(self) -> None:\n        if isinstance(self.svc, Svc):\n            return\n        self.svc.fetch()\n";
// The same test made by a function of another file declared `-> TypeIs[Svc]`: a false result
// rules the class out as a failed `isinstance` test does.
const PREDICATE_CHECK: &str = "from typing import TypeGuard, TypeIs\n\nfrom pkg.tested_svc import Svc\n\n\ndef is_svc(c: object) -> TypeIs[Svc]:\n    return isinstance(c, Svc)\n";
const PREDICATE_USE: &str = "from pkg.predicate_check import is_svc\nfrom pkg.tested_svc import Svc\n\n\nasync def handle(s: Svc) -> None:\n    if is_svc(s):\n        return\n    s.fetch()\n";
// A coroutine calls a method of its declared parameter's class past a failed `isinstance` test of
// a subclass in another file, which overrides it with a waiting call.
const EXCLUDING_BASE: &str = "class Base:\n    def fetch(self) -> None:\n        pass\n";
const EXCLUDING_SUB: &str = "import requests\n\nfrom pkg.excluding_base import Base\n\n\nclass Sub(Base):\n    def fetch(self) -> None:\n        requests.get(\"https://example.com\")\n";
const EXCLUDING_USE: &str = "from pkg.excluding_base import Base\nfrom pkg.excluding_sub import Sub\n\n\nasync def handle(b: Base) -> None:\n    if isinstance(b, Sub):\n        return\n    b.fetch()\n";
// A sibling of the subclass in a third file overrides the method with a waiting call too.
const EXCLUDING_SIBLING: &str = "import requests\n\nfrom pkg.excluding_base import Base\n\n\nclass Sibling(Base):\n    def fetch(self) -> None:\n        requests.get(\"https://example.com\")\n";
// A coroutine calls a protocol's method on its declared parameter past an `isinstance` test of
// the protocol, which only a class in another file implements, one that does not derive from the
// declared class.
const MEETING_BASE: &str = "from typing import Protocol, runtime_checkable\n\n\n@runtime_checkable\nclass StatsProvider(Protocol):\n    def get_stats(self) -> dict: ...\n\n\nclass Storage:\n    pass\n";
const MEETING_SESSIONS: &str = "import requests\n\n\nclass Sessions:\n    def get_stats(self) -> dict:\n        requests.get(\"https://example.com\")\n        return {}\n";
const MEETING_USE: &str = "from pkg.meeting_base import StatsProvider, Storage\n\n\nasync def handle(s: Storage) -> None:\n    if isinstance(s, StatsProvider):\n        s.get_stats()\n";
// A subclass of the declared class in a third file implements the protocol with a waiting call.
const MEETING_MEMORY: &str = "import requests\n\nfrom pkg.meeting_base import Storage\n\n\nclass MemoryStorage(Storage):\n    def get_stats(self) -> dict:\n        requests.get(\"https://example.com\")\n        return {}\n";
// A coroutine calls a protocol's method on a union of the protocol and a class that does not wait.
const UNION_PROTOCOL_BASE: &str = "from typing import Protocol\n\n\nclass StatsProvider(Protocol):\n    def get_union_stats(self) -> dict: ...\n\n\nclass Other:\n    def get_union_stats(self) -> dict:\n        return {}\n";
const UNION_PROTOCOL_USE: &str = "from pkg.union_protocol_base import Other, StatsProvider\n\n\nasync def handle(v: StatsProvider | Other) -> None:\n    v.get_union_stats()\n";
// A class in another file implements the protocol with a waiting call.
const UNION_PROTOCOL_TIMED: &str = "import time\n\n\nclass Timed:\n    def get_union_stats(self) -> dict:\n        time.sleep(1)\n        return {}\n";
const TESTED_LAZY: &str = "from pkg.tested_holder import Holder\nfrom pkg.tested_svc import Svc\n\n\nclass Lazy(Holder):\n    @property\n    def svc(self) -> Svc:\n        return Svc()\n";
const LOW: &str = "import requests\n\n\ndef fetch(url):\n    return url\n";
const LOW_BLOCKING: &str = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
const MID: &str = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n";
const MID_BROKEN: &str = "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url\n";
const TOP: &str =
    "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n";

// Property getters: `MUT101` (a `@cached_property` read), `MUT107` (a property `__hash__`
// reads), `EFF101` (a getter read from an `async def` in another file).
const SHAPES: &str = "from functools import cached_property\n\n\nclass Box:\n    def __init__(self):\n        self.items = []\n        self.size = 0\n\n    @cached_property\n    def total(self):\n        return self.size\n\n    def add(self, x):\n        self.items.append(x)\n";
const SHAPES_READING: &str = "from functools import cached_property\n\n\nclass Box:\n    def __init__(self):\n        self.items = []\n        self.size = 0\n\n    @cached_property\n    def total(self):\n        return len(self.items)\n\n    def add(self, x):\n        self.items.append(x)\n";
const KEYS: &str = "class Key:\n    def __init__(self, code, name):\n        self.code = code\n        self.name = name\n\n    @property\n    def ident(self):\n        return self.code\n\n    def __hash__(self):\n        return hash(self.ident)\n\n    def rename(self, name):\n        self.name = name\n";
// `MUT107` in a subclass in another module: whether a store of `self.key` is a plain store
// comes from the base class's declarations (`ClassDecl::properties`, its `__setattr__`, and a
// base heki names no class for, `ClassDecl::custom_metaclass`).
const TOKEN_BASE: &str = "class Token:\n    def __init__(self, key):\n        self.key = key\n\n    def __hash__(self):\n        return hash(self.key)\n";
const TOKEN_USER: &str = "from pkg.token_base import Token\n\n\nclass Renamed(Token):\n    def rename(self, key):\n        self.key = key\n";
const KEYS_BY_NAME: &str = "class Key:\n    def __init__(self, code, name):\n        self.code = code\n        self.name = name\n\n    @property\n    def ident(self):\n        return self.name\n\n    def __hash__(self):\n        return hash(self.ident)\n\n    def rename(self, name):\n        self.name = name\n";
const REMOTE: &str =
    "import requests\n\n\nclass Client:\n    @property\n    def data(self):\n        return {}\n";
const REMOTE_BLOCKING: &str = "import requests\n\n\nclass Client:\n    @property\n    def data(self):\n        return requests.get(\"https://example.com\")\n";
const READER: &str =
    "from pkg.remote import Client\n\n\nasync def load(c: Client):\n    return c.data\n";

// Guarded effects (`EFF102`): loops in other modules call a helper with a constant argument
// and with its default. The helper gains the `if cache:` guard the constant switches off, then a
// second branch under a test the omitted argument switches off, its default changes, and it
// loses the guard again. A connection class gains, then loses, a lazy
// initialization that a loop calls on one object: of an attribute, of an item of a dict it
// holds, and by a `functools` cache.
const GUARD_NET: &str = "from urllib.request import urlopen\n\n\ndef fetch(url, cache=True):\n    return urlopen(url)\n";
const GUARD_NET_GUARDED: &str = "from urllib.request import urlopen\n\n\ndef fetch(url, cache=True):\n    if cache:\n        return urlopen(url)\n    return None\n";
const GUARD_NET_TWO_WAYS: &str = "from urllib.request import urlopen\n\n\ndef fetch(url, cache=True, mirror=None):\n    if cache:\n        return urlopen(url)\n    if mirror is not None:\n        return urlopen(mirror)\n    return None\n";
const GUARD_USE: &str = "from pkg.guard_net import fetch\n\n\ndef sync(urls):\n    for u in urls:\n        fetch(u, cache=False)\n";
const GUARD_DEFAULT_USE: &str =
    "from pkg.guard_net import fetch\n\n\ndef sync(urls):\n    for u in urls:\n        fetch(u)\n";
const CATALOG_NAP: &str = "import time\n\n\ndef nap(n: float) -> None:\n    time.sleep(1)\n";
const CATALOG_USE: &str =
    "from pkg.catalog_nap import nap\n\n\nasync def wait() -> None:\n    nap(0)\n";
const CATALOG_QUERY: &str = "import sqlite3\n\n\ndef first(db: sqlite3.Connection) -> object:\n    return db.execute(\"SELECT 1\").fetchone()\n";
const CATALOG_QUERY_USE: &str = "import sqlite3\n\nfrom pkg.catalog_nap import first\n\nDB = sqlite3.connect(\"cache.db\")\n\n\nasync def wait() -> object:\n    return first(DB)\n";
const GUARD_CONN: &str = "from urllib.request import urlopen\n\n\nclass Conn:\n    def __init__(self):\n        self._sock = None\n\n    def send(self):\n        self._sock = urlopen(\"https://example.com\")\n";
const GUARD_CONN_USE: &str = "from pkg.guard_conn import Conn\n\n\ndef run(c: Conn, xs):\n    for x in xs:\n        c.send()\n";
const GUARD_GLOBAL: &str = "from urllib.request import urlopen\n\n_conn = None\n\n\ndef conn():\n    global _conn\n    _conn = urlopen(\"https://example.com\")\n    return _conn\n";
const GUARD_GLOBAL_USE: &str =
    "from pkg.guard_global import conn\n\n\ndef run(xs):\n    for x in xs:\n        conn()\n";
const GUARD_CONN_CACHED: &str = "from functools import cached_property\nfrom urllib.request import urlopen\n\n\nclass Conn:\n    def __init__(self):\n        self._sock = None\n\n    @cached_property\n    def sock(self):\n        return urlopen(\"https://example.com\")\n\n    def send(self):\n        return self.sock\n";

// Guards a buffer decides (`EFF101`): a reader in another module gains a `hasattr` test that a
// buffer argument decides, then tests an attribute a buffer may lack, then rebinds a missing
// argument to a buffer (a test of the merged value), and loses its tests again.
const BUF_READ: &str = "from io import BytesIO\nfrom urllib.request import urlopen\n\n\ndef read_any(src=None):\n    return urlopen(src).read()\n";
const BUF_READ_HASATTR: &str = "from io import BytesIO\nfrom urllib.request import urlopen\n\n\ndef read_any(src=None):\n    if hasattr(src, \"read\"):\n        return src.read()\n    return urlopen(src).read()\n";
const BUF_READ_REBINDING: &str = "from io import BytesIO\nfrom urllib.request import urlopen\n\n\ndef read_any(src=None):\n    if src is None:\n        src = BytesIO()\n    if isinstance(src, (str, bytes)):\n        return urlopen(src).read()\n    return src.read()\n";
const BUF_USE: &str = "from io import BytesIO\n\nfrom pkg.buf_read import read_any\n\n\nasync def load(data):\n    return read_any(BytesIO(data))\n";
const BUF_DEFAULT_USE: &str =
    "from pkg.buf_read import read_any\n\n\nasync def load():\n    return read_any()\n";
// A guard the class a function returns decides (`EFF101`): a function in another module returns
// a string, then a tuple display, which decides the reader's `isinstance` test, then a string again.
const RET_DEPS: &str = "def sources():\n    return \"https://example.com\"\n";
// A function in another module makes a client unless its parameter is an instance of `Base`,
// called with a parameter annotated `Model` (`ArgBinding::param_class`): it decides the test
// while `Model` derives from `Base` in that module.
const INFER_MODELS: &str = "import sqlite3\n\n\nclass Base:\n    pass\n\n\nclass Model(Base):\n    pass\n\n\nclass SqlModel(Base):\n    def __init__(self, path: str) -> None:\n        self.conn = sqlite3.connect(path)\n\n\ndef infer_model(model: Base | str) -> Base:\n    if isinstance(model, Base):\n        return model\n    return SqlModel(model)\n";
const INFER_USE: &str = "from pkg.infer_models import Model, infer_model\n\n\ndef wrap(model: Model) -> object:\n    return infer_model(model)\n\n\ndef wrap_all(models: list[Model]) -> None:\n    for model in models:\n        wrap(model)\n";
const RET_USE: &str = "from urllib.request import urlopen\n\nfrom pkg.ret_deps import sources\n\n\ndef read_all(src):\n    if isinstance(src, (list, tuple)):\n        return list(src)\n    return urlopen(src).read()\n\n\nasync def load():\n    return read_all(sources())\n";

// Contracts: private helpers writing / reading guarded attributes report themselves without
// callers, nothing when only allowed functions call them, and at a non-allowed caller.
const MODEL: &str = "class Registry:\n    def __init__(self):\n        self.entries = []\n\n\nclass Vault:\n    def __init__(self):\n        self.secret = \"\"\n";
const OPS: &str = "from pkg.model import Registry, Vault\n\n\ndef _append(r: Registry, x):\n    r.entries.append(x)\n\n\ndef _peek(v: Vault):\n    return v.secret\n";
const STORE: &str = "from pkg.model import Registry, Vault\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        return x\n";
const STORE_CALLING: &str = "from pkg.model import Registry, Vault\nfrom pkg.ops import _append, _peek\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        _append(r, x)\n\n    def look(self, v: Vault):\n        return _peek(v)\n";
const SERVICE: &str =
    "from pkg.model import Registry, Vault\n\n\ndef sync(r: Registry, v: Vault):\n    return r\n";
const SERVICE_CALLING: &str = "from pkg.model import Registry, Vault\nfrom pkg.ops import _append, _peek\n\n\ndef sync(r: Registry, v: Vault):\n    _append(r, 1)\n    return _peek(v)\n";
// A helper handed on as a value judges its own accesses (`unresolved = "report"`).
const OPS_HANDED: &str =
    "from pkg.ops import _append\n\n\ndef register(hooks: list):\n    hooks.append(_append)\n";

// Contract extensions (`MUT204`, `EFF201` reads / calls / allowed writes, `forbidden-readers`):
// a private helper in another module constructs a guarded dataclass (no effect, so no summary
// changes), helpers below boundaries read, call, and write, a private helper reads for a
// forbidden layer, and writers, readers, and callers two modules below their callers become
// reachable from a non-allowed function (the allowed-context walk climbs every caller).
const LEDGER: &str = "from dataclasses import dataclass\n\n\nclass Ledger:\n    def __init__(self):\n        self.rows = []\n        self.balance = 0\n\n    def post(self, amount):\n        return amount\n\n\n@dataclass\nclass Receipt:\n    amount: int\n";
const ACCT_OPS: &str =
    "from pkg.ledger import Ledger, Receipt\n\n\ndef _record(l: Ledger):\n    return None\n";
const ACCOUNTS: &str = "from pkg.acct_ops import _record\nfrom pkg.ledger import Ledger\n\n\ndef settle(l: Ledger):\n    return _record(l)\n";
const PURE_OPS: &str = "from pkg.ledger import Ledger, Receipt\nfrom pkg.model import Vault\n\n\ndef helper(v: Vault, l: Ledger):\n    return None\n\n\ndef grow(l: Ledger):\n    l.rows.append(1)\n";
// A scope function of `reads-environment`, a module body the boundary names, and the helper
// below both, in another module.
const PORTABLE_OPS: &str = "import os\nimport sys\n\n\ndef choose():\n    return \"posix\"\n";
const PORTABLE: &str =
    "from pkg.portable_ops import choose\n\n\ndef build():\n    return choose()\n";
const PORTABLE_BOOT: &str = "from pkg.portable_ops import choose\n\nMODE = choose()\n";
// The modules with class bodies calling the helper: a class of a module the boundary names is in
// it, a class of a module whose body alone it names is not.
const PORTABLE_CLASSLESS: &str =
    "from pkg.portable_ops import choose\n\n\ndef build():\n    return \"posix\"\n";
const PLATFORM: &str = "\n\nclass Platform:\n    NAME = choose()\n";
const BOOT_CLASS: &str = "\n\nclass Boot:\n    MODE = choose()\n";
const PORTABLE_BOOT_CLASS: &str =
    "from pkg.portable_ops import choose\n\n\nclass Boot:\n    MODE = choose()\n";
const PURE: &str = "from pkg.ledger import Ledger\nfrom pkg.model import Vault\nfrom pkg.pure_ops import grow, helper\n\n\ndef decide(v: Vault, l: Ledger):\n    return helper(v, l)\n\n\ndef tidy(l: Ledger):\n    grow(l)\n";
const LAYER_OPS: &str = "from pkg.ledger import Ledger\n\n\ndef _bal(l: Ledger):\n    return 0\n";
const LAYER_VIEW: &str = "from pkg.layer_ops import _bal\nfrom pkg.ledger import Ledger\n\n\ndef show(l: Ledger):\n    return _bal(l)\n";
const OUTSIDE_VIEW: &str = "from pkg.layer_ops import _bal\nfrom pkg.ledger import Ledger\n\n\ndef summary(l: Ledger):\n    return _bal(l)\n";
const CHAIN_LOW: &str = "from pkg.ledger import Ledger\nfrom pkg.model import Registry, Vault\n\n\ndef stamp(r: Registry):\n    r.entries.append(1)\n\n\ndef peek(v: Vault):\n    return v.secret\n\n\ndef book(l: Ledger):\n    return l.post(1)\n";
const CHAIN_MID: &str = "from pkg.chain_low import book, peek, stamp\n\n\ndef relay(r, v, l):\n    stamp(r)\n    peek(v)\n    return book(l)\n";
const CHAIN_TOP: &str = "from pkg.chain_mid import relay\n\n\nclass Store:\n    def run(self, r, v, l):\n        return relay(r, v, l)\n\n\ndef outside(r, v, l):\n    return None\n";

// The index across files: two modules drive each other's private coroutine by hand
// (`sync_driven_only`), a coroutine a sync function drives calls a blocking helper in another
// module, two functions in two modules call each other (one is a boundary's scope function),
// and a boundary allowing `requests.get` reaches a helper making two calls of it.
const DRIVE_A: &str = "from pkg.drive_b import _cb\n\n\nasync def _ca():\n    return 1\n\n\ndef drive_b():\n    _cb().send(None)\n";
const DRIVE_B: &str = "from pkg.drive_a import _ca\n\n\nasync def _cb():\n    return 1\n\n\ndef drive_a():\n    _ca().send(None)\n";
const SLOW_LEAF: &str = "import time\n\n\ndef block():\n    time.sleep(1)\n";
const WORKER: &str = "from pkg.slow_leaf import block\n\n\nasync def _work():\n    block()\n";
const WORKER_DRIVER: &str =
    "from pkg.worker import _work\n\n\ndef drive():\n    _work().send(None)\n";
const WALK_A: &str = "import time\n\nfrom pkg import walk_b\n\n\ndef walk(n):\n    if n > 0:\n        walk_b.walk(n - 1)\n";
const WALK_B: &str =
    "from pkg import walk_a\n\n\ndef walk(n):\n    if n > 0:\n        walk_a.walk(n - 1)\n";
const GATE_NET: &str =
    "import requests\n\n\ndef fetch(url):\n    requests.get(url)\n    requests.get(url)\n";
const GATE: &str = "from pkg.gate_net import fetch\n\n\ndef render(url):\n    fetch(url)\n";
// A mixin shared by a sync and an async client in other modules, called on an async client.
const MIXIN_COMMANDS: &str =
    "class Commands:\n    def masters(self):\n        return self.execute_command(\"MASTERS\")\n";
const SYNC_CLIENT: &str = "from pkg.mixin_commands import Commands\n\n\nclass SyncClient(Commands):\n    def execute_command(self, *args):\n        return args\n";
const ASYNC_CLIENT: &str = "from pkg.mixin_commands import Commands\n\n\nclass AsyncClient(Commands):\n    async def execute_command(self, *args):\n        return args\n";
const ASYNC_USER: &str = "from pkg.async_client import AsyncClient\n\n\nasync def poll(c: AsyncClient):\n    await c.masters()\n";

// Constant keys, objects under construction, and the strict mode: a `__dict__` key names the
// guarded attribute through a `Final` constant of another module; a private helper fills a new
// object its caller hands it; a helper writes a target on a parameter its caller types.
// A store operation in another module writes the entry its caller passes (`set_value(e, "init", v)`).
const EXTRAS: &str = "class Extras:\n    def __init__(self) -> None:\n        self.values: dict[str, object] = {}\n\n\ndef set_value(e: Extras, key: str, value: object) -> None:\n    e.values[key] = value\n";
const SLOT: &str = "class Slot:\n    def put(self, key: str, value: object) -> None:\n        setattr(self, key, value)\n";
const SLOT_PASS: &str =
    "from pkg.slot import Slot\n\n\ndef prepare(s: Slot) -> None:\n    s.put(\"other\", 1)\n";
const EXTRAS_PASS: &str = "from pkg.extras import Extras, set_value\n\n\ndef prepare(e: Extras) -> None:\n    set_value(e, \"init\", 1)\n";
// Two routes to the store operation passing the same key: one through an allowed callee, one
// through a relay that is not allowed.
const EXTRAS_ROUTES: &str = "\n\ndef trusted_value(e: Extras, key: str) -> None:\n    set_value(e, key, 1)\n\n\ndef relay_value(e: Extras, key: str) -> None:\n    _forward_value(e, key)\n\n\ndef _forward_value(e: Extras, key: str) -> None:\n    set_value(e, key, 1)\n";
const EXTRAS_TRUSTED_PASS: &str = "from pkg.extras import Extras, relay_value, trusted_value\n\n\ndef prepare(e: Extras) -> None:\n    trusted_value(e, \"init\")\n";
const KEY_CONSTS: &str = "from typing import Final\n\nKEY: Final = \"entries\"\n";
const KEY_WRITER: &str = "from pkg.key_consts import KEY\nfrom pkg.model import Registry\n\n\ndef mark(r: Registry):\n    r.__dict__[KEY] = []\n";
const KEY_HOOK: &str = "\n\ndef __getattr__(name):\n    value = object()\n    globals()[name] = value\n    return value\n";
const KEY_WARM: &str =
    "from pkg import key_consts\n\n\ndef warm():\n    key_consts.__getattr__(\"KEY\")\n";
const KEY_LOOP: &str = "from pkg.key_consts import KEYS\nfrom pkg.model import Registry\n\n\ndef mark_all(r: Registry):\n    for key in KEYS:\n        r.__dict__[key] = []\n";
// A class constant names the guarded attribute for the class's own methods.
const KEY_CLASS: &str = "from typing import ClassVar\n\nfrom pkg.model import Registry\n\n\nclass Keys:\n    KEY: ClassVar[str] = \"entries\"\n\n    def mark(self, r: Registry):\n        r.__dict__[self.KEY] = []\n";
// Module aliases and getters: a module alias of `object.__setattr__`, imported by another
// module, writes the guarded attribute; a function returning the guarded container hands it to
// the caller changing it.
const ALIAS_SRC: &str = "_set = object.__setattr__\n";
const ALIAS_USE: &str = "from pkg.alias_src import _set\nfrom pkg.model import Registry\n\n\ndef mark(r: Registry):\n    _set(r, \"entries\", [])\n";
const ALIAS_REBIND: &str = "from pkg import alias_src\n\nalias_src._set = print\n";
// A read through a protocol declaring the attribute is judged by the protocol; once the
// protocol no longer declares it, by the class implementing it.
const PROTO: &str = "from typing import Protocol\n\n\nclass Safe(Protocol):\n    secret: str\n\n\nclass Locker:\n    def __init__(self):\n        self.secret = \"\"\n        self.size = 0\n";
const PROTO_USE: &str = "from pkg.proto import Safe\n\n\ndef peek(s: Safe):\n    return s.secret\n";
const GETTER_SRC: &str =
    "from pkg.model import Registry\n\n\ndef entries_of(r: Registry):\n    return r.entries\n";
const GETTER_USE: &str = "from pkg.getter_src import entries_of\nfrom pkg.model import Registry\n\n\ndef grow(r: Registry):\n    entries_of(r).append(1)\n";
// A getter of a base class hands out the guarded container on a subclass, until the subclass
// binds the name itself.
const LISTING_BASE: &str = "from pkg.model import Registry\n\n\nclass ListingBase(Registry):\n    @property\n    def listing(self):\n        return self.entries\n";
const LISTING_CLS: &str =
    "from pkg.listing_base import ListingBase\n\n\nclass Listing(ListingBase):\n    pass\n";
const LISTING_USE: &str =
    "from pkg.listing_cls import Listing\n\n\ndef grow(l: Listing):\n    l.listing.append(1)\n";
// A name the package does not bind (a compiled submodule would bind it) is what the
// configuration's catalog entry says; bound by a re-export, it is the function re-exported.
const NATIVES_USE: &str = "from pkg.natives import fetch\n\n\nasync def pull():\n    fetch()\n";
const KEY_REBIND: &str =
    "from pkg import key_consts\n\n\ndef reset():\n    key_consts.KEY = \"other\"\n";
const KEY_SUBCLASS: &str =
    "from pkg.key_class import Keys\n\n\nclass OtherKeys(Keys):\n    KEY = \"other\"\n";
const KEY_CLASS_REBIND: &str =
    "from pkg.key_class import Keys\n\n\ndef reset():\n    Keys.KEY = \"other\"\n";
const KEY_SUBCLASS_REBIND: &str = "from pkg.key_class import Keys\n\n\nclass QuietKeys(Keys):\n    pass\n\n\nQuietKeys.KEY = \"other\"\n";
const RESTORING: &str = "import httpx\n\n\nclass Restoring:\n    def __init__(self):\n        self.client = httpx.Client()\n\n    def __setstate__(self, state):\n        self.__dict__.update(state)\n\n    async def handle(self):\n        self.client.get(\"https://example.com\")\n";
// A base class of another module whose `__getstate__` decides what the restore of `Restoring`
// holds: a comprehension leaving a key out of the namespace keeps the instance's own values, a
// state built from a call does not.
const RESTORE_BASE_FILTERED: &str = "class Base:\n    def __getstate__(self):\n        return {k: v for k, v in self.__dict__.items() if k != \"lock\"}\n";
const RESTORE_BASE_BUILT: &str = "class Base:\n    def __getstate__(self):\n        return {\"client\": make()}\n\n\ndef make():\n    return None\n";
const SETSTATE_CALL: &str = "import httpx\n\nfrom pkg.restoring import Restoring\n\n\ndef load(target: Restoring):\n    target.__setstate__({\"client\": httpx.AsyncClient()})\n";
const SETSTATE_READ: &str = "import httpx\n\nfrom pkg.restoring import Restoring\n\n\ndef load(target: Restoring):\n    restore = getattr(target, \"__setstate__\")\n    restore({\"client\": httpx.AsyncClient()})\n";
// Another module reads the class constant on an instance, as the class's own method does.
const KEY_CLASS_READER: &str = "from pkg.key_class import Keys\nfrom pkg.model import Registry\n\n\ndef mark_with(keys: Keys, r: Registry):\n    r.__dict__[keys.KEY] = []\n";
// A `Final` class constant of a class a decorator of another module builds; a third module
// reads it on the class object. With `dataclass_transform` on the decorator, the class's
// annotations declare fields, whose class attribute the transform's runtime decides.
const FIELD_DECO: &str = "def model(cls):\n    return cls\n";
const FIELD_DECO_TRANSFORM: &str = "from typing import dataclass_transform\n\n\n@dataclass_transform()\ndef model(cls):\n    return cls\n";
const FIELD_KEYS: &str = "from typing import Final\n\nfrom pkg.field_deco import model\n\n\n@model\nclass FieldKeys:\n    KEY: Final[str] = \"entries\"\n";
const FIELD_READER: &str = "from pkg.field_keys import FieldKeys\nfrom pkg.model import Registry\n\n\ndef mark_fields(r: Registry):\n    r.__dict__[FieldKeys.KEY] = []\n";
// A subclass lists a base defining the name before the class: its MRO finds the base's value.
const KEY_OTHER_FIRST: &str = "from typing import ClassVar\n\nfrom pkg.key_class import Keys\n\n\nclass OtherKey:\n    KEY: ClassVar[str] = \"other\"\n\n\nclass OtherFirstKeys(OtherKey, Keys):\n    pass\n";
const FRESH_OPS: &str = "from pkg.model import Registry\n\nKEPT = []\n\n\ndef _fill(r: Registry):\n    r.entries.append(1)\n";
const FRESH_BUILD: &str = "from pkg.fresh_ops import _fill\nfrom pkg.model import Registry\n\n\ndef build():\n    r = Registry()\n    _fill(r)\n    return r\n";
// A maker storing what it makes, and a helper storing what it is handed, only when a flag their
// callers in another module leave false is true.
const GUARDED_KEEPS: &str = "import copy\n\nfrom pkg.copy_ops import Ticket\n\nKEPT = []\n\n\ndef make(t: Ticket, keep=False) -> Ticket:\n    c = copy.copy(t)\n    if keep:\n        KEPT.append(c)\n    return c\n\n\ndef hold(t: Ticket, keep=False):\n    if keep:\n        KEPT.append(t)\n";
const GUARDED_BUILD: &str = "import copy\n\nfrom pkg.copy_ops import Ticket, mark\nfrom pkg.guarded_keeps import hold, make\n\n\ndef build_made(t: Ticket):\n    c = make(t)\n    mark(c)\n    return c\n\n\ndef build_held(t: Ticket):\n    c = copy.copy(t)\n    hold(c)\n    mark(c)\n    return c\n";
// A copy helper returning an element of an optional table or a copy, a public helper marking
// its parameter, and one returning its parameter, in another module than the boundary's scope
// using them on copies.
const COPY_OPS: &str = "import copy\n\nKEPT = []\n\n\nclass Ticket:\n    def __init__(self):\n        self.flag = False\n\n\ndef copy_or_reuse(t: Ticket, reuse: dict[int, Ticket] | None = None) -> Ticket:\n    if reuse and (hit := reuse.get(id(t))) is not None:\n        return hit\n    return copy.copy(t)\n\n\ndef mark(t: Ticket) -> None:\n    t.flag = True\n\n\ndef stamp(t: Ticket) -> Ticket:\n    return t\n";
// A factory in another module returning a new ticket it links a new part into: a pass keeping
// the part it reads out of the result before marking the result (`ReturnsNew::New::linked`).
const LINK_OPS: &str = "from pkg.copy_ops import Ticket\n\n\ndef make() -> Ticket:\n    made, part = Ticket(), Ticket()\n    made.part = part\n    return made\n";
const LINK_PASS: &str = "from pkg.copy_ops import KEPT, Ticket\nfrom pkg.link_ops import make\n\n\ndef run() -> Ticket:\n    made = make()\n    KEPT.append(made.part)\n    made.flag = True\n    return made\n";
// A pass keeping the negation of a new ticket it links another new one into: the result holds
// nothing of the ticket while no class the ticket may be defines `__neg__`.
const LINK_NEG_PASS: &str = "from pkg.copy_ops import KEPT, Ticket\n\n\ndef run() -> Ticket:\n    copied, part = Ticket(), Ticket()\n    part.part = copied\n    KEPT.append(-part)\n    copied.flag = True\n    return copied\n";
// A pydantic model of another module that two new objects of a pass link: a write of it stores
// the value itself only while no class it may be configures the model
// (`ProjectDecls::attr_write_stores_value`).
const LINK_MODEL: &str = "from typing import Any\n\nfrom pydantic import BaseModel\n\n\nclass Part(BaseModel):\n    flag: bool = False\n    parent: Any = None\n";
const LINK_MODEL_SUB: &str = "from pydantic import ConfigDict\n\nfrom pkg.link_model import Part\n\n\nclass Validated(Part):\n    model_config = ConfigDict(validate_assignment=True)\n";
const LINK_MODEL_PASS: &str = "from pkg.link_model import Part\n\n\ndef run() -> Part:\n    copied, part = Part(), Part()\n    part.parent = copied\n    copied.flag = True\n    return copied\n";
// A class of another module whose constructor makes a list for each instance after calling the
// constructor of a base in a third module, and a pass storing a new ticket into the list of a new
// instance (`ClassDecl::plain_init`).
const OWNED_BASE: &str =
    "SHARED_STATE = {}\n\n\nclass Base:\n    def __init__(self):\n        self.ready = True\n";
const OWNED_MODEL: &str = "from pkg.owned_base import Base\n\nSHARED = []\n\n\nclass Holder(Base):\n    def __init__(self):\n        super().__init__()\n        self.parts: list = []\n";
const OWNED_PASS: &str = "from pkg.copy_ops import Ticket\nfrom pkg.owned_model import Holder\n\n\ndef run() -> Holder:\n    copied = Holder()\n    part = Ticket()\n    copied.parts.append(part)\n    part.flag = True\n    return copied\n";
// A pass writing an instance it constructs: new while the constructors it runs keep nothing of
// it, the base's in a third module included (`ProjectDecls::constructor`).
const OWNED_FLAG_PASS: &str = "from pkg.owned_model import Holder\n\n\ndef run() -> Holder:\n    copied = Holder()\n    copied.flag = True\n    return copied\n";
const COPY_PASS: &str = "from pkg.copy_ops import Ticket, copy_or_reuse, mark, stamp\n\n\ndef run(t: Ticket) -> Ticket:\n    copied = stamp(copy_or_reuse(t))\n    copied.flag = True\n    mark(copied)\n    return copied\n";
// A pass without parameters handing the marking helper a ticket it makes.
const MARK_PASS: &str =
    "from pkg.copy_ops import Ticket, mark\n\n\ndef run() -> None:\n    mark(Ticket())\n";
const STRICT_OPS: &str = "def _reset(r):\n    r.entries = []\n";
// The strict reads and calls: helpers that type nothing read and call a guarded attribute and
// method; a caller in another module binds their object to another class, then to the guarded
// one.
const SEAL: &str = "class Seal:\n    def __init__(self):\n        self.code = \"\"\n\n    def break_open(self):\n        return None\n";
const SEAL_PEEK: &str = "def peek(s):\n    return s.code\n\n\ndef crack(s):\n    s.break_open()\n";
const SEAL_USE: &str = "from pkg.seal_peek import crack, peek\n\n\nclass Plain:\n    code = \"\"\n\n    def break_open(self):\n        return None\n\n\ndef use(p: Plain):\n    peek(p)\n    crack(p)\n";
// A call target naming no class (`reseal`): a helper that types nothing calls the method on an
// object its caller in another module binds to a class defining it, in a third module.
const SEALER: &str = "class Sealer:\n    def reseal(self):\n        return None\n";
// The class of an object typed with a class of another module: `type(obj)` and a lambda's
// closure cell.
const SEAL_TYPE: &str = "from pkg.seal import Seal\n\n\ndef crack_type(s: Seal):\n    type(s).break_open(s)\n\n\ndef peek_later(s: Seal):\n    return lambda: s.code\n";
const RESEAL_HELPER: &str = "def redo(s):\n    s.reseal()\n";
const RESEAL_USE: &str = "from pkg.reseal_helper import redo\nfrom pkg.sealer import Sealer\n\n\ndef again(s: Sealer):\n    redo(s)\n";
const STRICT_USE: &str = "from pkg.model import Registry\nfrom pkg.strict_ops import _reset\n\n\ndef run(r: Registry):\n    _reset(r)\n";

// Files: a module a caller already imports is created, then deleted; a stub, then a package of
// the same name, is put next to a module, then removed.
const USES_EXTRA: &str = "from pkg.extra import slow\n\n\nasync def go():\n    return slow()\n";
const EXTRA: &str = "import time\n\n\ndef slow():\n    time.sleep(1)\n";
const SVC: &str =
    "import requests\n\n\ndef ping():\n    return requests.get(\"https://example.com\")\n";
const SVC_STUB: &str = "def ping() -> None: ...\n";
const SVC_PACKAGE: &str = "def ping():\n    return None\n";
const SVC_USER: &str = "from pkg.svc import ping\n\n\nasync def poll():\n    return ping()\n";

// Declarations: a module global instance stored on `self`, a return type another module's
// attribute type comes from, a class family across modules, and an override in a subclass
// module (class hierarchy analysis).
const CONF: &str = "import requests\n\nsession = requests.Session()\n";
const API: &str = "from pkg.conf import session\n\n\nclass Api:\n    def __init__(self):\n        self.http = session\n\n    async def get(self):\n        return self.http.get(\"https://example.com\")\n";
const ENGINES: &str = "import time\n\n\nclass Engine:\n    def run(self):\n        return 1\n\n\nclass Turbo:\n    def run(self):\n        time.sleep(1)\n\n\ndef make() -> Engine:\n    return Engine()\n";
const HOLDER: &str = "from pkg.engines import make\n\n\nclass Holder:\n    def __init__(self):\n        self.engine = make()\n";
const GARAGE: &str =
    "from pkg.holder import Holder\n\n\nasync def drive(h: Holder):\n    return h.engine.run()\n";
const BASE: &str = "from functools import cached_property\n\n\nclass Base:\n    def __init__(self):\n        self.items = []\n\n    @cached_property\n    def count(self):\n        return len(self.items)\n";
const BASE_CONSTANT: &str = "from functools import cached_property\n\n\nclass Base:\n    def __init__(self):\n        self.items = []\n\n    @cached_property\n    def count(self):\n        return 0\n";
const DERIVED: &str = "from pkg.base import Base\n\n\nclass Derived(Base):\n    def push(self, x):\n        self.items.append(x)\n";
// `MUT101` on a value the cache holds by reference: a cached property returns a tuple holding
// `self.items` and a mixin helper's result; a subclass in a third module changes `items` in
// place. The cache is stale once the helper reads `items`.
const MIXIN: &str = "class Mixin:\n    def _extra(self):\n        return 0\n";
const MIXIN_READING: &str = "class Mixin:\n    def _extra(self):\n        return len(self.items)\n";
const HOLDER_BASE: &str = "from functools import cached_property\n\nfrom pkg.mixin import Mixin\n\n\nclass Holding(Mixin):\n    def __init__(self):\n        self.items = []\n\n    @cached_property\n    def pair(self):\n        return (self.items, self._extra())\n";
const HOLDER_SUB: &str = "from pkg.holding import Holding\n\n\nclass Sub(Holding):\n    def push(self, x):\n        self.items.append(x)\n";
// A cached property holding `items` calls a mixin helper in another module for what it does
// (result discarded); a subclass in a third module changes `items` in place. The cache is stale
// once the helper writes an attribute the getter returns.
const PREP_MIXIN: &str =
    "class PrepMixin:\n    def _prepare(self):\n        print(len(self.items))\n";
const PREP_MIXIN_WRITING: &str =
    "class PrepMixin:\n    def _prepare(self):\n        self.count = len(self.items)\n";
const PREPARED: &str = "from functools import cached_property\n\nfrom pkg.prep_mixin import PrepMixin\n\n\nclass Prepared(PrepMixin):\n    def __init__(self):\n        self.items = []\n        self.count = 0\n\n    @cached_property\n    def view(self):\n        self._prepare()\n        return (self.items, self.count)\n";
const PREP_SUB: &str = "from pkg.prepared import Prepared\n\n\nclass Grown(Prepared):\n    def push(self, x):\n        self.items.append(x)\n";
// A cached property returns an instance of a class in another module constructed with
// `self._adj`, which a method changes in place. The cache is stale once that class's
// `__init__` copies the dict.
const ADJ_VIEW: &str = "class AdjView:\n    def __init__(self, d):\n        self._d = d\n";
const ADJ_VIEW_COPYING: &str =
    "class AdjView:\n    def __init__(self, d):\n        self._d = dict(d)\n";
const ADJ_VIEW_INHERITING: &str =
    "from pkg.adj_base import AdjBase\n\n\nclass AdjView(AdjBase):\n    pass\n";
const ADJ_BASE: &str = "class AdjBase:\n    def __init__(self, d):\n        self._d = d\n";
const ADJ_BASE_COPYING: &str =
    "class AdjBase:\n    def __init__(self, d):\n        self._d = dict(d)\n";
// The base's `__init__` calls a method of a mixin in a fourth module after storing the object:
// the object stays held while that method only reads, and not once it rebinds the attribute.
const ADJ_BASE_CHECKING: &str = "from pkg.adj_helper import AdjHelper\n\n\nclass AdjBase(AdjHelper):\n    def __init__(self, d):\n        self._d = d\n        self._check()\n";
const ADJ_HELPER: &str = "class AdjHelper:\n    def _check(self):\n        if not isinstance(self._d, dict):\n            raise TypeError(\"d\")\n";
const ADJ_HELPER_REBINDING: &str =
    "class AdjHelper:\n    def _check(self):\n        self._d = dict(self._d)\n";
const ADJ_GRAPH: &str = "from functools import cached_property\n\nfrom pkg.adj_view import AdjView\n\n\nclass Graph:\n    def __init__(self):\n        self._adj = {}\n\n    @cached_property\n    def adj(self):\n        return AdjView(self._adj)\n\n    def add_node(self, n):\n        self._adj[n] = {}\n";
const SHAPE: &str = "class Shape:\n    def area(self):\n        return 0\n";
const SQUARE: &str = "import time\n\nfrom pkg.shape import Shape\n\n\nclass Square(Shape):\n    def side(self):\n        time.sleep(1)\n";
const DRAW: &str =
    "from pkg.shape import Shape\n\n\nasync def render(s: Shape):\n    return s.area()\n";

// A package re-exports classes of its submodule (`from pkg.ui.impl import ...` in
// `pkg/ui/__init__.py`); another module uses them through the package only. A method becomes a
// property getter (read from an `async def`, read by `__hash__`), and a class gains a base.
const UI_INIT: &str = "from pkg.ui.impl import Labeled, Widget\n";
const UI_BASE: &str =
    "import time\n\n\nclass Refreshing:\n    def refresh(self):\n        time.sleep(1)\n";
const UI_IMPL: &str = "import requests\n\nfrom pkg.ui.base import Refreshing\n\n\nclass Widget:\n    def data(self):\n        return requests.get(\"https://example.com\")\n\n\nclass Labeled:\n    def __init__(self, name):\n        self.name = name\n\n    def label(self):\n        return self.name\n";
const CONSUMER: &str = "from pkg.ui import Labeled, Widget\n\n\nasync def show(w: Widget):\n    return w.data\n\n\nasync def update(w: Widget):\n    return w.refresh()\n\n\nclass Tag(Labeled):\n    def __hash__(self):\n        return hash(self.label)\n\n    def rename(self, name):\n        self.name = name\n";

// `MUT108`: a dataclass whose field a helper in another module changes in place becomes frozen,
// and a decorator in a third module becomes a `dataclass_transform(frozen_default=True)`.
const RECORDS: &str = "from typing import dataclass_transform\n\n\n@dataclass_transform()\ndef record(cls):\n    return cls\n";
const FROZEN_MODEL: &str = "from dataclasses import dataclass, field\n\nfrom pkg.frozen.records import record\n\n\n@dataclass\nclass Config:\n    tags: list[str] = field(default_factory=list)\n\n\n@record\nclass Entry:\n    names: list[str]\n";
const FROZEN_HELPERS: &str = "def add_default(tags):\n    tags.append(\"default\")\n\n\ndef clear_names(entry):\n    entry.names.clear()\n";
const CONFIGURE: &str = "from pkg.frozen.helpers import add_default, clear_names\nfrom pkg.frozen.model import Config, Entry\n\n\ndef configure(config: Config) -> None:\n    add_default(config.tags)\n\n\ndef reset(entry: Entry) -> None:\n    clear_names(entry)\n";
// `MUT108` of a field every construction fills with an object rejecting changes
// (`ModuleDecls::field_values`): the construction in another module switches between a
// `MappingProxyType` and a dict.
/// `MUT121` (opt-in, enabled in the project's configuration): a class in one module whose
/// `__getstate__` leaves `_lock` out, and a subclass in another that reads it. The state turns
/// into a comprehension filtering the namespace, which keeps `_lock` and leaves it out again
/// (the state keys fact), the base's `__init__` stops and starts storing `_lock` (the
/// cross-module init fact), then the base gains a `__setstate__` that sets it again.
fn steps_mut121() -> Vec<Step> {
    let base_with = |init: &str, state: &str, more: &str| {
        format!(
            "import threading\n\n\nclass Base:\n    def __init__(self) -> None:\n{init}\n\n    def __getstate__(self):\n        return {state}\n{more}"
        )
    };
    let filtered = "{k: v for k, v in self.__dict__.items() if k != \"_lock\"}";
    let base = |init: &str, more: &str| base_with(init, filtered, more);
    let stores = "        self._lock = threading.Lock()";
    let child = "from pkg.restored.base import Base\n\n\nclass Child(Base):\n    def use(self) -> None:\n        with self._lock:\n            pass\n";
    let setstate = "\n    def __setstate__(self, state) -> None:\n        self.__dict__.update(state)\n        self._lock = threading.Lock()\n";
    vec![
        Step::new(
            "a subclass in another module reads what the base's state leaves out",
            vec![
                Action::Create("pkg/restored/__init__.py", String::new()),
                Action::Create("pkg/restored/base.py", base_with(stores, "{}", "")),
                Action::Create("pkg/restored/child.py", child.to_owned()),
            ],
        )
        .present(&[("pkg/restored/child.py", "MUT121")]),
        Step::new(
            "the state becomes a comprehension that keeps every key",
            vec![Action::Save(
                "pkg/restored/base.py",
                base_with(stores, "{k: v for k, v in self.__dict__.items()}", ""),
            )],
        )
        .absent(&[("pkg/restored/child.py", "MUT121")]),
        Step::new(
            "the comprehension leaves the attribute out",
            vec![Action::Save("pkg/restored/base.py", base(stores, ""))],
        )
        .present(&[("pkg/restored/child.py", "MUT121")]),
        Step::new(
            "the base's __init__ no longer stores the attribute",
            vec![Action::Save(
                "pkg/restored/base.py",
                base("        pass", ""),
            )],
        )
        .absent(&[("pkg/restored/child.py", "MUT121")]),
        Step::new(
            "the base's __init__ stores it again",
            vec![Action::Save("pkg/restored/base.py", base(stores, ""))],
        )
        .present(&[("pkg/restored/child.py", "MUT121")]),
        Step::new(
            "the base gains a __setstate__ that sets it",
            vec![Action::Save("pkg/restored/base.py", base(stores, setstate))],
        )
        .absent(&[("pkg/restored/child.py", "MUT121")]),
    ]
}

const HELD_MODEL: &str = "from collections.abc import Mapping\nfrom dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass Held:\n    meta: Mapping[str, int]\n";
const HELD_MAKE: &str = "from types import MappingProxyType\n\nfrom pkg.held.model import Held\n\n\ndef make() -> Held:\n    return Held(MappingProxyType({}))\n";
const HELD_WRITE: &str = "from typing import Any, cast\n\nfrom pkg.held.model import Held\n\n\ndef write(held: Held) -> None:\n    cast(\"Any\", held.meta)[\"n\"] = 1\n";

// `MUT120`: a read-only view (a protocol of properties without a setter) in one module, helpers
// that do not see its type in a second, and a function holding the view in a third.
const RO_VIEW: &str = "from collections.abc import Mapping\nfrom typing import Protocol\n\n\nclass FieldView(Protocol):\n    @property\n    def required(self) -> bool: ...\n\n    @property\n    def extras(self) -> Mapping[str, object]: ...\n";
const RO_VIEW_HELPERS: &str = "def flip(field):\n    return field.required\n\n\ndef tag(field):\n    field.extras[\"k\"] = 1\n";
const RO_VIEW_DECIDE: &str = "from pkg.roview.helpers import flip, tag\nfrom pkg.roview.model import FieldView\n\n\ndef decide(field: FieldView) -> None:\n    flip(field)\n    tag(field)\n";

// Where a body runs: a helper an `async def` in another module awaits gains an offloading
// decorator (`@sync_to_async`, `FunctionDecl::offloaded_by`), and a helper whose result an
// `async def` iterates turns into a generator (`EffectSummary::is_generator`): the report moves
// from the call to the iteration.
const OFFLOAD: &str = "import requests\n\n\ndef fetch_profile():\n    return requests.post(\"https://example.com\")\n";
const OFFLOAD_DECORATED: &str = "import requests\nfrom asgiref.sync import sync_to_async\n\n\n@sync_to_async\ndef fetch_profile():\n    return requests.post(\"https://example.com\")\n";
const VIEW: &str = "from pkg.offload import fetch_profile\n\n\nasync def view():\n    return await fetch_profile()\n";
// A function run on a worker thread, awaited per item in another module (`EFF103`).
const WORKER_OPS: &str = "from asgiref.sync import sync_to_async\nfrom sqlalchemy.orm import Session\n\n\n@sync_to_async\ndef load(session: Session, i):\n    return i\n";
const WORKER_VIEW: &str = "from pkg.worker_ops import load\n\n\nasync def load_all(session, ids):\n    for i in ids:\n        await load(session, i)\n";
// A retry loop going round on the `None` of a function in another module: it is a retry
// while that function returns `None` only from its `except` clause (`ReturnFact::none_after_catch`).
const RETRY_ATTEMPT: &str = "import httpx\n\n\ndef next_attempt(ready: bool) -> httpx.Client | None:\n    try:\n        return httpx.Client()\n    except ValueError:\n        return None\n";
const RETRY_ATTEMPT_UNREADY: &str = "import httpx\n\n\ndef next_attempt(ready: bool) -> httpx.Client | None:\n    if not ready:\n        return None\n    return httpx.Client()\n";
const RETRY_LOOP: &str = "from pkg.retry_attempt import next_attempt\n\n\ndef open_stream(url: str) -> bytes:\n    while True:\n        if (client := next_attempt(True)) is None:\n            continue\n        return client.get(url).content\n";
// The same loop awaiting a coroutine function of another module (`FunctionDecl::is_async`): what
// `await` gives is what the function returns.
const ARETRY_ATTEMPT: &str = "import httpx\n\n\nasync def next_attempt(ready: bool) -> httpx.Client | None:\n    try:\n        return httpx.Client()\n    except ValueError:\n        return None\n";
const ARETRY_ATTEMPT_UNREADY: &str = "import httpx\n\n\nasync def next_attempt(ready: bool) -> httpx.Client | None:\n    if not ready:\n        return None\n    return httpx.Client()\n";
const ARETRY_LOOP: &str = "from pkg.aretry_attempt import next_attempt\n\n\nasync def open_stream(url: str) -> bytes:\n    while True:\n        if (client := await next_attempt(True)) is None:\n            continue\n        return client.get(url).content\n";
// A loop calling a hook on each item, the item's class in one module and its overrides in two
// others (`Dispatch::item_overrides`): each item runs its own class's implementation, so the
// loop queries per iteration only when the class's own implementation or every override does.
const HOOK_BASE: &str = "import sqlite3\n\n\nclass Capability:\n    def after_run(self, conn: sqlite3.Connection, result: int) -> int:\n        return result\n";
const HOOK_STORE: &str = "import sqlite3\n\nfrom pkg.hook_base import Capability\n\n\nclass Persistence(Capability):\n    def after_run(self, conn: sqlite3.Connection, result: int) -> int:\n        conn.execute(\"INSERT INTO runs VALUES (?)\", (result,))\n        return result\n";
const HOOK_COUNT: &str = "import sqlite3\n\nfrom pkg.hook_base import Capability\n\n\nclass Counter(Capability):\n    def after_run(self, conn: sqlite3.Connection, result: int) -> int:\n        return result + 1\n";
const HOOK_LOOP: &str = "import sqlite3\n\nfrom pkg.hook_base import Capability\n\n\ndef run_all(conn: sqlite3.Connection, capabilities: list[Capability], result: int) -> int:\n    for capability in capabilities:\n        result = capability.after_run(conn, result)\n    return result\n";
const RANK_KEY: &str =
    "from sqlalchemy.orm import Session\n\n\ndef rank(session: Session, i):\n    return i\n";
const RANK_USER: &str = "from functools import partial\n\nfrom pkg.rank_key import rank\n\n\ndef ordered(session, ids):\n    return sorted(ids, key=partial(rank, session))\n";
const FEED: &str =
    "import httpx\n\n\ndef rows():\n    return [httpx.get(\"https://example.com\")]\n";
const FEED_GENERATOR: &str =
    "import httpx\n\n\ndef rows():\n    yield httpx.get(\"https://example.com\")\n";
// A task factory's argument from another module (`EFF107`): `ensure_future` of a plain method's
// result makes no new task (`FunctionDecl::makes_no_coroutine`), of an `async def`'s or a
// decorated method's result it may.
const WAITS: &str = "import asyncio\n\n\ndef logged(fn):\n    return fn\n\n\nclass Event:\n    def wait(self):\n        return asyncio.get_running_loop().create_future()\n";
const WAITS_ASYNC: &str = "import asyncio\n\n\ndef logged(fn):\n    return fn\n\n\nclass Event:\n    async def wait(self):\n        await asyncio.sleep(0)\n";
const WAITS_DECORATED: &str = "import asyncio\n\n\ndef logged(fn):\n    return fn\n\n\nclass Event:\n    @logged\n    def wait(self):\n        return asyncio.get_running_loop().create_future()\n";
const WAITER: &str = "import asyncio\n\nfrom pkg.waits import Event\n\n\nasync def watch(e: Event):\n    f = asyncio.ensure_future(e.wait())\n    await asyncio.sleep(0)\n";
const FEED_USER: &str = "from pkg.feed import rows\n\n\nasync def stream():\n    pending = rows()\n    for row in pending:\n        print(row)\n";
// A private generator writing a guarded attribute, handed to a helper in another module: its
// write runs where the helper iterates it, and it reports itself once the helper stops.
const FILLS: &str = "from pkg.model import Registry\n\n\ndef _fill(r: Registry):\n    r.entries.append(1)\n    yield r\n";
const DRAIN: &str = "def drain(g):\n    for _ in g:\n        pass\n";
const DRAIN_RETURNING: &str = "def drain(g):\n    return g\n";
const HANDOFF: &str = "from pkg.drain import drain\nfrom pkg.fills import _fill\nfrom pkg.model import Registry\n\n\ndef hand(r: Registry):\n    drain(_fill(r))\n";
// `MUT202` / `MUT114`: a wrapper in another module starts returning a declared producer's value
// (or an `@lru_cache` result), and stops again. `MUT208`: a helper in another module stops
// announcing a change its caller makes, and a caller in another module stops announcing after
// calling a public writer.
const CATALOG: &str = "from functools import lru_cache\n\n\nclass Catalog:\n    def entry(self, key) -> dict:\n        return {}\n\n    def fresh(self, key) -> dict:\n        return {}\n\n\n@lru_cache\ndef defaults() -> dict:\n    return {}\n";
const LOOKUP: &str = "from pkg.catalog import Catalog, defaults\n\n\ndef find(c: Catalog, key) -> dict:\n    return c.fresh(key)\n";
const LOOKUP_SHARED: &str = "from pkg.catalog import Catalog, defaults\n\n\ndef find(c: Catalog, key) -> dict:\n    return c.entry(key)\n";
const LOOKUP_CACHED: &str = "from pkg.catalog import Catalog, defaults\n\n\ndef find(c: Catalog, key) -> dict:\n    return defaults()\n";
const LOOKUP_BOTH: &str = "from pkg.catalog import Catalog, defaults\n\n\ndef find(c: Catalog, key) -> dict:\n    if key:\n        return c.entry(key)\n    return defaults()\n";
const LOOKUP_SHARED_ITEM: &str = "from pkg.catalog import Catalog, defaults\n\n\ndef find(c: Catalog, key) -> dict:\n    return c.entry(key)[\"inner\"]\n";
// `MUT114`: a method of a cached object in another module fills the object's own memo, then
// changes its state instead.
const GLYPHS: &str = "from functools import lru_cache\n\n\nclass Glyphs:\n    def __init__(self):\n        self._width_cache = {}\n        self.seen = []\n\n    def width(self, ch):\n        if ch not in self._width_cache:\n            self._width_cache[ch] = len(ch)\n        return self._width_cache[ch]\n\n\n@lru_cache\ndef shared_glyphs() -> Glyphs:\n    return Glyphs()\n";
const GLYPHS_RECORDING: &str = "from functools import lru_cache\n\n\nclass Glyphs:\n    def __init__(self):\n        self._width_cache = {}\n        self.seen = []\n\n    def width(self, ch):\n        self.seen.append(ch)\n        return len(ch)\n\n\n@lru_cache\ndef shared_glyphs() -> Glyphs:\n    return Glyphs()\n";
// It records the first character only, in a lazy initialization that sets a flag on every way
// out of it, then on one path only.
const GLYPHS_RECORDING_ONCE: &str = "from functools import lru_cache\n\n\nclass Glyphs:\n    def __init__(self):\n        self._width_cache = {}\n        self.seen = []\n        self._started = False\n\n    def width(self, ch):\n        if not self._started:\n            self.seen.append(ch)\n            self._started = True\n        return len(ch)\n\n\n@lru_cache\ndef shared_glyphs() -> Glyphs:\n    return Glyphs()\n";
const GLYPHS_RECORDING_UNTIL_SET: &str = "from functools import lru_cache\n\n\nclass Glyphs:\n    def __init__(self):\n        self._width_cache = {}\n        self.seen = []\n        self._started = False\n\n    def width(self, ch):\n        if not self._started:\n            self.seen.append(ch)\n            if ch:\n                self._started = True\n        return len(ch)\n\n\n@lru_cache\ndef shared_glyphs() -> Glyphs:\n    return Glyphs()\n";
// `MUT114`: a method of that name the cached object's class in another module defines runs on
// `reverse()`, in place of the builtin `list.reverse`.
const GLYPHS_REVERSING: &str = "from functools import lru_cache\n\n\nclass Glyphs:\n    def __init__(self):\n        self._width_cache = {}\n        self.seen = []\n\n    def width(self, ch):\n        if ch not in self._width_cache:\n            self._width_cache[ch] = len(ch)\n        return self._width_cache[ch]\n\n    def reverse(self):\n        return list(reversed(self.seen))\n\n\n@lru_cache\ndef shared_glyphs() -> Glyphs:\n    return Glyphs()\n";
const GLYPH_FLIP: &str =
    "from pkg.glyphs import shared_glyphs\n\n\ndef flip():\n    return shared_glyphs().reverse()\n";
const GLYPH_USER: &str = "from pkg.glyphs import shared_glyphs\n\n\ndef measure(text):\n    return sum(shared_glyphs().width(ch) for ch in text)\n\n\ndef first(text):\n    return shared_glyphs().width(text[0])\n";
// `MUT114`: whether a cached function in another module hands out a list on every return
// (`EffectSummary::cached_result`) decides which claim the caller's report states.
const FIELDS: &str = "from functools import lru_cache\n\n\n@lru_cache\ndef fields(name):\n    return [name, \"id\"]\n";
const FIELDS_MAYBE: &str = "from functools import lru_cache\n\n\n@lru_cache\ndef fields(name):\n    if not name:\n        return None\n    return [name, \"id\"]\n";
const FIELDS_USER: &str = "from pkg.fields import fields\n\n\ndef extended(name):\n    result = fields(name)\n    result.append(\"extra\")\n    return result\n";
// `MUT114` by tuple position: a wrapper in another module returns a cached value on one exit and a
// tuple on another, the value at the tuple's second position copied or shared.
const PAIR: &str = "from functools import lru_cache\n\n\n@lru_cache\ndef configs(key):\n    return {key: {\"flag\": 1}}\n\n\ndef bundle(key, both):\n    up = configs(key)\n    if both:\n        return up, dict(**configs(-key))\n    return up\n";
const PAIR_SHARED: &str = "from functools import lru_cache\n\n\n@lru_cache\ndef configs(key):\n    return {key: {\"flag\": 1}}\n\n\ndef bundle(key, both):\n    up = configs(key)\n    if both:\n        return up, configs(-key)\n    return up\n";
const PAIR_USER: &str = "from pkg.pair import bundle\n\n\ndef use(key):\n    _, down = bundle(key, True)\n    down.pop(key)\n";
// `MUT114` by the exit a constant argument takes: the wrapper's tuple exit, then its cached exit,
// is behind the test the call's `True` passes.
const PAIR_FLIPPED: &str = "from functools import lru_cache\n\n\n@lru_cache\ndef configs(key):\n    return {key: {\"flag\": 1}}\n\n\ndef bundle(key, both):\n    up = configs(key)\n    if not both:\n        return up, dict(**configs(-key))\n    return up\n";
const PAIR_PICKED: &str =
    "from pkg.pair import bundle\n\n\ndef pick(key):\n    bundle(key, True)[1].pop(key)\n";
// `MUT114` at a position counted from the end: the tuple a function in another module returns
// grows by one element, so the caller's `[-2]` reads a fresh value instead of the cached one.
const ENDS: &str =
    "from pkg.pair import configs\n\n\ndef ends(key):\n    return configs(key), {}\n";
const ENDS_LONGER: &str =
    "from pkg.pair import configs\n\n\ndef ends(key):\n    return configs(key), {}, {}\n";
const ENDS_USER: &str =
    "from pkg.ends import ends\n\n\ndef last_but_one(key):\n    ends(key)[-2].pop(key)\n";
// `MUT114` through a constant slice: a wrapper returns the first item of the last two elements of
// that tuple, the cached value while the tuple has two elements.
const ENDS_SLICED: &str = "from pkg.ends import ends\n\n\ndef last_two_first(key):\n    return ends(key)[-2:][0]\n\n\ndef use(key):\n    last_two_first(key).pop(key)\n";
// `MUT114`: a method in another module that fills a memo of its own hands out what the memo
// keeps (`EffectSummary::result_cache`), then a copy of it.
const MEMO_STORE: &str = "class Store:\n    def __init__(self):\n        self._cache = {}\n\n    def entry(self, key) -> dict:\n        if key not in self._cache:\n            self._cache[key] = {\"key\": key}\n        return self._cache[key]\n";
const MEMO_STORE_COPYING: &str = "import copy\n\n\nclass Store:\n    def __init__(self):\n        self._cache = {}\n\n    def entry(self, key) -> dict:\n        if key not in self._cache:\n            self._cache[key] = {\"key\": key}\n        return copy.deepcopy(self._cache[key])\n";
const MEMO_USER: &str = "from pkg.memo_store import Store\n\n\ndef label(s: Store, key):\n    s.entry(key)[\"label\"] = 1\n";
const TAGGER: &str = "from pkg.catalog import Catalog\nfrom pkg.lookup import find\n\n\ndef tag(c: Catalog, key):\n    find(c, key)[\"tag\"] = 1\n";
const NODES: &str = "class Node:\n    def __init__(self):\n        self.kids = []\n\n\nclass Index:\n    def refresh(self):\n        self.stale = False\n\n\ndef attach(node: Node, kid):\n    node.kids.append(kid)\n";
// A class an `invalidation` target names by its module (`pkg.dials.*.level`): written in
// another module directly and through an untyped helper of a third.
const DIALS: &str = "class Gauge:\n    def __init__(self) -> None:\n        self.level = 0\n\n\ndef recalibrate() -> None: ...\n";
const DIALS_REEXPORT: &str =
    "from pkg.dials_impl import Gauge\n\n\ndef recalibrate() -> None: ...\n";
const DIALS_IMPL: &str = "class Gauge:\n    def __init__(self) -> None:\n        self.level = 0\n";
const DIAL_OPS: &str = "def set_level(obj) -> None:\n    obj.level = 2\n";
const DIAL_USER: &str = "from pkg.dial_ops import set_level\nfrom pkg.dials import Gauge\n\n\ndef turn(g: Gauge) -> None:\n    g.level = 1\n\n\ndef push(g: Gauge) -> None:\n    set_level(g)\n";
const ANNOUNCE: &str =
    "from pkg.nodes import Index\n\n\ndef announce(index: Index):\n    index.refresh()\n";
const ANNOUNCE_SILENT: &str =
    "from pkg.nodes import Index\n\n\ndef announce(index: Index):\n    return index\n";
const GROW: &str = "from pkg.announce import announce\nfrom pkg.nodes import Index, Node, attach\n\n\ndef grow(index: Index, node: Node, kid):\n    node.kids.append(kid)\n    announce(index)\n\n\ndef adopt(index: Index, node: Node, kid):\n    attach(node, kid)\n    index.refresh()\n";
const GROW_SILENT_ADOPT: &str = "from pkg.announce import announce\nfrom pkg.nodes import Index, Node, attach\n\n\ndef grow(index: Index, node: Node, kid):\n    node.kids.append(kid)\n    announce(index)\n\n\ndef adopt(index: Index, node: Node, kid):\n    attach(node, kid)\n";
// A public writer two calls below the function that announces its change, each in its own module.
const GRAFT: &str =
    "from pkg.nodes import Node\n\n\ndef graft(node: Node, kid):\n    node.kids.append(kid)\n";
const RELAY: &str = "from pkg.graft import graft\nfrom pkg.nodes import Node\n\n\ndef forward(node: Node, kid):\n    graft(node, kid)\n";
const PLANTER: &str = "from pkg.nodes import Index, Node\nfrom pkg.relay import forward\n\n\ndef plant(index: Index, node: Node, kid):\n    forward(node, kid)\n    index.refresh()\n";
// A private helper of another module becomes a generator: its write moves from its call, before
// the invalidator, to the iteration after it.
const KID_GEN: &str = "from pkg.nodes import Node\n\n\ndef _grow_kids(node: Node, kid):\n    node.kids.append(kid)\n    return [kid]\n";
const KID_GEN_GENERATOR: &str = "from pkg.nodes import Node\n\n\ndef _grow_kids(node: Node, kid):\n    node.kids.append(kid)\n    yield kid\n";
// A helper of another module starts changing the argument it does not type in place: the
// caller's argument is a target field, so the caller writes it.
const KID_COUNT: &str = "def _count(xs):\n    return len(xs)\n";
const KID_COUNT_APPENDING: &str = "def _count(xs):\n    xs.append(0)\n    return len(xs)\n";
const KID_STOCK: &str = "from pkg.kid_count import _count\nfrom pkg.nodes import Node\n\n\ndef stock(node: Node):\n    return _count(node.kids)\n";
const KID_USER: &str = "from pkg.kid_gen import _grow_kids\nfrom pkg.nodes import Index, Node\n\n\ndef plant_all(index: Index, node: Node, kid):\n    pending = _grow_kids(node, kid)\n    index.refresh()\n    for _ in pending:\n        pass\n";
// Helpers handed a typed field (`EFF201` / `MUT201` `indirect_helper` writes): `refill` only
// leaves the change to `empty`, which the boundary and the owner allow, then also changes the
// list itself. Its summary already says that it changes its parameter, so it stays the same.
const RACK: &str = "class Rack:\n    def __init__(self):\n        self.items = []\n";
const RACK_OPS: &str = "def empty(xs):\n    xs.clear()\n\n\ndef refill(xs):\n    empty(xs)\n";
const RACK_VIEW: &str = "from pkg.rack import Rack\nfrom pkg.rack_ops import refill\n\n\ndef show(s: Rack):\n    refill(s.items)\n";
// A private method of a `Registry` subclass filling the entries of its own `self` in a
// generator expression, which reads `self` from a closure cell, and a subclass in another module
// whose initializer calls it (`steps_captured_parameters`).
const REG_LOAD: &str = "from pkg.model import Registry\n\n\nclass Loading(Registry):\n    def _load(self, peer: Registry, xs):\n        any(self.entries.append(x) for x in xs)\n";
const REG_SUB: &str = "from pkg.model import Registry\nfrom pkg.reg_load import Loading\n\n\nclass Loaded(Loading):\n    def __init__(self, other: Registry, xs):\n        super().__init__()\n        self._load(other, xs)\n";
// Inherited writers (`MUT101`): a subclass in another module gains a cached property that an
// inherited method's write leaves stale, then overrides that method.
const NAMED: &str = "class Named:\n    def __init__(self, name):\n        self.name = name\n\n    def rename(self, name):\n        self.name = name\n";
const LABELED: &str = "from pkg.named import Named\n\n\nclass Labeled(Named):\n    pass\n";
const LABELED_CACHED: &str = "from functools import cached_property\n\nfrom pkg.named import Named\n\n\nclass Labeled(Named):\n    @cached_property\n    def label(self):\n        return self.name.upper()\n";
const PLANTER_SILENT: &str = "from pkg.nodes import Index, Node\nfrom pkg.relay import forward\n\n\ndef plant(index: Index, node: Node, kid):\n    forward(node, kid)\n";
// Two-phase initialization (`MUT101`): an `__init__` of a subclass in another module starts and
// stops calling a private writer of its base.
const SHEET: &str = "from functools import cached_property\n\n\nclass Sheet:\n    def __init__(self):\n        self.cells = []\n\n    @cached_property\n    def size(self):\n        return len(self.cells)\n\n    def _reset(self):\n        self.cells = []\n";
const GRID: &str = "from pkg.sheet import Sheet\n\n\nclass Grid(Sheet):\n    pass\n";
const GRID_RESETTING: &str = "from pkg.sheet import Sheet\n\n\nclass Grid(Sheet):\n    def __init__(self):\n        super().__init__()\n        self._reset()\n";
const GRID_INITIALIZING: &str = "from pkg.sheet import Sheet\n\n\nclass Grid(Sheet):\n    def __init__(self):\n        super().__init__()\n";
// What `MUT107` takes from a `__hash__` and an `__init__` in another module: whether the hash
// hands an attribute whole to `hash()` (an in-place change of it is then the value's own), which
// private helpers initialization runs through others, and whether a class between the writer and
// the hash defines `__eq__` alone (its instances cannot be hashed).
const STAMP: &str = "class Stamp:\n    def __init__(self, parts):\n        self.parts = parts\n        self.name = \"\"\n        self._load(parts)\n\n    def __hash__(self):\n        return hash((self.parts, self.name)) ^ len(self.parts)\n\n    def _load(self, parts):\n        self.loaded = True\n";
const STAMP_MIDDLE: &str = "from pkg.stamp import Stamp\n\n\nclass Middle(Stamp):\n    def _prepare(self, parts):\n        self._decode(parts)\n";
const STAMP_MIDDLE_EQ: &str = "from pkg.stamp import Stamp\n\n\nclass Middle(Stamp):\n    def __eq__(self, other):\n        return self is other\n\n    def _prepare(self, parts):\n        self._decode(parts)\n";
const STAMPED: &str = "from pkg.stamp_middle import Middle\n\n\nclass Stamped(Middle):\n    def add(self, part):\n        self.parts.append(part)\n\n    def _decode(self, parts):\n        self.name = str(parts)\n";

// Self reads on the writer's instances (`MUT101`): a mixin's cached property reads
// `getattr(self, "model", None)`, and a view naming `model = None` changes what the `model`
// property of a sibling view in another module reads.
const LOCALE_MIXIN: &str = "from functools import cached_property\n\n\nclass LocaleMixin:\n    @cached_property\n    def enabled(self):\n        return getattr(self, \"model\", None) is not None\n";
const LOCALE_VIEWS: &str = "from pkg.locale_mixin import LocaleMixin\n\n\nclass View:\n    def __init__(self, **kwargs):\n        self.kwargs = kwargs\n\n\nclass DeleteView(LocaleMixin, View):\n    model = None\n\n    def get_object(self):\n        self.kwargs[\"pk\"] = 2\n";
const LOCALE_SIBLING: &str = "from pkg.locale_mixin import LocaleMixin\nfrom pkg.locale_views import View\n\n\nclass EditTask(LocaleMixin, View):\n    @property\n    def model(self):\n        return self.kwargs.get(\"model\")\n";
const LOCALE_TASK: &str = "from pkg.locale_views import DeleteView\n\n\nclass DeleteTask(DeleteView):\n    @property\n    def model(self):\n        return self.kwargs.get(\"model\")\n";
const LOCALE_TASK_PLAIN: &str =
    "from pkg.locale_views import DeleteView\n\n\nclass DeleteTask(DeleteView):\n    pass\n";
// A mixin's cached property calls `self.read()`, which a subclass in another module may install
// from a class of the mixin's module (`read = Source.read`).
const INSTALL_MIXIN: &str = "from functools import cached_property\n\n\nclass Source:\n    def read(self):\n        return self.source\n\n\nclass SourceMixin:\n    @cached_property\n    def size(self):\n        return len(self.read())\n";
const INSTALL_VIEWS: &str = "from pkg.install_mixin import SourceMixin\n\n\nclass Reader(SourceMixin):\n    def __init__(self, source):\n        self.source = source\n\n    def read(self):\n        return []\n\n    def set_source(self, source):\n        self.source = source\n";
const INSTALL_TASK: &str = "from pkg.install_mixin import Source\nfrom pkg.install_views import Reader\n\n\nclass Task(Reader):\n    read = Source.read\n";
const INSTALL_TASK_PLAIN: &str =
    "from pkg.install_views import Reader\n\n\nclass Task(Reader):\n    pass\n";

// A class attribute earlier in the MRO (`MUT101`, `MUT111`): a mixin in another module binding a
// cached property's name replaces the property on the instances of the classes it is mixed into.
const SEARCH_BASE: &str = "from functools import cached_property\n\n\nclass BaseListing:\n    def __init__(self, query):\n        self.query = query\n\n    @cached_property\n    def is_searchable(self):\n        return bool(self.query)\n";
const SEARCH_MIXIN: &str = "class PageListingMixin:\n    is_searchable = True\n";
const SEARCH_MIXIN_PLAIN: &str = "class PageListingMixin:\n    pass\n";
const SEARCH_MIXIN_ONE_PATH: &str = "import os\n\n\nclass PageListingMixin:\n    if os.environ.get(\"SEARCH\"):\n        is_searchable = True\n";
const SEARCH_MIXIN_BOTH_PATHS: &str = "import os\n\n\nclass PageListingMixin:\n    if os.environ.get(\"SEARCH\"):\n        is_searchable = True\n    else:\n        is_searchable = False\n";
const SEARCH_VIEWS: &str = "from pkg.search_base import BaseListing\nfrom pkg.search_mixin import PageListingMixin\n\n\nclass PageIndex(PageListingMixin, BaseListing):\n    def set_query(self, query):\n        self.query = query\n";
const SEARCH_READER: &str = "from pkg.search_views import PageIndex\n\n\ndef searchable(index: PageIndex) -> bool:\n    return index.is_searchable\n";

// The classes a reader runs on (`MUT111`): a mixin's reader of a cached property that reaches
// `self.kwargs` only through the `model` cached property of one subclass of the view.
const FEATURE_VIEWS: &str = "from functools import cached_property\n\n\nclass PermissionChecked:\n    @cached_property\n    def permission_policy(self):\n        return getattr(self, \"model\", None) and str(self.model)\n\n\nclass EditView(PermissionChecked):\n    model = None\n\n    def __init__(self, **kwargs):\n        self.kwargs = kwargs\n\n    def get_object(self):\n        self.kwargs[\"pk\"] = str(self.kwargs[\"pk\"])\n        return self.kwargs\n\n\nclass EditTask(EditView):\n    @cached_property\n    def model(self):\n        return type(self.get_object())\n";
const FEATURE_MIXIN: &str = "class OptionalFeatures:\n    def get_available_actions(self):\n        return [\"publish\"] if self.permission_policy else []\n";
const FEATURE_CLASSES: &str = "from pkg.feature_mixin import OptionalFeatures\nfrom pkg.feature_views import EditView\n\n\nclass SnippetEdit(OptionalFeatures, EditView):\n    pass\n";
const FEATURE_CLASSES_TASK: &str = "from pkg.feature_mixin import OptionalFeatures\nfrom pkg.feature_views import EditTask, EditView\n\n\nclass SnippetEdit(OptionalFeatures, EditView):\n    pass\n\n\nclass TaskFeatures(OptionalFeatures, EditTask):\n    pass\n";

// Lazy initialization (`MUT101`): a cached property reads a connection only through a mixin
// helper in another module that initializes it lazily, so the lazy initialization of a
// subclass in a third module cannot find it unset after; the helper stops initializing it.
const CONN_MIXIN: &str = "class ConnMixin:\n    _conn = None\n\n    def _get_conn(self):\n        if self._conn is None:\n            self._conn = object()\n        return self._conn\n";
const CONN_MIXIN_READING: &str =
    "class ConnMixin:\n    _conn = None\n\n    def _get_conn(self):\n        return self._conn\n";
const CONN_CLIENT: &str = "from functools import cached_property\n\nfrom pkg.conn_mixin import ConnMixin\n\n\nclass Client(ConnMixin):\n    @cached_property\n    def db(self):\n        return self._get_conn()\n";
const CONN_POOLED: &str = "from pkg.conn_client import Client\n\n\nclass Pooled(Client):\n    def connect(self):\n        if self._conn is None:\n            self._conn = object()\n";

// Stores of keys found missing (`MUT101`): a cached property reads a dict only through a mixin
// helper in another module that reads it by item, so a subclass in a third module filling keys
// an absence test found missing cannot change what it read; the helper starts taking the length.
const BLOB_MIXIN: &str =
    "class BlobMixin:\n    def _blob(self, path):\n        return self._blobs[path]\n";
const BLOB_MIXIN_COUNTING: &str =
    "class BlobMixin:\n    def _blob(self, path):\n        return len(self._blobs)\n";
const BLOB_SIDE: &str = "from functools import cached_property\n\nfrom pkg.blob_mixin import BlobMixin\n\n\nclass Side(BlobMixin):\n    def __init__(self):\n        self._blobs = {}\n\n    @cached_property\n    def head(self):\n        return self._blob(\"head\")\n";
const BLOB_LOADER: &str = "from pkg.blob_side import Side\n\n\nclass Loader(Side):\n    def load(self, paths):\n        wanted = [p for p in paths if p not in self._blobs]\n        for p in wanted:\n            self._blobs[p] = p\n";
const BLOB_LOADER_GETTING: &str = "from pkg.blob_side import Side\n\n\nclass Loader(Side):\n    def load(self, paths):\n        wanted = [p for p in paths if not self._blobs.get(p)]\n        for p in wanted:\n            self._blobs[p] = p\n";

// Assumption A1(b): one module patching `builtins` makes no module trust builtin names, so the
// size-dependent rewrites that rely on them (`OPT110` builds a `set(...)`) are not proven.
const LOOPS: &str = "def member(n):\n    allowed = list(range(0, 50, 3))\n    hits = []\n    for p in range(n):\n        if p in allowed:\n            hits.append(p)\n    return hits\n";
const COMPAT: &str = "import builtins\n\nbuiltins.len = len\n";
// A stub never runs: its `import builtins` patches nothing.
const SPELLED_STUB: &str = "import builtins\n\n\ndef name(x: builtins.str) -> None: ...\n";

// Small displays other files read (`OPT112`): a module-level list another module scans in a
// loop, and an instance attribute whose class family (a subclass in a third module) may grow it.
const LEVELS: &str = "LEVELS = [\"low\", \"mid\", \"high\"]\n";
const LEVELS_GROWN: &str =
    "LEVELS = [\"low\", \"mid\", \"high\"]\n\n\ndef add(level):\n    LEVELS.append(level)\n";
// The rows a loop steps through (`OPT103`), by the class another module binds the cursor's name
// to: the rewrite is exact while it is `sqlite3.Cursor`, whose `execute` the catalog sizes, and
// heuristic once it is a project class ("Trip count open").
const STORAGE: &str = "from sqlite3 import Cursor\n";
const STORAGE_OWN: &str = "class Cursor:\n    def execute(self, query):\n        return [query]\n";
const ROWS_USER: &str = "from pkg.storage import Cursor\n\n\ndef ids(cursor: Cursor):\n    out = ()\n    for row in cursor.execute(\"SELECT id FROM t\"):\n        out = out + (row,)\n    return out\n";
// A module-level list its own loop treats as fixed, and the module that may grow it.
const QUEUE_CFG: &str =
    "import httpx\n\nQUEUE = []\n\n\ndef run():\n    for item in QUEUE:\n        httpx.Client()\n";
const QUEUE_FEEDER: &str =
    "from pkg import queue_cfg\n\n\ndef peek():\n    return len(queue_cfg.QUEUE)\n";
const QUEUE_FEEDER_GROWING: &str =
    "from pkg import queue_cfg\n\n\ndef feed(items):\n    queue_cfg.QUEUE.extend(items)\n";
const SCHEMA: &str = "import sqlite3\n\nSQL = \"CREATE TABLE t (x)\"\n\n\ndef setup(conn: sqlite3.Connection, rows):\n    for row in rows:\n        conn.execute(SQL)\n";
const SCHEMA_READER: &str = "from pkg import schema\n\n\ndef peek():\n    return schema.SQL\n";
const SCHEMA_REBINDING: &str =
    "from pkg import schema\n\n\ndef reconfigure():\n    schema.SQL = \"SELECT 1\"\n";
const QUEUE_READER: &str = "import httpx\n\nfrom pkg.queue_cfg import QUEUE\n\n\ndef each():\n    for item in QUEUE:\n        httpx.Client()\n";
const QUEUE_MAPPER: &str = "import httpx\n\nfrom pkg.queue_cfg import QUEUE\n\n\ndef each():\n    return list(map(lambda item: httpx.Client(), QUEUE))\n";
// `OPT113`'s exact tier needs advancing the inner loop to run no project code: a project
// subclass of `list` with its own `__iter__`, which an argument annotated `list` may be (R2),
// leaves it open.
const JOIN_USER: &str = "from pkg.rows import Row\n\n\ndef join(xs: list[Row], ys: list[Row]):\n    out = []\n    for a in xs:\n        for b in ys:\n            if a.k == b.k:\n                out.append(b)\n    return out\n";
// The compared key is a plain field of a class in another module, then a property.
const ROWS: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass Row:\n    k: int\n";
const ROWS_PROPERTY: &str = "class Row:\n    @property\n    def k(self):\n        return 1\n";
const LOUD_LIST: &str = "class LoudList(list):\n    def __iter__(self):\n        print(\"next\")\n        return super().__iter__()\n";
// `OPT113` proposes no index for a membership test that runs a project `__contains__`, which
// the class of the inner item may inherit from a base in another module.
const SPAN_BASE: &str = "class Spans(set):\n    pass\n";
const SPAN_BASE_CONTAINS: &str = "class Spans(set):\n    def __contains__(self, x):\n        return any(lo <= x <= hi for lo, hi in self)\n";
const SPAN_USER: &str = "from pkg.span_base import Spans\n\n\nclass Window(Spans):\n    pass\n\n\ndef count_hits(points: list[float], spans: list[Window]) -> int:\n    n = 0\n    for p in points:\n        for s in spans:\n            if p in s:\n                n += 1\n    return n\n";
const LEVELS_USER: &str = "from pkg.levels import LEVELS\n\n\ndef ranks(xs):\n    out = []\n    for x in xs:\n        out.append(LEVELS.index(x))\n    return out\n";
// A module body reads an imported name as a copy of its `Import`: its loop over the list is
// fixed while the list is.
const LEVELS_DOCS: &str =
    "import httpx\n\nfrom pkg.levels import LEVELS\n\nfor level in LEVELS:\n    httpx.Client()\n";
// A module-level tuple stays fixed whatever another module does with it (`chain` puts it in a
// list); a list another module hands to code that may grow it does not.
const STMTS: &str = "STATEMENTS = (\"create a\", \"create b\")\n";
const STMTS_LIST: &str = "STATEMENTS = [\"create a\", \"create b\"]\n";
const STMTS_CHAIN: &str = "from pkg.stmts import STATEMENTS\n\n\ndef chain():\n    out = []\n    out.append(STATEMENTS)\n    return out\n";
const STMTS_RUN: &str = "import httpx\n\nfrom pkg.stmts import STATEMENTS\n\n\ndef run():\n    for statement in STATEMENTS:\n        httpx.Client()\n";
const SNIFF: &str =
    "class Sniffer:\n    def __init__(self):\n        self.preferred = [\",\", \";\"]\n";
const SNIFF_MORE: &str = "from pkg.sniff import Sniffer\n\n\nclass Wider(Sniffer):\n    pass\n";
const SNIFF_MORE_GROWING: &str = "from pkg.sniff import Sniffer\n\n\nclass Wider(Sniffer):\n    def widen(self, d):\n        self.preferred.append(d)\n";
const SNIFF_USER: &str = "from pkg.sniff import Sniffer\n\n\ndef guess(s: Sniffer, rows):\n    for row in rows:\n        s.preferred.index(row)\n";
// A loop over a class tuple read through `self` (`EFF102`), fixed while no other module stores
// the attribute through an instance.
const STORE_TABLES: &str = "import httpx\n\n\nclass Store:\n    TABLES = (\"x\", \"y\")\n\n    def sync(self):\n        for t in self.TABLES:\n            httpx.Client()\n";
const STORE_PEEK: &str =
    "from pkg.store_tables import Store\n\n\ndef peek(s: Store):\n    return s.TABLES\n";
const STORE_FEED: &str = "from pkg.store_tables import Store\n\n\ndef feed(s: Store, rows):\n    s.TABLES = tuple(rows)\n";

// `MUT110` (default on): read-only parameters handed to helpers in other modules. Helpers start
// and stop changing their parameter in place (`append`, item assignment, `sort`, `reverse`), one
// call below the caller and two (a chain over three modules, whose end moves between functions),
// and a package re-exports a helper.
const RO_HELPERS: &str =
    "def push(items, x):\n    return x\n\n\ndef put(table, key):\n    return key\n";
const RO_HELPERS_MUTATING: &str =
    "def push(items, x):\n    items.append(x)\n\n\ndef put(table, key):\n    table[key] = 1\n";
const RO_CALLERS: &str = "from collections.abc import Mapping, Sequence\n\nfrom pkg.ro.helpers import push, put\n\n\ndef add(items: Sequence[int]) -> None:\n    push(items, 1)\n\n\ndef store(table: Mapping[str, int]) -> None:\n    put(table, \"k\")\n";
const RO_LOW: &str = "def sort_values(values):\n    return sorted(values)\n\n\ndef _reset(values):\n    values[0] = 0\n";
const RO_MID: &str =
    "from pkg.ro.low import sort_values\n\n\ndef relay(values):\n    sort_values(values)\n";
const RO_STATS: &str = "from collections.abc import Sequence\n\nfrom pkg.ro.mid import relay\n\n\ndef median(values: Sequence[float]) -> float:\n    relay(values)\n    return values[len(values) // 2]\n";
const RO_INIT: &str = "from pkg.ro.impl import scale\n";
const RO_IMPL: &str = "def scale(values):\n    return [v * 2 for v in values]\n\n\ndef scale_in_place(values):\n    values[0] = 0\n";
const RO_PLOT: &str = "from collections.abc import Sequence\n\nfrom pkg.ro import scale\n\n\ndef plot(values: Sequence[float]) -> None:\n    scale(values)\n";
// A function returning what a function of another module returns of its parameter, which the
// caller hands its read-only parameter to before changing what comes back.
const RO_SAME: &str = "def same(x):\n    return x\n";
const RO_FORWARD: &str =
    "from pkg.ro.same import same\n\n\ndef forwarded(x):\n    return same(x)\n";
const RO_FORWARD_USE: &str = "from collections.abc import Sequence\n\nfrom pkg.ro.forward import forwarded\n\n\ndef change(x):\n    if isinstance(x, list):\n        x.reverse()\n\n\ndef two(xs: Sequence[int]) -> None:\n    change(forwarded(xs))\n";
// Receiver typing: the class of a loop target comes from the element type of an attribute
// annotation in another module.
const SHELF: &str = r#"from typing import Self

from pkg.model import Registry


class Shelf:
    registries: list[Registry]

    @property
    def main(self) -> Registry:
        return self.registries[0]

    def again(self) -> Self:
        return self
"#;
const FILL: &str = "from pkg.shelf import Shelf\n\n\ndef fill(shelf: Shelf, x):\n    for r in shelf.registries:\n        r.entries.append(x)\n";
const FILL_MAIN: &str = "from pkg.shelf import Shelf\n\n\ndef fill_main(shelf: Shelf, x):\n    shelf.again().main.entries.append(x)\n";
// A protocol in one module, the class implementing it structurally in another.
const VIEWS: &str = "from typing import Protocol\n\n\nclass EntriesView(Protocol):\n    entries: list\n    tag: str\n\n\ndef fill_view(view: EntriesView, x):\n    view.entries.append(x)\n";
// A helper that does not type its parameter, handed a protocol-typed object.
const VIEW_HANDED: &str = "from pkg.views import EntriesView\n\n\ndef add(obj, x):\n    obj.entries.append(x)\n\n\ndef fill_handed(view: EntriesView, x):\n    add(view, x)\n";
// The class body only declares names (no function changes): only the protocol's
// implementations change.
const TAGGED: &str =
    "from pkg.model import Registry\n\n\nclass TaggedRegistry(Registry):\n    tag: str = \"t\"\n";
const UNTAGGED: &str =
    "from pkg.model import Registry\n\n\nclass TaggedRegistry(Registry):\n    label: str = \"t\"\n";

// Stale cached properties (`MUT111`): a module reads a cached property of `Journal` (another
// module) whose writer leaves it stale, and reads it on a subclass in a third module whose
// override replaces the writer with one that only drops the cached value, then calls it through
// `super()` instead (the declarations stay the same).
const JOURNAL: &str = "from functools import cached_property\n\n\nclass Journal:\n    def __init__(self, entries):\n        self.entries = entries\n\n    @cached_property\n    def latest(self):\n        return self.entries[-1]\n\n    def refresh(self, entries):\n        self.entries = entries\n";
const JOURNAL_INVALIDATING: &str = "from functools import cached_property\n\n\nclass Journal:\n    def __init__(self, entries):\n        self.entries = entries\n\n    @cached_property\n    def latest(self):\n        return self.entries[-1]\n\n    def refresh(self, entries):\n        self.entries = entries\n        self.__dict__.pop(\"latest\", None)\n";
const SAFE_JOURNAL: &str = "from pkg.journal import Journal\n\n\nclass SafeJournal(Journal):\n    def refresh(self, entries):\n        self.__dict__.pop(\"latest\", None)\n";
const SAFE_JOURNAL_DELEGATING: &str = "from pkg.journal import Journal\n\n\nclass SafeJournal(Journal):\n    def refresh(self, entries):\n        super().refresh(list(entries))\n";
const SAFE_JOURNAL_MIXIN: &str = "from pkg.journal import Journal\n\n\nclass Refreshing:\n    def refresh(self, entries):\n        super().refresh(list(entries))\n\n\nclass SafeJournal(Refreshing, Journal):\n    pass\n";
const HEADLINE: &str = "from pkg.journal import Journal\nfrom pkg.safe_journal import SafeJournal\n\n\ndef headline(journal: Journal):\n    return journal.latest\n\n\ndef safe_headline(journal: SafeJournal):\n    return journal.latest\n";

// Sentinels lost in deep copies (`MUT118`): a module binds an `object()` sentinel, a dataclass
// in a second module takes it as a field default, a third module tests the field against it,
// and a fourth deep-copies the dataclass.
const MARKS: &str = "MISSING = object()\n";
const MARKS_MOCKED: &str = "from unittest.mock import sentinel\n\nMISSING = object()\n";
const MARKS_SENTINEL: &str =
    "from typing_extensions import Sentinel\n\nMISSING = Sentinel(\"MISSING\")\n";
const MARKED_SPEC: &str = "from dataclasses import dataclass\n\nfrom pkg.marks import MISSING\n\n\n@dataclass\nclass Spec:\n    name: str\n    value: object = MISSING\n";
const MARKED_SPEC_HOOKED: &str = "from dataclasses import dataclass\n\nfrom pkg.marks import MISSING\n\n\n@dataclass\nclass Spec:\n    name: str\n    value: object = MISSING\n\n    def __deepcopy__(self, memo):\n        return self\n";
const MARK_TESTS: &str = "from pkg.marked_spec import Spec\nfrom pkg.marks import MISSING\n\n\ndef given(spec: Spec) -> bool:\n    return spec.value is not MISSING\n";
const MARK_TESTS_NONE: &str = "from pkg.marked_spec import Spec\nfrom pkg.marks import MISSING\n\n\ndef given(spec: Spec) -> bool:\n    return spec.value is not None\n";
const MARK_COPIES: &str = "import copy\n\nfrom pkg.marked_spec import Spec\n\n\ndef isolated(spec: Spec) -> Spec:\n    return copy.deepcopy(spec)\n";
const MARK_HOLDER: &str = "import copy\n\nfrom pkg.marked_spec import Spec\n\n\nclass Holder:\n    def __init__(self, spec: Spec):\n        self.spec = spec\n\n\ndef isolated_holder(holder: Holder):\n    return copy.deepcopy(holder)\n";
const MARK_LIST: &str = "import copy\n\nfrom pkg.marked_spec import Spec\n\n\ndef isolated_specs(specs: list[Spec]) -> list[Spec]:\n    return copy.deepcopy(specs)\n";
const MARK_SUB: &str = "import copy\n\nfrom pkg.marked_spec import Spec\n\n\nclass NamedSpec(Spec):\n    pass\n\n\ndef isolated_named(spec: NamedSpec) -> NamedSpec:\n    return copy.deepcopy(spec)\n";

// Changes lost on new objects (`MUT119`): a function in another module changes an item of what
// a property returns, whose getter returns a copy of its field, then the field itself, then a
// copy it keeps on the instance.
const LOST_SETTINGS: &str = "class Settings:\n    def __init__(self):\n        self._values = {}\n        self._last = None\n\n    @property\n    def values(self):\n        return dict(self._values)\n";
const LOST_SETTINGS_FIELD: &str = "class Settings:\n    def __init__(self):\n        self._values = {}\n        self._last = None\n\n    @property\n    def values(self):\n        return self._values\n";
const LOST_SETTINGS_KEPT: &str = "class Settings:\n    def __init__(self):\n        self._values = {}\n        self._last = None\n\n    @property\n    def values(self):\n        copied = dict(self._values)\n        self._last = copied\n        return copied\n";
const LOST_USE: &str = "from pkg.lost_settings import Settings\n\n\ndef enable(settings: Settings):\n    settings.values[\"debug\"] = True\n";
// An item store on what a function returns that returns what a function in a third module
// builds: a dict, then a set. Only the kind of the new container changes, no summary does.
const LOST_MAKE: &str = "def make():\n    return dict()\n";
const LOST_MAKE_SET: &str = "def make():\n    return set()\n";
const LOST_MIDDLE: &str = "from pkg.lost_make import make\n\n\ndef options():\n    return make()\n";
const LOST_ITEM: &str =
    "from pkg.lost_middle import options\n\n\ndef enable():\n    options()[\"debug\"] = True\n";
// An append to what a function returns that returns what a function in another module returns,
// which calls it back (one SCC, whose members a full build gives no fact from each other): the
// callee builds a set, then a list (the caller's facts stay the same), then stops calling back.
const LOST_LOOP_COLLECT: &str = "from pkg.lost_loop_rebuild import rebuilt\n\n\ndef collect(refresh):\n    if refresh:\n        rebuilt()\n    return set()\n";
const LOST_LOOP_COLLECT_NEW: &str = "from pkg.lost_loop_rebuild import rebuilt\n\n\ndef collect(refresh):\n    if refresh:\n        rebuilt()\n    return []\n";
const LOST_LOOP_COLLECT_ALONE: &str = "def collect(refresh):\n    return []\n";
const LOST_LOOP_REBUILD: &str = "from pkg.lost_loop_collect import collect\n\n\ndef rebuilt():\n    return collect(False)\n\n\ndef enable():\n    rebuilt().append(1)\n";

// Values new on one path and borrowed on another (`MUT112`): a caller two modules above a
// function that copies its argument (through a wrapper in a third module), and a class whose
// subclass in another module reads the list its `__init__` may borrow from the caller.
const OWN_PREPARE: &str =
    "def prepare(config):\n    if config is None:\n        return {}\n    return dict(config)\n";
const OWN_PREPARE_SAME: &str =
    "def prepare(config):\n    if config is None:\n        return {}\n    return config\n";
const OWN_WRAP: &str = "from pkg.own_prepare import prepare\n\n\ndef prepare_twice(config):\n    return prepare(config)\n";
const OWN_WRAP_NESTED: &str = "from pkg.own_prepare import prepare\n\n\ndef prepare_twice(config):\n    return prepare(prepare(config))\n";
const OWN_USE: &str = "from pkg.own_wrap import prepare_twice\n\n\ndef configure(config):\n    cfg = prepare_twice(config)\n    cfg[\"debug\"] = True\n    return cfg\n";
const OWN_PICK: &str =
    "def pick(items, fresh=False):\n    if fresh:\n        return []\n    return items\n";
const OWN_PICK_UNTESTED: &str =
    "def pick(items, fresh=False):\n    if items:\n        return items\n    return []\n";
const OWN_PICK_USE: &str = "from pkg.own_pick import pick\n\n\ndef add(items):\n    out = pick(items, fresh=True)\n    out.append(1)\n    return out\n";
const OWN_BASE: &str =
    "class Box:\n    def __init__(self, items=None):\n        self.items = items or []\n";
const OWN_SUB: &str = "from pkg.own_base import Box\n\n\nclass Bag(Box):\n    def order(self):\n        return sorted(self.items)\n";
const OWN_SUB_SORTING: &str = "from pkg.own_base import Box\n\n\nclass Bag(Box):\n    def order(self):\n        self.items.sort()\n";
// `raise X from None` (`MUT112`): a handler raising what a helper in another module makes of the
// caught exception, a new one on every path, then the exception itself for the helper's own class.
const OWN_WRAP_ERROR: &str = "class SDKError(Exception):\n    pass\n\n\ndef as_sdk_error(error):\n    return SDKError(str(error))\n";
const OWN_WRAP_ERROR_SAME: &str = "class SDKError(Exception):\n    pass\n\n\ndef as_sdk_error(error):\n    if isinstance(error, SDKError):\n        return error\n    return SDKError(str(error))\n";
const OWN_RAISE: &str = "from pkg.own_wrap_error import as_sdk_error\n\n\ndef run(callback):\n    try:\n        return callback()\n    except Exception as error:\n        raise as_sdk_error(error) from None\n";
// Containers changed while iterated (`MUT113`): a generator kept on the instance iterates a dict
// that a subclass in another module starts changing (the change then moves a line down, the
// generator takes a snapshot and stops, the subclass hands the dict to a helper of a third module
// that changes it, and the helper stops changing it), and a private generator whose consumer in
// another module starts changing the dict in its loop, then changes another instance's dict
// instead, then keeps the generator, then only counts again, then steps it by hand before
// counting the rest, then counts again; then a helper there iterating the generator, whose
// result a function keeps, starts suspending inside its loop (its calls stay the same).
const SUBSCRIPTIONS: &str = "class Subscriptions:\n    def __init__(self):\n        self.by_node = {}\n        self._cursor = self._cycle()\n\n    def _cycle(self):\n        while True:\n            yield from self.by_node.values()\n\n    def next_subscriber(self):\n        return next(self._cursor)\n";
const SUB_DROP: &str = "from pkg.subscriptions import Subscriptions\n\n\nclass Dropping(Subscriptions):\n    def size(self):\n        return len(self.by_node)\n";
const SUB_DROP_CHANGING: &str = "from pkg.subscriptions import Subscriptions\n\n\nclass Dropping(Subscriptions):\n    def drop(self, node):\n        self.by_node.pop(node, None)\n";
const SUB_DROP_HANDING: &str = "from pkg.sub_ops import forget\nfrom pkg.subscriptions import Subscriptions\n\n\nclass Dropping(Subscriptions):\n    def drop(self, node):\n        forget(self.by_node, node)\n";
const SUB_OPS: &str = "def forget(table, node):\n    table.pop(node, None)\n";
const TALLY: &str = "class Tally:\n    def __init__(self):\n        self.counts = {}\n\n    def _walk(self):\n        for k in self.counts:\n            yield k\n\n    def remove(self, k):\n        del self.counts[k]\n";
const TALLY_USE: &str = "from pkg.tally import Tally\n\n\ndef total(t: Tally):\n    n = 0\n    for k in t._walk():\n        n += 1\n    return n\n";
const TALLY_COUNTING: &str = "from pkg.tally import Tally\n\n\ndef _counting(t: Tally):\n    n = 0\n    for k in t._walk():\n        n += 1\n    return n\n\n\ndef start(t: Tally):\n    t.cursor = _counting(t)\n";

// The tiers of `EFF101` reports: an `async def` calls a method on a base class whose
// implementation always blocks; a subclass in a third module starts overriding it without the
// blocking call, then with another one, and the base's call becomes conditional.
const EXACT_BASE: &str = "import requests\n\n\nclass Base:\n    def fetch(self, url):\n        return requests.get(url)\n";
const EXACT_BASE_CONDITIONAL: &str = "import requests\n\n\nclass Base:\n    def fetch(self, url):\n        if url:\n            return requests.get(url)\n        return None\n";
const EXACT_BASE_QUIET: &str = "class Base:\n    def fetch(self, url):\n        return url\n";
const EXACT_SUB: &str = "class Quiet:\n    def fetch(self, url):\n        return url\n";
const EXACT_SUB_OVERRIDING: &str = "from pkg.exact_base import Base\n\n\nclass Quiet(Base):\n    def fetch(self, url):\n        return url\n";
const EXACT_SUB_BLOCKING: &str = "import requests\n\nfrom pkg.exact_base import Base\n\n\nclass Quiet(Base):\n    def fetch(self, url):\n        return requests.post(url)\n";
const EXACT_USE: &str =
    "from pkg.exact_base import Base\n\n\nasync def serve(b: Base):\n    b.fetch(\"u\")\n";
// A loop over the rows a function of another module returns (`FunctionDecl::returns`).
const ROWS_DB: &str = "import sqlite3\n\nCONN = sqlite3.connect(\"app.db\")\n\n\ndef authors():\n    return CONN.execute(\"SELECT id FROM a\").fetchall()\n\n\ndef book(i):\n    return CONN.execute(\"SELECT * FROM b WHERE a = ?\", (i,)).fetchone()\n";
const ROWS_DB_LIMITED: &str = "import sqlite3\n\nCONN = sqlite3.connect(\"app.db\")\n\n\ndef authors():\n    return CONN.execute(\"SELECT id FROM a LIMIT 3\").fetchall()\n\n\ndef book(i):\n    return CONN.execute(\"SELECT * FROM b WHERE a = ?\", (i,)).fetchone()\n";
const ROWS_DB_THROUGH: &str = "import sqlite3\n\nCONN = sqlite3.connect(\"app.db\")\n\n\ndef _all():\n    return CONN.execute(\"SELECT id FROM a\")\n\n\ndef authors():\n    return _all()\n\n\ndef book(i):\n    return CONN.execute(\"SELECT * FROM b WHERE a = ?\", (i,)).fetchone()\n";
// A connection a factory of another module returns (`ReturnFact::ty`), opened on a path a module
// constant names (`ModuleDecls::file_constants`).
const FACTORY_DB: &str = "import sqlite3\nfrom pathlib import Path\n\nDB_PATH = Path(__file__).parent / \"app.db\"\n\n\ndef connect() -> sqlite3.Connection:\n    return sqlite3.connect(DB_PATH)\n";
const FACTORY_DB_MEMORY: &str = "import sqlite3\nfrom pathlib import Path\n\nDB_PATH = Path(__file__).parent / \"app.db\"\n\n\ndef connect() -> sqlite3.Connection:\n    return sqlite3.connect(\":memory:\")\n";
const FACTORY_DB_UNKNOWN_PATH: &str = "import os\nimport sqlite3\n\nDB_PATH = os.environ[\"DB\"]\n\n\ndef connect() -> sqlite3.Connection:\n    return sqlite3.connect(DB_PATH)\n";
const FACTORY_USE: &str = "from pkg.factory_db import connect\n\n\nasync def serve():\n    return connect().execute(\"SELECT 1\")\n";
// A factory without a return annotation constructing a class of a third module
// (`ReturnFact::ty`): its callers get an instance of the class while it is one.
const MADE_MODELS: &str = "import time\n\n\nclass Waiter:\n    def wait(self) -> None:\n        time.sleep(1)\n\n\nclass Quiet:\n    def wait(self) -> None:\n        pass\n";
const MADE_MODELS_FUNCTION: &str =
    "def Waiter():\n    return None\n\n\nclass Quiet:\n    def wait(self) -> None:\n        pass\n";
const MADE_FACTORY: &str =
    "from pkg.made_models import Waiter\n\n\ndef make():\n    return Waiter()\n";
const MADE_FACTORY_EITHER: &str = "from pkg.made_models import Quiet, Waiter\n\n\ndef make(flag=False):\n    if flag:\n        return Quiet()\n    return Waiter()\n";
const MADE_USE: &str =
    "from pkg.made_factory import make\n\n\nasync def serve() -> None:\n    make().wait()\n";
// The same factory constructing the class by a member of its module (`made_models.Waiter()`):
// another file rebinding that member drops the class.
const MADE_MEMBER_FACTORY: &str =
    "from pkg import made_models\n\n\ndef make_member():\n    return made_models.Waiter()\n";
const MADE_MEMBER_USE: &str = "from pkg.made_member import make_member\n\n\nasync def serve_member() -> None:\n    make_member().wait()\n";
const MADE_MEMBER_REBINDING: &str = "from pkg import made_models\n\n\ndef swap() -> None:\n    made_models.Waiter = made_models.Quiet\n";
// A method returning an attribute of `self` that `__init__` binds to a class of a third module
// (`ReturnFact::self_attr`, `ProjectDecls::held_attr`): a store from another file (of another
// class in a subclass, through a receiver of the class, through a receiver of no known class,
// under a name heki cannot read) drops the class.
const HELD_ATTR: &str = "from pkg.made_models import Waiter\n\n\nclass Holder:\n    def __init__(self) -> None:\n        self._waiter = Waiter()\n\n    def waiter(self):\n        return self._waiter\n";
const HELD_ATTR_USE: &str = "from pkg.held_attr import Holder\n\n\nasync def serve_held(h: Holder) -> None:\n    h.waiter().wait()\n";
const HELD_ATTR_SUBCLASS: &str = "from pkg.held_attr import Holder\nfrom pkg.made_models import Quiet\n\n\nclass QuietHolder(Holder):\n    def __init__(self) -> None:\n        super().__init__()\n        self._waiter = Quiet()\n";
const HELD_ATTR_SWAP: &str = "from pkg.held_attr import Holder\nfrom pkg.made_models import Waiter\n\n\ndef renew(h: Holder) -> None:\n    h._waiter = Waiter()\n";
const HELD_ATTR_UNTYPED: &str = "def clear(h) -> None:\n    h._waiter = None\n";
const HELD_ATTR_UNNAMED: &str = "from pkg.made_models import Quiet\n\n\ndef replace(h, name) -> None:\n    setattr(h, name, Quiet())\n";
// An attribute a class's type parameter types (`ClassDecl::param_attrs`), read in another file
// on an instance whose annotation gives the argument (`Site[Waiter]`), and a base another
// module binds only under `if TYPE_CHECKING:` (`ModuleDecls::type_checking_only`): the class
// holds while those declarations say so, and a method found through that base is no exact
// target while the module binds the name only there.
const GENERIC_SITE: &str = "from typing import Generic, TypeVar\n\nT = TypeVar(\"T\")\n\n\nclass Site(Generic[T]):\n    obj: T\n";
const GENERIC_SITE_OBJECT: &str = "from typing import Generic, TypeVar\n\nT = TypeVar(\"T\")\n\n\nclass Site(Generic[T]):\n    obj: object\n";
const GENERIC_SITE_USE: &str = "from pkg.generic_site import Site\nfrom pkg.made_models import Waiter\n\n\nasync def serve_site(site: Site[Waiter]) -> None:\n    site.obj.wait()\n";
const LAZY_MODELS: &str = "from typing import TYPE_CHECKING, Any\n\nif TYPE_CHECKING:\n    from pkg.made_models import Waiter as Waiter\n\n\ndef __getattr__(name: str) -> Any:\n    from pkg import made_models\n\n    return getattr(made_models, name)\n";
const LAZY_MODELS_RUNTIME: &str = "from pkg.made_models import Waiter as Waiter\n";
const LAZY_MODELS_ELSE: &str = "from typing import TYPE_CHECKING, Any\n\nif TYPE_CHECKING:\n    from pkg.made_models import Waiter as Waiter\nelse:\n    Waiter: Any = object\n";
const LAZY_USE: &str = "from pkg.lazy_models import Waiter\n\n\nclass LazyWaiter(Waiter):\n    pass\n\n\nasync def serve_lazy(w: LazyWaiter) -> None:\n    w.wait()\n";
// A base another module serves from its `__getattr__` (`ModuleDecls::getattr_exports`): the
// class a factory read from a table by the name defines, while no other file rebinds the table,
// and the class object a factory annotated `-> type[Waiter]` gives, whose targets are heuristic.
const SERVED_MODELS: &str = "from typing import Any\n\n\ndef _waiter() -> type:\n    from pkg.made_models import Waiter\n\n    class _Served(Waiter):\n        pass\n\n    return _Served\n\n\n_EXPORTS = {\"Waiter\": _waiter}\n\n\ndef __getattr__(name: str) -> Any:\n    return _EXPORTS[name]()\n";
const SERVED_MODELS_DECLARED: &str = "from typing import Any\n\nfrom pkg.made_models import Waiter as _Waiter\n\n\ndef _waiter() -> type[_Waiter]:\n    return _Waiter\n\n\n_EXPORTS = {\"Waiter\": _waiter}\n\n\ndef __getattr__(name: str) -> Any:\n    return _EXPORTS[name]()\n";
const SERVED_USE: &str = "from pkg.served_models import Waiter\n\n\nclass ServedWaiter(Waiter):\n    pass\n\n\nasync def serve_served(w: ServedWaiter) -> None:\n    w.wait()\n";
const SERVED_PATCH: &str =
    "import pkg.served_models\n\n\ndef patch() -> None:\n    pkg.served_models._EXPORTS = {}\n";
const SERVED_PATCH_NONE: &str = "def patch() -> None:\n    return None\n";
// A base another module serves from the `__getattr__` a factory of a third module makes
// (`GetattrExports::made_by`, `ModuleDecls::hook_factories`): served while the factory's hook
// stores nothing into the module, and not while its `cache` default is true.
const HOOK_FACTORY: &str = "def _load(name, entry):\n    if isinstance(entry, str):\n        raise ImportError(name)\n    return entry()\n\n\ndef module_hooks(module_name, table, *, cache=False):\n    def module_getattr(name):\n        if name not in table:\n            raise AttributeError(name)\n        value = _load(name, table[name])\n        if cache:\n            setattr(__import__(module_name), name, value)\n        return value\n\n    return module_getattr, None\n";
const MADE_SERVED: &str = "from pkg.hook_factory import module_hooks\n\n\ndef _waiter() -> type:\n    from pkg.made_models import Waiter\n\n    class _Made(Waiter):\n        pass\n\n    return _Made\n\n\n_EXPORTS = {\"Waiter\": _waiter}\n__getattr__, __dir__ = module_hooks(__name__, _EXPORTS)\n";
const MADE_SERVED_USE: &str = "from pkg.made_served import Waiter\n\n\nclass MadeWaiter(Waiter):\n    pass\n\n\nasync def serve_made(w: MadeWaiter) -> None:\n    w.wait()\n";
// A factory function and a class attribute annotated with the callable they hold
// (`Callable[..., Waiter]`, `FunctionDecl::return_type`, `ClassDecl` attribute types): calling
// what they hold in other files gives a `Waiter` while the annotation names that one class.
const CALLABLE_FACTORY: &str = "from collections.abc import Callable\n\nfrom pkg.made_models import Waiter\n\n\ndef waiter_factory() -> Callable[..., Waiter]: ...\n\n\nclass Settings:\n    factory: Callable[..., Waiter]\n";
const CALLABLE_FACTORY_MAYBE: &str = "from collections.abc import Callable\n\nfrom pkg.made_models import Waiter\n\n\ndef waiter_factory() -> Callable[..., Waiter | None]: ...\n\n\nclass Settings:\n    factory: Callable[..., Waiter]\n";
const CALLABLE_FACTORY_EITHER: &str = "from collections.abc import Callable\n\nfrom pkg.made_models import Quiet, Waiter\n\n\ndef waiter_factory() -> Callable[..., Waiter]: ...\n\n\nclass Settings:\n    factory: Callable[..., Waiter | Quiet]\n";
const CALLABLE_USE: &str = "from pkg.callable_factory import waiter_factory\n\n\nasync def serve_factory() -> None:\n    waiter_factory()().wait()\n";
const CALLABLE_ATTRIBUTE_USE: &str = "from pkg.callable_factory import Settings\n\n\nasync def serve_attribute(s: Settings) -> None:\n    s.factory().wait()\n";
// Functions values hold, defined in one module and called in others: the closure a factory
// returns (`ReturnFact::ty`), a named tuple's field (`ClassDecl::init_fields`), and a
// `staticmethod(partial(...))` class attribute (`NamedAttr::body_partial`).
const HELD_DEFS: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\nfrom typing import NamedTuple\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    def waiter() -> None:\n        time.sleep(1)\n\n    return waiter\n\n\nclass View(NamedTuple):\n    run: Callable[[], None]\n\n\nclass Holder:\n    run = staticmethod(partial(nap))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze)}\n";
const HELD_DEFS_POSITIONED_TABLE: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\nfrom typing import NamedTuple\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    def waiter() -> None:\n        time.sleep(1)\n\n    return waiter\n\n\nclass View(NamedTuple):\n    run: Callable[[], None]\n\n\nclass Holder:\n    run = staticmethod(partial(nap))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze, 2.0)}\n";
const HELD_DEFS_QUIET_FACTORY: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\nfrom typing import NamedTuple\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    return rest\n\n\nclass View(NamedTuple):\n    run: Callable[[], None]\n\n\nclass Holder:\n    run = staticmethod(partial(nap))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze)}\n";
const HELD_DEFS_NO_WAIT_TABLE: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\nfrom typing import NamedTuple\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    def waiter() -> None:\n        time.sleep(1)\n\n    return waiter\n\n\nclass View(NamedTuple):\n    run: Callable[[], None]\n\n\nclass Holder:\n    run = staticmethod(partial(nap))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze, seconds=0)}\n";
const HELD_DEFS_PLAIN_VIEW: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    def waiter() -> None:\n        time.sleep(1)\n\n    return waiter\n\n\nclass View:\n    def __init__(self, run: Callable[[], None]) -> None:\n        self.run = run\n\n    def rest(self) -> None:\n        self.run = rest\n\n\nclass Holder:\n    run = staticmethod(partial(nap))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze)}\n";
const HELD_DEFS_QUIET_PARTIAL: &str = "import time\nfrom collections.abc import Callable\nfrom functools import partial\nfrom typing import NamedTuple\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\ndef make_waiter() -> Callable[[], None]:\n    def waiter() -> None:\n        time.sleep(1)\n\n    return waiter\n\n\nclass View(NamedTuple):\n    run: Callable[[], None]\n\n\nclass Holder:\n    run = staticmethod(partial(rest))\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\nTABLE = {\"doze\": partial(doze)}\n";
// A module constant bound to a `functools.partial` object (`ModuleDecls::global_types`) and a
// factory returning a pair of functions it defines (`ReturnFact::ty`), called in other modules.
const HELD_CONSTS: &str = "import time\nfrom functools import partial\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\ndef rest(seconds: float = 1.0) -> None:\n    pass\n\n\ndef pair():\n    def waiter() -> None:\n        time.sleep(1)\n\n    def idle() -> None:\n        pass\n\n    return waiter, idle\n\n\nDOZE = partial(doze, seconds=2.0)\n";
const HELD_CONSTS_QUIET: &str = "import time\nfrom functools import partial\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\ndef rest(seconds: float = 1.0) -> None:\n    pass\n\n\ndef pair():\n    def waiter() -> None:\n        time.sleep(1)\n\n    def idle() -> None:\n        pass\n\n    return waiter, idle\n\n\nDOZE = partial(rest, seconds=2.0)\n";
const HELD_CONSTS_NO_WAIT: &str = "import time\nfrom functools import partial\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\ndef rest(seconds: float = 1.0) -> None:\n    pass\n\n\ndef pair():\n    def waiter() -> None:\n        time.sleep(1)\n\n    def idle() -> None:\n        pass\n\n    return waiter, idle\n\n\nDOZE = partial(doze, seconds=0)\n";
const HELD_CONSTS_SWAPPED: &str = "import time\nfrom functools import partial\n\n\ndef doze(seconds: float = 1.0) -> None:\n    time.sleep(seconds)\n\n\ndef rest(seconds: float = 1.0) -> None:\n    pass\n\n\ndef pair():\n    def waiter() -> None:\n        time.sleep(1)\n\n    def idle() -> None:\n        pass\n\n    return idle, waiter\n\n\nDOZE = partial(doze, seconds=2.0)\n";
const HELD_CONST_USE: &str =
    "from pkg.held_consts import DOZE\n\n\nasync def through_constant() -> None:\n    DOZE()\n";
const HELD_PAIR_USE: &str = "from pkg.held_consts import pair\n\n\nasync def through_pair() -> None:\n    first, _ = pair()\n    first()\n";
const HELD_FACTORY: &str = "from pkg.held_defs import make_waiter\n\n\nasync def through_factory() -> None:\n    make_waiter()()\n";
const JOINED_DEFS: &str = "import time\nfrom collections.abc import Callable\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\nclass _Store:\n    def __init__(self, hook: Callable[[], None]) -> None:\n        self.hook = hook\n\n    def fire(self) -> None:\n        self.hook()\n\n\nQUIET = _Store(rest)\n";
const JOINED_USE: &str = "from pkg.joined_defs import _Store\n\n\nasync def through_store(store: _Store) -> None:\n    store.fire()\n";
const JOINED_MAKE_QUIET: &str =
    "from pkg.joined_defs import _Store, rest\n\nALSO_QUIET = _Store(rest)\n";
const JOINED_MAKE: &str = "from pkg.joined_defs import _Store, nap\n\nWAITING = _Store(nap)\n";
const JOINED_SUB_NONE: &str = "from pkg.joined_defs import _Store\n";
const JOINED_SUB_PUBLIC: &str =
    "from pkg.joined_defs import _Store\n\n\nclass Loud(_Store):\n    pass\n";
const JOINED_SUB_PRIVATE: &str =
    "from pkg.joined_defs import _Store\n\n\nclass _Loud(_Store):\n    pass\n";
const JOINED_HANDED_ON: &str = "from pkg.joined_defs import _Store\n\n\ndef build(factory, hook):\n    return factory(hook)\n\n\ndef make(hook) -> None:\n    build(_Store, hook)\n";
const JOINED_HANDED_TESTED: &str = "from pkg.joined_defs import _Store\n\n\ndef is_store(value: object) -> bool:\n    return isinstance(value, _Store)\n";
const JOINED_STORE: &str = "from pkg.joined_defs import _Store, nap\n\n\ndef arm(store: _Store) -> None:\n    store.hook = nap\n";
const JOINED_DELETE: &str = "from pkg.joined_defs import _Store\n\n\ndef drop(store: _Store) -> None:\n    del store.hook\n";
const JOINED_DELETE_UNTYPED: &str = "def drop(store) -> None:\n    del store.hook\n";
const JOINED_DEFS_DEFAULT: &str = "import time\nfrom collections.abc import Callable\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\nclass _Store:\n    hook = staticmethod(nap)\n\n    def __init__(self, hook: Callable[[], None]) -> None:\n        self.hook = hook\n\n    def fire(self) -> None:\n        self.hook()\n\n\nQUIET = _Store(rest)\n";
const JOINED_DELETE_OTHER: &str = "from pkg.joined_defs import _Store\n\n\ndef drop(store: _Store) -> None:\n    del store.other\n";
const JOINED_STORE_QUIET: &str = "from pkg.joined_defs import _Store, rest\n\n\ndef arm(store: _Store) -> None:\n    store.hook = rest\n";
// A method of the private class stores its parameter: what its calls in another module pass,
// also through a private function handing its own parameter on, joins the attribute.
const JOINED_DEFS_STORING: &str = "import time\nfrom collections.abc import Callable\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\nclass _Store:\n    def __init__(self, hook: Callable[[], None]) -> None:\n        self.hook = hook\n\n    def fire(self) -> None:\n        self.hook()\n\n    def use(self, hook: Callable[[], None]) -> None:\n        self.hook = hook\n\n\nQUIET = _Store(rest)\n";
const JOINED_STORE_BY_METHOD: &str = "from pkg.joined_defs import _Store, nap\n\n\ndef arm(store: _Store) -> None:\n    store.use(nap)\n";
const JOINED_STORE_BY_METHOD_QUIET: &str = "from pkg.joined_defs import _Store, rest\n\n\ndef arm(store: _Store) -> None:\n    store.use(rest)\n";
const JOINED_STORE_HANDED_ON: &str = "from pkg.joined_defs import _Store, nap\n\n\ndef _arm(store: _Store, hook) -> None:\n    store.use(hook)\n\n\ndef arm(store: _Store) -> None:\n    _arm(store, nap)\n";
// A public name another module binds to the private function handing the parameter on lets code
// outside the project call it with anything; a private name does not.
const JOINED_EXPORT_PUBLIC: &str = "from pkg.joined_defs import _Store as Store\n";
const JOINED_EXPORT_PRIVATE: &str = "from pkg.joined_defs import _Store as _Exported\n";
const JOINED_API_PUBLIC: &str = "from pkg.joined_store import _arm as arm_hook\n";
const JOINED_API_PRIVATE: &str = "from pkg.joined_store import _arm as _arm_hook\n";
// Another module calls the private function through a module alias of it, which may name another
// function instead.
const JOINED_STORE_ALIASED: &str = "from pkg.joined_defs import _Store\n\n\ndef _arm(store: _Store, hook) -> None:\n    store.use(hook)\n\n\ndef _skip(store: _Store, hook) -> None:\n    pass\n\n\n_hand = _arm\n";
const JOINED_STORE_ALIASED_SKIP: &str = "from pkg.joined_defs import _Store\n\n\ndef _arm(store: _Store, hook) -> None:\n    store.use(hook)\n\n\ndef _skip(store: _Store, hook) -> None:\n    pass\n\n\n_hand = _skip\n";
const JOINED_API_THROUGH_ALIAS: &str = "from pkg.joined_defs import _Store, nap\nfrom pkg.joined_store import _hand\n\n\ndef arm(store: _Store) -> None:\n    _hand(store, nap)\n";
const JOINED_API_THROUGH_MODULE: &str = "from pkg import joined_store\nfrom pkg.joined_defs import _Store, nap\n\n\ndef arm(store: _Store) -> None:\n    joined_store._hand(store, nap)\n";
const JOINED_MAKE_REBINDS: &str = "from pkg.joined_defs import _Store, nap, rest\n\nWAITING = _Store(nap)\n\n\ndef rebind(target) -> None:\n    target.hook = rest\n";
const GENERATED_MODEL: &str = "from typing import Any, dataclass_transform\n\n\n@dataclass_transform()\ndef model(cls: Any) -> Any:\n    return cls\n";
const GENERATED_MODEL_KEYWORD_ONLY: &str = "from typing import Any, dataclass_transform\n\n\n@dataclass_transform(kw_only_default=True)\ndef model(cls: Any) -> Any:\n    return cls\n";
const GENERATED_MODEL_PLAIN: &str =
    "from typing import Any\n\n\ndef model(cls: Any) -> Any:\n    return cls\n";
const GENERATED_DEFS: &str = "import time\nfrom collections.abc import Callable\nfrom dataclasses import dataclass\n\nfrom pkg.generated_model import model\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\ndef rest() -> None:\n    pass\n\n\n@dataclass\nclass _Loose:\n    act: Callable[[], None]\n\n\n@model\nclass _Modeled:\n    run: Callable[[], None]\n\n\nQUIET = (_Loose(rest), _Modeled(rest))\n";
const GENERATED_LOOSE_USE: &str = "from pkg.generated_defs import _Loose\n\n\nasync def through_loose(item: _Loose) -> None:\n    item.act()\n";
const GENERATED_MODELED_USE: &str = "from pkg.generated_defs import _Modeled\n\n\nasync def through_modeled(item: _Modeled) -> None:\n    item.run()\n";
const GENERATED_MAKE_QUIET: &str = "from pkg.generated_defs import _Loose, _Modeled, rest\n\nALSO_QUIET = (_Loose(rest), _Modeled(rest))\n";
const GENERATED_MAKE: &str = "from pkg.generated_defs import _Loose, _Modeled, nap\n\nWAITING = (_Loose(nap), _Modeled(nap))\n";
const GENERATED_MAKE_REBINDS: &str = "from pkg.generated_defs import _Loose, _Modeled, nap, rest\n\nWAITING = (_Loose(nap), _Modeled(nap))\n\n\ndef rebind(target) -> None:\n    target.act = rest\n    target.run = rest\n";
// A metaclass carrying `dataclass_transform` builds the class's fields until it defines
// `__call__`, which runs instead of the generated constructor.
const META_MODEL: &str = "from typing import Any, dataclass_transform\n\n\n@dataclass_transform()\nclass ModelMeta(type):\n    pass\n";
const META_MODEL_CALLING: &str = "from typing import Any, dataclass_transform\n\n\n@dataclass_transform()\nclass ModelMeta(type):\n    def __call__(cls, *args: Any, **kwargs: Any) -> Any:\n        return super().__call__(*args, **kwargs)\n";
const META_DEFS: &str = "import time\nfrom collections.abc import Callable\n\nfrom pkg.meta_model import ModelMeta\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\nclass _Metaed(metaclass=ModelMeta):\n    build: Callable[[], None]\n\n\nWAITING = _Metaed(nap)\n";
const META_USE: &str = "from pkg.meta_defs import _Metaed\n\n\nasync def through_meta(item: _Metaed) -> None:\n    item.build()\n";
// A field bound to a field specifier call is a field while the transform lists the specifier
// and the specifier's signature leaves `init` on.
const SPEC_MODEL: &str = "from typing import Any, dataclass_transform\n\n\ndef model_field(*, init: bool = True) -> Any:\n    return None\n\n\n@dataclass_transform(field_specifiers=(model_field,))\ndef model(cls: Any) -> Any:\n    return cls\n";
const SPEC_MODEL_UNLISTED: &str = "from typing import Any, dataclass_transform\n\n\ndef model_field(*, init: bool = True) -> Any:\n    return None\n\n\n@dataclass_transform()\ndef model(cls: Any) -> Any:\n    return cls\n";
const SPEC_MODEL_HIDDEN: &str = "from typing import Any, dataclass_transform\n\n\ndef model_field(*, init: bool = False) -> Any:\n    return None\n\n\n@dataclass_transform(field_specifiers=(model_field,))\ndef model(cls: Any) -> Any:\n    return cls\n";
const SPEC_DEFS: &str = "import time\nfrom collections.abc import Callable\n\nfrom pkg.spec_model import model, model_field\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\n@model\nclass _Specified:\n    build: Callable[[], None] = model_field()\n\n\nWAITING = _Specified(nap)\n";
const SPEC_USE: &str = "from pkg.spec_defs import _Specified\n\n\nasync def through_specifier(item: _Specified) -> None:\n    item.build()\n";
const HELD_FIELD: &str = "from pkg.held_defs import View, nap\n\n\nasync def through_field() -> None:\n    View(nap).run()\n";
// A frozen dataclass's field, and a store through a receiver of unknown class: a plain one
// raises on a frozen dataclass's or a named tuple's field, `object.__setattr__` gets past the
// frozen dataclass's `__setattr__`, and a named tuple's field refuses it too.
const HELD_FROZEN_DEFS: &str = "import time\nfrom collections.abc import Callable\nfrom dataclasses import dataclass\n\n\ndef nap() -> None:\n    time.sleep(1)\n\n\n@dataclass(frozen=True)\nclass Spec:\n    run: Callable[[], None]\n";
const HELD_FROZEN: &str = "from pkg.held_frozen_defs import Spec, nap\n\n\nasync def through_frozen() -> None:\n    Spec(nap).run()\n";
const HELD_PATCH_PLAIN: &str = "def patch(obj, f) -> None:\n    obj.run = f\n";
const HELD_PATCH_PAST_GUARD: &str =
    "def patch(obj, f) -> None:\n    object.__setattr__(obj, \"run\", f)\n";
const HELD_PARTIAL: &str = "from pkg.held_defs import Holder\n\n\nasync def through_partial() -> None:\n    Holder().run()\n";
const HELD_TABLE: &str = "from pkg.held_defs import TABLE\n\n\nasync def through_table(kind: str) -> None:\n    TABLE[kind]()\n";
const PASSED_DEFS: &str = "def ordered(xs):\n    return sorted(set(xs))\n";
const PASSED_DEFS_FIXED: &str = "def ordered(xs):\n    return [1, 2]\n";
const PASSED_USE: &str = "import sqlite3\n\nfrom pkg.passed_defs import ordered\n\n\ndef each(conn: sqlite3.Connection, ids):\n    for i in ordered(ids):\n        conn.execute(\"SELECT ?\", (i,))\n";
const ROWS_USE: &str = "from pkg.rows_db import authors, book\n\n\ndef each():\n    for r in authors():\n        book(r[0])\n";
// The third module binds the base's method to another function: the call may run that
// function instead. The base's class body binds it to another function on every path: the call
// runs that function.
const EXACT_SUB_REBINDING: &str = "from pkg import exact_base\n\n\ndef quiet(self, url):\n    return url\n\n\nsetattr(exact_base.Base, \"fetch\", quiet)\n";
const EXACT_BASE_REBOUND: &str = "import requests\n\n\ndef _quiet(self, url):\n    return url\n\n\nclass Base:\n    def fetch(self, url):\n        return requests.get(url)\n\n    fetch = _quiet\n";
// The base's class body binds the method to another function on some paths: the call may run
// either, so the report is not exact.
const EXACT_BASE_QUIET_ON_A_PATH: &str = "import os\n\nimport requests\n\n\ndef _quiet(self, url):\n    return url\n\n\nclass Base:\n    def fetch(self, url):\n        return requests.get(url)\n\n    if os.environ.get(\"QUIET\"):\n        fetch = _quiet\n";
// A module binds a blocking function's name to another function on some paths, then on every
// path, read from another module.
const EXACT_FETCH: &str = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
const EXACT_FETCH_ON_A_PATH: &str = "import os\n\nimport requests\n\n\ndef _quiet(url):\n    return url\n\n\ndef fetch(url):\n    return requests.get(url)\n\n\nif os.environ.get(\"QUIET\"):\n    fetch = _quiet\n";
const EXACT_FETCH_REBOUND: &str = "import requests\n\n\ndef _quiet(url):\n    return url\n\n\ndef fetch(url):\n    return requests.get(url)\n\n\nfetch = _quiet\n";
const EXACT_STAR: &str = "TIMEOUT = 1\n";
const EXACT_STAR_REBINDING: &str = "TIMEOUT = 1\n\n\ndef fetch(url):\n    return url\n";
const EXACT_FETCH_USE: &str =
    "from pkg import exact_fetch\n\n\nasync def serve():\n    exact_fetch.fetch(\"u\")\n";
const EXACT_FETCH_PATCHED: &str = "from unittest import mock\n\nfrom pkg import exact_fetch\n\n\ndef fake(url):\n    return url\n\n\ndef test_fetch():\n    with mock.patch.object(exact_fetch, \"fetch\", fake):\n        pass\n";
const EXACT_FETCH_UNPATCHED: &str = "from unittest import mock\n\nfrom pkg import exact_fetch\n\n\ndef fake(url):\n    return url\n\n\ndef test_fetch():\n    with mock.patch.object(exact_fetch, \"other\", fake):\n        pass\n";
const EXACT_FETCH_TEST_USE: &str =
    "from pkg import exact_fetch\n\n\nasync def test_serve():\n    exact_fetch.fetch(\"u\")\n";
// A table of a blocking function, called through by a test, which another test changes in place.
const EXACT_TABLE: &str = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n\n\nHANDLERS = {\"run\": fetch}\n";
const EXACT_TABLE_TEST_USE: &str = "from pkg import exact_table\n\n\nasync def test_serve():\n    exact_table.HANDLERS[\"run\"](\"u\")\n";
const EXACT_TABLE_CHANGED: &str = "from pkg import exact_table\n\n\ndef fake(url):\n    return url\n\n\ndef test_swap():\n    exact_table.HANDLERS[\"run\"] = fake\n";
const EXACT_TABLE_KEPT: &str =
    "from pkg import exact_table\n\n\ndef test_swap():\n    assert exact_table.HANDLERS\n";
// A function whose return gives the class its module global names, called by production code
// and by a test, while another test may patch the global.
const EXACT_RETURNED: &str = "import time\n\n\nclass Client:\n    def run(self):\n        time.sleep(1)\n\n\ndef make():\n    return Client()\n\n\nasync def serve():\n    make().run()\n";
const EXACT_RETURNED_TEST_USE: &str = "from pkg import exact_returned\n\n\nasync def test_serve():\n    exact_returned.make().run()\n";
const EXACT_RETURNED_PATCHED: &str = "from pkg import exact_returned\n\n\nclass Quiet:\n    def run(self):\n        pass\n\n\ndef test_quiet(monkeypatch):\n    monkeypatch.setattr(exact_returned, \"Client\", Quiet)\n";
const EXACT_RETURNED_KEPT: &str =
    "from pkg import exact_returned\n\n\ndef test_quiet():\n    assert exact_returned.Client\n";
// A function production code and a test call, while another test may store into its module
// global through what a call returns.
const EXACT_STORED: &str =
    "import time\n\n\ndef fetch():\n    time.sleep(1)\n\n\nasync def serve():\n    fetch()\n";
const EXACT_STORED_TEST_USE: &str =
    "from pkg import exact_stored\n\n\nasync def test_serve():\n    exact_stored.fetch()\n";
const EXACT_STORED_STORE: &str = "from pkg import exact_stored\n\n\ndef get_module():\n    return exact_stored\n\n\ndef test_swap():\n    get_module().fetch = lambda: None\n";
const EXACT_STORED_KEPT: &str = "from pkg import exact_stored\n\n\ndef get_module():\n    return exact_stored\n\n\ndef test_swap():\n    assert get_module().fetch\n";
// A method of the instance another module's global holds, which a third module binds on that
// instance (`ProjectDecls::file_stores_through_globals`): every call of the method on the class's
// instances may run what the store binds, while the global holds one.
const EXACT_INST: &str = "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nservice = Service()\n\n\nasync def handler():\n    service.fetch()\n";
const EXACT_INST_NONE: &str = "import time\n\n\nclass Service:\n    def fetch(self):\n        time.sleep(1)\n\n\nservice = None\n";
const EXACT_INST_USE: &str =
    "from pkg import exact_inst\n\n\nasync def view():\n    exact_inst.Service().fetch()\n";
const EXACT_INST_STORE: &str =
    "from pkg import exact_inst\n\n\ndef install():\n    exact_inst.service.fetch = lambda: None\n";
// A store of the name through a receiver of no known class, which binds no method: the store
// through the global is then all that changes when it comes and goes.
const EXACT_INST_TAG: &str = "def tag(obj):\n    obj.fetch = None\n";
const EXACT_INST_KEPT: &str =
    "from pkg import exact_inst\n\n\ndef install():\n    assert exact_inst.service.fetch\n";
// A class whose module star-imports another module after it: the import binds the class's name
// again once that module defines it, and may bind it to anything while the project has no such
// module; an instance made through the name is then of either class, or of none heki knows.
const EXACT_CLIENT: &str = "import requests\n\n\nclass Client:\n    def fetch(self, url):\n        return requests.get(url)\n\n\nfrom pkg.exact_rebind import *\n";
const EXACT_REBIND_CLIENT: &str = "class Client:\n    def fetch(self, url):\n        return url\n";
const EXACT_CLIENT_USE: &str = "from pkg import exact_client\n\n\nasync def serve():\n    exact_client.Client().fetch(\"u\")\n";
// A class a function binds under `global` (`ModuleDecls::made_in`): the module's name holds it
// once the module body runs the function on every path, and may be unbound when it runs on a
// branch; without the declaration the class is the function's own.
const EXACT_MADE: &str = "import time\n\n\ndef _define():\n    global Made\n\n    class Made:\n        def __init__(self):\n            time.sleep(1)\n\n\n_define()\n";
const EXACT_MADE_ON_A_BRANCH: &str = "import os\nimport time\n\n\ndef _define():\n    global Made\n\n    class Made:\n        def __init__(self):\n            time.sleep(1)\n\n\nif os.environ.get(\"MADE\"):\n    _define()\n";
const EXACT_MADE_LOCAL: &str = "import time\n\n\ndef _define():\n    class Made:\n        def __init__(self):\n            time.sleep(1)\n\n\n_define()\n";
const EXACT_MADE_USE: &str =
    "from pkg import exact_made\n\n\nasync def serve():\n    exact_made.Made()\n";
// A value that is either a class object a parameter holds by its type or a read of the class's
// name: the method called on what it makes is the class's while no module binds the name again.
const EXACT_JOINED: &str =
    "import time\n\n\nclass Base:\n    def method(self):\n        time.sleep(1)\n";
const EXACT_JOINED_USE: &str = "from pkg.exact_joined import Base\n\n\nasync def serve(factory: type[Base] | None = None):\n    cls = factory or Base\n    cls().method()\n";
const EXACT_JOINED_PATCH: &str = "def make():\n    return object\n";
const EXACT_JOINED_PATCH_STORES: &str = "from pkg import exact_joined\n\n\ndef make():\n    return object\n\n\nexact_joined.Base = make()\n";
// The base's method gets decorators: `typing.final` returns the method it is handed, and a
// decorator outside the ones heki knows may replace it, also one named `final` that another
// library defines.
const EXACT_BASE_FINAL: &str = "from typing import final\n\nimport requests\n\n\nclass Base:\n    @final\n    def fetch(self, url):\n        return requests.get(url)\n";
const EXACT_BASE_OTHER_FINAL: &str = "from mylib import final\n\nimport requests\n\n\nclass Base:\n    @final\n    def fetch(self, url):\n        return requests.get(url)\n";
const EXACT_BASE_TRACED: &str = "from typing import final\n\nimport requests\n\n\ndef traced(fn):\n    return fn\n\n\nclass Base:\n    @final\n    @traced\n    def fetch(self, url):\n        return requests.get(url)\n";

// Store types (`ModuleDecls::global_types`, `ClassDecl::attr_stores`): an `async def` calls a
// method on a module global, in its module and through an import, and on an instance attribute;
// another function of the module, a third module, and a subclass in another file start and stop
// storing an async client there.
const ST_CLIENT: &str = "import httpx\n\nclient = httpx.Client()\n\n\ndef configure():\n    return None\n\n\nasync def handler():\n    client.get(\"u\")\n";
const ST_CLIENT_REBOUND: &str = "import httpx\n\nclient = httpx.Client()\n\n\ndef configure():\n    global client\n    client = httpx.AsyncClient()\n\n\nasync def handler():\n    client.get(\"u\")\n";
const ST_USE: &str =
    "from pkg.st_client import client\n\n\nasync def serve():\n    client.get(\"u\")\n";
const ST_REBIND: &str = "def configure():\n    return None\n";
const ST_REBIND_STORES: &str = "import httpx\n\nimport pkg.st_client\n\n\ndef configure():\n    pkg.st_client.client = httpx.AsyncClient()\n";
const ST_REBIND_SAME: &str = "import httpx\n\nimport pkg.st_client\n\n\ndef configure():\n    pkg.st_client.client = httpx.Client(timeout=1)\n";
const ST_HOLDER: &str = "import httpx\n\n\nclass Holder:\n    def __init__(self):\n        self.client = httpx.Client()\n\n    async def handle(self):\n        self.client.get(\"u\")\n";
const ST_CHILD: &str = "class Other:\n    pass\n";
const ST_CHILD_SWAPPING: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\n\nclass Child(Holder):\n    def swap(self):\n        self.client = httpx.AsyncClient()\n";
const ST_CHILD_SAME: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\n\nclass Child(Holder):\n    def swap(self):\n        self.client = httpx.Client(timeout=1)\n";
const ST_CHILD_ANY: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\n\nclass Child(Holder):\n    def swap(self, name, value):\n        setattr(self, name, value)\n";
const ST_CHILD_MIXED: &str = "from pkg.st_holder import Holder\nfrom pkg.st_mixin import Mixin\n\n\nclass Child(Mixin, Holder):\n    pass\n";
const ST_CHILD_PARAM: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\n\ndef use(holder: Holder):\n    holder.client = httpx.AsyncClient()\n";
const ST_MIXIN: &str = "class Mixin:\n    def swap(self):\n        return None\n";
const ST_MIXIN_SWAPPING: &str = "import httpx\n\n\nclass Mixin:\n    def swap(self):\n        self.client = httpx.AsyncClient()\n";
// A global whose stores read another (`active = client`): its type holds until another module
// stores into the global it reads.
const ST_ACTIVE: &str = "import httpx\n\nclient = httpx.Client()\nother = httpx.Client()\nactive = client\n\n\ndef activate():\n    global active\n    active = client\n\n\nasync def handler():\n    active.get(\"u\")\n";
const ST_ACTIVE_STORES: &str = "def configure():\n    return None\n";
const ST_ACTIVE_STORES_CLIENT: &str = "import httpx\n\nimport pkg.st_active\n\n\ndef configure():\n    pkg.st_active.client = httpx.AsyncClient()\n";
const ST_ACTIVE_STORES_OTHER: &str = "import httpx\n\nimport pkg.st_active\n\n\ndef configure():\n    pkg.st_active.other = httpx.AsyncClient()\n";
// An attribute whose stores read another (`self.active = self.client`): its type holds until
// another module stores into the attribute it reads.
const ST_ATTR_ACTIVE: &str = "import httpx\n\n\nclass Holder:\n    def __init__(self):\n        self.client = httpx.Client()\n        self.active = self.client\n\n    def activate(self):\n        self.active = self.client\n\n    async def handle(self):\n        self.active.get(\"u\")\n";
const ST_ATTR_STORES: &str = "def configure():\n    return None\n";
const ST_ATTR_STORES_CLIENT: &str = "import httpx\n\nfrom pkg.st_attr_active import Holder\n\n\ndef configure(holder: Holder):\n    holder.client = httpx.AsyncClient()\n";
const ST_ATTR_STORES_OTHER: &str = "import httpx\n\nfrom pkg.st_attr_active import Holder\n\n\ndef configure(holder: Holder):\n    holder.other = httpx.AsyncClient()\n";
// A copy of an attribute between two instances of its class in another module
// (`second.client = first.client`) keeps the attribute's type, until a third module subclasses
// the class: through a receiver of the class, a copy may then carry what a subclass stores.
const ST_COPY_OWNER: &str = "import httpx\n\n\nclass Owner:\n    def __init__(self):\n        self.client = httpx.Client()\n\n    async def handle(self):\n        self.client.get(\"u\")\n";
const ST_COPY_STORES: &str = "from pkg.st_copy_owner import Owner\n\n\ndef copy(first: Owner, second: Owner):\n    second.client = first.client\n";
const ST_COPY_SUB: &str = "def unused():\n    return None\n";
const ST_COPY_SUB_CLASS: &str =
    "from pkg.st_copy_owner import Owner\n\n\nclass Sub(Owner):\n    pass\n";
// A store through an instance another module keeps in an attribute or a global, which only the
// stores of that attribute or global type.
const ST_KEEPER: &str = "def keep():\n    return None\n";
const ST_KEEPER_ATTR: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\n\nclass Keeper:\n    def __init__(self):\n        self.holder = Holder()\n\n    def swap(self):\n        self.holder.client = httpx.AsyncClient()\n";
const ST_KEEPER_GLOBAL: &str = "import httpx\n\nfrom pkg.st_holder import Holder\n\nholder = Holder()\n\n\ndef swap():\n    holder.client = httpx.AsyncClient()\n";
// A star import of a module whose `__all__` does not list the global keeps its type, until the
// module appends the global's name to its `__all__`.
const ST_STAR: &str = "import httpx\n\nclient = httpx.Client()\n\nfrom pkg.st_exporting import *  # noqa: E402, F403\n\n\nasync def handler():\n    client.get(\"u\")\n";
const ST_EXPORTING: &str = "__all__ = [\"other\"]\n\nother = 1\n";
const ST_EXPORTING_APPENDED: &str = "import httpx\n\n__all__ = [\"other\"]\n__all__.append(\"client\")\n\nother = 1\nclient = httpx.AsyncClient()\n";
// A global annotated with the library class of the connection it holds keeps where the
// connection was opened: its readers in other modules wait while it is opened on a file.
const ST_LITE: &str = "import sqlite3\n\nconn: sqlite3.Connection = sqlite3.connect(\"app.db\")\n";
const ST_LITE_IN_MEMORY: &str =
    "import sqlite3\n\nconn: sqlite3.Connection = sqlite3.connect(\":memory:\")\n";
const ST_LITE_USE: &str =
    "from pkg.st_lite import conn\n\n\nasync def serve():\n    conn.execute(\"SELECT 1\")\n";
// An attribute only a method other than `__init__` stores (`connect`) has the class of what it
// stores: a caller in another module waits on the client while `connect` stores a blocking one.
const ST_CONN: &str =
    "import httpx\n\n\nclass Conn:\n    def connect(self):\n        self.client = httpx.Client()\n";
const ST_CONN_ASYNC: &str = "import httpx\n\n\nclass Conn:\n    def connect(self):\n        self.client = httpx.AsyncClient()\n";
const ST_CONN_USE: &str =
    "from pkg.st_conn import Conn\n\n\nasync def serve(c: Conn):\n    c.client.get(\"u\")\n";

// Method lookups (`ProjectDecls::method_read_runs_no_code`): a helper looks up a method before it
// sleeps, inside a `try` whose handler goes on; a subclass in another module comes and goes.
const ML_BASE: &str = "class Steady:\n    def ready(self):\n        return True\n";
const RB_TOOLS: &str = "from pathlib import Path\n\n\nclass Tools:\n    def _resolve(self, path: str) -> Path:\n        return Path(path)\n\n    async def write(self, path: str, text: str) -> None:\n        self._resolve(path).write_text(text)\n";
const RB_PATCH: &str = "from pkg.rb_tools import Tools\n\n\ndef _other(self, path):\n    return path\n\n\ndef install() -> None:\n    Tools._resolve = _other\n";
const RB_PATCH_PLAIN: &str = "from pkg.rb_tools import Tools\n\n\ndef _other(self, path):\n    return path\n\n\ndef install() -> None:\n    pass\n";

const ML_USE: &str = "import time\n\nfrom pkg.ml_base import Steady\n\n\ndef wait_ready(s: Steady):\n    try:\n        s.ready\n        time.sleep(1)\n    except ValueError:\n        pass\n\n\nasync def serve(s: Steady):\n    wait_ready(s)\n";
const ML_SHADOW_GETTER: &str = "from pkg.ml_base import Steady\n\n\nclass Shadow(Steady):\n    @property\n    def ready(self):\n        raise ValueError(\"not ready\")\n";
const ML_SHADOW_METHOD: &str = "from pkg.ml_base import Steady\n\n\nclass Shadow(Steady):\n    def ready(self):\n        return False\n";
const ML_SHADOW_HOOKED: &str = "from pkg.ml_base import Steady\n\n\nclass Shadow(Steady):\n    def __getattribute__(self, name):\n        return object.__getattribute__(self, name)\n";

// Imported literal constants (`TypeCtx::global_literal`): an `async def` sleeps for a constant
// another module binds; the constant switches between no time and a wait, and a third module
// starts and stops rebinding it.
const LC_SETTINGS: &str = "PAUSE = 0\n";

const LC_SETTINGS_WAIT: &str = "PAUSE = 1\n";
const LC_SETTINGS_COMPUTED: &str = "BASE = 2\nPAUSE = BASE - 2\n";
const LC_USE: &str = "import time\n\nfrom pkg.lc_settings import PAUSE\n\n\nasync def nap():\n    time.sleep(PAUSE)\n";
const LC_REBIND: &str = "def configure():\n    return None\n";
const LC_REBIND_STORES: &str =
    "import pkg.lc_settings\n\n\ndef configure():\n    pkg.lc_settings.PAUSE = 5\n";

// A helper of another module returns before its wait when its parameter equals the literal
// the `async def` passes (`GuardTest::Equals`). The helper stops comparing, and compares again.
const EQ_ENGINES: &str = "import time\n\n\ndef get_engine(selection=\"python\"):\n    if selection == \"python\":\n        return None\n    time.sleep(1)\n    return selection\n";
const EQ_ENGINES_ALWAYS: &str = "import time\n\n\ndef get_engine(selection=\"python\"):\n    time.sleep(1)\n    return selection\n";
const EQ_USE: &str =
    "from pkg.eq_engines import get_engine\n\n\nasync def start():\n    get_engine(\"python\")\n";

// Witnesses through a helper (`MustExec::alternatives`): a helper calls a method whose two
// implementations wait in different calls, the one in another module through a longer chain, so
// the helper's shortest chain is the other's. An `async def` reaches the helper through a module
// that imports neither: editing the far implementation's wait changes only an alternative
// witness, and narrowing the helper's parameter to the other implementation changes only the
// helper's own alternatives (its chain stays).
const WIT_REPO: &str = "import requests\n\n\nclass Repo:\n    def get(self, key):\n        raise NotImplementedError\n\n\nclass Remote(Repo):\n    def get(self, key):\n        return requests.get(key)\n";
const WIT_LOCAL: &str = "import requests\n\nfrom pkg.wit_repo import Repo\n\n\ndef _send(key):\n    return requests.post(key)\n\n\nclass Local(Repo):\n    def get(self, key):\n        return _send(key)\n";
const WIT_LOCAL_PUT: &str = "import requests\n\nfrom pkg.wit_repo import Repo\n\n\ndef _send(key):\n    return requests.put(key)\n\n\nclass Local(Repo):\n    def get(self, key):\n        return _send(key)\n";
const WIT_LOCAL_QUIET: &str = "from pkg.wit_repo import Repo\n\n\ndef _send(key):\n    return key\n\n\nclass Local(Repo):\n    def get(self, key):\n        return _send(key)\n";
const WIT_FETCH: &str =
    "from pkg.wit_repo import Repo\n\n\ndef fetch(r: Repo, key):\n    return r.get(key)\n";
const WIT_FETCH_REMOTE: &str =
    "from pkg.wit_repo import Remote\n\n\ndef fetch(r: Remote, key):\n    return r.get(key)\n";
const WIT_MID: &str =
    "from pkg.wit_fetch import fetch\n\n\ndef load(r):\n    return fetch(r, \"k\")\n";
const WSEL_KINDS: &str = "class Request:\n    pass\n\n\nclass Response:\n    pass\n";
const WSEL_KINDS_PROTOCOL: &str = "from typing import Protocol, runtime_checkable\n\n\nclass Request:\n    pass\n\n\n@runtime_checkable\nclass Response(Protocol):\n    def render(self) -> str: ...\n";
const WSEL_RENDER: &str = "import time\n\nfrom pkg.wsel_kinds import Response\n\n\ndef wait(item):\n    time.sleep(1)\n\n\ndef request_segments(item):\n    wait(item)\n\n\ndef response_segments(item):\n    time.sleep(1)\n\n\ndef append(item):\n    if isinstance(item, Response):\n        return response_segments(item)\n    return request_segments(item)\n";
const WSEL_RETRY: &str = "import time\n\n\ndef retry(send):\n    try:\n        send()\n        time.sleep(0.1)\n    except OSError:\n        time.sleep(1)\n";
const WSEL_RETRY_IN_HANDLER: &str = "import time\n\n\ndef retry(send):\n    try:\n        send()\n    except OSError:\n        time.sleep(1)\n";
const WSEL_SERVE: &str = "from pkg.wsel_kinds import Request\nfrom pkg.wsel_render import append\nfrom pkg.wsel_retry import retry\n\n\nasync def compact():\n    append(Request())\n\n\nasync def send():\n    retry(print)\n";
const WIT_SERVE: &str = "from pkg.wit_mid import load\nfrom pkg.wit_repo import Repo\n\n\nasync def serve(r: Repo):\n    load(r)\n";

// Queue capacities (a heuristic `EFF101` on `queue.Queue.put`, a wait on another thread): a queue one module builds and another
// module's class stores, an `async def` putting on its parameter whose caller is in another
// module, and a class constant bounding a queue that a subclass in another module may define
// again.
const Q_TELEMETRY: &str = "import queue\n\n\nclass Telemetry:\n    def __init__(self, events: queue.Queue | None):\n        self._events = events\n\n    def enqueue(self, item):\n        if self._events is not None:\n            self._events.put(item)\n";
const Q_OWNER: &str = "import queue\n\nfrom pkg.q_telemetry import Telemetry\n\n\nclass Topology:\n    def __init__(self):\n        self._events = queue.Queue()\n        self.telemetry = Telemetry(self._events)\n";
const Q_PUBLISH: &str = "from pkg.q_telemetry import Telemetry\n\n\nasync def publish(t: Telemetry):\n    t.enqueue(1)\n";
const Q_DRAIN: &str = "import queue\n\n\nasync def drain(q: queue.Queue):\n    q.put(1)\n";
const Q_RUN: &str = "import queue\n\nfrom pkg.q_drain import drain\n\n\nasync def run():\n    await drain(queue.Queue(5))\n";
const Q_RUNNER: &str = "import queue\n\n\nclass Runner:\n    _MAX = 16\n\n    def __init__(self):\n        self._queue = queue.Queue(maxsize=self._MAX)\n\n    def stop(self):\n        self._queue.put(None, timeout=1.0)\n";
const Q_SMALL: &str =
    "from pkg.q_runner import Runner\n\n\nclass SmallRunner(Runner):\n    label = \"small\"\n";
const Q_HALT: &str =
    "from pkg.q_runner import Runner\n\n\nasync def halt(r: Runner):\n    r.stop()\n";
const Q_EVENTS: &str = "import queue\n\nEVENTS = queue.Queue()\n";
const Q_MIRROR: &str = "import queue\n\nfrom pkg.q_events import EVENTS\n\nMINE: queue.Queue = EVENTS\n\n\nasync def mirror():\n    MINE.put(1)\n";
const Q_LOCAL: &str =
    "async def local():\n    from pkg.q_events import EVENTS\n\n    EVENTS.put(1)\n";

// Locks taken again (`EFF109`): a subclass method holding the lock its base class's helper in
// another module takes, and a function holding a module global that a helper takes only when
// its argument says so.
const LOCK_POOL: &str = "import threading\n\nLOCK = threading.Lock()\n\n\nclass Pool:\n    def __init__(self):\n        self._lock = threading.Lock()\n\n    def size(self):\n        with self._lock:\n            return 1\n\n\ndef refill(force=False):\n    if force:\n        with LOCK:\n            return 1\n    return 0\n";
const LOCK_POOL_PLAIN: &str = "import threading\n\nLOCK = threading.Lock()\n\n\nclass Pool:\n    def __init__(self):\n        self._lock = threading.Lock()\n\n    def size(self):\n        return 1\n\n\ndef refill(force=False):\n    if force:\n        with LOCK:\n            return 1\n    return 0\n";
const LOCK_USE: &str = "from pkg.lock_pool import LOCK, Pool, refill\n\n\nclass Spool(Pool):\n    def grow(self):\n        with self._lock:\n            return self.size()\n\n\ndef drain():\n    with LOCK:\n        return refill()\n";
const LOCK_USE_FORCED: &str = "from pkg.lock_pool import LOCK, Pool, refill\n\n\nclass Spool(Pool):\n    def grow(self):\n        return self.size()\n\n\ndef drain():\n    with LOCK:\n        return refill(force=True)\n";

// One reader two tasks use (`EFF110`): the coroutine in another module that reads it, and a
// function gathering two of them.
const FAN_READ: &str = "import asyncio\n\n\nasync def read_line(reader: asyncio.StreamReader):\n    return await reader.readline()\n";
const FAN_READ_NOTHING: &str =
    "import asyncio\n\n\nasync def read_line(reader: asyncio.StreamReader):\n    return b\"\"\n";
const FAN_READ_LOCKED: &str = "import asyncio\n\nLOCK = asyncio.Lock()\n\n\nasync def read_line(reader: asyncio.StreamReader):\n    async with LOCK:\n        return await reader.readline()\n";
const FAN_USE: &str = "import asyncio\n\nfrom pkg.fan_read import read_line\n\n\nasync def both(reader: asyncio.StreamReader):\n    return await asyncio.gather(read_line(reader), read_line(reader))\n";

// Kept values (`MUT101` / `MUT111` exact claims): a cached property reads `raw` through a helper
// of a base class in another file; the writer calls a method of that base class and a function of
// a third file after its write; a subclass in a fourth file holds no value of the property, and
// a reader in a fifth reads it.
const KEPT_BASE: &str = "class Base:\n    def _key(self) -> str:\n        return self.raw.get(\"k\", \"\")\n\n    def after(self) -> None:\n        return None\n";
const KEPT_BASE_ONE_BRANCH: &str = "class Base:\n    def _key(self) -> str:\n        if self.flag:\n            return self.raw.get(\"k\", \"\")\n        return \"\"\n\n    def after(self) -> None:\n        return None\n";
const KEPT_BASE_INVALIDATING: &str = "class Base:\n    def _key(self) -> str:\n        return self.raw.get(\"k\", \"\")\n\n    def after(self) -> None:\n        self.__dict__.pop(\"features\", None)\n";
const KEPT_DROP: &str = "def cleanup(obj) -> None:\n    return None\n";
const KEPT_DROP_DELETING: &str = "def cleanup(obj) -> None:\n    del obj.features\n";
const KEPT_DROP_STORING: &str = "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg.kept_holder import Holder\n\n\ndef cleanup(obj: \"Holder\") -> None:\n    obj.features = None\n";
const KEPT_DROP_STORING_SIZE: &str = "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg.kept_holder import Holder\n\n\ndef cleanup(obj: \"Holder\") -> None:\n    obj.size = 0\n";
const KEPT_HOLDER: &str = "from functools import cached_property\n\nfrom pkg.kept_base import Base\nfrom pkg.kept_drop import cleanup\n\n\nclass Holder(Base):\n    def __init__(self, raw: dict[str, str], flag: bool) -> None:\n        self.raw = raw\n        self.flag = flag\n\n    @cached_property\n    def features(self) -> str:\n        return self._key()\n\n    def replace(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n        self.after()\n        cleanup(self)\n";
const KEPT_HOLDER_SIZE: &str = "from functools import cached_property\n\nfrom pkg.kept_base import Base\nfrom pkg.kept_drop import cleanup\n\n\nclass Holder(Base):\n    def __init__(self, raw: dict[str, str], flag: bool) -> None:\n        self.raw = raw\n        self.flag = flag\n\n    @cached_property\n    def features(self) -> str:\n        return self._key()\n\n    @cached_property\n    def size(self) -> int:\n        return len(self.raw)\n\n    def replace(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n        self.after()\n        cleanup(self)\n";
const KEPT_SUB: &str = "from pkg.kept_holder import Holder\n\n\nclass Sub(Holder):\n    def extra(self) -> int:\n        return 1\n";
const KEPT_SUB_PLAIN: &str = "from pkg.kept_holder import Holder\n\n\nclass Sub(Holder):\n    @property\n    def features(self) -> str:\n        return \"plain\"\n";
const KEPT_FAKES: &str = "from pkg.kept_holder import Holder\n\n\nclass FakeHolder(Holder):\n    def extra(self) -> int:\n        return 1\n";
const KEPT_FAKES_PLAIN: &str = "from pkg.kept_holder import Holder\n\n\nclass FakeHolder(Holder):\n    @property\n    def features(self) -> str:\n        return \"plain\"\n";
const KEPT_FAKES_SIZE: &str = "from functools import cached_property\n\nfrom pkg.kept_holder import Holder\n\n\nclass FakeHolder(Holder):\n    @cached_property\n    def size(self) -> int:\n        return len(self.raw)\n";
const KEPT_LAZY: &str = "import functools\n\n\nclass Lazy:\n    def __init__(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n\n    @functools.cached_property\n    def loaded(self) -> bool:\n        self.raw = {\"k\": \"v\"}\n        return True\n\n    @functools.cached_property\n    def features(self) -> str:\n        if self.loaded:\n            return self.raw.get(\"k\", \"\")\n        return self.raw.get(\"k\", \"\")\n";
const KEPT_FORGET: &str = "def forget(obj) -> None:\n    return None\n";
const KEPT_FORGET_DELETING: &str = "def forget(obj) -> None:\n    del obj.loaded\n";
const KEPT_READER: &str =
    "from pkg.kept_holder import Holder\n\n\ndef show(h: Holder) -> str:\n    return h.features\n";

// A dict built in a set's order in one module and written in another (`EFF112`): the builder
// sorts and stops, the writer sorts the keys and stops.
/// A sort whose key may tie two elements keeps their order in the set's (`key=len`), named in
/// the caller's message; a key ending with the element tells every pair apart.
const ORDER_TIES_SRC: &str =
    "def ranked(d: dict[str, int]) -> list[str]:\n    return sorted(set(d), key=len)\n";
const ORDER_TIES_SRC_LOWER: &str =
    "def ranked(d: dict[str, int]) -> list[str]:\n    return sorted(set(d), key=str.lower)\n";
const ORDER_TIES_SRC_TOTAL: &str = "def ranked(d: dict[str, int]) -> list[str]:\n    return sorted(set(d), key=lambda n: (len(n), n))\n";
const ORDER_TIES_USE: &str = "import json\nfrom pathlib import Path\n\nfrom pkg.order_ties_src import ranked\n\n\ndef save(d: dict[str, int], path: Path) -> None:\n    path.write_text(json.dumps(ranked(d)))\n";
/// A set sorted by a function of its own module whose every value holds the element, and a
/// module that binds that function's name to a key that may tie two elements, then only reads it.
const ORDER_KEY: &str = "import json\nfrom pathlib import Path\n\n\ndef rank(name):\n    return (len(name), name)\n\n\ndef save(names: set[str], path: Path) -> None:\n    path.write_text(json.dumps(sorted(names, key=rank)))\n";
const ORDER_KEY_READ: &str =
    "from pkg import order_key\n\n\ndef ranking():\n    return order_key.rank\n";
const ORDER_KEY_REBOUND: &str = "from pkg import order_key\n\norder_key.rank = str.lower\n";
const ORDER_SRC: &str =
    "def table(d: dict[str, int]) -> dict[str, int]:\n    return {k: d[k] for k in set(d)}\n";
const ORDER_SRC_SORTED: &str = "def table(d: dict[str, int]) -> dict[str, int]:\n    return {k: d[k] for k in sorted(set(d))}\n";
const ORDER_USE: &str = "import json\nfrom pathlib import Path\n\nfrom pkg.order_src import table\n\n\ndef save(d: dict[str, int], path: Path) -> None:\n    path.write_text(json.dumps(table(d)))\n";
const ORDER_USE_SORTED: &str = "import json\nfrom pathlib import Path\n\nfrom pkg.order_src import table\n\n\ndef save(d: dict[str, int], path: Path) -> None:\n    path.write_text(json.dumps(table(d), sort_keys=True))\n";
// A dict built in a set's order and kept in an attribute of an object in one module, written
// by a function of another module reading the attribute (`EFF112`): the module storing it sorts
// and stops.
const ORDER_KEEP: &str = "class Field:\n    def __init__(self) -> None:\n        self.extra: dict[str, int] = {}\n\n\ndef collect(field: Field, names: list[str]) -> None:\n    field.extra = {k: 1 for k in set(names)}\n";
const ORDER_KEEP_SORTED: &str = "class Field:\n    def __init__(self) -> None:\n        self.extra: dict[str, int] = {}\n\n\ndef collect(field: Field, names: list[str]) -> None:\n    field.extra = {k: 1 for k in sorted(set(names))}\n";
/// A project exception whose message `EFF112` reads only while no class on its way defines
/// `__str__`, and the module raising it with a set's order in the message.
const ORDER_ERRS: &str = "class Failure(ValueError):\n    pass\n";
const ORDER_ERRS_SHOWN: &str =
    "class Failure(ValueError):\n    def __str__(self) -> str:\n        return \"failure\"\n";
const ORDER_ERRS_PLAIN: &str = "class Shown(ValueError):\n    def __str__(self) -> str:\n        return \"failure\"\n\n\nclass Failure(Shown):\n    pass\n";
const ORDER_RAISE: &str = "from pkg.order_errs import Failure\n\n\ndef _listed(names: set[str]) -> str:\n    return \", \".join(names)\n\n\ndef check(names: list[str]) -> None:\n    raise Failure(_listed(set(names)))\n";
/// A tuple whose items keep their places: the builder in another module returns the dict built
/// in a set's order at the place the writer reads, then at the other place.
const ORDER_SRC_PAIR: &str = "def table(d: dict[str, int]) -> tuple[int, dict[str, int]]:\n    return len(d), {k: d[k] for k in set(d)}\n";
const ORDER_SRC_SWAPPED: &str = "def table(d: dict[str, int]) -> tuple[dict[str, int], int]:\n    return {k: d[k] for k in set(d)}, len(d)\n";
const ORDER_USE_ROWS: &str = "import json\nfrom pathlib import Path\n\nfrom pkg.order_src import table\n\n\ndef save(d: dict[str, int], path: Path) -> None:\n    count, rows = table(d)\n    path.write_text(json.dumps(rows))\n";
const ORDER_KEPT_USE: &str = "import json\nfrom pathlib import Path\n\nfrom pkg.order_keep import Field\n\n\ndef dump(field: Field, path: Path) -> None:\n    path.write_text(json.dumps(field.extra))\n";
// A clause around a call into another module (`EFF114`): the call cycle closes and opens there.
const REC_HANDLER: &str = "from pkg.rec_walk import descend\n\n\ndef visit(node):\n    return descend(node)\n\n\ndef measure(node):\n    try:\n        return visit(node)\n    except Exception:\n        return 0\n";
// A handler reporting the error and returning its exit status through a constant of another
// module (`EFF114`): the status is an integer, a string, or bound twice.
const REC_STATUS_CODES: &str = "FAILED = 4\n";
const REC_STATUS_CODES_TEXT: &str = "FAILED = \"4\"\n";
const REC_STATUS_CODES_REBOUND: &str = "FAILED = 4\nFAILED = 5\n";
const REC_STATUS: &str = "import sys\n\nfrom pkg.rec_status_codes import FAILED\n\n\ndef visit(node):\n    return sum(visit(child) for child in node)\n\n\ndef main(node):\n    try:\n        visit(node)\n        return 0\n    except Exception:\n        print(\"cannot visit the tree\", file=sys.stderr)\n        return FAILED\n";
const REC_WALK: &str = "def descend(node):\n    return len(node)\n";
const REC_WALK_BACK: &str = "from pkg import rec_handler\n\n\ndef descend(node):\n    return sum(rec_handler.visit(child) for child in node)\n";
// A function of another module handed to a thread and to `filter` (`EFF115`): it changes between
// `def` and `async def` there.
const CORO_JOBS: &str = "def flush(n):\n    return n\n";
const CORO_JOBS_ASYNC: &str = "async def flush(n):\n    return n\n";
const CORO_USE: &str = "import threading\n\nfrom pkg.coro_jobs import flush\n\n\ndef start(items):\n    threading.Thread(target=flush, args=(1,)).start()\n    return list(filter(flush, items))\n";
// Generators nothing iterates (`EFF116`): a function of another module changes between a plain
// function and a generator function, and so do a method and its override in a third module,
// called directly and through a name bound to the bound method.
const GEN_JOBS: &str = "def rows(n):\n    return [n]\n";
const GEN_JOBS_GENERATOR: &str = "def rows(n):\n    yield n\n";
const GEN_BASE: &str = "class Source:\n    def rows(self):\n        yield 1\n";
const GEN_BASE_PLAIN: &str = "class Source:\n    def rows(self):\n        return [1]\n";
const GEN_SUB: &str = "from pkg.gen_base import Source\n\n\nclass Cached(Source):\n    def rows(self):\n        yield 2\n";
const GEN_SUB_PLAIN: &str = "from pkg.gen_base import Source\n\n\nclass Cached(Source):\n    def rows(self):\n        return [2]\n";
const GEN_USE: &str = "import threading\n\nfrom pkg.gen_base import Source\nfrom pkg.gen_jobs import rows\n\n\ndef start(n, source: Source):\n    rows(n)\n    threading.Thread(target=rows, args=(n,)).start()\n    source.rows()\n    rows_of = source.rows\n    rows_of()\n    if not rows(n):\n        return 0\n    return 1\n";

// State a thread writes holding a lock (`EFF117`): the thread's writer, the helper taking the
// lock, and the start of the thread are in the base class's module; a subclass in another module
// writes the state.
const LOCKED_BASE: &str = "import threading\n\n\nclass Counter:\n    def __init__(self):\n        self._lock = threading.Lock()\n        self.count = 0\n\n    def start(self):\n        threading.Thread(target=self._tick).start()\n\n    def _tick(self):\n        with self._lock:\n            self.count += 1\n\n    def _acquire(self):\n        self._lock.acquire()\n\n    def _give(self):\n        self._lock.release()\n";
// A scheduler only the generation thread of its manager runs (`EFF117`): the manager starts that
// thread after a method of its base class, in a module of its own, found the thread it keeps not
// alive, and a fourth module starts the manager.
const ONE_SCHEDULER: &str = "import threading\n\n\nclass Scheduler:\n    def __init__(self):\n        self._lock = threading.Lock()\n        self.waiting = {}\n\n    def add(self, rid):\n        self.waiting[rid] = None\n\n    def clear(self):\n        with self._lock:\n            self.waiting.clear()\n";
const ONE_BASE: &str = "class Runner:\n    def is_running(self):\n        return self._thread is not None and self._thread.is_alive()\n";
const ONE_MANAGER: &str = "import threading\n\nfrom pkg.one_base import Runner\nfrom pkg.one_scheduler import Scheduler\n\n\nclass Manager(Runner):\n    def __init__(self):\n        self.scheduler = Scheduler()\n        self._thread = None\n\n    def start(self):\n        if self.is_running():\n            return\n        self._thread = threading.Thread(target=self._loop)\n        self._thread.start()\n\n    def _loop(self):\n        self.scheduler.add(1)\n        self.scheduler.clear()\n";
const ONE_SERVE: &str = "from pkg.one_manager import Manager\n\n\ndef serve(manager: Manager) -> None:\n    manager.start()\n";
const LOCKED_USE: &str = "from pkg.locked_base import Counter\n\n\nclass Resettable(Counter):\n    def reset(self):\n        self.count = 0\n";
// A subclass whose constructor writes the state after a method of the base class starts the
// thread.
const LOCKED_INIT: &str = "from pkg.locked_base import Counter\n\n\nclass Started(Counter):\n    def __init__(self):\n        super().__init__()\n        self.start()\n        self.count = 0\n";
// A claim whose heartbeat thread runs `command`, and a subclass in another module writing the
// state holding its lock there, which replaces `release` without calling it.
const CLAIM_BASE: &str = "import threading\n\n\nclass Claim:\n    def __init__(self):\n        self.held = False\n\n    def start(self):\n        def renew():\n            self.command()\n\n        threading.Thread(target=renew).start()\n\n    def command(self):\n        return 0\n\n    def release(self):\n        self.held = False\n";
const CLAIM_LOCKED: &str = "import threading\n\nfrom pkg.claim_base import Claim\n\n\nclass LockedClaim(Claim):\n    def __init__(self):\n        super().__init__()\n        self._lock = threading.Lock()\n\n    def command(self):\n        with self._lock:\n            self.held = True\n        return 0\n\n    def release(self):\n        with self._lock:\n            self.held = False\n";
const LOCKED_USE_HELD: &str = "from pkg.locked_base import Counter\n\n\nclass Resettable(Counter):\n    def reset(self):\n        self._acquire()\n        self.count = 0\n        self._give()\n";
// A module list one module appends to holding a lock and another clears holding none; a third
// module runs the appending function, directly or on a thread.
const LOCKED_LIST: &str = "import threading\n\n_lock = threading.Lock()\nseen: list[str] = []\n\n\ndef add(line: str) -> None:\n    with _lock:\n        seen.append(line)\n";
const LOCKED_LIST_CLEAR: &str =
    "from pkg import locked_list\n\n\ndef clear() -> None:\n    locked_list.seen.clear()\n";
const LOCKED_LIST_RUN: &str =
    "from pkg.locked_list import add\n\n\ndef run(line: str) -> None:\n    add(line)\n";
// A module calling the clearing function holding the list's lock, and a lock of its own.
const LOCKED_LIST_RESET: &str = "import threading\n\nfrom pkg.locked_list import _lock\nfrom pkg.locked_list_clear import clear\n\n_other = threading.Lock()\n\n\ndef reset() -> None:\n    with _lock:\n        clear()\n";
// A thread class, and its subclass in another module whose `run` calls the appending function.
const LOCKED_LIST_BASE: &str = "import threading\n\n\nclass Worker(threading.Thread):\n    pass\n";
const LOCKED_LIST_FEED: &str = "from pkg.locked_list import add\nfrom pkg.locked_list_base import Worker\n\n\nclass Feeder(Worker):\n    def run(self):\n        add(\"fed\")\n";
// A base class's method writing a timer, a subclass in another module calling it holding its
// lock and arming the timer again holding it on a timer thread, and a sibling subclass in a
// third module calling it without a lock.
const TIMER_BASE: &str = "class Base:\n    def __init__(self):\n        self._timer = None\n\n    def _clear(self):\n        self._timer = None\n";
const TIMER_THREAD: &str = "import threading\n\nfrom pkg.timer_base import Base\n\n\nclass ThreadTimer(Base):\n    def __init__(self):\n        super().__init__()\n        self._lock = threading.Lock()\n\n    def update(self):\n        with self._lock:\n            self._clear()\n            self._timer = threading.Timer(1.0, self._fired)\n            self._timer.start()\n\n    def _fired(self):\n        with self._lock:\n            self._timer = threading.Timer(1.0, self._fired)\n            self._timer.start()\n";
const TIMER_LOOP: &str = "from pkg.timer_base import Base\n\n\nclass LoopTimer(Base):\n    async def update(self):\n        self._clear()\n";

// `EFF119`: a generator in one module yielding inside a project context manager of another that
// holds a task group across its yield, an app module handing the generator to `Depends`, and a
// project class of a third module entering a task group in its `__aenter__`.
const SCOPES: &str = "from contextlib import asynccontextmanager\n\nimport anyio\n\n\n@asynccontextmanager\nasync def scoped():\n    async with anyio.create_task_group() as tg:\n        yield tg\n";
const SCOPES_OUTSIDE: &str = "from contextlib import asynccontextmanager\n\nimport anyio\n\n\n@asynccontextmanager\nasync def scoped():\n    async with anyio.create_task_group() as tg:\n        pass\n    yield tg\n";
const SCOPED_GEN_USE: &str = "from pkg.scopes import scoped\n\n\nasync def stream():\n    async with scoped():\n        yield 1\n";
const SCOPED_GEN_APP: &str = "from fastapi import Depends\n\nfrom pkg.scoped_use import stream\n\n\ndef endpoint(s=Depends(stream)):\n    return s\n";
const SESSION: &str = "import anyio\n\n\nclass Session:\n    async def __aenter__(self):\n        self._tg = anyio.create_task_group()\n        await self._tg.__aenter__()\n        return self\n\n    async def __aexit__(self, *exc):\n        return await self._tg.__aexit__(*exc)\n";
const SESSION_QUIET: &str = "class Session:\n    async def __aenter__(self):\n        return self\n\n    async def __aexit__(self, *exc):\n        return None\n";
const SESSION_USE: &str = "from pkg.session import Session\n\n\nasync def events():\n    async with Session():\n        yield 1\n";

// `DATA104`: a model in one module deriving from a model of another, whose `model_config`
// chooses Python's `re` or leaves the Rust engine.
const ENGINE_BASE_PYTHON: &str = "from pydantic import BaseModel, ConfigDict\n\n\nclass Base(BaseModel):\n    model_config = ConfigDict(regex_engine=\"python-re\")\n";
const ENGINE_BASE_RUST: &str = "from pydantic import BaseModel, ConfigDict\n\n\nclass Base(BaseModel):\n    model_config = ConfigDict(frozen=True)\n";
const ENGINE_MODEL: &str = "from pydantic import Field\n\nfrom pkg.engine_base import Base\n\n\nclass Release(Base):\n    tag: str = Field(pattern=r\"^(?!draft-)\")\n";

// A `finally` body awaiting a helper in another module that sleeps (`EFF118`), and a third module
// calling the function holding the cleanup.
const CLEANUP_HELPERS: &str =
    "import anyio\n\n\nasync def stop() -> None:\n    await anyio.sleep(1)\n";
const CLEANUP_USE: &str = "from pkg.cleanup_helpers import stop\n\n\nasync def close() -> None:\n    try:\n        pass\n    finally:\n        await stop()\n        print(\"stopped\")\n";
const CLEANUP_CALLER: &str = "import anyio\n\nfrom pkg.cleanup_use import close\n\n\nasync def shutdown() -> None:\n    with anyio.CancelScope(shield=True):\n        await close()\n";

// A function reading a file, and the entry point of another module calling it (`EFF121`).
const ESCAPING_LOAD: &str = "from pathlib import Path\n\n\ndef read(path: str) -> str:\n    return Path(path).read_text()\n";
const ESCAPING_CLI: &str = "import sys\n\nfrom pkg.escaping_load import read\n\n\ndef main() -> None:\n    print(read(sys.argv[1]))\n";
const ESCAPING_MID: &str =
    "from pkg.escaping_load import read\n\n\ndef relay(path: str) -> str:\n    return read(path)\n";

// A parser warning before it raises, and a function of another module calling it again after
// the exception (`EFF124`).
const RETRY_PARSE: &str = "import warnings\n\n\nclass Refused(Exception):\n    pass\n\n\ndef parse(names: list[str], strict: bool = True) -> list[str]:\n    for name in names:\n        warnings.warn(name)\n        if strict and not name.isidentifier():\n            raise Refused(name)\n    return names\n";
const RETRY_LOAD: &str = "from pkg.retry_parse import Refused, parse\n\n\ndef load(names: list[str]) -> list[str]:\n    try:\n        return parse(names)\n    except Refused:\n        return parse(names, strict=False)\n";
// A redo of the parser when its first list is empty, and a module declaring a subclass of `list`,
// whose `__len__` could keep the first list (`EFF124`).
const RETRY_MEASURED: &str = "from pkg.retry_parse import parse\n\n\ndef measured(names: list[str]) -> list[str]:\n    models = parse(names, strict=False)\n    if len(models) == 0:\n        models = parse(names, strict=False)\n    return models\n";
const RETRY_ROWS: &str = "class Rows(list):\n    def __len__(self) -> int:\n        return 1\n";

// `MUT115`: the declarations of a copied class and of the builtin containers' subclasses in
// other modules, and a helper in another module, decide whether a change below a copy states
// the exact claim.
const COPIED_NODE: &str =
    "class Node:\n    def __init__(self) -> None:\n        self.children: list[int] = []\n";
const COPIED_NODE_HOOKED: &str = "class Node:\n    def __init__(self) -> None:\n        self.children: list[int] = []\n\n    def __copy__(self):\n        node = Node()\n        node.children = list(self.children)\n        return node\n";
const COPY_USER: &str = "import copy\n\nfrom pkg.copied_node import Node\n\n\ndef adopted(node: Node) -> Node:\n    clone = copy.copy(node)\n    clone.children.append(1)\n    return clone\n\n\ndef with_base(options: dict[str, list[str]]) -> None:\n    result = options.copy()\n    result[\"bases\"].append(\"x\")\n";
const COPY_HELPER: &str = "def grow(rows):\n    return len(rows)\n";
const COPY_HELPER_GROWING: &str = "def grow(rows):\n    rows.append(1)\n";
const COPY_HANDED: &str = "from pkg.copy_helper import grow\n\n\ndef handed(options: dict[str, list[int]]) -> None:\n    result = dict(options)\n    grow(result[\"rows\"])\n";
// A copy hook bound on the copied class after its body, from another module, and a decorator of
// another module that reads the class or binds a copy hook on it.
const COPY_PATCH: &str = "from pkg.copied_node import Node\n\n\ndef _copy(self):\n    return self\n\n\nNode.__copy__ = _copy\n";
const COPIED_NODE_DECORATED: &str = "from pkg.copy_deco import register\n\n\n@register\nclass Node:\n    def __init__(self) -> None:\n        self.children: list[int] = []\n";
const COPY_DECO: &str = "def register(cls):\n    print(cls.__name__)\n    return cls\n";
const COPY_DECO_HOOK: &str = "def _copy(self):\n    return self\n\n\ndef register(cls):\n    cls.__copy__ = _copy\n    return cls\n";
// A store under a name built at run time through a value that may be a class object: a name
// that is never a copy hook's, one that may be, and the same one through an instance.
const COPY_FILL_NO_HOOK: &str =
    "def fill(target, name, value):\n    setattr(target, f\"_cached_{name}\", value)\n";
const COPY_FILL_HOOK: &str =
    "def fill(target, name, value):\n    setattr(target, f\"__{name}__\", value)\n";
const COPY_FILL_INSTANCE: &str = "import types\n\n\ndef fill(name, value):\n    target = types.SimpleNamespace()\n    setattr(target, f\"__{name}__\", value)\n";

// `MUT202` through summaries of changes below a parameter's items: a helper two modules below
// changes an item of its own copy of what it is handed, then gives that item a new list first; a
// relay in between hands the helper a copy of its parameter.
const ITEM_TAG: &str = "def tag(x):\n    draft = dict(x)\n    draft[\"tags\"].append(1)\n";
const ITEM_TAG_REBINDING: &str =
    "def tag(x):\n    draft = dict(x)\n    draft[\"tags\"] = []\n    draft[\"tags\"].append(1)\n";
const ITEM_RELAY: &str = "from pkg.item_tag import tag\n\n\ndef relay(x):\n    tag(dict(x))\n";
const ITEM_USER: &str = "from pkg.catalog import Catalog\nfrom pkg.item_relay import relay\n\n\ndef use(c: Catalog):\n    relay(c.entry(\"k\"))\n";

/// The project before the first step (every file is opened).
fn initial_files() -> Vec<(&'static str, String)> {
    [
        ("pkg/__init__.py", ""),
        ("pkg/low.py", LOW),
        ("pkg/mid.py", MID),
        ("pkg/top.py", TOP),
        ("pkg/shapes.py", SHAPES),
        ("pkg/keys.py", KEYS),
        ("pkg/token_base.py", TOKEN_BASE),
        ("pkg/token_user.py", TOKEN_USER),
        ("pkg/remote.py", REMOTE),
        ("pkg/reader.py", READER),
        ("pkg/kept_base.py", KEPT_BASE),
        ("pkg/kept_drop.py", KEPT_DROP),
        ("pkg/kept_holder.py", KEPT_HOLDER),
        ("pkg/kept_sub.py", KEPT_SUB),
        ("pkg/kept_reader.py", KEPT_READER),
        ("pkg/kept_lazy.py", KEPT_LAZY),
        ("pkg/kept_forget.py", KEPT_FORGET),
        ("pkg/guard_net.py", GUARD_NET),
        ("pkg/guard_use.py", GUARD_USE),
        ("pkg/guard_default_use.py", GUARD_DEFAULT_USE),
        ("pkg/guard_conn.py", GUARD_CONN),
        ("pkg/catalog_nap.py", CATALOG_NAP),
        ("pkg/catalog_use.py", CATALOG_USE),
        ("pkg/guard_conn_use.py", GUARD_CONN_USE),
        ("pkg/buf_read.py", BUF_READ),
        ("pkg/buf_use.py", BUF_USE),
        ("pkg/buf_default_use.py", BUF_DEFAULT_USE),
        ("pkg/ret_deps.py", RET_DEPS),
        ("pkg/ret_use.py", RET_USE),
        ("pkg/guard_global.py", GUARD_GLOBAL),
        ("pkg/guard_global_use.py", GUARD_GLOBAL_USE),
        ("pkg/model.py", MODEL),
        ("pkg/ops.py", OPS),
        ("pkg/store.py", STORE),
        ("pkg/service.py", SERVICE),
        ("pkg/uses_extra.py", USES_EXTRA),
        ("pkg/svc.py", SVC),
        ("pkg/svc_user.py", SVC_USER),
        ("pkg/conf.py", CONF),
        ("pkg/api.py", API),
        ("pkg/engines.py", ENGINES),
        ("pkg/holder.py", HOLDER),
        ("pkg/garage.py", GARAGE),
        ("pkg/base.py", BASE),
        ("pkg/derived.py", DERIVED),
        ("pkg/mixin.py", MIXIN),
        ("pkg/holding.py", HOLDER_BASE),
        ("pkg/sub.py", HOLDER_SUB),
        ("pkg/prep_mixin.py", PREP_MIXIN),
        ("pkg/prepared.py", PREPARED),
        ("pkg/prep_sub.py", PREP_SUB),
        ("pkg/adj_view.py", ADJ_VIEW),
        ("pkg/adj_base.py", ADJ_BASE),
        ("pkg/adj_helper.py", ADJ_HELPER),
        ("pkg/adj_graph.py", ADJ_GRAPH),
        ("pkg/shape.py", SHAPE),
        ("pkg/square.py", SQUARE),
        ("pkg/draw.py", DRAW),
        ("pkg/ui/__init__.py", UI_INIT),
        ("pkg/ui/base.py", UI_BASE),
        ("pkg/ui/impl.py", UI_IMPL),
        ("pkg/consumer.py", CONSUMER),
        ("pkg/frozen/__init__.py", ""),
        ("pkg/frozen/records.py", RECORDS),
        ("pkg/frozen/model.py", FROZEN_MODEL),
        ("pkg/frozen/helpers.py", FROZEN_HELPERS),
        ("pkg/frozen/configure.py", CONFIGURE),
        ("pkg/held/__init__.py", ""),
        ("pkg/held/model.py", HELD_MODEL),
        ("pkg/held/make.py", HELD_MAKE),
        ("pkg/held/write.py", HELD_WRITE),
        ("pkg/roview/__init__.py", ""),
        ("pkg/roview/model.py", RO_VIEW),
        ("pkg/roview/helpers.py", RO_VIEW_HELPERS),
        ("pkg/roview/decide.py", RO_VIEW_DECIDE),
        ("pkg/ro/__init__.py", RO_INIT),
        ("pkg/ro/helpers.py", RO_HELPERS),
        ("pkg/ro/callers.py", RO_CALLERS),
        ("pkg/ro/low.py", RO_LOW),
        ("pkg/ro/mid.py", RO_MID),
        ("pkg/ro/stats.py", RO_STATS),
        ("pkg/ro/impl.py", RO_IMPL),
        ("pkg/ro/same.py", RO_SAME),
        ("pkg/ro/forward.py", RO_FORWARD),
        ("pkg/ro/forward_use.py", RO_FORWARD_USE),
        ("pkg/own_prepare.py", OWN_PREPARE),
        ("pkg/own_wrap.py", OWN_WRAP),
        ("pkg/own_use.py", OWN_USE),
        ("pkg/own_base.py", OWN_BASE),
        ("pkg/own_sub.py", OWN_SUB),
        ("pkg/own_pick.py", OWN_PICK),
        ("pkg/own_pick_use.py", OWN_PICK_USE),
        ("pkg/own_wrap_error.py", OWN_WRAP_ERROR),
        ("pkg/own_raise.py", OWN_RAISE),
        ("pkg/lock_pool.py", LOCK_POOL),
        ("pkg/lock_use.py", LOCK_USE),
        ("pkg/fan_read.py", FAN_READ),
        ("pkg/fan_use.py", FAN_USE),
        ("pkg/order_ties_src.py", ORDER_TIES_SRC),
        ("pkg/order_ties_use.py", ORDER_TIES_USE),
        ("pkg/order_key.py", ORDER_KEY),
        ("pkg/order_key_patch.py", ORDER_KEY_READ),
        ("pkg/order_src.py", ORDER_SRC),
        ("pkg/order_use.py", ORDER_USE),
        ("pkg/order_keep.py", ORDER_KEEP),
        ("pkg/order_kept_use.py", ORDER_KEPT_USE),
        ("pkg/order_errs.py", ORDER_ERRS),
        ("pkg/order_raise.py", ORDER_RAISE),
        ("pkg/rec_handler.py", REC_HANDLER),
        ("pkg/rec_walk.py", REC_WALK),
        ("pkg/rec_status.py", REC_STATUS),
        ("pkg/rec_status_codes.py", REC_STATUS_CODES),
        ("pkg/coro_jobs.py", CORO_JOBS),
        ("pkg/coro_use.py", CORO_USE),
        ("pkg/locked_base.py", LOCKED_BASE),
        ("pkg/locked_use.py", LOCKED_USE),
        ("pkg/gen_jobs.py", GEN_JOBS),
        ("pkg/gen_base.py", GEN_BASE),
        ("pkg/gen_sub.py", GEN_SUB),
        ("pkg/gen_use.py", GEN_USE),
        ("pkg/plot.py", RO_PLOT),
        ("pkg/loops.py", LOOPS),
        ("pkg/compat.py", COMPAT),
        ("pkg/ledger.py", LEDGER),
        ("pkg/acct_ops.py", ACCT_OPS),
        ("pkg/accounts.py", ACCOUNTS),
        ("pkg/pure_ops.py", PURE_OPS),
        ("pkg/pure.py", PURE),
        ("pkg/portable_ops.py", PORTABLE_OPS),
        ("pkg/portable.py", PORTABLE),
        ("pkg/portable_boot.py", PORTABLE_BOOT),
        ("pkg/layer_ops.py", LAYER_OPS),
        ("pkg/layer/__init__.py", ""),
        ("pkg/layer/view.py", LAYER_VIEW),
        ("pkg/outside_view.py", OUTSIDE_VIEW),
        ("pkg/chain_low.py", CHAIN_LOW),
        ("pkg/chain_mid.py", CHAIN_MID),
        ("pkg/chain_top.py", CHAIN_TOP),
        ("pkg/offload.py", OFFLOAD),
        ("pkg/view.py", VIEW),
        ("pkg/worker_ops.py", WORKER_OPS),
        ("pkg/rank_key.py", RANK_KEY),
        ("pkg/rank_user.py", RANK_USER),
        ("pkg/worker_view.py", WORKER_VIEW),
        ("pkg/feed.py", FEED),
        ("pkg/feed_user.py", FEED_USER),
        ("pkg/waits.py", WAITS),
        ("pkg/waiter.py", WAITER),
        ("pkg/fills.py", FILLS),
        ("pkg/drain.py", DRAIN),
        ("pkg/handoff.py", HANDOFF),
        ("pkg/levels.py", LEVELS),
        ("pkg/levels_user.py", LEVELS_USER),
        ("pkg/rows.py", ROWS),
        ("pkg/join_user.py", JOIN_USER),
        ("pkg/span_base.py", SPAN_BASE),
        ("pkg/span_user.py", SPAN_USER),
        ("pkg/levels_docs.py", LEVELS_DOCS),
        ("pkg/stmts.py", STMTS),
        ("pkg/stmts_chain.py", STMTS_CHAIN),
        ("pkg/stmts_run.py", STMTS_RUN),
        ("pkg/queue_cfg.py", QUEUE_CFG),
        ("pkg/queue_feeder.py", QUEUE_FEEDER),
        ("pkg/queue_reader.py", QUEUE_READER),
        ("pkg/schema.py", SCHEMA),
        ("pkg/schema_reader.py", SCHEMA_READER),
        ("pkg/queue_mapper.py", QUEUE_MAPPER),
        ("pkg/sniff.py", SNIFF),
        ("pkg/sniff_more.py", SNIFF_MORE),
        ("pkg/sniff_user.py", SNIFF_USER),
        ("pkg/store_tables.py", STORE_TABLES),
        ("pkg/store_peek.py", STORE_PEEK),
        ("pkg/catalog.py", CATALOG),
        ("pkg/item_tag.py", ITEM_TAG),
        ("pkg/item_relay.py", ITEM_RELAY),
        ("pkg/item_user.py", ITEM_USER),
        ("pkg/lookup.py", LOOKUP),
        ("pkg/tagger.py", TAGGER),
        ("pkg/pair.py", PAIR),
        ("pkg/pair_user.py", PAIR_USER),
        ("pkg/pair_picked.py", PAIR_PICKED),
        ("pkg/ends.py", ENDS_LONGER),
        ("pkg/ends_user.py", ENDS_USER),
        ("pkg/ends_sliced.py", ENDS_SLICED),
        ("pkg/fields.py", FIELDS),
        ("pkg/fields_user.py", FIELDS_USER),
        ("pkg/memo_store.py", MEMO_STORE),
        ("pkg/memo_user.py", MEMO_USER),
        ("pkg/glyphs.py", GLYPHS),
        ("pkg/glyph_user.py", GLYPH_USER),
        ("pkg/copied_node.py", COPIED_NODE),
        ("pkg/copy_user.py", COPY_USER),
        ("pkg/copy_helper.py", COPY_HELPER),
        ("pkg/copy_handed.py", COPY_HANDED),
        ("pkg/nodes.py", NODES),
        ("pkg/announce.py", ANNOUNCE),
        ("pkg/dials.py", DIALS),
        ("pkg/dial_ops.py", DIAL_OPS),
        ("pkg/dial_user.py", DIAL_USER),
        ("pkg/grow.py", GROW),
        ("pkg/graft.py", GRAFT),
        ("pkg/relay.py", RELAY),
        ("pkg/planter.py", PLANTER),
        ("pkg/kid_gen.py", KID_GEN),
        ("pkg/kid_user.py", KID_USER),
        ("pkg/kid_count.py", KID_COUNT),
        ("pkg/kid_stock.py", KID_STOCK),
        ("pkg/shelf.py", SHELF),
        ("pkg/rack.py", RACK),
        ("pkg/rack_ops.py", RACK_OPS),
        ("pkg/rack_view.py", RACK_VIEW),
        ("pkg/named.py", NAMED),
        ("pkg/locale_mixin.py", LOCALE_MIXIN),
        ("pkg/locale_views.py", LOCALE_VIEWS),
        ("pkg/locale_sibling.py", LOCALE_SIBLING),
        ("pkg/locale_task.py", LOCALE_TASK_PLAIN),
        ("pkg/install_mixin.py", INSTALL_MIXIN),
        ("pkg/install_views.py", INSTALL_VIEWS),
        ("pkg/install_task.py", INSTALL_TASK_PLAIN),
        ("pkg/search_base.py", SEARCH_BASE),
        ("pkg/search_mixin.py", SEARCH_MIXIN_PLAIN),
        ("pkg/search_views.py", SEARCH_VIEWS),
        ("pkg/search_reader.py", SEARCH_READER),
        ("pkg/feature_views.py", FEATURE_VIEWS),
        ("pkg/feature_mixin.py", FEATURE_MIXIN),
        ("pkg/feature_classes.py", FEATURE_CLASSES),
        ("pkg/labeled.py", LABELED),
        ("pkg/sheet.py", SHEET),
        ("pkg/grid.py", GRID),
        ("pkg/stamp.py", STAMP),
        ("pkg/stamp_middle.py", STAMP_MIDDLE),
        ("pkg/stamped.py", STAMPED),
        ("pkg/extras.py", EXTRAS),
        ("pkg/extras_pass.py", EXTRAS_PASS),
        ("pkg/slot.py", SLOT),
        ("pkg/slot_pass.py", SLOT_PASS),
        ("pkg/conn_mixin.py", CONN_MIXIN),
        ("pkg/conn_client.py", CONN_CLIENT),
        ("pkg/conn_pooled.py", CONN_POOLED),
        ("pkg/blob_mixin.py", BLOB_MIXIN),
        ("pkg/blob_side.py", BLOB_SIDE),
        ("pkg/blob_loader.py", BLOB_LOADER),
        ("pkg/fill.py", FILL),
        ("pkg/fill_main.py", FILL_MAIN),
        ("pkg/views.py", VIEWS),
        ("pkg/view_handed.py", VIEW_HANDED),
        ("pkg/tagged.py", TAGGED),
        ("pkg/drive_a.py", DRIVE_A),
        ("pkg/drive_b.py", DRIVE_B),
        ("pkg/slow_leaf.py", SLOW_LEAF),
        ("pkg/worker.py", WORKER),
        ("pkg/worker_driver.py", WORKER_DRIVER),
        ("pkg/walk_a.py", WALK_A),
        ("pkg/walk_b.py", WALK_B),
        ("pkg/gate_net.py", GATE_NET),
        ("pkg/gate.py", GATE),
        ("pkg/mixin_commands.py", MIXIN_COMMANDS),
        ("pkg/sync_client.py", SYNC_CLIENT),
        ("pkg/async_client.py", ASYNC_CLIENT),
        ("pkg/async_user.py", ASYNC_USER),
        ("pkg/key_consts.py", KEY_CONSTS),
        ("pkg/key_writer.py", KEY_WRITER),
        ("pkg/alias_src.py", ALIAS_SRC),
        ("pkg/restoring.py", RESTORING),
        ("pkg/alias_use.py", ALIAS_USE),
        ("pkg/getter_src.py", GETTER_SRC),
        ("pkg/getter_use.py", GETTER_USE),
        ("pkg/proto.py", PROTO),
        ("pkg/proto_use.py", PROTO_USE),
        ("pkg/listing_base.py", LISTING_BASE),
        ("pkg/listing_cls.py", LISTING_CLS),
        ("pkg/listing_use.py", LISTING_USE),
        ("pkg/natives/__init__.py", ""),
        ("pkg/natives_use.py", NATIVES_USE),
        ("pkg/key_class.py", KEY_CLASS),
        ("pkg/key_class_reader.py", KEY_CLASS_READER),
        ("pkg/field_deco.py", FIELD_DECO),
        ("pkg/field_keys.py", FIELD_KEYS),
        ("pkg/field_reader.py", FIELD_READER),
        ("pkg/seal.py", SEAL),
        ("pkg/seal_peek.py", SEAL_PEEK),
        ("pkg/sealer.py", SEALER),
        ("pkg/reseal_helper.py", RESEAL_HELPER),
        ("pkg/reseal_use.py", RESEAL_USE),
        ("pkg/journal.py", JOURNAL),
        ("pkg/headline.py", HEADLINE),
        ("pkg/safe_journal.py", SAFE_JOURNAL),
        ("pkg/marks.py", MARKS),
        ("pkg/marked_spec.py", MARKED_SPEC),
        ("pkg/mark_tests.py", MARK_TESTS),
        ("pkg/mark_copies.py", MARK_COPIES),
        ("pkg/lost_settings.py", LOST_SETTINGS),
        ("pkg/lost_use.py", LOST_USE),
        ("pkg/lost_make.py", LOST_MAKE),
        ("pkg/lost_middle.py", LOST_MIDDLE),
        ("pkg/lost_item.py", LOST_ITEM),
        ("pkg/lost_loop_collect.py", LOST_LOOP_COLLECT),
        ("pkg/lost_loop_rebuild.py", LOST_LOOP_REBUILD),
        ("pkg/fresh_ops.py", FRESH_OPS),
        ("pkg/fresh_build.py", FRESH_BUILD),
        ("pkg/guarded_keeps.py", GUARDED_KEEPS),
        ("pkg/guarded_build.py", GUARDED_BUILD),
        ("pkg/copy_ops.py", COPY_OPS),
        ("pkg/copy_pass.py", COPY_PASS),
        ("pkg/mark_pass.py", MARK_PASS),
        ("pkg/link_ops.py", LINK_OPS),
        ("pkg/link_pass.py", LINK_PASS),
        ("pkg/link_neg_pass.py", LINK_NEG_PASS),
        ("pkg/link_model.py", LINK_MODEL),
        ("pkg/link_model_pass.py", LINK_MODEL_PASS),
        ("pkg/owned_base.py", OWNED_BASE),
        ("pkg/owned_model.py", OWNED_MODEL),
        ("pkg/owned_pass.py", OWNED_PASS),
        ("pkg/owned_flag_pass.py", OWNED_FLAG_PASS),
        ("pkg/strict_ops.py", STRICT_OPS),
        ("pkg/strict_use.py", STRICT_USE),
        ("pkg/q_telemetry.py", Q_TELEMETRY),
        ("pkg/q_owner.py", Q_OWNER),
        ("pkg/q_publish.py", Q_PUBLISH),
        ("pkg/q_drain.py", Q_DRAIN),
        ("pkg/q_run.py", Q_RUN),
        ("pkg/q_runner.py", Q_RUNNER),
        ("pkg/q_small.py", Q_SMALL),
        ("pkg/q_halt.py", Q_HALT),
        ("pkg/q_events.py", Q_EVENTS),
        ("pkg/q_mirror.py", Q_MIRROR),
        ("pkg/q_local.py", Q_LOCAL),
        ("pkg/subscriptions.py", SUBSCRIPTIONS),
        ("pkg/sub_drop.py", SUB_DROP),
        ("pkg/sub_ops.py", SUB_OPS),
        ("pkg/tally.py", TALLY),
        ("pkg/tally_use.py", TALLY_USE),
        ("pkg/exact_base.py", EXACT_BASE),
        ("pkg/exact_sub.py", EXACT_SUB),
        ("pkg/exact_use.py", EXACT_USE),
        ("pkg/rows_db.py", ROWS_DB),
        ("pkg/rows_use.py", ROWS_USE),
        ("pkg/passed_defs.py", PASSED_DEFS),
        ("pkg/passed_use.py", PASSED_USE),
        ("pkg/factory_db.py", FACTORY_DB),
        ("pkg/factory_use.py", FACTORY_USE),
        ("pkg/made_models.py", MADE_MODELS),
        ("pkg/made_factory.py", MADE_FACTORY),
        ("pkg/made_use.py", MADE_USE),
        ("pkg/held_defs.py", HELD_DEFS),
        ("pkg/held_factory.py", HELD_FACTORY),
        ("pkg/held_field.py", HELD_FIELD),
        ("pkg/joined_defs.py", JOINED_DEFS),
        ("pkg/joined_use.py", JOINED_USE),
        ("pkg/joined_make.py", JOINED_MAKE_QUIET),
        ("pkg/generated_model.py", GENERATED_MODEL),
        ("pkg/generated_defs.py", GENERATED_DEFS),
        ("pkg/generated_loose_use.py", GENERATED_LOOSE_USE),
        ("pkg/generated_modeled_use.py", GENERATED_MODELED_USE),
        ("pkg/generated_make.py", GENERATED_MAKE_QUIET),
        ("pkg/meta_model.py", META_MODEL),
        ("pkg/meta_defs.py", META_DEFS),
        ("pkg/meta_use.py", META_USE),
        ("pkg/spec_model.py", SPEC_MODEL),
        ("pkg/spec_defs.py", SPEC_DEFS),
        ("pkg/spec_use.py", SPEC_USE),
        ("pkg/joined_sub.py", JOINED_SUB_NONE),
        ("pkg/held_partial.py", HELD_PARTIAL),
        ("pkg/held_frozen_defs.py", HELD_FROZEN_DEFS),
        ("pkg/held_frozen.py", HELD_FROZEN),
        ("pkg/held_table.py", HELD_TABLE),
        ("pkg/held_consts.py", HELD_CONSTS),
        ("pkg/held_const_use.py", HELD_CONST_USE),
        ("pkg/held_pair_use.py", HELD_PAIR_USE),
        ("pkg/st_client.py", ST_CLIENT),
        ("pkg/st_use.py", ST_USE),
        ("pkg/st_rebind.py", ST_REBIND),
        ("pkg/st_holder.py", ST_HOLDER),
        ("pkg/st_child.py", ST_CHILD),
        ("pkg/st_mixin.py", ST_MIXIN),
        ("pkg/st_active.py", ST_ACTIVE),
        ("pkg/st_active_stores.py", ST_ACTIVE_STORES),
        ("pkg/st_attr_active.py", ST_ATTR_ACTIVE),
        ("pkg/st_attr_stores.py", ST_ATTR_STORES),
        ("pkg/st_copy_owner.py", ST_COPY_OWNER),
        ("pkg/st_copy_stores.py", ST_COPY_STORES),
        ("pkg/st_copy_sub.py", ST_COPY_SUB),
        ("pkg/st_keeper.py", ST_KEEPER),
        ("pkg/st_star.py", ST_STAR),
        ("pkg/st_exporting.py", ST_EXPORTING),
        ("pkg/st_lite.py", ST_LITE),
        ("pkg/st_lite_use.py", ST_LITE_USE),
        ("pkg/st_conn.py", ST_CONN),
        ("pkg/st_conn_use.py", ST_CONN_USE),
        ("pkg/lc_settings.py", LC_SETTINGS),
        ("pkg/lc_use.py", LC_USE),
        ("pkg/ml_base.py", ML_BASE),
        ("pkg/ml_use.py", ML_USE),
        ("pkg/lc_rebind.py", LC_REBIND),
        ("pkg/eq_engines.py", EQ_ENGINES),
        ("pkg/eq_use.py", EQ_USE),
        ("pkg/wit_repo.py", WIT_REPO),
        ("pkg/wit_local.py", WIT_LOCAL),
        ("pkg/wit_fetch.py", WIT_FETCH),
        ("pkg/wit_mid.py", WIT_MID),
        ("pkg/wit_serve.py", WIT_SERVE),
        ("pkg/wsel_kinds.py", WSEL_KINDS),
        ("pkg/wsel_render.py", WSEL_RENDER),
        ("pkg/wsel_retry.py", WSEL_RETRY),
        ("pkg/wsel_serve.py", WSEL_SERVE),
    ]
    .into_iter()
    .map(|(rel, text)| (rel, text.to_owned()))
    .collect()
}

// -------------------------------------------------------------------------------------- steps

/// What an editor does to the project.
enum Action {
    /// Edit an open document and save it: `didChange`, write the file, `didSave` with the text.
    Save(&'static str, String),
    /// An unsaved edit of an open document (`didChange` only); a later `Save` writes the disk.
    Change(&'static str, String),
    /// A new file: written, announced with `workspace/didChangeWatchedFiles`, then opened.
    Create(&'static str, String),
    /// Close the document, delete the file, and announce the deletion.
    Delete(&'static str),
    /// Replace the configuration (`pyproject.toml`) and announce the change.
    Configure(String),
    /// Close the document without saving it: its unsaved text is discarded.
    Close(&'static str),
    /// Write a file that is not open (created or changed outside the editor) and announce it.
    Write(&'static str, String),
}

struct Step {
    name: &'static str,
    actions: Vec<Action>,
    /// `(file, code)` the CLI reports after the step.
    present: &'static [(&'static str, &'static str)],
    /// `(file, code)` the CLI does not report after the step.
    absent: &'static [(&'static str, &'static str)],
    /// `(file, [(line, code)])`: every diagnostic the CLI reports in the file after the step, by
    /// its 1-based line and its code with the tier.
    reported: Option<(&'static str, Reported)>,
    /// A part of the error the CLI fails with after the step (exit code 2, no report).
    fails: Option<&'static str>,
    /// Early Cutoff: no other file is re-analyzed or re-published.
    cutoff: bool,
    /// No other file is re-analyzed or re-published, though the edited file's summary changes:
    /// no other file's results read what changed.
    contained: bool,
    /// The edit changes a fact callers read, though no diagnostic shows it: the server
    /// re-analyzes a caller's file (the opposite of `cutoff`).
    propagates: bool,
    /// Files the edit does not touch whose reports read what it changes, though no diagnostic
    /// shows it yet: the server checks each again and publishes it.
    checks_again: &'static [&'static str],
    /// `(file, premises)`: every premise `heki dump-open-premises` leaves open for the reports in
    /// the file after the step, as `premise: cause`. The server shows no open premise, but the
    /// tier it gives a report follows them once the rule is certified.
    leaves_open: Option<(&'static str, &'static [&'static str])>,
    /// The edit only moves where the facts of the edited file are in its text: the server moves
    /// the reports of the rules over the whole index with them and judges those rules again in
    /// no round (`shared_judgments` stays).
    relocates: bool,
    /// `(function, parameters)`: the container parameters `heki inspect` says the function
    /// only reads after the step.
    only_reads: Option<(&'static str, &'static [&'static str])>,
    /// `(function, parameter, kinds)`: the kinds of read `heki inspect` says reach the
    /// parameter's object after the step.
    reads: Option<(&'static str, &'static str, &'static [&'static str])>,
    /// `(function, [(type, records)])`: the registration contexts `heki inspect` gives the
    /// function after the step, with the slots of each change record under it.
    registered: Option<(&'static str, Registered)>,
    /// `(function, classes)`: the exception classes `heki inspect` says the function may raise
    /// after the step.
    raises: Option<(&'static str, &'static [&'static str])>,
    /// `(function, sides)`: the effects `heki inspect` lists around the function's raises after
    /// the step, each as `class before: names` or `class after: names` (sides with none left out).
    around: Option<(&'static str, &'static [&'static str])>,
    /// `(function, slots)`: the slots `heki inspect` lists on the method after the step, each as
    /// `attr part: class, class` (classes sorted).
    slots: Option<(&'static str, &'static [&'static str])>,
}

type Registered = &'static [(&'static str, &'static [&'static str])];

type Reported = &'static [(u64, &'static str)];

impl Step {
    fn new(name: &'static str, actions: Vec<Action>) -> Self {
        Self {
            name,
            actions,
            present: &[],
            absent: &[],
            reported: None,
            fails: None,
            cutoff: false,
            contained: false,
            propagates: false,
            checks_again: &[],
            leaves_open: None,
            relocates: false,
            only_reads: None,
            reads: None,
            registered: None,
            raises: None,
            around: None,
            slots: None,
        }
    }
    fn raises(mut self, function: &'static str, classes: &'static [&'static str]) -> Self {
        self.raises = Some((function, classes));
        self
    }

    fn around(mut self, function: &'static str, sides: &'static [&'static str]) -> Self {
        self.around = Some((function, sides));
        self
    }

    fn slots(mut self, function: &'static str, slots: &'static [&'static str]) -> Self {
        self.slots = Some((function, slots));
        self
    }

    fn registered(mut self, function: &'static str, contexts: Registered) -> Self {
        self.registered = Some((function, contexts));
        self
    }

    fn present(mut self, codes: &'static [(&'static str, &'static str)]) -> Self {
        self.present = codes;
        self
    }

    fn absent(mut self, codes: &'static [(&'static str, &'static str)]) -> Self {
        self.absent = codes;
        self
    }

    fn reported(mut self, file: &'static str, at: Reported) -> Self {
        self.reported = Some((file, at));
        self
    }

    fn fails(mut self, error: &'static str) -> Self {
        self.fails = Some(error);
        self
    }

    fn cutoff(mut self) -> Self {
        self.cutoff = true;
        self
    }
    fn relocates(mut self) -> Self {
        self.relocates = true;
        self
    }

    fn contained(mut self) -> Self {
        self.contained = true;
        self
    }

    fn propagates(mut self) -> Self {
        self.propagates = true;
        self
    }

    fn checks_again(mut self, files: &'static [&'static str]) -> Self {
        self.checks_again = files;
        self
    }

    fn leaves_open(mut self, file: &'static str, premises: &'static [&'static str]) -> Self {
        self.leaves_open = Some((file, premises));
        self
    }

    fn only_reads(mut self, function: &'static str, params: &'static [&'static str]) -> Self {
        self.only_reads = Some((function, params));
        self
    }

    fn reads(
        mut self,
        function: &'static str,
        param: &'static str,
        kinds: &'static [&'static str],
    ) -> Self {
        self.reads = Some((function, param, kinds));
        self
    }
}

/// The tier of `MUT101` and of the `MUT111` reader behind it follows the facts other files give
/// the writer and the getter: a helper of a base class the getter reads through
/// (`KeptFacts::must_read_self_attrs`), a method of that class called after the write that
/// starts invalidating, a function of another file called after the write that starts removing
/// the kept value (`KeptFacts::removes_kept`), a subclass that defines the name as a plain
/// property (the cached property is no longer the first definition along its MRO), a function
/// of another file called after the write that stores the property's name on its argument (a
/// subclass in a test module counts for neither: production code builds none), or a
/// name that a property defined later in another file comes to have (the stores a summary keeps
/// are those of names of property getters: `KeyKind::PropertyName`), and a function anywhere
/// in the project that removes the value of a lazy setup's cached property by name
/// (`FileSummary::kept_removals`).
fn steps_kept_values() -> Vec<Step> {
    const BOTH: &[(&str, &str)] = &[
        ("pkg/kept_holder.py", "MUT101"),
        ("pkg/kept_reader.py", "MUT111"),
    ];
    vec![
        Step::new(
            "the base-class helper the getter calls reads the attribute on one branch only",
            vec![save("pkg/kept_base.py", KEPT_BASE_ONE_BRANCH)],
        )
        .present(BOTH),
        Step::new(
            "the base-class method called after the write starts invalidating the property",
            vec![save("pkg/kept_base.py", KEPT_BASE_INVALIDATING)],
        )
        .absent(BOTH),
        Step::new(
            "the base class is as before; a function of another file called after the write \
             starts removing the kept value",
            vec![
                save("pkg/kept_base.py", KEPT_BASE),
                save("pkg/kept_drop.py", KEPT_DROP_DELETING),
            ],
        )
        .present(BOTH),
        Step::new(
            "the function stores the property's name on its argument instead",
            vec![save("pkg/kept_drop.py", KEPT_DROP_STORING)],
        )
        .present(BOTH),
        Step::new(
            "the function stores a name no property has",
            vec![save("pkg/kept_drop.py", KEPT_DROP_STORING_SIZE)],
        )
        .present(BOTH),
        Step::new(
            "the holder's file adds a cached property of that name, reading the written \
             attribute: the store in the unchanged file replaces its value",
            vec![save("pkg/kept_holder.py", KEPT_HOLDER_SIZE)],
        )
        .present(BOTH),
        Step::new(
            "the holder is as before",
            vec![save("pkg/kept_holder.py", KEPT_HOLDER)],
        )
        .present(BOTH),
        Step::new(
            "the function stops; a subclass in another file defines the name as a plain property",
            vec![
                save("pkg/kept_drop.py", KEPT_DROP),
                save("pkg/kept_sub.py", KEPT_SUB_PLAIN),
            ],
        )
        .present(BOTH),
        Step::new(
            "the subclass is as before",
            vec![save("pkg/kept_sub.py", KEPT_SUB)],
        )
        .present(BOTH),
        Step::new(
            "a test module's subclass defines the name as a plain property: production code \
             builds no test class, so the holder's report keeps its tier",
            vec![Action::Create(
                "tests/kept_fakes.py",
                KEPT_FAKES_PLAIN.to_owned(),
            )],
        )
        .present(BOTH),
        Step::new(
            "the test module's subclass caches another property that reads the written \
             attribute instead: the production writer is not reported for it",
            vec![save("tests/kept_fakes.py", KEPT_FAKES_SIZE)],
        )
        .present(BOTH),
        Step::new(
            "the test module's subclass defines neither",
            vec![save("tests/kept_fakes.py", KEPT_FAKES)],
        )
        .present(BOTH),
        Step::new(
            "the test module goes away",
            vec![Action::Delete("tests/kept_fakes.py")],
        )
        .present(BOTH),
        Step::new(
            "a function of another file that nothing calls starts removing the value of a lazy \
             setup's cached property: its write is no setup step any more",
            vec![save("pkg/kept_forget.py", KEPT_FORGET_DELETING)],
        )
        .present(&[("pkg/kept_lazy.py", "MUT101")]),
        Step::new(
            "the function stops removing it",
            vec![save("pkg/kept_forget.py", KEPT_FORGET)],
        )
        .present(&[("pkg/kept_lazy.py", "MUT101")]),
    ]
}

/// Exact effect reports follow every implementation of a call across modules (the targets of
/// `CallSite::complete` read the subclasses of another file) and the must-facts of the callees
/// (`EffectSummary::must_exec`, compared by Early Cutoff), and every binding of the name called
/// that may be its last in the module or class body of another file, a star import after the
/// definition included, which binds what the module it imports defines
/// (`ProjectDecls::name_holds`), also for the class of an instance made through the name and
/// for a class object joined with a read of the class's name (`TypeCtx::join`).
fn steps_exact_effects() -> Vec<Step> {
    vec![
        Step::new(
            "a subclass in another file overrides the method without blocking",
            vec![save("pkg/exact_sub.py", EXACT_SUB_OVERRIDING)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "the override blocks too",
            vec![save("pkg/exact_sub.py", EXACT_SUB_BLOCKING)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the base method blocks only on some paths",
            vec![save("pkg/exact_base.py", EXACT_BASE_CONDITIONAL)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "the base method blocks on every path again, and the override stops overriding",
            vec![
                save("pkg/exact_base.py", EXACT_BASE),
                save("pkg/exact_sub.py", EXACT_SUB),
            ],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        // `ModuleDecls::rebound_globals` of another module: a name bound again leaves the call's
        // targets incomplete (`ProjectDecls::lookup_rebound`). Bound again on every path of the
        // base's class body, the name holds the other function (`NamedAttr::body`).
        Step::new(
            "the third module binds the base's method to another function",
            vec![save("pkg/exact_sub.py", EXACT_SUB_REBINDING)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "it stops binding the method",
            vec![save("pkg/exact_sub.py", EXACT_SUB)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the base's class body binds the method to another function",
            vec![save("pkg/exact_base.py", EXACT_BASE_REBOUND)],
        )
        .absent(&[
            ("pkg/exact_use.py", "EFF101"),
            ("pkg/exact_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the base binds it once again",
            vec![save("pkg/exact_base.py", EXACT_BASE)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the base's class body binds the method to another function on some paths",
            vec![save("pkg/exact_base.py", EXACT_BASE_QUIET_ON_A_PATH)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "the base defines the method once again, and a module calls a blocking function",
            vec![
                save("pkg/exact_base.py", EXACT_BASE),
                Action::Create("pkg/exact_fetch.py", EXACT_FETCH.to_owned()),
                Action::Create("pkg/exact_fetch_use.py", EXACT_FETCH_USE.to_owned()),
            ],
        )
        .present(&[
            ("pkg/exact_use.py", "EFF101"),
            ("pkg/exact_fetch_use.py", "EFF101"),
        ]),
        Step::new(
            "the function's module binds its name to another function on some paths",
            vec![save("pkg/exact_fetch.py", EXACT_FETCH_ON_A_PATH)],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101")]),
        Step::new(
            "the module binds the name to the other function on every path",
            vec![save("pkg/exact_fetch.py", EXACT_FETCH_REBOUND)],
        )
        .absent(&[
            ("pkg/exact_fetch_use.py", "EFF101"),
            ("pkg/exact_fetch_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the function's module star-imports a module binding no such name after the function",
            vec![
                save(
                    "pkg/exact_fetch.py",
                    &format!("{EXACT_FETCH}\n\nfrom pkg.exact_star import *\n"),
                ),
                Action::Create("pkg/exact_star.py", EXACT_STAR.to_owned()),
            ],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the star-imported module starts defining the function's name",
            vec![save("pkg/exact_star.py", EXACT_STAR_REBINDING)],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101")]),
        Step::new(
            "the star-imported module stops defining it",
            vec![save("pkg/exact_star.py", EXACT_STAR)],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")]),
        // A patch call binds the name again as an assignment does (`ModuleDecls::rebound_globals`
        // through `attr_calls`), for the code of test modules alone when a test module patches
        // it (`ModuleDecls::test_module`): the production call keeps its report until a
        // production module patches the name.
        Step::new(
            "a test patches the function's name",
            vec![Action::Create(
                "tests/test_exact_fetch.py",
                EXACT_FETCH_PATCHED.to_owned(),
            )],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "a production module patches it too",
            vec![Action::Create(
                "pkg/exact_fetch_patch.py",
                EXACT_FETCH_PATCHED.to_owned(),
            )],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101")]),
        Step::new(
            "the production module stops patching it",
            vec![save("pkg/exact_fetch_patch.py", EXACT_FETCH_UNPATCHED)],
        )
        .present(&[("pkg/exact_fetch_use.py", "EFF101")])
        .absent(&[("pkg/exact_fetch_use.py", "EFF101 [heuristic]")]),
        // A test's call of the name another test module patches depends on that module's patches
        // (`ProjectDecls::rebound_in_tests`, compared as `KeyKind::GrownGlobal`): the caller is
        // checked again when the patch comes and goes, while the production call keeps its report.
        Step::new(
            "a test calls the function no test patches",
            vec![
                Action::Configure(CONFIG.replacen(
                    "[tool.heki.lint]\n",
                    "[tool.heki.lint]\nrelax-async-in-tests = false\n",
                    1,
                )),
                save("tests/test_exact_fetch.py", EXACT_FETCH_UNPATCHED),
                Action::Create(
                    "tests/test_exact_fetch_use.py",
                    EXACT_FETCH_TEST_USE.to_owned(),
                ),
            ],
        )
        .present(&[("tests/test_exact_fetch_use.py", "EFF101")])
        .absent(&[("tests/test_exact_fetch_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "another test patches the function the test calls",
            vec![save("tests/test_exact_fetch.py", EXACT_FETCH_PATCHED)],
        )
        .present(&[
            ("tests/test_exact_fetch_use.py", "EFF101 [heuristic]"),
            ("pkg/exact_fetch_use.py", "EFF101"),
        ])
        .absent(&[("tests/test_exact_fetch_use.py", "EFF101")]),
        Step::new(
            "the other test stops patching it",
            vec![save("tests/test_exact_fetch.py", EXACT_FETCH_UNPATCHED)],
        )
        .present(&[("tests/test_exact_fetch_use.py", "EFF101")])
        .absent(&[("tests/test_exact_fetch_use.py", "EFF101 [heuristic]")]),
        // A test module's change in place of another module's table counts for test code alone
        // (`Elsewhere::globals_in_tests`, compared as `KeyKind::GrownGlobal`).
        Step::new(
            "a test calls through a table no test changes",
            vec![
                Action::Create("pkg/exact_table.py", EXACT_TABLE.to_owned()),
                Action::Create(
                    "tests/test_exact_table_use.py",
                    EXACT_TABLE_TEST_USE.to_owned(),
                ),
                Action::Create("tests/test_exact_table.py", EXACT_TABLE_KEPT.to_owned()),
            ],
        )
        .present(&[("tests/test_exact_table_use.py", "EFF101")]),
        Step::new(
            "another test changes the table in place",
            vec![save("tests/test_exact_table.py", EXACT_TABLE_CHANGED)],
        )
        .absent(&[("tests/test_exact_table_use.py", "EFF101")]),
        Step::new(
            "the other test stops changing it",
            vec![save("tests/test_exact_table.py", EXACT_TABLE_KEPT)],
        )
        .present(&[("tests/test_exact_table_use.py", "EFF101")]),
        // What a function returns by a global a test patches is unknown for test code alone
        // (`FunctionDecl::inferred_return` asks for the reader).
        Step::new(
            "a test calls what a function returns, which no test patches",
            vec![
                Action::Create("pkg/exact_returned.py", EXACT_RETURNED.to_owned()),
                Action::Create(
                    "tests/test_exact_returned_use.py",
                    EXACT_RETURNED_TEST_USE.to_owned(),
                ),
                Action::Create(
                    "tests/test_exact_returned.py",
                    EXACT_RETURNED_KEPT.to_owned(),
                ),
            ],
        )
        .present(&[
            ("pkg/exact_returned.py", "EFF101"),
            ("tests/test_exact_returned_use.py", "EFF101"),
        ]),
        Step::new(
            "another test patches the class it returns",
            vec![save("tests/test_exact_returned.py", EXACT_RETURNED_PATCHED)],
        )
        .present(&[("pkg/exact_returned.py", "EFF101")])
        .absent(&[("tests/test_exact_returned_use.py", "EFF101")]),
        Step::new(
            "the other test stops patching it",
            vec![save("tests/test_exact_returned.py", EXACT_RETURNED_KEPT)],
        )
        .present(&[("tests/test_exact_returned_use.py", "EFF101")]),
        // A test's store through what a call returns binds the global again for test code
        // alone (`ProjectDecls::global_rebound_by_store`).
        Step::new(
            "a test calls a function, which another test reads through a call",
            vec![
                Action::Create("pkg/exact_stored.py", EXACT_STORED.to_owned()),
                Action::Create(
                    "tests/test_exact_stored_use.py",
                    EXACT_STORED_TEST_USE.to_owned(),
                ),
                Action::Create("tests/test_exact_stored.py", EXACT_STORED_KEPT.to_owned()),
            ],
        )
        .present(&[
            ("pkg/exact_stored.py", "EFF101"),
            ("tests/test_exact_stored_use.py", "EFF101"),
        ]),
        Step::new(
            "the other test stores into the function through what the call returns",
            vec![save("tests/test_exact_stored.py", EXACT_STORED_STORE)],
        )
        .present(&[("pkg/exact_stored.py", "EFF101")])
        .absent(&[("tests/test_exact_stored_use.py", "EFF101")]),
        Step::new(
            "the other test stops storing into it",
            vec![save("tests/test_exact_stored.py", EXACT_STORED_KEPT)],
        )
        .present(&[("tests/test_exact_stored_use.py", "EFF101")]),
        Step::new(
            "two modules call a method of the instance a global holds",
            vec![
                Action::Create("pkg/exact_inst.py", EXACT_INST.to_owned()),
                Action::Create("pkg/exact_inst_use.py", EXACT_INST_USE.to_owned()),
                Action::Create("pkg/exact_inst_patch.py", EXACT_INST_KEPT.to_owned()),
                Action::Create("pkg/exact_inst_tag.py", EXACT_INST_TAG.to_owned()),
            ],
        )
        .present(&[
            ("pkg/exact_inst.py", "EFF101"),
            ("pkg/exact_inst_use.py", "EFF101"),
        ]),
        Step::new(
            "a third module binds the method on that instance",
            vec![save("pkg/exact_inst_patch.py", EXACT_INST_STORE)],
        )
        .absent(&[
            ("pkg/exact_inst.py", "EFF101"),
            ("pkg/exact_inst_use.py", "EFF101"),
        ]),
        Step::new(
            "the global stops holding an instance of the class",
            vec![save("pkg/exact_inst.py", EXACT_INST_NONE)],
        )
        .present(&[("pkg/exact_inst_use.py", "EFF101")]),
        Step::new(
            "the global holds one again, and the third module stops binding the method",
            vec![
                save("pkg/exact_inst.py", EXACT_INST),
                save("pkg/exact_inst_patch.py", EXACT_INST_KEPT),
            ],
        )
        .present(&[
            ("pkg/exact_inst.py", "EFF101"),
            ("pkg/exact_inst_use.py", "EFF101"),
        ]),
        Step::new(
            "the test's call is removed",
            vec![
                Action::Delete("pkg/exact_inst_tag.py"),
                Action::Delete("pkg/exact_inst_patch.py"),
                Action::Delete("pkg/exact_inst_use.py"),
                Action::Delete("pkg/exact_inst.py"),
                Action::Delete("tests/test_exact_fetch_use.py"),
                Action::Delete("tests/test_exact_table_use.py"),
                Action::Delete("tests/test_exact_table.py"),
                Action::Delete("pkg/exact_table.py"),
                Action::Delete("tests/test_exact_returned_use.py"),
                Action::Delete("tests/test_exact_returned.py"),
                Action::Delete("pkg/exact_returned.py"),
                Action::Delete("tests/test_exact_stored_use.py"),
                Action::Delete("tests/test_exact_stored.py"),
                Action::Delete("pkg/exact_stored.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
        Step::new(
            "a class's module star-imports a module the project does not have after the class",
            vec![
                Action::Create("pkg/exact_client.py", EXACT_CLIENT.to_owned()),
                Action::Create("pkg/exact_client_use.py", EXACT_CLIENT_USE.to_owned()),
            ],
        )
        .absent(&[
            ("pkg/exact_client_use.py", "EFF101"),
            ("pkg/exact_client_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the star-imported module is added, binding no such name",
            vec![Action::Create("pkg/exact_rebind.py", EXACT_STAR.to_owned())],
        )
        .present(&[("pkg/exact_client_use.py", "EFF101")])
        .absent(&[("pkg/exact_client_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "it starts defining the class's name",
            vec![save("pkg/exact_rebind.py", EXACT_REBIND_CLIENT)],
        )
        .present(&[("pkg/exact_client_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_client_use.py", "EFF101")]),
        Step::new(
            "the star-imported module is removed",
            vec![Action::Delete("pkg/exact_rebind.py")],
        )
        .absent(&[
            ("pkg/exact_client_use.py", "EFF101"),
            ("pkg/exact_client_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "a module binds a class under `global` in a function it runs on every path",
            vec![
                Action::Create("pkg/exact_made.py", EXACT_MADE.to_owned()),
                Action::Create("pkg/exact_made_use.py", EXACT_MADE_USE.to_owned()),
            ],
        )
        .present(&[("pkg/exact_made_use.py", "EFF101")]),
        Step::new(
            "it runs the function on a branch only",
            vec![save("pkg/exact_made.py", EXACT_MADE_ON_A_BRANCH)],
        )
        .present(&[("pkg/exact_made_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_made_use.py", "EFF101")]),
        Step::new(
            "the class stays local to the function",
            vec![save("pkg/exact_made.py", EXACT_MADE_LOCAL)],
        )
        .absent(&[
            ("pkg/exact_made_use.py", "EFF101"),
            ("pkg/exact_made_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the function binds it under `global` again",
            vec![save("pkg/exact_made.py", EXACT_MADE)],
        )
        .present(&[("pkg/exact_made_use.py", "EFF101")])
        .absent(&[("pkg/exact_made_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the base's method is decorated with `typing.final`",
            vec![save("pkg/exact_base.py", EXACT_BASE_FINAL)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "a decorator heki does not know is added below it",
            vec![save("pkg/exact_base.py", EXACT_BASE_TRACED)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "only `typing.final` is left",
            vec![save("pkg/exact_base.py", EXACT_BASE_FINAL)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "`final` is imported from another library",
            vec![save("pkg/exact_base.py", EXACT_BASE_OTHER_FINAL)],
        )
        .present(&[("pkg/exact_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "`final` is imported from `typing` again",
            vec![save("pkg/exact_base.py", EXACT_BASE_FINAL)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "a class object joined with a read of the class's name is called",
            vec![
                Action::Create("pkg/exact_joined.py", EXACT_JOINED.to_owned()),
                Action::Create("pkg/exact_joined_use.py", EXACT_JOINED_USE.to_owned()),
                Action::Create("pkg/exact_joined_patch.py", EXACT_JOINED_PATCH.to_owned()),
            ],
        )
        .present(&[("pkg/exact_joined_use.py", "EFF101")]),
        Step::new(
            "another module binds the class's name again",
            vec![save("pkg/exact_joined_patch.py", EXACT_JOINED_PATCH_STORES)],
        )
        .absent(&[
            ("pkg/exact_joined_use.py", "EFF101"),
            ("pkg/exact_joined_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "it stops binding the name",
            vec![save("pkg/exact_joined_patch.py", EXACT_JOINED_PATCH)],
        )
        .present(&[("pkg/exact_joined_use.py", "EFF101")]),
    ]
}

/// A call of a factory in another file gives what every return of the factory gives
/// (`ReturnFact::ty`): a connection on the file a module constant names, one in memory, or, on a
/// path heki cannot decide, a connection in an unknown state; for a factory without a return
/// annotation, an instance of the class of a third module that every return constructs, while
/// every return constructs that one and it is a class; for a method returning an attribute of
/// `self`, the class the class's own methods bind it to, while no other file stores into it; and
/// a call of what a factory or an attribute annotated `Callable[..., Waiter]` holds, while that
/// annotation names one class.
fn steps_returned_types() -> Vec<Step> {
    const MADE: &[(&str, &str)] = &[("pkg/made_use.py", "EFF101")];
    const MEMBER: &[(&str, &str)] = &[("pkg/made_member_use.py", "EFF101")];
    const HELD: &[(&str, &str)] = &[("pkg/held_attr_use.py", "EFF101")];
    const EXACT: &[(&str, &str)] = &[("pkg/factory_use.py", "EFF101")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/factory_use.py", "EFF101 [heuristic]")];
    const NEITHER: &[(&str, &str)] = &[
        ("pkg/factory_use.py", "EFF101"),
        ("pkg/factory_use.py", "EFF101 [heuristic]"),
    ];
    const CALLABLE_FACTORY_CALL: &[(&str, &str)] = &[("pkg/callable_use.py", "EFF101")];
    const CALLABLE_ATTRIBUTE: &[(&str, &str)] = &[("pkg/callable_attribute_use.py", "EFF101")];
    const CALLABLE_BOTH: &[(&str, &str)] = &[
        ("pkg/callable_use.py", "EFF101"),
        ("pkg/callable_attribute_use.py", "EFF101"),
    ];
    vec![
        Step::new(
            "the factory opens a database in memory",
            vec![save("pkg/factory_db.py", FACTORY_DB_MEMORY)],
        )
        .absent(NEITHER),
        Step::new(
            "it opens the path an environment variable gives",
            vec![save("pkg/factory_db.py", FACTORY_DB_UNKNOWN_PATH)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "it opens the file its path constant names again",
            vec![save("pkg/factory_db.py", FACTORY_DB)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
        Step::new(
            "a comment above the unannotated factory",
            vec![save(
                "pkg/made_factory.py",
                &format!("# factories\n{MADE_FACTORY}"),
            )],
        )
        .present(MADE)
        .cutoff(),
        Step::new(
            "the unannotated factory returns one of two classes",
            vec![save("pkg/made_factory.py", MADE_FACTORY_EITHER)],
        )
        .absent(MADE),
        Step::new(
            "it constructs the waiting class on every path again",
            vec![save("pkg/made_factory.py", MADE_FACTORY)],
        )
        .present(MADE),
        Step::new(
            "the class it constructs becomes a function",
            vec![save("pkg/made_models.py", MADE_MODELS_FUNCTION)],
        )
        .absent(MADE),
        Step::new(
            "the class is defined again",
            vec![save("pkg/made_models.py", MADE_MODELS)],
        )
        .present(MADE),
        Step::new(
            "a factory constructs the class by a member of its module",
            vec![
                Action::Create("pkg/made_member.py", MADE_MEMBER_FACTORY.to_owned()),
                Action::Create("pkg/made_member_use.py", MADE_MEMBER_USE.to_owned()),
            ],
        )
        .present(MEMBER),
        Step::new(
            "another file rebinds that member",
            vec![Action::Create(
                "pkg/made_member_rebinding.py",
                MADE_MEMBER_REBINDING.to_owned(),
            )],
        )
        .absent(MEMBER),
        Step::new(
            "the rebinding is removed",
            vec![Action::Delete("pkg/made_member_rebinding.py")],
        )
        .present(MEMBER),
        Step::new(
            "a method returns an attribute of self that __init__ binds to the waiting class",
            vec![
                Action::Create("pkg/held_attr.py", HELD_ATTR.to_owned()),
                Action::Create("pkg/held_attr_use.py", HELD_ATTR_USE.to_owned()),
            ],
        )
        .present(HELD),
        Step::new(
            "a subclass in another file stores another class there",
            vec![Action::Create(
                "pkg/held_attr_subclass.py",
                HELD_ATTR_SUBCLASS.to_owned(),
            )],
        )
        .absent(HELD),
        Step::new(
            "the subclass is removed",
            vec![Action::Delete("pkg/held_attr_subclass.py")],
        )
        .present(HELD),
        Step::new(
            "another file stores the same class through a receiver of the class",
            vec![Action::Create(
                "pkg/held_attr_swap.py",
                HELD_ATTR_SWAP.to_owned(),
            )],
        )
        .absent(HELD),
        Step::new(
            "that store is removed",
            vec![Action::Delete("pkg/held_attr_swap.py")],
        )
        .present(HELD),
        Step::new(
            "another file stores the attribute through a receiver of no known class",
            vec![Action::Create(
                "pkg/held_attr_untyped.py",
                HELD_ATTR_UNTYPED.to_owned(),
            )],
        )
        .absent(HELD),
        Step::new(
            "that store is removed",
            vec![Action::Delete("pkg/held_attr_untyped.py")],
        )
        .present(HELD),
        Step::new(
            "another file stores under a name it cannot read through a receiver of no known class",
            vec![Action::Create(
                "pkg/held_attr_unnamed.py",
                HELD_ATTR_UNNAMED.to_owned(),
            )],
        )
        .absent(HELD),
        Step::new(
            "that store is removed",
            vec![Action::Delete("pkg/held_attr_unnamed.py")],
        )
        .present(HELD),
        Step::new(
            "a factory and an attribute hold a callable giving the waiting class",
            vec![
                Action::Create("pkg/callable_factory.py", CALLABLE_FACTORY.to_owned()),
                Action::Create("pkg/callable_use.py", CALLABLE_USE.to_owned()),
                Action::Create(
                    "pkg/callable_attribute_use.py",
                    CALLABLE_ATTRIBUTE_USE.to_owned(),
                ),
            ],
        )
        .present(CALLABLE_BOTH),
        Step::new(
            "a comment above the factory",
            vec![save(
                "pkg/callable_factory.py",
                &format!("# factories\n{CALLABLE_FACTORY}"),
            )],
        )
        .present(CALLABLE_BOTH)
        .cutoff(),
        Step::new(
            "the factory's callable may give None",
            vec![save("pkg/callable_factory.py", CALLABLE_FACTORY_MAYBE)],
        )
        .present(CALLABLE_ATTRIBUTE)
        .absent(CALLABLE_FACTORY_CALL),
        Step::new(
            "the attribute's callable gives either of two classes",
            vec![save("pkg/callable_factory.py", CALLABLE_FACTORY_EITHER)],
        )
        .present(CALLABLE_FACTORY_CALL)
        .absent(CALLABLE_ATTRIBUTE),
        Step::new(
            "both give the waiting class again",
            vec![save("pkg/callable_factory.py", CALLABLE_FACTORY)],
        )
        .present(CALLABLE_BOTH),
    ]
}

/// A read in another file of an attribute annotated with a type parameter of its class, on an
/// instance annotated with an argument, while the class's annotation names the parameter; a
/// class based on a name another module binds only under `if TYPE_CHECKING:`, while that module
/// binds it no other way: the wait its method makes is heuristic until the module imports the
/// name at run time; and a class based on a name another module's `__getattr__` serves, exact
/// while no file rebinds what the hook reads and heuristic while it serves a class object, also
/// where the hook is what a factory of a third module makes, while that hook stores nothing.
/// A call on a module variable of the standard library is a call on an instance of the class
/// its stub declares, while no file stores the variable's name through a receiver of no class.
fn steps_declared_types() -> Vec<Step> {
    const SITE: &[(&str, &str)] = &[("pkg/generic_site_use.py", "EFF101")];
    const LAZY: &[(&str, &str)] = &[("pkg/lazy_use.py", "EFF101 [heuristic]")];
    const LAZY_EXACT: &[(&str, &str)] = &[("pkg/lazy_use.py", "EFF101")];
    const SERVED: &[(&str, &str)] = &[("pkg/served_use.py", "EFF101")];
    const SERVED_HEURISTIC: &[(&str, &str)] = &[("pkg/served_use.py", "EFF101 [heuristic]")];
    const MADE: &[(&str, &str)] = &[("pkg/made_use.py", "EFF101")];
    const WRITTEN: &[(&str, &str)] = &[("pkg/stdout_use.py", "EFF101")];
    const TESTED: &[(&str, &str)] = &[("pkg/tested_use.py", "EFF101")];
    const TESTED_ATTRIBUTE: &[(&str, &str)] = &[("pkg/tested_holder.py", "EFF101")];
    const EXCLUDING: &[(&str, &str)] = &[("pkg/excluding_use.py", "EFF101 [heuristic]")];
    const MEETING: &[(&str, &str)] = &[("pkg/meeting_use.py", "EFF101 [heuristic]")];
    const UNION_PROTOCOL: &[(&str, &str)] = &[("pkg/union_protocol_use.py", "EFF101 [heuristic]")];
    const PREDICATE: &[(&str, &str)] = &[("pkg/predicate_use.py", "EFF101")];
    vec![
        Step::new(
            "a coroutine writes to the standard output the stub declares a text stream",
            vec![Action::Create("pkg/stdout_use.py", STDOUT_USE.to_owned())],
        )
        .present(WRITTEN),
        Step::new(
            "another file replaces the standard output",
            vec![Action::Create("pkg/stdout_tee.py", STDOUT_TEE.to_owned())],
        )
        .absent(WRITTEN),
        Step::new(
            "the file replacing it is deleted",
            vec![Action::Delete("pkg/stdout_tee.py")],
        )
        .present(WRITTEN),
        Step::new(
            "a coroutine calls its declared parameter's method past an `isinstance` test of the class",
            vec![
                Action::Create("pkg/tested_svc.py", TESTED_SVC.to_owned()),
                Action::Create("pkg/tested_use.py", TESTED_USE.to_owned()),
            ],
        )
        .absent(TESTED),
        Step::new(
            "the test is negated, so the call runs on the declared class",
            vec![save(
                "pkg/tested_use.py",
                &TESTED_USE.replace("if isinstance", "if not isinstance"),
            )],
        )
        .present(TESTED),
        Step::new(
            "a coroutine calls its attribute's method past an `isinstance` test of the class",
            vec![Action::Create("pkg/tested_holder.py", TESTED_HOLDER.to_owned())],
        )
        .absent(TESTED_ATTRIBUTE),
        Step::new(
            "a subclass in another file binds the attribute to a property",
            vec![Action::Create("pkg/tested_lazy.py", TESTED_LAZY.to_owned())],
        )
        .present(TESTED_ATTRIBUTE),
        Step::new(
            "a coroutine calls its declared parameter's method past a failed test of the overriding subclass",
            vec![
                Action::Create("pkg/excluding_base.py", EXCLUDING_BASE.to_owned()),
                Action::Create("pkg/excluding_sub.py", EXCLUDING_SUB.to_owned()),
                Action::Create("pkg/excluding_use.py", EXCLUDING_USE.to_owned()),
            ],
        )
        .absent(EXCLUDING),
        Step::new(
            "a sibling of the subclass in another file overrides the method",
            vec![Action::Create(
                "pkg/excluding_sibling.py",
                EXCLUDING_SIBLING.to_owned(),
            )],
        )
        .present(EXCLUDING),
        Step::new(
            "the sibling derives from the subclass instead",
            vec![save(
                "pkg/excluding_sibling.py",
                &EXCLUDING_SIBLING
                    .replace("import Base", "import Base\nfrom pkg.excluding_sub import Sub")
                    .replace("Sibling(Base)", "Sibling(Sub)"),
            )],
        )
        .absent(EXCLUDING),
        Step::new(
            "a coroutine calls a protocol's method past a test of the protocol no subclass of the declared class implements",
            vec![
                Action::Create("pkg/meeting_base.py", MEETING_BASE.to_owned()),
                Action::Create("pkg/meeting_sessions.py", MEETING_SESSIONS.to_owned()),
                Action::Create("pkg/meeting_use.py", MEETING_USE.to_owned()),
            ],
        )
        .absent(MEETING),
        Step::new(
            "a subclass of the declared class in another file implements the protocol",
            vec![Action::Create(
                "pkg/meeting_memory.py",
                MEETING_MEMORY.to_owned(),
            )],
        )
        .present(MEETING),
        Step::new(
            "the subclass renames its method",
            vec![save(
                "pkg/meeting_memory.py",
                &MEETING_MEMORY.replace("get_stats", "get_totals"),
            )],
        )
        .absent(MEETING),
        Step::new(
            "a coroutine calls a protocol's method on a union of the protocol and a class",
            vec![
                Action::Create("pkg/union_protocol_base.py", UNION_PROTOCOL_BASE.to_owned()),
                Action::Create("pkg/union_protocol_use.py", UNION_PROTOCOL_USE.to_owned()),
            ],
        )
        .absent(UNION_PROTOCOL),
        Step::new(
            "a class in another file implements the protocol with a waiting call",
            vec![Action::Create(
                "pkg/union_protocol_timed.py",
                UNION_PROTOCOL_TIMED.to_owned(),
            )],
        )
        .present(UNION_PROTOCOL),
        Step::new(
            "the implementing class is removed",
            vec![Action::Delete("pkg/union_protocol_timed.py")],
        )
        .absent(UNION_PROTOCOL),
        Step::new(
            "an attribute typed by the class's type parameter holds the waiting class",
            vec![
                Action::Create("pkg/generic_site.py", GENERIC_SITE.to_owned()),
                Action::Create("pkg/generic_site_use.py", GENERIC_SITE_USE.to_owned()),
            ],
        )
        .present(SITE),
        Step::new(
            "the attribute is annotated with object",
            vec![save("pkg/generic_site.py", GENERIC_SITE_OBJECT)],
        )
        .absent(SITE),
        Step::new(
            "the type parameter again",
            vec![save("pkg/generic_site.py", GENERIC_SITE)],
        )
        .present(SITE),
        Step::new(
            "a base bound only under TYPE_CHECKING in another module",
            vec![
                Action::Create("pkg/lazy_models.py", LAZY_MODELS.to_owned()),
                Action::Create("pkg/lazy_use.py", LAZY_USE.to_owned()),
            ],
        )
        .present(LAZY),
        Step::new(
            "that module also binds the name at run time",
            vec![save("pkg/lazy_models.py", LAZY_MODELS_ELSE)],
        )
        .absent(LAZY),
        Step::new(
            "only the TYPE_CHECKING import again",
            vec![save("pkg/lazy_models.py", LAZY_MODELS)],
        )
        .present(LAZY),
        Step::new(
            "that module imports the name at run time",
            vec![save("pkg/lazy_models.py", LAZY_MODELS_RUNTIME)],
        )
        .present(LAZY_EXACT)
        .absent(LAZY),
        Step::new(
            "the import only under TYPE_CHECKING once more",
            vec![save("pkg/lazy_models.py", LAZY_MODELS)],
        )
        .present(LAZY)
        .absent(LAZY_EXACT),
        Step::new(
            "a base another module serves from its __getattr__",
            vec![
                Action::Create("pkg/served_models.py", SERVED_MODELS.to_owned()),
                Action::Create("pkg/served_use.py", SERVED_USE.to_owned()),
            ],
        )
        .present(SERVED),
        Step::new(
            "another file rebinds the table the hook reads",
            vec![Action::Create(
                "pkg/served_patch.py",
                SERVED_PATCH.to_owned(),
            )],
        )
        .absent(SERVED)
        .absent(SERVED_HEURISTIC),
        Step::new(
            "that file no longer rebinds it",
            vec![save("pkg/served_patch.py", SERVED_PATCH_NONE)],
        )
        .present(SERVED),
        Step::new(
            "the factory is annotated with the class object instead",
            vec![save("pkg/served_models.py", SERVED_MODELS_DECLARED)],
        )
        .present(SERVED_HEURISTIC)
        .absent(SERVED),
        Step::new(
            "the factory defines the class again",
            vec![save("pkg/served_models.py", SERVED_MODELS)],
        )
        .present(SERVED)
        .absent(SERVED_HEURISTIC),
        Step::new(
            "a base served by the __getattr__ a factory of another module makes",
            vec![
                Action::Create("pkg/hook_factory.py", HOOK_FACTORY.to_owned()),
                Action::Create("pkg/made_served.py", MADE_SERVED.to_owned()),
                Action::Create("pkg/made_use.py", MADE_SERVED_USE.to_owned()),
            ],
        )
        .present(MADE),
        Step::new(
            "the factory's hook stores what it serves by default",
            vec![save(
                "pkg/hook_factory.py",
                &HOOK_FACTORY.replace("cache=False", "cache=True"),
            )],
        )
        .absent(MADE),
        Step::new(
            "the factory's hook stores nothing by default again",
            vec![save("pkg/hook_factory.py", HOOK_FACTORY)],
        )
        .present(MADE),
        Step::new(
            "a coroutine calls its declared parameter's method past a false `TypeIs` call of another file",
            vec![
                Action::Create("pkg/predicate_check.py", PREDICATE_CHECK.to_owned()),
                Action::Create("pkg/predicate_use.py", PREDICATE_USE.to_owned()),
            ],
        )
        .absent(PREDICATE),
        Step::new(
            "the predicate is declared to return a plain `bool`",
            vec![save(
                "pkg/predicate_check.py",
                &PREDICATE_CHECK.replace("TypeIs[Svc]", "bool"),
            )],
        )
        .present(PREDICATE),
        Step::new(
            "the predicate is declared `TypeGuard`, which says nothing where it is false",
            vec![save(
                "pkg/predicate_check.py",
                &PREDICATE_CHECK.replace("TypeIs[Svc]", "TypeGuard[Svc]"),
            )],
        )
        .present(PREDICATE),
        Step::new(
            "the predicate is declared `TypeIs` again",
            vec![save("pkg/predicate_check.py", PREDICATE_CHECK)],
        )
        .absent(PREDICATE),
    ]
}

/// The function a value holds, decided in the module defining it: a factory returning a function
/// that does not wait, a class that is no named tuple and stores the attribute again
/// (whose attribute holds what a parameter declares), a partial class attribute or module
/// constant of a function that does not wait, and
/// a factory's pair whose items swap each take the wait away from their callers in other
/// modules, and the definitions written back bring it back; so does a partial object of a table
/// or a module constant holding `seconds=0`, a keyword the call passes. An attribute of a private class
/// holds what every construction passes: a construction in another module adds a function that
/// waits, a public name another module binds to the class and a public subclass defined there
/// leave the attribute unknown, and a private name and a private subclass do not; a store through a receiver of the class in another module joins what it binds (a
/// function that waits, then one that does not), a deletion of it there or through a receiver
/// of unknown class joins what the class binds at class level (nothing, then a static function
/// that waits), and a store through a receiver of unknown class leaves it unknown. A field of a dataclass
/// that is not frozen and of a class a `dataclass_transform` in a third module builds holds it
/// the same way, until the decorator no longer carries the transform; a position binds nothing
/// to the built class's field while the transform makes its fields keyword-only. A class a
/// metaclass in another module carrying the transform builds holds it while the metaclass
/// defines no `__call__`, and a field bound to a field specifier call while the transform
/// lists the specifier and its signature leaves `init` on. A frozen dataclass's field holds
/// what its construction passed while no store in another module through a receiver of unknown
/// class gets past the class's `__setattr__`; no store gets past a named tuple's field.
fn steps_held_functions() -> Vec<Step> {
    const FACTORY: &[(&str, &str)] = &[("pkg/held_factory.py", "EFF101")];
    const FIELD: &[(&str, &str)] = &[("pkg/held_field.py", "EFF101 [heuristic]")];
    const FROZEN: &[(&str, &str)] = &[("pkg/held_frozen.py", "EFF101 [heuristic]")];
    const PARTIAL: &[(&str, &str)] = &[("pkg/held_partial.py", "EFF101")];
    const TABLE: &[(&str, &str)] = &[("pkg/held_table.py", "EFF101")];
    const JOINED: &[(&str, &str)] = &[("pkg/joined_use.py", "EFF101 [heuristic]")];
    const LOOSE: &[(&str, &str)] = &[("pkg/generated_loose_use.py", "EFF101 [heuristic]")];
    const MODELED: &[(&str, &str)] = &[("pkg/generated_modeled_use.py", "EFF101 [heuristic]")];
    const GENERATED: &[(&str, &str)] = &[
        ("pkg/generated_loose_use.py", "EFF101 [heuristic]"),
        ("pkg/generated_modeled_use.py", "EFF101 [heuristic]"),
    ];
    const META: &[(&str, &str)] = &[("pkg/meta_use.py", "EFF101 [heuristic]")];
    const SPEC: &[(&str, &str)] = &[("pkg/spec_use.py", "EFF101 [heuristic]")];
    const CONSTANT: &[(&str, &str)] = &[("pkg/held_const_use.py", "EFF101")];
    const PAIR: &[(&str, &str)] = &[("pkg/held_pair_use.py", "EFF101")];
    const CONSTANT_AND_PAIR: &[(&str, &str)] = &[
        ("pkg/held_const_use.py", "EFF101"),
        ("pkg/held_pair_use.py", "EFF101"),
    ];
    const ALL: &[(&str, &str)] = &[
        ("pkg/held_factory.py", "EFF101"),
        ("pkg/held_field.py", "EFF101 [heuristic]"),
        ("pkg/held_partial.py", "EFF101"),
    ];
    vec![
        Step::new(
            "the factory returns a function that does not wait",
            vec![save("pkg/held_defs.py", HELD_DEFS_QUIET_FACTORY)],
        )
        .absent(FACTORY)
        .present(&[
            ("pkg/held_field.py", "EFF101 [heuristic]"),
            ("pkg/held_partial.py", "EFF101"),
        ]),
        Step::new(
            "the view is a plain class storing the attribute again",
            vec![save("pkg/held_defs.py", HELD_DEFS_PLAIN_VIEW)],
        )
        .absent(FIELD)
        .present(&[
            ("pkg/held_factory.py", "EFF101"),
            ("pkg/held_partial.py", "EFF101"),
        ]),
        Step::new(
            "the partial holds a function that does not wait",
            vec![save("pkg/held_defs.py", HELD_DEFS_QUIET_PARTIAL)],
        )
        .absent(PARTIAL)
        .present(&[
            ("pkg/held_factory.py", "EFF101"),
            ("pkg/held_field.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "every definition waits again",
            vec![save("pkg/held_defs.py", HELD_DEFS)],
        )
        .present(ALL),
        Step::new(
            "another module stores the field through a receiver of unknown class",
            vec![Action::Create(
                "pkg/held_patch.py",
                HELD_PATCH_PLAIN.to_owned(),
            )],
        )
        .present(ALL)
        .present(FROZEN),
        Step::new(
            "the store goes through `object.__setattr__`, past the frozen dataclass's guard",
            vec![save("pkg/held_patch.py", HELD_PATCH_PAST_GUARD)],
        )
        .absent(FROZEN)
        .present(FIELD),
        Step::new(
            "the store is gone",
            vec![Action::Delete("pkg/held_patch.py")],
        )
        .present(ALL)
        .present(FROZEN),
        Step::new(
            "another module constructs the private class with a function that waits",
            vec![save("pkg/joined_make.py", JOINED_MAKE)],
        )
        .present(JOINED),
        Step::new(
            "another module binds the private class to a public name, under which unchecked code \
             may construct it",
            vec![Action::Create(
                "pkg/joined_export.py",
                JOINED_EXPORT_PUBLIC.to_owned(),
            )],
        )
        .absent(JOINED),
        Step::new(
            "the other module binds it to a private name",
            vec![save("pkg/joined_export.py", JOINED_EXPORT_PRIVATE)],
        )
        .present(JOINED),
        Step::new(
            "another module defines a public subclass, which unchecked code may construct",
            vec![save("pkg/joined_sub.py", JOINED_SUB_PUBLIC)],
        )
        .absent(JOINED),
        Step::new(
            "the subclass is private",
            vec![save("pkg/joined_sub.py", JOINED_SUB_PRIVATE)],
        )
        .present(JOINED),
        Step::new(
            "another module hands the private class to a function that calls it with positions",
            vec![Action::Create(
                "pkg/joined_hand.py",
                JOINED_HANDED_ON.to_owned(),
            )],
        )
        .absent(JOINED),
        Step::new(
            "the other module only tests a value against the class",
            vec![save("pkg/joined_hand.py", JOINED_HANDED_TESTED)],
        )
        .present(JOINED),
        Step::new(
            "the other module's construction passes a function that does not wait",
            vec![save("pkg/joined_make.py", JOINED_MAKE_QUIET)],
        )
        .absent(JOINED),
        Step::new(
            "a third module stores a function that waits through a receiver of the class",
            vec![Action::Create(
                "pkg/joined_store.py",
                JOINED_STORE.to_owned(),
            )],
        )
        .present(JOINED),
        Step::new(
            "a fourth module deletes the attribute through a receiver of the class, which binds \
             none at class level",
            vec![Action::Create(
                "pkg/joined_delete.py",
                JOINED_DELETE.to_owned(),
            )],
        )
        .present(JOINED),
        Step::new(
            "the deletion is of another attribute",
            vec![save("pkg/joined_delete.py", JOINED_DELETE_OTHER)],
        )
        .present(JOINED),
        Step::new(
            "the store binds a function that does not wait",
            vec![save("pkg/joined_store.py", JOINED_STORE_QUIET)],
        )
        .absent(JOINED),
        Step::new(
            "a method stores its parameter, and a call in another module passes a function that waits",
            vec![
                save("pkg/joined_defs.py", JOINED_DEFS_STORING),
                save("pkg/joined_store.py", JOINED_STORE_BY_METHOD),
            ],
        )
        .present(JOINED),
        Step::new(
            "the call in another module passes another function, which does not wait",
            vec![save("pkg/joined_store.py", JOINED_STORE_BY_METHOD_QUIET)],
        )
        .absent(JOINED),
        Step::new(
            "a private function hands on its own parameter, and its call passes a function that waits",
            vec![save("pkg/joined_store.py", JOINED_STORE_HANDED_ON)],
        )
        .present(JOINED),
        Step::new(
            "another module binds the private function to a public name",
            vec![Action::Create(
                "pkg/joined_api.py",
                JOINED_API_PUBLIC.to_owned(),
            )],
        )
        .absent(JOINED),
        Step::new(
            "the other module binds it to a private name",
            vec![save("pkg/joined_api.py", JOINED_API_PRIVATE)],
        )
        .present(JOINED),
        Step::new(
            "the other module calls the private function through a module alias of it",
            vec![
                save("pkg/joined_store.py", JOINED_STORE_ALIASED),
                save("pkg/joined_api.py", JOINED_API_THROUGH_ALIAS),
            ],
        )
        .present(JOINED),
        Step::new(
            "the alias names a function that does not store its parameter",
            vec![save("pkg/joined_store.py", JOINED_STORE_ALIASED_SKIP)],
        )
        .absent(JOINED),
        Step::new(
            "the alias names the storing function again",
            vec![save("pkg/joined_store.py", JOINED_STORE_ALIASED)],
        )
        .present(JOINED),
        Step::new(
            "the other module calls the alias on its module",
            vec![save("pkg/joined_api.py", JOINED_API_THROUGH_MODULE)],
        )
        .present(JOINED),
        Step::new(
            "the alias on its module names a function that does not store its parameter",
            vec![save("pkg/joined_store.py", JOINED_STORE_ALIASED_SKIP)],
        )
        .absent(JOINED),
        Step::new(
            "the alias on its module names the storing function again",
            vec![save("pkg/joined_store.py", JOINED_STORE_ALIASED)],
        )
        .present(JOINED),
        Step::new(
            "the other module makes no call",
            vec![save("pkg/joined_api.py", "")],
        )
        .absent(JOINED),
        Step::new(
            "the class has no storing method, and the store binds a function that does not wait",
            vec![
                save("pkg/joined_defs.py", JOINED_DEFS),
                save("pkg/joined_store.py", JOINED_STORE_QUIET),
            ],
        )
        .absent(JOINED),
        Step::new(
            "the fourth module deletes the attribute again",
            vec![save("pkg/joined_delete.py", JOINED_DELETE)],
        )
        .absent(JOINED),
        Step::new(
            "the class binds a static function that waits, which a read after the deletion finds",
            vec![save("pkg/joined_defs.py", JOINED_DEFS_DEFAULT)],
        )
        .present(JOINED),
        Step::new(
            "the deletion goes through a receiver of unknown class",
            vec![save("pkg/joined_delete.py", JOINED_DELETE_UNTYPED)],
        )
        .present(JOINED),
        Step::new(
            "the class binds none at class level again",
            vec![save("pkg/joined_defs.py", JOINED_DEFS)],
        )
        .absent(JOINED),
        Step::new(
            "a store through a receiver of unknown class may bind the attribute",
            vec![save("pkg/joined_make.py", JOINED_MAKE_REBINDS)],
        )
        .absent(JOINED),
        Step::new(
            "another module constructs a dataclass and a built class with a function that waits",
            vec![save("pkg/generated_make.py", GENERATED_MAKE)],
        )
        .present(GENERATED),
        Step::new(
            "the decorator carries no dataclass_transform",
            vec![save("pkg/generated_model.py", GENERATED_MODEL_PLAIN)],
        )
        .present(LOOSE)
        .absent(MODELED),
        Step::new(
            "the decorator carries the transform again",
            vec![save("pkg/generated_model.py", GENERATED_MODEL)],
        )
        .present(GENERATED),
        Step::new(
            "the transform makes the fields keyword-only",
            vec![save("pkg/generated_model.py", GENERATED_MODEL_KEYWORD_ONLY)],
        )
        .present(LOOSE)
        .absent(MODELED),
        Step::new(
            "the transform's fields are positional again",
            vec![save("pkg/generated_model.py", GENERATED_MODEL)],
        )
        .present(GENERATED),
        Step::new(
            "a store through a receiver of unknown class may bind the fields",
            vec![save("pkg/generated_make.py", GENERATED_MAKE_REBINDS)],
        )
        .absent(GENERATED),
        Step::new(
            "the metaclass carrying the transform defines `__call__`",
            vec![save("pkg/meta_model.py", META_MODEL_CALLING)],
        )
        .absent(META),
        Step::new(
            "the metaclass defines no `__call__` again",
            vec![save("pkg/meta_model.py", META_MODEL)],
        )
        .present(META),
        Step::new(
            "the transform lists no field specifier",
            vec![save("pkg/spec_model.py", SPEC_MODEL_UNLISTED)],
        )
        .absent(SPEC),
        Step::new(
            "the transform lists the field specifier again",
            vec![save("pkg/spec_model.py", SPEC_MODEL)],
        )
        .present(SPEC),
        Step::new(
            "the field specifier's signature turns `init` off",
            vec![save("pkg/spec_model.py", SPEC_MODEL_HIDDEN)],
        )
        .absent(SPEC),
        Step::new(
            "the field specifier's signature turns `init` on again",
            vec![save("pkg/spec_model.py", SPEC_MODEL)],
        )
        .present(SPEC),
        Step::new(
            "the partial object in the table holds a position",
            vec![save("pkg/held_defs.py", HELD_DEFS_POSITIONED_TABLE)],
        )
        .absent(TABLE)
        .present(ALL),
        Step::new(
            "the partial object in the table holds nothing again",
            vec![save("pkg/held_defs.py", HELD_DEFS)],
        )
        .present(TABLE),
        Step::new(
            "the partial object in the table holds a keyword that waits for nothing",
            vec![save("pkg/held_defs.py", HELD_DEFS_NO_WAIT_TABLE)],
        )
        .absent(TABLE)
        .present(ALL),
        Step::new(
            "the partial object in the table holds nothing again, so the default waits",
            vec![save("pkg/held_defs.py", HELD_DEFS)],
        )
        .present(TABLE),
        Step::new(
            "the constant's partial object holds a keyword that waits for nothing",
            vec![save("pkg/held_consts.py", HELD_CONSTS_NO_WAIT)],
        )
        .absent(CONSTANT)
        .present(PAIR),
        Step::new(
            "the constant's partial object holds a keyword that waits again",
            vec![save("pkg/held_consts.py", HELD_CONSTS)],
        )
        .present(CONSTANT_AND_PAIR),
        Step::new(
            "the constant's partial object holds a function that does not wait",
            vec![save("pkg/held_consts.py", HELD_CONSTS_QUIET)],
        )
        .absent(CONSTANT)
        .present(PAIR),
        Step::new(
            "the factory's pair swaps its functions",
            vec![save("pkg/held_consts.py", HELD_CONSTS_SWAPPED)],
        )
        .absent(PAIR)
        .present(CONSTANT),
        Step::new(
            "the constant and the pair wait again",
            vec![save("pkg/held_consts.py", HELD_CONSTS)],
        )
        .present(CONSTANT_AND_PAIR),
    ]
}

const HAND_DEFS: &str =
    "import time\n\n\ndef blocking():\n    time.sleep(1)\n\n\ndef quiet():\n    pass\n";
const HAND_HELPERS: &str = "def call(fn):\n    return fn()\n";
const HAND_USE: &str = "from pkg.hand_defs import blocking\nfrom pkg.hand_helpers import call\n\n\nasync def use():\n    call(blocking)\n";

/// A helper of another module calls the function it is handed (`FunctionDecl::calls_params`),
/// so the caller passing a function that waits runs it there (`EFF101`, exact: the helper calls
/// it on every path); the helper stores the function instead, then calls it in a nested function
/// it calls (heuristic: the nested function's paths are not followed); the caller passes a
/// function that does not wait, then the waiting one again, which then becomes a generator
/// (calling it runs nothing) and back.
fn steps_handed_callables() -> Vec<Step> {
    const EXACT: &[(&str, &str)] = &[("pkg/hand_use.py", "EFF101")];
    const USE: &[(&str, &str)] = &[("pkg/hand_use.py", "EFF101 [heuristic]")];
    const EITHER: &[(&str, &str)] = &[
        ("pkg/hand_use.py", "EFF101"),
        ("pkg/hand_use.py", "EFF101 [heuristic]"),
    ];
    vec![
        Step::new(
            "a helper of another module calls the function it is handed",
            vec![
                Action::Create("pkg/hand_defs.py", HAND_DEFS.to_owned()),
                Action::Create("pkg/hand_helpers.py", HAND_HELPERS.to_owned()),
                Action::Create("pkg/hand_use.py", HAND_USE.to_owned()),
            ],
        )
        .present(EXACT),
        Step::new(
            "the helper keeps the function instead of calling it",
            vec![save(
                "pkg/hand_helpers.py",
                "KEPT = []\n\n\ndef call(fn):\n    KEPT.append(fn)\n",
            )],
        )
        .absent(EITHER),
        Step::new(
            "the helper calls the function in a nested function it calls",
            vec![save(
                "pkg/hand_helpers.py",
                "def call(fn):\n    def once():\n        fn()\n\n    once()\n",
            )],
        )
        .present(USE),
        Step::new(
            "the caller passes a function that does not wait",
            vec![save(
                "pkg/hand_use.py",
                &HAND_USE.replace("blocking", "quiet"),
            )],
        )
        .absent(EITHER),
        Step::new(
            "the caller passes the waiting function again",
            vec![save("pkg/hand_use.py", HAND_USE)],
        )
        .present(USE),
        Step::new(
            "the function the caller passes becomes a generator",
            vec![save(
                "pkg/hand_defs.py",
                &HAND_DEFS.replace("time.sleep(1)\n", "time.sleep(1)\n    yield\n"),
            )],
        )
        .absent(EITHER),
        Step::new(
            "the function waits without yielding again",
            vec![save("pkg/hand_defs.py", HAND_DEFS)],
        )
        .present(USE),
    ]
}

const PATHS_DEFS: &str =
    "import requests\n\n\ndef fetch():\n    return requests.get(\"https://example.com\")\n";
const PATHS_HELPERS: &str = "def call(fn):\n    return fn()\n";
const PATHS_BRANCH: &str =
    "def call(fn, enabled: bool = True):\n    if enabled:\n        return fn()\n    return None\n";
const PATHS_USE: &str = "from pkg.paths_defs import fetch\nfrom pkg.paths_helpers import call\n\n\nasync def use():\n    call(fetch)\n";
const PATHS_ON: &str =
    "from pkg.paths_helpers import call\n\n\ndef hand_on(fn):\n    return call(fn)\n";
const PATHS_USE_ON: &str = "from pkg.paths_defs import fetch\nfrom pkg.paths_on import hand_on\n\n\nasync def use():\n    hand_on(fetch)\n";

/// A helper of another module calls the function it is handed on every path, so the caller's
/// report is exact (`EffectSummary::param_calls`); the helper's call moves under a test of an
/// input the caller leaves at its default (heuristic), the default then fails the test (no
/// report), and the helper calls it on every path again.
fn steps_handed_paths() -> Vec<Step> {
    const EXACT: &[(&str, &str)] = &[("pkg/paths_use.py", "EFF101")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/paths_use.py", "EFF101 [heuristic]")];
    const EITHER: &[(&str, &str)] = &[
        ("pkg/paths_use.py", "EFF101"),
        ("pkg/paths_use.py", "EFF101 [heuristic]"),
    ];
    vec![
        Step::new(
            "a helper of another module calls the function it is handed on every path",
            vec![
                Action::Create("pkg/paths_defs.py", PATHS_DEFS.to_owned()),
                Action::Create("pkg/paths_helpers.py", PATHS_HELPERS.to_owned()),
                Action::Create("pkg/paths_use.py", PATHS_USE.to_owned()),
            ],
        )
        .present(EXACT),
        Step::new(
            "the helper's call moves under a test of its input",
            vec![save("pkg/paths_helpers.py", PATHS_BRANCH)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "the input's default fails the helper's test",
            vec![save(
                "pkg/paths_helpers.py",
                &PATHS_BRANCH.replace("= True", "= False"),
            )],
        )
        .absent(EITHER),
        Step::new(
            "the helper calls the function on every path again",
            vec![save("pkg/paths_helpers.py", PATHS_HELPERS)],
        )
        .present(EXACT),
        Step::new(
            "a helper of a third module hands the function on to the helper",
            vec![
                Action::Create("pkg/paths_on.py", PATHS_ON.to_owned()),
                save("pkg/paths_use.py", PATHS_USE_ON),
            ],
        )
        .present(EXACT),
        Step::new(
            "the second helper's call moves under a test of its input",
            vec![save("pkg/paths_helpers.py", PATHS_BRANCH)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "the second helper calls the function on every path again",
            vec![save("pkg/paths_helpers.py", PATHS_HELPERS)],
        )
        .present(EXACT),
    ]
}

const ITEM_DEFS: &str =
    "import time\n\n\ndef slow():\n    time.sleep(1)\n\n\ndef quiet():\n    pass\n";
const ITEM_FIRST: &str = "def run(checks):\n    checks[0]()\n";
const ITEM_SECOND: &str = "def run(checks):\n    checks[1]()\n";
const ITEM_USE: &str = "from pkg.item_defs import quiet, slow\nfrom pkg.item_helpers import run\n\n\nasync def use():\n    run((slow, quiet))\n";
const ITEM_ON: &str =
    "from pkg.item_helpers import run\n\n\ndef hand_on(checks):\n    run(checks)\n";
const ITEM_USE_ON: &str = "from pkg.item_defs import quiet, slow\nfrom pkg.item_on import hand_on\n\n\nasync def use():\n    hand_on((slow, quiet))\n";

/// A helper of another module calls an item of the tuple it is handed
/// (`SparseDecls::called_items`), so the caller passing a tuple display runs the element there:
/// the waiting one at the first position (`EFF101`), not the one at the second; the helper calls
/// the second item, then the first again. A function of a third module hands the tuple on to the
/// helper, whose item it so calls too, while the helper moves between the items.
fn steps_handed_items() -> Vec<Step> {
    const USE: &[(&str, &str)] = &[("pkg/item_use.py", "EFF101 [heuristic]")];
    const EITHER: &[(&str, &str)] = &[
        ("pkg/item_use.py", "EFF101"),
        ("pkg/item_use.py", "EFF101 [heuristic]"),
    ];
    vec![
        Step::new(
            "a helper of another module calls the first item of the tuple it is handed",
            vec![
                Action::Create("pkg/item_defs.py", ITEM_DEFS.to_owned()),
                Action::Create("pkg/item_helpers.py", ITEM_FIRST.to_owned()),
                Action::Create("pkg/item_use.py", ITEM_USE.to_owned()),
            ],
        )
        .present(USE),
        Step::new(
            "the helper calls the second item",
            vec![save("pkg/item_helpers.py", ITEM_SECOND)],
        )
        .absent(EITHER),
        Step::new(
            "the helper calls the first item again",
            vec![save("pkg/item_helpers.py", ITEM_FIRST)],
        )
        .present(USE),
        Step::new(
            "a function of a third module hands the tuple on to the helper",
            vec![
                Action::Create("pkg/item_on.py", ITEM_ON.to_owned()),
                save("pkg/item_use.py", ITEM_USE_ON),
            ],
        )
        .present(USE),
        Step::new(
            "the helper the tuple is handed on to calls the second item",
            vec![save("pkg/item_helpers.py", ITEM_SECOND)],
        )
        .absent(EITHER),
        Step::new(
            "the helper the tuple is handed on to calls the first item again",
            vec![save("pkg/item_helpers.py", ITEM_FIRST)],
        )
        .present(USE),
    ]
}

const DEFAULT_OTHER: &str =
    "_seen = set()\n_other = set()\n\n\ndef note(name, seen=_other):\n    seen.add(name)\n";
const DEFAULT_USER: &str =
    "from pkg.default_helper import note\n\n\ndef use(name):\n    note(name)\n";

/// A helper of another module whose default names a module global (`SparseDecls::default_globals`)
/// changes that global for a caller leaving the parameter to it: no rule reports it, but
/// `heki inspect` names the global in the caller's changes, so the default coming to name
/// another global (the helper's body unchanged) is no Early Cutoff for the caller's file.
fn steps_default_globals() -> Vec<Step> {
    let seen = DEFAULT_OTHER.replace("seen=_other", "seen=_seen");
    vec![
        Step::new(
            "a helper of another module changes the global its default names",
            vec![
                Action::Create("pkg/default_helper.py", DEFAULT_OTHER.to_owned()),
                Action::Create("pkg/default_user.py", DEFAULT_USER.to_owned()),
            ],
        ),
        Step::new(
            "the helper's default comes to name the other set",
            vec![save("pkg/default_helper.py", &seen)],
        )
        .propagates(),
        Step::new(
            "the helper's default names the first set again",
            vec![save("pkg/default_helper.py", DEFAULT_OTHER)],
        )
        .propagates(),
    ]
}

const OUTPUT_QUIET: &str = "import logging\n\n\ndef note():\n    pass\n";
const OUTPUT_LOGS: &str = "import logging\n\n\ndef note():\n    logging.warning(\"x\")\n";
const OUTPUT_USER: &str = "from pkg.output_helper import note\n\n\ndef run():\n    note()\n";

/// A helper of another module comes to log a record, a write to the output
/// (`ExecEffectKind::Output`, from an excluded catalog row): no rule reports it, but `heki
/// inspect` shows it in the caller's effects, so the helper's edit is no Early Cutoff for the
/// caller's file; nor is its undoing.
fn steps_output_writes() -> Vec<Step> {
    vec![
        Step::new(
            "a helper of another module writes nothing",
            vec![
                Action::Create("pkg/output_helper.py", OUTPUT_QUIET.to_owned()),
                Action::Create("pkg/output_user.py", OUTPUT_USER.to_owned()),
            ],
        ),
        Step::new(
            "the helper comes to log a warning",
            vec![save("pkg/output_helper.py", OUTPUT_LOGS)],
        )
        .propagates(),
        Step::new(
            "the helper stops logging",
            vec![save("pkg/output_helper.py", OUTPUT_QUIET)],
        )
        .propagates(),
    ]
}

const MEMBER_SLOW: &str = "import time\n\n\ndef name():\n    time.sleep(1)\n";
const MEMBER_QUIET: &str = "def name():\n    pass\n";
const MEMBER_HELPERS: &str = "def apply(c):\n    c.name()\n";
const MEMBER_USE: &str = "from pkg import member_quiet, member_slow\nfrom pkg.member_helpers import apply\n\n\nasync def use():\n    apply(member_slow)\n";
const WALKER: &str = "import time\n\n\ndef blocking():\n    time.sleep(1)\n\n\nclass Walker:\n    def each(self, fn):\n        fn()\n\n    def run(self, fn):\n        self.each(fn)\n";
const WALKER_USE: &str =
    "from pkg.walker import Walker, blocking\n\n\nasync def walk():\n    Walker().run(blocking)\n";
const HAND_ON_EACH: &str = "def each(fn):\n    fn()\n";
const HAND_ON_USE: &str = "import time\n\nfrom pkg import hand_on_each\n\n\ndef blocking():\n    time.sleep(1)\n\n\ndef run(fn):\n    hand_on_each.each(fn)\n\n\nasync def use():\n    run(blocking)\n";

/// A helper of another module calls a member of the module it is handed
/// (`FunctionDecl::calls_members`), so the caller passing a module whose function waits runs it
/// there (`EFF101`, heuristic); the helper stops calling the member, then hands the module on
/// to a function calling it; the caller passes a module whose function does not wait, then the
/// waiting one again. A method handing its callable on to another method of its receiver runs
/// it there too, until that method stops calling it; so does a function handing it on through
/// an import's attribute, until a decorator of the other module offloads the function there
/// (`FunctionDecl::decorator_objects`).
fn steps_handed_members() -> Vec<Step> {
    const USE: &[(&str, &str)] = &[("pkg/member_use.py", "EFF101 [heuristic]")];
    // The method or function the callable is handed on to calls it on every path: exact.
    const WALK: &[(&str, &str)] = &[("pkg/walker_use.py", "EFF101")];
    const HAND_ON: &[(&str, &str)] = &[("pkg/hand_on_use.py", "EFF101")];
    vec![
        Step::new(
            "a helper of another module calls a member of the module it is handed",
            vec![
                Action::Create("pkg/member_slow.py", MEMBER_SLOW.to_owned()),
                Action::Create("pkg/member_quiet.py", MEMBER_QUIET.to_owned()),
                Action::Create("pkg/member_helpers.py", MEMBER_HELPERS.to_owned()),
                Action::Create("pkg/member_use.py", MEMBER_USE.to_owned()),
            ],
        )
        .present(USE),
        Step::new(
            "the helper stops calling the member",
            vec![save(
                "pkg/member_helpers.py",
                "def apply(c):\n    return c\n",
            )],
        )
        .absent(USE),
        Step::new(
            "the helper hands the module on to a function calling the member",
            vec![save(
                "pkg/member_helpers.py",
                "def call(c):\n    c.name()\n\n\ndef apply(c):\n    call(c)\n",
            )],
        )
        .present(USE),
        Step::new(
            "the caller passes a module whose function does not wait",
            vec![save(
                "pkg/member_use.py",
                &MEMBER_USE.replace("apply(member_slow)", "apply(member_quiet)"),
            )],
        )
        .absent(USE),
        Step::new(
            "the caller passes the waiting module again",
            vec![save("pkg/member_use.py", MEMBER_USE)],
        )
        .present(USE),
        Step::new(
            "a method hands its callable on to a method of its receiver calling it",
            vec![
                Action::Create("pkg/walker.py", WALKER.to_owned()),
                Action::Create("pkg/walker_use.py", WALKER_USE.to_owned()),
            ],
        )
        .present(WALK),
        Step::new(
            "the method of the receiver stops calling it",
            vec![save(
                "pkg/walker.py",
                &WALKER.replace(
                    "    def each(self, fn):\n        fn()\n",
                    "    def each(self, fn):\n        return fn\n",
                ),
            )],
        )
        .absent(WALK),
        Step::new(
            "a function hands its callable on through an import's attribute",
            vec![
                Action::Create("pkg/hand_on_each.py", HAND_ON_EACH.to_owned()),
                Action::Create("pkg/hand_on_use.py", HAND_ON_USE.to_owned()),
            ],
        )
        .present(HAND_ON),
        Step::new(
            "a decorator offloads the function it hands the callable to",
            vec![save(
                "pkg/hand_on_each.py",
                &format!(
                    "from asgiref.sync import sync_to_async\n\n\n@sync_to_async\n{HAND_ON_EACH}"
                ),
            )],
        )
        .absent(HAND_ON),
        Step::new(
            "the decorator is gone again",
            vec![save("pkg/hand_on_each.py", HAND_ON_EACH)],
        )
        .present(HAND_ON),
    ]
}

/// The items a loop over a function's result steps through are those every return of the
/// function gives (`FunctionDecl::returns`): a query in another module whose text fixes its
/// rows makes the loop's report heuristic, and rows returned through a helper of that module
/// are followed.
fn steps_returned_rows() -> Vec<Step> {
    const EXACT: &[(&str, &str)] = &[("pkg/rows_use.py", "EFF103")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/rows_use.py", "EFF103 [heuristic]")];
    vec![
        Step::new(
            "the row helper's query fixes how many rows it gives",
            vec![save("pkg/rows_db.py", ROWS_DB_LIMITED)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "it returns the rows of a helper of its own module",
            vec![save("pkg/rows_db.py", ROWS_DB_THROUGH)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
        Step::new(
            "it returns its own query's rows again",
            vec![save("pkg/rows_db.py", ROWS_DB)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
    ]
}

/// A list whose length constructing its instance checks (`ProjectDecls::validated_len`, a
/// class declaration of another module) makes the loop's report heuristic, and an immutable field
/// of a frozen model (`ProjectDecls::held_len`) none: editing the class's cap changes the tier
/// of the loop in its reader.
fn steps_validated_caps() -> Vec<Step> {
    const MODEL: &str = "from pydantic import BaseModel, ConfigDict, Field\n\n\nclass Request(BaseModel):\n    tags: list[str]\n";
    const CAPPED: &str = "from pydantic import BaseModel, ConfigDict, Field\n\n\nclass Request(BaseModel):\n    tags: list[str] = Field(max_length=3)\n";
    const FROZEN: &str = "from pydantic import BaseModel, ConfigDict, Field\n\n\nclass Request(BaseModel):\n    model_config = ConfigDict(frozen=True)\n    tags: tuple[str, ...] = Field(max_length=3)\n";
    const USE: &str = "import sqlite3\n\nfrom pkg.caps_model import Request\n\n\ndef run(req: Request, conn: sqlite3.Connection):\n    for t in req.tags:\n        conn.execute(\"SELECT ?\", (t,))\n";
    const EXACT: &[(&str, &str)] = &[("pkg/caps_use.py", "EFF103")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/caps_use.py", "EFF103 [heuristic]")];
    vec![
        Step::new(
            "a loop over a model's list no construction checks",
            vec![
                Action::Create("pkg/caps_model.py", MODEL.to_owned()),
                Action::Create("pkg/caps_use.py", USE.to_owned()),
            ],
        )
        .present(EXACT)
        .absent(HEURISTIC),
        Step::new(
            "the model caps the list at three items",
            vec![save("pkg/caps_model.py", CAPPED)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "the model is frozen and holds a tuple",
            vec![save("pkg/caps_model.py", FROZEN)],
        )
        .absent(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "the cap is gone again",
            vec![save("pkg/caps_model.py", MODEL)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
    ]
}

/// A type alias of another module whose `Annotated[...]` metadata holds a validator
/// (`ModuleDecls::metadata_type_names`, read through `ProjectDecls::metadata_type_name`) may cap
/// a field a class of a third module annotates with it: editing the alias's metadata between a
/// string and `Field(max_length=3)` changes the tier of the loop over the field in its unchanged
/// reader.
fn steps_annotated_alias_caps() -> Vec<Step> {
    const ALIAS: &str = "from typing import Annotated\n\nfrom pydantic import Field\n\nTags = Annotated[list[str], \"doc\"]\n";
    const CAPPED: &str = "from typing import Annotated\n\nfrom pydantic import Field\n\nTags = Annotated[list[str], Field(max_length=3)]\n";
    const MODEL: &str = "from pydantic import BaseModel\n\nfrom pkg.tags_alias import Tags\n\n\nclass Request(BaseModel):\n    tags: Tags\n";
    const USE: &str = "import sqlite3\n\nfrom pkg.tags_model import Request\n\n\ndef run(req: Request, conn: sqlite3.Connection):\n    for t in req.tags:\n        conn.execute(\"SELECT ?\", (t,))\n";
    const EXACT: &[(&str, &str)] = &[("pkg/tags_use.py", "EFF103")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/tags_use.py", "EFF103 [heuristic]")];
    vec![
        Step::new(
            "a loop over a field whose alias holds a string as metadata",
            vec![
                Action::Create("pkg/tags_alias.py", ALIAS.to_owned()),
                Action::Create("pkg/tags_model.py", MODEL.to_owned()),
                Action::Create("pkg/tags_use.py", USE.to_owned()),
            ],
        )
        .present(EXACT)
        .absent(HEURISTIC),
        Step::new(
            "the alias's metadata caps the list at three items",
            vec![save("pkg/tags_alias.py", CAPPED)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "the alias holds a string again",
            vec![save("pkg/tags_alias.py", ALIAS)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
        Step::new("the cap is back", vec![save("pkg/tags_alias.py", CAPPED)])
            .present(HEURISTIC)
            .absent(EXACT),
    ]
}

/// A loop over what a function of another module returns of its argument's items steps through
/// the argument's (`ReturnFact::passed`): the report is exact while the function returns them.
fn steps_passed_items() -> Vec<Step> {
    const EXACT: &[(&str, &str)] = &[("pkg/passed_use.py", "EFF103")];
    const HEURISTIC: &[(&str, &str)] = &[("pkg/passed_use.py", "EFF103 [heuristic]")];
    vec![
        Step::new(
            "the function returns a constant list",
            vec![save("pkg/passed_defs.py", PASSED_DEFS_FIXED)],
        )
        .present(HEURISTIC)
        .absent(EXACT),
        Step::new(
            "it returns its argument's items again",
            vec![save("pkg/passed_defs.py", PASSED_DEFS)],
        )
        .present(EXACT)
        .absent(HEURISTIC),
    ]
}

/// A global's and an attribute's type is what every store of it binds: a store of another class
/// in another function of the module, in a third module, in a subclass or a mixin of it in
/// another file, or through a parameter of the class makes the calls on it unresolved, which the
/// language server sees in every reader; so does a store of another class into a global that
/// the stores of another global read. A global annotated with the class of a connection is the
/// connection the store opens: in memory, its reader in another module does not wait.
fn steps_store_types() -> Vec<Step> {
    const READERS: &[(&str, &str)] = &[("pkg/st_client.py", "EFF101"), ("pkg/st_use.py", "EFF101")];
    const HOLDER: &[(&str, &str)] = &[("pkg/st_holder.py", "EFF101")];
    const ACTIVE: &[(&str, &str)] = &[("pkg/st_active.py", "EFF101")];
    const ATTR_ACTIVE: &[(&str, &str)] = &[("pkg/st_attr_active.py", "EFF101")];
    const COPY_OWNER: &[(&str, &str)] = &[("pkg/st_copy_owner.py", "EFF101")];
    const STAR: &[(&str, &str)] = &[("pkg/st_star.py", "EFF101")];
    const LITE: &[(&str, &str)] = &[("pkg/st_lite_use.py", "EFF101")];
    const CONN: &[(&str, &str)] = &[("pkg/st_conn_use.py", "EFF101")];
    vec![
        Step::new(
            "another function rebinds the global to an async client",
            vec![save("pkg/st_client.py", ST_CLIENT_REBOUND)],
        )
        .absent(READERS),
        Step::new(
            "the function stops rebinding it",
            vec![save("pkg/st_client.py", ST_CLIENT)],
        )
        .present(READERS),
        Step::new(
            "a third module stores an async client into the global",
            vec![save("pkg/st_rebind.py", ST_REBIND_STORES)],
        )
        .absent(READERS),
        Step::new(
            "the third module stores a client of the same class",
            vec![save("pkg/st_rebind.py", ST_REBIND_SAME)],
        )
        .present(READERS),
        Step::new(
            "the third module stores an async client again",
            vec![save("pkg/st_rebind.py", ST_REBIND_STORES)],
        )
        .absent(READERS),
        Step::new(
            "the third module stops storing into it",
            vec![save("pkg/st_rebind.py", ST_REBIND)],
        )
        .present(READERS),
        Step::new(
            "a subclass in another file stores an async client into the attribute",
            vec![save("pkg/st_child.py", ST_CHILD_SWAPPING)],
        )
        .absent(HOLDER),
        Step::new(
            "the subclass goes away",
            vec![save("pkg/st_child.py", ST_CHILD)],
        )
        .present(HOLDER),
        Step::new(
            "the subclass swaps the client again",
            vec![save("pkg/st_child.py", ST_CHILD_SWAPPING)],
        )
        .absent(HOLDER),
        // The hierarchy stays: only what the subclass stores changes.
        Step::new(
            "the subclass stores a client of the same class",
            vec![save("pkg/st_child.py", ST_CHILD_SAME)],
        )
        .present(HOLDER),
        Step::new(
            "the subclass stores an attribute heki cannot name",
            vec![save("pkg/st_child.py", ST_CHILD_ANY)],
        )
        .absent(HOLDER),
        Step::new(
            "the subclass stores a client of the same class again",
            vec![save("pkg/st_child.py", ST_CHILD_SAME)],
        )
        .present(HOLDER),
        Step::new(
            "the subclass takes a mixin from a third file",
            vec![save("pkg/st_child.py", ST_CHILD_MIXED)],
        )
        .present(HOLDER),
        Step::new(
            "the mixin stores an async client into the attribute",
            vec![save("pkg/st_mixin.py", ST_MIXIN_SWAPPING)],
        )
        .absent(HOLDER),
        Step::new(
            "the mixin stops storing",
            vec![save("pkg/st_mixin.py", ST_MIXIN)],
        )
        .present(HOLDER),
        Step::new(
            "a function stores an async client through a parameter of the class",
            vec![save("pkg/st_child.py", ST_CHILD_PARAM)],
        )
        .absent(HOLDER),
        Step::new(
            "the function goes away",
            vec![save("pkg/st_child.py", ST_CHILD)],
        )
        .present(HOLDER),
        Step::new(
            "another module stores an async client into the global the store reads",
            vec![save("pkg/st_active_stores.py", ST_ACTIVE_STORES_CLIENT)],
        )
        .absent(ACTIVE),
        Step::new(
            "it stores into another global",
            vec![save("pkg/st_active_stores.py", ST_ACTIVE_STORES_OTHER)],
        )
        .present(ACTIVE),
        Step::new(
            "it stores into the read global again",
            vec![save("pkg/st_active_stores.py", ST_ACTIVE_STORES_CLIENT)],
        )
        .absent(ACTIVE),
        Step::new(
            "it stops storing",
            vec![save("pkg/st_active_stores.py", ST_ACTIVE_STORES)],
        )
        .present(ACTIVE),
        Step::new(
            "another module stores an async client into the attribute the store reads",
            vec![save("pkg/st_attr_stores.py", ST_ATTR_STORES_CLIENT)],
        )
        .absent(ATTR_ACTIVE),
        Step::new(
            "it stores into another attribute",
            vec![save("pkg/st_attr_stores.py", ST_ATTR_STORES_OTHER)],
        )
        .present(ATTR_ACTIVE),
        Step::new(
            "it stores into the read attribute again",
            vec![save("pkg/st_attr_stores.py", ST_ATTR_STORES_CLIENT)],
        )
        .absent(ATTR_ACTIVE),
        Step::new(
            "it stops storing into the attribute",
            vec![save("pkg/st_attr_stores.py", ST_ATTR_STORES)],
        )
        .present(ATTR_ACTIVE),
        Step::new(
            "a third module subclasses the class whose attribute another module copies",
            vec![save("pkg/st_copy_sub.py", ST_COPY_SUB_CLASS)],
        )
        .absent(COPY_OWNER),
        Step::new(
            "it stops subclassing the class",
            vec![save("pkg/st_copy_sub.py", ST_COPY_SUB)],
        )
        .present(COPY_OWNER),
        Step::new(
            "a class of another module stores an async client through an instance it keeps",
            vec![save("pkg/st_keeper.py", ST_KEEPER_ATTR)],
        )
        .absent(HOLDER),
        Step::new(
            "the module keeps the instance in a global instead",
            vec![save("pkg/st_keeper.py", ST_KEEPER_GLOBAL)],
        )
        .absent(HOLDER),
        Step::new(
            "the module stops keeping it",
            vec![save("pkg/st_keeper.py", ST_KEEPER)],
        )
        .present(HOLDER),
        Step::new(
            "the star-imported module appends the global's name to its `__all__`",
            vec![save("pkg/st_exporting.py", ST_EXPORTING_APPENDED)],
        )
        .absent(STAR),
        Step::new(
            "it stops appending",
            vec![save("pkg/st_exporting.py", ST_EXPORTING)],
        )
        .present(STAR),
        Step::new(
            "the annotated global's connection is opened in memory",
            vec![save("pkg/st_lite.py", ST_LITE_IN_MEMORY)],
        )
        .absent(LITE),
        Step::new(
            "it is opened on a file again",
            vec![save("pkg/st_lite.py", ST_LITE)],
        )
        .present(LITE),
        Step::new(
            "the method storing the attribute stores an async client",
            vec![save("pkg/st_conn.py", ST_CONN_ASYNC)],
        )
        .absent(CONN),
        Step::new(
            "it stores a blocking client again",
            vec![save("pkg/st_conn.py", ST_CONN)],
        )
        .present(CONN),
    ]
}

/// `report-unused-suppressions`: a suppression of `EFF101` in a caller's file still matches the
/// report when a subclass in another file makes it heuristic, and turns unused, and back, as the
/// base class in a third file stops and starts blocking (`unused-suppression` follows the reports
/// of other files' changes, as the reports it judges do).
fn steps_unused_suppressions() -> Vec<Step> {
    let reporting = CONFIG.replacen(
        "[tool.heki.lint]\n",
        "[tool.heki.lint]\nreport-unused-suppressions = true\n",
        1,
    );
    let suppressed = EXACT_USE.replace(
        "b.fetch(\"u\")\n",
        "b.fetch(\"u\")  # heki: ignore[EFF101]\n",
    );
    vec![
        Step::new(
            "a suppression of `EFF101` on its line suppresses its report",
            vec![
                Action::Configure(reporting),
                save("pkg/exact_use.py", &suppressed),
            ],
        )
        .absent(&[
            ("pkg/exact_use.py", "EFF101"),
            ("pkg/exact_use.py", "unused-suppression"),
        ]),
        Step::new(
            "a subclass in another file overrides the method without blocking: the report is \
             heuristic, under the code the suppression names",
            vec![save("pkg/exact_sub.py", EXACT_SUB_OVERRIDING)],
        )
        .absent(&[
            ("pkg/exact_use.py", "EFF101"),
            ("pkg/exact_use.py", "EFF101 [heuristic]"),
            ("pkg/exact_use.py", "unused-suppression"),
        ]),
        Step::new(
            "the base's method stops blocking: the suppression is unused",
            vec![save("pkg/exact_base.py", EXACT_BASE_QUIET)],
        )
        .present(&[("pkg/exact_use.py", "unused-suppression")]),
        Step::new(
            "the base blocks again: the suppression is used again",
            vec![save("pkg/exact_base.py", EXACT_BASE)],
        )
        .absent(&[
            ("pkg/exact_use.py", "EFF101 [heuristic]"),
            ("pkg/exact_use.py", "unused-suppression"),
        ]),
    ]
}

/// A module with a `# type: ignore[import-untyped]` in `load`.
const INL_IO: &str = "import json\n\n\ndef load(path):\n    import yaml  # type: ignore[import-untyped]\n    return yaml\n\n\ndef save(path):\n    return json\n";
const INL_IO_MOVED: &str = "import json\n\n\ndef load(path):\n    import yaml\n    return yaml\n\n\ndef save(path):\n    import yaml  # type: ignore[import-untyped]\n    return json\n";
/// A module whose module-level range ends before `build`.
const INL_RANGE: &str = "import json\n# ruff: disable[E402]\nimport os\n# ruff: enable[E402]\n\n\ndef build():\n    return os, json\n";

/// `inline-suppressions = "report"`: a comment that suppresses a heki rule is a report of its own,
/// and the report it hides stays hidden. Then a table that denies every tool's comments and
/// allows `import-untyped` in one function: a type checker's comment is reported only outside
/// it, as it moves and as the function is renamed. Then linters allowed in a module body: a
/// range that ends before a function is allowed, and reported while it reaches the function.
fn steps_inline_suppressions() -> Vec<Step> {
    let reporting = CONFIG.replacen(
        "[tool.heki.lint]\n",
        "[tool.heki.lint]\ninline-suppressions = \"report\"\n",
        1,
    );
    let denying = format!(
        "{CONFIG}\n[tool.heki.lint.inline-suppressions]\ndeny = \"all\"\n\n[[tool.heki.lint.inline-suppressions.allow]]\nscopes = [\"pkg.inl_io.load\"]\ntools = [\"type-checkers\"]\ncodes = [\"import-untyped\"]\n"
    );
    let ranged = format!(
        "{CONFIG}\n[tool.heki.lint.inline-suppressions]\ndeny = [\"linters\"]\n\n[[tool.heki.lint.inline-suppressions.allow]]\nscopes = [\"pkg.inl_range.<module>\"]\ntools = [\"linters\"]\n"
    );
    let suppressed = EXACT_USE.replace("b.fetch(\"u\")\n", "b.fetch(\"u\")  # noqa: EFF101\n");
    vec![
        Step::new(
            "a `noqa` that names `EFF101` is reported, and its report stays hidden",
            vec![
                Action::Configure(reporting),
                save("pkg/exact_use.py", &suppressed),
            ],
        )
        .present(&[("pkg/exact_use.py", "inline-suppression")])
        .absent(&[("pkg/exact_use.py", "EFF101")]),
        Step::new(
            "without the comment, the report shows",
            vec![save("pkg/exact_use.py", EXACT_USE)],
        )
        .present(&[("pkg/exact_use.py", "EFF101")])
        .absent(&[("pkg/exact_use.py", "inline-suppression")]),
        Step::new(
            "a table denies every comment but `import-untyped` in `load`, where the comment is",
            vec![
                Action::Configure(denying),
                Action::Create("pkg/inl_io.py", INL_IO.to_owned()),
            ],
        )
        .absent(&[("pkg/inl_io.py", "inline-suppression")]),
        Step::new(
            "the comment moves to another function",
            vec![save("pkg/inl_io.py", INL_IO_MOVED)],
        )
        .present(&[("pkg/inl_io.py", "inline-suppression")]),
        Step::new(
            "it is back in the function, which is renamed",
            vec![save(
                "pkg/inl_io.py",
                &INL_IO.replace("def load", "def read"),
            )],
        )
        .present(&[("pkg/inl_io.py", "inline-suppression")]),
        Step::new(
            "the function has its name again",
            vec![save("pkg/inl_io.py", INL_IO)],
        )
        .absent(&[("pkg/inl_io.py", "inline-suppression")]),
        Step::new(
            "linters are allowed in a module body, where a range ends before the function",
            vec![
                Action::Configure(ranged),
                Action::Create("pkg/inl_range.py", INL_RANGE.to_owned()),
            ],
        )
        .absent(&[("pkg/inl_range.py", "inline-suppression")]),
        Step::new(
            "the range loses its end and reaches the function",
            vec![save(
                "pkg/inl_range.py",
                &INL_RANGE.replace("# ruff: enable[E402]\n", ""),
            )],
        )
        .present(&[("pkg/inl_range.py", "inline-suppression")]),
        Step::new(
            "the range ends again",
            vec![save("pkg/inl_range.py", INL_RANGE)],
        )
        .absent(&[("pkg/inl_range.py", "inline-suppression")]),
    ]
}

/// A catalog argument read from an imported constant (`ModuleDecls::literal_constants`): a sleep
/// of no time is no wait, one of a second is, and so is one of a constant another module rebinds.
/// A constant computed from another holds its value too (`heki_ir::ModuleConstants`).
fn steps_imported_constants() -> Vec<Step> {
    vec![
        Step::new(
            "the imported constant becomes a wait",
            vec![save("pkg/lc_settings.py", LC_SETTINGS_WAIT)],
        )
        .present(&[("pkg/lc_use.py", "EFF101")]),
        Step::new(
            "it becomes no time computed from another constant",
            vec![save("pkg/lc_settings.py", LC_SETTINGS_COMPUTED)],
        )
        .absent(&[("pkg/lc_use.py", "EFF101")]),
        Step::new(
            "it becomes a wait again",
            vec![save("pkg/lc_settings.py", LC_SETTINGS_WAIT)],
        )
        .present(&[("pkg/lc_use.py", "EFF101")]),
        Step::new(
            "it becomes no time again",
            vec![save("pkg/lc_settings.py", LC_SETTINGS)],
        )
        .absent(&[("pkg/lc_use.py", "EFF101")]),
        Step::new(
            "a third module starts rebinding it",
            vec![save("pkg/lc_rebind.py", LC_REBIND_STORES)],
        )
        .present(&[("pkg/lc_use.py", "EFF101")]),
        Step::new(
            "the third module stops rebinding it",
            vec![save("pkg/lc_rebind.py", LC_REBIND)],
        )
        .absent(&[("pkg/lc_use.py", "EFF101")]),
    ]
}

/// A helper of another module stops comparing its parameter with the literal the `async def`
/// passes before its wait, and compares it again (`GuardTest::Equals`).
fn steps_equality_guards() -> Vec<Step> {
    vec![
        Step::new(
            "the helper waits for every literal",
            vec![save("pkg/eq_engines.py", EQ_ENGINES_ALWAYS)],
        )
        .present(&[("pkg/eq_use.py", "EFF101")]),
        Step::new(
            "it returns early for the literal passed again",
            vec![save("pkg/eq_engines.py", EQ_ENGINES)],
        )
        .absent(&[("pkg/eq_use.py", "EFF101")]),
    ]
}

/// Looking up a method raises nothing only when no class the value may be runs code on the read
/// (`ProjectDecls::method_read_runs_no_code`): a subclass in another module shadowing the method
/// with a getter, or defining `__getattribute__`, puts an exception edge before the wait.
fn steps_method_lookups() -> Vec<Step> {
    vec![
        Step::new(
            "a subclass in another module shadows the method with a getter",
            vec![Action::Create(
                "pkg/ml_shadow.py",
                ML_SHADOW_GETTER.to_owned(),
            )],
        )
        .present(&[("pkg/ml_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/ml_use.py", "EFF101")]),
        Step::new(
            "the subclass overrides it with a method",
            vec![save("pkg/ml_shadow.py", ML_SHADOW_METHOD)],
        )
        .present(&[("pkg/ml_use.py", "EFF101")])
        .absent(&[("pkg/ml_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the subclass defines `__getattribute__`",
            vec![save("pkg/ml_shadow.py", ML_SHADOW_HOOKED)],
        )
        .present(&[("pkg/ml_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/ml_use.py", "EFF101")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/ml_shadow.py")],
        )
        .present(&[("pkg/ml_use.py", "EFF101")])
        .absent(&[("pkg/ml_use.py", "EFF101 [heuristic]")]),
    ]
}

const XN_BASE: &str = "class Root:\n    pass\n";
const XN_BASE_NEW: &str =
    "class Root:\n    def __new__(cls):\n        return object.__new__(cls)\n";
const XN_CORE: &str = "from pkg.xn_base import Root\n\n\nclass Notes(Root):\n    def preview(self) -> int:\n        return 1\n\n\ndef prepare(notes: Notes) -> int:\n    return notes.preview()\n";
const XN_EXACT: &str = "from pkg.xn_core import Notes, prepare\n\n\nasync def concrete() -> int:\n    return prepare(Notes())\n";
const XN_OPEN: &str = "from pkg.xn_core import Notes, prepare\n\n\nasync def from_argument(notes: Notes) -> int:\n    return prepare(notes)\n";
const XN_GATE: &str = "import time\n\nfrom pkg.xn_core import Notes, prepare\n\n\nclass Gate(Notes):\n    def preview(self) -> int:\n        time.sleep(1)\n        return 1\n\n\nasync def gated() -> int:\n    return prepare(Gate())\n";
const XN_HUB: &str = "from pkg.xn_core import Notes, prepare\n";
const XN_HUB_REBOUND: &str = "from pkg.xn_core import Notes, prepare\nfrom pkg.xn_gate import Gate\n\n\ndef use_gate() -> None:\n    global Notes\n    Notes = Gate\n";
const XN_VIA: &str = "from pkg import xn_hub\n\n\nasync def via_hub() -> int:\n    return xn_hub.prepare(xn_hub.Notes())\n";
const XN_PATCH: &str = "from pkg.xn_base import Root\n\n\ndef make(cls: type) -> object:\n    return object.__new__(cls)\n\n\nRoot.__new__ = staticmethod(make)\n";
const XN_MODELS: &str = "from django.db import models\n\n\nclass Stream(models.Model):\n    pass\n";
const XN_ROWS: &str = "from pkg.xn_models import Stream\n\n\ndef per_item(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.count()\n";
const XN_INSTALL: &str = "from pkg.xn_models import Stream\n\n\ndef install(name: str, value: object) -> None:\n    setattr(Stream, name, value)\n";

const SO_BASE: &str = "class Base:\n    def run(self, key):\n        return self._load(key)\n\n    def _load(self, key):\n        return key\n";
const SO_DEEP: &str = "from pkg.so_base import Base\n\n\nclass Deep(Base):\n    def _load(self, key):\n        return self._load(key[1:]) if key else key\n";
const SO_PLAIN: &str = "from pkg.so_base import Base\n\n\nclass Plain(Base):\n    def go(self, key):\n        try:\n            return self.run(key)\n        except RecursionError:\n            return None\n";
const SO_SUB: &str = "from pkg.so_plain import Plain\n\n\nclass Sub(Plain):\n    def _load(self, key):\n        return self._load(key[1:]) if key else key\n";
const SO_LOOP: &str = "from pkg.so_base import Base\n\n\nclass Loop(Base):\n    def _load(self, key):\n        return self.run(key[1:]) if key else key\n";
const SO_SUB_LOOP: &str = "from pkg.so_plain import Plain\n\n\nclass SubLoop(Plain):\n    def _load(self, key):\n        return self.run(key[1:]) if key else key\n";

/// A base method calling a method on `self` reaches each subclass's override of it, and a call
/// cycle only one subclass's override closes reaches the callers whose receiver can be that
/// subclass (`EffectSummary::provided`). A subclass of the caller's class added in another
/// module closes a second cycle: the base method still reaches a cycle, by another way, and the
/// caller now reaches it. An override calling the base method back puts the base method on a
/// cycle only for a receiver of that subclass (`ProvidedWay::on_call_cycle`).
fn steps_override_cycles() -> Vec<Step> {
    vec![
        Step::new(
            "a base method reaches a cycle only through another subclass's override",
            vec![
                Action::Create("pkg/so_base.py", SO_BASE.to_owned()),
                Action::Create("pkg/so_deep.py", SO_DEEP.to_owned()),
                Action::Create("pkg/so_plain.py", SO_PLAIN.to_owned()),
            ],
        )
        .absent(&[("pkg/so_plain.py", "EFF114")]),
        Step::new(
            "a subclass of the caller's class in another module overrides it with a recursion",
            vec![Action::Create("pkg/so_sub.py", SO_SUB.to_owned())],
        )
        .present(&[("pkg/so_plain.py", "EFF114")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/so_sub.py")],
        )
        .absent(&[("pkg/so_plain.py", "EFF114")]),
        Step::new(
            "another subclass's override calls the base method back",
            vec![Action::Create("pkg/so_loop.py", SO_LOOP.to_owned())],
        )
        .absent(&[("pkg/so_plain.py", "EFF114")]),
        Step::new(
            "a subclass of the caller's class calls the base method back",
            vec![Action::Create("pkg/so_sub_loop.py", SO_SUB_LOOP.to_owned())],
        )
        .present(&[("pkg/so_plain.py", "EFF114")]),
        Step::new(
            "the subclass calling the base method back is deleted",
            vec![Action::Delete("pkg/so_sub_loop.py")],
        )
        .absent(&[("pkg/so_plain.py", "EFF114")]),
    ]
}

/// A subclass in another module overriding a method a helper calls on its parameter: a caller
/// passing an instance of exactly the base class runs only the base's implementation, a caller
/// passing its own parameter or an instance of the subclass may run the subclass's
/// (`EffectSummary::provided`), as the subclass is added and removed. A `__new__` added
/// to a base in a third module, in its body or by a store on the class object, makes the
/// construction no exact instance, and so does a module the class is read through binding the
/// name again; a test module's store of `__new__` does so for test modules alone. A store under a
/// name heki cannot read on a model's class object makes its manager's queries unknown.
fn steps_exact_instances() -> Vec<Step> {
    vec![
        Step::new(
            "a helper calls a method on its parameter, called with an exact instance and with a parameter",
            vec![
                Action::Create("pkg/xn_base.py", XN_BASE.to_owned()),
                Action::Create("pkg/xn_core.py", XN_CORE.to_owned()),
                Action::Create("pkg/xn_exact.py", XN_EXACT.to_owned()),
                Action::Create("pkg/xn_open.py", XN_OPEN.to_owned()),
            ],
        )
        .absent(&[
            ("pkg/xn_exact.py", "EFF101 [heuristic]"),
            ("pkg/xn_open.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "a subclass in another module overrides the method with a blocking one",
            vec![Action::Create("pkg/xn_gate.py", XN_GATE.to_owned())],
        )
        .present(&[
            ("pkg/xn_open.py", "EFF101 [heuristic]"),
            ("pkg/xn_gate.py", "EFF101 [heuristic]"),
        ])
        .absent(&[
            ("pkg/xn_exact.py", "EFF101 [heuristic]"),
            ("pkg/xn_exact.py", "EFF101"),
        ]),
        Step::new(
            "the base of the class defines `__new__`",
            vec![save("pkg/xn_base.py", XN_BASE_NEW)],
        )
        .present(&[
            ("pkg/xn_exact.py", "EFF101 [heuristic]"),
            ("pkg/xn_open.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the base defines no `__new__` again",
            vec![save("pkg/xn_base.py", XN_BASE)],
        )
        .present(&[("pkg/xn_open.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/xn_exact.py", "EFF101 [heuristic]")]),
        Step::new(
            "another module stores a `__new__` on the base",
            vec![Action::Create("pkg/xn_patch.py", XN_PATCH.to_owned())],
        )
        .present(&[("pkg/xn_exact.py", "EFF101 [heuristic]")]),
        Step::new(
            "the module storing the `__new__` is deleted",
            vec![Action::Delete("pkg/xn_patch.py")],
        )
        .absent(&[("pkg/xn_exact.py", "EFF101 [heuristic]")]),
        Step::new(
            "a test module stores the `__new__` on the base",
            vec![Action::Create("tests/xn_patch.py", XN_PATCH.to_owned())],
        )
        .absent(&[("pkg/xn_exact.py", "EFF101 [heuristic]")]),
        Step::new(
            "the test module storing the `__new__` is deleted",
            vec![Action::Delete("tests/xn_patch.py")],
        )
        .absent(&[("pkg/xn_exact.py", "EFF101 [heuristic]")]),
        Step::new(
            "a model's manager is queried once per item",
            vec![
                Action::Create("pkg/xn_models.py", XN_MODELS.to_owned()),
                Action::Create("pkg/xn_rows.py", XN_ROWS.to_owned()),
            ],
        )
        .present(&[("pkg/xn_rows.py", "EFF103")]),
        Step::new(
            "another module stores on the model under a name heki cannot read",
            vec![Action::Create("pkg/xn_install.py", XN_INSTALL.to_owned())],
        )
        .absent(&[("pkg/xn_rows.py", "EFF103")]),
        Step::new(
            "the store moves to a test module",
            vec![
                Action::Delete("pkg/xn_install.py"),
                Action::Create("tests/xn_install.py", XN_INSTALL.to_owned()),
            ],
        )
        .present(&[("pkg/xn_rows.py", "EFF103")]),
        Step::new(
            "the test module is deleted",
            vec![Action::Delete("tests/xn_install.py")],
        )
        .present(&[("pkg/xn_rows.py", "EFF103")]),
        Step::new(
            "the class is constructed through a module re-exporting it",
            vec![
                Action::Create("pkg/xn_hub.py", XN_HUB.to_owned()),
                Action::Create("pkg/xn_via.py", XN_VIA.to_owned()),
            ],
        )
        .absent(&[("pkg/xn_via.py", "EFF101 [heuristic]")]),
        Step::new(
            "the re-exporting module binds the name to the subclass in a function",
            vec![save("pkg/xn_hub.py", XN_HUB_REBOUND)],
        )
        .present(&[("pkg/xn_via.py", "EFF101 [heuristic]")]),
        Step::new(
            "the re-exporting module binds the name no more",
            vec![save("pkg/xn_hub.py", XN_HUB)],
        )
        .absent(&[("pkg/xn_via.py", "EFF101 [heuristic]")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/xn_gate.py")],
        )
        .absent(&[
            ("pkg/xn_exact.py", "EFF101 [heuristic]"),
            ("pkg/xn_open.py", "EFF101 [heuristic]"),
            ("pkg/xn_via.py", "EFF101 [heuristic]"),
        ]),
    ]
}

const IJ_CLIENTS: &str = "import time\n\n\nclass Client:\n    def send(self):\n        return 1\n\n\nclass Blocking(Client):\n    def send(self):\n        time.sleep(1)\n\n\nclass Quiet(Client):\n    def send(self):\n        return 2\n";
const IJ_HOLDER: &str = "from pkg.ij_clients import Client\n\n\nclass Holder:\n    def __init__(self, client: Client):\n        self.client = client\n\n    def send(self):\n        return self.client.send()\n";
const IJ_MAKE: &str = "from pkg.ij_clients import Quiet\nfrom pkg.ij_holder import Holder\n\nHOLDER = Holder(Quiet())\n";
const IJ_MAKE_BLOCKING: &str = "from pkg.ij_clients import Blocking\nfrom pkg.ij_holder import Holder\n\nHOLDER = Holder(Blocking())\n";
const IJ_USE: &str =
    "from pkg.ij_make import HOLDER\n\n\nasync def use():\n    return HOLDER.send()\n";
const IJ_LOCAL: &str = "from pkg.ij_clients import Quiet\nfrom pkg.ij_holder import Holder\n\n\nasync def local():\n    holder = Holder(Quiet())\n    return holder.send()\n";
const IJ_RESET: &str = "from pkg.ij_clients import Blocking\nfrom pkg.ij_holder import Holder\n\n\ndef reset(holder: Holder):\n    holder.client = Blocking()\n";

/// A receiver a constructor injects (`self.client = client`) runs only the implementation of
/// the class the construction passed: the construction site in another module changes what a
/// caller of the holder's method reaches, and a store of the attribute in another module makes
/// the attribute hold more than the construction passed.
fn steps_injected_receivers() -> Vec<Step> {
    const BLOCKING: &str = "EFF101 [heuristic]";
    vec![
        Step::new(
            "a holder constructed with a quiet client in another module",
            vec![
                Action::Create("pkg/ij_clients.py", IJ_CLIENTS.to_owned()),
                Action::Create("pkg/ij_holder.py", IJ_HOLDER.to_owned()),
                Action::Create("pkg/ij_make.py", IJ_MAKE.to_owned()),
                Action::Create("pkg/ij_use.py", IJ_USE.to_owned()),
                Action::Create("pkg/ij_local.py", IJ_LOCAL.to_owned()),
            ],
        )
        .absent(&[("pkg/ij_use.py", BLOCKING), ("pkg/ij_local.py", BLOCKING)]),
        Step::new(
            "the construction site passes the blocking client",
            vec![save("pkg/ij_make.py", IJ_MAKE_BLOCKING)],
        )
        .present(&[("pkg/ij_use.py", BLOCKING)])
        .absent(&[("pkg/ij_local.py", BLOCKING)]),
        Step::new(
            "the construction site passes the quiet client again",
            vec![save("pkg/ij_make.py", IJ_MAKE)],
        )
        .absent(&[("pkg/ij_use.py", BLOCKING)]),
        Step::new(
            "another module stores the attribute",
            vec![Action::Create("pkg/ij_reset.py", IJ_RESET.to_owned())],
        )
        .present(&[("pkg/ij_use.py", BLOCKING), ("pkg/ij_local.py", BLOCKING)]),
        Step::new(
            "the module storing the attribute is deleted",
            vec![Action::Delete("pkg/ij_reset.py")],
        )
        .absent(&[("pkg/ij_use.py", BLOCKING), ("pkg/ij_local.py", BLOCKING)]),
    ]
}

const TD_TYPES: &str = "import time\nfrom typing import TypedDict\n\n\nclass Blocking:\n    def send(self) -> None:\n        time.sleep(1)\n\n\nclass Quiet:\n    def send(self) -> None:\n        pass\n\n\nclass Payload(TypedDict):\n    client: Quiet\n";
const TD_TYPES_BLOCKING: &str = "import time\nfrom typing import TypedDict\n\n\nclass Blocking:\n    def send(self) -> None:\n        time.sleep(1)\n\n\nclass Quiet:\n    def send(self) -> None:\n        pass\n\n\nclass Payload(TypedDict):\n    client: Blocking\n";
const TD_TYPES_UNDECLARED: &str = "import time\nfrom typing import TypedDict\n\n\nclass Blocking:\n    def send(self) -> None:\n        time.sleep(1)\n\n\nclass Quiet:\n    def send(self) -> None:\n        pass\n\n\nclass Payload(TypedDict):\n    other: Blocking\n";
const TD_USE: &str = "from pkg.td_types import Payload\n\n\nasync def use(payload: Payload) -> None:\n    payload[\"client\"].send()\n";

/// A member a project class inherits from a standard-library class deriving from a builtin
/// container (`OrderedDict.move_to_end`) is the library's while no class an instance may be
/// overrides a member the library class declares: a subclass in another module gaining such an
/// override, and losing it, changes whether a caller in a third module reaches a call heki cannot
/// resolve.
fn steps_stdlib_inherited_members() -> Vec<Step> {
    const CACHE: &str = "from collections import OrderedDict\n\n\nclass Cache(OrderedDict[str, int]):\n    def touch(self, key: str) -> None:\n        self.move_to_end(key)\n";
    const SUB: &str = "from pkg.inherit_cache import Cache\n\n\nclass Sub(Cache):\n    def size(self) -> int:\n        return 0\n";
    const USE: &str = "from pkg.inherit_cache import Cache\n\n\ndef use(cache: Cache) -> None:\n    cache.touch(\"a\")\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"inherited-calls\"\nscopes = [\"pkg.inherit_use.*\"]\nforbid-writes = [\"Ledger.rows\"]\nunresolved = \"report\"\n"
    );
    let overriding = SUB.replace("def size(self) -> int:", "def __len__(self) -> int:");
    vec![
        Step::new(
            "a caller reaches a member the class inherits from `OrderedDict`",
            vec![
                Action::Configure(config),
                Action::Create("pkg/inherit_cache.py", CACHE.to_owned()),
                Action::Create("pkg/inherit_sub.py", SUB.to_owned()),
                Action::Create("pkg/inherit_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/inherit_use.py", &[]),
        Step::new(
            "a subclass in another module overrides a member `OrderedDict` declares",
            vec![save("pkg/inherit_sub.py", &overriding)],
        )
        .reported("pkg/inherit_use.py", &[(5, "EFF201")]),
        Step::new(
            "the override goes away",
            vec![save("pkg/inherit_sub.py", SUB)],
        )
        .reported("pkg/inherit_use.py", &[]),
    ]
}

/// A getter object a module constant holds (`KEY = attrgetter("flag")`) reads, where another
/// module calls it, the attributes its constant names: the names changing in the module holding
/// it changes what the caller reads, and a name heki cannot read leaves the call unresolved.
fn steps_getter_constants() -> Vec<Step> {
    const MODEL: &str = "class Node:\n    flag: bool\n    size: int\n";
    const ROW: &str = "class Row:\n    def __getitem__(self, key):\n        return key\n";
    const PAIR: &str = "from operator import attrgetter\n\nPAIR = attrgetter('fresh', 'values')\n";
    const PICK: &str = r#"from functools import cache
from pkg.getter_pair import PAIR

@cache
def shared() -> list:
    return []

class Row:
    @property
    def values(self) -> list:
        return shared()

    @property
    def fresh(self) -> list:
        return []

def update(row: Row):
    PAIR(row)[0].append(1)
"#;
    const WORKER: &str = "from concurrent.futures import ThreadPoolExecutor\nfrom functools import cache\nfrom operator import itemgetter\nfrom pkg.getter_row import Row\n\n@cache\ndef row() -> Row:\n    return Row()\n\ndef read(pool: ThreadPoolExecutor):\n    return pool.submit(itemgetter('a'), row())\n";
    const KEYS: &str = "from operator import attrgetter\n\nKEY = attrgetter(\"flag\")\n";
    const HOLDER: &str = r#"from functools import cached_property
from types import SimpleNamespace
from pkg import getter_keys

class Holder:
    def __init__(self, raw: int):
        self.raw = raw

    @cached_property
    def features(self):
        return self.raw * 2

    def update(self, raw: int, node: SimpleNamespace):
        self.raw = raw
        return getter_keys.KEY(node)
"#;
    const USE: &str = "from pkg.getter_keys import KEY\nfrom pkg.getter_model import Node\n\n\ndef use(node: Node) -> object:\n    return KEY(node)\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"getters\"\nscopes = [\"pkg.getter_use.*\"]\nforbid-reads = [\"pkg.getter_model.Node.size\"]\nunresolved = \"report\"\n"
    );
    let size = KEYS.replace("\"flag\"", "\"size\"");
    let computed = KEYS
        .replace("from operator", "import os\nfrom operator")
        .replace("\"flag\"", "os.environ[\"NAME\"]");
    vec![
        Step::new(
            "a caller calls a getter of an attribute the boundary allows",
            vec![
                Action::Configure(config),
                Action::Create("pkg/getter_model.py", MODEL.to_owned()),
                Action::Create("pkg/getter_keys.py", KEYS.to_owned()),
                Action::Create("pkg/getter_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/getter_use.py", &[]),
        Step::new(
            "the getter comes to name a forbidden attribute",
            vec![save("pkg/getter_keys.py", &size)],
        )
        .reported("pkg/getter_use.py", &[(6, "EFF201")]),
        Step::new(
            "it names the allowed attribute again",
            vec![save("pkg/getter_keys.py", KEYS)],
        )
        .reported("pkg/getter_use.py", &[]),
        Step::new(
            "it comes to name an attribute heki cannot read",
            vec![save("pkg/getter_keys.py", &computed)],
        )
        .reported("pkg/getter_use.py", &[(6, "EFF201")]),
        Step::new(
            "it names the allowed attribute once more",
            vec![save("pkg/getter_keys.py", KEYS)],
        )
        .reported("pkg/getter_use.py", &[]),
        Step::new(
            "a getter held on a module reads one plain field after the write",
            vec![Action::Create("pkg/getter_holder.py", HOLDER.to_owned())],
        )
        .present(&[("pkg/getter_holder.py", "MUT101")]),
        Step::new(
            "a dotted path may run code on the second receiver and changes the certainty",
            vec![save(
                "pkg/getter_keys.py",
                &KEYS.replace("flag", "owner.flag"),
            )],
        )
        .present(&[("pkg/getter_holder.py", "MUT101")]),
        Step::new(
            "the caller knows the member getter reads only the first receiver again",
            vec![save("pkg/getter_keys.py", KEYS)],
        )
        .present(&[("pkg/getter_holder.py", "MUT101")]),
        Step::new(
            "an offloaded getter reads a cached row",
            vec![
                Action::Create("pkg/getter_row.py", ROW.to_owned()),
                Action::Create("pkg/getter_worker.py", WORKER.to_owned()),
            ],
        )
        .reported("pkg/getter_worker.py", &[]),
        Step::new(
            "the subscript starts changing the cached row",
            vec![save(
                "pkg/getter_row.py",
                &ROW.replace("return key", "self.last = key\n        return key"),
            )],
        )
        .reported("pkg/getter_worker.py", &[(11, "MUT114")]),
        Step::new(
            "the subscript stops changing the cached row",
            vec![save("pkg/getter_row.py", ROW)],
        )
        .reported("pkg/getter_worker.py", &[]),
        Step::new(
            "a caller changes the fresh member of a getter tuple",
            vec![
                Action::Create("pkg/getter_pair.py", PAIR.to_owned()),
                Action::Create("pkg/getter_pick.py", PICK.to_owned()),
            ],
        )
        .reported("pkg/getter_pick.py", &[]),
        Step::new(
            "the cached list moves to the position the caller changes",
            vec![save(
                "pkg/getter_pair.py",
                &PAIR.replace("'fresh', 'values'", "'values', 'fresh'"),
            )],
        )
        .present(&[("pkg/getter_pick.py", "MUT114")]),
        Step::new(
            "the getter selects the fresh list first again",
            vec![save("pkg/getter_pair.py", PAIR)],
        )
        .reported("pkg/getter_pick.py", &[]),
    ]
}

/// A cached property below a plain field is held on an existing object. An
/// edit can make the intermediate field a property that returns a fresh one.
fn steps_getter_receivers() -> Vec<Step> {
    const STORED: &str = r#"from functools import cached_property
import requests

class Holder:
    items: list

    @cached_property
    def client(self):
        return requests.Session()

class Row:
    inner: Holder

class Root:
    @cached_property
    def row(self) -> Row:
        return Row()
"#;
    const USE: &str = r#"from operator import attrgetter
from pkg.getter_row import Root, Row

def read(rows: list[Row]):
    return list(map(attrgetter("inner.client"), rows))

def add(root: Root):
    attrgetter("row.inner.items")(root).append(1)

def add_selected(root: Root):
    attrgetter("row", "row.inner.items")(root)[1].append(1)
"#;
    let computed = STORED.replace(
        "inner: Holder",
        "@property\n    def inner(self) -> Holder:\n        return Holder()",
    );
    vec![
        Step::new(
            "the dotted getter reads a plain field",
            vec![
                Action::Configure(format!(
                    "{CONFIG}\n[[tool.heki.readonly-returns]]\nname = \"rows\"\nproducers = [\"pkg.getter_row.Root.row\"]\ndeep = true\n"
                )),
                Action::Create("pkg/getter_row.py", STORED.to_owned()),
                Action::Create("pkg/getter_map.py", USE.to_owned()),
            ],
        )
        .reported("pkg/getter_map.py", &[(8, "MUT202"), (11, "MUT202")]),
        Step::new(
            "the field becomes a property that builds a holder",
            vec![save("pkg/getter_row.py", &computed)],
        )
        .reported("pkg/getter_map.py", &[(5, "EFF102")]),
        Step::new(
            "the caller reads a plain field again",
            vec![save("pkg/getter_row.py", STORED)],
        )
        .reported("pkg/getter_map.py", &[(8, "MUT202"), (11, "MUT202")]),
    ]
}

/// An item of a `TypedDict` at a constant key has the class its annotation declares, in the
/// module declaring the `TypedDict`: the annotation changing, the key going away and coming back
/// changes what a caller in another module reaches.
fn steps_typed_dict_items() -> Vec<Step> {
    const BLOCKING: &str = "EFF101";
    vec![
        Step::new(
            "an item declared as a quiet class, read in another module",
            vec![
                Action::Create("pkg/td_types.py", TD_TYPES.to_owned()),
                Action::Create("pkg/td_use.py", TD_USE.to_owned()),
            ],
        )
        .absent(&[("pkg/td_use.py", BLOCKING)]),
        Step::new(
            "the item is declared as the blocking class",
            vec![save("pkg/td_types.py", TD_TYPES_BLOCKING)],
        )
        .present(&[("pkg/td_use.py", BLOCKING)]),
        Step::new(
            "the class no longer declares the key",
            vec![save("pkg/td_types.py", TD_TYPES_UNDECLARED)],
        )
        .absent(&[("pkg/td_use.py", BLOCKING)]),
        Step::new(
            "the key is declared as the blocking class again",
            vec![save("pkg/td_types.py", TD_TYPES_BLOCKING)],
        )
        .present(&[("pkg/td_use.py", BLOCKING)]),
        Step::new(
            "the item is declared as the quiet class again",
            vec![save("pkg/td_types.py", TD_TYPES)],
        )
        .absent(&[("pkg/td_use.py", BLOCKING)]),
    ]
}

const PV: &str = "class Pv:\n    def __run(self) -> int:\n        return 1\n\n    def go(self) -> int:\n        return self.__run()\n";
const PV_USE: &str = "from pkg.pv import Pv\n\n\ndef use(p: Pv) -> int:\n    return p._Pv__run()\n";
const PV_SUB: &str = "from pkg.pv import Pv\n\n\nclass Sub(Pv):\n    def __run(self) -> int:\n        return 2\n\n    def own(self) -> int:\n        return self.__run()\n\n    def peek(self) -> int:\n        return self._Pv__run()\n";
const PV_DOC: &str = "from functools import cached_property\n\n\nclass PvDoc:\n    def __init__(self) -> None:\n        self.size = 0\n\n    @cached_property\n    def total(self) -> int:\n        return self.size + 1\n\n    def __grow(self) -> None:\n        self.size = 1\n";
const PV_SHOW: &str =
    "from pkg.pv_doc import PvDoc\n\n\ndef show(doc: PvDoc) -> int:\n    return doc.total\n";

/// A private method (`def __run`, the member `_Pv__run`) called by its mangled name from other
/// modules: the call follows the class's declarations when the method is renamed and back, and a
/// subclass's own `__run` is another method, which `self.__run` in the subclass calls. A private
/// method (`_PvDoc__grow`) that leaves a cached property stale makes its reads in another module
/// stale reads until it invalidates the property.
fn steps_private_names() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.call-owners]]\nname = \"private-run\"\ntargets = [\"pkg.pv.Pv.__run\"]\nallowed-callers = [\"pkg.pv.Pv.*\"]\n"
    );
    vec![
        Step::new(
            "a module calls a private method of a class in another module by its mangled name",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/pv.py", PV.to_owned()),
                Action::Create("pkg/pv_use.py", PV_USE.to_owned()),
            ],
        )
        .present(&[("pkg/pv_use.py", "MUT204")])
        .absent(&[("pkg/pv.py", "MUT204")]),
        Step::new(
            "the private method is renamed",
            vec![save("pkg/pv.py", &PV.replace("__run", "__walk"))],
        )
        .absent(&[("pkg/pv_use.py", "MUT204")]),
        Step::new(
            "it is named back, and a subclass in another module defines its own `__run`",
            vec![
                save("pkg/pv.py", PV),
                Action::Create("pkg/pv_sub.py", PV_SUB.to_owned()),
            ],
        )
        .present(&[("pkg/pv_use.py", "MUT204"), ("pkg/pv_sub.py", "MUT204")]),
        Step::new(
            "the subclass calls only its own `__run`",
            vec![save(
                "pkg/pv_sub.py",
                &PV_SUB.replace("self._Pv__run()", "self.__run()"),
            )],
        )
        .absent(&[("pkg/pv_sub.py", "MUT204")]),
        Step::new(
            "a private method leaves a cached property stale that another module reads",
            vec![
                Action::Create("pkg/pv_doc.py", PV_DOC.to_owned()),
                Action::Create("pkg/pv_show.py", PV_SHOW.to_owned()),
            ],
        )
        .present(&[("pkg/pv_show.py", "MUT111"), ("pkg/pv_doc.py", "MUT101")]),
        Step::new(
            "the private method invalidates the cached property",
            vec![save(
                "pkg/pv_doc.py",
                &PV_DOC.replace(
                    "self.size = 1\n",
                    "self.size = 1\n        self.__dict__.pop(\"total\", None)\n",
                ),
            )],
        )
        .absent(&[("pkg/pv_show.py", "MUT111"), ("pkg/pv_doc.py", "MUT101")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/pv_show.py"),
                Action::Delete("pkg/pv_doc.py"),
                Action::Delete("pkg/pv_sub.py"),
                Action::Delete("pkg/pv_use.py"),
                Action::Delete("pkg/pv.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

const SEL_BASE: &str = "class SelBase:\n    def __init__(self) -> None:\n        self.kept = 0\n";
const SEL_SUB: &str = "from pkg.sel_base import SelBase\n\n\nclass SelSub(SelBase):\n    def __init__(self) -> None:\n        super().__init__()\n        self.extra = 0\n\n\ndef peek(sub: SelSub) -> int:\n    return sub.extra\n";
const SEL_DEC: &str = "from pkg.sel_reg import register\n\n\n@register\nclass Decorated:\n    size = 0\n\n\ndef peek(dec: Decorated) -> int:\n    return dec.size\n";

/// The class tables of the attribute tables of a contract's targets follow the project: a
/// subclass in a new file joins a `subclasses-of` table, a class in the module of an `exclude`
/// table stays out, a class decorator a `decorated-with` table names counts while the class
/// carries it, and a class whose base stops being `typing.Protocol` leaves a
/// `subclasses-of = ["typing.Protocol"]` table. Each file reads the attribute its table guards.
fn steps_selector_tables() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"selected\"\ntargets = [{{ classes = {{ modules = [\"pkg.sel_*\"], subclasses-of = [\"pkg.sel_base.SelBase\"], exclude = [{{ modules = [\"pkg.sel_skip\"] }}] }}, attributes = \"extra\" }}, {{ classes = {{ decorated-with = [\"pkg.sel_reg.register\"] }}, attributes = \"size\" }}, {{ classes = {{ modules = [\"pkg.sel_proto\"], subclasses-of = [\"typing.Protocol\"] }}, attributes = \"slot\" }}]\nforbidden-readers = [\"pkg.sel_*\"]\n"
    );
    let protocol = |base: &str| {
        format!(
            "from typing import Protocol\n\n\nclass Shape{base}:\n    slot: int\n\n\ndef peek(shape: Shape) -> int:\n    return shape.slot\n"
        )
    };
    vec![
        Step::new(
            "the contract selects the classes of a base by tables",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/sel_base.py", SEL_BASE.to_owned()),
                Action::Create(
                    "pkg/sel_reg.py",
                    "def register(cls):\n    return cls\n".to_owned(),
                ),
            ],
        )
        .absent(&[("pkg/sel_base.py", "MUT203")]),
        Step::new(
            "a subclass in a new file joins the table",
            vec![Action::Create("pkg/sel_sub.py", SEL_SUB.to_owned())],
        )
        .present(&[("pkg/sel_sub.py", "MUT203")]),
        Step::new(
            "a subclass in the excluded module stays out",
            vec![Action::Create(
                "pkg/sel_skip.py",
                SEL_SUB.replace("SelSub", "SelSkip"),
            )],
        )
        .present(&[("pkg/sel_sub.py", "MUT203")])
        .absent(&[("pkg/sel_skip.py", "MUT203")]),
        Step::new(
            "a class carrying the decorator is read",
            vec![Action::Create("pkg/sel_dec.py", SEL_DEC.to_owned())],
        )
        .present(&[("pkg/sel_dec.py", "MUT203")]),
        Step::new(
            "the class loses the decorator",
            vec![save("pkg/sel_dec.py", &SEL_DEC.replace("@register\n", ""))],
        )
        .absent(&[("pkg/sel_dec.py", "MUT203")]),
        Step::new(
            "the class carries the decorator again",
            vec![save("pkg/sel_dec.py", SEL_DEC)],
        )
        .present(&[("pkg/sel_dec.py", "MUT203")]),
        Step::new(
            "a protocol declares an attribute",
            vec![Action::Create("pkg/sel_proto.py", protocol("(Protocol)"))],
        )
        .present(&[("pkg/sel_proto.py", "MUT203")]),
        Step::new(
            "its base stops being `typing.Protocol`",
            vec![save("pkg/sel_proto.py", &protocol(""))],
        )
        .absent(&[("pkg/sel_proto.py", "MUT203")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/sel_proto.py"),
                Action::Delete("pkg/sel_dec.py"),
                Action::Delete("pkg/sel_skip.py"),
                Action::Delete("pkg/sel_sub.py"),
                Action::Delete("pkg/sel_reg.py"),
                Action::Delete("pkg/sel_base.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

const PW_NODE: &str = "class Node:\n    def __init__(self) -> None:\n        self.children: list[int] = []\n\n    @property\n    def kids(self) -> list[int]:\n        return self.children\n";
const PW_USE: &str = "from pkg.pw_node import Node\n\n\ndef grow(model) -> None:\n    model.kids.append(1)\n\n\ndef via(node: Node) -> None:\n    grow(node)\n";

/// A property's body in another module decides what a change in place through it is charged
/// to: the attribute the getter returns while it returns one, which a target names, and a
/// write heki cannot place once the getter computes its value.
fn steps_property_writes() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"pw\"\ntargets = [\"Node.children\"]\nallowed-writers = [\"pkg.pw_node\"]\n"
    );
    let computed = PW_NODE.replace("return self.children", "return list(self.children)");
    vec![
        Step::new(
            "the getter returns the attribute a target names",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/pw_node.py", PW_NODE.to_owned()),
                Action::Create("pkg/pw_use.py", PW_USE.to_owned()),
            ],
        )
        .present(&[("pkg/pw_use.py", "MUT201")]),
        Step::new(
            "the getter computes its value",
            vec![save("pkg/pw_node.py", &computed)],
        )
        .absent(&[("pkg/pw_use.py", "MUT201")]),
        Step::new(
            "the getter returns the attribute again",
            vec![save("pkg/pw_node.py", PW_NODE)],
        )
        .present(&[("pkg/pw_use.py", "MUT201")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/pw_use.py"),
                Action::Delete("pkg/pw_node.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

const FN_BASE: &str = "class FnBase:\n    def __init__(self) -> None:\n        self.count = 0\n";

/// A method a function table allows, in a module of its own: the help of the reports names it
/// while it writes the attribute.
const FN_OK: &str = "from pkg.fn_base import FnBase\n\n\nclass Ok(FnBase):\n    def bump(self, b: FnBase) -> None:\n        b.count = 2\n";

/// The function tables of a contract's `allowed-writers` follow the project: a class that
/// becomes a subclass of the base joins a `subclasses-of` table, and a method that leaves the
/// `methods` glob of the table stops being allowed. The help of a report in another module stops
/// naming an allowed method once it no longer writes the attribute. A table of `call-owners`
/// targets selects the classes of another module, whose construction it then names: a renamed
/// class leaves it.
fn steps_function_tables() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"fn-tables\"\ntargets = [\"FnBase.count\"]\nallowed-writers = [{{ subclasses-of = [\"pkg.fn_base.FnBase\"], methods = \"bump\" }}]\n"
    );
    let late = |base: &str, method: &str| {
        format!(
            "from pkg.fn_base import FnBase\n\n\nclass Late{base}:\n    def {method}(self, b: FnBase) -> None:\n        b.count = 1\n"
        )
    };
    let targets = format!(
        "{CONFIG}\n[[tool.heki.call-owners]]\nname = \"ct-jobs\"\ntargets = [{{ modules = [\"pkg.ct_model\"], names = [\"Ct*\"] }}]\nforbidden-callers = [\"pkg.ct_use\"]\n"
    );
    let ct_use = "from pkg.ct_model import CtJob\n\n\ndef make():\n    return CtJob()\n";
    vec![
        Step::new(
            "a class outside the table writes the attribute",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/fn_base.py", FN_BASE.to_owned()),
                Action::Create("pkg/fn_ok.py", FN_OK.to_owned()),
                Action::Create("pkg/fn_late.py", late("", "bump")),
            ],
        )
        .present(&[("pkg/fn_late.py", "MUT201")]),
        Step::new(
            "the allowed method stops writing the attribute",
            vec![save("pkg/fn_ok.py", &FN_OK.replace("b.count = 2", "pass"))],
        )
        .present(&[("pkg/fn_late.py", "MUT201")]),
        Step::new(
            "the class becomes a subclass of the base",
            vec![save("pkg/fn_late.py", &late("(FnBase)", "bump"))],
        )
        .absent(&[("pkg/fn_late.py", "MUT201")]),
        Step::new(
            "its method leaves the `methods` glob",
            vec![save("pkg/fn_late.py", &late("(FnBase)", "poke"))],
        )
        .present(&[("pkg/fn_late.py", "MUT201")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/fn_late.py"),
                Action::Delete("pkg/fn_ok.py"),
                Action::Delete("pkg/fn_base.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
        Step::new(
            "a call target table selects a class another module constructs",
            vec![
                Action::Configure(targets),
                Action::Create("pkg/ct_model.py", "class CtJob:\n    pass\n".to_owned()),
                Action::Create("pkg/ct_use.py", ct_use.to_owned()),
            ],
        )
        .present(&[("pkg/ct_use.py", "MUT204")]),
        Step::new(
            "the class is renamed out of the table's `names`",
            vec![save(
                "pkg/ct_model.py",
                "class Job:\n    pass\n\n\nCtJob = Job\n",
            )],
        )
        .absent(&[("pkg/ct_use.py", "MUT204")]),
        Step::new(
            "it takes its name back",
            vec![save("pkg/ct_model.py", "class CtJob:\n    pass\n")],
        )
        .present(&[("pkg/ct_use.py", "MUT204")]),
        Step::new(
            "the call target files and contract are removed",
            vec![
                Action::Delete("pkg/ct_use.py"),
                Action::Delete("pkg/ct_model.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/ct_use.py", "MUT204")]),
    ]
}

const AT_BASE: &str = "class AtBase:\n    pass\n";

/// The attribute tables of a contract's `targets` follow the project: a class that becomes a
/// subclass of the base joins the table's `classes`, and an attribute renamed out of the
/// `attributes` glob stops being a target.
fn steps_attribute_tables() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"at-tables\"\ntargets = [{{ classes = {{ subclasses-of = [\"pkg.at_base.AtBase\"] }}, attributes = \"_[!_]*\" }}]\nallowed-writers = [\"pkg.at_base\"]\n"
    );
    let late = |base: &str, attr: &str| {
        format!(
            "from pkg.at_base import AtBase\n\n\nclass Late{base}:\n    pass\n\n\ndef poke(x: Late) -> None:\n    x.{attr} = 1\n"
        )
    };
    vec![
        Step::new(
            "a class outside the table is written",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/at_base.py", AT_BASE.to_owned()),
                Action::Create("pkg/at_late.py", late("", "_slot")),
            ],
        )
        .absent(&[("pkg/at_late.py", "MUT201")]),
        Step::new(
            "the class becomes a subclass of the base",
            vec![save("pkg/at_late.py", &late("(AtBase)", "_slot"))],
        )
        .present(&[("pkg/at_late.py", "MUT201")]),
        Step::new(
            "the attribute leaves the `attributes` glob",
            vec![save("pkg/at_late.py", &late("(AtBase)", "slot"))],
        )
        .absent(&[("pkg/at_late.py", "MUT201")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/at_late.py"),
                Action::Delete("pkg/at_base.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// A helper over a dispatch keeps every implementation's wait (`MustExec::alternatives`, compared
/// by Early Cutoff): the report through it names and relates each, and follows an edit of the
/// wait that is not on the helper's shortest chain.
fn steps_helper_witnesses() -> Vec<Step> {
    vec![
        Step::new(
            "the implementation off the shortest chain waits in another call",
            vec![save("pkg/wit_local.py", WIT_LOCAL_PUT)],
        )
        .present(&[("pkg/wit_serve.py", "EFF101")])
        .absent(&[("pkg/wit_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "it stops waiting",
            vec![save("pkg/wit_local.py", WIT_LOCAL_QUIET)],
        )
        .present(&[("pkg/wit_serve.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/wit_serve.py", "EFF101")]),
        Step::new("it waits again", vec![save("pkg/wit_local.py", WIT_LOCAL)])
            .present(&[("pkg/wit_serve.py", "EFF101")])
            .absent(&[("pkg/wit_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "the helper's parameter names only the implementation on its shortest chain",
            vec![save("pkg/wit_fetch.py", WIT_FETCH_REMOTE)],
        )
        .present(&[("pkg/wit_serve.py", "EFF101")])
        .absent(&[("pkg/wit_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "the helper's parameter names the base class again",
            vec![save("pkg/wit_fetch.py", WIT_FETCH)],
        )
        .present(&[("pkg/wit_serve.py", "EFF101")])
        .absent(&[("pkg/wit_serve.py", "EFF101 [heuristic]")]),
    ]
}

/// The chain a report shows when another module changes what it is chosen by: the class an
/// `isinstance` dispatch names turns into a protocol (an exact instance of another class no
/// longer rules out its branch) and back, and the normal path of a helper stops reaching the
/// effect (the handler's call is the witness) and reaches it again.
fn steps_witness_ways() -> Vec<Step> {
    vec![
        Step::new(
            "the dispatch class becomes a protocol",
            vec![save("pkg/wsel_kinds.py", WSEL_KINDS_PROTOCOL)],
        )
        .present(&[("pkg/wsel_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "it is a plain class again",
            vec![save("pkg/wsel_kinds.py", WSEL_KINDS)],
        )
        .present(&[("pkg/wsel_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "the helper waits only in its handler",
            vec![save("pkg/wsel_retry.py", WSEL_RETRY_IN_HANDLER)],
        )
        .present(&[("pkg/wsel_serve.py", "EFF101 [heuristic]")]),
        Step::new(
            "it waits on the normal path again",
            vec![save("pkg/wsel_retry.py", WSEL_RETRY)],
        )
        .present(&[("pkg/wsel_serve.py", "EFF101 [heuristic]")]),
    ]
}

fn save(rel: &'static str, text: &str) -> Action {
    Action::Save(rel, text.to_owned())
}

/// `references = "calls"` on the `ledger` call contract and the `pure` boundary: a private
/// helper's reference handing a guarded class on is reported at its caller in another module,
/// and below the boundary, while no summary changes; it turns into a call and back, and the key
/// leaves the configuration again (the summaries then carry no reference sites).
fn steps_references() -> Vec<Step> {
    let counting = CONFIG
        .replace(
            "targets = [\"Ledger.post\", \"Receipt\"]\nallowed-callers = [\"Store.*\"]\n",
            "targets = [\"Ledger.post\", \"Receipt\"]\nallowed-callers = [\"Store.*\"]\nreferences = \"calls\"\n",
        )
        .replace(
            "forbid-calls = [\"Ledger.post\", \"Receipt\"]\n",
            "forbid-calls = [\"Ledger.post\", \"Receipt\"]\nreferences = \"calls\"\n",
        );
    let record = |body: &str| ACCT_OPS.replace("    return None\n", body);
    let helper = |body: &str| PURE_OPS.replace("    return None\n", body);
    vec![
        Step::new(
            "the call contracts count references as calls, and a private helper hands a guarded dataclass on",
            vec![
                Action::Configure(counting),
                save("pkg/acct_ops.py", &record("    return Receipt\n")),
            ],
        )
        .present(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "the helper constructs it instead",
            vec![save("pkg/acct_ops.py", &record("    return Receipt(1)\n"))],
        )
        .present(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "the helper hands it on again, from a display",
            vec![save("pkg/acct_ops.py", &record("    return [Receipt]\n"))],
        )
        .present(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "a helper below the boundary hands the dataclass on",
            vec![save("pkg/pure_ops.py", &helper("    return Receipt\n"))],
        )
        .present(&[("pkg/pure.py", "EFF201"), ("pkg/pure_ops.py", "MUT204")]),
        Step::new(
            "the helper below the boundary only tests an instance of it",
            vec![save(
                "pkg/pure_ops.py",
                &helper("    return isinstance(v, Receipt)\n"),
            )],
        )
        .absent(&[("pkg/pure.py", "EFF201"), ("pkg/pure_ops.py", "MUT204")]),
        Step::new(
            "the helper hands it on again, and the key leaves the configuration",
            vec![
                save("pkg/pure_ops.py", &helper("    return Receipt\n")),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[
            ("pkg/accounts.py", "MUT204"),
            ("pkg/pure.py", "EFF201"),
            ("pkg/pure_ops.py", "MUT204"),
        ]),
        Step::new(
            "the helpers are restored",
            vec![
                save("pkg/acct_ops.py", ACCT_OPS),
                save("pkg/pure_ops.py", PURE_OPS),
            ],
        )
        .absent(&[("pkg/accounts.py", "MUT204")]),
    ]
}

const RECEIPT_HOLDER: &str =
    "from pkg.ledger import Receipt\n\n\nclass Holder:\n    kept = Receipt(1)\n";

/// A class body at module level constructs the guarded dataclass of another module: the module
/// body makes the call, which follows the dataclass's module when it renames the class and back.
fn steps_class_bodies() -> Vec<Step> {
    vec![
        Step::new(
            "a class attribute's value constructs the guarded dataclass",
            vec![Action::Create(
                "pkg/receipt_holder.py",
                RECEIPT_HOLDER.to_owned(),
            )],
        )
        .present(&[("pkg/receipt_holder.py", "MUT204")]),
        Step::new(
            "the dataclass's module renames it",
            vec![save(
                "pkg/ledger.py",
                &LEDGER.replace("class Receipt", "class Slip"),
            )],
        )
        .absent(&[("pkg/receipt_holder.py", "MUT204")]),
        Step::new("the name comes back", vec![save("pkg/ledger.py", LEDGER)])
            .present(&[("pkg/receipt_holder.py", "MUT204")]),
        Step::new(
            "the class body is removed",
            vec![Action::Delete("pkg/receipt_holder.py")],
        ),
    ]
}

fn pass_spec(first: &str) -> String {
    format!(
        "from collections.abc import Callable\nfrom dataclasses import dataclass\n\nfrom pkg.gate_model import Options, Parser\n\n\n@dataclass(frozen=True)\nclass PassSpec:\n    name: str\n    when: Callable[[Options, {first}], bool] | None = None\n"
    )
}

/// A boundary over the lambdas passed to one parameter of a dataclass of another file, their
/// second parameter typed by the field's `Callable[[Options, Parser], bool] | None`: changing
/// the annotation in the dataclass's file takes the report in the lambda's file away, and
/// changing it back brings it back. So does renaming the parameter the passed-to table names in
/// the dataclass's file, and passing the lambda to another keyword in the calling file.
fn steps_lambda_parameter_scopes() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{{ passed-to = \"pkg.pass_spec.PassSpec\", parameter = \"when\" }}]\nforbid-reads = [\"pkg.gate_model.Parser.*\"]\nallow-reads = [\"pkg.gate_model.Parser.config\"]\n"
    );
    let passes = "from pkg.pass_spec import PassSpec\n\nPASSES = (\n    PassSpec(\"option\", when=lambda _, parser: parser.config is None),\n    PassSpec(\"fact\", when=lambda _, parser: bool(parser.results)),\n)\n";
    vec![
        Step::new(
            "a boundary over the lambdas passed to a dataclass field typed in another file",
            vec![
                Action::Create("pkg/gate_model.py", GATE_MODEL.to_owned()),
                Action::Create("pkg/pass_spec.py", pass_spec("Parser")),
                Action::Create("pkg/passes.py", passes.to_owned()),
                Action::Configure(config),
            ],
        )
        .present(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the field's annotation in the other file types the parameter with another class",
            vec![save("pkg/pass_spec.py", &pass_spec("Options"))],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the annotation comes back",
            vec![save("pkg/pass_spec.py", &pass_spec("Parser"))],
        )
        .present(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the dataclass's file renames the parameter the table names",
            vec![save(
                "pkg/pass_spec.py",
                &pass_spec("Parser").replace("    when:", "    gate:"),
            )],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the parameter gets its name back",
            vec![save("pkg/pass_spec.py", &pass_spec("Parser"))],
        )
        .present(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the lambda is passed to another keyword",
            vec![save(
                "pkg/passes.py",
                &passes.replace("when=lambda _, parser: bool", "name=lambda _, parser: bool"),
            )],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
    ]
}

fn run_spec(returns: &str) -> String {
    format!(
        "from collections.abc import Callable\nfrom dataclasses import dataclass\nfrom typing import ParamSpec, TypeVar\n\nfrom pkg.gate_model import Parser\n\nQ = ParamSpec(\"Q\")\nR = TypeVar(\"R\")\n\n\n@dataclass(frozen=True)\nclass RunSpec:\n    name: str\n    run: Callable[[Parser], None]\n\n\ndef late(function: Callable[Q, R]) -> {returns}:\n    return function\n"
    )
}

/// A file of the class `name` whose initializer reads what the steps' functions read.
fn step_class(name: &str) -> String {
    format!(
        "from pkg.gate_model import Parser\n\n\nclass {name}:\n    def __init__(self, parser: Parser) -> None:\n        print(parser.results)\n"
    )
}

/// A boundary over the functions passed to one parameter of a dataclass, each defined in another
/// file than the table: a row passing another function moves the report to that function's
/// file, and a wrapper in the dataclass's file selects its argument only while its signature
/// returns its parameter's type. A lambda calling a function selects it, and stops selecting it
/// when its file makes it a class.
fn steps_call_argument_scopes() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"run\"\nscopes = [{{ passed-to = \"pkg.run_spec.RunSpec\", parameter = \"run\" }}]\nforbid-reads = [\"pkg.gate_model.Parser.*\"]\nallow-reads = [\"pkg.gate_model.Parser.config\"]\n"
    );
    let runs = |row: &str| {
        format!(
            "from pkg.run_more import second\nfrom pkg.run_spec import RunSpec, late\nfrom pkg.run_steps import first\n\nRUNS = (RunSpec(\"a\", run={row}),)\n"
        )
    };
    let step = |name: &str| {
        format!(
            "from pkg.gate_model import Parser\n\n\ndef {name}(parser: Parser) -> None:\n    print(parser.results)\n"
        )
    };
    vec![
        Step::new(
            "a boundary over the functions a table passes, defined in other files",
            vec![
                Action::Create("pkg/gate_model.py", GATE_MODEL.to_owned()),
                Action::Create("pkg/run_spec.py", run_spec("Callable[Q, R]")),
                Action::Create("pkg/run_steps.py", step("first")),
                Action::Create("pkg/run_more.py", step("second")),
                Action::Create("pkg/runs.py", runs("first")),
                Action::Configure(config),
            ],
        )
        .present(&[("pkg/run_steps.py", "EFF201")])
        .absent(&[("pkg/run_more.py", "EFF201")]),
        Step::new(
            "the row passes another function",
            vec![save("pkg/runs.py", &runs("second"))],
        )
        .present(&[("pkg/run_more.py", "EFF201")])
        .absent(&[("pkg/run_steps.py", "EFF201")]),
        Step::new(
            "the row passes the first function through an identity-typed wrapper",
            vec![save("pkg/runs.py", &runs("late(first)"))],
        )
        .present(&[("pkg/run_steps.py", "EFF201")])
        .absent(&[("pkg/run_more.py", "EFF201")]),
        Step::new(
            "the wrapper's signature in its file stops returning its parameter's type",
            vec![save("pkg/run_spec.py", &run_spec("Callable[..., None]"))],
        )
        .absent(&[
            ("pkg/run_steps.py", "EFF201"),
            ("pkg/run_more.py", "EFF201"),
        ]),
        Step::new(
            "the row passes a lambda calling the first function",
            vec![save("pkg/runs.py", &runs("lambda parser: first(parser)"))],
        )
        .present(&[("pkg/run_steps.py", "EFF201")])
        .absent(&[("pkg/runs.py", "EFF201"), ("pkg/run_more.py", "EFF201")]),
        Step::new(
            "the lambda calls the second function",
            vec![save("pkg/runs.py", &runs("lambda parser: second(parser)"))],
        )
        .present(&[("pkg/run_more.py", "EFF201")])
        .absent(&[("pkg/runs.py", "EFF201"), ("pkg/run_steps.py", "EFF201")]),
        Step::new(
            "the second function becomes a class in its file",
            vec![save("pkg/run_more.py", &step_class("second"))],
        )
        .present(&[("pkg/runs.py", "EFF201")])
        .absent(&[("pkg/run_more.py", "EFF201")]),
        Step::new(
            "the class becomes the function again",
            vec![save("pkg/run_more.py", &step("second"))],
        )
        .present(&[("pkg/run_more.py", "EFF201")])
        .absent(&[("pkg/runs.py", "EFF201")]),
    ]
}

/// The registry file of [`steps_method_passed_to`], its `register` taking the callback as
/// `parameter`.
fn reg_events(parameter: &str) -> String {
    format!(
        "class Registry:\n    def register(self, name: str, {parameter}) -> None:\n        pass\n\n\nclass Other:\n    def register(self, name: str, on) -> None:\n        pass\n"
    )
}

/// A boundary over what the calls of a method pass, `passed-to` naming it through its class:
/// the call is on an instance of a subclass another file declares, so changing that class's base
/// to another class with a method of the name takes the report in the callback's file away, and
/// changing it back brings it back. So do an override in the subclass's file that takes the
/// callback under another name, renaming the parameter of a mixin of a third file the subclass
/// derives from first, and renaming the parameter in the registry's file.
fn steps_method_passed_to() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"callbacks\"\nscopes = [{{ passed-to = \"pkg.reg_events.Registry.register\", parameter = \"on\" }}]\nforbid = [\"sleep\"]\n"
    );
    let sub = |base: &str| {
        format!("from pkg.reg_events import Other, Registry\n\n\nclass Quiet({base}):\n    pass\n")
    };
    let renamed = "from pkg.reg_events import Other, Registry\n\n\nclass Quiet(Registry):\n    def register(self, name: str, callback) -> None:\n        pass\n";
    let mixin = |parameter: &str| {
        format!(
            "class Hooks:\n    def register(self, name: str, {parameter}) -> None:\n        pass\n"
        )
    };
    let mixed = "from pkg.reg_events import Registry\nfrom pkg.reg_mixin import Hooks\n\n\nclass Quiet(Hooks, Registry):\n    pass\n";
    let hooks = "import time\n\nfrom pkg.reg_sub import Quiet\n\n\ndef slow(event) -> None:\n    time.sleep(1)\n\n\ndef wire() -> None:\n    Quiet().register(\"a\", on=slow)\n";
    vec![
        Step::new(
            "a boundary over the callbacks a method's calls pass, on a subclass of another file",
            vec![
                Action::Create("pkg/reg_events.py", reg_events("on")),
                Action::Create("pkg/reg_sub.py", sub("Registry")),
                Action::Create("pkg/reg_hooks.py", hooks.to_owned()),
                Action::Configure(config),
            ],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the subclass's file derives it from another class with the method",
            vec![save("pkg/reg_sub.py", &sub("Other"))],
        )
        .absent(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the subclass derives from the registry again",
            vec![save("pkg/reg_sub.py", &sub("Registry"))],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the subclass overrides the method, taking the callback under another name",
            vec![save("pkg/reg_sub.py", renamed)],
        )
        .absent(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the override goes",
            vec![save("pkg/reg_sub.py", &sub("Registry"))],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the subclass derives from a mixin of a third file first, whose method runs",
            vec![
                Action::Create("pkg/reg_mixin.py", mixin("on")),
                save("pkg/reg_sub.py", mixed),
            ],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the mixin's file renames the parameter of the method that runs",
            vec![save("pkg/reg_mixin.py", &mixin("callback"))],
        )
        .absent(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the mixin's parameter gets its name back",
            vec![save("pkg/reg_mixin.py", &mixin("on"))],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the subclass derives from the registry alone again",
            vec![save("pkg/reg_sub.py", &sub("Registry"))],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the registry's file renames the parameter the table names",
            vec![save("pkg/reg_events.py", &reg_events("handler"))],
        )
        .absent(&[("pkg/reg_hooks.py", "EFF201")]),
        Step::new(
            "the parameter gets its name back",
            vec![save("pkg/reg_events.py", &reg_events("on"))],
        )
        .present(&[("pkg/reg_hooks.py", "EFF201")]),
    ]
}

fn cap_plugins(overrides: usize) -> String {
    let mut text = String::from("from pkg.cap_events import Registry\n");
    for i in 0..overrides {
        text.push_str(&format!(
            "\n\nclass Plugin{i}(Registry):\n    def register(self, on) -> None:\n        pass\n"
        ));
    }
    text
}

/// A boundary over what the calls of a method pass, the call on a union of the class and
/// another class with a method of the name, while another file declares overrides: with eight
/// methods the call may run the report is in the call's file, a ninth override in the other
/// file leaves the call past what heki follows and takes it away, and removing the override
/// brings it back.
fn steps_method_passed_to_cap() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"callbacks\"\nscopes = [{{ passed-to = \"pkg.cap_events.Registry.register\", parameter = \"on\" }}]\nforbid = [\"sleep\"]\n"
    );
    let events = "class Registry:\n    def register(self, on) -> None:\n        pass\n\n\nclass Other:\n    def register(self, callback) -> None:\n        pass\n";
    let hooks = "import time\n\nfrom pkg.cap_events import Other, Registry\n\n\ndef slow(event) -> None:\n    time.sleep(1)\n\n\ndef wire(registry: Registry | Other) -> None:\n    registry.register(slow)\n";
    vec![
        Step::new(
            "a call on a union may run the method, six overrides of another file, and another",
            vec![
                Action::Create("pkg/cap_events.py", events.to_owned()),
                Action::Create("pkg/cap_plugins.py", cap_plugins(6)),
                Action::Create("pkg/cap_hooks.py", hooks.to_owned()),
                Action::Configure(config),
            ],
        )
        .present(&[("pkg/cap_hooks.py", "EFF201")]),
        Step::new(
            "the other file declares a seventh override",
            vec![save("pkg/cap_plugins.py", &cap_plugins(7))],
        )
        .absent(&[("pkg/cap_hooks.py", "EFF201")]),
        Step::new(
            "the seventh override goes",
            vec![save("pkg/cap_plugins.py", &cap_plugins(6))],
        )
        .present(&[("pkg/cap_hooks.py", "EFF201")]),
    ]
}

fn gate_states(extra: &str) -> String {
    format!("class State:\n    with_import = True\n    models: list[int] = []\n{extra}")
}

/// A boundary over lambdas whose second parameter a `lambda-parameters` table types by a pattern
/// of the classes of another file: a class that file starts declaring joins the parameter's
/// classes, so its read is reported in the lambda's file, and removing it takes the report away.
/// A class without the read name takes no part in the read until its `__init__` stores it. A
/// file whose classes all go leaves the pattern naming none: the checks fail on it, in the
/// server as in `heki check`, until a class comes back.
fn steps_lambda_parameter_classes() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{{ passed-to = \"pkg.pass_spec.PassSpec\", parameter = \"when\" }}]\nforbid-reads = [\"pkg.gate_states.State.*\", \"pkg.gate_states.Draft.*\"]\nallow-reads = [\"pkg.gate_states.State.models\"]\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.pass_spec.PassSpec\"\nparameter = \"when\"\nclasses = [\"_\", \"pkg.gate_states.*\"]\n"
    );
    let spec = "from collections.abc import Callable\nfrom dataclasses import dataclass\nfrom typing import Generic, TypeVar\n\nP = TypeVar(\"P\")\nS = TypeVar(\"S\")\n\n\n@dataclass(frozen=True)\nclass PassSpec(Generic[P, S]):\n    name: str\n    when: Callable[[P, S], bool] | None = None\n";
    let passes = "from pkg.pass_spec import PassSpec\n\nPASSES = (PassSpec(\"fact\", when=lambda _, state: bool(state.models)),)\n";
    let draft = "\n\nclass Draft:\n    models: list[int] = []\n";
    let nameless = "\n\nclass Draft:\n    flag = True\n";
    let storing = "\n\nclass Draft:\n    flag = True\n\n    def __init__(self) -> None:\n        self.models = [1]\n";
    vec![
        Step::new(
            "a boundary typing a lambda parameter by the classes of another file",
            vec![
                Action::Create("pkg/gate_states.py", gate_states("")),
                Action::Create("pkg/pass_spec.py", spec.to_owned()),
                Action::Create("pkg/passes.py", passes.to_owned()),
                Action::Configure(config),
            ],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the other file declares another class the pattern matches",
            vec![save("pkg/gate_states.py", &gate_states(draft))],
        )
        .present(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the other class has no attribute of the read name",
            vec![save("pkg/gate_states.py", &gate_states(nameless))],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "its `__init__` starts storing the read name",
            vec![save("pkg/gate_states.py", &gate_states(storing))],
        )
        .present(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the class is removed again",
            vec![save("pkg/gate_states.py", &gate_states(""))],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the other file declares no class: the pattern names none",
            vec![save("pkg/gate_states.py", "WITH_IMPORT = True\n")],
        )
        .fails("`lambda-parameters` class `pkg.gate_states.*` for parameter `when` of `pkg.pass_spec.PassSpec` names no class in `pkg.passes`"),
        Step::new(
            "the class comes back: the checks pass again",
            vec![save("pkg/gate_states.py", &gate_states(""))],
        )
        .absent(&[("pkg/passes.py", "EFF201")]),
        Step::new(
            "the boundary and the files are removed",
            vec![
                Action::Configure(CONFIG.to_owned()),
                Action::Delete("pkg/passes.py"),
                Action::Delete("pkg/pass_spec.py"),
                Action::Delete("pkg/gate_states.py"),
            ],
        ),
    ]
}

const RO_TABLES: &str = "class LocalParser:\n    config = 1\n    results: list[int] = []\n\n\ndef gate(name, check):\n    return check\n\n\nGATES = (gate(\"a\", lambda self: bool(self.results)),)\n";

const RO_FAILURE: &str = "`lambda-parameters` class `pkg.ro_tables.Local*` for parameter `check` of `pkg.ro_tables.gate` names no class in `pkg.ro_tables`";

/// A boundary over the lambdas `pkg.ro_tables` passes to its `gate`, and a `lambda-parameters`
/// table typing their parameter by the classes there named `Local*`.
fn ro_boundary() -> String {
    format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"rule-option\"\nscopes = [{{ passed-to = \"pkg.ro_tables.gate\", parameter = \"check\" }}]\nforbid-reads = [\"pkg.ro_tables.LocalParser.*\"]\nallow-reads = [\"pkg.ro_tables.LocalParser.config\"]\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.ro_tables.gate\"\nparameter = \"check\"\nclasses = [\"pkg.ro_tables.Local*\"]\n"
    )
}

/// A `lambda-parameters` table types a boundary's lambdas' parameter by a pattern of the classes
/// of their module, and an edit renames the only class the pattern names: `heki check` fails with the error and reports
/// nothing, and the server shows nothing and logs the error, until the class gets its name back.
fn steps_rule_option_failures() -> Vec<Step> {
    let boundary = ro_boundary();
    let renamed = RO_TABLES.replace("LocalParser", "OtherParser");
    vec![
        Step::new(
            "a boundary types its lambdas' parameter by the classes of their module",
            vec![
                Action::Create("pkg/ro_tables.py", RO_TABLES.to_owned()),
                Action::Configure(boundary),
            ],
        )
        .present(&[("pkg/ro_tables.py", "EFF201")]),
        Step::new(
            "the only class the pattern names is renamed",
            vec![save("pkg/ro_tables.py", &renamed)],
        )
        .fails(RO_FAILURE),
        Step::new(
            "the class gets its name back",
            vec![save("pkg/ro_tables.py", RO_TABLES)],
        )
        .present(&[("pkg/ro_tables.py", "EFF201")]),
        Step::new(
            "the boundary and the file are removed",
            vec![
                Action::Configure(CONFIG.to_owned()),
                Action::Delete("pkg/ro_tables.py"),
            ],
        ),
    ]
}

const GATE_MODEL: &str = "class Options:\n    flag = True\n\n\nclass Parser:\n    config = Options()\n    results: list[int] = []\n";

fn gates(body: &str) -> String {
    format!(
        "def gate(name, check):\n    return check\n\n\nGATES = (\n    gate(\"option\", lambda self, _: self.config.flag),\n    gate(\"fact\", lambda self, _: {body}),\n)\n"
    )
}

/// A boundary whose `forbid-reads` names a project module's variable by its dotted name: a
/// scope in another file reading it through the module is reported while the module binds the
/// name, also once the module stops binding it (the entry names a global of the longest module
/// prefix, `pkg.mv_tables`, bound or not), and when the name comes back.
fn steps_boundary_module_names() -> Vec<Step> {
    let boundary = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [\"pkg.mv_gate.gate\"]\nforbid-reads = [\"pkg.mv_tables.REGISTRY\"]\n"
    );
    let gate = "from pkg import mv_tables\n\n\ndef gate():\n    return bool(mv_tables.REGISTRY)\n";
    vec![
        Step::new(
            "a scope reads a module variable a forbid-reads entry names",
            vec![
                Action::Create("pkg/mv_tables.py", "REGISTRY = {}\n".to_owned()),
                Action::Create("pkg/mv_gate.py", gate.to_owned()),
                Action::Configure(boundary),
            ],
        )
        .present(&[("pkg/mv_gate.py", "EFF201")]),
        Step::new(
            "the module stops binding the name",
            vec![save("pkg/mv_tables.py", "TABLE = {}\n")],
        )
        .present(&[("pkg/mv_gate.py", "EFF201")]),
        Step::new(
            "the name comes back",
            vec![save("pkg/mv_tables.py", "REGISTRY = {}\n")],
        )
        .present(&[("pkg/mv_gate.py", "EFF201")]),
        Step::new(
            "the boundary and the files are removed",
            vec![
                Action::Configure(CONFIG.to_owned()),
                Action::Delete("pkg/mv_gate.py"),
                Action::Delete("pkg/mv_tables.py"),
            ],
        ),
    ]
}

/// A boundary over the lambdas a module's calls pass to its `gate`, their first parameter typed by
/// a `lambda-parameters` table: editing a lambda's body to read an attribute the boundary does not allow is
/// reported in the lambda's file, and editing it back, or renaming the parameter the passed-to
/// table names, takes the report away.
fn steps_lambda_scopes() -> Vec<Step> {
    let lambdas = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{{ passed-to = \"pkg.gates.gate\", parameter = \"check\" }}]\nforbid-reads = [\"pkg.gate_model.Parser.*\"]\nallow-reads = [\"pkg.gate_model.Parser.config\"]\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.gates.gate\"\nparameter = \"check\"\nclasses = [\"pkg.gate_model.Parser\"]\n"
    );
    vec![
        Step::new(
            "a boundary over the lambdas of a table, which read allowed attributes",
            vec![
                Action::Create("pkg/gate_model.py", GATE_MODEL.to_owned()),
                Action::Create("pkg/gates.py", gates("self.config is None")),
                Action::Configure(lambdas),
            ],
        )
        .absent(&[("pkg/gates.py", "EFF201")]),
        Step::new(
            "a lambda's body reads an attribute the boundary does not allow",
            vec![save("pkg/gates.py", &gates("bool(self.results)"))],
        )
        .present(&[("pkg/gates.py", "EFF201")]),
        Step::new(
            "the parameter the passed-to table names is renamed",
            vec![save(
                "pkg/gates.py",
                &gates("bool(self.results)").replace(
                    "name, check):\n    return check",
                    "name, test):\n    return test",
                ),
            )],
        )
        .absent(&[("pkg/gates.py", "EFF201")]),
        Step::new(
            "the name and the read come back",
            vec![save("pkg/gates.py", &gates("bool(self.results)"))],
        )
        .present(&[("pkg/gates.py", "EFF201")]),
        Step::new(
            "the body reads an allowed attribute again",
            vec![save("pkg/gates.py", &gates("self.config.flag"))],
        )
        .absent(&[("pkg/gates.py", "EFF201")]),
        Step::new(
            "the boundary and the files are removed",
            vec![
                Action::Configure(CONFIG.to_owned()),
                Action::Delete("pkg/gates.py"),
                Action::Delete("pkg/gate_model.py"),
            ],
        ),
    ]
}

/// `references = "calls-and-bases"` and `attribution = "lexical"` on the `ledger` call contract:
/// a class of another module derives from the guarded dataclass, whose renaming and restoring
/// in its own module turns the base off and on; then the private helper's construction is
/// judged at the helper instead of its caller, until the keys leave the configuration.
fn steps_bases_and_attribution() -> Vec<Step> {
    let contract = "targets = [\"Ledger.post\", \"Receipt\"]\nallowed-callers = [\"Store.*\"]\n";
    let bases = CONFIG.replace(
        contract,
        &format!("{contract}references = \"calls-and-bases\"\n"),
    );
    let lexical = CONFIG.replace(
        contract,
        &format!("{contract}references = \"calls-and-bases\"\nattribution = \"lexical\"\n"),
    );
    let derived = format!("{ACCT_OPS}\n\nclass Late(Receipt):\n    pass\n");
    let constructs = ACCT_OPS.replace("    return None\n", "    return Receipt(1)\n");
    vec![
        Step::new(
            "the ledger contract counts class bases, and another module derives from the guarded dataclass",
            vec![Action::Configure(bases), save("pkg/acct_ops.py", &derived)],
        )
        .present(&[("pkg/acct_ops.py", "MUT204")]),
        Step::new(
            "the guarded dataclass is renamed",
            vec![save("pkg/ledger.py", &LEDGER.replace("class Receipt", "class Slip"))],
        )
        .absent(&[("pkg/acct_ops.py", "MUT204")]),
        Step::new(
            "the guarded dataclass is restored",
            vec![save("pkg/ledger.py", LEDGER)],
        )
        .present(&[("pkg/acct_ops.py", "MUT204")]),
        Step::new(
            "the contract judges lexically, and the private helper constructs the dataclass",
            vec![
                Action::Configure(lexical),
                save("pkg/acct_ops.py", &constructs),
            ],
        )
        .present(&[("pkg/acct_ops.py", "MUT204")])
        .absent(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "the keys leave the configuration",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/accounts.py", "MUT204")])
        .absent(&[("pkg/acct_ops.py", "MUT204")]),
        Step::new(
            "the helper is restored",
            vec![save("pkg/acct_ops.py", ACCT_OPS)],
        )
        .absent(&[("pkg/accounts.py", "MUT204")]),
    ]
}

/// A scope calling a helper of another module that hands a writing function to
/// `asyncio.to_thread` (`EFF201`, `CallSite::worker_unstarted`): the helper only returning the
/// coroutine starts no worker, so the write does not count; the helper making it a task does.
fn steps_unstarted_workers() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"no-touch\"\nscopes = [\"pkg.uw_scope.run\"]\nforbid-writes = [\"Dial.*\"]\n"
    );
    let helper = |body: &str| {
        format!(
            "import asyncio\n\n\nclass Dial:\n    def __init__(self) -> None:\n        self.level = 0\n\n\ndef touch(d: Dial) -> None:\n    d.level = 1\n\n\n{body}"
        )
    };
    let returned = helper("def later(d: Dial):\n    return asyncio.to_thread(touch, d)\n");
    let scheduled = helper(
        "def later(d: Dial):\n    return asyncio.ensure_future(asyncio.to_thread(touch, d))\n",
    );
    let scope = "from pkg.uw_ops import Dial, later\n\n\ndef run(d: Dial) -> None:\n    later(d)\n";
    const REPORTS: &[(&str, &str)] = &[("pkg/uw_scope.py", "EFF201")];
    vec![
        Step::new(
            "a helper of another module returns the coroutine of a writing worker",
            vec![
                Action::Configure(config),
                Action::Create("pkg/uw_ops.py", returned.clone()),
                Action::Create("pkg/uw_scope.py", scope.to_owned()),
            ],
        )
        .absent(REPORTS),
        Step::new(
            "the helper makes it a task",
            vec![save("pkg/uw_ops.py", &scheduled)],
        )
        .present(REPORTS),
        Step::new(
            "the helper returns it again",
            vec![save("pkg/uw_ops.py", &returned)],
        )
        .absent(REPORTS),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/uw_scope.py"),
                Action::Delete("pkg/uw_ops.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(REPORTS),
    ]
}

/// A call target with a module part naming a name the package binds to a class of another
/// module: a read of it through the package object is reported while the package imports the
/// class, not once the package stops binding it, and again when it binds it back.
fn steps_module_members() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.call-owners]]\nname = \"root-kind\"\ntargets = [\"pkg.rexp.Kind\"]\nforbidden-callers = [\"pkg.rexp_use\"]\nreferences = \"reads\"\n"
    );
    let reexport = "from pkg.rexp.enums import Kind as Kind\n";
    let using = "import pkg.rexp\n\n\ndef first():\n    return pkg.rexp.Kind.A\n";
    vec![
        Step::new(
            "a function reads the package's name through the package object",
            vec![
                Action::Configure(config),
                Action::Create("pkg/rexp/__init__.py", reexport.to_owned()),
                Action::Create(
                    "pkg/rexp/enums.py",
                    "import enum\n\n\nclass Kind(enum.Enum):\n    A = 1\n".to_owned(),
                ),
                Action::Create("pkg/rexp_use.py", using.to_owned()),
            ],
        )
        .present(&[("pkg/rexp_use.py", "MUT204")]),
        Step::new(
            "the package stops binding the name",
            vec![save("pkg/rexp/__init__.py", "")],
        )
        .absent(&[("pkg/rexp_use.py", "MUT204")]),
        Step::new(
            "it imports the class again",
            vec![save("pkg/rexp/__init__.py", reexport)],
        )
        .present(&[("pkg/rexp_use.py", "MUT204")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/rexp_use.py"),
                Action::Delete("pkg/rexp/enums.py"),
                Action::Delete("pkg/rexp/__init__.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/rexp_use.py", "MUT204")]),
    ]
}

/// A `read-owners` target naming a module's name judges an import of the name at the module
/// defining it, which the re-exports of another file lead to: the import reads
/// `pkg.ns_api.LIMIT` while the module it imports from re-exports it, and stops when that
/// module binds a global of its own instead. A function clearing the module's namespace may
/// write any of its names while the module is one of the project's. A contract naming a module that
/// its package binds to another object is refused while the package binds it. A write through a
/// value of `sys.modules` is one of any module's name, no class's, while no module stores `modules`
/// by name through a module value. A change in place through an import of the name writes it while
/// the module imported from re-exports it, for an effect boundary too. A change in place through a
/// class imported from another module writes its class attribute while that module binds the name
/// to a class.
fn steps_namespace_targets() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"limit\"\ntargets = [\"pkg.ns_api.LIMIT\"]\nforbidden-readers = [\"pkg.ns_use\"]\n"
    );
    let reexport = "from pkg.ns_api import LIMIT\n";
    let using = "from pkg.ns_reexp import LIMIT\n\n\ndef first():\n    return LIMIT\n";
    let writes = "\n[[tool.heki.write-owners]]\nname = \"limit-writes\"\ntargets = [\"pkg.ns_api.LIMIT\"]\nforbidden-writers = [\"pkg.ns_wipe\"]\nunresolved = \"report\"\n";
    let wipe = "from pkg import ns_api\n\n\ndef wipe():\n    vars(ns_api).clear()\n";
    // A value of `sys.modules` is any module, no `Node`, until a module stores `modules` by name
    // through a module value: then `sys.modules` may hold anything.
    let flags = "\n[[tool.heki.write-owners]]\nname = \"flag-writes\"\ntargets = [\"Node.flag\"]\nforbidden-writers = [\"pkg.ns_mods\"]\nunresolved = \"report\"\n";
    let node = "class Node:\n    def __init__(self) -> None:\n        self.flag = False\n";
    let mods = "import sys\n\n\ndef mark(name: str) -> None:\n    sys.modules[name].flag = True\n";
    let rebind = "import types\n\n\ndef rebind(m: types.ModuleType) -> None:\n    m.modules = {}\n";
    // A change in place through an import of the name writes the name at its definition.
    let grows = "\n[[tool.heki.write-owners]]\nname = \"limit-grows\"\ntargets = [\"pkg.ns_api.LIMIT\"]\nforbidden-writers = [\"pkg.ns_grow\"]\n";
    let grow = "from pkg.ns_reexp import LIMIT\n\n\ndef grow():\n    LIMIT.append(1)\n";
    let pure = "\n[[tool.heki.effect-boundaries]]\nname = \"limit-pure\"\nscopes = [\"pkg.ns_grow\"]\nforbid-writes = [\"pkg.ns_api.LIMIT\"]\n";
    let held = "\n[[tool.heki.write-owners]]\nname = \"held-items\"\ntargets = [\"pkg.ns_cls.NsHolder.ITEMS\"]\nforbidden-writers = [\"pkg.ns_cls_use\"]\n";
    let holder = "class NsHolder:\n    ITEMS: list[int] = []\n";
    let holds = "from pkg.ns_cls import NsHolder\n\n\ndef hold():\n    NsHolder.ITEMS.append(1)\n";
    vec![
        Step::new(
            "a module imports the name through a re-export",
            vec![
                Action::Configure(config.clone()),
                Action::Create("pkg/ns_api.py", "LIMIT = 1\n".to_owned()),
                Action::Create("pkg/ns_reexp.py", reexport.to_owned()),
                Action::Create("pkg/ns_use.py", using.to_owned()),
            ],
        )
        .reported("pkg/ns_use.py", &[(1, "MUT203"), (5, "MUT203")]),
        Step::new(
            "the re-exporting module binds a global of its own",
            vec![save("pkg/ns_reexp.py", "LIMIT = 2\n")],
        )
        .absent(&[("pkg/ns_use.py", "MUT203")]),
        Step::new(
            "it re-exports the name again",
            vec![save("pkg/ns_reexp.py", reexport)],
        )
        .present(&[("pkg/ns_use.py", "MUT203")]),
        Step::new(
            "the package binds the name of a module a contract names to another object",
            vec![save("pkg/__init__.py", "ns_use = None\n")],
        )
        .fails("entry `pkg.ns_use` names both the module `pkg.ns_use` and the name `ns_use` the package `pkg` binds"),
        Step::new(
            "the package no longer binds it",
            vec![save("pkg/__init__.py", "")],
        )
        .present(&[("pkg/ns_use.py", "MUT203")]),
        Step::new(
            "a function clears the module's namespace",
            vec![
                Action::Configure(format!("{config}{writes}")),
                Action::Create("pkg/ns_wipe.py", wipe.to_owned()),
            ],
        )
        .reported("pkg/ns_wipe.py", &[(5, "MUT205")]),
        Step::new(
            "the module is deleted",
            vec![Action::Delete("pkg/ns_api.py")],
        )
        .absent(&[("pkg/ns_wipe.py", "MUT205")]),
        Step::new(
            "the module is created again",
            vec![Action::Create("pkg/ns_api.py", "LIMIT = 1\n".to_owned())],
        )
        .present(&[("pkg/ns_wipe.py", "MUT205")]),
        Step::new(
            "a function writes a class's attribute name through a module value",
            vec![
                Action::Configure(format!("{config}{writes}{flags}")),
                Action::Create("pkg/ns_node.py", node.to_owned()),
                Action::Create("pkg/ns_mods.py", mods.to_owned()),
            ],
        )
        .absent(&[("pkg/ns_mods.py", "MUT205")]),
        Step::new(
            "another module rebinds `modules` through a module value",
            vec![Action::Create("pkg/ns_rebind.py", rebind.to_owned())],
        )
        .reported("pkg/ns_mods.py", &[(5, "MUT205")]),
        Step::new(
            "the rebinding module is deleted",
            vec![Action::Delete("pkg/ns_rebind.py")],
        )
        .absent(&[("pkg/ns_mods.py", "MUT205")]),
        Step::new(
            "the module value files are deleted",
            vec![
                Action::Configure(format!("{config}{writes}")),
                Action::Delete("pkg/ns_mods.py"),
                Action::Delete("pkg/ns_node.py"),
            ],
        )
        .absent(&[("pkg/ns_mods.py", "MUT205")]),
        Step::new(
            "a module changes the name in place through an import of the re-export",
            vec![
                Action::Configure(format!("{config}{writes}{grows}")),
                Action::Create("pkg/ns_grow.py", grow.to_owned()),
            ],
        )
        .reported("pkg/ns_grow.py", &[(5, "MUT201")]),
        Step::new(
            "the re-exporting module binds a global of its own again",
            vec![save("pkg/ns_reexp.py", "LIMIT = 2\n")],
        )
        .absent(&[("pkg/ns_grow.py", "MUT201")]),
        Step::new(
            "it re-exports the name once more",
            vec![save("pkg/ns_reexp.py", reexport)],
        )
        .present(&[("pkg/ns_grow.py", "MUT201")]),
        Step::new(
            "an effect boundary forbids writing the name",
            vec![Action::Configure(format!("{config}{writes}{grows}{pure}"))],
        )
        .reported("pkg/ns_grow.py", &[(5, "EFF201"), (5, "MUT201")]),
        Step::new(
            "the re-exporting module binds a global of its own for the boundary",
            vec![save("pkg/ns_reexp.py", "LIMIT = 2\n")],
        )
        .absent(&[("pkg/ns_grow.py", "EFF201")]),
        Step::new(
            "it re-exports the name for the boundary again",
            vec![save("pkg/ns_reexp.py", reexport)],
        )
        .present(&[("pkg/ns_grow.py", "EFF201")]),
        Step::new(
            "a module changes a class attribute in place through an imported class",
            vec![
                Action::Configure(format!("{config}{held}")),
                Action::Create("pkg/ns_cls.py", holder.to_owned()),
                Action::Create("pkg/ns_cls_use.py", holds.to_owned()),
            ],
        )
        .reported("pkg/ns_cls_use.py", &[(5, "MUT201")]),
        Step::new(
            "the module binds the name to a function instead",
            vec![save("pkg/ns_cls.py", "def NsHolder():\n    return None\n")],
        )
        .absent(&[("pkg/ns_cls_use.py", "MUT201")]),
        Step::new(
            "it binds the name to the class again",
            vec![save("pkg/ns_cls.py", holder)],
        )
        .present(&[("pkg/ns_cls_use.py", "MUT201")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/ns_cls_use.py"),
                Action::Delete("pkg/ns_cls.py"),
                Action::Delete("pkg/ns_grow.py"),
                Action::Delete("pkg/ns_wipe.py"),
                Action::Delete("pkg/ns_use.py"),
                Action::Delete("pkg/ns_reexp.py"),
                Action::Delete("pkg/ns_api.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/ns_use.py", "MUT203")]),
    ]
}

/// The code of a class statement the module body runs is its class's: a read the class may make
/// is allowed in the class body, reported once it moves out into the module body, and allowed
/// again when it moves back.
fn steps_class_statement_owners() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"held\"\ntargets = [\"CoBox.items\"]\nallowed-readers = [\"pkg.co_use.Holder\"]\nattribution = \"lexical\"\n"
    );
    let store = "class CoBox:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\nBOX = CoBox()\n";
    let in_class = "from pkg.co_store import BOX\n\n\nclass Holder:\n    kept = BOX.items\n";
    let in_module =
        "from pkg.co_store import BOX\n\n\nclass Holder:\n    pass\n\n\nkept = BOX.items\n";
    vec![
        Step::new(
            "the class body reads the item list",
            vec![
                Action::Configure(config),
                Action::Create("pkg/co_store.py", store.to_owned()),
                Action::Create("pkg/co_use.py", in_class.to_owned()),
            ],
        )
        .absent(&[("pkg/co_use.py", "MUT203")]),
        Step::new(
            "the read moves out into the module body",
            vec![save("pkg/co_use.py", in_module)],
        )
        .reported("pkg/co_use.py", &[(8, "MUT203")]),
        Step::new(
            "the read moves back into the class body",
            vec![save("pkg/co_use.py", in_class)],
        )
        .absent(&[("pkg/co_use.py", "MUT203")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/co_use.py"),
                Action::Delete("pkg/co_store.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/co_use.py", "MUT203")]),
    ]
}

/// A patch call's dotted target is the dotted name it writes: `mock.patch("pkg.patched_api.run")`
/// writes `pkg.patched_api.run`, a name of the module while `pkg/patched_api.py` exists
/// (`patches::named`, by the project's modules) and the dotted name otherwise. A contract naming
/// it dotted reports the write in both states, and the server reads the patch again when the
/// module is created or deleted, without an edit of the patching file.
fn steps_patch_targets() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"no-patching\"\ntargets = [\"pkg.patched_api.run\"]\nforbidden-writers = [\"pkg.patching.*\"]\n"
    );
    let patching = "from unittest import mock\n\n\ndef test_run():\n    with mock.patch(\"pkg.patched_api.run\"):\n        pass\n";
    vec![
        Step::new(
            "a function patches a dotted name no module of the project binds",
            vec![
                Action::Configure(config),
                Action::Create("pkg/patching.py", patching.to_owned()),
            ],
        )
        .reported("pkg/patching.py", &[(5, "MUT201")]),
        Step::new(
            "the module the name starts with is created",
            vec![Action::Create(
                "pkg/patched_api.py",
                "def run():\n    pass\n".to_owned(),
            )],
        )
        .reported("pkg/patching.py", &[(5, "MUT201")]),
        Step::new(
            "the module is deleted again",
            vec![Action::Delete("pkg/patched_api.py")],
        )
        .reported("pkg/patching.py", &[(5, "MUT201")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/patching.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/patching.py", "MUT201")]),
    ]
}

/// The facts of a project enumeration that callers in other modules read: its members, the data
/// type it mixes in (the class of `value`), without one the classes of the constants its body
/// binds the members to (`ClassDecl::body_value_kinds`), and a `__new__` that may give the
/// value another class. A call on `Version.B.value` is unresolved while the enumeration has no
/// member `B`, and both calls are while it mixes in no `str` and binds a member to a call, or
/// binds `__new__`; the unresolved calls of the boundary are what the step compares between the
/// server and `heki check`.
fn steps_enum_facts() -> Vec<Step> {
    const KINDS: &str = "from enum import Enum\n\n\nclass Version(str, Enum):\n    A = \"3.12\"\n";
    const USE: &str = "from pkg.enum_kinds import Version\n\n\ndef first():\n    return Version.A.value.split(\".\")\n\n\ndef second():\n    return Version.B.value.split(\".\")\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"enum-calls\"\nscopes = [\"pkg.enum_use.*\"]\nforbid-writes = [\"Ledger.rows\"]\nunresolved = \"report\"\n"
    );
    let with_member = KINDS.replace("\"3.12\"\n", "\"3.12\"\n    B = \"3.13\"\n");
    let without_mixin = with_member.replace("(str, Enum)", "(Enum)");
    let made = without_mixin.replace("\"3.13\"", "str(3.13)");
    let made_with_mixin = made.replace("(Enum)", "(str, Enum)");
    let with_new = format!(
        "{with_member}\n    def __new__(cls, value):\n        member = str.__new__(cls, value)\n        member._value_ = len(value)\n        return member\n"
    );
    let both: Reported = &[(5, "EFF201"), (9, "EFF201")];
    vec![
        Step::new(
            "a function calls a method on the value of a member the enumeration lacks",
            vec![
                Action::Configure(config),
                Action::Create("pkg/enum_kinds.py", KINDS.to_owned()),
                Action::Create("pkg/enum_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/enum_use.py", &[(9, "EFF201")]),
        Step::new(
            "the enumeration gains the member",
            vec![save("pkg/enum_kinds.py", &with_member)],
        )
        .reported("pkg/enum_use.py", &[]),
        Step::new(
            "it mixes in no data type: its members are bound to strings",
            vec![save("pkg/enum_kinds.py", &without_mixin)],
        )
        .reported("pkg/enum_use.py", &[]),
        Step::new(
            "a member is bound to what a call returns",
            vec![save("pkg/enum_kinds.py", &made)],
        )
        .reported("pkg/enum_use.py", both),
        Step::new(
            "it mixes in `str` again",
            vec![save("pkg/enum_kinds.py", &made_with_mixin)],
        )
        .reported("pkg/enum_use.py", &[]),
        Step::new(
            "it binds `__new__`",
            vec![save("pkg/enum_kinds.py", &with_new)],
        )
        .reported("pkg/enum_use.py", both),
        Step::new(
            "it binds no `__new__` again",
            vec![save("pkg/enum_kinds.py", &with_member)],
        )
        .reported("pkg/enum_use.py", &[]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/enum_use.py"),
                Action::Delete("pkg/enum_kinds.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// The arguments of a container base a project class subscripts (`ClassDecl::container_base`),
/// which type the items its instances hold for callers in other modules, and a subclass in a
/// third module that reads items itself (`__missing__`, by a `def` or by an assignment), which
/// leaves them untyped: a call on an item is unresolved while the base names `Any` or the
/// subclass exists, or while a class decorator in a fourth module binds `__missing__` on the
/// class it is handed (`ProjectDecls::bound_after_body`).
fn steps_container_items() -> Vec<Step> {
    const KINDS: &str = "from collections import defaultdict\nfrom typing import Any\n\n\nclass Imports(defaultdict[str, set[str]]):\n    pass\n";
    const USE: &str = "from pkg.items_kinds import Imports\n\n\ndef first(imports: Imports):\n    return imports[\"typing\"].union(set())\n";
    const MORE: &str = "from pkg.items_kinds import Imports\n\n\nclass Defaulted(Imports):\n    def __missing__(self, key):\n        return None\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"item-calls\"\nscopes = [\"pkg.items_use.*\"]\nforbid-writes = [\"Ledger.rows\"]\nunresolved = \"report\"\n"
    );
    const ASSIGNED: &str = "from pkg.items_kinds import Imports\n\n\ndef missing(self, key):\n    return None\n\n\nclass Defaulted(Imports):\n    __missing__ = missing\n";
    const HOOKS: &str = "def missing(self, key):\n    return None\n\n\ndef hooked(cls):\n    cls.__missing__ = missing\n    return cls\n";
    let unrelated = HOOKS.replace("cls.__missing__ = missing", "cls.registered = True");
    let open = KINDS.replace("set[str]]", "Any]");
    let unresolved: Reported = &[(5, "EFF201")];
    vec![
        Step::new(
            "a function calls a method on an item of a container subclass",
            vec![
                Action::Configure(config),
                Action::Create("pkg/items_kinds.py", KINDS.to_owned()),
                Action::Create("pkg/items_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/items_use.py", &[]),
        Step::new(
            "the base names `Any` for the items",
            vec![save("pkg/items_kinds.py", &open)],
        )
        .reported("pkg/items_use.py", unresolved),
        Step::new(
            "the base names `set[str]` again",
            vec![save("pkg/items_kinds.py", KINDS)],
        )
        .reported("pkg/items_use.py", &[]),
        Step::new(
            "a subclass in another module defines `__missing__`",
            vec![Action::Create("pkg/items_more.py", MORE.to_owned())],
        )
        .reported("pkg/items_use.py", unresolved),
        Step::new(
            "the subclass binds `__missing__` by an assignment instead",
            vec![save("pkg/items_more.py", ASSIGNED)],
        )
        .reported("pkg/items_use.py", unresolved),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/items_more.py")],
        )
        .reported("pkg/items_use.py", &[]),
        Step::new(
            "a class decorator in another module binds `__missing__` on the class it is handed",
            vec![Action::Create("pkg/items_hooks.py", HOOKS.to_owned())],
        )
        .reported("pkg/items_use.py", unresolved),
        Step::new(
            "the decorator binds an unrelated attribute instead",
            vec![save("pkg/items_hooks.py", &unrelated)],
        )
        .reported("pkg/items_use.py", &[]),
        Step::new(
            "the decorator binds `__missing__` again",
            vec![save("pkg/items_hooks.py", HOOKS)],
        )
        .reported("pkg/items_use.py", unresolved),
        Step::new(
            "the decorator module is deleted",
            vec![Action::Delete("pkg/items_hooks.py")],
        )
        .reported("pkg/items_use.py", &[]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/items_use.py"),
                Action::Delete("pkg/items_kinds.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// A helper in another module storing an item of the instance it is handed: the constant key it
/// stores, a fact of its summary, decides whether the caller writes the entry an entry target
/// names; a key the helper computes names no single entry.
fn steps_helper_keys() -> Vec<Step> {
    const KINDS: &str = "from collections import defaultdict\n\n\nclass Imports(defaultdict[str, set[str]]):\n    pass\n";
    const FILL: &str = "def fill(target):\n    target[\"os\"] = set()\n";
    const USE: &str = "from pkg.keys_fill import fill\nfrom pkg.keys_kinds import Imports\n\n\ndef hand(imports: Imports) -> None:\n    fill(imports)\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"typing\"\ntargets = ['pkg.keys_kinds.Imports[\"typing\"]']\nallowed-writers = []\n"
    );
    let typing = FILL.replace("\"os\"", "\"typing\"");
    let computed = FILL.replace("\"os\"", "str(len(target))");
    let written: Reported = &[(6, "MUT201")];
    vec![
        Step::new(
            "a helper in another module stores another key of the instance",
            vec![
                Action::Configure(config),
                Action::Create("pkg/keys_kinds.py", KINDS.to_owned()),
                Action::Create("pkg/keys_fill.py", FILL.to_owned()),
                Action::Create("pkg/keys_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/keys_use.py", &[]),
        Step::new(
            "the helper stores the key the target names",
            vec![save("pkg/keys_fill.py", &typing)],
        )
        .reported("pkg/keys_use.py", written),
        Step::new(
            "the helper computes the key it stores",
            vec![save("pkg/keys_fill.py", &computed)],
        )
        .reported("pkg/keys_use.py", &[]),
        Step::new(
            "the helper stores the key alone again",
            vec![save("pkg/keys_fill.py", &typing)],
        )
        .reported("pkg/keys_use.py", written),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/keys_use.py"),
                Action::Delete("pkg/keys_fill.py"),
                Action::Delete("pkg/keys_kinds.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// An in-place operator on an instance of a set subclass changes its items as long as no class
/// the value may be binds the in-place method in the project: a subclass in another module
/// defining `__ior__` makes the operator that method's, which writes nothing at the caller.
fn steps_in_place_operators() -> Vec<Step> {
    const KINDS: &str = "class Tags(set[str]):\n    pass\n";
    const USE: &str =
        "from pkg.ops_kinds import Tags\n\n\ndef merge(t: Tags) -> None:\n    t |= {\"x\"}\n";
    const MORE: &str = "from pkg.ops_kinds import Tags\n\n\nclass Merging(Tags):\n    def __ior__(self, other):\n        return self\n";
    let config = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"tags\"\ntargets = [\"pkg.ops_kinds.Tags[*]\"]\nallowed-writers = []\n"
    );
    let written: Reported = &[(5, "MUT201")];
    vec![
        Step::new(
            "a function updates an instance of a set subclass with `|=`",
            vec![
                Action::Configure(config),
                Action::Create("pkg/ops_kinds.py", KINDS.to_owned()),
                Action::Create("pkg/ops_use.py", USE.to_owned()),
            ],
        )
        .reported("pkg/ops_use.py", written),
        Step::new(
            "a subclass in another module defines `__ior__`",
            vec![Action::Create("pkg/ops_more.py", MORE.to_owned())],
        )
        .reported("pkg/ops_use.py", &[]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/ops_more.py")],
        )
        .reported("pkg/ops_use.py", written),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/ops_use.py"),
                Action::Delete("pkg/ops_kinds.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// Step 4: `MUT108` (opt-in, enabled in the project's configuration). The frozen-ness of a class
/// comes from a decorator in another module, and the in-place change from a helper in a third.
/// The helper then moves the change of the field to a function of its own and back while its
/// summary stays the same: the call chain of the report ends at the first function whose body
/// changes the field (`heki_rules::ChainFacts`, as in [`steps_mut110`], for a slot of the
/// argument). Last, the construction of another frozen class in another module switches the
/// object it stores in a field between a `MappingProxyType`, which rejects the change, and a
/// dict (`ModuleDecls::field_values`).
fn steps_mut108() -> Vec<Step> {
    let transform = RECORDS.replace(
        "@dataclass_transform()",
        "@dataclass_transform(frozen_default=True)",
    );
    let frozen = FROZEN_MODEL.replace("@dataclass\n", "@dataclass(frozen=True)\n");
    let trimming = |body: &str| {
        format!(
            "{}\n\ndef _trim(entry):\n    entry.names[1:] = []\n",
            FROZEN_HELPERS.replace("    entry.names.clear()\n", body)
        )
    };
    vec![
        Step::new(
            "a decorator in another module becomes a frozen dataclass transform",
            vec![Action::Save("pkg/frozen/records.py", transform)],
        )
        .present(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the helper also changes the field through a function of its own",
            vec![Action::Save(
                "pkg/frozen/helpers.py",
                trimming("    _trim(entry)\n    entry.names[0] = \"\"\n"),
            )],
        )
        .present(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the helper changes the field only through that function: a second hop",
            vec![Action::Save(
                "pkg/frozen/helpers.py",
                trimming("    _trim(entry)\n"),
            )],
        )
        .present(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the helper clears the field itself again",
            vec![save("pkg/frozen/helpers.py", FROZEN_HELPERS)],
        )
        .present(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the transform is not frozen by default again",
            vec![save("pkg/frozen/records.py", RECORDS)],
        )
        .absent(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "a dataclass a helper in another module changes in place becomes frozen",
            vec![Action::Save("pkg/frozen/model.py", frozen)],
        )
        .present(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the dataclass is not frozen again",
            vec![save("pkg/frozen/model.py", FROZEN_MODEL)],
        )
        .absent(&[("pkg/frozen/configure.py", "MUT108")]),
        Step::new(
            "the construction in another module fills the frozen field with a dict",
            vec![Action::Save(
                "pkg/held/make.py",
                HELD_MAKE.replace("Held(MappingProxyType({}))", "Held({})"),
            )],
        )
        .present(&[("pkg/held/write.py", "MUT108")]),
        Step::new(
            "the construction fills it with a read-only view again",
            vec![save("pkg/held/make.py", HELD_MAKE)],
        )
        .absent(&[("pkg/held/write.py", "MUT108")]),
        Step::new(
            "a construction through the module attribute fills it with a dict",
            vec![Action::Save(
                "pkg/held/make.py",
                "from types import MappingProxyType\n\nfrom pkg.held import model\n\n\ndef make() -> model.Held:\n    return model.Held(MappingProxyType({}))\n\n\ndef other() -> model.Held:\n    return model.Held({})\n".to_owned(),
            )],
        )
        .present(&[("pkg/held/write.py", "MUT108")]),
        Step::new(
            "the qualified constructions fill it with read-only views again",
            vec![save("pkg/held/make.py", HELD_MAKE)],
        )
        .absent(&[("pkg/held/write.py", "MUT108")]),
    ]
}

/// `MUT120` (opt-in, enabled in the project's configuration): a helper in another module starts
/// rebinding a property of a read-only view the caller hands it, then moves the write to a
/// function of its own and back while its summary stays the same (the chain ends at the first
/// function whose body rebinds the property, `heki_rules::ChainFacts`), and the view in a third
/// module gains a setter, which makes it no read-only view. With the helper only reading the
/// property, the view's `Mapping` property that a second helper changes in place is annotated
/// `dict` and back: a property annotated with a mutable container hands out one meant to be
/// changed.
fn steps_mut120() -> Vec<Step> {
    let rebinding = |flip: &str| {
        format!(
            "{flip}\n\ndef _set(field):\n    field.required = True\n\n\ndef tag(field):\n    field.extras[\"k\"] = 1\n"
        )
    };
    let setter = format!(
        "{RO_VIEW}\n    @required.setter\n    def required(self, value: bool) -> None: ...\n"
    );
    vec![
        Step::new(
            "a helper in another module starts rebinding a property of the view",
            vec![Action::Save(
                "pkg/roview/helpers.py",
                rebinding("def flip(field):\n    field.required = True\n"),
            )],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the helper rebinds the property only through a function of its own: a second hop",
            vec![Action::Save(
                "pkg/roview/helpers.py",
                rebinding("def flip(field):\n    _set(field)\n"),
            )],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the helper rebinds the property itself again",
            vec![Action::Save(
                "pkg/roview/helpers.py",
                rebinding("def flip(field):\n    field.required = True\n"),
            )],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the view gains a setter: it is no read-only view",
            vec![Action::Save("pkg/roview/model.py", setter)],
        )
        .absent(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the setter is gone again",
            vec![save("pkg/roview/model.py", RO_VIEW)],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the helper only reads the view again",
            vec![save("pkg/roview/helpers.py", RO_VIEW_HELPERS)],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the view annotates the property the second helper changes with `dict`",
            vec![Action::Save(
                "pkg/roview/model.py",
                RO_VIEW.replace("Mapping[str, object]", "dict[str, object]"),
            )],
        )
        .absent(&[("pkg/roview/decide.py", "MUT120")]),
        Step::new(
            "the property is annotated `Mapping` again",
            vec![save("pkg/roview/model.py", RO_VIEW)],
        )
        .present(&[("pkg/roview/decide.py", "MUT120")]),
    ]
}

/// Receiver typing: the element types of declarations in another module type the receivers of
/// a function, so editing those declarations re-checks it.
fn steps_receiver_typing() -> Vec<Step> {
    vec![
        Step::new(
            "the attribute holds strings instead of registries",
            vec![save(
                "pkg/shelf.py",
                &SHELF.replace("list[Registry]", "list[str]"),
            )],
        )
        .absent(&[("pkg/fill.py", "MUT201")]),
        Step::new(
            "the attribute holds registries again",
            vec![save("pkg/shelf.py", SHELF)],
        )
        .present(&[("pkg/fill.py", "MUT201")]),
        Step::new(
            "the property returns a string",
            vec![save(
                "pkg/shelf.py",
                &SHELF.replace(") -> Registry:", ") -> str:"),
            )],
        )
        .absent(&[("pkg/fill_main.py", "MUT201")]),
        Step::new(
            "the property returns a registry again",
            vec![save("pkg/shelf.py", SHELF)],
        )
        .present(&[("pkg/fill_main.py", "MUT201")]),
        Step::new(
            "the method returns an int instead of Self",
            vec![save("pkg/shelf.py", &SHELF.replace("-> Self:", "-> int:"))],
        )
        .absent(&[("pkg/fill_main.py", "MUT201")]),
        Step::new(
            "the method returns Self again",
            vec![save("pkg/shelf.py", SHELF)],
        )
        .present(&[("pkg/fill_main.py", "MUT201")]),
        Step::new(
            "the class stops implementing the protocol",
            vec![save("pkg/tagged.py", UNTAGGED)],
        )
        .absent(&[("pkg/views.py", "MUT201"), ("pkg/view_handed.py", "MUT201")]),
        Step::new(
            "the class implements the protocol again",
            vec![save("pkg/tagged.py", TAGGED)],
        )
        .present(&[("pkg/views.py", "MUT201"), ("pkg/view_handed.py", "MUT201")]),
        Step::new(
            "a module calls a method of `type(obj)` and reads its object in a lambda",
            vec![Action::Create("pkg/seal_type.py", SEAL_TYPE.to_owned())],
        )
        .present(&[
            ("pkg/seal_type.py", "MUT204"),
            ("pkg/seal_type.py", "MUT203"),
        ]),
        Step::new(
            "the object's class becomes a protocol: `type(obj)` is of unknown class",
            vec![save(
                "pkg/seal.py",
                &SEAL.replace(
                    "class Seal:",
                    "from typing import Protocol\n\n\nclass Seal(Protocol):",
                ),
            )],
        )
        .present(&[("pkg/seal_type.py", "MUT207")])
        .absent(&[("pkg/seal_type.py", "MUT204")]),
        Step::new(
            "the protocol is a class again",
            vec![save("pkg/seal.py", SEAL)],
        )
        .present(&[("pkg/seal_type.py", "MUT204")]),
        Step::new(
            "the module is deleted",
            vec![Action::Delete("pkg/seal_type.py")],
        ),
    ]
}

// A protocol in one module, the class implementing it structurally in a second, and a call
// through the protocol in a third under a boundary forbidding what the implementation writes.
const CAND_MODEL: &str = "from typing import Protocol\n\n\nclass Switch:\n    def __init__(self) -> None:\n        self.on = False\n\n\nCURRENT = Switch()\n\n\nclass Step(Protocol):\n    def execute(self, state: dict) -> dict | None: ...\n\n\nclass LocalStep:\n    def execute(self, state: dict) -> None:\n        state[\"n\"] = 1\n";
const CAND_CALLS: &str = "from pkg.cand_model import Step\n\n\ndef run(step: Step, state: dict) -> None:\n    step.execute(state)\n";

/// The candidates of a call through a protocol that its arguments can bind
/// (`Extractor::callable_targets`): an implementation in another module runs at the call only
/// while its parameters can bind it, so the caller's boundary report comes and goes as the
/// implementation gains or loses parameters, and stays while the module defines the method a
/// second time, on another path, with other parameters (`FunctionDecl::definitions_differ`).
/// A class implements the protocol only while its method takes what the protocol's method is
/// declared to take and returns what it is declared to return
/// (`SparseDecls::method_signature_classes`), so the report also comes and goes with the
/// implementation's annotations.
fn steps_call_candidates() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"no-switch\"\nscopes = [\"pkg.cand_calls\"]\nforbid-writes = [\"Switch.on\"]\n"
    );
    let client =
        |body: &str| format!("from pkg.cand_model import CURRENT\n\n\nclass Client:\n{body}");
    let execute = |params: &str| {
        format!("    def execute(self, {params}) -> None:\n        CURRENT.on = True\n")
    };
    let two_paths = format!(
        "    if len(CURRENT.__dict__) > 1:\n\n        def execute(self, state) -> None:\n            pass\n\n    else:\n\n    {}",
        execute("state, extra").replace("\n        ", "\n            ")
    );
    vec![
        Step::new(
            "a call through a protocol whose implementation in another module takes three arguments",
            vec![
                Action::Configure(config),
                Action::Create("pkg/cand_model.py", CAND_MODEL.to_owned()),
                Action::Create(
                    "pkg/cand_client.py",
                    client(&execute("operation, arguments, body")),
                ),
                Action::Create("pkg/cand_calls.py", CAND_CALLS.to_owned()),
            ],
        )
        .reported("pkg/cand_calls.py", &[]),
        Step::new(
            "the implementation takes the one argument the call passes",
            vec![save("pkg/cand_client.py", &client(&execute("state")))],
        )
        .reported("pkg/cand_calls.py", &[(5, "EFF201")]),
        Step::new(
            "it declares a list where the protocol's method takes a dict",
            vec![save("pkg/cand_client.py", &client(&execute("state: list")))],
        )
        .reported("pkg/cand_calls.py", &[]),
        Step::new(
            "it declares a dict, as the protocol's method does",
            vec![save("pkg/cand_client.py", &client(&execute("state: dict")))],
        )
        .reported("pkg/cand_calls.py", &[(5, "EFF201")]),
        Step::new(
            "it returns a list where the protocol's method returns a dict",
            vec![save("pkg/cand_client.py", &client(&execute("state: dict")).replace("None", "list"))],
        )
        .reported("pkg/cand_calls.py", &[]),
        Step::new(
            "it returns a dict again",
            vec![save("pkg/cand_client.py", &client(&execute("state: dict")).replace("None", "dict"))],
        )
        .reported("pkg/cand_calls.py", &[(5, "EFF201")]),
        Step::new(
            "it needs another argument",
            vec![save("pkg/cand_client.py", &client(&execute("state, extra")))],
        )
        .reported("pkg/cand_calls.py", &[]),
        Step::new(
            "the module defines it again on another path, taking the call there",
            vec![save("pkg/cand_client.py", &client(&two_paths))],
        )
        .reported("pkg/cand_calls.py", &[(5, "EFF201")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/cand_calls.py"),
                Action::Delete("pkg/cand_client.py"),
                Action::Delete("pkg/cand_model.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// The index across files: facts its callers decide (`sync_driven_only`), members of a call
/// cycle in other files, the catalog calls below an effect boundary, and the implementations a
/// mixin's method runs for a receiver of known class.
fn steps_effect_index() -> Vec<Step> {
    vec![
        Step::new(
            "a comment in a module whose coroutine another module drives by hand",
            vec![save("pkg/drive_a.py", &format!("# drivers\n{DRIVE_A}"))],
        )
        .absent(&[("pkg/drive_a.py", "EFF101"), ("pkg/drive_b.py", "EFF101")])
        .cutoff(),
        Step::new(
            "a blank line above the blocking call below a hand-driven coroutine",
            vec![save(
                "pkg/slow_leaf.py",
                &SLOW_LEAF.replace("    time.sleep", "\n    time.sleep"),
            )],
        )
        .absent(&[("pkg/worker.py", "EFF101")]),
        Step::new(
            "the coroutine's module is edited after its callee moved",
            vec![save("pkg/worker.py", &format!("{WORKER}# done\n"))],
        )
        .absent(&[("pkg/worker.py", "EFF101")]),
        Step::new(
            "a function calling a boundary's scope function in another module starts sleeping",
            vec![save(
                "pkg/walk_a.py",
                &WALK_A.replace("    if n > 0:", "    time.sleep(1)\n    if n > 0:"),
            )],
        )
        .present(&[("pkg/walk_b.py", "EFF201")]),
        Step::new(
            "the function stops sleeping",
            vec![save("pkg/walk_a.py", WALK_A)],
        )
        .absent(&[("pkg/walk_b.py", "EFF201")]),
        Step::new(
            "the first of two allowed catalog calls below a boundary becomes a forbidden one",
            vec![save(
                "pkg/gate_net.py",
                &GATE_NET.replacen("requests.get", "requests.put", 1),
            )],
        )
        .present(&[("pkg/gate.py", "EFF201")]),
        Step::new(
            "both calls are allowed again",
            vec![save("pkg/gate_net.py", GATE_NET)],
        )
        .absent(&[("pkg/gate.py", "EFF201")]),
        Step::new(
            "the sync client sharing a mixin with the async one starts blocking",
            vec![save(
                "pkg/sync_client.py",
                &format!(
                    "import time\n\n{}",
                    SYNC_CLIENT.replace("return args", "time.sleep(1)")
                ),
            )],
        )
        .absent(&[("pkg/async_user.py", "EFF101")]),
        Step::new(
            "the async client's implementation becomes a blocking sync one",
            vec![save(
                "pkg/async_client.py",
                &format!(
                    "import time\n\n{}",
                    ASYNC_CLIENT
                        .replace("async def", "def")
                        .replace("return args", "time.sleep(1)")
                ),
            )],
        )
        .present(&[("pkg/async_user.py", "EFF101")]),
        Step::new(
            "the async client is async again",
            vec![save("pkg/async_client.py", ASYNC_CLIENT)],
        )
        .absent(&[("pkg/async_user.py", "EFF101")]),
    ]
}

/// Step 5b: the contract extensions. A call of a function without effects (constructing a
/// dataclass) changes no summary, so the reports of the private helper's callers and of the
/// boundary above follow the call facts; the allowed-context walk reads the calls of callers two
/// modules up.
fn steps_contract_extensions() -> Vec<Step> {
    let constructing = ACCT_OPS.replace("    return None\n", "    return Receipt(1)\n");
    let helper = |body: &str| PURE_OPS.replace("    return None\n", body);
    let two_reads = LAYER_OPS.replace("    return 0\n", "    return l.balance + l.balance\n");
    // A pass helper constructs a ledger whose initializer hands a private helper its own `self`,
    // then the ledger the pass was handed.
    let opening = |handed: &str| {
        format!(
            "{}\n\nclass Opened(Ledger):\n    def __init__(self, other: Ledger):\n        super().__init__()\n        _open({handed})\n\n\ndef _open(l: Ledger):\n    l.balance = 0\n",
            PURE_OPS.replace(
                "    l.rows.append(1)\n",
                "    l.rows.append(1)\n    Opened(l)\n"
            )
        )
    };
    // The function exists before: only its calls change, not the declarations.
    let outside = CHAIN_TOP.replace(
        "def outside(r, v, l):\n    return None\n",
        "def outside(r, v, l):\n    return relay(r, v, l)\n",
    );
    vec![
        Step::new(
            "a private helper in another module constructs a guarded dataclass",
            vec![Action::Save("pkg/acct_ops.py", constructing)],
        )
        .present(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "the helper stops constructing it",
            vec![save("pkg/acct_ops.py", ACCT_OPS)],
        )
        .absent(&[("pkg/accounts.py", "MUT204")]),
        Step::new(
            "a helper below a boundary reads a guarded attribute",
            vec![Action::Save(
                "pkg/pure_ops.py",
                helper("    return v.secret\n"),
            )],
        )
        .present(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "the helper calls a guarded method instead",
            vec![Action::Save(
                "pkg/pure_ops.py",
                helper("    return l.post(1)\n"),
            )],
        )
        .present(&[("pkg/pure.py", "EFF201"), ("pkg/pure_ops.py", "MUT204")]),
        Step::new(
            "the helper constructs a guarded dataclass instead",
            vec![Action::Save(
                "pkg/pure_ops.py",
                helper("    return Receipt(1)\n"),
            )],
        )
        .present(&[("pkg/pure.py", "EFF201"), ("pkg/pure_ops.py", "MUT204")]),
        Step::new(
            "a pass helper also writes an attribute the pass does not allow",
            vec![Action::Save(
                "pkg/pure_ops.py",
                PURE_OPS.replace(
                    "    l.rows.append(1)\n",
                    "    l.rows.append(1)\n    l.balance = 0\n",
                ),
            )],
        )
        .present(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "the helpers are pure again",
            vec![save("pkg/pure_ops.py", PURE_OPS)],
        )
        .absent(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "a pass helper constructs a ledger whose initializer hands its `self` to a helper writing it",
            vec![Action::Save("pkg/pure_ops.py", opening("self"))],
        )
        .absent(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "the initializer hands the helper the pass's ledger instead",
            vec![Action::Save("pkg/pure_ops.py", opening("other"))],
        )
        .present(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "the helpers are pure once more",
            vec![save("pkg/pure_ops.py", PURE_OPS)],
        )
        .absent(&[("pkg/pure.py", "EFF201")]),
        Step::new(
            "a private helper of a forbidden layer starts reading",
            vec![Action::Save(
                "pkg/layer_ops.py",
                LAYER_OPS.replace("    return 0\n", "    return l.balance\n"),
            )],
        )
        .present(&[("pkg/layer/view.py", "MUT203")])
        .absent(&[("pkg/outside_view.py", "MUT203")]),
        Step::new(
            "a second read inside the helper: still one report",
            vec![Action::Save("pkg/layer_ops.py", two_reads)],
        )
        .present(&[("pkg/layer/view.py", "MUT203")]),
        Step::new(
            "the helper stops reading",
            vec![save("pkg/layer_ops.py", LAYER_OPS)],
        )
        .absent(&[("pkg/layer/view.py", "MUT203")]),
        Step::new(
            "a function two modules above the writers that is no allowed caller calls them",
            vec![Action::Save("pkg/chain_top.py", outside)],
        )
        .present(&[
            ("pkg/chain_low.py", "MUT201"),
            ("pkg/chain_low.py", "MUT203"),
            ("pkg/chain_low.py", "MUT204"),
        ]),
        Step::new(
            "only the allowed caller is left two modules above",
            vec![save("pkg/chain_top.py", CHAIN_TOP)],
        )
        .absent(&[
            ("pkg/chain_low.py", "MUT201"),
            ("pkg/chain_low.py", "MUT203"),
            ("pkg/chain_low.py", "MUT204"),
        ]),
    ]
}

/// Owner-contract targets naming symbols outside the project (`FileSummary::external_accesses`):
/// a module calls and hands on a private function of `sys` another module re-exports, so which
/// symbol the call and the read are of follows what the re-export binds, in another file.
fn steps_outside_targets() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.call-owners]]\nname = \"outside-calls\"\ntargets = [\"<external>._*\"]\nforbidden-callers = [\"pkg.frames\"]\n\n[[tool.heki.read-owners]]\nname = \"outside-reads\"\ntargets = [\"sys._getframe\"]\nforbidden-readers = [\"pkg.frames\"]\n"
    );
    let compat = "from sys import _getframe\n";
    let frames = "from pkg.frame_compat import _getframe\n\n\ndef caller():\n    return _getframe(1)\n\n\ndef handed():\n    return _getframe\n";
    vec![
        Step::new(
            "a module calls and hands on a private function of `sys` another module re-exports",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/frame_compat.py", compat.to_owned()),
                Action::Create("pkg/frames.py", frames.to_owned()),
            ],
        )
        .present(&[("pkg/frames.py", "MUT204"), ("pkg/frames.py", "MUT203")])
        .absent(&[("pkg/frame_compat.py", "MUT203")]),
        Step::new(
            "the re-export binds a public function instead",
            vec![save(
                "pkg/frame_compat.py",
                "from os import getcwd as _getframe\n",
            )],
        )
        .absent(&[("pkg/frames.py", "MUT204"), ("pkg/frames.py", "MUT203")]),
        Step::new(
            "it binds the private function again",
            vec![save("pkg/frame_compat.py", compat)],
        )
        .present(&[("pkg/frames.py", "MUT204"), ("pkg/frames.py", "MUT203")]),
    ]
}

/// A glob target of a strict `read-owners` contract on an object of unknown class matches only
/// the members a class it covers has from project code, among them the names any module writes
/// on objects typed with it: a write of `_cache` on a
/// `Parser` in a module the reader neither imports nor calls makes the reader's untyped
/// `parser._cache` a `MUT206`, and its removal clears it. The same write on an object of unknown
/// class gives no class the name. A strict `write-owners` glob target and an effect boundary's
/// glob read entry read the same names: the reader's untyped write is a `MUT205`, and its scope
/// function's read an `EFF201`, while a parser has `_cache`. Another class gaining a name changes
/// no other file's results, and no other file is analyzed again.
fn steps_glob_members() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"parser-state\"\ntargets = [\"pkg.glob_model.Parser._*\"]\nallowed-readers = [\"pkg.glob_model\"]\nunresolved = \"report\"\n"
    );
    let writes_and_boundary = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"parser-writes\"\ntargets = [\"pkg.glob_model.Parser._*\"]\nallowed-writers = [\"pkg.glob_model\", \"pkg.glob_fill\"]\nunresolved = \"report\"\n\n[[tool.heki.effect-boundaries]]\nname = \"peek-pure\"\nscopes = [\"pkg.glob_peek\"]\nforbid-reads = [\"pkg.glob_model.Parser._*\"]\nunresolved = \"report\"\n"
    );
    let poke = "def poke(parser):\n    parser._cache = 2\n";
    let model = "class Parser:\n    def __init__(self) -> None:\n        self._state = 1\n";
    let peek = "def peek(parser):\n    return parser._cache\n";
    let fill = |body: &str| {
        format!(
            "from pkg.glob_model import Parser\n\n\ndef fill(obj, parser: Parser):\n    {body}\n"
        )
    };
    let spare = |body: &str| {
        format!("class Spare:\n    pass\n\n\ndef mark(spare: Spare) -> None:\n    {body}\n")
    };
    vec![
        Step::new(
            "a strict glob target, and an untyped read of a name no class has",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/glob_model.py", model.to_owned()),
                Action::Create("pkg/glob_peek.py", peek.to_owned()),
                Action::Create("pkg/glob_fill.py", fill("return None")),
            ],
        )
        .absent(&[("pkg/glob_peek.py", "MUT206")]),
        Step::new(
            "another module writes the name on an object of unknown class",
            vec![save("pkg/glob_fill.py", &fill("obj._cache = 1"))],
        )
        .absent(&[("pkg/glob_peek.py", "MUT206")]),
        Step::new(
            "it writes the name on a parser",
            vec![save("pkg/glob_fill.py", &fill("parser._cache = 1"))],
        )
        .present(&[("pkg/glob_peek.py", "MUT206")]),
        Step::new(
            "the write goes",
            vec![save("pkg/glob_fill.py", &fill("return None"))],
        )
        .absent(&[("pkg/glob_peek.py", "MUT206")]),
        Step::new(
            "a strict write-owners glob target and a boundary's glob read entry",
            vec![
                Action::Configure(writes_and_boundary),
                Action::Create("pkg/glob_poke.py", poke.to_owned()),
            ],
        )
        .absent(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ]),
        Step::new(
            "the other module writes the name on a parser again",
            vec![save("pkg/glob_fill.py", &fill("parser._cache = 1"))],
        )
        .present(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ]),
        Step::new(
            "the write goes again",
            vec![save("pkg/glob_fill.py", &fill("return None"))],
        )
        .absent(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ]),
        Step::new(
            "a module of another class",
            vec![Action::Create("pkg/glob_spare.py", spare("return None"))],
        )
        .absent(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ]),
        Step::new(
            "it writes a name on an instance of its class",
            vec![save("pkg/glob_spare.py", &spare("spare._size = 1"))],
        )
        .absent(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ])
        .contained(),
        Step::new(
            "the write goes",
            vec![save("pkg/glob_spare.py", &spare("return None"))],
        )
        .absent(&[
            ("pkg/glob_poke.py", "MUT205"),
            ("pkg/glob_peek.py", "EFF201"),
        ])
        .contained(),
    ]
}

/// `unresolved = "unique"`: a read on an object of unknown class of a name only a target's
/// class has is a `MUT206`, and a call of a method only it has a `MUT207`. Another class
/// gaining the names (its module writes them on its instances), in a module neither the reader
/// nor the model imports, makes the accesses ones heki cannot tie to the target, and losing
/// them makes the accesses ones of the target again.
/// Another class gaining a name the targets do not name changes no other file's results, and no
/// other file is analyzed again.
fn steps_unique_names() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"store-reads\"\ntargets = [\"pkg.uq_model.Store._*\"]\nallowed-readers = [\"pkg.uq_model\"]\nunresolved = \"unique\"\n\n[[tool.heki.call-owners]]\nname = \"store-calls\"\ntargets = [\"pkg.uq_model.Store.uq_flush\"]\nallowed-callers = [\"pkg.uq_model\"]\nunresolved = \"unique\"\n"
    );
    let model = "class Store:\n    def __init__(self) -> None:\n        self._uq_rows = 1\n\n    def uq_flush(self) -> None:\n        pass\n";
    let peek =
        "def peek(store):\n    return store._uq_rows\n\n\ndef run(store):\n    store.uq_flush()\n";
    let other = |body: &str| {
        format!("class Other:\n    pass\n\n\ndef tag(other: Other) -> None:\n    {body}\n")
    };
    let reported: &[(&str, &str)] = &[("pkg/uq_peek.py", "MUT206"), ("pkg/uq_peek.py", "MUT207")];
    vec![
        Step::new(
            "unique targets, and an untyped read and call of names only the targets' class has",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/uq_model.py", model.to_owned()),
                Action::Create("pkg/uq_peek.py", peek.to_owned()),
                Action::Create("pkg/uq_other.py", other("return None")),
            ],
        )
        .present(reported),
        Step::new(
            "another class gains a name the targets do not name",
            vec![save("pkg/uq_other.py", &other("other._uq_mark = 0"))],
        )
        .present(reported)
        .contained(),
        Step::new(
            "it gains the targets' names",
            vec![save(
                "pkg/uq_other.py",
                &other("other._uq_rows = None\n    other.uq_flush = None"),
            )],
        )
        .absent(reported),
        Step::new(
            "it loses them again",
            vec![save("pkg/uq_other.py", &other("other._uq_mark = 0"))],
        )
        .present(reported),
    ]
}

/// An effect boundary reporting what it cannot judge, with a `forbid-reads` and
/// `allow-calls`: a call through a table of more functions than heki follows is judged
/// while `allow-calls` names each of them (`heki_effect::Blind::Unresolved::values`, kept
/// with the calling file), so the table's module gaining a value from elsewhere reports the
/// call; a helper in another file reading a universe object's attribute under a computed name
/// (`EffectSummary::computed_reads`) reports the scope function calling it.
fn steps_boundary_reads_and_callees() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"glue\"\nscopes = [\"pkg.glue\"]\nforbid-reads = [\"Knob.*\"]\nallow-calls = [\"pkg.knob_steps\"]\nunresolved = \"report\"\n"
    );
    let model = "class Knob:\n    def __init__(self) -> None:\n        self.level = 0\n";
    let steps: String = (0..10)
        .map(|k| format!("def f{k}(knob):\n    return None\n\n\n"))
        .collect();
    let table = |extra: &str| {
        let names: Vec<String> = (0..10).map(|k| format!("\"f{k}\": f{k}")).collect();
        format!(
            "from pkg.knob_steps import {}\n{extra}\nTABLE = {{{}}}\n",
            (0..10)
                .map(|k| format!("f{k}"))
                .collect::<Vec<_>>()
                .join(", "),
            names.join(", ")
        )
    };
    let other = table("from pkg.knob_other import g0 as f9\n");
    let peek = |body: &str| format!("def peek(knob, key):\n    return {body}\n");
    let glue = "from pkg.knob_model import Knob\nfrom pkg.knob_peek import peek\nfrom pkg.knob_table import TABLE\n\n\ndef run(knob, kind):\n    TABLE[kind](knob)\n\n\ndef look(knob: Knob, key: str):\n    return peek(knob, key)\n";
    let two_classes = format!("{model}\n\nclass DialKnob:\n    level = 0\n");
    let two_args = glue
        .replace("import Knob", "import DialKnob, Knob")
        .replace("key: str", "key: DialKnob");
    let strict = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "caller"
scopes = ["pkg.glue"]
forbid-reads = ["pkg.knob_model.Knob.level"]
unresolved = "report"
"#;
    let keyed = strict.replace(
        r#"forbid-reads = ["pkg.knob_model.Knob.level"]"#,
        r#"forbid-writes = ['pkg.knob_model.Knob.settings["locked"]']"#,
    );
    let store = |key: &str| format!("def store(knob):\n    knob.settings['{key}'] = 1\n");
    let relay = |arg: &str| {
        format!(
            "from pkg.knob_model import DialKnob, Knob\nfrom pkg.knob_peek import peek\n\ndef relay():\n    n = Knob()\n    o = DialKnob()\n    return peek({arg})\n"
        )
    };
    vec![
        Step::new(
            "a table of ten allowed callees, and a helper reading nothing",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/knob_model.py", model.to_owned()),
                Action::Create("pkg/knob_steps.py", steps),
                Action::Create(
                    "pkg/knob_other.py",
                    "def g0(knob):\n    return None\n".to_owned(),
                ),
                Action::Create("pkg/knob_table.py", table("")),
                Action::Create("pkg/knob_peek.py", peek("None")),
                Action::Create("pkg/glue.py", glue.to_owned()),
            ],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the table's module binds one value to a function of another module",
            vec![save("pkg/knob_table.py", &other)],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "it binds the allowed function again",
            vec![save("pkg/knob_table.py", &table(""))],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper reads the object under a computed name",
            vec![save("pkg/knob_peek.py", &peek("getattr(knob, key)"))],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper reads nothing again",
            vec![save("pkg/knob_peek.py", &peek("None"))],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper reads level on the parameter the scope passes a Knob",
            vec![
                save("pkg/knob_model.py", &two_classes),
                Action::Save("pkg/glue.py", two_args),
                Action::Save("pkg/knob_peek.py", peek("knob.level")),
            ],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "only the helper changes to read level on the other argument",
            vec![Action::Save("pkg/knob_peek.py", peek("key.level"))],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper calls a method that does not read the knob",
            vec![
                save("pkg/glue.py", glue),
                save("pkg/knob_peek.py", &peek("knob.get()")),
                save(
                    "pkg/knob_model.py",
                    &format!("{model}\n    def get(self):\n        return 0\n"),
                ),
            ],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the same method now reads the knob",
            vec![save(
                "pkg/knob_model.py",
                &format!("{model}\n    def get(self):\n        return self.level\n"),
            )],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the method stops reading the knob",
            vec![save(
                "pkg/knob_model.py",
                &format!("{model}\n    def get(self):\n        return 0\n"),
            )],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "a relay passes the other object under a boundary judging reads alone",
            vec![
                Action::Configure(strict.to_owned()),
                Action::Save("pkg/knob_model.py", two_classes),
                Action::Save(
                    "pkg/knob_peek.py",
                    peek("knob.level").replace("knob, key", "knob"),
                ),
                Action::Create("pkg/knob_relay.py", relay("o")),
                save(
                    "pkg/glue.py",
                    "from pkg.knob_relay import relay\n\ndef look():\n    return relay()\n",
                ),
            ],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "only the argument at the middle call changes to a Knob",
            vec![Action::Save("pkg/knob_relay.py", relay("n"))],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the same call passes the other object again",
            vec![Action::Save("pkg/knob_relay.py", relay("o"))],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "an untyped helper stores a permitted entry of the knob",
            vec![
                Action::Configure(keyed),
                save("pkg/knob_model.py", &format!("{model}    settings: dict[str, int]\n\nclass DialKnob:\n    level = 0\n")),
                Action::Create("pkg/knob_store.py", store("custom")),
                save(
                    "pkg/glue.py",
                    "from pkg.knob_model import Knob\nfrom pkg.knob_store import store\n\ndef save(knob: Knob):\n    store(knob)\n",
                ),
            ],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "only the helper's literal key changes to a forbidden entry",
            vec![Action::Save("pkg/knob_store.py", store("locked"))],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper stores the permitted entry again",
            vec![Action::Save("pkg/knob_store.py", store("custom"))],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper stores a second reference before filling the entry",
            vec![
                save("pkg/knob_model.py", &format!("{model}        self.settings: dict[str, int] = {{}}\n\nclass DialKnob:\n    level = 0\n")),
                save("pkg/knob_store.py", "seen = []\n\ndef store(knob, other):\n    seen.append(other)\n    knob.settings['locked'] = 1\n"),
                save("pkg/glue.py", "from pkg.knob_model import Knob\nfrom pkg.knob_store import store\n\ndef save():\n    knob = Knob()\n    store(knob, knob)\n"),
            ],
        )
        .present(&[("pkg/glue.py", "EFF201")]),
        Step::new(
            "the helper stores the reference only after the write",
            vec![save("pkg/knob_store.py", "seen = []\n\ndef store(knob, other):\n    knob.settings['locked'] = 1\n    seen.append(other)\n")],
        )
        .absent(&[("pkg/glue.py", "EFF201")]),
    ]
}

/// The boundary skips unresolved calls, but a method called on a known argument can
/// reach a forbidden read. Swapping an argument of an ordinary call needs no such walk.
#[test]
fn changing_only_the_receiver_of_a_helper_method_rechecks_boundary_callers() {
    let config = r#"[project]
name = "t"
[tool.heki.lint]
select = ["EFF201"]
[[tool.heki.effect-boundaries]]
name = "caller"
scopes = ["pkg.glue"]
forbid-reads = ["pkg.model.Knob.level"]
"#;
    let model = "class Knob:\n    level = 0\n    def get(self):\n        return self.level\n\nclass Other:\n    def get(self):\n        return 0\n";
    let relay = |arg: &str, other: &str| {
        format!(
            "from pkg.model import Knob, Other\nfrom pkg.helper import peek, plain\n\ndef relay():\n    n = Knob()\n    o = Other()\n    return peek({arg}) + plain({other})\n"
        )
    };
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", model.to_owned()),
        (
            "pkg/helper.py",
            "def peek(x):\n    return x.get()\n\ndef plain(x):\n    return 0\n".to_owned(),
        ),
        ("pkg/relay.py", relay("o", "o")),
        (
            "pkg/glue.py",
            "from pkg.relay import relay\n\ndef look():\n    return relay()\n".to_owned(),
        ),
    ];
    let mut s = Session::start_with("lsp_helper_method_argument", config, files, false);
    let steps = [
        Step::new(
            "pass a Knob to the helper",
            vec![Action::Save("pkg/relay.py", relay("n", "o"))],
        )
        .present(&[("pkg/glue.py", "EFF201")])
        .checks_again(&["pkg/glue.py"]),
        Step::new(
            "pass the other receiver again",
            vec![Action::Save("pkg/relay.py", relay("o", "o"))],
        )
        .absent(&[("pkg/glue.py", "EFF201")])
        .checks_again(&["pkg/glue.py"]),
    ];
    for step in &steps {
        let failures = s.run(step);
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }
    let first = s.lsp.publications.len();
    let step = Step::new(
        "change the ordinary argument",
        vec![Action::Save("pkg/relay.py", relay("o", "n"))],
    )
    .absent(&[("pkg/glue.py", "EFF201")]);
    let failures = s.run(&step);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    assert!(!s.lsp.publications[first..].contains(&s.uri("pkg/glue.py")));
    s.lsp.stop(true);
}

/// Step 5c: environment reads and writes, and clock reads, below an effect boundary. No summary
/// records them, so the report of the scope function above, and of the module body the boundary
/// names, follows the helper's own accesses: a read of `sys.platform`, a call of `os.getenv`
/// (whose call site the report's chain shows), the call moving down a line, an import of a module
/// that is the project's only while its file exists, an `os.environ.update`, a call of
/// `os.putenv`, a call of `time.time`, and none. A class body calling the helper is in the
/// boundary where a scope names its module, not where a scope names the module body alone.
fn steps_environment() -> Vec<Step> {
    let choose = |body: &str| PORTABLE_OPS.replace("    return \"posix\"\n", body);
    vec![
        Step::new(
            "a helper below a boundary starts reading `sys.platform`",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    return sys.platform\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper calls `os.getenv` instead",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    return os.getenv(\"OS\")\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the call moves down a line",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    name = \"OS\"\n    return os.getenv(name)\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper imports a module the project does not have",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose(
                    "    from importlib import import_module\n\n    return import_module(\"pkg.portable_plugin\")\n",
                ),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the module it imports is created in the project",
            vec![Action::Create(
                "pkg/portable_plugin.py",
                "VALUE = 1\n".to_owned(),
            )],
        )
        .absent(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the module is deleted again",
            vec![Action::Delete("pkg/portable_plugin.py")],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper sets a variable with `os.environ.update` instead",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    os.environ.update(OS=\"posix\")\n    return \"posix\"\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper calls `os.putenv` instead",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    os.putenv(\"OS\", \"posix\")\n    return \"posix\"\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper reads the clock with `time.time` instead",
            vec![Action::Save(
                "pkg/portable_ops.py",
                choose("    import time\n\n    return str(time.time())\n"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper stops using the environment",
            vec![save("pkg/portable_ops.py", PORTABLE_OPS)],
        )
        .absent(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the helper reads `sys.platform` again, called in class bodies only",
            vec![
                Action::Save("pkg/portable_ops.py", choose("    return sys.platform\n")),
                Action::Save("pkg/portable.py", format!("{PORTABLE_CLASSLESS}{PLATFORM}")),
                Action::Save("pkg/portable_boot.py", PORTABLE_BOOT_CLASS.to_owned()),
            ],
        )
        .present(&[("pkg/portable.py", "EFF201")])
        .absent(&[("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the module body the boundary names calls the helper again",
            vec![Action::Save(
                "pkg/portable_boot.py",
                format!("{PORTABLE_BOOT}{BOOT_CLASS}"),
            )],
        )
        .present(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
        Step::new(
            "the classes go, and the helper stops using the environment",
            vec![
                save("pkg/portable_ops.py", PORTABLE_OPS),
                save("pkg/portable.py", PORTABLE),
                save("pkg/portable_boot.py", PORTABLE_BOOT),
            ],
        )
        .absent(&[("pkg/portable.py", "EFF201"), ("pkg/portable_boot.py", "EFF201")]),
    ]
}

/// Where a body runs (`EFF101`): an offloading decorator added to and removed from a function
/// another module awaits, and a helper turned into a generator and back.
fn steps_body_runs() -> Vec<Step> {
    vec![
        Step::new(
            "a function another module awaits gains an offloading decorator",
            vec![save("pkg/offload.py", OFFLOAD_DECORATED)],
        )
        .absent(&[("pkg/view.py", "EFF101")]),
        Step::new(
            "the offloading decorator is removed",
            vec![save("pkg/offload.py", OFFLOAD)],
        )
        .present(&[("pkg/view.py", "EFF101")]),
        Step::new(
            "a function run on a worker thread starts a query per call",
            vec![Action::Save(
                "pkg/worker_ops.py",
                WORKER_OPS.replace("    return i\n", "    return session.execute(i)\n"),
            )],
        )
        .present(&[("pkg/worker_view.py", "EFF103 [heuristic]")])
        .absent(&[("pkg/worker_view.py", "EFF101 [heuristic]")]),
        Step::new(
            "the worker's query is removed",
            vec![save("pkg/worker_ops.py", WORKER_OPS)],
        )
        .absent(&[("pkg/worker_view.py", "EFF103 [heuristic]")]),
        Step::new(
            "a loop goes round on the None a function in another module returns from its except",
            vec![
                Action::Create("pkg/retry_attempt.py", RETRY_ATTEMPT.to_owned()),
                Action::Create("pkg/retry_loop.py", RETRY_LOOP.to_owned()),
            ],
        )
        .absent(&[("pkg/retry_loop.py", "EFF102")]),
        Step::new(
            "the function returns None on a normal path instead",
            vec![save("pkg/retry_attempt.py", RETRY_ATTEMPT_UNREADY)],
        )
        .present(&[("pkg/retry_loop.py", "EFF102")]),
        Step::new(
            "the function returns None from its except again",
            vec![save("pkg/retry_attempt.py", RETRY_ATTEMPT)],
        )
        .absent(&[("pkg/retry_loop.py", "EFF102")]),
        Step::new(
            "a loop goes round on the None an awaited coroutine function of another module returns from its except",
            vec![
                Action::Create("pkg/aretry_attempt.py", ARETRY_ATTEMPT.to_owned()),
                Action::Create("pkg/aretry_loop.py", ARETRY_LOOP.to_owned()),
            ],
        )
        .absent(&[("pkg/aretry_loop.py", "EFF102")]),
        Step::new(
            "the coroutine function returns None on a normal path instead",
            vec![save("pkg/aretry_attempt.py", ARETRY_ATTEMPT_UNREADY)],
        )
        .present(&[("pkg/aretry_loop.py", "EFF102")]),
        Step::new(
            "the coroutine function returns None from its except again",
            vec![save("pkg/aretry_attempt.py", ARETRY_ATTEMPT)],
        )
        .absent(&[("pkg/aretry_loop.py", "EFF102")]),
        Step::new(
            "a loop calls a hook on each item, which one override in another module queries in",
            vec![
                Action::Create("pkg/hook_base.py", HOOK_BASE.to_owned()),
                Action::Create("pkg/hook_store.py", HOOK_STORE.to_owned()),
                Action::Create("pkg/hook_count.py", HOOK_COUNT.to_owned()),
                Action::Create("pkg/hook_loop.py", HOOK_LOOP.to_owned()),
            ],
        )
        .absent(&[("pkg/hook_loop.py", "EFF103 [heuristic]")]),
        Step::new(
            "the other override queries too",
            vec![Action::Save(
                "pkg/hook_count.py",
                HOOK_STORE
                    .replace("Persistence", "Counter")
                    .replace("runs", "counts"),
            )],
        )
        .present(&[("pkg/hook_loop.py", "EFF103 [heuristic]")]),
        Step::new(
            "the other override stops querying",
            vec![save("pkg/hook_count.py", HOOK_COUNT)],
        )
        .absent(&[("pkg/hook_loop.py", "EFF103 [heuristic]")]),
        Step::new(
            "the item's class queries in its own implementation",
            vec![Action::Save(
                "pkg/hook_base.py",
                HOOK_BASE.replace(
                    "        return result\n",
                    "        conn.execute(\"SELECT 1\")\n        return result\n",
                ),
            )],
        )
        .present(&[("pkg/hook_loop.py", "EFF103 [heuristic]")]),
        Step::new(
            "the item's class stops querying",
            vec![save("pkg/hook_base.py", HOOK_BASE)],
        )
        .absent(&[("pkg/hook_loop.py", "EFF103 [heuristic]")]),
        // A function a builtin calls once per item: its caller is re-checked when the
        // function in another module starts or stops querying.
        Step::new(
            "the sort key in another module starts a query per item",
            vec![Action::Save(
                "pkg/rank_key.py",
                RANK_KEY.replace("    return i\n", "    return session.execute(i)\n"),
            )],
        )
        .present(&[("pkg/rank_user.py", "EFF103 [heuristic]")]),
        Step::new(
            "the sort key's query is removed",
            vec![save("pkg/rank_key.py", RANK_KEY)],
        )
        .absent(&[("pkg/rank_user.py", "EFF103 [heuristic]")]),
        Step::new(
            "a helper becomes a generator: the report moves to the iteration",
            vec![save("pkg/feed.py", FEED_GENERATOR)],
        )
        .present(&[("pkg/feed_user.py", "EFF101 [heuristic]")]),
        Step::new(
            "the generator becomes a helper again",
            vec![save("pkg/feed.py", FEED)],
        )
        .present(&[("pkg/feed_user.py", "EFF101")]),
        Step::new(
            "the helper a private generator is handed to stops iterating it",
            vec![save("pkg/drain.py", DRAIN_RETURNING)],
        )
        .present(&[("pkg/fills.py", "MUT201")])
        .absent(&[("pkg/handoff.py", "MUT201")]),
        Step::new(
            "the helper iterates it again",
            vec![save("pkg/drain.py", DRAIN)],
        )
        .present(&[("pkg/handoff.py", "MUT201")])
        .absent(&[("pkg/fills.py", "MUT201")]),
    ]
}

/// What a task factory's argument from another module is (`EFF107`): the method it calls becomes
/// an `async def` and a plain `def` again, then gains a decorator that may replace it.
fn steps_task_arguments() -> Vec<Step> {
    vec![
        Step::new(
            "the method whose result is scheduled becomes an async def: a new task",
            vec![save("pkg/waits.py", WAITS_ASYNC)],
        )
        .present(&[("pkg/waiter.py", "EFF107")]),
        Step::new(
            "the method returns a future again",
            vec![save("pkg/waits.py", WAITS)],
        )
        .absent(&[("pkg/waiter.py", "EFF107")]),
        Step::new(
            "the method gains a decorator that may replace it",
            vec![save("pkg/waits.py", WAITS_DECORATED)],
        )
        .present(&[("pkg/waiter.py", "EFF107")]),
        Step::new(
            "the decorator is removed",
            vec![save("pkg/waits.py", WAITS)],
        )
        .absent(&[("pkg/waiter.py", "EFF107")]),
    ]
}

/// `OPT112`'s small displays in other files, read through the declarations
/// (`ModuleDecls::small_globals`, `ClassDecl::attr_displays`): the user of a module-level list
/// (also a module body's loop over it) is re-checked when another function starts growing the
/// list, and the user of an attribute when a subclass in a third module starts growing it;
/// `EFF102`'s fixed loops over a module-level list another module grows
/// (`ModuleDecls::grown_globals`), also as the items of a builtin calling a function once per
/// item, and over a tuple, which nothing grows.
fn steps_small_displays() -> Vec<Step> {
    vec![
        // `ProjectDecls::subclasses_of` and `mro_method`: a join over an argument annotated
        // `list` changes tier when another module defines or removes a subclass of `list` that
        // iterates its own way.
        Step::new(
            "another module defines a subclass of list with its own __iter__",
            vec![Action::Create("pkg/loud.py", LOUD_LIST.to_owned())],
        )
        .present(&[("pkg/join_user.py", "OPT113")]),
        Step::new(
            "the module with the subclass is deleted",
            vec![Action::Delete("pkg/loud.py")],
        )
        .present(&[("pkg/join_user.py", "OPT113")]),
        // `ProjectDecls::mro_method` for `__contains__`: a membership join over a subclass of
        // `set` is a heuristic report, which this project's selection does not show, so the
        // steps check that the server re-analyzes the joining file when its base in another
        // module defines its own `__contains__`, and again when the base keeps the builtin one.
        Step::new(
            "a base class in another module gains a __contains__ the joined items inherit",
            vec![save("pkg/span_base.py", SPAN_BASE_CONTAINS)],
        )
        .propagates()
        .absent(&[("pkg/span_user.py", "OPT113")]),
        Step::new(
            "the base keeps the builtin __contains__ again",
            vec![save("pkg/span_base.py", SPAN_BASE)],
        )
        .propagates(),
        // `ProjectDecls::plain_attr`: the compared key turns into a property in another module
        // and back.
        Step::new(
            "the class of the joined items makes the key a property",
            vec![save("pkg/rows.py", ROWS_PROPERTY)],
        )
        .present(&[("pkg/join_user.py", "OPT113")]),
        Step::new(
            "the key is a dataclass field again",
            vec![save("pkg/rows.py", ROWS)],
        )
        .present(&[("pkg/join_user.py", "OPT113")]),
        Step::new(
            "a module-level list another file scans in a loop starts growing",
            vec![save("pkg/levels.py", LEVELS_GROWN)],
        )
        .present(&[
            ("pkg/levels_user.py", "OPT112"),
            ("pkg/levels_docs.py", "EFF102"),
        ]),
        Step::new(
            "the module-level list is a small display again",
            vec![save("pkg/levels.py", LEVELS)],
        )
        .absent(&[
            ("pkg/levels_user.py", "OPT112"),
            ("pkg/levels_docs.py", "EFF102"),
        ]),
        Step::new(
            "a module-level tuple another module puts in a list becomes a list",
            vec![save("pkg/stmts.py", STMTS_LIST)],
        )
        .present(&[("pkg/stmts_run.py", "EFF102")]),
        Step::new("it is a tuple again", vec![save("pkg/stmts.py", STMTS)])
            .absent(&[("pkg/stmts_run.py", "EFF102")]),
        Step::new(
            "a subclass in another module grows an attribute another file scans",
            vec![save("pkg/sniff_more.py", SNIFF_MORE_GROWING)],
        )
        .present(&[("pkg/sniff_user.py", "OPT112")]),
        Step::new(
            "the subclass stops growing it",
            vec![save("pkg/sniff_more.py", SNIFF_MORE)],
        )
        .absent(&[("pkg/sniff_user.py", "OPT112")]),
        // `ProjectDecls::class_constant_display`: the module looping over a class tuple through
        // `self` is re-checked when another module starts or stops storing it on an instance.
        Step::new(
            "another module stores a class tuple through an instance",
            vec![save("pkg/store_peek.py", STORE_FEED)],
        )
        .present(&[("pkg/store_tables.py", "EFF102")]),
        Step::new(
            "it only reads the tuple again",
            vec![save("pkg/store_peek.py", STORE_PEEK)],
        )
        .absent(&[("pkg/store_tables.py", "EFF102")]),
        // "Trip count open" of a rewrite (`DataOrigins::of_loop_items`): the rows of a call the
        // catalog sizes, through the class another module binds the receiver's annotation to. The
        // report stays, exact or heuristic, and the server must change its certainty with the CLI.
        Step::new(
            "a module loops over the rows of a cursor class another module re-exports",
            vec![
                Action::Create("pkg/storage.py", STORAGE.to_owned()),
                Action::Create("pkg/rows_user.py", ROWS_USER.to_owned()),
            ],
        )
        .present(&[("pkg/rows_user.py", "OPT103")]),
        Step::new(
            "the other module defines a cursor class of its own",
            vec![save("pkg/storage.py", STORAGE_OWN)],
        )
        .present(&[("pkg/rows_user.py", "OPT103")]),
        Step::new(
            "it re-exports the library's cursor again",
            vec![save("pkg/storage.py", STORAGE)],
        )
        .present(&[("pkg/rows_user.py", "OPT103")]),
        // `ModuleDecls::grown_globals`: the module owning the list and a third module reading
        // it are re-checked when another module starts or stops growing it.
        Step::new(
            "another module starts growing a module-level list",
            vec![save("pkg/queue_feeder.py", QUEUE_FEEDER_GROWING)],
        )
        .present(&[
            ("pkg/queue_cfg.py", "EFF102"),
            ("pkg/queue_reader.py", "EFF102"),
            ("pkg/queue_mapper.py", "EFF102"),
        ]),
        Step::new(
            "it only reads the list again",
            vec![save("pkg/queue_feeder.py", QUEUE_FEEDER)],
        )
        .absent(&[
            ("pkg/queue_cfg.py", "EFF102"),
            ("pkg/queue_reader.py", "EFF102"),
            ("pkg/queue_mapper.py", "EFF102"),
        ]),
        // `ModuleDecls::rebound_globals`: a DDL constant is a query statement no longer once
        // another module rebinds it, and DDL again once that module only reads it.
        Step::new(
            "another module rebinds a module's DDL constant",
            vec![save("pkg/schema_reader.py", SCHEMA_REBINDING)],
        )
        .present(&[("pkg/schema.py", "EFF103")]),
        Step::new(
            "it only reads the constant again",
            vec![save("pkg/schema_reader.py", SCHEMA_READER)],
        )
        .absent(&[("pkg/schema.py", "EFF103")]),
    ]
}

/// `(file, code, reported, fixed)` of the rules whose reports come from one function's body.
const ONE_FUNCTION_RULES: [(&str, &str, &str, &str); 8] = [
    (
        "pkg/one_frames.py",
        "DATA101",
        "import pandas as pd\n\n\ndef load(chunks: list[pd.DataFrame]) -> pd.DataFrame:\n    df = pd.DataFrame()\n    for chunk in chunks:\n        df = pd.concat([df, chunk])\n    return df\n",
        "import pandas as pd\n\n\ndef load(chunks: list[pd.DataFrame]) -> pd.DataFrame:\n    return pd.concat(chunks)\n",
    ),
    (
        "pkg/one_open.py",
        "EFF105",
        "async def read_config(path: str) -> str:\n    with open(path) as f:\n        return f.read()\n",
        "def read_config(path: str) -> str:\n    with open(path) as f:\n        return f.read()\n",
    ),
    (
        "pkg/one_lock.py",
        "EFF106",
        "import threading\n\n\nasync def fetch(key: str) -> bytes:\n    return b\"\"\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n        self._data: dict[str, bytes] = {}\n\n    async def refresh(self, key: str) -> None:\n        with self._lock:\n            self._data[key] = await fetch(key)\n",
        "import threading\n\n\nasync def fetch(key: str) -> bytes:\n    return b\"\"\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n        self._data: dict[str, bytes] = {}\n\n    async def refresh(self, key: str) -> None:\n        value = await fetch(key)\n        with self._lock:\n            self._data[key] = value\n",
    ),
    (
        "pkg/one_rows.py",
        "MUT106",
        "def summarize(lines: list[str]) -> tuple[int, list[str]]:\n    rows = (line.strip() for line in lines)\n    count = sum(1 for _ in rows)\n    kept = [r for r in rows if r]\n    return count, kept\n",
        "def summarize(lines: list[str]) -> tuple[int, list[str]]:\n    rows = [line.strip() for line in lines]\n    count = sum(1 for _ in rows)\n    kept = [r for r in rows if r]\n    return count, kept\n",
    ),
    (
        "pkg/one_squares.py",
        "OPT101",
        "def squares(n: int) -> list[int]:\n    out = []\n    for i in range(n):\n        out = out + [i * i]\n    return out\n",
        "def squares(n: int) -> list[int]:\n    out = []\n    for i in range(n):\n        out.append(i * i)\n    return out\n",
    ),
    (
        "pkg/one_table.py",
        "OPT102",
        "def squares(n: int) -> dict[int, int]:\n    d = {}\n    for i in range(n):\n        d = {**d, i: i * i}\n    return d\n",
        "def squares(n: int) -> dict[int, int]:\n    d = {}\n    for i in range(n):\n        d[i] = i * i\n    return d\n",
    ),
    (
        "pkg/one_unique.py",
        "OPT111",
        "def unique(values: list[int]) -> list[int]:\n    seen = []\n    for v in values:\n        if v not in seen:\n            seen.append(v)\n    return seen\n",
        "def unique(values: list[int]) -> list[int]:\n    return list(dict.fromkeys(values))\n",
    ),
    (
        "pkg/one_reverse.py",
        "OPT121",
        "def reverse(items: list[int]) -> list[int]:\n    out = []\n    for i in items:\n        out.insert(0, i)\n    return list(out)\n",
        "def reverse(items: list[int]) -> list[int]:\n    return items[::-1]\n",
    ),
];

/// The rules whose reports come from one function's body (`ONE_FUNCTION_RULES`): each file is
/// created with a report and then fixed, and the server follows the CLI both times.
fn steps_one_function_rules() -> Vec<Step> {
    let selected = CONFIG.replacen(
        "extend-select = [",
        "extend-select = [\"EFF105\", \"EFF106\", \"MUT106\", ",
        1,
    );
    let mut created = vec![Action::Configure(selected)];
    created.extend(
        ONE_FUNCTION_RULES.map(|(file, _, reported, _)| Action::Create(file, reported.to_owned())),
    );
    let present: &'static [(&str, &str)] = Vec::leak(
        ONE_FUNCTION_RULES
            .map(|(file, code, ..)| (file, code))
            .to_vec(),
    );
    let mut steps = vec![Step::new("each rule's file is created", created).present(present)];
    for (file, code, _, fixed) in ONE_FUNCTION_RULES {
        let absent: &'static [(&str, &str)] = Vec::leak(vec![(file, code)]);
        steps.push(Step::new(code, vec![save(file, fixed)]).absent(absent));
    }
    let mut restored: Vec<Action> = ONE_FUNCTION_RULES
        .map(|(file, ..)| Action::Delete(file))
        .into();
    restored.push(Action::Configure(CONFIG.to_owned()));
    steps.push(Step::new(
        "the files and the selection are restored",
        restored,
    ));
    steps
}

/// Constant keys of modules. A key constant is a declaration another module's summary resolves
/// names through: one without `Final` stops being one when a third module rebinds it, and a
/// `Final` one while another module calls a `__getattr__` of its module that may rebind it;
/// whether a store operation writes the entry its caller passes is a summary fact of the
/// operation.
fn steps_module_keys() -> Vec<Step> {
    let fixed_key = EXTRAS.replace("e.values[key]", "e.values[\"other\"]");
    let tag_pass = SLOT_PASS.replace("\"other\"", "\"tag\"");
    let fixed_name = SLOT.replace(
        "setattr(self, key, value)",
        "setattr(self, \"other\", value)",
    );
    vec![
        Step::new(
            "a caller in another module passes the attribute name a write under that name targets",
            vec![save("pkg/slot_pass.py", &tag_pass)],
        )
        .present(&[("pkg/slot_pass.py", "EFF201")]),
        Step::new(
            "the method of another module stops writing under the name its caller passes",
            vec![save("pkg/slot.py", &fixed_name)],
        )
        .absent(&[("pkg/slot_pass.py", "EFF201")]),
        Step::new(
            "it writes under the name its caller passes again",
            vec![save("pkg/slot.py", SLOT)],
        )
        .present(&[("pkg/slot_pass.py", "EFF201")]),
        Step::new(
            "a store operation in another module stops writing the entry its caller passes",
            vec![Action::Save("pkg/extras.py", fixed_key)],
        )
        .absent(&[("pkg/extras_pass.py", "EFF201")]),
        Step::new(
            "the store operation writes the entry its caller passes again",
            vec![save("pkg/extras.py", EXTRAS)],
        )
        .present(&[("pkg/extras_pass.py", "EFF201")]),
        Step::new(
            "the scope function passes the key only through an allowed callee of another module",
            vec![
                save("pkg/extras.py", &format!("{EXTRAS}{EXTRAS_ROUTES}")),
                save("pkg/extras_pass.py", EXTRAS_TRUSTED_PASS),
            ],
        )
        .absent(&[("pkg/extras_pass.py", "EFF201")]),
        Step::new(
            "it passes the same key through a relay that is not allowed too",
            vec![save(
                "pkg/extras_pass.py",
                &format!("{EXTRAS_TRUSTED_PASS}    relay_value(e, \"init\")\n"),
            )],
        )
        .present(&[("pkg/extras_pass.py", "EFF201")]),
        Step::new(
            "the store module and the scope function are as before",
            vec![
                save("pkg/extras.py", EXTRAS),
                save("pkg/extras_pass.py", EXTRAS_PASS),
            ],
        )
        .present(&[("pkg/extras_pass.py", "EFF201")]),
        Step::new(
            "the `Final` key constant of another module names another attribute",
            vec![Action::Save(
                "pkg/key_consts.py",
                KEY_CONSTS.replace("\"entries\"", "\"other\""),
            )],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the constant names the guarded attribute again",
            vec![save("pkg/key_consts.py", KEY_CONSTS)],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the key constant loses `Final`: bound once, it still names the attribute",
            vec![Action::Save(
                "pkg/key_consts.py",
                KEY_CONSTS.replace("KEY: Final = ", "KEY = "),
            )],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "another module rebinds the constant",
            vec![Action::Create("pkg/key_rebind.py", KEY_REBIND.to_owned())],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the module rebinding it is deleted",
            vec![Action::Delete("pkg/key_rebind.py")],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the key constant is `Final` again",
            vec![save("pkg/key_consts.py", KEY_CONSTS)],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the key module caches missing names in its `__getattr__`: the constant stays",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!("{KEY_CONSTS}{KEY_HOOK}"),
            )],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "another module calls the hook itself, which may rebind the `Final` constant",
            vec![Action::Create("pkg/key_warm.py", KEY_WARM.to_owned())],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the key module drops its hook while the other module still calls it",
            vec![save("pkg/key_consts.py", KEY_CONSTS)],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the hook is back while the other module calls it",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!("{KEY_CONSTS}{KEY_HOOK}"),
            )],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the module calling the hook is deleted",
            vec![Action::Delete("pkg/key_warm.py")],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the hook caches under another key, which may rebind the constant",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!(
                    "{KEY_CONSTS}{}",
                    KEY_HOOK.replace("[name]", "[name.upper()]")
                ),
            )],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the hook caches under its own name what a generator expression over the globals makes",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!(
                    "{KEY_CONSTS}{}",
                    KEY_HOOK.replace("object()", "tuple(n for n in globals())")
                ),
            )],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "the generator expression's body changes the globals, which may rebind the constant",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!(
                    "{KEY_CONSTS}{}",
                    KEY_HOOK.replace(
                        "object()",
                        "tuple(globals().pop(n) for n in list(globals()))"
                    )
                ),
            )],
        )
        .absent(&[("pkg/key_writer.py", "MUT201")]),
        Step::new(
            "a tuple of the constant, which a loop in another module takes the key from",
            vec![
                Action::Save(
                    "pkg/key_consts.py",
                    format!("{KEY_CONSTS}KEYS: Final = (KEY,)\n"),
                ),
                Action::Create("pkg/key_loop.py", KEY_LOOP.to_owned()),
            ],
        )
        .present(&[("pkg/key_loop.py", "MUT201")]),
        Step::new(
            "the tuple holds a value that is no constant",
            vec![Action::Save(
                "pkg/key_consts.py",
                format!("{KEY_CONSTS}KEYS: Final = (KEY, str(1))\n"),
            )],
        )
        .absent(&[("pkg/key_loop.py", "MUT201")]),
        Step::new(
            "the key module is as before, and the loop is deleted",
            vec![
                save("pkg/key_consts.py", KEY_CONSTS),
                Action::Delete("pkg/key_loop.py"),
            ],
        )
        .present(&[("pkg/key_writer.py", "MUT201")]),
    ]
}

/// Constant keys of classes. A class constant stops being one when a subclass in another module
/// defines the name again or lists a base defining it first, or code rebinds it on the class or
/// a subclass, and a `Final` one when a decorator in another module building its class becomes
/// a `dataclass_transform` (a project-wide fact).
fn steps_class_keys() -> Vec<Step> {
    vec![
        Step::new(
            "a subclass in another module defines the class constant again",
            vec![Action::Create(
                "pkg/key_subclass.py",
                KEY_SUBCLASS.to_owned(),
            )],
        )
        .absent(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/key_subclass.py")],
        )
        .present(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "another module rebinds the `ClassVar` constant on its class",
            vec![Action::Create(
                "pkg/key_class_rebind.py",
                KEY_CLASS_REBIND.to_owned(),
            )],
        )
        .absent(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "the module rebinding it is deleted",
            vec![Action::Delete("pkg/key_class_rebind.py")],
        )
        .present(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "a subclass in another module is given its own value of the class constant",
            vec![Action::Create(
                "pkg/key_subclass_rebind.py",
                KEY_SUBCLASS_REBIND.to_owned(),
            )],
        )
        .absent(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "the subclass storing it is deleted",
            vec![Action::Delete("pkg/key_subclass_rebind.py")],
        )
        .present(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "a reader of the class constant is edited, its declarations unchanged",
            vec![Action::Save(
                "pkg/key_class_reader.py",
                format!("{KEY_CLASS_READER}# The class constant names the attribute.\n"),
            )],
        )
        .present(&[("pkg/key_class_reader.py", "MUT201")])
        .cutoff(),
        Step::new(
            "a subclass in another module lists a base defining the name before the class",
            vec![Action::Create(
                "pkg/key_other_first.py",
                KEY_OTHER_FIRST.to_owned(),
            )],
        )
        .absent(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "the subclass listing the other base is deleted",
            vec![Action::Delete("pkg/key_other_first.py")],
        )
        .present(&[
            ("pkg/key_class.py", "MUT201"),
            ("pkg/key_class_reader.py", "MUT201"),
        ]),
        Step::new(
            "the decorator building the class becomes a `dataclass_transform`",
            vec![save("pkg/field_deco.py", FIELD_DECO_TRANSFORM)],
        )
        .present(&[("pkg/field_reader.py", "MUT205")])
        .absent(&[("pkg/field_reader.py", "MUT201")]),
        Step::new(
            "the decorator is a plain function again",
            vec![save("pkg/field_deco.py", FIELD_DECO)],
        )
        .present(&[("pkg/field_reader.py", "MUT201")])
        .absent(&[("pkg/field_reader.py", "MUT205")]),
    ]
}

/// Objects under construction. Whether a helper keeps the object its caller hands it is a summary
/// fact of the helper, and so are the tests of its parameters under which a helper keeps that
/// object or the one it returns, and whether a copy helper returns an element of an optional
/// table only where the table defaults to a value without elements, and whether a factory's
/// result holds itself through the new objects it links; whether a model's write validates the
/// value (its class keywords, or a configuration in a subclass of another module), and whether
/// an operator on a linked object runs project code that may return what it reads out of it, is
/// a declaration of the modules of its classes; whether a helper returns its parameter is a
/// declaration of its module.
fn steps_fresh_objects() -> Vec<Step> {
    let storing = FRESH_OPS.replace(
        "    r.entries.append(1)\n",
        "    KEPT.append(r)\n    r.entries.append(1)\n",
    );
    let early = format!(
        "{COPY_OPS}\n\ndef alias(t: Ticket, other: Ticket):\n    KEPT.append(other)\n    t.flag = True\n"
    );
    let late = early.replace(
        "    KEPT.append(other)\n    t.flag = True\n",
        "    t.flag = True\n    KEPT.append(other)\n",
    );
    let same = "from pkg.copy_ops import Ticket, alias\n\n\ndef run():\n    t = Ticket()\n    alias(t, t)\n";
    vec![
        Step::new(
            "the helper stores a second reference before the write",
            vec![save("pkg/copy_ops.py", &early), save("pkg/mark_pass.py", same)],
        )
        .present(&[("pkg/mark_pass.py", "EFF201")]),
        Step::new(
            "the helper moves the same store after the write",
            vec![save("pkg/copy_ops.py", &late)],
        )
        .absent(&[("pkg/mark_pass.py", "EFF201")]),
        Step::new(
            "the caller and the helper return to a single reference",
            vec![save("pkg/copy_ops.py", COPY_OPS), save("pkg/mark_pass.py", MARK_PASS)],
        )
        .absent(&[("pkg/mark_pass.py", "EFF201")]),
        Step::new(
            "a helper starts storing the fresh object before writing it",
            vec![Action::Save("pkg/fresh_ops.py", storing)],
        )
        .present(&[("pkg/fresh_build.py", "MUT201")]),
        Step::new(
            "the helper only fills the fresh object again",
            vec![save("pkg/fresh_ops.py", FRESH_OPS)],
        )
        .absent(&[("pkg/fresh_build.py", "MUT201")]),
        Step::new(
            "the constructor of another module's class binds the list to a shared one",
            vec![Action::Save(
                "pkg/owned_model.py",
                OWNED_MODEL.replace("list = []", "list = SHARED"),
            )],
        )
        .present(&[("pkg/owned_pass.py", "EFF201")]),
        Step::new(
            "the constructor makes a new list again",
            vec![save("pkg/owned_model.py", OWNED_MODEL)],
        )
        .absent(&[("pkg/owned_pass.py", "EFF201")]),
        Step::new(
            "the base constructor of a third module replaces the instance's namespace",
            vec![Action::Save(
                "pkg/owned_base.py",
                OWNED_BASE.replace("self.ready = True", "self.__dict__ = SHARED_STATE"),
            )],
        )
        .present(&[("pkg/owned_pass.py", "EFF201")]),
        Step::new(
            "the base constructor only stores an attribute again",
            vec![save("pkg/owned_base.py", OWNED_BASE)],
        )
        .absent(&[("pkg/owned_pass.py", "EFF201")]),
        Step::new(
            "the base constructor of a third module keeps the instance",
            vec![Action::Save(
                "pkg/owned_base.py",
                OWNED_BASE.replace("self.ready = True", "SHARED_STATE[0] = self"),
            )],
        )
        .present(&[
            ("pkg/owned_flag_pass.py", "EFF201"),
            ("pkg/owned_pass.py", "EFF201"),
        ]),
        Step::new(
            "the base constructor keeps nothing again",
            vec![save("pkg/owned_base.py", OWNED_BASE)],
        )
        .absent(&[
            ("pkg/owned_flag_pass.py", "EFF201"),
            ("pkg/owned_pass.py", "EFF201"),
        ]),
        Step::new(
            "the copy helper of another module defaults its table to a shared dict",
            vec![Action::Save(
                "pkg/copy_ops.py",
                COPY_OPS.replace("| None = None", "= {}"),
            )],
        )
        .present(&[("pkg/copy_pass.py", "EFF201")]),
        Step::new(
            "the copy helper's table defaults to `None` again",
            vec![save("pkg/copy_ops.py", COPY_OPS)],
        )
        .absent(&[("pkg/copy_pass.py", "EFF201")]),
        Step::new(
            "the marking helper of another module keeps the ticket before marking it",
            vec![Action::Save(
                "pkg/copy_ops.py",
                COPY_OPS.replace(
                    "    t.flag = True\n",
                    "    KEPT.append(t)\n    t.flag = True\n",
                ),
            )],
        )
        .present(&[
            ("pkg/copy_pass.py", "EFF201"),
            ("pkg/mark_pass.py", "EFF201"),
        ]),
        Step::new(
            "the marking helper only marks the ticket again",
            vec![save("pkg/copy_ops.py", COPY_OPS)],
        )
        .absent(&[
            ("pkg/copy_pass.py", "EFF201"),
            ("pkg/mark_pass.py", "EFF201"),
        ]),
        Step::new(
            "the stamping helper of another module returns a shared ticket instead of its argument",
            vec![Action::Save(
                "pkg/copy_ops.py",
                format!("{COPY_OPS}\n\nSHARED = Ticket()\n")
                    .replace("    return t\n", "    return SHARED\n"),
            )],
        )
        .present(&[("pkg/copy_pass.py", "EFF201")]),
        Step::new(
            "the stamping helper returns its argument again",
            vec![save("pkg/copy_ops.py", COPY_OPS)],
        )
        .absent(&[("pkg/copy_pass.py", "EFF201")]),
        Step::new(
            "the maker and the holder of another module store only when the flag is false",
            vec![Action::Save(
                "pkg/guarded_keeps.py",
                GUARDED_KEEPS.replace("if keep:", "if not keep:"),
            )],
        )
        .present(&[("pkg/guarded_build.py", "EFF201")]),
        Step::new(
            "the maker stores whatever it is passed, the holder only when the flag is true",
            vec![Action::Save(
                "pkg/guarded_keeps.py",
                GUARDED_KEEPS.replacen("    if keep:\n        KEPT", "    KEPT", 1),
            )],
        )
        .present(&[("pkg/guarded_build.py", "EFF201")]),
        Step::new(
            "both store only when the flag is true again",
            vec![save("pkg/guarded_keeps.py", GUARDED_KEEPS)],
        )
        .absent(&[("pkg/guarded_build.py", "EFF201")]),
        Step::new(
            "the factory of another module links its part back to the result",
            vec![Action::Save(
                "pkg/link_ops.py",
                LINK_OPS.replace(
                    "    made.part = part\n",
                    "    made.part = part\n    part.part = made\n",
                ),
            )],
        )
        .present(&[("pkg/link_pass.py", "EFF201")]),
        Step::new(
            "the factory links only the part into the result again",
            vec![save("pkg/link_ops.py", LINK_OPS)],
        )
        .absent(&[("pkg/link_pass.py", "EFF201")]),
        Step::new(
            "the linked model of another module validates assignments by a class keyword",
            vec![Action::Save(
                "pkg/link_model.py",
                LINK_MODEL.replace("(BaseModel)", "(BaseModel, validate_assignment=True)"),
            )],
        )
        .present(&[("pkg/link_model_pass.py", "EFF201")]),
        Step::new(
            "the keyword is gone again",
            vec![save("pkg/link_model.py", LINK_MODEL)],
        )
        .absent(&[("pkg/link_model_pass.py", "EFF201")]),
        Step::new(
            "a subclass in a new module configures the model",
            vec![Action::Create(
                "pkg/link_model_sub.py",
                LINK_MODEL_SUB.to_owned(),
            )],
        )
        .present(&[("pkg/link_model_pass.py", "EFF201")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/link_model_sub.py")],
        )
        .absent(&[("pkg/link_model_pass.py", "EFF201")]),
        Step::new(
            "the linked ticket's negation returns what the ticket holds",
            vec![Action::Save(
                "pkg/copy_ops.py",
                COPY_OPS.replace(
                    "        self.flag = False\n",
                    "        self.flag = False\n\n    def __neg__(self):\n        return self.part\n",
                ),
            )],
        )
        .present(&[("pkg/link_neg_pass.py", "EFF201")]),
        Step::new(
            "the ticket has no negation again",
            vec![save("pkg/copy_ops.py", COPY_OPS)],
        )
        .absent(&[("pkg/link_neg_pass.py", "EFF201")]),
    ]
}

/// The strict modes. Whether a parameter is typed, and with which class, is a fact of the callers
/// the strict modes walk (`MUT205` writes, `MUT206` reads, `MUT207` calls), and whether that class
/// defines a method a call target naming no class names is a declaration of the class's module.
fn steps_strict_modes() -> Vec<Step> {
    vec![
        Step::new(
            "the caller stops typing the object it hands the helper",
            vec![Action::Save(
                "pkg/strict_use.py",
                STRICT_USE.replace("def run(r: Registry):", "def run(r):"),
            )],
        )
        .present(&[("pkg/strict_ops.py", "MUT205")])
        .absent(&[("pkg/strict_use.py", "MUT201")]),
        Step::new(
            "the caller types it again",
            vec![save("pkg/strict_use.py", STRICT_USE)],
        )
        .present(&[("pkg/strict_use.py", "MUT201")])
        .absent(&[("pkg/strict_ops.py", "MUT205")]),
        Step::new(
            "a caller in another module binds the helpers' object to another class",
            vec![Action::Create("pkg/seal_use.py", SEAL_USE.to_owned())],
        )
        .absent(&[
            ("pkg/seal_peek.py", "MUT206"),
            ("pkg/seal_peek.py", "MUT207"),
        ]),
        Step::new(
            "the caller binds a guarded object",
            vec![Action::Save(
                "pkg/seal_use.py",
                SEAL_USE
                    .replace("def use(p: Plain):", "def use(p: Seal):")
                    .replace(
                        "import crack, peek\n",
                        "import crack, peek\nfrom pkg.seal import Seal\n",
                    ),
            )],
        )
        .present(&[
            ("pkg/seal_peek.py", "MUT206"),
            ("pkg/seal_peek.py", "MUT207"),
        ]),
        Step::new(
            "the caller binds the other class again",
            vec![save("pkg/seal_use.py", SEAL_USE)],
        )
        .absent(&[
            ("pkg/seal_peek.py", "MUT206"),
            ("pkg/seal_peek.py", "MUT207"),
        ]),
        Step::new(
            "the caller is deleted",
            vec![Action::Delete("pkg/seal_use.py")],
        )
        .present(&[
            ("pkg/seal_peek.py", "MUT206"),
            ("pkg/seal_peek.py", "MUT207"),
        ]),
        Step::new(
            "the class bound to the helper's object renames the method a target names",
            vec![save(
                "pkg/sealer.py",
                &SEALER.replace("def reseal(self):", "def close(self):"),
            )],
        )
        .absent(&[("pkg/reseal_helper.py", "MUT207")]),
        Step::new(
            "the class defines the method again",
            vec![save("pkg/sealer.py", SEALER)],
        )
        .present(&[("pkg/reseal_helper.py", "MUT207")]),
    ]
}

fn steps_aliases_and_getters() -> Vec<Step> {
    vec![
        Step::new(
            "the module alias is bound to another function",
            vec![save("pkg/alias_src.py", "_set = print\n")],
        )
        .absent(&[("pkg/alias_use.py", "MUT201")]),
        Step::new(
            "the module alias names `object.__setattr__` again",
            vec![save("pkg/alias_src.py", ALIAS_SRC)],
        )
        .present(&[("pkg/alias_use.py", "MUT201")]),
        Step::new(
            "another module rebinds the alias",
            vec![Action::Create(
                "pkg/alias_rebind.py",
                ALIAS_REBIND.to_owned(),
            )],
        )
        .absent(&[("pkg/alias_use.py", "MUT201")]),
        Step::new(
            "the module rebinding it is deleted",
            vec![Action::Delete("pkg/alias_rebind.py")],
        )
        .present(&[("pkg/alias_use.py", "MUT201")]),
        Step::new(
            "the getter returns a copy of the container",
            vec![Action::Save(
                "pkg/getter_src.py",
                GETTER_SRC.replace("return r.entries", "return list(r.entries)"),
            )],
        )
        .absent(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the getter returns the container again",
            vec![save("pkg/getter_src.py", GETTER_SRC)],
        )
        .present(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the getter returns the container of a cast of its parameter",
            vec![save(
                "pkg/getter_src.py",
                &format!(
                    "from typing import cast\n{}",
                    GETTER_SRC.replace("return r.entries", "return cast(Registry, r).entries")
                ),
            )],
        )
        .present(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the caller changes the container a pass-through function hands back",
            vec![
                save(
                    "pkg/getter_src.py",
                    &format!("{GETTER_SRC}\n\ndef same(x):\n    return x\n"),
                ),
                save(
                    "pkg/getter_use.py",
                    &GETTER_USE
                        .replace("import entries_of", "import entries_of, same")
                        .replace("entries_of(r).append(1)", "same(r.entries).append(1)"),
                ),
            ],
        )
        .present(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the pass-through function returns a copy",
            vec![save(
                "pkg/getter_src.py",
                &format!("{GETTER_SRC}\n\ndef same(x):\n    return list(x)\n"),
            )],
        )
        .absent(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the getter and its caller are back",
            vec![
                save("pkg/getter_src.py", GETTER_SRC),
                save("pkg/getter_use.py", GETTER_USE),
            ],
        )
        .present(&[("pkg/getter_use.py", "MUT201")]),
        Step::new(
            "the subclass binds the getter's name as a class attribute",
            vec![save(
                "pkg/listing_cls.py",
                &LISTING_CLS.replace("    pass\n", "    listing = []\n"),
            )],
        )
        .absent(&[("pkg/listing_use.py", "MUT201")]),
        Step::new(
            "the subclass binds the name no more",
            vec![save("pkg/listing_cls.py", LISTING_CLS)],
        )
        .present(&[("pkg/listing_use.py", "MUT201")]),
        Step::new(
            "the package re-exports a project function under the catalogued name",
            vec![
                Action::Create(
                    "pkg/natives/impl.py",
                    "def fetch():\n    return None\n".to_owned(),
                ),
                save(
                    "pkg/natives/__init__.py",
                    "from pkg.natives.impl import fetch\n",
                ),
            ],
        )
        .absent(&[("pkg/natives_use.py", "EFF101")]),
        Step::new(
            "the package binds the name no more",
            vec![save("pkg/natives/__init__.py", "")],
        )
        .present(&[("pkg/natives_use.py", "EFF101")]),
        Step::new(
            "another module calls `__setstate__` itself",
            vec![Action::Create(
                "pkg/setstate_call.py",
                SETSTATE_CALL.to_owned(),
            )],
        )
        .absent(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "the module calling it is deleted",
            vec![Action::Delete("pkg/setstate_call.py")],
        )
        .present(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "another module reads the method by its name, to call it later",
            vec![Action::Create(
                "pkg/setstate_read.py",
                SETSTATE_READ.to_owned(),
            )],
        )
        .absent(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "it names another method",
            vec![save(
                "pkg/setstate_read.py",
                &SETSTATE_READ.replace("__setstate__", "__getstate__"),
            )],
        )
        .present(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "the class gets a base of another module whose `__getstate__` builds its state",
            vec![
                Action::Create("pkg/restore_base.py", RESTORE_BASE_BUILT.to_owned()),
                save(
                    "pkg/restoring.py",
                    &RESTORING
                        .replace(
                            "import httpx\n",
                            "import httpx\n\nfrom pkg.restore_base import Base\n",
                        )
                        .replace("class Restoring:", "class Restoring(Base):"),
                ),
            ],
        )
        .absent(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "the base's `__getstate__` leaves a key out of the namespace",
            vec![save("pkg/restore_base.py", RESTORE_BASE_FILTERED)],
        )
        .present(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "it builds its state again",
            vec![save("pkg/restore_base.py", RESTORE_BASE_BUILT)],
        )
        .absent(&[("pkg/restoring.py", "EFF101")]),
        Step::new(
            "the class has no base and the base's module is deleted",
            vec![
                save("pkg/restoring.py", RESTORING),
                Action::Delete("pkg/restore_base.py"),
            ],
        )
        .present(&[("pkg/restoring.py", "EFF101")]),
    ]
}

fn steps_protocol_reads() -> Vec<Step> {
    vec![
        Step::new(
            "the protocol no longer declares the attribute read through it",
            vec![Action::Save(
                "pkg/proto.py",
                PROTO.replace("    secret: str\n", "    size: int\n"),
            )],
        )
        .present(&[("pkg/proto_use.py", "MUT203")]),
        Step::new(
            "the protocol declares the attribute again",
            vec![save("pkg/proto.py", PROTO)],
        )
        .absent(&[("pkg/proto_use.py", "MUT203")]),
    ]
}

/// `MUT110` (default on): a `Sequence` / `Mapping` parameter handed to a helper in another
/// module that changes it in place. What the helper changes is in its summary, how its
/// parameter is annotated in its declarations (`FunctionDecl::readonly_params` /
/// `mutable_params`), and the call chain of a report walks the own summaries and calls of the
/// functions in other modules down to the first one whose body makes the change
/// (`heki_rules::ChainFacts`): a helper that moves the change to or from a function it calls
/// keeps its summary but changes the chain. The callers' annotations change in their own file
/// only (Early Cutoff); a helper is also reached through a package re-export. A function
/// returning what a function of another module returns of its parameter hands the caller's
/// object back as itself when both do (`FunctionDecl::returns_param`, which completing its
/// module's declarations decides against the other module's): either one copying instead
/// changes what the caller's call hands back, and so does either function becoming a name the
/// project binds again (`ProjectDecls::call_rebound`).
fn steps_mut110() -> Vec<Step> {
    let callers_mutable = RO_CALLERS
        .replace("items: Sequence[int]", "items: list[int]")
        .replace("table: Mapping[str, int]", "table: dict[str, int]");
    let helpers_mutable = RO_HELPERS_MUTATING
        .replace(
            "def push(items, x):",
            "def push(items: list[int], x: int) -> None:",
        )
        .replace(
            "def put(table, key):",
            "def put(table: dict[str, int], key: str) -> None:",
        );
    let helpers_readonly = format!(
        "from collections.abc import Mapping, Sequence\n\n\n{}",
        RO_HELPERS_MUTATING
            .replace(
                "def push(items, x):",
                "def push(items: Sequence[int], x: int) -> None:",
            )
            .replace(
                "def put(table, key):",
                "def put(table: Mapping[str, int], key: str) -> None:",
            )
    );
    let helpers_narrowed = helpers_readonly
        .replace(
            "    items.append(x)\n",
            "    if isinstance(items, list):\n        items.append(x)\n",
        )
        .replace(
            "    table[key] = 1\n",
            "    if isinstance(table, dict):\n        table[key] = 1\n",
        );
    let low = |body: &str| RO_LOW.replace("    return sorted(values)\n", body);
    let low_resetting = low("    _reset(values)\n    values[-1] = 0\n");
    let mid_readonly = format!(
        "from collections.abc import Sequence\n\n{}",
        RO_MID.replace("def relay(values):", "def relay(values: Sequence[float]):")
    );
    let mid_commented = format!("# relays\n{RO_MID}");
    let impl_changing = RO_IMPL.replace(
        "    return [v * 2 for v in values]\n",
        "    values.reverse()\n",
    );
    vec![
        Step::new(
            "a helper in another module starts changing its parameters in place",
            vec![save("pkg/ro/helpers.py", RO_HELPERS_MUTATING)],
        )
        .present(&[("pkg/ro/callers.py", "MUT110")]),
        Step::new(
            "the callers' parameters are annotated mutable",
            vec![Action::Save("pkg/ro/callers.py", callers_mutable)],
        )
        .absent(&[("pkg/ro/callers.py", "MUT110")])
        .cutoff(),
        Step::new(
            "the callers' parameters are read-only again",
            vec![save("pkg/ro/callers.py", RO_CALLERS)],
        )
        .present(&[("pkg/ro/callers.py", "MUT110")])
        .cutoff(),
        Step::new(
            "the helper's parameters are annotated mutable: the type checker reports the arguments",
            vec![Action::Save("pkg/ro/helpers.py", helpers_mutable)],
        )
        .absent(&[("pkg/ro/callers.py", "MUT110")]),
        Step::new(
            "the helper's parameters are annotated read-only: the type checker reports the changes",
            vec![Action::Save("pkg/ro/helpers.py", helpers_readonly)],
        )
        .absent(&[("pkg/ro/callers.py", "MUT110")]),
        // The helper's annotations stay: its summary says the changes are narrowed
        // (`EffectSummary::narrowed_param_changes`).
        Step::new(
            "the read-only helper changes its parameters only under a type test, unchecked",
            vec![Action::Save("pkg/ro/helpers.py", helpers_narrowed)],
        )
        .present(&[("pkg/ro/callers.py", "MUT110")]),
        Step::new(
            "the helper's parameters are unannotated again",
            vec![save("pkg/ro/helpers.py", RO_HELPERS_MUTATING)],
        )
        .present(&[("pkg/ro/callers.py", "MUT110")]),
        Step::new(
            "the helper stops changing its parameters",
            vec![save("pkg/ro/helpers.py", RO_HELPERS)],
        )
        .absent(&[("pkg/ro/callers.py", "MUT110")]),
        Step::new(
            "a helper two modules below the caller starts sorting its parameter in place",
            vec![Action::Save("pkg/ro/low.py", low("    values.sort()\n"))],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "a comment above the call in the middle module moves the chain's second hop",
            vec![Action::Save("pkg/ro/mid.py", mid_commented.clone())],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the middle helper also changes the parameter itself: the chain ends there",
            vec![save(
                "pkg/ro/mid.py",
                &format!("{mid_commented}    values[0] = 0\n"),
            )],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the middle helper only hands the parameter on again",
            vec![Action::Save("pkg/ro/mid.py", mid_commented)],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the helper two modules below also hands the parameter to a function of its own",
            vec![Action::Save("pkg/ro/low.py", low_resetting.clone())],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the helper two modules below changes it only through that function: a third hop",
            vec![Action::Save("pkg/ro/low.py", low("    _reset(values)\n"))],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the helper two modules below changes the parameter itself again",
            vec![Action::Save("pkg/ro/low.py", low_resetting.clone())],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        // The report names the line of the change (`EffectSummary::param_inplace_sites`): a
        // comment above it moves the line while every summary stays the same.
        Step::new(
            "a comment above the helper two modules below moves the line the report names",
            vec![save(
                "pkg/ro/low.py",
                &format!("# helpers\n{low_resetting}"),
            )],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "a comment between the helper's call and its change moves only the line the report names",
            vec![save(
                "pkg/ro/low.py",
                &format!(
                    "# helpers\n{}",
                    low_resetting.replace("    values[-1] = 0\n", "    # the last one\n    values[-1] = 0\n")
                ),
            )],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the middle helper's parameter is annotated read-only: the report moves there",
            vec![Action::Save("pkg/ro/mid.py", mid_readonly)],
        )
        .present(&[("pkg/ro/mid.py", "MUT110")])
        .absent(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "the middle helper's parameter is unannotated again",
            vec![save("pkg/ro/mid.py", RO_MID)],
        )
        .present(&[("pkg/ro/stats.py", "MUT110")])
        .absent(&[("pkg/ro/mid.py", "MUT110")]),
        Step::new(
            "the helper two modules below stops changing the parameter",
            vec![save("pkg/ro/low.py", RO_LOW)],
        )
        .absent(&[("pkg/ro/stats.py", "MUT110")]),
        Step::new(
            "a function a package re-exports starts changing its parameter in place",
            vec![Action::Save("pkg/ro/impl.py", impl_changing)],
        )
        .present(&[("pkg/plot.py", "MUT110")]),
        Step::new(
            "the re-exported function copies again",
            vec![save("pkg/ro/impl.py", RO_IMPL)],
        )
        .absent(&[("pkg/plot.py", "MUT110")]),
        Step::new(
            "the package re-exports a function that changes its parameter under the same name",
            vec![save(
                "pkg/ro/__init__.py",
                "from pkg.ro.impl import scale_in_place as scale\n",
            )],
        )
        .present(&[("pkg/plot.py", "MUT110")]),
        Step::new(
            "the package re-exports the copying function again",
            vec![save("pkg/ro/__init__.py", RO_INIT)],
        )
        .absent(&[("pkg/plot.py", "MUT110")]),
        Step::new(
            "the function returning what another module's function returns copies instead",
            vec![save(
                "pkg/ro/forward.py",
                &RO_FORWARD.replace("return same(x)", "return list(x)"),
            )],
        )
        .absent(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "it returns what the other module's function returns again",
            vec![save("pkg/ro/forward.py", RO_FORWARD)],
        )
        .present(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "the function two modules below copies: what the call returns is a copy",
            vec![save("pkg/ro/same.py", "def same(x):\n    return list(x)\n")],
        )
        .absent(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "the function two modules below returns its parameter again",
            vec![save("pkg/ro/same.py", RO_SAME)],
        )
        .present(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "the module below binds that function again: the call may run another",
            vec![save(
                "pkg/ro/same.py",
                &format!("{RO_SAME}\n\ndef swap():\n    global same\n    same = list\n"),
            )],
        )
        .absent(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "it binds the function once again",
            vec![save("pkg/ro/same.py", RO_SAME)],
        )
        .present(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "the forwarding module stores another object into the function below",
            vec![save(
                "pkg/ro/forward.py",
                &format!("import pkg.ro.same as m\n{RO_FORWARD}\n\ndef swap():\n    m.same = list\n"),
            )],
        )
        .absent(&[("pkg/ro/forward_use.py", "MUT110")]),
        Step::new(
            "it stores nothing there again",
            vec![save("pkg/ro/forward.py", RO_FORWARD)],
        )
        .present(&[("pkg/ro/forward_use.py", "MUT110")]),
    ]
}

/// `MUT115`: the declarations a change below a copy reads in other modules (the copied class's
/// copy hooks, the project subclasses of the builtin containers) and a helper's summary.
fn steps_mut115() -> Vec<Step> {
    vec![
        Step::new(
            "the copied class in another module copies its children itself: the claim is open",
            vec![save("pkg/copied_node.py", COPIED_NODE_HOOKED)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the copied class leaves copying to `copy.copy` again",
            vec![save("pkg/copied_node.py", COPIED_NODE)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "a new module subclasses dict and replaces its `copy` (R2): the claim is open",
            vec![Action::Create(
                "pkg/deep_dict.py",
                "class DeepDict(dict):\n    def copy(self):\n        return {k: list(v) for k, v in self.items()}\n".to_owned(),
            )],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/deep_dict.py")],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the helper in another module starts changing the list it is handed",
            vec![save("pkg/copy_helper.py", COPY_HELPER_GROWING)],
        )
        .present(&[("pkg/copy_handed.py", "MUT115")]),
        Step::new(
            "the helper only reads it again",
            vec![save("pkg/copy_helper.py", COPY_HELPER)],
        )
        .absent(&[("pkg/copy_handed.py", "MUT115")]),
        Step::new(
            "a new module binds a `__copy__` on the copied class after its body: the claim is open",
            vec![Action::Create("pkg/copy_patch.py", COPY_PATCH.to_owned())],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the module is deleted",
            vec![Action::Delete("pkg/copy_patch.py")],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "a decorator of a new module that hands the class back decorates the copied class",
            vec![
                Action::Create("pkg/copy_deco.py", COPY_DECO.to_owned()),
                save("pkg/copied_node.py", COPIED_NODE_DECORATED),
            ],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the decorator binds a copy hook on the class: the claim is open",
            vec![save("pkg/copy_deco.py", COPY_DECO_HOOK)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the decorator only reads the class again",
            vec![save("pkg/copy_deco.py", COPY_DECO)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the copied class is no longer decorated, and the decorator's module is deleted",
            vec![
                save("pkg/copied_node.py", COPIED_NODE),
                Action::Delete("pkg/copy_deco.py"),
            ],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "a new module stores under a built name that is never a copy hook's",
            vec![Action::Create(
                "pkg/copy_fill.py",
                COPY_FILL_NO_HOOK.to_owned(),
            )],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the built name may be a copy hook's: the claim is open",
            vec![save("pkg/copy_fill.py", COPY_FILL_HOOK)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new(
            "the store goes through an instance",
            vec![save("pkg/copy_fill.py", COPY_FILL_INSTANCE)],
        )
        .present(&[("pkg/copy_user.py", "MUT115")]),
        Step::new("the module is deleted", vec![Action::Delete("pkg/copy_fill.py")])
            .present(&[("pkg/copy_user.py", "MUT115")]),
    ]
}

/// `MUT202` through the summaries' changes below a parameter's items (`ELEMENTS_PATH`), handed on
/// through a copy of a parameter (`RareOrigin::param_copy`) across modules.
fn steps_item_changes() -> Vec<Step> {
    vec![
        Step::new(
            "the helper two modules below gives the copied item a new list before changing it",
            vec![save("pkg/item_tag.py", ITEM_TAG_REBINDING)],
        )
        .absent(&[("pkg/item_user.py", "MUT202")]),
        Step::new(
            "the helper changes the item its copy shares again",
            vec![save("pkg/item_tag.py", ITEM_TAG)],
        )
        .present(&[("pkg/item_user.py", "MUT202")]),
        Step::new(
            "the relay hands the helper its parameter's copy of a copy",
            vec![save(
                "pkg/item_relay.py",
                &ITEM_RELAY.replace("tag(dict(x))", "tag(dict(dict(x)))"),
            )],
        )
        .present(&[("pkg/item_user.py", "MUT202")]),
        Step::new(
            "the relay hands the helper a new dict",
            vec![save(
                "pkg/item_relay.py",
                &ITEM_RELAY.replace("tag(dict(x))", "tag({\"tags\": []})"),
            )],
        )
        .absent(&[("pkg/item_user.py", "MUT202")]),
        Step::new(
            "the relay hands it a copy of its parameter again",
            vec![save("pkg/item_relay.py", ITEM_RELAY)],
        )
        .present(&[("pkg/item_user.py", "MUT202")]),
    ]
}

/// `MUT202` / `MUT114` return flow and `MUT208`: facts of a function in another module that a
/// caller's report reads (the wrapper's protected return, the helper's announcement), and a
/// caller's announcement after a call that a callee's report reads.
fn steps_mut114_mut202_mut208() -> Vec<Step> {
    vec![
        Step::new(
            "a cached object's method in another module stops filling a memo and records",
            vec![save("pkg/glyphs.py", GLYPHS_RECORDING)],
        )
        .present(&[("pkg/glyph_user.py", "MUT114")]),
        Step::new(
            "the method fills its memo again",
            vec![save("pkg/glyphs.py", GLYPHS)],
        )
        .absent(&[("pkg/glyph_user.py", "MUT114")]),
        Step::new(
            "the method records once, in a lazy initialization setting a flag on every way out",
            vec![save("pkg/glyphs.py", GLYPHS_RECORDING_ONCE)],
        )
        .absent(&[("pkg/glyph_user.py", "MUT114")]),
        Step::new(
            "the lazy initialization sets its flag on one path only",
            vec![save("pkg/glyphs.py", GLYPHS_RECORDING_UNTIL_SET)],
        )
        .present(&[("pkg/glyph_user.py", "MUT114")]),
        Step::new(
            "the method fills its memo once more",
            vec![save("pkg/glyphs.py", GLYPHS)],
        )
        .absent(&[("pkg/glyph_user.py", "MUT114")]),
        Step::new(
            "a new module calls `reverse()` on the cached object, whose class has no such method",
            vec![Action::Create("pkg/glyph_flip.py", GLYPH_FLIP.to_owned())],
        )
        .present(&[("pkg/glyph_flip.py", "MUT114")]),
        Step::new(
            "the class in another module defines a `reverse` that changes nothing",
            vec![save("pkg/glyphs.py", GLYPHS_REVERSING)],
        )
        .absent(&[("pkg/glyph_flip.py", "MUT114")]),
        Step::new(
            "the class drops its `reverse` again",
            vec![save("pkg/glyphs.py", GLYPHS)],
        )
        .present(&[("pkg/glyph_flip.py", "MUT114")]),
        Step::new(
            "the module calling `reverse()` is deleted",
            vec![Action::Delete("pkg/glyph_flip.py")],
        )
        .absent(&[("pkg/glyph_flip.py", "MUT114")]),
        Step::new(
            "a cached function in another module may return `None`: the report states less",
            vec![save("pkg/fields.py", FIELDS_MAYBE)],
        )
        .present(&[("pkg/fields_user.py", "MUT114")]),
        Step::new(
            "the cached function returns a list on every path again",
            vec![save("pkg/fields.py", FIELDS)],
        )
        .present(&[("pkg/fields_user.py", "MUT114")]),
        // Under R2 the list may be an instance of a project subclass: one in another module that
        // overrides `append` leaves the claim open (`ProjectDecls::method_not_overridden`).
        Step::new(
            "a new module subclasses list and overrides append",
            vec![Action::Create(
                "pkg/frozen_list.py",
                "class FrozenList(list):\n    def append(self, item):\n        pass\n".to_owned(),
            )],
        )
        .present(&[("pkg/fields_user.py", "MUT114")]),
        Step::new(
            "the subclass is deleted",
            vec![Action::Delete("pkg/frozen_list.py")],
        )
        .present(&[("pkg/fields_user.py", "MUT114")]),
        Step::new(
            "a memo method in another module hands out a copy of what it keeps",
            vec![save("pkg/memo_store.py", MEMO_STORE_COPYING)],
        )
        .absent(&[("pkg/memo_user.py", "MUT114")]),
        Step::new(
            "the method hands out the object its memo keeps again",
            vec![save("pkg/memo_store.py", MEMO_STORE)],
        )
        .present(&[("pkg/memo_user.py", "MUT114")]),
        Step::new(
            "a wrapper in another module starts returning a declared producer's value",
            vec![save("pkg/lookup.py", LOOKUP_SHARED)],
        )
        .present(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the wrapper returns an `@lru_cache` result instead",
            vec![save("pkg/lookup.py", LOOKUP_CACHED)],
        )
        .present(&[("pkg/tagger.py", "MUT114")])
        .absent(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the wrapper returns the declared producer's value on one path and the cached one on the other",
            vec![save("pkg/lookup.py", LOOKUP_BOTH)],
        )
        .present(&[("pkg/tagger.py", "MUT202"), ("pkg/tagger.py", "MUT114")]),
        Step::new(
            "the wrapper drops the declared producer's path and keeps the cached one",
            vec![save("pkg/lookup.py", LOOKUP_CACHED)],
        )
        .present(&[("pkg/tagger.py", "MUT114")])
        .absent(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the wrapper returns a fresh value again",
            vec![save("pkg/lookup.py", LOOKUP)],
        )
        .absent(&[("pkg/tagger.py", "MUT202"), ("pkg/tagger.py", "MUT114")]),
        Step::new(
            "a wrapper in another module stops copying the cached value at one tuple position",
            vec![save("pkg/pair.py", PAIR_SHARED)],
        )
        .present(&[("pkg/pair_user.py", "MUT114")]),
        Step::new(
            "the wrapper copies the value at that position again",
            vec![save("pkg/pair.py", PAIR)],
        )
        .absent(&[("pkg/pair_user.py", "MUT114")]),
        Step::new(
            "the wrapper's cached exit moves behind the test a constant argument passes",
            vec![save("pkg/pair.py", PAIR_FLIPPED)],
        )
        .present(&[("pkg/pair_picked.py", "MUT114")]),
        Step::new(
            "the cached exit moves back behind the test the argument fails",
            vec![save("pkg/pair.py", PAIR)],
        )
        .absent(&[("pkg/pair_picked.py", "MUT114")]),
        Step::new(
            "a tuple in another module loses its last element, so `[-2]` reads the cached value",
            vec![save("pkg/ends.py", ENDS)],
        )
        .present(&[("pkg/ends_user.py", "MUT114"), ("pkg/ends_sliced.py", "MUT114")]),
        Step::new(
            "the tuple gets its last element back",
            vec![save("pkg/ends.py", ENDS_LONGER)],
        )
        .absent(&[("pkg/ends_user.py", "MUT114"), ("pkg/ends_sliced.py", "MUT114")]),
        Step::new(
            "a helper in another module stops calling the invalidator",
            vec![save("pkg/announce.py", ANNOUNCE_SILENT)],
        )
        .present(&[("pkg/grow.py", "MUT208")]),
        Step::new(
            "the helper calls the invalidator again",
            vec![save("pkg/announce.py", ANNOUNCE)],
        )
        .absent(&[("pkg/grow.py", "MUT208")]),
        Step::new(
            "the only caller of a public writer in another module stops announcing",
            vec![save("pkg/grow.py", GROW_SILENT_ADOPT)],
        )
        .present(&[("pkg/nodes.py", "MUT208")]),
        Step::new(
            "the caller announces after the call again",
            vec![save("pkg/grow.py", GROW)],
        )
        .absent(&[("pkg/nodes.py", "MUT208")]),
        Step::new(
            "the caller two calls above a public writer stops announcing",
            vec![save("pkg/planter.py", PLANTER_SILENT)],
        )
        .present(&[("pkg/graft.py", "MUT208")]),
        Step::new(
            "the distant caller announces again",
            vec![save("pkg/planter.py", PLANTER)],
        )
        .absent(&[("pkg/graft.py", "MUT208")]),
        Step::new(
            "a helper in another module becomes a generator iterated after the invalidator",
            vec![save("pkg/kid_gen.py", KID_GEN_GENERATOR)],
        )
        .present(&[("pkg/kid_user.py", "MUT208")]),
        Step::new(
            "the helper returns a list again",
            vec![save("pkg/kid_gen.py", KID_GEN)],
        )
        .absent(&[("pkg/kid_user.py", "MUT208")]),
        Step::new(
            "a helper in another module starts changing its untyped argument in place",
            vec![save("pkg/kid_count.py", KID_COUNT_APPENDING)],
        )
        .present(&[("pkg/kid_stock.py", "MUT208")]),
        Step::new(
            "the helper only reads its argument again",
            vec![save("pkg/kid_count.py", KID_COUNT)],
        )
        .absent(&[("pkg/kid_stock.py", "MUT208")]),
    ]
}

/// The configuration with a second, shallow `readonly-returns` table over `Catalog.entry`,
/// with `fail` as given.
fn two_catalog_tables(fail: bool) -> String {
    format!(
        "{CONFIG}\n[[tool.heki.readonly-returns]]\nname = \"catalog-gate\"\nproducers = [\"pkg.catalog.Catalog.entry\"]\nfail = {fail}\n"
    )
}

// `MUT202` over a declared producer that is a property by its decorator's alias, read on an
// instance of a subclass defined in a third module: the alias's import decides whether reading
// the attribute calls the producer, and the module changing the value imports nothing of the
// producer's module.
const LARDER: &str = "from functools import cached_property as prop\n\n\nclass Larder:\n    @prop\n    def items(self) -> list:\n        return []\n";
const LARDER_PANTRY: &str = "from pkg.larder import Larder\n\n\nclass Pantry(Larder):\n    pass\n";
const LARDER_USER: &str =
    "from pkg.larder_pantry import Pantry\n\n\ndef stock(s: Pantry):\n    s.items.append(1)\n";

/// The configuration with a `readonly-returns` table over the property `Larder.items`.
fn larder_table() -> String {
    format!(
        "{CONFIG}\n[[tool.heki.readonly-returns]]\nname = \"larder\"\nproducers = [\"pkg.larder.Larder.items\"]\n"
    )
}

/// `MUT202` through a declared producer read as a property: whether its decorator names a
/// property is read from the declarations of the producer's module, once for every check, so an
/// edit of that module's imports alone re-checks the module changing the value.
fn steps_readonly_property_producers() -> Vec<Step> {
    let larder_as = |import: &str| LARDER.replace("from functools import cached_property", import);
    vec![
        Step::new(
            "another module changes what a declared cached property of a base class returns",
            vec![
                Action::Configure(larder_table()),
                Action::Create("pkg/larder.py", LARDER.to_owned()),
                Action::Create("pkg/larder_pantry.py", LARDER_PANTRY.to_owned()),
                Action::Create("pkg/larder_user.py", LARDER_USER.to_owned()),
            ],
        )
        .present(&[("pkg/larder_user.py", "MUT202")]),
        Step::new(
            "the decorator's alias names `typing.final` instead: reading the attribute calls nothing",
            vec![Action::Save("pkg/larder.py", larder_as("from typing import final"))],
        )
        .absent(&[("pkg/larder_user.py", "MUT202")]),
        Step::new(
            "the alias names `functools.cached_property` again",
            vec![save("pkg/larder.py", LARDER)],
        )
        .present(&[("pkg/larder_user.py", "MUT202")]),
        Step::new(
            "the alias names the builtin `property`",
            vec![Action::Save("pkg/larder.py", larder_as("from builtins import property"))],
        )
        .present(&[("pkg/larder_user.py", "MUT202")]),
    ]
}

/// `MUT202` per contract: which `readonly-returns` tables protect what a wrapper in another
/// module returns is a fact of the wrapper's summary, though the caller's report reads the same
/// with either: returning an item of the producer's value leaves it to the deep table.
fn steps_readonly_contracts() -> Vec<Step> {
    vec![
        Step::new(
            "a wrapper in another module returns a declared producer's value",
            vec![save("pkg/lookup.py", LOOKUP_SHARED)],
        )
        .present(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "a shallow table over the producer that fails the run is added",
            vec![Action::Configure(two_catalog_tables(true))],
        )
        .present(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the wrapper returns an item of the producer's value, which only the deep table protects",
            vec![save("pkg/lookup.py", LOOKUP_SHARED_ITEM)],
        )
        .present(&[("pkg/tagger.py", "MUT202")])
        .propagates(),
        Step::new(
            "the wrapper returns the producer's value itself again",
            vec![save("pkg/lookup.py", LOOKUP_SHARED)],
        )
        .present(&[("pkg/tagger.py", "MUT202")])
        .propagates(),
        Step::new(
            "the shallow table stops failing the run",
            vec![Action::Configure(two_catalog_tables(false))],
        )
        .present(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the shallow table fails the run again",
            vec![Action::Configure(two_catalog_tables(true))],
        )
        .present(&[("pkg/tagger.py", "MUT202")]),
        Step::new(
            "the shallow table is removed and the wrapper returns a fresh value",
            vec![
                Action::Configure(CONFIG.to_owned()),
                save("pkg/lookup.py", LOOKUP),
            ],
        )
        .absent(&[("pkg/tagger.py", "MUT202")]),
    ]
}

/// An `invalidation` target names a class by its module (`pkg.dials.*.level`): the writes of a
/// class that moves to another module behind a re-export are no longer its target, directly or
/// through a helper (`MUT208`).
fn steps_module_patterns() -> Vec<Step> {
    vec![
        Step::new(
            "a class a module pattern names moves to another module behind a re-export",
            vec![
                Action::Write("pkg/dials_impl.py", DIALS_IMPL.to_owned()),
                save("pkg/dials.py", DIALS_REEXPORT),
            ],
        )
        .absent(&[("pkg/dial_user.py", "MUT208")]),
        Step::new("the class moves back", vec![save("pkg/dials.py", DIALS)])
            .present(&[("pkg/dial_user.py", "MUT208")]),
    ]
}

/// The parameters of its enclosing function that a nested scope reads from closure cells are
/// parameters of the scope (`CapturedParams`): a private method's generator expression filling
/// the entries of its `self` writes the method's own receiver, which an initializer in another
/// module calls while it initializes (`MUT201`). The generator expression turns to the method's
/// other parameter, which the initializer binds to an argument, and back; then the method rebinds
/// `self` before it, so the cell is no parameter any more.
fn steps_captured_parameters() -> Vec<Step> {
    let peer = REG_LOAD.replace("any(self.entries", "any(peer.entries");
    let rebound = REG_LOAD.replace("        any(", "        self = peer\n        any(");
    vec![
        Step::new(
            "an initializer in another module calls a private method filling its own entries in a generator expression",
            vec![
                Action::Create("pkg/reg_load.py", REG_LOAD.to_owned()),
                Action::Create("pkg/reg_sub.py", REG_SUB.to_owned()),
            ],
        )
        .absent(&[("pkg/reg_sub.py", "MUT201"), ("pkg/reg_load.py", "MUT201")]),
        Step::new(
            "the generator expression fills the entries of the method's other parameter",
            vec![Action::Save("pkg/reg_load.py", peer)],
        )
        .present(&[("pkg/reg_sub.py", "MUT201")]),
        Step::new(
            "the generator expression fills the method's own entries again",
            vec![save("pkg/reg_load.py", REG_LOAD)],
        )
        .absent(&[("pkg/reg_sub.py", "MUT201")]),
        Step::new(
            "the method rebinds `self` to its other parameter before the generator expression",
            vec![Action::Save("pkg/reg_load.py", rebound)],
        )
        .present(&[("pkg/reg_sub.py", "MUT201")]),
        Step::new(
            "the method stops rebinding `self`",
            vec![save("pkg/reg_load.py", REG_LOAD)],
        )
        .absent(&[("pkg/reg_sub.py", "MUT201")]),
    ]
}

/// A helper handed a typed field starts changing it itself, besides through the allowed
/// callee, while its final summary stays the same: the writes the boundary and the owner
/// contract count are decided from the helpers' own changes (`EFF201`, `MUT201`). A change of
/// an entry of the field's value is one of the field too, unless only the allowed callee makes
/// it; an attribute write on an entry is one only while the helper does not know the entry's
/// class, which an annotation alone changes (the helper changes the same paths of its
/// parameter either way).
fn steps_indirect_helpers() -> Vec<Step> {
    let changing = RACK_OPS.replace("    empty(xs)\n", "    xs.append(1)\n    empty(xs)\n");
    let entry = RACK_OPS.replace("    empty(xs)\n", "    xs[0].append(1)\n    empty(xs)\n");
    let allowed_entry = RACK_OPS.replace("    xs.clear()\n", "    xs[0].clear()\n");
    let untyped_attr = RACK_OPS.replace("    empty(xs)\n", "    xs[0].label = 1\n    empty(xs)\n");
    let typed_attr = format!(
        "from pkg.rack import Rack\n\n\n{}",
        untyped_attr.replace("def refill(xs):", "def refill(xs: list[Rack]):")
    );
    let writes = &[
        ("pkg/rack_view.py", "EFF201"),
        ("pkg/rack_view.py", "MUT201"),
    ];
    vec![
        Step::new(
            "a helper handed a field changes an entry of it outside the allowed callee",
            vec![Action::Save("pkg/rack_ops.py", entry)],
        )
        .present(writes),
        Step::new(
            "only the allowed callee changes an entry of the field",
            vec![Action::Save("pkg/rack_ops.py", allowed_entry)],
        )
        .absent(writes),
        Step::new(
            "a helper handed a field also changes it outside the allowed callee",
            vec![Action::Save("pkg/rack_ops.py", changing)],
        )
        .present(&[
            ("pkg/rack_view.py", "EFF201"),
            ("pkg/rack_view.py", "MUT201"),
        ]),
        Step::new(
            "the helper leaves the change to the allowed callee again",
            vec![save("pkg/rack_ops.py", RACK_OPS)],
        )
        .absent(&[
            ("pkg/rack_view.py", "EFF201"),
            ("pkg/rack_view.py", "MUT201"),
        ]),
        Step::new(
            "the helper sets an attribute of an entry whose class it does not know",
            vec![Action::Save("pkg/rack_ops.py", untyped_attr)],
        )
        .present(writes),
        Step::new(
            "the helper types the entries: the attribute is their class's",
            vec![Action::Save("pkg/rack_ops.py", typed_attr)],
        )
        .absent(writes),
        Step::new(
            "the helper is back to its first form",
            vec![save("pkg/rack_ops.py", RACK_OPS)],
        )
        .absent(writes),
    ]
}

/// A method that changes its receiver in place, called on a field's value, writes the field at
/// the call, as a builtin container's changing method does, also in a helper handed the value:
/// the method's summary, in another file, decides it.
fn steps_receiver_changes() -> Vec<Step> {
    let reading = "class Shelf(list):\n    def stock(self):\n        return len(self)\n\n\nclass Rack:\n    def __init__(self):\n        self.items = Shelf()\n";
    let stocking = reading.replace("        return len(self)\n", "        self.append(1)\n");
    let direct = "from pkg.rack import Rack\n\n\ndef show(s: Rack):\n    s.items.stock()\n";
    let helper = "from pkg.rack import Shelf\n\n\ndef empty(xs):\n    xs.clear()\n\n\ndef refill(xs: Shelf):\n    xs.stock()\n    empty(xs)\n";
    let writes = &[
        ("pkg/rack_view.py", "EFF201"),
        ("pkg/rack_view.py", "MUT201"),
    ];
    vec![
        Step::new(
            "a field holds an object whose method only reads it",
            vec![
                save("pkg/rack.py", reading),
                save("pkg/rack_view.py", direct),
            ],
        )
        .absent(writes),
        Step::new(
            "the method changes its receiver: calling it on the field writes the field",
            vec![save("pkg/rack.py", &stocking)],
        )
        .present(writes),
        Step::new(
            "a helper handed the field calls the method before the allowed callee",
            vec![
                save("pkg/rack_view.py", RACK_VIEW),
                save("pkg/rack_ops.py", helper),
            ],
        )
        .present(writes),
        Step::new(
            "the method only reads its receiver again",
            vec![save("pkg/rack.py", reading)],
        )
        .absent(writes),
    ]
}

/// A cached property of a mixin reads, on the instances running a writer, what the definitions
/// their MRO finds read: a `model` property of a sibling view leaves `DeleteView`'s write
/// silent, one of a subclass of `DeleteView` in another module makes it a report, and removing
/// that property silences it again. So does a method a subclass installs (`read = Source.read`).
fn steps_self_reads_on_instances() -> Vec<Step> {
    vec![
        Step::new(
            "a subclass in another module reads a different key in its property",
            vec![save("pkg/locale_task.py", LOCALE_TASK)],
        )
        .absent(&[("pkg/locale_views.py", "MUT101")]),
        Step::new(
            "the property starts reading the key the writer changes",
            vec![Action::Save("pkg/locale_task.py", LOCALE_TASK.replace("\"model\"", "\"pk\""))],
        )
        .present(&[("pkg/locale_views.py", "MUT101")]),
        Step::new(
            "the subclass drops the property, and only a sibling view defines it",
            vec![save("pkg/locale_task.py", LOCALE_TASK_PLAIN)],
        )
        .absent(&[("pkg/locale_views.py", "MUT101")]),
        Step::new(
            "a subclass of the writer's class in another module installs a method reading the attribute",
            vec![save("pkg/install_task.py", INSTALL_TASK)],
        )
        .present(&[("pkg/install_views.py", "MUT101")]),
        Step::new(
            "the subclass installs nothing",
            vec![save("pkg/install_task.py", INSTALL_TASK_PLAIN)],
        )
        .absent(&[("pkg/install_views.py", "MUT101")]),
    ]
}

/// A mixin in another module that binds a cached property's name on every path through its body
/// replaces the property on the instances it is mixed into: the writer's `MUT101` and the
/// reader's `MUT111` go away when it starts binding `is_searchable`, come back when it binds it
/// on one side of an `if` only, go away when it binds it on both, and come back when it stops.
fn steps_replaced_cached_property() -> Vec<Step> {
    let via_term = SEARCH_BASE.replace("class BaseListing:", "class Source:\n    @property\n    def term(self):\n        return self.query\n\n\nclass BaseListing(Source):")
        .replace("return bool(self.query)", "return bool(self.term)");
    let split = format!("{SEARCH_MIXIN_ONE_PATH}    else:\n        term = 'fixed'\n");
    vec![
        Step::new(
            "a writer and a reader of a cached property no class replaces",
            Vec::new(),
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "a mixin earlier in the MRO binds the property's name",
            vec![save("pkg/search_mixin.py", SEARCH_MIXIN)],
        )
        .absent(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the mixin binds it on one side of an `if` only",
            vec![save("pkg/search_mixin.py", SEARCH_MIXIN_ONE_PATH)],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the mixin binds it on both sides of the `if`",
            vec![save("pkg/search_mixin.py", SEARCH_MIXIN_BOTH_PATHS)],
        )
        .absent(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the cached property and its dependency can both run",
            vec![
                save("pkg/search_base.py", &via_term),
                save("pkg/search_mixin.py", &format!("{SEARCH_MIXIN_ONE_PATH}        term = 'fixed'\n")),
            ],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "move the dependency's replacement to the opposite arm",
            vec![save("pkg/search_mixin.py", &split)],
        )
        .absent(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the getter uses super to skip the mixin",
            vec![save("pkg/search_base.py", &via_term.replace("self.term", "super().term"))],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the getter uses self again and a subclass restores it before the mixin",
            vec![
                save("pkg/search_base.py", &via_term),
                save("pkg/search_reader.py", &format!("{SEARCH_READER}\n\nfrom pkg.search_base import BaseListing\n\n\nclass Restored(PageIndex):\n    is_searchable = BaseListing.is_searchable\n")),
            ],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "removing the subclass leaves just the split bindings",
            vec![save("pkg/search_reader.py", SEARCH_READER)],
        )
        .absent(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the class discards a dataclass field with no default",
            vec![save("pkg/search_mixin.py", &format!("from dataclasses import dataclass, field\n{}", split
                .replace("class PageListingMixin", "@dataclass(init=False)\nclass PageListingMixin")
                .replace("is_searchable = True", "is_searchable: bool = field(init=False)")))],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "the mixin stops binding it",
            vec![save("pkg/search_mixin.py", SEARCH_MIXIN_PLAIN), save("pkg/search_base.py", SEARCH_BASE)],
        )
        .present(&[
            ("pkg/search_views.py", "MUT101"),
            ("pkg/search_reader.py", "MUT111"),
        ]),
        Step::new(
            "an assignment can hide the writer under a runtime guard",
            vec![save("pkg/search_views.py", &format!("import os\n{SEARCH_VIEWS}\n    if os.environ.get('SEARCH'):\n        set_query = None\n"))],
        )
        .present(&[("pkg/search_reader.py", "MUT111")]),
        Step::new(
            "the writer overwrites the class attribute before any branch",
            vec![save("pkg/search_views.py", &SEARCH_VIEWS.replace("    def set_query", "    set_query = None\n    def set_query"))],
        )
        .present(&[("pkg/search_reader.py", "MUT111")]),
        Step::new(
            "the writer is only replaced for type checking",
            vec![save("pkg/search_views.py", &format!("from typing import TYPE_CHECKING\n{SEARCH_VIEWS}\n    if TYPE_CHECKING:\n        set_query = None\n"))],
        )
        .present(&[("pkg/search_reader.py", "MUT111")]),
    ]
}

/// A mixin's reader of a cached property is reported only when a class running it reaches the
/// write's attribute through the getter: another module mixing it into the subclass whose
/// `model` property reads `self.kwargs` makes the report, and dropping that class removes it.
fn steps_reader_classes() -> Vec<Step> {
    vec![
        Step::new(
            "the mixin runs only on a view whose `model` is `None`",
            Vec::new(),
        )
        .absent(&[("pkg/feature_mixin.py", "MUT111")])
        .present(&[("pkg/feature_views.py", "MUT101")]),
        Step::new(
            "another module mixes it into the subclass with the `model` property",
            vec![save("pkg/feature_classes.py", FEATURE_CLASSES_TASK)],
        )
        .present(&[("pkg/feature_mixin.py", "MUT111")]),
        Step::new(
            "that class goes away again",
            vec![save("pkg/feature_classes.py", FEATURE_CLASSES)],
        )
        .absent(&[("pkg/feature_mixin.py", "MUT111")]),
    ]
}

/// A class's family includes the methods it inherits: the inherited writer's report appears in
/// the base class's file when a subclass in another module starts caching what it writes, and
/// goes away when the subclass overrides the writer. A private writer of the base that a
/// subclass's `__init__` calls initializes in two phases. A lazy initialization in a subclass
/// follows whether the helper of a base class's mixin, the only reader, initializes lazily, and
/// a fill of keys found missing whether such a helper reads the dict by item alone.
fn steps_inherited_writers() -> Vec<Step> {
    let overriding = format!(
        "{LABELED_CACHED}\n    def rename(self, name):\n        self.name = name\n        del self.label\n"
    );
    vec![
        Step::new(
            "a subclass in another module caches what an inherited method writes",
            vec![save("pkg/labeled.py", LABELED_CACHED)],
        )
        .present(&[("pkg/named.py", "MUT101")]),
        Step::new(
            "the subclass overrides the writer and invalidates the cache",
            vec![Action::Save("pkg/labeled.py", overriding)],
        )
        .absent(&[("pkg/named.py", "MUT101"), ("pkg/labeled.py", "MUT101")]),
        Step::new(
            "the subclass no longer caches",
            vec![save("pkg/labeled.py", LABELED)],
        )
        .absent(&[("pkg/named.py", "MUT101")]),
        Step::new(
            "an `__init__` of a subclass in another module calls the base's private writer",
            vec![save("pkg/grid.py", GRID_RESETTING)],
        )
        .absent(&[("pkg/sheet.py", "MUT101")]),
        Step::new(
            "the subclass's `__init__` stops calling it",
            vec![save("pkg/grid.py", GRID_INITIALIZING)],
        )
        .present(&[("pkg/sheet.py", "MUT101")]),
        Step::new(
            "the mixin helper a cached property reads through stops initializing lazily",
            vec![save("pkg/conn_mixin.py", CONN_MIXIN_READING)],
        )
        .present(&[("pkg/conn_pooled.py", "MUT101")]),
        Step::new(
            "the helper initializes lazily again",
            vec![save("pkg/conn_mixin.py", CONN_MIXIN)],
        )
        .absent(&[
            ("pkg/conn_pooled.py", "MUT101"),
            ("pkg/conn_mixin.py", "MUT101"),
        ]),
        Step::new(
            "the mixin helper a cached property reads a dict through starts taking its length",
            vec![save("pkg/blob_mixin.py", BLOB_MIXIN_COUNTING)],
        )
        .present(&[("pkg/blob_loader.py", "MUT101")]),
        Step::new(
            "the helper reads the dict by item again",
            vec![save("pkg/blob_mixin.py", BLOB_MIXIN)],
        )
        .absent(&[("pkg/blob_loader.py", "MUT101")]),
        Step::new(
            "the loader starts filling the keys a falsy get finds, which may hold an item",
            vec![save("pkg/blob_loader.py", BLOB_LOADER_GETTING)],
        )
        .present(&[("pkg/blob_loader.py", "MUT101")]),
        Step::new(
            "the loader fills the keys not in the dict again",
            vec![save("pkg/blob_loader.py", BLOB_LOADER)],
        )
        .absent(&[("pkg/blob_loader.py", "MUT101")]),
    ]
}

/// The joined reads of the hash include the length in both versions. On the writer's
/// instances only its own item load and the base's first term matter.
#[test]
fn lsp_diagnostics_equal_a_full_check_when_the_hash_changes_its_own_reads() {
    let base = r#"class Base:
    def __init__(self):
        self.fields = {0: 1}

    def key(self):
        return len(self.fields)

    def __hash__(self):
        return hash((self.fields[0], self.key()))
"#;
    let writer = r#"from pkg.base import Base


class Writer(Base):
    def key(self):
        return self.fields[0]

    def add(self, k):
        if k not in self.fields:
            self.fields[k] = 2
"#;
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/base.py", base.to_owned()),
        ("pkg/writer.py", writer.to_owned()),
    ];
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT107\"]\n";
    let s = Session::start_with("lsp_oracle_local_hash_reads", config, files, false);
    let changed = |term: &str| Action::Save("pkg/base.py", base.replace("self.fields[0]", term));
    let caught = base.replace(
        "return hash((self.fields[0], self.key()))",
        "try:\n            return hash(self.key())\n        except KeyError:\n            return 0",
    );
    let writes = &[("pkg/writer.py", "MUT107")];
    run_steps(
        s,
        &[
            Step::new("the hash reads only present items", Vec::new()).absent(writes),
            Step::new(
                "the hash tests membership",
                vec![changed("1 in self.fields")],
            )
            .present(writes),
            Step::new(
                "the hash reads only items again",
                vec![save("pkg/base.py", base)],
            )
            .absent(writes),
            Step::new(
                "a handler in the base catches a missing item in the override",
                vec![Action::Save("pkg/base.py", caught)],
            )
            .present(writes),
            Step::new(
                "the call is outside the handler again",
                vec![save("pkg/base.py", base)],
            )
            .absent(writes),
        ],
    );
}

/// `MUT107`: what a hash and an initializer in other modules decide for a writer in a subclass:
/// the hash starts hashing the changed attribute whole, the base's private helper starts reaching
/// the subclass's writer from `__init__` through a helper of the class in between (then a public
/// method calls that helper too, so the writer runs after initialization), and that class defines
/// `__eq__` alone.
fn steps_hash_writers() -> Vec<Step> {
    let whole = STAMP.replace(" ^ len(self.parts)", "");
    let loading = whole.replace("self.loaded = True", "self._prepare(parts)");
    let refreshing =
        format!("{loading}\n    def refresh(self, parts):\n        self._prepare(parts)\n");
    vec![
        Step::new(
            "the hash in another module hashes the changed list whole",
            vec![Action::Save("pkg/stamp.py", whole)],
        )
        .present(&[("pkg/stamped.py", "MUT107")]),
        Step::new(
            "initialization reaches the writer through private helpers in two other modules",
            vec![Action::Save("pkg/stamp.py", loading)],
        )
        .absent(&[("pkg/stamped.py", "MUT107")]),
        Step::new(
            "a public method there also calls the helper in between",
            vec![Action::Save("pkg/stamp.py", refreshing)],
        )
        .present(&[("pkg/stamped.py", "MUT107")]),
        Step::new(
            "the hash reads the list's length again",
            vec![save("pkg/stamp.py", STAMP)],
        )
        .present(&[("pkg/stamped.py", "MUT107")]),
        Step::new(
            "a class in another module between them defines `__eq__` alone",
            vec![save("pkg/stamp_middle.py", STAMP_MIDDLE_EQ)],
        )
        .absent(&[("pkg/stamped.py", "MUT107")]),
        Step::new(
            "the class in between stops defining it",
            vec![save("pkg/stamp_middle.py", STAMP_MIDDLE)],
        )
        .present(&[("pkg/stamped.py", "MUT107")]),
    ]
}

/// `MUT112`: what a function returns reaches its callers through a wrapper in another module
/// (`EffectSummary::return_origins`), also when the wrapper hands it a call's result
/// (`ReturnOrigins::returned`), a call's constant argument rules out the returns a test of the
/// parameter keeps from it (`ReturnOrigins::ways`), a store in `self.<attr>` follows the in-place changes
/// that the methods of its class family make in other modules (`heki_rules::family_readers`), and a
/// `raise ... from None` follows a helper returning the caught exception.
fn steps_mut112() -> Vec<Step> {
    vec![
        // The summaries carry the facts of `MUT112` and `MUT113` only while a rule reads them
        // (`OptInFacts`): a configuration selecting them again re-indexes with the facts.
        Step::new(
            "MUT112 and MUT113 are no longer selected, and the function two modules below stops copying its argument",
            vec![
                Action::Configure(CONFIG.replace(", \"MUT112\", \"MUT113\"", "")),
                save("pkg/own_prepare.py", OWN_PREPARE_SAME),
            ],
        )
        .absent(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "MUT112 and MUT113 are selected again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "the function two modules below stops copying its argument",
            vec![save("pkg/own_prepare.py", OWN_PREPARE_SAME)],
        )
        .present(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "the function copies its argument again",
            vec![save("pkg/own_prepare.py", OWN_PREPARE)],
        )
        .absent(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "the wrapper hands the function the result of another call of it",
            vec![save("pkg/own_wrap.py", OWN_WRAP_NESTED)],
        )
        .absent(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "the function under the nested call stops copying its argument",
            vec![save("pkg/own_prepare.py", OWN_PREPARE_SAME)],
        )
        .present(&[("pkg/own_use.py", "MUT112")]),
        Step::new(
            "the function copies its argument again, and the wrapper calls it once",
            vec![
                save("pkg/own_prepare.py", OWN_PREPARE),
                save("pkg/own_wrap.py", OWN_WRAP),
            ],
        )
        .absent(&[("pkg/own_use.py", "MUT112")]),
        // The callee returns a new object or its argument either way; only the test choosing
        // between them changes (`ReturnOrigins::ways`).
        Step::new(
            "the callee in another module stops testing the parameter the call passes a constant for",
            vec![save("pkg/own_pick.py", OWN_PICK_UNTESTED)],
        )
        .present(&[("pkg/own_pick_use.py", "MUT112")]),
        Step::new(
            "the callee tests the parameter again",
            vec![save("pkg/own_pick.py", OWN_PICK)],
        )
        .absent(&[("pkg/own_pick_use.py", "MUT112")]),
        Step::new(
            "a subclass method in another module starts sorting the stored list in place",
            vec![save("pkg/own_sub.py", OWN_SUB_SORTING)],
        )
        .present(&[("pkg/own_base.py", "MUT112")]),
        Step::new(
            "the subclass method only reads the list again",
            vec![save("pkg/own_sub.py", OWN_SUB)],
        )
        .absent(&[("pkg/own_base.py", "MUT112")]),
        // The raise stays the same; only what the helper returns for the caught exception
        // changes (`ReturnOrigins::params`).
        Step::new(
            "the helper in another module starts returning the caught exception for its own class",
            vec![save("pkg/own_wrap_error.py", OWN_WRAP_ERROR_SAME)],
        )
        .present(&[("pkg/own_raise.py", "MUT112")]),
        Step::new(
            "the helper builds a new exception on every path again",
            vec![save("pkg/own_wrap_error.py", OWN_WRAP_ERROR)],
        )
        .absent(&[("pkg/own_raise.py", "MUT112")]),
    ]
}

/// `MUT111`: the readers of a cached property follow its writers in other modules (the stale
/// writes of a file, `heki_rules::stale_writes_by_file`): an invalidation added and removed, the
/// writer moving, and a subclass's override that starts and stops reaching the writer through
/// `super()`, `super(SafeJournal, self)` or a mixin's `super()` (`safe_headline` is reported only
/// while one does; `headline` stays).
fn steps_mut111() -> Vec<Step> {
    let moved = JOURNAL.replace(
        "    def refresh",
        "    # Replace every entry.\n    def refresh",
    );
    let two_argument = SAFE_JOURNAL_DELEGATING.replace("super()", "super(SafeJournal, self)");
    vec![
        Step::new(
            "a reader in another module of a cached property left stale",
            Vec::new(),
        )
        .present(&[("pkg/headline.py", "MUT111"), ("pkg/journal.py", "MUT101")]),
        Step::new(
            "the writer invalidates the cached property",
            vec![save("pkg/journal.py", JOURNAL_INVALIDATING)],
        )
        .absent(&[("pkg/headline.py", "MUT111"), ("pkg/journal.py", "MUT101")]),
        Step::new(
            "the writer stops invalidating it, one line lower",
            vec![Action::Save("pkg/journal.py", moved)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
        Step::new(
            "the subclass's override reaches the writer through `super()`",
            vec![save("pkg/safe_journal.py", SAFE_JOURNAL_DELEGATING)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
        Step::new(
            "the override replaces the writer again",
            vec![save("pkg/safe_journal.py", SAFE_JOURNAL)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
        Step::new(
            "the override reaches the writer through `super(SafeJournal, self)`",
            vec![Action::Save("pkg/safe_journal.py", two_argument)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
        Step::new(
            "a mixin before the base class reaches the writer through `super()`",
            vec![save("pkg/safe_journal.py", SAFE_JOURNAL_MIXIN)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
        Step::new(
            "the override replaces the writer once more",
            vec![save("pkg/safe_journal.py", SAFE_JOURNAL)],
        )
        .present(&[("pkg/headline.py", "MUT111")]),
    ]
}

const ABC_BOARD: &str = "from collections.abc import Mapping\nfrom functools import cached_property\n\n\nclass Board:\n    def __init__(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n\n    @cached_property\n    def title(self) -> str:\n        return self.raw.get(\"k\", \"\")\n\n    def replace(self, raw: dict[str, str], rows: Mapping[str, str]) -> None:\n        self.raw = raw\n        for _ in rows:\n            pass\n";
const ABC_HEADING: &str = "from pkg.abc_board import Board\n\n\ndef heading(board: Board) -> str:\n    return board.title\n";
const ABC_ROWS: &str = "class Rows:\n    def __iter__(self):\n        return iter(())\n";
const ABC_ROWS_MAPPING: &str = "from collections.abc import Mapping\n\n\nclass Rows(Mapping):\n    def __getitem__(self, key):\n        raise KeyError(key)\n\n    def __len__(self):\n        return 0\n\n    def __iter__(self):\n        return iter(())\n";
const ABC_ROWS_REGISTERED: &str = "from collections.abc import Mapping\n\n\nclass Rows:\n    def __iter__(self):\n        return iter(())\n\n\nMapping.register(Rows)\n";

/// The tier of `MUT101` and of the `MUT111` reader behind it on a value of `Mapping` follows the
/// classes other files make one (`ProjectDecls::implementers`): the CLI's tier turns heuristic
/// when another file's class starts deriving from `Mapping` with its own `__iter__`, which the
/// writer runs after the write, and exact when it stops; then the same when the file registers
/// the class with `Mapping`, and stops. The server's tier must follow each save.
fn steps_container_abcs() -> Vec<Step> {
    const BOTH: &[(&str, &str)] = &[
        ("pkg/abc_board.py", "MUT101"),
        ("pkg/abc_heading.py", "MUT111"),
    ];
    vec![
        Step::new(
            "a writer iterating a `Mapping` after leaving a cached property stale, and its reader",
            vec![
                Action::Create("pkg/abc_board.py", ABC_BOARD.to_owned()),
                Action::Create("pkg/abc_heading.py", ABC_HEADING.to_owned()),
                Action::Create("pkg/abc_rows.py", ABC_ROWS.to_owned()),
            ],
        )
        .present(BOTH),
        Step::new(
            "another file's class derives from `Mapping` and binds `__iter__`",
            vec![save("pkg/abc_rows.py", ABC_ROWS_MAPPING)],
        )
        .present(BOTH),
        Step::new(
            "the class derives from nothing again",
            vec![save("pkg/abc_rows.py", ABC_ROWS)],
        )
        .present(BOTH),
        Step::new(
            "the file registers the class with `Mapping`",
            vec![save("pkg/abc_rows.py", ABC_ROWS_REGISTERED)],
        )
        .present(BOTH),
        Step::new(
            "the `register` call goes",
            vec![save("pkg/abc_rows.py", ABC_ROWS)],
        )
        .present(BOTH),
    ]
}

/// `MUT118`: a deep copy follows the sentinel, the class, and the tests in other modules (the
/// declarations its check reads, and the sentinel tests of each file,
/// `heki_rules::sentinel_tests_in`): the sentinel becomes one that copies as itself and back,
/// the class gains a copy hook and loses it, the test goes and comes back a line lower (its
/// related location moves), a new module deep-copies an instance of a subclass, and another
/// deep-copies a holder whose typed attribute keeps the dataclass while the dataclass gains a
/// copy hook and loses it, then a third a list of the dataclass, the same way. For a Python
/// 3.15 target, the help names `builtins.sentinel` while the sentinel's module binds `sentinel`
/// itself.
fn steps_mut118() -> Vec<Step> {
    let lower = MARK_TESTS.replace("def given", "# The field was given.\ndef given");
    let py315 = CONFIG.replacen(
        "name = \"t\"\n",
        "name = \"t\"\nrequires-python = \">=3.15\"\n",
        1,
    );
    vec![
        Step::new(
            "a deep copy of a dataclass whose default is a sentinel another module tests",
            Vec::new(),
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the sentinel copies as itself",
            vec![save("pkg/marks.py", MARKS_SENTINEL)],
        )
        .absent(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the sentinel is an `object()` again",
            vec![save("pkg/marks.py", MARKS)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the class gains `__deepcopy__`",
            vec![save("pkg/marked_spec.py", MARKED_SPEC_HOOKED)],
        )
        .absent(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the class loses it",
            vec![save("pkg/marked_spec.py", MARKED_SPEC)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the test module compares with `None` instead",
            vec![save("pkg/mark_tests.py", MARK_TESTS_NONE)],
        )
        .absent(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the test comes back, a line lower",
            vec![Action::Save("pkg/mark_tests.py", lower)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the test moves again",
            vec![save("pkg/mark_tests.py", MARK_TESTS)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the testing function is renamed to a name of the same length",
            vec![save(
                "pkg/mark_tests.py",
                &MARK_TESTS.replace("def given", "def check"),
            )],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new("and back", vec![save("pkg/mark_tests.py", MARK_TESTS)])
            .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "a new module deep-copies an instance of a subclass",
            vec![Action::Create("pkg/mark_sub.py", MARK_SUB.to_owned())],
        )
        .present(&[
            ("pkg/mark_sub.py", "MUT118"),
            ("pkg/mark_copies.py", "MUT118"),
        ]),
        Step::new(
            "a new module deep-copies a holder whose typed attribute keeps the dataclass",
            vec![Action::Create("pkg/mark_holder.py", MARK_HOLDER.to_owned())],
        )
        .present(&[("pkg/mark_holder.py", "MUT118")]),
        Step::new(
            "the dataclass gains `__deepcopy__` again",
            vec![save("pkg/marked_spec.py", MARKED_SPEC_HOOKED)],
        )
        .absent(&[("pkg/mark_holder.py", "MUT118")]),
        Step::new(
            "and loses it",
            vec![save("pkg/marked_spec.py", MARKED_SPEC)],
        )
        .present(&[("pkg/mark_holder.py", "MUT118")]),
        Step::new(
            "a new module deep-copies a list of the dataclass",
            vec![Action::Create("pkg/mark_list.py", MARK_LIST.to_owned())],
        )
        .present(&[("pkg/mark_list.py", "MUT118")]),
        Step::new(
            "the dataclass gains `__deepcopy__` once more",
            vec![save("pkg/marked_spec.py", MARKED_SPEC_HOOKED)],
        )
        .absent(&[("pkg/mark_list.py", "MUT118")]),
        Step::new(
            "and loses it again",
            vec![save("pkg/marked_spec.py", MARKED_SPEC)],
        )
        .present(&[("pkg/mark_list.py", "MUT118")]),
        Step::new(
            "the target becomes Python 3.15",
            vec![Action::Configure(py315)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the sentinel's module imports a `sentinel` of its own",
            vec![save("pkg/marks.py", MARKS_MOCKED)],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new("and drops it", vec![save("pkg/marks.py", MARKS)])
            .present(&[("pkg/mark_copies.py", "MUT118")]),
        Step::new(
            "the target is the default again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/mark_copies.py", "MUT118")]),
    ]
}

/// `MUT119`: an item store through a property of a class in another module, by the final fact
/// of its getter: the getter returns a copy of its field, then the field itself, then a copy it
/// also keeps on the instance. Then an item store on what a function returns, two modules above
/// the function building it, when only the kind it builds changes. Then an append to what a
/// function returns whose callee in another module calls it back: the server recomputes the
/// caller with the edited callee as one SCC, as a full build does.
fn steps_mut119() -> Vec<Step> {
    vec![
        Step::new(
            "an item store on the copy a property in another module returns",
            Vec::new(),
        )
        .present(&[("pkg/lost_use.py", "MUT119")]),
        Step::new(
            "the getter returns its field",
            vec![save("pkg/lost_settings.py", LOST_SETTINGS_FIELD)],
        )
        .absent(&[("pkg/lost_use.py", "MUT119")]),
        Step::new(
            "the getter returns a copy again",
            vec![save("pkg/lost_settings.py", LOST_SETTINGS)],
        )
        .present(&[("pkg/lost_use.py", "MUT119")]),
        Step::new(
            "the getter keeps the copy on the instance",
            vec![save("pkg/lost_settings.py", LOST_SETTINGS_KEPT)],
        )
        .absent(&[("pkg/lost_use.py", "MUT119")]),
        Step::new(
            "and returns a copy it does not keep",
            vec![save("pkg/lost_settings.py", LOST_SETTINGS)],
        )
        .present(&[
            ("pkg/lost_use.py", "MUT119"),
            ("pkg/lost_item.py", "MUT119"),
        ]),
        Step::new(
            "the function two modules below builds a set",
            vec![save("pkg/lost_make.py", LOST_MAKE_SET)],
        )
        .absent(&[("pkg/lost_item.py", "MUT119")]),
        Step::new(
            "and a dict again",
            vec![save("pkg/lost_make.py", LOST_MAKE)],
        )
        .present(&[("pkg/lost_item.py", "MUT119")]),
        Step::new(
            "a function calling its caller back builds a list instead of a set",
            vec![save("pkg/lost_loop_collect.py", LOST_LOOP_COLLECT_NEW)],
        )
        .absent(&[("pkg/lost_loop_rebuild.py", "MUT119")]),
        Step::new(
            "and stops calling back",
            vec![save("pkg/lost_loop_collect.py", LOST_LOOP_COLLECT_ALONE)],
        )
        .present(&[("pkg/lost_loop_rebuild.py", "MUT119")]),
    ]
}

const TABLE_BASE: &str = "class Base:\n    pass\n";
const TABLE_BASE_UNKNOWN: &str = "from unknown_lib import Base\n";
const TABLES: &str = "import functools\n\nfrom pkg.table_base import Base\n\n\nclass Listed(Base):\n    pass\n\n\nclass CachedListed(Listed):\n    @functools.lru_cache(maxsize=None)\n    def rows(self, k: str) -> list[str]:\n        return [k, \"id\"]\n";
const TABLE_USER: &str = "from pkg.tables import Listed\n\n\ndef add(table: Listed, k):\n    xs = table.rows(k)\n    xs.append(\"x\")\n    return xs\n";

/// `MUT114`: the targets of a call decided by a module the caller does not import: the
/// receiver's class defines no such method and its base is a project class, so the call runs
/// the cached method of the one subclass with it; once that module imports the base from a
/// module heki knows nothing of, the base may define the method, and the server changes the
/// report's certainty with the CLI.
fn steps_mut114_targets() -> Vec<Step> {
    vec![
        Step::new(
            "a change of what a cached method of a subclass returns",
            vec![
                Action::Create("pkg/table_base.py", TABLE_BASE.to_owned()),
                Action::Create("pkg/tables.py", TABLES.to_owned()),
                Action::Create("pkg/table_user.py", TABLE_USER.to_owned()),
            ],
        )
        .present(&[("pkg/table_user.py", "MUT114")]),
        Step::new(
            "the base of the receiver's class becomes one heki knows nothing of",
            vec![save("pkg/table_base.py", TABLE_BASE_UNKNOWN)],
        )
        .present(&[("pkg/table_user.py", "MUT114")]),
        Step::new(
            "the base is a project class again",
            vec![save("pkg/table_base.py", TABLE_BASE)],
        )
        .present(&[("pkg/table_user.py", "MUT114")]),
    ]
}

/// The blocking helper of `pkg/low.py` with a module-level cache that it reads (`False`) or
/// clears (`True`) after its blocking call, so that the call keeps its position.
fn low_with_cache(clears: bool) -> String {
    let use_cache = if clears { "clear()" } else { "get(url)" };
    format!(
        "# network helpers\nimport requests\n\nCACHE = {{}}\n\n\ndef fetch(url):\n    response = requests.get(url)\n    CACHE.{use_cache}\n    return response\n# done\n"
    )
}

/// Queue capacities: a `put` waits only on a queue known to be bounded, which the module
/// building the queue, the callers binding a parameter, and the class family's own stores
/// decide, each possibly in another module than the `put`.
fn steps_queue_capacity() -> Vec<Step> {
    vec![
        Step::new(
            "the module building a queue another module's class stores gives it a maxsize",
            vec![save(
                "pkg/q_owner.py",
                &Q_OWNER.replace("queue.Queue()", "queue.Queue(maxsize=8)"),
            )],
        )
        .present(&[("pkg/q_publish.py", "EFF101 [heuristic]")]),
        Step::new(
            "it builds the queue unbounded again",
            vec![save("pkg/q_owner.py", Q_OWNER)],
        )
        .absent(&[("pkg/q_publish.py", "EFF101 [heuristic]")]),
        Step::new(
            "the caller of an async def putting on its parameter passes an unbounded queue",
            vec![save(
                "pkg/q_run.py",
                &Q_RUN.replace("queue.Queue(5)", "queue.Queue()"),
            )],
        )
        .absent(&[("pkg/q_drain.py", "EFF101 [heuristic]")]),
        Step::new(
            "it passes a bounded queue again",
            vec![save("pkg/q_run.py", Q_RUN)],
        )
        .present(&[("pkg/q_drain.py", "EFF101 [heuristic]")]),
        Step::new(
            "a subclass in another module defines the constant bounding the queue again",
            vec![save(
                "pkg/q_small.py",
                &Q_SMALL.replace("label = \"small\"", "_MAX = 0"),
            )],
        )
        .absent(&[("pkg/q_halt.py", "EFF101 [heuristic]")]),
        Step::new(
            "the subclass leaves the constant to its base again",
            vec![save("pkg/q_small.py", Q_SMALL)],
        )
        .present(&[("pkg/q_halt.py", "EFF101 [heuristic]")]),
        Step::new(
            "the module a global copies its queue from, and a function imports it from, bounds it",
            vec![save(
                "pkg/q_events.py",
                &Q_EVENTS.replace("queue.Queue()", "queue.Queue(4)"),
            )],
        )
        .present(&[
            ("pkg/q_mirror.py", "EFF101 [heuristic]"),
            ("pkg/q_local.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "it builds the queue unbounded again",
            vec![save("pkg/q_events.py", Q_EVENTS)],
        )
        .absent(&[
            ("pkg/q_mirror.py", "EFF101 [heuristic]"),
            ("pkg/q_local.py", "EFF101 [heuristic]"),
        ]),
    ]
}

/// `MUT113`: a generator's report follows the methods of its class family in other modules that
/// change the container it iterates (`heki_rules::family_readers`), where they change it (the
/// places other files show, `shown_places`), and what its callers in other modules do with it
/// (`EffectSummary::result_iterations`, `CallSite::result_held`).
fn steps_mut113() -> Vec<Step> {
    let moved = SUB_DROP_CHANGING.replace(
        "        self.by_node.pop",
        "        # Forget the node.\n        self.by_node.pop",
    );
    let snapshot = SUBSCRIPTIONS.replace(
        "yield from self.by_node.values()",
        "yield from list(self.by_node.values())",
    );
    let reading = SUB_OPS.replace("    table.pop(node, None)", "    return table.get(node)");
    let pruning = TALLY_USE.replace("        n += 1\n", "        t.remove(k)\n");
    let pruning_another = TALLY_USE
        .replace("def total(t: Tally):", "def total(t: Tally, other: Tally):")
        .replace("        n += 1\n", "        other.remove(k)\n");
    let suspending =
        TALLY_COUNTING.replace("        n += 1\n", "        n += 1\n        yield n\n");
    let keeping = TALLY_USE.replace(
        "    n = 0\n    for k in t._walk():\n        n += 1\n    return n\n",
        "    t.cursor = t._walk()\n    return 0\n",
    );
    let stepping = TALLY_USE.replace(
        "    for k in t._walk():\n",
        "    g = t._walk()\n    next(g)\n    for k in g:\n",
    );
    vec![
        Step::new(
            "a subclass in another module changes the dict a kept generator iterates",
            vec![save("pkg/sub_drop.py", SUB_DROP_CHANGING)],
        )
        .present(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "a comment above the subclass's change moves it a line down",
            vec![Action::Save("pkg/sub_drop.py", moved)],
        )
        .present(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "the generator iterates a snapshot",
            vec![Action::Save("pkg/subscriptions.py", snapshot)],
        )
        .absent(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "the generator iterates the dict itself again",
            vec![save("pkg/subscriptions.py", SUBSCRIPTIONS)],
        )
        .present(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "the subclass hands the dict to a helper of a third module that changes it",
            vec![save("pkg/sub_drop.py", SUB_DROP_HANDING)],
        )
        .present(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "the helper only reads the dict",
            vec![Action::Save("pkg/sub_ops.py", reading)],
        )
        .absent(&[("pkg/subscriptions.py", "MUT113")]),
        Step::new(
            "a loop in another module over a private generator changes the dict it iterates",
            vec![Action::Save("pkg/tally_use.py", pruning)],
        )
        .present(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the loop removes the keys from another tally instead",
            vec![Action::Save("pkg/tally_use.py", pruning_another)],
        )
        .absent(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the other module keeps the generator instead",
            vec![Action::Save("pkg/tally_use.py", keeping)],
        )
        .present(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the other module only counts the items again",
            vec![save("pkg/tally_use.py", TALLY_USE)],
        )
        .absent(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the other module steps the generator by hand before counting the rest",
            vec![Action::Save("pkg/tally_use.py", stepping)],
        )
        .present(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the other module counts every item again",
            vec![save("pkg/tally_use.py", TALLY_USE)],
        )
        .absent(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "a helper iterates the generator and a function keeps the helper's result",
            vec![save("pkg/tally_use.py", TALLY_COUNTING)],
        )
        .absent(&[("pkg/tally.py", "MUT113")]),
        Step::new(
            "the helper suspends inside its loop",
            vec![Action::Save("pkg/tally_use.py", suspending)],
        )
        .present(&[("pkg/tally.py", "MUT113")]),
    ]
}

/// `EFF109`: the holder follows the locks its callees in another module take (their summaries'
/// `LockFacts::acquires`): a base-class helper stops and starts taking the lock a subclass method
/// holds, and the holder of a module global starts passing the argument that leads another
/// helper to it. It also follows the names they bind (`LockFacts::rebinds`) and the tests of
/// state on the way to the lock (`CallSite::state_tests`), and the summaries carry the facts
/// only while the rule is selected (`OptInFacts`). The exact tier follows whether the helper
/// takes the lock on every return (`LockAcquire::on_every_return`), and a report goes when a
/// method of the other module gives the lock back first (`LockFacts::gives_back`).
fn steps_eff109() -> Vec<Step> {
    let more = LOCK_POOL.replace(
        "            return 1\n\n\ndef refill",
        "            return 1\n\n    def checked_size(self):\n        if self.closed:\n            return 0\n        return self.size()\n\n\ndef reset():\n    global LOCK\n    LOCK = threading.Lock()\n\n\ndef refill",
    );
    let resetting = "from pkg.lock_pool import LOCK, Pool, refill, reset\n\n\nclass Spool(Pool):\n    def grow(self):\n        return self.size()\n\n\ndef drain():\n    with LOCK:\n        reset()\n        return refill(force=True)\n";
    let one_path = LOCK_POOL.replace(
        "    def size(self):\n        with self._lock:\n            return 1\n",
        "    def size(self):\n        if self.ready:\n            with self._lock:\n                return 1\n        return 0\n",
    );
    let pausing = LOCK_POOL.replace(
        "\n\ndef refill",
        "\n    def pause(self):\n        self._lock.release()\n\n\ndef refill",
    );
    let paused = LOCK_USE.replace(
        "        with self._lock:\n            return self.size()\n",
        "        with self._lock:\n            self.pause()\n            return self.size()\n",
    );
    let wrapped = "from pkg.lock_pool import LOCK, Pool, refill\n\n\nclass Spool(Pool):\n    def grow(self):\n        with self._lock:\n            self.closed = True\n            return self.checked_size()\n\n\ndef drain():\n    with LOCK:\n        return refill()\n";
    vec![
        Step::new(
            "the base class's helper in another module stops taking the lock",
            vec![save("pkg/lock_pool.py", LOCK_POOL_PLAIN)],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the helper takes the lock again",
            vec![save("pkg/lock_pool.py", LOCK_POOL)],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the subclass stops holding the lock, and the other holder passes the argument that \
             leads the helper to the global lock",
            vec![save("pkg/lock_use.py", LOCK_USE_FORCED)],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the helper no longer takes the global lock",
            vec![save(
                "pkg/lock_pool.py",
                &LOCK_POOL.replace(
                    "        with LOCK:\n            return 1\n",
                    "        return 1\n",
                ),
            )],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "EFF109 is ignored, and the helper's module changes",
            vec![
                Action::Configure(CONFIG.replace(
                    "[tool.heki.lint]\n",
                    "[tool.heki.lint]\nignore = [\"EFF109\"]\n",
                )),
                Action::Save("pkg/lock_pool.py", format!("# Pools.\n{LOCK_POOL}")),
            ],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "EFF109 is no longer ignored",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the other holder calls a function of the helper's module that binds the global lock \
             again before the helper takes it",
            vec![
                Action::Save("pkg/lock_pool.py", more.clone()),
                save("pkg/lock_use.py", resetting),
            ],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "that function no longer binds the lock",
            vec![Action::Save(
                "pkg/lock_pool.py",
                more.replace(
                    "    global LOCK\n    LOCK = threading.Lock()\n",
                    "    pass\n",
                ),
            )],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the subclass holds the lock, sets a flag, and calls a wrapper of the other module \
             that tests it before the helper",
            vec![
                Action::Save("pkg/lock_pool.py", more.clone()),
                save("pkg/lock_use.py", wrapped),
            ],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the wrapper no longer tests the flag",
            vec![Action::Save(
                "pkg/lock_pool.py",
                more.replace("        if self.closed:\n            return 0\n", ""),
            )],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "both files as they were",
            vec![
                save("pkg/lock_pool.py", LOCK_POOL),
                save("pkg/lock_use.py", LOCK_USE),
            ],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the helper takes the lock on one path only: the report is heuristic",
            vec![Action::Save("pkg/lock_pool.py", one_path)],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the helper takes it on every return again: the report is exact",
            vec![save("pkg/lock_pool.py", LOCK_POOL)],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "the subclass calls a method of the base class that gives the lock back first",
            vec![
                Action::Save("pkg/lock_pool.py", pausing.clone()),
                Action::Save("pkg/lock_use.py", paused),
            ],
        )
        .absent(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "that method no longer gives the lock back",
            vec![Action::Save(
                "pkg/lock_pool.py",
                pausing.replace("        self._lock.release()\n", "        pass\n"),
            )],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
        Step::new(
            "both files as they were again",
            vec![
                save("pkg/lock_pool.py", LOCK_POOL),
                save("pkg/lock_use.py", LOCK_USE),
            ],
        )
        .present(&[("pkg/lock_use.py", "EFF109")]),
    ]
}

/// `EFF110`: the fan-out follows what the coroutines it starts use in another module
/// (`EffectSummary::exclusive_uses`): the coroutine stops reading, reads again, and reads under a
/// lock.
fn steps_eff110() -> Vec<Step> {
    vec![
        Step::new(
            "the coroutine in another module stops reading the reader",
            vec![save("pkg/fan_read.py", FAN_READ_NOTHING)],
        )
        .absent(&[("pkg/fan_use.py", "EFF110")]),
        Step::new(
            "the coroutine reads it again",
            vec![save("pkg/fan_read.py", FAN_READ)],
        )
        .present(&[("pkg/fan_use.py", "EFF110")]),
        Step::new(
            "the coroutine reads it under a lock",
            vec![save("pkg/fan_read.py", FAN_READ_LOCKED)],
        )
        .absent(&[("pkg/fan_use.py", "EFF110")]),
        Step::new(
            "the coroutine reads it without the lock again",
            vec![save("pkg/fan_read.py", FAN_READ)],
        )
        .present(&[("pkg/fan_use.py", "EFF110")]),
    ]
}

/// `EFF112`: whether a call's result is in a set's order comes from the callee's summary
/// (`EffectSummary::set_order`), and whether the writer keeps it from the writer's own call: the
/// builder in another module sorts and stops sorting, the writer sorts the keys and stops. An
/// attribute holds the order stored in it for the readers of every module: the module storing
/// it sorts and stops sorting, which no summary of the reader's calls shows. The place of a
/// returned tuple holding the order comes from the callee's summary too. A sort's key named by
/// a function of the module is read only while no module binds the name to another object.
fn steps_eff112() -> Vec<Step> {
    vec![
        Step::new(
            "the sort in another module ends its key with the element",
            vec![save("pkg/order_ties_src.py", ORDER_TIES_SRC_TOTAL)],
        )
        .absent(&[("pkg/order_ties_use.py", "EFF112")]),
        Step::new(
            "it sorts by a key that may tie two elements",
            vec![save("pkg/order_ties_src.py", ORDER_TIES_SRC_LOWER)],
        )
        .present(&[("pkg/order_ties_use.py", "EFF112")]),
        Step::new(
            "it sorts by another key that may tie two elements",
            vec![save("pkg/order_ties_src.py", ORDER_TIES_SRC)],
        )
        .present(&[("pkg/order_ties_use.py", "EFF112")]),
        Step::new(
            "another module binds the sort's key function to a key that may tie",
            vec![save("pkg/order_key_patch.py", ORDER_KEY_REBOUND)],
        )
        .present(&[("pkg/order_key.py", "EFF112")]),
        Step::new(
            "it only reads the key function again",
            vec![save("pkg/order_key_patch.py", ORDER_KEY_READ)],
        )
        .absent(&[("pkg/order_key.py", "EFF112")]),
        Step::new(
            "the module storing the attribute sorts the set first",
            vec![save("pkg/order_keep.py", ORDER_KEEP_SORTED)],
        )
        .absent(&[("pkg/order_kept_use.py", "EFF112")]),
        Step::new(
            "it stores the set's order again",
            vec![save("pkg/order_keep.py", ORDER_KEEP)],
        )
        .present(&[("pkg/order_kept_use.py", "EFF112")]),
        Step::new(
            "the builder in another module sorts the set first",
            vec![save("pkg/order_src.py", ORDER_SRC_SORTED)],
        )
        .absent(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the builder iterates the set again",
            vec![save("pkg/order_src.py", ORDER_SRC)],
        )
        .present(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the writer sorts the keys",
            vec![save("pkg/order_use.py", ORDER_USE_SORTED)],
        )
        .absent(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the writer stops sorting them",
            vec![save("pkg/order_use.py", ORDER_USE)],
        )
        .present(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the exception class in another module shows a text of its own",
            vec![save("pkg/order_errs.py", ORDER_ERRS_SHOWN)],
        )
        .absent(&[("pkg/order_raise.py", "EFF112")]),
        Step::new(
            "it shows its message again",
            vec![save("pkg/order_errs.py", ORDER_ERRS)],
        )
        .present(&[("pkg/order_raise.py", "EFF112")]),
        Step::new(
            "it derives from a class showing a text of its own",
            vec![save("pkg/order_errs.py", ORDER_ERRS_PLAIN)],
        )
        .absent(&[("pkg/order_raise.py", "EFF112")]),
        Step::new(
            "it derives from the builtin exception again",
            vec![save("pkg/order_errs.py", ORDER_ERRS)],
        )
        .present(&[("pkg/order_raise.py", "EFF112")]),
        Step::new(
            "the builder returns the dict at the place the writer reads",
            vec![
                save("pkg/order_src.py", ORDER_SRC_PAIR),
                save("pkg/order_use.py", ORDER_USE_ROWS),
            ],
        )
        .present(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "it returns the dict at the other place",
            vec![save("pkg/order_src.py", ORDER_SRC_SWAPPED)],
        )
        .absent(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the builder and the writer of the dict alone again",
            vec![
                save("pkg/order_src.py", ORDER_SRC),
                save("pkg/order_use.py", ORDER_USE),
            ],
        )
        .present(&[("pkg/order_use.py", "EFF112")]),
    ]
}

/// `EFF114`: whether a call in the `try` body runs a call cycle comes from the summaries of the
/// functions it calls (`EffectSummary::call_cycle`): the module below starts calling back into
/// the handler's module, closing a cycle, and stops again.
fn steps_eff114() -> Vec<Step> {
    vec![
        Step::new(
            "the module below calls back into the handler's module",
            vec![save("pkg/rec_walk.py", REC_WALK_BACK)],
        )
        .present(&[("pkg/rec_handler.py", "EFF114")]),
        Step::new(
            "the module below stops calling back",
            vec![save("pkg/rec_walk.py", REC_WALK)],
        )
        .absent(&[("pkg/rec_handler.py", "EFF114")]),
        Step::new(
            "the exit status constant of another module becomes a string",
            vec![save("pkg/rec_status_codes.py", REC_STATUS_CODES_TEXT)],
        )
        .present(&[("pkg/rec_status.py", "EFF114")]),
        Step::new(
            "it is an integer again",
            vec![save("pkg/rec_status_codes.py", REC_STATUS_CODES)],
        )
        .absent(&[("pkg/rec_status.py", "EFF114")]),
        Step::new(
            "it is bound twice",
            vec![save("pkg/rec_status_codes.py", REC_STATUS_CODES_REBOUND)],
        )
        .present(&[("pkg/rec_status.py", "EFF114")]),
        Step::new(
            "it is bound once again",
            vec![save("pkg/rec_status_codes.py", REC_STATUS_CODES)],
        )
        .absent(&[("pkg/rec_status.py", "EFF114")]),
    ]
}

/// `EFF115`: whether the function a thread and `filter` are handed creates a coroutine comes
/// from its declaration in another module, which changes between `def` and `async def`.
fn steps_eff115() -> Vec<Step> {
    vec![
        Step::new(
            "the handed function becomes an async def",
            vec![save("pkg/coro_jobs.py", CORO_JOBS_ASYNC)],
        )
        .present(&[("pkg/coro_use.py", "EFF115")]),
        Step::new(
            "the handed function becomes a plain def again",
            vec![save("pkg/coro_jobs.py", CORO_JOBS)],
        )
        .absent(&[("pkg/coro_use.py", "EFF115")]),
    ]
}

/// `EFF117`: whether the subclass's write is reported comes from the base class's module, whose
/// thread writes the state holding the lock (and stores the constant the subclass stores, or
/// not), whose helper takes the lock, and which starts the thread. The locked write's line, which
/// the report shows, moves there too. Whether a module
/// list cleared without the lock is reported comes from a third module, which starts or stops
/// running the locked writer on a thread: neither the writer nor the guarded states change. It
/// also comes from a thread class's subclass whose `run` calls the writer, and from the base
/// class in a module of its own, which stops or starts being a thread class. Whether a base
/// class's method is reported comes from the subclass's module, whose calls of it hold the lock
/// or not, and from the sibling subclass's module, where a class derives from both or not. A
/// reset made before the subclass starts the thread is reported once the base class's module
/// starts it too. A scheduler's writes on the one generation thread of its manager are reported
/// once the base class's module stops testing the thread, the manager's module starts it
/// without the test, another module starts a second thread running the unlocked writer, the
/// manager's constructor runs the unlocked writer after it starts the thread, or the scheduler's
/// class body binds the container its constructor no longer binds. Whether the module list's
/// clearing function is reported comes from the module calling it, whose call holds the list's
/// lock, a lock of its own, or none, from a module handing it to a process or calling it, and
/// from whether the base class's method a subclass's constructor calls starts the thread before
/// the constructor's write. Whether a claim's unlocked write is reported comes from a subclass
/// in another module that replaces the writing method or calls it through `super()`.
fn steps_eff117() -> Vec<Step> {
    let unlocked = LOCKED_BASE.replace(
        "        with self._lock:\n            self.count += 1\n",
        "        self.count += 1\n",
    );
    let storing_zero = LOCKED_BASE.replace(
        "            self.count += 1\n",
        "            self.count = 0\n",
    );
    let unstarted = LOCKED_BASE.replace(
        "        threading.Thread(target=self._tick).start()\n",
        "        self._tick()\n",
    );
    let coroutine = LOCKED_BASE.replace("    def _tick(self):", "    async def _tick(self):");
    let on_condition = LOCKED_BASE
        .replace(
            "        self._lock = threading.Lock()\n",
            "        self._lock = threading.Lock()\n        self._cond = threading.Condition(self._lock)\n",
        )
        .replace(
            "        with self._lock:\n            self.count += 1\n",
            "        with self._cond:\n            self.count += 1\n",
        );
    let own_condition =
        on_condition.replace("threading.Condition(self._lock)", "threading.Condition()");
    let starting_use = format!(
        "import threading\n\n{}        threading.Thread(target=self._tick).start()\n",
        LOCKED_USE
    );
    let unthreaded_base = LOCKED_LIST_BASE.replace("(threading.Thread)", "");
    let untested_base = ONE_BASE.replace(
        "self._thread is not None and self._thread.is_alive()",
        "False",
    );
    let untested_start =
        ONE_MANAGER.replace("        if self.is_running():\n            return\n", "");
    let second_thread = format!(
        "import threading\n\n{ONE_SERVE}    threading.Thread(target=manager.scheduler.add, args=(2,)).start()\n"
    );
    let prime = |calls: &str| {
        ONE_MANAGER.replace(
            "        self._thread = None\n",
            &format!(
                "        self._thread = None\n{calls}\n    def _prime(self):\n        self.scheduler.add(0)\n"
            ),
        )
    };
    let primed_then_started = prime("        self._prime()\n        self.start()\n");
    let started_then_primed = prime("        self.start()\n        self._prime()\n");
    let class_waiting = ONE_SCHEDULER
        .replace("        self.waiting = {}\n", "")
        .replace(
            "class Scheduler:\n",
            "class Scheduler:\n    waiting: dict = {}\n\n",
        );
    let unheld_reset =
        LOCKED_LIST_RESET.replace("    with _lock:\n        clear()\n", "    clear()\n");
    let spawn = |call: &str| {
        format!(
            "import multiprocessing\n\nfrom pkg.locked_list_clear import clear\n\n\ndef spawn():\n    {call}\n"
        )
    };
    let kept = LOCKED_BASE.replace(
        "        self.count = 0\n\n    def start(self):\n        threading.Thread(target=self._tick).start()\n",
        "        self.count = 0\n        self._t = threading.Thread(target=self._tick)\n\n    def start(self):\n        self._t.start()\n",
    );
    let kept_unstarted = kept.replace(
        "        self._t.start()\n",
        "        self._t.daemon = True\n",
    );
    let claim_super = CLAIM_LOCKED.replace(
        "        with self._lock:\n            self.held = False\n",
        "        super().release()\n",
    );
    let other_reset = LOCKED_LIST_RESET.replace("    with _lock:\n", "    with _other:\n");
    let unfed = LOCKED_LIST_FEED.replace("        add(\"fed\")\n", "        print(\"fed\")\n");
    let on_thread = format!(
        "import threading\n\n{}",
        LOCKED_LIST_RUN.replace(
            "    add(line)\n",
            "    threading.Thread(target=add, args=(line,)).start()\n",
        )
    );
    let stopped = format!("{TIMER_THREAD}\n    def stop(self):\n        self._clear()\n");
    let both = format!(
        "{}\n\nclass Both(LoopTimer, ThreadTimer):\n    pass\n",
        TIMER_LOOP.replace(
            "from pkg.timer_base import Base\n",
            "from pkg.timer_base import Base\nfrom pkg.timer_thread import ThreadTimer\n",
        )
    );
    vec![
        Step::new(
            "the thread's writer in another module stops holding the lock",
            vec![save("pkg/locked_base.py", &unlocked)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "it holds the lock again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the thread's writer stores the constant the subclass stores",
            vec![save("pkg/locked_base.py", &storing_zero)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "it increments the count again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the lines above the locked write move",
            vec![save(
                "pkg/locked_base.py",
                &format!("# counters\n{LOCKED_BASE}"),
            )],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the subclass takes the lock through the base class's helper",
            vec![save("pkg/locked_use.py", LOCKED_USE_HELD)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the subclass writes without the lock again",
            vec![save("pkg/locked_use.py", LOCKED_USE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the thread's writer holds a condition made on the lock: the report names the lock",
            vec![save("pkg/locked_base.py", &on_condition)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the condition gets a lock of its own: the report names the condition",
            vec![save("pkg/locked_base.py", &own_condition)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the condition is made on the lock again",
            vec![save("pkg/locked_base.py", &on_condition)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the thread's writer holds the lock again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the thread's target becomes a coroutine function, which a thread only creates",
            vec![save("pkg/locked_base.py", &coroutine)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "it is a plain function again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the base class no longer starts the thread",
            vec![save("pkg/locked_base.py", &unstarted)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the subclass starts the thread after resetting the count",
            vec![save("pkg/locked_use.py", &starting_use)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the base class starts it too, so it can run before the reset",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the base class stops starting it again",
            vec![save("pkg/locked_base.py", &unstarted)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "the subclass no longer starts it",
            vec![save("pkg/locked_use.py", LOCKED_USE)],
        )
        .absent(&[("pkg/locked_use.py", "EFF117")]),
        Step::new(
            "a subclass's constructor writes the state after the base class's method it calls",
            vec![Action::Create("pkg/locked_init.py", LOCKED_INIT.to_owned())],
        )
        .absent(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the base class's method in another module starts the thread again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the base class's constructor makes the thread and keeps it, and its method starts it",
            vec![save("pkg/locked_base.py", &kept)],
        )
        .present(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the base class's method no longer starts the thread its constructor made",
            vec![save("pkg/locked_base.py", &kept_unstarted)],
        )
        .absent(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the base class's method starts a thread of its own again",
            vec![save("pkg/locked_base.py", LOCKED_BASE)],
        )
        .present(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the base class's method runs the writer itself again",
            vec![save("pkg/locked_base.py", &unstarted)],
        )
        .absent(&[("pkg/locked_init.py", "EFF117")]),
        Step::new(
            "the subclass's constructor goes away",
            vec![Action::Delete("pkg/locked_init.py")],
        ),
        Step::new(
            "a module list is appended to holding a lock, cleared elsewhere, and run directly",
            vec![
                Action::Create("pkg/locked_list.py", LOCKED_LIST.to_owned()),
                Action::Create("pkg/locked_list_clear.py", LOCKED_LIST_CLEAR.to_owned()),
                Action::Create("pkg/locked_list_run.py", LOCKED_LIST_RUN.to_owned()),
            ],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "a third module runs the locked writer on a thread",
            vec![save("pkg/locked_list_run.py", &on_thread)],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "a fourth module hands the clearing function to a process",
            vec![Action::Create(
                "pkg/locked_list_spawn.py",
                spawn("multiprocessing.Process(target=clear).start()"),
            )],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "it calls the clearing function itself",
            vec![save("pkg/locked_list_spawn.py", &spawn("clear()"))],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the fourth module goes away",
            vec![Action::Delete("pkg/locked_list_spawn.py")],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "it runs the writer directly again",
            vec![save("pkg/locked_list_run.py", LOCKED_LIST_RUN)],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the `run` of a subclass of a thread class in another module calls the locked writer",
            vec![
                Action::Create("pkg/locked_list_base.py", LOCKED_LIST_BASE.to_owned()),
                Action::Create("pkg/locked_list_feed.py", LOCKED_LIST_FEED.to_owned()),
            ],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the base class stops being a thread class",
            vec![save("pkg/locked_list_base.py", &unthreaded_base)],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "it is a thread class again",
            vec![save("pkg/locked_list_base.py", LOCKED_LIST_BASE)],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the thread's `run` stops calling the locked writer",
            vec![save("pkg/locked_list_feed.py", &unfed)],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "a subclass calls a base method holding its lock and a sibling calls it without one",
            vec![
                Action::Create("pkg/timer_base.py", TIMER_BASE.to_owned()),
                Action::Create("pkg/timer_thread.py", TIMER_THREAD.to_owned()),
                Action::Create("pkg/timer_loop.py", TIMER_LOOP.to_owned()),
            ],
        )
        .absent(&[("pkg/timer_base.py", "EFF117")]),
        Step::new(
            "the subclass also calls the method without its lock",
            vec![save("pkg/timer_thread.py", &stopped)],
        )
        .present(&[("pkg/timer_base.py", "EFF117")]),
        Step::new(
            "it calls the method only holding its lock again",
            vec![save("pkg/timer_thread.py", TIMER_THREAD)],
        )
        .absent(&[("pkg/timer_base.py", "EFF117")]),
        Step::new(
            "a class in the sibling's module derives from both subclasses",
            vec![save("pkg/timer_loop.py", &both)],
        )
        .present(&[("pkg/timer_base.py", "EFF117")]),
        Step::new(
            "the class deriving from both is gone",
            vec![save("pkg/timer_loop.py", TIMER_LOOP)],
        )
        .absent(&[("pkg/timer_base.py", "EFF117")]),
        Step::new(
            "a scheduler only the generation thread runs, started after a base class's test",
            vec![
                Action::Create("pkg/one_scheduler.py", ONE_SCHEDULER.to_owned()),
                Action::Create("pkg/one_base.py", ONE_BASE.to_owned()),
                Action::Create("pkg/one_manager.py", ONE_MANAGER.to_owned()),
                Action::Create("pkg/one_serve.py", ONE_SERVE.to_owned()),
            ],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the base class's test no longer tests the thread",
            vec![save("pkg/one_base.py", &untested_base)],
        )
        .present(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "it tests the thread again",
            vec![save("pkg/one_base.py", ONE_BASE)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the manager starts the thread without the test",
            vec![save("pkg/one_manager.py", &untested_start)],
        )
        .present(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "it tests before the start again",
            vec![save("pkg/one_manager.py", ONE_MANAGER)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "a second thread runs the unlocked writer",
            vec![save("pkg/one_serve.py", &second_thread)],
        )
        .present(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the second thread is gone",
            vec![save("pkg/one_serve.py", ONE_SERVE)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the manager's constructor runs the unlocked writer before it starts the thread",
            vec![save("pkg/one_manager.py", &primed_then_started)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "it runs the unlocked writer after the start",
            vec![save("pkg/one_manager.py", &started_then_primed)],
        )
        .present(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the constructor no longer calls it",
            vec![save("pkg/one_manager.py", ONE_MANAGER)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the scheduler's class body binds the container its constructor no longer binds",
            vec![save("pkg/one_scheduler.py", &class_waiting)],
        )
        .present(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the constructor binds it again",
            vec![save("pkg/one_scheduler.py", ONE_SCHEDULER)],
        )
        .absent(&[("pkg/one_scheduler.py", "EFF117")]),
        Step::new(
            "the thread's `run` calls the locked writer again",
            vec![save("pkg/locked_list_feed.py", LOCKED_LIST_FEED)],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the only call of the clearing function, in another module, holds the list's lock",
            vec![Action::Create(
                "pkg/locked_list_reset.py",
                LOCKED_LIST_RESET.to_owned(),
            )],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the call stops holding the lock",
            vec![save("pkg/locked_list_reset.py", &unheld_reset)],
        )
        .present(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the call holds a lock of the calling module, which counts as any lock",
            vec![save("pkg/locked_list_reset.py", &other_reset)],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "the call holds the list's lock again",
            vec![save("pkg/locked_list_reset.py", LOCKED_LIST_RESET)],
        )
        .absent(&[("pkg/locked_list_clear.py", "EFF117")]),
        Step::new(
            "a claim's subclass in another module replaces the unlocked writer without calling it",
            vec![
                Action::Create("pkg/claim_base.py", CLAIM_BASE.to_owned()),
                Action::Create("pkg/claim_locked.py", CLAIM_LOCKED.to_owned()),
            ],
        )
        .absent(&[("pkg/claim_base.py", "EFF117")]),
        Step::new(
            "the subclass's method calls the base class's through `super()`",
            vec![save("pkg/claim_locked.py", &claim_super)],
        )
        .present(&[("pkg/claim_base.py", "EFF117")]),
        Step::new(
            "it replaces it again",
            vec![save("pkg/claim_locked.py", CLAIM_LOCKED)],
        )
        .absent(&[("pkg/claim_base.py", "EFF117")]),
    ]
}

// A cache whose entries a `guarded-by` contract guards with its lock (`MUT201`): its own module
// writes them holding the lock, and a subclass in another module calls the private clearing
// method holding the lock, a lock of its own, or none.
const GB_CACHE: &str = "import threading\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n        self._other = threading.Lock()\n        self.entries: dict[str, int] = {}\n\n    def put(self, key: str) -> None:\n        with self._lock:\n            self.entries[key] = 1\n\n    def _clear(self) -> None:\n        self.entries.clear()\n";
const GB_USE: &str = "from pkg.gb_cache import Cache\n\n\nclass Store(Cache):\n    def reset(self) -> None:\n        with self._lock:\n            self._clear()\n";
// A private helper writing the entries of a cache it is handed, holding a module lock, and a
// function in another module calling it.
const GB_LIB: &str = "import threading\n\nfrom pkg.gb_cache import Cache\n\n_LOCK = threading.Lock()\n\n\ndef _clear(cache: Cache) -> None:\n    with _LOCK:\n        cache.entries = {}\n";
const GB_RUN: &str = "from pkg.gb_cache import Cache\nfrom pkg.gb_lib import _clear\n\n\ndef run(cache: Cache) -> None:\n    _clear(cache)\n";

/// `guarded-by` on `write-owners`: whether the private clearing method's write is reported comes
/// from the module calling it, whose call holds the contract's lock, a lock of its own (unlike
/// `EFF117`, another lock is no lock of the contract), or none; and whether the class's own
/// write holds the lock comes from the attribute the class file binds it to, renamed away from
/// the contract's lock and back. With a module's lock, whether the write a function makes
/// through the helper of another module holds it comes from that module's write through the
/// cache it is handed.
fn steps_guarded_by() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"gb\"\ntargets = [\"pkg.gb_cache.Cache.entries\"]\nguarded-by = \"pkg.gb_cache.Cache._lock\"\n"
    );
    let other_use = GB_USE.replace("with self._lock:", "with self._other:");
    let unheld_use = GB_USE.replace(
        "        with self._lock:\n            self._clear()",
        "        self._clear()",
    );
    let renamed = GB_CACHE.replace("self._lock", "self._mutex");
    let module_lock = format!(
        "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"gb\"\ntargets = [\"pkg.gb_cache.Cache.entries\"]\nguarded-by = \"pkg.gb_lib._LOCK\"\n"
    );
    let unheld_lib = GB_LIB.replace("    with _LOCK:\n        cache", "    cache");
    vec![
        Step::new(
            "the subclass calls the clearing method holding the contract's lock",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/gb_cache.py", GB_CACHE.to_owned()),
                Action::Create("pkg/gb_use.py", GB_USE.to_owned()),
            ],
        )
        .absent(&[("pkg/gb_cache.py", "MUT201"), ("pkg/gb_use.py", "MUT201")]),
        Step::new(
            "the call holds a lock of the subclass's own instead",
            vec![save("pkg/gb_use.py", &other_use)],
        )
        .present(&[("pkg/gb_use.py", "MUT201")]),
        Step::new(
            "the call holds no lock",
            vec![save("pkg/gb_use.py", &unheld_use)],
        )
        .present(&[("pkg/gb_use.py", "MUT201")]),
        Step::new(
            "the call holds the contract's lock again",
            vec![save("pkg/gb_use.py", GB_USE)],
        )
        .absent(&[("pkg/gb_use.py", "MUT201")]),
        Step::new(
            "the class file renames the lock attribute: its own write holds no lock of the contract",
            vec![save("pkg/gb_cache.py", &renamed)],
        )
        .present(&[("pkg/gb_cache.py", "MUT201")]),
        Step::new(
            "the lock attribute gets its name back",
            vec![save("pkg/gb_cache.py", GB_CACHE)],
        )
        .absent(&[("pkg/gb_cache.py", "MUT201"), ("pkg/gb_use.py", "MUT201")]),
        Step::new(
            "a module's lock guards the entries: a helper writes the cache it is handed holding it",
            vec![
                Action::Delete("pkg/gb_use.py"),
                Action::Configure(module_lock),
                Action::Create("pkg/gb_lib.py", GB_LIB.to_owned()),
                Action::Create("pkg/gb_run.py", GB_RUN.to_owned()),
            ],
        )
        .absent(&[("pkg/gb_run.py", "MUT201")]),
        Step::new(
            "the helper writes the cache holding no lock",
            vec![save("pkg/gb_lib.py", &unheld_lib)],
        )
        .present(&[("pkg/gb_run.py", "MUT201")]),
        Step::new(
            "the helper holds the module's lock again",
            vec![save("pkg/gb_lib.py", GB_LIB)],
        )
        .absent(&[("pkg/gb_run.py", "MUT201")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/gb_run.py"),
                Action::Delete("pkg/gb_lib.py"),
                Action::Delete("pkg/gb_cache.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

// A cache whose entries a `guarded-by` contract on `read-owners` guards with its lock (`MUT203`):
// its own module reads them holding the lock, and a subclass in another module calls the private
// sizing method holding the lock, a lock of its own, or none.
const GBR_CACHE: &str = "import threading\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n        self._other = threading.Lock()\n        self.entries: dict[str, int] = {}\n\n    def get(self, key: str) -> int | None:\n        with self._lock:\n            return self.entries.get(key)\n\n    def _size(self) -> int:\n        return len(self.entries)\n";
const GBR_USE: &str = "from pkg.gbr_cache import Cache\n\n\nclass Store(Cache):\n    def size(self) -> int:\n        with self._lock:\n            return self._size()\n";

/// `guarded-by` on `read-owners`: whether the private sizing method's read is reported comes from
/// the module calling it, whose call holds the contract's lock, a lock of its own, or none; and
/// whether the class's own read holds the lock comes from the attribute the class file binds it
/// to, renamed away from the contract's lock and back.
fn steps_guarded_by_reads() -> Vec<Step> {
    let contract = format!(
        "{CONFIG}\n[[tool.heki.read-owners]]\nname = \"gbr\"\ntargets = [\"pkg.gbr_cache.Cache.entries\"]\nguarded-by = \"pkg.gbr_cache.Cache._lock\"\n"
    );
    let other_use = GBR_USE.replace("with self._lock:", "with self._other:");
    let unheld_use = GBR_USE.replace(
        "        with self._lock:\n            return self._size()",
        "        return self._size()",
    );
    let renamed = GBR_CACHE.replace("self._lock", "self._mutex");
    vec![
        Step::new(
            "the subclass calls the sizing method holding the contract's lock",
            vec![
                Action::Configure(contract),
                Action::Create("pkg/gbr_cache.py", GBR_CACHE.to_owned()),
                Action::Create("pkg/gbr_use.py", GBR_USE.to_owned()),
            ],
        )
        .absent(&[("pkg/gbr_cache.py", "MUT203"), ("pkg/gbr_use.py", "MUT203")]),
        Step::new(
            "the call holds a lock of the subclass's own instead",
            vec![save("pkg/gbr_use.py", &other_use)],
        )
        .present(&[("pkg/gbr_use.py", "MUT203")]),
        Step::new(
            "the call holds no lock",
            vec![save("pkg/gbr_use.py", &unheld_use)],
        )
        .present(&[("pkg/gbr_use.py", "MUT203")]),
        Step::new(
            "the call holds the contract's lock again",
            vec![save("pkg/gbr_use.py", GBR_USE)],
        )
        .absent(&[("pkg/gbr_use.py", "MUT203")]),
        Step::new(
            "the class file renames the lock attribute: its own read holds no lock of the contract",
            vec![save("pkg/gbr_cache.py", &renamed)],
        )
        .present(&[("pkg/gbr_cache.py", "MUT203")]),
        Step::new(
            "the lock attribute gets its name back",
            vec![save("pkg/gbr_cache.py", GBR_CACHE)],
        )
        .absent(&[("pkg/gbr_cache.py", "MUT203"), ("pkg/gbr_use.py", "MUT203")]),
        Step::new(
            "the files and the contract are removed",
            vec![
                Action::Delete("pkg/gbr_use.py"),
                Action::Delete("pkg/gbr_cache.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// `EFF116`: whether a call's callees are generator functions comes from their declarations in
/// other modules, a function's and a method's and its override's, which change between a
/// generator function and a plain one; a call that may run a plain override is no report.
/// `EFF118`: whether the `finally` body's await is reported comes from the helper's module, whose
/// sleep stops or starts being shielded, and from the module calling the function holding the
/// cleanup, which runs it shielded or not.
fn steps_eff118() -> Vec<Step> {
    let shielded_helper = CLEANUP_HELPERS.replace(
        "    await anyio.sleep(1)\n",
        "    with anyio.CancelScope(shield=True):\n        await anyio.sleep(1)\n",
    );
    let unshielded_caller = CLEANUP_CALLER.replace(
        "    with anyio.CancelScope(shield=True):\n        await close()\n",
        "    await close()\n",
    );
    vec![
        Step::new(
            "a `finally` body awaits a helper in another module that sleeps",
            vec![
                Action::Create("pkg/cleanup_helpers.py", CLEANUP_HELPERS.to_owned()),
                Action::Create("pkg/cleanup_use.py", CLEANUP_USE.to_owned()),
            ],
        )
        .present(&[("pkg/cleanup_use.py", "EFF118")]),
        Step::new(
            "the helper's module shields the sleep",
            vec![save("pkg/cleanup_helpers.py", &shielded_helper)],
        )
        .absent(&[("pkg/cleanup_use.py", "EFF118")]),
        Step::new(
            "the sleep is unshielded again",
            vec![save("pkg/cleanup_helpers.py", CLEANUP_HELPERS)],
        )
        .present(&[("pkg/cleanup_use.py", "EFF118")]),
        Step::new(
            "the only call of the function holding the cleanup runs it shielded",
            vec![Action::Create(
                "pkg/cleanup_caller.py",
                CLEANUP_CALLER.to_owned(),
            )],
        )
        .absent(&[("pkg/cleanup_use.py", "EFF118")]),
        Step::new(
            "the call stops shielding it",
            vec![save("pkg/cleanup_caller.py", &unshielded_caller)],
        )
        .present(&[("pkg/cleanup_use.py", "EFF118")]),
        Step::new(
            "it shields it again",
            vec![save("pkg/cleanup_caller.py", CLEANUP_CALLER)],
        )
        .absent(&[("pkg/cleanup_use.py", "EFF118")]),
    ]
}

const DV_LOAD: &str =
    "import json\n\n\ndef enum_of(text):\n    return json.loads(text)[\"enum\"]\n";
const DV_LOAD_KEYED: &str = "import json\n\nfrom pkg.dv_keys import key\n\n\ndef enum_of(text):\n    return [key(v) for v in json.loads(text)[\"enum\"]]\n";
const DV_KEYS: &str = "def key(v):\n    return (type(v).__name__, v)\n";
const DV_USE: &str =
    "from pkg.dv_load import enum_of\n\n\ndef members(text):\n    return set(enum_of(text))\n";
const DV_RET: &str = "import json\n\n\ndef load(text):\n    return json.loads(text)\n";
const DV_RET_USE: &str = "from pkg.dv_ret import load\n\n\ndef use(text):\n    if load(text):\n        return 1\n    return 0\n";
const DV_ITEMS: &str =
    "def check(xs):\n    for x in xs:\n        if x:\n            return True\n    return False\n";
const DV_ITEMS_USE: &str = "import json\n\nfrom pkg.dv_items import check\n\n\ndef load_all(lines):\n    out = []\n    for line in lines:\n        out.append(json.loads(line))\n    return out\n\n\ndef use(lines):\n    return check(load_all(lines))\n";
const DV_SCHEMA: &str = "from typing import Any\n\n\nclass Schema:\n    def __init__(self, raw: dict[str, Any]) -> None:\n        self.default: Any = raw.get(\"default\")\n";
const DV_RENDER: &str = "from pkg.dv_schema import Schema\n\n\ndef render(schema: Schema) -> str:\n    return \"x\" if schema.default else \"\"\n";

/// `DATA102` / `DATA103`: whether a project function returns a JSON value comes from its own
/// module (wrapping the loaded items in the declared `data-key` function ends the flow), and
/// whether a declared attribute is a container comes from the annotation in the class's module.
/// Whether a returned value is a JSON value, a list holding one, or what an unknown call makes of
/// one comes from the returning module, and whether a function tests a list or its items from
/// the testing one.
fn steps_data_values() -> Vec<Step> {
    vec![
        Step::new(
            "a function of another module returns loaded JSON items, made a set here",
            vec![
                Action::Create("pkg/dv_keys.py", DV_KEYS.to_owned()),
                Action::Create("pkg/dv_load.py", DV_LOAD.to_owned()),
                Action::Create("pkg/dv_use.py", DV_USE.to_owned()),
            ],
        )
        .present(&[("pkg/dv_use.py", "DATA102")]),
        Step::new(
            "it keys the items with the declared key function",
            vec![save("pkg/dv_load.py", DV_LOAD_KEYED)],
        )
        .absent(&[("pkg/dv_use.py", "DATA102")]),
        Step::new(
            "it returns the items again",
            vec![save("pkg/dv_load.py", DV_LOAD)],
        )
        .present(&[("pkg/dv_use.py", "DATA102")]),
        Step::new(
            "a declared JSON attribute of a class in another module is tested for truthiness",
            vec![
                Action::Create("pkg/dv_schema.py", DV_SCHEMA.to_owned()),
                Action::Create("pkg/dv_render.py", DV_RENDER.to_owned()),
            ],
        )
        .present(&[("pkg/dv_render.py", "DATA103")]),
        Step::new(
            "the attribute is declared a list",
            vec![save(
                "pkg/dv_schema.py",
                &DV_SCHEMA.replace("default: Any", "default: list[Any]"),
            )],
        )
        .absent(&[("pkg/dv_render.py", "DATA103")]),
        Step::new(
            "it is declared `Any` again",
            vec![save("pkg/dv_schema.py", DV_SCHEMA)],
        )
        .present(&[("pkg/dv_render.py", "DATA103")]),
        Step::new(
            "a function of another module returns a JSON value, tested here",
            vec![
                Action::Create("pkg/dv_ret.py", DV_RET.to_owned()),
                Action::Create("pkg/dv_ret_use.py", DV_RET_USE.to_owned()),
            ],
        )
        .present(&[("pkg/dv_ret_use.py", "DATA103")]),
        Step::new(
            "it returns a list holding the value",
            vec![save(
                "pkg/dv_ret.py",
                &DV_RET.replace("return json.loads(text)", "return [json.loads(text)]"),
            )],
        )
        .absent(&[("pkg/dv_ret_use.py", "DATA103")]),
        Step::new(
            "it returns what an unknown call makes of the value",
            vec![save(
                "pkg/dv_ret.py",
                &DV_RET.replace(
                    "return json.loads(text)",
                    "return mystery(json.loads(text))",
                ),
            )],
        )
        .absent(&[("pkg/dv_ret_use.py", "DATA103")]),
        Step::new(
            "it returns the value again",
            vec![save("pkg/dv_ret.py", DV_RET)],
        )
        .present(&[("pkg/dv_ret_use.py", "DATA103")]),
        Step::new(
            "a function of another module tests the items of a list of JSON values made here",
            vec![
                Action::Create("pkg/dv_items.py", DV_ITEMS.to_owned()),
                Action::Create("pkg/dv_items_use.py", DV_ITEMS_USE.to_owned()),
            ],
        )
        .present(&[("pkg/dv_items_use.py", "DATA103")]),
        Step::new(
            "it tests the list",
            vec![save(
                "pkg/dv_items.py",
                "def check(xs):\n    return bool(xs)\n",
            )],
        )
        .absent(&[("pkg/dv_items_use.py", "DATA103")]),
        Step::new(
            "it tests the items again",
            vec![save("pkg/dv_items.py", DV_ITEMS)],
        )
        .present(&[("pkg/dv_items_use.py", "DATA103")]),
    ]
}

/// `EFF121`: whether the reader's failure on input reaches an entry point untaken comes from the
/// entry, in another module (`lint.exceptions.entries`), whose `except` starts and stops taking
/// it, and from the reader, which takes it itself.
fn steps_eff121() -> Vec<Step> {
    let taken = ESCAPING_CLI.replace(
        "    print(read(sys.argv[1]))\n",
        "    try:\n        print(read(sys.argv[1]))\n    except Exception as exc:\n        print(exc, file=sys.stderr)\n",
    );
    let relayed = ESCAPING_CLI
        .replace("escaping_load import read", "escaping_mid import relay")
        .replace("read(sys.argv[1])", "relay(sys.argv[1])");
    let relayed_taken = taken
        .replace("escaping_load import read", "escaping_mid import relay")
        .replace("read(sys.argv[1])", "relay(sys.argv[1])");
    let handled = ESCAPING_LOAD.replace(
        "    return Path(path).read_text()\n",
        "    try:\n        return Path(path).read_text()\n    except (OSError, UnicodeDecodeError):\n        return \"\"\n",
    );
    vec![
        Step::new(
            "an entry point calls a function of another module that reads a file",
            vec![
                Action::Create("pkg/escaping_load.py", ESCAPING_LOAD.to_owned()),
                Action::Create("pkg/escaping_cli.py", ESCAPING_CLI.to_owned()),
            ],
        )
        .present(&[("pkg/escaping_load.py", "EFF121")]),
        Step::new(
            "the entry point takes every exception of the call",
            vec![save("pkg/escaping_cli.py", &taken)],
        )
        .absent(&[("pkg/escaping_load.py", "EFF121")]),
        Step::new(
            "the entry point stops taking them",
            vec![save("pkg/escaping_cli.py", ESCAPING_CLI)],
        )
        .present(&[("pkg/escaping_load.py", "EFF121")]),
        Step::new(
            "the reader takes the failures itself",
            vec![save("pkg/escaping_load.py", &handled)],
        )
        .absent(&[("pkg/escaping_load.py", "EFF121")]),
        Step::new(
            "the entry point takes every exception of a call reaching the reader through a third module",
            vec![
                Action::Create("pkg/escaping_mid.py", ESCAPING_MID.to_owned()),
                save("pkg/escaping_cli.py", &relayed_taken),
                save("pkg/escaping_load.py", ESCAPING_LOAD),
            ],
        )
        .absent(&[("pkg/escaping_load.py", "EFF121")]),
        Step::new(
            "the entry point stops taking them, two calls above the reader",
            vec![save("pkg/escaping_cli.py", &relayed)],
        )
        .present(&[("pkg/escaping_load.py", "EFF121")]),
    ]
}

/// `EFF124`: whether the second attempt repeats the first one's output comes from the parser, in
/// another module, which stops and starts warning before its raise. Whether `len` of the first
/// list of a redo runs no `__len__` of the project comes from the subclasses of `list` that other
/// modules declare.
fn steps_eff124() -> Vec<Step> {
    let quiet = RETRY_PARSE.replace("        warnings.warn(name)\n", "");
    let rows_plain = RETRY_ROWS.replace("Rows(list)", "Rows");
    vec![
        Step::new(
            "a function calls a parser of another module again after it raised",
            vec![
                Action::Create("pkg/retry_parse.py", RETRY_PARSE.to_owned()),
                Action::Create("pkg/retry_load.py", RETRY_LOAD.to_owned()),
            ],
        )
        .present(&[("pkg/retry_load.py", "EFF124")]),
        Step::new(
            "the parser stops warning",
            vec![save("pkg/retry_parse.py", &quiet)],
        )
        .absent(&[("pkg/retry_load.py", "EFF124")]),
        Step::new(
            "the parser warns again before it raises",
            vec![save("pkg/retry_parse.py", RETRY_PARSE)],
        )
        .present(&[("pkg/retry_load.py", "EFF124")]),
        Step::new(
            "a function parses again when the first list is empty",
            vec![Action::Create(
                "pkg/retry_measured.py",
                RETRY_MEASURED.to_owned(),
            )],
        )
        .present(&[("pkg/retry_measured.py", "EFF124")]),
        Step::new(
            "another module declares a subclass of `list`",
            vec![Action::Create("pkg/retry_rows.py", RETRY_ROWS.to_owned())],
        )
        .absent(&[("pkg/retry_measured.py", "EFF124")]),
        Step::new(
            "the class stops deriving from `list`",
            vec![save("pkg/retry_rows.py", &rows_plain)],
        )
        .present(&[("pkg/retry_measured.py", "EFF124")]),
        Step::new(
            "the class derives from `list` again",
            vec![save("pkg/retry_rows.py", RETRY_ROWS)],
        )
        .absent(&[("pkg/retry_measured.py", "EFF124")]),
        Step::new(
            "the module declaring the subclass is deleted",
            vec![Action::Delete("pkg/retry_rows.py")],
        )
        .present(&[("pkg/retry_measured.py", "EFF124")]),
    ]
}

/// `EFF119`: whether a yield is inside a task scope comes from a project context manager of
/// another module (whose yield moves out of its task group and back), from the references of
/// another module (handing the generator to `Depends` makes a context manager of it), and from
/// the `__aenter__` of a project class in another module (which stops entering a task group).
fn steps_eff119() -> Vec<Step> {
    vec![
        Step::new(
            "a generator yields inside a project context manager of another module holding a task group",
            vec![
                Action::Create("pkg/scopes.py", SCOPES.to_owned()),
                Action::Create("pkg/scoped_use.py", SCOPED_GEN_USE.to_owned()),
            ],
        )
        .present(&[("pkg/scoped_use.py", "EFF119")]),
        Step::new(
            "the context manager yields after its task group",
            vec![save("pkg/scopes.py", SCOPES_OUTSIDE)],
        )
        .absent(&[("pkg/scoped_use.py", "EFF119")]),
        Step::new(
            "it yields inside it again",
            vec![save("pkg/scopes.py", SCOPES)],
        )
        .present(&[("pkg/scoped_use.py", "EFF119")]),
        Step::new(
            "another module hands the generator to `Depends`",
            vec![Action::Create("pkg/scoped_app.py", SCOPED_GEN_APP.to_owned())],
        )
        .absent(&[("pkg/scoped_use.py", "EFF119")]),
        Step::new(
            "it stops handing it on",
            vec![save("pkg/scoped_app.py", "")],
        )
        .present(&[("pkg/scoped_use.py", "EFF119")]),
        Step::new(
            "a generator yields inside a project class of another module entering a task group",
            vec![
                Action::Create("pkg/session.py", SESSION.to_owned()),
                Action::Create("pkg/session_use.py", SESSION_USE.to_owned()),
            ],
        )
        .present(&[("pkg/session_use.py", "EFF119")]),
        Step::new(
            "the class stops entering it",
            vec![save("pkg/session.py", SESSION_QUIET)],
        )
        .absent(&[("pkg/session_use.py", "EFF119")]),
        Step::new(
            "it enters it again",
            vec![save("pkg/session.py", SESSION)],
        )
        .present(&[("pkg/session_use.py", "EFF119")]),
    ]
}

/// `DATA104`: the engine of a model comes from the `model_config` of its base in another module.
fn steps_data104() -> Vec<Step> {
    vec![
        Step::new(
            "a model derives from a base of another module that leaves the Rust engine",
            vec![
                Action::Create("pkg/engine_base.py", ENGINE_BASE_RUST.to_owned()),
                Action::Create("pkg/engine_model.py", ENGINE_MODEL.to_owned()),
            ],
        )
        .present(&[("pkg/engine_model.py", "DATA104")]),
        Step::new(
            "the base chooses Python's `re`",
            vec![save("pkg/engine_base.py", ENGINE_BASE_PYTHON)],
        )
        .absent(&[("pkg/engine_model.py", "DATA104")]),
        Step::new(
            "it leaves the Rust engine again",
            vec![save("pkg/engine_base.py", ENGINE_BASE_RUST)],
        )
        .present(&[("pkg/engine_model.py", "DATA104")]),
    ]
}

fn steps_eff116() -> Vec<Step> {
    vec![
        Step::new(
            "the dropped function becomes a generator function",
            vec![save("pkg/gen_jobs.py", GEN_JOBS_GENERATOR)],
        )
        .present(&[("pkg/gen_use.py", "EFF116")]),
        Step::new(
            "the function becomes a plain function again",
            vec![save("pkg/gen_jobs.py", GEN_JOBS)],
        )
        .present(&[("pkg/gen_use.py", "EFF116")]),
        Step::new(
            "an override in a third module becomes a plain function",
            vec![save("pkg/gen_sub.py", GEN_SUB_PLAIN)],
        )
        .absent(&[("pkg/gen_use.py", "EFF116")]),
        Step::new(
            "the base method becomes a plain function too",
            vec![save("pkg/gen_base.py", GEN_BASE_PLAIN)],
        )
        .absent(&[("pkg/gen_use.py", "EFF116")]),
        Step::new(
            "both become generator functions again",
            vec![
                save("pkg/gen_base.py", GEN_BASE),
                save("pkg/gen_sub.py", GEN_SUB),
            ],
        )
        .present(&[("pkg/gen_use.py", "EFF116")]),
    ]
}

const LLM_CLIENT: &str = "from openai import OpenAI\n\nclient = OpenAI()\n";

const LLM_VIEW: &str = "from pkg.llm_client import client\n\n\nasync def answer():\n    return client.chat.completions.create(model=\"m\")\n";

/// Attribute types of library classes (`[[attributes]]`): the class of a client another module
/// constructs, a project subclass binding the attribute, and a local client of the other class.
fn steps_attribute_types() -> Vec<Step> {
    vec![
        Step::new(
            "a module reads the calls of a client another module constructs",
            vec![
                Action::Create("pkg/llm_client.py", LLM_CLIENT.to_owned()),
                Action::Create("pkg/llm_view.py", LLM_VIEW.to_owned()),
            ],
        )
        .present(&[("pkg/llm_view.py", "EFF101")]),
        Step::new(
            "the other module constructs the asynchronous client",
            vec![save(
                "pkg/llm_client.py",
                &LLM_CLIENT.replace("OpenAI", "AsyncOpenAI"),
            )],
        )
        .absent(&[("pkg/llm_view.py", "EFF101")]),
        Step::new(
            "it constructs the synchronous client again",
            vec![save("pkg/llm_client.py", LLM_CLIENT)],
        )
        .present(&[("pkg/llm_view.py", "EFF101")]),
        Step::new(
            "a project subclass of the client binds the attribute",
            vec![Action::Create(
                "pkg/llm_mine.py",
                "from openai import OpenAI\n\n\nclass Mine(OpenAI):\n    chat = None\n".to_owned(),
            )],
        )
        .absent(&[("pkg/llm_view.py", "EFF101")]),
        Step::new(
            "the subclass binds it no more",
            vec![save(
                "pkg/llm_mine.py",
                "from openai import OpenAI\n\n\nclass Mine(OpenAI):\n    pass\n",
            )],
        )
        .present(&[("pkg/llm_view.py", "EFF101")]),
        Step::new(
            "the reading function uses an asynchronous client of its own",
            vec![save(
                "pkg/llm_view.py",
                &LLM_VIEW.replace(
                    "    return client.",
                    "    from openai import AsyncOpenAI\n\n    client = AsyncOpenAI()\n    return client.",
                ),
            )],
        )
        .absent(&[("pkg/llm_view.py", "EFF101")])
        .cutoff(),
        Step::new(
            "it reads the module's client again",
            vec![save("pkg/llm_view.py", LLM_VIEW)],
        )
        .present(&[("pkg/llm_view.py", "EFF101")])
        .cutoff(),
    ]
}

/// The receivers whose class the language or the standard library fixes: an instance's
/// namespace is a dict while reading it runs no code of its class, a `NamedTuple` instance has
/// `_replace`, and a `ContextVar[T]` gives a `T`, each decided by declarations in another module;
/// a value typed with a protocol keeps its namespace open, and a compatibility module
/// re-exporting `typing.Protocol` or defining a class of that name decides whether its class is
/// one.
fn steps_builtin_receivers() -> Vec<Step> {
    const MODEL: &str = "from contextvars import ContextVar\nfrom typing import NamedTuple\n\n\nclass Holder:\n    def __init__(self) -> None:\n        self.required = False\n\n\nclass Memo:\n    def bump(self, h: Holder) -> None:\n        pass\n\n\nclass Spot(NamedTuple):\n    module: str\n\n\nMEMO: ContextVar[Memo] = ContextVar(\"memo\")\n";
    const PEEK: &str = "from pkg.rcv_model import Holder\n\n\ndef peek(h: Holder) -> object:\n    return h.__dict__.get(\"x\")\n";
    const MOVED: &str = "from pkg.rcv_model import Spot\n\n\ndef moved(s: Spot) -> Spot:\n    return s._replace(module=\"m\")\n";
    const BUMPED: &str = "from pkg.rcv_model import MEMO, Holder\n\n\ndef bumped(h: Holder) -> None:\n    MEMO.get().bump(h)\n";
    // A base named `Protocol` that a compatibility module may define or re-export.
    const OWN_PROTOCOL: &str = "class Protocol:\n    pass\n";
    const ALL: &[(&str, &str)] = &[
        ("pkg/rcv_peek.py", "EFF201"),
        ("pkg/rcv_moved.py", "EFF201"),
        ("pkg/rcv_bumped.py", "EFF201"),
    ];
    let through_compat = MODEL
        .replace(
            "from typing import NamedTuple\n",
            "from typing import NamedTuple\n\nfrom pkg.rcv_compat import Protocol\n",
        )
        .replace("class Holder:", "class Holder(Protocol):");
    let boundary = format!(
        "{CONFIG}\n[[tool.heki.effect-boundaries]]\nname = \"receivers\"\nscopes = [\"pkg.rcv_peek\", \"pkg.rcv_moved\", \"pkg.rcv_bumped\"]\nforbid-writes = [\"Holder.required\"]\nallow-writes = []\nunresolved = \"report\"\n"
    );
    vec![
        Step::new(
            "modules read an instance's namespace, copy a named tuple, and call what a context \
             variable holds",
            vec![
                Action::Configure(boundary),
                Action::Create("pkg/rcv_model.py", MODEL.to_owned()),
                Action::Create("pkg/rcv_peek.py", PEEK.to_owned()),
                Action::Create("pkg/rcv_moved.py", MOVED.to_owned()),
                Action::Create("pkg/rcv_bumped.py", BUMPED.to_owned()),
            ],
        )
        .absent(ALL),
        Step::new(
            "the class defines `__getattribute__`: reading its namespace may run code",
            vec![save(
                "pkg/rcv_model.py",
                &MODEL.replace(
                    "        self.required = False\n",
                    "        self.required = False\n\n    def __getattribute__(self, name: str) -> object:\n        return object.__getattribute__(self, name)\n",
                ),
            )],
        )
        .present(&[("pkg/rcv_peek.py", "EFF201")])
        .absent(&[("pkg/rcv_moved.py", "EFF201"), ("pkg/rcv_bumped.py", "EFF201")]),
        Step::new(
            "the named tuple becomes a plain class",
            vec![save(
                "pkg/rcv_model.py",
                &MODEL.replace("class Spot(NamedTuple):", "class Spot:"),
            )],
        )
        .present(&[("pkg/rcv_moved.py", "EFF201")])
        .absent(&[("pkg/rcv_peek.py", "EFF201"), ("pkg/rcv_bumped.py", "EFF201")]),
        Step::new(
            "the context variable loses its type argument",
            vec![save(
                "pkg/rcv_model.py",
                &MODEL.replace("MEMO: ContextVar[Memo] =", "MEMO ="),
            )],
        )
        .present(&[("pkg/rcv_bumped.py", "EFF201")])
        .absent(&[("pkg/rcv_peek.py", "EFF201"), ("pkg/rcv_moved.py", "EFF201")]),
        Step::new(
            "the class names a base a compatibility module defines",
            vec![
                Action::Create("pkg/rcv_compat.py", OWN_PROTOCOL.to_owned()),
                save("pkg/rcv_model.py", &through_compat),
            ],
        )
        .absent(ALL),
        Step::new(
            "the compatibility module re-exports `typing.Protocol`: the class is a protocol",
            vec![save("pkg/rcv_compat.py", "from typing import Protocol\n")],
        )
        .present(&[("pkg/rcv_peek.py", "EFF201")])
        .absent(&[("pkg/rcv_moved.py", "EFF201"), ("pkg/rcv_bumped.py", "EFF201")]),
        Step::new(
            "the compatibility module defines the base again: the class is no protocol",
            vec![save("pkg/rcv_compat.py", OWN_PROTOCOL)],
        )
        .absent(ALL),
        Step::new(
            "the declarations are as before",
            vec![save("pkg/rcv_model.py", MODEL)],
        )
        .absent(ALL),
        Step::new(
            "the files and the boundary are removed",
            vec![
                Action::Delete("pkg/rcv_compat.py"),
                Action::Delete("pkg/rcv_peek.py"),
                Action::Delete("pkg/rcv_moved.py"),
                Action::Delete("pkg/rcv_bumped.py"),
                Action::Delete("pkg/rcv_model.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// The initial index.
fn steps_initial_index() -> Vec<Step> {
    vec![Step::new("initial index", Vec::new()).present(&[
        ("pkg/ops.py", "MUT201"),
        ("pkg/ops.py", "MUT203"),
        ("pkg/svc_user.py", "EFF101"),
        ("pkg/guard_use.py", "EFF102"),
        ("pkg/guard_default_use.py", "EFF102"),
        ("pkg/guard_conn_use.py", "EFF102"),
        ("pkg/buf_use.py", "EFF101"),
        ("pkg/buf_default_use.py", "EFF101"),
        ("pkg/ret_use.py", "EFF101 [heuristic]"),
        ("pkg/guard_global_use.py", "EFF102"),
        ("pkg/fill.py", "MUT201"),
        ("pkg/fill_main.py", "MUT201"),
        ("pkg/views.py", "MUT201"),
        ("pkg/alias_use.py", "MUT201"),
        ("pkg/getter_use.py", "MUT201"),
        ("pkg/listing_use.py", "MUT201"),
        ("pkg/natives_use.py", "EFF101"),
        ("pkg/lock_use.py", "EFF109"),
        ("pkg/fan_use.py", "EFF110"),
        ("pkg/order_use.py", "EFF112"),
        ("pkg/order_kept_use.py", "EFF112"),
    ])]
}

/// A sync helper two modules below an `async def` starts blocking; comments around the call
/// are Early Cutoffs, a module global the helper changes and a call it cannot resolve are not,
/// and a syntax error in the middle callee hides the chain until it parses again; then the
/// helper stops blocking.
fn steps_blocking_chain() -> Vec<Step> {
    vec![
        Step::new(
            "the helper two modules below the async def starts blocking",
            vec![save("pkg/low.py", LOW_BLOCKING)],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "a comment after the blocking call",
            vec![save("pkg/low.py", &format!("{LOW_BLOCKING}# done\n"))],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .cutoff(),
        Step::new(
            "a comment in the async caller",
            vec![save("pkg/top.py", &format!("# entry points\n{TOP}"))],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .cutoff(),
        Step::new(
            "a comment above the blocking call moves the chain's last hop",
            vec![save(
                "pkg/low.py",
                &format!("# network helpers\n{LOW_BLOCKING}# done\n"),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        // A callee starts and stops changing a module global: no rule reports it, but the
        // callers' summaries carry it (`heki inspect`'s purity), so the edit is no Early Cutoff.
        Step::new(
            "the helper's module gains a cache",
            vec![save("pkg/low.py", &low_with_cache(false))],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "the helper below the async def starts clearing the module's cache",
            vec![save("pkg/low.py", &low_with_cache(true))],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .propagates(),
        Step::new(
            "the helper stops clearing the cache",
            vec![save("pkg/low.py", &low_with_cache(false))],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .propagates(),
        Step::new(
            "the cache goes away",
            vec![save(
                "pkg/low.py",
                &format!("# network helpers\n{LOW_BLOCKING}# done\n"),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        // A callee starts and stops making a call heki cannot resolve: no rule reports it, but
        // `heki inspect` names it in the purity of every caller, so the edit is no Early Cutoff.
        Step::new(
            "the helper below the async def starts a call heki cannot resolve",
            vec![save(
                "pkg/low.py",
                &format!(
                    "# network helpers\n{}# done\n",
                    LOW_BLOCKING.replace("    return", "    url.strip()\n    return")
                ),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .propagates(),
        Step::new(
            "the helper stops making the call",
            vec![save(
                "pkg/low.py",
                &format!("# network helpers\n{LOW_BLOCKING}# done\n"),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .propagates(),
        // A callee starts a call of a library function the catalog does not list: `heki
        // inspect` reads the callee's own blind calls for the purity of every caller, so no
        // summary changes and the diagnostics stay.
        Step::new(
            "the helper below the async def starts a call the catalog does not list",
            vec![save(
                "pkg/low.py",
                &format!(
                    "# network helpers\n{}# done\n",
                    LOW_BLOCKING.replace("    return", "    requests.not_listed(url)\n    return")
                ),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "the helper stops making the library call",
            vec![save(
                "pkg/low.py",
                &format!("# network helpers\n{LOW_BLOCKING}# done\n"),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        // 6. A syntax error in the middle of an edit of a callee, saved, then the fix.
        Step::new(
            "the middle callee stops parsing",
            vec![
                Action::Change("pkg/mid.py", MID.replace("fetch(url)", "fetch(")),
                save("pkg/mid.py", MID_BROKEN),
            ],
        )
        .absent(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "the middle callee parses again",
            vec![save("pkg/mid.py", MID)],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "the helper two modules below stops blocking",
            vec![save("pkg/low.py", LOW)],
        )
        .absent(&[("pkg/top.py", "EFF101")]),
    ]
}

/// Edits that only move where the facts of a file are in its text (comments, blank lines, a
/// suppression comment): the server moves the reports of the rules over the whole index with
/// them instead of judging those rules again, and the files whose reports show places in the
/// edited one show them where they are now. A dict built in a set's order in `order_src.py` and
/// written in `order_use.py` (`EFF112`, judged over the whole index), and a blocking call two
/// modules below an `async def` (`EFF101`, whose chain enters each module on the way).
fn steps_relocations() -> Vec<Step> {
    let noted_src = format!("# builders\n{ORDER_SRC}");
    let noted_use = format!("# writers\n{ORDER_USE}");
    let suppressed = noted_use.replace("table(d)))\n", "table(d)))  # heki: ignore[EFF112]\n");
    let body_note = ORDER_SRC.replace("    return", "    # the set's order\n    return");
    // As many blank lines as the comment had bytes: no fact moves, every line below does.
    let blank_lines = format!("{}{ORDER_SRC}", "\n".repeat("# builders\n".len()));
    vec![
        Step::new(
            "a comment above the builder of a dict in a set's order",
            vec![save("pkg/order_src.py", &noted_src)],
        )
        .present(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "a comment above the writer of the dict",
            vec![save("pkg/order_use.py", &noted_use)],
        )
        .reported("pkg/order_use.py", &[(9, "EFF112")])
        .relocates(),
        Step::new(
            "the comment above the builder turns into blank lines of its length",
            vec![save("pkg/order_src.py", &blank_lines)],
        )
        .present(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "a comment in the builder's body",
            vec![save("pkg/order_src.py", &body_note)],
        )
        .present(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "a comment after the builder",
            vec![save("pkg/order_src.py", &format!("{body_note}# done\n"))],
        )
        .present(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "a suppression comment on the moved line of the write",
            vec![save("pkg/order_use.py", &suppressed)],
        )
        .absent(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "the suppression comment goes",
            vec![save("pkg/order_use.py", &noted_use)],
        )
        .present(&[("pkg/order_use.py", "EFF112")])
        .relocates(),
        Step::new(
            "the writer sorts the keys after the moves",
            vec![save(
                "pkg/order_use.py",
                &format!("# writers\n{ORDER_USE_SORTED}"),
            )],
        )
        .absent(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the writer stops sorting them",
            vec![save("pkg/order_use.py", &noted_use)],
        )
        .present(&[("pkg/order_use.py", "EFF112")]),
        Step::new(
            "the builder and the writer are as they were",
            vec![
                save("pkg/order_src.py", ORDER_SRC),
                save("pkg/order_use.py", ORDER_USE),
            ],
        )
        .reported("pkg/order_use.py", &[(8, "EFF112")]),
        Step::new(
            "the helper two modules below the async def starts blocking",
            vec![save("pkg/low.py", LOW_BLOCKING)],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "a comment above the helper in the middle of the chain",
            vec![save("pkg/mid.py", &format!("# helpers\n{MID}"))],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "a comment above the blocking call at the end of the chain",
            vec![save(
                "pkg/low.py",
                &format!("# network helpers\n{LOW_BLOCKING}"),
            )],
        )
        .present(&[("pkg/top.py", "EFF101")])
        .relocates(),
        Step::new(
            "the middle helper is as it was",
            vec![save("pkg/mid.py", MID)],
        )
        .present(&[("pkg/top.py", "EFF101")]),
        Step::new(
            "the blocking call stops blocking below the moved lines",
            vec![save("pkg/low.py", &format!("# network helpers\n{LOW}"))],
        )
        .absent(&[("pkg/top.py", "EFF101")]),
    ]
}

const READS_LOW: &str = "def tally(values):\n    return len(values)\n";

const READS_TOP: &str = "from pkg.reads.low import tally\n\n\ndef total(items: list[int]) -> int:\n    return tally(items)\n";

/// The file `file` of `common::panels` with `edits`.
fn panels_file(file: &str, edits: &[(&str, &str, &str)]) -> String {
    (common::panels::files(edits).into_iter())
        .find_map(|(f, text)| (f == file).then_some(text))
        .unwrap()
}

/// The second owner registers the first owner's view too.
const SHARED: (&str, &str, &str) = ("owners.py", "capture(Deck, self)", "capture(Page, self)");
const BOTH_OWNERS: Registered = &[
    ("pkg.reg.owners.Left", &["journal"]),
    ("pkg.reg.owners.Right", &["audit"]),
];
const DISPATCHED: &str = "pkg.reg.views.Page.store";

/// Registration contexts (`EffectSummary::dispatch`), which no diagnostic shows: callbacks two
/// owners register in one file reach a handler of another through a table kept in a third, an
/// adapter, and a lookup by name, and `heki inspect` gives one context per owner. A registration,
/// the signature the adapter fills, and the final write are edited across files and restored:
/// each owner's context follows its own registration only, every file's diagnostics stay equal
/// to `heki check`'s, and a comment keeps the facts (Early Cutoff).
const SL_GRAPH: &str = "from typing import Any


class Reference:
    def __init__(self) -> None:
        self.children: list[Any] = []


class DataType:
    def __init__(self, reference: Reference) -> None:
        reference.children.append(self)
";

const SL_MODEL: &str = "from pkg.sl_graph import Reference


class DataModel:
    def __init__(self, base: Reference) -> None:
        base.children.append(self)
";

/// The classes another module's changes add to a slot (`heki inspect`'s
/// `slots`) follow an edit of that module.
fn steps_slot_classes() -> Vec<Step> {
    const HOLDER: &str = "pkg.sl_graph.Reference.__init__";
    const BOTH: &[&str] = &["children items: pkg.sl_graph.DataType, pkg.sl_model.DataModel"];
    vec![
        Step::new(
            "two modules add instances of their classes to one list",
            vec![
                Action::Create("pkg/sl_graph.py", SL_GRAPH.to_owned()),
                Action::Create("pkg/sl_model.py", SL_MODEL.to_owned()),
            ],
        )
        .slots(HOLDER, BOTH),
        Step::new(
            "the other module stops adding",
            vec![save(
                "pkg/sl_model.py",
                &SL_MODEL.replace("base.children.append(self)", "self.base = base"),
            )],
        )
        .slots(HOLDER, &["children items: pkg.sl_graph.DataType"]),
        Step::new(
            "the other module adds again",
            vec![save("pkg/sl_model.py", SL_MODEL)],
        )
        .slots(HOLDER, BOTH),
    ]
}

fn steps_registrations() -> Vec<Step> {
    let owners = |edits: &[(&str, &str, &str)]| panels_file("owners.py", edits);
    let keyword_only = (
        "views.py",
        "async def choose(self, owner, event):",
        "async def choose(self, owner, *, event):",
    );
    let read = (
        "owners.py",
        "self.journal.append(1)",
        "self.journal.count(1)",
    );
    vec![
        Step::new(
            "two owners register callbacks for one view",
            vec![
                Action::Create("pkg/reg/__init__.py", String::new()),
                Action::Create("pkg/reg/views.py", panels_file("views.py", &[])),
                Action::Create("pkg/reg/channel.py", panels_file("channel.py", &[])),
                Action::Create("pkg/reg/adapter.py", panels_file("adapter.py", &[])),
                Action::Create("pkg/reg/owners.py", owners(&[SHARED])),
            ],
        )
        .registered(DISPATCHED, BOTH_OWNERS),
        Step::new(
            "the second owner registers another view",
            vec![save("pkg/reg/owners.py", &owners(&[]))],
        )
        .registered(DISPATCHED, &[("pkg.reg.owners.Left", &["journal"])]),
        Step::new(
            "it registers the first view again",
            vec![save("pkg/reg/owners.py", &owners(&[SHARED]))],
        )
        .registered(DISPATCHED, BOTH_OWNERS),
        Step::new(
            "the dispatching method takes the event by keyword only",
            vec![save(
                "pkg/reg/views.py",
                &panels_file("views.py", &[keyword_only]),
            )],
        )
        .registered(DISPATCHED, &[]),
        Step::new(
            "it takes the event by position again",
            vec![save("pkg/reg/views.py", &panels_file("views.py", &[]))],
        )
        .registered(DISPATCHED, BOTH_OWNERS),
        Step::new(
            "the first owner's final write becomes a read",
            vec![save("pkg/reg/owners.py", &owners(&[SHARED, read]))],
        )
        .registered(
            DISPATCHED,
            &[
                ("pkg.reg.owners.Left", &[]),
                ("pkg.reg.owners.Right", &["audit"]),
            ],
        ),
        Step::new(
            "it writes again",
            vec![save("pkg/reg/owners.py", &owners(&[SHARED]))],
        )
        .registered(DISPATCHED, BOTH_OWNERS),
        Step::new(
            "a comment above the adapter",
            vec![save(
                "pkg/reg/adapter.py",
                &format!(
                    "# Orders the arguments.\n{}",
                    panels_file("adapter.py", &[])
                ),
            )],
        )
        .cutoff()
        .registered(DISPATCHED, BOTH_OWNERS),
    ]
}

const RAISES_LOW: &str =
    "def parse(text):\n    if not text:\n        raise ValueError(\"empty\")\n    return text\n";
const RAISES_TOP: &str = "from pkg.raising.low import parse\n\n\ndef load(text):\n    try:\n        return parse(text)\n    except KeyError:\n        return None\n";

/// What a function may raise (`EffectSummary::raises`), which no diagnostic shows: a callee in
/// another file starts raising a class the caller's clause does not take, or one it takes, and
/// the caller's fact follows after the save, in the server's index (it re-analyzes the caller's
/// file) and in `heki inspect` alike; an edit that only moves the raise stops at the file.
fn steps_raises() -> Vec<Step> {
    vec![
        Step::new(
            "a caller calls a parser in another file that raises",
            vec![
                Action::Create("pkg/raising/__init__.py", String::new()),
                Action::Create("pkg/raising/low.py", RAISES_LOW.to_owned()),
                Action::Create("pkg/raising/top.py", RAISES_TOP.to_owned()),
            ],
        )
        .raises("pkg.raising.top.load", &["builtins.ValueError"]),
        Step::new(
            "the parser raises a class the caller's clause takes",
            vec![save(
                "pkg/raising/low.py",
                &RAISES_LOW.replace("ValueError", "KeyError"),
            )],
        )
        .propagates()
        .raises("pkg.raising.top.load", &[]),
        Step::new(
            "the parser raises the first class again",
            vec![save("pkg/raising/low.py", RAISES_LOW)],
        )
        .propagates()
        .raises("pkg.raising.top.load", &["builtins.ValueError"]),
        Step::new(
            "a comment moves the raise down a line",
            vec![save(
                "pkg/raising/low.py",
                &RAISES_LOW.replace("def parse(text):\n", "def parse(text):\n    # checked\n"),
            )],
        )
        .cutoff()
        .raises("pkg.raising.top.load", &["builtins.ValueError"]),
    ]
}

const RAISE_EFFECTS_LOW: &str =
    "def check(x, out):\n    if x:\n        raise ValueError(x)\n    out.append(x)\n";

const RAISE_EFFECTS_TOP: &str =
    "from pkg.around.low import check\n\n\ndef load(x, sink):\n    check(x, sink)\n";

/// The effects around a function's raises (`MayRaise::around`), which no diagnostic shows: a
/// callee in another file moves its change of a parameter from past its raise to before it, and
/// the caller's sides follow after the save, mapped to the argument the call binds; an edit that
/// only moves the raise stops at the file.
fn steps_raise_effects() -> Vec<Step> {
    vec![
        Step::new(
            "a caller hands its list to a check in another file that raises before changing it",
            vec![
                Action::Create("pkg/around/__init__.py", String::new()),
                Action::Create("pkg/around/low.py", RAISE_EFFECTS_LOW.to_owned()),
                Action::Create("pkg/around/top.py", RAISE_EFFECTS_TOP.to_owned()),
            ],
        )
        .around(
            "pkg.around.top.load",
            &["\"builtins.ValueError\" after: sink"],
        ),
        Step::new(
            "the check changes the list before it raises",
            vec![save(
                "pkg/around/low.py",
                "def check(x, out):\n    out.append(x)\n    if x:\n        raise ValueError(x)\n",
            )],
        )
        .propagates()
        .around(
            "pkg.around.top.load",
            &["\"builtins.ValueError\" before: sink"],
        ),
        Step::new(
            "the check changes the list past its raise again",
            vec![save("pkg/around/low.py", RAISE_EFFECTS_LOW)],
        )
        .propagates()
        .around(
            "pkg.around.top.load",
            &["\"builtins.ValueError\" after: sink"],
        ),
        Step::new(
            "a comment moves the raise down a line",
            vec![save(
                "pkg/around/low.py",
                &RAISE_EFFECTS_LOW.replace(
                    "def check(x, out):\n",
                    "def check(x, out):\n    # checked\n",
                ),
            )],
        )
        .cutoff()
        .around(
            "pkg.around.top.load",
            &["\"builtins.ValueError\" after: sink"],
        ),
    ]
}

/// The parameters a function only reads (`EffectSummary::only_read_params`), which no
/// diagnostic shows: a callee in another file starts changing its parameter, or keeping it,
/// and the caller's fact goes after the save, in the server's index (it re-analyzes the
/// caller's file) and in `heki inspect` alike; an edit that keeps the fact stops at the file.
/// The kinds of read the callee makes (`EffectSummary::read_kinds`) follow the same way: it
/// starts reading an item of its parameter, then measures it again.
fn steps_only_read() -> Vec<Step> {
    let low = |body: &str| READS_LOW.replace("    return len(values)\n", body);
    vec![
        Step::new(
            "a caller hands its list to a helper in another file that only reads it",
            vec![
                Action::Create("pkg/reads/__init__.py", String::new()),
                Action::Create("pkg/reads/low.py", READS_LOW.to_owned()),
                Action::Create("pkg/reads/top.py", READS_TOP.to_owned()),
            ],
        )
        .only_reads("pkg.reads.top.total", &["items"])
        .reads("pkg.reads.top.total", "items", &["size and truth"]),
        Step::new(
            "the helper starts changing its parameter",
            vec![save(
                "pkg/reads/low.py",
                &low("    values.append(0)\n    return len(values)\n"),
            )],
        )
        .propagates()
        .only_reads("pkg.reads.top.total", &[]),
        Step::new(
            "the helper only reads it again",
            vec![save("pkg/reads/low.py", READS_LOW)],
        )
        .propagates()
        .only_reads("pkg.reads.top.total", &["items"]),
        Step::new(
            "the helper starts putting its parameter in a list",
            vec![save("pkg/reads/low.py", &low("    return len([values])\n"))],
        )
        .propagates()
        .only_reads("pkg.reads.top.total", &[]),
        Step::new(
            "the helper stops putting it in a list",
            vec![save("pkg/reads/low.py", READS_LOW)],
        )
        .propagates()
        .only_reads("pkg.reads.top.total", &["items"]),
        Step::new(
            "a comment in the helper",
            vec![save("pkg/reads/low.py", &format!("# counts\n{READS_LOW}"))],
        )
        .cutoff()
        .only_reads("pkg.reads.top.total", &["items"]),
        Step::new(
            "the helper starts reading an item of its parameter",
            vec![save("pkg/reads/low.py", &low("    return values[0]\n"))],
        )
        .propagates()
        .only_reads("pkg.reads.top.total", &["items"])
        .reads("pkg.reads.top.total", "items", &["item access"]),
        Step::new(
            "the helper measures its parameter again",
            vec![save("pkg/reads/low.py", READS_LOW)],
        )
        .propagates()
        .reads("pkg.reads.top.total", "items", &["size and truth"]),
    ]
}

/// Property getters: a cached property, a property `__hash__` reads, the setter or
/// `__setattr__` a base class in another module gives a store, and a getter read from an
/// `async def` in another file.
fn steps_property_getters() -> Vec<Step> {
    vec![
        Step::new(
            "a cached property starts reading a mutated attribute",
            vec![save("pkg/shapes.py", SHAPES_READING)],
        )
        .present(&[("pkg/shapes.py", "MUT101")]),
        Step::new(
            "another module hands the class to a function storing `__setattr__` through its parameter",
            vec![Action::Create(
                "pkg/shape_hooks.py",
                "from pkg.shapes import Box\n\n\ndef hook(target):\n    target.__setattr__ = object.__setattr__\n\n\nhook(Box)\n"
                    .to_owned(),
            )],
        )
        .absent(&[("pkg/shapes.py", "MUT101")]),
        Step::new(
            "it stops handing the class over",
            vec![save(
                "pkg/shape_hooks.py",
                "def hook(target):\n    target.__setattr__ = object.__setattr__\n",
            )],
        )
        .present(&[("pkg/shapes.py", "MUT101")]),
        Step::new(
            "the hook module goes away",
            vec![Action::Delete("pkg/shape_hooks.py")],
        )
        .present(&[("pkg/shapes.py", "MUT101")]),
        Step::new(
            "the cached property stops reading it",
            vec![save("pkg/shapes.py", SHAPES)],
        )
        .absent(&[("pkg/shapes.py", "MUT101")]),
        Step::new(
            "__hash__ reads a property whose getter reads a mutated attribute",
            vec![save("pkg/keys.py", KEYS_BY_NAME)],
        )
        .present(&[("pkg/keys.py", "MUT107")]),
        Step::new(
            "the getter reads a constant attribute again",
            vec![save("pkg/keys.py", KEYS)],
        )
        .absent(&[("pkg/keys.py", "MUT107")]),
        Step::new(
            "the base class in another module makes `key` a property: the subclass's store runs its setter",
            vec![Action::Save(
                "pkg/token_base.py",
                format!(
                    "{TOKEN_BASE}\n    @property\n    def key(self):\n        return self.__dict__[\"key\"]\n\n    @key.setter\n    def key(self, value):\n        self.__dict__[\"key\"] = value\n"
                ),
            )],
        )
        .absent(&[("pkg/token_user.py", "MUT107")]),
        Step::new(
            "the base class defines `__setattr__` instead",
            vec![Action::Save(
                "pkg/token_base.py",
                format!(
                    "{TOKEN_BASE}\n    def __setattr__(self, name, value):\n        object.__setattr__(self, name, value)\n"
                ),
            )],
        )
        .absent(&[("pkg/token_user.py", "MUT107")]),
        Step::new(
            "the base class is built on a base heki names no class for",
            vec![Action::Save(
                "pkg/token_base.py",
                format!(
                    "def make_base():\n    return object\n\n\n{}",
                    TOKEN_BASE.replace("class Token:", "class Token(make_base()):")
                ),
            )],
        )
        .absent(&[("pkg/token_user.py", "MUT107")]),
        Step::new(
            "the base class is plain again",
            vec![save("pkg/token_base.py", TOKEN_BASE)],
        )
        .present(&[("pkg/token_user.py", "MUT107")]),
        Step::new(
            "a getter read from an async def in another file starts blocking",
            vec![save("pkg/remote.py", REMOTE_BLOCKING)],
        )
        .present(&[("pkg/reader.py", "EFF101")]),
        Step::new(
            "the getter stops blocking",
            vec![save("pkg/remote.py", REMOTE)],
        )
        .absent(&[("pkg/reader.py", "EFF101")]),
    ]
}

/// Guarded effects across modules.
fn steps_guarded_effects() -> Vec<Step> {
    vec![
        Step::new(
            "a helper in another file gains the guard its caller's constant switches off",
            vec![save("pkg/guard_net.py", GUARD_NET_GUARDED)],
        )
        .present(&[("pkg/guard_default_use.py", "EFF102")])
        .absent(&[("pkg/guard_use.py", "EFF102")]),
        Step::new(
            "the helper opens a URL under a second test the caller's omitted argument switches off",
            vec![save("pkg/guard_net.py", GUARD_NET_TWO_WAYS)],
        )
        .present(&[("pkg/guard_default_use.py", "EFF102")])
        .absent(&[("pkg/guard_use.py", "EFF102")]),
        Step::new(
            "the guarded parameter's default becomes falsy",
            vec![save(
                "pkg/guard_net.py",
                &GUARD_NET_GUARDED.replace("cache=True", "cache=False"),
            )],
        )
        .absent(&[("pkg/guard_default_use.py", "EFF102")]),
        Step::new(
            "the helper loses its guard",
            vec![save("pkg/guard_net.py", GUARD_NET)],
        )
        .present(&[
            ("pkg/guard_use.py", "EFF102"),
            ("pkg/guard_default_use.py", "EFF102"),
        ]),
        Step::new(
            "a helper in another file comes to sleep for its parameter, which the caller passes as zero",
            vec![save(
                "pkg/catalog_nap.py",
                &CATALOG_NAP.replace("sleep(1)", "sleep(n)"),
            )],
        )
        .absent(&[
            ("pkg/catalog_use.py", "EFF101"),
            ("pkg/catalog_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the caller passes a sleep the catalog has no case for",
            vec![save(
                "pkg/catalog_use.py",
                &CATALOG_USE.replace("nap(0)", "nap(5)"),
            )],
        )
        .present(&[("pkg/catalog_use.py", "EFF101")]),
        Step::new(
            "the caller passes zero again",
            vec![save("pkg/catalog_use.py", CATALOG_USE)],
        )
        .absent(&[
            ("pkg/catalog_use.py", "EFF101"),
            ("pkg/catalog_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the helper sleeps for a constant again",
            vec![save("pkg/catalog_nap.py", CATALOG_NAP)],
        )
        .present(&[("pkg/catalog_use.py", "EFF101")]),
        Step::new(
            "the helper queries the connection it is passed, a connection opened on a file",
            vec![
                save("pkg/catalog_nap.py", CATALOG_QUERY),
                save("pkg/catalog_use.py", CATALOG_QUERY_USE),
            ],
        )
        .present(&[("pkg/catalog_use.py", "EFF101")]),
        Step::new(
            "the caller passes a connection to a database in memory",
            vec![save(
                "pkg/catalog_use.py",
                &CATALOG_QUERY_USE.replace("cache.db", ":memory:"),
            )],
        )
        .absent(&[
            ("pkg/catalog_use.py", "EFF101"),
            ("pkg/catalog_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "a connection class in another file connects lazily",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN.replace(
                    "        self._sock = urlopen",
                    "        if self._sock is None:\n            self._sock = urlopen",
                ),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class connects in a cached property",
            vec![save("pkg/guard_conn.py", GUARD_CONN_CACHED)],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the cached property becomes a plain property",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN_CACHED.replace("@cached_property", "@property"),
            )],
        )
        .present(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class keeps its connections in a dict by key",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        self._socks = {}")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        if \"main\" not in self._socks:\n            self._socks[\"main\"] = urlopen(\"https://example.com\")",
                    ),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class fills the dict in the `except KeyError:` clause of the lookup",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        self._socks = {}")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        try:\n            return self._socks[\"main\"]\n        except KeyError:\n            self._socks[\"main\"] = urlopen(\"https://example.com\")",
                    ),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the `try` also reads an item the dict never gets",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        self._socks = {}")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        try:\n            self._socks[\"other\"]\n            return self._socks[\"main\"]\n        except KeyError:\n            self._socks[\"main\"] = urlopen(\"https://example.com\")",
                    ),
            )],
        )
        .present(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class sets the socket in the `except AttributeError:` clause of its read",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        pass")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        try:\n            return self._sock\n        except AttributeError:\n            self._sock = urlopen(\"https://example.com\")",
                    ),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the `try` also calls a method of the socket, which may raise `AttributeError` once it is set",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        pass")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        try:\n            self._sock.fileno()\n            return self._sock\n        except AttributeError:\n            self._sock = urlopen(\"https://example.com\")",
                    ),
            )],
        )
        .present(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class fills the dict by `setdefault` after `not in`",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN
                    .replace("        self._sock = None", "        self._socks = {}")
                    .replace(
                        "        self._sock = urlopen(\"https://example.com\")",
                        "        if \"main\" not in self._socks:\n            self._socks.setdefault(\"main\", urlopen(\"https://example.com\"))",
                    ),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "a `functools` cache keeps the connection",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN.replace("    def send", "    @functools.lru_cache(maxsize=None)\n    def send").replace("from urllib", "import functools\nfrom urllib"),
            )],
        )
        .absent(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the cache keeps nothing",
            vec![save(
                "pkg/guard_conn.py",
                &GUARD_CONN.replace("    def send", "    @functools.lru_cache(maxsize=0)\n    def send").replace("from urllib", "import functools\nfrom urllib"),
            )],
        )
        .present(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "the connection class connects on every call again",
            vec![save("pkg/guard_conn.py", GUARD_CONN)],
        )
        .present(&[("pkg/guard_conn_use.py", "EFF102")]),
        Step::new(
            "a reader in another file gains the `hasattr` test a buffer argument decides",
            vec![save("pkg/buf_read.py", BUF_READ_HASATTR)],
        )
        .present(&[("pkg/buf_default_use.py", "EFF101 [heuristic]")])
        .absent(&[("pkg/buf_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the reader tests an attribute a buffer may lack",
            vec![save(
                "pkg/buf_read.py",
                &BUF_READ_HASATTR.replace("\"read\")", "\"name\")"),
            )],
        )
        .present(&[("pkg/buf_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the reader rebinds a missing argument to a buffer before its `isinstance` test",
            vec![save("pkg/buf_read.py", BUF_READ_REBINDING)],
        )
        .absent(&[
            ("pkg/buf_use.py", "EFF101 [heuristic]"),
            ("pkg/buf_default_use.py", "EFF101 [heuristic]"),
        ]),
        Step::new(
            "the reader loses its tests",
            vec![save("pkg/buf_read.py", BUF_READ)],
        )
        .present(&[
            ("pkg/buf_use.py", "EFF101"),
            ("pkg/buf_default_use.py", "EFF101"),
        ]),
        Step::new(
            "a function in another file returns a tuple display, which decides the reader's `isinstance` test",
            vec![save(
                "pkg/ret_deps.py",
                &RET_DEPS.replace("\"https://example.com\"", "(\"https://example.com\",)"),
            )],
        )
        .absent(&[("pkg/ret_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "the function returns a string again",
            vec![save("pkg/ret_deps.py", RET_DEPS)],
        )
        .present(&[("pkg/ret_use.py", "EFF101 [heuristic]")]),
        Step::new(
            "a parameter annotated with a class another module derives from the tested class decides the callee's `isinstance` test",
            vec![
                Action::Create("pkg/infer_models.py", INFER_MODELS.to_owned()),
                Action::Create("pkg/infer_use.py", INFER_USE.to_owned()),
            ],
        )
        .absent(&[("pkg/infer_use.py", "EFF102")]),
        Step::new(
            "the annotated class no longer derives from the tested class",
            vec![Action::Save(
                "pkg/infer_models.py",
                INFER_MODELS.replace("class Model(Base):", "class Model:"),
            )],
        )
        .present(&[("pkg/infer_use.py", "EFF102")]),
        Step::new(
            "the annotated class derives from the tested class again",
            vec![save("pkg/infer_models.py", INFER_MODELS)],
        )
        .absent(&[("pkg/infer_use.py", "EFF102")]),
        Step::new(
            "a helper in another file keeps its connection in a module global",
            vec![save(
                "pkg/guard_global.py",
                &GUARD_GLOBAL.replace(
                    "    _conn = urlopen",
                    "    if _conn is None:\n        _conn = urlopen",
                ),
            )],
        )
        .absent(&[("pkg/guard_global_use.py", "EFF102")]),
        Step::new(
            "the helper connects on every call again",
            vec![save("pkg/guard_global.py", GUARD_GLOBAL)],
        )
        .present(&[("pkg/guard_global_use.py", "EFF102")]),
        Step::new(
            "the helper keeps its connection unless a flag the loop leaves at its default forces it",
            vec![save(
                "pkg/guard_global.py",
                &GUARD_GLOBAL.replace(
                    "def conn():\n    global _conn\n    _conn = urlopen",
                    "def conn(force=False):\n    global _conn\n    if _conn is None or force:\n        _conn = urlopen",
                ),
            )],
        )
        .absent(&[("pkg/guard_global_use.py", "EFF102")]),
        Step::new(
            "the loop passes the flag set",
            vec![save(
                "pkg/guard_global_use.py",
                &GUARD_GLOBAL_USE.replace("conn()", "conn(force=True)"),
            )],
        )
        .present(&[("pkg/guard_global_use.py", "EFF102")]),
        Step::new(
            "the loop and the helper are as they were",
            vec![
                save("pkg/guard_global.py", GUARD_GLOBAL),
                save("pkg/guard_global_use.py", GUARD_GLOBAL_USE),
            ],
        )
        .present(&[("pkg/guard_global_use.py", "EFF102")]),
        Step::new(
            "a forced call resets the kept session through a helper of another file",
            vec![
                Action::Create("pkg/reset_clear.py", RESET_CLEAR.to_owned()),
                Action::Create("pkg/reset_pool.py", RESET_POOL.to_owned()),
                Action::Create("pkg/reset_use.py", RESET_USE.to_owned()),
            ],
        )
        .present(&[("pkg/reset_use.py", "EFF102")]),
        Step::new(
            "the helper stops resetting it",
            vec![save(
                "pkg/reset_clear.py",
                &RESET_CLEAR.replace("pool._inner = None", "print(pool)"),
            )],
        )
        .absent(&[("pkg/reset_use.py", "EFF102")]),
        Step::new(
            "the helper resets it again",
            vec![save("pkg/reset_clear.py", RESET_CLEAR)],
        )
        .present(&[("pkg/reset_use.py", "EFF102")]),
        Step::new(
            "a helper of another file resets its own global of the kept global's name",
            vec![
                Action::Create("pkg/glob_kept.py", GLOB_KEPT.to_owned()),
                Action::Create("pkg/glob_reset.py", GLOB_RESET.to_owned()),
                Action::Create("pkg/glob_use.py", GLOB_USE.to_owned()),
            ],
        )
        .absent(&[("pkg/glob_use.py", "EFF102")]),
        Step::new(
            "the helper resets the kept module's global",
            vec![save(
                "pkg/glob_reset.py",
                &GLOB_RESET.replace("    global _session\n    _session", "    glob_kept._session"),
            )],
        )
        .present(&[("pkg/glob_use.py", "EFF102")]),
        Step::new(
            "the helper resets its own global again",
            vec![save("pkg/glob_reset.py", GLOB_RESET)],
        )
        .absent(&[("pkg/glob_use.py", "EFF102")]),
        Step::new(
            "the helper resets the kept module's global another file re-exports",
            vec![
                Action::Create("pkg/glob_other.py", "_session = None\n".to_owned()),
                Action::Create("pkg/glob_bridge.py", GLOB_BRIDGE.to_owned()),
                save("pkg/glob_reset.py", GLOB_RESET_BRIDGED),
            ],
        )
        .present(&[("pkg/glob_use.py", "EFF102")]),
        Step::new(
            "the re-export names another module",
            vec![save(
                "pkg/glob_bridge.py",
                &GLOB_BRIDGE.replace("glob_kept", "glob_other"),
            )],
        )
        .absent(&[("pkg/glob_use.py", "EFF102")]),
        Step::new(
            "the re-export names the kept module again",
            vec![save("pkg/glob_bridge.py", GLOB_BRIDGE)],
        )
        .present(&[("pkg/glob_use.py", "EFF102")]),
    ]
}

const GLOB_BRIDGE: &str = "from pkg import glob_kept as target\n";
const GLOB_RESET_BRIDGED: &str =
    "from pkg.glob_bridge import target\n\n\ndef reset():\n    target._session = None\n";

const GLOB_KEPT: &str = "import requests\n\n_session = None\n\n\ndef get():\n    global _session\n    if _session is None:\n        _session = requests.Session()\n    return _session\n";
const GLOB_RESET: &str = "from pkg import glob_kept\n\n_session = None\n\n\ndef reset():\n    global _session\n    _session = None\n";
const GLOB_USE: &str = "from pkg import glob_kept\nfrom pkg.glob_reset import reset\n\n\ndef wrapped():\n    return glob_kept.get()\n\n\ndef outer(force=False):\n    if force:\n        reset()\n    return wrapped()\n\n\ndef run(urls):\n    for u in urls:\n        outer(True)\n";

const RESET_CLEAR: &str = "def clear(pool):\n    pool._inner = None\n";
const RESET_POOL: &str = "import requests\n\nfrom pkg.reset_clear import clear\n\n\nclass Pool:\n    def __init__(self):\n        self._inner = None\n        self._outer = None\n\n    def inner(self):\n        if self._inner is None:\n            self._inner = requests.Session()\n        return self._inner\n\n    def outer(self, force=False):\n        if self._outer is None or force:\n            if force:\n                clear(self)\n            self._outer = self.inner()\n        return self._outer\n";
const RESET_USE: &str = "from pkg.reset_pool import Pool\n\n\ndef run(urls, pool: Pool):\n    for u in urls:\n        pool.outer(True)\n";

/// Contracts: the reports of private helpers move between them and their callers.
fn steps_contracts() -> Vec<Step> {
    vec![
        Step::new(
            "only allowed functions call the private helpers",
            vec![save("pkg/store.py", STORE_CALLING)],
        )
        .absent(&[("pkg/ops.py", "MUT201"), ("pkg/ops.py", "MUT203")]),
        Step::new(
            "a non-allowed caller of the private helpers",
            vec![save("pkg/service.py", SERVICE_CALLING)],
        )
        .present(&[("pkg/service.py", "MUT201"), ("pkg/service.py", "MUT203")]),
        Step::new(
            "the non-allowed caller stops calling them",
            vec![save("pkg/service.py", SERVICE)],
        )
        .absent(&[("pkg/service.py", "MUT201"), ("pkg/service.py", "MUT203")]),
        Step::new(
            "no caller is left: the helpers report themselves",
            vec![save("pkg/store.py", STORE)],
        )
        .present(&[("pkg/ops.py", "MUT201"), ("pkg/ops.py", "MUT203")]),
        Step::new(
            "the allowed caller calls the helpers again",
            vec![save("pkg/store.py", STORE_CALLING)],
        )
        .absent(&[("pkg/ops.py", "MUT201")]),
        // The functions handed on are part of the parsed contract, which the check of the
        // helper's module does not read.
        Step::new(
            "a third module hands a helper on as a value: it reports itself",
            vec![Action::Create("pkg/ops_handed.py", OPS_HANDED.to_owned())],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "the module handing it on is removed",
            vec![Action::Delete("pkg/ops_handed.py")],
        )
        .absent(&[("pkg/ops.py", "MUT201")]),
    ]
}

// The allowed functions the help of a contract report names, in other files.
const STORE_WRITING: &str = "from pkg.model import Registry, Vault\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        r.entries.append(x)\n";
const STORE_WRITING_MOVED: &str = "from pkg.model import Registry, Vault\n\n\n# The store.\nclass Store:\n    def put(self, r: Registry, x):\n        r.entries.append(x)\n";
const STORE_MORE: &str = "from pkg.ledger import Ledger\nfrom pkg.model import Registry, Vault\n\n\nclass Store:\n    def add(self, r: Registry):\n        r.entries.append(1)\n\n    def look(self, v: Vault):\n        return v.secret\n\n    def pay(self, l: Ledger):\n        return l.post(1)\n";
const STORE_MORE_SILENT: &str = "from pkg.ledger import Ledger\nfrom pkg.model import Registry, Vault\n\n\nclass Store:\n    def add(self, r: Registry):\n        return 1\n\n    def look(self, v: Vault):\n        return v.secret\n\n    def pay(self, l: Ledger):\n        return l.post(1)\n";
// A subclass of the call target `Receipt`, constructed outside the allowed callers, and the
// allowed `Store` starting to construct it.
const SLIPS: &str = "from pkg.ledger import Receipt\n\n\nclass Slip(Receipt):\n    pass\n\n\ndef issue():\n    return Slip(1)\n";
const STORE_ISSUING: &str = "from pkg.model import Registry, Vault\nfrom pkg.slips import Slip\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        return x\n\n    def issue(self):\n        return Slip(2)\n";
const STORE_NOT_ISSUING: &str = "from pkg.model import Registry, Vault\nfrom pkg.slips import Slip\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        return x\n\n    def issue(self):\n        return 2 if Slip else 3\n";
// A call of the call target `Ledger.post` outside the allowed callers, and the allowed `Store`
// starting to call it by name.
const PAYER: &str =
    "from pkg.ledger import Ledger\n\n\ndef pay_out(l: Ledger):\n    return l.post(5)\n";
const STORE_PAYING: &str = "from pkg.ledger import Ledger\nfrom pkg.model import Registry, Vault\nfrom pkg.slips import Slip\n\n\nclass Store:\n    def put(self, r: Registry, x):\n        return x\n\n    def issue(self):\n        return 2 if Slip else 3\n\n    def pay(self, l: Ledger):\n        return l.post(1)\n";
// A write no path announces, whose help names `pkg.grow.grow`: its announcement comes from
// `pkg.announce`.
const CARELESS: &str =
    "from pkg.nodes import Node\n\n\ndef careless(node: Node, kid):\n    node.kids.append(kid)\n";
// Owner targets named by private members (`Purse.__count`), which the class's own methods write
// and read under the mangled names (`_Purse__count`).
const PURSE_CONTRACTS: &str = "\n[[tool.heki.write-owners]]\nname = \"purse\"\ntargets = [\"Purse.__count\"]\nallowed-writers = [\"Purse.*\"]\n\n[[tool.heki.read-owners]]\nname = \"purse-seal\"\ntargets = [\"Purse.__seal\"]\nallowed-readers = [\"Purse.*\"]\n";
const PURSE: &str = "class Purse:\n    def __init__(self):\n        self.__count = []\n        self.__seal = 0\n\n    def add(self, x):\n        return x\n\n    def seal(self):\n        return 0\n";
const PURSE_WRITING: &str = "class Purse:\n    def __init__(self):\n        self.__count = []\n        self.__seal = 0\n\n    def add(self, x):\n        self.__count.append(x)\n\n    def seal(self):\n        return 0\n";
const PURSE_READING: &str = "class Purse:\n    def __init__(self):\n        self.__count = []\n        self.__seal = 0\n\n    def add(self, x):\n        return x\n\n    def seal(self):\n        print(self.__seal)\n        return 0\n";
const PURSE_USE: &str = "from pkg.purse import Purse\n\n\ndef poke(t: Purse):\n    t._Purse__count.append(1)\n\n\ndef peek(t: Purse):\n    return t._Purse__seal\n";
// An `invalidation` contract whose `exempt-writers` names a class: the writes of its methods
// are allowed, and the help of a report in another file names the method writing the target.
const KEEPER_CONTRACT: &str = "\n[[tool.heki.invalidation]]\nname = \"kept\"\ntargets = [\"Node.kids\"]\ninvalidators = [\"Index.refresh\"]\nexempt-writers = [\"pkg.keeper.Keeper\"]\n";
const KEEPER: &str = "from pkg.nodes import Node\n\n\nclass Keeper:\n    def prune(self, node: Node):\n        return node\n";
const KEEPER_WRITING: &str = "from pkg.nodes import Node\n\n\nclass Keeper:\n    def prune(self, node: Node):\n        node.kids.clear()\n";

/// The help of a contract report names the allowed functions of other files that do what it
/// shows: a function starts and stops writing the target, constructing a subclass of a call
/// target, or calling a call target by name, a module with another one comes and goes, a line
/// added above one changes nothing the help names, and a method of a class an invalidation
/// contract exempts starts and stops writing the target.
fn steps_allowed_examples() -> Vec<Step> {
    vec![
        Step::new(
            "an allowed writer starts writing the target itself",
            vec![save("pkg/store.py", STORE_WRITING)],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "a comment above the allowed writer",
            vec![save("pkg/store.py", STORE_WRITING_MOVED)],
        )
        .present(&[("pkg/ops.py", "MUT201")])
        .cutoff(),
        Step::new(
            "a new module defines another allowed writer, reader, and caller",
            vec![Action::Create("pkg/store_more.py", STORE_MORE.to_owned())],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "the allowed writer of the new module stops writing the target",
            vec![save("pkg/store_more.py", STORE_MORE_SILENT)],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "the allowed writer of the new module writes the target again",
            vec![save("pkg/store_more.py", STORE_MORE)],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "the new module is deleted",
            vec![Action::Delete("pkg/store_more.py")],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "the allowed writer stops writing the target",
            vec![save("pkg/store.py", STORE)],
        )
        .present(&[("pkg/ops.py", "MUT201")]),
        Step::new(
            "a module constructs a subclass of a call target outside the allowed callers",
            vec![Action::Create("pkg/slips.py", SLIPS.to_owned())],
        )
        .present(&[("pkg/slips.py", "MUT204")]),
        Step::new(
            "an allowed caller that reads the subclass",
            vec![save("pkg/store.py", STORE_NOT_ISSUING)],
        )
        .present(&[("pkg/slips.py", "MUT204")]),
        Step::new(
            "the allowed caller starts constructing the subclass",
            vec![save("pkg/store.py", STORE_ISSUING)],
        )
        .present(&[("pkg/slips.py", "MUT204")]),
        Step::new(
            "the allowed caller stops constructing it",
            vec![save("pkg/store.py", STORE_NOT_ISSUING)],
        )
        .present(&[("pkg/slips.py", "MUT204")]),
        Step::new(
            "a module calls a call target outside the allowed callers",
            vec![Action::Create("pkg/payer.py", PAYER.to_owned())],
        )
        .present(&[("pkg/payer.py", "MUT204")]),
        Step::new(
            "the allowed caller starts calling the target by name",
            vec![save("pkg/store.py", STORE_PAYING)],
        )
        .present(&[("pkg/payer.py", "MUT204")]),
        Step::new(
            "the allowed caller stops calling it",
            vec![save("pkg/store.py", STORE_NOT_ISSUING)],
        )
        .present(&[("pkg/payer.py", "MUT204")]),
        Step::new(
            "a module writes an invalidation target no path announces",
            vec![Action::Create("pkg/careless.py", CARELESS.to_owned())],
        )
        .present(&[("pkg/careless.py", "MUT208")]),
        Step::new(
            "the helper announcing an allowed writer's change in another module stops",
            vec![save("pkg/announce.py", ANNOUNCE_SILENT)],
        )
        .present(&[("pkg/careless.py", "MUT208"), ("pkg/grow.py", "MUT208")]),
        Step::new(
            "the helper announces the change again",
            vec![save("pkg/announce.py", ANNOUNCE)],
        )
        .present(&[("pkg/careless.py", "MUT208")])
        .absent(&[("pkg/grow.py", "MUT208")]),
        Step::new(
            "a module writes and reads private owner targets of a class in another module",
            vec![
                Action::Configure(format!("{CONFIG}{PURSE_CONTRACTS}")),
                Action::Create("pkg/purse.py", PURSE.to_owned()),
                Action::Create("pkg/purse_use.py", PURSE_USE.to_owned()),
            ],
        )
        .present(&[
            ("pkg/purse_use.py", "MUT201"),
            ("pkg/purse_use.py", "MUT203"),
        ]),
        Step::new(
            "a method of the class starts writing its private target",
            vec![save("pkg/purse.py", PURSE_WRITING)],
        )
        .present(&[
            ("pkg/purse_use.py", "MUT201"),
            ("pkg/purse_use.py", "MUT203"),
        ]),
        Step::new(
            "it stops, and another starts reading the other private target",
            vec![save("pkg/purse.py", PURSE_READING)],
        )
        .present(&[
            ("pkg/purse_use.py", "MUT201"),
            ("pkg/purse_use.py", "MUT203"),
        ]),
        Step::new(
            "the methods neither write nor read them",
            vec![save("pkg/purse.py", PURSE)],
        )
        .present(&[
            ("pkg/purse_use.py", "MUT201"),
            ("pkg/purse_use.py", "MUT203"),
        ]),
        Step::new(
            "an invalidation contract exempts a class of a new module",
            vec![
                Action::Configure(format!("{CONFIG}{KEEPER_CONTRACT}")),
                Action::Create("pkg/keeper.py", KEEPER.to_owned()),
            ],
        )
        .present(&[("pkg/careless.py", "MUT208")]),
        Step::new(
            "a method of the exempt class starts writing the target",
            vec![save("pkg/keeper.py", KEEPER_WRITING)],
        )
        .present(&[("pkg/careless.py", "MUT208")]),
        Step::new(
            "the method stops writing it",
            vec![save("pkg/keeper.py", KEEPER)],
        )
        .present(&[("pkg/careless.py", "MUT208")]),
    ]
}

// A write owner and an invalidation contract whose function tables select a method and its
// overrides in the subclasses of its class. The classes are in one module, a middle
// class in a second, the subclasses in a third, and a private helper in a fourth.
const OVERRIDE_CONTRACTS: &str = "\n[[tool.heki.write-owners]]\nname = \"shelf\"\ntargets = [\"Shelf.items\"]\nallowed-writers = [{ subclasses-of = [\"pkg.ov_base.Keeper\"], methods = \"store\" }]\n\n[[tool.heki.invalidation]]\nname = \"catalog\"\ntargets = [\"Leaf.kids\"]\ninvalidators = [{ subclasses-of = [\"pkg.ov_base.Catalog\"], methods = \"refresh\" }]\n";
const OV_BASE: &str = "class Shelf:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n\nclass Keeper:\n    def store(self, shelf: Shelf) -> None:\n        shelf.items.append(1)\n\n\nclass Leaf:\n    def __init__(self) -> None:\n        self.kids: list[int] = []\n\n\nclass Catalog:\n    def refresh(self) -> None:\n        pass\n";
const OV_MID: &str = "from pkg.ov_base import Catalog, Keeper\n\n\nclass Mid(Keeper):\n    pass\n\n\nclass MidCatalog(Catalog):\n    pass\n";
const OV_MID_BASELESS: &str = "from pkg.ov_base import Catalog, Keeper\n\n\nclass Mid:\n    pass\n\n\nclass MidCatalog:\n    pass\n";
const OV_HELP: &str = "from pkg.ov_base import Shelf\n\n\ndef _fill(shelf: Shelf) -> None:\n    shelf.items.append(2)\n";
const OV_SUB_WRITING: &str = "from pkg.ov_base import Shelf\nfrom pkg.ov_mid import Mid\n\n\nclass Sub(Mid):\n    def store(self, shelf: Shelf) -> None:\n        shelf.items.append(3)\n";
const OV_SUB_HELPED: &str = "from pkg.ov_base import Shelf\nfrom pkg.ov_help import _fill\nfrom pkg.ov_mid import Mid\n\n\nclass Sub(Mid):\n    def store(self, shelf: Shelf) -> None:\n        _fill(shelf)\n";
const OV_GROW: &str = "from pkg.ov_base import Leaf\nfrom pkg.ov_mid import MidCatalog\n\n\nclass FastCatalog(MidCatalog):\n    def refresh(self) -> None:\n        pass\n\n\ndef grow(leaf: Leaf, catalog: FastCatalog) -> None:\n    leaf.kids.append(1)\n    catalog.refresh()\n";

/// Function tables over a class and its subclasses: an override added in a new subclass, a
/// helper that runs only inside an override, a base removed from a class above the override in
/// another module, and an invalidation contract whose invalidator's override announces a write.
fn steps_override_tables() -> Vec<Step> {
    vec![
        Step::new(
            "contracts with the tables, and a private helper no function calls",
            vec![
                Action::Configure(format!("{CONFIG}{OVERRIDE_CONTRACTS}")),
                Action::Create("pkg/ov_base.py", OV_BASE.to_owned()),
                Action::Create("pkg/ov_mid.py", OV_MID.to_owned()),
                Action::Create("pkg/ov_help.py", OV_HELP.to_owned()),
            ],
        )
        .present(&[("pkg/ov_help.py", "MUT201")]),
        Step::new(
            "a new subclass in another module overrides the allowed writer",
            vec![Action::Create("pkg/ov_sub.py", OV_SUB_WRITING.to_owned())],
        )
        .absent(&[("pkg/ov_sub.py", "MUT201")]),
        Step::new(
            "the override hands its write to the private helper",
            vec![save("pkg/ov_sub.py", OV_SUB_HELPED)],
        )
        .absent(&[("pkg/ov_help.py", "MUT201"), ("pkg/ov_sub.py", "MUT201")]),
        Step::new(
            "the class between the override and the allowed writer drops its base",
            vec![save("pkg/ov_mid.py", OV_MID_BASELESS)],
        )
        .present(&[("pkg/ov_sub.py", "MUT201")]),
        Step::new("the base is back", vec![save("pkg/ov_mid.py", OV_MID)])
            .absent(&[("pkg/ov_help.py", "MUT201"), ("pkg/ov_sub.py", "MUT201")]),
        Step::new(
            "a write announced by an override of the invalidator",
            vec![Action::Create("pkg/ov_grow.py", OV_GROW.to_owned())],
        )
        .absent(&[("pkg/ov_grow.py", "MUT208")]),
        Step::new(
            "the class between the override and the invalidator drops its base",
            vec![save("pkg/ov_mid.py", OV_MID_BASELESS)],
        )
        .present(&[("pkg/ov_grow.py", "MUT208"), ("pkg/ov_sub.py", "MUT201")]),
        Step::new(
            "the base is back again",
            vec![save("pkg/ov_mid.py", OV_MID)],
        )
        .absent(&[("pkg/ov_grow.py", "MUT208"), ("pkg/ov_sub.py", "MUT201")]),
        Step::new(
            "the override is removed",
            vec![Action::Delete("pkg/ov_sub.py")],
        )
        .present(&[("pkg/ov_help.py", "MUT201")]),
    ]
}

/// Files: a module created and deleted, a stub next to a module, and a package over the
/// module of the same name.
fn steps_files() -> Vec<Step> {
    vec![
        Step::new(
            "a module its caller imports is created",
            vec![Action::Create("pkg/extra.py", EXTRA.to_owned())],
        )
        .present(&[("pkg/uses_extra.py", "EFF101")]),
        Step::new(
            "the module is deleted",
            vec![Action::Delete("pkg/extra.py")],
        )
        .absent(&[("pkg/uses_extra.py", "EFF101")]),
        Step::new(
            "a stub next to a module",
            vec![Action::Create("pkg/svc.pyi", SVC_STUB.to_owned())],
        ),
        Step::new("the stub is removed", vec![Action::Delete("pkg/svc.pyi")])
            .present(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the module is deleted while its stub stays",
            vec![
                Action::Create("pkg/svc.pyi", SVC_STUB.to_owned()),
                Action::Delete("pkg/svc.py"),
            ],
        )
        .absent(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the module is back next to its stub",
            vec![Action::Create("pkg/svc.py", SVC.to_owned())],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the stub is removed again",
            vec![Action::Delete("pkg/svc.pyi")],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        // Python imports a package over the module of the same name.
        Step::new(
            "a package next to the module of the same name",
            vec![Action::Create(
                "pkg/svc/__init__.py",
                SVC_PACKAGE.to_owned(),
            )],
        )
        .absent(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the package's module is edited",
            vec![save("pkg/svc.py", &format!("{SVC}# edited\n"))],
        )
        .absent(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the package is removed",
            vec![Action::Delete("pkg/svc/__init__.py")],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
    ]
}

/// The configuration changes while the server runs.
fn steps_configuration() -> Vec<Step> {
    vec![
        Step::new(
            "the configuration gains a write owner with a message",
            vec![Action::Configure(format!(
                "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"boxes\"\ntargets = [\"Box.items\"]\nmessage = \"fill boxes in their constructor\"\n"
            ))],
        )
        .present(&[("pkg/shapes.py", "MUT201")]),
        Step::new(
            "the write owner is removed again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .absent(&[("pkg/shapes.py", "MUT201")]),
        Step::new(
            "the configuration becomes invalid",
            vec![Action::Configure(CONFIG.replace(
                "[tool.heki.lint]\n",
                "[tool.heki.lint]\nselect = [\"NOPE1\"]\n",
            ))],
        )
        .absent(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the configuration is valid again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        // The oracle compares the severity: the server republishes the report as a warning.
        Step::new(
            "the configuration makes the blocking-call rule a warning",
            vec![Action::Configure(format!(
                "{CONFIG}\n[tool.heki.lint.severity]\nEFF101 = \"warning\"\n"
            ))],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "the rule is an error again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        // The places of the contracts are compared too: each step moves the ones a report shows.
        Step::new(
            "a comment above the contracts moves the place of each",
            vec![Action::Configure(format!("# contracts\n\n{CONFIG}"))],
        )
        .present(&[("pkg/svc_user.py", "EFF101")]),
        Step::new(
            "a write owner in an included file",
            vec![
                Action::Write("contracts/boxes.toml", BOXES.to_owned()),
                Action::Configure(with_boxes()),
            ],
        )
        .present(&[("pkg/shapes.py", "MUT201")]),
        Step::new(
            "the included file's table moves down",
            vec![Action::Write(
                "contracts/boxes.toml",
                format!("# boxes\n\n{BOXES}"),
            )],
        )
        .present(&[("pkg/shapes.py", "MUT201")]),
        // A report whose access matches an entry by its pattern points at that entry.
        Step::new(
            "contracts of an included file match by the globs of a group",
            vec![
                Action::Write("contracts/dials.toml", DIAL_CONTRACTS.to_owned()),
                Action::Configure(with_included("contracts/dials.toml")),
            ],
        )
        .present(DIAL_CONTRACT_REPORTS),
        Step::new(
            "the group moves down",
            vec![Action::Write(
                "contracts/dials.toml",
                format!("# dials\n\n{DIAL_CONTRACTS}"),
            )],
        )
        .present(DIAL_CONTRACT_REPORTS),
        Step::new(
            "the included file is gone from the configuration",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .absent(&[("pkg/shapes.py", "MUT201")]),
    ]
}

/// An effect boundary, an invalidation contract, and an import boundary of an included file
/// whose reports match their entries by globs ([`DIAL_CONTRACT_REPORTS`]), two of them from a
/// group.
const DIAL_CONTRACTS: &str = "\
[groups]
levels = [\"Gauge.lev*\"]

[[effect-boundaries]]
name = \"turning\"
scopes = [\"pkg.dial_user.turn\"]
forbid-writes = [\"@levels\"]

[[invalidation]]
name = \"gauges\"
targets = [\"Node.kids\", \"@levels\"]
invalidators = [\"pkg.dials.recalibrate\"]

[[import-boundaries]]
name = \"dial-layers\"
importers = [\"pkg.dial_user\"]
forbidden-imports = [\"pkg.imp_db\", \"pkg.dial_o*\"]
";

const DIAL_CONTRACT_REPORTS: &[(&str, &str)] = &[
    ("pkg/dial_user.py", "EFF201"),
    ("pkg/dial_user.py", "MUT208"),
    ("pkg/dial_user.py", "IMP201"),
];

/// [`CONFIG`] including `file`.
fn with_included(file: &str) -> String {
    CONFIG.replace(
        "[tool.heki.lint]\n",
        &format!("[tool.heki]\ninclude = [\"{file}\"]\n\n[tool.heki.lint]\n"),
    )
}

/// A write owner of an included file ([`with_boxes`]).
const BOXES: &str = "[[write-owners]]\nname = \"boxes\"\ntargets = [\"Box.items\"]\n";

/// [`CONFIG`] including `contracts/boxes.toml`.
fn with_boxes() -> String {
    with_included("contracts/boxes.toml")
}

const MEMBER_PYPROJECT: &str = "[project]\nname = \"member\"\n";
const MEMBER_HELPER: &str = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
const MEMBER_CALLER: &str = "from acme_core.io import wait\n\n\nasync def go():\n    wait()\n";
const MEMBER_CALL: &[(&str, &str)] = &[("packages/api/acme_api/server.py", "EFF101")];

const TEST_FILE_BLOCKING: &str = "import time\n\n\nasync def poll():\n    time.sleep(1)\n";
const TEST_FILE_CHECK: &[(&str, &str)] = &[("shop/check_io.py", "EFF101")];

/// Test code by name: an app's `tests.py`, and the files the `python_files` setting of the pytest
/// settings file names, below its `testpaths`, as the settings file changes while the server
/// runs.
fn steps_test_files() -> Vec<Step> {
    vec![
        Step::new(
            "an app's tests.py is test code, a check module is not yet",
            vec![
                Action::Create("shop/__init__.py", String::new()),
                Action::Create("shop/tests.py", TEST_FILE_BLOCKING.to_owned()),
                Action::Create("shop/check_io.py", TEST_FILE_BLOCKING.to_owned()),
            ],
        )
        .present(TEST_FILE_CHECK)
        .absent(&[("shop/tests.py", "EFF101")]),
        Step::new(
            "pytest.ini names check modules",
            vec![Action::Write(
                "pytest.ini",
                "[pytest]\npython_files = check_*.py\n".to_owned(),
            )],
        )
        .absent(TEST_FILE_CHECK),
        Step::new(
            "testpaths leave the app out",
            vec![Action::Write(
                "pytest.ini",
                "[pytest]\npython_files = check_*.py\ntestpaths = suite\n".to_owned(),
            )],
        )
        .present(TEST_FILE_CHECK),
    ]
}

// A project protocol with its callers (a production module calls it directly and through a helper,
// a test module calls it directly), and a class that implements it by blocking.
const IMPL_PROTOCOL: &str = "from typing import Protocol\n\n\nclass Connection(Protocol):\n    def execute(self, sql: str) -> None: ...\n\n\nclass Store:\n    def __init__(self, conn: Connection) -> None:\n        self.conn = conn\n\n    def save_all(self, rows: list[str]) -> None:\n        for row in rows:\n            self.conn.execute(row)\n";
const IMPL_CALLS: &str = "from pkg.impl_protocol import Connection, Store\n\n\nasync def handler(conn: Connection, rows: list[str]) -> None:\n    Store(conn).save_all(rows)\n\n\nasync def direct(conn: Connection) -> None:\n    conn.execute(\"select 1\")\n";
const IMPL_TEST_CALLS: &str = "from pkg.impl_protocol import Connection\n\n\nasync def test_direct(conn: Connection) -> None:\n    conn.execute(\"select 1\")\n";
const IMPL_BLOCKING: &str = "import time\n\n\nclass SlowConnection:\n    def execute(self, sql: str) -> None:\n        time.sleep(0.01)\n";

/// The implementers of a project protocol a call goes through follow the module of the call
/// (`ProjectDecls::protocol_implementations`, kept as `ImplementedBy { every, production }`):
/// code outside test modules sees the classes of production modules, test code sees every class.
/// A class added to or removed from a test module, or a production module, changes the reports
/// of the callers in the files that did not change, in the right kind of module only, and a test
/// module's fakes past the eight a call follows leave test code's call unresolved while the
/// production calls keep their reports.
fn steps_protocol_implementers() -> Vec<Step> {
    const PRODUCTION_CALLS: Reported = &[(5, "EFF101 [heuristic]"), (9, "EFF101 [heuristic]")];
    const TEST_CALL: &[(&str, &str)] = &[("tests/test_impl_calls.py", "EFF101 [heuristic]")];
    const CALLS: &str = "pkg/impl_calls.py";
    let config = CONFIG.replacen(
        "[tool.heki.lint]\n",
        "[tool.heki.lint]\nrelax-async-in-tests = false\n",
        1,
    );
    let fakes_past_the_limit: String = (0..9).fold(IMPL_BLOCKING.to_owned(), |text, n| {
        format!(
            "{text}\n\nclass Fake{n}:\n    def execute(self, sql: str) -> None:\n        pass\n"
        )
    });
    vec![
        Step::new(
            "a protocol no class implements: no call through it runs anything",
            vec![
                Action::Configure(config),
                Action::Create("pkg/impl_protocol.py", IMPL_PROTOCOL.to_owned()),
                Action::Create(CALLS, IMPL_CALLS.to_owned()),
                Action::Create("tests/test_impl_calls.py", IMPL_TEST_CALLS.to_owned()),
            ],
        )
        .reported(CALLS, &[])
        .absent(TEST_CALL),
        Step::new(
            "a test module adds an implementer that blocks: only the test call runs it",
            vec![Action::Create(
                "tests/impl_fakes.py",
                IMPL_BLOCKING.to_owned(),
            )],
        )
        .reported(CALLS, &[])
        .present(TEST_CALL),
        Step::new(
            "a production module adds one too: both kinds of call run it",
            vec![Action::Create("pkg/impl_disk.py", IMPL_BLOCKING.to_owned())],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .present(TEST_CALL),
        Step::new(
            "the production module's implementer goes: the production calls run nothing again",
            vec![Action::Delete("pkg/impl_disk.py")],
        )
        .reported(CALLS, &[])
        .present(TEST_CALL),
        Step::new(
            "the test module's implementer goes",
            vec![Action::Delete("tests/impl_fakes.py")],
        )
        .reported(CALLS, &[])
        .absent(TEST_CALL),
        Step::new(
            "a production implementer and nine more in a test module: test code's call is past \
             the limit, the production calls follow their one",
            vec![
                Action::Create("pkg/impl_disk.py", IMPL_BLOCKING.to_owned()),
                Action::Create("tests/impl_fakes.py", fakes_past_the_limit),
            ],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .absent(TEST_CALL),
        Step::new(
            "the test module keeps one class: test code's call follows both again",
            vec![save("tests/impl_fakes.py", IMPL_BLOCKING)],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .present(TEST_CALL),
        Step::new(
            "the files and the configuration are restored",
            vec![
                Action::Delete("tests/impl_fakes.py"),
                Action::Delete("pkg/impl_disk.py"),
                Action::Delete("tests/test_impl_calls.py"),
                Action::Delete(CALLS),
                Action::Delete("pkg/impl_protocol.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

// A project class with its callers (a production module calls its method directly and through a
// helper, a test module calls it directly), and a subclass that overrides the method by blocking
// or by doing nothing.
const OVER_BASE: &str = "class Connection:\n    def execute(self, sql: str) -> None:\n        pass\n\n\nclass Store:\n    def __init__(self, conn: Connection) -> None:\n        self.conn = conn\n\n    def save_all(self, rows: list[str]) -> None:\n        for row in rows:\n            self.conn.execute(row)\n";
const OVER_CALLS: &str = "from pkg.over_base import Connection, Store\n\n\nasync def handler(conn: Connection, rows: list[str]) -> None:\n    Store(conn).save_all(rows)\n\n\nasync def direct(conn: Connection) -> None:\n    conn.execute(\"select 1\")\n";
const OVER_TEST_CALLS: &str = "from pkg.over_base import Connection\n\n\nasync def test_direct(conn: Connection) -> None:\n    conn.execute(\"select 1\")\n";
const OVER_BLOCKING: &str = "import time\n\nfrom pkg.over_base import Connection\n\n\nclass SlowConnection(Connection):\n    def execute(self, sql: str) -> None:\n        time.sleep(0.01)\n";
const OVER_QUIET: &str = "from pkg.over_base import Connection\n\n\nclass QuietConnection(Connection):\n    def execute(self, sql: str) -> None:\n        pass\n";

/// The subclasses a call through a project class may run follow the module of the call
/// (`ProjectDecls::direct_subclasses`, with `production_subclasses` beside the full index): code
/// outside test modules sees the subclasses of production modules, test code sees every
/// subclass. A subclass added to or removed from a test module, or a production module, changes
/// the reports of the callers in the files that did not change, in the right kind of module
/// only. A test module's subclasses past the eight overrides a call follows leave test code's call
/// unresolved while the production calls keep their reports, and the claim of an exact report,
/// that every implementation waits, is judged over the subclasses the code sees: a test subclass
/// that overrides the method without waiting turns the report in test code heuristic and leaves
/// the one in production code exact.
fn steps_subclass_overrides() -> Vec<Step> {
    const PRODUCTION_CALLS: Reported = &[(5, "EFF101 [heuristic]"), (9, "EFF101 [heuristic]")];
    const DIRECT_EXACT: Reported = &[(5, "EFF101 [heuristic]"), (9, "EFF101")];
    const TEST_HEURISTIC: &[(&str, &str)] = &[("tests/test_over_calls.py", "EFF101 [heuristic]")];
    const TEST_EXACT: &[(&str, &str)] = &[("tests/test_over_calls.py", "EFF101")];
    const CALLS: &str = "pkg/over_calls.py";
    let config = CONFIG.replacen(
        "[tool.heki.lint]\n",
        "[tool.heki.lint]\nrelax-async-in-tests = false\n",
        1,
    );
    let blocking_base = format!(
        "import time\n\n\n{}",
        OVER_BASE.replacen("        pass\n", "        time.sleep(0.01)\n", 1)
    );
    let subclasses_past_the_limit: String = (0..9).fold(OVER_BLOCKING.to_owned(), |text, n| {
        format!(
            "{text}\n\nclass Fake{n}(Connection):\n    def execute(self, sql: str) -> None:\n        pass\n"
        )
    });
    vec![
        Step::new(
            "a class no subclass overrides: its method waits for nothing",
            vec![
                Action::Configure(config),
                Action::Create("pkg/over_base.py", OVER_BASE.to_owned()),
                Action::Create(CALLS, OVER_CALLS.to_owned()),
                Action::Create("tests/test_over_calls.py", OVER_TEST_CALLS.to_owned()),
            ],
        )
        .reported(CALLS, &[])
        .absent(TEST_HEURISTIC),
        Step::new(
            "a test module adds a subclass whose override blocks: only the test call runs it",
            vec![Action::Create(
                "tests/over_fakes.py",
                OVER_BLOCKING.to_owned(),
            )],
        )
        .reported(CALLS, &[])
        .present(TEST_HEURISTIC),
        Step::new(
            "a production module adds one too: both kinds of call run it",
            vec![Action::Create("pkg/over_disk.py", OVER_BLOCKING.to_owned())],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .present(TEST_HEURISTIC),
        Step::new(
            "the production module's subclass goes: the production calls run nothing again",
            vec![Action::Delete("pkg/over_disk.py")],
        )
        .reported(CALLS, &[])
        .present(TEST_HEURISTIC),
        Step::new(
            "the test module's subclass goes",
            vec![Action::Delete("tests/over_fakes.py")],
        )
        .reported(CALLS, &[])
        .absent(TEST_HEURISTIC),
        Step::new(
            "a production subclass and nine more in a test module: test code's call is past the \
             limit, the production calls follow their one",
            vec![
                Action::Create("pkg/over_disk.py", OVER_BLOCKING.to_owned()),
                Action::Create("tests/over_fakes.py", subclasses_past_the_limit),
            ],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .absent(TEST_HEURISTIC),
        Step::new(
            "the test module keeps one subclass: test code's call follows both again",
            vec![save("tests/over_fakes.py", OVER_BLOCKING)],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .present(TEST_HEURISTIC),
        Step::new(
            "the subclasses go and the base class blocks: the direct call is exact",
            vec![
                Action::Delete("tests/over_fakes.py"),
                Action::Delete("pkg/over_disk.py"),
                save("pkg/over_base.py", &blocking_base),
            ],
        )
        .reported(CALLS, DIRECT_EXACT)
        .present(TEST_EXACT),
        Step::new(
            "a test module overrides the method without waiting: only the test call turns heuristic",
            vec![Action::Create("tests/over_fakes.py", OVER_QUIET.to_owned())],
        )
        .reported(CALLS, DIRECT_EXACT)
        .present(TEST_HEURISTIC)
        .absent(TEST_EXACT),
        Step::new(
            "a production module does too: the direct call turns heuristic",
            vec![Action::Create("pkg/over_disk.py", OVER_QUIET.to_owned())],
        )
        .reported(CALLS, PRODUCTION_CALLS)
        .present(TEST_HEURISTIC),
        Step::new(
            "the production module's override goes: the direct call is exact again",
            vec![Action::Delete("pkg/over_disk.py")],
        )
        .reported(CALLS, DIRECT_EXACT)
        .present(TEST_HEURISTIC),
        Step::new(
            "the test module's override goes",
            vec![Action::Delete("tests/over_fakes.py")],
        )
        .reported(CALLS, DIRECT_EXACT)
        .present(TEST_EXACT),
        Step::new(
            "the files and the configuration are restored",
            vec![
                Action::Delete("tests/test_over_calls.py"),
                Action::Delete(CALLS),
                Action::Delete("pkg/over_base.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        ),
    ]
}

/// The members of a workspace are source roots: the workspace tables, a member's
/// `pyproject.toml`, and a `hatch.toml` change while the server runs.
fn steps_workspace_members() -> Vec<Step> {
    let uv = format!("{CONFIG}\n[tool.uv.workspace]\nmembers = [\"packages/*\"]\n");
    vec![
        Step::new(
            "two directories that are not yet members",
            vec![
                Action::Write("packages/core/pyproject.toml", MEMBER_PYPROJECT.to_owned()),
                Action::Create(
                    "packages/core/src/acme_core/io.py",
                    MEMBER_HELPER.to_owned(),
                ),
                Action::Write("packages/api/pyproject.toml", MEMBER_PYPROJECT.to_owned()),
                Action::Create("packages/api/acme_api/__init__.py", String::new()),
                Action::Create("packages/api/acme_api/server.py", MEMBER_CALLER.to_owned()),
            ],
        )
        .absent(MEMBER_CALL),
        Step::new(
            "the configuration makes them workspace members",
            vec![Action::Configure(uv.clone())],
        )
        .present(MEMBER_CALL),
        Step::new(
            "a member loses its pyproject.toml",
            vec![Action::Delete("packages/core/pyproject.toml")],
        )
        .absent(MEMBER_CALL),
        Step::new(
            "the member's pyproject.toml is back",
            vec![Action::Write(
                "packages/core/pyproject.toml",
                MEMBER_PYPROJECT.to_owned(),
            )],
        )
        .present(MEMBER_CALL),
        Step::new(
            "an exclude glob drops the member",
            vec![Action::Configure(format!(
                "{uv}exclude = [\"packages/core\"]\n"
            ))],
        )
        .absent(MEMBER_CALL),
        Step::new(
            "a hatch.toml lists the members",
            vec![Action::Write(
                "hatch.toml",
                "[envs.default]\nworkspace.members = [\"packages/core\"]\n".to_owned(),
            )],
        )
        .present(MEMBER_CALL),
        Step::new(
            "the hatch.toml is deleted",
            vec![Action::Delete("hatch.toml")],
        )
        .absent(MEMBER_CALL),
    ]
}

/// Project-wide assumptions: a module patching builtins, and a typing stub importing them.
fn steps_project_assumptions() -> Vec<Step> {
    vec![
        Step::new(
            "the module patching builtins is deleted",
            vec![Action::Delete("pkg/compat.py")],
        )
        .present(&[("pkg/loops.py", "OPT110")]),
        // The size-dependent rewrites are opt-in: without their codes the report goes.
        Step::new(
            "the configuration stops naming the size-dependent rules",
            vec![Action::Configure(CONFIG.replace(
                ", \"OPT103\", \"OPT110\", \"OPT111\", \"OPT120\", \"OPT121\", \"OPT130\"",
                "",
            ))],
        )
        .absent(&[("pkg/loops.py", "OPT110")]),
        Step::new(
            "the configuration names them again",
            vec![Action::Configure(CONFIG.to_owned())],
        )
        .present(&[("pkg/loops.py", "OPT110")]),
        Step::new(
            "a typing stub imports builtins for its annotations",
            vec![Action::Create("pkg/spelled.pyi", SPELLED_STUB.to_owned())],
        )
        .present(&[("pkg/loops.py", "OPT110")]),
        Step::new(
            "a module starts patching builtins",
            vec![Action::Create("pkg/compat.py", COMPAT.to_owned())],
        )
        .absent(&[("pkg/loops.py", "OPT110")]),
    ]
}

/// Declarations other modules resolve names through.
fn steps_declarations() -> Vec<Step> {
    vec![
        Step::new(
            "a module that stores an imported global on self",
            vec![save("pkg/api.py", &format!("# client\n{API}"))],
        ),
        Step::new(
            "a factory's return type changes the attribute type of another module's class",
            vec![save(
                "pkg/engines.py",
                &ENGINES.replace(
                    "def make() -> Engine:\n    return Engine()",
                    "def make() -> Turbo:\n    return Turbo()",
                ),
            )],
        )
        .present(&[("pkg/garage.py", "EFF101")]),
        Step::new(
            "the factory returns the plain engine again",
            vec![save("pkg/engines.py", ENGINES)],
        )
        .absent(&[("pkg/garage.py", "EFF101")]),
        Step::new(
            "a base class's cached property stops reading what a subclass module mutates",
            vec![save("pkg/base.py", BASE_CONSTANT)],
        )
        .absent(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "the cached property reads it again",
            vec![save("pkg/base.py", BASE)],
        )
        .present(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "the base class gets a metaclass of its own, which may give its subclasses descriptors",
            vec![save(
                "pkg/base.py",
                &BASE.replace(
                    "class Base:",
                    "class Meta(type):\n    pass\n\n\nclass Base(metaclass=Meta):",
                ),
            )],
        )
        .absent(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "the base class is created by `type` again",
            vec![save("pkg/base.py", BASE)],
        )
        .present(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "the base class's cached property returns the object the subclass changes in place",
            vec![save(
                "pkg/base.py",
                &BASE.replace("return len(self.items)", "return self.items"),
            )],
        )
        .absent(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "the getter returns a copy of it instead",
            vec![save(
                "pkg/base.py",
                &BASE.replace("return len(self.items)", "return list(self.items)"),
            )],
        )
        .present(&[("pkg/derived.py", "MUT101")]),
        Step::new(
            "a mixin helper of a cached property holding the object starts reading it",
            vec![save("pkg/mixin.py", MIXIN_READING)],
        )
        .present(&[("pkg/sub.py", "MUT101")]),
        Step::new(
            "the helper stops reading it",
            vec![save("pkg/mixin.py", MIXIN)],
        )
        .absent(&[("pkg/sub.py", "MUT101")]),
        Step::new(
            "a mixin helper whose result the cached property discards starts writing what it returns",
            vec![save("pkg/prep_mixin.py", PREP_MIXIN_WRITING)],
        )
        .present(&[("pkg/prep_sub.py", "MUT101")]),
        Step::new(
            "the helper stops writing it",
            vec![save("pkg/prep_mixin.py", PREP_MIXIN)],
        )
        .absent(&[("pkg/prep_sub.py", "MUT101"), ("pkg/prep_mixin.py", "MUT101")]),
        Step::new(
            "the class a cached property constructs with an attribute starts copying it",
            vec![save("pkg/adj_view.py", ADJ_VIEW_COPYING)],
        )
        .present(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "its `__init__` holds the attribute's object again",
            vec![save("pkg/adj_view.py", ADJ_VIEW)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the class becomes a subclass running the `__init__` of a base in a third module",
            vec![save("pkg/adj_view.py", ADJ_VIEW_INHERITING)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the base's `__init__` starts copying the object",
            vec![save("pkg/adj_base.py", ADJ_BASE_COPYING)],
        )
        .present(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the base's `__init__` holds it again",
            vec![save("pkg/adj_base.py", ADJ_BASE)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the base's `__init__` calls a mixin's method that only reads the attribute",
            vec![save("pkg/adj_base.py", ADJ_BASE_CHECKING)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the mixin's method starts rebinding the attribute to a copy",
            vec![save("pkg/adj_helper.py", ADJ_HELPER_REBINDING)],
        )
        .present(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the mixin's method only reads it again",
            vec![save("pkg/adj_helper.py", ADJ_HELPER)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "the base's `__init__` stops calling it",
            vec![save("pkg/adj_base.py", ADJ_BASE)],
        )
        .absent(&[("pkg/adj_graph.py", "MUT101")]),
        Step::new(
            "a subclass module starts overriding the method an async def calls",
            vec![save(
                "pkg/square.py",
                &SQUARE.replace("def side", "def area"),
            )],
        )
        .present(&[("pkg/draw.py", "EFF101 [heuristic]")]),
        Step::new(
            "the override is removed",
            vec![save("pkg/square.py", SQUARE)],
        )
        .absent(&[("pkg/draw.py", "EFF101 [heuristic]")]),
    ]
}

/// Declarations reached through a re-export.
fn steps_re_exports() -> Vec<Step> {
    vec![
        Step::new(
            "a re-exported class's method becomes a property getter that blocks",
            vec![save(
                "pkg/ui/impl.py",
                &UI_IMPL.replace("    def data", "    @property\n    def data"),
            )],
        )
        .present(&[("pkg/consumer.py", "EFF101")]),
        Step::new(
            "the getter `__hash__` reads becomes a property reading a mutated attribute",
            vec![save(
                "pkg/ui/impl.py",
                &UI_IMPL
                    .replace("    def data", "    @property\n    def data")
                    .replace("    def label", "    @property\n    def label"),
            )],
        )
        .present(&[("pkg/consumer.py", "MUT107")]),
        Step::new(
            "the re-exported class gains a base class whose method blocks",
            vec![save(
                "pkg/ui/impl.py",
                &UI_IMPL.replace("class Widget:", "class Widget(Refreshing):"),
            )],
        )
        .present(&[("pkg/consumer.py", "EFF101")])
        .absent(&[("pkg/consumer.py", "MUT107")]),
        Step::new(
            "the re-exported classes are plain again",
            vec![save("pkg/ui/impl.py", UI_IMPL)],
        )
        .absent(&[("pkg/consumer.py", "EFF101"), ("pkg/consumer.py", "MUT107")]),
    ]
}

const PARSER_MODULE: &str = "import time\n\n\ndef parse(x):\n    time.sleep(1)\n    return x\n";
const PARSER_USER: &str =
    "from pkg.parser import parse\n\n\nasync def handle(x):\n    return parse(x)\n";

/// `from pkg.parser import parse` takes the submodule `pkg.parser.parse` until the package's
/// `__init__.py` binds `parse` through it, and the function from then on.
fn steps_package_names() -> Vec<Step> {
    vec![
        Step::new(
            "a package has a module named like the module's function",
            vec![
                Action::Create("pkg/parser/__init__.py", String::new()),
                Action::Create("pkg/parser/parse.py", PARSER_MODULE.to_owned()),
                Action::Create("pkg/parser_user.py", PARSER_USER.to_owned()),
            ],
        )
        .absent(&[("pkg/parser_user.py", "EFF101")]),
        Step::new(
            "the package re-exports the function over the module",
            vec![save("pkg/parser/__init__.py", "from .parse import parse\n")],
        )
        .present(&[("pkg/parser_user.py", "EFF101")]),
        Step::new(
            "the package binds the name to the module's function",
            vec![save(
                "pkg/parser/__init__.py",
                "from . import parse\n\nparse = parse.parse\n",
            )],
        )
        .present(&[("pkg/parser_user.py", "EFF101")]),
        Step::new(
            "the package binds the name to the module",
            vec![save("pkg/parser/__init__.py", "from . import parse\n")],
        )
        .absent(&[("pkg/parser_user.py", "EFF101")]),
    ]
}

/// `import-boundaries`: an import added to the importer, a module created that turns a `from`
/// import of a name into an import of the submodule, with `reach`, an import added to, moved
/// in, and removed from a module the importer imports, a relative import rewritten with the
/// package's full name and back, and for `<private>` a private submodule created and deleted
/// under a `from` import of its name.
fn steps_import_boundaries() -> Vec<Step> {
    vec![
        Step::new(
            "a module imports nothing forbidden",
            vec![
                Action::Create("pkg/imp_db.py", String::new()),
                Action::Create("pkg/imp_pkg/__init__.py", String::new()),
                Action::Create(
                    "pkg/imp_user.py",
                    "import json\nfrom pkg.imp_pkg import sub\n".to_owned(),
                ),
            ],
        )
        .absent(&[("pkg/imp_user.py", "IMP201")]),
        Step::new(
            "the package gets the submodule the from-import names",
            vec![Action::Create("pkg/imp_pkg/sub.py", String::new())],
        )
        .present(&[("pkg/imp_user.py", "IMP201")]),
        Step::new(
            "the submodule is gone again",
            vec![Action::Delete("pkg/imp_pkg/sub.py")],
        )
        .absent(&[("pkg/imp_user.py", "IMP201")]),
        Step::new(
            "the module imports a forbidden module",
            vec![save("pkg/imp_user.py", "import json\nimport pkg.imp_db\n")],
        )
        .present(&[("pkg/imp_user.py", "IMP201")]),
        Step::new(
            "a start-up module imports a light one",
            vec![
                Action::Create("pkg/imp_heavy.py", String::new()),
                Action::Create("pkg/imp_mid.py", String::new()),
                Action::Create("pkg/imp_cli.py", "import pkg.imp_mid\n".to_owned()),
            ],
        )
        .absent(&[("pkg/imp_cli.py", "IMP201")]),
        Step::new(
            "the light module imports the heavy one",
            vec![save("pkg/imp_mid.py", "import pkg.imp_heavy\n")],
        )
        .present(&[("pkg/imp_cli.py", "IMP201")]),
        Step::new(
            "the import moves down a line",
            vec![save("pkg/imp_mid.py", "\nimport pkg.imp_heavy\n")],
        )
        .present(&[("pkg/imp_cli.py", "IMP201")]),
        Step::new(
            "the light module imports it only when a function runs",
            vec![save(
                "pkg/imp_mid.py",
                "def load():\n    import pkg.imp_heavy\n",
            )],
        )
        .absent(&[("pkg/imp_cli.py", "IMP201")]),
        Step::new(
            "a copied package's module imports another relatively",
            vec![
                Action::Create("pkg/imp_rt/__init__.py", String::new()),
                Action::Create("pkg/imp_rt/b.py", String::new()),
                Action::Create("pkg/imp_rt/a.py", "from . import b\n".to_owned()),
            ],
        )
        .absent(&[("pkg/imp_rt/a.py", "IMP201")]),
        Step::new(
            "the import names the package by its full name",
            vec![save("pkg/imp_rt/a.py", "from pkg.imp_rt import b\n")],
        )
        .present(&[("pkg/imp_rt/a.py", "IMP201")]),
        Step::new(
            "the import is relative again",
            vec![save("pkg/imp_rt/a.py", "from . import b\n")],
        )
        .absent(&[("pkg/imp_rt/a.py", "IMP201")]),
        Step::new(
            "a module imports a public name of a module that forbids its private names",
            vec![
                Action::Create(
                    "pkg/imp_privmod.py",
                    "def _hidden():\n    pass\n\n\ndef shown():\n    pass\n".to_owned(),
                ),
                Action::Create(
                    "pkg/imp_priv.py",
                    "from pkg.imp_privmod import shown\n".to_owned(),
                ),
            ],
        )
        .absent(&[("pkg/imp_priv.py", "IMP201")]),
        Step::new(
            "the import takes a private name",
            vec![save(
                "pkg/imp_priv.py",
                "from pkg.imp_privmod import _hidden\n",
            )],
        )
        .present(&[("pkg/imp_priv.py", "IMP201")]),
        Step::new(
            "a method of an object of unknown class may import a module by name",
            vec![save(
                "pkg/imp_priv.py",
                "def load(loader):\n    return loader.import_module(\"pkg.imp_privmod\")\n",
            )],
        )
        .present(&[("pkg/imp_priv.py", "IMP202")])
        .absent(&[("pkg/imp_priv.py", "IMP201")]),
        Step::new(
            "a relative import climbs past the top-level package",
            vec![save("pkg/imp_priv.py", "from .. import outside\n")],
        )
        .present(&[("pkg/imp_priv.py", "IMP202")]),
        Step::new(
            "the import stays inside the package",
            vec![save("pkg/imp_priv.py", "from . import imp_privmod\n")],
        )
        .absent(&[("pkg/imp_priv.py", "IMP202")]),
        Step::new(
            "a module takes a private name its package binds",
            vec![
                Action::Create("pkg/imp_pv/__init__.py", "_impl = 1\n".to_owned()),
                Action::Create(
                    "pkg/imp_pv_user.py",
                    "from pkg.imp_pv import _impl\n".to_owned(),
                ),
            ],
        )
        .absent(&[("pkg/imp_pv_user.py", "IMP201")]),
        Step::new(
            "the package gets the private submodule instead",
            vec![
                save("pkg/imp_pv/__init__.py", ""),
                Action::Create("pkg/imp_pv/_impl.py", String::new()),
            ],
        )
        .present(&[("pkg/imp_pv_user.py", "IMP201")]),
        Step::new(
            "the private submodule is gone again",
            vec![Action::Delete("pkg/imp_pv/_impl.py")],
        )
        .absent(&[("pkg/imp_pv_user.py", "IMP201")]),
    ]
}

/// `module-reads = "report"`: a function reads `pkg.mr_pkg.private` through its package, which
/// is a read of a module only while another file defines that submodule.
fn steps_module_reads() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.import-boundaries]]\nname = \"reads\"\nimporters = [\"pkg.mr_user\"]\nforbidden-imports = [\"pkg.mr_pkg.private\"]\nmodule-reads = \"report\"\n"
    );
    let using = "import pkg.mr_pkg\n\n\ndef f():\n    return pkg.mr_pkg.private\n";
    vec![
        Step::new(
            "a function reads a name of a package that has no such submodule",
            vec![
                Action::Configure(config),
                Action::Create("pkg/mr_pkg/__init__.py", String::new()),
                Action::Create("pkg/mr_user.py", using.to_owned()),
            ],
        )
        .absent(&[("pkg/mr_user.py", "IMP201")]),
        Step::new(
            "the package gets the submodule",
            vec![Action::Create("pkg/mr_pkg/private.py", String::new())],
        )
        .reported("pkg/mr_user.py", &[(5, "IMP201")]),
        Step::new(
            "the submodule is gone again",
            vec![Action::Delete("pkg/mr_pkg/private.py")],
        )
        .absent(&[("pkg/mr_user.py", "IMP201")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/mr_user.py"),
                Action::Delete("pkg/mr_pkg/__init__.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/mr_user.py", "IMP201")]),
    ]
}

/// `entry-packages`: a module imports a submodule of an entry package that no file defines yet,
/// which is no import. The report appears when another file defines the submodule, with the
/// importer untouched, and goes when it is deleted.
fn steps_entry_packages() -> Vec<Step> {
    let config = format!(
        "{CONFIG}\n[[tool.heki.import-boundaries]]\nname = \"entry\"\nimporters = [\"pkg.ep_user\"]\nentry-packages = [\"pkg.ep_pkg\"]\n"
    );
    vec![
        Step::new(
            "a module imports a submodule the entry package does not have",
            vec![
                Action::Configure(config),
                Action::Create("pkg/ep_pkg/__init__.py", String::new()),
                Action::Create("pkg/ep_user.py", "import pkg.ep_pkg.new\n".to_owned()),
            ],
        )
        .absent(&[("pkg/ep_user.py", "IMP201")]),
        Step::new(
            "the entry package gets the submodule",
            vec![Action::Create("pkg/ep_pkg/new.py", String::new())],
        )
        .reported("pkg/ep_user.py", &[(1, "IMP201")]),
        Step::new(
            "the submodule is gone again",
            vec![Action::Delete("pkg/ep_pkg/new.py")],
        )
        .absent(&[("pkg/ep_user.py", "IMP201")]),
        Step::new(
            "the files and the contracts are restored",
            vec![
                Action::Delete("pkg/ep_user.py"),
                Action::Delete("pkg/ep_pkg/__init__.py"),
                Action::Configure(CONFIG.to_owned()),
            ],
        )
        .absent(&[("pkg/ep_user.py", "IMP201")]),
    ]
}

const STAR_IMPL: &str = "import time\n\n__all__ = [\"fetch\"]\n\n\ndef fetch(url):\n    time.sleep(1)\n    return url\n";
const STAR_USER: &str =
    "from pkg.star import fetch\n\n\nasync def handle(url):\n    return fetch(url)\n";

/// `from pkg.star import fetch` where `pkg/star/__init__.py` re-exports with a star import: the
/// function while the module the import names, or one it star-imports in turn, exports it.
fn steps_star_imports() -> Vec<Step> {
    let unlisted = STAR_IMPL.replace("__all__ = [\"fetch\"]\n", "");
    vec![
        Step::new(
            "a package re-exports a module's `__all__` with a star import",
            vec![
                Action::Create("pkg/star/__init__.py", "from ._impl import *\n".to_owned()),
                Action::Create("pkg/star/_impl.py", STAR_IMPL.to_owned()),
                Action::Create("pkg/star_user.py", STAR_USER.to_owned()),
            ],
        )
        .present(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "the module's `__all__` no longer lists the function",
            vec![save(
                "pkg/star/_impl.py",
                &STAR_IMPL.replace("[\"fetch\"]", "[]"),
            )],
        )
        .absent(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "without `__all__`, the module's public names are re-exported",
            vec![save("pkg/star/_impl.py", &unlisted)],
        )
        .present(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "the package star-imports another module, which star-imports the first",
            vec![
                Action::Create("pkg/star/_api.py", "from ._impl import *\n".to_owned()),
                save("pkg/star/__init__.py", "from ._api import *\n"),
            ],
        )
        .present(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "the first module makes the function private",
            vec![save(
                "pkg/star/_impl.py",
                &unlisted.replace("def fetch", "def _fetch"),
            )],
        )
        .absent(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "the module the package star-imports defines the function itself",
            vec![save(
                "pkg/star/_api.py",
                "import time\n\nfrom ._impl import *\n\n\ndef fetch(url):\n    time.sleep(1)\n    return url\n",
            )],
        )
        .present(&[("pkg/star_user.py", "EFF101")]),
        Step::new(
            "the package no longer star-imports",
            vec![save("pkg/star/__init__.py", "")],
        )
        .absent(&[("pkg/star_user.py", "EFF101")]),
    ]
}

// ---------------------------------------------------------------------------------- the oracle

/// One diagnostic in LSP coordinates: `(file, (line, UTF-16 column) start, end)`.
type Range = (String, (u64, u64), (u64, u64));

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Diag {
    range: Range,
    code: String,
    severity: u64,
    certainty: String,
    message: String,
    related: Vec<(Range, String)>,
}

impl Diag {
    /// The code with its tier, as a step names it ([`common::with_tier`]).
    fn tiered_code(&self) -> &str {
        match (self.code.as_str(), self.certainty.as_str()) {
            ("EFF105", "heuristic") => "EFF105 [heuristic]",
            _ => common::with_tier(&self.code, &self.certainty),
        }
    }
}

/// Byte offset -> LSP position (0-based line, UTF-16 column) in `text`.
fn position(text: &str, offset: u64) -> (u64, u64) {
    let before = &text[..usize::try_from(offset).unwrap()];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (
        before.matches('\n').count() as u64,
        before[line_start..].encode_utf16().count() as u64,
    )
}

fn cli_range(p: &Project, file: &str, span: &Value) -> Range {
    let text = p.read(file);
    (
        file.to_owned(),
        position(&text, span["start"].as_u64().unwrap()),
        position(&text, span["end"].as_u64().unwrap()),
    )
}

/// A place given by its 1-based line and byte column -> the empty LSP range there.
fn cli_point(p: &Project, file: &str, line: u64, column: u64) -> Range {
    let text = std::fs::read_to_string(p.dir.join(file)).unwrap_or_default();
    let shown = text.lines().nth(usize::try_from(line - 1).unwrap());
    let before = |l: &str| {
        l.get(..usize::try_from(column - 1).unwrap())
            .map(str::to_owned)
    };
    let character = shown
        .and_then(before)
        .map_or(column - 1, |b| b.encode_utf16().count() as u64);
    let at = (line - 1, character);
    (file.to_owned(), at, at)
}

/// `heki check --output-format json` of the project, by file.
fn cli(p: &Project) -> BTreeMap<String, Vec<Diag>> {
    cli_of(p, p.check(&["--output-format", "json"])).0
}

/// [`cli`] from a run with the cache folder `cache` that the session's earlier runs left: the
/// cached run analyzes again what the step changed, and prints what a run with no cache prints
/// (the oracle of the cache).
fn cli_incrementally(p: &Project, cache: &Path) -> (BTreeMap<String, Vec<Diag>>, Option<String>) {
    let args = [
        "check",
        "--heuristic",
        "--fail-on",
        "warning",
        "--output-format",
        "json",
    ];
    let (out, _way) = p.heki_incrementally(cache, &args);
    cli_of(p, out)
}

/// What the CLI reports by file, from the output of `heki check --output-format json`, and the
/// message of the error it fails with.
fn cli_of(
    p: &Project,
    (code, out, err): (i32, String, String),
) -> (BTreeMap<String, Vec<Diag>>, Option<String>) {
    assert!(matches!(code, 0..=2), "exit {code}: {err}");
    let out: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}:\n{out}\n{err}"));
    // An invalid configuration: nothing is checked (exit 2, the error object, no report).
    let error = (code == 2)
        .then(|| out["error"]["message"].as_str())
        .flatten();
    let error = error.map(str::to_owned);
    let diags: Vec<Value> = if error.is_some() {
        Vec::new()
    } else {
        serde_json::from_value(out).unwrap()
    };
    let mut by_file: BTreeMap<String, Vec<Diag>> = BTreeMap::new();
    for d in diags {
        let file = d["path"].as_str().unwrap().to_owned();
        let range = cli_range(p, &file, &d["span"]);
        let help = d["help"]
            .as_str()
            .map(|h| (range.clone(), format!("help: {h}")));
        let related = d["related"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    cli_range(p, r["path"].as_str().unwrap(), &r["span"]),
                    r["message"].as_str().unwrap().to_owned(),
                )
            })
            .chain(
                d["contract_locations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| {
                        let at = |key: &str| c[key].as_u64().unwrap();
                        let file = c["path"].as_str().unwrap();
                        (
                            cli_point(p, file, at("line"), at("column")),
                            c["message"].as_str().unwrap().to_owned(),
                        )
                    }),
            )
            .chain(help)
            .collect();
        by_file.entry(file.clone()).or_default().push(Diag {
            range,
            code: d["rule_code"].as_str().unwrap().to_owned(),
            severity: match d["severity"].as_str().unwrap() {
                "error" => 1,
                "warning" => 2,
                other => panic!("severity {other}"),
            },
            certainty: d["certainty"].as_str().unwrap().to_owned(),
            // The server labels a heuristic rule's message as the text formats do.
            message: match d["certainty"].as_str().unwrap() {
                "heuristic" => format!("{} [heuristic]", d["message"].as_str().unwrap()),
                "exact" => d["message"].as_str().unwrap().to_owned(),
                other => panic!("certainty {other}"),
            },
            related,
        });
    }
    (by_file, error)
}

fn lsp_range(root: &str, location_uri: &Value, range: &Value) -> Range {
    let u = location_uri.as_str().unwrap();
    let file = u
        .strip_prefix(root)
        .unwrap_or_else(|| panic!("{u} is outside {root}"));
    let at = |p: &Value| {
        (
            p["line"].as_u64().unwrap(),
            p["character"].as_u64().unwrap(),
        )
    };
    (file.to_owned(), at(&range["start"]), at(&range["end"]))
}

/// The latest diagnostics the server published for the files under `root`, by file.
fn published(lsp: &Lsp, root: &str) -> BTreeMap<String, Vec<Diag>> {
    let mut by_file = BTreeMap::new();
    for (u, diags) in lsp.latest.iter().filter(|(u, _)| u.starts_with(root)) {
        let list: Vec<Diag> = diags
            .iter()
            .map(|d| Diag {
                range: lsp_range(root, &json!(u), &d["range"]),
                code: d["code"].as_str().unwrap().to_owned(),
                severity: d["severity"].as_u64().unwrap(),
                certainty: d["data"]["certainty"].as_str().unwrap().to_owned(),
                message: d["message"].as_str().unwrap().to_owned(),
                related: d["relatedInformation"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        (
                            lsp_range(root, &r["location"]["uri"], &r["location"]["range"]),
                            r["message"].as_str().unwrap().to_owned(),
                        )
                    })
                    .collect(),
            })
            .collect();
        let file = u.strip_prefix(root).unwrap().to_owned();
        by_file.insert(file, list);
    }
    by_file
}

/// Per-file differences between the server and the CLI (empty: they agree).
fn differences(
    server: &BTreeMap<String, Vec<Diag>>,
    reference: &BTreeMap<String, Vec<Diag>>,
) -> Vec<String> {
    let files: BTreeSet<&String> = server.keys().chain(reference.keys()).collect();
    let mut out = Vec::new();
    for file in files {
        let mut got = server.get(file).cloned().unwrap_or_default();
        let mut want = reference.get(file).cloned().unwrap_or_default();
        got.sort();
        want.sort();
        if got != want {
            out.push(format!(
                "{file}:\n  server: {got:#?}\n  heki check: {want:#?}"
            ));
        }
    }
    out
}

struct Session {
    p: Project,
    lsp: Lsp,
    /// `file://<root>/`.
    root: String,
    versions: BTreeMap<&'static str, i32>,
    /// The Git working tree holding the project directory, when it is not the project itself.
    _working_tree: Option<Project>,
    /// The cache folder of the session's `heki check` runs: each step's run analyzes again
    /// what the step changed since the one before.
    cache: PathBuf,
    /// The error the CLI failed with after the step before.
    failed: Option<String>,
}

impl Session {
    fn start(name: &str) -> Self {
        Self::start_with(name, CONFIG, initial_files(), false)
    }

    /// The second session's project, with its effect snapshot (`MUT103`).
    fn start_layout(name: &str) -> Self {
        Self::start_with(name, EDGE_CONFIG, edge_files(), true)
    }

    /// A session over `files` with the configuration `config`; `snapshot`: the effect summaries
    /// are saved (`heki snapshot --write`) before the server starts, for `MUT103`.
    fn start_with(
        name: &str,
        config: &str,
        files: Vec<(&'static str, String)>,
        snapshot: bool,
    ) -> Self {
        let p = Project::new(name);
        p.write("pyproject.toml", config);
        Self::start_in(p, None, files, snapshot, &[])
    }

    /// [`Self::start_with`] without the effect snapshot, with the server's work on `threads`
    /// threads.
    fn start_threads(
        name: &str,
        config: &str,
        files: Vec<(&'static str, String)>,
        threads: &str,
    ) -> Self {
        let p = Project::new(name);
        p.write("pyproject.toml", config);
        Self::start_in(p, None, files, false, &[("RAYON_NUM_THREADS", threads)])
    }

    /// A session over `files` in `proj/` of a Git working tree `repo/` without any configuration
    /// file: the server, like `heki check` run there, takes the workspace folder as the project
    /// root. `around` is written first, relative to the directory that holds `repo/`.
    fn start_below_working_tree(
        name: &str,
        around: &[(&str, &str)],
        files: Vec<(&'static str, String)>,
    ) -> Self {
        let outside = Project::new(name);
        std::fs::remove_file(outside.dir.join("pyproject.toml")).unwrap();
        for (rel, text) in around {
            outside.write(rel, text);
        }
        common::init_repository(&outside.dir.join("repo"));
        let p = Project {
            dir: outside.dir.join("repo/proj"),
        };
        std::fs::create_dir_all(&p.dir).unwrap();
        Self::start_in(p, Some(outside), files, false, &[])
    }

    /// A session over `files` in a project without any configuration file and outside any Git
    /// working tree, with the working tree `repository` below it; `around` is written first.
    fn start_outside_working_tree(
        name: &str,
        repository: &str,
        around: &[(&str, &str)],
        files: Vec<(&'static str, String)>,
    ) -> Self {
        let p = Project::new(name);
        std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
        for (rel, text) in around {
            p.write(rel, text);
        }
        common::init_repository(&p.dir.join(repository));
        Self::start_in(p, None, files, false, &[])
    }

    fn start_in(
        p: Project,
        working_tree: Option<Project>,
        files: Vec<(&'static str, String)>,
        snapshot: bool,
        env: &[(&str, &str)],
    ) -> Self {
        for (rel, text) in &files {
            p.write(rel, text);
        }
        if snapshot {
            assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
        }
        let root = format!("{}/", uri(&p.dir));
        let p_dir = p.dir.clone();
        let mut lsp = Lsp::start_with_env(&p.dir, &["server", "--stdio"], env);
        lsp.request(
            "initialize",
            json!({
                "processId": null,
                "rootUri": uri(&p.dir),
                "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}}
            }),
        );
        lsp.notify("initialized", json!({}));
        let mut s = Self {
            p,
            lsp,
            root,
            versions: BTreeMap::new(),
            _working_tree: working_tree,
            cache: p_dir.join(".heki_cache"),
            failed: None,
        };
        for (rel, text) in files {
            s.open(rel, &text);
        }
        s
    }

    fn uri(&self, rel: &str) -> String {
        format!("{}{rel}", self.root)
    }

    fn open(&mut self, rel: &'static str, text: &str) {
        let u = self.uri(rel);
        self.lsp.open(&u, text);
        self.versions.insert(rel, 1);
    }

    fn change(&mut self, rel: &'static str, text: &str) {
        let version = self.versions.get_mut(rel).expect("an open document");
        *version += 1;
        let v = *version;
        let u = self.uri(rel);
        self.lsp.change(&u, v, text);
    }

    fn watched(&mut self, rel: &str, kind: u8) {
        let u = self.uri(rel);
        self.lsp.notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": [{"uri": u, "type": kind}]}),
        );
    }

    fn apply(&mut self, action: &Action) {
        match action {
            Action::Save(rel, text) => {
                self.change(rel, text);
                self.p.write(rel, text);
                let u = self.uri(rel);
                self.lsp.notify(
                    "textDocument/didSave",
                    json!({"textDocument": {"uri": u}, "text": text}),
                );
            }
            Action::Change(rel, text) => self.change(rel, text),
            Action::Create(rel, text) => {
                self.p.write(rel, text);
                self.watched(rel, 1);
                self.open(rel, text);
            }
            Action::Delete(rel) => {
                let u = self.uri(rel);
                self.lsp
                    .notify("textDocument/didClose", json!({"textDocument": {"uri": u}}));
                self.versions.remove(rel);
                std::fs::remove_file(self.p.dir.join(rel)).unwrap();
                self.watched(rel, 3);
            }
            Action::Configure(text) => {
                self.p.write("pyproject.toml", text);
                self.watched("pyproject.toml", 2);
            }
            Action::Close(rel) => {
                let u = self.uri(rel);
                self.lsp
                    .notify("textDocument/didClose", json!({"textDocument": {"uri": u}}));
                self.versions.remove(rel);
            }
            Action::Write(rel, text) => {
                let created = !self.p.dir.join(rel).exists();
                self.p.write(rel, text);
                self.watched(rel, if created { 1 } else { 2 });
            }
        }
    }

    /// Run one step and compare the server with the CLI; returns the disagreements.
    fn run(&mut self, step: &Step) -> Vec<String> {
        let before = self.lsp.settle();
        let first = self.lsp.publications.len();
        for action in &step.actions {
            self.apply(action);
        }
        let after = self.lsp.settle();
        let (reference, error) = cli_incrementally(&self.p, &self.cache);
        if let Some(part) = step.fails {
            assert!(
                error.as_deref().is_some_and(|e| e.contains(part)),
                "step `{}`: the CLI does not fail with `{part}`: {error:?}",
                step.name
            );
        }
        // The server logs an error the CLI starts failing with, as the CLI prints it.
        if let Some(message) = error
            .as_deref()
            .filter(|e| self.failed.as_deref() != Some(*e))
        {
            self.lsp.log(message);
        }
        self.failed = error;
        for (file, code) in step.present {
            assert!(
                reference
                    .get(*file)
                    .is_some_and(|d| d.iter().any(|x| x.tiered_code() == *code)),
                "step `{}`: the CLI does not report {code} in {file}: {reference:#?}",
                step.name
            );
        }
        for (file, code) in step.absent {
            assert!(
                !reference
                    .get(*file)
                    .is_some_and(|d| d.iter().any(|x| x.tiered_code() == *code)),
                "step `{}`: the CLI reports {code} in {file}: {reference:#?}",
                step.name
            );
        }
        if let Some((file, expected)) = step.reported {
            let mut found: Vec<(u64, &str)> = (reference.get(file).into_iter().flatten())
                .map(|d| (d.range.1.0 + 1, d.tiered_code()))
                .collect();
            found.sort_unstable();
            let mut expected = expected.to_vec();
            expected.sort_unstable();
            assert_eq!(
                found, expected,
                "step `{}`: the CLI's diagnostics in {file}",
                step.name
            );
        }
        if let Some((file, expected)) = step.leaves_open {
            let (code, json, err) = self.p.heki(&["dump-open-premises", "."]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let dump: Value = serde_json::from_str(&json).unwrap();
            let reports = dump["reports"].as_array().unwrap().iter();
            let mut open: Vec<String> = (reports.filter(|r| r["path"] == file))
                .flat_map(|r| r["open_premises"].as_array().unwrap())
                .map(|o| {
                    let text = |key: &str| o[key].as_str().unwrap().to_owned();
                    format!("{}: {}", text("premise"), text("cause"))
                })
                .collect();
            open.sort();
            open.dedup();
            assert_eq!(
                open, expected,
                "step `{}`: the premises left open in {file}",
                step.name
            );
        }
        let mut out: Vec<String> = differences(&published(&self.lsp, &self.root), &reference)
            .into_iter()
            .map(|d| format!("step `{}`: {d}", step.name))
            .collect();
        if let Some((function, param, expected)) = step.reads {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let kinds: Vec<&str> = (report["only_reads"]["reads"][param].as_array())
                .map_or(Vec::new(), |k| {
                    k.iter().map(|k| k.as_str().unwrap()).collect()
                });
            if kinds != expected {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` reads {param} as {kinds:?}, not {expected:?}",
                    step.name
                ));
            }
        }
        if let Some((function, expected)) = step.slots {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let found: Vec<String> = (report["slots"].as_array().into_iter().flatten())
                .map(|s| {
                    let classes = (s["classes"].as_array().into_iter().flatten())
                        .map(|c| c["class"].as_str().unwrap().to_owned())
                        .collect::<Vec<_>>();
                    let (attr, part) = (s["attr"].as_str().unwrap(), s["part"].as_str().unwrap());
                    format!("{attr} {part}: {}", classes.join(", "))
                })
                .collect();
            if found != expected {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` lists the slots {found:?}, not {expected:?}",
                    step.name
                ));
            }
        }
        if let Some((function, expected)) = step.registered {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let text = |v: &Value| v.as_str().unwrap().to_owned();
            let mut found: Vec<(String, Vec<String>)> = (report["registered"].as_array().unwrap())
                .iter()
                .map(|c| {
                    // One entry per change record: a context that changes nothing has none.
                    let changes = c["changes"].as_array().unwrap().iter();
                    let records = changes.map(|ch| {
                        let slots: Vec<String> =
                            ch["slots"].as_array().unwrap().iter().map(text).collect();
                        slots.join(", ")
                    });
                    (text(&c["type"]), records.collect())
                })
                .collect();
            found.sort();
            let want: Vec<(String, Vec<String>)> = (expected.iter())
                .map(|(t, slots)| {
                    (
                        (*t).to_owned(),
                        slots.iter().map(|s| (*s).to_owned()).collect(),
                    )
                })
                .collect();
            if found != want {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` gives the contexts {found:?}, not {want:?}",
                    step.name
                ));
            }
        }
        if let Some((function, expected)) = step.only_reads {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let params: Vec<&str> = report["only_reads"]["params"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap())
                .collect();
            if params != expected {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` only reads {params:?}, not {expected:?}",
                    step.name
                ));
            }
        }
        if let Some((function, expected)) = step.raises {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let classes: Vec<&str> = report["raises"]["classes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["class"].as_str().unwrap())
                .collect();
            if classes != expected {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` raises {classes:?}, not {expected:?}",
                    step.name
                ));
            }
        }
        if let Some((function, expected)) = step.around {
            let (code, json, err) = self
                .p
                .heki(&["inspect", function, "--output-format", "json"]);
            assert_eq!(code, 0, "step `{}`: {err}", step.name);
            let report: Value = serde_json::from_str(&json).unwrap();
            let mut sides: Vec<String> = Vec::new();
            for c in report["raises"]["classes"].as_array().unwrap() {
                for side in ["before", "after"] {
                    let names: Vec<&str> = (c[side]["params"].as_array().unwrap().iter())
                        .map(|p| p.as_str().unwrap())
                        .collect();
                    if !names.is_empty() {
                        sides.push(format!("{} {side}: {}", c["class"], names.join(", ")));
                    }
                }
            }
            if sides != expected {
                out.push(format!(
                    "step `{}`: `heki inspect {function}` has around its raises {sides:?}, not {expected:?}",
                    step.name
                ));
            }
        }
        let published_now: BTreeSet<&String> = self.lsp.publications[first..].iter().collect();
        for file in step.checks_again {
            if !published_now.contains(&self.uri(file)) {
                out.push(format!(
                    "step `{}`: {file} was not checked again: published {published_now:?}",
                    step.name
                ));
            }
        }
        if step.propagates && after["dependent_reanalyses"] == before["dependent_reanalyses"] {
            out.push(format!(
                "step `{}`: no caller's file was re-analyzed: stats before {before}, after {after}",
                step.name
            ));
        }
        if step.relocates && after["shared_judgments"] != before["shared_judgments"] {
            out.push(format!(
                "step `{}`: the rules over the whole index were judged again: stats before {before}, after {after}",
                step.name
            ));
        }
        if step.cutoff || step.contained {
            let edited: BTreeSet<String> = step
                .actions
                .iter()
                .map(|a| match a {
                    Action::Save(rel, _)
                    | Action::Change(rel, _)
                    | Action::Create(rel, _)
                    | Action::Delete(rel)
                    | Action::Close(rel)
                    | Action::Write(rel, _) => self.uri(rel),
                    Action::Configure(_) => self.uri("pyproject.toml"),
                })
                .collect();
            let others: BTreeSet<&String> = self.lsp.publications[first..]
                .iter()
                .filter(|u| !edited.contains(*u))
                .collect();
            let failed = if step.cutoff {
                "no Early Cutoff"
            } else {
                "other files analyzed again"
            };
            if after["dependent_reanalyses"] != before["dependent_reanalyses"]
                || (step.cutoff && after["last_summary_changed"] != false)
                || !others.is_empty()
            {
                out.push(format!(
                    "step `{}`: {failed}: stats before {before}, after {after}; re-published {others:?}",
                    step.name
                ));
            }
        }
        out
    }
}

/// The steps of `all` before index `at`, or from it on: a test of its own for each part of a long
/// group of steps, which are independent where the group has put its files back to their initial
/// text.
fn steps_before(mut all: Vec<Step>, at: usize) -> Vec<Step> {
    all.truncate(at);
    all
}

fn steps_from(mut all: Vec<Step>, at: usize) -> Vec<Step> {
    all.split_off(at)
}

/// Runs `steps` in `s`, then fails with the disagreements of every step.
fn run_steps(mut s: Session, steps: &[Step]) {
    let mut failures = Vec::new();
    for step in steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

/// A module of tests, one per group of steps: each test runs its group in a session of its
/// own, which `start` opens over the initial files. The groups are independent, so the tests
/// run in parallel and a failure names its group.
macro_rules! sessions {
    ($module:ident, $start:path, { $($test:ident: $steps:ident,)* }) => {
        mod $module {
            use super::*;
            $(
                #[test]
                fn $test() {
                    let name = concat!("lsp_oracle_", stringify!($module), "_", stringify!($test));
                    run_steps($start(name), &$steps());
                }
            )*
        }
    };
}

/// The steps of `held_functions` from the one that constructs a dataclass and a built class, and
/// of `mut110` from the one that re-exports a function: the files of the steps before are back
/// to their initial text there.
const HELD_FUNCTIONS_SPLIT: usize = 37;
const MUT110_SPLIT: usize = 20;

fn steps_held_functions_stores() -> Vec<Step> {
    steps_before(steps_held_functions(), HELD_FUNCTIONS_SPLIT)
}

fn steps_held_functions_transforms() -> Vec<Step> {
    steps_from(steps_held_functions(), HELD_FUNCTIONS_SPLIT)
}

fn steps_mut110_chains() -> Vec<Step> {
    steps_before(steps_mut110(), MUT110_SPLIT)
}

fn steps_mut110_reexports() -> Vec<Step> {
    steps_from(steps_mut110(), MUT110_SPLIT)
}

const FAMILY_SEAL: &str = "class Seal:\n    def break_open(self) -> None:\n        pass\n";
const FAMILY_OPEN: &str = "def open_it(s):\n    s.break_open()\n";
const FAMILY_OPEN_TYPED: &str =
    "from pkg.family_seal import Seal\n\n\ndef open_it(s: Seal):\n    s.break_open()\n";

/// A Ratchet baseline entry of a call on an object of unknown class (`MUT207`) holds the call
/// once heki resolves it (`MUT204`) in the editor as in `heki check`; a second call on top of
/// it, or the call in another function, is a regression.
fn steps_baseline_code_families() -> Vec<Step> {
    let configured = CONFIG.replace(
        "[tool.heki.lint]",
        "[tool.heki]\nbaseline = \"heki-baseline.toml\"\n\n[tool.heki.lint]",
    );
    let baseline = "version = 5\nentries = [\n  { rule_code = \"MUT207\", path = \"pkg/family_open.py\", qualname = \"open_it\", target = \"break_open\", heuristic = 1 },\n]\n";
    vec![
        Step::new(
            "a baseline records a call on an object of unknown class",
            vec![
                Action::Write("heki-baseline.toml", baseline.to_owned()),
                Action::Configure(configured),
                Action::Create("pkg/family_seal.py", FAMILY_SEAL.to_owned()),
                Action::Create("pkg/family_open.py", FAMILY_OPEN.to_owned()),
            ],
        )
        .absent(&[("pkg/family_open.py", "MUT207")]),
        Step::new(
            "the object's class is declared: the resolved call matches the entry",
            vec![save("pkg/family_open.py", FAMILY_OPEN_TYPED)],
        )
        .absent(&[("pkg/family_open.py", "MUT204")]),
        Step::new(
            "a second call on top of it",
            vec![save(
                "pkg/family_open.py",
                &format!("{FAMILY_OPEN_TYPED}    Seal().break_open()\n"),
            )],
        )
        .present(&[("pkg/family_open.py", "MUT204")]),
        Step::new(
            "the second call moves to another function",
            vec![save(
                "pkg/family_open.py",
                &format!("{FAMILY_OPEN_TYPED}\n\ndef other(s: Seal):\n    s.break_open()\n"),
            )],
        )
        .present(&[("pkg/family_open.py", "MUT204")]),
        Step::new(
            "the other function goes: the entry holds the resolved call again",
            vec![save("pkg/family_open.py", FAMILY_OPEN_TYPED)],
        )
        .absent(&[("pkg/family_open.py", "MUT204")]),
    ]
}

/// The rules no step names yet. `OPT130` reports its shape in a project of its own, but not in
/// the oracle's project, for a reason not found yet. The list only shrinks.
const RULES_WITHOUT_A_STEP: [&str; 1] = ["OPT130"];

/// Every rule of the catalog has a step that names its code in what the CLI must, or must not,
/// report (AGENTS.md, "Adding or changing rules"). A code is named by its string literal outside
/// the lines that select rules and the list of rules without a step.
#[test]
fn every_rule_has_a_step() {
    let steps: String = (include_str!("lsp_oracle.rs").lines())
        .filter(|l| !l.contains("select = [") && !l.contains("RULES_WITHOUT_A_STEP:"))
        .collect();
    let missing: Vec<&str> = (heki_rules::CORE_RULES.iter().map(|r| r.code))
        .filter(|code| {
            !steps.contains(&format!("\"{code}\"")) && !steps.contains(&format!("\"{code} ["))
        })
        .collect();
    assert_eq!(missing, RULES_WITHOUT_A_STEP, "the rules no step names");
}

sessions!(editing, Session::start, {
    baseline_code_families: steps_baseline_code_families,
    initial_index: steps_initial_index,
    blocking_chain: steps_blocking_chain,
    relocations: steps_relocations,
    property_getters: steps_property_getters,
    kept_values: steps_kept_values,
    guarded_effects: steps_guarded_effects,
    guarded_by: steps_guarded_by,
    guarded_by_reads: steps_guarded_by_reads,
    mut108: steps_mut108,
    mut110_chains: steps_mut110_chains,
    mut110_reexports: steps_mut110_reexports,
    only_read: steps_only_read,
    raises: steps_raises,
    raise_effects: steps_raise_effects,
    registrations: steps_registrations,
    slot_classes: steps_slot_classes,
    mut120: steps_mut120,
    mut121: steps_mut121,
    aliases_and_getters: steps_aliases_and_getters,
    protocol_reads: steps_protocol_reads,
    body_runs: steps_body_runs,
    task_arguments: steps_task_arguments,
    small_displays: steps_small_displays,
    one_function_rules: steps_one_function_rules,
    queue_capacity: steps_queue_capacity,
    mut114_mut202_mut208: steps_mut114_mut202_mut208,
    readonly_contracts: steps_readonly_contracts,
    readonly_property_producers: steps_readonly_property_producers,
    mut114_targets: steps_mut114_targets,
    mut115: steps_mut115,
    item_changes: steps_item_changes,
    module_patterns: steps_module_patterns,
    indirect_helpers: steps_indirect_helpers,
    receiver_changes: steps_receiver_changes,
    captured_parameters: steps_captured_parameters,
    inherited_writers: steps_inherited_writers,
    self_reads_on_instances: steps_self_reads_on_instances,
    replaced_cached_property: steps_replaced_cached_property,
    reader_classes: steps_reader_classes,
    hash_writers: steps_hash_writers,
    mut111: steps_mut111,
    container_abcs: steps_container_abcs,
    mut118: steps_mut118,
    mut119: steps_mut119,
    mut112: steps_mut112,
    eff109: steps_eff109,
    mut113: steps_mut113,
    eff110: steps_eff110,
    eff112: steps_eff112,
    eff114: steps_eff114,
    eff115: steps_eff115,
    eff116: steps_eff116,
    eff117: steps_eff117,
    eff118: steps_eff118,
    eff119: steps_eff119,
    data_values: steps_data_values,
    data104: steps_data104,
    eff121: steps_eff121,
    eff124: steps_eff124,
    attribute_types: steps_attribute_types,
    builtin_receivers: steps_builtin_receivers,
    receiver_typing: steps_receiver_typing,
    call_candidates: steps_call_candidates,
    effect_index: steps_effect_index,
    exact_effects: steps_exact_effects,
    returned_rows: steps_returned_rows,
    passed_items: steps_passed_items,
    validated_caps: steps_validated_caps,
    annotated_alias_caps: steps_annotated_alias_caps,
    returned_types: steps_returned_types,
    declared_types: steps_declared_types,
    held_functions_stores: steps_held_functions_stores,
    held_functions_transforms: steps_held_functions_transforms,
    handed_callables: steps_handed_callables,
    handed_paths: steps_handed_paths,
    handed_members: steps_handed_members,
    handed_items: steps_handed_items,
    default_globals: steps_default_globals,
    output_writes: steps_output_writes,
    store_types: steps_store_types,
    unused_suppressions: steps_unused_suppressions,
    inline_suppressions: steps_inline_suppressions,
    helper_witnesses: steps_helper_witnesses,
    witness_ways: steps_witness_ways,
    imported_constants: steps_imported_constants,
    equality_guards: steps_equality_guards,
    method_lookups: steps_method_lookups,
    exact_instances: steps_exact_instances,
    override_cycles: steps_override_cycles,
    injected_receivers: steps_injected_receivers,
    typed_dict_items: steps_typed_dict_items,
    stdlib_inherited_members: steps_stdlib_inherited_members,
    getter_constants: steps_getter_constants,
    getter_receivers: steps_getter_receivers,
    private_names: steps_private_names,
    selector_tables: steps_selector_tables,
    function_tables: steps_function_tables,
    property_writes: steps_property_writes,
    attribute_tables: steps_attribute_tables,
    contracts: steps_contracts,
    allowed_examples: steps_allowed_examples,
    contract_extensions: steps_contract_extensions,
    override_tables: steps_override_tables,
    references: steps_references,
    class_bodies: steps_class_bodies,
    lambda_scopes: steps_lambda_scopes,
    boundary_module_names: steps_boundary_module_names,
    lambda_parameter_scopes: steps_lambda_parameter_scopes,
    call_argument_scopes: steps_call_argument_scopes,
    method_passed_to: steps_method_passed_to,
    method_passed_to_cap: steps_method_passed_to_cap,
    lambda_parameter_classes: steps_lambda_parameter_classes,
    rule_option_failures: steps_rule_option_failures,
    bases_and_attribution: steps_bases_and_attribution,
    unstarted_workers: steps_unstarted_workers,
    module_members: steps_module_members,
    namespace_targets: steps_namespace_targets,
    class_statement_owners: steps_class_statement_owners,
    patch_targets: steps_patch_targets,
    enum_facts: steps_enum_facts,
    container_items: steps_container_items,
    helper_keys: steps_helper_keys,
    in_place_operators: steps_in_place_operators,
    environment: steps_environment,
    outside_targets: steps_outside_targets,
    glob_members: steps_glob_members,
    unique_names: steps_unique_names,
    boundary_reads_and_callees: steps_boundary_reads_and_callees,
    module_keys: steps_module_keys,
    class_keys: steps_class_keys,
    fresh_objects: steps_fresh_objects,
    strict_modes: steps_strict_modes,
    files: steps_files,
    configuration: steps_configuration,
    workspace_members: steps_workspace_members,
    test_files: steps_test_files,
    protocol_implementers: steps_protocol_implementers,
    subclass_overrides: steps_subclass_overrides,
    project_assumptions: steps_project_assumptions,
    declarations: steps_declarations,
    re_exports: steps_re_exports,
    package_names: steps_package_names,
    star_imports: steps_star_imports,
    import_boundaries: steps_import_boundaries,
    module_reads: steps_module_reads,
    entry_packages: steps_entry_packages,
});

// ------------------------------------------------------- files, layout, and buffers (session 2)

const EDGE_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
extend-select = ["MUT103", "MUT113"]

[[tool.heki.effect-boundaries]]
name = "net"
scopes = ["app.render.render"]
forbid = ["blocking-net"]
allow-calls = ["requests.get"]
"#;

// An effect boundary allowing one blocking API of a kind it forbids, reached through a helper.
const RENDER: &str = "from app.fetcher import fetch\n\n\ndef render(url):\n    return fetch(url)\n";
const FETCHER: &str =
    "import requests\n\n\ndef fetch(url):\n    requests.get(url)\n    return requests.get(url)\n";
// Two public functions calling each other (one recursive component across files), in the
// effect snapshot.
const PING: &str = "from app import pong\n\n\ndef f(n, seen):\n    if n:\n        return pong.g(n - 1, seen)\n    return 0\n";
const PONG: &str = "from app import ping\n\n\ndef g(n, seen):\n    if n:\n        return ping.f(n - 1, seen)\n    return 0\n";
// A public function writing to the output, in the effect snapshot.
const SAY: &str = "def say(text):\n    print(text)\n";
// An `async def` reaching a blocking call in another file, with a comment above the call.
const SLOW: &str = "import time\n\n\ndef wait():\n    #x\n    time.sleep(1)\n";
const HANDLER: &str = "from app.slow import wait\n\n\nasync def handle():\n    wait()\n";
// A module file and a package of the same name (`app.dup`): Python imports the package.
const DUP_MODULE: &str = "def one():\n    pass\n";
const DUP_PACKAGE: &str = "import time\n\n\ndef two():\n    time.sleep(1)\n";
const DUP_USER: &str = "from app.dup import two\n\n\nasync def use():\n    two()\n";
// A catalog module's name, which a project module takes over (`steps_unread_module`).
const SHADOW_USER: &str = "import httpx\n\n\nasync def fetch(url):\n    return httpx.get(url)\n";
const SHADOW: &str = "def get(url):\n    return url\n";
const SHADOW_BROKEN: &str = "def get(url):\n    return url\nprint \"done\"\n";
const SHADOW_BLOCKING: &str = "import time\n\n\ndef get(url):\n    time.sleep(1)\n";
// Python runs it; heki does not read the encoding.
const SHADOW_UNREAD: &str =
    "# -*- coding: cp1252 -*-\nimport time\n\n\ndef get(url):\n    time.sleep(1)\n";
// A helper under `src/` without package markers, imported by its `src`-layout name.
const SRC_UTIL: &str = "import time\n\n\ndef wait():\n    time.sleep(1)\n";
const SRC_CALLER: &str = "from pkg.util import wait\n\n\nasync def call():\n    wait()\n";
const GENERATED: &str = "import time\n\n\nasync def tick():\n    time.sleep(1)\n";
// Helpers under the other source roots: `python/` (detected), `t/` (named after the project,
// holding `t/t`), and `lib/` (only when `src` lists it).
const PY_CALLER: &str = "from tool.util import wait\n\n\nasync def call():\n    wait()\n";
const NAMED_CALLER: &str = "from t.helper import wait\n\n\nasync def call():\n    wait()\n";
const LIB_CALLER: &str = "from kit.slow import wait\n\n\nasync def call():\n    wait()\n";
// The private generator of `TALLY` (`MUT113`), returned by a function of a second module and
// consumed in a third. No owner contract is declared here: the server re-checks no file below
// an edited function for one.
const TALLY_FORWARD: &str =
    "from app.tally import Tally\n\n\ndef _forward(t: Tally):\n    return t._walk()\n";
// A deque a kept generator iterates (`MUT113`), changed by a helper of another module it is
// handed to.
const RING: &str = "from collections import deque\n\nfrom app.ring_ops import turn\n\n\nclass Ring:\n    def __init__(self) -> None:\n        self.ring: deque[int] = deque()\n        self._cursor = self._cycle()\n\n    def _cycle(self):\n        while True:\n            yield from self.ring\n\n    def spin(self) -> None:\n        turn(self.ring)\n";
const RING_OPS: &str = "def turn(q):\n    q.rotate(1)\n";
// A dict a kept generator iterates (`MUT113`), changed by subclass methods of another module:
// through the first of two calls of one length on a line, and directly, before another dict.
const SPOOL: &str = "class Spool:\n    def __init__(self):\n        self.entries = {}\n        self.backlog = {}\n        self._cursor = self._cycle()\n\n    def _cycle(self):\n        while True:\n            yield from self.entries\n";
const SPOOL_SUB: &str = "from app.spool import Spool\n\n\nclass Pruned(Spool):\n    def prune(self):\n        self._drop(); self._seen()\n\n    def _drop(self):\n        self.entries.clear()\n\n    def _seen(self):\n        return len(self.entries)\n\n    def trim(self):\n        self.entries.clear(); self.backlog.clear()\n";
const TALLY_LISTED: &str = "from app.tally import Tally\nfrom app.tally_forward import _forward\n\n\ndef listed(t: Tally):\n    return list(_forward(t))\n";

fn edge_files() -> Vec<(&'static str, String)> {
    [
        ("app/__init__.py", ""),
        ("app/render.py", RENDER),
        ("app/fetcher.py", FETCHER),
        ("app/ping.py", PING),
        ("app/pong.py", PONG),
        ("app/say.py", SAY),
        ("app/slow.py", SLOW),
        ("app/handler.py", HANDLER),
        ("app/dup.py", DUP_MODULE),
        ("app/dup/__init__.py", DUP_PACKAGE),
        ("app/dup_user.py", DUP_USER),
        ("app/shadow_user.py", SHADOW_USER),
        ("src/pkg/util.py", SRC_UTIL),
        ("caller.py", SRC_CALLER),
        ("python/tool/util.py", SRC_UTIL),
        ("py_caller.py", PY_CALLER),
        ("t/t/helper.py", SRC_UTIL),
        ("named_caller.py", NAMED_CALLER),
        ("lib/kit/slow.py", SRC_UTIL),
        ("lib_caller.py", LIB_CALLER),
        ("app/tally.py", TALLY),
        ("app/tally_forward.py", TALLY_FORWARD),
        ("app/tally_listed.py", TALLY_LISTED),
        ("app/ring.py", RING),
        ("app/ring_ops.py", RING_OPS),
        ("app/spool.py", SPOOL),
        ("app/spool_sub.py", SPOOL_SUB),
    ]
    .into_iter()
    .map(|(rel, text)| (rel, text.to_owned()))
    .collect()
}

/// The initial index of the second session.
fn steps_layout_initial_index() -> Vec<Step> {
    vec![
        Step::new("initial index", Vec::new())
            .present(&[
                ("app/handler.py", "EFF101"),
                ("app/dup_user.py", "EFF101"),
                ("app/shadow_user.py", "EFF101"),
                ("caller.py", "EFF101"),
                ("py_caller.py", "EFF101"),
                ("named_caller.py", "EFF101"),
            ])
            .absent(&[("app/render.py", "EFF201"), ("lib_caller.py", "EFF101")]),
    ]
}

/// `MUT113`: a module steps by hand, then consumes, a private generator of another module that a
/// function of a third one returns. The generator's report follows its object through the
/// function returning it (`heki_rules::family_readers`), while no summary changes; then the
/// module stops calling that function, which only the calls before the edit lead from to the
/// generator. Then a helper
/// a kept generator's method hands its deque to stores an item of it instead of rotating it
/// (`IterationFacts::changes_param_containers`), and rotates it again.
fn steps_forwarded_generator() -> Vec<Step> {
    let stepping = TALLY_LISTED.replace(
        "    return list(_forward(t))\n",
        "    g = _forward(t)\n    next(g)\n    return list(g)\n",
    );
    let stopped = TALLY_LISTED.replace("    return list(_forward(t))\n", "    return []\n");
    vec![
        Step::new(
            "a module steps by hand the generator a function of another module returns",
            vec![Action::Save("app/tally_listed.py", stepping)],
        )
        .present(&[("app/tally.py", "MUT113")]),
        Step::new(
            "the module stops calling the forwarding function",
            vec![Action::Save("app/tally_listed.py", stopped)],
        )
        .absent(&[("app/tally.py", "MUT113")]),
        Step::new(
            "the module lists the forwarded generator again",
            vec![save("app/tally_listed.py", TALLY_LISTED)],
        )
        .absent(&[("app/tally.py", "MUT113")]),
        Step::new(
            "a helper of another module only stores an item of the deque it is handed",
            vec![save("app/ring_ops.py", "def turn(q):\n    q[0] = 0\n")],
        )
        .absent(&[("app/ring.py", "MUT113")]),
        Step::new(
            "the helper rotates the deque again",
            vec![save("app/ring_ops.py", RING_OPS)],
        )
        .present(&[("app/ring.py", "MUT113")]),
    ]
}

/// `MUT113`: two calls of one length on a line swap, so every call site keeps its span while the
/// call changing the dict a kept generator of another module iterates moves to the other one;
/// then two changes of one length swap the same way. The generator's report shows where each
/// method changes the dict.
fn steps_swapped_calls() -> Vec<Step> {
    let swapped = SPOOL_SUB.replace("self._drop(); self._seen()", "self._seen(); self._drop()");
    let changes_swapped = SPOOL_SUB.replace(
        "self.entries.clear(); self.backlog.clear()",
        "self.backlog.clear(); self.entries.clear()",
    );
    vec![
        Step::new(
            "two calls of one length on a line swap, the change moving to the second",
            vec![Action::Save("app/spool_sub.py", swapped)],
        )
        .present(&[("app/spool.py", "MUT113")]),
        Step::new(
            "the calls swap back",
            vec![save("app/spool_sub.py", SPOOL_SUB)],
        )
        .present(&[("app/spool.py", "MUT113")]),
        Step::new(
            "two changes of one length on a line swap, the dict's moving to the second",
            vec![Action::Save("app/spool_sub.py", changes_swapped)],
        )
        .present(&[("app/spool.py", "MUT113")]),
    ]
}

/// A module file and a package sharing one name: the package wins, whichever is edited.
fn steps_shared_module_name() -> Vec<Step> {
    vec![
        Step::new(
            "the module file of a name a package holds is edited",
            vec![save("app/dup.py", &DUP_MODULE.replace("one", "one_more"))],
        )
        .present(&[("app/dup_user.py", "EFF101")]),
        Step::new(
            "the package is edited",
            vec![save(
                "app/dup/__init__.py",
                &format!("# package\n{DUP_PACKAGE}"),
            )],
        )
        .present(&[("app/dup_user.py", "EFF101")]),
        Step::new(
            "the package stops blocking",
            vec![save(
                "app/dup/__init__.py",
                &DUP_PACKAGE.replace("time.sleep(1)", "pass"),
            )],
        )
        .absent(&[("app/dup_user.py", "EFF101")]),
        Step::new(
            "the package blocks again",
            vec![save("app/dup/__init__.py", DUP_PACKAGE)],
        )
        .present(&[("app/dup_user.py", "EFF101")]),
    ]
}

/// A project module takes the name of a module the catalog lists: a name under it resolves to the
/// project's module, and to nothing while that module does not parse, never to the catalog.
fn steps_unread_module() -> Vec<Step> {
    vec![
        Step::new(
            "a module that does not parse takes a catalog module's name",
            vec![Action::Create("httpx.py", SHADOW_BROKEN.to_owned())],
        )
        .absent(&[("app/shadow_user.py", "EFF101")]),
        Step::new("the module parses", vec![save("httpx.py", SHADOW)])
            .absent(&[("app/shadow_user.py", "EFF101")]),
        Step::new(
            "the module stops parsing again",
            vec![save("httpx.py", SHADOW_BROKEN)],
        )
        .absent(&[("app/shadow_user.py", "EFF101")]),
        Step::new("the module blocks", vec![save("httpx.py", SHADOW_BLOCKING)])
            .present(&[("app/shadow_user.py", "EFF101")]),
        Step::new(
            "an unsaved edit is discarded while the disk holds an encoding heki does not read",
            vec![
                Action::Change("httpx.py", SHADOW.to_owned()),
                Action::Write("httpx.py", SHADOW_UNREAD.to_owned()),
                Action::Close("httpx.py"),
            ],
        )
        .absent(&[("app/shadow_user.py", "EFF101")]),
        Step::new(
            "the closed module is written blocking on the disk",
            vec![Action::Write("httpx.py", SHADOW_BLOCKING.to_owned())],
        )
        .present(&[("app/shadow_user.py", "EFF101")]),
        Step::new(
            "the closed module is written in an encoding heki does not read",
            vec![Action::Write("httpx.py", SHADOW_UNREAD.to_owned())],
        )
        .absent(&[("app/shadow_user.py", "EFF101")]),
        Step::new("the module is deleted", vec![Action::Delete("httpx.py")])
            .present(&[("app/shadow_user.py", "EFF101")]),
    ]
}

/// Effect boundaries read the ecosystem calls below them, not only the summaries.
fn steps_boundary_calls() -> Vec<Step> {
    vec![
        Step::new(
            "a call the boundary allows becomes one of the same effect it forbids",
            vec![save(
                "app/fetcher.py",
                &FETCHER.replacen("requests.get", "requests.put", 1),
            )],
        )
        .present(&[("app/render.py", "EFF201")]),
        Step::new(
            "a second forbidden call of the same effect",
            vec![save(
                "app/fetcher.py",
                &FETCHER.replace("requests.get", "requests.put"),
            )],
        )
        .present(&[("app/render.py", "EFF201")]),
        Step::new(
            "the calls are allowed again",
            vec![save("app/fetcher.py", FETCHER)],
        )
        .absent(&[("app/render.py", "EFF201")]),
    ]
}

/// `MUT103`: both members of a recursive component across files gain the effect.
fn steps_recursive_snapshot() -> Vec<Step> {
    vec![
        Step::new(
            "a function calling a function in another file that calls it back mutates an argument",
            vec![save(
                "app/ping.py",
                &PING.replace("    return 0\n", "    seen.append(n)\n    return 0\n"),
            )],
        )
        .present(&[("app/ping.py", "MUT103"), ("app/pong.py", "MUT103")]),
        Step::new("it stops mutating it", vec![save("app/ping.py", PING)])
            .absent(&[("app/ping.py", "MUT103"), ("app/pong.py", "MUT103")]),
        Step::new(
            "a public function printing as the snapshot has it is saved: the snapshot leaves the output out on both sides",
            vec![save("app/say.py", &format!("{SAY}    print(text)\n"))],
        )
        .absent(&[("app/say.py", "MUT103")]),
    ]
}

/// A call moves down a line, its byte span unchanged: the chain shown in another file moves
/// with it.
fn steps_moved_lines() -> Vec<Step> {
    vec![
        Step::new(
            "a comment above a blocking call becomes a blank line",
            vec![save("app/slow.py", &SLOW.replace("    #x\n", "    #\n\n"))],
        )
        .present(&[("app/handler.py", "EFF101")]),
    ]
}

/// An unsaved edit discarded by closing the document: the disk counts again.
fn steps_discarded_buffer() -> Vec<Step> {
    vec![
        Step::new(
            "an unsaved edit stops the helper blocking",
            vec![Action::Change(
                "app/slow.py",
                "def wait():\n    pass\n".to_owned(),
            )],
        )
        .present(&[("app/handler.py", "EFF101")]),
        Step::new(
            "the edit is discarded and the caller saved",
            vec![
                Action::Close("app/slow.py"),
                save("app/handler.py", &format!("# saved\n{HANDLER}")),
            ],
        )
        .present(&[("app/handler.py", "EFF101")]),
    ]
}

/// `src/` is a source root until it becomes a package itself: then every module name under it
/// changes, and the caller's `pkg.util` no longer names the helper.
fn steps_src_layout() -> Vec<Step> {
    vec![
        Step::new(
            "a package marker under src",
            vec![Action::Write("src/pkg/__init__.py", String::new())],
        )
        .present(&[("caller.py", "EFF101")]),
        Step::new(
            "src becomes a package itself",
            vec![Action::Write("src/__init__.py", String::new())],
        )
        .absent(&[("caller.py", "EFF101")]),
        Step::new(
            "src is a source root again",
            vec![Action::Delete("src/__init__.py")],
        )
        .present(&[("caller.py", "EFF101")]),
    ]
}

/// The source roots besides `src/`: detected ones change with their package markers and the
/// project's name, and `src` replaces them.
fn steps_source_roots() -> Vec<Step> {
    let listing = |dirs: &str| {
        EDGE_CONFIG.replace(
            "[tool.heki.lint]",
            &format!("[tool.heki]\nsrc = [{dirs}]\n\n[tool.heki.lint]"),
        )
    };
    vec![
        Step::new(
            "python becomes a package",
            vec![Action::Write("python/__init__.py", String::new())],
        )
        .absent(&[("py_caller.py", "EFF101")]),
        Step::new(
            "python is a source root again",
            vec![Action::Delete("python/__init__.py")],
        )
        .present(&[("py_caller.py", "EFF101")]),
        Step::new(
            "python holds no Python file",
            vec![Action::Delete("python/tool/util.py")],
        )
        .absent(&[("py_caller.py", "EFF101")]),
        Step::new(
            "a Python file makes python a source root again",
            vec![Action::Write("python/tool/util.py", SRC_UTIL.to_owned())],
        )
        .present(&[("py_caller.py", "EFF101")]),
        Step::new(
            "the project is renamed",
            vec![Action::Configure(
                EDGE_CONFIG.replace("name = \"t\"", "name = \"u\""),
            )],
        )
        .absent(&[("named_caller.py", "EFF101")])
        .present(&[("py_caller.py", "EFF101")]),
        Step::new(
            "src lists lib and leaves out python",
            vec![Action::Configure(listing("\"src\", \"lib\", \"t\""))],
        )
        .present(&[
            ("lib_caller.py", "EFF101"),
            ("caller.py", "EFF101"),
            ("named_caller.py", "EFF101"),
        ])
        .absent(&[("py_caller.py", "EFF101")]),
        Step::new(
            "the detected source roots again",
            vec![Action::Configure(EDGE_CONFIG.to_owned())],
        )
        .present(&[("py_caller.py", "EFF101"), ("named_caller.py", "EFF101")])
        .absent(&[("lib_caller.py", "EFF101")]),
    ]
}

/// Ignore files decide which files belong to the project.
fn steps_ignore_files() -> Vec<Step> {
    vec![
        Step::new(
            "an ignore file lists a module",
            vec![Action::Write(
                ".hekiignore",
                "app/generated.py\n".to_owned(),
            )],
        ),
        Step::new(
            "the ignored module is created",
            vec![Action::Write("app/generated.py", GENERATED.to_owned())],
        )
        .absent(&[("app/generated.py", "EFF101")]),
        Step::new(
            "the ignore file lists a module that has diagnostics",
            vec![Action::Write(
                ".hekiignore",
                "app/generated.py\napp/handler.py\n".to_owned(),
            )],
        )
        .absent(&[("app/handler.py", "EFF101")]),
        Step::new(
            "the ignore file is emptied",
            vec![Action::Write(".hekiignore", String::new())],
        )
        .present(&[("app/generated.py", "EFF101"), ("app/handler.py", "EFF101")]),
    ]
}

/// A baseline of `handle`'s blocking calls in `app/handler.py`, allowing `count` of them.
fn handler_baseline(count: u32) -> String {
    format!(
        "version = 2\n\n[[entries]]\npath = \"app/handler.py\"\nqualname = \"handle\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = {count}\n"
    )
}

/// [`handler_baseline`] of two calls, with an entry allowing one blocking call of `use` in
/// `app/dup_user.py`.
fn two_files_baseline() -> String {
    format!(
        "{}\n[[entries]]\npath = \"app/dup_user.py\"\nqualname = \"use\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n",
        handler_baseline(2)
    )
}

/// A Ratchet baseline in the configuration applies to the editor too. The diagnostics of a file
/// follow its own entries whatever another file's entry matches: one that matches nothing, or
/// fewer reports than its file has.
fn steps_baseline() -> Vec<Step> {
    let configured = EDGE_CONFIG.replace(
        "[tool.heki.lint]",
        "[tool.heki]\nbaseline = \"heki-baseline.toml\"\n\n[tool.heki.lint]",
    );
    vec![
        Step::new(
            "a baseline records the blocking call of the handler",
            vec![
                Action::Write("heki-baseline.toml", handler_baseline(1)),
                Action::Configure(configured),
            ],
        )
        .absent(&[("app/handler.py", "EFF101")])
        .present(&[("app/dup_user.py", "EFF101")]),
        Step::new(
            "a second blocking call in the handler",
            vec![save(
                "app/handler.py",
                &format!("# saved\n{HANDLER}    wait()\n"),
            )],
        )
        .present(&[("app/handler.py", "EFF101")]),
        Step::new(
            "the baseline grows to both calls",
            vec![Action::Write("heki-baseline.toml", handler_baseline(2))],
        )
        .absent(&[("app/handler.py", "EFF101")]),
        Step::new(
            "the baseline is no valid TOML: nothing is checked",
            vec![Action::Write("heki-baseline.toml", "version = [\n".into())],
        )
        .absent(&[("app/handler.py", "EFF101"), ("app/dup_user.py", "EFF101")]),
        Step::new(
            "the baseline is repaired",
            vec![Action::Write("heki-baseline.toml", handler_baseline(2))],
        )
        .absent(&[("app/handler.py", "EFF101")])
        .present(&[("app/dup_user.py", "EFF101")]),
        Step::new(
            "the baseline also records the blocking call of another file",
            vec![Action::Write("heki-baseline.toml", two_files_baseline())],
        )
        .absent(&[("app/handler.py", "EFF101"), ("app/dup_user.py", "EFF101")]),
        Step::new(
            "the other file's blocking call goes: its entry matches nothing",
            vec![save(
                "app/dup/__init__.py",
                &DUP_PACKAGE.replace("time.sleep(1)", "pass"),
            )],
        )
        .absent(&[("app/handler.py", "EFF101"), ("app/dup_user.py", "EFF101")]),
        Step::new(
            "it comes back: the entry matches it again",
            vec![save("app/dup/__init__.py", DUP_PACKAGE)],
        )
        .absent(&[("app/handler.py", "EFF101"), ("app/dup_user.py", "EFF101")]),
        Step::new(
            "the other file calls it twice: only its own reports pass its entry",
            vec![save("app/dup_user.py", &format!("{DUP_USER}    two()\n"))],
        )
        .absent(&[("app/handler.py", "EFF101")])
        .present(&[("app/dup_user.py", "EFF101")]),
    ]
}

sessions!(layout, Session::start_layout, {
    initial_index: steps_layout_initial_index,
    shared_module_name: steps_shared_module_name,
    unread_module: steps_unread_module,
    boundary_calls: steps_boundary_calls,
    recursive_snapshot: steps_recursive_snapshot,
    moved_lines: steps_moved_lines,
    discarded_buffer: steps_discarded_buffer,
    src_layout: steps_src_layout,
    source_roots: steps_source_roots,
    ignore_files: steps_ignore_files,
    forwarded_generator: steps_forwarded_generator,
    swapped_calls: steps_swapped_calls,
    baseline: steps_baseline,
});

// ------------------------------------------- a project below a Git working tree (session 3)

// `src/defs.py` is `defs` under the project root: four statuses, a small constant (`OPT113`).
const DEFS: &str =
    "STATUS_ORDER = [\"available\", \"caveated\", \"approximate\", \"unavailable\"]\n";
const JOIN: &str = "from defs import STATUS_ORDER\n\n\ndef f(metrics):\n    return [m for s in STATUS_ORDER for m in metrics if m.status == s]\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_below_a_git_working_tree() {
    let files = vec![
        ("src/defs.py", DEFS.to_owned()),
        ("b_func.py", JOIN.to_owned()),
    ];
    let s = Session::start_below_working_tree("lsp_oracle_working_tree", &[], files);
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("b_func.py", "OPT113")]),
        Step::new(
            "src becomes a package",
            vec![Action::Write("src/__init__.py", String::new())],
        )
        .present(&[("b_func.py", "OPT113")]),
        Step::new(
            "src is a source root again",
            vec![Action::Delete("src/__init__.py")],
        )
        .absent(&[("b_func.py", "OPT113")]),
    ];
    run_steps(s, &steps);
}

// Deleting the configuration the folder was loaded with reloads it with the one `heki check`
// finds now, above the folder, and a new one in the folder takes over again.
#[test]
fn lsp_diagnostics_equal_a_full_check_when_the_loaded_configuration_is_deleted() {
    let off = "[lint]\nignore = [\"EFF101\"]\n";
    let around = [
        ("repo/pyproject.toml", "[tool.heki]\n"),
        ("repo/proj/heki.toml", off),
    ];
    let files = vec![("m.py", GENERATED.to_owned())];
    let s = Session::start_below_working_tree("lsp_oracle_config_deleted", &around, files);
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("m.py", "EFF101")]),
        Step::new(
            "the folder's configuration is deleted",
            vec![Action::Delete("heki.toml")],
        )
        .present(&[("m.py", "EFF101")]),
        Step::new(
            "the folder has a configuration again",
            vec![Action::Write("heki.toml", off.to_owned())],
        )
        .absent(&[("m.py", "EFF101")]),
    ];
    run_steps(s, &steps);
}

// A project whose checks fail on a rule option when the server starts, in a module no one opens:
// the server logs the error once the folder is loaded and shows nothing in the open module, as
// `heki check` fails, until the module passes again. A change of the configuration that makes the
// module fail loads the folder again, with the same result.
#[test]
fn lsp_diagnostics_equal_a_full_check_when_a_closed_module_fails_on_a_rule_option_at_start() {
    let p = Project::new("lsp_oracle_option_failure_at_start");
    p.write("pyproject.toml", &ro_boundary());
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/ro_tables.py",
        &RO_TABLES.replace("LocalParser", "OtherParser"),
    );
    let files = vec![("pkg/ro_other.py", GENERATED.to_owned())];
    let s = Session::start_in(p, None, files, false, &[]);
    let steps = [
        Step::new("initial index", Vec::new()).fails(RO_FAILURE),
        Step::new(
            "the class the pattern names comes back outside the editor",
            vec![Action::Write("pkg/ro_tables.py", RO_TABLES.to_owned())],
        )
        .present(&[
            ("pkg/ro_tables.py", "EFF201"),
            ("pkg/ro_other.py", "EFF101"),
        ]),
        Step::new(
            "the configuration changes to a pattern naming no class there",
            vec![Action::Configure(
                ro_boundary().replace("Local*", "Missing*"),
            )],
        )
        .fails("`lambda-parameters` class `pkg.ro_tables.Missing*` for parameter `check` of `pkg.ro_tables.gate` names no class"),
        Step::new(
            "the configuration names the class again",
            vec![Action::Configure(ro_boundary())],
        )
        .present(&[
            ("pkg/ro_tables.py", "EFF201"),
            ("pkg/ro_other.py", "EFF101"),
        ]),
    ];
    run_steps(s, &steps);
}

// The ignore files of the working tree hide files from the server as from `heki check`, and an
// ignore file above the top of the working tree hides nothing.
#[test]
fn lsp_diagnostics_equal_a_full_check_with_ignore_files_around_the_working_tree() {
    let files = vec![
        ("generated/m.py", GENERATED.to_owned()),
        ("kept/m.py", GENERATED.to_owned()),
    ];
    let around = [(".ignore", "kept/\n"), ("repo/.gitignore", "generated/\n")];
    let s = Session::start_below_working_tree("lsp_oracle_ignore_scope", &around, files);
    let steps = [
        Step::new("initial index", Vec::new())
            .present(&[("kept/m.py", "EFF101")])
            .absent(&[("generated/m.py", "EFF101")]),
        Step::new(
            "a module is created where the working tree ignores files",
            vec![Action::Create("generated/new.py", GENERATED.to_owned())],
        )
        .absent(&[("generated/new.py", "EFF101")]),
        Step::new(
            "a module is created where an ignore file above the working tree lists files",
            vec![Action::Create("kept/new.py", GENERATED.to_owned())],
        )
        .present(&[("kept/new.py", "EFF101")]),
    ];
    run_steps(s, &steps);
}

// A working tree below a project that is outside any working tree has its own ignore files for
// the server as for `heki check`, and the project's own `.gitignore` is no one's.
#[test]
fn lsp_diagnostics_equal_a_full_check_with_a_working_tree_below_the_project() {
    let files = vec![
        ("vendor/repo/generated/m.py", GENERATED.to_owned()),
        ("generated/m.py", GENERATED.to_owned()),
    ];
    let around = [
        ("vendor/repo/.gitignore", "generated/\n"),
        (".gitignore", "generated/\n"),
    ];
    let s = Session::start_outside_working_tree(
        "lsp_oracle_nested_tree",
        "vendor/repo",
        &around,
        files,
    );
    let steps = [
        Step::new("initial index", Vec::new())
            .present(&[("generated/m.py", "EFF101")])
            .absent(&[("vendor/repo/generated/m.py", "EFF101")]),
        Step::new(
            "a module is created where the nested working tree ignores files",
            vec![Action::Create(
                "vendor/repo/generated/new.py",
                GENERATED.to_owned(),
            )],
        )
        .absent(&[("vendor/repo/generated/new.py", "EFF101")]),
        Step::new(
            "a module is created where only the project's own .gitignore lists files",
            vec![Action::Create("generated/new.py", GENERATED.to_owned())],
        )
        .present(&[("generated/new.py", "EFF101")]),
    ];
    run_steps(s, &steps);
}

// ------------------------------------------------------------- a queue's extend argument

// `list.extend` asks its argument for its length and a `deque` does not, so `OPT120` offers its
// fix for a display and not for an instance of a class with `__len__`: the oracle compares the
// help, which carries that verdict. A project of its own: the main one patches `builtins`, which
// keeps the Soundness lane out of every module.
const QUEUE_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"OPT120\", \"OPT121\"]\n";

fn queue_drain(extended_by: &str) -> String {
    format!(
        "class Sized:\n    def __iter__(self):\n        return iter([1])\n\n    def __len__(self):\n        return 1\n\n\ndef drain(items):\n    q = list(items)\n    out = []\n    while q:\n        out.append(q.pop(0))\n        if not out[-1]:\n            q.extend({extended_by})\n    return out\n"
    )
}

const OPEN_RESULTS_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n";

/// What a method's call returns stays open while another file binds the method again: a call
/// on that result is a heuristic report, and exact once the binding is gone.
#[test]
fn lsp_diagnostics_equal_a_full_check_as_another_file_binds_a_method_again() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/rb_tools.py", RB_TOOLS.to_owned()),
        ("pkg/rb_patch.py", RB_PATCH.to_owned()),
    ];
    let s = Session::start_with("lsp_oracle_open_results", OPEN_RESULTS_CONFIG, files, false);
    let exact: &[(&str, &str)] = &[("pkg/rb_tools.py", "EFF105")];
    let heuristic: &[(&str, &str)] = &[("pkg/rb_tools.py", "EFF105 [heuristic]")];
    let steps = [
        Step::new("initial index", Vec::new())
            .present(heuristic)
            .absent(exact),
        Step::new(
            "the binding of the method is removed",
            vec![save("pkg/rb_patch.py", RB_PATCH_PLAIN)],
        )
        .present(exact)
        .absent(heuristic),
        Step::new(
            "the binding is put back",
            vec![save("pkg/rb_patch.py", RB_PATCH)],
        )
        .present(heuristic)
        .absent(exact),
    ];
    run_steps(s, &steps);
}

const SW_BASE: &str = "class Skill:\n    def __init__(self, name: str) -> None:\n        self.__class__ = type(name, (type(self),), {})\n";
const SW_BASE_FIXED: &str = "class Skill:\n    def __init__(self, name: str) -> None:\n        self.__class__ = type(name, (Skill,), {})\n";
const SW_SUB: &str = "import time\n\nfrom pkg.sw_base import Skill\n\n\nclass Sleeper(Skill):\n    def helper(self) -> None:\n        time.sleep(1)\n\n    async def run(self) -> None:\n        self.helper()\n";
const SW_HOOKED: &str = "from pkg.sw_base import Skill\n\n\nclass Hooked(Skill):\n    def __init_subclass__(cls, **kwargs) -> None:\n        super().__init_subclass__(**kwargs)\n";
const SW_HOOKED_PLAIN: &str = "from pkg.sw_base import Skill\n\n\nclass Hooked(Skill):\n    pass\n";

/// A store in a base's `__init__` giving `self` a new subclass of its own class keeps a
/// subclass's call in another file exact, while a store of a fixed base opens it, and so does a
/// class of the family in a third file defining `__init_subclass__`.
#[test]
fn lsp_diagnostics_equal_a_full_check_as_a_class_swap_changes_in_another_file() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/sw_base.py", SW_BASE.to_owned()),
        ("pkg/sw_sub.py", SW_SUB.to_owned()),
    ];
    let s = Session::start_with(
        "lsp_oracle_class_swap",
        "[project]\nname = \"t\"\n",
        files,
        false,
    );
    let exact: &[(&str, &str)] = &[("pkg/sw_sub.py", "EFF101")];
    let heuristic: &[(&str, &str)] = &[("pkg/sw_sub.py", "EFF101 [heuristic]")];
    let steps = [
        Step::new("initial index", Vec::new())
            .present(exact)
            .absent(heuristic),
        Step::new(
            "the store takes a fixed base",
            vec![save("pkg/sw_base.py", SW_BASE_FIXED)],
        )
        .present(heuristic)
        .absent(exact),
        Step::new(
            "the store takes the own class again",
            vec![save("pkg/sw_base.py", SW_BASE)],
        )
        .present(exact)
        .absent(heuristic),
        Step::new(
            "a subclass in a third file defines __init_subclass__",
            vec![Action::Create("pkg/sw_hooked.py", SW_HOOKED.to_owned())],
        )
        .present(heuristic)
        .absent(exact),
        Step::new(
            "the subclass drops __init_subclass__",
            vec![save("pkg/sw_hooked.py", SW_HOOKED_PLAIN)],
        )
        .present(exact)
        .absent(heuristic),
    ];
    run_steps(s, &steps);
}

#[test]
fn lsp_diagnostics_equal_a_full_check_as_a_queue_changes_its_extend_argument() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/drain_queue.py", queue_drain("[1, 2]")),
    ];
    let s = Session::start_with("lsp_oracle_queue_extend", QUEUE_CONFIG, files, false);
    let drained: &[(&str, &str)] = &[("pkg/drain_queue.py", "OPT120")];
    let steps = [
        Step::new("initial index", Vec::new()).present(drained),
        Step::new(
            "the queue is extended by an object whose class defines __len__",
            vec![save("pkg/drain_queue.py", &queue_drain("Sized()"))],
        )
        .present(drained)
        .cutoff(),
        Step::new(
            "the queue is extended by a list display again",
            vec![save("pkg/drain_queue.py", &queue_drain("[1, 2]"))],
        )
        .present(drained)
        .cutoff(),
    ];
    run_steps(s, &steps);
}

// ------------------------------------------------ calls through bound values across modules

// What a call through a value one module binds runs, decided from that module's declarations:
// a table of functions (`ModuleDecls::tables`, what other modules change in place in
// `ModuleDecls::stores_elsewhere`), a class attribute bound to a `staticmethod`
// (`ClassDecl::named_attrs`, a subclass binding the name to a method), a function returning a
// module it imports (`FunctionDecl::returned_import`), the type a `TypeVar`'s bound or a type
// alias names (`ModuleDecls::type_names`, a union of up to eight classes), also through a module
// re-exporting the alias, and the keys of a `TypedDict` (`ProjectDecls::typed_dict_keys`),
// closed by `closed=True` or by `extra_items=Never`.
const BOUND_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"uses\"\nscopes = [\"pkg.use_*.*\"]\nforbid-writes = [\"Field.required\"]\nallow-writes = []\n";
const BOUND_MODEL: &str = "class Field:\n    def __init__(self):\n        self.required = False\n";
const BOUND_HELPERS: &str = "from pkg.model import Field\n\n\ndef require(field: Field):\n    field.required = True\n\n\ndef skip(field: Field):\n    pass\n";
const BOUND_DEFS: &str = "from typing import Protocol, TypeAlias, TypedDict, TypeVar\n\nfrom pkg.helpers import require, skip\nfrom pkg.model import Field\n\nTABLE = {\"run\": require, \"skip\": skip}\n\n\nclass Holder:\n    RUN = staticmethod(require)\n\n\ndef ops():\n    from pkg import helpers\n\n    return helpers\n\n\nclass View(Protocol):\n    @property\n    def fields(self) -> list[Field]: ...\n\n\nclass Other:\n    pass\n\n\nV = TypeVar(\"V\", bound=View)\n\n\nclass Writer:\n    def touch(self, field: Field):\n        field.required = True\n\n\nclass Reader:\n    def touch(self, field: Field):\n        pass\n\n\nTouching: TypeAlias = Writer | Reader\nTouchers = list[Writer]\n\n\nclass Identity(TypedDict, closed=True):\n    name: str\n";
const BOUND_TABLE_USE: &str =
    "from pkg.defs import TABLE\n\n\ndef use(field):\n    TABLE[\"run\"](field)\n";
const BOUND_ALIAS_USE: &str =
    "from pkg.defs import Holder\n\n\ndef use(holder: Holder, field):\n    holder.RUN(field)\n";
const BOUND_ALIAS_READ_USE: &str = "from pkg.defs import Holder\n\n\ndef use(holder: Holder, field):\n    run = holder.RUN\n    run(field)\n";
const BOUND_DEFS_PATCHING: &str =
    "\n\ndef patch(run):\n    from pkg import defs\n\n    defs.TABLE[\"run\"] = run\n";
const BOUND_MODULE_USE: &str =
    "from pkg.defs import ops\n\n\ndef use(field):\n    ops().require(field)\n";
const BOUND_TYPE_VAR_USE: &str = "from pkg.defs import V\n\n\ndef use(view: V):\n    for field in view.fields:\n        field.required = True\n";
// The return type of a function another module declares (`FunctionDecl::return_type`), named
// by a PEP 695 type parameter.
const BOUND_MAKERS: &str =
    "from pkg.defs import Reader, Writer\n\n\ndef make[T: Writer]() -> T: ...\n";
const BOUND_MADE_USE: &str =
    "from pkg.makers import make\n\n\ndef use(field):\n    make().touch(field)\n";
const BOUND_TYPE_ALIAS_USE: &str =
    "from pkg.defs import Touching\n\n\ndef use(value: Touching, field):\n    value.touch(field)\n";
const BOUND_EXPORTS: &str = "from pkg.defs import Touchers\n";
const BOUND_EXPORTED_ALIAS_USE: &str = "from pkg.exports import Touchers\n\n\ndef use(values: Touchers, field):\n    for value in values:\n        value.touch(field)\n";
// The items of a list attribute another module appends to (`StoredElsewhere::changed`).
const BOUND_LISTED: &str = "from pkg.model import Field\n\n\nclass Model:\n    def __init__(self, fields: list[Field]):\n        self.fields = self.validate(fields) if fields else []\n\n    def validate(self, fields: list[Field]) -> list[Field]:\n        return fields\n";
const BOUND_LIST_USE: &str = "from pkg.listed import Model\n\n\ndef use(model: Model):\n    for field in model.fields:\n        field.required = True\n";
const BOUND_APPENDING: &str = "from pkg.listed import Model\nfrom pkg.model import Field\n\n\ndef add(model: Model, field: Field):\n    model.fields.append(field)\n";
const BOUND_REGISTERING: &str = "from pkg.defs import TABLE\nfrom pkg.helpers import require\n\n\ndef register():\n    TABLE[\"other\"] = require\n";
// Subclasses of `Reader` that define no `touch` of their own, for a union alias of more classes
// than a join of stores keeps (`Ty::of_declared`).
const BOUND_READERS: &str = "class R0(Reader):\n    pass\n\n\nclass R1(Reader):\n    pass\n\n\nclass R2(Reader):\n    pass\n\n\nclass R3(Reader):\n    pass\n\n\nclass R4(Reader):\n    pass\n\n\nclass R5(Reader):\n    pass\n\n\nclass R6(Reader):\n    pass\n\n\n";
// The keys of a `TypedDict` another module declares name what a loop over it sets
// (`ProjectDecls::typed_dict_keys`).
const BOUND_TYPED_DICT_USE: &str = "from pkg.defs import Identity\nfrom pkg.model import Field\n\n\ndef use(field: Field, identity: Identity):\n    for name in identity:\n        setattr(field, name, identity[name])\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_through_bound_values_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", BOUND_MODEL.to_owned()),
        ("pkg/helpers.py", BOUND_HELPERS.to_owned()),
        ("pkg/defs.py", BOUND_DEFS.to_owned()),
        ("pkg/use_table.py", BOUND_TABLE_USE.to_owned()),
        ("pkg/use_alias.py", BOUND_ALIAS_USE.to_owned()),
        ("pkg/use_module.py", BOUND_MODULE_USE.to_owned()),
        ("pkg/use_type_var.py", BOUND_TYPE_VAR_USE.to_owned()),
        ("pkg/use_type_alias.py", BOUND_TYPE_ALIAS_USE.to_owned()),
        ("pkg/exports.py", BOUND_EXPORTS.to_owned()),
        (
            "pkg/use_exported_alias.py",
            BOUND_EXPORTED_ALIAS_USE.to_owned(),
        ),
    ];
    let s = Session::start_with("lsp_oracle_bound_values", BOUND_CONFIG, files, false);
    let all: &[(&str, &str)] = &[
        ("pkg/use_table.py", "EFF201"),
        ("pkg/use_alias.py", "EFF201"),
        ("pkg/use_module.py", "EFF201"),
        ("pkg/use_type_var.py", "EFF201"),
        ("pkg/use_type_alias.py", "EFF201"),
        ("pkg/use_exported_alias.py", "EFF201"),
    ];
    let steps = [
        Step::new("initial index", Vec::new()).present(all),
        Step::new(
            "the table binds the key to the function that writes nothing",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("{\"run\": require, \"skip\": skip}", "{\"run\": skip}"),
            )],
        )
        .absent(&[("pkg/use_table.py", "EFF201")]),
        Step::new("the table binds it to the writer again", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "another module changes the table in place",
            vec![Action::Create(
                "pkg/register.py",
                "from pkg.defs import TABLE\n\n\ndef register(name, run):\n    TABLE[name] = run\n"
                    .to_owned(),
            )],
        )
        .absent(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "the module changing it is deleted",
            vec![Action::Delete("pkg/register.py")],
        )
        .present(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "a subclass binds the attribute to a method of its own",
            vec![Action::Create(
                "pkg/sub.py",
                "from pkg.defs import Holder\n\n\nclass Sub(Holder):\n    def RUN(self, field):\n        pass\n"
                    .to_owned(),
            )],
        )
        .absent(&[("pkg/use_alias.py", "EFF201")]),
        Step::new("the subclass is deleted", vec![Action::Delete("pkg/sub.py")])
            .present(&[("pkg/use_alias.py", "EFF201")]),
        Step::new(
            "the function returns another module",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("    from pkg import helpers\n\n    return helpers", "    from pkg import model\n\n    return model"),
            )],
        )
        .absent(&[("pkg/use_module.py", "EFF201")]),
        Step::new(
            "the type variable's bound is a class without the fields",
            vec![save("pkg/defs.py", &BOUND_DEFS.replace("bound=View", "bound=Other"))],
        )
        .present(&[("pkg/use_module.py", "EFF201")])
        .absent(&[("pkg/use_type_var.py", "EFF201")]),
        Step::new("the bound is the view again", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(all),
        Step::new(
            "a function returns its type parameter, bound to the writer",
            vec![
                Action::Create("pkg/makers.py", BOUND_MAKERS.to_owned()),
                Action::Create("pkg/use_made.py", BOUND_MADE_USE.to_owned()),
            ],
        )
        .present(&[("pkg/use_made.py", "EFF201")]),
        Step::new(
            "the type parameter's bound is the class that writes nothing",
            vec![save("pkg/makers.py", &BOUND_MAKERS.replace("T: Writer", "T: Reader"))],
        )
        .absent(&[("pkg/use_made.py", "EFF201")]),
        Step::new(
            "the type alias names only the class that writes nothing",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("Touching: TypeAlias = Writer | Reader", "Touching: TypeAlias = Reader"),
            )],
        )
        .absent(&[("pkg/use_type_alias.py", "EFF201")]),
        Step::new("the alias names the writer again", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(all),
        Step::new(
            "the re-exported alias names a list of the class that writes nothing",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("Touchers = list[Writer]", "Touchers = list[Reader]"),
            )],
        )
        .absent(&[("pkg/use_exported_alias.py", "EFF201")]),
        Step::new("it names a list of the writer again", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(all),
        Step::new(
            "the table's module changes it through its own module object",
            vec![save("pkg/defs.py", &format!("{BOUND_DEFS}{BOUND_DEFS_PATCHING}"))],
        )
        .absent(&[("pkg/use_table.py", "EFF201")]),
        Step::new("it no longer changes the table", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(all),
        Step::new(
            "a module calls the attribute it reads, which binds the function that writes nothing",
            vec![
                Action::Create("pkg/use_alias_read.py", BOUND_ALIAS_READ_USE.to_owned()),
                save(
                    "pkg/defs.py",
                    &BOUND_DEFS.replace("RUN = staticmethod(require)", "RUN = staticmethod(skip)"),
                ),
            ],
        )
        .absent(&[
            ("pkg/use_alias.py", "EFF201"),
            ("pkg/use_alias_read.py", "EFF201"),
        ]),
        Step::new(
            "a subclass binds the attribute to the writer",
            vec![Action::Create(
                "pkg/sub.py",
                "from pkg.defs import Holder\nfrom pkg.helpers import require\n\n\nclass Sub(Holder):\n    RUN = staticmethod(require)\n"
                    .to_owned(),
            )],
        )
        .present(&[
            ("pkg/use_alias.py", "EFF201"),
            ("pkg/use_alias_read.py", "EFF201"),
        ]),
        Step::new("the subclass is deleted", vec![Action::Delete("pkg/sub.py")]).absent(&[
            ("pkg/use_alias.py", "EFF201"),
            ("pkg/use_alias_read.py", "EFF201"),
        ]),
        Step::new("the class binds the writer again", vec![save("pkg/defs.py", BOUND_DEFS)])
            .present(&[
                ("pkg/use_alias.py", "EFF201"),
                ("pkg/use_alias_read.py", "EFF201"),
            ]),
        // What another module's changes in place add joins the items (`StoredElsewhere::changed`).
        Step::new(
            "another module appends a field to a list attribute",
            vec![
                Action::Create("pkg/listed.py", BOUND_LISTED.to_owned()),
                Action::Create("pkg/use_list.py", BOUND_LIST_USE.to_owned()),
                Action::Create("pkg/appending.py", BOUND_APPENDING.to_owned()),
            ],
        )
        .present(&[("pkg/use_list.py", "EFF201")]),
        Step::new(
            "it appends a value of unknown type",
            vec![save(
                "pkg/appending.py",
                &BOUND_APPENDING.replace("field: Field", "field"),
            )],
        )
        .absent(&[("pkg/use_list.py", "EFF201")]),
        Step::new(
            "it appends a field again",
            vec![save("pkg/appending.py", BOUND_APPENDING)],
        )
        .present(&[("pkg/use_list.py", "EFF201")]),
        Step::new(
            "the table binds the key to the function that writes nothing, and another module adds the writer",
            vec![
                save(
                    "pkg/defs.py",
                    &BOUND_DEFS.replace("{\"run\": require, \"skip\": skip}", "{\"run\": skip}"),
                ),
                Action::Create("pkg/register.py", BOUND_REGISTERING.to_owned()),
            ],
        )
        .present(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "it adds a function of unknown type",
            vec![save(
                "pkg/register.py",
                &BOUND_REGISTERING
                    .replace("def register():", "def register(run):")
                    .replace("= require", "= run"),
            )],
        )
        .absent(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "it adds the writer again",
            vec![save("pkg/register.py", BOUND_REGISTERING)],
        )
        .present(&[("pkg/use_table.py", "EFF201")]),
        Step::new(
            "the type alias names four classes, the writer among them",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace(
                    "Touching: TypeAlias = Writer | Reader",
                    &format!("{BOUND_READERS}Touching: TypeAlias = Writer | Reader | R0 | R1"),
                ),
            )],
        )
        .present(&[("pkg/use_type_alias.py", "EFF201")]),
        Step::new(
            "it names nine classes",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace(
                    "Touching: TypeAlias = Writer | Reader",
                    &format!(
                        "{BOUND_READERS}Touching: TypeAlias = Writer | Reader | R0 | R1 | R2 | R3 | R4 | R5 | R6"
                    ),
                ),
            )],
        )
        .absent(&[("pkg/use_type_alias.py", "EFF201")]),
        Step::new(
            "a module sets the keys of a TypedDict the other module declares",
            vec![
                save("pkg/defs.py", BOUND_DEFS),
                Action::Create("pkg/use_typed_dict.py", BOUND_TYPED_DICT_USE.to_owned()),
            ],
        )
        .present(&[("pkg/use_type_alias.py", "EFF201")])
        .absent(&[("pkg/use_typed_dict.py", "EFF201")]),
        Step::new(
            "the TypedDict declares the key the boundary forbids",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("    name: str\n", "    name: str\n    required: bool\n"),
            )],
        )
        .present(&[("pkg/use_typed_dict.py", "EFF201")]),
        Step::new(
            "it is no longer closed, so a value may hold any key",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS
                    .replace("    name: str\n", "    name: str\n    required: bool\n")
                    .replace("(TypedDict, closed=True)", "(TypedDict)"),
            )],
        )
        .absent(&[("pkg/use_typed_dict.py", "EFF201")]),
        Step::new(
            "`extra_items=Never` closes it again",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS
                    .replace("    name: str\n", "    name: str\n    required: bool\n")
                    .replace("from typing import Protocol", "from typing import Never, Protocol")
                    .replace("(TypedDict, closed=True)", "(TypedDict, extra_items=Never)"),
            )],
        )
        .present(&[("pkg/use_typed_dict.py", "EFF201")]),
        Step::new(
            "it declares the key again",
            vec![save(
                "pkg/defs.py",
                &BOUND_DEFS.replace("    name: str\n", "    name: str\n    required: bool\n"),
            )],
        )
        .present(&[("pkg/use_typed_dict.py", "EFF201")]),
        Step::new("it drops the key", vec![save("pkg/defs.py", BOUND_DEFS)])
            .absent(&[("pkg/use_typed_dict.py", "EFF201")]),
    ];
    run_steps(s, &steps);
}

// ------------------------------------------------------------------------------ import cycles

const LAZY_CYCLES_CONFIG: &str = "[project]\nname = \"t\"\nrequires-python = \">=3.15\"\n\n[tool.heki.lint]\nselect = [\"IMP101\"]\n";
const LAZY_READ_A: &str = "from dataclasses import dataclass\nlazy from pkg import b\n\n\n@dataclass\nclass A:\n    other: b.B\n";

/// A lazy import that a data class field annotation reads loads while its module loads
/// (`@dataclass` reads the annotation as it creates the class): an edit of the annotation in one
/// module closes or breaks the cycle `IMP101` reports in another.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_lazy_imports_annotations_read() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/a.py", LAZY_READ_A.to_owned()),
        (
            "pkg/b.py",
            "from pkg import a\n\nNAME = a.__name__\n\n\nclass B:\n    pass\n".to_owned(),
        ),
    ];
    let s = Session::start_with(
        "lsp_oracle_lazy_annotation_cycles",
        LAZY_CYCLES_CONFIG,
        files,
        false,
    );
    let steps = [
        Step::new(
            "a data class field annotation reads the lazy import",
            Vec::new(),
        )
        .present(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the field annotation no longer reads it",
            vec![save("pkg/a.py", &LAZY_READ_A.replace("b.B", "object"))],
        )
        .absent(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the field annotation reads it again",
            vec![save("pkg/a.py", LAZY_READ_A)],
        )
        .present(&[("pkg/b.py", "IMP101")]),
    ];
    run_steps(s, &steps);
}

const CYCLES_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP101\"]\n";
const TYPED_F: &str = "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import pkg.g\n";

/// `IMP101` reads the imports of every module: an edit of one module's imports closes or breaks
/// a cycle reported in another, a module sorting first that joins the cycle moves the report to
/// the module importing it, also an import leaving `TYPE_CHECKING` and, once `cycle-edges`
/// counts them, an import added inside a function, which changes no declaration of its module.
/// The report's related location moves with the import, a package's `__init__` closes a cycle
/// through the parent package an import loads first, a module created turns a `from` import of
/// a name into an import of the submodule, which then closes a cycle, and a package binding the
/// name (no import changes) takes it back. A baseline entry of a group holding a group's
/// modules covers its report, in the editor as in `heki check`.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_import_cycles() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/a.py", "import pkg.base\nimport pkg.b\n".to_owned()),
        ("pkg/b.py", "import json\n".to_owned()),
        ("pkg/base.py", String::new()),
    ];
    let s = Session::start_with("lsp_oracle_import_cycles", CYCLES_CONFIG, files, false);
    let steps = [
        Step::new("a module imports another", Vec::new()).absent(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the other module imports it back",
            vec![save("pkg/b.py", "import json\nimport pkg.a\n")],
        )
        .present(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the cycle runs through a module sorting first, which another module imports",
            vec![
                Action::Create("pkg/_first.py", "import pkg.b\n".to_owned()),
                save("pkg/a.py", "import pkg.base\nimport pkg._first\n"),
            ],
        )
        .present(&[("pkg/a.py", "IMP101")])
        .absent(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the module sorting first is gone and the first module imports the other again",
            vec![
                Action::Delete("pkg/_first.py"),
                save("pkg/a.py", "import pkg.base\nimport pkg.b\n"),
            ],
        )
        .present(&[("pkg/b.py", "IMP101")])
        .absent(&[("pkg/a.py", "IMP101")]),
        Step::new(
            "the first module's import moves down a line",
            vec![save("pkg/a.py", "import pkg.base\n\nimport pkg.b\n")],
        )
        .present(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the first module imports the other only when a function runs",
            vec![save("pkg/a.py", "import pkg.base\n\n\ndef load():\n    import pkg.b\n")],
        )
        .absent(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the configuration counts the imports in functions",
            vec![Action::Configure(format!(
                "{CYCLES_CONFIG}\n[tool.heki.imports]\ncycle-edges = [\"body\", \"function\"]\n"
            ))],
        )
        .present(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the configuration counts only what runs while a module loads",
            vec![Action::Configure(CYCLES_CONFIG.to_owned())],
        )
        .absent(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the first module imports the other while it loads again",
            vec![save(
                "pkg/a.py",
                "import pkg.base\nimport pkg.b\n\n\ndef load():\n    pass\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP101")]),
        Step::new(
            "the module closing the cycle is deleted",
            vec![Action::Delete("pkg/b.py")],
        ),
        Step::new(
            "a module imports a module of a package",
            vec![
                Action::Create("app/__init__.py", String::new()),
                Action::Create("app/sub/__init__.py", String::new()),
                Action::Create("app/sub/leaf.py", String::new()),
                Action::Create("app/a.py", "import app.sub.leaf\n".to_owned()),
            ],
        )
        .absent(&[("app/sub/__init__.py", "IMP101")]),
        Step::new(
            "the package's __init__ imports the module back",
            vec![save("app/sub/__init__.py", "from app import a\n")],
        )
        .present(&[("app/sub/__init__.py", "IMP101")]),
        Step::new(
            "the module imports a name of its own package",
            vec![Action::Create("pkg/e.py", "from pkg import c\n".to_owned())],
        )
        .absent(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "a submodule of that name is created",
            vec![Action::Create("pkg/c.py", String::new())],
        )
        .absent(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "the submodule imports the module back",
            vec![save("pkg/c.py", "import pkg.e\n")],
        )
        .present(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "the package binds the name, which the from-import may take instead",
            vec![save("pkg/__init__.py", "c = None\n")],
        )
        .absent(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "the package binds nothing again",
            vec![save("pkg/__init__.py", "")],
        )
        .present(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "the submodule no longer imports the module",
            vec![save("pkg/c.py", "")],
        )
        .absent(&[("pkg/e.py", "IMP101")]),
        Step::new(
            "a module imports another only under TYPE_CHECKING, which imports it back",
            vec![
                Action::Create("pkg/f.py", TYPED_F.to_owned()),
                Action::Create("pkg/g.py", "import pkg.f\n".to_owned()),
            ],
        )
        .absent(&[("pkg/g.py", "IMP101")]),
        Step::new(
            "the import leaves TYPE_CHECKING",
            vec![save("pkg/f.py", &TYPED_F.replace("if TYPE_CHECKING:\n    ", ""))],
        )
        .present(&[("pkg/g.py", "IMP101")]),
        Step::new(
            "the configuration counts the imports in functions, and a module's function imports nothing",
            vec![
                Action::Configure(format!(
                    "{CYCLES_CONFIG}\n[tool.heki.imports]\ncycle-edges = [\"body\", \"function\"]\n"
                )),
                Action::Create("pkg/h.py", "def load():\n    pass\n".to_owned()),
                Action::Create("pkg/i.py", "import pkg.h\n".to_owned()),
            ],
        )
        .absent(&[("pkg/i.py", "IMP101")]),
        Step::new(
            "the function imports the module that imports its module",
            vec![save("pkg/h.py", "def load():\n    import pkg.i\n")],
        )
        .present(&[("pkg/i.py", "IMP101")]),
        Step::new(
            "a baseline records a group holding the two modules and one more",
            vec![
                Action::Write("heki-baseline.toml", group_baseline("pkg.h, pkg.i, pkg.j")),
                Action::Configure(format!(
                    "{}\n[tool.heki.imports]\ncycle-edges = [\"body\", \"function\"]\n",
                    CYCLES_CONFIG.replace(
                        "[tool.heki.lint]",
                        "[tool.heki]\nbaseline = \"heki-baseline.toml\"\n\n[tool.heki.lint]"
                    )
                )),
            ],
        )
        .absent(&[("pkg/i.py", "IMP101")]),
        Step::new(
            "the baseline's group lacks one of the two modules",
            vec![Action::Write("heki-baseline.toml", group_baseline("pkg.h, pkg.j"))],
        )
        .present(&[("pkg/i.py", "IMP101")]),
        Step::new(
            "a module imports a name its package binds, which the package's submodule imports",
            vec![
                Action::Create("rel/__init__.py", "b = 1\n".to_owned()),
                Action::Create("rel/a.py", "from rel import b\n".to_owned()),
                Action::Create("rel/b.py", "import rel.a\n".to_owned()),
            ],
        )
        .absent(&[("rel/b.py", "IMP101")]),
        Step::new(
            "the package stops binding the name: the import loads the submodule",
            vec![save("rel/__init__.py", "")],
        )
        .present(&[("rel/b.py", "IMP101")]),
        Step::new(
            "the package binds the name again",
            vec![save("rel/__init__.py", "b = 1\n")],
        )
        .absent(&[("rel/b.py", "IMP101")]),
        Step::new(
            "a package star-imports a module importing a compiled submodule, an import of which \
             another module makes while the package loads",
            vec![
                Action::Create(
                    "ext/__init__.py",
                    "from .a import VALUE\nfrom .b import *\n".to_owned(),
                ),
                Action::Create("ext/a.py", "from . import _speedups\n\nVALUE = 1\n".to_owned()),
                Action::Create("ext/b.py", STAR_IMPORTED_SPEEDUPS.to_owned()),
            ],
        )
        .absent(&[("ext/a.py", "IMP101")]),
        Step::new(
            "the star-imported module binds the name to another object: the import reads the package",
            vec![save("ext/b.py", &STAR_IMPORTED_SPEEDUPS.replace("from . import _speedups", "_speedups = None"))],
        )
        .present(&[("ext/a.py", "IMP101")]),
        Step::new(
            "the star-imported module imports the submodule again",
            vec![save("ext/b.py", STAR_IMPORTED_SPEEDUPS)],
        )
        .absent(&[("ext/a.py", "IMP101")]),
    ];
    run_steps(s, &steps);
}

/// A module whose `__all__` heki cannot read, binding `_speedups` by an import of the compiled
/// submodule of its package.
const STAR_IMPORTED_SPEEDUPS: &str =
    "from . import _speedups\n\n_names = []\n__all__ = _names + []\n";

const LAZY_LISTING_CONFIG: &str = "[project]\nname = \"t\"\nrequires-python = \">=3.12\"\n\n[tool.heki.lint]\nselect = [\"IMP105\", \"IMP106\"]\n";
const LAZY_HOOKS: &str = "def make_getattr(table):\n    def __getattr__(name):\n        if name in table:\n            return table[name]\n        raise AttributeError(name)\n\n    return __getattr__\n";
const LAZY_HOOKS_WARNING: &str = "import warnings\n\n\ndef make_getattr(table):\n    def __getattr__(name):\n        if name in table:\n            warnings.warn(name, DeprecationWarning, stacklevel=2)\n            return table[name]\n        raise AttributeError(name)\n\n    return __getattr__\n";
const LAZY_MADE: &str = "from pkg.hooks import make_getattr\n\n_VALUES = {\"VERSION\": \"1.0\"}\n__all__ = [\"VERSION\"]\n__getattr__ = make_getattr(_VALUES)\n";
const LAZY_TABLE: &str = "from importlib import import_module\n\n_LAZY = {\"Engine\": \"pkg.impl\"}\n__all__ = [\"Engine\"]\n\n\ndef __getattr__(name):\n    if name in _LAZY:\n        return getattr(import_module(_LAZY[name]), name)\n    raise AttributeError(name)\n";
const LAZY_TABLE_CACHED: &str = "from importlib import import_module\n\n_LAZY = {\"Engine\": \"pkg.impl\"}\n__all__ = [\"Engine\"]\n\n\ndef __getattr__(name):\n    if name not in _LAZY:\n        raise AttributeError(name)\n    value = getattr(import_module(_LAZY[name]), name)\n    globals()[name] = value\n    return value\n\n\ndef __dir__():\n    return sorted([*globals(), *_LAZY])\n";

/// `IMP105` and `IMP106` read what a module's `__getattr__` serves, which other modules decide:
/// the factory making the hook (`ModuleDecls::hook_factories`: a hook that may warn serves
/// names a listing leaves out on purpose), and a module changing the table of string values
/// the hook tests its name against (`ModuleDecls::key_tables`, `ProjectDecls::getattr_open`).
/// An edit of either moves the report of the lazy module, as does the lazy module's own hook
/// starting to cache what it serves beside a `__dir__` joining the namespace as a list.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_lazy_listings() {
    const MADE: &[(&str, &str)] = &[("pkg/made.py", "IMP106")];
    const TABLE: &[(&str, &str)] = &[("pkg/table.py", "IMP106")];
    const TWICE: &[(&str, &str)] = &[("pkg/table.py", "IMP105")];
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/impl.py", "class Engine:\n    pass\n".to_owned()),
        ("pkg/hooks.py", LAZY_HOOKS.to_owned()),
        ("pkg/made.py", LAZY_MADE.to_owned()),
        ("pkg/table.py", LAZY_TABLE.to_owned()),
    ];
    let s = Session::start_with(
        "lsp_oracle_lazy_listings",
        LAZY_LISTING_CONFIG,
        files,
        false,
    );
    let steps = [
        Step::new(
            "two lazy modules list names only their hooks serve",
            Vec::new(),
        )
        .present(MADE)
        .present(TABLE),
        Step::new(
            "the factory's hook warns",
            vec![save("pkg/hooks.py", LAZY_HOOKS_WARNING)],
        )
        .absent(MADE)
        .present(TABLE),
        Step::new(
            "the factory's hook no longer warns",
            vec![save("pkg/hooks.py", LAZY_HOOKS)],
        )
        .present(MADE),
        Step::new(
            "another module adds a key to the table the hook reads",
            vec![Action::Create(
                "pkg/patches.py",
                "from pkg import table\n\ntable._LAZY[\"Extra\"] = \"pkg.impl\"\n".to_owned(),
            )],
        )
        .absent(TABLE)
        .present(MADE),
        Step::new(
            "that module is gone",
            vec![Action::Delete("pkg/patches.py")],
        )
        .present(TABLE),
        Step::new(
            "the hook caches what it serves and a `__dir__` joins the namespace as a list",
            vec![save("pkg/table.py", LAZY_TABLE_CACHED)],
        )
        .present(TWICE)
        .absent(TABLE),
    ];
    run_steps(s, &steps);
}

const CUTS_CONFIG: &str = "[project]\nname = \"acme\"\ndependencies = []\n\n[project.optional-dependencies]\nplot = [\"matplotlib\"]\n\n[tool.heki.lint]\nselect = [\"IMP101\", \"IMP302\"]\n";

/// The help of `IMP101` and `IMP302` names the one import every cycle or every chain goes
/// through, which the imports of other modules decide: a second cycle, or a second chain, that
/// an edit of another module adds takes the name away, and the edit undone brings it back. So
/// do the reads of what the imports bind while the modules load, in the module and in another
/// one that takes the name from it.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_import_cuts() {
    let files = vec![
        ("acme/__init__.py", "from acme import api\n".to_owned()),
        ("acme/api.py", "from acme import viz\n".to_owned()),
        ("acme/viz.py", "import matplotlib\n".to_owned()),
        ("acme/ra.py", "import acme.rb\n".to_owned()),
        ("acme/rb.py", "import acme.rc\n".to_owned()),
        ("acme/rc.py", "import acme.ra\n".to_owned()),
    ];
    let s = Session::start_with("lsp_oracle_import_cuts", CUTS_CONFIG, files, false);
    let both = &[("acme/rc.py", "IMP101"), ("acme/viz.py", "IMP302")];
    let steps = [
        Step::new(
            "one import closes every cycle and carries every chain",
            Vec::new(),
        )
        .present(both),
        Step::new(
            "a module of the ring closes a second cycle through another module",
            vec![
                Action::Create("acme/rd.py", "import acme.rb\n".to_owned()),
                save("acme/rb.py", "import acme.rc\nimport acme.rd\n"),
            ],
        )
        .present(both),
        Step::new(
            "the package imports the module with the extra directly too",
            vec![save("acme/__init__.py", "from acme import api, viz\n")],
        )
        .present(both),
        Step::new(
            "the second cycle and the second chain are gone",
            vec![
                save("acme/rb.py", "import acme.rc\n"),
                save("acme/__init__.py", "from acme import api\n"),
            ],
        )
        .present(both),
        Step::new(
            "two modules of the ring read what their imports bind while they load",
            vec![
                save("acme/rb.py", "import acme.rc\n\nOWNER = acme.rc\n"),
                save("acme/rc.py", "import acme.ra\n\nOWNER = acme.ra\n"),
            ],
        )
        .present(both),
        Step::new(
            "the third module reads it while it loads too",
            vec![save("acme/ra.py", "import acme.rb\n\nOWNER = acme.rb\n")],
        )
        .present(both),
        Step::new(
            "the third module reads it only in a function",
            vec![save(
                "acme/ra.py",
                "import acme.rb\n\n\ndef owner():\n    return acme.rb\n",
            )],
        )
        .present(both),
        Step::new(
            "the third module takes a name of the second and reads it only in a function",
            vec![save(
                "acme/ra.py",
                "from acme.rb import OWNER\n\n\ndef owner():\n    return OWNER\n",
            )],
        )
        .present(both),
        Step::new(
            "another module takes that name from the third while it loads",
            vec![Action::Create(
                "acme/rx.py",
                "from acme.ra import OWNER\n\nCOPY = OWNER\n".to_owned(),
            )],
        )
        .present(both),
        Step::new(
            "it takes the name only in a function",
            vec![save(
                "acme/rx.py",
                "def owner():\n    from acme.ra import OWNER\n\n    return OWNER\n",
            )],
        )
        .present(both),
        Step::new(
            "it reads the name off the module while it loads",
            vec![save(
                "acme/rx.py",
                "import acme.ra\n\nCOPY = acme.ra.OWNER\n",
            )],
        )
        .present(both),
        Step::new(
            "the module that read the name is gone",
            vec![Action::Delete("acme/rx.py")],
        )
        .present(both),
    ];
    run_steps(s, &steps);
}

/// A baseline whose one entry records the `IMP101` group of the modules `target` lists.
/// The relays of [`completed_facts_files`], each in a module of its own.
const RELAYS: [&str; 4] = [
    "pkg/relay0.py",
    "pkg/relay1.py",
    "pkg/relay2.py",
    "pkg/relay3.py",
];

/// Relay `k` of [`completed_facts_files`]: it hands the function it is given on to relay
/// `k - 1` (the first calls and awaits it), and its dataclass stores a field it declares a type
/// for.
fn relay_module(k: usize) -> String {
    let (head, call, wait) = if k == 0 {
        (String::new(), "fn()".to_owned(), "await fn()".to_owned())
    } else {
        let j = k - 1;
        (
            format!("from pkg.relay{j} import relay{j}, wait{j}\n"),
            format!("relay{j}(fn)"),
            format!("await wait{j}(fn)"),
        )
    };
    format!(
        "from dataclasses import dataclass\nfrom typing import Callable\n{head}\n\n\
         def relay{k}(fn):\n    return {call}\n\n\n\
         async def wait{k}(fn):\n    return {wait}\n\n\n\
         @dataclass\nclass Holder{k}:\n    name: str\n    hook: Callable[[], None]\n\n    \
         def rename(self, name: str) -> None:\n        self.name = name\n"
    )
}

const RELAY_DEFS: &str = "import time\n\n\ndef blocking():\n    time.sleep(1)\n";
const RELAY_USE: &str = "from pkg.relay3 import relay3\nfrom pkg.relay_defs import blocking\n\n\nasync def use():\n    relay3(blocking)\n";

/// A project whose declarations completion adds to what pass 1 of each module's text holds: a
/// function handing the function it is given on through the relays of other modules calls and
/// awaits it (`FunctionDecl::calls_params`, `awaits_params`), and a dataclass stores a field it
/// declares a type for (`ClassDecl::annotated_stores`).
fn completed_facts_files() -> Vec<(&'static str, String)> {
    let mut files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/relay_defs.py", RELAY_DEFS.to_owned()),
        ("pkg/relay_use.py", RELAY_USE.to_owned()),
    ];
    files.extend(
        RELAYS
            .iter()
            .enumerate()
            .map(|(k, rel)| (*rel, relay_module(k))),
    );
    files
}

/// Start the server over `files` with `config`, wait for its index, then open every Python file
/// with its text and a comment line after it, one at a time: each is the first analysis of the
/// file after the load, of a text that means the same, which changes nothing (Early Cutoff), not
/// even the module's pass-1 declarations, which an edit computes from the text as the load does
/// (the server only checks a document opened with the text the load analyzed). Returns what
/// did change.
fn first_edits_after_load(name: &str, config: &str, files: &[(&str, String)]) -> Vec<String> {
    let p = Project::new(name);
    p.write("pyproject.toml", config);
    for (rel, text) in files {
        p.write(rel, text);
    }
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    let mut before = lsp.settle();
    let mut out = Vec::new();
    let python = files
        .iter()
        .filter(|(rel, _)| rel.ends_with(".py") || rel.ends_with(".pyi"));
    for (n, (rel, text)) in python.enumerate() {
        lsp.open(
            &format!("{}/{rel}", uri(&p.dir)),
            &format!("{text}\n# opened\n"),
        );
        lsp.opened(n + 1);
        let after = lsp.settle();
        let edited = before["edited_reanalyses"].as_u64().unwrap() + 1;
        if after["edited_reanalyses"] != edited
            || after["last_summary_changed"] != false
            || after["last_decls_changed"] != false
            || after["last_structure_changed"] != false
            || after["dependent_reanalyses"] != before["dependent_reanalyses"]
        {
            out.push(format!(
                "{rel}: the first analysis of its unchanged text after the load changed something: stats before {before}, after {after}"
            ));
        }
        before = after;
    }
    lsp.stop(true);
    out
}

#[test]
fn first_edits_after_load_change_nothing_in_a_generated_project() {
    let files = completed_facts_files();
    let failures = first_edits_after_load("lsp_oracle_first_edits_generated", CONFIG, &files);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn first_edits_after_load_change_nothing_in_the_initial_files() {
    let files = initial_files();
    let failures = first_edits_after_load("lsp_oracle_first_edits_initial", CONFIG, &files);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn first_edits_after_load_change_nothing_in_the_edge_files() {
    let files = edge_files();
    let failures = first_edits_after_load("lsp_oracle_first_edits_edge", EDGE_CONFIG, &files);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A relay loaded with the declarations completion adds stops handing the function on and
/// hands it on again, and its dataclass stops and starts storing its field: the edits complete
/// the modules against pass 1 of the other modules' texts, as `heki check` does.
fn steps_completed_facts() -> Vec<Step> {
    const RELAYED: &[(&str, &str)] = &[("pkg/relay_use.py", "EFF101")];
    let kept = relay_module(2).replace("return relay1(fn)", "KEPT.append(fn)");
    let unstored = relay_module(2).replace("self.name = name", "print(name)");
    let awaited = relay_module(2).replace(
        "    return await wait1(fn)",
        "    await fn()\n    return await wait1(fn)",
    );
    vec![
        Step::new(
            "a loaded relay keeps the function instead of handing it on",
            vec![save(RELAYS[2], &format!("KEPT = []\n{kept}"))],
        )
        .absent(RELAYED),
        Step::new(
            "the relay hands the function on again",
            vec![save(RELAYS[2], &relay_module(2))],
        )
        .present(RELAYED),
        Step::new(
            "the relay also awaits the function itself, which its completion already holds",
            vec![save(RELAYS[2], &awaited)],
        )
        .present(RELAYED),
        Step::new(
            "the relay leaves the awaiting to the next one again",
            vec![save(RELAYS[2], &relay_module(2))],
        )
        .present(RELAYED),
        Step::new(
            "the relay's dataclass stops storing its field",
            vec![save(RELAYS[2], &unstored)],
        ),
        Step::new(
            "the dataclass stores its field again",
            vec![save(RELAYS[2], &relay_module(2))],
        ),
    ]
}

#[test]
fn lsp_diagnostics_equal_a_full_check_through_edits_of_completed_declarations() {
    let s = Session::start_with(
        "lsp_oracle_completed_facts",
        CONFIG,
        completed_facts_files(),
        false,
    );
    run_steps(s, &steps_completed_facts());
}

const FAN_BASE: &str = "pkg/fan/base.py";
const FAN_USER: &str = "pkg/fan/user0.py";

/// The module the users of [`fan_files`] import, with `helper` running `helper_body`, the
/// method they call named `method`, and `fields` set in `__init__` after `items`.
fn fan_base(helper_body: &str, method: &str, fields: &str) -> String {
    format!(
        "import time\n\n\nclass Base:\n    def __init__(self) -> None:\n        \
         self.items: list[int] = []\n{fields}\n    def {method}(self, item: int) -> None:\n        \
         self.items.append(item)\n\n\ndef helper() -> None:\n    {helper_body}\n"
    )
}

/// A module twenty modules import: each calls its function and its method from a function, a
/// coroutine in every second one (ten reports of one blocking call stay below the grouping of
/// `heki check`, which the server does per file), and every fourth also subclasses its class,
/// so an edit of it re-analyzes them all, side by side where they do not read each other's
/// results.
fn fan_files() -> Vec<(&'static str, String)> {
    let mut files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/fan/__init__.py", String::new()),
        (FAN_BASE, fan_base("pass", "add", "")),
    ];
    for k in 0..20 {
        let rel: &'static str = Box::leak(format!("pkg/fan/user{k}.py").into_boxed_str());
        let def = if k % 2 == 0 { "async def" } else { "def" };
        let mut text = format!(
            "from pkg.fan.base import Base, helper\n\n\n{def} run{k}(b: Base) -> None:\n    \
             helper()\n    b.add({k})\n"
        );
        if k % 4 == 0 {
            text.push_str(&format!(
                "\n\nclass User{k}(Base):\n    def extra(self) -> None:\n        self.add({k})\n"
            ));
        }
        files.push((rel, text));
    }
    files
}

/// Edits of the module every file of [`fan_files`] imports: one that changes none of their
/// results, one that changes their summaries through the function they call, one that changes
/// what their calls resolve to, and one that changes the declarations of the subclasses.
fn steps_fan() -> Vec<Step> {
    const BLOCKING: &[(&str, &str)] = &[(FAN_USER, "EFF101")];
    let blocks = "time.sleep(1)";
    let field = "        self.count = 0\n";
    vec![
        Step::new(
            "the imported module gains a function nothing calls",
            vec![save(
                FAN_BASE,
                &format!(
                    "{}\n\ndef spare() -> None:\n    pass\n",
                    fan_base("pass", "add", "")
                ),
            )],
        )
        .absent(BLOCKING),
        Step::new(
            "the function every coroutine calls blocks",
            vec![save(FAN_BASE, &fan_base(blocks, "add", ""))],
        )
        .present(BLOCKING),
        Step::new(
            "the method every module calls is renamed",
            vec![save(FAN_BASE, &fan_base(blocks, "push", ""))],
        )
        .present(BLOCKING),
        Step::new(
            "the class gains a field its subclasses inherit",
            vec![save(FAN_BASE, &fan_base(blocks, "push", field))],
        )
        .present(BLOCKING),
        Step::new(
            "the imported module is back to its first text",
            vec![save(FAN_BASE, &fan_base("pass", "add", ""))],
        )
        .absent(BLOCKING),
    ]
}

#[test]
fn lsp_diagnostics_equal_a_full_check_through_edits_of_a_module_many_import() {
    let s = Session::start_with("lsp_oracle_fan", CONFIG, fan_files(), false);
    run_steps(s, &steps_fan());
}

/// The re-analyses an edit queues, side by side or one at a time, publish the same: the server
/// on one thread and twice on four gives the same diagnostics after each step, the files the
/// edit affects in the same order, and the edited module as often. The edited module's place
/// among them is not compared: its delayed change is analyzed when its debounce ends, before or
/// after the save's analysis of what it affects, whichever the time between the two
/// notifications makes it (docs/lsp.md, "When the server re-analyzes").
#[test]
fn edits_of_a_module_many_import_publish_the_same_on_one_thread_and_on_four() {
    let run = |name: &str, threads: &str| {
        let mut s = Session::start_threads(name, CONFIG, fan_files(), threads);
        let mut published_after = Vec::new();
        for step in steps_fan() {
            s.lsp.settle();
            let first = s.lsp.publications.len();
            for action in &step.actions {
                s.apply(action);
            }
            s.lsp.settle();
            let (edited, affected): (Vec<String>, Vec<String>) = s.lsp.publications[first..]
                .iter()
                .map(|u| u.strip_prefix(s.root.as_str()).unwrap().to_owned())
                .partition(|file| file == FAN_BASE);
            published_after.push((
                step.name,
                edited.len(),
                affected,
                published(&s.lsp, &s.root),
            ));
        }
        s.lsp.stop(true);
        published_after
    };
    let one = run("lsp_oracle_fan_one_thread", "1");
    let four = run("lsp_oracle_fan_four_threads", "4");
    let again = run("lsp_oracle_fan_four_threads_again", "4");
    assert_eq!(one, four);
    assert_eq!(four, again);
}

fn group_baseline(target: &str) -> String {
    format!(
        "version = 2\n\n[[entries]]\nrule_code = \"IMP101\"\ntarget = \"{target}\"\ncount = 1\n"
    )
}

// ------------------------------------------------------------------ circular imports that fail

const FAILURES_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP102\"]\n";
const FAILING_A: &str = "import pkg.b\n\n\ndef helper_a():\n    return 1\n";

/// `IMP102` reads the imports and the order of the module bodies of every module: an edit of one
/// module adds or removes the report in another. Binding the name before the import, a handler
/// of any import error around the failing import or around the import that leads to it,
/// another module storing the name, and a function that may load the cycle called before the
/// import each take the report away, and undoing them brings it back. A handler of a missing
/// module takes nothing of it, and neither does a switch of every import to a lazy one, which
/// leaves the report's premise "No dynamic loading" open. An import by the package of a module
/// the project's files lack leaves "Nothing else loads the cycle" open until the file appears,
/// or until the package imports the cycle first: each edit checks the report's file again.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_circular_imports() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/a.py", FAILING_A.to_owned()),
        ("pkg/b.py", "import json\n".to_owned()),
    ];
    let s = Session::start_with("lsp_oracle_circular_imports", FAILURES_CONFIG, files, false);
    let steps = [
        Step::new("a module imports another", Vec::new()).absent(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the other module imports a name of the first, which binds it after its import",
            vec![save("pkg/b.py", "from pkg.a import helper_a\n")],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the first module binds the name before its import",
            vec![save(
                "pkg/a.py",
                "def helper_a():\n    return 1\n\n\nimport pkg.b\n",
            )],
        )
        .absent(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the first module binds the name after its import again",
            vec![save("pkg/a.py", FAILING_A)],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "a handler takes the error",
            vec![save(
                "pkg/b.py",
                "try:\n    from pkg.a import helper_a\nexcept ImportError:\n    helper_a = None\n",
            )],
        )
        .absent(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the handler takes only a missing module",
            vec![save(
                "pkg/b.py",
                "try:\n    from pkg.a import helper_a\nexcept ModuleNotFoundError:\n    helper_a = None\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the handler goes",
            vec![save("pkg/b.py", "from pkg.a import helper_a\n")],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the first module imports the other under a handler of a missing module",
            vec![save(
                "pkg/a.py",
                "try:\n    import pkg.b\nexcept ModuleNotFoundError:\n    pass\n\n\ndef helper_a():\n    return 1\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "its handler takes any import error",
            vec![save(
                "pkg/a.py",
                "try:\n    import pkg.b\nexcept ImportError:\n    pass\n\n\ndef helper_a():\n    return 1\n",
            )],
        )
        .absent(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the first module imports the other plainly again",
            vec![save("pkg/a.py", FAILING_A)],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "another module stores the name into the first",
            vec![Action::Create(
                "pkg/c.py",
                "import pkg.a\n\n\ndef install():\n    pkg.a.helper_a = len\n".to_owned(),
            )],
        )
        .absent(&[("pkg/b.py", "IMP102")]),
        Step::new("that module is deleted", vec![Action::Delete("pkg/c.py")])
            .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the first module calls a function before its import",
            vec![
                Action::Create("pkg/loader.py", "def load():\n    pass\n".to_owned()),
                save(
                    "pkg/a.py",
                    &format!("from pkg.loader import load\n\nload()\n{FAILING_A}"),
                ),
            ],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the function imports a module of the cycle",
            vec![save("pkg/loader.py", "def load():\n    import pkg.b\n")],
        )
        .absent(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the function imports nothing again",
            vec![save("pkg/loader.py", "def load():\n    pass\n")],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the function stores an entry of `sys.modules`",
            vec![save(
                "pkg/loader.py",
                "import sys\n\n\ndef load(module):\n    sys.modules[\"pkg.b\"] = module\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the function changes nothing again",
            vec![save("pkg/loader.py", "def load():\n    pass\n")],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the package switches every import to a lazy one",
            vec![save(
                "pkg/__init__.py",
                "import sys\n\nsys.set_lazy_imports(\"all\")\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP102")]),
        Step::new("the switch goes", vec![save("pkg/__init__.py", "")])
            .present(&[("pkg/b.py", "IMP102")]),
        Step::new(
            "the package imports a module the project's files lack",
            vec![save("pkg/__init__.py", "from pkg import _speedups\n")],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_PACKAGE_CODE, UNSEEN_MODULE])
        .checks_again(&["pkg/b.py"]),
        Step::new(
            "the module's file appears",
            vec![Action::Create("pkg/_speedups.py", "FAST = 1\n".to_owned())],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_PACKAGE_CODE])
        .checks_again(&["pkg/b.py"]),
        Step::new(
            "the module's file is deleted",
            vec![Action::Delete("pkg/_speedups.py")],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_PACKAGE_CODE, UNSEEN_MODULE])
        .checks_again(&["pkg/b.py"]),
        Step::new(
            "the package imports the cycle first, whose import fails before the other",
            vec![save(
                "pkg/__init__.py",
                "import pkg.a\nfrom pkg import _speedups\n",
            )],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_PACKAGE_CODE])
        .checks_again(&["pkg/b.py"]),
        Step::new(
            "the package imports nothing again",
            vec![save("pkg/__init__.py", "")],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_PACKAGE_CODE]),
    ];
    run_steps(s, &steps);
}

const NOT_PACKAGE_CODE: &str = "Installed names: not-package-code";
const UNSEEN_MODULE: &str = "Nothing else loads the cycle: unseen-module";
const NOT_SPELLED: &str = "Spelled names: not-spelled";

/// In a project without packaging metadata, `IMP102` takes the names of the modules from the
/// project's own imports: an absolute import of the package in another file fixes them, and an
/// import of one of its modules by a shorter name gives the file a second one. Each edit checks
/// the report's file again.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_application_module_names() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        (
            "pkg/a.py",
            "from .b import helper_b\n\n\ndef helper_a():\n    return 1\n".to_owned(),
        ),
        (
            "pkg/b.py",
            "def helper_b():\n    return 2\n\n\nfrom .a import helper_a\n".to_owned(),
        ),
    ];
    let config = "[tool.heki.lint]\nselect = [\"IMP102\"]\n";
    let s = Session::start_with("lsp_oracle_application_names", config, files, false);
    let steps = [
        Step::new(
            "the package's modules import each other by relative names",
            Vec::new(),
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_SPELLED]),
        Step::new(
            "a script imports the package by its name",
            vec![Action::Create("main.py", "from pkg import a\n".to_owned())],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[])
        .checks_again(&["pkg/b.py"]),
        Step::new(
            "a script in the package imports a neighbour by its short name",
            vec![Action::Create("pkg/run.py", "import b\n".to_owned())],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_SPELLED])
        .checks_again(&["pkg/b.py"]),
        Step::new("that script is deleted", vec![Action::Delete("pkg/run.py")])
            .present(&[("pkg/b.py", "IMP102")])
            .leaves_open("pkg/b.py", &[])
            .checks_again(&["pkg/b.py"]),
        Step::new(
            "the script importing the package is deleted",
            vec![Action::Delete("main.py")],
        )
        .present(&[("pkg/b.py", "IMP102")])
        .leaves_open("pkg/b.py", &[NOT_SPELLED])
        .checks_again(&["pkg/b.py"]),
    ];
    run_steps(s, &steps);
}

// --------------------------------------------- development code and dependencies at import time

const DEPENDENCIES_CONFIG: &str = "[project]\nname = \"pkg\"\ndependencies = [\"httpx\"]\n\n[project.optional-dependencies]\nredis = [\"redis\"]\ntest = [\"pytest\"]\n\n[tool.heki.lint]\nselect = [\"IMP104\", \"IMP302\"]\n";

/// `IMP302` reads what the base module loads, through every module's imports: an
/// edit of the package's `__init__` adds or removes the report in the module it loads, also
/// through a module that is no package code, and a handler around that import that takes the
/// missing module, or raises an install hint for it, takes it away; one of every exception
/// that raises it again does not.
/// The declarations decide them: moving a distribution into
/// the dependencies, or `module-distributions` naming another one, takes the report away, and
/// dependencies the build backend computes take every report away.
/// `IMP104` follows the module an import names, which a deleted file no longer is, and keeps
/// its report when the package switches every import to a lazy one, which leaves its premise
/// "No dynamic loading" open. That premise reads every module of the package: a switch in a
/// module nothing imports checks the report's file again. The build decides which modules
/// ship: with `namespaces = false`, setuptools finds `tests` only while it has an
/// `__init__.py`, Hatch ships the `packages` it lists, and Flit the module it names. Without its
/// `__init__.py`, `tests` is a namespace package, and `from tests import factories` loads the
/// test module while it is there.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_dependencies_at_import_time() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/cache.py", "import redis\n".to_owned()),
        ("pkg/clock.py", "import json\n".to_owned()),
        ("helpers.py", "import pytest\n".to_owned()),
        ("tests/__init__.py", String::new()),
        ("tests/factories.py", String::new()),
    ];
    let s = Session::start_with(
        "lsp_oracle_import_dependencies",
        DEPENDENCIES_CONFIG,
        files,
        false,
    );
    let steps = [
        Step::new("no base module loads the extra's module", Vec::new())
            .absent(&[("pkg/cache.py", "IMP302"), ("helpers.py", "IMP302")]),
        Step::new(
            "the package imports it",
            vec![save("pkg/__init__.py", "from pkg import cache, clock\n")],
        )
        .present(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "a handler takes its error",
            vec![save(
                "pkg/__init__.py",
                "try:\n    from pkg import cache\nexcept ImportError:\n    cache = None\n",
            )],
        )
        .absent(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the handler takes only a missing module",
            vec![save(
                "pkg/__init__.py",
                "try:\n    from pkg import cache\nexcept ModuleNotFoundError:\n    cache = None\n",
            )],
        )
        .absent(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the handler raises an install hint",
            vec![save(
                "pkg/__init__.py",
                "try:\n    from pkg import cache\nexcept ModuleNotFoundError as e:\n    raise ImportError(\"pip install pkg[redis]\") from e\n",
            )],
        )
        .absent(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "a handler of every exception raises it again",
            vec![save(
                "pkg/__init__.py",
                "try:\n    from pkg import cache\nexcept Exception:\n    raise\n",
            )],
        )
        .present(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the handler gives a fallback again",
            vec![save(
                "pkg/__init__.py",
                "try:\n    from pkg import cache\nexcept ModuleNotFoundError:\n    cache = None\n",
            )],
        )
        .absent(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the handler goes",
            vec![save("pkg/__init__.py", "from pkg import cache, clock\n")],
        )
        .present(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "a package module imports another extra's distribution",
            vec![save("pkg/clock.py", "import pytest\n")],
        )
        .present(&[("pkg/clock.py", "IMP302")]),
        Step::new(
            "the dependency is declared",
            vec![Action::Configure(
                DEPENDENCIES_CONFIG.replace("[\"httpx\"]", "[\"httpx\", \"pytest\"]"),
            )],
        )
        .absent(&[("pkg/clock.py", "IMP302")]),
        Step::new(
            "it is only in the extra again",
            vec![Action::Configure(DEPENDENCIES_CONFIG.to_owned())],
        )
        .present(&[("pkg/clock.py", "IMP302")]),
        Step::new(
            "the package loads a module that is no package code",
            vec![save(
                "pkg/__init__.py",
                "from pkg import cache, clock\nimport helpers\n",
            )],
        )
        .present(&[("helpers.py", "IMP302"), ("pkg/cache.py", "IMP302")]),
        Step::new(
            "it no longer does",
            vec![save("pkg/__init__.py", "from pkg import cache, clock\n")],
        )
        .absent(&[("helpers.py", "IMP302")]),
        Step::new(
            "the user's map names a dependency for the extra's module",
            vec![Action::Configure(format!(
                "{DEPENDENCIES_CONFIG}\n[tool.heki.imports]\nmodule-distributions = {{ redis = [\"httpx\"] }}\n"
            ))],
        )
        .absent(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the map goes",
            vec![Action::Configure(DEPENDENCIES_CONFIG.to_owned())],
        )
        .present(&[("pkg/cache.py", "IMP302")]),
        Step::new(
            "the build backend computes the dependencies",
            vec![Action::Configure(DEPENDENCIES_CONFIG.replace(
                "dependencies = [\"httpx\"]",
                "dynamic = [\"dependencies\"]",
            ))],
        )
        .absent(&[("pkg/cache.py", "IMP302"), ("pkg/clock.py", "IMP302")]),
        Step::new(
            "they are listed again",
            vec![Action::Configure(DEPENDENCIES_CONFIG.to_owned())],
        )
        .present(&[("pkg/cache.py", "IMP302"), ("pkg/clock.py", "IMP302")]),
        Step::new(
            "a package module imports test code",
            vec![save("pkg/clock.py", "import tests.factories\n")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the test module is deleted",
            vec![Action::Delete("tests/factories.py")],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "it is back",
            vec![Action::Create("tests/factories.py", String::new())],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "a setup script appears at the root and may ship any file",
            vec![Action::Write("setup.py", "from setuptools import setup\n\nsetup()\n".to_owned())],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the setup script is deleted",
            vec![Action::Delete("setup.py")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the package switches every import to a lazy one",
            vec![save(
                "pkg/__init__.py",
                "import sys\n\nsys.set_lazy_imports(\"all\")\nfrom pkg import cache, clock\n",
            )],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the switch goes",
            vec![save("pkg/__init__.py", "from pkg import cache, clock\n")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "a package module nothing imports appears",
            vec![Action::Create("pkg/modes.py", "import sys\n".to_owned())],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "it switches every import to a lazy one",
            vec![save(
                "pkg/modes.py",
                "import sys\n\nsys.set_lazy_imports(\"all\")\n",
            )],
        )
        .present(&[("pkg/clock.py", "IMP104")])
        .checks_again(&["pkg/clock.py"]),
        Step::new(
            "its switch goes",
            vec![save("pkg/modes.py", "import sys\n")],
        )
        .present(&[("pkg/clock.py", "IMP104")])
        .checks_again(&["pkg/clock.py"]),
        Step::new(
            "setuptools finds the packages, `tests` by its `__init__.py`",
            vec![Action::Configure(format!(
                "{DEPENDENCIES_CONFIG}\n[tool.setuptools.packages.find]\nnamespaces = false\n"
            ))],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the `__init__.py` of `tests` is deleted",
            vec![Action::Delete("tests/__init__.py")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "it is back",
            vec![Action::Create("tests/__init__.py", String::new())],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "Hatch builds the package and `tests`",
            vec![Action::Configure(dependencies_built_by(
                "hatchling.build",
                "[tool.hatch.build]\npackages = [\"pkg\", \"tests\"]\n",
            ))],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "Hatch's packages leave `tests` out",
            vec![Action::Configure(dependencies_built_by(
                "hatchling.build",
                "[tool.hatch.build]\npackages = [\"pkg\"]\n",
            ))],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "Flit builds a project named apart from its package",
            vec![Action::Configure(
                dependencies_built_by("flit_core.buildapi", "").replace(PKG_NAME, ACME_NAME),
            )],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "Flit's module names the package",
            vec![Action::Configure(
                dependencies_built_by(
                    "flit_core.buildapi",
                    "[tool.flit.module]\nname = \"pkg\"\n",
                )
                .replace(PKG_NAME, ACME_NAME),
            )],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the first configuration is back",
            vec![Action::Configure(DEPENDENCIES_CONFIG.to_owned())],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the package module imports the test module from `tests`",
            vec![save("pkg/clock.py", "from tests import factories\n")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the `__init__.py` of `tests` is deleted, which leaves a namespace package",
            vec![Action::Delete("tests/__init__.py")],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "the test module is deleted from the namespace package",
            vec![Action::Delete("tests/factories.py")],
        )
        .absent(&[("pkg/clock.py", "IMP104")]),
        Step::new(
            "it is back",
            vec![Action::Create("tests/factories.py", String::new())],
        )
        .present(&[("pkg/clock.py", "IMP104")]),
    ];
    run_steps(s, &steps);
}

const PKG_NAME: &str = "name = \"pkg\"\ndependencies";
const ACME_NAME: &str = "name = \"acme\"\ndependencies";

/// [`DEPENDENCIES_CONFIG`] for the build backend `backend`, with its `settings`.
fn dependencies_built_by(backend: &str, settings: &str) -> String {
    format!(
        "{DEPENDENCIES_CONFIG}\n[build-system]\nrequires = [\"backend\"]\nbuild-backend = \"{backend}\"\n{settings}"
    )
}

// ---------------------------------------------- what contracts cannot attribute across modules

// What a strict contract reports from another module's facts: an effect boundary the call
// heki cannot resolve in a helper of another file (`OptInTables::blind_spots`), and a call
// owner a helper another file hands on as a value (`FileSummary::reference_sites`).
const STRICT_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\", \"MUT204\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"checks\"\nscopes = [\"pkg.checks.*\"]\nforbid-writes = [\"Field.required\"]\nallow-writes = []\nunresolved = \"report\"\n\n[[tool.heki.call-owners]]\nname = \"settles\"\ntargets = [\"Store.require\"]\nallowed-callers = [\"pkg.passes.settle\"]\nunresolved = \"report\"\n";
const STRICT_MODEL: &str = "class Field:\n    def __init__(self):\n        self.required = False\n\n\nclass Store:\n    def require(self, field: Field):\n        field.required = True\n";
const STRICT_HELPER: &str =
    "from pkg.model import Field\n\n\ndef call(run, field: Field):\n    pass\n";
const STRICT_CHECKS: &str = "from pkg import helper\nfrom pkg.model import Field\n\n\ndef check(run, field: Field):\n    helper.call(run, field)\n";
const STRICT_PASSES: &str = "from pkg.model import Field, Store\n\n\ndef _require(store: Store, field: Field):\n    store.require(field)\n\n\ndef settle(store: Store, field: Field):\n    _require(store, field)\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_through_what_contracts_cannot_attribute() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", STRICT_MODEL.to_owned()),
        ("pkg/helper.py", STRICT_HELPER.to_owned()),
        ("pkg/checks.py", STRICT_CHECKS.to_owned()),
        ("pkg/passes.py", STRICT_PASSES.to_owned()),
    ];
    let s = Session::start_with("lsp_oracle_strict", STRICT_CONFIG, files, false);
    let steps = [
        Step::new("initial index", Vec::new())
            .absent(&[("pkg/checks.py", "EFF201"), ("pkg/passes.py", "MUT204")]),
        Step::new(
            "the helper calls what it is handed",
            vec![save(
                "pkg/helper.py",
                &STRICT_HELPER.replace("    pass", "    run(field)"),
            )],
        )
        .present(&[("pkg/checks.py", "EFF201")]),
        Step::new(
            "the helper calls nothing again",
            vec![save("pkg/helper.py", STRICT_HELPER)],
        )
        .absent(&[("pkg/checks.py", "EFF201")]),
        Step::new(
            "another module keeps the private helper in a list",
            vec![Action::Create(
                "pkg/registry.py",
                "from pkg.passes import _require\n\nHANDLERS = [_require]\n".to_owned(),
            )],
        )
        .present(&[("pkg/passes.py", "MUT204")]),
        Step::new(
            "that module is deleted",
            vec![Action::Delete("pkg/registry.py")],
        )
        .absent(&[("pkg/passes.py", "MUT204")]),
        Step::new(
            "a check constructs a field that names its attribute at run time",
            vec![
                save("pkg/model.py", &strict_model("self")),
                save("pkg/checks.py", &format!("{STRICT_CHECKS}{STRICT_BUILD}")),
            ],
        )
        .absent(&[("pkg/checks.py", "EFF201")]),
        Step::new(
            "the initializer writes an object it is handed",
            vec![save("pkg/model.py", &strict_model("source"))],
        )
        .present(&[("pkg/checks.py", "EFF201")]),
        Step::new(
            "the initializer writes its own instance again",
            vec![save("pkg/model.py", &strict_model("self"))],
        )
        .absent(&[("pkg/checks.py", "EFF201")]),
    ];
    run_steps(s, &steps);
}

const STRICT_BUILD: &str = "\n\ndef build():\n    return Field()\n";

/// [`STRICT_MODEL`] with an initializer writing an attribute named at run time on `written`.
fn strict_model(written: &str) -> String {
    STRICT_MODEL.replace(
        "    def __init__(self):\n        self.required = False\n",
        &format!(
            "    def __init__(self, name=\"required\", source=None):\n        setattr({written}, name, False)\n"
        ),
    )
}

// ------------------------------------------------ builders of a library base class (session)

// A class call target, met by `model_construct` / `model_validate` calls on a model of another
// module: whether the call builds the class comes from the class's bases there (the catalog's
// `builds_receiver` of `pydantic.BaseModel`'s methods) and from a method a project base may
// define over them.
const BUILDERS_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"maps\"\ntargets = [\"pkg.models.DataType\"]\n";
const BUILDERS_MODEL: &str =
    "from pydantic import BaseModel\n\n\nclass DataType(BaseModel):\n    is_dict: bool = False\n";
const BUILDERS_PLAIN: &str = "class DataType:\n    is_dict: bool = False\n";
const BUILDERS_BASE: &str =
    "from pydantic import BaseModel\n\n\nclass Base(BaseModel):\n    pass\n";
const BUILDERS_OWN: &str = "from pydantic import BaseModel\n\n\nclass Base(BaseModel):\n    @classmethod\n    def model_construct(cls, **values):\n        return None\n\n    @classmethod\n    def model_validate(cls, obj):\n        return None\n";
const BUILDERS_ON_BASE: &str =
    "from pkg.base import Base\n\n\nclass DataType(Base):\n    is_dict: bool = False\n";
const BUILDERS_USE: &str = "from pkg.models import DataType\n\n\ndef construct():\n    return DataType.model_construct(is_dict=True)\n\n\ndef validate():\n    return DataType.model_validate({\"is_dict\": True})\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_through_builders_of_a_library_base() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/models.py", BUILDERS_MODEL.to_owned()),
        ("pkg/base.py", BUILDERS_BASE.to_owned()),
        ("pkg/use.py", BUILDERS_USE.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_builders", BUILDERS_CONFIG, files, false);
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT204")];
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "the class no longer derives from the model base: its builders are unknown",
            vec![save("pkg/models.py", BUILDERS_PLAIN)],
        )
        .absent(reported),
        Step::new(
            "it derives from a project base deriving from the model base",
            vec![save("pkg/models.py", BUILDERS_ON_BASE)],
        )
        .present(reported),
        Step::new(
            "the project base defines the builders over the library's",
            vec![save("pkg/base.py", BUILDERS_OWN)],
        )
        .absent(reported),
        Step::new(
            "it inherits the library's again",
            vec![save("pkg/base.py", BUILDERS_BASE)],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------- accesses through protocols a contract names

const PROTOCOL_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT203"]

[[tool.heki.write-owners]]
name = "writes"
targets = ["pkg.base.Parser._*"]
forbidden-writers = ["pkg.render"]
allowed-protocols = ["*Host"]

[[tool.heki.read-owners]]
name = "reads"
targets = ["pkg.base.Parser._*"]
forbidden-readers = ["pkg.render"]
allowed-protocols = ["*Host"]
"#;

const PROTOCOL_BASE: &str = "class Parser:\n    def __init__(self) -> None:\n        self._graph_builder = None\n        self._flag = False\n";
const PROTOCOL_HOST: &str = "from typing import Protocol\n\n\nclass RenderHost(Protocol):\n    _graph_builder: object\n    _flag: bool\n";
const PROTOCOL_RENDER: &str = "from pkg.host import RenderHost\n\n\ndef mark(parser: RenderHost) -> None:\n    parser._graph_builder = None\n\n\ndef peek(parser: RenderHost) -> object:\n    return parser._graph_builder\n";

/// `allowed-protocols` with the protocol in another module than the accesses through it: whether
/// it declares the member decides for the write (`TypedFieldWriteSite::protocol`) and the read,
/// as the protocol drops the declaration and declares it again.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_protocols_a_contract_names() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/base.py", PROTOCOL_BASE.to_owned()),
        ("pkg/host.py", PROTOCOL_HOST.to_owned()),
        ("pkg/render.py", PROTOCOL_RENDER.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_allowed_protocols",
        PROTOCOL_CONFIG,
        files,
        false,
    );
    let reported: &[(&str, &str)] = &[("pkg/render.py", "MUT201"), ("pkg/render.py", "MUT203")];
    let steps = [
        Step::new("initial index", Vec::new()).absent(reported),
        Step::new(
            "the protocol stops declaring the member",
            vec![save(
                "pkg/host.py",
                &PROTOCOL_HOST.replace("    _graph_builder: object\n", ""),
            )],
        )
        .present(reported),
        Step::new(
            "the protocol declares it again",
            vec![save("pkg/host.py", PROTOCOL_HOST)],
        )
        .absent(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------ targets reached through the protocols they implement

const IMPLEMENTED_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204"]

[[tool.heki.call-owners]]
name = "build"
targets = ["pkg.impl.Impl.build"]
allowed-callers = ["pkg.impl"]

[[tool.heki.read-owners]]
name = "table"
targets = ["pkg.impl.Impl.table"]
allowed-readers = ["pkg.impl"]
"#;

const IMPLEMENTED_HOST: &str = "from typing import Protocol\n\n\nclass Host(Protocol):\n    table: dict\n\n    def build(self) -> None: ...\n";
const IMPLEMENTED_IMPL: &str = "class Impl:\n    def __init__(self) -> None:\n        self.table = {}\n\n    def build(self) -> None:\n        pass\n";
const IMPLEMENTED_OTHER: &str =
    "class Other:\n    def __init__(self) -> None:\n        self.table = {}\n";
const IMPLEMENTED_USE: &str = "from pkg.host import Host\n\n\ndef through(h: Host) -> None:\n    h.build()\n    print(h.table)\n";

/// A read and a call through a protocol are a target's while the target's class is the one
/// implementing the protocol: the accessing module stays as it is while a class of another module
/// starts implementing the protocol and stops again, and the target's class stops and starts.
#[test]
fn lsp_diagnostics_equal_a_full_check_as_classes_start_and_stop_implementing_a_protocol() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/host.py", IMPLEMENTED_HOST.to_owned()),
        ("pkg/impl.py", IMPLEMENTED_IMPL.to_owned()),
        ("pkg/other.py", IMPLEMENTED_OTHER.to_owned()),
        ("pkg/use.py", IMPLEMENTED_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_protocol_implementations",
        IMPLEMENTED_CONFIG,
        files,
        false,
    );
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT203"), ("pkg/use.py", "MUT204")];
    let other_implements = IMPLEMENTED_OTHER.replace(
        "        self.table = {}\n",
        "        self.table = {}\n\n    def build(self) -> None:\n        pass\n",
    );
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "a class outside the target's family starts implementing the protocol",
            vec![save("pkg/other.py", &other_implements)],
        )
        .absent(reported),
        Step::new(
            "it stops implementing it",
            vec![save("pkg/other.py", IMPLEMENTED_OTHER)],
        )
        .present(reported),
        Step::new(
            "the target's class stops implementing the protocol",
            vec![save(
                "pkg/impl.py",
                &IMPLEMENTED_IMPL.replace("        self.table = {}\n", "        self.rows = {}\n"),
            )],
        )
        .absent(reported),
        Step::new(
            "it implements it again",
            vec![save("pkg/impl.py", IMPLEMENTED_IMPL)],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const STATIC_MEMBERS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "members"
targets = ["pkg.impl.Impl.build", "pkg.impl.Impl.make"]
allowed-callers = ["pkg.impl"]
"#;

const STATIC_MEMBERS_HOST: &str = "from typing import Protocol\n\n\nclass Host(Protocol):\n    size: int\n\n    @staticmethod\n    def build() -> None: ...\n\n    @classmethod\n    def make(cls) -> None: ...\n";
const STATIC_MEMBERS_IMPL: &str = "class Impl:\n    def __init__(self) -> None:\n        self.size = 0\n\n    @staticmethod\n    def build() -> None:\n        pass\n\n    @classmethod\n    def make(cls) -> None:\n        pass\n";
const STATIC_MEMBERS_OTHER: &str =
    "class Other:\n    def __init__(self) -> None:\n        self.size = 0\n";
const STATIC_MEMBERS_USE: &str =
    "from pkg.host import Host\n\n\ndef through(h: Host) -> None:\n    h.build()\n    h.make()\n";

/// The static and class methods called through a protocol are a target's while the target's
/// class alone implements the protocol, as the receiver tells the protocol: the calling module
/// stays as it is while a class of another module starts implementing the protocol and stops
/// again, and the protocol stops declaring the methods and declares them again.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_static_and_class_members_through_a_protocol() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/host.py", STATIC_MEMBERS_HOST.to_owned()),
        ("pkg/impl.py", STATIC_MEMBERS_IMPL.to_owned()),
        ("pkg/other.py", STATIC_MEMBERS_OTHER.to_owned()),
        ("pkg/use.py", STATIC_MEMBERS_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_protocol_static_members",
        STATIC_MEMBERS_CONFIG,
        files,
        false,
    );
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT204")];
    let other_implements = STATIC_MEMBERS_OTHER.replace(
        "        self.size = 0\n",
        "        self.size = 0\n\n    @staticmethod\n    def build() -> None:\n        pass\n\n    @classmethod\n    def make(cls) -> None:\n        pass\n",
    );
    let undeclared = STATIC_MEMBERS_HOST
        .split("\n\n    @staticmethod")
        .next()
        .unwrap_or_default()
        .to_owned()
        + "\n";
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "a class outside the target's family starts implementing the protocol",
            vec![save("pkg/other.py", &other_implements)],
        )
        .absent(reported),
        Step::new(
            "it stops implementing it",
            vec![save("pkg/other.py", STATIC_MEMBERS_OTHER)],
        )
        .present(reported),
        Step::new(
            "the protocol stops declaring the static and class methods",
            vec![save("pkg/host.py", &undeclared)],
        ),
        Step::new(
            "it declares them again",
            vec![save("pkg/host.py", STATIC_MEMBERS_HOST)],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------- the items of a class deriving from a builtin container

const ITEMS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "table"
targets = ["pkg.model.Table[*]"]
allowed-writers = ["pkg.model"]
"#;

const ITEMS_BASE: &str = "class Base(dict[str, int]):\n    pass\n";
const ITEMS_MODEL: &str = "from pkg.base import Base\n\n\nclass Table(Base):\n    pass\n\n\n\
                           class Holder:\n    def __init__(self) -> None:\n        self.table: Table = Table()\n";
const ITEMS_USE: &str =
    "from pkg.model import Table\n\n\ndef fill(table: Table) -> None:\n    table[\"k\"] = 1\n";
const ITEMS_HELPER: &str = "def store(target) -> None:\n    target[\"k\"] = 1\n";
const ITEMS_HAND: &str = "from pkg.helper import store\nfrom pkg.model import Holder\n\n\n\
                          def hand(holder: Holder) -> None:\n    store(holder.table)\n";

/// An items target (`Table[*]`) whose class holds items through a base in another module: the
/// item store is a write of the target while the base derives from `dict`, and none once it
/// derives from `object`; so is the store of a helper in a third module handed an attribute
/// holding an instance, while the helper stores.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_the_items_of_a_container_subclass() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/base.py", ITEMS_BASE.to_owned()),
        ("pkg/model.py", ITEMS_MODEL.to_owned()),
        ("pkg/use.py", ITEMS_USE.to_owned()),
        ("pkg/helper.py", ITEMS_HELPER.to_owned()),
        ("pkg/hand.py", ITEMS_HAND.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_items", ITEMS_CONFIG, files, false);
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT201"), ("pkg/hand.py", "MUT201")];
    let handed: &[(&str, &str)] = &[("pkg/hand.py", "MUT201")];
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "the base derives from object",
            vec![save("pkg/base.py", "class Base:\n    pass\n")],
        )
        .absent(reported),
        Step::new(
            "the base derives from dict again",
            vec![save("pkg/base.py", ITEMS_BASE)],
        )
        .present(reported),
        Step::new(
            "the helper stops storing an item",
            vec![save(
                "pkg/helper.py",
                "def store(target) -> None:\n    pass\n",
            )],
        )
        .absent(handed),
        Step::new(
            "the helper stores an item again",
            vec![save("pkg/helper.py", ITEMS_HELPER)],
        )
        .present(handed),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------- a target's `__dict__` key on an object of unknown class

const UNKNOWN_CLASS_KEYS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT205"]

[[tool.heki.write-owners]]
name = "caches"
targets = ["pkg.model.Field._type_cache", "pkg.model.Field._new_cache"]
allowed-writers = ["pkg.store"]
unresolved = "report"
"#;

const UNKNOWN_CLASS_KEYS_MODEL: &str = "class Field:\n    pass\n\n\nclass Other:\n    pass\n";
const UNKNOWN_CLASS_KEYS_PASSES: &str =
    "def fill(obj) -> None:\n    obj.__dict__[\"_new_cache\"] = 1\n";
const UNKNOWN_CLASS_KEYS_USE: &str = "from pkg.model import Field, Other\nfrom pkg.passes import fill\n\n\ndef run(obj: Other) -> None:\n    fill(obj)\n";

/// A helper writing a target's key on its untyped parameter is reported at a caller in another
/// module handing it an instance of the target's class, and not when the only caller hands it
/// another class, as the caller's annotation changes and changes back.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_new_keys_on_objects_of_unknown_class() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", UNKNOWN_CLASS_KEYS_MODEL.to_owned()),
        ("pkg/passes.py", UNKNOWN_CLASS_KEYS_PASSES.to_owned()),
        ("pkg/use.py", UNKNOWN_CLASS_KEYS_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_unknown_class_keys",
        UNKNOWN_CLASS_KEYS_CONFIG,
        files,
        false,
    );
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT201")];
    let steps = [
        Step::new("initial index", Vec::new()).absent(reported),
        Step::new(
            "the caller hands the helper an instance of the target's class",
            vec![save(
                "pkg/use.py",
                &UNKNOWN_CLASS_KEYS_USE.replace("obj: Other", "obj: Field"),
            )],
        )
        .present(reported),
        Step::new(
            "the caller hands it another class again",
            vec![save("pkg/use.py", UNKNOWN_CLASS_KEYS_USE)],
        )
        .absent(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------- `__dict__` keys a loop takes from a tuple of constants

const TUPLE_KEYS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "caches"
targets = ["pkg.model.Field._type_cache"]
allowed-writers = ["pkg.store"]
"#;

const TUPLE_KEYS_KEYS: &str = "TYPE_KEY = \"_type_cache\"\nNAME_KEY = \"_name_cache\"\n";
const TUPLE_KEYS_PASSES: &str = "from pkg.keys import NAME_KEY, TYPE_KEY\nfrom pkg.model import Field\n\n\ndef reset(field: Field) -> None:\n    for key in (TYPE_KEY, NAME_KEY):\n        field.__dict__[key] = None\n";

/// A key a loop takes from a tuple of string constants another module defines writes each of
/// them: the write of the target is reported, not once the constant names another key, and again
/// when it names the target.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_keys_from_a_tuple_of_constants() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/keys.py", TUPLE_KEYS_KEYS.to_owned()),
        ("pkg/model.py", "class Field:\n    pass\n".to_owned()),
        ("pkg/passes.py", TUPLE_KEYS_PASSES.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_tuple_keys", TUPLE_KEYS_CONFIG, files, false);
    let reported: &[(&str, &str)] = &[("pkg/passes.py", "MUT201")];
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "the constant names another key",
            vec![save(
                "pkg/keys.py",
                &TUPLE_KEYS_KEYS.replace("\"_type_cache\"", "\"_kind_cache\""),
            )],
        )
        .absent(reported),
        Step::new(
            "it names the target again",
            vec![save("pkg/keys.py", TUPLE_KEYS_KEYS)],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------- a target whose attribute is renamed and back

const RENAMED_TARGET_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "caches"
targets = ["pkg.model.Field._cache"]
allowed-writers = ["pkg.store"]
"#;

const RENAMED_TARGET_MODEL: &str =
    "class Field:\n    def __init__(self) -> None:\n        self._cache: dict = {}\n";
const RENAMED_TARGET_USE: &str =
    "from pkg.model import Field\n\n\ndef reset(field: Field) -> None:\n    field._cache = {}\n";

/// A rename of the attribute a target names (the entry then matches nothing, which `heki check`
/// warns about apart from its reports) and back: the write in another module stops and starts
/// being a report, in the server as in a full check.
#[test]
fn lsp_diagnostics_equal_a_full_check_as_a_target_attribute_is_renamed() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", RENAMED_TARGET_MODEL.to_owned()),
        ("pkg/use.py", RENAMED_TARGET_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_renamed_target",
        RENAMED_TARGET_CONFIG,
        files,
        false,
    );
    let reported: &[(&str, &str)] = &[("pkg/use.py", "MUT201")];
    let renamed = |text: &str| text.replace("_cache", "_memo");
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "the attribute is renamed where it is defined and written",
            vec![
                save("pkg/model.py", &renamed(RENAMED_TARGET_MODEL)),
                save("pkg/use.py", &renamed(RENAMED_TARGET_USE)),
            ],
        )
        .absent(reported),
        Step::new(
            "the old name comes back",
            vec![
                save("pkg/model.py", RENAMED_TARGET_MODEL),
                save("pkg/use.py", RENAMED_TARGET_USE),
            ],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------- allowed protocols and their subprotocols

const SUBPROTOCOL_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT203"]

[[tool.heki.write-owners]]
name = "writes"
targets = ["pkg.*._*"]
forbidden-writers = ["pkg.render"]
allowed-protocols = ["*Host"]

[[tool.heki.read-owners]]
name = "reads"
targets = ["pkg.*._*"]
forbidden-readers = ["pkg.render"]
allowed-protocols = [{ names = ["*Host"], exclude = ["pkg.flags.RuntimeFlags"] }]
"#;

const SUBPROTOCOL_BASE: &str =
    "class Parser:\n    def __init__(self) -> None:\n        self._flag = False\n";
const SUBPROTOCOL_HOST: &str =
    "from typing import Protocol\n\n\nclass GraphHost(Protocol):\n    _flag: bool\n";
const SUBPROTOCOL_FLAGS: &str =
    "from typing import Protocol\n\n\nclass RuntimeFlags(Protocol):\n    _flag: bool\n";
const SUBPROTOCOL_FLAGS_DERIVED: &str = "from typing import Protocol\n\nfrom pkg.host import GraphHost\n\n\nclass RuntimeFlags(GraphHost, Protocol):\n    _flag: bool\n";
const SUBPROTOCOL_RENDER: &str = "from pkg.flags import RuntimeFlags\n\n\ndef mark(flags: RuntimeFlags) -> None:\n    flags._flag = True\n\n\ndef peek(flags: RuntimeFlags) -> bool:\n    return flags._flag\n";

/// `allowed-protocols` covering subprotocols (the write contract) and leaving one out with
/// `exclude` (the read contract), as the protocol used in one module starts deriving from an
/// allowed protocol of another and stops again.
#[test]
fn lsp_diagnostics_equal_a_full_check_through_subprotocols_of_allowed_protocols() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/base.py", SUBPROTOCOL_BASE.to_owned()),
        ("pkg/host.py", SUBPROTOCOL_HOST.to_owned()),
        ("pkg/flags.py", SUBPROTOCOL_FLAGS.to_owned()),
        ("pkg/render.py", SUBPROTOCOL_RENDER.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_subprotocols", SUBPROTOCOL_CONFIG, files, false);
    let both: &[(&str, &str)] = &[("pkg/render.py", "MUT201"), ("pkg/render.py", "MUT203")];
    let steps = [
        Step::new("initial index", Vec::new()).present(both),
        Step::new(
            "the protocol starts deriving from an allowed protocol",
            vec![save("pkg/flags.py", SUBPROTOCOL_FLAGS_DERIVED)],
        )
        .absent(&[("pkg/render.py", "MUT201")])
        .present(&[("pkg/render.py", "MUT203")]),
        Step::new(
            "the protocol derives from it no more",
            vec![save("pkg/flags.py", SUBPROTOCOL_FLAGS)],
        )
        .present(both),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ---------------------------------------------- class bases named in their scope (session 4)

const SCOPED_BASES_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "home"
targets = ["pkg.core.Rule"]
allowed-callers = ["pkg.core.*"]
references = "calls-and-bases"
"#;

const SCOPED_CORE: &str = "class Rule:\n    pass\n";
// A local alias of the imported class is the base; a parameter of its name is another value.
const SCOPED_SITE: &str = "from pkg.core import Rule\n\n\ndef through_alias():\n    Base = Rule\n\n    class Derived(Base):\n        pass\n\n    return Derived\n\n\ndef from_parameter(Rule):\n    class Derived(Rule):\n        pass\n\n    return Derived\n";

/// `references = "calls-and-bases"` with a base typed where its class statement runs: renaming
/// the guarded class in its own module turns off the base a function passes through a local
/// alias of the import, restoring it turns it on, and the alias becoming a parameter turns it off.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_bases_named_in_their_scope() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/core.py", SCOPED_CORE.to_owned()),
        ("pkg/site.py", SCOPED_SITE.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_scoped_bases", SCOPED_BASES_CONFIG, files, false);
    let steps = [
        Step::new("initial index", Vec::new()).present(&[("pkg/site.py", "MUT204")]),
        Step::new(
            "the guarded class is renamed",
            vec![save(
                "pkg/core.py",
                &SCOPED_CORE.replace("class Rule", "class Slip"),
            )],
        )
        .absent(&[("pkg/site.py", "MUT204")]),
        Step::new(
            "the guarded class is restored",
            vec![save("pkg/core.py", SCOPED_CORE)],
        )
        .present(&[("pkg/site.py", "MUT204")]),
        Step::new(
            "the alias becomes a parameter",
            vec![save(
                "pkg/site.py",
                &SCOPED_SITE.replace(
                    "through_alias():\n    Base = Rule\n",
                    "through_alias(Base):\n",
                ),
            )],
        )
        .absent(&[("pkg/site.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// -------------------------------------------------------- a class outside the project as a base

const OUTSIDE_BASES_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "no-testcase"
targets = ["unittest.TestCase"]
forbidden-callers = ["test_*"]
references = "calls-and-bases"
"#;

const OUTSIDE_HELPERS: &str = "import unittest\n\n\nclass Base:\n    pass\n";
const OUTSIDE_TEST: &str = "from helpers import Base\n\n\nclass T(Base):\n    pass\n";

/// `references = "calls-and-bases"` on a class outside the project: the helper module's class
/// starting to derive from `unittest.TestCase` makes the test's class statement naming it a
/// subclass of the target, and dropping the base again ends it.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_a_class_outside_the_project_as_a_base() {
    let files = vec![
        ("helpers.py", OUTSIDE_HELPERS.to_owned()),
        ("test_a.py", OUTSIDE_TEST.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_outside_bases",
        OUTSIDE_BASES_CONFIG,
        files,
        false,
    );
    let derived = OUTSIDE_HELPERS.replace("class Base:", "class Base(unittest.TestCase):");
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("test_a.py", "MUT204")]),
        Step::new(
            "the helper's class derives from the outside class",
            vec![save("helpers.py", &derived)],
        )
        .present(&[("test_a.py", "MUT204")]),
        Step::new(
            "the outside base is dropped",
            vec![save("helpers.py", OUTSIDE_HELPERS)],
        )
        .absent(&[("test_a.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// -------------------------------------------------------- the fixtures pytest binds to parameters

const FIXTURES_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "guarded"
targets = ["pkg.db.Db.save", "pytest.MonkeyPatch.setattr"]
allowed-callers = ["pkg.db.*"]
"#;

const FIXTURES_DB: &str = "class Db:\n    def save(self) -> None: ...\n\n\nclass Other:\n    def save(self) -> None: ...\n";
const FIXTURES_CONFTEST: &str = "import pytest\n\nfrom pkg.db import Db, Other\n\n\n@pytest.fixture\ndef db() -> Db:\n    return Db()\n";
const FIXTURES_TEST: &str =
    "def test_a(db, monkeypatch):\n    db.save()\n    monkeypatch.setattr(db, \"x\", 1)\n";

/// A test's parameters follow the fixtures other files define: a conftest fixture starting to
/// shadow a builtin one, a fixture's return annotation changed, a nearer conftest added, and
/// `pytest_generate_tests` added.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_pytest_fixtures() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/db.py", FIXTURES_DB.to_owned()),
        ("tests/conftest.py", FIXTURES_CONFTEST.to_owned()),
        ("tests/sub/test_a.py", FIXTURES_TEST.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_pytest_fixtures", FIXTURES_CONFIG, files, false);
    let shadowing = format!(
        "{FIXTURES_CONFTEST}\n\n@pytest.fixture\ndef monkeypatch() -> Other:\n    return Other()\n"
    );
    let retyped = shadowing.replace("def db() -> Db:", "def db() -> Other:");
    let nearer = "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef db() -> Db:\n    return Db()\n";
    let generating = format!("{nearer}\n\ndef pytest_generate_tests(metafunc):\n    pass\n");
    let steps = [
        Step::new("initial index", Vec::new()).present(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "a conftest fixture shadows monkeypatch",
            vec![save("tests/conftest.py", &shadowing)],
        )
        .present(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "the fixture's return annotation changes",
            vec![save("tests/conftest.py", &retyped)],
        )
        .absent(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "a nearer conftest is added",
            vec![Action::Create("tests/sub/conftest.py", nearer.to_owned())],
        )
        .present(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "pytest_generate_tests is added",
            vec![save("tests/sub/conftest.py", &generating)],
        )
        .absent(&[("tests/sub/test_a.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const FIXTURE_SCOPE_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT115"]
"#;

const FIXTURE_SCOPE_FRAME: &str = "from numpy import zeros\n\n\nclass Frame:\n    @property\n    def values(self):\n        return zeros(3)\n";
const FIXTURE_SCOPE_CONFTEST: &str = "import pytest\n\nfrom pkg.frame import Frame\n\n\n@pytest.fixture\ndef frame() -> Frame:\n    return Frame()\n";
const FIXTURE_SCOPE_TEST: &str = "from pkg.helpers import change_part\n\n\ndef test_a(frame):\n    values = frame.values.copy()\n    change_part(values)\n";

/// A test's copy of a value read from a fixture follows the scope of the fixture another file
/// defines: a conftest fixture widened to the session and made function-scoped again.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_fixture_scopes() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/frame.py", FIXTURE_SCOPE_FRAME.to_owned()),
        (
            "pkg/helpers.py",
            "def change_part(x):\n    x[0].append(1)\n".to_owned(),
        ),
        ("tests/conftest.py", FIXTURE_SCOPE_CONFTEST.to_owned()),
        ("tests/test_a.py", FIXTURE_SCOPE_TEST.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_fixture_scopes",
        FIXTURE_SCOPE_CONFIG,
        files,
        false,
    );
    let session =
        FIXTURE_SCOPE_CONFTEST.replace("@pytest.fixture\n", "@pytest.fixture(scope=\"session\")\n");
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("tests/test_a.py", "MUT115")]),
        Step::new(
            "the conftest fixture serves the session",
            vec![save("tests/conftest.py", &session)],
        )
        .present(&[("tests/test_a.py", "MUT115")]),
        Step::new(
            "the conftest fixture is function-scoped again",
            vec![save("tests/conftest.py", FIXTURE_SCOPE_CONFTEST)],
        )
        .absent(&[("tests/test_a.py", "MUT115")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const PYTEST_BOUND_FIXTURES: &str = "import pytest\n\nfrom pkg.db import Db, Other\n\n\n@pytest.fixture\ndef made() -> Other:\n    return Other()\n\n\n@pytest.fixture\ndef mp() -> Db:\n    return Db()\n";
const PYTEST_BOUND_CONFTEST: &str = "import pytest\n\nfrom pkg.db import Db\n\npytest_plugins = [\"pkg.fixtures\"]\n\n\n@pytest.fixture\ndef db() -> Db:\n    return Db()\n\n\n@pytest.fixture\ndef client(db):\n    db.save()\n    return db\n";
const PYTEST_BOUND_TEST: &str =
    "from pkg.fixtures import mp\n\n\ndef test_a(monkeypatch, client):\n    monkeypatch.save()\n";

/// Fixtures registered by the names modules bind them to, and a plugin's hook: a test module
/// importing a fixture as `db` makes it one the conftest's `client(db)` may get, a fixture the
/// test module imports renamed by `name=` registers by that name, and `pytest_generate_tests`
/// added to the plugin a conftest loads opens every test.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_fixtures_modules_bind() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/db.py", FIXTURES_DB.to_owned()),
        ("pkg/fixtures.py", PYTEST_BOUND_FIXTURES.to_owned()),
        ("tests/conftest.py", PYTEST_BOUND_CONFTEST.to_owned()),
        ("tests/test_a.py", PYTEST_BOUND_TEST.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_bound_fixtures", FIXTURES_CONFIG, files, false);
    let aliased = PYTEST_BOUND_TEST.replace("import mp", "import made as db, mp");
    let renamed = PYTEST_BOUND_FIXTURES.replace(
        "@pytest.fixture\ndef mp()",
        "@pytest.fixture(name=\"monkeypatch\")\ndef mp()",
    );
    let generating = format!("{renamed}\n\ndef pytest_generate_tests(metafunc):\n    pass\n");
    let steps = [
        Step::new("initial index", Vec::new())
            .present(&[("tests/conftest.py", "MUT204")])
            .absent(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "a test module imports another fixture as db",
            vec![save("tests/test_a.py", &aliased)],
        )
        .absent(&[("tests/conftest.py", "MUT204")]),
        Step::new(
            "the fixture the test module imports is renamed to monkeypatch",
            vec![save("pkg/fixtures.py", &renamed)],
        )
        .present(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "the plugin defines pytest_generate_tests",
            vec![save("pkg/fixtures.py", &generating)],
        )
        .absent(&[("tests/test_a.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const LOOKUP_DB: &str = "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef db() -> Db:\n    return Db()\n";
const LOOKUP_OTHER: &str = "import pytest\n\nfrom pkg.db import Other\n\n\n@pytest.fixture\ndef db() -> Other:\n    return Other()\n";
const LOOKUP_TEST: &str = "def test_a(db):\n    db.save()\n";
const LOOKUP_ALIAS_TEST: &str =
    "from pkg.bridge import exported as item\n\n\ndef test_b(item):\n    item.save()\n";

const NESTED_TEST: &str = "from pkg.bases import Base\n\n\nclass TestOuter(Base):\n    class TestInner:\n        def test_n(self, db):\n            db.save()\n";
const MARKED_BASE_CLASS: &str =
    "import pytest\n\n\n@pytest.mark.parametrize(\"db\", [1])\nclass Base:\n    pass\n";

/// The lookup across files in the shapes pytest decides by its own rules: a `conftest.py` of
/// `src/` that reaches no test below `tests/`, a test module's `pytest_plugins` reaching
/// another test module, the later of two plugins of one list winning, a fixture bound through
/// a module-level alias, the project root's `conftest.py` beside the one of `src/`, each
/// edited while the other's tests keep their fixture, and a parametrize mark of another
/// module's class reaching a test nested in a class deriving from it.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_fixture_lookup_rules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/db.py", FIXTURES_DB.to_owned()),
        ("pkg/bridge.py", "exported = make()\n".to_owned()),
        ("src/conftest.py", LOOKUP_DB.to_owned()),
        ("tests/test_a.py", LOOKUP_TEST.to_owned()),
        ("tests/test_b.py", LOOKUP_ALIAS_TEST.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_fixture_lookup", FIXTURES_CONFIG, files, false);
    let loader = |plugins: &str| format!("pytest_plugins = {plugins}\n");
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "another test module loads a plugin giving db",
            vec![
                Action::Create("pkg/plug.py", LOOKUP_DB.to_owned()),
                Action::Create("tests/test_loader.py", loader("[\"pkg.plug\"]")),
            ],
        )
        .present(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "an earlier plugin of the list gives another db",
            vec![
                Action::Create("pkg/plug_other.py", LOOKUP_OTHER.to_owned()),
                save(
                    "tests/test_loader.py",
                    &loader("[\"pkg.plug_other\", \"pkg.plug\"]"),
                ),
            ],
        )
        .present(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "the list puts the other plugin last",
            vec![save(
                "tests/test_loader.py",
                &loader("[\"pkg.plug\", \"pkg.plug_other\"]"),
            )],
        )
        .absent(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "the bridge aliases the plugin's fixture",
            vec![save(
                "pkg/bridge.py",
                "from pkg.plug import db\n\nexported = db\n",
            )],
        )
        .present(&[("tests/test_b.py", "MUT204")]),
        Step::new(
            "the src conftest moves below tests",
            vec![
                Action::Delete("src/conftest.py"),
                Action::Create("tests/conftest.py", LOOKUP_DB.to_owned()),
            ],
        )
        .present(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "the root conftest and a src conftest give db, each to its own tests",
            vec![
                Action::Delete("tests/conftest.py"),
                Action::Create("conftest.py", LOOKUP_DB.to_owned()),
                Action::Create("src/conftest.py", LOOKUP_OTHER.to_owned()),
                Action::Create("src/app/test_inside.py", LOOKUP_TEST.to_owned()),
            ],
        )
        .present(&[("tests/test_a.py", "MUT204")])
        .absent(&[("src/app/test_inside.py", "MUT204")]),
        Step::new(
            "the src conftest changes its db",
            vec![save("src/conftest.py", LOOKUP_DB)],
        )
        .present(&[
            ("tests/test_a.py", "MUT204"),
            ("src/app/test_inside.py", "MUT204"),
        ]),
        Step::new(
            "the root conftest changes its db",
            vec![save("conftest.py", LOOKUP_OTHER)],
        )
        .present(&[("src/app/test_inside.py", "MUT204")])
        .absent(&[("tests/test_a.py", "MUT204")]),
        Step::new(
            "a nested test class sits in a class deriving from another module's class",
            vec![
                Action::Create("pkg/bases.py", "class Base:\n    pass\n".to_owned()),
                Action::Create("src/app/test_nested.py", NESTED_TEST.to_owned()),
            ],
        )
        .present(&[("src/app/test_nested.py", "MUT204")]),
        Step::new(
            "the enclosing class's base gains a parametrize mark",
            vec![save("pkg/bases.py", MARKED_BASE_CLASS)],
        )
        .present(&[("src/app/test_inside.py", "MUT204")])
        .absent(&[("src/app/test_nested.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const PYTEST_PLUGIN_TEST: &str =
    "def test_a(monkeypatch):\n    monkeypatch.setattr(object, \"x\", 1)\n";

/// Plugins any module's `pytest_plugins` loads reach every test: another test module naming a
/// plugin outside the project opens `monkeypatch`, naming a project module that gives none
/// leaves it typed, and a list heki cannot read opens it again.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_plugins_other_modules_load() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/db.py", FIXTURES_DB.to_owned()),
        ("tests/conftest.py", FIXTURES_CONFTEST.to_owned()),
        ("tests/sub/test_a.py", PYTEST_PLUGIN_TEST.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_pytest_plugins", FIXTURES_CONFIG, files, false);
    let outside = "pytest_plugins = [\"outside_plugin\"]\n";
    let project = "pytest_plugins = [\"pkg.plugin\"]\n";
    let built = "pytest_plugins = [m for m in [\"pkg.plugin\"]]\n";
    let steps = [
        Step::new("initial index", Vec::new()).present(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "another test module names a plugin outside the project",
            vec![Action::Create("tests/other/test_b.py", outside.to_owned())],
        )
        .absent(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "it names a project module instead",
            vec![
                Action::Create("pkg/plugin.py", String::new()),
                save("tests/other/test_b.py", project),
            ],
        )
        .present(&[("tests/sub/test_a.py", "MUT204")]),
        Step::new(
            "its list is built by a comprehension",
            vec![save("tests/other/test_b.py", built)],
        )
        .absent(&[("tests/sub/test_a.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const PYTEST_ALIAS_CONFTEST: &str = "import pytest\n\nfrom pkg.db import Db\n\n\n@pytest.fixture\ndef db() -> Db:\n    return Db()\n\n\n@pytest.fixture\ndef client(db):\n    db.save()\n    return db\n";
const PYTEST_ALIAS_MARKS: &str = "import pytest\n\nparams = pytest.mark.parametrize\n";
const PYTEST_ALIAS_TEST: &str =
    "from pkg.marks import params as p\n\n\n@p(\"db\", [1])\ndef test_a(client):\n    pass\n";

/// A test parametrized through a name another module binds to `parametrize` opens the fixture
/// parameter of that name: the conftest's `client(db)` follows what `pkg.marks.params` is.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_parametrize_aliases() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/db.py", FIXTURES_DB.to_owned()),
        ("pkg/marks.py", PYTEST_ALIAS_MARKS.to_owned()),
        ("tests/conftest.py", PYTEST_ALIAS_CONFTEST.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_parametrize_alias",
        FIXTURES_CONFIG,
        files,
        false,
    );
    let skipping = PYTEST_ALIAS_MARKS.replace("parametrize", "skipif");
    let steps = [
        Step::new("initial index", Vec::new()).present(&[("tests/conftest.py", "MUT204")]),
        Step::new(
            "a test is parametrized through the imported alias",
            vec![Action::Create(
                "tests/test_a.py",
                PYTEST_ALIAS_TEST.to_owned(),
            )],
        )
        .absent(&[("tests/conftest.py", "MUT204")]),
        Step::new(
            "the alias names another mark",
            vec![save("pkg/marks.py", &skipping)],
        )
        .present(&[("tests/conftest.py", "MUT204")]),
        Step::new(
            "it names parametrize again",
            vec![save("pkg/marks.py", PYTEST_ALIAS_MARKS)],
        )
        .absent(&[("tests/conftest.py", "MUT204")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// --------------------------------------------------------------------- reads of a guarded class

const READS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "home"
targets = ["pkg.core.Rule"]
allowed-callers = ["pkg.core.*"]
references = "reads"
"#;

const READS_CORE: &str = "class Rule:\n    pass\n";
const READS_OPS: &str =
    "from pkg.core import Rule\n\n\ndef _matches(value):\n    return isinstance(value, Rule)\n";
const READS_SITE: &str =
    "from pkg.ops import _matches\n\n\ndef check(value):\n    return _matches(value)\n";

/// `references = "reads"`: a private helper of another module reads the guarded class, which is
/// reported at its caller; the read turns into a class pattern, goes away, comes back, the class
/// is renamed and restored in its own module, and the key stops counting reads.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_reads_of_a_guarded_class() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/core.py", READS_CORE.to_owned()),
        ("pkg/ops.py", READS_OPS.to_owned()),
        ("pkg/site.py", READS_SITE.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_reads", READS_CONFIG, files, false);
    let reported: &[(&str, &str)] = &[("pkg/site.py", "MUT204")];
    let helper = |body: &str| READS_OPS.replace("    return isinstance(value, Rule)\n", body);
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new(
            "the helper matches a class pattern instead",
            vec![save(
                "pkg/ops.py",
                &helper("    match value:\n        case Rule():\n            return True\n    return False\n"),
            )],
        )
        .present(reported),
        Step::new(
            "the helper reads an attribute of its argument only",
            vec![save("pkg/ops.py", &helper("    return value.flag\n"))],
        )
        .absent(reported),
        Step::new(
            "the helper reads the class again",
            vec![save("pkg/ops.py", READS_OPS)],
        )
        .present(reported),
        Step::new(
            "the guarded class is renamed",
            vec![save(
                "pkg/core.py",
                &READS_CORE.replace("class Rule", "class Slip"),
            )],
        )
        .absent(reported),
        Step::new(
            "the guarded class is restored",
            vec![save("pkg/core.py", READS_CORE)],
        )
        .present(reported),
        Step::new(
            "the key counts bases only",
            vec![Action::Configure(
                READS_CONFIG.replace("\"reads\"", "\"calls-and-bases\""),
            )],
        )
        .absent(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// --------------------------------------- the class hierarchy class bodies name in their scope

const HIERARCHY_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "home"
targets = ["Rule.check"]
allowed-callers = ["pkg.core.*", "pkg.site.*"]
"#;

const HIERARCHY_CORE: &str = "class Rule:\n    def check(self):\n        return True\n";
// Classes nested in a class body: one inherits `Rule.check`, one overrides it.
const HIERARCHY_SITE: &str = "from pkg.core import Rule\n\n\nclass Holder:\n    class Inherits(Rule):\n        pass\n\n    class Overrides(Rule):\n        def check(self):\n            return False\n";
// `Holder.Inherits` finds `Rule.check` along its MRO, `Holder.Overrides` overrides it as a
// subclass of `Rule`.
const HIERARCHY_MRO: &str =
    "from pkg.site import Holder\n\n\ndef through_mro(d: Holder.Inherits):\n    return d.check()\n";
const HIERARCHY_FAMILY: &str = "from pkg.site import Holder\n\n\ndef through_family(d: Holder.Overrides):\n    return d.check()\n";

/// The bases of class statements in a class body, named where they run (`ClassDecl::bases`),
/// read by other files through the MRO and the subclass family: the class body binding the base's
/// name before its classes turns both reports off, binding it after them turns them on (Python
/// reads the module's name then), and binding it before them again turns them off.
#[test]
fn lsp_diagnostics_equal_a_full_check_while_a_class_body_shadows_a_base() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/core.py", HIERARCHY_CORE.to_owned()),
        ("pkg/site.py", HIERARCHY_SITE.to_owned()),
        ("pkg/use_mro.py", HIERARCHY_MRO.to_owned()),
        ("pkg/use_family.py", HIERARCHY_FAMILY.to_owned()),
    ];
    let shadowing =
        HIERARCHY_SITE.replace("class Holder:\n", "class Holder:\n    Rule = object\n\n");
    let mut s = Session::start_with("lsp_oracle_hierarchy_scope", HIERARCHY_CONFIG, files, false);
    let both = &[
        ("pkg/use_mro.py", "MUT204"),
        ("pkg/use_family.py", "MUT204"),
    ];
    let steps = [
        Step::new("initial index", Vec::new()).present(both),
        Step::new(
            "the class body binds the base's name before its classes",
            vec![save("pkg/site.py", &shadowing)],
        )
        .absent(both),
        Step::new(
            "the class body binds it after its classes",
            vec![save(
                "pkg/site.py",
                &format!("{HIERARCHY_SITE}\n    Rule = object\n"),
            )],
        )
        .present(both),
        Step::new(
            "the class body binds it before its classes again",
            vec![save("pkg/site.py", &shadowing)],
        )
        .absent(both),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ----------------------------------------------------------- package paths an import goes through

const PATHS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "plugins"
scopes = ["app.loader"]
forbid = ["reads-environment"]
"#;

// A name under `app`, which an installed module may answer once a package under `app` changes
// its `__path__`, and a module of a package, which only a replaced path takes elsewhere.
const PATHS_LOADER: &str = "from importlib import import_module\n\n\ndef load(name):\n    return import_module(f\"app.{name}\")\n\n\ndef builtin():\n    return import_module(\"app.plugins.builtin\")\n";

/// The `__path__` of packages below the names a module imports (`ModuleDecls::path_changes`, read
/// across files through `ProjectDecls::changed_paths`): a package gains, changes, and loses a
/// redirect while another file imports through it, a package with one appears and disappears
/// below the imported name, and another module changes the package's path.
#[test]
fn lsp_diagnostics_equal_a_full_check_while_package_paths_change() {
    let files = vec![
        ("app/__init__.py", String::new()),
        ("app/plugins/__init__.py", String::new()),
        ("app/plugins/builtin.py", "VALUE = 1\n".to_owned()),
        ("app/loader.py", PATHS_LOADER.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_package_paths", PATHS_CONFIG, files, false);
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("app/loader.py", "EFF201")]),
        Step::new(
            "the package appends a directory to its path",
            vec![save("app/plugins/__init__.py", "__path__.append(\"/opt/plugins\")\n")],
        )
        .present(&[("app/loader.py", "EFF201")]),
        Step::new(
            "the package replaces its path",
            vec![save("app/plugins/__init__.py", "__path__ = [\"/opt/plugins\"]\n")],
        )
        .present(&[("app/loader.py", "EFF201")]),
        Step::new(
            "the package leaves its path alone again",
            vec![save("app/plugins/__init__.py", "")],
        )
        .absent(&[("app/loader.py", "EFF201")]),
        Step::new(
            "a package changing its path appears below the imported name",
            vec![Action::Create(
                "app/extra/__init__.py",
                "__path__.insert(0, \"/opt/extra\")\n".to_owned(),
            )],
        )
        .present(&[("app/loader.py", "EFF201")]),
        Step::new(
            "the package is deleted",
            vec![Action::Delete("app/extra/__init__.py")],
        )
        .absent(&[("app/loader.py", "EFF201")]),
        Step::new(
            "another module replaces the package's path",
            vec![Action::Create(
                "app/boot.py",
                "import app.plugins\n\napp.plugins.__path__ = [\"/opt/plugins\"]\n".to_owned(),
            )],
        )
        .present(&[("app/loader.py", "EFF201")]),
        Step::new(
            "the module only lists the package's modules",
            vec![save(
                "app/boot.py",
                "import pkgutil\n\nimport app.plugins\n\nPLUGINS = list(pkgutil.iter_modules(app.plugins.__path__))\n",
            )],
        )
        .absent(&[("app/loader.py", "EFF201")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------------------ class objects across modules (session)

const CLASS_OBJECTS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT203", "MUT204"]

[[tool.heki.call-owners]]
name = "data-types"
targets = ["pkg.types.DataType"]
forbidden-callers = ["pkg.use"]

[[tool.heki.read-owners]]
name = "members"
targets = ["pkg.types.DataType.HOLDS_MEMBERS"]
forbidden-readers = ["pkg.use"]
"#;

const CLASS_OBJECTS_TYPES: &str = "class DataType:\n    HOLDS_MEMBERS = True\n\n    def __init__(self, *, is_dict: bool = False) -> None:\n        self.is_dict = is_dict\n";
// The property and the function returning a class object live in another module than their
// callers.
const CLASS_OBJECTS_BASE: &str = "from pkg.types import DataType\n\n\nclass Base:\n    @property\n    def data_type(self) -> type[DataType]:\n        return DataType\n\n\ndef kind() -> type[DataType]:\n    return DataType\n";
const CLASS_OBJECTS_USE: &str = "from pkg.base import Base, kind\nfrom pkg.types import DataType\n\n\nclass Use(Base):\n    def build(self) -> DataType:\n        return self.data_type(is_dict=True)\n\n\ndef returned() -> DataType:\n    return kind()(is_dict=True)\n\n\ndef read(model_type: type[DataType]) -> bool:\n    return model_type.HOLDS_MEMBERS\n";

/// A `type[C]` annotation names the class object of `C` from the declarations of other modules:
/// the property and the function returning one are declared in another module than the calls of
/// their values, and the class the annotation names becomes a protocol (whose class objects are
/// of no known class) and a class again.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_class_objects_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/types.py", CLASS_OBJECTS_TYPES.to_owned()),
        ("pkg/base.py", CLASS_OBJECTS_BASE.to_owned()),
        ("pkg/use.py", CLASS_OBJECTS_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_class_objects",
        CLASS_OBJECTS_CONFIG,
        files,
        false,
    );
    let both: &[(&str, &str)] = &[("pkg/use.py", "MUT203"), ("pkg/use.py", "MUT204")];
    let steps = [
        Step::new("initial index", Vec::new()).present(both),
        Step::new(
            "the property and the function return an instance",
            vec![save(
                "pkg/base.py",
                &CLASS_OBJECTS_BASE.replace("-> type[DataType]", "-> DataType"),
            )],
        )
        .present(&[("pkg/use.py", "MUT203")])
        .absent(&[("pkg/use.py", "MUT204")]),
        Step::new(
            "they return the class object again",
            vec![save("pkg/base.py", CLASS_OBJECTS_BASE)],
        )
        .present(both),
        Step::new(
            "the class becomes a protocol",
            vec![save(
                "pkg/types.py",
                &format!(
                    "from typing import Protocol\n\n\n{}",
                    CLASS_OBJECTS_TYPES.replace("class DataType:", "class DataType(Protocol):")
                ),
            )],
        )
        .absent(both),
        Step::new(
            "it is a class again",
            vec![save("pkg/types.py", CLASS_OBJECTS_TYPES)],
        )
        .present(both),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// The attribute is annotated in a base class of another module than the subclass calling it.
const CLASS_OBJECT_ATTRIBUTE_BASE: &str = "from pkg.types import DataType\n\n\nclass Parser:\n    def __init__(self) -> None:\n        self.field_type: type[DataType] = DataType\n";
const CLASS_OBJECT_ATTRIBUTE_USE: &str = "from pkg.base import Parser\nfrom pkg.types import DataType\n\n\nclass OpenAPIParser(Parser):\n    def build(self) -> DataType:\n        return self.field_type(is_dict=True)\n";

/// A call of a class object an attribute declares constructs its class from the declarations of
/// another module: the subclass calling it sees the base class's annotation change to one of no
/// known class and back.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_class_object_attributes_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/types.py", CLASS_OBJECTS_TYPES.to_owned()),
        ("pkg/base.py", CLASS_OBJECT_ATTRIBUTE_BASE.to_owned()),
        ("pkg/use.py", CLASS_OBJECT_ATTRIBUTE_USE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_class_object_attributes",
        CLASS_OBJECTS_CONFIG,
        files,
        false,
    );
    let constructs: &[(&str, &str)] = &[("pkg/use.py", "MUT204")];
    let steps = [
        Step::new("initial index", Vec::new()).present(constructs),
        Step::new(
            "the attribute is declared `Any`",
            vec![save(
                "pkg/base.py",
                &format!(
                    "from typing import Any\n\n{}",
                    CLASS_OBJECT_ATTRIBUTE_BASE.replace(": type[DataType] =", ": Any =")
                ),
            )],
        )
        .absent(constructs),
        Step::new(
            "it is declared a class object again",
            vec![save("pkg/base.py", CLASS_OBJECT_ATTRIBUTE_BASE)],
        )
        .present(constructs),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const MANAGER_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF103\"]\n";
const MANAGER_MODELS: &str = "from django.db import models\n\nfrom pkg.managers import StreamManager\n\n\nclass Stream(models.Model):\n    objects = StreamManager()\n";
const MANAGER_CLASS: &str =
    "from django.db import models\n\n\nclass StreamManager(models.Manager):\n    pass\n";
const MANAGER_USE: &str = "from pkg.models import Stream\n\n\ndef fetch(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.get(id=i)\n";

/// A model's manager is the class its body binds, which another module declares: the query per
/// item through it goes when the manager class stops deriving from `models.Manager`, and when
/// the model binds another value or another module stores one as its `objects`, is heuristic
/// while the manager binds `get_queryset`, and comes back.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_model_managers_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/managers.py", MANAGER_CLASS.to_owned()),
        ("pkg/models.py", MANAGER_MODELS.to_owned()),
        ("pkg/use.py", MANAGER_USE.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_model_managers", MANAGER_CONFIG, files, false);
    let queries: &[(&str, &str)] = &[("pkg/use.py", "EFF103")];
    let guessed: &[(&str, &str)] = &[("pkg/use.py", "EFF103 [heuristic]")];
    let steps = [
        Step::new("initial index", Vec::new()).present(queries),
        Step::new(
            "the manager class derives from no manager",
            vec![save(
                "pkg/managers.py",
                &MANAGER_CLASS.replace("(models.Manager)", ""),
            )],
        )
        .absent(queries),
        Step::new(
            "it derives from `models.Manager` again",
            vec![save("pkg/managers.py", MANAGER_CLASS)],
        )
        .present(queries),
        Step::new(
            "the manager binds `get_queryset`, which its query methods call",
            vec![save(
                "pkg/managers.py",
                &MANAGER_CLASS.replace(
                    "    pass\n",
                    "    def get_queryset(self):\n        return super().get_queryset()\n",
                ),
            )],
        )
        .present(guessed)
        .absent(queries),
        Step::new(
            "it binds none again",
            vec![save("pkg/managers.py", MANAGER_CLASS)],
        )
        .present(queries),
        Step::new(
            "the model binds another value",
            vec![save(
                "pkg/models.py",
                &MANAGER_MODELS.replace("StreamManager()", "None"),
            )],
        )
        .absent(queries),
        Step::new(
            "it binds the manager again",
            vec![save("pkg/models.py", MANAGER_MODELS)],
        )
        .present(queries),
        Step::new(
            "another module stores another object as the model's `objects`",
            vec![Action::Create(
                "pkg/patch.py",
                "from pkg.models import Stream\n\nStream.objects = None\n".to_owned(),
            )],
        )
        .absent(queries),
        Step::new(
            "that module is deleted",
            vec![Action::Delete("pkg/patch.py")],
        )
        .present(queries),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const OVERRIDE_MODELS: &str = "from django.db import models\n\n\nclass Stream(models.Model):\n    def save(self, *args, **kwargs):\n        self.touched = True\n        super().save(*args, **kwargs)\n";
const OVERRIDE_QUERYSETS: &str = "from django.db import models\n\n\nclass StreamQuerySet(models.QuerySet):\n    def live(self):\n        return self.filter(live=True)\n";
const BRIDGED_QUERYSETS: &str = "from pkg.bridge import QuerySet\n\n\nclass StreamQuerySet(QuerySet):\n    def _fetch_all(self):\n        return self.filter(live=True)\n";
const BRIDGE_REEXPORT: &str = "from django.db.models import QuerySet\n";
const OVERRIDE_USE: &str = "from pkg.models import Stream\n\n\ndef add(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.create(id=i)\n\n\ndef fetch(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.filter(id=i).get()\n";

/// A model's `save` behind `QuerySet.create`, and a project `QuerySet` subclass, in other
/// modules: the insert per item is heuristic while `save` may return without calling
/// `super().save()`, the lookup per item while the subclass binds a name `get` looks up, and
/// both come back. The subclass may name the catalog's class through a module re-exporting it,
/// and derives from no catalog class while that module binds a class of its own by the name.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_django_overrides_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/models.py", OVERRIDE_MODELS.to_owned()),
        ("pkg/querysets.py", OVERRIDE_QUERYSETS.to_owned()),
        ("pkg/bridge.py", BRIDGE_REEXPORT.to_owned()),
        ("pkg/use.py", OVERRIDE_USE.to_owned()),
    ];
    let mut s = Session::start_with("lsp_oracle_django_overrides", MANAGER_CONFIG, files, false);
    // `add()` creates on line 6, `fetch()` looks up on line 11.
    let exact: Reported = &[(6, "EFF103"), (11, "EFF103")];
    let steps = [
        Step::new("initial index", Vec::new()).reported("pkg/use.py", exact),
        Step::new(
            "`save` returns early on one path",
            vec![save(
                "pkg/models.py",
                &OVERRIDE_MODELS.replace(
                    "        self.touched = True\n",
                    "        if self.touched:\n            return\n",
                ),
            )],
        )
        .reported("pkg/use.py", &[(6, "EFF103 [heuristic]"), (11, "EFF103")]),
        Step::new(
            "it calls `super().save()` on every path again",
            vec![save("pkg/models.py", OVERRIDE_MODELS)],
        )
        .reported("pkg/use.py", exact),
        Step::new(
            "the queryset binds `_fetch_all`",
            vec![save(
                "pkg/querysets.py",
                &OVERRIDE_QUERYSETS.replace("    def live(self):", "    def _fetch_all(self):"),
            )],
        )
        .reported("pkg/use.py", &[(6, "EFF103"), (11, "EFF103 [heuristic]")]),
        Step::new(
            "it only adds a method again",
            vec![save("pkg/querysets.py", OVERRIDE_QUERYSETS)],
        )
        .reported("pkg/use.py", exact),
        Step::new(
            "a subclass of the re-exported class binds `_fetch_all`",
            vec![save("pkg/querysets.py", BRIDGED_QUERYSETS)],
        )
        .reported("pkg/use.py", &[(6, "EFF103"), (11, "EFF103 [heuristic]")]),
        Step::new(
            "the re-exporting module binds a class of its own by the name",
            vec![save("pkg/bridge.py", "class QuerySet:\n    pass\n")],
        )
        .reported("pkg/use.py", exact),
        Step::new(
            "it re-exports the catalog's class again",
            vec![save("pkg/bridge.py", BRIDGE_REEXPORT)],
        )
        .reported("pkg/use.py", &[(6, "EFF103"), (11, "EFF103 [heuristic]")]),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const TYPE_AND_GETATTR_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "make"
targets = ["pkg.impl.Impl.make", "pkg.impl.Worker.run"]
forbidden-callers = ["pkg.use", "pkg.use2"]
"#;
const TYPE_AND_GETATTR_PROTO: &str =
    "from typing import Protocol\n\n\nclass Maker(Protocol):\n    def make(self) -> int: ...\n";
const TYPE_AND_GETATTR_IMPL: &str = "class Impl:\n    def make(self) -> int:\n        return 1\n\n\nclass Worker:\n    def run(self) -> None:\n        pass\n\n\nclass Box:\n    item: Worker\n";
const TYPE_AND_GETATTR_USE: &str =
    "from pkg.proto import Maker\n\n\ndef build(m: Maker) -> int:\n    return type(m).make(m)\n";
const TYPE_AND_GETATTR_USE_ATTRIBUTE: &str =
    "from pkg.impl import Box\n\n\ndef go(box: Box) -> None:\n    getattr(box, \"item\").run()\n";

/// `type(x)` of a protocol-typed value is one of the classes implementing it, and `getattr` with
/// a constant name types the attribute the class declares, both from the declarations of other
/// modules: the module of the calls keeps its reports as the protocol's implementations and the
/// attribute's annotation change and change back.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_type_of_a_protocol_and_getattr_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/proto.py", TYPE_AND_GETATTR_PROTO.to_owned()),
        ("pkg/impl.py", TYPE_AND_GETATTR_IMPL.to_owned()),
        ("pkg/use.py", TYPE_AND_GETATTR_USE.to_owned()),
        ("pkg/use2.py", TYPE_AND_GETATTR_USE_ATTRIBUTE.to_owned()),
    ];
    let mut s = Session::start_with(
        "lsp_oracle_type_and_getattr",
        TYPE_AND_GETATTR_CONFIG,
        files,
        false,
    );
    let both: &[(&str, &str)] = &[("pkg/use.py", "MUT204"), ("pkg/use2.py", "MUT204")];
    let steps = [
        Step::new("initial index", Vec::new()).present(both),
        Step::new(
            "nothing implements the protocol",
            vec![save(
                "pkg/impl.py",
                &TYPE_AND_GETATTR_IMPL.replace("def make", "def made"),
            )],
        )
        .absent(&[("pkg/use.py", "MUT204")])
        .present(&[("pkg/use2.py", "MUT204")]),
        Step::new(
            "the implementation is back",
            vec![save("pkg/impl.py", TYPE_AND_GETATTR_IMPL)],
        )
        .present(both),
        Step::new(
            "the attribute is an int",
            vec![save(
                "pkg/impl.py",
                &TYPE_AND_GETATTR_IMPL.replace("item: Worker", "item: int"),
            )],
        )
        .absent(&[("pkg/use2.py", "MUT204")])
        .present(&[("pkg/use.py", "MUT204")]),
        Step::new(
            "the attribute is a Worker again",
            vec![save("pkg/impl.py", TYPE_AND_GETATTR_IMPL)],
        )
        .present(both),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------------- special methods of another module's class

// A truth test of an instance of another module's class runs its `__bool__`, or its `__len__`
// when the class has none: an effect boundary follows the method the class has after each edit.
const SPECIAL_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.site\"]\nforbid-reads = [\"Resolver.records\"]\n";
const SPECIAL_MODEL: &str = "class Resolver:\n    def __init__(self, records):\n        self.records = records\n\n    def __len__(self):\n        return 0\n";
const SPECIAL_SITE: &str =
    "from pkg.model import Resolver\n\n\ndef gate(r: Resolver) -> bool:\n    return bool(r)\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_for_special_methods_across_modules() {
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/model.py", SPECIAL_MODEL.to_owned()),
        ("pkg/site.py", SPECIAL_SITE.to_owned()),
    ];
    let s = Session::start_with("lsp_oracle_special", SPECIAL_CONFIG, files, false);
    let reads = SPECIAL_MODEL.replace("return 0", "return len(self.records)");
    let steps = [
        Step::new("initial index", Vec::new()).absent(&[("pkg/site.py", "EFF201")]),
        Step::new(
            "the class's `__len__` reads the records",
            vec![save("pkg/model.py", &reads)],
        )
        .present(&[("pkg/site.py", "EFF201")]),
        Step::new(
            "the class gets a `__bool__`, which the truth test runs instead",
            vec![save(
                "pkg/model.py",
                &format!("{reads}\n    def __bool__(self):\n        return True\n"),
            )],
        )
        .absent(&[("pkg/site.py", "EFF201")]),
        Step::new(
            "the `__bool__` is removed again",
            vec![save("pkg/model.py", &reads)],
        )
        .present(&[("pkg/site.py", "EFF201")]),
        Step::new(
            "the class loses its `__len__`",
            vec![save(
                "pkg/model.py",
                "class Resolver:\n    def __init__(self, records):\n        self.records = records\n",
            )],
        )
        .absent(&[("pkg/site.py", "EFF201")]),
    ];
    run_steps(s, &steps);
}

/// The workspace folders of one session, each a project with its own configuration: `a` keeps
/// the default severities, `b` makes `EFF101` a warning.
fn folders_session() -> (Lsp, [(Project, String); 2]) {
    let util = "def helper():\n    return 1\n";
    let api = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    let a = Project::new("oracle_folder_a");
    let b = Project::new("oracle_folder_b");
    b.write(
        "pyproject.toml",
        "[tool.heki.lint.severity]\nEFF101 = \"warning\"\n",
    );
    for p in [&a, &b] {
        p.write("pkg/__init__.py", "")
            .write("pkg/util.py", util)
            .write("pkg/api.py", api);
    }
    let mut lsp = Lsp::start(&a.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({
            "processId": null,
            "workspaceFolders": [
                {"uri": uri(&a.dir), "name": "a"},
                {"uri": uri(&b.dir), "name": "b"},
            ],
            "capabilities": {"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}},
        }),
    );
    lsp.notify("initialized", json!({}));
    let folders = [a, b].map(|p| {
        let root = format!("{}/", uri(&p.dir));
        (p, root)
    });
    for (_, root) in &folders {
        for (rel, text) in [("pkg/util.py", util), ("pkg/api.py", api)] {
            lsp.open(&format!("{root}{rel}"), text);
        }
    }
    (lsp, folders)
}

/// What the server shows in each folder that differs from `heki check` there.
fn folder_differences(lsp: &mut Lsp, folders: &[(Project, String)], step: &str) -> Vec<String> {
    lsp.settle();
    let mut out = Vec::new();
    for (p, root) in folders {
        out.extend(
            differences(&published(lsp, root), &cli(p))
                .into_iter()
                .map(|d| format!("step `{step}`, folder {root}: {d}")),
        );
    }
    out
}

#[test]
fn each_workspace_folder_shows_what_heki_check_finds_there() {
    let (mut lsp, folders) = folders_session();
    let blocking = "import time\n\n\ndef helper():\n    time.sleep(1)\n";
    let mut out = folder_differences(&mut lsp, &folders, "initial index");
    for (i, (p, root)) in folders.iter().enumerate() {
        p.write("pkg/util.py", blocking);
        let u = format!("{root}pkg/util.py");
        lsp.change(&u, 2, blocking);
        lsp.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": u}, "text": blocking}),
        );
        let step = format!("the helper of folder {i} blocks");
        out.extend(folder_differences(&mut lsp, &folders, &step));
    }
    // Each folder reports the call with its own severity.
    let severities: Vec<u64> = folders
        .iter()
        .map(|(_, root)| {
            lsp.latest[&format!("{root}pkg/api.py")][0]["severity"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(severities, [1, 2]);
    // A configuration change of one folder reloads that folder only.
    let (a, a_root) = &folders[0];
    a.write(
        "pyproject.toml",
        "[tool.heki.lint]\nignore = [\"EFF101\"]\n",
    );
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": format!("{a_root}pyproject.toml"), "type": 2}]}),
    );
    out.extend(folder_differences(
        &mut lsp,
        &folders,
        "folder 0 ignores EFF101",
    ));
    assert_eq!(
        lsp.latest[&format!("{a_root}pkg/api.py")],
        Vec::<Value>::new()
    );
    // A module that does not parse, and one in an encoding heki does not read, are reports of
    // their own in the folder that has them.
    let broken = "def helper(:\n";
    a.write("pkg/util.py", broken);
    let u = format!("{a_root}pkg/util.py");
    lsp.change(&u, 3, broken);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": u}, "text": broken}),
    );
    let (b, b_root) = &folders[1];
    b.write("pkg/legacy.py", "# -*- coding: cp1252 -*-\nx = 1\n");
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": format!("{b_root}pkg/legacy.py"), "type": 1}]}),
    );
    out.extend(folder_differences(
        &mut lsp,
        &folders,
        "a module of each folder cannot be analyzed",
    ));
    let codes = |lsp: &Lsp, file: String| -> Vec<Value> {
        lsp.latest[&file]
            .iter()
            .map(|d| d["code"].clone())
            .collect()
    };
    assert_eq!(
        codes(&lsp, format!("{a_root}pkg/util.py")),
        ["invalid-syntax"]
    );
    assert_eq!(
        codes(&lsp, format!("{b_root}pkg/legacy.py")),
        ["invalid-syntax"]
    );
    // Without its folder, a file belongs to no project and shows nothing; back, it shows what
    // `heki check` finds again.
    let folder_b = json!([{"uri": uri(&b.dir), "name": "b"}]);
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [], "removed": folder_b}}),
    );
    lsp.settle();
    for file in ["pkg/api.py", "pkg/legacy.py"] {
        assert_eq!(lsp.latest[&format!("{b_root}{file}")], Vec::<Value>::new());
    }
    lsp.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": folder_b, "removed": []}}),
    );
    out.extend(folder_differences(&mut lsp, &folders, "folder 1 is back"));
    assert!(!lsp.latest[&format!("{b_root}pkg/api.py")].is_empty());
    assert_eq!(
        codes(&lsp, format!("{b_root}pkg/legacy.py")),
        ["invalid-syntax"]
    );
    lsp.stop(true);
    assert!(out.is_empty(), "{}", out.join("\n"));
}

// ------------------------------------------------- library types of the Python environment

// A call into a package of the project's Python environment is typed from its declarations, read
// once per load: the server equals `heki check` as the calling module changes, and as a project
// module of the package's name starts to answer for the import.
const ENV_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\", \"OPT101\"]\n\n[tool.heki.library-types]\npython = \".venv\"\n";
const ENV_CONNECTS: &str = "import sqlite3\n\ndef connect() -> sqlite3.Connection: ...\n";
const ENV_CALLS: &str =
    "import envlib\n\n\nasync def rows() -> None:\n    envlib.connect().execute(\"select 1\")\n";

#[test]
fn lsp_diagnostics_equal_a_full_check_for_library_types_of_the_environment() {
    let p = Project::new("lsp_oracle_environment");
    p.write("pyproject.toml", ENV_CONFIG)
        .write(
            ".venv/pyvenv.cfg",
            "home = /nonexistent/bin\nversion_info = 3.12.4\n",
        )
        .write(
            ".venv/lib/python3.12/site-packages/envlib/__init__.pyi",
            ENV_CONNECTS,
        );
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/app.py", ENV_CALLS.to_owned()),
    ];
    let mut s = Session::start_in(p, None, files, false, &[]);
    let blocking: &[(&str, &str)] = &[("pkg/app.py", "EFF101 [heuristic]")];
    let steps = [
        Step::new("initial index", Vec::new()).present(blocking),
        Step::new(
            "the call goes to a name the package does not declare",
            vec![save(
                "pkg/app.py",
                &ENV_CALLS.replace("connect()", "open_db()"),
            )],
        )
        .absent(blocking),
        Step::new(
            "the declared call is back",
            vec![save("pkg/app.py", ENV_CALLS)],
        )
        .present(blocking),
        Step::new(
            "a project module of the package's name answers for the import",
            vec![Action::Write(
                "envlib.py",
                "def connect():\n    return 1\n".to_owned(),
            )],
        )
        .absent(blocking),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

const ENV_PROC: &str = "import subprocess\n\ndef proc() -> subprocess.Popen[bytes]: ...\n\nchild: subprocess.Popen[bytes]\n";
const MADE_BY_THE_ENVIRONMENT: &str = "import envlib\n\n\ndef make():\n    return envlib.proc()\n";
/// `make` hands back a module variable of the package: what it returns names the variable and
/// holds no instance, so only `make`'s summary says that it rests on the environment.
const HELD_BY_THE_ENVIRONMENT: &str = "import envlib\n\n\ndef make():\n    return envlib.child\n";
const MADE_BY_THE_STANDARD_LIBRARY: &str =
    "import subprocess\n\n\ndef make():\n    return subprocess.Popen([\"x\"])\n";
/// `run` waits on what `make` returns, and `rebuilt`, which calls `make`, rebuilds a list in a
/// loop (`OPT101`): both rest on the environment when `make` does.
const WAITS_ON_MADE: &str = "from pkg.made import make\n\n\nasync def run() -> None:\n    make().wait()\n\n\ndef rebuilt(xs):\n    make()\n    acc = []\n    for x in xs:\n        acc = acc + [x]\n    return acc\n";

/// A type the Python environment declares, returned by a function of another file, makes the
/// reports of the calls on it heuristic: the return facts of `pkg/made.py` differ only by where
/// the type comes from, and Early Cutoff compares that too. Where `make` returns a module
/// variable of the package, only its summary's mark (`EffectSummary::environment_types`)
/// differs. The `OPT101` report of `rebuilt` takes the tier of `make`'s mark too: the labels
/// name no tier of `OPT101`, so the comparison of each step checks it.
#[test]
fn lsp_diagnostics_equal_a_full_check_for_types_the_environment_gives_another_file() {
    let p = Project::new("lsp_oracle_environment_unlocked");
    p.write("pyproject.toml", ENV_CONFIG)
        .write(
            ".venv/pyvenv.cfg",
            "home = /nonexistent/bin\nversion_info = 3.12.4\n",
        )
        .write(
            ".venv/lib/python3.12/site-packages/envlib/__init__.pyi",
            ENV_PROC,
        );
    let files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/made.py", MADE_BY_THE_ENVIRONMENT.to_owned()),
        ("pkg/waits.py", WAITS_ON_MADE.to_owned()),
    ];
    let mut s = Session::start_in(p, None, files, false, &[]);
    let heuristic: &[(&str, &str)] = &[("pkg/waits.py", "EFF101 [heuristic]")];
    let exact: &[(&str, &str)] = &[("pkg/waits.py", "EFF101")];
    let steps = [
        Step::new("initial index", Vec::new())
            .present(heuristic)
            .absent(exact),
        Step::new(
            "the function makes the process with the standard library",
            vec![save("pkg/made.py", MADE_BY_THE_STANDARD_LIBRARY)],
        )
        .present(exact)
        .absent(heuristic),
        Step::new(
            "the function makes it with the environment's package again",
            vec![save("pkg/made.py", MADE_BY_THE_ENVIRONMENT)],
        )
        .present(heuristic)
        .absent(exact),
        Step::new(
            "the function returns a module variable of the environment's package",
            vec![save("pkg/made.py", HELD_BY_THE_ENVIRONMENT)],
        )
        .present(heuristic)
        .absent(exact),
        Step::new(
            "the function makes the process with the standard library after the variable",
            vec![save("pkg/made.py", MADE_BY_THE_STANDARD_LIBRARY)],
        )
        .present(exact)
        .absent(heuristic),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        failures.extend(s.run(step));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}

// ------------------------------------------------- a declaration edit in a widely imported module

// A module that many modules import, under an owner contract on its functions: a new function
// there re-analyzes every importer, and the rules over the whole index are judged once for
// the round of re-analyses, not once per importer.
const HUB_CONFIG: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"posting\"\ntargets = [\"pkg.hub.*\"]\nallowed-callers = [\"pkg.desk.*\"]\n";
const HUB: &str = "def post(amount):\n    return amount\n";
const HUB_IMPORTERS: usize = 64;

/// The importer `n` of the hub, calling its function.
fn hub_importer(n: usize) -> (&'static str, String) {
    let rel: &'static str = Box::leak(format!("pkg/user_{n:02}.py").into_boxed_str());
    let text = if n.is_multiple_of(2) {
        format!("from pkg.hub import post\n\n\ndef run_{n}():\n    return post({n})\n")
    } else {
        format!("from pkg import hub\n\n\ndef run_{n}():\n    return hub.post({n})\n")
    };
    (rel, text)
}

#[test]
fn lsp_diagnostics_equal_a_full_check_through_a_declaration_edit_in_a_widely_imported_module() {
    let mut files = vec![
        ("pkg/__init__.py", String::new()),
        ("pkg/hub.py", HUB.to_owned()),
        (
            "pkg/desk.py",
            "from pkg.hub import post\n\n\ndef settle():\n    return post(0)\n".to_owned(),
        ),
    ];
    files.extend((0..HUB_IMPORTERS).map(hub_importer));
    let mut s = Session::start_with("lsp_oracle_hub", HUB_CONFIG, files, false);
    let reported: &[(&str, &str)] = &[("pkg/user_00.py", "MUT204"), ("pkg/user_63.py", "MUT204")];
    let added = format!("{HUB}\n\ndef refund(amount):\n    return -amount\n");
    let steps = [
        Step::new("initial index", Vec::new()).present(reported),
        Step::new("the hub gains a function", vec![save("pkg/hub.py", &added)])
            .present(reported)
            .propagates(),
        Step::new(
            "the hub's function is renamed: the importers' calls of it are no longer exact",
            vec![save("pkg/hub.py", &added.replace("def post", "def send"))],
        )
        .present(reported),
        Step::new(
            "the hub keeps its function again",
            vec![save("pkg/hub.py", HUB)],
        )
        .present(reported),
    ];
    let mut failures = Vec::new();
    for step in &steps {
        let before = s.lsp.settle();
        failures.extend(s.run(step));
        let after = s.lsp.settle();
        let count = |stats: &Value, key: &str| stats[key].as_u64().unwrap();
        let reanalyses =
            count(&after, "dependent_reanalyses") - count(&before, "dependent_reanalyses");
        let judgments = count(&after, "shared_judgments") - count(&before, "shared_judgments");
        // The edit's own judgment, and one per round of the re-analyses it queues.
        if step.actions.is_empty() {
            continue;
        }
        if reanalyses < HUB_IMPORTERS as u64 || judgments > 4 {
            failures.push(format!(
                "step `{}`: {reanalyses} files re-analyzed, {judgments} judgments of the rules over the whole index",
                step.name
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    s.lsp.stop(true);
}
